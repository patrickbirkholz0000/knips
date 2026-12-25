import AppKit
import ScreenCaptureKit
import SwiftUI

@MainActor final class RecordingController: ObservableObject {
    static let shared = RecordingController()

    /// `starting`: Bereich gewählt, Recorder startet (vor und nach dem Countdown) — gilt schon als belegt.
    enum Phase: Equatable { case idle, starting, countdown(Int), recording, finishing }

    @Published private(set) var phase: Phase = .idle
    @Published private(set) var elapsed: TimeInterval = 0

    var isRecording: Bool { phase == .recording }
    var isBusy: Bool { phase != .idle }

    /// Meldung an den Nutzer (Titel, Fehler, Text). Selbsttests sammeln sie, statt einen Dialog zu zeigen.
    var onError: (String, Error?, String?) -> Void = { title, error, info in Alerts.error(title, error, info: info) }

    private var recorder: RecordingSession?
    private var startDate: Date?
    private var ticker: Timer?
    private var countdownTask: Task<Void, Never>?
    /// Stoppen und Speichern — Beenden der App wartet darauf.
    private var finishTask: Task<Void, Never>?
    private var frameWindow: NSWindow?
    private var controlPanel: NSPanel?
    private var countdownPanel: NSPanel?
    private var screen: NSScreen?
    private var scale: CGFloat = 2
    private var showsWindows = true
    /// Was gerade aufgenommen wird. Ändert sich die Auflösung mittendrin, muss die Aufnahme folgen oder enden.
    private var recorded: RecordedArea?

    private init() {
        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { _ in
            onMainActor { RecordingController.shared.screensChanged() }
        }
    }

    /// localRect: Punkte relativ zum Bildschirm, Ursprung unten links.
    func begin(screen: NSScreen, display: SCDisplay, localRect: CGRect, content: SCShareableContent) {
        guard phase == .idle else { return }
        guard localRect.width >= 16, localRect.height >= 16 else {
            // Die Auswahl nimmt schon 4 × 4 pt an — für ein Video zu wenig. Sagen, statt still nichts zu tun.
            HUD.show("Bereich zu klein für ein Video", symbol: "exclamationmark.circle.fill", on: screen)
            return
        }
        let settings = AppSettings.shared
        let isFull = localRect.size == screen.frame.size
        let fit = Self.fit(localRect.size, scale: settings.recordingAtScreenSize ? 1 : screen.backingScaleFactor, hevc: settings.recordingHEVC)
        scale = fit.scale
        let area = RecordedArea(displayID: screen.displayID, screenSize: screen.frame.size, isFull: isFull,
                                rect: CGRect(origin: CGPoint(x: localRect.minX, y: screen.frame.height - localRect.maxY), size: fit.taken))

        let url = Paths.temp.appendingPathComponent("aufnahme-\(UUID().uuidString).mp4")
        let recorder = ScreenRecorder(url: url)
        let options = ScreenRecorder.Options(display: display, sourceRect: area.rect, pixelSize: fit.pixels,
                                             excludedApps: ScreenCapture.ownApp(in: content).map { [$0] } ?? [],
                                             fps: settings.recordingFPS, showsCursor: settings.recordingShowCursor,
                                             microphone: settings.recordingMicrophone, systemAudio: settings.recordingSystemAudio,
                                             hevc: settings.recordingHEVC, showsClicks: settings.recordingShowClicks)
        let session = ScreenRecordingSession(recorder: recorder, options: options)
        recorder.onStreamError = { [weak self, weak session] error in
            DispatchQueue.main.async {
                onMainActor { self?.streamFailed(error, from: session) }
            }
        }
        recorder.onWriterError = { [weak self, weak session] error in
            DispatchQueue.main.async {
                onMainActor { self?.writerFailed(error, from: session) }
            }
        }
        run(session, screen: screen, global: area.global(on: screen.frame), isFull: isFull, countdown: settings.recordingCountdown, area: area)
    }

