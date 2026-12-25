//! knips://-Befehle für Stream Deck, Raycast & Co. (`LinkCommands.swift`). Jede App und jede Webseite
//! kann einen solchen Link öffnen. Was ohne weitere Nutzeraktion sofort aufnimmt — ganzer Bildschirm,
//! letzter Bereich, Start eines Videos — fragt deshalb immer erst nach (Fenster „Aufnahme per Link?“,
//! `#/link-confirm/<befehl>`). Befehle, die nur Oberfläche öffnen (Auswahl-Overlay, Anpinnen, Menü,
//! Verlauf, Einstellungen), und das Stoppen einer laufenden Aufnahme laufen direkt. Per Link erfasster
//! Text kommt erst nach „Text kopieren?“ (`#/link-confirm/text`, mit Vorschau) in die Zwischenablage,
//! per Link aufgenommene Bilder und Videos nie von selbst (`CaptureSource::Link`).
//!
//! Kürzel, Menü-Panel und Taskleisten-Symbol rufen `Coordinator::perform` direkt auf und kommen hier
//! nie vorbei. Regeln (eine Rückfrage zur Zeit, Schutzzeit): `knips_core::links`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use knips_core::links::{CaptureSource, Decision, Immediate, LinkCommand, LinkGate, Prompt, Request};
use knips_core::settings::HotkeyAction;
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use tauri::AppHandle;

use crate::app::knips;
use crate::wm;

/// Fenster der Rückfrage heißen `link-confirm-<kennung>` (jede Rückfrage ein neues Fenster).
pub const LABEL_PREFIX: &str = "link-confirm-";
/// Dialog-Karte mit Kachel, Text und Knöpfen (src/links/LinkConfirm.tsx).
const SIZE: (f64, f64) = (520.0, 366.0);
/// „Text kopieren?“ mit Vorschau.
const TEXT_SIZE: (f64, f64) = (520.0, 396.0);

/// Was hinter den Links passiert. Der Selbsttest ersetzt das, damit nichts aufgenommen und nichts kopiert wird.
#[derive(Clone)]
pub struct Effects {
    /// Führt eine Aufnahme-Aktion aus.
    pub perform: Arc<dyn Fn(HotkeyAction, CaptureSource) + Send + Sync>,
    /// Läuft eine Aufnahme (oder ihr Countdown)? Dann beendet `record` sie nur.
    pub recording_busy: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Bestätigter Text in die Zwischenablage.
    pub copy_text: Arc<dyn Fn(&str) + Send + Sync>,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            perform: Arc::new(|action, source| knips().coordinator.perform_from(action, source)),
            recording_busy: Arc::new(|| knips().recording.is_busy()),
            copy_text: Arc::new(crate::coordinator::copy_text),
        }
    }
}

/// Was das Fenster der Rückfrage zeigt (`link_confirm_info`).
#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct LinkInfo {
    /// Programm, das den Link geöffnet hat, soweit bekannt. Nur Information: Namen sind fälschbar.
    pub sender: Option<String>,
    /// Erkannter Text („Text kopieren?“).
    pub text: Option<String>,
}

#[derive(Default)]
pub struct Links {
    gate: Mutex<LinkGate>,
    /// Inhalt der offenen Rückfrage.
    info: Mutex<LinkInfo>,
    /// Wer den Link geöffnet hat, der gerade verarbeitet wird (`with_sender`).
    sender: Mutex<Option<String>>,
    effects: RwLock<Effects>,
}

pub fn label(id: u32) -> String {
    format!("{LABEL_PREFIX}{id}")
}

fn id_of(label: &str) -> Option<u32> {
    label.strip_prefix(LABEL_PREFIX)?.parse().ok()
}

