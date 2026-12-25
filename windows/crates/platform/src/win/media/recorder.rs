//! Bildschirmaufnahme: Windows.Graphics.Capture → Ausschnitt/Skalierung/NV12 auf der CPU →
//! IMFSinkWriter (MP4). Optional Ton (`audio.rs`) und Klick-Anzeige.
//!
//! **Weg: CPU.** Pro Bild wird nur der aufgenommene Ausschnitt per `CopySubresourceRegion` in eine
//! Staging-Textur kopiert, dann mehrfädig auf Ausgabegröße gemittelt und nach NV12 gewandelt.
//! Das ist langsamer als ein D3D11-Videoprozessor, aber unabhängig von Treibern; die Klickringe
//! werden dabei direkt in die Bildpunkte gezeichnet (bei einem GPU-Weg müssten sie als Overlay
//! entstehen).
//!
//! Threads: `session` (Hauptschleife, Kodierung), Fangthread-Pool von WGC (nur Weiterreichen),
//! optional `ton` und `hook` (Maus-Hook mit eigener Nachrichtenschleife).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use knips_core::hdr::ToSdr;
use parking_lot::Mutex;
use windows::core::{IInspectable, Interface};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HINSTANCE, HMODULE, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::audio::{Audio, Sound};
use super::pure::{self, FrameGate, Gate, HoldSequencer, Overload};
use super::util::*;
use super::writer::{AudioSpec, Mp4Writer, VideoSpec};
use super::RecordOptions;
use crate::imp::hdr;
use crate::types::{IRect, SoundProblem, SoundSources};

const NO_FRAMES: &str = "Es wurde kein einziges Bild aufgenommen.";
const CLICK_TICKS: i64 = (pure::CLICK_SECS * pure::TICKS as f64) as i64;
/// Noch kein Bild da (`video_first`).
pub(super) const NOT_SET: i64 = i64::MIN;
/// Scheitert ein Hardware-Encoder so früh, beginnt der Schreiber noch einmal ohne ihn.
const RETRY_FRAMES: u32 = 12;
/// Auch ein Bild, das stillsteht, kommt so oft noch einmal ins Video. Sonst wüchse die Datei nicht weiter, und nach einem Absturz
/// fehlte alles seit der letzten Bewegung.
const BEAT: i64 = 2 * pure::TICKS;

/// Nur Selbsttests: Beim so vielten Bild scheitert der Hardware-Encoder (0 = nie).
#[cfg(feature = "dev")]
pub static TEST_ENCODER_FAILS_AT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Nur Selbsttests: Zeit des ersten Bildes der letzten Aufnahme auf der Systemuhr (100 ns).
#[cfg(feature = "dev")]
pub static TEST_FIRST_FRAME: AtomicI64 = AtomicI64::new(0);

enum Msg {
    Frame(SendCom<Direct3D11CaptureFrame>),
    Closed,
    Click { ts: i64, x: i32, y: i32 },
    Stop(i64),
    Cancel,
}

type OnError = Arc<dyn Fn(String) + Send + Sync>;
pub(super) type WriterSlot = Arc<Mutex<Option<Mp4Writer>>>;

/// Bildschirmaufnahme (Windows.Graphics.Capture → Media Foundation, H.264/HEVC-MP4, Ton als eine AAC-Spur).
pub struct Recorder {
    tx: Sender<Msg>,
    join: Option<JoinHandle<std::result::Result<f64, String>>>,
    sound: Arc<Sound>,
}

