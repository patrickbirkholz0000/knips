//! Bildgröße einer Bildschirmaufnahme (`RecordingController.pixelScale` in Swift).

/// Längste Kante eines Videos in Pixeln.
pub const MAX_EDGE: f64 = 4096.0;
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

/// `points`: Bereich in Punkten; `wanted`: gewünschte Pixel je Punkt. Zu große Bilder werden gleichmäßig verkleinert.
pub fn fit(points: (f64, f64), wanted: f64, hevc: bool) -> VideoSize {
    let even = |v: f64| ((v / 2.0).floor() * 2.0).max(2.0) as u32;
    let size = |k: f64| VideoSize { width: even(points.0 * k), height: even(points.1 * k), px_per_point: k };
    let mut k = wanted;
    let longest = points.0.max(points.1) * k;
    if longest > MAX_EDGE {
        k *= MAX_EDGE / longest;
    }
    while !hevc && blocks(size(k)) > H264_MAX_BLOCKS {
        k *= 0.995;
    }
    size(k)
}

fn blocks(size: VideoSize) -> u32 {
    size.width.div_ceil(16) * size.height.div_ceil(16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wh(points: (f64, f64), wanted: f64, hevc: bool) -> (u32, u32) {
        let s = fit(points, wanted, hevc);
        (s.width, s.height)
    }

    #[test]
    fn ordinary_screens_stay_as_they_are() {
        assert_eq!(wh((1920.0, 1080.0), 1.0, false), (1920, 1080));
        assert_eq!(wh((1920.0, 1080.0), 2.0, false), (3840, 2160));
        assert_eq!(wh((1080.0, 1920.0), 2.0, false), (2160, 3840));
        assert_eq!(wh((3840.0, 2400.0), 1.0, false), (3840, 2400));
        assert_eq!(fit((1920.0, 1080.0), 1.5, false).px_per_point, 1.5);
    }

    #[test]
    fn odd_sizes_become_even() {
        assert_eq!(wh((101.0, 57.0), 1.0, false), (100, 56));
        assert_eq!(wh((17.0, 17.0), 1.0, true), (16, 16));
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
            let s = fit(points, 1.0, false);
            assert!(blocks(s) <= H264_MAX_BLOCKS, "{points:?} → {s:?}");
            // Nur so weit verkleinert wie nötig, Seitenverhältnis erhalten.
            assert!(blocks(s) > H264_MAX_BLOCKS * 97 / 100, "{points:?} → {s:?}");
            let ratio = (s.width as f64 / s.height as f64) / (points.0 / points.1);
            assert!((ratio - 1.0).abs() < 0.002, "{points:?} → {s:?}");
        }
    }
}