impl Links {
    /// Führt einen Befehl aus; `false`, wenn er unbekannt ist. `source`: `Link` = über einen knips://-Link
    /// von außen. Nur eigene Wege (Selbsttest) übergeben `User`.
    pub fn run(&self, url: &str, source: CaptureSource) -> bool {
        let Some(command) = LinkCommand::parse(url) else { return false };
        let k = knips();
        match command {
            LinkCommand::Direct(action) => self.perform(action, source),
            LinkCommand::Immediate(kind) => self.request(kind, source),
            LinkCommand::Settings => crate::commands::show_settings(&k.app, None),
            LinkCommand::Menu => crate::menu::toggle(&k.app, None),
            LinkCommand::History => crate::commands::show_history(&k.app),
        }
        true
    }

    /// Links verarbeiten, die `sender` geöffnet hat (`f` ruft `run` im selben Thread auf).
    pub fn with_sender(&self, sender: Option<String>, f: impl FnOnce()) {
        *self.sender.lock() = sender;
        f();
        *self.sender.lock() = None;
    }

    fn effects(&self) -> Effects {
        self.effects.read().clone()
    }

    fn perform(&self, action: HotkeyAction, source: CaptureSource) {
        (self.effects().perform)(action, source);
    }

    fn recording_busy(&self) -> bool {
        (self.effects().recording_busy)()
    }

    fn request(&self, kind: Immediate, source: CaptureSource) {
        let busy = self.recording_busy();
        let request = self.gate.lock().request(kind, source, busy);
        let sender = self.sender.lock().clone();
        self.answer(request, Prompt::Capture(kind), source, LinkInfo { sender, text: None });
    }

    /// Per Link erfasster Text: erst zeigen, dann (nach „Kopieren“) in die Zwischenablage. Ohne die Rückfrage
    /// könnte eine Webseite den Inhalt der Zwischenablage austauschen.
    pub fn ask_text(&self, text: String) {
        let request = self.gate.lock().ask(Prompt::Text);
        self.answer(request, Prompt::Text, CaptureSource::Link, LinkInfo { sender: None, text: Some(text) });
    }

    fn answer(&self, request: Request, asked: Prompt, source: CaptureSource, info: LinkInfo) {
        match request {
            Request::Perform(action) => self.perform(action, source),
            Request::Ask { id, prompt } => {
                log::info!("knips://{}: Rückfrage", prompt.name());
                *self.info.lock() = info;
                show(&knips().app, id, prompt);
            }
            // Die offene Rückfrage bleibt, wo sie ist (schwebt ohnehin über allem). Nicht erneut den Fokus
            // holen: Eine Seite, die Links nachschiebt, könnte sie sonst mitten ins Tippen nach vorn holen.
            Request::Dropped { open, open_prompt } => {
                log::info!("knips://{} verworfen: Rückfrage {} für knips://{} ist noch offen", asked.name(), label(open), open_prompt.name());
            }
        }
    }

    /// Inhalt der Rückfrage im Fenster `label` (leer, wenn sie schon erledigt ist).
    pub fn info(&self, label: &str) -> LinkInfo {
        match self.gate.lock().pending() {
            Some((id, _)) if id_of(label) == Some(id) => self.info.lock().clone(),
            _ => LinkInfo::default(),
        }
    }

    /// Die Oberfläche des Fensters `label` ist bereit und meldet „sichtbar“. Zählt nur, wenn das Fenster
    /// wirklich gezeigt wird (`visible`, von Windows) — ab da läuft die Schutzzeit. `false`: noch nicht
    /// sichtbar oder keine offene Rückfrage; die Oberfläche fragt dann gleich noch einmal.
    pub fn shown(&self, label: &str, visible: bool) -> bool {
        let Some(id) = id_of(label) else { return false };
        visible && self.gate.lock().shown(id, Instant::now())
    }

