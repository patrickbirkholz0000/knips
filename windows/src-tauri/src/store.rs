//! Aufnahmen verwalten (`CaptureStore.swift`). Sichtbare Datei im Ablageordner = immer die
//! gerenderte (zensierte) Fassung; Original, Bearbeitungsstand und Vorschaubild liegen in
//! `<items>\<id>\`. Kodieren und Schreiben laufen im Hintergrund, je Aufnahme in Reihe.
//! Schreibfehler bleiben nicht stumm: Der Editor wartet auf das Ergebnis (`Written`), alles andere
//! meldet `set_on_error`. Originale verfallen nach der eingestellten Frist (`expire`, beim Start und
//! regelmäßig).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use knips_core::imageops;
use knips_core::model::{CaptureItem, CaptureKind, Id, ImageDocument, ImageFormat, VideoDocument};
use knips_core::RgbaImage;
use parking_lot::{Condvar, Mutex};
use uuid::Uuid;

use crate::paths;
use crate::promise::{output_promise, ImagePromise};
use crate::settings::SettingsStore;

#[derive(Default)]
struct DoneState {
    finished: bool,
    error: Option<String>,
}

/// Ende eines Schreibvorgangs — `wait` blockiert, bis er fertig ist, und liefert einen Fehler beim
/// Schreiben der sichtbaren Datei.
#[derive(Clone, Default)]
struct Done(Arc<(Mutex<DoneState>, Condvar)>);

impl Done {
    fn finish(&self, error: Option<String>) {
        let (lock, cv) = &*self.0;
        let mut s = lock.lock();
        s.finished = true;
        s.error = error;
        cv.notify_all();
    }
    fn wait(&self) -> Result<(), String> {
        let (lock, cv) = &*self.0;
        let mut s = lock.lock();
        while !s.finished {
            cv.wait(&mut s);
        }
        s.error.clone().map_or(Ok(()), Err)
    }
}

/// Ergebnis eines Speicherns im Hintergrund (`save_image`).
pub struct Written(Done);

impl Written {
    /// Wartet, bis die Datei im Ablageordner geschrieben ist. `Err`: Sie ist es nicht — sie zeigt
    /// noch den alten Stand.
    pub fn wait(&self) -> Result<(), String> {
        self.0.wait()
    }
}

#[derive(Default)]
struct Inner {
    items: Vec<CaptureItem>,
    /// Letzter Schreibvorgang je Aufnahme; der nächste wartet darauf.
    writes: HashMap<Id, Done>,
    pending: HashMap<Id, usize>,
    /// Zuletzt aufgenommene Originale im Speicher — der Editor öffnet sie ohne Umweg über die Platte.
    memory: VecDeque<(Id, Arc<RgbaImage>)>,
    memory_until: Option<Instant>,
    /// Dateinamen, die vergeben, aber noch nicht geschrieben sind.
    reserved: HashSet<PathBuf>,
}

pub struct Store {
    settings: Arc<SettingsStore>,
    inner: Mutex<Inner>,
    on_change: Mutex<Option<Box<dyn Fn(Vec<CaptureItem>) + Send + Sync>>>,
    on_error: Mutex<Option<Box<dyn Fn(&str, String) + Send + Sync>>>,
}

impl Store {
    pub fn new(settings: Arc<SettingsStore>) -> Self {
        paths::ensure(&paths::items_dir());
        let store = Self { settings, inner: Mutex::new(Inner::default()), on_change: Mutex::new(None), on_error: Mutex::new(None) };
        store.load();
        store
    }

    /// Wird nach jeder Änderung der Liste aufgerufen (App sendet `items-changed`).
    pub fn set_on_change(&self, f: impl Fn(Vec<CaptureItem>) + Send + Sync + 'static) {
        *self.on_change.lock() = Some(Box::new(f));
    }

    /// Fehler, auf die niemand wartet (Speichern nach der Aufnahme, Papierkorb): App zeigt sie an.
    pub fn set_on_error(&self, f: impl Fn(&str, String) + Send + Sync + 'static) {
        *self.on_error.lock() = Some(Box::new(f));
    }

    fn report(&self, title: &str, message: String) {
        log::error!("{message}");
        if let Some(f) = self.on_error.lock().as_ref() {
            f(title, message);
        }
    }

