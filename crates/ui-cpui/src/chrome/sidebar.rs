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
//! rename/close dialogs, drag-reorder, hover cards/tooltips,
//! search Escape-clear.

use std::collections::{HashMap, HashSet};

use crate::components::menu::{
    context_action, context_menu_place, context_menu_separator, context_menu_style, floating_glass_style,
};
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

use crate::bridge_host::{BridgeHost, RenameTarget};
use crate::components::agent_status;
use crate::components::overlay::{aria_row as aria_el, glass_surface, surface};
use crate::components::shell_rows;

use crate::inbox_view::{InboxAction, InboxView};
use crate::local_storage::LocalStorage;
use crate::mount::MountCx;
use crate::router::{HistoryDirection, Router, ShellRoute};
use crate::startup::{
    CaptureDeviceMenuItem, CaptureOverlayKind, CaptureShell, CaptureWorkspaceMenuItem,
    DeviceMenuAction, WorkspaceMenuAction,
};
use crate::tokens::{tokens, Raised};
use crate::worktrees::WorktreeIndex;
use std::cell::RefCell;
use std::rc::Rc;

struct AgentMenuTarget {
    machine: String,
    workspace: String,
    pane: String,
    place: cpui::Place,
    row: cpui::Id,
    /// Cleared before layout and refreshed by the row if it is still visible.
    trigger: Option<cpui::Response>,
    /// Exit fade in flight (issue #1589) — see [`WorkspaceMenu::closing`].
    closing: bool,
}

