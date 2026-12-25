//! Selbsttest `monitors` (Feature `dev`, nur auf Rechnern ohne Nutzer: stellt die Bildschirme um). Ein zweiter Bildschirm mit
//! eigener Skalierung liegt rechts vom ersten, dann links oberhalb (negative Koordinaten), steht hochkant, bekommt HDR und wird
//! abgesteckt.
//! Karten, Auswahl, Fenster, Aufnahmen und Farben müssen dort so stimmen wie auf dem ersten. In der CI richtet ihn
//! `scripts/second-screen.ps1` ein, ohne zweiten Bildschirm gibt es nichts zu prüfen.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use knips_core::geometry::IRect;
use knips_core::links::CaptureSource;
use knips_core::model::{CaptureItem, CaptureKind, Id, ImageFormat};
use knips_core::settings::HotkeyAction;
use knips_core::{cards as grid, imageops, RgbaImage};
use knips_platform::{media, monitors, overlay, sample, testdisplay, testinput, Monitor};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::app::{knips, TEST_ALERTS};
use crate::paths;
use crate::selftest::{eventually, probe, shoot};
use crate::selftest_safety::{alerted, alerts, file, known, new_video, recording_on, wait_js, Checks};
use crate::selftest_screens::{area, card, click_on, close, inside, opened, pause, shot, show_cards, shown};

/// Wo die Farbbalken liegen (auf dem zweiten Bildschirm).
const BARS: IRect = IRect { x: 300, y: 200, width: 800, height: 400 };

type Known = std::collections::HashSet<Id>;

fn find(name: &str) -> Option<Monitor> {
    monitors::list().into_iter().find(|m| m.name == name)
}

/// Bildschirm hinstellen und warten, bis Knips reagiert hat.
fn arrange(name: &str, rect: IRect, percent: u32) -> Result<Monitor> {
    testdisplay::place(name, rect)?;
    if !eventually(8, || find(name).is_some_and(|m| m.rect == rect)) {
        bail!("{name} liegt nicht bei {rect:?}, sondern bei {:?}", find(name).map(|m| m.rect));
    }
    testdisplay::set_scale(name, percent)?;
    let scale = percent as f64 / 100.0;
    if !eventually(8, || find(name).is_some_and(|m| m.scale == scale && m.rect == rect)) {
        bail!("{name} bleibt bei der Skalierung {:?}", find(name).map(|m| m.scale));
    }
    pause(1500);
    find(name).context("Bildschirm verschwunden")
}

/// Stellt am Ende wieder her, was vorher war — auch nach einem Fehler: ein Bildschirm, 100 %, ohne HDR.
struct Restore(String);

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = testdisplay::set_hdr(&self.0, false);
        let _ = testdisplay::set_scale(&self.0, 100);
        let _ = testdisplay::unplug(&self.0);
    }
}

pub fn monitors(app: &AppHandle, out: &Path) -> Result<()> {
    let k = knips();
    *TEST_ALERTS.lock() = Some(vec![]);
    let first = monitors::primary();
    if let Err(err) = testdisplay::extend() {
        println!("{err:#}");
    }
    let other = || monitors::list().into_iter().find(|m| !m.primary);
    if !eventually(10, || other().is_some()) {
        println!("Kein zweiter Bildschirm, nichts zu prüfen.");
        return Ok(());
    }
    let name = other().context("Bildschirm verschwunden")?.name;
    println!("Erster {}×{} mit {} %, zweiter {name}: {:?}, Skalierung {:?}", first.rect.width, first.rect.height, first.scale * 100.0, testdisplay::resolutions(&name), testdisplay::scales(&name));
    let _restore = Restore(name.clone());
    k.settings.update(|s| {
        s.show_quick_access = true;
        s.quick_access_auto_hide = false;
    });
    let mut check = Checks::default();
    let right = IRect::new(first.rect.right(), 0, 1920, 1080);
    // Der dritte steht hochkant: Gedrehte Bildschirme nimmt Knips auf einem anderen Weg auf (Graphics Capture, `Dda::open`).
    for (place, rect, percent) in [
        ("rechts", right, 150),
        ("links oberhalb", IRect::new(-2560, -200, 2560, 1440), 125),
        ("links hochkant", IRect::new(-1440, -600, 1440, 2560), 125),
    ] {
        println!("{place}, {}×{}, {percent} %:", rect.width, rect.height);
        let m = arrange(&name, rect, percent)?;
        check.ok("beide Bildschirme an ihrem Platz", monitors::list().len() == 2 && monitors::primary().rect == first.rect, format!("{:?}", monitors::list().iter().map(|m| (m.rect, m.work, m.scale)).collect::<Vec<_>>()));
        windows(app, &mut check, out, &m, &format!("{percent}{}", if rect.height > rect.width { "-hochkant" } else { "" }))?;
        captures(app, &mut check, &m)?;
        recordings(app, &mut check, &m)?;
    }
    small(app, &mut check, &name, right, out)?;
    hdr(app, &mut check, &name, right, out)?;
    unplugged(app, &mut check, &name, right, out)?;
    check.done()
}

