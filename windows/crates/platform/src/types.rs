use knips_core::RgbaImage;
use serde::Serialize;

pub use knips_core::geometry::IRect;

/// Ein Bildschirm. Alle Rechtecke in physischen Pixeln (virtueller Bildschirm).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    /// HMONITOR als Zahl (stabil, solange die Anordnung gleich bleibt).
    pub id: isize,
    /// Gerätename, z. B. `\\.\DISPLAY1`.
    pub name: String,
    pub rect: IRect,
    /// Arbeitsbereich ohne Taskleiste.
    pub work: IRect,
    /// DPI / 96 (1,0 · 1,25 · 1,5 · 2,0 …).
    pub scale: f64,
    pub primary: bool,
}

impl Monitor {
    /// Rechteck in logischen Punkten (für Layout der Web-Fenster).
    pub fn work_points(&self) -> (f64, f64) {
        (self.work.width as f64 / self.scale, self.work.height as f64 / self.scale)
    }
}

/// Fremdes Fenster für den Fenstermodus. `rect` = sichtbarer Rahmen ohne Schatten
/// (`DWMWA_EXTENDED_FRAME_BOUNDS`), global, physische Pixel.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub hwnd: isize,
    pub rect: IRect,
    pub title: String,
    /// Programmname (z. B. `chrome.exe`).
    pub owner: String,
}

/// Welche Tonquellen eine Aufnahme gerade aufnimmt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundSources {
    pub microphone: bool,
    /// Computerton: was andere Programme abspielen.
    pub system: bool,
}

/// Was einer Aufnahme am Ton fehlt, mit Grund für die Oberfläche. Das Video läuft trotzdem weiter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundProblem {
    Microphone(String),
    System(String),
    /// Das Video bekommt gar keine Tonspur.
    Track(String),
}

/// Was Knips gerade belegt (Selbsttest `soak`).
#[cfg(any(feature = "dev", not(windows)))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// Kernel-Handles: Dateien, Threads, Ereignisse, Texturen.
    pub handles: u32,
    /// Zeichenobjekte und Fenster, je Prozess höchstens 10 000. Danach zeichnet Windows nichts mehr.
    pub gdi: u32,
    pub user: u32,
    pub threads: u32,
    /// Eigener Speicher in MB, daneben der der WebView2-Prozesse.
    pub memory: f64,
    pub web_memory: f64,
    pub web_processes: u32,
}

/// Startet Knips mit Windows?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Autostart {
    /// Nicht eingetragen.
    Missing,
    On,
    /// Eingetragen, aber im Task-Manager oder in den Windows-Einstellungen abgeschaltet.
    SwitchedOff,
}

/// Eingefrorener Bildschirm: Standbild eines Monitors in voller Auflösung, eigene Fenster ausgeschlossen.
#[derive(Clone, Debug)]
pub struct Frozen {
    pub monitor: Monitor,
    pub image: RgbaImage,
}

impl Frozen {
    /// Pixel pro logischem Punkt des Standbilds.
    pub fn scale(&self) -> f64 {
        self.monitor.scale
    }
}
