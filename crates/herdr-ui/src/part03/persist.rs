//! B7 UI-state persistence — port of the renderer-side half of
//! `settings-persistence@1`
//! (`docs/migration/contracts/settings-persistence.md`, issue #667).
//!
//! The TS store keeps three `localStorage` keys plus the appearance
//! mode from `src/lib/part04/theme.ts`; the Rust host keeps the same keys in
//! one JSON document under the profile-scoped config dir:
//!
//! - `herdr-t3:appearance` — `"system" | "light" | "dark" | "ghostty"`
//!   (issue #807 added the Ghostty sync mode; a foreign value still
//!   parses back to `System`, the same fallback an unknown value
//!   gets).
//! - `herdr-t3:settings:terminal` / `:general` / `:notifications` —
//!   the exact JSON shapes `settings.rs` already parses/serializes
//!   (`terminal_settings_json` etc.), so the on-disk values are
//!   byte-compatible with what the TS `set*Settings` writers produce.
//!
//! Contract rules honored:
//! - one typed store per section, one key each — no second source of
//!   truth;
//! - missing/corrupt JSON falls back per-field to defaults via
//!   `settings::parse_all` (never a crash, never a partial write
//!   presented as saved);
//! - profile-scoped dir: `HERDR_T3_CONFIG_DIR` overrides (tests/dev),
//!   otherwise the platform config location for `herdr-t3`;
//! - storage unavailable → `config_dir()` returns `None` and the view
//!   stays in-memory, exactly the TS private-mode posture.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::palette::AppearanceMode;
use crate::settings::{self, AppSettings};

/// The TS `localStorage` key for the appearance mode (`src/lib/part04/theme.ts`).
pub const APPEARANCE_KEY: &str = "herdr-t3:appearance";
/// The TS `localStorage` key for the sidebar open flag
/// (`src/components/ui/part03/sidebar.tsx` `storageKey`) — same `"true"`/
/// `"false"` string encoding the TS boolean helpers use.
pub const SIDEBAR_OPEN_KEY: &str = "herdr-t3:sidebar-open";
/// herdr-ui-owned key for the docked Plugins panel open flag (issue
/// #687). The TS `herdr-t3:right-panel:v1` store is per-workspace
/// multi-surface state with no GPUI analogue — the GPUI host has one
/// global panel, so it gets its own key rather than a shape the TS
/// reader would misparse.
pub const PLUGINS_PANEL_OPEN_KEY: &str = "herdr-t3:plugins-panel-open";
/// The TS `localStorage` key for the sidebar width
/// (`src/shell/part01/AppShell.tsx` `SIDEBAR_WIDTH_STORAGE_KEY`, issue
/// #749) — same key and the same `setLocalStorageNumber` string
/// encoding so the file stays interchangeable with the TS writer.
pub const SIDEBAR_WIDTH_KEY: &str = "herdr-t3:sidebar-width";
/// File name inside the profile config dir.
pub const STATE_FILE: &str = "ui-state.json";
/// Env override for the profile dir — tests and dev builds redirect
/// persistence without touching the real profile (the `userData`
/// `herdr-t3-dev` analogue).
pub const CONFIG_DIR_ENV: &str = "HERDR_T3_CONFIG_DIR";

