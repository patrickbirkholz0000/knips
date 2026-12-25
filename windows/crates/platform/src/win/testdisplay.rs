//! Bildschirme umstellen wie in den Einstellungen von Windows: nur für Selbsttests auf Rechnern ohne Nutzer (CI). `name` wie
//! in `Monitor::name`. Signaturen wie `mock::testdisplay`.

use std::mem::size_of;

use anyhow::{bail, ensure, Context, Result};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, SetDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE,
    DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE_0, SDC_APPLY, SDC_TOPOLOGY_EXTEND,
};
use windows::Win32::Foundation::{LPARAM, POINTL, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_NORESET, CDS_TYPE, CDS_UPDATEREGISTRY, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DMDO_90,
    DMDO_DEFAULT, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION, ENUM_DISPLAY_SETTINGS_MODE,
};
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_AVAILABLE, HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, SystemParametersInfoW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_GETCLIENTAREAANIMATION,
    SPI_SETCLIENTAREAANIMATION, SPI_SETHIGHCONTRAST, WM_SETTINGCHANGE,
};

use knips_core::RgbaImage;

use super::d3d::{item_for_monitor, Wgc};
use super::hdr;
use super::system::ACCESSIBILITY;
use super::util::wide;
use crate::types::{IRect, Monitor};

fn mode() -> DEVMODEW {
    DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() }
}

/// Auflösungen, die der Bildschirm beherrscht, nach Fläche.
pub fn resolutions(name: &str) -> Vec<(i32, i32)> {
    let name = HSTRING::from(name);
    let mut all = vec![];
    for n in 0..5000 {
        let mut m = mode();
        // SAFETY: `m` ist gültig und trägt seine Größe.
        if !unsafe { EnumDisplaySettingsW(&name, ENUM_DISPLAY_SETTINGS_MODE(n), &mut m) }.as_bool() {
            break;
        }
        all.push((m.dmPelsWidth as i32, m.dmPelsHeight as i32));
    }
    all.sort_by_key(|(w, h)| (w * h, *w));
    all.dedup();
    all
}

/// Auflösung des Hauptbildschirms ändern, ohne sie zu merken (`restore` stellt die gespeicherte wieder her).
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

// ---------------------------------------------------------------- Mehrere Bildschirme

/// Arbeitsfläche auf alle angeschlossenen Bildschirme erweitern.
pub fn extend() -> Result<()> {
    // SAFETY: ohne eigene Konfiguration, Windows nimmt die gemerkte oder legt eine an.
    let code = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_TOPOLOGY_EXTEND) };
    ensure!(code == 0, "Arbeitsfläche erweitern: Fehler {code}");
    Ok(())
}

/// Bildschirm an diese Stelle legen, in dieser Auflösung, um 90° gedreht, wenn er höher als breit sein soll. Ein abgesteckter
/// (`unplug`) ist damit wieder da.
pub fn place(name: &str, rect: IRect) -> Result<()> {
    let mut m = DEVMODEW {
        dmPelsWidth: rect.width as u32,
        dmPelsHeight: rect.height as u32,
        dmFields: DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYORIENTATION,
        ..mode()
    };
    m.Anonymous1.Anonymous2.dmPosition = POINTL { x: rect.x, y: rect.y };
    m.Anonymous1.Anonymous2.dmDisplayOrientation = if rect.height > rect.width { DMDO_90 } else { DMDO_DEFAULT };
    apply(name, &m)
}

/// Bildschirm aus der Arbeitsfläche nehmen: Für Programme ist er dann weg wie ohne Kabel.
pub fn unplug(name: &str) -> Result<()> {
    // Breite und Höhe 0 heißt: abgemeldet.
    apply(name, &DEVMODEW { dmFields: DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT, ..mode() })
}

fn apply(name: &str, m: &DEVMODEW) -> Result<()> {
    let device = HSTRING::from(name);
    // SAFETY: `m` und `device` sind gültig und überleben die Aufrufe.
    let result = unsafe {
        match ChangeDisplaySettingsExW(&device, Some(m), None, CDS_UPDATEREGISTRY | CDS_NORESET, None) {
            DISP_CHANGE_SUCCESSFUL => ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None),
            refused => refused,
        }
    };
    ensure!(result == DISP_CHANGE_SUCCESSFUL, "Bildschirm {name} umstellen: {result:?}");
    Ok(())
}

/// Helligkeit gewöhnlicher Inhalte bei eingeschaltetem HDR (1,0 = 80 cd/m²). `None`: HDR ist aus.
pub fn hdr(name: &str) -> Option<f32> {
    hdr::white(crate::monitors::list().iter().find(|m| m.name == name)?)
}

/// `DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE`, ab Windows 11 24H2. Aufbau wie `DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE`.
const SET_HDR_STATE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(16);

/// HDR ein- oder ausschalten.
pub fn set_hdr(name: &str, on: bool) -> Result<()> {
    let path = hdr::config_path(name).with_context(|| format!("Bildschirm {name} gibt es nicht"))?;
    let set = |kind| {
        let state = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: kind,
                size: size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            Anonymous: DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE_0 { value: on as u32 },
        };
        // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
        unsafe { DisplayConfigSetDeviceInfo(&state.header) }
    };
    let codes = (set(SET_HDR_STATE), set(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE));
    ensure!(codes.0 == 0 || codes.1 == 0, "HDR auf {name}: Fehler {} und {}", codes.0, codes.1);
    Ok(())
}

