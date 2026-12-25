//! Bildschirmaufnahme steuern (`RecordingController.swift`): Rahmen, Countdown, Leiste, Speichern.
//!
//! Nichts geht verloren: Endet eine Aufnahme von selbst (Bildschirm abgesteckt, Encoder-Fehler, Platte fast voll),
//! speichert Knips das Video bis dahin und sagt, warum (`end`). Aufnahmen, die nie zu Ende kamen (Absturz,
//! Herunterfahren), liegen als `aufnahme-<uuid>.mp4` im Temp-Ordner und kommen beim nächsten Start in die Ablage
//! (`rescue_interrupted`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use knips_core::geometry::IRect;
use knips_core::links::CaptureSource;
use knips_platform::media::{RecordOptions, Recorder};
use knips_platform::overlay::{FrameColor, FrameWindow};
use knips_platform::{clipboard, Monitor, SoundProblem, SoundSources};
use parking_lot::Mutex;
use serde::Serialize;

use crate::app::knips;
use crate::crash::OnDrop;
use crate::{paths, wm};

/// Wie oft der Hinweis „Media Feature Pack fehlt“ kam (Selbsttest `nomedia`).
static MEDIA_HINTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Windows N/KN ohne Media Feature Pack: Video geht nicht — erklären, wo es das Paket gibt.
pub fn media_missing_hint() {
    MEDIA_HINTS.fetch_add(1, Ordering::SeqCst);
    knips().alert_with_settings(
        "Bildschirmaufnahme nicht verfügbar",
        knips_platform::media::MISSING_HINT,
        "Optionale Features öffnen",
        "ms-settings:optionalfeatures",
    );
}

#[cfg(feature = "dev")]
pub fn media_hints_shown() -> u32 {
    MEDIA_HINTS.load(Ordering::SeqCst)
}

/// Kurzfassung für die Einblendung beim Start: was fehlt und was trotzdem aufnimmt.
fn sound_missing(problems: &[SoundProblem], sources: SoundSources) -> Option<String> {
    let microphone = problems.iter().any(|p| matches!(p, SoundProblem::Microphone(_)));
    let system = problems.iter().any(|p| matches!(p, SoundProblem::System(_)));
    let what = match (microphone, system) {
        (true, false) => "Mikrofon",
        (false, true) => "Computerton",
        _ if problems.is_empty() => return None,
        _ => "Ton",
    };
    let rest = match sources {
        SoundSources { system: true, .. } => "nur Computerton",
        SoundSources { microphone: true, .. } => "nur Mikrofon",
        _ => "Video ohne Ton",
    };
    Some(format!("{what} nicht verfügbar – {rest}"))
}

/// Nach dem Speichern: warum Ton fehlt. Desktop-Apps fragt Windows 10 nicht nach dem Mikrofon — der Schalter muss in den
/// Datenschutz-Einstellungen an sein. Ein Nein gilt, bis das Programm neu startet (in der CI gemessen: im selben Prozess wieder
/// erlaubt → weiter verweigert, in einem neuen → geht).
fn explain_missing_sound(problems: &[SoundProblem]) {
    let title = "Im Video fehlt Ton";
    let mut reasons: Vec<&str> = Vec::new();
    for p in problems {
        let (SoundProblem::Microphone(text) | SoundProblem::System(text) | SoundProblem::Track(text)) = p;
        reasons.push(text);
    }
    let reasons = reasons.join("\n");
    if problems.iter().any(|p| matches!(p, SoundProblem::Microphone(_))) {
        let message = format!(
            "{reasons}\n\nPrüfe unter Einstellungen → Datenschutz → Mikrofon, ob „Zugriff auf das Mikrofon“ und \
             „Desktop-Apps den Zugriff auf das Mikrofon erlauben“ eingeschaltet sind und ob ein Mikrofon angeschlossen ist. \
             Hast du den Zugriff gerade erst erlaubt, beende Knips einmal und öffne es neu."
        );
        knips().alert_with_settings(title, &message, "Mikrofon-Einstellungen öffnen", "ms-settings:privacy-microphone");
    } else {
        knips().alert(title, &reasons);
    }
}

