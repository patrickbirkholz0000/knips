//! Selbsttest `access` (Feature `dev`, nur auf Rechnern ohne Nutzer: stellt Textgröße, Kontrastdesign, Animationseffekte und
//! Auflösung um): Knips mit dem, was man in Windows unter „Barrierefreiheit“ einstellt.
//!
//! - Größerer Text: Alle Fenster wachsen mit, aber nur so weit, wie der Bildschirm reicht. Nichts ist abgeschnitten, Klicks treffen,
//!   angepinnte Bilder bleiben so groß wie auf dem Bildschirm. Das gilt auch, wenn sich die Textgröße ändert, während Knips läuft.
//! - Kontrastdesign: Es kommt in den Fenstern an, und die durchsichtigen bleiben durchsichtig.
//! - Animationseffekte aus: Karten springen, statt zu gleiten.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use knips_core::geometry::IRect;
use knips_core::links::CaptureSource;
use knips_core::model::Id;
use knips_core::{cards as grid, textsize, RgbaImage};
use knips_platform::overlay::Purpose;
use knips_platform::{capture, media, monitors, overlay, sample, testdisplay, testinput, Monitor};
use tauri::{AppHandle, WebviewWindow};

use crate::app::{knips, TEST_ALERTS};
use crate::selftest::{eventually, probe, shoot, write};
use crate::selftest_monitors::ratio;
use crate::selftest_safety::{wait_js, Checks};
use crate::selftest_screens::{area, card, click_on, close, inside, opened, pause, shot, show_cards, switch};
use crate::{paths, wm};

/// Größer als „Groß“ in den Einstellungen von Windows 10, kleiner als das Höchste (225 %).
const TEXT: u32 = 150;

/// Vor dem Start der App: WebView2 liest die Textgröße zu Beginn.
pub fn prepare() -> Result<()> {
    testdisplay::set_text_scale(TEXT)
}

/// Stellt am Ende wieder her, was vorher eingestellt war — auch nach einem Fehler.
struct Restore {
    animations: bool,
}

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = testdisplay::set_animations(self.animations);
        let _ = testdisplay::set_contrast_theme(false);
        let _ = testdisplay::set_text_scale(100);
        testdisplay::restore();
    }
}

pub fn access(app: &AppHandle, out: &Path) -> Result<()> {
    let k = knips();
    *TEST_ALERTS.lock() = Some(vec![]);
    let _restore = Restore { animations: testdisplay::animations() };
    k.settings.update(|s| {
        s.show_quick_access = true;
        s.quick_access_auto_hide = false;
    });
    let video = test_video()?;
    let mut check = Checks::default();
    // Auf den ersten beiden ist nicht genug Platz für 150 %.
    for size in [(1024, 768), (1280, 720), (1920, 1080)] {
        switch(size)?;
        let m = monitors::primary();
        println!("Text {TEXT} %, Bildschirm {}×{}, Knips {:.0} %:", size.0, size.1, wm::scale(&m) * 100.0);
        check.ok("wächst so weit, wie Platz ist", wm::scale(&m) == m.scale * textsize::factor(TEXT as f64 / 100.0, m.work_points()), format!("{:.3}", wm::scale(&m)));
        windows(app, &mut check, out, &m, video, size.0)?;
    }
    pinned_and_selected(app, &mut check, out)?;
    recording(app, &mut check, out)?;
    while_running(app, &mut check)?;
    motion(app, &mut check)?;
    contrast(app, &mut check, out)?;
    check.done()
}

fn test_video() -> Result<Id> {
    let path = paths::temp_dir().join("access.mp4");
    let still = sample::sample_image(1280, 720, 1.0);
    media::write_test_video(&path, 1280, 720, 30, 45, false, &mut |_| still.clone())?;
    Ok(knips().store.add_video(&path, 1.0)?.id)
}

// ------------------------------------------------------------------ Größerer Text

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

