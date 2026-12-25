//! Beenden, ohne dass etwas verloren geht (`QuitGuard` auf dem Mac).
//!
//! Menü → „Beenden“ (`request`): Aufnahme und Scroll-Screenshot werden abgeschlossen, Bild-Editoren speichern und
//! schließen sich, Video-Editoren fragen nacheinander nach ihren ungespeicherten Änderungen. Erst wenn alles liegt,
//! installiert Knips ein geladenes Update und geht. Bleibt ein Editor offen (Rückfrage abgebrochen, Speichern
//! gescheitert), läuft Knips weiter (`Quit::cancel`).
//!
//! Abmelden und Herunterfahren (`session_ending`): dasselbe in den vier Sekunden, die Windows lässt. Eine Rückfrage im
//! Video-Editor hält das Herunterfahren auf, mit Grund in der Übersicht von Windows. Endet Knips trotzdem, bekommt eine
//! laufende Aufnahme noch ihren Abschluss (`last_moment`); den Rest holt der nächste Start nach (`Store::recover`,
//! `recording::rescue_interrupted`).

use std::collections::HashSet;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::app::{knips, try_knips};
use crate::crash::OnDrop;
use crate::wm;

/// So lange wartet Knips auf Dateien, die noch in die Ablage kommen. Danach geht es ohne: Das Original ist gesichert,
/// der nächste Start legt den Rest ab.
const WRITING: Duration = Duration::from_secs(10);
/// So lange auf den Abschluss einer Bildschirmaufnahme — ohne ihn wäre das Video nicht lesbar.
const FINISHING: Duration = Duration::from_secs(60);
/// Ab dann sagt eine Einblendung, warum Knips noch da ist.
const HINT: Duration = Duration::from_millis(1500);
/// Ein Bild-Editor ist immer noch offen: fragen, ob es ohne ihn gehen soll (er sucht noch — oder antwortet nicht mehr).
const STUCK: Duration = Duration::from_secs(20);
/// Mehr Zeit lässt Windows beim Herunterfahren nicht, bevor es Programme für hängend hält (5 s).
const SESSION: Duration = Duration::from_secs(4);

#[derive(Default)]
struct State {
    running: bool,
    cancelled: bool,
    forced: bool,
    /// „Knips beenden?“ ist offen.
    asking: bool,
    /// Wie oft „Beenden“ noch einmal kam, während das Beenden schon lief.
    reminders: u32,
}

#[derive(Default)]
pub struct Quit {
    state: Mutex<State>,
}

/// Nur Selbsttests: zählt, statt Knips wirklich zu beenden (`None` = aus).
#[cfg(feature = "dev")]
pub static TEST_LEFT: Mutex<Option<u32>> = Mutex::new(None);

impl Quit {
    /// Beendet sich Knips gerade? Neue Aufnahmen beginnen dann nicht mehr.
    pub fn active(&self) -> bool {
        self.state.lock().running
    }

    /// Doch nicht beenden: Ein Editor bleibt offen, oder eine Fehlermeldung soll noch gelesen werden. Ohne Wirkung,
    /// solange Knips sich gar nicht beendet.
    pub fn cancel(&self) {
        let mut state = self.state.lock();
        if state.running && !state.forced {
            state.cancelled = true;
        }
    }
}

/// Was vor dem Ende noch fertig werden muss.
struct Left {
    /// Aufnahme oder Scroll-Screenshot läuft oder wird gerade abgeschlossen.
    capture: bool,
    images: Vec<WebviewWindow>,
    videos: Vec<WebviewWindow>,
    /// Arbeit an einem Video (Export, Speichern, Auto-Zensur).
    video_job: bool,
    writing: bool,
}

impl Left {
    /// Reihenfolge der Abfragen: Wer fertig ist, hat seinen Schreibvorgang schon angemeldet — deshalb der zuletzt.
    fn now() -> Self {
        let k = knips();
        let capture = k.recording.is_busy() || k.scroll.is_busy();
        let (images, videos) = (windows("editor-"), windows("video-"));
        let video_job = k.video.busy();
        Self { capture, images, videos, video_job, writing: k.store.writing() }
    }

    fn windows(&self) -> bool {
        !self.images.is_empty() || !self.videos.is_empty()
    }

    /// Warum Knips das Herunterfahren aufhält; `None`: Es geht nichts verloren.
    fn reason(&self) -> Option<&'static str> {
        if self.capture {
            Some("Knips schließt noch eine Aufnahme ab.")
        } else if self.video_job {
            Some("Knips schreibt noch ein Video.")
        } else if !self.videos.is_empty() {
            Some("Im Video-Editor von Knips gibt es ungespeicherte Zensuren oder Kürzungen.")
        } else if !self.images.is_empty() {
            Some("Knips speichert noch ein bearbeitetes Bild.")
        } else {
            None
        }
    }
}

/// Offene Fenster, deren Kennung so beginnt, in fester Reihenfolge.
fn windows(prefix: &str) -> Vec<WebviewWindow> {
    let mut list: Vec<_> = knips().app.webview_windows().into_iter().filter(|(label, _)| label.starts_with(prefix)).collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list.into_iter().map(|(_, window)| window).collect()
}

/// Aufnahme und Scroll-Screenshot abschließen und speichern (im Countdown: abbrechen).
fn finish_captures() {
    let k = knips();
    k.recording.stop(true);
    if k.scroll.is_active() {
        k.scroll.finish(true);
    }
}