// ------------------------------------------------------------------ Fenster

/// Größe eines Fensters in Punkten des Bildschirms.
fn points(window: &WebviewWindow, m: &Monitor) -> Result<(f64, f64)> {
    let r = area(window)?;
    Ok((r.width as f64 / m.scale, r.height as f64 / m.scale))
}

fn close_to(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() <= 2.0 && (a.1 - b.1).abs() <= 2.0
}

/// Pixel je Punkt der Seite.
pub(crate) fn ratio(window: &WebviewWindow) -> Result<f64> {
    Ok(probe(window, "String(devicePixelRatio)", Duration::from_secs(3))?.parse()?)
}

/// Karten, Editor, Einblendung, Menü, angepinntes Bild und Einstellungen auf dem zweiten Bildschirm.
fn windows(app: &AppHandle, check: &mut Checks, out: &Path, m: &Monitor, name: &str) -> Result<()> {
    let k = knips();
    let on = |x: i32, y: i32| (m.rect.x + x, m.rect.y + y);
    testinput::move_to(on(500, 400).0, on(500, 400).1);
    let items = [shot(1, m.scale)?, shot(2, m.scale)?];
    let cards = show_cards(app, &items, m)?;
    let want = grid::panel_size(2, k.cards.state().rows);
    check.ok("Karten in seiner Ecke und Größe", inside(&cards, m.work) && close_to(points(&cards, m)?, want), format!("{:?} in {:?}, erwartet {want:?} Punkte", area(&cards)?, m.work));
    shoot(app, cards.label(), out, &format!("karten-{name}.png"))?;
    click_on(&cards, &card(&items[1], ""), (0.5, 0.07))?;
    let editor = opened(app, "editor-").context("kein Editor")?;
    wait_js(&editor, "document.querySelector('.ed-stage canvas') ? 'da' : ''", "da", 15);
    pause(600);
    check.ok(
        "Klick trifft die richtige Karte, der Editor öffnet dort",
        editor.label() == format!("editor-{}", items[1].id) && inside(&editor, m.work) && ratio(&editor)? == m.scale,
        format!("{:?}, Faktor {}", area(&editor)?, ratio(&editor)?),
    );
    shoot(app, editor.label(), out, &format!("editor-{name}.png"))?;
    close(app, &editor);
    k.cards.dismiss_all();

    testinput::move_to(on(500, 400).0, on(500, 400).1);
    pause(100);
    k.hud.show("Kopiert", "check");
    pause(300);
    let hud = app.get_webview_window(crate::hud::LABEL).context("keine Einblendung")?;
    check.ok("Einblendung dort, wo die Maus ist", inside(&hud, m.work) && close_to(points(&hud, m)?, (520.0, 56.0)), format!("{:?}", area(&hud)?));
    crate::menu::show(app, Some(on(900, 700)));
    pause(700);
    let menu = app.get_webview_window(crate::menu::LABEL).context("kein Menü")?;
    check.ok("Menü", inside(&menu, m.work) && (points(&menu, m)?.0 - crate::menu::WIDTH).abs() <= 2.0, format!("{:?}", area(&menu)?));
    shoot(app, menu.label(), out, &format!("menu-{name}.png"))?;
    crate::menu::close(app);

    // Angepinnt: genau so groß wie auf dem Bildschirm. Auf den anderen gezogen, behält es seine Größe in Punkten.
    k.pins.pin(Arc::new(sample::sample_image((320.0 * m.scale) as u32, (200.0 * m.scale) as u32, m.scale)), m.scale)?;
    let pin = opened(app, "pin-").context("kein Pin")?;
    pause(400);
    check.ok("angepinntes Bild in Originalgröße", inside(&pin, m.work) && close_to(points(&pin, m)?, (320.0, 200.0)), format!("{:?}", area(&pin)?));
    let home = monitors::primary();
    pin.set_position(tauri::PhysicalPosition::new(home.work.x + 60, home.work.y + 60))?;
    pause(600);
    check.ok("auf den ersten gezogen: gleiche Größe in Punkten", inside(&pin, home.work) && close_to(points(&pin, &home)?, (320.0, 200.0)), format!("{:?}", area(&pin)?));
    close(app, &pin);

    crate::commands::show_settings(app, Some("start".into()));
    let settings = opened(app, "settings").context("keine Einstellungen")?;
    if !wait_js(&settings, "document.querySelectorAll('.st-check').length > 0 ? 'da' : ''", "da", 10) {
        bail!("Einstellungen laden nicht");
    }
    check.ok("Einstellungen öffnen dort, scharf", inside(&settings, m.work) && ratio(&settings)? == m.scale, format!("{:?}, Faktor {}", area(&settings)?, ratio(&settings)?));
    shoot(app, settings.label(), out, &format!("einstellungen-{name}.png"))?;
    let before = settings.inner_size()?;
    settings.set_position(tauri::PhysicalPosition::new(home.work.x + 20, home.work.y + 20))?;
    eventually(5, || ratio(&settings).is_ok_and(|r| r == home.scale));
    pause(300);
    let (now, want) = (settings.inner_size()?, before.width as f64 / m.scale * home.scale);
    check.ok("auf den ersten gezogen: passt sich an", ratio(&settings)? == home.scale && (now.width as f64 - want).abs() <= 2.0, format!("{now:?}, erwartet {want} breit, Faktor {}", ratio(&settings)?));
    close(app, &settings);
    Ok(())
}

