//! Renderer settings model (issue #657) — port of `src/lib/prefs/settings.ts`
//! (`settings-persistence@1`, contract `docs/migration/contracts/
//! settings-persistence.md`).
//!
//! Three typed sections, one storage key each — the same keys the TS
//! store owns so a future B7 persistence layer can round-trip the same
//! JSON shapes:
//!
//! - `herdr-t3:settings:terminal` — fontFamily, fontSize, lineHeight,
//!   scrollbackLines, copyOnSelect, copyStartPattern, copyEndPattern.
//! - `herdr-t3:settings:general` — confirmCloseWorkspace.
//! - `herdr-t3:settings:notifications` — position.
//!
//! Parse semantics mirror the TS `parse*Settings` functions exactly:
//! missing/corrupt fields fall back per-field to defaults, numbers are
//! clamped to the TS ranges, `copyOnSelect` is a strict `=== true`
//! boolean, strings are length-bounded, and `lineHeight: null` means
//! "measure the font's own line height".
//!
//! Persistence: `persist.rs` (B7, `settings-persistence@1`) owns the
//! Rust-side schema and storage — it serializes these sections under
//! the same keys the TS store owns and reloads them tolerantly on
//! launch. Fixture/test mounts keep [`AppSettings`] in memory only;
//! nothing here writes to disk directly.

use serde_json::{Map, Value};

/* ------------------------------ storage keys --------------------------- */

pub const TERMINAL_KEY: &str = "herdr-t3:settings:terminal";
pub const GENERAL_KEY: &str = "herdr-t3:settings:general";
pub const NOTIFICATIONS_KEY: &str = "herdr-t3:settings:notifications";

/* ------------------------------- terminal ------------------------------ */

/// `TerminalSettings` — see `src/lib/prefs/settings.ts`.
#[derive(Debug, Clone, PartialEq)]
pub struct TerminalSettings {
    /// CSS font-family list; "" resolves the app monospace stack.
    pub font_family: String,
    pub font_size: f64,
    /// Cell height as a multiple of font_size; `None` measures the
    /// font's own line height (TS `null`).
    pub line_height: Option<f64>,
    pub scrollback_lines: u64,
    /// Copy a completed local selection to the OS clipboard
    /// (issue #440); applies to open panes live.
    pub copy_on_select: bool,
    /// User-defined start/end regexes for the copy-report dialog's
    /// custom range candidate (issue #429). Empty disables that side;
    /// an invalid pattern degrades to "no custom range" at match time.
    pub copy_start_pattern: String,
    pub copy_end_pattern: String,
}

pub const TERMINAL_DEFAULTS: TerminalSettings = TerminalSettings {
    font_family: String::new(),
    font_size: 13.0,
    line_height: None,
    scrollback_lines: 10_000,
    copy_on_select: false,
    copy_start_pattern: String::new(),
    copy_end_pattern: String::new(),
};

/// TS `num(value, fallback, min, max)` — finite numbers only, clamped.
fn num(value: Option<&Value>, fallback: f64, min: f64, max: f64) -> f64 {
    match value.and_then(Value::as_f64) {
        Some(v) if v.is_finite() => v.clamp(min, max),
        _ => fallback,
    }
}

