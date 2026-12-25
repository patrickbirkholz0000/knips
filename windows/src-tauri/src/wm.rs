//! Fenster anlegen, platzieren, zeigen. Alle Knips-Fenster sind Web-Fenster derselben Seite
//! (`index.html#/<ansicht>`), nur das Auswahl-Overlay und die Aufnahmerahmen sind nativ.

#[cfg(feature = "dev")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use anyhow::Result;
use knips_platform::{monitors, IRect, Monitor};
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::paths;

#[derive(Clone)]
pub struct Spec {
    pub label: String,
    pub route: String,
    pub title: String,
    /// Logische Pixel.
    pub size: (f64, f64),
    pub min_size: Option<(f64, f64)>,
    pub max_size: Option<(f64, f64)>,
    /// Normales Fenster mit Titelleiste (Editor, Einstellungen, Verlauf).
    pub decorated: bool,
    pub dark: bool,
    pub resizable: bool,
    /// Darf den Fokus bekommen. Karten, Einblendung und Leisten nicht — sonst verliert die App,
    /// in der gearbeitet wird, beim Erscheinen den Fokus.
    pub focusable: bool,
    /// WebView2 im InPrivate-Modus: nichts landet im Festplatten-Cache (`EBWebView`) — dort lägen
    /// sonst Originale, Vorschaubilder und Videos, die die Fenster über das Asset-Protokoll laden.
    /// Immer an; nur der Selbsttest schaltet es zum Vergleich ab.
    pub incognito: bool,
}

impl Spec {
    /// Rahmenloses, transparentes Schwebefenster (Menü, Karten, Einblendung, Leisten, Pins).
    pub fn floating(label: &str, route: &str, size: (f64, f64)) -> Self {
        Self {
            label: label.into(),
            route: route.into(),
            title: "Knips".into(),
            size,
            min_size: None,
            max_size: None,
            decorated: false,
            dark: true,
            resizable: false,
            focusable: false,
            incognito: true,
        }
    }

    pub fn window(label: &str, route: &str, title: &str, size: (f64, f64)) -> Self {
        Self {
            label: label.into(),
            route: route.into(),
            title: title.into(),
            size,
            min_size: None,
            max_size: None,
            decorated: true,
            dark: false,
            resizable: true,
            focusable: true,
            incognito: true,
        }
    }
}

pub fn get(app: &AppHandle, label: &str) -> Option<WebviewWindow> {
    app.get_webview_window(label)
}

/// Vorhandenes Fenster holen oder unsichtbar anlegen.
pub fn ensure(app: &AppHandle, spec: &Spec) -> Result<WebviewWindow> {
    if let Some(w) = app.get_webview_window(&spec.label) {
        return Ok(w);
    }
    let url = WebviewUrl::App(format!("index.html#/{}", spec.route.trim_start_matches('/')).into());
    let mut b = WebviewWindowBuilder::new(app, &spec.label, url)
        .title(&spec.title)
        .inner_size(spec.size.0, spec.size.1)
        .visible(false)
        .resizable(spec.resizable)
        .decorations(spec.decorated)
        // HTML-Ziehen startet natives Herausziehen (`item_start_drag`); Tauris Dateiablage würde stören.
        .disable_drag_drop_handler()
        .incognito(spec.incognito);
    if let Some((w, h)) = spec.min_size {
        b = b.min_inner_size(w, h);
    }
    if let Some((w, h)) = spec.max_size {
        b = b.max_inner_size(w, h);
    }
    if spec.dark {
        b = b.theme(Some(tauri::Theme::Dark));
    }
    if !spec.decorated {
        b = b
            .transparent(true)
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .focused(false)
            .focusable(spec.focusable)
            .maximizable(false)
            .minimizable(false);
    }
    let window = b.build()?;
    apply_capture_policy(&window);
    Ok(window)
}

// ---------------------------------------------------------------- Aufnahmen und Bildschirmübertragungen
//
// Knips-Fenster sind für andere Apps (Teams, Discord, OBS …) sichtbar wie jedes andere Fenster. Aus Knips'
// eigenen Bildern und Videos bleiben sie trotzdem heraus (wie der Content-Filter auf dem Mac):
// - Standbild: `conceal_for_still` nimmt sie kurz heraus (ab Windows 10 2004 nur für Aufnahmen, auf dem
//   Bildschirm ändert sich nichts).
// - Video und Scroll-Screenshot: `set_capture_session` schließt sie aus, solange die Aufnahme läuft; Karten und
//   Menü verschwinden dafür ganz.
// - Was zur Aufnahme selbst gehört (`CAPTURE_CHROME`, dazu Overlay und Rahmen im Plattform-Teil), ist immer
//   ausgeschlossen.
// - Einstellung „In Bildschirmübertragungen verbergen“ (`hide_from_screen_sharing`): alle Fenster immer aus.
// - Verborgene Fenster bleiben nach einem Ausschluss ausgeschlossen, bis sie erscheinen (`show`): Windows zeigte sie sonst
//   manchmal als weiße Fläche in Aufnahmen. Fenster deshalb immer über `show` bzw. `present` zeigen.
// Vor Windows 10 2004 wirkt der Ausschluss nicht (`capture::exclusion_supported`); dann werden Fenster für ein
// Standbild verhüllt, und in Videos können eigene Fenster erscheinen.