/// Was von diesen Teilen der Seite nicht ganz zu sehen ist; leer = alles gut.
fn cut_off(window: &WebviewWindow, parts: &str) -> Result<String> {
    let js = format!(
        "(() => {{
            const all = [...document.querySelectorAll('{parts}')].map((e) => [e, e.getBoundingClientRect()]).filter(([, r]) => r.width > 0 && r.height > 0);
            const out = all.filter(([, r]) => r.left < -1 || r.top < -1 || r.right > innerWidth + 1 || r.bottom > innerHeight + 1);
            const wide = document.documentElement.scrollWidth > innerWidth + 1;
            return (all.length ? '' : 'nichts gefunden ') + (wide ? 'Seite zu breit ' : '')
                + out.map(([e, r]) => (e.className || e.tagName) + ' ' + [r.left, r.top, r.right, r.bottom].map(Math.round)).join(' ');
        }})()"
    );
    probe(window, &js, Duration::from_secs(3))
}

/// Ein Fenster steht: auf dem Bildschirm, im richtigen Maßstab, nichts abgeschnitten.
fn look(check: &mut Checks, title: &str, window: &WebviewWindow, m: &Monitor, parts: &str) -> Result<()> {
    let fits = eventually(5, || window.is_visible().unwrap_or(false) && inside(window, m.work));
    pause(600);
    let (r, factor, hidden) = (area(window)?, ratio(window)?, cut_off(window, parts)?);
    check.ok(&format!("{title}: ganz zu sehen"), fits && near(factor, wm::scale(m)) && hidden.is_empty(), format!("{}×{} bei {},{}, Faktor {factor:.2} {hidden}", r.width, r.height, r.x, r.y));
    Ok(())
}

fn windows(app: &AppHandle, check: &mut Checks, out: &Path, m: &Monitor, video: Id, name: i32) -> Result<()> {
    let k = knips();
    testinput::move_to(m.rect.x + 500, m.rect.y + 300);
    let items = [shot(1, 1.0)?, shot(2, 1.0)?];
    let image = items[0].id;
    let open: [(&str, &str, &str, Box<dyn Fn()>); 6] = [
        ("Einstellungen", "settings", ".st-side, .st-item, .st-status, .st-page", Box::new(|| crate::commands::show_settings(app, Some("start".into())))),
        ("Verlauf", "history", ".history-head > *", Box::new(|| crate::commands::show_history(app))),
        ("Bild-Editor", "editor-", ".ed-toolbar button, .ed-actions button, .ed-stage canvas, .ed-footer", Box::new(|| crate::commands::open_item(app, image, None))),
        ("Video-Editor", "video-", ".vid-toolbar button, .vid-actions button, .vid-play, .vid-time, .vid-timeline, .vid-selbar", Box::new(|| crate::commands::open_item(app, video, None))),
        ("Einwilligung", crate::telemetry::CONSENT_LABEL, ".k-dialog, .k-dialog button", Box::new(|| crate::telemetry::show_consent(app))),
        ("Menü", crate::menu::LABEL, ".mp, .mp button", Box::new(|| crate::menu::show(app, Some((m.rect.x + 700, m.rect.bottom() - 10))))),
    ];
    for (title, label, parts, show) in open {
        show();
        let window = opened(app, label).with_context(|| format!("{title} erscheint nicht"))?;
        let first = parts.split(',').next().unwrap_or(parts);
        wait_js(&window, &format!("document.querySelector('{first}') ? 'da' : ''"), "da", 15);
        look(check, title, &window, m, parts)?;
        shoot(app, window.label(), out, &format!("{label}-{name}.png").replace("--", "-"))?;
        if label == crate::menu::LABEL {
            crate::menu::close(app);
        } else {
            close(app, &window);
        }
    }

    let cards = show_cards(app, &items, m)?;
    look(check, "Karten", &cards, m, "[data-card], .cards-header")?;
    let (r, want) = (area(&cards)?, grid::panel_size(2, k.cards.state().rows));
    let points = (r.width as f64 / wm::scale(m), r.height as f64 / wm::scale(m));
    check.ok("… so groß wie sonst, in Punkten", (points.0 - want.0).abs() < 2.0 && (points.1 - want.1).abs() < 2.0, format!("{points:.0?}, erwartet {want:?}"));
    shoot(app, cards.label(), out, &format!("karten-{name}.png"))?;
    click_on(&cards, &card(&items[1], ""), (0.5, 0.07))?;
    let editor = opened(app, "editor-");
    check.ok("… und ein Klick trifft die richtige", editor.as_ref().is_some_and(|w| w.label() == format!("editor-{}", items[1].id)), "");
    editor.iter().for_each(|w| close(app, w));
    k.cards.dismiss_all();

    testinput::move_to(m.rect.x + 500, m.rect.y + 300);
    k.hud.show("Den letzten Bereich gibt es auf diesem Bildschirm nicht mehr", "check");
    let hud = opened(app, crate::hud::LABEL).context("keine Einblendung")?;
    look(check, "Einblendung", &hud, m, ".hud")?;
    shoot(app, hud.label(), out, &format!("einblendung-{name}.png"))
}