/// `parseTerminalSettings` — field-by-field fallback, never a whole-
/// object rejection (corrupt JSON object → all defaults, matching the
/// TS `load` guard which rejects non-objects before parsing).
pub fn parse_terminal_settings(raw: &Map<String, Value>) -> TerminalSettings {
    let get = |k: &str| raw.get(k);
    let bounded_str = |k: &str| -> String {
        get(k)
            .and_then(Value::as_str)
            .map(|s| s.chars().take(200).collect())
            .unwrap_or_default()
    };
    // TS: `typeof raw["fontFamily"] === "string" ? slice(0,200) : default`
    let font_family = match get("fontFamily") {
        Some(Value::String(s)) => s.chars().take(200).collect(),
        _ => TERMINAL_DEFAULTS.font_family.clone(),
    };
    let line_height = match get("lineHeight") {
        None | Some(Value::Null) => None,
        other => Some(num(other, TERMINAL_DEFAULTS.line_height.unwrap_or(1.2), 0.8, 2.5)),
    };
    TerminalSettings {
        font_family,
        font_size: num(get("fontSize"), TERMINAL_DEFAULTS.font_size, 8.0, 32.0),
        line_height,
        scrollback_lines: num(get("scrollbackLines"), TERMINAL_DEFAULTS.scrollback_lines as f64, 100.0, 100_000.0)
            .round() as u64,
        // strict boolean: anything but `true` falls back to OFF
        copy_on_select: get("copyOnSelect").and_then(Value::as_bool) == Some(true),
        copy_start_pattern: bounded_str("copyStartPattern"),
        copy_end_pattern: bounded_str("copyEndPattern"),
    }
}

/// Serialize back to the storage shape (`save(key, value)` parity).
pub fn terminal_settings_json(t: &TerminalSettings) -> Value {
    serde_json::json!({
        "fontFamily": t.font_family,
        "fontSize": t.font_size,
        "lineHeight": t.line_height,
        "scrollbackLines": t.scrollback_lines,
        "copyOnSelect": t.copy_on_select,
        "copyStartPattern": t.copy_start_pattern,
        "copyEndPattern": t.copy_end_pattern,
    })
}

/* -------------------------------- general ------------------------------- */

/// `GeneralSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneralSettings {
    /// Ask before closing a workspace that still has panes.
    pub confirm_close_workspace: bool,
}

pub const GENERAL_DEFAULTS: GeneralSettings = GeneralSettings {
    confirm_close_workspace: false,
};

/// `parseGeneralSettings`.
pub fn parse_general_settings(raw: &Map<String, Value>) -> GeneralSettings {
    GeneralSettings {
        confirm_close_workspace: raw
            .get("confirmCloseWorkspace")
            .and_then(Value::as_bool)
            == Some(true),
    }
}

pub fn general_settings_json(g: &GeneralSettings) -> Value {
    serde_json::json!({ "confirmCloseWorkspace": g.confirm_close_workspace })
}

/* ---------------------------- notifications ---------------------------- */

/// `NotificationPosition` — the toast stack corner/edge
/// (`ToastPosition` vocabulary in `src/components/ui/feedback/toast.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotificationPosition {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl NotificationPosition {
    /// `NOTIFICATION_POSITIONS` order.
    pub const ALL: [NotificationPosition; 6] = [
        NotificationPosition::TopLeft,
        NotificationPosition::TopCenter,
        NotificationPosition::TopRight,
        NotificationPosition::BottomLeft,
        NotificationPosition::BottomCenter,
        NotificationPosition::BottomRight,
    ];

    /// Storage-string form (`"top-right"`).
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

    /// `POSITION_LABELS` in SettingsModal.tsx.
    pub fn label(self) -> &'static str {
        match self {
            NotificationPosition::TopLeft => "Top left",
            NotificationPosition::TopCenter => "Top center",
            NotificationPosition::TopRight => "Top right",
            NotificationPosition::BottomLeft => "Bottom left",
            NotificationPosition::BottomCenter => "Bottom center",
            NotificationPosition::BottomRight => "Bottom right",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == s)
    }
}

/// `NotificationsSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationsSettings {
    /// Screen corner/edge the notice toasts stack from; default
    /// top-right.
    pub position: NotificationPosition,
}

pub const NOTIFICATIONS_DEFAULTS: NotificationsSettings = NotificationsSettings {
    position: NotificationPosition::TopRight,
};

/// `parseNotificationsSettings` — unknown positions fall back to the
/// default.
pub fn parse_notifications_settings(raw: &Map<String, Value>) -> NotificationsSettings {
    NotificationsSettings {
        position: raw
            .get("position")
            .and_then(Value::as_str)
            .and_then(NotificationPosition::from_str)
            .unwrap_or(NOTIFICATIONS_DEFAULTS.position),
    }
}

