//! Persisted key→value storage — the CPUI analogue of the renderer
//! `localStorage` the Electron shell uses (`src/lib/part02/localStorage.ts`).
//!
//! The TS writers keep the `herdr-t3:*` key names and JSON-value shapes
//! verbatim; this store persists the same flat key→JSON document to
//! `<config>/hoxay-cpui-ui-state.json` so values stay interchangeable
//! in shape (the file itself is CPUI-owned — Electron's localStorage
//! lives in its own profile and is never shared).
//!
//! Missing/unreadable file → empty store, matching `getLocalStorageJson`
//! returning `null`. Writes are best-effort: a failing profile must
//! never break the UI (same contract as the TS `setLocalStorageJson`
//! try/catch).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value};

/// File name inside the profile config dir (see `startup::config_dir`
/// rules — `HERDR_T3_CONFIG_DIR` wins).
const STATE_FILE: &str = "hoxay-cpui-ui-state.json";

/// A persisted string map. `get` mirrors `localStorage.getItem`
/// semantics for the JSON values the shell stores write.
#[derive(Debug, Default)]
pub struct LocalStorage {
    values: BTreeMap<String, Value>,
    path: Option<PathBuf>,
}

impl LocalStorage {
    /// Load `<config>/hoxay-cpui-ui-state.json`; missing or malformed
    /// content yields an empty store (never an error — storage
    /// unavailable must not break startup).
    pub fn load() -> Self {
        let path = config_dir().map(|d| d.join(STATE_FILE));
        let mut values = BTreeMap::new();
        if let Some(path) = &path {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) {
                    for (k, v) in map {
                        values.insert(k, v);
                    }
                }
            }
        }
        LocalStorage { values, path }
    }

    /// In-memory store for tests — no file backing.
    pub fn in_memory() -> Self {
        LocalStorage {
            values: BTreeMap::new(),
            path: None,
        }
    }

    /// `localStorage.getItem` + JSON parse — `None` when absent or not
    /// valid JSON (mirrors `getLocalStorageJson` returning `null`).
    pub fn get_json(&self, key: &str) -> Option<Value> {
        self.values.get(key).cloned()
    }

    /// `localStorage.setItem(key, JSON.stringify(value))`.
    pub fn set_json(&mut self, key: &str, value: Value) {
        self.values.insert(key.to_string(), value);
        self.persist();
    }

    /// `localStorage.removeItem`.
    pub fn remove(&mut self, key: &str) {
        self.values.remove(key);
        self.persist();
    }

    fn persist(&self) {
        let Some(path) = &self.path else { return };
        let Some(parent) = path.parent() else { return };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let mut map = Map::new();
        for (k, v) in &self.values {
            map.insert(k.clone(), v.clone());
        }
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(map)) {
            let _ = std::fs::write(path, text);
        }
    }
}

/// Same profile-dir resolution as `startup::config_dir` /
/// `herdr-ui::persist::config_dir`.
fn config_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("HERDR_T3_CONFIG_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)?;
    #[cfg(target_os = "macos")]
    {
        Some(home.join("Library").join("Application Support").join("herdr-t3"))
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Some(PathBuf::from(appdata).join("herdr-t3"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Some(PathBuf::from(local).join("herdr-t3"));
        }
        Some(home.join("AppData").join("Roaming").join("herdr-t3"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Some(home.join(".config").join("herdr-t3"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_roundtrip() {
        let mut s = LocalStorage::in_memory();
        assert_eq!(s.get_json("k"), None);
        s.set_json("k", serde_json::json!({"a": 1}));
        assert_eq!(s.get_json("k"), Some(serde_json::json!({"a": 1})));
        s.remove("k");
        assert_eq!(s.get_json("k"), None);
    }
}