struct WorkspaceMenu {
    machine: String,
    workspace: String,
    place: cpui::Place,
    trigger: cpui::Response,
    /// Exit fade in flight (issue #1589): set on the `closed` edge; the
    /// menu keeps rendering at `ui.fade(.., false)` until the eased
    /// value settles at 0 — the Web leg's `data-ending-style` exit.
    closing: bool,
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
const CONTROL_RADIUS: f32 = 8.0;
const TOPBAR_H: f32 = crate::window_state::PRODUCT_TOPBAR_HEIGHT;
// Pen WSxli: 16px content and 6px of padding on each side.
const AGENT_ROW_H: f32 = 28.0;
const SHELF_HEADER_H: f32 = 32.0;
const DOCK_SHELF_GAP: f32 = 2.0;
const SHOW_MORE_H: f32 = 36.0;
const SEARCH_BLOCK_H: f32 = 50.0; // p-2 group (32+16) + hairline
const FOOTER_H: f32 = 40.0;
const DOCK_MAX_FRAC: f32 = 0.45;
const SHELF_KEY_PREFIX: &str = "herdr-t3:sidebar:agents:";

pub(crate) fn header_control_size() -> f32 {
    if cfg!(windows) { 24.0 } else { 28.0 }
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
pub(crate) fn machine_list(bridge: &BridgeHost) -> Vec<MachineInfo> {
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

struct DeviceMenu {
    machine: String,
    place: cpui::Place,
    trigger: cpui::Response,
    /// Exit fade in flight (issue #1589) — see [`WorkspaceMenu::closing`].
    closing: bool,
}

pub struct SidebarView {
    query: String,
    search_focus_requested: bool,
    collapsed: HashMap<String, bool>,
    shelves: HashMap<String, bool>,
    shelf_limits: HashMap<String, usize>,
    /// In-flight workspace drag-reorder (canonical `WorkspaceSidebar`
    /// HTML5 drag, issue #111/#1015): press origin + machine + ws id,
    /// active past a 4px vertical threshold; `drop` is the live
    /// pre-removal insert index within the drag machine's ordered
    /// workspace list. Disabled while searching.
    ws_drag: Option<WsDragState>,
    /// Shelf flags changed this frame → persisted at end of `render`.
    shelves_dirty: bool,
    /// Workspace row context menu and its focus-restoration target.
    ws_menu: Option<WorkspaceMenu>,
    /// Pending workspace close confirmation — `(machine_id,
    /// workspace_id)` while the `confirmCloseWorkspace` dialog is open
    /// (#1015; canonical `WorkspaceSidebar.tsx` `confirmClose` /
    /// `requestClose`, issue #85).
    confirm_close: Rc<RefCell<Option<(String, String)>>>,
    /// Machine-folder context-menu anchor + machine id while open —
    /// the `MachineFolderHeader` `ContextMenu` port (#1015).
    folder_menu: Option<DeviceMenu>,
    agent_menu: Option<AgentMenuTarget>,
    /// Organize mutations queued by agent-menu item closures — the
    /// shell drains them into `InboxView::organize` after render
    /// (`inboxOrganize` parity; closures can't hold `&mut`).
    inbox_actions: Rc<RefCell<Vec<InboxAction>>>,
    /// Hovered agent row's `(anchor rect, AgentHoverCard props)` —
    /// reset each frame before the shelves render and re-set by the
    /// hovered `agent_row` (`AgentRow`'s `Tooltip`/`AgentHoverCard`,
    /// #1015; shows immediately, no canonical open delay).
    hover_card: Option<(cpui::Rect, Value, String, String)>,
    pending_nav: Rc<RefCell<Option<SidebarNavigation>>>,
    /// `transition-colors` hover ease state (issue #1583): `row_hover`
    /// collects this frame's hovered workspace/agent row keys while
    /// `row_hover_prev` holds last frame's set — the same one-frame
    /// lag `tab_hover` uses, so the ease target is known before the
    /// row's style is built.
    row_hover: HashSet<String>,
    row_hover_prev: HashSet<String>,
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
            search_focus_requested: false,
            collapsed: HashMap::new(),
            shelves,
            shelf_limits,
            ws_drag: None,
            shelves_dirty: false,
            ws_menu: None,
            confirm_close: Rc::new(RefCell::new(None)),
            folder_menu: None,
            agent_menu: None,
            inbox_actions: Rc::new(RefCell::new(Vec::new())),
            hover_card: None,
            pending_nav: Rc::new(RefCell::new(None)),
            row_hover: HashSet::new(),
            row_hover_prev: HashSet::new(),
            cx: MountCx::new(tokens(true), true),
            cx_dark: true,
        }
    }

    pub(crate) fn owns_menu_input(&self) -> bool {
        self.folder_menu.is_some() || self.ws_menu.is_some() || self.agent_menu.is_some()
            || self.confirm_close.borrow().is_some()
    }

    pub(crate) fn request_search_focus(&mut self) {
        self.search_focus_requested = true;
    }

    pub(crate) fn close_context_menus(&mut self) {
        self.folder_menu = None;
        self.ws_menu = None;
        self.agent_menu = None;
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
    pub(crate) fn render(
        &mut self,
        ui: &mut Ui<'_>,
        bridge: &BridgeHost,
        router: &mut Router,
        machine: &str,
        active: Option<(&str, &str)>,
        worktrees: &WorktreeIndex,
        workspace_git: &crate::workspace_git::WorkspaceGitIndex,
        inbox: &InboxView,
        sidebar_width: f32,
        confirm_close_ws: bool,
        header_t: f32,
        toggle_requested: &mut bool,
        mut rendered: Option<&mut CaptureShell>,
    ) {
        let dark = ui.theme().is_dark();
        self.ensure_cx(dark);
        // Row hover ease: last frame's publishes become this frame's
        // animate targets; rows re-publish into `row_hover` as they
        // render (issue #1583).
        self.row_hover_prev = std::mem::take(&mut self.row_hover);
        if let Some(menu) = &mut self.agent_menu {
            menu.trigger = None;
        }
        let bg = self.cx.tokens.sidebar;
        // `surface-grain` parity: the canonical sidebar layers the SVG
        // turbulence tile over `bg-sidebar`; paint it as the stack's
        // first child so content rows composite above it.
        ui.stack().w_fill().h_fill().bg(bg).children(|ui| {
            if dark {
                ui.custom(
                    crate::grain::SIDEBAR_TAG,
                    cpui::Sizing::FILL,
                    cpui::Sizing::FILL,
                    cpui::CustomOptions::new().revision(0),
                );
            }
            ui.column().w_fill().h_fill().children(|ui| {
                if header_t > 0.0 {
                    // The clip height eases the layout; the inner row's
                    // upward offset slides the controls down into it
                    // (issue #1567) — mount/unmount alone would snap.
                    ui.column()
                        .w_fill()
                        .h(TOPBAR_H * header_t)
                        .overflow_hidden()
                        .children(|ui| {
                            *toggle_requested =
                                chrome_header(ui, router, self.cx.tokens, header_t);
                        });
                }
                search_block(ui, self, bridge);
                body(
                    ui,
                    self,
                    bridge,
                    router,
                    machine,
                    active,
                    worktrees,
                    workspace_git,
                    inbox,
                    TOPBAR_H * header_t,
                    rendered.as_deref_mut(),
                );
                footer(ui, self, bridge, router);
            });
        });
        if let Some(mut menu) = self.ws_menu.take() {
            if self.workspace_context_menu(
                ui,
                bridge,
                machine,
                &mut menu,
                confirm_close_ws,
                rendered.as_deref_mut(),
            ) {
                self.ws_menu = Some(menu);
            }
        }
        if let Some(mut menu) = self.folder_menu.take() {
            if self.query.trim().is_empty() && bridge.machines.len() > 1
                && folder_context_menu(
                    ui, bridge, &mut menu, self.cx.tokens, &self.pending_nav, rendered.as_deref_mut(),
                )
            {
                self.folder_menu = Some(menu);
            }
        }
        if let Some(mut menu) = self.agent_menu.take() {
            if agent_context_menu(
                ui,
                bridge,
                machine,
                &mut menu,
                self.cx.tokens,
                &self.pending_nav,
                self.inbox_actions.clone(),
                inbox,
            ) {
                if let Some(shell) = rendered.as_deref_mut() {
                    shell.overlay(CaptureOverlayKind::AgentMenu, Some(&menu.machine), Some(&menu.pane));
                }
                self.agent_menu = Some(menu);
            }
        }
        if let Some((anchor, props, machine, pane)) =
            self.hover_card.as_ref().filter(|_| self.agent_menu.is_none()).cloned()
        {
            if let Some(shell) = rendered.as_deref_mut() {
                shell.overlay(CaptureOverlayKind::AgentHoverCard, Some(&machine), Some(&pane));
            }
            agent_hover_card(ui, anchor, sidebar_width, &props, &mut self.cx);
        }
        let confirm_close_open = self.confirm_close.borrow().clone();
        if let Some((m, wsid)) = confirm_close_open {
            if let Some(shell) = rendered {
                shell.overlay(CaptureOverlayKind::CloseWorkspace, Some(&m), Some(&wsid));
            }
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
        // Sidebar action closures record their destination without borrowing the router.
        match self.pending_nav.borrow_mut().take() {
            Some(SidebarNavigation::Route(hash)) => router.navigate(&hash),
            Some(SidebarNavigation::CreateWorkspace(machine))
                if bridge.create_workspace(&machine, router) =>
            {
                ui.request_rebuild();
            }
            _ => {}
        }
    }

    /// Drain queued agent-menu organize mutations — the shell calls
    /// this after `render` and forwards each action to
    /// `InboxView::organize`.
    pub fn take_inbox_actions(&self) -> Vec<InboxAction> {
        std::mem::take(&mut *self.inbox_actions.borrow_mut())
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
    let (data, width) = icon.strokes();
    ui.stroke_icon(data, width, size, color);
}

/// Pen KGigE git-count item — icon + count. Zero counts are omitted
/// entirely: Pen's `enabled:false` badge items do not paint.
fn git_badge(ui: &mut Ui<'_>, glyph: Icon, count: u64, t: crate::tokens::Tokens) {
    ui.row().gap(3.0).items_center().children(|ui| {
        icon(ui, glyph, 12.0, t.sidebar_muted_foreground);
        ui.text(count.to_string())
            .text_size(11.0)
            .text_color(t.sidebar_muted_foreground);
    });
}

/* ---------------------------- chrome header ----------------------------- */

/// Pen `ESIWs`: the window controls, wordmark and raised sidebar controls.
fn chrome_header(
    ui: &mut Ui<'_>,
    router: &mut Router,
    tokens: crate::tokens::Tokens,
    opacity: f32,
) -> bool {
    let mut toggle_requested = false;
    let fullscreen = ui.is_fullscreen();
    // Fullscreen keeps only the native titlebar traffic lights — the
    // vendored `show_fullscreen_window_buttons` clone controls are not
    // requested, so AppKit's system buttons are the single set.
    ui.row()
        .w_fill()
        .h(TOPBAR_H)
        .px(8.0)
        .items_center()
        .gap(6.0)
        .opacity(opacity)
        .offset(0.0, (opacity - 1.0) * TOPBAR_H)
        .when(!fullscreen, |row| row.window_drag())
        .children(|ui| {
            header_capsule(ui, router, tokens);
            toggle_requested = sidebar_trigger(ui, true);
            history_button(ui, router, true);
            history_button(ui, router, false);
        });
    toggle_requested
}

fn header_capsule(ui: &mut Ui<'_>, router: &mut Router, t: crate::tokens::Tokens) {
    let macos = cfg!(target_os = "macos");
    let height = if macos { 32.0 } else { 28.0 };
    ui.row()
        .style(Raised::Surface.surface(cpui::Style::row(), t))
        .h(height)
        .pl(if macos { 8.0 } else { 12.0 })
        .pr(12.0)
        .gap(10.0)
        .items_center()
        .rounded(height / 2.0)
        .children(|ui| {
            if macos {
                // AppKit owns the three native buttons over this slot.
                ui.column().w(52.0).h(12.0).children(|_| {});
            }
            let (_, brand) = aria_el(ui, Role::Button, "hoxay home")
                .h(28.0)
                .items_center()
                .children_with_response(|ui| {
                    ui.text("hoxay")
                        .text_size(14.0)
                        .font_semibold()
                        .text_color(t.sidebar_foreground);
                });
            if brand.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            if brand.clicked() {
                router.navigate("#/");
            }
        });
}

pub(crate) fn sidebar_trigger(ui: &mut Ui<'_>, open: bool) -> bool {
    let t = tokens(ui.theme().is_dark());
    let size = header_control_size();
    let (_, response) = aria_el(ui, Role::Button, "Toggle sidebar")
        .aria_expanded(open)
        .style(Raised::Surface.surface(cpui::Style::row(), t))
        .w(size)
        .h(size)
        .items_center()
        .justify_center()
        .rounded(size / 2.0)
        .hover(|s| s.bg_vertical(t.raised_hi_top, t.raised_hi_bottom))
        .children_with_response(|ui| {
            icon(ui, Icon::PanelLeft, if cfg!(windows) { 14.0 } else { 16.0 }, t.muted_foreground);
        });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    let label = match crate::shortcuts::sidebar_hint() {
        Some(hint) => format!("Toggle main sidebar ({hint})"),
        None => "Toggle main sidebar".to_string(),
    };
    ui.tooltip(&response, label);
    response.clicked()
}

fn history_button(ui: &mut Ui<'_>, router: &mut Router, back: bool) {
    let label = if back {
        "Navigate back"
    } else {
        "Navigate forward"
    };
    let t = tokens(ui.theme().is_dark());
    let enabled = router.can_navigate_history(if back {
        HistoryDirection::Back
    } else {
        HistoryDirection::Forward
    });
    let color = if enabled { t.muted_foreground } else { t.muted_foreground.alpha(0.4) };
    let size = header_control_size();
    let opacity = if enabled { 1.0 } else { 0.64 };
    let (_, response) = aria_el(ui, Role::Button, label)
        .style(Raised::Surface.surface(cpui::Style::row(), t).opacity(opacity))
        .w(size)
        .h(size)
        .items_center()
        .justify_center()
        .rounded(size / 2.0)
        .when(enabled, |row| {
            row.hover(|style| style.bg_vertical(t.raised_hi_top, t.raised_hi_bottom))
        })
        .disabled(!enabled)
        .children_with_response(|ui| {
            icon(
                ui,
                if back {
                    Icon::ArrowLeft
                } else {
                    Icon::ArrowRight
                },
                if cfg!(windows) { 14.0 } else { 16.0 },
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

enum SidebarNavigation {
    Route(String),
    CreateWorkspace(String),
}

/* ------------------------------- search row ---------------------------- */

fn search_block(ui: &mut Ui<'_>, view: &mut SidebarView, bridge: &BridgeHost) {
    let t = view.cx.tokens;
    ui.column().w_fill().p(CONTENT_INSET).children(|ui| {
        ui.row()
            .w_fill()
            .h(32.0)
            .items_center()
            .gap(6.0)
            .children(|ui| {
                ui.row()
                    .style(Raised::Surface.surface(cpui::Style::row(), t))
                    .w_fill()
                    .h(32.0)
                    .items_center()
                    .gap(8.0)
                    .px(8.0)
                    .py(6.0)
                    .rounded(16.0)
                    .focus_within(|s| s.border(1.0, t.focus_ring).halo(6.0, t.focus_halo))
                    .children(|ui| {
                        icon(ui, Icon::Search, 16.0, t.sidebar_muted_foreground);
                        let search = ui
                            .text_input(&mut view.query)
                            .unstyled()
                            .placeholder("Search")
                            .text_style(
                                cpui::Font::ui(13.0).weight(cpui::FontWeight::MEDIUM),
                                t.sidebar_foreground,
                                t.sidebar_muted_foreground,
                            )
                            .clear_button_size(20.0, 12.0)
                            // Canonical `onSearchKeyDown`: Escape clears
                            // the query and keeps focus.
                            .escape_clears()
                            .response();
                        if std::mem::take(&mut view.search_focus_requested) {
                            ui.focus(&search);
                        } else if view.query.is_empty() && !search.focused() {
                            if let Some(hint) = crate::shortcuts::sidebar_search_hint() {
                                search_keycap(ui, t, &hint);
                            }
                        }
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
                    .style(Raised::Surface.surface(cpui::Style::row(), t))
                    .w(28.0)
                    .h(28.0)
                    .items_center()
                    .justify_center()
                    .rounded(14.0)
                    .hover(|s| s.bg_vertical(t.raised_hi_top, t.raised_hi_bottom))
                    .children_with_response(|ui| {
                        icon(ui, Icon::SquarePen, 16.0, t.sidebar_foreground);
                    });
                if btn.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if btn.clicked() {
                    if let Some(m) = target {
                        *view.pending_nav.borrow_mut() = Some(SidebarNavigation::CreateWorkspace(m));
                    }
                }
            });
    });
    ui.column().w_fill().h(1.0).bg(t.sidebar_border.alpha(0.6));
}

fn search_keycap(ui: &mut Ui<'_>, t: crate::tokens::Tokens, hint: &str) {
    ui.row()
        .style(cpui::Style::row().bg(t.kbd_bg).border(1.0, t.raised_border).border_bottom(2.0))
        .min_w(18.0)
        .h(18.0)
        .rounded(5.0)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.text(hint).text_size(11.0).text_color(t.sidebar_muted_foreground);
        });
}

/* --------------------------------- body -------------------------------- */

/// Workspace drag-drop decision — CPUI port of
/// `workspaceDropDecision` (`web/src/lib/model/workspace.ts`,
/// issue #1283) mirroring the herdr-ui `commit_workspace_drop` port:
/// a dragged row carrying `worktree.repo_key` moves its whole block
/// via `workspace.move_block`; linked worktrees and drops resolving
/// inside/adjacent to a block are no-ops.
#[derive(Debug, PartialEq)]
enum WsDrop {
    None,
    Move { workspace_id: String, insert_index: usize },
    MoveBlock { workspace_ids: Vec<String>, before_workspace_id: Option<String> },
}

fn workspace_drop_decision(
    ordered_ids: &[String],
    workspaces: &[&WorkspaceInfo],
    drag_id: &str,
    target_id: Option<&str>,
    insert_index: usize,
) -> WsDrop {
    let by_id = |id: &str| {
        workspaces
            .iter()
            .find(|w| w.workspace_id.as_deref() == Some(id))
    };
    let worktree_linked = |w: Option<&&WorkspaceInfo>| {
        w.and_then(|x| x.worktree.as_ref())
            .and_then(|t| t.is_linked_worktree)
            .unwrap_or(false)
    };
    let dragged = by_id(drag_id);
    if worktree_linked(dragged) {
        return WsDrop::None;
    }
    let repo_key = dragged
        .and_then(|w| w.worktree.as_ref())
        .and_then(|t| t.repo_key.clone())
        .filter(|k| !k.is_empty());
    let Some(repo_key) = repo_key else {
        return WsDrop::Move {
            workspace_id: drag_id.to_string(),
            insert_index,
        };
    };
    let block_ids: Vec<String> = std::iter::once(drag_id.to_string())
        .chain(
            ordered_ids
                .iter()
                .filter(|id| id.as_str() != drag_id)
                .filter(|id| {
                    by_id(id.as_str())
                        .and_then(|w| w.worktree.as_ref())
                        .and_then(|t| t.repo_key.as_deref())
                        == Some(repo_key.as_str())
                })
                .cloned(),
        )
        .collect();
    let is_block = |id: &str| block_ids.iter().any(|b| b.as_str() == id);
    if target_id.is_some_and(&is_block) {
        return WsDrop::None;
    }
    // `before_workspace_id` is the first non-block row at or after the
    // pre-removal insert point — the row the block lands before.
    let before_id = ordered_ids
        .iter()
        .skip(insert_index)
        .find(|id| !is_block(id.as_str()))
        .cloned();
    if before_id
        .as_deref()
        .is_some_and(|b| worktree_linked(by_id(b)))
    {
        return WsDrop::None;
    }
    WsDrop::MoveBlock {
        workspace_ids: block_ids,
        before_workspace_id: before_id,
    }
}

#[allow(clippy::too_many_arguments)]
fn body(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    machine: &str,
    active: Option<(&str, &str)>,
    worktrees: &WorktreeIndex,
    workspace_git: &crate::workspace_git::WorkspaceGitIndex,
    inbox: &InboxView,
    header_height: f32,
    mut rendered: Option<&mut CaptureShell>,
) {
    let machines = machine_list(bridge);
    let searching = !view.query.trim().is_empty();
    let q = view.query.trim().to_lowercase();

    // `workspacesByMachine` — a stale machine keeps its held snapshot's
    // rows, rendered dimmed as last-known (non-live) data: workspace
    // existence, connectivity and reachability must stay visible and
    // routable even while the machine is offline. Disabled machines
    // (`enabled:false`) are configuration-off, not offline — they show
    // no rows, and a machine with no held snapshot shows none either.
    // In-flight `workspace.create` requests (issue #1766) — the
    // bridge's pending map drives one identifiable "creating" row per
    // machine in the frame after the request, until the create
    // confirms, fails or is interrupted.
    let pending_creates: HashMap<String, crate::bridge_host::PendingWorkspaceCreate> = bridge
        .pending_workspace_creates()
        .into_iter()
        .map(|pending| (pending.machine.clone(), pending))
        .collect();

    let mut workspaces_by_machine: HashMap<String, Vec<&WorkspaceInfo>> = HashMap::new();
    for m in &machines {
        let id = mid(m).to_string();
        let ws: Vec<&WorkspaceInfo> = if m.enabled == Some(false) {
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
    let (_, win_h) = ui.window_size();
    let body_h = (win_h - header_height - SEARCH_BLOCK_H - FOOTER_H).max(0.0);
    // The search result list owns the entire body; the pinned agent dock
    // returns with its disclosure state intact when the query is cleared.
    let mut shelves = if searching { Vec::new() } else { dock_shelves(&model, view) };
    // One eased open fraction per shelf per frame (issue #1549).
    // `ui.animate` advances its transition on every call, so it must
    // run exactly once per key per frame — here, before the dock
    // height reads the shown heights below.
    for shelf in &mut shelves {
        shelf.open = ui.animate(
            format!("agents-dock:{}", section_key(shelf.section)),
            f32::from(shelf.expanded),
        );
    }
    let dock_h = agents_dock_height(&shelves, body_h);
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
                    empty_state(ui, &machines, tokens, view.pending_nav.clone());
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
                        // Pen s8B29R Workspace List padding is 8 on all
                        // sides — `.px` alone left rows flush against the
                        // search hairline (~7px high vs canonical).
                        .p(CONTENT_INSET)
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
                                    let machine_stale_row = machine_stale(m.status.as_deref());
                                    let wss =
                                        workspaces_by_machine.get(&id).cloned().unwrap_or_default();
                                    let collapsed = view.collapsed.get(&id).copied().unwrap_or(false);
                                    if let (true, Some(shell)) = (
                                        folder_header(
                                            ui, view, m, wss.len(), collapsed,
                                        ),
                                        rendered.as_deref_mut(),
                                    ) {
                                        shell.overlay(
                                            CaptureOverlayKind::DeviceAddTooltip,
                                            Some(&id),
                                            None,
                                        );
                                    }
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
                                                ui, view, bridge, router, machine, m, ws, branch,
                                                model.workspace_marks(mid(m), &wsid), true,
                                                workspace_git.badges(mid(m), &wsid),
                                                is_active, is_dragged, ws_dragging,
                                                machine_stale_row,
                                            );
                                            row_entries.push((
                                                row_machine.clone(),
                                                wsid.clone(),
                                                ws_index,
                                                rect,
                                            ));
                                            // Arm on the press edge only:
                                            // `pressed()` stays true for
                                            // the whole hold, so gating on
                                            // it alone would re-arm every
                                            // frame and reset `start_y`.
                                            if pressed
                                                && ui.input().pressed
                                                && view.ws_drag.is_none()
                                                && !searching
                                                && !machine_stale_row
                                            {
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
                                        // Pending `workspace.create`
                                        // row — non-interactive;
                                        // the confirmed workspace
                                        // row replaces it.
                                        if let Some(pending) = pending_creates.get(&id) {
                                            pending_workspace_row(
                                                ui, tokens, m, pending, true,
                                            );
                                        }
                                    }
                                }
                            } else {
                                let mut per_machine_index: HashMap<String, usize> = HashMap::new();
                                for (m, ws) in &filtered {
                                    let branch = worktrees
                                        .branch(mid(m), ws.workspace_id.as_deref().unwrap_or(""));
                                    let machine_stale_row = machine_stale(m.status.as_deref());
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
                                        ui, view, bridge, router, machine, m, ws, branch,
                                        model.workspace_marks(mid(m), &wsid), false,
                                        workspace_git.badges(mid(m), &wsid),
                                        is_active, is_dragged, ws_dragging,
                                        machine_stale_row,
                                    );
                                    row_entries.push((
                                        row_machine.clone(),
                                        wsid.clone(),
                                        ws_index,
                                        rect,
                                    ));
                                    // Arm on the press edge only —
                                    // see the grouped arm above.
                                    if pressed
                                        && ui.input().pressed
                                        && view.ws_drag.is_none()
                                        && !searching
                                        && !machine_stale_row
                                    {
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
                                // Pending `workspace.create` rows —
                                // flat mode shows the machine label on
                                // the row so multi-machine pending
                                // creates stay distinguishable.
                                for m in &machines {
                                    if let Some(pending) = pending_creates.get(mid(m)) {
                                        pending_workspace_row(
                                            ui, tokens, m, pending, false,
                                        );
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
                        let pointer_y = ui.input().pointer.map(|(_, y)| y);
                        let target_id = pointer_y.and_then(|y| {
                            row_entries
                                .iter()
                                .find(|(m, id, _, r)| {
                                    *m == dmach && *id != did && y >= r.y && y < r.y + r.h
                                })
                                .map(|(_, id, _, _)| id.clone())
                        });
                        let over_target = target_id.is_some();
                        if let (Some(to), true) = (drop, over_target) {
                            let wss = workspaces_by_machine
                                .get(&dmach)
                                .cloned()
                                .unwrap_or_default();
                            let ordered: Vec<String> = wss
                                .iter()
                                .filter_map(|w| w.workspace_id.clone())
                                .collect();
                            if let Some(from) = ordered.iter().position(|id| *id == did) {
                                if to != from && to != from + 1 {
                                    match workspace_drop_decision(
                                        &ordered,
                                        &wss,
                                        &did,
                                        target_id.as_deref(),
                                        to,
                                    ) {
                                        WsDrop::Move { workspace_id, insert_index } => {
                                            let _ = bridge.rpc(
                                                &dmach,
                                                "workspace.move",
                                                json!({
                                                    "workspace_id": workspace_id,
                                                    "insert_index": insert_index,
                                                }),
                                            );
                                        }
                                        WsDrop::MoveBlock { workspace_ids, before_workspace_id } => {
                                            let mut params = json!({ "workspace_ids": workspace_ids });
                                            if let Some(b) = before_workspace_id {
                                                params["before_workspace_id"] = json!(b);
                                            }
                                            let _ = bridge.rpc(
                                                &dmach,
                                                "workspace.move_block",
                                                params,
                                            );
                                        }
                                        WsDrop::None => {}
                                    }
                                }
                            }
                        }
                    }
                }
            }
            view.ws_drag = held_ws_drag;
        });
        // The hovered or keyboard-focused agent supplies this frame's card.
        view.hover_card = None;
        agents_dock(ui, view, bridge, router, machine, &model, &shelves, dock_h);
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
    machines: &[MachineInfo],
    t: crate::tokens::Tokens,
    pending_nav: Rc<RefCell<Option<SidebarNavigation>>>,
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
                        *pending_nav.borrow_mut() = Some(SidebarNavigation::CreateWorkspace(m));
                    }
                }
            });
        });
}

