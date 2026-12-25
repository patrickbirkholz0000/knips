// Port von Editor/EditorModel.swift: Zustand des Bild-Editors (Anmerkungen, Zuschnitt, Rahmen, Undo, Zoom).
import { useSyncExternalStore } from "react";
import { api } from "../shared/ipc";
import type { Annotation, AnnotationKind, EditorSession, EditorTool, FrameStyle, ImageDocument, Point, Rect, RedactStyle, Rgba, Settings, StrokeSize, TextLine } from "../shared/types";
import { area, contains, insetBy, integral, intersection, intersects, maxX, maxY, rectEq, union } from "./geometry";
import { COLORS, DEFAULT_FRAME, EffectsCache, imageSize, sameColor, type BaseImage } from "./renderer";

export const TOOLS: EditorTool[] = ["select", "arrow", "rectangle", "ellipse", "line", "text", "counter", "highlight", "redact", "crop"];
export const TOOL_TITLE: Record<EditorTool, string> = {
  select: "Auswählen", arrow: "Pfeil", rectangle: "Rechteck", ellipse: "Ellipse", line: "Linie", text: "Text",
  counter: "Nummerierung", highlight: "Markieren", redact: "Zensieren", crop: "Zuschneiden",
};
export const TOOL_KEY: Record<EditorTool, string> = {
  select: "v", arrow: "a", rectangle: "r", ellipse: "o", line: "l", text: "t", counter: "n", highlight: "h", redact: "x", crop: "c",
};
export const TOOL_KIND: Partial<Record<EditorTool, AnnotationKind>> = {
  arrow: "arrow", rectangle: "rectangle", ellipse: "ellipse", line: "line", text: "text", counter: "counter", highlight: "highlight", redact: "redact",
};
export const REDACT_STYLES: RedactStyle[] = ["pixelate", "blur", "solid"];
export const REDACT_TITLE: Record<RedactStyle, string> = { pixelate: "Verpixeln", blur: "Unschärfe", solid: "Balken" };
const KIND_TITLE: Record<string, string> = { email: "E-Mail", iban: "IBAN", phone: "Telefon", card: "Karte", secret: "Schlüssel", ip: "IP" };

interface Snapshot {
  annotations: Annotation[];
  crop: Rect | null;
  frame: FrameStyle | null;
}

const sameSnapshot = (a: Snapshot, b: Snapshot) => JSON.stringify(a) === JSON.stringify(b);

export const newId = () => (crypto.randomUUID ? crypto.randomUUID() : `${Date.now()}-${Math.random().toString(16).slice(2)}`);

export class EditorModel {
  readonly item;
  readonly scale: number;
  readonly effects: EffectsCache;
  readonly width: number;
  readonly height: number;

  annotations: Annotation[];
  crop: Rect | null;
  cropDraft: Rect | null = null;
  frame: FrameStyle | null;
  private _tool: EditorTool;
  color: Rgba;
  size: StrokeSize;
  redactStyle: RedactStyle;
  filled = false;
  selectedID: string | null = null;
  dirty = false;
  /**
   * Was gerade läuft (Auto-Zensur, Klick auf noch nicht erkannten Text). Kopieren, Speichern und Schließen warten
   * darauf (`waitUntilCensored`), sonst ginge das Bild ohne die Zensur hinaus.
   */
  busy: string | null = null;
  /** Was danach noch kommt, wenn schon „Fertig“ oder „Kopieren“ gedrückt ist, z. B. „wird danach kopiert“. */
  busyNote: string | null = null;
  toast: string | null = null;
  /** Der Hinweis meldet ein Problem (Warnzeichen statt Haken). */
  toastWarn = false;
  canUndo = false;
  canRedo = false;
  /** Zoom in Ansichtspunkten pro Bildpixel; null = einpassen. */
  zoom: number | null = null;
  zoomCenter: Point = { x: 0, y: 0 };
  /** Anzeige: 100 % = so groß wie auf dem Bildschirm. */
  zoomPercent = 100;
  /** Wird vom Canvas gesetzt, wenn Texteingabe läuft (für Fertig/Kopieren). */
  commitPendingEdits: () => void = () => {};

