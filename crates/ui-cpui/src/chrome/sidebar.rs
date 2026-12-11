//! Live product `WorkspaceSidebar` — issue #1015 re-acceptance
//! (2026-12-04 #908 revision: 仮UI abolished).
//!
//! Canonical sources: `src/shell/chrome/WorkspaceSidebar.tsx`
//! (`WorkspaceSidebarBody`, `MachineFolderHeader`), `SidebarChrome.tsx`
//! (`SidebarChromeHeader`/`Footer`, `BrandWordmark`), `WorkspaceRow.tsx`,
//! `AgentRow.tsx`, `agents.ts` projections; metrics verified in
//! `components/workspace_sidebar.rs` (content-inset 8, row-inset 10,
//! control-radius 8, topbar 52, agent dock ≤45%).
//!
//! Driven by `BridgeHost` live state only. Recorded gaps (interaction
//! layer, `docs/design/cpui/shell-inventory.md` §3): context menus,
//! rename/close dialogs, drag-reorder, hover cards/tooltips, inbox
//! organize mutations (plugin boundary), search Escape-clear.

use std::collections::{HashMap, HashSet};

use crate::lucide::Icon;
use cpui::{accesskit::Role, CursorIcon, Key, Ui};
use protocol_codec::{MachineInfo, WorkspaceInfo};
use serde_json::{json, Map, Value};
use state_projections::{
    agent_aux_state_labels, agent_display_name, agent_shelf_default_expanded,
    agent_shelf_entry_key, agent_shelf_initial_limit, agent_shelf_page, agent_shelf_uncapped,
    agent_work_target, collect_agent_entries, machine_stale, partition_agents, shelf_rows,
    short_pane_id, workspace_title, AgentListEntry, AgentSection, AgentSections, AGENT_SECTIONS,
};

use crate::bridge_host::BridgeHost;
use crate::components::agent_status;
use crate::components::overlay::{aria_row as aria_el, surface};
use crate::components::shell_rows;
use crate::inbox_view::{InboxAction, InboxView};
use crate::local_storage::LocalStorage;
use crate::mount::MountCx;
use crate::router::{HistoryDirection, Router};
use crate::tokens::tokens;
use crate::worktrees::WorktreeIndex;
use std::cell::RefCell;
use std::rc::Rc;

/// Agent context-menu anchor payload — `(anchor rect, machine_id,
/// workspace_id, pane_id)`.
type AgentMenuTarget = (cpui::Rect, String, String, String);

/// `(machine_id, workspace_id)` pair identifying a workspace row —
/// carried as one unit into the workspace context-menu helper.
struct WsTarget<'a> {
    machine_id: &'a str,
    ws_id: &'a str,
}

/// Workspace-menu transient state — nav drain, open menu and confirm
/// dialog handles plus the confirm-close gate carried as one unit.
struct WsMenuCx {
    pending_nav: Rc<RefCell<Option<String>>>,
    ws_menu: Rc<RefCell<Option<(cpui::Rect, String, String)>>>,
    confirm_close: Rc<RefCell<Option<(String, String)>>>,
    confirm_close_ws: bool,
}

/// `(machine_id, workspace_id, pane_id)` triple identifying an agent
/// row — carried as one unit into the agent context-menu helper.
struct AgentRowRef<'a> {
    machine_id: &'a str,
    workspace_id: &'a str,
    pane_id: &'a str,
}

/// Agent-menu transient state — nav drain and open-menu handle.
struct AgentMenuCx {
    pending_nav: Rc<RefCell<Option<String>>>,
    agent_menu: Rc<RefCell<Option<AgentMenuTarget>>>,
}

/// `ListItem` wrapper for interactive rows — canonical
/// `WorkspaceRow`/`MachineFolderHeader`/`AgentRow` expose
/// `ListItem > Button` semantics so assistive tech and verification
/// automation can reach them (#1157). The Button half must sit on the
/// element that owns `clicked`: build the row with
/// `overlay::aria_row(ui, Role::Button, label)` — a press on this
/// ListItem's node reaches no handler (#1162).
fn aria_row(ui: &mut Ui<'_>, label: &str, build: impl FnOnce(&mut Ui<'_>)) {
    surface(ui, Role::ListItem, label, true, false, build);
}

const CONTENT_INSET: f32 = 8.0;
const ROW_INSET: f32 = 10.0;
const ROW_GAP: f32 = 10.0;
const CONTROL_RADIUS: f32 = 8.0;
const TOPBAR_H: f32 = 52.0;
const TITLEBAR_CONTROL_SIZE: f32 = 28.0;
const TITLEBAR_CONTROL_GAP: f32 = 12.0;
const AGENT_ROW_H: f32 = 45.75;
const SHELF_HEADER_H: f32 = 32.0;
const SHOW_MORE_H: f32 = 36.0;
const SEARCH_BLOCK_H: f32 = 50.0; // p-2 group (32+16) + hairline
const FOOTER_H: f32 = 46.0;
const DOCK_MAX_FRAC: f32 = 0.45;
const SHELF_KEY_PREFIX: &str = "herdr-t3:sidebar:agents:";

/// `--workspace-titlebar-content-left` = controls-left + control-size +
/// gap. macOS Electron reserves the traffic-light inset (90px fallback)
/// for the floating trigger; CPUI WindowChrome host geometry is not yet
/// wired into the shell — recorded approximation.
fn titlebar_content_left() -> f32 {
    let controls_left = if cfg!(target_os = "macos") {
        90.0
    } else {
        12.0
    };
    controls_left + TITLEBAR_CONTROL_SIZE + TITLEBAR_CONTROL_GAP
}

fn section_key(section: AgentSection) -> &'static str {
    match section {
        AgentSection::Attention => "attention",
        AgentSection::Done => "done",
        AgentSection::Working => "working",
        AgentSection::Idle => "idle",
        AgentSection::Snoozed => "snoozed",
        AgentSection::Settled => "settled",
    }
}

fn section_label(section: AgentSection) -> &'static str {
    match section {
        AgentSection::Attention => "Attention",
        AgentSection::Done => "Done",
        AgentSection::Working => "Working",
        AgentSection::Idle => "Idle",
        AgentSection::Snoozed => "Snoozed",
        AgentSection::Settled => "Settled",
    }
}

fn section_list<'a, 'b>(
    sections: &'b AgentSections<'a>,
    section: AgentSection,
) -> &'b [AgentListEntry<'a>] {
    match section {
        AgentSection::Attention => &sections.attention,
        AgentSection::Done => &sections.done,
        AgentSection::Working => &sections.working,
        AgentSection::Idle => &sections.idle,
        AgentSection::Snoozed => &sections.snoozed,
        AgentSection::Settled => &sections.settled,
    }
}

fn mid(m: &MachineInfo) -> &str {
    m.id.as_deref().unwrap_or("")
}

fn mlab(m: &MachineInfo) -> String {
    m.label.clone().unwrap_or_else(|| mid(m).to_string())
}

/// `machineListOf` — local first, then label order.
fn machine_list(bridge: &BridgeHost) -> Vec<MachineInfo> {
    let mut machines = bridge.machines.clone();
    machines.sort_by(|a, b| {
        let ak = a.kind.as_deref() == Some("local") || a.id.as_deref() == Some("local");
        let bk = b.kind.as_deref() == Some("local") || b.id.as_deref() == Some("local");
        match (ak, bk) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => mlab(a).cmp(&mlab(b)),
        }
    });
    machines
}

/// JS `Number` → display string (`1` not `1.0`).
fn js_num(n: &serde_json::Number) -> String {
    n.as_f64()
        .map(|v| {
            if v.fract() == 0.0 && v.abs() < 1e15 {
                format!("{}", v as i64)
            } else {
                format!("{v}")
            }
        })
        .unwrap_or_default()
}

fn opt_count(n: &Option<serde_json::Number>) -> String {
    n.as_ref().map(js_num).unwrap_or_else(|| "0".into())
}

/* ------------------------------- view state ---------------------------- */

/// Workspace drag state — see [`SidebarView::ws_drag`].
#[derive(Debug, Clone)]
pub struct WsDragState {
    /// Drag machine id — cross-machine drops never fire (canonical
    /// `drag.machine !== machineId` guard).
    pub machine: String,
    /// Dragged workspace id (`workspace.move` payload on commit).
    pub id: String,
    /// Pointer y at press — the 4px activation threshold anchor.
    pub start_y: f32,
    /// The drag passed its threshold; click-select is suppressed.
    pub active: bool,
    /// Live canonical insert index within the drag machine's ordered
    /// workspace list (pre-removal; `len` appends).
    pub drop: Option<usize>,
}

pub struct SidebarView {
    query: String,
    collapsed: HashMap<String, bool>,
    shelves: HashMap<String, bool>,
    shelf_limits: HashMap<String, usize>,
    /// Machine folder id under the pointer (hover-reveal "+" affordance).
    hovered_folder: Option<String>,
    /// In-flight workspace drag-reorder (canonical `WorkspaceSidebar`
    /// HTML5 drag, issue #111/#1015): press origin + machine + ws id,
    /// active past a 4px vertical threshold; `drop` is the live
    /// pre-removal insert index within the drag machine's ordered
    /// workspace list. Disabled while searching.
    ws_drag: Option<WsDragState>,
    /// Shelf flags changed this frame → persisted at end of `render`.
    shelves_dirty: bool,
    /// Workspace context-menu anchor + `(machine_id, workspace_id)`
    /// while open — the `WorkspaceRow` `ContextMenu` port (#1015).
    /// `Rc<RefCell>` so the trigger, the dismiss overlay and the item
    /// closures all share one open-state without `&mut` borrow chains.
    ws_menu: Rc<RefCell<Option<(cpui::Rect, String, String)>>>,
    /// Pending workspace close confirmation — `(machine_id,
    /// workspace_id)` while the `confirmCloseWorkspace` dialog is open
    /// (#1015; canonical `WorkspaceSidebar.tsx` `confirmClose` /
    /// `requestClose`, issue #85).
    confirm_close: Rc<RefCell<Option<(String, String)>>>,
    /// Machine-folder context-menu anchor + machine id while open —
    /// the `MachineFolderHeader` `ContextMenu` port (#1015).
    folder_menu: Rc<RefCell<Option<(cpui::Rect, String)>>>,
    /// Agent context-menu anchor + `(machine_id, workspace_id,
    /// pane_id)` while open — the `AgentRow` `ContextMenu` port
    /// (#1015). The organize section renders from the `InboxView`
    /// projection passed to `render` (plugin-backed per ADR-0011).
    agent_menu: Rc<RefCell<Option<AgentMenuTarget>>>,
    /// Organize mutations queued by agent-menu item closures — the
    /// shell drains them into `InboxView::organize` after render
    /// (`inboxOrganize` parity; closures can't hold `&mut`).
    inbox_actions: Rc<RefCell<Vec<InboxAction>>>,
    /// Hovered agent row's `(anchor rect, AgentHoverCard props)` —
    /// reset each frame before the shelves render and re-set by the
    /// hovered `agent_row` (`AgentRow`'s `Tooltip`/`AgentHoverCard`,
    /// #1015; shows immediately, no canonical open delay).
    hover_card: Option<(cpui::Rect, Value)>,
    /// Hash a context-menu item asked to navigate to — drained by
    /// `render` after the menu so the `&mut Router` stays out of the
    /// `FnOnce` item closures. `Rc<RefCell>` lets the item closures
    /// record the target without a `&mut` borrow chain.
    pending_nav: Rc<RefCell<Option<String>>>,
    cx: MountCx,
    cx_dark: bool,
}