/* --------------------------- machine folder ---------------------------- */

/// `MachineFolderHeader` — disclosure row; the add-workspace control
/// and workspace count stay visible per Pen `upFke`; secondary click
/// opens the folder `ContextMenu` (#1015).
fn folder_header(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    machine: &MachineInfo,
    count: usize,
    collapsed: bool,
) -> bool {
    let t = view.cx.tokens;
    let id = mid(machine).to_string();
    let offline = !matches!(
        machine.status.as_deref(),
        Some("online") | Some("connecting")
    );
    let aria_label = mlab(machine);
    let mut tooltip_shown = false;
    aria_row(ui, &aria_label, |ui| {
        let (_, response) = aria_el(ui, Role::Button, &aria_label)
            .keyboard_button()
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
                // Pen upFke: the disclosure chevron follows the label —
                // right while collapsed, down while expanded.
                icon(
                    ui,
                    if collapsed {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    },
                    12.0,
                    t.sidebar_muted_foreground,
                );
                ui.spacer();
            });
        let mut plus_hovered = false;
        let mut plus_clicked = false;
        // Pen upFke keeps the add-workspace control and the workspace
        // count visible on every folder header. Stack the add control
        // above the disclosure button as its sibling, preserving
        // independent pointer and accessibility targets.
        {
            ui.row()
                .w_fill()
                .h(32.0)
                .pr(ROW_INSET)
                .items_center()
                .justify_end()
                .gap(4.0)
                .children(|ui| {
                    let plus_label = format!("New workspace on {aria_label}");
                    let ink_key = ("device-add-highlight", id.as_str());
                    let highlighted = ui.local(ink_key, || false);
                    let color = if highlighted {
                        t.sidebar_foreground
                    } else {
                        t.sidebar_muted_foreground
                    };
                    let (_, plus) = aria_el(ui, Role::Button, &plus_label)
                        .keyboard_button()
                        .w(24.0)
                        .h(24.0)
                        .items_center()
                        .justify_center()
                        .rounded(4.0)
                        .hover(|r| r.bg(t.sidebar_row_hover))
                        .children_with_response(|ui| {
                            icon(ui, Icon::Plus, 16.0, color);
                        });
                    plus_hovered = plus.hovered();
                    let plus_focused = ui.has_keyboard_focus(&plus);
                    let next_highlighted = plus_hovered || plus_focused;
                    if highlighted != next_highlighted {
                        ui.local_mut(ink_key, || false, |value| *value = next_highlighted);
                        ui.request_repaint();
                    }
                    plus_clicked = plus.clicked();
                    let place = cpui::Place::Anchored {
                        anchor: plus.rect(),
                        side: cpui::Side::Bottom,
                        align: cpui::Align::Center,
                        gap: 0.0,
                    };
                    // CPUI includes the 1 px stroke in the text inset.
                    let max_width = (ui.window_size().0 - 2.0 * cpui::FLOAT_GAP).max(0.0);
                    let tooltip = glass_surface(t, 6.0)
                        .max_w(max_width)
                        .padding(cpui::Edges::xy(7.0, 3.0));
                    tooltip_shown = ui.tooltip_content(&plus, place, tooltip, |ui| {
                        ui.text(plus_label)
                            .text_size(12.0)
                            .line_height(15.0)
                            .text_color(t.foreground);
                    });
                    ui.text(count.to_string())
                        .text_size(11.0)
                        .text_color(t.sidebar_muted_foreground);
                });
        }
        if response.hovered() || plus_hovered {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if plus_clicked {
            *view.pending_nav.borrow_mut() = Some(SidebarNavigation::CreateWorkspace(id.clone()));
        } else if response.clicked() {
            view.collapsed.insert(id.clone(), !collapsed);
        }
        if let Some(place) = context_menu_place(ui, &response) {
            view.folder_menu = Some(DeviceMenu { machine: id, place, trigger: response, closing: false });
        }
    });
    tooltip_shown
}

