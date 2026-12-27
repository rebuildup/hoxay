//! Right-click context-menu model (issue #748) — the item lists the
//! TS `ContextMenu` usages build in `WorkspaceSidebar.tsx` (machine
//! group header), `WorkspaceRow.tsx` (workspace row) and
//! `TabStrip.tsx` (tab pill). Everything here is pure data so the menu
//! contents are unit-testable without a window; rendering and dispatch
//! live in `app_view.rs`.
//!
//! Honesty boundary: items map onto RPCs/flows the shell already
//! issues — `machine_connect`/`machine_disconnect` client frames,
//! `workspace.create`/`workspace.close`/`workspace.rename`,
//! `tab.focus`/`tab.move`/`tab.close`/`tab.rename`, selection changes
//! and the clipboard. No new RPC surface is introduced.

use crate::icons::UiIcon;
use crate::model::{CanvasPane, ContentModel, MachineModel, TabRow, WorkspaceRow};

/// What activating a menu row does — resolved by
/// [`crate::app_view::AppView::run_context_action`] into the same
/// calls the palette/`on_click` paths make.
#[derive(Debug, Clone, PartialEq)]
pub enum ContextMenuAction {
    /// `machine_connect` client frame.
    MachineConnect { machine: String },
    /// `machine_disconnect` client frame.
    MachineDisconnect { machine: String },
    /// `workspace.create { focus: true }` + return to default route —
    /// `newWorkspaceOn(machine.id)` in WorkspaceSidebar.tsx.
    NewWorkspace { machine: String },
    /// Workspace row "Focus" — `selectWorkspace` + focus handoff.
    FocusWorkspace {
        machine: String,
        workspace_id: String,
    },
    /// Workspace row "Rename…" — opens the shared rename dialog
    /// (`RenameKind::Workspace` → `workspace.rename`).
    RenameWorkspace {
        machine: String,
        workspace_id: String,
        label: String,
    },
    /// Workspace row "Copy workspace ID" — clipboard write of the
    /// internal id (the TS comment: IDs stay out of the default UI;
    /// the context menu is where they can be inspected).
    CopyWorkspaceId { workspace_id: String },
    /// Workspace row "Close" (destructive) — the `requestClose` flow:
    /// confirm dialog when the setting is on and panes remain, else
    /// `workspace.close` directly.
    CloseWorkspace {
        machine: String,
        workspace_id: String,
        title: String,
        pane_count: usize,
    },
    /// Tab "Focus tab" — `tab.focus` + focus handoff (`requestFocusHandoff`).
    FocusTab { machine: String, tab_id: String },
    /// Tab "Rename…" — `RenameKind::Tab` → `tab.rename`.
    RenameTab {
        machine: String,
        tab_id: String,
        label: String,
    },
    /// Tab "Move left/right" — `tab.move { tab_id, insert_index }`
    /// with the TS pre-removal insertion index.
    TabMove {
        machine: String,
        tab_id: String,
        insert_index: i64,
    },
    /// Tab "Close tab" (destructive) — `tab.close { tab_id }`.
    CloseTab { machine: String, tab_id: String },
    /// Topbar ⋯ "Split right/down" — `pane.split { direction,
    /// target_pane_id, focus: true }` (WorkspaceHeader icon buttons
    /// and menu items share this dispatch).
    PaneSplit {
        machine: String,
        pane_id: String,
        direction: String,
    },
    /// Topbar ⋯ "Swap pane" — `pane.swap { pane_id, direction:
    /// "right" }` verbatim from WorkspaceHeader.tsx.
    PaneSwap { machine: String, pane_id: String },
    /// Topbar ⋯ "Focus next pane" — the reading-order successor is
    /// resolved when the menu is built (`nextPaneInReadingOrder`
    /// port), so the action carries the concrete target.
    PaneFocus { machine: String, pane_id: String },
    /// Topbar ⋯ "Close pane" — `pane.close { pane_id }`.
    PaneClose { machine: String, pane_id: String },
    /// Topbar ⋯ "Zoom"/"Unzoom" — `pane.zoom { pane_id }`.
    PaneZoom { machine: String, pane_id: String },
    /// Topbar ⋯ / pane right-click "Clear pane" — `pane.clear
    /// { pane_id }` (screen+scrollback, issue #1285).
    PaneClear { machine: String, pane_id: String },
    /// Topbar ⋯ / pane right-click "Edit scrollback" —
    /// `pane.edit_scrollback { pane_id }` (issue #1280). The server only
    /// opens the editor for the workspace's focused pane, so dispatch
    /// focuses the pane first.
    PaneEditScrollback { machine: String, pane_id: String },
    /// Pane right-click "Send right-clicks to pane" / "Use Herdr
    /// right-click menu" — `pane.input.set { pane_id, right_click }`
    /// (issue #1282). `right_click` is the absolute wire target
    /// resolved from the client-tracked toggle state: `PaneInfo` has
    /// no read-back (upstream herdrdev/herdr#6426).
    PaneRightClickPassthrough {
        machine: String,
        pane_id: String,
        passthrough: bool,
    },
    /// Topbar ⋯ "Rename pane…" — `RenameKind::Pane` → `pane.rename`
    /// (the TS `setRename({ kind: "pane", … })` row).
    RenamePane {
        machine: String,
        pane_id: String,
        label: String,
    },
    /// Topbar ⋯ "Prompt agent…"/"Send text to pane…" —
    /// `PaneMessageDialog` for the focused pane.
    PaneMessage { pane_id: String },
    /// Topbar ⋯ "Details…" — `PaneDetailsDialog` for the focused
    /// pane.
    PaneDetails { pane_id: String },
    /// Pane right-click "Copy output…" — `PaneCopyDialog` for the
    /// clicked pane (`WorkspaceCanvas.tsx` `onCopy`).
    PaneCopy { pane_id: String },
    /// Topbar ⋯ right-panel surface rows — the `openPanelSurface`
    /// items of WorkspaceHeader.tsx; each GPUI dialog is the host's
    /// rendering of that surface.
    OpenPanel { surface: PanelSurface },
    /// Docked-panel "+" / "Open a surface" rows (issue #806) — opens
    /// the surface as a tab in the current workspace's panel scope.
    DockedSurface {
        surface: crate::right_panel::DockedSurface,
    },
    /// Docked-panel hide button — `setPanelOpen(scope, false)`; tabs
    /// are kept like upstream.
    HideRightPanel,
    /// Agents shelf row "Focus" — `AgentRow.tsx` `focusAgent`:
    /// `requestFocusHandoff` + `selectWorkspace` + `pane.focus`.
    FocusAgent {
        machine: String,
        workspace_id: Option<String>,
        pane_id: String,
    },
    /// Agents shelf row "Details…" — `PaneDetailsDialog` for the
    /// entry's pane on its own machine (the TS `agentDetails` state).
    AgentDetails { machine: String, pane_id: String },
    /// Agents shelf row organize mutations (issue #808) —
    /// `inboxOrganize` plugin calls; the projection refreshes from the
    /// plugin's own `list` afterwards.
    AgentOrganize {
        machine: String,
        pane_id: String,
        action: AgentOrganizeMenuAction,
        snooze_spec: Option<String>,
    },
    /// Agents shelf row "Copy pane ID".
    CopyPaneId { pane_id: String },
}

