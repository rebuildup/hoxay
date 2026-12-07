//! Port of `src/lib/part04/settings.ts` parse/merge semantics (issue #939).
//!
//! The Web module is a typed localStorage-backed store; this port
//! covers the observable semantics — defaults, per-field validation
//! and clamps, strict-boolean fallbacks, bounded strings, and the
//! merge-then-reparse update path. Persistence (localStorage) and the
//! `useSyncExternalStore` listener fan-out are application-shell
//! concerns recorded as diffs; the CPUI consumer (#940) supplies its
//! own backing store.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/* ------------------------------- types -------------------------------- */

/// `TerminalSettings` — camelCase keys match the persisted JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSettings {
    /// CSS font-family list; "" resolves the --font-mono stack.
    pub font_family: String,
    pub font_size: f64,
    /// Cell height as a multiple of font_size; `None` measures the
    /// font's own line height.
    pub line_height: Option<f64>,
    pub scrollback_lines: i64,
    /// Copy a completed local selection to the OS clipboard.
    pub copy_on_select: bool,
    /// User-defined start/end regexes for the copy-report dialog's
    /// custom range candidate; validity is checked at match time.
    pub copy_start_pattern: String,
    pub copy_end_pattern: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneralSettings {
    /// Ask before closing a workspace that still has panes.
    pub confirm_close_workspace: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationPosition {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl NotificationPosition {
    pub const ALL: [NotificationPosition; 6] = [
        NotificationPosition::TopLeft,
        NotificationPosition::TopCenter,
        NotificationPosition::TopRight,
        NotificationPosition::BottomLeft,
        NotificationPosition::BottomCenter,
        NotificationPosition::BottomRight,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NotificationPosition::TopLeft => "top-left",
            NotificationPosition::TopCenter => "top-center",
            NotificationPosition::TopRight => "top-right",
            NotificationPosition::BottomLeft => "bottom-left",
            NotificationPosition::BottomCenter => "bottom-center",
            NotificationPosition::BottomRight => "bottom-right",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationsSettings {
    pub position: NotificationPosition,
}

/* ------------------------------ defaults ------------------------------ */

pub const TERMINAL_DEFAULTS: TerminalSettings = TerminalSettings {
    font_family: String::new(),
    font_size: 13.0,
    line_height: None,
    scrollback_lines: 10_000,
    copy_on_select: false,
    copy_start_pattern: String::new(),
    copy_end_pattern: String::new(),
};

pub const GENERAL_DEFAULTS: GeneralSettings = GeneralSettings {
    confirm_close_workspace: false,
};

pub const NOTIFICATIONS_DEFAULTS: NotificationsSettings = NotificationsSettings {
    position: NotificationPosition::TopRight,
};

/* --------------------------- JS semantics ----------------------------- */

/// `num(value, fallback, min, max)` — non-number or non-finite falls
/// back; numbers clamp into [min, max].
fn num(raw: &Map<String, Value>, key: &str, fallback: f64, min: f64, max: f64) -> f64 {
    match raw.get(key).and_then(Value::as_f64) {
        Some(v) if v.is_finite() => v.clamp(min, max),
        _ => fallback,
    }
}

/// `Math.round` — halves round toward +∞ (JS), not away from zero.
fn js_round(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// JS `String.prototype.slice(0, n)` on UTF-16 units; `chars().take(n)`
/// matches for BMP text and is the recorded approximation for astral
/// characters (settings strings are font names / regex sources).
fn js_slice(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn bounded_str(raw: &Map<String, Value>, key: &str, fallback: &str) -> String {
    match raw.get(key) {
        Some(Value::String(s)) => js_slice(s, 200),
        _ => fallback.to_string(),
    }
}

/* ------------------------------ parsers ------------------------------- */

/// `parseTerminalSettings`.
pub fn parse_terminal_settings(raw: &Map<String, Value>) -> TerminalSettings {
    TerminalSettings {
        font_family: bounded_str(raw, "fontFamily", &TERMINAL_DEFAULTS.font_family),
        font_size: num(raw, "fontSize", TERMINAL_DEFAULTS.font_size, 8.0, 32.0),
        // `null`/`undefined` → None (measure the font); anything else
        // goes through `num` with fallback `defaults.lineHeight ?? 1.2`.
        line_height: match raw.get("lineHeight") {
            None | Some(Value::Null) => None,
            _ => Some(num(
                raw,
                "lineHeight",
                TERMINAL_DEFAULTS.line_height.unwrap_or(1.2),
                0.8,
                2.5,
            )),
        },
        scrollback_lines: js_round(num(
            raw,
            "scrollbackLines",
            TERMINAL_DEFAULTS.scrollback_lines as f64,
            100.0,
            100_000.0,
        )) as i64,
        // strict boolean: anything but `true` falls back to OFF.
        copy_on_select: raw.get("copyOnSelect") == Some(&Value::Bool(true)),
        copy_start_pattern: bounded_str(
            raw,
            "copyStartPattern",
            &TERMINAL_DEFAULTS.copy_start_pattern,
        ),
        copy_end_pattern: bounded_str(raw, "copyEndPattern", &TERMINAL_DEFAULTS.copy_end_pattern),
    }
}

/// `parseGeneralSettings`.
pub fn parse_general_settings(raw: &Map<String, Value>) -> GeneralSettings {
    GeneralSettings {
        confirm_close_workspace: raw.get("confirmCloseWorkspace") == Some(&Value::Bool(true)),
    }
}

/// `parseNotificationsSettings`.
pub fn parse_notifications_settings(raw: &Map<String, Value>) -> NotificationsSettings {
    let position = match raw.get("position").and_then(Value::as_str) {
        Some(s) => NotificationPosition::ALL
            .into_iter()
            .find(|p| p.as_str() == s)
            .unwrap_or(NOTIFICATIONS_DEFAULTS.position),
        None => NOTIFICATIONS_DEFAULTS.position,
    };
    NotificationsSettings { position }
}

/* ------------------------------- store -------------------------------- */

/// In-memory equivalent of the Web module store: `set_*` merges a
/// patch over the current value (JSON-object semantics — every key in
/// the patch wins, there is no `undefined` in JSON) and re-parses, so
/// clamps and strict-boolean fallbacks apply on update exactly like
/// the Web path. Persistence and change listeners are the consumer's
/// job (see module docs).
#[derive(Debug, Clone)]
pub struct SettingsStore {
    pub terminal: TerminalSettings,
    pub general: GeneralSettings,
    pub notifications: NotificationsSettings,
}

impl Default for SettingsStore {
    fn default() -> Self {
        Self {
            terminal: TERMINAL_DEFAULTS.clone(),
            general: GENERAL_DEFAULTS.clone(),
            notifications: NOTIFICATIONS_DEFAULTS.clone(),
        }
    }
}

impl SettingsStore {
    /// `setTerminalSettings(patch)` — merge patch over current, re-parse.
    pub fn set_terminal(&mut self, patch: &Map<String, Value>) {
        let mut merged = serde_json::to_value(&self.terminal)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        for (k, v) in patch {
            merged.insert(k.clone(), v.clone());
        }
        self.terminal = parse_terminal_settings(&merged);
    }

    /// `setGeneralSettings(patch)` — the Web path spreads the patch
    /// without re-validation; this port re-parses so a malformed patch
    /// cannot store a non-bool (strictly safer, same result for valid
    /// patches).
    pub fn set_general(&mut self, patch: &Map<String, Value>) {
        let mut merged = serde_json::to_value(&self.general)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        for (k, v) in patch {
            merged.insert(k.clone(), v.clone());
        }
        self.general = parse_general_settings(&merged);
    }

    /// `setNotificationsSettings(patch)` — merge + re-parse.
    pub fn set_notifications(&mut self, patch: &Map<String, Value>) {
        let mut merged = serde_json::to_value(&self.notifications)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        for (k, v) in patch {
            merged.insert(k.clone(), v.clone());
        }
        self.notifications = parse_notifications_settings(&merged);
    }
}

/* ------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn terminal_defaults_on_empty() {
        assert_eq!(parse_terminal_settings(&Map::new()), TERMINAL_DEFAULTS);
    }

    #[test]
    fn terminal_clamps_and_fallbacks() {
        let s = parse_terminal_settings(&map(json!({
            "fontSize": 99.0,
            "scrollbackLines": 50.4,
            "lineHeight": "wide",
            "copyOnSelect": "yes",
            "fontFamily": "x".repeat(300),
        })));
        assert_eq!(s.font_size, 32.0);
        assert_eq!(s.scrollback_lines, 100); // clamp then round
        assert_eq!(s.line_height, Some(1.2)); // invalid → 1.2 fallback
        assert!(!s.copy_on_select); // strict bool
        assert_eq!(s.font_family.chars().count(), 200);
    }

    #[test]
    fn terminal_null_line_height_is_none() {
        let s = parse_terminal_settings(&map(json!({ "lineHeight": null })));
        assert_eq!(s.line_height, None);
        let s = parse_terminal_settings(&map(json!({ "lineHeight": 1.9 })));
        assert_eq!(s.line_height, Some(1.9));
    }

    #[test]
    fn notifications_position_vocabulary() {
        let s = parse_notifications_settings(&map(json!({ "position": "bottom-center" })));
        assert_eq!(s.position, NotificationPosition::BottomCenter);
        let s = parse_notifications_settings(&map(json!({ "position": "middle" })));
        assert_eq!(s.position, NotificationPosition::TopRight);
    }

    #[test]
    fn store_merge_reparses() {
        let mut store = SettingsStore::default();
        store.set_terminal(&map(json!({ "fontSize": 20.0 })));
        assert_eq!(store.terminal.font_size, 20.0);
        // Patch value exceeding the clamp is re-clamped on merge.
        store.set_terminal(&map(json!({ "fontSize": 99.0 })));
        assert_eq!(store.terminal.font_size, 32.0);
    }
}
