//! `config.json` beside the executable, same format and defaults as `config.py`.
//!
//! Values are read and written with dot paths (`"ui.language"`). The user
//! file is merged over the defaults, so new keys appear without losing the
//! user's choices; a corrupt file is kept as `config.json.bak` and replaced
//! by the defaults. Every `set` is persisted immediately and atomically.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Map, Value};

pub struct Config {
    path: PathBuf,
    data: Mutex<Value>,
}

/// The defaults, in the same key order as the Python version writes them.
pub fn defaults() -> Value {
    json!({
        "paths": {
            "models": "SteamWorkshopAppData/models"
        },
        "steam_profile": {
            "width": 638,
            "height": 354,
            "parts": 5
        },
        "artwork_showcase": {
            "main_width": 506,
            "side_width": 100,
            "height": 0
        },
        "ui": {
            "language": "ES",
            "is_anime": true,
            "scale": 100,
            "recent_files": [],
            // Last values of the step-2 colour sliders (restored on launch).
            "colors": {
                "contrast": 1.5,
                "saturation": 1.3,
                "vibrance": 0.0,
                "sharpness": 0.0,
                "temperature": 0.0
            }
        },
        // New-version notice (see updates.rs); "check": false turns it off.
        "updates": {
            "check": true,
            "last_check": 0,
            "latest": {}
        }
    })
}

/// Recursively merge `update` into `base`: objects merge, anything else overwrites.
fn deep_merge(base: &mut Value, update: Value) {
    match (base, update) {
        (Value::Object(base_map), Value::Object(update_map)) => {
            for (key, value) in update_map {
                match base_map.get_mut(&key) {
                    Some(existing) if existing.is_object() && value.is_object() => {
                        deep_merge(existing, value)
                    }
                    _ => {
                        base_map.insert(key, value);
                    }
                }
            }
        }
        (base, update) => *base = update,
    }
}

/// Serialise like Python's `json.dump(indent=4, ensure_ascii=False)`.
pub fn to_pretty_json(value: &Value, indent: &[u8]) -> String {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent);
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    serde::Serialize::serialize(value, &mut serializer).expect("JSON values always serialise");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

impl Config {
    /// Load `path` merged over the defaults (writing the defaults if it is missing or corrupt).
    pub fn load(path: &Path) -> Config {
        let mut config = defaults();
        let mut loaded = false;
        if path.exists() {
            let parsed = std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()))
                .and_then(|value| {
                    if value.is_object() {
                        Ok(value)
                    } else {
                        Err("no es un objeto JSON".to_string())
                    }
                });
            match parsed {
                Ok(user) => {
                    deep_merge(&mut config, user);
                    loaded = true;
                }
                Err(e) => {
                    log::warn!("config.json ilegible ({e}); se guarda copia y se regenera");
                    let _ = std::fs::rename(path, path.with_extension("json.bak"));
                }
            }
        }
        let config = Config {
            path: path.to_path_buf(),
            data: Mutex::new(config),
        };
        if !loaded {
            config.save();
        }
        config
    }

    /// Persist the current values atomically (`config.json.tmp` then rename).
    pub fn save(&self) {
        let text = to_pretty_json(&self.data.lock().unwrap(), b"    ");
        let tmp = self.path.with_extension("json.tmp");
        let result = (|| -> std::io::Result<()> {
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&tmp, text.as_bytes())?;
            std::fs::rename(&tmp, &self.path)
        })();
        if let Err(e) = result {
            log::warn!("No se pudo guardar config.json: {e}");
        }
    }

    /// Value at a dot path (`None` when any segment is missing).
    pub fn get(&self, key_path: &str) -> Option<Value> {
        let data = self.data.lock().unwrap();
        let mut value = &*data;
        for key in key_path.split('.') {
            value = value.as_object()?.get(key)?;
        }
        Some(value.clone())
    }

    pub fn get_i64(&self, key_path: &str, default: i64) -> i64 {
        match self.get(key_path) {
            Some(Value::Number(n)) => n
                .as_i64()
                .or_else(|| n.as_f64().map(|f| f as i64))
                .unwrap_or(default),
            Some(Value::String(s)) => s.trim().parse().unwrap_or(default),
            Some(Value::Bool(b)) => b as i64,
            _ => default,
        }
    }

    pub fn get_str(&self, key_path: &str, default: &str) -> String {
        match self.get(key_path) {
            Some(Value::String(s)) => s,
            Some(Value::Null) | None => default.to_string(),
            Some(other) => other.to_string(),
        }
    }

    pub fn get_bool(&self, key_path: &str, default: bool) -> bool {
        match self.get(key_path) {
            Some(Value::Bool(b)) => b,
            Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(default),
            _ => default,
        }
    }

    /// Set a value by dot path and persist immediately.
    pub fn set(&self, key_path: &str, value: Value) {
        {
            let mut data = self.data.lock().unwrap();
            let keys: Vec<&str> = key_path.split('.').collect();
            let mut node = &mut *data;
            for key in &keys[..keys.len() - 1] {
                if !node.is_object() {
                    *node = Value::Object(Map::new());
                }
                let map = node.as_object_mut().unwrap();
                let child = map
                    .entry(key.to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !child.is_object() {
                    *child = Value::Object(Map::new());
                }
                node = child;
            }
            if let Some(map) = node.as_object_mut() {
                map.insert(keys[keys.len() - 1].to_string(), value);
            }
        }
        self.save();
    }

    /// Snapshot of the whole configuration.
    pub fn snapshot(&self) -> Value {
        self.data.lock().unwrap().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_user_values_over_defaults_and_keeps_new_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"ui": {"language": "EN"}, "extra": 1}"#).unwrap();
        let config = Config::load(&path);
        assert_eq!(config.get_str("ui.language", ""), "EN");
        assert_eq!(config.get_i64("ui.scale", 0), 100);
        assert_eq!(config.get_i64("steam_profile.width", 0), 638);
        assert_eq!(config.get_i64("extra", 0), 1);
    }

    #[test]
    fn corrupt_file_is_kept_as_bak_and_regenerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, "{ not json").unwrap();
        let config = Config::load(&path);
        assert!(dir.path().join("config.json.bak").exists());
        assert_eq!(config.get_i64("artwork_showcase.main_width", 0), 506);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written, defaults());
    }

    #[test]
    fn set_persists_with_four_space_indent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let config = Config::load(&path);
        config.set("ui.steam_vanity", json!("ñandú"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\n    \"paths\": {"));
        assert!(
            text.contains("\"steam_vanity\": \"ñandú\""),
            "UTF-8 kept unescaped"
        );
        assert_eq!(Config::load(&path).get_str("ui.steam_vanity", ""), "ñandú");
    }
}
