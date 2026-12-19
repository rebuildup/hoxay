//! View-model → shell-model mapping (issue #618).
//!
//! Pure data transformation — no gpui types — so the mapping is unit
//! testable without a window and the same `ShellModel` feeds both the
//! live `AppView` and headless mounts. All derivation goes through
//! `state-projections` (`derive_workspace`, `pane_canvas_view`,
//! `workspace_title`, `pane_title`); nothing here re-implements herdr
//! semantics.
//!
//! Capability honesty: `ready.capabilities` (contract C5.8 — advertised,
//! not implied) is carried per machine. The five non-interference
//! capability ids from `shared/protocol.ts`
//! (`TERMINAL_NONINTERFERENCE_CAPABILITIES`) are the known set; any the
//! backend did not advertise lands in `ContentModel::unavailable` and is
//! rendered as unavailable — never faked.

use std::collections::{HashMap, HashSet};

use protocol_codec::{MachineInfo, PaneInfo, SessionSnapshot, TabInfo, WorkspaceInfo};
use serde_json::Number;
use state_projections::{
    agent_aux_state_labels, agent_display_name, agent_organize_key, agent_section,
    agent_state_label, agent_state_seq, agent_work_target, collect_agent_entries, compare_agents,
    derive_workspace, pane_canvas_view, workspace_title, AgentSection, PaneFrameEmphasis,
    AGENT_SECTIONS,
};
// `MACHINE_STALE_STATUSES`/`machine_stale` and the canvas session-state
// resolver (issue #421) live in `state-projections` so the ui-cpui leg
// shares them; re-exported here to keep `model::` paths stable.
pub use state_projections::{
    machine_stale, resolve_canvas_session, CanvasSessionInput, CanvasSessionState,
    MACHINE_STALE_STATUSES,
};

use crate::inbox::{AgentOrganizeKind, AgentOrganizeMap};

/* ------------------------- capability constants ------------------------ */

/// `terminal.shared_size_attach` — C1 writable attach without resize
/// authority (`TERMINAL_NONINTERFERENCE_CAPABILITIES.sharedSizeAttach`).
pub const CAP_SHARED_SIZE_ATTACH: &str = "terminal.shared_size_attach";
/// `terminal.input_grant` — C2 observe-with-input-grant.
pub const CAP_INPUT_GRANT: &str = "terminal.input_grant";
/// `terminal.mode_negotiation` — C2 in-place observe↔writable flips.
pub const CAP_MODE_NEGOTIATION: &str = "terminal.mode_negotiation";
/// `terminal.history_paging` — C3 demand-driven scrollback paging.
pub const CAP_HISTORY_PAGING: &str = "terminal.history_paging";
/// `terminal.per_client_scroll` — C4 per-client scroll viewport.
pub const CAP_PER_CLIENT_SCROLL: &str = "terminal.per_client_scroll";

/// The known non-interference capability set, in contract order. Ids a
/// backend does not advertise are surfaced as unavailable features.
pub const KNOWN_CAPABILITIES: [(&str, &str); 5] = [
    (CAP_SHARED_SIZE_ATTACH, "shared-size attach"),
    (CAP_INPUT_GRANT, "observe input grant"),
    (CAP_MODE_NEGOTIATION, "in-place mode negotiation"),
    (CAP_HISTORY_PAGING, "history paging"),
    (CAP_PER_CLIENT_SCROLL, "per-client scroll"),
];

/* ------------------------------ status --------------------------------- */

/// Semantic tone for status badges — the view maps this onto
/// `ui_kit::primitives::BadgeVariant`; kept gpui-free for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Neutral,
    Info,
    Success,
    Warning,
    Error,
}