/// Angepinnt: jedes Pixel ein Pixel, wie auf dem Bildschirm. Die Auswahl nimmt Pixel auf und nicht Punkte, nur ihre Schrift ist größer.
fn pinned_and_selected(app: &AppHandle, check: &mut Checks, out: &Path) -> Result<()> {
    let k = knips();
    let m = monitors::primary();
    k.pins.pin(Arc::new(sample::sample_image(400, 260, 1.0)), 1.0)?;
    let pin = opened(app, "pin-").context("kein Pin")?;
    pause(500);
    let r = area(&pin)?;
    check.ok("angepinntes Bild so groß wie auf dem Bildschirm", (r.width, r.height) == (400, 260) && near(ratio(&pin)?, m.scale), format!("{r:?}, Faktor {}", ratio(&pin)?));
    shoot(app, pin.label(), out, "angepinnt.png")?;
    close(app, &pin);
    let frozen = capture::freeze(&[m])?.remove(0);
    let area = IRect::new(500, 300, 640, 360);
    write(&overlay::render_offscreen(&frozen, &[], Purpose::Screenshot, false, (area.right(), area.bottom()), Some(area))?, &out.join("auswahl.png"))?;
    write(&overlay::render_offscreen(&frozen, &[], Purpose::Recording, false, (300, 300), None)?, &out.join("auswahl-hinweis.png"))
}

/// Countdown und Leiste einer Bildschirmaufnahme, Leiste des Scroll-Screenshots.
fn recording(app: &AppHandle, check: &mut Checks, out: &Path) -> Result<()> {
    let k = knips();
    let m = monitors::primary();
    let rect = IRect::new(400, 200, 900, 500);
    k.settings.update(|s| {
        s.recording_countdown = true;
        s.show_quick_access = false;
    });
    k.recording.begin(m.clone(), rect, CaptureSource::Link);
    let countdown = opened(app, crate::recording::COUNTDOWN).context("kein Countdown")?;
    look(check, "Countdown", &countdown, &m, ".countdown .disc, .countdown .cancel")?;
    shoot(app, countdown.label(), out, "countdown.png")?;
    let runs = eventually(15, || k.recording.is_recording());
    let bar = opened(app, crate::recording::CONTROLS).context("keine Leiste")?;
    look(check, "Leiste der Aufnahme", &bar, &m, ".rec-bar, .rec-bar button, .rec-bar .rec-source, .rec-time")?;
    shoot(app, bar.label(), out, "leiste.png")?;
    k.recording.stop(true);
    check.ok("… und die Aufnahme läuft und endet", runs && eventually(20, || !k.recording.is_busy()), "");
    k.scroll.begin(m.clone(), rect, CaptureSource::Link);
    eventually(10, || k.scroll.state().sections > 0);
    let bar = opened(app, crate::scroll::PANEL).context("keine Scroll-Leiste")?;
    look(check, "Leiste des Scroll-Screenshots", &bar, &m, ".scroll-bar, .scroll-bar button, .scroll-text")?;
    shoot(app, bar.label(), out, "scroll-leiste.png")?;
    k.scroll.finish(true);
    eventually(10, || !k.scroll.is_busy());
    k.settings.update(|s| s.show_quick_access = true);
    k.cards.dismiss_all();
    Ok(())
}

