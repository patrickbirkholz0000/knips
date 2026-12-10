#if KNIPS_DEV
import AVFoundation
import CoreVideo

private typealias CheckFailed = SelfTest.CheckFailed

/// `--selftest audiomix <ordner>`: Ton einer Aufnahme ohne Bildschirm und ohne Mikrofon. Baut Aufnahmen wie
/// `ScreenRecorder` sie schreibt (Bild, Computerton Stereo, Mikrofon über `AudioFeed`, Zeitstempel einer Host-Uhr,
/// Float-PCM nicht verschränkt wie bei ScreenCaptureKit), mischt sie mit `AudioMixdown` und hört nach (Goertzel je
/// Frequenz): genau eine Tonspur, beide Quellen in beiden Kanälen, Anfang und Lücke an der richtigen Stelle, Pegel
/// unverändert, Summe zweier lauter Quellen ohne Übersteuerung, Bild unverändert, Quelle ohne einen Block, Frist greift.
/// Dazu `AudioFeed` an einer Attrappe (Lücke, Überlappung, verworfener Block) und Mono aus 14 Kanälen mit 24 Bit wie
/// bei einem Audio-Interface. `audiomix lang` misst zusätzlich 30 Minuten.
extension SelfTest {
    static func audioMix(_ out: URL, long: Bool) async throws {
        var problems: [String] = []
        AudioMixCheck.limiter(&problems)
        AudioMixCheck.monoDownmix(&problems)
        AudioMixCheck.feedTimeline(&problems)
        try await AudioMixCheck.syncAndChannels(out, &problems)
        try await AudioMixCheck.silentSource(out, &problems)
        try await AudioMixCheck.levels(out, &problems)
        try await AudioMixCheck.deadline(out, &problems)
        if long { try await AudioMixCheck.long(out, &problems) }
        if !problems.isEmpty { throw CheckFailed(message: problems.joined(separator: "; ")) }
    }
}

enum AudioMixCheck {
    static let rate = 48_000

    // MARK: Begrenzer

    static func limiter(_ problems: inout [String]) {
        let f = AudioMixdown.softLimit
        var previous = -Float.infinity, worstJump: Float = 0
        var x: Float = -4
        while x <= 4 {
            let y = f(x)
            // Steigend; in der Sättigung (Float) dürfen Nachbarn gleich sein.
            if y < previous || (abs(x) < 1.5 && y == previous) { problems.append("Begrenzer nicht steigend bei \(x)"); break }
            if abs(y) > AudioMixdown.ceiling { problems.append("Begrenzer über \(AudioMixdown.ceiling) bei \(x)"); break }
            if abs(x) <= AudioMixdown.knee, y != x { problems.append("Begrenzer ändert \(x) unterhalb des Knies"); break }
            if f(-x) != -y { problems.append("Begrenzer nicht symmetrisch bei \(x)"); break }
            if previous.isFinite { worstJump = max(worstJump, y - previous) }
            previous = y
            x += 0.0005
        }
        // Stetig: kein Sprung größer als die Schrittweite.
        if worstJump > 0.00051 { problems.append("Begrenzer springt um \(worstJump)") }
        print("  Begrenzer: unverändert bis \(AudioMixdown.knee), 1,4 → \(String(format: "%.3f", f(1.4))), 4 → \(String(format: "%.4f", f(4)))")
    }

    // MARK: Mono fürs Mikrofon

