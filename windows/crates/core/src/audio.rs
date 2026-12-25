//! Ton in Bildschirmvideos: Computerton und Mikrofon zu einer Spur mischen, wie `AudioFeed` und `AudioMixdown` auf dem Mac.
//!
//! Beide Quellen liefern Blöcke mit Zeitstempel (Systemuhr, 0 = erstes Bild des Videos). Der Mischer legt jeden Block an seine
//! Stelle: Lücken füllt er mit Stille, Überlappungen schneidet er ab. Die Uhr eines Tongeräts geht nie genau wie die des
//! Rechners. Das gleicht er unhörbar aus (höchstens ein Wert je Block), sonst wären Bild und Ton nach einer halben Stunde
//! hörbar auseinander. Heraus kommt eine lückenlose Spur ab dem ersten Bild.
//!
//! Warum eine Spur: Browser und die meisten Player spielen nur die erste Tonspur.

use std::collections::VecDeque;

/// Werte je Sekunde und Kanal, für alle Quellen und die Ausgabe.
pub const RATE: i64 = 48_000;
/// Zeiten in 100 ns.
const TICKS: i64 = 10_000_000;

/// Bis hier bleibt jeder Wert unverändert (−1,9 dBFS). Sprache allein erreicht das kaum.
const KNEE: f32 = 0.8;
/// Darüber geht es nie. Etwas Luft unter 1, weil AAC Spitzen beim Kodieren um ein paar Prozent anhebt.
const CEILING: f32 = 0.95;

/// Ein Sprung in den Zeitstempeln, der größer ist, gilt sofort als Lücke oder Überlappung.
const JUMP: i64 = RATE / 10;
/// So viel darf eine Quelle dauerhaft daneben liegen, bevor der Mischer sie neu ausrichtet. Einzelne Ausreißer zählen
/// nicht: Die Zeitstempel mancher Treiber schwanken um etliche Millisekunden.
const TOLERANCE: f64 = RATE as f64 / 100.0;
/// Ab hier gleicht er unhörbar aus.
const DRIFT: f64 = RATE as f64 / 500.0;
/// So lange wartet die Mischung auf eine Quelle. Danach gilt sie an dieser Stelle als still (Lautsprecher ohne Ton liefern
/// gar keine Blöcke).
const PATIENCE: i64 = RATE;
/// So weit bleibt die Mischung hinter der Zeit zurück. Wo das Video endet, steht erst beim Stoppen fest, und der Ton soll
/// nicht länger sein.
const HOLD: i64 = RATE / 4;

/// Ein Wert der Mischung: bis `KNEE` unverändert, darüber weich gegen `CEILING`. Zwei laute Stimmen zusammen übersteuern
/// damit nie hart.
pub fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= KNEE {
        return x;
    }
    let room = CEILING - KNEE;
    (KNEE + room * ((a - KNEE) / room).tanh()).copysign(x)
}

/// 100-ns-Einheiten → Werte.
pub fn frames(ticks: i64) -> i64 {
    (ticks as i128 * RATE as i128 / TICKS as i128) as i64
}

/// Werte → 100-ns-Einheiten.
pub fn ticks(frames: i64) -> i64 {
    (frames as i128 * TICKS as i128 / RATE as i128) as i64
}

/// Eine Quelle mit den Werten, die noch nicht gemischt sind.
#[derive(Default)]
struct Lane {
    /// Verschränkt, `channels` Werte je Zeitpunkt; beginnt bei `next - Länge`.
    samples: VecDeque<f32>,
    /// Bis hierhin (Werte ab Videobeginn) ist die Quelle da.
    next: i64,
    /// Geglättete Abweichung der Zeitstempel vom lückenlosen Anschluss.
    drift: Option<f64>,
    silence: i64,
    trimmed: i64,
}

/// Was eine Quelle an Aussetzern hatte (fürs Protokoll), in Sekunden.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gaps {
    pub silence: f64,
    pub trimmed: f64,
}

