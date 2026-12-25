//! Auflösung in Bilddateien. Windows rechnet mit 96 dpi bei 100 %: Trägt ein Bildschirmfoto von einem Bildschirm mit
//! 200 % die Angabe 192 dpi, fügen Word, Outlook und PowerPoint es so groß ein, wie es auf dem Bildschirm war. Ohne
//! Angabe kommt es doppelt so groß an. Auf dem Mac macht das `ImageIOHelper.resolution`/`pointScale` (72 dpi je Punkt).

/// Auflösung bei 100 %.
const BASE_DPI: f64 = 96.0;
const METRES_PER_INCH: f64 = 0.0254;

/// `scale` Pixel je Punkt in fertige PNG- oder JPEG-Daten eintragen. Bei 100 % bleibt die Datei ohne Angabe: Davon geht
/// jedes Programm ohnehin aus. Alles andere (auch Daten mit unerwartetem Aufbau) kommt unverändert zurück.
pub fn with_scale(mut data: Vec<u8>, scale: f64) -> Vec<u8> {
    if !scale.is_finite() || scale <= 1.01 {
        return data;
    }
    if is_png(&data) {
        if let Some((at, len)) = png_resolution(&data) {
            data.drain(at..at + len);
        }
        let ppm = pixels_per_metre(scale);
        let mut body = Vec::with_capacity(13);
        body.extend_from_slice(b"pHYs");
        body.extend_from_slice(&ppm.to_be_bytes());
        body.extend_from_slice(&ppm.to_be_bytes());
        body.push(1); // Einheit: Meter
        let mut chunk = Vec::with_capacity(21);
        chunk.extend_from_slice(&9u32.to_be_bytes());
        chunk.extend_from_slice(&body);
        chunk.extend_from_slice(&crc32(&body).to_be_bytes());
        // Direkt hinter IHDR — die Angabe muss vor den Bilddaten stehen.
        data.splice(PNG_HEADER..PNG_HEADER, chunk);
    } else if is_jfif(&data) {
        let dpi = (BASE_DPI * scale).round().clamp(1.0, u16::MAX as f64) as u16;
        data[13] = 1; // Einheit: Zoll
        data[14..16].copy_from_slice(&dpi.to_be_bytes());
        data[16..18].copy_from_slice(&dpi.to_be_bytes());
    }
    data
}

/// Pixel je Punkt laut Auflösung in den Daten — nur, wenn sie wie eine Bildschirm-Skalierung aussieht (125 %, 150 % …
/// 500 %). 96 dpi schreiben viele Programme immer hinein, 300 dpi kommen von Kamera oder Scanner: Beides sagt nichts
/// darüber, wie groß das Bild gemeint ist.
pub fn scale_in(data: &[u8]) -> Option<f64> {
    let dpi = if is_png(data) {
        let (at, _) = png_resolution(data)?;
        let chunk = data.get(at + 8..at + 17)?;
        (chunk[8] == 1).then(|| u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f64 * METRES_PER_INCH)?
    } else if is_jfif(data) {
        let value = u16::from_be_bytes([data[14], data[15]]) as f64;
        match data[13] {
            1 => value,
            2 => value * 2.54,
            _ => return None,
        }
    } else {
        return None;
    };
    let scale = dpi / BASE_DPI;
    let step = (scale * 4.0).round() / 4.0;
    ((scale - step).abs() < 0.01 && (1.25..=5.0).contains(&step)).then_some(step)
}

/// Pixel je Meter für PNG und Windows-Bitmaps; 0 = keine Angabe (100 %).
pub fn pixels_per_metre(scale: f64) -> u32 {
    if !scale.is_finite() || scale <= 1.01 {
        return 0;
    }
    (BASE_DPI * scale / METRES_PER_INCH).round() as u32
}

/// Länge von Signatur und IHDR.
const PNG_HEADER: usize = 33;

fn is_png(data: &[u8]) -> bool {
    data.len() > PNG_HEADER && data.starts_with(b"\x89PNG\r\n\x1a\n") && &data[12..16] == b"IHDR"
}

/// JPEG, das mit dem JFIF-Kopf beginnt (so schreibt es Knips).
fn is_jfif(data: &[u8]) -> bool {
    data.len() > 20 && data.starts_with(&[0xFF, 0xD8, 0xFF, 0xE0]) && &data[6..11] == b"JFIF\0"
}

/// Lage und Länge des Abschnitts `pHYs`, falls es einen gibt (er steht immer vor den Bilddaten).
fn png_resolution(data: &[u8]) -> Option<(usize, usize)> {
    let mut at = PNG_HEADER;
    loop {
        let head = data.get(at..at + 8)?;
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let end = at.checked_add(len)?.checked_add(12)?;
        match &head[4..8] {
            b"pHYs" if len == 9 && end <= data.len() => return Some((at, end - at)),
            b"IDAT" | b"IEND" => return None,
            _ => at = end,
        }
    }
}

