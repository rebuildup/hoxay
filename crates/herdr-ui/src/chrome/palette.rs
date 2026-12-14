//! Command-palette + go-to picker view models (issue #645) — ports of
//! `src/shell/overlays/CommandMenu.tsx` (action list, grouping, filtering) and
//! `src/shell/overlays/GotoDialog.tsx` (`groupRows`). Rendering lives in
//! `app_view.rs`; everything here is pure data so the TS behavior is
//! unit-testable without a window.
//!
//! Honesty boundary: the TS palette also exposes plugin right-panel
//! surfaces (Source Control, Projects, Automations, …) and an "Open
//! settings" entry. Settings is ported (#657); the per-plugin surfaces
//! are not — the GPUI host exposes the generic Plugins panel instead
//! (`panel-plugins`, issue #668), which probes `plugin_list` and
//! invokes `plugin_call` commands through the ADR-0011 boundary only.
//! The worktree branch index (`useWorkspaceBranchIndex`) IS ported on
//! issue #657 (`worktrees.rs`); workspace keywords now include the
//! resolved branch when present.

use state_projections::{GotoKind, GotoRow};

use crate::model::ShellModel;
use crate::shortcuts;

/* ------------------------------ palette ------------------------------- */

/// Display order of palette groups — `GROUP_ORDER` in CommandMenu.tsx.
pub const PALETTE_GROUP_ORDER: [PaletteGroup; 4] = [
    PaletteGroup::Actions,
    PaletteGroup::Workspaces,
    PaletteGroup::Machines,
    PaletteGroup::Appearance,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaletteGroup {
    Actions,
    Workspaces,
    Machines,
    Appearance,
}

impl PaletteGroup {
    /// Group header label (`CommandGroupLabel` text).
    pub fn label(self) -> &'static str {
        match self {
            PaletteGroup::Actions => "Actions",
            PaletteGroup::Workspaces => "Workspaces",
            PaletteGroup::Machines => "Machines",
            PaletteGroup::Appearance => "Appearance",
        }
    }
}

/// Appearance override — the TS `setAppearanceMode` quartet. B7
/// (`persist.rs`, `settings-persistence@1`) writes the choice to disk
/// and restores it on launch; the default is system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
    /// `"ghostty"` — interface and terminal colors follow the user's
    /// Ghostty configuration (issue #807; the `theme.ts` sync mode).
    /// Falls back to the system-resolved theme while no Ghostty
    /// palette resolves, exactly like `isGhosttyActive()` upstream.
    Ghostty,
}

impl AppearanceMode {
    pub fn label(self) -> &'static str {
        match self {
            AppearanceMode::System => "System",
            AppearanceMode::Light => "Light",
            AppearanceMode::Dark => "Dark",
            AppearanceMode::Ghostty => "Ghostty",
        }
    }

    /// The `localStorage`/persisted spelling (`src/lib/prefs/theme.ts`
    /// `AppearanceMode` values).
    pub fn as_storage(self) -> &'static str {
        match self {
            AppearanceMode::System => "system",
            AppearanceMode::Light => "light",
            AppearanceMode::Dark => "dark",
            AppearanceMode::Ghostty => "ghostty",
        }
    }

    /// Parse a persisted appearance value; unknown spellings return
    /// `None` — the caller falls back to `System`, the same fallback
    /// an absent value gets.
    pub fn from_storage(value: &str) -> Option<AppearanceMode> {
        match value {
            "system" => Some(AppearanceMode::System),
            "light" => Some(AppearanceMode::Light),
            "dark" => Some(AppearanceMode::Dark),
            "ghostty" => Some(AppearanceMode::Ghostty),
            _ => None,
        }
    }
}

/// Cardinal pane direction for swap/focus actions (`pane.swap` /
/// `pane.focus_direction` `direction` param).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDirection {
    Left,
    Right,
    Up,
    Down,
}

impl PaneDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            PaneDirection::Left => "left",
            PaneDirection::Right => "right",
            PaneDirection::Up => "up",
            PaneDirection::Down => "down",
        }
    }

    pub const ALL: [PaneDirection; 4] = [
        PaneDirection::Left,
        PaneDirection::Right,
        PaneDirection::Up,
        PaneDirection::Down,
    ];
}

