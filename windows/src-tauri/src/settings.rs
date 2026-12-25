//! Einstellungen laden, ändern, speichern (`AppSettings` in Settings.swift). Datei: `settings.json`.
//! In derselben Datei, aber getrennt von den Einstellungen der Oberfläche: der Zustand der
//! Nutzungsstatistik (Felder `telemetry…`, siehe `knips_core::telemetry::TelemetryState`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use knips_core::lenient;
use knips_core::settings::Settings;
use knips_core::telemetry::TelemetryState;
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use serde_json::Value;

use crate::paths;

pub struct SettingsStore {
    path: PathBuf,
    value: RwLock<Settings>,
    telemetry: RwLock<TelemetryState>,
    /// Hält Schreibvorgänge in Reihe (gleiche Zwischendatei).
    save_lock: Mutex<()>,
    /// Nur Selbsttests: Ablageordner statt `<Test>\ablage` (z. B. einer, den es nicht gibt).
    #[cfg(feature = "dev")]
    pub test_save_folder: Mutex<Option<PathBuf>>,
}

/// So liegt beides in `settings.json`.
#[derive(Serialize)]
struct File<'a> {
    #[serde(flatten)]
    settings: &'a Settings,
    #[serde(flatten)]
    telemetry: &'a TelemetryState,
}

impl SettingsStore {
    pub fn load() -> Self {
        let dir = paths::config_dir();
        paths::ensure(&dir);
        let path = dir.join("settings.json");
        let raw = read_raw(&path).unwrap_or_else(|| Value::Object(Default::default()));
        let (mut value, lost) = lenient::read::<Settings>(&raw);
        value.migrate_export_size(&raw);
        value.sanitize();
        let (mut telemetry, lost_telemetry) = lenient::read::<TelemetryState>(&raw);
        telemetry.sanitize();
        if !lost.is_empty() || !lost_telemetry.is_empty() {
            log::warn!("Einstellungen: nicht lesbar und auf Standard gesetzt: {}", [lost, lost_telemetry].concat().join(", "));
        }
        Self {
            path,
            value: RwLock::new(value),
            telemetry: RwLock::new(telemetry),
            save_lock: Mutex::new(()),
            #[cfg(feature = "dev")]
            test_save_folder: Mutex::new(None),
        }
    }

    pub fn get(&self) -> Settings {
        self.value.read().clone()
    }

    /// Ändern, bereinigen, speichern. Liefert den neuen Stand.
    pub fn update(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        let mut guard = self.value.write();
        change(&mut guard);
        guard.sanitize();
        let snapshot = guard.clone();
        drop(guard);
        self.persist();
        snapshot
    }

    /// Teiländerung aus der Oberfläche: nur Felder aus `allowed` (je Fenster, siehe `commands::set_settings`),
    /// geprüft von `Settings::patched` (Typen, Auswahlwerte, Bereiche, Pfadregeln); ein neuer Ablageordner
    /// muss außerdem als Ordner existieren. Fehler ändern nichts. Kürzel, interne Merker und die
    /// Nutzungsstatistik lassen sich so nie ändern.
    pub fn patch(&self, patch: &Value, allowed: &[&str]) -> std::result::Result<Settings, String> {
        let current = self.get();
        let next = current.patched(patch, allowed)?;
        if next.save_folder != current.save_folder {
            check_folder_exists(next.save_folder.trim())?;
        }
        // Unter der Sperre noch einmal auf den neuesten Stand anwenden (Kürzel könnten sich inzwischen
        // geändert haben) — nur die Felder aus `patch` ändern sich.
        Ok(self.update(|s| {
            if let Ok(next) = s.patched(patch, allowed) {
                *s = next;
            }
        }))
    }

    pub fn telemetry(&self) -> TelemetryState {
        self.telemetry.read().clone()
    }

    /// Zustand der Nutzungsstatistik ändern; gespeichert wird nur, wenn `change` `true` liefert.
    pub fn update_telemetry(&self, change: impl FnOnce(&mut TelemetryState) -> bool) -> bool {
        let mut guard = self.telemetry.write();
        let changed = change(&mut guard);
        drop(guard);
        if changed {
            self.persist();
        }
        changed
    }