/// Everything the GPUI host persists across restarts — the B7 scope of
/// this ticket. Machines/connections stay herdr-owned (`machine_*`
/// frames); drafts stay in-memory by design.
#[derive(Debug, Clone, PartialEq)]
pub struct UiState {
    pub appearance: AppearanceMode,
    pub settings: AppSettings,
    /// `herdr-t3:sidebar-open` — the sidebar's open flag.
    pub sidebar_open: bool,
    /// `herdr-t3:plugins-panel-open` — the docked Plugins panel's
    /// open flag (herdr-ui-owned key; see the constant's doc).
    pub plugins_panel_open: bool,
    /// `herdr-t3:sidebar-width` — the resizable sidebar's width in px
    /// (issue #749). `None` = key absent → the view's default width,
    /// matching the TS `readInitialSidebarWidth` fallback.
    pub sidebar_width: Option<f32>,
    /// `herdr-t3:sidebar:agents:<section>` booleans — the Agents
    /// shelf expansion flags (issue #211/#418, the TS `agentShelves`
    /// `setLocalStorageBoolean` store). Keyed by `AgentSection::as_str`;
    /// absent sections fall back to the per-section default
    /// (`model::agent_shelf_default_expanded`).
    pub agent_shelves: std::collections::HashMap<String, bool>,
    /// `herdr-t3:right-panel:v1` — the docked right-panel `byScope`
    /// document verbatim (issue #806, the TS `rightPanelStore`
    /// `persist()` shape). Stored as raw JSON so the codec stays in
    /// `right_panel.rs` next to the store it describes; a non-object
    /// value reads back as an empty panel map.
    pub right_panel: Value,
    /// `herdr-t3:right-panel-width` — the docked panel's width in px
    /// (issue #806). `None` = key absent → `right_panel::DEFAULT_WIDTH`,
    /// the `readStoredWidth` fallback.
    pub right_panel_width: Option<f32>,
    /// `herdr-t3:sidebar:agents:organize` — the #173 legacy
    /// settle/snooze map (`agentOrganizeStore.ts`), kept as the raw
    /// JSON object so the file stays interchangeable with the TS
    /// `localStorage` writer. The inbox migration (`inbox.rs`,
    /// issue #808) drains it per machine; entries are never applied
    /// to the UI directly — `rebuildup.inbox` is canonical
    /// (ADR-0011 §8).
    pub agent_organize: serde_json::Map<String, Value>,
    /// `herdr-t3:context-card:v1` — per-scope open flags
    /// (`contextCardStore.ts`, issue #390/#808). Only `true` entries
    /// persist, matching the TS `openByScope` writer.
    pub context_card_open: serde_json::Map<String, Value>,
    /// `herdr-t3:details-card:items` — the per-item visibility
    /// overrides (`detailsCardItems.ts`); only diffs from the
    /// defaults are stored.
    pub details_card_items: serde_json::Map<String, Value>,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            appearance: AppearanceMode::System,
            settings: AppSettings::default(),
            // Matches the view's mount defaults and the TS sidebar's
            // open-by-default posture.
            sidebar_open: true,
            plugins_panel_open: false,
            sidebar_width: None,
            agent_shelves: std::collections::HashMap::new(),
            right_panel: Value::Object(Map::new()),
            right_panel_width: None,
            agent_organize: serde_json::Map::new(),
            context_card_open: serde_json::Map::new(),
            details_card_items: serde_json::Map::new(),
        }
    }
}

impl UiState {
    /// Serialize to the flat key→value document — the same shape a
    /// `localStorage` dump would have, so the file stays readable and
    /// forward-compatible with the TS writers' JSON values.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert(
            APPEARANCE_KEY.to_string(),
            Value::String(self.appearance.as_storage().to_string()),
        );
        for (key, value) in [
            (settings::TERMINAL_KEY, settings::terminal_settings_json(&self.settings.terminal)),
            (settings::GENERAL_KEY, settings::general_settings_json(&self.settings.general)),
            (
                settings::NOTIFICATIONS_KEY,
                settings::notifications_settings_json(&self.settings.notifications),
            ),
        ] {
            map.insert(key.to_string(), value);
        }
        // Boolean flags keep the TS `setLocalStorageBoolean` encoding —
        // the bare "true"/"false" strings a localStorage dump would
        // carry.
        map.insert(
            SIDEBAR_OPEN_KEY.to_string(),
            bool_storage(self.sidebar_open),
        );
        map.insert(
            PLUGINS_PANEL_OPEN_KEY.to_string(),
            bool_storage(self.plugins_panel_open),
        );
        // `setLocalStorageNumber` encoding — `String(value)`, written
        // only once a width was actually chosen (absent = default).
        if let Some(width) = self.sidebar_width {
            map.insert(
                SIDEBAR_WIDTH_KEY.to_string(),
                Value::String(width.to_string()),
            );
        }
        // `setLocalStorageBoolean` keys — one per Agents section, the
        // same `herdr-t3:sidebar:agents:<section>` names the TS writer
        // uses, so the file stays interchangeable.
        for (section, expanded) in &self.agent_shelves {
            map.insert(
                format!("herdr-t3:sidebar:agents:{section}"),
                bool_storage(*expanded),
            );
        }
        // The right-panel store persists its `byScope` object under
        // the upstream key verbatim — same JSON the TS `persist()`
        // writes to localStorage.
        map.insert(
            crate::right_panel::STORAGE_KEY.to_string(),
            self.right_panel.clone(),
        );
        if let Some(width) = self.right_panel_width {
            map.insert(
                crate::right_panel::WIDTH_STORAGE_KEY.to_string(),
                Value::String(width.to_string()),
            );
        }
        // The legacy organize map round-trips verbatim — the TS
        // writer stores the whole record map under one key.
        if !self.agent_organize.is_empty() {
            map.insert(
                crate::inbox::LEGACY_ORGANIZE_KEY.to_string(),
                Value::Object(self.agent_organize.clone()),
            );
        }
        // The context-card open map and items overrides round-trip
        // verbatim — both TS writers store whole record maps.
        if !self.context_card_open.is_empty() {
            map.insert(
                crate::context_card::OPEN_STORAGE_KEY.to_string(),
                Value::Object(self.context_card_open.clone()),
            );
        }
        if !self.details_card_items.is_empty() {
            map.insert(
                crate::context_card::ITEMS_STORAGE_KEY.to_string(),
                Value::Object(self.details_card_items.clone()),
            );
        }
        Value::Object(map)
    }

    /// Tolerant load: non-object top level, missing keys and corrupt
    /// values all fall back per-field via `settings::parse_all` and
    /// `AppearanceMode::from_storage` — the contract's "reads tolerate
    /// missing/corrupt JSON by falling back to defaults" rule.
    /// Unknown keys in the file are ignored (the writer drops them on
    /// the next save, matching the contract's drop-on-rewrite posture).
    pub fn from_json(value: &Value) -> UiState {
        let map = value.as_object();
        let get = |key: &str| map.and_then(|m| m.get(key));
        UiState {
            appearance: get(APPEARANCE_KEY)
                .and_then(Value::as_str)
                .and_then(AppearanceMode::from_storage)
                .unwrap_or_default(),
            settings: settings::parse_all(
                get(settings::TERMINAL_KEY),
                get(settings::GENERAL_KEY),
                get(settings::NOTIFICATIONS_KEY),
            ),
            sidebar_open: get(SIDEBAR_OPEN_KEY)
                .and_then(bool_from_storage)
                .unwrap_or_else(|| UiState::default().sidebar_open),
            plugins_panel_open: get(PLUGINS_PANEL_OPEN_KEY)
                .and_then(bool_from_storage)
                .unwrap_or_else(|| UiState::default().plugins_panel_open),
            sidebar_width: get(SIDEBAR_WIDTH_KEY).and_then(number_from_storage),
            agent_shelves: state_projections::AGENT_SECTIONS
                .iter()
                .filter_map(|s| {
                    get(&format!("herdr-t3:sidebar:agents:{}", s.as_str()))
                        .and_then(bool_from_storage)
                        .map(|b| (s.as_str().to_string(), b))
                })
                .collect(),
            right_panel: get(crate::right_panel::STORAGE_KEY)
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new())),
            right_panel_width: get(crate::right_panel::WIDTH_STORAGE_KEY)
                .and_then(number_from_storage),
            agent_organize: get(crate::inbox::LEGACY_ORGANIZE_KEY)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            context_card_open: get(crate::context_card::OPEN_STORAGE_KEY)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            details_card_items: get(crate::context_card::ITEMS_STORAGE_KEY)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        }
    }
}

