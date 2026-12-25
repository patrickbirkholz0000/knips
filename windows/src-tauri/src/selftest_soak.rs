//! Selbsttest `soak` (Feature `dev`, nur auf Rechnern ohne Nutzer): Knips läuft wochenlang im Hintergrund. Jede Aktion läuft
//! hier oft hintereinander und darf danach weder Handles noch Zeichenobjekte, Threads oder Speicher zurücklassen. Gemessen
//! wird in Ruhe: nach dem Aufwärmen, nach der Hälfte und am Ende. Zwischenspeicher füllen sich einmal, ein Leck wächst immer
//! weiter — deshalb zählt die zweite Hälfte, und wächst darin etwas, eine dritte.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use knips_core::geometry::IRect;
use knips_core::links::CaptureSource;
use knips_core::settings::HotkeyAction;
use knips_platform::{clipboard, monitors, overlay, sample, testinput, testusage, Usage};
use tauri::AppHandle;

use crate::app::{knips, TEST_ALERTS};
use crate::selftest::eventually;
use crate::selftest_safety::{is_open, known, new_video, recording_of, wait_js, Checks};
use crate::selftest_screens::{close, opened, pause};
use crate::{commands, coordinator, menu, wm};

/// Kleinster Verbrauch, sobald nichts mehr läuft. Threads aus dem Vorrat von Windows kommen und gehen, deshalb mehrere Blicke.
fn rest() -> Usage {
    let k = knips();
    eventually(20, || !k.store.writing() && !k.recording.is_busy() && !k.scroll.is_busy() && !overlay::is_active());
    pause(500);
    let mut least = testusage::now();
    for _ in 0..3 {
        pause(200);
        let now = testusage::now();
        least = Usage {
            handles: least.handles.min(now.handles),
            gdi: least.gdi.min(now.gdi),
            user: least.user.min(now.user),
            threads: least.threads.min(now.threads),
            memory: least.memory.min(now.memory),
            web_memory: least.web_memory.min(now.web_memory),
            web_processes: least.web_processes.min(now.web_processes),
        };
    }
    least
}

/// `act` zweimal `half`-mal; urteilt über die zweite Hälfte.
fn repeat(check: &mut Checks, name: &str, half: usize, mut act: impl FnMut() -> Result<()>) -> Result<()> {
    let mut go = |times: usize| -> Result<Duration> {
        let started = Instant::now();
        for n in 0..times {
            act().with_context(|| format!("{name}, Runde {}", n + 1))?;
        }
        Ok(started.elapsed() / times as u32)
    };
    go((half / 4).max(2))?;
    let a = rest();
    let first = go(half)?;
    let b = rest();
    let second = go(half)?;
    let mut seen = vec![a, b, rest()];
    let mut leaks = grown(&seen[1], &seen[2], half);
    if !leaks.is_empty() {
        // Ein Vorrat füllt sich manchmal erst jetzt, etwa an Threads, wenn viele Vorschaubilder auf einmal kommen. Ein Leck wächst
        // danach genauso weiter.
        go(half)?;
        seen.push(rest());
        leaks = grown(&seen[2], &seen[3], half);
    }
    let row = |u: &Usage| {
        format!("{} Handles, {} GDI, {} USER, {} Threads, {:.0} MB, WebView2 {:.0} MB in {}", u.handles, u.gdi, u.user, u.threads, u.memory, u.web_memory, u.web_processes)
    };
    check.ok(&format!("{name}, 2 × {half}"), leaks.is_empty(), format!("{} · {:.0}, dann {:.0} ms je Runde", if leaks.is_empty() { "nichts bleibt liegen".into() } else { leaks.join(", ") }, first.as_secs_f64() * 1000.0, second.as_secs_f64() * 1000.0));
    for u in &seen {
        println!("       {}", row(u));
    }
    Ok(())
}