/// Pen HC7QF device menu. Returns whether the panel stays open.
fn folder_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    menu: &mut DeviceMenu,
    tokens: crate::tokens::Tokens,
    pending_nav: &RefCell<Option<SidebarNavigation>>,
    rendered: Option<&mut CaptureShell>,
) -> bool {
    let Some(machine) = bridge.machines.iter().find(|machine| mid(machine) == menu.machine) else {
        return false;
    };
    let device = mid(machine);
    let connected = bridge.has_session(device) || machine.status.as_deref() == Some("connecting");
    let connection_enabled = device != crate::bridge_host::LOCAL_MACHINE && machine.enabled != Some(false);
    let (action, label, glyph) = if connected {
        (DeviceMenuAction::Disconnect, "Disconnect", Icon::Unplug)
    } else {
        (DeviceMenuAction::Connect, "Connect", Icon::Plug)
    };
    // Fade in on open, out on `closing` (issue #1589); reduce-motion
    // snaps via theme.motion = 0.
    let open_t = ui.fade("device-menu", !menu.closing);
    // The exit fade keeps the panel mounted but must not keep eating
    // presses: skip the light-dismiss layer once `closing` starts so the
    // first click after a choice reaches the UI beneath (the Web
    // `data-ending-style:pointer-events-none` contract). `dismissed`
    // still unmounts the menu on that press.
    if !menu.closing {
        ui.overlay(cpui::Place::Fill).children(|ui| {
            ui.column().w_fill().h_fill().children_with_response(|_| {});
        });
    }
    // `interactive` drops once `closing` starts: the exit fade still
    // paints, but neither the panel nor its items may claim the press —
    // the first click after a choice reaches the UI beneath (issue
    // #1404, Web `data-ending-style:pointer-events-none`).
    let popup = ui.context_menu_content(menu.place, context_menu_style(tokens).opacity(open_t), &menu.trigger, !menu.closing, |ui| {
        let (connection, connection_highlighted) = context_action(ui, tokens, label, glyph, connection_enabled, false);
        let (new, new_highlighted) = context_action(ui, tokens, "New workspace here", Icon::SquarePen, true, false);
        let items = [
            CaptureDeviceMenuItem { action, highlighted: connection_highlighted },
            CaptureDeviceMenuItem { action: DeviceMenuAction::NewWorkspace, highlighted: new_highlighted },
        ];
        (connection.clicked(), new.clicked(), items)
    });
    let Some(((connection, new, items), closed)) = popup else {
        return false;
    };
    // `exiting` is the pre-frame state: the activation frame still
    // dispatches while starting the exit fade; mid-fade clicks are
    // swallowed (Web `data-ending-style` pointer-events-none).
    let exiting = menu.closing;
    if closed && !exiting {
        menu.closing = true;
    }
    let (connection, new) = if exiting { (false, false) } else { (connection, new) };
    if let Some(shell) = rendered {
        shell.device_menu(device, items);
    }
    if connection {
        if connected {
            bridge.machine_disconnect(device);
        } else {
            bridge.machine_connect(device);
        }
    } else if new {
        *pending_nav.borrow_mut() = Some(SidebarNavigation::CreateWorkspace(device.to_owned()));
    }
    // Dispatch runs before the exit check: `open_t` can still read ~0
    // on a reopen whose fade-in has not stepped yet (#1586 ordering).
    !(menu.closing && open_t <= 0.0)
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

/// Pen workspace row KGigE: title and status above branch and agent marks.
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
    agent_marks: &[&str],
    in_folder: bool,
    badges: Option<crate::workspace_git::GitBadges>,
    is_active: bool,
    is_dragged: bool,
    suppress_click: bool,
    stale: bool,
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
    let m = mid(machine).to_string();
    let wsid = ws_id.clone();
    let cur = current_machine.to_string();
    let t = view.cx.tokens;
    let status = ws.agent_status.as_deref().unwrap_or("idle");
    // A stale machine's rows show last-known data only: the agent
    // status is not live, so the label stays but renders muted — the
    // machine folder header carries the offline state (Pen `enabled:false`
    // rows keep their last-known status text).
    let (status_label, status_color) = match status {
        "working" => ("Working", t.primary),
        "blocked" => ("Blocked", t.warning_foreground),
        "done" => ("Done", t.success_foreground),
        "idle" => ("Idle", t.muted_foreground),
        _ => ("Unknown", t.muted_foreground),
    };
    let status_color = if stale {
        t.sidebar_muted_foreground
    } else {
        status_color
    };
    let aria_label = format!("{title} — {}, {status_label}", meta.join(" · "));
    // `transition-colors` ease (issue #1583): the hover target comes
    // from last frame's published set; this frame's `response.hovered()`
    // re-publishes below.
    let row_key = format!("{m}\u{1f}{wsid}");
    let hoverable = !is_active && !stale;
    let hover_t = if hoverable {
        ui.animate(
            ("sidebar-row-hover", row_key.as_str()),
            if view.row_hover_prev.contains(&row_key) {
                1.0
            } else {
                0.0
            },
        )
    } else {
        0.0
    };
    let mut row_out = (cpui::Rect::default(), false);
    aria_row(ui, &aria_label, |ui| {
        let (_, response) = aria_el(ui, Role::Button, &aria_label)
            .style(if is_active {
                Raised::ListRow.surface(cpui::Style::row(), t)
            } else {
                cpui::Style::row().border(1.0, t.bg_clear)
            })
            .w_fill()
            .py(5.0)
            .pr(ROW_INSET - 1.0)
            .pl(if in_folder { 27.0 } else { ROW_INSET - 1.0 })
            .rounded(12.0)
            .when(hoverable, |r| {
                r.bg(t.bg_clear.mix(t.sidebar_row_hover, hover_t))
            })
            .when(is_dragged, |r| r.opacity(0.6))
            .children_with_response(|ui| {
                ui.column().w_fill().gap(2.0).children(|ui| {
                    ui.row().w_fill().gap(8.0).items_center().children(|ui| {
                        ui.text(&title)
                            .w_fill()
                            .truncate()
                            .text_size(13.0)
                            .line_height(16.25)
                            .text_color(if stale {
                                t.sidebar_muted_foreground
                            } else {
                                t.sidebar_foreground
                            })
                            .when(is_active, |x| x.font_medium());
                        ui.text(status_label)
                            .text_size(11.0)
                            .line_height(13.75)
                            .text_color(status_color)
                            .when(status == "working", |x| x.font_medium())
                            .when(status == "blocked", |x| x.font_semibold());
                    });
                    ui.row().w_fill().min_h(14.0).gap(8.0).items_center().children(|ui| {
                        ui.row().w_fill().min_w(0.0).gap(8.0).items_center().children(|ui| {
                            if let Some(branch) = branch {
                                ui.row().gap(3.0).items_center().children(|ui| {
                                    icon(ui, Icon::GitBranch, 12.0, t.sidebar_muted_foreground);
                                    ui.text(branch)
                                        .text_size(11.0)
                                        .text_color(t.sidebar_muted_foreground)
                                        .truncate();
                                });
                            }
                            if let Some(b) = badges {
                                if b.ahead > 0 {
                                    git_badge(ui, Icon::ArrowUp, b.ahead, t);
                                }
                                if b.behind > 0 {
                                    git_badge(ui, Icon::ArrowDown, b.behind, t);
                                }
                                if b.dirty > 0 {
                                    git_badge(ui, Icon::FileDiff, b.dirty, t);
                                }
                            }
                        });
                        ui.row().gap(2.0).items_center().children(|ui| {
                            for kind in agent_marks {
                                agent_status::shell_agent_mark(ui, kind, 14.0);
                            }
                        });
                    });
                });
            });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
            if hoverable {
                view.row_hover.insert(row_key.clone());
            }
        }
        let pressed = response.pressed();
        if response.clicked() && !suppress_click {
            bridge.select_workspace(&m, &wsid, &cur);
            router.navigate(&Router::workspace_hash(&m, &wsid));
        }
        row_out = (response.rect(), pressed);
        // Stale rows stay routable (the canvas resolves the held snapshot
        // to its Stale/Down state with a Reconnect affordance) but carry
        // no mutation surface: no drag source, no workspace context menu.
        if !stale {
            if let Some(place) = context_menu_place(ui, &response) {
                view.ws_menu = Some(WorkspaceMenu {
                    machine: m.clone(),
                    workspace: wsid.clone(),
                    place,
                    trigger: response,
                    closing: false,
                });
            }
        }
    });
    row_out
}

