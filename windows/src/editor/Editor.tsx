// Bild-Editor (Fenster `#/editor/<itemId>?tool=redact`): Port von EditorWindow.swift, Aussehen nach docs/design.md.
import { useCallback, useEffect, useRef, useState } from "react";
import { CircleAlert, CircleCheck, Minus, Plus } from "lucide-react";
import { api, fileUrl, inTauri, itemTitle } from "../shared/ipc";
import { useBootstrap } from "../shared/hooks";
import { outputFactor, type EditorSession, type EditorTool, type Settings } from "../shared/types";
import { CanvasController } from "./canvas";
import "./controls.css";
import "./editor.css";
import "./mock";
import { EditorModel, TOOL_KIND, useModel } from "./model";
import { render, type BaseImage } from "./renderer";
import { Toolbar, type EditorActions } from "./Toolbar";

/** Was Rust mit dem gerenderten Bild tun soll. */
type Commit = "save" | "copy" | "pin" | "done";

/** Aktionen, die das fertige Bild hinausgeben oder das Fenster schließen — sie warten auf laufende Zensur. */
type Action = Commit | "copyText" | "reveal" | "close";

/** Steht neben „Suche nach sensiblen Daten …“, solange die Aktion darauf wartet. */
const NOTE: Record<Action, string> = {
  save: "wird danach gespeichert",
  reveal: "wird danach gespeichert",
  done: "wird danach gespeichert und geschlossen",
  close: "wird danach gespeichert und geschlossen",
  copy: "wird danach kopiert",
  copyText: "Text wird danach kopiert",
  pin: "wird danach angepinnt",
};

async function loadImage(path: string): Promise<BaseImage> {
  const load = (cors: boolean) =>
    new Promise<HTMLImageElement>((resolve, reject) => {
      const img = new Image();
      if (cors) img.crossOrigin = "anonymous";
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error(`Bild nicht ladbar: ${path}`));
      img.src = fileUrl(path);
    });
  // Ohne CORS-Header des Asset-Protokolls bliebe das Canvas „tainted“; dann geht es nur ohne.
  return load(true).catch(() => load(false));
}

export default function Editor({ params, query }: { params: string[]; query: URLSearchParams }) {
  const id = params[0];
  const boot = useBootstrap();
  const [session, setSession] = useState<EditorSession | null>(null);
  const [base, setBase] = useState<BaseImage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [model, setModel] = useState<EditorModel | null>(null);

  useEffect(() => {
    let alive = true;
    api.editorOpen(id)
      .then(async (s) => {
        if (!s) throw new Error("Aufnahme nicht gefunden");
        const img = await loadImage(s.originalPath);
        if (alive) {
          setSession(s);
          setBase(img);
        }
      })
      .catch((e) => alive && setError(String(e?.message ?? e)));
    return () => {
      alive = false;
    };
  }, [id]);

  useEffect(() => {
    if (!session || !base || !boot || model) return;
    const tool = (session.initialTool ?? (query.get("tool") as EditorTool | null)) || null;
    setModel(new EditorModel({ ...session, initialTool: tool }, base, boot.settings));
  }, [session, base, boot, model, query]);

  if (error) return <div className="kc-root ed-root ed-error">Bild nicht gefunden — {error}</div>;
  if (!model || !boot) return <div className="kc-root ed-root" />;
  return <EditorView model={model} settings={boot.settings} />;
}

