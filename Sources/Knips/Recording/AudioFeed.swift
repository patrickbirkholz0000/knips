import AVFoundation

/// Was `AudioFeed` vom Writer braucht (Selbsttests setzen eine Attrappe ein).
protocol AudioSink: AnyObject {
    var isReadyForMoreMediaData: Bool { get }
    func append(_ sampleBuffer: CMSampleBuffer) -> Bool
}

extension AVAssetWriterInput: AudioSink {}

/// Reicht eine Tonquelle (Computerton oder Mikrofon) lückenlos an eine Spur des Writers weiter.
///
/// Der AAC-Encoder von AVAssetWriter reiht Blöcke aneinander, ohne auf ihre Zeitstempel zu achten: Fehlt ein Block
/// (Aussetzer der Quelle, Writer zu lange nicht bereit), rutscht alles Spätere nach vorn, und Ton und Bild laufen
/// auseinander (gemessen 10.12.2026: nach 0,5 s Lücke kam der Ton 0,5 s zu früh). Deshalb füllt `AudioFeed` jede Lücke
/// über `tolerance` mit Stille auf und schneidet Überlappungen ab. Kleinere Abweichungen bleiben stehen, bis sie sich
/// über die Toleranz summieren.
///
/// Ist der Writer kurz nicht bereit (etwa nach einem Schub Stille), warten Blöcke bis zu `maxPending` in einer
/// Schlange und gehen mit dem nächsten Block oder beim Stopp (`flush`) hinterher. Vorher fielen sie weg: Nach jeder
/// längeren Pause fehlten so die ersten 40 ms.
///
/// Mikrofon (`mono`): Der Writer summiert beim Umwandeln auf Mono alle Eingangskanäle mit Faktor 1. Ein
/// Audio-Interface mit 14 Kanälen, von denen vier dasselbe Signal tragen, ergab so die vierfache Lautstärke, ein
/// Stereo-USB-Mikrofon die doppelte. `mono` nimmt deshalb das Mittel der ersten beiden Kanäle — das, was dort
/// üblicherweise das Mikrofon ist — als Float32.
///
/// Nicht threadsicher: alle Aufrufe von derselben Queue.
final class AudioFeed {
    let sink: AudioSink
    let mono: Bool
    /// Ab dieser Abweichung vom lückenlosen Anschluss wird aufgefüllt bzw. abgeschnitten.
    static let tolerance = 0.010
    /// Stille in Blöcken dieser Länge.
    static let silenceChunk = 1.0
    /// So viele Blöcke warten höchstens (ScreenCaptureKit: 20 ms je Block, also etwa 1 s); darüber fällt der älteste weg.
    static let maxPending = 50

    /// Ende des zuletzt geschriebenen Werts (lückenlos gezählt).
    private(set) var next: CMTime?
    /// Geschriebene Stille in Sekunden (Lücken).
    private(set) var silenceSeconds = 0.0
    /// Abgeschnittene Überlappung in Sekunden.
    private(set) var trimmedSeconds = 0.0
    /// Verworfen, weil die Schlange voll war (in Sekunden). Die Stelle wird später mit Stille gefüllt.
    private(set) var droppedSeconds = 0.0
    private var pending: [CMSampleBuffer] = []

    init(sink: AudioSink, mono: Bool) {
        self.sink = sink
        self.mono = mono
    }

    /// Nimmt einen Block an und schreibt, was der Writer gerade nimmt. `false` nur, wenn der Writer einen Block
    /// ablehnt (Writer-Fehler).
    func append(_ incoming: CMSampleBuffer) -> Bool {
        let buffer = mono ? (PCMBuffers.monoFromFirstTwo(incoming) ?? incoming) : incoming
        guard CMSampleBufferGetNumSamples(buffer) > 0, buffer.presentationTimeStamp.isValid,
              PCMBuffers.sampleRate(of: buffer) != nil else { return true }
        // Erst die Wartenden, damit ein wieder bereiter Writer die Schlange leert, bevor sie überläuft.
        guard drain() else { return false }
        pending.append(buffer)
        if pending.count > Self.maxPending {
            let old = pending.removeFirst()
            droppedSeconds += Double(CMSampleBufferGetNumSamples(old)) / (PCMBuffers.sampleRate(of: old) ?? 48_000)
        }
        return drain()
    }

