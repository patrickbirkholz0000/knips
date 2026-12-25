//! Start mit Windows. Maßgeblich ist, was bei Windows steht: der Eintrag unter `HKCU\…\Run` und daneben der Schalter, den
//! Task-Manager und Windows-Einstellungen dafür führen (`StartupApproved`).
//!
//! Bis 1.0.2 machte das ein Plugin. Es schaltete den Autostart bei jedem Start von Knips wieder ein, auch wenn ihn jemand im
//! Task-Manager abgeschaltet hatte, schrieb den Pfad ohne Anführungszeichen und trug Knips, einmal als Administrator gestartet,
//! für alle Benutzer ein (`HKLM`). Von dort ließ es sich ohne diese Rechte nicht mehr austragen.

use std::path::Path;

use anyhow::{bail, Context, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

use super::util::{from_wide, wide};
use crate::types::Autostart;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const APPROVED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");

/// Eintrag, mit dem ein Programm mit Windows startet.
pub struct Entry {
    name: Vec<u16>,
    exe: String,
}

impl Entry {
    pub fn new(name: &str, exe: &Path) -> Self {
        Self { name: wide(name), exe: exe.to_string_lossy().into_owned() }
    }

    /// Was bei Windows eingestellt ist.
    pub fn state(&self) -> Autostart {
        match [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find(|root| self.entered(*root)) {
            None => Autostart::Missing,
            Some(root) if self.switched_off(root) => Autostart::SwitchedOff,
            Some(_) => Autostart::On,
        }
    }

    /// Trägt das Programm für diesen Benutzer ein. Ist der Autostart bei Windows abgeschaltet, bleibt er aus.
    pub fn add(&self) -> Result<()> {
        let command = wide(&self.wanted());
        // SAFETY: Namen und Befehl enden mit 0, die Länge zählt Bytes einschließlich der 0.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, PCWSTR(self.name.as_ptr()), REG_SZ.0, Some(command.as_ptr() as *const _), (command.len() * 2) as u32) }
            .ok()
            .context("Autostart eintragen")
    }

    /// Einschalten, auch wenn er bei Windows abgeschaltet ist.
    pub fn enable(&self) -> Result<()> {
        self.add()?;
        self.delete(HKEY_CURRENT_USER, APPROVED).context("Autostart einschalten")
    }

    /// Austragen, samt dem Eintrag für alle Benutzer.
    pub fn remove(&self) -> Result<()> {
        self.delete(HKEY_CURRENT_USER, RUN).context("Autostart austragen")?;
        let _ = self.delete(HKEY_CURRENT_USER, APPROVED);
        if self.entered(HKEY_LOCAL_MACHINE) && !self.remove_for_everyone() {
            bail!("Knips ist hier für alle Benutzer eingetragen. Abschalten lässt sich das im Task-Manager unter „Autostart von Apps“.");
        }
        Ok(())
    }

    /// Bringt einen Eintrag früherer Fassungen in Ordnung: Pfad in Anführungszeichen, nur für diesen Benutzer.
    /// Ein- oder ausgeschaltet bleibt er, wie er war. Reichen die Rechte dafür nicht, bleibt der Eintrag für alle Benutzer, und
    /// der für diesen fällt weg: Beide zusammen starteten Knips bei jeder Anmeldung zweimal.
    pub fn repair(&self) -> Result<()> {
        let for_everyone = self.entered(HKEY_LOCAL_MACHINE);
        let on = for_everyone && !self.switched_off(HKEY_LOCAL_MACHINE);
        let moved = for_everyone && self.remove_for_everyone();
        if on && !moved {
            return self.delete(HKEY_CURRENT_USER, RUN).context("Doppelten Autostart austragen");
        }
        let add = match self.command(HKEY_CURRENT_USER) {
            Some(command) => command != self.wanted(),
            None => moved && on,
        };
        if add { self.add() } else { Ok(()) }
    }

    fn wanted(&self) -> String {
        format!("\"{}\"", self.exe)
    }

    /// Unter `HKLM` zählt nur ein Eintrag für genau dieses Programm: Auch andere Benutzer können Knips haben.
    fn entered(&self, root: HKEY) -> bool {
        self.command(root).is_some_and(|c| root == HKEY_CURRENT_USER || c.trim().trim_matches('"').eq_ignore_ascii_case(&self.exe))
    }

    /// Geht nur mit Administratorrechten.
    fn remove_for_everyone(&self) -> bool {
        let removed = self.delete(HKEY_LOCAL_MACHINE, RUN).is_ok();
        if removed {
            let _ = self.delete(HKEY_LOCAL_MACHINE, APPROVED);
        }
        removed
    }

    fn command(&self, root: HKEY) -> Option<String> {
        let mut buf = vec![0u16; 512];
        loop {
            let mut len = (buf.len() * 2) as u32;
            // SAFETY: Puffer und Länge (in Bytes) passen zusammen, der Name endet mit 0.
            let err = unsafe { RegGetValueW(root, RUN, PCWSTR(self.name.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)) };
            if err == ERROR_MORE_DATA && len as usize > buf.len() * 2 {
                buf.resize(len as usize / 2 + 1, 0);
                continue;
            }
            return err.is_ok().then(|| from_wide(&buf));
        }
    }

    /// Im Task-Manager oder in den Windows-Einstellungen abgeschaltet? Zwölf Bytes, das erste ist ungerade (3), wenn ja.
    fn switched_off(&self, root: HKEY) -> bool {
        let mut data = [0u8; 12];
        let mut len = data.len() as u32;
        // SAFETY: Puffer und Länge passen zusammen, der Name endet mit 0.
        let err = unsafe { RegGetValueW(root, APPROVED, PCWSTR(self.name.as_ptr()), RRF_RT_REG_BINARY, None, Some(data.as_mut_ptr() as *mut _), Some(&mut len)) };
        err.is_ok() && data[0] & 1 == 1
    }

    /// Löscht den Wert; dass es ihn nicht gibt, ist kein Fehler.
    fn delete(&self, root: HKEY, key: PCWSTR) -> windows::core::Result<()> {
        // SAFETY: Schlüssel und Name enden mit 0.
        let err = unsafe { RegDeleteKeyValueW(root, key, PCWSTR(self.name.as_ptr())) };
        if err == ERROR_FILE_NOT_FOUND { Ok(()) } else { err.ok() }
    }
}
