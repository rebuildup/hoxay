//! Product shell composition (issue #1006, parent #940, slice D).
//!
//! Composes the app shell — sidebar (machines + workspaces), tabstrip
//! and pane grid — from live [`BridgeHost`] snapshots and [`Router`]
//! state. This is real product state, never fixture data: every row is
//! derived from the latest `session.snapshot` per machine and every
//! activation goes through the same bridge calls the Electron client
//! makes (`select_workspace`, `focus_tab`, `focus_pane`).
//!
//! Terminal pixels are not rendered yet: pane cells show identity +
//! status chrome and reserve the interior for the `TerminalAttach`
//! mount that lands with the terminal slice of #1006.

use std::cell::RefCell;
use std::rc::Rc;

use crate::lucide::Icon;
use cpui::{accesskit::Role, CursorIcon, IconName, Key, Sizing, Ui};
use protocol_codec::{AgentInfo, PaneInfo, SessionSnapshot, TabInfo, WorkspaceInfo};
use serde_json::{Number, Value};
use state_projections::notices::{AttentionTracker, NoticeStore};
use state_projections::{
    derive_workspace, next_pane_in_reading_order, pane_canvas_view, pane_title, panel_focused_pane,
    workspace_title,
};

use crate::bridge_host::{BridgeHost, WT_ID_PREFIX};
use crate::components::notice_toasts::toast_entry_for_notice;
use crate::components::overlay::{aria_row, surface as aria_surface};
use crate::components::toast::{now_ms, ToastAutoDismiss, ToastEntry, ToastManager};
use crate::inbox_view::InboxView;
use crate::mount::MountCx;
use crate::right_panel::{scope_key, RightPanelStore, RightPanelSurface};
use crate::router::{Router, ShellRoute};
use crate::surface_data::{SessionsTarget, SurfaceDataHost};
use crate::terminal_host::TerminalHost;
use crate::tokens::tokens;
use crate::worktrees::WorktreeIndex;

/// Workspace-view context shared by the shell's grid/menu/panel
/// helpers — `(machine, snapshot, workspace_id)` carried as one unit
/// so the helpers stay under the argument limit.
pub struct WorkspaceCtx<'a> {
    pub machine: &'a str,
    pub snapshot: Option<&'a SessionSnapshot>,
    pub workspace_id: Option<&'a str>,
}

/// Panel chrome parameters shared by `right_panel` and
/// `narrow_panel_sheet` — `(scope, dark, max_w)` as one unit.
pub struct PanelChrome<'a> {
    pub scope: &'a str,
    pub dark: bool,
    pub max_w: f32,
}

/// Toast-frame environment — router/current-machine for action
/// dispatch plus the persisted display inputs carried as one unit.
struct ToastFrameEnv<'a> {
    router: &'a mut Router,
    current_machine: &'a str,
    dark: bool,
    branches: &'a std::collections::HashMap<String, String>,
    position: crate::settings::NotificationPosition,
}

/* --------------------- shell region metrics (#1015) --------------------
 * `docs/design/cpui/app-shell-layout.md` §2 — the CPUI contract values,
 * mirrored from `src/AppShell.tsx`, `RightPanel.tsx` and
 * `src/index.css` (`--workspace-topbar-height: 52px`).
 */
const SIDEBAR_DEFAULT_WIDTH: f32 = 256.0; // 16rem
const SIDEBAR_MIN_WIDTH: f32 = 208.0; // 13 * 16
const MAIN_CONTENT_MIN_WIDTH: f32 = 640.0; // 40 * 16
const HEADER_HEIGHT: f32 = 52.0; // --workspace-topbar-height
/// `--workspace-titlebar-control-size` (1.75rem) — SidebarControl and
/// header icon buttons.
const TITLEBAR_CONTROL_PX: f32 = 28.0;
const CANVAS_PAD: f32 = 8.0; // canvas `p-2`
const PANEL_DEFAULT_WIDTH: f32 = 540.0;
const PANEL_MIN_WIDTH: f32 = 360.0;
const PANEL_MAX_FRACTION: f32 = 0.7;
const PANEL_SIBLING_MIN_WIDTH: f32 = 360.0;
/// `RIGHT_PANEL_NARROW_QUERY` (`(max-width: 980px)` in
/// `src/shell/panels/rightPanelStore.ts`) — below this window width the
/// docked panel is replaced by the canonical `Sheet` overlay
/// (see `narrow_panel_sheet`).
const NARROW_PANEL_QUERY: f32 = 980.0;
/// Sheet width: `w-[min(42vw,28rem)] min-w-80 max-w-[28rem]`, with
/// `max-[760px]:w-[min(88vw,24rem)] max-[760px]:min-w-0`.
const NARROW_SHEET_MOBILE_QUERY: f32 = 760.0;
const SIDEBAR_WIDTH_KEY: &str = "herdr-t3:sidebar-width";
const SIDEBAR_OPEN_KEY: &str = "herdr-t3:sidebar-open";
const PANEL_WIDTH_KEY: &str = "herdr-t3:right-panel-width";
/// CPUI-owned capture-scenario key (#1015 §2.6) — names the interaction
/// state to open once at startup; never an Electron `herdr-t3:*` key.
const CAPTURE_ACTION_KEY: &str = "hoxay-cpui:capture-action";

/// View-side shell state. Everything else is derived per frame from
/// `BridgeHost` + `Router`, so this stays small: the machine the user
/// last picked in the sidebar (the route only carries machine+workspace
/// once a workspace is selected).
pub struct ShellView {
    /// Sidebar machine pick — survives route changes that do not name a
    /// machine (e.g. `#/`). `None` = follow the route / first machine.
    picked_machine: Option<String>,
    /// Sidebar visibility — the Electron `SidebarProvider` open flag,
    /// persisted under `herdr-t3:sidebar-open`.
    sidebar_open: bool,
    /// Resizable sidebar width in logical px (`herdr-t3:sidebar-width`).
    sidebar_width: f32,
    /// Last persisted width — writes happen when the value settles
    /// (not mid-drag), mirroring the TS `onResize` → storage commit.
    sidebar_width_saved: f32,
    /// In-flight sidebar rail drag + last frame's rail hover — the
    /// canonical `SidebarRail` (`absolute` hit strip on the sidebar's
    /// right edge) reveals its 2px line on hover/drag only.
    sidebar_drag: Option<PanelDrag>,
    sidebar_rail_hover: bool,
    /// `SidebarControl` trigger asked to toggle — set by the floating
    /// button's click (which can't reach `&mut self`), drained by `ui`
    /// into `toggle_sidebar`.
    sidebar_toggle_pending: Rc<RefCell<bool>>,
    /// Effective machine resolved on the last `ui` pass — the palette
    /// reads it for workspace actions without re-deriving the route.
    machine: String,
    /// Docked right-panel state (#1006) — persisted surface store,
    /// plugin surface data host, and the component mount context the
    /// ported surface fixtures render through.
    pub panel: PanelState,
    /// Live toast pipeline (issue #954) — attention diffs → notices →
    /// toast cards with the visible-time auto-dismiss clock.
    toasts: ToastState,
    /// Workspace → git branch index (`worktrees.ts` port, issue #109) —
    /// feeds attention notice context lines today; header/goto/command
    /// surfaces read it as they port.
    worktrees: WorktreeIndex,
    /// Live canonical `WorkspaceSidebar` (issue #1015 re-acceptance) —
    /// replaces the interim Machines/Workspaces placeholder.
    sidebar_view: crate::sidebar::SidebarView,
    /// `contextCardStore.ts` port (issue #390) — per-scope open flags
    /// for the workspace `ContextCardTrigger`/card, persisted under
    /// `herdr-t3:context-card:v1`.
    context_cards: crate::context_card::ContextCardStore,
    /// Inbox organize wiring (issue #1015) — `plugin_list`/`capability`/
    /// `list` refresh chains per machine, settle/snooze/restore
    /// mutations, and the one-shot #173 legacy migration; feeds the
    /// sidebar's agent shelves and context-menu organize section.
    inbox: InboxView,
}

/// Right-panel composition state — the Electron `RightPanel` docked
/// column driven by `RightPanelStore` (persisted per scope) plus the
/// `SurfaceDataHost` that feeds each surface's ported component real
/// plugin/rpc data.
pub struct PanelState {
    pub store: RightPanelStore,
    pub data: SurfaceDataHost,
    /// Mount context for surface components — rebuilt only when the
    /// theme flips so per-component input state survives frames.
    cx: MountCx,
    cx_dark: bool,
    started: std::time::Instant,
    /// Docked panel width (`herdr-t3:right-panel-width`) + last
    /// persisted value; `panel_drag` tracks an in-flight edge drag.
    panel_width: f32,
    panel_width_saved: f32,
    panel_drag: Option<PanelDrag>,
    /// Tab-strip scroll tracking (issue #417 parity — canonical
    /// `tabScrollState`): last frame's chip rects by surface id, the
    /// pending scroll-into-view target, and the previous active id +
    /// overflow edge that drive the reveal effect.
    panel_tab_rects: std::collections::HashMap<String, cpui::Rect>,
    panel_scroll_reveal: Option<String>,
    panel_last_active: Option<String>,
    panel_had_overflow: bool,
    /// Last frame's hovered chip surface id — canonical `group-hover`
    /// × reveal on inactive panel tabs (`opacity-0
    /// group-hover:opacity-100`); one-frame lag, same as
    /// `MountCx::tab_hover`.
    panel_chip_hover: Option<String>,
    /// Last frame's hovered/focused state for the panel edge handle —
    /// the canonical `group-hover`/`group-focus-visible` reveals have
    /// the same one-frame lag.
    panel_handle_hover: bool,
    panel_handle_focus: bool,

    /// In-flight chip drag-reorder (canonical HTML5 drag): press
    /// origin + surface id; `active` once the pointer passes the 4px
    /// threshold, `drop` is the live insert index.
    panel_chip_drag: Option<PanelChipDrag>,
}

/// In-flight right-panel chip drag: surface id + press origin,
/// activation threshold, and the live drop-insert index.
struct PanelChipDrag {
    id: String,
    start_x: f32,
    active: bool,
    drop: Option<usize>,
}

/// In-flight right-panel edge drag: pointer origin + width at grab.
struct PanelDrag {
    start_x: f32,
    start_width: f32,
}

impl PanelState {
    fn new() -> Self {
        Self::with_storage(crate::local_storage::LocalStorage::load())
    }

    fn with_storage(storage: crate::local_storage::LocalStorage) -> Self {
        let mut store = RightPanelStore::load(storage);
        let storage = store.storage_mut();
        let panel_width = storage
            .get_json(PANEL_WIDTH_KEY)
            .and_then(|v| v.as_f64())
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
            .map(|v| v.max(PANEL_MIN_WIDTH))
            .unwrap_or(PANEL_DEFAULT_WIDTH);
        let mut panel = PanelState {
            store,
            data: SurfaceDataHost::new(),
            cx: MountCx::new(tokens(true), true),
            cx_dark: true,
            started: std::time::Instant::now(),
            panel_width,
            panel_width_saved: panel_width,
            panel_drag: None,
            panel_tab_rects: std::collections::HashMap::new(),
            panel_scroll_reveal: None,
            panel_last_active: None,
            panel_had_overflow: false,
            panel_chip_hover: None,
            panel_handle_hover: false,
            panel_handle_focus: false,
            panel_chip_drag: None,
        };
        // §2.6 capture hook — `hoxay-cpui:capture-action` names an
        // interaction state the matrix legs photograph (menus/dialogs
        // a settled-state capture cannot reach). CPUI-owned key; the
        // Electron leg drives the same state with real DOM clicks.
        panel.cx.capture_action = Rc::new(RefCell::new(
            panel
                .store
                .storage()
                .get_json(CAPTURE_ACTION_KEY)
                .and_then(|v| v.as_str().map(str::to_string)),
        ));
        panel
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn ensure_cx(&mut self, dark: bool) {
        if dark != self.cx_dark {
            let capture_action = self.cx.capture_action.clone();
            self.cx = MountCx::new(tokens(dark), dark);
            self.cx.capture_action = capture_action;
            self.cx_dark = dark;
        }
    }

    /// Persist the settled panel width — drag release / keyboard step
    /// commit point, mirroring `RightPanel`'s pointer-up write.
    fn settle_width(&mut self) {
        if self.panel_width == self.panel_width_saved {
            return;
        }
        self.store
            .storage_mut()
            .set_json(PANEL_WIDTH_KEY, serde_json::json!(self.panel_width));
        self.panel_width_saved = self.panel_width;
    }
}

/* ------------------------------ live toasts (#954) -------------------- */

/// Live toast pipeline — the CPUI composition of the web's
/// `AttentionTracker` + `notices` store + `toastManager` +
/// `ToastVisibleAutoDismiss` + `NoticeToasts` mount. Snapshots diff
/// into attention drafts once per delivered batch (`snapshot_seq`
/// edge), drafts become `notice-{seq}` toasts, the auto-dismiss clock
/// owns the 10s visible-time budget, and card/orb/action clicks come
/// back through the mount's `events`.
struct ToastState {
    tracker: AttentionTracker,
    store: NoticeStore,
    manager: ToastManager,
    clock: ToastAutoDismiss,
    /// Toast-scoped mount context — hover/ending state and click
    /// events persist here across frames (rebuilt on theme flip).
    cx: MountCx,
    cx_dark: bool,
    /// `bridge.snapshot_seq()` already drained into `observe`.
    last_seq: u64,
    /// Toast ids in their exit transition → dismiss timestamp. The
    /// entry stays in `manager` (and renders faded) until
    /// `TOAST_EXIT_MS` elapses, then unmounts — Base UI's
    /// mounted-during-`data-ending-style` semantics (issue #954).
    /// Lives here rather than `cx` so a theme-flip `ensure_cx` rebuild
    /// cannot orphan a half-exited toast.
    exit_started: std::collections::HashMap<String, std::time::Instant>,
}

impl ToastState {
    fn new() -> Self {
        ToastState {
            tracker: AttentionTracker::default(),
            store: NoticeStore::default(),
            // The web `Toast.Provider` passes `limit={toasts.length}` —
            // effectively uncapped; `MAX_NOTICES` (5) is the real bound
            // the semantic store already enforces.
            manager: ToastManager::new(state_projections::notices::MAX_NOTICES),
            clock: ToastAutoDismiss::default(),
            cx: MountCx::new(tokens(true), true),
            cx_dark: true,
            last_seq: 0,
            exit_started: std::collections::HashMap::new(),
        }
    }

    fn ensure_cx(&mut self, dark: bool) {
        if dark != self.cx_dark {
            self.cx = MountCx::new(tokens(dark), dark);
            self.cx_dark = dark;
        }
    }

    /// Ad-hoc notice → `pushNotice` parity for non-attention sources
    /// (inbox mutation/migration failures, automations mutation and
    /// reconcile outcomes, #1015) — pushes a `notice-{seq}` toast
    /// exactly like an attention draft.
    fn push_notice(
        &mut self,
        kind: state_projections::notices::NoticeKind,
        title: &str,
        body: Option<String>,
    ) {
        let draft = state_projections::notices::NoticeDraft {
            kind,
            status: None,
            agent: None,
            title: title.to_string(),
            body,
            context: None,
            action: None,
        };
        let id = self.store.push(draft);
        if let Some(notice) = self.store.notices().iter().find(|n| n.id == id) {
            let entry = toast_entry_for_notice(notice, now_ms());
            self.manager.add(entry);
        }
    }

    fn push_error(&mut self, title: &str, body: Option<String>) {
        self.push_notice(state_projections::notices::NoticeKind::Error, title, body);
    }

    /// `observeSnapshotAttention` per machine on each snapshot batch —
    /// drafts push through the `pushNotice` mapping into the queue.
    /// `branches` is the worktree index (`"{machine}\n{ws}"` → branch);
    /// entries absent while `worktree.list` is in flight simply omit
    /// the branch context segment, like the TS unresolved state.
    fn observe(
        &mut self,
        bridge: &BridgeHost,
        branches: &std::collections::HashMap<String, String>,
    ) {
        let seq = bridge.snapshot_seq();
        if seq == self.last_seq {
            return;
        }
        self.last_seq = seq;
        for (machine, snapshot) in &bridge.snapshots {
            let label = bridge
                .machines
                .iter()
                .find(|m| m.id.as_deref() == Some(machine.as_str()))
                .and_then(|m| m.label.clone());
            let drafts = self
                .tracker
                .observe(machine, snapshot, branches, label.as_deref());
            for draft in drafts {
                let id = self.store.push(draft);
                if let Some(notice) = self.store.notices().iter().find(|n| n.id == id) {
                    let entry = toast_entry_for_notice(notice, now_ms());
                    self.manager.add(entry);
                }
            }
        }
    }

    /// One frame's toast pass: observe new snapshots, run the
    /// auto-dismiss clock, render the stack, then apply hover and
    /// drain click events. Called at the end of [`ShellView::ui`] so
    /// toasts overlay every route (the web mounts `NoticeToasts` at
    /// app level).
    fn frame(&mut self, ui: &mut Ui<'_>, bridge: &BridgeHost, env: ToastFrameEnv<'_>) {
        let ToastFrameEnv {
            router,
            current_machine,
            dark,
            branches,
            position,
        } = env;
        self.ensure_cx(dark);
        self.observe(bridge, branches);

        let window_active = ui.window_active();
        let expired = self.clock.tick(
            self.manager.toasts(),
            now_ms(),
            window_active,
            &self.cx.hovered_toasts,
        );
        for id in expired {
            self.close_toast(&id);
        }

        // Exit transitions: ids whose `TOAST_EXIT_MS` window elapsed
        // unmount now; survivors mirror into `cx` so the shared
        // renderer flags `transition_ending` and fades them.
        let now = std::time::Instant::now();
        let finished: Vec<String> = self
            .exit_started
            .iter()
            .filter(|(_, started)| {
                now.duration_since(**started).as_secs_f32() * 1000.0
                    >= crate::components::toast::TOAST_EXIT_MS
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in finished {
            self.exit_started.remove(&id);
            self.cx.ending_toasts.remove(&id);
            self.cx.ending_started.remove(&id);
            self.manager.close(&id);
        }
        for (id, started) in &self.exit_started {
            self.cx.ending_toasts.insert(id.clone());
            self.cx.ending_started.insert(id.clone(), *started);
        }

        let entries: Vec<ToastEntry> = self.manager.toasts().to_vec();
        // Live toasts animate (progress fill, exit fade) off
        // `ui.elapsed()` — with the idle tick at heartbeat cadence
        // (issue #1171) nothing else guarantees frames while a toast
        // is mounted, so request repaints for the animation window.
        if !entries.is_empty() || !self.exit_started.is_empty() {
            crate::components::ambient_repaint(ui);
        }
        if entries.is_empty() {
            self.cx.hovered_toasts.clear();
            return;
        }
        let rects = crate::components::toast::render_toast_entries(
            ui,
            entries,
            position.as_str(),
            &mut self.cx,
        );

        // `hoveredToasts` — pointer over the frontmost containing card.
        // The orb sits a few px outside the card rect; hovering it does
        // not pause, matching the Web leg where the orb is a sibling of
        // the toast element rather than part of it.
        let pointer = ui.pointer();
        self.cx.hovered_toasts = rects
            .iter()
            .find(|(_, r)| {
                pointer.is_some_and(|(px, py)| {
                    px >= r.x && px < r.x + r.w && py >= r.y && py < r.y + r.h
                })
            })
            .map(|(id, _)| id.clone())
            .into_iter()
            .collect();

        let events = std::mem::take(&mut self.cx.events);
        for event in events {
            if let Some(id) = event.strip_prefix("click:Dismiss notification:") {
                self.close_toast(id);
            } else if let Some(id) = event.strip_prefix("click:toast-action:") {
                // A toast already exiting ignores further activation —
                // Base UI's ending toast takes no new actions.
                if !self.exit_started.contains_key(id) {
                    self.run_toast_action(id, bridge, router, current_machine);
                    self.close_toast(id);
                }
            }
        }
    }

    /// `dismissNotice` + exit bookkeeping — removes the semantic
    /// notice and the dismiss-clock state, then marks the toast
    /// `ending`. The manager entry stays mounted for `TOAST_EXIT_MS`
    /// (fading via `cx.ending_started`) before `frame` unmounts it;
    /// repeat dismissals during the window are no-ops.
    fn close_toast(&mut self, toast_id: &str) {
        if self.exit_started.contains_key(toast_id) {
            return;
        }
        if let Some(seq) = toast_id
            .strip_prefix("notice-")
            .and_then(|s| s.parse::<u64>().ok())
        {
            self.store.dismiss(seq);
        }
        self.clock.remove(toast_id);
        self.exit_started
            .insert(toast_id.to_string(), std::time::Instant::now());
    }

    /// `actionProps.onClick`: `action.run()` (`focusAgent` — select the
    /// workspace, then `pane.focus`) followed by `dismissNotice`.
    fn run_toast_action(
        &mut self,
        toast_id: &str,
        bridge: &BridgeHost,
        router: &mut Router,
        current_machine: &str,
    ) {
        let Some(seq) = toast_id
            .strip_prefix("notice-")
            .and_then(|s| s.parse::<u64>().ok())
        else {
            return;
        };
        let Some(action) = self
            .store
            .notices()
            .iter()
            .find(|n| n.id == seq)
            .and_then(|n| n.action.clone())
        else {
            return;
        };
        if let Some(workspace_id) = &action.workspace_id {
            bridge.select_workspace(&action.machine, workspace_id, current_machine);
            router.navigate(&Router::workspace_hash(&action.machine, workspace_id));
        }
        if let Some(pane_id) = &action.pane_id {
            bridge.focus_pane(&action.machine, pane_id);
        }
    }
}

/// `useNotificationPosition` — the persisted notifications position,
/// defaulting like `parseNotificationsSettings` when the key is absent
/// or malformed (issue #954).
fn toast_position(
    storage: &crate::local_storage::LocalStorage,
) -> crate::settings::NotificationPosition {
    storage
        .get_json(crate::settings::NOTIFICATIONS_KEY)
        .and_then(|v| v.as_object().cloned())
        .map(|m| crate::settings::parse_notifications_settings(&m).position)
        .unwrap_or(crate::settings::NOTIFICATIONS_DEFAULTS.position)
}

impl ShellView {
    pub fn new() -> Self {
        Self::build(
            PanelState::new(),
            crate::local_storage::LocalStorage::load(),
        )
    }

    /// Test constructor — every persisted store is in-memory so
    /// parallel test rigs never share
    /// `<config>/hoxay-cpui-ui-state.json` (same isolation contract as
    /// `BridgeHost::isolated_for_test`).
    pub fn new_for_test() -> Self {
        Self::build(
            PanelState::with_storage(crate::local_storage::LocalStorage::in_memory()),
            crate::local_storage::LocalStorage::in_memory(),
        )
    }

    fn build(mut panel: PanelState, cards_storage: crate::local_storage::LocalStorage) -> Self {
        let storage = panel.store.storage_mut();
        let sidebar_open = storage
            .get_json(SIDEBAR_OPEN_KEY)
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let sidebar_width = storage
            .get_json(SIDEBAR_WIDTH_KEY)
            .and_then(|v| v.as_f64())
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
            .map(|v| v.max(SIDEBAR_MIN_WIDTH))
            .unwrap_or(SIDEBAR_DEFAULT_WIDTH);
        let sidebar_view = crate::sidebar::SidebarView::new(panel.store.storage());
        Self {
            picked_machine: None,
            sidebar_open,
            sidebar_width,
            sidebar_width_saved: sidebar_width,
            sidebar_drag: None,
            sidebar_rail_hover: false,
            sidebar_toggle_pending: Rc::new(RefCell::new(false)),
            machine: "local".into(),
            panel,
            toasts: ToastState::new(),
            worktrees: WorktreeIndex::new(),
            sidebar_view,
            context_cards: crate::context_card::ContextCardStore::load(cards_storage),
            inbox: InboxView::new(),
        }
    }

    /// ⌘B chord — toggles the sidebar column (and its divider),
    /// persisted like the Electron `SidebarProvider` open flag.
    pub fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
        self.panel
            .store
            .storage_mut()
            .set_json(SIDEBAR_OPEN_KEY, serde_json::Value::Bool(self.sidebar_open));
    }

    /// Persist the settled sidebar width — called when no pointer
    /// button is held so drags write once on release (TS `onResize`
    /// commits on pointer-up).
    fn settle_sidebar_width(&mut self) {
        if self.sidebar_width == self.sidebar_width_saved {
            return;
        }
        self.panel
            .store
            .storage_mut()
            .set_json(SIDEBAR_WIDTH_KEY, serde_json::json!(self.sidebar_width));
        self.sidebar_width_saved = self.sidebar_width;
    }

    /// Effective machine from the last render — `"local"` until the
    /// first `ui` pass resolves the registry.
    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// `(machine, pane_id)` for the focused pane — the
    /// `pane.focus_direction` chord target. `None` until a snapshot
    /// reports `focused_pane_id` (the Electron handler also returns
    /// early without one, letting the keys pass through).
    pub fn focused_pane(&self, bridge: &BridgeHost) -> Option<(String, String)> {
        let snapshot = bridge.snapshots.get(&self.machine)?;
        let pane_id = snapshot.focused_pane_id.clone()?;
        Some((self.machine.clone(), pane_id))
    }

    /// Render the whole shell below the topbar.
    pub fn ui(
        &mut self,
        ui: &mut Ui<'_>,
        bridge: &mut BridgeHost,
        router: &mut Router,
        host: &mut TerminalHost,
    ) {
        let (route_machine, route_workspace, is_settings) = match router.route() {
            ShellRoute::Workspace {
                machine,
                workspace_id,
            } => (machine.clone(), workspace_id.clone(), false),
            ShellRoute::Settings { .. } => (None, None, true),
        };
        let route = ShellRoute::Workspace {
            machine: route_machine,
            workspace_id: None,
        };
        let machine = self.effective_machine(bridge, &route).to_string();
        self.machine = machine.clone();
        // ⌘B / Ctrl+B chord — `SidebarControl`'s shortcut (canonical
        // `useSidebar` keydown). `Shortcut::command` maps to Cmd on
        // macOS / Ctrl elsewhere; gated on no dialog/menu holding focus
        // so typing in a rename/message input doesn't toggle.
        {
            let dialog_open = bridge.rename.borrow().is_some()
                || bridge.message.borrow().is_some()
                || bridge.copy_pane.borrow().is_some()
                || bridge.copy_session.borrow().is_some()
                || self.panel.cx.pane_menu.borrow().is_some()
                || self.panel.cx.tab_menu.is_some()
                || self.panel.cx.panel_add_menu.borrow().is_some();
            if ui.shortcut_pressed(cpui::Shortcut::command('b')) && !dialog_open {
                *self.sidebar_toggle_pending.borrow_mut() = true;
            }
        }
        // Surface data pump — rpc_result correlation advances each
        // open surface's store before render reads it. Unclaimed
        // frames split by owner prefix: `wt-` feeds the worktree
        // branch index, the rest (`lnk-` pane links) route through to
        // the terminal host's `frame` pass below.
        let mut passthrough = Vec::new();
        let now = self.panel.now_ms();
        self.panel.data.poll(bridge, &mut passthrough, now);
        // Inbox organize chains claim their `inb-` rpc_results out of
        // the same passthrough, then lifecycle/refresh kickoff runs —
        // `initInbox` parity (issue #1015).
        self.inbox.poll_results(&mut passthrough, bridge);
        self.inbox.sync(bridge, now);
        // `initSessions` lifecycle — machine-list prune + online
        // transitions (sessions.ts), once per frame beside the pump.
        self.panel.data.sessions_sync_machines(bridge, now);
        // `initMcp` lifecycle — prune departed machines, refresh on
        // online transitions / first sight (mcp.ts).
        self.panel.data.mcp_sync_machines(bridge, now);
        // `initUsage` lifecycle — same shape (usage.ts, #417).
        self.panel.data.usage_sync_machines(bridge, now);
        // `initAutomations` lifecycle — same shape (automations.ts, #362).
        self.panel.data.automations_sync_machines(bridge, now);
        // `initConversations` lifecycle — same shape (conversations.ts, #422).
        self.panel.data.conversations_sync_machines(bridge, now);
        // `initSecrets` lifecycle — machine transitions plus the
        // 800 ms post-snapshot revalidation debounce (secrets.ts, #939).
        self.panel.data.secrets_sync_machines(bridge, now);
        let (wt_results, rest): (Vec<_>, Vec<_>) = passthrough
            .into_iter()
            .partition(|f| f.id.starts_with(WT_ID_PREFIX));
        // `cpc-` frames belong to the PaneCopyDialog load; the rest
        // (`lnk-` pane links, `ui-` fire-and-forget) route to the
        // terminal host's `frame` pass below.
        let (cpc_results, link_results): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|f| f.id.starts_with(crate::pane_copy::CPC_ID_PREFIX));
        for frame in cpc_results {
            let mut guard = bridge.copy_session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                crate::pane_copy::handle_frame(session, &frame, bridge);
            }
        }
        self.worktrees.handle_results(&wt_results);
        self.worktrees.sync(bridge, &bridge.snapshots);
        let snapshot = bridge.snapshots.get(&machine);
        let focused_workspace = snapshot
            .and_then(|s| s.focused_workspace_id.clone())
            .unwrap_or_default();
        let scope = scope_key(&machine, &focused_workspace);
        // `WorktreesSurface` unmount parity — the surface (and its
        // `useState`, incl. the create-form fields in `cx.worktrees`)
        // exists only while the right panel is open on this scope; a
        // close or scope switch drops the host state. `right_panel`
        // can't own this: it isn't called while closed.
        let live_scope = if self.panel.store.get(&scope).is_open {
            scope.as_str()
        } else {
            ""
        };
        self.panel.data.worktrees_retain_scope(live_scope);
        self.panel.cx.worktrees.retain(|k, _| k == live_scope);
        // #990 live-device proof hooks — both env-gated and inert in
        // normal runs. `HOXAY_CPUI_OPEN_SURFACE=sessions` docks the
        // sessions surface for the focused scope; `HOXAY_CPUI_
        // SESSIONS_DRIVE` then scripts expand→dialog→submit through
        // the same `click:*` drain real input takes.
        if std::env::var("HOXAY_CPUI_OPEN_SURFACE").as_deref() == Ok("sessions") {
            let has_sessions = self
                .panel
                .store
                .get(&scope)
                .surfaces
                .iter()
                .any(|s| s.kind() == "sessions");
            if !has_sessions {
                self.panel.store.open_surface(
                    &scope,
                    crate::right_panel::RightPanelSurface::Sessions {
                        id: "sessions".to_string(),
                    },
                );
            }
        }
        self.panel
            .data
            .sessions_drive_tick(bridge, &machine, &scope, &mut self.panel.cx.events);
        // The drive ticks inside `ui()`, which only runs on painted
        // frames — an occluded/headless window stops invalidating and
        // the drive would stall forever. `request_repaint` keeps
        // `view.animating` latched so the frame clock keeps ticking
        // (env-gated; inert in normal runs).
        if std::env::var("HOXAY_CPUI_SESSIONS_DRIVE").is_ok() {
            ui.request_repaint();
        }
        let dark = ui.theme().is_dark();