impl SidebarView {
    pub fn new(storage: &LocalStorage) -> Self {
        let mut shelves = HashMap::new();
        let mut shelf_limits = HashMap::new();
        for section in AGENT_SECTIONS {
            let key = section_key(section);
            let expanded = storage
                .get_json(&format!("{SHELF_KEY_PREFIX}{key}"))
                .and_then(|v| v.as_bool())
                .unwrap_or_else(|| agent_shelf_default_expanded(section));
            shelves.insert(key.to_string(), expanded);
            shelf_limits.insert(key.to_string(), agent_shelf_initial_limit(section));
        }
        SidebarView {
            query: String::new(),
            collapsed: HashMap::new(),
            shelves,
            shelf_limits,
            hovered_folder: None,
            ws_drag: None,
            shelves_dirty: false,
            ws_menu: Rc::new(RefCell::new(None)),
            confirm_close: Rc::new(RefCell::new(None)),
            folder_menu: Rc::new(RefCell::new(None)),
            agent_menu: Rc::new(RefCell::new(None)),
            inbox_actions: Rc::new(RefCell::new(Vec::new())),
            hover_card: None,
            pending_nav: Rc::new(RefCell::new(None)),
            cx: MountCx::new(tokens(true), true),
            cx_dark: true,
        }
    }

    /// Drain queued agent-menu organize mutations — the shell calls
    /// this after `render` and forwards each action to
    /// `InboxView::organize`.
    pub fn take_inbox_actions(&self) -> Vec<InboxAction> {
        std::mem::take(&mut *self.inbox_actions.borrow_mut())
    }

    fn ensure_cx(&mut self, dark: bool) {
        if dark != self.cx_dark {
            self.cx = MountCx::new(tokens(dark), dark);
            self.cx_dark = dark;
        }
    }

    /// Render the sidebar column inside the resizable split. `active` is
    /// the route `(machine, workspace)` pair — `None` until a workspace
    /// route resolves (TS `activeMachineId`/`activeWorkspaceId` null).
    ///
    /// Shelf expansion writes are queued, not persisted here:
    /// `LocalStorage` rewrites the whole document per `set_json`, so the
    /// shell drains [`Self::take_shelf_writes`] through the single store
    /// owner (`PanelState.store`) after the frame.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        ui: &mut Ui<'_>,
        bridge: &BridgeHost,
        router: &mut Router,
        machine: &str,
        active: Option<(&str, &str)>,
        worktrees: &WorktreeIndex,
        inbox: &InboxView,
        confirm_close_ws: bool,
    ) {
        self.ensure_cx(ui.theme().is_dark());
        let bg = self.cx.tokens.sidebar;
        // `surface-grain` parity: the canonical sidebar layers the SVG
        // turbulence tile over `bg-sidebar`; paint it as the stack's
        // first child so content rows composite above it.
        ui.stack().w_fill().h_fill().bg(bg).children(|ui| {
            ui.custom(
                crate::grain::SIDEBAR_TAG,
                cpui::Sizing::FILL,
                cpui::Sizing::FILL,
                // Static tile — see the CONTENT_TAG revision note
                // (issue #1180).
                cpui::CustomOptions::new().revision(0),
            );
            ui.column().w_fill().h_fill().children(|ui| {
                chrome_header(ui, self, bridge, router, active);
                search_block(ui, self, bridge);
                body(ui, self, bridge, router, machine, active, worktrees, inbox);
                footer(ui, self, bridge, router);
            });
        });
        // Workspace context menu — transient state set by a row's
        // secondary click; rendered after the column so `router` is
        // free for the Focus item's navigate. The `borrow().clone()` is
        // hoisted into a `let` so the shared `Ref` drops before the
        // menu body runs — an `if let` scrutinee temporary would live
        // for the whole body and `borrow_mut` inside the menu's click
        // handlers would panic (#1199).
        let ws_menu_open = self.ws_menu.borrow().clone();
        if let Some((anchor, mid, wsid)) = ws_menu_open {
            workspace_context_menu(
                ui,
                bridge,
                machine,
                anchor,
                WsTarget {
                    machine_id: &mid,
                    ws_id: &wsid,
                },
                &mut self.cx,
                WsMenuCx {
                    pending_nav: self.pending_nav.clone(),
                    ws_menu: self.ws_menu.clone(),
                    confirm_close: self.confirm_close.clone(),
                    confirm_close_ws,
                },
            );
        }
        let folder_menu_open = self.folder_menu.borrow().clone();
        if let Some((anchor, mid)) = folder_menu_open {
            folder_context_menu(
                ui,
                bridge,
                anchor,
                &mid,
                &mut self.cx,
                self.folder_menu.clone(),
                self.pending_nav.clone(),
            );
        }
        let agent_menu_open = self.agent_menu.borrow().clone();
        if let Some((anchor, m, wsid, pid)) = agent_menu_open {
            agent_context_menu(
                ui,
                bridge,
                machine,
                anchor,
                AgentRowRef {
                    machine_id: &m,
                    workspace_id: &wsid,
                    pane_id: &pid,
                },
                &mut self.cx,
                AgentMenuCx {
                    pending_nav: self.pending_nav.clone(),
                    agent_menu: self.agent_menu.clone(),
                },
                self.inbox_actions.clone(),
                inbox,
            );
        }
        if let Some((anchor, props)) = self.hover_card.clone() {
            agent_hover_card(ui, anchor, &props, &mut self.cx);
        }
        let confirm_close_open = self.confirm_close.borrow().clone();
        if let Some((m, wsid)) = confirm_close_open {
            confirm_close_dialog(
                ui,
                bridge,
                worktrees,
                &mut self.cx,
                &m,
                &wsid,
                self.confirm_close.clone(),
            );
        }
        // Drain a context-menu navigation request now that `router` is
        // free (the item closures only record the target hash).
        if let Some(hash) = self.pending_nav.borrow_mut().take() {
            router.navigate(&hash);
        }
    }

    /// Drain pending `herdr-t3:sidebar:agents:{section}` writes —
    /// `(storage_key_suffix, expanded)` pairs, cleared on read.
    pub fn take_shelf_writes(&mut self) -> Vec<(String, bool)> {
        if !self.shelves_dirty {
            return Vec::new();
        }
        self.shelves_dirty = false;
        AGENT_SECTIONS
            .iter()
            .filter_map(|s| {
                let key = section_key(*s);
                self.shelves.get(key).map(|v| (key.to_string(), *v))
            })
            .collect()
    }
}

impl Default for SidebarView {
    fn default() -> Self {
        Self::new(&LocalStorage::in_memory())
    }
}

/* ------------------------------ small parts ---------------------------- */

/// Glyph painter — canonical lucide `Icon` at `size` px in `color`.
fn icon(ui: &mut Ui<'_>, icon: Icon, size: f32, color: cpui::Color) {
    ui.canvas(size, size).paint(move |p| {
        let (data, width) = icon.strokes();
        p.icon_strokes(data, width, cpui::Rect::new(0.0, 0.0, size, size), color);
    });
}

/* ---------------------------- chrome header ----------------------------- */

/// `SidebarChromeHeader` — 52px drag row: brand wordmark (→ `#/`),
/// Electron history back/forward, machine pill (multi-machine workspace
/// route only).
fn chrome_header(
    ui: &mut Ui<'_>,
    view: &SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    active: Option<(&str, &str)>,
) {
    let t = view.cx.tokens;
    let machines = machine_list(bridge);
    let pill = if machines.len() > 1 {
        active.and_then(|(m, _)| machines.iter().find(|mi| mid(mi) == m).map(mlab))
    } else {
        None
    };
    ui.row()
        .w_fill()
        .h(TOPBAR_H)
        .pl(titlebar_content_left())
        .pr(12.0)
        .items_center()
        .gap(8.0)
        .window_drag()
        .children(|ui| {
            let (_, brand) = aria_el(ui, Role::Button, "hoxay home")
                .h(28.0)
                .items_center()
                .children_with_response(|ui| {
                    ui.text("hoxay")
                        .text_size(14.0)
                        .font_semibold()
                        .text_color(t.foreground);
                });
            if brand.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if brand.clicked() {
                router.navigate("#/");
            }
            history_button(ui, router, true);
            history_button(ui, router, false);
            if let Some(label) = pill {
                // `Badge variant="outline"` environment pill.
                ui.row()
                    .h(28.0)
                    .px(8.0)
                    .items_center()
                    .rounded(6.0)
                    .border(1.0, t.border)
                    .children(|ui| {
                        ui.text(label)
                            .text_size(12.0)
                            .text_color(t.muted_foreground);
                    });
            }
        });
}

fn history_button(ui: &mut Ui<'_>, router: &mut Router, back: bool) {
    let label = if back {
        "Navigate back"
    } else {
        "Navigate forward"
    };
    let t = ui.theme();
    let enabled = router.can_navigate_history(if back {
        HistoryDirection::Back
    } else {
        HistoryDirection::Forward
    });
    let color = if enabled {
        t.foreground
    } else {
        t.muted_foreground.alpha(0.5)
    };
    let (_, response) = aria_el(ui, Role::Button, label)
        .w(28.0)
        .h(28.0)
        .items_center()
        .justify_center()
        .rounded(6.0)
        .when(enabled, |r| r.hover(|s| s.bg(t.muted)))
        .disabled(!enabled)
        .children_with_response(|ui| {
            icon(
                ui,
                if back {
                    Icon::ArrowLeft
                } else {
                    Icon::ArrowRight
                },
                14.0,
                color,
            );
        });
    if response.hovered() && enabled {
        ui.set_cursor(CursorIcon::Pointer);
    }
    if response.clicked() && enabled {
        router.navigate_history(if back {
            HistoryDirection::Back
        } else {
            HistoryDirection::Forward
        });
    }
}