    /// Größe des Videos in Pixeln, Pixel je Punkt und wie viel vom gewählten Bereich (Punkte) darin steht.
    struct VideoFit: Equatable {
        var pixels: CGSize
        var scale: CGFloat
        var taken: CGSize
    }

    /// Videos haben gerade Kanten. Bei ungeraden Maßen fällt die letzte Spalte oder Zeile weg: Aus 701 × 501 pt werden
    /// 700 × 500. Bis 1.0.2 wurde stattdessen das ganze Bild um ein Pixel gestaucht, und jede Schrift darin war weich.
    nonisolated static func fit(_ size: CGSize, scale: CGFloat, hevc: Bool) -> VideoFit {
        let s = pixelScale(for: size, scale: scale, hevc: hevc)
        // Der Hauch mehr hält glatte Zahlen glatt: 4095,9999… soll nicht zu 4094 werden.
        func even(_ v: CGFloat) -> CGFloat { max(2, ((v + 1e-6) / 2).rounded(.down) * 2) }
        let pixels = CGSize(width: even(size.width * s), height: even(size.height * s))
        return VideoFit(pixels: pixels, scale: s, taken: CGSize(width: min(size.width, pixels.width / s), height: min(size.height, pixels.height / s)))
    }

    /// Pixel je Punkt des Videos: höchstens 4096 an der langen Kante, bei H.264 dazu höchstens 4096 × 2304 Pixel
    /// (36 864 Blöcke zu 16 × 16, Level 5.2). Darüber (etwa 5120 × 3200) nehmen die Encoder vieler Intel-Macs nichts
    /// mehr an und viele Geräte spielen das Video nicht ab.
    nonisolated static func pixelScale(for size: CGSize, scale: CGFloat, hevc: Bool) -> CGFloat {
        var s = scale
        let longest = max(size.width, size.height) * s
        if longest > 4096 { s *= 4096 / longest }
        guard !hevc else { return s }
        func blocks(_ s: CGFloat) -> CGFloat { (size.width * s / 16).rounded(.up) * (size.height * s / 16).rounded(.up) }
        while blocks(s) > 36_864 { s *= 0.995 }
        return s
    }

    /// Dateien der laufenden Aufnahme — beim Aufräumen des Temp-Ordners tabu, auch wenn der Bildschirm lange stillsteht.
    var activeFiles: Set<String> {
        guard let url = recorder?.url else { return [] }
        return [url.lastPathComponent, ScreenRecorder.tracksURL(for: url).lastPathComponent]
    }