/// `AgentOrganizeAction` in AgentRow.tsx — the plugin-backed shelf
/// mutations (`settle`/`snooze`/`restore` argv shapes live in
/// `inbox::organize_args`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOrganizeMenuAction {
    Settle,
    Snooze,
    Restore,
}

/// The `inboxReady`/`inboxReason` props pair — resolved live from the
/// app-wide inbox store when the menu opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxMenuGate {
    /// `status.kind === "ready"` — organize actions are live.
    Ready,
    /// Not ready — `Some(reason)` for an `unavailable` status;
    /// `None` covers `loading` and the `error` fallback (the TS
    /// `inboxReason ?? "error"` → "inbox unavailable" label).
    Unavailable(Option<crate::inbox::InboxUnavailableReason>),
}

/// The right-panel surfaces the WorkspaceHeader ⋯ menu opens —
/// `RightPanelSurface["kind"]` minus `machines` (the GPUI host has no
/// machines-management surface yet; the sidebar machine rows and
/// `MachineDialog` cover add/connect/remove today).
#[derive(Debug, Clone, PartialEq)]
pub enum PanelSurface {
    /// `panel-git` scoped to a pane (`git:<pane_id>`).
    Git { pane_id: Option<String> },
    /// `panel-scripts`.
    Scripts,
    /// `panel-worktrees`.
    Worktrees,
    /// `panel-projects`.
    Projects,
    /// `panel-checkpoints` (optionally pane-scoped upstream; the
    /// GPUI dialog is machine-scoped).
    Checkpoints { pane_id: Option<String> },
    /// `panel-automations`.
    Automations,
    /// `panel-conversations`.
    Conversations,
    /// `panel-usage`.
    Usage,
    /// `panel-artifacts`.
    Artifacts,
    /// `panel-handoffs`.
    Handoffs,
    /// `panel-controls`.
    Controls,
    /// `panel-textgen`.
    Textgen,
    /// `panel-secrets`.
    Secrets,
    /// `panel-mcp`.
    Mcp,
}

impl PanelSurface {
    /// `SURFACE_ICONS` in `RightPanel.tsx` — the tab/menu glyph for
    /// each docked surface kind.
    pub fn icon(&self) -> UiIcon {
        match self {
            PanelSurface::Git { .. } => UiIcon::FolderGit2,
            PanelSurface::Projects => UiIcon::FolderKanban,
            PanelSurface::Scripts => UiIcon::SquarePlay,
            PanelSurface::Checkpoints { .. } => UiIcon::History,
            PanelSurface::Worktrees => UiIcon::GitBranch,
            PanelSurface::Automations => UiIcon::CalendarClock,
            PanelSurface::Conversations => UiIcon::MessagesSquare,
            PanelSurface::Usage => UiIcon::Gauge,
            PanelSurface::Artifacts => UiIcon::Package,
            PanelSurface::Handoffs => UiIcon::ArrowLeftRight,
            PanelSurface::Controls => UiIcon::Bot,
            PanelSurface::Textgen => UiIcon::Sparkles,
            PanelSurface::Secrets => UiIcon::KeyRound,
            PanelSurface::Mcp => UiIcon::Plug,
        }
    }
}

/// One rendered menu row. `separator` rows carry no action/label —
/// they exist so builders can express `ContextMenuSeparator`.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenuItem {
    /// Stable id — doubles as the `contextmenu.item.<id>` debug selector.
    pub id: &'static str,
    pub label: String,
    pub destructive: bool,
    pub disabled: bool,
    pub separator: bool,
    pub action: Option<ContextMenuAction>,
    /// Leading lucide glyph — every TS `ContextMenuItem`/`DropdownMenuItem`
    /// carries one (`<XIcon /> Label`); `None` only for flattened
    /// submenu leaves that have no upstream icon (issue #863).
    pub icon: Option<UiIcon>,
}

fn item(id: &'static str, label: &str, action: ContextMenuAction) -> ContextMenuItem {
    ContextMenuItem {
        id,
        label: label.to_string(),
        destructive: false,
        disabled: false,
        separator: false,
        action: Some(action),
        icon: None,
    }
}

/// Attach the leading glyph — call on the built row so `disabled(...)`
/// wrapping keeps it.
fn iconed(mut it: ContextMenuItem, icon: UiIcon) -> ContextMenuItem {
    it.icon = Some(icon);
    it
}

fn destructive(id: &'static str, label: &str, action: ContextMenuAction) -> ContextMenuItem {
    ContextMenuItem {
        destructive: true,
        ..item(id, label, action)
    }
}

fn disabled(mut it: ContextMenuItem, d: bool) -> ContextMenuItem {
    it.disabled = d;
    it
}

