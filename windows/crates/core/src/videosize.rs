//! Bildgröße einer Bildschirmaufnahme (`RecordingController.pixelScale` in Swift).

use crate::geometry::IRect;

/// Längste Kante eines Videos in Pixeln.
pub const MAX_EDGE: f64 = 4096.0;
/// Kürzeste Kante: Kleinere Bilder lehnt der H.264-Encoder von Windows ab.
pub const MIN_EDGE: f64 = 48.0;
/// So viele Makroblöcke (16×16 Pixel) hat ein H.264-Bild höchstens: Level 5.2, etwa 4096×2304. Mehr nehmen die Encoder
/// nicht an, und kaum ein Gerät spielt es ab.
pub const H264_MAX_BLOCKS: u32 = 36_864;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct VideoSize {
    /// Gerade Zahlen (NV12).
    pub width: u32,
    pub height: u32,
    pub px_per_point: f64,
}

impl VideoSize {
    /// Der Teil des Bereichs (Bildschirmpixel, `scale` je Punkt), der genau in dieses Bild passt. Bei ungeraden Maßen
    /// fällt die letzte Spalte oder Zeile weg. Sonst würde das ganze Bild um einen Pixel gestaucht, und jede Schrift
    /// darin wäre verwaschen.
    pub fn source(&self, area: IRect, scale: f64) -> IRect {
        let part = |px: u32, all: i32| ((px as f64 / self.px_per_point * scale).round() as i32).clamp(1, all.max(1));
        IRect::new(area.x, area.y, part(self.width, area.width), part(self.height, area.height))
    }
}

/// `points`: Bereich in Punkten; `wanted`: gewünschte Pixel je Punkt. Zu große Bilder werden gleichmäßig verkleinert,
/// flache wie eine einzelne Zeile vergrößert. `None`: ein so schmaler Streifen, dass kein Video daraus wird.
pub fn fit(points: (f64, f64), wanted: f64, hevc: bool) -> Option<VideoSize> {
    let (shortest, longest) = (points.0.min(points.1), points.0.max(points.1));
    if shortest <= 0.0 || longest / shortest > MAX_EDGE / MIN_EDGE {
        return None;
    }
    // Der Hauch mehr hält glatte Zahlen glatt: 17 × (48 ÷ 17) soll nicht als 47,99 abgerundet werden.
    let even = |v: f64| (((v + 1e-6) / 2.0).floor() * 2.0).max(2.0) as u32;
    let size = |k: f64| VideoSize { width: even(points.0 * k), height: even(points.1 * k), px_per_point: k };
    let mut k = wanted.min(MAX_EDGE / longest);
    while !hevc && blocks(size(k)) > H264_MAX_BLOCKS {
        k *= 0.995;
    }
    Some(size(k.max(MIN_EDGE / shortest)))
}