  /** Erkannte Textzeilen des Originals (im Hintergrund beim Öffnen) — für die schlauen Balken. */
  textLines: TextLine[] = [];
  textReady = false;
  /** Die Texterkennung lief nicht (kein Sprachpaket, Fehler): Klicks auf Text können nichts finden. */
  textFailed = false;
  private textWaiters: (() => void)[] = [];
  /** Balken, die gezogen wurden, bevor der Text erkannt war — sie werden danach noch an die Wörter angepasst. */
  private lateSnaps = new Map<string, Rect>();
  private jobs: { id: number; text: string }[] = [];
  private nextJob = 1;
  /** Wie oft die Auto-Zensur nicht zu Ende kam (Texterkennung gescheitert). */
  private failures = 0;
  private idleWaiters: (() => void)[] = [];

  private undoStack: Snapshot[] = [];
  private redoStack: Snapshot[] = [];
  /** Stand vor dem letzten Checkpoint (oberster Eintrag von `undoStack`) — kommt zurück, wenn die Aktion nichts verändert hat. */
  private beforeCheckpoint: { redo: Snapshot[]; dirty: boolean } | null = null;
  private toastTimer: ReturnType<typeof setTimeout> | null = null;
  private toolBeforeCrop: EditorTool = "arrow";
  lastFrame: FrameStyle;
  settings: Settings;

  private listeners = new Set<() => void>();
  version = 0;

  constructor(session: EditorSession, readonly base: BaseImage, settings: Settings) {
    this.item = session.item;
    this.settings = settings;
    this.scale = Math.max(1, session.scale || session.item.scale);
    this.effects = new EffectsCache(base, this.scale);
    const s = imageSize(base);
    this.width = s.w;
    this.height = s.h;
    this.annotations = session.document.annotations.map((a) => ({ ...a }));
    this.crop = session.document.crop;
    this.frame = session.document.frame;
    const p = settings.editor;
    this._tool = session.initialTool && session.initialTool !== "crop" ? session.initialTool : p.tool && p.tool !== "crop" ? p.tool : "redact";
    this.color = p.color ?? COLORS.red;
    this.size = p.size ?? "medium";
    this.redactStyle = settings.redactStyle;
    this.lastFrame = p.lastFrameStyle ?? DEFAULT_FRAME;
    api.editorTextLines(this.item.id)
      .then((l) => this.didRecognize(l ?? [], false))
      .catch(() => this.didRecognize([], true));
  }

  // ---- Abo
  subscribe = (fn: () => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };
  getVersion = () => this.version;
  notify() {
    this.version++;
    this.listeners.forEach((f) => f());
  }

  // ---- Text
  private didRecognize(lines: TextLine[], failed: boolean) {
    this.textLines = lines;
    this.textFailed = failed;
    this.textReady = true;
    this.snapLateBars();
    const waiting = this.textWaiters;
    this.textWaiters = [];
    waiting.forEach((f) => f());
    this.notify();
  }
  waitForText(): Promise<void> {
    return this.textReady ? Promise.resolve() : new Promise((r) => this.textWaiters.push(r));
  }

  // ---- Laufende Zensur
  private begin(text: string): number {
    const id = this.nextJob++;
    this.jobs.push({ id, text });
    this.busy = text;
    this.notify();
    return id;
  }
  private end(id: number) {
    this.jobs = this.jobs.filter((j) => j.id !== id);
    this.busy = this.jobs.at(-1)?.text ?? null;
    if (this.jobs.length === 0) {
      const waiting = this.idleWaiters;
      this.idleWaiters = [];
      waiting.forEach((f) => f());
    }
    this.notify();
  }
  /** Fehlt noch Zensur, die schon angestoßen ist? Dann ist das Bild nicht fertig. */
  get isCensoring(): boolean {
    return this.jobs.length > 0 || (!this.textReady && this.lateSnaps.size > 0);
  }
  /**
   * Wartet, bis angestoßene Zensur im Bild ist: Auto-Zensur, Klicks auf Text, das Anpassen gezogener Balken.
   * `false`, wenn die Auto-Zensur dabei gescheitert ist — das Bild ist dann noch unzensiert.
   */
  async waitUntilCensored(): Promise<boolean> {
    const before = this.failures;
    while (this.isCensoring) {
      if (this.jobs.length === 0) {
        const job = this.begin("Text wird erkannt …");
        await this.waitForText();
        this.end(job);
      } else await new Promise<void>((r) => this.idleWaiters.push(r));
    }
    return this.failures === before;
  }
  setBusyNote(note: string | null) {
    this.busyNote = note;
    this.notify();
  }