/// `agent_status` / machine `status` string → badge tone. Mirrors the
/// section mapping in `state_projections::agent_section` without
/// depending on its row types: blocked→attention(error), working→info,
/// done→success, everything else neutral.
pub fn status_tone(status: Option<&str>) -> StatusTone {
    match status {
        Some("blocked") => StatusTone::Error,
        Some("working") => StatusTone::Info,
        Some("done") => StatusTone::Success,
        Some("attention") | Some("error") | Some("failed") => StatusTone::Error,
        Some("idle") | Some("snoozed") | Some("settled") => StatusTone::Neutral,
        Some("online") | Some("connected") => StatusTone::Success,
        Some("connecting") | Some("reconnecting") => StatusTone::Warning,
        Some("offline") | Some("disconnected") => StatusTone::Error,
        _ => StatusTone::Neutral,
    }
}

/// Human label for a raw status string; empty/absent → "unknown".
pub fn status_label(status: Option<&str>) -> String {
    status
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

/* ------------------------------- model --------------------------------- */

/// One machine group in the sidebar (app-shell.md §2: machines appear
/// as group headers only when more than one is configured).
#[derive(Debug, Clone)]
pub struct MachineModel {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
    /// `machine_status`/registry status string ("online", …).
    pub status: String,
    pub tone: StatusTone,
    /// Whether a session snapshot has been delivered for this machine.
    pub has_snapshot: bool,
    /// Registry fields the settings Connections row + machine dialog
    /// render (`machine.target`/`session`/`detail`/`version` in the TS
    /// `MachineRow`/`MachineDialog`).
    pub target: Option<String>,
    pub session: Option<String>,
    pub detail: Option<String>,
    pub version: Option<String>,
    /// Last bridge-reported error for this machine, if any.
    pub error: Option<String>,
    /// Whether this is the machine the hub routes unqualified frames to.
    pub is_local: bool,
}

/// One workspace row in the sidebar.
#[derive(Debug, Clone)]
pub struct WorkspaceRow {
    pub machine: String,
    pub workspace_id: String,
    pub title: String,
    /// Resolved Git branch from the worktree index (`worktrees.ts`
    /// port, issue #657) — `None` while unresolved or non-git.
    pub branch: Option<String>,
    pub agent_status: Option<String>,
    pub focused: bool,
    pub tab_count: usize,
    pub pane_count: usize,
    /// `worktree.repo_key` — workspaces sharing it form a reorderable
    /// block (`workspace.move_block`, issue #1283).
    pub worktree_repo_key: Option<String>,
    /// `worktree.is_linked_worktree` — linked worktrees sit outside
    /// herdr's reorderable roots (drag is a no-op upstream).
    pub worktree_linked: bool,
    /// This row is the content area's selected workspace.
    pub selected: bool,
}

/// A sidebar group: machine header + its workspace rows. A flat list
/// (single group) still uses this shape — the view drops the header.
#[derive(Debug, Clone)]
pub struct SidebarGroup {
    pub machine: MachineModel,
    pub workspaces: Vec<WorkspaceRow>,
}

/// One tab in the content tab strip.
#[derive(Debug, Clone)]
pub struct TabRow {
    pub tab_id: String,
    pub title: String,
    pub focused: bool,
    pub agent_status: Option<String>,
    pub pane_count: usize,
    pub selected: bool,
}

/// Why a pane cannot host a live terminal right now. Terminal attach
/// itself is issue #620; these states describe *capability*, not the
/// placeholder. Backend capability gaps (contract C5.8) are reported
/// separately at [`ContentModel::unavailable`] — the C1–C5 ids gate
/// non-interference *features*, not the basic attach path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneTerminalState {
    /// Pane has a `terminal_id`; attach is implemented-but-pending
    /// (#620) — the placeholder is honest about the gap.
    AttachPending,
    /// herdr reported no `terminal_id` for this pane — attach is
    /// impossible, surfaced instead of faked.
    NoTerminal,
}

