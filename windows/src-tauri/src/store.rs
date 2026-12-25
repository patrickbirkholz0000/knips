//! Aufnahmen verwalten (`CaptureStore.swift`). Sichtbare Datei im Ablageordner = immer die
//! gerenderte (zensierte) Fassung; Original, Bearbeitungsstand und Vorschaubild liegen in
//! `<items>\<id>\`. Kodieren und Schreiben laufen im Hintergrund, je Aufnahme in Reihe.
//! Schreibfehler bleiben nicht stumm: Der Editor wartet auf das Ergebnis (`Written`), alles andere
//! meldet `set_on_error`. Originale verfallen nach der eingestellten Frist (`expire`, beim Start und
//! regelmäßig).
//!
//! Nichts geht verloren: Ist der Ablageordner nicht erreichbar (Laufwerk abgezogen, keine Schreibrechte), kommt die
//! Datei in den Standardordner `Bilder\Knips`; geht auch der nicht, in den eigenen Ordner der Aufnahme (`is_kept`) —
//! von dort legt Knips sie in die Ablage, sobald es wieder geht (`place_kept`). Solange die Datei nicht liegt, zeigt
//! der Eintrag auf der Platte auf das Original: Nach einem Absturz mittendrin holt der nächste Start sie nach
//! (`recover`).
//!
//! Auf den Ablageordner wartet niemand: Ein Netzlaufwerk, das schläft oder gerade fehlt, antwortet erst nach vielen Sekunden.
//! Karte, Zwischenablage und Editor kommen trotzdem gleich, die Datei legt der Hintergrund ab (`reserve_soon`, `with_original`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, Result};
use chrono::{DateTime, Local};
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
    /// Wo die Datei liegt, wenn sie geschrieben wurde — nicht immer dort, wo sie hin sollte (`Store::place`).
    file: Option<PathBuf>,
}

/// Ende eines Schreibvorgangs — `wait` blockiert, bis er fertig ist, und liefert einen Fehler beim
/// Schreiben der sichtbaren Datei.
#[derive(Clone, Default)]
struct Done(Arc<(Mutex<DoneState>, Condvar)>);

impl Done {
    fn finish(&self, result: Result<PathBuf, String>) {
        let (lock, cv) = &*self.0;
        let mut s = lock.lock();
        s.finished = true;
        match result {
            Ok(file) => s.file = Some(file),
            Err(err) => s.error = Some(err),
        }
        cv.notify_all();
    }
    fn file(&self) -> Option<PathBuf> {
        self.0 .0.lock().file.clone()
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
    /// Zuletzt aufgenommene Originale im Speicher — der Editor öffnet sie ohne Umweg über die Platte. Eine Minute nach der
    /// letzten Aufnahme gibt `forget_later` sie frei.
    memory: VecDeque<(Id, Arc<RgbaImage>)>,
    memory_until: Option<Instant>,
    /// Nur Selbsttests: kürzer als eine Minute.
    memory_for: Option<Duration>,
    /// Dateinamen, die vergeben, aber noch nicht geschrieben sind.
    reserved: HashSet<PathBuf>,
    /// Aufnahmen, deren Datei noch nicht liegt: Ihr Eintrag auf der Platte zeigt solange auf das Original.
    unplaced: HashSet<Id>,
}

/// Wo die Datei einer Aufnahme liegt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    /// Eingestellter Ablageordner.
    Chosen,
    /// Standardordner `Bilder\Knips`, weil der eingestellte nicht erreichbar ist.
    Default,
    /// Eigener Ordner der Aufnahme, weil keiner von beiden geht.
    Kept,
}

/// Platz für eine Datei: Ordner, reservierter Name und warum es nicht der eingestellte Ordner wurde.
struct Slot {
    place: Place,
    path: PathBuf,
    failure: Option<String>,
}

pub struct Store {
    settings: Arc<SettingsStore>,
    inner: Mutex<Inner>,
    /// Hält Einträge auf der Platte in der Reihenfolge ihrer Änderungen (gleiche Zwischendatei).
    persisting: Mutex<()>,
    /// Ordner mit Original, aber ohne lesbaren Eintrag — `recover` holt sie zurück.
    orphans: Mutex<Vec<PathBuf>>,
    /// „Liegt nur in Knips“ in dieser Sitzung schon als Dialog erklärt; danach genügt die Einblendung.
    kept_explained: AtomicBool,
    on_change: Mutex<Option<Box<dyn Fn(Vec<CaptureItem>) + Send + Sync>>>,
    on_error: Mutex<Option<Box<dyn Fn(&str, String) + Send + Sync>>>,
    on_notice: Mutex<Option<Box<dyn Fn(&str) + Send + Sync>>>,
    /// Nur Selbsttests: So lange lässt sich der eingestellte Ablageordner Zeit.
    #[cfg(feature = "dev")]
    pub slow_folder: Mutex<Duration>,
}

/// Vermerk in einem Ordner, der gerade gelöscht wird (`discard`).
const DISCARDED: &str = "geloescht";

/// So lange wartet eine neue Aufnahme auf ihren Platz im Ablageordner.
const PATIENCE: Duration = Duration::from_millis(400);

