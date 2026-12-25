// Attrappen für den Video-Editor ohne Tauri (Browser, Screenshots). Video: public/mock/sample.mp4 (14 s, scrollt 40 px/s).
import { api, inTauri, mockEmit, registerMock } from "../shared/ipc";
import { mockItems } from "../shared/mock";
import type { TrackPoint, VideoDocument, VideoRedaction, VideoSession } from "../shared/types";

if (!inTauri) {
  const item = mockItems[1];
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
  // Für `scripts/video-safety.mjs`: was in welcher Reihenfolge aufgerufen wurde.
  const calls: { call: string; document?: VideoDocument }[] = [];
  (window as unknown as { __calls: typeof calls }).__calls = calls;
  let cancelled = false;
  const run = async (id: string, steps = 8) => {
    cancelled = false;
    for (let i = 1; i <= steps; i++) {
      await sleep(120);
      if (cancelled) throw "abgebrochen";
      mockEmit("video-progress", { id, progress: i / steps });
    }
  };

  // Zum Prüfen: `#/video/<id>?fail=media` zeigt den Fehler wie unter Windows N/KN ohne Media Feature Pack,
  // `?fail=save` denselben Fehler beim Speichern (Hinweis-Pille), `?fail=detect` eine gescheiterte Auto-Zensur.
  const MEDIA_HINT =
    "Für Videos braucht Windows das „Media Feature Pack“. Diese Windows-Ausgabe (N/KN) enthält es nicht. " +
    "Installieren unter Einstellungen → Apps → Optionale Features → Feature hinzufügen → „Media Feature Pack“, danach neu starten. " +
    "Screenshots funktionieren auch ohne.";
  registerMock("video_open", (): VideoSession => {
    if (location.hash.includes("fail=media")) throw MEDIA_HINT;
    return {
      item,
      sourcePath: "/mock/sample.mp4",
      scale: 2,
      info: { duration: 14, width: 1400, height: 880, fps: 30, hevc: false, hasAudio: false },
      document: { version: 1, trimStart: null, trimEnd: null, redactions: [] },
    };
  });
  registerMock("video_thumbnails", ({ count }) =>
    Array.from({ length: count }, (_, i) => `/mock/video-thumbs/t${String(i).padStart(2, "0")}.jpg`),
  );
  registerMock("video_track", async ({ id, rect, t0, start, end }): Promise<TrackPoint[]> => {
    await run(id);
    const pts: TrackPoint[] = [];
    for (let t = start; t < end; t += 0.5) pts.push({ time: t, rect: { ...rect, y: rect.y - 40 * (t - t0) } });
    pts.push({ time: end, rect: { ...rect, y: rect.y - 40 * (end - t0) } });
    return pts;
  });
  registerMock("video_detect", async ({ id, start, end, style }): Promise<VideoRedaction[]> => {
    await run(id);
    if (location.hash.includes("fail=detect")) throw "Texterkennung nicht verfügbar";
    calls.push({ call: "detect" });
    return [
      {
        id: crypto.randomUUID(),
        rect: { x: 210, y: 360, width: 520, height: 44 },
        start,
        end: Math.min(end, start + 4),
        style,
        auto: true,
        track: null,
      },
    ];
  });
  registerMock("video_save", async ({ id, document }) => {
    await run(id, 5);
    if (location.hash.includes("fail=save")) throw MEDIA_HINT;
    calls.push({ call: "save", document });
    return item;
  });
  registerMock("video_export_gif", async ({ id }) => {
    await run(id, 5);
    return { ...item, kind: "gif" };
  });
  registerMock("video_cancel", () => {
    cancelled = true;
  });
  registerMock("item_copy", () => {
    calls.push({ call: "copy" });
  });

  // Zum Prüfen: `#/video/<id>?auto=1` blendet die Auto-Zensur ein.
  if (location.hash.includes("auto=1")) void api.setSettings({ showAutoRedact: true });
}
