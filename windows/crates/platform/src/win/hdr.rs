//! Ist auf einem Bildschirm HDR an, und wie hell zeigt Windows dort gewöhnliche Inhalte? Umgerechnet wird in
//! `knips_core::hdr`.

use std::mem::size_of;
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput, IDXGIOutput6};

use super::util::from_wide;
use crate::types::Monitor;

/// Falls Windows den Wert nicht nennt: 200 cd/m², etwa die Vorgabe.
const USUAL: f32 = 2.5;

/// Helligkeit gewöhnlicher Inhalte auf diesem Bildschirm (1,0 = 80 cd/m²). `None`: HDR ist aus.
pub fn white(monitor: &Monitor) -> Option<f32> {
    // Immer frisch aufzählen: Eine Aufzählung von vorhin zeigt den Stand von vorhin.
    // SAFETY: reine COM-Aufzählung.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapters = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
        let mut outputs = adapters.flat_map(|a| (0..).map_while(move |j| a.EnumOutputs(j).ok()));
        white_of(&outputs.find(|o| o.GetDesc().is_ok_and(|d| from_wide(&d.DeviceName) == monitor.name))?)
    }
}

/// Dasselbe für eine eben aufgezählte Ausgabe.
pub fn white_of(output: &IDXGIOutput) -> Option<f32> {
    // SAFETY: reine Abfrage.
    let desc = unsafe { output.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok()? };
    (desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020).then(|| level(&from_wide(&desc.DeviceName)).unwrap_or(USUAL))
}

/// Behält einen Bildschirm während einer Aufnahme im Blick: HDR kann unterwegs an- und ausgehen (Spiele schalten es beim Start
/// ein), die Helligkeit gewöhnlicher Inhalte auch.
pub struct Watch {
    monitor: Monitor,
    /// Gilt nicht mehr (`IsCurrent`), sobald sich an den Bildschirmen etwas ändert. Danach zu fragen kostet nichts.
    factory: Option<IDXGIFactory1>,
    white: Option<f32>,
    looked: Instant,
}

impl Watch {
    pub fn new(monitor: &Monitor) -> Self {
        // SAFETY: reine COM-Aufzählung.
        let factory = unsafe { CreateDXGIFactory1() }.ok();
        Self { white: white(monitor), monitor: monitor.clone(), factory, looked: Instant::now() }
    }

    /// Siehe `white`, Stand der letzten Prüfung.
    pub fn white(&self) -> Option<f32> {
        self.white
    }

    /// Sieht nach, sobald Windows einen Umbau meldet, sonst einmal in der Sekunde. `true`: Der Wert hat sich geändert.
    pub fn changed(&mut self) -> bool {
        // SAFETY: reine Abfrage.
        let current = self.factory.as_ref().is_some_and(|f| unsafe { f.IsCurrent() }.as_bool());
        if current && self.looked.elapsed() < Duration::from_secs(1) {
            return false;
        }
        let before = self.white;
        let monitor = self.monitor.clone();
        *self = Self::new(&monitor);
        if before != self.white {
            log::info!("HDR auf {}: {before:?} → {:?}", monitor.name, self.white);
        }
        before != self.white
    }
}

/// In welchem Format Graphics Capture liefern soll: mit HDR lineares Licht, sonst 8 Bit.
pub fn pixel_format(white: Option<f32>) -> DirectXPixelFormat {
    if white.is_some() { DirectXPixelFormat::R16G16B16A16Float } else { DirectXPixelFormat::B8G8R8A8UIntNormalized }
}

fn level(name: &str) -> Option<f32> {
    let path = config_path(name)?;
    let mut info = DISPLAYCONFIG_SDR_WHITE_LEVEL {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
            size: size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
    let code = unsafe { DisplayConfigGetDeviceInfo(&mut info.header) };
    (code == 0 && info.SDRWhiteLevel > 0).then(|| info.SDRWhiteLevel as f32 / 1000.0)
}

/// Eintrag eines Bildschirms (`\\.\DISPLAY1`) in der Anzeigekonfiguration von Windows.
pub(super) fn config_path(name: &str) -> Option<DISPLAYCONFIG_PATH_INFO> {
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: Größen erst abfragen, dann passende Puffer übergeben.
    let list = unsafe {
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes).ok().ok()?;
        let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path_list.as_mut_ptr(), &mut modes, mode_list.as_mut_ptr(), None).ok().ok()?;
        path_list.truncate(paths as usize);
        path_list
    };
    list.into_iter().find(|path| {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: Der Kopf steht am Anfang und nennt die ganze Größe.
        unsafe { DisplayConfigGetDeviceInfo(&mut source.header) == 0 && from_wide(&source.viewGdiDeviceName) == name }
    })
}
