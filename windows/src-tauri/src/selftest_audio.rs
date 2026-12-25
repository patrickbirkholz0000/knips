//! Ton in Bildschirmvideos (Feature `dev`, mit Fenstern, nur Windows).
//!
//! `audio`: erzeugte Töne statt Geräte, auf jedem Rechner gleich (`media::test_sound::tone_at`). Das Mikrofon liefert einen
//! Gleitton, der Computer einen Dauerton. Im fertigen Video lässt sich damit auf einzelne Werte genau messen, ob Ton und Bild
//! zusammenpassen. Dazu die Oberfläche, mit und ohne Mikrofon.
//!
//! `sound`: echte Geräte, falls ein anderes Programm einen Ton abspielt (`KNIPS_TEST_TONE`). Die CI richtet dafür mit
//! `scripts/sound-card.ps1` eine virtuelle Soundkarte ein, an deren Mikrofon herauskommt, was Programme abspielen, und startet
//! `--selftest ton`. Ein eigener Test, weil Windows sich die Erlaubnis fürs Mikrofon je Programmstart merkt: `audio` verweigert
//! sie sich.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use knips_core::geometry::IRect;
use knips_core::links::CaptureSource;
use knips_core::model::VideoDocument;
use knips_platform::media::test_sound::{self, Mode};
use knips_platform::{media, monitors, sound, SoundProblem, SoundSources};
use tauri::{AppHandle, Manager};

use crate::app::{knips, TEST_ALERTS};
use crate::hud::TEST_SHOWN;
use crate::selftest::{eventually, shoot};
use crate::selftest_safety::{alerts, file, known, new_video, wait_js, Checks};

const BOTH: SoundSources = SoundSources { microphone: true, system: true };
const MICROPHONE: SoundSources = SoundSources { microphone: true, system: false };
const SYSTEM: SoundSources = SoundSources { microphone: false, system: true };
/// Ton, den Knips selbst abspielt.
const OWN: u32 = 500;
/// Zweiter Ton des anderen Programms: die ersten 100 ms jeder Sekunde der Systemuhr.
const BEAT: f64 = 2500.0;

/// Tonspur, ausgerichtet: Wert 0 gehört zum ersten Bild. Mono steht in beiden Kanälen.
pub(crate) struct Track {
    pub(crate) rate: u32,
    channels: u32,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl Track {
    pub(crate) fn read(path: &Path) -> Result<Option<Track>> {
        let Some(s) = media::read_sound(path)? else { return Ok(None) };
        let ch = s.channels as usize;
        let side = |c: usize| -> Vec<f32> {
            let samples = s.pcm.chunks_exact(ch).map(|f| f[c.min(ch - 1)] as f32 / 32_767.0);
            std::iter::repeat_n(0.0, s.start.max(0) as usize).chain(samples.skip((-s.start).max(0) as usize)).collect()
        };
        Ok(Some(Track { rate: s.rate, channels: s.channels, left: side(0), right: side(1) }))
    }

    pub(crate) fn seconds(&self) -> f64 {
        self.left.len() as f64 / self.rate as f64
    }

    /// Um wie viele Werte der Gleitton des Mikrofons später kommt als im Original. `cut`: so viel fehlt vorn (Sekunden).
    pub(crate) fn late(&self, cut: f64) -> i64 {
        let from = ((1.0 - cut) * self.rate as f64).round() as i64;
        let want: Vec<f32> = (0..self.rate / 2).map(|i| test_sound::tone_at(true, 1.0 + i as f64 / self.rate as f64)).collect();
        let score = |lag: i64| -> f64 {
            want.iter().enumerate().map(|(i, w)| usize::try_from(from + lag + i as i64).ok().and_then(|at| self.left.get(at)).map_or(0.0, |v| (v * w) as f64)).sum()
        };
        (-6_000..6_000i64).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(0)
    }
}

/// Dauerton über vier Sekunden.
struct Steady {
    /// Lautstärke im Ganzen.
    level: f64,
    /// Leisestes Stück von 20 ms.
    quietest: f64,
    /// Größter Sprung (Werte).
    jump: f64,
}

impl Steady {
    fn of(track: &Track, freq: f64) -> Steady {
        let v = part(&track.left, track.rate, 0.5, 4.5);
        let quietest = v.chunks_exact(track.rate as usize / 50).map(|c| pitch(c, track.rate, freq)).fold(f64::MAX, f64::min);
        Steady { level: pitch(v, track.rate, freq), quietest, jump: jump(v, track.rate, freq) }
    }