/// Nicht dokumentiert: So stellt die Einstellungen-App die „Helligkeit von SDR-Inhalten“ (−18).
#[repr(C)]
struct WriteWhite {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    level: u32,
    last: u32,
}

/// Helligkeit gewöhnlicher Inhalte bei eingeschaltetem HDR in cd/m² (80 bis 480).
pub fn set_white(name: &str, nits: f32) -> Result<()> {
    let path = hdr::config_path(name).with_context(|| format!("Bildschirm {name} gibt es nicht"))?;
    let write = WriteWhite {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(-18),
            size: size_of::<WriteWhite>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        level: (nits / 80.0 * 1000.0).round() as u32,
        last: 1,
    };
    // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
    let code = unsafe { DisplayConfigSetDeviceInfo(&write.header) };
    ensure!(code == 0, "Helligkeit auf {name}: Fehler {code}");
    Ok(())
}

/// Standbild, wie es ohne Rücksicht auf HDR aussähe.
pub fn still_in_8_bit(monitor: &Monitor) -> Result<RgbaImage> {
    super::util::init_com();
    let mut wgc = Wgc::start(&item_for_monitor(monitor.id)?, None)?;
    Ok(wgc.grab(None, 1500, true)?.context("kein Bild")?.0)
}

// ---------------------------------------------------------------- Skalierung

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

/// Textgröße in Prozent (100 bis 225) wie unter Einstellungen → Barrierefreiheit.
pub fn set_text_scale(percent: u32) -> Result<()> {
    // SAFETY: DWORD-Wert mit seiner Länge; die Rundmeldung wartet höchstens eine Sekunde je Fenster.
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, ACCESSIBILITY, w!("TextScaleFactor"), REG_DWORD.0, Some(&percent as *const u32 as *const _), 4).ok()?;
        let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 1000, None);
    }
    Ok(())
}

/// Kontrastdesign ein- oder ausschalten.
pub fn set_contrast_theme(on: bool) -> Result<()> {
    let mut scheme = wide("High Contrast Black");
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        dwFlags: if on { HCF_AVAILABLE | HCF_HIGHCONTRASTON } else { HCF_AVAILABLE },
        lpszDefaultScheme: PWSTR(scheme.as_mut_ptr()),
    };
    // SAFETY: Struktur mit ihrer Größe; der Name lebt bis nach dem Aufruf.
    unsafe { SystemParametersInfoW(SPI_SETHIGHCONTRAST, contrast.cbSize, Some(&mut contrast as *mut _ as *mut _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) }
        .context("Kontrastdesign umstellen")
}

/// Sind die Animationseffekte an (Einstellungen → Barrierefreiheit → Visuelle Effekte)?
pub fn animations() -> bool {
    let mut on = 1i32;
    // SAFETY: `on` ist ein BOOL und überlebt den Aufruf.
    let read = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut i32 as *mut _), Default::default()) };
    read.is_err() || on != 0
}

/// Animationseffekte ein- oder ausschalten.
pub fn set_animations(on: bool) -> Result<()> {
    // SAFETY: Hier steht der Wert selbst an der Stelle des Zeigers.
    unsafe { SystemParametersInfoW(SPI_SETCLIENTAREAANIMATION, 0, Some(on as usize as *mut _), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) }
        .context("Animationseffekte umstellen")
}

fn header(name: &str, kind: i32, size: usize) -> Result<DISPLAYCONFIG_DEVICE_INFO_HEADER> {
    let path = hdr::config_path(name).with_context(|| format!("Bildschirm {name} gibt es nicht"))?;
    Ok(DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(kind),
        size: size as u32,
        adapterId: path.sourceInfo.adapterId,
        id: path.sourceInfo.id,
    })
}

fn read_scale(name: &str) -> Result<ReadScale> {
    let mut read = ReadScale { header: header(name, -3, size_of::<ReadScale>())?, lowest: 0, current: 0, highest: 0 };
    // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut read.header) };
    ensure!(code == 0, "Skalierung nicht lesbar (Fehler {code})");
    Ok(read)
}

fn allowed(read: &ReadScale) -> &'static [u32] {
    &STEPS[..=(read.highest - read.lowest).clamp(0, STEPS.len() as i32 - 1) as usize]
}

/// Skalierungen in Prozent, die der Bildschirm bei seiner Auflösung zulässt.
pub fn scales(name: &str) -> Result<Vec<u32>> {
    Ok(allowed(&read_scale(name)?).to_vec())
}

/// Skalierung ändern. Windows merkt sie sich, auch über das Programm hinaus.
pub fn set_scale(name: &str, percent: u32) -> Result<()> {
    let read = read_scale(name)?;
    let Some(step) = allowed(&read).iter().position(|p| *p == percent) else { bail!("{percent} % geht hier nicht, nur {:?}", allowed(&read)) };
    let write = WriteScale { header: header(name, -4, size_of::<WriteScale>())?, relative: step as i32 + read.lowest };
    // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
    let code = unsafe { DisplayConfigSetDeviceInfo(&write.header) };
    ensure!(code == 0, "Skalierung {percent} %: Fehler {code}");
    Ok(())
}