/// One pane region in the canvas grid. `frame` is always populated:
/// herdr layout rects when present, an equal vertical stack otherwise
/// (placeholder layout only — the real grid negotiates via attach).
#[derive(Debug, Clone)]
pub struct CanvasPane {
    pub pane_id: String,
    pub title: String,
    pub focused: bool,
    /// Absolute fractions of the canvas area (x, y, w, h), each 0..=1.
    pub frame: (f64, f64, f64, f64),
    /// Split-boundary emphasis from `pane_canvas_view`.
    pub emphasis: PaneFrameEmphasis,
    pub terminal_state: PaneTerminalState,
    /// herdr's `terminal_id` for this pane — the attach-stream
    /// identity `subscribe_terminal` resolves server-side (issue #641).
    /// `None` exactly when `terminal_state` is `NoTerminal`.
    pub terminal_id: Option<String>,
    /// `terminal.closed` frames seen for this pane (attach ended).
    pub closed: bool,
    /// The `terminal_closed` reason when `closed` — the view offers
    /// takeover only for `attached client` closes, mirroring the TS
    /// `PaneTerminal` banner (issue #644).
    pub closed_reason: Option<String>,
    /// The source `PaneInfo` — the dialog suite (details/message/copy/
    /// git) consumes the same fields the TS `findPane` lookup hands to
    /// `PaneInfo`-typed props (issue #667).
    pub info: PaneInfo,
}

/// One agent row in the sidebar Agents shelves — the owned projection
/// of `state_projections::AgentListEntry` (`collectAgentEntries` +
/// `agentDisplayName`/`agentWorkTarget`/`agentStateLabel`, the same
/// functions the TS `AgentRow` consumes). Every field is herdr data;
/// nothing is fabricated.
#[derive(Debug, Clone)]
pub struct AgentRow {
    /// Machine the agent's session snapshot came from.
    pub machine: String,
    pub machine_label: String,
    /// `agent.workspace_id` (fallback: the resolved workspace record) —
    /// the click target's `select_workspace` argument.
    pub workspace_id: Option<String>,
    pub workspace_title: Option<String>,
    /// Tab label, only populated by `collectAgentEntries` when the
    /// workspace has multiple tabs (TS parity).
    pub tab_label: Option<String>,
    /// `agent.pane_id` — the `pane.focus` target; `None` rows render
    /// but cannot be focused.
    pub pane_id: Option<String>,
    /// `agentDisplayName` — `display_agent ?? name ?? agent ?? title`.
    pub name: String,
    /// The agent record's own `name`, kept only when it differs from
    /// `name` — the user-given label must stay visible even when a
    /// display alias leads the row (issue #729: the corpus checks the
    /// server-reported `name` appears in visible text).
    pub agent_name: Option<String>,
    /// `agentWorkTarget` — live pane title first, then the agent
    /// record's title fields.
    pub work_target: Option<String>,
    /// `agent.agent` — the provider kind. The hover card (issue #754)
    /// uses it for the identity row and the "<kind>:" title-prefix
    /// strip (`AgentHoverCard.tsx`).
    pub agent_kind: Option<String>,
    /// `agentAuxStateLabels` — non-status custom `state_labels`
    /// entries, deduped, max 2 (hover-card state row suffix).
    pub aux_labels: Vec<String>,
    /// `agent.foreground_cwd ?? agent.cwd ?? pane.foreground_cwd ??
    /// pane.cwd` — the hover card's directory row (`??` keeps empty
    /// strings, matching the TS chain).
    pub directory: Option<String>,
    /// `agentStateLabel` — `state_labels`-aware resolved state label.
    pub state_label: String,
    /// Raw herdr `agent_status` — the badge tone source.
    pub status: Option<String>,
    pub tone: StatusTone,
    pub focused: bool,
    /// Shelf this row sits in (`agentSection` of `agent_status`, or the
    /// organize overlay's settled/snoozed shelf).
    pub section: AgentSection,
    /// Plugin-reported snooze deadline (snoozed rows only) — the TS
    /// `snoozedUntil` row prop.
    pub snoozed_until: Option<String>,
}

/// One Agents shelf: a labelled, non-empty section of agent rows in
/// `AGENT_SECTIONS` order (attention, done, working, idle, snoozed,
/// settled — the contractual shelf order from `agents.ts`).
#[derive(Debug, Clone)]
pub struct AgentShelf {
    pub section: AgentSection,
    pub label: &'static str,
    pub rows: Vec<AgentRow>,
}