/// A non-separator row whose action may be absent — the ⋯ menu lists
/// pane rows even when no focused pane resolves a target (the TS
/// `disabled={!focusedPane}` rows).
fn opt_item(
    id: &'static str,
    label: &str,
    action: Option<ContextMenuAction>,
    disabled: bool,
) -> ContextMenuItem {
    ContextMenuItem {
        id,
        label: label.to_string(),
        destructive: false,
        disabled,
        separator: false,
        action,
        icon: None,
    }
}

fn separator() -> ContextMenuItem {
    ContextMenuItem {
        id: "",
        label: String::new(),
        destructive: false,
        disabled: false,
        separator: true,
        action: None,
        icon: None,
    }
}

/* ------------------------------ machine ------------------------------- */

/// The connect/disconnect entry for a machine — the same
/// `machineConnectAction` decision the settings Machines row makes
/// (local cannot disconnect; online/connecting/reconnecting offers
/// Disconnect; disabled rows offer nothing; the rest Connect/Reconnect).
fn machine_connect_item(m: &MachineModel) -> Option<ContextMenuItem> {
    let machine = m.id.clone();
    if m.kind == "local" {
        return None;
    }
    if matches!(m.status.as_str(), "online" | "connecting" | "reconnecting") {
        Some(iconed(
            item(
                "machine.disconnect",
                "Disconnect",
                ContextMenuAction::MachineDisconnect { machine },
            ),
            UiIcon::Unplug,
        ))
    } else if !m.enabled {
        None
    } else {
        let label = if m.status != "offline" {
            "Reconnect"
        } else {
            "Connect"
        };
        Some(iconed(
            item(
                "machine.connect",
                label,
                ContextMenuAction::MachineConnect { machine },
            ),
            UiIcon::Wifi,
        ))
    }
}

/// Machine group-header menu — `WorkspaceSidebar.tsx` `MachineFolder`
/// context menu: connect state action, then "New workspace here".
pub fn machine_menu(m: &MachineModel) -> Vec<ContextMenuItem> {
    let mut items = Vec::new();
    if let Some(connect) = machine_connect_item(m) {
        items.push(connect);
    }
    items.push(iconed(
        item(
            "machine.new-workspace",
            "New workspace here",
            ContextMenuAction::NewWorkspace {
                machine: m.id.clone(),
            },
        ),
        UiIcon::SquarePen,
    ));
    items
}

/* ----------------------------- workspace ------------------------------ */

/// Workspace row menu — `WorkspaceRow.tsx`: Focus / Rename… /
/// New workspace here / Copy workspace ID / — / Close (destructive).
pub fn workspace_menu(row: &WorkspaceRow) -> Vec<ContextMenuItem> {
    let machine = row.machine.clone();
    let workspace_id = row.workspace_id.clone();
    vec![
        iconed(
            item(
                "ws.focus",
                "Focus",
                ContextMenuAction::FocusWorkspace {
                    machine: machine.clone(),
                    workspace_id: workspace_id.clone(),
                },
            ),
            UiIcon::MousePointerClick,
        ),
        iconed(
            item(
                "ws.rename",
                "Rename…",
                ContextMenuAction::RenameWorkspace {
                    machine: machine.clone(),
                    workspace_id: workspace_id.clone(),
                    label: row.title.clone(),
                },
            ),
            UiIcon::Pencil,
        ),
        iconed(
            item(
                "ws.new-workspace",
                "New workspace here",
                ContextMenuAction::NewWorkspace {
                    machine: machine.clone(),
                },
            ),
            UiIcon::SquarePen,
        ),
        iconed(
            item(
                "ws.copy-id",
                "Copy workspace ID",
                ContextMenuAction::CopyWorkspaceId {
                    workspace_id: workspace_id.clone(),
                },
            ),
            UiIcon::Copy,
        ),
        separator(),
        iconed(
            destructive(
                "ws.close",
                "Close",
                ContextMenuAction::CloseWorkspace {
                    machine,
                    workspace_id,
                    title: row.title.clone(),
                    pane_count: row.pane_count,
                },
            ),
            UiIcon::X,
        ),
    ]
}

/* -------------------------------- tab --------------------------------- */

/// Tab-strip pill menu — `TabStrip.tsx`: Focus tab (disabled on the
/// selected tab) / Rename… / Move left / Move right (edge-disabled,
/// TS `insert_index` arithmetic) / — / Close tab (destructive).
pub fn tab_menu(content: &ContentModel, tab: &TabRow, index: usize) -> Vec<ContextMenuItem> {
    let machine = content.machine.clone();
    let tab_id = tab.tab_id.clone();
    let last = index + 1 >= content.tabs.len();
    vec![
        iconed(
            disabled(
                item(
                    "tab.focus",
                    "Focus tab",
                    ContextMenuAction::FocusTab {
                        machine: machine.clone(),
                        tab_id: tab_id.clone(),
                    },
                ),
                tab.selected,
            ),
            UiIcon::MousePointerClick,
        ),
        iconed(
            item(
                "tab.rename",
                "Rename…",
                ContextMenuAction::RenameTab {
                    machine: machine.clone(),
                    tab_id: tab_id.clone(),
                    label: tab.title.clone(),
                },
            ),
            UiIcon::Pencil,
        ),
        iconed(
            disabled(
                item(
                    "tab.move-left",
                    "Move left",
                    ContextMenuAction::TabMove {
                        machine: machine.clone(),
                        tab_id: tab_id.clone(),
                        insert_index: (index as i64) - 1,
                    },
                ),
                index == 0,
            ),
            UiIcon::ChevronLeft,
        ),
        iconed(
            disabled(
                item(
                    "tab.move-right",
                    "Move right",
                    ContextMenuAction::TabMove {
                        machine,
                        tab_id,
                        insert_index: index as i64 + 2,
                    },
                ),
                last,
            ),
            UiIcon::ChevronRight,
        ),
        separator(),
        iconed(
            destructive(
                "tab.close",
                "Close tab",
                ContextMenuAction::CloseTab {
                    machine: content.machine.clone(),
                    tab_id: tab.tab_id.clone(),
                },
            ),
            UiIcon::X,
        ),
    ]
}

/* -------------------------------- agent -------------------------------- */