  /** Ein Balken wurde gezogen, bevor der Text erkannt war: danach an die Wörter anpassen, wie sonst beim Ziehen. */
  snapWhenRecognized(id: string) {
    const a = this.annotations.find((x) => x.id === id);
    if (this.textReady || a?.kind !== "redact") return;
    this.lateSnaps.set(id, annotationRect(a));
  }
  private snapLateBars() {
    for (const [id, drawn] of this.lateSnaps) {
      const untouched = (a: Annotation) => a.id === id && rectEq(annotationRect(a), drawn);
      // Seitdem verschoben, vergrößert oder gelöscht: So bleibt es.
      if (!this.annotations.some(untouched)) continue;
      const r = this.snappedRedaction(drawn);
      if (rectEq(r, drawn)) continue;
      const snap = (list: Annotation[]) => {
        const a = list.find(untouched);
        if (!a) return;
        a.start = { x: r.x, y: r.y };
        a.end = { x: maxX(r), y: maxY(r) };
      };
      // Auch in den Schritten von „Widerrufen“: Strg+Z holte sonst den knapperen Balken zurück.
      snap(this.annotations);
      this.undoStack.forEach((s) => snap(s.annotations));
      this.redoStack.forEach((s) => snap(s.annotations));
      this.dirty = true;
    }
    this.lateSnaps.clear();
  }

  /** Klick auf Text, bevor er erkannt ist: Balken über Zeile bzw. Wort, sobald feststeht, was dort steht. */
  async censorTextWhenRecognized(p: Point, word: boolean) {
    const job = this.begin("Text wird erkannt …");
    await this.waitForText();
    const target = this.textTarget(p, word);
    if (target) {
      this.checkpoint();
      const a = this.makeAnnotation("redact", { x: target.x, y: target.y });
      a.end = { x: maxX(target), y: maxY(target) };
      this.annotations.push(a);
      this.selectedID = a.id;
      void api.telemetryCount("censor_smart");
    } else this.missedText();
    this.end(job);
  }
  /** Klick mit „Zensieren“ ins Leere: sagen, warum kein Balken erscheint. */
  missedText() {
    if (this.textFailed) this.showToast("Text nicht lesbar – Balken bitte ziehen", true);
    else this.showToast("Hier steht kein Text", true);
  }

  /** Wortgenaue Zensur: Jedes Wort, das der Balken in der Höhe deutlich trifft, wird ganz bedeckt. */
  snappedRedaction(r: Rect): Rect {
    const pad = 2 * this.scale;
    let out = r;
    for (const line of this.textLines) {
      if (!intersects(line.rect, r)) continue;
      for (const { rect: w } of line.words) {
        const i = intersection(w, r);
        if (!i) continue;
        if (i.height >= w.height * 0.35 && i.width >= Math.min(w.width * 0.15, 4 * this.scale)) out = union(out, insetBy(w, -pad, -pad));
      }
    }
    return intersection(out, this.fullRect) ?? out;
  }

  /** Klick auf Text: ganze Zeile (oder mit `word` nur das Wort darunter). */
  textTarget(p: Point, word: boolean): Rect | null {
    const pad = 3 * this.scale;
    const line = this.textLines.find((l) => contains(insetBy(l.rect, -pad, -pad), p));
    if (!line) return null;
    if (word) {
      const w = line.words.find((w) => contains(insetBy(w.rect, -pad, -pad), p));
      if (w) return intersection(insetBy(w.rect, -pad, -pad), this.fullRect);
    }
    return intersection(insetBy(line.rect, -pad, -pad * 0.7), this.fullRect);
  }

  get fullRect(): Rect {
    return { x: 0, y: 0, width: this.width, height: this.height };
  }
  get document(): ImageDocument {
    return { version: 1, annotations: this.annotations, crop: this.crop, frame: this.frame };
  }
  get selected(): Annotation | undefined {
    return this.annotations.find((a) => a.id === this.selectedID);
  }

  // ---- Werkzeug
  get tool() {
    return this._tool;
  }
  set tool(t: EditorTool) {
    const old = this._tool;
    if (t === old) return;
    this._tool = t;
    if (t === "crop" || old === "crop") this.zoom = null;
    if (t === "crop") {
      this.cropDraft = this.crop ?? this.fullRect;
      this.selectedID = null;
    } else if (old === "crop") this.cropDraft = null;
    if (t !== "crop") void api.setEditorPrefs({ tool: t });
    this.notify();
  }

