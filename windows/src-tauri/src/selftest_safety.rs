//! Selbsttests: Es geht nichts verloren (Feature `dev`).
//!
//! - `safety` (ohne Fenster, auch in der Attrappe): Ablageordner weg, beide Ordner weg, Ordner wieder da, Absturz
//!   mittendrin, Löschen während des Schreibens, kaputte Einstellungen. Unter Windows dazu Videos, ein zweites Laufwerk,
//!   eine Datei, die ein anderes Programm festhält, und die Videogrößen, die der Encoder annehmen muss.
//! - `quit` (mit Fenstern, nur Windows): „Beenden“ mit ungespeicherter Zensur im Bild- und im Video-Editor, während
//!   einer Aufnahme und eines Scroll-Screenshots, mit einem Speicherfehler; dasselbe, wenn Windows herunterfährt;
//!   Aufnahme bei fast voller Platte; unterbrochene Aufnahmen beim nächsten Start.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{bail, Context, Result};
use knips_core::geometry::{IRect, Point, Rect};
use knips_core::imageops;
use knips_core::links::CaptureSource;
use knips_core::model::{Annotation, AnnotationKind, CaptureItem, CaptureKind, Id, ImageDocument, ImageFormat, RedactStyle, VideoDocument, VideoRedaction};
use knips_core::RgbaImage;
use knips_platform::{media, monitors, sample, session, testinput, Monitor};
use parking_lot::Mutex;
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::app::{knips, TEST_ALERTS};
use crate::promise::ImagePromise;
use crate::quit::TEST_LEFT;
use crate::recording::TEST_FREE_SPACE;
use crate::selftest::{eventually, probe};
use crate::settings::SettingsStore;
use crate::store::Store;
use crate::{paths, wm};

#[derive(Default)]
pub(crate) struct Checks(Vec<String>);

impl Checks {
    pub(crate) fn ok(&mut self, name: &str, ok: bool, detail: impl std::fmt::Display) {
        let detail = detail.to_string();
        if ok {
            println!("   ✓ {name}{}", if detail.is_empty() { String::new() } else { format!(" ({detail})") });
        } else {
            println!("   FALSCH {name}: {detail}");
            self.0.push(name.to_string());
        }
    }

    pub(crate) fn done(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            bail!("{}", self.0.join("; "))
        }
    }
}

// ------------------------------------------------------------------ safety

/// Einstellungen und Ablage wie nach einem frischen Start von Knips; Meldungen werden gesammelt.
struct Shelf {
    settings: Arc<SettingsStore>,
    store: Arc<Store>,
    notices: Arc<Mutex<Vec<String>>>,
    errors: Arc<Mutex<Vec<String>>>,
}

impl Shelf {
    fn start() -> Self {
        let settings = Arc::new(SettingsStore::load());
        let store = Arc::new(Store::new(settings.clone()));
        let (notices, errors) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
        let (n, e) = (notices.clone(), errors.clone());
        store.set_on_notice(move |text| n.lock().push(text.to_string()));
        store.set_on_error(move |title, message| e.lock().push(format!("{title}: {message}")));
        Self { settings, store, notices, errors }
    }

    fn folder(&self, folder: &Path) {
        *self.settings.test_save_folder.lock() = Some(folder.to_path_buf());
    }

    fn add(&self, name: &str) -> Result<CaptureItem> {
        let item = self.store.add_image(sample::sample_image(600, 400, 1.0), 1.0, None, Some(name.into()))?;
        self.store.settled(item.id).context("Aufnahme verschwunden")
    }

    /// (Hinweise, Fehlermeldungen) seit dem letzten Mal.
    fn said(&self) -> (Vec<String>, Vec<String>) {
        (std::mem::take(&mut *self.notices.lock()), std::mem::take(&mut *self.errors.lock()))
    }

    /// Eintrag, wie er auf der Platte steht.
    fn entry(&self, id: Id) -> Option<CaptureItem> {
        serde_json::from_slice(&std::fs::read(self.store.directory(id).join("item.json")).ok()?).ok()
    }
}

