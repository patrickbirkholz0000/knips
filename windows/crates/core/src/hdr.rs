//! Bildschirme mit eingeschaltetem HDR. Windows mischt dort in linearem Licht (scRGB, vier 16-Bit-Gleitkommazahlen je Pixel,
//! 1,0 = 80 cd/m²) und zeigt gewöhnliche Inhalte heller an, so hell wie unter Einstellungen → HDR als „Helligkeit von
//! SDR-Inhalten“ eingestellt. Fotografiert man so einen Bildschirm in 8 Bit, schneidet Windows bei 80 cd/m² ab, und alles
//! Helle läuft zu Weiß zusammen.
//!
//! Hier geht es genau zurück: Was ein Programm in gewöhnlichen Farben gezeichnet hat, kommt mit denselben Zahlen heraus. Was
//! heller ist als Weiß (HDR-Videos, Spiele), wird Weiß bzw. die hellste Farbe mit demselben Ton.

use crate::RgbaImage;

/// Feinheit der Tabelle zurück zu sRGB, für die Pixel, die heller sind als Weiß.
const STEPS: usize = 16_384;
/// Markierung in `ToSdr::table`: heller als Weiß.
const BRIGHT: u16 = 0x100;

/// Umrechnung für einen Bildschirm, je Farbwert ein Blick in eine Tabelle.
pub struct ToSdr {
    white: f32,
    /// Für jede 16-Bit-Zahl der Wert in sRGB.
    table: Vec<u16>,
    /// Lineares Licht 0…1 → sRGB.
    encode: Vec<u8>,
}

/// 16-Bit-Gleitkomma → Zahl. „Keine Zahl“ gilt als 0.
fn half(bits: u16) -> f32 {
    let fraction = (bits & 0x3ff) as f32;
    let value = match (bits >> 10) & 0x1f {
        0 => fraction * 2f32.powi(-24),
        31 if fraction == 0.0 => f32::INFINITY,
        31 => 0.0,
        exponent => (1.0 + fraction / 1024.0) * 2f32.powi(exponent as i32 - 15),
    };
    if bits & 0x8000 == 0 { value } else { -value }
}