/* ------------------------------- search row ---------------------------- */

/// `fixedHeader`: search `SidebarInput` + "New workspace" icon button +
/// hairline. Search text lives in `view.query` (live `text_input`).
/// Canonical `newWorkspace` (bridge.ts): `ensureMachine` first — a
/// `machine_connect` client frame; the bridge connects on demand —
/// then `workspace.create {focus}`. CPUI cannot await reachability
/// inside the frame loop, so the connect-then-create ordering is the
/// faithful approximation (recorded). The `navigate("#/")` tail rides
/// `pending_nav` at each call site.
fn new_workspace(bridge: &BridgeHost, machine: &str) {
    let _ = bridge.send_client_frame(json!({
        "type": "machine_connect",
        "machine": machine,
    }));
    let _ = bridge.rpc(machine, "workspace.create", json!({ "focus": true }));
}

fn search_block(ui: &mut Ui<'_>, view: &mut SidebarView, bridge: &BridgeHost) {
    let t = view.cx.tokens;
    ui.column().w_fill().p(CONTENT_INSET).children(|ui| {
        ui.row()
            .w_fill()
            .h(32.0)
            .items_center()
            .gap(4.0)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(32.0)
                    .items_center()
                    .gap(8.0)
                    .px(8.0)
                    .py(6.0)
                    .rounded(6.0)
                    .hover(|s| s.bg(t.sidebar_row_hover))
                    .children(|ui| {
                        icon(ui, Icon::Search, 16.0, t.sidebar_muted_foreground);
                        let _ = ui
                            .text_input(&mut view.query)
                            .unstyled()
                            .placeholder("Search")
                            .clearable()
                            // Canonical `onSearchKeyDown`: Escape clears
                            // the query and keeps focus.
                            .escape_clears();
                    });
                // `SidebarHeaderIconButton` "New workspace" — target =
                // first online machine, else local, else first.
                let machines = machine_list(bridge);
                let target = machines
                    .iter()
                    .find(|m| m.status.as_deref() == Some("online"))
                    .or_else(|| machines.iter().find(|m| mid(m) == "local"))
                    .or_else(|| machines.first())
                    .map(|m| mid(m).to_string());
                let (_, btn) = aria_el(ui, Role::Button, "New workspace")
                    .w(28.0)
                    .h(28.0)
                    .items_center()
                    .justify_center()
                    .rounded(CONTROL_RADIUS)
                    .hover(|s| s.bg(t.sidebar_row_hover))
                    .children_with_response(|ui| {
                        icon(ui, Icon::SquarePen, 16.0, t.sidebar_muted_foreground);
                    });
                if btn.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if btn.clicked() {
                    if let Some(m) = target {
                        new_workspace(bridge, &m);
                        *view.pending_nav.borrow_mut() = Some("#/".to_string());
                    }
                }
            });
    });
    ui.column().w_fill().h(1.0).bg(t.sidebar_border.alpha(0.6));
}

/* --------------------------------- body -------------------------------- */