fn agent_section_label(section: AgentSection) -> &'static str {
    match section {
        AgentSection::Attention => "Attention",
        AgentSection::Done => "Done",
        AgentSection::Working => "Working",
        AgentSection::Idle => "Idle",
        AgentSection::Snoozed => "Snoozed",
        AgentSection::Settled => "Settled",
    }
}

/* --------------------- agents shelf disclosure (#418) ----------------- */

/// Progressive-disclosure sizes — the `AGENT_SHELF_*` constants of
/// `src/shell/agents/logic.ts`: Working opens at 4 rows and reveals 4 per
/// "Show N more" (issue #418); the other capped shelves keep the T3
/// settled-tail 10/25. Attention is exempt — blocked agents must
/// never sit behind a disclosure.
pub const AGENT_SHELF_INITIAL_VISIBLE: usize = 10;
pub const AGENT_SHELF_PAGE: usize = 25;
pub const AGENT_SHELF_WORKING_INITIAL_VISIBLE: usize = 4;
pub const AGENT_SHELF_WORKING_PAGE: usize = 4;

/// `UNCAPPED_AGENT_SECTIONS` — Attention renders every row.
pub fn agent_shelf_uncapped(section: AgentSection) -> bool {
    matches!(section, AgentSection::Attention)
}

/// `agentShelfInitialLimit` — the row window an expanded capped shelf
/// starts with.
pub fn agent_shelf_initial_limit(section: AgentSection) -> usize {
    if section == AgentSection::Working {
        AGENT_SHELF_WORKING_INITIAL_VISIBLE
    } else {
        AGENT_SHELF_INITIAL_VISIBLE
    }
}

/// `agentShelfPage` — rows revealed per "Show N more".
pub fn agent_shelf_page(section: AgentSection) -> usize {
    if section == AgentSection::Working {
        AGENT_SHELF_WORKING_PAGE
    } else {
        AGENT_SHELF_PAGE
    }
}

/// Shelf expansion default — the TS `agentShelves` initializer:
/// Attention defaults expanded so blocked agents are never hidden;
/// the other five default collapsed (T3 `useLocalStorage(..., false)`).
pub fn agent_shelf_default_expanded(section: AgentSection) -> bool {
    matches!(section, AgentSection::Attention)
}

/// `shelfRows` in agents.ts — which rows an expanded/collapsed shelf
/// renders, with `hidden` counting rows still behind the disclosure:
/// - collapsed: only the route-selected (`focused`) row survives —
///   the shelf header count still reports full membership;
/// - expanded + uncapped (`limit == None`): everything;
/// - expanded + capped: first `limit` rows, with the focused row kept
///   even when it falls beyond the cap (T3 appends the route row the
///   same way — issue #418's "選択中の行を4件枠内に優先して残す").
///
/// `focused` is the GPUI analogue of the TS `routeAgentKey` match
/// (`agent.focused` from the snapshot); several machines may each
/// report a focused agent, so collapsed shelves can keep more than
/// one row — the same "route row stays reachable" contract.
pub fn shelf_rows(
    rows: &[AgentRow],
    expanded: bool,
    limit: Option<usize>,
) -> (Vec<&AgentRow>, usize) {
    if !expanded {
        let visible: Vec<&AgentRow> = rows.iter().filter(|r| r.focused).collect();
        return (visible, 0);
    }
    let Some(limit) = limit else {
        return (rows.iter().collect(), 0);
    };
    let mut visible: Vec<&AgentRow> = rows.iter().take(limit).collect();
    if let Some(route) = rows.iter().find(|r| r.focused) {
        if !visible.iter().any(|v| std::ptr::eq(*v, route)) {
            visible.push(route);
        }
    }
    let hidden = rows.len().saturating_sub(visible.len());
    (visible, hidden)
}

