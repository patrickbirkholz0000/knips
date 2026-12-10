import AVFoundation

/// Führt die Tonspuren einer Aufnahme zu einer zusammen: Computerton und Mikrofon.
///
/// Während der Aufnahme schreibt `ScreenRecorder` jede Quelle über einen `AudioFeed` in eine eigene Spur: Sie beginnt
/// am Zeitstempel ihres ersten Blocks (gemeinsame Uhr mit dem Bild) und läuft lückenlos weiter, Aussetzer sind mit
/// Stille gefüllt. Danach liest `AVAssetReaderAudioMixOutput` alle Spuren im Zeitstrahl der Datei, summiert sie mit
/// Lautstärke 1 und gibt PCM aus; ein späterer Anfang einer Spur bleibt dabei an seiner Stelle, Bild und Ton also
/// synchron. `softLimit` fängt Spitzen über −1,9 dBFS weich ab, wenn beide Stimmen gleichzeitig laut sind. Das Bild wird unverändert übernommen (kein neues Kodieren), deshalb geht auch eine lange
/// Aufnahme schnell.
///
/// Warum überhaupt mischen: QuickTime, Browser und die meisten Player spielen nur die erste Tonspur. Mit zwei Spuren
/// hörte man dort entweder nur sich selbst oder nur den Gesprächspartner.
final class AudioMixdown: @unchecked Sendable {
    enum MixError: LocalizedError {
        case noVideo, reader(String), writer(String), deadline
        var errorDescription: String? {
            switch self {
            case .noVideo: "Die Aufnahme enthält kein Bild."
            case .reader(let s): "Aufnahme konnte nicht gelesen werden: \(s)"
            case .writer(let s): "Tonspuren konnten nicht zusammengeführt werden: \(s)"
            case .deadline: "Zusammenführen der Tonspuren dauerte zu lange."
            }
        }
    }

    struct Result {
        /// Wie viele Tonspuren (mit Inhalt) gemischt wurden.
        var mixedTracks: Int
        var seconds: Double
    }

    static let sampleRate = 48_000
    static let channels = 2
    static let bitRate = 192_000
    /// Rechenaufwand des AAC-Encoders. Standard („mittel“) brauchte für 30 Minuten 17 s, „niedrig“ 4 s; bei Sprache mit
    /// 192 kbit/s liegt „niedrig“ 38,3 dB vom Original, „mittel“ 41,6 dB (gemessen 10.12.2026, M4) — nicht hörbar.
    static let encoderQuality = AVAudioQuality.low
    /// Bis hier bleibt jeder Wert unverändert (−1,9 dBFS) — Sprache allein erreicht das kaum.
    static let knee: Float = 0.8
    /// Darüber geht es nie (−0,45 dBFS). Etwas Luft unter 1, weil AAC Spitzen beim Kodieren um ein paar Prozent
    /// anhebt (gemessen: Grenze 1,0 ergab nach dem Dekodieren 1,019).
    static let ceiling: Float = 0.95

    /// Ein Wert der Mischung: bis `knee` unverändert, darüber weich gegen `ceiling` (tanh-Knie, stetig und ohne
    /// Knick). Die Summe zweier lauter Stimmen übersteuert damit nie hart.
    @inline(__always) static func softLimit(_ x: Float) -> Float {
        let a = abs(x)
        guard a > knee else { return x }
        let room = ceiling - knee
        let y = knee + room * tanh((a - knee) / room)
        return x < 0 ? -y : y
    }

