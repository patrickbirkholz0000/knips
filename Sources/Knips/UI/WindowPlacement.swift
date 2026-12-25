import AppKit
import SwiftUI

/// Fenster erscheinen auf dem Bildschirm mit der Maus und werden nie größer als der Platz zwischen Menüleiste und Dock.
/// Auf einem MacBook mit „Größerer Text“ (1024 × 640 Punkte) bleiben davon rund 550 in der Höhe. `NSWindow.center()` nimmt
/// dagegen immer den ersten Bildschirm und lässt zu hohe Fenster unten hinausragen.
enum WindowPlacement {
    #if KNIPS_DEV
    /// Nur Selbsttest: so tun, als wäre hier nur so viel Platz.
    nonisolated(unsafe) static var debugRoom: NSRect?
    #endif

    /// Platz zwischen Menüleiste und Dock auf dem Bildschirm mit der Maus.
    @MainActor static var room: NSRect {
        #if KNIPS_DEV
        if let debugRoom { return debugRoom }
        #endif
        return NSScreen.withMouse.visibleFrame
    }

    /// Mittig und etwas über der Mitte, genau wie `NSWindow.center()`: ein Viertel des freien Platzes oben, drei darunter.
    static func centered(_ size: NSSize, in room: NSRect) -> NSRect {
        let width = min(size.width, room.width), height = min(size.height, room.height)
        return NSRect(x: (room.midX - width / 2).rounded(), y: (room.minY + (room.height - height) * 0.75).rounded(),
                      width: width, height: height)
    }

    /// Ein Fenster, das schon seinen Platz hat: bleibt dort und wird nur kleiner und hineingerückt, wenn es zu groß ist.
    static func fitted(_ frame: NSRect, in room: NSRect) -> NSRect {
        guard frame.width > room.width || frame.height > room.height else { return frame }
        let size = NSSize(width: min(frame.width, room.width), height: min(frame.height, room.height))
        return NSRect(x: min(max(frame.minX, room.minX), room.maxX - size.width),
                      y: min(max(frame.minY, room.minY), room.maxY - size.height), width: size.width, height: size.height)
    }
}

extension NSWindow {
    /// SwiftUI-Inhalt, der dem Fenster die Größe überlässt. Läge er selbst als `contentView` im Fenster, ersetzte er dessen
    /// Mindestgröße bei jedem Layout durch seine eigene.
    func setContent<Content: View>(_ content: Content) {
        let host = NSHostingView(rootView: content)
        host.sizingOptions = []
        let container = NSView(frame: NSRect(origin: .zero, size: frame.size))
        host.frame = container.bounds
        host.autoresizingMask = [.width, .height]
        container.addSubview(host)
        contentView = container
    }

    /// Neues Fenster an seinen Platz. `minimum`: Mindestgröße, solange der Bildschirm sie hergibt.
    func place(minimum: NSSize? = nil) {
        let room = WindowPlacement.room
        limitMinimum(minimum, to: room)
        let size = NSSize(width: max(frame.width, contentMinSize.width), height: max(frame.height, contentMinSize.height))
        setFrame(WindowPlacement.centered(size, in: room), display: false)
    }

    /// Fenster mit gemerkter Lage vor dem Zeigen: Der Bildschirm kann inzwischen kleiner sein als beim letzten Mal.
    func fitToScreen(minimum: NSSize) {
        #if KNIPS_DEV
        let room = WindowPlacement.debugRoom ?? screen?.visibleFrame ?? WindowPlacement.room
        #else
        let room = screen?.visibleFrame ?? WindowPlacement.room
        #endif
        limitMinimum(minimum, to: room)
        let fitted = WindowPlacement.fitted(frame, in: room)
        if fitted != frame { setFrame(fitted, display: isVisible) }
    }

    private func limitMinimum(_ minimum: NSSize?, to room: NSRect) {
        guard let minimum else { return }
        contentMinSize = NSSize(width: min(minimum.width, room.width), height: min(minimum.height, room.height))
    }
}