pub fn notifications_settings_json(n: &NotificationsSettings) -> Value {
    serde_json::json!({ "position": n.position.as_str() })
}

/* --------------------------- settings surface -------------------------- */

/// `SECTIONS` in SettingsModal.tsx — the left nav order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsSection {
    General,
    Appearance,
    Connections,
    Terminal,
    Diagnostics,
    Integrations,
    About,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 7] = [
        SettingsSection::General,
        SettingsSection::Appearance,
        SettingsSection::Connections,
        SettingsSection::Terminal,
        SettingsSection::Diagnostics,
        SettingsSection::Integrations,
        SettingsSection::About,
    ];

    /// Section nav label.
    pub fn label(self) -> &'static str {
        match self {
            SettingsSection::General => "General",
            SettingsSection::Appearance => "Appearance",
            SettingsSection::Connections => "Connections",
            SettingsSection::Terminal => "Terminal",
            SettingsSection::Diagnostics => "Diagnostics",
            SettingsSection::Integrations => "Integrations",
            SettingsSection::About => "About",
        }
    }

    /// Nav-row icon — the `SECTIONS[].icon` lucide glyph upstream
    /// (issue #862): Settings2 / Palette / Server / Terminal / Wrench /
    /// Blocks / Info.
    pub fn icon(self) -> crate::icons::UiIcon {
        use crate::icons::UiIcon;
        match self {
            SettingsSection::General => UiIcon::Settings2,
            SettingsSection::Appearance => UiIcon::Palette,
            SettingsSection::Connections => UiIcon::Server,
            SettingsSection::Terminal => UiIcon::Terminal,
            SettingsSection::Diagnostics => UiIcon::Wrench,
            SettingsSection::Integrations => UiIcon::Blocks,
            SettingsSection::About => UiIcon::Info,
        }
    }
}

/* ------------------------- settings search (#753) ---------------------- */

/// One `SETTING_SEARCH` index row — the TS constant in
/// `src/shell/overlays/SettingsModal.tsx`, adapted to the rows the GPUI modal
/// actually renders. `anchor` keeps the TS `setting-*` vocabulary;
/// the GPUI host has no scroll-to-anchor, so a result click switches
/// `settings_section` — the `navigate(settingsHash)` half of the TS
/// `openSetting`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingSearchEntry {
    pub anchor: &'static str,
    pub label: &'static str,
    pub section: SettingsSection,
    pub terms: &'static str,
}