    fn changed(&self) {
        let items = self.items();
        if let Some(f) = self.on_change.lock().as_ref() {
            f(items);
        }
    }

    pub fn items(&self) -> Vec<CaptureItem> {
        self.inner.lock().items.clone()
    }

    pub fn item(&self, id: Id) -> Option<CaptureItem> {
        self.inner.lock().items.iter().find(|i| i.id == id).cloned()
    }

    pub fn directory(&self, id: Id) -> PathBuf {
        paths::items_dir().join(id.to_string())
    }
    pub fn original_path(&self, item: &CaptureItem) -> PathBuf {
        let name = match item.kind {
            CaptureKind::Image => "original.png",
            CaptureKind::Gif => "original.gif",
            CaptureKind::Video => "original.mp4",
        };
        self.directory(item.id).join(name)
    }
    pub fn document_path(&self, id: Id) -> PathBuf {
        self.directory(id).join("document.json")
    }
    pub fn thumbnail_path(&self, id: Id) -> PathBuf {
        self.directory(id).join("thumb.png")
    }
    fn meta_path(&self, id: Id) -> PathBuf {
        self.directory(id).join("item.json")
    }

    // ------------------------------------------------------------ Anlegen

    /// Legt den Eintrag sofort an; Kodieren und Schreiben laufen im Hintergrund. Das Original bleibt
    /// in voller Auflösung, die Datei im Ablageordner kommt aus `output` (ggf. verkleinert).
    pub fn add_image(self: &Arc<Self>, image: RgbaImage, scale: f64, output: Option<ImagePromise>, name: Option<String>) -> Result<CaptureItem> {
        let settings = self.settings.get();
        let image = Arc::new(image);
        let promise = output.unwrap_or_else(|| {
            let src = image.clone();
            output_promise(&settings, scale, settings.image_format, move || Some(src.as_ref().clone()))
        });
        let factor = settings.output_factor(scale, promise.format);
        let base = name.unwrap_or_else(|| format!("Knips {}", knips_core::format::file_date_now()));
        let output_path = self.unique_output_path(&base, promise.format.extension())?;
        let id = Uuid::new_v4();
        let item = CaptureItem {
            id,
            kind: CaptureKind::Image,
            created_at: chrono::Utc::now().timestamp_millis(),
            file_path: output_path.to_string_lossy().into_owned(),
            pixel_width: ((image.width() as f64) * factor).round() as u32,
            pixel_height: ((image.height() as f64) * factor).round() as u32,
            scale,
            duration: None,
            revision: 1,
            output_scale: Some(scale * factor),
        };
        paths::ensure(&self.directory(id));
        // Vorschaubild sofort (wenige ms) — die Karte zeigt es direkt.
        write_thumbnail(&image, &self.thumbnail_path(id));
        self.persist(&item);
        {
            let mut inner = self.inner.lock();
            inner.items.insert(0, item.clone());
            remember(&mut inner, id, image.clone());
        }
        // Original verlustfrei in voller Auflösung; bei gleicher Ausgabe dieselben Daten wiederverwenden. Nie die
        // Ausgabe „Automatisch“: Sie reduziert die Farben oder verkleinert.
        let same = factor >= 0.999 && promise.format == ImageFormat::Png && !promise.adaptive;
        let original = if same { promise.clone() } else { ImagePromise::of(image.as_ref().clone(), ImageFormat::Png) };
        let original_path = self.original_path(&item);
        let done = self.begin_write(id);
        let this = self.clone();
        std::thread::spawn(move || {
            let mut errors = vec![];
            match original.data() {
                Some(data) => {
                    if let Err(err) = write_atomic(&original_path, &data) {
                        errors.push(err);
                    }
                }
                None => errors.push("Das Original konnte nicht kodiert werden.".into()),
            }
            let output_error = match promise.data() {
                Some(data) => write_atomic(&output_path, &data).err(),
                None => Some(format!("„{}“ konnte nicht kodiert werden.", display_name(&output_path))),
            };
            errors.extend(output_error.clone());
            this.inner.lock().reserved.remove(&output_path);
            this.settle_output(id, &promise);
            this.end_write(id, &done, output_error);
            if !errors.is_empty() {
                this.report("Aufnahme nicht gespeichert", format!("Die Aufnahme wurde nicht vollständig gespeichert.\n\n{}", errors.join("\n")));
            }
        });
        self.changed();
        Ok(item)
    }