impl Recorder {
    /// `on_error` kommt, wenn die Aufnahme von selbst abbricht (Monitor weg, Encoder-Fehler).
    pub fn start(opts: RecordOptions, on_error: Box<dyn Fn(String) + Send + Sync>) -> Result<Recorder> {
        if opts.width < 2 || opts.height < 2 || opts.rect.width < 1 || opts.rect.height < 1 {
            bail!("Der Aufnahmebereich ist leer.");
        }
        let on_error: OnError = Arc::from(on_error);
        let (tx, rx) = channel::<Msg>();
        let (init_tx, init_rx) = channel::<std::result::Result<(), String>>();
        let tx2 = tx.clone();
        let sound = Arc::new(Sound::default());
        let sound2 = sound.clone();
        let join = std::thread::Builder::new()
            .name("knips-recorder".into())
            .spawn(move || session_main(opts, on_error, sound2, tx2, rx, init_tx))
            .map_err(|e| anyhow!("Aufnahme-Thread: {e}"))?;
        match init_rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(())) => Ok(Recorder { tx, join: Some(join), sound }),
            Ok(Err(m)) => {
                let _ = join.join();
                bail!("{m}")
            }
            Err(_) => {
                let _ = tx.send(Msg::Cancel);
                bail!("Die Aufnahme konnte nicht rechtzeitig gestartet werden.")
            }
        }
    }

    /// Beendet und schreibt die Datei fertig; liefert die Dauer in Sekunden.
    pub fn stop(mut self) -> Result<f64> {
        let _ = self.tx.send(Msg::Stop(qpc_100ns()));
        let join = self.join.take().ok_or_else(|| anyhow!("Die Aufnahme läuft nicht."))?;
        match join.join() {
            Ok(Ok(d)) => Ok(d),
            Ok(Err(m)) => Err(anyhow!(m)),
            Err(_) => Err(anyhow!("Video konnte nicht geschrieben werden: Aufnahme-Thread abgestürzt")),
        }
    }

    /// Verwirft die Aufnahme und löscht die Datei.
    pub fn cancel(mut self) {
        self.shutdown_cancel();
    }

    /// Was gerade mit aufnimmt.
    pub fn sound_sources(&self) -> SoundSources {
        self.sound.sources()
    }

    /// Was am Ton fehlt (seit dem Start oder unterwegs ausgefallen). Die Aufnahme läuft weiter.
    pub fn sound_problems(&self) -> Vec<SoundProblem> {
        self.sound.problems()
    }

    fn shutdown_cancel(&mut self) {
        if let Some(j) = self.join.take() {
            let _ = self.tx.send(Msg::Cancel);
            let _ = j.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown_cancel();
    }
}

fn session_main(
    opts: RecordOptions,
    on_error: OnError,
    sound: Arc<Sound>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    init: Sender<std::result::Result<(), String>>,
) -> std::result::Result<f64, String> {
    let _com = match enter() {
        Ok(c) => c,
        Err(e) => {
            let m = format!("{e:#}");
            let _ = init.send(Err(m.clone()));
            return Err(m);
        }
    };
    let path = opts.path.clone();
    let mut s = match Session::new(opts, on_error, sound, tx) {
        Ok(s) => s,
        Err(e) => {
            let m = format!("Die Aufnahme konnte nicht gestartet werden: {e:#}");
            log::error!("{m}");
            let _ = std::fs::remove_file(&path);
            let _ = init.send(Err(m.clone()));
            return Err(m);
        }
    };
    let _ = init.send(Ok(()));
    s.run(rx)
}

struct Click {
    ts: i64,
    x: i32,
    y: i32,
}

struct HookHandle {
    thread_id: u32,
    join: JoinHandle<()>,
}

struct Session {
    opts: RecordOptions,
    on_error: OnError,
    // Aufnahme
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    d3d: IDirect3DDevice,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    capture: GraphicsCaptureSession,
    pool_size: SizeInt32,
    tokens: (i64, i64),
    staging: Option<(ID3D11Texture2D, u32, u32, DXGI_FORMAT)>,
    /// Bildschirm mit HDR: Umrechnung in gewöhnliche Farben und ihr Ergebnis.
    hdr: hdr::Watch,
    sdr: Option<ToSdr>,
    ordinary: Vec<u8>,
    /// Aufgenommener Teil des Bildschirms.
    rect: IRect,
    /// Der ganze Bildschirm: Ändert sich seine Auflösung, folgt ihm das Video.
    whole: bool,
    dw: usize,
    dh: usize,
    /// Wohin das Bild im Video kommt (x, y, Breite, Höhe); füllt es, solange sich die Auflösung nicht ändert.
    place: (usize, usize, usize, usize),
    // Bildablauf
    first_ts: Option<i64>,
    video_first: Arc<AtomicI64>,
    gate: FrameGate,
    overload: Overload,
    max_backlog: u64,
    seq: HoldSequencer,
    pending: Option<(Direct3D11CaptureFrame, i64)>,
    clean: Vec<u8>,
    have_clean: bool,
    scratch: Vec<u8>,
    nv12_held: Vec<u8>,
    nv12_next: Vec<u8>,
    clicks: Vec<Click>,
    ring_dirty: bool,
    // Ausgabe
    spec: VideoSpec,
    audio_spec: Option<AudioSpec>,
    writer: WriterSlot,
    written: u32,
    /// Bis hierhin ist das Video geschrieben.
    written_until: i64,
    failed: Option<String>,
    audio: Option<Audio>,
    hook: Option<HookHandle>,
}

impl Session {
    fn new(opts: RecordOptions, on_error: OnError, sound: Arc<Sound>, tx: Sender<Msg>) -> Result<Self> {
        let (dw, dh) = (pure::even(opts.width) as usize, pure::even(opts.height) as usize);
        // Graphics Capture gibt es ab Windows 10 1803, Bildschirme/freie Threads ab 1903.
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            bail!("Diese Windows-Version unterstützt keine Bildschirmaufnahme (Windows.Graphics.Capture, ab Windows 10 Version 1903).");
        }

