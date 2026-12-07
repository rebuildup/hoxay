//! Headless semantic host for the UI conformance harness (issue #915,
//! program #908).
//!
//! Mirrors `crates/ui-test-host` (the GPUI adapter's host) command-for-
//! command: same JSON-lines protocol, same fixture world, same observe
//! vocabulary. The GPUI host reaches state through rendered views and
//! simulated input; this host applies the same state transitions
//! directly. The conformance scenarios are semantic by design — they
//! assert `state.*`/`goto.*`/`dialog.*`/`terminal.*` values, never
//! pixels — so a state-level host is the honest CPUI stand-in until the
//! product surfaces are ported. CPUI pixel rendering of this world
//! arrives with the component-port tickets.
//!
//! Fault injection via `UI_INJECT_FAULT` mirrors the GPUI host:
//! `scroll-not-preserved` drops saved scroll offsets on workspace
//! select, `selection-lost` reports a null selected workspace.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};

use protocol_codec::{MachineInfo, SessionSnapshot};
use serde_json::{json, Map, Value};
use state_projections::{build_goto_rows, filter_goto_rows, GotoRow};

#[derive(Clone)]
struct Pane {
    id: String,
    scroll_max: i64,
}

#[derive(Clone)]
struct TabT {
    id: String,
    num: u32,
    label: String,
}

impl TabT {
    fn display_label(&self) -> String {
        // herdr labels tabs with their number ("1", "2", …) — the
        // product's `Tab N` fallback only fires for an empty label,
        // which the fixture never produces (issue #810).
        if self.label.is_empty() {
            self.num.to_string()
        } else {
            self.label.clone()
        }
    }
}

#[derive(Clone)]
struct WorkspaceT {
    id: String,
    panes: Vec<Pane>,
    tabs: Vec<TabT>,
    active_tab: usize,
    tab_seq: u32,
    pane_seq: u32,
    zoomed: bool,
}

#[derive(Clone)]
struct ContextMenu {
    /// "workspace" | "pane" | "tab"
    surface: String,
    id: String,
    items: Vec<String>,
}

#[derive(Clone, Default)]
struct GotoEntry {
    machine: MachineInfo,
    snapshot: SessionSnapshot,
    branch_index: std::collections::HashMap<String, String>,
}

#[derive(Clone)]
struct HostState {
    workspaces: Vec<WorkspaceT>,
    selected: usize,
    sidebar_open: bool,
    settings_open: bool,
    settings_section: String,
    appearance_mode: String,
    theme_resolved: String,
    scroll: BTreeMap<String, i64>,
    goto_open: bool,
    goto_query: String,
    goto_selected: usize,
    goto_entries: Vec<GotoEntry>,
    last_goto_jump: Option<Value>,
    focused_pane: Option<String>,
    primitives_open: bool,
    primitives_clicks: Vec<String>,
    primitives_disabled_clicks: u32,
    panel_open: bool,
    panel_active: Option<String>,
    panel_surfaces: Vec<String>,
    context_menu: Option<ContextMenu>,
    dialog: Option<String>,
    rename_draft: String,
    rename_kind: String,
    rename_target: String,
    renaming_tab: Option<String>,
    tab_rename_draft: String,
}

/// Which overlay owns keyboard/text input — the state-level stand-in
/// for GPUI's focused `FocusHandle`. Last-opened overlay wins, matching
/// `window.focus(&fh)` in the GPUI host.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    None,
    Goto,
    Menu,
    Dialog,
    TabRename,
}

pub struct Host {
    state: HostState,
    inject_fault: Option<String>,
    focus: Focus,
}

impl Host {
    pub fn new() -> Self {
        Self {
            state: fixture_state(None),
            inject_fault: std::env::var("UI_INJECT_FAULT").ok(),
            focus: Focus::None,
        }
    }

    fn goto_rows(&self) -> Vec<GotoRow> {
        let refs: Vec<(
            &MachineInfo,
            &SessionSnapshot,
            &std::collections::HashMap<String, String>,
        )> = self
            .state
            .goto_entries
            .iter()
            .map(|e| (&e.machine, &e.snapshot, &e.branch_index))
            .collect();
        let built = build_goto_rows(&refs);
        filter_goto_rows(&built, &self.state.goto_query)
    }

    /// Jump semantics from GotoDialog.jumpTo: selectWorkspace always;
    /// tab -> tab.focus, pane -> pane.focus.
    fn goto_jump(&mut self, row: &GotoRow) {
        if let Some(idx) = self
            .state
            .workspaces
            .iter()
            .position(|w| w.id == row.workspace_id)
        {
            self.state.selected = idx;
        }
        self.state.focused_pane = if row.kind == state_projections::GotoKind::Pane {
            row.pane_id.clone()
        } else {
            None
        };
        self.state.last_goto_jump = Some(json!({
            "id": row.id,
            "kind": row.kind.as_str(),
            "machine": row.machine,
            "workspaceId": row.workspace_id,
            "tabId": row.tab_id,
            "paneId": row.pane_id,
        }));
        self.state.goto_open = false;
        self.state.goto_selected = 0;
        self.focus = Focus::None;
        // The product dialog keeps its query across close/reopen
        // (GotoDialog stays mounted); mirror that — no reset here.
    }