/// Tolerant number read for `setLocalStorageNumber` values — the TS
/// writer stores `String(value)` (a bare numeric string, not JSON);
/// a JSON number is accepted too for hand-edited files. Non-finite
/// and unparseable values → `None` → field default (the TS
/// `Number.isFinite` guard).
fn number_from_storage(v: &Value) -> Option<f32> {
    let n = match v {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (n.is_finite() && n > 0.0).then_some(n as f32)
}

/// `setLocalStorageBoolean` encoding — `"true"`/`"false"` strings.
fn bool_storage(v: bool) -> Value {
    Value::String(if v { "true" } else { "false" }.to_string())
}

/// Tolerant boolean read: accepts the TS string encoding plus a JSON
/// bool (hand-edited files); anything else → `None` → field default.
fn bool_from_storage(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s == "true" => Some(true),
        Value::String(s) if s == "false" => Some(false),
        _ => None,
    }
}

/// Platform config dir for the `herdr-t3` profile, or `None` when no
/// usable location exists (the contract's "storage unavailable →
/// in-memory defaults" case — the caller simply does not persist).
///
/// - `HERDR_T3_CONFIG_DIR` (non-empty) wins — tests/dev.
/// - macOS: `~/Library/Application Support/herdr-t3`
/// - Windows: `%APPDATA%\herdr-t3`, falling back to
///   `%LOCALAPPDATA%\herdr-t3` (Electron `userData` uses appData).
/// - other (incl. Linux dev hosts): `$XDG_CONFIG_HOME/herdr-t3` or
///   `~/.config/herdr-t3`.
pub fn config_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var(CONFIG_DIR_ENV) {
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
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            let xdg = PathBuf::from(xdg);
            if !xdg.as_os_str().is_empty() {
                return Some(xdg.join("herdr-t3"));
            }
        }
        Some(home.join(".config").join("herdr-t3"))
    }
}

/// `dir/ui-state.json`.
pub fn state_path(dir: &Path) -> PathBuf {
    dir.join(STATE_FILE)
}