    /// Interface mit 14 Kanälen, 24 Bit gepackt, verschränkt (so liefert manches USB-Audio-Interface über ScreenCaptureKit):
    /// Kanäle 1–4 tragen dasselbe, Kanal 5 etwas anderes. Der Writer allein summierte alle zu Mono (vierfach laut).
    /// Erwartet: Mittel aus Kanal 1 und 2. Dazu Stereo Float nicht verschränkt, Stereo 16 Bit und Mono Float.
    static func monoDownmix(_ problems: inout [String]) {
        func check(_ name: String, channels: Int, bits: Int, float: Bool, nonInterleaved: Bool, values: [Float], expected: Float) {
            let frames = 256
            let bytes = bits / 8
            let bpf = nonInterleaved ? bytes : bytes * channels
            var asbd = AudioStreamBasicDescription(
                mSampleRate: 48_000, mFormatID: kAudioFormatLinearPCM,
                mFormatFlags: (float ? kAudioFormatFlagIsFloat : kAudioFormatFlagIsSignedInteger) | kAudioFormatFlagIsPacked
                    | (nonInterleaved ? kAudioFormatFlagIsNonInterleaved : 0),
                mBytesPerPacket: UInt32(bpf), mFramesPerPacket: 1, mBytesPerFrame: UInt32(bpf),
                mChannelsPerFrame: UInt32(channels), mBitsPerChannel: UInt32(bits), mReserved: 0)
            var desc: CMAudioFormatDescription?
            CMAudioFormatDescriptionCreate(allocator: nil, asbd: &asbd, layoutSize: 0, layout: nil, magicCookieSize: 0,
                                           magicCookie: nil, extensions: nil, formatDescriptionOut: &desc)
            var data = [UInt8](repeating: 0, count: frames * bytes * channels)
            func put(_ v: Float, at offset: Int) {
                if float {
                    withUnsafeBytes(of: v) { for i in 0..<4 { data[offset + i] = $0[i] } }
                } else {
                    let full = Int64((Double(v) * Double(1 << (bits - 1))).rounded())
                    for i in 0..<bytes { data[offset + i] = UInt8(truncatingIfNeeded: full >> (8 * i)) }
                }
            }
            for f in 0..<frames {
                for ch in 0..<channels {
                    let offset = nonInterleaved ? (ch * frames + f) * bytes : f * bpf + ch * bytes
                    put(ch < values.count ? values[ch] : 0, at: offset)
                }
            }
            var block: CMBlockBuffer?
            CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil, blockLength: data.count, blockAllocator: nil,
                                               customBlockSource: nil, offsetToData: 0, dataLength: data.count,
                                               flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block)
            data.withUnsafeBytes { _ = CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block!, offsetIntoDestination: 0, dataLength: data.count) }
            var buffer: CMSampleBuffer?
            CMAudioSampleBufferCreateReadyWithPacketDescriptions(allocator: nil, dataBuffer: block!, formatDescription: desc!,
                                                                 sampleCount: frames, presentationTimeStamp: CMTime(value: 4800, timescale: 48_000),
                                                                 packetDescriptions: nil, sampleBufferOut: &buffer)
            guard let buffer, let mono = PCMBuffers.monoFromFirstTwo(buffer),
                  let monoDesc = CMSampleBufferGetFormatDescription(mono),
                  let monoASBD = CMAudioFormatDescriptionGetStreamBasicDescription(monoDesc)?.pointee,
                  let monoBlock = CMSampleBufferGetDataBuffer(mono) else {
                problems.append("Mono \(name): keine Umwandlung")
                return
            }
            var out = [Float](repeating: 0, count: CMBlockBufferGetDataLength(monoBlock) / 4)
            out.withUnsafeMutableBytes { _ = CMBlockBufferCopyDataBytes(monoBlock, atOffset: 0, dataLength: $0.count, destination: $0.baseAddress!) }
            let ok = monoASBD.mChannelsPerFrame == 1 && monoASBD.mFormatFlags & kAudioFormatFlagIsFloat != 0
                && out.count == frames && out.allSatisfy { abs($0 - expected) < 0.0005 }
                && CMSampleBufferGetNumSamples(mono) == frames && mono.presentationTimeStamp == buffer.presentationTimeStamp
            print("  Mono \(name): \(String(format: "%.4f", out.first ?? .nan)) (soll \(expected))\(ok ? "" : " FALSCH")")
            if !ok { problems.append("Mono \(name): \(out.first ?? .nan) statt \(expected)") }
        }
        check("14 Kanäle, 24 Bit (1–4 gleich, 5 anders)", channels: 14, bits: 24, float: false, nonInterleaved: false,
              values: [0.2, 0.2, 0.2, 0.2, 0.5], expected: 0.2)
        check("14 Kanäle, 24 Bit, nur Kanal 2", channels: 14, bits: 24, float: false, nonInterleaved: false,
              values: [0, -0.4], expected: -0.2)
        check("Stereo Float nicht verschränkt", channels: 2, bits: 32, float: true, nonInterleaved: true, values: [0.3, 0.1], expected: 0.2)
        check("Stereo 16 Bit", channels: 2, bits: 16, float: false, nonInterleaved: false, values: [0.5, 0.5], expected: 0.5)
        check("Mono 32 Bit Ganzzahl", channels: 1, bits: 32, float: false, nonInterleaved: false, values: [-0.25], expected: -0.25)
    }

    // MARK: Zubringer

    /// `AudioFeed` an einer Attrappe: Blöcke zu 20 ms. Lücke von 0,5 s, doppelter Block, Block 5 ms zu früh
    /// (innerhalb der Toleranz), ein Block bei nicht bereitem Writer (wartet, geht nicht verloren), 60 Blöcke bei nicht
    /// bereitem Writer (die ältesten 10 fallen aus der Schlange, an ihrer Stelle Stille), Versatz um 15 ms. Erwartet:
    /// Abweichung vom Zeitstempel nie über der Toleranz, Stille genau für die Lücken, Ende am letzten Block.
    static func feedTimeline(_ problems: inout [String]) {
        let sink = FakeAudioSink()
        let feed = AudioFeed(sink: sink, mono: false)
        let block = 960
        func deliver(_ index: Int, shift: Double = 0) {
            let start = CMTime(value: CMTimeValue(1000 * rate + index * block), timescale: CMTimeScale(rate))
            let pts = CMTimeAdd(start, CMTime(seconds: shift, preferredTimescale: CMTimeScale(rate)))
            guard let buffer = TestMedia.pcmBuffer(TestTrack(channels: 2, segments: []) { _ in 0.1 }, start: 0, count: block, pts: pts) else { return }
            if !feed.append(buffer) { problems.append("Zubringer: Writer-Fehler gemeldet") }
        }
        for i in 0..<50 { deliver(i) }
        for i in 75..<101 { deliver(i) }      // Lücke 50..74 (0,5 s)
        deliver(100)                          // doppelt → ganz abgeschnitten
        deliver(101, shift: -0.005)           // 5 ms zu früh → bleibt lückenlos
        for i in 102..<110 { deliver(i) }
        sink.ready = false
        deliver(110)                          // wartet
        sink.ready = true
        for i in 111..<130 { deliver(i) }
        sink.ready = false
        for i in 130..<190 { deliver(i) }     // Schlange läuft über: 130–139 fallen weg
        sink.ready = true
        for i in 190..<200 { deliver(i, shift: 0.015) }   // 15 ms später → Stille davor
        let silent = Double(sink.appended.filter(\.silent).reduce(0) { $0 + $1.frames }) / Double(rate)
        // Der Writer reiht lückenlos aneinander: Wo landet jeder Block, und wie weit liegt das von seinem Zeitstempel?
        var position = sink.appended.first?.start ?? 0, worst = 0
        for piece in sink.appended {
            worst = max(worst, abs(piece.start - position))
            position += piece.frames
        }
        let end = Double(position) / Double(rate)
        let expectedEnd = Double(200 * block) / Double(rate) + 0.015
        let worstMs = Double(worst) / Double(rate) * 1000
        print(String(format: "  Zubringer: %d Blöcke, Stille %.3f s (soll 0,715), abgeschnitten %.3f s (soll 0,020), aus der Schlange %.3f s (soll 0,200), größte Abweichung %.1f ms (höchstens %.0f), Ende %.4f s (soll %.4f)",
                     sink.appended.count, silent, feed.trimmedSeconds, feed.droppedSeconds, worstMs, AudioFeed.tolerance * 1000, end, expectedEnd))
        if abs(silent - 0.715) > 0.001 || abs(feed.trimmedSeconds - 0.02) > 0.001 || abs(feed.droppedSeconds - 0.2) > 0.001
            || worstMs > AudioFeed.tolerance * 1000 || abs(end - expectedEnd) > 0.0001 {
            problems.append("Zubringer: Stille \(silent), abgeschnitten \(feed.trimmedSeconds), verworfen \(feed.droppedSeconds), Abweichung \(worstMs) ms, Ende \(end)")
        }
    }

    // MARK: Gleichlauf und Kanäle

    /// Computerton (Stereo, 440 Hz) von 0 bis 3 s mit einer Lücke ohne Puffer von 1,4 bis 1,9 s — so liefert
    /// ScreenCaptureKit, wenn nichts zu hören ist. Mikrofon (Mono, 1000 Hz) erst ab 0,5 s bis 2,5 s.
    static func syncAndChannels(_ out: URL, _ problems: inout [String]) async throws {
        let src = out.appendingPathComponent("mix-spuren.mp4"), dst = out.appendingPathComponent("mix-gemischt.mp4")
        let system = TestTrack(channels: 2, segments: [(0, 1.4), (1.9, 3.0)]) { Float(0.3 * sin(2 * .pi * 440 * $0)) }
        // Mikrofon als Stereo mit gleichen Kanälen (wie viele USB-Mikrofone): Mono über `AudioFeed` bleibt bei 0,3.
        let mic = TestTrack(channels: 2, mono: true, segments: [(0.5, 2.5)]) { Float(0.3 * sin(2 * .pi * 1000 * $0)) }
        try await TestMedia.write(to: src, seconds: 3, tracks: [mic, system])
        let srcInfo = try await MediaInfo.read(src)
        let result = try await AudioMixdown.mix(src, to: dst)
        let info = try await MediaInfo.read(dst)
        print("  Vorher: \(srcInfo.audioTracks) Tonspuren, \(srcInfo.videoFrames) Bilder, \(String(format: "%.3f", srcInfo.duration)) s · "
              + "nachher: \(info.audioTracks) Tonspur, \(info.videoFrames) Bilder, \(String(format: "%.3f", info.duration)) s, "
              + "\(info.channels) Kanäle · gemischt \(result.mixedTracks) Spuren in \(String(format: "%.2f", result.seconds)) s")
        if srcInfo.audioTracks != 2 { problems.append("Testaufnahme hat \(srcInfo.audioTracks) statt 2 Tonspuren") }
        if info.audioTracks != 1 || result.mixedTracks != 2 { problems.append("\(info.audioTracks) Tonspuren nach dem Mischen (gemischt: \(result.mixedTracks))") }
        if info.videoFrames != srcInfo.videoFrames { problems.append("Bilder \(srcInfo.videoFrames) → \(info.videoFrames)") }
        if abs(info.duration - srcInfo.duration) > 0.05 { problems.append("Dauer \(srcInfo.duration) → \(info.duration)") }
        if info.channels != 2 { problems.append("\(info.channels) Kanäle statt 2") }

        let pcm = try await PCM.read(dst)
        func level(_ hz: Double, _ a: Double, _ b: Double, _ ch: Int) -> Double { pcm.tone(hz, from: a, to: b, channel: ch) }
        // (Zeitfenster, 440 erwartet, 1000 erwartet)
        let windows: [(Double, Double, Bool, Bool)] = [
            (0.10, 0.40, true, false), (0.65, 1.30, true, true), (1.50, 1.80, false, true),
            (2.00, 2.40, true, true), (2.60, 2.90, true, false),
        ]
        var table: [String] = []
        for (a, b, want440, want1000) in windows {
            for ch in 0..<2 {
                let l440 = level(440, a, b, ch), l1000 = level(1000, a, b, ch)
                table.append(String(format: "%.2f–%.2f s K%d: 440 Hz %.3f · 1000 Hz %.3f", a, b, ch + 1, l440, l1000))
                // Erwartet: Amplitude 0,3 (±15 %), sonst praktisch nichts.
                for (hz, got, want) in [(440, l440, want440), (1000, l1000, want1000)] {
                    if want, abs(got - 0.3) > 0.045 { problems.append(String(format: "%d Hz bei %.2f–%.2f s Kanal %d: %.3f statt 0,3", hz, a, b, ch + 1, got)) }
                    if !want, got > 0.02 { problems.append(String(format: "%d Hz bei %.2f–%.2f s Kanal %d hörbar (%.3f), sollte still sein", hz, a, b, ch + 1, got)) }
                }
            }
        }
        table.forEach { print("    \($0)") }
        // Einsätze: Mikrofon bei 0,5 s, Computerton nach der Lücke bei 1,9 s.
        let micOnset = pcm.onset(1000, after: 0.2, level: 0.15), systemBack = pcm.onset(440, after: 1.6, level: 0.15)
        print(String(format: "  Einsatz Mikrofon %.3f s (soll 0,500), Computerton nach der Lücke %.3f s (soll 1,900)", micOnset ?? -1, systemBack ?? -1))
        if let t = micOnset, abs(t - 0.5) <= 0.02 {} else { problems.append("Mikrofon setzt bei \(micOnset.map { String(format: "%.3f", $0) } ?? "–") s statt 0,5 s ein") }
        if let t = systemBack, abs(t - 1.9) <= 0.02 {} else { problems.append("Computerton nach der Lücke bei \(systemBack.map { String(format: "%.3f", $0) } ?? "–") s statt 1,9 s") }
        try? FileManager.default.removeItem(at: src)
        try? FileManager.default.removeItem(at: dst)
    }

    // MARK: Quelle ohne Block

    /// Mikrofon und Computerton eingeschaltet, aber das Mikrofon liefert nie etwas (z. B. ohne Freigabe): Die
    /// Aufnahme wird trotzdem fertig, mit einer Tonspur (Computerton).
    static func silentSource(_ out: URL, _ problems: inout [String]) async throws {
        let src = out.appendingPathComponent("stumm-spuren.mp4"), dst = out.appendingPathComponent("stumm-gemischt.mp4")
        let mic = TestTrack(channels: 1, mono: true, segments: []) { _ in 0 }
        let system = TestTrack(channels: 2, segments: [(0, 2)]) { Float(0.3 * sin(2 * .pi * 440 * $0)) }
        try await TestMedia.write(to: src, seconds: 2, tracks: [mic, system])
        let srcInfo = try await MediaInfo.read(src)
        let result = try await AudioMixdown.mix(src, to: dst)
        let info = try await MediaInfo.read(dst)
        let level = try await PCM.read(dst).tone(440, from: 0.2, to: 1.8, channel: 0)
        print(String(format: "  Mikrofon ohne Block: vorher %d Tonspuren, gemischt %d, nachher %d Tonspur, 440 Hz %.3f",
                     srcInfo.audioTracks, result.mixedTracks, info.audioTracks, level))
        if info.audioTracks != 1 || result.mixedTracks != 1 || abs(level - 0.3) > 0.045 {
            problems.append("Mikrofon ohne Block: \(info.audioTracks) Tonspuren, gemischt \(result.mixedTracks), Pegel \(level)")
        }
        try? FileManager.default.removeItem(at: src)
        try? FileManager.default.removeItem(at: dst)
    }

    // MARK: Pegel

    /// Eine Quelle allein bleibt so laut wie sie war; zwei laute Quellen gleichzeitig (je 0,7, gleiche Phase → 1,4)
    /// übersteuern nicht.
    static func levels(_ out: URL, _ problems: inout [String]) async throws {
        let src = out.appendingPathComponent("pegel-spuren.mp4"), dst = out.appendingPathComponent("pegel-gemischt.mp4")
        let loud = { (t: Double) in Float(0.7 * sin(2 * .pi * 440 * t)) }
        try await TestMedia.write(to: src, seconds: 2, tracks: [TestTrack(channels: 1, segments: [(0, 1)], signal: loud),
                                                              TestTrack(channels: 2, segments: [(0, 2)], signal: loud)])
        try await AudioMixdown.mix(src, to: dst)
        let pcm = try await PCM.read(dst)
        let alone = pcm.tone(440, from: 1.2, to: 1.8, channel: 0), both = pcm.peak(from: 0.1, to: 0.9)
        print(String(format: "  Pegel: eine Quelle 0,7 → %.3f, zwei Quellen je 0,7 → Spitze %.3f (ohne Begrenzer 1,4)", alone, both))
        if abs(alone - 0.7) > 0.05 { problems.append(String(format: "Eine Quelle allein: %.3f statt 0,7", alone)) }
        if both > 1.0 { problems.append(String(format: "Summe übersteuert: Spitze %.3f", both)) }
        print(String(format: "  Pegel: Grenze %.2f, Spitze nach AAC %.3f", AudioMixdown.ceiling, both))
        if both < 0.85 { problems.append(String(format: "Summe zu leise: Spitze %.3f", both)) }
        try? FileManager.default.removeItem(at: src)
        try? FileManager.default.removeItem(at: dst)
    }

    // MARK: Frist

    /// Abgelaufene Frist: Fehler `.deadline`, am Ziel bleibt nichts liegen, die Quelle bleibt unberührt.
    static func deadline(_ out: URL, _ problems: inout [String]) async throws {
        let src = out.appendingPathComponent("frist-spuren.mp4"), dst = out.appendingPathComponent("frist-gemischt.mp4")
        let tone = { (t: Double) in Float(0.3 * sin(2 * .pi * 440 * t)) }
        try await TestMedia.write(to: src, seconds: 2, tracks: [TestTrack(channels: 1, segments: [(0, 2)], signal: tone),
                                                              TestTrack(channels: 2, segments: [(0, 2)], signal: tone)])
        let before = try Data(contentsOf: src)
        var outcome = "kein Fehler"
        do {
            try await AudioMixdown.mix(src, to: dst, deadline: Date().addingTimeInterval(-1))
        } catch AudioMixdown.MixError.deadline {
            outcome = "Frist"
        } catch {
            outcome = error.localizedDescription
        }
        let leftover = FileManager.default.fileExists(atPath: dst.path)
        let untouched = (try? Data(contentsOf: src)) == before
        print("  Frist abgelaufen: \(outcome), Ziel \(leftover ? "liegt noch da" : "aufgeräumt"), Quelle \(untouched ? "unverändert" : "verändert")")
        if outcome != "Frist" || leftover || !untouched { problems.append("Frist: \(outcome), Rest \(leftover), Quelle unverändert \(untouched)") }
        try? FileManager.default.removeItem(at: src)
    }

    // MARK: 30 Minuten

    static func long(_ out: URL, _ problems: inout [String]) async throws {
        let src = out.appendingPathComponent("lang-spuren.mp4"), dst = out.appendingPathComponent("lang-gemischt.mp4")
        let seconds = 1800.0
        let t0 = Date()
        // Sprache grob nachgeahmt: Ton an und aus im Sekundentakt, Computerton mit Pausen ohne Puffer.
        let system = TestTrack(channels: 2, segments: stride(from: 0.0, to: seconds, by: 20).map { ($0, $0 + 15) }) { Float(0.3 * sin(2 * .pi * 440 * $0)) }
        let mic = TestTrack(channels: 1, mono: true, segments: [(0.0, seconds)]) { Float(0.3 * sin(2 * .pi * 1000 * $0)) }
        try await TestMedia.write(to: src, seconds: seconds, tracks: [mic, system], fps: 2)
        let made = Date().timeIntervalSince(t0)
        let result = try await AudioMixdown.mix(src, to: dst)
        let info = try await MediaInfo.read(dst)
        // Kurz vor Schluss, 1778–1786 s: Computerton-Pause bis 1780 s, dann wieder an; Mikrofon durchgehend.
        let pcm = try await PCM.read(dst, from: 1778, to: 1786)
        let off = pcm.tone(440, from: 0.2, to: 1.8, channel: 0), on = pcm.tone(440, from: 3, to: 7, channel: 0)
        let micEnd = pcm.tone(1000, from: 0.2, to: 7, channel: 1)
        let back = pcm.onset(440, after: 0.5, level: 0.15).map { $0 + 1778 }
        print(String(format: "  30 min: erzeugt in %.1f s, gemischt in %.1f s · %d Tonspur, %.1f s · bei 1778–1786 s: 440 Hz aus %.3f, an %.3f, 1000 Hz %.3f, Einsatz %.3f s (soll 1780,000)",
                     made, result.seconds, info.audioTracks, info.duration, off, on, micEnd, back ?? -1))
        if info.audioTracks != 1 || abs(info.duration - seconds) > 0.6 { problems.append("30 min: \(info.audioTracks) Tonspuren, \(info.duration) s") }
        if abs(on - 0.3) > 0.045 || off > 0.02 || abs(micEnd - 0.3) > 0.045 { problems.append(String(format: "30 min: Pegel am Ende %.3f/%.3f/%.3f", off, on, micEnd)) }
        if let back, abs(back - 1780) <= 0.02 {} else { problems.append("30 min: Computerton setzt bei \(back ?? -1) s statt 1780 s ein") }
        // `KNIPS_TEST_KEEP=1` lässt die Dateien zum Nachmessen liegen.
        guard ProcessInfo.processInfo.environment["KNIPS_TEST_KEEP"] != "1" else { return }
        try? FileManager.default.removeItem(at: src)
        try? FileManager.default.removeItem(at: dst)
    }
}

