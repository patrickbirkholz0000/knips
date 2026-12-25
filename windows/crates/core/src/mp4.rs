//! Aufnahmen stehen während des Schreibens in Stücken auf der Platte (fragmentiertes MP4, `moof` + `mdat`). Nach einem Absturz,
//! einem Stromausfall oder auf voller Platte ist damit alles bis zum letzten Stück lesbar. Fertig soll es ein gewöhnliches Video
//! sein, mit einem Verzeichnis statt vieler: Das spielt jedes Programm, und jede Stelle ist sofort da.
//!
//! [`flatten`] baut es um, ohne Bild und Ton zu bewegen: Das neue Verzeichnis kommt ans Ende, die alten Köpfe werden zu leeren
//! Kästen (`free`). Auch bei Gigabytes dauert das nur einen Augenblick, und es lässt sich zurücknehmen.

use std::io::{Read, Seek, SeekFrom, Write};

use anyhow::{ensure, Context, Result};

type Kind = [u8; 4];

/// Endet das Bild um mehr als das vor dem Ton (Sekunden), ist die Aufnahme abgebrochen.
const STANDS: f64 = 0.1;

/// Eine Datei, die sich auch kürzen lässt.
pub trait Storage: Read + Write + Seek {
    fn cut(&mut self, length: u64) -> std::io::Result<()>;
}

impl Storage for std::fs::File {
    fn cut(&mut self, length: u64) -> std::io::Result<()> {
        self.set_len(length)
    }
}

/// Ein Kasten der obersten Ebene.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Block {
    kind: Kind,
    start: u64,
    header: u64,
    size: u64,
}

/// Vorgaben für alle Bilder eines Stücks (`trex`, `tfhd`).
#[derive(Clone, Copy, Debug, Default)]
struct Defaults {
    description: u32,
    duration: u32,
    size: u32,
    flags: u32,
}

/// Ein Bild oder ein Block Ton.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sample {
    /// Beginn in der Zeit der Spur.
    time: i64,
    duration: u32,
    size: u32,
    /// Verschobene Anzeige (nur mit B-Bildern).
    shift: i32,
    /// Schlüsselbild: Ab hier lässt sich lesen, ohne etwas davor zu kennen.
    key: bool,
}

/// Was auf der Platte direkt aufeinander folgt.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chunk {
    offset: u64,
    count: u32,
    description: u32,
}

struct Track {
    id: u32,
    timescale: u32,
    /// H.264 oder HEVC: Jedes Bild beginnt mit seiner Länge.
    video: bool,
    defaults: Defaults,
    /// Hier geht es weiter, wenn das nächste Stück keine Zeit nennt.
    next: i64,
    samples: Vec<Sample>,
    chunks: Vec<Chunk>,
}

/// Ergebnis von [`flatten`].
#[derive(Debug)]
pub struct Flat {
    /// Länge der längsten Spur.
    pub seconds: f64,
    /// So viele Stücke waren es.
    pub fragments: usize,
    /// Was an den geänderten Stellen stand, und wie lang die Datei war.
    before: Vec<(u64, Vec<u8>)>,
    length: u64,
}

/// Macht aus einem Video in Stücken ein gewöhnliches. `None`: Es ist schon eines. Was am Ende unvollständig ist (Absturz mitten im
/// Schreiben), fällt weg. Nach einem Fehler steht die Datei wieder da wie vorher.
pub fn flatten(file: &mut impl Storage) -> Result<Option<Flat>> {
    let length = file.seek(SeekFrom::End(0))?;
    let (blocks, readable) = blocks(file, length)?;
    if !blocks.iter().any(|b| &b.kind == b"moof") {
        return Ok(None);
    }
    let mut flat = Flat { seconds: 0.0, fragments: 0, before: vec![], length };
    match rebuild(file, &blocks, readable, &mut flat) {
        Ok(()) => Ok(Some(flat)),
        Err(err) => {
            flat.undo(file).context("Datei ließ sich nicht zurückstellen")?;
            Err(err)
        }
    }
}

impl Flat {
    /// Nimmt den Umbau zurück.
    pub fn undo(self, file: &mut impl Storage) -> Result<()> {
        for (at, old) in self.before.iter().rev() {
            file.seek(SeekFrom::Start(*at))?;
            file.write_all(old)?;
        }
        file.cut(self.length)?;
        file.flush()?;
        Ok(())
    }

    /// Überschreibt und merkt sich, was dort stand.
    fn patch(&mut self, file: &mut impl Storage, at: u64, new: &[u8]) -> Result<()> {
        let mut old = vec![0; new.len()];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut old)?;
        self.before.push((at, old));
        file.seek(SeekFrom::Start(at))?;
        file.write_all(new)?;
        Ok(())
    }

    /// Macht aus einem Kasten einen leeren. Der Inhalt bleibt stehen, nur liest ihn niemand mehr.
    fn blank(&mut self, file: &mut impl Storage, block: &Block) -> Result<()> {
        self.patch(file, block.start + 4, b"free")
    }
}

