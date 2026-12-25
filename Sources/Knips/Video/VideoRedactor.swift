import AVFoundation
import CoreImage
import ImageIO
import UniformTypeIdentifiers
import Vision

/// Thread-sicherer Stand der Zensurfelder — die Videokomposition liest ihn pro Frame.
final class RedactionState: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [VideoRedaction] = []
    let pixelBlock: CGFloat
    let blurRadius: CGFloat

    init(scale: CGFloat) {
        pixelBlock = max(10, (12 * scale).rounded())
        blurRadius = 14 * scale
    }

    func set(_ redactions: [VideoRedaction]) {
        lock.lock(); items = redactions; lock.unlock()
    }

    /// Aktive Felder mit ihrer Position zu diesem Zeitpunkt (mitlaufende Balken interpoliert).
    func active(at t: Double) -> [VideoRedaction] {
        lock.lock(); defer { lock.unlock() }
        return items.filter { t >= $0.start - 0.0005 && t <= $0.end + 0.0005 }.map { r in
            var moved = r
            moved.rect = r.rect(at: t)
            return moved
        }
    }
}

enum VideoRedactor {
    static func apply(_ redactions: [VideoRedaction], to image: CIImage, state: RedactionState) -> CIImage {
        let extent = image.extent
        var output = image
        var pixelated: CIImage?
        var blurred: CIImage?
        for r in redactions {
            let ciRect = CGRect(x: extent.minX + r.rect.minX, y: extent.maxY - r.rect.maxY, width: r.rect.width, height: r.rect.height)
                .integral.intersection(extent)
            guard !ciRect.isNull, ciRect.width > 0, ciRect.height > 0 else { continue }
            let patch: CIImage
            switch r.style {
            case .pixelate:
                if pixelated == nil {
                    pixelated = image.clampedToExtent()
                        .applyingFilter("CIPixellate", parameters: [kCIInputScaleKey: state.pixelBlock, kCIInputCenterKey: CIVector(x: 0, y: 0)])
                }
                patch = pixelated!.cropped(to: ciRect)
            case .blur:
                if blurred == nil {
                    blurred = image.clampedToExtent().applyingFilter("CIGaussianBlur", parameters: [kCIInputRadiusKey: state.blurRadius])
                }
                patch = blurred!.cropped(to: ciRect)
            case .solid:
                patch = CIImage(color: CIColor(red: 0.06, green: 0.06, blue: 0.06)).cropped(to: ciRect)
            }
            output = patch.composited(over: output)
        }
        return output.cropped(to: extent)
    }

    static func composition(for asset: AVAsset, state: RedactionState) -> AVVideoComposition {
        AVMutableVideoComposition(asset: asset) { request in
            let source = request.sourceImage
            let active = state.active(at: request.compositionTime.seconds)
            if active.isEmpty {
                request.finish(with: source, context: nil)
            } else {
                request.finish(with: apply(active, to: source, state: state), context: nil)
            }
        }
    }

    // MARK: Export

    enum ExportError: LocalizedError {
        case session, failed(String), gif
        var errorDescription: String? {
            switch self {
            case .session: "Der Export konnte nicht vorbereitet werden."
            case .failed(let s): "Export fehlgeschlagen: \(s)"
            case .gif: "Die GIF-Datei konnte nicht geschrieben werden."
            }
        }
    }

