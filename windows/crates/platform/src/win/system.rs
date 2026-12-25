//! Angaben für die Nutzungsstatistik (Windows-Version, Anzeigesprache), wer Knips gestartet hat, freier Speicherplatz,
//! gedrückte Maustasten, eingestellte Textgröße.

use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};

use super::util::{from_wide, wide, wide_path};

const CURRENT_VERSION: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
/// Einstellungen → Barrierefreiheit → Textgröße (`TextScaleFactor`, in Prozent).
pub(crate) const ACCESSIBILITY: PCWSTR = w!("Software\\Microsoft\\Accessibility");

fn dword(name: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut len = 4u32;
    // SAFETY: data/len gültig, DWORD-Wert.
    let err = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, CURRENT_VERSION, name, RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut len))
    };
    (err.0 == 0).then_some(data)
}

fn string(name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 64];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: Puffer und Länge (in Bytes) passen zusammen.
    let err = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, CURRENT_VERSION, name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) };
    (err.0 == 0).then(|| from_wide(&buf).trim().to_string())
}

/// Windows-Version wie „10.0.26100“ (Haupt.Neben.Build). Aus der Registry, weil `GetVersionEx`
/// ohne passendes Manifest eine ältere Version meldet.
pub fn os_version() -> String {
    let major = dword(w!("CurrentMajorVersionNumber")).unwrap_or(10);
    let minor = dword(w!("CurrentMinorVersionNumber")).unwrap_or(0);
    format!("{major}.{minor}.{}", build_number())
}

/// Build-Nummer (19041 = Windows 10 2004, 22000 = Windows 11); 0 = unbekannt.
pub(crate) fn build_number() -> u32 {
    string(w!("CurrentBuildNumber")).and_then(|b| b.parse::<u32>().ok()).unwrap_or(0)
}

/// Anzeigesprache des Benutzers, z. B. „de-DE“.
pub fn ui_language() -> String {
    let mut buf = [0u16; 85];
    // SAFETY: Puffer gültig; die Funktion schreibt höchstens seine Länge.
    let n = unsafe { LCIDToLocaleName(GetUserDefaultUILanguage() as u32, Some(&mut buf), 0) };
    if n > 0 {
        from_wide(&buf)
    } else {
        String::new()
    }
}

/// Textgröße aus den Einstellungen von Windows (Barrierefreiheit), 1,0 bis 2,25.
pub fn text_scale() -> f64 {
    let mut data = 0u32;
    let mut len = 4u32;
    // SAFETY: data/len gültig, DWORD-Wert.
    let err = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, ACCESSIBILITY, w!("TextScaleFactor"), RRF_RT_REG_DWORD, None, Some(&mut data as *mut u32 as *mut _), Some(&mut len))
    };
    if err.0 == 0 { (f64::from(data) / 100.0).clamp(1.0, 2.25) } else { 1.0 }
}

/// Hält jemand gerade eine Maustaste gedrückt? Links oder rechts, denn wer sie vertauscht hat, zieht mit der rechten.
pub fn mouse_down() -> bool {
    // SAFETY: einfache Abfragen; das oberste Bit heißt „gedrückt“.
    [VK_LBUTTON, VK_RBUTTON].iter().any(|key| unsafe { GetAsyncKeyState(key.0 as i32) } < 0)
}

/// Freier Speicherplatz (für diesen Benutzer) auf dem Laufwerk von `folder`, in Bytes.
pub fn free_space(folder: &Path) -> Option<u64> {
    let folder = wide_path(folder);
    let mut free = 0u64;
    // SAFETY: Pfad endet mit 0, Ausgabezeiger zeigt auf eine lokale Variable.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(folder.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

// ---------------------------------------------------------------- Wer hat Knips gestartet?

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: gültiges, eigenes Handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// (Prozess, Elternprozess, Name der Programmdatei) aller laufenden Prozesse.
fn processes() -> Vec<(u32, u32, String)> {
    let mut out = vec![];
    // SAFETY: Schnappschuss gehört uns; dwSize ist gesetzt, die Einträge werden nur gelesen.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let snapshot = Handle(snapshot);
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot.0, &mut entry).is_ok();
        while more {
            out.push((entry.th32ProcessID, entry.th32ParentProcessID, from_wide(&entry.szExeFile)));
            more = Process32NextW(snapshot.0, &mut entry).is_ok();
        }
    }
    out
}

