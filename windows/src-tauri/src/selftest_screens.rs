//! Selbsttests mit echter Maus und umgestelltem Bildschirm (Feature `dev`, nur auf Rechnern ohne Nutzer):
//!
//! - `cards`: Klicks auf die Karten nach einer Aufnahme. Fläche und Knöpfe tun genau das Ihre, auch in der zweiten
//!   Spalte; in den Explorer gezogen liegt dort eine Kopie; fehlt die Datei, sagt Knips das. Beim Erscheinen von Karten,
//!   Menü und Einblendung blitzt nichts Altes auf.
//! - `screens`: Auflösung und Skalierung ändern sich, während Knips läuft. Karten, angepinnte Bilder, Auswahl, Scroll- und
//!   Videoaufnahme und „Letzter Bereich“ kommen damit zurecht. Ein verlorenes Symbol in der Taskleiste kommt wieder.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use knips_core::geometry::IRect;
use knips_core::links::CaptureSource;
use knips_core::model::CaptureItem;
use knips_core::settings::HotkeyAction;
use knips_core::{cards as grid, dpi, imageops, RgbaImage};
use knips_platform::{capture, clipboard, media, monitors, overlay, sample, shell, testdisplay, testinput, Monitor};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::app::{knips, TEST_ALERTS};
use crate::hud::TEST_SHOWN;
use crate::recording::SAVING;
use crate::selftest::{eventually, probe, shoot};
use crate::selftest_capture::Sampler;
use crate::selftest_safety::{alerted, alerts, file, is_open, known, new_video, recording_of, wait_js, Checks};
use crate::{tray, wm};

pub(crate) fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Texte der Einblendung seit dem letzten Aufruf.
pub(crate) fn shown() -> Vec<String> {
    std::mem::take(&mut *TEST_SHOWN.lock())
}

/// Aufnahme in der Ablage, `n` macht sie unterscheidbar (Breite).
pub(crate) fn shot(n: usize, scale: f64) -> Result<CaptureItem> {
    let k = knips();
    let item = k.store.add_image(sample::sample_image(((640 + 2 * n) as f64 * scale) as u32, (400.0 * scale) as u32, 1.4 * scale), scale, None, None)?;
    k.store.settled(item.id).context("Aufnahme")
}

/// Fläche des Fensters auf dem Bildschirm.
pub(crate) fn area(window: &WebviewWindow) -> Result<IRect> {
    let (pos, size) = (window.outer_position()?, window.outer_size()?);
    Ok(IRect::new(pos.x, pos.y, size.width as i32, size.height as i32))
}

pub(crate) fn inside(window: &WebviewWindow, work: IRect) -> bool {
    area(window).is_ok_and(|r| r.intersection(&work) == Some(r))
}

/// Stelle `at` (Anteile, 0…1) des Elements `selector` auf dem Bildschirm, sobald es ruhig steht (Karten rutschen nach). Die
/// Maus steht danach dort und war kurz daneben: Die durchsichtigen Teile des Kartenfensters lassen Klicks durch, bis die
/// Maus auf einer Karte steht.
fn hover_on(window: &WebviewWindow, selector: &str, at: (f64, f64)) -> Result<(i32, i32)> {
    let js = format!("(() => {{ const r = document.querySelector('{selector}').getBoundingClientRect(); return [r.x, r.y, r.width, r.height, devicePixelRatio].join(' ') }})()");
    let place = || Ok::<_, anyhow::Error>((probe(window, &js, Duration::from_secs(3))?, window.inner_position()?));
    let (mut text, mut origin) = place()?;
    for _ in 0..40 {
        pause(60);
        let now = place()?;
        let still = now == (text, origin);
        (text, origin) = now;
        if still {
            break;
        }
    }
    let v: Vec<f64> = text.split(' ').filter_map(|s| s.parse().ok()).collect();
    let [x, y, w, h, ratio] = v[..] else { bail!("Element {selector}: {text}") };
    let (px, py) = (origin.x + ((x + w * at.0) * ratio) as i32, origin.y + ((y + h * at.1) * ratio) as i32);
    testinput::move_to(px - 2, py);
    pause(150);
    testinput::move_to(px, py);
    pause(80);
    Ok((px, py))
}

/// Klick mit der echten Maus auf eine Stelle eines Elements (`hover_on`).
pub(crate) fn click_on(window: &WebviewWindow, selector: &str, at: (f64, f64)) -> Result<()> {
    let (x, y) = hover_on(window, selector, at)?;
    testinput::click(x, y);
    pause(120);
    Ok(())
}

/// Karte einer Aufnahme bzw. ein Knopf darauf.
pub(crate) fn card(item: &CaptureItem, part: &str) -> String {
    format!("[data-card=\"{}\"] {part}", item.id).trim().to_string()
}

/// Karten auf einem Bildschirm zeigen und warten, bis alle eingeflogen sind.
pub(crate) fn show_cards(app: &AppHandle, items: &[CaptureItem], on: &Monitor) -> Result<WebviewWindow> {
    let k = knips();
    for item in items {
        k.cards.show(item.clone(), on.clone());
    }
    let window = app.get_webview_window(crate::cards::LABEL).context("kein Kartenfenster")?;
    let n = items.len().to_string();
    if !wait_js(&window, "document.querySelectorAll('[data-card]').length", &n, 10) {
        bail!("Karten erscheinen nicht");
    }
    pause(700);
    Ok(window)
}