/// What running a palette row does. Variants carry exactly the params
/// the TS `run` closures pass to `callRpc`/navigation — the view turns
/// them into `ClientFrame`s (live) or local state changes (fixture).
#[derive(Debug, Clone)]
pub enum PaletteCommand {
    /// `workspace.create` `{ focus: true }` + return to default route.
    NewWorkspace { machine: String },
    /// Sidebar chrome toggle (`toggleSidebar`).
    ToggleSidebar,
    /// Open the go-to picker (`setGotoOpen(true)`).
    OpenGoto,
    /// Open the keyboard-shortcut help overlay (`setHelpOpen(true)`,
    /// issue #1287).
    OpenHelp,
    /// "Open settings" — `navigate(settingsHash(null))` opens the
    /// settings modal on its default section (issue #657).
    OpenSettings,
    /// `tab.create` `{ workspace_id, focus: true }`.
    NewTab { workspace_id: String },
    /// `pane.split` `{ direction: "right", target_pane_id, focus: true }`.
    /// `None` mirrors the TS `focusedPane &&` guard — the row exists but
    /// dispatch no-ops without a focused pane.
    SplitRight { pane_id: Option<String> },
    /// `pane.split` `{ direction: "down", target_pane_id, focus: true }` —
    /// same `None` guard as [`PaletteCommand::SplitRight`].
    SplitDown { pane_id: Option<String> },
    /// `pane.zoom` `{ pane_id }` — same `None` guard as SplitRight.
    ToggleZoom { pane_id: Option<String> },
    /// `pane.close` `{ pane_id }` — the focused pane (issue #684; the
    /// Electron header/menu close affordance). Same `None` guard.
    ClosePane { pane_id: Option<String> },
    /// `tab.close` `{ tab_id }` — the active tab (the Electron "Close
    /// tab" menu item; herdr decides whether the last tab escalates).
    CloseTab { tab_id: String },
    /// Rename dialog for the focused pane — `open_rename` with
    /// [`crate::dialogs::RenameKind::Pane`], submitting `pane.rename`.
    RenamePane {
        pane_id: String,
        label: String,
        machine: String,
    },
    /// Rename dialog for the active tab — `tab.rename` on submit.
    RenameTab {
        tab_id: String,
        label: String,
        machine: String,
    },
    /// `tab.move` `{ tab_id, insert_index }`.
    TabMove { tab_id: String, insert_index: i64 },
    /// `workspace.move` `{ workspace_id, insert_index }`.
    WorkspaceMove {
        workspace_id: String,
        insert_index: i64,
    },
    /// `pane.swap` `{ pane_id, direction }`.
    PaneSwap {
        pane_id: String,
        direction: PaneDirection,
    },
    /// `pane.focus_direction` `{ pane_id, direction }`.
    PaneFocus {
        pane_id: String,
        direction: PaneDirection,
    },
    /// `pane.resize` `{ pane_id, direction }` — one herdr resize step
    /// per invocation (issue #1264; the GPUI leg has no canvas chord,
    /// the palette is its reachable path like swap/focus).
    PaneResize {
        pane_id: String,
        direction: PaneDirection,
    },
    /// `equalize_splits` synthesis (issue #1264) — `layout.export` +
    /// per-split `layout.set_split_ratio`; herdr has no dedicated RPC.
    PaneEqualize { pane_id: String },
    /// Last-pane jump (issue #1286) — resolves the session-tracked
    /// `previous_pane_id` at dispatch; no pane_id is bound here because
    /// the target lives in the bridge session, not the canvas model.
    FocusLastPane,
    /// `PaneDetailsDialog` for the pane (context-menu "Details…" —
    /// issue #667; the GPUI host has no context menu so the palette is
    /// the entry point).
    PaneDetails { pane_id: String },
    /// `PaneMessageDialog` — agent panes only (the TS context card
    /// gates `onPrompt` on `pane.agent`).
    PaneMessage { pane_id: String },
    /// `PaneCopyDialog` — "Copy output…".
    PaneCopy { pane_id: String },
    /// `GitSurface` changes+commit workflow for the pane's repo —
    /// the `panel-git` right-panel surface rendered as a dialog.
    OpenGit { pane_id: String },
    /// `rebuildup.git/project` — refresh the pane's
    /// git_branch/git_changes/git_ahead_behind metadata tokens for
    /// other herdr clients (issue #1267; the TS CommandMenu
    /// `git-project-metadata` row).
    ProjectGitMetadata { pane_id: String },
    /// `WorktreesSurface` — the `panel-worktrees` surface rendered as
    /// a dialog.
    OpenWorktrees,
    /// `ConversationsSurface` — the `panel-conversations` surface
    /// rendered as a dialog (issue #716).
    OpenConversations,
    /// `UsageSurface` — the `panel-usage` surface rendered as a
    /// dialog (issue #716).
    OpenUsage,
    /// `HandoffsSurface` — the `panel-handoffs` surface rendered as a
    /// dialog (issue #716).
    OpenHandoffs,
    /// `ArtifactsSurface` — the `panel-artifacts` surface rendered as
    /// a dialog (issue #716).
    OpenArtifacts,
    /// `TextGenSurface` — the `panel-textgen` surface rendered as a
    /// dialog (issue #716).
    OpenTextgen,
    /// `McpSurface` — the `panel-mcp` diagnostics surface rendered as
    /// a dialog (issue #716).
    OpenMcp,
    /// `AutomationsSurface` — the `panel-automations` surface rendered
    /// as a dialog (issue #716).
    OpenAutomations,
    /// `ControlsSurface` — the `panel-controls` surface rendered as a
    /// modal dialog.
    OpenControls,
    /// `SecretsSurface` — the `panel-secrets` surface rendered as a
    /// dialog (issue #716).
    OpenSecrets,
    /// `CheckpointsSurface` — the `panel-checkpoints` surface rendered
    /// as a dialog (issue #716).
    OpenCheckpoints,
    /// `ProjectsSurface` — the `panel-projects` surface rendered as a
    /// dialog (issue #716).
    OpenProjects,
    /// `ProjectScriptsSurface` — the `panel-scripts` surface rendered
    /// as a dialog (issue #716).
    OpenProjectScripts,
    /// `MachinesSurface` — the `panel-machines` surface rendered as a
    /// dialog (issue #716).
    OpenMachines,
    /// `selectWorkspace(machine, workspaceId)`.
    SelectWorkspace {
        machine: String,
        workspace_id: String,
    },
    /// Machine row: ensure session, then select its focused workspace.
    SelectMachine { machine: String },
    /// `setAppearanceMode(mode)`.
    SetAppearance { mode: AppearanceMode },
    /// `panel-*` rows in CommandMenu.tsx open plugin right-panel
    /// surfaces; the GPUI host's generic plugin browser (issue #668)
    /// is the `panel-plugins` equivalent — one docked panel listing
    /// the probed plugins and their `plugin_call` commands.
    OpenPlugins,
    /// T3 `rightPanel.toggle` — show/hide the docked right panel
    /// without discarding its state (issue #636). In the GPUI host
    /// that panel is the Plugins panel, so this flips
    /// `plugin_panel_open` exactly like the topbar toggle.
    TogglePluginsPanel,
}