/// Prüfsumme eines PNG-Abschnitts (CRC-32) über die paar Bytes von `pHYs`.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageops::{decode, encode, encode_compact, encode_palette};
    use crate::model::ImageFormat;
    use crate::RgbaImage;
    use image::Rgba;

    fn picture() -> RgbaImage {
        RgbaImage::from_fn(120, 80, |x, y| if (x / 8 + y / 8) % 2 == 0 { Rgba([20, 60, 200, 255]) } else { Rgba([250, 250, 250, 255]) })
    }

    /// Angabe so lesen, wie es ein fremdes Programm täte: mit dem PNG-Leser, der auch die Prüfsummen prüft.
    fn png_dims(data: &[u8]) -> Option<(u32, u32, bool)> {
        let reader = png::Decoder::new(std::io::Cursor::new(data)).read_info().expect("gültiges PNG");
        reader.info().pixel_dims.map(|d| (d.xppu, d.yppu, d.unit == png::Unit::Meter))
    }

    #[test]
    fn known_checksum() {
        // Prüfwert der CRC-32 (IEEE), wie ihn die Fachliteratur angibt.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn png_carries_the_scale_and_stays_the_same_picture() {
        let img = picture();
        for data in [encode(&img, ImageFormat::Png).unwrap(), encode_compact(&img, ImageFormat::Png).unwrap(), encode_palette(&img).unwrap()] {
            assert_eq!(png_dims(&data), None);
            for (scale, ppm) in [(1.25, 4724), (1.5, 5669), (2.0, 7559), (2.25, 8504), (3.0, 11339)] {
                let out = with_scale(data.clone(), scale);
                assert_eq!(out.len(), data.len() + 21);
                assert_eq!(png_dims(&out), Some((ppm, ppm, true)), "{scale}");
                assert_eq!(scale_in(&out), Some(scale), "{scale}");
                assert_eq!(decode(&out).unwrap().as_raw(), decode(&data).unwrap().as_raw());
                // Noch einmal: ersetzt, nicht verdoppelt.
                let again = with_scale(out, 2.0);
                assert_eq!((again.len(), scale_in(&again)), (data.len() + 21, Some(2.0)));
            }
        }
    }

    #[test]
    fn jpeg_carries_the_scale() {
        let data = encode(&picture(), ImageFormat::Jpeg).unwrap();
        assert_eq!(scale_in(&data), None, "ohne Angabe");
        let out = with_scale(data.clone(), 1.5);
        assert_eq!(out.len(), data.len());
        assert_eq!((out[13], &out[14..18]), (1, &[0, 144, 0, 144][..]));
        assert_eq!(scale_in(&out), Some(1.5));
        assert_eq!(decode(&out).unwrap().as_raw(), decode(&data).unwrap().as_raw());
    }

    #[test]
    fn nothing_to_say_at_100_percent() {
        let data = encode(&picture(), ImageFormat::Png).unwrap();
        for scale in [0.0, 1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(with_scale(data.clone(), scale), data);
            assert_eq!(pixels_per_metre(scale), 0);
        }
        assert_eq!(pixels_per_metre(2.0), 7559);
    }

    /// 96, 72 und 300 dpi sagen nichts über die Skalierung; ebenso wenig Unsinn oder fremde Formate.
    #[test]
    fn foreign_resolutions_say_nothing() {
        let img = picture();
        let with_ppm = |ppm: u32| {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, img.width(), img.height());
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_pixel_dims(Some(png::PixelDimensions { xppu: ppm, yppu: ppm, unit: png::Unit::Meter }));
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(img.as_raw()).unwrap();
            writer.finish().unwrap();
            out
        };
        for ppm in [2835, 3780, 11811, 0, u32::MAX] {
            assert_eq!(scale_in(&with_ppm(ppm)), None, "{ppm} Pixel je Meter");
        }
        assert_eq!(scale_in(&with_ppm(5669)), Some(1.5));
        let mut data = b"GIF89a".to_vec();
        data.resize(64, 0);
        assert_eq!(with_scale(data.clone(), 2.0), data);
        assert_eq!(scale_in(&data), None);
        // Abgeschnitten: weder Absturz noch Angabe.
        let png = encode(&img, ImageFormat::Png).unwrap();
        for len in [0, 8, 20, 33, 34, 40] {
            assert_eq!(scale_in(&png[..len]), None);
            with_scale(png[..len].to_vec(), 2.0);
        }
    }
}