    fn open_context_menu(&mut self, surface: &str, id: &str) -> Result<(), String> {
        let items: Vec<String> = match surface {
            "workspace" => CONTEXT_MENU_WORKSPACE
                .iter()
                .map(|s| s.to_string())
                .collect(),
            "pane" => {
                let zoomed = self
                    .state
                    .workspaces
                    .get(self.state.selected)
                    .map(|w| w.zoomed)
                    .unwrap_or(false);
                CONTEXT_MENU_PANE
                    .iter()
                    .map(|s| {
                        if *s == "Zoom" && zoomed {
                            "Unzoom".to_string()
                        } else {
                            s.to_string()
                        }
                    })
                    .collect()
            }
            "tab" => CONTEXT_MENU_TAB.iter().map(|s| s.to_string()).collect(),
            _ => return Err(format!("unknown context menu surface {surface}")),
        };
        self.state.context_menu = Some(ContextMenu {
            surface: surface.to_string(),
            id: id.to_string(),
            items,
        });
        self.focus = Focus::Menu;
        Ok(())
    }

    /// Activate a context-menu item by index — ported verbatim from the
    /// GPUI host's `activate_context_item`.
    fn activate_context_item(&mut self, index: usize) {
        let Some(menu) = self.state.context_menu.clone() else {
            return;
        };
        self.state.context_menu = None;
        self.focus = Focus::None;
        let label = menu.items.get(index).cloned().unwrap_or_default();
        match (menu.surface.as_str(), label.as_str()) {
            ("workspace", "Focus") => {
                if let Some(pos) = self.state.workspaces.iter().position(|w| w.id == menu.id) {
                    self.state.selected = pos;
                }
                self.state.settings_open = false;
            }
            ("pane", "Focus") => {
                self.state.focused_pane = Some(menu.id.clone());
            }
            ("workspace", "Rename…") => {
                self.state.dialog = Some("rename".to_string());
                self.state.rename_kind = "workspace".to_string();
                self.state.rename_target = menu.id.clone();
                self.state.rename_draft = menu.id.clone();
                self.focus = Focus::Dialog;
            }
            ("tab", "Focus tab") => {
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    if let Some(pos) = ws.tabs.iter().position(|t| t.id == menu.id) {
                        ws.active_tab = pos;
                    }
                }
            }
            ("tab", "Close tab") => {
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    if ws.tabs.len() > 1 {
                        if let Some(pos) = ws.tabs.iter().position(|t| t.id == menu.id) {
                            ws.tabs.remove(pos);
                            ws.active_tab = ws.active_tab.min(ws.tabs.len() - 1);
                        }
                    }
                }
            }
            ("tab", "Rename…") => {
                let draft = self
                    .state
                    .workspaces
                    .get(self.state.selected)
                    .and_then(|ws| ws.tabs.iter().find(|t| t.id == menu.id))
                    .map(|t| t.display_label())
                    .unwrap_or_default();
                self.state.renaming_tab = Some(menu.id.clone());
                self.state.tab_rename_draft = draft;
                self.focus = Focus::TabRename;
            }
            ("tab", "Move left") | ("tab", "Move right") => {
                let delta: isize = if label == "Move left" { -1 } else { 1 };
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    if let Some(pos) = ws.tabs.iter().position(|t| t.id == menu.id) {
                        let next = pos as isize + delta;
                        if next >= 0 && (next as usize) < ws.tabs.len() {
                            ws.tabs.swap(pos, next as usize);
                        }
                    }
                }
            }
            ("pane", "Split right") | ("pane", "Split down") => {
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    let num = ws.pane_seq;
                    ws.pane_seq += 1;
                    let id = format!("{}:p{num}", ws.id);
                    ws.panes.push(Pane {
                        id: id.clone(),
                        scroll_max: 0,
                    });
                    self.state.focused_pane = Some(id);
                }
            }
            ("pane", "Close pane") => {
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    if ws.panes.len() > 1 {
                        if let Some(pos) = ws.panes.iter().position(|p| p.id == menu.id) {
                            ws.panes.remove(pos);
                            if self.state.focused_pane.as_deref() == Some(menu.id.as_str()) {
                                self.state.focused_pane = ws.panes.first().map(|p| p.id.clone());
                            }
                        }
                    }
                }
            }
            ("pane", "Zoom") | ("pane", "Unzoom") => {
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    ws.zoomed = !ws.zoomed;
                }
            }
            ("pane", "Copy output…") => {
                self.state.dialog = Some("copy-output".to_string());
                self.focus = Focus::Dialog;
            }
            ("pane", "Details…") => {
                self.state.dialog = Some("pane-details".to_string());
                self.focus = Focus::Dialog;
            }
            _ => {}
        }
    }

    fn mounted_pane_ids(&self) -> Vec<String> {
        self.state
            .workspaces
            .get(self.state.selected)
            .map(|w| w.panes.iter().map(|p| p.id.clone()).collect())
            .unwrap_or_default()
    }

    fn scroll_of(&self, pane_id: &str) -> i64 {
        self.state.scroll.get(pane_id).copied().unwrap_or(0)
    }

    fn set_scroll(&mut self, pane_id: &str, rows: i64, max: i64) {
        self.state
            .scroll
            .insert(pane_id.to_string(), rows.clamp(0, max));
    }

    fn resolved_for(mode: &str) -> &'static str {
        match mode {
            "dark" => "dark",
            "light" => "light",
            _ => "light", // host has no OS appearance; system resolves light
        }
    }

    /// The conformance protocol. Returns the `value` for `observe`,
    /// `Ok(())`-equivalent `Value::Null` for act/setup/shutdown.
    pub fn handle(&mut self, req: &Value) -> Result<Value, String> {
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
        match cmd {
            "enumerate" => {
                let kind = req.get("kind").and_then(Value::as_str).unwrap_or("");
                let list: Vec<String> = match kind {
                    "workspace" => self
                        .state
                        .workspaces
                        .iter()
                        .filter(|_| self.state.sidebar_open)
                        .map(|w| w.id.clone())
                        .collect(),
                    "pane" => self.mounted_pane_ids(),
                    "tab" => self
                        .state
                        .workspaces
                        .get(self.state.selected)
                        .map(|w| w.tabs.iter().map(|t| t.id.clone()).collect())
                        .unwrap_or_default(),
                    "mode" => vec!["system".into(), "light".into(), "dark".into()],
                    "ui.button" => vec![
                        "primary".into(),
                        "secondary".into(),
                        "outline".into(),
                        "ghost".into(),
                        "destructive".into(),
                        "disabled".into(),
                    ],
                    "goto.row" => self.goto_rows().iter().map(|r| r.id.clone()).collect(),
                    "live.workspace" => Vec::new(),
                    _ => return Err(format!("unknown kind {kind}")),
                };
                Ok(json!(list))
            }
            "setup" => {
                let fixture = req.get("fixture").and_then(Value::as_str);
                if fixture == Some("live-herdr") {
                    return Err("live-herdr is not supported by the cpui host".into());
                }
                self.state = fixture_state(fixture);
                self.focus = Focus::None;
                Ok(Value::Null)
            }
            "act" => {
                let action = req.get("action").and_then(Value::as_str).unwrap_or("");
                let target = req.get("target").and_then(Value::as_str);
                let params = req.get("params").cloned().unwrap_or(json!({}));
                self.act(action, target, &params)?;
                Ok(Value::Null)
            }
            "observe" => {
                let assert = req.get("assert").and_then(Value::as_str).unwrap_or("");
                let params = req.get("params").cloned().unwrap_or(json!({}));
                self.observe(assert, &params)
            }
            "shutdown" => Ok(json!({"bye": true})),
            _ => Err(format!("unknown cmd {cmd}")),
        }
    }

    fn act(&mut self, action: &str, target: Option<&str>, params: &Value) -> Result<(), String> {
        // Bounds-gated helpers mirror the GPUI host's debug_bounds
        // lookup: an element that isn't rendered has no bounds and the
        // click fails.
        let param_str = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or("");
        match (action, target) {
            ("select", Some("workspace.item")) => {
                let id = param_str("id");
                if !self.state.sidebar_open {
                    return Err(format!("no bounds for workspace.item.{id}"));
                }
                let pos = self
                    .state
                    .workspaces
                    .iter()
                    .position(|w| w.id == id)
                    .ok_or_else(|| format!("no bounds for workspace.item.{id}"))?;
                self.state.selected = pos;
                self.state.settings_open = false;
                self.state.context_menu = None;
                self.focus = Focus::None;
                if self.inject_fault.as_deref() == Some("scroll-not-preserved") {
                    self.state.scroll.clear();
                }
                Ok(())
            }
            ("select", Some("theme.mode-tiles")) => {
                let mode = param_str("mode");
                if !(self.state.settings_open && self.state.settings_section == "appearance") {
                    return Err(format!("no bounds for theme.mode-tile.{mode}"));
                }
                if !["system", "light", "dark"].contains(&mode) {
                    return Err(format!("no bounds for theme.mode-tile.{mode}"));
                }
                self.state.appearance_mode = mode.to_string();
                self.state.theme_resolved = Self::resolved_for(mode).to_string();
                Ok(())
            }
            ("activate", Some("nav.sidebar-toggle")) => {
                self.state.sidebar_open = !self.state.sidebar_open;
                Ok(())
            }
            ("activate", Some("nav.settings")) => {
                self.state.settings_open = !self.state.settings_open;
                if !self.state.settings_open {
                    self.focus = Focus::None;
                }
                Ok(())
            }
            ("activate", Some("nav.goto")) => {
                self.state.goto_open = true;
                self.state.goto_selected = 0;
                self.focus = Focus::Goto;
                Ok(())
            }
            ("activate", Some("nav.settings-appearance")) => {
                if !self.state.settings_open {
                    return Err("no bounds for nav.settings-section.appearance".into());
                }
                self.state.settings_section = "appearance".into();
                Ok(())
            }
            ("activate", Some("nav.settings-section")) => {
                let section = param_str("section");
                if section.is_empty() {
                    return Err("nav.settings-section requires params.section".into());
                }
                if !self.state.settings_open {
                    return Err(format!("no bounds for nav.settings-section.{section}"));
                }
                self.state.settings_section = section.to_string();
                Ok(())
            }
            ("select", Some("goto.row")) => {
                let id = param_str("id");
                if !self.state.goto_open {
                    return Err(format!("no bounds for goto.row.{id}"));
                }
                let row = self
                    .goto_rows()
                    .into_iter()
                    .find(|r| r.id == id)
                    .ok_or_else(|| format!("no bounds for goto.row.{id}"))?;
                self.goto_jump(&row);
                Ok(())
            }
            ("type", Some("goto.input"))
            | ("type", Some("dialog.input"))
            | ("type", Some("tab.rename-input")) => {
                let text = param_str("text");
                // simulate_input inserts at the focused element — route
                // by which overlay holds focus, gated on the target's
                // surface being mounted (an unmounted input drops text).
                match self.focus {
                    Focus::Goto if self.state.goto_open => {
                        self.state.goto_query.push_str(text);
                        self.state.goto_selected = 0;
                    }
                    Focus::Dialog if self.state.dialog.as_deref() == Some("rename") => {
                        self.state.rename_draft.push_str(text)
                    }
                    Focus::TabRename if self.state.renaming_tab.is_some() => {
                        self.state.tab_rename_draft.push_str(text)
                    }
                    _ => {}
                }
                Ok(())
            }
            ("dismiss", Some("goto.dialog")) => {
                if self.state.goto_open {
                    self.state.goto_open = false;
                    self.state.goto_selected = 0;
                    self.focus = Focus::None;
                }
                Ok(())
            }
            ("dismiss", Some("contextmenu")) => {
                self.state.context_menu = None;
                if self.focus == Focus::Menu {
                    self.focus = Focus::None;
                }
                Ok(())
            }
            ("key", _) => {
                let key = param_str("key");
                self.key(key)
            }
            ("activate", Some("contextmenu.item")) => {
                let label = param_str("label");
                let idx = self
                    .state
                    .context_menu
                    .as_ref()
                    .and_then(|m| m.items.iter().position(|l| l == label));
                match idx {
                    Some(i) => {
                        self.activate_context_item(i);
                        Ok(())
                    }
                    None => Err(format!("no open context menu item \"{label}\"")),
                }
            }
            ("contextmenu", Some("workspace.item")) => {
                let id = param_str("id");
                if !self.state.sidebar_open || !self.state.workspaces.iter().any(|w| w.id == id) {
                    return Err(format!("no bounds for workspace.item.{id}"));
                }
                self.open_context_menu("workspace", id)
            }
            ("contextmenu", Some("terminal.pane")) => {
                let id = param_str("id");
                if !self.mounted_pane_ids().iter().any(|p| p == id) {
                    return Err(format!("no bounds for terminal.pane.{id}"));
                }
                self.open_context_menu("pane", id)
            }
            ("contextmenu", Some("tab.item")) => {
                let id = param_str("id");
                let exists = self
                    .state
                    .workspaces
                    .get(self.state.selected)
                    .map(|w| w.tabs.iter().any(|t| t.id == id))
                    .unwrap_or(false);
                if !exists {
                    return Err(format!("no bounds for tab.item.{id}"));
                }
                self.open_context_menu("tab", id)
            }
            ("activate", Some("tab.new")) => {
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    let num = ws.tab_seq;
                    ws.tab_seq += 1;
                    let id = format!("{}:t{num}", ws.id);
                    ws.tabs.push(TabT {
                        id,
                        num,
                        label: String::new(),
                    });
                    ws.active_tab = ws.tabs.len() - 1;
                }
                Ok(())
            }
            ("activate", Some("tab.item")) => {
                let id = param_str("id");
                let pos = self
                    .state
                    .workspaces
                    .get(self.state.selected)
                    .and_then(|w| w.tabs.iter().position(|t| t.id == id))
                    .ok_or_else(|| format!("no bounds for tab.label.{id}"))?;
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    ws.active_tab = pos;
                }
                Ok(())
            }
            ("activate", Some("tab.close")) => {
                let id = param_str("id");
                let pos = self
                    .state
                    .workspaces
                    .get(self.state.selected)
                    .and_then(|w| {
                        w.tabs
                            .iter()
                            .position(|t| t.id == id)
                            .map(|p| (p, w.tabs.len()))
                    })
                    .ok_or_else(|| format!("no bounds for tab.close.{id}"))?;
                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                    if pos.1 > 1 {
                        ws.tabs.remove(pos.0);
                        ws.active_tab = ws.active_tab.min(ws.tabs.len() - 1);
                    }
                }
                Ok(())
            }
            ("activate", Some("panel.surface")) => {
                let surface = param_str("surface");
                if surface.is_empty() {
                    return Err("panel.surface requires params.surface".into());
                }
                if !self.state.panel_surfaces.iter().any(|s| s == surface) {
                    self.state.panel_surfaces.push(surface.to_string());
                }
                self.state.panel_active = Some(surface.to_string());
                self.state.panel_open = true;
                Ok(())
            }
            ("activate", Some("panel.hide")) => {
                if !self.state.panel_open {
                    return Err("no bounds for panel.hide".into());
                }
                self.state.panel_open = false;
                Ok(())
            }
            ("activate", Some("panel.tab")) => {
                let surface = param_str("surface");
                if !(self.state.panel_open
                    && self.state.panel_surfaces.iter().any(|s| s == surface))
                {
                    return Err(format!("no bounds for panel.tab.{surface}"));
                }
                self.state.panel_active = Some(surface.to_string());
                Ok(())
            }
            ("activate", Some("ui.button")) => {
                let id = param_str("id");
                if !self.state.primitives_open {
                    return Err(format!("no bounds for ui.button.{id}"));
                }
                if id == "disabled" {
                    self.state.primitives_disabled_clicks += 1;
                } else {
                    self.state.primitives_clicks.push(id.to_string());
                }
                Ok(())
            }
            ("terminal.scroll", Some("terminal.pane")) => {
                let id = param_str("id");
                let rows = params.get("rows").and_then(Value::as_i64).unwrap_or(0);
                let mounted = self.mounted_pane_ids();
                if !mounted.iter().any(|p| p == id) {
                    return Err(format!("no bounds for terminal.pane.{id}"));
                }
                let max = self
                    .state
                    .workspaces
                    .get(self.state.selected)
                    .and_then(|w| w.panes.iter().find(|p| p.id == id))
                    .map(|p| p.scroll_max)
                    .unwrap_or(0);
                let cur = self.scroll_of(id);
                // Positive `rows` scrolls up into history — the GPUI
                // host's wheel handler does `cur - delta` with a
                // negative delta, i.e. offset grows by `rows`.
                self.set_scroll(id, cur + rows, max);
                Ok(())
            }
            _ => Err(format!("unsupported act {action} {target:?}")),
        }
    }

    /// Keyboard dispatch routed by focused overlay — mirrors the GPUI
    /// host's per-surface `on_key_down` handlers.
    fn key(&mut self, key: &str) -> Result<(), String> {
        match self.focus {
            Focus::Goto if self.state.goto_open => match key {
                "Escape" => {
                    self.state.goto_open = false;
                    self.state.goto_selected = 0;
                    self.focus = Focus::None;
                }
                "ArrowUp" | "ArrowDown" => {
                    let n = self.goto_rows().len();
                    if n > 0 {
                        let cur = self.state.goto_selected.min(n - 1);
                        self.state.goto_selected = if key == "ArrowUp" {
                            if cur == 0 {
                                n - 1
                            } else {
                                cur - 1
                            }
                        } else {
                            (cur + 1) % n
                        };
                    }
                }
                "Enter" => {
                    let rows = self.goto_rows();
                    let idx = self.state.goto_selected.min(rows.len().saturating_sub(1));
                    if let Some(row) = rows.get(idx) {
                        let row = row.clone();
                        self.goto_jump(&row);
                    }
                }
                "Backspace" => {
                    self.state.goto_query.pop();
                    self.state.goto_selected = 0;
                }
                _ => return Err(format!("unknown key {key}")),
            },
            Focus::Menu => {
                if key == "Escape" {
                    self.state.context_menu = None;
                    self.focus = Focus::None;
                }
            }
            Focus::Dialog => {
                if key == "Escape" {
                    self.state.dialog = None;
                    self.focus = Focus::None;
                } else if self.state.dialog.as_deref() == Some("rename") {
                    match key {
                        "Enter" => {
                            let draft = self.state.rename_draft.trim().to_string();
                            if self.state.rename_kind == "tab" && !draft.is_empty() {
                                if let Some(ws) = self.state.workspaces.get_mut(self.state.selected)
                                {
                                    if let Some(tab) = ws
                                        .tabs
                                        .iter_mut()
                                        .find(|t| t.id == self.state.rename_target)
                                    {
                                        tab.label = draft;
                                    }
                                }
                            }
                            self.state.dialog = None;
                            self.focus = Focus::None;
                        }
                        "Backspace" => {
                            self.state.rename_draft.pop();
                        }
                        _ => return Err(format!("unknown key {key}")),
                    }
                } else {
                    return Err(format!("unknown key {key}"));
                }
            }
            Focus::TabRename => {
                if self.state.renaming_tab.is_none() {
                    self.focus = Focus::None;
                    return Ok(());
                }
                match key {
                    "Escape" => {
                        self.state.renaming_tab = None;
                        self.focus = Focus::None;
                    }
                    "Enter" => {
                        let draft = self.state.tab_rename_draft.trim().to_string();
                        if !draft.is_empty() {
                            if let Some(ws) = self.state.workspaces.get_mut(self.state.selected) {
                                let tid = self.state.renaming_tab.clone().unwrap_or_default();
                                if let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == tid) {
                                    tab.label = draft;
                                }
                            }
                        }
                        self.state.renaming_tab = None;
                        self.focus = Focus::None;
                    }
                    "Backspace" => {
                        self.state.tab_rename_draft.pop();
                    }
                    _ => return Err(format!("unknown key {key}")),
                }
            }
            // Goto focus while the dialog is closed (defensive —
            // goto_open is always cleared with the focus) and no
            // focused overlay: keystrokes drop, like GPUI.
            _ => {}
        }
        Ok(())
    }

    fn observe(&self, assert: &str, params: &Value) -> Result<Value, String> {
        let state = &self.state;
        let fault = self.inject_fault.as_deref();
        match assert {
            "state.selected_workspace" => {
                let mut v = json!(state.workspaces.get(state.selected).map(|w| w.id.clone()));
                if fault == Some("selection-lost") {
                    v = Value::Null;
                }
                Ok(v)
            }
            "state.sidebar_open" => Ok(json!(state.sidebar_open)),
            "state.sidebar_visible" => {
                // The GPUI host checks debug_bounds of the first
                // workspace row; the row renders iff the sidebar is
                // open and a workspace exists.
                if !state.sidebar_open {
                    return Ok(json!(false));
                }
                let first = state.workspaces.first().map(|w| w.id.clone());
                Ok(json!(first.is_some()))
            }
            "state.appearance_mode" => Ok(json!(state.appearance_mode)),
            "state.theme_resolved" => Ok(json!(state.theme_resolved)),
            "state.settings_open" => Ok(json!(state.settings_open)),
            "dialog.section" => Ok(if state.settings_open {
                json!(state.settings_section.clone())
            } else {
                Value::Null
            }),
            "state.goto_open" => Ok(json!(state.goto_open)),
            "goto.query" => Ok(json!(state.goto_query)),
            "goto.rows" => Ok(json!(self
                .goto_rows()
                .iter()
                .map(|r| r.id.clone())
                .collect::<Vec<_>>())),
            "goto.row_count" => Ok(json!(self.goto_rows().len())),
            "state.goto_jump" => Ok(state.last_goto_jump.clone().unwrap_or(Value::Null)),
            "state.focused_pane" => Ok(state
                .focused_pane
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null)),
            "state.focused_target" => Ok(json!("none")),
            "state.right_panel_open" => Ok(json!(state.panel_open)),
            "state.right_panel_active" => Ok(state
                .panel_active
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null)),
            "state.right_panel_count" => Ok(json!(state.panel_surfaces.len())),
            "state.context_menu_open" => Ok(json!(state.context_menu.is_some())),
            "state.context_menu_items" => Ok(json!(state
                .context_menu
                .as_ref()
                .map(|m| m.items.clone())
                .unwrap_or_default())),
            "dialog.open" => Ok(json!(state.dialog.is_some())),
            "dialog.title" => Ok(json!(match state.dialog.as_deref() {
                Some("pane-details") => "Pane details",
                Some("copy-output") => "Copy pane output",
                Some("rename") if state.rename_kind == "tab" => "Rename tab",
                Some("rename") => "Rename workspace",
                Some(other) => other,
                None => "",
            })),
            "dialog.input" => Ok(json!(if state.dialog.as_deref() == Some("rename") {
                state.rename_draft.clone()
            } else {
                String::new()
            })),
            "state.tab_count" => Ok(json!(state
                .workspaces
                .get(state.selected)
                .map(|w| w.tabs.len())
                .unwrap_or(0))),
            "state.tab_labels" => Ok(json!(state
                .workspaces
                .get(state.selected)
                .map(|w| w.tabs.iter().map(|t| t.display_label()).collect::<Vec<_>>())
                .unwrap_or_default())),
            "state.tab_active" => Ok(json!(state
                .workspaces
                .get(state.selected)
                .and_then(|w| w.tabs.get(w.active_tab))
                .map(|t| t.display_label())
                .unwrap_or_default())),
            "state.tab_renaming" => Ok(json!(state.renaming_tab.is_some())),
            "state.tab_rename_draft" => Ok(json!(state.tab_rename_draft.clone())),
            "state.pane_count" => Ok(json!(self.mounted_pane_ids().len())),
            "state.pane_zoomed" => Ok(json!(state
                .workspaces
                .get(state.selected)
                .map(|w| w.zoomed)
                .unwrap_or(false))),
            "state.primitives_open" => Ok(json!(state.primitives_open)),
            "state.primitives_clicks" => Ok(json!(state.primitives_clicks)),
            "state.primitives_disabled_clicks" => Ok(json!(state.primitives_disabled_clicks)),
            "state.live.connected" => Ok(json!(false)),
            "state.live.updates" => Ok(json!(0)),
            "state.live.error" => Ok(Value::Null),
            "state.live.workspace_ids" => Ok(json!([])),
            "state.live.agent_count" => Ok(json!(0)),
            "state.live.workspace_vm" => Ok(Value::Null),
            "state.live.agents_vm" => Ok(json!(false)),
            "terminal.scroll_offset" => {
                let id = params.get("id").and_then(Value::as_str).unwrap_or("");
                let mounted = self.mounted_pane_ids();
                if mounted.iter().any(|p| p == id) {
                    Ok(json!(state.scroll.get(id).copied().unwrap_or(0)))
                } else {
                    Ok(Value::Null)
                }
            }
            "terminal.surface" => Ok(json!({"mounted": false})),
            "terminal.events" => Ok(json!([])),
            _ => Err(format!("unknown assert {assert}")),
        }
    }
}

