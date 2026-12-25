// Attrappen für Menü und Leisten (nur ohne Tauri).
import { inTauri, registerMock } from "../shared/ipc";

if (!inTauri) {
  // Zustand je nach Ansicht: Leiste = läuft (Ton mit ?mikro und ?ton), Countdown = 3, Menü nur mit ?rec=1 laufend.
  registerMock("get_recording_state", () => {
    const h = window.location.hash;
    const sound = { microphone: h.includes("mikro"), systemAudio: h.includes("ton") };
    if (h.startsWith("#/rec-countdown")) return { phase: "countdown", countdown: 3, elapsed: 0, ...sound };
    if (h.startsWith("#/rec-controls") || h.includes("rec=1")) return { phase: "recording", countdown: 0, elapsed: 83, ...sound };
    return { phase: "idle", countdown: 0, elapsed: 0, ...sound };
  });
  for (const c of ["recording_stop", "scroll_finish"]) registerMock(c, () => undefined);
}