    /// Antwort aus dem Fenster `label`: „Aufnehmen“/„Kopieren“ (`approved`, wirkt erst, wenn die Rückfrage
    /// seit der Schutzzeit sichtbar ist) oder „Abbrechen“/Esc. `false`: nichts passiert (nicht sichtbar,
    /// Schutzzeit läuft noch, oder die Rückfrage ist schon erledigt).
    pub fn decide(&self, label: &str, approved: bool) -> bool {
        let Some(id) = id_of(label) else { return false };
        let decision = self.gate.lock().decide(id, approved, Instant::now());
        let info = match decision {
            Decision::Stale | Decision::NotArmed => return false,
            _ => std::mem::take(&mut *self.info.lock()),
        };
        match decision {
            Decision::Stale | Decision::NotArmed => false,
            Decision::Cancelled(prompt) => {
                log::info!("knips://{} abgelehnt", prompt.name());
                close(label);
                true
            }
            Decision::Approved(Prompt::Text) => {
                close(label);
                if let Some(text) = info.text {
                    (self.effects().copy_text)(&text);
                }
                true
            }
            Decision::Approved(Prompt::Capture(kind)) => {
                close(label);
                // Inzwischen per Kürzel gestartet? Dann nicht versehentlich stoppen.
                if kind == Immediate::Record && self.recording_busy() {
                    return true;
                }
                log::info!("knips://{} bestätigt", kind.name());
                let perform = self.effects().perform;
                std::thread::spawn(move || {
                    // Erst verschwinden lassen — die Rückfrage soll nie im Bild landen.
                    std::thread::sleep(Duration::from_millis(150));
                    perform(kind.action(), CaptureSource::Link);
                });
                true
            }
        }
    }

    /// Fenster der Rückfrage zu (Schließen-Knopf, Alt+F4) = Abbrechen.
    pub fn window_destroyed(&self, label: &str) {
        let Some(id) = id_of(label) else { return };
        let closed = self.gate.lock().closed(id);
        if let Some(prompt) = closed {
            *self.info.lock() = LinkInfo::default();
            log::info!("knips://{} abgelehnt (Fenster geschlossen)", prompt.name());
        }
    }

    /// Offene Rückfrage: Fenster-Label und Art.
    #[allow(dead_code)]
    pub fn pending(&self) -> Option<(String, Prompt)> {
        self.gate.lock().pending().map(|(id, prompt)| (label(id), prompt))
    }

    /// Selbsttest: Wirkungen ersetzen (`None` = wieder die echten).
    #[cfg(feature = "dev")]
    pub fn set_effects(&self, effects: Option<Effects>) {
        *self.effects.write() = effects.unwrap_or_default();
    }
}

/// Rückfrage zeigen: schwebend, mittig auf dem Bildschirm mit der Maus, mit Fokus (wie auf dem Mac, damit
/// Esc und ⏎ wirken). Die Schutzzeit beginnt erst, wenn die Oberfläche „sichtbar“ meldet (`shown`).
fn show(app: &AppHandle, id: u32, prompt: Prompt) {
    let app = app.clone();
    let (title, size) = match prompt {
        Prompt::Capture(_) => ("Aufnahme per Link?", SIZE),
        Prompt::Text => ("Text kopieren?", TEXT_SIZE),
    };
    std::thread::spawn(move || {
        let label = label(id);
        let mut spec = wm::Spec::window(&label, &format!("link-confirm/{}", prompt.name()), title, size);
        spec.resizable = false;
        match wm::ensure(&app, &spec) {
            Ok(w) => {
                let _ = w.set_always_on_top(true);
                let _ = w.set_minimizable(false);
                let _ = w.set_maximizable(false);
                wm::center_on_cursor_monitor(&w, size);
                wm::present(&w);
            }
            Err(err) => {
                log::error!("Rückfrage für knips://{} nicht geöffnet: {err:#}", prompt.name());
                knips().links.window_destroyed(&label);
            }
        }
    });
}

/// Sofort verstecken, danach zerstören (erst wenn der Befehl beantwortet ist).
fn close(label: &str) {
    let app = knips().app.clone();
    if let Some(w) = wm::get(&app, label) {
        let _ = w.hide();
    }
    let label = label.to_string();
    std::thread::spawn(move || {
        if let Some(w) = wm::get(&app, &label) {
            let _ = w.destroy();
        }
    });
}