pub struct Mixer {
    channels: usize,
    lanes: Vec<Lane>,
    /// So viele Werte (je Kanal) sind ausgegeben.
    written: i64,
}

impl Mixer {
    /// `sources`: Zahl der Quellen. `channels`: Kanäle der Ausgabe (1 oder 2).
    pub fn new(sources: usize, channels: usize) -> Mixer {
        Mixer { channels: channels.clamp(1, 2), lanes: (0..sources).map(|_| Lane::default()).collect(), written: 0 }
    }

    /// Ein Block der Quelle `source`: `at` = Zeit seines ersten Werts ab Videobeginn (100 ns), `block` verschränkt mit `from`
    /// Kanälen, 48 kHz. Von mehr als zwei Kanälen zählen die ersten beiden. Mono-Ausgabe: Mittel der ersten beiden — dort
    /// liegt bei Audio-Interfaces das Mikrofon, eine Summe aller Kanäle wäre um ein Vielfaches zu laut.
    pub fn push(&mut self, source: usize, at: i64, block: &[f32], from: usize) {
        let ch = self.channels;
        let written = self.written;
        let Some(lane) = self.lanes.get_mut(source) else { return };
        let mut count = (block.len() / from.max(1)) as i64;
        if from == 0 || count == 0 {
            return;
        }
        // Bis zum ersten Bild gibt es kein Video, also auch keinen Ton.
        let mut start = frames(at);
        let mut skip = 0i64;
        if start < 0 {
            skip = (-start).min(count);
            start += skip;
            count -= skip;
        }
        if count == 0 {
            return;
        }

        let off = start - lane.next;
        let mut one_more = false;
        let drift = match lane.drift {
            Some(d) if off.abs() <= JUMP => d + (off as f64 - d) * 0.1,
            _ => off as f64,
        };
        if off.abs() > JUMP || drift.abs() > TOLERANCE || lane.drift.is_none() {
            // Neu ausrichten: Stille für eine Lücke, eine Überlappung weglassen.
            let shift = if off.abs() > JUMP || lane.drift.is_none() { off } else { drift.round() as i64 };
            if shift > 0 {
                lane.samples.extend(std::iter::repeat_n(0.0, shift as usize * ch));
                lane.next += shift;
                lane.silence += shift;
            } else {
                let cut = (-shift).min(count);
                skip += cut;
                count -= cut;
                lane.trimmed += cut;
            }
            lane.drift = Some(0.0);
        } else if drift > DRIFT {
            one_more = true;
            lane.drift = Some(drift - 1.0);
        } else if drift < -DRIFT && count > 1 {
            skip += 1;
            count -= 1;
            lane.drift = Some(drift + 1.0);
        } else {
            lane.drift = Some(drift);
        }
        if count == 0 {
            return;
        }

        let part = &block[skip as usize * from..(skip + count) as usize * from];
        let mut add = |frame: &[f32]| match (ch, from) {
            (1, 1) => lane.samples.push_back(frame[0]),
            (1, _) => lane.samples.push_back((frame[0] + frame[1]) * 0.5),
            (_, 1) => lane.samples.extend([frame[0], frame[0]]),
            _ => lane.samples.extend([frame[0], frame[1]]),
        };
        if one_more {
            add(&part[..from]);
            count += 1;
        }
        for frame in part.chunks_exact(from) {
            add(frame);
        }
        lane.next += count;

        // Kam er zu spät für die Mischung, ist diese Stelle schon als Stille geschrieben.
        let kept = lane.samples.len() as i64 / ch as i64;
        let late = (written - (lane.next - kept)).clamp(0, kept);
        lane.samples.drain(..late as usize * ch);
    }

    /// Fertige Mischung, soweit alle Quellen da sind. `now`: Zeit ab Videobeginn (100 ns). Aufrufen, bis nichts mehr kommt.
    pub fn take(&mut self, now: i64) -> Option<Mixed> {
        let now = frames(now);
        self.mix(self.ready().max(now - PATIENCE).min(now - HOLD))
    }