/// Agents shelf row context menu — `AgentRow.tsx` `ContextMenuContent`:
/// Focus, Details…, the plugin-backed organize block (ADR-0011 §10 —
/// a disabled reason row when no usable inbox plugin, never a silent
/// local write), and Copy pane ID. The TS `Snooze` submenu flattens
/// to preset rows — the GPUI menu has no submenus.
pub fn agent_menu(
    machine: &str,
    workspace_id: Option<&str>,
    pane_id: &str,
    has_pane_info: bool,
    shelf: Option<&'static str>,
    inbox: InboxMenuGate,
) -> Vec<ContextMenuItem> {
    let mut items = vec![iconed(
        item(
            "agent.focus",
            "Focus",
            ContextMenuAction::FocusAgent {
                machine: machine.to_string(),
                workspace_id: workspace_id.map(str::to_string),
                pane_id: pane_id.to_string(),
            },
        ),
        UiIcon::MousePointerClick,
    )];
    if has_pane_info {
        items.push(iconed(
            item(
                "agent.details",
                "Details…",
                ContextMenuAction::AgentDetails {
                    machine: machine.to_string(),
                    pane_id: pane_id.to_string(),
                },
            ),
            UiIcon::Info,
        ));
    }
    items.push(separator());
    match inbox {
        InboxMenuGate::Unavailable(reason) => {
            use crate::inbox::InboxUnavailableReason as R;
            let label = match reason {
                Some(R::NotInstalled) => "inbox plugin not installed",
                Some(R::Disabled) => "inbox plugin disabled",
                Some(R::Incompatible) => "inbox contract incompatible",
                Some(R::Unreachable) => "inbox host unreachable",
                _ => "inbox unavailable",
            };
            items.push(ContextMenuItem {
                id: "agent.organize.unavailable",
                label: label.to_string(),
                destructive: false,
                disabled: true,
                separator: false,
                action: None,
                icon: None,
            });
        }
        InboxMenuGate::Ready => {
            let organize = |id: &'static str,
                            label: &str,
                            icon: Option<UiIcon>,
                            action: AgentOrganizeMenuAction,
                            spec: Option<&'static str>| ContextMenuItem {
                id,
                label: label.to_string(),
                destructive: false,
                disabled: false,
                separator: false,
                action: Some(ContextMenuAction::AgentOrganize {
                    machine: machine.to_string(),
                    pane_id: pane_id.to_string(),
                    action,
                    snooze_spec: spec.map(str::to_string),
                }),
                icon,
            };
            if shelf.is_some() {
                items.push(organize(
                    "agent.organize.restore",
                    "Restore",
                    Some(UiIcon::RotateCcw),
                    AgentOrganizeMenuAction::Restore,
                    None,
                ));
            }
            if shelf != Some("snoozed") {
                items.push(organize(
                    "agent.organize.settle",
                    "Settle",
                    Some(UiIcon::CheckCheck),
                    AgentOrganizeMenuAction::Settle,
                    None,
                ));
            }
            if shelf != Some("settled") {
                // The TS `Snooze` submenu's preset leaves carry no icon;
                // the flattened GPUI rows mirror that (`icon: None`).
                for (id, label, spec) in [
                    ("agent.organize.snooze.1h", "Snooze 1 hour", "+1h"),
                    ("agent.organize.snooze.1d", "Snooze 1 day", "+1d"),
                    ("agent.organize.snooze.1w", "Snooze 1 week", "+7d"),
                ] {
                    items.push(organize(
                        id,
                        label,
                        None,
                        AgentOrganizeMenuAction::Snooze,
                        Some(spec),
                    ));
                }
            }
        }
    }
    items.push(separator());
    items.push(iconed(
        item(
            "agent.copy_pane_id",
            "Copy pane ID",
            ContextMenuAction::CopyPaneId {
                pane_id: pane_id.to_string(),
            },
        ),
        UiIcon::Copy,
    ));
    // `AgentRow.tsx` second clipboard row — the workspace id copy sits
    // next to the pane id copy; absent only when the row carries no
    // workspace id.
    if let Some(workspace_id) = workspace_id {
        items.push(iconed(
            item(
                "agent.copy_workspace_id",
                "Copy workspace ID",
                ContextMenuAction::CopyWorkspaceId {
                    workspace_id: workspace_id.to_string(),
                },
            ),
            UiIcon::Copy,
        ));
    }
    items
}

/* ------------------------------ topbar pane menu ------------------------ */