/// Die Aufnahme ließ sich nicht in die Ablage übernehmen (z. B. nicht lesbar): Datei nicht im
/// Temp-Ordner liegen lassen, sondern in den Ablageordner legen und im Fehler nennen.
fn rescue(temp: &Path, err: anyhow::Error) -> anyhow::Error {
    if !temp.exists() {
        return err;
    }
    match knips().store.put_aside(temp, &format!("Knips Aufnahme {}", knips_core::format::file_date_now()), "mp4") {
        Ok(target) => anyhow::anyhow!("{err:#}\n\nDas Video liegt unbearbeitet unter {}", target.display()),
        Err(e) => {
            log::warn!("Aufnahme nicht in die Ablage verschoben: {e}");
            anyhow::anyhow!("{err:#}\n\nDas Video liegt unter {}", temp.display())
        }
    }
}

// ------------------------------------------------------------------ Unterbrochene Aufnahmen

const FILE_PREFIX: &str = "aufnahme-";
/// Hinweis, wenn das Abschließen länger dauert.
pub const SAVING: &str = "Video wird gespeichert …";

/// Datei einer laufenden oder unterbrochenen Aufnahme im Temp-Ordner?
pub fn is_recording_file(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    name.starts_with(FILE_PREFIX) && name.ends_with(".mp4")
}

/// Aufnahmen, die beim letzten Mal nie zu Ende kamen. Beim Start aufrufen, bevor eine neue laufen kann.
pub fn interrupted() -> Vec<PathBuf> {
    let entries = std::fs::read_dir(paths::temp_dir()).into_iter().flatten().flatten();
    entries.map(|e| e.path()).filter(|p| is_recording_file(p)).collect()
}

/// Holt unterbrochene Aufnahmen in die Ablage; unlesbare fallen weg. Geht es gerade nicht (Platte voll, Datei festgehalten),
/// bleiben sie liegen: Der nächste Start versucht es wieder, bis dahin alle 6 h `app::housekeeping`. Blockiert (eigener
/// Thread). Liefert die Zahl der geretteten.
pub fn rescue_interrupted(files: Vec<PathBuf>) -> usize {
    let k = knips();
    let mut rescued = 0;
    for file in files {
        let settled = knips_platform::media::settle(&file);
        let info = knips_platform::media::probe(&file);
        if !info.as_ref().is_ok_and(|i| i.duration > 0.5) {
            if settled.is_err_and(|e| e.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error().is_some())) {
                log::warn!("Unterbrochene Aufnahme bleibt vorerst liegen: {}", file.display());
                continue;
            }
            log::info!("Unterbrochene Aufnahme nicht lesbar: {}", file.display());
            let _ = std::fs::remove_file(&file);
            continue;
        }
        let ended = std::fs::metadata(&file).and_then(|m| m.modified()).unwrap_or_else(|_| std::time::SystemTime::now());
        // Pixel pro Punkt stehen nicht in der Datei: wie eine neue Aufnahme auf diesem Bildschirm.
        let scale = if k.settings.get().recording_at_screen_size { 1.0 } else { knips_platform::monitors::at_cursor().scale };
        match k.store.add_video_at(&file, scale, ended.into()) {
            Ok(item) => {
                rescued += 1;
                if k.settings.get().show_quick_access {
                    k.cards.show(item, knips_platform::monitors::at_cursor());
                }
            }
            Err(err) => log::error!("Unterbrochene Aufnahme nicht übernommen: {err:#}"),
        }
    }
    if rescued > 0 {
        log::info!("{rescued} unterbrochene Aufnahmen gerettet");
        k.hud.show("Unterbrochene Aufnahme gerettet", "check");
    }
    rescued
}

// ------------------------------------------------------------------ Speicherplatz

/// So viel muss auf dem Laufwerk der Aufnahme frei bleiben. Eine volle Platte ließe sich nicht einmal mehr abschließen:
/// Das ganze Video wäre unlesbar.
const MIN_FREE: u64 = 300 * 1024 * 1024;

/// Nur Selbsttests: so viel ist angeblich frei (0 = echter Wert).
#[cfg(feature = "dev")]
pub static TEST_FREE_SPACE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn low_on_space(folder: &Path) -> bool {
    #[cfg(feature = "dev")]
    match TEST_FREE_SPACE.load(Ordering::SeqCst) {
        0 => {}
        free => return free < MIN_FREE,
    }
    knips_platform::system::free_space(folder).is_some_and(|free| free < MIN_FREE)
}

// ------------------------------------------------------------------ Zustand

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    Countdown(u32),
    Recording,
    Finishing,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RecordingState {
    pub phase: &'static str,
    pub countdown: u32,
    pub elapsed: f64,
    /// Was gerade mit aufnimmt (Symbole in der Leiste).
    pub microphone: bool,
    pub system_audio: bool,
}

