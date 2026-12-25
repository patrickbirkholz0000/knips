//! Ablauf der Aufnahmen (`CaptureCoordinator.swift`): Standbild → Auswahl-Overlay → Aufnahme
//! anlegen → Zwischenablage, Karte, Editor.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use knips_core::geometry::IRect;
use knips_core::imageops;
use knips_core::links::CaptureSource;
use knips_core::settings::HotkeyAction;
use knips_core::RgbaImage;
use knips_platform::overlay::{self, Purpose, Selection};
use knips_platform::{capture, clipboard, monitors, Frozen, Monitor};
use parking_lot::Mutex;

use crate::app::knips;
use crate::crash::OnDrop;
use crate::promise::output_promise;
use crate::telemetry::count;
use crate::wm;

#[derive(Default)]
pub struct Coordinator {
    /// Zuletzt aufgenommener Bereich (Monitor + Rechteck, monitor-lokal) für „Letzten Bereich wiederholen“.
    last_area: Mutex<Option<(Monitor, IRect)>>,
    /// Ein Overlay wird gerade vorbereitet (Standbild läuft).
    preparing: AtomicBool,
    /// Eine Aufnahme ohne Overlay läuft (ganzer Bildschirm, letzter Bereich). Ein zweiter Auslöser in dieser Zeit —
    /// die Taste prellt oder wird doppelt gedrückt — ergäbe sonst zwei gleiche Aufnahmen in zwei Threads.
    still_in_flight: AtomicBool,
}

impl Coordinator {
    /// Aus Kürzel, Menü oder Taskleisten-Symbol. Kehrt sofort zurück; die Arbeit läuft in einem eigenen Thread.
    pub fn perform(&self, action: HotkeyAction) {
        self.perform_from(action, CaptureSource::User);
    }

    /// Wie `perform`, mit Quelle: Was ein knips://-Link auslöst, kommt nie von selbst in die Zwischenablage, und
    /// das Auswahl-Overlay nimmt ⏎ und Klicks erst nach der Schutzzeit an.
    pub fn perform_from(&self, action: HotkeyAction, source: CaptureSource) {
        std::thread::spawn(move || {
            if knips().quit.active() {
                knips().hud.show("Knips wird gerade beendet", "error");
                return;
            }
            let c = &knips().coordinator;
            match action {
                HotkeyAction::CaptureArea => c.capture_interactive(false, source),
                HotkeyAction::CaptureWindow => c.capture_interactive(true, source),
                HotkeyAction::CaptureFullscreen => c.capture_fullscreen(source),
                HotkeyAction::CaptureLastArea => c.capture_last_area(source),
                HotkeyAction::CaptureText => c.capture_text(source),
                HotkeyAction::CaptureScrolling => c.capture_scrolling(source),
                HotkeyAction::ToggleRecording => c.toggle_recording(source),
                HotkeyAction::PinClipboard => c.pin_clipboard(),
            }
        });
    }

    /// Standbild aller Bildschirme, dann Overlay. `on_result` bekommt Auswahl und Standbilder.
    fn present_overlay(
        &self,
        purpose: Purpose,
        window_mode: bool,
        source: CaptureSource,
        on_result: impl FnOnce(Selection, Vec<Frozen>) + Send + 'static,
    ) {
        if overlay::is_active() || knips().recording.is_busy() || self.preparing.swap(true, Ordering::SeqCst) {
            return;
        }
        // Zurücksetzen auch nach einem Absturz beim Standbild — sonst bliebe jede weitere Auswahl aus.
        let _preparing = OnDrop(|| self.preparing.store(false, Ordering::SeqCst));
        crate::menu::close(&knips().app);
        let result = (|| -> Result<()> {
            // Eigene Fenster gehören nicht ins Standbild (siehe `wm::conceal_for_still`). Ab Windows 10 2004 sind sie
            // nur für Aufnahmen verborgen und gleich wieder frei; davor bleiben sie unsichtbar, bis die Auswahl vorbei ist.
            let conceal = wm::conceal_for_still();
            let frozen = capture::freeze(&monitors::list());
            let conceal = if conceal.on_screen() {
                drop(conceal);
                None
            } else {
                Some(conceal)
            };
            let frozen = frozen?;
            #[cfg(feature = "dev")]
            crate::selftest_capture::after_freeze(&frozen);
            let windows = capture::windows();
            let kept = frozen.clone();
            overlay::present(
                frozen,
                windows,
                purpose,
                window_mode,
                source.arm_delay(),
                Box::new(move |selection| {
                    drop(conceal);
                    on_result(selection, kept)
                }),
            )
        })();
        if let Err(err) = result {
            report(&err);
        }
    }