/// One palette row — `PaletteAction` minus the React `icon` (the GPUI
/// host renders kind badges/text, not lucide icons).
#[derive(Debug, Clone)]
pub struct PaletteAction {
    pub id: String,
    pub label: String,
    pub group: PaletteGroup,
    /// Extra match text (`keywords` in TS); matched case-insensitively
    /// together with `label`.
    pub keywords: String,
    /// Right-aligned keyboard hint, matching T3's palette rows.
    pub shortcut: Option<String>,
    /// Trailing drill-in chevron for items that open a nested surface.
    pub drill_in: bool,
    /// `refocusPane` in CommandMenu.tsx — after `run`, the shell
    /// defers `focusPaneTerminal()` so the *newly* focused pane's
    /// terminal takes keyboard focus (issue #657). Set on the same
    /// rows the TS marks: new-tab, split-right, toggle-zoom,
    /// tab/workspace-adjacent pane ops — see `action()` call sites.
    pub refocus_pane: bool,
    pub command: PaletteCommand,
}

fn action(
    id: &str,
    label: impl Into<String>,
    group: PaletteGroup,
    keywords: &str,
    command: PaletteCommand,
) -> PaletteAction {
    PaletteAction {
        id: id.to_string(),
        label: label.into(),
        group,
        keywords: keywords.to_string(),
        shortcut: None,
        drill_in: false,
        refocus_pane: false,
        command,
    }
}

/// The machine the palette's workspace-scoped actions target — the
/// content machine when a workspace is shown, else the tracked
/// selection (mirrors `useRouteWorkspace().machine`).
fn palette_machine(model: &ShellModel) -> &str {
    model
        .content
        .as_ref()
        .map(|c| c.machine.as_str())
        .unwrap_or(model.selected_machine.as_str())
}

/// `focusedPane` equivalent: the canvas pane herdr marks focused.
fn focused_pane_id(model: &ShellModel) -> Option<String> {
    focused_pane(model).map(|p| p.pane_id.clone())
}

/// The focused canvas pane itself — dialog openers need the full
/// `PaneInfo` (agent flag, ids), not just the id (issue #667).
fn focused_pane(model: &ShellModel) -> Option<&crate::model::CanvasPane> {
    model
        .content
        .as_ref()?
        .canvas
        .iter()
        .find(|p| p.focused)
}

/// Active-tab index within `content.tabs` (the `selected` flag mirrors
/// `active_tab_id`).
fn active_tab_index(model: &ShellModel) -> Option<usize> {
    let content = model.content.as_ref()?;
    content
        .tabs
        .iter()
        .position(|t| Some(&t.tab_id) == content.active_tab_id.as_ref())
}

/// Ordered workspace ids of the machine showing content — the same
/// order `snap.workspaces` feeds the TS move logic (sidebar rows keep
/// snapshot order).
fn content_workspace_ids<'a>(model: &'a ShellModel, machine: &str) -> Vec<&'a str> {
    model
        .sidebar
        .iter()
        .find(|g| g.machine.id == machine)
        .map(|g| {
            g.workspaces
                .iter()
                .map(|w| w.workspace_id.as_str())
                .collect()
        })
        .unwrap_or_default()
}

