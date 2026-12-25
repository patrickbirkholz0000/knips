import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { getCurrentWindow, LogicalPosition, LogicalSize } from "@tauri-apps/api/window";
import { Copy, X } from "lucide-react";
import { api, fileUrl, inTauri } from "../shared/ipc";
import type { PinInfo } from "../shared/types";
import "./pin.css";
import "./mock";

const MIN_WIDTH = 60;
/** Größer als das Zehnfache wird ein Bild nicht gezogen: Der Speicher für die Fensterfläche wächst quadratisch. */
const MAX_FACTOR = 10;
/** Abstand der Pille zum Bildrand (`PinView.controlsInset` auf dem Mac). */
const INSET = 8;

export default function Pin({ params }: { params: string[]; query: URLSearchParams }) {
  const n = Number(params[0] ?? 0);
  const [info, setInfo] = useState<PinInfo | null>(null);
  const [size, setSize] = useState({ w: window.innerWidth, h: window.innerHeight });
  const [fits, setFits] = useState(true);
  const controls = useRef<HTMLDivElement>(null);
  /** Aufgelaufenes Mausrad: schnelle Schritte zählen zusammen, solange das Fenster noch dem letzten folgt. */
  const wheel = useRef({ factor: 1, busy: false });

  useEffect(() => {
    api.pinInfo(n).then((i) => i && setInfo(i));
  }, [n]);

  const close = () => (inTauri ? getCurrentWindow().close() : undefined);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.repeat) return;
      if (e.key === "Escape") close();
      else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c") api.pinCopy(n);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [n]);

  const ratio = info ? info.pixelHeight / Math.max(info.pixelWidth, 1) : 1;
  /** Breite in der Größe, in der das Bild gemeint ist. */
  const natural = info ? Math.max(1, info.pixelWidth / info.scale) : 1;

  useEffect(() => {
    let settle = 0;
    const onResize = () => {
      setSize({ w: window.innerWidth, h: window.innerHeight });
      // Am Rand gezogen: Danach rastet die Höhe wieder auf das Seitenverhältnis des Bildes ein.
      window.clearTimeout(settle);
      if (!info || !inTauri) return;
      settle = window.setTimeout(() => {
        const height = window.innerWidth * ratio;
        if (!wheel.current.busy && Math.abs(window.innerHeight - height) > 1.5) void getCurrentWindow().setSize(new LogicalSize(window.innerWidth, height));
      }, 180);
    };
    window.addEventListener("resize", onResize);
    return () => {
      window.clearTimeout(settle);
      window.removeEventListener("resize", onResize);
    };
  }, [info, ratio]);

  // Passt die Pille nicht ins Bild (sehr klein gezogen), bleibt sie weg; Esc und Doppelklick schließen weiter.
  useLayoutEffect(() => {
    const el = controls.current;
    if (el) setFits(el.offsetWidth + 2 * INSET <= size.w && el.offsetHeight + 2 * INSET <= size.h);
  }, [size, info]);

  /** Größe um die Mitte ändern. Lage und Größe kommen jedes Mal frisch vom Fenster: Es kann verschoben worden sein. */
  const zoom = async () => {
    wheel.current.busy = true;
    try {
      const win = getCurrentWindow();
      const pos = (await win.outerPosition()).toLogical(await win.scaleFactor());
      let { x, y } = pos;
      let w = window.innerWidth;
      let h = window.innerHeight;
      while (wheel.current.factor !== 1) {
        const next = Math.min(Math.max(MIN_WIDTH, w * wheel.current.factor), Math.max(MIN_WIDTH, natural * MAX_FACTOR));
        wheel.current.factor = 1;
        x -= (next - w) / 2;
        y -= (next * ratio - h) / 2;
        w = next;
        h = next * ratio;
        await win.setSize(new LogicalSize(w, h));
        await win.setPosition(new LogicalPosition(x, y));
      }
    } finally {
      wheel.current.busy = false;
    }
  };

  const onWheel = (e: React.WheelEvent) => {
    if (!inTauri || !info) return;
    wheel.current.factor *= Math.max(0.2, 1 - e.deltaY * 0.0015);
    if (!wheel.current.busy) void zoom();
  };

  const onMouseDown = (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    if (e.detail === 2) return close();
    if (inTauri) getCurrentWindow().startDragging();
  };

  if (!info) return null;
  const stretched = Math.abs(size.h - size.w * ratio) > 2;
  return (
    <div className="pin" onMouseDown={onMouseDown} onWheel={onWheel}>
      <img className={stretched ? "free" : undefined} src={fileUrl(info.path)} alt="" draggable={false} />
      <div ref={controls} className={"pin-controls" + (fits ? "" : " hidden")} onMouseDown={(e) => e.stopPropagation()}>
        <span className="pin-size">{Math.round((size.w / natural) * 100)} %</span>
        <button className="pin-btn" title="Kopieren (Strg+C)" aria-label="Kopieren" onClick={() => api.pinCopy(n)}>
          <Copy size={12} strokeWidth={2.2} />
        </button>
        <button className="pin-btn" title="Schließen (Esc)" aria-label="Schließen" onClick={close}>
          <X size={13} strokeWidth={2.4} />
        </button>
      </div>
    </div>
  );
}
