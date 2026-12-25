import AppKit
import Combine

enum EditorTool: String, CaseIterable, Identifiable {
    case select, arrow, rectangle, ellipse, line, text, counter, highlight, redact, crop

    var id: String { rawValue }

    var symbol: String {
        switch self {
        case .select: "cursorarrow"
        case .arrow: "arrow.up.right"
        case .rectangle: "rectangle"
        case .ellipse: "circle"
        case .line: "line.diagonal"
        case .text: "textformat"
        case .counter: "1.circle"
        case .highlight: "highlighter"
        case .redact: "eye.slash"
        case .crop: "crop"
        }
    }

    var title: String {
        switch self {
        case .select: "Auswählen"
        case .arrow: "Pfeil"
        case .rectangle: "Rechteck"
        case .ellipse: "Ellipse"
        case .line: "Linie"
        case .text: "Text"
        case .counter: "Nummerierung"
        case .highlight: "Markieren"
        case .redact: "Zensieren"
        case .crop: "Zuschneiden"
        }
    }

    var key: Character {
        switch self {
        case .select: "v"
        case .arrow: "a"
        case .rectangle: "r"
        case .ellipse: "o"
        case .line: "l"
        case .text: "t"
        case .counter: "n"
        case .highlight: "h"
        case .redact: "x"
        case .crop: "c"
        }
    }

    var annotationKind: AnnotationKind? {
        switch self {
        case .arrow: .arrow
        case .rectangle: .rectangle
        case .ellipse: .ellipse
        case .line: .line
        case .text: .text
        case .counter: .counter
        case .highlight: .highlight
        case .redact: .redact
        case .select, .crop: nil
        }
    }
}

@MainActor final class EditorModel: ObservableObject {
    let item: CaptureItem
    let base: CGImage
    let scale: CGFloat
    let effects: EffectsCache

    @Published var annotations: [Annotation]
    @Published var crop: CGRect?
    @Published var cropDraft: CGRect?
    @Published var frame: FrameStyle?
    @Published var tool: EditorTool {
        didSet {
            guard tool != oldValue else { return }
            if tool == .crop || oldValue == .crop { zoom = nil }
            if tool == .crop {
                cropDraft = crop ?? fullRect
                selectedID = nil
            } else if oldValue == .crop {
                cropDraft = nil
            }
            if tool != .crop { UserDefaults.knips.set(tool.rawValue, forKey: "editorTool") }
        }
    }
    @Published var color: RGBA
    @Published var size: StrokeSize
    @Published var redactStyle: RedactStyle
    @Published var filled = false
    @Published var selectedID: UUID?
    @Published var dirty = false
    /// Was gerade läuft (Auto-Zensur, Klick auf noch nicht erkannten Text). Kopieren, Speichern und Schließen warten
    /// darauf (`waitUntilCensored`), sonst ginge das Bild ohne die Zensur hinaus.
    @Published private(set) var busy: String?
    /// Was danach noch kommt, wenn schon „Fertig“ oder „Kopieren“ gedrückt ist, z. B. „wird danach kopiert“.
    @Published var busyNote: String?
    @Published var toast: String?
    @Published private(set) var toastSymbol = "checkmark.circle.fill"
    @Published private(set) var canUndo = false
    /// Zoom in Ansichtspunkten pro Bildpixel; nil = einpassen.
    @Published var zoom: CGFloat?
    /// Bildpunkt in der Mitte der Ansicht (nur bei Zoom).
    var zoomCenter: CGPoint = .zero
    /// Anzeige für die Zoom-Leiste: 100 % = so groß wie auf dem Bildschirm.
    @Published var zoomPercent = 100
    /// Erkannte Textzeilen des Originals (im Hintergrund beim Öffnen) — für die schlauen Balken.
    private(set) var textLines: [TextLine] = []
    private(set) var textReady = false
    /// Mindestens ein Teil des Bildes ließ sich nicht lesen.
    private(set) var textFailed = false
    private var textWaiters: [CheckedContinuation<Void, Never>] = []
    /// Balken, die gezogen wurden, bevor der Text erkannt war — sie werden danach noch an die Wörter angepasst.
    private var lateSnaps: [UUID: CGRect] = [:]
    private var jobs: [(id: UUID, text: String)] = []
    /// Wie oft die Auto-Zensur nicht zu Ende kam (Texterkennung gescheitert).
    private var failures = 0
    private var idleWaiters: [CheckedContinuation<Void, Never>] = []
    @Published private(set) var canRedo = false