    /// Countdown → Start → Aufnahme. `showsWindows: false` nur im Selbsttest (Attrappe ohne Bildschirm).
    func run(_ session: RecordingSession, screen: NSScreen?, global: CGRect, isFull: Bool, countdown: Bool, showsWindows: Bool = true,
             area: RecordedArea? = nil) {
        guard phase == .idle else { return }
        guard !Self.lowOnSpace() else {
            onError("Zu wenig Speicherplatz", nil,
                    "Auf dem Volume ist fast kein Platz mehr. Gib etwas Speicher frei, bevor du ein Video aufnimmst.")
            return
        }
        self.screen = screen
        self.showsWindows = showsWindows
        recorded = area
        recorder = session
        // Ab hier belegt: Ein zweites ⌘⇧5 während des Starts legt keinen zweiten Recorder an.
        phase = .starting
        if showsWindows, !isFull { showFrame(around: global) }
        StatusBarController.shared?.refreshRecordingState()

        countdownTask = Task { [weak self] in
            guard let self else { return }
            if countdown {
                if showsWindows { self.showCountdown(in: global) }
                for n in stride(from: 3, through: 1, by: -1) {
                    self.phase = .countdown(n)
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                    if Task.isCancelled { return }
                }
                self.countdownPanel?.orderOut(nil)
                self.countdownPanel = nil
                self.phase = .starting
            }
            if Task.isCancelled { return }
            do {
                try await session.start()
            } catch {
                // Halb gestarteten Stream und angelegte Datei aufräumen.
                await session.cancel()
                guard !Task.isCancelled, self.recorder === session else { return }
                self.teardown()
                self.onError("Aufnahme konnte nicht starten", error, nil)
                return
            }
            // Während des Starts abgebrochen (Esc, zweites ⌘⇧5, Beenden): Stream gleich wieder schließen,
            // sonst liefe eine Aufnahme ohne Rahmen und ohne Stopp-Knopf weiter.
            guard !Task.isCancelled, self.recorder === session else {
                await session.cancel()
                return
            }
            self.phase = .recording
            Telemetry.count(.recordingStart)
            self.startDate = Date()
            self.elapsed = 0
            var ticks = 0
            self.ticker = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { _ in
                onMainActor {
                    guard let start = RecordingController.shared.startDate else { return }
                    RecordingController.shared.elapsed = Date().timeIntervalSince(start)
                    ticks += 1
                    if ticks % 8 == 0 { RecordingController.shared.checkSpace() }
                }
            }
            if showsWindows { self.showControls(for: global, fullScreen: isFull) }
            StatusBarController.shared?.refreshRecordingState()
            // Während Countdown und Start umgestellt?
            self.screensChanged()
        }
    }

    /// Auflösung oder Skalierung geändert (Spiel, Beamer, Systemeinstellungen): Ein Video vom ganzen Bildschirm folgt ihm.
    /// Passt ein Bereich nicht mehr darauf, endet die Aufnahme und ist gespeichert. Ist der Bildschirm ganz weg, meldet
    /// das der Stream (`streamFailed`).
    private func screensChanged() {
        guard phase == .recording, let area = recorded,
              let now = NSScreen.screens.first(where: { $0.displayID == area.displayID }) else { return }
        follow(now.frame)
    }

    private func follow(_ frame: CGRect) {
        guard let area = recorded, let session = recorder else { return }
        switch area.change(to: frame.size) {
        case .none:
            return
        case .lost:
            endEarly("Die Auflösung des Bildschirms hat sich geändert, der aufgenommene Bereich passt nicht mehr darauf.")
        case .moved(let now):
            recorded = now
            Log.info("Auflösung während der Aufnahme geändert: \(area.screenSize) → \(frame.size)")
            if now.rect != area.rect { Task { await session.follow(now.rect) } }
            guard showsWindows else { return }
            let global = now.global(on: frame)
            if !now.isFull { showFrame(around: global) }
            controlPanel?.orderOut(nil)
            showControls(for: global, fullScreen: now.isFull)
        }
    }

    /// Darunter beginnt keine Aufnahme, und eine laufende endet von selbst: Ist das Volume erst voll, lässt sich die
    /// Datei nicht mehr abschließen und nicht einmal mehr umbenennen.
    nonisolated static let minimumFreeSpace: Int64 = 300 * 1024 * 1024

    #if KNIPS_DEV
    /// Nur Selbsttest: so viel ist angeblich frei.
    nonisolated(unsafe) static var debugFreeSpace: Int64?
    #endif

    nonisolated static func lowOnSpace() -> Bool {
        #if KNIPS_DEV
        if let debugFreeSpace { return debugFreeSpace < minimumFreeSpace }
        #endif
        // Mitgezählt wird, was macOS bei Bedarf selbst freiräumt.
        let keys: Set<URLResourceKey> = [.volumeAvailableCapacityForImportantUsageKey, .volumeAvailableCapacityKey]
        guard let values = try? URL(fileURLWithPath: Paths.temp.path).resourceValues(forKeys: keys) else { return false }
        let free = max(values.volumeAvailableCapacityForImportantUsage ?? 0, Int64(values.volumeAvailableCapacity ?? 0))
        return free < minimumFreeSpace
    }

