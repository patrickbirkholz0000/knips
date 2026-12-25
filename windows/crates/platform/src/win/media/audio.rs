//! Ton für Bildschirmvideos (WASAPI): Computerton und Mikrofon aufnehmen, mischen (`knips_core::audio`) und als eine Tonspur
//! schreiben. Alles auf einem eigenen Thread (`knips-ton`), der auch die Geräte hält.
//!
//! **Computerton:** Ab Build 20348 (Windows 11) liefert Windows alles, was andere Programme abspielen, egal auf welchem Gerät
//! (Process Loopback; Knips samt WebView2 ausgenommen). Davor nimmt Knips auf, was aus dem Standardgerät und dem
//! Kommunikationsgerät kommt, und folgt ihnen, wenn jemand Kopfhörer ansteckt.
//!
//! **Zeit:** Jeder Block trägt die Systemuhr (QPC), dieselbe wie die Bilder. Der Mischer legt ihn danach an seine Stelle.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use knips_core::audio::{self, Mixed, Mixer, RATE};
use parking_lot::Mutex;
use windows::core::{Interface, IUnknown, HRESULT, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, BLOB, CLSCTX_ALL};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcessId, WaitForMultipleObjects};
use windows::Win32::System::Variant::VT_BLOB;

use super::recorder::{WriterSlot, NOT_SET};
use super::util::*;
use crate::types::{SoundProblem, SoundSources};

/// Ab hier kann Windows ein Programm vom Computerton ausnehmen (`PROCESS_LOOPBACK_MODE`, laut Microsoft).
const PROCESS_LOOPBACK_BUILD: u32 = 20348;
/// Platz im Puffer der Geräte (100 ns): So lange darf der Thread aufgehalten werden, ohne dass Ton verloren geht.
const BUFFER: i64 = 10_000_000;
/// So viel Ton hebt der Thread auf, bis das erste Bild da ist (100 ns).
const BEFORE_VIDEO: i64 = 20_000_000;
/// Eine ausgefallene Quelle bekommt so lange neue Versuche (Bluetooth-Kopfhörer wechseln den Betrieb, sobald ihr Mikrofon
/// angeht).
const RECOVER: Duration = Duration::from_secs(3);

/// Stand des Tons, für die Leiste und die Hinweise.
#[derive(Default)]
pub struct Sound {
    microphone: AtomicBool,
    system: AtomicBool,
    problems: Mutex<Vec<SoundProblem>>,
}

impl Sound {
    pub fn sources(&self) -> SoundSources {
        SoundSources { microphone: self.microphone.load(Ordering::SeqCst), system: self.system.load(Ordering::SeqCst) }
    }

    pub fn problems(&self) -> Vec<SoundProblem> {
        self.problems.lock().clone()
    }

    pub fn problem(&self, p: SoundProblem) {
        log::warn!("Ton: {p:?}");
        self.problems.lock().push(p);
    }

    fn set(&self, what: What, on: bool) {
        if what == What::Microphone { &self.microphone } else { &self.system }.store(on, Ordering::SeqCst);
    }

    /// Es gibt keine Tonspur: Nichts nimmt auf.
    pub fn off(&self) {
        self.microphone.store(false, Ordering::SeqCst);
        self.system.store(false, Ordering::SeqCst);
    }
}

enum Cmd {
    /// Ab dem ersten Bild (`video_first`) in den Schreiber.
    Write { slot: WriterSlot, video_first: Arc<AtomicI64> },
    /// Bis `end` (100 ns ab dem ersten Bild) schreiben und aufhören.
    Finish { end: i64 },
}

/// Der laufende Ton einer Aufnahme. Fallen lassen = verwerfen.
pub struct Audio {
    tx: Sender<Cmd>,
    done: Receiver<()>,
    /// Kanäle der Tonspur: 2 mit Computerton, sonst 1.
    pub channels: u32,
}