    private struct Snapshot: Equatable { var annotations: [Annotation]; var crop: CGRect?; var frame: FrameStyle? }
    private var undoStack: [Snapshot] = []
    private var redoStack: [Snapshot] = []
    /// Stand vor dem letzten Checkpoint — kommt zurück, wenn die Aktion doch nichts verändert hat.
    private var beforeCheckpoint: (redo: [Snapshot], dirty: Bool)?   // gehört immer zum obersten Eintrag von `undoStack`
    private var current: Snapshot { Snapshot(annotations: annotations, crop: crop, frame: frame) }
    private var toastWork: DispatchWorkItem?
    private var toolBeforeCrop: EditorTool = .arrow

    init(item: CaptureItem, base: CGImage, document: ImageDocument, initialTool: EditorTool? = nil) {
        self.item = item
        self.base = base
        self.scale = CGFloat(max(1, item.scale))
        self.effects = EffectsCache(base: base, scale: CGFloat(max(1, item.scale)))
        self.annotations = document.annotations
        self.crop = document.crop
        self.frame = document.frame
        let d = UserDefaults.knips
        self.tool = initialTool ?? EditorTool(rawValue: d.string(forKey: "editorTool") ?? "") ?? .redact
        if let data = d.data(forKey: "editorColor"), let c = try? JSONDecoder().decode(RGBA.self, from: data) {
            self.color = c
        } else {
            self.color = .red
        }
        self.size = StrokeSize(rawValue: d.integer(forKey: "editorSize")) ?? .medium
        self.redactStyle = AppSettings.shared.redactStyle
        let image = base
        Task.detached(priority: .userInitiated) { [weak self] in
            var failure: Error?
            let lines = TextLayout.lines(in: image, failure: &failure)
            await self?.didRecognize(lines, failed: failure != nil)
        }
    }

    private func didRecognize(_ lines: [TextLine], failed: Bool) {
        textFailed = failed
        #if KNIPS_DEV
        if debugHoldsText { debugHeldLines = lines; return }
        #endif
        textLines = lines
        textReady = true
        snapLateBars()
        textWaiters.forEach { $0.resume() }
        textWaiters.removeAll()
    }

    #if KNIPS_DEV
    /// Nur Selbsttest: Texterkennung zurückhalten, wie auf einem langsamen Rechner.
    private var debugHoldsText = false
    private var debugHeldLines: [TextLine]?

    func debugHoldText() {
        debugHoldsText = true
        if textReady { debugHeldLines = textLines; textLines = []; textReady = false }
    }

    func debugReleaseText() async {
        while debugHoldsText, debugHeldLines == nil { try? await Task.sleep(nanoseconds: 20_000_000) }
        debugHoldsText = false
        if let lines = debugHeldLines { didRecognize(lines, failed: textFailed) }
    }
    #endif

    func waitForText() async {
        if textReady { return }
        await withCheckedContinuation { textWaiters.append($0) }
    }

    // MARK: Laufende Zensur

    private func begin(_ text: String) -> UUID {
        let id = UUID()
        jobs.append((id, text))
        busy = text
        return id
    }

    private func end(_ id: UUID) {
        jobs.removeAll { $0.id == id }
        busy = jobs.last?.text
        guard jobs.isEmpty else { return }
        idleWaiters.forEach { $0.resume() }
        idleWaiters.removeAll()
    }

    /// Fehlt noch Zensur, die schon angestoßen ist? Dann ist das Bild nicht fertig.
    var isCensoring: Bool { !jobs.isEmpty || (!textReady && !lateSnaps.isEmpty) }

    /// Wartet, bis angestoßene Zensur im Bild ist: Auto-Zensur, Klicks auf Text, das Anpassen gezogener Balken.
    /// `false`, wenn die Auto-Zensur dabei gescheitert ist — das Bild ist dann noch unzensiert.
    @discardableResult
    func waitUntilCensored() async -> Bool {
        let before = failures
        while isCensoring {
            if jobs.isEmpty {
                let job = begin("Text wird erkannt …")
                await waitForText()
                end(job)
            } else {
                await withCheckedContinuation { idleWaiters.append($0) }
            }
        }
        return failures == before
    }

    /// Ein Balken wurde gezogen, bevor der Text erkannt war: danach an die Wörter anpassen, wie sonst beim Ziehen.
    func snapWhenRecognized(_ id: UUID) {
        guard !textReady, let a = annotations.first(where: { $0.id == id }), a.kind == .redact else { return }
        lateSnaps[id] = a.rect
    }