    /// Alle zwei Sekunden während der Aufnahme.
    func checkSpace() {
        Task.detached(priority: .utility) {
            guard Self.lowOnSpace() else { return }
            await MainActor.run { RecordingController.shared.endEarly("Auf dem Volume ist fast kein Platz mehr.") }
        }
    }

    /// Die Aufnahme endet ohne Zutun: speichern, was da ist, und sagen, warum.
    private func endEarly(_ reason: String) {
        guard phase == .recording else { return }
        Log.error("Aufnahme vorzeitig beendet: \(reason)")
        stop(save: true, reason: reason)
    }

    nonisolated static let savingHint = "Video wird gespeichert …"

    /// `deadline`: bis wann Mikrofon und Computerton zu einer Spur gemischt sein müssen (nur beim Beenden der App).
    /// `reason`: warum die Aufnahme von selbst endet.
    func stop(save: Bool, deadline: Date? = nil, reason: String? = nil) {
        switch phase {
        case .idle, .finishing:
            return
        case .starting, .countdown:
            // Noch nichts aufgenommen: abbrechen. Ein Start, der noch läuft, räumt seinen Recorder selbst ab.
            countdownTask?.cancel()
            teardown()
            return
        case .recording:
            break
        }
        phase = .finishing
        hideWindows()
        guard let recorder else { teardown(); return }
        let screen = self.screen ?? NSScreen.withMouse
        let scale = self.scale
        finishTask = Task {
            if !save {
                await recorder.cancel()
                teardown()
                HUD.show("Aufnahme verworfen", symbol: "trash.fill")
                return
            }
            do {
                // Meist sofort fertig. Lange Aufnahmen mit Mikrofon und Computerton zu mischen dauert auf älteren Macs, eine Ablage
                // auf einem anderen Laufwerk auch.
                let item = try await HUD.during(Self.savingHint, on: screen) {
                    _ = try await recorder.stop(deadline: deadline)
                    return try await CaptureStore.shared.addVideo(from: recorder.url, scale: scale)
                }
                Telemetry.count(.recordingSaved)
                teardown()
                let settings = AppSettings.shared
                if settings.copyToClipboard { Clipboard.copy(fileURL: item.fileURL) }
                if settings.showQuickAccess { QuickAccessController.shared.show(item, on: screen) }
                if let reason { onError("Aufnahme vorzeitig beendet", nil, "\(reason)\n\nDas Video bis dahin ist gespeichert.") }
            } catch let error as ScreenRecorder.RecorderError {
                await salvage(recorder, after: error)
            } catch {
                teardown()
                onError("Aufnahme konnte nicht gespeichert werden", error, nil)
            }
        }
    }

    /// Beenden der App: laufende Aufnahme speichern (Countdown/Start verwerfen) und warten, bis sie angelegt ist.
    func finishForQuit() async {
        switch phase {
        // Mischen der Tonspuren darf das Beenden nicht über `QuitGuard.timeout` ziehen: Danach bleiben sie getrennt.
        // 4 s bleiben fürs Ablegen.
        case .recording: stop(save: true, deadline: Date().addingTimeInterval(QuitGuard.timeout - 4))
        case .starting, .countdown: stop(save: false)
        case .idle, .finishing: break
        }
        await finishTask?.value
    }

    /// Stream beendet (Bildschirm abgesteckt, Freigabe entzogen): speichern, was da ist.
    private func streamFailed(_ error: Error, from session: RecordingSession?) {
        guard let session, recorder === session, phase == .recording else { return }
        // Über das Menüleisten-Symbol von macOS beendet: Das weiß der Nutzer selbst.
        if (error as? SCStreamError)?.code == .userStopped { return stop(save: true) }
        endEarly("macOS hat die Aufnahme beendet: \(error.localizedDescription)")
    }