impl Default for Host {
    fn default() -> Self {
        Self::new()
    }
}

/* ------------------------------ fixtures ------------------------------- */

fn fixture_state(fixture: Option<&str>) -> HostState {
    let mut state = HostState {
        workspaces: vec![WorkspaceT {
            id: "ws-main".into(),
            panes: vec![Pane {
                id: "pane-main".into(),
                scroll_max: 0,
            }],
            tabs: vec![TabT {
                id: "ws-main:t1".into(),
                num: 1,
                label: String::new(),
            }],
            active_tab: 0,
            tab_seq: 2,
            pane_seq: 2,
            zoomed: false,
        }],
        selected: 0,
        sidebar_open: true,
        settings_open: false,
        settings_section: "general".into(),
        appearance_mode: "system".into(),
        theme_resolved: "light".into(),
        scroll: BTreeMap::new(),
        goto_open: false,
        goto_query: String::new(),
        goto_selected: 0,
        goto_entries: Vec::new(),
        last_goto_jump: None,
        focused_pane: None,
        primitives_open: false,
        primitives_clicks: Vec::new(),
        primitives_disabled_clicks: 0,
        panel_open: false,
        panel_active: None,
        panel_surfaces: Vec::new(),
        context_menu: None,
        dialog: None,
        rename_draft: String::new(),
        rename_kind: "workspace".to_string(),
        rename_target: String::new(),
        renaming_tab: None,
        tab_rename_draft: String::new(),
    };
    match fixture {
        Some("single-workspace") | Some("default-settings") | None => {}
        Some("ui-primitives") => {
            state.primitives_open = true;
        }
        Some("goto-picker") => {
            state.workspaces = vec![
                WorkspaceT {
                    id: "w1".into(),
                    panes: vec![Pane {
                        id: "w1:p1".into(),
                        scroll_max: 0,
                    }],
                    tabs: vec![TabT {
                        id: "w1:t1".into(),
                        num: 1,
                        label: String::new(),
                    }],
                    active_tab: 0,
                    tab_seq: 2,
                    pane_seq: 2,
                    zoomed: false,
                },
                WorkspaceT {
                    id: "w2".into(),
                    panes: vec![Pane {
                        id: "w2:p1".into(),
                        scroll_max: 0,
                    }],
                    tabs: vec![TabT {
                        id: "w2:t1".into(),
                        num: 1,
                        label: String::new(),
                    }],
                    active_tab: 0,
                    tab_seq: 2,
                    pane_seq: 2,
                    zoomed: false,
                },
            ];
            state.goto_entries = goto_fixture_entries();
        }
        Some("two-workspaces-with-scrollback") => {
            state.workspaces = vec![
                WorkspaceT {
                    id: "ws-alpha".into(),
                    panes: vec![Pane {
                        id: "pane-a1".into(),
                        scroll_max: 200,
                    }],
                    tabs: vec![TabT {
                        id: "ws-alpha:t1".into(),
                        num: 1,
                        label: String::new(),
                    }],
                    active_tab: 0,
                    tab_seq: 2,
                    pane_seq: 2,
                    zoomed: false,
                },
                WorkspaceT {
                    id: "ws-beta".into(),
                    panes: vec![Pane {
                        id: "pane-b1".into(),
                        scroll_max: 200,
                    }],
                    tabs: vec![TabT {
                        id: "ws-beta:t1".into(),
                        num: 1,
                        label: String::new(),
                    }],
                    active_tab: 0,
                    tab_seq: 2,
                    pane_seq: 2,
                    zoomed: false,
                },
            ];
        }
        Some(other) => panic!("unknown fixture {other}"),
    }
    state
}