/// In-flight `workspace.create` row (issue #1766): one non-interactive
/// "New workspace — <phase>" entry per machine, driven by the
/// bridge's pending map so it appears in the frame after the request
/// and disappears when the create confirms, fails or is interrupted.
/// No click, drag or context menu — the confirmed workspace row
/// replaces it. `in_folder` mirrors [`workspace_row`]: grouped mode
/// leans on the machine folder header, flat mode prints the machine
/// label so concurrent creates stay distinguishable.
fn pending_workspace_row(
    ui: &mut Ui<'_>,
    t: crate::tokens::Tokens,
    machine: &MachineInfo,
    pending: &crate::bridge_host::PendingWorkspaceCreate,
    in_folder: bool,
) {
    use crate::bridge_host::PendingWorkspaceCreatePhase as Phase;
    let status_label = match pending.phase {
        Phase::Connecting => "Connecting…",
        Phase::Sent => "Creating…",
        Phase::Confirming => "Confirming…",
    };
    let machine_label = mlab(machine);
    let aria_label = format!("New workspace — {status_label} on {machine_label}");
    surface(ui, Role::ListItem, &aria_label, true, false, |ui| {
        ui.row()
            .style(cpui::Style::row().border(1.0, t.bg_clear))
            .w_fill()
            .py(5.0)
            .pr(ROW_INSET - 1.0)
            .pl(if in_folder { 27.0 } else { ROW_INSET - 1.0 })
            .rounded(12.0)
            .children(|ui| {
                ui.column().w_fill().gap(2.0).children(|ui| {
                    ui.row().w_fill().gap(8.0).items_center().children(|ui| {
                        ui.text("New workspace")
                            .w_fill()
                            .truncate()
                            .text_size(13.0)
                            .line_height(16.25)
                            .text_color(t.sidebar_foreground);
                        ui.text(status_label)
                            .text_size(11.0)
                            .line_height(13.75)
                            .text_color(t.primary);
                    });
                    ui.row().w_fill().min_h(14.0).gap(8.0).items_center().children(|ui| {
                        if !in_folder {
                            ui.text(machine_label)
                                .text_size(11.0)
                                .text_color(t.sidebar_muted_foreground)
                                .truncate();
                        }
                    });
                });
            });
    });
}

impl SidebarView {
    /// Pen nhwoS workspace menu.
    fn workspace_context_menu(
        &mut self,
        ui: &mut Ui<'_>,
        bridge: &BridgeHost,
        current_machine: &str,
        menu: &mut WorkspaceMenu,
        confirm_close_ws: bool,
        rendered: Option<&mut CaptureShell>,
    ) -> bool {
        use WorkspaceMenuAction as Action;

        let machine = menu.machine.as_str();
        let workspace = menu.workspace.as_str();
        let Some(info) = bridge
            .snapshots
            .get(machine)
            .and_then(|snapshot| snapshot.workspaces.as_deref())
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item.workspace_id.as_deref() == Some(workspace))
            })
        else {
            return false;
        };
        let tokens = self.cx.tokens;
        // Fade in on open, out on `closing` (issue #1589); reduce-motion
        // snaps via theme.motion = 0.
        let open_t = ui.fade("workspace-menu", !menu.closing);
        // Skip the light-dismiss layer during the exit fade so the first
        // press after a choice reaches the UI beneath (see
        // `folder_context_menu`).
        if !menu.closing {
            ui.overlay(cpui::Place::Fill).children(|ui| {
                ui.column().w_fill().h_fill().children_with_response(|_| {});
            });
        }
        let popup = ui.context_menu_content(
            menu.place,
            context_menu_style(tokens).opacity(open_t),
            &menu.trigger,
            !menu.closing,
            |ui| {
                let mut selected = None;
                let items = [
                    (Action::Focus, "Focus", Icon::MousePointerClick),
                    (Action::Rename, "Rename…", Icon::Pencil),
                    (Action::NewWorkspace, "New workspace here", Icon::SquarePen),
                    (Action::CopyId, "Copy workspace ID", Icon::Copy),
                    (Action::Close, "Close", Icon::X),
                ]
                .map(|(action, label, glyph)| {
                    let destructive = action == Action::Close;
                    if destructive {
                        context_menu_separator(ui, tokens);
                    }
                    let (response, highlighted) =
                        context_action(ui, tokens, label, glyph, true, destructive);
                    if response.clicked() {
                        selected = Some(action);
                    }
                    CaptureWorkspaceMenuItem {
                        action,
                        highlighted,
                    }
                });
                (selected, items)
            },
        );
        let Some(((selected, items), closed)) = popup else {
            return false;
        };
        // `exiting` is the pre-frame state: the activation frame still
        // dispatches while starting the exit fade; mid-fade clicks are
        // swallowed (Web `data-ending-style` pointer-events-none).
        let exiting = menu.closing;
        if closed && !exiting {
            menu.closing = true;
        }
        let selected = selected.filter(|_| !exiting);
        if let Some(shell) = rendered {
            shell.workspace_menu(machine, workspace, items);
        }
        match selected {
            Some(Action::Focus) => {
                bridge.select_workspace(machine, workspace, current_machine);
                *self.pending_nav.borrow_mut() = Some(SidebarNavigation::Route(Router::workspace_hash(machine, workspace)));
            }
            Some(Action::Rename) => {
                *bridge.rename.borrow_mut() = Some(RenameTarget {
                    kind: "workspace",
                    id: workspace.to_owned(),
                    label: info.label.clone().unwrap_or_default(),
                    machine: machine.to_owned(),
                    return_focus: Some(menu.trigger),
                });
            }
            Some(Action::NewWorkspace) => {
                *self.pending_nav.borrow_mut() = Some(SidebarNavigation::CreateWorkspace(machine.to_owned()));
            }
            Some(Action::CopyId) => ui.copy_text(workspace.to_owned()),
            Some(Action::Close) => {
                let pane_count = info
                    .pane_count
                    .as_ref()
                    .and_then(serde_json::Number::as_f64)
                    .unwrap_or(0.0);
                if confirm_close_ws && pane_count > 0.0 {
                    *self.confirm_close.borrow_mut() =
                        Some((machine.to_owned(), workspace.to_owned()));
                } else {
                    let _ = bridge.rpc(
                        machine,
                        "workspace.close",
                        json!({"workspace_id": workspace}),
                    );
                }
            }
            None => {}
        }
        // Dispatch runs before the exit check: `open_t` can still read
        // ~0 on a reopen whose fade-in has not stepped yet (#1586).
        !(menu.closing && open_t <= 0.0)
    }
}

/* ------------------------------ agent shelves --------------------------- */

struct AgentModel<'a> {
    sections: AgentSections<'a>,
    workspace_marks: HashMap<&'a str, HashMap<&'a str, Vec<&'a str>>>,
    signature_counts: HashMap<String, usize>,
    route_agent_key: Option<String>,
    /// Surviving organize records (`partitionAgents`' `organize`
    /// overlay) — snoozed rows read `until` for their meta line.
    organize: Map<String, Value>,
}

