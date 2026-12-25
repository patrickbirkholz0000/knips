//! Textzeilen in Lesereihenfolge, als Text für die Zwischenablage (`TextLayout` in SensitiveDetector.swift).
//!
//! „Text kopieren“ liest immer das fertige Bild (Zensur eingebrannt, zugeschnitten) — was dort nicht zu sehen
//! ist, kann nicht mitkommen. Verdeckte Wörter aus dem Original herauszurechnen hätte dieselbe Lücke wie jede
//! zweite Rechnung: Sie müsste genau gleich sein wie die Zensur im Bild.

use crate::model::TextLine;

/// Liegt `a` vor `b`? Gleiche Zeile (Mitten näher als die halbe kleinere Höhe) → links zuerst,
/// sonst oben zuerst. Genau der Vergleich vom Mac.
fn before(a: &TextLine, b: &TextLine) -> bool {
    let (ar, br) = (&a.rect, &b.rect);
    if (ar.mid_y() - br.mid_y()).abs() < ar.height.min(br.height) * 0.5 {
        ar.min_x() < br.min_x()
    } else {
        ar.mid_y() < br.mid_y()
    }
}

/// Lesereihenfolge: oben nach unten, innerhalb einer Zeile (Mitten näher als die halbe
/// kleinere Zeilenhöhe) links nach rechts.
///
/// Der Vergleich ist nicht transitiv (Ketten leicht versetzter Zeilen); darum Einfügesortierung
/// — stabil und ohne Panik wie bei `slice::sort_by` mit widersprüchlicher Ordnung.
pub fn sort_reading_order(lines: &mut [TextLine]) {
    for i in 1..lines.len() {
        let mut j = i;
        while j > 0 && before(&lines[j], &lines[j - 1]) {
            lines.swap(j, j - 1);
            j -= 1;
        }
    }
}

/// Text in Lesereihenfolge, eine Zeile je Textzeile. Zeilen auf gleicher Höhe werden mit zwei Leerzeichen
/// verbunden.
pub fn plain_text(lines: &[TextLine]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut last_mid_y: Option<f64> = None;
    for line in lines {
        let text = if line.words.is_empty() { line.text.clone() } else { line.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ") };
        if text.is_empty() {
            continue;
        }
        match (last_mid_y, out.last_mut()) {
            (Some(y), Some(row)) if (line.rect.mid_y() - y).abs() < line.rect.height * 0.5 => {
                row.push_str("  ");
                row.push_str(&text);
            }
            _ => out.push(text),
        }
        last_mid_y = Some(line.rect.mid_y());
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;
    use crate::model::TextWord;

    fn line(x: f64, y: f64, words: &[&str]) -> TextLine {
        let mut cx = x;
        TextLine::from_words(
            words
                .iter()
                .map(|t| {
                    let w = t.chars().count() as f64 * 8.0;
                    let r = TextWord { text: t.to_string(), rect: Rect::new(cx, y, w, 16.0) };
                    cx += w + 8.0;
                    r
                })
                .collect(),
        )
    }

    #[test]
    fn reading_order() {
        let mut lines = vec![
            line(300.0, 52.0, &["rechts"]),
            line(10.0, 100.0, &["unten"]),
            line(10.0, 50.0, &["links"]),
            line(10.0, 10.0, &["oben"]),
        ];
        sort_reading_order(&mut lines);
        let order: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(order, ["oben", "links", "rechts", "unten"]);
    }

    #[test]
    fn sort_never_panics_on_intransitive_input() {
        let mut lines: Vec<TextLine> = (0..300).map(|i| line((i * 37 % 500) as f64, (i * 5 % 97) as f64, &["x"])).collect();
        sort_reading_order(&mut lines);
        assert_eq!(lines.len(), 300);
    }

    #[test]
    fn plain_text_joins_same_row_with_two_spaces() {
        let lines = vec![line(10.0, 10.0, &["Name:", "Erika"]), line(300.0, 11.0, &["Ort"]), line(10.0, 60.0, &["zweite", "Zeile"])];
        assert_eq!(plain_text(&lines), "Name: Erika  Ort\nzweite Zeile");
        assert_eq!(plain_text(&[]), "");
    }

    #[test]
    fn plain_text_line_without_words() {
        let whole = |text: &str, y: f64| TextLine { text: text.into(), rect: Rect::new(0.0, y, 100.0, 16.0), words: vec![] };
        assert_eq!(plain_text(&[whole("ganze Zeile", 0.0)]), "ganze Zeile");
        // Leere Zeilen (nur Flächen erkannt) hinterlassen keinen Umbruch.
        assert_eq!(plain_text(&[whole("oben", 0.0), whole("", 40.0), whole("unten", 80.0)]), "oben\nunten");
    }
}