struct Inner {
    phase: Phase,
    recorder: Option<Recorder>,
    started: Option<Instant>,
    frame: Option<FrameWindow>,
    monitor: Option<Monitor>,
    /// Pixel pro Punkt des Videos.
    scale: f64,
    /// Abbruch dieser Aufnahme — zugleich ihre Kennung (`is_current`).
    cancel: Arc<AtomicBool>,
    /// Zieldatei der laufenden Aufnahme.
    path: Option<PathBuf>,
    /// Wer sie gestartet hat (per Link: nicht von selbst in die Zwischenablage).
    source: CaptureSource,
    /// Warum sie von selbst endete.
    ended: Option<String>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            recorder: None,
            started: None,
            frame: None,
            monitor: None,
            scale: 1.0,
            cancel: Arc::new(AtomicBool::new(false)),
            path: None,
            source: CaptureSource::User,
            ended: None,
        }
    }
}

/// Was `stop` zum Speichern braucht.
struct Ending {
    recorder: Option<Recorder>,
    monitor: Option<Monitor>,
    scale: f64,
    path: PathBuf,
    source: CaptureSource,
    reason: Option<String>,
}

#[derive(Default)]
pub struct Recording {
    inner: Mutex<Inner>,
}

pub const CONTROLS: &str = "rec-controls";
pub const COUNTDOWN: &str = "rec-countdown";
/// Leiste ohne Symbole; je Tonquelle kommt eines dazu (`CONTROLS_SOURCE`).
const CONTROLS_SIZE: (f64, f64) = (246.0, 44.0);
const CONTROLS_SOURCE: f64 = 24.0;
const COUNTDOWN_SIZE: (f64, f64) = (150.0, 176.0);

impl Recording {
    pub fn phase(&self) -> Phase {
        self.inner.lock().phase
    }
    pub fn is_busy(&self) -> bool {
        self.phase() != Phase::Idle
    }
    pub fn is_recording(&self) -> bool {
        self.phase() == Phase::Recording
    }

    /// Gehört `cancel` noch zur laufenden Aufnahme? Nach dem Abbrechen kann schon die nächste laufen.
    fn is_current(&self, cancel: &Arc<AtomicBool>) -> bool {
        Arc::ptr_eq(&self.inner.lock().cancel, cancel) && !cancel.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> RecordingState {
        let inner = self.inner.lock();
        let (phase, countdown) = match inner.phase {
            Phase::Idle => ("idle", 0),
            Phase::Countdown(n) => ("countdown", n),
            Phase::Recording => ("recording", 0),
            Phase::Finishing => ("finishing", 0),
        };
        let elapsed = if inner.phase == Phase::Recording { inner.started.map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0) } else { 0.0 };
        let sources = inner.recorder.as_ref().map(Recorder::sound_sources).unwrap_or_default();
        RecordingState { phase, countdown, elapsed, microphone: sources.microphone, system_audio: sources.system }
    }

    fn publish(&self) {
        let state = self.state();
        crate::tray::refresh_recording(&state);
        knips().emit("recording-state", state);
    }