/// So wenig Platz wie möglich: Bei 1080p lässt Windows höchstens 175 % zu, übrig bleiben 617 Punkte Höhe samt Taskleiste. Jedes
/// Fenster muss mit Titelleiste darauf passen.
fn small(app: &AppHandle, check: &mut Checks, name: &str, place: IRect, out: &Path) -> Result<()> {
    let k = knips();
    // Wie weit Windows die Skalierung zulässt, hängt von der Auflösung ab.
    arrange(name, place, 100)?;
    let percent = *testdisplay::scales(name)?.last().context("keine Skalierung")?;
    let m = arrange(name, place, percent)?;
    println!("wenig Platz, {percent} %, {:.0}×{:.0} Punkte:", m.work_points().0, m.work_points().1);
    testinput::move_to(m.rect.x + 700, m.rect.y + 400);
    let item = shot(3, m.scale)?;
    let open: [(&str, &str, Box<dyn Fn()>); 5] = [
        ("Einstellungen", "settings", Box::new(|| crate::commands::show_settings(app, Some("shortcuts".into())))),
        ("Verlauf", "history", Box::new(|| crate::commands::show_history(app))),
        ("Bild-Editor", "editor-", Box::new(|| crate::commands::open_item(app, item.id, None))),
        ("Einwilligung", crate::telemetry::CONSENT_LABEL, Box::new(|| crate::telemetry::show_consent(app))),
        ("Menü", crate::menu::LABEL, Box::new(|| crate::menu::show(app, Some((m.rect.x + 700, m.rect.bottom() - 10))))),
    ];
    for (title, label, show) in open {
        show();
        let window = opened(app, label).with_context(|| format!("{title} erscheint nicht"))?;
        let fits = eventually(5, || window.is_visible().unwrap_or(false) && inside(&window, m.work));
        pause(700);
        check.ok(&format!("{title} passt"), fits, format!("{:?} in {:?}", area(&window)?, m.work));
        shoot(app, window.label(), out, &format!("klein-{label}.png").replace("-.", "."))?;
        if label == crate::menu::LABEL {
            crate::menu::close(app);
        } else {
            close(app, &window);
        }
    }
    k.cards.dismiss_all();
    Ok(())
}