        // Region metrics for the pane-area pixel math (#1015 contract
        // §4): the engine has no percent-offset, so herdr's 0..1 frame
        // fractions resolve against the canvas size derived from the
        // window and the contract chrome widths — re-evaluated per
        // frame, so resizes propagate with no stored state.
        let (win_w, win_h) = ui.window_size();
        let panel_open = {
            let state = self.panel.store.get(&scope);
            // Canonical: the panel renders whenever `isOpen` — zero
            // surfaces shows the "Open a surface" launcher, not nothing.
            state.is_open
        };
        // Canonical `SidebarRail` is `absolute` — zero layout width —
        // so the content column starts at the clamped sidebar width
        // itself (the `border-r` lives inside the border-box width).
        let sidebar_max_w = (win_w - MAIN_CONTENT_MIN_WIDTH).max(SIDEBAR_MIN_WIDTH);
        let sidebar_shown = if self.sidebar_open {
            self.sidebar_width.clamp(SIDEBAR_MIN_WIDTH, sidebar_max_w)
        } else {
            0.0
        };
        let sidebar_block = sidebar_shown;
        // Panel cap: `min(0.7 * window, row - 360)` floored, ≥ 360 —
        // `panelMaxWidth` in RightPanel.tsx. Canonical clamps the
        // *rendered* width every frame (`clampedWidth`) while the stored
        // width stays untouched, so a shrunken window re-clamps and a
        // regrown one restores — mirror that here.
        let row_w = win_w - sidebar_block;
        let panel_max_w = ((win_w * PANEL_MAX_FRACTION).floor())
            .min((row_w - PANEL_SIBLING_MIN_WIDTH).floor())
            .max(PANEL_MIN_WIDTH);
        let panel_render_w = self.panel.panel_width.clamp(PANEL_MIN_WIDTH, panel_max_w);
        // The resize handle overlays the panel's left edge (canonical
        // `absolute` strip) — it adds no layout width, so the block is
        // just the clamped panel width.
        // Canonical: at or below `RIGHT_PANEL_NARROW_QUERY` the panel
        // leaves layout flow entirely — `RightPanel` renders a `Sheet`
        // overlay instead of the docked column, so no block width.
        let narrow_panel = win_w <= NARROW_PANEL_QUERY;
        let panel_block = if panel_open && !narrow_panel {
            panel_render_w
        } else {
            0.0
        };
        let content_w = (win_w - sidebar_block - panel_block).max(0.0);
        // Content column = 52px header + canvas; the canvas pads 8px,
        // so the frame area is what remains.
        let frame_area_w = (content_w - 2.0 * CANVAS_PAD).max(0.0);
        let frame_area_h = (win_h - HEADER_HEIGHT - 2.0 * CANVAS_PAD).max(0.0);

        // Overlay ownership snapshot (issue #1181): whether a menu,
        // dialog or sheet already owned the pointer when this frame
        // began — taken before the body render below mutates the
        // transient menu/dialog state. The terminal host suppresses
        // presses/keys on this signal while still delivering release
        // edges, so an overlay that *opens* during this pass (e.g. the
        // pane context menu on a right-press) does not swallow the
        // gesture that opened it.
        let overlay_open_at_start = host.ctx_menu.borrow().is_some()
            || bridge.rename.borrow().is_some()
            || bridge.message.borrow().is_some()
            || bridge.tab_rename.borrow().is_some()
            || bridge.copy_session.borrow().is_some()
            || self.panel.cx.pane_menu.borrow().is_some()
            || self.panel.cx.tab_menu.is_some()
            || self.panel.cx.panel_add_menu.borrow().is_some()
            || (panel_open && narrow_panel);
        let ShellView {
            sidebar_open,
            sidebar_width,
            sidebar_drag,
            sidebar_rail_hover,
            panel,
            inbox,
            context_cards,
            ..
        } = self;
        // Route-selected `(machine, workspace)` for sidebar row/shelf
        // active state. Canonical `WorkspaceSidebar` reads the same
        // `deriveWorkspace` fallback the header/canvas use, so the
        // default `#/` route still highlights herdr's focused workspace.
        let active_workspace = derive_workspace(snapshot, route_workspace.as_deref())
            .workspace
            .and_then(|ws| ws.workspace_id.as_deref());
        let active_route = active_workspace.map(|ws| (machine.as_str(), ws));
        ui.row().w_fill().h_fill().children(|ui| {
            if *sidebar_open {
                // Settings → General "Confirm before closing workspace"
                // (issue #85): gates the workspace context-menu Close item.
                let confirm_close_ws = panel
                    .store
                    .storage()
                    .get_json(crate::settings::GENERAL_KEY)
                    .and_then(|v| v.as_object().cloned())
                    .map(|m| crate::settings::parse_general_settings(&m).confirm_close_workspace)
                    .unwrap_or(false);
                // Canonical `Sidebar`: `w-(--sidebar-width)` border-box
                // (the `border-r` is inside) + `SidebarRail` — an
                // `absolute` 16px hit strip centered on the right edge
                // with a hover-only 2px line. The rail takes no layout
                // width, so the content column starts at `sidebar_shown`.
                ui.column()
                    .w(sidebar_shown)
                    .h_fill()
                    .overflow_hidden()
                    .children(|ui| {
                        self.sidebar_view.render(
                            ui,
                            bridge,
                            router,
                            &machine,
                            active_route,
                            &self.worktrees,
                            inbox,
                            confirm_close_ws,
                        );
                    });
                sidebar_resize_rail(
                    ui,
                    sidebar_width,
                    sidebar_drag,
                    sidebar_rail_hover,
                    sidebar_shown,
                    sidebar_max_w,
                    win_h,
                );
                content_region(
                    ui,
                    bridge,
                    host,
                    panel,
                    &machine,
                    snapshot,
                    &scope,
                    route_workspace.as_deref(),
                    is_settings,
                    dark,
                    panel_max_w,
                    row_w,
                    narrow_panel,
                    frame_area_w,
                    frame_area_h,
                    router,
                    &self.worktrees,
                    context_cards,
                );
            } else {
                content_region(
                    ui,
                    bridge,
                    host,
                    panel,
                    &machine,
                    snapshot,
                    &scope,
                    route_workspace.as_deref(),
                    is_settings,
                    dark,
                    panel_max_w,
                    row_w,
                    narrow_panel,
                    frame_area_w,
                    frame_area_h,
                    router,
                    &self.worktrees,
                    context_cards,
                );
            }
        });
        // Agent-row organize mutations — the context-menu item closures
        // queue `InboxAction`s (they can't hold `&mut`); drained here
        // into `inboxOrganize` (`plugin_call` + refresh, #1015).
        for action in self.sidebar_view.take_inbox_actions() {
            inbox.organize(
                bridge,
                &action.machine,
                &action.pane_id,
                &action.action,
                action.snooze_spec.as_deref(),
            );
        }
        // `⋯` pane-actions dropdown — anchored below the trigger's rect
        // (`align="end"`). Reads the transient `MountCx::pane_menu` the
        // trigger set on click. Rendered before the `self.panel`/`bridge`
        // mutable uses below so the `panel`/`snapshot` borrows stay
        // sequential (NLL).
        let pane_menu_anchor = *panel.cx.pane_menu.borrow();
        if let Some(anchor) = pane_menu_anchor {
            pane_actions_menu(
                ui,
                bridge,
                &machine,
                snapshot,
                route_workspace.as_deref(),
                anchor,
                &mut panel.cx,
            );
        }
        // Tab context menu — same transient-state channel, anchored at
        // the right-clicked pill.
        if let Some((anchor, tab_id)) = panel.cx.tab_menu.clone() {
            tab_context_menu(
                ui,
                bridge,
                WorkspaceCtx {
                    machine: &machine,
                    snapshot,
                    workspace_id: route_workspace.as_deref(),
                },
                anchor,
                &tab_id,
                &mut panel.cx,
            );
        }
        // Right-panel "+" add-surface menu — anchored below the trigger
        // inside the panel tab bar.
        let panel_add_anchor = *panel.cx.panel_add_menu.borrow();
        if let Some(anchor) = panel_add_anchor {
            // Canonical `RightPanel` `focusedPane`: layout-focused pane
            // across all snapshot panes, then the view model — no
            // `snapshot.focused_pane_id` fallback.
            let focused = panel_focused_pane(snapshot, route_workspace.as_deref())
                .and_then(|p| p.pane_id.clone());
            panel_add_menu(ui, panel, &scope, focused.as_deref(), anchor);
        }
        // Pending surface opens recorded by menu items (⋯ surface list,
        // Details…, pane context menu) drain into the scope's store —
        // the menus render without `&mut` store access.
        let pending_surface = bridge.open_surface.borrow_mut().take();
        if let Some(surface) = pending_surface {
            panel.store.open_surface(&scope, surface);
        }
        // Pane context menu — `TerminalHost::ctx_menu` set by a cell's
        // secondary click; drained with the Focus item's activate. The
        // `RefCell` borrows are taken into locals first so `host`'s
        // mutable borrow stays sequential for `host.activate` below.
        let ctx_menu_state = host.ctx_menu.borrow().clone();
        if let Some((anchor, pane_id)) = ctx_menu_state {
            pane_context_menu(
                ui,
                bridge,
                WorkspaceCtx {
                    machine: &machine,
                    snapshot,
                    workspace_id: route_workspace.as_deref(),
                },
                anchor,
                &pane_id,
                host.ctx_menu.clone(),
                host.pending_activate.clone(),
            );
        }
        let pending_act = host.pending_activate.borrow_mut().take();
        if let Some((pm, pid)) = pending_act {
            host.activate(bridge, &pm, &pid);
        }
        // Rename dialog — `RenameDialog` port; `bridge.rename` set by a
        // menu's Rename… item, cleared on submit/cancel.
        let rename_target = bridge.rename.borrow().clone();
        if let Some((kind, id, label, machine)) = rename_target {
            rename_dialog(ui, bridge, &kind, &id, &label, &machine);
        }
        // Pane-message dialog — `PaneMessageDialog` port; `bridge.message`
        // set by the ⋯ menu's Prompt agent…/Send text to pane… item.
        let message_target = bridge.message.borrow().clone();
        if let Some((pane_id, is_agent, agent, machine)) = message_target {
            pane_message_dialog(ui, bridge, &pane_id, is_agent, &agent, &machine);
        }
        // PaneCopyDialog — `bridge.copy_pane` request (context-menu
        // "Copy output…") drains into a live session: bounded transcript
        // paging + scrollback capture + deferred agent.read, advanced
        // by the `cpc-` passthrough frames above.
        let copy_target = bridge.copy_pane.borrow_mut().take();
        if let Some((cm, pid)) = copy_target {
            let is_agent = snapshot
                .and_then(|s| s.panes.as_ref())
                .and_then(|panes| {
                    panes
                        .iter()
                        .find(|p| p.pane_id.as_deref() == Some(pid.as_str()))
                })
                .and_then(|p| p.agent.clone())
                .map(|a| !a.is_empty())
                .unwrap_or(false);
            let (start, end) = crate::pane_copy::patterns_from_storage(panel.store.storage());
            let session = crate::pane_copy::open(bridge, host, &cm, &pid, is_agent, start, end);
            *bridge.copy_session.borrow_mut() = Some(session);
        }
        // `persistPatterns` — pattern edits write through once per
        // change, like the TS `setTerminalSettings` on every keystroke.
        {
            let mut guard = bridge.copy_session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                crate::pane_copy::persist_patterns(panel.store.storage_mut(), &mut session.dialog);
            }
        }
        if bridge.copy_session.borrow().is_some() {
            crate::pane_copy::render_overlay(ui, &bridge.copy_session);
        }
        // `SidebarControl` — floating ghost trigger at
        // `left: --workspace-controls-left; top: --workspace-controls-top`
        // inside a `--workspace-topbar-height` row (`items-center`),
        // `ml-px`. The icon mirrors `SidebarTrigger`: `PanelLeftClose`
        // while open, `PanelLeft` while closed. Rendered as an overlay
        // so it floats over sidebar/content; chrome geometry stays the
        // recorded macOS approximation until WindowChrome is wired.
        {
            let pending = self.sidebar_toggle_pending.clone();
            let sidebar_open = self.sidebar_open;
            let hover_bg = ui.theme().muted;
            let icon_fg = ui.theme().muted_foreground;
            // controls-left ≈ traffic-light inset (90) on macOS,
            // safe-area+12 elsewhere; +1 for `ml-px`. y centers the
            // 28px control in the 52px topbar row.
            let controls_left = if cfg!(target_os = "macos") {
                90.0
            } else {
                12.0
            };
            let trigger_x = controls_left + 1.0;
            let trigger_y = (HEADER_HEIGHT - TITLEBAR_CONTROL_PX) / 2.0;
            ui.overlay(cpui::Place::At(trigger_x, trigger_y))
                .children(|ui| {
                    let (_, r) = aria_row(ui, Role::Button, "Toggle sidebar")
                        .w(TITLEBAR_CONTROL_PX)
                        .h(TITLEBAR_CONTROL_PX)
                        .items_center()
                        .justify_center()
                        .rounded(6.0)
                        .hover(move |s| s.bg(hover_bg))
                        .children_with_response(|ui| {
                            let name = if sidebar_open {
                                Icon::PanelLeftClose
                            } else {
                                Icon::PanelLeft
                            };
                            icon(ui, name, 16.0, icon_fg);
                        });
                    if r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        *pending.borrow_mut() = true;
                    }
                    // Canonical `TooltipPopup side="bottom"` —
                    // engine-native tooltip (rest delay + warm re-show).
                    ui.tooltip(&r, "Toggle main sidebar (⌘B)");
                });
        }
        // Drain the SidebarControl toggle request into `toggle_sidebar`.
        if *self.sidebar_toggle_pending.borrow() {
            *self.sidebar_toggle_pending.borrow_mut() = false;
            self.toggle_sidebar();
        }
        // Sidebar shelf-expansion writes persist through the single
        // storage owner (`LocalStorage` rewrites the whole document).
        for (key, expanded) in self.sidebar_view.take_shelf_writes() {
            self.panel.store.storage_mut().set_json(
                &format!("herdr-t3:sidebar:agents:{key}"),
                serde_json::Value::Bool(expanded),
            );
        }
        // Width writes settle once the pointer is released (or after a
        // keyboard step) — the TS `onResize` commit point.
        if !ui.input().down {
            self.settle_sidebar_width();
        }
        // Per-frame terminal pass: inbound feed, subscribe lifecycle,
        // pointer/key routing, pump, link-result correlation — after
        // every mount_element ran so the visible set is fresh. The
        // persisted appearance mode feeds the host's Ghostty sync
        // (issue #1097) — read through the shared `LocalStorage` each
        // frame so a settings write applies live, like `toast_position`.
        host.set_appearance_mode(crate::appearance::mode_from_storage(
            self.panel.store.storage(),
        ));
        // `copyOnSelect` — same live settings read; the attach gates
        // selection-commit clipboard writes on it (issue #440/#1181).
        host.set_copy_on_select(
            self.panel
                .store
                .storage()
                .get_json(crate::settings::TERMINAL_KEY)
                .and_then(|v| v.as_object().cloned())
                .map(|m| crate::settings::parse_terminal_settings(&m).copy_on_select)
                .unwrap_or(false),
        );
        host.overlay_open = overlay_open_at_start;
        host.frame(ui, bridge, link_results);

        // Toast overlay last — window-absolute `Place::At` positions
        // land above every route, like the app-level `NoticeToasts`.
        // The stack position is the persisted notifications setting
        // (`useNotificationPosition` parity): read through the shared
        // `LocalStorage` each frame so a settings write applies live.
        // Inbox failure notices → toast pipeline (`pushNotice` parity).
        for (title, body) in self.inbox.take_notices() {
            self.toasts.push_error(&title, body);
        }
        // Automations mutation/reconcile `pushNotice` outcomes.
        for (kind, title, body) in self.panel.data.take_automations_notices() {
            let kind = match kind {
                "info" => state_projections::notices::NoticeKind::Info,
                _ => state_projections::notices::NoticeKind::Error,
            };
            self.toasts.push_notice(kind, &title, body);
        }
        // Conversations `Index now` `pushNotice` outcomes.
        for (kind, title, body) in self.panel.data.take_conversations_notices() {
            let kind = match kind {
                "info" => state_projections::notices::NoticeKind::Info,
                _ => state_projections::notices::NoticeKind::Error,
            };
            self.toasts.push_notice(kind, &title, body);
        }
        // Context-card `runScript` `pushNotice` outcomes.
        for (kind, title, body) in self.panel.data.take_card_notices() {
            let kind = match kind {
                "info" => state_projections::notices::NoticeKind::Info,
                _ => state_projections::notices::NoticeKind::Error,
            };
            self.toasts.push_notice(kind, &title, body);
        }
        let toast_position = toast_position(self.panel.store.storage());
        self.toasts.frame(
            ui,
            bridge,
            ToastFrameEnv {
                router,
                current_machine: &machine,
                dark,
                branches: self.worktrees.index(),
                position: toast_position,
            },
        );
    }

    /// Effective machine: route machine → sidebar pick → first registry
    /// machine → `"local"` (the synthesized registry entry).
    fn effective_machine(&self, bridge: &BridgeHost, route: &ShellRoute) -> String {
        if let ShellRoute::Workspace {
            machine: Some(machine),
            ..
        } = route
        {
            return machine.clone();
        }
        if let Some(picked) = &self.picked_machine {
            return picked.clone();
        }
        bridge
            .machines
            .first()
            .and_then(|m| m.id.clone())
            .unwrap_or_else(|| "local".into())
    }
}

impl Default for ShellView {
    fn default() -> Self {
        Self::new()
    }
}

/* ------------------------------ row helpers --------------------------- */

fn number_label(n: Option<&Number>) -> Option<String> {
    n.and_then(|n| n.as_i64().or_else(|| n.as_u64().map(|u| u as i64)))
        .map(|v| v.to_string())
}

/// Glyph painter — canonical lucide `Icon` at `size` px in `color`
/// (#1015: cpui-icons approximations replaced by the generated
/// lucide tables; see `lucide.rs`).
fn icon(ui: &mut Ui<'_>, icon: Icon, size: f32, color: cpui::Color) {
    ui.canvas(size, size).paint(move |p| {
        let (data, width) = icon.strokes();
        p.icon_strokes(data, width, cpui::Rect::new(0.0, 0.0, size, size), color);
    });
}

/// cpui `IconName` glyph painter — the context-card view's icon set
/// predates the lucide migration; kept until its icon ledger lands.
pub(crate) fn icon_name(ui: &mut Ui<'_>, name: IconName, size: f32, color: cpui::Color) {
    ui.canvas(size, size).paint(move |p| {
        p.icon(name, cpui::Rect::new(0.0, 0.0, size, size), color);
    });
}

/// Right-panel surface icon — canonical `RightPanelSurface.icon`
/// (`SURFACE_ICONS` in `RightPanel.tsx`, and the "+" `AddAction` icons).
fn surface_icon(kind: &str) -> Icon {
    match kind {
        "git" => Icon::FolderGit2,
        "agent-details" => Icon::Info,
        "projects" => Icon::FolderKanban,
        "scripts" => Icon::SquarePlay,
        "checkpoints" => Icon::History,
        "worktrees" => Icon::GitBranch,
        "automations" => Icon::CalendarClock,
        "conversations" => Icon::MessagesSquare,
        "usage" => Icon::Gauge,
        "artifacts" => Icon::Package,
        "handoffs" => Icon::ArrowLeftRight,
        "sessions" => Icon::Layers,
        "controls" => Icon::Bot,
        "textgen" => Icon::Sparkles,
        "secrets" => Icon::KeyRound,
        "machines" => Icon::Server,
        "mcp" => Icon::Plug,
        _ => Icon::Info,
    }
}

/// `surfaceTitle` in `RightPanel.tsx` — pane-scoped surfaces
/// (`git`, `agent-details`) suffix the pane's `paneTitle`, falling
/// back to the raw pane id when the pane is not in the snapshot.
fn surface_tab_title(surface: &RightPanelSurface, snapshot: Option<&SessionSnapshot>) -> String {
    let title = surface.title();
    if !matches!(surface.kind(), "git" | "agent-details") {
        return title.to_string();
    }
    let pane_label = surface
        .pane_id()
        .map(|pid| {
            snapshot
                .and_then(|s| s.panes.as_ref())
                .and_then(|panes| panes.iter().find(|p| p.pane_id.as_deref() == Some(pid)))
                .map(pane_title)
                .unwrap_or_else(|| pid.to_string())
        })
        .unwrap_or_default();
    format!("{title} · {pane_label}")
}

/// One `AddAction` — a `PanelEmptyState`/`MenuItem` row: label, icon,
/// disabled state and the surface `run` opens (`None` when disabled).
struct SurfaceAction {
    label: &'static str,
    icon: Icon,
    enabled: bool,
    surface: Option<RightPanelSurface>,
}