fn rebuild(file: &mut impl Storage, blocks: &[Block], readable: u64, flat: &mut Flat) -> Result<()> {
    let of = |kinds: &'static [&'static Kind]| blocks.iter().filter(move |b| kinds.contains(&&b.kind));
    // Das Verzeichnis vom Anfang beschreibt die Spuren und nennt Vorgaben für die Stücke (`mvex`).
    let mut index = None;
    for block in of(&[b"moov"]) {
        let data = content(file, block)?;
        if inner(&data)?.iter().any(|(kind, _)| kind == b"mvex") {
            index = Some(data);
            break;
        }
        // Ein früherer Umbau kam nicht zu Ende: Das neue Verzeichnis gilt schon, die alten Köpfe stehen noch da.
        let head = part(&inner(&data)?, b"mvhd")?.to_vec();
        flat.seconds = duration(&head)? as f64 / timescale(&head)? as f64;
    }
    let Some(index) = index else {
        ensure!(flat.seconds > 0.0, "kein Verzeichnis");
        for block in of(&[b"moof", b"mfra", b"sidx"]) {
            flat.fragments += (&block.kind == b"moof") as usize;
            flat.blank(file, block)?;
        }
        return Ok(file.flush()?);
    };

    let mut tracks = tracks(&index)?;
    for block in of(&[b"moof"]) {
        let data = content(file, block)?;
        let before: Vec<_> = tracks.iter().map(|t| (t.samples.len(), t.chunks.len())).collect();
        if let Err(err) = fragment(&mut tracks, &data, block, readable).and_then(|()| check_written(file, &tracks, &before)) {
            log::info!("Video endet nach {} Stücken: {err:#}", flat.fragments);
            for (track, (samples, chunks)) in tracks.iter_mut().zip(before) {
                track.samples.truncate(samples);
                track.chunks.truncate(chunks);
            }
            break;
        }
        flat.fragments += 1;
    }
    tracks.retain(|t| !t.samples.is_empty());
    ensure!(!tracks.is_empty(), "kein vollständiges Stück");
    flat.seconds = tracks.iter().map(Track::seconds).fold(0.0, f64::max);
    // Der Ton kommt weiter als das Bild, wenn sich nichts bewegt hat. Das letzte Bild steht dann, bis er endet.
    for track in tracks.iter_mut().filter(|t| t.video) {
        let missing = flat.seconds - track.seconds();
        if let Some(last) = track.samples.last_mut().filter(|_| missing > STANDS) {
            last.duration = u32::try_from(last.duration as i64 + (missing * track.timescale as f64).round() as i64)?;
        }
    }
    let directory = directory(&index, &tracks)?;

    // Bricht auch das ab, ist die Datei nach jedem Schritt noch lesbar: Der unvollständige Rest wird ein leerer Kasten, das neue
    // Verzeichnis kommt als leerer dahinter und gilt erst, wenn es ganz da ist.
    if flat.length > readable {
        let rest = flat.length - readable;
        if rest < 8 {
            file.seek(SeekFrom::End(0))?;
            file.write_all(&vec![0; 8 - rest as usize])?;
        }
        flat.patch(file, readable, &empty(rest.max(8)))?;
    }
    let at = file.seek(SeekFrom::End(0))?;
    file.write_all(&directory)?;
    file.flush()?;
    file.seek(SeekFrom::Start(at + 4))?;
    file.write_all(b"moov")?;
    for block in of(&[b"moov", b"moof", b"mfra", b"sidx"]) {
        flat.blank(file, block)?;
    }
    Ok(file.flush()?)
}

/// Kopf eines leeren Kastens von `size` Bytes.
fn empty(size: u64) -> Vec<u8> {
    match u32::try_from(size) {
        Ok(size) => [&size.to_be_bytes(), &b"free"[..]].concat(),
        Err(_) => [&1u32.to_be_bytes(), &b"free"[..], &size.to_be_bytes()].concat(),
    }
}

// ------------------------------------------------------------------ Lesen

/// Zahlen der Reihe nach.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>().context("Kasten zu kurz")?;
        self.0 = rest;
        Ok(*head)
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.take()?))
    }
    /// 32 Bit in Fassung 0, 64 in Fassung 1.
    fn wide(&mut self, version: u8) -> Result<u64> {
        if version == 0 { Ok(self.u32()? as u64) } else { self.u64() }
    }
}

/// Kästen der obersten Ebene, und bis wohin sie vollständig sind.
fn blocks(file: &mut impl Storage, length: u64) -> Result<(Vec<Block>, u64)> {
    let mut all = vec![];
    let mut at = 0;
    while at + 8 <= length {
        file.seek(SeekFrom::Start(at))?;
        let mut head = [0u8; 16];
        let known = (length - at).min(16) as usize;
        file.read_exact(&mut head[..known])?;
        let mut r = Reader(&head[..known]);
        let (small, kind) = (r.u32()?, r.take::<4>()?);
        let (header, size) = match small {
            1 if known == 16 => (16, r.u64()?),
            n => (8, n as u64),
        };
        // Größe 0 oder 1: noch nicht eingetragen. Nullen: Die Platte kam vor dem Stromausfall nicht mehr dazu.
        if size < header || size > length - at || !kind.iter().all(|c| c.is_ascii_graphic() || *c == b' ') {
            break;
        }
        all.push(Block { kind, start: at, header, size });
        at += size;
    }
    Ok((all, at))
}

fn content(file: &mut impl Storage, block: &Block) -> Result<Vec<u8>> {
    let size = block.size - block.header;
    ensure!(size < 64 << 20, "Kasten zu groß");
    let mut data = vec![0; size as usize];
    file.seek(SeekFrom::Start(block.start + block.header))?;
    file.read_exact(&mut data)?;
    Ok(data)
}

type Parts<'a> = Vec<(Kind, &'a [u8])>;

/// Kästen in einem Kasten.
fn inner(data: &[u8]) -> Result<Parts<'_>> {
    let mut all = vec![];
    let mut rest = data;
    while rest.len() >= 8 {
        let mut r = Reader(rest);
        let (size, kind) = (r.u32()? as usize, r.take::<4>()?);
        ensure!((8..=rest.len()).contains(&size), "beschädigter Kasten");
        all.push((kind, &rest[8..size]));
        rest = &rest[size..];
    }
    Ok(all)
}

