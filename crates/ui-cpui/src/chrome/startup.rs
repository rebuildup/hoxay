//! Startup timing probe for the CPUI product host (issue #1003, parent
//! #940; mirrors `herdr-ui/src/startup.rs`, issue #609).
//!
//! The spawn→operable contract (≤5 s, `docs/migration/gpui-policy.md`
//! §8) needs the same phase breakdown on the CPUI shell the GPUI host
//! emits: `app.init` at `run()` entry, `window.open` when the window is
//! requested, `view.firstFrame` on the first `App::ui` pass.
//!
//! Marks are always recorded in a small in-memory ring (tests and
//! diagnostics read them via [`marks`]/[`take_marks`]). Emission — one
//! JSON line per mark on stderr plus an append to
//! `<config>/logs/hoxay-cpui.log` — is on by default and disabled with
//! `HERDR_T3_STARTUP_DIAG=0`.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Bound on the in-memory mark ring — startup emits <10 marks; the cap
/// only guards a hypothetical caller marking in a loop.
const MARK_LIMIT: usize = 64;

/// Env override: `HERDR_T3_STARTUP_DIAG=0` (or `false`) silences
/// emission; any other value (including unset) keeps it on.
pub const STARTUP_DIAG_ENV: &str = "HERDR_T3_STARTUP_DIAG";

/// Log file name inside `<config>/logs/`.
const LOG_FILE: &str = "hoxay-cpui.log";

static EPOCH: OnceLock<Instant> = OnceLock::new();
static MARKS: OnceLock<Mutex<Vec<(String, u128)>>> = OnceLock::new();

fn marks_slot() -> &'static Mutex<Vec<(String, u128)>> {
    MARKS.get_or_init(|| Mutex::new(Vec::new()))
}

/// The startup epoch — process start as seen by the first `init()`
/// call in the product `main`. Lazily initialized so library/tests
/// callers that never call `init` still get a sane (first-use) epoch.
pub fn epoch() -> Instant {
    *EPOCH.get_or_init(Instant::now)
}

/// Anchor the epoch explicitly — called first thing in `main` so the
/// clock starts at the earliest point Rust code executes.
pub fn init() {
    let _ = EPOCH.set(Instant::now());
    // #1279: resolve user keybind overrides once and surface patch
    // warnings through the same stderr/profile-log channel.
    let _ = keybinds::effective();
    if !cfg!(test) && diag_enabled() {
        for warning in keybinds::effective_warnings() {
            let line = format!("keybinds: {warning}");
            eprintln!("{line}");
            append_log(&line);
        }
    }
}

/// Milliseconds since [`epoch`].
pub fn elapsed_ms() -> u128 {
    epoch().elapsed().as_millis()
}

/// Whether mark emission (stderr + log file) is enabled — unset or any
/// value other than `0`/`false` keeps the probe on.
pub fn diag_enabled() -> bool {
    diag_value_enabled(std::env::var(STARTUP_DIAG_ENV).ok().as_deref())
}

fn diag_value_enabled(value: Option<&str>) -> bool {
    match value {
        Some(v) => !(v == "0" || v.eq_ignore_ascii_case("false")),
        None => true,
    }
}

/// One `startup.<stage>` mark: record in the ring, then emit a JSON
/// line (`{"stage":"startup.<stage>","ms":N}`) to stderr and the
/// profile log when [`diag_enabled`]. Never fails, never blocks on
/// anything but a tiny append.
pub fn mark(stage: &str) {
    let ms = push_mark(stage);
    // Unit tests record marks but never emit — the profile log and
    // stderr belong to real runs only.
    if cfg!(test) || !diag_enabled() {
        return;
    }
    let line = format_line(stage, ms);
    eprintln!("{line}");
    append_log(&line);
}

fn push_mark(stage: &str) -> u128 {
    let ms = elapsed_ms();
    let mut marks = marks_slot().lock().unwrap();
    if marks.len() >= MARK_LIMIT {
        marks.remove(0);
    }
    marks.push((stage.to_string(), ms));
    ms
}

/// JSON record for one mark — pure for tests. Only the stage *name*
/// is sanitized: a `=value` suffix (e.g. `window.scale=1.5`) keeps its
/// dots — fractional DPI is exactly where they matter.
pub fn format_line(stage: &str, ms: u128) -> String {
    let (name, suffix) = stage.split_once('=').unwrap_or((stage, ""));
    let suffix = if suffix.is_empty() {
        String::new()
    } else {
        format!("={suffix}")
    };
    format!(
        "{{\"stage\":\"startup.{}{}\",\"ms\":{}}}",
        name.replace('.', "_"),
        suffix,
        ms
    )
}

/// Profile-scoped config dir — delegates to `keybinds::config_dir`,
/// the single resolver every Rust leg shares (#1279; this copy
/// previously ignored `XDG_CONFIG_HOME` on Linux). `pub(crate)` so
/// the forensics probe (issue #1005) resolves the same
/// `<config>/logs/` dump dir.
pub(crate) fn config_dir() -> Option<PathBuf> {
    keybinds::config_dir()
}

