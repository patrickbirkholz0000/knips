//! Selbsttest `crash` (Feature `dev`, nur auf Rechnern ohne Nutzer): Knips endet mitten in einer Bildschirmaufnahme, wie bei einem
//! Absturz oder im Task-Manager. Ein zweiter Prozess nimmt auf (`absturz-kind`), der Test beendet ihn und tut dann, was der
//! nächste Start tut. Danach liegt ein gewöhnliches Video in der Ablage, mit Bild und Ton bis kurz vor dem Ende.

use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use knips_core::geometry::IRect;
use knips_core::mp4;
use knips_platform::media::test_sound::{self, Mode};
use knips_platform::{media, monitors, testinput};
use tauri::AppHandle;

use crate::app::{knips, TEST_ALERTS};
use crate::hud::TEST_SHOWN;
use crate::paths;
use crate::recording::{interrupted, rescue_interrupted};
use crate::selftest_audio::Track;
use crate::selftest_media::{check_recording_export, MouseMover};
use crate::selftest_monitors::deviation;
use crate::selftest_safety::{alerts, file, known, new_video, Checks};

/// Aufgenommener Bereich. Darin stehen Farbbalken, darüber kreist die Maus.
const AREA: IRect = IRect { x: 200, y: 150, width: 640, height: 480 };
/// So viel darf am Ende fehlen (Sekunden).
const LOST: f64 = 1.5;
/// So kurz vor dem Ende springt der Mauszeiger noch einmal ins Bild (Sekunden), an diese Stelle.
const LATE: f64 = 1.7;
const SPOT: (i32, i32) = (40, 430);

/// Der Prozess, der mittendrin endet: nimmt Bild und beide Töne auf, bis ihn der Test beendet, höchstens eine Minute.
pub fn child(path: &Path) -> Result<()> {
    test_sound::set_mode(Mode::Tones);
    let options = media::RecordOptions {
        monitor: monitors::primary(),
        rect: AREA,
        width: AREA.width as u32,
        height: AREA.height as u32,
        fps: 30,
        show_cursor: true,
        show_clicks: false,
        microphone: true,
        system_audio: true,
        hevc: false,
        path: path.to_path_buf(),
    };
    let _recorder = media::Recorder::start(options, Box::new(|e| println!("Aufnahmefehler: {e}")))?;
    println!("läuft");
    std::thread::sleep(Duration::from_secs(60));
    Ok(())
}