        // Direct3D-Gerät (BGRA für Capture) und Mehrfädigkeitsschutz.
        let mut device: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        // SAFETY: Ausgabezeiger zeigen auf lokale Optionen.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
        }
        .ctx("Direct3D-Gerät")?;
        let device = device.ok_or_else(|| anyhow!("Direct3D-Gerät fehlt"))?;
        let ctx = ctx.ok_or_else(|| anyhow!("Direct3D-Kontext fehlt"))?;
        // SAFETY: Schutz einschalten ist jederzeit erlaubt.
        unsafe {
            if let Ok(mt) = device.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        let dxgi: IDXGIDevice = device.cast().ctx("DXGI-Gerät")?;
        // SAFETY: `dxgi` ist gültig; Ergebnis wird sofort in ein WinRT-Gerät umgewandelt.
        let d3d: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.ctx("WinRT-Gerät")?.cast().ctx("WinRT-Gerät")?;

        // Capture-Objekt für den Bildschirm.
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx("Capture-Fabrik")?;
        // SAFETY: HMONITOR stammt aus der Monitorliste (Handle als Zahl).
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(HMONITOR(opts.monitor.id as *mut core::ffi::c_void)) }
            .map_err(|e| werr("Bildschirm kann nicht aufgenommen werden", e))?;
        let size = item.Size().ctx("Bildschirmgröße")?;

        let rect = opts
            .rect
            .intersection(&IRect::new(0, 0, size.Width, size.Height))
            .ok_or_else(|| anyhow!("Der Aufnahmebereich liegt außerhalb des Bildschirms."))?;

        // Zuerst der Ton: Davon hängt ab, ob der Schreiber eine Tonspur bekommt und mit wie vielen Kanälen.
        let audio = Audio::open(opts.microphone, opts.system_audio, &sound);
        let audio_spec = audio.as_ref().map(|a| AudioSpec { rate: knips_core::audio::RATE as u32, channels: a.channels });

        let fps = opts.fps.clamp(1, 120);
        let (w, h) = (dw as u32, dh as u32);
        // HEVC nur, wenn sich das Ergebnis auch lesen lässt (Encoder und Decoder, `media::hevc_available`).
        let spec = VideoSpec { w, h, fps, hevc: opts.hevc && super::hevc_available(), bitrate: 0, hardware: true, pieces: true };
        let spec = VideoSpec { bitrate: pure::bitrate(w, h, fps, spec.hevc), ..spec };
        let _ = std::fs::remove_file(&opts.path);
        let mut created = Mp4Writer::create_with_fallback(&opts.path, &spec, audio_spec)?;
        created.writer.keep_audio(created.hardware);
        if opts.hevc && !created.hevc {
            log::warn!("HEVC nicht verfügbar, Aufnahme mit H.264");
        }
        let spec = VideoSpec { hevc: created.hevc, hardware: created.hardware, bitrate: pure::bitrate(w, h, fps, created.hevc), ..spec };
        let writer: WriterSlot = Arc::new(Mutex::new(Some(created.writer)));
        let video_first = Arc::new(AtomicI64::new(NOT_SET));
        let audio = match audio {
            Some(audio) if created.audio => {
                audio.write_to(writer.clone(), video_first.clone());
                Some(audio)
            }
            Some(_) => {
                sound.off();
                sound.problem(SoundProblem::Track("Der Ton ließ sich nicht kodieren (AAC-Encoder fehlt).".into()));
                None
            }
            None => None,
        };

        // Aufnahme starten.
        let hdr = hdr::Watch::new(&opts.monitor);
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, hdr::pixel_format(hdr.white()), 4, size).ctx("Bildpuffer")?;
        let tx_frames = tx.clone();
        let t1 = pool
            .FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |p, _| {
                if let Some(p) = p.as_ref() {
                    if let Ok(f) = p.TryGetNextFrame() {
                        let _ = tx_frames.send(Msg::Frame(SendCom(f)));
                    }
                }
                Ok(())
            }))
            .ctx("Bildereignis")?;
        let tx_closed = tx.clone();
        let t2 = item
            .Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                let _ = tx_closed.send(Msg::Closed);
                Ok(())
            }))
            .ctx("Schließereignis")?;
        let capture = pool.CreateCaptureSession(&item).ctx("Aufnahmesitzung")?;
        // Beides gibt es erst in neueren Windows-Versionen (Mauszeiger: IGraphicsCaptureSession2 ab
        // Windows 10 2004, Rahmen: IGraphicsCaptureSession3 ab Windows 11). Fehlt es, bleibt die
        // Vorgabe des Systems (Mauszeiger sichtbar, gelber Rahmen) — kein Grund, nicht aufzunehmen.
        if let Err(e) = capture.SetIsCursorCaptureEnabled(opts.show_cursor) {
            log::info!("Mauszeiger-Schalter nicht verfügbar ({}), Systemvorgabe bleibt", e.message().trim());
        }
        let _ = capture.SetIsBorderRequired(false);

        let mut s = Session {
            on_error,
            device,
            ctx,
            d3d,
            item,
            pool,
            capture,
            pool_size: size,
            tokens: (t1, t2),
            staging: None,
            hdr,
            sdr: None,
            ordinary: Vec::new(),
            whole: pure::covers_screen(rect, (size.Width, size.Height), opts.monitor.scale),
            rect,
            dw,
            dh,
            place: (0, 0, dw, dh),
            first_ts: None,
            video_first,
            gate: FrameGate::new(fps),
            overload: Overload::default(),
            max_backlog: pure::max_backlog(dw, dh),
            seq: HoldSequencer::default(),
            pending: None,
            clean: vec![0; dw * dh * 4],
            have_clean: false,
            scratch: Vec::new(),
            nv12_held: vec![0; pure::nv12_len(dw, dh)],
            nv12_next: vec![0; pure::nv12_len(dw, dh)],
            clicks: Vec::new(),
            ring_dirty: false,
            spec,
            audio_spec: audio_spec.filter(|_| created.audio),
            writer,
            written: 0,
            written_until: 0,
            failed: None,
            audio,
            hook: None,
            opts,
        };
        // Maus-Hook (für Klickringe), bevor die ersten Bilder kommen.
        if s.opts.show_clicks {
            s.hook = start_hook(tx);
        }
        if let Err(e) = s.capture.StartCapture() {
            s.stop_capture();
            s.stop_hook();
            s.discard();
            return Err(werr("Aufnahme starten", e));
        }
        Ok(s)
    }

    fn fail(&mut self, msg: String) {
        log::error!("{msg}");
        if self.failed.is_none() {
            self.failed = Some(msg.clone());
            (self.on_error)(msg);
        }
    }

    /// Kommt der Encoder gerade nicht nach? Dann das Bild zur Zeit `t` zurückstellen.
    fn overloaded(&mut self, t: i64) -> bool {
        let backlog = self.writer.lock().as_ref().map_or(0, |w| w.backlog());
        self.overload.check(backlog, self.max_backlog, t)
    }

    fn now_rel(&self) -> Option<i64> {
        self.first_ts.map(|f| qpc_100ns() - f)
    }

    fn click_active(&self, abs: i64) -> bool {
        self.clicks.iter().any(|c| abs - c.ts >= 0 && abs - c.ts < CLICK_TICKS)
    }

    /// Wartezeit bis zur nächsten Aktion ohne eintreffende Nachricht.
    fn timeout(&self) -> Option<Duration> {
        if self.failed.is_some() {
            return None;
        }
        let now = self.now_rel()?;
        let last = self.gate.last()?;
        let due = match &self.pending {
            Some((_, due)) => *due,
            None => {
                if !self.have_clean {
                    return None;
                }
                let animating = self.opts.show_clicks && (self.ring_dirty || self.click_active(self.first_ts? + now));
                last + if animating { self.gate.interval() } else { BEAT }
            }
        };
        Some(Duration::from_nanos((due - now).max(0) as u64 * 100))
    }

    fn run(&mut self, rx: Receiver<Msg>) -> std::result::Result<f64, String> {
        loop {
            let msg = match self.timeout() {
                Some(d) => rx.recv_timeout(d),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match msg {
                Ok(Msg::Frame(f)) => self.on_frame(f.0),
                Ok(Msg::Closed) => {
                    log::warn!("Aufnahmequelle wurde geschlossen");
                    (self.on_error)("Der aufgenommene Bildschirm wurde getrennt.".to_string());
                }
                Ok(Msg::Click { ts, x, y }) => self.clicks.push(Click { ts, x, y }),
                Ok(Msg::Stop(t)) => return self.finish(t, &rx),
                Ok(Msg::Cancel) | Err(RecvTimeoutError::Disconnected) => return self.abort(),
                Err(RecvTimeoutError::Timeout) => self.on_tick(),
            }
        }
    }

    // ───────────── Bilder ─────────────

    /// Nimmt ein Bild aus dem Fangpuffer entgegen und kümmert sich um dessen Freigabe.
    fn on_frame(&mut self, frame: Direct3D11CaptureFrame) {
        match self.handle_frame(&frame) {
            Ok(None) => {
                let _ = frame.Close();
            }
            // Zurückgestellt: das Bild bleibt offen, bis es fällig ist; ein älteres wird freigegeben.
            Ok(Some(due)) => {
                if let Some((old, _)) = self.pending.replace((frame, due)) {
                    let _ = old.Close();
                }
            }
            Err(e) => {
                let _ = frame.Close();
                self.fail(format!("Video konnte nicht geschrieben werden: {e:#}"));
            }
        }
    }

    /// `Some(fällig)` = Bild zurückstellen, `None` = verarbeitet bzw. verworfen.
    fn handle_frame(&mut self, frame: &Direct3D11CaptureFrame) -> Result<Option<i64>> {
        if self.failed.is_some() {
            return Ok(None);
        }
        let content = frame.ContentSize().ctx("Bildgröße")?;
        if content.Width != self.pool_size.Width || content.Height != self.pool_size.Height {
            // Auflösung des Bildschirms hat sich geändert: Puffer neu anlegen, dieses Bild auslassen.
            log::info!("Bildschirmgröße {}×{} → {}×{}", self.pool_size.Width, self.pool_size.Height, content.Width, content.Height);
            self.hdr.changed();
            self.pool.Recreate(&self.d3d, hdr::pixel_format(self.hdr.white()), 4, content).ctx("Puffer neu anlegen")?;
            self.pool_size = content;
            // Ein zurückgestelltes Bild hat noch die alte Größe.
            if let Some((old, _)) = self.pending.take() {
                let _ = old.Close();
            }
            let screen = IRect::new(0, 0, content.Width, content.Height);
            if self.whole {
                self.rect = screen;
                self.place = pure::centered(content.Width.max(1) as usize, content.Height.max(1) as usize, (self.dw, self.dh));
            } else if self.rect.intersection(&screen) != Some(self.rect) {
                self.fail("Die Auflösung des Bildschirms hat sich geändert, der aufgenommene Bereich passt nicht mehr darauf.".into());
            }
            return Ok(None);
        }
        let linear = self.hdr.white().is_some();
        if self.hdr.changed() && self.hdr.white().is_some() != linear {
            // HDR ging an oder aus. Bilder im alten Format kommen noch an, `render` richtet sich nach dem Bild.
            self.pool.Recreate(&self.d3d, hdr::pixel_format(self.hdr.white()), 4, self.pool_size).ctx("Puffer neu anlegen")?;
        }
        let ts = frame.SystemRelativeTime().ctx("Bildzeit")?.Duration;
        let first = match self.first_ts {
            Some(f) => f,
            None => {
                self.first_ts = Some(ts);
                self.video_first.store(ts, Ordering::SeqCst);
                #[cfg(feature = "dev")]
                TEST_FIRST_FRAME.store(ts, Ordering::SeqCst);
                ts
            }
        };
        if self.overloaded(ts - first) {
            return Ok(Some(ts - first + self.gate.interval()));
        }
        match self.gate.check(ts - first) {
            Gate::Emit(pts) => {
                if let Some((old, _)) = self.pending.take() {
                    let _ = old.Close();
                }
                self.render(frame)?;
                self.encode_clean(pts);
                Ok(None)
            }
            Gate::Defer(due) => Ok(Some(due)),
        }
    }

    fn on_tick(&mut self) {
        if self.failed.is_some() {
            return;
        }
        if let Some((frame, due)) = self.pending.take() {
            if self.overloaded(due) {
                self.pending = Some((frame, due + self.gate.interval()));
                return;
            }
            let pts = self.gate.emit_at(due);
            let r = self.render(&frame);
            let _ = frame.Close();
            match r {
                Ok(()) => self.encode_clean(pts),
                Err(e) => self.fail(format!("Video konnte nicht geschrieben werden: {e:#}")),
            }
        } else if let Some(now) = self.now_rel() {
            // Klick-Animation auf stehendem Bild oder nur ein Lebenszeichen (`BEAT`): letztes Bild noch einmal, mit Ring oder ohne.
            if self.overloaded(now) {
                std::thread::sleep(Duration::from_millis(5));
                return;
            }
            let pts = self.gate.emit_at(now);
            self.encode_clean(pts);
        }
    }

    /// Ausschnitt des Capture-Bildes auf der GPU in die Staging-Textur kopieren, auslesen und auf
    /// Ausgabegröße mitteln → `self.clean` (BGRA, dw × dh).
    fn render(&mut self, frame: &Direct3D11CaptureFrame) -> Result<()> {
        let surface = frame.Surface().ctx("Bildfläche")?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().ctx("DXGI-Zugriff")?;
        // SAFETY: `GetInterface` liefert eine neue Referenz auf die zugrunde liegende Textur.
        let tex: ID3D11Texture2D = unsafe { access.GetInterface() }.ctx("Textur")?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: gültiger Ausgabezeiger.
        unsafe { tex.GetDesc(&mut desc) };
        let region = self.rect;
        if region.intersection(&IRect::new(0, 0, desc.Width as i32, desc.Height as i32)) != Some(region) {
            bail!("Der aufgenommene Bereich liegt nicht mehr auf dem Bildschirm.");
        }
        let (rw, rh) = (region.width as u32, region.height as u32);
        let linear = desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let format = if linear { desc.Format } else { DXGI_FORMAT_B8G8R8A8_UNORM };

        if self.staging.as_ref().map(|(_, w, h, f)| (*w, *h, *f)) != Some((rw, rh, format)) {
            let d = D3D11_TEXTURE2D_DESC {
                Width: rw,
                Height: rh,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut t: Option<ID3D11Texture2D> = None;
            // SAFETY: Beschreibung und Ausgabezeiger sind gültig.
            unsafe { self.device.CreateTexture2D(&d, None, Some(&mut t)) }.ctx("Staging-Textur")?;
            self.staging = Some((t.ok_or_else(|| anyhow!("Staging-Textur fehlt"))?, rw, rh, format));
        }
        let white = self.hdr.white().unwrap_or(1.0);
        if linear && self.sdr.as_ref().is_none_or(|sdr| sdr.white() != white) {
            self.sdr = Some(ToSdr::new(white));
        }
        let staging = &self.staging.as_ref().ok_or_else(|| anyhow!("Staging-Textur fehlt"))?.0;
        let bx = D3D11_BOX {
            left: region.x as u32,
            top: region.y as u32,
            front: 0,
            right: region.right() as u32,
            bottom: region.bottom() as u32,
            back: 1,
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Beide Texturen gehören zu `self.device`; die Box liegt innerhalb der Quelle (oben
        // geschnitten). Nach erfolgreichem Map wird bis zum Unmap nichts mit `?` verlassen.
        unsafe {
            self.ctx.CopySubresourceRegion(staging, 0, 0, 0, 0, &tex, 0, Some(&bx));
            self.ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ctx("Bild auslesen")?;
            let mut pitch = mapped.RowPitch as usize;
            let ok = !mapped.pData.is_null() && pitch >= rw as usize * if linear { 8 } else { 4 };
            if ok {
                let mut src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * rh as usize);
                if let Some(sdr) = self.sdr.as_ref().filter(|_| linear) {
                    self.ordinary.resize(rw as usize * rh as usize * 4, 0);
                    sdr.convert(rw as usize, pitch, src, true, true, &mut self.ordinary);
                    (src, pitch) = (&self.ordinary, rw as usize * 4);
                }
                let whole = (0, 0, rw as usize, rh as usize);
                let (x, y, w, h) = self.place;
                if (w, h) == (self.dw, self.dh) {
                    pure::crop_scale_bgra(src, pitch, whole, &mut self.clean, w, h);
                } else {
                    // Anderes Seitenverhältnis als zu Beginn: mittig auf Schwarz.
                    self.scratch.resize(w * h * 4, 0);
                    pure::crop_scale_bgra(src, pitch, whole, &mut self.scratch, w, h);
                    self.clean.fill(0);
                    for (row, line) in self.scratch.chunks_exact(w * 4).enumerate() {
                        let at = ((y + row) * self.dw + x) * 4;
                        self.clean[at..at + w * 4].copy_from_slice(line);
                    }
                }
            }
            self.ctx.Unmap(staging, 0);
            if !ok {
                bail!("Ausgelesenes Bild ist ungültig");
            }
        }
        self.have_clean = true;
        Ok(())
    }

    /// `self.clean` (ggf. mit Klickringen) als NV12 an `pts` einreihen; das vorige Bild wird mit
    /// seiner Dauer geschrieben.
    fn encode_clean(&mut self, pts: i64) {
        if self.failed.is_some() || !self.have_clean {
            return;
        }
        let abs = self.first_ts.unwrap_or(0) + pts;
        self.clicks.retain(|c| abs - c.ts < 5 * pure::TICKS);
        let rings: Vec<(f64, f64, f64)> = if self.opts.show_clicks {
            let (left, top, width, _) = self.place;
            let k = k_scale(width, self.rect.width);
            let origin = (self.opts.monitor.rect.x + self.rect.x, self.opts.monitor.rect.y + self.rect.y);
            self.clicks
                .iter()
                .filter(|c| abs - c.ts >= 0 && abs - c.ts < CLICK_TICKS)
                .map(|c| (left as f64 + (c.x - origin.0) as f64 * k, top as f64 + (c.y - origin.1) as f64 * k, pure::ticks_to_secs(abs - c.ts)))
                .collect()
        } else {
            Vec::new()
        };
        let (dw, dh) = (self.dw, self.dh);
        if rings.is_empty() {
            pure::bgra_to_nv12(&self.clean, dw, dh, &mut self.nv12_next);
            self.ring_dirty = false;
        } else {
            self.scratch.clear();
            self.scratch.extend_from_slice(&self.clean);
            let radius = pure::CLICK_RADIUS_PT * self.opts.monitor.scale * k_scale(self.place.2, self.rect.width);
            for (x, y, age) in rings {
                pure::draw_click(&mut self.scratch, dw, dh, x, y, radius, age);
            }
            pure::bgra_to_nv12(&self.scratch, dw, dh, &mut self.nv12_next);
            self.ring_dirty = true;
        }
        if let Some((p, d)) = self.seq.push(pts) {
            self.write_held(p, d);
        }
        std::mem::swap(&mut self.nv12_held, &mut self.nv12_next);
    }

    /// Schreibt `nv12_held`. Scheitert gleich zu Beginn ein Hardware-Encoder, wird der Schreiber
    /// einmal ohne Hardware neu angelegt und das Bild wiederholt.
    fn write_held(&mut self, pts: i64, dur: i64) {
        if self.failed.is_some() {
            return;
        }
        let r = self.writer.lock().as_ref().map(|w| w.write_video(&self.nv12_held, pts, dur));
        #[cfg(feature = "dev")]
        let r = match TEST_ENCODER_FAILS_AT.load(Ordering::SeqCst) {
            n if n > 0 && n == self.written + 1 && self.spec.hardware => Some(Err(anyhow!("Selbsttest: Encoder scheitert"))),
            _ => r,
        };
        let r = match r {
            Some(Err(e)) if self.spec.hardware && self.written < RETRY_FRAMES => {
                log::warn!("Hardware-Encoder scheitert ({e:#}), wechsle auf Software");
                match self.reopen_software() {
                    Ok(()) => self.writer.lock().as_ref().map(|w| w.write_video(&self.nv12_held, pts, dur)),
                    Err(e2) => Some(Err(e2)),
                }
            }
            other => other,
        };
        match r {
            Some(Ok(())) => {
                self.written += 1;
                self.written_until = pts + dur;
                if self.written == RETRY_FRAMES {
                    if let Some(w) = self.writer.lock().as_mut() {
                        w.keep_audio(false);
                    }
                }
            }
            Some(Err(e)) => self.fail(format!("Video konnte nicht geschrieben werden: {e:#}")),
            None => {}
        }
    }

    fn reopen_software(&mut self) -> Result<()> {
        let mut spec = self.spec.clone();
        spec.hardware = false;
        let mut slot = self.writer.lock();
        // Alten Schreiber freigeben (schließt die Datei), seinen Ton mitnehmen.
        let sound = slot.take().map(|mut w| w.take_kept_audio()).unwrap_or_default();
        let mut created = Mp4Writer::create_with_fallback(&self.opts.path, &spec, self.audio_spec)?;
        for (start, pcm) in sound {
            created.writer.write_pcm(start, &pcm)?;
        }
        self.spec = VideoSpec { hevc: created.hevc, hardware: false, ..spec };
        *slot = Some(created.writer);
        Ok(())
    }

    // ───────────── Ende ─────────────

    fn stop_capture(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.tokens.0);
        let _ = self.item.RemoveClosed(self.tokens.1);
        let _ = self.capture.Close();
        let _ = self.pool.Close();
        if let Some((f, _)) = self.pending.take() {
            let _ = f.Close();
        }
    }

    fn stop_hook(&mut self) {
        if let Some(h) = self.hook.take() {
            // SAFETY: Thread-ID gehört zum Hook-Thread; WM_QUIT beendet dessen Nachrichtenschleife.
            unsafe {
                let _ = PostThreadMessageW(h.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = h.join.join();
        }
    }

    fn finish(&mut self, stop_abs: i64, rx: &Receiver<Msg>) -> std::result::Result<f64, String> {
        self.stop_capture();
        // Bereits eingereihte Bilder noch verarbeiten.
        while let Ok(m) = rx.try_recv() {
            match m {
                Msg::Frame(f) => {
                    let ts = f.0.SystemRelativeTime().map(|t| t.Duration).unwrap_or(0);
                    if ts <= stop_abs || self.first_ts.is_none() {
                        self.on_frame(f.0);
                    } else {
                        let _ = f.0.Close();
                    }
                }
                Msg::Click { ts, x, y } => self.clicks.push(Click { ts, x, y }),
                _ => {}
            }
        }
        if let Some((frame, due)) = self.pending.take() {
            let pts = self.gate.emit_at(due.min(stop_abs - self.first_ts.unwrap_or(stop_abs)));
            let r = self.render(&frame);
            let _ = frame.Close();
            if r.is_ok() {
                self.encode_clean(pts);
            }
        }
        self.stop_hook();
        let Some(first) = self.first_ts else {
            self.discard();
            return Err(NO_FRAMES.to_string());
        };
        // Unterwegs gescheitert (Encoder, Grafiktreiber neu gestartet): Was bis dahin geschrieben ist, bleibt.
        if self.failed.is_none() {
            let interval = self.gate.interval();
            let last = self.seq.held().unwrap_or(0);
            // Das letzte Bild bleibt bis zum Stopp stehen (bei stehendem Bildschirm kommen keine neuen).
            let end = pure::end_time(stop_abs - first, last, interval);
            if let Some((p, d)) = self.seq.finish(end, interval) {
                self.write_held(p, d);
            }
        }
        if self.written == 0 {
            self.discard();
            return Err(self.failed.clone().unwrap_or_else(|| NO_FRAMES.to_string()));
        }
        if self.overload.deferred > 0 {
            log::warn!("Encoder zu langsam: {} Bilder zurückgestellt", self.overload.deferred);
        }
        // Der Ton endet mit dem Bild, auch wenn sein Thread abgestürzt ist oder hängt.
        if let Some(audio) = self.audio.take() {
            audio.finish(self.written_until);
            if let Some(w) = self.writer.lock().as_mut() {
                if let Err(e) = w.pad_audio(knips_core::audio::frames(self.written_until)) {
                    log::warn!("Ton konnte nicht geschrieben werden: {e:#}");
                }
            }
        }
        let writer = self.writer.lock().take();
        let res = match writer {
            Some(w) => w.finalize().map_err(|e| format!("Video konnte nicht geschrieben werden: {e:#}")),
            None => Err("Video konnte nicht geschrieben werden: Schreiber fehlt".to_string()),
        };
        match res {
            Ok(()) => Ok(pure::ticks_to_secs(self.written_until)),
            // Was bis dahin auf der Platte steht, ist trotzdem lesbar.
            Err(m) => {
                let _ = super::settle(&self.opts.path);
                match super::probe(&self.opts.path) {
                    Ok(info) if info.duration > 0.5 => {
                        log::warn!("{m} — bis {:.1} s lesbar", info.duration);
                        Ok(info.duration)
                    }
                    _ => {
                        let _ = std::fs::remove_file(&self.opts.path);
                        Err(self.failed.clone().unwrap_or(m))
                    }
                }
            }
        }
    }

    fn abort(&mut self) -> std::result::Result<f64, String> {
        self.stop_capture();
        self.stop_hook();
        self.discard();
        Err("Die Aufnahme wurde abgebrochen.".to_string())
    }

    /// Schreiber ohne Abschluss freigeben und die Datei löschen.
    fn discard(&mut self) {
        self.audio = None;
        *self.writer.lock() = None;
        let _ = std::fs::remove_file(&self.opts.path);
    }
}

fn k_scale(dw: usize, rect_w: i32) -> f64 {
    dw as f64 / rect_w.max(1) as f64
}

// ───────────────────────── Maus-Hook ─────────────────────────

static HOOK_TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let m = wparam.0 as u32;
        if m == WM_LBUTTONDOWN || m == WM_RBUTTONDOWN || m == WM_MBUTTONDOWN {
            // SAFETY: Bei HC_ACTION zeigt lParam auf eine gültige MSLLHOOKSTRUCT.
            let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            if let Some(tx) = HOOK_TX.lock().as_ref() {
                let _ = tx.send(Msg::Click { ts: qpc_100ns(), x: info.pt.x, y: info.pt.y });
            }
        }
    }
    // SAFETY: Weiterreichen der unveränderten Parameter.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Startet den Hook-Thread; `None`, wenn der Hook nicht gesetzt werden konnte (dann keine Klickringe).
fn start_hook(tx: Sender<Msg>) -> Option<HookHandle> {
    let (ready_tx, ready_rx) = channel::<u32>();
    *HOOK_TX.lock() = Some(tx);
    let join = std::thread::Builder::new()
        .name("knips-hook".into())
        .spawn(move || {
            // SAFETY: Standard-Hook-Muster: Hook setzen, Nachrichtenschleife, Hook entfernen — alles
            // auf demselben Thread.
            unsafe {
                let hmod = GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).ok();
                match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0) {
                    Ok(hook) => {
                        // Nachrichtenwarteschlange anlegen, bevor die Thread-ID veröffentlicht wird.
                        let mut msg = MSG::default();
                        let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE);
                        let _ = ready_tx.send(GetCurrentThreadId());
                        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        let _ = UnhookWindowsHookEx(hook);
                    }
                    Err(e) => {
                        log::warn!("Maus-Hook fehlgeschlagen, keine Klickringe: {e}");
                        let _ = ready_tx.send(0);
                    }
                }
            }
            *HOOK_TX.lock() = None;
        })
        .ok()?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(id) if id != 0 => Some(HookHandle { thread_id: id, join }),
        _ => {
            *HOOK_TX.lock() = None;
            None
        }
    }
}
