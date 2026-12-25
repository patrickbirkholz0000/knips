//! Fenster anlegen, platzieren, zeigen. Alle Knips-Fenster sind Web-Fenster derselben Seite
//! (`index.html#/<ansicht>`), nur das Auswahl-Overlay und die Aufnahmerahmen sind nativ.

use std::collections::BTreeMap;
#[cfg(feature = "dev")]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};

use anyhow::Result;
use knips_core::textsize;
use knips_platform::{monitors, system, IRect, Monitor};
use parking_lot::Mutex;
use tauri::{
    AppHandle, LogicalUnit, Manager, PhysicalPosition, PhysicalSize, PixelUnit, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowSizeConstraints,
};

use crate::paths;

#[derive(Clone)]
pub struct Spec {
    pub label: String,
    pub route: String,
    pub title: String,
    /// Punkte der Seite (`scale`).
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
    // Tauri rechnet mit der Skalierung des Bildschirms, aber ohne die Textgröße.
    let monitor = monitors::at_cursor();
    let page = Page { grown: growth(&spec.label, &monitor), min: spec.min_size, max: spec.max_size };
    let mut b = WebviewWindowBuilder::new(app, &spec.label, url)
        .title(&spec.title)
        .inner_size(spec.size.0 * page.grown, spec.size.1 * page.grown)
        .inner_size_constraints(page.limits(&monitor))
        .visible(false)
        .resizable(spec.resizable)
        .decorations(spec.decorated)
        // HTML-Ziehen startet natives Herausziehen (`item_start_drag`); Tauris Dateiablage würde stören.
        .disable_drag_drop_handler()
        .incognito(spec.incognito);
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
    PAGES.lock().insert(spec.label.clone(), page);
    set_page_scale(&window, window.scale_factor().unwrap_or(monitor.scale) * page.grown);
    apply_capture_policy(&window);
    Ok(window)
}

// ---------------------------------------------------------------- Maßstab
//
// Ein Punkt der Seiten (CSS-Pixel) ist so groß wie bei Windows üblich: Skalierung des Bildschirms mal Textgröße (Einstellungen →
// Barrierefreiheit). WebView2 rechnet von sich aus genauso, die Fenster aber nicht: Bei größerem Text waren Menü, Karten und
// Einstellungen deshalb abgeschnitten. Knips setzt den Maßstab der Seiten selbst und lässt die Fenster mitwachsen, höchstens so
// weit, wie der Bildschirm reicht (`textsize::factor`). Angepinnte Bilder bleiben so groß wie auf dem Bildschirm.

/// Textgröße, nach der sich alle Fenster richten (Bits); 0 = noch nicht gelesen.
static TEXT: AtomicU64 = AtomicU64::new(0);

/// Was Knips von jedem Fenster weiß.
static PAGES: Mutex<BTreeMap<String, Page>> = Mutex::new(BTreeMap::new());

#[derive(Clone, Copy)]
struct Page {
    /// Um wie viel das Fenster gerade mitgewachsen ist.
    grown: f64,
    /// Kleinste und größte Größe, in Punkten der Seite.
    min: Option<(f64, f64)>,
    max: Option<(f64, f64)>,
}

impl Page {
    fn of(label: &str) -> Self {
        PAGES.lock().get(label).copied().unwrap_or(Self { grown: 1.0, min: None, max: None })
    }

    /// Dieselben Grenzen für das Fenster, die kleinste nie größer als der Bildschirm.
    fn limits(&self, monitor: &Monitor) -> WindowSizeConstraints {
        let unit = |points: f64| PixelUnit::Logical(LogicalUnit::new(points * self.grown));
        let min = self.min.map(|size| within(size, monitor));
        WindowSizeConstraints {
            min_width: min.map(|(w, _)| unit(w)),
            min_height: min.map(|(_, h)| unit(h)),
            max_width: self.max.map(|(w, _)| unit(w)),
            max_height: self.max.map(|(_, h)| unit(h)),
        }
    }
}

fn text() -> f64 {
    match TEXT.load(Ordering::SeqCst) {
        0 => {
            let now = system::text_scale();
            TEXT.store(now.to_bits(), Ordering::SeqCst);
            now
        }
        bits => f64::from_bits(bits),
    }
}

/// Um wie viel ein Fenster auf diesem Bildschirm mitwächst.
fn growth(label: &str, monitor: &Monitor) -> f64 {
    if label.starts_with("pin-") { 1.0 } else { textsize::factor(text(), monitor.work_points()) }
}

/// Pixel je Punkt der Seiten auf diesem Bildschirm (außer in angepinnten Bildern).
pub fn scale(monitor: &Monitor) -> f64 {
    monitor.scale * growth("", monitor)
}

/// Arbeitsbereich in Punkten der Seiten.
pub fn room(monitor: &Monitor) -> (f64, f64) {
    let s = scale(monitor);
    (monitor.work.width as f64 / s, monitor.work.height as f64 / s)
}

/// Größe in Punkten, höchstens 90 % des Bildschirms: Titelleiste und Rand kommen noch dazu.
fn within(size: (f64, f64), monitor: &Monitor) -> (f64, f64) {
    let (w, h) = room(monitor);
    (size.0.min(w * 0.9), size.1.min(h * 0.9))
}