fn find<'a>(parts: &Parts<'a>, kind: &Kind) -> Option<&'a [u8]> {
    parts.iter().find(|(k, _)| k == kind).map(|(_, data)| *data)
}

fn part<'a>(parts: &Parts<'a>, kind: &Kind) -> Result<&'a [u8]> {
    find(parts, kind).with_context(|| format!("{} fehlt", String::from_utf8_lossy(kind)))
}

/// `mvhd`, `mdhd` und `tkhd` beginnen gleich: Fassung, zwei Zeitpunkte, dann Zeitmaß bzw. Nummer.
fn after_dates(head: &[u8]) -> Result<(u8, Reader<'_>)> {
    let version = *head.first().context("Kasten zu kurz")?;
    let skip = if version == 0 { 12 } else { 20 };
    Ok((version, Reader(head.get(skip..).context("Kasten zu kurz")?)))
}

fn timescale(head: &[u8]) -> Result<u32> {
    let scale = after_dates(head)?.1.u32()?;
    ensure!(scale > 0, "kein Zeitmaß");
    Ok(scale)
}

fn duration(head: &[u8]) -> Result<u64> {
    let (version, mut r) = after_dates(head)?;
    r.u32()?;
    r.wide(version)
}

/// Kasten `stbl` einer Spur (Beschreibung und Tabellen).
fn tables<'a>(media: &Parts<'a>) -> Result<Parts<'a>> {
    inner(part(&inner(part(media, b"minf")?)?, b"stbl")?)
}

fn tracks(index: &[u8]) -> Result<Vec<Track>> {
    let parts = inner(index)?;
    let mut defaults = vec![];
    for (kind, data) in inner(part(&parts, b"mvex")?)? {
        if &kind == b"trex" {
            let mut r = Reader(data);
            r.u32()?;
            defaults.push((r.u32()?, Defaults { description: r.u32()?, duration: r.u32()?, size: r.u32()?, flags: r.u32()? }));
        }
    }
    let mut all = vec![];
    for (_, data) in parts.iter().filter(|(kind, _)| kind == b"trak") {
        let parts = inner(data)?;
        let id = after_dates(part(&parts, b"tkhd")?)?.1.u32()?;
        let media = inner(part(&parts, b"mdia")?)?;
        let tables = tables(&media)?;
        let mut sizes = Reader(find(&tables, b"stsz").unwrap_or(&[0; 12]));
        ensure!((sizes.u32()?, sizes.u32()?, sizes.u32()?).2 == 0, "das Verzeichnis nennt schon Bilder");
        let codec = part(&tables, b"stsd")?.get(12..16).context("Beschreibung zu kurz")?;
        all.push(Track {
            id,
            timescale: timescale(part(&media, b"mdhd")?)?,
            video: [b"avc1", b"avc3", b"hvc1", b"hev1"].iter().any(|k| codec == *k),
            defaults: defaults.iter().find(|(i, _)| *i == id).map(|(_, d)| *d).unwrap_or(Defaults { description: 1, ..Default::default() }),
            next: 0,
            samples: vec![],
            chunks: vec![],
        });
    }
    Ok(all)
}

/// Bilder und Ton eines Stücks an die Spuren hängen.
fn fragment(tracks: &mut [Track], moof: &[u8], at: &Block, readable: u64) -> Result<()> {
    // Nennt eine Spur keinen Ort, beginnt sie dort, wo die davor endet.
    let mut follow = at.start;
    for (_, traf) in inner(moof)?.iter().filter(|(kind, _)| kind == b"traf") {
        let parts = inner(traf)?;
        let mut head = Reader(part(&parts, b"tfhd")?);
        let (flags, id) = (head.u32()?, head.u32()?);
        let track = tracks.iter_mut().find(|t| t.id == id).context("unbekannte Spur")?;
        let base = match flags {
            f if f & 1 != 0 => head.u64()?,
            f if f & 0x2_0000 != 0 => at.start,
            _ => follow,
        };
        let mut given = |bit: u32, default: u32| if flags & bit != 0 { head.u32() } else { Ok(default) };
        let defaults = Defaults {
            description: given(0x2, track.defaults.description)?,
            duration: given(0x8, track.defaults.duration)?,
            size: given(0x10, track.defaults.size)?,
            flags: given(0x20, track.defaults.flags)?,
        };
        if let Some(time) = find(&parts, b"tfdt") {
            let mut r = Reader(time);
            let version = r.u32()? >> 24;
            track.next = i64::try_from(r.wide(version as u8)?)?;
        }
        let mut offset = base;
        for (_, run) in parts.iter().filter(|(kind, _)| kind == b"trun") {
            let mut r = Reader(run);
            let (flags, count) = (r.u32()?, r.u32()?);
            ensure!(count < 1 << 20, "zu viele Bilder in einem Stück");
            if flags & 1 != 0 {
                offset = base.checked_add_signed(r.u32()? as i32 as i64).context("Ort außerhalb der Datei")?;
            }
            let first = if flags & 4 != 0 { Some(r.u32()?) } else { None };
            let start = offset;
            for n in 0..count {
                let mut given = |bit: u32, default: u32| if flags & bit != 0 { r.u32() } else { Ok(default) };
                let duration = given(0x100, defaults.duration)?;
                let size = given(0x200, defaults.size)?;
                let kind = given(0x400, first.filter(|_| n == 0).unwrap_or(defaults.flags))?;
                let shift = given(0x800, 0)? as i32;
                track.samples.push(Sample { time: track.next, duration, size, shift, key: kind & 0x1_0000 == 0 });
                track.next += duration as i64;
                offset += size as u64;
            }
            ensure!(offset <= readable, "Stück reicht über das Ende der Datei");
            if count > 0 {
                track.chunks.push(Chunk { offset: start, count, description: defaults.description });
            }
        }
        follow = offset;
    }
    Ok(())
}

