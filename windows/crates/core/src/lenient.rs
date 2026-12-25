//! Einstellungen lesen, ohne wegen einer unlesbaren Stelle alle zu verlieren.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Liest `T` aus `raw`. Passt eine Stelle nicht (von Hand geändert, aus einer neueren Version), fällt nur sie weg, bei
/// Listen und Zuordnungen nur der betroffene Eintrag. Jedes Feld von `T` braucht dafür einen Standardwert
/// (`serde(default)`). Liefert auch die Namen der weggefallenen Stellen.
pub fn read<T: DeserializeOwned + Default>(raw: &Value) -> (T, Vec<String>) {
    let Value::Object(fields) = raw else { return (T::default(), vec!["(keine Zuordnung)".into()]) };
    let parse = |v: &Map<String, Value>| serde_json::from_value::<T>(Value::Object(v.clone())).ok();
    if let Some(value) = parse(fields) {
        return (value, vec![]);
    }
    let mut good = Map::new();
    let mut lost = vec![];
    for (name, value) in fields {
        good.insert(name.clone(), value.clone());
        if parse(&good).is_some() {
            continue;
        }
        // Als Ganzes passt das Feld nicht: Einträge einzeln versuchen.
        let entries: Vec<(String, Value)> = match value {
            Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            Value::Array(list) => list.iter().enumerate().map(|(i, v)| (i.to_string(), v.clone())).collect(),
            _ => vec![],
        };
        let whole = |kept: &[(String, Value)]| match value {
            Value::Array(_) => Value::Array(kept.iter().map(|(_, v)| v.clone()).collect()),
            _ => Value::Object(kept.iter().cloned().collect()),
        };
        good.insert(name.clone(), whole(&[]));
        if entries.is_empty() || parse(&good).is_none() {
            good.remove(name);
            lost.push(name.clone());
            continue;
        }
        let mut kept = vec![];
        for entry in entries {
            let label = format!("{name}.{}", entry.0);
            kept.push(entry);
            good.insert(name.clone(), whole(&kept));
            if parse(&good).is_none() {
                kept.pop();
                lost.push(label);
            }
        }
        good.insert(name.clone(), whole(&kept));
    }
    (parse(&good).unwrap_or_default(), lost)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::settings::{HotkeyAction, Settings};
    use crate::telemetry::TelemetryState;

    #[test]
    fn valid_settings_pass_unchanged() {
        let settings = Settings { gif_fps: 20, save_folder: "D:\\Bilder".into(), ..Settings::default() };
        let (read, lost) = read::<Settings>(&serde_json::to_value(&settings).unwrap());
        assert_eq!(read, settings);
        assert!(lost.is_empty());
    }

    #[test]
    fn one_bad_field_costs_only_itself() {
        let raw = json!({ "saveFolder": "D:\\Bilder", "gifFps": "zwanzig", "appearance": "bunt", "retentionDays": 7, "neuesFeld": { "a": 1 } });
        let (settings, mut lost) = read::<Settings>(&raw);
        lost.sort();
        assert_eq!(lost, ["appearance", "gifFps"]);
        assert_eq!((settings.save_folder.as_str(), settings.retention_days), ("D:\\Bilder", 7));
        assert_eq!(settings.gif_fps, Settings::default().gif_fps);
    }

    #[test]
    fn unknown_hotkeys_and_kinds_from_a_newer_version() {
        let mut raw = serde_json::to_value(Settings::default()).unwrap();
        let count = raw["hotkeys"].as_object().unwrap().len();
        assert!(count > 1);
        raw["hotkeys"]["captureHologram"] = raw["hotkeys"]["captureArea"].clone();
        raw["autoRedactKinds"].as_array_mut().unwrap().insert(0, json!("aura"));
        let (settings, mut lost) = read::<Settings>(&raw);
        lost.sort();
        assert_eq!(lost, ["autoRedactKinds.0", "hotkeys.captureHologram"]);
        assert_eq!(settings.hotkeys.len(), count);
        assert!(settings.hotkeys.contains_key(&HotkeyAction::CaptureArea));
        assert_eq!(settings.auto_redact_kinds, Settings::default().auto_redact_kinds);
    }

    #[test]
    fn telemetry_consent_survives_a_broken_counter() {
        let raw = json!({ "telemetryConsent": false, "telemetryCounts": { "app_launch": -3 }, "gifFps": 12 });
        let (state, lost) = read::<TelemetryState>(&raw);
        assert_eq!(state.telemetry_consent, Some(false));
        assert_eq!(lost, ["telemetryCounts.app_launch"]);
    }

    #[test]
    fn nonsense_gives_defaults() {
        assert_eq!(read::<Settings>(&json!([1, 2])).0, Settings::default());
        assert_eq!(read::<Settings>(&json!("text")).0, Settings::default());
    }
}
