#if KNIPS_DEV
import AppKit
import UniformTypeIdentifiers

/// `--selftest import`: fremde Bilder aus Dateien und Zwischenablage, „Letzter Bereich“ nach einem Wechsel der Auflösung und
/// Aufnahmen, deren Datei verschwunden ist. Ohne Fenster, Zwischenablage privat.
extension SelfTest {
    static func importing(_ out: URL) async throws {
        var failed: [String] = []
        func check(_ ok: Bool, _ name: String) {
            print("   \(ok ? "ok    " : "FALSCH") \(name)")
            if !ok { failed.append(name) }
        }
        let board = NSPasteboard(name: NSPasteboard.Name("de.birkgroup.knips.selbsttest.\(UUID().uuidString)"))
        Clipboard.testPasteboard = board
        AppSettings.shared.showQuickAccess = false
        defer {
            Clipboard.testPasteboard = nil
            board.releaseGlobally()
        }
        try await foreignImages(out, board, check)
        try await missingFiles(board, check)

        print("Letzter Bereich nach einem Wechsel der Auflösung:")
        let area = CaptureCoordinator.flipped(CGRect(x: 100, y: 600, width: 300, height: 200), in: CGSize(width: 1440, height: 900))
        check(area == CGRect(x: 100, y: 100, width: 300, height: 200), "gemerkt ab der oberen linken Ecke")
        check(CaptureCoordinator.repeated(area, on: CGSize(width: 1440, height: 900)) == CGRect(x: 100, y: 600, width: 300, height: 200), "gleiche Auflösung: gleicher Bereich")
        check(CaptureCoordinator.repeated(area, on: CGSize(width: 1920, height: 1200)) == CGRect(x: 100, y: 900, width: 300, height: 200), "größer: dieselbe Stelle ab oben links")
        check(CaptureCoordinator.repeated(area, on: CGSize(width: 390, height: 900)) == nil, "passt nicht mehr ganz: Knips fragt neu")

        if !failed.isEmpty { throw CheckFailed(message: failed.joined(separator: "; ")) }
    }