/// Fenster, dessen Name so beginnt, sobald es da ist.
pub(crate) fn opened(app: &AppHandle, prefix: &str) -> Option<WebviewWindow> {
    let find = || app.webview_windows().into_iter().find(|(label, _)| label.starts_with(prefix)).map(|(_, w)| w);
    eventually(8, || find().is_some());
    find()
}

pub(crate) fn close(app: &AppHandle, window: &WebviewWindow) {
    let _ = window.destroy();
    eventually(5, || !is_open(app, window));
}

// ------------------------------------------------------------------ cards

pub fn cards(app: &AppHandle, out: &Path) -> Result<()> {
    let k = knips();
    k.settings.update(|s| {
        s.show_quick_access = true;
        s.quick_access_auto_hide = false;
    });
    *TEST_ALERTS.lock() = Some(vec![]);
    clipboard::set_disabled(false);
    let mut check = Checks::default();
    let m = monitors::primary();
    let (rows, columns) = grid::grid(m.work_points().0, m.work_points().1);
    let items = (0..rows + 2).map(|n| shot(n, m.scale)).collect::<Result<Vec<_>>>()?;
    let window = show_cards(app, &items, &m)?;
    println!("{} Karten, {rows} je Spalte, bis zu {columns} Spalten:", items.len());
    check.ok("liegen ganz im Arbeitsbereich", inside(&window, m.work), format!("{:?} in {:?}", area(&window)?, m.work));

    // Klick auf die Fläche (oben in der Mitte ist kein Knopf): die richtige Aufnahme, in beiden Spalten.
    for (name, item) in [("erste Spalte", &items[0]), ("unterste der ersten Spalte", &items[rows - 1]), ("zweite Spalte", &items[rows + 1])] {
        click_on(&window, &card(item, ""), (0.5, 0.07))?;
        let editor = opened(app, "editor-");
        let right = editor.as_ref().is_some_and(|w| w.label() == format!("editor-{}", item.id));
        check.ok(&format!("Klick auf die Fläche, {name}: öffnet diese Aufnahme"), right, editor.as_ref().map(|w| w.label().to_string()).unwrap_or_default());
        editor.iter().for_each(|w| close(app, w));
    }
    let editors = || app.webview_windows().keys().filter(|l| l.starts_with("editor-")).count();

    // Knöpfe: jeder tut nur das Seine.
    let item = &items[1];
    shown();
    click_on(&window, &card(item, ".card-pill.primary"), (0.5, 0.5))?;
    let flashed = wait_js(&window, &format!("document.querySelector('{}') ? 'ja' : ''", card(item, ".card-flash")), "ja", 3);
    shoot(app, window.label(), out, "karten-kopiert.png")?;
    let copied = clipboard::get_image();
    let size = copied.as_ref().map(|(i, scale)| (i.width(), i.height(), scale.unwrap_or(1.0)));
    let want = (item.pixel_width, item.pixel_height, item.display_scale());
    check.ok("„Kopieren“: Bild in der Zwischenablage, Karte sagt es", flashed && size == Some(want) && shown().is_empty() && editors() == 0, format!("{size:?}, erwartet {want:?}"));
    // Gleich danach, solange noch „Kopiert“ auf der Karte steht.
    click_on(&window, &card(item, ".card-corner.tr"), (0.5, 0.5))?;
    let pin = opened(app, "pin-");
    check.ok("„Anpinnen“: Bild schwebt, kein Editor", pin.is_some() && editors() == 0, format!("{} Editoren offen", editors()));
    pause(600);
    if let Some(pin) = pin {
        shoot(app, pin.label(), out, "karten-angepinnt.png")?;
        close(app, &pin);
    }
    shown();
    click_on(&window, &card(item, ".card-corner.bl2"), (0.5, 0.5))?;
    let said = eventually(20, || TEST_SHOWN.lock().iter().any(|t| t.starts_with("Text kopiert")));
    check.ok("„Text kopieren“", said && editors() == 0, format!("{:?}", shown()));
    click_on(&window, &card(item, ".card-corner.tl"), (0.5, 0.5))?;
    let gone = wait_js(&window, &format!("document.querySelector('{}') ? '' : 'weg'", card(item, "")), "weg", 3);
    check.ok("„Schließen“: Karte weg, Aufnahme und Datei bleiben", gone && k.store.item(item.id).is_some() && file(item).is_file(), "");
    let item = &items[2];
    click_on(&window, &card(item, ".card-corner.br"), (0.5, 0.5))?;
    check.ok("„Löschen“: Karte, Aufnahme und Datei weg", eventually(8, || k.store.item(item.id).is_none() && !file(item).exists()), format!("{:?}", alerts()));

    // In ein anderes Programm ziehen, hier einen Ordner im Explorer.
    println!("Ziehen:");
    let item = items.get(4).context("zu wenige Karten")?;
    let target = std::path::absolute(out.join("gezogen"))?;
    std::fs::create_dir_all(&target)?;
    let copy = target.join(file(item).file_name().context("Datei ohne Namen")?);
    let _ = std::fs::remove_file(&copy);
    shell::open_folder(&target)?;
    let folder = || capture::windows().into_iter().find(|w| w.owner.eq_ignore_ascii_case("explorer.exe") && w.title.contains("gezogen"));
    eventually(20, || folder().is_some());
    pause(1500);
    let explorer = folder().context("kein Explorer-Fenster")?;
    let from = hover_on(&window, &card(item, ""), (0.5, 0.07))?;
    testinput::drag_across(from, (explorer.rect.x + explorer.rect.width * 3 / 4, explorer.rect.y + explorer.rect.height * 3 / 5));
    let landed = eventually(10, || std::fs::read(&copy).is_ok_and(|copy| std::fs::read(file(item)).is_ok_and(|original| copy == original)));
    check.ok("In einen Ordner gezogen: dort liegt eine Kopie, das Original bleibt", landed && editors() == 0, format!("{:?} aus {from:?}, da {}", explorer.rect, copy.exists()));
    // Losgelassen, bevor die Datei fertig war: Sie darf nicht dort landen, wo der Zeiger gerade steht.
    *k.store.slow_folder.lock() = Duration::from_secs(8);
    let fresh = k.store.add_image(sample::sample_image(640, 360, 1.0), 1.0, None, Some("Noch nicht fertig".into()))?;
    k.cards.show(fresh.clone(), m.clone());
    let there = wait_js(&window, &format!("document.querySelector('{}') ? 'ja' : ''", card(&fresh, "")), "ja", 5);
    let from = hover_on(&window, &card(&fresh, ""), (0.5, 0.07))?;
    shown();
    testinput::drag_across(from, (explorer.rect.x + explorer.rect.width * 3 / 4, explorer.rect.y + explorer.rect.height * 3 / 5));
    let early = k.store.writing();
    let told = eventually(12, || TEST_SHOWN.lock().iter().any(|t| t.starts_with("Die Datei war noch nicht fertig")));
    let fresh = k.store.settled(fresh.id).context("Noch nicht fertig")?;
    pause(1000);
    let dropped = target.join("Noch nicht fertig.png").exists();
    check.ok("Losgelassen, bevor die Datei fertig war: fällt nirgends hin, Knips sagt es", there && early && told && !dropped && file(&fresh).is_file(), format!("{:?}, dort {dropped}", shown()));
    *k.store.slow_folder.lock() = Duration::ZERO;
    k.cards.dismiss(fresh.id);
    testinput::close_window(explorer.hwnd);
    eventually(5, || folder().is_none());
    click_on(&window, &card(item, ""), (0.5, 0.07))?;
    let editor = opened(app, "editor-");
    check.ok("Danach reagiert die Karte wieder auf Klicks", editor.is_some(), "");
    editor.iter().for_each(|w| close(app, w));

    // Datei im Explorer gelöscht oder verschoben: sagen, statt so zu tun, als wäre etwas passiert.
    println!("Datei fehlt:");
    let item = &items[3];
    std::fs::remove_file(file(item))?;
    clipboard::set_text("vorher")?;
    for (name, part) in [("Kopieren", ".card-pill.primary"), ("Anpinnen", ".card-corner.tr"), ("Text kopieren", ".card-corner.bl2"), ("Im Explorer zeigen", ".card-corner.bl")] {
        shown();
        click_on(&window, &card(item, part), (0.5, 0.5))?;
        let told = eventually(5, || TEST_SHOWN.lock().iter().any(|t| t.starts_with("Die Datei ist nicht mehr da")));
        let flash = probe(&window, "document.querySelector('.card-flash') ? 'ja' : ''", Duration::from_secs(2))?;
        let pins = app.webview_windows().keys().filter(|l| l.starts_with("pin-")).count();
        check.ok(&format!("„{name}“ sagt es"), told && flash.is_empty() && pins == 0, format!("{:?}", shown()));
        // Die Einblendung liegt unten mittig und verschwindet nach 1,7 s; der nächste Klick soll nicht darauf warten.
    }
    check.ok("Zwischenablage unberührt", clipboard::get_image().is_none(), "");
    let hud = app.get_webview_window(crate::hud::LABEL).context("keine Einblendung")?;
    shoot(app, hud.label(), out, "einblendung-datei-fehlt.png")?;
    click_on(&window, &card(item, ".card-pill.secondary"), (0.5, 0.5))?;
    let editor = opened(app, "editor-");
    check.ok("„Bearbeiten“ geht: Das Original liegt in Knips", editor.is_some(), "");
    editor.iter().for_each(|w| close(app, w));

    // Verlauf: „Kopiert“ als Einblendung, auch dort ehrlich.
    crate::commands::show_history(app);
    let history = opened(app, "history").context("kein Verlauf")?;
    if !wait_js(&history, "document.querySelectorAll('.hcard').length > 2 ? 'da' : ''", "da", 10) {
        bail!("Verlauf lädt nicht");
    }
    for (name, item, want) in [("vorhanden", &items[0], "Kopiert"), ("fehlt", &items[3], "Die Datei ist nicht mehr da")] {
        shown();
        let js = format!("window.__TAURI_INTERNALS__.invoke('item_copy', {{ id: '{}' }}).then(() => 'ok', () => 'fehler')", item.id);
        let answer = probe(&history, &js, Duration::from_secs(5))?;
        check.ok(&format!("Verlauf, Datei {name}"), shown().iter().any(|t| t.starts_with(want)), answer);
    }
    close(app, &history);

    click_on(&window, ".cards-header button", (0.5, 0.5))?;
    check.ok("„Alle schließen“: Karten weg, Aufnahmen bleiben", eventually(3, || !window.is_visible().unwrap_or(true)) && k.store.item(items[0].id).is_some(), "");
    clipboard::set_disabled(true);

    // Dauert das Speichern eines Videos (langsames Laufwerk), steht solange da, worauf man wartet.
    let visible = || hud.is_visible().unwrap_or(false);
    let clear = eventually(3, || !visible());
    shown();
    drop(k.hud.waiting(SAVING));
    pause(1400);
    check.ok("Schnell gespeichert: kein Hinweis", clear && shown().is_empty() && !visible(), "");
    let waiting = k.hud.waiting(SAVING);
    let told = eventually(3, visible);
    // Länger, als ein gewöhnlicher Hinweis steht.
    pause(2200);
    let text = probe(&hud, "document.querySelector('.hud:not(.fading)')?.innerText ?? 'weg'", Duration::from_secs(2))?;
    shoot(app, hud.label(), out, "einblendung-speichern.png")?;
    drop(waiting);
    let gone = eventually(3, || !visible());
    check.ok("Dauert es, steht der Hinweis, bis alles gespeichert ist", told && text == SAVING && gone, format!("erschienen {told}, danach „{text}“, am Ende weg {gone}"));
    goes_by_itself(app, &mut check)?;
    nothing_old(app, &mut check)?;
    check.done()
}