/// Nimmt in einem zweiten Prozess auf und beendet ihn. Erst bewegt sich etwas, dann steht das Bild. Liefert, wie lange er lief, und
/// wie die Datei gewachsen ist (Sekunden, Bytes).
fn crash(out: &Path, path: &Path, moving: f64, still: f64) -> Result<(f64, Vec<(f64, u64)>)> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--selftest", "absturz-kind"])
        .args([&out.join("kind"), path])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let lines = BufReader::new(child.stdout.take().context("keine Ausgabe")?).lines();
    let (tx, rx) = channel();
    std::thread::spawn(move || lines.map_while(Result::ok).all(|line| tx.send(line).is_ok()));
    match rx.recv_timeout(Duration::from_secs(40)) {
        Ok(line) if line == "läuft" => {}
        other => {
            let _ = child.kill();
            bail!("Aufnahme im zweiten Prozess startet nicht: {other:?}");
        }
    }
    let started = Instant::now();
    let mut growth: Vec<(f64, u64)> = vec![];
    let mut watch = |until: f64| {
        while started.elapsed().as_secs_f64() < until {
            let size = File::open(path).and_then(|f| f.metadata()).map_or(0, |m| m.len());
            if growth.last().is_none_or(|(_, last)| *last != size) {
                growth.push((started.elapsed().as_secs_f64(), size));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let screen = monitors::primary();
    let mover = MouseMover::start(&screen);
    watch(moving);
    drop(mover);
    testinput::move_to(screen.rect.right() - 4, screen.rect.bottom() - 4);
    if still > 2.0 * LATE {
        watch(moving + still - LATE);
        testinput::move_to(screen.rect.x + AREA.x + SPOT.0, screen.rect.y + AREA.y + SPOT.1);
    }
    watch(moving + still);
    // Wie im Task-Manager: Der Prozess ist sofort weg, nichts räumt auf.
    child.kill()?;
    let ran = started.elapsed().as_secs_f64();
    child.wait()?;
    match rx.recv_timeout(Duration::from_secs(1)) {
        Ok(line) => bail!("zweiter Prozess: {line}"),
        Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => Ok((ran, growth)),
    }
}

/// Was von `raw` übrig wäre, wenn nur die ersten `share` davon auf der Platte stünden, danach `zeros` leere Bytes (so sieht eine Datei
/// nach einem Stromausfall aus). Länge in Sekunden.
fn remains(raw: &Path, to: &Path, share: f64, zeros: usize) -> Result<f64> {
    std::fs::copy(raw, to)?;
    let mut f = File::options().write(true).open(to)?;
    f.set_len((f.metadata()?.len() as f64 * share) as u64)?;
    f.seek(SeekFrom::End(0))?;
    f.write_all(&vec![0; zeros])?;
    drop(f);
    media::settle(to)?;
    let info = media::probe(to)?;
    let frame = media::FrameReader::open(to, None)?.frame_at(info.duration - 0.05)?.context("kein Bild")?;
    let off = deviation(&frame, IRect::new(0, 0, AREA.width, AREA.height));
    ensure!(info.duration < 1.0 || off <= 30, "letztes Bild falsch (Abweichung {off})");
    Ok(info.duration)
}

/// Läuft das Video schon als gewöhnliches, ohne Stücke?
fn ordinary(path: &Path) -> Result<bool> {
    Ok(mp4::flatten(&mut File::options().read(true).write(true).open(path)?)?.is_none())
}

pub fn run(_app: &AppHandle, out: &Path) -> Result<()> {
    let k = knips();
    *TEST_ALERTS.lock() = Some(vec![]);
    k.settings.update(|s| s.show_quick_access = false);
    let mut check = Checks::default();
    let place = |name: &str| -> PathBuf { paths::temp_dir().join(format!("aufnahme-{name}.mp4")) };
    paths::ensure(&paths::temp_dir());
    let _bars = testinput::show_pattern(AREA)?;

    let started = Instant::now();
    let usable = media::pieces_available(false);
    check.ok("Knips traut diesem Rechner Aufnahmen in Stücken zu", usable, format!("geprüft in {:.2} s", started.elapsed().as_secs_f64()));

    println!("Mitten in der Aufnahme beendet:");
    let path = place("absturz");
    let (ran, growth) = crash(out, &path, 4.0, 6.0)?;
    let steps: Vec<String> = growth.iter().map(|(t, size)| format!("{t:.1} s: {} KB", size / 1024)).collect();
    println!("   Datei wächst: {}", steps.join(", "));
    let raw = out.join("absturz-roh.mp4");
    std::fs::copy(&path, &raw)?;
    println!("   roh lesbar: {:?}", media::probe(&raw).map(|i| i.duration).map_err(|e| format!("{e:#}")));
    let copy = out.join("absturz-umgebaut.mp4");
    std::fs::copy(&raw, &copy)?;
    let flat = mp4::flatten(&mut File::options().read(true).write(true).open(&copy)?)?;
    println!("   {}", flat.map_or("keine Stücke".into(), |f| format!("{} Stücke, {:.2} s von {ran:.2} s", f.fragments, f.seconds)));

    TEST_SHOWN.lock().clear();
    let before = known();
    let left = interrupted();
    check.ok("die Datei liegt noch da", left == [path.clone()], format!("{left:?}"));
    let rescued = rescue_interrupted(left);
    let (item, seconds) = new_video(&before).context("nichts gerettet")?;
    let shown = std::mem::take(&mut *TEST_SHOWN.lock());
    check.ok("der nächste Start rettet sie und sagt es", rescued == 1 && interrupted().is_empty() && shown.iter().any(|t| t == "Unterbrochene Aufnahme gerettet"), format!("{rescued}, {shown:?}"));
    check.ok("fast bis zum Ende, auch wenn sich nichts mehr bewegt", seconds > ran - LOST && seconds < ran + 0.5, format!("{seconds:.2} von {ran:.2} s"));
    let video = file(&item);
    check.ok("ein gewöhnliches Video", ordinary(&video)?, "");
    let bars = IRect::new(0, 0, AREA.width, AREA.height);
    let mut frames = media::FrameReader::open(&video, None)?;
    // Unterwegs fährt die Maus durchs Bild, deshalb zählt nur das Ende.
    let last = frames.frame_at(seconds - 0.1)?.context("kein letztes Bild")?;
    check.ok("letztes Bild", last.dimensions() == (640, 480) && deviation(&last, bars) <= 4, format!("Abweichung {}", deviation(&last, bars)));
    last.save(out.join("letztes-bild.png"))?;
    let bar = testinput::PATTERN_COLORS[0];
    let pointer = |img: &image::RgbaImage| {
        let off = |x: i32, y: i32| (0..3).map(|c| img.get_pixel(x as u32, y as u32).0[c].abs_diff(bar[c])).max().unwrap_or(0);
        (0..14 * 20).map(|n| off(SPOT.0 + n % 14, SPOT.1 + n / 14)).max().unwrap_or(0)
    };
    let earlier = frames.frame_at(ran - LATE - 1.0)?.context("kein Bild davor")?;
    check.ok("auch, was sich kurz davor noch geändert hat", pointer(&last) > 60 && pointer(&earlier) < 40, format!("Mauszeiger {}, davor {}", pointer(&last), pointer(&earlier)));
    let middle = frames.frame_at(2.0)?.context("kein Bild bei 2 s")?;
    check.ok("Bild bei 2 s", deviation(&middle, bars) <= 60, format!("Abweichung {}", deviation(&middle, bars)));
    drop(frames);
    let track = Track::read(&video)?.context("keine Tonspur")?;
    let late = track.late(0.0);
    check.ok("Ton passt zum Bild", late.abs() <= track.rate as i64 / 200, format!("{late} Werte"));
    check.ok("Ton so lang wie das Bild", (track.seconds() - seconds).abs() < 0.6, format!("{:.2} s, Bild {seconds:.2} s", track.seconds()));
    let exported = check_recording_export(&video);
    check.ok("lässt sich bearbeiten", exported.is_ok(), format!("{:?}", exported.err()));

    println!("Nur ein Teil ist auf der Platte angekommen:");
    let mut lengths = vec![];
    for (share, zeros) in [(0.995, 0), (0.9, 4096), (0.7, 0), (0.45, 70_000), (0.2, 0)] {
        match remains(&raw, &out.join("rest.mp4"), share, zeros) {
            Ok(seconds) => lengths.push(seconds),
            Err(e) => check.ok(&format!("{:.1} %, danach {zeros} leere Bytes", share * 100.0), false, format!("{e:#}")),
        }
    }
    let falling = lengths.windows(2).all(|w| w[1] <= w[0]) && lengths.last().is_some_and(|s| *s > 0.0);
    check.ok("jeder Rest ist ein Video", falling, format!("{lengths:.2?} s"));

    println!("Gleich nach dem Start beendet:");
    let path = place("sofort");
    let (ran, _) = crash(out, &path, 0.2, 0.0)?;
    let before = known();
    let rescued = rescue_interrupted(interrupted());
    let kept = new_video(&before).map(|(_, d)| d);
    check.ok("kein Rest bleibt liegen", interrupted().is_empty() && (rescued == 1) == kept.is_some(), format!("{ran:.2} s, gerettet {kept:?}"));

    println!("Gerade nicht zu retten:");
    let path = place("fest");
    std::fs::copy(&raw, &path)?;
    let before = known();
    let held = hold(&path)?;
    let rescued = rescue_interrupted(interrupted());
    check.ok("ein anderes Programm hält sie fest: Sie bleibt liegen", rescued == 0 && path.is_file() && new_video(&before).is_none(), format!("{rescued}"));
    drop(held);
    let rescued = rescue_interrupted(interrupted());
    check.ok("danach klappt es", rescued == 1 && !path.exists() && new_video(&before).is_some(), format!("{rescued}"));

    let said = alerts();
    check.ok("keine Fehlermeldung", said.is_empty(), format!("{said:?}"));
    let _ = std::fs::remove_file(out.join("rest.mp4"));
    check.done()
}

/// Ein anderes Programm liest die Datei und lässt solange niemanden schreiben.
#[cfg(windows)]
fn hold(path: &Path) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    Ok(File::options().read(true).share_mode(1).open(path)?)
}

#[cfg(not(windows))]
fn hold(path: &Path) -> Result<File> {
    Ok(File::open(path)?)
}