    /// 160 × 100, links rot, rechts blau, oben ein weißer Streifen — so ist jede Drehung zu erkennen.
    private static func marked() -> CGImage {
        let ctx = CGContext(data: nil, width: 160, height: 100, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        for (color, rect) in [((1.0, 0.1, 0.1), CGRect(x: 0, y: 0, width: 80, height: 100)), ((0.1, 0.1, 1.0), CGRect(x: 80, y: 0, width: 80, height: 100)),
                              ((1.0, 1.0, 1.0), CGRect(x: 0, y: 80, width: 160, height: 20))] {
            ctx.setFillColor(CGColor(srgbRed: color.0, green: color.1, blue: color.2, alpha: 1))
            ctx.fill(rect)
        }
        return ctx.makeImage()!
    }

    /// Steht das Bild richtig: weiß oben, rot links, blau rechts?
    private static func isUpright(_ image: CGImage?) -> Bool {
        guard let image, image.width == 160, image.height == 100 else { return false }
        let px = pixels(image)   // BGRA
        func color(_ x: Int, _ y: Int) -> (r: Int, g: Int, b: Int) {
            let i = (y * 160 + x) * 4
            return (Int(px[i + 2]), Int(px[i + 1]), Int(px[i]))
        }
        let top = color(80, 8), left = color(30, 60), right = color(130, 60)
        return top.r > 200 && top.g > 200 && top.b > 200 && left.r > 180 && left.b < 90 && right.b > 180 && right.r < 90
    }

    /// Dasselbe Bild so abgelegt, wie es eine Kamera mit dieser EXIF-Lage täte: Pixel gedreht, Vermerk dazu.
    private static func stored(_ image: CGImage, orientation: Int, type: UTType) -> Data? {
        // Umkehrung der Drehung, die der Vermerk verlangt.
        let turned: [Int: (CGAffineTransform, CGSize)] = [
            1: (.identity, CGSize(width: 160, height: 100)),
            2: (CGAffineTransform(a: -1, b: 0, c: 0, d: 1, tx: 160, ty: 0), CGSize(width: 160, height: 100)),
            3: (CGAffineTransform(a: -1, b: 0, c: 0, d: -1, tx: 160, ty: 100), CGSize(width: 160, height: 100)),
            4: (CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: 0, ty: 100), CGSize(width: 160, height: 100)),
            5: (CGAffineTransform(a: 0, b: -1, c: -1, d: 0, tx: 100, ty: 160), CGSize(width: 100, height: 160)),
            6: (CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: 100, ty: 0), CGSize(width: 100, height: 160)),
            7: (CGAffineTransform(a: 0, b: 1, c: 1, d: 0, tx: 0, ty: 0), CGSize(width: 100, height: 160)),
            8: (CGAffineTransform(a: 0, b: -1, c: 1, d: 0, tx: 0, ty: 160), CGSize(width: 100, height: 160)),
        ]
        guard let (transform, size) = turned[orientation],
              let ctx = CGContext(data: nil, width: Int(size.width), height: Int(size.height), bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return nil }
        ctx.concatenate(transform)
        ctx.draw(image, in: CGRect(x: 0, y: 0, width: 160, height: 100))
        guard let pixels = ctx.makeImage() else { return nil }
        let data = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, pixels, [kCGImagePropertyOrientation: orientation, kCGImageDestinationLossyCompressionQuality: 0.95] as CFDictionary)
        return CGImageDestinationFinalize(dest) ? data as Data : nil
    }

    private static func foreignImages(_ out: URL, _ board: NSPasteboard, _ check: (Bool, String) -> Void) async throws {
        print("Fremde Bilder:")
        let store = CaptureStore.shared
        let image = marked()
        let cases: [(name: String, type: UTType, orientation: Int)] = [
            ("bild.png", .png, 1), ("bild.tiff", .tiff, 1), ("bild.gif", .gif, 1), ("bild.bmp", .bmp, 1), ("bild.heic", .heic, 1), ("quer.heic", .heic, 6),
        ] + (1...8).map { ("lage-\($0).jpg", .jpeg, $0) }
        for entry in cases {
            guard let data = stored(image, orientation: entry.orientation, type: entry.type) else {
                // Ohne HEVC-Encoder (virtuelle Maschinen) lässt sich keine HEIC-Datei anlegen.
                print("   –      \(entry.name): lässt sich auf diesem Mac nicht erzeugen")
                continue
            }
            let file = out.appendingPathComponent(entry.name)
            try data.write(to: file)
            let item = try? store.importImage(at: file)
            if let item { await store.waitUntilWritten(item.id) }
            let original = item.flatMap { ImageIOHelper.load(store.originalURL(for: $0)) }
            let saved = item.flatMap { ImageIOHelper.load($0.fileURL) }
            check(isUpright(original) && isUpright(saved), "\(entry.name): aufrecht, \(original.map { "\($0.width)×\($0.height)" } ?? "nicht gelesen")")
        }
        try Data("kein Bild".utf8).write(to: out.appendingPathComponent("kaputt.png"))
        let before = store.items.count
        do {
            _ = try store.importImage(at: out.appendingPathComponent("kaputt.png"))
            check(false, "kaputte Datei abgelehnt")
        } catch {
            check(store.items.count == before, "kaputte Datei: „\(error.localizedDescription)“, kein Eintrag")
        }

        // Zwischenablage: Manche Programme legen nur JPEG ab, dazu quer mit Vermerk.
        if let data = stored(image, orientation: 6, type: .jpeg) {
            board.clearContents()
            board.setData(data, forType: NSPasteboard.PasteboardType(UTType.jpeg.identifier))
            check(isUpright(Clipboard.image()?.image), "Zwischenablage nur mit JPEG: gelesen und aufrecht")
            board.clearContents()
            board.writeObjects([out.appendingPathComponent("lage-6.jpg") as NSURL])
            check(isUpright(Clipboard.image()?.image), "Bilddatei in der Zwischenablage: aufrecht")
        }
        board.clearContents()
        board.setString("nur Text", forType: .string)
        check(Clipboard.image() == nil, "nur Text: kein Bild")
    }

    private static func missingFiles(_ board: NSPasteboard, _ check: (Bool, String) -> Void) async throws {
        print("Datei verschoben oder gelöscht:")
        let store = CaptureStore.shared
        let gone = "Die Datei ist nicht mehr da – verschoben oder gelöscht"
        let item = try store.addImage(marked(), scale: 1)
        await store.waitUntilWritten(item.id)
        let copied = await QuickAccessController.copyFile(of: item)
        check(copied && board.data(forType: .png) != nil, "Datei da: kopiert")

        try FileManager.default.removeItem(at: item.fileURL)
        board.clearContents()
        board.setString("vorher", forType: .string)
        HUD.debugLast = nil
        let again = await QuickAccessController.copyFile(of: item)
        check(!again && board.string(forType: .string) == "vorher" && HUD.debugLast == gone, "Kopieren: Hinweis statt „Kopiert“, Zwischenablage unberührt")
        for (name, action) in [("Text kopieren", { QuickAccessController.copyText(of: item) }), ("Im Finder zeigen", { store.reveal(item) }),
                               ("Anpinnen", { QuickAccessController.shared.actions.pin(item) })] as [(String, () -> Void)] {
            HUD.debugLast = nil
            action()
            let told = await until(3) { HUD.debugLast != nil }
            check(told && HUD.debugLast == gone, "\(name): \(HUD.debugLast.map { "„\($0)“" } ?? "kein Hinweis")")
        }
        check(board.string(forType: .string) == "vorher", "Zwischenablage bleibt")
        // Bearbeiten geht weiter: Das Original liegt in Knips, Speichern legt die Datei neu an.
        let editor = EditorWindowController(item: item, base: marked(), document: ImageDocument(), tool: .redact)
        editor.model.checkpoint()
        var bar = Annotation(kind: .redact, start: CGPoint(x: 10, y: 10), end: CGPoint(x: 60, y: 40))
        bar.redactStyle = .solid
        editor.model.annotations = [bar]
        editor.perform(.save)
        await store.waitUntilWritten(item.id)
        check(FileManager.default.fileExists(atPath: store.current(item).fileURL.path), "Speichern im Editor legt die Datei neu an")
        editor.window?.orderOut(nil)
    }
}
#endif