impl<'a> AgentModel<'a> {
    fn workspace_marks(&self, machine: &str, workspace: &str) -> &[&'a str] {
        self.workspace_marks
            .get(machine)
            .and_then(|workspaces| workspaces.get(workspace))
            .map_or(&[], Vec::as_slice)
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

    let mut workspace_marks: HashMap<&str, HashMap<&str, Vec<&str>>> = HashMap::new();
    for entry in &entries {
        if let Some(workspace) = entry.agent.workspace_id.as_deref() {
            let marks = workspace_marks
                .entry(mid(entry.machine))
                .or_default()
                .entry(workspace)
                .or_default();
            // Pen KGigE agent icons are distinct kinds (codex+claude),
            // capped at three slots — dedupe before the cap.
            let kind = entry.agent.agent.as_deref().unwrap_or("");
            if marks.len() < 3 && !marks.contains(&kind) {
                marks.push(kind);
            }
        }
    }

    // `routeAgentKey` — the agent whose pane is the routed workspace's
    // `view.focusedPane` (canonical `deriveWorkspace`, not the
    // snapshot-global `focused_pane_id` which can name another
    // workspace's pane).
    let route_agent_key = active.and_then(|(am, ws)| {
        let snap = bridge.snapshots.get(am)?;
        let pane_id = state_projections::derive_workspace(Some(snap), Some(ws))
            .focused_pane
            .and_then(|p| p.pane_id.as_deref())?;
        entries
            .iter()
            .find(|e| mid(e.machine) == am && e.agent.pane_id.as_deref() == Some(pane_id))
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
        workspace_marks,
        signature_counts: counts,
        route_agent_key,
        organize: organize_out,
    }
}

const DOCK_CHROME_H: f32 = 2.0 + 4.0 + 2.0 * CONTENT_INSET;

struct DockShelf<'a> {
    section: AgentSection,
    count: usize,
    expanded: bool,
    /// Eased 0–1 open fraction from `ui.animate` (issue #1549): rows
    /// render proportionally to it so a collapse shrinks through the
    /// row list instead of dropping it in one frame. `body` rewrites
    /// it once per frame before the dock height is measured.
    open: f32,
    marks: Vec<&'a str>,
    visible: Vec<&'a AgentListEntry<'a>>,
    hidden: usize,
}

impl DockShelf<'_> {
    fn rows_height(&self) -> f32 {
        self.visible.len() as f32 * AGENT_ROW_H + if self.hidden > 0 { SHOW_MORE_H } else { 0.0 }
    }

    /// Row-list height actually shown this frame — the natural height
    /// scaled by the animated open fraction.
    fn shown_rows_height(&self) -> f32 {
        self.rows_height() * self.open
    }
}

fn dock_shelves<'a>(model: &'a AgentModel<'a>, view: &SidebarView) -> Vec<DockShelf<'a>> {
    AGENT_SECTIONS
        .into_iter()
        .filter_map(|section| {
            let list = section_list(&model.sections, section);
            if list.is_empty() {
                return None;
            }
            let key = section_key(section);
            let expanded = view.shelves.get(key).copied().unwrap_or(true);
            let limit = (!agent_shelf_uncapped(section)).then(|| {
                view.shelf_limits
                    .get(key)
                    .copied()
                    .unwrap_or_else(|| agent_shelf_initial_limit(section))
            });
            // Rows are always computed as the expanded shelf lays them
            // out; the animated `open` fraction — not `expanded` —
            // decides how much of them shows, so a collapsing shelf
            // shrinks through its rows (issue #1549). Once the
            // transition settles at `open == 0` the Pen canonical
            // header-only collapsed shelf is what remains.
            let (visible, hidden) =
                shelf_rows(list, true, limit, model.route_agent_key.as_deref());
            Some(DockShelf {
                section,
                count: list.len(),
                expanded,
                open: if expanded { 1.0 } else { 0.0 },
                marks: list
                    .iter()
                    .take(3)
                    .map(|entry| entry.agent.agent.as_deref().unwrap_or(""))
                    .collect(),
                visible,
                hidden,
            })
        })
        .collect()
}