/// Goto-picker fixture — mirrors the Electron conformance seed and the
/// GPUI host: one local machine, workspaces ui-a/ui-b, one tab and one
/// agent-less pane each, so row counts and query outcomes line up
/// across adapters.
fn goto_fixture_entries() -> Vec<GotoEntry> {
    let ws = |id: &str, label: &str, focused: bool| {
        json!({
            "workspace_id": id, "label": label, "number": 1,
            "agent_status": "unknown", "focused": focused,
            "pane_count": 1, "tab_count": 1, "active_tab_id": format!("{id}:t1"),
            "worktree": null
        })
    };
    let tab = |id: &str, focused: bool| {
        json!({
            "tab_id": format!("{id}:t1"), "workspace_id": id, "label": "",
            "number": 1, "agent_status": "unknown", "focused": focused,
            "pane_count": 1
        })
    };
    let pane = |id: &str, focused: bool| {
        json!({
            "pane_id": format!("{id}:p1"), "tab_id": format!("{id}:t1"),
            "workspace_id": id, "agent_status": "unknown", "focused": focused,
            "revision": 1, "terminal_id": format!("term-{id}")
        })
    };
    let snapshot = json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [ws("w1", "ui-a", true), ws("w2", "ui-b", false)],
        "tabs": [tab("w1", true), tab("w2", false)],
        "panes": [pane("w1", true), pane("w2", false)],
        "agents": [],
        "layouts": []
    });
    vec![GotoEntry {
        machine: serde_json::from_value(json!({
            "id": "local", "label": "This Mac", "kind": "local",
            "enabled": true, "status": "online"
        }))
        .expect("fixture machine"),
        snapshot: protocol_codec::parse_session_snapshot(&snapshot).expect("fixture snapshot"),
        branch_index: std::collections::HashMap::new(),
    }]
}

