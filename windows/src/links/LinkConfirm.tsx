// Rückfragen zu knips://-Links (`#/link-confirm/<fullscreen|last|record|text>`), wie LinkConfirmView in
// LinkCommands.swift: Jede App und jede Webseite kann knips://-Links öffnen. Deshalb fragt Knips nach, bevor ein Link
// sofort aufnimmt („Aufnahme per Link?“) und bevor per Link erfasster Text in die Zwischenablage kommt („Text
// kopieren?“, mit Vorschau). Der Hauptknopf (⏎) wirkt erst nach der Schutzzeit, „Abbrechen“/Esc/Schließen verwirft.
//
// Schutzzeit: beginnt erst, wenn Rust bestätigt, dass das Fenster sichtbar ist (`linkConfirmShown`), und
// beginnt neu, sobald hier getippt wird (wer gerade in einer anderen App schrieb, als die Rückfrage den Fokus
// bekam, bestätigt nichts mit dem nächsten ⏎). ⏎ zählt nur als frischer Druck: keine Tastenwiederholung,
// und war ⏎ schon vor Ablauf der Schutzzeit unten, muss die Taste erst einmal losgelassen werden. Rust prüft
// die Schutzzeit noch einmal.
import { useEffect, useRef, useState } from "react";
import { Crop, Monitor, Video } from "lucide-react";
import { api } from "../shared/ipc";
import { Button, DialogCard, IconTile } from "../shared/ui";
import type { LinkInfo } from "../shared/types";
import "./link-confirm.css";

/** Schutzzeit wie `LinkConfirmWindowController.armDelay` (0,6 s). */
const ARM_DELAY_MS = 600;

/** Was der Link tun will: Satzende hinter dem Absender, Kachel über dem Text (nur Anzeige). */
const CAPTURES: Record<string, { request: string; title: string; icon: JSX.Element }> = {
  fullscreen: { request: "sofort den ganzen Bildschirm aufnehmen.", title: "Ganzen Bildschirm aufnehmen", icon: <Monitor size={17} strokeWidth={2} /> },
  last: { request: "sofort den zuletzt aufgenommenen Bereich erneut aufnehmen.", title: "Letzten Bereich wiederholen", icon: <Crop size={17} strokeWidth={2} /> },
  record: { request: "eine Bildschirmaufnahme (Video) starten.", title: "Bildschirmaufnahme starten", icon: <Video size={17} strokeWidth={2} /> },
};

/** Tasten, die die Schutzzeit nicht neu starten (Bedienung der Rückfrage selbst, reine Umschalttasten). */
const CONTROL_KEYS = new Set(["Enter", "Escape", "Tab", "Shift", "Control", "Alt", "AltGraph", "Meta", "CapsLock"]);
/** In der Vorschau blättern ist kein Tippen. */
const SCROLL_KEYS = new Set(["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"]);