const RED: [u8; 3] = [230, 20, 20];
const GREEN: [u8; 3] = [20, 200, 20];
/// Häkchen der Einblendung (`--k-dark-success`).
const DONE: [u8; 3] = [76, 197, 142];

/// Einfarbige Aufnahme: An ihr ist zu sehen, ob irgendwo noch eine alte steht.
fn plain([r, g, b]: [u8; 3]) -> Result<CaptureItem> {
    let k = knips();
    let item = k.store.add_image(RgbaImage::from_pixel(640, 400, [r, g, b, 255].into()), 1.0, None, None)?;
    k.store.settled(item.id).context("Aufnahme")
}

/// Ausblenden nach ein paar Sekunden: Unter der Maus bleibt eine Karte stehen. Wo die Maus vorhin stand, zählt nicht.
fn goes_by_itself(app: &AppHandle, check: &mut Checks) -> Result<()> {
    println!("Ausblenden von selbst:");
    let k = knips();
    let m = monitors::primary();
    let pair = [plain(RED)?, plain(RED)?];
    let window = show_cards(app, &pair, &m)?;
    click_on(&window, ".cards-header button", (0.5, 0.5))?;
    let gone = |secs: u64| eventually(secs, || !window.is_visible().unwrap_or(true));
    gone(3);
    k.settings.update(|s| {
        s.quick_access_auto_hide = true;
        s.quick_access_seconds = 3;
    });
    show_cards(app, &[plain(GREEN)?], &m)?;
    check.ok("Maus auf dem Platz von „Alle schließen“: Die nächste Karte geht von selbst", gone(5), format!("Maus bei {:?}", monitors::cursor_pos()));
    let item = plain(GREEN)?;
    show_cards(app, std::slice::from_ref(&item), &m)?;
    hover_on(&window, &card(&item, ""), (0.5, 0.07))?;
    pause(5000);
    let stays = window.is_visible().unwrap_or(false);
    testinput::move_to(m.rect.x + 700, m.rect.y + 300);
    check.ok("Unter der Maus bleibt sie, danach geht sie", stays && gone(6), format!("blieb {stays}"));
    k.settings.update(|s| s.quick_access_auto_hide = false);
    Ok(())
}