    /// Mischt alle Tonspuren von `source` zu einer (AAC Stereo) und schreibt sie mit dem unveränderten Bild nach
    /// `destination`. Vorhandenes an `destination` wird ersetzt; schlägt es fehl, bleibt dort nichts liegen.
    /// `deadline`: Ist sie erreicht, bricht das Mischen ab (`MixError.deadline`) — gebraucht beim Beenden der App.
    @discardableResult
    static func mix(_ source: URL, to destination: URL, deadline: Date? = nil) async throws -> Result {
        let started = Date()
        let asset = AVURLAsset(url: source)
        let duration = try await asset.load(.duration)
        guard let video = try await asset.loadTracks(withMediaType: .video).first else { throw MixError.noVideo }
        var audio: [AVAssetTrack] = []
        for track in try await asset.loadTracks(withMediaType: .audio) where try await track.load(.timeRange).duration.seconds > 0 {
            audio.append(track)
        }
        let videoFormat = try await video.load(.formatDescriptions).first
        let transform = try await video.load(.preferredTransform)

        try? FileManager.default.removeItem(at: destination)
        let reader: AVAssetReader
        let writer: AVAssetWriter
        do {
            reader = try AVAssetReader(asset: asset)
            writer = try AVAssetWriter(outputURL: destination, fileType: .mp4)
        } catch {
            throw MixError.reader(error.localizedDescription)
        }

        let videoOut = AVAssetReaderTrackOutput(track: video, outputSettings: nil)
        videoOut.alwaysCopiesSampleData = false
        guard reader.canAdd(videoOut) else { throw MixError.reader("Bildspur") }
        reader.add(videoOut)
        let videoIn = AVAssetWriterInput(mediaType: .video, outputSettings: nil, sourceFormatHint: videoFormat)
        videoIn.transform = transform
        guard writer.canAdd(videoIn) else { throw MixError.writer("Bildspur") }
        writer.add(videoIn)
        var pumps = [Pump(output: videoOut, input: videoIn, transform: nil)]

        if !audio.isEmpty {
            var stereo = AudioChannelLayout()
            stereo.mChannelLayoutTag = kAudioChannelLayoutTag_Stereo
            let layout = Data(bytes: &stereo, count: MemoryLayout<AudioChannelLayout>.size)
            let audioOut = AVAssetReaderAudioMixOutput(audioTracks: audio, audioSettings: [
                AVFormatIDKey: kAudioFormatLinearPCM,
                AVSampleRateKey: sampleRate,
                AVNumberOfChannelsKey: channels,
                AVChannelLayoutKey: layout,
                AVLinearPCMBitDepthKey: 32,
                AVLinearPCMIsFloatKey: true,
                AVLinearPCMIsNonInterleaved: false,
                AVLinearPCMIsBigEndianKey: false,
            ])
            guard reader.canAdd(audioOut) else { throw MixError.reader("Tonspuren") }
            reader.add(audioOut)
            let audioIn = AVAssetWriterInput(mediaType: .audio, outputSettings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: sampleRate,
                AVNumberOfChannelsKey: channels,
                AVChannelLayoutKey: layout,
                AVEncoderBitRateKey: bitRate,
                AVEncoderAudioQualityKey: encoderQuality.rawValue,
            ])
            guard writer.canAdd(audioIn) else { throw MixError.writer("Tonspur") }
            writer.add(audioIn)
            pumps.append(Pump(output: audioOut, input: audioIn, transform: limited))
        }

        guard reader.startReading() else { throw MixError.reader(reader.error?.localizedDescription ?? "Start") }
        guard writer.startWriting() else {
            reader.cancelReading()
            throw MixError.writer(writer.error?.localizedDescription ?? "Start")
        }
        writer.startSession(atSourceTime: .zero)

