//! Command palette overlay (issue #1006, parent #940, slice D).
//!
//! ⌘K / Ctrl+K toggles a centered palette listing real navigation
//! actions derived from live [`BridgeHost`] snapshots — workspace
//! switches and the settings route — the same targets the Electron
//! client's command menu exposes. The palette owns all keyboard input
//! while open (the terminal host suppresses keys via
//! `TerminalHost::suppress_input`), filters actions by a typed query,
//! and runs the selected action through the bridge + router, never
//! fixture data.
//!
//! The CPUI dialog contains a real text editor and restores the
//! opening widget's focus when dismissed.

use cpui::accesskit::Role;
use std::{collections::HashMap, time::{Duration, Instant}};

use cpui::{Key, Ui};

use crate::bridge_host::BridgeHost;
use crate::components::overlay::{aria_row, centered_glass_surface};
use crate::lucide::Icon;
use crate::router::Router;
use crate::tokens::Tokens;
use crate::right_panel::RightPanelSurface;
use crate::shell::ShellView;
use crate::window_state::{host_platform, ShellPlatform};
use state_projections::{build_goto_rows, filter_goto_rows, machine_stale, workspace_title, GotoKind, GotoRow};

/// Palette UI state. `open` is public so the app can gate terminal
/// input. The dialog keeps the editor and result selection in sync.
#[derive(Default)]
pub struct PaletteState {
    pub open: bool,
    query: String,
    index: usize,
    goto: bool,
    goto_query: String,
    reveal_selection: bool,
    goto_pending: Option<GotoRow>,
    /// Action picked this frame — taken and executed by the app.
    pending: Option<PaletteAction>,
}

/// One runnable palette row.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteAction {
    pub label: String,
    /// Extra match text (ids, aliases) — substring-filtered with label.
    pub keywords: String,
    /// Dimmed right-side hint.
    pub hint: String,
    pub run: PaletteRun,
}

/// The operation performed by a palette action.
#[derive(Clone, Debug, PartialEq)]
pub enum PaletteRun {
    NewWorkspace { machine: String },
    ToggleSidebar,
    SetFullscreen(bool),
    GoTo,
    /// `select_workspace` on the machine + `#/machine/ws` route — the
    /// same pair the sidebar row performs.
    Workspace { machine: String, workspace_id: String },
    Machine { machine: String },
    /// `#/settings[/section]` route.
    Settings { section: Option<String> },
    /// Open the keyboard-shortcut help overlay (issue #1287) —
    /// executed by the app like `Panel`, not the router.
    Help,
    /// Open (or focus) a right-panel surface on the current scope —
    /// the Electron pane-context/header entries, reachable here until
    /// those menus land.
    Panel {
        surface: crate::right_panel::RightPanelSurface,
    },
}