    /// Kein Stück ist deutlich leiser als der Rest, und die Schwingung läuft überall weiter.
    fn smooth(&self) -> bool {
        self.quietest > self.level * 0.7 && self.jump < 3.0
    }

    fn describe(&self) -> String {
        format!("leisestes Stück {:.3}, größter Sprung {:.1} Werte", self.quietest, self.jump)
    }
}

fn part(side: &[f32], rate: u32, from: f64, to: f64) -> &[f32] {
    let at = |s: f64| ((s * rate as f64) as usize).min(side.len());
    &side[at(from)..at(to)]
}

/// Lautstärke eines Sinus mit dieser Leistung.
fn loudness(v: &[f32]) -> f64 {
    (2.0 * v.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / v.len().max(1) as f64).sqrt()
}

/// Lautstärke von `freq` darin (Goertzel).
fn pitch(v: &[f32], rate: u32, freq: f64) -> f64 {
    let (re, im) = v.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, v)| {
        let w = TAU * freq * i as f64 / rate as f64;
        (re + *v as f64 * w.cos(), im + *v as f64 * w.sin())
    });
    2.0 * f64::hypot(re, im) / v.len().max(1) as f64
}

/// Größter Sprung in einem Dauerton (Werte). Fehlt ein Stück oder kommt eins doppelt, springt seine Phase.
fn jump(v: &[f32], rate: u32, freq: f64) -> f64 {
    let step = rate as usize / 50;
    let turn = TAU * freq / rate as f64;
    let phase = |i: usize| {
        let (re, im) = v[i * step..(i + 1) * step].iter().enumerate().fold((0.0, 0.0), |(re, im), (n, v)| {
            let w = turn * (i * step + n) as f64;
            (re + *v as f64 * w.cos(), im + *v as f64 * w.sin())
        });
        f64::atan2(re, im)
    };
    let phases: Vec<f64> = (0..v.len() / step).map(phase).collect();
    phases.windows(2).map(|p| (p[1] - p[0] + TAU / 2.0).rem_euclid(TAU) - TAU / 2.0).fold(0.0, |most: f64, d| most.max(d.abs())) / turn
}

/// Wie spät die Schläge des anderen Programms im Video kommen, gegenüber der vollen Sekunde der Systemuhr (ms, im Mittel).
/// `first`: Zeit des ersten Bildes.
fn beat(track: &Track, first: i64) -> Option<f64> {
    let step = track.rate as usize / 500;
    let level: Vec<f64> = track.left.windows(2 * step).step_by(step).map(|w| pitch(w, track.rate, BEAT)).collect();
    let half = level.iter().copied().fold(0.0, f64::max) / 2.0;
    let mut starts: Vec<usize> = vec![];
    for (i, w) in level.windows(2).enumerate() {
        if w[0] < half && w[1] >= half && starts.last().is_none_or(|last| i - last > 250) {
            starts.push(i);
        }
    }
    // Der erste kann mitten im Schlag liegen. Halb laut ist ein Fenster, dessen Mitte auf dem Anfang liegt.
    let late = |i: &usize| {
        let at = (first as f64 / 1e7 + (*i as f64 + 2.0) * 0.002).rem_euclid(1.0);
        if at > 0.5 { at - 1.0 } else { at }
    };
    let all: Vec<f64> = starts.iter().filter(|i| **i > 60).map(late).collect();
    (half > 0.02 && all.len() >= 2).then(|| 1000.0 * all.iter().sum::<f64>() / all.len() as f64)
}

