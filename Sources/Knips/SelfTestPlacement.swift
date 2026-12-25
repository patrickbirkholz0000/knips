#if KNIPS_DEV
import AppKit
import SwiftUI

/// `--selftest placement`: Jedes Fenster passt auf den kleinsten Bildschirm, den ein Mac einstellen kann (MacBook mit „Größerer
/// Text“, 1024 × 640 Punkte), und erscheint dort, wo die Maus ist. Der Bildschirm ist simuliert, kein Fenster wird gezeigt.
extension SelfTest {
    static func placement(_ out: URL) async throws {
        var failed: [String] = []
        func check(_ name: String, _ ok: Bool, _ detail: String = "") {
            print("   \(ok ? "ok    " : "FALSCH") \(name)\(detail.isEmpty ? "" : " (\(detail))")")
            if !ok { failed.append(name) }
        }
        func text(_ r: NSRect) -> String { "\(Int(r.minX)),\(Int(r.minY)) \(Int(r.width))×\(Int(r.height))" }

        print("Regeln:")
        let desk = NSRect(x: 0, y: 98, width: 2048, height: 1024)
        for size in [NSSize(width: 600, height: 400), NSSize(width: 920, height: 700), NSSize(width: 980, height: 1000)] {
            let want = NSRect(x: 1024 - size.width / 2, y: 98 + (1024 - size.height) * 0.75, width: size.width, height: size.height)
            let got = WindowPlacement.centered(size, in: desk)
            check("mittig wie bei macOS", got == want, text(got))
        }
        let second = NSRect(x: -2048, y: 100, width: 2048, height: 1152)
        check("auf dem Bildschirm mit der Maus", second.contains(WindowPlacement.centered(NSSize(width: 920, height: 700), in: second)))
        let remembered = NSRect(x: 1500, y: 40, width: 700, height: 500)
        check("gemerkte Lage bleibt, auch halb hinter dem Rand", WindowPlacement.fitted(remembered, in: desk) == remembered)

        // Menüleiste und Dock nehmen 95 Punkte.
        let small = NSRect(x: 0, y: 70, width: 1024, height: 545)
        let shrunk = WindowPlacement.fitted(NSRect(x: 60, y: -100, width: 920, height: 700), in: small)
        check("zu hoch für den Bildschirm: kleiner und hineingerückt", small.contains(shrunk) && shrunk.width == 920, text(shrunk))

        defer { WindowPlacement.debugRoom = nil }
        WindowPlacement.debugRoom = second
        SettingsNavigation.shared.pane = .start
        let normal = SettingsWindowController().window!
        check("genug Platz: volle Größe, dort wo die Maus ist", second.contains(normal.frame) && normal.frame.size == SettingsWindowController.size, text(normal.frame))
        try await Task.sleep(nanoseconds: 200_000_000)
        try snapshot(normal.contentView!, out.appendingPathComponent("normal-einstellungen.png"))

        print("Fenster auf 1024 × 640 Punkten:")
        WindowPlacement.debugRoom = small
        func fits(_ name: String, _ window: NSWindow?) throws -> NSWindow {
            guard let window else { throw CheckFailed(message: "\(name): kein Fenster") }
            window.contentView?.layoutSubtreeIfNeeded()
            let least = window.contentMinSize
            check("\(name) passt", small.contains(window.frame) && small.width >= least.width && small.height >= least.height
                  && window.frame.width >= least.width && window.frame.height >= least.height,
                  "\(text(window.frame)), mindestens \(Int(least.width))×\(Int(least.height))")
            return window
        }

        let settings = SettingsWindowController()
        for pane in [SettingsPane.start, .shortcuts, .about] {
            SettingsNavigation.shared.pane = pane
            let window = try fits("Einstellungen, \(pane.title)", settings.window)
            try await Task.sleep(nanoseconds: 200_000_000)
            check("Mindestgröße bleibt beim Wechsel der Seite", window.contentMinSize == NSSize(width: 920, height: 545))
            try snapshot(window.contentView!, out.appendingPathComponent("klein-einstellungen-\(pane.rawValue).png"))
        }
        SettingsNavigation.shared.pane = .start

        let store = CaptureStore.shared
        let image = sampleImage(width: 2800, height: 1760, scale: 2)
        let item = try store.addImage(image, scale: 2)
        await store.waitUntilWritten(item.id)
        let history = try fits("Verlauf", HistoryWindowController().window)
        try await Task.sleep(nanoseconds: 300_000_000)
        try snapshot(history.contentView!, out.appendingPathComponent("klein-verlauf.png"))
        let editor = EditorWindowController(item: item, base: image, document: ImageDocument(), tool: .redact)
        try snapshot(try fits("Bild-Editor", editor.window).contentView!, out.appendingPathComponent("klein-editor.png"))

        let movie = out.appendingPathComponent("klein.mp4")
        _ = try await makeSampleVideo(movie, seconds: 1)
        let video = VideoEditorWindowController(model: try await VideoEditorModel.load(try await store.addVideo(from: movie, scale: 1)))
        try snapshot(try fits("Video-Editor", video.window).contentView!, out.appendingPathComponent("klein-video-editor.png"))

        _ = try fits("Zustimmung", ConsentWindowController(telemetry: Telemetry.shared).window)
        _ = try fits("Freigabe", PermissionWindowController().window)
        _ = try fits("Kürzel übernehmen", ShortcutTakeoverWindowController(conflicts: [
            (KeyCombo(keyCode: 20, modifiers: 768), "Bildschirm"), (KeyCombo(keyCode: 21, modifiers: 768), "Bereich"),
            (KeyCombo(keyCode: 23, modifiers: 768), "Video"),
        ]).window)
        let prompt = LinkPrompt(name: "text", title: "Text kopieren?", message: "Eine andere App oder Webseite hat Knips geöffnet und möchte den Text in die Zwischenablage legen.",
                                hint: "Kopiere nur, was du selbst angestoßen hast.", preview: Array(repeating: "Zeile", count: 30).joined(separator: "\n"), confirm: "Kopieren")
        _ = try fits("Rückfrage per Link", LinkConfirmWindowController(prompt: prompt) { _ in }.window)

        // Wird die Leiste eng, fallen Beschriftungen weg. Gestauchte Knöpfe ließen den Text herausragen.
        func rigid<V: View>(_ name: String, _ view: V) {
            let host = NSHostingController(rootView: view)
            let widths = [500, 40].map { host.sizeThatFits(in: NSSize(width: $0, height: 40)).width }
            check("\(name) lässt sich nicht stauchen", widths[0] == widths[1] && widths[0] > 60, "\(widths)")
        }
        rigid("Werkzeug", ChromeToolButton(symbol: "eye.slash", title: "Zensieren", help: "") {})
        rigid("Knopf", Button { } label: { Label("Text kopieren", systemImage: "text.viewfinder") }.buttonStyle(ChromeButtonStyle(kind: .secondary)))
        rigid("Segment", BrandSegment(items: [.init(value: 1, title: "Verpixeln", symbol: "square.grid.3x3.fill")], selection: 1) { _ in })

        // Das Menü hängt unter der Menüleiste und darf das Dock überdecken; es muss nur auf den Bildschirm passen.
        let menu = MenuPanelModel()
        menu.recent = Array(repeating: item, count: 4)
        Updates.shared.simulate(.ready(version: "1.0.2"))
        defer { Updates.shared.simulate(.idle, active: false) }
        let panel = MenuHostingView(rootView: MenuPanelView(model: menu, actions: MenuActions(
            capture: { _ in }, openImage: {}, openFolder: {}, openRecent: { _ in }, settings: {}, history: {}, quit: {}))).fittingSize
        check("Menü passt, auch mit Hinweis auf ein Update", panel.height <= 640 - 25 - 6, "\(Int(panel.width))×\(Int(panel.height))")
        if !failed.isEmpty { throw CheckFailed(message: "Fenster passen nicht: \(failed.joined(separator: "; "))") }
    }
}
#endif