/// The dock retains every header and divides the capped space among lists.
fn agents_dock_height(shelves: &[DockShelf<'_>], body_h: f32) -> f32 {
    if shelves.is_empty() {
        return 0.0;
    }
    let natural = dock_chrome_height(shelves.len())
        + shelves.iter().map(DockShelf::shown_rows_height).sum::<f32>();
    natural.min(body_h * DOCK_MAX_FRAC)
}

fn dock_chrome_height(count: usize) -> f32 {
    DOCK_CHROME_H + SHELF_HEADER_H * count as f32 + DOCK_SHELF_GAP * count.saturating_sub(1) as f32
}

/// Pen Agents Dock l82vJ1 with independently scrollable expanded shelves.
#[allow(clippy::too_many_arguments)]
fn agents_dock(
    ui: &mut Ui<'_>,
    view: &mut SidebarView,
    bridge: &BridgeHost,
    router: &mut Router,
    machine: &str,
    model: &AgentModel<'_>,
    shelves: &[DockShelf<'_>],
    dock_h: f32,
) {
    if dock_h <= 0.0 || shelves.is_empty() {
        return;
    }
    let t = view.cx.tokens;
    let natural_rows = shelves.iter().map(DockShelf::shown_rows_height).sum::<f32>();
    let row_budget = (dock_h - dock_chrome_height(shelves.len())).max(0.0);
    let scale = if natural_rows > 0.0 {
        (row_budget / natural_rows).min(1.0)
    } else {
        0.0
    };

    ui.column().w_fill().h(dock_h).px(CONTENT_INSET).pb(CONTENT_INSET).children(|ui| {
        ui.column()
            .style(Raised::Surface.surface(cpui::Style::column(), t))
            .w_fill()
            .h_fill()
            .px(CONTENT_INSET)
            .pt(4.0)
            .pb(CONTENT_INSET)
            .gap(DOCK_SHELF_GAP)
            .rounded(12.0)
            .overflow_hidden()
            .children(|ui| {
                for item in shelves {
                    shelf(
                        ui,
                        view,
                        bridge,
                        router,
                        machine,
                        model,
                        item,
                        item.shown_rows_height() * scale,
                    );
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
    item: &DockShelf<'_>,
    rows_h: f32,
) {
    let t = view.cx.tokens;
    let DockShelf {
        section,
        count,
        expanded,
        marks,
        visible,
        hidden,
        ..
    } = item;
    let (section, expanded, hidden) = (*section, *expanded, *hidden);
    let key = section_key(section).to_string();

    ui.column().w_fill().h(SHELF_HEADER_H + rows_h).children(|ui| {
        let header_label = format!("{}, {}", section_label(section), count);
        let (_, header) = aria_el(ui, Role::Button, &header_label)
            .keyboard_button()
            .aria_expanded(expanded)
            .w_fill()
            .h(SHELF_HEADER_H)
            .rounded(6.0)
            .items_center()
            .pl(10.0)
            .pr(8.0)
            .gap(6.0)
            .children_with_response(|ui| {
                ui.row().gap(4.0).items_center().children(|ui| {
                    ui.text(section_label(section))
                        .text_size(12.0)
                        .font_weight(if section == AgentSection::Attention {
                            cpui::FontWeight::SEMIBOLD
                        } else {
                            cpui::FontWeight::MEDIUM
                        })
                        .text_color(if section == AgentSection::Attention {
                            t.sidebar_foreground
                        } else {
                            t.sidebar_muted_foreground
                        });
                    icon(
                        ui,
                        if expanded { Icon::ChevronDown } else { Icon::ChevronRight },
                        12.0,
                        t.sidebar_muted_foreground,
                    );
                });
                ui.spacer();
                if !expanded {
                    ui.row().gap(4.0).items_center().children(|ui| {
                        for kind in marks {
                            agent_status::shell_agent_mark(ui, kind, 16.0);
                        }
                    });
                    ui.text(count.to_string())
                        .text_size(11.0)
                        .line_height(13.75)
                        .text_color(t.sidebar_muted_foreground);
                }
            });
        if header.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if header.clicked() {
            let next = !expanded;
            view.shelves.insert(key.clone(), next);
            view.shelves_dirty = true;
        }
        if rows_h > 0.0 && !visible.is_empty() {
            let list_label = format!("{} agents", section_label(section));
            surface(ui, Role::List, &list_label, true, false, |ui| {
                ui.scroll()
                    .w_fill()
                    .h(rows_h)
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

/// Selected-pill identity for an agent shelf row — true only for the
/// route-selected agent (`routeAgentKey`), never for the other
/// per-workspace `agent.focused` rows.
fn agent_row_selected(model: &AgentModel<'_>, entry: &AgentListEntry<'_>) -> bool {
    model.route_agent_key.as_deref() == Some(agent_shelf_entry_key(entry).as_str())
}

/// Pen WSxli: workspace, available prompt or work text, and an agent mark.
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
    // `agent.focused` is per-workspace (every workspace's focused pane
    // reports it), so it would light one selected pill per workspace;
    // the selected style follows the route-selected `routeAgentKey`.
    let selected = agent_row_selected(model, entry);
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
    let workspace = entry.workspace_title.as_deref().filter(|name| !name.is_empty());
    let workspace_text = workspace.unwrap_or(&title);
    let prompt = agent.agent_status.as_deref().and_then(|status| {
        agent.state_labels.as_ref()?.get(status)?.as_str().filter(|prompt| !prompt.trim().is_empty())
    });
    let detail = prompt
        .or_else(|| aux.first().map(String::as_str))
        .or_else(|| work.as_deref().filter(|work| !work.is_empty() && *work != workspace_text))
        .or_else(|| meta.first().map(String::as_str))
        .or_else(|| (workspace.is_some() && !name_is_kind && display != workspace_text).then_some(display.as_str()));
    if let Some(detail) = detail.filter(|detail| *detail != title) {
        aria_label.push_str(&format!(" — {detail}"));
    }
    // `transition-colors` ease (issue #1583) — same one-frame-lag
    // publish pattern as `workspace_row`.
    let row_key = format!("agent\u{1f}{}", state_projections::agent_row_signature(entry));
    let hoverable = !selected;
    let hover_t = if hoverable {
        ui.animate(
            ("sidebar-row-hover", row_key.as_str()),
            if view.row_hover_prev.contains(&row_key) {
                1.0
            } else {
                0.0
            },
        )
    } else {
        0.0
    };
    aria_row(ui, &aria_label, |ui| {
        let (_, response) = aria_el(ui, Role::Button, &aria_label)
            .style(if selected {
                Raised::ListRow.surface(cpui::Style::row(), t)
            } else {
                cpui::Style::row().border(1.0, t.bg_clear)
            })
            .keyboard_button()
            .w_fill()
            .h(AGENT_ROW_H)
            .px(ROW_INSET - 1.0)
            .items_center()
            .gap(6.0)
            .rounded(12.0)
            .when(hoverable, |r| {
                r.bg(t.bg_clear.mix(t.sidebar_row_hover, hover_t))
            })
            .children_with_response(|ui| {
                ui.row().max_w(88.0).overflow_hidden().children(|ui| {
                    ui.text(workspace_text)
                        .truncate()
                        .text_size(13.0)
                        .font_medium()
                        .text_color(t.sidebar_foreground);
                });
                if let Some(detail) = detail {
                    ui.text(detail)
                        .w_fill()
                        .truncate()
                        .text_size(12.0)
                        .line_height(16.0)
                        .text_color(t.sidebar_muted_foreground);
                } else {
                    ui.spacer();
                }
                agent_status::shell_agent_mark(ui, agent.agent.as_deref().unwrap_or(""), 14.0);
            });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
            if hoverable {
                view.row_hover.insert(row_key.clone());
            }
        }
        // `focusAgent`: selectWorkspace → navigate → pane.focus.
        if response.clicked() {
            bridge.select_workspace(&m, &ws_id, &cur);
            router.navigate(&Router::workspace_hash(&m, &ws_id));
            if !pane_id.is_empty() {
                bridge.focus_pane(&m, &pane_id);
            }
        }
        if let Some(place) = context_menu_place(ui, &response) {
            view.agent_menu = Some(AgentMenuTarget {
                machine: m.clone(),
                workspace: ws_id.clone(),
                pane: pane_id.clone(),
                place,
                row: response.id(),
                trigger: Some(response),
                closing: false,
            });
        } else if let Some(menu) = view.agent_menu.as_mut().filter(|menu| {
            menu.machine == m && menu.workspace == ws_id && menu.pane == pane_id
                && (!pane_id.is_empty() || menu.row == response.id())
                && response.rect().w > 0.0
        }) {
            menu.trigger = Some(response);
            if matches!(menu.place, cpui::Place::Below(_)) {
                menu.place = cpui::Place::Below(response.rect());
            }
        }
        // Hover takes precedence if a different row still has keyboard focus.
        let tooltip_active = ui.tooltip_target_active(&response);
        if tooltip_active && (response.hovered() || view.hover_card.is_none()) {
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
                m.clone(),
                pane_id.clone(),
            ));
        }
    });
}

/// Pen `sokjy`: glass hover details at the trailing edge of the sidebar.
fn agent_hover_card(
    ui: &mut Ui<'_>,
    anchor: cpui::Rect,
    sidebar_width: f32,
    props: &Value,
    cx: &mut MountCx,
) {
    let window_width = ui.window_size().0;
    let width = 238.0_f32.min((window_width - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let place = if sidebar_width + width + cpui::FLOAT_GAP <= window_width {
        cpui::Place::Anchored {
            anchor,
            side: cpui::Side::Right,
            align: cpui::Align::Start,
            gap: (sidebar_width - anchor.right()).max(0.0),
        }
    } else {
        cpui::Place::Below(anchor)
    };
    ui.tooltip_at(
        place,
        // The shared glass's inner stroke contributes 1 px to Pen's 12 px inset.
        floating_glass_style(cx.tokens).avoid_shadow_clip().w(width).p(11.0),
        |ui| {
            shell_rows::render_agent_hover_card(ui, props, &[], cx);
        },
    );
}

/// Real agent actions share the shell context-menu material and
/// interaction path. Canonical `AgentRow.tsx` items: Focus, Details…
/// (only when the entry resolves a pane), separator, the plugin-backed
/// organize section (Restore/Settle/Snooze presets or the
/// unavailable-reason row), separator, Copy pane ID, Copy workspace
/// ID. The organize section reads `InboxView` readiness/reason/shelf
/// and queues `InboxAction`s the shell drains into
/// `InboxView::organize`.
#[allow(clippy::too_many_arguments)]
fn agent_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    current_machine: &str,
    menu: &mut AgentMenuTarget,
    tokens: crate::tokens::Tokens,
    pending_nav: &RefCell<Option<SidebarNavigation>>,
    inbox_actions: Rc<RefCell<Vec<InboxAction>>>,
    inbox: &InboxView,
) -> bool {
    #[derive(Clone, Copy)]
    enum Action {
        Focus,
        Details,
        Restore,
        Settle,
        Snooze1h,
        Snooze1d,
        Snooze1w,
        CopyPane,
        CopyWorkspace,
    }

    let Some(trigger) = &menu.trigger else { return false };
    let has_pane = !menu.pane.is_empty();
    let mid = menu.machine.clone();
    let pid = menu.pane.clone();
    // Fade in on open, out on `closing` (issue #1589); reduce-motion
    // snaps via theme.motion = 0.
    let open_t = ui.fade("agent-menu", !menu.closing);
    // Skip the light-dismiss layer during the exit fade so the first
    // press after a choice reaches the UI beneath (see
    // `folder_context_menu`).
    if !menu.closing {
        ui.overlay(cpui::Place::Fill).children(|ui| {
            ui.column().w_fill().h_fill().children_with_response(|_| {});
        });
    }
    // `interactive` drops once `closing` starts — see `folder_context_menu`.
    let popup = ui.context_menu_content(menu.place, context_menu_style(tokens).opacity(open_t), trigger, !menu.closing, |ui| {
        let mut selected = None;
        if context_action(ui, tokens, "Focus", Icon::MousePointerClick, true, false)
            .0
            .clicked()
        {
            selected = Some(Action::Focus);
        }
        if has_pane
            && context_action(ui, tokens, "Details…", Icon::Info, true, false)
                .0
                .clicked()
        {
            selected = Some(Action::Details);
        }
        context_menu_separator(ui, tokens);
        // Organize section — canonical `AgentRow.tsx`: when the host's
        // inbox plugin isn't usable the section collapses to one
        // disabled reason row; otherwise Restore (shelved rows),
        // Settle (not snoozed) and Snooze presets (not settled).
        // Canonical nests presets in a `ContextMenuSub` — CPUI menus
        // are flat, so the three presets render as sibling items
        // (recorded approximation).
        if !inbox.ready(&mid) {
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
            context_action(ui, tokens, label, Icon::CircleAlert, false, false);
        } else {
            let shelf = inbox.shelf_of(&mid, &pid);
            let shelved = matches!(
                shelf,
                Some(crate::inbox::AgentOrganizeKind::Settled)
                    | Some(crate::inbox::AgentOrganizeKind::Snoozed)
            );
            let snoozed = shelf == Some(crate::inbox::AgentOrganizeKind::Snoozed);
            let settled = shelf == Some(crate::inbox::AgentOrganizeKind::Settled);
            if shelved
                && context_action(ui, tokens, "Restore", Icon::RotateCcw, true, false)
                    .0
                    .clicked()
            {
                selected = Some(Action::Restore);
            }
            if !snoozed
                && context_action(ui, tokens, "Settle", Icon::Check, true, false)
                    .0
                    .clicked()
            {
                selected = Some(Action::Settle);
            }
            if !settled {
                for (label, glyph, action) in [
                    ("Snooze — 1 hour", Icon::Moon, Action::Snooze1h),
                    ("Snooze — 1 day", Icon::Moon, Action::Snooze1d),
                    ("Snooze — 1 week", Icon::Moon, Action::Snooze1w),
                ] {
                    if context_action(ui, tokens, label, glyph, true, false)
                        .0
                        .clicked()
                    {
                        selected = Some(action);
                    }
                }
            }
        }
        context_menu_separator(ui, tokens);
        if has_pane
            && context_action(ui, tokens, "Copy pane ID", Icon::Copy, true, false)
                .0
                .clicked()
        {
            selected = Some(Action::CopyPane);
        }
        if context_action(ui, tokens, "Copy workspace ID", Icon::Copy, true, false)
            .0
            .clicked()
        {
            selected = Some(Action::CopyWorkspace);
        }
        selected
    });
    let Some((selected, closed)) = popup else { return false };
    // `exiting` is the pre-frame state: the activation frame still
    // dispatches while starting the exit fade; mid-fade clicks are
    // swallowed (Web `data-ending-style` pointer-events-none).
    let exiting = menu.closing;
    if closed && !exiting {
        menu.closing = true;
    }
    let selected = selected.filter(|_| !exiting);
    // Organize selections queue `InboxAction`s — the shell drains
    // `take_inbox_actions` into `InboxView::organize` after render
    // (`inboxOrganize` parity; the `FnOnce` popup closure can't hold
    // `&mut`).
    let organize = |action: &str, spec: Option<&str>| {
        inbox_actions.borrow_mut().push(InboxAction {
            machine: mid.clone(),
            pane_id: pid.clone(),
            action: action.to_string(),
            snooze_spec: spec.map(str::to_string),
        });
    };
    match selected {
        Some(Action::Focus) => {
            bridge.select_workspace(&menu.machine, &menu.workspace, current_machine);
            *pending_nav.borrow_mut() = Some(SidebarNavigation::Route(Router::workspace_hash(&menu.machine, &menu.workspace)));
            if has_pane {
                bridge.focus_pane(&menu.machine, &menu.pane);
            }
        }
        Some(Action::Details) => {
            *bridge.open_surface.borrow_mut() = Some(crate::right_panel::RightPanelSurface::agent_details(&menu.pane));
        }
        Some(Action::Restore) => organize("restore", None),
        Some(Action::Settle) => organize("settle", None),
        Some(Action::Snooze1h) => organize("snooze", Some("+1h")),
        Some(Action::Snooze1d) => organize("snooze", Some("+1d")),
        Some(Action::Snooze1w) => organize("snooze", Some("+7d")),
        Some(Action::CopyPane) => ui.copy_text(menu.pane.clone()),
        Some(Action::CopyWorkspace) => ui.copy_text(menu.workspace.clone()),
        None => {}
    }
    // Dispatch runs before the exit check: `open_t` can still read ~0
    // on a reopen whose fade-in has not stepped yet (#1586 ordering).
    !(menu.closing && open_t <= 0.0)
}

/* -------------------------------- footer ------------------------------- */

/// Pen r7BCX footer: settings + usage-gauge utility buttons, gap 4,
/// left-aligned — no spacer, no attention shortcut (the dock's
/// Attention shelf owns blocked-work rows).
fn footer(ui: &mut Ui<'_>, view: &SidebarView, bridge: &BridgeHost, router: &mut Router) {
    let t = view.cx.tokens;
    ui.row()
        .w_fill()
        .h(FOOTER_H)
        .px(CONTENT_INSET)
        .pt(4.0)
        .pb(CONTENT_INSET)
        .items_center()
        .gap(4.0)
        .children(|ui| {
            for (label, icon_kind, tooltip, on_click) in [
                (
                    "Settings",
                    Icon::Settings,
                    "Settings",
                    FooterAction::Settings,
                ),
                (
                    "Usage",
                    Icon::Gauge,
                    "Usage",
                    FooterAction::Usage,
                ),
            ] {
                let (_, button) = aria_el(ui, Role::Button, label)
                    .style(Raised::Surface.surface(cpui::Style::row(), t))
                    .w(28.0)
                    .h(28.0)
                    .items_center()
                    .justify_center()
                    .rounded(14.0)
                    .hover(|s| s.bg_vertical(t.raised_hi_top, t.raised_hi_bottom))
                    .children_with_response(|ui| {
                        icon(ui, icon_kind, 14.0, t.sidebar_foreground);
                    });
                if button.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                ui.tooltip(&button, tooltip);
                if button.clicked() {
                    match on_click {
                        FooterAction::Settings => {
                            // Toggle (issue #1605): the footer button
                            // is the modal's other open/close
                            // affordance — a second click leaves
                            // settings for the last main route, the
                            // same contract `close_settings` gives the
                            // ⌘, chord and Escape.
                            if matches!(router.route(), ShellRoute::Settings { .. }) {
                                router.close_settings();
                            } else {
                                router.navigate(&Router::settings_hash(None));
                            }
                        }
                        FooterAction::Usage => {
                            *bridge.open_surface.borrow_mut() =
                                crate::right_panel::RightPanelSurface::for_kind("usage");
                        }
                    }
                }
            }
        });
}

enum FooterAction {
    Settings,
    Usage,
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
    let open_t = ui.fade("confirm-close-dialog", true);
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui
            .column()
            .w_fill()
            .h_fill()
            .items_center()
            .justify_center()
            .bg(t.background.alpha(0.6 * open_t))
            .children_with_response(|ui| {
                ui.column()
                    .w(360.0)
                    .rounded(10.0)
                    .border(1.0, t.border)
                    .bg(t.popover)
                    .opacity(open_t)
                    .offset(0.0, (1.0 - open_t) * 8.0)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Two workspaces whose focused agent panes both report
    /// `agent.focused`; the snapshot-global `focused_pane_id` names w2's
    /// pane while the route selects w1. `routeAgentKey` must follow the
    /// routed workspace's `deriveWorkspace().focused_pane`, and only
    /// that row may wear the selected pill.
    #[test]
    fn route_agent_key_and_selected_row_follow_the_routed_workspace() {
        let snapshot: protocol_codec::SessionSnapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w2",
            "focused_pane_id": "p2",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "label": "alpha" },
                { "workspace_id": "w2", "active_tab_id": "t2", "focused": true, "label": "beta" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1" },
                { "workspace_id": "w2", "tab_id": "t2" }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true },
                { "pane_id": "p2", "tab_id": "t2", "workspace_id": "w2", "focused": true }
            ],
            "layouts": [
                { "workspace_id": "w1", "tab_id": "t1", "focused_pane_id": "p1" },
                { "workspace_id": "w2", "tab_id": "t2", "focused_pane_id": "p2" }
            ],
            "agents": [
                { "agent": "claude", "pane_id": "p1", "workspace_id": "w1", "tab_id": "t1",
                  "agent_status": "working", "focused": true },
                { "agent": "codex", "pane_id": "p2", "workspace_id": "w2", "tab_id": "t2",
                  "agent_status": "working", "focused": true }
            ]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge
            .snapshots
            .insert(crate::bridge_host::LOCAL_MACHINE.to_string(), snapshot);
        let machines = bridge.machines.clone();
        let worktrees = WorktreeIndex::new();
        let inbox = InboxView::new();

        let model = agent_model(
            &machines,
            &bridge,
            &worktrees,
            Some((crate::bridge_host::LOCAL_MACHINE, "w1")),
            &inbox,
        );
        // The snapshot-global focus names p2 (w2); the route picks p1.
        assert_eq!(model.route_agent_key.as_deref(), Some("local:p1"));

        let stale = HashSet::new();
        let entries = collect_agent_entries(
            &machines,
            &bridge.snapshots,
            &stale,
            worktrees.index(),
        );
        assert_eq!(entries.len(), 2);
        let selected: Vec<&AgentListEntry<'_>> = entries
            .iter()
            .filter(|entry| agent_row_selected(&model, entry))
            .collect();
        assert_eq!(selected.len(), 1, "exactly one route-selected row");
        assert_eq!(selected[0].agent.pane_id.as_deref(), Some("p1"));
    }

    /// `icon:"svg"` kinds resolve their vendored monochrome mark;
    /// unknown/generic kinds keep the Bot fallback.
    #[test]
    fn svg_family_marks_cover_the_manifest_kinds() {
        for kind in [
            "agy", "amp", "cline", "copilot", "devin", "droid", "gemini", "kilo", "kimi",
            "mastracode", "omp", "qodercli", "qwen",
        ] {
            assert!(
                crate::components::agent_status::svg_mark_for_test(kind).is_some(),
                "{kind} must resolve a vendored svg mark"
            );
        }
        assert!(crate::components::agent_status::svg_mark_for_test("hermes").is_none());
        assert!(crate::components::agent_status::svg_mark_for_test("not-a-kind").is_none());
    }

    fn ws_info(id: &str, worktree: Option<protocol_codec::WorkspaceWorktreeInfo>) -> WorkspaceInfo {
        WorkspaceInfo {
            workspace_id: Some(id.to_string()),
            worktree,
            ..Default::default()
        }
    }

    fn wt_info(repo_key: &str, linked: bool) -> protocol_codec::WorkspaceWorktreeInfo {
        protocol_codec::WorkspaceWorktreeInfo {
            repo_key: Some(repo_key.to_string()),
            is_linked_worktree: Some(linked),
            ..Default::default()
        }
    }

    fn decision(
        ordered: &[&str],
        workspaces: &[WorkspaceInfo],
        drag: &str,
        target: Option<&str>,
        insert_index: usize,
    ) -> WsDrop {
        let ids: Vec<String> = ordered.iter().map(|s| s.to_string()).collect();
        let refs: Vec<&WorkspaceInfo> = workspaces.iter().collect();
        workspace_drop_decision(&ids, &refs, drag, target, insert_index)
    }

    /// Port of `workspaceDropDecision` cases (`web/src/lib/model/
    /// workspace.test.ts`, issue #1283): plain rows stay `workspace.move`,
    /// repo-keyed rows move their block via `workspace.move_block`, and
    /// linked worktrees bound both ends.
    #[test]
    fn drop_decision_plain_workspace_stays_single_move() {
        let wss = vec![ws_info("a", None), ws_info("b", None), ws_info("c", None)];
        assert_eq!(
            decision(&["a", "b", "c"], &wss, "a", Some("c"), 2),
            WsDrop::Move {
                workspace_id: "a".into(),
                insert_index: 2,
            }
        );
    }

    #[test]
    fn drop_decision_block_moves_source_first() {
        let wss = vec![
            ws_info("a", None),
            ws_info("b1", Some(wt_info("k", false))),
            ws_info("b2", Some(wt_info("k", false))),
            ws_info("c", None),
            ws_info("d", None),
        ];
        assert_eq!(
            decision(&["a", "b1", "b2", "c", "d"], &wss, "b1", Some("d"), 4),
            WsDrop::MoveBlock {
                workspace_ids: vec!["b1".into(), "b2".into()],
                before_workspace_id: Some("d".into()),
            }
        );
    }

    #[test]
    fn drop_decision_onto_block_member_is_noop() {
        let wss = vec![
            ws_info("b1", Some(wt_info("k", false))),
            ws_info("b2", Some(wt_info("k", false))),
            ws_info("c", None),
        ];
        assert_eq!(
            decision(&["b1", "b2", "c"], &wss, "b1", Some("b2"), 2),
            WsDrop::None
        );
    }

    #[test]
    fn drop_decision_past_end_omits_before_id() {
        let wss = vec![
            ws_info("a", None),
            ws_info("b1", Some(wt_info("k", false))),
            ws_info("b2", Some(wt_info("k", false))),
        ];
        assert_eq!(
            decision(&["a", "b1", "b2"], &wss, "b1", None, 3),
            WsDrop::MoveBlock {
                workspace_ids: vec!["b1".into(), "b2".into()],
                before_workspace_id: None,
            }
        );
    }

    #[test]
    fn drop_decision_linked_worktree_drag_is_noop() {
        let wss = vec![ws_info("l1", Some(wt_info("k", true))), ws_info("c", None)];
        assert_eq!(
            decision(&["l1", "c"], &wss, "l1", Some("c"), 1),
            WsDrop::None
        );
    }

    #[test]
    fn drop_decision_before_linked_worktree_is_refused() {
        let wss = vec![
            ws_info("b1", Some(wt_info("k", false))),
            ws_info("l1", Some(wt_info("other", true))),
            ws_info("c", None),
        ];
        assert_eq!(
            decision(&["b1", "l1", "c"], &wss, "b1", Some("l1"), 1),
            WsDrop::None
        );
    }
}