/// Datenschutz-Einstellung „Mikrofon“, auch für Desktop-Apps. Nur in der CI.
fn allow_microphone(allow: bool) {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    for key in [key.to_string(), format!(r"{key}\NonPackaged")] {
        let _ = std::process::Command::new("reg").args(["add", &key, "/v", "Value", "/t", "REG_SZ", "/d", if allow { "Allow" } else { "Deny" }, "/f"]).output();
    }
    std::thread::sleep(Duration::from_millis(1_000));
}

fn near(v: f64, want: f64) -> bool {
    (v - want).abs() <= want * 0.08 + 0.004
}

struct Recorded {
    path: PathBuf,
    seconds: f64,
    sources: SoundSources,
    problems: Vec<SoundProblem>,
}

/// Nimmt eine kleine Ecke des Bildschirms auf, ohne Oberfläche. Der bewegte Zeiger sorgt für neue Bilder.
fn record(out: &Path, name: &str, want: SoundSources, secs: f64) -> Result<Recorded> {
    let monitor = monitors::primary();
    let path = out.join(format!("{name}.mp4"));
    let options = media::RecordOptions {
        rect: IRect::new(0, 0, 400, 300),
        width: 400,
        height: 300,
        fps: 30,
        show_cursor: true,
        show_clicks: false,
        microphone: want.microphone,
        system_audio: want.system,
        hevc: false,
        path: path.clone(),
        monitor: monitor.clone(),
    };
    let recorder = media::Recorder::start(options, Box::new(|e| println!("   Aufnahmefehler: {e}")))?;
    let mover = crate::selftest_media::MouseMover::start(&monitor);
    std::thread::sleep(Duration::from_secs_f64(secs));
    drop(mover);
    let (sources, problems) = (recorder.sound_sources(), recorder.sound_problems());
    let seconds = recorder.stop()?;
    println!("{name}: {seconds:.3} s, {sources:?}{}", if problems.is_empty() { String::new() } else { format!(", {problems:?}") });
    Ok(Recorded { path, seconds, sources, problems })
}

/// Passt der Ton zum Bild? Höchstens 5 ms daneben.
fn in_time(check: &mut Checks, name: &str, track: &Track, cut: f64) {
    let late = track.late(cut);
    check.ok(&format!("{name}: Ton passt zum Bild"), late.abs() <= track.rate as i64 / 200, format!("{late} Werte, {:.1} ms später", late as f64 * 1000.0 / track.rate as f64));
}

/// Beide Quellen zusammen, laut `tone_at`. `cut`: so viel ist vorn weggeschnitten.
fn mixed(check: &mut Checks, name: &str, t: &Track, cut: f64) {
    check.ok(&format!("{name}: eine Spur, 48 kHz Stereo"), (t.rate, t.channels) == (48_000, 2), format!("{} Hz, {} Kanäle", t.rate, t.channels));
    let at = |side: &[f32], from: f64, to: f64| loudness(part(side, t.rate, from - cut, to - cut));
    let alone = (at(&t.left, 1.1, 1.4), at(&t.right, 1.1, 1.4));
    check.ok(&format!("{name}: Mikrofon auf beiden Seiten"), near(alone.0, 0.25) && near(alone.1, 0.25), format!("{:.3} / {:.3}", alone.0, alone.1));
    let system = (at(&t.left, 2.1, 2.4), at(&t.right, 2.1, 2.4));
    check.ok(&format!("{name}: Computerton in Stereo"), near(system.0, 0.25) && near(system.1, 0.125), format!("{:.3} / {:.3}", system.0, system.1));
    let both = part(&t.left, t.rate, 1.6 - cut, 1.9 - cut);
    let (total, tone) = (loudness(both), pitch(both, t.rate, 3000.0));
    check.ok(&format!("{name}: beides gleichzeitig"), near(total, 0.25 * 2f64.sqrt()) && near(tone, 0.25), format!("{total:.3}, davon Computerton {tone:.3}"));
    let quiet = at(&t.left, 0.8, 0.95).max(at(&t.left, 2.6, 2.7));
    check.ok(&format!("{name}: sonst still"), quiet < 0.003, format!("{quiet:.4}"));
}