/// Agents shelves for the sidebar — `collectAgentEntries` across every
/// machine with a usable snapshot, sorted by `compareAgents` and
/// bucketed by the natural `agentSection` mapping, then overlaid by
/// the inbox plugin's settle/snooze records (`partitionAgents` in
/// agents.ts, issue #808): settled rows go to Settled, snoozed rows
/// to Snoozed, and either returns to its natural section once
/// `state_change_seq` advances past the recorded value. Attention
/// (blocked) is never organized (ADR-0011 §9).
fn agent_shelves(
    machines: &[MachineInfo],
    snapshots: &HashMap<String, SessionSnapshot>,
    branches: &HashMap<String, String>,
    organize: &AgentOrganizeMap,
) -> Vec<AgentShelf> {
    // `stale` marks machines whose snapshot is last-known state; here
    // a machine without a snapshot simply yields no entries inside
    // `collect_agent_entries`, so the set stays empty.
    let stale = HashSet::new();
    let mut entries = collect_agent_entries(machines, snapshots, &stale, branches);
    entries.sort_by(|a, b| compare_agents(a.agent, b.agent));

    let mut shelves: Vec<AgentShelf> = AGENT_SECTIONS
        .iter()
        .map(|&section| AgentShelf {
            section,
            label: agent_section_label(section),
            rows: Vec::new(),
        })
        .collect();
    for entry in entries {
        let agent = entry.agent;
        let status = agent.agent_status.clone();
        let name = agent_display_name(agent);
        // `partitionAgents` organize overlay: a record shelves the row
        // only while the agent has not advanced past the recorded seq
        // (`NaN` — missing seq — never satisfies `<=`, matching the
        // TS `undefined <= seq` false). Attention is exempt.
        let mut section = agent_section(agent.agent_status.as_deref());
        let mut snoozed_until = None;
        let attention = agent.agent_status.as_deref() == Some("blocked");
        if !attention {
            if let (Some(machine_id), Some(pane_id)) =
                (entry.machine.id.as_deref(), agent.pane_id.as_deref())
            {
                let key = agent_organize_key(machine_id, pane_id);
                if let Some(record) = organize.get(&key) {
                    let seq = agent_state_seq(agent)
                        .as_ref()
                        .and_then(Number::as_f64)
                        .unwrap_or(f64::NAN);
                    if seq <= record.seq {
                        section = match record.kind {
                            AgentOrganizeKind::Settled => AgentSection::Settled,
                            AgentOrganizeKind::Snoozed => AgentSection::Snoozed,
                        };
                        if record.kind == AgentOrganizeKind::Snoozed {
                            snoozed_until = record.until.clone();
                        }
                    }
                }
            }
        }
        let row = AgentRow {
            machine: entry.machine.id.clone().unwrap_or_default(),
            machine_label: entry
                .machine
                .label
                .clone()
                .unwrap_or_else(|| entry.machine.id.clone().unwrap_or_default()),
            workspace_id: agent
                .workspace_id
                .clone()
                .or_else(|| entry.workspace.and_then(|w| w.workspace_id.clone())),
            workspace_title: entry.workspace_title.clone(),
            tab_label: entry.tab_label.map(str::to_string),
            pane_id: agent.pane_id.clone(),
            agent_name: agent.name.clone().filter(|n| !n.is_empty() && *n != name),
            name,
            work_target: agent_work_target(agent, entry.pane),
            agent_kind: agent.agent.clone(),
            aux_labels: agent_aux_state_labels(agent),
            directory: agent
                .foreground_cwd
                .clone()
                .or_else(|| agent.cwd.clone())
                .or_else(|| entry.pane.and_then(|p| p.foreground_cwd.clone()))
                .or_else(|| entry.pane.and_then(|p| p.cwd.clone())),
            state_label: agent_state_label(agent),
            tone: status_tone(status.as_deref()),
            status,
            focused: agent.focused == Some(true),
            section,
            snoozed_until,
        };
        if let Some(shelf) = shelves.iter_mut().find(|s| s.section == row.section) {
            shelf.rows.push(row);
        }
    }
    shelves.retain(|s| !s.rows.is_empty());
    shelves
}