/// `buildPaletteActions` — the full action list in TS emission order.
/// Workspace-gated entries appear only when content exists; reorder
/// entries follow the same index guards as the TS `insert_index`
/// arithmetic (pre-removal insertion point, issue #115).
/// `has_last_pane` gates the last-pane entry exactly like the TS
/// `lastPaneTarget(machine)` check (issue #1286).
pub fn build_palette_actions(model: &ShellModel, has_last_pane: bool) -> Vec<PaletteAction> {
    let machine = palette_machine(model).to_string();
    let mut list = vec![
        action(
            "new-workspace",
            "New workspace",
            PaletteGroup::Actions,
            "create",
            PaletteCommand::NewWorkspace {
                machine: machine.clone(),
            },
        ),
        {
            let mut a = action(
                "toggle-sidebar",
                "Toggle sidebar",
                PaletteGroup::Actions,
                "sidebar",
                PaletteCommand::ToggleSidebar,
            );
            a.shortcut = shortcuts::sidebar_hint();
            a
        },
        {
            // T3 `rightPanel.toggle` — the persistent show/hide
            // affordance for the docked right panel (issue #636).
            let mut a = action(
                "toggle-plugins-panel",
                "Toggle plugins panel",
                PaletteGroup::Actions,
                "panel plugins right hide show toggle",
                PaletteCommand::TogglePluginsPanel,
            );
            a.shortcut = shortcuts::right_panel_hint();
            a
        },
        {
            
            action(
                "settings",
                "Open settings",
                PaletteGroup::Actions,
                "preferences",
                PaletteCommand::OpenSettings,
            )
        },
        {
            let mut a = action(
                "goto",
                "Go to workspace, tab or pane…",
                PaletteGroup::Actions,
                "jump navigate finder search agent pane tab workspace goto",
                PaletteCommand::OpenGoto,
            );
            a.drill_in = true;
            a
        },
        {
            // "Keyboard shortcuts" — the Electron `onOpenHelp` palette
            // row (issue #1287); opens the same overlay mod+/ toggles.
            let mut a = action(
                "keyboard-shortcuts",
                "Keyboard shortcuts",
                PaletteGroup::Actions,
                "help keys shortcuts overlay bindings",
                PaletteCommand::OpenHelp,
            );
            a.shortcut = shortcuts::help_hint();
            a
        },
    ];

    // TS gates the whole workspace-scoped block on `workspace` being
    // present; `content.workspace_id` is the same condition here.
    if let Some(content) = model.content.as_ref().filter(|c| c.workspace_id.is_some()) {
        let workspace_id = content.workspace_id.clone().unwrap_or_default();
        let focused = focused_pane_id(model);

        // Plugin right-panel surfaces (`panel-git` … `panel-mcp` in
        // CommandMenu.tsx): the TS palette opens one docked surface
        // per plugin contract. The GPUI host lands them all in the
        // generic Plugins panel — probed `plugin_list` entries plus
        // `plugin_call` command invocation (issue #668).
        let mut plugins_row = action(
            "panel-plugins",
            "Plugins",
            PaletteGroup::Actions,
            "plugins extensions panel plugin surfaces plugin_list plugin_call",
            PaletteCommand::OpenPlugins,
        );
        plugins_row.drill_in = true;
        list.push(plugins_row);

        // `refocusPane: true` rows — the TS CommandMenu marks every
        // action that can move keyboard focus to a (new) pane.
        let mut new_tab = action(
            "new-tab",
            "New tab",
            PaletteGroup::Actions,
            "pane tab",
            PaletteCommand::NewTab {
                workspace_id: workspace_id.clone(),
            },
        );
        new_tab.refocus_pane = true;
        list.push(new_tab);
        let mut split_right = action(
            "split-right",
            "Split pane right",
            PaletteGroup::Actions,
            "pane split",
            PaletteCommand::SplitRight {
                pane_id: focused.clone(),
            },
        );
        split_right.refocus_pane = true;
        list.push(split_right);
        let mut toggle_zoom = action(
            "toggle-zoom",
            if content.zoomed {
                "Unzoom pane"
            } else {
                "Zoom pane"
            },
            PaletteGroup::Actions,
            "pane zoom fullscreen",
            PaletteCommand::ToggleZoom {
                pane_id: focused.clone(),
            },
        );
        toggle_zoom.refocus_pane = true;
        list.push(toggle_zoom);

        // Remaining pane/tab lifecycle ops (issue #684) — the same
        // affordances the Electron header buttons + overflow menu
        // expose (`WorkspaceHeader.tsx`): split down, close pane,
        // close tab, and the two rename entries that open the shared
        // rename dialog.
        let mut split_down = action(
            "split-down",
            "Split pane down",
            PaletteGroup::Actions,
            "pane split",
            PaletteCommand::SplitDown {
                pane_id: focused.clone(),
            },
        );
        split_down.refocus_pane = true;
        list.push(split_down);
        let mut close_pane = action(
            "close-pane",
            "Close pane",
            PaletteGroup::Actions,
            "pane close kill terminate",
            PaletteCommand::ClosePane {
                pane_id: focused.clone(),
            },
        );
        close_pane.refocus_pane = true;
        list.push(close_pane);
        if let Some(tab_index) = active_tab_index(model) {
            if let Some(tab) = content.tabs.get(tab_index) {
                let mut close_tab = action(
                    "close-tab",
                    "Close tab",
                    PaletteGroup::Actions,
                    "tab close kill terminate",
                    PaletteCommand::CloseTab {
                        tab_id: tab.tab_id.clone(),
                    },
                );
                close_tab.refocus_pane = true;
                list.push(close_tab);
                list.push(action(
                    "rename-tab",
                    "Rename tab",
                    PaletteGroup::Actions,
                    "tab rename label title",
                    PaletteCommand::RenameTab {
                        tab_id: tab.tab_id.clone(),
                        label: tab.title.clone(),
                        machine: content.machine.clone(),
                    },
                ));
            }
        }
        if let Some(pane) = focused_pane(model) {
            list.push(action(
                "rename-pane",
                "Rename pane",
                PaletteGroup::Actions,
                "pane rename label title",
                PaletteCommand::RenamePane {
                    pane_id: pane.pane_id.clone(),
                    label: pane.title.clone(),
                    machine: content.machine.clone(),
                },
            ));
        }

        // Tab reorder — same guards as TS (`tabIndex >= 0 && len > 1`).
        if let Some(tab_index) = active_tab_index(model) {
            let tab_count = content.tabs.len();
            if tab_count > 1 {
                if let Some(tab_id) = content
                    .tabs
                    .get(tab_index)
                    .map(|t| t.tab_id.clone())
                    .filter(|id| !id.is_empty())
                {
                    if tab_index > 0 {
                        let mut mv = action(
                            "tab-move-left",
                            "Move tab left",
                            PaletteGroup::Actions,
                            "tab reorder drag",
                            PaletteCommand::TabMove {
                                tab_id: tab_id.clone(),
                                insert_index: (tab_index - 1) as i64,
                            },
                        );
                        mv.refocus_pane = true;
                        list.push(mv);
                    }
                    if tab_index < tab_count - 1 {
                        let mut mv = action(
                            "tab-move-right",
                            "Move tab right",
                            PaletteGroup::Actions,
                            "tab reorder drag",
                            PaletteCommand::TabMove {
                                tab_id,
                                insert_index: (tab_index + 2) as i64,
                            },
                        );
                        mv.refocus_pane = true;
                        list.push(mv);
                    }
                }
            }
        }

        // Workspace reorder within its machine.
        let ws_ids = content_workspace_ids(model, &content.machine);
        if ws_ids.len() > 1 {
            if let Some(ws_index) = ws_ids
                .iter()
                .position(|id| Some(*id) == content.workspace_id.as_deref())
            {
                for (dir, label) in [(-1i64, "Move workspace up"), (1i64, "Move workspace down")] {
                    // Pre-removal insert_index: up targets the gap before
                    // the previous row (`wsIndex - 1`), down the gap after
                    // the next row (`wsIndex + 2`) — issue #115.
                    let target = if dir == -1 {
                        ws_index as i64 - 1
                    } else {
                        ws_index as i64 + 2
                    };
                    if target < 0 || target > ws_ids.len() as i64 {
                        continue;
                    }
                    if let Some(workspace_id) = content.workspace_id.clone() {
                        list.push(action(
                            &format!("workspace-move-{dir}"),
                            label,
                            PaletteGroup::Actions,
                            "workspace reorder drag",
                            PaletteCommand::WorkspaceMove {
                                workspace_id,
                                insert_index: target,
                            },
                        ));
                    }
                }
            }
        }

        // Pane swap + geometric focus — guarded on a focused pane and
        // more than one pane in the active tab (`view.tabPanes`).
        if let Some(pane_id) = focused {
            if content.canvas.len() > 1 {
                for direction in PaneDirection::ALL {
                    let mut swap = action(
                        &format!("pane-swap-{}", direction.as_str()),
                        format!("Swap pane {}", direction.as_str()),
                        PaletteGroup::Actions,
                        "pane swap move drag",
                        PaletteCommand::PaneSwap {
                            pane_id: pane_id.clone(),
                            direction,
                        },
                    );
                    swap.refocus_pane = true;
                    list.push(swap);
                    let mut focus = action(
                        &format!("pane-focus-{}", direction.as_str()),
                        format!("Focus pane {}", direction.as_str()),
                        PaletteGroup::Actions,
                        "pane focus navigate arrow keyboard",
                        PaletteCommand::PaneFocus {
                            pane_id: pane_id.clone(),
                            direction,
                        },
                    );
                    focus.refocus_pane = true;
                    list.push(focus);
                    let mut resize = action(
                        &format!("pane-resize-{}", direction.as_str()),
                        format!("Resize pane {}", direction.as_str()),
                        PaletteGroup::Actions,
                        "pane resize split boundary size",
                        PaletteCommand::PaneResize {
                            pane_id: pane_id.clone(),
                            direction,
                        },
                    );
                    resize.refocus_pane = true;
                    list.push(resize);
                }
                // Equalize synthesizes Ghostty equalize_splits
                // (issue #1264): layout.export -> per-split
                // layout.set_split_ratio. Same >1-pane gate as the
                // resize rows.
                let mut equalize = action(
                    "pane-equalize",
                    "Equalize pane sizes",
                    PaletteGroup::Actions,
                    "pane equalize balance split sizes even",
                    PaletteCommand::PaneEqualize {
                        pane_id: pane_id.clone(),
                    },
                );
                equalize.refocus_pane = true;
                list.push(equalize);
            }
        }

        // Last-pane jump (issue #1286) — herdr `LastPane` made
        // reachable; gated on a resolvable previous pane like the TS
        // `lastPaneTarget` check, independent of the current tab's
        // pane count (the target may live in another workspace).
        if has_last_pane {
            let mut last = action(
                "pane-focus-last",
                "Focus last pane",
                PaletteGroup::Actions,
                "pane focus previous last mru back",
                PaletteCommand::FocusLastPane,
            );
            last.shortcut = shortcuts::last_pane_hint();
            last.refocus_pane = true;
            list.push(last);
        }

        // Dialog-suite entries (issue #667) — the TS context menu /
        // context card / right-panel surfaces have no GPUI analogue
        // yet, so the palette is the honest entry point. All gate on
        // the focused pane exactly like the TS `focusedPane &&` rows.
        if let Some(pane) = focused_pane(model) {
            let pane_id = pane.pane_id.clone();
            list.push(action(
                "pane-details",
                "Pane details…",
                PaletteGroup::Actions,
                "details diagnostics process info internal ids",
                PaletteCommand::PaneDetails {
                    pane_id: pane_id.clone(),
                },
            ));
            // `onPrompt` gates on `pane.agent` — same check here.
            let is_agent = pane
                .info
                .agent
                .as_deref()
                .map(|a| !a.is_empty())
                .unwrap_or(false);
            if is_agent {
                list.push(action(
                    "pane-message",
                    "Send message…",
                    PaletteGroup::Actions,
                    "message prompt agent send text",
                    PaletteCommand::PaneMessage {
                        pane_id: pane_id.clone(),
                    },
                ));
            }
            list.push(action(
                "pane-copy",
                "Copy output…",
                PaletteGroup::Actions,
                "copy report transcript scrollback range output",
                PaletteCommand::PaneCopy {
                    pane_id: pane_id.clone(),
                },
            ));
            // `panel-git` — Source Control targets the focused pane's
            // repo (`gitSurface` is null without a focused pane).
            list.push(action(
                "panel-git",
                "Source Control",
                PaletteGroup::Actions,
                "git source control diff status pane repo",
                PaletteCommand::OpenGit {
                    pane_id: pane_id.clone(),
                },
            ));
            // `git-project-metadata` — the TUI pane-context action
            // "Git: project pane metadata"; on-demand token projection,
            // never an automatic side effect (issue #1267).
            let mut project = action(
                "git-project-metadata",
                "Git: project pane metadata",
                PaletteGroup::Actions,
                "git branch changes ahead behind pane metadata tokens plugin project",
                PaletteCommand::ProjectGitMetadata {
                    pane_id: pane_id.clone(),
                },
            );
            project.refocus_pane = true;
            list.push(project);
        }
        // `panel-projects`/`panel-scripts` — machine-scoped like
        // conversations (the registry is host-global).
        list.push(action(
            "panel-projects",
            "Projects",
            PaletteGroup::Actions,
            "projects registry plugin",
            PaletteCommand::OpenProjects,
        ));
        list.push(action(
            "panel-scripts",
            "Project Scripts",
            PaletteGroup::Actions,
            "scripts run project plugin",
            PaletteCommand::OpenProjectScripts,
        ));
        // `panel-worktrees` — workspace-scoped, no pane needed.
        list.push(action(
            "panel-worktrees",
            "Worktrees",
            PaletteGroup::Actions,
            "git worktree branch checkout repo",
            PaletteCommand::OpenWorktrees,
        ));
        // `panel-conversations` — machine-scoped (the content machine,
        // like `palette_machine`), no pane needed.
        list.push(action(
            "panel-conversations",
            "Conversations",
            PaletteGroup::Actions,
            "conversations transcripts sessions history search index plugin",
            PaletteCommand::OpenConversations,
        ));
        // `panel-usage` — same machine scope as conversations.
        list.push(action(
            "panel-usage",
            "Usage",
            PaletteGroup::Actions,
            "usage quota cost tokens divergence plugin",
            PaletteCommand::OpenUsage,
        ));
        // `panel-handoffs` — same machine scope as conversations.
        list.push(action(
            "panel-handoffs",
            "Handoffs",
            PaletteGroup::Actions,
            "handoffs delegation transfer records resume lineage plugin",
            PaletteCommand::OpenHandoffs,
        ));
        // `panel-artifacts` — same machine scope as conversations.
        list.push(action(
            "panel-artifacts",
            "Artifacts",
            PaletteGroup::Actions,
            "artifacts registry files deliver verify gc register plugin",
            PaletteCommand::OpenArtifacts,
        ));
        // `panel-textgen` — same machine scope as conversations.
        list.push(action(
            "panel-textgen",
            "Text Generation",
            PaletteGroup::Actions,
            "textgen generate text git-context providers tasks plugin",
            PaletteCommand::OpenTextgen,
        ));
        // `panel-mcp` — same machine scope as conversations.
        list.push(action(
            "panel-mcp",
            "MCP",
            PaletteGroup::Actions,
            "mcp diagnostics capability tools session access-levels plugin",
            PaletteCommand::OpenMcp,
        ));
        // `panel-automations` — same machine scope as conversations.
        list.push(action(
            "panel-automations",
            "Automations",
            PaletteGroup::Actions,
            "automations scheduled tasks runs reconcile plugin",
            PaletteCommand::OpenAutomations,
        ));
        // `panel-controls` — same machine scope as conversations.
        list.push(action(
            "panel-controls",
            "Controls",
            PaletteGroup::Actions,
            "controls agent command interrupt wait start slash plugin",
            PaletteCommand::OpenControls,
        ));
        // `panel-secrets` — same machine scope as conversations.
        list.push(action(
            "panel-secrets",
            "Secrets",
            PaletteGroup::Actions,
            "secrets bindings resolve inject run infisical provider plugin",
            PaletteCommand::OpenSecrets,
        ));
        // `panel-checkpoints` — same machine scope as conversations.
        list.push(action(
            "panel-checkpoints",
            "Checkpoints",
            PaletteGroup::Actions,
            "checkpoints worktree snapshot restore diff gc prune plugin",
            PaletteCommand::OpenCheckpoints,
        ));
        // `panel-machines` — same machine scope as conversations.
        list.push(action(
            "panel-machines",
            "Machines",
            PaletteGroup::Actions,
            "machines saved remote probe inventory plugin",
            PaletteCommand::OpenMachines,
        ));
    }

    // Workspace rows — one per workspace across machines, snapshot
    // order (sidebar groups already preserve it).
    let multi_machine = model.sidebar.len() > 1;
    for group in &model.sidebar {
        for row in &group.workspaces {
            let label = if multi_machine {
                format!("{} — {}", row.title, group.machine.label)
            } else {
                row.title.clone()
            };
            // TS keywords: `${ws_id} ${machine.label} ${agent_status}
            // ${branch}` — `row.branch` is the resolved branch when the
            // worktree index has one (empty otherwise, matching the TS
            // `?? ''`).
            let keywords = format!(
                "{} {} {} {}",
                row.workspace_id,
                group.machine.label,
                row.agent_status.clone().unwrap_or_default(),
                row.branch.clone().unwrap_or_default()
            );
            list.push(action(
                &format!("ws-{}-{}", group.machine.id, row.workspace_id),
                label,
                PaletteGroup::Workspaces,
                &keywords,
                PaletteCommand::SelectWorkspace {
                    machine: group.machine.id.clone(),
                    workspace_id: row.workspace_id.clone(),
                },
            ));
        }
    }

    // Machine rows.
    for group in &model.sidebar {
        let m = &group.machine;
        list.push(action(
            &format!("mc-{}", m.id),
            format!("Machine: {}", m.label),
            PaletteGroup::Machines,
            &format!("{} {} {}", m.status, m.kind, m.id),
            PaletteCommand::SelectMachine {
                machine: m.id.clone(),
            },
        ));
    }

    // Appearance trio — `setAppearanceMode`.
    for mode in [
        AppearanceMode::Dark,
        AppearanceMode::Light,
        AppearanceMode::System,
    ] {
        list.push(action(
            &format!("theme-{}", mode.label().to_lowercase()),
            format!("Appearance: {}", mode.label()),
            PaletteGroup::Appearance,
            "theme",
            PaletteCommand::SetAppearance { mode },
        ));
    }

    list
}