#[allow(clippy::too_many_arguments)]
fn body(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    machine: &str,
    active: Option<(&str, &str)>,
    worktrees: &WorktreeIndex,
    inbox: &InboxView,
) {
    let machines = machine_list(bridge);
    let searching = !view.query.trim().is_empty();
    let q = view.query.trim().to_lowercase();

    // Folder-header hover reveal, one frame late (same pattern as
    // `tab_hover`): `take` reads last frame's hovered machine and
    // clears the slot, so a non-hovered row never clobbers a sibling
    // and a stale Some never survives the pointer leaving.
    let folder_hover_frame = view.hovered_folder.take();

    // `workspacesByMachine` — stale machines show no rows.
    let mut workspaces_by_machine: HashMap<String, Vec<&WorkspaceInfo>> = HashMap::new();
    for m in &machines {
        let id = mid(m).to_string();
        let ws: Vec<&WorkspaceInfo> = if machine_stale(m.status.as_deref()) {
            Vec::new()
        } else {
            bridge
                .snapshots
                .get(&id)
                .and_then(|s| s.workspaces.as_deref())
                .unwrap_or(&[])
                .iter()
                .collect()
        };
        workspaces_by_machine.insert(id, ws);
    }

    let mut filtered: Vec<(&MachineInfo, &WorkspaceInfo)> = Vec::new();
    for m in &machines {
        if let Some(wss) = workspaces_by_machine.get(mid(m)) {
            for ws in wss {
                let branch = worktrees.branch(mid(m), ws.workspace_id.as_deref().unwrap_or(""));
                let title = workspace_title(ws, branch).to_lowercase();
                let id = ws.workspace_id.as_deref().unwrap_or("").to_lowercase();
                if q.is_empty() || title.contains(&q) || id.contains(&q) {
                    filtered.push((m, *ws));
                }
            }
        }
    }
    let grouped = !searching && machines.len() > 1;
    let total_workspaces: usize = workspaces_by_machine.values().map(Vec::len).sum();
    // `awaitingFirstSnapshots` — any live machine without its first
    // snapshot suppresses the empty state.
    let snapshots_pending = machines
        .iter()
        .any(|m| !machine_stale(m.status.as_deref()) && !bridge.snapshots.contains_key(mid(m)));

    let model = agent_model(&machines, bridge, worktrees, active, inbox);
    let tokens = view.cx.tokens;
    let (win_w, win_h) = ui.window_size();
    let _ = win_w;
    let body_h = (win_h - TOPBAR_H - SEARCH_BLOCK_H - FOOTER_H).max(0.0);
    let dock_h = agents_dock_height(&model, view, body_h);
    let list_h = (body_h - dock_h).max(0.0);

    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h(list_h).children(|ui| {
            // Visible workspace rows this frame — `(machine, ws_id,
            // index-in-machine, rect)` feeding the drag state machine
            // below (canonical `orderedIds` + row hit-testing).
            let mut row_entries: Vec<(String, String, usize, cpui::Rect)> = Vec::new();
            ui.scroll().w_fill().h_fill().children(|ui| {
                if searching && filtered.is_empty() {
                    center_note(ui, "No workspaces found", tokens);
                }
                if !searching && total_workspaces == 0 && !snapshots_pending {
                    empty_state(ui, bridge, &machines, tokens, view.pending_nav.clone());
                }
                // Connection note — canonical `WorkspaceSidebar` status
                // line (`px-2 py-2 text-center text-2xs
                // text-sidebar-muted-foreground`) whenever
                // `bridge.connection !== "open"`: "Connecting…" while
                // connecting, "Bridge disconnected — retrying…" once a
                // previously-live link drops (#1015). `bridge_connection`
                // maps the local machine's `machine_status` onto the
                // canonical tri-state.
                let connection_note = match bridge.bridge_connection() {
                    "open" => None,
                    "connecting" => Some("Connecting to herdr…"),
                    _ => Some("Bridge disconnected — retrying…"),
                };
                if let Some(note) = connection_note {
                    ui.row()
                        .w_fill()
                        .px(8.0)
                        .py(8.0)
                        .justify_center()
                        .children(|ui| {
                            ui.text(note.to_string())
                                .text_size(11.0)
                                .text_color(tokens.sidebar_muted_foreground)
                                .text_align(cpui::Align::Center)
                                .w_fill();
                        });
                }
                surface(ui, Role::List, "Workspaces", true, false, |ui| {
                    ui.column()
                        .w_fill()
                        .px(CONTENT_INSET)
                        .gap(1.0)
                        .children(|ui| {
                            // Drag-reorder render state (canonical
                            // `WorkspaceSidebar` HTML5 drag, issue #111):
                            // dragged row `opacity-60`, full-width 2px
                            // primary insert bar at the row gap.
                            let ws_drag_render = view.ws_drag.as_ref().and_then(|d| {
                                if d.active {
                                    Some((d.machine.clone(), d.id.clone(), d.drop))
                                } else {
                                    None
                                }
                            });
                            let ws_dragging = view
                                .ws_drag
                                .as_ref()
                                .map(|d| d.active)
                                .unwrap_or(false);
                            let primary = tokens.primary;
                            if grouped {
                                for m in &machines {
                                    let id = mid(m).to_string();
                                    let wss =
                                        workspaces_by_machine.get(&id).cloned().unwrap_or_default();
                                    let collapsed = view.collapsed.get(&id).copied().unwrap_or(false);
                                    let revealed = folder_hover_frame.as_deref() == Some(mid(m));
                                    folder_header(ui, view, bridge, m, wss.len(), collapsed, revealed);
                                    if !collapsed {
                                        let ws_len = wss.len();
                                        for (ws_index, ws) in wss.iter().enumerate() {
                                            let branch = worktrees.branch(
                                                mid(m),
                                                ws.workspace_id.as_deref().unwrap_or(""),
                                            );
                                            let is_active = active
                                                == Some((
                                                    mid(m),
                                                    ws.workspace_id.as_deref().unwrap_or(""),
                                                ));
                                            let wsid =
                                                ws.workspace_id.clone().unwrap_or_default();
                                            let row_machine = id.clone();
                                            let is_dragged = ws_drag_render
                                                .as_ref()
                                                .map(|(dm, did, _)| {
                                                    dm == &row_machine && did == &wsid
                                                })
                                                .unwrap_or(false);
                                            let insert_here = ws_drag_render
                                                .as_ref()
                                                .and_then(|(dm, _, d)| {
                                                    if dm == &row_machine { *d } else { None }
                                                })
                                                .map(|d| d == ws_index)
                                                .unwrap_or(false);
                                            if insert_here {
                                                ws_insert_bar(ui, primary);
                                            }
                                            let (rect, pressed) = workspace_row(
                                                ui, view, bridge, router, machine, m, ws, branch, true,
                                                is_active, is_dragged, ws_dragging,
                                            );
                                            row_entries.push((
                                                row_machine.clone(),
                                                wsid.clone(),
                                                ws_index,
                                                rect,
                                            ));
                                            if pressed && !searching {
                                                if let Some((_, y)) = ui.input().pointer {
                                                    view.ws_drag = Some(WsDragState {
                                                        machine: row_machine.clone(),
                                                        id: wsid.clone(),
                                                        start_y: y,
                                                        active: false,
                                                        drop: None,
                                                    });
                                                }
                                            }
                                        }
                                        // End-of-machine insert bar.
                                        let end_insert = ws_drag_render
                                            .as_ref()
                                            .and_then(|(dm, _, d)| {
                                                if dm == &id { *d } else { None }
                                            })
                                            .map(|d| d == ws_len)
                                            .unwrap_or(false);
                                        if end_insert {
                                            ws_insert_bar(ui, primary);
                                        }
                                    }
                                }
                            } else {
                                let mut per_machine_index: HashMap<String, usize> = HashMap::new();
                                for (m, ws) in &filtered {
                                    let branch = worktrees
                                        .branch(mid(m), ws.workspace_id.as_deref().unwrap_or(""));
                                    let is_active = active
                                        == Some((mid(m), ws.workspace_id.as_deref().unwrap_or("")));
                                    let row_machine = mid(m).to_string();
                                    let ws_index = {
                                        let c = per_machine_index
                                            .entry(row_machine.clone())
                                            .or_insert(0);
                                        let i = *c;
                                        *c += 1;
                                        i
                                    };
                                    let wsid = ws.workspace_id.clone().unwrap_or_default();
                                    let is_dragged = ws_drag_render
                                        .as_ref()
                                        .map(|(dm, did, _)| dm == &row_machine && did == &wsid)
                                        .unwrap_or(false);
                                    let insert_here = ws_drag_render
                                        .as_ref()
                                        .and_then(|(dm, _, d)| {
                                            if dm == &row_machine { *d } else { None }
                                        })
                                        .map(|d| d == ws_index)
                                        .unwrap_or(false);
                                    if insert_here {
                                        ws_insert_bar(ui, primary);
                                    }
                                    let (rect, pressed) = workspace_row(
                                        ui, view, bridge, router, machine, m, ws, branch, false,
                                        is_active, is_dragged, ws_dragging,
                                    );
                                    row_entries.push((
                                        row_machine.clone(),
                                        wsid.clone(),
                                        ws_index,
                                        rect,
                                    ));
                                    if pressed && !searching {
                                        if let Some((_, y)) = ui.input().pointer {
                                            view.ws_drag = Some(WsDragState {
                                                machine: row_machine.clone(),
                                                id: wsid.clone(),
                                                start_y: y,
                                                active: false,
                                                drop: None,
                                            });
                                        }
                                    }
                                }
                                // End-of-list insert bar (flat mode — the
                                // single drag machine's tail).
                                if let Some((dm, _, Some(d))) = ws_drag_render.as_ref() {
                                    let tail = per_machine_index.get(dm).copied().unwrap_or(0);
                                    if *d == tail {
                                        ws_insert_bar(ui, primary);
                                    }
                                }
                            }
                        });
                });
            });
            // Workspace drag state machine — vertical variant of the
            // tab/chip drags: 4px threshold, y-midpoint insert index
            // within the drag machine's rows (cross-machine and
            // dragged-row hovers never update, canonical dragover
            // guards), release commit `workspace.move` — herdr
            // `insert_index` is pre-removal, adjacent drops no-op
            // (`moveInsertIndex`, herdr 0.9.5). Releasing outside
            // the machine's rows or back on the dragged row cancels.
            let mut held_ws_drag = view.ws_drag.take();
            if let Some(drag) = held_ws_drag.as_mut() {
                if ui.input().down {
                    if let Some((_, y)) = ui.input().pointer {
                        if !drag.active && (y - drag.start_y).abs() > 4.0 {
                            drag.active = true;
                        }
                        if drag.active {
                            for (m, id, idx, r) in &row_entries {
                                if *m != drag.machine || *id == drag.id {
                                    continue;
                                }
                                if y >= r.y && y < r.y + r.h {
                                    drag.drop = Some(
                                        if y < r.y + r.h / 2.0 { *idx } else { *idx + 1 },
                                    );
                                    break;
                                }
                            }
                        }
                    }
                } else {
                    let commit = drag
                        .active
                        .then(|| (drag.machine.clone(), drag.id.clone(), drag.drop));
                    held_ws_drag = None;
                    if let Some((dmach, did, drop)) = commit {
                        let over_target = ui
                            .input()
                            .pointer
                            .map(|(_, y)| {
                                row_entries.iter().any(|(m, id, _, r)| {
                                    *m == dmach && *id != did && y >= r.y && y < r.y + r.h
                                })
                            })
                            .unwrap_or(false);
                        if let (Some(to), true) = (drop, over_target) {
                            let ordered: Vec<String> = workspaces_by_machine
                                .get(&dmach)
                                .map(|wss| {
                                    wss.iter()
                                        .filter_map(|w| w.workspace_id.clone())
                                        .collect()
                                })
                                .unwrap_or_default();
                            if let Some(from) = ordered.iter().position(|id| *id == did) {
                                if to != from && to != from + 1 {
                                    let _ = bridge.rpc(
                                        &dmach,
                                        "workspace.move",
                                        json!({
                                            "workspace_id": did,
                                            "insert_index": to,
                                        }),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            view.ws_drag = held_ws_drag;
        });
        // Hover-card state is per-frame: the hovered `agent_row`
        // re-sets it below; no row hovered → card hides.
        view.hover_card = None;
        agents_dock(ui, view, bridge, router, machine, &model, dock_h);
    });
}

/// Canonical empty-search note: `px-2 py-6 text-center text-xs
/// text-sidebar-muted-foreground`.
fn center_note(ui: &mut Ui<'_>, s: &str, t: crate::tokens::Tokens) {
    ui.row()
        .w_fill()
        .px(8.0)
        .py(24.0)
        .justify_center()
        .children(|ui| {
            ui.text(s.to_string())
                .text_size(12.0)
                .text_color(t.sidebar_muted_foreground)
                .text_align(cpui::Align::Center)
                .w_fill();
        });
}

/// `No workspaces yet` + bordered "New workspace" CTA.
fn empty_state(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machines: &[MachineInfo],
    t: crate::tokens::Tokens,
    pending_nav: Rc<RefCell<Option<String>>>,
) {
    let target = machines.first().map(|m| mid(m).to_string());
    ui.row()
        .w_fill()
        .px(8.0)
        .py(24.0)
        .justify_center()
        .children(|ui| {
            ui.column().w_fill().items_center().gap(8.0).children(|ui| {
                ui.text("No workspaces yet")
                    .text_size(12.0)
                    .text_color(t.muted_foreground.alpha(0.7))
                    .text_align(cpui::Align::Center)
                    .w_fill();
                let (_, btn) = aria_el(ui, Role::Button, "New workspace")
                    .h(24.0)
                    .px(10.0)
                    .items_center()
                    .gap(6.0)
                    .rounded(6.0)
                    .border(1.0, t.border)
                    .hover(|s| s.bg(t.sidebar_row_hover))
                    .children_with_response(|ui| {
                        icon(ui, Icon::Plus, 12.0, t.sidebar_muted_foreground);
                        ui.text("New workspace")
                            .text_size(12.0)
                            .text_color(t.sidebar_muted_foreground);
                    });
                if btn.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if btn.clicked() {
                    if let Some(m) = target {
                        new_workspace(bridge, &m);
                        *pending_nav.borrow_mut() = Some("#/".to_string());
                    }
                }
            });
        });
}

/* --------------------------- machine folder ---------------------------- */

/// `MachineFolderHeader` — disclosure row; hover "+" opens a new
/// workspace on that machine; secondary click opens the folder
/// `ContextMenu` (#1015).
fn folder_header(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    machine: &MachineInfo,
    count: usize,
    collapsed: bool,
    show_plus: bool,
) {
    let t = view.cx.tokens;
    let id = mid(machine).to_string();
    let offline = !matches!(
        machine.status.as_deref(),
        Some("online") | Some("connecting")
    );
    let aria_label = mlab(machine);
    aria_row(ui, &aria_label, |ui| {
        let plus_clicked_out = std::rc::Rc::new(std::cell::RefCell::new(false));
        let (_, response) = aria_el(ui, Role::Button, &aria_label)
            .w_fill()
            .h(32.0)
            .px(ROW_INSET)
            .items_center()
            .gap(10.0)
            .rounded(CONTROL_RADIUS)
            .hover(|s| s.bg(t.sidebar_row_hover))
            .children_with_response(|ui| {
                icon(
                    ui,
                    if offline {
                        Icon::WifiOff
                    } else {
                        Icon::Monitor
                    },
                    16.0,
                    t.sidebar_muted_foreground,
                );
                ui.text(mlab(machine))
                    .text_size(14.0)
                    .font_medium()
                    .text_color(if offline {
                        t.sidebar_muted_foreground
                    } else {
                        t.sidebar_foreground.alpha(0.9)
                    });
                ui.spacer();
                // Canonical hides the count on group-hover
                // (`group-hover/project-folder:invisible`) — invisible,
                // not removed: transparent ink keeps the width so the
                // chevron never shifts.
                if collapsed {
                    ui.text(count.to_string())
                        .text_size(12.0)
                        .text_color(if show_plus {
                            t.sidebar_muted_foreground.alpha(0.0)
                        } else {
                            t.sidebar_muted_foreground
                        });
                }
                // Hover-revealed "+" — canonical `absolute inset-y-0
                // right-6` overlay button (`opacity-0` → group-hover),
                // `New workspace on {label}`; zero-width slot + negative
                // offset keeps it out of the row layout (chevron position
                // unchanged), one-frame reveal lag like `tab_hover`.
                ui.row().w(0.0).h(24.0).children(|ui| {
                    if show_plus {
                        let plus_label = format!("New workspace on {}", mlab(machine));
                        let (_, plus) = aria_el(ui, Role::Button, &plus_label)
                            .w(24.0)
                            .h(24.0)
                            .items_center()
                            .justify_center()
                            .rounded(4.0)
                            .hover(|r| r.bg(t.sidebar_row_hover))
                            .offset(-30.0, 0.0)
                            .children_with_response(|ui| {
                                icon(ui, Icon::Plus, 14.0, t.sidebar_muted_foreground);
                            });
                        if plus.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        ui.tooltip(&plus, plus_label);
                        if plus.clicked() {
                            new_workspace(bridge, &id);
                            *view.pending_nav.borrow_mut() = Some("#/".to_string());
                            *plus_clicked_out.borrow_mut() = true;
                        }
                    }
                });
                if collapsed || count > 0 {
                    icon(ui, Icon::ChevronDown, 12.0, t.sidebar_muted_foreground);
                }
            });
        // Only the hovered row writes — non-hovered rows must not clobber
        // a later/earlier sibling's Some (multi-machine ordering); the
        // per-frame reset in `body` clears stale state instead.
        if response.hovered() {
            view.hovered_folder = Some(id.clone());
        }
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let plus_clicked = *plus_clicked_out.borrow();
        if response.clicked() && !plus_clicked {
            view.collapsed.insert(id.clone(), !collapsed);
        }
        // `ContextMenuTrigger` — right-click opens the folder context menu
        // anchored at the header row (#1015 parity with
        // `MachineFolderHeader`).
        if response.secondary_clicked() {
            *view.folder_menu.borrow_mut() = Some((response.rect(), id.clone()));
        }
    });
}

/// Machine-folder `ContextMenu` — right-click on a `MachineFolderHeader`
/// (#1015 parity with `WorkspaceSidebar.tsx`): Connect when the machine
/// is offline (`machine_connect` client frame), Disconnect otherwise
/// (`machine_disconnect`), plus "New workspace here"
/// (`workspace.create` + `focus` — canonical `newWorkspaceOn`;
/// `ensureMachine`+`navigate("#/")` land via `new_workspace` +
/// `pending_nav`). Anchored below the header, `align=Start`, light-dismiss.
fn folder_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    anchor: cpui::Rect,
    machine_id: &str,
    cx: &mut MountCx,
    folder_menu: Rc<RefCell<Option<(cpui::Rect, String)>>>,
    pending_nav: Rc<RefCell<Option<String>>>,
) {
    let t = cx.tokens;
    let machine = machine_id.to_string();
    let offline = bridge
        .machines
        .iter()
        .find(|m| mid(m) == machine)
        .map(|m| !matches!(m.status.as_deref(), Some("online") | Some("connecting")))
        .unwrap_or(false);

    let fm = folder_menu.clone();
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if r.clicked() {
            *fm.borrow_mut() = None;
        }
    });
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        ui.column()
            .min_w(160.0)
            .rounded(8.0)
            .border(1.0, t.dropdown_glass_border)
            .bg(t.dropdown_glass)
            .p(4.0)
            .aria_role(Role::Menu)
            .aria_label("Folder menu")
            .children(|ui| {
                let item = |ui: &mut Ui<'_>,
                            icon_name: Option<Icon>,
                            label: &str,
                            on_click: Box<dyn FnOnce()>| {
                    let has_icon = icon_name.is_some();
                    let icon_color = t.muted_foreground.alpha(0.8);
                    let (_, r) = aria_el(ui, Role::MenuItem, label)
                        .min_h(28.0)
                        .w_fill()
                        .items_center()
                        .rounded(4.0)
                        .when(has_icon, |x| x.pl(6.0).pr(8.0).gap(6.0))
                        .when(!has_icon, |x| x.px(8.0))
                        .hover(|s| s.bg(t.accent))
                        .children_with_response(|ui| {
                            if let Some(name) = icon_name {
                                icon(ui, name, 16.0, icon_color);
                            }
                            ui.text(label.to_string())
                                .text_size(14.0)
                                .text_color(t.foreground);
                        });
                    if r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        on_click();
                        *folder_menu.borrow_mut() = None;
                    }
                };

                if offline {
                    let m = machine.clone();
                    item(
                        ui,
                        Some(Icon::Wifi),
                        "Connect",
                        Box::new(move || {
                            bridge.machine_connect(&m);
                        }),
                    );
                } else {
                    let m = machine.clone();
                    item(
                        ui,
                        Some(Icon::WifiOff),
                        "Disconnect",
                        Box::new(move || {
                            bridge.machine_disconnect(&m);
                        }),
                    );
                }
                let m = machine.clone();
                let pn = pending_nav.clone();
                item(ui, Some(Icon::SquarePen), "New workspace here", Box::new(move || {
                    new_workspace(bridge, &m);
                    *pn.borrow_mut() = Some("#/".to_string());
                }));
            });
    });
}

