//! MP4-Schreiber (IMFSinkWriter): H.264 (High) oder HEVC, optional AAC-Tonspur.
//! Eingang ist NV12 im Arbeitsspeicher, Zeiten in 100 ns; Ton als PCM (16 Bit), gezählt in Werten je Kanal.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use knips_core::mp4;
use windows::core::GUID;
use windows::Win32::Media::MediaFoundation::*;

use super::util::*;
use super::{pure, reader};

#[derive(Clone, Debug)]
pub struct VideoSpec {
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub hevc: bool,
    pub bitrate: u32,
    /// Hardware-Encoder zulassen (`MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`).
    pub hardware: bool,
    /// Für Aufnahmen: in Stücken schreiben. Nach einem Absturz ist dann alles bis zum letzten Stück lesbar, ein gewöhnliches Video
    /// hätte noch kein Verzeichnis. `finalize` macht eines daraus.
    pub pieces: bool,
}

/// Die Tonspur, wie sie hineinkommt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioSpec {
    pub rate: u32,
    pub channels: u32,
}

struct AudioTrack {
    stream: u32,
    spec: AudioSpec,
    /// Bis hierhin ist der Ton geschrieben (Werte je Kanal).
    next: i64,
    /// Ton vom Anfang, solange der Schreiber noch einmal neu beginnen könnte (`keep_audio`).
    kept: Option<Vec<(i64, Vec<i16>)>>,
}

pub struct Mp4Writer {
    sw: IMFSinkWriter,
    video: u32,
    audio: Option<AudioTrack>,
    /// Steht die Datei in Stücken?
    pieces: Option<PathBuf>,
    /// Bis hierhin weiß der Schreiber, was mit dem Bild ist (100 ns): Ende des letzten Bildes oder der letzte Hinweis (`QUIET`).
    seen: Cell<i64>,
}

/// So viel Ton hebt `keep_audio` höchstens auf (Sekunden).
const KEEP_SECS: i64 = 60;
/// Kommt so lange kein Bild, sagt es `append` dem Schreiber. Windows schließt ein Stück erst mit einem Bild oder diesem Hinweis ab
/// und nimmt je Stück nur 0,32 s Ton mit: Ohne ihn bliebe der Ton immer weiter zurück, solange sich nichts bewegt, und fehlte nach
/// einem Absturz.
const QUIET: i64 = pure::TICKS / 4;

// SAFETY: Der Schreiber wird nur hinter einem Mutex von mehreren Threads benutzt; die
// Media-Foundation-Objekte sind MTA-fähig.
unsafe impl Send for Mp4Writer {}

pub struct Created {
    pub writer: Mp4Writer,
    pub hevc: bool,
    pub audio: bool,
    pub hardware: bool,
}

impl Mp4Writer {
    /// Legt den Schreiber an. Reihenfolge der Ausweichstufen: gewünschter Codec mit Hardware →
    /// gleicher Codec ohne Hardware → H.264 mit Hardware → H.264 ohne Hardware. Schlägt nur die
    /// Tonspur fehl, wird ohne Ton geschrieben (`audio == false`). Gehen Stücke nicht, wird es gleich ein gewöhnliches Video.
    pub fn create_with_fallback(path: &Path, spec: &VideoSpec, audio_in: Option<AudioSpec>) -> Result<Created> {
        let mut tries: Vec<(bool, bool)> = Vec::new();
        for hevc in [spec.hevc, false] {
            for hw in [spec.hardware, false] {
                if !tries.contains(&(hevc, hw)) {
                    tries.push((hevc, hw));
                }
            }
        }
        let mut last = anyhow!("kein Encoder");
        for (hevc, hw) in tries {
            let mut s = spec.clone();
            if hevc != spec.hevc {
                // Andere Bitratenformel für den Ersatz-Codec.
                s.bitrate = pure::bitrate(s.w, s.h, s.fps, hevc);
            }
            s.hevc = hevc;
            s.hardware = hw;
            for with_audio in [audio_in.is_some(), false] {
                for pieces in [spec.pieces, false] {
                    s.pieces = pieces;
                    match Self::create(path, &s, if with_audio { audio_in } else { None }) {
                        Ok(writer) => {
                            return Ok(Created { writer, hevc, audio: with_audio, hardware: hw });
                        }
                        Err(e) => {
                            log::warn!("MP4-Schreiber (hevc={hevc}, hardware={hw}, ton={with_audio}, stücke={pieces}): {e:#}");
                            last = e;
                        }
                    }
                    if !spec.pieces {
                        break;
                    }
                }
                if audio_in.is_none() {
                    break;
                }
            }
        }
        Err(last)
    }