/// Menü → „Beenden“.
pub fn request(app: &AppHandle) {
    crate::menu::close(app);
    let k = knips();
    let reminder = {
        let mut state = k.quit.state.lock();
        if state.running {
            state.reminders += 1;
            Some(state.reminders)
        } else {
            *state = State { running: true, ..State::default() };
            None
        }
    };
    if let Some(n) = reminder {
        remind(n);
        return;
    }
    std::thread::spawn(|| {
        // Auch nach einem Absturz mittendrin soll „Beenden“ wieder gehen.
        let _reset = OnDrop(|| {
            if std::thread::panicking() {
                *knips().quit.state.lock() = State::default();
            }
        });
        if settle() {
            leave();
        } else {
            log::info!("Beenden abgebrochen");
            *knips().quit.state.lock() = State::default();
        }
    });
}

/// Noch einmal „Beenden“, während es schon läuft: die offene Rückfrage nach vorn holen. Gibt es keine oder kommt der
/// Wunsch schon wieder, fragen, ob es ohne Speichern gehen soll.
fn remind(n: u32) {
    let video = windows("video-").into_iter().next();
    if let Some(window) = &video {
        wm::present(window);
    }
    if video.is_none() || n > 1 {
        ask_force();
    }
}

fn ask_force() {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let k = knips();
    {
        let mut state = k.quit.state.lock();
        if !state.running || std::mem::replace(&mut state.asking, true) {
            return;
        }
    }
    k.app
        .dialog()
        .message("Knips speichert noch. Beendest du es jetzt, gehen die letzten Änderungen verloren.")
        .title("Knips beenden?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Trotzdem beenden".into(), "Abbrechen".into()))
        .show(|force| {
            let mut state = knips().quit.state.lock();
            state.asking = false;
            if state.running {
                state.forced = force;
                state.cancelled = !force;
            }
        });
}

/// Alles abschließen, speichern und abwarten. `true`: Knips kann gehen.
fn settle() -> bool {
    let k = knips();
    finish_captures();
    let started = Instant::now();
    let mut asked: HashSet<String> = HashSet::new();
    let mut close = |window: &WebviewWindow| {
        let first = asked.insert(window.label().to_string());
        if first {
            let _ = window.close();
        }
        first
    };
    let mut alone: Option<Instant> = None;
    let (mut hinted, mut stuck) = (false, false);
    loop {
        {
            let state = k.quit.state.lock();
            if state.forced {
                return true;
            }
            if state.cancelled {
                return false;
            }
        }
        let left = Left::now();
        for window in &left.images {
            close(window);
        }
        // Videos nacheinander: Jedes fragt selbst, ob seine Änderungen gespeichert werden sollen.
        if let Some(window) = left.videos.first() {
            if close(window) {
                wm::present(window);
            }
        }
        if left.windows() {
            alone = None;
            if !left.images.is_empty() && started.elapsed() > STUCK && !std::mem::replace(&mut stuck, true) {
                ask_force();
            }
        } else {
            let waited = alone.get_or_insert_with(Instant::now).elapsed();
            let limit = if left.capture { FINISHING } else { WRITING };
            if !(left.capture || left.video_job || left.writing) || waited > limit {
                return true;
            }
        }
        // Eine offene Rückfrage erklärt sich selbst.
        if left.videos.is_empty() && started.elapsed() > HINT && !std::mem::replace(&mut hinted, true) {
            k.hud.show("Knips speichert noch und beendet sich dann", "error");
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Es liegt alles: ein geprüftes Update installieren (ohne Neustart) und gehen.
fn leave() {
    #[cfg(feature = "dev")]
    if let Some(n) = TEST_LEFT.lock().as_mut() {
        *n += 1;
        *knips().quit.state.lock() = State::default();
        return;
    }
    let k = knips();
    if k.updates.is_ready() {
        if let Err(why) = k.updates.install(false) {
            log::info!("Aktualisierung beim Beenden ausgelassen: {why}");
        }
    }
    k.app.exit(0);
}

/// Abmelden und Herunterfahren beobachten.
pub fn watch_session() {
    knips_platform::session::watch_end(session_ending);
}

/// Windows will die Sitzung beenden (eigener Thread). Liefert einen Grund, wenn sonst etwas verloren ginge.
fn session_ending() -> Option<String> {
    try_knips()?;
    finish_captures();
    for window in windows("editor-").iter().chain(&windows("video-")) {
        let _ = window.close();
    }
    let started = Instant::now();
    loop {
        let left = Left::now();
        let waited = started.elapsed();
        if !(left.capture || left.windows() || left.video_job || left.writing) {
            return None;
        }
        // Nur noch eine Rückfrage im Video-Editor: Darauf zu warten hilft nicht.
        let question = !left.videos.is_empty() && left.images.is_empty() && !(left.capture || left.video_job || left.writing);
        if waited > SESSION || (question && waited > SESSION / 3) {
            return left.reason().map(String::from);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// `RunEvent::Exit`: Knips endet jetzt, auch wenn Windows es erzwingt. Läuft im Haupt-Thread, der danach nichts mehr
/// annimmt — deshalb keine Fenster-Aufrufe.
pub fn last_moment() {
    if let Some(k) = try_knips() {
        let deadline = Instant::now() + SESSION;
        k.recording.finish_for_shutdown(SESSION);
        while k.store.writing() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    // Ein kopiertes Bild liefert Knips erst beim Einfügen. Nach dem Ende gäbe es niemanden mehr, der das tut.
    knips_platform::clipboard::flush();
}
