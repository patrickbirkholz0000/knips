//! Explorer, Standardprogramme, Papierkorb, Fenster nach vorn.

use std::os::windows::process::CommandExt;
use std::path::Path;

use anyhow::{bail, Result};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, KEYEVENTF_KEYUP, VK_MENU,
};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHFileOperationW, SHOpenFolderAndSelectItems, SHQueryRecycleBinW, ShellExecuteW, Shell_NotifyIconGetRect,
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FO_DELETE, NOTIFYICONIDENTIFIER, SHFILEOPSTRUCTW,
    SHQUERYRBINFO,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, FindWindowExW, FindWindowW, GetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow,
    IsIconic, IsWindow, PostMessageW, RegisterWindowMessageW, SetForegroundWindow, ShowWindow, ASFW_ANY, MB_OK, SW_RESTORE, SW_SHOWNORMAL,
};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Threading::AttachThreadInput;

use super::util::{from_wide, hwnd, init_com, wide, wide_path};

fn shell_execute(file: &[u16]) -> Result<()> {
    shell_execute_verb(w!("open"), file)
}

fn shell_execute_verb(verb: PCWSTR, file: &[u16]) -> Result<()> {
    // SAFETY: `file` ist null-terminiert und lebt über den Aufruf; `verb` ist ein statischer String.
    let r = unsafe { ShellExecuteW(None, verb, PCWSTR(file.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // Rückgabe > 32 = Erfolg (alte Win16-Konvention).
    if r.0 as isize > 32 {
        Ok(())
    } else {
        bail!("ShellExecute fehlgeschlagen ({})", r.0 as isize)
    }
}

/// Datei/Ordner mit der Standard-App öffnen.
pub fn open_path(path: &Path) -> Result<()> {
    shell_execute(&wide_path(path))
}

/// Ordner im Explorer öffnen — nur Ordner. Das Verb „explore“ gibt es nur für Ordner; eine Datei oder ein
/// Programm an dieser Stelle wird damit nie gestartet.
pub fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        bail!("Kein Ordner: {}", path.display());
    }
    shell_execute_verb(w!("explore"), &wide_path(path))
}

pub fn open_url(url: &str) -> Result<()> {
    shell_execute(&wide(url))
}

/// Im Explorer zeigen und markieren.
pub fn reveal(path: &Path) -> Result<()> {
    init_com();
    let wp = wide_path(path);
    // SAFETY: wp ist null-terminiert; das PIDL wird mit ILFree freigegeben.
    let ok = unsafe {
        let pidl = ILCreateFromPathW(PCWSTR(wp.as_ptr()));
        if pidl.is_null() {
            false
        } else {
            let r = SHOpenFolderAndSelectItems(pidl, None, 0);
            ILFree(Some(pidl));
            r.is_ok()
        }
    };
    if ok {
        return Ok(());
    }
    // Rückfall: explorer /select,"Pfad" (Anführungszeichen selbst setzen, nicht von Rust quoten lassen).
    let p = path.to_string_lossy().replace('/', "\\");
    std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{p}\"")).spawn()?;
    Ok(())
}

fn hkcu_dword(key: &str, value: &str) -> Option<u32> {
    let (key, value) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut len = 4u32;
    // SAFETY: null-terminierte Zeichenketten, data/len passen zu einem DWORD.
    let err = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut len))
    };
    (err.0 == 0).then_some(data)
}