    pub fn add_video(&self, temp: &Path, scale: f64) -> Result<CaptureItem> {
        let info = knips_platform::media::probe(temp)?;
        let output = self.unique_output_path(&format!("Knips Aufnahme {}", knips_core::format::file_date_now()), "mp4")?;
        let mut item = CaptureItem {
            id: Uuid::new_v4(),
            kind: CaptureKind::Video,
            created_at: chrono::Utc::now().timestamp_millis(),
            file_path: output.to_string_lossy().into_owned(),
            pixel_width: info.width,
            pixel_height: info.height,
            scale,
            duration: Some(info.duration),
            revision: 0,
            output_scale: None,
        };
        paths::ensure(&self.directory(item.id));
        let original = self.original_path(&item);
        let placed = move_file(temp, &original).and_then(|_| link_or_copy(&original, &output));
        // Die Datei liegt jetzt da (oder gar nicht): Der Name muss nicht länger reserviert bleiben.
        self.inner.lock().reserved.remove(&output);
        placed?;
        match knips_platform::media::thumbnail(&output, 640) {
            Ok(thumb) => write_thumbnail(&thumb, &self.thumbnail_path(item.id)),
            Err(err) => log::warn!("Video-Vorschaubild fehlgeschlagen: {err:#}"),
        }
        item.revision = 1;
        self.persist(&item);
        self.inner.lock().items.insert(0, item.clone());
        self.changed();
        Ok(item)
    }

    pub fn add_gif(&self, path: &Path, size: (u32, u32), duration: f64) -> CaptureItem {
        let item = CaptureItem {
            id: Uuid::new_v4(),
            kind: CaptureKind::Gif,
            created_at: chrono::Utc::now().timestamp_millis(),
            file_path: path.to_string_lossy().into_owned(),
            pixel_width: size.0,
            pixel_height: size.1,
            scale: 1.0,
            duration: Some(duration),
            revision: 1,
            output_scale: None,
        };
        paths::ensure(&self.directory(item.id));
        if let Ok(first) = imageops::load(path) {
            write_thumbnail(&first, &self.thumbnail_path(item.id));
        }
        self.persist(&item);
        self.inner.lock().items.insert(0, item.clone());
        self.changed();
        item
    }

    pub fn import_image(self: &Arc<Self>, path: &Path) -> Result<CaptureItem> {
        let image = imageops::load(path).context("Die Datei konnte nicht gelesen werden.")?;
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Bild".into());
        self.add_image(image, 1.0, None, Some(format!("{stem} bearbeitet")))
    }

    // ------------------------------------------------------------ Schreiben

    fn begin_write(&self, id: Id) -> (Option<Done>, Done) {
        let mut inner = self.inner.lock();
        let done = Done::default();
        let previous = inner.writes.insert(id, done.clone());
        *inner.pending.entry(id).or_default() += 1;
        (previous, done)
    }

    fn end_write(&self, id: Id, (_, done): &(Option<Done>, Done), error: Option<String>) {
        done.finish(error);
        let mut inner = self.inner.lock();
        if let Some(n) = inner.pending.get_mut(&id) {
            *n -= 1;
            if *n == 0 {
                inner.pending.remove(&id);
            }
        }
    }

    /// Schreibt Knips gerade noch etwas (Aufnahme, Editor, Löschen)?
    pub fn writing(&self) -> bool {
        !self.inner.lock().pending.is_empty()
    }

    /// Wartet, bis alle Schreibvorgänge dieser Aufnahme auf der Platte sind.
    pub fn wait_until_written(&self, id: Id) {
        let last = self.inner.lock().writes.get(&id).cloned();
        if let Some(done) = last {
            let _ = done.wait();
        }
    }

