import AVFoundation
import ScreenCaptureKit

/// Was `RecordingController` von einer Aufnahme braucht. Selbsttests setzen eine Attrappe ein,
/// die nie den Bildschirm aufnimmt.
protocol RecordingSession: AnyObject, Sendable {
    var url: URL { get }
    func start() async throws
    /// Beendet die Aufnahme und liefert die Dauer in Sekunden. `deadline`: bis wann das Zusammenführen der Tonspuren
    /// fertig sein muss (Beenden der App); danach bleibt die Datei mit getrennten Spuren.
    func stop(deadline: Date?) async throws -> Double
    /// Bricht ab und löscht die Datei.
    func cancel() async
    /// Nach einem Schreibfehler: beendet die Aufnahme und lässt die Datei, wie sie ist. Lesbar ist sie bis zum letzten
    /// Zwischenstand. `nil`: Es wurde nichts geschrieben.
    func abandon() async -> URL?
    /// Der Bildschirm hat eine andere Auflösung: ab jetzt diesen Teil aufnehmen (Punkte, Ursprung oben links). Die
    /// Größe des Videos bleibt; bei anderem Seitenverhältnis steht das Bild mittig auf Schwarz.
    func follow(_ sourceRect: CGRect) async
}

/// Bildschirmaufnahme mit festen Einstellungen.
final class ScreenRecordingSession: RecordingSession, @unchecked Sendable {
    let recorder: ScreenRecorder
    let options: ScreenRecorder.Options
    var url: URL { recorder.url }

    init(recorder: ScreenRecorder, options: ScreenRecorder.Options) {
        self.recorder = recorder
        self.options = options
    }

    func start() async throws { try await recorder.start(options) }
    func stop(deadline: Date?) async throws -> Double { try await recorder.stop(deadline: deadline) }
    func cancel() async { await recorder.cancel() }
    func abandon() async -> URL? { await recorder.abandon() }
    func follow(_ sourceRect: CGRect) async { await recorder.follow(sourceRect) }
}