/// Das Fenster liegt auf diesem Bildschirm und wächst dort um `grown` mit: Maßstab der Seite und Grenzen der Größe anpassen.
fn fit_page(window: &WebviewWindow, monitor: &Monitor, grown: f64) {
    let before = Page::of(window.label());
    let page = Page { grown, ..before };
    PAGES.lock().insert(window.label().to_string(), page);
    set_page_scale(window, monitor.scale * grown);
    // Neue Grenzen heben „Maximiert“ auf.
    if grown != before.grown && (page.min.is_some() || page.max.is_some()) && !window.is_maximized().unwrap_or(false) {
        let _ = window.set_size_constraints(page.limits(monitor));
    }
}

/// Das Fenster liegt jetzt auf einem Bildschirm mit dieser Skalierung. Seine Größe hat Tauri schon angepasst.
pub fn scale_changed(label: &str, monitor_scale: f64) {
    if let Some(window) = crate::app::try_knips().and_then(|k| get(&k.app, label)) {
        set_page_scale(&window, monitor_scale * Page::of(label).grown);
    }
}

pub fn forget(label: &str) {
    PAGES.lock().remove(label);
}

/// Vielleicht steht in Windows eine andere Textgröße: Offene Fenster wachsen oder schrumpfen mit. Karten, Menü und was zur Aufnahme
/// gehört, bekommen Lage und Größe ohnehin jedes Mal neu (`place`).
pub fn text_scale_changed(app: &AppHandle) {
    let (before, now) = (text(), system::text_scale());
    if now == before {
        return;
    }
    log::info!("Textgröße {} % → {} %", before * 100.0, now * 100.0);
    TEXT.store(now.to_bits(), Ordering::SeqCst);
    for window in app.webview_windows().values() {
        let label = window.label();
        if label == crate::cards::LABEL || label == crate::menu::LABEL || CAPTURE_CHROME.contains(&label) {
            continue;
        }
        let (Ok(pos), Ok(size), Ok(inner)) = (window.outer_position(), window.outer_size(), window.inner_size()) else { continue };
        let monitor = monitors::at_point(pos.x + size.width as i32 / 2, pos.y + size.height as i32 / 2);
        let grown = growth(label, &monitor);
        let by = grown / Page::of(label).grown;
        fit_page(window, &monitor, grown);
        if by == 1.0 || window.is_maximized().unwrap_or(false) {
            continue;
        }
        // Höchstens 90 % des Platzes, wie beim Öffnen; was schon größer ist, bleibt so.
        let fit = |now: u32, room: i32| (now as f64 * by).min((room as f64 * 0.9).max(now as f64)).round() as u32;
        let _ = window.set_size(PhysicalSize::new(fit(inner.width, monitor.work.width), fit(inner.height, monitor.work.height)));
        // Unten und rechts nicht über den Rand.
        if let Ok(size) = window.outer_size() {
            let x = pos.x.min(monitor.work.right() - size.width as i32).max(monitor.work.x);
            let y = pos.y.min(monitor.work.bottom() - size.height as i32).max(monitor.work.y);
            if (x, y) != (pos.x, pos.y) {
                let _ = window.set_position(PhysicalPosition::new(x, y));
            }
        }
    }
}

#[cfg(windows)]
fn set_page_scale(window: &WebviewWindow, scale: f64) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
    use windows_core::Interface;
    let label = window.label().to_string();
    let _ = window.with_webview(move |view| {
        // SAFETY: Aufrufe auf dem Hauptthread, dem der Controller gehört.
        let set = view.controller().cast::<ICoreWebView2Controller3>().and_then(|page| unsafe {
            page.SetShouldDetectMonitorScaleChanges(false)?;
            page.SetRasterizationScale(scale)
        });
        if let Err(err) = set {
            log::warn!("Maßstab von {label} nicht gesetzt: {err}");
        }
    });
}

#[cfg(not(windows))]
fn set_page_scale(window: &WebviewWindow, scale: f64) {
    let _ = (window, scale);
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

/// Fenster auf einem Monitor platzieren: Größe in Punkten der Seite (`scale`), Ursprung physisch.
pub fn place(window: &WebviewWindow, monitor: &Monitor, points: (f64, f64), origin: (i32, i32)) {
    let grown = growth(window.label(), monitor);
    let s = monitor.scale * grown;
    // Erst auf den Zielmonitor schieben (Windows passt die Größe beim DPI-Wechsel an), dann Größe setzen.
    let _ = window.set_position(PhysicalPosition::new(origin.0, origin.1));
    fit_page(window, monitor, grown);
    let _ = window.set_size(PhysicalSize::new((points.0 * s).round() as u32, (points.1 * s).round() as u32));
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
pub fn center_on_cursor_monitor(window: &WebviewWindow, points: (f64, f64)) {
    let m = monitors::at_cursor();
    let s = scale(&m);
    let origin = |w: i32, h: i32| (m.work.x + (m.work.width - w) / 2, m.work.y + ((m.work.height - h) / 2).max(0));
    place(window, &m, points, origin((points.0 * s) as i32, (points.1 * s) as i32));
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
    spec.size = within(spec.size, &monitors::at_cursor());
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