    /// `rect`: monitor-lokal, physische Pixel.
    pub fn begin(&self, monitor: Monitor, rect: IRect, source: CaptureSource) {
        let k = knips();
        let s = monitor.scale;
        let points = (rect.width as f64 / s, rect.height as f64 / s);
        if points.0 < 16.0 || points.1 < 16.0 {
            k.hud.show("Bereich zu klein für ein Video", "error");
            return;
        }
        let folder = paths::temp_dir();
        if low_on_space(&folder) {
            k.alert(
                "Zu wenig Speicherplatz",
                &format!("Auf dem Laufwerk mit {} ist fast kein Platz mehr. Gib etwas Speicher frei, bevor du ein Video aufnimmst.", folder.display()),
            );
            return;
        }
        let settings = k.settings.get();
        // Videos in Bildschirmgröße (1×): 1 Pixel pro Punkt; sonst volle Auflösung.
        let hevc = settings.recording_hevc && knips_platform::media::hevc_available();
        let Some(size) = knips_core::videosize::fit(points, if settings.recording_at_screen_size { 1.0 } else { s }, hevc) else {
            k.hud.show("Bereich zu schmal für ein Video", "error");
            return;
        };
        let full = rect.width == monitor.rect.width && rect.height == monitor.rect.height;
        let rect = size.source(rect, s);
        let global = wm::global(&monitor, rect);
        let cancel = Arc::new(AtomicBool::new(false));
        let path = folder.join(format!("{FILE_PREFIX}{}.mp4", uuid::Uuid::new_v4()));
        {
            // Prüfen und Belegen in einem Schritt: Zwei Auslöser kurz nacheinander starteten sonst zwei Aufnahmen.
            let mut inner = self.inner.lock();
            if inner.phase != Phase::Idle {
                return;
            }
            *inner = Inner {
                phase: Phase::Countdown(3),
                monitor: Some(monitor.clone()),
                scale: size.px_per_point,
                cancel: cancel.clone(),
                path: Some(path.clone()),
                source,
                ..Inner::default()
            };
        }
        // Karten und Menü weg, eigene Fenster aus dem Video (bis `teardown`).
        wm::set_capture_session(wm::Session::Recording, true);
        if !self.is_current(&cancel) {
            wm::set_capture_session(wm::Session::Recording, false);
            return;
        }
        if !full {
            let frame = FrameWindow::show(global, FrameColor::Recording).ok();
            let mut inner = self.inner.lock();
            if Arc::ptr_eq(&inner.cancel, &cancel) && inner.phase != Phase::Idle {
                inner.frame = frame;
            }
        }
        let options = RecordOptions {
            monitor: monitor.clone(),
            rect,
            width: size.width,
            height: size.height,
            fps: settings.recording_fps,
            show_cursor: settings.recording_show_cursor,
            show_clicks: settings.recording_show_clicks,
            microphone: settings.recording_microphone,
            system_audio: settings.recording_system_audio,
            hevc,
            path,
        };
        std::thread::spawn(move || {
            let rec = &knips().recording;
            if settings.recording_countdown {
                rec.show_countdown(&monitor, global);
                for n in (1..=3).rev() {
                    if !rec.count_down(&cancel, n) {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
                // Abgebrochen und schon wieder neu gestartet: Der Countdown gehört dann der neuen Aufnahme.
                if rec.is_current(&cancel) || !rec.is_busy() {
                    rec.hide_window(COUNTDOWN);
                }
            }
            if !rec.is_current(&cancel) {
                return;
            }
            // Ein Fehler kann kommen, bevor die Aufnahme als laufend gilt: merken und danach auswerten.
            let early: Arc<Mutex<Option<String>>> = Arc::default();
            let on_error: Box<dyn Fn(String) + Send + Sync> = {
                let (early, cancel) = (early.clone(), cancel.clone());
                Box::new(move |message| {
                    log::error!("Aufnahme-Stream beendet: {message}");
                    *early.lock() = Some(message.clone());
                    knips().recording.end(&cancel, message);
                })
            };
            // Stürzt der Start ab, nicht im Countdown hängen bleiben (sonst nie wieder eine Aufnahme).
            let _reset = OnDrop(|| {
                if std::thread::panicking() && knips().recording.is_current(&cancel) {
                    knips().recording.teardown();
                }
            });
            match Recorder::start(options, on_error) {
                Ok(recorder) => {
                    let sources = recorder.sound_sources();
                    let missing = sound_missing(&recorder.sound_problems(), sources);
                    let late = {
                        let mut inner = rec.inner.lock();
                        if Arc::ptr_eq(&inner.cancel, &cancel) && !cancel.load(Ordering::SeqCst) {
                            inner.recorder = Some(recorder);
                            inner.started = Some(Instant::now());
                            inner.phase = Phase::Recording;
                            None
                        } else {
                            Some(recorder)
                        }
                    };
                    // „Stopp“ kam, während der Rekorder startete: Das galt noch dem Countdown, also nichts behalten.
                    if let Some(recorder) = late {
                        recorder.cancel();
                        return;
                    }
                    rec.publish();
                    rec.show_controls(&monitor, global, full, sources);
                    rec.tick(&cancel);
                    crate::telemetry::count("recording_start");
                    if let Some(message) = early.lock().take() {
                        rec.end(&cancel, message);
                        return;
                    }
                    // Gerade erst abgesteckt, als die Aufnahme noch nicht als laufend galt.
                    rec.screens_changed();
                    // Einblendung ist aus Aufnahmen ausgeschlossen; Einzelheiten nach dem Speichern.
                    if let Some(missing) = missing {
                        knips().hud.show(&missing, "error");
                    }
                }
                Err(err) if rec.is_current(&cancel) => {
                    rec.teardown();
                    knips().alert("Aufnahme konnte nicht starten", &format!("{err:#}"));
                }
                Err(err) => log::warn!("Abgebrochene Aufnahme startete nicht: {err:#}"),
            }
        });
    }

    /// Nächste Zahl des Countdowns. `false`: abgebrochen.
    fn count_down(&self, cancel: &Arc<AtomicBool>, n: u32) -> bool {
        {
            let mut inner = self.inner.lock();
            if !Arc::ptr_eq(&inner.cancel, cancel) || cancel.load(Ordering::SeqCst) {
                return false;
            }
            inner.phase = Phase::Countdown(n);
        }
        self.publish();
        true
    }

    /// Zeit in der Leiste und im Tray fortschreiben, alle 2 s nach dem Speicherplatz sehen.
    fn tick(&self, cancel: &Arc<AtomicBool>) {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            for n in 1u32.. {
                std::thread::sleep(Duration::from_millis(250));
                let rec = &knips().recording;
                if !rec.is_recording() || !rec.is_current(&cancel) {
                    break;
                }
                rec.publish();
                if n % 8 == 0 && low_on_space(&paths::temp_dir()) {
                    rec.end(&cancel, "Auf dem Laufwerk ist fast kein Platz mehr.".into());
                    break;
                }
            }
        });
    }

