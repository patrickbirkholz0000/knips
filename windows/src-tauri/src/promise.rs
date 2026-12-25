//! Bild rendern und kodieren im Hintergrund (`ImagePromise` in Utilities.swift). Ein 4K-PNG braucht
//! ~80–180 ms — das darf weder das Overlay noch die Karte aufhalten. `data`/`image` warten, falls
//! die Arbeit noch läuft.

use std::sync::Arc;

use knips_core::model::ImageFormat;
use knips_core::settings::Settings;
use knips_core::{dpi, imageops, RgbaImage};
use knips_platform::clipboard::ImageProvider;
use parking_lot::{Condvar, Mutex};

#[derive(Default)]
struct State {
    done: bool,
    image: Option<Arc<RgbaImage>>,
    data: Option<Arc<Vec<u8>>>,
    scale: f64,
}

/// Fertiges Bild mit seinen kodierten Daten; `scale`: Pixel je Punkt.
pub struct Rendered {
    pub image: RgbaImage,
    pub data: Option<Vec<u8>>,
    pub scale: f64,
}

#[derive(Clone)]
pub struct ImagePromise {
    pub format: ImageFormat,
    /// Ausgabe „Automatisch“: Auflösung und Farbtiefe stehen erst nach dem Kodieren fest (volle Auflösung mit 256
    /// Farben oder die Ausgabe ohne Farbreduktion). Solche Daten taugen nicht als Original, und die Maße des
    /// Eintrags zieht der Store nach (`Store::settle_output`).
    pub adaptive: bool,
    inner: Arc<(Mutex<State>, Condvar)>,
}

impl ImagePromise {
    /// Rendert (z. B. verkleinert) und kodiert anschließend — im Hintergrund.
    pub fn new(format: ImageFormat, render: impl FnOnce() -> Option<RgbaImage> + Send + 'static) -> Self {
        Self::work(format, false, move || {
            let image = render()?;
            let data = encoded(imageops::encode(&image, format), 1.0);
            Some(Rendered { image, data, scale: 1.0 })
        })
    }

    /// Wie `new`, PNG aber dichter gepackt (`imageops::encode_compact`) und mit Auflösung: für die Datei im
    /// Ablageordner. `scale`: Pixel je Punkt des gerenderten Bildes.
    pub fn compact(format: ImageFormat, scale: f64, render: impl FnOnce() -> Option<RgbaImage> + Send + 'static) -> Self {
        Self::work(format, false, move || {
            let image = render()?;
            let data = encoded(imageops::encode_compact(&image, format), scale);
            Some(Rendered { image, data, scale })
        })
    }

    /// Rendern und Kodieren in einem Schritt, der selbst über Auflösung und Daten entscheidet („Automatisch“).
    pub fn adaptive(format: ImageFormat, work: impl FnOnce() -> Option<Rendered> + Send + 'static) -> Self {
        Self::work(format, true, work)
    }

    fn work(format: ImageFormat, adaptive: bool, work: impl FnOnce() -> Option<Rendered> + Send + 'static) -> Self {
        let promise = Self { format, adaptive, inner: Arc::new((Mutex::new(State::default()), Condvar::new())) };
        let inner = promise.inner.clone();
        std::thread::Builder::new()
            .name("knips-encode".into())
            .spawn(move || {
                let done = match work() {
                    Some(Rendered { image, data, scale }) => State { done: true, image: Some(Arc::new(image)), data: data.map(Arc::new), scale },
                    None => State { done: true, scale: 1.0, ..State::default() },
                };
                let (lock, cv) = &*inner;
                *lock.lock() = done;
                cv.notify_all();
            })
            .expect("Kodier-Thread");
        promise
    }

    /// Fertiges Bild, unverändert kodieren.
    pub fn of(image: RgbaImage, format: ImageFormat) -> Self {
        Self::new(format, move || Some(image))
    }

    /// Bereits kodierte Daten (z. B. aus einer Datei) — keine erneute Kodierung. `scale`: Pixel je Punkt; Dateien
    /// bis 1.0.2 tragen die Auflösung noch nicht, hier kommt sie nach.
    pub fn encoded(image: RgbaImage, data: Vec<u8>, format: ImageFormat, scale: f64) -> Self {
        let state = State { done: true, image: Some(Arc::new(image)), data: Some(Arc::new(dpi::with_scale(data, scale))), scale };
        Self { format, adaptive: false, inner: Arc::new((Mutex::new(state), Condvar::new())) }
    }

    fn wait(&self) -> parking_lot::MutexGuard<'_, State> {
        let (lock, cv) = &*self.inner;
        let mut s = lock.lock();
        while !s.done {
            cv.wait(&mut s);
        }
        s
    }

    pub fn image(&self) -> Option<Arc<RgbaImage>> {
        self.wait().image.clone()
    }

    pub fn data(&self) -> Option<Arc<Vec<u8>>> {
        self.wait().data.clone()
    }

    /// Pixel je Punkt der fertigen Ausgabe: Über 1 steht die Auflösung auch in den Daten (`knips_core::dpi`).
    pub fn scale(&self) -> f64 {
        self.wait().scale
    }
}

/// Kodierte Daten mit Auflösung; Fehler landen im Log.
fn encoded(data: anyhow::Result<Vec<u8>>, scale: f64) -> Option<Vec<u8>> {
    data.map_err(|err| log::error!("Kodieren fehlgeschlagen: {err:#}")).ok().map(|data| dpi::with_scale(data, scale))
}

impl ImageProvider for ImagePromise {
    fn format(&self) -> ImageFormat {
        self.format
    }
    fn encoded(&self) -> Option<Vec<u8>> {
        self.data().map(|d| d.as_ref().clone())
    }
    fn image(&self) -> Option<Arc<RgbaImage>> {
        ImagePromise::image(self)
    }
    fn scale(&self) -> f64 {
        ImagePromise::scale(self)
    }
}

/// Ausgabe (Datei + Zwischenablage) eines Bildes mit `scale` Pixeln pro Punkt: Größe nach `settings.export_size`,
/// im Format `format` — im Hintergrund.
pub fn output_promise(settings: &Settings, scale: f64, format: ImageFormat, render: impl FnOnce() -> Option<RgbaImage> + Send + 'static) -> ImagePromise {
    let shrink = |img: RgbaImage, factor: f64| if factor < 0.999 { imageops::scaled(&img, factor) } else { img };
    if settings.reduces_colors(scale, format) {
        // „Automatisch“: volle Auflösung mit höchstens 256 Farben. Reichen sie nicht, ohne dass man es sähe (Fotos,
        // Videobilder), oder ist das Bild zu groß: verlustfrei wie bisher — bei 200 % in Bildschirmgröße, bei
        // krummer Skalierung in voller Auflösung (`Settings::fallback_factor`).
        let fallback = Settings::fallback_factor(scale);
        return ImagePromise::adaptive(format, move || {
            let full = render()?;
            if let Some(data) = imageops::encode_palette(&full) {
                return Some(Rendered { image: full, data: Some(dpi::with_scale(data, scale)), scale });
            }
            let image = shrink(full, fallback);
            let scale = scale * fallback;
            let data = encoded(imageops::encode_compact(&image, ImageFormat::Png), scale);
            Some(Rendered { image, data, scale })
        });
    }
    let factor = settings.output_factor(scale, format);
    ImagePromise::compact(format, scale * factor, move || render().map(|img| shrink(img, factor)))
}