/* ------------------------------ command loop ---------------------------- */

const CONTEXT_MENU_WORKSPACE: &[&str] = &[
    "Focus",
    "Rename…",
    "New workspace here",
    "Copy workspace ID",
    "Close",
];
const CONTEXT_MENU_PANE: &[&str] = &[
    "Focus",
    "Split right",
    "Split down",
    "Zoom",
    "Details…",
    "Copy output…",
    "Close pane",
];
const CONTEXT_MENU_TAB: &[&str] = &[
    "Focus tab",
    "Rename…",
    "Move left",
    "Move right",
    "Close tab",
];

fn reply(id: u64, ok: bool, value: Value, error: Option<String>) -> String {
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("ok".into(), json!(ok));
    if ok {
        m.insert("value".into(), value);
    } else {
        m.insert(
            "error".into(),
            json!(error.unwrap_or_else(|| "error".into())),
        );
    }
    Value::Object(m).to_string()
}

/// stdin/stdout JSON-lines loop — same wire protocol as ui-test-host.
pub fn run() {
    let stdin = std::io::stdin();
    let mut host = Host::new();
    let mut next_id = 1u64;
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let id = serde_json::from_str::<Value>(trimmed)
            .ok()
            .and_then(|v| v.get("id").and_then(Value::as_u64))
            .unwrap_or(next_id);
        next_id = next_id.max(id + 1);
        let out = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => match host.handle(&req) {
                Ok(v) => reply(id, true, v, None),
                Err(e) => reply(id, false, Value::Null, Some(e)),
            },
            Err(e) => reply(id, false, Value::Null, Some(format!("bad json: {e}"))),
        };
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{out}");
        let _ = stdout.flush();
    }
}