impl Store {
    pub fn new(settings: Arc<SettingsStore>) -> Self {
        paths::ensure(&paths::items_dir());
        let store = Self {
            settings,
            inner: Mutex::new(Inner::default()),
            persisting: Mutex::new(()),
            orphans: Mutex::new(vec![]),
            kept_explained: AtomicBool::new(false),
            on_change: Mutex::new(None),
            on_error: Mutex::new(None),
            on_notice: Mutex::new(None),
            #[cfg(feature = "dev")]
            slow_folder: Mutex::default(),
        };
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

    /// Kurze Hinweise ohne Rückfrage (Einblendung), z. B. dass der Ablageordner nicht erreichbar ist.
    pub fn set_on_notice(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.on_notice.lock() = Some(Box::new(f));
    }

    fn report(&self, title: &str, message: String) {
        log::error!("{message}");
        if let Some(f) = self.on_error.lock().as_ref() {
            f(title, message);
        }
    }

    fn notice(&self, text: &str) {
        log::warn!("{text}");
        if let Some(f) = self.on_notice.lock().as_ref() {
            f(text);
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
    /// Woraus sich eine Aufnahme bearbeiten lässt: das Original, sonst die Datei im Ablageordner.
    pub fn source_path(&self, item: &CaptureItem) -> PathBuf {
        let original = self.original_path(item);
        if original.exists() { original } else { PathBuf::from(&item.file_path) }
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
        self.add_image_at(image, scale, output, name, Local::now())
    }

    fn add_image_at(self: &Arc<Self>, image: RgbaImage, scale: f64, output: Option<ImagePromise>, name: Option<String>, created: DateTime<Local>) -> Result<CaptureItem> {
        let settings = self.settings.get();
        let image = Arc::new(image);
        let promise = output.unwrap_or_else(|| {
            let src = image.clone();
            output_promise(&settings, scale, settings.image_format, move || Some(src.as_ref().clone()))
        });
        let factor = settings.output_factor(scale, promise.format);
        let base = name.unwrap_or_else(|| image_name(&created));
        let ext = promise.format.extension();
        let id = Uuid::new_v4();
        let (slot, later) = self.reserve_soon(id, &base, ext);
        // Antwortet der Ordner noch nicht, gilt der Name, der es werden soll. `settle_file` zieht ihn nach.
        let file = slot.as_ref().map_or_else(|| self.settings.save_folder().join(format!("{base}.{ext}")), |s| s.path.clone());
        let item = CaptureItem {
            id,
            kind: CaptureKind::Image,
            created_at: created.timestamp_millis(),
            file_path: file.to_string_lossy().into_owned(),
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
        // Anmelden, bevor die Aufnahme in der Liste steht: Wer sie dort findet (Karte, Kopieren, Beenden), wartet auf ihre Dateien.
        let done = self.begin_write(id);
        {
            let mut inner = self.inner.lock();
            insert(&mut inner.items, item.clone());
            inner.unplaced.insert(id);
            self.remember(&mut inner, id, image.clone());
        }
        // Original verlustfrei in voller Auflösung; bei gleicher Ausgabe dieselben Daten wiederverwenden. Nie die
        // Ausgabe „Automatisch“: Sie reduziert die Farben oder verkleinert.
        let same = factor >= 0.999 && promise.format == ImageFormat::Png && !promise.adaptive;
        let original = if same { promise.clone() } else { ImagePromise::of(image.as_ref().clone(), ImageFormat::Png) };
        let original_path = self.original_path(&item);
        let this = self.clone();
        std::thread::spawn(move || {
            // Der Eintrag zuerst, noch mit dem Original als Datei (`persist`): Endet Knips ab hier mittendrin, legt der
            // nächste Start die Aufnahme in die Ablage.
            this.persist(id);
            let mut errors = vec![];
            match original.data() {
                Some(data) => {
                    if let Err(err) = write_atomic(&original_path, &data) {
                        errors.push(err);
                    }
                }
                None => errors.push("Das Original konnte nicht kodiert werden.".into()),
            }
            let slot = slot.or_else(|| later.recv().ok());
            let placed = match promise.data() {
                Some(data) => this.place(id, &base, ext, slot, &|path| write_atomic(path, &data)),
                None => {
                    if let Some(slot) = slot {
                        this.release(&slot.path);
                    }
                    Err(format!("„{}“ konnte nicht kodiert werden.", display_name(&file)))
                }
            };
            let result = match placed {
                Ok(slot) => {
                    this.settle_file(id, &slot.path);
                    this.announce(&slot);
                    Ok(slot.path)
                }
                Err(err) => {
                    // Nirgends untergekommen (Platte voll): Der Eintrag zeigt auf das Original, falls es das gibt.
                    this.settle_file(id, &original_path);
                    errors.push(err.clone());
                    Err(err)
                }
            };
            this.settle_output(id, &promise);
            this.end_write(id, &done, result);
            if !errors.is_empty() {
                this.report("Aufnahme nicht gespeichert", format!("Die Aufnahme wurde nicht vollständig gespeichert.\n\n{}", errors.join("\n")));
            }
            this.place_kept_if_reachable();
        });
        self.changed();
        Ok(item)
    }

    /// Übernimmt eine fertige Bildschirmaufnahme.
    pub fn add_video(self: &Arc<Self>, temp: &Path, scale: f64) -> Result<CaptureItem> {
        self.add_video_at(temp, scale, Local::now())
    }

    /// Reihenfolge so, dass ein Absturz oder Beenden mittendrin nie das Video kostet: erst das Original samt Eintrag
    /// sichern (eine Umbenennung, sofort), dann die Datei in den Ablageordner legen — auf ein anderes Laufwerk wird
    /// dabei echt kopiert, das dauert. Bei einem Fehler liegt das Video noch unter `temp`.
    pub fn add_video_at(self: &Arc<Self>, temp: &Path, scale: f64, created: DateTime<Local>) -> Result<CaptureItem> {
        let info = knips_platform::media::probe(temp)?;
        let id = Uuid::new_v4();
        let mut item = CaptureItem {
            id,
            kind: CaptureKind::Video,
            created_at: created.timestamp_millis(),
            file_path: String::new(),
            pixel_width: info.width,
            pixel_height: info.height,
            scale,
            duration: Some(info.duration),
            revision: 1,
            output_scale: None,
        };
        let original = self.original_path(&item);
        item.file_path = original.to_string_lossy().into_owned();
        let done = self.begin_write(id);
        paths::ensure(&self.directory(id));
        if let Err(err) = move_file(temp, &original) {
            discard(&self.directory(id));
            self.end_write(id, &done, Err(err.to_string()));
            return Err(err.context("Das Video konnte nicht übernommen werden."));
        }
        // Ab hier gehört das Video Knips. In der Liste steht es erst, wenn die Datei liegt (sonst hieße es „original“).
        self.write_entry(&item);
        let slot = self.place(id, &video_name(&created), "mp4", None, &|path| replace_with(path, &|part| link_or_copy(&original, part)));
        match slot {
            Ok(slot) => {
                item.file_path = slot.path.to_string_lossy().into_owned();
                self.announce(&slot);
            }
            // Bleibt vorerst beim Original.
            Err(err) => self.report("Video nicht im Ablageordner", format!("Das Video liegt vorerst nur in Knips.\n\n{err}")),
        }
        match knips_platform::media::thumbnail(&original, 640) {
            Ok(thumb) => write_thumbnail(&thumb, &self.thumbnail_path(id)),
            Err(err) => log::warn!("Video-Vorschaubild fehlgeschlagen: {err:#}"),
        }
        insert(&mut self.inner.lock().items, item.clone());
        self.persist(id);
        self.end_write(id, &done, Ok(PathBuf::from(&item.file_path)));
        self.changed();
        self.place_kept_if_reachable();
        Ok(item)
    }

    /// Übernimmt ein fertiges GIF aus dem Temp-Ordner; `name` ohne Endung (Titel des Videos).
    pub fn add_gif(self: &Arc<Self>, temp: &Path, name: &str, size: (u32, u32), duration: f64) -> Result<CaptureItem> {
        let id = Uuid::new_v4();
        let done = self.begin_write(id);
        paths::ensure(&self.directory(id));
        if let Ok(first) = imageops::load(temp) {
            write_thumbnail(&first, &self.thumbnail_path(id));
        }
        let slot = match self.place(id, name, "gif", None, &|path| replace_with(path, &|part| move_file(temp, part))) {
            Ok(slot) => slot,
            Err(err) => {
                self.discard_item(id);
                self.end_write(id, &done, Err(err.clone()));
                return Err(anyhow!(err));
            }
        };
        let item = CaptureItem {
            id,
            kind: CaptureKind::Gif,
            created_at: chrono::Utc::now().timestamp_millis(),
            file_path: slot.path.to_string_lossy().into_owned(),
            pixel_width: size.0,
            pixel_height: size.1,
            scale: 1.0,
            duration: Some(duration),
            revision: 1,
            output_scale: None,
        };
        insert(&mut self.inner.lock().items, item.clone());
        self.persist(id);
        self.end_write(id, &done, Ok(slot.path.clone()));
        self.announce(&slot);
        self.changed();
        Ok(item)
    }

    pub fn import_image(self: &Arc<Self>, path: &Path) -> Result<CaptureItem> {
        let image = knips_platform::images::load(path)?;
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

    fn end_write(&self, id: Id, (_, done): &(Option<Done>, Done), result: Result<PathBuf, String>) {
        done.finish(result);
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

    /// Wie `wait_until_written`, mit dem Eintrag danach — die Datei kann inzwischen woanders liegen (`place`).
    pub fn settled(&self, id: Id) -> Option<CaptureItem> {
        self.wait_until_written(id);
        self.item(id)
    }

    /// Der Eintrag, sobald sich die Aufnahme bearbeiten lässt. Bei einer neuen genügt das Original, es kommt zuerst auf die
    /// Platte; die Datei im Ablageordner darf noch dauern. Danach gilt `settled`, sonst fehlte ein eben gespeicherter
    /// Bearbeitungsstand.
    pub fn with_original(&self, id: Id) -> Option<CaptureItem> {
        loop {
            let (item, new) = {
                let inner = self.inner.lock();
                let item = inner.items.iter().find(|i| i.id == id)?.clone();
                (item, inner.unplaced.contains(&id) && inner.pending.get(&id) == Some(&1))
            };
            if !new {
                return self.settled(id);
            }
            if self.original_path(&item).is_file() {
                return Some(item);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn memory_image(&self, id: Id) -> Option<Arc<RgbaImage>> {
        self.inner.lock().memory.iter().find(|(i, _)| *i == id).map(|(_, img)| img.clone())
    }

    /// Ein 4K-Original belegt ~33 MB — höchstens 4 im Speicher. Nach einer Minute ohne neue Aufnahme zählt der Zeitvorteil
    /// nicht mehr, dann lädt der Editor von der Platte. Knips läuft wochenlang im Hintergrund, deshalb gibt ein eigener
    /// Thread sie frei: Räumte erst der nächste Zugriff auf, blieben nach vier Aufnahmen 130 MB belegt.
    fn remember(self: &Arc<Self>, inner: &mut Inner, id: Id, image: Arc<RgbaImage>) {
        inner.memory.retain(|(i, _)| *i != id);
        inner.memory.push_front((id, image));
        inner.memory.truncate(4);
        let waiting = inner.memory_until.replace(Instant::now() + inner.memory_for.unwrap_or(Duration::from_secs(60))).is_some();
        if waiting {
            return;
        }
        let store = Arc::downgrade(self);
        std::thread::spawn(move || loop {
            let Some(store) = store.upgrade() else { return };
            let left = {
                let mut inner = store.inner.lock();
                let left = inner.memory_until.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()));
                if left.is_zero() {
                    inner.memory.clear();
                    inner.memory_until = None;
                    return;
                }
                left
            };
            drop(store);
            std::thread::sleep(left);
        });
    }

    #[cfg(feature = "dev")]
    pub fn debug_remember_for(&self, time: Duration) {
        let mut inner = self.inner.lock();
        inner.memory_for = Some(time);
        // Wer noch die volle Minute wartet, zählt nicht mehr: Die nächste Aufnahme beginnt neu.
        inner.memory.clear();
        inner.memory_until = None;
    }

    /// Original laden: aus dem Speicher, sonst von der Platte (wartet, bis es dort liegt).
    pub fn load_original(&self, item: &CaptureItem) -> Result<Arc<RgbaImage>> {
        if let Some(img) = self.memory_image(item.id) {
            return Ok(img);
        }
        self.with_original(item.id);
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
        // Zuerst anmelden: Ab dem neuen Stand soll niemand mehr die alte Datei kopieren.
        let handles = self.begin_write(item.id);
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
        let thumb_path = self.thumbnail_path(id);
        let last_known = updated.clone();
        let written = Written(handles.1.clone());
        let this = self.clone();
        std::thread::spawn(move || {
            if let Some(prev) = &handles.0 {
                let _ = prev.wait();
            }
            // Erst jetzt nachsehen, wo die Datei liegt: Der vorige Schreibvorgang kann ausgewichen sein.
            let output = this.output_file(&this.item(id).unwrap_or(last_known));
            // Bearbeitungsstand: Fehlt er, lässt sich die Zensur nur nicht mehr aufheben — Protokoll genügt.
            if let Some(doc) = doc {
                if let Err(err) = write_atomic(&doc_path, &doc) {
                    log::error!("Bearbeitungsstand nicht gespeichert: {err}");
                }
            }
            // Die sichtbare Datei ist, was zählt: Schlägt sie fehl, zeigt sie noch den alten Stand.
            let result = match promise.data() {
                Some(data) => this.replace_file(id, &output, &|path| write_atomic(path, &data)),
                None => Err(format!("„{}“ konnte nicht kodiert werden.", display_name(&output))),
            };
            this.settle_output(id, &promise);
            if result.is_ok() {
                if let Some(rendered) = promise.image() {
                    write_thumbnail(&rendered, &thumb_path);
                    // Neues Vorschaubild → Oberfläche neu laden lassen.
                    this.bump(id, |_| {});
                    this.changed();
                }
            }
            this.end_write(id, &handles, result);
        });
        self.changed();
        (updated, written)
    }

    /// Video speichern: exportierte Fassung (oder wieder das Original) in den Ablageordner.
    pub fn save_video(&self, exported: Option<&Path>, document: &VideoDocument, item: &CaptureItem) -> Result<CaptureItem> {
        let id = item.id;
        let original = self.original_path(item);
        let file = self.output_file(&self.item(id).unwrap_or_else(|| item.clone()));
        // Erst daneben, dann in einem Schritt ersetzen: Geht etwas schief (Platte voll, Video in einem anderen
        // Programm offen), bleibt die bisherige Datei, wie sie war.
        let file = self
            .replace_file(id, &file, &|path| {
                replace_with(path, &|part| match exported {
                    Some(src) => move_file(src, part),
                    // Keine Änderungen: Ablage wieder auf das Original zeigen lassen.
                    None => link_or_copy(&original, part),
                })
            })
            .map_err(|err| anyhow!(err))?;
        // Erst jetzt gilt der Stand als gespeichert. Stünde er schon vorher da, hielte der Editor das Video nach
        // einem Fehler beim nächsten Öffnen für zensiert.
        write_atomic(&self.document_path(id), &serde_json::to_vec(document)?).map_err(|e| anyhow!(e))?;
        let duration = knips_platform::media::probe(&file).ok().map(|i| i.duration);
        if let Ok(thumb) = knips_platform::media::thumbnail(&file, 640) {
            write_thumbnail(&thumb, &self.thumbnail_path(id));
        }
        let updated = self
            .bump(id, |i| {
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
        let coming = self.inner.lock().pending.contains_key(&item.id);
        (!coming && !file.exists()) || knips_platform::shell::can_trash(file)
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
        let mut file = PathBuf::from(&item.file_path);
        let id = item.id;
        let this = self.clone();
        // Erst nach dem letzten Schreibvorgang löschen, sonst legt er die Datei wieder an.
        std::thread::spawn(move || {
            if let Some(done) = pending {
                let _ = done.wait();
                // Er kann ausgewichen sein (Ablageordner nicht erreichbar): Es gilt, wo die Datei wirklich liegt.
                if let Some(written) = done.file() {
                    file = written;
                }
            }
            if file.exists() {
                let result = if permanently { std::fs::remove_file(&file).map_err(anyhow::Error::from) } else { knips_platform::shell::trash(&file) };
                if let Err(err) = result {
                    this.report("Nicht gelöscht", format!("„{}“ konnte nicht gelöscht werden und liegt weiter im Ablageordner.\n\n{err:#}", display_name(&file)));
                }
            }
            this.discard_item(id);
            this.inner.lock().unplaced.remove(&id);
            paths::remove_video_thumbs(&id.to_string(), &[]);
        });
        self.changed();
    }

    /// Ordner einer Aufnahme löschen — nie, während ihr Eintrag geschrieben wird (der legte sie halb wieder an).
    fn discard_item(&self, id: Id) {
        let _one = self.persisting.lock();
        discard(&self.directory(id));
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
    /// Video-Editors. Dateien im Ablageordner bleiben. Was noch gar nicht im Ablageordner liegt oder gerade
    /// geschrieben wird, ist kein zweites Exemplar und bleibt auch.
    pub fn purge_originals(&self) {
        let keep: HashSet<String> = {
            let mut inner = self.inner.lock();
            let busy: HashSet<Id> = inner.pending.keys().copied().collect();
            inner.items.retain(|i| busy.contains(&i.id) || self.is_kept(i));
            let ids: HashSet<Id> = inner.items.iter().map(|i| i.id).chain(busy).collect();
            inner.memory.retain(|(id, _)| ids.contains(id));
            ids.iter().map(Id::to_string).collect()
        };
        let orphans = self.orphans.lock().clone();
        for dir in std::fs::read_dir(paths::items_dir()).into_iter().flatten().flatten().map(|e| e.path()) {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !keep.contains(&name) && !orphans.contains(&dir) {
                let _one = self.persisting.lock();
                discard(&dir);
            }
        }
        let _ = std::fs::remove_dir_all(paths::video_thumbs_dir());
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
        self.persist(id);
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

    /// Eintrag auf die Platte schreiben, immer den neuesten Stand. Liegt die Datei noch nicht, zeigt er dort auf das
    /// Original (siehe `unplaced`).
    fn persist(&self, id: Id) {
        let _one = self.persisting.lock();
        let item = {
            let inner = self.inner.lock();
            // Inzwischen gelöscht: keinen Eintrag mehr anlegen.
            let Some(item) = inner.items.iter().find(|i| i.id == id) else { return };
            let mut item = item.clone();
            if inner.unplaced.contains(&id) {
                item.file_path = self.original_path(&item).to_string_lossy().into_owned();
            }
            item
        };
        self.write_entry(&item);
    }

    fn write_entry(&self, item: &CaptureItem) {
        if let Ok(data) = serde_json::to_vec(item) {
            if let Err(err) = write_atomic(&self.meta_path(item.id), &data) {
                log::error!("{err}");
            }
        }
    }

    /// Die Datei liegt: Ort im Eintrag nachziehen (Ausweichordner) und ihn endgültig auf die Platte schreiben.
    fn settle_file(&self, id: Id, file: &Path) {
        let moved = {
            let mut inner = self.inner.lock();
            inner.unplaced.remove(&id);
            let file = file.to_string_lossy().into_owned();
            match inner.items.iter_mut().find(|i| i.id == id) {
                Some(item) if item.file_path != file => {
                    item.file_path = file;
                    item.revision += 1;
                    true
                }
                _ => false,
            }
        };
        self.persist(id);
        if moved {
            self.changed();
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
    /// Dateien im Ablageordner bleiben; was es nur in Knips gibt (`is_kept`), verfällt nicht. Liefert die Zahl der
    /// entfernten Aufnahmen.
    pub fn expire(&self, keep: &HashSet<Id>) -> usize {
        let cutoff = self.cutoff();
        let expired: Vec<Id> = {
            let mut inner = self.inner.lock();
            let busy: HashSet<Id> = inner.pending.keys().copied().collect();
            let ids: Vec<Id> = inner
                .items
                .iter()
                .filter(|i| i.created_at < cutoff && !keep.contains(&i.id) && !busy.contains(&i.id) && !self.is_kept(i))
                .map(|i| i.id)
                .collect();
            inner.items.retain(|i| !ids.contains(&i.id));
            inner.memory.retain(|(i, _)| !ids.contains(i));
            for id in &ids {
                inner.writes.remove(id);
            }
            ids
        };
        for id in &expired {
            self.discard_item(*id);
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
        for dir in dirs.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()) {
            if dir.join(DISCARDED).exists() {
                discard(&dir);
                continue;
            }
            let item: Option<CaptureItem> =
                std::fs::read(dir.join("item.json")).ok().and_then(|d| serde_json::from_slice(&d).ok());
            match item {
                Some(item) if item.created_at >= cutoff || self.is_kept(&item) => loaded.push(item),
                Some(_) => discard(&dir),
                // Original ohne lesbaren Eintrag (Absturz, volle Platte): zurückholen statt löschen (`recover`).
                None => match orphan(&dir, cutoff) {
                    Orphan::Recover => self.orphans.lock().push(dir),
                    Orphan::Leave => log::warn!("Bearbeitete Aufnahme ohne lesbaren Eintrag: {}", dir.display()),
                    Orphan::Discard => discard(&dir),
                },
            }
        }
        loaded.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        self.inner.lock().items = loaded;
    }

    // ------------------------------------------------------------ Ablegen

    /// Gibt es die Datei dieser Aufnahme nur in Knips (im Ordner der Aufnahme), nicht im Ablageordner?
    pub fn is_kept(&self, item: &CaptureItem) -> bool {
        Path::new(&item.file_path).starts_with(self.directory(item.id))
    }

    /// Ordner für die Datei einer Aufnahme, in der Reihenfolge, in der Knips sie versucht.
    fn folders(&self, id: Id) -> Vec<(Place, PathBuf)> {
        let chosen = self.settings.save_folder();
        let default = paths::default_save_folder();
        let mut out = vec![(Place::Chosen, chosen.clone())];
        if default != chosen {
            out.push((Place::Default, default));
        }
        out.push((Place::Kept, self.directory(id)));
        out
    }

    /// Freier Dateiname im Ordner, sofort reserviert: Zwei Aufnahmen in derselben Sekunde (zwei Threads) bekämen sonst
    /// denselben Namen, und die zweite überschriebe die erste. Wer den Namen holt, gibt ihn wieder frei, sobald die Datei
    /// liegt (`release`). Erst reservieren, dann nachsehen: So kann niemand dazwischen dort schreiben, und auf die Antwort
    /// eines Netzlaufwerks wartet keiner, der nur die Liste braucht.
    fn reserve_in(&self, folder: &Path, base: &str, ext: &str) -> Result<PathBuf, String> {
        #[cfg(feature = "dev")]
        if folder == self.settings.save_folder() {
            let slow = *self.slow_folder.lock();
            std::thread::sleep(slow);
        }
        std::fs::create_dir_all(folder).map_err(|err| format!("Der Ordner {} ist nicht erreichbar: {err}", folder.display()))?;
        let mut path = folder.join(format!("{base}.{ext}"));
        let mut n = 2;
        loop {
            if self.inner.lock().reserved.insert(path.clone()) {
                if !path.exists() {
                    return Ok(path);
                }
                self.release(&path);
            }
            path = folder.join(format!("{base} ({n}).{ext}"));
            n += 1;
        }
    }

    fn release(&self, path: &Path) {
        self.inner.lock().reserved.remove(path);
    }

    /// Name im ersten Ordner, der sich öffnen oder anlegen lässt.
    fn reserve(&self, id: Id, base: &str, ext: &str) -> Slot {
        let mut failure = None;
        for (place, folder) in self.folders(id) {
            match self.reserve_in(&folder, base, ext) {
                Ok(path) => return Slot { place, path, failure },
                Err(err) => {
                    failure.get_or_insert(err);
                }
            }
        }
        // Nicht einmal der eigene Ordner geht: Das Schreiben scheitert dann auch und wird gemeldet.
        Slot { place: Place::Kept, path: self.directory(id).join(format!("{base}.{ext}")), failure }
    }

    /// `reserve` im Hintergrund: der Platz, falls er sich gleich findet, sonst kommt er später über den Kanal.
    fn reserve_soon(self: &Arc<Self>, id: Id, base: &str, ext: &'static str) -> (Option<Slot>, mpsc::Receiver<Slot>) {
        let (tx, rx) = mpsc::channel();
        let (this, base) = (self.clone(), base.to_string());
        std::thread::spawn(move || {
            let _ = tx.send(this.reserve(id, &base, ext));
        });
        (rx.recv_timeout(PATIENCE).ok(), rx)
    }

    /// Legt die Datei einer Aufnahme im ersten Ordner ab, in dem `write` gelingt: eingestellter Ablageordner,
    /// Standardordner, eigener Ordner der Aufnahme. `slot`: schon reservierter Name, mit dem es losgeht.
    fn place(&self, id: Id, base: &str, ext: &str, slot: Option<Slot>, write: &dyn Fn(&Path) -> Result<(), String>) -> Result<Slot, String> {
        let mut slot = slot.unwrap_or_else(|| self.reserve(id, base, ext));
        loop {
            let result = write(&slot.path);
            self.release(&slot.path);
            let Err(err) = result else { return Ok(slot) };
            let failure = slot.failure.take().unwrap_or(err);
            // Mit dem nächsten Ordner nach diesem weiter.
            let next = self
                .folders(id)
                .into_iter()
                .skip_while(|(place, _)| *place != slot.place)
                .skip(1)
                .find_map(|(place, folder)| Some((place, self.reserve_in(&folder, base, ext).ok()?)));
            match next {
                Some((place, path)) => slot = Slot { place, path, failure: Some(failure) },
                None => return Err(failure),
            }
        }
    }

    /// Datei einer Aufnahme durch eine neue Fassung ersetzen. Ist ihr Ort nicht mehr erreichbar (Laufwerk abgezogen),
    /// kommt sie woandershin. Hält nur ein anderes Programm sie fest, bleibt das ein Fehler: Die alte, vielleicht
    /// unzensierte Fassung läge sonst unbemerkt weiter an ihrem Platz. Liefert, wo die Datei jetzt liegt.
    fn replace_file(&self, id: Id, file: &Path, write: &dyn Fn(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
        let err = match write(file) {
            Ok(()) => {
                self.settle_file(id, file);
                return Ok(file.to_path_buf());
            }
            Err(err) => err,
        };
        if file.exists() {
            return Err(err);
        }
        let base = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Knips".into());
        let ext = file.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "png".into());
        let slot = self.place(id, &base, &ext, None, write).map_err(|_| err)?;
        self.settle_file(id, &slot.path);
        self.announce(&slot);
        Ok(slot.path)
    }

    /// Wohin eine neue Fassung dieser Aufnahme kommt — nie über das Original.
    fn output_file(&self, item: &CaptureItem) -> PathBuf {
        let file = PathBuf::from(&item.file_path);
        if file != self.original_path(item) {
            return file;
        }
        let ext = file.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        self.directory(item.id).join(format!("{}.{ext}", default_name(item)))
    }

    /// Sagen, wo die Datei gelandet ist, wenn es nicht der eingestellte Ablageordner ist.
    fn announce(&self, slot: &Slot) {
        let reason = slot.failure.clone().unwrap_or_default();
        match slot.place {
            Place::Chosen => {}
            Place::Default => {
                log::warn!("{reason}");
                self.notice("Ablageordner nicht erreichbar – gespeichert in „Bilder\\Knips“");
            }
            // Beim ersten Mal erklären (nichts ist verloren, aber es liegt nicht, wo man sucht), danach kurz.
            Place::Kept if !self.kept_explained.swap(true, Ordering::SeqCst) => self.report(
                "Nicht im Ablageordner",
                format!(
                    "„{}“ liegt vorerst nur in Knips. Kopieren, Ziehen und Bearbeiten gehen wie gewohnt, und sobald der Ordner wieder erreichbar ist, \
                     legt Knips die Aufnahme dort ab.\n\n{reason}\n\nVerweigert Windows den Zugriff, kann der „Überwachte Ordnerzugriff“ der Grund sein \
                     (Windows-Sicherheit → Viren- & Bedrohungsschutz → Ransomware-Schutz): Knips dort als App zulassen oder in den Einstellungen \
                     unter „Ablage“ einen anderen Ordner wählen.",
                    display_name(&slot.path)
                ),
            ),
            Place::Kept => {
                log::warn!("{reason}");
                self.notice("Ablageordner nicht erreichbar – liegt vorerst nur in Knips");
            }
        }
    }

    /// Nach einer gelungenen Aufnahme: Liegt noch etwas nur in Knips und der Ablageordner geht wieder, nachlegen.
    fn place_kept_if_reachable(self: &Arc<Self>) {
        let (any, last_ok) = {
            let inner = self.inner.lock();
            let settled = |i: &CaptureItem| !inner.pending.contains_key(&i.id);
            let kept = inner.items.iter().any(|i| self.is_kept(i) && settled(i));
            (kept, inner.items.first().is_some_and(|i| !self.is_kept(i) && settled(i)))
        };
        if any && last_ok {
            self.place_kept();
        }
    }

    /// Aufnahmen, die es nur in Knips gibt, in die Ablage legen: Der Ordner war nicht erreichbar, oder Knips endete,
    /// bevor die Datei lag. Blockiert, deshalb nur im Hintergrund. Liefert, wie viele jetzt in der Ablage liegen.
    pub fn place_kept(self: &Arc<Self>) -> usize {
        let kept: Vec<Id> = {
            let inner = self.inner.lock();
            inner.items.iter().filter(|i| self.is_kept(i) && !inner.pending.contains_key(&i.id)).map(|i| i.id).collect()
        };
        let mut placed = 0;
        for id in kept {
            let handles = self.begin_write(id);
            if let Some(prev) = &handles.0 {
                let _ = prev.wait();
            }
            // Inzwischen gelöscht oder schon abgelegt?
            let Some(item) = self.item(id).filter(|i| self.is_kept(i)) else {
                let file = handles.0.as_ref().and_then(Done::file).unwrap_or_default();
                self.end_write(id, &handles, Ok(file));
                continue;
            };
            let current = PathBuf::from(&item.file_path);
            let result = self.place_one(&item, &current);
            let file = match &result {
                Ok(file) => {
                    placed += 1;
                    file.clone()
                }
                Err(err) => {
                    log::warn!("„{}“ liegt weiter nur in Knips: {err}", item.title());
                    current
                }
            };
            self.end_write(id, &handles, Ok(file));
        }
        if placed > 0 {
            log::info!("{placed} Aufnahmen nachträglich in die Ablage gelegt");
        }
        placed
    }

    /// Wie `place`, aber nur in die Ablage: eingestellter Ordner, sonst Standardordner.
    fn place_in_folder(&self, base: &str, ext: &str, write: &dyn Fn(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
        let mut failure = None;
        for (_, folder) in self.folders(Uuid::nil()).into_iter().filter(|(place, _)| *place != Place::Kept) {
            let tried = self.reserve_in(&folder, base, ext).and_then(|path| {
                let result = write(&path);
                self.release(&path);
                result.map(|_| path)
            });
            match tried {
                Ok(path) => return Ok(path),
                Err(err) => {
                    failure.get_or_insert(err);
                }
            }
        }
        Err(failure.unwrap_or_default())
    }

    /// Datei ohne Eintrag in die Ablage verschieben (Video, das Knips nicht lesen kann).
    pub fn put_aside(&self, temp: &Path, base: &str, ext: &str) -> Result<PathBuf, String> {
        self.place_in_folder(base, ext, &|path| replace_with(path, &|part| move_file(temp, part)))
    }

    fn place_one(&self, item: &CaptureItem, current: &Path) -> Result<PathBuf, String> {
        let id = item.id;
        let original = self.original_path(item);
        if current != original {
            // Fertige Datei (auch zensiert): unverändert hinüber.
            let ext = current.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
            let path = self.place_in_folder(&item.title(), &ext, &|path| replace_with(path, &|part| link_or_copy(current, part)))?;
            self.settle_file(id, &path);
            let _ = std::fs::remove_file(current);
            return Ok(path);
        }
        if item.kind != CaptureKind::Image {
            let path = self.place_in_folder(&default_name(item), "mp4", &|path| replace_with(path, &|part| link_or_copy(&original, part)))?;
            self.settle_file(id, &path);
            return Ok(path);
        }
        // Bild, dessen Ausgabe nie geschrieben wurde: aus dem Original neu erzeugen.
        let image = imageops::load(&original).map_err(|err| format!("{err:#}"))?;
        let settings = self.settings.get();
        let promise = output_promise(&settings, item.scale, settings.image_format, move || Some(image));
        let data = promise.data().ok_or("Das Bild konnte nicht kodiert werden.")?;
        let path = self.place_in_folder(&default_name(item), promise.format.extension(), &|path| write_atomic(path, &data))?;
        self.settle_file(id, &path);
        self.settle_output(id, &promise);
        Ok(path)
    }

    /// Holt nach, was beim letzten Mal nicht zu Ende kam (Absturz, Stromausfall, Laufwerk weg): einmal nach dem Start,
    /// im Hintergrund.
    pub fn recover(self: &Arc<Self>) {
        // Einträge, zu denen es gar keine Datei gibt (Absturz, bevor das Original lag): nichts zu retten.
        let empty: Vec<Id> = {
            let mut inner = self.inner.lock();
            let busy: HashSet<Id> = inner.pending.keys().copied().collect();
            let gone = |i: &CaptureItem| self.is_kept(i) && !busy.contains(&i.id) && !Path::new(&i.file_path).exists();
            let ids = inner.items.iter().filter(|i| gone(i)).map(|i| i.id).collect();
            inner.items.retain(|i| !gone(i));
            ids
        };
        for id in empty {
            log::warn!("Aufnahme {id} ohne Datei, entfernt");
            self.discard_item(id);
        }
        self.place_kept();
        loop {
            // Erst aus der Liste, wenn der Ordner erledigt ist: „Originale löschen“ lässt ihn solange in Ruhe.
            let Some(dir) = self.orphans.lock().last().cloned() else { break };
            match self.recover_orphan(&dir) {
                Ok(item) => {
                    log::info!("Aufnahme zurückgeholt: {}", item.title());
                    discard(&dir);
                }
                // Bleibt liegen, bis die Frist abläuft: Der nächste Start versucht es noch einmal.
                Err(err) => log::warn!("{} nicht zurückgeholt: {err:#}", dir.display()),
            }
            self.orphans.lock().pop();
        }
        self.changed();
    }

    fn recover_orphan(self: &Arc<Self>, dir: &Path) -> Result<CaptureItem> {
        let video = dir.join("original.mp4");
        if video.is_file() {
            return self.add_video_at(&video, 1.0, modified(&video).into());
        }
        let path = dir.join("original.png");
        let item = self.add_image_at(imageops::load(&path)?, 1.0, None, None, modified(&path).into())?;
        self.wait_until_written(item.id);
        if !self.original_path(&item).is_file() {
            // Platte voll: Das einzige Exemplar liegt weiter in `dir`.
            self.inner.lock().items.retain(|i| i.id != item.id);
            self.discard_item(item.id);
            return Err(anyhow!("Das Original ließ sich nicht schreiben."));
        }
        Ok(item)
    }
}

/// Was mit einem Ordner ohne lesbaren Eintrag geschieht.
enum Orphan {
    Recover,
    Leave,
    Discard,
}

fn orphan(dir: &Path, cutoff: i64) -> Orphan {
    let Some(original) = ["original.mp4", "original.png"].iter().map(|n| dir.join(n)).find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 0)) else {
        return Orphan::Discard;
    };
    let created: DateTime<Local> = modified(&original).into();
    if created.timestamp_millis() < cutoff {
        Orphan::Discard
    } else if dir.join("document.json").exists() {
        // Bearbeitet: In der Ablage liegt die zensierte Fassung. Das Original gehört nicht unzensiert daneben.
        Orphan::Leave
    } else {
        Orphan::Recover
    }
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or_else(|_| SystemTime::now())
}

fn image_name(created: &DateTime<Local>) -> String {
    format!("Knips {}", knips_core::format::file_date(created))
}

fn video_name(created: &DateTime<Local>) -> String {
    format!("Knips Aufnahme {}", knips_core::format::file_date(created))
}

/// Dateiname (ohne Endung) aus der Aufnahmezeit.
fn default_name(item: &CaptureItem) -> String {
    let created = DateTime::from_timestamp_millis(item.created_at).unwrap_or_default().with_timezone(&Local);
    match item.kind {
        CaptureKind::Image => image_name(&created),
        CaptureKind::Video | CaptureKind::Gif => video_name(&created),
    }
}

/// Neueste zuerst — auch, wenn eine ältere Aufnahme erst jetzt dazukommt (`recover`).
fn insert(items: &mut Vec<CaptureItem>, item: CaptureItem) {
    let at = items.iter().position(|i| i.created_at <= item.created_at).unwrap_or(items.len());
    items.insert(at, item);
}

fn display_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// Erst in eine Zwischendatei, dann ersetzen. Fehlermeldung mit Dateiname, Ordner und Grund (z. B.
/// „wird von einem anderen Prozess verwendet“ — die alte Datei bleibt dann unverändert).
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = part_of(path);
    let result = write_durable(&tmp, data).and_then(|_| rename_over(&tmp, path));
    result.map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        let folder = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        format!("„{}“ konnte nicht geschrieben werden (Ordner {folder}): {err}", display_name(path))
    })
}

/// Name neben dem Ziel, solange die Datei noch nicht vollständig ist.
fn part_of(path: &Path) -> PathBuf {
    path.with_extension(format!("{}.tmp", path.extension().and_then(|e| e.to_str()).unwrap_or("")))
}

/// Schreiben, bis die Daten wirklich auf der Platte sind: Sonst kann nach einem Stromausfall eine Datei mit richtigem
/// Namen und ohne Inhalt dastehen.
fn write_durable(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    file.write_all(data)?;
    match file.sync_all() {
        // Manche Laufwerke (Cloud, virtuell) kennen das nicht: ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED.
        Err(err) if cfg!(windows) && matches!(err.raw_os_error(), Some(1 | 50)) => Ok(()),
        other => other,
    }
}

/// Umbenennen, notfalls über eine vorhandene Datei. Virenscanner, Suchindex und Cloud-Ordner halten frische Dateien
/// oft einen Moment fest — deshalb unter Windows einige Versuche innerhalb einer Sekunde.
fn rename_over(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut pause = 25;
    loop {
        match std::fs::rename(from, to) {
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
            Err(err) if cfg!(windows) && pause <= 400 && matches!(err.raw_os_error(), Some(5 | 32 | 33)) => {
                std::thread::sleep(Duration::from_millis(pause));
                pause *= 2;
            }
            other => return other,
        }
    }
}

/// `put` legt die Datei erst vollständig daneben, dann ersetzt sie `path` in einem Schritt.
fn replace_with(path: &Path, put: &dyn Fn(&Path) -> Result<()>) -> Result<(), String> {
    let part = part_of(path);
    let _ = std::fs::remove_file(&part);
    put(&part).and_then(|_| Ok(rename_over(&part, path)?)).map_err(|err| {
        let _ = std::fs::remove_file(&part);
        let folder = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        format!("„{}“ konnte nicht geschrieben werden (Ordner {folder}): {err:#}", display_name(path))
    })
}

pub fn write_thumbnail(image: &RgbaImage, path: &Path) {
    let thumb = imageops::downscale(image, 640);
    match imageops::encode(&thumb, ImageFormat::Png) {
        Ok(data) => {
            // Ohne auf die Platte zu warten: Ein Vorschaubild lässt sich verschmerzen, die Karte wartet darauf.
            let tmp = part_of(path);
            if let Err(err) = std::fs::write(&tmp, data).and_then(|_| rename_over(&tmp, path)) {
                let _ = std::fs::remove_file(&tmp);
                log::error!("Vorschaubild nicht geschrieben: {err}");
            }
        }
        Err(err) => log::error!("Vorschaubild fehlgeschlagen: {err:#}"),
    }
}

/// Verschieben, zwischen Laufwerken kopieren und löschen. Bricht das Kopieren ab, bleibt `src` und nichts Halbes.
fn move_file(src: &Path, dst: &Path) -> Result<()> {
    if rename_over(src, dst).is_err() {
        copy_file(src, dst)?;
        let _ = std::fs::remove_file(src);
    }
    Ok(())
}

/// Hardlink spart bei Videos den doppelten Platz; beim Speichern wird die Ablage ersetzt,
/// das Original bleibt dadurch unberührt.
fn link_or_copy(src: &Path, dst: &Path) -> Result<()> {
    if std::fs::hard_link(src, dst).is_err() {
        copy_file(src, dst)?;
    }
    Ok(())
}

fn copy_file(src: &Path, dst: &Path) -> Result<()> {
    if let Err(err) = std::fs::copy(src, dst) {
        let _ = std::fs::remove_file(dst);
        return Err(err.into());
    }
    Ok(())
}

/// Ordner einer Aufnahme löschen. Mit einem Vermerk, der als Letztes geht: Bliebe das Original ohne Eintrag zurück
/// (Absturz, Datei noch geöffnet), hielte der nächste Start es sonst für eine unterbrochene Aufnahme und holte die
/// gelöschte Aufnahme zurück.
fn discard(dir: &Path) {
    if !dir.is_dir() {
        return;
    }
    let mark = dir.join(DISCARDED);
    let _ = std::fs::write(&mark, b"");
    let mut left = false;
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| *p != mark) {
        left |= std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir_all(&path)).is_err();
    }
    if !left {
        let _ = std::fs::remove_file(&mark);
        let _ = std::fs::remove_dir(dir);
    }
}

/// Löschen aus Karte oder Verlauf. Liegt die Datei auf einem Laufwerk ohne Papierkorb (Netzlaufwerk,
/// USB-Stick, „sofort löschen“ eingestellt), fragt Knips vorher — sonst wäre sie ohne Rückfrage weg.
pub fn delete_item(item: CaptureItem) {
    // Nicht im Haupt-Thread: Ein fehlendes Netzlaufwerk antwortet erst nach Sekunden, und der Dialog blockiert, bis geantwortet ist.
    std::thread::spawn(move || {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let k = crate::app::knips();
        if k.store.can_trash(&item) {
            k.cards.dismiss(item.id);
            k.store.delete(&item);
            return;
        }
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