    static func exportMP4(asset: AVAsset, state: RedactionState, range: CMTimeRange, to url: URL,
                          progress: @escaping @Sendable (Double) -> Void) async throws {
        try? FileManager.default.removeItem(at: url)
        // HEVC-Aufnahmen bleiben HEVC (kleiner), alles andere wird H.264.
        let isHEVC = (try? await asset.loadTracks(withMediaType: .video).first?.load(.formatDescriptions).first)
            .flatMap { $0 }.map { CMFormatDescriptionGetMediaSubType($0) == kCMVideoCodecType_HEVC } ?? false
        guard let session = AVAssetExportSession(asset: asset, presetName: isHEVC ? AVAssetExportPresetHEVCHighestQuality : AVAssetExportPresetHighestQuality)
        else { throw ExportError.session }
        session.outputURL = url
        session.outputFileType = .mp4
        session.timeRange = range
        session.videoComposition = composition(for: asset, state: state)
        session.shouldOptimizeForNetworkUse = true
        let box = SessionBox(session)
        let poll = Task.detached {
            while !Task.isCancelled {
                progress(Double(box.session.progress))
                try? await Task.sleep(nanoseconds: 100_000_000)
            }
        }
        await withTaskCancellationHandler {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                box.start { cont.resume() }
            }
        } onCancel: {
            box.cancel()
        }
        poll.cancel()
        if session.status != .completed {
            // Halbe Datei nie liegen lassen.
            try? FileManager.default.removeItem(at: url)
            if session.status == .cancelled || Task.isCancelled { throw CancellationError() }
            throw ExportError.failed(session.error?.localizedDescription ?? "Status \(session.status.rawValue)")
        }
        progress(1)
    }

    static func exportGIF(asset: AVAsset, state: RedactionState, range: CMTimeRange, fps: Int, width: Int, to url: URL,
                          progress: @escaping @Sendable (Double) -> Void) async throws -> CGSize {
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.videoComposition = composition(for: asset, state: state)
        generator.maximumSize = CGSize(width: width, height: width * 4)
        let tolerance = CMTime(value: 1, timescale: CMTimeScale(fps * 2))
        generator.requestedTimeToleranceBefore = tolerance
        generator.requestedTimeToleranceAfter = tolerance
        let start = range.start.seconds, duration = range.duration.seconds
        let count = max(1, Int((duration * Double(fps)).rounded(.down)))
        try? FileManager.default.removeItem(at: url)
        guard let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.gif.identifier as CFString, count, nil) else { throw ExportError.gif }
        CGImageDestinationSetProperties(dest, [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFLoopCount: 0]] as CFDictionary)
        let delay = 1.0 / Double(fps)
        func props(_ d: Double) -> CFDictionary {
            [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFDelayTime: d, kCGImagePropertyGIFUnclampedDelayTime: d]] as CFDictionary
        }
        // Unveränderte Bilder (Bildschirmaufnahmen stehen oft still) nicht wiederholen,
        // sondern die Anzeigedauer des vorigen Bildes verlängern.
        var pending: (image: CGImage, signature: ExactSignature, duration: Double)?
        var size = CGSize.zero
        var written = 0
        for i in 0..<count {
            try Task.checkCancellation()
            let t = CMTime(seconds: start + Double(i) * delay, preferredTimescale: 600)
            let image = try await generator.image(at: t).image
            size = CGSize(width: image.width, height: image.height)
            let signature = ExactSignature(image)
            if let p = pending, p.signature.matches(signature) {
                pending?.duration += delay
            } else {
                if let p = pending { CGImageDestinationAddImage(dest, p.image, props(p.duration)); written += 1 }
                pending = (image, signature, delay)
            }
            progress(Double(i + 1) / Double(count))
        }
        if let p = pending { CGImageDestinationAddImage(dest, p.image, props(p.duration)); written += 1 }
        guard CGImageDestinationFinalize(dest) else { throw ExportError.gif }
        Log.info("GIF: \(written) von \(count) Bildern geschrieben")
        return size
    }

    // MARK: Auto-Zensur

    #if KNIPS_DEV
    /// Nur Selbsttest: wie viele Einzelbilder wirklich gelesen wurden.
    nonisolated(unsafe) static var debugRecognizedFrames = 0
    #endif

    /// Texterkennung auf Einzelbildern (alle `step` Sekunden), Treffer werden zu Zeitbereichen verbunden.
    static func detect(asset: AVAsset, range: CMTimeRange, step: Double, style: RedactStyle,
                       kinds: Set<SensitiveDetector.Kind> = Set(SensitiveDetector.Kind.allCases),
                       progress: @escaping @Sendable (Double) -> Void) async throws -> [VideoRedaction] {
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.requestedTimeToleranceBefore = .zero
        generator.requestedTimeToleranceAfter = .zero
        // Gleiche Obergrenze wie bei Bildern: Erkennung bleibt gut, Laufzeit fällt drastisch.
        generator.maximumSize = CGSize(width: SensitiveDetector.ocrMaxPixel, height: SensitiveDetector.ocrMaxPixel)
        let fullSize = try await VideoInfo.pixelSize(of: asset)
        let start = range.start.seconds, end = range.end.seconds
        let samples = max(1, Int(((end - start) / step).rounded(.up)) + 1)

        struct Track { var rect: CGRect; var text: String; var first: Double; var last: Double }
        var open: [Track] = []
        var done: [Track] = []
        var readable = 0
        var lastSignature: FrameSignature?
        var lastFindings: [SensitiveDetector.Finding]?
        for i in 0..<samples {
            try Task.checkCancellation()
            let t = min(end, start + Double(i) * step)
            guard let frame = try? await generator.image(at: CMTime(seconds: t, preferredTimescale: 600)).image else { continue }
            readable += 1
            // Bildschirmaufnahmen stehen oft still: unverändertes Bild → Funde vom letzten Mal übernehmen.
            let signature = FrameSignature(frame)
            let findings: [SensitiveDetector.Finding]
            if let last = lastSignature, let cached = lastFindings, signature.matches(last) {
                findings = cached
            } else {
                #if KNIPS_DEV
                debugRecognizedFrames += 1
                #endif
                let f = frame.width == Int(fullSize.width) ? 1 : fullSize.width / CGFloat(frame.width)
                findings = try SensitiveDetector.detectSync(in: frame, kinds: kinds).map {
                    SensitiveDetector.Finding(rect: CGRect(x: $0.rect.minX * f, y: $0.rect.minY * f, width: $0.rect.width * f, height: $0.rect.height * f),
                                              kind: $0.kind, text: $0.text)
                }
            }
            lastSignature = signature
            lastFindings = findings
            var seen = Set<Int>()
            for f in findings {
                if let idx = open.firstIndex(where: { $0.text == f.text && iou($0.rect, f.rect) > 0.3 }) {
                    open[idx].last = t
                    open[idx].rect = open[idx].rect.union(f.rect)
                    seen.insert(idx)
                } else {
                    open.append(Track(rect: f.rect, text: f.text, first: t, last: t))
                    seen.insert(open.count - 1)
                }
            }
            var still: [Track] = []
            for (idx, track) in open.enumerated() {
                if seen.contains(idx) { still.append(track) } else { done.append(track) }
            }
            open = still
            progress(Double(i + 1) / Double(samples))
        }
        guard readable > 0 else { throw ExportError.failed("Das Video lässt sich nicht lesen") }
        done.append(contentsOf: open)
        // Zwischen zwei Stichproben kann der Text schon/noch sichtbar sein — Zeitbereich großzügig erweitern.
        return done.map { track in
            let pad = track.rect.height * 0.25
            return VideoRedaction(rect: track.rect.insetBy(dx: -pad, dy: -pad), start: max(start, track.first - step),
                                  end: min(end, track.last + step), style: style, auto: true)
        }
    }

    // MARK: Mitlaufende Balken

    /// Verfolgt den Bildinhalt unter `rect` (gesetzt bei `at`) vorwärts bis `end` und rückwärts bis `start`.
    /// Größe bleibt fest, nur die Position folgt — so wächst oder schrumpft der Balken nie unbemerkt.
    static func track(asset: AVAsset, rect: CGRect, at t0: Double, start: Double, end: Double, videoSize: CGSize,
                      progress: @escaping @Sendable (Double) -> Void) async throws -> [VideoRedaction.TrackPoint] {
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.requestedTimeToleranceBefore = .zero
        generator.requestedTimeToleranceAfter = .zero
        generator.maximumSize = CGSize(width: 1280, height: 1280)
        let fps = Double((try? await asset.loadTracks(withMediaType: .video).first?.load(.nominalFrameRate)) ?? 30)
        let step = 1.0 / max(15, min(60, fps))   // jedes Bild: kleine Sprünge verfolgt Vision zuverlässig
        let forward = Array(stride(from: t0 + step, through: end, by: step))
        let backward = Array(stride(from: t0 - step, through: start, by: -step))
        let total = Double(max(1, forward.count + backward.count))
        var done = 0.0

        func normalized(_ r: CGRect) -> CGRect {
            CGRect(x: r.minX / videoSize.width, y: 1 - r.maxY / videoSize.height, width: r.width / videoSize.width, height: r.height / videoSize.height)
        }
        func run(_ times: [Double]) async throws -> [VideoRedaction.TrackPoint] {
            var observation = VNDetectedObjectObservation(boundingBox: normalized(rect))
            let handler = VNSequenceRequestHandler()
            var points: [VideoRedaction.TrackPoint] = []
            var current = rect
            for t in times {
                try Task.checkCancellation()
                defer { done += 1; progress(done / total) }
                guard let frame = try? await generator.image(at: CMTime(seconds: t, preferredTimescale: 600)).image else { continue }
                let request = VNTrackObjectRequest(detectedObjectObservation: observation)
                request.trackingLevel = .accurate
                try? handler.perform([request], on: frame)
                if let result = request.results?.first as? VNDetectedObjectObservation, result.confidence > 0.3 {
                    observation = result
                    let b = result.boundingBox
                    let center = CGPoint(x: b.midX * videoSize.width, y: (1 - b.midY) * videoSize.height)
                    current = CGRect(x: center.x - rect.width / 2, y: center.y - rect.height / 2, width: rect.width, height: rect.height)
                }
                // Verloren: an der letzten sicheren Stelle stehen bleiben.
                points.append(.init(time: t, rect: current))
            }
            return points
        }
        let ahead = try await run(forward)
        let behind = try await run(backward)
        let points = (behind.reversed() + [.init(time: t0, rect: rect)] + ahead).sorted { $0.time < $1.time }
        // Vision läuft bei schnellem Scrollen etwas hinterher (gemessen ~20 px bei 4 px/Bild):
        // Balken in Bewegungsrichtung um das Sechsfache der Geschwindigkeit pro Bild vergrößern.
        return points.indices.map { i in
            let prev = points[max(0, i - 1)].rect, next = points[min(points.count - 1, i + 1)].rect
            let frames = Double(min(points.count - 1, i + 1) - max(0, i - 1))
            guard frames > 0 else { return points[i] }
            let vx = abs(next.midX - prev.midX) / frames, vy = abs(next.midY - prev.midY) / frames
            let r = points[i].rect
            let grown = r.insetBy(dx: -min(vx * 6, r.width), dy: -min(vy * 6, r.height))
            return .init(time: points[i].time, rect: grown)
        }
    }

    private static func iou(_ a: CGRect, _ b: CGRect) -> CGFloat {
        let i = a.intersection(b)
        guard !i.isNull else { return 0 }
        let inter = i.width * i.height
        return inter / (a.width * a.height + b.width * b.height - inter)
    }
}