// MARK: - Testaufnahmen

struct TestTrack {
    var channels: Int
    /// Wie das Mikrofon im Recorder: Mono aus den ersten beiden Kanälen (`AudioFeed`).
    var mono = false
    /// Zeitbereiche in Sekunden, in denen Puffer kommen (dazwischen keine — wie Stille bei ScreenCaptureKit).
    var segments: [(Double, Double)]
    var signal: (Double) -> Float
}

enum TestMedia {
    /// Schreibt eine MP4 wie `ScreenRecorder`: H.264-Bild (64 × 64, `fps` Bilder je Sekunde), je Spur AAC, alle
    /// Eingänge in Echtzeit-Art, Zeitstempel ab 1000 s (Host-Uhr), Ton in Blöcken von 1024 Werten als Float32
    /// nicht verschränkt. Sitzung beginnt mit dem ersten Bild, Ende wie beim Stopp.
    static func write(to url: URL, seconds: Double, tracks: [TestTrack], fps: Int = 10) async throws {
        try? FileManager.default.removeItem(at: url)
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        let video = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 64, AVVideoHeightKey: 64,
        ])
        video.expectsMediaDataInRealTime = true
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: video, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA, kCVPixelBufferWidthKey as String: 64,
            kCVPixelBufferHeightKey as String: 64,
        ])
        writer.add(video)
        let inputs = tracks.map { track in
            let channels = track.mono ? 1 : track.channels
            let input = AVAssetWriterInput(mediaType: .audio, outputSettings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: AudioMixCheck.rate,
                AVNumberOfChannelsKey: channels, AVEncoderBitRateKey: channels == 1 ? 128_000 : 192_000,
            ])
            input.expectsMediaDataInRealTime = true
            writer.add(input)
            return input
        }
        // Wie im Recorder: jede Quelle über einen `AudioFeed`.
        let feeds = zip(tracks, inputs).map { AudioFeed(sink: $0.1, mono: $0.0.mono) }
        guard writer.startWriting() else { throw CheckFailed(message: "Testaufnahme: \(writer.error?.localizedDescription ?? "Start")") }
        let base = CMTime(value: 1000 * 48_000, timescale: 48_000)
        writer.startSession(atSourceTime: base)

        // Ereignisse in Zeitreihenfolge: Bilder und Tonblöcke.
        let block = 1024
        var events: [(Double, Int, Int)] = []   // (Zeit, Spur −1 = Bild, Startwert)
        for i in 0..<Int(seconds * Double(fps)) { events.append((Double(i) / Double(fps), -1, i)) }
        for (n, track) in tracks.enumerated() {
            for (a, b) in track.segments {
                var s = Int((a * Double(AudioMixCheck.rate)).rounded())
                let end = Int((b * Double(AudioMixCheck.rate)).rounded())
                while s < end { events.append((Double(s) / Double(AudioMixCheck.rate), n, s)); s += block }
            }
        }
        events.sort { $0.0 < $1.0 }
        for (time, n, start) in events {
            let input = n < 0 ? video : inputs[n]
            var waited = 0
            while !input.isReadyForMoreMediaData {
                try await Task.sleep(nanoseconds: 1_000_000)
                waited += 1
                if waited > 5000 { throw CheckFailed(message: "Testaufnahme: Writer nimmt nichts mehr an (\(writer.error?.localizedDescription ?? "–"))") }
            }
            let pts = CMTimeAdd(base, CMTime(seconds: time, preferredTimescale: 48_000))
            if n < 0 {
                guard let pool = adaptor.pixelBufferPool else { throw CheckFailed(message: "Testaufnahme: kein Pixelpuffer") }
                var pixel: CVPixelBuffer?
                CVPixelBufferPoolCreatePixelBuffer(nil, pool, &pixel)
                guard let pixel else { throw CheckFailed(message: "Testaufnahme: kein Pixelpuffer") }
                CVPixelBufferLockBaseAddress(pixel, [])
                memset(CVPixelBufferGetBaseAddress(pixel), Int32(start % 255), CVPixelBufferGetDataSize(pixel))
                CVPixelBufferUnlockBaseAddress(pixel, [])
                if !adaptor.append(pixel, withPresentationTime: pts) { throw CheckFailed(message: "Testaufnahme: Bild \(writer.error?.localizedDescription ?? "")") }
            } else {
                let track = tracks[n]
                let end = track.segments.first { Double(start) / Double(AudioMixCheck.rate) < $0.1 && Double(start) / Double(AudioMixCheck.rate) >= $0.0 - 1e-9 }.map { Int(($0.1 * Double(AudioMixCheck.rate)).rounded()) } ?? start + block
                let count = min(block, end - start)
                guard count > 0, let buffer = pcmBuffer(track, start: start, count: count, pts: pts) else { continue }
                if !feeds[n].append(buffer) { throw CheckFailed(message: "Testaufnahme: Ton \(writer.error?.localizedDescription ?? "")") }
            }
        }
        for feed in feeds where !feed.flush(timeout: 5) { throw CheckFailed(message: "Testaufnahme: Ton \(writer.error?.localizedDescription ?? "")") }
        video.markAsFinished()
        inputs.forEach { $0.markAsFinished() }
        writer.endSession(atSourceTime: CMTimeAdd(base, CMTime(seconds: seconds, preferredTimescale: 48_000)))
        await writer.finishWriting()
        if writer.status != .completed { throw CheckFailed(message: "Testaufnahme: \(writer.error?.localizedDescription ?? "Abschluss")") }
    }

    /// Float32 nicht verschränkt, wie ScreenCaptureKit Computerton und Mikrofon liefert.
    static func pcmBuffer(_ track: TestTrack, start: Int, count: Int, pts: CMTime) -> CMSampleBuffer? {
        guard let format = AVAudioFormat(standardFormatWithSampleRate: Double(AudioMixCheck.rate), channels: AVAudioChannelCount(track.channels)),
              let pcm = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count)),
              let data = pcm.floatChannelData else { return nil }
        pcm.frameLength = AVAudioFrameCount(count)
        for i in 0..<count {
            let v = track.signal(Double(start + i) / Double(AudioMixCheck.rate))
            for ch in 0..<track.channels { data[ch][i] = v }
        }
        var out: CMSampleBuffer?
        var timing = CMSampleTimingInfo(duration: CMTime(value: 1, timescale: CMTimeScale(AudioMixCheck.rate)),
                                        presentationTimeStamp: pts, decodeTimeStamp: .invalid)
        guard CMSampleBufferCreate(allocator: kCFAllocatorDefault, dataBuffer: nil, dataReady: false, makeDataReadyCallback: nil,
                                   refcon: nil, formatDescription: format.formatDescription, sampleCount: count,
                                   sampleTimingEntryCount: 1, sampleTimingArray: &timing, sampleSizeEntryCount: 0,
                                   sampleSizeArray: nil, sampleBufferOut: &out) == noErr, let out,
              CMSampleBufferSetDataBufferFromAudioBufferList(out, blockBufferAllocator: kCFAllocatorDefault,
                                                            blockBufferMemoryAllocator: kCFAllocatorDefault, flags: 0,
                                                            bufferList: pcm.audioBufferList) == noErr
        else { return nil }
        return out
    }
}