    pub fn memory_image(&self, id: Id) -> Option<Arc<RgbaImage>> {
        let mut inner = self.inner.lock();
        // Nach einer Minute zählt der Zeitvorteil nicht mehr — dann lädt der Editor von der Platte.
        if inner.memory_until.is_some_and(|t| Instant::now() > t) {
            inner.memory.clear();
            inner.memory_until = None;
        }
        inner.memory.iter().find(|(i, _)| *i == id).map(|(_, img)| img.clone())
    }

    /// Original laden: aus dem Speicher, sonst von der Platte (wartet auf laufende Schreibvorgänge).
    pub fn load_original(&self, item: &CaptureItem) -> Result<Arc<RgbaImage>> {
        if let Some(img) = self.memory_image(item.id) {
            return Ok(img);
        }
        self.wait_until_written(item.id);
        imageops::load(&self.original_path(item))
            .or_else(|_| imageops::load(Path::new(&item.file_path)))
            .map(Arc::new)
            .map_err(|_| anyhow!("Das Original zu „{}“ ist nicht mehr vorhanden.", item.title()))
    }

    pub fn load_image_document(&self, id: Id) -> ImageDocument {
        std::fs::read(self.document_path(id)).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn load_video_document(&self, id: Id) -> VideoDocument {
        std::fs::read(self.document_path(id)).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    /// Schreibt die gerenderte Fassung in den Ablageordner und merkt sich den Bearbeitungsstand.
    /// Kehrt sofort zurück; geschrieben wird im Hintergrund, in Reihe nach früheren Schreibvorgängen.
    /// `Written::wait` liefert, ob die sichtbare Datei wirklich ersetzt wurde.
    pub fn save_image(self: &Arc<Self>, promise: ImagePromise, document: &ImageDocument, item: &CaptureItem, size: (u32, u32), output_scale: f64) -> (CaptureItem, Written) {
        let updated = self
            .bump(item.id, |i| {
                i.pixel_width = size.0;
                i.pixel_height = size.1;
                i.output_scale = Some(output_scale);
            })
            .unwrap_or_else(|| item.clone());
        let id = item.id;
        let doc = serde_json::to_vec(document).ok();
        let doc_path = self.document_path(id);
        let output = PathBuf::from(&item.file_path);
        let thumb_path = self.thumbnail_path(id);
        let handles = self.begin_write(id);
        let written = Written(handles.1.clone());
        let this = self.clone();
        std::thread::spawn(move || {
            if let Some(prev) = &handles.0 {
                let _ = prev.wait();
            }
            // Bearbeitungsstand: Fehlt er, lässt sich die Zensur nur nicht mehr aufheben — Protokoll genügt.
            if let Some(doc) = doc {
                if let Err(err) = write_atomic(&doc_path, &doc) {
                    log::error!("Bearbeitungsstand nicht gespeichert: {err}");
                }
            }
            // Die sichtbare Datei ist, was zählt: Schlägt sie fehl, zeigt sie noch den alten Stand.
            let error = match promise.data() {
                Some(data) => write_atomic(&output, &data).err(),
                None => Some(format!("„{}“ konnte nicht kodiert werden.", display_name(&output))),
            };
            this.settle_output(id, &promise);
            if error.is_none() {
                if let Some(rendered) = promise.image() {
                    write_thumbnail(&rendered, &thumb_path);
                    // Neues Vorschaubild → Oberfläche neu laden lassen.
                    this.bump(id, |_| {});
                    this.changed();
                }
            }
            this.end_write(id, &handles, error);
        });
        self.changed();
        (updated, written)
    }

    /// Video speichern: exportierte Fassung (oder wieder das Original) in den Ablageordner.
    pub fn save_video(&self, exported: Option<&Path>, document: &VideoDocument, item: &CaptureItem) -> Result<CaptureItem> {
        let file = PathBuf::from(&item.file_path);
        // Erst daneben, dann in einem Schritt ersetzen: Geht etwas schief (Platte voll, Video in einem anderen
        // Programm offen), bleibt die bisherige Datei, wie sie war.
        let part = file.with_extension("mp4.tmp");
        let placed = match exported {
            Some(src) => move_file(src, &part),
            // Keine Änderungen: Ablage wieder auf das Original zeigen lassen.
            None => link_or_copy(&self.original_path(item), &part),
        };
        if let Err(err) = placed.and_then(|_| Ok(std::fs::rename(&part, &file)?)) {
            let _ = std::fs::remove_file(&part);
            bail!("„{}“ konnte nicht ersetzt werden: {err}", display_name(&file));
        }
        // Erst jetzt gilt der Stand als gespeichert. Stünde er schon vorher da, hielte der Editor das Video nach
        // einem Fehler beim nächsten Öffnen für zensiert.
        write_atomic(&self.document_path(item.id), &serde_json::to_vec(document)?).map_err(|e| anyhow!(e))?;
        let duration = knips_platform::media::probe(&file).ok().map(|i| i.duration);
        if let Ok(thumb) = knips_platform::media::thumbnail(&file, 640) {
            write_thumbnail(&thumb, &self.thumbnail_path(item.id));
        }
        let updated = self
            .bump(item.id, |i| {
                if duration.is_some() {
                    i.duration = duration;
                }
            })
            .unwrap_or_else(|| item.clone());
        self.changed();
        Ok(updated)
    }

    /// Landet die Datei im Ablageordner beim Löschen im Papierkorb? Nein auf Netzlaufwerken,
    /// Wechseldatenträgern und Laufwerken ohne Papierkorb — dann vorher fragen (`delete_permanently`).
    pub fn can_trash(&self, item: &CaptureItem) -> bool {
        let file = Path::new(&item.file_path);
        !file.exists() || knips_platform::shell::can_trash(file)
    }

    /// Löschen: Datei im Ablageordner in den Papierkorb, Original + Bearbeitungsstand + Vorschaubilder weg.
    /// Klappt der Papierkorb nicht, bleibt die Datei liegen (nie stillschweigend endgültig löschen).
    pub fn delete(self: &Arc<Self>, item: &CaptureItem) {
        self.remove(item, false);
    }

    /// Wie `delete`, aber die Datei im Ablageordner endgültig — nur nach Rückfrage.
    pub fn delete_permanently(self: &Arc<Self>, item: &CaptureItem) {
        self.remove(item, true);
    }

    fn remove(self: &Arc<Self>, item: &CaptureItem, permanently: bool) {
        let pending = {
            let mut inner = self.inner.lock();
            inner.items.retain(|i| i.id != item.id);
            inner.memory.retain(|(i, _)| *i != item.id);
            inner.writes.remove(&item.id)
        };
        let dir = self.directory(item.id);
        let file = PathBuf::from(&item.file_path);
        let id = item.id.to_string();
        let this = self.clone();
        // Erst nach dem letzten Schreibvorgang löschen, sonst legt er die Datei wieder an.
        std::thread::spawn(move || {
            if let Some(done) = pending {
                let _ = done.wait();
            }
            if file.exists() {
                let result = if permanently { std::fs::remove_file(&file).map_err(anyhow::Error::from) } else { knips_platform::shell::trash(&file) };
                if let Err(err) = result {
                    this.report("Nicht gelöscht", format!("„{}“ konnte nicht gelöscht werden und liegt weiter im Ablageordner.\n\n{err:#}", display_name(&file)));
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
            paths::remove_video_thumbs(&id, &[]);
        });
        self.changed();
    }

    /// Platzbedarf der Originale in Bytes.
    pub fn storage_size(&self) -> u64 {
        fn walk(p: &Path) -> u64 {
            let Ok(entries) = std::fs::read_dir(p) else { return 0 };
            entries
                .flatten()
                .map(|e| match e.metadata() {
                    Ok(m) if m.is_dir() => walk(&e.path()),
                    Ok(m) => m.len(),
                    Err(_) => 0,
                })
                .sum()
        }
        walk(&paths::items_dir())
    }

    /// Entfernt alle Originale (Bearbeitung danach nicht mehr umkehrbar) und die Vorschaubilder des
    /// Video-Editors. Dateien im Ablageordner bleiben.
    pub fn purge_originals(&self) {
        let _ = std::fs::remove_dir_all(paths::items_dir());
        let _ = std::fs::remove_dir_all(paths::video_thumbs_dir());
        paths::ensure(&paths::items_dir());
        {
            let mut inner = self.inner.lock();
            inner.items.clear();
            inner.memory.clear();
        }
        self.changed();
    }

    // ------------------------------------------------------------ Intern

    /// Ändert eine Aufnahme und erhöht die Revision (Vorschaubilder laden dadurch neu).
    /// `None`, wenn sie inzwischen gelöscht wurde.
    pub fn bump(&self, id: Id, change: impl FnOnce(&mut CaptureItem)) -> Option<CaptureItem> {
        let updated = {
            let mut inner = self.inner.lock();
            let item = inner.items.iter_mut().find(|i| i.id == id)?;
            change(item);
            item.revision += 1;
            item.clone()
        };
        self.persist(&updated);
        Some(updated)
    }

    /// Ausgabe „Automatisch“: Ob die Datei die volle Auflösung hat (256 Farben) oder verkleinert wurde, steht erst
    /// nach dem Kodieren fest. Weicht sie von der Annahme ab, die Maße des Eintrags nachziehen.
    fn settle_output(&self, id: Id, promise: &ImagePromise) {
        if !promise.adaptive {
            return;
        }
        let Some(image) = promise.image() else { return };
        let (w, h) = image.dimensions();
        let differs = self.item(id).is_some_and(|i| i.pixel_width != w || i.pixel_height != h);
        if differs {
            self.bump(id, |i| {
                // Pixel pro Punkt der Datei: im selben Verhältnis kleiner wie die Breite.
                if let (Some(scale), true) = (i.output_scale, i.pixel_width > 0) {
                    i.output_scale = Some(scale * w as f64 / i.pixel_width as f64);
                }
                i.pixel_width = w;
                i.pixel_height = h;
            });
            self.changed();
        }
    }

    fn persist(&self, item: &CaptureItem) {
        if let Ok(data) = serde_json::to_vec(item) {
            if let Err(err) = write_atomic(&self.meta_path(item.id), &data) {
                log::error!("{err}");
            }
        }
    }

    /// Älteste noch gültige Aufnahmezeit (ms); `i64::MIN`, wenn nichts verfällt.
    fn cutoff(&self) -> i64 {
        let days = self.settings.get().retention_days;
        if days > 0 {
            chrono::Utc::now().timestamp_millis() - days as i64 * 86_400_000
        } else {
            i64::MIN
        }
    }

    /// Originale + Bearbeitungsstand (und Vorschaubilder) abgelaufener Aufnahmen entfernen — läuft beim
    /// Start und regelmäßig (`app::setup`), nicht nur beim Start. `keep`: gerade geöffnete Aufnahmen.
    /// Dateien im Ablageordner bleiben. Liefert die Zahl der entfernten Aufnahmen.
    pub fn expire(&self, keep: &HashSet<Id>) -> usize {
        let cutoff = self.cutoff();
        let expired: Vec<Id> = {
            let mut inner = self.inner.lock();
            let busy: HashSet<Id> = inner.pending.keys().copied().collect();
            let ids: Vec<Id> =
                inner.items.iter().filter(|i| i.created_at < cutoff && !keep.contains(&i.id) && !busy.contains(&i.id)).map(|i| i.id).collect();
            inner.items.retain(|i| !ids.contains(&i.id));
            inner.memory.retain(|(i, _)| !ids.contains(i));
            for id in &ids {
                inner.writes.remove(id);
            }
            ids
        };
        for id in &expired {
            let _ = std::fs::remove_dir_all(self.directory(*id));
            paths::remove_video_thumbs(&id.to_string(), &[]);
        }
        if !expired.is_empty() {
            log::info!("{} abgelaufene Originale entfernt", expired.len());
            self.changed();
        }
        expired.len()
    }

    fn load(&self) {
        let Ok(dirs) = std::fs::read_dir(paths::items_dir()) else { return };
        // Originale + Bearbeitungsstand verfallen nach der eingestellten Frist; die Dateien im Ablageordner bleiben.
        let cutoff = self.cutoff();
        let mut loaded = vec![];
        for dir in dirs.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            let item: Option<CaptureItem> =
                std::fs::read(dir.join("item.json")).ok().and_then(|d| serde_json::from_slice(&d).ok());
            match item {
                Some(item) if item.created_at >= cutoff => loaded.push(item),
                _ => {
                    let _ = std::fs::remove_dir_all(&dir);
                }
            }
        }
        loaded.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        self.inner.lock().items = loaded;
    }

    /// Freier Dateiname im Ablageordner — und sofort reserviert, unter derselben Sperre: Zwei Aufnahmen in derselben
    /// Sekunde (zwei Threads) bekämen sonst denselben Namen, und die zweite überschriebe die erste. Wer den Namen
    /// holt, gibt ihn wieder frei, sobald die Datei liegt (`reserved.remove`).
    fn unique_output_path(&self, base: &str, ext: &str) -> Result<PathBuf> {
        let folder = self.settings.save_folder();
        std::fs::create_dir_all(&folder).with_context(|| format!("Ablageordner {} nicht beschreibbar", folder.display()))?;
        let mut inner = self.inner.lock();
        let mut path = folder.join(format!("{base}.{ext}"));
        let mut n = 2;
        while path.exists() || inner.reserved.contains(&path) {
            path = folder.join(format!("{base} ({n}).{ext}"));
            n += 1;
        }
        inner.reserved.insert(path.clone());
        Ok(path)
    }
}

/// Ein 4K-Original belegt ~33 MB — höchstens 4 im Speicher, eine Minute lang.
fn remember(inner: &mut Inner, id: Id, image: Arc<RgbaImage>) {
    inner.memory.retain(|(i, _)| *i != id);
    inner.memory.push_front((id, image));
    inner.memory.truncate(4);
    inner.memory_until = Some(Instant::now() + Duration::from_secs(60));
}

fn display_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// Erst in eine Zwischendatei, dann ersetzen. Fehlermeldung mit Dateiname, Ordner und Grund (z. B.
/// „wird von einem anderen Prozess verwendet“ — die alte Datei bleibt dann unverändert).
fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")));
    let result = std::fs::write(&tmp, data).and_then(|_| std::fs::rename(&tmp, path));
    result.map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        let folder = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        format!("„{}“ konnte nicht geschrieben werden (Ordner {folder}): {err}", display_name(path))
    })
}