    /// Bildschirm abgesteckt oder abgemeldet („Nur PC-Bildschirm“, Win+P): Windows schickt dann keine Bilder mehr, sagt es dem
    /// Recorder aber nicht immer — die Aufnahme liefe sonst ohne Ende weiter. Eine andere Auflösung bemerkt der Recorder selbst.
    pub fn screens_changed(&self) {
        let (monitor, cancel) = {
            let inner = self.inner.lock();
            if inner.phase != Phase::Recording {
                return;
            }
            (inner.monitor.clone(), inner.cancel.clone())
        };
        if monitor.is_some_and(|m| knips_platform::monitors::current(&m).is_none()) {
            self.end(&cancel, "Der aufgenommene Bildschirm wurde getrennt.".into());
        }
    }

    /// Die Aufnahme endet von selbst: speichern, was da ist, und sagen, warum.
    fn end(&self, cancel: &Arc<AtomicBool>, reason: String) {
        {
            let mut inner = self.inner.lock();
            if inner.phase != Phase::Recording || !Arc::ptr_eq(&inner.cancel, cancel) {
                return;
            }
            inner.ended.get_or_insert(reason);
        }
        self.stop(true);
    }

    /// Prüfen und Übernehmen in einem Schritt: Stopp-Taste und Fehler zugleich beenden die Aufnahme nur einmal.
    /// `None`: läuft nicht (mehr) oder war noch im Countdown und ist abgebrochen.
    fn take(&self) -> Option<Ending> {
        let mut inner = self.inner.lock();
        match inner.phase {
            Phase::Idle | Phase::Finishing => None,
            Phase::Countdown(_) => {
                inner.cancel.store(true, Ordering::SeqCst);
                drop(inner);
                self.teardown();
                None
            }
            Phase::Recording => {
                inner.phase = Phase::Finishing;
                inner.frame = None;
                Some(Ending {
                    recorder: inner.recorder.take(),
                    monitor: inner.monitor.clone(),
                    scale: inner.scale,
                    path: inner.path.clone().unwrap_or_default(),
                    source: inner.source,
                    reason: inner.ended.take(),
                })
            }
        }
    }

    pub fn stop(&self, save: bool) {
        let Some(ending) = self.take() else { return };
        self.hide_window(CONTROLS);
        self.publish();
        let Ending { recorder: Some(recorder), monitor, scale, path, source, reason } = ending else {
            self.teardown();
            return;
        };
        std::thread::spawn(move || {
            let k = knips();
            let rec = &k.recording;
            // Stürzt das Speichern ab, nicht in „Finishing“ hängen bleiben (sonst nie wieder eine Aufnahme).
            let _reset = OnDrop(|| {
                if std::thread::panicking() {
                    knips().recording.teardown();
                }
            });
            if !save {
                recorder.cancel();
                rec.teardown();
                k.hud.show("Aufnahme verworfen", "trash");
                return;
            }
            let problems = recorder.sound_problems();
            // Meist sofort fertig. Auf langsamen Rechnern und in eine Ablage auf einem anderen Laufwerk dauert es.
            let waiting = k.hud.waiting(SAVING);
            let result = recorder.stop().and_then(|_| k.store.add_video(&path, scale).map_err(|err| rescue(&path, err)));
            drop(waiting);
            rec.teardown();
            match result {
                Ok(item) => {
                    crate::telemetry::count("recording_saved");
                    let settings = k.settings.get();
                    if settings.copy_to_clipboard && source == CaptureSource::User {
                        if let Err(err) = clipboard::set_files(&[PathBuf::from(&item.file_path)]) {
                            crate::coordinator::clipboard_busy(&err);
                        }
                    }
                    if settings.show_quick_access {
                        k.cards.show(item, monitor.unwrap_or_else(knips_platform::monitors::at_cursor));
                    }
                    if let Some(reason) = reason {
                        k.alert("Aufnahme vorzeitig beendet", &format!("{reason}\n\nDas Video bis dahin ist gespeichert."));
                    } else if !problems.is_empty() {
                        explain_missing_sound(&problems);
                    }
                }
                Err(err) => k.alert("Aufnahme konnte nicht gespeichert werden", &format!("{err:#}")),
            }
        });
    }

