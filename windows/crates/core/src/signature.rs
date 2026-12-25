//! Erkennen unveränderter Bilder (VideoRedactor.swift: `FrameSignature`, `ExactSignature`).

use crate::imageops::resample_gray;
use crate::RgbaImage;

/// Graustufenbild (512×288) zum Erkennen unveränderter Bilder vor der Texterkennung. Verglichen wird Punkt für
/// Punkt, nicht im Mittel: Eine einzelne neu getippte Zeile verändert den Mittelwert kaum, soll aber sicher gelesen
/// werden. Kompressionsrauschen bleibt unter 20 Helligkeitsstufen; im Zweifel wird einmal zu oft erkannt.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameSignature {
    pub pixels: Vec<u8>,
}

impl FrameSignature {
    pub fn new(img: &RgbaImage) -> Self {
        Self { pixels: resample_gray(img, 512, 288) }
    }
    pub fn matches(&self, other: &FrameSignature) -> bool {
        same_within(&self.pixels, &other.pixels, 20)
    }
}

/// Kein Punkt weicht mehr als `limit` Helligkeitsstufen ab.
fn same_within(a: &[u8], b: &[u8], limit: u8) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= limit)
}

/// 160×90 Graustufen: Kompressionsrauschen bleibt unter 24 Stufen, ein bewegter Mauszeiger oder
/// ein getipptes Zeichen liegt darüber. `matches`: kein Pixel weicht mehr als 24 ab.
#[derive(Clone, Debug, PartialEq)]
pub struct ExactSignature {
    pub pixels: Vec<u8>,
}

impl ExactSignature {
    pub fn new(img: &RgbaImage) -> Self {
        Self { pixels: resample_gray(img, 160, 90) }
    }
    pub fn matches(&self, other: &ExactSignature) -> bool {
        same_within(&self.pixels, &other.pixels, 24)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn base() -> RgbaImage {
        RgbaImage::from_fn(1280, 720, |x, y| {
            let v = if (x / 40 + y / 40) % 2 == 0 { 200 } else { 60 };
            Rgba([v, v, v, 255])
        })
    }

    #[test]
    fn identical_and_noisy_frames_match() {
        let a = base();
        let mut b = a.clone();
        for (i, p) in b.pixels_mut().enumerate() {
            let n = ((i * 2654435761) >> 28) as i32 % 3 - 1; // ±1 Rauschen
            for c in 0..3 {
                p[c] = (p[c] as i32 + n).clamp(0, 255) as u8;
            }
        }
        assert!(FrameSignature::new(&a).matches(&FrameSignature::new(&a)));
        assert!(FrameSignature::new(&a).matches(&FrameSignature::new(&b)));
        assert!(ExactSignature::new(&a).matches(&ExactSignature::new(&b)));
    }

    /// Eine einzelne neue Zeile in kleiner Schrift auf einer sonst stehenden 4K-Aufnahme (für die Texterkennung auf
    /// 2048 px verkleinert): Der frühere Mittelwert über 32×18 Punkte übersah sie, die Auto-Zensur las sie nie.
    #[test]
    fn single_new_line_is_a_change() {
        let a = RgbaImage::from_pixel(2048, 1152, Rgba([255, 255, 255, 255]));
        let mut b = a.clone();
        // Schrift mit 7 px Höhe: Striche 1 px breit, jeder dritte Punkt, auf 170 px Länge.
        for y in 600..607 {
            for x in (300..470).step_by(3) {
                b.put_pixel(x, y, Rgba([40, 40, 40, 255]));
            }
        }
        assert!(!FrameSignature::new(&a).matches(&FrameSignature::new(&b)));
        let mean = |img: &RgbaImage| crate::imageops::resample_gray(img, 32, 18);
        let diff: u32 = mean(&a).iter().zip(mean(&b)).map(|(x, y)| x.abs_diff(y) as u32).sum();
        assert!((diff as f64) / (32.0 * 18.0) < 1.5, "Gegenprobe: der alte Mittelwert merkt nichts");
    }

    #[test]
    fn small_cursor_is_a_change() {
        let a = base();
        let mut b = a.clone();
        // schwarzer Mauszeiger ~ 16×24 px auf weißer Fläche
        for y in 80..104 {
            for x in 80..96 {
                b.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        assert!(!ExactSignature::new(&a).matches(&ExactSignature::new(&b)));
        assert!(!FrameSignature::new(&a).matches(&FrameSignature::new(&b)));
    }

    #[test]
    fn real_change_is_detected() {
        let a = base();
        let b = RgbaImage::from_pixel(1280, 720, Rgba([255, 255, 255, 255]));
        assert!(!FrameSignature::new(&a).matches(&FrameSignature::new(&b)));
        assert!(!ExactSignature::new(&a).matches(&ExactSignature::new(&b)));
        assert_eq!(FrameSignature::new(&a).pixels.len(), 512 * 288);
        assert_eq!(ExactSignature::new(&a).pixels.len(), 160 * 90);
    }

    #[test]
    fn thresholds() {
        let g = |v: u8| RgbaImage::from_pixel(64, 36, Rgba([v, v, v, 255]));
        // 20 Stufen noch gleich (Rauschen), 21 nicht
        assert!(FrameSignature::new(&g(100)).matches(&FrameSignature::new(&g(120))));
        assert!(!FrameSignature::new(&g(100)).matches(&FrameSignature::new(&g(121))));
        // 24 Stufen noch gleich, 25 nicht
        assert!(ExactSignature::new(&g(100)).matches(&ExactSignature::new(&g(124))));
        assert!(!ExactSignature::new(&g(100)).matches(&ExactSignature::new(&g(125))));
    }
}