/// Jemand schiebt den Regler in den Einstellungen von Windows, während Fenster und Karten offen sind.
fn while_running(app: &AppHandle, check: &mut Checks) -> Result<()> {
    println!("Textgröße ändert sich:");
    let k = knips();
    let m = monitors::primary();
    let cards = show_cards(app, &[shot(1, 1.0)?, shot(2, 1.0)?], &m)?;
    let settings = settings(app)?;
    for percent in [125, 100, 225, TEXT] {
        testdisplay::set_text_scale(percent)?;
        let want = textsize::factor(percent as f64 / 100.0, m.work_points());
        let follows = |window: &WebviewWindow| eventually(6, || ratio(window).is_ok_and(|r| near(r, m.scale * want)));
        let both = follows(&settings) && follows(&cards);
        pause(500);
        let (r, inner, hidden) = (area(&settings)?, settings.inner_size()?, cut_off(&settings, ".st-side, .st-item, .st-status, .st-page")? + &cut_off(&cards, "[data-card], .cards-header")?);
        check.ok(
            &format!("{percent} %: offene Fenster und Karten folgen"),
            both && (inner.width as f64 - 900.0 * want).abs() < 3.0 && inside(&settings, m.work) && inside(&cards, m.work) && hidden.is_empty(),
            format!("Einstellungen {}×{} bei {},{}, Karten {:?}, Faktor {:.2}/{:.2} {hidden}", r.width, r.height, r.x, r.y, area(&cards)?, ratio(&settings)?, ratio(&cards)?),
        );
    }
    close(app, &settings);
    k.cards.dismiss_all();
    Ok(())
}

fn settings(app: &AppHandle) -> Result<WebviewWindow> {
    crate::commands::show_settings(app, Some("start".into()));
    let settings = opened(app, "settings").context("keine Einstellungen")?;
    wait_js(&settings, "document.querySelectorAll('.st-check').length > 0 ? 'da' : ''", "da", 10);
    pause(500);
    Ok(settings)
}

// ------------------------------------------------------------------ Animationseffekte

/// Die letzte Karte gleitet hinaus, dann verschwindet das Fenster. Sind die Effekte in Windows aus, ist sie gleich weg.
fn motion(app: &AppHandle, check: &mut Checks) -> Result<()> {
    println!("Animationseffekte:");
    let k = knips();
    let m = monitors::primary();
    for on in [true, false] {
        testdisplay::set_animations(on)?;
        let item = shot(1, 1.0)?;
        let cards = show_cards(app, std::slice::from_ref(&item), &m)?;
        let known = wait_js(&cards, "matchMedia('(prefers-reduced-motion: reduce)').matches", if on { "false" } else { "true" }, 12);
        // Merkt sich auf jedem Bild, wo die gehende Karte gerade ist.
        let watch = "(() => {
            window.gone = [];
            const look = () => {
                const card = document.querySelector('.card-anim.leaving');
                if (card) window.gone.push(Math.round(new DOMMatrix(getComputedStyle(card).transform).m41));
                if (window.gone.length < 200) requestAnimationFrame(look);
            };
            look();
        })()";
        probe(&cards, watch, Duration::from_secs(3))?;
        k.cards.dismiss(item.id);
        let hidden = eventually(3, || !cards.is_visible().unwrap_or(true));
        let gone = probe(&cards, "window.gone.join(' ')", Duration::from_secs(5))?;
        let between = gone.split(' ').filter_map(|x| x.parse::<i32>().ok()).filter(|x| (-250..-5).contains(x)).count();
        let name = if on { "an: Die Karte gleitet hinaus, dann ist ihr Fenster weg" } else { "aus: Die Karte ist gleich weg" };
        check.ok(name, known && hidden && if on { between > 1 } else { between == 0 }, format!("Lage je Bild: {gone}"));
    }
    Ok(())
}

