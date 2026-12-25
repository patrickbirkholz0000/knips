//! Knips-Kern: alles, was nicht von Windows abhängt. Läuft und testet auch auf dem Mac
//! (`cargo test -p knips-core`). Die Windows-Teile stehen in `crates/platform`.

pub mod audio;
pub mod cards;
pub mod dpi;
pub mod format;
pub mod geometry;
pub mod gifenc;
pub mod hdr;
pub mod imageops;
pub mod lenient;
pub mod links;
pub mod model;
pub mod mp4;
pub mod ocrtiles;
pub mod redact;
pub mod sensitive;
pub mod settings;
pub mod signature;
pub mod stitch;
pub mod telemetry;
pub mod textlayout;
pub mod textsize;
pub mod tracker;
pub mod update;
pub mod videodetect;
pub mod videosize;

pub use image::RgbaImage;

/// Längste Kante für die Texterkennung (wie `SensitiveDetector.ocrMaxPixel`): auf 4K-Bildern
/// sonst um Größenordnungen langsamer, bei gleicher Trefferzahl.
pub const OCR_MAX_PIXEL: u32 = 2048;