  // ---- Undo
  checkpoint() {
    this.beforeCheckpoint = { redo: this.redoStack, dirty: this.dirty };
    this.undoStack.push(this.snap());
    if (this.undoStack.length > 300) this.undoStack.shift();
    this.redoStack = [];
    this.dirty = true;
    this.refreshUndo();
  }
  /**
   * Verwirft den letzten Checkpoint, wenn die Aktion doch nichts verändert hat (Klick ohne Ziehen) — samt
   * „Wiederholen“ und „ungespeichert“ von davor, als hätte es den Klick nicht gegeben.
   */
  dropCheckpoint() {
    this.undoStack.pop();
    if (this.beforeCheckpoint) {
      this.redoStack = this.beforeCheckpoint.redo;
      this.dirty = this.beforeCheckpoint.dirty;
    }
    this.beforeCheckpoint = null;
    this.refreshUndo();
  }
  /**
   * Am Ende einer Geste: Hat sie nichts verändert (Klick auf einen Griff ohne Ziehen, leerer Text), den Checkpoint
   * wieder verwerfen. Sonst täte das erste Strg+Z danach scheinbar nichts.
   */
  settleCheckpoint() {
    const last = this.undoStack.at(-1);
    if (last && sameSnapshot(last, this.snap())) this.dropCheckpoint();
  }
  private snap(): Snapshot {
    return { annotations: this.annotations.map((a) => ({ ...a })), crop: this.crop, frame: this.frame };
  }
  undo() {
    const now = this.snap();
    // Schritte, die nichts verändert haben, überspringen — Strg+Z tut immer etwas Sichtbares.
    while (this.undoStack.length > 0 && sameSnapshot(this.undoStack.at(-1)!, now)) this.undoStack.pop();
    const s = this.undoStack.pop();
    if (!s) {
      this.refreshUndo();
      return;
    }
    this.beforeCheckpoint = null;
    this.redoStack.push(now);
    this.restore(s);
  }
  redo() {
    const s = this.redoStack.pop();
    if (!s) return;
    this.beforeCheckpoint = null;
    this.undoStack.push(this.snap());
    this.restore(s);
  }
  private restore(s: Snapshot) {
    this.annotations = s.annotations;
    this.crop = s.crop;
    this.frame = s.frame;
    if (this.selectedID && !this.annotations.some((a) => a.id === this.selectedID)) this.selectedID = null;
    this.dirty = true;
    this.refreshUndo();
  }
  private refreshUndo() {
    this.canUndo = this.undoStack.length > 0;
    this.canRedo = this.redoStack.length > 0;
    this.notify();
  }

  // ---- Anmerkungen
  makeAnnotation(kind: AnnotationKind, p: Point): Annotation {
    const a: Annotation = {
      id: newId(), kind, start: { ...p }, end: { ...p }, color: this.color, size: this.size, filled: false,
      text: "", number: 1, redactStyle: "pixelate", auto: false,
    };
    if (kind === "redact") a.redactStyle = this.redactStyle;
    else if (kind === "highlight") {
      if (sameColor(this.color, COLORS.red)) a.color = COLORS.yellow;
    } else if (kind === "counter") a.number = this.nextCounterNumber();
    else if (kind === "rectangle" || kind === "ellipse") a.filled = this.filled;
    return a;
  }
  nextCounterNumber() {
    return Math.max(0, ...this.annotations.filter((a) => a.kind === "counter").map((a) => a.number)) + 1;
  }
  update(id: string, change: (a: Annotation) => void) {
    const a = this.annotations.find((x) => x.id === id);
    if (!a) return;
    change(a);
    this.dirty = true;
    this.notify();
  }
  add(a: Annotation) {
    this.annotations.push(a);
    this.dirty = true;
    this.notify();
  }
  remove(id: string) {
    this.annotations = this.annotations.filter((a) => a.id !== id);
    if (this.selectedID === id) this.selectedID = null;
    this.dirty = true;
    this.notify();
  }
  select(id: string | null) {
    this.selectedID = id;
    this.notify();
  }
  deleteSelection() {
    if (!this.selectedID) return;
    this.checkpoint();
    this.remove(this.selectedID);
  }