/// `allActions` in `RightPanel.tsx` — the "+" add menu and the
/// `PanelEmptyState` launcher share this list, in canonical order.
/// `Source Control`/`Agent details` are pane-scoped and disable
/// without a focused pane; `Checkpoints` carries the focused pane id.
fn panel_add_actions(focused_pane: Option<&str>) -> Vec<SurfaceAction> {
    let pane = focused_pane.map(str::to_string);
    let mut actions = vec![
        SurfaceAction {
            label: "Source Control",
            icon: surface_icon("git"),
            enabled: pane.is_some(),
            surface: pane.as_deref().map(RightPanelSurface::git),
        },
        SurfaceAction {
            label: "Agent details",
            icon: surface_icon("agent-details"),
            enabled: pane.is_some(),
            surface: pane.as_deref().map(RightPanelSurface::agent_details),
        },
    ];
    // Canonical order: Projects, Project Scripts, Checkpoints, then
    // the remaining workspace surfaces.
    for kind in ["projects", "scripts"] {
        if let Some(surface) = RightPanelSurface::for_kind(kind) {
            actions.push(SurfaceAction {
                label: surface.title(),
                icon: surface_icon(kind),
                enabled: true,
                surface: Some(surface),
            });
        }
    }
    actions.push(SurfaceAction {
        label: "Checkpoints",
        icon: surface_icon("checkpoints"),
        enabled: true,
        surface: Some(RightPanelSurface::checkpoints(pane.as_deref())),
    });
    for kind in [
        "worktrees",
        "automations",
        "conversations",
        "usage",
        "artifacts",
        "handoffs",
        "sessions",
        "controls",
        "textgen",
        "secrets",
        "machines",
        "mcp",
    ] {
        if let Some(surface) = RightPanelSurface::for_kind(kind) {
            actions.push(SurfaceAction {
                label: surface.title(),
                icon: surface_icon(kind),
                enabled: true,
                surface: Some(surface),
            });
        }
    }
    actions
}

/* ------------------------------ main canvas --------------------------- */

/// Content region: workspace column (52px header + canvas) beside the
/// docked right panel with its resize handle — the Electron
/// `SidebarInset` + `RightPanel` row (issue #333: the panel docks
/// beside the whole content column, header included).
#[allow(clippy::too_many_arguments)]
fn content_region(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    host: &mut TerminalHost,
    panel: &mut PanelState,
    machine: &str,
    snapshot: Option<&SessionSnapshot>,
    scope: &str,
    workspace_id: Option<&str>,
    is_settings: bool,
    dark: bool,
    panel_max_w: f32,
    row_w: f32,
    narrow_panel: bool,
    frame_area_w: f32,
    frame_area_h: f32,
    router: &mut Router,
    worktrees: &WorktreeIndex,
    context_cards: &mut crate::context_card::ContextCardStore,
) {
    // `ContextCardTrigger` anchor rect — written by the header, read by
    // the card render below (the popover-mode anchor).
    let trigger_rect_cell = std::cell::Cell::new(None::<cpui::Rect>);
    // `w(row_w)` — the contract chrome math (`win_w - sidebar_block`)
    // already fixes this row's width. `w_fill` lets the engine size the
    // row to its content minimum instead: the canvas column's merged
    // header/pane chrome has ~410px min-content, which overflows the
    // 360px sibling reserve and pushes the docked panel past the
    // window's right edge at `panel_max_w` (#1015 real-op proof).
    ui.row().w(row_w).h_fill().children(|ui| {
        // `min-w-0`: the canvas column must be allowed to shrink to the
        // panel contract's 360px sibling reserve — the layout engine
        // otherwise floors it at min-content and the docked panel
        // overflows the window's right edge at `panel_max_w`.
        ui.column().w_fill().h_fill().min_w(0.0).children(|ui| {
            if !is_settings {
                workspace_header(
                    ui,
                    bridge,
                    machine,
                    snapshot,
                    workspace_id,
                    worktrees,
                    context_cards,
                    &mut panel.cx,
                    &trigger_rect_cell,
                );
            }
            if is_settings {
                settings_panel(ui);
            } else {
                // The canvas container the inline card positions in —
                // the TS `canvasAreaRef` ResizeObserver analog.
                let (_, canvas_resp) = ui.column().w_fill().h_fill().children_with_response(|ui| {
                    pane_grid(
                        ui,
                        bridge,
                        WorkspaceCtx {
                            machine,
                            snapshot,
                            workspace_id,
                        },
                        host,
                        frame_area_w,
                        frame_area_h,
                        router,
                    );
                });
                // `WorkspaceContextCard` — rendered while the persisted
                // per-scope open flag is set and a focused pane exists.
                // The scope keys off the workspace *record* id, matching
                // the header trigger's scope exactly.
                let view = derive_workspace(snapshot, workspace_id);
                let card_scope = format!(
                    "{machine}\n{}",
                    view.workspace
                        .and_then(|w| w.workspace_id.as_deref())
                        .unwrap_or("")
                );
                if context_cards.snapshot(&card_scope).open {
                    if let Some(focused) = view.focused_pane {
                        if let Some(anchor) = trigger_rect_cell.get() {
                            let agents: Vec<protocol_codec::AgentInfo> =
                                snapshot.and_then(|s| s.agents.clone()).unwrap_or_default();
                            let focused_agent = agents
                                .iter()
                                .find(|a| a.pane_id.as_deref() == focused.pane_id.as_deref())
                                .cloned();
                            let machine_label = bridge
                                .machines
                                .iter()
                                .find(|m| m.id.as_deref() == Some(machine))
                                .and_then(|m| m.label.clone().or_else(|| m.id.clone()))
                                .unwrap_or_else(|| machine.to_string());
                            let ws_id = view
                                .workspace
                                .and_then(|w| w.workspace_id.as_deref())
                                .unwrap_or("");
                            let branch = worktrees.branch(machine, ws_id).map(str::to_string);
                            let input = crate::context_card_view::ContextCardInput {
                                machine,
                                machine_label: &machine_label,
                                show_machine: bridge.machines.len() > 1,
                                pane: focused,
                                agent: focused_agent.as_ref(),
                                workspace: view.workspace,
                                branch: branch.as_deref(),
                                agents: &agents,
                                scope: &card_scope,
                            };
                            let now = panel.now_ms();
                            let close_requested = std::cell::Cell::new(false);
                            crate::context_card_view::workspace_context_card(
                                ui,
                                bridge,
                                panel,
                                &input,
                                canvas_resp.rect(),
                                anchor,
                                dark,
                                now,
                                &close_requested,
                            );
                            if close_requested.get() {
                                context_cards.set_open(&card_scope, false);
                            }
                        }
                    }
                }
            }
        });
        // Right panel: the panel column with its overlaid edge-drag
        // handle, only while a surface is open (contract §2/§4).
        let state = panel.store.get(scope);
        // Canonical: render whenever `is_open` — an empty surface list
        // shows the "Open a surface" launcher (RightPanelEmptyState).
        if state.is_open {
            if narrow_panel {
                narrow_panel_sheet(
                    ui,
                    panel,
                    bridge,
                    WorkspaceCtx {
                        machine,
                        snapshot,
                        workspace_id,
                    },
                    PanelChrome {
                        scope,
                        dark,
                        max_w: panel_max_w,
                    },
                    router,
                );
            } else {
                right_panel(
                    ui,
                    panel,
                    bridge,
                    WorkspaceCtx {
                        machine,
                        snapshot,
                        workspace_id,
                    },
                    PanelChrome {
                        scope,
                        dark,
                        max_w: panel_max_w,
                    },
                    router,
                    None,
                );
            }
        }
    });
}

fn settings_panel(ui: &mut Ui<'_>) {
    ui.stack().w_fill().h_fill().children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .p(24.0)
            .gap(12.0)
            .children(|ui| {
                ui.heading("Settings");
                ui.text(
                    "Settings sections are ported as surfaces (#939); product \
                     wiring into this route lands with the #1006 settings \
                     commit.",
                )
                .muted();
            });
        ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
            .aria_role(Role::Form)
            .aria_label("Settings".to_string())
            .paint(|_| {});
    });
}

/// Workspace content header — the Electron `WorkspaceHeader` 52px row
/// (issue #1015 re-acceptance): `WorkspaceBreadcrumb`
/// (machine › `workspaceTitle · branch`), `TabStrip` (hairline +
/// scrollable pills with `AgentIdentityIcon sm`, close affordance on
/// the active tab, trailing "+" new-tab), focused-pane summary
/// (`paneTitle · agent` + `AgentStatusBadge`), "Zoomed" secondary
/// button, split right/down `HeaderIconButton`s, overflow "⋯" trigger,
/// and the Windows caption strip. Empty drag row while no workspace or
/// active tab resolves, matching the TS early return.
///
/// Recorded gaps (interaction layer): tab drag-reorder/inline
/// rename/context menu, tab-close hover reveal on inactive tabs,
/// overflow-edge fade/chevrons, `⋯` DropdownMenu contents,
/// `PaneStatusDetail` tooltip. `ContextCardTrigger` renders and
/// toggles the persisted open flag; the card body itself
/// (`WorkspaceContextCard`/`PaneContextCard`) is a recorded gap.
#[allow(clippy::too_many_arguments)]
fn workspace_header(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    snapshot: Option<&SessionSnapshot>,
    workspace_id: Option<&str>,
    worktrees: &WorktreeIndex,
    context_cards: &mut crate::context_card::ContextCardStore,
    cx: &mut MountCx,
    trigger_rect_out: &std::cell::Cell<Option<cpui::Rect>>,
) {
    let theme = ui.theme();
    let view = derive_workspace(snapshot, workspace_id);
    let (win_w, _) = ui.window_size();
    // Electron `px-3 sm:px-5`, `sm:`/`md:` breakpoints on window width.
    let px = if win_w >= 640.0 { 20.0 } else { 12.0 };
    let machine_label = bridge
        .machines
        .iter()
        .find(|m| m.id.as_deref() == Some(machine))
        .and_then(|m| m.label.clone().or_else(|| m.id.clone()))
        .unwrap_or_else(|| machine.to_string());

    ui.row()
        .w_fill()
        .h(HEADER_HEIGHT)
        .min_w(0.0)
        // Canonical header is `min-w-0` + truncating children: a clipped
        // row reports zero min-content to the layout engine, so the
        // canvas column can reach the panel contract's 360px reserve.
        .overflow_hidden()
        .px(px)
        .gap(12.0)
        .items_center()
        // Window-drag region: empty header areas move the window;
        // widgets inside keep their presses.
        .window_drag()
        .children(|ui| {
            if let (Some(ws), Some(_active_tab)) = (view.workspace, view.active_tab) {
                // WorkspaceBreadcrumb — machine › wsDisplay.
                let ws_id = ws.workspace_id.as_deref().unwrap_or("");
                let branch = worktrees.branch(machine, ws_id);
                let ws_title = workspace_title(ws, branch);
                let ws_display = match branch {
                    Some(b) if !b.is_empty() && ws_title != b => {
                        format!("{ws_title} · {b}")
                    }
                    _ => ws_title,
                };
                ui.row().gap(12.0).items_center().children(|ui| {
                    ui.text(machine_label.clone())
                        .text_sm()
                        .font_medium()
                        .text_color(theme.muted_foreground);
                    ui.text("/")
                        .text_sm()
                        .font_medium()
                        .text_color(theme.muted_foreground);
                    ui.text(ws_display)
                        .text_sm()
                        .font_medium()
                        .text_color(theme.foreground);
                });

                // TabStrip — hairline + pill scroller + new-tab button.
                ui.column().w(1.0).h(16.0).bg(theme.border.alpha(0.6));
                tab_strip(ui, bridge, machine, ws_id, &view, cx);

                // Focused pane summary — `max-w-48 text-xs`, hidden
                // below `md` (768px) like `max-md:hidden`.
                if win_w >= 768.0 {
                    let focused_pane = view.focused_pane;
                    let focused_title = focused_pane
                        .map(pane_title)
                        .unwrap_or_else(|| "pane".to_string());
                    let agent_name = focused_pane
                        .and_then(|p| p.agent.clone())
                        .unwrap_or_default();
                    let status = focused_pane
                        .and_then(|p| p.agent_status.clone())
                        .unwrap_or_default();
                    let (_, summary_resp) = ui
                        .row()
                        .max_w(192.0)
                        .items_center()
                        .gap(8.0)
                        .text_size(12.0)
                        .text_color(theme.muted_foreground)
                        .children_with_response(|ui| {
                            // Canonical: title `min-w-0 truncate`,
                            // agent `min-w-0 max-w-28 shrink truncate`
                            // (agent metadata yields width first).
                            ui.row().min_w(0.0).items_center().gap(6.0).children(|ui| {
                                ui.text(focused_title).truncate();
                                if !agent_name.is_empty() {
                                    ui.row().max_w(112.0).overflow_hidden().children(|ui| {
                                        ui.text(format!("· {agent_name}")).truncate();
                                    });
                                }
                            });
                            if focused_pane.is_some() && known_agent_status(&status) {
                                crate::components::agent_status::render_badge(
                                    ui,
                                    &serde_json::json!({
                                        "status": status,
                                        "agent": agent_name,
                                    }),
                                    &[],
                                    cx,
                                );
                            }
                        });
                    // `PaneStatusDetail` tooltip — canonical wraps the
                    // summary in a `Tooltip` (`side="bottom"`,
                    // `max-w-64`, text-xs): status label · agent,
                    // display_agent when it differs, `state_labels`
                    // entries, cwd. Immediate-show approximation (no
                    // open delay), solid popover surface.
                    if summary_resp.hovered() {
                        if let Some(pane) = focused_pane {
                            pane_status_tooltip(ui, summary_resp.rect(), pane);
                        }
                    }
                }

                // Zoomed toggle — `Button variant="secondary"
                // size="compact"`, only while the layout is zoomed.
                if view.layout.and_then(|l| l.zoomed) == Some(true) {
                    if let Some(pane) = view.focused_pane {
                        let pane_id = pane.pane_id.clone().unwrap_or_default();
                        let m = machine.to_string();
                        let sec_fg = theme.secondary_foreground;
                        header_button(
                            ui,
                            true,
                            "Toggle zoom",
                            |ui| {
                                let zoomed_now = view.layout.and_then(|l| l.zoomed) == Some(true);
                                icon(
                                    ui,
                                    if zoomed_now {
                                        Icon::Minimize2
                                    } else {
                                        Icon::Maximize2
                                    },
                                    14.0,
                                    sec_fg,
                                );
                                if win_w >= 640.0 {
                                    ui.text("Zoomed").text_size(12.0).text_color(sec_fg);
                                }
                            },
                            move || {
                                let _ = bridge.rpc(
                                    &m,
                                    "pane.zoom",
                                    serde_json::json!({ "pane_id": pane_id }),
                                );
                            },
                        );
                    }
                }

                // Frequent pane actions — `hidden sm:flex` icon buttons.
                // Canonical renders them `disabled` (not absent) with no
                // focused pane; `HeaderIconButton` carries the bottom
                // label tooltip.
                if win_w >= 640.0 {
                    // Canonical `WorkspaceHeader` split buttons.
                    for (direction, icon_name, label) in [
                        ("right", Icon::Columns2, "Split right"),
                        ("down", Icon::Rows2, "Split down"),
                    ] {
                        let enabled = view.focused_pane.is_some();
                        let pane_id = view.focused_pane.and_then(|p| p.pane_id.clone());
                        let m = machine.to_string();
                        let dir = direction.to_string();
                        header_icon_button(ui, icon_name, label, enabled, move || {
                            if let Some(pid) = pane_id {
                                let _ = bridge.rpc(
                                    &m,
                                    "pane.split",
                                    serde_json::json!({
                                        "direction": dir,
                                        "target_pane_id": pid,
                                        "focus": true,
                                    }),
                                );
                            }
                        });
                    }
                }

                // `ContextCardTrigger` (issue #390) — canonical
                // `Button size="icon-sm"` toggling the per-scope
                // `contextCardStore` open flag; `variant` flips
                // ghost → secondary while open, `disabled` without a
                // focused pane. Always rendered (not `sm:`-gated).
                // Canonical `TooltipPopup side="bottom"` "Context" —
                // same `header_tooltip` as the sibling icon buttons.
                let card_scope = format!("{machine}\n{ws_id}");
                let card_open = context_cards.snapshot(&card_scope).open;
                let card_enabled = view.focused_pane.is_some();
                let card_row = aria_row(ui, Role::Button, "Context")
                    .w(TITLEBAR_CONTROL_PX)
                    .h(TITLEBAR_CONTROL_PX)
                    .items_center()
                    .justify_center()
                    .rounded(6.0)
                    .when(card_open, |r| r.bg(theme.secondary))
                    .when(card_enabled, |r| r.hover(|s| s.bg(theme.muted)))
                    .when(!card_enabled, |r| r.opacity(0.5))
                    .disabled(!card_enabled);
                let (_, card_resp) = card_row.children_with_response(|ui| {
                    icon(ui, Icon::Info, 16.0, theme.muted_foreground);
                });
                if card_enabled && card_resp.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                    header_tooltip(ui, card_resp.rect(), "Context");
                }
                if card_enabled && card_resp.clicked() {
                    context_cards.toggle(&card_scope);
                }

                // `ContextCardTrigger` (issue #390) — canonical
                // `Button size="icon-sm"` toggling the per-scope
                // `contextCardStore` open flag; `variant` flips
                // ghost → secondary while open, `disabled` without a
                // focused pane. Always rendered (not `sm:`-gated).
                {
                    let card_scope = format!("{machine}\n{ws_id}");
                    let card_open = context_cards.snapshot(&card_scope).open;
                    let card_enabled = view.focused_pane.is_some();
                    let card_row = ui
                        .row()
                        .w(TITLEBAR_CONTROL_PX)
                        .h(TITLEBAR_CONTROL_PX)
                        .items_center()
                        .justify_center()
                        .rounded(6.0)
                        .when(card_open, |r| r.bg(theme.secondary))
                        .when(card_enabled, |r| r.hover(|s| s.bg(theme.muted)))
                        .when(!card_enabled, |r| r.opacity(0.5));
                    let (_, card_resp) = card_row.children_with_response(|ui| {
                        icon(ui, Icon::Info, 16.0, theme.muted_foreground);
                    });
                    if card_enabled && card_resp.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if card_enabled && card_resp.clicked() {
                        context_cards.toggle(&card_scope);
                    }
                    // Stash the trigger rect for the card's popover-mode
                    // anchor (`contextCardStore.anchors` analog — the TS
                    // registers the element; cpui passes rects).
                    trigger_rect_out.set(Some(card_resp.rect()));
                    ui.tooltip(&card_resp, "Context");
                }

                // Overflow "⋯" trigger — canonical opens the pane-actions
                // DropdownMenu; menu contents are a recorded gap. Lucide
                // `ellipsis` replaces the former text "⋯" approximation.
                let (_, more) = aria_row(ui, Role::Button, "Pane actions")
                    .w(28.0)
                    .h(28.0)
                    .items_center()
                    .justify_center()
                    .rounded(6.0)
                    .hover(|s| s.bg(theme.muted))
                    .children_with_response(|ui| {
                        icon(ui, Icon::Ellipsis, 16.0, theme.muted_foreground);
                    });
                if more.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if more.clicked() {
                    let mut pm = cx.pane_menu.borrow_mut();
                    *pm = if pm.is_some() {
                        None
                    } else {
                        Some(more.rect())
                    };
                }
                // Capture-scenario hook (#1015 §2.6): the
                // `hoxay-cpui:capture-action` ui-state key fires the
                // same open-state a click would, anchored at the real
                // trigger rect — consumed once, then cleared.
                if cx.pane_menu.borrow().is_none()
                    && cx.capture_action.borrow().as_deref() == Some("pane-menu")
                {
                    // `Response::rect` is last frame's layout — empty in
                    // the first frame. Keep the action pending until the
                    // trigger reports real bounds or the anchored menu
                    // pins to the window origin (#1015 §2.6 evidence).
                    let r = more.rect();
                    if r.w > 0.0 && r.h > 0.0 {
                        *cx.pane_menu.borrow_mut() = Some(r);
                        *cx.capture_action.borrow_mut() = None;
                    }
                }
            }
            // Windows caption buttons (ADR-0042): the hidden titlebar
            // (`HiddenOverlay`) leaves Windows drawing no min/max/close,
            // so the shell renders them at the band's right edge.
            #[cfg(windows)]
            caption_buttons(ui);
        });
}

/// `⋯` pane-actions `DropdownMenu` — canonical `WorkspaceHeader`
/// overflow order: splits/swap/focus-next/close/zoom/rename/message/
/// Details…/panel surfaces/Close tab. Anchored `side=Bottom,
/// align=End` below the trigger rect.
fn pane_actions_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    snapshot: Option<&SessionSnapshot>,
    workspace_id: Option<&str>,
    anchor: cpui::Rect,
    cx: &mut MountCx,
) {
    let view = derive_workspace(snapshot, workspace_id);
    let focused = view.focused_pane.and_then(|p| p.pane_id.clone());
    let pane_count = view.tab_panes.len();
    let zoomed = view.layout.and_then(|l| l.zoomed) == Some(true);
    let m = machine.to_string();
    let t = cx.tokens;

    // Outside-press dismissal: a full-window layer under the menu swallows
    // the first press anywhere off the panel and closes the dropdown —
    // the canonical `DropdownMenu` light-dismiss behavior.
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if r.clicked() {
            *cx.pane_menu.borrow_mut() = None;
        }
    });
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::End,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        // Canonical `DropdownMenuContent width="content"` — `w-max
        // min-w-0`: shrink to the widest item, no floor.
        aria_surface(ui, Role::Menu, "Pane actions", true, false, |ui| {
            ui.column()
            .rounded(8.0)
            .border(1.0, t.dropdown_glass_border)
            .bg(t.dropdown_glass)
            .p(4.0)
            .children(|ui| {
                let menu_state = cx.pane_menu.clone();
                // Canonical `DropdownMenuItem` row: 16px muted icon +
                // 14px label, `min-h-7 px-2`, hover `bg-accent`.
                let item = |ui: &mut Ui<'_>,
                            icon_name: Icon,
                            label: &str,
                            enabled: bool,
                            destructive: bool,
                            on_click: Option<Box<dyn FnOnce()>>| {
                    let fg = if destructive {
                        t.destructive
                    } else {
                        t.foreground
                    };
                    // Canonical `MenuItem` svg: `size-4 -mx-0.5
                    // opacity-80 text-muted-foreground` (destructive →
                    // `text-current`); the -2px side margins fold into
                    // pl(6)/gap(6) so the label lands at +28.
                    let icon_color =
                        (if destructive { t.destructive } else { t.muted_foreground })
                            .alpha(0.8);
                    let (_, r) = aria_row(ui, Role::MenuItem, label)
                        .min_h(28.0)
                        .w_fill()
                        .pl(6.0)
                        .pr(8.0)
                        .gap(6.0)
                        .items_center()
                        .rounded(4.0)
                        .when(enabled, |x| x.hover(|s| s.bg(t.accent)))
                        .when(!enabled, |x| x.opacity(0.5))
                        .disabled(!enabled)
                        .children_with_response(|ui| {
                            icon(ui, icon_name, 16.0, icon_color);
                            ui.text(label.to_string())
                                .text_size(14.0)
                                .text_color(fg);
                        });
                    if enabled && r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if enabled && r.clicked() {
                        if let Some(f) = on_click {
                            f();
                        }
                        *menu_state.borrow_mut() = None;
                    }
                };
                let rpc = |method: &str, params: serde_json::Value| {
                    let (m, method, params) = (m.clone(), method.to_string(), params);
                    Box::new(move || {
                        let _ = bridge.rpc(&m, &method, params);
                    }) as Box<dyn FnOnce()>
                };
                let sep = |ui: &mut Ui<'_>| {
                    ui.column().h(9.0).w_fill().px(8.0).justify_center().children(|ui| {
                        ui.column().h(1.0).w_fill().bg(t.border);
                    });
                };
                // Rename… items open the shared `RenameDialog` via
                // `bridge.rename` (not an RPC).
                let rename = |kind: &str, id: String, label: String| {
                    let rn = bridge.rename.clone();
                    let (kind, id, mm) = (kind.to_string(), id, m.clone());
                    Box::new(move || {
                        *rn.borrow_mut() = Some((kind, id, label, mm));
                    }) as Box<dyn FnOnce()>
                };
                // `openPanelSurface` — the surface rides
                // `bridge.open_surface` to the shell's store drain.
                let open_surface = |surface: RightPanelSurface| {
                    let ch = bridge.open_surface.clone();
                    Box::new(move || {
                        *ch.borrow_mut() = Some(surface);
                    }) as Box<dyn FnOnce()>
                };

                let fid = focused.clone().unwrap_or_default();
                // Canonical ⋯ order (WorkspaceHeader.tsx): pane ops,
                // rename/message/details, then the docked surfaces,
                // then Close tab.
                item(
                    ui,
                    Icon::Columns2,
                    "Split right",
                    focused.is_some(),
                    false,
                    Some(rpc(
                        "pane.split",
                        serde_json::json!({"direction":"right","target_pane_id":fid,"focus":true}),
                    )),
                );
                item(
                    ui,
                    Icon::Rows2,
                    "Split down",
                    focused.is_some(),
                    false,
                    Some(rpc(
                        "pane.split",
                        serde_json::json!({"direction":"down","target_pane_id":fid,"focus":true}),
                    )),
                );
                sep(ui);
                item(
                    ui,
                    Icon::SquareSplitHorizontal,
                    "Swap pane",
                    focused.is_some() && pane_count >= 2,
                    false,
                    Some(rpc(
                        "pane.swap",
                        serde_json::json!({"pane_id":fid,"direction":"right"}),
                    )),
                );
                // `focusNextPane` — `nextPaneInReadingOrder` over the
                // layout rects, then `pane.focus` on the successor
                // (NOT `pane.focus_direction`).
                let focus_next = focused.as_deref().and_then(|fid_str| {
                    let panes: Vec<PaneInfo> =
                        view.tab_panes.iter().map(|p| (*p).clone()).collect();
                    next_pane_in_reading_order(&panes, view.layout, Some(fid_str))
                        .map(|np| rpc("pane.focus", serde_json::json!({"pane_id": np})))
                });
                item(
                    ui,
                    Icon::Focus,
                    "Focus next pane",
                    pane_count >= 2,
                    false,
                    focus_next,
                );
                item(
                    ui,
                    Icon::X,
                    "Close pane",
                    focused.is_some(),
                    false,
                    Some(rpc("pane.close", serde_json::json!({"pane_id":fid}))),
                );
                sep(ui);
                item(
                    ui,
                    if zoomed {
                        Icon::Minimize2
                    } else {
                        Icon::Maximize2
                    },
                    if zoomed { "Unzoom" } else { "Zoom" },
                    focused.is_some(),
                    false,
                    Some(rpc("pane.zoom", serde_json::json!({"pane_id":fid}))),
                );
                // Rename tab/pane — canonical `WorkspaceHeader` ⋯ items;
                // open the shared `RenameDialog` via `bridge.rename`.
                let tab_target = view.active_tab.and_then(|t| {
                    t.tab_id
                        .clone()
                        .map(|id| (id, t.label.clone().unwrap_or_default()))
                });
                if let Some((tid2, tlab)) = tab_target.clone() {
                    item(
                        ui,
                        Icon::Pencil,
                        "Rename tab",
                        true,
                        false,
                        Some(rename("tab", tid2, tlab)),
                    );
                }
                // Pane-scoped rows — canonical renders them disabled
                // (not absent) when no pane is focused.
                let pane_ctx = view.focused_pane.and_then(|p| {
                    p.pane_id
                        .clone()
                        .map(|pid| (pid, p.agent.clone(), pane_title(p)))
                });
                let pane_enabled = pane_ctx.is_some();
                item(
                    ui,
                    Icon::Pencil,
                    "Rename pane",
                    pane_enabled,
                    false,
                    pane_ctx
                        .as_ref()
                        .map(|(pid, _, title)| rename("pane", pid.clone(), title.clone())),
                );
                // Prompt agent…/Send text to pane… — opens the shared
                // `PaneMessageDialog` via `bridge.message`.
                let (msg_label, msg_click): (&str, Option<Box<dyn FnOnce()>>) = match &pane_ctx {
                    Some((pid, agent, _)) => {
                        // Canonical `focusedPane?.agent` is a truthiness
                        // test — an empty provider string falls back to
                        // "Send text to pane…".
                        let is_agent = agent.as_deref().is_some_and(|a| !a.is_empty());
                        let msg = bridge.message.clone();
                        let (pid3, agent_name, mm) = (
                            pid.clone(),
                            agent.clone().unwrap_or_default(),
                            m.clone(),
                        );
                        (
                            if is_agent {
                                "Prompt agent…"
                            } else {
                                "Send text to pane…"
                            },
                            Some(Box::new(move || {
                                *msg.borrow_mut() = Some((pid3, is_agent, agent_name, mm));
                            }) as Box<dyn FnOnce()>),
                        )
                    }
                    None => ("Send text to pane…", None),
                };
                item(
                    ui,
                    Icon::MessageSquareText,
                    msg_label,
                    pane_enabled,
                    false,
                    msg_click,
                );
                // Details… — docks `agent-details:{pane}` in the
                // right panel (issue #922).
                item(
                    ui,
                    Icon::Info,
                    "Details…",
                    pane_enabled,
                    false,
                    pane_ctx
                        .as_ref()
                        .map(|(pid, _, _)| open_surface(RightPanelSurface::agent_details(pid))),
                );
                sep(ui);
                // Docked surfaces — canonical ⋯ order (note it differs
                // from the "+" menu: scripts/worktrees/projects swap,
                // checkpoints follows projects).
                for (kind, surface, enabled) in [
                    (
                        "git",
                        focused.as_deref().map(RightPanelSurface::git),
                        focused.is_some(),
                    ),
                    ("scripts", RightPanelSurface::for_kind("scripts"), true),
                    ("worktrees", RightPanelSurface::for_kind("worktrees"), true),
                    ("projects", RightPanelSurface::for_kind("projects"), true),
                    (
                        "checkpoints",
                        Some(RightPanelSurface::checkpoints(focused.as_deref())),
                        true,
                    ),
                    (
                        "automations",
                        RightPanelSurface::for_kind("automations"),
                        true,
                    ),
                    (
                        "conversations",
                        RightPanelSurface::for_kind("conversations"),
                        true,
                    ),
                    ("usage", RightPanelSurface::for_kind("usage"), true),
                    ("artifacts", RightPanelSurface::for_kind("artifacts"), true),
                    ("handoffs", RightPanelSurface::for_kind("handoffs"), true),
                    ("sessions", RightPanelSurface::for_kind("sessions"), true),
                    ("controls", RightPanelSurface::for_kind("controls"), true),
                    ("textgen", RightPanelSurface::for_kind("textgen"), true),
                    ("secrets", RightPanelSurface::for_kind("secrets"), true),
                    ("machines", RightPanelSurface::for_kind("machines"), true),
                    ("mcp", RightPanelSurface::for_kind("mcp"), true),
                ] {
                    if let Some(surface) = surface {
                        item(
                            ui,
                            surface_icon(kind),
                            surface.title(),
                            enabled,
                            false,
                            Some(open_surface(surface)),
                        );
                    }
                }
                // Close tab — canonical last item directly after MCP
                // (no separator upstream), `tab.close` RPC.
                if let Some((tid3, _)) = tab_target {
                    item(
                        ui,
                        Icon::X,
                        "Close tab",
                        true,
                        false,
                        Some(rpc("tab.close", serde_json::json!({"tab_id":tid3}))),
                    );
                }
            });
        });
    });
}