/// Steht das Stück wirklich da? Nach einem Stromausfall kann die Datei schon lang genug sein und trotzdem nur Nullen enthalten.
/// So viele Nullen am Ende hat weder ein Bild noch ein Block Ton, und die Länge am Anfang eines Bildes ist nie 0.
fn check_written(file: &mut impl Storage, tracks: &[Track], before: &[(usize, usize)]) -> Result<()> {
    let mut empty = |at: u64, len: u64| -> Result<bool> {
        let mut data = vec![0; len as usize];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut data)?;
        Ok(data.iter().all(|b| *b == 0))
    };
    for (track, (samples, chunks)) in tracks.iter().zip(before) {
        let mut first = *samples;
        for chunk in &track.chunks[*chunks..] {
            let run = &track.samples[first..first + chunk.count as usize];
            first += run.len();
            let last = run[run.len() - 1].size as u64;
            let start = chunk.offset + run[..run.len() - 1].iter().map(|s| s.size as u64).sum::<u64>();
            let tail = last.min(8);
            ensure!(tail == 0 || !empty(start + last - tail, tail)?, "Ende noch nicht geschrieben");
            ensure!(!track.video || last < 4 || !empty(start, 4)?, "Bild noch nicht geschrieben");
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ Neues Verzeichnis

impl Track {
    /// Bis hierhin läuft die Spur (in ihrer Zeit).
    fn end(&self) -> i64 {
        self.samples.last().map_or(0, |s| s.time + s.duration as i64)
    }

    fn seconds(&self) -> f64 {
        self.end() as f64 / self.timescale as f64
    }

    /// Beginnt die Spur später als das Video?
    fn delay(&self) -> i64 {
        self.samples.first().map_or(0, |s| s.time)
    }

    /// Dauer jedes Bildes bis zum nächsten. Die Angaben im Stück können davon abweichen, die Zeiten gelten.
    fn durations(&self) -> Result<Vec<u32>> {
        let mut all = Vec::with_capacity(self.samples.len());
        for pair in self.samples.windows(2) {
            all.push(u32::try_from(pair[1].time - pair[0].time).context("Zeiten laufen rückwärts")?);
        }
        all.extend(self.samples.last().map(|s| s.duration));
        Ok(all)
    }
}

fn number(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(&n.to_be_bytes());
}

fn count(n: usize) -> Result<u32> {
    u32::try_from(n).context("Video zu lang")
}

fn boxed(out: &mut Vec<u8>, kind: &Kind, fill: impl FnOnce(&mut Vec<u8>) -> Result<()>) -> Result<()> {
    let start = out.len();
    number(out, 0);
    out.extend_from_slice(kind);
    fill(out)?;
    let size = count(out.len() - start)?;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
    Ok(())
}

fn copied(out: &mut Vec<u8>, kind: &Kind, data: &[u8]) -> Result<()> {
    boxed(out, kind, |out| {
        out.extend_from_slice(data);
        Ok(())
    })
}

/// Tabelle: Fassung, Zahl der Zeilen, Zeilen.
fn table(out: &mut Vec<u8>, kind: &Kind, version: u8, rows: &[&[u32]]) -> Result<()> {
    boxed(out, kind, |out| {
        number(out, (version as u32) << 24);
        number(out, count(rows.len())?);
        rows.iter().copied().flatten().for_each(|n| number(out, *n));
        Ok(())
    })
}

/// Fasst gleiche Werte hintereinander zusammen: (Zahl, Wert).
fn runs(values: impl IntoIterator<Item = u32>) -> Vec<[u32; 2]> {
    let mut all: Vec<[u32; 2]> = vec![];
    for value in values {
        match all.last_mut() {
            Some([n, last]) if *last == value => *n += 1,
            _ => all.push([1, value]),
        }
    }
    all
}

fn rows<const N: usize>(all: &[[u32; N]]) -> Vec<&[u32]> {
    all.iter().map(|r| r.as_slice()).collect()
}

/// `mvhd`, `mdhd` oder `tkhd` mit neuer Dauer. `between`: Bytes zwischen den Zeitpunkten und der Dauer.
fn head(out: &mut Vec<u8>, kind: &Kind, data: &[u8], between: usize, duration: u64) -> Result<()> {
    let version = *data.first().context("Kasten zu kurz")?;
    let mut r = Reader(data.get(4..).context("Kasten zu kurz")?);
    let dates = [r.wide(version)?, r.wide(version)?];
    let fixed = r.0.get(..between).context("Kasten zu kurz")?;
    r.0 = &r.0[between..];
    r.wide(version)?;
    let big = dates.iter().chain([&duration]).any(|n| *n > u32::MAX as u64);
    let time = |out: &mut Vec<u8>, n: u64| if big { out.extend_from_slice(&n.to_be_bytes()) } else { number(out, n as u32) };
    boxed(out, kind, |out| {
        out.push(big as u8);
        out.extend_from_slice(&data[1..4]);
        dates.iter().for_each(|n| time(out, *n));
        out.extend_from_slice(fixed);
        time(out, duration);
        out.extend_from_slice(r.0);
        Ok(())
    })
}

/// Das neue Verzeichnis, noch als leerer Kasten.
fn directory(index: &[u8], tracks: &[Track]) -> Result<Vec<u8>> {
    let parts = inner(index)?;
    let scale = timescale(part(&parts, b"mvhd")?)?;
    let length = tracks.iter().map(|t| (t.seconds() * scale as f64).round() as u64).max().unwrap_or(0);
    let mut out = vec![];
    boxed(&mut out, b"free", |out| {
        for (kind, data) in &parts {
            match kind {
                b"mvhd" => head(out, kind, data, 4, length)?,
                b"trak" => {
                    let id = after_dates(part(&inner(data)?, b"tkhd")?)?.1.u32()?;
                    if let Some(track) = tracks.iter().find(|t| t.id == id) {
                        boxed(out, kind, |out| trak(out, data, track, scale))?;
                    }
                }
                b"mvex" => {}
                _ => copied(out, kind, data)?,
            }
        }
        Ok(())
    })?;
    Ok(out)
}

fn trak(out: &mut Vec<u8>, data: &[u8], track: &Track, scale: u32) -> Result<()> {
    let parts = inner(data)?;
    let in_movie = |n: i64| (n.max(0) as f64 / track.timescale as f64 * scale as f64).round() as u64;
    // So viel vom Anfang ließ die alte Schnittliste aus.
    let skip = find(&parts, b"edts").map(skipped).transpose()?.unwrap_or(0);
    let (delay, end) = (track.delay(), track.end());
    for (kind, data) in &parts {
        match kind {
            b"tkhd" => {
                head(out, kind, data, 8, in_movie(end - skip))?;
                if delay > 0 || skip > 0 {
                    let mut edits = vec![];
                    if delay > 0 {
                        edits.push([u32::try_from(in_movie(delay))?, u32::MAX, 1 << 16]);
                    }
                    edits.push([u32::try_from(in_movie(end - delay - skip))?, u32::try_from(skip)?, 1 << 16]);
                    boxed(out, b"edts", |out| table(out, b"elst", 0, &rows(&edits)))?;
                }
            }
            b"edts" => {}
            b"mdia" => boxed(out, kind, |out| {
                let media = inner(data)?;
                for (kind, data) in &media {
                    match kind {
                        b"mdhd" => head(out, kind, data, 4, (end - delay) as u64)?,
                        b"minf" => boxed(out, kind, |out| {
                            for (kind, data) in inner(data)? {
                                match &kind {
                                    b"stbl" => boxed(out, &kind, |out| stbl(out, part(&inner(data)?, b"stsd")?, track))?,
                                    _ => copied(out, &kind, data)?,
                                }
                            }
                            Ok(())
                        })?,
                        _ => copied(out, kind, data)?,
                    }
                }
                Ok(())
            })?,
            _ => copied(out, kind, data)?,
        }
    }
    Ok(())
}

/// Erste Stelle der Spur, die eine Schnittliste zeigt.
fn skipped(edts: &[u8]) -> Result<i64> {
    let mut r = Reader(part(&inner(edts)?, b"elst")?);
    let version = (r.u32()? >> 24) as u8;
    for _ in 0..r.u32()? {
        r.wide(version)?;
        let time = if version == 0 { r.u32()? as i32 as i64 } else { r.u64()? as i64 };
        r.u32()?;
        if time >= 0 {
            return Ok(time);
        }
    }
    Ok(0)
}

fn stbl(out: &mut Vec<u8>, description: &[u8], track: &Track) -> Result<()> {
    copied(out, b"stsd", description)?;
    table(out, b"stts", 0, &rows(&runs(track.durations()?)))?;
    let samples = &track.samples;
    if samples.iter().any(|s| s.shift != 0) {
        table(out, b"ctts", samples.iter().any(|s| s.shift < 0) as u8, &rows(&runs(samples.iter().map(|s| s.shift as u32))))?;
    }
    if track.video && !samples.iter().all(|s| s.key) {
        let keys: Vec<[u32; 1]> = samples.iter().zip(1..).filter(|(s, _)| s.key).map(|(_, n)| [n]).collect();
        table(out, b"stss", 0, &rows(&keys))?;
    }
    // Zeile nur, wo sich etwas ändert: ab Stück n so viele Bilder je Stück.
    let mut per_chunk: Vec<[u32; 3]> = vec![];
    for (chunk, n) in track.chunks.iter().zip(1..) {
        if per_chunk.last().is_none_or(|r| (r[1], r[2]) != (chunk.count, chunk.description)) {
            per_chunk.push([n, chunk.count, chunk.description]);
        }
    }
    table(out, b"stsc", 0, &rows(&per_chunk))?;
    boxed(out, b"stsz", |out| {
        number(out, 0);
        number(out, 0);
        number(out, count(samples.len())?);
        samples.iter().for_each(|s| number(out, s.size));
        Ok(())
    })?;
    if track.chunks.iter().any(|c| c.offset > u32::MAX as u64) {
        let far: Vec<[u32; 2]> = track.chunks.iter().map(|c| [(c.offset >> 32) as u32, c.offset as u32]).collect();
        table(out, b"co64", 0, &rows(&far))
    } else {
        let near: Vec<[u32; 1]> = track.chunks.iter().map(|c| [c.offset as u32]).collect();
        table(out, b"stco", 0, &rows(&near))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    impl Storage for Cursor<Vec<u8>> {
        fn cut(&mut self, length: u64) -> std::io::Result<()> {
            self.get_mut().truncate(length as usize);
            Ok(())
        }
    }

    /// Bild: Dauer, Inhalt, Schlüsselbild.
    type Shot = (u32, Vec<u8>, bool);

    fn make(kind: &Kind, fill: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut out = vec![];
        boxed(&mut out, kind, |out| {
            fill(out);
            Ok(())
        })
        .unwrap();
        out
    }

    fn numbers(all: &[u32]) -> Vec<u8> {
        all.iter().flat_map(|n| n.to_be_bytes()).collect()
    }

    /// Kopf mit zwei Spuren: Bild (Nummer 1, 30000 je Sekunde) und Ton (Nummer 2, 48000).
    fn start() -> Vec<u8> {
        let trak = |id: u32, scale: u32, codec: &Kind| {
            let stsd = make(b"stsd", |o| o.extend([numbers(&[0, 1]), make(codec, |o| o.extend([7; 20]))].concat()));
            let stbl = make(b"stbl", |o| o.extend([stsd, make(b"stts", |o| o.extend(numbers(&[0, 0]))), make(b"stsz", |o| o.extend(numbers(&[0, 0, 0])))].concat()));
            let mdhd = make(b"mdhd", |o| o.extend(numbers(&[0, 1, 2, scale, 0, 0x55C4_0000])));
            let mdia = make(b"mdia", |o| o.extend([mdhd, make(b"hdlr", |o| o.extend([9; 12])), make(b"minf", |o| o.extend([make(b"vmhd", |o| o.extend([0; 12])), stbl].concat()))].concat()));
            make(b"trak", |o| o.extend([make(b"tkhd", |o| o.extend([numbers(&[3, 1, 2, id, 0, 0]), vec![5; 60]].concat())), mdia].concat()))
        };
        let trex = |id: u32| make(b"trex", |o| o.extend(numbers(&[0, id, 1, 1024, 0, 0x1_0000])));
        let mvex = make(b"mvex", |o| o.extend([trex(1), trex(2)].concat()));
        let mvhd = make(b"mvhd", |o| o.extend([numbers(&[0, 1, 2, 1000, 0]), vec![6; 80]].concat()));
        let ftyp = make(b"ftyp", |o| o.extend(b"mp42\0\0\0\0mp42isom"));
        [ftyp, make(b"moov", |o| o.extend([mvhd, trak(1, 30_000, b"avc1"), trak(2, 48_000, b"mp4a"), mvex].concat()))].concat()
    }

    /// Ein Stück: Bilder ab `time`, dahinter Tonblöcke zu je 1024 Werten ab `sound`.
    fn piece(time: u32, shots: &[Shot], sound: u32, blocks: &[Vec<u8>]) -> Vec<u8> {
        let moof = |offset: u32| {
            let frames = shots.iter().flat_map(|(duration, data, key)| [*duration, data.len() as u32, if *key { 0x200_0000 } else { 0x101_0000 }]);
            let trun = make(b"trun", |o| o.extend(numbers(&[&[0x701, shots.len() as u32, offset][..], &frames.collect::<Vec<_>>()].concat())));
            let video = make(b"traf", |o| o.extend([make(b"tfhd", |o| o.extend(numbers(&[0x2_0000, 1]))), make(b"tfdt", |o| o.extend(numbers(&[0, time]))), trun].concat()));
            // Der Ton nennt weder Ort noch Dauer: Er folgt auf das Bild, die Dauer steht am Anfang der Datei.
            let trun = make(b"trun", |o| o.extend(numbers(&[&[0x200, blocks.len() as u32][..], &blocks.iter().map(|b| b.len() as u32).collect::<Vec<_>>()].concat())));
            let time = make(b"tfdt", |o| o.extend([numbers(&[1 << 24]), (sound as u64).to_be_bytes().to_vec()].concat()));
            let audio = make(b"traf", |o| o.extend([make(b"tfhd", |o| o.extend(numbers(&[0, 2]))), time, trun].concat()));
            make(b"moof", |o| o.extend([make(b"mfhd", |o| o.extend(numbers(&[0, 1]))), video, audio].concat()))
        };
        let size = moof(0).len() as u32;
        let data = shots.iter().map(|s| s.1.clone()).chain(blocks.iter().cloned()).collect::<Vec<_>>().concat();
        [moof(size + 8), make(b"mdat", |o| o.extend(data))].concat()
    }

    fn shot(n: u8, size: usize) -> Vec<u8> {
        [&(size as u32 - 4).to_be_bytes()[..], &vec![n; size - 4]].concat()
    }

    /// Drei Stücke, das letzte Bild des zweiten steht lange (die Zeiten sagen mehr als seine Dauer).
    fn video() -> (Vec<u8>, Vec<usize>) {
        let mut file = start();
        let mut ends = vec![];
        let sound = |n: u8| vec![vec![n; 30], vec![n + 1; 31]];
        for (time, shots, at) in [
            (0, vec![(1000, shot(1, 40), true), (1000, shot(2, 20), false)], 0),
            (2000, vec![(1000, shot(3, 41), true), (1000, shot(4, 22), false), (1000, shot(5, 23), false)], 2048),
            (65_000, vec![(1000, shot(6, 42), true)], 4096),
        ] {
            file.extend(piece(time, &shots, at, &sound(100 + (at / 1024) as u8)));
            ends.push(file.len());
        }
        (file, ends)
    }

    /// Ein gewöhnliches Video lesen: je Spur (Beginn, Inhalt, Schlüsselbild).
    fn read(file: &[u8]) -> Vec<Vec<(u32, Vec<u8>, bool)>> {
        let moov = inner(file).unwrap().into_iter().filter(|(k, _)| k == b"moov").collect::<Vec<_>>();
        assert_eq!(moov.len(), 1, "genau ein Verzeichnis");
        let traks = inner(moov[0].1).unwrap().into_iter().filter(|(k, _)| k == b"trak").map(|(_, d)| inner(d).unwrap());
        let list = |data: &[u8]| data.chunks(4).map(|c| u32::from_be_bytes(c.try_into().unwrap())).collect::<Vec<u32>>();
        traks
            .map(|trak| {
                let media = inner(part(&trak, b"mdia").unwrap()).unwrap();
                let tables = tables(&media).unwrap();
                let get = |kind| list(part(&tables, kind).unwrap());
                let (sizes, places, per, times) = (get(b"stsz"), get(b"stco"), get(b"stsc"), get(b"stts"));
                let keys = find(&tables, b"stss").map(list);
                let mut starts = vec![0];
                times[2..].chunks(2).for_each(|c| (0..c[0]).for_each(|_| starts.push(starts.last().unwrap() + c[1])));
                assert_eq!(starts.len(), sizes[2] as usize + 1);
                assert_eq!(*starts.last().unwrap(), list(part(&media, b"mdhd").unwrap())[4], "Dauer der Spur");
                let mut all = vec![];
                for (n, place) in places[2..].iter().enumerate() {
                    let row = per[2..].chunks(3).rfind(|r| r[0] as usize <= n + 1).unwrap();
                    let mut at = *place as usize;
                    for _ in 0..row[1] {
                        let i = all.len();
                        let size = sizes[3 + i] as usize;
                        all.push((starts[i], file[at..at + size].to_vec(), keys.as_ref().is_none_or(|k| k[2..].contains(&(i as u32 + 1)))));
                        at += size;
                    }
                }
                assert_eq!(all.len(), sizes[2] as usize);
                all
            })
            .collect()
    }

    fn kinds(file: &[u8]) -> String {
        inner(file).unwrap().iter().map(|(k, _)| String::from_utf8_lossy(k).into_owned()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn becomes_an_ordinary_video() {
        let (before, _) = video();
        let mut file = Cursor::new(before.clone());
        let flat = flatten(&mut file).unwrap().unwrap();
        assert_eq!((flat.fragments, flat.seconds), (3, 2.2));
        let after = file.get_ref().clone();
        assert_eq!(kinds(&after), "ftyp free free mdat free mdat free mdat moov");
        // Bild und Ton liegen noch an derselben Stelle.
        assert_eq!(after.len(), before.len() + inner(&after).unwrap().last().unwrap().1.len() + 8);
        let tracks = read(&after);
        assert_eq!(tracks[0], [(0, shot(1, 40), true), (1000, shot(2, 20), false), (2000, shot(3, 41), true), (3000, shot(4, 22), false), (4000, shot(5, 23), false), (65_000, shot(6, 42), true)]);
        assert_eq!(tracks[1].iter().map(|s| (s.0, s.1.len(), s.1[0], s.2)).collect::<Vec<_>>(), [(0, 30, 100, true), (1024, 31, 101, true), (2048, 30, 102, true), (3072, 31, 103, true), (4096, 30, 104, true), (5120, 31, 105, true)]);
        // Noch einmal: nichts mehr zu tun.
        assert!(flatten(&mut file).unwrap().is_none());
        assert_eq!(*file.get_ref(), after);
    }

    #[test]
    fn undo_restores_every_byte() {
        let (before, _) = video();
        for tail in [0, 3, 700] {
            let before = [before.clone(), vec![0; tail]].concat();
            let mut file = Cursor::new(before.clone());
            let flat = flatten(&mut file).unwrap().unwrap();
            assert_ne!(*file.get_ref(), before);
            flat.undo(&mut file).unwrap();
            assert_eq!(*file.get_ref(), before);
        }
    }

    /// Abgeschnitten an jeder Stelle, mit und ohne Nullen dahinter: Es bleibt genau, was vollständig ist.
    #[test]
    fn keeps_every_complete_piece() {
        let (whole, ends) = video();
        let full = {
            let mut file = Cursor::new(whole.clone());
            flatten(&mut file).unwrap();
            read(file.get_ref())
        };
        for cut in start().len()..whole.len() {
            // Fehlen weniger als acht Bytes und stehen dort Nullen, fällt es nicht auf.
            let close = ends.iter().any(|e| (1..8).contains(&(*e as i64 - cut as i64)));
            for tail in [0, 2, 9, 500].into_iter().filter(|t| *t == 0 || !close) {
                let before = [&whole[..cut], &vec![0; tail]].concat();
                let mut file = Cursor::new(before.clone());
                let pieces = ends.iter().filter(|e| **e <= cut).count();
                match flatten(&mut file) {
                    Ok(Some(flat)) => {
                        assert_eq!(flat.fragments, pieces, "bei {cut}+{tail}");
                        let after = read(file.get_ref());
                        assert_eq!(after[0], full[0][..[0, 2, 5, 6][pieces]]);
                        assert_eq!(after[1], full[1][..pieces * 2]);
                        assert!(!kinds(file.get_ref()).contains("moof"));
                    }
                    other => {
                        assert!(pieces == 0, "bei {cut}+{tail}: {other:?}");
                        assert_eq!(*file.get_ref(), before, "unberührt");
                    }
                }
            }
        }
    }

    /// Die Datei ist lang genug, aber das letzte Bild kam nicht mehr auf die Platte.
    #[test]
    fn zeros_are_not_a_picture() {
        let (mut whole, ends) = video();
        let from = ends[2] - 61 - 42;
        whole[from..].fill(0);
        let mut file = Cursor::new(whole);
        assert_eq!(flatten(&mut file).unwrap().unwrap().fragments, 2);
        assert_eq!(read(file.get_ref())[0].len(), 5);
    }

    /// Nichts bewegte sich mehr, der Ton lief weiter: Das letzte Bild steht bis zu dessen Ende.
    #[test]
    fn the_last_picture_stands_until_the_sound_ends() {
        let sound = |n: usize| (0..n).map(|_| vec![1; 30]).collect::<Vec<_>>();
        let first = piece(0, &[(1000, shot(1, 40), true), (1000, shot(2, 20), false)], 0, &sound(3));
        // 48 Blöcke zu 1024 Werten sind 1,024 s, das Bild endet nach 0,067 s.
        let mut file = Cursor::new([start(), first.clone(), piece(2000, &[], 3072, &sound(45))].concat());
        assert_eq!(flatten(&mut file).unwrap().unwrap().seconds, 1.024);
        let tracks = read(file.get_ref());
        assert_eq!(tracks[0], [(0, shot(1, 40), true), (1000, shot(2, 20), false)]);
        let file = file.into_inner();
        let moov = inner(&file).unwrap().into_iter().rfind(|(kind, _)| kind == b"moov").unwrap().1;
        let trak = inner(part(&inner(moov).unwrap(), b"trak").unwrap()).unwrap();
        let mdia = inner(part(&trak, b"mdia").unwrap()).unwrap();
        assert_eq!(duration(part(&mdia, b"mdhd").unwrap()).unwrap(), 30_720);
    }

    /// Knips endete mitten im Umbau: Der nächste Start macht ihn fertig.
    #[test]
    fn finishes_an_interrupted_rebuild() {
        let (before, _) = video();
        let mut done = Cursor::new(before.clone());
        flatten(&mut done).unwrap();
        let done = done.into_inner();
        // Nach jedem Schritt: neues Verzeichnis gültig, dann ein alter Kopf nach dem anderen leer.
        let heads: Vec<usize> = (0..before.len() - 4).filter(|i| [&b"moov"[..], b"moof"].contains(&&before[*i..i + 4])).collect();
        assert_eq!(heads.len(), 4);
        for step in 0..=heads.len() {
            let mut now = done.clone();
            heads[step..].iter().for_each(|at| now[*at..at + 4].copy_from_slice(&before[*at..at + 4]));
            let mut file = Cursor::new(now);
            let flat = flatten(&mut file).unwrap();
            assert_eq!(flat.is_none(), step == heads.len());
            assert!(flat.is_none_or(|f| f.seconds == 2.2));
            assert_eq!(read(file.get_ref()), read(&done), "Schritt {step}");
        }
    }

    #[test]
    fn leaves_other_files_alone() {
        let ordinary = [make(b"ftyp", |o| o.extend(b"mp42\0\0\0\0")), make(b"moov", |o| o.extend([1; 9])), make(b"mdat", |o| o.extend([1; 99]))].concat();
        for file in [ordinary, vec![], vec![0; 50], b"kein Video, nur Text".to_vec()] {
            let mut now = Cursor::new(file.clone());
            assert!(flatten(&mut now).unwrap().is_none());
            assert_eq!(now.into_inner(), file);
        }
        // Stücke ohne Verzeichnis: ein Fehler, aber nichts verändert.
        let orphans = piece(0, &[(1000, shot(1, 40), true)], 0, &[]);
        let mut now = Cursor::new(orphans.clone());
        assert!(flatten(&mut now).is_err());
        assert_eq!(now.into_inner(), orphans);
    }

    /// Der Ton beginnt später: Eine Schnittliste lässt ihn warten.
    #[test]
    fn a_late_track_waits() {
        let mut file = Cursor::new([start(), piece(0, &[(30_000, shot(1, 40), true)], 24_000, &[vec![1; 30]])].concat());
        flatten(&mut file).unwrap().unwrap();
        let moov = file.get_ref().windows(4).rposition(|w| w == b"elst").unwrap();
        let list = &file.get_ref()[moov + 4..];
        assert_eq!(list[..32], numbers(&[0, 2, 500, u32::MAX, 1 << 16, 21, 0, 1 << 16])[..]);
    }

    #[test]
    fn long_files_need_wide_numbers() {
        let track = Track {
            id: 1,
            timescale: 10_000_000,
            video: true,
            defaults: Defaults::default(),
            next: 0,
            samples: (0..3).map(|n| Sample { time: n * 4_000_000_000, duration: 5, size: 7, shift: 0, key: true }).collect(),
            chunks: vec![Chunk { offset: 100, count: 1, description: 1 }, Chunk { offset: 5 << 32, count: 2, description: 1 }],
        };
        let mut out = vec![];
        stbl(&mut out, &[0; 24], &track).unwrap();
        let tables = inner(&out).unwrap();
        assert_eq!(part(&tables, b"co64").unwrap(), numbers(&[0, 2, 0, 100, 5, 0]));
        assert_eq!(part(&tables, b"stsc").unwrap(), numbers(&[0, 2, 1, 1, 1, 2, 2, 1]));
        // 800 Sekunden in Zehnmillionsteln passen nicht mehr in 32 Bit.
        let mut wide = vec![];
        head(&mut wide, b"mdhd", &numbers(&[0, 1, 2, 10_000_000, 0, 0x55C4_0000]), 4, track.end() as u64).unwrap();
        assert_eq!((wide.len(), wide[8], duration(&wide[8..]).unwrap(), timescale(&wide[8..]).unwrap()), (44, 1, 8_000_000_005, 10_000_000));
    }

    /// Baut eine Datei um: `KNIPS_MP4=<datei> cargo test -p knips-core mp4 -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn flatten_file() {
        let path = std::env::var("KNIPS_MP4").unwrap();
        let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
        let started = std::time::Instant::now();
        match flatten(&mut file).unwrap() {
            Some(flat) => println!("{:.3} s aus {} Stücken in {:?}", flat.seconds, flat.fragments, started.elapsed()),
            None => println!("schon gewöhnlich"),
        }
    }
}