/// SCStream → AVAssetWriter (H.264-MP4). Läuft komplett auf einer eigenen Queue.
///
/// Ton: Computerton (`.audio`, Stereo, ohne Knips' eigene Töne) und Mikrofon (`.microphone`, macOS 15) kommen über je
/// einen `AudioFeed` in eine eigene Spur. Sind beide dabei, entsteht die Datei erst als `tracksURL`; nach dem Stopp
/// mischt `AudioMixdown` beide zu einer Spur nach `url` — Player spielen meist nur die erste Tonspur.
final class ScreenRecorder: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    enum RecorderError: LocalizedError {
        case noFrames, writer(String)
        var errorDescription: String? {
            switch self {
            case .noFrames: "Es wurde kein einziges Bild aufgenommen."
            case .writer(let s): "Video konnte nicht geschrieben werden: \(s)"
            }
        }
    }

    struct Options {
        var display: SCDisplay
        /// Display-lokale Punkte, Ursprung oben links.
        var sourceRect: CGRect
        var pixelSize: CGSize
        var excludedApps: [SCRunningApplication]
        var fps: Int
        var showsCursor: Bool
        var microphone: Bool
        /// Ton aus anderen Apps, z. B. die Stimme im Videocall (ScreenCaptureKit `.audio`).
        var systemAudio = false
        var hevc = false
        var showsClicks = false
    }

    let url: URL
    #if KNIPS_DEV
    /// Nur Selbsttest: Datei mit getrennten Tonspuren nach dem Mischen behalten (zum Nachmessen).
    var keepsTracks = false
    #endif
    var onStreamError: ((Error) -> Void)?
    /// Der Writer nimmt nichts mehr an (z. B. Platte voll) — einmal gemeldet, aus der Aufnahme-Queue.
    var onWriterError: ((Error) -> Void)?

    private let queue = DispatchQueue(label: "de.birkgroup.knips.recorder", qos: .userInitiated)
    private var stream: SCStream?
    private var config: SCStreamConfiguration?
    private var writer: AVAssetWriter?
    private var videoInput: AVAssetWriterInput?
    private var micFeed: AudioFeed?
    private var systemFeed: AudioFeed?
    /// Mit Mikrofon und Computerton: erst beide Spuren hierhin, nach dem Stopp gemischt nach `url`.
    private var tracksURL: URL?
    private var started = false
    private var failed = false
    private var firstPTS = CMTime.invalid
    private var lastPTS = CMTime.invalid
    private var fps = 30

    init(url: URL) {
        self.url = url
    }

    /// Datei mit getrennten Tonspuren neben `url`.
    static func tracksURL(for url: URL) -> URL {
        url.deletingPathExtension().appendingPathExtension("spuren.mp4")
    }

    /// Welche Tonquellen mit diesen Einstellungen tatsächlich aufnehmen (Mikrofon über ScreenCaptureKit erst ab macOS 15).
    static func audioSources(microphone: Bool, systemAudio: Bool) -> (microphone: Bool, system: Bool) {
        var mic = false
        if microphone, #available(macOS 15.0, *) { mic = true }
        return (mic, systemAudio)
    }

    static func videoSettings(width w: Int, height h: Int, fps: Int, hevc: Bool) -> [String: Any] {
        // HEVC braucht für gleiche Qualität gut die Hälfte der Bitrate.
        let bitsPerPixel = hevc ? 0.05 : 0.09
        var compression: [String: Any] = [
            AVVideoAverageBitRateKey: max(1_500_000, min(40_000_000, Int(Double(w * h * fps) * bitsPerPixel))),
            AVVideoExpectedSourceFrameRateKey: fps,
            AVVideoMaxKeyFrameIntervalKey: fps * 2,
        ]
        if !hevc { compression[AVVideoProfileLevelKey] = AVVideoProfileLevelH264HighAutoLevel }
        return [
            AVVideoCodecKey: hevc ? AVVideoCodecType.hevc : AVVideoCodecType.h264,
            AVVideoWidthKey: w,
            AVVideoHeightKey: h,
            AVVideoCompressionPropertiesKey: compression,
            AVVideoColorPropertiesKey: [
                AVVideoColorPrimariesKey: AVVideoColorPrimaries_ITU_R_709_2,
                AVVideoTransferFunctionKey: AVVideoTransferFunction_ITU_R_709_2,
                AVVideoYCbCrMatrixKey: AVVideoYCbCrMatrix_ITU_R_709_2,
            ],
        ]
    }

    func start(_ o: Options) async throws {
        fps = o.fps
        let w = Int(o.pixelSize.width), h = Int(o.pixelSize.height)
        let sources = Self.audioSources(microphone: o.microphone, systemAudio: o.systemAudio)
        let mixes = sources.microphone && sources.system
        let fileURL = mixes ? Self.tracksURL(for: url) : url
        try? FileManager.default.removeItem(at: url)
        if mixes { try? FileManager.default.removeItem(at: fileURL) }
        let writer = try AVAssetWriter(outputURL: fileURL, fileType: .mp4)
        // Alle paar Sekunden ein lesbarer Zwischenstand: Stürzt der Mac ab, bleibt das Video bis dahin erhalten
        // (`CaptureStore.interruptedRecordings`). Nach dem Stopp ist es eine gewöhnliche MP4-Datei.
        writer.movieFragmentInterval = CMTime(value: 5, timescale: 1)
        let video = AVAssetWriterInput(mediaType: .video, outputSettings: Self.videoSettings(width: w, height: h, fps: o.fps, hevc: o.hevc))
        video.expectsMediaDataInRealTime = true
        guard writer.canAdd(video) else { throw RecorderError.writer("Videospur") }
        writer.add(video)

        // Reihenfolge: Mikrofon zuerst. Bleibt die Datei ausnahmsweise ungemischt, spielen Player wie bisher die Stimme.
        func audioInput(channels: Int, bitRate: Int) -> AVAssetWriterInput? {
            let audio = AVAssetWriterInput(mediaType: .audio, outputSettings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: 48_000,
                AVNumberOfChannelsKey: channels,
                AVEncoderBitRateKey: bitRate,
            ])
            audio.expectsMediaDataInRealTime = true
            guard writer.canAdd(audio) else { return nil }
            writer.add(audio)
            return audio
        }
        micFeed = sources.microphone ? audioInput(channels: 1, bitRate: 128_000).map { AudioFeed(sink: $0, mono: true) } : nil
        systemFeed = sources.system ? audioInput(channels: 2, bitRate: 192_000).map { AudioFeed(sink: $0, mono: false) } : nil
        let wantsMic = micFeed != nil, wantsSystem = systemFeed != nil
        tracksURL = mixes ? fileURL : nil
        guard writer.startWriting() else { throw RecorderError.writer(writer.error?.localizedDescription ?? "Start") }
        self.writer = writer
        self.videoInput = video

        let filter = SCContentFilter(display: o.display, excludingApplications: o.excludedApps, exceptingWindows: [])
        let config = SCStreamConfiguration()
        config.sourceRect = o.sourceRect
        config.width = w
        config.height = h
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(o.fps))
        config.showsCursor = o.showsCursor
        config.queueDepth = 6
        // YUV 4:2:0 direkt aus ScreenCaptureKit: halb so viele Bytes pro Bild wie BGRA, keine Umrechnung im Encoder.
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        config.colorMatrix = CGDisplayStream.yCbCrMatrix_ITU_R_709_2
        config.colorSpaceName = CGColorSpace.sRGB
        if o.showsClicks, #available(macOS 15.0, *) { config.showMouseClicks = true }
        config.capturesAudio = wantsSystem
        if wantsSystem {
            config.sampleRate = 48_000
            config.channelCount = 2
            // Auslöser-Ton und andere Töne von Knips gehören nicht ins Video.
            config.excludesCurrentProcessAudio = true
        }
        if wantsMic, #available(macOS 15.0, *) {
            config.captureMicrophone = true
        }
        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: queue)
        if wantsSystem {
            try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: queue)
        }
        if wantsMic, #available(macOS 15.0, *) {
            try stream.addStreamOutput(self, type: .microphone, sampleHandlerQueue: queue)
        }
        try await stream.startCapture()
        self.stream = stream
        self.config = config
    }

    func follow(_ sourceRect: CGRect) async {
        guard let stream, let config else { return }
        config.sourceRect = sourceRect
        do {
            try await stream.updateConfiguration(config)
        } catch {
            Log.error("Aufnahme folgt der neuen Auflösung nicht: \(error.localizedDescription)")
        }
    }

    /// Beendet die Aufnahme und liefert die Dauer in Sekunden. Mit zwei Tonspuren werden sie danach zu einer
    /// gemischt; geht das nicht (oder nicht bis `deadline`), bleibt die Aufnahme mit getrennten Spuren erhalten.
    func stop(deadline: Date? = nil) async throws -> Double {
        let fm = FileManager.default
        let duration = try await finishFile()
        guard let tracksURL else { return duration }
        do {
            let result = try await AudioMixdown.mix(tracksURL, to: url, deadline: deadline)
            var keep = false
            #if KNIPS_DEV
            keep = keepsTracks
            #endif
            if !keep { try? fm.removeItem(at: tracksURL) }
            Log.info("Tonspuren gemischt: \(result.mixedTracks) in \(String(format: "%.2f", result.seconds)) s")
        } catch {
            Log.error("Tonspuren nicht gemischt, Aufnahme behält getrennte Spuren: \(error.localizedDescription)")
            try? fm.removeItem(at: url)
            try fm.moveItem(at: tracksURL, to: url)
        }
        return duration
    }

    /// Schließt die Datei des Writers ab (bei zwei Tonspuren `tracksURL`).
    private func finishFile() async throws -> Double {
        let endHost = CMClockGetTime(CMClockGetHostTimeClock())
        if let stream { try? await stream.stopCapture() }
        stream = nil
        return try await withCheckedThrowingContinuation { (cont: CheckedContinuation<Double, Error>) in
            queue.async { [self] in
                guard let writer, started else {
                    writer?.cancelWriting()
                    cont.resume(throwing: RecorderError.noFrames)
                    return
                }
                // Wartenden Ton noch schreiben, dann die Spuren schließen.
                for (name, feed) in [("Mikrofon", micFeed), ("Computerton", systemFeed)] {
                    guard let feed else { continue }
                    _ = feed.flush(timeout: 0.5)
                    (feed.sink as? AVAssetWriterInput)?.markAsFinished()
                    Log.info(String(format: "Ton %@: Lücken %.2f s, Überlappung %.2f s, verworfen %.2f s",
                                    name, feed.silenceSeconds, feed.trimmedSeconds, feed.droppedSeconds))
                }
                videoInput?.markAsFinished()
                // SCStream liefert nur bei Bildänderungen neue Frames — das letzte Bild bis zum Stopp halten.
                var end = endHost
                let gap = CMTimeSubtract(endHost, lastPTS).seconds
                if !gap.isFinite || gap < 0 || gap > 3600 { end = CMTimeAdd(lastPTS, CMTime(value: 1, timescale: CMTimeScale(fps))) }
                writer.endSession(atSourceTime: end)
                let duration = CMTimeSubtract(end, firstPTS).seconds
                writer.finishWriting {
                    if writer.status == .completed {
                        cont.resume(returning: duration)
                    } else {
                        cont.resume(throwing: RecorderError.writer(writer.error?.localizedDescription ?? "Abschluss"))
                    }
                }
            }
        }
    }

    func cancel() async {
        if let stream { try? await stream.stopCapture() }
        stream = nil
        queue.sync {
            writer?.cancelWriting()
            writer = nil
        }
        try? FileManager.default.removeItem(at: url)
        try? FileManager.default.removeItem(at: Self.tracksURL(for: url))
    }

    func abandon() async -> URL? {
        if let stream { try? await stream.stopCapture() }
        stream = nil
        // Ohne `cancelWriting` — das löschte die Datei.
        queue.sync { writer = nil }
        let file = tracksURL ?? url
        let size = (try? FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int) ?? 0
        return size > 0 ? file : nil
    }

    // MARK: SCStreamOutput

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard sampleBuffer.isValid, let writer, !failed else { return }
        if writer.status == .failed { return writerFailed(writer) }
        guard writer.status == .writing else { return }
        if type == .screen {
            guard let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]],
                  let raw = attachments.first?[.status] as? Int,
                  let status = SCFrameStatus(rawValue: raw), status == .complete,
                  let videoInput else { return }
            let pts = sampleBuffer.presentationTimeStamp
            if !started {
                writer.startSession(atSourceTime: pts)
                started = true
                firstPTS = pts
            }
            if videoInput.isReadyForMoreMediaData {
                if videoInput.append(sampleBuffer) { lastPTS = pts } else if writer.status == .failed { writerFailed(writer) }
            }
            return
        }
        let feed: AudioFeed?
        if type == .audio {
            feed = systemFeed
        } else if #available(macOS 15.0, *), type == .microphone {
            feed = micFeed
        } else {
            feed = nil
        }
        // Ton erst ab dem ersten Bild: Dort beginnt die Sitzung des Writers.
        guard started, let feed, CMTimeCompare(sampleBuffer.presentationTimeStamp, firstPTS) >= 0 else { return }
        if !feed.append(sampleBuffer), writer.status == .failed { writerFailed(writer) }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        onStreamError?(error)
    }

    /// Bisher liefen Bilder nach einem Writer-Fehler still ins Leere, bis jemand „Stopp“ drückte.
    private func writerFailed(_ writer: AVAssetWriter) {
        guard !failed else { return }
        failed = true
        onWriterError?(writer.error ?? RecorderError.writer("Schreiben fehlgeschlagen"))
    }
}