/// `PaneStatusDetail` tooltip content (`AgentStatusBadge.tsx`) —
/// anchored below the focused-pane summary while hovered. Status label
/// uses the canonical `LABELS` map (working/blocked/done/idle, else
/// "Unknown"); `display_agent` prints only when it differs from
/// `agent`; `state_labels` string entries render `key: value`; cwd
/// truncates. `max-w-64` + `text-xs` per `TooltipPopup`.
fn pane_status_tooltip(ui: &mut Ui<'_>, anchor: cpui::Rect, pane: &PaneInfo) {
    let theme = ui.theme();
    let t = crate::tokens::tokens(theme.is_dark());
    let status_label = match pane.agent_status.as_deref() {
        Some("working") => "Working",
        Some("blocked") => "Blocked",
        Some("done") => "Done",
        Some("idle") => "Idle",
        _ => "Unknown",
    };
    let agent = pane.agent.clone().unwrap_or_default();
    let mut lines: Vec<(String, bool)> = Vec::new();
    lines.push((
        if agent.is_empty() {
            status_label.to_string()
        } else {
            format!("{status_label} · {agent}")
        },
        false,
    ));
    if let Some(display) = pane
        .display_agent
        .as_deref()
        .filter(|d| !d.is_empty() && *d != agent)
    {
        lines.push((display.to_string(), true));
    }
    if let Some(labels) = pane.state_labels.as_ref() {
        for (key, value) in labels.iter() {
            if let Some(v) = value.as_str() {
                lines.push((format!("{key}: {v}"), true));
            }
        }
    }
    if let Some(cwd) = pane.cwd.as_deref().filter(|c| !c.is_empty()) {
        lines.push((cwd.to_string(), true));
    }
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        let tip_label = lines.first().map(|(t, _)| t.clone()).unwrap_or_default();
        ui.stack().children(|ui| {
            ui.column()
                .max_w(256.0)
                .rounded(6.0)
                .border(1.0, t.dropdown_glass_border)
                .bg(t.dropdown_glass)
                .px(8.0)
                .py(4.0)
                .gap(2.0)
                .children(|ui| {
                    for (text, muted) in lines {
                        ui.text(text).text_size(12.0).text_color(if muted {
                            theme.muted_foreground
                        } else {
                            theme.foreground
                        });
                    }
                });
            ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                .aria_role(Role::Tooltip)
                .aria_label(tip_label)
                .paint(|_| {});
        });
    });
}

/// Tab `ContextMenu` — right-click on a `TabStrip` pill (issue #152
/// parity). Items: Focus tab, Rename…, Move left/right, Close tab
/// (destructive). Anchored below the pill, `align=Start` like a
/// context menu.
fn tab_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    ctx: WorkspaceCtx<'_>,
    anchor: cpui::Rect,
    tab_id: &str,
    cx: &mut MountCx,
) {
    let WorkspaceCtx {
        machine,
        snapshot,
        workspace_id,
    } = ctx;
    let view = derive_workspace(snapshot, workspace_id);
    let active_tab_id = view
        .active_tab
        .and_then(|t| t.tab_id.as_deref())
        .unwrap_or("");
    let index = view
        .tabs
        .iter()
        .position(|t| t.tab_id.as_deref() == Some(tab_id));
    let last = index.map(|i| i + 1 >= view.tabs.len()).unwrap_or(false);
    let selected = tab_id == active_tab_id;
    let m = machine.to_string();
    let tid = tab_id.to_string();
    let t = cx.tokens;

    // Light-dismiss layer under the menu (same as pane_actions_menu).
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if r.clicked() {
            cx.tab_menu = None;
        }
    });
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        // Canonical `ContextMenuContent` — `w-max min-w-40`: content
        // width with a 160px floor.
        aria_surface(ui, Role::Menu, "Tab actions", true, false, |ui| {
            ui.column()
                .min_w(160.0)
                .rounded(8.0)
                .border(1.0, t.dropdown_glass_border)
                .bg(t.dropdown_glass)
                .p(4.0)
                .children(|ui| {
                    let mut item =
                        |ui: &mut Ui<'_>,
                         icon_name: Option<Icon>,
                         label: &str,
                         enabled: bool,
                         destructive: bool,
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
                            let (_, r) = aria_row(ui, Role::MenuItem, label)
                                .min_h(28.0)
                                .w_fill()
                                .items_center()
                                .rounded(4.0)
                                .when(has_icon, |x| x.pl(6.0).pr(8.0).gap(6.0))
                                .when(!has_icon, |x| x.px(8.0))
                                .when(enabled, |x| x.hover(|s| s.bg(t.accent)))
                                .when(!enabled, |x| x.opacity(0.5))
                                .disabled(!enabled)
                                .children_with_response(|ui| {
                                    if let Some(name) = icon_name {
                                        icon(ui, name, 16.0, icon_color);
                                    }
                                    ui.text(label.to_string()).text_size(14.0).text_color(fg);
                                });
                            if enabled && r.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            if enabled && r.clicked() {
                                if let Some(f) = on_click {
                                    f();
                                }
                                cx.tab_menu = None;
                            }
                        };
                    let rpc = |method: &str, params: serde_json::Value| {
                        let (m, method, params) = (m.clone(), method.to_string(), params);
                        Box::new(move || {
                            let _ = bridge.rpc(&m, &method, params);
                        }) as Box<dyn FnOnce()>
                    };

                    // Focus tab — disabled on the already-selected tab.
                    item(
                        ui,
                        Some(Icon::MousePointerClick),
                        "Focus tab",
                        !selected,
                        false,
                        {
                            let (m2, tid2) = (m.clone(), tid.clone());
                            Some(Box::new(move || {
                                bridge.focus_tab(&m2, &tid2);
                            }))
                        },
                    );
                    // Rename… — opens the shared `RenameDialog` via
                    // `bridge.rename` (label from the tab's own info).
                    item(ui, Some(Icon::Pencil), "Rename…", true, false, {
                        let tab_label = view
                            .tabs
                            .iter()
                            .find(|t| t.tab_id.as_deref() == Some(tab_id))
                            .and_then(|t| t.label.clone())
                            .unwrap_or_default();
                        let rn = bridge.rename.clone();
                        let (m3, t3, l3) = (m.clone(), tid.clone(), tab_label);
                        Some(Box::new(move || {
                            *rn.borrow_mut() = Some(("tab".to_string(), t3, l3, m3));
                        }))
                    });
                    // Move left/right — `tab.move` pre-removal insert_index.
                    let idx = index.unwrap_or(0);
                    item(ui, Some(Icon::ChevronLeft), "Move left", idx > 0, false, {
                        let p =
                            serde_json::json!({"tab_id":tid,"insert_index":idx.saturating_sub(1)});
                        Some(rpc("tab.move", p))
                    });
                    item(
                        ui,
                        Some(Icon::ChevronRight),
                        "Move right",
                        index.is_some() && !last,
                        false,
                        {
                            let p = serde_json::json!({"tab_id":tid,"insert_index":idx + 2});
                            Some(rpc("tab.move", p))
                        },
                    );
                    ui.column()
                        .h(9.0)
                        .w_fill()
                        .px(8.0)
                        .justify_center()
                        .children(|ui| {
                            ui.column().h(1.0).w_fill().bg(t.border);
                        });
                    item(ui, Some(Icon::X), "Close tab", true, true, {
                        let p = serde_json::json!({"tab_id":tid});
                        Some(rpc("tab.close", p))
                    });
                });
        });
    });
}

/// Pane `ContextMenu` — right-click on a `WorkspaceCanvas` pane cell
/// (issue #113 parity). Items: Focus, Split right/down, Zoom/Unzoom,
/// Details…, Copy output…, Close pane (destructive). Anchored below
/// the cell, `align=Start`, light-dismiss overlay.
fn pane_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    ctx: WorkspaceCtx<'_>,
    anchor: cpui::Rect,
    pane_id: &str,
    ctx_menu: Rc<RefCell<Option<(cpui::Rect, String)>>>,
    pending_activate: Rc<RefCell<Option<(String, String)>>>,
) {
    let WorkspaceCtx {
        machine,
        snapshot,
        workspace_id,
    } = ctx;
    let view = derive_workspace(snapshot, workspace_id);
    let zoomed = view.layout.and_then(|l| l.zoomed) == Some(true);
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let m = machine.to_string();
    let pid = pane_id.to_string();

    let cm = ctx_menu.clone();
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if r.clicked() {
            *cm.borrow_mut() = None;
        }
    });
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        // Canonical `ContextMenuContent` — `w-max min-w-40`: content
        // width with a 160px floor.
        aria_surface(ui, Role::Menu, "Pane actions", true, false, |ui| {
            ui.column()
            .min_w(160.0)
            .rounded(8.0)
            .border(1.0, t.dropdown_glass_border)
            .bg(t.dropdown_glass)
            .p(4.0)
            .children(|ui| {
                let cm2 = ctx_menu.clone();
                let item = |ui: &mut Ui<'_>,
                            icon_name: Option<Icon>,
                            label: &str,
                            destructive: bool,
                            on_click: Option<Box<dyn FnOnce()>>| {
                    let fg = if destructive {
                        t.destructive
                    } else {
                        t.foreground
                    };
                    let has_icon = icon_name.is_some();
                    let icon_color =
                        (if destructive { t.destructive } else { t.muted_foreground })
                            .alpha(0.8);
                    let (_, r) = aria_row(ui, Role::MenuItem, label)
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
                                .text_color(fg);
                        });
                    if r.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                    }
                    if r.clicked() {
                        if let Some(f) = on_click {
                            f();
                        }
                        *cm2.borrow_mut() = None;
                    }
                };
                let rpc = |method: &str, params: serde_json::Value| {
                    let (m, method, params) = (m.clone(), method.to_string(), params);
                    Box::new(move || {
                        let _ = bridge.rpc(&m, &method, params);
                    }) as Box<dyn FnOnce()>
                };

                // Focus — deferred activate drained by the shell.
                item(ui, Some(Icon::MousePointerClick), "Focus", false, {
                    let (m2, p2) = (m.clone(), pid.clone());
                    let pa = pending_activate.clone();
                    Some(Box::new(move || {
                        *pa.borrow_mut() = Some((m2, p2));
                    }))
                });
                item(ui, Some(Icon::Columns2), "Split right", false, {
                    let p =
                        serde_json::json!({"direction":"right","target_pane_id":pid,"focus":true});
                    Some(rpc("pane.split", p))
                });
                item(ui, Some(Icon::Rows2), "Split down", false, {
                    let p =
                        serde_json::json!({"direction":"down","target_pane_id":pid,"focus":true});
                    Some(rpc("pane.split", p))
                });
                ui.column().h(9.0).w_fill().px(8.0).justify_center().children(|ui| {
                    ui.column().h(1.0).w_fill().bg(t.border);
                });
                item(
                    ui,
                    Some(Icon::Maximize2),
                    if zoomed { "Unzoom" } else { "Zoom" },
                    false,
                    {
                        let p = serde_json::json!({"pane_id":pid});
                        Some(rpc("pane.zoom", p))
                    },
                );
                // Details… — opens the docked `agent-details` surface in
                // the right panel (issue #922), not a dialog. The open
                // is recorded on `bridge.open_surface` and drained by
                // the shell into the scope's `RightPanelStore`.
                item(ui, Some(Icon::Info), "Details…", false, {
                    let surf = bridge.open_surface.clone();
                    let p2 = pid.clone();
                    Some(Box::new(move || {
                        *surf.borrow_mut() = Some(RightPanelSurface::agent_details(&p2));
                    }))
                });
                // Copy output… — opens `PaneCopyDialog` (range-candidate
                // copy of the pane's transcript/scrollback).
                item(ui, Some(Icon::Copy), "Copy output…", false, {
                    let cp = bridge.copy_pane.clone();
                    let (m2, p2) = (m.clone(), pid.clone());
                    Some(Box::new(move || {
                        *cp.borrow_mut() = Some((m2, p2));
                    }))
                });
                ui.column().h(9.0).w_fill().px(8.0).justify_center().children(|ui| {
                    ui.column().h(1.0).w_fill().bg(t.border);
                });
                item(ui, Some(Icon::X), "Close pane", true, {
                    let p = serde_json::json!({"pane_id":pid});
                    Some(rpc("pane.close", p))
                });
            });
        });
    });
}

/// `RenameDialog` — centered modal for workspace/tab/pane rename
/// (#1015). Title "Rename {kind}", description, `ui.text_input` seeded
/// from the label, Cancel/Save. Submit sends `{kind}.rename` with the
/// kind's id key + trimmed label; empty/cancel just closes.
fn rename_dialog(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    kind: &str,
    id: &str,
    label: &str,
    machine: &str,
) {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let (win_w, win_h) = ui.window_size();
    // Seed the draft from the target label on open.
    {
        let mut d = bridge.rename_draft.borrow_mut();
        if d.is_empty() && !label.is_empty() {
            *d = label.to_string();
        }
    }
    let method = format!("{kind}.rename");
    let param_key = format!("{kind}_id");
    let m = machine.to_string();
    let id_owned = id.to_string();

    // Backdrop + centered card.
    ui.overlay(cpui::Place::Fill).children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .items_center()
            .justify_center()
            .bg(t.background.alpha(0.6))
            .children(|ui| {
                let mut submitted = false;
                let mut cancelled = false;
                let dialog_label = format!("Rename {kind}");
                aria_surface(ui, Role::Dialog, &dialog_label, true, false, |ui| {
                    ui.column()
                        .w(360.0)
                        .rounded(10.0)
                        .border(1.0, t.border)
                        .bg(t.popover)
                        .p(16.0)
                        .gap(10.0)
                        .children(|ui| {
                            ui.text(format!("Rename {kind}"))
                                .text_size(15.0)
                                .font_medium()
                                .text_color(t.foreground);
                            ui.text(format!("Shown in the {kind} list and tab strip."))
                                .text_size(12.0)
                                .text_color(t.muted_foreground);
                            // Editable draft via rename_draft RefCell —
                            // scoped borrow_mut + drop (git_surface pattern).
                            // Canonical focuses (and selects) the input on
                            // open — claim focus once per dialog session;
                            // the select-all tail is a recorded gap (cpui
                            // has no programmatic selection).
                            let input_resp = {
                                let mut value = bridge.rename_draft.borrow_mut();
                                ui.text_input(&mut value)
                                    .w_fill()
                                    .placeholder("Name")
                                    .response()
                            };
                            let claimed = ui.local(("rename-dialog-autofocus", kind, id), || false);
                            if !claimed && !input_resp.focused() {
                                ui.focus(&input_resp);
                            }
                            ui.local_mut(
                                ("rename-dialog-autofocus", kind, id),
                                || false,
                                |v| *v = true,
                            );
                            // Enter submits, Escape cancels.
                            let pressed = ui.input().keys.clone();
                            if pressed.contains(&Key::Enter) {
                                submitted = true;
                            }
                            if pressed.contains(&Key::Escape) {
                                cancelled = true;
                            }
                            ui.row().justify_end().gap(8.0).children(|ui| {
                                let mut btn =
                                    |ui: &mut Ui<'_>, label: &str, primary: bool, act: &str| {
                                        let (_, r) = aria_row(ui, Role::Button, label)
                                            .h(30.0)
                                            .px(12.0)
                                            .items_center()
                                            .rounded(6.0)
                                            .when(primary, |x| {
                                                x.bg(t.primary).hover(|s| s.bg(t.primary))
                                            })
                                            .when(!primary, |x| {
                                                x.border(1.0, t.border).hover(|s| s.bg(t.muted))
                                            })
                                            .children_with_response(|ui| {
                                                ui.text(label.to_string())
                                                    .text_size(13.0)
                                                    .text_color(if primary {
                                                        t.primary_foreground
                                                    } else {
                                                        t.foreground
                                                    });
                                            });
                                        if r.hovered() {
                                            ui.set_cursor(CursorIcon::Pointer);
                                        }
                                        if r.clicked() {
                                            if act == "save" {
                                                submitted = true;
                                            } else {
                                                cancelled = true;
                                            }
                                        }
                                    };
                                btn(ui, "Cancel", false, "cancel");
                                btn(ui, "Save", true, "save");
                            });
                        });
                });
                if submitted {
                    let label_new = bridge.rename_draft.borrow().trim().to_string();
                    if !label_new.is_empty() {
                        let params = serde_json::json!({ param_key: id_owned, "label": label_new });
                        let _ = bridge.rpc(&m, &method, params);
                    }
                    *bridge.rename.borrow_mut() = None;
                    *bridge.rename_draft.borrow_mut() = String::new();
                } else if cancelled {
                    *bridge.rename.borrow_mut() = None;
                    *bridge.rename_draft.borrow_mut() = String::new();
                }
                let _ = (win_w, win_h);
            });
    });
}

/// `PaneMessageDialog` — modal for prompting an agent pane or typing
/// text into a plain pane (#1015). Agent panes submit via `agent.prompt`
/// `{target, text}`; plain panes via `pane.send_text` + `pane.send_keys`
/// `{keys:["enter"]}` — never guessed key sequences for prompt answers.
/// Cmd/Ctrl+Enter submits, Escape cancels.
fn pane_message_dialog(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    pane_id: &str,
    is_agent: bool,
    agent: &str,
    machine: &str,
) {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let title = if is_agent {
        "Prompt agent"
    } else {
        "Send text"
    };
    let desc = if is_agent {
        format!("Submitted through agent.prompt to {agent} in {pane_id}.")
    } else {
        format!("Typed into {pane_id} through pane.send_text + enter.")
    };
    let placeholder = if is_agent {
        "Prompt for the agent…"
    } else {
        "Text to type into the pane…"
    };
    let send_label = if is_agent { "Send prompt" } else { "Send" };
    let m = machine.to_string();
    let pid = pane_id.to_string();

    ui.overlay(cpui::Place::Fill).children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .items_center()
            .justify_center()
            .bg(t.background.alpha(0.6))
            .children(|ui| {
                let mut sent = false;
                let mut cancelled = false;
                aria_surface(ui, Role::Dialog, title, true, false, |ui| {
                    ui.column()
                        .w(380.0)
                        .rounded(10.0)
                        .border(1.0, t.border)
                        .bg(t.popover)
                        .p(16.0)
                        .gap(10.0)
                        .children(|ui| {
                            ui.text(title)
                                .text_size(15.0)
                                .font_medium()
                                .text_color(t.foreground);
                            ui.text(desc).text_size(12.0).text_color(t.muted_foreground);
                            // Editable draft via message_text RefCell — same
                            // scoped borrow_mut + drop pattern as
                            // `git_surface::area_input` (the input persists
                            // through MountCx ordinal state).
                            {
                                let mut value = bridge.message_text.borrow_mut();
                                let el = ui
                                    .textarea(&mut value)
                                    .placeholder(placeholder)
                                    .w_fill()
                                    .min_h(96.0);
                                drop(el);
                            }
                            // Cmd/Ctrl+Enter submits, Escape cancels.
                            let pressed = ui.input().keys.clone();
                            let cmd = ui.input().command || ui.input().ctrl;
                            if pressed.contains(&Key::Enter) && cmd {
                                sent = true;
                            }
                            if pressed.contains(&Key::Escape) {
                                cancelled = true;
                            }
                            ui.row().justify_end().gap(8.0).children(|ui| {
                                let mut btn =
                                    |ui: &mut Ui<'_>, label: &str, primary: bool, is_send: bool| {
                                        let enabled = !is_send
                                            || !bridge.message_text.borrow().trim().is_empty();
                                        let (_, r) = aria_row(ui, Role::Button, label)
                                            .h(30.0)
                                            .px(12.0)
                                            .items_center()
                                            .rounded(6.0)
                                            .when(primary, |x| x.bg(t.primary))
                                            .when(!primary, |x| {
                                                x.border(1.0, t.border).hover(|s| s.bg(t.muted))
                                            })
                                            .when(!enabled, |x| x.opacity(0.5))
                                            .disabled(!enabled)
                                            .children_with_response(|ui| {
                                                ui.text(label.to_string())
                                                    .text_size(13.0)
                                                    .text_color(if primary {
                                                        t.primary_foreground
                                                    } else {
                                                        t.foreground
                                                    });
                                            });
                                        if enabled && r.hovered() {
                                            ui.set_cursor(CursorIcon::Pointer);
                                        }
                                        if enabled && r.clicked() {
                                            if is_send {
                                                sent = true;
                                            } else {
                                                cancelled = true;
                                            }
                                        }
                                    };
                                btn(ui, "Cancel", false, false);
                                btn(ui, send_label, true, true);
                            });
                        });
                });
                let close = |b: &BridgeHost| {
                    *b.message.borrow_mut() = None;
                    *b.message_text.borrow_mut() = String::new();
                };
                if sent {
                    let value = bridge.message_text.borrow().trim().to_string();
                    if !value.is_empty() {
                        if is_agent {
                            let _ = bridge.rpc(
                                &m,
                                "agent.prompt",
                                serde_json::json!({"target": pid, "text": value}),
                            );
                        } else {
                            let _ = bridge.rpc(
                                &m,
                                "pane.send_text",
                                serde_json::json!({"pane_id": pid, "text": value}),
                            );
                            let _ = bridge.rpc(
                                &m,
                                "pane.send_keys",
                                serde_json::json!({"pane_id": pid, "keys": ["enter"]}),
                            );
                        }
                    }
                    close(bridge);
                } else if cancelled {
                    close(bridge);
                }
            });
    });
}