impl PaletteState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Toggle open/closed; opening resets the query and selection.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.reset();
        }
    }

    fn reset(&mut self) {
        self.query.clear();
        self.reset_selection();
        self.goto = false;
    }

    fn reset_selection(&mut self) {
        self.index = 0;
        self.reveal_selection = true;
    }

    /// Consume a picked action (Enter resolution or row click). The
    /// app runs it after rendering via [`Self::take_pending`].
    pub fn take_pending(&mut self) -> Option<PaletteAction> {
        self.pending.take()
    }

    pub(crate) fn is_goto(&self) -> bool {
        self.open && self.goto
    }

    pub(crate) fn take_goto(&mut self) -> Option<GotoRow> {
        self.goto_pending.take()
    }

    /// Shell commands followed by workspaces from the live machine registry.
    pub fn actions(bridge: &BridgeHost, shell: &ShellView, fullscreen: bool) -> Vec<PaletteAction> {
        let mut actions = vec![
            PaletteAction {
                label: "New workspace".into(),
                keywords: "create".into(),
                hint: String::new(),
                run: PaletteRun::NewWorkspace { machine: shell.machine().to_string() },
            },
            PaletteAction {
                label: "Toggle sidebar".into(),
                keywords: "sidebar".into(),
                hint: crate::shortcuts::sidebar_hint().unwrap_or_default(),
                run: PaletteRun::ToggleSidebar,
            },
            PaletteAction {
                label: "Open settings".into(),
                keywords: "preferences".into(),
                hint: String::new(),
                run: PaletteRun::Settings { section: None },
            },
            PaletteAction {
                label: "Go to workspace, tab or pane…".into(),
                keywords: "jump navigate finder search agent pane tab workspace goto".into(),
                hint: String::new(),
                run: PaletteRun::GoTo,
            },
        ];

        if let Some((_, pane_id)) = shell.focused_pane(bridge) {
            actions.push(panel_action(RightPanelSurface::git(&pane_id)));
            actions.push(panel_action(RightPanelSurface::agent_details(&pane_id)));
        }

        // The palette reuses the existing shell surfaces. Keep the Pen default
        // sequence first, followed by the other surfaces that can already open.
        let primary_panels = [
            "projects", "checkpoints", "worktrees", "automations", "conversations", "artifacts",
        ];
        let other_panels = RightPanelSurface::openable_kinds()
            .iter()
            .filter(|kind| !primary_panels.contains(kind));
        actions.extend(
            primary_panels.iter().chain(other_panels)
                .filter_map(|kind| RightPanelSurface::for_kind(kind))
                .map(panel_action),
        );
        for section in ["general", "terminal", "launch-login"] {
            actions.push(PaletteAction {
                label: format!("Settings: {section}"),
                keywords: section.into(),
                hint: String::new(),
                run: PaletteRun::Settings { section: Some(section.into()) },
            });
        }
        actions.push(PaletteAction {
            label: "Keyboard shortcuts".into(),
            keywords: "help keys shortcuts overlay bindings".into(),
            hint: crate::shortcuts::help_hint().unwrap_or_default(),
            run: PaletteRun::Help,
        });
        actions.extend(fullscreen_action(host_platform(), fullscreen));

        let machines = crate::sidebar::machine_list(bridge);
        let multi_machine = machines.len() > 1;
        for machine in &machines {
            let Some(id) = machine.id.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };
            if machine_stale(machine.status.as_deref()) {
                continue;
            }
            let Some(workspaces) = bridge.snapshots.get(id).and_then(|snap| snap.workspaces.as_ref()) else {
                continue;
            };
            let machine_label = machine.label.as_deref().unwrap_or(id);
            for workspace in workspaces {
                let Some(workspace_id) = workspace.workspace_id.as_deref().filter(|id| !id.is_empty()) else {
                    continue;
                };
                let branch = shell.worktree_index().branch(id, workspace_id);
                let title = workspace_title(workspace, branch);
                let label = if multi_machine { format!("{title} — {machine_label}") } else { title };
                let previous_title = workspace.label.as_deref().unwrap_or(workspace_id);
                let previous_title = match workspace.number.as_ref().filter(|number| number.is_i64() || number.is_u64()) {
                    Some(number) => format!("{number}. {previous_title}"),
                    None => previous_title.to_string(),
                };
                actions.push(PaletteAction {
                    label,
                    keywords: format!(
                        "Go to workspace {previous_title} {workspace_id} {machine_label} {} {}",
                        workspace.agent_status.as_deref().unwrap_or_default(),
                        branch.unwrap_or_default(),
                    ),
                    hint: String::new(),
                    run: PaletteRun::Workspace { machine: id.to_string(), workspace_id: workspace_id.to_string() },
                });
            }
        }
        for machine in &machines {
            let Some(id) = machine.id.as_deref().filter(|id| !id.is_empty()) else {
                continue;
            };
            let label = machine.label.as_deref().unwrap_or(id);
            actions.push(PaletteAction {
                label: format!("Machine: {label}"),
                keywords: format!(
                    "{id} {} {}",
                    machine.status.as_deref().unwrap_or_default(),
                    machine.kind.as_deref().unwrap_or_default(),
                ),
                hint: String::new(),
                run: PaletteRun::Machine { machine: id.to_string() },
            });
        }
        actions
    }

    /// Query-filtered view of `actions` (case-insensitive substring on
    /// label + keywords).
    pub fn filtered<'a>(&self, actions: &'a [PaletteAction]) -> Vec<&'a PaletteAction> {
        let query = self.query.trim().to_lowercase();
        actions
            .iter()
            .filter(|a| {
                query.is_empty()
                    || a.label.to_lowercase().contains(&query)
                    || a.keywords.to_lowercase().contains(&query)
            })
            .collect()
    }

    /// Apply navigation presses with wraparound over the filtered rows.
    fn settle_selection(&mut self, len: usize, movement: isize) {
        let prior = self.index;
        if len == 0 {
            self.reset_selection();
        } else {
            if movement != 0 {
                let next = self.index as isize + movement;
                self.index = next.rem_euclid(len as isize) as usize;
            }
            self.index = self.index.min(len - 1);
            self.reveal_selection |= prior != self.index;
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Set the pending action directly (row click path).
    pub fn pick(&mut self, action: PaletteAction) {
        if matches!(action.run, PaletteRun::GoTo) {
            self.goto = true;
            self.reset_selection();
            return;
        }
        self.pending = Some(action);
        self.open = false;
        self.reset();
    }
}

fn fullscreen_action(platform: ShellPlatform, fullscreen: bool) -> Option<PaletteAction> {
    // macOS already has the native View menu command.
    (platform == ShellPlatform::Windows).then(|| PaletteAction {
        label: if fullscreen {
            "Exit Full Screen"
        } else {
            "Enter Full Screen"
        }
        .into(),
        keywords: "window fullscreen".into(),
        hint: String::new(),
        run: PaletteRun::SetFullscreen(!fullscreen),
    })
}

fn panel_action(surface: RightPanelSurface) -> PaletteAction {
    PaletteAction {
        label: surface.title().to_string(),
        keywords: format!("Panel: {} {} panel right", surface.title(), surface.kind()),
        hint: String::new(),
        run: PaletteRun::Panel { surface },
    }
}

/// Execute a picked action — bridge call + route navigation, the same
/// pair the sidebar/settings chrome performs.
pub fn run_action(
    action: &PaletteAction,
    bridge: &mut BridgeHost,
    router: &mut crate::router::Router,
    current_machine: &str,
) {
    match &action.run {
        PaletteRun::Workspace {
            machine,
            workspace_id,
        } => {
            jump_to_workspace(machine, workspace_id, current_machine, bridge, router);
        }
        PaletteRun::NewWorkspace { machine } => {
            bridge.create_workspace(machine, router);
        }
        PaletteRun::Settings { section } => {
            router.navigate(&crate::router::Router::settings_hash(section.as_deref()));
        }
        // Shell and window commands are executed by the app, not the router.
        PaletteRun::Panel { .. }
        | PaletteRun::Help
        | PaletteRun::GoTo
        | PaletteRun::ToggleSidebar
        | PaletteRun::SetFullscreen(_)
        | PaletteRun::Machine { .. } => {}
    }
}

fn jump_to_workspace(
    machine: &str,
    workspace: &str,
    current_machine: &str,
    bridge: &BridgeHost,
    router: &mut Router,
) {
    bridge.select_workspace(machine, workspace, current_machine);
    router.navigate(&Router::workspace_hash(machine, workspace));
}

/// One palette jump waiting for a fresh, full snapshot from its target session.
/// The existing canvas remains selected while a cold machine connects.
pub(crate) struct PaletteJump {
    machine: String,
    target: Option<GotoRow>,
    origin: String,
    deadline: Instant,
    request: Option<(JumpStage, String)>,
}

#[derive(Clone, Copy)]
enum JumpStage {
    Snapshot,
    WorkspaceFocus,
    TargetFocus,
}

impl PaletteJump {
    pub(crate) fn start(machine: String, bridge: &BridgeHost, router: &mut Router) -> Option<Self> {
        Self::start_with(machine, None, bridge, router)
    }

    pub(crate) fn start_goto(target: GotoRow, bridge: &BridgeHost, router: &mut Router) -> Option<Self> {
        Self::start_with(target.machine.clone(), Some(target), bridge, router)
    }

    fn start_with(machine: String, target: Option<GotoRow>, bridge: &BridgeHost, router: &mut Router) -> Option<Self> {
        let jump = Self {
            machine,
            target,
            origin: router.current_hash().to_owned(),
            deadline: Instant::now() + Duration::from_secs(45),
            request: None,
        };
        let available = bridge.machines.iter().any(|info| {
            info.id.as_deref() == Some(jump.machine.as_str()) && info.enabled != Some(false)
        });
        if !available {
            jump.unavailable(router);
            return None;
        }
        router.detach_workspace_create_navigation();
        bridge.hub().ensure_session(&jump.machine);
        Some(jump)
    }

    fn unavailable(&self, router: &mut Router) {
        if self.target.is_none() {
            router.navigate(&Router::settings_hash(Some("connections")));
        }
    }

    /// Advance before the shell drains RPC results. Returns true when settled.
    pub(crate) fn poll(
        &mut self,
        bridge: &mut BridgeHost,
        router: &mut Router,
        current_machine: &str,
    ) -> bool {
        if router.current_hash() != self.origin {
            return true;
        }
        let info = bridge.machines.iter()
            .find(|info| info.id.as_deref() == Some(self.machine.as_str()));
        let unavailable = info.is_none_or(|info| info.enabled == Some(false));
        let stale = machine_stale(info.and_then(|info| info.status.as_deref()));
        let stopped = stale && !bridge.pending_machines().contains(&self.machine)
            && !bridge.has_session(&self.machine);
        if unavailable || stopped || Instant::now() >= self.deadline {
            self.unavailable(router);
            return true;
        }
        if let Some((stage, id)) = &self.request {
            let Some(reply) = bridge.take_rpc_result(id, &self.machine) else {
                return false;
            };
            if !reply.ok || stale || !bridge.has_session(&self.machine) {
                self.unavailable(router);
                return true;
            }
            match stage {
                JumpStage::Snapshot => {}
                JumpStage::WorkspaceFocus | JumpStage::TargetFocus => {
                    let Some(target) = &self.target else { return true };
                    let focus = match (stage, target.kind) {
                        (JumpStage::WorkspaceFocus, GotoKind::Tab) =>
                            Some(("tab.focus", serde_json::json!({ "tab_id": target.tab_id }))),
                        (JumpStage::WorkspaceFocus, GotoKind::Pane) =>
                            Some(("pane.focus", serde_json::json!({ "pane_id": target.pane_id }))),
                        _ => None,
                    };
                    if let Some((method, params)) = focus {
                        if let Ok(id) = bridge.request_palette_focus(&self.machine, method, params) {
                            self.request = Some((JumpStage::TargetFocus, id));
                            return false;
                        }
                        return true;
                    }
                    router.navigate(&Router::workspace_hash(&self.machine, &target.workspace_id));
                    return true;
                }
            }
            let snapshot = reply.result.as_ref()
                .and_then(|result| result.get("snapshot"))
                .and_then(|result| protocol_codec::parse_session_snapshot(result).ok());
            if let Some(target) = &self.target {
                if snapshot.as_ref().is_some_and(|snapshot| goto_target_exists(target, snapshot)) {
                    let params = serde_json::json!({ "workspace_id": target.workspace_id });
                    if let Ok(id) = bridge.request_palette_focus(&self.machine, "workspace.focus", params) {
                        self.request = Some((JumpStage::WorkspaceFocus, id));
                        return false;
                    }
                }
                return true;
            }
            let workspace = snapshot.as_ref().and_then(|snapshot| {
                let ids = snapshot.workspaces.as_ref()?.iter()
                    .filter_map(|workspace| workspace.workspace_id.as_deref())
                    .filter(|id| !id.is_empty());
                ids.clone()
                    .find(|id| Some(*id) == snapshot.focused_workspace_id.as_deref())
                    .or_else(|| ids.into_iter().next())
            });
            if let Some(workspace) = workspace {
                jump_to_workspace(&self.machine, workspace, current_machine, bridge, router);
            } else {
                self.unavailable(router);
            }
            return true;
        }
        if bridge.has_session(&self.machine) {
            match bridge.request_machine_snapshot(&self.machine) {
                Ok(id) => self.request = Some((JumpStage::Snapshot, id)),
                Err(_) => {
                    self.unavailable(router);
                    return true;
                }
            }
        }
        false
    }
}

fn goto_target_exists(row: &GotoRow, snapshot: &protocol_codec::SessionSnapshot) -> bool {
    if !snapshot.workspaces.iter().flatten().any(|workspace| workspace.workspace_id.as_deref() == Some(&row.workspace_id)) {
        return false;
    }
    if row.kind == GotoKind::Workspace {
        return true;
    }
    let tab_matches = row.tab_id.as_ref().is_some_and(|tab| {
        snapshot.tabs.iter().flatten().any(|entry| entry.tab_id.as_ref() == Some(tab)
            && entry.workspace_id.as_deref() == Some(&row.workspace_id))
    });
    tab_matches && (row.kind == GotoKind::Tab || row.pane_id.as_ref().is_some_and(|pane| {
        snapshot.panes.iter().flatten().any(|entry| entry.pane_id.as_ref() == Some(pane) && entry.tab_id == row.tab_id)
    }))
}

/* ------------------------------- render ------------------------------- */

const PALETTE_DIALOG: &str = "product-command-palette";
const GOTO_PLACEHOLDER: &str = "Go to workspace, tab or pane — status: blocked/working/idle/done";

fn palette_content<'a, R>(ui: &mut Ui<'a>, render: impl FnOnce(&mut Ui<'a>) -> R) -> R {
    ui.column().w_fill().h_fill().overflow_hidden().children(render)
}

#[derive(Default)]
pub(crate) struct GotoTargets {
    rows: Vec<GotoRow>,
    multi_machine: bool,
}

pub(crate) fn goto_rows(bridge: &BridgeHost, shell: &ShellView) -> GotoTargets {
    let machines = crate::sidebar::machine_list(bridge);
    let mut branches = HashMap::new();
    let mut live = Vec::new();
    for machine in &machines {
        let Some(id) = machine.id.as_deref().filter(|id| !id.is_empty()) else { continue };
        if machine.enabled == Some(false) || machine_stale(machine.status.as_deref()) {
            continue;
        }
        let Some(snapshot) = bridge.snapshots.get(id) else { continue };
        for workspace in snapshot.workspaces.iter().flatten() {
            if let Some(workspace) = workspace.workspace_id.as_deref() {
                if let Some(branch) = shell.worktree_index().branch(id, workspace) {
                    branches.insert(format!("{id}\n{workspace}"), branch.to_owned());
                }
            }
        }
        live.push((machine, snapshot));
    }
    let entries: Vec<_> = live.into_iter().map(|(machine, snapshot)| (machine, snapshot, &branches)).collect();
    GotoTargets {
        rows: build_goto_rows(&entries),
        multi_machine: machines.len() > 1,
    }
}

/// Render the palette over the product shell. Selection uses the filtered
/// live actions, with picks delivered to the app after the render.
pub(crate) fn palette_overlay(ui: &mut Ui<'_>, palette: &mut PaletteState, actions: &[PaletteAction], targets: &GotoTargets) -> bool {
    if !palette.open {
        if ui.is_dialog_open(PALETTE_DIALOG) {
            ui.close_dialog(PALETTE_DIALOG);
        }
        return false;
    }
    if !ui.is_dialog_open(PALETTE_DIALOG) {
        ui.open_dialog(PALETTE_DIALOG);
    }
    if palette.goto {
        return goto_overlay(ui, palette, targets);
    }

    // Fade + rise on open (issue #1552), matching the vendor dialog
    // reveal; reduce-motion snaps via theme.motion = 0. The scrim
    // alpha scales with the same progress since `dialog_content`
    // pins scrim opacity at 1.
    let open_t = ui.fade("command-palette", true);
    let theme = ui.theme();
    let tokens = crate::tokens::tokens(theme.is_dark());
    let empty = palette.filtered(actions).is_empty();
    let default = palette.query().is_empty() && !empty;
    let (window_width, window_height) = ui.window_size();
    let width = 576.0_f32.min((window_width - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let height = if empty { 420.0_f32 } else { 500.0_f32 }
        .min((window_height - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let top = 90.0_f32.min((window_height - height) / 2.0);
    let radius = if default { 16.0 } else { 12.0 };
    let glass = palette_surface(tokens, radius, default, theme.is_dark());
    let glass = if default {
        glass.backdrop_blur(16.0).shadow(40.0, 24.0, tokens.overlay_shadow)
    } else {
        glass.shadow(32.0, 12.0, tokens.overlay_shadow)
    };
    let glass = glass
        .opacity(open_t)
        .offset(0.0, (1.0 - open_t) * 8.0);

    let shown = ui.dialog_content(
        PALETTE_DIALOG,
        "Command palette",
        cpui::Place::At((window_width - width) / 2.0, top),
        glass.w(width).h(height),
        tokens.scrim.alpha(tokens.scrim.a * open_t),
        |ui| palette_content(ui, |ui| {
            let (composing, movement) = selection_input(ui);
            let editor = palette_input(ui, tokens, &mut palette.query, "Type a command or search workspaces…");
            let filtered = palette.filtered(actions);
            if editor.changed() {
                palette.reset_selection();
                let no_results = filtered.is_empty();
                if (palette.query().is_empty() && !no_results) != default || no_results != empty {
                    ui.request_rebuild();
                }
            }
            palette.settle_selection(filtered.len(), movement);
            if editor.submitted() && !composing {
                if let Some(action) = filtered.get(palette.index()) {
                    palette.pick((*action).clone());
                    ui.request_rebuild();
                    return;
                }
            }

            let list_height = (height - GLASS_BORDER - 46.0 - FOOTER_HEIGHT - f32::from(default)).max(0.0);
            palette_results(ui, tokens, palette, &filtered, default, list_height);
            let footer = if filtered.is_empty() {
                FooterMode::Empty
            } else if default {
                FooterMode::Default
            } else {
                FooterMode::Query
            };
            palette_footer(ui, tokens, footer);
        }),
    );
    if shown.is_none() {
        palette.open = false;
        palette.reset();
    } else if !palette.open {
        ui.close_dialog(PALETTE_DIALOG);
        ui.request_rebuild();
    }
    palette.open
}

fn selection_input(ui: &mut Ui<'_>) -> (bool, isize) {
    let input = ui.input();
    let composing = !input.preedit.is_empty();
    let movement = if composing || input.shift || input.command || input.ctrl || input.alt {
        0
    } else {
        ui.take_key_presses(&[Key::Up, Key::Down])
            .iter()
            .map(|key| if *key == Key::Up { -1 } else { 1 })
            .sum()
    };
    (composing, movement)
}

fn palette_input(ui: &mut Ui<'_>, tokens: Tokens, query: &mut String, placeholder: &str) -> cpui::Response {
    ui.row().w_fill().h(46.0).px(8.0 - GLASS_BORDER).gap(16.0).items_center().children(|ui| {
        palette_icon(ui, Icon::Search, 16.0, tokens.icon_muted);
        ui.text_input(query)
            .unstyled()
            .placeholder(placeholder)
            .text_style(cpui::Font::ui(13.0), tokens.foreground, tokens.muted_foreground)
            .caret_style(tokens.foreground, 18.0, 2.0)
            .autofocus()
            .response()
    })
}

fn goto_overlay(ui: &mut Ui<'_>, palette: &mut PaletteState, targets: &GotoTargets) -> bool {
    let open_t = ui.fade("command-palette", true);
    let (window_width, window_height) = ui.window_size();
    let width = 576.0_f32.min((window_width - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let height = 500.0_f32.min((window_height - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let dark = ui.theme().is_dark();
    let tokens = crate::tokens::tokens(dark);
    let shown = ui.dialog_content(
        PALETTE_DIALOG,
        "Go to",
        cpui::Place::At((window_width - width) / 2.0, 90.0_f32.min((window_height - height) / 2.0)),
        palette_surface(tokens, 12.0, false, dark).shadow(32.0, 12.0, tokens.overlay_shadow)
            .w(width).h(height).opacity(open_t).offset(0.0, (1.0 - open_t) * 8.0),
        tokens.scrim.alpha(tokens.scrim.a * open_t),
        |ui| palette_content(ui, |ui| {
            let (composing, movement) = selection_input(ui);
            let editor = palette_input(ui, tokens, &mut palette.goto_query, GOTO_PLACEHOLDER);
            if editor.changed() {
                palette.reset_selection();
            }
            let matches: Vec<_> = targets.rows.chunk_by(|a, b| a.machine == b.machine)
                .flat_map(|machine_rows| filter_goto_rows(machine_rows, &palette.goto_query))
                .collect();
            palette.settle_selection(matches.len(), movement);
            let choice = matches.get(palette.index)
                .filter(|_| editor.submitted() && !composing)
                .or_else(|| {
                    let list_height = (height - GLASS_BORDER - 46.0 - FOOTER_HEIGHT).max(0.0);
                    goto_results(ui, tokens, dark, palette, &matches, targets.multi_machine, list_height)
                });
            if let Some(row) = choice {
                palette.goto_pending = Some(row.clone());
                palette.open = false;
                palette.reset();
                return;
            }
            palette_footer(ui, tokens, FooterMode::GoTo);
        }),
    );
    if shown.is_none() || !palette.open {
        palette.open = false;
        palette.reset();
        ui.close_dialog(PALETTE_DIALOG);
        ui.request_rebuild();
    }
    palette.open
}

fn goto_results<'a>(
    ui: &mut Ui<'_>, tokens: Tokens, dark: bool, palette: &mut PaletteState,
    rows: &'a [GotoRow], multi_machine: bool, height: f32,
) -> Option<&'a GotoRow> {
    const GOTO_ROW_HEIGHT: f32 = 44.0;
    let mut picked = None;
    ui.column().w_fill().h(height).aria_role(Role::ListBox).aria_label("Jump targets").children(|ui| {
        if rows.is_empty() {
            ui.text("No matches.").w_fill().text_align(cpui::Align::Center)
                .text_size(12.0).text_color(tokens.muted_foreground);
            return;
        }
        let layout = result_layout(rows.iter().map(|row| (&row.machine, &row.workspace_id)), GOTO_ROW_HEIGHT);
        let handle = track_selection(ui, palette, &layout, GOTO_ROW_HEIGHT, height);
        let mut mount = crate::mount::MountCx::new(tokens, dark);
        ui.scroll_tracked(handle).w_fill().h(height).p(LIST_INSET).children(|ui| {
            for (index, (row, position)) in rows.iter().zip(&layout).enumerate() {
                if position.heading {
                    if index > 0 {
                        ui.column().h(GROUP_GAP).children(|_| {});
                    }
                    let workspace = if row.kind == GotoKind::Workspace {
                        row.label.as_str()
                    } else {
                        row.detail.as_deref().unwrap_or(&row.workspace_id)
                    };
                    let heading = if multi_machine {
                        format!("{} · {workspace}", row.machine_label)
                    } else {
                        workspace.to_owned()
                    };
                    ui.row().w_fill().h(GROUP_HEADING_HEIGHT).px(8.0).items_center().children(|ui| {
                        ui.text(heading)
                            .truncate().text_size(12.0).text_color(tokens.muted_foreground);
                    });
                }
                let props = serde_json::json!({
                    "kind": row.kind.as_str(), "label": row.label, "meta": row.meta,
                    "detail": row.detail, "current": row.current, "agentKind": row.agent_kind,
                    "status": row.status,
                });
                let (_, response) = aria_row(ui, Role::ListBoxOption, &row.label)
                    .w_fill().h(GOTO_ROW_HEIGHT).px(8.0).rounded(4.0).items_center()
                    .when(index == palette.index, |style| style.bg(tokens.item_highlight))
                    .hover(|style| style.bg(tokens.foreground.alpha(0.04)))
                    .children_with_response(|ui| {
                        crate::components::goto_picker::render_row_body(ui, &props, &[], &mut mount);
                    });
                if response.hovered() {
                    ui.set_cursor(cpui::CursorIcon::Pointer);
                }
                if response.clicked() {
                    picked = Some(row);
                }
            }
        });
    });
    picked
}

const LIST_INSET: f32 = 8.0;
const ROW_HEIGHT: f32 = 28.0;
const GROUP_HEADING_HEIGHT: f32 = 26.0;
const GROUP_GAP: f32 = 8.0;
// Keep the editor and list clear of the frame. The footer reaches its bottom edge.
const GLASS_BORDER: f32 = 1.0;
const FOOTER_HEIGHT: f32 = 40.0;

struct ResultPosition {
    heading: bool,
    top: f32,
}

fn result_layout<Group: PartialEq>(groups: impl Iterator<Item = Group>, row_height: f32) -> Vec<ResultPosition> {
    let mut top = LIST_INSET;
    let mut prior = None;
    groups.map(|group| {
        let heading = prior.as_ref() != Some(&group);
        if heading {
            top += GROUP_HEADING_HEIGHT;
            if prior.is_some() {
                top += GROUP_GAP;
            }
        }
        prior = Some(group);
        let position = ResultPosition { heading, top };
        top += row_height;
        position
    }).collect()
}

fn track_selection(
    ui: &mut Ui<'_>, palette: &mut PaletteState, layout: &[ResultPosition], row_height: f32, viewport: f32,
) -> cpui::ScrollHandle {
    let handle = ui.scroll_handle();
    let metrics = ui.scroll_metrics(handle);
    if std::mem::take(&mut palette.reveal_selection) || metrics.is_none() {
        let current = metrics.map_or(0.0, |metrics| metrics.offset);
        let top = layout[palette.index].top;
        let offset = if palette.index == 0 {
            0.0
        } else {
            let bottom_aligned = (top + row_height - viewport).clamp(0.0, top);
            current.clamp(bottom_aligned, top)
        };
        ui.set_scroll_offset(handle, offset);
    }
    handle
}

fn command_group(action: &PaletteAction) -> &'static str {
    match action.run {
        PaletteRun::Workspace { .. } => "Workspaces",
        PaletteRun::Machine { .. } => "Machines",
        _ => "Actions",
    }
}

// On open, stop the clipped scrolling area at the last complete row.
// Preserve the full-height palette with the remainder under this area.
fn palette_list_viewport(layout: &[ResultPosition], available: f32) -> f32 {
    if layout.last().is_some_and(|row| row.top + ROW_HEIGHT > available) {
        return layout.iter()
            .map(|row| row.top + ROW_HEIGHT)
            .take_while(|bottom| *bottom <= available)
            .last()
            .unwrap_or(available);
    }
    available
}

fn palette_results(
    ui: &mut Ui<'_>,
    tokens: Tokens,
    palette: &mut PaletteState,
    actions: &[&PaletteAction],
    default: bool,
    available: f32,
) {
    if actions.is_empty() {
        ui.column().w_fill().h_fill().p(8.0).children(|ui| {
            ui.text("No results found.")
                .w_fill()
                .text_align(cpui::Align::Center)
                .text_size(12.0)
                .text_color(tokens.muted_foreground);
        });
        return;
    }

    ui.column()
        .w_fill()
        .h_fill()
        .aria_role(Role::ListBox)
        .aria_label("Commands")
        .children(|ui| {
            let layout = result_layout(actions.iter().map(|action| command_group(action)), ROW_HEIGHT);
            let viewport = palette_list_viewport(&layout, available);
            let handle = track_selection(ui, palette, &layout, ROW_HEIGHT, viewport);
            ui.scroll_tracked(handle).w_fill().h(viewport).px(LIST_INSET - GLASS_BORDER).py(LIST_INSET).children(|ui| {
                for (index, (action, position)) in actions.iter().zip(&layout).enumerate() {
                    if position.heading {
                        if index > 0 {
                            ui.column().h(GROUP_GAP).children(|_| {});
                        }
                        ui.row().w_fill().h(GROUP_HEADING_HEIGHT).px(8.0).items_center().children(|ui| {
                            ui.text(command_group(action))
                                .text_size(12.0)
                                .text_color(tokens.muted_foreground)
                                .when(default, |text| text.font_medium());
                        });
                    }

                    let icon = match &action.run {
                        PaletteRun::Workspace { .. } | PaletteRun::Machine { .. } => Icon::Monitor,
                        PaletteRun::NewWorkspace { .. } => Icon::SquarePen,
                        PaletteRun::ToggleSidebar => Icon::PanelLeft,
                        PaletteRun::SetFullscreen(true) => Icon::Maximize2,
                        PaletteRun::SetFullscreen(false) => Icon::Minimize2,
                        PaletteRun::GoTo => Icon::SquareTerminal,
                        PaletteRun::Settings { .. } => Icon::Settings,
                        PaletteRun::Help => Icon::Info,
                        PaletteRun::Panel { surface } => crate::shell::surface_icon(surface.kind()),
                    };
                    let (_, response) = aria_row(ui, Role::ListBoxOption, &action.label)
                        .w_fill()
                        .h(ROW_HEIGHT)
                        .px(8.0)
                        .gap(8.0)
                        .rounded(4.0)
                        .items_center()
                        .when(index == palette.index(), |row| row.bg(tokens.item_highlight))
                        .hover(|style| style.bg(tokens.foreground.alpha(0.04)))
                        .children_with_response(|ui| {
                            palette_icon(ui, icon, 16.0, tokens.muted_foreground);
                            ui.text(&action.label).w_fill().text_size(13.0).text_color(tokens.foreground).truncate();
                            if matches!(action.run, PaletteRun::GoTo) {
                                palette_icon(ui, Icon::ChevronRight, 14.0, tokens.muted_foreground.alpha(0.6));
                            } else if !action.hint.is_empty() {
                                ui.text(&action.hint).text_size(12.0).font_medium()
                                    .text_color(tokens.secondary_foreground);
                            }
                        });
                    if response.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if response.clicked() {
                        palette.pick((*action).clone());
                        ui.request_rebuild();
                    }
                }
            });
        });
}

enum FooterMode {
    Default,
    Query,
    Empty,
    GoTo,
}

fn palette_surface(tokens: Tokens, radius: f32, default: bool, dark: bool) -> cpui::Style {
    let fill = match (dark, default) {
        (true, true) => cpui::Color::hex(0xffffff).alpha(10.0 / 255.0),
        (true, false) => cpui::Color::hex(0xffffff).alpha(8.0 / 255.0),
        (false, true) => tokens.item_highlight,
        (false, false) => tokens.secondary,
    };
    centered_glass_surface(tokens, radius)
        .px(GLASS_BORDER)
        .pt(GLASS_BORDER)
        .bottom_fill(FOOTER_HEIGHT, fill)
}

fn palette_footer(ui: &mut Ui<'_>, tokens: Tokens, mode: FooterMode) {
    let default = matches!(mode, FooterMode::Default);
    let divider_space = f32::from(default);
    ui.stack().w_fill().h(FOOTER_HEIGHT + divider_space).children(|ui| {
        ui.column().w_fill().pt(divider_space).children(|ui| {
            palette_footer_hints(ui, tokens, mode);
        });
        if default {
            ui.canvas(cpui::Sizing::FILL, 2.0).paint(|painter| {
                let (width, _) = painter.size();
                painter.line((0.0, 1.0), (width, 1.0), 1.0, tokens.hairline);
            });
        }
    });
}

fn palette_footer_hints(ui: &mut Ui<'_>, tokens: Tokens, mode: FooterMode) {
    let empty = matches!(mode, FooterMode::Empty);
    let default = matches!(mode, FooterMode::Default);
    let goto = matches!(mode, FooterMode::GoTo);
    ui.row().w_fill().h(FOOTER_HEIGHT).px(16.0 - GLASS_BORDER).gap(12.0).items_center().children(|ui| {
            if !empty {
                ui.row().gap(4.0).items_center().children(|ui| {
                    for (key, icon) in [("↑", Icon::ArrowUp), ("↓", Icon::ArrowDown)] {
                        if default {
                            palette_key(ui, tokens, true, |ui| {
                                palette_icon(ui, icon, 12.0, tokens.foreground);
                            });
                        } else {
                            palette_text_key(ui, tokens, false, key);
                        }
                    }
                    ui.text("Navigate").text_size(13.0).text_color(tokens.muted_foreground);
                });
                palette_key_hint(ui, tokens, default, "Enter", if goto { "Jump" } else { "Select" });
                if !goto {
                    ui.spacer();
                }
            }
            palette_key_hint(ui, tokens, default, "Esc", "Close");
    });
}

fn palette_key_hint(ui: &mut Ui<'_>, tokens: Tokens, filled: bool, key: &str, label: &str) {
    ui.row().gap(4.0).items_center().children(|ui| {
        palette_text_key(ui, tokens, filled, key);
        ui.text(label).text_size(13.0).text_color(tokens.muted_foreground);
    });
}

fn palette_text_key(ui: &mut Ui<'_>, tokens: Tokens, filled: bool, key: &str) {
    palette_key(ui, tokens, filled, |ui| {
        ui.text(key).text_size(12.0).font_medium().text_color(tokens.foreground);
    });
}

fn palette_key(ui: &mut Ui<'_>, tokens: Tokens, filled: bool, draw: impl FnOnce(&mut Ui<'_>)) {
    let style = if filled {
        cpui::Style::row().bg(tokens.kbd_bg).px(4.0)
    } else {
        cpui::Style::row().border(1.0, tokens.overlay_border).border_bottom(2.0).px(5.0)
    };
    ui.row()
        .style(style)
        .h(20.0)
        .rounded(4.0)
        .items_center()
        .justify_center()
        .children(draw);
}


fn palette_icon(ui: &mut Ui<'_>, icon: Icon, size: f32, color: cpui::Color) {
    let (strokes, width) = icon.strokes();
    ui.stroke_icon(strokes, width, size, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions() -> Vec<PaletteAction> {
        PaletteState::actions(
            &BridgeHost::isolated_for_test(),
            &ShellView::new_for_test(),
            false,
        )
    }

    #[test]
    fn fullscreen_command_tracks_the_windows_host_only() {
        for (fullscreen, label) in [(false, "Enter Full Screen"), (true, "Exit Full Screen")] {
            let action = fullscreen_action(ShellPlatform::Windows, fullscreen).unwrap();
            assert_eq!(action.label, label);
            assert_eq!(action.run, PaletteRun::SetFullscreen(!fullscreen));
            assert!(action.hint.is_empty());
            assert!(fullscreen_action(ShellPlatform::Mac, fullscreen).is_none());
            assert!(fullscreen_action(ShellPlatform::Other, fullscreen).is_none());
        }
    }

    #[test]
    fn settings_actions_always_present() {
        let acts = actions();
        assert!(acts.iter().any(|a| a.label == "Open settings"));
        assert!(acts
            .iter()
            .any(|a| a.run == PaletteRun::Settings { section: Some("terminal".into()) }));
    }

    #[test]
    fn query_filters_label_and_keywords() {
        let p = PaletteState {
            open: true,
            query: "terminal".into(),
            ..Default::default()
        };
        let acts = actions();
        let filtered = p.filtered(&acts);
        assert!(!filtered.is_empty());
        assert!(filtered
            .iter()
            .all(|a| a.label.to_lowercase().contains("terminal")
                || a.keywords.to_lowercase().contains("terminal")));
    }

    #[test]
    fn settle_selection_wraps_and_clamps() {
        let mut p = PaletteState {
            open: true,
            ..Default::default()
        };
        p.settle_selection(3, -1);
        assert_eq!(p.index(), 2);
        p.settle_selection(3, 5);
        assert_eq!(p.index(), 1);
        p.settle_selection(0, 0);
        assert_eq!(p.index(), 0);
    }

    #[test]
    fn pick_sets_pending_and_closes() {
        let mut p = PaletteState {
            open: true,
            ..Default::default()
        };
        let action = actions().remove(0);
        p.pick(action.clone());
        assert!(!p.open);
        assert_eq!(p.take_pending(), Some(action));
        assert!(p.take_pending().is_none());
    }
}
