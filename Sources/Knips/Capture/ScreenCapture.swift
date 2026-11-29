import AppKit
import ScreenCaptureKit

/// Eingefrorener Bildschirm: Standbild eines Displays, auf dem dann ausgewählt wird.
struct FrozenScreen {
    let screen: NSScreen
    /// Fehlt nur in Selbsttests mit synthetischem Standbild.
    let display: SCDisplay?
    let image: CGImage
    var scale: CGFloat { CGFloat(image.width) / screen.frame.width }
}

struct WindowInfo: Equatable {
    let windowID: CGWindowID
    /// Cocoa-Koordinaten (global, Ursprung unten links).
    let frame: CGRect
    let owner: String
    let title: String
}

enum CaptureError: LocalizedError {
    case noPermission
    case noDisplay
    case windowGone

    var errorDescription: String? {
        switch self {
        case .noPermission: "Knips hat keine Berechtigung für Bildschirmaufnahmen."
        case .noDisplay: "Kein Bildschirm gefunden."
        case .windowGone: "Das Fenster ist nicht mehr da."
        }
    }
}

/// Eintrag von Knips in SCShareableContent, über Abfragen hinweg. Standbilder entstehen auch abseits des Hauptthreads.
private final class OwnAppCache: @unchecked Sendable {
    private let lock = NSLock()
    private var app: SCRunningApplication?

    func get() -> SCRunningApplication? {
        lock.lock()
        defer { lock.unlock() }
        return app
    }

    func set(_ new: SCRunningApplication) {
        lock.lock()
        app = new
        lock.unlock()
    }
}

enum ScreenCapture {
    static var hasPermission: Bool { CGPreflightScreenCaptureAccess() }

    static func content() async throws -> SCShareableContent {
        let content: SCShareableContent
        do {
            content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        } catch {
            if !hasPermission { throw CaptureError.noPermission }
            throw error
        }
        await rememberOwnApp(from: content)
        return content
    }

    /// Knips selbst — für den Ausschluss aus Standbildern, Videos und Scroll-Screenshots. Auch wenn `content` Knips nicht
    /// führt (siehe `rememberOwnApp`).
    static func ownApp(in content: SCShareableContent) -> SCRunningApplication? {
        listedOwnApp(in: content) ?? ownAppCache.get()
    }

    private static func listedOwnApp(in content: SCShareableContent) -> SCRunningApplication? {
        content.applications.first { $0.processID == ProcessInfo.processInfo.processIdentifier }
    }

    private static let ownAppCache = OwnAppCache()