/// `isKnownAgentStatus` — the badge renders only for statuses in the
/// canonical LABELS table (`AgentStatusBadge.tsx`).
fn known_agent_status(status: &str) -> bool {
    matches!(status, "idle" | "working" | "blocked" | "done")
}

/// Compact secondary button (Zoomed toggle): `h-7 px-2 rounded-md
/// bg-secondary text-secondary-foreground text-xs gap-1`.
fn header_button(
    ui: &mut Ui<'_>,
    secondary: bool,
    label: &str,
    content: impl FnOnce(&mut Ui<'_>),
    on_click: impl FnOnce(),
) {
    let theme = ui.theme();
    let row = aria_row(ui, Role::Button, label)
        .h(28.0)
        .px(8.0)
        .items_center()
        .gap(4.0)
        .rounded(6.0)
        .when(secondary, |r| r.bg(theme.secondary))
        .hover(|s| s.bg(theme.muted));
    let (_, response) = row.children_with_response(|ui| {
        content(ui);
    });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    if response.clicked() {
        on_click();
    }
}

/// `HeaderIconButton`/`ContextCardTrigger` bottom tooltip — canonical
/// `TooltipPopup side="bottom"` default variant (opaque `bg-popover` +
/// `border`, `text-xs`, viewport `px-2 py-1`, `align="center"`,
/// `sideOffset=4`). Immediate-on-hover like the sibling shell
/// tooltips — the provider hover-delay tracker is unported (recorded
/// approximation, same class as `pane_status_tooltip`).
fn header_tooltip(ui: &mut Ui<'_>, anchor: cpui::Rect, label: &str) {
    let theme = ui.theme();
    let t = crate::tokens::tokens(theme.is_dark());
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::Center,
        gap: cpui::FLOAT_GAP,
    })
    .children(|ui| {
        ui.column()
            .rounded(6.0)
            .border(1.0, t.border)
            .bg(t.popover)
            .px(8.0)
            .py(4.0)
            .children(|ui| {
                ui.text(label.to_string())
                    .text_size(12.0)
                    .text_color(t.foreground);
            });
    });
}

/// `HeaderIconButton` — 28px ghost icon button (`size-7` equivalent)
/// with the canonical bottom `Tooltip`; `enabled=false` renders the
/// canonical `disabled:opacity-50` treatment with no hover/click.
fn header_icon_button(
    ui: &mut Ui<'_>,
    icon_name: Icon,
    label: &str,
    enabled: bool,
    on_click: impl FnOnce(),
) {
    let theme = ui.theme();
    let row = aria_row(ui, Role::Button, label)
        .w(28.0)
        .h(28.0)
        .items_center()
        .justify_center()
        .rounded(6.0)
        .when(enabled, |x| x.hover(|s| s.bg(theme.muted)))
        .when(!enabled, |x| x.opacity(0.5))
        .disabled(!enabled);
    let (_, response) = row.children_with_response(|ui| {
        icon(ui, icon_name, 16.0, theme.muted_foreground);
    });
    // Canonical `HeaderIconButton` wraps the ghost button in a bottom
    // `Tooltip`; a disabled button emits no hover events, so the
    // tooltip is gated on `enabled` the same way.
    if enabled && response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
        header_tooltip(ui, response.rect(), label);
    }
    if enabled && response.clicked() {
        on_click();
    }
    ui.tooltip(&response, label);
}

/// `TabStrip` — hairline-separated scroller of workspace tab pills:
/// `AgentIdentityIcon sm` + label, selected = accent fill + medium +
/// ring, hover-reveal close ×, trailing "+" new-tab button.
/// Drag-reorder, inline rename (double-click), context menus and
/// overflow fade/chevrons are recorded gaps; the × close reveals on
/// the active tab always and on hover for inactive tabs via
/// `MountCx::tab_hover` (one-frame lag, recorded approximation).
fn tab_strip(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    workspace_id: &str,
    view: &state_projections::WorkspaceView<'_>,
    cx: &mut MountCx,
) {
    let theme = ui.theme();
    // `ui.theme().accent` is mapped to `primary` for framework widgets;
    // canonical selected/hover surfaces use the subtle T3 `accent`
    // token (tokens.rs), not the engine accent.
    let accent = crate::tokens::tokens(ui.theme().is_dark()).accent;
    let active_tab_id = view
        .active_tab
        .and_then(|t| t.tab_id.as_deref())
        .unwrap_or("");
    let tabs: Vec<&TabInfo> = view.tabs.clone();
    // Inline-rename target (`TabStrip` double-click → `ui.text_input`
    // swap). Read once per frame; `tab_id` match drives the swap.
    let renaming_tab = bridge.tab_rename.borrow().clone();
    // Canonical × reveal state from last frame's hover (`group-hover`
    // equivalent) — `take` resets so a pointer leaving all pills
    // clears it; each pill re-publishes below when hovered.
    let hovered_tab = cx.tab_hover.take();
    // Canonical TabStrip root is `flex-1` — it absorbs the header's
    // free width so the focused-pane summary and ⋯/split action cluster
    // sit at the right edge, not packed against the tabs.
    ui.row()
        .w_fill()
        .min_w(44.0)
        .items_center()
        .gap(4.0)
        .overflow_hidden()
        .children(|ui| {
            // Canonical `overflow-x-auto` scroller (hidden scrollbar +
            // right-edge fade): cpui scroll areas scroll horizontally
            // after `.flex_row()`; `scroll_tracked` exposes the offset
            // metrics the canonical `scrollWidth > clientWidth + 1`
            // overflow check reads. The "+" stays outside as a fixed
            // sibling. scrollIntoView stays unported (canonical
            // TabStrip has none — only RightPanel does). The scroller
            // is content-fit up to the row remainder (canonical
            // `flex-0 1 auto` + `min-w-0`), so "+" follows the tabs
            // instead of pinning to the strip's right edge.
            let tabs_max_w = (ui.available_width() - 36.0).max(44.0);
            let tabs_handle = ui.scroll_handle();
            // Drag-reorder render state (canonical `TabStrip` HTML5
            // drag): dragged pill at `opacity-50`, 2px primary insert
            // bar at the live insert index. `drop` is already the
            // canonical pre-removal insert index, so before/after
            // collapse onto the same gap except at the strip end.
            let drag_render = cx
                .tab_drag
                .as_ref()
                .and_then(|d| if d.active { Some((d.id.clone(), d.drop)) } else { None });
            let mut rects: Vec<(String, cpui::Rect)> = Vec::new();
            ui.scroll_tracked(tabs_handle)
                .flex_row()
                .w(Sizing::Fit)
                .max_w(tabs_max_w)
                .h(32.0)
                .items_center()
                .gap(4.0)
                .children(|ui| {
                    // Visible-pill counter — insert indexes count
                    // rendered pills only (empty-id tabs skip).
                    let mut vidx = 0usize;
                    for tab in tabs.iter() {
                        let tab_id = tab.tab_id.clone().unwrap_or_default();
                        if tab_id.is_empty() {
                            continue;
                        }
                        let index = vidx;
                        vidx += 1;
                        let is_dragged = drag_render
                            .as_ref()
                            .map(|(id, _)| id == &tab_id)
                            .unwrap_or(false);
                        let insert_before = drag_render
                            .as_ref()
                            .and_then(|(_, d)| *d)
                            .map(|d| d == index)
                            .unwrap_or(false);
                        let label = tab
                            .label
                            .clone()
                            .or_else(|| number_label(tab.number.as_ref()))
                            .unwrap_or_else(|| "tab".into());
                        let status = tab.agent_status.clone().unwrap_or_default();
                        let selected = tab_id == active_tab_id;
                        let m = machine.to_string();
                        let tid = tab_id.clone();
                        let is_renaming = renaming_tab.as_deref() == Some(tab_id.as_str());
                        let pill_label = label.clone();
                        aria_surface(ui, Role::ListItem, &pill_label, false, false, |ui| {
                        // Pill: `relative flex min-w-0 shrink-0 items-center
                        // gap-1.5 rounded-md px-2 py-1 pe-7 text-sm`.
                        // The activate region and the close affordance are
                        // sibling buttons: a Button node speaks for its
                        // children, so a close nested inside would be
                        // unreachable to assistive tech (#1162).
                        let pill = ui
                            .row()
                            .items_center()
                            .gap(6.0)
                            .px(8.0)
                            .py(4.0)
                            .pr(8.0)
                            .rounded(6.0)
                            .border(
                                1.0,
                                if selected {
                                    theme.border
                                } else {
                                    theme.border.alpha(0.0)
                                },
                            )
                            .when(selected, |r| r.bg(accent))
                            .when(!selected, |r| r.hover(|s| s.bg(theme.muted)))
                            .when(is_dragged, |r| r.opacity(0.5));
                        let mut pill_hovered = false;
                        let (_, pill_hit) = pill.children_with_response(|ui| {
                        let (_, pill_response) = aria_row(ui, Role::Button, &pill_label)
                            .items_center()
                            .gap(6.0)
                            .min_w(0.0)
                            .children_with_response(|ui| {
                                // Drop-insert bar — canonical `absolute
                                // -left-0.5 w-0.5 bg-primary` on the
                                // target pill: zero-width slot +
                                // negative offset overlays the pill's
                                // left edge (border 1 + pl 8 → child x
                                // is pill.x+9; bar covers x-2..x).
                                if insert_before {
                                    ui.row()
                                        .w(0.0)
                                        .h(24.0)
                                        .children(|ui| {
                                            ui.container(
                                                cpui::Style::default()
                                                    .w(2.0)
                                                    .h(cpui::Sizing::FILL),
                                            )
                                            .offset(-11.0, 0.0)
                                            .bg(crate::tokens::tokens(theme.is_dark()).primary)
                                            .children(|_| {});
                                        });
                                }
                                if is_renaming {
                                    // Canonical inline rename: the pill's
                                    // button content swaps for a `w-24`
                                    // autoFocus input; Enter commits
                                    // `tab.rename`, blur commits too
                                    // (`onBlur={() => onRenameCommit(t)}`),
                                    // Escape cancels. Focus edges ride
                                    // `ui.local` keyed slots — they drop
                                    // with the input when the session
                                    // ends, so no reset wiring is needed.
                                    let rename_resp = {
                                        let mut value = bridge.tab_rename_draft.borrow_mut();
                                        ui.text_input(&mut value).w(96.0).response()
                                    };
                                    // `autoFocus` — claim focus once per
                                    // session, never wrestle it back.
                                    let autofocused = ui.local(
                                        ("rename-autofocus", tab_id.as_str()),
                                        || false,
                                    );
                                    if !autofocused && !rename_resp.focused() {
                                        ui.focus(&rename_resp);
                                    }
                                    ui.local_mut(
                                        ("rename-autofocus", tab_id.as_str()),
                                        || false,
                                        |v| *v = true,
                                    );
                                    let was_focused = ui.local(
                                        ("rename-focus", tab_id.as_str()),
                                        || false,
                                    );
                                    let blurred = was_focused && !rename_resp.focused();
                                    ui.local_mut(
                                        ("rename-focus", tab_id.as_str()),
                                        || false,
                                        |v| *v = rename_resp.focused(),
                                    );
                                    let pressed = ui.input().keys.clone();
                                    let commit = pressed.contains(&Key::Enter) || blurred;
                                    let cancel = pressed.contains(&Key::Escape) && !blurred;
                                    if commit || cancel {
                                        let new_label = bridge.tab_rename_draft.borrow().trim().to_string();
                                        if commit && !new_label.is_empty() {
                                            let _ = bridge.rpc(
                                                &m,
                                                "tab.rename",
                                                serde_json::json!({ "tab_id": tid, "label": new_label }),
                                            );
                                        }
                                        *bridge.tab_rename.borrow_mut() = None;
                                        *bridge.tab_rename_draft.borrow_mut() = String::new();
                                    }
                                    return;
                                }
                                crate::components::agent_status::render_identity(
                                    ui,
                                    &serde_json::json!({
                                        "agent": "",
                                        "status": status,
                                        "size": "sm",
                                    }),
                                    &[],
                                    cx,
                                );
                                ui.text(label.as_str())
                                    .text_size(14.0)
                                    .when(selected, |x| x.font_medium())
                                    .text_color(if selected {
                                        theme.foreground
                                    } else {
                                        theme.muted_foreground
                                    });
                            });
                        // Close affordance — canonical reveals on the
                        // active tab always and on hover for inactive
                        // tabs; the 24px slot stays mounted (spacer when
                        // hidden) so pill width doesn't jump. Sibling of
                        // the activate button, not a child (#1162).
                        let show_close =
                            selected || hovered_tab.as_deref() == Some(tab_id.as_str());
                        if show_close {
                            let close_label = format!("Close {label}");
                            let (_, close) = aria_row(ui, Role::Button, &close_label)
                                .w(24.0)
                                .h(24.0)
                                .items_center()
                                .justify_center()
                                .rounded(4.0)
                                .hover(|s| s.bg(theme.muted))
                                .children_with_response(|ui| {
                                    icon(ui, Icon::X, 12.0, theme.muted_foreground);
                                });
                            if close.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            if close.clicked() {
                                let _ = bridge.rpc(
                                    &m,
                                    "tab.close",
                                    serde_json::json!({ "tab_id": tid }),
                                );
                            }
                        } else {
                            ui.row().w(24.0).h(24.0);
                        }
                        if pill_response.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        // Press begins a potential drag (canonical
                        // `draggable` — suppressed while renaming);
                        // the click-focus below is suppressed once
                        // the drag passes its threshold.
                        if pill_response.pressed() && !is_renaming {
                            if let Some((x, _)) = ui.input().pointer {
                                cx.tab_drag = Some(crate::mount::TabDragState {
                                    id: tab_id.clone(),
                                    start_x: x,
                                    active: false,
                                    drop: None,
                                });
                            }
                        }
                        let dragging = cx
                            .tab_drag
                            .as_ref()
                            .map(|d| d.active)
                            .unwrap_or(false);
                        if pill_response.clicked() && !dragging {
                            bridge.focus_tab(machine, &tab_id);
                        }
                        // `ContextMenuTrigger` — right-click opens the
                        // tab context menu anchored at the pill (issue
                        // #152 parity). `tab_id` rides along for the
                        // items' RPC dispatch.
                        if pill_response.secondary_clicked() {
                            cx.tab_menu = Some((pill_response.rect(), tab_id.clone()));
                        }
                        // `onDoubleClick` → inline rename: seed the draft
                        // from the current label and mark this tab.
                        if pill_response.double_clicked() {
                            *bridge.tab_rename_draft.borrow_mut() = label.clone();
                            *bridge.tab_rename.borrow_mut() = Some(tab_id.clone());
                        }
                        pill_hovered = pill_response.hovered();
                        });
                        // `pill_hit` covers the pill's padding and the
                        // close slot; `pill_response` the label region.
                        if pill_hovered || pill_hit.hovered() {
                            cx.tab_hover = Some(tab_id.clone());
                        }
                        if pill_hit.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        // Padding/close-slot presses start the same
                        // potential drag the label region does.
                        if pill_hit.pressed() && !is_renaming {
                            if let Some((x, _)) = ui.input().pointer {
                                cx.tab_drag = Some(crate::mount::TabDragState {
                                    id: tab_id.clone(),
                                    start_x: x,
                                    active: false,
                                    drop: None,
                                });
                            }
                        }
                        let tab_dragging = cx
                            .tab_drag
                            .as_ref()
                            .map(|d| d.active)
                            .unwrap_or(false);
                        if pill_hit.clicked() && !tab_dragging {
                            bridge.focus_tab(machine, &tab_id);
                        }
                        if pill_hit.secondary_clicked() {
                            cx.tab_menu = Some((pill_hit.rect(), tab_id.clone()));
                        }
                        if pill_hit.double_clicked() {
                            *bridge.tab_rename_draft.borrow_mut() = label.clone();
                            *bridge.tab_rename.borrow_mut() = Some(tab_id.clone());
                        }
                        // Full-pill rect for the drag state machine —
                        // `pill_hit` covers padding + close slot, the
                        // union the canonical `draggable` row occupies.
                        rects.push((tab_id.clone(), pill_hit.rect()));
                        });
                    }
                    // Strip-end insert bar (insert == visible count —
                    // the after-half of the last pill).
                    if drag_render
                        .as_ref()
                        .and_then(|(_, d)| *d)
                        .map(|d| d == vidx)
                        .unwrap_or(false)
                    {
                        ui.row()
                            .w(0.0)
                            .h(24.0)
                            .children(|ui| {
                                ui.container(
                                    cpui::Style::default()
                                        .w(2.0)
                                        .h(cpui::Sizing::FILL),
                                )
                                .offset(-1.0, 0.0)
                                .bg(crate::tokens::tokens(theme.is_dark()).primary)
                                .children(|_| {});
                            });
                    }
                });
            // Tab drag state machine — one pass per frame: 4px
            // threshold activation, live insert index from the
            // pointer's pill midpoint (no update over the dragged
            // pill, like the canonical dragover guard), release
            // commit via `tab.move` — herdr `insert_index` is
            // pre-removal and adjacent drops are no-ops
            // (`moveInsertIndex`, verified against herdr 0.9.5).
            // Dropping back on the dragged pill cancels.
            let mut held_tab_drag = cx.tab_drag.take();
            if let Some(drag) = held_tab_drag.as_mut() {
                if ui.input().down {
                    if let Some((x, _)) = ui.input().pointer {
                        if !drag.active && (x - drag.start_x).abs() > 4.0 {
                            drag.active = true;
                        }
                        if drag.active {
                            for (idx, (id, r)) in rects.iter().enumerate() {
                                if *id == drag.id {
                                    continue;
                                }
                                if x >= r.x && x < r.x + r.w {
                                    drag.drop = Some(
                                        if x < r.x + r.w / 2.0 { idx } else { idx + 1 },
                                    );
                                    break;
                                }
                            }
                        }
                    }
                } else {
                    let commit = drag.active.then(|| (drag.id.clone(), drag.drop));
                    held_tab_drag = None;
                    if let Some((drag_id, drop)) = commit {
                        // Canonical fires the move only when the drop
                        // lands on a non-dragged pill — releasing
                        // outside the strip or back on the dragged
                        // pill is a dragend-only cancel.
                        let over_target = ui
                            .input()
                            .pointer
                            .map(|(x, _)| {
                                rects.iter().any(|(id, r)| {
                                    *id != drag_id && x >= r.x && x < r.x + r.w
                                })
                            })
                            .unwrap_or(false);
                        if let (Some(to), true) = (drop, over_target) {
                            if let Some(from) =
                                rects.iter().position(|(id, _)| *id == drag_id)
                            {
                                if to != from && to != from + 1 {
                                    let _ = bridge.rpc(
                                        machine,
                                        "tab.move",
                                        serde_json::json!({
                                            "tab_id": drag_id,
                                            "insert_index": to,
                                        }),
                                    );
                                }
                            }
                        }
                    }
                }
            }
            cx.tab_drag = held_tab_drag;
            // Canonical scroll-edge fade (`mask-image` last 2rem →
            // transparent when `scrollWidth > clientWidth + 1`): cpui
            // has no mask, so stepped `background`-alpha strips paint
            // the same ramp over the scroller's right edge. The
            // zero-width slot + negative offset overlays without
            // taking layout space (clip defaults off).
            let tabs_overflow = ui
                .scroll_metrics(tabs_handle)
                .map(|m| m.overflow)
                .unwrap_or(false);
            ui.row()
                .w(0.0)
                .h(32.0)
                .offset(-32.0, 0.0)
                .children(|ui| {
                    if tabs_overflow {
                        for i in 0..8 {
                            ui.container(
                                cpui::Style::default()
                                    .w(4.0)
                                    .h(cpui::Sizing::FILL),
                            )
                            .bg(theme.background.alpha((i as f32 + 0.5) / 8.0))
                            .children(|_| {});
                        }
                    }
                });
            // `HeaderIconButton` "New tab" — `tab.create` on the routed
            // workspace.
            if !workspace_id.is_empty() {
                let ws = workspace_id.to_string();
                let m = machine.to_string();
                header_icon_button(ui, Icon::Plus, "New tab", true, move || {
                    let _ = bridge.rpc(
                        &m,
                        "tab.create",
                        serde_json::json!({ "workspace_id": ws, "focus": true }),
                    );
                });
            }
        });
}