/// Fenster, die zur Aufnahme selbst gehören und nie in einem Bild oder Video landen dürfen: Einblendung,
/// Aufnahme-Leiste, Countdown, Scroll-Leiste.
pub const CAPTURE_CHROME: [&str; 4] = [crate::hud::LABEL, crate::recording::CONTROLS, crate::recording::COUNTDOWN, crate::scroll::PANEL];

/// Laufende Video- bzw. Scroll-Aufnahme (Bits von `Session`): eigene Fenster sind so lange ausgeschlossen.
static CAPTURE_SESSION: AtomicU8 = AtomicU8::new(0);

/// Standbilder, die gerade entstehen: So lange sind alle Fenster ausgeschlossen, auch eins, das jetzt erst erscheint (die
/// Karte der Aufnahme davor).
static STILLS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    Recording = 1,
    Scroll = 2,
}

/// Selbsttest `sharing`: in der Sandbox ausschließen wie in der echten App (sonst bleiben dort alle Fenster
/// sichtbar, damit die Selbsttests sie fotografieren können).
#[cfg(feature = "dev")]
static SANDBOX_EXCLUSION: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "dev")]
pub fn set_sandbox_exclusion(on: bool) {
    SANDBOX_EXCLUSION.store(on, Ordering::SeqCst);
}

fn sandbox() -> bool {
    #[cfg(feature = "dev")]
    if SANDBOX_EXCLUSION.load(Ordering::SeqCst) {
        return false;
    }
    paths::test_root().is_some()
}

/// Soll das Fenster `label` gerade aus allen Aufnahmen ausgeschlossen sein?
pub fn excluded_from_capture(label: &str) -> bool {
    if STILLS.load(Ordering::SeqCst) != 0 {
        return true;
    }
    if sandbox() {
        return false;
    }
    let hide_all = crate::app::try_knips().is_some_and(|k| k.settings.get().hide_from_screen_sharing);
    hide_all || CAPTURE_CHROME.contains(&label) || CAPTURE_SESSION.load(Ordering::SeqCst) != 0
}

/// Ausschluss eines Fensters nach den Regeln oben setzen.
pub fn apply_capture_policy(window: &WebviewWindow) {
    let Some(h) = hwnd(window) else { return };
    // Ändert sich die Regel währenddessen auf einem anderen Thread, gilt die neue.
    loop {
        let exclude = excluded_from_capture(window.label());
        knips_platform::capture::exclude_from_capture(h, exclude);
        if excluded_from_capture(window.label()) == exclude {
            return;
        }
    }
}

/// Nach einer Änderung (Einstellung, Beginn/Ende einer Aufnahme): alle offenen Fenster neu einstellen.
pub fn apply_capture_policy_all(app: &AppHandle) {
    for window in app.webview_windows().values() {
        apply_capture_policy(window);
    }
}

/// Beginn/Ende einer Video- oder Scroll-Aufnahme: eigene Fenster so lange ausschließen; Karten und Menü
/// verschwinden beim Beginn (auch vor Windows 10 2004, wo der Ausschluss nicht wirkt) und Karten kommen danach
/// wieder. Laufen beide, gilt das bis zum Ende der letzten.
pub fn set_capture_session(who: Session, active: bool) {
    let Some(k) = crate::app::try_knips() else { return };
    let bit = who as u8;
    let before = if active { CAPTURE_SESSION.fetch_or(bit, Ordering::SeqCst) } else { CAPTURE_SESSION.fetch_and(!bit, Ordering::SeqCst) };
    let after = if active { before | bit } else { before & !bit };
    if (before != 0) == (after != 0) {
        return;
    }
    if active {
        crate::menu::close(&k.app);
        k.cards.suspend();
    }
    apply_capture_policy_all(&k.app);
    if !active {
        k.cards.resume();
    }
}

/// Solange es lebt, fehlen alle Knips-Fenster in Standbildern.
pub struct StillConceal {
    app: Option<AppHandle>,
    /// Vor Windows 10 2004: verhüllte Fenster.
    cloaked: Vec<isize>,
}

impl StillConceal {
    /// Ab Windows 10 2004 sind die Fenster nur für Aufnahmen verborgen, auf dem Bildschirm unverändert — dann
    /// gleich nach dem Standbild freigeben. Davor sind sie unsichtbar und bleiben es, bis die Auswahl vorbei
    /// ist (das Overlay zeigt ohnehin das Standbild).
    pub fn on_screen(&self) -> bool {
        knips_platform::capture::exclusion_supported()
    }
}