impl Audio {
    /// Öffnet die Quellen und beginnt aufzunehmen. `None`: keine da (Gründe in `sound`).
    pub fn open(microphone: bool, system: bool, sound: &Arc<Sound>) -> Option<Audio> {
        if !microphone && !system {
            return None;
        }
        let (tx, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let (done_tx, done_rx) = channel();
        let shared = sound.clone();
        let spawned = std::thread::Builder::new().name("knips-ton".into()).spawn(move || {
            run(microphone, system, &shared, ready_tx, rx);
            let _ = done_tx.send(());
        });
        if let Err(e) = spawned {
            sound.problem(SoundProblem::Track(format!("Der Ton konnte nicht starten ({e}).")));
            return None;
        }
        // Manche Treiber hängen beim Öffnen. Dann lieber ein Video ohne Ton als gar keins.
        match ready_rx.recv_timeout(Duration::from_secs(8)) {
            Ok(0) => None,
            Ok(channels) => Some(Audio { tx, done: done_rx, channels }),
            Err(_) => {
                sound.problem(SoundProblem::Track("Die Tongeräte haben nicht rechtzeitig geantwortet.".into()));
                None
            }
        }
    }

    pub fn write_to(&self, slot: WriterSlot, video_first: Arc<AtomicI64>) {
        let _ = self.tx.send(Cmd::Write { slot, video_first });
    }

    /// Schreibt bis genau `end` (100 ns ab dem ersten Bild) und gibt die Geräte frei.
    pub fn finish(self, end: i64) {
        let _ = self.tx.send(Cmd::Finish { end });
        // Hängt ein Treiber, läuft der Thread ins Leere.
        if self.done.recv_timeout(Duration::from_secs(3)).is_err() {
            log::warn!("Der Ton-Thread beendet sich nicht");
        }
    }
}

// ───────────────────────── Thread ─────────────────────────

/// Ein Stück Ton einer Quelle: Zeit des ersten Werts auf der Systemuhr (100 ns), verschränkt.
struct Block {
    lane: usize,
    at: i64,
    channels: usize,
    samples: Vec<f32>,
}

fn run(microphone: bool, system: bool, sound: &Sound, ready: Sender<u32>, rx: Receiver<Cmd>) {
    let _com = com_init();
    let mut lanes: Vec<Lane> = Vec::new();
    if microphone {
        match Source::open(What::Microphone) {
            Ok(s) => lanes.push(Lane::new(What::Microphone, Some(s))),
            Err(e) => sound.problem(SoundProblem::Microphone(microphone_text(&e))),
        }
    }
    if system {
        match open_system() {
            Ok(l) => lanes.extend(l),
            Err(e) if no_device(&e) => log::info!("Kein Computerton, es gibt kein Ausgabegerät: {e:#}"),
            Err(e) => sound.problem(SoundProblem::System(format!("Der Computerton ließ sich nicht aufnehmen ({e:#}).")) ),
        }
    }
    for lane in &lanes {
        log::info!("Ton: {:?}{}", lane.what, if lane.source.is_some() { "" } else { " (gerade kein eigenes Gerät)" });
        sound.set(lane.what, true);
    }
    let channels = if lanes.iter().any(|l| l.what != What::Microphone) { 2 } else { 1 };
    if ready.send(if lanes.is_empty() { 0 } else { channels }).is_err() || lanes.is_empty() {
        return;
    }

    let mut mixer = Mixer::new(lanes.len(), channels as usize);
    let mut target: Option<(WriterSlot, Arc<AtomicI64>)> = None;
    let mut end: Option<(i64, Instant)> = None;
    let mut held: VecDeque<Block> = VecDeque::new();
    let mut look = Instant::now();
    loop {
        match rx.try_recv() {
            Ok(Cmd::Write { slot, video_first }) => target = Some((slot, video_first)),
            // Die letzten Blöcke sind noch unterwegs: ihnen kurz Zeit lassen.
            Ok(Cmd::Finish { end: e }) => end = Some((e, Instant::now() + Duration::from_millis(120))),
            Err(TryRecvError::Disconnected) if end.is_none() => return,
            Err(_) => {}
        }
        wait(&lanes);
        let first = target.as_ref().map(|t| t.1.load(Ordering::SeqCst)).filter(|t| *t != NOT_SET);
        for (i, lane) in lanes.iter_mut().enumerate() {
            lane.read(i, first, &mut held, sound);
        }
        if look.elapsed() > Duration::from_secs(1) {
            look = Instant::now();
            follow_outputs(&mut lanes);
        }

        let (Some((slot, _)), Some(first)) = (&target, first) else {
            // Noch kein Bild. Gleich kann eins kommen, das ein paar Millisekunden alt ist.
            let old = qpc_100ns() - BEFORE_VIDEO;
            while held.front().is_some_and(|b| b.at < old) {
                held.pop_front();
            }
            if end.is_some() {
                return;
            }
            continue;
        };
        for b in held.drain(..) {
            mixer.push(b.lane, b.at - first, &b.samples, b.channels);
        }
        while let Some(piece) = mixer.take(qpc_100ns() - first) {
            write(slot, &piece);
        }
        if let Some((end, deadline)) = end {
            if mixer.has_all(end) || Instant::now() >= deadline {
                while let Some(piece) = mixer.finish(end) {
                    write(slot, &piece);
                }
                for (i, lane) in lanes.iter().enumerate() {
                    let gaps = mixer.gaps(i);
                    log::info!("Ton {:?}: {:.2} s Stille ergänzt, {:.2} s Überlappung weggelassen", lane.what, gaps.silence, gaps.trimmed);
                }
                return;
            }
        }
    }
}

fn write(slot: &WriterSlot, piece: &Mixed) {
    if let Some(w) = slot.lock().as_mut() {
        if let Err(e) = w.write_pcm(piece.start, &piece.pcm) {
            log::warn!("Ton konnte nicht geschrieben werden: {e:#}");
        }
    }
}

/// Bis ein Gerät etwas hat, höchstens 20 ms.
fn wait(lanes: &[Lane]) {
    let events: Vec<HANDLE> = lanes.iter().filter_map(|l| l.source.as_ref().and_then(Source::event)).collect();
    if events.is_empty() {
        std::thread::sleep(Duration::from_millis(20));
    } else {
        // SAFETY: Die Ereignisse gehören den Quellen und leben über den Aufruf.
        unsafe { WaitForMultipleObjects(&events, false, 20) };
    }
}

// ───────────────────────── Quellen ─────────────────────────

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    Microphone,
    /// Alles, was andere Programme abspielen.
    Others,
    /// Was aus dem Ausgabegerät dieser Rolle kommt (Standard, Kommunikation).
    Output(ERole),
}