/// One draggable split boundary on the canvas (issue #1264) — the
/// owned mirror of `state_projections::CanvasSplitView`.
#[derive(Debug, Clone)]
pub struct ContentSplit {
    pub id: String,
    pub direction: String,
    pub ratio: f64,
    /// `layout.set_split_ratio` path decoded from `id`; `None` marks a
    /// boundary that cannot be dragged.
    pub path: Option<Vec<bool>>,
    /// Absolute fractions of the canvas area (x, y, w, h), each 0..=1.
    pub frame: (f64, f64, f64, f64),
}

/// The selected workspace's content: breadcrumb + tab strip + canvas.
#[derive(Debug, Clone)]
pub struct ContentModel {
    pub machine: String,
    pub workspace_id: Option<String>,
    pub title: String,
    pub tabs: Vec<TabRow>,
    pub active_tab_id: Option<String>,
    pub canvas: Vec<CanvasPane>,
    /// Split boundaries for drag-resize; empty while zoomed.
    pub splits: Vec<ContentSplit>,
    pub zoomed: bool,
    pub can_drag_panes: bool,
    /// Capability labels the backend did not advertise (contract C5.8).
    pub unavailable: Vec<String>,
}

/// Top-level shell model consumed by `AppView::render`.
#[derive(Debug, Clone, Default)]
pub struct ShellModel {
    /// Sidebar groups in display order (machine order, then herdr's
    /// workspace order within each snapshot).
    pub sidebar: Vec<SidebarGroup>,
    /// Machine the content area is showing.
    pub content_machine: Option<String>,
    /// Selected workspace's content model.
    pub content: Option<ContentModel>,
    /// Machine the user last selected (drives `machine_select`).
    pub selected_machine: String,
    /// Workspace the user last selected within `selected_machine`.
    pub selected_workspace: Option<String>,
    /// Bridge-level errors (connect failures, bad frames) — newest last.
    pub errors: Vec<String>,
    /// Whether at least one machine has delivered a snapshot.
    pub connected: bool,
    /// Machines known to the bridge but without a usable snapshot —
    /// rendered as unavailable, never silently dropped.
    pub pending_machines: Vec<String>,
    /// Agents shelves docked at the sidebar bottom (TS
    /// `WorkspaceSidebar` Agents region, issue #151/#211 port,
    /// issue #729). Non-empty shelves only, in `AGENT_SECTIONS` order.
    pub agents: Vec<AgentShelf>,
}

/* ---------------------------- construction ----------------------------- */

fn num_usize(v: Option<&Number>) -> usize {
    v.and_then(|n| n.as_u64()).map(|n| n as usize).unwrap_or(0)
}

fn tab_title(tab: &TabInfo) -> String {
    let label = tab.label.as_deref().map(str::trim).unwrap_or("");
    if !label.is_empty() {
        return label.to_string();
    }
    match tab.number.as_ref().and_then(|n| n.as_u64()) {
        Some(n) if n > 0 => format!("Tab {n}"),
        _ => tab.tab_id.clone().unwrap_or_else(|| "tab".to_string()),
    }
}

/// Sidebar row for one workspace. `branch` comes from the worktree
/// branch index (`useWorkspaceBranch` parity, issue #657);
/// `workspace_title` falls back to repo/label when unresolved.
fn workspace_row(
    machine: &str,
    ws: &WorkspaceInfo,
    workspace_id: &str,
    selected: bool,
    branch: Option<&str>,
) -> Option<WorkspaceRow> {
    let id = ws
        .workspace_id
        .clone()
        .unwrap_or_else(|| workspace_id.to_string());
    if id.is_empty() {
        return None;
    }
    Some(WorkspaceRow {
        machine: machine.to_string(),
        workspace_id: id,
        title: workspace_title(ws, branch),
        branch: branch.map(str::to_string),
        agent_status: ws.agent_status.clone(),
        focused: ws.focused == Some(true),
        tab_count: num_usize(ws.tab_count.as_ref()),
        pane_count: num_usize(ws.pane_count.as_ref()),
        worktree_repo_key: ws
            .worktree
            .as_ref()
            .and_then(|w| w.repo_key.clone())
            .filter(|k| !k.is_empty()),
        worktree_linked: ws
            .worktree
            .as_ref()
            .and_then(|w| w.is_linked_worktree)
            .unwrap_or(false),
        selected,
    })
}