pub(crate) fn file(item: &CaptureItem) -> PathBuf {
    PathBuf::from(&item.file_path)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// Ordner unerreichbar machen, wie bei einem abgezogenen Laufwerk: An seiner Stelle liegt eine Datei, der Inhalt
/// daneben. `restore` macht es rückgängig.
struct Blocked(PathBuf, PathBuf);

impl Blocked {
    fn new(folder: &Path) -> Result<Self> {
        let away = folder.with_extension("weg");
        paths::ensure(folder);
        std::fs::rename(folder, &away)?;
        std::fs::write(folder, b"kein Ordner")?;
        Ok(Self(folder.to_path_buf(), away))
    }

    fn restore(self) -> Result<()> {
        std::fs::remove_file(&self.0)?;
        Ok(std::fs::rename(&self.1, &self.0)?)
    }
}

fn black() -> ImagePromise {
    ImagePromise::of(RgbaImage::from_pixel(600, 400, image::Rgba([0, 0, 0, 255])), ImageFormat::Png)
}

fn is_black(path: &Path) -> bool {
    imageops::load(path).is_ok_and(|img| img.get_pixel(300, 200).0[..3] == [0, 0, 0])
}

/// Bearbeitungsstand mit einem Zensurbalken über dem ganzen Bild.
fn censored() -> ImageDocument {
    let mut bar = Annotation::new(AnnotationKind::Redact, Point::new(0.0, 0.0), Point::new(600.0, 400.0));
    bar.redact_style = RedactStyle::Solid;
    ImageDocument { annotations: vec![bar], ..Default::default() }
}

pub fn safety(_out: &Path) -> Result<()> {
    let root = paths::test_root().context("ohne Test-Sandbox")?;
    // Reste eines früheren Laufs in derselben Sandbox.
    let _ = std::fs::remove_dir_all(root);
    let mut check = Checks::default();
    let ablage = paths::default_save_folder();
    let chosen = root.join("gewaehlt");

    settings_survive(&mut check)?;

    println!("Ablageordner:");
    let shelf = Shelf::start();
    let store = &shelf.store;
    shelf.folder(&chosen);
    let normal = shelf.add("Normal")?;
    let (notices, errors) = shelf.said();
    check.ok("erreichbar: Datei liegt dort, Eintrag auf der Platte zeigt darauf", {
        file(&normal) == chosen.join("Normal.png") && file(&normal).is_file() && shelf.entry(normal.id).is_some_and(|e| e.file_path == normal.file_path) && !store.is_kept(&normal)
    }, &normal.file_path);
    check.ok("dabei keine Meldung", notices.is_empty() && errors.is_empty(), format!("{notices:?} {errors:?}"));
    listed_and_written(&mut check, store);
    memory_released(&mut check, store)?;

    let gone = Blocked::new(&chosen)?;
    let default = shelf.add("Ausgewichen")?;
    let (notices, errors) = shelf.said();
    check.ok("weg: Datei im Standardordner, mit Hinweis", file(&default) == ablage.join("Ausgewichen.png") && file(&default).is_file() && notices.len() == 1 && errors.is_empty(), format!("{notices:?}"));
    // Bearbeitet, während der Ordner fehlt: Die Datei von vorhin ist nicht mehr da, die neue Fassung muss trotzdem irgendwohin.
    let (_, written) = store.save_image(black(), &censored(), &normal, (600, 400), 1.0);
    let saved = written.wait();
    let moved = store.settled(normal.id).context("Normal")?;
    check.ok("weg beim Speichern im Editor: zensierte Fassung im Standardordner", saved.is_ok() && file(&moved) == ablage.join("Normal.png") && is_black(&file(&moved)), format!("{saved:?} {}", moved.file_path));
    shelf.said();

    println!("Beide Ordner weg:");
    let ablage_gone = Blocked::new(&ablage)?;
    let first = shelf.add("Eins")?;
    let second = shelf.add("Zwei")?;
    let (notices, errors) = shelf.said();
    check.ok("Aufnahme liegt in Knips, unter ihrem Namen", store.is_kept(&first) && file(&first).ends_with("Eins.png") && file(&first).is_file() && shelf.entry(first.id).is_some_and(|e| e.file_path == first.file_path), &first.file_path);
    check.ok("einmal erklärt, danach nur ein Hinweis", errors.len() == 1 && notices.len() == 1, format!("{errors:?} {notices:?}"));
    let original = std::fs::read(store.original_path(&first))?;
    let (_, written) = store.save_image(black(), &censored(), &first, (600, 400), 1.0);
    check.ok("Editor speichert dort, das Original bleibt", written.wait().is_ok() && is_black(&file(&first)) && std::fs::read(store.original_path(&first))? == original, "");
    let old = chrono::Utc::now().timestamp_millis() - 400 * 86_400_000;
    let created = first.created_at;
    store.bump(first.id, |i| i.created_at = old);
    shelf.settings.update(|s| s.retention_days = 30);
    let expired = store.expire(&HashSet::new());
    store.purge_originals();
    check.ok("verfällt nicht und übersteht „Originale löschen“", expired == 0 && store.item(first.id).is_some() && file(&first).is_file() && store.item(second.id).is_some(), format!("{expired} verfallen"));
    store.bump(first.id, |i| i.created_at = created);
    // Neustart, solange nichts geht: Es bleibt alles, wie es ist.
    let shelf = Shelf::start();
    let store = &shelf.store;
    shelf.folder(&chosen);
    store.recover();
    check.ok("Neustart: noch da", [first.id, second.id].iter().all(|id| store.item(*id).is_some_and(|i| store.is_kept(&i) && file(&i).is_file())), "");

    println!("Ordner wieder da:");
    ablage_gone.restore()?;
    gone.restore()?;
    let placed = store.place_kept();
    let (a, b) = (store.item(first.id).context("Eins")?, store.item(second.id).context("Zwei")?);
    check.ok("beide liegen jetzt im Ablageordner", placed == 2 && file(&a) == chosen.join("Eins.png") && file(&b) == chosen.join("Zwei.png") && file(&b).is_file(), format!("{placed}: {}, {}", a.file_path, b.file_path));
    check.ok("die zensierte Fassung, nicht das Original", is_black(&file(&a)), "");
    check.ok("in Knips bleibt keine zweite Datei", names(&store.directory(first.id)) == ["document.json", "item.json", "original.png", "thumb.png"], format!("{:?}", names(&store.directory(first.id))));
    check.ok("Einträge auf der Platte stimmen", shelf.entry(first.id).is_some_and(|e| e.file_path == a.file_path), "");
    // Ohne Zutun: Die nächste Aufnahme, die wieder richtig liegt, zieht die anderen nach.
    let (gone, ablage_gone) = (Blocked::new(&chosen)?, Blocked::new(&ablage)?);
    let third = shelf.add("Drei")?;
    ablage_gone.restore()?;
    gone.restore()?;
    shelf.add("Vier")?;
    check.ok("die nächste Aufnahme zieht liegengebliebene nach", eventually(5, || chosen.join("Drei.png").is_file() && store.item(third.id).is_some_and(|i| !store.is_kept(&i))), "");

    crashes(&mut check, &chosen)?;
    slow_folder(&mut check, &chosen)?;

    println!("Löschen, während die Datei noch ausweicht:");
    let shelf = Shelf::start();
    shelf.folder(&chosen);
    let gone = Blocked::new(&chosen)?;
    let item = shelf.store.add_image(sample::sample_image(2400, 1600, 2.0), 1.0, None, Some("Gelöscht".into()))?;
    shelf.store.delete(&item);
    let dir = shelf.store.directory(item.id);
    let cleaned = eventually(10, || !dir.exists());
    check.ok("weder Datei noch Original bleiben", cleaned && !ablage.join("Gelöscht.png").exists() && shelf.store.item(item.id).is_none(), "");
    gone.restore()?;

    if knips_platform::IS_REAL {
        locked_file(&mut check, &chosen)?;
        videos(&mut check, root, &chosen)?;
        encoder_sizes(&mut check, root)?;
    } else {
        println!("(Videos, zweites Laufwerk und festgehaltene Dateien nur unter Windows)");
    }
    check.done()
}

/// Wer eine Aufnahme in dem Moment benutzt, in dem sie in der Liste auftaucht (Karte, Verlauf, Beenden), wartet auf ihre Dateien.
/// Bis 1.0.2 fehlten sie dann manchmal: Der Eintrag stand schon in der Liste, bevor das Schreiben angemeldet war.
fn listed_and_written(check: &mut Checks, store: &Arc<Store>) {
    let (mut early, mut idle) = (0, 0);
    for round in 0..12 {
        let before: HashSet<Id> = store.items().iter().map(|i| i.id).collect();
        let adding = {
            let store = store.clone();
            std::thread::spawn(move || store.add_image(sample::sample_image(2560, 1440, 1.0), 1.0, None, Some(format!("Reihe {round}"))))
        };
        let new = loop {
            if let Some(item) = store.items().into_iter().find(|i| !before.contains(&i.id)) {
                break item;
            }
            std::hint::spin_loop();
        };
        idle += !store.writing() as usize;
        early += !store.settled(new.id).is_some_and(|i| file(&i).is_file() && store.original_path(&i).is_file()) as usize;
        let _ = adding.join();
    }
    check.ok("sobald eine Aufnahme in der Liste steht, wartet jeder auf ihre Dateien", early == 0 && idle == 0, format!("{early}× zu früh, {idle}× „nichts zu tun“, von 12"));
}

/// Die letzten Originale bleiben für den Editor kurz im Speicher und werden dann von selbst frei. Bis 1.0.2 räumte erst der
/// nächste Blick in den Editor auf: Nach vier Aufnahmen eines 4K-Bildschirms blieben 130 MB belegt.
fn memory_released(check: &mut Checks, store: &Arc<Store>) -> Result<()> {
    store.debug_remember_for(Duration::from_millis(1500));
    let add = |name: &str| store.add_image(sample::sample_image(600, 400, 1.0), 1.0, None, Some(name.into()));
    let first = add("Gemerkt A")?;
    std::thread::sleep(Duration::from_millis(700));
    let second = add("Gemerkt B")?;
    std::thread::sleep(Duration::from_millis(900));
    let kept = store.memory_image(first.id).is_some();
    let image = store.memory_image(second.id).map(|i| Arc::downgrade(&i));
    let free = eventually(5, || image.as_ref().is_some_and(|i| i.upgrade().is_none())) && store.memory_image(first.id).is_none();
    check.ok("Originale bleiben kurz im Speicher, danach ist er wieder frei", kept && image.is_some() && free, format!("gemerkt: {kept}, frei: {free}"));
    store.debug_remember_for(Duration::from_secs(60));
    Ok(())
}

/// Ein Netzlaufwerk, das schläft oder gerade fehlt, antwortet erst nach vielen Sekunden. Bis 1.0.2 warteten Karte und
/// Zwischenablage darauf.
fn slow_folder(check: &mut Checks, chosen: &Path) -> Result<()> {
    println!("Ablageordner antwortet erst nach Sekunden:");
    let shelf = Shelf::start();
    let store = &shelf.store;
    let add = |name: &str| -> Result<(CaptureItem, f64)> {
        let started = Instant::now();
        let item = store.add_image(sample::sample_image(600, 400, 1.0), 1.0, None, Some(name.into()))?;
        Ok((item, started.elapsed().as_secs_f64()))
    };
    shelf.folder(chosen);
    *store.slow_folder.lock() = Duration::from_secs(3);

    let started = Instant::now();
    let (item, listed) = add("Langsam")?;
    let ready = store.with_original(item.id).is_some_and(|i| store.original_path(&i).is_file());
    let opened = started.elapsed().as_secs_f64();
    check.ok("die Aufnahme ist gleich da und lässt sich bearbeiten", listed < 1.5 && ready && opened < 2.5 && item.title() == "Langsam", format!("Liste nach {listed:.2} s, Original nach {opened:.2} s"));
    // Schon bearbeitet, bevor die Datei liegt: Sie kommt danach, und wer gleich noch einmal öffnet, bekommt den neuen Stand.
    let (_, written) = store.save_image(black(), &censored(), &item, (600, 400), 1.0);
    let again = store.with_original(item.id).context("Langsam")?;
    let edited = !store.load_image_document(item.id).annotations.is_empty();
    check.ok("vorher bearbeitet: die zensierte Fassung liegt im Ablageordner", written.wait().is_ok() && edited && file(&again) == chosen.join("Langsam.png") && is_black(&file(&again)), format!("{} {edited}", again.file_path));

    let (a, b) = (add("Doppelt")?.0, add("Doppelt")?.0);
    let both: Vec<CaptureItem> = [a.id, b.id].iter().filter_map(|id| store.settled(*id)).collect();
    let mut found: Vec<String> = both.iter().filter(|i| file(i).is_file() && shelf.entry(i.id).is_some_and(|e| e.file_path == i.file_path)).map(CaptureItem::title).collect();
    found.sort();
    check.ok("zwei mit demselben Namen: keine überschreibt die andere", found == ["Doppelt", "Doppelt (2)"], format!("{found:?}"));

    let item = add("Weg damit")?.0;
    let dir = store.directory(item.id);
    store.delete(&item);
    check.ok("gelöscht, bevor die Datei liegt: es bleibt nichts", eventually(10, || !dir.exists()) && !chosen.join("Weg damit.png").exists(), "");
    let (notices, errors) = shelf.said();
    check.ok("bis hierher keine Meldung", notices.is_empty() && errors.is_empty(), format!("{notices:?} {errors:?}"));

    let gone = Blocked::new(chosen)?;
    let (item, listed) = add("Fehlt")?;
    let item = store.settled(item.id).context("Fehlt")?;
    let (notices, errors) = shelf.said();
    let landed = file(&item) == paths::default_save_folder().join("Fehlt.png") && file(&item).is_file() && shelf.entry(item.id).is_some_and(|e| e.file_path == item.file_path);
    check.ok("fehlt er dann doch: Standardordner, mit Hinweis", listed < 1.5 && landed && notices.len() == 1 && errors.is_empty(), format!("{} {notices:?}", item.file_path));
    gone.restore()?;
    *store.slow_folder.lock() = Duration::ZERO;

    if knips_platform::IS_REAL {
        // Ein Server, den es nicht gibt (die Adresse ist für Beispiele reserviert): Windows wartet rund 21 s auf ihn.
        shelf.folder(Path::new(r"\\192.0.2.1\knips\Ablage"));
        let started = Instant::now();
        let (item, listed) = add("Netzlaufwerk")?;
        let ready = store.with_original(item.id).is_some_and(|i| store.original_path(&i).is_file());
        let opened = started.elapsed().as_secs_f64();
        let item = store.settled(item.id).context("Netzlaufwerk")?;
        let waited = started.elapsed().as_secs_f64();
        let (notices, errors) = shelf.said();
        let landed = file(&item) == paths::default_save_folder().join("Netzlaufwerk.png") && file(&item).is_file();
        check.ok(
            "Server antwortet nicht: Aufnahme gleich da, Datei danach im Standardordner",
            listed < 1.5 && ready && opened < 2.5 && landed && notices.len() == 1 && errors.is_empty(),
            format!("Liste nach {listed:.2} s, Original nach {opened:.2} s, Datei nach {waited:.1} s {notices:?} {errors:?}"),
        );
    }
    shelf.folder(chosen);
    Ok(())
}

fn settings_survive(check: &mut Checks) -> Result<()> {
    println!("Einstellungen:");
    let path = paths::config_dir().join("settings.json");
    paths::ensure(&paths::config_dir());
    // Mit BOM, wie es ältere Editoren speichern.
    std::fs::write(&path, "\u{feff}{\"gifFps\": \"viele\", \"retentionDays\": 7, \"telemetryConsent\": false}")?;
    let settings = SettingsStore::load();
    check.ok("ein unlesbares Feld kostet nur sich selbst", settings.get().retention_days == 7 && settings.telemetry().telemetry_consent == Some(false), format!("{} Tage", settings.get().retention_days));
    std::fs::write(&path, "{\"retentionDays\": 7, \"gifF")?;
    let settings = SettingsStore::load();
    settings.update(|s| s.gif_fps = 12);
    let aside = std::fs::read_to_string(path.with_file_name("settings.defekt.json")).unwrap_or_default();
    check.ok("eine abgeschnittene Datei wird beiseitegelegt, nicht überschrieben", aside.contains("\"retentionDays\": 7") && SettingsStore::load().get().gif_fps == 12, aside);
    std::fs::remove_file(&path)?;
    Ok(())
}

/// Knips endet mittendrin (Absturz, Stromausfall): Die Ordner sehen danach so aus wie hier von Hand angelegt.
fn crashes(check: &mut Checks, chosen: &Path) -> Result<()> {
    println!("Absturz mittendrin:");
    let png = imageops::encode(&sample::sample_image(600, 400, 1.0), ImageFormat::Png)?;
    let items = paths::items_dir();
    let day = Duration::from_secs(86_400);
    let make = |entry: Option<&CaptureItem>, age: Duration, extra: &[(&str, &[u8])]| -> Result<(Id, PathBuf)> {
        let id = entry.map(|e| e.id).unwrap_or_else(uuid::Uuid::new_v4);
        let dir = items.join(id.to_string());
        paths::ensure(&dir);
        std::fs::write(dir.join("original.png"), &png)?;
        std::fs::File::options().write(true).open(dir.join("original.png"))?.set_modified(SystemTime::now() - age)?;
        if let Some(entry) = entry {
            std::fs::write(dir.join("item.json"), serde_json::to_vec(entry)?)?;
        }
        for (name, data) in extra {
            std::fs::write(dir.join(name), data)?;
        }
        Ok((id, dir))
    };
    let entry = |hours: i64| {
        let id = uuid::Uuid::new_v4();
        CaptureItem {
            id,
            kind: CaptureKind::Image,
            created_at: chrono::Utc::now().timestamp_millis() - hours * 3_600_000,
            file_path: items.join(id.to_string()).join("original.png").to_string_lossy().into_owned(),
            pixel_width: 600,
            pixel_height: 400,
            scale: 1.0,
            duration: None,
            revision: 1,
            output_scale: Some(1.0),
        }
    };
    let unplaced = entry(3);
    make(Some(&unplaced), day, &[])?;
    let nothing = entry(4);
    paths::ensure(&items.join(nothing.id.to_string()));
    std::fs::write(items.join(nothing.id.to_string()).join("item.json"), serde_json::to_vec(&nothing)?)?;
    let (_, bare) = make(None, day * 2, &[])?;
    let (_, torn) = make(None, day * 3, &[("item.json", b"{\"id\": \"")])?;
    let (_, edited) = make(None, day, &[("document.json", b"{}")])?;
    let (_, deleted) = make(Some(&entry(1)), day, &[("geloescht", b"")])?;
    let (_, stale) = make(None, day * 40, &[])?;

    let before = names(chosen).len();
    let shelf = Shelf::start();
    shelf.folder(chosen);
    let store = &shelf.store;
    store.recover();
    let placed = store.item(unplaced.id).context("Eintrag mit Original")?;
    check.ok("Datei fehlte noch: aus dem Original in die Ablage gelegt", file(&placed).starts_with(chosen) && imageops::load(&file(&placed)).is_ok_and(|i| i.dimensions() == (600, 400)), &placed.file_path);
    check.ok("Eintrag ohne Original: verschwindet", store.item(nothing.id).is_none() && !items.join(nothing.id.to_string()).exists(), "");
    let recovered: Vec<_> = store.items().into_iter().filter(|i| (day.as_millis() as i64 * 3 / 2..day.as_millis() as i64 * 7 / 2).contains(&(chrono::Utc::now().timestamp_millis() - i.created_at))).collect();
    check.ok("Original ohne Eintrag und mit zerrissenem Eintrag: zurückgeholt, mit ihrer Aufnahmezeit", recovered.len() == 2 && recovered.iter().all(|i| file(i).starts_with(chosen) && file(i).is_file()) && !bare.exists() && !torn.exists(), format!("{:?}", recovered.iter().map(|i| i.title()).collect::<Vec<_>>()));
    check.ok("bearbeitete ohne Eintrag: bleibt unberührt, nichts Unzensiertes in der Ablage", names(&edited) == ["document.json", "original.png"], format!("{:?}", names(&edited)));
    check.ok("halb gelöschte: endgültig weg", !deleted.exists(), "");
    check.ok("abgelaufene: weg, nicht zurückgeholt", !stale.exists(), "");
    check.ok("sonst nichts Neues in der Ablage", names(chosen).len() == before + 3, format!("{before} → {}", names(chosen).len()));
    let again = Shelf::start();
    again.folder(chosen);
    let count = again.store.items().len();
    again.store.recover();
    check.ok("noch ein Start: ändert nichts", again.store.items().len() == count && names(chosen).len() == before + 3, "");
    Ok(())
}

/// Hält ein anderes Programm die Datei fest, bleibt das ein Fehler: Die alte Fassung läge sonst unbemerkt weiter da.
#[cfg(windows)]
fn locked_file(check: &mut Checks, chosen: &Path) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    println!("Datei von einem anderen Programm festgehalten:");
    let shelf = Shelf::start();
    shelf.folder(chosen);
    let item = shelf.add("Festgehalten")?;
    let held = std::fs::File::options().read(true).share_mode(1).open(file(&item))?;
    let (_, written) = shelf.store.save_image(black(), &censored(), &item, (600, 400), 1.0);
    let result = written.wait();
    let after = shelf.store.settled(item.id).context("Festgehalten")?;
    check.ok("Speichern meldet den Fehler, Datei und Ort bleiben", result.is_err() && after.file_path == item.file_path && !is_black(&file(&item)), format!("{result:?}"));
    // Ein Virenscanner gibt sie nach einem Moment wieder frei.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(held);
    });
    let (_, written) = shelf.store.save_image(black(), &censored(), &item, (600, 400), 1.0);
    let result = written.wait();
    check.ok("nach einem Moment frei: gespeichert", result.is_ok() && is_black(&file(&item)), format!("{result:?}"));
    Ok(())
}