/// Eine Quelle im Mischer. Ihr Gerät kann unterwegs verschwinden und wiederkommen.
struct Lane {
    what: What,
    source: Option<Source>,
    /// Seit wann sie fehlt.
    lost: Option<Instant>,
}

impl Lane {
    fn new(what: What, source: Option<Source>) -> Lane {
        Lane { what, source, lost: None }
    }

    /// Holt ab, was da ist. Ist das Gerät weg, sucht Knips eine Weile weiter und gibt dann auf.
    fn read(&mut self, index: usize, first: Option<i64>, out: &mut VecDeque<Block>, sound: &Sound) {
        if let Some(source) = &mut self.source {
            let Err(e) = source.read(index, first, out) else { return };
            log::warn!("Ton {:?} unterbrochen: {}", self.what, e.message());
            self.source = None;
            self.lost = Some(Instant::now());
        }
        // Ausgabegeräte sucht `follow_outputs`.
        let (Some(lost), false) = (self.lost, matches!(self.what, What::Output(_))) else { return };
        match Source::open(self.what) {
            Ok(source) => {
                log::info!("Ton {:?} wieder da nach {:.1} s", self.what, lost.elapsed().as_secs_f64());
                self.source = Some(source);
                self.lost = None;
            }
            Err(e) if lost.elapsed() > RECOVER => {
                self.lost = None;
                sound.set(self.what, false);
                sound.problem(if self.what == What::Microphone {
                    SoundProblem::Microphone(format!("Das Mikrofon wurde während der Aufnahme getrennt, ab dort fehlt es ({e:#})."))
                } else {
                    SoundProblem::System(format!("Der Computerton ist während der Aufnahme ausgefallen, ab dort fehlt er ({e:#})."))
                });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

enum Source {
    Device(Stream),
    #[cfg(feature = "dev")]
    Tone(test::Tone),
}

impl Source {
    fn open(what: What) -> Result<Source> {
        #[cfg(feature = "dev")]
        if test::mode() == test::Mode::Tones {
            return Ok(Source::Tone(test::Tone::new(what == What::Microphone)));
        }
        Ok(Source::Device(match what {
            What::Microphone => Stream::microphone()?,
            What::Others => Stream::others()?,
            What::Output(role) => Stream::output(role)?,
        }))
    }

    fn event(&self) -> Option<HANDLE> {
        match self {
            Source::Device(s) => Some(s.event.0),
            #[cfg(feature = "dev")]
            Source::Tone(_) => None,
        }
    }

    fn read(&mut self, lane: usize, _first: Option<i64>, out: &mut VecDeque<Block>) -> windows::core::Result<()> {
        match self {
            Source::Device(s) => s.read(lane, out),
            #[cfg(feature = "dev")]
            Source::Tone(t) => {
                t.read(lane, _first, out);
                Ok(())
            }
        }
    }
}

fn open_system() -> Result<Vec<Lane>> {
    #[cfg(feature = "dev")]
    let everything = test::mode() != test::Mode::OutputDevice;
    #[cfg(not(feature = "dev"))]
    let everything = true;
    if everything && crate::imp::system::build_number() >= PROCESS_LOOPBACK_BUILD {
        match Source::open(What::Others) {
            Ok(s) => return Ok(vec![Lane::new(What::Others, Some(s))]),
            Err(e) => log::warn!("Computerton nur vom Ausgabegerät: {e:#}"),
        }
    }
    let mut lanes = vec![Lane::new(What::Output(eConsole), Some(Source::open(What::Output(eConsole))?)), Lane::new(What::Output(eCommunications), None)];
    follow_outputs(&mut lanes);
    Ok(lanes)
}

/// Hat Windows das Ausgabegerät gewechselt (Kopfhörer angesteckt), geht es dort weiter. Sind Standard- und
/// Kommunikationsgerät dasselbe, reicht einmal.
fn follow_outputs(lanes: &mut [Lane]) {
    let mut taken: Vec<String> = Vec::new();
    for lane in lanes {
        let What::Output(role) = lane.what else { continue };
        let wanted = endpoint(eRender, role).and_then(|d| endpoint_id(&d)).ok().filter(|id| !taken.contains(id));
        let current = match &lane.source {
            Some(Source::Device(s)) => Some(s.device.clone()),
            #[cfg(feature = "dev")]
            Some(Source::Tone(_)) => continue,
            None => None,
        };
        if current != wanted {
            lane.source = None;
            if wanted.is_some() {
                match Source::open(lane.what) {
                    Ok(s) => lane.source = Some(s),
                    Err(e) => log::warn!("Ausgabegerät nicht lesbar: {e:#}"),
                }
            }
        }
        taken.extend(wanted);
    }
}

/// Mikrofon nicht nutzbar: Kurzfassung für die Einblendung steht in der App, hier die Ursache.
fn microphone_text(e: &anyhow::Error) -> String {
    let detail = format!("{e:#}");
    if detail.contains("0x80070005") {
        // E_ACCESSDENIED: Datenschutz-Einstellung (Mikrofon, „Desktop-Apps den Zugriff erlauben“) ist aus.
        format!("Windows verweigert den Zugriff auf das Mikrofon ({detail}).")
    } else if no_device(e) {
        "Es ist kein Mikrofon angeschlossen.".into()
    } else {
        format!("Das Mikrofon ließ sich nicht öffnen ({detail}).")
    }
}

/// Kein Gerät (`E_NOTFOUND`) oder der Tondienst von Windows läuft nicht (Server ohne Soundkarte).
fn no_device(e: &anyhow::Error) -> bool {
    let detail = format!("{e:#}");
    ["0x80070490", "0x88890010"].iter().any(|code| detail.contains(code))
}

// ───────────────────────── WASAPI ─────────────────────────

struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: Das Ereignis gehört uns und wird genau einmal geschlossen.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Ein laufender Aufnahmestrom, 48 kHz, 32 Bit Fließkomma.
struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: Event,
    channels: usize,
    /// Kennung des Geräts, leer bei „alles außer Knips“.
    device: String,
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: Strom ist gültig; danach kommt nichts mehr.
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

impl Stream {
    fn microphone() -> Result<Stream> {
        let device = endpoint(eCapture, eConsole)?;
        let client = activate(&device)?;
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // Alle Kanäle des Geräts holen, der Mischer nimmt die ersten beiden: Windows summierte sonst alle, und ein
        // Audio-Interface mit vielen Eingängen käme um ein Vielfaches zu laut an.
        let (channels, mask) = mix_channels(&client);
        let id = endpoint_id(&device)?;
        match Stream::start(client, channels, mask, flags, id.clone()) {
            Err(e) if channels != 2 && format!("{e:#}").contains("0x88890008") => {
                log::warn!("Mikrofon mit {channels} Kanälen nicht lesbar ({e:#}), nehme zwei");
                Stream::start(activate(&device)?, 2, STEREO, flags, id)
            }
            r => r,
        }
    }

    fn output(role: ERole) -> Result<Stream> {
        let device = endpoint(eRender, role)?;
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        Stream::start(activate(&device)?, 2, STEREO, flags, endpoint_id(&device)?)
    }

    fn others() -> Result<Stream> {
        match Stream::start(activate_others()?, 2, STEREO, AUDCLNT_STREAMFLAGS_LOOPBACK, String::new()) {
            Ok(s) => Ok(s),
            Err(e) => {
                log::warn!("Computerton nicht direkt in 48 kHz ({e:#}), lasse Windows umrechnen");
                let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                Stream::start(activate_others()?, 2, STEREO, flags, String::new())
            }
        }
    }

    fn start(client: IAudioClient, channels: u16, mask: u32, flags: u32, device: String) -> Result<Stream> {
        let format = format(channels, mask);
        // SAFETY: `format` lebt über den Aufruf; `cbSize` sagt Windows, dass es die erweiterte Fassung ist.
        unsafe {
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, flags | AUDCLNT_STREAMFLAGS_EVENTCALLBACK, BUFFER, 0, &raw const format as *const WAVEFORMATEX, None)
                .ctx("Tonstrom einrichten")?;
            let event = Event(CreateEventW(None, false, false, None).ctx("Ereignis")?);
            client.SetEventHandle(event.0).ctx("Ereignis anmelden")?;
            let capture: IAudioCaptureClient = client.GetService().ctx("Tonpuffer")?;
            client.Start().ctx("Tonstrom starten")?;
            Ok(Stream { client, capture, event, channels: channels as usize, device })
        }
    }

    /// Alles abholen, was seit dem letzten Mal gekommen ist.
    fn read(&self, lane: usize, out: &mut VecDeque<Block>) -> windows::core::Result<()> {
        // Blöcke ohne brauchbare Zeit: Der letzte endet jetzt, davor liegen die anderen.
        let mut unstamped: Vec<f32> = Vec::new();
        // SAFETY: Ausgabezeiger zeigen auf lokale Variablen. Der Puffer gilt bis `ReleaseBuffer`, bis dahin ist er kopiert.
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut stamp) = (std::ptr::null_mut::<u8>(), 0u32, 0u32, 0u64);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut stamp))?;
                if frames == 0 {
                    break;
                }
                let count = frames as usize * self.channels;
                let samples: Vec<f32> = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    vec![0.0; count]
                } else {
                    std::slice::from_raw_parts(data, count * 4).chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
                };
                self.capture.ReleaseBuffer(frames)?;
                let at = stamp as i64;
                let plausible = (-30_000_000..5_000_000).contains(&(at - qpc_100ns()));
                if plausible && flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 {
                    out.push_back(Block { lane, at, channels: self.channels, samples });
                } else {
                    unstamped.extend(samples);
                }
            }
        }
        if !unstamped.is_empty() {
            let at = qpc_100ns() - audio::ticks((unstamped.len() / self.channels) as i64);
            out.push_back(Block { lane, at, channels: self.channels, samples: unstamped });
        }
        Ok(())
    }
}

