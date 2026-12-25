//! Größerer Text (Windows: Einstellungen → Barrierefreiheit → Textgröße, 100 bis 225 %): um wie viel die Fenster von Knips
//! mitwachsen.

/// So viel Platz brauchen sie, in Punkten: der Video-Editor in der Breite, das Menü in der Höhe.
const ROOM: (f64, f64) = (1024.0, 560.0);

/// `text`: was in Windows eingestellt ist (1,0 bis 2,25). `room`: Arbeitsbereich des Bildschirms in Punkten. Auf einem kleinen
/// Bildschirm wächst Knips nur so weit mit, dass alle Fenster noch ganz darauf passen.
pub fn factor(text: f64, room: (f64, f64)) -> f64 {
    text.min(room.0 / ROOM.0).min(room.1 / ROOM.1).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::factor;

    #[test]
    fn grows_with_the_text() {
        // 1080p bei 100 %, Taskleiste 48.
        assert_eq!(factor(1.0, (1920.0, 1032.0)), 1.0);
        assert_eq!(factor(1.5, (1920.0, 1032.0)), 1.5);
        assert_eq!(factor(2.25, (2560.0, 1392.0)), 2.25);
    }

    #[test]
    fn only_as_far_as_everything_still_fits() {
        // 1080p bei 150 %: In der Höhe bleiben 672 Punkte.
        assert_eq!(factor(1.5, (1280.0, 672.0)), 1.2);
        // Hochkant zählt die Breite.
        assert_eq!(factor(1.5, (1080.0, 1872.0)), 1080.0 / 1024.0);
        // 1366 × 768 bei 125 %: kein Platz, aber kleiner als sonst wird nichts.
        assert_eq!(factor(1.5, (1092.8, 566.4)), 566.4 / 560.0);
        assert_eq!(factor(2.0, (1024.0, 540.0)), 1.0);
        assert_eq!(factor(1.0, (800.0, 552.0)), 1.0);
    }
}