#[cfg(not(windows))]
fn locked_file(_: &mut Checks, _: &Path) -> Result<()> {
    Ok(())
}

fn test_video(path: &Path, size: (u32, u32), frames: usize) -> Result<()> {
    media::write_test_video(path, size.0, size.1, 30, frames, false, &mut |i| RgbaImage::from_pixel(size.0, size.1, image::Rgba([40 + (i % 60) as u8 * 3, 120, 200, 255])))
}

/// Ordner auf einem anderen Laufwerk als `path` (GitHub-Rechner haben C: und D:).
fn other_drive(path: &Path) -> Option<PathBuf> {
    let own = path.to_string_lossy().chars().next()?.to_ascii_uppercase();
    ['C', 'D'].into_iter().filter(|d| *d != own).map(|d| PathBuf::from(format!("{d}:\\knips-selbsttest"))).find(|p| std::fs::create_dir_all(p).is_ok())
}

fn videos(check: &mut Checks, root: &Path, chosen: &Path) -> Result<()> {
    println!("Videos:");
    let ablage = paths::default_save_folder();
    let tmp = paths::temp_dir();
    let shelf = Shelf::start();
    shelf.folder(chosen);
    let store = &shelf.store;
    let (gone, ablage_gone) = (Blocked::new(chosen)?, Blocked::new(&ablage)?);
    let source = tmp.join("eins.mp4");
    test_video(&source, (640, 360), 45)?;
    let item = store.add_video(&source, 1.0)?;
    check.ok("beide Ordner weg: Video liegt in Knips, unter seinem Namen", store.is_kept(&item) && file(&item) != store.original_path(&item) && media::probe(&file(&item)).is_ok_and(|i| (i.duration - 1.5).abs() < 0.2), &item.file_path);
    let original = std::fs::metadata(store.original_path(&item))?.len();
    let export = tmp.join("export.mp4");
    let document = VideoDocument { trim_end: Some(1.0), redactions: vec![VideoRedaction::new(Rect::new(0.0, 0.0, 300.0, 200.0), 0.0, 1.0, RedactStyle::Solid)], ..Default::default() };
    media::export_mp4(&store.original_path(&item), &export, &document, 1.0, &mut |_| {}, &Default::default())?;
    let saved = store.save_video(Some(&export), &document, &item)?;
    check.ok("zensiert gespeichert, das Original bleibt", saved.file_path == item.file_path && (saved.duration.unwrap_or_default() - 1.0).abs() < 0.2 && std::fs::metadata(store.original_path(&item))?.len() == original, format!("{:?} s", saved.duration));
    ablage_gone.restore()?;
    gone.restore()?;
    store.place_kept();
    let placed = store.item(item.id).context("Video")?;
    check.ok("Ordner wieder da: die zensierte Fassung liegt in der Ablage", file(&placed).starts_with(chosen) && media::probe(&file(&placed)).is_ok_and(|i| (i.duration - 1.0).abs() < 0.2), &placed.file_path);

    // Absturz, nachdem das Original gesichert war.
    let dir = paths::items_dir().join(uuid::Uuid::new_v4().to_string());
    paths::ensure(&dir);
    test_video(&dir.join("original.mp4"), (640, 360), 45)?;
    let shelf = Shelf::start();
    shelf.folder(chosen);
    let before = shelf.store.items().len();
    shelf.store.recover();
    let newest = shelf.store.items().into_iter().next().context("leere Ablage")?;
    check.ok("Video ohne Eintrag: zurückgeholt", shelf.store.items().len() == before + 1 && newest.kind == CaptureKind::Video && file(&newest).starts_with(chosen) && !dir.exists(), &newest.file_path);

    let Some(drive) = other_drive(root) else {
        println!("   (kein zweites Laufwerk)");
        return Ok(());
    };
    shelf.folder(&drive);
    let source = tmp.join("zwei.mp4");
    test_video(&source, (1280, 720), 90)?;
    let item = shelf.store.add_video(&source, 1.0)?;
    let same = std::fs::read(file(&item))? == std::fs::read(shelf.store.original_path(&item))?;
    check.ok("Ablage auf einem anderen Laufwerk: ganz kopiert, nichts Halbes daneben", file(&item).starts_with(&drive) && same && names(&drive).len() == 1, format!("{:?}", names(&drive)));
    let _ = std::fs::remove_dir_all(&drive);
    Ok(())
}