/// Append one record to `<config>/logs/hoxay-cpui.log`; best-effort —
/// an unwritable profile must never break startup.
fn append_log(line: &str) {
    let Some(dir) = config_dir() else {
        return;
    };
    let logs = dir.join("logs");
    if std::fs::create_dir_all(&logs).is_err() {
        return;
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(logs.join(LOG_FILE))
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Append one caller-shaped JSON record to `<config>/logs/hoxay-cpui.log`
/// (issue #1182 runtime identity). Same best-effort contract as
/// [`append_log`]: an unwritable profile never breaks the caller.
/// `record` must already be a complete JSON line (no trailing newline).
pub fn log_record(record: &str) {
    if cfg!(test) || !diag_enabled() {
        return;
    }
    append_log(record);
}

/// Window chrome used by the same product render as the shell observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CaptureWindow {
    pub platform: &'static str,
    pub mode: &'static str,
    pub sidebar_header_visible: bool,
}

/// The workspace and pane selection used by one shell render pass.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CaptureShell {
    pub machine: String,
    pub canvas: &'static str,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub focused_pane_id: Option<String>,
    pub visible_pane_ids: Vec<String>,
    pub zoomed: bool,
    pub sidebar_open: bool,
    #[serde(skip)] // Reported separately from the reviewed shell state.
    pub window: CaptureWindow,
    pub right_panel: &'static str,
    pub overlays: Vec<CaptureOverlay>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum CaptureOverlayKind {
    WorkspaceMenu,
    DeviceMenu,
    DeviceAddTooltip,
    AgentMenu,
    AgentHoverCard,
    CloseWorkspace,
    PaneActions,
    TabMenu,
    AddPanelSurface,
    PaneMenu,
    Rename,
    PaneMessage,
    PaneCopy,
    CommandPalette,
    KeyboardHelp,
}

/// Store identities and stack order, without labels, content or commands.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CaptureOverlay {
    pub kind: CaptureOverlayKind,
    pub machine_id: Option<String>,
    pub target_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tab_items: Vec<CaptureTabMenuItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_items: Option<[CaptureDeviceMenuItem; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_items: Option<[CaptureWorkspaceMenuItem; 5]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_items: Option<[CapturePaneMenuItem; 9]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PaneMenuAction {
    Focus,
    SplitRight,
    SplitDown,
    Zoom,
    Unzoom,
    Details,
    CopyOutput,
    EditScrollback,
    Clear,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CapturePaneMenuItem {
    pub action: PaneMenuAction,
    pub highlighted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum WorkspaceMenuAction {
    Focus,
    Rename,
    NewWorkspace,
    CopyId,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CaptureWorkspaceMenuItem {
    pub action: WorkspaceMenuAction,
    pub highlighted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum DeviceMenuAction {
    Connect,
    Disconnect,
    NewWorkspace,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CaptureDeviceMenuItem {
    pub action: DeviceMenuAction,
    pub highlighted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TabMenuAction {
    Focus,
    Rename,
    MoveLeft,
    MoveRight,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CaptureTabMenuItem {
    pub action: TabMenuAction,
    pub enabled: bool,
    pub highlighted: bool,
}

impl CaptureShell {
    pub(crate) fn overlay(
        &mut self,
        kind: CaptureOverlayKind,
        machine_id: Option<&str>,
        target_id: Option<&str>,
    ) {
        self.overlays.push(CaptureOverlay {
            kind,
            machine_id: machine_id.filter(|id| !id.is_empty()).map(str::to_owned),
            target_id: target_id.filter(|id| !id.is_empty()).map(str::to_owned),
            tab_items: Vec::new(),
            device_items: None,
            workspace_items: None,
            pane_items: None,
        });
    }

    pub(crate) fn tab_menu(&mut self, machine: &str, tab: &str, items: Vec<CaptureTabMenuItem>) {
        self.overlays.push(CaptureOverlay {
            kind: CaptureOverlayKind::TabMenu,
            machine_id: Some(machine.to_owned()),
            target_id: Some(tab.to_owned()),
            tab_items: items,
            device_items: None,
            workspace_items: None,
            pane_items: None,
        });
    }

    pub(crate) fn workspace_menu(
        &mut self,
        machine: &str,
        workspace: &str,
        items: [CaptureWorkspaceMenuItem; 5],
    ) {
        self.overlays.push(CaptureOverlay {
            kind: CaptureOverlayKind::WorkspaceMenu,
            machine_id: Some(machine.to_owned()),
            target_id: Some(workspace.to_owned()),
            tab_items: Vec::new(),
            device_items: None,
            workspace_items: Some(items),
            pane_items: None,
        });
    }

    pub(crate) fn pane_menu(&mut self, machine: &str, pane: &str, items: [CapturePaneMenuItem; 9]) {
        self.overlays.push(CaptureOverlay {
            kind: CaptureOverlayKind::PaneMenu,
            machine_id: Some(machine.to_owned()),
            target_id: Some(pane.to_owned()),
            tab_items: Vec::new(),
            device_items: None,
            workspace_items: None,
            pane_items: Some(items),
        });
    }

    pub(crate) fn device_menu(&mut self, machine: &str, items: [CaptureDeviceMenuItem; 2]) {
        self.overlays.push(CaptureOverlay {
            kind: CaptureOverlayKind::DeviceMenu,
            machine_id: Some(machine.to_owned()),
            target_id: None,
            tab_items: Vec::new(),
            device_items: Some(items),
            workspace_items: None,
            pane_items: None,
        });
    }
}

/// Opt-in frame evidence for the visual capture of this process.
pub(crate) struct CaptureFrame {
    id: String,
    last: Option<(bool, CaptureShell)>,
}

impl CaptureFrame {
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self { id: "a".repeat(32), last: None }
    }

    #[cfg(test)]
    pub(crate) fn last_shell(&self) -> Option<&CaptureShell> {
        self.last.as_ref().map(|(_, shell)| shell)
    }

    pub(crate) fn from_env() -> Option<Self> {
        let id = std::env::var("HOXAY_CPUI_CAPTURE_ID").ok()?;
        if id.len() != 32 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Some(Self {
            id,
            last: None,
        })
    }

    fn transition(&mut self, dark: bool, shell: CaptureShell) -> Option<serde_json::Value> {
        if self.last.as_ref().is_some_and(|(last_dark, last_shell)| {
            *last_dark == dark && *last_shell == shell
        }) {
            return None;
        }
        let record = serde_json::json!({
            "stage": "app.capture_frame",
            "captureId": self.id,
            "pid": std::process::id(),
            "commit": crate::identity::current()["commit"],
            "theme": if dark { "dark" } else { "light" },
            "shell": shell,
            "window": shell.window,
        });
        self.last = Some((dark, shell));
        Some(record)
    }

    pub(crate) fn observe(&mut self, dark: bool, shell: CaptureShell) {
        if let Some(record) = self.transition(dark, shell) {
            log_record(&record.to_string());
        }
    }
}

/// Snapshot of recorded `(stage, ms)` marks in emission order.
pub fn marks() -> Vec<(String, u128)> {
    marks_slot().lock().unwrap().clone()
}

/// Drain the recorded marks — test/diagnostic helper.
pub fn take_marks() -> Vec<(String, u128)> {
    std::mem::take(&mut *marks_slot().lock().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_frame_records_theme_and_shell_transitions() {
        let mut observation = CaptureFrame::for_test();
        let mut shell = CaptureShell {
            machine: "local".into(),
            canvas: "live",
            workspace_id: Some("w1".into()),
            tab_id: Some("t1".into()),
            focused_pane_id: Some("p1".into()),
            visible_pane_ids: vec!["p1".into()],
            zoomed: false,
            sidebar_open: true,
            window: CaptureWindow {
                platform: "macos",
                mode: "windowed",
                sidebar_header_visible: true,
            },
            right_panel: "closed",
            overlays: Vec::new(),
        };
        let initial = observation.transition(false, shell.clone()).unwrap();
        assert_eq!(initial["theme"], "light");
        assert_eq!(initial["window"]["mode"], "windowed");
        assert!(initial["shell"].get("window").is_none());
        assert!(observation.transition(false, shell.clone()).is_none());
        assert_eq!(observation.transition(true, shell.clone()).unwrap()["theme"], "dark");
        shell.window.mode = "fullscreen";
        shell.window.sidebar_header_visible = false;
        let fullscreen = observation.transition(true, shell.clone()).unwrap();
        assert_eq!(fullscreen["window"]["mode"], "fullscreen");
        assert_eq!(fullscreen["window"]["sidebarHeaderVisible"], false);
        shell.right_panel = "docked";
        assert_eq!(observation.transition(true, shell).unwrap()["shell"]["rightPanel"], "docked");
    }

    #[test]
    fn format_line_is_compact_json() {
        assert_eq!(
            format_line("view.firstFrame", 42),
            "{\"stage\":\"startup.view_firstFrame\",\"ms\":42}"
        );
    }

    #[test]
    fn diag_enabled_defaults_on() {
        assert!(diag_value_enabled(None));
        assert!(diag_value_enabled(Some("1")));
        assert!(!diag_value_enabled(Some("0")));
        assert!(!diag_value_enabled(Some("false")));
        assert!(!diag_value_enabled(Some("FALSE")));
    }

    #[test]
    fn marks_record_in_order() {
        take_marks();
        mark("app.init");
        mark("window.open");
        let marks = take_marks();
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].0, "app.init");
        assert_eq!(marks[1].0, "window.open");
        assert!(marks[1].1 >= marks[0].1);
    }
}