    private func snapLateBars() {
        for (id, drawn) in lateSnaps {
            // Seitdem verschoben, vergrößert oder gelöscht: So bleibt es.
            guard annotations.contains(where: { $0.id == id && $0.rect == drawn }) else { continue }
            let r = snappedRedaction(drawn)
            guard r != drawn else { continue }
            func snap(_ list: inout [Annotation]) {
                guard let i = list.firstIndex(where: { $0.id == id && $0.rect == drawn }) else { return }
                list[i].start = r.origin
                list[i].end = CGPoint(x: r.maxX, y: r.maxY)
            }
            // Auch in den Schritten von „Widerrufen“: ⌘Z holte sonst den knapperen Balken zurück.
            snap(&annotations)
            for i in undoStack.indices { snap(&undoStack[i].annotations) }
            for i in redoStack.indices { snap(&redoStack[i].annotations) }
            dirty = true
        }
        lateSnaps.removeAll()
    }

    /// Klick auf Text, bevor er erkannt ist: Balken über Zeile bzw. Wort, sobald feststeht, was dort steht.
    func censorTextWhenRecognized(at p: CGPoint, word: Bool) {
        let job = begin("Text wird erkannt …")
        Task {
            await waitForText()
            defer { end(job) }
            guard let target = textTarget(at: p, word: word) else {
                missedText()
                return
            }
            checkpoint()
            var a = makeAnnotation(kind: .redact, at: target.origin)
            a.end = CGPoint(x: target.maxX, y: target.maxY)
            annotations.append(a)
            selectedID = a.id
            Telemetry.count(.censorSmart)
        }
    }

    /// Klick mit „Zensieren“ ins Leere: sagen, warum kein Balken erscheint.
    func missedText() {
        if textFailed {
            showToast("Text nicht lesbar – Balken bitte ziehen", symbol: "exclamationmark.triangle.fill")
        } else {
            showToast("Hier steht kein Text")
        }
    }

    /// Wortgenaue Zensur: Jedes Wort, das der Balken in der Höhe deutlich trifft, wird ganz bedeckt —
    /// auch wenn nur ein Teil davon überzogen wurde (lange Schlüssel sind oft ein einziges „Wort“).
    func snappedRedaction(_ r: CGRect) -> CGRect {
        let pad = 2 * scale
        var out = r
        for line in textLines where line.rect.intersects(r) {
            for w in line.words.map(\.rect) {
                let i = w.intersection(r)
                guard !i.isNull else { continue }
                if i.height >= w.height * 0.35, i.width >= min(w.width * 0.15, 4 * scale) {
                    out = out.union(w.insetBy(dx: -pad, dy: -pad))
                }
            }
        }
        return out.intersection(fullRect)
    }

    /// Klick auf Text: ganze Zeile (oder mit `word` nur das Wort darunter).
    func textTarget(at p: CGPoint, word: Bool) -> CGRect? {
        let pad = 3 * scale
        guard let line = textLines.first(where: { $0.rect.insetBy(dx: -pad, dy: -pad).contains(p) }) else { return nil }
        if word, let w = line.words.first(where: { $0.rect.insetBy(dx: -pad, dy: -pad).contains(p) }) {
            return w.rect.insetBy(dx: -pad, dy: -pad).intersection(fullRect)
        }
        return line.rect.insetBy(dx: -pad, dy: -pad * 0.7).intersection(fullRect)
    }

    /// „Text kopieren“: Texterkennung auf dem fertigen Bild mit Zuschnitt und Zensur, wie auf der Karte. Was
    /// verdeckt oder weggeschnitten ist, kann so nie mitkommen — auch kein knapp angeschnittenes Wort.
    func renderedText() async throws -> String {
        let promise = fullResolutionPromise()
        guard let image = await promise.imageValue() else { return "" }
        return try await Task.detached(priority: .userInitiated) { try TextLayout.text(of: image) }.value
    }

    var fullRect: CGRect { CGRect(x: 0, y: 0, width: base.width, height: base.height) }
    var document: ImageDocument { ImageDocument(annotations: annotations, crop: crop, frame: frame) }

    func setFrame(_ style: FrameStyle?) {
        guard style != frame else { return }
        checkpoint()
        frame = style
        if let style { UserDefaults.knips.set(try? JSONEncoder().encode(style), forKey: "lastFrameStyle") }
    }

    /// Zuletzt benutzter Rahmen als Vorschlag.
    static var lastFrameStyle: FrameStyle {
        (UserDefaults.knips.data(forKey: "lastFrameStyle")).flatMap { try? JSONDecoder().decode(FrameStyle.self, from: $0) } ?? FrameStyle()
    }
    var selected: Annotation? { annotations.first { $0.id == selectedID } }