/// Größen, die eine Aufnahme liefern kann (`knips_core::videosize`): Der Encoder muss jede annehmen.
fn encoder_sizes(check: &mut Checks, root: &Path) -> Result<()> {
    println!("Videogrößen (H.264):");
    for points in [(4096, 2304), (2304, 4096), (3840, 2160), (2160, 3840), (5120, 1440), (640, 16), (16, 640), (16, 16), (33, 47), (50, 50), (130, 98)] {
        let size = knips_core::videosize::fit((points.0 as f64, points.1 as f64), 1.0, false).context("keine Größe")?;
        let (w, h) = (size.width, size.height);
        let path = root.join(format!("groesse-{w}x{h}.mp4"));
        let t = Instant::now();
        let result = test_video(&path, (w, h), 6).and_then(|_| media::probe(&path));
        let good = result.as_ref().is_ok_and(|i| (i.width, i.height) == (w, h));
        check.ok(&format!("{}×{}", points.0, points.1), good, match result {
            Ok(i) => format!("{}×{}, {} ms", i.width, i.height, t.elapsed().as_millis()),
            Err(err) => format!("{w}×{h}: {err:#}"),
        });
        let _ = std::fs::remove_file(&path);
    }
    Ok(())
}

// ------------------------------------------------------------------ quit