/// Terminal state for one canvas pane — honest capability reporting.
fn pane_terminal_state(pane: &PaneInfo) -> PaneTerminalState {
    if pane
        .terminal_id
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        PaneTerminalState::NoTerminal
    } else {
        PaneTerminalState::AttachPending
    }
}

/// Canvas panes from `pane_canvas_view`, with owned fields and the
/// equal-stack fallback for panes herdr gave no layout rect.
fn canvas_panes(
    canvas: &state_projections::PaneCanvasView,
    closed: &std::collections::HashMap<String, String>,
) -> Vec<CanvasPane> {
    let n = canvas.panes.len();
    canvas
        .panes
        .iter()
        .enumerate()
        .map(|(i, cp)| {
            let frame = cp.frame.map(|f| (f.x, f.y, f.width, f.height));
            // Fallback: vertical stack, equal heights — deterministic and
            // clearly a placeholder until the attach-driven grid (#620).
            let frame = frame.unwrap_or_else(|| {
                let h = 1.0 / n.max(1) as f64;
                (0.0, i as f64 * h, 1.0, h)
            });
            let pane_id = cp
                .pane
                .pane_id
                .clone()
                .unwrap_or_else(|| format!("pane-{i}"));
            CanvasPane {
                pane_id: pane_id.clone(),
                title: cp.title.clone(),
                focused: cp.focused,
                frame,
                emphasis: cp.emphasis,
                terminal_id: cp
                    .pane
                    .terminal_id
                    .clone()
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty()),
                terminal_state: pane_terminal_state(cp.pane),
                closed: closed.contains_key(&pane_id),
                closed_reason: closed.get(&pane_id).cloned(),
                info: cp.pane.clone(),
            }
        })
        .collect()
}

/// Content model for `machine`'s `snapshot`, with `selected_workspace`
/// as the workspace override (falls back to herdr's focused/default via
/// `derive_workspace`).
fn content_model(
    machine: &str,
    snapshot: &SessionSnapshot,
    selected_workspace: Option<&str>,
    advertised: &[String],
    closed: &std::collections::HashMap<String, String>,
    branches: &HashMap<String, String>,
) -> ContentModel {
    let view = derive_workspace(Some(snapshot), selected_workspace);
    let canvas = pane_canvas_view(&view);
    let workspace = view.workspace;
    let active_tab_id = view.active_tab.and_then(|t| t.tab_id.clone());

    let tabs: Vec<TabRow> = view
        .tabs
        .iter()
        .map(|t| TabRow {
            tab_id: t.tab_id.clone().unwrap_or_default(),
            title: tab_title(t),
            focused: t.tab_id.is_some() && t.tab_id == active_tab_id,
            agent_status: t.agent_status.clone(),
            pane_count: num_usize(t.pane_count.as_ref()),
            selected: t.tab_id.is_some() && t.tab_id == active_tab_id,
        })
        .collect();

    let unavailable: Vec<String> = KNOWN_CAPABILITIES
        .iter()
        .filter(|(id, _)| !advertised.iter().any(|a| a == id))
        .map(|(_, label)| (*label).to_string())
        .collect();

    ContentModel {
        machine: machine.to_string(),
        workspace_id: workspace.and_then(|w| w.workspace_id.clone()),
        title: workspace
            .map(|w| {
                let ws_id = w.workspace_id.clone().unwrap_or_default();
                workspace_title(
                    w,
                    branches
                        .get(&format!("{machine}\n{ws_id}"))
                        .map(String::as_str),
                )
            })
            .unwrap_or_else(|| "workspace".to_string()),
        tabs,
        active_tab_id,
        canvas: canvas_panes(&canvas, closed),
        splits: canvas
            .splits
            .iter()
            .map(|s| ContentSplit {
                id: s.id.clone(),
                direction: s.direction.clone(),
                ratio: s.ratio,
                path: s.path.clone(),
                frame: (s.frame.x, s.frame.y, s.frame.width, s.frame.height),
            })
            .collect(),
        zoomed: canvas.zoomed,
        can_drag_panes: canvas.can_drag_panes,
        unavailable,
    }
}

