//! Kurze Einblendung unten mittig („Kopiert“, „Gespeichert“) — `HUD` in Utilities.swift.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::Duration;

use knips_platform::monitors;
use serde::Serialize;

use crate::app::knips;
use crate::wm;

pub const LABEL: &str = "hud";
const SIZE: (f64, f64) = (520.0, 56.0);
/// Erst wenn etwas so lange dauert, sagt `Hud::waiting`, worauf man wartet.
const SLOW: Duration = Duration::from_secs(1);

pub fn spec() -> wm::Spec {
    wm::Spec::floating(LABEL, "hud", SIZE)
}

#[derive(Serialize, Clone)]
pub struct HudMessage {
    pub text: String,
    pub icon: &'static str,
    /// Bleibt, bis ein anderer Hinweis kommt oder die Arbeit fertig ist (`hud-hide`).
    pub stays: bool,
}

#[derive(Default)]
pub struct Hud {
    generation: AtomicU64,
}

/// Selbsttests: gezeigte Texte.
#[cfg(feature = "dev")]
pub static TEST_SHOWN: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(vec![]);

/// Siehe [`Hud::waiting`]. Fällt er weg, geht der Hinweis.
pub struct Waiting(#[allow(dead_code)] Sender<()>);

impl Hud {
    /// `icon`: check | text | search | error | trash | dashed | pin | copy | wait
    pub fn show(&self, text: impl Into<String>, icon: &'static str) {
        if let Some(shown) = self.present(text.into(), icon, false) {
            // 1,4 s stehen + 0,25 s Ausblenden (die Seite blendet selbst aus).
            std::thread::spawn(move || knips().hud.hide(shown, Duration::from_millis(1700)));
        }
    }

    /// Dauert etwas länger als eine Sekunde, sagt `text` solange, worauf man wartet: bis der Rückgabewert wegfällt.
    pub fn waiting(&self, text: &'static str) -> Waiting {
        let (running, ended) = channel();
        std::thread::spawn(move || {
            if ended.recv_timeout(SLOW) != Err(RecvTimeoutError::Timeout) {
                return;
            }
            let hud = &knips().hud;
            let Some(shown) = hud.present(text.into(), "wait", true) else { return };
            let _ = ended.recv();
            if hud.generation.load(Ordering::SeqCst) == shown {
                knips().emit("hud-hide", ());
                hud.hide(shown, Duration::from_millis(300));
            }
        });
        Waiting(running)
    }

    /// Verbirgt das Fenster nach `after`, wenn bis dahin kein neuerer Hinweis kam.
    fn hide(&self, shown: u64, after: Duration) {
        std::thread::sleep(after);
        if self.generation.load(Ordering::SeqCst) == shown {
            if let Some(w) = wm::get(&knips().app, LABEL) {
                let _ = w.hide();
            }
        }
    }

    /// Der wievielte Hinweis es ist.
    fn present(&self, text: String, icon: &'static str, stays: bool) -> Option<u64> {
        let k = knips();
        let window = wm::ensure(&k.app, &spec()).ok()?;
        let m = monitors::at_cursor();
        let s = wm::scale(&m);
        let w = (SIZE.0 * s) as i32;
        let h = (SIZE.1 * s) as i32;
        // Mac: 64 pt über dem unteren Rand des sichtbaren Bereichs.
        let origin = (m.work.x + (m.work.width - w) / 2, m.work.bottom() - (64.0 * s) as i32 - h);
        wm::place(&window, &m, SIZE, origin);
        let _ = window.set_ignore_cursor_events(true);
        #[cfg(feature = "dev")]
        TEST_SHOWN.lock().push(text.clone());
        let shown = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        k.emit("hud-show", HudMessage { text, icon, stays });
        wm::show(&window);
        Some(shown)
    }
}