    /// Mit `onScreenWindowsOnly` führt SCShareableContent nur Apps, deren Fenster schon auf dem Bildschirm angekommen sind.
    /// Knips fehlte dort, solange keines seiner Fenster sichtbar war — auch direkt nach dem Zeigen des Auswahl-Overlays,
    /// das vor dem Standbild erscheint. Der Filter schloss dann nichts aus, und das Overlay (abgedunkelt, Fadenkreuz, Lupe,
    /// Hinweiszeile) landete im Standbild: Fadenkreuz doppelt, Aufnahme abgedunkelt. Darum merkt sich Knips seinen Eintrag,
    /// notfalls einmal aus der Liste aller Fenster (Knips hat immer welche, auch verborgene). Der Ausschluss gilt für die
    /// App, also auch für Fenster, die erst nach der Abfrage erscheinen.
    private static func rememberOwnApp(from content: SCShareableContent) async {
        if let app = listedOwnApp(in: content) {
            ownAppCache.set(app)
            return
        }
        guard ownAppCache.get() == nil,
              let all = try? await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false),
              let app = listedOwnApp(in: all) else { return }
        ownAppCache.set(app)
    }

    /// Eigene Fenster (Quick-Access-Karten, Pins, HUD) gehören nie ins Bild.
    static func filter(for display: SCDisplay, in content: SCShareableContent) -> SCContentFilter {
        SCContentFilter(display: display, excludingApplications: ownApp(in: content).map { [$0] } ?? [], exceptingWindows: [])
    }

    /// Standbild je Bildschirm. Ein Bildschirm, der sich nicht aufnehmen lässt (gerade abgesteckt, im
    /// Ruhezustand), fällt weg statt alle anderen mitzureißen; nur wenn keiner gelingt, gibt es einen Fehler.
    static func freeze(_ screens: [NSScreen], content: SCShareableContent) async throws -> [FrozenScreen] {
        var result: [FrozenScreen] = []
        var firstError: Error?
        await withTaskGroup(of: Result<FrozenScreen, Error>.self) { group in
            for screen in screens {
                guard let display = content.displays.first(where: { $0.displayID == screen.displayID }) else { continue }
                let filter = filter(for: display, in: content)
                let scale = screen.backingScaleFactor
                group.addTask {
                    let config = SCStreamConfiguration()
                    config.width = Int((CGFloat(display.width) * scale).rounded())
                    config.height = Int((CGFloat(display.height) * scale).rounded())
                    config.showsCursor = false
                    config.captureResolution = .best
                    do {
                        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
                        return .success(FrozenScreen(screen: screen, display: display, image: image))
                    } catch {
                        return .failure(error)
                    }
                }
            }
            for await outcome in group {
                switch outcome {
                case .success(let frozen): result.append(frozen)
                case .failure(let error):
                    Log.error("Bildschirm nicht aufgenommen: \(error.localizedDescription)")
                    firstError = firstError ?? error
                }
            }
        }
        guard !result.isEmpty else {
            if !hasPermission { throw CaptureError.noPermission }
            throw firstError ?? CaptureError.noDisplay
        }
        return screens.compactMap { s in result.first { $0.screen == s } }
    }

    /// Fenster von vorn nach hinten (CGWindowList liefert die Z-Reihenfolge, SCShareableContent nicht).
    static func windows(excludingPID pid: pid_t = ProcessInfo.processInfo.processIdentifier) -> [WindowInfo] {
        guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else { return [] }
        return list.compactMap { info in
            guard let layer = info[kCGWindowLayer as String] as? Int, layer == 0,
                  let owner = info[kCGWindowOwnerPID as String] as? pid_t, owner != pid,
                  let id = info[kCGWindowNumber as String] as? CGWindowID,
                  let boundsDict = info[kCGWindowBounds as String] as? NSDictionary,
                  let bounds = CGRect(dictionaryRepresentation: boundsDict),
                  bounds.width >= 40, bounds.height >= 40 else { return nil }
            if let alpha = info[kCGWindowAlpha as String] as? Double, alpha < 0.05 { return nil }
            return WindowInfo(windowID: id, frame: bounds.quartzToCocoa,
                              owner: info[kCGWindowOwnerName as String] as? String ?? "",
                              title: info[kCGWindowName as String] as? String ?? "")
        }
    }

    /// Einzelnes Fenster freigestellt (auch verdeckte Teile), mit transparenten Ecken.
    static func captureWindow(_ window: WindowInfo, content: SCShareableContent, scale: CGFloat) async throws -> CGImage {
        guard let scWindow = content.windows.first(where: { $0.windowID == window.windowID }) else { throw CaptureError.windowGone }
        let filter = SCContentFilter(desktopIndependentWindow: scWindow)
        let config = SCStreamConfiguration()
        config.width = Int((scWindow.frame.width * scale).rounded())
        config.height = Int((scWindow.frame.height * scale).rounded())
        config.showsCursor = false
        config.captureResolution = .best
        config.ignoreShadowsSingleWindow = true
        config.shouldBeOpaque = false
        return try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
    }

    static func crop(_ frozen: FrozenScreen, localRect r: CGRect) -> CGImage? {
        // localRect: Punkte im Bildschirm, Ursprung unten links → Pixel im Standbild (oben links).
        let s = frozen.scale
        let px = CGRect(x: r.minX * s, y: (frozen.screen.frame.height - r.maxY) * s, width: r.width * s, height: r.height * s).integral
        return frozen.image.cropping(to: px)
    }
}