/// The palette filter — `query.trim().toLowerCase()` then substring
/// `includes` over `label` OR `keywords`; empty query returns all.
/// "No match -> empty result, not error" (capability errors list).
pub fn filter_palette_actions(actions: &[PaletteAction], query: &str) -> Vec<PaletteAction> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return actions.to_vec();
    }
    actions
        .iter()
        .filter(|a| a.label.to_lowercase().contains(&q) || a.keywords.to_lowercase().contains(&q))
        .cloned()
        .collect()
}

/// `groups` in CommandMenu.tsx — `GROUP_ORDER` mapped to filtered
/// items, empty groups dropped.
pub fn palette_groups(actions: Vec<PaletteAction>) -> Vec<(PaletteGroup, Vec<PaletteAction>)> {
    PALETTE_GROUP_ORDER
        .iter()
        .map(|g| {
            (
                *g,
                actions
                    .iter()
                    .filter(|a| a.group == *g)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

/* ------------------------------ go-to --------------------------------- */

/// `MACHINE_STALE_STATUSES` + `machine_stale` live in `model.rs`
/// (shared with the canvas session-state resolver, issue #421);
/// re-exported here so existing `palette::machine_stale` callers and
/// tests keep working.
pub use crate::model::{machine_stale, MACHINE_STALE_STATUSES};

/// One go-to group — `GotoGroup` in GotoDialog.tsx: consecutive rows
/// sharing `machine:workspaceId` under a workspace header.
#[derive(Debug, Clone)]
pub struct GotoGroup {
    pub key: String,
    pub label: String,
    pub rows: Vec<GotoRow>,
}

/// `groupRows` — consecutive rows grouped by workspace; the header is
/// the workspace row's label (or `detail`/key for tab/pane-led groups)
/// with an optional `machineLabel · ` prefix when multi-machine.
pub fn group_goto_rows(rows: Vec<GotoRow>, multi_machine: bool) -> Vec<GotoGroup> {
    let mut groups: Vec<GotoGroup> = Vec::new();
    for row in rows {
        let key = format!("{}:{}", row.machine, row.workspace_id);
        let need_new = groups.last().map(|g| g.key != key).unwrap_or(true);
        if need_new {
            let ws_row = row.kind == GotoKind::Workspace;
            let base = if ws_row {
                row.label.clone()
            } else {
                row.detail.clone().unwrap_or_else(|| key.clone())
            };
            let label = if multi_machine {
                format!("{} · {}", row.machine_label, base)
            } else {
                base
            };
            groups.push(GotoGroup {
                key,
                label,
                rows: Vec::new(),
            });
        }
        groups.last_mut().expect("just pushed").rows.push(row);
    }
    groups
}

/* ------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::build_shell_model;
    use protocol_codec::{MachineInfo, SessionSnapshot};
    use std::collections::HashMap;

    fn machine(id: &str, label: &str, status: &str) -> MachineInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "label": label, "kind": "local",
            "enabled": true, "status": status
        }))
        .unwrap()
    }

    fn two_workspace_model() -> ShellModel {
        let machines = vec![machine("local", "Local", "online")];
        let mut snapshots = HashMap::new();
        let snap: SessionSnapshot = serde_json::from_value(serde_json::json!({
            "version": "22", "protocol": 22,
            "focused_workspace_id": "w1", "focused_tab_id": "w1:t1",
            "focused_pane_id": "w1:p1",
            "workspaces": [
                {"workspace_id": "w1", "label": "ui-a", "number": 1,
                 "agent_status": "working", "focused": true,
                 "pane_count": 2, "tab_count": 2, "active_tab_id": "w1:t1",
                 "worktree": null},
                {"workspace_id": "w2", "label": "ui-b", "number": 2,
                 "agent_status": "idle", "focused": false,
                 "pane_count": 1, "tab_count": 1, "active_tab_id": "w2:t1",
                 "worktree": null}
            ],
            "tabs": [
                {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
                 "agent_status": "working", "focused": true, "pane_count": 2},
                {"tab_id": "w1:t2", "workspace_id": "w1", "label": "", "number": 2,
                 "agent_status": "idle", "focused": false, "pane_count": 0},
                {"tab_id": "w2:t1", "workspace_id": "w2", "label": "", "number": 1,
                 "agent_status": "idle", "focused": true, "pane_count": 1}
            ],
            "panes": [
                {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
                 "agent_status": "working", "focused": true, "revision": 1,
                 "terminal_id": "term-1"},
                {"pane_id": "w1:p2", "tab_id": "w1:t1", "workspace_id": "w1",
                 "agent_status": "idle", "focused": false, "revision": 1,
                 "terminal_id": "term-2"}
            ],
            "agents": [], "layouts": []
        }))
        .unwrap();
        snapshots.insert("local".to_string(), snap);
        build_shell_model(crate::model::ShellModelInput {
            machines: &machines,
            snapshots: &snapshots,
            capabilities: &HashMap::new(),
            machine_errors: &HashMap::new(),
            closed_panes: &HashMap::<String, HashMap<String, String>>::new(),
            selected_machine: "local",
            selected_workspace: None,
            branches: &HashMap::new(),
            organize: &HashMap::new(),
        })
    }

    #[test]
    fn base_actions_always_present() {
        let model = ShellModel::default();
        let actions = build_palette_actions(&model, false);
        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();
        assert!(ids.contains(&"new-workspace"));
        assert!(ids.contains(&"toggle-sidebar"));
        assert!(ids.contains(&"goto"));
        // No workspace -> no workspace-scoped actions.
        assert!(!ids.contains(&"new-tab"));
        assert!(!ids.contains(&"split-right"));
        // Appearance trio always present.
        assert!(ids.contains(&"theme-dark"));
        assert!(ids.contains(&"theme-light"));
        assert!(ids.contains(&"theme-system"));
        // Open settings landed on issue #657.
        assert!(ids.contains(&"settings"));
    }

    #[test]
    fn workspace_actions_follow_ts_guards() {
        let model = two_workspace_model();
        let actions = build_palette_actions(&model, false);
        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();
        for expected in [
            "new-tab",
            "split-right",
            "toggle-zoom",
            "tab-move-right",
            "workspace-move-1",
            "pane-swap-left",
            "pane-swap-right",
            "pane-swap-up",
            "pane-swap-down",
            "pane-focus-left",
            "pane-focus-right",
            "pane-focus-up",
            "pane-focus-down",
            "git-project-metadata",
            "pane-resize-left",
            "pane-resize-right",
            "pane-resize-up",
            "pane-resize-down",
            "pane-equalize",
            "ws-local-w1",
            "ws-local-w2",
            "mc-local",
        ] {
            assert!(ids.contains(&expected), "missing {expected}");
        }
        // Two tabs in w1, active is first -> only "move right".
        assert!(ids.contains(&"tab-move-right"));
        // w1 is first of two workspaces -> only the down target is valid
        // (up would be insert_index -1, skipped like the TS guard).
        assert!(ids.contains(&"workspace-move-1"));
        assert!(!ids.contains(&"workspace-move--1"));
    }

    #[test]
    fn every_emitted_action_has_an_icon() {
        // Issue #861 — the TS `icon:` JSX is ported as
        // `icons::for_palette_action`; an unmapped id would render
        // icon-less, the exact r4 defect.
        for model in [ShellModel::default(), two_workspace_model()] {
            for a in build_palette_actions(&model, false) {
                assert!(
                    crate::icons::for_palette_action(&a.id).is_some(),
                    "no icon for palette action {}",
                    a.id
                );
            }
        }
    }

    #[test]
    fn filter_matches_label_and_keywords() {
        let model = two_workspace_model();
        let actions = build_palette_actions(&model, false);
        let filtered = filter_palette_actions(&actions, "  ZOOM ");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "toggle-zoom");
        // keywords hit: "reorder" matches tab/workspace move rows.
        let reorder = filter_palette_actions(&actions, "reorder");
        assert!(reorder.iter().all(|a| a.id.contains("move")));
        assert!(!reorder.is_empty());
        // Workspace title keyword.
        let by_title = filter_palette_actions(&actions, "ui-b");
        assert!(by_title.iter().any(|a| a.id == "ws-local-w2"));
        // No match -> empty, not error.
        assert!(filter_palette_actions(&actions, "zzz-nomatch").is_empty());
        // Empty query -> everything.
        assert_eq!(filter_palette_actions(&actions, "   ").len(), actions.len());
    }

    #[test]
    fn groups_follow_group_order_and_drop_empty() {
        let model = ShellModel::default();
        let actions = build_palette_actions(&model, false);
        let groups = palette_groups(actions);
        let names: Vec<&str> = groups.iter().map(|(g, _)| g.label()).collect();
        // Default model: Actions + Appearance only.
        assert_eq!(names, vec!["Actions", "Appearance"]);
        for (group, items) in &groups {
            assert!(items.iter().all(|a| a.group == *group));
        }
    }

    #[test]
    fn machine_stale_matches_ts_status_set() {
        for s in MACHINE_STALE_STATUSES {
            assert!(machine_stale(Some(s)));
        }
        assert!(!machine_stale(Some("online")));
        assert!(!machine_stale(Some("connecting")));
        assert!(!machine_stale(None));
    }

    #[test]
    fn group_goto_rows_consecutive_workspaces() {
        // Build synthetic rows directly — grouping is over GotoRow.
        let mk = |id: &str, kind: GotoKind, ws: &str, label: &str, detail: Option<&str>| GotoRow {
            id: id.to_string(),
            kind,
            machine: "local".to_string(),
            machine_label: "Local".to_string(),
            workspace_id: ws.to_string(),
            tab_id: None,
            pane_id: None,
            label: label.to_string(),
            meta: None,
            detail: detail.map(str::to_string),
            agent_kind: None,
            status: None,
            search_text: String::new(),
            current: false,
        };
        let rows = vec![
            mk("ws:local:w1", GotoKind::Workspace, "w1", "ui-a", None),
            mk(
                "tab:w1:t1",
                GotoKind::Tab,
                "w1",
                "Tab 1",
                Some("ui-a / Tab 1"),
            ),
            mk("ws:local:w2", GotoKind::Workspace, "w2", "ui-b", None),
        ];
        let groups = group_goto_rows(rows, false);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].label, "ui-a");
        assert_eq!(groups[0].rows.len(), 2);
        assert_eq!(groups[1].label, "ui-b");
        assert_eq!(groups[1].rows.len(), 1);
        // Multi-machine prefixes the machine label.
        let rows2 = vec![mk("ws:local:w1", GotoKind::Workspace, "w1", "ui-a", None)];
        let g2 = group_goto_rows(rows2, true);
        assert_eq!(g2[0].label, "Local · ui-a");
    }

    #[test]
    fn pane_direction_roundtrip() {
        for d in PaneDirection::ALL {
            assert!(!d.as_str().is_empty());
        }
    }
}