/// `SETTING_SEARCH` — every searchable row in the GPUI settings
/// modal. Anchors mirror the TS ids where the same row exists;
/// GPUI-only rows (Terminal engine in Diagnostics/About, Design
/// system) get their own entries, and TS-only rows (Ghostty-engine
/// WASM probe, motion-visibility gate, background image) are absent
/// because the GPUI surface does not render them.
pub const SETTING_SEARCH: &[SettingSearchEntry] = &[
    SettingSearchEntry {
        anchor: "setting-launch-at-login",
        label: "Launch at login",
        section: SettingsSection::General,
        terms: "startup boot open at login",
    },
    SettingSearchEntry {
        anchor: "setting-confirm-close",
        label: "Confirm before closing workspace",
        section: SettingsSection::General,
        terms: "close ask confirm panes",
    },
    SettingSearchEntry {
        anchor: "setting-notification-position",
        label: "Notification position",
        section: SettingsSection::General,
        terms: "toast notice corner position top right bottom left center",
    },
    SettingSearchEntry {
        anchor: "setting-theme-mode",
        label: "Theme",
        section: SettingsSection::Appearance,
        terms: "theme mode light dark system color scheme appearance",
    },
    SettingSearchEntry {
        anchor: "setting-ghostty-sync",
        label: "Ghostty theme sync",
        section: SettingsSection::Appearance,
        terms: "ghostty terminal colors palette sync",
    },
    SettingSearchEntry {
        anchor: "setting-add-machine",
        label: "Add machine",
        section: SettingsSection::Connections,
        terms: "ssh remote endpoint add machine",
    },
    SettingSearchEntry {
        anchor: "setting-font",
        label: "Font",
        section: SettingsSection::Terminal,
        terms: "family monospace typeface",
    },
    SettingSearchEntry {
        anchor: "setting-font-size",
        label: "Font size",
        section: SettingsSection::Terminal,
        terms: "px size terminal",
    },
    SettingSearchEntry {
        anchor: "setting-line-height",
        label: "Line height",
        section: SettingsSection::Terminal,
        terms: "spacing rows height",
    },
    SettingSearchEntry {
        anchor: "setting-scrollback",
        label: "Scrollback lines",
        section: SettingsSection::Terminal,
        terms: "history buffer scroll",
    },
    SettingSearchEntry {
        anchor: "setting-copy-on-select",
        label: "Copy on select",
        section: SettingsSection::Terminal,
        terms: "selection clipboard copy automatic",
    },
    SettingSearchEntry {
        anchor: "setting-bridge",
        label: "Bridge",
        section: SettingsSection::Diagnostics,
        terms: "rpc connection websocket status",
    },
    SettingSearchEntry {
        anchor: "setting-herdr",
        label: "Herdr",
        section: SettingsSection::Diagnostics,
        terms: "version protocol socket reachable",
    },
    SettingSearchEntry {
        anchor: "setting-engine",
        label: "Terminal engine",
        section: SettingsSection::Diagnostics,
        terms: "libghostty native engine terminal core",
    },
    SettingSearchEntry {
        anchor: "setting-app-version",
        label: "App version",
        section: SettingsSection::Diagnostics,
        terms: "build version commit",
    },
    SettingSearchEntry {
        anchor: "setting-integrations",
        label: "Integrations",
        section: SettingsSection::Integrations,
        terms: "agent cli install integrations pi claude codex",
    },
    SettingSearchEntry {
        anchor: "setting-about-app",
        label: "hoxay",
        section: SettingsSection::About,
        terms: "version about application",
    },
    SettingSearchEntry {
        anchor: "setting-design-system",
        label: "Design system",
        section: SettingsSection::About,
        terms: "t3 code ui primitives tokens",
    },
    SettingSearchEntry {
        anchor: "setting-terminal-engine",
        label: "Terminal engine",
        section: SettingsSection::About,
        terms: "ghostty libghostty-vt terminal",
    },
    SettingSearchEntry {
        anchor: "setting-license",
        label: "License",
        section: SettingsSection::About,
        terms: "mit license notices",
    },
];

/// `SETTING_SEARCH.filter(...)` — substring match (trimmed,
/// lowercased) against label, terms, and the entry's section nav
/// label, exactly like the TS predicate. A blank query yields no
/// rows — the TS `searching` gate lives in the caller.
pub fn setting_search_results(query: &str) -> Vec<&'static SettingSearchEntry> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    SETTING_SEARCH
        .iter()
        .filter(|r| {
            r.label.to_lowercase().contains(&needle)
                || r.terms.to_lowercase().contains(&needle)
                || r.section.label().to_lowercase().contains(&needle)
        })
        .collect()
}

/// `visibleSections` — nav sections whose label contains the needle;
/// a blank query keeps the full `SettingsSection::ALL` order.
pub fn settings_sections_matching(query: &str) -> Vec<SettingsSection> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return SettingsSection::ALL.to_vec();
    }
    SettingsSection::ALL
        .into_iter()
        .filter(|s| s.label().to_lowercase().contains(&needle))
        .collect()
}

/* ------------------------- agent integrations (#1284) ------------------- */

/// `IntegrationInfo` wire row from `integration.list` — target stays a
/// raw wire string (`IntegrationTarget` serde values like
/// `"antigravity_cli"`), state is `"not_installed" | "current" |
/// "outdated"`.
#[derive(Debug, Clone, PartialEq)]
pub struct IntegrationInfo {
    pub target: String,
    pub label: String,
    pub command: String,
    pub available: bool,
    pub state: String,
}