    // MARK: Undo

    func checkpoint() {
        beforeCheckpoint = (redoStack, dirty)
        undoStack.append(current)
        if undoStack.count > 300 { undoStack.removeFirst() }
        redoStack.removeAll()
        dirty = true
        refreshUndoState()
    }

    /// Verwirft den letzten Checkpoint, wenn die Aktion doch nichts verändert hat (z. B. Klick ohne Ziehen) — samt
    /// „Wiederholen“ und „ungespeichert“ von davor, als hätte es den Klick nicht gegeben.
    func dropCheckpoint() {
        _ = undoStack.popLast()
        if let before = beforeCheckpoint {
            redoStack = before.redo
            dirty = before.dirty
        }
        beforeCheckpoint = nil
        refreshUndoState()
    }

    /// Am Ende einer Geste: Hat sie nichts verändert (Klick auf einen Griff ohne Ziehen, leerer Text), den
    /// Checkpoint wieder verwerfen. Sonst täte das erste ⌘Z danach scheinbar nichts.
    func settleCheckpoint() {
        if let last = undoStack.last, last == current { dropCheckpoint() }
    }

    func undo() {
        // Schritte, die nichts verändert haben, überspringen — ⌘Z tut immer etwas Sichtbares.
        while let last = undoStack.last, last == current { undoStack.removeLast() }
        guard let snap = undoStack.popLast() else { refreshUndoState(); return }
        beforeCheckpoint = nil
        redoStack.append(current)
        annotations = snap.annotations
        crop = snap.crop
        frame = snap.frame
        if let id = selectedID, !annotations.contains(where: { $0.id == id }) { selectedID = nil }
        dirty = true
        refreshUndoState()
    }

    func redo() {
        guard let snap = redoStack.popLast() else { return }
        beforeCheckpoint = nil
        undoStack.append(current)
        annotations = snap.annotations
        crop = snap.crop
        frame = snap.frame
        dirty = true
        refreshUndoState()
    }

    private func refreshUndoState() {
        canUndo = !undoStack.isEmpty
        canRedo = !redoStack.isEmpty
    }

    // MARK: Anmerkungen

    func makeAnnotation(kind: AnnotationKind, at p: CGPoint) -> Annotation {
        var a = Annotation(kind: kind, start: p, end: p, color: color, size: size)
        switch kind {
        case .redact: a.redactStyle = redactStyle
        case .highlight: if color == .red { a.color = .yellow }
        case .counter: a.number = nextCounterNumber()
        case .rectangle, .ellipse: a.filled = filled
        default: break
        }
        return a
    }

    func nextCounterNumber() -> Int {
        (annotations.filter { $0.kind == .counter }.map(\.number).max() ?? 0) + 1
    }

    func update(_ id: UUID, _ change: (inout Annotation) -> Void) {
        guard let i = annotations.firstIndex(where: { $0.id == id }) else { return }
        change(&annotations[i])
        dirty = true
    }

    func remove(_ id: UUID) {
        annotations.removeAll { $0.id == id }
        if selectedID == id { selectedID = nil }
        dirty = true
    }

    func deleteSelection() {
        guard let id = selectedID else { return }
        checkpoint()
        remove(id)
    }

    // MARK: Stil (wirkt auch auf die Auswahl)

    func setColor(_ c: RGBA) {
        color = c
        if let data = try? JSONEncoder().encode(c) { UserDefaults.knips.set(data, forKey: "editorColor") }
        guard let sel = selected, sel.kind != .redact, sel.color != c else { return }
        checkpoint()
        update(sel.id) { $0.color = c }
    }

    func setSize(_ s: StrokeSize) {
        size = s
        UserDefaults.knips.set(s.rawValue, forKey: "editorSize")
        guard let sel = selected, sel.kind != .redact, sel.kind != .highlight, sel.size != s else { return }
        checkpoint()
        update(sel.id) { $0.size = s }
    }

    func setRedactStyle(_ style: RedactStyle) {
        redactStyle = style
        AppSettings.shared.redactStyle = style
        guard let sel = selected, sel.kind == .redact, sel.redactStyle != style else { return }
        checkpoint()
        update(sel.id) { $0.redactStyle = style }
    }

    func setFilled(_ value: Bool) {
        filled = value
        guard let sel = selected, sel.kind == .rectangle || sel.kind == .ellipse, sel.filled != value else { return }
        checkpoint()
        update(sel.id) { $0.filled = value }
    }

    // MARK: Zuschneiden