  // ---- Stil (wirkt auch auf die Auswahl)
  setColor(c: Rgba) {
    this.color = c;
    void api.setEditorPrefs({ color: c });
    const sel = this.selected;
    if (sel && sel.kind !== "redact" && !sameColor(sel.color, c)) {
      this.checkpoint();
      this.update(sel.id, (a) => (a.color = c));
    }
    this.notify();
  }
  setSize(s: StrokeSize) {
    this.size = s;
    void api.setEditorPrefs({ size: s });
    const sel = this.selected;
    if (sel && sel.kind !== "redact" && sel.kind !== "highlight" && sel.size !== s) {
      this.checkpoint();
      this.update(sel.id, (a) => (a.size = s));
    }
    this.notify();
  }
  setRedactStyle(style: RedactStyle) {
    this.redactStyle = style;
    void api.setSettings({ redactStyle: style });
    const sel = this.selected;
    if (sel?.kind === "redact" && sel.redactStyle !== style) {
      this.checkpoint();
      this.update(sel.id, (a) => (a.redactStyle = style));
    }
    this.notify();
  }
  setFilled(v: boolean) {
    this.filled = v;
    const sel = this.selected;
    if (sel && (sel.kind === "rectangle" || sel.kind === "ellipse") && sel.filled !== v) {
      this.checkpoint();
      this.update(sel.id, (a) => (a.filled = v));
    }
    this.notify();
  }
  setFrame(style: FrameStyle | null) {
    if (JSON.stringify(style) === JSON.stringify(this.frame)) return;
    this.checkpoint();
    this.frame = style;
    if (style) {
      this.lastFrame = style;
      void api.setEditorPrefs({ lastFrameStyle: style });
    }
    this.notify();
  }

  // ---- Zuschneiden
  applyCrop() {
    const d = this.cropDraft ? intersection(integral(this.cropDraft), this.fullRect) : null;
    if (!d || d.width < 4 || d.height < 4) {
      this.tool = this.toolBeforeCrop;
      return;
    }
    const full = rectEq(d, this.fullRect);
    const next = full ? null : d;
    if (!rectEq(next, this.crop)) {
      this.checkpoint();
      this.crop = next;
    }
    this.tool = this.toolBeforeCrop;
  }
  cancelCrop() {
    this.tool = this.toolBeforeCrop;
  }
  startCrop() {
    if (this._tool !== "crop") this.toolBeforeCrop = this._tool;
    this.tool = "crop";
  }
  resetCrop() {
    this.cropDraft = this.fullRect;
    this.notify();
  }

  // ---- Auto-Zensur
  async autoRedact() {
    if (this.busy) return;
    const job = this.begin("Suche nach sensiblen Daten …");
    try {
      this.applyFindings((await api.editorDetect(this.item.id, this.settings.autoRedactKinds)) ?? []);
    } catch {
      // „Nichts Sensibles gefunden“ wäre hier falsch und gefährlich.
      this.failures++;
      this.showToast("Text nicht lesbar – bitte von Hand zensieren", true);
    }
    // Erst wenn die Balken im Bild sind: Darauf warten Kopieren, Speichern und Schließen.
    this.end(job);
  }
  private applyFindings(findings: Awaited<ReturnType<typeof api.editorDetect>>) {
    const existing = this.annotations.filter((a) => a.kind === "redact").map(annotationRect);
    const fresh = findings.filter((f) => !existing.some((e) => area(intersection(e, f.rect)) > area(f.rect) * 0.6));
    if (fresh.length === 0) {
      this.showToast(findings.length === 0 ? "Nichts Sensibles gefunden" : "Schon alles zensiert");
      return;
    }
    this.checkpoint();
    for (const f of fresh) {
      const r = intersection(insetBy(f.rect, -3 * this.scale, -2 * this.scale), this.fullRect) ?? f.rect;
      const a = this.makeAnnotation("redact", { x: r.x, y: r.y });
      a.end = { x: maxX(r), y: maxY(r) };
      a.redactStyle = this.redactStyle;
      a.auto = true;
      this.annotations.push(a);
    }
    const kinds = [...new Set(fresh.map((f) => KIND_TITLE[f.kind] ?? f.kind))].sort().join(", ");
    this.showToast(`${fresh.length} Stelle${fresh.length === 1 ? "" : "n"} zensiert · ${kinds}`);
  }

  showToast(text: string, warn = false) {
    this.toast = text;
    this.toastWarn = warn;
    if (this.toastTimer) clearTimeout(this.toastTimer);
    this.toastTimer = setTimeout(() => {
      this.toast = null;
      this.notify();
    }, 2600);
    this.notify();
  }
}

function annotationRect(a: { start: Point; end: Point }): Rect {
  return { x: Math.min(a.start.x, a.end.x), y: Math.min(a.start.y, a.end.y), width: Math.abs(a.end.x - a.start.x), height: Math.abs(a.end.y - a.start.y) };
}

/** React: bei jeder Änderung des Modells neu rendern. */
export function useModel(m: EditorModel) {
  useSyncExternalStore(m.subscribe, m.getVersion);
  return m;
}