    /// Der Rest bis genau `end` (100 ns), mit Stille aufgefüllt. Aufrufen, bis nichts mehr kommt.
    pub fn finish(&mut self, end: i64) -> Option<Mixed> {
        self.mix(frames(end))
    }

    /// Haben alle Quellen bis `end` (100 ns) geliefert?
    pub fn has_all(&self, end: i64) -> bool {
        self.ready() >= frames(end)
    }

    fn ready(&self) -> i64 {
        self.lanes.iter().map(|l| l.next).min().unwrap_or(0)
    }

    pub fn gaps(&self, source: usize) -> Gaps {
        self.lanes.get(source).map_or(Gaps::default(), |l| Gaps { silence: l.silence as f64 / RATE as f64, trimmed: l.trimmed as f64 / RATE as f64 })
    }

    fn mix(&mut self, until: i64) -> Option<Mixed> {
        // Höchstens zwei Sekunden auf einmal: Nach einer langen Pause käme sonst alles in einem Block.
        let until = until.min(self.written + 2 * RATE);
        let count = until - self.written;
        if count <= 0 {
            return None;
        }
        let ch = self.channels;
        let mut sum = vec![0f32; count as usize * ch];
        for lane in &mut self.lanes {
            let have = lane.samples.len() as i64 / ch as i64;
            let start = lane.next - have;
            let from = (start - self.written).clamp(0, count);
            let to = (lane.next - self.written).clamp(from, count);
            let n = (to - from) as usize * ch;
            for (out, v) in sum[from as usize * ch..].iter_mut().zip(lane.samples.drain(..n)) {
                *out += v;
            }
            if lane.next < until {
                lane.next = until;
                lane.drift = None;
            }
        }
        let pcm = sum.iter().map(|v| (soft_limit(*v) * 32_767.0).round() as i16).collect();
        let mixed = Mixed { start: self.written, pcm };
        self.written = until;
        Some(mixed)
    }
}

/// Ein fertiges Stück: 16 Bit verschränkt, `start` = Werte (je Kanal) ab Videobeginn.
#[derive(Debug, PartialEq)]
pub struct Mixed {
    pub start: i64,
    pub pcm: Vec<i16>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: usize = 480;

    fn secs(s: f64) -> i64 {
        (s * TICKS as f64).round() as i64
    }

    /// Alles, was bis `end` herauskommt, dazu die Prüfung, dass die Stücke lückenlos aneinanderliegen.
    fn drain(m: &mut Mixer, end: f64) -> Vec<i16> {
        let mut all: Vec<i16> = vec![];
        while let Some(piece) = m.finish(secs(end)) {
            assert_eq!(piece.start as usize, all.len() / m.channels);
            all.extend(piece.pcm);
        }
        all
    }

    fn tone(freq: f64, level: f32, from: i64, count: usize) -> Vec<f32> {
        (0..count).map(|i| level * (std::f64::consts::TAU * freq * (from + i as i64) as f64 / RATE as f64).sin() as f32).collect()
    }

    /// Anteil von `freq` im Signal (Goertzel), 1 = reiner Ton mit voller Aussteuerung.
    fn level(pcm: &[i16], channels: usize, channel: usize, freq: f64) -> f64 {
        let n = pcm.len() / channels;
        let (mut re, mut im) = (0.0, 0.0);
        for i in 0..n {
            let v = pcm[i * channels + channel] as f64 / 32_767.0;
            let w = std::f64::consts::TAU * freq * i as f64 / RATE as f64;
            re += v * w.cos();
            im += v * w.sin();
        }
        2.0 * (re * re + im * im).sqrt() / n as f64
    }

    #[test]
    fn begrenzer() {
        for v in [-0.8f32, -0.3, 0.0, 0.5, 0.8] {
            assert_eq!(soft_limit(v), v);
        }
        let mut last = 0.8;
        for i in 1..200 {
            let v = soft_limit(0.8 + i as f32 * 0.02);
            assert!(v >= last && v <= CEILING, "{v}");
            last = v;
        }
        assert_eq!(soft_limit(-2.0), -soft_limit(2.0));
    }