/// Links und rechts vorn.
const STEREO: u32 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

fn format(channels: u16, mask: u32) -> WAVEFORMATEXTENSIBLE {
    let block = channels * 4;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE,
            nChannels: channels,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * block as u32,
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>() - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
        dwChannelMask: mask,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

/// Kanäle des Geräts und ihre Anordnung.
fn mix_channels(client: &IAudioClient) -> (u16, u32) {
    // SAFETY: `GetMixFormat` legt die Struktur mit CoTaskMem an; gelesen wird nur, was `cbSize` zusagt.
    unsafe {
        let Ok(mix) = client.GetMixFormat() else { return (2, STEREO) };
        let plain = mix.read_unaligned();
        let channels = plain.nChannels.clamp(1, 64);
        let mask = if plain.wFormatTag == WAVE_FORMAT_EXTENSIBLE && plain.cbSize >= 22 {
            (mix as *const WAVEFORMATEXTENSIBLE).read_unaligned().dwChannelMask
        } else {
            [4, STEREO].get(channels as usize - 1).copied().unwrap_or(0)
        };
        CoTaskMemFree(Some(mix as *const _));
        (channels, mask)
    }
}

fn endpoint(flow: EDataFlow, role: ERole) -> Result<IMMDevice> {
    // SAFETY: COM ist auf diesem Thread gestartet.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ctx("Tongeräte")?;
        all.GetDefaultAudioEndpoint(flow, role).ctx("Standardgerät")
    }
}