        let state = PumpState(deadline: deadline)
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            let group = DispatchGroup()
            for (i, pump) in pumps.enumerated() {
                group.enter()
                pump.run(on: DispatchQueue(label: "de.birkgroup.knips.mix.\(i)", qos: .userInitiated), state: state) { group.leave() }
            }
            group.notify(queue: .global(qos: .userInitiated)) { done.resume() }
        }

        func discard() {
            if reader.status == .reading { reader.cancelReading() }
            writer.cancelWriting()
            try? FileManager.default.removeItem(at: destination)
        }
        if state.timedOut {
            discard()
            throw MixError.deadline
        }
        if reader.status == .failed {
            discard()
            throw MixError.reader(reader.error?.localizedDescription ?? "Lesen")
        }
        if writer.status == .failed || state.appendFailed {
            let message = writer.error?.localizedDescription ?? "Schreiben"
            discard()
            throw MixError.writer(message)
        }
        writer.endSession(atSourceTime: duration)
        await writer.finishWriting()
        guard writer.status == .completed else {
            let message = writer.error?.localizedDescription ?? "Abschluss"
            try? FileManager.default.removeItem(at: destination)
            throw MixError.writer(message)
        }
        return Result(mixedTracks: audio.count, seconds: Date().timeIntervalSince(started))
    }

    /// Kopie des PCM-Blocks mit `softLimit` auf jedem Wert (Float32, verschränkt). Die Daten des Readers bleiben unberührt.
    private static func limited(_ buffer: CMSampleBuffer) -> CMSampleBuffer? {
        guard let source = CMSampleBufferGetDataBuffer(buffer), let format = CMSampleBufferGetFormatDescription(buffer) else { return nil }
        let length = CMBlockBufferGetDataLength(source)
        var block: CMBlockBuffer?
        guard length > 0,
              CMBlockBufferCreateWithMemoryBlock(allocator: kCFAllocatorDefault, memoryBlock: nil, blockLength: length,
                                                 blockAllocator: kCFAllocatorDefault, customBlockSource: nil, offsetToData: 0,
                                                 dataLength: length, flags: kCMBlockBufferAssureMemoryNowFlag,
                                                 blockBufferOut: &block) == kCMBlockBufferNoErr,
              let block else { return nil }
        var pointer: UnsafeMutablePointer<CChar>?
        guard CMBlockBufferGetDataPointer(block, atOffset: 0, lengthAtOffsetOut: nil, totalLengthOut: nil,
                                          dataPointerOut: &pointer) == kCMBlockBufferNoErr, let pointer,
              CMBlockBufferCopyDataBytes(source, atOffset: 0, dataLength: length, destination: pointer) == kCMBlockBufferNoErr
        else { return nil }
        let samples = UnsafeMutableBufferPointer(start: UnsafeMutableRawPointer(pointer).assumingMemoryBound(to: Float.self),
                                                 count: length / MemoryLayout<Float>.size)
        for i in samples.indices { samples[i] = softLimit(samples[i]) }
        var out: CMSampleBuffer?
        guard CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            allocator: kCFAllocatorDefault, dataBuffer: block, formatDescription: format,
            sampleCount: CMSampleBufferGetNumSamples(buffer), presentationTimeStamp: buffer.presentationTimeStamp,
            packetDescriptions: nil, sampleBufferOut: &out) == noErr else { return nil }
        return out
    }

    // MARK: Pumpe

    /// Zustand über alle Spuren hinweg (mehrere Queues).
    private final class PumpState: @unchecked Sendable {
        private let lock = NSLock()
        private let deadline: Date?
        private var _timedOut = false
        private var _appendFailed = false
        init(deadline: Date?) { self.deadline = deadline }

        var timedOut: Bool { lock.withLock { _timedOut } }
        var appendFailed: Bool { lock.withLock { _appendFailed } }
        /// Abbrechen: Frist überschritten oder eine Spur ließ sich nicht schreiben.
        var shouldStop: Bool {
            lock.withLock {
                if !_timedOut, let deadline, Date() > deadline { _timedOut = true }
                return _timedOut || _appendFailed
            }
        }
        func failAppend() { lock.withLock { _appendFailed = true } }
    }

    private struct Pump: @unchecked Sendable {
        let output: AVAssetReaderOutput
        let input: AVAssetWriterInput
        let transform: ((CMSampleBuffer) -> CMSampleBuffer?)?

        /// Kopiert, solange der Writer annimmt; `done` genau einmal, wenn die Spur fertig ist (oder abgebrochen).
        func run(on queue: DispatchQueue, state: PumpState, done: @escaping () -> Void) {
            var finished = false   // nur auf `queue`
            func finish() {
                guard !finished else { return }
                finished = true
                input.markAsFinished()
                done()
            }
            input.requestMediaDataWhenReady(on: queue) {
                while !finished, input.isReadyForMoreMediaData {
                    // Der Reader wird erst nach allen Spuren abgebrochen: `cancelReading` aus zwei Queues zugleich stürzt ab.
                    if state.shouldStop { return finish() }
                    guard let buffer = output.copyNextSampleBuffer() else { return finish() }
                    // Leere Markierungen (z. B. Ende einer Lücke) tragen keine Daten.
                    if CMSampleBufferGetNumSamples(buffer) == 0 { continue }
                    guard let ready = transform.map({ $0(buffer) }) ?? buffer, input.append(ready) else {
                        state.failAppend()
                        return finish()
                    }
                }
            }
        }
    }
}