/// Karten, Menü und Einblendung versteckt Knips nur. Erscheinen sie wieder, darf nichts von vorhin aufblitzen: Filmt den
/// Bildschirm dabei und sucht auf jedem Bild nach der alten Farbe.
fn nothing_old(app: &AppHandle, check: &mut Checks) -> Result<()> {
    println!("Nichts Altes blitzt auf (je Bild: Zeit, alte und neue Bildpunkte):");
    let k = knips();
    let m = monitors::primary();
    let mut film = |name: &str, place: IRect, old: [u8; 3], new: Option<[u8; 3]>, show: &dyn Fn()| -> Result<()> {
        pause(500);
        let start = Instant::now();
        let sampler = Sampler::start(m.clone(), place.offset(-m.rect.x, -m.rect.y), start)?;
        show();
        pause(1200);
        let frames = sampler.finish();
        let count = |image: &RgbaImage, color: [u8; 3]| image.pixels().filter(|p| (0..3).all(|i| p.0[i].abs_diff(color[i]) < 30)).count();
        let clean = frames.iter().all(|(_, image)| count(image, old) == 0);
        let arrived = new.is_none_or(|new| frames.last().is_some_and(|(_, image)| count(image, new) > 200));
        let seen: Vec<String> = frames.iter().map(|(ms, image)| format!("{ms} ms {}/{}", count(image, old), new.map_or(0, |new| count(image, new)))).collect();
        check.ok(name, clean && arrived && frames.len() > 1, seen.join(" · "));
        Ok(())
    };

    // Platz für zwei Karten übereinander.
    let place = IRect::new(m.work.x, m.work.bottom() - 400, 300, 400);
    for (name, count, button) in [("Karte nach „Schließen“", 1, ".card-corner.tl"), ("Karte nach „Alle schließen“", 2, ".cards-header button")] {
        let old = (0..count).map(|_| plain(RED)).collect::<Result<Vec<_>>>()?;
        let window = show_cards(app, &old, &m)?;
        click_on(&window, button, (0.5, 0.5))?;
        eventually(3, || !window.is_visible().unwrap_or(true));
        // Nach „Schließen“ geht die Maus weg. Auf „Alle schließen“ bleibt sie stehen: Dort ist danach keine Karte mehr, trotzdem kam die
        // nächste bis 1.0.2 mit Schleier, als stünde die Maus darauf.
        if count == 1 {
            testinput::move_to(m.rect.x + 700, m.rect.y + 300);
        }
        let new = plain(GREEN)?;
        film(name, place, RED, Some(GREEN), &|| k.cards.show(new.clone(), m.clone()))?;
        k.cards.dismiss_all();
    }

    let at = Some((m.rect.x + 700, m.rect.bottom() - 10));
    for _ in 0..4 {
        plain(RED)?;
    }
    crate::menu::show(app, at);
    let menu = opened(app, crate::menu::LABEL).context("kein Menü")?;
    if !wait_js(&menu, "document.querySelectorAll('.mp-recent img').length", "4", 8) {
        bail!("Menü zeigt die letzten Aufnahmen nicht");
    }
    pause(800);
    let place = area(&menu)?;
    crate::menu::close(app);
    eventually(3, || !menu.is_visible().unwrap_or(true));
    for _ in 0..4 {
        plain(GREEN)?;
    }
    film("Menü mit neuen Aufnahmen", place, RED, Some(GREEN), &|| crate::menu::show(app, at))?;
    crate::menu::close(app);

    k.hud.show("Kopiert", "check");
    let hud = opened(app, crate::hud::LABEL).context("keine Einblendung")?;
    pause(500);
    let place = area(&hud)?;
    eventually(4, || !hud.is_visible().unwrap_or(true));
    film("Einblendung mit anderem Text", place, DONE, None, &|| k.hud.show("Die Datei ist nicht mehr da – verschoben oder gelöscht", "error"))
}

