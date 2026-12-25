//! Abmelden, Neustart und Herunterfahren: Windows fragt jedes Programm (`WM_QUERYENDSESSION`) und beendet es kurz
//! danach. Ein eigener Thread mit einem unsichtbaren Fenster nimmt die Frage an — so läuft der Haupt-Thread weiter, und
//! offene Editoren können in dieser Zeit noch speichern. Dasselbe Fenster erfährt, wenn sich die Bildschirme oder die
//! Textgröße ändern.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::OnceLock;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Foundation::TypedEventHandler;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, PostMessageW, RegisterClassW, SetTimer, TranslateMessage,
    ENDSESSION_CRITICAL, MSG, SPI_SETWORKAREA, WINDOW_EX_STYLE, WM_APP, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_QUERYENDSESSION, WM_SETTINGCHANGE,
    WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};
use windows::UI::ViewManagement::UISettings;

use super::system::text_scale;

/// `Some(Grund)`: Knips ist noch nicht so weit; Windows zeigt den Grund und lässt den Nutzer entscheiden.
type OnEnd = Box<dyn Fn() -> Option<String> + Send>;

/// Bildschirme, Taskleiste oder Textgröße haben sich geändert (`watch_screens`).
static ON_SCREENS: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
/// Beim An- und Abstecken meldet Windows mehrere Änderungen kurz nacheinander: erst reagieren, wenn Ruhe ist.
const SETTLE_MS: u32 = 400;
const SETTLE_TIMER: usize = 1;
/// `UISettings` meldet eine andere Textgröße.
const WM_TEXT_SCALE: u32 = WM_APP + 1;
/// Textgröße bei der letzten Meldung (Bits von `text_scale`).
static TEXT_SCALE: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static ON_END: RefCell<Option<OnEnd>> = const { RefCell::new(None) };
}

/// Fenster dieses Threads (0 = keins).
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Den Text setzen, den Windows zeigt, solange Knips das Herunterfahren aufhält (`None`: keinen mehr).
fn set_reason(hwnd: HWND, reason: Option<&str>) {
    // SAFETY: eigenes Fenster dieses Threads; der Text lebt bis nach dem Aufruf. Ohne Grund schlägt das Entfernen
    // folgenlos fehl.
    unsafe {
        let _ = ShutdownBlockReasonDestroy(hwnd);
        if let Some(Err(err)) = reason.map(|r| ShutdownBlockReasonCreate(hwnd, &HSTRING::from(r))) {
            log::warn!("Grund fürs Aufhalten nicht gesetzt: {err}");
        }
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_QUERYENDSESSION => {
            log::info!("Windows beendet die Sitzung ({:#x})", lp.0);
            // Dauert es länger, steht in der Übersicht von Windows, worauf es wartet. Ohne Text beendete es Knips nach 5 s
            // einfach (kein sichtbares Fenster an diesem Thread).
            set_reason(hwnd, Some("Knips speichert noch."));
            let reason = std::panic::catch_unwind(|| ON_END.with(|f| f.borrow().as_ref().and_then(|f| f()))).unwrap_or(None);
            match reason {
                // Bei einem erzwungenen Ende zählt die Antwort nicht.
                Some(reason) if lp.0 as u32 & ENDSESSION_CRITICAL == 0 => {
                    log::info!("Sitzungsende aufgehalten: {reason}");
                    set_reason(hwnd, Some(&reason));
                    LRESULT(0)
                }
                // Knips endet gleich über den Haupt-Thread (`WM_ENDSESSION` → `RunEvent::Exit`).
                _ => {
                    set_reason(hwnd, None);
                    LRESULT(1)
                }
            }
        }
        WM_TIMER if wp.0 == SETTLE_TIMER => {
            // SAFETY: eigener Zeitgeber dieses Fensters.
            unsafe {
                let _ = KillTimer(Some(hwnd), SETTLE_TIMER);
            }
            if let Some(changed) = ON_SCREENS.get() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(changed));
            }
            LRESULT(0)
        }
        _ => {
            // Auflösung, An- und Abstecken, Skalierung; Taskleiste verschoben oder eingeblendet; Textgröße.
            let screens = matches!(msg, WM_DISPLAYCHANGE | WM_DPICHANGED | WM_TEXT_SCALE);
            if screens || msg == WM_SETTINGCHANGE && (wp.0 as u32 == SPI_SETWORKAREA.0 || other_text_scale()) {
                // SAFETY: eigenes Fenster; ein laufender Zeitgeber beginnt von vorn.
                unsafe { SetTimer(Some(hwnd), SETTLE_TIMER, SETTLE_MS, None) };
            }
            // SAFETY: Standardbehandlung mit unveränderten Parametern.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
    }
}