/* ---------------------------- workspace row ---------------------------- */

/// Drop-insert bar for workspace drag-reorder — canonical `absolute
/// h-0.5 w-full bg-primary` at the target row's edge. Rendered as a
/// zero-height column child whose 2px bar floats up over the 1px row
/// gap (zero-height slot + negative offset — the same overlay trick
/// as the horizontal tab/chip insert bars).
fn ws_insert_bar(ui: &mut Ui<'_>, primary: cpui::Color) {
    ui.row().w_fill().h(0.0).children(|ui| {
        ui.container(cpui::Style::default().w(cpui::Sizing::FILL).h(2.0))
            .offset(0.0, -1.0)
            .bg(primary)
            .children(|_| {});
    });
}

/// `WorkspaceRow` — two-line row: identity glyph sm + title + meta
/// (branch · `Nt · Np` · machine label on flat rows).
#[allow(clippy::too_many_arguments)]
fn workspace_row(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    current_machine: &str,
    machine: &MachineInfo,
    ws: &WorkspaceInfo,
    branch: Option<&str>,
    in_folder: bool,
    is_active: bool,
    is_dragged: bool,
    suppress_click: bool,
) -> (cpui::Rect, bool) {
    let ws_id = ws.workspace_id.clone().unwrap_or_default();
    if ws_id.is_empty() {
        return (cpui::Rect::default(), false);
    }
    let title = workspace_title(ws, branch);
    let mut meta: Vec<String> = Vec::new();
    if let Some(b) = branch {
        if title != b {
            meta.push(b.to_string());
        }
    }
    meta.push(format!(
        "{}t · {}p",
        opt_count(&ws.tab_count),
        opt_count(&ws.pane_count)
    ));
    if !in_folder {
        meta.push(mlab(machine));
    }
    let status = ws.agent_status.clone().unwrap_or_else(|| "idle".into());
    let m = mid(machine).to_string();
    let wsid = ws_id.clone();
    let cur = current_machine.to_string();
    let t = view.cx.tokens;
    let mut aria_label = title.clone();
    aria_label.push_str(&format!(" — {}", meta.join(" · ")));
    if !in_folder {
        aria_label.push_str(&format!(", {}", mlab(machine)));
    }
    let mut row_out = (cpui::Rect::default(), false);
    aria_row(ui, &aria_label, |ui| {
        let (_, response) = aria_el(ui, Role::Button, &aria_label)
            .w_fill()
            .py(6.0)
            .when(in_folder, |r| r.pl(28.0).pr(ROW_INSET))
            .when(!in_folder, |r| r.px(ROW_INSET))
            .items_center()
            .gap(10.0)
            .rounded(CONTROL_RADIUS)
            .when(is_active, |r| r.bg(t.sidebar_row_selected))
            .when(!is_active, |r| r.hover(|s| s.bg(t.sidebar_row_hover)))
            .when(is_dragged, |r| r.opacity(0.6))
            .children_with_response(|ui| {
                agent_status::render_identity(
                    ui,
                    &json!({"agent": "", "status": status.clone(), "size": "sm"}),
                    &[],
                    &mut view.cx,
                );
                ui.column().w_fill().gap(1.0).children(|ui| {
                    ui.text(title.clone())
                        .text_size(14.0)
                        .text_color(t.sidebar_foreground.alpha(0.9))
                        .when(is_active, |x| x.font_medium());
                    ui.text(meta.join(" · "))
                        .text_size(11.0)
                        .text_color(t.sidebar_muted_foreground);
                });
            });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let pressed = response.pressed();
        if response.clicked() && !suppress_click {
            bridge.select_workspace(&m, &wsid, &cur);
            router.navigate(&Router::workspace_hash(&m, &wsid));
        }
        // `ContextMenuTrigger` — right-click opens the workspace context
        // menu anchored at the row (#1015 parity with `WorkspaceRow`).
        if response.secondary_clicked() {
            *view.ws_menu.borrow_mut() = Some((response.rect(), m.clone(), wsid.clone()));
        }
        row_out = (response.rect(), pressed);
    });
    row_out
}