// ------------------------------------------------------------------ screens

/// Stellt am Ende wieder her, was vorher eingestellt war — auch nach einem Fehler.
struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = testdisplay::set_scale(&monitors::primary().name, 100);
        testdisplay::restore();
    }
}

/// Bildschirm umstellen und warten, bis Knips reagiert hat (`session::watch_screens` wartet 0,4 s auf Ruhe).
pub(crate) fn switch(size: (i32, i32)) -> Result<()> {
    testdisplay::set_resolution(size)?;
    if !eventually(5, || (monitors::primary().rect.width, monitors::primary().rect.height) == size) {
        bail!("Auflösung {}×{} kommt nicht an", size.0, size.1);
    }
    pause(1500);
    Ok(())
}

pub fn screens(app: &AppHandle, out: &Path) -> Result<()> {
    let k = knips();
    *TEST_ALERTS.lock() = Some(vec![]);
    k.settings.update(|s| {
        s.show_quick_access = true;
        s.quick_access_auto_hide = false;
    });
    let start = monitors::primary();
    let all = testdisplay::resolutions(&start.name);
    println!("Bildschirm {}×{}, möglich: {all:?}, Skalierung {:?}", start.rect.width, start.rect.height, testdisplay::scales(&start.name));
    let small = *all.iter().find(|(w, h)| *w >= 1024 && *h >= 700).context("keine kleine Auflösung")?;
    let big = *all.iter().rev().find(|(w, h)| *w <= 1920 && *h <= 1200 && *w >= small.0 + 200 && *h >= small.1 + 100).context("keine große Auflösung")?;
    let _restore = Restore;
    let mut check = Checks::default();
    // Das Symbol in der Taskleiste verschwindet, als hätte Windows es beim Anmelden nicht angenommen. Knips merkt das selbst,
    // nachgesehen wird am Ende.
    let had_icon = !tray::lost(app);
    let lost = tray::window(app).is_some_and(testinput::drop_tray_icon) && tray::lost(app);
    println!("Symbol in der Taskleiste: vorher da {had_icon}, fest {:?}, entfernt {lost}", shell::tray_icon_pinned());

    println!("{}×{} → {}×{}:", big.0, big.1, small.0, small.1);
    switch(big)?;
    let work = monitors::primary().work;
    let (rows, columns) = grid::grid(small.0 as f64, (small.1 - (big.1 - work.height)) as f64);
    let items = (0..rows * columns + 2).map(|n| shot(n, 1.0)).collect::<Result<Vec<_>>>()?;
    let window = show_cards(app, &items, &monitors::primary())?;
    check.ok("Karten im großen Bild", inside(&window, work) && k.cards.state().cards.len() == items.len(), format!("{:?} in {work:?}", area(&window)?));
    let pin = {
        k.pins.pin(std::sync::Arc::new(sample::sample_image(400, 260, 1.0)), 1.0)?;
        let pin = opened(app, "pin-").context("kein Pin")?;
        pin.set_position(tauri::PhysicalPosition::new(big.0 - 410, big.1 - 330))?;
        pause(300);
        pin
    };
    let before = known();
    k.scroll.begin(monitors::primary(), IRect::new(100, 100, 500, 400), CaptureSource::Link);
    let scrolling = eventually(10, || k.scroll.state().sections > 0);
    shown();
    switch(small)?;
    let m = monitors::primary();
    let said = shown();
    check.ok("Scroll-Aufnahme endet und ist gespeichert, mit Hinweis", scrolling && !k.scroll.is_busy() && k.store.items().iter().any(|i| !before.contains(&i.id)) && said.iter().any(|t| t.starts_with("Bildschirme geändert")), format!("{said:?}"));
    let state = k.cards.state();
    let newest = k.store.items().into_iter().next().map(|i| i.id);
    check.ok(
        "Karten verankern sich neu, die ältesten fallen weg",
        inside(&window, m.work) && state.cards.len() == rows * columns && state.rows == rows && state.cards.last().map(|c| c.id) == newest,
        format!("{} von {}, {} je Spalte, {:?} in {:?}", state.cards.len(), items.len() + 1, state.rows, area(&window)?, m.work),
    );
    check.ok("angepinntes Bild kommt zurück", inside(&pin, m.work), format!("{:?}", area(&pin)?));
    shoot(app, window.label(), out, "karten-nach-wechsel.png")?;
    close(app, &pin);

    println!("Letzter Bereich:");
    k.cards.dismiss_all();
    let before = known();
    k.coordinator.debug_set_last_area(IRect::new(200, 150, 301, 201));
    k.coordinator.capture_last_area(CaptureSource::Link);
    let taken = k.store.items().into_iter().find(|i| !before.contains(&i.id));
    check.ok("noch da: genau dieser Ausschnitt", taken.as_ref().is_some_and(|i| (i.pixel_width, i.pixel_height) == (301, 201)), "");
    shown();
    k.coordinator.debug_set_last_area(IRect::new(small.0 - 100, 150, 300, 200));
    k.coordinator.perform(HotkeyAction::CaptureLastArea);
    let asks = eventually(8, overlay::is_active);
    let said = shown();
    check.ok("ragt über den Rand: sagt es und fragt nach einem neuen", asks && said.iter().any(|t| t.starts_with("Den letzten Bereich gibt es")), format!("{said:?}"));

    // Auswahl offen, Bildschirm ändert sich: bricht ab, die nächste geht wieder.
    println!("Auswahl offen:");
    let before = known();
    switch(big)?;
    check.ok("bricht ab, nimmt nichts auf", eventually(5, || !overlay::is_active()) && known() == before, "");
    k.coordinator.perform(HotkeyAction::CaptureArea);
    let again = eventually(8, overlay::is_active);
    pause(700);
    testinput::drag((300, 200), (300 + 640, 200 + 401), false);
    let item = eventually(8, || known().len() > before.len()).then(|| k.store.items().into_iter().next()).flatten();
    check.ok("danach geht sie wieder, im neuen Bild", again && item.as_ref().is_some_and(|i| (i.pixel_width as i32 - 640).abs() <= 1 && (i.pixel_height as i32 - 401).abs() <= 1), format!("{:?}", item.map(|i| (i.pixel_width, i.pixel_height))));
    k.cards.dismiss_all();

    recordings(&mut check, big, small)?;
    crisp_video(app, &mut check)?;
    scaled(app, &mut check, out)?;
    println!("Symbol in der Taskleiste:");
    check.ok("verschwunden: Knips meldet es wieder an", had_icon && lost && eventually(35, || !tray::lost(app)), format!("vorher da {had_icon}, entfernt {lost}, fehlt {}", tray::lost(app)));
    check.done()
}