/// Schreibt nichts, merkt sich Anfang, Länge und ob der Block still ist (in Werten ab 1000 s).
final class FakeAudioSink: AudioSink {
    var ready = true
    private(set) var appended: [(start: Int, frames: Int, silent: Bool)] = []
    var isReadyForMoreMediaData: Bool { ready }

    func append(_ sampleBuffer: CMSampleBuffer) -> Bool {
        let frames = CMSampleBufferGetNumSamples(sampleBuffer)
        let start = Int(((sampleBuffer.presentationTimeStamp.seconds - 1000) * Double(AudioMixCheck.rate)).rounded())
        var silent = true
        if let block = CMSampleBufferGetDataBuffer(sampleBuffer) {
            var bytes = [UInt8](repeating: 0, count: CMBlockBufferGetDataLength(block))
            bytes.withUnsafeMutableBytes { _ = CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: $0.count, destination: $0.baseAddress!) }
            silent = bytes.allSatisfy { $0 == 0 }
        }
        appended.append((start, frames, silent))
        return true
    }
}

// MARK: - Auswertung

struct MediaInfo {
    var audioTracks: Int
    var videoFrames: Int
    var duration: Double
    var channels: Int

    static func read(_ url: URL) async throws -> MediaInfo {
        let asset = AVURLAsset(url: url)
        let audio = try await asset.loadTracks(withMediaType: .audio)
        var channels = 0
        if let first = audio.first, let desc = try await first.load(.formatDescriptions).first,
           let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc) {
            channels = Int(asbd.pointee.mChannelsPerFrame)
        }
        var frames = 0
        if let video = try await asset.loadTracks(withMediaType: .video).first {
            let reader = try AVAssetReader(asset: asset)
            let output = AVAssetReaderTrackOutput(track: video, outputSettings: nil)
            reader.add(output)
            reader.startReading()
            while let buffer = output.copyNextSampleBuffer() { frames += CMSampleBufferGetNumSamples(buffer) }
        }
        return MediaInfo(audioTracks: audio.count, videoFrames: frames, duration: try await asset.load(.duration).seconds, channels: channels)
    }
}

