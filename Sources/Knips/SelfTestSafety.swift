#if KNIPS_DEV
import AppKit
import AVFoundation

/// `--selftest safety`: Nichts geht unzensiert hinaus, nichts geht verloren. Langsame Texterkennung, Beenden mit offenem
/// Editor, gescheitertes Speichern, abgebrochene Aufnahmen. Ohne Fenster auf dem Bildschirm, Zwischenablage privat.
extension SelfTest {
    static func safety(_ out: URL) async throws {
        var failed: [String] = []
        func check(_ ok: Bool, _ name: String) {
            print("   \(ok ? "ok    " : "FALSCH") \(name)")
            if !ok { failed.append(name) }
        }
        let board = NSPasteboard(name: NSPasteboard.Name("de.birkgroup.knips.selbsttest.\(UUID().uuidString)"))
        Clipboard.testPasteboard = board
        Alerts.debugErrors = []
        AppSettings.shared.showQuickAccess = false
        defer {
            Clipboard.testPasteboard = nil
            Alerts.debugErrors = nil
            board.releaseGlobally()
        }
        try await safetyEditor(board, check)
        try await safetyQuit(check)
        try await safetyVideo(out, board, check)
        try await safetyDetection(out, check)
        try await safetyRescue(out, check)
        if !failed.isEmpty { throw CheckFailed(message: failed.joined(separator: "; ")) }
    }

    private typealias Check = (Bool, String) -> Void

    /// Stellen im Testbild (2800 × 1760): E-Mail-Zeile und Stripe-Schlüssel.
    private static let emailLine = CGRect(x: 980, y: 500, width: 900, height: 60)

    private static func pasted(_ board: NSPasteboard) -> CGImage? {
        board.data(forType: .png).flatMap { CGImageSourceCreateWithData($0 as CFData, nil) }.flatMap { CGImageSourceCreateImageAtIndex($0, 0, nil) }
    }

    /// Wie hell ist die E-Mail-Zeile? Unzensiert steht dort dunkler Text auf hellem Grund (> 0,6), mit Balken fast Schwarz.
    private static func emailBrightness(_ image: CGImage?, base: CGImage) -> CGFloat {
        guard let image else { return -1 }
        let f = CGFloat(image.width) / CGFloat(base.width)
        return brightness(image, emailLine.applying(CGAffineTransform(scaleX: f, y: f)).integral)
    }

    // MARK: Bild-Editor