/// AVAssetExportSession ist nicht Sendable; der Fortschritt wird nur gelesen. Start und Abbruch nacheinander: Ein
/// Export, der vor dem Start abgebrochen wurde, darf nicht mehr starten (AVFoundation wirft sonst eine Ausnahme).
private final class SessionBox: @unchecked Sendable {
    let session: AVAssetExportSession
    private let lock = NSLock()
    private var started = false
    private var cancelled = false

    init(_ s: AVAssetExportSession) { session = s }

    func start(_ done: @escaping @Sendable () -> Void) {
        lock.lock()
        defer { lock.unlock() }
        guard !cancelled else { return done() }
        started = true
        session.exportAsynchronously(completionHandler: done)
    }

    func cancel() {
        lock.lock()
        defer { lock.unlock() }
        cancelled = true
        if started { session.cancelExport() }
    }
}

/// Graustufenbild (512×288) zum Erkennen unveränderter Bilder vor der Texterkennung. Verglichen wird Punkt für Punkt,
/// nicht im Mittel: Eine einzelne neu getippte Zeile verändert den Mittelwert kaum, soll aber sicher gelesen werden.
/// Kompressionsrauschen bleibt unter 20 Helligkeitsstufen; im Zweifel wird einmal zu oft erkannt.
struct FrameSignature {
    let pixels: [UInt8]