/// Videoaufnahmen, in denen sich die Auflösung ändert.
fn recordings(check: &mut Checks, big: (i32, i32), small: (i32, i32)) -> Result<()> {
    let k = knips();
    println!("Videoaufnahme:");
    k.settings.update(|s| s.show_quick_access = false);
    let finish = |before: &std::collections::HashSet<knips_core::model::Id>| {
        k.recording.stop(true);
        eventually(20, || new_video(before).is_some() && !k.recording.is_busy());
        new_video(before).and_then(|(item, _)| media::probe(&file(&item)).ok())
    };
    // Bereich, der auch auf den kleineren Bildschirm passt: läuft weiter.
    alerts();
    let before = known();
    recording_of(IRect::new(60, 60, 400, 300))?;
    switch(small)?;
    let runs = k.recording.is_recording();
    wiggle();
    let info = finish(&before);
    check.ok("Bereich bleibt auf dem Bildschirm: läuft weiter", runs && info.as_ref().is_some_and(|i| (i.width, i.height) == (400, 300) && i.duration > 2.5) && alerts().is_empty(), format!("{:?}", info.map(|i| (i.width, i.height, i.duration))));
    // Bereich, den es danach nicht mehr gibt: endet von selbst, gespeichert, mit Grund.
    switch(big)?;
    let before = known();
    recording_of(IRect::new(big.0 - 500, 100, 400, 300))?;
    switch(small)?;
    let ended = eventually(10, || !k.recording.is_busy() && new_video(&before).is_some());
    let said = alerted();
    let duration = new_video(&before).map(|(_, d)| d);
    check.ok("Bereich weg: endet von selbst, ist gespeichert, mit Grund", ended && duration.is_some_and(|d| d > 0.8) && said.iter().any(|s| s.contains("Auflösung")), format!("{duration:?} s, {said:?}"));
    // Ganzer Bildschirm: Das Video folgt ihm, die Größe bleibt.
    switch(big)?;
    let _bright = testinput::show_pattern(IRect::new(small.0 / 2 - 200, 200, 400, 300))?;
    let before = known();
    recording_of(IRect::new(0, 0, big.0, big.1))?;
    switch(small)?;
    let runs = k.recording.is_recording();
    wiggle();
    let info = finish(&before);
    let last = new_video(&before).and_then(|(item, d)| media::FrameReader::open(&file(&item), None).ok()?.frame_at(d - 0.1).ok()?);
    // Kleinerer Bildschirm mit anderem Seitenverhältnis: schwarze Ränder, in der Mitte das Bild.
    let edges = last.as_ref().map(|f| (brightness(f, 0.004), brightness(f, 0.5)));
    let bars = (small.0 * big.1 - small.1 * big.0).abs() > big.1 * 8;
    let good = runs && info.as_ref().is_some_and(|i| (i.width as i32, i.height as i32) == (big.0 & !1, big.1 & !1) && i.duration > 2.5) && edges.is_some_and(|(edge, middle)| middle > 30.0 && (!bars || edge < 4.0));
    check.ok("ganzer Bildschirm: Video folgt, gleiche Größe", good && alerts().is_empty(), format!("{:?}, Helligkeit Rand/Mitte {edges:.0?}", info.map(|i| (i.width, i.height, i.duration))));
    switch(big)?;
    Ok(())
}