    // ------------------------------------------------------------ Screenshot

    pub fn capture_interactive(&self, window_mode: bool, source: CaptureSource) {
        self.present_overlay(Purpose::Screenshot, window_mode, source, move |selection, frozen| {
            knips().coordinator.handle_screenshot(selection, &frozen, source);
        });
    }

    pub fn capture_fullscreen(&self, source: CaptureSource) {
        if overlay::is_active() || self.still_in_flight.swap(true, Ordering::SeqCst) {
            return;
        }
        let _in_flight = OnDrop(|| self.still_in_flight.store(false, Ordering::SeqCst));
        let monitor = monitors::at_cursor();
        let conceal = wm::conceal_for_still();
        let frozen = capture::freeze(std::slice::from_ref(&monitor));
        drop(conceal);
        match frozen {
            Ok(mut frozen) if !frozen.is_empty() => {
                knips().shutter();
                let f = frozen.remove(0);
                count("capture_fullscreen");
                self.finish(f.image, f.monitor.scale, &f.monitor, source);
            }
            Ok(_) => {}
            Err(err) => report(&err),
        }
    }

    fn handle_screenshot(&self, selection: Selection, frozen: &[Frozen], source: CaptureSource) {
        if matches!(selection, Selection::Cancelled) {
            return;
        }
        // Auslöser sofort beim Loslassen — die Arbeit danach läuft im Hintergrund weiter.
        knips().shutter();
        count(match &selection {
            Selection::Window { .. } => "capture_window",
            Selection::FullScreen { .. } => "capture_fullscreen",
            _ => "capture_area",
        });
        let still = |m: &Monitor| frozen.iter().find(|f| f.monitor.id == m.id);
        match selection {
            Selection::Cancelled => {}
            Selection::FullScreen { monitor } => {
                if let Some(f) = still(&monitor) {
                    self.finish(f.image.clone(), f.monitor.scale, &monitor, source);
                }
            }
            Selection::Area { monitor, rect } => {
                if let Some(image) = still(&monitor).and_then(|f| imageops::crop(&f.image, rect)) {
                    *self.last_area.lock() = Some((monitor.clone(), rect));
                    self.finish(image, monitor.scale, &monitor, source);
                }
            }
            Selection::Window { window, monitor } => {
                match capture::window_image(&window) {
                    Ok(image) => self.finish(image, monitor.scale, &monitor, source),
                    Err(err) => {
                        // Fallback: Ausschnitt aus dem Standbild.
                        log::warn!("Fensteraufnahme fehlgeschlagen ({err:#}), nehme Ausschnitt");
                        let local = window_local(&window.rect, &monitor);
                        if let Some(image) = still(&monitor).zip(local).and_then(|(f, r)| imageops::crop(&f.image, r)) {
                            self.finish(image, monitor.scale, &monitor, source);
                        }
                    }
                }
            }
        }
    }

    /// Nur Test-Sandbox: letzten Bereich setzen, ohne Maus.
    #[cfg(feature = "dev")]
    pub fn debug_set_last_area(&self, rect: IRect) {
        *self.last_area.lock() = Some((monitors::primary(), rect));
    }

    /// Gleicher Ausschnitt wie beim letzten Mal — ohne Overlay.
    pub fn capture_last_area(&self, source: CaptureSource) {
        if overlay::is_active() {
            return;
        }
        let last = self.last_area.lock().clone();
        let taken_before = last.is_some();
        // Bildschirm abgesteckt oder kleiner geworden: Einen halben Bereich nimmt Knips nicht stillschweigend auf.
        let still_there = last.and_then(|(before, rect)| {
            let now = monitors::current(&before)?;
            let whole = IRect::new(0, 0, now.rect.width, now.rect.height).intersection(&rect) == Some(rect);
            whole.then_some((now, rect))
        });
        let Some((monitor, rect)) = still_there else {
            let why = if taken_before { "Den letzten Bereich gibt es auf diesem Bildschirm nicht mehr" } else { "Noch kein Bereich aufgenommen" };
            knips().hud.show(why, "dashed");
            self.capture_interactive(false, source);
            return;
        };
        if self.still_in_flight.swap(true, Ordering::SeqCst) {
            return;
        }
        let _in_flight = OnDrop(|| self.still_in_flight.store(false, Ordering::SeqCst));
        let conceal = wm::conceal_for_still();
        let frozen = capture::freeze(std::slice::from_ref(&monitor));
        drop(conceal);
        match frozen {
            Ok(frozen) => {
                if let Some(image) = frozen.first().and_then(|f| imageops::crop(&f.image, rect)) {
                    knips().shutter();
                    count("capture_last_area");
                    self.finish(image, monitor.scale, &monitor, source);
                }
            }
            Err(err) => report(&err),
        }
    }