    /// Wartende Blöcke vor dem Stopp hinterherschicken, höchstens `timeout` Sekunden.
    func flush(timeout: TimeInterval = 1) -> Bool {
        let until = Date().addingTimeInterval(timeout)
        while !pending.isEmpty {
            guard drain() else { return false }
            if pending.isEmpty || Date() > until { break }
            usleep(2_000)
        }
        return true
    }

    private func drain() -> Bool {
        while let first = pending.first {
            switch place(first) {
            case .written: pending.removeFirst()
            case .notReady: return true
            case .failed: return false
            }
        }
        return true
    }

    private enum Outcome { case written, notReady, failed }

    /// Schreibt einen Block an seine Stelle: vorher Stille für eine Lücke, Überlappung abgeschnitten. Bei `.notReady`
    /// bleibt er stehen; schon geschriebene Stille zählt (`next`), der nächste Versuch macht dort weiter.
    private func place(_ buffer: CMSampleBuffer) -> Outcome {
        guard let rate = PCMBuffers.sampleRate(of: buffer) else { return .written }
        let frames = CMSampleBufferGetNumSamples(buffer)
        let pts = buffer.presentationTimeStamp
        let timescale = CMTimeScale(rate.rounded())
        func end(_ start: CMTime, _ count: Int) -> CMTime {
            CMTimeAdd(CMTimeConvertScale(start, timescale: timescale, method: .roundHalfAwayFromZero),
                      CMTime(value: CMTimeValue(count), timescale: timescale))
        }

        guard let next else {
            guard sink.isReadyForMoreMediaData else { return .notReady }
            guard sink.append(buffer) else { return .failed }
            self.next = end(pts, frames)
            return .written
        }
        let offset = Int((CMTimeSubtract(pts, next).seconds * rate).rounded())
        let limit = Int(Self.tolerance * rate)
        var piece = buffer, start = pts, count = frames, cut = 0
        if offset > limit {
            // Lücke: Stille bis zum Anfang dieses Blocks.
            var position = next, remaining = offset
            let chunk = max(1, Int(Self.silenceChunk * rate))
            while remaining > 0 {
                guard sink.isReadyForMoreMediaData else { return .notReady }
                let n = min(chunk, remaining)
                // Ohne Stille-Block (sollte nie vorkommen) lieber verschoben weiter als gar nicht.
                guard let silence = PCMBuffers.silence(like: buffer, frames: n, at: position) else { break }
                guard sink.append(silence) else { return .failed }
                position = end(position, n)
                self.next = position
                silenceSeconds += Double(n) / rate
                remaining -= n
            }
        } else if offset < -limit {
            // Überlappung: den schon geschriebenen Teil weglassen.
            cut = -offset
            guard cut < frames, let rest = PCMBuffers.slice(buffer, from: cut) else {
                trimmedSeconds += Double(frames) / rate
                return .written
            }
            piece = rest
            start = rest.presentationTimeStamp
            count = frames - cut
        }
        guard sink.isReadyForMoreMediaData else { return .notReady }
        guard sink.append(piece) else { return .failed }
        trimmedSeconds += Double(cut) / rate
        // Innerhalb der Toleranz lückenlos weiterzählen, sonst neu am Zeitstempel ausrichten.
        self.next = end(abs(offset) > limit ? start : next, count)
        return .written
    }
}

