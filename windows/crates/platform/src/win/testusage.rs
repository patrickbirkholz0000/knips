//! Was Knips gerade belegt: nur für den Selbsttest `soak`. Signaturen wie `mock::testusage`.

use std::collections::HashSet;
use std::mem::size_of;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetGuiResources, GetProcessHandleCount, GetProcessTimes, OpenProcess, GR_GDIOBJECTS,
    GR_USEROBJECTS, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::types::Usage;

/// Eigener Speicher eines Prozesses in MB.
fn memory(process: HANDLE) -> f64 {
    let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: `m` ist die erweiterte Fassung der Struktur und nennt ihre Größe.
    let ok = unsafe { K32GetProcessMemoryInfo(process, (&raw mut m).cast::<PROCESS_MEMORY_COUNTERS>(), m.cb) };
    if ok.as_bool() { m.PrivateUsage as f64 / 1048576.0 } else { 0.0 }
}

/// Rechenzeit eines Prozesses seit seinem Start, auf allen Kernen zusammen.
fn cpu(process: HANDLE) -> Duration {
    let [mut created, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: reine Abfrage in eigene Variablen.
    if unsafe { GetProcessTimes(process, &mut created, &mut ended, &mut kernel, &mut user) }.is_err() {
        return Duration::ZERO;
    }
    // Einheiten von 100 ns.
    let units = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Duration::from_nanos((units(kernel) + units(user)) * 100)
}

/// Fragt einen fremden Prozess ab.
fn ask<T>(id: u32, question: impl FnOnce(HANDLE) -> T) -> Option<T> {
    // SAFETY: Das Handle wird gleich wieder geschlossen.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let answer = question(process);
        let _ = CloseHandle(process);
        Some(answer)
    }
}

/// Alle Prozesse: Nummer, Elternprozess, Zahl der Threads, ob er zu WebView2 gehört.
fn processes() -> Vec<(u32, u32, u32, bool)> {
    let mut all = vec![];
    // SAFETY: Der Schnappschuss wird geschlossen, `entry` nennt seine Größe.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let name = String::from_utf16_lossy(&entry.szExeFile).to_lowercase();
            all.push((entry.th32ProcessID, entry.th32ParentProcessID, entry.cntThreads, name.starts_with("msedgewebview2.exe")));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    all
}

/// Die Prozesse von WebView2, die zu Knips gehören: Kinder und Kindeskinder. Nur die von WebView2, denn Windows vergibt Nummern neu,
/// auch fremde Prozesse nennen als Eltern manchmal unsere.
fn web_family(all: &[(u32, u32, u32, bool)], own: u32) -> HashSet<u32> {
    let mut family = HashSet::from([own]);
    loop {
        let more: Vec<u32> = all.iter().filter(|(id, parent, _, web)| *web && family.contains(parent) && !family.contains(id)).map(|p| p.0).collect();
        if more.is_empty() {
            break;
        }
        family.extend(more);
    }
    family.remove(&own);
    family
}

/// Rechenzeit von Knips und seinen WebView2-Prozessen bis jetzt.
pub fn busy() -> Duration {
    // SAFETY: reine Abfragen über den eigenen Prozess.
    let (me, own) = unsafe { (GetCurrentProcess(), GetCurrentProcessId()) };
    cpu(me) + web_family(&processes(), own).into_iter().filter_map(|id| ask(id, cpu)).sum::<Duration>()
}

pub fn now() -> Usage {
    let all = processes();
    // SAFETY: reine Abfragen über den eigenen Prozess.
    let (me, own) = unsafe { (GetCurrentProcess(), GetCurrentProcessId()) };
    let family = web_family(&all, own);
    let web_memory = family.iter().filter_map(|id| ask(*id, memory)).sum();
    let mut handles = 0;
    // SAFETY: reine Abfragen über den eigenen Prozess.
    unsafe {
        let _ = GetProcessHandleCount(me, &mut handles);
        Usage {
            handles,
            gdi: GetGuiResources(me, GR_GDIOBJECTS),
            user: GetGuiResources(me, GR_USEROBJECTS),
            threads: all.iter().find(|p| p.0 == own).map_or(0, |p| p.2),
            memory: memory(me),
            web_memory,
            web_processes: family.len() as u32,
        }
    }
}