/// Workspace `ContextMenu` — right-click on a `WorkspaceRow` (#1015
/// parity with `WorkspaceRow.tsx`). Canonical order: Focus, Rename…,
/// New workspace here, Copy workspace ID, separator, Close
/// (destructive). Anchored below the row, `align=Start`,
/// light-dismiss overlay.
fn workspace_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    current_machine: &str,
    anchor: cpui::Rect,
    target: WsTarget<'_>,
    cx: &mut MountCx,
    menu: WsMenuCx,
) {
    let WsTarget { machine_id, ws_id } = target;
    let WsMenuCx {
        pending_nav,
        ws_menu,
        confirm_close,
        confirm_close_ws,
    } = menu;
    let t = cx.tokens;
    let mid = machine_id.to_string();
    let wsid = ws_id.to_string();
    let cur = current_machine.to_string();

    let wm = ws_menu.clone();
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if r.clicked() {
            *wm.borrow_mut() = None;
        }
    });
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        ui.column()
            .min_w(160.0)
            .rounded(8.0)
            .border(1.0, t.dropdown_glass_border)
            .bg(t.dropdown_glass)
            .p(4.0)
            .aria_role(Role::Menu)
            .aria_label("Workspace menu")
            .children(|ui| {
                let item = |ui: &mut Ui<'_>,
                            icon_name: Option<Icon>,
                            label: &str,
                            destructive: bool,
                            copy: Option<String>,
                            on_click: Option<Box<dyn FnOnce()>>| {
                    let fg = if destructive {
                        t.destructive
                    } else {
                        t.foreground
                    };
                    let has_icon = icon_name.is_some();
                    let icon_color = (if destructive {
                        t.destructive
                    } else {
                        t.muted_foreground
                    })
                    .alpha(0.8);
                    let (_, r) = aria_el(ui, Role::MenuItem, label)
                        .min_h(28.0)
                        .w_fill()
                        .items_center()
                        .rounded(4.0)
                        .when(has_icon, |x| x.pl(6.0).pr(8.0).gap(6.0))
                        .when(!has_icon, |x| x.px(8.0))
                        .hover(|s| s.bg(t.accent))
                        .children_with_response(|ui| {
                            if let Some(name) = icon_name {
                                icon(ui, name, 16.0, icon_color);
                            }
                            ui.text(label.to_string()).text_size(14.0).text_color(fg);
                        });
                    if r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        if let Some(f) = on_click {
                            f();
                        }
                        if let Some(text) = copy {
                            ui.copy_text(text);
                        }
                        *ws_menu.borrow_mut() = None;
                    }
                };
                let rpc = |method: &str, params: serde_json::Value| {
                    let (m, method, params) = (mid.clone(), method.to_string(), params);
                    Box::new(move || {
                        let _ = bridge.rpc(&m, &method, params);
                    }) as Box<dyn FnOnce()>
                };

                // Focus — same path as the row click: select + navigate.
                // Navigation is deferred through `pending_nav` (drained
                // by `render`) so `&mut Router` stays out of the closure.
                item(ui, Some(Icon::MousePointerClick), "Focus", false, None, {
                    let (m2, w2, c2) = (mid.clone(), wsid.clone(), cur.clone());
                    let nav = Router::workspace_hash(&m2, &w2);
                    let pn = pending_nav.clone();
                    Some(Box::new(move || {
                        bridge.select_workspace(&m2, &w2, &c2);
                        *pn.borrow_mut() = Some(nav);
                    }))
                });
                // Rename… — opens the shared `RenameDialog`; label from
                // the workspace's own snapshot info.
                item(ui, Some(Icon::Pencil), "Rename…", false, None, {
                    let ws_label = bridge
                        .snapshots
                        .get(&mid)
                        .and_then(|s| s.workspaces.as_deref())
                        .and_then(|ws| {
                            ws.iter()
                                .find(|w| w.workspace_id.as_deref() == Some(wsid.as_str()))
                        })
                        .map(|w| w.label.clone().unwrap_or_default())
                        .unwrap_or_default();
                    let rn = bridge.rename.clone();
                    let (m3, w3, l3) = (mid.clone(), wsid.clone(), ws_label);
                    Some(Box::new(move || {
                        *rn.borrow_mut() = Some(("workspace".to_string(), w3, l3, m3));
                    }))
                });
                item(ui, Some(Icon::SquarePen), "New workspace here", false, None, {
                    let m2 = mid.clone();
                    let pn = pending_nav.clone();
                    Some(Box::new(move || {
                        new_workspace(bridge, &m2);
                        *pn.borrow_mut() = Some("#/".to_string());
                    }) as Box<dyn FnOnce()>)
                });
                // Copy workspace ID — canonical `navigator.clipboard`
                // write; `ui.copy_text` is the cpui clipboard path.
                item(
                    ui,
                    Some(Icon::Copy),
                    "Copy workspace ID",
                    false,
                    Some(wsid.clone()),
                    None,
                );
                ui.column()
                    .h(9.0)
                    .w_fill()
                    .px(8.0)
                    .justify_center()
                    .children(|ui| {
                        ui.column().h(1.0).w_fill().bg(t.border);
                    });
                // Close — canonical `requestClose`: with
                // `confirmCloseWorkspace` on and `pane_count > 0` the
                // workspace-close dialog opens instead of sending
                // `workspace.close` immediately (issue #85).
                let pane_count = bridge
                    .snapshots
                    .get(&mid)
                    .and_then(|s| s.workspaces.as_deref())
                    .and_then(|ws| {
                        ws.iter()
                            .find(|w| w.workspace_id.as_deref() == Some(wsid.as_str()))
                    })
                    .and_then(|w| w.pane_count.as_ref())
                    .and_then(|n| n.as_f64())
                    .unwrap_or(0.0);
                item(ui, Some(Icon::X), "Close", true, None, {
                    let p = serde_json::json!({"workspace_id": wsid.clone()});
                    if confirm_close_ws && pane_count > 0.0 {
                        let (m4, w4, cc) = (mid.clone(), wsid.clone(), confirm_close.clone());
                        Some(Box::new(move || {
                            *cc.borrow_mut() = Some((m4, w4));
                        }))
                    } else {
                        Some(rpc("workspace.close", p))
                    }
                });
            });
    });
}

/* ------------------------------ agent shelves --------------------------- */

struct AgentModel<'a> {
    sections: AgentSections<'a>,
    signature_counts: HashMap<String, usize>,
    route_agent_key: Option<String>,
    /// Surviving organize records (`partitionAgents`' `organize`
    /// overlay) — snoozed rows read `until` for their meta line.
    organize: Map<String, Value>,
}

impl AgentModel<'_> {
    fn is_empty(&self) -> bool {
        AGENT_SECTIONS
            .iter()
            .all(|s| section_list(&self.sections, *s).is_empty())
    }
}

/// `collectAgentEntries` + `partitionAgents` + signature counts +
/// `routeAgentKey`, mirroring `WorkspaceSidebarBody`. The organize map
/// is the live `InboxView` projection (plugin-backed per ADR-0011 —
/// empty until each machine's inbox plugin reports `ready`).
fn agent_model<'a>(
    machines: &'a [MachineInfo],
    bridge: &'a BridgeHost,
    worktrees: &WorktreeIndex,
    active: Option<(&str, &str)>,
    inbox: &InboxView,
) -> AgentModel<'a> {
    let stale: HashSet<String> = machines
        .iter()
        .filter(|m| machine_stale(m.status.as_deref()))
        .map(|m| mid(m).to_string())
        .collect();
    let branches = worktrees.index();
    let entries = collect_agent_entries(machines, &bridge.snapshots, &stale, branches);

    let route_agent_key = active.and_then(|(am, _)| {
        let snap = bridge.snapshots.get(am)?;
        let pane_id = snap.focused_pane_id.clone()?;
        entries
            .iter()
            .find(|e| mid(e.machine) == am && e.agent.pane_id.as_deref() == Some(pane_id.as_str()))
            .map(agent_shelf_entry_key)
    });

    let unresolved: HashSet<String> = machines
        .iter()
        .filter(|m| machine_stale(m.status.as_deref()) || !bridge.snapshots.contains_key(mid(m)))
        .map(|m| mid(m).to_string())
        .collect();
    let unresolved_opt = if machines.is_empty() {
        None
    } else {
        Some(unresolved)
    };
    let organize = inbox.merged_organize_map();
    let (sections, organize_out) = partition_agents(entries, &organize, unresolved_opt.as_ref())
        .map(|p| (p.sections, p.organize))
        .unwrap_or_else(|_| (AgentSections::default(), Map::new()));

    let mut counts: HashMap<String, usize> = HashMap::new();
    for section in AGENT_SECTIONS {
        for e in section_list(&sections, section) {
            *counts
                .entry(state_projections::agent_row_signature(e))
                .or_default() += 1;
        }
    }
    AgentModel {
        sections,
        signature_counts: counts,
        route_agent_key,
        organize: organize_out,
    }
}

/// Dock height: natural shelf heights capped at 45% of the body region
/// (`max-h-[45%]` on the md+ dock).
fn agents_dock_height(model: &AgentModel<'_>, view: &SidebarView, body_h: f32) -> f32 {
    if model.is_empty() {
        return 0.0;
    }
    let mut natural = 0.0f32;
    for section in AGENT_SECTIONS {
        let list = section_list(&model.sections, section);
        if list.is_empty() {
            continue;
        }
        let key = section_key(section);
        let expanded = view.shelves.get(key).copied().unwrap_or(true);
        let capped = !agent_shelf_uncapped(section);
        let limit = if capped {
            Some(
                view.shelf_limits
                    .get(key)
                    .copied()
                    .unwrap_or_else(|| agent_shelf_initial_limit(section)),
            )
        } else {
            None
        };
        let (visible, hidden) = shelf_rows(list, expanded, limit, model.route_agent_key.as_deref());
        natural += SHELF_HEADER_H
            + visible.len() as f32 * AGENT_ROW_H
            + if expanded && hidden > 0 {
                SHOW_MORE_H
            } else {
                0.0
            };
    }
    natural.min(body_h * DOCK_MAX_FRAC)
}

/// Bottom agents dock — border-t, collapsible shelves, per-section
/// persisted expansion, progressive disclosure.
#[allow(clippy::too_many_arguments)]
fn agents_dock(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    machine: &str,
    model: &AgentModel<'_>,
    dock_h: f32,
) {
    if dock_h <= 0.0 || model.is_empty() {
        return;
    }
    let t = view.cx.tokens;
    // Sections with at least one member, in canonical shelf order.
    let present: Vec<AgentSection> = AGENT_SECTIONS
        .iter()
        .copied()
        .filter(|s| !section_list(&model.sections, *s).is_empty())
        .collect();
    let n = present.len() as f32;
    let header_total = n * SHELF_HEADER_H;
    let shelf_h = ((dock_h - header_total) / n).max(0.0);

    ui.column().w_fill().h(dock_h).children(|ui| {
        ui.column().w_fill().h(1.0).bg(t.sidebar_border.alpha(0.6));
        ui.column()
            .w_fill()
            .h(dock_h - 1.0)
            .px(CONTENT_INSET)
            .pt(4.0)
            .pb(CONTENT_INSET)
            .children(|ui| {
                for section in &present {
                    shelf(ui, view, bridge, router, machine, model, *section, shelf_h);
                }
            });
    });
}

