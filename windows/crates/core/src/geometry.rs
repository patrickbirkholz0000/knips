//! Punkte und Rechtecke wie `CGPoint`/`CGRect` auf dem Mac: Ursprung oben links, y nach unten.
//! Im JSON als `{x, y}` bzw. `{x, y, width, height}`.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// Rechteck mit nicht-negativer Breite/Höhe (`standardized`). Ein „leeres“ Rechteck
/// (`is_null`) entsteht bei Schnittmengen ohne Überlappung — wie `CGRect.null`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const NULL: Rect = Rect { x: f64::INFINITY, y: f64::INFINITY, width: 0.0, height: 0.0 };

    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }

    /// Aus zwei Eckpunkten, egal in welcher Reihenfolge.
    pub fn from_points(a: Point, b: Point) -> Self {
        Self::new(a.x.min(b.x), a.y.min(b.y), (b.x - a.x).abs(), (b.y - a.y).abs())
    }

    pub fn is_null(&self) -> bool {
        !self.x.is_finite() || !self.y.is_finite()
    }
    pub fn min_x(&self) -> f64 {
        self.x
    }
    pub fn min_y(&self) -> f64 {
        self.y
    }
    pub fn max_x(&self) -> f64 {
        self.x + self.width
    }
    pub fn max_y(&self) -> f64 {
        self.y + self.height
    }
    pub fn mid_x(&self) -> f64 {
        self.x + self.width / 2.0
    }
    pub fn mid_y(&self) -> f64 {
        self.y + self.height / 2.0
    }
    pub fn center(&self) -> Point {
        Point::new(self.mid_x(), self.mid_y())
    }
    pub fn area(&self) -> f64 {
        if self.is_null() {
            0.0
        } else {
            self.width * self.height
        }
    }

    pub fn contains(&self, p: Point) -> bool {
        !self.is_null() && p.x >= self.x && p.x < self.max_x() && p.y >= self.y && p.y < self.max_y()
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        !self.intersection(o).is_null()
    }

    /// Schnittmenge; `NULL`, wenn sich die Rechtecke nicht überlappen (Berührung zählt nicht).
    pub fn intersection(&self, o: &Rect) -> Rect {
        if self.is_null() || o.is_null() {
            return Rect::NULL;
        }
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.max_x().min(o.max_x());
        let y1 = self.max_y().min(o.max_y());
        if x1 <= x0 || y1 <= y0 {
            return Rect::NULL;
        }
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_null() {
            return *o;
        }
        if o.is_null() {
            return *self;
        }
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        Rect::new(x0, y0, self.max_x().max(o.max_x()) - x0, self.max_y().max(o.max_y()) - y0)
    }

    /// Wie `CGRect.insetBy`: positive Werte verkleinern, negative vergrößern.
    pub fn inset(&self, dx: f64, dy: f64) -> Rect {
        if self.is_null() {
            return *self;
        }
        let w = self.width - 2.0 * dx;
        let h = self.height - 2.0 * dy;
        if w < 0.0 || h < 0.0 {
            return Rect::NULL;
        }
        Rect::new(self.x + dx, self.y + dy, w, h)
    }

    pub fn offset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    /// Wie `CGRect.integral`: kleinstes Rechteck mit ganzzahligen Kanten, das dieses enthält.
    pub fn integral(&self) -> Rect {
        if self.is_null() {
            return *self;
        }
        let x0 = self.x.floor();
        let y0 = self.y.floor();
        Rect::new(x0, y0, self.max_x().ceil() - x0, self.max_y().ceil() - y0)
    }

    pub fn scaled(&self, f: f64) -> Rect {
        Rect::new(self.x * f, self.y * f, self.width * f, self.height * f)
    }
}