export default function LinkConfirm({ params }: { params: string[]; query?: URLSearchParams }) {
  const name = params[0] ?? "";
  const isText = name === "text";
  const kind = Object.prototype.hasOwnProperty.call(CAPTURES, name) ? name : "fullscreen";
  const title = isText ? "Text kopieren?" : "Aufnahme per Link?";
  const [info, setInfo] = useState<LinkInfo | null>(null);
  const [armed, setArmed] = useState(false);
  // Nur Anzeige: zählt jeden Start der Schutzzeit, damit der leise Fortschritt im Knopf von vorn beginnt.
  const [armStart, setArmStart] = useState(0);
  const busy = useRef(false);
  const state = useRef({ armed });
  state.current = { armed };

  const decide = (approved: boolean) => {
    if (busy.current || (approved && !state.current.armed)) return;
    busy.current = true;
    void api.linkConfirmDecide(approved).finally(() => {
      busy.current = false;
    });
  };

  useEffect(() => {
    document.title = title;
    let alive = true;
    let visible = false;
    let armTimer = 0;
    let pollTimer = 0;
    // Tasten, die gedrückt waren, ohne zu zählen (zu früh oder Wiederholung): erst nach dem Loslassen
    // zählt ein neuer Druck.
    const held = new Set<string>();

    const arm = () => {
      window.clearTimeout(armTimer);
      state.current.armed = false;
      setArmed(false);
      if (!visible) return;
      setArmStart((n) => n + 1);
      armTimer = window.setTimeout(() => {
        state.current.armed = true;
        setArmed(true);
      }, ARM_DELAY_MS);
    };

    // Bis Rust „sichtbar“ bestätigt, alle 100 ms nachfragen (das Fenster entsteht unsichtbar).
    const report = () => {
      void api
        .linkConfirmShown()
        .then((ok) => {
          if (!alive) return;
          if (ok) {
            visible = true;
            arm();
          } else pollTimer = window.setTimeout(report, 100);
        })
        .catch(() => alive && (pollTimer = window.setTimeout(report, 300)));
    };
    // Erst der Inhalt (Absender, Text), dann die Schutzzeit: Niemand bestätigt, was noch nicht dasteht.
    void api
      .linkConfirmInfo()
      .catch(() => null)
      .then((i) => {
        if (!alive) return;
        setInfo(i ?? { sender: null, text: null });
        report();
      });

    /** Frischer Druck nach Ablauf der Schutzzeit? Sonst bis zum Loslassen gesperrt. */
    const fresh = (e: KeyboardEvent) => {
      if (e.repeat || !state.current.armed || held.has(e.key)) {
        held.add(e.key);
        return false;
      }
      return true;
    };

    const keydown = (e: KeyboardEvent) => {
      const target = e.target instanceof HTMLElement ? e.target : null;
      if (e.key === "Escape") {
        e.preventDefault();
        decide(false);
        return;
      }
      if (e.key === "Enter") {
        e.preventDefault(); // Knöpfe nie vom Browser auslösen lassen (der wiederholt bei gehaltener Taste)
        // Auf einem Knopf mit Fokus löst ⏎ wie unter Windows üblich diesen Knopf aus — „Abbrechen“ immer.
        if (target?.dataset.act === "cancel") {
          decide(false);
          return;
        }
        if (!fresh(e)) return;
        held.add(e.key);
        decide(true);
        return;
      }
      if (e.key === " " && target?.dataset.act) {
        // Leertaste auf einem Knopf: „Abbrechen“ immer, der Hauptknopf nur als frischer Druck (der Browser
        // klickt beim Loslassen).
        if (target.dataset.act === "cancel") return;
        if (!fresh(e)) e.preventDefault();
        return;
      }
      if (target?.dataset.preview !== undefined && SCROLL_KEYS.has(e.key)) return;
      if (!CONTROL_KEYS.has(e.key)) arm(); // getippt → Schutzzeit von vorn
    };
    const keyup = (e: KeyboardEvent) => {
      if (held.delete(e.key) && e.key === " ") e.preventDefault(); // kein Klick aus gesperrtem Druck
    };
    window.addEventListener("keydown", keydown, true);
    window.addEventListener("keyup", keyup, true);
    return () => {
      alive = false;
      window.clearTimeout(armTimer);
      window.clearTimeout(pollTimer);
      window.removeEventListener("keydown", keydown, true);
      window.removeEventListener("keyup", keyup, true);
    };
  }, []);

  const capture = CAPTURES[kind];
  return (
    <div className="lc">
      <DialogCard
        overline={isText ? "Text per Link" : "Link von außen"}
        title={title}
        actions={
          <>
            <Button data-act="cancel" onClick={() => decide(false)}>
              Abbrechen
            </Button>
            <Button variant="primary" className="lc-confirm" data-act="confirm" disabled={!armed} onClick={() => decide(true)}>
              {isText ? "Kopieren" : "Aufnehmen"}
              {!armed && armStart > 0 && <span key={armStart} className="lc-arm" style={{ animationDuration: `${ARM_DELAY_MS}ms` }} aria-hidden="true" />}
            </Button>
          </>
        }
      >
        {isText ? (
          <>
            <p>Diesen Text hat Knips über einen knips://-Link erfasst. In die Zwischenablage kommt er erst, wenn du zustimmst.</p>
            <pre className="lc-preview" tabIndex={0} data-preview="" aria-label="Erkannter Text">
              {info?.text}
            </pre>
          </>
        ) : (
          <>
            <div className="lc-action">
              <IconTile>{capture.icon}</IconTile>
              <div>
                <div className="lc-action__title">{capture.title}</div>
                <div className="lc-action__link">knips://{kind}</div>
              </div>
            </div>
            <p>
              {info?.sender ?? "Eine andere App oder Webseite"} möchte über einen knips://-Link {capture.request}
            </p>
            <p className="lc-hint">Hast du das nicht selbst ausgelöst, klicke auf „Abbrechen“.</p>
          </>
        )}
      </DialogCard>
    </div>
  );
}