    func applyCrop() {
        guard let draft = cropDraft?.integral.intersection(fullRect), draft.width >= 4, draft.height >= 4 else {
            tool = toolBeforeCrop
            return
        }
        let newCrop: CGRect? = draft == fullRect ? nil : draft
        if newCrop != crop {
            checkpoint()
            crop = newCrop
        }
        tool = toolBeforeCrop
    }

    func cancelCrop() { tool = toolBeforeCrop }

    func startCrop() {
        if tool != .crop { toolBeforeCrop = tool == .crop ? .arrow : tool }
        tool = .crop
    }

    func resetCrop() { cropDraft = fullRect }

    // MARK: Auto-Zensur

    func autoRedact() {
        guard busy == nil else { return }
        Telemetry.count(.censorAuto)
        let job = begin("Suche nach sensiblen Daten …")
        let image = base
        let style = redactStyle
        let scale = scale
        let kinds = AppSettings.shared.autoRedactKinds
        Task {
            let result = await Task { try await SensitiveDetector.detect(in: image, kinds: kinds) }.result
            // Erst wenn die Balken im Bild sind: Darauf warten Kopieren, Speichern und Schließen.
            defer { end(job) }
            guard case .success(let findings) = result else {
                // „Nichts Sensibles gefunden“ wäre hier falsch und gefährlich.
                failures += 1
                showToast("Text nicht lesbar — bitte von Hand zensieren", symbol: "exclamationmark.triangle.fill")
                return
            }
            let existing = annotations.filter { $0.kind == .redact }.map(\.rect)
            let fresh = findings.filter { f in !existing.contains { $0.intersection(f.rect).area > f.rect.area * 0.6 } }
            guard !fresh.isEmpty else {
                showToast(findings.isEmpty ? "Nichts Sensibles gefunden" : "Schon alles zensiert")
                return
            }
            checkpoint()
            for f in fresh {
                let r = f.rect.insetBy(dx: -3 * scale, dy: -2 * scale).intersection(fullRect)
                var a = Annotation(kind: .redact, start: r.origin, end: CGPoint(x: r.maxX, y: r.maxY))
                a.redactStyle = style
                a.auto = true
                annotations.append(a)
            }
            let kinds = Set(fresh.map(\.kind.title)).sorted().joined(separator: ", ")
            showToast("\(fresh.count) Stelle\(fresh.count == 1 ? "" : "n") zensiert · \(kinds)")
        }
    }

    func showToast(_ text: String, symbol: String = "checkmark.circle.fill") {
        toastSymbol = symbol
        toast = text
        toastWork?.cancel()
        let work = DispatchWorkItem { [weak self] in self?.toast = nil }
        toastWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.6, execute: work)
    }

    func rendered() -> CGImage? {
        Renderer.render(base: base, document: document, scale: scale, effects: effects)
    }

    /// Rendern + Verkleinern + Kodieren im Hintergrund (Verpixeln eines 4K-Bilds kostet sonst ~120 ms
    /// im Hauptthread). Das Format folgt der vorhandenen Datei, damit Endung und Inhalt zusammenpassen.
    func renderPromise() -> ImagePromise {
        let base = base, doc = document, scale = scale, effects = effects
        let format = ImageFormat(fileExtension: item.fileURL.pathExtension) ?? AppSettings.shared.imageFormat
        return AppSettings.shared.outputPromise(sourceScale: scale, format: format) {
            Renderer.render(base: base, document: doc, scale: scale, effects: effects)
        }
    }

    /// Volle Auflösung, z. B. zum Anpinnen.
    func fullResolutionPromise() -> ImagePromise {
        let base = base, doc = document, scale = scale, effects = effects
        return ImagePromise(format: .png) { Renderer.render(base: base, document: doc, scale: scale, effects: effects) }
    }

    /// Erwarteter Faktor der Ausgabe; das Format folgt der vorhandenen Datei (wie `renderPromise`).
    var outputFactor: CGFloat {
        AppSettings.shared.outputFactor(sourceScale: scale, format: ImageFormat(fileExtension: item.fileURL.pathExtension))
    }

    var outputSize: CGSize {
        var s = (crop ?? fullRect).integral.intersection(fullRect).size
        if let frame {
            s.width += 2 * CGFloat(frame.padding) * scale
            s.height += 2 * CGFloat(frame.padding) * scale
        }
        return CGSize(width: (s.width * outputFactor).rounded(), height: (s.height * outputFactor).rounded())
    }
}

extension CGRect {
    var area: CGFloat { isNull ? 0 : width * height }
}