    /// Bereich wählen, dann scrollen — Knips setzt die Abschnitte zu einem langen Bild zusammen.
    pub fn capture_scrolling(&self, source: CaptureSource) {
        if knips().scroll.is_active() {
            knips().scroll.finish(true);
            return;
        }
        self.present_overlay(Purpose::Scroll, false, source, move |selection, _| {
            if let Some((monitor, rect)) = area_of(selection) {
                knips().scroll.begin(monitor, rect, source);
            }
        });
    }

    /// Bereich ziehen → erkannter Text in die Zwischenablage, keine Datei. Per Link erst nach „Text kopieren?“.
    pub fn capture_text(&self, source: CaptureSource) {
        self.present_overlay(Purpose::Text, false, source, move |selection, frozen| {
            let image = match &selection {
                Selection::Cancelled => None,
                Selection::Area { monitor, rect } => frozen.iter().find(|f| f.monitor.id == monitor.id).and_then(|f| imageops::crop(&f.image, *rect)),
                Selection::FullScreen { monitor } => frozen.iter().find(|f| f.monitor.id == monitor.id).map(|f| f.image.clone()),
                Selection::Window { window, monitor } => window_local(&window.rect, monitor)
                    .and_then(|r| frozen.iter().find(|f| f.monitor.id == monitor.id).and_then(|f| imageops::crop(&f.image, r))),
            };
            if let Some(image) = image {
                count("capture_text");
                copy_text_of(&image, source);
            }
        });
    }

    /// Legt die Aufnahme an. Kodieren und Schreiben laufen im Hintergrund; die Zwischenablage
    /// liefert die Bilddaten erst, wenn eine App sie anfragt.
    pub fn finish(&self, image: RgbaImage, scale: f64, monitor: &Monitor, source: CaptureSource) {
        let k = knips();
        let settings = k.settings.get();
        let original = Arc::new(image);
        let for_output = original.clone();
        let output = output_promise(&settings, scale, settings.image_format, move || Some(for_output.as_ref().clone()));
        let image = Arc::try_unwrap(original).unwrap_or_else(|a| a.as_ref().clone());
        match k.store.add_image(image, scale, Some(output.clone()), None) {
            Ok(item) => {
                // Per Link ausgelöst: nie von selbst in die Zwischenablage — kopieren geht über Karte oder Editor.
                if settings.copy_to_clipboard && source == CaptureSource::User {
                    // Noch unzensiert: nicht in den Zwischenablageverlauf (Win+V) und nicht in die Cloud. Mit der
                    // Kennung der Aufnahme, damit der Editor sie später durch die zensierte Fassung ersetzen kann.
                    if let Err(err) = clipboard::set_item_image(&item.id.to_string(), Arc::new(output), true) {
                        clipboard_busy(&err);
                    }
                }
                if settings.show_quick_access {
                    k.cards.show(item.clone(), monitor.clone());
                }
                if settings.open_editor_after_capture {
                    crate::commands::open_item(&k.app, item.id, None);
                }
            }
            Err(err) => report(&err),
        }
    }

    // ------------------------------------------------------------ Bildschirmaufnahme

    pub fn toggle_recording(&self, source: CaptureSource) {
        let recording = &knips().recording;
        if recording.is_busy() {
            // Läuft: speichern. Countdown: abbrechen.
            recording.stop(true);
            return;
        }
        // Windows N/KN ohne Media Feature Pack: kein Video — Hinweis statt Auswahl.
        if !knips_platform::media::available() {
            crate::recording::media_missing_hint();
            return;
        }
        self.present_overlay(Purpose::Recording, false, source, move |selection, _| {
            if let Some((monitor, rect)) = area_of(selection) {
                knips().recording.begin(monitor, rect, source);
            }
        });
    }

    // ------------------------------------------------------------ Sonstiges

