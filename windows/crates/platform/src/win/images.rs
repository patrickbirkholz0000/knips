//! Fremde Bilddateien öffnen („Bild öffnen“, Datei aus der Zwischenablage) mit den Bildformaten von Windows: auch TIFF
//! und, mit den Erweiterungen aus dem Microsoft Store, HEIC und AVIF. Windows dreht Fotos dabei aufrecht und rechnet
//! ihre Farben nach sRGB um. Gegenstück auf dem Mac: ImageIO.

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use knips_core::imageops;
use knips_core::RgbaImage;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

use super::util::init_com;

/// Bilddatei öffnen, aufrecht und in sRGB.
pub fn load(path: &Path) -> Result<RgbaImage> {
    let data = std::fs::read(path).context("Die Datei konnte nicht gelesen werden.")?;
    decode(&data).map_err(|err| {
        log::warn!("{}: {err:#}", path.display());
        anyhow!("{}", unreadable(path))
    })
}

/// Bilddaten lesen: erst Windows, sonst die eigenen Leser (PNG, JPEG, GIF, BMP, WebP) — Windows Server und schlanke
/// Fassungen bringen etwa WebP nicht mit.
pub fn decode(data: &[u8]) -> Result<RgbaImage> {
    decode_with_windows(data).or_else(|windows| imageops::decode(data).map_err(|own| anyhow!("Windows: {windows:#}; {own:#}")))
}

fn decode_with_windows(data: &[u8]) -> Result<RgbaImage> {
    init_com();
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(data)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
    let (w, h) = (decoder.OrientedPixelWidth()?, decoder.OrientedPixelHeight()?);
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &BitmapTransform::new()?,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )?
        .join()?
        .DetachPixelData()?;
    RgbaImage::from_raw(w, h, pixels.to_vec()).ok_or_else(|| anyhow!("{} Bytes für {w}×{h} Pixel", pixels.len()))
}

/// Selbsttest: ein TIFF, wie es andere Programme schreiben (die eigenen Leser können keins).
#[cfg(feature = "dev")]
pub fn encode_tiff(image: &RgbaImage) -> Result<Vec<u8>> {
    use windows::Graphics::Imaging::BitmapEncoder;
    use windows::Storage::Streams::DataReader;
    init_com();
    let stream = InMemoryRandomAccessStream::new()?;
    let encoder = BitmapEncoder::CreateAsync(BitmapEncoder::TiffEncoderId()?, &stream)?.join()?;
    encoder.SetPixelData(BitmapPixelFormat::Rgba8, BitmapAlphaMode::Straight, image.width(), image.height(), 96.0, 96.0, image.as_raw())?;
    encoder.FlushAsync()?.join()?;
    let mut data = vec![0u8; stream.Size()? as usize];
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(data.len() as u32)?.join()?;
    reader.ReadBytes(&mut data)?;
    Ok(data)
}

/// Was fehlt, wenn sich eine Datei nicht öffnen lässt: HEIC und AVIF kann Windows erst mit einer Erweiterung.
fn unreadable(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("heic" | "heif") => {
            "Windows kann diese HEIC-Datei nicht öffnen. Dafür braucht es die „HEIF-Bilderweiterungen“ und die \
             „HEVC-Videoerweiterungen“ aus dem Microsoft Store. Oder speichere das Bild vorher als JPEG oder PNG."
        }
        Some("avif") => {
            "Windows kann diese AVIF-Datei nicht öffnen. Dafür braucht es die „AV1 Video Extension“ aus dem Microsoft \
             Store. Oder speichere das Bild vorher als JPEG oder PNG."
        }
        _ => "Die Datei ist kein Bild, das Knips öffnen kann, oder sie ist beschädigt.",
    }
}