/// Windows-only min/max/restore/close for the hidden titlebar
/// (ADR-0042). macOS keeps the native traffic lights under
/// `HiddenInset`, so nothing is drawn there.
#[cfg(windows)]
fn caption_buttons(ui: &mut Ui<'_>) {
    let maximized = ui.is_maximized();
    caption_button(ui, "–", "Minimize", CaptionAction::Minimize);
    caption_button(
        ui,
        if maximized { "❐" } else { "□" },
        if maximized { "Restore" } else { "Maximize" },
        CaptionAction::ToggleMaximize,
    );
    caption_button(ui, "×", "Close", CaptionAction::Close);
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum CaptionAction {
    Minimize,
    ToggleMaximize,
    Close,
}

/// One caption-button hit target: 44×32 like the Windows caption
/// button metrics, hover surface, pointer cursor.
#[cfg(windows)]
fn caption_button(
    ui: &mut Ui<'_>,
    glyph: &'static str,
    label: &'static str,
    action: CaptionAction,
) {
    let theme = ui.theme();
    let (_, response) = aria_row(ui, Role::Button, label)
        .w(44.0)
        .h(32.0)
        .items_center()
        .justify_center()
        .rounded(4.0)
        .hover(|s| s.bg(theme.muted))
        .children_with_response(|ui| {
            ui.text(glyph).text_sm();
        });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    if response.clicked() {
        match action {
            CaptionAction::Minimize => ui.minimize_window(),
            CaptionAction::ToggleMaximize => ui.toggle_maximized(),
            CaptionAction::Close => ui.close_window(),
        }
    }
}

/* ------------------------- canvas session state ---------------------- */

/// `CanvasSessionState` — the `resolveCanvasSession` contract
/// (`canvasState.ts`, issue #421): loading, probe-only, stale, down,
/// disabled, error and genuinely-empty are distinct states, never one
/// catch-all. Inputs that have no CPUI analogue are recorded: the
/// in-process bridge has no separate WS `connection` (resolves "open"
/// once the host runs) and there are no probe snapshots distinct from
/// `is_summary` machines.
#[derive(Debug)]
enum CanvasSession {
    Stale,
    Down,
    Disabled,
    Error(String),
    Connecting,
    Loading,
    Live,
}

/// `resolveCanvasSession` — same ordering: disabled > stale/down >
/// live > error > connecting > loading.
fn resolve_canvas_session(
    bridge: &BridgeHost,
    machine: &str,
    snapshot: Option<&SessionSnapshot>,
) -> CanvasSession {
    let machine_info = bridge
        .machines
        .iter()
        .find(|m| m.id.as_deref().unwrap_or("local") == machine);
    let held = snapshot.is_some();
    // Summary-detail machines are the CPUI probe analogue — their
    // snapshots are stripped canvas data, never `live`.
    let live = held && !bridge.is_summary(machine);

    if machine_info.and_then(|m| m.enabled) == Some(false) {
        return CanvasSession::Disabled;
    }
    if state_projections::machine_stale(machine_info.and_then(|m| m.status.as_deref())) {
        return if held {
            CanvasSession::Stale
        } else {
            CanvasSession::Down
        };
    }
    if live {
        return CanvasSession::Live;
    }
    // bridgeConnection === "open" always (in-process host) — the
    // `bridge` kind is unreachable here by construction.
    if let Some(msg) = bridge.machine_errors.get(machine) {
        return CanvasSession::Error(msg.clone());
    }
    let status = machine_info.and_then(|m| m.status.as_deref());
    if bridge.pending_machines().iter().any(|m| m == machine)
        || bridge.is_summary(machine)
        || matches!(status, Some("connecting") | Some("reconnecting"))
    {
        return CanvasSession::Connecting;
    }
    CanvasSession::Loading
}

/// `ensureMachine` — `machine_connect` client frame; the hub connects
/// and the resulting snapshot push resolves the canvas.
fn ensure_machine(bridge: &BridgeHost, machine: &str) {
    let _ = bridge.send_client_frame(serde_json::json!({
        "type": "machine_connect",
        "machine": machine,
    }));
}

/// Centered `role=status` line — the bridge/connecting/loading and
/// anomalous-pane presentations (`text-sm text-muted-foreground`).
fn canvas_status(ui: &mut Ui<'_>, text: String) {
    let muted = ui.theme().muted_foreground;
    ui.stack().w_fill().h_fill().children(|ui| {
        ui.row()
            .w_fill()
            .h_fill()
            .items_center()
            .justify_center()
            .children(|ui| {
                ui.text(text.clone()).text_size(14.0).text_color(muted);
            });
        ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
            .aria_role(Role::Status)
            .aria_label(text)
            .paint(|_| {});
    });
}

/// Side effect a canvas empty-state action triggers — resolved by the
/// caller after `canvas_empty` reports the click (no boxed closures,
/// so no `'static`/borrow constraints).
#[derive(Clone, Copy)]
enum CanvasAction {
    /// `ensureMachine` — `machine_connect` client frame.
    EnsureMachine,
    /// Canonical "Open Connections" — settings route.
    OpenConnections,
    /// Canonical "New workspace" — `workspace.create`.
    NewWorkspace,
}

/// `Empty size="compact"` approximation — centered title + description
/// + optional action button. Returns whether the action was clicked.
fn canvas_empty(
    ui: &mut Ui<'_>,
    title: String,
    description: String,
    action: Option<(&'static str, CanvasAction)>,
) -> bool {
    let theme = ui.theme();
    let mut clicked = false;
    ui.column()
        .w_fill()
        .h_fill()
        .items_center()
        .justify_center()
        .gap(8.0)
        .children(|ui| {
            ui.text(title)
                .text_size(14.0)
                .font_medium()
                .text_color(theme.foreground);
            ui.text(description)
                .text_size(13.0)
                .text_color(theme.muted_foreground);
            if let Some((label, _)) = action {
                let (_, btn) = aria_row(ui, Role::Button, label)
                    .h(32.0)
                    .px(12.0)
                    .items_center()
                    .gap(6.0)
                    .rounded(6.0)
                    .border(1.0, theme.border)
                    .hover(|s| s.bg(theme.muted))
                    .children_with_response(|ui| {
                        ui.text(label.to_string())
                            .text_size(13.0)
                            .text_color(theme.foreground);
                    });
                if btn.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                clicked |= btn.clicked();
            }
        });
    clicked
}

/// Pane frames for the active tab — herdr owns the layout: the shared
/// `derive_workspace` + `pane_canvas_view` projections normalize
/// `layouts[].panes[].rect` to 0..1 fractions (zoomed → focused pane
/// full-bleed). The engine has no percent-offset, so fractions resolve
/// against `frame_area` px — the canvas content box derived per frame
/// from the window size and contract chrome (contract §4). Frames are
/// `Direction::Stack` children at `offset(x, y)` with fixed px sizes.
/// Session-state branches follow `resolveCanvasSession`
/// (`canvasState.ts`): distinct presentations per state, never one
/// catch-all.
fn pane_grid(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    ctx: WorkspaceCtx<'_>,
    host: &mut TerminalHost,
    frame_area_w: f32,
    frame_area_h: f32,
    router: &mut Router,
) {
    let WorkspaceCtx {
        machine,
        snapshot,
        workspace_id,
    } = ctx;
    let machine_label = bridge
        .machines
        .iter()
        .find(|m| m.id.as_deref().unwrap_or("local") == machine)
        .and_then(|m| m.label.clone().or_else(|| m.id.clone()))
        .unwrap_or_else(|| machine.to_string());
    let machine_status = bridge
        .machines
        .iter()
        .find(|m| m.id.as_deref().unwrap_or("local") == machine)
        .and_then(|m| m.status.clone())
        .unwrap_or_else(|| "offline".into());
    let machine_detail = bridge
        .machines
        .iter()
        .find(|m| m.id.as_deref().unwrap_or("local") == machine)
        .and_then(|m| m.detail.clone());

    let session = resolve_canvas_session(bridge, machine, snapshot);
    let action = match &session {
        CanvasSession::Connecting | CanvasSession::Loading => {
            let text = if matches!(session, CanvasSession::Connecting) {
                format!("Connecting to {machine_label}…")
            } else {
                "Loading session…".to_string()
            };
            canvas_status(ui, text);
            return;
        }
        CanvasSession::Stale | CanvasSession::Down => canvas_empty(
            ui,
            format!("{machine_label} is {}", machine_status.replace('_', " ")),
            machine_detail.unwrap_or_else(|| "Reconnect to view live panes.".into()),
            Some(("Reconnect", CanvasAction::EnsureMachine)),
        ),
        CanvasSession::Disabled => canvas_empty(
            ui,
            format!("{machine_label} is disabled"),
            "Enable this machine in Settings → Connections to view its panes.".into(),
            Some(("Open Connections", CanvasAction::OpenConnections)),
        ),
        CanvasSession::Error(message) => canvas_empty(
            ui,
            format!("Could not reach {machine_label}"),
            message.clone(),
            Some(("Retry", CanvasAction::EnsureMachine)),
        ),
        CanvasSession::Live => false,
    };
    // Resolve the clicked empty-state action — same side effects as
    // the TS buttons (`ensureMachine`, settings route, `newWorkspace`).
    let clicked_action = match &session {
        CanvasSession::Stale | CanvasSession::Down | CanvasSession::Error(_) => {
            action.then_some(CanvasAction::EnsureMachine)
        }
        CanvasSession::Disabled => action.then_some(CanvasAction::OpenConnections),
        CanvasSession::Live => None,
        _ => None,
    };
    match clicked_action {
        Some(CanvasAction::EnsureMachine) => ensure_machine(bridge, machine),
        Some(CanvasAction::OpenConnections) => {
            router.navigate(&Router::settings_hash(Some("connections")));
        }
        Some(CanvasAction::NewWorkspace) => {
            // Canonical `newWorkspace`: ensure then create, then back
            // to the default route so the herdr-focused workspace shows.
            ensure_machine(bridge, machine);
            let _ = bridge.rpc(
                machine,
                "workspace.create",
                serde_json::json!({ "focus": true }),
            );
            router.navigate("#/");
        }
        _ => {}
    }
    if !matches!(session, CanvasSession::Live) {
        return;
    }
    let Some(snapshot) = snapshot else { return };
    let view = derive_workspace(Some(snapshot), workspace_id);

    // Live session, resolved workspace — `!workspace` is a genuine
    // herdr state (session survives its last workspace) with a
    // recovery action.
    if view.workspace.is_none() {
        if canvas_empty(
            ui,
            "No workspaces".into(),
            format!("{machine_label} has no workspaces in this herdr session."),
            Some(("New workspace", CanvasAction::NewWorkspace)),
        ) {
            ensure_machine(bridge, machine);
            let _ = bridge.rpc(
                machine,
                "workspace.create",
                serde_json::json!({ "focus": true }),
            );
            router.navigate("#/");
        }
        return;
    }
    // herdr never persists a pane-less tab or tab-less workspace —
    // anomalous/mid-transition snapshot: report plainly.
    if view.active_tab.is_none() || view.tab_panes.is_empty() {
        canvas_status(ui, "No panes in this tab.".into());
        return;
    }

    let canvas = pane_canvas_view(&view);
    if canvas.panes.is_empty() {
        canvas_status(ui, "No panes in this tab.".into());
        return;
    }
    // Visible pane frames this frame — `(pane_id, rect)` feeding the
    // drag-swap state machine below.
    let mut pane_entries: Vec<(String, cpui::Rect)> = Vec::new();
    let can_drag = canvas.can_drag_panes;
    ui.stack()
        .w_fill()
        .h_fill()
        .p(CANVAS_PAD)
        .overflow_hidden()
        .children(|ui| {
            for pane_view in &canvas.panes {
                let Some(frame) = pane_view.frame else {
                    continue;
                };
                let w = (frame.width * frame_area_w as f64) as f32;
                let h = (frame.height * frame_area_h as f64) as f32;
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let pid = pane_view.pane.pane_id.clone().unwrap_or_default();
                let (rect, _) = pane_frame(
                    ui,
                    bridge,
                    machine,
                    pane_view,
                    (frame.x * frame_area_w as f64) as f32,
                    (frame.y * frame_area_h as f64) as f32,
                    w,
                    h,
                    host,
                    can_drag,
                );
                if !pid.is_empty() {
                    pane_entries.push((pid, rect));
                }
            }
        });
    // Pane drag-swap state machine (issue #111 parity) — the simplest
    // of the three canvas drag machines: no insert index, the drop
    // target is simply the *other* pane under the pointer (canonical
    // `dragover` guards exclude the dragged pane), release over a drop
    // target commits `pane.swap {source_pane_id, target_pane_id}`;
    // release anywhere else cancels (`dragend` semantics).
    let mut held_pane_drag = host.pane_drag.take();
    if let Some(drag) = held_pane_drag.as_mut() {
        if ui.input().down {
            if let Some((px, py)) = ui.input().pointer {
                if !drag.active && (px - drag.start.0).abs() + (py - drag.start.1).abs() > 4.0 {
                    drag.active = true;
                }
                if drag.active {
                    drag.drop = pane_entries
                        .iter()
                        .find(|(id, r)| {
                            *id != drag.id
                                && px >= r.x
                                && px < r.x + r.w
                                && py >= r.y
                                && py < r.y + r.h
                        })
                        .map(|(id, _)| id.clone());
                }
            }
        } else {
            let commit = drag.active.then(|| (drag.id.clone(), drag.drop.clone()));
            held_pane_drag = None;
            if let Some((source, Some(target))) = commit {
                if source != target {
                    let _ = bridge.rpc(
                        machine,
                        "pane.swap",
                        serde_json::json!({
                            "source_pane_id": source,
                            "target_pane_id": target,
                        }),
                    );
                }
            }
        }
    }
    host.pane_drag = held_pane_drag;
}

/// One pane frame at its herdr rect — hairline emphasis border per
/// `PaneFrameEmphasis` (interaction.md §1: focused gets the stronger
/// hairline, never a full frame; single-pane/zoomed get none),
/// `overflow-hidden`, terminal attach filling the interior.
/// Drag-swap (issue #111 parity): press arms `host.pane_drag` when
/// `can_drag`, the drop-target pane gets the canonical
/// `ring-2 ring-inset ring-primary` (2px primary border), and an
/// active drag suppresses click→operator promotion. Returns the frame
/// rect + pressed flag for the canvas drag machine.
#[allow(clippy::too_many_arguments)]
fn pane_frame(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    pane_view: &state_projections::CanvasPaneView<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    host: &mut TerminalHost,
    can_drag: bool,
) -> (cpui::Rect, bool) {
    use state_projections::PaneFrameEmphasis as Emphasis;
    let theme = ui.theme();
    let pane = pane_view.pane;
    let pane_id = pane.pane_id.clone().unwrap_or_default();
    if pane_id.is_empty() {
        return (cpui::Rect::default(), false);
    }
    let cwd = pane.cwd.clone().unwrap_or_default();

    let pane_key = TerminalHost::pane_key(machine, &pane_id);
    host.ensure(bridge, machine, &pane_id);
    let dead = host.is_dead(&pane_key);
    let dead_reason = host.dead_reason(&pane_key);
    let dark = ui.theme().is_dark();

    // interaction.md §1 / issue #432 hairlines: none → border-0,
    // focused → foreground/15 (dark /30), unfocused → border/40.
    let hairline = match pane_view.emphasis {
        Emphasis::None => None,
        Emphasis::Focused => Some(theme.foreground.alpha(if dark { 0.30 } else { 0.15 })),
        Emphasis::Unfocused => Some(theme.border.alpha(0.4)),
    };
    // Canonical drag-swap render state: the drop-target pane swaps its
    // hairline for `ring-2 ring-inset ring-primary` (2px primary
    // border — inset geometry loss inside `overflow-hidden` is
    // negligible), and an active drag suppresses click→operator
    // promotion (`onClick` never fires mid-drag in the DOM either).
    let drop_target = host
        .pane_drag
        .as_ref()
        .map(|d| d.active && d.drop.as_deref() == Some(pane_id.as_str()))
        .unwrap_or(false);
    let drag_active = host.pane_drag.as_ref().map(|d| d.active).unwrap_or(false);
    let frame_border = if drop_target {
        Some((2.0, crate::tokens::tokens(dark).primary))
    } else {
        hairline.map(|c| (1.0, c))
    };

    let cell = ui
        .column()
        .w(w)
        .h(h)
        .offset(x, y)
        .overflow_hidden()
        .when_some(frame_border, |c, (bw, color)| c.border(bw, color));
    let pane_label = format!("{} pane", pane_title(pane));
    let (_, response) = cell.children_with_response(|ui| {
        // `surface()`'s stack+canvas cannot wrap the offset-positioned
        // cell itself, so the ARIA node rides as a same-bounds canvas
        // sibling inside the cell (#1159 — terminal content AX remains
        // a separate gap).
        ui.stack().w_fill().h_fill().children(|ui| {
            if dead {
                ui.column()
                    .w_fill()
                    .h_fill()
                    .p(8.0)
                    .gap(4.0)
                    .children(|ui| {
                        if !cwd.is_empty() {
                            ui.text(cwd.clone())
                                .text_sm()
                                .text_color(theme.muted_foreground);
                        }
                        ui.text(format!(
                            "terminal closed{}",
                            dead_reason.map(|r| format!(": {r}")).unwrap_or_default()
                        ))
                        .text_sm()
                        .text_color(theme.muted_foreground);
                    });
            } else {
                // The live terminal surface — painted via `App::paint`
                // on the host-assigned custom tag; its bounds drive
                // `measure_host` → the attach-link pty resize.
                ui.column().w_fill().h_fill().children(|ui| {
                    let element = host.mount_element(ui, &pane_key);
                    if element.clicked() && !drag_active {
                        host.activate(bridge, machine, &pane_id);
                    }
                });
            }
            // The ARIA canvas is painted last inside the stack, so it is
            // the topmost hit target across the whole cell — the cell's
            // own response (and the mount element's) never see pointer
            // edges. Its `Response` is therefore the interaction source
            // for activate/context-menu (issue #1181: right-click was
            // dead because `response.secondary_clicked()` could never be
            // true while this sibling shadowed the cell).
            let aria = ui
                .canvas(w, h)
                .aria_role(Role::Button)
                .aria_label(pane_label.clone())
                .paint(|_| {});
            if aria.clicked() {
                host.activate(bridge, machine, &pane_id);
            }
            // `ContextMenuTrigger` — right-click opens the pane context menu
            // anchored at the cell (issue #113 parity). `pane_id` rides along
            // for the items' RPC dispatch.
            if aria.secondary_clicked() {
                *host.ctx_menu.borrow_mut() = Some((aria.rect(), pane_id.clone()));
            }
        });
    });
    let pressed = response.pressed();
    if response.clicked() && !drag_active {
        host.activate(bridge, machine, &pane_id);
    }
    // Drag-swap arming — canonical `draggable` on the pane frame;
    // disabled while zoomed or single-pane (`canDragPanes`).
    if pressed && can_drag {
        if let Some(p) = ui.input().pointer {
            host.pane_drag = Some(crate::terminal_host::PaneDragState {
                id: pane_id.clone(),
                start: p,
                active: false,
                drop: None,
            });
        }
    }
    // `ContextMenuTrigger` — right-click opens the pane context menu
    // anchored at the cell (issue #113 parity). `pane_id` rides along
    // for the items' RPC dispatch.
    if response.secondary_clicked() {
        *host.ctx_menu.borrow_mut() = Some((response.rect(), pane_id.clone()));
    }
    (response.rect(), pressed)
}

/* ------------------------------ right panel --------------------------- */

/// Right-panel left-edge resize handle — the Electron
/// `RightPanelResizeHandle` (`role=separator`): an overlay strip on
/// the panel's left edge (canonical `absolute`, zero layout width)
/// with a 1px line revealed on hover/drag/focus
/// (`group-hover:bg-border`), horizontal-drag to resize (panel sits on
/// the right, so dragging left grows it), ArrowLeft/Right ±16px
/// (Shift ±48px) while focused. Width clamps to `[360, panel_max_w]`
/// per the contract; the value persists on release.
fn panel_resize_handle(ui: &mut Ui<'_>, panel: &mut PanelState, max_w: f32) {
    // Canonical `RightPanelResizeHandle`: `absolute left-0 w-1` (4px)
    // strip; the 1px line sits on the panel's left edge —
    // `group-hover:bg-border`, `group-focus-visible`/`group-active`
    // `bg-primary/60`. Idle it is transparent and the panel's own
    // `border-l` shows through.
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let active = panel.panel_drag.is_some() || panel.panel_handle_focus;
    let line_color = if active {
        t.primary.alpha(0.6)
    } else if panel.panel_handle_hover {
        t.border
    } else {
        t.border.alpha(0.0)
    };
    let ((), response) = ui.stack().w(4.0).h_fill().children_with_response(|ui| {
        ui.column().w_fill().h_fill().children(|ui| {
            ui.column().w_fill().h_fill().items_start().children(|ui| {
                ui.column().w(1.0).h_fill().bg(line_color);
            });
        });
        // Canonical `role="separator"` on the resize handle —
        // `Role::Splitter` is the observed vocabulary for it.
        ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
            .aria_role(Role::Splitter)
            .aria_label("Resize right panel".to_string())
            .paint(|_| {});
    });
    panel.panel_handle_hover = response.hovered();
    panel.panel_handle_focus = response.focused();
    if response.hovered() {
        ui.set_cursor(CursorIcon::ResizeHorizontal);
    }
    if response.clicked() {
        ui.focus(&response);
    }

    // Drag: pointer origin + width at grab; grows as the pointer moves
    // left (TS `startWidth + (startX - clientX)`).
    if let Some(drag) = panel.panel_drag.as_mut() {
        if ui.input().down {
            if let Some((x, _)) = ui.input().pointer {
                panel.panel_width =
                    (drag.start_width + (drag.start_x - x)).clamp(PANEL_MIN_WIDTH, max_w);
            }
        } else {
            panel.panel_drag = None;
            panel.settle_width();
        }
    } else if response.pressed() {
        if let Some((x, _)) = ui.input().pointer {
            panel.panel_drag = Some(PanelDrag {
                start_x: x,
                start_width: panel.panel_width,
            });
        }
    }

    // Keyboard: ArrowLeft grows, ArrowRight shrinks (TS onHandleKeyDown).
    if response.focused() {
        let step = if ui.input().shift { 48.0 } else { 16.0 };
        let keys = ui.input().keys.clone();
        for key in keys {
            let delta = match key {
                Key::Left => step,
                Key::Right => -step,
                _ => continue,
            };
            panel.panel_width = (panel.panel_width + delta).clamp(PANEL_MIN_WIDTH, max_w);
            panel.settle_width();
        }
    }
}

/// Sidebar right-edge resize rail — the Electron `SidebarRail`
/// (`data-sidebar="rail"`): an `absolute` 16px hit strip centered on
/// the sidebar's right edge (zero layout width), `cursor-col-resize`,
/// horizontal drag to resize (dragging right grows it), double-click
/// resets to the default width (`resetSidebarWidth`). The 2px line
/// reveals only on hover/drag (`hover:after:bg-sidebar-border`); the
/// always-visible `border-r` is painted inside the sidebar column
/// itself.
fn sidebar_resize_rail(
    ui: &mut Ui<'_>,
    width: &mut f32,
    drag: &mut Option<PanelDrag>,
    hover: &mut bool,
    shown: f32,
    max_w: f32,
    win_h: f32,
) {
    // `hover:after:bg-sidebar-border` — the scoped sidebar token, not
    // the global `--border` the panel handle uses.
    let line_color = crate::tokens::tokens(ui.theme().is_dark()).sidebar_border;
    let show_line = *hover || drag.is_some();
    // `Place::Exact` — `At` clamps floats FLOAT_GAP inside the window,
    // which would inset a full-height strip; the rail spans `inset-y-0`.
    // The response must live on the inner stack, not the overlay
    // container: `Overlay`-mode responses only match `hot == overlay_id`
    // exactly, and the ARIA `canvas` child always wins the hit — the
    // rail could never report hovered/pressed (#1015 real-op proof).
    let response = ui
        .overlay(cpui::Place::Exact(shown - 8.0, 0.0))
        .children(|ui| {
            let (_, response) = ui.stack().w(16.0).h(win_h).children_with_response(|ui| {
                ui.column().w_fill().h_fill().children(|ui| {
                    ui.column().w_fill().h_fill().items_center().children(|ui| {
                        if show_line {
                            ui.column().w(2.0).h_fill().bg(line_color);
                        }
                    });
                });
                // Canonical `role="separator"` resize rail.
                ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                    .aria_role(Role::Splitter)
                    .aria_label("Resize sidebar".to_string())
                    .paint(|_| {});
            });
            response
        });
    *hover = response.hovered();
    if response.hovered() {
        ui.set_cursor(CursorIcon::ResizeHorizontal);
    }
    // Canonical `<SidebarRail onDoubleClick={resetSidebarWidth}>`.
    if response.double_clicked() {
        *width = SIDEBAR_DEFAULT_WIDTH;
    }
    // Drag: pointer origin + width at grab; dragging right grows the
    // sidebar (it sits on the left, so `x - start_x` is positive).
    if let Some(d) = drag.as_mut() {
        if ui.input().down {
            if let Some((x, _)) = ui.input().pointer {
                *width = (d.start_width + (x - d.start_x)).clamp(SIDEBAR_MIN_WIDTH, max_w);
            }
        } else {
            *drag = None;
        }
    } else if response.pressed() {
        if let Some((x, _)) = ui.input().pointer {
            *drag = Some(PanelDrag {
                start_x: x,
                start_width: *width,
            });
        }
    }
}

/// Canonical narrow-mode panel (`RightPanel.tsx` `narrow` branch):
/// the docked column is replaced by `Sheet side="right"` — a
/// `bg-background/60 backdrop-blur-xs` scrim with light-dismiss over a
/// right-edge `bg-popover` sheet whose width is
/// `min(42vw,28rem)` floored at `min-w-80`, switching to
/// `min(88vw,24rem)` under 760px. The sheet keeps the same tab bar and
/// surface content; the stored docked width does not apply.
fn narrow_panel_sheet(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    bridge: &BridgeHost,
    ctx: WorkspaceCtx<'_>,
    chrome: PanelChrome<'_>,
    router: &mut Router,
) {
    let WorkspaceCtx {
        machine,
        snapshot,
        workspace_id,
    } = ctx;
    let PanelChrome {
        scope,
        dark,
        max_w: panel_max_w,
    } = chrome;
    let (win_w, win_h) = ui.window_size();
    let sheet_w = narrow_sheet_width(win_w);
    // Scrim: `SheetBackdrop` — `backdrop-blur-xs` + `bg-background/60`
    // painted by `App::paint` on `SCRIM_TAG`. A transparent layer on
    // top keeps the light-dismiss press: anywhere on it closes, the
    // canonical `Sheet`/`Dialog` outside-press close.
    ui.overlay(cpui::Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            ui.custom(
                crate::components::sheet::SCRIM_TAG,
                cpui::Sizing::FILL,
                cpui::Sizing::FILL,
                cpui::CustomOptions::new().revision(0),
            );
            let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
            if r.clicked() {
                panel.store.set_panel_open(scope, false);
            }
        });
    });
    ui.overlay(cpui::Place::Exact(win_w - sheet_w, 0.0))
        .children(|ui| {
            // Explicit window height — `h_fill` inside an `Exact` overlay
            // resolves against the overlay's own (unbounded) box, not the
            // window, so the sheet would collapse to content height.
            ui.column().w(sheet_w).h(win_h).children(|ui| {
                ui.stack().w_fill().h_fill().children(|ui| {
                    right_panel(
                        ui,
                        panel,
                        bridge,
                        WorkspaceCtx {
                            machine,
                            snapshot,
                            workspace_id,
                        },
                        PanelChrome {
                            scope,
                            dark,
                            max_w: panel_max_w,
                        },
                        router,
                        Some(sheet_w),
                    );
                    // Canonical `Sheet` exposes `role="dialog"`.
                    ui.canvas(sheet_w, win_h)
                        .aria_role(Role::Dialog)
                        .aria_label("Right panel".to_string())
                        .paint(|_| {});
                });
            });
        });
}

/// `RightPanel` narrow sheet width — `w-[min(42vw,28rem)] min-w-80`
/// (320px floor, 448px cap), `max-[760px]:w-[min(88vw,24rem)]
/// max-[760px]:min-w-0` (384px cap, no floor).
fn narrow_sheet_width(win_w: f32) -> f32 {
    if win_w <= NARROW_SHEET_MOBILE_QUERY {
        (win_w * 0.88).min(384.0)
    } else {
        (win_w * 0.42).clamp(320.0, 448.0)
    }
}