    private static func safetyEditor(_ board: NSPasteboard, _ check: Check) async throws {
        print("Auto-Zensur läuft noch, schon „Kopieren“ und „Fertig“:")
        let store = CaptureStore.shared
        let image = sampleImage(width: 2800, height: 1760, scale: 4)
        AppSettings.shared.redactStyle = .solid
        func editor() async throws -> EditorWindowController {
            let item = try store.addImage(image, scale: 2)
            await store.waitUntilWritten(item.id)
            return EditorWindowController(item: item, base: image, document: ImageDocument(), tool: .redact)
        }

        let first = try await editor()
        board.clearContents()
        let before = board.changeCount
        first.model.autoRedact()
        first.perform(.copy)
        first.perform(.copy)   // zweimal gedrückt: eine Aktion
        first.perform(.done)
        check(board.changeCount == before && first.waiting == [.copy, .done], "nichts kopiert, solange die Zensur fehlt; Aktionen warten")
        check(first.model.busyNote != nil, "Hinweis neben der Suche: „\(first.model.busyNote ?? "–")“")
        await first.model.waitUntilCensored()
        _ = await until(5) { first.waiting.isEmpty && !first.model.dirty }
        await store.waitUntilWritten(first.model.item.id)
        let copied = emailBrightness(pasted(board), base: image)
        let saved = emailBrightness(ImageIOHelper.load(store.item(with: first.model.item.id)!.fileURL), base: image)
        check(copied >= 0 && copied < 0.35, "Zwischenablage danach zensiert (Helligkeit \(String(format: "%.2f", copied)))")
        check(saved >= 0 && saved < 0.35, "Datei danach zensiert (\(String(format: "%.2f", saved)))")

        print("Schließen während der Auto-Zensur:")
        let second = try await editor()
        second.model.autoRedact()
        let closes = second.windowShouldClose(second.window!)
        check(!closes, "Fenster bleibt, bis die Zensur im Bild ist")
        _ = await until(5) { second.waiting.isEmpty && !second.model.dirty && second.model.busy == nil }
        await store.waitUntilWritten(second.model.item.id)
        let closed = emailBrightness(ImageIOHelper.load(store.item(with: second.model.item.id)!.fileURL), base: image)
        check(closed >= 0 && closed < 0.35, "danach zensiert gespeichert (\(String(format: "%.2f", closed)))")

        print("Texterkennung gescheitert:")
        let broken = try await editor()
        await broken.model.waitForText()
        board.clearContents()
        let untouched = board.changeCount
        TextRecognizer.debugFails = true
        broken.model.autoRedact()
        broken.perform(.copy)
        await broken.model.waitUntilCensored()
        _ = await until(3) { broken.waiting.isEmpty }
        TextRecognizer.debugFails = false
        check(board.changeCount == untouched && broken.model.toastSymbol.contains("exclamation"),
              "nichts kopiert, Warnung statt „Nichts gefunden“ („\(broken.model.toast ?? "–")“)")
        broken.perform(.copy)
        check(board.changeCount != untouched, "noch einmal „Kopieren“: gilt")

        // Nicht gelesen ist etwas anderes als „kein Text“: in Editor, Karte und beim Klick auf Text.
        board.clearContents()
        let empty = board.changeCount
        TextRecognizer.debugFails = true
        broken.perform(.copyText)
        let editorTold = await until(5) { broken.model.toast == HUD.unreadable }
        HUD.debugLast = nil
        QuickAccessController.copyText(of: broken.model.item)
        let cardTold = await until(5) { HUD.debugLast == HUD.unreadable }
        let blind = try await editor()
        await blind.model.waitForText()
        TextRecognizer.debugFails = false
        check(editorTold && cardTold && board.changeCount == empty,
              "„Text kopieren“ ohne Texterkennung: „\(HUD.debugLast ?? "–")“ in Editor und Karte, nichts kopiert")
        blind.model.missedText()
        check(blind.model.textFailed && (blind.model.toast ?? "").contains("Balken bitte ziehen"), "Klick auf Text ohne Texterkennung: „\(blind.model.toast ?? "–")“")
        HUD.debugLast = nil
        QuickAccessController.copyText(of: broken.model.item)
        let read = await until(8) { board.string(forType: .string) != nil }
        check(read && (HUD.debugLast ?? "").hasPrefix("Text kopiert"), "danach wieder: „\(HUD.debugLast ?? "–")“")

        print("Text noch nicht erkannt (langsamer Rechner):")
        let slow = try await editor()
        slow.model.debugHoldText()
        // Klick mitten in die E-Mail-Adresse, bevor die Zeilen feststehen.
        slow.model.censorTextWhenRecognized(at: CGPoint(x: emailLine.midX, y: emailLine.midY), word: false)
        check(slow.model.busy != nil && slow.model.annotations.isEmpty, "Klick auf Text: wartet sichtbar (\(slow.model.busy ?? "–"))")
        // Ein knapp gezogener Balken über dem Anfang des Schlüssels.
        let drawn = CGRect(x: 1080, y: 836, width: 200, height: 40)
        slow.model.checkpoint()
        var bar = Annotation(kind: .redact, start: drawn.origin, end: CGPoint(x: drawn.maxX, y: drawn.maxY))
        bar.redactStyle = .solid
        slow.model.annotations.append(bar)
        slow.model.snapWhenRecognized(bar.id)
        slow.model.checkpoint()   // ein weiterer Schritt danach
        await slow.model.debugReleaseText()
        await slow.model.waitUntilCensored()
        let email = slow.model.annotations.first { $0.id != bar.id }
        let snapped = slow.model.annotations.first { $0.id == bar.id }?.rect ?? .zero
        let key = slow.model.textLines.flatMap(\.words).first { $0.text.contains("live_") }?.rect ?? .zero
        check(email.map { $0.rect.contains(CGPoint(x: emailLine.midX, y: emailLine.midY)) && $0.rect.width > 600 } ?? false,
              "Klick auf Text: Zeile danach verdeckt (\(email.map { "\(Int($0.rect.width))×\(Int($0.rect.height))" } ?? "kein Balken"))")
        check(!key.isEmpty && snapped.contains(key), "gezogener Balken danach über dem ganzen Schlüssel (\(Int(drawn.width)) → \(Int(snapped.width)) px)")
        slow.model.undo()
        slow.model.undo()
        let undone = slow.model.annotations.first { $0.id == bar.id }?.rect ?? .zero
        check(undone.isEmpty || undone.contains(key), "„Widerrufen“ holt nie den knapperen Balken zurück")
        // Klick neben jeden Text: nichts bleibt zurück.
        let count = slow.model.annotations.count
        slow.model.debugHoldText()
        slow.model.censorTextWhenRecognized(at: CGPoint(x: 2700, y: 1700), word: false)
        await slow.model.debugReleaseText()
        await slow.model.waitUntilCensored()
        check(slow.model.annotations.count == count && slow.model.busy == nil, "Klick ins Leere: kein Balken, nichts hängt")
    }

    // MARK: Beenden