    /// Windows fährt herunter oder meldet ab: Video abschließen, solange noch Zeit ist (höchstens `limit`). Die Datei
    /// bleibt im Temp-Ordner, der nächste Start legt sie ab (`rescue_interrupted`). Ohne Fenster-Aufrufe — der
    /// Haupt-Thread steht hier schon.
    pub fn finish_for_shutdown(&self, limit: Duration) {
        let recorder = {
            let mut inner = self.inner.lock();
            if inner.phase != Phase::Recording {
                inner.cancel.store(true, Ordering::SeqCst);
                return;
            }
            inner.phase = Phase::Finishing;
            inner.recorder.take()
        };
        let Some(recorder) = recorder else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(recorder.stop().map_err(|err| format!("{err:#}")));
        });
        match rx.recv_timeout(limit) {
            Ok(Ok(seconds)) => log::info!("Aufnahme vor dem Herunterfahren abgeschlossen ({seconds:.1} s)"),
            Ok(Err(err)) => log::error!("Aufnahme vor dem Herunterfahren nicht abgeschlossen: {err}"),
            Err(_) => log::error!("Aufnahme vor dem Herunterfahren nicht rechtzeitig abgeschlossen"),
        }
    }

    pub(crate) fn teardown(&self) {
        {
            let mut inner = self.inner.lock();
            let cancel = inner.cancel.clone();
            *inner = Inner::default();
            inner.cancel = cancel;
        }
        self.hide_window(CONTROLS);
        self.hide_window(COUNTDOWN);
        wm::set_capture_session(wm::Session::Recording, false);
        self.publish();
    }

    fn hide_window(&self, label: &str) {
        if let Some(w) = wm::get(&knips().app, label) {
            let _ = w.hide();
        }
    }

    fn show_countdown(&self, monitor: &Monitor, area: IRect) {
        let Ok(window) = wm::ensure(&knips().app, &wm::Spec::floating(COUNTDOWN, "rec-countdown", COUNTDOWN_SIZE)) else { return };
        let s = wm::scale(monitor);
        let (w, h) = ((COUNTDOWN_SIZE.0 * s) as i32, (COUNTDOWN_SIZE.1 * s) as i32);
        wm::place(&window, monitor, COUNTDOWN_SIZE, (area.x + (area.width - w) / 2, area.y + (area.height - h) / 2));
        wm::show(&window);
    }

    /// Leiste unter dem Bereich; passt sie nicht, darüber; bei Vollbild unten im Bild.
    fn show_controls(&self, monitor: &Monitor, area: IRect, full: bool, sources: SoundSources) {
        let size = (CONTROLS_SIZE.0 + CONTROLS_SOURCE * (sources.microphone as u32 + sources.system as u32) as f64, CONTROLS_SIZE.1);
        let Ok(window) = wm::ensure(&knips().app, &wm::Spec::floating(CONTROLS, "rec-controls", size)) else { return };
        let s = wm::scale(monitor);
        let (w, h) = ((size.0 * s) as i32, (size.1 * s) as i32);
        let gap = (12.0 * s) as i32;
        let work = monitor.work;
        let mut x = area.x + (area.width - w) / 2;
        let mut y = area.bottom() + gap;
        if full || y + h > work.bottom() - (4.0 * s) as i32 {
            y = area.y - h - gap;
            if full || y < work.y + (4.0 * s) as i32 {
                y = area.bottom().min(work.bottom()) - h - (16.0 * s) as i32;
            }
        }
        x = x.clamp(work.x + (8.0 * s) as i32, work.right() - w - (8.0 * s) as i32);
        wm::place(&window, monitor, size, (x, y));
        wm::show(&window);
    }
}