fn endpoint_id(device: &IMMDevice) -> Result<String> {
    // SAFETY: Die Zeichenkette gehört nach dem Aufruf uns.
    unsafe {
        let id: PWSTR = device.GetId().ctx("Gerätekennung")?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text)
    }
}

fn activate(device: &IMMDevice) -> Result<IAudioClient> {
    // SAFETY: Gerät ist gültig, keine Parameter.
    unsafe { device.Activate(CLSCTX_ALL, None) }.ctx("Tongerät öffnen")
}

/// Meldet, dass `ActivateAudioInterfaceAsync` fertig ist.
#[windows_core::implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _operation: windows_core::Ref<IActivateAudioInterfaceAsyncOperation>) -> windows_core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Alles, was andere Programme abspielen. Ausgenommen sind Knips und seine Unterprozesse (WebView2 mit dem Video-Editor).
fn activate_others() -> Result<IAudioClient> {
    // SAFETY: `PROPVARIANT` verweist nur auf `params` (nie freigeben lassen, daher `ManuallyDrop`); beides lebt, bis Windows
    // fertig ist, und bleibt im Zweifel liegen.
    unsafe {
        let params = Box::into_raw(Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: GetCurrentProcessId(),
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
                },
            },
        }));
        let blob = BLOB { cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: params as *mut u8 };
        let value = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 { blob },
                }),
            },
        });
        let (tx, rx) = channel();
        let handler: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
        let operation = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*value), &handler).ctx("Computerton öffnen")?;
        if rx.recv_timeout(Duration::from_secs(3)).is_err() {
            bail!("Computerton öffnen: keine Antwort von Windows");
        }
        drop(Box::from_raw(params));
        let mut result = HRESULT(0);
        let mut client: Option<IUnknown> = None;
        operation.GetActivateResult(&mut result, &mut client).ctx("Computerton öffnen")?;
        result.ok().ctx("Computerton öffnen")?;
        client.ok_or_else(|| anyhow!("Computerton öffnen: nichts erhalten"))?.cast().ctx("Computerton öffnen")
    }
}