/// Hilfen für PCM-Blöcke aus ScreenCaptureKit.
enum PCMBuffers {
    static func sampleRate(of buffer: CMSampleBuffer) -> Double? {
        guard let desc = CMSampleBufferGetFormatDescription(buffer),
              let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc)?.pointee,
              asbd.mFormatID == kAudioFormatLinearPCM, asbd.mSampleRate > 0 else { return nil }
        return asbd.mSampleRate
    }

    /// Gleiches Format, `frames` Werte Stille (lineares PCM: alles 0), Zeitstempel `pts`.
    static func silence(like buffer: CMSampleBuffer, frames: Int, at pts: CMTime) -> CMSampleBuffer? {
        guard let desc = CMSampleBufferGetFormatDescription(buffer),
              let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc)?.pointee,
              asbd.mFormatID == kAudioFormatLinearPCM, asbd.mBytesPerFrame > 0 else { return nil }
        let nonInterleaved = asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0
        let planes = nonInterleaved ? Int(asbd.mChannelsPerFrame) : 1
        let planeBytes = frames * Int(asbd.mBytesPerFrame)
        return makeBuffer(format: desc, frames: frames, pts: pts, rate: asbd.mSampleRate, planes: planes, planeBytes: planeBytes) { _ in }
    }

    /// Teil eines Blocks ab dem Wert `from`.
    static func slice(_ buffer: CMSampleBuffer, from: Int) -> CMSampleBuffer? {
        let count = CMSampleBufferGetNumSamples(buffer)
        guard from > 0, from < count else { return nil }
        var out: CMSampleBuffer?
        guard CMSampleBufferCopySampleBufferForRange(allocator: kCFAllocatorDefault, sampleBuffer: buffer,
                                                     sampleRange: CFRange(location: from, length: count - from),
                                                     sampleBufferOut: &out) == noErr else { return nil }
        return out
    }

    /// Mono als Float32: Mittel der ersten beiden Kanäle (bei einem Kanal dieser). Liest Float32 und Ganzzahl mit 16,
    /// 24 (gepackt) und 32 Bit, verschränkt oder nicht. Anderes → nil (dann bleibt der Block, wie er ist).
    static func monoFromFirstTwo(_ buffer: CMSampleBuffer) -> CMSampleBuffer? {
        guard let desc = CMSampleBufferGetFormatDescription(buffer),
              let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(desc)?.pointee,
              asbd.mFormatID == kAudioFormatLinearPCM, asbd.mChannelsPerFrame >= 1,
              asbd.mFormatFlags & kAudioFormatFlagIsBigEndian == 0 else { return nil }
        let flags = asbd.mFormatFlags
        let isFloat = flags & kAudioFormatFlagIsFloat != 0
        let nonInterleaved = flags & kAudioFormatFlagIsNonInterleaved != 0
        let channels = Int(asbd.mChannelsPerFrame)
        let sampleBytes = nonInterleaved ? Int(asbd.mBytesPerFrame) : Int(asbd.mBytesPerFrame) / channels
        let bits = Int(asbd.mBitsPerChannel)
        // Nur Formate, deren Werte genau `sampleBytes` füllen (kein 24-in-32 mit Ausrichtung).
        let supported: Bool = switch (isFloat, sampleBytes, bits) {
        case (true, 4, 32): true
        case (false, 2, 16), (false, 3, 24), (false, 4, 32): flags & kAudioFormatFlagIsSignedInteger != 0
        default: false
        }
        guard supported else { return nil }
        if channels == 1 && isFloat { return buffer }
        let frames = CMSampleBufferGetNumSamples(buffer)
        guard frames > 0 else { return nil }

        var listSize = 0
        guard CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            buffer, bufferListSizeNeededOut: &listSize, bufferListOut: nil, bufferListSize: 0, blockBufferAllocator: nil,
            blockBufferMemoryAllocator: nil, flags: 0, blockBufferOut: nil) == noErr, listSize > 0 else { return nil }
        let raw = UnsafeMutableRawPointer.allocate(byteCount: listSize, alignment: 16)
        defer { raw.deallocate() }
        let list = raw.bindMemory(to: AudioBufferList.self, capacity: 1)
        var retained: CMBlockBuffer?
        guard CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
            buffer, bufferListSizeNeededOut: nil, bufferListOut: list, bufferListSize: listSize, blockBufferAllocator: nil,
            blockBufferMemoryAllocator: nil, flags: kCMSampleBufferFlag_AudioBufferList_Assure16ByteAlignment,
            blockBufferOut: &retained) == noErr else { return nil }
        let buffers = UnsafeMutableAudioBufferListPointer(list)
        let used = min(channels, 2)
        // Zeiger und Abstand je benutztem Kanal.
        var sources: [(UnsafeRawPointer, Int)] = []
        for ch in 0..<used {
            if nonInterleaved {
                guard ch < buffers.count, let data = buffers[ch].mData,
                      Int(buffers[ch].mDataByteSize) >= frames * sampleBytes else { return nil }
                sources.append((UnsafeRawPointer(data), sampleBytes))
            } else {
                guard let data = buffers.first?.mData,
                      Int(buffers[0].mDataByteSize) >= frames * Int(asbd.mBytesPerFrame) else { return nil }
                sources.append((UnsafeRawPointer(data) + ch * sampleBytes, Int(asbd.mBytesPerFrame)))
            }
        }
        @inline(__always) func value(_ p: UnsafeRawPointer) -> Float {
            switch (isFloat, sampleBytes) {
            case (true, _): return p.loadUnaligned(as: Float.self)
            case (false, 2): return Float(p.loadUnaligned(as: Int16.self)) / 32_768
            case (false, 3):
                let b = p.assumingMemoryBound(to: UInt8.self)
                let v = Int32(bitPattern: (UInt32(b[0]) << 8) | (UInt32(b[1]) << 16) | (UInt32(b[2]) << 24)) >> 8
                return Float(v) / 8_388_608
            default: return Float(p.loadUnaligned(as: Int32.self)) / 2_147_483_648
            }
        }

        var mono = AudioStreamBasicDescription(
            mSampleRate: asbd.mSampleRate, mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked, mBytesPerPacket: 4, mFramesPerPacket: 1,
            mBytesPerFrame: 4, mChannelsPerFrame: 1, mBitsPerChannel: 32, mReserved: 0)
        var monoDesc: CMAudioFormatDescription?
        guard CMAudioFormatDescriptionCreate(allocator: kCFAllocatorDefault, asbd: &mono, layoutSize: 0, layout: nil,
                                             magicCookieSize: 0, magicCookie: nil, extensions: nil,
                                             formatDescriptionOut: &monoDesc) == noErr, let monoDesc else { return nil }
        let scale = 1 / Float(used)
        return makeBuffer(format: monoDesc, frames: frames, pts: buffer.presentationTimeStamp, rate: asbd.mSampleRate,
                          planes: 1, planeBytes: frames * 4) { planes in
            let out = planes[0].assumingMemoryBound(to: Float.self)
            for f in 0..<frames {
                var sum: Float = 0
                for (base, stride) in sources { sum += value(base + f * stride) }
                out[f] = sum * scale
            }
        }
    }

    /// Neuer Block mit eigenem, genullten Speicher; `fill` schreibt die Ebenen (je `planeBytes`).
    private static func makeBuffer(format: CMAudioFormatDescription, frames: Int, pts: CMTime, rate: Double, planes: Int,
                                   planeBytes: Int, fill: ([UnsafeMutableRawPointer]) -> Void) -> CMSampleBuffer? {
        let total = planes * planeBytes
        var block: CMBlockBuffer?
        guard total > 0,
              CMBlockBufferCreateWithMemoryBlock(allocator: kCFAllocatorDefault, memoryBlock: nil, blockLength: total,
                                                 blockAllocator: kCFAllocatorDefault, customBlockSource: nil,
                                                 offsetToData: 0, dataLength: total, flags: kCMBlockBufferAssureMemoryNowFlag,
                                                 blockBufferOut: &block) == kCMBlockBufferNoErr, let block,
              CMBlockBufferFillDataBytes(with: 0, blockBuffer: block, offsetIntoDestination: 0, dataLength: total) == kCMBlockBufferNoErr
        else { return nil }
        var pointer: UnsafeMutablePointer<CChar>?
        guard CMBlockBufferGetDataPointer(block, atOffset: 0, lengthAtOffsetOut: nil, totalLengthOut: nil,
                                          dataPointerOut: &pointer) == kCMBlockBufferNoErr, let pointer else { return nil }
        let base = UnsafeMutableRawPointer(pointer)
        fill((0..<planes).map { base + $0 * planeBytes })
        var out: CMSampleBuffer?
        let pts = CMTimeConvertScale(pts, timescale: CMTimeScale(rate.rounded()), method: .roundHalfAwayFromZero)
        guard CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            allocator: kCFAllocatorDefault, dataBuffer: block, formatDescription: format, sampleCount: frames,
            presentationTimeStamp: pts, packetDescriptions: nil, sampleBufferOut: &out) == noErr else { return nil }
        return out
    }
}