/// Taskleiste im hellen Modus (Einstellungen → Personalisierung → Farben, „Windows-Modus“)? Fehlt der Wert
/// (Windows 10 vor 1903), ist sie dunkel.
pub fn taskbar_light() -> bool {
    hkcu_dword("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "SystemUsesLightTheme") == Some(1)
}

/// Das verborgene Fenster, an dem das Symbol von Knips hängt, und dessen Nummer. Beides vergibt das Paket `tray-icon`, das
/// seine Symbole ab 1 zählt.
pub(super) fn tray_icon() -> Option<(HWND, u32)> {
    let mut previous = None;
    // SAFETY: Aufzählung über Fensterklasse und Vorgänger, `pid` lebt über den Aufruf.
    unsafe {
        while let Ok(window) = FindWindowExW(None, previous, w!("tray_icon_app"), None) {
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if pid == GetCurrentProcessId() {
                return Some((window, 1));
            }
            previous = Some(window);
        }
    }
    None
}

/// Fehlt das Symbol, obwohl die Taskleiste da ist und antwortet?
pub fn tray_icon_lost() -> bool {
    let Some((window, id)) = tray_icon() else { return false };
    let icon = NOTIFYICONIDENTIFIER { cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32, hWnd: window, uID: id, ..Default::default() };
    // SAFETY: `icon` lebt über den Aufruf, die Fensterklasse ist ein statischer String.
    unsafe {
        FindWindowW(w!("Shell_TrayWnd"), None).is_ok_and(|taskbar| !IsHungAppWindow(taskbar).as_bool() && Shell_NotifyIconGetRect(&icon).is_err())
    }
}

/// Meldet das Symbol noch einmal an. Dafür bekommt es dieselbe Nachricht wie nach einem Neustart des Explorers.
pub fn readd_tray_icon() {
    let Some((window, _)) = tray_icon() else { return };
    // SAFETY: eigenes Fenster, die Nachricht trägt keine Daten.
    unsafe {
        let _ = PostMessageW(Some(window), RegisterWindowMessageW(w!("TaskbarCreated")), WPARAM(0), LPARAM(0));
    }
}

/// Liegt das Symbol fest in der Taskleiste (`true`) oder hinter dem Pfeil (`false`)? Windows 11 führt das je Programm; `None`, wenn es
/// dort nicht steht (Windows 10, oder das Symbol war noch nie zu sehen).
pub fn tray_icon_pinned() -> Option<bool> {
    let exe = std::env::current_exe().ok()?.to_string_lossy().to_lowercase();
    let mut icons = HKEY::default();
    let mut pinned = None;
    // SAFETY: Puffer und Längen passen zusammen, der Schlüssel wird geschlossen.
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, w!("Control Panel\\NotifyIconSettings"), None, KEY_READ, &mut icons).ok().ok()?;
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(icons, index, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None).is_err() {
                break;
            }
            let mut path = [0u16; 1024];
            let mut size = std::mem::size_of_val(&path) as u32;
            let read = RegGetValueW(icons, PCWSTR(name.as_ptr()), w!("ExecutablePath"), RRF_RT_REG_SZ, None, Some(path.as_mut_ptr() as *mut _), Some(&mut size));
            // Unter „Programme“ und „Windows“ steht statt des Ordners seine Kennung: {6D809377-…}\Knips\knips.exe.
            let path = from_wide(&path).to_lowercase();
            let ours = match path.strip_prefix('{').and_then(|p| p.split_once('}')) {
                Some((_, rest)) => exe.ends_with(rest),
                None => exe == path,
            };
            if read.is_err() || !ours {
                continue;
            }
            let mut promoted = 0u32;
            let mut size = 4u32;
            let read = RegGetValueW(icons, PCWSTR(name.as_ptr()), w!("IsPromoted"), RRF_RT_REG_DWORD, None, Some(&mut promoted as *mut u32 as *mut _), Some(&mut size));
            pinned = Some(pinned == Some(true) || (read.is_ok() && promoted == 1));
        }
        let _ = RegCloseKey(icons);
    }
    pinned
}