    pub fn create(path: &Path, spec: &VideoSpec, audio_in: Option<AudioSpec>) -> Result<Self> {
        let url = wide(path);
        let attrs = new_attrs(4)?;
        // SAFETY: Alle Zeiger stammen von lokalen, lebenden Objekten; `url` ist nullterminiert und
        // lebt über den Aufruf hinaus.
        unsafe {
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, spec.hardware as u32).ctx("Hardware-Schalter")?;
            // Nicht ausbremsen: Bild und Ton kommen von verschiedenen Threads.
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1).ctx("Throttling")?;
            let container = if spec.pieces { &MFTranscodeContainerType_FMPEG4 } else { &MFTranscodeContainerType_MPEG4 };
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, container).ctx("Container")?;
            let sw = MFCreateSinkWriterFromURL(windows::core::PCWSTR(url.as_ptr()), None, &attrs).ctx("MP4 anlegen")?;

            // Ausgangstyp (kodiert).
            let codec: GUID = if spec.hevc { MFVideoFormat_HEVC } else { MFVideoFormat_H264 };
            let out = video_type(&codec, spec.w, spec.h, spec.fps)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, spec.bitrate).ctx("Bitrate")?;
            if !spec.hevc {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32).ctx("Profil")?;
            }
            set_bt709(&out)?;
            let video = sw.AddStream(&out).ctx("Videospur")?;

            // Eingangstyp NV12; Encoder-Parameter (GOP, Bitrate, keine B-Bilder). Manche Hardware-Encoder
            // lehnen einzelne Parameter ab → zweiter Versuch ohne. B-Bilder ausdrücklich aus: der
            // MPEG-4-Schreiber legt sonst keine Edit-Liste an, alle Zeitstempel rutschen um ein Bild nach
            // hinten (erstes Bild bei 1/fps statt 0, Bild ein Bild später als der Ton).
            let inp = video_type(&MFVideoFormat_NV12, spec.w, spec.h, spec.fps)?;
            inp.SetUINT32(&MF_MT_DEFAULT_STRIDE, spec.w).ctx("Stride")?;
            set_bt709(&inp)?;
            let params = new_attrs(5)?;
            params.SetUINT32(&CODECAPI_AVEncMPVGOPSize, pure::gop(spec.fps)).ctx("GOP")?;
            params.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0).ctx("B-Bilder")?;
            params.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32).ctx("Ratenregelung")?;
            params.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, spec.bitrate).ctx("Mittlere Bitrate")?;
            if let Err(e) = sw.SetInputMediaType(video, &inp, &params) {
                log::warn!("Encoder-Parameter abgelehnt ({e}), neuer Versuch ohne");
                let params2 = new_attrs(2)?;
                params2.SetUINT32(&CODECAPI_AVEncMPVGOPSize, pure::gop(spec.fps)).ctx("GOP")?;
                params2.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0).ctx("B-Bilder")?;
                if sw.SetInputMediaType(video, &inp, &params2).is_err() {
                    sw.SetInputMediaType(video, &inp, None::<&IMFAttributes>).ctx("Videoeingang")?;
                }
            }

            let audio = match audio_in {
                Some(spec) => Some(AudioTrack { stream: add_aac(&sw, spec)?, spec, next: 0, kept: None }),
                None => None,
            };
            sw.BeginWriting().ctx("Schreiben starten")?;
            Ok(Self { sw, video, audio, pieces: spec.pieces.then(|| path.to_path_buf()), seen: Cell::new(0) })
        }
    }

    /// Ein NV12-Bild mit Zeit und Dauer (100 ns).
    pub fn write_video(&self, nv12: &[u8], pts: i64, dur: i64) -> Result<()> {
        let s = make_sample(nv12, pts, dur)?;
        self.seen.set(pts + dur);
        // SAFETY: gültiger Strom-Index und Probe.
        unsafe { self.sw.WriteSample(self.video, &s) }.ctx("Bild schreiben")
    }

    /// Schreibt der Schreiber in Stücken? Sonst ist die Datei erst nach `finalize` lesbar.
    pub fn in_pieces(&self) -> bool {
        self.pieces.is_some()
    }

    /// Bilder, die der Encoder noch vor sich hat. Der Schreiber bremst nicht (siehe `create`): Kommt der Encoder nicht
    /// nach, stapeln sie sich sonst im Speicher.
    pub fn backlog(&self) -> u64 {
        let mut s = MF_SINK_WRITER_STATISTICS { cb: std::mem::size_of::<MF_SINK_WRITER_STATISTICS>() as u32, ..Default::default() };
        // SAFETY: gültiger Strom-Index, Ausgabestruktur mit gesetzter Größe.
        match unsafe { self.sw.GetStatistics(self.video, &mut s) } {
            Ok(()) => s.qwNumSamplesReceived.saturating_sub(s.qwNumSamplesEncoded.max(s.qwNumSamplesProcessed)),
            Err(_) => 0,
        }
    }

    /// Wartet, bis höchstens `limit` Bilder auf den Encoder warten. Tut sich fünf Sekunden lang nichts, geht es weiter.
    pub fn wait_for_room(&self, limit: u64, cancel: &AtomicBool) {
        let mut waiting = self.backlog();
        let mut changed = Instant::now();
        while waiting > limit && changed.elapsed() < Duration::from_secs(5) && !cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(2));
            let now = self.backlog();
            if now != waiting {
                waiting = now;
                changed = Instant::now();
            }
        }
    }

    /// Ton ab `start` (Werte je Kanal ab dem ersten Bild), 16 Bit verschränkt. Der AAC-Encoder reiht aneinander, was er
    /// bekommt, und übergeht Lücken in den Zeiten: Fehlt davor etwas, kommt Stille hin, was doppelt ist, fällt weg.
    pub fn write_pcm(&mut self, start: i64, pcm: &[i16]) -> Result<()> {
        let Some(track) = &mut self.audio else { return Ok(()) };
        let channels = track.spec.channels as usize;
        if let Some(kept) = &mut track.kept {
            if start < KEEP_SECS * track.spec.rate as i64 {
                kept.push((start, pcm.to_vec()));
            }
        }
        let overlap = (track.next - start).max(0) as usize * channels;
        let Some(pcm) = pcm.get(overlap..).filter(|p| !p.is_empty()) else { return Ok(()) };
        self.pad_audio(start)?;
        self.append(pcm)
    }

    /// Stille, bis der Ton bei `until` steht (Werte je Kanal).
    pub fn pad_audio(&mut self, until: i64) -> Result<()> {
        while let Some(track) = &self.audio {
            let missing = (until - track.next).min(track.spec.rate as i64);
            if missing <= 0 {
                break;
            }
            self.append(&vec![0i16; missing as usize * track.spec.channels as usize])?;
        }
        Ok(())
    }

    fn append(&mut self, pcm: &[i16]) -> Result<()> {
        let Some(track) = &mut self.audio else { return Ok(()) };
        let rate = track.spec.rate as i128;
        let time = |frame: i64| (frame as i128 * pure::TICKS as i128 / rate) as i64;
        let end = track.next + (pcm.len() / track.spec.channels as usize) as i64;
        let bytes: Vec<u8> = pcm.iter().flat_map(|v| v.to_le_bytes()).collect();
        let sample = make_sample(&bytes, time(track.next), time(end) - time(track.next))?;
        track.next = end;
        // SAFETY: gültiger Strom-Index und Probe.
        unsafe { self.sw.WriteSample(track.stream, &sample) }.ctx("Ton schreiben")?;
        let now = time(end);
        if self.pieces.is_some() && now - self.seen.get() >= QUIET {
            self.seen.set(now);
            // SAFETY: gültiger Strom-Index. Der Hinweis geht am Encoder vorbei; scheitert er, fehlt nur er.
            let _ = unsafe { self.sw.SendStreamTick(self.video, now) };
        }
        Ok(())
    }

    /// Den Ton vom Anfang aufheben (`true`) oder vergessen: Beginnt der Schreiber gleich noch einmal ohne Hardware, darf er
    /// nicht fehlen.
    pub fn keep_audio(&mut self, keep: bool) {
        if let Some(track) = &mut self.audio {
            track.kept = keep.then(Vec::new);
        }
    }

    pub fn take_kept_audio(&mut self) -> Vec<(i64, Vec<i16>)> {
        self.audio.as_mut().and_then(|t| t.kept.take()).unwrap_or_default()
    }

    /// Schließt die MP4-Datei ab (Index schreiben).
    pub fn finalize(mut self) -> Result<()> {
        let pieces = self.pieces.take();
        // SAFETY: Schreiber ist gültig; nach Finalize wird er nur noch freigegeben.
        unsafe { self.sw.Finalize() }.ctx("MP4 abschließen")?;
        // Offen hält die Datei nur noch der Schreiber.
        drop(self);
        if let Some(path) = pieces {
            // Klappt es nicht, bleibt die Datei, wie sie ist: Die meisten Programme spielen sie auch so.
            let _ = settle(&path);
        }
        Ok(())
    }
}