    #[test]
    fn zwei_quellen_gleichzeitig() {
        let mut m = Mixer::new(2, 2);
        for i in 0..100 {
            let at = i as i64 * BLOCK as i64;
            let left = tone(440.0, 0.4, at, BLOCK);
            let stereo: Vec<f32> = left.iter().flat_map(|v| [*v, 0.0]).collect();
            m.push(0, ticks(at), &stereo, 2);
            m.push(1, ticks(at), &tone(880.0, 0.3, at, BLOCK), 1);
        }
        let mut out = vec![];
        while let Some(p) = m.take(secs(1.0)) {
            out.extend(p.pcm);
        }
        assert_eq!(out.len(), 36_000 * 2, "alles bis auf die letzte Viertelsekunde, ohne auf die Geduld zu warten");
        assert!(m.has_all(secs(1.0)) && !m.has_all(secs(1.01)));
        out.extend(m.finish(secs(1.0)).unwrap().pcm);
        assert_eq!(out.len(), 48_000 * 2);
        assert!((level(&out, 2, 0, 440.0) - 0.4).abs() < 0.01 && level(&out, 2, 1, 440.0) < 0.01, "Computerton bleibt links");
        assert!((level(&out, 2, 0, 880.0) - 0.3).abs() < 0.01 && (level(&out, 2, 1, 880.0) - 0.3).abs() < 0.01, "Mikrofon auf beiden Seiten");
    }

    #[test]
    fn mikrofon_aus_vielen_kanaelen() {
        // Audio-Interface mit 14 Kanälen, auf den ersten vieren dasselbe Signal: nicht viermal so laut.
        let mut m = Mixer::new(1, 1);
        let voice = tone(300.0, 0.5, 0, 4_800);
        let block: Vec<f32> = voice.iter().flat_map(|v| (0..14).map(move |c| if c < 4 { *v } else { 0.0 })).collect();
        m.push(0, 0, &block, 14);
        assert!((level(&drain(&mut m, 0.1), 1, 0, 300.0) - 0.5).abs() < 0.01);
    }

    #[test]
    fn luecken_und_stille() {
        let mut m = Mixer::new(1, 1);
        // Beginnt 0,5 s nach dem ersten Bild, dann fehlen 0,3 s.
        m.push(0, secs(0.5), &vec![0.5; 4_800], 1);
        m.push(0, secs(0.9), &vec![0.25; 4_800], 1);
        let out = drain(&mut m, 1.5);
        assert_eq!(out.len(), 72_000);
        let loud: Vec<usize> = (0..out.len()).filter(|i| out[*i] != 0).collect();
        assert_eq!((loud[0], *loud.last().unwrap()), (24_000, 47_999));
        assert!(out[28_800..43_200].iter().all(|v| *v == 0) && out[43_200] != 0);
        assert!((m.gaps(0).silence - 0.8).abs() < 1e-6);
    }

    #[test]
    fn ueberlappung_und_vor_dem_ersten_bild() {
        let mut m = Mixer::new(1, 1);
        // Erster Block beginnt 50 ms vor dem ersten Bild; der nächste überlappt um die Hälfte (Sprung über 100 ms).
        m.push(0, -secs(0.05), &vec![0.5; 14_400], 1);
        m.push(0, secs(0.05), &vec![0.25; 14_400], 1);
        let out = drain(&mut m, 0.35);
        assert!(out[..12_000].iter().all(|v| *v == (0.5f32 * 32_767.0).round() as i16), "0,25 s vom ersten Block");
        assert!(out[12_000..].iter().all(|v| *v == (0.25f32 * 32_767.0).round() as i16) && out.len() == 16_800);
        assert!((m.gaps(0).trimmed - 0.2).abs() < 1e-6);
    }