fn generated(check: &mut Checks, out: &Path) -> Result<()> {
    test_sound::set_mode(Mode::Tones);
    let both = record(out, "ton", BOTH, 3.3)?;
    check.ok("beide Quellen nehmen auf", both.sources == BOTH && both.problems.is_empty(), format!("{:?}", both.problems));
    let track = Track::read(&both.path)?.context("keine Tonspur")?;
    in_time(check, "Aufnahme", &track, 0.0);
    mixed(check, "Aufnahme", &track, 0.0);
    check.ok("Ton endet mit dem Bild", (track.seconds() - both.seconds).abs() < 0.05, format!("{:.3} s, Bild {:.3} s", track.seconds(), both.seconds));

    // Gekürzt exportiert: vorn 0,7 s weg, Ende bei 2,85 s.
    let doc = VideoDocument { trim_start: Some(0.7), trim_end: Some(2.85), ..VideoDocument::default() };
    let short = out.join("ton-gekuerzt.mp4");
    let without = media::export_mp4(&both.path, &short, &doc, 1.0, &mut |_| {}, &AtomicBool::new(false))?;
    let cut = Track::read(&short)?.context("Export ohne Tonspur")?;
    check.ok("Export hat Ton", without.is_none(), format!("{without:?}"));
    in_time(check, "Export", &cut, 0.7);
    mixed(check, "Export", &cut, 0.7);
    check.ok("Ton im Export endet mit dem Bild", (cut.seconds() - 2.15).abs() < 0.06, format!("{:.3} s", cut.seconds()));

    // Der Hardware-Encoder gibt nach drei Bildern auf: Der Ton von davor ist trotzdem da.
    media::TEST_ENCODER_FAILS_AT.store(4, Ordering::SeqCst);
    let retried = record(out, "ton-neuer-encoder", BOTH, 3.3);
    media::TEST_ENCODER_FAILS_AT.store(0, Ordering::SeqCst);
    let track = Track::read(&retried?.path)?.context("keine Tonspur")?;
    in_time(check, "Encoder gewechselt", &track, 0.0);
    mixed(check, "Encoder gewechselt", &track, 0.0);

    let voice = record(out, "ton-mikrofon", MICROPHONE, 2.3)?;
    let track = Track::read(&voice.path)?.context("keine Tonspur")?;
    check.ok("nur Mikrofon: Mono", track.channels == 1 && voice.sources == MICROPHONE, track.channels);
    in_time(check, "nur Mikrofon", &track, 0.0);
    let v = loudness(part(&track.left, track.rate, 1.1, 1.9));
    check.ok("nur Mikrofon: Lautstärke", near(v, 0.25), format!("{v:.3}"));

    let computer = record(out, "ton-computer", SYSTEM, 2.3)?;
    let track = Track::read(&computer.path)?.context("keine Tonspur")?;
    let v = pitch(part(&track.right, track.rate, 1.6, 1.9), track.rate, 3000.0);
    check.ok("nur Computerton: Stereo", track.channels == 2 && computer.sources == SYSTEM && near(v, 0.125), format!("rechts {v:.3}"));

    let silent = record(out, "ton-keiner", SoundSources::default(), 1.0)?;
    check.ok("ohne Ton: keine Tonspur", !media::probe(&silent.path)?.has_audio && silent.problems.is_empty(), "");
    for name in ["ton-neuer-encoder", "ton-mikrofon", "ton-computer", "ton-keiner"] {
        let _ = std::fs::remove_file(out.join(format!("{name}.mp4")));
    }
    Ok(())
}

