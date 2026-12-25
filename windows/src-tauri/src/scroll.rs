//! Scroll-Screenshot (`ScrollCaptureController` in ScrollCapture.swift): Bereich wählen → während
//! des Scrollens alle 0,15 s aufnehmen → „Fertig“ setzt zusammen. Bei `stitch::MAX_HEIGHT` Pixeln
//! endet die Aufnahme von selbst (mit Hinweis).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use knips_core::geometry::IRect;
use knips_core::links::CaptureSource;
use knips_core::stitch::{Handoff, Returned, ScrollStitcher};
use knips_platform::capture::RegionCapturer;
use knips_platform::overlay::{FrameColor, FrameWindow};
use knips_platform::Monitor;
use parking_lot::Mutex;
use serde::Serialize;

use crate::app::knips;
use crate::wm;

pub const PANEL: &str = "scroll-controls";
const PANEL_SIZE: (f64, f64) = (380.0, 48.0);
/// So lange darf der Bildschirm hintereinander kein Bild liefern (Rückfrage von Windows mit abgedunkeltem Bildschirm,
/// Sperrbildschirm), dann endet die Aufnahme mit dem, was da ist.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ScrollState {
    pub active: bool,
    pub sections: usize,
    pub output_height: u32,
}

#[derive(Default)]
struct Inner {
    /// Stitcher, Monitor und Auslöser der Sitzung. Der Aufnahme-Thread nimmt den Stitcher für jedes Bild heraus —
    /// `Handoff` sorgt dafür, dass „Fertig“ in genau diesem Moment trotzdem speichert.
    session: Handoff<ScrollStitcher, (Monitor, CaptureSource)>,
    /// Stand für die Leiste — auch während der Stitcher unterwegs ist.
    sections: usize,
    height: u32,
    scale: f64,
    /// Aufgenommener Bildschirm, wie er beim Start war (`screens_changed`).
    monitor: Option<Monitor>,
    frame: Option<FrameWindow>,
    stop: Option<Arc<AtomicBool>>,
}

/// Threads, die noch aufnehmen oder zusammensetzen.
static WORKING: AtomicUsize = AtomicUsize::new(0);

struct Working;