    private static func safetyQuit(_ check: Check) async throws {
        print("Beenden mit offenem Bild-Editor:")
        let store = CaptureStore.shared
        let image = sampleImage(width: 2800, height: 1760, scale: 4)
        let item = try store.addImage(image, scale: 2)
        await store.waitUntilWritten(item.id)
        let editor = EditorWindowController(item: item, base: image, document: ImageDocument(), tool: .redact)
        EditorWindowController.debugOpen(editor)
        check(!EditorWindowController.hasUnsavedChanges, "ohne Änderung nichts zu speichern")
        editor.model.autoRedact()
        check(EditorWindowController.hasUnsavedChanges, "Auto-Zensur läuft: Beenden wartet")
        var reply: Bool?
        QuitGuard.finish { reply = $0 }
        _ = await until(8) { reply != nil }
        let saved = emailBrightness(ImageIOHelper.load(store.item(with: item.id)!.fileURL), base: image)
        check(reply == true && saved >= 0 && saved < 0.35, "danach zensiert gespeichert (\(String(format: "%.2f", saved)))")
        editor.windowWillClose(Notification(name: NSWindow.willCloseNotification))
    }

    // MARK: Video-Editor

    private static func frame(_ url: URL, at t: Double) async throws -> CGImage {
        let gen = AVAssetImageGenerator(asset: AVURLAsset(url: url))
        gen.requestedTimeToleranceBefore = .zero
        gen.requestedTimeToleranceAfter = .zero
        return try await gen.image(at: CMTime(seconds: t, preferredTimescale: 600)).image
    }

    private static func safetyVideo(_ out: URL, _ board: NSPasteboard, _ check: Check) async throws {
        print("Video-Editor:")
        let store = CaptureStore.shared, fm = FileManager.default
        func exports() -> Set<String> {
            Set(((try? fm.contentsOfDirectory(atPath: Paths.temp.path)) ?? []).filter { $0.hasPrefix("export-") })
        }
        let exportsBefore = exports()
        let source = out.appendingPathComponent("sicher.mp4")
        let mail = try await makeSampleVideo(source, seconds: 4)
        let item = try await store.addVideo(from: source, scale: 1)
        let model = try await VideoEditorModel.load(item)
        let window = VideoEditorWindowController(model: model)
        func dark(_ url: URL) async throws -> Bool { brightness(try await frame(url, at: 1), mail.insetBy(dx: 6, dy: 6)) < 0.1 }

        // Speichern geht nicht (Ordner gesperrt): Die alte Datei ohne Zensur darf nicht in die Zwischenablage.
        model.style = .solid
        model.addRedaction(rect: mail)
        let folder = item.fileURL.deletingLastPathComponent()
        try fm.setAttributes([.posixPermissions: 0o555], ofItemAtPath: folder.path)
        board.clearContents()
        var changes = board.changeCount
        Alerts.debugErrors = []
        window.debugCopy()
        _ = await until(10) { model.job == nil && !(Alerts.debugErrors ?? []).isEmpty }
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: folder.path)
        let stillThere = try await !dark(item.fileURL)
        check(board.changeCount == changes && model.dirty, "Speichern gescheitert: nichts kopiert, Änderung bleibt offen (\(Alerts.debugErrors ?? []))")
        check(stillThere, "die bisherige Datei ist noch vollständig da")

        // Danach klappt es, und kopiert wird die zensierte Datei.
        changes = board.changeCount
        window.debugCopy()
        _ = await until(15) { board.changeCount != changes }
        let current = model.item.fileURL
        let copiedDark = try await dark(current)
        check(copiedDark && !model.dirty, "zweiter Versuch: zensierte Datei kopiert")
        let written = try fm.attributesOfItem(atPath: current.path)[.modificationDate] as? Date
        window.debugSave(close: false)
        try await Task.sleep(nanoseconds: 300_000_000)
        let again = try fm.attributesOfItem(atPath: current.path)[.modificationDate] as? Date
        check(written == again && model.job == nil, "ohne Änderung wird nicht noch einmal geschrieben")

        // Während des Speicherns etwas löschen: Das Video, das gerade entsteht, bleibt zensiert.
        model.checkpoint()
        async let ok = model.save()
        _ = await until(2) { model.job == .save }
        model.redactions.removeAll()
        let savedOK = await ok
        let frozen = try await dark(model.item.fileURL)
        check(savedOK && frozen && model.dirty, "Löschen während des Speicherns ändert erst das nächste Speichern")
        model.undo()

        // Abbrechen: Zustand bleibt, keine halben Dateien.
        model.checkpoint()
        let saving = Task { await model.save() }
        _ = await until(2) { model.job == .save }
        model.cancelWork()
        let cancelled = await saving.value
        let leftovers = exports().subtracting(exportsBefore)
        check(!cancelled && model.job == nil && model.dirty, "„Abbrechen“ beim Speichern: nichts gespeichert, Änderung bleibt")
        check(leftovers.isEmpty, "keine halbe Datei zurück (\(leftovers))")
        model.autoRedact()
        model.cancelWork()
        await model.waitUntilIdle()
        check(model.job == nil && model.progress == nil, "„Abbrechen“ bei der Auto-Zensur")

        // Kopieren wartet auf die Auto-Zensur. Scheitert sie, geht das Video nicht ohne die gesuchten Stellen hinaus.
        changes = board.changeCount
        TextRecognizer.debugFails = true
        model.autoRedact()
        window.debugCopy()
        _ = await until(10) { model.job == nil }
        try await Task.sleep(nanoseconds: 200_000_000)
        TextRecognizer.debugFails = false
        check(board.changeCount == changes && model.dirty && model.job == nil, "Auto-Zensur gescheitert: nichts gespeichert, nichts kopiert")