    /// Writer nimmt nichts mehr an (z. B. Platte voll): sofort beenden, behalten, was lesbar ist, Bescheid geben.
    private func writerFailed(_ error: Error, from session: RecordingSession?) {
        guard let session, recorder === session, phase == .recording else { return }
        Log.error("Aufnahme abgebrochen, Writer-Fehler: \(error.localizedDescription)")
        phase = .finishing
        hideWindows()
        finishTask = Task { await salvage(session, after: error) }
    }

    /// Der Writer ist gescheitert. In der Datei steht trotzdem alles bis zum letzten Zwischenstand, es fehlen also höchstens
    /// die letzten fünf Sekunden (gemessen auf einem vollen Volume: 20,0 von 24,8 s).
    private func salvage(_ session: RecordingSession, after error: Error) async {
        let screen = self.screen ?? NSScreen.withMouse
        var outcome = CaptureStore.Rescue.unreadable
        if let file = await session.abandon() { outcome = await CaptureStore.shared.rescue(file, scale: scale, createdAt: Date()) }
        if outcome == .unreadable { await session.cancel() }
        teardown()
        let why = "Das Video konnte nicht weiter geschrieben werden: \(error.localizedDescription)"
        switch outcome {
        case .saved(let item):
            Telemetry.count(.recordingSaved)
            if AppSettings.shared.showQuickAccess { QuickAccessController.shared.show(item, on: screen) }
            onError("Aufnahme vorzeitig beendet", error, "\(why)\n\nDas Video bis kurz davor ist gespeichert.")
        case .waiting:
            onError("Aufnahme vorzeitig beendet", error,
                    "\(why)\n\nDas Video bis kurz davor ist gesichert, passt aber gerade nicht in die Ablage. Gib Speicher frei "
                        + "und starte Knips neu, dann liegt es dort.")
        case .unreadable:
            onError("Aufnahme konnte nicht gespeichert werden", error, nil)
        }
    }

    #if KNIPS_DEV
    /// Nur Selbsttest: Writer-Fehler der laufenden Attrappe auslösen.
    func debugWriterFailed(_ error: Error) { writerFailed(error, from: recorder) }
    /// Nur Selbsttest: Der aufgenommene Bildschirm hat jetzt diese Größe.
    func debugFollow(_ size: CGSize) { follow(CGRect(origin: .zero, size: size)) }
    #endif

    private func hideWindows() {
        ticker?.invalidate()
        ticker = nil
        frameWindow?.orderOut(nil)
        controlPanel?.orderOut(nil)
        StatusBarController.shared?.refreshRecordingState()
    }

    private func teardown() {
        countdownTask = nil
        ticker?.invalidate()
        ticker = nil
        recorder = nil
        recorded = nil
        startDate = nil
        elapsed = 0
        frameWindow?.orderOut(nil)
        frameWindow = nil
        controlPanel?.orderOut(nil)
        controlPanel = nil
        countdownPanel?.orderOut(nil)
        countdownPanel = nil
        phase = .idle
        StatusBarController.shared?.refreshRecordingState()
    }

    // MARK: Fenster

    /// Rahmen in Aufnahme-Rot knapp außerhalb des Aufnahmebereichs (Knips-Fenster sind ohnehin nicht im Video).
    private func showFrame(around rect: CGRect) {
        frameWindow?.orderOut(nil)   // nie zwei Rahmen: ein alter bliebe sonst für immer stehen
        let outer = rect.insetBy(dx: -AreaFrame.outset, dy: -AreaFrame.outset)
        let panel = FloatingPanel.make(outer, ignoresMouse: true)
        panel.contentView = AreaFrame.makeView(size: outer.size, color: Brand.Dark.record)
        panel.orderFrontRegardless()
        frameWindow = panel
    }

