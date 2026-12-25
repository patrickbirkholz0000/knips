//! Schwebende Karten unten links nach jeder Aufnahme (`QuickAccessController` in QuickAccess.swift).
//! Die Oberfläche (`#/cards`) zeichnet und meldet Größe + klickbare Flächen; hier liegen Liste,
//! Ausblende-Zeitgeber und Fensterplatzierung. Ist eine Spalte bis zur Bildschirmhöhe voll,
//! stapeln sich neue Karten rechts daneben; erst wenn auch die Breite voll ist, fällt die älteste weg.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use knips_core::cards;
use knips_core::geometry::Rect;
use knips_core::model::{CaptureItem, Id};
use knips_platform::{monitors, Monitor};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::WebviewWindow;

use crate::app::knips;
use crate::wm;

pub const LABEL: &str = "cards";

/// Bis dahin ist eine geschlossene Karte hinausgeglitten (`LEAVE_MS` in Cards.tsx).
const LEAVE: Duration = Duration::from_millis(300);

pub fn spec() -> wm::Spec {
    wm::Spec::floating(LABEL, "cards", (cards::CARD_WIDTH + 2.0 * cards::PADDING, 200.0))
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CardsState {
    pub cards: Vec<CaptureItem>,
    pub rows: usize,
}

#[derive(Default)]
struct Inner {
    /// Älteste zuerst — die neueste Karte sitzt unten, am nächsten an der Ecke.
    cards: Vec<CaptureItem>,
    rows: usize,
    monitor: Option<Monitor>,
    hovered: Option<Id>,
    /// Generation je Ausblende-Zeitgeber; ein älterer Zeitgeber tut nichts.
    timers: HashMap<Id, u64>,
    generation: u64,
    /// Panelgröße und klickbare Flächen (Punkte der Seite, oben links).
    size: (f64, f64),
    hit: Vec<Rect>,
    visible: bool,
    /// Video- oder Scroll-Aufnahme läuft: Karten bleiben in der Liste, das Fenster bleibt verborgen.
    suspended: bool,
}

#[derive(Default)]
pub struct Cards {
    inner: Mutex<Inner>,
}

impl Cards {
    pub fn state(&self) -> CardsState {
        let inner = self.inner.lock();
        CardsState { cards: inner.cards.clone(), rows: inner.rows.max(1) }
    }

    fn publish(&self) {
        knips().emit("cards-changed", self.state());
    }

    pub fn show(&self, item: CaptureItem, monitor: Monitor) {
        // `monitor` stammt vom Beginn der Aufnahme. Endet sie, weil sich der Bildschirm geändert hat, gilt der von jetzt.
        let monitor = monitors::current(&monitor).unwrap_or_else(monitors::at_cursor);
        let (w, h) = wm::room(&monitor);
        let (rows, columns) = cards::grid(w, h);
        {
            let mut inner = self.inner.lock();
            inner.rows = rows;
            inner.monitor = Some(monitor);
            inner.cards.retain(|c| c.id != item.id);
            inner.cards.push(item.clone());
            // Erst wenn auch nebeneinander nichts mehr passt, fällt die älteste Karte weg.
            while inner.cards.len() > rows * columns {
                let old = inner.cards.remove(0);
                inner.timers.remove(&old.id);
            }
        }
        // Fenster existiert (vorgewärmt); gezeigt wird es, sobald die Seite ihre Größe meldet.
        let _ = wm::ensure(&knips().app, &spec());
        self.publish();
        self.schedule_auto_close(item.id);
    }

    pub fn dismiss(&self, id: Id) {
        let empty = {
            let mut inner = self.inner.lock();
            inner.cards.retain(|c| c.id != id);
            inner.timers.remove(&id);
            if inner.hovered == Some(id) {
                inner.hovered = None;
            }
            inner.cards.is_empty()
        };
        self.publish();
        if empty {
            std::thread::spawn(|| {
                std::thread::sleep(LEAVE);
                let cards = &knips().cards;
                let still = cards.inner.lock().cards.is_empty();
                if still {
                    cards.hide();
                }
            });
        }
    }

    pub fn dismiss_all(&self) {
        {
            let mut inner = self.inner.lock();
            inner.cards.clear();
            inner.timers.clear();
            inner.hovered = None;
        }
        self.publish();
        self.hide();
    }

    /// Bildschirme oder Taskleiste haben sich geändert: Karten neu verankern. Gibt es ihren Bildschirm nicht mehr,
    /// ziehen sie auf den mit der Maus um. Was auf einem kleineren nicht mehr passt, fällt weg, die ältesten zuerst.
    pub fn screens_changed(&self) {
        let (size, hit) = {
            let mut inner = self.inner.lock();
            let Some(before) = inner.monitor.take() else { return };
            let monitor = monitors::current(&before).unwrap_or_else(monitors::at_cursor);
            let (w, h) = wm::room(&monitor);
            let (rows, columns) = cards::grid(w, h);
            inner.rows = rows;
            inner.monitor = Some(monitor);
            while inner.cards.len() > rows * columns {
                let old = inner.cards.remove(0);
                inner.timers.remove(&old.id);
            }
            if inner.cards.is_empty() {
                return;
            }
            (inner.size, inner.hit.clone())
        };
        // Gleich an die neue Stelle; ändert sich das Raster, meldet die Seite danach ihre neue Größe.
        self.layout(size.0, size.1, hit);
        self.publish();
    }

    fn hide(&self) {
        self.inner.lock().visible = false;
        if let Some(w) = wm::get(&knips().app, LABEL) {
            let _ = w.hide();
        }
    }

    /// Während einer Video- oder Scroll-Aufnahme (`wm::set_capture_session`): Karten verschwinden, bleiben aber
    /// in der Liste; neue erscheinen erst danach.
    pub fn suspend(&self) {
        self.inner.lock().suspended = true;
        self.hide();
    }

    /// Nach der Aufnahme: vorhandene Karten wieder zeigen.
    pub fn resume(&self) {
        let (size, hit, any) = {
            let mut inner = self.inner.lock();
            inner.suspended = false;
            (inner.size, inner.hit.clone(), !inner.cards.is_empty())
        };
        if any {
            self.layout(size.0, size.1, hit);
        }
    }

    #[cfg(feature = "dev")]
    pub fn is_suspended(&self) -> bool {
        self.inner.lock().suspended
    }

    /// Die Maus ist auf eine Karte gegangen oder hat sie verlassen: Dann beginnt die Anzeigedauer von vorn.
    pub fn hover(&self, id: Option<Id>) {
        let ids: Vec<Id> = {
            let mut inner = self.inner.lock();
            if inner.hovered == id {
                return;
            }
            inner.hovered = id;
            if id.is_some() {
                return;
            }
            inner.cards.iter().map(|c| c.id).collect()
        };
        for id in ids {
            self.schedule_auto_close(id);
        }
    }

    /// Neue Anzeigedauer gilt sofort auch für Karten, die gerade stehen.
    pub fn reschedule_all(&self) {
        let ids: Vec<Id> = self.inner.lock().cards.iter().map(|c| c.id).collect();
        for id in ids {
            self.schedule_auto_close(id);
        }
    }

    fn schedule_auto_close(&self, id: Id) {
        let seconds = knips().settings.get().quick_access_auto_close();
        let generation = {
            let mut inner = self.inner.lock();
            inner.generation += 1;
            let g = inner.generation;
            if seconds == 0 {
                inner.timers.remove(&id);
                return;
            }
            inner.timers.insert(id, g);
            g
        };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds as u64));
            let cards = &knips().cards;
            if cards.inner.lock().timers.get(&id) != Some(&generation) {
                return;
            }
            // Unter der Maus bleibt sie stehen.
            if cards.under_mouse(id) {
                cards.schedule_auto_close(id);
            } else {
                cards.dismiss(id);
            }
        });
    }

    /// Aufnahmen haben sich geändert (neue Revision, gelöscht): Karten nachziehen.
    pub fn sync(&self, items: &[CaptureItem]) {
        let mut changed = false;
        let empty = {
            let mut inner = self.inner.lock();
            for card in inner.cards.iter_mut() {
                if let Some(fresh) = items.iter().find(|i| i.id == card.id) {
                    if fresh != card {
                        *card = fresh.clone();
                        changed = true;
                    }
                }
            }
            let before = inner.cards.len();
            inner.cards.retain(|c| items.iter().any(|i| i.id == c.id));
            changed |= before != inner.cards.len();
            inner.cards.is_empty() && before > 0
        };
        if changed {
            self.publish();
        }
        if empty {
            self.hide();
        }
    }

    /// Die Oberfläche meldet Panelgröße und klickbare Flächen → Fenster unten links verankern.
    pub fn layout(&self, width: f64, height: f64, hit: Vec<Rect>) {
        let (monitor, any, suspended) = {
            let mut inner = self.inner.lock();
            inner.size = (width, height);
            inner.hit = hit;
            (inner.monitor.clone().unwrap_or_else(monitors::at_cursor), !inner.cards.is_empty(), inner.suspended)
        };
        if suspended {
            return;
        }
        let Some(window) = wm::get(&knips().app, LABEL) else { return };
        if width < 1.0 || height < 1.0 {
            self.hide();
            return;
        }
        if !any {
            // Die letzte Karte gleitet gerade hinaus.
            return;
        }
        let s = wm::scale(&monitor);
        let margin = (cards::MARGIN * s).round() as i32;
        let h = (height * s).round() as i32;
        wm::place(&window, &monitor, (width, height), (monitor.work.x + margin, monitor.work.bottom() - margin - h));
        let first = {
            let mut inner = self.inner.lock();
            let first = !inner.visible;
            inner.visible = true;
            first
        };
        if first {
            wm::show(&window);
        }
    }

    /// Klickbare Fläche unter der Maus: erst die Karten der Reihe nach, dann der Knopf darüber.
    fn hit(&self, window: &WebviewWindow) -> Option<usize> {
        let origin = window.outer_position().ok()?;
        let (x, y) = monitors::cursor_pos();
        let inner = self.inner.lock();
        let s = wm::scale(inner.monitor.as_ref()?);
        let p = knips_core::geometry::Point::new((x - origin.x) as f64 / s, (y - origin.y) as f64 / s);
        inner.hit.iter().position(|r| r.contains(p))
    }

    /// Steht die Maus auf dieser Karte? Gefragt wird Windows, denn die Seite hält sie manchmal noch für da, wo sie vorhin war.
    fn under_mouse(&self, id: Id) -> bool {
        if !knips_platform::IS_REAL {
            return self.inner.lock().hovered == Some(id);
        }
        let place = wm::get(&knips().app, LABEL).filter(|_| self.is_visible()).and_then(|w| self.hit(&w));
        place.is_some_and(|n| self.inner.lock().cards.get(n).is_some_and(|c| c.id == id))
    }

    fn is_visible(&self) -> bool {
        self.inner.lock().visible
    }
}

/// Transparente Flächen des Kartenfensters lassen Klicks durch (Windows: WebView2 fängt sonst alles ab).
pub fn start_click_through() {
    if !knips_platform::IS_REAL {
        return;
    }
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("knips-cards-hit".into())
        .spawn(|| {
            let mut ignoring: Option<bool> = None;
            loop {
                std::thread::sleep(Duration::from_millis(40));
                let cards = &knips().cards;
                if !cards.is_visible() {
                    ignoring = None;
                    continue;
                }
                let Some(window) = wm::get(&knips().app, LABEL) else { continue };
                let ignore = cards.hit(&window).is_none();
                if ignoring != Some(ignore) {
                    let _ = window.set_ignore_cursor_events(ignore);
                    ignoring = Some(ignore);
                }
            }
        })
        .expect("Karten-Thread");
}