/// `nextPaneInReadingOrder` port — sort by layout rect (y, then x)
/// and advance circularly. `CanvasPane::frame` carries the same
/// fractional rect herdr's `PaneLayoutSnapshot` provides upstream.
fn next_pane_in_reading_order(
    panes: &[crate::model::CanvasPane],
    focused_pane_id: &str,
) -> Option<String> {
    if panes.len() < 2 {
        return None;
    }
    let mut ordered: Vec<&crate::model::CanvasPane> = panes.iter().collect();
    ordered.sort_by(|a, b| {
        a.frame
            .1
            .partial_cmp(&b.frame.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                a.frame
                    .0
                    .partial_cmp(&b.frame.0)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    let index = ordered
        .iter()
        .position(|p| p.pane_id == focused_pane_id)?;
    Some(ordered[(index + 1) % ordered.len()].pane_id.clone())
}

/// WorkspaceHeader ⋯ overflow menu — the full item list of
/// `WorkspaceHeader.tsx` `DropdownMenuContent`: split right/down,
/// swap/focus-next/close pane, zoom, rename tab/pane, message,
/// details, the right-panel surface rows, then close tab. Surface
/// dialogs resolve through the same `open_*_dialog` entry points the
/// palette `Open*` commands use; the upstream `machines` surface has
/// no GPUI host yet and is omitted (see [`PanelSurface`]).
pub fn pane_menu(
    content: &crate::model::ContentModel,
    active_tab: Option<&crate::model::TabRow>,
) -> Vec<ContextMenuItem> {
    let machine = content.machine.clone();
    let focused = content.canvas.iter().find(|p| p.focused);
    let pane_id = focused.map(|p| p.pane_id.clone());
    let has_pane = pane_id.is_some();
    let pane_count = content.canvas.len();
    let zoomed = content.zoomed;
    let mut items = Vec::new();
    // Pane ops stay listed but disabled without a focused pane —
    // `disabled={!focusedPane}` on every pane row upstream. Actions
    // are `Option` because a row can be enabled-by-count yet lack a
    // resolvable target (e.g. focus-next with no focused pane).
    let pane_act = |make: &dyn Fn(String) -> ContextMenuAction| {
        pane_id.clone().map(make)
    };
    items.push(iconed(
        opt_item(
            "pane.split-right",
            "Split right",
            pane_act(&|pid| ContextMenuAction::PaneSplit {
                machine: machine.clone(),
                pane_id: pid,
                direction: "right".to_string(),
            }),
            !has_pane,
        ),
        UiIcon::Columns2,
    ));
    items.push(iconed(
        opt_item(
            "pane.split-down",
            "Split down",
            pane_act(&|pid| ContextMenuAction::PaneSplit {
                machine: machine.clone(),
                pane_id: pid,
                direction: "down".to_string(),
            }),
            !has_pane,
        ),
        UiIcon::Rows2,
    ));
    items.push(separator());
    items.push(iconed(
        opt_item(
            "pane.swap",
            "Swap pane",
            pane_act(&|pid| ContextMenuAction::PaneSwap {
                machine: machine.clone(),
                pane_id: pid,
            }),
            !has_pane || pane_count < 2,
        ),
        UiIcon::SquareSplitHorizontal,
    ));
    let next = pane_id
        .as_deref()
        .and_then(|pid| next_pane_in_reading_order(&content.canvas, pid));
    let next_disabled = pane_count < 2 || next.is_none();
    items.push(iconed(
        opt_item(
            "pane.focus-next",
            "Focus next pane",
            next.map(|pid| ContextMenuAction::PaneFocus {
                machine: machine.clone(),
                pane_id: pid,
            }),
            next_disabled,
        ),
        UiIcon::Focus,
    ));
    items.push(iconed(
        opt_item(
            "pane.close",
            "Close pane",
            pane_act(&|pid| ContextMenuAction::PaneClose {
                machine: machine.clone(),
                pane_id: pid,
            }),
            !has_pane,
        ),
        UiIcon::X,
    ));
    items.push(iconed(
        ContextMenuItem {
            destructive: true,
            ..opt_item(
                "pane.clear",
                "Clear pane",
                pane_act(&|pid| ContextMenuAction::PaneClear {
                    machine: machine.clone(),
                    pane_id: pid,
                }),
                !has_pane,
            )
        },
        UiIcon::Eraser,
    ));
    items.push(separator());
    items.push(iconed(
        opt_item(
            "pane.zoom",
            if zoomed { "Unzoom" } else { "Zoom" },
            pane_act(&|pid| ContextMenuAction::PaneZoom {
                machine: machine.clone(),
                pane_id: pid,
            }),
            !has_pane,
        ),
        // `WorkspaceHeader.tsx`: `zoomed ? <Minimize2/> : <Maximize2/>`.
        if zoomed {
            UiIcon::Minimize2
        } else {
            UiIcon::Maximize2
        },
    ));
    // Rename/message/details group — no separator after Zoom, per
    // the TS menu; all three are `disabled={!focusedPane}` upstream.
    if let Some(tab) = active_tab {
        items.push(iconed(
            opt_item(
                "tab.rename",
                "Rename tab",
                Some(ContextMenuAction::RenameTab {
                    machine: machine.clone(),
                    tab_id: tab.tab_id.clone(),
                    label: tab.title.clone(),
                }),
                false,
            ),
            UiIcon::Pencil,
        ));
    }
    items.push(iconed(
        opt_item(
            "pane.rename",
            "Rename pane",
            focused.map(|p| ContextMenuAction::RenamePane {
                machine: machine.clone(),
                pane_id: p.pane_id.clone(),
                label: p.title.clone(),
            }),
            !has_pane,
        ),
        UiIcon::Pencil,
    ));
    items.push(iconed(
        opt_item(
            "pane.edit_scrollback",
            "Edit scrollback",
            focused.map(|p| ContextMenuAction::PaneEditScrollback {
                machine: machine.clone(),
                pane_id: p.pane_id.clone(),
            }),
            !has_pane,
        ),
        UiIcon::ScrollText,
    ));
    items.push(iconed(
        opt_item(
            "pane.message",
            if focused.map(|p| p.info.agent.is_some()).unwrap_or(false) {
                "Prompt agent…"
            } else {
                "Send text to pane…"
            },
            focused.map(|p| ContextMenuAction::PaneMessage {
                pane_id: p.pane_id.clone(),
            }),
            !has_pane,
        ),
        UiIcon::MessageSquareText,
    ));
    items.push(iconed(
        opt_item(
            "pane.details",
            "Details…",
            focused.map(|p| ContextMenuAction::PaneDetails {
                pane_id: p.pane_id.clone(),
            }),
            !has_pane,
        ),
        UiIcon::Info,
    ));
    items.push(separator());
    // Right-panel surface rows — `openPanelSurface` order, icons per
    // the `WorkspaceHeader.tsx` `DropdownMenuItem` glyphs.
    let surfaces: &[(&str, &str, UiIcon, PanelSurface)] = &[
        (
            "panel.git",
            "Source Control",
            UiIcon::FolderGit2,
            PanelSurface::Git {
                pane_id: pane_id.clone(),
            },
        ),
        (
            "panel.scripts",
            "Project Scripts",
            UiIcon::SquarePlay,
            PanelSurface::Scripts,
        ),
        (
            "panel.worktrees",
            "Worktrees",
            UiIcon::GitBranch,
            PanelSurface::Worktrees,
        ),
        (
            "panel.projects",
            "Projects",
            UiIcon::FolderKanban,
            PanelSurface::Projects,
        ),
        (
            "panel.checkpoints",
            "Checkpoints",
            UiIcon::History,
            PanelSurface::Checkpoints { pane_id: None },
        ),
        (
            "panel.automations",
            "Automations",
            UiIcon::CalendarClock,
            PanelSurface::Automations,
        ),
        (
            "panel.conversations",
            "Conversations",
            UiIcon::MessagesSquare,
            PanelSurface::Conversations,
        ),
        ("panel.usage", "Usage", UiIcon::Gauge, PanelSurface::Usage),
        (
            "panel.artifacts",
            "Artifacts",
            UiIcon::Package,
            PanelSurface::Artifacts,
        ),
        (
            "panel.handoffs",
            "Handoffs",
            UiIcon::ArrowLeftRight,
            PanelSurface::Handoffs,
        ),
        ("panel.controls", "Controls", UiIcon::Bot, PanelSurface::Controls),
        (
            "panel.textgen",
            "Text Generation",
            UiIcon::Sparkles,
            PanelSurface::Textgen,
        ),
        ("panel.secrets", "Secrets", UiIcon::KeyRound, PanelSurface::Secrets),
        ("panel.mcp", "MCP", UiIcon::Plug, PanelSurface::Mcp),
    ];
    for &(id, label, icon, ref surface) in surfaces {
        // Source Control is the only pane-gated surface upstream.
        let gated = matches!(surface, PanelSurface::Git { .. });
        items.push(iconed(
            disabled(
                item(id, label, ContextMenuAction::OpenPanel {
                    surface: surface.clone(),
                }),
                gated && !has_pane,
            ),
            icon,
        ));
    }
    if let Some(tab) = active_tab {
        items.push(iconed(
            item(
                "tab.close",
                "Close tab",
                ContextMenuAction::CloseTab {
                    machine: content.machine.clone(),
                    tab_id: tab.tab_id.clone(),
                },
            ),
            UiIcon::X,
        ));
    }
    items
}

/* ------------------------- pane right-click ---------------------------- */

/// Pane-surface right-click menu — `WorkspaceCanvas.tsx`
/// `ContextMenuContent` inside `PaneSurface` (issue #863). This is a
/// *different* item set from the topbar ⋯ overflow ([`pane_menu`]):
/// Focus / Split right / Split down / — / Zoom / right-click
/// passthrough toggle / Details… / Copy output… / Edit scrollback /
/// — / Clear pane / Close pane (destructive). Every row acts on the
/// *clicked* pane (`pane.pane_id`), not the focused one; upstream has
/// no disabled gating on this menu.
pub fn pane_context_menu(
    content: &ContentModel,
    pane: &CanvasPane,
    right_click_passthrough: bool,
) -> Vec<ContextMenuItem> {
    let machine = content.machine.clone();
    let pane_id = pane.pane_id.clone();
    let zoomed = content.zoomed;
    vec![
        iconed(
            item(
                "pane.rc-focus",
                "Focus",
                ContextMenuAction::PaneFocus {
                    machine: machine.clone(),
                    pane_id: pane_id.clone(),
                },
            ),
            UiIcon::MousePointerClick,
        ),
        iconed(
            item(
                "pane.rc-split-right",
                "Split right",
                ContextMenuAction::PaneSplit {
                    machine: machine.clone(),
                    pane_id: pane_id.clone(),
                    direction: "right".to_string(),
                },
            ),
            UiIcon::Columns2,
        ),
        iconed(
            item(
                "pane.rc-split-down",
                "Split down",
                ContextMenuAction::PaneSplit {
                    machine: machine.clone(),
                    pane_id: pane_id.clone(),
                    direction: "down".to_string(),
                },
            ),
            UiIcon::Rows2,
        ),
        separator(),
        // `<Maximize2 /> {zoomed ? "Unzoom" : "Zoom"}` — the right-click
        // menu keeps the Maximize2 glyph in both states upstream.
        iconed(
            item(
                "pane.rc-zoom",
                if zoomed { "Unzoom" } else { "Zoom" },
                ContextMenuAction::PaneZoom {
                    machine: machine.clone(),
                    pane_id: pane_id.clone(),
                },
            ),
            UiIcon::Maximize2,
        ),
        // Issue #1282 — herdr's pane-menu passthrough toggle; the label
        // mirrors `context_menu.rs` upstream and the state is
        // client-tracked (no `PaneInfo` read-back).
        iconed(
            item(
                "pane.rc-right-click",
                if right_click_passthrough {
                    "Use Herdr right-click menu"
                } else {
                    "Send right-clicks to pane"
                },
                ContextMenuAction::PaneRightClickPassthrough {
                    machine: machine.clone(),
                    pane_id: pane_id.clone(),
                    passthrough: !right_click_passthrough,
                },
            ),
            UiIcon::Mouse,
        ),
        iconed(
            item(
                "pane.rc-details",
                "Details…",
                ContextMenuAction::PaneDetails {
                    pane_id: pane_id.clone(),
                },
            ),
            UiIcon::Info,
        ),
        iconed(
            item(
                "pane.rc-copy",
                "Copy output…",
                ContextMenuAction::PaneCopy {
                    pane_id: pane_id.clone(),
                },
            ),
            UiIcon::Copy,
        ),
        iconed(
            item(
                "pane.rc-edit-scrollback",
                "Edit scrollback",
                ContextMenuAction::PaneEditScrollback {
                    machine: machine.clone(),
                    pane_id: pane_id.clone(),
                },
            ),
            UiIcon::ScrollText,
        ),
        separator(),
        iconed(
            destructive(
                "pane.rc-clear",
                "Clear pane",
                ContextMenuAction::PaneClear {
                    machine: machine.clone(),
                    pane_id: pane_id.clone(),
                },
            ),
            UiIcon::Eraser,
        ),
        iconed(
            destructive(
                "pane.rc-close",
                "Close pane",
                ContextMenuAction::PaneClose {
                    machine,
                    pane_id,
                },
            ),
            UiIcon::X,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MachineModel, StatusTone};

    fn machine(id: &str, kind: &str, status: &str, enabled: bool) -> MachineModel {
        MachineModel {
            id: id.to_string(),
            label: id.to_string(),
            kind: kind.to_string(),
            enabled,
            status: status.to_string(),
            tone: StatusTone::Neutral,
            has_snapshot: true,
            target: None,
            session: None,
            detail: None,
            version: None,
            error: None,
            is_local: kind == "local",
        }
    }

    fn ws_row(machine: &str, id: &str) -> WorkspaceRow {
        WorkspaceRow {
            machine: machine.to_string(),
            workspace_id: id.to_string(),
            title: format!("title-{id}"),
            branch: None,
            agent_status: None,
            focused: false,
            tab_count: 1,
            pane_count: 2,
            worktree_repo_key: None,
            worktree_linked: false,
            selected: false,
        }
    }

    fn tab(id: &str, selected: bool) -> TabRow {
        TabRow {
            tab_id: id.to_string(),
            title: format!("tab-{id}"),
            focused: selected,
            agent_status: None,
            pane_count: 1,
            selected,
        }
    }

    fn content(tabs: Vec<TabRow>) -> ContentModel {
        ContentModel {
            machine: "local".to_string(),
            workspace_id: Some("w1".to_string()),
            title: "w1".to_string(),
            tabs,
            active_tab_id: None,
            canvas: Vec::new(),
            splits: Vec::new(),
            zoomed: false,
            can_drag_panes: false,
            unavailable: Vec::new(),
        }
    }

    fn ids(items: &[ContextMenuItem]) -> Vec<&'static str> {
        items.iter().map(|i| i.id).collect()
    }

    #[test]
    fn machine_menu_local_has_only_new_workspace() {
        // `kind == "local"` cannot disconnect — the settings row's
        // `machineConnectAction` gate applies here too.
        let items = machine_menu(&machine("local", "local", "online", true));
        assert_eq!(ids(&items), vec!["machine.new-workspace"]);
    }

    #[test]
    fn machine_menu_offline_connect_and_online_disconnect() {
        let items = machine_menu(&machine("box", "ssh", "offline", true));
        assert_eq!(ids(&items), vec!["machine.connect", "machine.new-workspace"]);
        assert_eq!(items[0].label, "Connect");
        assert!(matches!(
            items[0].action,
            Some(ContextMenuAction::MachineConnect { .. })
        ));

        let items = machine_menu(&machine("box", "ssh", "online", true));
        assert_eq!(ids(&items), vec!["machine.disconnect", "machine.new-workspace"]);

        // Disabled machines offer no connect action (settings parity).
        let items = machine_menu(&machine("box", "ssh", "offline", false));
        assert_eq!(ids(&items), vec!["machine.new-workspace"]);
    }

    #[test]
    fn workspace_menu_matches_ts_order_and_destructive_close() {
        let items = workspace_menu(&ws_row("local", "w1"));
        assert_eq!(
            ids(&items),
            vec!["ws.focus", "ws.rename", "ws.new-workspace", "ws.copy-id", "", "ws.close"]
        );
        assert!(items[4].separator);
        assert!(items[5].destructive);
        assert!(matches!(
            items[5].action,
            Some(ContextMenuAction::CloseWorkspace { pane_count: 2, .. })
        ));
    }

    #[test]
    fn tab_menu_edge_and_selected_disablement() {
        let c = content(vec![tab("t1", true), tab("t2", false), tab("t3", false)]);

        // First tab: focus disabled (selected), move-left disabled.
        let items = tab_menu(&c, &c.tabs[0], 0);
        assert!(items[0].disabled, "selected tab: Focus tab disabled");
        assert!(items[2].disabled, "first tab: Move left disabled");
        assert!(!items[3].disabled, "first tab: Move right enabled");
        assert!(matches!(
            items[3].action,
            Some(ContextMenuAction::TabMove { insert_index: 2, .. })
        ));
        assert!(items[5].destructive);

        // Last tab: move-right disabled.
        let items = tab_menu(&c, &c.tabs[2], 2);
        assert!(items[3].disabled, "last tab: Move right disabled");
        assert!(!items[2].disabled, "last tab: Move left enabled");
        assert!(matches!(
            items[2].action,
            Some(ContextMenuAction::TabMove { insert_index: 1, .. })
        ));
    }

    fn pane(id: &str, focused: bool, frame: (f64, f64, f64, f64)) -> crate::model::CanvasPane {
        crate::model::CanvasPane {
            pane_id: id.to_string(),
            title: format!("pane-{id}"),
            focused,
            frame,
            emphasis: state_projections::PaneFrameEmphasis::None,
            terminal_state: crate::model::PaneTerminalState::AttachPending,
            terminal_id: None,
            closed: false,
            closed_reason: None,
            info: protocol_codec::PaneInfo {
                agent: Some("claude".to_string()),
                ..Default::default()
            },
        }
    }

    #[test]
    fn pane_menu_matches_workspaceheader_order() {
        let mut c = content(vec![tab("t1", true)]);
        c.canvas = vec![
            pane("p1", true, (0.0, 0.0, 0.5, 1.0)),
            pane("p2", false, (0.5, 0.0, 0.5, 1.0)),
        ];
        c.active_tab_id = Some("t1".to_string());
        let active = c.tabs.iter().find(|t| t.tab_id == "t1");
        let items = pane_menu(&c, active);
        assert_eq!(
            ids(&items),
            vec![
                "pane.split-right",
                "pane.split-down",
                "",
                "pane.swap",
                "pane.focus-next",
                "pane.close",
                "pane.clear",
                "",
                "pane.zoom",
                "tab.rename",
                "pane.rename",
                "pane.edit_scrollback",
                "pane.message",
                "pane.details",
                "",
                "panel.git",
                "panel.scripts",
                "panel.worktrees",
                "panel.projects",
                "panel.checkpoints",
                "panel.automations",
                "panel.conversations",
                "panel.usage",
                "panel.artifacts",
                "panel.handoffs",
                "panel.controls",
                "panel.textgen",
                "panel.secrets",
                "panel.mcp",
                "tab.close",
            ]
        );
        // Two side-by-side panes: focus-next resolves the right-hand
        // successor; agent panes label the message row "Prompt agent…".
        assert!(matches!(
            items[4].action,
            Some(ContextMenuAction::PaneFocus { ref pane_id, .. }) if pane_id == "p2"
        ));
        assert_eq!(items[12].label, "Prompt agent…");
        assert!(matches!(
            items[15].action,
            Some(ContextMenuAction::OpenPanel {
                surface: PanelSurface::Git { .. }
            })
        ));
        // Close tab is a plain row here — the ⋯ menu has no destructive
        // styling upstream.
        assert!(!items[29].destructive);
    }

    #[test]
    fn pane_menu_disables_pane_rows_without_focus() {
        let mut c = content(vec![tab("t1", true)]);
        c.canvas = vec![pane("p1", false, (0.0, 0.0, 1.0, 1.0))];
        c.active_tab_id = Some("t1".to_string());
        let active = c.tabs.iter().find(|t| t.tab_id == "t1");
        let items = pane_menu(&c, active);
        for id in [
            "pane.split-right",
            "pane.split-down",
            "pane.swap",
            "pane.focus-next",
            "pane.close",
            "pane.zoom",
            "pane.rename",
            "pane.edit_scrollback",
            "pane.message",
            "pane.details",
            "panel.git",
        ] {
            let row = items.iter().find(|i| i.id == id).unwrap();
            assert!(row.disabled, "{id} should be disabled");
        }
        // Unfocused pane → "Send text to pane…" label.
        let msg = items.iter().find(|i| i.id == "pane.message").unwrap();
        assert_eq!(msg.label, "Send text to pane…");
    }

    #[test]
    fn pane_context_menu_matches_workspacecanvas_order() {
        // `WorkspaceCanvas.tsx` `ContextMenuContent`: Focus / Split
        // right / Split down / — / Zoom / right-click passthrough
        // toggle / Details… / Copy output… / Edit scrollback / — /
        // Clear pane / Close pane (destructive) — every row acts on
        // the clicked pane and upstream has no disabled gating.
        let c = content(vec![tab("t1", true)]);
        let target = pane("p2", false, (0.5, 0.0, 0.5, 1.0));
        let items = pane_context_menu(&c, &target, false);
        assert_eq!(
            ids(&items),
            vec![
                "pane.rc-focus",
                "pane.rc-split-right",
                "pane.rc-split-down",
                "",
                "pane.rc-zoom",
                "pane.rc-right-click",
                "pane.rc-details",
                "pane.rc-copy",
                "pane.rc-edit-scrollback",
                "",
                "pane.rc-clear",
                "pane.rc-close",
            ]
        );
        assert_eq!(items[4].label, "Zoom");
        // Issue #1282: the toggle label mirrors herdr's pane menu and
        // the action carries the absolute `right_click` target.
        assert_eq!(items[5].label, "Send right-clicks to pane");
        assert!(matches!(
            items[5].action,
            Some(ContextMenuAction::PaneRightClickPassthrough {
                ref machine,
                ref pane_id,
                passthrough: true,
            }) if machine == "local" && pane_id == "p2"
        ));
        let items_on = pane_context_menu(&c, &target, true);
        assert_eq!(items_on[5].label, "Use Herdr right-click menu");
        assert!(matches!(
            items_on[5].action,
            Some(ContextMenuAction::PaneRightClickPassthrough {
                passthrough: false,
                ..
            })
        ));
        assert!(items[10].destructive);
        assert!(items[11].destructive);
        assert!(items.iter().all(|i| !i.disabled));
        // Actions target the clicked pane, not the focused one.
        for (i, dir) in [(1usize, "right"), (2, "down")] {
            assert!(matches!(
                items[i].action,
                Some(ContextMenuAction::PaneSplit { ref pane_id, ref direction, .. })
                    if pane_id == "p2" && direction == dir
            ));
        }
        assert!(matches!(
            items[6].action,
            Some(ContextMenuAction::PaneDetails { ref pane_id }) if pane_id == "p2"
        ));
        assert!(matches!(
            items[7].action,
            Some(ContextMenuAction::PaneCopy { ref pane_id }) if pane_id == "p2"
        ));
        assert!(matches!(
            items[8].action,
            Some(ContextMenuAction::PaneEditScrollback { ref machine, ref pane_id })
                if machine == "local" && pane_id == "p2"
        ));
        assert!(matches!(
            items[10].action,
            Some(ContextMenuAction::PaneClear { ref pane_id, .. }) if pane_id == "p2"
        ));
        assert!(matches!(
            items[11].action,
            Some(ContextMenuAction::PaneClose { ref pane_id, .. }) if pane_id == "p2"
        ));
        // Every non-separator row carries the upstream lucide glyph.
        for i in [0usize, 1, 2, 4, 5, 6, 7, 8, 10, 11] {
            assert!(items[i].icon.is_some(), "row {} missing icon", items[i].id);
        }
    }

    #[test]
    fn context_menu_items_carry_ts_icons() {
        // Issue #863: every upstream `ContextMenuItem`/`DropdownMenuItem`
        // renders a leading lucide glyph — the GPUI rows must too.
        let ws = workspace_menu(&ws_row("local", "w1"));
        for i in [0usize, 1, 2, 3, 5] {
            assert!(ws[i].icon.is_some(), "ws.{} missing icon", ws[i].id);
        }
        let c = content(vec![tab("t1", true)]);
        let tab_items = tab_menu(&c, &c.tabs[0], 0);
        for item in &tab_items {
            if !item.separator {
                assert!(item.icon.is_some(), "tab.{} missing icon", item.id);
            }
        }
        let agent = agent_menu("local", Some("w1"), "p1", true, None, InboxMenuGate::Ready);
        for item in &agent {
            // Flattened snooze presets mirror the upstream submenu
            // leaves, which carry no icon.
            if item.id.starts_with("agent.organize.snooze") {
                assert!(item.icon.is_none());
            } else if !item.separator {
                assert!(item.icon.is_some(), "agent.{} missing icon", item.id);
            }
        }
        // `AgentRow.tsx` clipboard pair — pane id then workspace id.
        let copy_ids: Vec<&str> = agent
            .iter()
            .filter(|i| i.id.starts_with("agent.copy"))
            .map(|i| i.id)
            .collect();
        assert_eq!(copy_ids, vec!["agent.copy_pane_id", "agent.copy_workspace_id"]);
    }
}