// ------------------------------------------------------------------ Standbilder

/// Neueste Aufnahme, die vor dem Aufruf noch nicht da war, mit ihrem Original.
fn taken(before: &Known) -> Result<(CaptureItem, RgbaImage)> {
    let new = || knips().store.items().into_iter().find(|i| i.kind == CaptureKind::Image && !before.contains(&i.id));
    eventually(10, || new().is_some());
    let item = new().context("keine Aufnahme")?;
    let item = knips().store.settled(item.id).context("Eintrag fehlt")?;
    let image = imageops::load(&knips().store.original_path(&item))?;
    Ok((item, image))
}

/// Größte Abweichung der acht Farbbalken (0…255), je in der Mitte gemittelt. `bars`: ihre Lage im Bild.
pub(crate) fn deviation(img: &RgbaImage, bars: IRect) -> i32 {
    let n = testinput::PATTERN_COLORS.len() as i32;
    let mut worst = 0;
    for (i, want) in testinput::PATTERN_COLORS.iter().enumerate() {
        let spot = IRect::new(bars.x + bars.width * (3 * i as i32 + 1) / (3 * n), bars.y + bars.height * 2 / 5, bars.width / (3 * n), bars.height / 5);
        let Some(part) = imageops::crop(img, spot).filter(|p| p.width() as i32 == spot.width && p.height() as i32 == spot.height) else { return 255 };
        for (channel, want) in want.iter().enumerate() {
            let mean = part.pixels().map(|p| p.0[channel] as f64).sum::<f64>() / (part.width() * part.height()) as f64;
            worst = worst.max((mean - *want as f64).abs().round() as i32);
        }
    }
    worst
}

/// Fenster eines anderen Programms mit Farbbalken; schließt beim Drop.
struct OtherApp(Child);