    private func showCountdown(in rect: CGRect) {
        let host = FirstMouseHostingView(rootView: CountdownView(controller: self))
        let size = host.fittingSize
        let frame = NSRect(x: rect.midX - size.width / 2, y: rect.midY - size.height / 2, width: size.width, height: size.height)
        let panel = FloatingPanel.make(frame, ignoresMouse: false)
        panel.contentView = host
        panel.orderFrontRegardless()
        countdownPanel = panel
    }

    private func showControls(for rect: CGRect, fullScreen: Bool) {
        let host = FirstMouseHostingView(rootView: RecordingControlsView(controller: self))
        // Die Pille ist kleiner als das Fenster: `RecordingBar.margin` rundherum für den Schatten.
        let size = host.fittingSize
        let m = RecordingBar.margin
        let vf = (screen ?? NSScreen.withMouse).visibleFrame
        var origin = CGPoint(x: rect.midX - size.width / 2, y: rect.minY - size.height - 12 + m)
        if fullScreen || origin.y < vf.minY + 4 - m {
            origin.y = rect.maxY + 12 - m
            if fullScreen || origin.y + size.height > vf.maxY - 4 + m { origin.y = max(vf.minY, rect.minY) + 16 - m }
        }
        origin.x = max(vf.minX + 8 - m, min(origin.x, vf.maxX - size.width - 8 + m))
        let panel = FloatingPanel.make(NSRect(origin: origin, size: size), ignoresMouse: false)
        panel.isMovableByWindowBackground = true
        panel.contentView = host
        panel.orderFrontRegardless()
        controlPanel = panel
    }
}

/// Aufgenommener Teil eines Bildschirms, in Punkten ab der oberen linken Ecke.
struct RecordedArea: Equatable {
    var displayID: CGDirectDisplayID
    var screenSize: CGSize
    var isFull: Bool
    var rect: CGRect

    enum Change: Equatable { case none, moved(RecordedArea), lost }

    /// Der Bildschirm ist jetzt `size` groß.
    func change(to size: CGSize) -> Change {
        guard size != screenSize else { return .none }
        var now = self
        now.screenSize = size
        if isFull { now.rect = CGRect(origin: .zero, size: size) }
        return CGRect(origin: .zero, size: size).contains(now.rect) ? .moved(now) : .lost
    }

    /// In Cocoa-Koordinaten (global, Ursprung unten links); `frame`: Lage des Bildschirms.
    func global(on frame: CGRect) -> CGRect {
        CGRect(x: frame.minX + rect.minX, y: frame.maxY - rect.maxY, width: rect.width, height: rect.height)
    }
}

final class ClickablePanel: NSPanel {
    override var canBecomeKey: Bool { false }
}

final class FirstMouseHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

private struct CountdownView: View {
    @ObservedObject var controller: RecordingController

    private var number: Int {
        if case .countdown(let n) = controller.phase { return n }
        return 0
    }

    var body: some View {
        CountdownDial(number: number) { controller.stop(save: false) }
    }
}

/// Countdown vor dem Video (docs/design.md): dunkle runde Fläche, große Mono-Ziffer, roter Ring für die
/// verbleibenden Sekunden, darunter „Abbrechen“.
struct CountdownDial: View {
    /// 3, 2, 1 — 0 = noch nicht/nicht mehr im Countdown (Fläche ohne Ziffer).
    let number: Int
    var total = 3
    var cancel: () -> Void

    static let diameter: CGFloat = 132
    /// Platz rundherum für den Schatten.
    static let margin: CGFloat = 18