/// Inputs to [`build_shell_model`] — grouped so the builder stays
/// under the argument limit.
pub struct ShellModelInput<'a> {
    pub machines: &'a [MachineInfo],
    /// Snapshots keyed by machine id.
    pub snapshots: &'a HashMap<String, SessionSnapshot>,
    pub capabilities: &'a HashMap<String, Vec<String>>,
    pub machine_errors: &'a HashMap<String, String>,
    pub closed_panes: &'a HashMap<String, std::collections::HashMap<String, String>>,
    /// `(machine, workspace)` selection — the workspace override
    /// applies only to its own machine.
    pub selected_machine: &'a str,
    pub selected_workspace: Option<&'a str>,
    /// Worktree branch index (`{machine}\n{workspace_id}` → branch,
    /// `worktrees.rs`); pass an empty map when unresolved.
    pub branches: &'a HashMap<String, String>,
    pub organize: &'a AgentOrganizeMap,
}

/// Build the whole shell model. `snapshots`/`capabilities` are keyed by
/// machine id; `machines` is the bridge's machine list (may be empty —
/// the local machine is synthesized by the caller).
pub fn build_shell_model(input: ShellModelInput<'_>) -> ShellModel {
    let ShellModelInput {
        machines,
        snapshots,
        capabilities,
        machine_errors,
        closed_panes,
        selected_machine,
        selected_workspace,
        branches,
        organize,
    } = input;
    let mut model = ShellModel {
        selected_machine: selected_machine.to_string(),
        selected_workspace: selected_workspace.map(str::to_string),
        ..ShellModel::default()
    };

    let advertised_for =
        |machine: &str| -> Vec<String> { capabilities.get(machine).cloned().unwrap_or_default() };

    for m in machines {
        let id = m.id.clone().unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        let snapshot = snapshots.get(&id);
        let status = status_label(m.status.as_deref());
        let machine_model = MachineModel {
            id: id.clone(),
            label: m
                .label
                .clone()
                .filter(|l| !l.trim().is_empty())
                .unwrap_or_else(|| id.clone()),
            kind: status_label(m.kind.as_deref()),
            enabled: m.enabled.unwrap_or(true),
            status: status.clone(),
            tone: status_tone(m.status.as_deref()),
            has_snapshot: snapshot.is_some(),
            target: m.target.clone(),
            session: m.session.clone(),
            detail: m.detail.clone(),
            version: m.version.clone(),
            error: machine_errors.get(&id).cloned(),
            is_local: id == "local",
        };

        let mut workspaces = Vec::new();
        if let Some(snap) = snapshot {
            for ws in snap.workspaces.as_deref().unwrap_or(&[]) {
                let ws_id = ws.workspace_id.clone().unwrap_or_default();
                let selected = id == selected_machine
                    && selected_workspace.map(|s| s == ws_id).unwrap_or(false);
                let branch = branches.get(&format!("{id}\n{ws_id}"));
                if let Some(row) =
                    workspace_row(&id, ws, &ws_id, selected, branch.map(String::as_str))
                {
                    workspaces.push(row);
                }
            }
        }
        model.sidebar.push(SidebarGroup {
            machine: machine_model,
            workspaces,
        });

        if snapshot.is_some() {
            model.connected = true;
        } else {
            model.pending_machines.push(id.clone());
        }
    }

    // Agents shelves — every agent across machines with a usable
    // snapshot (TS hides the region only while searching / on stale
    // machines; machines without snapshots contribute no entries).
    model.agents = agent_shelves(machines, snapshots, branches, organize);

    // Content area: selected machine only.
    let empty_closed = std::collections::HashMap::new();
    if let Some(snap) = snapshots.get(selected_machine) {
        let closed = closed_panes.get(selected_machine).unwrap_or(&empty_closed);
        model.content = Some(content_model(
            selected_machine,
            snap,
            selected_workspace,
            &advertised_for(selected_machine),
            closed,
            branches,
        ));
    }

    model
}