        // Schließen während „Folgen“ o. ä.: „Speichern“ wartet, statt nichts zu tun.
        VideoEditorWindowController.debugAnswer = .alertFirstButtonReturn
        defer { VideoEditorWindowController.debugAnswer = nil }
        model.autoRedact()
        let closes = window.windowShouldClose(window.window!)
        check(!closes, "Schließen während der Auto-Zensur: Fenster wartet")
        let done = await until(20) { model.job == nil && !model.dirty }
        check(done, "„Speichern“ lief nach der Auto-Zensur")

        // Beenden mit ungespeicherter Zensur: fragen, dann schreiben und erst danach beenden.
        let open = try await VideoEditorModel.load(model.item)
        let quitting = VideoEditorWindowController(model: open)
        VideoEditorWindowController.debugOpen(quitting)
        open.checkpoint()
        VideoEditorWindowController.debugAnswer = .alertThirdButtonReturn
        check(!VideoEditorWindowController.confirmQuit(), "Beenden: „Abbrechen“ lässt Knips laufen")
        VideoEditorWindowController.debugAnswer = .alertFirstButtonReturn
        check(VideoEditorWindowController.confirmQuit() && VideoEditorWindowController.savesPending, "Beenden: „Speichern“ gemerkt")
        var reply: Bool?
        QuitGuard.finish(timeout: 0.2) { reply = $0 }   // kürzer als der Export: darf ihn nicht abschneiden
        _ = await until(20) { reply != nil }
        check(reply == true && !open.dirty, "Beenden wartet auf das Video")
        // Speichern steht schon an, wartet aber noch auf die Auto-Zensur.
        open.checkpoint()
        open.autoRedact()
        quitting.debugSave(close: false)
        reply = nil
        check(QuitGuard.needsTime, "Beenden: angefordertes Speichern zählt als offen")
        QuitGuard.finish(timeout: 0.2) { reply = $0 }
        _ = await until(20) { reply != nil }
        check(reply == true && !open.dirty, "Beenden wartet auch auf Auto-Zensur und Speichern danach")
        quitting.windowWillClose(Notification(name: NSWindow.willCloseNotification))
    }

    // MARK: Auto-Zensur im Video

    /// Eine einzelne neue Zeile im sonst stehenden Bild: Früher galt es als unverändert und die Adresse blieb lesbar.
    private static func safetyDetection(_ out: URL, _ check: Check) async throws {
        print("Auto-Zensur im Video, Adresse erscheint in stehendem Bild:")
        let url = out.appendingPathComponent("tippen.mp4")
        try await typingVideo(url)
        let asset = AVURLAsset(url: url)
        VideoRedactor.debugRecognizedFrames = 0
        let found = try await VideoRedactor.detect(asset: asset, range: CMTimeRange(start: .zero, duration: try await asset.load(.duration)),
                                                   step: 0.5, style: .solid) { _ in }
        for r in found { print("      \(r.rect.integral) von \(String(format: "%.1f", r.start)) bis \(String(format: "%.1f", r.end)) s") }
        check(found.contains { $0.start < 1.6 && $0.end > 2.5 }, "gefunden (\(found.count))")
        check(VideoRedactor.debugRecognizedFrames == 2, "stehende Bilder nur einmal gelesen (\(VideoRedactor.debugRecognizedFrames) von 7)")
    }

    /// 1920 × 1080, 3 s: stehendes Dokument, ab 1,5 s eine kleine Zeile mit einer E-Mail-Adresse.
    private static func typingVideo(_ url: URL) async throws {
        try? FileManager.default.removeItem(at: url)
        let w = 1920, h = 1080, fps = 10
        func page(_ typed: Bool) -> CGImage {
            let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
            ctx.translateBy(x: 0, y: CGFloat(h)); ctx.scaleBy(x: 1, y: -1)
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)
            ctx.setFillColor(CGColor(gray: 1, alpha: 1)); ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
            func text(_ s: String, _ y: CGFloat) {
                NSAttributedString(string: s, attributes: [.font: NSFont.systemFont(ofSize: 15), .foregroundColor: NSColor.darkGray]).draw(at: CGPoint(x: 120, y: y))
            }
            for i in 0..<12 { text("Absatz \(i + 1): Die Lieferung erfolgt in zwei bis drei Werktagen.", 100 + CGFloat(i) * 30) }
            if typed { text("Antwort an: petra.beispiel@example.org", 700) }
            NSGraphicsContext.restoreGraphicsState()
            return ctx.makeImage()!
        }
        let images = [page(false), page(true)]
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: w, AVVideoHeightKey: h])
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA, kCVPixelBufferWidthKey as String: w, kCVPixelBufferHeightKey as String: h,
        ])
        writer.add(input)
        writer.startWriting()
        writer.startSession(atSourceTime: .zero)
        for i in 0..<(3 * fps) {
            while !input.isReadyForMoreMediaData { try await Task.sleep(nanoseconds: 2_000_000) }
            var pb: CVPixelBuffer?
            CVPixelBufferPoolCreatePixelBuffer(nil, adaptor.pixelBufferPool!, &pb)
            guard let buffer = pb else { continue }
            CVPixelBufferLockBaseAddress(buffer, [])
            let ctx = CGContext(data: CVPixelBufferGetBaseAddress(buffer), width: w, height: h, bitsPerComponent: 8,
                                bytesPerRow: CVPixelBufferGetBytesPerRow(buffer), space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
            ctx.draw(images[i * 2 >= 3 * fps ? 1 : 0], in: CGRect(x: 0, y: 0, width: w, height: h))
            CVPixelBufferUnlockBaseAddress(buffer, [])
            adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(i), timescale: CMTimeScale(fps)))
        }
        input.markAsFinished()
        await writer.finishWriting()
    }

    // MARK: Aufnahmen retten

    private static func safetyRescue(_ out: URL, _ check: Check) async throws {
        print("Aufnahmen ablegen und retten:")
        let store = CaptureStore.shared, fm = FileManager.default
        let settings = AppSettings.shared
        let normal = settings.saveFolder
        let fallback = out.appendingPathComponent("standard", isDirectory: true)
        let locked = out.appendingPathComponent("zu", isDirectory: true)
        try? fm.removeItem(at: fallback)
        try fm.createDirectory(at: locked, withIntermediateDirectories: true)
        try fm.setAttributes([.posixPermissions: 0o555], ofItemAtPath: locked.path)
        defer {
            try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: locked.path)
            settings.debugSaveFolder = nil
            CaptureStore.debugDefaultFolder = nil
        }
        func recording(_ name: String) async throws -> URL {
            let url = out.appendingPathComponent(name)
            _ = try await makeSampleVideo(url, seconds: 1)
            return url
        }

        // Ablageordner gesperrt → Standardordner.
        settings.debugSaveFolder = locked
        CaptureStore.debugDefaultFolder = fallback
        let moved = try await store.addVideo(from: try await recording("a.mp4"), scale: 1)
        check(moved.fileURL.path.hasPrefix(fallback.path) && fm.fileExists(atPath: moved.fileURL.path), "Ordner gesperrt: Video im Standardordner")

        // Beide gesperrt → Video bleibt in Knips, und der nächste Start legt es ab.
        CaptureStore.debugDefaultFolder = nil
        store.debugWriteFailures.removeAll()
        let kept = try await store.addVideo(from: try await recording("b.mp4"), scale: 1)
        check(kept.fileURL == store.originalURL(for: kept) && fm.fileExists(atPath: kept.fileURL.path) && !store.debugWriteFailures.isEmpty,
              "kein Ordner erreichbar: Video sicher in Knips, mit Meldung (\(store.debugWriteFailures))")
        store.purgeOriginals()
        check(store.item(with: kept.id) != nil && fm.fileExists(atPath: kept.fileURL.path), "„Originale löschen“ nimmt nie das einzige Exemplar")
        settings.debugSaveFolder = nil
        store.debugReload()
        let placed = await until(5) { store.item(with: kept.id).map { $0.fileURL.path.hasPrefix(normal.path) } ?? false }
        check(placed, "nächster Start: Video liegt im Ablageordner")

        // Original ohne Eintrag (Absturz beim Ablegen): zurückholen statt löschen. Abgelaufenes bleibt weg.
        let orphan = Paths.items.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let old = Paths.items.appendingPathComponent(UUID().uuidString, isDirectory: true)
        for dir in [orphan, old] {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            try fm.moveItem(at: try await recording("c.mp4"), to: dir.appendingPathComponent("original.mp4"))
        }
        try fm.setAttributes([.modificationDate: Date().addingTimeInterval(-90 * 24 * 3600)], ofItemAtPath: old.appendingPathComponent("original.mp4").path)
        let before = store.items.count
        store.debugReload()
        let back = await until(5) { store.items.count == before + 1 && !fm.fileExists(atPath: orphan.path) }
        check(back, "Video ohne Eintrag: zurückgeholt")
        check(!fm.fileExists(atPath: old.path), "abgelaufenes Video ohne Eintrag: entfernt")
        try await safetyOrphanedImages(out, normal, check)
        try await safetyVanishedFolder(out, normal, check)

        // Aufnahme, die nie zu Ende kam (Absturz): bis zum letzten Zwischenstand lesbar.
        let temp = out.appendingPathComponent("absturz", isDirectory: true)
        try? fm.removeItem(at: temp)
        try fm.createDirectory(at: temp, withIntermediateDirectories: true)
        try await interruptedVideo(temp.appendingPathComponent("aufnahme-\(UUID().uuidString).mp4"))
        try Data([1, 2, 3]).write(to: temp.appendingPathComponent("aufnahme-kaputt.mp4"))
        let rescued = await store.rescueRecordings(in: temp).rescued
        check(rescued.count == 1 && (rescued.first?.duration ?? 0) >= 2, "unterbrochene Aufnahme gerettet (\(rescued.map { String(format: "%.1f s", $0.duration ?? 0) }))")
        check(fm.fileExists(atPath: temp.appendingPathComponent("aufnahme-kaputt.mp4").path), "Unlesbares fasst die Rettung nicht an")
        try fm.setAttributes([.modificationDate: Date().addingTimeInterval(-7200)], ofItemAtPath: temp.appendingPathComponent("aufnahme-kaputt.mp4").path)
        let running = temp.appendingPathComponent("aufnahme-laeuft.mp4")
        try Data([1]).write(to: running)
        try fm.setAttributes([.modificationDate: Date().addingTimeInterval(-7200)], ofItemAtPath: running.path)
        CaptureStore.cleanTemp(in: temp, keeping: ["aufnahme-laeuft.mp4"])
        check(fm.fileExists(atPath: running.path) && !fm.fileExists(atPath: temp.appendingPathComponent("aufnahme-kaputt.mp4").path),
              "Aufräumen: laufende Aufnahme mit langem Stillstand bleibt, Reste gehen")

        // Größe des Videos: Was H.264 auf Intel-Macs nicht kann, wird verkleinert.
        func size(_ w: CGFloat, _ h: CGFloat, hevc: Bool = false) -> CGSize {
            let s = RecordingController.pixelScale(for: CGSize(width: w, height: h), scale: 2, hevc: hevc)
            return CGSize(width: (w * s).rounded(), height: (h * s).rounded())
        }
        func fits(_ s: CGSize) -> Bool { (s.width / 16).rounded(.up) * (s.height / 16).rounded(.up) <= 36_864 && max(s.width, s.height) <= 4096 }
        let sizes = [size(1440, 900), size(2560, 1440), size(2560, 1600), size(1600, 2560), size(3008, 1692), size(3840, 1600)]
        check(sizes.allSatisfy(fits) && sizes[0] == CGSize(width: 2880, height: 1800) && sizes[1] == CGSize(width: 4096, height: 2304),
              "H.264 höchstens 4096×2304 Pixel (\(sizes.map { "\(Int($0.width))×\(Int($0.height))" }.joined(separator: ", ")))")
        check(size(2560, 1600, hevc: true) == CGSize(width: 4096, height: 2560), "HEVC darf 4096×2560")
        try await safetyVideoSizes(out, check)
    }

    /// Kein Bild wird gestaucht, und der Encoder nimmt jede Größe an, die Knips ihm gibt. Welche er ablehnt, hängt vom Mac ab
    /// (Intel-Grafik, T2, Apple Silicon).
    private static func safetyVideoSizes(_ out: URL, _ check: Check) async throws {
        print("Größe der Videos:")
        func fit(_ w: CGFloat, _ h: CGFloat, _ scale: CGFloat = 1, hevc: Bool = false) -> RecordingController.VideoFit {
            RecordingController.fit(CGSize(width: w, height: h), scale: scale, hevc: hevc)
        }
        check(fit(701, 501) == .init(pixels: CGSize(width: 700, height: 500), scale: 1, taken: CGSize(width: 700, height: 500)), "701 × 501 pt → 700 × 500, nichts gestaucht")
        check(fit(701, 501, 2) == .init(pixels: CGSize(width: 1402, height: 1002), scale: 2, taken: CGSize(width: 701, height: 501)), "Retina 2×: alles drin")
        var squeezed: [String] = []
        for w in stride(from: 16, through: 5120, by: 173) {
            for h in stride(from: 16, through: 2880, by: 97) {
                for (scale, hevc) in [(1.0, false), (2.0, false), (2.0, true)] {
                    let f = fit(CGFloat(w), CGFloat(h), scale, hevc: hevc)
                    let exact = abs(f.taken.width * f.scale - f.pixels.width) < 0.01 && abs(f.taken.height * f.scale - f.pixels.height) < 0.01
                    let nearlyAll = f.taken.width <= CGFloat(w) && f.taken.height <= CGFloat(h) && CGFloat(w) - f.taken.width < 2 / f.scale && CGFloat(h) - f.taken.height < 2 / f.scale
                    if !exact || !nearlyAll { squeezed.append("\(w)×\(h)@\(scale)") }
                }
            }
        }
        check(squeezed.isEmpty, "Maßstab in beide Richtungen gleich, höchstens die letzte Spalte und Zeile fehlt \(squeezed.prefix(3))")

        for hevc in [false, true] {
            var refused: [String] = []
            for (w, h) in [(16, 16), (640, 16), (2000, 18), (4096, 16), (16, 900), (32, 32), (50, 50), (1366, 768), (4096, 2304)] {
                if let why = await encode(width: w, height: h, hevc: hevc, to: out.appendingPathComponent("groesse.mp4")) { refused.append("\(w)×\(h): \(why)") }
            }
            check(refused.isEmpty, "\(hevc ? "HEVC" : "H.264")-Encoder nimmt winzige und große Videos an \(refused)")
        }
    }

    /// Zehn Bilder mit den Einstellungen des Recorders schreiben und wieder lesen. Ergebnis: was nicht ging.
    private static func encode(width: Int, height: Int, hevc: Bool, to url: URL) async -> String? {
        try? FileManager.default.removeItem(at: url)
        defer { try? FileManager.default.removeItem(at: url) }
        do {
            let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
            let input = AVAssetWriterInput(mediaType: .video, outputSettings: ScreenRecorder.videoSettings(width: width, height: height, fps: 30, hevc: hevc))
            let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
                kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                kCVPixelBufferWidthKey as String: width, kCVPixelBufferHeightKey as String: height,
            ])
            guard writer.canAdd(input) else { return "Einstellungen abgelehnt" }
            writer.add(input)
            guard writer.startWriting() else { return writer.error?.localizedDescription ?? "Start" }
            writer.startSession(atSourceTime: .zero)
            for i in 0..<10 {
                var made: CVPixelBuffer?
                guard let pool = adaptor.pixelBufferPool, CVPixelBufferPoolCreatePixelBuffer(nil, pool, &made) == kCVReturnSuccess, let buffer = made else { return "kein Puffer" }
                CVPixelBufferLockBaseAddress(buffer, [])
                for (plane, value) in [(0, Int32(40 + i * 15)), (1, 128)] {
                    if let base = CVPixelBufferGetBaseAddressOfPlane(buffer, plane) {
                        memset(base, value, CVPixelBufferGetBytesPerRowOfPlane(buffer, plane) * CVPixelBufferGetHeightOfPlane(buffer, plane))
                    }
                }
                CVPixelBufferUnlockBaseAddress(buffer, [])
                while !input.isReadyForMoreMediaData {
                    if writer.status == .failed { return writer.error?.localizedDescription ?? "Schreiben" }
                    try await Task.sleep(nanoseconds: 1_000_000)
                }
                guard adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(i), timescale: 30)) else { return writer.error?.localizedDescription ?? "Bild \(i)" }
            }
            input.markAsFinished()
            await writer.finishWriting()
            guard writer.status == .completed else { return writer.error?.localizedDescription ?? "Abschluss" }
            let size = try await VideoInfo.pixelSize(of: AVURLAsset(url: url))
            return size == CGSize(width: width, height: height) ? nil : "gelesen \(size)"
        } catch {
            return error.localizedDescription
        }
    }

    /// Bilder ohne Eintrag: Das unberührte kommt zurück. Das bearbeitete Original ist unzensiert und bleibt in Knips. Passt das
    /// Bild gerade nirgends hin, versucht es der nächste Start noch einmal.
    private static func safetyOrphanedImages(_ out: URL, _ normal: URL, _ check: Check) async throws {
        let store = CaptureStore.shared, fm = FileManager.default
        guard let png = sampleImage().pngData() else { throw CaptureStore.StoreError.encode }
        let bare = Paths.items.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let edited = Paths.items.appendingPathComponent(UUID().uuidString, isDirectory: true)
        let taken = Date().addingTimeInterval(-3 * 24 * 3600)
        for dir in [bare, edited] {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            try png.write(to: dir.appendingPathComponent("original.png"))
            try fm.setAttributes([.modificationDate: taken], ofItemAtPath: dir.appendingPathComponent("original.png").path)
        }
        try Data("{}".utf8).write(to: edited.appendingPathComponent("document.json"))
        let before = store.items.count
        func files() -> Set<String> { Set((try? fm.contentsOfDirectory(atPath: normal.path)) ?? []) }
        let known = files()
        // Kein Platz: Der Ordner für den neuen Eintrag lässt sich nicht anlegen.
        try fm.setAttributes([.posixPermissions: 0o555], ofItemAtPath: Paths.items.path)
        store.debugReload()
        try await Task.sleep(nanoseconds: 1_500_000_000)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: Paths.items.path)
        check(fm.fileExists(atPath: bare.appendingPathComponent("original.png").path) && store.items.count == before, "Bild ohne Eintrag, kein Platz: bleibt für den nächsten Start")
        for name in files().subtracting(known) { try? fm.removeItem(at: normal.appendingPathComponent(name)) }
        store.debugReload()
        let back = await until(5) { store.items.count == before + 1 && !fm.fileExists(atPath: bare.path) }
        let item = store.items.first { abs($0.createdAt.timeIntervalSince(taken)) < 2 }
        check(back && item.map { fm.fileExists(atPath: $0.fileURL.path) } == true, "Bild ohne Eintrag: zurückgeholt, mit seiner Aufnahmezeit (\(item?.title ?? "–"))")
        check(fm.fileExists(atPath: edited.appendingPathComponent("original.png").path) && files().subtracting(known).count == 1,
              "bearbeitetes Bild ohne Eintrag: bleibt in Knips, nichts Unzensiertes in der Ablage")
        try? fm.removeItem(at: edited)
    }

    /// Der Ablageordner verschwindet zwischen Aufnahme und „Fertig“ (Laufwerk abgezogen, Ordner gelöscht).
    private static func safetyVanishedFolder(_ out: URL, _ normal: URL, _ check: Check) async throws {
        let store = CaptureStore.shared, fm = FileManager.default, settings = AppSettings.shared
        let folder = out.appendingPathComponent("laufwerk", isDirectory: true), fallback = out.appendingPathComponent("standard", isDirectory: true)
        let blocked = out.appendingPathComponent("gesperrt", isDirectory: true)
        try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: blocked.path)
        try? fm.removeItem(at: blocked)
        try fm.createDirectory(at: blocked, withIntermediateDirectories: true)
        settings.debugSaveFolder = blocked.appendingPathComponent("laufwerk", isDirectory: true)
        CaptureStore.debugDefaultFolder = fallback
        defer {
            try? fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: blocked.path)
            settings.debugSaveFolder = nil
            CaptureStore.debugDefaultFolder = nil
            try? fm.removeItem(at: folder)
        }
        let item = try store.addImage(sampleImage(), scale: 1)
        await store.waitUntilWritten(item.id)
        let there = item.fileURL.path.hasPrefix(blocked.path) && fm.fileExists(atPath: item.fileURL.path)
        // Laufwerk weg: Der Ordner fehlt und lässt sich nicht wieder anlegen.
        try fm.removeItem(at: settings.saveFolder)
        try fm.setAttributes([.posixPermissions: 0o555], ofItemAtPath: blocked.path)
        store.debugWriteFailures.removeAll()
        let black = blackImage(like: sampleImage())
        store.saveImage(black, document: ImageDocument(), for: item)
        await store.waitUntilWritten(item.id)
        let moved = store.current(item)
        check(there && moved.fileURL.path.hasPrefix(fallback.path) && ImageIOHelper.load(moved.fileURL).map(isBlack) == true && store.debugWriteFailures.isEmpty,
              "Laufwerk weg vor „Fertig“: neue Fassung im Standardordner (\(moved.fileURL.lastPathComponent))")
        // Noch einmal aus demselben Editor (mit der alten Kopie des Eintrags): dieselbe Datei, keine zweite.
        store.saveImage(black, document: ImageDocument(), for: item)
        await store.waitUntilWritten(item.id)
        check(store.current(item).fileURL == moved.fileURL, "das nächste Speichern trifft dieselbe Datei")
        // Nur gelöscht: Der Ordner entsteht neu.
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: blocked.path)
        let second = try store.addImage(sampleImage(), scale: 1)
        await store.waitUntilWritten(second.id)
        try fm.removeItem(at: settings.saveFolder)
        store.saveImage(black, document: ImageDocument(), for: second)
        await store.waitUntilWritten(second.id)
        check(store.current(second).fileURL == second.fileURL && fm.fileExists(atPath: second.fileURL.path) && store.debugWriteFailures.isEmpty,
              "Ordner nur gelöscht: neu angelegt, Datei liegt wieder dort")
    }

    private static func blackImage(like image: CGImage) -> CGImage {
        let ctx = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        ctx.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return ctx.makeImage()!
    }

    /// Mitte schwarz?
    private static func isBlack(_ image: CGImage) -> Bool {
        var pixel: [UInt8] = [255, 255, 255, 255]
        let ctx = CGContext(data: &pixel, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        ctx?.draw(image, in: CGRect(x: -image.width / 2, y: -image.height / 2, width: image.width, height: image.height))
        return pixel[0] < 10 && pixel[1] < 10 && pixel[2] < 10
    }

    /// Schreibt 6 s Video mit Zwischenständen und kopiert die Datei, bevor der Writer abschließt — wie nach einem Absturz.
    private static func interruptedVideo(_ url: URL) async throws {
        let live = url.deletingLastPathComponent().appendingPathComponent("laufend.mp4")
        let writer = try AVAssetWriter(outputURL: live, fileType: .mp4)
        writer.movieFragmentInterval = CMTime(value: 1, timescale: 1)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 640, AVVideoHeightKey: 360])
        input.expectsMediaDataInRealTime = true
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA, kCVPixelBufferWidthKey as String: 640, kCVPixelBufferHeightKey as String: 360,
        ])
        writer.add(input)
        writer.startWriting()
        writer.startSession(atSourceTime: .zero)
        for i in 0..<180 {
            while !input.isReadyForMoreMediaData { try await Task.sleep(nanoseconds: 2_000_000) }
            var pb: CVPixelBuffer?
            CVPixelBufferPoolCreatePixelBuffer(nil, adaptor.pixelBufferPool!, &pb)
            guard let buffer = pb else { continue }
            adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(i), timescale: 30))
        }
        try await Task.sleep(nanoseconds: 700_000_000)
        try FileManager.default.copyItem(at: live, to: url)
        writer.cancelWriting()
        try? FileManager.default.removeItem(at: live)
    }
}
#endif