impl Drop for StillConceal {
    fn drop(&mut self) {
        STILLS.fetch_sub(1, Ordering::SeqCst);
        knips_platform::capture::reveal_after_capture(&self.cloaked);
        // Alle, auch Fenster, die währenddessen erst erschienen sind.
        if let Some(app) = self.app.take() {
            let all = app.clone();
            let _ = app.run_on_main_thread(move || apply_capture_policy_all(&all));
        }
    }
}

/// Alle Knips-Fenster (Karten, Menü, Pins, Editor, Einstellungen …) für ein Standbild aus dem Bild nehmen —
/// Knips' eigene Bilder zeigen nie Knips.
pub fn conceal_for_still() -> StillConceal {
    STILLS.fetch_add(1, Ordering::SeqCst);
    let mut conceal = StillConceal { app: crate::app::try_knips().map(|k| k.app.clone()), cloaked: Vec::new() };
    if let Some(app) = &conceal.app {
        let handles: Vec<isize> = app.webview_windows().values().filter_map(hwnd).collect();
        conceal.cloaked = knips_platform::capture::conceal_for_capture(&handles);
    }
    conceal
}

pub fn hwnd(window: &WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        window.hwnd().ok().map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// Fenster auf einem Monitor platzieren: Größe in logischen Pixeln, Ursprung physisch.
pub fn place(window: &WebviewWindow, monitor: &Monitor, logical: (f64, f64), origin: (i32, i32)) {
    let size = PhysicalSize::new((logical.0 * monitor.scale).round() as u32, (logical.1 * monitor.scale).round() as u32);
    // Erst auf den Zielmonitor schieben (Windows passt die Größe beim DPI-Wechsel an), dann Größe setzen.
    let _ = window.set_position(PhysicalPosition::new(origin.0, origin.1));
    let _ = window.set_size(size);
    let _ = window.set_position(PhysicalPosition::new(origin.0, origin.1));
}

/// Nach einem Umbau der Bildschirme: Liegt vom Fenster kaum noch etwas im Sichtbaren, zurück in den nächsten
/// Arbeitsbereich.
pub fn pull_in(window: &WebviewWindow) {
    let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) else { return };
    let work_areas: Vec<IRect> = monitors::list().iter().map(|m| m.work).collect();
    if let Some(r) = IRect::new(pos.x, pos.y, size.width as i32, size.height as i32).pulled_in(&work_areas) {
        log::info!("Fenster {} zurückgeholt: {},{} → {},{}", window.label(), pos.x, pos.y, r.x, r.y);
        let _ = window.set_position(PhysicalPosition::new(r.x, r.y));
    }
}

/// Mittig auf dem Monitor mit der Maus, die Titelleiste immer erreichbar.
pub fn center_on_cursor_monitor(window: &WebviewWindow, logical: (f64, f64)) {
    let m = monitors::at_cursor();
    let origin = |w: i32, h: i32| (m.work.x + (m.work.width - w) / 2, m.work.y + ((m.work.height - h) / 2).max(0));
    place(window, &m, logical, origin((logical.0 * m.scale) as i32, (logical.1 * m.scale) as i32));
    // Mit Titelleiste und Rahmen ist das Fenster größer als sein Inhalt.
    if let Ok(outer) = window.outer_size() {
        let (x, y) = origin(outer.width as i32, outer.height as i32);
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
}

/// Normales Fenster öffnen, mittig auf dem Bildschirm mit der Maus. Gibt es das Fenster schon, kommt es nach vorn. Auf kleinen und
/// stark skalierten Bildschirmen (1080p mit 175 %: 569 Punkte Höhe) wird es kleiner als gewünscht: höchstens 90 % des Platzes.
pub fn open(app: &AppHandle, mut spec: Spec) -> Result<WebviewWindow> {
    if let Some(w) = get(app, &spec.label) {
        present(&w);
        return Ok(w);
    }
    let (ww, wh) = monitors::at_cursor().work_points();
    let fit = |(w, h): (f64, f64)| (w.min(ww * 0.9), h.min(wh * 0.9));
    spec.size = fit(spec.size);
    spec.min_size = spec.min_size.map(fit);
    let window = ensure(app, &spec)?;
    center_on_cursor_monitor(&window, spec.size);
    present(&window);
    Ok(window)
}

/// Fenster zeigen. In Aufnahmen anderer Apps darf es erst, wenn es zu sehen ist (`capture::exclude_from_capture`): deshalb auf dem
/// Hauptthread, also nach dem Zeigen.
pub fn show(window: &WebviewWindow) {
    let _ = window.show();
    let shown = window.clone();
    let _ = window.run_on_main_thread(move || apply_capture_policy(&shown));
}

/// Normales Fenster zeigen und nach vorn holen.
pub fn present(window: &WebviewWindow) {
    let _ = window.unminimize();
    show(window);
    let _ = window.set_focus();
    if let Some(h) = hwnd(window) {
        knips_platform::shell::activate(h);
    }
}

/// Globales physisches Rechteck eines monitor-lokalen Bereichs.
pub fn global(monitor: &Monitor, local: IRect) -> IRect {
    local.offset(monitor.rect.x, monitor.rect.y)
}