/// Docked right panel — the Electron `RightPanel` column: the 52px
/// chip tab bar (surface icon + title, active accent/ring, close ×,
/// "+" add menu, "Hide panel") over the surface host. Canonical keeps
/// every open surface mounted (hidden when inactive) so scroll and
/// selection survive tab switches; the CPUI mount state lives in
/// `MountCx` and persists the same way, and each wired surface's data
/// pump keeps running while hidden — only the active surface paints.
/// Surfaces without a wired data path show an honest pending state —
/// never fixture data.
fn right_panel(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    bridge: &BridgeHost,
    ctx: WorkspaceCtx<'_>,
    chrome: PanelChrome<'_>,
    router: &mut Router,
    // `Some(w)` renders the panel at a caller-fixed sheet width
    // (narrow `Sheet` mode) instead of the stored/clamped docked
    // width, and skips the docked-only resize handle.
    sheet_w: Option<f32>,
) {
    let WorkspaceCtx {
        machine,
        snapshot,
        workspace_id,
    } = ctx;
    let PanelChrome { scope, dark, max_w } = chrome;
    let state = panel.store.get(scope);
    // Canonical renders the column whenever `isOpen`, including with
    // zero surfaces (the "Open a surface" launcher below).
    if !state.is_open {
        return;
    }
    panel.ensure_cx(dark);
    let theme = ui.theme();
    // See `tab_strip`: canonical accent surfaces use the T3 token,
    // not the engine `accent` (= primary).
    let accent = crate::tokens::tokens(ui.theme().is_dark()).accent;
    // Canonical `bg-primary` drop-insert bar — the real T3 primary.
    let primary = crate::tokens::tokens(ui.theme().is_dark()).primary;
    let active_id = state
        .active_surface_id
        .clone()
        .or_else(|| state.surfaces.first().map(|s| s.id().to_string()));
    let active = state
        .surfaces
        .iter()
        .find(|s| Some(s.id().to_string()) == active_id)
        .cloned();
    // Canonical narrow sheet adds a slim title row above the tab bar —
    // only when `activeSurface` (a strict `activeSurfaceId` match, not
    // the first-surface fallback `active` uses) resolves.
    let narrow_title_surface = if sheet_w.is_some() {
        state
            .active_surface_id
            .as_deref()
            .and_then(|id| state.surfaces.iter().find(|s| s.id() == id))
            .cloned()
    } else {
        None
    };
    // `focusedPane` — the pane scope for `git`/`agent-details`/
    // `checkpoints` add actions (canonical `RightPanel` resolves the
    // layout-focused pane across all snapshot panes, then the view
    // model's `focusedPane`; no `snapshot.focused_pane_id` fallback).
    let focused_pane_id =
        panel_focused_pane(snapshot, workspace_id).and_then(|p| p.pane_id.clone());
    // Canonical `group-hover` × reveal state from last frame's chip
    // hover — `take` resets so a pointer leaving all chips clears it;
    // each chip re-publishes below when hovered.
    // `workspace` — the canonical `RightPanel` surface prop: the
    // workspace this panel scope renders for, resolved from the
    // snapshot by id.
    let workspace = snapshot
        .and_then(|s| s.workspaces.as_deref())
        .and_then(|list| {
            workspace_id
                .and_then(|wid| list.iter().find(|w| w.workspace_id.as_deref() == Some(wid)))
        });
    let hovered_chip = panel.panel_chip_hover.take();
    // Canonical `clampedWidth`: the stored width is never rewritten by
    // the cap — only the painted column clamps, so the panel restores
    // when the window grows back.
    let panel_w = sheet_w.unwrap_or_else(|| panel.panel_width.clamp(PANEL_MIN_WIDTH, max_w));
    // Canonical surface tone differs by chrome: the docked column root
    // is `bg-background` (#000), while the narrow `SheetPopup` surface
    // is `bg-popover` (the frame is a transparent fragment, so the
    // popover token shows through the whole sheet).
    let panel_bg = if sheet_w.is_some() {
        crate::tokens::tokens(dark).popover
    } else {
        theme.background
    };
    // `w(panel_w)` + `min_w(panel_w)`: the docked panel is a fixed-width
    // flex item — canonical `clampedWidth` — so taffy must not shrink it
    // to the surface content's min-content (~534px for the machines
    // fixture) and starve the canvas of its 360px sibling reserve.
    ui.stack()
        .w(panel_w)
        .min_w(panel_w)
        .h_fill()
        .children(|ui| {
            ui.row().h_fill().children(|ui| {
                // Canonical `border-l border-border`: 1px inside the
                // clamped width (border-box) — its own column because cpui
                // borders are uniform-only.
                ui.column().w(1.0).h_fill().bg(theme.border);
                ui.column()
                    .w(panel_w - 1.0)
                    .h_fill()
                    // Canonical `RightPanel` root is `bg-background` (#000), not
                    // the raised `surface`/`card` tone — the panel sits flush on
                    // the inset canvas. Narrow sheet mode uses `bg-popover`
                    // (see `panel_bg`).
                    .bg(panel_bg)
                    .children(|ui| {
                        // Canonical narrow sheet title row — `narrow &&
                        // activeSurface !== null`: a 52px `border-b` strip
                        // with the surface icon (size-3.5 muted) and the
                        // `text-sm font-medium` truncated title.
                        if let Some(surface) = narrow_title_surface.as_ref() {
                            ui.row()
                                .w_fill()
                                .h(52.0)
                                .pl(8.0)
                                .pr(8.0)
                                .gap(6.0)
                                .items_center()
                                .children(|ui| {
                                    icon(
                                        ui,
                                        surface_icon(surface.kind()),
                                        14.0,
                                        theme.muted_foreground,
                                    );
                                    ui.row().w_fill().overflow_hidden().children(|ui| {
                                        ui.text(surface_tab_title(surface, snapshot))
                                            .text_size(14.0)
                                            .font_medium()
                                            .truncate();
                                    });
                                });
                            ui.column().w_fill().h(1.0).bg(theme.border.alpha(0.6));
                        }
                        // Tab bar — canonical 52px row (`--workspace-topbar-height`,
                        // border-b border-border/60): scrollable chip tabs (surface
                        // icon + title, active accent+ring, hover ×), "+" add
                        // `Menu`, "Hide panel" button. On Electron the inline panel
                        // owns the desktop titlebar (`ownsDesktopTitleBar`) — the
                        // CPUI window's drag regions mark the same strip.
                        ui.row()
                            .w_fill()
                            .h(52.0)
                            .pl(8.0)
                            .pr(6.0)
                            .gap(4.0)
                            .items_center()
                            .overflow_hidden()
                            .window_drag()
                            .children(|ui| {
                                // Canonical `ScrollArea` + chevron group (issue
                                // #417): the chip strip scrolls horizontally; while
                                // it overflows, ghost icon-xs chevrons page it by
                                // `max(120, viewport * 0.75)` and the active chip
                                // stays scrolled into view (`scrollIntoView`
                                // nearest). `scroll_tracked` exposes the offset
                                // metrics the canonical `tabScrollState` reads.
                                let tabs_handle = ui.scroll_handle();
                                let (chip_rects, strip) = ui
                                    .scroll_tracked(tabs_handle)
                                    .flex_row()
                                    .w_fill()
                                    .h(28.0)
                                    .items_center()
                                    .gap(4.0)
                                    .children_with_response(|ui| {
                                        let mut rects = Vec::new();
                                        // Drag-reorder render state (canonical HTML5 drag):
                                        // dragged chip at `opacity-50`, 2px primary insert
                                        // bar at the drop index's chip edge.
                                        let drag_render =
                                            panel.panel_chip_drag.as_ref().and_then(|d| {
                                                if d.active {
                                                    Some((d.id.clone(), d.drop))
                                                } else {
                                                    None
                                                }
                                            });
                                        for (index, surface) in state.surfaces.iter().enumerate() {
                                            let sid = surface.id().to_string();
                                            let is_active =
                                                active_id.as_deref() == Some(sid.as_str());
                                            let is_dragged = drag_render
                                                .as_ref()
                                                .map(|(id, _)| id == &sid)
                                                .unwrap_or(false);
                                            let insert_before = drag_render
                                                .as_ref()
                                                .and_then(|(_, d)| *d)
                                                .map(|d| d == index)
                                                .unwrap_or(false);
                                            let title = surface_tab_title(surface, snapshot);
                                            let chip_label = title.clone();
                                            aria_surface(
                                                ui,
                                                Role::ListItem,
                                                &chip_label,
                                                false,
                                                false,
                                                |ui| {
                                                    // Chip — canonical `h-6 min-w-0 shrink-0
                                                    // items-center gap-0.5 rounded-md pl-1 pr-1.5
                                                    // text-xs`: active = `bg-accent` + inset-ring
                                                    // (1px border approx) + foreground; inactive =
                                                    // muted, `hover:bg-accent/60`. Activate
                                                    // region and close are sibling buttons — a
                                                    // Button node speaks for its children, so a
                                                    // nested close would be unreachable (#1162).
                                                    let chip = ui
                                                        .row()
                                                        .h(24.0)
                                                        .items_center()
                                                        .gap(2.0)
                                                        .pl(4.0)
                                                        .pr(6.0)
                                                        .rounded(6.0)
                                                        .border(
                                                            1.0,
                                                            if is_active {
                                                                theme.border
                                                            } else {
                                                                theme.border.alpha(0.0)
                                                            },
                                                        )
                                                        .when(is_active, |r| r.bg(accent))
                                                        .when(!is_active, |r| {
                                                            r.hover(|s| s.bg(accent.alpha(0.6)))
                                                        })
                                                        .when(is_dragged, |r| r.opacity(0.5));
                                                    let mut chip_hovered = false;
                                                    let (_, chip_hit) = chip
                                                        .children_with_response(|ui| {
                                                            let (_, chip_resp) =
                                                                aria_row(
                                                                    ui,
                                                                    Role::Button,
                                                                    &chip_label,
                                                                )
                                                                .h(24.0)
                                                                .items_center()
                                                                .gap(2.0)
                                                                .min_w(0.0)
                                                                .children_with_response(|ui| {
                                                                    // Drop-insert indicator — canonical
                                                                    // `absolute -left-0.5 w-0.5 h-full
                                                                    // bg-primary`: zero-width slot +
                                                                    // negative offset overlays the chip's
                                                                    // left edge without layout space (the
                                                                    // before/after forms coincide except
                                                                    // at the strip end, which follows the
                                                                    // loop below).
                                                                    if insert_before {
                                                                        ui.row()
                                                                            .w(0.0)
                                                                            .h(24.0)
                                                                            .children(|ui| {
                                                                                ui.container(
                                                        cpui::Style::default()
                                                            .w(2.0)
                                                            .h(cpui::Sizing::FILL),
                                                    )
                                                    .offset(-7.0, 0.0)
                                                    .bg(primary)
                                                    .children(|_| {});
                                                                            });
                                                                    }
                                                                    // Inner tab `<button>` — `flex
                                                                    // min-w-0 items-center gap-1.5 px-1.5
                                                                    // py-0.5`: icon size-3.5 + `max-w-36
                                                                    // truncate` text-xs label.
                                                                    ui.row()
                                                                        .items_center()
                                                                        .gap(6.0)
                                                                        .px(6.0)
                                                                        .py(2.0)
                                                                        .children(|ui| {
                                                                            icon(
                                                    ui,
                                                    surface_icon(surface.kind()),
                                                    14.0,
                                                    theme.muted_foreground,
                                                );
                                                                            // `max-w-36 truncate` — cpui
                                                                            // text has no max-width; the
                                                                            // wrapper row clamps layout
                                                                            // and clips (ellipsis is the
                                                                            // recorded diff, same as
                                                                            // tab_strip's max-w-40).
                                                                            ui.row()
                                                                                .max_w(144.0)
                                                                                .overflow_hidden()
                                                                                .children(|ui| {
                                                                                    drop(
                                                            ui.text(title.clone())
                                                                .text_size(12.0)
                                                                .truncate()
                                                                .text_color(if is_active {
                                                                    theme.foreground
                                                                } else {
                                                                    theme.muted_foreground
                                                                }),
                                                        );
                                                                                });
                                                                        });
                                                                });
                                                            // Close `Button size="icon-xs" variant=
                                                            // "ghost"` — 24px box, `XIcon size-3`,
                                                            // `mr-1` wrapper spacing; canonical
                                                            // `opacity-0 group-hover:opacity-100`
                                                            // on inactive chips (active always
                                                            // visible), 24px slot stays mounted so
                                                            // chip width doesn't jump.
                                                            let show_close = is_active
                                                                || hovered_chip.as_deref()
                                                                    == Some(sid.as_str());
                                                            if show_close {
                                                                let close_label =
                                                                    format!("Close {title}");
                                                                let (_, x) = aria_row(
                                                                    ui,
                                                                    Role::Button,
                                                                    &close_label,
                                                                )
                                                                .w(24.0)
                                                                .h(24.0)
                                                                .items_center()
                                                                .justify_center()
                                                                .rounded(4.0)
                                                                .hover(|s| s.bg(theme.muted))
                                                                .children_with_response(|ui| {
                                                                    icon(
                                                                        ui,
                                                                        Icon::X,
                                                                        12.0,
                                                                        theme.muted_foreground,
                                                                    );
                                                                });
                                                                if x.hovered() {
                                                                    ui.set_cursor(
                                                                        CursorIcon::Pointer,
                                                                    );
                                                                }
                                                                if x.clicked() {
                                                                    panel
                                                                        .store
                                                                        .close_surface(scope, &sid);
                                                                }
                                                            } else {
                                                                ui.row().w(24.0).h(24.0);
                                                            }
                                                            // `mr-1` on the close wrapper.
                                                            ui.container(
                                                                cpui::Style::default().w(4.0),
                                                            )
                                                            .children(|_| {});
                                                            if chip_resp.hovered() {
                                                                ui.set_cursor(CursorIcon::Pointer);
                                                            }
                                                            // Press begins a potential drag; the click
                                                            // activate below is suppressed once the drag
                                                            // passes its threshold.
                                                            if chip_resp.pressed() {
                                                                if let Some((x, _)) =
                                                                    ui.input().pointer
                                                                {
                                                                    panel.panel_chip_drag =
                                                                        Some(PanelChipDrag {
                                                                            id: sid.clone(),
                                                                            start_x: x,
                                                                            active: false,
                                                                            drop: None,
                                                                        });
                                                                }
                                                            }
                                                            let dragging = panel
                                                                .panel_chip_drag
                                                                .as_ref()
                                                                .map(|d| d.active)
                                                                .unwrap_or(false);
                                                            if chip_resp.clicked() && !dragging {
                                                                panel
                                                                    .store
                                                                    .activate_surface(scope, &sid);
                                                            }
                                                            chip_hovered = chip_resp.hovered();
                                                        });
                                                    // Publish this frame's chip hover for next
                                                    // frame's × reveal (see `hovered_chip`).
                                                    // `chip_hit` covers the chip's padding and
                                                    // close slot; `chip_resp` the label region.
                                                    if chip_hovered || chip_hit.hovered() {
                                                        panel.panel_chip_hover = Some(sid.clone());
                                                    }
                                                    if chip_hit.hovered() {
                                                        ui.set_cursor(CursorIcon::Pointer);
                                                    }
                                                    // Padding/close-slot presses start the
                                                    // same potential drag the label region
                                                    // does.
                                                    if chip_hit.pressed() {
                                                        if let Some((x, _)) = ui.input().pointer {
                                                            panel.panel_chip_drag =
                                                                Some(PanelChipDrag {
                                                                    id: sid.clone(),
                                                                    start_x: x,
                                                                    active: false,
                                                                    drop: None,
                                                                });
                                                        }
                                                    }
                                                    let chip_dragging = panel
                                                        .panel_chip_drag
                                                        .as_ref()
                                                        .map(|d| d.active)
                                                        .unwrap_or(false);
                                                    if chip_hit.clicked() && !chip_dragging {
                                                        panel.store.activate_surface(scope, &sid);
                                                    }
                                                    // Full-chip rect for the drag state
                                                    // machine — `chip_hit` covers padding +
                                                    // close slot, the union the canonical
                                                    // `draggable` chip occupies.
                                                    rects.push((sid.clone(), chip_hit.rect()));
                                                },
                                            );
                                        }
                                        // Strip-end insert bar (`insertAfter` on the last
                                        // chip has no next sibling to coincide with).
                                        if drag_render
                                            .as_ref()
                                            .and_then(|(_, d)| *d)
                                            .map(|d| d == state.surfaces.len())
                                            .unwrap_or(false)
                                        {
                                            ui.row().w(0.0).h(24.0).children(|ui| {
                                                ui.container(
                                                    cpui::Style::default()
                                                        .w(2.0)
                                                        .h(cpui::Sizing::FILL),
                                                )
                                                .offset(-1.0, 0.0)
                                                .bg(primary)
                                                .children(|_| {});
                                            });
                                        }
                                        rects
                                    });
                                let strip_rect = strip.rect();
                                let metrics = ui.scroll_metrics(tabs_handle);
                                let (overflow, can_left, can_right) = metrics
                                    .map(|m| {
                                        (
                                            m.overflow,
                                            m.offset > 1.0,
                                            m.offset < (m.extent - m.viewport) - 1.0,
                                        )
                                    })
                                    .unwrap_or((false, false, false));
                                panel.panel_tab_rects = chip_rects.into_iter().collect();
                                // Chip drag state machine — one pass per frame:
                                // 4px threshold activation, live insert index from
                                // the pointer's chip (canonical midpoint rule; no
                                // update over the dragged chip itself), release
                                // commit via `moveSurface` with the canonical
                                // post-removal index adjustment. Dropping back on
                                // the dragged chip is a no-op, as is the canonical
                                // `drag === surface.id` guard.
                                let mut held_drag = panel.panel_chip_drag.take();
                                if let Some(drag) = held_drag.as_mut() {
                                    if ui.input().down {
                                        if let Some((x, _)) = ui.input().pointer {
                                            if !drag.active && (x - drag.start_x).abs() > 4.0 {
                                                drag.active = true;
                                            }
                                            if drag.active {
                                                for (idx, surface) in
                                                    state.surfaces.iter().enumerate()
                                                {
                                                    let id = surface.id().to_string();
                                                    if id == drag.id {
                                                        continue;
                                                    }
                                                    if let Some(r) = panel.panel_tab_rects.get(&id)
                                                    {
                                                        if x >= r.x && x < r.x + r.w {
                                                            drag.drop =
                                                                Some(if x < r.x + r.w / 2.0 {
                                                                    idx
                                                                } else {
                                                                    idx + 1
                                                                });
                                                            break;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        let commit =
                                            drag.active.then(|| (drag.id.clone(), drag.drop));
                                        held_drag = None;
                                        if let Some((drag_id, drop)) = commit {
                                            // Canonical fires the move only when
                                            // the drop lands on a non-dragged chip
                                            // — releasing outside the strip or
                                            // back on the dragged chip cancels.
                                            let over_target = ui
                                                .input()
                                                .pointer
                                                .map(|(x, _)| {
                                                    panel.panel_tab_rects.iter().any(|(id, r)| {
                                                        *id != drag_id && x >= r.x && x < r.x + r.w
                                                    })
                                                })
                                                .unwrap_or(false);
                                            if let (Some(insert), true) = (drop, over_target) {
                                                let from = state
                                                    .surfaces
                                                    .iter()
                                                    .position(|s| s.id() == drag_id);
                                                if let Some(from) = from {
                                                    let adjusted = if insert > from {
                                                        insert - 1
                                                    } else {
                                                        insert
                                                    };
                                                    panel
                                                        .store
                                                        .move_surface(scope, &drag_id, adjusted);
                                                }
                                            }
                                        }
                                    }
                                }
                                panel.panel_chip_drag = held_drag;
                                // `scrollIntoView` nearest — the canonical effect
                                // re-runs on `activeSurfaceId` change and when the
                                // strip starts overflowing; last frame's chip rects
                                // + metrics give the minimal delta.
                                if active_id != panel.panel_last_active
                                    || (overflow && !panel.panel_had_overflow)
                                {
                                    panel.panel_scroll_reveal = active_id.clone();
                                }
                                panel.panel_last_active = active_id.clone();
                                panel.panel_had_overflow = overflow;
                                if let Some(aid) = panel.panel_scroll_reveal.clone() {
                                    if let (Some(m), Some(chip)) =
                                        (metrics, panel.panel_tab_rects.get(&aid).copied())
                                    {
                                        let before = chip.x - strip_rect.x;
                                        let after =
                                            (chip.x + chip.w) - (strip_rect.x + strip_rect.w);
                                        let delta = if before < 0.0 {
                                            before
                                        } else if after > 0.0 {
                                            after
                                        } else {
                                            0.0
                                        };
                                        if delta != 0.0 {
                                            let max = (m.extent - m.viewport).max(0.0);
                                            ui.set_scroll_offset(
                                                tabs_handle,
                                                (m.offset + delta).clamp(0.0, max),
                                            );
                                        }
                                        panel.panel_scroll_reveal = None;
                                    }
                                }
                                // Overflow chevron group — canonical renders it
                                // only while the strip overflows; each ghost
                                // icon-xs button pages `max(120, viewport * 0.75)`
                                // and disables at its edge (`TAB_SCROLL_EDGE_
                                // TOLERANCE = 1`).
                                if overflow {
                                    for (dir, enabled, glyph, chev_label) in [
                                        (-1.0_f32, can_left, Icon::ChevronLeft, "Scroll tabs left"),
                                        (
                                            1.0_f32,
                                            can_right,
                                            Icon::ChevronRight,
                                            "Scroll tabs right",
                                        ),
                                    ] {
                                        let (_, chev) = ui
                                            .row()
                                            .w(24.0)
                                            .h(24.0)
                                            .items_center()
                                            .justify_center()
                                            .rounded(6.0)
                                            .when(enabled, |r| r.hover(|s| s.bg(theme.muted)))
                                            .children_with_response(|ui| {
                                                icon(
                                                    ui,
                                                    glyph,
                                                    14.0,
                                                    if enabled {
                                                        theme.muted_foreground
                                                    } else {
                                                        theme.muted_foreground.alpha(0.5)
                                                    },
                                                );
                                            });
                                        if chev.hovered() && enabled {
                                            ui.set_cursor(CursorIcon::Pointer);
                                        }
                                        if enabled && chev.clicked() {
                                            if let Some(m) = metrics {
                                                let step = (m.viewport * 0.75).max(120.0) * dir;
                                                let max = (m.extent - m.viewport).max(0.0);
                                                ui.set_scroll_offset(
                                                    tabs_handle,
                                                    (m.offset + step).clamp(0.0, max),
                                                );
                                            }
                                        }
                                        ui.tooltip(&chev, chev_label);
                                    }
                                }
                                // "+" add-surface — canonical `Menu`/`MenuPopup
                                // align="start"` listing every `AddAction`; the
                                // popup renders as an overlay anchored to this
                                // button's rect (`MountCx::panel_add_menu`).
                                let (_, add) = aria_row(ui, Role::Button, "Add surface")
                                    .w(24.0)
                                    .h(24.0)
                                    .items_center()
                                    .justify_center()
                                    .rounded(6.0)
                                    .hover(|s| s.bg(theme.muted))
                                    .children_with_response(|ui| {
                                        icon(ui, Icon::Plus, 14.0, theme.muted_foreground);
                                    });
                                if add.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                if add.clicked() {
                                    let mut pm = panel.cx.panel_add_menu.borrow_mut();
                                    *pm = if pm.is_some() { None } else { Some(add.rect()) };
                                }
                                // Capture-scenario hook (#1015 §2.6): same
                                // open-state a click would, anchored at the real
                                // "+" rect; consumed once `rect` reports bounds.
                                if panel.cx.panel_add_menu.borrow().is_none()
                                    && panel.cx.capture_action.borrow().as_deref()
                                        == Some("panel-add")
                                {
                                    let r = add.rect();
                                    if r.w > 0.0 && r.h > 0.0 {
                                        *panel.cx.panel_add_menu.borrow_mut() = Some(r);
                                        *panel.cx.capture_action.borrow_mut() = None;
                                    }
                                }
                                // "Hide panel" — `setPanelOpen(scope, false)` keeps
                                // surfaces for reopen.
                                let (_, hide) = aria_row(ui, Role::Button, "Hide panel")
                                    .w(24.0)
                                    .h(24.0)
                                    .items_center()
                                    .justify_center()
                                    .rounded(6.0)
                                    .hover(|s| s.bg(theme.muted))
                                    .children_with_response(|ui| {
                                        // `PanelLeftCloseIcon` size-3.5 — same
                                        // `PanelLeftCloseIcon` size-3.5 — same
                                        // `Icon::PanelLeftClose` approximation
                                        // as the SidebarControl open state.
                                        icon(
                                            ui,
                                            Icon::PanelLeftClose,
                                            14.0,
                                            theme.muted_foreground,
                                        );
                                    });
                                if hide.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                if hide.clicked() {
                                    panel.store.set_panel_open(scope, false);
                                }
                                ui.tooltip(&hide, "Hide panel");
                            });
                        ui.column().w_fill().h(1.0).bg(theme.border.alpha(0.6));

                        // `PanelEmptyState` — zero surfaces: centered "Open a
                        // surface" launcher listing the same `AddAction`s as the
                        // "+" menu (T3 `RightPanelEmptyState`).
                        if state.surfaces.is_empty() {
                            panel_empty_state(ui, panel, scope, focused_pane_id.as_deref());
                            return;
                        }

                        // Keep-mounted semantics: every open surface's data pump
                        // stays live while hidden (canonical keeps all surfaces
                        // mounted); only the active surface paints below.
                        let pump_now = panel.now_ms();
                        for surface in &state.surfaces {
                            match surface.kind() {
                                "machines" => panel.data.ensure_machines(bridge, machine, pump_now),
                                "sessions" => panel.data.ensure_sessions(bridge, machine, pump_now),
                                // `usePaneDiagnostics` mount effect — fires once
                                // per (machine, paneId, isAgent) signature; only
                                // when the pane resolves in the snapshot (the
                                // canonical `paneId === null` early return).
                                "agent-details" => {
                                    if let Some(pane_id) = surface.pane_id() {
                                        let pane = snapshot
                                            .and_then(|s| s.panes.as_ref())
                                            .and_then(|panes| {
                                                panes
                                                    .iter()
                                                    .find(|p| p.pane_id.as_deref() == Some(pane_id))
                                            });
                                        match pane {
                                            Some(p) => {
                                                let is_agent = p
                                                    .agent
                                                    .as_ref()
                                                    .map(|a| !a.is_empty())
                                                    .unwrap_or(false);
                                                panel.data.ensure_agent_details(
                                                    bridge, machine, pane_id, is_agent,
                                                );
                                            }
                                            // `paneId === null` — the canonical
                                            // effect resets every slot.
                                            None => {
                                                panel.data.reset_agent_details(machine, pane_id)
                                            }
                                        }
                                    }
                                }
                                // `WorktreesSurface.load` — one `worktree.list`
                                // per request key; the reload/inflight gates make
                                // the per-frame keep-mounted call a no-op.
                                "worktrees" => panel
                                    .data
                                    .ensure_worktrees(bridge, machine, scope, workspace, snapshot),
                                // `McpSurface` mount effect — refresh while the
                                // status reads `loading`; the store dedups.
                                "mcp" => panel.data.ensure_mcp(bridge, machine, pump_now),
                                // `UsageSurface` mount path — filter readback,
                                // capability probe, store refresh, lazy sections.
                                "usage" => panel.data.ensure_usage(
                                    bridge,
                                    machine,
                                    pump_now,
                                    &panel.cx.named_inputs,
                                ),
                                // `AutomationsSurface` mount path — store refresh
                                // heartbeat, capability probe, lazy runs.
                                "automations" => {
                                    panel.data.ensure_automations(bridge, machine, pump_now)
                                }
                                // `ConversationsSurface` mount path — search
                                // readback, store refresh heartbeat, capability
                                // probe.
                                "conversations" => panel.data.ensure_conversations(
                                    bridge,
                                    machine,
                                    pump_now,
                                    &panel.cx.named_inputs,
                                ),
                                // `SecretsSurface` mount path — input readbacks +
                                // the loading-status refresh effect.
                                "secrets" => panel.data.ensure_secrets(
                                    bridge,
                                    machine,
                                    &panel.cx.named_inputs,
                                ),
                                _ => {}
                            }
                        }

                        // Active surface content.
                        ui.column().w_fill().h_fill().children(|ui| {
                            match active.as_ref().map(|s| s.kind()) {
                                Some("machines") => machines_surface(ui, panel, bridge, machine),
                                Some("sessions") => {
                                    sessions_surface(ui, panel, bridge, machine, scope)
                                }
                                Some("agent-details") => {
                                    let pane_id = active
                                        .as_ref()
                                        .and_then(|s| s.pane_id())
                                        .unwrap_or("")
                                        .to_string();
                                    agent_details_surface(
                                        ui, panel, bridge, machine, snapshot, &pane_id,
                                    );
                                }
                                Some("worktrees") => {
                                    worktrees_surface(ui, panel, scope, workspace);
                                }
                                Some("mcp") => mcp_surface(ui, panel, machine),
                                Some("usage") => usage_surface(ui, panel, machine),
                                Some("automations") => automations_surface(ui, panel, machine),
                                Some("conversations") => conversations_surface(ui, panel, machine),
                                Some("secrets") => secrets_surface(ui, panel, machine),
                                Some(kind) => {
                                    let title =
                                        active.as_ref().map(|s| s.title()).unwrap_or("Surface");
                                    ui.column()
                                        .w_fill()
                                        .h_fill()
                                        .p(16.0)
                                        .gap(8.0)
                                        .children(|ui| {
                                            ui.text(title).text_sm().font_medium();
                                            ui.text(format!(
                                                "{kind} surface — plugin data wiring \
                                             lands with the remaining #1006 slices."
                                            ))
                                            .text_sm()
                                            .text_color(theme.muted_foreground);
                                        });
                                }
                                None => {}
                            }
                        });
                    });
            });
            if sheet_w.is_none() {
                // The resize handle is docked-panel chrome only — the
                // canonical narrow `Sheet` has no drag affordance.
                panel_resize_handle(ui, panel, max_w);
            }
        });

    // Drain component click events — route by the active surface kind:
    // machines Refresh/Probe and sessions row/dialog/binding actions
    // arrive as `click:*` records.
    let events = std::mem::take(&mut panel.cx.events);
    let active_kind = active.as_ref().map(|s| s.kind());
    let now = panel.now_ms();
    for event in events {
        if !event.starts_with("click:") {
            continue;
        }
        if active_kind == Some("sessions") {
            let snapshot = bridge.snapshots.get(machine);
            panel.data.sessions_action(
                bridge,
                SessionsTarget {
                    machine,
                    scope,
                    snapshot,
                    router,
                    current_machine: machine,
                },
                &event,
                now,
            );
        } else if active_kind == Some("worktrees") {
            panel.data.worktrees_action(
                bridge,
                machine,
                scope,
                workspace.and_then(|w| w.workspace_id.as_deref()),
                &event,
                &panel.cx,
            );
        } else if active_kind == Some("mcp") {
            panel.data.mcp_action(bridge, machine, &event, now);
        } else if active_kind == Some("usage") {
            panel.data.usage_action(bridge, machine, &event, now);
        } else if active_kind == Some("automations") {
            panel.data.automations_action(bridge, machine, &event, now);
        } else if active_kind == Some("conversations") {
            panel
                .data
                .conversations_action(bridge, machine, &event, now);
        } else if active_kind == Some("secrets") {
            panel.data.secrets_action(bridge, machine, &event);
        } else {
            panel.data.machines_action(bridge, machine, &event, now);
        }
    }
}

fn add_action_row(
    ui: &mut Ui<'_>,
    store: &mut RightPanelStore,
    scope: &str,
    action: &SurfaceAction,
    menu: bool,
) -> bool {
    let theme = ui.theme();
    // Canonical `hover:bg-accent/60` — T3 accent token, not the
    // engine accent (= primary). Menu rows are `MenuItem`s: full
    // `bg-accent` highlight instead.
    let accent = crate::tokens::tokens(ui.theme().is_dark()).accent;
    let (h, pl, pr, gap, icon_size, text_size, radius) = if menu {
        // `MenuItem`: `size-4 -mx-0.5` icon folds into pl(6)/gap(6).
        (28.0, 6.0, 8.0, 6.0, 16.0, 14.0, 4.0)
    } else {
        (32.0, 10.0, 10.0, 10.0, 16.0, 14.0, 6.0)
    };
    let surface = action.surface.clone();
    let enabled = action.enabled && surface.is_some();
    let action_label = action.label.to_string();
    let mut activated = false;
    let icon_color = if menu {
        theme.muted_foreground.alpha(0.8)
    } else {
        theme.muted_foreground
    };
    // `menu` rows live inside a `Role::Menu` surface — MenuItem; the
    // launcher rows are plain Buttons.
    let role = if menu { Role::MenuItem } else { Role::Button };
    let (_, r) = aria_row(ui, role, &action_label)
        .h(h)
        .w_fill()
        .pl(pl)
        .pr(pr)
        .gap(gap)
        .items_center()
        .rounded(radius)
        .when(enabled, |x| {
            if menu {
                x.hover(|s| s.bg(accent))
            } else {
                x.hover(|s| s.bg(accent.alpha(0.6)))
            }
        })
        .when(!enabled, |x| x.opacity(0.5))
        .disabled(!enabled)
        .children_with_response(|ui| {
            icon(ui, action.icon, icon_size, icon_color);
            ui.text(action.label.to_string())
                .text_size(text_size)
                .text_color(theme.foreground);
        });
    if enabled && r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    if enabled && r.clicked() {
        if let Some(surface) = surface {
            store.open_surface(scope, surface);
        }
        activated = true;
    }
    activated
}

/// `PanelEmptyState` (T3 `RightPanelEmptyState`) — zero open surfaces:
/// centered "Open a surface" heading plus the same `AddAction` rows
/// the "+" menu lists. Scrolls vertically when the window is short.
fn panel_empty_state(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    scope: &str,
    focused_pane: Option<&str>,
) {
    let theme = ui.theme();
    let actions = panel_add_actions(focused_pane);
    // Center the block when it fits; `ui.scroll` keeps the overflow
    // reachable on short windows (canonical `overflow-y-auto`).
    let avail_h = (ui.window_size().1 - HEADER_HEIGHT).max(0.0);
    let content_h = 24.0 * 2.0
        + 20.0
        + 12.0
        + actions.len() as f32 * 32.0
        + (actions.len().saturating_sub(1)) as f32 * 2.0;
    let top_pad = ((avail_h - content_h) / 2.0).max(24.0);
    ui.scroll().w_fill().h_fill().children(|ui| {
        ui.column()
            .w_fill()
            .items_center()
            .pt(top_pad)
            .pb(HEADER_HEIGHT + 24.0)
            .children(|ui| {
                ui.column().w(320.0).gap(12.0).children(|ui| {
                    ui.text("Open a surface")
                        .text_size(14.0)
                        .font_medium()
                        .text_color(theme.foreground)
                        .text_align(cpui::Align::Center)
                        .w_fill();
                    ui.column().w_fill().gap(2.0).children(|ui| {
                        for action in &actions {
                            add_action_row(ui, &mut panel.store, scope, action, false);
                        }
                    });
                });
            });
    });
}

/// The "+" add-surface `Menu`/`MenuPopup` (`align="start"`,
/// `side="bottom"`) — every `AddAction` as a `MenuItem` with icon +
/// label; activation opens the surface through the scope's
/// `RightPanelStore` directly (this popup owns `panel`). The canonical
/// leg renders the popup flush against the trigger's right edge (the
/// start-aligned request collides with the window edge and resolves
/// right-aligned), so the CPUI port anchors `Align::End`.
fn panel_add_menu(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    scope: &str,
    focused_pane: Option<&str>,
    anchor: cpui::Rect,
) {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let menu_state = panel.cx.panel_add_menu.clone();

    // Light-dismiss layer under the popup (same as the other menus).
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if r.clicked() {
            *menu_state.borrow_mut() = None;
        }
    });
    ui.overlay(cpui::Place::Anchored {
        anchor,
        side: cpui::Side::Bottom,
        align: cpui::Align::End,
        // Canonical `MenuPopup sideOffset={6}` on the "+" trigger.
        gap: 6.0,
    })
    .children(|ui| {
        // Canonical `MenuPopup` default width — `min-w-[min(10rem,…)]`:
        // content width with a 160px floor.
        aria_surface(ui, Role::Menu, "Add surface", true, false, |ui| {
            ui.column()
                .min_w(160.0)
                .rounded(8.0)
                .border(1.0, t.dropdown_glass_border)
                .bg(t.dropdown_glass)
                .p(4.0)
                .children(|ui| {
                    for action in panel_add_actions(focused_pane) {
                        if add_action_row(ui, &mut panel.store, scope, &action, true) {
                            *menu_state.borrow_mut() = None;
                        }
                    }
                });
        });
    });
}

/// `machines.surface` — ensure data, build live props, render the
/// ported fixture component through the panel's MountCx.
fn machines_surface(ui: &mut Ui<'_>, panel: &mut PanelState, bridge: &BridgeHost, machine: &str) {
    let now = panel.now_ms();
    panel.data.ensure_machines(bridge, machine, now);
    let props = panel.data.machines_props(machine);
    crate::components::machines_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/// `worktrees.surface` — build the live prop bag and render the
/// ported `WorktreesSurface` component (canonical #114/#333). Data
/// ensure already ran in the keep-mounted pump; `worktrees_props`
/// derives `current`/`loading`/`createDisabled`/confirm gating.
fn worktrees_surface(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    scope: &str,
    workspace: Option<&WorkspaceInfo>,
) {
    let props = panel.data.worktrees_props(scope, workspace);
    crate::components::worktrees_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/// `mcp.surface` — build the live prop bag and render the ported
/// `McpSurface` fixture component (canonical #454 diagnostics).
fn mcp_surface(ui: &mut Ui<'_>, panel: &mut PanelState, machine: &str) {
    let props = panel.data.mcp_props(machine);
    crate::components::mcp_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/// `usage.surface` — build the live prop bag and render the ported
/// `UsageSurface` fixture component (canonical #417 read-only plugin
/// surface; data ensure ran in the keep-mounted pump).
fn usage_surface(ui: &mut Ui<'_>, panel: &mut PanelState, machine: &str) {
    let props = panel.data.usage_props(machine);
    crate::components::usage_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/// `automations.surface` — build the live prop bag and render the
/// ported `AutomationsSurface` fixture component (canonical #362
/// plugin surface; data ensure ran in the keep-mounted pump).
fn automations_surface(ui: &mut Ui<'_>, panel: &mut PanelState, machine: &str) {
    let props = panel.data.automations_props(machine);
    crate::components::automations_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/// `conversations.surface` — build the live prop bag and render the
/// ported `ConversationsSurface` fixture component (canonical #422
/// plugin surface; data ensure ran in the keep-mounted pump).
fn conversations_surface(ui: &mut Ui<'_>, panel: &mut PanelState, machine: &str) {
    let props = panel.data.conversations_props(machine, panel.now_ms());
    crate::components::conversations_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/// `secrets.surface` — build the live prop bag and render the ported
/// `SecretsSurface` fixture component (canonical #939 plugin surface;
/// data ensure ran in the keep-mounted pump).
fn secrets_surface(ui: &mut Ui<'_>, panel: &mut PanelState, machine: &str) {
    let props = panel.data.secrets_props(machine);
    crate::components::secrets_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/// `sessions.surface` — ensure data (the throttled visible-surface
/// pump), build live props (which also runs the expanded row's lazy
/// `show` ensure), render the ported fixture component.
fn sessions_surface(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    bridge: &BridgeHost,
    machine: &str,
    scope: &str,
) {
    let now = panel.now_ms();
    panel.data.ensure_sessions(bridge, machine, now);
    let props = panel.data.sessions_props(bridge, machine, scope);
    crate::components::sessions_surface::render_fixture(ui, &props, &[], &mut panel.cx);
}

/* --------------------- agent-details surface (#922) -------------------- */

/// `AgentDetailsSurface` — the docked "Agent details" tab: the
/// `PaneDetailsDialog` field set as a persistent surface. `pane`/`agent`
/// resolve live from the snapshot each render; diagnostics
/// (`pane.process_info`/`agent.explain`/`agent.read`) come from the
/// `usePaneDiagnostics` port in `SurfaceDataHost`. A closed pane
/// degrades to the canonical `SurfaceEmpty`.
fn agent_details_surface(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    _bridge: &BridgeHost,
    machine: &str,
    snapshot: Option<&SessionSnapshot>,
    pane_id: &str,
) {
    use crate::components::overlay as ov;
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let pane: Option<&PaneInfo> = snapshot
        .and_then(|s| s.panes.as_ref())
        .and_then(|panes| panes.iter().find(|p| p.pane_id.as_deref() == Some(pane_id)));
    let agent: Option<&AgentInfo> = snapshot.and_then(|s| s.agents.as_ref()).and_then(|agents| {
        agents
            .iter()
            .find(|a| a.pane_id.as_deref() == Some(pane_id))
    });
    let Some(pane) = pane else {
        // `SurfaceEmpty` — centered, `px-5 py-8`, `max-w-72`.
        ui.column()
            .w_fill()
            .h_fill()
            .items_center()
            .justify_center()
            .px(20.0)
            .py(32.0)
            .children(|ui| {
                ui.column().w(288.0).items_center().gap(4.0).children(|ui| {
                    ov::text_medium(ui, "Pane unavailable", 14.0, t.foreground);
                    ov::text(
                        ui,
                        "The pane this surface tracks is closed or no longer in the snapshot.",
                        12.0,
                        t.muted_foreground.alpha(0.7),
                    );
                });
            });
        return;
    };
    let is_agent = pane.agent.as_ref().map(|a| !a.is_empty()).unwrap_or(false);
    let diag_key = crate::surface_data::agent_details_key(machine, pane_id);
    // Clone the small diag view so `panel.cx` stays free for the
    // identity icon render below.
    let diag = panel
        .data
        .agent_details_diag(&diag_key)
        .map(|d| AgentDetailsDiagView {
            process_info: d.process_info.clone(),
            process_error: d.process_error.clone(),
            explain: d.explain.clone(),
            recent_output: d.recent_output.clone(),
            output_truncated: d.output_truncated,
        });

    // `overflow-y-auto p-3 gap-3` scroll column.
    ui.scroll().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().gap(12.0).p(12.0).children(|ui| {
            // Header — `AgentStatusBadge` + "{Label} pane details".
            let status = pane.agent_status.clone().unwrap_or_default();
            let (badge_label, badge_color) = match status.as_str() {
                "working" => ("Working", t.primary),
                "blocked" => ("Blocked", t.warning),
                "done" => ("Done", t.success),
                "idle" => ("Idle", t.muted_foreground),
                _ => ("Unknown", t.muted_foreground),
            };
            let known = matches!(status.as_str(), "working" | "blocked" | "done" | "idle");
            ui.row()
                .w_fill()
                .min_w(0.0)
                .gap(8.0)
                .items_center()
                .children(|ui| {
                    // `AgentStatusBadge` — `inline-flex gap-1 text-2xs`
                    // status-colored label led by the sm identity.
                    ui.row().items_center().gap(4.0).children(|ui| {
                        let icon_props = serde_json::json!({
                            "agent": pane.agent.clone().unwrap_or_default(),
                            "status": status,
                            "size": "sm",
                        });
                        crate::components::agent_status::render_identity(
                            ui,
                            &icon_props,
                            &[],
                            &mut panel.cx,
                        );
                        drop(
                            ui.text(badge_label)
                                .text_size(11.0)
                                .text_color(badge_color)
                                .truncate(),
                        );
                    });
                    let heading = if known {
                        format!("{badge_label} pane details")
                    } else {
                        "Pane details".to_string()
                    };
                    drop(
                        ui.text(heading)
                            .text_size(14.0)
                            .font_medium()
                            .text_color(t.foreground)
                            .truncate(),
                    );
                });

            // `SurfaceDetailsSection title="Details"` — first section,
            // no top border.
            ad_section(ui, "Details", true, |ui| {
                ad_field(ui, "machine", Some(machine.to_string()));
                ad_field(ui, "workspace", pane.workspace_id.clone());
                ad_field(ui, "tab", pane.tab_id.clone());
                ad_field(ui, "pane", pane.pane_id.clone());
                ad_field(ui, "terminal", pane.terminal_id.clone());
                ad_field(
                    ui,
                    "title",
                    pane.terminal_title_stripped
                        .clone()
                        .or_else(|| pane.terminal_title.clone())
                        .or_else(|| pane.title.clone()),
                );
                ad_field(ui, "label", pane.label.clone());
                ad_field(ui, "agent", pane.agent.clone());
                ad_field(
                    ui,
                    "agent name",
                    agent
                        .and_then(|a| a.name.clone())
                        .or_else(|| pane.agent_session.as_ref().and_then(|s| s.value.clone())),
                );
                ad_field(ui, "cwd", pane.cwd.clone());
                ad_field(ui, "foreground cwd", pane.foreground_cwd.clone());
                ad_field(
                    ui,
                    "agent session",
                    pane.agent_session.as_ref().map(|s| {
                        format!(
                            "{} {}",
                            s.agent.clone().unwrap_or_default(),
                            s.value.clone().unwrap_or_default()
                        )
                        .trim()
                        .to_string()
                    }),
                );
                ad_field(
                    ui,
                    "scroll",
                    pane.scroll
                        .as_ref()
                        .and_then(|s| s.offset_from_bottom.as_ref())
                        .map(|n| format!("{n} rows above bottom")),
                );
                ad_field(
                    ui,
                    "state seq",
                    agent
                        .and_then(|a| a.state_change_seq.as_ref())
                        .map(|n| n.to_string()),
                );
                ad_field(
                    ui,
                    "completion seq",
                    agent
                        .and_then(|a| a.completion_seq.as_ref())
                        .map(|n| n.to_string()),
                );
                ad_field(
                    ui,
                    "revision",
                    pane.revision.as_ref().map(|n| n.to_string()),
                );
            });

            // `SurfaceDetailsSection title="Process"`.
            ad_section(ui, "Process", false, |ui| {
                let Some(diag) = &diag else {
                    // Diagnostics not yet ensured this frame — the
                    // canonical loading arm until `process_info` lands.
                    ad_loading_rows(ui, "Loading process info", 2);
                    return;
                };
                if let Some(err) = &diag.process_error {
                    ad_note(ui, &format!("process info unavailable: {err}"));
                    return;
                }
                let Some(info) = &diag.process_info else {
                    ad_loading_rows(ui, "Loading process info", 2);
                    return;
                };
                ad_field(
                    ui,
                    "shell pid",
                    info.get("shell_pid").and_then(number_string),
                );
                ad_field(
                    ui,
                    "tty",
                    info.get("tty").and_then(Value::as_str).map(str::to_string),
                );
                if let Some(procs) = info.get("foreground_processes").and_then(Value::as_array) {
                    for p in procs {
                        ad_process_row(ui, p);
                    }
                }
            });

            // `Agent state` — agent panes only (`Boolean(pane?.agent)`).
            if is_agent {
                ad_section(ui, "Agent state", false, |ui| {
                    // Canonical has no explain loading arm — `null`
                    // and `[]` both render the empty note.
                    let explain: &[(String, String)] =
                        diag.as_ref().map(|d| d.explain.as_slice()).unwrap_or(&[]);
                    if explain.is_empty() {
                        ad_note(ui, "no explanation available");
                    } else {
                        for (key, value) in explain {
                            ad_field(ui, key, Some(value.clone()));
                        }
                    }
                    if let Some((output, truncated)) = diag
                        .as_ref()
                        .and_then(|d| d.recent_output.as_ref().map(|o| (o, d.output_truncated)))
                    {
                        let mut text = output.clone();
                        if truncated {
                            text.push_str("\n… (truncated)");
                        }
                        // `<pre class="mt-1 …">` — the mt-1 is a 4px
                        // lead-in above the bordered block.
                        ui.column().w_fill().pt(4.0).children(|ui| {
                            ui.column()
                                .w_fill()
                                .max_h(192.0)
                                .rounded(6.0)
                                .border(1.0, t.border)
                                .bg(t.muted.alpha(0.4))
                                .p(8.0)
                                .children(|ui| {
                                    ui.scroll().w_fill().max_h(176.0).children(|ui| {
                                        drop(
                                            ui.text(text)
                                                .text_size(11.0)
                                                .mono()
                                                .text_color(t.foreground),
                                        );
                                    });
                                });
                        });
                    }
                });
            }
        });
    });
}

/// Diagnostics snapshot the render pass needs — cloned out of
/// `SurfaceDataHost` so `panel.cx` stays usable for the identity icon.
struct AgentDetailsDiagView {
    process_info: Option<Value>,
    process_error: Option<String>,
    explain: Vec<(String, String)>,
    recent_output: Option<String>,
    output_truncated: bool,
}

fn number_string(v: &Value) -> Option<String> {
    v.as_number()
        .map(|n| n.to_string())
        .or_else(|| v.as_str().map(str::to_string))
}

/// `SurfaceDetailsSection` — `border-t border-border/60 pt-3` except
/// the first (`first:border-t-0 first:pt-0`); the hairline is a 1px
/// row per the `surface.rs` convention. Header is a `text-2xs
/// font-medium text-muted-foreground` title in a `min-h-8` row.
fn ad_section(ui: &mut Ui<'_>, title: &str, first: bool, children: impl FnOnce(&mut Ui<'_>)) {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    ui.column().w_fill().children(|ui| {
        if !first {
            ui.row().w_fill().h(1.0).bg(t.border.alpha(0.6));
        }
        ui.column()
            .w_fill()
            .gap(8.0)
            .when(!first, |c| c.pt(12.0))
            .children(|ui| {
                ui.row().w_fill().min_h(32.0).items_center().children(|ui| {
                    drop(
                        ui.text(title.to_string())
                            .text_size(11.0)
                            .font_medium()
                            .text_color(t.muted_foreground),
                    );
                });
                // Section body — canonical `flex flex-col gap-1`.
                ui.column().w_fill().gap(4.0).children(children);
            });
    });
}

/// `PaneDetailsField` — null/empty renders nothing; otherwise
/// `flex min-w-0 gap-3 text-xs` with a `w-44` muted label and a
/// `flex-1 truncate font-mono` value.
fn ad_field(ui: &mut Ui<'_>, label: &str, value: Option<String>) {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return;
    };
    let t = crate::tokens::tokens(ui.theme().is_dark());
    ui.row().w_fill().min_w(0.0).gap(12.0).children(|ui| {
        drop(
            ui.text(label.to_string())
                .text_size(12.0)
                .text_color(t.muted_foreground)
                .w(176.0)
                .truncate(),
        );
        drop(
            ui.text(value)
                .text_size(12.0)
                .mono()
                .text_color(t.foreground)
                .w(Sizing::FILL)
                .truncate(),
        );
    });
}

/// `PaneProcessRow` — `flex gap-2 text-xs`: `w-12` muted tabular pid,
/// `flex-1 truncate font-mono` detail (`cmdline ?? argv.join(" ") ??
/// argv0 ?? name`), `max-w-40` muted cwd (`hidden sm:inline` — shown
/// at panel widths).
fn ad_process_row(ui: &mut Ui<'_>, process: &Value) {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let pid = process
        .get("pid")
        .and_then(number_string)
        .unwrap_or_default();
    let detail = process
        .get("cmdline")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            process
                .get("argv")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            process
                .get("argv0")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| {
            process
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    let cwd = process
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::to_string);
    ui.row().w_fill().min_w(0.0).gap(8.0).children(|ui| {
        drop(
            ui.text(pid)
                .text_size(12.0)
                .text_color(t.muted_foreground)
                .w(48.0)
                .truncate(),
        );
        drop(
            ui.text(detail)
                .text_size(12.0)
                .mono()
                .text_color(t.foreground)
                .w(Sizing::FILL)
                .truncate(),
        );
        if let Some(cwd) = cwd.filter(|c| !c.is_empty()) {
            drop(
                ui.text(cwd)
                    .text_size(12.0)
                    .text_color(t.muted_foreground)
                    .w(160.0)
                    .truncate(),
            );
        }
    });
}

/// `SurfaceNote` (muted) — `text-xs text-muted-foreground`.
fn ad_note(ui: &mut Ui<'_>, text: &str) {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    drop(
        ui.text(text.to_string())
            .text_size(12.0)
            .text_color(t.muted_foreground),
    );
}

/// `SurfaceLoadingRows` — skeleton pill rows (`h-3` pills, cycling
/// `w-3/5`/`w-2/5`/`w-1/2` widths) inside `px-1.5 py-1.5` rows.
fn ad_loading_rows(ui: &mut Ui<'_>, _label: &str, rows: usize) {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    ui.column().w_fill().gap(6.0).children(|ui| {
        for i in 0..rows {
            let w = match i % 3 {
                0 => 0.6,
                1 => 0.4,
                _ => 0.5,
            };
            ui.row()
                .w_fill()
                .px(6.0)
                .py(6.0)
                .gap(8.0)
                .items_center()
                .children(|ui| {
                    ui.row().h(12.0).w(40.0).rounded(6.0).bg(t.skeleton);
                    ui.row()
                        .h(12.0)
                        .w(Sizing::Percent(w as f32))
                        .rounded(6.0)
                        .bg(t.skeleton);
                });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_storage::LocalStorage;
    use crate::settings::NotificationPosition;
    use serde_json::json;

    /// `toast_position` — absent/malformed keys fall back to the
    /// `parseNotificationsSettings` default; a persisted position wins.
    #[test]
    fn toast_position_defaults_and_reads_persisted() {
        let mut s = LocalStorage::in_memory();
        assert_eq!(toast_position(&s), NotificationPosition::TopRight);
        s.set_json(
            crate::settings::NOTIFICATIONS_KEY,
            json!({ "position": "bottom-center" }),
        );
        assert_eq!(toast_position(&s), NotificationPosition::BottomCenter);
        // Unknown vocabulary → default (parse parity).
        s.set_json(
            crate::settings::NOTIFICATIONS_KEY,
            json!({ "position": "middle" }),
        );
        assert_eq!(toast_position(&s), NotificationPosition::TopRight);
        // Non-object payload → default.
        s.set_json(crate::settings::NOTIFICATIONS_KEY, json!("bogus"));
        assert_eq!(toast_position(&s), NotificationPosition::TopRight);
    }
}