    init(_ image: CGImage) {
        let w = 512, h = 288
        var buffer = [UInt8](repeating: 0, count: w * h)
        // Der Zeiger gilt nur innerhalb des Blocks — der Kontext darf ihn nicht überleben.
        buffer.withUnsafeMutableBytes { raw in
            guard let ctx = CGContext(data: raw.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w,
                                      space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue) else { return }
            ctx.interpolationQuality = .medium
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        }
        pixels = buffer
    }

    func matches(_ other: FrameSignature) -> Bool {
        guard pixels.count == other.pixels.count else { return false }
        return pixels.withUnsafeBufferPointer { a in
            other.pixels.withUnsafeBufferPointer { b in
                for i in a.indices where abs(Int(a[i]) - Int(b[i])) > 20 { return false }
                return true
            }
        }
    }
}

/// Vergleich auf 160×90 Graustufen: Kompressionsrauschen bleibt unter 24 Helligkeitsstufen, ein
/// bewegter Mauszeiger oder ein getipptes Zeichen liegt deutlich darüber und gilt als Änderung.
struct ExactSignature {
    let pixels: [UInt8]

    init(_ image: CGImage) {
        let w = 160, h = 90
        var buffer = [UInt8](repeating: 0, count: w * h)
        buffer.withUnsafeMutableBytes { raw in
            guard let ctx = CGContext(data: raw.baseAddress, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w,
                                      space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue) else { return }
            ctx.interpolationQuality = .low
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        }
        pixels = buffer
    }

    func matches(_ other: ExactSignature) -> Bool {
        guard pixels.count == other.pixels.count else { return false }
        for i in pixels.indices where abs(Int(pixels[i]) - Int(other.pixels[i])) > 24 { return false }
        return true
    }
}