impl IntegrationInfo {
    /// Tolerant wire parse — a malformed row is skipped like the TS
    /// `result.integrations` trust (the RPC schema guarantees shape;
    /// this only guards truncated frames).
    pub fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            target: v.get("target")?.as_str()?.to_string(),
            label: v.get("label")?.as_str()?.to_string(),
            command: v.get("command")?.as_str()?.to_string(),
            available: v.get("available")?.as_bool()?,
            state: v.get("state")?.as_str()?.to_string(),
        })
    }

    /// `integration_needs_install` (`client/shell/settings.rs`):
    /// outdated, or available-but-not-installed.
    pub fn needs_install(&self) -> bool {
        self.state == "outdated" || (self.available && self.state == "not_installed")
    }
}

/// Free-text settings fields the modal edits through the key handler —
/// the DOM `<Input>` analogues. Only `FontFamily` is exposed by the
/// TS settings modal; the copy-report patterns live in PaneCopyDialog
/// (a different surface).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTextField {
    FontFamily,
}

/* ------------------------------ app store ------------------------------ */

/// The three settings sections as one in-memory store — the Rust
/// counterpart of the three module-level `let` bindings + listener
/// sets in `src/lib/prefs/settings.ts`. Listeners are not ported: the view
/// re-renders on `cx.notify()` anyway.
#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub terminal: TerminalSettings,
    pub general: GeneralSettings,
    pub notifications: NotificationsSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            terminal: TERMINAL_DEFAULTS.clone(),
            general: GENERAL_DEFAULTS.clone(),
            notifications: NOTIFICATIONS_DEFAULTS.clone(),
        }
    }
}

/// Load-time parse of the three storage values. Non-object JSON (or
/// absent values) yields the section defaults — the TS `load` guard
/// (`typeof value !== "object" || null || array` → defaults) applied
/// per key.
pub fn parse_all(
    terminal: Option<&Value>,
    general: Option<&Value>,
    notifications: Option<&Value>,
) -> AppSettings {
    let object = |v: Option<&Value>| -> Option<Map<String, Value>> {
        match v {
            Some(Value::Object(m)) => Some(m.clone()),
            _ => None,
        }
    };
    AppSettings {
        terminal: object(terminal)
            .map(|m| parse_terminal_settings(&m))
            .unwrap_or_else(|| TERMINAL_DEFAULTS.clone()),
        general: object(general)
            .map(|m| parse_general_settings(&m))
            .unwrap_or_else(|| GENERAL_DEFAULTS.clone()),
        notifications: object(notifications)
            .map(|m| parse_notifications_settings(&m))
            .unwrap_or_else(|| NOTIFICATIONS_DEFAULTS.clone()),
    }
}

impl AppSettings {
    /// `setTerminalSettings` parity: apply a patch then re-run the
    /// parse clamps so out-of-range edits normalize like the TS merge.
    pub fn set_terminal(&mut self, patch: TerminalSettings) {
        // The TS merge keeps unpatched fields; the Rust patch struct is
        // complete, so callers build it from the current value.
        self.terminal = parse_terminal_settings(&terminal_settings_object(&patch));
    }

    /// `setGeneralSettings` parity — strict-bool field, direct assign.
    pub fn set_general(&mut self, patch: GeneralSettings) {
        self.general = parse_general_settings(&general_settings_object(&patch));
    }

    /// `setNotificationsSettings` parity — unknown positions normalize
    /// back to the default inside the parser.
    pub fn set_notifications(&mut self, patch: NotificationsSettings) {
        self.notifications =
            parse_notifications_settings(&notifications_settings_object(&patch));
    }

    /// The settings modal's dirty check (`useMemo` in SettingsModal):
    /// any persisted section differing from defaults, or a non-system
    /// appearance mode. Appearance is compared by the caller — it lives
    /// on the view, not in `AppSettings`.
    pub fn differs_from_defaults(&self, appearance_is_system: bool) -> bool {
        self.terminal != TERMINAL_DEFAULTS
            || self.general != GENERAL_DEFAULTS
            || self.notifications != NOTIFICATIONS_DEFAULTS
            || !appearance_is_system
    }