/// Dekodierter Ton der ersten Tonspur (48 kHz, je Kanal), Zeit 0 = Anfang des gelesenen Bereichs.
struct PCM {
    var channels: [[Float]]
    var rate = Double(AudioMixCheck.rate)

    static func read(_ url: URL, from start: Double = 0, to end: Double? = nil) async throws -> PCM {
        let asset = AVURLAsset(url: url)
        guard let track = try await asset.loadTracks(withMediaType: .audio).first else { throw CheckFailed(message: "keine Tonspur") }
        let reader = try AVAssetReader(asset: asset)
        let duration = try await asset.load(.duration)
        reader.timeRange = CMTimeRange(start: CMTime(seconds: start, preferredTimescale: 48_000),
                                       end: end.map { CMTime(seconds: $0, preferredTimescale: 48_000) } ?? duration)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: AudioMixCheck.rate, AVLinearPCMBitDepthKey: 32,
            AVLinearPCMIsFloatKey: true, AVLinearPCMIsNonInterleaved: false, AVLinearPCMIsBigEndianKey: false,
        ])
        reader.add(output)
        reader.startReading()
        var channelCount = 0
        var data: [[Float]] = []
        while let buffer = output.copyNextSampleBuffer() {
            guard let desc = CMSampleBufferGetFormatDescription(buffer),
                  let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc)?.pointee,
                  let block = CMSampleBufferGetDataBuffer(buffer) else { continue }
            if channelCount == 0 {
                channelCount = Int(asbd.mChannelsPerFrame)
                data = Array(repeating: [], count: channelCount)
            }
            let length = CMBlockBufferGetDataLength(block)
            var bytes = [Float](repeating: 0, count: length / 4)
            bytes.withUnsafeMutableBytes { _ = CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: $0.baseAddress!) }
            for (i, v) in bytes.enumerated() { data[i % channelCount].append(v) }
        }
        if reader.status == .failed { throw CheckFailed(message: "Ton lesen: \(reader.error?.localizedDescription ?? "")") }
        return PCM(channels: data)
    }

    /// Amplitude einer Frequenz im Zeitfenster (Goertzel).
    func tone(_ hz: Double, from a: Double, to b: Double, channel: Int) -> Double {
        guard channel < channels.count else { return 0 }
        let samples = channels[channel]
        let i0 = max(0, Int(a * rate)), i1 = min(samples.count, Int(b * rate))
        guard i1 > i0 else { return 0 }
        let w = 2 * Double.pi * hz / rate, coeff = 2 * cos(w)
        var s1 = 0.0, s2 = 0.0
        for i in i0..<i1 {
            let s = Double(samples[i]) + coeff * s1 - s2
            s2 = s1
            s1 = s
        }
        let power = s1 * s1 + s2 * s2 - coeff * s1 * s2
        return 2 * sqrt(max(0, power)) / Double(i1 - i0)
    }

    /// Erster Zeitpunkt nach `after`, ab dem die Frequenz in 5-ms-Fenstern über `level` liegt (Kanal 1).
    func onset(_ hz: Double, after: Double, level: Double) -> Double? {
        var t = after
        let step = 0.001, window = 0.005
        let end = Double(channels.first?.count ?? 0) / rate - window
        while t < end {
            if tone(hz, from: t, to: t + window, channel: 0) > level { return t + window / 2 }
            t += step
        }
        return nil
    }

    /// Effektivwert aller Kanäle im Zeitfenster in dBFS (Stille: −120).
    func rmsDB(from a: Double, to b: Double) -> Double {
        var sum = 0.0, n = 0
        for samples in channels {
            let i0 = max(0, Int(a * rate)), i1 = min(samples.count, Int(b * rate))
            if i1 > i0 { for i in i0..<i1 { sum += Double(samples[i]) * Double(samples[i]) }; n += i1 - i0 }
        }
        guard n > 0, sum > 0 else { return -120 }
        return max(-120, 10 * log10(sum / Double(n)))
    }

    func peak(from a: Double, to b: Double) -> Double {
        var m: Float = 0
        for samples in channels {
            let i0 = max(0, Int(a * rate)), i1 = min(samples.count, Int(b * rate))
            if i1 > i0 { for i in i0..<i1 { m = max(m, abs(samples[i])) } }
        }
        return Double(m)
    }
}
#endif