impl OtherApp {
    fn start(rect: IRect) -> Result<Self> {
        let place = [rect.x, rect.y, rect.width, rect.height].map(|v| v.to_string());
        let me = Self(Command::new(std::env::current_exe()?).args(["--selftest", "flaeche"]).arg(paths::temp_dir()).args(place).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        let there = || knips_platform::capture::windows().iter().any(|w| w.rect == rect);
        ensure!(eventually(10, there), "Fenster des anderen Programms erscheint nicht");
        pause(300);
        Ok(me)
    }
}

impl Drop for OtherApp {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Der Prozess hinter `OtherApp`: zeigt sein Fenster, bis der Test ihn beendet, höchstens fünf Minuten.
pub fn other_app(args: &[String]) -> Result<()> {
    let place: Vec<i32> = args.iter().filter_map(|a| a.parse().ok()).collect();
    let [x, y, width, height] = place[..] else { bail!("Lage fehlt: x y breite höhe") };
    let _window = testinput::show_pattern_window(IRect::new(x, y, width, height))?;
    std::thread::sleep(Duration::from_secs(300));
    Ok(())
}

/// Fenstermodus: das Fenster eines anderen Programms anklicken.
fn window_mode(check: &mut Checks, m: &Monitor) -> Result<()> {
    let rect = IRect::new(m.rect.x + 200, m.rect.y + 150, 640, 360);
    let _window = OtherApp::start(rect)?;
    let before = known();
    let middle = (rect.x + rect.width / 2, rect.y + rect.height / 2);
    testinput::move_to(middle.0, middle.1);
    knips().coordinator.capture_interactive(true, CaptureSource::User);
    ensure!(eventually(8, overlay::is_active), "Auswahl erscheint nicht");
    pause(700);
    testinput::click(middle.0, middle.1);
    let (item, image) = taken(&before)?;
    let off = deviation(&image, IRect::new(0, 0, rect.width, rect.height));
    check.ok("Fenster anklicken: nur dieses Fenster, richtige Farben", image.dimensions() == (640, 360) && item.scale == m.scale && off <= 3, format!("{:?}, Faktor {}, Abweichung {off}", image.dimensions(), item.scale));
    knips().cards.dismiss_all();
    Ok(())
}

/// Ganzer Bildschirm unter der Maus.
fn whole_screen(check: &mut Checks, m: &Monitor, bars: bool) -> Result<()> {
    testinput::move_to(m.rect.x + 40, m.rect.y + 40);
    pause(150);
    let before = known();
    knips().coordinator.perform(HotkeyAction::CaptureFullscreen);
    let (item, image) = taken(&before)?;
    let off = if bars { deviation(&image, BARS) } else { 0 };
    let size = (m.rect.width as u32, m.rect.height as u32);
    check.ok(&format!("„Ganzer Bildschirm“ mit der Maus auf {}", m.name), image.dimensions() == size && item.scale == m.scale && off <= 3, format!("{:?}, Faktor {}, Abweichung {off}", image.dimensions(), item.scale));
    knips().cards.dismiss_all();
    Ok(())
}

fn captures(app: &AppHandle, check: &mut Checks, m: &Monitor) -> Result<()> {
    let k = knips();
    let on = |x: i32, y: i32| (m.rect.x + x, m.rect.y + y);
    let home = monitors::primary();
    let _pattern = testinput::show_pattern(BARS.offset(m.rect.x, m.rect.y))?;
    pause(400);
    let select = |from: (i32, i32), to: (i32, i32)| -> Result<(CaptureItem, RgbaImage)> {
        let before = known();
        k.coordinator.perform(HotkeyAction::CaptureArea);
        ensure!(eventually(8, overlay::is_active), "Auswahl erscheint nicht");
        pause(700);
        testinput::drag(from, to, false);
        taken(&before)
    };
    // Genau über die Balken gezogen: Größe, Lage und Farben.
    let (item, image) = select(on(BARS.x, BARS.y), on(BARS.right(), BARS.bottom()))?;
    let near = |a: u32, b: i32| (a as i32 - b).abs() <= 2;
    let off = deviation(&image, IRect::new(0, 0, image.width() as i32, image.height() as i32));
    check.ok("Bereich ziehen: dieselben Pixel, seine Skalierung", near(image.width(), BARS.width) && near(image.height(), BARS.height) && item.scale == m.scale && off <= 2, format!("{:?}, Faktor {}, Abweichung {off}", image.dimensions(), item.scale));
    let cards = app.get_webview_window(crate::cards::LABEL).context("kein Kartenfenster")?;
    check.ok("die Karte erscheint dort", eventually(5, || inside(&cards, m.work)), format!("{:?}", area(&cards)?));
    let before = known();
    testinput::move_to(home.rect.x + 40, home.rect.y + 40);
    k.coordinator.perform(HotkeyAction::CaptureLastArea);
    let (_, again) = taken(&before)?;
    check.ok("„Letzter Bereich“: noch einmal genau derselbe", again == image, format!("{:?}", again.dimensions()));
    k.cards.dismiss_all();
    // Über den Rand auf den ersten Bildschirm gezogen: Die Auswahl endet am Rand.
    let (from, to) = if m.rect.x >= home.rect.right() { (on(180, 640), (home.rect.right() - 120, on(0, 700).1)) } else { (on(m.rect.width - 180, 640), (home.rect.x + 120, on(0, 700).1)) };
    let (_, image) = select(from, to)?;
    check.ok("über den Rand gezogen: endet am Rand", near(image.width(), 180) && near(image.height(), 60), format!("{:?}", image.dimensions()));
    k.cards.dismiss_all();
    whole_screen(check, m, true)?;
    whole_screen(check, &home, false)?;
    window_mode(check, m)?;
    scrolling(app, check, m)
}

/// Scroll-Screenshot über den Balken: Leiste im Bild, Farben stimmen.
fn scrolling(app: &AppHandle, check: &mut Checks, m: &Monitor) -> Result<()> {
    let k = knips();
    let before = known();
    k.scroll.begin(m.clone(), BARS, CaptureSource::Link);
    ensure!(eventually(10, || k.scroll.state().sections > 0), "Scroll-Screenshot beginnt nicht");
    pause(500);
    let panel = app.get_webview_window(crate::scroll::PANEL).context("keine Scroll-Leiste")?;
    let place = area(&panel)?;
    let fits = inside(&panel, m.work);
    k.scroll.finish(true);
    let (item, image) = taken(&before)?;
    let off = deviation(&image, IRect::new(0, 0, BARS.width, BARS.height));
    check.ok("Scroll-Screenshot", fits && image.dimensions() == (BARS.width as u32, BARS.height as u32) && item.scale == m.scale && off <= 3, format!("Leiste {place:?}, {:?}, Abweichung {off}", image.dimensions()));
    k.cards.dismiss_all();
    Ok(())
}

// ------------------------------------------------------------------ Videos

/// Maus oberhalb der Balken bewegen, damit neue Bilder kommen.
fn wiggle(m: &Monitor, seconds: f64) {
    let start = Instant::now();
    let mut i = 0;
    while start.elapsed().as_secs_f64() < seconds {
        testinput::move_to(m.rect.x + BARS.x + 40 + i % 300, m.rect.y + BARS.y - 60 + i % 7);
        i += 5;
        pause(25);
    }
}

/// Aufnahme beenden und auf das fertige Video warten.
fn video(before: &Known) -> Result<(CaptureItem, media::VideoInfo)> {
    let k = knips();
    k.recording.stop(true);
    eventually(20, || new_video(before).is_some() && !k.recording.is_busy());
    let (item, _) = new_video(before).with_context(|| format!("kein Video: {:?}", alerts()))?;
    let info = media::probe(&file(&item))?;
    Ok((item, info))
}

/// Bereich um die Balken, so weit, dass auch die Maus darüber noch hineinpasst.
fn around(m: &Monitor) -> IRect {
    // Ein ganzes Vielfaches der Skalierung: Jeder Punkt wird ein Pixel, die Balken liegen genau.
    let step = (m.scale * 4.0) as i32;
    let grow = 80 / step * step;
    IRect::new(BARS.x - grow, BARS.y - grow, (BARS.width + 2 * grow) / step * step, (BARS.height + 2 * grow) / step * step)
}

/// Lage der Balken im Video eines Ausschnitts `rect` in Bildschirmgröße.
fn bars_in(rect: IRect, m: &Monitor) -> IRect {
    let at = |v: i32| (v as f64 / m.scale).round() as i32;
    IRect::new(at(BARS.x - rect.x), at(BARS.y - rect.y), at(BARS.width), at(BARS.height))
}

fn recordings(app: &AppHandle, check: &mut Checks, m: &Monitor) -> Result<()> {
    let k = knips();
    k.settings.update(|s| s.show_quick_access = false);
    let _pattern = testinput::show_pattern(BARS.offset(m.rect.x, m.rect.y))?;
    let whole = IRect::new(0, 0, m.rect.width, m.rect.height);
    for (name, rect) in [("Bereich", around(m)), ("ganzer Bildschirm", whole)] {
        let before = known();
        recording_on(m, rect)?;
        let bar = app.get_webview_window(crate::recording::CONTROLS).context("keine Leiste")?;
        let (place, fits) = (area(&bar)?, inside(&bar, m.work));
        let (item, info) = video(&before)?;
        let frame = media::FrameReader::open(&file(&item), None)?.frame_at(info.duration * 0.6)?.context("kein Bild")?;
        let want = ((rect.width as f64 / m.scale / 2.0) as u32 * 2, (rect.height as f64 / m.scale / 2.0) as u32 * 2);
        let off = deviation(&frame, bars_in(rect, m));
        check.ok(&format!("Video, {name}: richtiger Ausschnitt, Größe und Farben"), fits && (info.width, info.height) == want && off <= 10, format!("{}×{}, erwartet {want:?}, Abweichung {off}, Leiste {place:?}", info.width, info.height));
    }
    k.settings.update(|s| s.show_quick_access = true);
    Ok(())
}

// ------------------------------------------------------------------ HDR

/// HDR umschalten und warten, bis es gilt.
fn switch_hdr(name: &str, on: bool) -> Result<()> {
    testdisplay::set_hdr(name, on)?;
    ensure!(eventually(10, || testdisplay::hdr(name).is_some() == on), "HDR lässt sich nicht {}schalten", if on { "ein" } else { "aus" });
    Ok(())
}

/// Mit HDR zeigt Windows gewöhnliche Inhalte heller an, als 8 Bit fassen: Ohne Umrechnung wären Bilder und Videos
/// ausgeblichen.
fn hdr(app: &AppHandle, check: &mut Checks, name: &str, place: IRect, out: &Path) -> Result<()> {
    println!("HDR:");
    let k = knips();
    arrange(name, place, 150)?;
    if let Err(err) = switch_hdr(name, true) {
        println!("   übersprungen: {err:#}");
        return Ok(());
    }
    if let Err(err) = testdisplay::set_white(name, 240.0) {
        println!("   Helligkeit bleibt: {err:#}");
    }
    pause(1500);
    let m = find(name).context("Bildschirm verschwunden")?;
    let _pattern = testinput::show_pattern(BARS.offset(m.rect.x, m.rect.y))?;
    pause(500);
    let plain = testdisplay::still_in_8_bit(&m)?;
    println!("   gewöhnliche Inhalte mit {:.0} cd/m², ohne Umrechnung wäre die Abweichung {}", testdisplay::hdr(name).unwrap_or(0.0) * 80.0, deviation(&plain, BARS));
    std::fs::write(out.join("hdr-ohne-umrechnung.jpg"), imageops::encode(&plain, ImageFormat::Jpeg)?)?;
    whole_screen(check, &m, true)?;
    window_mode(check, &m)?;
    scrolling(app, check, &m)?;

    // Aufnahme, in der HDR aus- und wieder eingeschaltet wird, wie bei Spielen.
    k.settings.update(|s| s.show_quick_access = false);
    let before = known();
    let rect = around(&m);
    recording_on(&m, rect)?;
    let start = Instant::now();
    let mut times = vec![0.5];
    for on in [false, true] {
        switch_hdr(name, on)?;
        wiggle(&m, 2.5);
        // `recording_on` nimmt vorher schon 1,5 s auf.
        times.push(1.5 + start.elapsed().as_secs_f64() - 0.4);
    }
    let (item, info) = video(&before)?;
    let mut frames = media::FrameReader::open(&file(&item), None)?;
    let bars = bars_in(rect, &m);
    let mut off = vec![];
    for t in &times {
        off.push(frames.frame_at(t.min(info.duration - 0.05))?.map(|f| deviation(&f, bars)).unwrap_or(255));
    }
    check.ok("Video: Farben stimmen, auch wenn HDR unterwegs aus- und angeht", off.iter().all(|v| *v <= 10) && alerts().is_empty(), format!("Abweichung {off:?} bei {times:.1?} s von {:.1} s", info.duration));
    switch_hdr(name, false)?;
    k.settings.update(|s| s.show_quick_access = true);
    Ok(())
}

// ------------------------------------------------------------------ Abstecken

fn unplugged(app: &AppHandle, check: &mut Checks, name: &str, place: IRect, out: &Path) -> Result<()> {
    println!("Abgesteckt:");
    let k = knips();
    let m = arrange(name, place, 150)?;
    testinput::move_to(m.rect.x + 700, m.rect.y + 400);
    pause(100);
    let items = [shot(1, m.scale)?, shot(2, m.scale)?];
    let cards = show_cards(app, &items, &m)?;
    k.pins.pin(Arc::new(sample::sample_image(400, 260, 1.0)), 1.0)?;
    let pin = opened(app, "pin-").context("kein Pin")?;
    crate::commands::show_settings(app, Some("start".into()));
    let settings = opened(app, "settings").context("keine Einstellungen")?;
    pause(600);
    let there = [&cards, &pin, &settings].iter().all(|w| inside(w, m.work));
    alerts();
    let before = known();
    recording_on(&m, IRect::new(100, 100, 400, 300))?;
    testdisplay::unplug(name)?;
    let ended = eventually(15, || !k.recording.is_busy() && new_video(&before).is_some());
    let said = alerted();
    let duration = new_video(&before).map(|(_, d)| d);
    check.ok("laufende Aufnahme endet, ist gespeichert, mit Grund", there && ended && duration.is_some_and(|d| d > 0.8) && !said.is_empty(), format!("{duration:?} s, {said:?}"));
    ensure!(eventually(8, || monitors::list().len() == 1), "Der Bildschirm ist noch da");
    pause(1500);
    let home = monitors::primary();
    let state = k.cards.state();
    check.ok("Karten kommen auf den anderen, auch die der Aufnahme", eventually(5, || inside(&cards, home.work)) && state.cards.len() == 3, format!("{} Karten, {:?} in {:?}", state.cards.len(), area(&cards)?, home.work));
    shoot(app, cards.label(), out, "karten-abgesteckt.png")?;
    let visible = |w: &WebviewWindow| area(w).is_ok_and(|r| r.intersection(&home.work).is_some_and(|i| i.width * i.height * 2 > r.width * r.height));
    check.ok("angepinntes Bild auch", inside(&pin, home.work), format!("{:?}", area(&pin)?));
    // Gewöhnliche Fenster legt Windows 11 beim Abstecken selbst in die Taskleiste („Fenster minimieren, wenn ein Monitor getrennt wird“).
    let minimized = settings.is_minimized().unwrap_or(false);
    crate::commands::show_settings(app, None);
    check.ok("Einstellungen öffnen dort wieder", eventually(5, || visible(&settings)), format!("vorher minimiert: {minimized}, {:?} in {:?}", area(&settings)?, home.work));
    close(app, &pin);
    close(app, &settings);
    k.cards.dismiss_all();
    shown();
    k.coordinator.perform(HotkeyAction::CaptureLastArea);
    let asks = eventually(8, overlay::is_active);
    let said = shown();
    check.ok("„Letzter Bereich“ dort: sagt es und fragt nach einem neuen", asks && said.iter().any(|t| t.starts_with("Den letzten Bereich gibt es")), format!("{said:?}"));

    // Während der Auswahl kommt er wieder dazu.
    let m = arrange(name, place, 150)?;
    check.ok("wieder angesteckt: Die offene Auswahl bricht ab", eventually(5, || !overlay::is_active()), "");
    let before = known();
    k.coordinator.perform(HotkeyAction::CaptureArea);
    ensure!(eventually(8, overlay::is_active), "Auswahl erscheint nicht");
    pause(700);
    testinput::drag((m.rect.x + 300, m.rect.y + 200), (m.rect.x + 900, m.rect.y + 500), false);
    let (item, image) = taken(&before)?;
    check.ok("und dort geht wieder alles", (image.width() as i32 - 600).abs() <= 2 && (image.height() as i32 - 300).abs() <= 2 && item.scale == m.scale, format!("{:?}, Faktor {}", image.dimensions(), item.scale));
    k.cards.dismiss_all();
    Ok(())
}