fn left() -> u32 {
    TEST_LEFT.lock().unwrap_or(0)
}

pub(crate) fn alerts() -> Vec<String> {
    std::mem::take(TEST_ALERTS.lock().get_or_insert_with(Vec::new))
}

/// Dasselbe, wenn eine kommen muss: Nach einer Aufnahme erscheint sie erst, wenn das Video schon in der Liste steht.
pub(crate) fn alerted() -> Vec<String> {
    eventually(5, || TEST_ALERTS.lock().as_ref().is_some_and(|said| !said.is_empty()));
    alerts()
}

/// Ausdruck im Fenster, bis er `want` liefert.
pub(crate) fn wait_js(window: &WebviewWindow, expr: &str, want: &str, secs: u64) -> bool {
    eventually(secs, || probe(window, expr, Duration::from_millis(500)).is_ok_and(|v| v == want))
}

/// Mit der echten Maus ziehen: von/nach als Anteile der Fläche `selector` (0…1).
fn drag_on(window: &WebviewWindow, selector: &str, from: (f64, f64), to: (f64, f64)) -> Result<()> {
    wm::present(window);
    std::thread::sleep(Duration::from_millis(400));
    let js = format!("(() => {{ const r = document.querySelector('{selector}').getBoundingClientRect(); return [r.x, r.y, r.width, r.height, devicePixelRatio].join(' ') }})()");
    let text = probe(window, &js, Duration::from_secs(3))?;
    let v: Vec<f64> = text.split(' ').filter_map(|s| s.parse().ok()).collect();
    let [x, y, w, h, ratio] = v[..] else { bail!("Fläche {selector}: {text}") };
    let origin = window.inner_position()?;
    let at = |p: (f64, f64)| (origin.x + ((x + w * p.0) * ratio) as i32, origin.y + ((y + h * p.1) * ratio) as i32);
    testinput::drag(at(from), at(to), false);
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}