    var body: some View {
        VStack(spacing: 12) {
            ZStack {
                Circle().inset(by: 9).stroke(Color.brand(Brand.Dark.line), lineWidth: 3)
                Circle().inset(by: 9)
                    .trim(from: 0, to: CGFloat(max(0, min(number, total))) / CGFloat(total))
                    .stroke(Color.brand(Brand.Dark.record), style: StrokeStyle(lineWidth: 3, lineCap: .round))
                    .rotationEffect(.degrees(-90))
                if number > 0 {
                    Text("\(number)")
                        .font(Brand.mono(58, .medium))
                        .foregroundStyle(Color.brand(Brand.Dark.ink))
                        .contentTransition(.numericText(countsDown: true))
                }
            }
            .frame(width: Self.diameter, height: Self.diameter)
            .darkSurface(Circle())
            .animation(Brand.motion(.spring(duration: 0.35)), value: number)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Aufnahme beginnt in \(number)")
            Button(action: cancel) { Text("Abbrechen") }
                .buttonStyle(DarkButtonStyle(kind: .raised, height: 28))
                .darkSurface(Capsule(), shadow: true)
        }
        .padding(Self.margin)
        .environment(\.colorScheme, .dark)
    }
}

private struct RecordingControlsView: View {
    @ObservedObject var controller: RecordingController
    @ObservedObject private var settings = AppSettings.shared

    var body: some View {
        // Das Mikrofon nimmt nur ab macOS 15 mit auf (`ScreenRecorder.audioSources`).
        let sources = ScreenRecorder.audioSources(microphone: settings.recordingMicrophone, systemAudio: settings.recordingSystemAudio)
        RecordingBar(elapsed: controller.elapsed, microphone: sources.microphone, systemAudio: sources.system,
                     stop: { controller.stop(save: true) }, discard: { controller.stop(save: false) })
    }
}

/// Aufnahme-Leiste, solange ein Video läuft (docs/design.md): dunkle Pille, roter
/// pulsierender Punkt, Zeit in Mono, Mikrofon und Computerton (wenn sie mit aufnehmen), Verwerfen, „Stopp“ als Papier-Knopf.
struct RecordingBar: View {
    var elapsed: TimeInterval
    var microphone: Bool
    var systemAudio = false
    var stop: () -> Void
    var discard: () -> Void

    /// Platz rundherum für den Schatten.
    static let margin: CGFloat = 14

    var body: some View {
        HStack(spacing: 0) {
            RecordDot(size: 8)
            Text(Format.duration(elapsed))
                .font(Brand.mono(14, .semibold))
                .foregroundStyle(Color.brand(Brand.Dark.ink))
                .lineLimit(1)
                .fixedSize()
                .frame(minWidth: 42, alignment: .leading)
                .padding(.leading, 8)
                .accessibilityLabel("Aufnahme läuft, \(Format.duration(elapsed))")
            if microphone { sourceBadge("mic.fill", "Mikrofon nimmt mit auf") }
            if systemAudio { sourceBadge("speaker.wave.2.fill", "Computerton nimmt mit auf") }
            Spacer(minLength: 16)
            Button(action: discard) { Image(systemName: "trash") }
                .buttonStyle(DarkIconButtonStyle(size: 30, symbolSize: 11.5, filled: false, tint: Brand.Dark.muted))
                .help("Aufnahme verwerfen")
                .accessibilityLabel("Aufnahme verwerfen")
            Button(action: stop) { Label("Stopp", systemImage: "stop.fill") }
                .buttonStyle(DarkButtonStyle(kind: .primary, height: 30, fontSize: 13))
                .help("Aufnahme beenden und speichern")
                .padding(.leading, 6)
        }
        .padding(.leading, 14)
        .padding(.trailing, 7)
        .frame(height: 44)
        .fixedSize()
        .darkSurface(Capsule())
        .padding(Self.margin)
        .environment(\.colorScheme, .dark)
    }

    /// Runde Marke für eine Tonquelle, die mit aufnimmt.
    private func sourceBadge(_ symbol: String, _ label: String) -> some View {
        Image(systemName: symbol)
            .font(.system(size: 10.5, weight: .semibold))
            .foregroundStyle(Color.brand(Brand.Dark.accent))
            .frame(width: 24, height: 24)
            .background(Circle().fill(Color.brand(Brand.Dark.accentSoft)))
            .padding(.leading, 8)
            .help(label)
            .accessibilityLabel(label)
    }
}