/// Landet `path` beim Löschen im Papierkorb? Nein auf Netzlaufwerken, Wechseldatenträgern (USB-Sticks,
/// Speicherkarten), CD/RAM-Laufwerken, Laufwerken ohne Papierkorb und wenn für das Laufwerk
/// „Dateien sofort löschen“ (bzw. die Richtlinie „Keine Dateien in den Papierkorb“) eingestellt ist.
pub fn can_trash(path: &Path) -> bool {
    let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let wp = wide_path(&abs);
    let mut root = [0u16; 1024];
    // SAFETY: wp ist null-terminiert, root ein beschreibbarer Puffer.
    if unsafe { GetVolumePathNameW(PCWSTR(wp.as_ptr()), &mut root) }.is_err() {
        return false;
    }
    // Nur feste Laufwerke (3 = DRIVE_FIXED) haben einen Papierkorb.
    // SAFETY: root ist null-terminiert.
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3 {
        return false;
    }
    let mut info = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // SAFETY: root ist null-terminiert, info hat die richtige Größe.
    if unsafe { SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut info) }.is_err() {
        return false;
    }
    if hkcu_dword("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\Explorer", "NoRecycleFiles") == Some(1) {
        return false;
    }
    // „Dateien sofort löschen“ je Laufwerk: Explorer\BitBucket\Volume\{GUID}\NukeOnDelete.
    let mut volume = [0u16; 64];
    // SAFETY: root ist null-terminiert, volume ein beschreibbarer Puffer (≥ 50 Zeichen).
    if unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut volume) }.is_ok() {
        let name = super::util::from_wide(&volume);
        if let Some(guid) = name.find('{').and_then(|a| name[a..].find('}').map(|b| &name[a..=a + b])) {
            let key = format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\BitBucket\\Volume\\{guid}");
            if hkcu_dword(&key, "NukeOnDelete") == Some(1) {
                return false;
            }
        }
    }
    true
}

/// In den Papierkorb. Würde Windows die Datei doch endgültig löschen (z. B. zu groß für den
/// Papierkorb), fragt es vorher selbst nach (`FOF_WANTNUKEWARNING`); Laufwerke ohne Papierkorb
/// erkennt `can_trash` vorab.
pub fn trash(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    // pFrom: Liste, doppelt null-terminiert. Der Pfad muss absolut sein, sonst kein Papierkorb.
    let abs = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) };
    let mut from = wide_path(&abs);
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    // SAFETY: `op` und `from` leben über den Aufruf.
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted.as_bool() {
        bail!("Papierkorb fehlgeschlagen (Code {r:#x})");
    }
    Ok(())
}

/// Fenster nach vorn holen (auch wenn Knips gerade nicht im Vordergrund ist).
pub fn activate(h: isize) {
    let w = hwnd(h);
    // SAFETY: reine Win32-Aufrufe mit Handles, die ungültig sein dürfen (dann tun sie nichts).
    unsafe {
        if !IsWindow(Some(w)).as_bool() {
            return;
        }
        if IsIconic(w).as_bool() {
            let _ = ShowWindow(w, SW_RESTORE);
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if SetForegroundWindow(w).as_bool() && GetForegroundWindow() == w {
            return;
        }
        // Windows verweigert den Wechsel, wenn wir nicht im Vordergrund sind. Eingabewarteschlange
        // des Vordergrund-Threads an unsere hängen, dann darf SetForegroundWindow durch.
        let fg = GetForegroundWindow();
        let fg_thread = if fg.0.is_null() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let me = GetCurrentThreadId();
        let attached = fg_thread != 0 && fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let _ = BringWindowToTop(w);
        let _ = SetForegroundWindow(w);
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        if GetForegroundWindow() != w {
            // Letzter Ausweg: eine Alt-Taste „antippen“ — danach gilt der Prozess als Eingabe-Empfänger.
            keybd_event(VK_MENU.0 as u8, 0, Default::default(), 0);
            keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            let _ = SetForegroundWindow(w);
        }
    }
}

/// Aktuelles Vordergrundfenster (um den Fokus nach dem Overlay zurückzugeben).
pub fn foreground() -> isize {
    // SAFETY: keine Parameter.
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn beep() {
    // SAFETY: keine Zeiger.
    unsafe {
        let _ = MessageBeep(MB_OK);
    }
}