/// Bild-Editor mit einem frisch gezogenen, ungespeicherten Zensurbalken in der freien Fläche unten.
fn dirty_image(app: &AppHandle) -> Result<(CaptureItem, WebviewWindow)> {
    let k = knips();
    let item = k.store.add_image(sample::sample_image(1400, 880, 2.0), 1.0, None, None)?;
    let item = k.store.settled(item.id).context("Aufnahme")?;
    crate::commands::open_item(app, item.id, Some("redact".into()));
    let window = app.get_webview_window(&format!("editor-{}", item.id)).context("kein Bild-Editor")?;
    if !wait_js(&window, "document.querySelector('.ed-stage canvas') ? 'da' : ''", "da", 15) {
        bail!("Bild-Editor lädt nicht");
    }
    std::thread::sleep(Duration::from_millis(500));
    drag_on(&window, ".ed-sheet", (0.35, 0.87), (0.65, 0.96))?;
    if !wait_js(&window, "document.querySelector('button[title^=\"Widerrufen\"]').disabled ? '' : 'geändert'", "geändert", 5) {
        bail!("Balken nicht gezeichnet");
    }
    Ok((item, window))
}

/// Ist die Mitte des Balkens aus `dirty_image` in der Datei der Aufnahme schwarz?
fn bar_saved(item: &CaptureItem) -> bool {
    let item = knips().store.settled(item.id).unwrap_or_else(|| item.clone());
    imageops::load(&file(&item)).is_ok_and(|img| {
        let p = img.get_pixel(img.width() / 2, (img.height() as f64 * 0.915) as u32).0;
        p[..3].iter().all(|&c| c < 40)
    })
}

/// Video-Editor mit einem ungespeicherten Zensurfeld.
fn dirty_video(app: &AppHandle) -> Result<(CaptureItem, WebviewWindow)> {
    let k = knips();
    let path = paths::temp_dir().join(format!("quelle-{}.mp4", uuid::Uuid::new_v4()));
    test_video(&path, (1280, 720), 60)?;
    let item = k.store.add_video(&path, 1.0)?;
    crate::commands::open_item(app, item.id, None);
    let window = app.get_webview_window(&format!("video-{}", item.id)).context("kein Video-Editor")?;
    if !wait_js(&window, "(document.querySelector('video')?.readyState ?? 0) >= 2 ? 'da' : ''", "da", 20) {
        bail!("Video-Editor lädt nicht");
    }
    std::thread::sleep(Duration::from_millis(500));
    drag_on(&window, "video", (0.3, 0.3), (0.6, 0.6))?;
    if !wait_js(&window, "document.querySelector('.vid-selbar strong') ? 'geändert' : ''", "geändert", 5) {
        bail!("Zensurfeld nicht gezeichnet");
    }
    Ok((item, window))
}