/// Ganzzahliges Rechteck in physischen Pixeln (Bildschirmkoordinaten unter Windows).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl IRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }
    pub fn right(&self) -> i32 {
        self.x + self.width
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn intersection(&self, o: &IRect) -> Option<IRect> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        (x1 > x0 && y1 > y0).then(|| IRect::new(x0, y0, x1 - x0, y1 - y0))
    }
    pub fn offset(&self, dx: i32, dy: i32) -> IRect {
        IRect::new(self.x + dx, self.y + dy, self.width, self.height)
    }
    /// Fenster, von dem kaum noch etwas auf einem Bildschirm liegt (abgesteckt, kleinere Auflösung): die Stelle, an der
    /// man es wieder greifen kann, im nächstgelegenen Arbeitsbereich. `None`: Es ist gut zu sehen und bleibt, wo es ist.
    pub fn pulled_in(&self, work_areas: &[IRect]) -> Option<IRect> {
        const ENOUGH: i32 = 48;
        let (w, h) = (ENOUGH.min(self.width), ENOUGH.min(self.height));
        if work_areas.iter().any(|a| self.intersection(a).is_some_and(|v| v.width >= w && v.height >= h)) {
            return None;
        }
        let center = |r: &IRect| (r.x as i64 + r.width as i64 / 2, r.y as i64 + r.height as i64 / 2);
        let (cx, cy) = center(self);
        let nearest = work_areas.iter().min_by_key(|a| {
            // Abstand zum Rechteck, nicht zu seiner Mitte: Ein breiter Bildschirm daneben ist näher als ein kleiner dahinter.
            let dx = (a.x as i64 - cx).max(cx - a.right() as i64).max(0);
            let dy = (a.y as i64 - cy).max(cy - a.bottom() as i64).max(0);
            dx * dx + dy * dy
        })?;
        // Passt es nicht ganz hinein, zählt die linke obere Ecke.
        let x = self.x.min(nearest.right() - self.width).max(nearest.x);
        let y = self.y.min(nearest.bottom() - self.height).max(nearest.y);
        Some(IRect::new(x, y, self.width, self.height))
    }
    pub fn to_rect(&self) -> Rect {
        Rect::new(self.x as f64, self.y as f64, self.width as f64, self.height as f64)
    }
    pub fn from_rect(r: &Rect) -> IRect {
        let r = r.integral();
        IRect::new(r.x as i32, r.y as i32, r.width as i32, r.height as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersection_and_union() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert_eq!(a.intersection(&b), Rect::new(5.0, 5.0, 5.0, 5.0));
        assert_eq!(a.union(&b), Rect::new(0.0, 0.0, 15.0, 15.0));
        assert!(a.intersection(&Rect::new(20.0, 0.0, 1.0, 1.0)).is_null());
        assert_eq!(Rect::new(0.2, 0.7, 1.0, 1.0).integral(), Rect::new(0.0, 0.0, 2.0, 2.0));
    }

    /// Bildschirm abgesteckt oder kleiner: Verlorene Fenster kommen zurück, sichtbare bleiben stehen.
    #[test]
    fn lost_windows_come_back() {
        let main = IRect::new(0, 0, 1920, 1040);
        let left = IRect::new(-1280, 0, 1280, 984);
        let pin = |x, y| IRect::new(x, y, 400, 300);
        // Ganz oder zum Teil sichtbar (auch über zwei Bildschirme): nichts tun.
        assert_eq!(pin(100, 100).pulled_in(&[main]), None);
        assert_eq!(pin(1800, 900).pulled_in(&[main]), None);
        assert_eq!(pin(-200, 100).pulled_in(&[main, left]), None);
        // Auf dem abgesteckten Bildschirm: an den Rand des verbliebenen, sonst unverändert.
        assert_eq!(pin(2400, 200).pulled_in(&[main]), Some(pin(1520, 200)));
        assert_eq!(pin(-900, 500).pulled_in(&[main]), Some(pin(0, 500)));
        // Nur noch ein Streifen von 20 Pixeln: gilt als weg.
        assert_eq!(pin(1900, 300).pulled_in(&[main]), Some(pin(1520, 300)));
        // Der nähere Bildschirm gewinnt.
        assert_eq!(pin(-2000, 100).pulled_in(&[main, left]), Some(pin(-1280, 100)));
        // Größer als der Bildschirm: oben links beginnen. Winzige Pins brauchen keine 48 Pixel.
        assert_eq!(IRect::new(3000, 0, 2500, 1500).pulled_in(&[main]), Some(IRect::new(0, 0, 2500, 1500)));
        assert_eq!(IRect::new(1890, 10, 30, 30).pulled_in(&[main]), None);
        assert_eq!(pin(0, 0).pulled_in(&[]), None);
    }
}