    /// Wie `update_telemetry`, aber ohne zu speichern (der Aufrufer speichert gebündelt mit `persist`).
    pub fn update_telemetry_in_memory(&self, change: impl FnOnce(&mut TelemetryState) -> bool) -> bool {
        change(&mut self.telemetry.write())
    }

    pub fn persist(&self) {
        if let Err(err) = self.save() {
            log::error!("Einstellungen speichern fehlgeschlagen: {err}");
        }
    }

    fn save(&self) -> Result<(), String> {
        let _lock = self.save_lock.lock();
        // Stand erst unter der Sperre lesen — so schreibt der letzte Aufruf immer den neuesten.
        let settings = self.value.read().clone();
        let telemetry = self.telemetry.read().clone();
        let data = serde_json::to_vec_pretty(&File { settings: &settings, telemetry: &telemetry }).map_err(|err| err.to_string())?;
        crate::store::write_atomic(&self.path, &data)
    }

    /// Pfad von `settings.json` (Selbsttest).
    #[allow(dead_code)]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Aufgelöster Ablageordner (leer = Standard). Ein Eintrag, der die Pfadregeln nicht erfüllt (z. B. von
    /// Hand in `settings.json` geschrieben: Netzwerk- oder Gerätepfad), gilt als leer.
    pub fn save_folder(&self) -> PathBuf {
        #[cfg(feature = "dev")]
        if let Some(folder) = self.test_save_folder.lock().clone() {
            return folder;
        }
        if paths::test_root().is_some() {
            return paths::default_save_folder();
        }
        let s = self.value.read();
        let folder = s.save_folder.trim();
        if folder.is_empty() || check_folder_rules(folder).is_err() {
            paths::default_save_folder()
        } else {
            PathBuf::from(folder)
        }
    }
}

/// Inhalt von `settings.json`. `None`: Es gibt sie noch nicht, oder sie ist nicht lesbar (Stromausfall, von Hand
/// verschrieben). Eine unlesbare bleibt als `settings.defekt.json` liegen, statt beim nächsten Speichern zu verschwinden.
fn read_raw(path: &Path) -> Option<Value> {
    let mut tries = 0;
    let read = loop {
        match std::fs::read(path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            // Virenscanner und Sicherungen halten die Datei manchmal einen Moment fest.
            Err(_) if tries < 10 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            other => break other,
        }
    };
    // Ältere Editoren stellen beim Speichern eine Kennung (BOM) voran.
    let parsed = read
        .map_err(|err| err.to_string())
        .and_then(|data| serde_json::from_slice(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&data)).map_err(|err| err.to_string()));
    parsed
        .inspect_err(|err| {
            let aside = path.with_file_name("settings.defekt.json");
            log::error!("Einstellungen nicht lesbar ({err}), beiseitegelegt als {}", aside.display());
            if let Err(err) = std::fs::rename(path, &aside) {
                log::error!("Einstellungen nicht beiseitegelegt: {err}");
            }
        })
        .ok()
}

/// Pfadregeln für den Ablageordner: unter Windows `knips_core::settings::check_save_folder` (Laufwerkspfad,
/// kein UNC-/Gerätepfad), in der Attrappe nur „absolut“.
fn check_folder_rules(folder: &str) -> std::result::Result<(), String> {
    if cfg!(windows) {
        knips_core::settings::check_save_folder(folder)
    } else if folder.is_empty() || std::path::Path::new(folder).is_absolute() {
        Ok(())
    } else {
        Err("Dieser Ordner geht nicht als Ablage: nur vollständige Pfade.".into())
    }
}

/// Neuer Ablageordner aus der Oberfläche: Pfadregeln, und es muss ihn als Ordner geben (keine Datei).
fn check_folder_exists(folder: &str) -> std::result::Result<(), String> {
    check_folder_rules(folder)?;
    if folder.is_empty() {
        return Ok(());
    }
    match std::fs::metadata(folder) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err("Dieser Ordner geht nicht als Ablage: Das ist eine Datei, kein Ordner.".into()),
        Err(_) => Err("Dieser Ordner geht nicht als Ablage: Es gibt ihn nicht.".into()),
    }
}
