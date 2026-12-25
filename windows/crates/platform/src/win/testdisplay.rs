//! Auflösung und Skalierung des Hauptbildschirms ändern: nur für Selbsttests auf Rechnern ohne Nutzer (CI). Signaturen
//! wie `mock::testdisplay`.

use std::mem::size_of;

use anyhow::{bail, ensure, Context, Result};
use windows::core::PCWSTR;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_TYPE, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_DISPLAY_SETTINGS_MODE,
};

fn mode() -> DEVMODEW {
    DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() }
}

/// Auflösungen, die der Hauptbildschirm beherrscht, nach Fläche.
pub fn resolutions() -> Vec<(i32, i32)> {
    let mut all = vec![];
    for n in 0..5000 {
        let mut m = mode();
        // SAFETY: `m` ist gültig und trägt seine Größe.
        if !unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_DISPLAY_SETTINGS_MODE(n), &mut m) }.as_bool() {
            break;
        }
        all.push((m.dmPelsWidth as i32, m.dmPelsHeight as i32));
    }
    all.sort_by_key(|(w, h)| (w * h, *w));
    all.dedup();
    all
}

/// Auflösung ändern, ohne sie zu merken (`restore` stellt die gespeicherte wieder her).
pub fn set_resolution((w, h): (i32, i32)) -> Result<()> {
    let m = DEVMODEW { dmPelsWidth: w as u32, dmPelsHeight: h as u32, dmFields: DM_PELSWIDTH | DM_PELSHEIGHT, ..mode() };
    // SAFETY: `m` ist gültig und überlebt den Aufruf.
    let result = unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), Some(&m), None, CDS_TYPE(0), None) };
    ensure!(result == DISP_CHANGE_SUCCESSFUL, "Auflösung {w}×{h}: {result:?}");
    Ok(())
}

pub fn restore() {
    // SAFETY: ohne Angaben gilt wieder, was in der Registry steht.
    unsafe {
        ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None);
    }
}

/// Stufen der Einstellungen-App. Windows zählt sie relativ zur empfohlenen.
const STEPS: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

/// Nicht dokumentierte Anfragen, mit denen die Einstellungen-App die Skalierung liest (−3) und setzt (−4).
#[repr(C)]
struct ReadScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    lowest: i32,
    current: i32,
    highest: i32,
}

#[repr(C)]
struct WriteScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    relative: i32,
}

fn header(kind: i32, size: usize) -> Result<DISPLAYCONFIG_DEVICE_INFO_HEADER> {
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: Größen erst abfragen, dann passende Puffer übergeben.
    let path = unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).ok()?;
        let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path_list.as_mut_ptr(), &mut modes, mode_list.as_mut_ptr(), None).ok()?;
        path_list.into_iter().next().context("kein aktiver Bildschirm")?
    };
    Ok(DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind),
        size: size as u32,
        adapterId: path.sourceInfo.adapterId,
        id: path.sourceInfo.id,
    })
}

fn read_scale() -> Result<ReadScale> {
    let mut read = ReadScale { header: header(-3, size_of::<ReadScale>())?, lowest: 0, current: 0, highest: 0 };
    // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut read.header) };
    ensure!(code == 0, "Skalierung nicht lesbar (Fehler {code})");
    Ok(read)
}

/// Skalierungen in Prozent, die der Hauptbildschirm bei dieser Auflösung zulässt.
pub fn scales() -> Result<Vec<u32>> {
    let read = read_scale()?;
    let highest = (read.highest - read.lowest).clamp(0, STEPS.len() as i32 - 1) as usize;
    Ok(STEPS[..=highest].to_vec())
}

/// Skalierung ändern wie in den Einstellungen. Windows merkt sie sich, auch über das Programm hinaus.
pub fn set_scale(percent: u32) -> Result<()> {
    let read = read_scale()?;
    let allowed = scales()?;
    let Some(step) = allowed.iter().position(|p| *p == percent) else { bail!("{percent} % geht hier nicht, nur {allowed:?}") };
    let write = WriteScale { header: header(-4, size_of::<WriteScale>())?, relative: step as i32 + read.lowest };
    // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
    let code = unsafe { DisplayConfigSetDeviceInfo(&write.header) };
    ensure!(code == 0, "Skalierung {percent} %: Fehler {code}");
    Ok(())
}