/// Was von `before` bis `now` deutlich gewachsen ist, dazwischen lief die Aktion `times`-mal.
fn grown(before: &Usage, now: &Usage, times: usize) -> Vec<String> {
    let per = |share: f64, noise: f64| times as f64 * share + noise;
    let counts = [
        ("Handles", before.handles, now.handles, per(0.5, 6.0)),
        ("GDI", before.gdi, now.gdi, per(0.5, 3.0)),
        ("USER", before.user, now.user, per(0.5, 3.0)),
        ("Threads", before.threads, now.threads, 4.0),
        ("Prozesse", before.web_processes, now.web_processes, 1.0),
    ];
    let sizes = [("Speicher", before.memory, now.memory, per(0.5, 12.0)), ("WebView2", before.web_memory, now.web_memory, per(1.0, 40.0))];
    let counts = counts.into_iter().filter(|(_, b, n, limit)| f64::from(*n) - f64::from(*b) > *limit).map(|(what, b, n, _)| format!("{what} +{}", n - b));
    let sizes = sizes.into_iter().filter(|(_, b, n, limit)| n - b > *limit).map(|(what, b, n, _)| format!("{what} +{:.0} MB", n - b));
    counts.chain(sizes).collect()
}

/// Nichts zu tun: Dann darf Knips auch kaum rechnen, es läuft den ganzen Tag, auch auf Akku. Anteil an einem Kern.
fn idle(check: &mut Checks, name: &str, seconds: u64) {
    rest();
    pause(2000);
    let (before, started) = (testusage::busy(), Instant::now());
    pause(seconds * 1000);
    let share = testusage::busy().saturating_sub(before).as_secs_f64() / started.elapsed().as_secs_f64();
    check.ok(name, share < 0.02, format!("{:.2} % eines Kerns", share * 100.0));
}

/// Auswahl mit dem Kürzel öffnen, sobald sie zu sehen ist.
fn select() -> Result<()> {
    knips().coordinator.perform(HotkeyAction::CaptureArea);
    if !eventually(8, overlay::is_active) {
        bail!("Auswahl erscheint nicht");
    }
    pause(250);
    Ok(())
}