    pub fn pin_clipboard(&self) {
        match clipboard::get_image() {
            Some((image, scale)) => {
                // So groß, wie das Bild gemeint ist: Eine Aufnahme in Bildschirmgröße wäre mit dem Faktor des
                // Bildschirms (200 %) nur halb so groß wie der aufgenommene Bereich. Fremde Bilder ohne Angabe
                // sind meist Bildschirmfotos dieses Rechners.
                let scale = scale.unwrap_or_else(|| monitors::at_cursor().scale);
                match knips().pins.pin(Arc::new(image), scale) {
                    Ok(()) => count("pin"),
                    Err(err) => report(&err),
                }
            }
            None => knips().hud.show("Kein Bild in der Zwischenablage", "error"),
        }
    }

    pub fn open_image_file(&self) {
        use tauri_plugin_dialog::DialogExt;
        let k = knips();
        let picked = k
            .app
            .dialog()
            .file()
            .set_title("Bild zum Bearbeiten öffnen")
            .add_filter("Bilder", &knips_core::imageops::IMAGE_EXTENSIONS)
            .blocking_pick_file();
        let Some(path) = picked.and_then(|p| p.into_path().ok()) else { return };
        match k.store.import_image(&path) {
            Ok(item) => crate::commands::open_item(&k.app, item.id, None),
            Err(err) => k.alert("Bild lässt sich nicht öffnen", &format!("{err:#}")),
        }
    }
}

/// Text eines Bildes erkennen und kopieren (mit Einblendung wie auf dem Mac). Per Link erfasster Text kommt erst
/// nach der Rückfrage „Text kopieren?“ in die Zwischenablage.
pub fn copy_text_of(image: &RgbaImage, source: CaptureSource) {
    let k = knips();
    match text_of(image) {
        // Nicht „Kein Text gefunden“: Erkannt wurde gar nichts, weil die Texterkennung nicht lief.
        Err(err) => {
            log::error!("Texterkennung fehlgeschlagen: {err:#}");
            k.hud.show("Text nicht lesbar – Texterkennung fehlgeschlagen", "error");
        }
        Ok(text) if text.is_empty() => k.hud.show("Kein Text gefunden", "search"),
        Ok(text) if source == CaptureSource::Link => k.links.ask_text(text),
        Ok(text) => copy_text(&text),
    }
}

/// Erkannter Text eines Bildes in Lesereihenfolge (leer = keiner gefunden).
pub fn text_of(image: &RgbaImage) -> Result<String> {
    Ok(knips_core::textlayout::plain_text(&knips_platform::ocr::recognize(image)?))
}

/// Text in die Zwischenablage, mit Einblendung.
pub fn copy_text(text: &str) {
    match clipboard::set_text(text) {
        Ok(()) => {
            let n = text.lines().count();
            knips().hud.show(format!("Text kopiert · {n} Zeile{}", if n == 1 { "" } else { "n" }), "text");
        }
        Err(err) => clipboard_busy(&err),
    }
}

/// Kopieren ging nicht (ein anderes Programm hält die Zwischenablage fest): sagen, statt Erfolg zu melden —
/// sonst fügt man den alten Inhalt ein, ohne es zu merken.
pub fn clipboard_busy(err: &anyhow::Error) {
    log::error!("Zwischenablage: {err:#}");
    knips().hud.show("Nicht kopiert – die Zwischenablage ist gerade belegt", "error");
}

/// Fenster-Rechteck (global) → monitor-lokal, auf den Monitor begrenzt.
fn window_local(rect: &IRect, monitor: &Monitor) -> Option<IRect> {
    rect.offset(-monitor.rect.x, -monitor.rect.y).intersection(&IRect::new(0, 0, monitor.rect.width, monitor.rect.height))
}

/// Auswahl → (Monitor, monitor-lokaler Bereich) für Aufnahme und Scroll-Screenshot.
fn area_of(selection: Selection) -> Option<(Monitor, IRect)> {
    match selection {
        Selection::Cancelled => None,
        Selection::Area { monitor, rect } => Some((monitor, rect)),
        Selection::FullScreen { monitor } => {
            let r = IRect::new(0, 0, monitor.rect.width, monitor.rect.height);
            Some((monitor, r))
        }
        Selection::Window { window, monitor } => window_local(&window.rect, &monitor).map(|r| (monitor, r)),
    }
}

fn report(err: &anyhow::Error) {
    knips().alert("Aufnahme fehlgeschlagen", &format!("{err:#}"));
}