pub fn write_thumbnail(image: &RgbaImage, path: &Path) {
    let thumb = imageops::downscale(image, 640);
    match imageops::encode(&thumb, ImageFormat::Png) {
        Ok(data) => {
            if let Err(err) = write_atomic(path, &data) {
                log::error!("Vorschaubild: {err}");
            }
        }
        Err(err) => log::error!("Vorschaubild fehlgeschlagen: {err:#}"),
    }
}

fn move_file(src: &Path, dst: &Path) -> Result<()> {
    if std::fs::rename(src, dst).is_err() {
        std::fs::copy(src, dst)?;
        let _ = std::fs::remove_file(src);
    }
    Ok(())
}

/// Hardlink spart bei Videos den doppelten Platz; beim Speichern wird die Ablage ersetzt,
/// das Original bleibt dadurch unberührt.
fn link_or_copy(src: &Path, dst: &Path) -> Result<()> {
    if std::fs::hard_link(src, dst).is_err() {
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

/// Löschen aus Karte oder Verlauf. Liegt die Datei auf einem Laufwerk ohne Papierkorb (Netzlaufwerk,
/// USB-Stick, „sofort löschen“ eingestellt), fragt Knips vorher — sonst wäre sie ohne Rückfrage weg.
pub fn delete_item(item: CaptureItem) {
    let k = crate::app::knips();
    if k.store.can_trash(&item) {
        k.cards.dismiss(item.id);
        k.store.delete(&item);
        return;
    }
    // Rückfrage nicht im Haupt-Thread (der Dialog blockiert, bis geantwortet ist).
    std::thread::spawn(move || {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let k = crate::app::knips();
        let file = PathBuf::from(&item.file_path);
        let folder = file.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let confirmed = k
            .app
            .dialog()
            .message(format!(
                "„{}“ liegt in {folder} – dort gibt es keinen Papierkorb. Die Datei wird endgültig gelöscht und lässt sich nicht wiederherstellen.",
                display_name(&file)
            ))
            .title("Endgültig löschen?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom("Endgültig löschen".into(), "Abbrechen".into()))
            .blocking_show();
        if confirmed {
            k.cards.dismiss(item.id);
            k.store.delete_permanently(&item);
        }
    });
}