    /// `restoreDefaults` — terminal + general reset; notifications and
    /// appearance are NOT reset by the TS button either (it only calls
    /// `setTerminalSettings(TERMINAL_DEFAULTS)` +
    /// `setGeneralSettings(GENERAL_DEFAULTS)` + `setAppearanceMode
    /// ("system")` — appearance handled by the caller).
    pub fn restore_defaults(&mut self) {
        self.terminal = TERMINAL_DEFAULTS.clone();
        self.general = GENERAL_DEFAULTS.clone();
    }
}

fn terminal_settings_object(t: &TerminalSettings) -> Map<String, Value> {
    match terminal_settings_json(t) {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

fn general_settings_object(g: &GeneralSettings) -> Map<String, Value> {
    match general_settings_json(g) {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

fn notifications_settings_object(n: &NotificationsSettings) -> Map<String, Value> {
    match notifications_settings_json(n) {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/* --------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => panic!("expected object"),
        }
    }

    #[test]
    fn terminal_defaults_when_empty() {
        let t = parse_terminal_settings(&Map::new());
        assert_eq!(t, TERMINAL_DEFAULTS);
    }

    #[test]
    fn terminal_clamps_and_floors() {
        let t = parse_terminal_settings(&map(json!({
            "fontSize": 999.0,
            "lineHeight": 0.1,
            "scrollbackLines": 5.0,
            "fontFamily": "x".repeat(300),
        })));
        assert_eq!(t.font_size, 32.0);
        assert_eq!(t.line_height, Some(0.8));
        assert_eq!(t.scrollback_lines, 100);
        assert_eq!(t.font_family.chars().count(), 200);
    }

    #[test]
    fn copy_on_select_strict_boolean() {
        assert!(!parse_terminal_settings(&map(json!({"copyOnSelect": "yes"}))).copy_on_select);
        assert!(parse_terminal_settings(&map(json!({"copyOnSelect": true}))).copy_on_select);
    }

    #[test]
    fn line_height_null_is_auto() {
        let t = parse_terminal_settings(&map(json!({"lineHeight": null})));
        assert_eq!(t.line_height, None);
        let t2 = parse_terminal_settings(&map(json!({"lineHeight": 1.5})));
        assert_eq!(t2.line_height, Some(1.5));
    }

    #[test]
    fn general_strict_bool() {
        assert!(!parse_general_settings(&map(json!({"confirmCloseWorkspace": 1}))).confirm_close_workspace);
        assert!(parse_general_settings(&map(json!({"confirmCloseWorkspace": true}))).confirm_close_workspace);
    }

    #[test]
    fn notification_position_vocab() {
        assert_eq!(
            parse_notifications_settings(&map(json!({"position": "bottom-center"}))).position,
            NotificationPosition::BottomCenter
        );
        assert_eq!(
            parse_notifications_settings(&map(json!({"position": "middle"}))).position,
            NotificationPosition::TopRight
        );
        assert_eq!(NotificationPosition::ALL.len(), 6);
    }

    #[test]
    fn parse_all_rejects_non_objects() {
        let s = parse_all(Some(&json!([1, 2])), Some(&json!("x")), None);
        assert_eq!(s, AppSettings::default());
    }

    #[test]
    fn set_terminal_reclamps() {
        let mut s = AppSettings::default();
        let mut t = s.terminal.clone();
        t.font_size = 500.0;
        s.set_terminal(t);
        assert_eq!(s.terminal.font_size, 32.0);
    }

    #[test]
    fn restore_defaults_keeps_notifications() {
        let mut s = AppSettings::default();
        s.notifications.position = NotificationPosition::BottomLeft;
        s.general.confirm_close_workspace = true;
        s.restore_defaults();
        assert_eq!(s.general, GENERAL_DEFAULTS);
        assert_eq!(s.terminal, TERMINAL_DEFAULTS);
        assert_eq!(s.notifications.position, NotificationPosition::BottomLeft);
    }

    #[test]
    fn settings_search_blank_query_is_inactive() {
        assert!(setting_search_results("").is_empty());
        assert!(setting_search_results("   ").is_empty());
        assert_eq!(
            settings_sections_matching(""),
            SettingsSection::ALL.to_vec()
        );
        assert_eq!(settings_sections_matching("  "), SettingsSection::ALL.to_vec());
    }

    #[test]
    fn settings_search_matches_label_terms_and_section() {
        // Label hits.
        let anchors: Vec<&str> = setting_search_results("font")
            .iter()
            .map(|e| e.anchor)
            .collect();
        assert!(anchors.contains(&"setting-font"));
        assert!(anchors.contains(&"setting-font-size"));
        assert!(!anchors.contains(&"setting-scrollback"));
        // Terms hit — "clipboard" only lives in copy-on-select terms.
        let anchors: Vec<&str> = setting_search_results("clipboard")
            .iter()
            .map(|e| e.anchor)
            .collect();
        assert_eq!(anchors, vec!["setting-copy-on-select"]);
        // Section-label hit — "about" surfaces every About row.
        let about = setting_search_results("ABOUT");
        assert!(!about.is_empty());
        assert!(about.iter().all(|e| e.section == SettingsSection::About));
        // Case-insensitive + trimmed.
        assert_eq!(
            setting_search_results("  ScRoLlBaCk ")
                .iter()
                .map(|e| e.anchor)
                .collect::<Vec<_>>(),
            vec!["setting-scrollback"]
        );
        assert!(setting_search_results("zzz-no-match").is_empty());
    }

    #[test]
    fn settings_sections_filter_by_nav_label() {
        assert_eq!(
            settings_sections_matching("term"),
            vec![SettingsSection::Terminal]
        );
        assert_eq!(
            settings_sections_matching("connect"),
            vec![SettingsSection::Connections]
        );
        assert_eq!(
            settings_sections_matching("integration"),
            vec![SettingsSection::Integrations]
        );
        assert!(settings_sections_matching("zzz").is_empty());
    }

    #[test]
    fn integration_info_wire_parse_and_needs_install() {
        let v = serde_json::json!({
            "target": "claude",
            "label": "Claude Code",
            "command": "claude",
            "available": true,
            "state": "outdated",
        });
        let info = IntegrationInfo::from_json(&v).unwrap();
        assert_eq!(info.target, "claude");
        assert!(info.needs_install());
        // current -> no install needed; not_installed+available -> needed;
        // not_installed+unavailable -> not actionable.
        for (available, state, expected) in [
            (true, "current", false),
            (true, "not_installed", true),
            (false, "not_installed", false),
        ] {
            let info = IntegrationInfo {
                target: "pi".into(),
                label: "Pi".into(),
                command: "pi".into(),
                available,
                state: state.into(),
            };
            assert_eq!(info.needs_install(), expected, "{available} {state}");
        }
        // Malformed rows are skipped, never fabricated.
        assert!(IntegrationInfo::from_json(&serde_json::json!({"target": 1})).is_none());
        // Search surfaces the Integrations row.
        let anchors: Vec<&str> = setting_search_results("integrations")
            .iter()
            .map(|e| e.anchor)
            .collect();
        assert_eq!(anchors, vec!["setting-integrations"]);
    }

    #[test]
    fn json_round_trip() {
        let t = TerminalSettings {
            font_family: "Menlo".into(),
            font_size: 14.5,
            line_height: Some(1.3),
            scrollback_lines: 5000,
            copy_on_select: true,
            copy_start_pattern: "a".into(),
            copy_end_pattern: String::new(),
        };
        let v = terminal_settings_json(&t);
        let m = v.as_object().unwrap();
        assert_eq!(parse_terminal_settings(m), t);
    }
}