/// One shelf: disclosure header + (expanded) scrollable row list.
#[allow(clippy::too_many_arguments)]
fn shelf(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    machine: &str,
    model: &AgentModel<'_>,
    section: AgentSection,
    shelf_h: f32,
) {
    let t = view.cx.tokens;
    let key = section_key(section).to_string();
    let list = section_list(&model.sections, section);
    let count = list.len();
    let expanded = view.shelves.get(&key).copied().unwrap_or(true);
    let capped = !agent_shelf_uncapped(section);
    let limit = if capped {
        Some(
            view.shelf_limits
                .get(&key)
                .copied()
                .unwrap_or_else(|| agent_shelf_initial_limit(section)),
        )
    } else {
        None
    };
    let (visible, hidden) = shelf_rows(list, expanded, limit, model.route_agent_key.as_deref());

    ui.column().w_fill().h(shelf_h).children(|ui| {
        let header_label = format!("{}, {}", section_label(section), count);
        let (_, header) = aria_el(ui, Role::Button, &header_label)
            .w_fill()
            .h(SHELF_HEADER_H)
            .items_center()
            .gap(6.0)
            .children_with_response(|ui| {
                icon(
                    ui,
                    if expanded {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    12.0,
                    t.sidebar_muted_foreground,
                );
                ui.text(section_label(section))
                    .text_size(12.0)
                    .font_medium()
                    .text_color(if section == AgentSection::Attention {
                        t.warning
                    } else {
                        t.sidebar_muted_foreground
                    });
                ui.spacer();
                ui.text(count.to_string())
                    .text_size(12.0)
                    .text_color(t.sidebar_muted_foreground);
            });
        if header.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if header.clicked() {
            let next = !expanded;
            view.shelves.insert(key.clone(), next);
            view.shelves_dirty = true;
        }
        if expanded && !visible.is_empty() {
            let list_label = format!("{} agents", section_label(section));
            surface(ui, Role::List, &list_label, true, false, |ui| {
                ui.scroll()
                    .w_fill()
                    .h((shelf_h - SHELF_HEADER_H).max(0.0))
                    .children(|ui| {
                        for &entry in visible.iter() {
                            agent_row(ui, view, bridge, router, machine, model, entry, section);
                        }
                        if hidden > 0 {
                            let remaining = hidden.min(agent_shelf_page(section));
                            let lim_key = key.clone();
                            let more_label = format!("Show {remaining} more");
                            let (_, more) = aria_el(ui, Role::Button, &more_label)
                                .w_fill()
                                .h(SHOW_MORE_H)
                                .items_center()
                                .justify_center()
                                .rounded(CONTROL_RADIUS)
                                .hover(|s| s.bg(t.sidebar_row_hover))
                                .children_with_response(|ui| {
                                    ui.text(more_label.clone())
                                        .text_size(12.0)
                                        .text_color(t.sidebar_muted_foreground);
                                });
                            if more.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            if more.clicked() {
                                let next = view
                                    .shelf_limits
                                    .get(&lim_key)
                                    .copied()
                                    .unwrap_or_else(|| agent_shelf_initial_limit(section))
                                    + agent_shelf_page(section);
                                view.shelf_limits.insert(lim_key.clone(), next);
                            }
                        }
                    });
            });
        }
    });
}

/// `AgentRow` — identity glyph + context line + work-target line + meta.
#[allow(clippy::too_many_arguments)]
fn agent_row(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    current_machine: &str,
    model: &AgentModel<'_>,
    entry: &AgentListEntry<'_>,
    section: AgentSection,
) {
    let agent = entry.agent;
    let m = mid(entry.machine).to_string();
    let pane_id = agent.pane_id.clone().unwrap_or_default();
    let ws_id = agent.workspace_id.clone().unwrap_or_default();
    let focused = agent.focused.unwrap_or(false);
    let status = agent.agent_status.clone().unwrap_or_else(|| "idle".into());
    let display = agent_display_name(agent);
    let work = agent_work_target(agent, entry.pane);
    let title = work.clone().unwrap_or_else(|| display.clone());
    let name_is_kind = agent_status::is_agent_kind_name(&display, agent.agent.as_deref());
    let show_pane = model
        .signature_counts
        .get(&state_projections::agent_row_signature(entry))
        .copied()
        .unwrap_or(0)
        > 1;
    let mut meta: Vec<String> = Vec::new();
    if work.is_some() && work.as_deref() != Some(display.as_str()) && !name_is_kind {
        meta.push(display.clone());
    }
    if show_pane {
        meta.push(short_pane_id(&pane_id));
    }
    // `snoozedUntil` meta — canonical `AgentRow` appends
    // `until {formatted}` on snoozed rows only; `format_snooze_until`
    // keeps the codebase's verbatim ISO-slice convention.
    if section == AgentSection::Snoozed {
        let key = state_projections::agent_organize_key(mid(entry.machine), &pane_id);
        if let Some(until) = model
            .organize
            .get(&key)
            .and_then(|v| v.get("until"))
            .and_then(Value::as_str)
            .and_then(crate::inbox::format_snooze_until)
        {
            meta.push(format!("until {until}"));
        }
    }
    let aux = agent_aux_state_labels(agent);
    let multi = bridge.machines.len() > 1;
    let context = [
        entry.workspace_title.clone().unwrap_or_default(),
        entry.tab_label.map(str::to_string).unwrap_or_default(),
        if multi {
            mlab(entry.machine)
        } else {
            String::new()
        },
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let t = view.cx.tokens;
    let cur = current_machine.to_string();
    let mut aria_label = title.clone();
    if !context.is_empty() {
        aria_label.push_str(&format!(" — {context}"));
    }
    aria_row(ui, &aria_label, |ui| {
        let (_, response) = aria_el(ui, Role::Button, &aria_label)
            .w_fill()
            .py(6.0)
            .px(ROW_INSET)
            .items_center()
            .gap(ROW_GAP)
            .rounded(CONTROL_RADIUS)
            .when(focused, |r| r.bg(t.sidebar_row_selected))
            .when(!focused, |r| r.hover(|s| s.bg(t.sidebar_row_hover)))
            .children_with_response(|ui| {
                agent_status::render_identity(
                    ui,
                    &json!({
                        "agent": agent.agent.clone().unwrap_or_default(),
                        "status": status.clone(),
                        "size": "md",
                    }),
                    &[],
                    &mut view.cx,
                );
                ui.column().w_fill().gap(1.0).children(|ui| {
                    ui.text(context.clone())
                        .text_size(11.0)
                        .text_color(t.sidebar_muted_foreground);
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        ui.text(title.clone())
                            .text_size(14.0)
                            .text_color(t.sidebar_foreground.alpha(0.9))
                            .when(focused, |x| x.font_medium());
                        if !meta.is_empty() || !aux.is_empty() {
                            let mut parts = meta.clone();
                            parts.extend(aux.iter().cloned());
                            ui.text(parts.join(" · "))
                                .text_size(12.0)
                                .text_color(t.muted_foreground);
                        }
                    });
                });
            });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        // `focusAgent`: selectWorkspace → navigate → pane.focus.
        if response.clicked() {
            bridge.select_workspace(&m, &ws_id, &cur);
            router.navigate(&Router::workspace_hash(&m, &ws_id));
            if !pane_id.is_empty() {
                bridge.focus_pane(&m, &pane_id);
            }
        }
        // `ContextMenuTrigger` — right-click opens the agent context menu
        // (#1015 parity with `AgentRow`).
        if response.secondary_clicked() {
            *view.agent_menu.borrow_mut() =
                Some((response.rect(), m.clone(), ws_id.clone(), pane_id.clone()));
        }
        // `Tooltip`/`AgentHoverCard` — while the row is hovered, publish
        // the card props + anchor for `render`'s overlay pass. Props are
        // the JSON shape `render_agent_hover_card` consumes (same as the
        // component-harness stories).
        if response.hovered() {
            view.hover_card = Some((
                response.rect(),
                json!({
                    "entry": {
                        "machine": entry.machine,
                        "agent": entry.agent,
                        "workspaceTitle": entry.workspace_title,
                        "tabLabel": entry.tab_label,
                    },
                    "pane": entry.pane,
                    "multiMachine": multi,
                }),
            ));
        }
    });
}

/// `AgentHoverCard` overlay — canonical `TooltipPopup side="right"
/// align="start" sideOffset=16`; surface is `dropdown-glass`
/// (popover @83.6% + fg 10% border — backdrop blur unported).
/// Content reuses the component-harness renderer.
fn agent_hover_card(ui: &mut Ui<'_>, anchor: cpui::Rect, props: &Value, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Right,
        align: cpui::Align::Start,
        gap: 16.0,
    })
    .children(|ui| {
        ui.column()
            .rounded(8.0)
            .border(1.0, t.dropdown_glass_border)
            .bg(t.dropdown_glass)
            .p(4.0)
            .children(|ui| {
                shell_rows::render_agent_hover_card(ui, props, &[], cx);
            });
    });
}