// ------------------------------------------------------------------ Kontrastdesign

/// Scheint an den Ecken des Fensters durch, was dahinter liegt, und ist dazwischen etwas von Knips zu sehen?
fn see_through(window: &WebviewWindow, behind: &RgbaImage) -> Result<bool> {
    let now = capture::freeze(&[monitors::primary()])?.remove(0).image;
    let r = area(window)?;
    let same = |x: i32, y: i32| now.get_pixel_checked(x as u32, y as u32) == behind.get_pixel_checked(x as u32, y as u32);
    let corners = [(r.x, r.y), (r.right() - 1, r.y), (r.x, r.bottom() - 1), (r.right() - 1, r.bottom() - 1)].into_iter().all(|(x, y)| same(x, y));
    let painted = (r.y..r.bottom()).step_by(5).flat_map(|y| (r.x..r.right()).step_by(5).map(move |x| (x, y))).filter(|(x, y)| !same(*x, *y)).count();
    Ok(corners && painted > 200)
}

fn contrast(app: &AppHandle, check: &mut Checks, out: &Path) -> Result<()> {
    println!("Kontrastdesign:");
    let k = knips();
    let m = monitors::primary();
    let open = settings(app)?;
    let forced = |window: &WebviewWindow, on: &str| wait_js(window, "matchMedia('(forced-colors: active)').matches", on, 12);
    testdisplay::set_contrast_theme(true)?;
    check.ok("kommt in einem offenen Fenster an", forced(&open, "true"), "");
    pause(1500);
    shoot(app, open.label(), out, "kontrast-einstellungen.png")?;
    close(app, &open);

    // Bunte Balken statt des Schreibtischs: Der ist in diesem Design schwarz wie der Grund der Fenster.
    let _pattern = testinput::show_pattern(IRect::new(0, 100, m.rect.width, m.work.height - 100))?;
    pause(500);
    let behind = capture::freeze(&[m.clone()])?.remove(0).image;
    let items = [shot(1, 1.0)?, shot(2, 1.0)?];
    let cards = show_cards(app, &items, &m)?;
    check.ok("Karten: dazwischen scheint durch, was dahinter liegt", forced(&cards, "true") && see_through(&cards, &behind)?, format!("{:?}", area(&cards)?));
    shoot(app, cards.label(), out, "kontrast-karten.png")?;
    k.cards.dismiss_all();
    pause(400);
    testinput::move_to(m.rect.x + 900, m.rect.y + 40);
    k.hud.show("Kopiert", "check");
    pause(500);
    let hud = opened(app, crate::hud::LABEL).context("keine Einblendung")?;
    check.ok("Einblendung ebenso", see_through(&hud, &behind)?, "");
    shoot(app, hud.label(), out, "kontrast-einblendung.png")?;
    eventually(4, || !hud.is_visible().unwrap_or(false));
    crate::menu::show(app, Some((m.rect.x + 1200, m.rect.bottom() - 10)));
    pause(900);
    let menu = opened(app, crate::menu::LABEL).context("kein Menü")?;
    check.ok("Menü ebenso", see_through(&menu, &behind)?, format!("{:?}", area(&menu)?));
    shoot(app, menu.label(), out, "kontrast-menu.png")?;
    crate::menu::close(app);
    crate::commands::open_item(app, items[0].id, None);
    let editor = opened(app, "editor-").context("kein Editor")?;
    wait_js(&editor, "document.querySelector('.ed-stage canvas') ? 'da' : ''", "da", 15);
    pause(900);
    shoot(app, editor.label(), out, "kontrast-editor.png")?;
    testdisplay::set_contrast_theme(false)?;
    check.ok("wieder aus: Fenster sehen aus wie sonst", forced(&editor, "false"), "");
    close(app, &editor);
    Ok(())
}