fn blocks(size: VideoSize) -> u32 {
    size.width.div_ceil(16) * size.height.div_ceil(16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wh(points: (f64, f64), wanted: f64, hevc: bool) -> (u32, u32) {
        fit(points, wanted, hevc).map(|s| (s.width, s.height)).unwrap_or_default()
    }

    #[test]
    fn ordinary_screens_stay_as_they_are() {
        assert_eq!(wh((1920.0, 1080.0), 1.0, false), (1920, 1080));
        assert_eq!(wh((1920.0, 1080.0), 2.0, false), (3840, 2160));
        assert_eq!(wh((1080.0, 1920.0), 2.0, false), (2160, 3840));
        assert_eq!(wh((3840.0, 2400.0), 1.0, false), (3840, 2400));
        assert_eq!(fit((1920.0, 1080.0), 1.5, false).unwrap().px_per_point, 1.5);
    }

    #[test]
    fn odd_sizes_become_even() {
        assert_eq!(wh((101.0, 57.0), 1.0, false), (100, 56));
        assert_eq!(wh((51.0, 49.0), 1.0, true), (50, 48));
    }

    /// Bildschirmpixel und Videopixel passen genau aufeinander: bei 100 % eins zu eins, sonst im Verhältnis der Skalierung.
    #[test]
    fn source_matches_the_picture_exactly() {
        for (w, h, scale, wanted) in [(801, 601, 1.0, 1.0), (800, 600, 1.0, 1.0), (801, 601, 1.5, 1.5), (1201, 901, 1.5, 1.0), (1603, 1201, 2.0, 1.0), (1603, 1201, 2.0, 2.0), (999, 777, 1.25, 1.0)] {
            let size = fit((w as f64 / scale, h as f64 / scale), wanted, false).unwrap();
            let part = size.source(IRect::new(5, 7, w, h), scale);
            assert_eq!((part.x, part.y), (5, 7));
            for (px, source, all) in [(size.width, part.width, w), (size.height, part.height, h)] {
                let factor = scale / wanted;
                assert!((source as f64 - px as f64 * factor).abs() <= 0.5, "{w}×{h} bei {scale}: {source} für {px}");
                assert!(source <= all && all - source <= (2.0 * factor).ceil() as i32, "{w}×{h} bei {scale}: {source} von {all}");
            }
        }
        let odd = fit((801.0, 601.0), 1.0, false).unwrap();
        assert_eq!(odd.source(IRect::new(0, 0, 801, 601), 1.0), IRect::new(0, 0, 800, 600));
        // Vergrößerte Streifen nehmen den ganzen Bereich.
        let strip = fit((400.0, 20.0), 1.0, false).unwrap();
        assert_eq!(strip.source(IRect::new(0, 0, 400, 20), 1.0), IRect::new(0, 0, 400, 20));
    }

    /// Eine Zeile Text oder ein Fortschrittsbalken: größer als auf dem Bildschirm statt gar nicht.
    #[test]
    fn small_areas_grow_to_what_the_encoder_takes() {
        assert_eq!(wh((640.0, 16.0), 1.0, false), (1920, 48));
        assert_eq!(wh((16.0, 16.0), 1.0, false), (48, 48));
        assert_eq!(wh((16.0, 640.0), 1.0, true), (48, 1920));
        assert_eq!(wh((640.0, 40.0), 2.0, false), (1280, 80), "bei 200 % groß genug");
        for n in 16..48 {
            let s = fit((n as f64, 300.0), 1.0, false).unwrap();
            assert_eq!(s.width, 48, "{n}");
            assert!((s.px_per_point * n as f64 - 48.0).abs() < 1e-6);
        }
        assert_eq!(wh((1365.0, 16.0), 1.0, false), (4094, 48));
        assert_eq!(fit((1920.0, 16.0), 1.0, false), None, "Streifen über den ganzen Bildschirm");
        assert_eq!(fit((0.0, 0.0), 1.0, false), None);
    }

    #[test]
    fn longest_edge_is_limited() {
        assert_eq!(wh((5120.0, 1440.0), 1.0, false), (4096, 1152));
        assert_eq!(wh((5120.0, 2880.0), 1.0, false), (4096, 2304));
        assert_eq!(wh((5120.0, 3200.0), 1.0, true), (4096, 2560));
    }

    #[test]
    fn h264_stays_within_its_level() {
        for points in [(5120.0, 3200.0), (4096.0, 4096.0), (3000.0, 4000.0), (4096.0, 2305.0), (6016.0, 3384.0)] {
            let s = fit(points, 1.0, false).unwrap();
            assert!(blocks(s) <= H264_MAX_BLOCKS, "{points:?} → {s:?}");
            // Nur so weit verkleinert wie nötig, Seitenverhältnis erhalten.
            assert!(blocks(s) > H264_MAX_BLOCKS * 97 / 100, "{points:?} → {s:?}");
            let ratio = (s.width as f64 / s.height as f64) / (points.0 / points.1);
            assert!((ratio - 1.0).abs() < 0.002, "{points:?} → {s:?}");
        }
    }
}