/// Andere Textgröße als bei der letzten Frage?
fn other_text_scale() -> bool {
    let now = text_scale().to_bits();
    TEXT_SCALE.swap(now, Ordering::SeqCst) != now
}

/// Meldungen über die Textgröße bestellen; sie kommen, solange der Rückgabewert lebt.
fn watch_text_scale(hwnd: HWND) -> windows::core::Result<UISettings> {
    let settings = UISettings::new()?;
    let window = hwnd.0 as isize;
    settings.TextScaleFactorChanged(&TypedEventHandler::new(move |_, _| {
        // SAFETY: eigenes Fenster, es bleibt bis zum Ende des Prozesses.
        unsafe { PostMessageW(Some(HWND(window as *mut _)), WM_TEXT_SCALE, WPARAM(0), LPARAM(0)) }
    }))?;
    Ok(settings)
}

/// Ruft `on_change` auf, wenn sich Bildschirme, Auflösung, Skalierung, der Arbeitsbereich (Taskleiste) oder die Textgröße
/// geändert haben, einmal je Umbau. Braucht das Fenster von `watch_end`; die Funktion läuft in dessen Thread und darf ihn
/// nicht aufhalten.
pub fn watch_screens(on_change: impl Fn() + Send + Sync + 'static) {
    let _ = ON_SCREENS.set(Box::new(on_change));
}

/// Ruft `on_end` auf, wenn Windows die Sitzung beenden will (eigener Thread). Die Funktion speichert, was offen ist, und
/// darf dafür höchstens etwa 4 s brauchen. `Some(Grund)` hält das Herunterfahren auf.
pub fn watch_end(on_end: impl Fn() -> Option<String> + Send + 'static) {
    let on_end: OnEnd = Box::new(on_end);
    let spawned = std::thread::Builder::new().name("knips-session".into()).spawn(move || {
        ON_END.with(|f| *f.borrow_mut() = Some(on_end));
        // SAFETY: Fensterklasse und Fenster gehören diesem Thread, der die Nachrichten auch verarbeitet. Kein
        // Nachrichtenfenster (HWND_MESSAGE): Das bekäme die Frage von Windows nicht. Sichtbar wird es nie.
        unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null()).map(|h| HINSTANCE(h.0)).unwrap_or_default();
            let class = w!("KnipsSession");
            let wc = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: hinst, lpszClassName: class, ..Default::default() };
            RegisterClassW(&wc);
            let hwnd = match CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("Knips"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(hinst), None) {
                Ok(hwnd) => hwnd,
                Err(err) => {
                    log::error!("Herunterfahren wird nicht beobachtet: {err}");
                    return;
                }
            };
            WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
            other_text_scale();
            let _text_scale = watch_text_scale(hwnd).inspect_err(|err| log::warn!("Textgröße wird nicht beobachtet: {err}"));
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    if let Err(err) = spawned {
        log::error!("Herunterfahren wird nicht beobachtet: {err}");
    }
}

/// Selbsttest: dieselbe Frage stellen wie Windows und die Antwort lesen.
#[cfg(feature = "dev")]
pub mod test {
    use std::time::Duration;

    use anyhow::{bail, Result};
    use windows::core::PWSTR;
    use windows::Win32::System::Shutdown::ShutdownBlockReasonQuery;
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_NORMAL};

    use super::*;

    fn window() -> Result<HWND> {
        match WINDOW.load(Ordering::SeqCst) {
            0 => bail!("kein Fenster fürs Sitzungsende"),
            h => Ok(HWND(h as *mut _)),
        }
    }

    /// „Darf die Sitzung enden?“ — Antwort und Dauer.
    pub fn query() -> Result<(bool, Duration)> {
        let t = std::time::Instant::now();
        let mut answer = 0usize;
        // SAFETY: eigenes Fenster, Ausgabezeiger zeigt auf eine lokale Variable.
        let sent = unsafe { SendMessageTimeoutW(window()?, WM_QUERYENDSESSION, WPARAM(0), LPARAM(0), SMTO_NORMAL, 20_000, Some(&mut answer)) };
        if sent.0 == 0 {
            bail!("keine Antwort auf die Frage nach dem Sitzungsende");
        }
        Ok((answer != 0, t.elapsed()))
    }

    /// Grund, den Windows gerade anzeigen würde.
    pub fn reason() -> Option<String> {
        let mut buf = [0u16; 257];
        let mut len = buf.len() as u32;
        // SAFETY: Puffer und Länge passen zusammen.
        unsafe { ShutdownBlockReasonQuery(window().ok()?, Some(PWSTR(buf.as_mut_ptr())), &mut len) }.ok()?;
        Some(crate::win::util::from_wide(&buf))
    }
}