pub fn soak(app: &AppHandle) -> Result<()> {
    let k = knips();
    *TEST_ALERTS.lock() = Some(vec![]);
    k.settings.update(|s| {
        s.show_quick_access = true;
        s.quick_access_auto_hide = false;
    });
    k.store.debug_remember_for(Duration::from_millis(300));
    clipboard::set_disabled(false);
    let mut check = Checks::default();
    let m = monitors::primary();
    println!("{}×{}, am Anfang: {:?}", m.rect.width, m.rect.height, rest());

    repeat(&mut check, "Ganzer Bildschirm, Karte zu", 20, || {
        k.coordinator.capture_fullscreen(CaptureSource::User);
        let cards = opened(app, crate::cards::LABEL).context("kein Kartenfenster")?;
        if !wait_js(&cards, "document.querySelectorAll('[data-card]').length", "1", 8) {
            bail!("Karte erscheint nicht");
        }
        k.cards.dismiss_all();
        Ok(())
    })?;
    repeat(&mut check, "Auswahl öffnen und Esc", 12, || {
        select()?;
        for _ in 0..5 {
            testinput::key(0x1B, 0);
            if eventually(1, || !overlay::is_active()) {
                return Ok(());
            }
        }
        bail!("Auswahl geht nicht zu")
    })?;
    repeat(&mut check, "Bereich ziehen", 8, || {
        let before = known().len();
        select()?;
        testinput::drag((m.rect.x + 200, m.rect.y + 150), (m.rect.x + 700, m.rect.y + 500), false);
        if !eventually(8, || known().len() > before) {
            bail!("keine Aufnahme");
        }
        k.cards.dismiss_all();
        Ok(())
    })?;

    let picture = Arc::new(sample::sample_image(800, 520, 1.0));
    repeat(&mut check, "Text erkennen", 10, || coordinator::text_of(&picture).map(|_| ()))?;
    repeat(&mut check, "Anpinnen und schließen", 6, || {
        k.pins.pin(picture.clone(), 1.0)?;
        let pin = opened(app, "pin-").context("kein Pin")?;
        if !wait_js(&pin, "document.images[0]?.complete ? 'da' : ''", "da", 8) {
            bail!("Pin bleibt leer");
        }
        close(app, &pin);
        Ok(())
    })?;
    repeat(&mut check, "Menü auf und zu", 12, || {
        menu::show(app, None);
        if !eventually(5, || menu::is_open(app)) {
            bail!("Menü erscheint nicht");
        }
        pause(80);
        menu::close(app);
        eventually(5, || !menu::is_open(app));
        Ok(())
    })?;
    repeat(&mut check, "Einstellungen auf und zu", 4, || {
        commands::show_settings(app, None);
        let window = opened(app, "settings").context("keine Einstellungen")?;
        wait_js(&window, "document.querySelectorAll('nav button').length > 5 ? 'da' : ''", "da", 8);
        close(app, &window);
        Ok(())
    })?;
    repeat(&mut check, "Verlauf auf und zu", 3, || {
        commands::show_history(app);
        let window = opened(app, "history").context("kein Verlauf")?;
        wait_js(&window, "document.querySelectorAll('.hcard').length > 2 ? 'da' : ''", "da", 8);
        close(app, &window);
        Ok(())
    })?;

    let shot = k.store.add_image(sample::sample_image(1200, 800, 1.0), 1.0, None, None)?;
    k.store.settled(shot.id).context("Aufnahme")?;
    // Schließen wie über das Kreuz: Die Seite prüft erst, ob etwas zu speichern ist.
    let shut = |label: &str, ready: &str| -> Result<()> {
        let window = opened(app, label).context("kein Fenster")?;
        if !wait_js(&window, ready, "da", 15) {
            bail!("Fenster bleibt leer");
        }
        window.close()?;
        if !eventually(8, || !is_open(app, &window)) {
            bail!("Fenster bleibt offen");
        }
        Ok(())
    };
    repeat(&mut check, "Bild-Editor auf und zu", 4, || {
        commands::open_item(app, shot.id, None);
        shut("editor-", "document.querySelector('.ed-stage canvas') ? 'da' : ''")
    })?;
    repeat(&mut check, "Scroll-Screenshot", 4, || {
        let before = known().len();
        k.scroll.begin(m.clone(), IRect::new(100, 100, 500, 400), CaptureSource::Link);
        if !eventually(10, || k.scroll.state().sections > 0) {
            bail!("kein Bild");
        }
        k.scroll.finish(true);
        if !eventually(10, || known().len() > before && !k.scroll.is_busy()) {
            bail!("nichts gespeichert");
        }
        k.cards.dismiss_all();
        Ok(())
    })?;
    let mut video = None;
    repeat(&mut check, "Video aufnehmen", 3, || {
        let before = known();
        recording_of(IRect::new(60, 60, 640, 480))?;
        k.recording.stop(true);
        if !eventually(20, || !k.recording.is_busy() && new_video(&before).is_some()) {
            bail!("kein Video");
        }
        video = new_video(&before).map(|(item, _)| item);
        k.cards.dismiss_all();
        Ok(())
    })?;
    let video = video.context("kein Video")?;
    repeat(&mut check, "Video-Editor auf und zu", 3, || {
        commands::open_item(app, video.id, None);
        shut("video-", "(document.querySelector('video')?.readyState ?? 0) >= 2 ? 'da' : ''")
    })?;

    println!("am Ende: {:?}, {} Aufnahmen", rest(), known().len());
    idle(&mut check, "Im Leerlauf rechnet Knips kaum", 15);
    k.coordinator.capture_fullscreen(CaptureSource::User);
    opened(app, crate::cards::LABEL).context("kein Kartenfenster")?;
    idle(&mut check, "… auch wenn eine Karte wartet", 10);
    println!("nach einer Weile Ruhe: {:?}", rest());
    clipboard::set_disabled(true);
    if let Some(window) = wm::get(app, crate::cards::LABEL) {
        let _ = window.hide();
    }
    check.done()
}