/// Agent `ContextMenu` — right-click on an `AgentRow` (#1015 parity
/// with `AgentRow.tsx`). Canonical items: Focus, Details… (only when
/// the entry resolves a pane), separator, the plugin-backed organize
/// section (Restore/Settle/Snooze presets or the unavailable-reason
/// row), separator, Copy pane ID, Copy workspace ID. The organize
/// section reads `InboxView` readiness/reason/shelf and queues
/// `InboxAction`s the shell drains into `InboxView::organize`.
/// Anchored below the row, `align=Start`, light-dismiss overlay.
#[allow(clippy::too_many_arguments)]
fn agent_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    current_machine: &str,
    anchor: cpui::Rect,
    row: AgentRowRef<'_>,
    cx: &mut MountCx,
    menu: AgentMenuCx,
    inbox_actions: Rc<RefCell<Vec<InboxAction>>>,
    inbox: &InboxView,
) {
    let AgentRowRef {
        machine_id,
        workspace_id,
        pane_id,
    } = row;
    let AgentMenuCx {
        pending_nav,
        agent_menu,
    } = menu;
    let t = cx.tokens;
    let mid = machine_id.to_string();
    let wsid = workspace_id.to_string();
    let pid = pane_id.to_string();
    let cur = current_machine.to_string();
    let has_pane = !pid.is_empty();

    let am = agent_menu.clone();
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if r.clicked() {
            *am.borrow_mut() = None;
        }
    });
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        ui.column()
            .min_w(160.0)
            .rounded(8.0)
            .border(1.0, t.dropdown_glass_border)
            .bg(t.dropdown_glass)
            .p(4.0)
            .aria_role(Role::Menu)
            .aria_label("Agent menu")
            .children(|ui| {
                let item = |ui: &mut Ui<'_>,
                            icon_name: Option<Icon>,
                            label: &str,
                            copy: Option<String>,
                            on_click: Option<Box<dyn FnOnce()>>| {
                    let has_icon = icon_name.is_some();
                    let icon_color = t.muted_foreground.alpha(0.8);
                    let (_, r) = aria_el(ui, Role::MenuItem, label)
                        .min_h(28.0)
                        .w_fill()
                        .items_center()
                        .rounded(4.0)
                        .when(has_icon, |x| x.pl(6.0).pr(8.0).gap(6.0))
                        .when(!has_icon, |x| x.px(8.0))
                        .hover(|s| s.bg(t.accent))
                        .children_with_response(|ui| {
                            if let Some(name) = icon_name {
                                icon(ui, name, 16.0, icon_color);
                            }
                            ui.text(label.to_string())
                                .text_size(14.0)
                                .text_color(t.foreground);
                        });
                    if r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        if let Some(f) = on_click {
                            f();
                        }
                        if let Some(text) = copy {
                            ui.copy_text(text);
                        }
                        *agent_menu.borrow_mut() = None;
                    }
                };

                // Focus — `focusAgent`: selectWorkspace → navigate →
                // pane.focus; navigation deferred via `pending_nav`.
                item(ui, Some(Icon::MousePointerClick), "Focus", None, {
                    let (m2, w2, c2) = (mid.clone(), wsid.clone(), cur.clone());
                    let nav = Router::workspace_hash(&m2, &w2);
                    let pn = pending_nav.clone();
                    let (m3, p3) = (mid.clone(), pid.clone());
                    Some(Box::new(move || {
                        bridge.select_workspace(&m2, &w2, &c2);
                        if !p3.is_empty() {
                            bridge.focus_pane(&m3, &p3);
                        }
                        *pn.borrow_mut() = Some(nav);
                    }))
                });
                // Details… — docks `agent-details:{pane}` (issue #922);
                // canonical hides the item when no pane resolved.
                if has_pane {
                    item(ui, Some(Icon::Info), "Details…", None, {
                        let surf = bridge.open_surface.clone();
                        let p2 = pid.clone();
                        Some(Box::new(move || {
                            *surf.borrow_mut() =
                                Some(crate::right_panel::RightPanelSurface::agent_details(&p2));
                        }))
                    });
                }
                ui.column().h(9.0).w_fill().px(8.0).justify_center().children(|ui| {
                    ui.column().h(1.0).w_fill().bg(t.border);
                });
                // Organize section — canonical `AgentRow.tsx`: when the
                // host's inbox plugin isn't usable the section collapses
                // to one disabled reason row; otherwise Restore (shelved
                // rows), Settle (not snoozed) and Snooze presets (not
                // settled). Canonical nests presets in a `ContextMenuSub`
                // — CPUI menus are flat, so the three presets render as
                // sibling items (recorded approximation).
                let inbox_ready = inbox.ready(&mid);
                if !inbox_ready {
                    let reason = inbox
                        .unavailable_reason(&mid)
                        .map(|r| r.as_str())
                        .unwrap_or("error");
                    let label = match reason {
                        "not_installed" => "inbox plugin not installed",
                        "disabled" => "inbox plugin disabled",
                        "incompatible" => "inbox contract incompatible",
                        "unreachable" => "inbox host unreachable",
                        _ => "inbox unavailable",
                    };
                    ui.row()
                        .min_h(28.0)
                        .w_fill()
                        .px(8.0)
                        .items_center()
                        .children(|ui| {
                            ui.text(label.to_string())
                                .text_size(13.0)
                                .text_color(t.muted_foreground);
                        });
                } else {
                    let shelf = inbox.shelf_of(&mid, &pid);
                    let shelved = matches!(
                        shelf,
                        Some(crate::inbox::AgentOrganizeKind::Settled)
                            | Some(crate::inbox::AgentOrganizeKind::Snoozed)
                    );
                    let snoozed =
                        shelf == Some(crate::inbox::AgentOrganizeKind::Snoozed);
                    let settled =
                        shelf == Some(crate::inbox::AgentOrganizeKind::Settled);
                    if shelved {
                        item(ui, Some(Icon::RotateCcw), "Restore", None, {
                            let (m2, p2) = (mid.clone(), pid.clone());
                            let q = inbox_actions.clone();
                            Some(Box::new(move || {
                                q.borrow_mut().push(InboxAction {
                                    machine: m2,
                                    pane_id: p2,
                                    action: "restore".to_string(),
                                    snooze_spec: None,
                                });
                            }))
                        });
                    }
                    if !snoozed {
                        item(ui, Some(Icon::Check), "Settle", None, {
                            let (m2, p2) = (mid.clone(), pid.clone());
                            let q = inbox_actions.clone();
                            Some(Box::new(move || {
                                q.borrow_mut().push(InboxAction {
                                    machine: m2,
                                    pane_id: p2,
                                    action: "settle".to_string(),
                                    snooze_spec: None,
                                });
                            }))
                        });
                    }
                    if !settled {
                        for (label, spec) in [
                            ("Snooze — 1 hour", "+1h"),
                            ("Snooze — 1 day", "+1d"),
                            ("Snooze — 1 week", "+7d"),
                        ] {
                            item(ui, Some(Icon::Moon), label, None, {
                                let (m2, p2) = (mid.clone(), pid.clone());
                                let q = inbox_actions.clone();
                                let spec = spec.to_string();
                                Some(Box::new(move || {
                                    q.borrow_mut().push(InboxAction {
                                        machine: m2,
                                        pane_id: p2,
                                        action: "snooze".to_string(),
                                        snooze_spec: Some(spec),
                                    });
                                }))
                            });
                        }
                    }
                }
                ui.column().h(9.0).w_fill().px(8.0).justify_center().children(|ui| {
                    ui.column().h(1.0).w_fill().bg(t.border);
                });
                if has_pane {
                    item(
                        ui,
                        Some(Icon::Copy),
                        "Copy pane ID",
                        Some(pid.clone()),
                        None,
                    );
                }
                item(
                    ui,
                    Some(Icon::Copy),
                    "Copy workspace ID",
                    Some(wsid.clone()),
                    None,
                );
            });
    });
}

/* -------------------------------- footer ------------------------------- */

/// `SidebarChromeFooter` — attention aggregate (blocked count → first
/// blocked workspace) + Settings utility.
fn footer(ui: &mut Ui<'_>, view: &SidebarView, bridge: &BridgeHost, router: &mut Router) {
    let t = view.cx.tokens;
    // Attention aggregate — workspaces with agent_status "blocked" on
    // non-stale machines, in machine order.
    let mut blocked: Vec<(String, String)> = Vec::new();
    for m in machine_list(bridge) {
        if machine_stale(m.status.as_deref()) {
            continue;
        }
        if let Some(snap) = bridge.snapshots.get(mid(&m)) {
            for ws in snap.workspaces.as_deref().unwrap_or(&[]) {
                if ws.agent_status.as_deref() == Some("blocked") {
                    blocked.push((
                        mid(&m).to_string(),
                        ws.workspace_id.clone().unwrap_or_default(),
                    ));
                }
            }
        }
    }
    ui.column().w_fill().children(|ui| {
        ui.column().w_fill().h(1.0).bg(t.sidebar_border.alpha(0.6));
        ui.row()
            .w_fill()
            .h(FOOTER_H - 1.0)
            .px(CONTENT_INSET)
            .items_center()
            .gap(4.0)
            .children(|ui| {
                if let Some((bm, bw)) = blocked.first() {
                    let (bm, bw) = (bm.clone(), bw.clone());
                    let count = blocked.len();
                    let attention_label = format!("Blocked workspaces, {count}");
                    let (_, attention) = aria_el(ui, Role::Button, &attention_label)
                        .w(28.0)
                        .h(28.0)
                        .items_center()
                        .justify_center()
                        .rounded(CONTROL_RADIUS)
                        .hover(|s| s.bg(t.sidebar_row_hover))
                        .children_with_response(|ui| {
                            icon(ui, Icon::CircleX, 16.0, t.warning);
                            if count > 1 {
                                ui.text(count.to_string())
                                    .text_size(10.0)
                                    .text_color(t.warning_foreground);
                            }
                        });
                    if attention.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if attention.clicked() {
                        let cur = bridge
                            .machines
                            .first()
                            .map(mid)
                            .unwrap_or("local")
                            .to_string();
                        bridge.select_workspace(&bm, &bw, &cur);
                        router.navigate(&Router::workspace_hash(&bm, &bw));
                    }
                }
                let (_, settings) = aria_el(ui, Role::Button, "Settings")
                    .w(28.0)
                    .h(28.0)
                    .items_center()
                    .justify_center()
                    .rounded(CONTROL_RADIUS)
                    .hover(|s| s.bg(t.sidebar_row_hover))
                    .children_with_response(|ui| {
                        icon(ui, Icon::Settings, 16.0, t.sidebar_muted_foreground);
                    });
                if settings.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if settings.clicked() {
                    router.navigate(&Router::settings_hash(None));
                }
            });
    });
}

/// Workspace close confirmation — `WorkspaceSidebar.tsx` `confirmClose`
/// `Dialog` (#1015, issue #85). Title "Close workspace", description
/// quotes the workspace title and pane count, Cancel ghost +
/// "Close workspace" destructive; confirm sends `workspace.close`.
fn confirm_close_dialog(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    worktrees: &WorktreeIndex,
    cx: &mut MountCx,
    machine_id: &str,
    ws_id: &str,
    state: Rc<RefCell<Option<(String, String)>>>,
) {
    let t = cx.tokens;
    let ws = bridge
        .snapshots
        .get(machine_id)
        .and_then(|s| s.workspaces.as_deref())
        .and_then(|ws| ws.iter().find(|w| w.workspace_id.as_deref() == Some(ws_id)))
        .cloned();
    let Some(ws) = ws else {
        // Workspace vanished (closed elsewhere) — drop the dialog.
        *state.borrow_mut() = None;
        return;
    };
    let branch = worktrees.branch(machine_id, ws_id);
    let title = workspace_title(&ws, branch);
    let pane_count = ws
        .pane_count
        .as_ref()
        .and_then(|n| n.as_f64())
        .unwrap_or(0.0) as usize;
    let panes = if pane_count == 1 { "pane" } else { "panes" };

    let mut cancelled = false;
    let mut confirmed = false;
    let st = state.clone();
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui
            .column()
            .w_fill()
            .h_fill()
            .items_center()
            .justify_center()
            .bg(t.background.alpha(0.6))
            .children_with_response(|ui| {
                ui.column()
                    .w(360.0)
                    .rounded(10.0)
                    .border(1.0, t.border)
                    .bg(t.popover)
                    .p(16.0)
                    .gap(10.0)
                    .aria_role(Role::Dialog)
                    .aria_label("Close workspace")
                    .children(|ui| {
                        ui.text("Close workspace".to_string())
                            .text_size(15.0)
                            .font_medium()
                            .text_color(t.foreground);
                        ui.text(format!(
                            "“{title}” still has {pane_count} {panes}. Closing it ends those sessions on the machine."
                        ))
                        .text_size(12.0)
                        .text_color(t.muted_foreground);
                        ui.row().justify_end().gap(8.0).children(|ui| {
                            for (label, destructive, act) in [
                                ("Cancel", false, 0u8),
                                ("Close workspace", true, 1u8),
                            ] {
                                let (_, r) = aria_el(ui, Role::Button, label)
                                    .h(30.0)
                                    .px(12.0)
                                    .items_center()
                                    .rounded(6.0)
                                    .when(destructive, |x| {
                                        x.bg(t.destructive).hover(|s| s.bg(t.destructive))
                                    })
                                    .when(!destructive, |x| {
                                        x.hover(|s| s.bg(t.muted))
                                    })
                                    .children_with_response(|ui| {
                                        ui.text(label.to_string())
                                            .text_size(13.0)
                                            .text_color(if destructive {
                                                t.destructive_foreground
                                            } else {
                                                t.foreground
                                            });
                                    });
                                if r.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                if r.clicked() {
                                    match act {
                                        0 => cancelled = true,
                                        _ => confirmed = true,
                                    }
                                }
                            }
                        });
                    });
            });
        if r.clicked() {
            cancelled = true;
        }
    });
    let pressed = ui.input().keys.clone();
    if pressed.contains(&Key::Escape) {
        cancelled = true;
    }
    if cancelled || confirmed {
        *st.borrow_mut() = None;
    }
    if confirmed {
        let _ = bridge.rpc(
            machine_id,
            "workspace.close",
            json!({"workspace_id": ws_id}),
        );
    }
}