impl Working {
    fn start() -> Self {
        WORKING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        WORKING.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub struct Scroll {
    inner: Arc<Mutex<Inner>>,
}

impl Scroll {
    pub fn is_active(&self) -> bool {
        self.inner.lock().session.is_active()
    }

    /// Wie `is_active`, auch noch nach „Fertig“: bis das Bild zusammengesetzt und an die Ablage übergeben ist.
    pub fn is_busy(&self) -> bool {
        self.is_active() || WORKING.load(Ordering::SeqCst) > 0
    }

    pub fn state(&self) -> ScrollState {
        let inner = self.inner.lock();
        let settings = knips().settings.get();
        let factor = settings.output_factor(if inner.scale > 0.0 { inner.scale } else { 1.0 }, settings.image_format);
        // Höhe so, wie sie in der gespeicherten Datei herauskommt (1× oder volle Auflösung).
        ScrollState { active: inner.session.is_active(), sections: inner.sections, output_height: (inner.height as f64 * factor) as u32 }
    }

    fn publish(&self) {
        knips().emit("scroll-state", self.state());
    }

    /// `rect`: monitor-lokal, physische Pixel.
    pub fn begin(&self, monitor: Monitor, rect: IRect, source: CaptureSource) {
        let stop = Arc::new(AtomicBool::new(false));
        let global = wm::global(&monitor, rect);
        let session = {
            let mut inner = self.inner.lock();
            let Some(session) = inner.session.begin((monitor.clone(), source)) else { return };
            inner.sections = 0;
            inner.height = 0;
            inner.scale = monitor.scale;
            inner.monitor = Some(monitor.clone());
            inner.stop = Some(stop.clone());
            inner.frame = FrameWindow::show(global, FrameColor::Scroll).ok();
            session
        };
        // Karten und Menü weg, eigene Fenster aus den Ausschnitten (bis `finish`).
        wm::set_capture_session(wm::Session::Scroll, true);
        self.show_controls(&monitor, global);
        self.publish();
        let shared = self.inner.clone();
        let working = Working::start();
        std::thread::spawn(move || {
            let _working = working;
            let mut capturer = match RegionCapturer::new(&monitor, rect) {
                Ok(c) => c,
                Err(err) => {
                    knips().scroll.finish(false);
                    knips().alert("Scroll-Screenshot fehlgeschlagen", &format!("{err:#}"));
                    return;
                }
            };
            let mut failing: Option<Instant> = None;
            while !stop.load(Ordering::SeqCst) {
                let image = match capturer.grab() {
                    Ok(image) => {
                        failing = None;
                        Some(image)
                    }
                    Err(err) if failing.get_or_insert_with(Instant::now).elapsed() < PATIENCE => {
                        log::debug!("Scroll-Aufnahme: {err:#}");
                        None
                    }
                    Err(err) => {
                        log::warn!("Scroll-Aufnahme beendet, seit {} s kein Bild: {err:#}", PATIENCE.as_secs());
                        let k = knips();
                        k.scroll.finish(true);
                        k.hud.show("Scroll-Aufnahme beendet – der Bildschirm ließ sich nicht mehr aufnehmen", "error");
                        return;
                    }
                };
                if let Some(image) = image {
                    // Vergleichen und Anhängen (bei 4K-Bereichen ~0,1 s pro Bild) ohne die Sperre lange zu halten:
                    // Der Stitcher ist solange bei diesem Thread.
                    let Some(taken) = shared.lock().session.take(session) else { return };
                    let stitcher = match taken {
                        None => ScrollStitcher::new(image),
                        Some(mut s) => {
                            s.add(image);
                            s
                        }
                    };
                    let (full, sections, height) = (stitcher.is_full(), stitcher.sections(), stitcher.height);
                    let mut inner = shared.lock();
                    match inner.session.give_back(session, stitcher) {
                        Returned::Kept => {
                            inner.sections = sections;
                            inner.height = height;
                        }
                        // „Fertig“ kam, während dieses Bild angehängt wurde. Der Stitcher lag nicht dort, wo `finish`
                        // ihn sucht — bis 1.0.2 ging der ganze Scroll-Screenshot damit still verloren.
                        Returned::Save(stitcher, target) => {
                            drop(inner);
                            save(stitcher, target);
                            return;
                        }
                        Returned::Dropped => return,
                    }
                    drop(inner);
                    knips().scroll.publish();
                    // Höchstlänge erreicht: von selbst fertig (mehr kann der Editor nicht darstellen).
                    if full {
                        let k = knips();
                        k.scroll.finish(true);
                        let max = knips_core::stitch::MAX_HEIGHT;
                        k.hud.show(format!("Scroll-Screenshot fertig · Höchstlänge {} {:03} px erreicht", max / 1000, max % 1000), "check");
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        });
    }

    pub fn finish(&self, save_result: bool) {
        let done = {
            let mut inner = self.inner.lock();
            if let Some(stop) = inner.stop.take() {
                stop.store(true, Ordering::SeqCst);
            }
            inner.frame = None;
            // `None` trotz Speichern: nichts aufgenommen — oder der Aufnahme-Thread hängt gerade ein Bild an und
            // speichert selbst, sobald er fertig ist.
            inner.session.finish(save_result)
        };
        if let Some(w) = wm::get(&knips().app, PANEL) {
            let _ = w.hide();
        }
        wm::set_capture_session(wm::Session::Scroll, false);
        self.publish();
        if let Some((stitcher, target)) = done {
            save(stitcher, target);
        }
    }

    /// Bildschirm abgesteckt oder anders eingestellt: Der Bereich stimmt nicht mehr — mit dem beenden, was da ist.
    pub fn screens_changed(&self) {
        let before = {
            let inner = self.inner.lock();
            inner.monitor.clone().filter(|_| inner.session.is_active())
        };
        let Some(before) = before else { return };
        if knips_platform::monitors::current(&before).is_some_and(|m| m.rect == before.rect && m.scale == before.scale) {
            return;
        }
        self.finish(true);
        knips().hud.show("Bildschirme geändert – Scroll-Aufnahme beendet", "error");
    }

    fn show_controls(&self, monitor: &Monitor, area: IRect) {
        let Ok(window) = wm::ensure(&knips().app, &wm::Spec::floating(PANEL, "scroll-controls", PANEL_SIZE)) else { return };
        let s = wm::scale(monitor);
        let (w, h) = ((PANEL_SIZE.0 * s) as i32, (PANEL_SIZE.1 * s) as i32);
        let gap = (12.0 * s) as i32;
        let work = monitor.work;
        let mut x = area.x + (area.width - w) / 2;
        let mut y = area.bottom() + gap;
        if y + h > work.bottom() - (4.0 * s) as i32 {
            y = (area.y - h - gap).max(work.y + (4.0 * s) as i32);
        }
        x = x.clamp(work.x + (8.0 * s) as i32, work.right() - w - (8.0 * s) as i32);
        wm::place(&window, monitor, PANEL_SIZE, (x, y));
        wm::show(&window);
    }
}

/// Zusammensetzen und als Aufnahme ablegen (eigener Thread: ein langes Bild braucht einen Moment).
fn save(stitcher: ScrollStitcher, (monitor, source): (Monitor, CaptureSource)) {
    crate::telemetry::count("capture_scroll");
    let working = Working::start();
    std::thread::spawn(move || {
        let _working = working;
        let image = stitcher.into_image();
        let k = knips();
        k.shutter();
        k.coordinator.finish(image, monitor.scale, &monitor, source);
    });
}