// ───────────────────────── Selbsttests ─────────────────────────

/// Woher der Ton der nächsten Aufnahmen kommt.
#[cfg(feature = "dev")]
pub mod test {
    use super::*;
    use std::sync::atomic::AtomicU8;

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Mode {
        /// Wie bei Nutzern.
        Devices,
        /// Erzeugte Töne, ohne Soundkarte.
        Tones,
        /// Computerton vom Ausgabegerät, wie unter Windows 10.
        OutputDevice,
    }

    static MODE: AtomicU8 = AtomicU8::new(0);

    pub fn set_mode(mode: Mode) {
        MODE.store(mode as u8, Ordering::SeqCst);
    }

    pub(super) fn mode() -> Mode {
        [Mode::Devices, Mode::Tones, Mode::OutputDevice][MODE.load(Ordering::SeqCst) as usize]
    }

    /// Gibt es ein Gerät, das Ton ausgibt?
    pub fn has_output() -> bool {
        let _com = com_init();
        endpoint(eRender, eConsole).is_ok()
    }

    /// Spielt über das Standardgerät einen Dauerton, bis der Prozess endet, dazu in den ersten 100 ms jeder vollen Sekunde der
    /// Systemuhr einen zweiten. Wann ein Wert zu hören ist, sagt die Uhr des Geräts.
    pub fn play(freq: f64, beat: f64) -> Result<()> {
        const SECOND: i64 = 10_000_000;
        let _com = com_init();
        let client = activate(&endpoint(eRender, eConsole)?)?;
        let format = format(2, STEREO);
        let sine = |f: f64, t: f64| 0.25 * (std::f64::consts::TAU * f * t).sin() as f32;
        // SAFETY: `format` lebt über den Aufruf. Zwischen `GetBuffer` und `ReleaseBuffer` gehören uns `free` Werte je Kanal.
        unsafe {
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SECOND / 5, 0, &raw const format as *const WAVEFORMATEX, None).ctx("Wiedergabe einrichten")?;
            let size = client.GetBufferSize().ctx("Wiedergabe")?;
            let render: IAudioRenderClient = client.GetService().ctx("Wiedergabe")?;
            let clock: IAudioClock = client.GetService().ctx("Geräteuhr")?;
            let per_second = clock.GetFrequency().ctx("Geräteuhr")? as f64;
            client.Start().ctx("Wiedergabe starten")?;
            // Wann der erste Wert zu hören war (Sekunden auf der Systemuhr).
            let mut began: Option<f64> = None;
            let mut written = 0u64;
            loop {
                let (mut position, mut at) = (0u64, 0u64);
                clock.GetPosition(&mut position, Some(&mut at)).ctx("Geräteuhr")?;
                if position > 0 {
                    began = Some(at as f64 / SECOND as f64 - position as f64 / per_second);
                }
                let free = size - client.GetCurrentPadding().ctx("Wiedergabe")?;
                if free > 0 {
                    let data = render.GetBuffer(free).ctx("Wiedergabe")? as *mut f32;
                    for i in 0..free as usize {
                        let t = (written + i as u64) as f64 / RATE as f64;
                        let second = began.map_or(1.0, |b| (b + t).rem_euclid(1.0));
                        let v = sine(freq, t) + if second < 0.1 { sine(beat, second) } else { 0.0 };
                        data.add(2 * i).write_unaligned(v);
                        data.add(2 * i + 1).write_unaligned(v);
                    }
                    render.ReleaseBuffer(free, 0).ctx("Wiedergabe")?;
                    written += free as u64;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Mikrofon: Gleitton 300 → 1500 Hz, 1,0–2,0 s nach dem ersten Bild. Computerton: 3000 Hz, 1,5–2,5 s, rechts halb so
    /// laut. Beides mit einem Viertel der vollen Lautstärke.
    pub fn tone_at(microphone: bool, t: f64) -> f32 {
        let (from, phase): (f64, fn(f64) -> f64) = if microphone { (1.0, |t| 300.0 * t + 600.0 * t * t) } else { (1.5, |t| 3000.0 * t) };
        let t = t - from;
        if (0.0..1.0).contains(&t) {
            0.25 * (std::f64::consts::TAU * phase(t)).sin() as f32
        } else {
            0.0
        }
    }

    pub struct Tone {
        microphone: bool,
        next: i64,
    }

    /// 10 ms.
    const STEP: i64 = 100_000;

    impl Tone {
        pub(super) fn new(microphone: bool) -> Tone {
            Tone { microphone, next: qpc_100ns() }
        }

        pub(super) fn read(&mut self, lane: usize, first: Option<i64>, out: &mut VecDeque<Block>) {
            let gains: &[f32] = if self.microphone { &[1.0] } else { &[1.0, 0.5] };
            while self.next + STEP <= qpc_100ns() {
                let start = first.map_or(-1.0, |f| (self.next - f) as f64 / 1e7);
                let samples = (0..RATE / 100).flat_map(|i| {
                    let v = tone_at(self.microphone, start + i as f64 / RATE as f64);
                    gains.iter().map(move |g| g * v)
                });
                out.push_back(Block { lane, at: self.next, channels: gains.len(), samples: samples.collect() });
                self.next += STEP;
            }
        }
    }
}