/// Mittlere Helligkeit der Spalten um `x` (Anteil der Breite).
fn brightness(img: &RgbaImage, x: f64) -> f64 {
    let at = ((img.width() as f64 * x) as u32).min(img.width() - 4);
    let sum: u64 = (0..img.height()).flat_map(|y| (at..at + 4).map(move |x| (x, y))).map(|(x, y)| img.get_pixel(x, y).0[..3].iter().map(|&v| v as u64).sum::<u64>()).sum();
    sum as f64 / (img.height() * 4 * 3) as f64
}

/// Maus kreisen lassen, damit neue Bilder kommen.
fn wiggle() {
    for i in 0..40 {
        testinput::move_to(120 + i * 4, 140 + (i % 8) * 5);
        pause(25);
    }
}

/// Bereich mit ungeraden Maßen: Das Video zeigt genau die Pixel des Bildschirms, nicht um einen Pixel gestaucht.
fn crisp_video(app: &AppHandle, check: &mut Checks) -> Result<()> {
    let k = knips();
    crate::commands::show_settings(app, Some("start".into()));
    let settings = opened(app, "settings").context("keine Einstellungen")?;
    if !wait_js(&settings, "document.querySelectorAll('.st-check').length > 0 ? 'da' : ''", "da", 10) {
        bail!("Einstellungen laden nicht");
    }
    settings.set_position(tauri::PhysicalPosition::new(20, 20))?;
    wm::present(&settings);
    testinput::move_to(4, 4);
    pause(900);
    let r = area(&settings)?;
    let rect = IRect::new(r.x + 40, r.y + 60, 701, 501);
    k.settings.update(|s| {
        s.recording_countdown = false;
        s.recording_show_cursor = false;
    });
    let still = capture::freeze(&[monitors::primary()])?.remove(0).image;
    let before = known();
    k.recording.begin(monitors::primary(), rect, CaptureSource::Link);
    if !eventually(15, || k.recording.is_recording()) {
        bail!("Aufnahme startet nicht: {:?}", alerts());
    }
    pause(1500);
    k.recording.stop(true);
    eventually(20, || new_video(&before).is_some());
    let (item, _) = new_video(&before).context("kein Video")?;
    let frame = media::FrameReader::open(&file(&item), None)?.frame_at(0.8)?.context("kein Bild")?;
    let exact = imageops::crop(&still, IRect::new(rect.x, rect.y, 700, 500)).context("Ausschnitt")?;
    let whole = imageops::crop(&still, rect).context("Ausschnitt")?;
    // Zum Vergleich: So sah das Video bis 1.0.2 aus.
    let squeezed = image::imageops::resize(&whole, 700, 500, image::imageops::FilterType::Triangle);
    let (now, old) = (difference(&frame, &exact), difference(&squeezed, &exact));
    check.ok("ungerader Bereich 701×501: Video so scharf wie der Bildschirm", frame.dimensions() == (700, 500) && now < old / 2.0, format!("{:?}, Abstand zum Bildschirm {now:.2}, gestaucht wäre er {old:.2}", frame.dimensions()));
    k.settings.update(|s| s.recording_show_cursor = true);
    close(app, &settings);
    Ok(())
}

