#if KNIPS_DEV
import AppKit
import AVFoundation
import Carbon
import ScreenCaptureKit
import SwiftUI
import Vision

/// `Knips --selftest <test> <ausgabeordner>` — prüft Renderer, Erkennung, UI und Video ohne
/// den Bildschirm zu übernehmen. Läuft isoliert in `<ausgabeordner>/sandbox`.
@MainActor enum SelfTest {
    static func run(_ args: [String]) -> Int32 {
        guard args.count >= 2 else {
            print("Aufruf: --selftest render|detect|ui|selection|settings|links|telemetry|update|video|safety|robust|import|capture|record <ordner>")
            return 2
        }
        setvbuf(stdout, nil, _IOLBF, 0)   // Zeile für Zeile, auch in eine Datei — nach einem Absturz fehlt sonst alles
        let out = URL(fileURLWithPath: args[1], isDirectory: true)
        Paths.ensure(out)
        setenv("KNIPS_TEST_DIR", out.appendingPathComponent("sandbox").path, 1)
        // Einstellungen nur in der Sandbox-Domäne, jeder Test beginnt mit den Standardwerten.
        guard UserDefaults.knips != .standard else {
            print("FEHLER: Einstellungen nicht in der Sandbox-Domäne")
            return 1
        }
        UserDefaults.standard.removePersistentDomain(forName: UserDefaults.sandboxSuite)
        // Eigene Domäne für gleichzeitige Läufe: nichts zurücklassen.
        defer {
            if ProcessInfo.processInfo.environment["KNIPS_TEST_DOMAIN"] != nil {
                UserDefaults.standard.removePersistentDomain(forName: UserDefaults.sandboxSuite)
            }
        }
        do {
            switch args[0] {
            case "render": try render(out)
            case "detect": try detect(out)
            case "prepare": try TextRecognizer.prepare()
            case "ui": try runAsync { try await ui(out) }
            case "selection": try selection(out)
            case "placement": try runAsync { try await placement(out) }
            case "live":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await live(out, mode: args.count > 2 ? args[2] : "beide") }
            case "menu":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await menu(out) }
            case "history":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await history(out) }
            case "cards":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await cards(out) }
            case "settings":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await settings(out, panes: args.count > 2 ? args[2].split(separator: ",").compactMap { SettingsPane(rawValue: String($0)) } : SettingsPane.allCases) }
            case "links":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await links(out) }
            case "telemetry": try runAsync { try await telemetry(out, live: args.count > 2 && args[2] == "live") }
            case "video": try runAsync { try await video(out) }
            case "capture": try runAsync { try await capture() }
            case "output":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await output(out) }
            case "shortcut-roundtrip":
                // Schaltet ⌃⌘⇧3 (ID 29) kurz ab und wieder ein — prüft den Übernahme-Mechanismus.
                func state() -> String {
                    let d = (CFPreferencesCopyAppValue("AppleSymbolicHotKeys" as CFString, "com.apple.symbolichotkeys" as CFString) as? [String: Any])?["29"] as? [String: Any]
                    return "\(d?["enabled"] ?? "fehlt")"
                }
                print("vorher: \(state())")
                SystemShortcuts.takeOver([29])
                CFPreferencesAppSynchronize("com.apple.symbolichotkeys" as CFString)
                print("abgeschaltet: \(state()) · übernommen=\(SystemShortcuts.hasTakenOver)")
                SystemShortcuts.restore()
                print("wiederhergestellt: \(state()) · übernommen=\(SystemShortcuts.hasTakenOver)")
            case "perf":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await perf(out) }
            case "record": try runAsync { try await record(out, seconds: Double(args.count > 2 ? args[2] : "3") ?? 3, flags: Set(args.dropFirst(3))) }
            case "record-bench": try runAsync { try await recordBench(out) }
            case "audiomix": try runAsync { try await audioMix(out, long: args.count > 2 && args[2] == "lang") }
            case "track": try runAsync { try await track(out) }
            case "stitch": try stitch(out)
            case "ocr-bench": try ocrBench(out)
            case "robust": try robust(out)
            case "import":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await importing(out) }
            case "safety":
                NSApp.setActivationPolicy(.accessory)
                try runAsync { try await safety(out) }
            case "chrome": try runAsync { try await chrome(out) }
            case "update":
                let feed = args.count > 2 ? URL(fileURLWithPath: args[2], isDirectory: true) : nil
                try runAsync { try await update(out, feedDir: feed) }
            case "update-installed":
                guard args.count > 3 else {
                    print("Aufruf: --selftest update-installed <ordner> <Knips.app> <build>")
                    return 2
                }
                try runAsync { try await updateInstalled(out, app: URL(fileURLWithPath: args[2], isDirectory: true), build: args[3]) }
            default:
                print("Unbekannter Test \(args[0])")
                return 2
            }
            print("OK")
            return 0
        } catch {
            print("FEHLER: \(error.localizedDescription)")
            return 1
        }
    }

    private static func runAsync(_ body: @escaping @MainActor () async throws -> Void) throws {
        var result: Result<Void, Error>?
        Task { @MainActor in
            do { try await body(); result = .success(()) } catch { result = .failure(error) }
        }
        while result == nil { RunLoop.main.run(until: Date().addingTimeInterval(0.05)) }
        try result!.get()
    }

    // MARK: Testbild

    /// Erfundener Stripe-Schlüssel im Testbild. Absichtlich zusammengesetzt: Im Quelltext steht so nie
    /// „sk_“ + „live_“ direkt vor Buchstaben/Ziffern, damit Secret-Scanner (GitHub-Push-Schutz) nicht anschlagen.
    static let sampleStripeKey = "sk_" + "live_KnipsBeispiel42"
    static let sampleStripeLine = "Stripe-Key: " + sampleStripeKey

    /// Nachgebautes App-Fenster mit typischen sensiblen Daten (alle fiktiv).
    static func sampleImage(width: Int = 1400, height: Int = 880, scale: CGFloat = 2, email: String = "erika.mustermann@example.com") -> CGImage {
        let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!,
                            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
        ctx.translateBy(x: 0, y: CGFloat(height))
        ctx.scaleBy(x: 1, y: -1)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)
        let W = CGFloat(width), H = CGFloat(height)
        ctx.setFillColor(CGColor(srgbRed: 0.93, green: 0.94, blue: 0.96, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: W, height: H))
        ctx.setFillColor(CGColor(srgbRed: 0.84, green: 0.85, blue: 0.88, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: W, height: 34 * scale))
        for (i, c) in [NSColor.systemRed, .systemYellow, .systemGreen].enumerated() {
            ctx.setFillColor(c.cgColor)
            ctx.fillEllipse(in: CGRect(x: (14 + CGFloat(i) * 20) * scale, y: 11 * scale, width: 12 * scale, height: 12 * scale))
        }
        ctx.setFillColor(CGColor(srgbRed: 0.2, green: 0.22, blue: 0.27, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 34 * scale, width: 170 * scale, height: H - 34 * scale))
        func text(_ s: String, _ x: CGFloat, _ y: CGFloat, size: CGFloat = 14, weight: NSFont.Weight = .regular, color: NSColor = .black) {
            NSAttributedString(string: s, attributes: [.font: NSFont.systemFont(ofSize: size * scale, weight: weight), .foregroundColor: color])
                .draw(at: CGPoint(x: x * scale, y: y * scale))
        }
        for (i, s) in ["Übersicht", "Kunden", "Rechnungen", "Einstellungen"].enumerated() {
            text(s, 18, 56 + CGFloat(i) * 30, size: 13, weight: .medium, color: .white)
        }
        text("Kundendaten", 196, 52, size: 22, weight: .bold)
        text("Name: Erika Mustermann", 196, 96)
        text("E-Mail: " + email, 196, 124)
        text("Telefon: +49 170 1234567", 196, 152)
        text("IBAN: DE89 3704 0044 0532 0130 00", 196, 180)
        text(sampleStripeLine, 196, 208, size: 13, color: .darkGray)
        text("Bestellung #48213 wurde am 03.10. versendet und ist unterwegs.", 196, 252)
        text("Hinweis: Lieferzeit 2–3 Werktage, Sendungsverfolgung folgt per Mail.", 196, 280, color: .darkGray)
        ctx.setFillColor(NSColor.systemBlue.cgColor)
        ctx.addPath(CGPath(roundedRect: CGRect(x: 196 * scale, y: 318 * scale, width: 140 * scale, height: 30 * scale),
                           cornerWidth: 7 * scale, cornerHeight: 7 * scale, transform: nil))
        ctx.fillPath()
        text("Speichern", 232, 324, size: 13, weight: .semibold, color: .white)
        NSGraphicsContext.restoreGraphicsState()
        return ctx.makeImage()!
    }

    private static func write(_ image: CGImage, _ url: URL) throws {
        guard let data = image.pngData() else { throw CaptureStore.StoreError.encode }
        try data.write(to: url)
        print("→ \(url.path) (\(image.width)×\(image.height))")
    }

    // MARK: Renderer

    static func render(_ out: URL) throws {
        let base = sampleImage()
        let scale: CGFloat = 2
        var doc = ImageDocument()
        func a(_ kind: AnnotationKind, _ s: CGPoint, _ e: CGPoint, color: RGBA = .red, size: StrokeSize = .medium) -> Annotation {
            Annotation(kind: kind, start: s, end: e, color: color, size: size)
        }
        doc.annotations.append(a(.arrow, CGPoint(x: 1260, y: 120), CGPoint(x: 1040, y: 230)))
        doc.annotations.append(a(.rectangle, CGPoint(x: 380, y: 490), CGPoint(x: 1300, y: 580), color: .blue))
        doc.annotations.append(a(.ellipse, CGPoint(x: 380, y: 620), CGPoint(x: 700, y: 720), color: .green, size: .small))
        doc.annotations.append(a(.line, CGPoint(x: 760, y: 680), CGPoint(x: 1200, y: 760), color: .purple, size: .large))
        doc.annotations.append(a(.highlight, CGPoint(x: 386, y: 500), CGPoint(x: 900, y: 532), color: .yellow))
        var counter = a(.counter, CGPoint(x: 360, y: 200), .zero); counter.number = 1
        var counter2 = a(.counter, CGPoint(x: 360, y: 256), .zero, color: .orange); counter2.number = 2
        doc.annotations += [counter, counter2]
        var t = a(.text, CGPoint(x: 820, y: 640), .zero, color: .red, size: .large); t.text = "Hier klicken!"
        doc.annotations.append(t)
        var r1 = a(.redact, CGPoint(x: 520, y: 236), CGPoint(x: 1130, y: 272)); r1.redactStyle = .pixelate
        var r2 = a(.redact, CGPoint(x: 498, y: 348), CGPoint(x: 1010, y: 384)); r2.redactStyle = .blur
        var r3 = a(.redact, CGPoint(x: 600, y: 404), CGPoint(x: 1300, y: 440)); r3.redactStyle = .solid
        doc.annotations += [r1, r2, r3]
        let effects = EffectsCache(base: base, scale: scale)
        try write(base, out.appendingPathComponent("render-original.png"))
        guard let full = Renderer.render(base: base, document: doc, scale: scale, effects: effects) else { throw CaptureStore.StoreError.encode }
        try write(full, out.appendingPathComponent("render-annotiert.png"))
        doc.crop = CGRect(x: 340, y: 60, width: 1000, height: 420)
        guard let cropped = Renderer.render(base: base, document: doc, scale: scale, effects: effects) else { throw CaptureStore.StoreError.encode }
        try write(cropped, out.appendingPathComponent("render-zugeschnitten.png"))
        guard cropped.width == 1000, cropped.height == 420 else { throw CaptureError.noDisplay }
    }

    static func detect(_ out: URL) throws {
        let base = sampleImage()
        let findings = try SensitiveDetector.detectSync(in: base)
        for f in findings { print("  \(f.kind.title): \(f.text) @ \(Int(f.rect.minX)),\(Int(f.rect.minY)) \(Int(f.rect.width))×\(Int(f.rect.height))") }
        var doc = ImageDocument()
        for f in findings {
            var a = Annotation(kind: .redact, start: f.rect.origin, end: CGPoint(x: f.rect.maxX, y: f.rect.maxY))
            a.redactStyle = .pixelate
            doc.annotations.append(a)
        }
        if let img = Renderer.render(base: base, document: doc, scale: 2, effects: EffectsCache(base: base, scale: 2)) {
            try? write(img, out.appendingPathComponent("auto-zensur.png"))
        }
        // Großes Bild (wird für die Erkennung verkleinert): Fundstellen müssen genau doppelt so groß sein.
        let big = sampleImage(width: 2800, height: 1760, scale: 4)
        let bigFindings = try SensitiveDetector.detectSync(in: big)
        for f in bigFindings { print("  2×: \(f.kind.title) @ \(Int(f.rect.minX)),\(Int(f.rect.minY)) \(Int(f.rect.width))×\(Int(f.rect.height))") }
        if let big = Renderer.render(base: big, document: ImageDocument(annotations: bigFindings.map {
            var a = Annotation(kind: .redact, start: $0.rect.origin, end: CGPoint(x: $0.rect.maxX, y: $0.rect.maxY))
            a.redactStyle = .solid
            return a
        }), scale: 4, effects: EffectsCache(base: big, scale: 4)) {
            try? write(ImageIOHelper.downscale(big, maxPixel: 1400), out.appendingPathComponent("auto-zensur-gross.png"))
        }
        let kinds = Set(findings.map(\.kind))
        print("Gefunden: \(findings.count) — Arten: \(kinds.map(\.title).sorted().joined(separator: ", "))")
        // Muster ohne OCR
        let samples = ["kontakt@example.com", "DE89 3704 0044 0532 0130 00", "4111 1111 1111 1111", "ghp_abcdefghijklmnopqrstuvwxyz123456",
                       "Bestellung 48213 versendet", "0170 1234567", "192.168.178.1", "Passwort: hunter22"]
        for s in samples { print("  „\(s)“ → \(SensitiveDetector.matches(in: s).map(\.0.title))") }
        // Pflicht-Treffer: Texterkennung + Muster müssen den erfundenen Schlüssel vollständig finden (normal und 2×).
        var missing: [String] = []
        for (name, list) in [("1×", findings), ("2×", bigFindings)] {
            if !list.contains(where: { $0.kind == .secret && $0.text == sampleStripeKey }) { missing.append("Stripe-Key \(name)") }
            if !list.contains(where: { $0.kind == .email && $0.text == "erika.mustermann@example.com" }) { missing.append("E-Mail \(name)") }
        }
        if SensitiveDetector.matches(in: "kontakt@example.com").map(\.0) != [.email] { missing.append("Muster E-Mail") }
        if SensitiveDetector.matches(in: sampleStripeKey).map(\.0) != [.secret] { missing.append("Muster Stripe-Key") }
        if !missing.isEmpty { throw CheckFailed(message: "Nicht erkannt: \(missing.joined(separator: ", "))") }
        print("   ✓ Stripe-Key „\(sampleStripeKey)“ und E-Mail erkannt (1× und 2×)")
        try detectLarge(out)
    }

    // MARK: UI

    static func snapshot(_ view: NSView, _ url: URL) throws {
        view.layoutSubtreeIfNeeded()
        guard let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { throw CaptureStore.StoreError.encode }
        view.cacheDisplay(in: view.bounds, to: rep)
        guard let cg = rep.cgImage else { throw CaptureStore.StoreError.encode }
        try write(cg, url)
    }

    static func ui(_ out: URL) async throws {
        let store = CaptureStore.shared
        let image = sampleImage()
        let item = try store.addImage(image, scale: 2)
        var doc = ImageDocument()
        var arrow = Annotation(kind: .arrow, start: CGPoint(x: 1200, y: 100), end: CGPoint(x: 1000, y: 220))
        arrow.size = .medium
        var red = Annotation(kind: .redact, start: CGPoint(x: 520, y: 236), end: CGPoint(x: 1130, y: 272))
        red.redactStyle = .pixelate
        doc.annotations = [arrow, red]

        // Editor
        let editor = EditorWindowController(item: item, base: image, document: doc, tool: .redact)
        editor.model.selectedID = red.id
        let window = editor.window!
        window.setContentSize(NSSize(width: 1120, height: 620))
        window.contentView?.layoutSubtreeIfNeeded()
        try snapshot(window.contentView!, out.appendingPathComponent("ui-editor.png"))
        editor.model.startCrop()
        window.contentView?.layoutSubtreeIfNeeded()
        try snapshot(window.contentView!, out.appendingPathComponent("ui-editor-zuschneiden.png"))

        // Quick-Access-Karten
        let rendered = Renderer.render(base: image, document: doc, scale: 2, effects: EffectsCache(base: image, scale: 2))!
        let saved = store.saveImage(rendered, document: doc, for: item)
        await store.waitUntilWritten(item.id)
        let second = try store.addImage(sampleImage(width: 900, height: 1200), scale: 2)
        var video = second
        video.kind = .video
        video.duration = 14
        let model = QuickAccessModel()
        model.cards = [video, saved]
        model.hovered = saved.id
        let root = QuickAccessRoot(model: model, actions: QuickAccessController.shared.actions)
        let host = NSHostingView(rootView: root)
        host.frame = NSRect(origin: .zero, size: QuickAccessController.panelSize(cards: 2))
        host.appearance = NSAppearance(named: .darkAqua)
        let backdrop = NSView(frame: host.frame)
        backdrop.wantsLayer = true
        backdrop.layer?.backgroundColor = NSColor(srgbRed: 0.35, green: 0.42, blue: 0.55, alpha: 1).cgColor
        backdrop.addSubview(host)
        let panelWindow = NSWindow(contentRect: host.frame, styleMask: .borderless, backing: .buffered, defer: false)
        panelWindow.contentView = backdrop
        try snapshot(backdrop, out.appendingPathComponent("ui-karten.png"))

        // Volle Spalte (hier 3 Karten hoch): weitere Karten stapeln sich rechts daneben.
        var extra: [CaptureItem] = []
        for (w, h) in [(1400, 880), (1600, 700), (900, 1200)] {
            let more = try store.addImage(sampleImage(width: w, height: h), scale: 2)
            await store.waitUntilWritten(more.id)
            extra.append(more)
        }
        let gridModel = QuickAccessModel()
        gridModel.cards = [video, saved] + extra
        gridModel.rows = 3
        gridModel.hovered = extra.last?.id
        let gridHost = NSHostingView(rootView: QuickAccessRoot(model: gridModel, actions: QuickAccessController.shared.actions))
        gridHost.frame = NSRect(origin: .zero, size: QuickAccessController.panelSize(cards: gridModel.cards.count, rows: gridModel.rows))
        gridHost.appearance = NSAppearance(named: .darkAqua)
        let gridBackdrop = NSView(frame: gridHost.frame)
        gridBackdrop.wantsLayer = true
        gridBackdrop.layer?.backgroundColor = backdrop.layer?.backgroundColor
        gridBackdrop.addSubview(gridHost)
        let gridWindow = NSWindow(contentRect: gridHost.frame, styleMask: .borderless, backing: .buffered, defer: false)
        gridWindow.contentView = gridBackdrop
        try snapshot(gridBackdrop, out.appendingPathComponent("ui-karten-spalten.png"))
    }

    static func selection(_ out: URL) throws {
        guard let screen = NSScreen.main else { throw CaptureError.noDisplay }
        let size = screen.frame.size
        let scale = screen.backingScaleFactor
        let img = sampleImage(width: Int(size.width * scale), height: Int(size.height * scale), scale: scale)
        let frozen = FrozenScreen(screen: screen, display: nil, image: img)
        let windows = [WindowInfo(windowID: 1, frame: CGRect(x: screen.frame.minX + 420, y: screen.frame.minY + 300, width: 700, height: 420),
                                  owner: "Test", title: "Fenster")]
        for (name, windowMode) in [("bereich", false), ("fenster", true)] {
            let overlay = SelectionOverlay(screens: [screen], windows: windows, purpose: .screenshot, windowMode: windowMode) { _ in }
            let view = SelectionView(screen: screen, overlay: overlay, image: frozen.image)
            view.frame = NSRect(origin: .zero, size: size)
            overlay.mouseMoved(to: CGPoint(x: screen.frame.minX + 700, y: screen.frame.minY + 520))
            if !windowMode { view.debugSelect(CGRect(x: 300, y: 380, width: 640, height: 300)) }
            view.layout()
            view.refresh()
            try renderLayer(view.layer!, size: size, scale: scale, url: out.appendingPathComponent("ui-auswahl-\(name).png"))
        }

        // Bevor das Standbild da ist (der erste ScreenCaptureKit-Aufruf dauert): Das Overlay ist durchsichtig und dunkelt
        // den laufenden Bildschirm nur ab — nie schwarz. Danach deckt das Standbild alles.
        let overlay = SelectionOverlay(screens: [screen], windows: [], purpose: .screenshot, windowMode: false) { _ in }
        let view = SelectionView(screen: screen, overlay: overlay)
        view.frame = NSRect(origin: .zero, size: size)
        overlay.mouseMoved(to: CGPoint(x: screen.frame.maxX - 2, y: screen.frame.maxY - 2))
        view.layout()
        view.refresh()
        let early = renderContext(view.layer!, size: size, scale: scale)
        try write(early.makeImage()!, out.appendingPathComponent("ui-auswahl-vor-standbild.png"))
        let earlyAlpha = alpha(early, x: early.width / 2, y: early.height / 2)
        view.setImage(frozen.image)
        view.refresh()
        let late = renderContext(view.layer!, size: size, scale: scale)
        let lateAlpha = alpha(late, x: late.width / 2, y: late.height / 2)
        let ok = (0.3...0.5).contains(earlyAlpha) && lateAlpha > 0.99
        print("   \(ok ? "ok    " : "FALSCH") vor dem Standbild durchsichtig abgedunkelt (Deckkraft \(String(format: "%.2f", earlyAlpha))), danach deckend (\(String(format: "%.2f", lateAlpha)))")
        if !ok { throw CheckFailed(message: "Overlay vor dem Standbild nicht durchsichtig") }

        // Tasten und Ziehen (nur Modell und Ansicht, nie auf dem Bildschirm).
        var failed: [String] = []
        func check(_ name: String, _ ok: Bool) {
            print("   \(ok ? "ok    " : "FALSCH") \(name)")
            if !ok { failed.append(name) }
        }
        var results: [SelectionResult] = []
        let input = SelectionOverlay(screens: [screen], windows: windows, purpose: .screenshot, windowMode: false) { results.append($0) }
        let inputView = SelectionView(screen: screen, overlay: input)
        inputView.frame = NSRect(origin: .zero, size: size)
        // Gehaltene Tasten: Die Wiederholungen dürfen weder umschalten noch aufnehmen.
        _ = input.debugKey(49)
        for _ in 0..<5 { _ = input.debugKey(49, isRepeat: true) }
        check("gehaltene Leertaste schaltet nur einmal um", input.windowMode)
        _ = input.debugKey(49)
        check("zweiter Druck der Leertaste schaltet zurück", !input.windowMode)
        _ = input.debugKey(36, isRepeat: true)
        check("Wiederholung von ⏎ nimmt nichts auf", results.isEmpty)
        // Ziehen mit halben Punkten (Retina): Der Bereich liegt auf ganzen Punkten — genau der gezeichnete Rahmen.
        func mouse(_ type: NSEvent.EventType, _ p: CGPoint) -> NSEvent? {
            NSEvent.mouseEvent(with: type, location: p, modifierFlags: [], timestamp: 0, windowNumber: 0, context: nil, eventNumber: 0,
                               clickCount: 1, pressure: 1)
        }
        if let down = mouse(.leftMouseDown, CGPoint(x: 100.5, y: 200.5)), let drag = mouse(.leftMouseDragged, CGPoint(x: 301.4, y: 320.6)),
           let up = mouse(.leftMouseUp, CGPoint(x: 301.4, y: 320.6)) {
            inputView.mouseDown(with: down)
            inputView.mouseDragged(with: drag)
            inputView.mouseUp(with: up)
        }
        var area = CGRect.null
        if case .area(_, let rect)? = results.first { area = rect }
        check("Ziehen von (100,5 | 200,5) nach (301,4 | 320,6) → ganzer Bereich 101, 201, 200 × 120 (\(area))",
              area == CGRect(x: 101, y: 201, width: 200, height: 120))
        results.removeAll()
        let enter = SelectionOverlay(screens: [screen], windows: windows, purpose: .screenshot, windowMode: false) { results.append($0) }
        _ = enter.debugKey(36)
        var full = false
        if case .fullScreen? = results.first { full = true }
        check("frisches ⏎ = ganzer Bildschirm", full && results.count == 1)
        if !failed.isEmpty { throw CheckFailed(message: "Auswahl falsch: \(failed.joined(separator: "; "))") }
    }

    private static func renderContext(_ layer: CALayer, size: CGSize, scale: CGFloat) -> CGContext {
        let w = Int(size.width * scale), h = Int(size.height * scale)
        let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue)!
        ctx.scaleBy(x: scale, y: scale)
        layer.render(in: ctx)
        return ctx
    }

    /// Deckkraft 0…1 eines Pixels (premultipliedFirst: A zuerst).
    private static func alpha(_ ctx: CGContext, x: Int, y: Int) -> Double {
        guard let data = ctx.data else { return 0 }
        return Double(data.load(fromByteOffset: y * ctx.bytesPerRow + x * 4, as: UInt8.self)) / 255
    }

    private static func renderLayer(_ layer: CALayer, size: CGSize, scale: CGFloat, url: URL) throws {
        try write(renderContext(layer, size: size, scale: scale).makeImage()!, url)
    }

    // MARK: Video

    /// `movingFrames`: ab diesem Bild steht das Video still (wie eine ruhige Bildschirmaufnahme).
    static func makeSampleVideo(_ url: URL, seconds: Int = 3, fps: Int = 30, hevc: Bool = false, movingFrames: Int? = nil,
                                scroll: CGFloat = 0) async throws -> CGRect {
        try? FileManager.default.removeItem(at: url)
        let w = 1280, h = 720
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [AVVideoCodecKey: hevc ? AVVideoCodecType.hevc : AVVideoCodecType.h264, AVVideoWidthKey: w, AVVideoHeightKey: h])
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA, kCVPixelBufferWidthKey as String: w, kCVPixelBufferHeightKey as String: h,
        ])
        writer.add(input)
        writer.startWriting()
        writer.startSession(atSourceTime: .zero)
        let emailRect = CGRect(x: 120, y: 300, width: 640, height: 50)
        for i in 0..<(seconds * fps) {
            while !input.isReadyForMoreMediaData { try await Task.sleep(nanoseconds: 2_000_000) }
            var pb: CVPixelBuffer?
            CVPixelBufferPoolCreatePixelBuffer(nil, adaptor.pixelBufferPool!, &pb)
            guard let buffer = pb else { continue }
            CVPixelBufferLockBaseAddress(buffer, [])
            let ctx = CGContext(data: CVPixelBufferGetBaseAddress(buffer), width: w, height: h, bitsPerComponent: 8,
                                bytesPerRow: CVPixelBufferGetBytesPerRow(buffer), space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
            ctx.translateBy(x: 0, y: CGFloat(h)); ctx.scaleBy(x: 1, y: -1)
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)
            ctx.setFillColor(CGColor(srgbRed: 0.95, green: 0.95, blue: 0.97, alpha: 1))
            ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
            let f = min(i, movingFrames ?? i)
            ctx.setFillColor(NSColor.systemBlue.cgColor)
            ctx.fill(CGRect(x: 100 + f * 8, y: 520, width: 120, height: 80))
            NSAttributedString(string: "Frame \(f)", attributes: [.font: NSFont.systemFont(ofSize: 32, weight: .bold)]).draw(at: CGPoint(x: 120, y: 120))
            let dy = scroll * CGFloat(i)
            NSAttributedString(string: "Mail: max.muster@example.org", attributes: [.font: NSFont.systemFont(ofSize: 34)]).draw(at: CGPoint(x: 124, y: 304 - dy))
            if scroll > 0 {
                NSAttributedString(string: "Kundennummer 48213 · Rechnung", attributes: [.font: NSFont.systemFont(ofSize: 28)]).draw(at: CGPoint(x: 124, y: 380 - dy))
            }
            NSGraphicsContext.restoreGraphicsState()
            CVPixelBufferUnlockBaseAddress(buffer, [])
            adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(i), timescale: CMTimeScale(fps)))
        }
        input.markAsFinished()
        await writer.finishWriting()
        return emailRect
    }

    static func video(_ out: URL) async throws {
        let src = out.appendingPathComponent("video-original.mp4")
        let emailRect = try await makeSampleVideo(src)
        let asset = AVURLAsset(url: src)
        let state = RedactionState(scale: 1)
        state.set([VideoRedaction(rect: emailRect, start: 0.5, end: 2.5, style: .pixelate)])
        let range = CMTimeRange(start: CMTime(seconds: 0.2, preferredTimescale: 600), end: CMTime(seconds: 2.8, preferredTimescale: 600))
        let exported = out.appendingPathComponent("video-zensiert.mp4")
        try await VideoRedactor.exportMP4(asset: asset, state: state, range: range, to: exported) { _ in }
        let exportedAsset = AVURLAsset(url: exported)
        let duration = try await exportedAsset.load(.duration).seconds
        print("Export-Dauer: \(String(format: "%.2f", duration)) s (erwartet ≈ 2,6 s)")
        let gen = AVAssetImageGenerator(asset: exportedAsset)
        gen.requestedTimeToleranceBefore = .zero
        gen.requestedTimeToleranceAfter = .zero
        // Exportzeit 1,3 s = Quellzeit 1,5 s (zensiert), Exportzeit 0,1 s = Quelle 0,3 s (noch nicht zensiert)
        try write(try await gen.image(at: CMTime(seconds: 1.3, preferredTimescale: 600)).image, out.appendingPathComponent("video-frame-zensiert.png"))
        try write(try await gen.image(at: CMTime(seconds: 0.1, preferredTimescale: 600)).image, out.appendingPathComponent("video-frame-vorher.png"))

        // Ruhiges Video: 1 s Bewegung, 3 s Stillstand → wenige GIF-Bilder
        let calm = out.appendingPathComponent("video-ruhig.mp4")
        _ = try await makeSampleVideo(calm, seconds: 4, movingFrames: 30)
        let calmGIF = out.appendingPathComponent("video-ruhig.gif")
        let calmAsset = AVURLAsset(url: calm)
        _ = try await VideoRedactor.exportGIF(asset: calmAsset, state: RedactionState(scale: 1),
                                              range: CMTimeRange(start: .zero, duration: try await calmAsset.load(.duration)),
                                              fps: 10, width: 640, to: calmGIF) { _ in }
        let calmSrc = CGImageSourceCreateWithURL(calmGIF as CFURL, nil)!
        let calmFrames = CGImageSourceGetCount(calmSrc)
        let total = (0..<calmFrames).reduce(0.0) { sum, i in
            let p = CGImageSourceCopyPropertiesAtIndex(calmSrc, i, nil) as? [String: Any]
            let g = p?[kCGImagePropertyGIFDictionary as String] as? [String: Any]
            return sum + ((g?[kCGImagePropertyGIFUnclampedDelayTime as String] as? Double) ?? 0)
        }
        let calmKB = ((try? FileManager.default.attributesOfItem(atPath: calmGIF.path)[.size] as? Int) ?? 0) / 1024
        print("Ruhiges GIF: \(calmFrames) statt 40 Bilder, Gesamtdauer \(String(format: "%.1f", total)) s, \(calmKB) KB")
        // Kleine Änderung (12×18 px „Mauszeiger“ auf 1280 px Breite) muss erkannt werden
        let base = sampleImage(width: 1280, height: 720, scale: 1)
        let ctx = CGContext(data: nil, width: 1280, height: 720, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue)!
        ctx.draw(base, in: CGRect(x: 0, y: 0, width: 1280, height: 720))
        ctx.setFillColor(CGColor(gray: 0, alpha: 1))
        ctx.fill(CGRect(x: 900, y: 200, width: 12, height: 18))
        print("Kleiner Mauszeiger erkannt: \(!ExactSignature(base).matches(ExactSignature(ctx.makeImage()!)))")

        let gif = out.appendingPathComponent("video.gif")
        let size = try await VideoRedactor.exportGIF(asset: asset, state: state, range: range, fps: 10, width: 640, to: gif) { _ in }
        let frames = CGImageSourceGetCount(CGImageSourceCreateWithURL(gif as CFURL, nil)!)
        print("GIF: \(Int(size.width))×\(Int(size.height)), \(frames) Bilder")

        let found = try await VideoRedactor.detect(asset: asset, range: CMTimeRange(start: .zero, duration: try await asset.load(.duration)),
                                                   step: 0.5, style: .pixelate) { _ in }
        for r in found {
            print("Auto: \(Int(r.rect.minX)),\(Int(r.rect.minY)) \(Int(r.rect.width))×\(Int(r.rect.height)) von \(String(format: "%.1f", r.start)) bis \(String(format: "%.1f", r.end)) s")
        }
        guard !found.isEmpty else { throw CaptureError.noDisplay }

        // HEVC-Quelle bleibt beim Zensur-Export HEVC
        let hevcSource = out.appendingPathComponent("video-hevc.mp4")
        _ = try await makeSampleVideo(hevcSource, hevc: true)
        let hevcOut = out.appendingPathComponent("video-hevc-zensiert.mp4")
        try await VideoRedactor.exportMP4(asset: AVURLAsset(url: hevcSource), state: state, range: range, to: hevcOut) { _ in }
        func codec(_ url: URL) async -> String {
            guard let fd = try? await AVURLAsset(url: url).loadTracks(withMediaType: .video).first?.load(.formatDescriptions).first else { return "?" }
            let c = CMFormatDescriptionGetMediaSubType(fd)
            return String(bytes: [UInt8(c >> 24 & 255), UInt8(c >> 16 & 255), UInt8(c >> 8 & 255), UInt8(c & 255)], encoding: .ascii) ?? "?"
        }
        print("Codec: H.264-Export \(await codec(exported)) · HEVC-Export \(await codec(hevcOut))")
    }

    // MARK: Live-Fenster (nur eigene Fenster, abseits des sichtbaren Bereichs)

    /// ScreenCaptureKit nimmt nur Fenster, die einen Bildschirm berühren — 1 pt Überlappung
    /// in der äußersten Ecke reicht, der Rest liegt unsichtbar daneben.
    private static func placeOffscreen(_ window: NSWindow) {
        let size = window.frame.size
        let minX = NSScreen.screens.map(\.frame.minX).min() ?? 0
        let minY = NSScreen.screens.map(\.frame.minY).min() ?? 0
        let origin = NSPoint(x: minX - size.width + 1, y: minY - size.height + 1)
        window.setFrameOrigin(origin)
        window.orderFrontRegardless()
        window.setFrameOrigin(origin)
    }

    /// `settle`: Wartezeit nach dem Platzieren (Darstellung, Layout, Animationen).
    private static func windowShot(_ window: NSWindow, _ url: URL, settle: TimeInterval = 0.9) async throws {
        let size = window.frame.size
        placeOffscreen(window)
        if settle > 0 { try await Task.sleep(nanoseconds: UInt64(settle * 1_000_000_000)) }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
        guard let scw = content.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) }) else { throw CaptureError.windowGone }
        let config = SCStreamConfiguration()
        config.width = Int(size.width * 2)
        config.height = Int(size.height * 2)
        config.showsCursor = false
        let image = try await SCScreenshotManager.captureImage(contentFilter: SCContentFilter(desktopIndependentWindow: scw), configuration: config)
        try write(image, url)
        print("   Fensterposition: \(window.frame.origin)")
    }

    /// Was ScreenCaptureKit (wie eine fremde Aufnahme-App) von einem eigenen Fenster liefert: „fehlt“, „leer“ oder
    /// die mittlere Helligkeit. Nur zur Auskunft.
    private static func sharedImageInfo(_ window: NSWindow) async -> String {
        guard let content = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false),
              let scw = content.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) }) else { return "fehlt" }
        let config = SCStreamConfiguration()
        config.width = 64
        config.height = 64
        config.showsCursor = false
        guard let image = try? await SCScreenshotManager.captureImage(contentFilter: SCContentFilter(desktopIndependentWindow: scw), configuration: config),
              let ctx = CGContext(data: nil, width: 16, height: 16, bitsPerComponent: 8, bytesPerRow: 64, space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return "Fehler" }
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: 16, height: 16))
        guard let data = ctx.data else { return "Fehler" }
        let px = data.bindMemory(to: UInt8.self, capacity: 16 * 16 * 4)
        var sum = 0, alpha = 0
        for i in 0..<(16 * 16) {
            sum += Int(px[i * 4]) + Int(px[i * 4 + 1]) + Int(px[i * 4 + 2])
            alpha += Int(px[i * 4 + 3])
        }
        if alpha == 0 || sum == 0 { return "leer" }
        return "Helligkeit \(sum / (16 * 16 * 3))"
    }

    /// Hell und dunkel (Dateiname ohne bzw. mit „-dunkel“). `KNIPS_TEST_APPEARANCE=light|dark` beschränkt auf eine.
    static func testAppearances() -> [(suffix: String, appearance: NSAppearance)] {
        let only = ProcessInfo.processInfo.environment["KNIPS_TEST_APPEARANCE"]
        return [("light", "", NSAppearance.Name.aqua), ("dark", "-dunkel", .darkAqua)].compactMap { key, suffix, name in
            guard only == nil || only == key, let appearance = NSAppearance(named: name) else { return nil }
            return (suffix, appearance)
        }
    }

    /// Fenster in jeder Darstellung fotografieren: `<name>.png` (hell), `<name>-dunkel.png`.
    private static func windowShots(_ window: NSWindow, _ out: URL, _ name: String, settle: TimeInterval = 0.9) async throws {
        for (suffix, appearance) in testAppearances() {
            NSApp.appearance = appearance
            try await windowShot(window, out.appendingPathComponent("\(name)\(suffix).png"), settle: settle)
        }
        NSApp.appearance = testAppearances().first?.appearance
    }

    static func menu(_ out: URL) async throws {
        let store = CaptureStore.shared
        for (w, h) in [(1400, 880), (900, 1200), (1600, 700)] {
            let item = try store.addImage(sampleImage(width: w, height: h), scale: 2)
            await store.waitUntilWritten(item.id)
        }
        let model = MenuPanelModel()
        model.recent = Array(store.recent.prefix(4))
        let view = MenuHostingView(rootView: MenuPanelView(model: model, actions: MenuActions(
            capture: { _ in }, openImage: {}, openFolder: {}, openRecent: { _ in }, settings: {}, history: {}, quit: {})))
        view.model = model
        let size = view.fittingSize
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless, backing: .buffered, defer: false)
        window.isOpaque = false
        window.backgroundColor = .clear
        window.contentView = view
        try await windowShot(window, out.appendingPathComponent("menu.png"))
        model.hovered = "full"
        try await windowShot(window, out.appendingPathComponent("menu-hover.png"))
        print("   Panelgröße \(Int(size.width))×\(Int(size.height)), Hover-Flächen: \(model.frames.keys.sorted().joined(separator: ", "))")
        // Geladenes bzw. gefundenes Update: leiser Hinweis über dem Fuß (nur gezeigt — Sparkle läuft im Selbsttest nie).
        model.hovered = nil
        for (name, state) in [("menu-update", UpdateState.ready(version: "1.0.2")), ("menu-update-verfuegbar", .available(version: "1.0.2"))] {
            Updates.shared.simulate(state)
            view.layoutSubtreeIfNeeded()
            let grown = view.fittingSize
            window.setContentSize(grown)
            try await windowShot(window, out.appendingPathComponent("\(name).png"))
            print("   \(name): Panel \(Int(grown.width))×\(Int(grown.height)) (+\(Int(grown.height - size.height)) pt)")
            if grown.height <= size.height { throw CheckFailed(message: "Hinweis auf das Update fehlt im Menü") }
        }
        Updates.shared.simulate(.idle, active: false)
        window.orderOut(nil)
    }

    static func history(_ out: URL) async throws {
        let store = CaptureStore.shared
        NSApp.appearance = testAppearances().first?.appearance   // Einzelbilder unabhängig vom System-Modus
        let empty = HistoryWindowController().window!
        try await windowShots(empty, out, "verlauf-leer")
        empty.orderOut(nil)
        let clip = out.appendingPathComponent("verlauf-video.mp4")
        _ = try await makeSampleVideo(clip, seconds: 2)
        _ = try await store.addVideo(from: clip, scale: 2)
        for (w, h) in [(1400, 880), (900, 1200), (1600, 700), (1200, 800), (1000, 1000)] {
            let item = try store.addImage(sampleImage(width: w, height: h), scale: 2)
            await store.waitUntilWritten(item.id)
        }
        // Die neueste Karte mit Maus darüber: Königsblau-Linie und Knöpfe.
        let window = HistoryWindowController(hovered: store.items.first?.id).window!
        try await windowShots(window, out, "verlauf")
        window.orderOut(nil)
        let filtered = HistoryWindowController(filter: .gifs).window!
        try await windowShot(filtered, out.appendingPathComponent("verlauf-filter-leer.png"))
        filtered.orderOut(nil)
        print("   \(store.items.count) Einträge, davon \(store.items.filter { $0.kind == .video }.count) Video")
    }

    /// Klicks auf eine Karte: die Fläche öffnet, die Knöpfe lösen nur ihre eigene Aktion aus.
    /// Echte Mausereignisse an ein Fenster, das bis auf 1 pt neben dem Bildschirm liegt.
    static func cards(_ out: URL) async throws {
        let store = CaptureStore.shared
        let item = try store.addImage(sampleImage(), scale: 2)
        await store.waitUntilWritten(item.id)
        var calls: [String] = []
        var opened: UUID?
        let log: (String) -> (CaptureItem) -> Void = { name in { _ in calls.append(name) } }
        let open: (CaptureItem) -> Void = { calls.append("öffnen"); opened = $0.id }
        let actions = QuickAccessActions(copy: log("kopieren"), open: open, pin: log("anpinnen"), reveal: log("finder"),
                                         copyText: log("text"), delete: log("löschen"), close: log("schließen"),
                                         closeAll: { calls.append("alle") })
        let model = QuickAccessModel()
        model.cards = [item]
        model.hovered = item.id
        let size = QuickAccessController.panelSize(cards: 1)
        let panel = QuickAccessPanel(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless, .nonactivatingPanel],
                                     backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        let host = QuickAccessHostingView(rootView: QuickAccessRoot(model: model, actions: actions))
        host.model = model
        panel.contentView = host
        try await windowShot(panel, out.appendingPathComponent("karte-hover.png"))

        // Fensterkoordinaten, Ursprung unten links; die Karte beginnt bei `padding`.
        let pad = QuickAccessController.padding, card = QuickAccessController.cardSize
        let midX = pad + card.width / 2, midY = pad + card.height / 2, top = pad + card.height
        let cases: [(name: String, point: CGPoint, hovered: Bool, expected: String)] = [
            ("Fläche links", CGPoint(x: pad + 30, y: midY), true, "öffnen"),
            ("Fläche unten Mitte", CGPoint(x: midX, y: pad + 12), true, "öffnen"),
            ("Mitte ohne Hover", CGPoint(x: midX, y: midY), false, "öffnen"),
            ("Knopf Kopieren", CGPoint(x: midX, y: midY + 18.5), true, "kopieren"),
            ("Knopf Öffnen", CGPoint(x: midX, y: midY - 18.5), true, "öffnen"),
            ("Ecke Schließen", CGPoint(x: pad + 19, y: top - 19), true, "schließen"),
            ("Ecke Anpinnen", CGPoint(x: pad + card.width - 19, y: top - 19), true, "anpinnen"),
            ("Ecke Finder", CGPoint(x: pad + 19, y: pad + 19), true, "finder"),
            ("Ecke Löschen", CGPoint(x: pad + card.width - 19, y: pad + 19), true, "löschen"),
        ]
        var failed: [String] = []
        for c in cases {
            calls.removeAll()
            model.hovered = c.hovered ? item.id : nil
            pumpEvents(for: 0.25)
            try click(panel, at: c.point)
            let ok = calls == [c.expected]
            print("   \(ok ? "ok    " : "FALSCH") \(c.name): \(calls.isEmpty ? "nichts" : calls.joined(separator: ", "))")
            if !ok { failed.append(c.name) }
        }

        // Zwei Karten pro Spalte, fünf Karten: links [0, 1], Mitte [2, 3], rechts nur [4] — unten.
        var stack = [item]
        for _ in 0..<4 {
            let more = try store.addImage(sampleImage(), scale: 2)
            await store.waitUntilWritten(more.id)
            stack.append(more)
        }
        model.cards = stack
        model.rows = 2
        model.hovered = nil
        let gridSize = QuickAccessController.panelSize(cards: stack.count, rows: 2)
        let stride = CGSize(width: card.width + QuickAccessController.spacing, height: card.height + QuickAccessController.spacing)
        let expectedSize = CGSize(width: 3 * stride.width - QuickAccessController.spacing + 2 * pad,
                                  height: 2 * stride.height - QuickAccessController.spacing + QuickAccessController.headerHeight + 2 * pad)
        if gridSize != expectedSize { failed.append("Panelgröße \(gridSize) statt \(expectedSize)") }
        panel.setContentSize(gridSize)
        try await windowShot(panel, out.appendingPathComponent("karten-spalten.png"))
        let gridCases: [(name: String, point: CGPoint, expected: Int?)] = [
            ("links oben = älteste", CGPoint(x: pad + 30, y: pad + stride.height + 30), 0),
            ("links unten", CGPoint(x: pad + 30, y: pad + 30), 1),
            ("Mitte oben", CGPoint(x: pad + stride.width + 30, y: pad + stride.height + 30), 2),
            ("Mitte unten", CGPoint(x: pad + stride.width + 30, y: pad + 30), 3),
            ("rechts unten = neueste", CGPoint(x: pad + 2 * stride.width + 30, y: pad + 30), 4),
            ("rechts oben leer", CGPoint(x: pad + 2 * stride.width + 30, y: pad + stride.height + 30), nil),
            ("Spalt zwischen Spalten", CGPoint(x: pad + card.width + QuickAccessController.spacing / 2, y: pad + 30), nil),
        ]
        for c in gridCases {
            calls.removeAll()
            opened = nil
            let hit = QuickAccessController.cardIndex(at: c.point, of: stack.count, rows: 2)
            pumpEvents(for: 0.25)
            try click(panel, at: c.point)
            let clicked = opened.flatMap { id in stack.firstIndex { $0.id == id } }
            let ok = hit == c.expected && clicked == c.expected && calls == (c.expected == nil ? [] : ["öffnen"])
            print("   \(ok ? "ok    " : "FALSCH") \(c.name): Hover \(hit.map(String.init) ?? "–"), Klick \(clicked.map(String.init) ?? "–")")
            if !ok { failed.append(c.name) }
        }
        panel.orderOut(nil)
        if !failed.isEmpty { throw CheckFailed(message: "Karten-Klicks falsch: \(failed.joined(separator: ", "))") }
    }

    /// Klick als echte Ereignisse über die App-Warteschlange (wie von der Maus).
    private static func click(_ window: NSWindow, at point: CGPoint) throws {
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            guard let event = NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                                                 timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                                 context: nil, eventNumber: 0, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0)
            else { throw CheckFailed(message: "Mausereignis nicht erzeugt") }
            NSApp.postEvent(event, atStart: false)
            pumpEvents(for: 0.08)
        }
        pumpEvents(for: 0.4)
    }

    private static func pumpEvents(for seconds: TimeInterval) {
        let end = Date().addingTimeInterval(seconds)
        while Date() < end {
            if let event = NSApp.nextEvent(matching: .any, until: Date().addingTimeInterval(0.02), inMode: .default, dequeue: true) {
                NSApp.sendEvent(event)
            }
        }
    }

    /// Tippt in das (einzige) Zahlenfeld der Seite und bestätigt mit ⏎.
    private static func enter(_ text: String, in window: NSWindow) async throws -> Int {
        func field(in view: NSView) -> NSTextField? {
            if let f = view as? NSTextField, f.isEditable { return f }
            return view.subviews.lazy.compactMap(field).first
        }
        guard let target = field(in: window.contentView!) else { throw CheckFailed(message: "Zahlenfeld nicht gefunden") }
        window.makeFirstResponder(target)
        (window.firstResponder as? NSTextView)?.selectAll(nil)
        for (chars, keyCode) in text.map({ (String($0), UInt16(0)) }) + [("\r", 36)] {
            guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                                               timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                               context: nil, characters: chars, charactersIgnoringModifiers: chars,
                                               isARepeat: false, keyCode: keyCode)
            else { throw CheckFailed(message: "Tastenereignis nicht erzeugt") }
            window.sendEvent(event)
        }
        try await Task.sleep(nanoseconds: 300_000_000)
        return AppSettings.shared.quickAccessSeconds
    }

    struct CheckFailed: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    static func settings(_ out: URL, panes: [SettingsPane]) async throws {
        defer { NSApp.appearance = nil }
        var wrongChecks: [String] = []
        func check(_ name: String, _ ok: Bool) {
            print("   \(ok ? "ok    " : "FALSCH") \(name)")
            if !ok { wrongChecks.append(name) }
        }

        // Darstellung: wirkt sofort auf die ganze App (Sandbox-Domäne, die echte Einstellung bleibt unberührt).
        let settings = AppSettings.shared
        settings.appearance = .dark
        check("Darstellung Dunkel → NSApp.appearance darkAqua", NSApp.appearance?.name == .darkAqua)
        settings.appearance = .light
        check("Darstellung Hell → NSApp.appearance aqua", NSApp.appearance?.name == .aqua)
        settings.appearance = .system
        check("Darstellung System → NSApp.appearance nil (folgt macOS)", NSApp.appearance == nil
              && UserDefaults.knips.string(forKey: "appearance") == "system")

        // Bereit-Check: fehlende Schritte zählen, das Mikrofon nur, wenn „Mikrofon aufnehmen“ an ist.
        let missingState = Readiness.State(screen: false, microphone: .notDetermined, microphoneWanted: false,
                                           hotkeys: .system([KeyCombo(keyCode: 20, modifiers: 768), KeyCombo(keyCode: 21, modifiers: 768)], ids: [28, 30]),
                                           folderReachable: false)
        let readyState = Readiness.State(screen: true, microphone: .authorized, microphoneWanted: true,
                                         hotkeys: .ok(Array(AppSettings.defaultHotkeys.values)), folderReachable: true)
        var micWanted = readyState
        micWanted.microphone = .denied
        check("3 Schritte offen (Mikrofon freiwillig)", missingState.missing == 3)
        check("alles bereit", readyState.missing == 0)
        check("Mikrofon zählt, wenn „Mikrofon aufnehmen“ an ist", micWanted.missing == 1 && micWanted.microphoneTone == .missing)
        check("Ablageordner der Sandbox erreichbar", Readiness.folderReachable(settings.saveFolder))
        check("nicht anlegbarer Ordner unerreichbar", !Readiness.folderReachable(URL(fileURLWithPath: "/System/Knips-gibt-es-nicht")))

        // Updates wie in der weitergegebenen App (im Selbsttest läuft Sparkle nie, der Zustand ist nur gezeigt).
        let checkedAt = Calendar.current.date(bySettingHour: 9, minute: 12, second: 0, of: Date()) ?? Date()
        Updates.shared.simulate(.idle, note: .upToDate, lastCheck: checkedAt)
        defer { Updates.shared.simulate(.idle, active: false) }

        let controller = SettingsWindowController()
        let window = controller.window!
        // Für die Durchsicht ganzer Seiten: KNIPS_TEST_WINDOW_HEIGHT=1400.
        if let raw = ProcessInfo.processInfo.environment["KNIPS_TEST_WINDOW_HEIGHT"], let height = Double(raw) {
            window.setContentSize(NSSize(width: SettingsWindowController.size.width, height: height))
        }
        for pane in panes {
            SettingsNavigation.shared.pane = pane
            try await windowShots(window, out, "einstellungen-\(pane.rawValue)")
            if pane == .start {
                // Bereit-Check simuliert: drei offene Schritte bzw. alles bereit.
                Readiness.shared.simulated = missingState
                check("Seitenleiste: „3 Schritte offen“", Readiness.shared.summary == "3 Schritte offen")
                try await windowShots(window, out, "start-offen")
                Readiness.shared.simulated = readyState
                check("Seitenleiste: „Bereit“", Readiness.shared.summary == "Bereit")
                try await windowShots(window, out, "start-bereit")
                Readiness.shared.simulated = nil
            }
            if pane == .shortcuts {
                // Aufnahme mit Hinweis (nur gezeigt).
                let recorder = HotkeyRecorderState.shared
                recorder.recording = .captureArea
                try await windowShot(window, out.appendingPathComponent("einstellungen-shortcuts-eingabe.png"))
                recorder.recording = nil
                // Was beim Festlegen aus einem Tastendruck wird: jede Taste taugt, auch allein; Esc bricht ab, ⌫ entfernt.
                func key(_ code: Int, _ chars: String, _ flags: NSEvent.ModifierFlags) -> NSEvent? {
                    NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber,
                                     context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: UInt16(code))
                }
                let shift = UInt32(shiftKey), cmd = UInt32(cmdKey)
                let cases: [(String, NSEvent?, HotkeyRecorderState.Outcome)] = [
                    ("⇧A wird Kürzel", key(kVK_ANSI_A, "A", .shift), .combo(KeyCombo(keyCode: UInt32(kVK_ANSI_A), modifiers: shift))),
                    ("A allein wird Kürzel", key(kVK_ANSI_A, "a", []), .combo(KeyCombo(keyCode: UInt32(kVK_ANSI_A), modifiers: 0))),
                    ("Pos1 (kVK_Home) allein wird Kürzel", key(kVK_Home, "", []), .combo(KeyCombo(keyCode: UInt32(kVK_Home), modifiers: 0))),
                    ("F5 allein wird Kürzel", key(kVK_F5, "", []), .combo(KeyCombo(keyCode: UInt32(kVK_F5), modifiers: 0))),
                    ("⌦ allein wird Kürzel (entfernt nicht)", key(kVK_ForwardDelete, "", []), .combo(KeyCombo(keyCode: UInt32(kVK_ForwardDelete), modifiers: 0))),
                    ("⇧⌘A wird Kürzel", key(kVK_ANSI_A, "A", [.command, .shift]), .combo(KeyCombo(keyCode: UInt32(kVK_ANSI_A), modifiers: cmd | shift))),
                    ("⌘⌫ wird Kürzel", key(kVK_Delete, "", .command), .combo(KeyCombo(keyCode: UInt32(kVK_Delete), modifiers: cmd))),
                    ("Esc bricht ab", key(kVK_Escape, "\u{1b}", []), .cancel),
                    ("⇧Esc bricht ab", key(kVK_Escape, "\u{1b}", .shift), .cancel),
                    ("⌫ entfernt", key(kVK_Delete, "", []), .remove),
                    ("⇧⌫ entfernt", key(kVK_Delete, "", .shift), .remove),
                ]
                for (name, event, want) in cases {
                    guard let event else { check("\(name): Tastenereignis erzeugt", false); continue }
                    check(name, HotkeyRecorderState.outcome(of: event) == want)
                }
                // Hinweis nur bei Tasten zum Tippen und Navigieren, allein oder mit ⇧.
                let typing = [kVK_ANSI_A, kVK_ANSI_1, kVK_Space, kVK_Return, kVK_Tab, kVK_Home, kVK_End, kVK_PageUp, kVK_PageDown,
                              kVK_LeftArrow, kVK_UpArrow, kVK_ForwardDelete, kVK_ANSI_Keypad5, kVK_ANSI_KeypadEnter, kVK_ANSI_Comma]
                let other = [kVK_F5, kVK_F12, kVK_Help, kVK_Escape]
                check("Hinweis bei Tipptasten allein und mit ⇧",
                      typing.allSatisfy { KeyCombo(keyCode: UInt32($0), modifiers: 0).isTypingKey && KeyCombo(keyCode: UInt32($0), modifiers: shift).isTypingKey })
                check("kein Hinweis mit ⌘/⌥/⌃",
                      typing.allSatisfy { code in [cmdKey, optionKey, controlKey].allSatisfy { !KeyCombo(keyCode: UInt32(code), modifiers: UInt32($0)).isTypingKey } })
                check("kein Hinweis bei F-Tasten, Hilfe, Esc", other.allSatisfy { !KeyCombo(keyCode: UInt32($0), modifiers: 0).isTypingKey })

                // Echte Eingabe über den Tastatur-Monitor der Aufnahme. Ohne Kürzel in der Sandbox: Das Ende der Aufnahme
                // registriert die Kürzel neu, und ein globales ↖ oder ⇧⌘4 aus dem Test hätte auf dem Rechner nichts verloren.
                let saved = (settings.hotkeys, settings.disabledHotkeys)
                settings.hotkeys = [:]
                let typed: [(String, NSEvent?, KeyCombo?)] = [
                    ("↖", key(kVK_Home, "", []), KeyCombo(keyCode: UInt32(kVK_Home), modifiers: 0)),
                    ("⇧A", key(kVK_ANSI_A, "A", .shift), KeyCombo(keyCode: UInt32(kVK_ANSI_A), modifiers: shift)),
                    ("Esc", key(kVK_Escape, "\u{1b}", []), nil),
                ]
                for (name, event, want) in typed {
                    var result: KeyCombo?? = .none
                    recorder.start(.captureArea) { result = .some($0) }
                    if let event { NSApp.postEvent(event, atStart: false) }
                    pumpEvents(for: 0.3)
                    check("Aufnahme über den Monitor: \(name) → \(want?.display ?? "abgebrochen")", result == .some(want) && recorder.recording == nil)
                    recorder.cancel()
                }

                // Gespeichert: Hinweis unter ↖ und ⇧A, nicht unter ⇧⌘3 (Bild hell und dunkel).
                var keys = AppSettings.defaultHotkeys
                keys[.captureArea] = KeyCombo(keyCode: UInt32(kVK_Home), modifiers: 0)
                keys[.captureWindow] = KeyCombo(keyCode: UInt32(kVK_ANSI_A), modifiers: shift)
                settings.hotkeys = keys
                settings.disabledHotkeys = []
                try await windowShots(window, out, "einstellungen-shortcuts-einzeltaste")
                settings.hotkeys = saved.0
                settings.disabledHotkeys = saved.1
            }
            if pane == .general {
                // Anzeigedauer eingeschaltet (Sandbox-Domäne — die echten Einstellungen bleiben unberührt).
                let (hide, seconds) = (settings.quickAccessAutoHide, settings.quickAccessSeconds)
                settings.quickAccessAutoHide = true
                settings.quickAccessSeconds = 7
                try await windowShot(window, out.appendingPathComponent("einstellungen-general-ausblenden.png"))
                var wrong: [String] = []
                for (input, expected) in [("25", 25), ("0", 1), ("90000", 3600), ("x", 3600), ("4", 4)] {
                    let got = try await enter(input, in: window)
                    print("   \(got == expected ? "ok    " : "FALSCH") Anzeigedauer „\(input)“ → \(got) s")
                    if got != expected { wrong.append(input) }
                }
                settings.quickAccessAutoHide = hide
                settings.quickAccessSeconds = seconds
                if !wrong.isEmpty { throw CheckFailed(message: "Anzeigedauer falsch übernommen: \(wrong.joined(separator: ", "))") }
            }
            if pane == .about {
                // Zustände der Updates (Abschnitt unter der Versionskarte); höheres Fenster, damit er ganz zu sehen ist.
                let frame = window.frame
                window.setContentSize(NSSize(width: SettingsWindowController.size.width, height: 1060))
                let states: [(String, UpdateState, UpdateNote?)] = [
                    ("aktuell", .idle, .upToDate), ("laedt", .downloading(version: "1.0.2", progress: 0.37), nil),
                    ("bereit", .ready(version: "1.0.2"), nil), ("fehler", .idle, .failed(Updates.message(for: URLError(.notConnectedToInternet)))),
                ]
                for (name, state, note) in states {
                    Updates.shared.simulate(state, note: note, lastCheck: checkedAt)
                    try await windowShots(window, out, "einstellungen-about-update-\(name)")
                }
                Updates.shared.simulate(.idle, note: .upToDate, lastCheck: checkedAt)
                window.setFrame(frame, display: false)
            }
            if pane == .privacy {
                // Nutzungsstatistik an und aus — in der Sandbox-Domäne, die echte Zustimmung bleibt unberührt.
                let telemetry = Telemetry.shared
                guard telemetry.defaults != .standard else { throw CheckFailed(message: "Telemetrie nicht in der Sandbox-Domäne") }
                telemetry.setConsent(true)
                try await windowShot(window, out.appendingPathComponent("einstellungen-privacy-statistik-an.png"))
                telemetry.setConsent(false)

                // „In Bildschirmübertragungen verbergen“ (Sandbox-Domäne): alle Knips-Fenster `.none`, auch neue; aus → `.readOnly`.
                check("Bildschirm teilen: standardmäßig aus, andere Apps sehen Knips", !settings.hideFromScreenSharing && window.sharingType == .readOnly)
                let before = await sharedImageInfo(window)
                settings.hideFromScreenSharing = true
                let dialog = BrandDialogWindow.make(width: 320, title: "Test")
                check("an: alle Fenster für andere Apps verborgen (sharingType .none)", NSApp.windows.allSatisfy { $0.sharingType == .none })
                check("an: neues Fenster gleich verborgen", dialog.sharingType == .none)
                check("an: gespeichert (Sandbox-Domäne)", UserDefaults.knips.bool(forKey: "hideFromScreenSharing"))
                try await Task.sleep(nanoseconds: 300_000_000)
                // Was eine andere App über ScreenCaptureKit vom Fenster bekommt.
                let after = await sharedImageInfo(window)
                check("ScreenCaptureKit (wie andere Apps): aus \(before), an \(after)",
                      before.hasPrefix("Helligkeit") && (after == "leer" || after == "fehlt"))
                settings.hideFromScreenSharing = false
                check("aus: alle Fenster wieder sichtbar (sharingType .readOnly)", NSApp.windows.allSatisfy { $0.sharingType == .readOnly })
                check("aus: gespeichert", !UserDefaults.knips.bool(forKey: "hideFromScreenSharing"))
                dialog.orderOut(nil)
            }
        }
        window.orderOut(nil)

        // Frage beim ersten Start (eigenes Fenster, nicht über anderen Dialogen)
        let consent = ConsentWindowController(telemetry: Telemetry.shared)
        try await windowShots(consent.window!, out, "zustimmung")
        // ⏎ stimmt nicht zu: Das Fenster holt sich beim Start den Fokus, ein Tastendruck für eine andere App zählt nicht.
        let before = Telemetry.shared.consent
        guard let enter = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                           windowNumber: consent.window!.windowNumber, context: nil, characters: "\r",
                                           charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36)
        else { throw CheckFailed(message: "Tastenereignis nicht erzeugt") }
        _ = consent.window!.performKeyEquivalent(with: enter)
        pumpEvents(for: 0.2)
        guard Telemetry.shared.consent == before else { throw CheckFailed(message: "⏎ im Zustimmungsdialog hat entschieden") }
        print("   ok     ⏎ im Zustimmungsdialog entscheidet nichts")
        consent.window?.orderOut(nil)

        // Freigabe beim ersten Start und Frage „Kürzel für Knips übernehmen?“ (nur zeigen — nie übernehmen,
        // das würde die echten macOS-Kürzel umschreiben).
        let permission = PermissionWindowController()
        try await windowShots(permission.window!, out, "freigabe")
        permission.window?.orderOut(nil)
        let takeover = ShortcutTakeoverWindowController(conflicts: [
            (KeyCombo(keyCode: 20, modifiers: 768), "Bildschirm"), (KeyCombo(keyCode: 21, modifiers: 768), "Bereich"),
            (KeyCombo(keyCode: 23, modifiers: 768), "Video"),
        ])
        try await windowShots(takeover.window!, out, "kuerzel-uebernehmen")
        takeover.window?.orderOut(nil)
        if !wrongChecks.isEmpty { throw CheckFailed(message: "Einstellungen falsch: \(wrongChecks.joined(separator: ", "))") }
    }

    // MARK: knips://-Links

    /// Rückfrage vor sofort aufnehmenden knips://-Links (Vollbild, letzter Bereich, Videostart), Absender in der
    /// Rückfrage, Rückfrage vor dem Kopieren per Link erfassten Texts und Schutzzeit im per Link geöffneten Overlay.
    /// Aufnahmen sind durch eine Liste ersetzt: Es wird nie der Bildschirm aufgenommen und nie das Auswahl-Overlay
    /// gezeigt (es wird nur als Modell mit Ansicht geprüft). Die Rückfragen liegen neben dem sichtbaren Bildschirm.
    static func links(_ out: URL) async throws {
        let commands = LinkCommands.shared
        var calls: [HotkeyAction] = []
        var sources: [CaptureSource] = []
        var recording = false
        var placed = 0
        commands.perform = { calls.append($0); sources.append($1) }
        commands.recordingBusy = { recording }
        commands.place = { placed += 1; placeOffscreen($0) }
        let delegate = AppDelegate()
        NSApp.appearance = testAppearances().first?.appearance   // Einzelbilder unabhängig vom System-Modus
        defer { NSApp.appearance = nil }
        func link(_ command: String, sender: String? = nil) {
            if let sender {
                delegate.handle(URL(string: "knips://\(command)")!, fromLink: true, sender: sender)
            } else {
                delegate.application(NSApp, open: [URL(string: "knips://\(command)")!])
            }
            pumpEvents(for: 0.25)   // SwiftUI richtet die Tastenkürzel der Rückfrage erst beim ersten Durchlauf ein
        }
        var failed: [String] = []
        func check(_ name: String, _ ok: Bool) {
            print("   \(ok ? "ok    " : "FALSCH") \(name) → \(calls.isEmpty ? "nichts" : calls.map(\.rawValue).joined(separator: ", "))"
                  + (commands.confirmation.map { ", Rückfrage \($0.model.prompt.name) offen" } ?? ""))
            if !ok { failed.append(name) }
            calls.removeAll()
            sources.removeAll()
        }
        func dialog(_ name: String) throws -> LinkConfirmWindowController {
            guard let c = commands.confirmation, c.model.prompt.name == name else { throw CheckFailed(message: "keine Rückfrage „\(name)“") }
            return c
        }
        func press(_ window: NSWindow, _ chars: String, _ keyCode: UInt16) throws {
            guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                                               timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                                               context: nil, characters: chars, charactersIgnoringModifiers: chars,
                                               isARepeat: false, keyCode: keyCode)
            else { throw CheckFailed(message: "Tastenereignis nicht erzeugt") }
            _ = window.performKeyEquivalent(with: event)
            pumpEvents(for: 0.15)
        }
        let armed = UInt64((LinkConfirmWindowController.armDelay + 0.2) * 1_000_000_000)

        print("Rückfrage vor Aufnahmen:")
        // Wie ein fremdes Programm, das die frühere Einstellung „ohne Rückfrage“ in die Benutzereinstellungen schreibt.
        UserDefaults.knips.set(true, forKey: "linkCaptureWithoutConfirm")
        link("fullscreen")
        let full = try dialog("fullscreen")
        check("fullscreen fragt nach, nimmt nichts auf — auch mit linkCaptureWithoutConfirm in den Einstellungen", calls.isEmpty)
        link("last")
        check("weiterer Link bei offener Rückfrage verfällt, holt sie nicht erneut nach vorn",
              calls.isEmpty && commands.confirmation === full && placed == 1)
        try press(full.window!, "\u{1b}", 53)
        check("Esc = Abbrechen", calls.isEmpty && commands.confirmation == nil)

        link("last")
        let last = try dialog("last")
        try press(last.window!, "\r", 36)
        check("⏎ vor der Schutzzeit bestätigt nichts", calls.isEmpty && commands.confirmation === last)
        try await Task.sleep(nanoseconds: armed)
        last.present(commands.place)
        try press(last.window!, "\r", 36)
        check("erneut gezeigt: Schutzzeit beginnt neu", calls.isEmpty && commands.confirmation === last)
        try await Task.sleep(nanoseconds: armed)
        try press(last.window!, "\r", 36)
        check("⏎ = Aufnehmen → letzter Bereich, als Link-Aufnahme", calls == [.captureLastArea] && sources == [.link]
              && commands.confirmation == nil)

        link("record", sender: LinkSender.describe(path: URL(fileURLWithPath: "/System/Applications/Shortcuts.app")))
        let record = try dialog("record")
        print("     Text: \(record.model.prompt.message)")
        check("Absender steht in der Rückfrage", record.model.prompt.message.hasPrefix("„Kurzbefehle“ möchte")
              || record.model.prompt.message.hasPrefix("„Shortcuts“ möchte"))
        try await windowShots(record.window!, out, "link-rueckfrage-record")
        record.cancel()
        check("Abbrechen", calls.isEmpty && commands.confirmation == nil)

        link("fullscreen")
        // Schutzzeit sichtbar: kurz nach dem Zeigen ist „Aufnehmen“ noch blass, darunter läuft der Fortschritt.
        try await windowShot(try dialog("fullscreen").window!, out.appendingPathComponent("link-schutzzeit.png"), settle: 0.05)
        try await windowShots(try dialog("fullscreen").window!, out, "link-rueckfrage-fullscreen")
        try dialog("fullscreen").window!.close()
        check("Fenster schließen = Abbrechen", calls.isEmpty && commands.confirmation == nil)

        recording = true
        link("record")
        check("record stoppt laufende Aufnahme ohne Rückfrage", calls == [.toggleRecording] && commands.confirmation == nil)
        recording = false
        link("record")
        let late = try dialog("record")
        recording = true   // inzwischen per Kürzel gestartet
        try await Task.sleep(nanoseconds: armed)
        late.confirm()
        check("Bestätigen stoppt eine inzwischen gestartete Aufnahme nicht", calls.isEmpty && commands.confirmation == nil)
        recording = false

        for (command, action) in [("area", HotkeyAction.captureArea), ("window", .captureWindow), ("text", .captureText),
                                  ("scroll", .captureScrolling), ("pin", .pinClipboard)] {
            link(command)
            check("\(command) direkt (nur Oberfläche), als Link-Aufnahme", calls == [action] && sources == [.link] && commands.confirmation == nil)
        }
        delegate.handle(URL(string: "knips://fullscreen")!, fromLink: false)
        check("eigener Kanal (Test-Befehl) ohne Rückfrage", calls == [.captureFullscreen] && sources == [.user] && commands.confirmation == nil)

        print("Absender:")
        let chrome = LinkSender.describe(path: URL(fileURLWithPath: "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper"))
        check("äußerstes App-Bundle: \(chrome)", chrome == "„Google Chrome“")
        let tool = LinkSender.describe(path: URL(fileURLWithPath: "/usr/bin/open"))
        check("Programm ohne Bundle: \(tool)", tool == "Das Programm „open“")
        var token = audit_token_t()
        var count = mach_msg_type_number_t(MemoryLayout<audit_token_t>.size / MemoryLayout<integer_t>.size)
        let kr = withUnsafeMutablePointer(to: &token) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { task_info(mach_task_self_, task_flavor_t(TASK_AUDIT_TOKEN), $0, &count) }
        }
        let tokenData = withUnsafeBytes(of: &token) { Data($0) }
        let own = kr == KERN_SUCCESS ? LinkSender.describe(auditToken: tokenData) : nil
        check("eigener Prozess über das Audit-Token: \(own ?? "–")", own == "„Knips“")
        check("ohne Apple Event: unbekannt", LinkSender.describe(nil) == nil && LinkSender.describe(auditToken: Data(count: 32)) == nil)
        // Echtes Apple Event (GURL) an den eigenen Prozess — der Absender ist dann Knips selbst. Wie in der App landet es
        // in `application(_:open:)`; die Rückfrage muss den Absender nennen.
        let receiver = LinkEventReceiver(delegate: delegate)
        let events = NSAppleEventManager.shared()
        events.setEventHandler(receiver, andSelector: #selector(LinkEventReceiver.handle(_:reply:)),
                               forEventClass: AEEventClass(kInternetEventClass), andEventID: AEEventID(kAEGetURL))
        defer { events.removeEventHandler(forEventClass: AEEventClass(kInternetEventClass), andEventID: AEEventID(kAEGetURL)) }
        let gurl = NSAppleEventDescriptor(eventClass: AEEventClass(kInternetEventClass), eventID: AEEventID(kAEGetURL),
                                          targetDescriptor: NSAppleEventDescriptor(processIdentifier: getpid()),
                                          returnID: AEReturnID(kAutoGenerateReturnID), transactionID: AETransactionID(kAnyTransactionID))
        gurl.setParam(NSAppleEventDescriptor(string: "knips://fullscreen"), forKeyword: AEKeyword(keyDirectObject))
        _ = try? gurl.sendEvent(options: [.noReply], timeout: 2)
        for _ in 0..<20 where commands.confirmation == nil { pumpEvents(for: 0.1) }
        let viaEvent = commands.confirmation?.model.prompt.message ?? "–"
        print("     Text: \(viaEvent)")
        check("Apple Event: Absender aus keySenderAuditTokenAttr in der Rückfrage", receiver.received == 1 && viaEvent.hasPrefix("„Knips“ möchte"))
        commands.confirmation?.cancel()

        print("Text per Link:")
        var copied = 0
        let sample = "Kundendaten\nE-Mail: erika.mustermann@example.com\nTelefon: +49 170 1234567"
        commands.confirmTextCopy(sample) { copied += 1 }
        pumpEvents(for: 0.25)
        let text = try dialog("text")
        text.confirm()
        check("vor der Schutzzeit wird nichts kopiert", copied == 0 && commands.confirmation === text)
        try await windowShots(text.window!, out, "link-text-kopieren")
        try press(text.window!, "\r", 36)
        check("⏎ = Kopieren", copied == 1 && commands.confirmation == nil)
        commands.confirmTextCopy(sample) { copied += 1 }
        pumpEvents(for: 0.25)
        try press(try dialog("text").window!, "\u{1b}", 53)
        check("Esc = nichts kopiert", copied == 1 && commands.confirmation == nil)

        print("Auswahl-Overlay per Link (nur Modell und Ansicht, nie auf dem Bildschirm):")
        guard let screen = NSScreen.main else { throw CaptureError.noDisplay }
        let target = WindowInfo(windowID: 1, frame: CGRect(x: screen.frame.minX + 100, y: screen.frame.minY + 100, width: 400, height: 300),
                                owner: "Test", title: "Fenster")
        var results: [String] = []
        var overlays: [SelectionOverlay] = []   // die Ansicht hält ihr Overlay nur `unowned`
        func overlay(link: Bool, windowMode: Bool) -> (SelectionOverlay, SelectionView) {
            let o = SelectionOverlay(screens: [screen], windows: [target], purpose: .text, windowMode: windowMode,
                                     armDelay: link ? LinkConfirmWindowController.armDelay : 0) { result in
                switch result {
                case .area: results.append("Bereich")
                case .window: results.append("Fenster")
                case .fullScreen: results.append("Bildschirm")
                case .cancelled: results.append("abgebrochen")
                }
            }
            overlays.append(o)
            let v = SelectionView(screen: screen, overlay: o)
            v.frame = NSRect(origin: .zero, size: screen.frame.size)
            o.mouseMoved(to: CGPoint(x: target.frame.midX, y: target.frame.midY))
            return (o, v)
        }
        func click(_ view: SelectionView) {
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                guard let e = NSEvent.mouseEvent(with: type, location: CGPoint(x: 300, y: 250), modifierFlags: [], timestamp: 0,
                                                 windowNumber: 0, context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { continue }
                if type == .leftMouseDown { view.mouseDown(with: e) } else { view.mouseUp(with: e) }
            }
        }
        func overlayCheck(_ name: String, _ expected: [String]) {
            let ok = results == expected
            print("   \(ok ? "ok    " : "FALSCH") \(name) → \(results.isEmpty ? "nichts" : results.joined(separator: ", "))")
            if !ok { failed.append(name) }
            results.removeAll()
        }
        let (keyOverlay, _) = overlay(link: true, windowMode: false)
        _ = keyOverlay.debugKey(36)
        overlayCheck("⏎ vor der Schutzzeit nimmt nichts auf", [])
        let (_, clickView) = overlay(link: true, windowMode: true)
        click(clickView)
        overlayCheck("Klick im Fenstermodus vor der Schutzzeit nimmt nichts auf", [])
        try await Task.sleep(nanoseconds: armed)
        _ = keyOverlay.debugKey(36)
        overlayCheck("⏎ nach der Schutzzeit = ganzer Bildschirm", ["Bildschirm"])
        click(clickView)
        overlayCheck("Klick nach der Schutzzeit = Fenster", ["Fenster"])
        let (direct, directView) = overlay(link: false, windowMode: true)
        click(directView)
        overlayCheck("über Kürzel geöffnet: Klick sofort", ["Fenster"])
        _ = direct.debugKey(53)
        let (escape, _) = overlay(link: true, windowMode: false)
        _ = escape.debugKey(53)
        overlayCheck("Esc wirkt sofort", ["abgebrochen"])

        // Hinweis in Einstellungen → Datenschutz (Fenster etwas höher, damit die Karte ganz drauf ist)
        let controller = SettingsWindowController()
        SettingsNavigation.shared.pane = .privacy
        controller.window!.setContentSize(NSSize(width: SettingsWindowController.size.width, height: 1000))
        try await windowShot(controller.window!, out.appendingPathComponent("link-einstellungen-datenschutz.png"))
        controller.window!.orderOut(nil)
        overlays.removeAll()
        if !failed.isEmpty { throw CheckFailed(message: "Link-Rückfrage falsch: \(failed.joined(separator: ", "))") }
    }

    // MARK: Scroll-Screenshot

    /// Langes Testbild in überlappende „Bildschirm“-Ausschnitte zerlegen (unregelmäßige Scrollschritte,
    /// einige ohne Bewegung) und wieder zusammensetzen — muss exakt das Original ergeben.
    static func stitch(_ out: URL) throws {
        let w = 1200, h = 4200, view = 900
        let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)!
        ctx.translateBy(x: 0, y: CGFloat(h)); ctx.scaleBy(x: 1, y: -1)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)
        ctx.setFillColor(CGColor(gray: 0.97, alpha: 1)); ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
        for i in 0..<120 {
            let y = CGFloat(20 + i * 34)
            NSAttributedString(string: "Zeile \(i + 1) · Bestellung #\(48000 + i * 7) · Status: \(["offen", "versendet", "zugestellt"][i % 3])",
                               attributes: [.font: NSFont.systemFont(ofSize: 20)]).draw(at: CGPoint(x: 40 + CGFloat(i % 5) * 12, y: y))
            if i % 9 == 0 { ctx.setFillColor(NSColor.systemBlue.withAlphaComponent(0.25).cgColor); ctx.fill(CGRect(x: 700, y: y, width: 300, height: 26)) }
        }
        NSGraphicsContext.restoreGraphicsState()
        let tall = ctx.makeImage()!
        let offsets = [0, 0, 140, 140, 410, 760, 760, 1180, 1500, 1990, 2400, 2760, 3100, 3300]
        let frames = offsets.map { tall.cropping(to: CGRect(x: 0, y: $0, width: w, height: view))! }
        let stitcher = ScrollStitcher(first: frames[0])
        var added = 0
        for f in frames.dropFirst() where stitcher.add(f) { added += 1 }
        guard let result = stitcher.assemble() else { throw CaptureStore.StoreError.encode }
        let expected = offsets.last! + view
        // Pixelvergleich mit dem Original-Ausschnitt
        let reference = tall.cropping(to: CGRect(x: 0, y: 0, width: w, height: expected))!
        var diff = 0
        if result.height == expected {
            let a = RowProfile(result), b = RowProfile(reference)
            for i in a.values.indices where a.values[i] != b.values[i] { diff += 1 }
        }
        print("Scroll-Screenshot: \(added) Abschnitte angehängt, Höhe \(result.height) px (erwartet \(expected)), abweichende Stichproben: \(diff)")
        try write(ImageIOHelper.downscale(result, maxPixel: 1600), out.appendingPathComponent("scroll-zusammengesetzt.png"))
        guard result.height == expected, diff == 0 else { throw CaptureStore.StoreError.read }
        try stitchRobust(out)
    }

    // MARK: Mitlaufende Balken

    static func track(_ out: URL) async throws {
        let src = out.appendingPathComponent("scroll.mp4")
        let emailRect = try await makeSampleVideo(src, seconds: 3, scroll: 4)   // 4 px pro Bild nach oben
        let asset = AVURLAsset(url: src)
        let duration = try await asset.load(.duration).seconds
        let size = try await VideoInfo.pixelSize(of: asset)
        let range = CMTimeRange(start: .zero, duration: try await asset.load(.duration))
        func emailVisible(in url: URL, at t: Double) async throws -> Bool {
            let gen = AVAssetImageGenerator(asset: AVURLAsset(url: url))
            gen.requestedTimeToleranceBefore = .zero
            gen.requestedTimeToleranceAfter = .zero
            let frame = try await gen.image(at: CMTime(seconds: t, preferredTimescale: 600)).image
            return TextLayout.lines(in: frame).contains { $0.text.contains("@") }
        }
        // 1) Fester Balken: E-Mail rutscht heraus
        var bar = VideoRedaction(rect: emailRect.insetBy(dx: -6, dy: -6), start: 0, end: duration, style: .solid)
        let fixed = RedactionState(scale: 1)
        fixed.set([bar])
        let fixedOut = out.appendingPathComponent("scroll-fest.mp4")
        try await VideoRedactor.exportMP4(asset: asset, state: fixed, range: range, to: fixedOut) { _ in }
        print("Fester Balken – E-Mail sichtbar bei 2,0 s: \(try await emailVisible(in: fixedOut, at: 2.0))")
        // 2) Mitlaufender Balken
        let t = CFAbsoluteTimeGetCurrent()
        bar.track = try await VideoRedactor.track(asset: asset, rect: bar.rect, at: 0, start: 0, end: duration, videoSize: size) { _ in }
        print("Verfolgung: \(bar.track?.count ?? 0) Positionen in \(String(format: "%.1f", CFAbsoluteTimeGetCurrent() - t)) s")
        let expected = bar.rect.offsetBy(dx: 0, dy: -4 * 60)
        let got = bar.rect(at: 2.0)
        print("Position bei 2,0 s: y \(Int(got.minY)) (erwartet ≈ \(Int(expected.minY)))")
        let moving = RedactionState(scale: 1)
        moving.set([bar])
        let movingOut = out.appendingPathComponent("scroll-folgt.mp4")
        try await VideoRedactor.exportMP4(asset: asset, state: moving, range: range, to: movingOut) { _ in }
        var leaks: [Double] = []
        for time in [0.5, 1.0, 1.5, 2.0, 2.5, 2.9] where try await emailVisible(in: movingOut, at: time) { leaks.append(time) }
        print(leaks.isEmpty ? "   ✓ Mitlaufender Balken: E-Mail zu keinem Zeitpunkt lesbar" : "FEHLER: E-Mail lesbar bei \(leaks) s")
        let gen = AVAssetImageGenerator(asset: AVURLAsset(url: movingOut))
        gen.requestedTimeToleranceBefore = .zero
        gen.requestedTimeToleranceAfter = .zero
        try write(try await gen.image(at: CMTime(seconds: 2.0, preferredTimescale: 600)).image, out.appendingPathComponent("scroll-folgt-2s.png"))
    }

    // MARK: Zeitmessung (echtes Bildschirmfoto nur im Speicher, Ausgabe nur Zeiten)

    private static func ms(_ start: CFAbsoluteTime) -> String { String(format: "%6.0f ms", (CFAbsoluteTimeGetCurrent() - start) * 1000) }

    static func perf(_ out: URL) async throws {
        var t = CFAbsoluteTimeGetCurrent()
        let content = try await ScreenCapture.content()
        print("SCShareableContent           \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        let frozen = try await ScreenCapture.freeze(NSScreen.screens, content: content)
        print("Einfrieren (\(frozen.count) Bildschirme)   \(ms(t))")
        if #available(macOS 15.2, *) {
            t = CFAbsoluteTimeGetCurrent()
            _ = try await SCScreenshotManager.captureImage(in: NSScreen.screens[0].frame.cocoaToQuartz)
            print("captureImage(in:) 1 Bildschirm \(ms(t))")
        }
        guard let image = frozen.first?.image else { return }
        t = CFAbsoluteTimeGetCurrent()
        let crop = ScreenCapture.crop(frozen[0], localRect: CGRect(x: 200, y: 200, width: 1200, height: 700))!
        print("Zuschneiden                  \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        let png = image.pngData()!
        print("PNG 4K kodieren              \(ms(t))  (\(png.count / 1024) KB)")
        t = CFAbsoluteTimeGetCurrent()
        _ = crop.pngData()
        print("PNG Ausschnitt 2400×1400     \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        _ = ImageIOHelper.downscale(image, maxPixel: 640)
        print("Vorschaubild 640             \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        _ = NSBitmapImageRep(cgImage: image).tiffRepresentation
        print("TIFF 4K                      \(ms(t))")

        var doc = ImageDocument()
        var a = Annotation(kind: .redact, start: CGPoint(x: 100, y: 100), end: CGPoint(x: 900, y: 300))
        a.redactStyle = .pixelate
        doc.annotations = [a]
        t = CFAbsoluteTimeGetCurrent()
        let effects = EffectsCache(base: image, scale: 2)
        _ = Renderer.render(base: image, document: doc, scale: 2, effects: effects)
        print("Rendern 4K mit Verpixeln     \(ms(t))")
        a.redactStyle = .solid
        doc.annotations = [a]
        t = CFAbsoluteTimeGetCurrent()
        _ = Renderer.render(base: image, document: doc, scale: 2, effects: EffectsCache(base: image, scale: 2))
        print("Rendern 4K mit Balken        \(ms(t))")

        for run in ["kalt", "warm"] {
            t = CFAbsoluteTimeGetCurrent()
            let found = try SensitiveDetector.detectSync(in: image)
            print("Auto-Zensur 4K (\(run))        \(ms(t))  (\(found.count) Funde)")
        }
        t = CFAbsoluteTimeGetCurrent()
        NSApp.setActivationPolicy(.regular)
        print("Aktivierung → regular        \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        NSApp.setActivationPolicy(.accessory)
        print("Aktivierung → accessory      \(ms(t))")

        let item = try CaptureStore.shared.addImage(crop, scale: 2)
        t = CFAbsoluteTimeGetCurrent()
        let editor = EditorWindowController(item: item, base: crop, document: ImageDocument(), tool: .redact)
        editor.window?.contentView?.layoutSubtreeIfNeeded()
        print("Editor-Fenster 1. Mal        \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        let editor2 = EditorWindowController(item: item, base: crop, document: ImageDocument(), tool: .redact)
        editor2.window?.contentView?.layoutSubtreeIfNeeded()
        print("Editor-Fenster 2. Mal        \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        let promise = AppSettings.shared.outputPromise(sourceScale: 2) { image }
        let item2 = try CaptureStore.shared.addImage(image, scale: 2, output: promise)
        print("Aufnahme anlegen             \(ms(t))  (Hauptthread, 4K)")
        t = CFAbsoluteTimeGetCurrent()
        await CaptureStore.shared.waitUntilWritten(item2.id)
        print("  … Hintergrund fertig nach  \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        let settings = SettingsWindowController()
        settings.window?.contentView?.layoutSubtreeIfNeeded()
        print("Einstellungen erzeugen       \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        _ = SystemShortcuts.conflict(for: KeyCombo(keyCode: 21, modifiers: 768))
        print("Konfliktprüfung 1 Kürzel     \(ms(t))")
        t = CFAbsoluteTimeGetCurrent()
        for style in RedactStyle.allCases { _ = RedactPreview.image(for: style) }
        print("Zensur-Vorschaubilder        \(ms(t))")
    }

    // MARK: Ausgabegröße

    @MainActor static func output(_ out: URL) async throws {
        let store = CaptureStore.shared
        let image = sampleImage(width: 2800, height: 1760, scale: 4)   // „Retina“-Screenshot, 2 px pro Punkt
        func describe(_ url: URL) -> String {
            let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
            let dims = ImageIOHelper.load(url).map { "\($0.width)×\($0.height)" } ?? "?"
            return "\(url.pathExtension.uppercased()) \(dims), \(size / 1024) KB"
        }
        for format in ImageFormat.allCases {
            let promise = AppSettings.shared.outputPromise(sourceScale: 2, format: format) { image }
            let item = try store.addImage(image, scale: 2, output: promise)
            await store.waitUntilWritten(item.id)
            print("\(format.rawValue): Ablage \(describe(item.fileURL)) · Original \(describe(store.originalURL(for: item))) · Anzeige-Faktor \(item.displayScale)")
        }
        // Editor: Zensur + Speichern über den normalen Weg
        let item = try store.addImage(image, scale: 2)
        await store.waitUntilWritten(item.id)
        let editor = EditorWindowController(item: item, base: image, document: ImageDocument(), tool: .redact)
        var bar = Annotation(kind: .redact, start: CGPoint(x: 900, y: 480), end: CGPoint(x: 1800, y: 560))
        bar.redactStyle = .solid
        editor.model.checkpoint()
        editor.model.annotations = [bar]
        editor.perform(.save)
        await store.waitUntilWritten(item.id)
        let saved = store.item(with: item.id)!
        // Rahmen: 48 pt Abstand → in voller Auflösung (Ausgabe „Automatisch“) 2800+192 × 1760+192
        editor.model.setFrame(FrameStyle(gradient: 0, padding: 48, cornerRadius: 12, shadow: true))
        editor.perform(.save)
        await store.waitUntilWritten(item.id)
        if let framed = ImageIOHelper.load(store.item(with: item.id)!.fileURL) {
            print("Mit Rahmen: \(framed.width)×\(framed.height) (erwartet 2992×1952)")
            try write(framed, out.appendingPathComponent("ausgabe-rahmen.png"))
        }
        editor.window?.setContentSize(NSSize(width: 1180, height: 700))
        try await windowShot(editor.window!, out.appendingPathComponent("ausgabe-rahmen-editor.png"))
        editor.model.setFrame(nil)
        editor.perform(.save)
        await store.waitUntilWritten(item.id)
        print("Editor gespeichert: \(describe(saved.fileURL)) · Original \(describe(store.originalURL(for: saved))) · Dokument \(store.loadImageDocument(for: saved).annotations.count) Balken")
        if let img = ImageIOHelper.load(saved.fileURL) {
            try write(img, out.appendingPathComponent("ausgabe-editor.png"))
            // Gleicher Weg wie „Text kopieren“ auf der Karte: Erkennung auf der zensierten Datei.
            let text = TextLayout.plainText(TextLayout.lines(in: img))
            print("Text kopieren (Karte):\n" + text.split(separator: "\n").map { "     | " + $0 }.joined(separator: "\n"))
            print(text.contains("@") ? "FEHLER: E-Mail trotz Balken im Text" : "   ✓ keine E-Mail im kopierten Text")
        }
        editor.window?.orderOut(nil)

        var failed: [String] = []
        func check(_ ok: Bool, _ name: String) {
            print("   \(ok ? "ok    " : "FALSCH") \(name)")
            if !ok { failed.append(name) }
        }

        // „Text kopieren“ im Editor: Texterkennung auf dem fertigen Bild. Früher kamen Weggeschnittenes und ein Wort,
        // das ein Balken zu weniger als 15 % verdeckt, vollständig mit.
        print("Text kopieren (Editor) mit Zuschnitt und angeschnittenem Schlüssel:")
        let textItem = try store.addImage(image, scale: 2)
        await store.waitUntilWritten(textItem.id)
        let textEditor = EditorWindowController(item: textItem, base: image, document: ImageDocument(), tool: .redact)
        await textEditor.model.waitForText()
        guard let key = textEditor.model.textLines.flatMap(\.words).first(where: { $0.text.contains("live_") })?.rect else {
            throw CheckFailed(message: "Schlüssel im Testbild nicht erkannt")
        }
        var keyBar = Annotation(kind: .redact, start: CGPoint(x: key.minX - 4, y: key.minY - 6),
                                end: CGPoint(x: key.minX + key.width * 0.12, y: key.maxY + 6))
        keyBar.redactStyle = .solid
        textEditor.model.annotations = [keyBar]
        textEditor.model.crop = CGRect(x: 700, y: 0, width: 2100, height: key.maxY + 60)   // ohne Seitenleiste und Bestellzeilen
        let before = TextLayout.plainText(textEditor.model.textLines, excluding: [keyBar.rect])
        let copied = try await textEditor.model.renderedText()
        print(copied.split(separator: "\n").map { "     | " + $0 }.joined(separator: "\n"))
        print("   bisher (Erkennung auf dem Original): Schlüssel \(before.contains(sampleStripeKey) ? "vollständig" : "nicht") im Text, "
              + "Weggeschnittenes \(before.contains("Bestellung") ? "dabei" : "nicht dabei")")
        check(copied.contains("Mustermann"), "sichtbarer Text kommt mit")
        check(!copied.contains(sampleStripeKey) && !copied.contains("sk_live"), "angeschnittener Schlüssel kommt nicht vollständig mit")
        check(!copied.contains("Bestellung") && !copied.contains("Hinweis") && !copied.contains("Übersicht"), "Weggeschnittenes fehlt")
        textEditor.window?.orderOut(nil)

        // Zwischenablage nach dem Zensieren — eine private Zwischenablage statt der echten.
        print("Zwischenablage:")
        let board = NSPasteboard(name: NSPasteboard.Name("de.birkgroup.knips.selbsttest.\(UUID().uuidString)"))
        Clipboard.testPasteboard = board
        defer {
            Clipboard.testPasteboard = nil
            board.releaseGlobally()
        }
        let settings = AppSettings.shared   // Sandbox-Domäne
        settings.copyToClipboard = true
        settings.showQuickAccess = false
        settings.openEditorAfterCapture = false
        func pasted() -> CGImage? {
            board.data(forType: .png).flatMap { CGImageSourceCreateWithData($0 as CFData, nil) }.flatMap { CGImageSourceCreateImageAtIndex($0, 0, nil) }
        }
        guard let screen = NSScreen.main, let shot = CaptureCoordinator.shared.finish(image: image, scale: 2, screen: screen, source: .user) else {
            throw CheckFailed(message: "Aufnahme nicht angelegt")
        }
        await store.waitUntilWritten(shot.id)
        // Balken über der E-Mail-Zeile. Die Zwischenablage hat die Größe der Ausgabe (volle Auflösung bei
        // „Automatisch“, halbe bei Bildschirmgröße) — die Stelle entsprechend umrechnen.
        let emailBar = CGRect(x: 760, y: 470, width: 1300, height: 100)
        func inPaste(_ pasted: CGImage) -> CGRect {
            let f = CGFloat(pasted.width) / CGFloat(image.width)
            return CGRect(x: (emailBar.minX + 20) * f, y: (emailBar.minY + 20) * f, width: (emailBar.width - 40) * f, height: (emailBar.height - 40) * f)
        }
        let light = pasted().map { brightness($0, inPaste($0)) } ?? -1
        check(light > 0.5, "Aufnahme liegt in der Zwischenablage (Helligkeit E-Mail-Zeile \(String(format: "%.2f", light)))")
        let shotEditor = EditorWindowController(item: shot, base: image, document: ImageDocument(), tool: .redact)
        var emailRedaction = Annotation(kind: .redact, start: emailBar.origin, end: CGPoint(x: emailBar.maxX, y: emailBar.maxY))
        emailRedaction.redactStyle = .solid
        shotEditor.model.checkpoint()
        shotEditor.model.annotations = [emailRedaction]
        shotEditor.perform(.done)
        let dark = pasted().map { brightness($0, inPaste($0)) } ?? -1
        check(dark >= 0 && dark < 0.1, "nach Zensieren + „Fertig“: zensierte Fassung in der Zwischenablage (\(String(format: "%.2f", dark)))")
        board.clearContents()
        board.setString("fremd", forType: .string)
        let again = EditorWindowController(item: store.item(with: shot.id)!, base: image, document: store.loadImageDocument(for: shot), tool: .redact)
        again.model.checkpoint()
        again.model.annotations = []
        again.perform(.done)
        check(board.string(forType: .string) == "fremd" && pasted() == nil, "inzwischen etwas anderes kopiert: bleibt unberührt")
        let changes = board.changeCount
        let linked = CaptureCoordinator.shared.finish(image: image, scale: 2, screen: screen, source: .link)
        check(linked != nil && board.changeCount == changes, "Aufnahme per Link: nicht in die Zwischenablage")

        // knips://pin: nur Bilddaten und Bilddateien, nie eine Adresse aus dem Netz.
        print("Anpinnen aus der Zwischenablage:")
        board.clearContents()
        board.writeObjects([URL(string: "http://10.255.255.1/bild.png")! as NSURL])
        let started = Date()
        let remote = Clipboard.image()
        check(remote == nil && Date().timeIntervalSince(started) < 1,
              "http-Adresse wird nicht geladen (\(Int(Date().timeIntervalSince(started) * 1000)) ms)")
        let file = out.appendingPathComponent("anpinnen.png")
        try write(image, file)
        board.clearContents()
        board.writeObjects([file as NSURL])
        check(Clipboard.image()?.image.width == image.width, "Bilddatei wird geladen")

        try outputPixels(image, board: board, check: check)
        try await outputAutomatic(image, check: check)
        try editorSteps(image, check: check)
        if !failed.isEmpty { throw CheckFailed(message: "Ausgabe falsch: \(failed.joined(separator: "; "))") }
    }

    /// Ausgabe „Automatisch“: Retina-Bilder in voller Auflösung mit Farbtabelle (höchstens 256 Farben), wenn man keinen
    /// Unterschied sieht — sonst Bildschirmgröße in allen Farben. Das Original bleibt immer verlustfrei.
    @MainActor private static func outputAutomatic(_ image: CGImage, check: (Bool, String) -> Void) async throws {
        print("Ausgabe „Automatisch“:")
        let settings = AppSettings.shared, store = CaptureStore.shared
        let wasSize = settings.exportSize, wasFormat = settings.imageFormat
        defer { settings.exportSize = wasSize; settings.imageFormat = wasFormat }
        settings.exportSize = .auto
        settings.imageFormat = .png

        /// RGBA-Bytes (vormultipliziert) in sRGB.
        func bytes(_ image: CGImage) -> [UInt8] {
            var buffer = [UInt8](repeating: 0, count: image.width * image.height * 4)
            buffer.withUnsafeMutableBytes { raw in
                let ctx = CGContext(data: raw.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                                    space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
                ctx?.setBlendMode(.copy)
                ctx?.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            }
            return buffer
        }
        /// Abstand zweier gleich großer Bilder in dB (höher = ähnlicher).
        func psnr(_ a: CGImage, _ b: CGImage) -> Double {
            let x = bytes(a), y = bytes(b)
            guard x.count == y.count, !x.isEmpty else { return 0 }
            var sum = 0.0
            for i in 0..<x.count where i % 4 != 3 { let d = Double(Int(x[i]) - Int(y[i])); sum += d * d }
            let mse = sum / Double(x.count / 4 * 3)
            return mse == 0 ? 99 : 10 * log10(255 * 255 / mse)
        }
        /// Kopf einer PNG-Datei: Farbtyp (2 = RGB, 3 = Farbtabelle, 6 = RGBA) und Auflösung in dpi.
        func describe(_ data: Data?) -> (image: CGImage, colorType: Int, dpi: Double)? {
            guard let data, data.count > 26, let src = CGImageSourceCreateWithData(data as CFData, nil),
                  let image = CGImageSourceCreateImageAtIndex(src, 0, nil) else { return nil }
            let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any]
            return (image, Int(data[25]), (props?[kCGImagePropertyDPIWidth] as? NSNumber)?.doubleValue ?? 72)
        }
        /// Wie ein Foto: weiche Verläufe in allen Farben mit Rauschen — mit 256 Farben nicht darstellbar.
        func photo(_ w: Int, _ h: Int) -> CGImage {
            var px = [UInt8](repeating: 255, count: w * h * 4)
            var seed: UInt32 = 12345
            for y in 0..<h {
                for x in 0..<w {
                    seed = seed &* 1_664_525 &+ 1_013_904_223
                    let noise = Int(seed >> 24) % 40
                    let i = (y * w + x) * 4
                    px[i] = UInt8(min(255, x * 255 / w + noise / 2))
                    px[i + 1] = UInt8(min(255, y * 255 / h + noise / 3))
                    px[i + 2] = UInt8(min(255, ((x + y) * 255 / (w + h)) ^ (noise * 3)))
                }
            }
            let data = Data(px)
            return CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                           bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue), provider: CGDataProvider(data: data as CFData)!,
                           decode: nil, shouldInterpolate: false, intent: .defaultIntent)!
        }

        // Oberfläche mit Schrift: volle Auflösung, Farbtabelle, 144 dpi, praktisch gleich dem Original.
        let started = Date()
        let ui = settings.outputPromise(sourceScale: 2) { image }
        let uiFile = describe(ui.data)
        let seconds = Date().timeIntervalSince(started)
        check(ui.adaptive && uiFile?.colorType == 3 && uiFile?.image.width == image.width && uiFile?.image.height == image.height,
              "Schrift und Flächen: volle Auflösung \(uiFile.map { "\($0.image.width)×\($0.image.height)" } ?? "?") mit Farbtabelle (Farbtyp \(uiFile?.colorType ?? -1))")
        check(uiFile?.dpi == 144 && ui.pointScale == 2, "Farbtabellen-PNG trägt 144 dpi")
        let closeness = uiFile.map { psnr($0.image, image) } ?? 0
        check(closeness >= 40, "Abstand zum Original \(String(format: "%.1f", closeness)) dB (mindestens 40)")
        settings.exportSize = .screen
        let classic = settings.outputPromise(sourceScale: 2) { image }
        settings.exportSize = .full
        let lossless = settings.outputPromise(sourceScale: 2) { image }
        settings.exportSize = .auto
        let kb = { (p: ImagePromise) in (p.data?.count ?? 0) / 1024 }
        print("  Größen: Automatisch \(kb(ui)) KB (\(Int(seconds * 1000)) ms) · Bildschirmgröße \(kb(classic)) KB · Retina verlustfrei \(kb(lossless)) KB")
        check(kb(ui) * 2 < kb(lossless), "Automatisch ist weniger als halb so groß wie Retina verlustfrei")

        // Foto: 256 Farben reichen nicht → Bildschirmgröße in allen Farben, ohne Auflösungsangabe.
        let picture = photo(1200, 800)
        let fallback = settings.outputPromise(sourceScale: 2) { picture }
        let fallbackFile = describe(fallback.data)
        check(fallbackFile?.colorType == 2 && fallbackFile?.image.width == 600 && fallbackFile?.dpi == 72 && fallback.pointScale == 1,
              "Foto: Rückfall auf Bildschirmgröße in allen Farben (\(fallbackFile.map { "\($0.image.width)×\($0.image.height), Farbtyp \($0.colorType)" } ?? "?"))")
        check(PalettePNG.quantize(picture) == nil && PalettePNG.quantize(picture, minQuality: 0) != nil, "Foto scheitert an der Mindestgüte, nicht an einem Fehler")

        // Durchsicht (runde Fensterecken) bleibt in der Farbtabelle erhalten.
        let cw = 400, ch = 240
        if let ctx = CGContext(data: nil, width: cw, height: ch, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                               bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue) {
            ctx.addPath(CGPath(roundedRect: CGRect(x: 0, y: 0, width: cw, height: ch), cornerWidth: 40, cornerHeight: 40, transform: nil))
            ctx.setFillColor(CGColor(srgbRed: 0.1, green: 0.3, blue: 0.8, alpha: 1))
            ctx.fillPath()
            if let rounded = ctx.makeImage() {
                let file = describe(settings.outputPromise(sourceScale: 2) { rounded }.data)
                let px = file.map { bytes($0.image) } ?? []
                let corner = px.isEmpty ? -1 : Int(px[3]), middle = px.isEmpty ? -1 : Int(px[(ch / 2 * cw + cw / 2) * 4 + 3])
                check(file?.colorType == 3 && corner == 0 && middle == 255, "durchsichtige Ecken bleiben durchsichtig (Deckkraft Ecke \(corner), Mitte \(middle))")
            }
        }

        // Wo nichts zu gewinnen ist, bleibt alles beim Alten: 1×-Bildschirm verlustfrei, JPEG in Bildschirmgröße.
        let plain = settings.outputPromise(sourceScale: 1) { image }
        check(!plain.adaptive && describe(plain.data)?.colorType == 2 && plain.image?.width == image.width, "1×-Bildschirm: verlustfrei, unverändert groß")
        let jpeg = settings.outputPromise(sourceScale: 2, format: .jpeg) { image }
        check(!jpeg.adaptive && jpeg.image?.width == image.width / 2, "JPEG: Bildschirmgröße")

        // Ablage: Das Original bleibt verlustfrei; die Maße des Eintrags stimmen mit der Datei überein — auch nach dem Rückfall.
        let item = try store.addImage(image, scale: 2)
        await store.waitUntilWritten(item.id)
        let saved = store.item(with: item.id)
        let originalData = try? Data(contentsOf: store.originalURL(for: item))
        let original = describe(originalData)
        check(original?.colorType == 2 && original.map { bytes($0.image) == bytes(image) } == true, "Original bleibt verlustfrei und unverändert")
        let file = describe(try? Data(contentsOf: item.fileURL))
        check(file?.colorType == 3 && saved?.pixelWidth == image.width && saved?.outputScale == 2 && saved?.displayScale == 2,
              "Ablage: Datei mit Farbtabelle, Eintrag \(saved?.pixelWidth ?? 0)×\(saved?.pixelHeight ?? 0), Faktor \(saved?.outputScale ?? 0)")
        let photoItem = try store.addImage(picture, scale: 2)
        await store.waitUntilWritten(photoItem.id)
        _ = await until(2) { store.item(with: photoItem.id)?.pixelWidth == 600 }
        let settled = store.item(with: photoItem.id)
        check(settled?.pixelWidth == 600 && settled?.pixelHeight == 400 && settled?.outputScale == 1,
              "Ablage nach Rückfall: Eintrag nachgezogen auf \(settled?.pixelWidth ?? 0)×\(settled?.pixelHeight ?? 0), Faktor \(settled?.outputScale ?? 0)")

        // Editor: Zensur + Speichern bleibt bei voller Auflösung, der Balken ist in der Datei.
        let editor = EditorWindowController(item: item, base: image, document: ImageDocument(), tool: .redact)
        defer { editor.window?.orderOut(nil) }
        var bar = Annotation(kind: .redact, start: CGPoint(x: 760, y: 470), end: CGPoint(x: 2060, y: 570))
        bar.redactStyle = .solid
        editor.model.checkpoint()
        editor.model.annotations = [bar]
        editor.perform(.save)
        await store.waitUntilWritten(item.id)
        if let edited = describe(try? Data(contentsOf: item.fileURL)) {
            let dark = brightness(edited.image, CGRect(x: 780, y: 490, width: 1260, height: 60))
            check(edited.colorType == 3 && edited.image.width == image.width && dark < 0.1,
                  "Editor: gespeichert in voller Auflösung mit Farbtabelle, Balken deckt (Helligkeit \(String(format: "%.2f", dark)))")
        } else {
            check(false, "Editor: gespeicherte Datei lesbar")
        }
    }

    /// „Widerrufen“ ohne leere Schritte und gehaltene Tasten im Bild-Editor (nur Modell und Ansicht, kein Fenster auf
    /// dem Bildschirm).
    @MainActor private static func editorSteps(_ image: CGImage, check: (Bool, String) -> Void) throws {
        print("Bild-Editor: Widerrufen und gehaltene Tasten:")
        let item = try CaptureStore.shared.addImage(image, scale: 2)
        let editor = EditorWindowController(item: item, base: image, document: ImageDocument(), tool: .redact)
        defer { editor.window?.orderOut(nil) }
        let model = editor.model
        func bar(_ x: CGFloat) -> Annotation { Annotation(kind: .rectangle, start: CGPoint(x: x, y: 100), end: CGPoint(x: x + 200, y: 180)) }

        // Klick auf einen Griff ohne Ziehen: Checkpoint, aber keine Änderung → kein Schritt.
        model.checkpoint()
        model.settleCheckpoint()
        check(!model.canUndo && !model.dirty, "Geste ohne Änderung hinterlässt keinen Schritt und nichts Ungespeichertes")

        // Echte Änderung, dann zwei Aktionen ohne Wirkung: ein ⌘Z nimmt die echte Änderung zurück.
        model.checkpoint()
        model.annotations.append(bar(100))
        model.selectedID = model.annotations[0].id
        model.settleCheckpoint()
        model.setColor(model.annotations[0].color)          // dieselbe Farbe noch einmal
        model.setSize(model.annotations[0].size)            // dieselbe Stärke
        model.setFilled(model.annotations[0].filled)
        model.checkpoint()                                  // z. B. Pfeiltaste ohne Wirkung
        model.undo()
        check(model.annotations.isEmpty && !model.canUndo, "ein ⌘Z nimmt die letzte echte Änderung zurück (leere Schritte übersprungen)")
        check(model.canRedo, "Wiederholen steht danach bereit")

        // Verirrter Klick (Checkpoint, dann verworfen): „Wiederholen“ bleibt.
        model.checkpoint()
        model.annotations.append(bar(400))
        model.remove(model.annotations[0].id)
        model.dropCheckpoint()
        check(model.canRedo && !model.canUndo, "verirrter Klick löscht „Wiederholen“ nicht")
        model.redo()
        check(model.annotations.count == 1, "Wiederholen bringt die Form zurück")

        // Gehaltenes Esc: Die Wiederholungen heben weder die Auswahl auf noch schließen sie das Fenster.
        func key(_ code: UInt16, _ chars: String, repeating: Bool) throws {
            guard let event = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                               windowNumber: editor.window?.windowNumber ?? 0, context: nil, characters: chars,
                                               charactersIgnoringModifiers: chars, isARepeat: repeating, keyCode: code)
            else { throw CheckFailed(message: "Tastenereignis nicht erzeugt") }
            editor.canvas.keyDown(with: event)
        }
        model.tool = .select
        model.selectedID = model.annotations[0].id
        for _ in 0..<4 { try key(53, "\u{1b}", repeating: true) }
        check(model.selectedID != nil, "Wiederholung von Esc lässt die Auswahl stehen")
        try key(53, "\u{1b}", repeating: false)
        check(model.selectedID == nil, "frisches Esc hebt die Auswahl auf")
    }

    /// Pixel der Ausgabe: Retina → 1× als genaues Mittel aus 2×2, deckende Bilder ohne Alphakanal, Auflösung in der
    /// Datei bei Retina-Ausgabe, JPEG mit weißen statt schwarzen Ecken, Anpinnen in der gemeinten Größe.
    @MainActor private static func outputPixels(_ image: CGImage, board: NSPasteboard, check: (Bool, String) -> Void) throws {
        print("Pixel der Ausgabe:")
        /// BGRA-Bytes eines Bildes (vormultipliziert).
        func bytes(_ image: CGImage) -> [UInt8] {
            var buffer = [UInt8](repeating: 0, count: image.width * image.height * 4)
            buffer.withUnsafeMutableBytes { raw in
                let ctx = CGContext(data: raw.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                                    space: Renderer.rgbSpace(image.colorSpace),
                                    bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
                ctx?.setBlendMode(.copy)
                ctx?.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            }
            return buffer
        }
        func hasAlpha(_ data: Data?) -> Bool? {
            guard let data, let src = CGImageSourceCreateWithData(data as CFData, nil),
                  let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any] else { return nil }
            return props[kCGImagePropertyHasAlpha] as? Bool ?? false
        }
        func dpi(_ data: Data?) -> Double? {
            guard let data, let src = CGImageSourceCreateWithData(data as CFData, nil),
                  let props = CGImageSourceCopyPropertiesAtIndex(src, 0, nil) as? [CFString: Any] else { return nil }
            return (props[kCGImagePropertyDPIWidth] as? NSNumber)?.doubleValue ?? 72
        }
        // Genaues Mittel: jedes Pixel der halben Fassung gegen die vier Pixel des Originals (höher als ein Streifen).
        let tall = sampleImage(width: 600, height: 1300, scale: 2)
        for (name, source) in [("Testbild 2800×1760", image), ("hohes Bild 600×1300", tall)] {
            let half = ImageIOHelper.scaled(source, by: 0.5)
            let a = bytes(source), b = bytes(half)
            var wrong = 0
            let w = source.width, ow = half.width
            for y in 0..<half.height {
                for x in 0..<ow {
                    for c in 0..<3 {
                        let i = (2 * y * w + 2 * x) * 4 + c
                        let mean = (Int(a[i]) + Int(a[i + 4]) + Int(a[i + w * 4]) + Int(a[i + w * 4 + 4]) + 2) >> 2
                        if Int(b[(y * ow + x) * 4 + c]) != mean { wrong += 1 }
                    }
                }
            }
            check(half.width * 2 == source.width && half.height * 2 == source.height && wrong == 0,
                  "\(name) → 1× ist das Mittel aus 2×2 Pixeln (\(wrong) Abweichungen)")
            check(half.alphaInfo == .noneSkipFirst, "\(name) → 1× ohne Alphakanal")
        }
        // Ungerade Maße: nicht halbierbar, allgemeiner Weg mit gerundeter Größe.
        if let odd = image.cropping(to: CGRect(x: 0, y: 0, width: 1401, height: 881)) {
            let small = ImageIOHelper.scaled(odd, by: 0.5)
            check(small.width == 701 && small.height == 441, "ungerade Maße 1401×881 → \(small.width)×\(small.height)")
        }
        // Deckend → PNG ohne Alphakanal, gleiche Pixel; mit durchsichtigen Ecken bleibt er.
        let plain = image.pngData()
        check(hasAlpha(plain) == false, "PNG eines deckenden Bildes hat keinen Alphakanal")
        if let plain, let src = CGImageSourceCreateWithData(plain as CFData, nil), let back = CGImageSourceCreateImageAtIndex(src, 0, nil) {
            check(bytes(back) == bytes(image), "PNG ohne Alphakanal: Pixel unverändert")
        } else {
            check(false, "PNG ohne Alphakanal lesbar")
        }
        let cw = 400, ch = 240
        guard let ctx = CGContext(data: nil, width: cw, height: ch, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue) else { return }
        ctx.addPath(CGPath(roundedRect: CGRect(x: 0, y: 0, width: cw, height: ch), cornerWidth: 40, cornerHeight: 40, transform: nil))
        ctx.setFillColor(CGColor(srgbRed: 0.1, green: 0.3, blue: 0.8, alpha: 1))
        ctx.fillPath()
        guard let rounded = ctx.makeImage() else { return }
        check(hasAlpha(rounded.pngData()) == true, "PNG mit durchsichtigen Ecken behält den Alphakanal")
        check(ImageIOHelper.scaled(rounded, by: 0.5).alphaInfo == .premultipliedFirst, "1× mit durchsichtigen Ecken behält den Alphakanal")
        if let jpeg = rounded.encoded(as: .jpeg), let src = CGImageSourceCreateWithData(jpeg as CFData, nil),
           let back = CGImageSourceCreateImageAtIndex(src, 0, nil) {
            let corner = brightness(back, CGRect(x: 0, y: 0, width: 6, height: 6)), middle = brightness(back, CGRect(x: 190, y: 110, width: 20, height: 20))
            check(corner > 0.97 && middle < 0.6, "JPEG: durchsichtige Ecken weiß (Helligkeit \(String(format: "%.2f", corner))), Fläche unverändert")
        } else {
            check(false, "JPEG mit durchsichtigen Ecken lesbar")
        }
        // Auflösung: Retina-Ausgabe trägt 144 dpi, 1× keine Angabe.
        let settings = AppSettings.shared
        let wasSize = settings.exportSize
        defer { settings.exportSize = wasSize }
        settings.exportSize = .screen
        let one = settings.outputPromise(sourceScale: 2, format: .png) { image }
        settings.exportSize = .full
        let retina = settings.outputPromise(sourceScale: 2, format: .png) { image }, retinaJPEG = settings.outputPromise(sourceScale: 2, format: .jpeg) { image }
        check(dpi(one.data) == 72 && one.image?.width == image.width / 2, "1×-Ausgabe: halbe Größe, keine Auflösung in der Datei")
        check(dpi(retina.data) == 144 && retina.image?.width == image.width, "Retina-Ausgabe PNG: volle Größe, 144 dpi")
        check(dpi(retinaJPEG.data) == 144, "Retina-Ausgabe JPEG: 144 dpi")
        // Anpinnen aus der Zwischenablage: so groß wie gemeint (1× → 1 Pixel je Punkt, Retina → 2).
        Clipboard.copy(one, fileURL: nil)
        let pinnedOne = Clipboard.image()
        check(pinnedOne?.scale == 1 && pinnedOne?.image.width == image.width / 2, "Anpinnen einer 1×-Aufnahme: Faktor 1 (so groß wie der Bereich)")
        Clipboard.copy(retina, fileURL: nil)
        let pinnedRetina = Clipboard.image()
        check(pinnedRetina?.scale == 2 && pinnedRetina?.image.width == image.width, "Anpinnen einer Retina-Aufnahme: Faktor 2")
        board.clearContents()
        let size = { (p: ImagePromise) in p.data?.count ?? 0 }
        print("  Größen: 1× PNG \(size(one) / 1024) KB · Retina PNG \(size(retina) / 1024) KB · Retina JPEG \(size(retinaJPEG) / 1024) KB")
    }

    /// Mittlere Helligkeit (0…1) eines Ausschnitts (Pixel, Ursprung oben links).
    static func brightness(_ image: CGImage, _ rect: CGRect) -> CGFloat {
        let w = Int(rect.width), h = Int(rect.height)
        guard let crop = image.cropping(to: rect),
              let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return -1 }
        ctx.draw(crop, in: CGRect(x: 0, y: 0, width: w, height: h))
        guard let data = ctx.data else { return -1 }
        let p = data.bindMemory(to: UInt8.self, capacity: w * h * 4)
        var sum = 0
        for i in 0..<(w * h) { sum += Int(p[i * 4]) + Int(p[i * 4 + 1]) + Int(p[i * 4 + 2]) }
        return CGFloat(sum) / CGFloat(w * h * 3 * 255)
    }

    // MARK: Echte Aufnahme (nur Metadaten, keine Bildinhalte)

    static func capture() async throws {
        let content = try await ScreenCapture.content()
        let frozen = try await ScreenCapture.freeze(NSScreen.screens, content: content)
        for f in frozen { print("Bildschirm \(f.screen.localizedName): \(f.image.width)×\(f.image.height) px, Faktor \(f.scale)") }
        print("Fenster erkannt: \(ScreenCapture.windows().count)")
        try await ownWindowsNeverInStill()
    }

    /// Eigene Fenster gehören nie ins Standbild — auch wenn SCShareableContent Knips noch nicht führt, weil sein Fenster
    /// gerade erst erscheint. So läuft es beim Auswahl-Overlay: Die Fenster sind angelegt und nach vorn geholt, bevor das
    /// Standbild die Liste abfragt, sind dort aber manchmal noch nicht angekommen. Dann landete das Overlay im Bild
    /// (Fadenkreuz doppelt, Aufnahme abgedunkelt). Probe: 6 pt Magenta unten links, angelegt vor der Abfrage, gezeigt
    /// erst danach. Gegenprobe ohne Ausschluss: Dort muss die Probe zu sehen sein.
    static func ownWindowsNeverInStill() async throws {
        guard let screen = NSScreen.main else { throw CaptureError.noDisplay }
        let probe = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        ScreenSharing.apply(to: probe)
        probe.setFrame(CGRect(x: screen.frame.minX, y: screen.frame.minY, width: 6, height: 6), display: false)
        probe.level = .screenSaver
        probe.backgroundColor = NSColor(srgbRed: 1, green: 0, blue: 1, alpha: 1)
        probe.isOpaque = true
        probe.hasShadow = false
        probe.isReleasedWhenClosed = false
        probe.animationBehavior = .none
        probe.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        defer { probe.orderOut(nil) }

        let pid = ProcessInfo.processInfo.processIdentifier
        let content = try await ScreenCapture.content()
        let listed = content.applications.contains { $0.processID == pid }
        guard let display = content.displays.first(where: { $0.displayID == screen.displayID }) else { throw CaptureError.noDisplay }
        probe.orderFrontRegardless()
        try await Task.sleep(nanoseconds: 250_000_000)

        /// Magenta in der Ecke unten links (10 × 10 px)?
        func probeVisible(_ image: CGImage) -> Bool {
            let w = image.width, h = image.height
            guard let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
            guard let data = ctx.data else { return false }
            let p = data.bindMemory(to: UInt8.self, capacity: ctx.bytesPerRow * h)
            for y in max(0, h - 10)..<h {
                for x in 0..<min(10, w) {
                    let o = y * ctx.bytesPerRow + x * 4
                    if p[o] > 220 && p[o + 1] < 40 && p[o + 2] > 220 { return true }
                }
            }
            return false
        }
        guard let still = try await ScreenCapture.freeze([screen], content: content).first else { throw CaptureError.noDisplay }
        let config = SCStreamConfiguration()
        config.sourceRect = CGRect(x: 0, y: CGFloat(display.height) - 20, width: 20, height: 20)
        config.width = 40
        config.height = 40
        config.showsCursor = false
        let open = try await SCScreenshotManager.captureImage(contentFilter: SCContentFilter(display: display, excludingWindows: []),
                                                              configuration: config)
        let inStill = probeVisible(still.image), inOpen = probeVisible(open)
        print("Eigenes Fenster im Standbild: \(inStill ? "ja" : "nein") · Knips in der Liste: \(listed ? "ja" : "nein (Lücke nachgestellt)")"
              + " · Gegenprobe ohne Ausschluss: \(inOpen ? "sichtbar" : "nicht sichtbar")")
        if !inOpen { throw CheckFailed(message: "Gegenprobe: Probe ohne Ausschluss nicht im Bild — Prüfung ohne Aussage") }
        if inStill { throw CheckFailed(message: "eigenes Fenster im Standbild") }
    }

    /// Vollbild-Aufnahmen in vier Varianten: nur Größe, Dauer und Rechenzeit, Dateien werden gelöscht.
    static func recordBench(_ out: URL) async throws {
        let content = try await ScreenCapture.content()
        guard let screen = NSScreen.main, let display = content.displays.first(where: { $0.displayID == screen.displayID }) else { throw CaptureError.noDisplay }
        func cpu() -> Double {
            var u = rusage(); getrusage(RUSAGE_SELF, &u)
            return Double(u.ru_utime.tv_sec + u.ru_stime.tv_sec) + Double(u.ru_utime.tv_usec + u.ru_stime.tv_usec) / 1e6
        }
        let rect = CGRect(origin: .zero, size: screen.frame.size)
        for (name, factor, hevc) in [("Retina 2×, H.264", 2.0, false), ("Bildschirm 1×, H.264", 1.0, false),
                                     ("Bildschirm 1×, HEVC", 1.0, true), ("Retina 2×, HEVC", 2.0, true)] {
            let url = out.appendingPathComponent("bench.mp4")
            let recorder = ScreenRecorder(url: url)
            let size = CGSize(width: (rect.width * factor / 2).rounded(.down) * 2, height: (rect.height * factor / 2).rounded(.down) * 2)
            let c0 = cpu()
            try await recorder.start(.init(display: display, sourceRect: rect, pixelSize: size, excludedApps: [], fps: 30,
                                           showsCursor: true, microphone: false, hevc: hevc))
            try await Task.sleep(nanoseconds: 4_000_000_000)
            _ = try await recorder.stop()
            let used = cpu() - c0
            let bytes = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
            print("\(name.padding(toLength: 22, withPad: " ", startingAt: 0)) \(Int(size.width))×\(Int(size.height))  \(bytes / 1024) KB / 4 s  · CPU \(String(format: "%.2f", used)) s")
            try? FileManager.default.removeItem(at: url)
        }
    }

    /// Echte Aufnahme 320 × 200 pt. `flags`: `ton` (Computerton), `mikro` (Mikrofon — nur wenn schon freigegeben,
    /// fragt nie nach), `behalten` (Datei bleibt als `aufnahme-test.mp4`, mit beiden Tonspuren daneben als
    /// `aufnahme-test.spuren.mp4`). Ohne `behalten` wird nichts gespeichert, nur Maße, Dauer und Pegel ausgegeben.
    static func record(_ out: URL, seconds: Double, flags: Set<String> = []) async throws {
        let content = try await ScreenCapture.content()
        guard let screen = NSScreen.main, let display = content.displays.first(where: { $0.displayID == screen.displayID }) else { throw CaptureError.noDisplay }
        let url = out.appendingPathComponent("aufnahme-test.mp4")
        let recorder = ScreenRecorder(url: url)
        let keep = flags.contains("behalten")
        recorder.keepsTracks = keep
        let systemAudio = flags.contains("ton")
        var microphone = flags.contains("mikro")
        if microphone, AVCaptureDevice.authorizationStatus(for: .audio) != .authorized {
            print("Mikrofon nicht freigegeben — Aufnahme ohne Mikrofon (keine Abfrage)")
            microphone = false
        }
        let sources = ScreenRecorder.audioSources(microphone: microphone, systemAudio: systemAudio)
        print("Ton: Computerton \(sources.system ? "an" : "aus"), Mikrofon \(sources.microphone ? "an" : "aus")")
        let rect = CGRect(x: 100, y: 100, width: 320, height: 200)
        try await recorder.start(.init(display: display, sourceRect: rect, pixelSize: CGSize(width: 640, height: 400),
                                       excludedApps: [], fps: 30, showsCursor: true, microphone: microphone,
                                       systemAudio: systemAudio))
        try await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
        let t0 = Date()
        let duration = try await recorder.stop()
        let stopTime = Date().timeIntervalSince(t0)
        let asset = AVURLAsset(url: url)
        let size = try await VideoInfo.pixelSize(of: asset)
        let fileDuration = try await asset.load(.duration).seconds
        print("Aufnahme: \(Int(size.width))×\(Int(size.height)), \(String(format: "%.2f", fileDuration)) s (Recorder: \(String(format: "%.2f", duration)) s), Stopp inkl. Mischen \(String(format: "%.2f", stopTime)) s")
        if sources.system || sources.microphone {
            let info = try await MediaInfo.read(url)
            print("Tonspuren: \(info.audioTracks), Kanäle: \(info.channels)")
            if info.audioTracks != 1 { throw CheckFailed(message: "\(info.audioTracks) Tonspuren statt 1") }
            let pcm = try await PCM.read(url)
            var line: [String] = []
            var t = 0.0
            while t < fileDuration - 0.01 {
                line.append(String(format: "%.0f", pcm.rmsDB(from: t, to: min(fileDuration, t + 0.5))))
                t += 0.5
            }
            print("Pegel je 0,5 s (dBFS): \(line.joined(separator: " "))")
            print(String(format: "Spitze: %.3f", pcm.peak(from: 0, to: fileDuration)))
        }
        if !keep { try? FileManager.default.removeItem(at: url) }
    }
}

/// Nimmt im Selbsttest `links` ein GURL-Apple-Event entgegen und reicht es wie NSApplication an `application(_:open:)`.
private final class LinkEventReceiver: NSObject {
    let delegate: AppDelegate
    private(set) var received = 0
    init(delegate: AppDelegate) { self.delegate = delegate }

    @objc func handle(_ event: NSAppleEventDescriptor, reply: NSAppleEventDescriptor) {
        guard let raw = event.paramDescriptor(forKeyword: AEKeyword(keyDirectObject))?.stringValue, let url = URL(string: raw) else { return }
        received += 1
        onMainActor { delegate.application(NSApp, open: [url]) }
    }
}
#endif