/// Der ganze Weg in der App: Einstellung, Symbole in der Leiste, gespeichertes Video. `card`: Es gibt eine Soundkarte.
fn in_app(check: &mut Checks, app: &AppHandle, out: &Path, card: bool) -> Result<()> {
    let k = knips();
    let begin = |want: SoundSources| {
        k.settings.update(|s| {
            s.recording_countdown = false;
            s.recording_microphone = want.microphone;
            s.recording_system_audio = want.system;
        });
        TEST_SHOWN.lock().clear();
        k.recording.begin(monitors::primary(), IRect::new(60, 60, 400, 300), CaptureSource::Link);
        eventually(20, || k.recording.is_recording())
    };
    check.ok("Computerton ist von Haus aus an", knips_core::settings::Settings::default().recording_system_audio, "");

    test_sound::set_mode(Mode::Tones);
    let before = known();
    check.ok("Aufnahme mit Ton startet", begin(BOTH), format!("{:?}", alerts()));
    // Die Leiste entsteht kurz nach dem Start der Aufnahme.
    eventually(10, || app.get_webview_window(crate::recording::CONTROLS).is_some());
    let bar = app.get_webview_window(crate::recording::CONTROLS).context("keine Leiste")?;
    check.ok("Leiste zeigt beide Quellen", wait_js(&bar, "String(document.querySelectorAll('.rec-source').length)", "2", 8), "");
    std::thread::sleep(Duration::from_millis(400));
    shoot(app, crate::recording::CONTROLS, out, "leiste-ton.png")?;
    k.recording.stop(true);
    let saved = eventually(30, || new_video(&before).is_some());
    let item = new_video(&before).filter(|_| saved).context("Video nicht gespeichert")?.0;
    check.ok("gespeichertes Video hat Ton", media::probe(&file(&item))?.has_audio && alerts().is_empty(), "");
    eventually(10, || !k.recording.is_busy());

    // Kein Mikrofon da oder keins erlaubt: Hinweis beim Start, Erklärung nach dem Speichern, Video da.
    test_sound::set_mode(Mode::Devices);
    if card {
        allow_microphone(false);
    }
    let why = if card { "Windows verweigert den Zugriff auf das Mikrofon" } else { "Es ist kein Mikrofon angeschlossen." };
    let before = known();
    check.ok("Aufnahme ohne Mikrofon startet", begin(MICROPHONE), "");
    let state = k.recording.state();
    if state.microphone {
        println!("   (dieser Rechner hat ein Mikrofon, Hinweis nicht geprüft)");
    } else {
        eventually(5, || !TEST_SHOWN.lock().is_empty());
        let shown = std::mem::take(&mut *TEST_SHOWN.lock());
        check.ok("Hinweis beim Start", shown.iter().any(|t| t == "Mikrofon nicht verfügbar – Video ohne Ton"), format!("{shown:?}"));
    }
    k.recording.stop(true);
    let saved = eventually(30, || new_video(&before).is_some());
    check.ok("Video ohne Mikrofon gespeichert", saved, "");
    eventually(10, || !k.recording.is_busy());
    if !state.microphone {
        eventually(5, || !TEST_ALERTS.lock().as_ref().is_some_and(Vec::is_empty));
        let told = alerts();
        check.ok("Erklärung nach dem Speichern", told.len() == 1 && told[0].starts_with(&format!("Im Video fehlt Ton: {why}")), format!("{told:?}"));
    } else if card {
        check.ok("ohne Erlaubnis kein Mikrofon", false, "nimmt trotzdem auf");
    }
    Ok(())
}