/// Mittlerer Abstand der Helligkeit zweier gleich großer Bilder (Effektivwert; Farbe speichern Videos gröber).
fn difference(a: &RgbaImage, b: &RgbaImage) -> f64 {
    if a.dimensions() != b.dimensions() {
        return f64::INFINITY;
    }
    let luma = |p: &image::Rgba<u8>| 0.2126 * p.0[0] as f64 + 0.7152 * p.0[1] as f64 + 0.0722 * p.0[2] as f64;
    let sum: f64 = a.pixels().zip(b.pixels()).map(|(a, b)| (luma(a) - luma(b)).powi(2)).sum();
    (sum / (a.width() * a.height()) as f64).sqrt()
}

/// Skalierung wie auf den meisten Laptops: 150 % (und was sonst geht), umgestellt, während Knips läuft.
fn scaled(app: &AppHandle, check: &mut Checks, out: &Path) -> Result<()> {
    let k = knips();
    let name = monitors::primary().name;
    let scales = testdisplay::scales(&name)?;
    k.settings.update(|s| s.show_quick_access = true);
    for percent in [150, 125].into_iter().filter(|p| scales.contains(p)) {
        println!("Skalierung {percent} %:");
        let scale = percent as f64 / 100.0;
        // Zwei Karten stehen schon, wenn umgestellt wird.
        let items = [shot(1, scale)?, shot(2, scale)?];
        let window = show_cards(app, &items, &monitors::primary())?;
        testdisplay::set_scale(&name, percent)?;
        if !eventually(5, || monitors::primary().scale == scale) {
            check.ok("Umstellen", false, format!("bleibt bei {}", monitors::primary().scale));
            continue;
        }
        pause(1500);
        let m = monitors::primary();
        let (w, h) = grid::panel_size(2, k.cards.state().rows);
        let r = area(&window)?;
        let size = ((w * scale).round() as i32, (h * scale).round() as i32);
        check.ok("Karten wachsen mit und bleiben in der Ecke", inside(&window, m.work) && (r.width - size.0).abs() <= 2 && (r.height - size.1).abs() <= 2, format!("{r:?}, erwartet {size:?} in {:?}", m.work));
        shoot(app, window.label(), out, &format!("karten-{percent}.png"))?;
        click_on(&window, &card(&items[1], ""), (0.5, 0.07))?;
        let editor = opened(app, "editor-");
        check.ok("Klick trifft die richtige Karte", editor.as_ref().is_some_and(|w| w.label() == format!("editor-{}", items[1].id)), "");
        if let Some(editor) = editor {
            wait_js(&editor, "document.querySelector('.ed-stage canvas') ? 'da' : ''", "da", 15);
            pause(800);
            check.ok("Editor passt auf den Bildschirm", inside(&editor, m.work), format!("{:?} in {:?}", area(&editor)?, m.work));
            shoot(app, editor.label(), out, &format!("editor-{percent}.png"))?;
            close(app, &editor);
        }
        k.cards.dismiss_all();
        // Aufnahme mit der echten Auswahl: jedes Pixel, mit der Skalierung in der Datei.
        let before = known();
        k.coordinator.perform(HotkeyAction::CaptureArea);
        let open = eventually(8, overlay::is_active);
        pause(700);
        testinput::drag((300, 200), (300 + 600, 200 + 450), false);
        eventually(8, || known().len() > before.len());
        let item = k.store.items().into_iter().find(|i| !before.contains(&i.id)).context("keine Aufnahme")?;
        let item = k.store.settled(item.id).context("Eintrag")?;
        let original = imageops::load(&k.store.original_path(&item))?;
        let data = std::fs::read(file(&item))?;
        let near = |a: u32, b: i32| (a as i32 - b).abs() <= 2;
        check.ok(
            "Bereich ziehen: jedes Pixel, Größe in der Datei",
            open && near(original.width(), 600) && near(original.height(), 450) && item.scale == scale && dpi::scale_in(&data) == (item.display_scale() > 1.0).then_some(item.display_scale()),
            format!("{}×{}, Faktor {}, Datei {:?}", original.width(), original.height(), item.scale, dpi::scale_in(&data)),
        );
        k.cards.dismiss_all();
        // Video in Bildschirmgröße: ein Pixel je Punkt.
        let before = known();
        k.settings.update(|s| s.show_quick_access = false);
        recording_of(IRect::new(90, 90, 601, 451))?;
        k.recording.stop(true);
        eventually(20, || new_video(&before).is_some());
        let info = new_video(&before).and_then(|(item, _)| media::probe(&file(&item)).ok());
        let want = ((601.0 / scale / 2.0).floor() as u32 * 2, (451.0 / scale / 2.0).floor() as u32 * 2);
        check.ok("Video in Bildschirmgröße", info.as_ref().is_some_and(|i| (i.width, i.height) == want), format!("{:?}, erwartet {want:?}", info.map(|i| (i.width, i.height))));
        k.settings.update(|s| s.show_quick_access = true);
        crate::menu::show(app, None);
        pause(900);
        let menu = app.get_webview_window(crate::menu::LABEL).context("kein Menü")?;
        check.ok("Menü passt auf den Bildschirm", inside(&menu, m.work), format!("{:?} in {:?}", area(&menu)?, m.work));
        shoot(app, menu.label(), out, &format!("menu-{percent}.png"))?;
        crate::menu::close(app);
    }
    testdisplay::set_scale(&name, 100)?;
    eventually(5, || monitors::primary().scale == 1.0);
    Ok(())
}