/// Knopf in der Rückfrage des Video-Editors drücken.
fn answer(window: &WebviewWindow, button: &str) -> Result<()> {
    let js = format!("(() => {{ const b = [...document.querySelectorAll('.vid-modal button')].find(b => b.textContent === '{button}'); b?.click(); return b ? 'ok' : 'fehlt' }})()");
    match probe(window, &js, Duration::from_secs(3))?.as_str() {
        "ok" => Ok(()),
        other => bail!("Knopf „{button}“: {other}"),
    }
}

const ASKING: &str = "document.querySelector('.vid-modal') ? 'fragt' : ''";

pub(crate) fn is_open(app: &AppHandle, window: &WebviewWindow) -> bool {
    app.get_webview_window(window.label()).is_some()
}

/// Bildschirmaufnahme eines kleinen Bereichs, die gerade läuft.
fn running_recording() -> Result<()> {
    recording_of(IRect::new(60, 60, 400, 300))
}

pub(crate) fn recording_of(rect: IRect) -> Result<()> {
    recording_on(&monitors::primary(), rect)
}

/// Aufnahme eines Bereichs (monitor-lokal) beginnen, 1,5 s lang mit bewegter Maus.
pub(crate) fn recording_on(monitor: &Monitor, rect: IRect) -> Result<()> {
    let k = knips();
    k.settings.update(|s| {
        s.recording_countdown = false;
        s.recording_microphone = false;
    });
    k.recording.begin(monitor.clone(), rect, CaptureSource::Link);
    if !eventually(15, || k.recording.is_recording()) {
        bail!("Aufnahme startet nicht: {:?}", alerts());
    }
    let area = monitor.rect;
    for i in 0..60 {
        testinput::move_to(area.x + 80 + i * 5, area.y + 100 + i * 2);
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

/// Neuestes Video in der Ablage, wenn es eines ist, das vor dem Aufruf noch nicht da war.
pub(crate) fn new_video(known: &HashSet<Id>) -> Option<(CaptureItem, f64)> {
    let item = knips().store.items().into_iter().find(|i| i.kind == CaptureKind::Video && !known.contains(&i.id))?;
    let info = media::probe(&file(&item)).ok()?;
    Some((item, info.duration))
}

pub(crate) fn known() -> HashSet<Id> {
    knips().store.items().iter().map(|i| i.id).collect()
}

pub fn quit(app: &AppHandle, out: &Path) -> Result<()> {
    let k = knips();
    *TEST_LEFT.lock() = Some(0);
    *TEST_ALERTS.lock() = Some(vec![]);
    k.settings.update(|s| s.show_quick_access = false);
    let mut check = Checks::default();
    let quits = |secs: u64| {
        let before = left();
        let t = Instant::now();
        crate::quit::request(app);
        (eventually(secs, || left() > before), t.elapsed())
    };

    println!("Beenden:");
    let (gone, time) = quits(5);
    check.ok("nichts offen: sofort", gone && time < Duration::from_secs(2), format!("{time:.1?}"));

    let (item, window) = dirty_image(app)?;
    let (gone, time) = quits(15);
    check.ok("Bild-Editor: Zensur gespeichert, Fenster zu, dann beendet", gone && !is_open(app, &window) && bar_saved(&item), format!("{time:.1?}"));

    let (item, window) = dirty_video(app)?;
    crate::quit::request(app);
    let before = left();
    check.ok("Video-Editor fragt nach", wait_js(&window, ASKING, "fragt", 8) && k.quit.active() && left() == before, "");
    crate::selftest::shoot(app, window.label(), out, "beenden-rueckfrage-video.png")?;
    k.coordinator.perform(knips_core::settings::HotkeyAction::CaptureFullscreen);
    std::thread::sleep(Duration::from_millis(600));
    check.ok("währenddessen beginnt keine Aufnahme", k.store.items().iter().all(|i| i.id == item.id || i.kind == CaptureKind::Image) && !k.store.writing(), "");
    answer(&window, "Abbrechen")?;
    check.ok("„Abbrechen“: Knips läuft weiter, Editor bleibt", eventually(3, || !k.quit.active()) && is_open(app, &window) && left() == before, "");
    crate::quit::request(app);
    wait_js(&window, ASKING, "fragt", 8);
    let size = std::fs::metadata(file(&item))?.len();
    answer(&window, "Speichern")?;
    let gone = eventually(60, || left() > before);
    let document = k.store.load_video_document(item.id);
    check.ok("„Speichern“: Video geschrieben, dann beendet", gone && !is_open(app, &window) && document.redactions.len() == 1 && std::fs::metadata(file(&item))?.len() != size, format!("{} Felder", document.redactions.len()));

    let (_, window) = dirty_video(app)?;
    let before = left();
    crate::quit::request(app);
    wait_js(&window, ASKING, "fragt", 8);
    answer(&window, "Verwerfen")?;
    check.ok("„Verwerfen“: beendet", eventually(10, || left() > before) && !is_open(app, &window), "");

    let before = known();
    running_recording()?;
    let (gone, time) = quits(30);
    let video = new_video(&before);
    check.ok("laufende Aufnahme: gespeichert, dann beendet", gone && video.as_ref().is_some_and(|(_, d)| *d > 0.8), format!("{time:.1?}, {:?} s", video.map(|(_, d)| d)));

    let before = known();
    k.scroll.begin(monitors::primary(), IRect::new(100, 100, 500, 400), CaptureSource::Link);
    let started = eventually(10, || k.scroll.state().sections > 0);
    let (gone, _) = quits(20);
    let scrolled = k.store.items().into_iter().find(|i| !before.contains(&i.id));
    check.ok("Scroll-Screenshot: gespeichert, dann beendet", started && gone && scrolled.is_some_and(|i| file(&i).is_file()), "");

    save_fails(app, &mut check)?;

    println!("Windows fährt herunter:");
    let (allowed, time) = session::test::query()?;
    check.ok("nichts offen: sofort einverstanden", allowed && time < Duration::from_secs(1) && session::test::reason().is_none(), format!("{time:.1?}"));
    let (item, window) = dirty_image(app)?;
    let (allowed, time) = session::test::query()?;
    check.ok("Bild-Editor: gespeichert, bevor Windows die Antwort bekommt", allowed && time < Duration::from_secs(5) && !is_open(app, &window) && bar_saved(&item), format!("{time:.1?}"));
    let before = known();
    running_recording()?;
    let (allowed, time) = session::test::query()?;
    let video = new_video(&before);
    check.ok("laufende Aufnahme: gespeichert", allowed && time < Duration::from_secs(5) && video.as_ref().is_some_and(|(_, d)| *d > 0.8), format!("{time:.1?}, {:?} s", video.map(|(_, d)| d)));
    let (_, window) = dirty_video(app)?;
    let (allowed, time) = session::test::query()?;
    let reason = session::test::reason().unwrap_or_default();
    check.ok("ungespeichertes Video: hält auf, mit Grund, und fragt", !allowed && time < Duration::from_secs(5) && reason.contains("Video-Editor") && wait_js(&window, ASKING, "fragt", 5), format!("{time:.1?}: {reason}"));
    answer(&window, "Verwerfen")?;
    eventually(5, || !is_open(app, &window));
    let (allowed, _) = session::test::query()?;
    check.ok("danach geht es, der Grund ist weg", allowed && session::test::reason().is_none(), "");

    println!("Unterbrochene Aufnahmen:");
    // Windows beendet Knips mitten in der Aufnahme: Die Datei wird abgeschlossen und bleibt im Temp-Ordner …
    let before = known();
    running_recording()?;
    crate::quit::last_moment();
    let files = crate::recording::interrupted();
    k.recording.teardown();
    let whole = files.len() == 1 && media::probe(&files[0]).is_ok_and(|i| i.duration > 0.8);
    check.ok("im letzten Moment abgeschlossen", whole && new_video(&before).is_none(), format!("{files:?}"));
    // … und der nächste Start legt sie ab. Unlesbares fällt weg.
    let broken = paths::temp_dir().join("aufnahme-kaputt.mp4");
    std::fs::write(&broken, vec![7u8; 5000])?;
    let rescued = crate::recording::rescue_interrupted(crate::recording::interrupted());
    let video = new_video(&before);
    check.ok("der nächste Start legt sie ab", rescued == 1 && video.is_some_and(|(_, d)| d > 0.8) && crate::recording::interrupted().is_empty() && !broken.exists(), format!("{rescued} gerettet"));

    println!("Platte fast voll:");
    alerts();
    TEST_FREE_SPACE.store(100 * 1024 * 1024, Ordering::SeqCst);
    k.recording.begin(monitors::primary(), IRect::new(60, 60, 400, 300), CaptureSource::Link);
    let refused = !k.recording.is_busy();
    TEST_FREE_SPACE.store(0, Ordering::SeqCst);
    let said = alerts();
    check.ok("vorher: Aufnahme beginnt nicht, mit Meldung", refused && said.len() == 1 && said[0].starts_with("Zu wenig Speicherplatz"), format!("{said:?}"));
    let before = known();
    running_recording()?;
    TEST_FREE_SPACE.store(100 * 1024 * 1024, Ordering::SeqCst);
    let ended = eventually(10, || !k.recording.is_busy() && new_video(&before).is_some());
    TEST_FREE_SPACE.store(0, Ordering::SeqCst);
    let said = alerted();
    let video = new_video(&before);
    check.ok("währenddessen: endet von selbst, das Video ist gespeichert, mit Meldung", ended && video.is_some_and(|(_, d)| d > 0.8) && said.iter().any(|s| s.starts_with("Aufnahme vorzeitig beendet")), format!("{said:?}"));

    println!("Kleine Bereiche:");
    let busy = k.recording.is_busy();
    k.recording.begin(monitors::primary(), IRect::new(60, 60, 8, 300), CaptureSource::Link);
    k.recording.begin(monitors::primary(), IRect::new(0, 60, 1000, 11), CaptureSource::Link);
    check.ok("zu klein oder zu schmal: keine Aufnahme", !busy && !k.recording.is_busy(), "");
    // Eine einzelne Zeile: kleiner, als der Encoder annimmt; wird im Video größer.
    let before = known();
    recording_of(IRect::new(60, 60, 400, 20))?;
    k.recording.stop(true);
    eventually(15, || new_video(&before).is_some());
    let info = new_video(&before).and_then(|(item, _)| Some((media::probe(&file(&item)).ok()?, item.scale)));
    let good = info.as_ref().is_some_and(|(i, scale)| (i.width, i.height) == (960, 48) && i.duration > 0.8 && *scale == 2.4);
    check.ok("400×20: aufgenommen, im Video 960×48", good, format!("{:?}", info.map(|(i, s)| (i.width, i.height, i.duration, s))));
    check.done()
}

/// Lässt sich die Datei nicht ersetzen, bleibt Knips offen — sonst wäre die Zensur weg und die Meldung auch.
#[cfg(windows)]
fn save_fails(app: &AppHandle, check: &mut Checks) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let k = knips();
    let (item, window) = dirty_image(app)?;
    alerts();
    let held = std::fs::File::options().read(true).share_mode(1).open(file(&item))?;
    let before = left();
    crate::quit::request(app);
    let stays = eventually(15, || !k.quit.active());
    let said = alerted();
    check.ok("Datei festgehalten: Meldung, Editor und Knips bleiben offen", stays && left() == before && is_open(app, &window) && said.iter().any(|s| s.starts_with("Nicht gespeichert")), format!("{said:?}"));
    drop(held);
    std::thread::sleep(Duration::from_millis(300));
    crate::quit::request(app);
    check.ok("danach gespeichert und beendet", eventually(15, || left() > before) && !is_open(app, &window) && bar_saved(&item), "");
    Ok(())
}

#[cfg(not(windows))]
fn save_fails(_: &AppHandle, _: &mut Checks) -> Result<()> {
    Ok(())
}