function EditorView({ model, settings }: { model: EditorModel; settings: Settings }) {
  useModel(model);
  model.settings = settings;
  const stageRef = useRef<HTMLDivElement>(null);
  const sheetRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const controller = useRef<CanvasController | null>(null);
  const closing = useRef(false);
  const saving = useRef<Promise<unknown>>(Promise.resolve());
  /** Speichern/Kopieren, die noch nicht bei Rust angekommen und beantwortet sind. Solange darf das Fenster nicht zugehen. */
  const inFlight = useRef(0);
  /** Schon angeforderte Aktionen, die auf die laufende Zensur warten. */
  const waiting = useRef<Action[]>([]);
  const item = model.item;

  // Rendern in voller Auflösung → Rust. Ein Auftrag nach dem anderen.
  const send = useCallback(
    <T,>(to: (canvas: HTMLCanvasElement, rgba: Uint8Array) => Promise<T>): Promise<T> => {
      const run = async () => {
        model.commitPendingEdits();
        const doc = model.document;
        await api.editorStage(item.id, doc);
        const canvas = render(model.base, doc, model.scale, model.effects);
        const data = canvas.getContext("2d")!.getImageData(0, 0, canvas.width, canvas.height);
        return to(canvas, new Uint8Array(data.data.buffer));
      };
      inFlight.current += 1;
      const p = saving.current.then(run, run).finally(() => {
        inFlight.current -= 1;
      });
      saving.current = p.catch(() => {});
      return p;
    },
    [model, item.id],
  );
  /** Speichern / kopieren / anpinnen / fertig. */
  const commit = useCallback((action: Commit) => send((c, rgba) => api.editorCommit(item.id, action, c.width, c.height, rgba)), [send, item.id]);

  const closeWindow = useCallback(async () => {
    if (inTauri) {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      await getCurrentWindow().close();
    } else window.close();
  }, []);

  const persist = useCallback(
    async (action: Commit = "save") => {
      const was = model.dirty;
      model.dirty = false;
      try {
        await commit(action);
      } catch (e) {
        // Rust zeigt den Grund in einem Dialog; die Datei im Ablageordner hat noch den alten Stand.
        model.dirty = was;
        model.showToast("Nicht gespeichert – Datei im Ablageordner unverändert", true);
        void api.quitCancel();
        throw e;
      }
    },
    [model, commit],
  );

  const run: Record<Action, () => void> = {
    save: () => {
      if (model.dirty) void persist("save").then(() => model.showToast("Gespeichert"), () => {});
    },
    done: () => {
      // „Fertig“ läuft schon (Doppelklick, gehaltene Taste): nichts weiter.
      if (closing.current) return;
      if (model.dirty) {
        closing.current = true;
        void persist("done").catch(() => (closing.current = false));
      } else if (inFlight.current > 0) {
        // Ein Speichern oder Kopieren ist noch unterwegs — das Bild wird gerade gerendert oder an Rust geschickt.
        // Ginge das Fenster jetzt zu, käme es nie an, und die Datei im Ablageordner bliebe ohne die neuen Zensuren.
        closing.current = true;
        void saving.current.then(() => {
          if (model.dirty) closing.current = false; // gescheitert: offen bleiben
          else return closeWindow();
        });
      } else void closeWindow();
    },
    close: () => void closeWindow(), // speichert bei Änderungen (`onCloseRequested`)
    copy: () => {
      const was = model.dirty;
      model.dirty = false;
      commit("copy").then(
        () => model.showToast("In die Zwischenablage kopiert"),
        (e) => {
          const reason = String(e);
          // „Nicht kopiert“: Die Zwischenablage war belegt, gespeichert ist das Bild trotzdem.
          if (reason.includes("Nicht kopiert")) {
            model.showToast("Nicht kopiert – die Zwischenablage ist gerade belegt", true);
            return;
          }
          model.dirty = was;
          // „Nicht gespeichert“: kopiert ist das Bild trotzdem, nur die Datei ist nicht aktualisiert.
          model.showToast(reason.includes("Nicht gespeichert") ? "Kopiert, aber nicht gespeichert" : "Kopieren fehlgeschlagen", true);
        },
      );
    },
    // Texterkennung auf dem fertigen Bild (Zuschnitt, Zensur, gefüllte Formen), wie auf der Karte: Was verdeckt oder
    // weggeschnitten ist, kommt so nie mit.
    copyText: () => {
      send((c, rgba) => api.editorCopyText(item.id, c.width, c.height, rgba)).then(
        (n) => (n === 0 ? model.showToast("Kein Text gefunden", true) : model.showToast(`Text kopiert · ${n} Zeile${n === 1 ? "" : "n"}`)),
        (e) => model.showToast(String(e).includes("Zwischenablage") ? "Nicht kopiert – die Zwischenablage ist gerade belegt" : "Text nicht lesbar – Texterkennung fehlgeschlagen", true),
      );
    },
    pin: () => void commit("pin").catch(() => model.showToast("Anpinnen fehlgeschlagen", true)),
    reveal: () => {
      // „Im Explorer zeigen“
      const saved = model.dirty ? persist("save").catch(() => {}) : Promise.resolve();
      void saved.then(() => api.itemReveal(item.id));
    },
  };
  const runRef = useRef(run);
  runRef.current = run;

  /**
   * Läuft noch eine Zensur (Auto-Zensur, Klick auf Text), kommt die Aktion erst danach an die Reihe. Sonst gingen die
   * gerade gesuchten Stellen unverdeckt in die Datei oder die Zwischenablage.
   */
  const perform = useCallback(
    (action: Action) => {
      model.commitPendingEdits();
      if (!model.isCensoring) {
        runRef.current[action]();
        return;
      }
      if (waiting.current.includes(action)) return;
      waiting.current = [...waiting.current, action];
      model.setBusyNote(NOTE[action]);
      void model.waitUntilCensored().then((censored) => {
        waiting.current = waiting.current.filter((a) => a !== action);
        if (waiting.current.length === 0) model.setBusyNote(null);
        // Auto-Zensur gescheitert: Das Bild ist noch unzensiert. Wer es so will, drückt noch einmal.
        if (censored) runRef.current[action]();
        else if (action === "close") void api.quitCancel();
      });
    },
    [model],
  );

  const actions: EditorActions = {
    done: () => perform("done"),
    copy: () => perform("copy"),
    copyText: () => perform("copyText"),
    pin: () => perform("pin"),
  };
  // Canvas
  useEffect(() => {
    const c = new CanvasController(canvasRef.current!, stageRef.current!, model, { close: () => perform("close") }, sheetRef.current);
    controller.current = c;
    return () => c.dispose();
  }, [model, perform]);

  // Fenstertitel
  useEffect(() => {
    const title = itemTitle(item);
    document.title = title;
    if (inTauri) void import("@tauri-apps/api/window").then(({ getCurrentWindow }) => getCurrentWindow().setTitle(title));
  }, [item]);

  // Schließen: wie windowShouldClose — bei Änderungen erst speichern.
  useEffect(() => {
    if (!inTauri) return;
    let off: (() => void) | undefined;
    void import("@tauri-apps/api/window").then(async ({ getCurrentWindow }) => {
      const win = getCurrentWindow();
      off = await win.onCloseRequested(async (e) => {
        if (inFlight.current > 0) {
          // Speichern unterwegs: Schließen würde es abbrechen. Abwarten — „Fertig“ schließt danach selbst.
          e.preventDefault();
          if (closing.current) return;
          closing.current = true;
          await saving.current;
          if (!model.dirty) return win.destroy();
          closing.current = false; // gescheitert oder weiter bearbeitet: offen bleiben
          void api.quitCancel();
          return;
        }
        if (closing.current) return;
        model.commitPendingEdits();
        if (model.isCensoring) {
          // Gesuchte Stellen sind noch nicht verdeckt: erst danach speichern und schließen.
          e.preventDefault();
          perform("close");
          return;
        }
        if (!model.dirty) return;
        e.preventDefault();
        closing.current = true;
        try {
          await persist("save");
        } catch {
          closing.current = false;
          return;
        }
        await win.destroy();
      });
    });
    return () => off?.();
  }, [model, persist, perform]);

  // Tastenkürzel mit Strg
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (t?.tagName === "INPUT") return;
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
      const k = e.key.toLowerCase();
      // Gehaltene Taste: Widerrufen/Wiederholen dürfen sich wiederholen, Kopieren, Speichern und „Fertig“ nicht.
      if (e.repeat && k !== "z" && k !== "y") {
        if (k === "c" || k === "s" || k === "w" || k === "enter" || (k === "e" && e.shiftKey)) e.preventDefault();
        return;
      }
      if (k === "z") { e.preventDefault(); e.shiftKey ? model.redo() : model.undo(); }
      else if (k === "y") { e.preventDefault(); model.redo(); }
      else if (k === "c") { e.preventDefault(); perform("copy"); }
      else if (k === "s") { e.preventDefault(); perform("save"); }
      else if (k === "w") { e.preventDefault(); perform("close"); }
      else if (k === "enter") { e.preventDefault(); perform("done"); }
      else if (k === "e" && e.shiftKey) { e.preventDefault(); perform("reveal"); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [model, perform]);

  const c = controller.current;
  // Maße des Ergebnisses (wie `render`: Zuschnitt plus Rahmen), in der Größe der Ausgabe. Das Format folgt der Datei.
  const vp = model.crop ?? model.fullRect;
  const pad = model.frame ? Math.trunc(2 * model.frame.padding * model.scale) : 0;
  const k = outputFactor(settings.exportSize, model.scale, /\.jpe?g$/i.test(item.filePath) ? "jpeg" : "png");
  const outW = Math.round((Math.floor(vp.width) + pad) * k), outH = Math.round((Math.floor(vp.height) + pad) * k);
  const redactHint = (model.selected?.kind ?? TOOL_KIND[model.tool]) === "redact" && model.tool !== "crop";
  return (
    <div className="kc-root ed-root" onContextMenu={(e) => e.preventDefault()}>
      <Toolbar model={model} actions={actions} showAutoRedact={settings.showAutoRedact} />
      <div className="ed-stage" ref={stageRef}>
        <div className="ed-sheet" ref={sheetRef} />
        <canvas ref={canvasRef} />
        <div className="ed-pill-slot">
          {model.busy ? (
            <div className="kc-pill ed-pill" role="status">
              <span className="kc-spin" />
              {model.busyNote ? `${model.busy} · ${model.busyNote}` : model.busy}
            </div>
          ) : model.toast ? (
            <div className="kc-pill ed-pill" key={model.toast} role={model.toastWarn ? "alert" : "status"}>
              {model.toastWarn ? <CircleAlert className="kc-err" size={16} strokeWidth={2} /> : <CircleCheck className="kc-ok" size={16} strokeWidth={2} />}
              {model.toast}
            </div>
          ) : null}
        </div>
      </div>
      <div className="ed-footer">
        <div className="kc-group kc-group--sm ed-zoom">
          <button className="kc-tool step" title="Verkleinern (Strg+−)" onClick={() => c?.zoomOut()}><Minus size={13} strokeWidth={2.4} /></button>
          <button
            className="kc-tool pct"
            title={model.zoom === null ? "Originalgröße (Strg+1)" : "Einpassen (Strg+0) · Leertaste + Ziehen verschiebt"}
            onClick={() => (model.zoom === null ? c?.zoomActualSize() : c?.zoomToFit())}
          >
            {model.zoomPercent} %
          </button>
          <button className="kc-tool step" title="Vergrößern (Strg++) · auch Strg + Mausrad" onClick={() => c?.zoomIn()}><Plus size={13} strokeWidth={2.4} /></button>
        </div>
        {model.zoom === null && <span className="ed-fit">Eingepasst</span>}
        <span className="ed-dot" />
        <span className="kc-mono ed-dims" title={k < 1 ? "Größe beim Speichern (Bildschirmgröße)" : "Größe beim Speichern"}>
          {outW} × {outH}
        </span>
        <div className="ed-spacer" />
        {redactHint && (
          <span
            className="ed-hint"
            title="Klick auf eine Textzeile legt einen Balken darüber, Alt-Klick nur über ein Wort. Beim Ziehen wird der Balken bis zum Wortende erweitert — Alt beim Ziehen schaltet das ab."
          >
            Klick auf Text = Zeile · <kbd className="kc-kbd">Alt</kbd> = Wort
          </span>
        )}
      </div>
    </div>
  );
}