/// Lineares Licht 0…1 → sRGB 0…255.
fn srgb(linear: f32) -> u8 {
    let v = if linear <= 0.003_130_8 { 12.92 * linear } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

impl ToSdr {
    /// `white`: Helligkeit gewöhnlicher Inhalte, 1,0 = 80 cd/m².
    pub fn new(white: f32) -> ToSdr {
        let white = if white.is_finite() && white > 0.0 { white } else { 1.0 };
        let value = |bits: u16| {
            let linear = half(bits) / white;
            // Weiß selbst liegt durch die Rundung mal knapp über 1.
            if linear > 1.001 { BRIGHT } else { srgb(linear.max(0.0)) as u16 }
        };
        ToSdr { white, table: (0..=u16::MAX).map(value).collect(), encode: (0..=STEPS).map(|i| srgb(i as f32 / STEPS as f32)).collect() }
    }

    pub fn white(&self) -> f32 {
        self.white
    }

    /// Ein Pixel: Rot, Grün, Blau.
    #[inline]
    fn pixel(&self, rgb: [u16; 3]) -> [u8; 3] {
        let v = rgb.map(|bits| self.table[bits as usize]);
        if (v[0] | v[1] | v[2]) & BRIGHT == 0 {
            return v.map(|v| v as u8);
        }
        // Alle drei im selben Verhältnis dunkler, bis die hellste passt. Jede für sich gekappt verschöbe den Farbton.
        let light = rgb.map(|bits| half(bits).clamp(0.0, f32::MAX));
        let most = light[0].max(light[1]).max(light[2]);
        light.map(|l| self.encode[(l / most * STEPS as f32 + 0.5) as usize])
    }

    /// Rechnet Zeilen um (`src`: vier 16-Bit-Zahlen je Pixel, `stride` Bytes je Zeile) nach `out`, vier Bytes je Pixel ohne
    /// Rand: Rot, Grün, Blau, Deckung, mit `bgra` Blau zuerst. `opaque`: überall deckend, sonst ist die Farbe mit der Deckung
    /// malgenommen und wird zurückgerechnet. Große Bilder auf mehreren Threads.
    pub fn convert(&self, width: usize, stride: usize, src: &[u8], opaque: bool, bgra: bool, out: &mut [u8]) {
        if width == 0 {
            return;
        }
        let rows = out.len() / (width * 4);
        let threads = if width * rows < 500_000 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get()).min(8) };
        let share = rows.div_ceil(threads).max(1);
        std::thread::scope(|s| {
            for (part, out) in out.chunks_mut(share * width * 4).enumerate() {
                let src = src.get(part * share * stride..).unwrap_or_default();
                let mut work = move || self.rows(width, stride, src, opaque, bgra, out);
                if threads == 1 {
                    work();
                } else {
                    s.spawn(work);
                }
            }
        });
    }

    fn rows(&self, width: usize, stride: usize, src: &[u8], opaque: bool, bgra: bool, out: &mut [u8]) {
        for (y, line) in out.chunks_exact_mut(width * 4).enumerate() {
            let Some(row) = src.get(y * stride..y * stride + width * 8) else { break };
            for (d, s) in line.chunks_exact_mut(4).zip(row.chunks_exact(8)) {
                let bits = |i: usize| u16::from_le_bytes([s[2 * i], s[2 * i + 1]]);
                let alpha = if opaque { 1.0 } else { half(bits(3)).clamp(0.0, 1.0) };
                let [r, g, b] = if alpha == 1.0 {
                    self.pixel([bits(0), bits(1), bits(2)])
                } else if alpha == 0.0 {
                    [0; 3]
                } else {
                    [0, 1, 2].map(|i| srgb((half(bits(i)) / (self.white * alpha)).clamp(0.0, 1.0)))
                };
                d.copy_from_slice(&if bgra { [b, g, r, 0] } else { [r, g, b, 0] });
                d[3] = (alpha * 255.0).round() as u8;
            }
        }
    }

    pub fn image(&self, width: u32, height: u32, stride: usize, src: &[u8], opaque: bool) -> RgbaImage {
        let mut out = RgbaImage::new(width, height);
        self.convert(width as usize, stride, src, opaque, false, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zahl → 16-Bit-Gleitkomma, auf die nächste gerundet (wie es die Grafikkarte ablegt).
    fn to_half(v: f32) -> u16 {
        if v == f32::INFINITY {
            return 0x7c00;
        }
        let sign = if v < 0.0 { 0x8000 } else { 0 };
        let v = v.abs();
        if v < 2f32.powi(-14) {
            return sign | (v * 2f32.powi(24)).round() as u16;
        }
        let exponent = v.log2().floor() as i32;
        let fraction = ((v / 2f32.powi(exponent) - 1.0) * 1024.0).round() as u16;
        sign | (((exponent + 15) as u16) << 10) + fraction
    }

    /// sRGB → lineares Licht.
    fn linear(v: u8) -> f32 {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }

    fn pixel(r: f32, g: f32, b: f32, a: f32) -> Vec<u8> {
        [r, g, b, a].iter().flat_map(|v| to_half(*v).to_le_bytes()).collect()
    }

    #[test]
    fn numbers_survive_the_way_there_and_back() {
        for v in [0.0, 1.0, -1.0, 0.5, 2.5, 6.1035156e-5, 5.9604645e-8, 65504.0, f32::INFINITY] {
            assert_eq!(half(to_half(v)), v);
        }
        assert_eq!(half(0x7e01), 0.0);
    }

    #[test]
    fn ordinary_colours_come_back_exactly() {
        // 80, 120, 200, 240 und 480 cd/m².
        for white in [1.0, 1.5, 2.5, 3.0, 6.0] {
            let sdr = ToSdr::new(white);
            let src: Vec<u8> = (0..=255u8).flat_map(|v| pixel(linear(v) * white, linear(255 - v) * white, linear(v / 2) * white, 1.0)).collect();
            let img = sdr.image(16, 16, 128, &src, true);
            for (i, p) in img.pixels().enumerate() {
                let v = i as u8;
                assert_eq!(p.0, [v, 255 - v, v / 2, 255], "Weiß bei {white}");
            }
        }
    }

    #[test]
    fn brighter_than_white_keeps_its_hue() {
        let sdr = ToSdr::new(2.5);
        let src = [pixel(10.0, 10.0, 10.0, 1.0), pixel(10.0, 5.0, 0.0, 1.0), pixel(f32::INFINITY, 1.0, -3.0, 1.0), pixel(-0.2, 2.5, 0.0, 1.0)].concat();
        let img = sdr.image(4, 1, 32, &src, true);
        assert_eq!(img.get_pixel(0, 0).0, [255; 4]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 188, 0, 255]);
        assert_eq!(img.get_pixel(2, 0).0, [255, 0, 0, 255]);
        // Farben, die sRGB nicht kennt, haben negative Anteile.
        assert_eq!(img.get_pixel(3, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn transparent_windows_and_the_order_for_videos() {
        let sdr = ToSdr::new(2.0);
        let half_red = [pixel(linear(200) * 2.0 * 0.5, 0.0, 0.0, 0.5), pixel(0.0, 0.0, 0.0, 0.0)].concat();
        let img = sdr.image(2, 1, 16, &half_red, false);
        assert_eq!((img.get_pixel(0, 0).0, img.get_pixel(1, 0).0), ([200, 0, 0, 128], [0; 4]));
        let mut out = [9u8; 4];
        sdr.convert(1, 8, &pixel(linear(200) * 2.0, linear(100) * 2.0, linear(50) * 2.0, 1.0), true, true, &mut out);
        assert_eq!(out, [50, 100, 200, 255]);
    }

    #[test]
    fn large_images_on_several_threads_with_padded_rows() {
        let (w, h, stride) = (1_000usize, 777usize, 8_192usize);
        let sdr = ToSdr::new(3.0);
        let mut src = vec![0xffu8; stride * h];
        for y in 0..h {
            for x in 0..w {
                let v = linear(((x * 7 + y * 13) % 256) as u8) * 3.0;
                src[y * stride + x * 8..y * stride + x * 8 + 8].copy_from_slice(&pixel(v, v, v, 1.0));
            }
        }
        let img = sdr.image(w as u32, h as u32, stride, &src, true);
        assert!(img.enumerate_pixels().all(|(x, y, p)| p.0[0] == ((x * 7 + y * 13) % 256) as u8));
        // Zu wenige Daten: Der Rest bleibt leer, statt abzustürzen.
        assert_eq!(sdr.image(4, 4, 32, &src[..40], true).get_pixel(3, 3).0, [0; 4]);
    }

    /// Tempo: `cargo test --release -p knips-core hdr -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn speed_4k() {
        let (w, h) = (3840usize, 2160usize);
        let sdr = ToSdr::new(2.5);
        for (name, share) in [("gewöhnlich", 0), ("ein Fünftel heller als Weiß", 5)] {
            let src: Vec<u8> = (0..w * h).flat_map(|i| pixel(if share > 0 && i % share == 0 { 8.0 } else { linear((i % 251) as u8) * 2.5 }, 0.5, 1.2, 1.0)).collect();
            let mut out = vec![0u8; w * h * 4];
            let start = std::time::Instant::now();
            sdr.convert(w, w * 8, &src, true, true, &mut out);
            println!("4K, {name}: {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
        }
        let start = std::time::Instant::now();
        ToSdr::new(1.7);
        println!("Tabelle: {:.1} ms", start.elapsed().as_secs_f64() * 1000.0);
    }
}