/// Echte Geräte. Ein anderes Programm spielt `other` Hz und jede Sekunde einen Schlag, Knips selbst spielt `OWN`.
fn devices(check: &mut Checks, out: &Path, other: f64) -> Result<()> {
    allow_microphone(true);
    check.ok("Ausgabegerät da", test_sound::has_output(), "");
    check.ok("Knips spielt selbst einen Ton", sound::play_tone(Some(OWN)), "");
    std::thread::sleep(Duration::from_millis(500));
    let mut beats = vec![];
    for (mode, want, name, file, own) in [
        (Mode::Devices, SYSTEM, "alles außer Knips", "echt-ohne-knips", false),
        (Mode::OutputDevice, SYSTEM, "Ausgabegerät (Windows 10)", "echt-ausgabegeraet", true),
        (Mode::Devices, MICROPHONE, "Mikrofon", "echt-mikrofon", true),
    ] {
        test_sound::set_mode(mode);
        // Auf einem ausgelasteten Rechner stockt die virtuelle Soundkarte selbst einmal: Alle Töne pausieren ein paar Hundertstel
        // und gehen genau dort weiter, wo sie standen (CI 25.12.2026, 30 ms). Verlöre Knips etwas, fehlte es auch beim zweiten Mal.
        let mut again = true;
        let (video, first, track) = loop {
            let video = record(out, file, want, 5.0)?;
            let first = media::TEST_FIRST_FRAME.load(Ordering::SeqCst);
            let track = Track::read(&video.path)?;
            let heard = track.as_ref().map(|t| Steady::of(t, other)).filter(|s| s.level > 0.05 && !s.smooth());
            match heard {
                Some(s) if std::mem::take(&mut again) => println!("   {name}: Aussetzer ({}), noch ein Versuch", s.describe()),
                _ => break (video, first, track),
            }
        };
        let works = video.sources == want && video.problems.is_empty();
        check.ok(&format!("{name}: nimmt auf"), works, format!("{:?}", video.problems));
        if want.microphone && !works {
            consent();
        }
        let Some(track) = track else {
            check.ok(&format!("{name}: Tonspur"), false, "fehlt");
            continue;
        };
        let (steady, ours) = (Steady::of(&track, other), Steady::of(&track, OWN as f64).level);
        let theirs = steady.level;
        check.ok(&format!("{name}: Ton des anderen Programms"), theirs > 0.05, format!("{theirs:.3}"));
        check.ok(&format!("{name}: Ton von Knips {}", if own { "auch" } else { "nicht" }), if own { ours > 0.05 } else { ours < 0.005 }, format!("{ours:.4}"));
        check.ok(&format!("{name}: ohne Aussetzer und Sprünge"), steady.smooth(), steady.describe());
        check.ok(&format!("{name}: Ton endet mit dem Bild"), (track.seconds() - video.seconds).abs() < 0.05, format!("{:.3} s, Bild {:.3} s", track.seconds(), video.seconds));
        beats.push(beat(&track, first));
    }
    sound::play_tone(None);
    // Niemand bemerkt Ton, der bis 45 ms zu früh oder bis 125 ms zu spät kommt (ITU-R BT.1359). Am Mikrofon der virtuellen
    // Soundkarte kommt er später an: Sie puffert selbst.
    let fits = |late: f64, most: f64| late > -45.0 && late < most;
    let together = matches!(beats[..], [Some(others), Some(output), Some(microphone)] if fits(others, 125.0) && fits(output, 125.0) && fits(microphone, 250.0));
    check.ok("Ton und Bild gleichzeitig, auf jedem Weg", together, format!("Schläge nach {beats:.0?} ms"));
    Ok(())
}

/// Für das Protokoll: was Windows über die Erlaubnis fürs Mikrofon gespeichert hat.
fn consent() {
    for root in ["HKLM", "HKCU"] {
        let key = format!(r"{root}\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone");
        let text = std::process::Command::new("reg").args(["query", &key, "/s"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        println!("   {}", text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" · "));
    }
}

/// Ton des anderen Programms (Hz), wenn es eine Soundkarte gibt.
fn tone() -> Option<f64> {
    std::env::var("KNIPS_TEST_TONE").ok()?.parse().ok()
}

pub fn audio(app: &AppHandle, out: &Path) -> Result<()> {
    *TEST_ALERTS.lock() = Some(vec![]);
    let mut check = Checks::default();
    println!("Erzeugte Töne:");
    generated(&mut check, out)?;
    println!("In der App:");
    in_app(&mut check, app, out, tone().is_some())?;
    check.done()
}

pub fn sound(out: &Path) -> Result<()> {
    let mut check = Checks::default();
    match tone() {
        Some(freq) => devices(&mut check, out, freq)?,
        None => println!("Nicht geprüft: keine Soundkarte, auf der ein anderes Programm einen Ton spielt."),
    }
    check.done()
}

/// `--selftest ton <ordner> [hz]`: das andere Programm. Spielt, bis es beendet wird.
pub fn play(freq: f64) -> Result<()> {
    println!("Spiele {freq} Hz");
    test_sound::play(freq, BEAT)
}