/// Macht aus einer Aufnahme in Stücken ein gewöhnliches Video, auch wenn der Schreiber nie fertig wurde. Nach einem Fehler ist die
/// Datei, wie sie war.
pub fn settle(path: &Path) -> Result<()> {
    match try_settle(path) {
        Ok(Some((seconds, pieces))) => log::info!("Aufnahme abgeschlossen: {seconds:.1} s aus {pieces} Stücken"),
        Ok(None) => {}
        Err(e) => {
            log::warn!("{} bleibt in Stücken: {e:#}", path.display());
            return Err(e);
        }
    }
    Ok(())
}

fn try_settle(path: &Path) -> Result<Option<(f64, usize)>> {
    // Ein Virenscanner hält eine neue Datei gern kurz fest.
    let open = || {
        let mut tries = 0;
        loop {
            match std::fs::OpenOptions::new().read(true).write(true).open(path) {
                Err(_) if tries < 40 => tries += 1,
                other => return other,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let Some(flat) = mp4::flatten(&mut open()?)? else { return Ok(None) };
    // Gegenprobe, solange es sich noch zurücknehmen lässt.
    let length = reader::length(path);
    if length.as_ref().is_ok_and(|s| (s - flat.seconds).abs() < 1.0) {
        return Ok(Some((flat.seconds, flat.fragments)));
    }
    let wanted = flat.seconds;
    flat.undo(&mut open()?)?;
    bail!("umgebaut {length:?} statt {wanted:.1} s")
}

/// Tonstrom hinzufügen: hinein PCM, in der Datei AAC mit gleicher Rate und Kanalzahl.
unsafe fn add_aac(sw: &IMFSinkWriter, spec: AudioSpec) -> Result<u32> {
    let AudioSpec { rate, channels: ch } = spec;
    // SAFETY (gesamte Funktion): nur Attribut-Zugriffe auf gültigen Objekten.
    unsafe {
        let out = new_type()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ctx("Audio-Typ")?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC).ctx("AAC")?;
        out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ctx("Bits")?;
        out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate).ctx("Rate")?;
        out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, ch).ctx("Kanäle")?;
        // 128 kbit/s (Mono) bzw. 192 kbit/s (Stereo) — erlaubte AAC-Stufen, in Bytes pro Sekunde.
        out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, if ch >= 2 { 24_000 } else { 16_000 }).ctx("Audio-Bitrate")?;
        out.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1).ctx("Blockgröße")?;
        out.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0).ctx("AAC-Nutzlast")?;
        out.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29).ctx("AAC-Profil")?;
        let idx = sw.AddStream(&out).ctx("Tonspur")?;
        sw.SetInputMediaType(idx, &pcm_type(rate, ch)?, None::<&IMFAttributes>).ctx("Toneingang")?;
        Ok(idx)
    }
}

/// Gibt es mindestens einen HEVC-Encoder (Hardware oder Software)?
pub fn hevc_encoder_available() -> bool {
    use std::sync::OnceLock;
    static R: OnceLock<bool> = OnceLock::new();
    *R.get_or_init(|| {
        let Ok(_com) = enter() else { return false };
        let out = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        let flags = MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_ASYNCMFT.0 | MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
        // SAFETY: MFTEnumEx legt ein CoTaskMem-Feld aus `count` Aktivierern an. Jeder Eintrag wird
        // einmal herausgelesen und damit freigegeben, danach das Feld mit CoTaskMemFree.
        unsafe {
            if MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&out), &mut list, &mut count).is_err() {
                return false;
            }
            if !list.is_null() {
                for i in 0..count as usize {
                    drop(std::ptr::read(list.add(i)));
                }
                windows::Win32::System::Com::CoTaskMemFree(Some(list as *const _));
            }
        }
        count > 0
    })
}