/// Startzeit und Programmdatei eines Prozesses.
fn details(pid: u32) -> Option<(u64, PathBuf)> {
    // SAFETY: Handle nur zum Abfragen, wird geschlossen; Puffer und Länge passen zusammen.
    unsafe {
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user).ok()?;
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).ok()?;
        let started = ((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64;
        Some((started, PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]))))
    }
}

/// „Dateibeschreibung“ aus den Versionsangaben einer Programmdatei („Google Chrome“).
fn file_description(path: &Path) -> Option<String> {
    let path = wide_path(path);
    // SAFETY: Puffer so groß, wie Windows verlangt; die Zeiger aus VerQueryValueW zeigen hinein.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, data.as_mut_ptr() as *mut _).ok()?;
        let query = |key: &str| -> Option<(*const u16, u32)> {
            let (mut value, mut len) = (std::ptr::null_mut(), 0u32);
            let key = wide(key);
            (VerQueryValueW(data.as_ptr() as *const _, PCWSTR(key.as_ptr()), &mut value, &mut len).as_bool() && !value.is_null() && len > 0)
                .then_some((value as *const u16, len))
        };
        // Erst die angegebene Sprache, dann die üblichen (Englisch, neutral).
        let (table, _) = query("\\VarFileInfo\\Translation")?;
        let own = format!("{:04x}{:04x}", *table, *table.add(1));
        [own.as_str(), "040904b0", "000004b0"].iter().find_map(|lang| {
            let (text, len) = query(&format!("\\StringFileInfo\\{lang}\\FileDescription"))?;
            Some(from_wide(std::slice::from_raw_parts(text, len as usize)))
        })
    }
}

/// Wer den Prozess `pid` gestartet hat, als Satzanfang (`knips_core::links::describe_sender`).
fn starter_of(pid: u32, parent: u32) -> Option<String> {
    let (started, _) = details(pid)?;
    let (parent_started, exe) = details(parent)?;
    // Läuft der Elternprozess nicht mehr, kann seine Nummer inzwischen jemand anderem gehören — der ist dann jünger.
    if parent_started > started {
        return None;
    }
    let name = exe.file_name()?.to_string_lossy().into_owned();
    knips_core::links::describe_sender(&name, file_description(&exe).as_deref())
}

/// Programm, das den gerade laufenden zweiten Start von Knips ausgelöst hat (knips://-Link). Nur, solange dieser
/// zweite Prozess noch läuft. Nur Information — wie sich ein Programm nennt, ist seine Sache.
pub fn second_start_sender() -> Option<String> {
    let me = std::process::id();
    let own = std::env::current_exe().ok()?;
    let name = own.file_name()?.to_string_lossy().into_owned();
    // Der jüngste Prozess derselben Programmdatei ist der zweite Start.
    let (_, pid, parent) = processes()
        .into_iter()
        .filter(|(pid, _, exe)| *pid != me && exe.eq_ignore_ascii_case(&name))
        .filter_map(|(pid, parent, _)| details(pid).map(|(started, _)| (started, pid, parent)))
        .max()?;
    starter_of(pid, parent)
}

/// Programm, das diesen Knips-Prozess gestartet hat (erster Start mit einem knips://-Link).
pub fn own_sender() -> Option<String> {
    let me = std::process::id();
    let (_, parent, _) = processes().into_iter().find(|(pid, _, _)| *pid == me)?;
    starter_of(me, parent)
}