    #[test]
    fn schwankende_zeitstempel_knacken_nicht() {
        // ±8 ms Zittern um die richtige Stelle: kein einziger Wert Stille, höchstens einzelne Werte Ausgleich.
        let mut m = Mixer::new(1, 1);
        let mut seed = 7u32;
        let mut out: Vec<i16> = vec![];
        for i in 0..3_000i64 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let jitter = (seed >> 16) as i64 % 160_000 - 80_000;
            let at = i * BLOCK as i64;
            m.push(0, ticks(at) + if i == 0 { 0 } else { jitter }, &vec![0.5; BLOCK], 1);
            out.extend(m.take(ticks(at)).map(|p| p.pcm).unwrap_or_default());
        }
        assert_eq!(m.gaps(0), Gaps::default());
        assert!(out.iter().all(|v| *v != 0));
        assert_eq!(out.len() as i64, 2_999 * BLOCK as i64 - HOLD);
        assert!((m.ready() - 3_000 * BLOCK as i64).abs() < RATE / 200, "{}", m.ready());
    }

    #[test]
    fn andere_uhr_bleibt_im_takt() {
        // Das Tongerät läuft 0,03 % zu schnell bzw. zu langsam: in 30 Minuten wäre das mehr als eine halbe Sekunde.
        for ppm in [300.0f64, -300.0] {
            let mut m = Mixer::new(1, 1);
            let mut last = 0i64;
            for i in 0..45_000i64 {
                let device = i * BLOCK as i64;
                let at = (device as f64 / (1.0 + ppm / 1e6)).round() as i64;
                m.push(0, ticks(at), &vec![0.1; BLOCK], 1);
                last = at + BLOCK as i64;
                while let Some(p) = m.take(ticks(at)) {
                    assert!(p.pcm.iter().all(|v| *v != 0), "Aussetzer bei {i}");
                }
            }
            assert_eq!(m.gaps(0), Gaps::default());
            assert!((m.ready() - last).abs() < RATE / 200, "{ppm} ppm: {} Werte daneben", m.ready() - last);
        }
    }

    #[test]
    fn stumme_quelle_haelt_nicht_auf() {
        // Lautsprecher ohne Ton liefern keine Blöcke: Das Mikrofon kommt trotzdem, nur eine Sekunde später.
        let mut m = Mixer::new(2, 2);
        let mut out = 0;
        for i in 0..500i64 {
            let at = ticks(i * BLOCK as i64);
            m.push(1, at, &vec![0.5; BLOCK], 1);
            while let Some(p) = m.take(at) {
                assert!(p.pcm.iter().all(|v| *v != 0));
                out += p.pcm.len() as i64 / 2;
            }
        }
        assert!((out - (499 * BLOCK as i64 - RATE)).abs() <= 1, "{out}");
        // Danach spielt der Computer etwas, das zur Hälfte schon zu spät ist.
        let late = m.written;
        m.push(0, ticks(late - 240), &vec![0.25; 960], 2);
        let rest = m.finish(ticks(500 * BLOCK as i64)).unwrap();
        assert_eq!(rest.start, late);
        let both = ((0.75f32) * 32_767.0).round() as i16;
        assert!(rest.pcm[..480].iter().all(|v| *v == both) && rest.pcm[480] != both, "{:?}", &rest.pcm[476..484]);
    }

    #[test]
    fn endet_genau_mit_dem_video() {
        let mut m = Mixer::new(1, 2);
        m.push(0, 0, &vec![0.5; 48_000 * 2 * 3], 2);
        // 2,6 s sind da, das Video endet bei 2,5 s: Bis zum Stoppen darf der Ton nicht darüber hinaus sein.
        let mut total = 0;
        while let Some(p) = m.take(secs(2.6)) {
            total += p.pcm.len();
        }
        assert_eq!(total, 112_800 * 2);
        while let Some(p) = m.finish(secs(2.5)) {
            total += p.pcm.len();
        }
        assert_eq!(total, 120_000 * 2);
        assert!(m.finish(secs(2.5)).is_none());
        // Eine lange Pause kommt in Stücken.
        assert_eq!(m.finish(secs(60.0)).unwrap().pcm.len(), 2 * RATE as usize * 2);
    }
}