/// Load persisted state from `path`. Missing file → defaults; unreadable
/// or corrupt JSON → defaults for every field (the per-key tolerance
/// lives in [`UiState::from_json`]). I/O errors other than NotFound are
/// treated the same way — the contract forbids crashing on storage
/// failure.
pub fn load(path: &Path) -> UiState {
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value) => UiState::from_json(&value),
            Err(_) => UiState::default(),
        },
        Err(_) => UiState::default(),
    }
}

/// Atomic-ish write: serialize, write `ui-state.json.tmp`, rename over
/// the target. A crash mid-write can at worst leave the tmp file — the
/// previous state stays intact, never a torn JSON.
pub fn save(path: &Path, state: &UiState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(&state.to_json())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_ts_key_shape() {
        let mut state = UiState { appearance: AppearanceMode::Dark, ..Default::default() };
        state.settings.terminal.font_size = 15.0;
        state.settings.general.confirm_close_workspace = true;
        state.sidebar_open = false;
        state.plugins_panel_open = true;
        let json = state.to_json();
        let obj = json.as_object().unwrap();
        assert_eq!(obj[APPEARANCE_KEY], Value::String("dark".into()));
        assert_eq!(obj[SIDEBAR_OPEN_KEY], Value::String("false".into()));
        assert_eq!(
            obj[PLUGINS_PANEL_OPEN_KEY],
            Value::String("true".into())
        );
        assert!(obj.contains_key(settings::TERMINAL_KEY));
        assert!(obj.contains_key(settings::GENERAL_KEY));
        assert!(obj.contains_key(settings::NOTIFICATIONS_KEY));
        let back = UiState::from_json(&json);
        assert_eq!(back, state);
    }

    #[test]
    fn layout_flags_tolerant_parse() {
        // TS string encoding round-trips; JSON bools and junk fall
        // back per-field to the mount defaults (sidebar open,
        // plugins panel closed).
        let v = serde_json::json!({
            SIDEBAR_OPEN_KEY: "false",
            PLUGINS_PANEL_OPEN_KEY: true,
        });
        let state = UiState::from_json(&v);
        assert!(!state.sidebar_open);
        assert!(state.plugins_panel_open);

        let v = serde_json::json!({
            SIDEBAR_OPEN_KEY: "bogus",
            PLUGINS_PANEL_OPEN_KEY: 42,
        });
        let state = UiState::from_json(&v);
        assert!(state.sidebar_open);
        assert!(!state.plugins_panel_open);

        // Missing keys → defaults.
        let state = UiState::from_json(&serde_json::json!({}));
        assert!(state.sidebar_open);
        assert!(!state.plugins_panel_open);
    }

    #[test]
    fn corrupt_and_missing_fall_back_to_defaults() {
        assert_eq!(UiState::from_json(&Value::Null), UiState::default());
        assert_eq!(UiState::from_json(&json_array()), UiState::default());
        // Corrupt section values → per-field defaults, not a crash.
        // `"ghostty"` is a real mode since issue #807 — use a genuinely
        // unknown spelling for the fallback case.
        let v = serde_json::json!({
            APPEARANCE_KEY: "sepia",
            settings::TERMINAL_KEY: {"fontSize": "bogus", "copyOnSelect": true},
            settings::GENERAL_KEY: "not-an-object",
        });
        let state = UiState::from_json(&v);
        assert_eq!(state.appearance, AppearanceMode::System);
        assert_eq!(state.settings.terminal.font_size, 13.0);
        assert!(state.settings.terminal.copy_on_select);
        assert!(!state.settings.general.confirm_close_workspace);
    }

    fn json_array() -> Value {
        Value::Array(vec![])
    }

    #[test]
    fn save_load_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("herdr-ui-persist-{}", std::process::id()));
        let path = state_path(&dir);
        let state = UiState { appearance: AppearanceMode::Light, ..Default::default() };
        save(&path, &state).unwrap();
        assert_eq!(load(&path), state);
        // Missing file → defaults.
        assert_eq!(load(&dir.join("nope.json")), UiState::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appearance_storage_vocab() {
        assert_eq!(AppearanceMode::System.as_storage(), "system");
        assert_eq!(AppearanceMode::Light.as_storage(), "light");
        assert_eq!(AppearanceMode::Dark.as_storage(), "dark");
        assert_eq!(AppearanceMode::Ghostty.as_storage(), "ghostty");
        assert_eq!(AppearanceMode::from_storage("dark"), Some(AppearanceMode::Dark));
        assert_eq!(
            AppearanceMode::from_storage("ghostty"),
            Some(AppearanceMode::Ghostty)
        );
        assert_eq!(AppearanceMode::from_storage("GHOSTTY"), None);
        assert_eq!(AppearanceMode::from_storage(""), None);
    }
}
