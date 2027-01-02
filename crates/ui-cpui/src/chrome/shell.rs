//! Product shell composition (issue #1006, parent #940, slice D).
//!
//! Composes the app shell — sidebar (machines + workspaces), tabstrip
//! and pane grid — from live [`BridgeHost`] snapshots and [`Router`]
//! state. This is real product state, never fixture data: every row is
//! derived from the latest `session.snapshot` per machine and every
//! activation goes through the same bridge calls the Electron client
//! makes (`select_workspace`, `focus_tab`, `focus_pane`).
//!
//! Pane frames mount the live terminal inside their chrome. The host
//! measures that body and owns input routing and PTY resize.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::lucide::Icon;
use cpui::{accesskit::Role, CursorIcon, IconName, Key, Sizing, Ui};
use protocol_codec::{AgentInfo, PaneInfo, SessionSnapshot};
use serde_json::{Number, Value};
use state_projections::notices::{AttentionTracker, NoticeStore};
use state_projections::{
    derive_workspace, next_pane_in_reading_order, pane_canvas_view, pane_title, panel_focused_pane,
    workspace_title,
};

use crate::bridge_host::{BridgeHost, PaneMessage, RenameTarget, WT_ID_PREFIX};
use crate::components::menu::{context_action, context_menu_place, context_menu_separator, context_menu_style};
use crate::components::notice_toasts::toast_entry_for_notice;
use crate::components::overlay::{
    anchored_avail_h, aria_row, menu_max_w, surface as aria_surface,
};
use crate::components::toast::{now_ms, ToastAutoDismiss, ToastEntry, ToastManager};
use crate::inbox_view::InboxView;
use crate::mount::{MountCx, PaneMenuAnchor, TabMenu};
use crate::right_panel::{scope_key, RightPanelStore, RightPanelSurface};
use crate::router::{Router, ShellRoute};
use crate::startup::{
    CaptureFrame, CaptureOverlayKind, CapturePaneMenuItem, CaptureShell, CaptureTabMenuItem,
    PaneMenuAction, TabMenuAction,
};
use crate::surface_data::{SessionsTarget, SurfaceDataHost};
use crate::terminal_host::{PaneMenu, TerminalHost};
use crate::tokens::{tokens, Raised};
use crate::worktrees::WorktreeIndex;

/// Workspace-view context shared by the shell's grid/menu/panel
/// helpers — `(machine, snapshot, workspace_id)` carried as one unit
/// so the helpers stay under the argument limit.
pub struct WorkspaceCtx<'a> {
    pub machine: &'a str,
    pub snapshot: Option<&'a SessionSnapshot>,
    pub workspace_id: Option<&'a str>,
}

/// Panel chrome parameters shared by `right_panel` and `narrow_panel_sheet`.
pub struct PanelChrome<'a> {
    pub scope: &'a str,
    pub dark: bool,
    pub max_w: f32,
    pub caption_visible: bool,
    /// Fullscreen header reveal progress for the caption cluster
    /// (issue #1567); unused when `caption_visible` is false.
    pub caption_t: f32,
    /// Docked open/close transition progress (issue #1561): the column
    /// width eases 0→1 over the theme motion. The narrow Sheet passes
    /// 1.0 — its own `Ui::fade` already carries the motion.
    pub open_t: f32,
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
const HEADER_HEIGHT: f32 = crate::window_state::PRODUCT_TOPBAR_HEIGHT;
// Pen VkInI and Q4slM. These are shell dimensions in logical pixels.
const CANVAS_PAD: f32 = 8.0;
const PANE_GAP: f32 = 8.0;
const PANE_RADIUS: f32 = 12.0;
const PANE_HEADER_H: f32 = 28.0;
const PANE_BODY_INSET: f32 = 10.0;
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
    /// The Windows caption stays reachable while the pointer crosses the revealed top row.
    fullscreen_header_revealed: bool,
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
    /// In-flight pane split-boundary drag (issue #1264) — set by a
    /// canvas split handle's press, streamed by `pane_grid` while the
    /// primary button stays down.
    split_drag: Option<SplitDrag>,
    /// In-flight pane-scrollbar thumb drag (issue #1398) — set by a
    /// scrollbar strip's thumb press, streamed by `pane_grid` while
    /// the primary button stays down.
    scroll_drag: Option<ScrollDrag>,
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
    /// Workspace-row git badges (Pen KGigE ahead/behind/diff items) —
    /// `rebuildup.git status` per workspace repo, `wsg-` frames through
    /// the same passthrough partition as `wt-`.
    workspace_git: crate::workspace_git::WorkspaceGitIndex,
    /// `equalize_splits` correlation host (issue #1264) — `eqz-`
    /// `layout.export` results fan out `layout.set_split_ratio` calls;
    /// frames arrive through the rpc_result passthrough partition
    /// below, the `cpc-`/`wt-` pattern. `pub` — the app-level chord
    /// dispatch in `product.rs` starts requests on it.
    pub pane_equalize: crate::pane_equalize::PaneEqualize,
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
    /// Live settings surface for the `#/settings` route (issue #1605)
    /// — search query, font draft, machine dialog and correlated
    /// `set-` RPC state; persisted values ride the shared
    /// `LocalStorage` document.
    settings_view: crate::settings_view::SettingsView,
    /// Managed-install update state (issue #1606, standalone contract
    /// #1664/#1667) — background release checks + lifecycle script runs
    /// for the Settings → About "Updates" surface; never touches the
    /// running app except on an explicit apply/rollback click.
    update: crate::update::UpdateStore,
    /// Last frame's update-badge state — the rising edge pushes the
    /// "update available/ready" toast once per transition (issue
    /// #1667: the notification must not require opening Settings).
    update_badge_was: bool,
    capture: Option<CaptureFrame>,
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
    #[cfg(test)]
    panel_chip_activations: usize,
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

/// In-flight pane split-boundary drag (issue #1264) — the CPUI
/// counterpart of herdr's `PaneSplit` chrome drag (`mouse.rs`) and the
/// Electron/GPUI legs' split handles. `origin`/`length`/`pos` are
/// fractions of the canvas content box along `axis_x` (right splits
/// drag on x, down splits on y); `grab_offset` anchors the divider to
/// the press point on the first move; `last_sent` throttles
/// `layout.set_split_ratio` writes to herdr's ~30fps cadence.
struct SplitDrag {
    split_id: String,
    path: Vec<bool>,
    tab_id: String,
    machine: String,
    workspace_id: Option<String>,
    axis_x: bool,
    origin: f32,
    length: f32,
    pos: f32,
    grab_offset: Option<f32>,
    last_sent: Option<Instant>,
}

/// In-flight pane-scrollbar drag (issue #1398) — the CPUI counterpart
/// of herdr's `ClientChromeDrag::PaneScrollbar` (`client/shell/
/// mouse.rs`). Only thumb presses arm this (track presses jump
/// immediately and never drag, matching the `PaneScrollbar` arm
/// condition). `track_top`/`track_h` are the strip's window-space
/// rect captured at press; `grab` is the press offset inside the
/// thumb as a track fraction; `last_sent`/`last_offset` throttle and
/// dedupe `pane.scroll` writes at herdr's 33ms cadence.
struct ScrollDrag {
    pane_key: String,
    track_top: f32,
    track_h: f32,
    grab: f32,
    last_sent: Option<Instant>,
    last_offset: Option<i64>,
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
            panel_chip_hover: None,
            panel_handle_hover: false,
            panel_handle_focus: false,
            panel_chip_drag: None,
            #[cfg(test)]
            panel_chip_activations: 0,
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
            self.cx.tokens = tokens(dark);
            self.cx.dark = dark;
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
            true,
        );

        // `hoveredToasts` — pointer over the frontmost containing card,
        // plus every toast with an in-flight swipe (Web
        // `store.set('hovering', true)` on `pointerdown` pauses
        // auto-dismiss even if the damped drag leaves the card rect).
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
        self.cx.hovered_toasts.extend(
            self.cx
                .toast_swipes
                .iter()
                .filter(|(_, s)| s.is_active())
                .map(|(id, _)| id.clone()),
        );

        let events = std::mem::take(&mut self.cx.events);
        for event in events {
            if let Some(id) = event.strip_prefix("click:Dismiss notification:") {
                self.close_toast(id);
            } else if let Some(id) = event.strip_prefix("swipe-dismiss:") {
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
            crate::update::UpdateStore::start(),
        )
    }

    /// Test constructor — every persisted store is in-memory so
    /// parallel test rigs never share the user's UI-state document
    /// (same isolation contract as `BridgeHost::for_test`).
    pub fn new_for_test() -> Self {
        Self::build(
            PanelState::with_storage(crate::local_storage::LocalStorage::in_memory()),
            crate::local_storage::LocalStorage::in_memory(),
            crate::update::UpdateStore::detached(),
        )
    }

    fn build(
        mut panel: PanelState,
        cards_storage: crate::local_storage::LocalStorage,
        update: crate::update::UpdateStore,
    ) -> Self {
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
            fullscreen_header_revealed: false,
            sidebar_width,
            sidebar_width_saved: sidebar_width,
            sidebar_drag: None,
            sidebar_rail_hover: false,
            split_drag: None,
            scroll_drag: None,
            machine: "local".into(),
            panel,
            toasts: ToastState::new(),
            worktrees: WorktreeIndex::new(),
            workspace_git: crate::workspace_git::WorkspaceGitIndex::new(),
            pane_equalize: crate::pane_equalize::PaneEqualize::default(),
            sidebar_view,
            context_cards: crate::context_card::ContextCardStore::load(cards_storage),
            inbox: InboxView::new(),
            settings_view: crate::settings_view::SettingsView::new(),
            update,
            update_badge_was: false,
            capture: CaptureFrame::from_env(),
        }
    }

    /// ⌘B chord — toggles the sidebar column (and its divider),
    /// persisted like the Electron `SidebarProvider` open flag.
    pub fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
        if !self.sidebar_open {
            self.sidebar_view.close_context_menus();
        }
        self.panel
            .store
            .storage_mut()
            .set_json(SIDEBAR_OPEN_KEY, serde_json::Value::Bool(self.sidebar_open));
    }

    pub(crate) fn focus_sidebar_search(&mut self) {
        if self.sidebar_open && !self.sidebar_view.owns_menu_input() {
            self.sidebar_view.request_search_focus();
        }
    }

    /// Settings-route view state (issue #1605) — the `/`
    /// (`settings.search`) chord requests search focus through here.
    pub(crate) fn settings_view(&mut self) -> &mut crate::settings_view::SettingsView {
        &mut self.settings_view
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

    pub(crate) fn worktree_index(&self) -> &WorktreeIndex {
        &self.worktrees
    }

    pub(crate) fn appearance_mode(&self) -> crate::appearance::AppearanceMode {
        crate::appearance::mode_from_storage(self.panel.store.storage())
    }

    /// Render the whole shell below the topbar.
    pub fn ui(
        &mut self,
        ui: &mut Ui<'_>,
        bridge: &mut BridgeHost,
        router: &mut Router,
        host: &mut TerminalHost,
    ) {
        let rendered = self.render(ui, bridge, router, host);
        self.finish_capture(ui.theme().is_dark(), rendered);
    }

    pub(crate) fn finish_capture(&mut self, dark: bool, rendered: Option<CaptureShell>) {
        if let (Some(capture), Some(rendered)) = (&mut self.capture, rendered) {
            capture.observe(dark, rendered);
        }
    }

    pub(crate) fn render(
        &mut self,
        ui: &mut Ui<'_>,
        bridge: &mut BridgeHost,
        router: &mut Router,
        host: &mut TerminalHost,
    ) -> Option<CaptureShell> {
        let dark = ui.theme().is_dark();
        for (machine, reason) in bridge.settle_workspace_creates(router) {
            self.toasts.push_error(&format!("Could not create workspace on {machine}"), Some(reason.to_owned()));
        }
        // Pending `tab.create` failures land here too (issue #1766) —
        // the strip's "creating" pill disappears the same frame.
        for (machine, reason) in bridge.settle_tab_creates() {
            self.toasts.push_error(&format!("Could not create tab on {machine}"), Some(reason.to_owned()));
        }
        // The tab and pane action menus use the panel context even when the panel is closed.
        self.panel.ensure_cx(dark);
        let (route_machine, route_workspace, is_settings) = match router.route() {
            ShellRoute::Workspace {
                machine,
                workspace_id,
            } => (machine.clone(), workspace_id.clone(), false),
            // Issue #1605: settings is an overlay modal, not a
            // workspace-replacing route — resolve machine/workspace
            // from the route the modal sits on top of.
            ShellRoute::Settings { .. } => match router.main_route() {
                ShellRoute::Workspace {
                    machine,
                    workspace_id,
                } => (machine, workspace_id, true),
                ShellRoute::Settings { .. } => (None, None, true),
            },
        };
        let route = ShellRoute::Workspace {
            machine: route_machine,
            workspace_id: None,
        };
        let machine = self.effective_machine(bridge, &route).to_string();
        self.machine = machine.clone();
        // Surface data pump — rpc_result correlation advances each
        // open surface's store before render reads it. Unclaimed
        // frames split by owner prefix: `wt-` feeds the worktree
        // branch index, the rest (`lnk-` pane links) route through to
        // the terminal host's `frame` pass below.
        let mut passthrough = Vec::new();
        let now = self.panel.now_ms();
        self.panel.data.sync_projects(bridge, &machine, true);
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
        // Checkpoints surface prune — departed/offline machines drop
        // their panel state and pending calls (#1815).
        self.panel.data.checkpoints_sync_machines(bridge);
        let (wt_results, rest): (Vec<_>, Vec<_>) = passthrough
            .into_iter()
            .partition(|f| f.id.starts_with(WT_ID_PREFIX));
        // `cpc-` frames belong to the PaneCopyDialog load; `eqz-`
        // frames belong to the pane-equalize fan-out (issue #1264);
        // the rest (`lnk-` pane links, `ui-` fire-and-forget) route to
        // the terminal host's `frame` pass below.
        let (cpc_results, rest): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|f| f.id.starts_with(crate::pane_copy::CPC_ID_PREFIX));
        let (eqz_results, rest): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|f| f.id.starts_with(crate::pane_equalize::EQZ_ID_PREFIX));
        let (wsg_results, link_results): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|f| f.id.starts_with(crate::workspace_git::WSG_ID_PREFIX));
        // `set-` frames belong to the settings view's correlated calls
        // (`integration.*`, `server.reload_config` — issue #1605); the
        // rest (`lnk-` pane links, `ui-` fire-and-forget) reach the
        // terminal host's `frame` pass below.
        let (set_results, link_results): (Vec<_>, Vec<_>) = link_results
            .into_iter()
            .partition(|f| f.id.starts_with(crate::settings_view::RPC_ID_PREFIX));
        self.settings_view.handle_rpc_results(set_results);
        for frame in eqz_results {
            self.pane_equalize.handle_frame(&frame, bridge);
        }
        self.workspace_git.handle_results(&wsg_results);
        for frame in cpc_results {
            let mut guard = bridge.copy_session.borrow_mut();
            if let Some(session) = guard.as_mut() {
                crate::pane_copy::handle_frame(session, &frame, bridge);
            }
        }
        self.worktrees.handle_results(&wt_results);
        self.worktrees.sync(bridge, &bridge.snapshots);
        self.workspace_git.sync(bridge, &bridge.snapshots);
        // Managed-install update checks — TTL-gated inside the store;
        // a no-op on unmanaged/dev builds (issue #1606).
        self.update.sync();
        let snapshot = if router.workspace_create_pending() { None } else { bridge.snapshots.get(&machine) };
        let focused_workspace = snapshot
            .and_then(|s| s.focused_workspace_id.clone())
            .unwrap_or_default();
        let scope = scope_key(&machine, &focused_workspace);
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
        // Region metrics for the pane-area pixel math (#1015 contract
        // §4): the engine has no percent-offset, so herdr's 0..1 frame
        // fractions resolve against the canvas size derived from the
        // window and the contract chrome widths — re-evaluated per
        // frame, so resizes propagate with no stored state.
        let (win_w, win_h) = ui.window_size();
        let panel_open = {
            let state = self.panel.store.get(&scope);
            self.panel.data.retain_git_panels(&machine, |pane| {
                state.is_open && state.surfaces.iter().any(|s| {
                    s.kind() == "git" && s.pane_id() == Some(pane)
                })
            });
            if !state.surfaces.iter().any(|s| s.kind() == "projects") {
                self.panel.data.sync_projects(bridge, &machine, false);
            }
            // Canonical: the panel renders whenever `isOpen` — zero
            // surfaces shows the "Open a surface" launcher, not nothing.
            state.is_open
        };
        // Canonical `SidebarRail` is `absolute` — zero layout width —
        // so the content column starts at the clamped sidebar width
        // itself (the `border-r` lives inside the border-box width).
        let sidebar_max_w = (win_w - MAIN_CONTENT_MIN_WIDTH).max(SIDEBAR_MIN_WIDTH);
        // Collapse/expand eases the column width over the theme motion
        // (issue #1558): `animate` starts a fresh widget at its target,
        // so launch does not animate, and `motion = 0` snaps instantly.
        // Every downstream width derives from `sidebar_shown`, so the
        // whole row reflows per frame and repaints only in flight.
        let sidebar_open_t = ui.animate("main-sidebar", if self.sidebar_open { 1.0 } else { 0.0 });
        let sidebar_shown =
            self.sidebar_width.clamp(SIDEBAR_MIN_WIDTH, sidebar_max_w) * sidebar_open_t;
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
        // Docked open/close eases the column width over the theme
        // motion (issue #1561), mirroring the sidebar transition
        // (#1558): `panel_block` shrinks the row while the panel
        // column scales with `open_t`, so the whole row reflows per
        // frame and repaints only in flight. Fresh widgets start at
        // their target — no launch animation; `motion = 0` snaps.
        let panel_open_t = ui.animate(
            "right-panel-dock",
            if panel_open && !narrow_panel {
                1.0
            } else {
                0.0
            },
        );
        let panel_block = panel_render_w * panel_open_t;
        let content_w = (win_w - sidebar_block - panel_block).max(0.0);
        // Content column = workspace header + canvas; the canvas pads 8px,
        // so the frame area is what remains.
        let frame_area_w = (content_w - 2.0 * CANVAS_PAD).max(0.0);
        let frame_area_h = (win_h - HEADER_HEIGHT - 2.0 * CANVAS_PAD).max(0.0);
        let sidebar_probe_width = if self.sidebar_open {
            sidebar_shown
        } else {
            SIDEBAR_MIN_WIDTH
        };
        let fullscreen = ui.is_fullscreen();
        let sidebar_header_visible = if fullscreen && cfg!(any(target_os = "macos", windows)) {
            let width = if cfg!(windows) && self.fullscreen_header_revealed {
                win_w
            } else {
                sidebar_probe_width
            };
            ui.window_active()
                && ui.pointer_in_region(cpui::Rect::new(0.0, 0.0, width, HEADER_HEIGHT))
        } else {
            true
        };
        self.fullscreen_header_revealed = fullscreen && sidebar_header_visible;
        let caption_visible = cfg!(windows) && sidebar_header_visible;
        // Fullscreen header reveal eases in/out (issue #1567); outside
        // fullscreen the target is always 1 so the transition never runs.
        let header_t = ui.animate(
            "fullscreen-header",
            if sidebar_header_visible { 1.0 } else { 0.0 },
        );

        // Overlay ownership snapshot (issue #1181): whether a menu,
        // dialog or sheet already owned the pointer when this frame
        // began — taken before the body render below mutates the
        // transient menu/dialog state. The terminal host suppresses
        // presses/keys on this signal while still delivering release
        // edges, so an overlay that *opens* during this pass (e.g. the
        // pane context menu on a right-press) does not swallow the
        // gesture that opened it.
        let rename_open_at_start = bridge.rename.borrow().is_some();
        let overlay_open_at_start = host.ctx_menu.is_some()
            || rename_open_at_start
            || bridge.message.borrow().is_some()
            || ui.is_dialog_open(PANE_MESSAGE_DIALOG)
            || ui.is_dialog_open(crate::components::sessions_surface::SESSION_DIALOG)
            || bridge.tab_rename.borrow().is_some()
            || bridge.copy_session.borrow().is_some()
            || self.panel.cx.pane_menu.borrow().is_some()
            || self.panel.cx.tab_menu.is_some()
            || (self.sidebar_open && self.sidebar_view.owns_menu_input())
            || self.panel.cx.panel_add_menu.borrow().is_some()
            || (panel_open && narrow_panel);
        let ShellView {
            sidebar_open,
            sidebar_width,
            sidebar_drag,
            sidebar_rail_hover,
            split_drag,
            scroll_drag,
            panel,
            inbox,
            context_cards,
            capture,
            ..
        } = self;
        let mut rendered = capture.as_ref().map(|_| CaptureShell {
            machine: machine.clone(),
            canvas: if is_settings { "settings" } else { "loading" },
            workspace_id: None,
            tab_id: None,
            focused_pane_id: None,
            visible_pane_ids: Vec::new(),
            zoomed: false,
            sidebar_open: *sidebar_open,
            right_panel: "closed",
            overlays: Vec::new(),
        });
        // Route-selected `(machine, workspace)` for sidebar row/shelf
        // active state. Canonical `WorkspaceSidebar` reads the same
        // `deriveWorkspace` fallback the header/canvas use, so the
        // default `#/` route still highlights herdr's focused workspace.
        let active_workspace = derive_workspace(snapshot, route_workspace.as_deref())
            .workspace
            .and_then(|ws| ws.workspace_id.as_deref());
        let active_route = active_workspace.map(|ws| (machine.as_str(), ws));
        let mut sidebar_toggle_requested = false;
        ui.row().w_fill().h_fill().children(|ui| {
            // Mount while open *or* mid-collapse — `sidebar_open_t`
            // stays > 0 until the width ease lands, so the column
            // shrinks instead of vanishing on the toggle frame.
            if *sidebar_open || sidebar_open_t > 0.0 {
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
                            &self.workspace_git,
                            inbox,
                            sidebar_shown,
                            confirm_close_ws,
                            header_t,
                            &mut sidebar_toggle_requested,
                            rendered.as_mut(),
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
                    dark,
                    panel_max_w,
                    row_w,
                    narrow_panel,
                    panel_open_t,
                    caption_visible,
                    header_t,
                    frame_area_w,
                    frame_area_h,
                    sidebar_block,
                    split_drag,
                    scroll_drag,
                    router,
                    &self.worktrees,
                    context_cards,
                    rendered.as_mut(),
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
                    dark,
                    panel_max_w,
                    row_w,
                    narrow_panel,
                    panel_open_t,
                    caption_visible,
                    header_t,
                    frame_area_w,
                    frame_area_h,
                    sidebar_block,
                    split_drag,
                    scroll_drag,
                    router,
                    &self.worktrees,
                    context_cards,
                    rendered.as_mut(),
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
            if let Some(shell) = &mut rendered {
                shell.overlay(CaptureOverlayKind::PaneActions, Some(&machine), None);
            }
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
        // The tab strip owns the menu, including its trigger for focus restore.
        if is_settings {
            panel.cx.tab_menu = None;
        }
        if let Some(menu) = panel.cx.tab_menu.clone() {
            tab_context_menu(
                ui,
                bridge,
                WorkspaceCtx {
                    machine: &machine,
                    snapshot,
                    workspace_id: route_workspace.as_deref(),
                },
                &menu,
                &mut panel.cx,
                rendered.as_mut(),
            );
        }
        // Right-panel "+" add-surface menu — anchored below the trigger
        // inside the panel tab bar.
        if !panel.store.get(&scope).is_open {
            *panel.cx.panel_add_menu.borrow_mut() = None;
        }
        let panel_add_trigger = *panel.cx.panel_add_menu.borrow();
        if let Some(trigger) = panel_add_trigger {
            // Canonical `RightPanel` `focusedPane`: layout-focused pane
            // across all snapshot panes, then the view model — no
            // `snapshot.focused_pane_id` fallback.
            let focused = panel_focused_pane(snapshot, route_workspace.as_deref())
                .and_then(|p| p.pane_id.clone());
            if let Some(shell) = &mut rendered {
                shell.overlay(CaptureOverlayKind::AddPanelSurface, Some(&machine), focused.as_deref());
            }
            panel_add_menu(ui, panel, &scope, focused.as_deref(), trigger, router);
        }
        // Pending surface opens recorded by menu items (⋯ surface list,
        // Details…, pane context menu) drain into the scope's store —
        // the menus render without `&mut` store access.
        let pending_surface = bridge.open_surface.borrow_mut().take();
        if let Some(surface) = pending_surface {
            panel.store.open_surface(&scope, surface);
        }
        let menu_opened_with_keyboard = (host.ctx_menu.is_some()
            || self.sidebar_view.owns_menu_input() || panel.cx.tab_menu.is_some())
            && !overlay_open_at_start
            && (ui.input().keys.contains(&Key::ContextMenu)
                || (ui.input().shift && ui.input().keys.contains(&Key::F10)));
        if let Some(mut menu) = host.ctx_menu.take() {
            let view = derive_workspace(snapshot, route_workspace.as_deref());
            let zoomed = view.layout.and_then(|layout| layout.zoomed) == Some(true);
            let target_visible = if zoomed {
                view.focused_pane.and_then(|pane| pane.pane_id.as_deref()) == Some(&menu.pane)
            } else {
                view.tab_panes.iter().any(|pane| pane.pane_id.as_deref() == Some(&menu.pane))
            };
            if !is_settings && menu.machine == machine && target_visible
                && pane_context_menu(ui, bridge, &mut menu, host, zoomed, rendered.as_mut())
            {
                host.ctx_menu = Some(menu);
            }
        }
        // Rename dialog — `RenameDialog` port; `bridge.rename` set by a
        // menu's Rename… item, cleared on submit/cancel.
        {
            let mut rename = bridge.rename.borrow_mut();
            if let Some(target) = rename.as_mut() {
                if let Some(shell) = &mut rendered {
                    shell.overlay(CaptureOverlayKind::Rename, Some(&target.machine), Some(&target.id));
                }
                if rename_dialog(ui, bridge, target, rename_open_at_start) {
                    *rename = None;
                }
            }
        }
        // Pane-message dialog — `PaneMessageDialog` port; `bridge.message`
        // set by the ⋯ menu's Prompt agent…/Send text to pane… item.
        {
            let mut slot = bridge.message.borrow_mut();
            if let Some(message) = slot.as_mut() {
                if let Some(shell) = &mut rendered {
                    shell.overlay(CaptureOverlayKind::PaneMessage, Some(&message.machine), Some(&message.pane_id));
                }
                if pane_message_dialog(ui, bridge, message) {
                    *slot = None;
                }
            } else if ui.is_dialog_open(PANE_MESSAGE_DIALOG) {
                ui.close_dialog(PANE_MESSAGE_DIALOG);
                ui.request_rebuild();
            }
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
        let copy_open = {
            let session = bridge.copy_session.borrow();
            if let (Some(shell), Some(session)) = (&mut rendered, session.as_ref()) {
                shell.overlay(CaptureOverlayKind::PaneCopy, Some(&session.dialog.machine), Some(&session.dialog.pane_id));
            }
            session.is_some()
        };
        if copy_open {
            crate::pane_copy::render_overlay(ui, &bridge.copy_session);
        }
        // The expanded sidebar places its trigger beside the Capsule.
        // Keep a trigger in the window chrome when the sidebar is closed.
        if sidebar_header_visible && !self.sidebar_open {
            let controls_left = if cfg!(target_os = "macos") { 90.0 } else { 12.0 };
            let trigger_x = controls_left + 1.0;
            let size = crate::sidebar::header_control_size();
            let trigger_y = (HEADER_HEIGHT - size) / 2.0;
            ui.overlay(cpui::Place::At(trigger_x, trigger_y)).children(|ui| {
                sidebar_toggle_requested = crate::sidebar::sidebar_trigger(ui, false);
            });
        }
        if sidebar_toggle_requested {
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
        host.set_appearance_mode(self.appearance_mode());
        // `herdr-t3:settings:terminal` — same live settings read; the
        // host pushes font family/size, line height, the scrollback
        // cap and `copyOnSelect` onto every mount, change-gated so
        // unchanged settings never reflow a pane (issue #1605; the
        // attach gates selection-commit clipboard writes on
        // `copyOnSelect`, issue #440/#1181).
        let terminal_settings = self
            .panel
            .store
            .storage()
            .get_json(crate::settings::TERMINAL_KEY)
            .and_then(|v| v.as_object().cloned())
            .map(|m| crate::settings::parse_terminal_settings(&m))
            .unwrap_or_else(|| crate::settings::TERMINAL_DEFAULTS.clone());
        host.set_terminal_settings(&terminal_settings);
        host.overlay_open = overlay_open_at_start || menu_opened_with_keyboard || router.workspace_create_pending();
        // Keyboard-focus hint (issue #1225): the canvas's layout-focused
        // pane — `panel_focused_pane` is the same derivation the
        // right-panel `focusedPane` uses. `None` on the settings route
        // or when no pane holds layout focus, so terminal keys stay
        // unowned rather than landing on a stale mount.
        let layout_focus = if is_settings || router.workspace_create_pending() {
            None
        } else {
            panel_focused_pane(snapshot, route_workspace.as_deref())
                .and_then(|p| p.pane_id.clone())
                .map(|pane_id| (machine.clone(), pane_id))
        };
        host.frame(ui, bridge, link_results, layout_focus);

        // Settings modal (issue #1605): the `#/settings` route keeps
        // the workspace mounted underneath and floats the settings
        // surface as a centered dialog — dimmed scrim, Escape /
        // scrim-click / × close, focus trapped inside — matching the
        // Electron `SettingsModal` overlay instead of replacing the
        // content column. Declared after the menus so it paints above
        // them; toasts still land on top.
        if is_settings {
            if !ui.is_dialog_open(crate::settings_view::SETTINGS_DIALOG_KEY) {
                ui.open_dialog(crate::settings_view::SETTINGS_DIALOG_KEY);
            }
            let (win_w, win_h) = ui.window_size();
            // `max-w-[72rem] max-h-[60rem]` (SettingsModal.tsx) capped
            // by the window minus floating gaps.
            let modal_w = 1152.0_f32.min((win_w - 2.0 * cpui::FLOAT_GAP).max(0.0));
            let modal_h = 960.0_f32.min((win_h - 2.0 * cpui::FLOAT_GAP).max(0.0));
            let open_t = ui.fade("settings-modal", true);
            let t = crate::tokens::tokens(dark);
            let style = crate::components::overlay::glass_surface(t, 16.0)
                .w(modal_w)
                .h(modal_h)
                .shadow(40.0, 24.0, t.overlay_shadow)
                .opacity(open_t)
                .offset(0.0, (1.0 - open_t) * 8.0);
            let shown = ui.dialog_content(
                crate::settings_view::SETTINGS_DIALOG_KEY,
                "Settings",
                cpui::Place::Center,
                style,
                t.scrim.alpha(t.scrim.a * open_t),
                |ui| {
                    self.settings_view.render(
                        ui,
                        router,
                        bridge,
                        self.panel.store.storage_mut(),
                        &self.update,
                    )
                },
            );
            if shown.is_none() {
                // Escape or a scrim click dismissed the dialog — leave
                // the settings route for the workspace beneath it.
                router.close_settings();
            }
            if let Some(shell) = rendered.as_mut() {
                // The modal is the visible surface; the workspace
                // canvas keeps rendering beneath the scrim.
                shell.canvas = "settings";
                shell.overlay(CaptureOverlayKind::Settings, Some(&machine), None);
            }
        } else {
            // Route left settings by another path (× button, ⌘,,
            // palette) — release the dialog registrations so no
            // invisible modal keeps owning input, including a nested
            // machine dialog.
            if ui.is_dialog_open(crate::settings_view::SETTINGS_DIALOG_KEY) {
                ui.close_dialog(crate::settings_view::SETTINGS_DIALOG_KEY);
            }
            if ui.is_dialog_open(crate::settings_view::MACHINE_DIALOG_KEY) {
                ui.close_dialog(crate::settings_view::MACHINE_DIALOG_KEY);
            }
        }

        // Toast overlay last — window-absolute `Place::At` positions
        // land above every route, like the app-level `NoticeToasts`.
        // The stack position is the persisted notifications setting
        // (`useNotificationPosition` parity): read through the shared
        // `LocalStorage` each frame so a settings write applies live.
        // Inbox failure notices → toast pipeline (`pushNotice` parity).
        for (title, body) in self.inbox.take_notices() {
            self.toasts.push_error(&title, body);
        }
        // Focus-intent RPC failures (issue #1637) — the overlay already
        // reverted to remote truth; the toast is the explicit failure
        // surface (`pushNotice` parity, not `machine_errors`).
        for (machine, msg) in bridge.drain_focus_errors() {
            self.toasts
                .push_error(&format!("Focus change failed on {machine}"), Some(msg));
        }
        // Context-card `runScript` `pushNotice` outcomes.
        for (kind, title, body) in self.panel.data.take_card_notices() {
            let kind = match kind {
                "info" => state_projections::notices::NoticeKind::Info,
                _ => state_projections::notices::NoticeKind::Error,
            };
            self.toasts.push_notice(kind, &title, body);
        }
        // Update notification (issue #1667): the badge rising edge —
        // staged-ready beats merely-available — pushes one toast per
        // transition so the user learns about the update without
        // opening Settings → About. Re-arms when the flag clears.
        {
            let snap = self.update.snapshot();
            let badge = snap.badge();
            if badge && !self.update_badge_was {
                let (title, body) = if snap.update_ready {
                    let name = snap
                        .status
                        .pending
                        .as_ref()
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| "an update".to_string());
                    (
                        "hoxay update ready".to_string(),
                        Some(format!(
                            "{name} is staged — open Settings → About to apply."
                        )),
                    )
                } else {
                    let name = snap
                        .latest
                        .as_ref()
                        .map(|l| l.name.clone())
                        .unwrap_or_else(|| "a new release".to_string());
                    (
                        "hoxay update available".to_string(),
                        Some(format!(
                            "{name} is available — open Settings → About."
                        )),
                    )
                };
                self.toasts
                    .push_notice(state_projections::notices::NoticeKind::Info, &title, body);
            }
            self.update_badge_was = badge;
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
        rendered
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
    let (data, width) = icon.strokes();
    ui.stroke_icon(data, width, size, color);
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
pub(crate) fn surface_icon(kind: &str) -> Icon {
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
    match surface_tab_scope(surface, snapshot) {
        Some(pane) => format!("{} · {pane}", surface.title()),
        None => surface.title().into(),
    }
}

fn surface_tab_scope(surface: &RightPanelSurface, snapshot: Option<&SessionSnapshot>) -> Option<String> {
    if !matches!(surface.kind(), "git" | "agent-details") {
        return None;
    }
    surface.pane_id().map(|pid| {
        snapshot
            .and_then(|s| s.panes.as_ref())
            .and_then(|panes| panes.iter().find(|p| p.pane_id.as_deref() == Some(pid)))
            .map(pane_title)
            .unwrap_or_else(|| pid.to_string())
    })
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

/// Content region: workspace header and canvas beside the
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
    dark: bool,
    panel_max_w: f32,
    row_w: f32,
    narrow_panel: bool,
    // Docked right-panel open transition progress (issue #1561) —
    // drives the panel column's mount/width while the ease is in
    // flight; 0 when the panel is closed or in narrow Sheet mode.
    panel_open_t: f32,
    caption_visible: bool,
    // Fullscreen header reveal transition progress (issue #1567) —
    // fades the Windows caption buttons with the sidebar header.
    header_t: f32,
    frame_area_w: f32,
    frame_area_h: f32,
    // Window x of the content column — the canvas content box (inside
    // `CANVAS_PAD`) starts `CANVAS_PAD` right of it; split handles and
    // drag pointer math need the absolute origin.
    canvas_origin_x: f32,
    // In-flight pane split-boundary drag shared with `pane_grid`.
    split_drag: &mut Option<SplitDrag>,
    // In-flight pane-scrollbar drag shared with `pane_grid`.
    scroll_drag: &mut Option<ScrollDrag>,
    router: &mut Router,
    worktrees: &WorktreeIndex,
    context_cards: &mut crate::context_card::ContextCardStore,
    mut rendered: Option<&mut CaptureShell>,
) {
    let snapshot = if router.workspace_create_pending() { None } else { snapshot };
    // `ContextCardTrigger` anchor rect — written by the header, read by
    // the card render below (the popover-mode anchor).
    let trigger_rect_cell = std::cell::Cell::new(None::<cpui::Rect>);
    // `panel_open_t > 0` covers the docked-open state *and* the
    // collapse/expand ease in flight — window-control grouping must
    // not pop while the column is still shrinking (#1561).
    let docked_panel = panel_open_t > 0.0;
    // Caption controls share the fullscreen header reveal ease —
    // `caption_visible` is the target state; `header_t` is its progress.
    let caption_t = if caption_visible { header_t } else { 0.0 };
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
            // Issue #1605: the `#/settings` route keeps this workspace
            // mounted — the settings surface floats above as a modal
            // rendered by the caller, not a panel swap.
            workspace_header(
                ui,
                bridge,
                machine,
                snapshot,
                workspace_id,
                worktrees,
                context_cards,
                panel,
                scope,
                frame_area_w + 2.0 * CANVAS_PAD,
                caption_t > 0.0 && !docked_panel,
                caption_t,
                &trigger_rect_cell,
            );
            {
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
                        canvas_origin_x,
                        split_drag,
                        scroll_drag,
                        router,
                        &panel.cx,
                        rendered.as_deref_mut(),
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
        // `panel_open_t > 0` keeps the docked column mounted through
        // its collapse ease instead of unmounting on the toggle frame
        // (#1561); the narrow Sheet keeps its `is_open` gate — its own
        // fade/slide carries the transition.
        if state.is_open || (panel_open_t > 0.0 && !narrow_panel) {
            if let Some(shell) = rendered {
                shell.right_panel = if narrow_panel { "sheet" } else { "docked" };
            }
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
                        caption_visible: false,
                        caption_t: 1.0,
                        open_t: 1.0,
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
                        caption_visible: caption_visible && docked_panel,
                        caption_t,
                        open_t: panel_open_t,
                    },
                    router,
                    None,
                );
            }
        }
    });
}

/// Pen QNJRq workspace chrome: breadcrumb and tab switch on the
/// left and the two panel controls on the right.
#[allow(clippy::too_many_arguments)]
fn workspace_header(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    snapshot: Option<&SessionSnapshot>,
    workspace_id: Option<&str>,
    worktrees: &WorktreeIndex,
    context_cards: &mut crate::context_card::ContextCardStore,
    panel: &mut PanelState,
    scope: &str,
    header_w: f32,
    caption_visible: bool,
    caption_t: f32,
    trigger_rect_out: &std::cell::Cell<Option<cpui::Rect>>,
) {
    let theme = ui.theme();
    let fullscreen = ui.is_fullscreen();
    let view = derive_workspace(snapshot, workspace_id);
    let (win_w, _) = ui.window_size();
    let t = crate::tokens::tokens(theme.is_dark());
    let panel_open = panel.store.get(scope).is_open;
    let cx = &mut panel.cx;
    let machine_label = bridge
        .machines
        .iter()
        .find(|m| m.id.as_deref() == Some(machine))
        .and_then(|m| m.label.clone().or_else(|| m.id.clone()))
        .unwrap_or_else(|| machine.to_string());

    ui.row()
        .w_fill()
        .h(HEADER_HEIGHT)
        // Canonical header is `min-w-0` + truncating children: a clipped
        // row reports zero min-content to the layout engine, so the
        // canvas column can reach the panel contract's 360px reserve.
        .min_w(0.0)
        .overflow_hidden()
        .bg(t.sidebar)
        .pl(CANVAS_PAD)
        .pr(if caption_visible { 0.0 } else { CANVAS_PAD })
        .gap(12.0)
        .items_center()
        // Window-drag region: empty header areas move the window;
        // widgets inside keep their presses.
        .when(!fullscreen, |row| row.window_drag())
        .children(|ui| {
            if let (Some(ws), Some(_active_tab)) = (view.workspace, view.active_tab) {
                // WorkspaceBreadcrumb — machine › wsDisplay.
                let ws_id = ws.workspace_id.as_deref().unwrap_or("");
                let branch = worktrees.branch(machine, ws_id);
                let ws_display = workspace_title(ws, branch);
                let caption_slot = if caption_visible { 138.0 + 12.0 } else { CANVAS_PAD };
                let header_budget = (header_w - CANVAS_PAD - 60.0 - 24.0 - caption_slot).max(0.0);
                let breadcrumb_cap = (header_budget - 148.0)
                    .clamp(0.0, if win_w >= 768.0 { 256.0 } else { 144.0 });
                let breadcrumb_w = ui.row()
                    .h(32.0)
                    .px(12.0)
                    .gap(8.0)
                    .max_w(breadcrumb_cap)
                    .items_center()
                    .rounded(16.0)
                    .bg(t.control_bg)
                    .border(1.0, t.border)
                    .overflow_hidden()
                    .children(|ui| {
                        ui.text(machine_label.clone())
                            .text_size(13.0)
                            .font_medium()
                            .text_color(theme.muted_foreground);
                        ui.text("/")
                            .text_size(13.0)
                            .font_medium()
                            .text_color(theme.muted_foreground);
                        ui.text(ws_display)
                            .truncate()
                            .text_size(13.0)
                            .font_medium()
                            .text_color(theme.foreground);
                        (ui.available_width() + 24.0).min(breadcrumb_cap)
                    });

                let tabs_w = (header_budget - breadcrumb_w).max(0.0);
                ui.row().w(tabs_w).items_center().children(|ui| {
                    tab_strip(ui, bridge, machine, ws_id, &view, cx, tabs_w);
                });

                ui.row()
                    .h(32.0)
                    .p(2.0)
                    .gap(2.0)
                    .rounded(16.0)
                    .bg(t.control_bg)
                    .border(1.0, t.border)
                    .items_center()
                    .children(|ui| {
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
                            .when(card_open, |row| {
                                row.style(Raised::Tab.surface(cpui::Style::row(), t))
                            })
                            .w(26.0)
                            .h(26.0)
                            .items_center()
                            .justify_center()
                            .rounded(13.0)
                            .when(card_enabled && !card_open, |r| r.hover(|s| s.bg(theme.muted)))
                            .when(!card_enabled, |r| r.opacity(0.5))
                            .disabled(!card_enabled);
                        let (_, card_resp) = card_row.children_with_response(|ui| {
                            icon(ui, Icon::MessageSquareText, 16.0, theme.muted_foreground);
                        });
                        if card_enabled && card_resp.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                            header_tooltip(ui, card_resp.rect(), "Context");
                        }
                        if card_enabled && card_resp.clicked() {
                            context_cards.toggle(&card_scope);
                        }
                        // Stash the trigger rect for the card's popover-mode
                        // anchor (`contextCardStore.anchors` analog — the TS
                        // registers the element; cpui passes rects).
                        trigger_rect_out.set(Some(card_resp.rect()));

                        let (_, panel_button) = aria_row(ui, Role::Button, "Toggle right panel")
                            .when(panel_open, |row| {
                                row.style(Raised::Tab.surface(cpui::Style::row(), t))
                            })
                            .w(26.0)
                            .h(26.0)
                            .items_center()
                            .justify_center()
                            .rounded(13.0)
                            .when(!panel_open, |row| row.hover(|style| style.bg(t.accent)))
                            .children_with_response(|ui| {
                                icon(ui, Icon::PanelRight, 16.0, theme.muted_foreground)
                            });
                        if panel_button.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        ui.tooltip(&panel_button, "Toggle right panel");
                        if panel_button.clicked() {
                            panel.store.set_panel_open(scope, !panel_open);
                            ui.request_repaint();
                        }
                    });
            } else if caption_visible {
                ui.row().w_fill().min_w(0.0);
            }
            if caption_visible {
                caption_buttons(ui, caption_t);
            }
        });
}

/// Focused pane overflow order: splits/swap/focus-next/close/zoom/rename/message/
/// Details…/panel surfaces/Close tab. Anchored `side=Bottom,
/// align=End` below the trigger rect.
fn pane_actions_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    snapshot: Option<&SessionSnapshot>,
    workspace_id: Option<&str>,
    anchor: PaneMenuAnchor,
    cx: &mut MountCx,
) {
    let closing = anchor.closing;
    let view = derive_workspace(snapshot, workspace_id);
    let focused = view.focused_pane.and_then(|p| p.pane_id.clone());
    let pane_count = view.tab_panes.len();
    let zoomed = view.layout.and_then(|l| l.zoomed) == Some(true);
    let m = machine.to_string();
    let t = cx.tokens;
    let menu_max_h = anchored_avail_h(ui, anchor.rect, cpui::FLOAT_GAP);
    let menu_w = menu_max_w(ui);
    // Fade in on open, out on `closing` (issue #1552 / #1586);
    // reduce-motion snaps via theme.motion = 0.
    let open_t = ui.fade("pane-actions-menu", !closing);
    if closing && open_t <= 0.0 {
        *cx.pane_menu.borrow_mut() = None;
        return;
    }

    // Outside-press dismissal: a full-window layer under the menu swallows
    // the first press anywhere off the panel and closes the dropdown —
    // the canonical `DropdownMenu` light-dismiss behavior. During the
    // exit fade the layer is skipped so that press reaches the UI
    // beneath (the Web `data-ending-style:pointer-events-none` contract);
    // the fading panel itself still owns its bounds.
    if !closing {
        ui.overlay(cpui::Place::Fill).children(|ui| {
            let (_, r) = ui.column().w_fill().h_fill().children_with_response(|_| {});
            if r.clicked() {
                if let Some(slot) = cx.pane_menu.borrow_mut().as_mut() {
                    slot.closing = true;
                }
            }
        });
    }
    // Pen `dropdown-glass` elevation: the float carries the material so
    // the scroll clip cannot cut the shadow (`floating_glass_style`).
    // `inert` during the exit fade: the panel still paints but takes no
    // pointer or focus input, so the press after a choice reaches the UI
    // beneath (issue #1404).
    ui.overlay(cpui::Place::Anchored {
        anchor: anchor.rect,
        side: cpui::Side::Bottom,
        align: cpui::Align::End,
        gap: cpui::FLOAT_GAP,
    })
    .inert(closing)
    .style(
        cpui::Style::column()
            .rounded(8.0)
            .backdrop_blur(16.0)
            .shadow(24.0, 8.0, t.overlay_shadow)
            .opacity(open_t),
    )
    .children(|ui| {
        // Canonical `DropdownMenuContent width="content"` — `w-max
        // min-w-0` shrink to the widest item, capped by the viewport
        // with the scrollable `max-h-(--available-height)
        // overflow-y-auto p-1` body (#1217).
        aria_surface(ui, Role::Menu, "Pane actions", true, false, |ui| {
        ui.scroll()
            .max_h(menu_max_h)
            .max_w(menu_w)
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
                    if enabled && !closing && r.clicked() {
                        if let Some(f) = on_click {
                            f();
                        }
                        if let Some(slot) = menu_state.borrow_mut().as_mut() {
                            slot.closing = true;
                        }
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
                let rename = |kind: &'static str, id: String, label: String| {
                    let rn = bridge.rename.clone();
                    let target = RenameTarget { kind, id, label, machine: m.clone(), return_focus: None };
                    Box::new(move || {
                        *rn.borrow_mut() = Some(target);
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
                    next_pane_in_reading_order(&panes, view.layout, Some(fid_str)).map(|np| {
                        // Issue #1637: `focus_pane` records the local
                        // intent — focus repaints next frame.
                        let (m, np) = (m.clone(), np);
                        Box::new(move || bridge.focus_pane(&m, &np)) as Box<dyn FnOnce()>
                    })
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
                item(
                    ui,
                    Icon::Eraser,
                    "Clear pane",
                    focused.is_some(),
                    true,
                    Some(rpc("pane.clear", serde_json::json!({"pane_id":fid}))),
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
                // Edit scrollback (issue #1280) — `pane.edit_scrollback`
                // opens $EDITOR on a scrollback snapshot as an overlay
                // pane; the ⋯ menu's target is already the focused pane.
                item(
                    ui,
                    Icon::ScrollText,
                    "Edit scrollback",
                    focused.is_some(),
                    false,
                    Some(rpc(
                        "pane.edit_scrollback",
                        serde_json::json!({"pane_id":fid}),
                    )),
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
                        let (pid, agent, machine) = (pid.clone(), agent.clone(), m.clone());
                        (
                            if is_agent {
                                "Prompt agent…"
                            } else {
                                "Send text to pane…"
                            },
                            Some(Box::new(move || {
                                PaneMessage::open(&msg, pid, agent, machine);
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
    .style(
        cpui::Style::column()
            .rounded(6.0)
            .backdrop_blur(16.0)
            .shadow(24.0, 8.0, t.overlay_shadow),
    )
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

/// Pen tab context menu mN2PG. Mouse and keyboard share the same action list.
fn tab_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    ctx: WorkspaceCtx<'_>,
    menu: &TabMenu,
    cx: &mut MountCx,
    rendered: Option<&mut CaptureShell>,
) {
    let view = derive_workspace(ctx.snapshot, ctx.workspace_id);
    let Some(index) = view
        .tabs
        .iter()
        .position(|tab| tab.tab_id.as_deref() == Some(menu.tab.as_str()))
        .filter(|_| menu.machine == ctx.machine)
    else {
        cx.tab_menu = None;
        return;
    };
    let selected = view.active_tab.and_then(|tab| tab.tab_id.as_deref()) == Some(menu.tab.as_str());
    let t = cx.tokens;
    let open_t = ui.fade("tab-context-menu", true);
    let style = context_menu_style(t).opacity(open_t);
    // Outside presses dismiss the menu without reaching a pane.
    ui.overlay(cpui::Place::Fill).children(|ui| {
        ui.column().w_fill().h_fill().children_with_response(|_| {});
    });
    let actions = [
        (TabMenuAction::Focus, "Focus tab", Icon::MousePointerClick, !selected),
        (TabMenuAction::Rename, "Rename…", Icon::Pencil, true),
        (TabMenuAction::MoveLeft, "Move left", Icon::ChevronLeft, index > 0),
        (TabMenuAction::MoveRight, "Move right", Icon::ChevronRight, index + 1 < view.tabs.len()),
        (TabMenuAction::Close, "Close tab", Icon::X, true),
    ];
    let mut items = Vec::new();
    // The tab menu unmounts on close — no exit fade — so the panel
    // stays interactive for its whole lifetime.
    let popup = ui.context_menu_content(menu.place, style, &menu.trigger, true, |ui| {
        let mut chosen = None;
        for (action, label, glyph, enabled) in actions {
            let destructive = action == TabMenuAction::Close;
            if destructive {
                context_menu_separator(ui, t);
            }
            let (response, highlighted) = context_action(ui, t, label, glyph, enabled, destructive);
            if response.clicked() {
                chosen = Some(action);
            }
            if rendered.is_some() {
                items.push(CaptureTabMenuItem { action, enabled, highlighted });
            }
        }
        chosen
    });
    let Some((chosen, closed)) = popup else {
        cx.tab_menu = None;
        return;
    };
    if let Some(shell) = rendered {
        shell.tab_menu(&menu.machine, &menu.tab, items);
    }
    let tab = &menu.tab;
    let machine = &menu.machine;
    match chosen {
        Some(TabMenuAction::Focus) => bridge.focus_tab(machine, tab),
        Some(TabMenuAction::Rename) => {
            let label = view.tabs[index].label.clone().unwrap_or_default();
            *bridge.rename.borrow_mut() = Some(RenameTarget {
                kind: "tab",
                id: tab.clone(),
                label,
                machine: machine.clone(),
                return_focus: Some(menu.trigger),
            });
        }
        Some(TabMenuAction::MoveLeft | TabMenuAction::MoveRight) => {
            let insert_index = if chosen == Some(TabMenuAction::MoveLeft) {
                index - 1
            } else {
                index + 2
            };
            let _ = bridge.rpc(
                machine,
                "tab.move",
                serde_json::json!({ "tab_id": tab, "insert_index": insert_index }),
            );
        }
        Some(TabMenuAction::Close) => {
            let _ = bridge.rpc(machine, "tab.close", serde_json::json!({ "tab_id": tab }));
        }
        None => {}
    }
    if closed {
        cx.tab_menu = None;
    }
}

/// Pen ijNkL pane menu with the existing scrollback and clear actions.
fn pane_context_menu(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    menu: &mut PaneMenu,
    host: &mut TerminalHost,
    zoomed: bool,
    rendered: Option<&mut CaptureShell>,
) -> bool {
    use PaneMenuAction as Action;

    let t = tokens(ui.theme().is_dark());
    // Fade in on open, out on `closing` (issue #1552 / #1586);
    // reduce-motion snaps via theme.motion = 0.
    let open_t = ui.fade("pane-context-menu", !menu.closing);
    let zoom = if zoomed {
        (Action::Unzoom, "Unzoom", Icon::Minimize2)
    } else {
        (Action::Zoom, "Zoom", Icon::Maximize2)
    };
    // Issue #1282: herdr's pane-menu passthrough toggle. The label
    // mirrors upstream (`context_menu.rs`): "Send right-clicks to
    // pane" while herdr owns right-clicks, "Use Herdr right-click
    // menu" once passthrough is on. State is client-tracked on
    // `TerminalHost` — `pane.input.set` has no snapshot read-back
    // (upstream herdrdev/herdr#6426).
    let right_click_passthrough = host
        .right_click_passthrough
        .get(&(menu.machine.clone(), menu.pane.clone()))
        .copied()
        .unwrap_or(false);
    let passthrough_label = if right_click_passthrough {
        "Use Herdr right-click menu"
    } else {
        "Send right-clicks to pane"
    };
    // Skip the light-dismiss layer during the exit fade so the first
    // press after a choice reaches the UI beneath (`dismissed` still
    // unmounts the menu on that press).
    if !menu.closing {
        ui.overlay(cpui::Place::Fill).children(|ui| {
            ui.column().w_fill().h_fill().children_with_response(|_| {});
        });
    }
    // `interactive` drops once `closing` starts — see the sidebar's
    // `folder_context_menu` (issue #1404).
    let popup = ui.context_menu_content(menu.place, context_menu_style(t).opacity(open_t), &menu.trigger, !menu.closing, |ui| {
        let mut selected = None;
        let items = [
            (Action::Focus, "Focus", Icon::MousePointerClick),
            (Action::SplitRight, "Split right", Icon::Columns2),
            (Action::SplitDown, "Split down", Icon::Rows2),
            zoom,
            (Action::ToggleRightClickPassthrough, passthrough_label, Icon::Mouse),
            (Action::Details, "Details…", Icon::Info),
            (Action::CopyOutput, "Copy output…", Icon::Copy),
            (Action::EditScrollback, "Edit scrollback", Icon::ScrollText),
            (Action::Clear, "Clear pane", Icon::Eraser),
            (Action::Close, "Close pane", Icon::X),
        ]
        .map(|(action, label, icon)| {
            if matches!(action, Action::Zoom | Action::Unzoom | Action::Clear) {
                context_menu_separator(ui, t);
            }
            let destructive = matches!(action, Action::Clear | Action::Close);
            let (response, highlighted) = context_action(ui, t, label, icon, true, destructive);
            if response.clicked() {
                selected = Some(action);
            }
            CapturePaneMenuItem {
                action,
                highlighted,
            }
        });
        (selected, items)
    });
    let Some(((selected, items), closed)) = popup else {
        return false;
    };
    // `exiting` is the pre-frame state: the frame an item activates
    // still dispatches its action while starting the exit fade; only
    // clicks landing mid-fade are swallowed (Web `data-ending-style`
    // pointer-events-none equivalent).
    let exiting = menu.closing;
    if closed && !exiting {
        menu.closing = true;
    }
    let selected = selected.filter(|_| !exiting);
    let machine = &menu.machine;
    let pane = &menu.pane;
    if let Some(shell) = rendered {
        shell.pane_menu(machine, pane, items);
    }
    let target = || serde_json::json!({"pane_id": pane});
    let rpc = |method| {
        let _ = bridge.rpc(machine, method, target());
    };
    match selected {
        Some(Action::Focus) => host.activate(bridge, machine, pane),
        Some(Action::SplitRight | Action::SplitDown) => {
            let direction = if selected == Some(Action::SplitRight) {
                "right"
            } else {
                "down"
            };
            let _ = bridge.rpc(
                machine,
                "pane.split",
                serde_json::json!({"direction": direction, "target_pane_id": pane, "focus": true}),
            );
        }
        Some(Action::Zoom | Action::Unzoom) => rpc("pane.zoom"),
        Some(Action::ToggleRightClickPassthrough) => {
            // `PaneInputSetParams.right_click` is absolute, not a
            // toggle: `pane` hands right-clicks to the pane's mouse
            // reporting, `herdr` restores the herdr context menu.
            let passthrough = host
                .right_click_passthrough
                .get(&(machine.clone(), pane.clone()))
                .copied()
                .unwrap_or(false);
            let right_click = if passthrough { "herdr" } else { "pane" };
            if bridge
                .rpc(
                    machine,
                    "pane.input.set",
                    serde_json::json!({"pane_id": pane, "right_click": right_click}),
                )
                .is_ok()
            {
                host.right_click_passthrough
                    .insert((machine.clone(), pane.clone()), !passthrough);
            }
        }
        Some(Action::Details) => {
            *bridge.open_surface.borrow_mut() = Some(RightPanelSurface::agent_details(pane));
        }
        Some(Action::CopyOutput) => {
            *bridge.copy_pane.borrow_mut() = Some((machine.clone(), pane.clone()));
        }
        Some(Action::EditScrollback) => {
            // Issue #1637: focus intent paints next frame; the
            // scrollback mode RPC follows unchanged.
            bridge.focus_pane(machine, pane);
            rpc("pane.edit_scrollback");
        }
        Some(Action::Clear) => rpc("pane.clear"),
        Some(Action::Close) => rpc("pane.close"),
        None => {}
    }
    // The activation frame must dispatch before the exit check: `open_t`
    // can still read ~0 there when a reopen's fade-in has not stepped yet.
    // `closed` only marks the exit fade's start; the slot stays mounted
    // until `open_t` settles at 0.
    !(menu.closing && open_t <= 0.0)
}


const RENAME_DIALOG: &str = "rename-dialog";
const PANE_MESSAGE_DIALOG: &str = "pane-message-dialog";

fn dialog_action(ui: &mut Ui<'_>, label: &str, primary: bool, enabled: bool) -> bool {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let (_, response) = aria_row(ui, Role::Button, label)
        .keyboard_button()
        .h(30.0)
        .px(12.0)
        .items_center()
        .rounded(6.0)
        .when(primary, |x| x.bg(t.primary).hover(|s| s.bg(t.primary)))
        .when(!primary, |x| x.border(1.0, t.border).hover(|s| s.bg(t.muted)))
        .when(!enabled, |x| x.opacity(0.5))
        .disabled(!enabled)
        .children_with_response(|ui| {
            ui.text(label).text_size(13.0).text_color(if primary {
                t.primary_foreground
            } else {
                t.foreground
            });
        });
    if enabled && response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    enabled && response.clicked()
}

/// `RenameDialog` — centered modal for workspace/tab/pane rename
/// (#1015). Title "Rename {kind}", description, `ui.text_input` seeded
/// from the label, Cancel/Save. Submit sends `{kind}.rename` with the
/// kind's id key + trimmed label; empty/cancel just closes.
fn rename_dialog(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    target: &mut RenameTarget,
    open_at_start: bool,
) -> bool {
    let RenameTarget { kind, id, label, machine, return_focus } = target;
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let open_t = ui.fade(RENAME_DIALOG, true);
    let opening = !ui.is_dialog_open(RENAME_DIALOG);
    if opening {
        ui.open_dialog(RENAME_DIALOG);
    }
    let title = format!("Rename {kind}");
    let style = cpui::Style::column()
        .w(360.0)
        .rounded(10.0)
        .border(1.0, t.border)
        .bg(t.popover)
        .opacity(open_t)
        .offset(0.0, (1.0 - open_t) * 8.0)
        .p(16.0)
        .gap(10.0);
    let shown = ui.dialog_content(RENAME_DIALOG, &title, cpui::Place::Center, style,
        t.background.alpha(0.6 * open_t), |ui| {
            ui.text(&title)
                .text_size(15.0)
                .font_medium()
                .text_color(t.foreground);
            ui.text(format!("Shown in the {kind} list and tab strip."))
                .text_size(12.0)
                .text_color(t.muted_foreground);
            let input_resp = ui.text_input(label).w_fill().placeholder("Name").response();
            if opening {
                ui.focus_and_select_all(&input_resp);
            }
            let submit = open_at_start && !opening && input_resp.focused()
                && ui.input().keys.contains(&Key::Enter);
            ui.row().justify_end().gap(8.0).children(|ui| {
                let cancel = dialog_action(ui, "Cancel", false, true);
                let save = dialog_action(ui, "Save", true, !label.trim().is_empty());
                (submit || save, cancel)
            })
        });
    match shown {
        Some((false, false)) => return false,
        Some((true, false)) => {
            let label = label.trim();
            if !label.is_empty() {
                let param_key = format!("{kind}_id");
                let params = serde_json::json!({ param_key: id.as_str(), "label": label });
                let _ = bridge.rpc(machine, &format!("{kind}.rename"), params);
            }
        }
        _ => {}
    }
    if shown.is_some() {
        ui.close_dialog(RENAME_DIALOG);
    }
    if let Some(trigger) = return_focus {
        ui.focus(trigger);
    }
    ui.request_rebuild();
    true
}


/// `PaneMessageDialog` — modal for prompting an agent pane or typing
/// text into a plain pane (#1015). Agent panes submit via `agent.prompt`
/// `{target, text}`; plain panes via `pane.send_text` + `pane.send_keys`
/// `{keys:["enter"]}` — never guessed key sequences for prompt answers.
/// Cmd/Ctrl+Enter submits, Escape cancels.
fn pane_message_dialog(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    message: &mut PaneMessage,
) -> bool {
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let now = ui.input().time.unwrap_or_else(Instant::now);
    message.expire(now);
    if let Some(deadline) = message.deadline() {
        ui.request_repaint_after(deadline.saturating_duration_since(now));
    }
    let pane_id = &message.pane_id;
    let is_agent = message.agent.is_some();
    let title = if is_agent {
        "Prompt agent"
    } else {
        "Send text"
    };
    let desc = if let Some(agent) = &message.agent {
        format!("Submitted through agent.prompt to {agent} in {pane_id}.")
    } else {
        format!("Typed into {pane_id} through pane.send_text + enter.")
    };
    let placeholder = if is_agent {
        "Prompt for the agent…"
    } else {
        "Text to type into the pane…"
    };
    let send_label = if message.retry_enter() {
        "Retry Enter"
    } else if is_agent {
        "Send prompt"
    } else {
        "Send"
    };
    let open_t = ui.fade(PANE_MESSAGE_DIALOG, true);
    if !ui.is_dialog_open(PANE_MESSAGE_DIALOG) {
        ui.open_dialog(PANE_MESSAGE_DIALOG);
    }
    let style = cpui::Style::column()
        .w(380.0)
        .rounded(10.0)
        .border(1.0, t.border)
        .bg(t.popover)
        .opacity(open_t)
        .offset(0.0, (1.0 - open_t) * 8.0)
        .p(16.0)
        .gap(10.0);
    let shown = ui.dialog_content(PANE_MESSAGE_DIALOG, title, cpui::Place::Center, style,
        t.background.alpha(0.6 * open_t), |ui| {
            ui.text(title)
                .text_size(15.0)
                .font_medium()
                .text_color(t.foreground);
            ui.text(desc).text_size(12.0).text_color(t.muted_foreground);
            let submit_chord = (ui.input().command || ui.input().ctrl)
                && !ui.take_key_presses(&[Key::Enter]).is_empty();
            let read_only = message.read_only();
            let textarea = ui.textarea(&mut message.text)
                .autofocus()
                .when(read_only, |input| input.read_only())
                .placeholder(placeholder)
                .w_fill()
                .min_h(96.0)
                .response();
            let submit = submit_chord && textarea.focused() && message.accepts_submit_chord();
            if let Some((status, failed)) = message.status() {
                ui.text(status).text_size(12.0)
                    .text_color(if failed { t.destructive } else { t.muted_foreground });
            }
            ui.row().justify_end().gap(8.0).children(|ui| {
                let cancel = dialog_action(ui, "Cancel", false, true);
                let send = dialog_action(ui, send_label, true, message.can_submit());
                (submit || send, cancel)
            })
        });
    match shown {
        None => {
            ui.request_rebuild();
            true
        }
        Some((_, true)) => {
            ui.close_dialog(PANE_MESSAGE_DIALOG);
            ui.request_rebuild();
            true
        }
        Some((submit, false)) => {
            if submit && message.can_submit() {
                message.submit(bridge, now);
                ui.request_rebuild();
            }
            false
        }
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

/// New-tab icon button inside the compact tab switch (Pen iNmHW).
fn new_tab_button(
    ui: &mut Ui<'_>,
    on_click: impl FnOnce(),
) {
    let theme = ui.theme();
    let label = "New tab";
    let row = aria_row(ui, Role::Button, label)
        .w(24.0)
        .h(24.0)
        .items_center()
        .justify_center()
        .rounded(6.0)
        .hover(|s| s.bg(theme.muted));
    let (_, response) = row.children_with_response(|ui| {
        icon(ui, Icon::Plus, 14.0, theme.muted_foreground);
    });
    // Canonical `HeaderIconButton` wraps the ghost button in a bottom
    // `Tooltip`; a disabled button emits no hover events, so the
    // tooltip is gated on `enabled` the same way.
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
        header_tooltip(ui, response.rect(), label);
    }
    if response.clicked() {
        on_click();
    }
    ui.tooltip(&response, label);
}

fn pane_icon_status(has_agent: bool, status: Option<&str>) -> Option<&str> {
    (has_agent || matches!(status, Some("blocked" | "working" | "done")))
        .then_some(status.unwrap_or("idle"))
}

/// Pen lQR6N stacks at most three 16px symbols, 4px apart, in one passive drawing.
fn pane_icon(ui: &mut Ui<'_>, panes: u64, agent_status: Option<&str>, selected: bool) {
    let t = tokens(ui.theme().is_dark());
    let count = panes.clamp(1, 3) as usize;
    let opacity = [1.0, 0.5, 0.3];
    let (terminal, terminal_width) = Icon::Terminal.strokes();
    let inactive_alpha = if selected { 1.0 } else { 0.6 };
    ui.decorative_drawing(16.0 + 4.0 * (count - 1) as f32, 16.0, |p| {
        for (index, &alpha) in opacity[..count].iter().enumerate().rev() {
            let x = 4.0 * index as f32;
            let alpha = alpha * inactive_alpha;
            if let Some(status) = agent_status {
                let status = if index == 0 { status } else { "idle" };
                tab_agent_glyph(p, x, alpha, status, t);
            } else {
                p.icon_strokes(
                    terminal,
                    terminal_width,
                    cpui::Rect::new(x, 0.0, 16.0, 16.0),
                    t.foreground.alpha(alpha),
                );
            }
        }
    });
}

/// Pen xTBxW small status glyph, including the neutral treatment of status rings.
fn tab_agent_glyph(
    p: &mut cpui::Painter<'_>,
    x: f32,
    alpha: f32,
    status: &str,
    t: crate::tokens::Tokens,
) {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};

    let center = (x + 8.0, 8.0);
    let foreground = t.foreground.alpha(alpha);
    let muted = t.muted_foreground.alpha(alpha);
    let background = t.background.alpha(alpha);
    let (mark, mark_width) = Icon::Bot.strokes();
    match status {
        "working" => p.arc(center, 7.0, (-FRAC_PI_2, PI), 1.25, foreground),
        "blocked" => p.circle(center, 7.0, 1.6, foreground),
        "idle" | "done" => p.circle(center, 7.0, 1.25, muted),
        _ => {
            for index in 0..8 {
                let start = -FRAC_PI_2 + index as f32 * TAU / 8.0;
                p.arc(center, 7.0, (start, start + 0.54), 1.25, muted);
            }
        }
    }
    if status != "blocked" {
        let color = if status == "working" { foreground } else { muted };
        p.icon_strokes(mark, mark_width, cpui::Rect::new(x + 3.0, 3.0, 10.0, 10.0), color);
    }
    match status {
        "blocked" => {
            p.rounded(cpui::Rect::new(x + 2.0, 2.0, 12.0, 12.0), 6.0, foreground);
            p.text(cpui::Font::ui(8.0).bold(), (x + 6.6, 3.3), "!", background);
        }
        "done" => {
            p.rounded(cpui::Rect::new(x + 8.0, 8.0, 8.0, 8.0), 4.0, foreground);
            let (check, width) = Icon::Check.strokes();
            p.icon_strokes(check, width, cpui::Rect::new(x + 9.5, 9.5, 5.0, 5.0), background);
        }
        "working" | "idle" => {}
        _ => {
            p.rounded(cpui::Rect::new(x + 8.0, 8.0, 8.0, 8.0), 4.0, muted);
            p.text(cpui::Font::ui(6.0).bold(), (x + 10.3, 8.1), "?", background);
        }
    }
}

#[derive(Default)]
struct TabReveal {
    selection: Option<(String, String, String)>,
    viewport: f32,
    pending: bool,
}

impl TabReveal {
    #[allow(clippy::too_many_arguments)]
    fn update(
        ui: &mut Ui<'_>,
        selection: Option<(&str, &str, &str)>,
        strip: &TabViewport,
        chip: Option<cpui::Rect>,
        first: Option<cpui::Rect>,
        held_drag: bool,
        layout_changing: bool,
        opening_close: bool,
    ) {
        let (Some(selection), Some(chip)) = (selection, chip) else {
            ui.local_mut("tab-reveal", Self::default, |reveal| {
                reveal.selection = None;
                reveal.pending = false;
            });
            return;
        };
        let Some(m) = strip.metrics else {
            ui.request_repaint();
            return;
        };
        let rect = strip.rect;
        // Closing a chip can clamp the stored offset before the next
        // layout has applied it. The first chip marks the offset that
        // actually produced these rectangles.
        let scroll_in_sync = first.is_some_and(|first| {
            first.w > 0.0 && (rect.x - first.x - m.offset).abs() < 1.0
        });
        let keep_close_visible = opening_close && !held_drag && scroll_in_sync
            && chip.x >= rect.x - 0.5 && chip.right() <= rect.right() + 0.5;
        let (pending, stale) = ui.local_mut("tab-reveal", Self::default, |reveal| {
            let changed = reveal.selection.as_ref().map(|(m, w, id)| {
                (m.as_str(), w.as_str(), id.as_str())
            }) != Some(selection);
            if changed {
                let (machine, workspace, id) = selection;
                reveal.selection = Some((machine.into(), workspace.into(), id.into()));
            }
            let valid = m.viewport > 0.0 && (m.viewport - rect.w).abs() < 1.0;
            let resized = valid && (m.viewport - reveal.viewport).abs() > 0.5;
            reveal.pending |= changed || keep_close_visible
                || (valid && (reveal.viewport == 0.0 || m.viewport < reveal.viewport - 0.5));
            if valid {
                reveal.viewport = m.viewport;
            }
            (reveal.pending, !valid || !scroll_in_sync || changed || resized)
        });
        if !pending || held_drag {
            return;
        }
        if chip.w <= 0.0 || chip.h <= 0.0 || stale || layout_changing {
            if rect.w > 0.0 {
                ui.request_repaint();
            }
            return;
        }
        let delta = if chip.x < rect.x || chip.w > rect.w {
            chip.x - rect.x
        } else {
            (chip.x + chip.w - rect.x - rect.w).max(0.0)
        };
        let offset = (m.offset + delta).clamp(0.0, (m.extent - m.viewport).max(0.0));
        if (offset - m.offset).abs() > 0.5 {
            ui.set_scroll_offset(strip.handle, offset);
            ui.request_repaint();
        } else {
            ui.local_mut("tab-reveal", Self::default, |reveal| reveal.pending = false);
        }
    }
}

struct TabViewport {
    handle: cpui::ScrollHandle,
    rect: cpui::Rect,
    metrics: Option<cpui::ScrollMetrics>,
}

fn tracked_tab_strip<R>(
    ui: &mut Ui<'_>,
    label: &str,
    max_w: f32,
    build: impl FnOnce(&mut Ui<'_>, f32) -> R,
) -> (R, TabViewport) {
    // Scroll responses do not register a hit rect in CPUI. The fitted
    // List is the same size as its only child, the scroll viewport.
    let ((result, handle, metrics), bounds) = aria_row(ui, Role::List, label)
        .w(Sizing::Fit)
        .max_w(max_w)
        .h(26.0)
        .children_with_response(|ui| {
            let handle = ui.scroll_handle();
            let metrics = ui.scroll_metrics(handle);
            let viewport = metrics
                .filter(|m| m.overflow && m.viewport > 0.0)
                .map_or(max_w, |m| m.viewport.min(max_w));
            let (result, _) = ui.scroll_tracked(handle)
                .flex_row()
                .w(Sizing::Fit)
                .max_w(max_w)
                .h(26.0)
                .items_center()
                .gap(2.0)
                .children_with_response(|ui| build(ui, viewport));
            (result, handle, metrics)
        });
    (result, TabViewport { handle, rect: bounds.rect(), metrics })
}

const TAB_LABEL_SIZE: f32 = 13.0;

fn tab_label(ui: &mut Ui<'_>, text: &str, width: f32, selected: bool) {
    if width < TAB_LABEL_SIZE {
        return;
    }
    let theme = ui.theme();
    ui.row().max_w(width).children(|ui| {
        ui.text(text)
            .truncate()
            .text_size(TAB_LABEL_SIZE)
            .when(selected, |x| x.font_medium())
            .text_color(if selected { theme.foreground } else { theme.muted_foreground });
    });
}

fn tab_label_with_suffix(ui: &mut Ui<'_>, title: &str, suffix: &str, width: f32, selected: bool) {
    ui.row().max_w(width).children(|ui| {
        tab_label(ui, title, width, selected);
        if width >= 2.0 * TAB_LABEL_SIZE {
            ui.row().layout_priority(1.0).children(|ui| {
                tab_label(ui, suffix, (width * 0.38).max(TAB_LABEL_SIZE), selected);
            });
        }
    });
}

fn tab_end_fade(ui: &mut Ui<'_>, strip: &TabViewport, active: Option<cpui::Rect>, color: cpui::Color) {
    let Some(metrics) = strip.metrics else { return };
    if metrics.offset + metrics.viewport >= metrics.extent - 1.0 {
        return;
    }
    let rect = strip.rect;
    let fade_w = active
        .filter(|chip| chip.x < rect.right() && chip.right() > rect.x)
        .map_or(24.0, |chip| (rect.right() - chip.right()).clamp(0.0, 24.0))
        .min(rect.w);
    if fade_w > 0.0 {
        ui.row().w(0.0).h(26.0).offset(-fade_w, 0.0).children(|ui| {
            for i in 0..8 {
                ui.row().w(fade_w / 8.0).h_fill()
                    .bg(color.alpha((i as f32 + 0.5) / 8.0));
            }
        });
    }
}

fn tab_strip(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    workspace_id: &str,
    view: &state_projections::WorkspaceView<'_>,
    cx: &mut MountCx,
    slot_w: f32,
) {
    let theme = ui.theme();
    // `ui.theme().accent` is mapped to `primary` for framework widgets;
    // canonical selected/hover surfaces use the subtle T3 `accent`
    // token (tokens.rs), not the engine accent.
    let t = crate::tokens::tokens(theme.is_dark());
    let active_tab_id = view
        .active_tab
        .and_then(|t| t.tab_id.as_deref())
        .unwrap_or("");
    let mut tab_panes: HashMap<&str, (u64, bool)> = HashMap::new();
    if let Some(snapshot) = bridge.snapshots.get(machine) {
        for pane in snapshot.panes.as_deref().unwrap_or(&[]) {
            if let Some(tab_id) = pane.tab_id.as_deref() {
                let (count, has_agent) = tab_panes.entry(tab_id).or_default();
                *count += 1;
                *has_agent |= pane.agent.as_deref().is_some_and(|kind| !kind.is_empty());
            }
        }
        for agent in snapshot.agents.as_deref().unwrap_or(&[]) {
            if let Some(tab_id) = agent.tab_id.as_deref() {
                tab_panes.entry(tab_id).or_default().1 = true;
            }
        }
    }
    // Inline-rename target (`TabStrip` double-click → `ui.text_input`
    // swap). Read once per frame; `tab_id` match drives the swap.
    let renaming_tab = bridge.tab_rename.borrow().clone();
    // Canonical × reveal state from last frame's hover (`group-hover`
    // equivalent) — `take` resets so a pointer leaving all pills
    // clears it; each pill re-publishes below when hovered.
    let hovered_tab = cx.tab_hover.take();
    ui.row()
        .w(Sizing::Fit)
        .min_w(32.0_f32.min(slot_w))
        .max_w(slot_w)
        .h(32.0)
        .p(2.0)
        .items_center()
        .gap(2.0)
        .rounded(16.0)
        .bg(t.control_bg)
        .border(1.0, t.border)
        .overflow_hidden()
        .children(|ui| {
            let tabs_max_w = (slot_w - 32.0).max(0.0);
            let build_tabs = |ui: &mut Ui<'_>| {
            // Drag-reorder render state (canonical `TabStrip` HTML5
            // drag): dragged pill at `opacity-50`, 2px primary insert
            // bar at the live insert index. `drop` is already the
            // canonical pre-removal insert index, so before/after
            // collapse onto the same gap except at the strip end.
            let drag_render = cx
                .tab_drag
                .as_ref()
                .and_then(|d| if d.active { Some((d.id.clone(), d.drop)) } else { None });
            let mut close_animating = false;
            let mut active_close_opening = false;
            let (rects, strip) = tracked_tab_strip(ui, "Workspace tabs", tabs_max_w, |ui, viewport| {
                    let mut rects = Vec::new();
                    // Visible-pill counter — insert indexes count
                    // rendered pills only (empty-id tabs skip).
                    let mut vidx = 0usize;
                    for &tab in &view.tabs {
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
                        let (pane_count, has_agent) = tab_panes
                            .get(tab_id.as_str())
                            .copied()
                            .unwrap_or_default();
                        let pane_count = tab.pane_count.as_ref().and_then(Number::as_u64).unwrap_or(pane_count);
                        let status = pane_icon_status(has_agent, tab.agent_status.as_deref());
                        let selected = tab_id == active_tab_id;
                        // Eased hover/close state (issue #1571): the
                        // pill background and the × reveal run on
                        // `ui.animate` so they ease over the theme
                        // motion instead of snapping. `hovered_tab` is
                        // last frame's hover — the same one-frame delay
                        // the boolean reveal already had.
                        let pill_hover_t = ui.animate(
                            ("tab-pill-hover", tab_id.as_str()),
                            if !selected && hovered_tab.as_deref() == Some(tab_id.as_str()) {
                                1.0
                            } else {
                                0.0
                            },
                        );
                        let m = machine.to_string();
                        let tid = tab_id.clone();
                        let is_renaming = renaming_tab.as_deref() == Some(tab_id.as_str());
                        let pill_label = label.clone();
                        ui.key((machine, workspace_id, &tab_id), |ui| {
                        aria_surface(ui, Role::ListItem, &pill_label, false, false, |ui| {
                        // The activate region and the close affordance are
                        // sibling buttons: a Button node speaks for its
                        // children, so a close nested inside would be
                        // unreachable to assistive tech (#1162).
                        let mut pill = ui
                            .row()
                            .style(if selected {
                                Raised::Tab.surface(cpui::Style::row(), t)
                            } else {
                                cpui::Style::row().border(1.0, t.bg_clear)
                            })
                            .items_center()
                            .gap(6.0)
                            .px(9.0)
                            .h(26.0)
                            .rounded(13.0)
                            .when(is_dragged, |r| r.opacity(0.5));
                        if !selected && pill_hover_t > 0.0 {
                            pill = pill.bg(t.bg_clear.mix(theme.muted, pill_hover_t));
                        }
                        let ((pill_response, close), pill_hit) = pill.children_with_response(|ui| {
                        let close_focused = ui.local("close-focused", || false);
                        let (_, pill_response) = aria_row(ui, Role::Button, &pill_label)
                            .when(!is_renaming, |row| row.keyboard_button())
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
                                pane_icon(ui, pane_count, status, selected);
                                let icon_w = 16.0 + 4.0 * (pane_count.clamp(1, 3) - 1) as f32;
                                let label_w = (viewport - 20.0 - icon_w - 6.0 - 20.0).clamp(0.0, 160.0);
                                let display_label = label.trim_end();
                                let suffix = display_label.rsplit_once(" · ").or_else(|| {
                                    display_label.rsplit_once(' ').filter(|(_, number)| {
                                        !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                                    })
                                });
                                if let Some((title, _)) = suffix {
                                    tab_label_with_suffix(
                                        ui, title, &display_label[title.len()..], label_w, selected,
                                    );
                                } else {
                                    tab_label(ui, display_label, label_w, selected);
                                }
                            });
                        // Pen's hovered pill adds the separate close
                        // button; the reveal eases width+opacity through
                        // `ui.animate` (issue #1571) instead of popping
                        // the pill's layout. Mounted only while the
                        // eased fraction is non-zero so the strip's
                        // `gap` leaves no residue at rest.
                        let show_close = hovered_tab.as_deref() == Some(tab_id.as_str())
                            || pill_response.focused() || close_focused;
                        let close_goal = if show_close { 1.0 } else { 0.0 };
                        let close_t = ui.animate("tab-close", close_goal);
                        close_animating |= close_t != close_goal;
                        active_close_opening |= selected && show_close && close_t < 1.0;
                        let close = (close_t > 0.0).then(|| {
                            let close_label = format!("Close {label}");
                            let (_, close) = aria_row(ui, Role::Button, &close_label)
                                .keyboard_button()
                                .w(14.0 * close_t)
                                .h(14.0)
                                .items_center()
                                .justify_center()
                                .rounded(4.0)
                                .opacity(close_t)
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
                            close
                        });
                        if ui.local_mut("close-focused", || false, |focused| {
                            let next = close.is_some_and(|close| close.focused());
                            let changed = *focused != next;
                            *focused = next;
                            changed
                        }) {
                            ui.request_repaint();
                        }
                        (pill_response, close)
                        });
                        // `pill_hit` covers the pill's padding and the
                        // close slot; `pill_response` the label region.
                        if pill_hit.hovered() {
                            cx.tab_hover = Some(tab_id.clone());
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        let close_pressed = close.is_some_and(|close| close.pressed());
                        if pill_hit.pressed() && ui.input().pressed && !is_renaming && !close_pressed {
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
                        if (pill_hit.clicked() || pill_response.clicked())
                            && !tab_dragging && !is_renaming
                            && !close.is_some_and(|close| close.clicked())
                        {
                            bridge.focus_tab(machine, &tab_id);
                        }
                        if let Some(place) = context_menu_place(ui, &pill_response)
                            .or_else(|| context_menu_place(ui, &pill_hit))
                        {
                            cx.tab_menu = Some(TabMenu {
                                machine: machine.to_owned(),
                                tab: tab_id.clone(),
                                place,
                                trigger: pill_response,
                            });
                        }
                        if !is_renaming && (pill_hit.double_clicked() || pill_response.double_clicked()) {
                            *bridge.tab_rename_draft.borrow_mut() = label.clone();
                            *bridge.tab_rename.borrow_mut() = Some(tab_id.clone());
                        }
                        // Full-pill rect for the drag state machine —
                        // `pill_hit` covers padding + close slot, the
                        // union the canonical `draggable` row occupies.
                        rects.push((tab_id.clone(), pill_hit.rect()));
                        });
                        });
                    }
                    // Pending `tab.create` pill (issue #1766): the
                    // bridge's correlated pending entry renders an
                    // identifiable non-interactive "New tab…" slot in
                    // the frame after the request — no fake tab, no
                    // click/drag/menu target, gone once the
                    // confirming snapshot lands or the request fails.
                    if let Some(pending) = bridge.pending_tab_create(machine, workspace_id) {
                        use crate::bridge_host::PendingTabCreatePhase as TabPhase;
                        let status = match pending.phase {
                            TabPhase::Sent => "creating",
                            TabPhase::AwaitingSnapshot => "confirming",
                        };
                        let pill_aria = format!("New tab — {status}");
                        aria_surface(
                            ui,
                            Role::ListItem,
                            &pill_aria,
                            false,
                            false,
                            |ui| {
                                ui.row()
                                    .style(cpui::Style::row().border(1.0, t.bg_clear))
                                    .items_center()
                                    .px(9.0)
                                    .h(26.0)
                                    .rounded(13.0)
                                    .children(|ui| {
                                        ui.text("New tab…")
                                            .text_size(TAB_LABEL_SIZE)
                                            .text_color(theme.muted_foreground);
                                    });
                            },
                        );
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
                    rects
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
                    if let Some((x, y)) = ui.input().pointer {
                        if !drag.active && (x - drag.start_x).abs() > 4.0 {
                            drag.active = true;
                        }
                        if drag.active {
                            for (idx, (id, r)) in rects.iter().enumerate() {
                                if *id == drag.id {
                                    continue;
                                }
                                if strip.rect.contains(x, y) && r.contains(x, y) {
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
                            .map(|(x, y)| {
                                strip.rect.contains(x, y)
                                    && rects.iter().any(|(id, r)| *id != drag_id && r.contains(x, y))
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
            let selected = (!active_tab_id.is_empty()).then_some((machine, workspace_id, active_tab_id));
            let chip = rects.iter().find_map(|(id, rect)| (id == active_tab_id).then_some(*rect));
            let was_animating = ui.local_mut("tab-close-animating", || false, |prev| {
                std::mem::replace(prev, close_animating)
            });
            TabReveal::update(
                ui, selected, &strip, chip, rects.first().map(|(_, rect)| *rect),
                cx.tab_drag.is_some(), close_animating || was_animating, active_close_opening,
            );
            tab_end_fade(ui, &strip, chip, t.control_bg);
            };
            ui.row().max_w(tabs_max_w).items_center().children(build_tabs);
            // `HeaderIconButton` "New tab" — correlated `tab.create`
            // on the routed workspace (issue #1766): the pending pill
            // in the strip shows the request next frame and a second
            // click while pending is a no-op.
            if !workspace_id.is_empty() {
                let ws = workspace_id.to_string();
                let m = machine.to_string();
                new_tab_button(ui, move || {
                    let _ = bridge.create_tab(&m, &ws);
                });
            }
        });
    if cx.tab_hover != hovered_tab {
        ui.request_repaint();
    }
}

/// Pen wcOq9: Windows caption controls for the client-drawn titlebar.
fn caption_buttons(ui: &mut Ui<'_>, opacity: f32) {
    let fullscreen = ui.is_fullscreen();
    let maximized = ui.is_maximized();
    let middle = if fullscreen || maximized {
        CaptionAction::Restore
    } else {
        CaptionAction::Maximize
    };
    ui.row().h(32.0).opacity(opacity).children(|ui| {
        for action in [CaptionAction::Minimize, middle, CaptionAction::Close] {
            caption_button(ui, action, fullscreen);
        }
    });
}

#[derive(Clone, Copy)]
enum CaptionAction {
    Minimize,
    Maximize,
    Restore,
    Close,
}

fn caption_button(ui: &mut Ui<'_>, action: CaptionAction, fullscreen: bool) {
    let label = match action {
        CaptionAction::Minimize => "Minimize",
        CaptionAction::Maximize => "Maximize",
        CaptionAction::Restore => "Restore",
        CaptionAction::Close => "Close",
    };
    let theme = ui.theme();
    let (_, response) = aria_row(ui, Role::Button, label)
        .w(46.0)
        .h(32.0)
        .items_center()
        .justify_center()
        .hover(|style| style.bg(theme.muted))
        .children_with_response(|ui| {
            let side = if matches!(action, CaptionAction::Restore) {
                12.0
            } else {
                10.0
            };
            ui.decorative_drawing(side, side, |painter| {
                let color = theme.foreground;
                match action {
                    CaptionAction::Minimize => {
                        painter.rect(cpui::Rect::new(0.0, 4.5, 10.0, 1.0), color);
                    }
                    CaptionAction::Maximize => {
                        for (x, y, w, h) in [
                            (0.0, 0.0, 10.0, 1.0),
                            (0.0, 9.0, 10.0, 1.0),
                            (0.0, 1.0, 1.0, 8.0),
                            (9.0, 1.0, 1.0, 8.0),
                        ] {
                            painter.rect(cpui::Rect::new(x, y, w, h), color);
                        }
                    }
                    CaptionAction::Restore => {
                        for (from, to) in [
                            ((8.0, 0.0), (0.0, 0.0)),
                            ((0.0, 0.0), (0.0, 8.0)),
                            ((0.0, 8.0), (4.0, 8.0)),
                            ((8.0, 0.0), (8.0, 4.0)),
                            ((4.0, 4.0), (12.0, 4.0)),
                            ((12.0, 4.0), (12.0, 12.0)),
                            ((12.0, 12.0), (4.0, 12.0)),
                            ((4.0, 12.0), (4.0, 4.0)),
                        ] {
                            painter.line(from, to, 1.0, color);
                        }
                    }
                    CaptionAction::Close => {
                        painter.line((0.0, 0.0), (10.0, 10.0), 1.0, color);
                        painter.line((10.0, 0.0), (0.0, 10.0), 1.0, color);
                    }
                }
            });
        });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    if response.clicked() {
        match action {
            CaptionAction::Minimize => ui.minimize_window(),
            CaptionAction::Restore if fullscreen => ui.set_fullscreen(false),
            CaptionAction::Maximize | CaptionAction::Restore => ui.toggle_maximized(),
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

/// Pen `f7u4Yw`, instantiated as the full stale canvas (`cUYa3`).
fn stale_canvas(ui: &mut Ui<'_>, title: String, description: String) -> bool {
    let t = tokens(ui.theme().is_dark());
    let mut reconnect = false;
    ui.column()
        .style(Raised::StaleCanvas.effects(cpui::Style::column().bg(t.background).border(1.0, t.raised_border), t))
        .w_fill()
        .h_fill()
        .p(8.0)
        .rounded(PANE_RADIUS)
        .overflow_hidden()
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.column().w_fill().max_w(384.0).gap(16.0).items_center().children(|ui| {
                ui.column().w_fill().gap(4.0).children(|ui| {
                    ui.text(title).w_fill().text_align(cpui::Align::Center)
                        .text_size(17.0).font_semibold().text_color(t.foreground);
                    ui.text(description).w_fill().text_align(cpui::Align::Center)
                        .text_size(13.0).text_color(t.muted_foreground);
                });
                let (_, button) = aria_row(ui, Role::Button, "Reconnect")
                    .h(28.0)
                    .px(9.0)
                    .items_center()
                    .gap(6.0)
                    .rounded(6.0)
                    .bg(t.control_bg)
                    .border(1.0, t.input)
                    .hover(|s| s.bg(t.muted))
                    .children_with_response(|ui| {
                        icon(ui, Icon::RefreshCw, 16.0, t.muted_foreground);
                        ui.text("Reconnect").text_size(13.0).font_medium().text_color(t.foreground);
                    });
                if button.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                reconnect = button.clicked();
            });
        });
    reconnect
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
#[allow(clippy::too_many_arguments)]
fn pane_grid(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    ctx: WorkspaceCtx<'_>,
    host: &mut TerminalHost,
    frame_area_w: f32,
    frame_area_h: f32,
    canvas_origin_x: f32,
    split_drag: &mut Option<SplitDrag>,
    scroll_drag: &mut Option<ScrollDrag>,
    router: &mut Router,
    cx: &MountCx,
    mut rendered: Option<&mut CaptureShell>,
) {
    let WorkspaceCtx {
        machine,
        snapshot,
        workspace_id,
    } = ctx;
    // Freeze last frame's pane-control hover publishes before any pane
    // renders — `pane_title_bar` runs once per pane, so the rotation
    // must live here, not inside it (issue #1594).
    *cx.control_hover_prev.borrow_mut() =
        std::mem::take(&mut *cx.control_hover.borrow_mut());
    let machine_label = bridge
        .machines
        .iter()
        .find(|m| m.id.as_deref().unwrap_or("local") == machine)
        .and_then(|m| m.label.clone().or_else(|| m.id.clone()))
        .unwrap_or_else(|| machine.to_string());
    if router.workspace_create_pending() {
        if let Some(shell) = rendered {
            shell.canvas = "pending-workspace";
        }
        canvas_status(ui, format!("Waiting for workspace on {machine_label}…"));
        return;
    }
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
    if let Some(shell) = rendered.as_deref_mut() {
        shell.canvas = match &session {
            CanvasSession::Stale => "stale",
            CanvasSession::Down => "down",
            CanvasSession::Disabled => "disabled",
            CanvasSession::Error(_) => "error",
            CanvasSession::Connecting => "connecting",
            CanvasSession::Loading => "loading",
            CanvasSession::Live => "live",
        };
    }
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
        CanvasSession::Stale | CanvasSession::Down => stale_canvas(
            ui,
            format!("{machine_label} is {}", machine_status.replace('_', " ")),
            machine_detail.unwrap_or_else(|| "Reconnect to view live panes.".into()),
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
        Some(CanvasAction::NewWorkspace)
            if bridge.create_workspace(machine, router) =>
        {
            ui.request_rebuild();
        }
        _ => {}
    }
    if !matches!(session, CanvasSession::Live) {
        return;
    }
    let Some(snapshot) = snapshot else { return };
    let view = derive_workspace(Some(snapshot), workspace_id);
    if let Some(shell) = rendered.as_deref_mut() {
        shell.workspace_id = view.workspace.and_then(|ws| ws.workspace_id.clone());
        shell.tab_id = view.active_tab.and_then(|tab| tab.tab_id.clone());
    }

    // Live session, resolved workspace — `!workspace` is a genuine
    // herdr state (session survives its last workspace) with a
    // recovery action.
    if view.workspace.is_none() {
        if let Some(shell) = rendered {
            shell.canvas = "empty-workspace";
        }
        if canvas_empty(
            ui,
            "No workspaces".into(),
            format!("{machine_label} has no workspaces in this herdr session."),
            Some(("New workspace", CanvasAction::NewWorkspace)),
        ) && bridge.create_workspace(machine, router) {
            ui.request_rebuild();
        }
        return;
    }
    // herdr never persists a pane-less tab or tab-less workspace —
    // anomalous/mid-transition snapshot: report plainly.
    if view.active_tab.is_none() || view.tab_panes.is_empty() {
        if let Some(shell) = rendered {
            shell.canvas = "empty-pane";
        }
        canvas_status(ui, "No panes in this tab.".into());
        return;
    }

    let canvas = pane_canvas_view(&view);
    if canvas.panes.is_empty() {
        if let Some(shell) = rendered {
            shell.canvas = "empty-pane";
        }
        canvas_status(ui, "No panes in this tab.".into());
        return;
    }

    // Canvas content box in window px — stack children offset from
    // `sidebar_block + CANVAS_PAD`, `HEADER_HEIGHT + CANVAS_PAD`.
    let content_ox = canvas_origin_x + CANVAS_PAD;
    let content_oy = HEADER_HEIGHT + CANVAS_PAD;

    // Split-boundary drag (issue #1264): while the primary button stays
    // down, stream throttled `layout.set_split_ratio` writes at herdr's
    // ~30fps cadence. A scope/topology change (tab, workspace, machine
    // or the split itself disappearing) cancels the gesture, mirroring
    // herdr's `pane_split_target_is_current` guard.
    if let Some(d) = split_drag.as_mut() {
        let tab_id = view.active_tab.and_then(|t| t.tab_id.clone());
        let workspace = view.workspace.and_then(|w| w.workspace_id.clone());
        let alive = ui.input().down
            && d.machine == machine
            && d.workspace_id == workspace
            && Some(d.tab_id.as_str()) == tab_id.as_deref()
            && canvas.splits.iter().any(|s| s.id == d.split_id);
        if !alive {
            *split_drag = None;
        } else if let Some((px, py)) = ui.input().pointer {
            let pointer = if d.axis_x {
                ((px - content_ox) / frame_area_w.max(1.0)) as f64
            } else {
                ((py - content_oy) / frame_area_h.max(1.0)) as f64
            };
            if d.grab_offset.is_none() {
                d.grab_offset = Some((d.pos as f64 - pointer) as f32);
            }
            let now = Instant::now();
            let due = d
                .last_sent
                .map(|t| now.duration_since(t) >= Duration::from_millis(33))
                .unwrap_or(true);
            if due {
                let ratio = state_projections::pane_layout::split_drag_ratio(
                    d.origin as f64,
                    d.length as f64,
                    pointer,
                    d.grab_offset.unwrap() as f64,
                );
                let _ = bridge.rpc(
                    machine,
                    "layout.set_split_ratio",
                    serde_json::json!({
                        "tab_id": d.tab_id,
                        "path": d.path,
                        "ratio": ratio,
                    }),
                );
                d.last_sent = Some(now);
            }
        }
    }

    // Visible pane frames this frame — `(pane_id, rect)` feeding the
    // drag-swap state machine below.
    let mut pane_entries: Vec<(String, cpui::Rect)> = Vec::new();
    let can_drag = canvas.can_drag_panes;
    let canvas_bg = crate::tokens::tokens(ui.theme().is_dark()).sidebar;

    // Pane-scrollbar thumb drag (issue #1398): while the primary
    // button stays down, stream throttled absolute `pane.scroll`
    // offsets at herdr's 33ms cadence — `push_pane_scroll_offset` /
    // `scrollbar_offset_from_drag_row` analogue. The strip's window
    // rect was captured at press; a vanished mount or released
    // button cancels the gesture.
    if let Some(d) = scroll_drag.as_mut() {
        let alive = ui.input().down && host.scrollbar_metrics(&d.pane_key).is_some();
        if !alive {
            *scroll_drag = None;
        } else if let Some((_, py)) = ui.input().pointer {
            let pos_frac = ((py - d.track_top) / d.track_h.max(1.0)) as f64;
            if let Some(metrics) = host.scrollbar_metrics(&d.pane_key) {
                if let Some(target) = metrics.offset_at(pos_frac, Some(f64::from(d.grab))) {
                    let target = target.round() as i64;
                    // Frame time when the platform stamps it — keeps the
                    // 33ms cadence honest in tests that freeze `input.time`.
                    let now = ui.input().time.unwrap_or_else(Instant::now);
                    let due = d
                        .last_sent
                        .map(|t| now.duration_since(t) >= Duration::from_millis(33))
                        .unwrap_or(true);
                    if due && d.last_offset != Some(target) {
                        host.scrollbar_scroll_to(&d.pane_key, target);
                        d.last_sent = Some(now);
                        d.last_offset = Some(target);
                    }
                }
            }
        }
    }

    ui.stack()
        .w_fill()
        .h_fill()
        .p(CANVAS_PAD)
        .bg(canvas_bg)
        .overflow_hidden()
        .children(|ui| {
            for pane_view in &canvas.panes {
                let Some(frame) = pane_view.frame else {
                    continue;
                };
                let (x, w) = pane_axis(frame.x, frame.width, frame_area_w);
                let (y, h) = pane_axis(frame.y, frame.height, frame_area_h);
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let pid = pane_view.pane.pane_id.clone().unwrap_or_default();
                let rect = pane_frame(
                    ui, bridge, machine, pane_view, x, y, w, h, host, can_drag, canvas.zoomed, cx,
                );
                if !pid.is_empty() {
                    if pane_view.focused {
                        if let Some(shell) = rendered.as_deref_mut() {
                            shell.focused_pane_id = Some(pid.clone());
                        }
                    }
                    pane_entries.push((pid, rect));
                }
            }
            // Split-boundary drag handles (issue #1264): a ~9px strip
            // centered on each draggable divider — herdr's `PaneSplit`
            // hit area — with the axis resize cursor. A press starts a
            // `SplitDrag` that the block above streams while the button
            // stays down. `Place::Exact` positions in window px, so the
            // overlay escapes the stack's clipped child space.
            const HIT_PX: f32 = 9.0;
            for split in &canvas.splits {
                let (Some(path), frame) = (&split.path, &split.frame) else {
                    continue;
                };
                let axis_x = split.direction == "right";
                if !axis_x && split.direction != "down" {
                    continue;
                }
                let (origin, length, pos) = if axis_x {
                    (frame.x, frame.width, frame.x + frame.width * split.ratio)
                } else {
                    (frame.y, frame.height, frame.y + frame.height * split.ratio)
                };
                let (hx, hy, hw, hh) = if axis_x {
                    (
                        content_ox + (pos * frame_area_w as f64) as f32 - HIT_PX / 2.0,
                        content_oy + (frame.y * frame_area_h as f64) as f32,
                        HIT_PX,
                        (frame.height * frame_area_h as f64) as f32,
                    )
                } else {
                    (
                        content_ox + (frame.x * frame_area_w as f64) as f32,
                        content_oy + (pos * frame_area_h as f64) as f32 - HIT_PX / 2.0,
                        (frame.width * frame_area_w as f64) as f32,
                        HIT_PX,
                    )
                };
                let ((), response) = ui
                    .overlay(cpui::Place::Exact(hx, hy))
                    .children_with_response(|ui| {
                        ui.stack().w(hw).h(hh).children(|ui| {
                            ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                                .aria_role(Role::Splitter)
                                .aria_label(format!("Resize pane split {}", split.id))
                                .paint(|_| {});
                        });
                    });
                if response.hovered() {
                    ui.set_cursor(if axis_x {
                        CursorIcon::ResizeHorizontal
                    } else {
                        CursorIcon::ResizeVertical
                    });
                }
                if response.pressed() && split_drag.is_none() {
                    let tab_id = view
                        .active_tab
                        .and_then(|t| t.tab_id.clone())
                        .unwrap_or_default();
                    if !tab_id.is_empty() {
                        *split_drag = Some(SplitDrag {
                            split_id: split.id.clone(),
                            path: path.clone(),
                            tab_id,
                            machine: machine.to_string(),
                            workspace_id: view
                                .workspace
                                .and_then(|w| w.workspace_id.clone()),
                            axis_x,
                            origin: origin as f32,
                            length: length as f32,
                            pos: pos as f32,
                            grab_offset: None,
                            last_sent: None,
                        });
                    }
                }
            }
            // Pane scrollbars (issue #1398): a ~6px track on each
            // scrollable pane's right edge — herdr
            // `render_pane_scrollbar` analogue, always visible like
            // the TUI. Thumb position/length come from the shared
            // `ScrollbarMetrics`; a press inside the thumb arms
            // `ScrollDrag`, a track press jumps immediately
            // (`scrollbar_offset_from_row`) — both resolve to
            // absolute `offset_from_bottom` `pane.scroll` targets.
            const SCROLLBAR_W: f32 = 6.0;
            for pane_view in &canvas.panes {
                let Some(frame) = pane_view.frame else {
                    continue;
                };
                let pane_id = pane_view.pane.pane_id.clone().unwrap_or_default();
                if pane_id.is_empty() {
                    continue;
                }
                let w = (frame.width * frame_area_w as f64) as f32;
                let h = (frame.height * frame_area_h as f64) as f32;
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                let pane_key = TerminalHost::pane_key(machine, &pane_id);
                let Some(metrics) = host.scrollbar_metrics(&pane_key) else {
                    continue;
                };
                if !metrics.visible() {
                    continue;
                }
                let Some((thumb_top, thumb_len)) = metrics.thumb() else {
                    continue;
                };
                let sx = content_ox + (frame.x * frame_area_w as f64) as f32 + w - SCROLLBAR_W;
                let sy = content_oy + (frame.y * frame_area_h as f64) as f32;
                let thumb_top_px = (thumb_top * h as f64) as f32;
                let thumb_h_px = ((thumb_len * h as f64) as f32).max(8.0);
                let thumb_color = ui.theme().muted_foreground.alpha(0.55);
                ui.overlay(cpui::Place::Exact(sx, sy)).children(|ui| {
                    ui.stack().w(SCROLLBAR_W).h(h).children(|ui| {
                        // The canvas — not the overlay container — is the
                        // topmost widget under the pointer (declared last,
                        // same rect), so hover/press state lives on its
                        // response; the container's is always false.
                        let hit = ui
                            .canvas(SCROLLBAR_W, h)
                            .aria_role(Role::ScrollBar)
                            .aria_label(format!("Scroll pane {pane_id}"))
                            .paint(move |p| {
                                p.rounded(
                                    cpui::Rect::new(
                                        0.0,
                                        thumb_top_px,
                                        SCROLLBAR_W,
                                        thumb_h_px,
                                    ),
                                    3.0,
                                    thumb_color,
                                );
                            });
                        if hit.hovered() {
                            ui.set_cursor(CursorIcon::ResizeVertical);
                        }
                        // Arm on the press edge only: `pressed()` stays
                        // true for the whole hold (`ctx.active` is
                        // level-held), so gating on it alone would
                        // rebuild `ScrollDrag` every frame — resetting
                        // `grab` to the live pointer and the 33ms /
                        // `last_offset` throttle, which spammed
                        // `pane.scroll` at frame rate.
                        if hit.pressed() && ui.input().pressed {
                            if let Some((_, py)) = ui.input().pointer {
                                let pos_frac = ((py - sy) / h.max(1.0)) as f64;
                                if let Some(grab) = metrics.grab_offset(pos_frac) {
                                    *scroll_drag = Some(ScrollDrag {
                                        pane_key: pane_key.clone(),
                                        track_top: sy,
                                        track_h: h,
                                        grab: grab as f32,
                                        last_sent: None,
                                        last_offset: None,
                                    });
                                } else if let Some(target) =
                                    metrics.offset_at(pos_frac, None)
                                {
                                    host.scrollbar_scroll_to(
                                        &pane_key,
                                        target.round() as i64,
                                    );
                                }
                            }
                        }
                    });
                });
            }
        });
    if let Some(shell) = rendered {
        shell.zoomed = canvas.zoomed;
        shell.visible_pane_ids = pane_entries.iter().map(|(id, _)| id.clone()).collect();
    }
    let hovered_frame = ui.input().pointer.and_then(|(x, y)| {
        pane_entries.iter().find(|(_, rect)| {
            x >= rect.x && x < rect.x + rect.w && y >= rect.y && y < rect.y + rect.h
        }).map(|(pane, _)| TerminalHost::pane_key(machine, pane))
    });
    if host.hovered_pane_frame != hovered_frame {
        host.hovered_pane_frame = hovered_frame;
        ui.request_repaint();
    }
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
                if !drag.active
                    && (px - drag.start.0).abs() + (py - drag.start.1).abs() > 4.0
                {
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
            let commit = drag
                .active
                .then(|| (drag.id.clone(), drag.drop.clone()));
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

// The outer canvas already includes its inset. Each internal edge
// contributes half the gap, keeping shared splits aligned at T-junctions.
fn pane_axis(start: f64, extent: f64, available: f32) -> (f32, f32) {
    let leading = if start > 1e-6 { PANE_GAP / 2.0 } else { 0.0 };
    let trailing = if start + extent < 1.0 - 1e-6 {
        PANE_GAP / 2.0
    } else {
        0.0
    };
    (
        (start as f32 * available) + leading,
        extent as f32 * available - leading - trailing,
    )
}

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
    zoomed: bool,
    cx: &MountCx,
) -> cpui::Rect {
    let theme = ui.theme();
    let tokens = crate::tokens::tokens(theme.is_dark());
    let pane = pane_view.pane;
    let Some(pane_id) = pane.pane_id.as_deref().filter(|id| !id.is_empty()) else {
        return cpui::Rect::default();
    };
    let pane_key = TerminalHost::pane_key(machine, pane_id);
    let hovered = host.hovered_pane_frame.as_deref() == Some(pane_key.as_str());
    // The ⋯ trigger mounts with the rest of the focused pane's header
    // controls (always operable, not hover-gated): `pane_actions_menu`
    // is focused-pane scoped, so unfocused panes keep no trigger and
    // their header clicks still activate the pane first.
    let show_overflow = pane_view.focused;
    host.ensure(bridge, machine, pane_id);
    let dead = host.is_dead(&pane_key);
    let dead_reason = host.dead_reason(&pane_key);

    let drag = host.pane_drag.as_ref().filter(|drag| drag.active);
    let drop_target = drag.is_some_and(|drag| drag.drop.as_deref() == Some(pane_id));
    let drag_active = drag.is_some();
    let frame_color = if drop_target {
        tokens.primary
    } else if pane_view.focused {
        tokens.pane_border_focused
    } else {
        tokens.raised_border
    };

    let ((), frame) = ui
        .column()
        .w(w)
        .h(h)
        .offset(x, y)
        .rounded(PANE_RADIUS)
        .bg(tokens.card)
        .border(if drop_target { 2.0 } else { 1.0 }, frame_color)
        .overflow_hidden()
        .children_with_response(|ui| {
            let header = pane_title_bar(
                ui,
                bridge,
                machine,
                pane_id,
                pane,
                &pane_view.title,
                pane_view.focused || hovered,
                zoomed,
                show_overflow,
                cx,
            );
            let (_, body) = ui
                .column()
                .w_fill()
                .h_fill()
                .min_h(0.0)
                .px(PANE_BODY_INSET)
                .pb(PANE_BODY_INSET)
                .children_with_response(|ui| {
                    ui.stack().w_fill().h_fill().min_h(0.0).children(|ui| {
                        if dead {
                            ui.column().w_fill().h_fill().gap(4.0).children(|ui| {
                                if let Some(cwd) =
                                    pane.cwd.as_deref().filter(|path| !path.is_empty())
                                {
                                    ui.text(cwd).text_sm().text_color(theme.muted_foreground);
                                }
                                ui.text(format!(
                                    "terminal closed{}",
                                    dead_reason.map(|r| format!(": {r}")).unwrap_or_default(),
                                ))
                                .text_sm()
                                .text_color(theme.muted_foreground);
                            });
                        } else {
                            // Measured bounds of the live terminal still drive the PTY size.
                            host.mount_element(ui, &pane_key);
                        }
                        // Keep the terminal AX hit region inside the body. The title
                        // bar's controls must receive their own primary click.
                        let hit = ui
                            .canvas(Sizing::FILL, Sizing::FILL)
                            .aria_role(Role::Button)
                            .aria_label(format!("{} pane", pane_view.title))
                            .paint(|_| {});
                        if hit.clicked() && !drag_active {
                            host.activate(bridge, machine, pane_id);
                        }
                        if let Some(place) = context_menu_place(ui, &hit) {
                            host.ctx_menu = Some(PaneMenu {
                                machine: machine.to_owned(),
                                pane: pane_id.to_owned(),
                                place,
                                trigger: hit,
                                closing: false,
                            });
                        }
                    });
                });
            if (header.iter().any(cpui::Response::clicked) || body.clicked()) && !drag_active {
                host.activate(bridge, machine, pane_id);
            }
            for hit in header.iter().chain([&body]) {
                if let Some(place) = context_menu_place(ui, hit) {
                    host.ctx_menu = Some(PaneMenu {
                        machine: machine.to_owned(),
                        pane: pane_id.to_owned(),
                        place,
                        trigger: *hit,
                        closing: false,
                    });
                    break;
                }
            }
            // Use the title bar as the drag handle so terminal selection and
            // pointer reporting in the body keep their existing input stream.
            if can_drag && ui.input().pressed && header.iter().any(cpui::Response::pressed) {
                if let Some(p) = ui.input().pointer {
                    host.pane_drag = Some(crate::terminal_host::PaneDragState {
                        id: pane_id.to_string(),
                        start: p,
                        active: false,
                        drop: None,
                    });
                }
            }
        });

    // Find bar (Electron `searchOpen` overlay, issue #1243): ⌘F opens
    // it on this pane; non-modal top-right — the terminal stays live
    // underneath, and a press on the cell clears the input's cpui
    // focus (`input.pressed && !focus_claimed` → `ctx.focus = None`),
    // handing keys back to the pty while the bar stays open.
    if !dead && host.find_open(&pane_key) {
        let rect = frame.rect();
        let bar_w = 300.0_f32;
        let bar_x = (rect.x + rect.w - bar_w - 8.0).max(rect.x + 8.0);
        let bar_y = rect.y + 8.0;
        let needle = host.find_needle(&pane_key);
        let matches = host.find_matches(&pane_key);
        let find_key = pane_key.clone();
        let open_t = ui.fade(format!("find-bar:{pane_key}"), true);
        ui.overlay(cpui::Place::At(bar_x, bar_y)).children(|ui| {
            let t = crate::tokens::tokens(ui.theme().is_dark());
            // `resp` identifies THIS bar's input — with several find
            // bars open, only the focused one's Enter/Escape may act
            // (raw `ui.input().keys` is window-global).
            let mut input_resp = None;
            ui.row()
                .gap(4.0)
                .items_center()
                .p(4.0)
                .rounded(6.0)
                .border(1.0, t.border)
                .bg(t.popover)
                .opacity(open_t)
                .children(|ui| {
                    if let Some(needle) = needle.clone() {
                        let mut value = needle.borrow_mut();
                        input_resp = Some(
                            ui.text_input(&mut value)
                                .w(160.0)
                                .placeholder("Search")
                                .autofocus()
                                .response(),
                        );
                    }
                    ui.text(matches.to_string())
                        .text_size(11.0)
                        .text_color(t.muted_foreground);
                    if ui.button("↑").ghost().small().clicked() {
                        host.find_step(&find_key, "older");
                    }
                    if ui.button("↓").ghost().small().clicked() {
                        host.find_step(&find_key, "newer");
                    }
                    if ui.button("×").ghost().small().clicked() {
                        host.close_find(&find_key);
                    }
                });
            // Enter steps newer, Shift+Enter older, Escape closes —
            // the Electron `onKeyDown` contract. `submitted`/`focused`
            // are per-element, so only the bar whose input holds focus
            // reacts; the editor's own Escape handling (blur) is
            // harmless next to `close_find`.
            let shift = ui.input().shift;
            let escape = ui.input().keys.contains(&Key::Escape);
            if let Some(resp) = input_resp {
                if resp.submitted() {
                    host.find_step(&find_key, if shift { "older" } else { "newer" });
                }
                if resp.focused() && escape {
                    host.close_find(&find_key);
                }
            }
        });
    }

    // Awaiting-input badge (issue #1248 — the `awaitingPrompt` overlay
    // of `PaneTerminal.tsx` / GPUI #686): top-center pill while the
    // screen's bottom rows show a known input-wait prompt. Top edge,
    // not bottom — the prompt itself lives on the screen's bottom
    // rows, so a bottom overlay would cover the very text the badge
    // exists to make visible (issue #651).
    if let Some(prompt) = host.awaiting_prompt(&pane_key) {
        let rect = frame.rect();
        let t = tokens;
        let pill_w = 420.0_f32.min((rect.w - 16.0).max(120.0));
        let pill_x = rect.x + (rect.w - pill_w) / 2.0;
        let key = pane_key.clone();
        ui.overlay(cpui::Place::At(pill_x, rect.y + 8.0)).children(|ui| {
            ui.row()
                .w(pill_w)
                .gap(8.0)
                .items_center()
                .px(10.0)
                .py(6.0)
                .rounded(6.0)
                .border(1.0, t.border)
                .bg(t.popover)
                .children(|ui| {
                    ui.text("Program is waiting for input — ")
                        .text_size(11.0)
                        .text_color(t.muted_foreground);
                    ui.text(prompt)
                        .text_size(11.0)
                        .text_color(t.foreground)
                        .truncate();
                    if ui.button("Send Enter").small().clicked() {
                        host.send_enter(&key);
                    }
                });
        });
    }

    frame.rect()
}

#[allow(clippy::too_many_arguments)]
fn pane_title_bar(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    machine: &str,
    pane_id: &str,
    pane: &PaneInfo,
    title: &str,
    show_controls: bool,
    zoomed: bool,
    show_overflow: bool,
    cx: &MountCx,
) -> [cpui::Response; 2] {
    let theme = ui.theme();
    let t = crate::tokens::tokens(theme.is_dark());
    // Ease the control hover backgrounds like the Web leg's
    // `transition-colors` (issue #1594): `control_hover_prev` holds
    // last frame's publishes (rotated once per frame in `pane_grid`);
    // each button eases toward the previous state (one-frame lag,
    // same approximation as `tab_hover`).
    let prev_hover = cx.control_hover_prev.borrow();
    let (title_response, response) = ui
        .row()
        .w_fill()
        .h(PANE_HEADER_H)
        .pl(PANE_BODY_INSET)
        .pr(6.0)
        .items_center()
        .gap(6.0)
        .children_with_response(|ui| {
            let status = pane_icon_status(
                pane.agent.as_deref().is_some_and(|kind| !kind.is_empty()),
                pane.agent_status.as_deref(),
            );
            pane_icon(ui, 1, status, true);
            let (_, title_hit) = ui
                .row()
                .w_fill()
                .min_w(0.0)
                .overflow_hidden()
                .children_with_response(|ui| {
                    ui.text(title)
                        .text_size(12.0)
                        .font_medium()
                        .text_color(theme.muted_foreground)
                        .truncate();
                });
            if title_hit.hovered() && pane.agent.is_some() {
                pane_status_tooltip(ui, title_hit.rect(), pane);
            }
            if !show_controls {
                return title_hit;
            }
            ui.row().gap(2.0).items_center().children(|ui| {
                for (glyph, label, method, direction) in [
                    (
                        Icon::Columns2,
                        "Split pane right",
                        "pane.split",
                        Some("right"),
                    ),
                    (Icon::Rows2, "Split pane down", "pane.split", Some("down")),
                    (
                        if zoomed {
                            Icon::Minimize2
                        } else {
                            Icon::Maximize2
                        },
                        "Toggle pane zoom",
                        "pane.zoom",
                        None,
                    ),
                    (Icon::X, "Close pane", "pane.close", None),
                ] {
                    let hover_key = format!("{pane_id}:{label}");
                    let hover_t = ui.animate(
                        format!("pane-ctl:{hover_key}"),
                        if prev_hover.contains(&hover_key) {
                            1.0
                        } else {
                            0.0
                        },
                    );
                    let (_, button) = aria_row(ui, Role::Button, label)
                        .w(20.0)
                        .h(20.0)
                        .rounded(4.0)
                        .items_center()
                        .justify_center()
                        .bg(t.bg_clear.mix(theme.muted, hover_t))
                        .children_with_response(|ui| icon(ui, glyph, 12.0, theme.muted_foreground));
                    if button.hovered() {
                        ui.set_cursor(CursorIcon::Pointer);
                        cx.control_hover.borrow_mut().insert(hover_key);
                    }
                    ui.tooltip(&button, label);
                    if button.clicked() {
                        let params = match direction {
                            Some(direction) => serde_json::json!({
                                "direction": direction,
                                "target_pane_id": pane_id,
                                "focus": true,
                            }),
                            None => serde_json::json!({ "pane_id": pane_id }),
                        };
                        let _ = bridge.rpc(machine, method, params);
                    }
                }
                if show_overflow {
                    pane_overflow_button(ui, cx, pane_id, &prev_hover);
                }
            });
            title_hit
        });
    [title_response, response]
}

fn pane_overflow_button(
    ui: &mut Ui<'_>,
    cx: &MountCx,
    pane_id: &str,
    prev_hover: &std::collections::HashSet<String>,
) {
    let theme = ui.theme();
    let t = crate::tokens::tokens(theme.is_dark());
    let hover_key = format!("{pane_id}:Pane actions");
    let hover_t = ui.animate(
        format!("pane-ctl:{hover_key}"),
        if prev_hover.contains(&hover_key) {
            1.0
        } else {
            0.0
        },
    );
    let (_, button) = aria_row(ui, Role::Button, "Pane actions")
        .w(20.0)
        .h(20.0)
        .rounded(4.0)
        .items_center()
        .justify_center()
        .bg(t.bg_clear.mix(theme.muted, hover_t))
        .children_with_response(|ui| icon(ui, Icon::Ellipsis, 12.0, theme.muted_foreground));
    if button.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
        cx.control_hover.borrow_mut().insert(hover_key);
    }
    ui.tooltip(&button, "Pane actions");
    if button.clicked() {
        // Toggle: a trigger press while its menu is open begins the
        // exit fade; a press mid-exit reopens it. Off-trigger presses
        // still light-dismiss via the overlay.
        let mut anchor = cx.pane_menu.borrow_mut();
        match anchor.as_mut() {
            Some(slot) if slot.closing => slot.closing = false,
            Some(slot) => slot.closing = true,
            None => {
                *anchor = Some(PaneMenuAnchor {
                    rect: button.rect(),
                    closing: false,
                });
            }
        }
        ui.request_repaint();
    }

    // Capture uses the same dropdown state and waits for real trigger bounds.
    if cx.pane_menu.borrow().is_none()
        && cx.capture_action.borrow().as_deref() == Some("pane-menu")
    {
        let rect = button.rect();
        if rect.w > 0.0 && rect.h > 0.0 {
            *cx.pane_menu.borrow_mut() = Some(PaneMenuAnchor {
                rect,
                closing: false,
            });
            *cx.capture_action.borrow_mut() = None;
        }
        ui.request_repaint();
    }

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
        ..
    } = chrome;
    let (win_w, win_h) = ui.window_size();
    let sheet_w = narrow_sheet_width(win_w);
    let open_t = ui.fade("narrow-panel-sheet", true);
    // Scrim: `SheetBackdrop` — `backdrop-blur-xs` + `bg-background/60`
    // painted by `App::paint` on `SCRIM_TAG`. A transparent layer on
    // top keeps the light-dismiss press: anywhere on it closes, the
    // canonical `Sheet`/`Dialog` outside-press close. The scrim paint
    // is a shared `App::paint` tag, so its alpha cannot track the
    // sheet's open transition — the panel carries the motion.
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
    ui.overlay(cpui::Place::Exact(win_w - sheet_w, 0.0)).children(|ui| {
        // Explicit window height — `h_fill` inside an `Exact` overlay
        // resolves against the overlay's own (unbounded) box, not the
        // window, so the sheet would collapse to content height.
        ui.column()
            .w(sheet_w)
            .h(win_h)
            .opacity(open_t)
            .offset((1.0 - open_t) * sheet_w, 0.0)
            .children(|ui| {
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
                        caption_visible: false,
                        caption_t: 1.0,
                        open_t: 1.0,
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
    let PanelChrome {
        scope,
        dark,
        max_w,
        caption_visible,
        caption_t,
        open_t,
    } = chrome;
    let state = panel.store.get(scope);
    // Canonical renders the column whenever `isOpen`, including with
    // zero surfaces (the "Open a surface" launcher below). The docked
    // collapse ease keeps `open_t > 0` after `is_open` flips — the
    // column stays mounted and shrinks instead of vanishing (#1561).
    if !state.is_open && open_t <= 0.0 {
        return;
    }
    panel.ensure_cx(dark);
    let theme = ui.theme();
    let t = tokens(dark);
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
    let hovered_chip = panel.panel_chip_hover.take();
    // Canonical `clampedWidth`: the stored width is never rewritten by
    // the cap — only the painted column clamps, so the panel restores
    // when the window grows back.
    // Docked open/close scales the column with the transition progress
    // (#1561); the Sheet passes `open_t = 1.0` and keeps `sheet_w`.
    let panel_w =
        sheet_w.unwrap_or_else(|| panel.panel_width.clamp(PANEL_MIN_WIDTH, max_w)) * open_t;
    // Canonical surface tone differs by chrome: the docked column root
    // is `bg-background` (#000), while the narrow `SheetPopup` surface
    // is `bg-popover` (the frame is a transparent fragment, so the
    // popover token shows through the whole sheet). Both resolve to
    // the `card` token for the painted interior (see below) — kept
    // distinct so a future popover/card divergence stays correct.
    let panel_bg = if sheet_w.is_some() {
        crate::tokens::tokens(dark).popover
    } else {
        crate::tokens::tokens(dark).card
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
                // borders are uniform-only. Hidden in the last frames of
                // the collapse ease, where `panel_w` drops under 1px
                // (#1561).
                if panel_w >= 1.0 {
                    ui.column().w(1.0).h_fill().bg(theme.border);
                }
                ui.column()
                    .w((panel_w - 1.0).max(0.0))
                    .h_fill()
                    // Pen right-panel interior (`Panel Tab Bar` goOMN +
                    // `Surface Host` cMhrY) fills `scm-bg` = `card`
                    // (#0D0D0D dark / #FFF light); the docked panel's
                    // `bg-background` only shows in the 8px window
                    // gutter outside the panel. Narrow sheet mode uses
                    // `bg-popover` — the same token value (see
                    // `panel_bg`).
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
                                let caption_slot = if caption_visible { 142.0 } else { 0.0 };
                                let capsule_w = (panel_w - 15.0 - 28.0 - caption_slot).max(0.0);
                                ui.row()
                                    .w(Sizing::Fit)
                                    .max_w(capsule_w)
                                    .h(32.0)
                                    .p(2.0)
                                    .border(1.0, t.border)
                                    .rounded(16.0)
                                    .bg(t.control_bg)
                                    .gap(2.0)
                                    .items_center()
                                    .overflow_hidden()
                                    .children(|ui| {
                                let tabs_w = (capsule_w - 32.0).max(0.0);
                                let chevrons = ui.local("panel-tab-overflow", || false);
                                let tabs_max_w = (tabs_w - if chevrons { 52.0 } else { 0.0 }).max(0.0);
                                let (chip_rects, strip) = tracked_tab_strip(ui, "Panel tabs", tabs_max_w, |ui, viewport| {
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
                                            let title = surface.title();
                                            let pane = surface_tab_scope(surface, snapshot);
                                            let chip_label = pane.as_ref().map_or_else(
                                                || title.to_string(),
                                                |pane| format!("{title} · {pane}"),
                                            );
                                            ui.key((scope, &sid), |ui| {
                                            aria_surface(
                                                ui,
                                                Role::ListItem,
                                                &chip_label,
                                                false,
                                                false,
                                                |ui| {
                                                    let chip = ui
                                                        .row()
                                                        .style(if is_active {
                                                            Raised::Tab.surface(cpui::Style::row(), t)
                                                        } else {
                                                            cpui::Style::row().border(1.0, t.bg_clear)
                                                        })
                                                        .h(26.0)
                                                        .items_center()
                                                        .gap(6.0)
                                                        .px(9.0)
                                                        .rounded(13.0)
                                                        .when(!is_active, |r| {
                                                            r.hover(|s| s.bg(theme.muted))
                                                        })
                                                        .when(is_dragged, |r| r.opacity(0.5));
                                                    let ((chip_resp, close), chip_hit) = chip
                                                        .children_with_response(|ui| {
                                                            let (_, chip_resp) =
                                                                aria_row(
                                                                    ui,
                                                                    Role::Button,
                                                                    &chip_label,
                                                                )
                                                                .keyboard_button()
                                                                .items_center()
                                                                .gap(6.0)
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
                                                    .offset(-11.0, 0.0)
                                                    .bg(primary)
                                                    .children(|_| {});
                                                                            });
                                                                    }
                                                                    icon(ui, surface_icon(surface.kind()), 16.0, theme.muted_foreground);
                                                                    let label_w = (viewport - 62.0).clamp(0.0, 160.0);
                                                                    if let Some(pane) = pane.as_ref() {
                                                                        tab_label_with_suffix(
                                                                            ui, title, &format!(" · {pane}"), label_w, is_active,
                                                                        );
                                                                    } else {
                                                                        tab_label(ui, title, label_w, is_active);
                                                                    }
                                                                });
                                                            let close_focused = ui.local("close-focused", || false);
                                                            let show_close = is_active
                                                                || chip_resp.focused() || close_focused
                                                                || hovered_chip.as_deref()
                                                                    == Some(sid.as_str());
                                                            let close = if show_close {
                                                                let close_label =
                                                                    format!("Close {chip_label}");
                                                                let (_, x) = aria_row(
                                                                    ui,
                                                                    Role::Button,
                                                                    &close_label,
                                                                )
                                                                .keyboard_button()
                                                                .w(14.0)
                                                                .h(14.0)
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
                                                                Some(x)
                                                            } else {
                                                                ui.row().w(14.0).h(14.0);
                                                                None
                                                            };
                                                            if ui.local_mut("close-focused", || false, |focused| {
                                                                let next = close.is_some_and(|close| close.focused());
                                                                let changed = *focused != next;
                                                                *focused = next;
                                                                changed
                                                            }) {
                                                                ui.request_repaint();
                                                            }
                                                            (chip_resp, close)
                                                        });
                                                    if chip_hit.hovered() {
                                                        panel.panel_chip_hover = Some(sid.clone());
                                                        ui.set_cursor(CursorIcon::Pointer);
                                                    }
                                                    if chip_hit.pressed() && ui.input().pressed
                                                        && !close.is_some_and(|close| close.pressed())
                                                    {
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
                                                    if (chip_hit.clicked() || chip_resp.clicked())
                                                        && !chip_dragging
                                                        && !close.is_some_and(|close| close.clicked())
                                                    {
                                                        #[cfg(test)]
                                                        {
                                                            panel.panel_chip_activations += 1;
                                                        }
                                                        panel.store.activate_surface(scope, &sid);
                                                    }
                                                    // Full-chip rect for the drag state
                                                    // machine — `chip_hit` covers padding +
                                                    // close slot, the union the canonical
                                                    // `draggable` chip occupies.
                                                    rects.push((sid.clone(), chip_hit.rect()));
                                                },
                                            );
                                            });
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
                                let metrics = strip.metrics;
                                let (overflow, can_left, can_right) = metrics
                                    .map(|m| {
                                        (
                                            m.extent > tabs_w + 0.5,
                                            m.offset > 1.0,
                                            m.offset < (m.extent - m.viewport) - 1.0,
                                        )
                                    })
                                    .unwrap_or((false, false, false));
                                if chevrons != overflow {
                                    ui.local_mut("panel-tab-overflow", || false, |value| *value = overflow);
                                    ui.request_repaint();
                                }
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
                                        if let Some((x, y)) = ui.input().pointer {
                                            if !drag.active && (x - drag.start_x).abs() > 4.0 {
                                                drag.active = true;
                                            }
                                            if drag.active {
                                                for (idx, surface) in
                                                    state.surfaces.iter().enumerate()
                                                {
                                                    let id = surface.id();
                                                    if id == drag.id {
                                                        continue;
                                                    }
                                                    if let Some((_, r)) = chip_rects.iter().find(|(tab, _)| tab == id)
                                                    {
                                                        if strip.rect.contains(x, y) && r.contains(x, y) {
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
                                                .map(|(x, y)| {
                                                    strip.rect.contains(x, y) && chip_rects.iter().any(|(id, r)| {
                                                        *id != drag_id && r.contains(x, y)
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
                                let selection = active_id.as_deref().map(|id| (machine, workspace_id.unwrap_or(""), id));
                                let chip = active_id.as_ref().and_then(|id| {
                                    chip_rects.iter().find_map(|(tab, rect)| (tab == id).then_some(*rect))
                                });
                                TabReveal::update(
                                    ui, selection, &strip, chip, chip_rects.first().map(|(_, rect)| *rect),
                                    panel.panel_chip_drag.is_some(), chevrons != overflow, false,
                                );
                                // Overflow chevron group — canonical renders it
                                // only while the strip overflows; each ghost
                                // icon-xs button pages `max(120, viewport * 0.75)`
                                // and disables at its edge (`TAB_SCROLL_EDGE_
                                // TOLERANCE = 1`).
                                if chevrons {
                                    for (dir, enabled, glyph, chev_label) in [
                                        (-1.0_f32, can_left, Icon::ChevronLeft, "Scroll tabs left"),
                                        (
                                            1.0_f32,
                                            can_right,
                                            Icon::ChevronRight,
                                            "Scroll tabs right",
                                        ),
                                    ] {
                                        let (_, chev) = aria_row(ui, Role::Button, chev_label)
                                            .keyboard_button()
                                            .disabled(!enabled)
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
                                                    strip.handle,
                                                    (m.offset + step).clamp(0.0, max),
                                                );
                                                ui.request_repaint();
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
                                    .keyboard_button()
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
                                    *pm = if pm.is_some() { None } else { Some(add) };
                                } else if panel.cx.panel_add_menu.borrow().is_some() {
                                    *panel.cx.panel_add_menu.borrow_mut() = Some(add);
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
                                        *panel.cx.panel_add_menu.borrow_mut() = Some(add);
                                        *panel.cx.capture_action.borrow_mut() = None;
                                    }
                                }
                                    });
                                // "Hide panel" — `setPanelOpen(scope, false)` keeps
                                // surfaces for reopen.
                                let (_, hide) = aria_row(ui, Role::Button, "Hide panel")
                                    .keyboard_button()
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
                                if caption_visible {
                                    caption_buttons(ui, caption_t);
                                }
                            });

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
                        // Resolve the workspace the same way the canvas
                        // does: a stale route id falls back to the
                        // snapshot's focused workspace instead of
                        // leaving Source Control on "Pane unavailable".
                        let git_workspace = derive_workspace(snapshot, workspace_id)
                            .workspace
                            .and_then(|ws| ws.workspace_id.as_deref());
                        for surface in &state.surfaces {
                            match surface.kind() {
                                "projects" => panel.data.ensure_projects(bridge, machine),
                                "machines" => panel.data.ensure_machines(bridge, machine, pump_now),
                                "sessions" => panel.data.ensure_sessions(bridge, machine, pump_now),
                                // `McpSurface` mount effect — refresh while the
                                // status reads `loading`; the store dedups.
                                "mcp" => panel.data.ensure_mcp(bridge, machine, pump_now),
                                "usage" => {
                                    panel.data.ensure_usage(bridge, machine, pump_now);
                                    if let Some(ms) = panel.data.usage_debounce_remaining(machine, pump_now) {
                                        ui.request_repaint_after(Duration::from_millis(ms));
                                    }
                                }
                                // `AutomationsSurface` mount path — store refresh
                                // heartbeat + capability probe.
                                "automations" => {
                                    panel.data.ensure_automations(bridge, machine, pump_now)
                                }
                                // `ConversationsSurface` mount path — store
                                // refresh heartbeat + capability cache.
                                "conversations" => {
                                    panel.data.ensure_conversations(bridge, machine, pump_now)
                                }
                                // `CheckpointsSurface` mount path —
                                // capability TTL probe + gated
                                // list/show/diff reads (#1815).
                                "checkpoints" => {
                                    panel.data.ensure_checkpoints(
                                        bridge,
                                        machine,
                                        &format!("{scope}\ncheckpoints"),
                                        pump_now,
                                    );
                                }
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
                                // Source Control (`git`) — status/files/
                                // diff ensure keyed by the surface's pane.
                                "git" => {
                                    if let Some(pane_id) = surface.pane_id().filter(|_| state.is_open) {
                                        panel.data.ensure_git_surface(
                                            bridge, machine, git_workspace, pane_id, pump_now,
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }

                        // Active surface content — Pen `Surface Host`
                        // (`cMhrY`) fills `scm-bg` = `card` (#0D0D0D),
                        // distinct from the docked panel's `bg-background`.
                        ui.column()
                            .w_fill()
                            .h_fill()
                            .bg(crate::tokens::tokens(dark).card)
                            .children(|ui| {
                            match active.as_ref().map(|s| s.kind()) {
                                Some("projects") => {
                                    if let Some(registry) = panel.data.projects(machine) {
                                        crate::components::projects_surface::render_live(ui, registry, &mut panel.cx);
                                    }
                                }
                                Some("machines") => machines_surface(ui, panel, bridge, machine),
                                Some("usage") => {
                                    let props = panel.data.usage_props(machine);
                                    crate::components::usage_surface::render_live(ui, props, &mut panel.cx);
                                }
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
                                Some("git") => {
                                    let pane_id = active.as_ref().and_then(|s| s.pane_id()).unwrap_or("");
                                    let props = panel.data.git_panel_props(bridge, machine, git_workspace, pane_id);
                                    crate::components::git_surface::render_live(ui, &props, &mut panel.cx);
                                }
                                Some("checkpoints") => {
                                    let props = panel.data.checkpoints_props(
                                        machine,
                                        &format!("{scope}\ncheckpoints"),
                                    );
                                    crate::components::checkpoints_surface::render_live(
                                        ui, &props, &mut panel.cx,
                                    );
                                }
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

    if panel.panel_chip_hover != hovered_chip {
        ui.request_repaint();
    }

    // Drain component click events — route by the active surface kind:
    // machines Refresh/Probe and sessions row/dialog/binding actions
    // arrive as `click:*` records.
    let events = std::mem::take(&mut panel.cx.events);
    let active_kind = active.as_ref().map(|s| s.kind());
    let now = panel.now_ms();
    for event in events {
        if active_kind == Some("usage")
            && (event.starts_with("usage:") || event == "click:Refresh usage")
        {
            panel.data.usage_action(bridge, machine, &event, now);
            ui.request_repaint();
            continue;
        }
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
        } else if active_kind == Some("machines") {
            panel.data.machines_action(bridge, machine, &event, now);
            ui.request_repaint();
        } else if active_kind == Some("git") && state.is_open {
            if let Some(pane_id) = active.as_ref().and_then(|s| s.pane_id()) {
                panel.data.git_action(bridge, machine, pane_id, &event, now);
                ui.request_repaint();
            }
        } else if active_kind == Some("checkpoints") && state.is_open {
            panel.data.checkpoints_action(
                bridge,
                machine,
                &format!("{scope}\ncheckpoints"),
                &event,
                now,
            );
            ui.request_repaint();
        } else if active_kind == Some("projects") {
            panel.data.projects_action(bridge, machine, &event);
            ui.request_repaint();
        }
    }
}

fn surface_launcher_row(
    ui: &mut Ui<'_>,
    store: &mut RightPanelStore,
    scope: &str,
    action: &SurfaceAction,
) {
    let theme = ui.theme();
    let accent = crate::tokens::tokens(ui.theme().is_dark()).accent;
    let enabled = action.enabled && action.surface.is_some();
    let (_, response) = aria_row(ui, Role::Button, action.label)
        .h(32.0)
        .w_fill()
        .px(10.0)
        .gap(10.0)
        .items_center()
        .rounded(6.0)
        .when(enabled, |x| x.hover(|s| s.bg(accent.alpha(0.6))))
        .when(!enabled, |x| x.opacity(0.5))
        .disabled(!enabled)
        .children_with_response(|ui| {
            icon(ui, action.icon, 16.0, theme.muted_foreground);
            ui.text(action.label).text_size(14.0).text_color(theme.foreground);
        });
    if enabled && response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    if enabled && response.clicked() {
        if let Some(surface) = action.surface.clone() {
            store.open_surface(scope, surface);
        }
    }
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
                            surface_launcher_row(ui, &mut panel.store, scope, action);
                        }
                    });
                });
            });
    });
}

/// Pen `akjEC` launcher. The panel store remains the owner of surface actions.
fn panel_add_menu(
    ui: &mut Ui<'_>,
    panel: &mut PanelState,
    scope: &str,
    focused_pane: Option<&str>,
    trigger: cpui::Response,
    router: &mut Router,
) {
    enum Choice {
        Surface(RightPanelSurface),
        Settings,
    }
    const ROW_HEIGHT: f32 = 28.0;
    const INSET: f32 = 4.0;
    const SEPARATOR_HEIGHT: f32 = 9.0;
    const PEN_ORDER: [&str; 8] = [
        "git", "agent-details", "worktrees", "checkpoints", "projects",
        "automations", "conversations", "artifacts",
    ];

    let mut actions = panel_add_actions(focused_pane);
    actions.sort_by_key(|action| action.surface.as_ref().map_or(0, |surface| {
        PEN_ORDER.iter().position(|kind| *kind == surface.kind()).unwrap_or(PEN_ORDER.len())
    }));
    let t = crate::tokens::tokens(ui.theme().is_dark());
    let highlight = if ui.theme().is_dark() {
        cpui::Color::hex(0xffffff).alpha(10.0 / 255.0)
    } else {
        t.accent
    };
    let (window_width, window_height) = ui.window_size();
    let viewport_height = (window_height - 2.0 * (cpui::FLOAT_GAP + INSET)).max(0.0);
    let menu_height = (ROW_HEIGHT * (actions.len() + 1) as f32 + SEPARATOR_HEIGHT).min(viewport_height);
    let menu_width = 180.0_f32.min((window_width - 2.0 * cpui::FLOAT_GAP).max(0.0));
    let open_t = ui.fade("panel-add-menu", true);
    let style = crate::components::overlay::centered_glass_surface(t, 8.0)
        .w(menu_width)
        .p(INSET)
        .backdrop_blur(16.0)
        .shadow(32.0, 12.0, t.overlay_shadow)
        .opacity(open_t);

    let item = |ui: &mut Ui<'_>, label, glyph, enabled| {
        let (response, _) = ui.menu_item_content(
            label,
            enabled,
            |highlighted| cpui::Style::row()
                .w_fill().h(ROW_HEIGHT).px(8.0).gap(8.0).items_center().rounded(4.0)
                .opacity(if enabled { 1.0 } else { 0.5 })
                .bg(if highlighted { highlight } else { t.bg_clear }),
            |ui, _| {
                icon(ui, glyph, 16.0, t.muted_foreground);
                ui.text(label).w_fill().truncate().text_size(13.0).text_color(t.foreground);
            },
        );
        if enabled && response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        response.clicked()
    };

    // Keep the press that dismisses the popup away from the canvas and PTY.
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, backdrop) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if backdrop.clicked() {
            *panel.cx.panel_add_menu.borrow_mut() = None;
            ui.focus(&trigger);
        }
    });
    if panel.cx.panel_add_menu.borrow().is_none() {
        return;
    }
    let place = cpui::Place::Anchored {
        anchor: trigger.rect(),
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
        gap: 6.0,
    };
    let mut choice = None;
    let result = ui.anchored_menu_content("Add surface", place, style, &trigger, |ui| {
        ui.scroll().w_fill().h(menu_height).children(|ui| {
            for action in actions {
                let clicked = item(ui, action.label, action.icon, action.enabled && action.surface.is_some());
                if let Some(surface) = action.surface.filter(|_| clicked) {
                    choice = Some(Choice::Surface(surface));
                }
            }
            ui.column().w_fill().py(4.0).children(|ui| {
                ui.column().w_fill().h(1.0).bg(t.overlay_border);
            });
            if item(ui, "Settings…", Icon::Settings, true) {
                choice = Some(Choice::Settings);
            }
        });
    });
    if !matches!(result, Some(((), false))) {
        *panel.cx.panel_add_menu.borrow_mut() = None;
    }
    match choice {
        Some(Choice::Surface(surface)) => panel.store.open_surface(scope, surface),
        Some(Choice::Settings) => router.navigate(&Router::settings_hash(None)),
        None => {}
    }
}

/// `machines.surface` — ensure data, build live props, render the
/// ported fixture component through the panel's MountCx.
fn machines_surface(ui: &mut Ui<'_>, panel: &mut PanelState, bridge: &BridgeHost, machine: &str) {
    let now = panel.now_ms();
    panel.data.ensure_machines(bridge, machine, now);
    let props = panel.data.machines_props(machine);
    crate::components::machines_surface::render_fixture(ui, &props, &[], &mut panel.cx);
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
    use std::sync::Arc;

    struct FixtureApp {
        shell: ShellView,
        bridge: BridgeHost,
        router: Router,
        terminal: TerminalHost,
    }

    impl cpui::App for FixtureApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.shell.ui(ui, &mut self.bridge, &mut self.router, &mut self.terminal);
        }

        fn paint(&mut self, tag: u32, frame: &mut cpui::Frame<'_>, rect: cpui::Rect) {
            self.terminal.paint(tag, frame, rect);
        }
    }

    fn capture_context_menu(
        target: &cpui::Offscreen,
        bounds: cpui::accesskit::Rect,
        name: &str,
        scale: f32,
    ) {
        let Some(dir) = std::env::var_os("HOXAY_CONTEXT_MENU_EVIDENCE_DIR") else { return };
        let frame = target.snapshot();
        let pixel = |logical: f64| (logical * f64::from(scale)).round() as u32;
        let x0 = pixel(bounds.x0 - 8.0);
        let y0 = pixel(bounds.y0 - 8.0);
        let width = pixel(bounds.x1 + 8.0).min(frame.width) - x0;
        let height = pixel(bounds.y1 + 12.0).min(frame.height) - y0;
        image::RgbaImage::from_fn(width, height, |x, y| {
            let index = ((y0 + y) * frame.width + x0 + x) as usize;
            let [a, r, g, b] = frame.pixels[index].to_be_bytes();
            image::Rgba([r, g, b, a])
        }).save(std::path::Path::new(&dir).join(format!("{name}-{scale}x.png")))
            .expect("save highlighted menu evidence");
    }

    #[test]
    fn windows_caption_draws_pen_targets_and_dispatches_window_operations() {
        struct CaptionApp;
        impl cpui::App for CaptionApp {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                caption_buttons(ui, 1.0);
            }
        }

        let mut offscreen =
            cpui::Offscreen::with_fonts(138.0, 40.0, 1.0, &cpui::FontSet::default()).unwrap();
        let mut ctx = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = CaptionApp;
        let bounds = |ctx: &cpui::Context, label: &str| {
            ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
                (node.label() == Some(label)).then(|| node.bounds()).flatten()
            })
        };
        ctx.frame(&mut offscreen, &mut app);
        for (index, label) in ["Minimize", "Maximize", "Close"].into_iter().enumerate() {
            let rect = bounds(&ctx, label).expect("windowed caption control");
            assert_eq!((rect.x0, rect.x1 - rect.x0, rect.y1 - rect.y0), (46.0 * index as f64, 46.0, 32.0));
        }

        let click = |ctx: &mut cpui::Context, offscreen: &mut cpui::Offscreen, app: &mut CaptionApp, x| {
            ctx.inject_input(|input| {
                input.pointer = Some((x, 16.0));
                input.pressed = true;
                input.down = true;
            });
            ctx.frame(offscreen, app);
            ctx.inject_input(|input| {
                input.released = true;
                input.down = false;
            });
            ctx.frame(offscreen, app)
        };
        assert!(click(&mut ctx, &mut offscreen, &mut app, 23.0).minimize_window);
        assert!(click(&mut ctx, &mut offscreen, &mut app, 69.0).toggle_maximized);
        assert!(click(&mut ctx, &mut offscreen, &mut app, 115.0).close_window);

        ctx.set_window_fullscreen(true);
        ctx.frame(&mut offscreen, &mut app);
        assert!(bounds(&ctx, "Maximize").is_none());
        assert!(bounds(&ctx, "Restore").is_some());
        let output = click(&mut ctx, &mut offscreen, &mut app, 69.0);
        assert_eq!(output.fullscreen, Some(false));
        assert!(!output.toggle_maximized);
    }

    #[test]
    fn stale_workspace_draws_the_canvas_edge_and_recovery_control() {
        for dark in [true, false] {
            for scale in [1usize, 2] {
                let mut bridge = BridgeHost::isolated_for_test();
                bridge.machines.push(serde_json::from_value(json!({
                    "id": "lab", "label": "Lab", "status": "offline", "detail": "Fixture disconnected",
                })).unwrap());
                bridge.snapshots.insert("lab".into(), SessionSnapshot::default());
                let mut shell = ShellView::new_for_test();
                shell.capture = Some(CaptureFrame::for_test());
                let mut router = Router::new_default();
                router.navigate(&Router::workspace_hash("lab", "fixture-workspace"));
                let fonts = crate::tokens::product_fonts();
                let mut target = cpui::Offscreen::with_fonts(1000.0, 650.0, scale as f32, &fonts).unwrap();
                let mut context = cpui::Context::new(crate::story_app::cpui_theme(dark));
                let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
                context.frame(&mut target, &mut app);
                let observation = app.shell.capture.as_ref().unwrap().last_shell().unwrap();
                assert_eq!(observation.canvas, "stale");
                assert!(observation.visible_pane_ids.is_empty());
                let tree = context.accessibility();
                assert!(tree.nodes.iter().any(|(_, node)| {
                    node.role() == Role::Button && node.label() == Some("Reconnect") && !node.is_disabled()
                }));

                let snap = target.snapshot();
                let pixel = |y: usize| snap.pixels[(y * scale) * snap.width as usize + 640 * scale];
                assert_ne!(pixel(HEADER_HEIGHT as usize), pixel(HEADER_HEIGHT as usize + 6),
                    "stale canvas inner edge in dark={dark} at {scale}×");
            }
        }
    }

    #[test]
    fn capture_reports_the_route_workspace_and_only_the_rendered_zoomed_pane() {
        use protocol_codec::ClientFrame;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1" },
                { "workspace_id": "w2", "active_tab_id": "t2" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1" },
                { "workspace_id": "w2", "tab_id": "t2" }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t2" },
                { "pane_id": "p2", "tab_id": "t2", "focused": true }
            ],
            "layouts": [{ "workspace_id": "w2", "tab_id": "t2", "zoomed": true, "focused_pane_id": "p2" }]
        })).unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        let commands = bridge.record_client_frames();
        bridge.snapshots.insert("local".into(), snapshot);
        let mut shell = ShellView::new_for_test();
        shell.capture = Some(CaptureFrame::for_test());
        shell.toggle_sidebar();
        let mut router = Router::new_default();
        router.navigate(&Router::workspace_hash("local", "w2"));
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
        context.frame(&mut offscreen, &mut app);

        let observation = app.shell.capture.as_ref().unwrap().last_shell().unwrap();
        assert_eq!(observation.canvas, "live");
        assert_eq!(observation.workspace_id.as_deref(), Some("w2"));
        assert_eq!(observation.tab_id.as_deref(), Some("t2"));
        assert_eq!(observation.focused_pane_id.as_deref(), Some("p2"));
        assert_eq!(observation.visible_pane_ids, ["p2"]);
        assert!(observation.zoomed);
        assert!(!observation.sidebar_open);
        assert!(observation.overlays.is_empty());

        use cpui::accesskit::Role;

        let (trigger, node) = context
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some("p2 pane"))
            .expect("focused terminal cell");
        let bounds = node.bounds().unwrap();
        let pointer = (bounds.x0 as f32 + 10.0, bounds.y0 as f32 + 10.0);
        context.inject_input(|input| {
            input.pointer = Some(pointer);
            input.secondary = true;
        });
        context.frame(&mut offscreen, &mut app);
        let menu_node = context
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, node)| node.role() == Role::Menu)
            .expect("pane menu")
            .1;
        let bounds = menu_node.bounds().unwrap();
        assert_eq!((bounds.x0 as f32, bounds.y0 as f32), pointer);

        let pane_menu = |app: &FixtureApp| {
            app.shell
                .capture
                .as_ref()
                .unwrap()
                .last_shell()
                .unwrap()
                .overlays
                .iter()
                .find(|overlay| overlay.kind == CaptureOverlayKind::PaneMenu)
                .cloned()
        };
        let recorded = pane_menu(&app).expect("recorded pane menu");
        assert_eq!(recorded.machine_id.as_deref(), Some("local"));
        assert_eq!(recorded.target_id.as_deref(), Some("p2"));
        assert_eq!(
            recorded.pane_items.unwrap().map(|item| item.action),
            [
                PaneMenuAction::Focus,
                PaneMenuAction::SplitRight,
                PaneMenuAction::SplitDown,
                PaneMenuAction::Unzoom,
                PaneMenuAction::ToggleRightClickPassthrough,
                PaneMenuAction::Details,
                PaneMenuAction::CopyOutput,
                PaneMenuAction::EditScrollback,
                PaneMenuAction::Clear,
                PaneMenuAction::Close,
            ]
        );
        context.inject_input(|input| {
            input.pointer = None;
            input.keys.push(Key::Down);
        });
        context.frame(&mut offscreen, &mut app);
        context.inject_input(|input| input.keys.push(Key::Down));
        context.frame(&mut offscreen, &mut app);
        assert!(pane_menu(&app).unwrap().pane_items.unwrap()[1].highlighted);
        capture_context_menu(&offscreen, bounds, "pane-dark", 1.0);

        // Exit fade (issue #1586): the menu stays mounted until the
        // eased value settles — pump virtual frames past theme.motion.
        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump_fade = |context: &mut cpui::Context,
                         offscreen: &mut cpui::Offscreen,
                         app: &mut FixtureApp,
                         frames: usize| {
            for _ in 0..frames {
                now.set(now.get() + std::time::Duration::from_millis(16));
                context.inject_input(|input| input.time = Some(now.get()));
                context.frame(offscreen, app);
            }
        };
        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut offscreen, &mut app);
        pump_fade(&mut context, &mut offscreen, &mut app, 12);
        assert!(pane_menu(&app).is_none());
        assert_eq!(context.accessibility().focus, trigger);
        let splits = || commands.borrow().iter().filter_map(|frame| match frame {
            ClientFrame::Rpc { method, machine, params, .. } if method == "pane.split" => {
                Some((machine.clone(), params.clone()))
            }
            _ => None,
        }).collect::<Vec<_>>();
        assert!(splits().is_empty(), "Escape must not dispatch the highlighted split");
        context.inject_input(|input| {
            input.shift = true;
            input.keys.push(Key::F10);
        });
        context.frame(&mut offscreen, &mut app);
        assert_eq!(pane_menu(&app).unwrap().target_id.as_deref(), Some("p2"));
        assert!(app.terminal.overlay_open);
        context.inject_input(|input| {
            input.shift = false;
            input.keys.push(Key::Down);
        });
        context.frame(&mut offscreen, &mut app);
        context.inject_input(|input| input.keys.push(Key::Down));
        context.frame(&mut offscreen, &mut app);
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut offscreen, &mut app);
        pump_fade(&mut context, &mut offscreen, &mut app, 12);
        assert!(app.terminal.ctx_menu.is_none());
        assert_eq!(context.accessibility().focus, trigger);
        assert_eq!(splits(), [(Some("local".into()), Some(serde_json::from_value(json!({
            "direction": "right", "target_pane_id": "p2", "focus": true
        })).unwrap()))]);

        // Issue #1282: the passthrough item dispatches `pane.input.set`
        // with an absolute `right_click` value; the host client-tracks
        // the flip so the next open toggles back to `herdr`.
        let input_sets = || {
            commands
                .borrow()
                .iter()
                .filter_map(|frame| match frame {
                    ClientFrame::Rpc { method, machine, params, .. }
                        if method == "pane.input.set" =>
                    {
                        Some((machine.clone(), params.clone()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let reopen_menu = |context: &mut cpui::Context,
                           offscreen: &mut cpui::Offscreen,
                           app: &mut FixtureApp| {
            context.inject_input(|input| {
                input.pointer = Some(pointer);
                input.secondary = true;
            });
            context.frame(offscreen, app);
        };
        reopen_menu(&mut context, &mut offscreen, &mut app);
        let items = pane_menu(&app).unwrap().pane_items.unwrap();
        assert_eq!(items[4].action, PaneMenuAction::ToggleRightClickPassthrough);
        // The menu opens with no highlight; the first Down selects
        // index 0, so index 4 takes five Downs.
        for _ in 0..5 {
            context.inject_input(|input| input.keys.push(Key::Down));
            context.frame(&mut offscreen, &mut app);
        }
        assert!(pane_menu(&app).unwrap().pane_items.unwrap()[4].highlighted);
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut offscreen, &mut app);
        pump_fade(&mut context, &mut offscreen, &mut app, 12);
        assert_eq!(
            input_sets(),
            [(
                Some("local".into()),
                Some(
                    serde_json::from_value(json!({
                        "pane_id": "p2", "right_click": "pane"
                    }))
                    .unwrap()
                )
            )]
        );
        reopen_menu(&mut context, &mut offscreen, &mut app);
        for _ in 0..5 {
            context.inject_input(|input| input.keys.push(Key::Down));
            context.frame(&mut offscreen, &mut app);
        }
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut offscreen, &mut app);
        pump_fade(&mut context, &mut offscreen, &mut app, 12);
        assert_eq!(
            input_sets()[1],
            (
                Some("local".into()),
                Some(
                    serde_json::from_value(json!({
                        "pane_id": "p2", "right_click": "herdr"
                    }))
                    .unwrap()
                )
            )
        );
    }

    fn tab_to(
        context: &mut cpui::Context,
        target: &mut cpui::Offscreen,
        app: &mut impl cpui::App,
        control: cpui::accesskit::NodeId,
    ) {
        for _ in 0..64 {
            context.inject_input(|input| input.keys.push(Key::Tab));
            context.frame(target, app);
            if context.accessibility().focus == control {
                // Tab chooses the next widget after layout. Observe a new
                // product pass with that focus before inspecting its tooltip.
                context.frame(target, app);
                assert_eq!(context.accessibility().focus, control);
                return;
            }
        }
        panic!("control {control:?} is unreachable by Tab");
    }

    #[test]
    fn capture_binds_the_device_add_tooltip_after_the_hover_delay() {
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                check_device_add_tooltip(dark, scale);
            }
        }
    }

    #[test]
    fn workspace_create_keeps_the_remote_selected_while_connecting() {
        let mut rig = workspace_create_fixture();
        let frames = rig.app.bridge.record_client_frames();
        assert_eq!(rig.app.terminal.focused(), Some(TerminalHost::pane_key("local", "p1").as_str()));
        click_device_add(&mut rig, "Remote B");
        if let Some(dir) = std::env::var_os("HOXAY_WORKSPACE_CREATE_EVIDENCE_DIR") {
            let snapshot = rig.target.snapshot();
            image::RgbaImage::from_fn(snapshot.width, snapshot.height, |x, y| {
                let [a, r, g, b] = snapshot.pixels[(y * snapshot.width + x) as usize].to_be_bytes();
                image::Rgba([r, g, b, a])
            })
            .save(std::path::Path::new(&dir).join("remote-create.png"))
            .unwrap();
        }
        assert_eq!(workspace_create_connects(&frames.borrow()), ["remote-b"]);
        assert!(rig.app.bridge.has_pending_workspace_create("remote-b"));
        assert_eq!(rig.app.shell.machine, "remote-b");
        assert_eq!(rig.app.router.route(), &ShellRoute::Workspace {
            machine: Some("remote-b".into()),
            workspace_id: None,
        });
        assert!(rig.app.terminal.focused().is_none());
        rig.frame(|input| input.text.push_str("must not go to an old pane"));
        assert!(!frames.borrow().iter().any(|frame| matches!(
            frame, protocol_codec::ClientFrame::TerminalInput { .. }
        )));
        click_device_add(&mut rig, "Remote B");
        assert_eq!(workspace_create_connects(&frames.borrow()), ["remote-b"]);
    }

    fn workspace_create_fixture() -> TabFixture {
        use herdr_bridge::client_session::SessionHubOptions;
        let mut rig = TabFixture::new();
        let overlapping: SessionSnapshot = serde_json::from_value(fake_herdr_snapshot()).unwrap();
        rig.app.shell.capture = Some(CaptureFrame::for_test());
        rig.app.bridge = BridgeHost::with_fixture_hub(SessionHubOptions {
            connect: Some(Arc::new(|_, _, _| Err(herdr_bridge::HerdrError {
                code: "fixture_offline".into(),
                message: "fixture does not install a live session".into(),
                fields: None,
            }))),
            list_machines: Some(Arc::new(Vec::new)),
            run_herdr: Some(Arc::new(|_, _| panic!("fixture cannot modify the registry"))),
            ..Default::default()
        });
        rig.app.bridge.machines = serde_json::from_value(json!([
            { "id": "local", "label": "Local fixture", "status": "online" },
            { "id": "remote-a", "label": "Remote A", "status": "online" },
            { "id": "remote-b", "label": "Remote B", "status": "online" }
        ])).unwrap();
        for machine in ["local", "remote-a", "remote-b"] {
            rig.app.bridge.snapshots.insert(machine.into(), overlapping.clone());
        }
        rig.app.router.navigate(&Router::workspace_hash("local", "w1"));
        rig.settle();
        rig
    }

    fn click_device_add(rig: &mut TabFixture, label: &str) {
        let row = rig.bounds(Role::Button, label);
        rig.frame(|input| input.pointer = Some((row.x + row.w / 2.0, row.y + row.h / 2.0)));
        rig.frame(|_| {});
        rig.click(&format!("New workspace on {label}"));
    }

    fn workspace_create_connects(frames: &[protocol_codec::ClientFrame]) -> Vec<String> {
        frames.iter().filter_map(|frame| match frame {
            protocol_codec::ClientFrame::MachineConnect { machine, .. } => Some(machine.clone()),
            _ => None,
        }).collect()
    }

    #[test]
    fn workspace_create_correlates_the_ack_and_snapshot_without_stealing_navigation() {
        use protocol_codec::ClientFrame;
        let fake = FakeHerdr::start();
        let pending = ShellRoute::Workspace {
            machine: Some("remote-b".into()),
            workspace_id: None,
        }.hash();
        for (snapshot_first, detach) in [(true, false), (false, false), (true, true)] {
            let mut rig = workspace_create_fixture();
            if !snapshot_first {
                rig.app.bridge.snapshots.insert("remote-b".into(), SessionSnapshot::default());
            }
            let frames = rig.app.bridge.record_client_frames();
            let requests = || frames.borrow().iter().filter_map(|frame| match frame {
                ClientFrame::Rpc { id, machine, method, params, .. } if method == "workspace.create" => {
                    Some((id.clone(), machine.clone(), params.as_ref().and_then(|p| p.get("focus")).cloned()))
                }
                _ => None,
            }).collect::<Vec<_>>();
            click_device_add(&mut rig, "Remote B");
            assert!(requests().is_empty());
            rig.app.bridge.install_fixture_session("remote-b", fake.connector(), Arc::new(NoAttach));
            rig.app.bridge.poll();
            let mut snapshot = fake_herdr_snapshot();
            snapshot["workspaces"].as_array_mut().unwrap().insert(0, json!({"workspace_id": "someone-else"}));
            let deliver_snapshot = |rig: &mut TabFixture, machine: &str, snapshot: &Value| {
                rig.app.bridge.inject_server_frame_for_test(json!({
                    "type": "snapshot", "machine": machine, "snapshot": snapshot,
                }));
                rig.settle();
            };
            deliver_snapshot(&mut rig, "remote-b", &snapshot);
            let sent = requests();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].1.as_deref(), Some("remote-b"));
            assert_eq!(sent[0].2, Some(json!(true)));
            assert_eq!(rig.app.router.current_hash(), pending);
            let reply = |rig: &mut TabFixture, machine: &str, id: &str| {
                rig.app.bridge.inject_server_frame_for_test(json!({
                    "type": "rpc_result", "machine": machine, "id": id, "ok": true,
                    "result": { "workspace": { "workspace_id": "actual" } },
                }));
                rig.settle();
            };
            snapshot["workspaces"].as_array_mut().unwrap().push(json!({
                "workspace_id": "actual", "active_tab_id": "tab-actual", "label": "Created fixture",
            }));
            snapshot["tabs"].as_array_mut().unwrap().push(json!({
                "workspace_id": "actual", "tab_id": "tab-actual",
            }));
            snapshot["panes"].as_array_mut().unwrap().push(json!({
                "workspace_id": "actual", "tab_id": "tab-actual", "pane_id": "pane-actual",
            }));
            snapshot["layouts"].as_array_mut().unwrap().push(json!({
                "workspace_id": "actual", "tab_id": "tab-actual", "focused_pane_id": "pane-actual",
                "panes": [{ "pane_id": "pane-actual", "focused": true,
                    "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 }
                }]
            }));
            deliver_snapshot(&mut rig, "remote-a", &snapshot);
            if snapshot_first {
                deliver_snapshot(&mut rig, "remote-b", &snapshot);
            }
            reply(&mut rig, "remote-a", &sent[0].0);
            reply(&mut rig, "remote-b", "workspace-create-stale");
            assert_eq!(rig.app.router.current_hash(), pending);
            if detach {
                rig.app.router.navigate(&Router::workspace_hash("local", "w1"));
                rig.app.router.navigate(&pending);
            }
            reply(&mut rig, "remote-b", &sent[0].0);
            if !snapshot_first {
                assert_eq!(rig.app.router.current_hash(), pending);
                deliver_snapshot(&mut rig, "remote-b", &snapshot);
            }
            let expected = if detach { pending.clone() } else { Router::workspace_hash("remote-b", "actual") };
            assert_eq!(rig.app.router.current_hash(), expected);
            if !detach {
                let observation = rig.app.shell.capture.as_ref().unwrap().last_shell().unwrap();
                assert_eq!(observation.machine, "remote-b");
                assert_eq!(observation.workspace_id.as_deref(), Some("actual"));
                assert_eq!(observation.focused_pane_id.as_deref(), Some("pane-actual"));
                assert_eq!(rig.app.terminal.focused(), Some(TerminalHost::pane_key("remote-b", "pane-actual").as_str()));
            }
            reply(&mut rig, "remote-b", &sent[0].0);
            assert_eq!(rig.app.router.current_hash(), expected);
            assert_eq!(requests(), sent);
        }
    }

    /// One-machine snapshot for the cross-machine rig — every id is
    /// distinct per machine so a frame routed to the wrong endpoint is
    /// observable on the wire.
    fn cross_machine_snapshot(
        workspace: &str,
        tab: &str,
        pane: &str,
        terminal: &str,
        label: &str,
    ) -> Value {
        json!({
            "protocol": 22,
            "version": "test",
            "focused_workspace_id": workspace,
            "focused_pane_id": pane,
            "workspaces": [
                { "workspace_id": workspace, "label": label,
                  "active_tab_id": tab, "focused": true,
                  "tab_count": 1, "pane_count": 1 }
            ],
            "tabs": [
                { "tab_id": tab, "workspace_id": workspace, "focused": true,
                  "label": "", "number": 1, "pane_count": 1 }
            ],
            "panes": [
                { "pane_id": pane, "tab_id": tab, "workspace_id": workspace,
                  "focused": true, "terminal_id": terminal, "revision": 1 }
            ],
            "agents": [],
            "layouts": [{
                "workspace_id": workspace, "tab_id": tab,
                "focused_pane_id": pane,
                "panes": [{ "pane_id": pane, "focused": true,
                    "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 }
                }]
            }]
        })
    }

    /// remote-b truth after `workspace.create` confirms: the pre-existing
    /// `w-rb` workspace plus the new `w-new`/`t-new`/`p-new` triple.
    fn remote_b_created_snapshot() -> Value {
        let mut snap = cross_machine_snapshot("w-rb", "t-rb", "p-rb", "term-rb", "Remote base");
        snap["workspaces"].as_array_mut().unwrap().push(json!({
            "workspace_id": "w-new", "label": "Created remote", "active_tab_id": "t-new",
            "focused": true, "tab_count": 1, "pane_count": 1,
        }));
        snap["tabs"].as_array_mut().unwrap().push(json!({
            "tab_id": "t-new", "workspace_id": "w-new", "focused": true,
            "label": "", "number": 1, "pane_count": 1,
        }));
        snap["panes"].as_array_mut().unwrap().push(json!({
            "pane_id": "p-new", "tab_id": "t-new", "workspace_id": "w-new",
            "focused": true, "terminal_id": "term-new", "revision": 1,
        }));
        snap["layouts"].as_array_mut().unwrap().push(json!({
            "workspace_id": "w-new", "tab_id": "t-new", "focused_pane_id": "p-new",
            "panes": [{ "pane_id": "p-new", "focused": true,
                "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 }
            }]
        }));
        snap["focused_workspace_id"] = json!("w-new");
        snap["focused_pane_id"] = json!("p-new");
        snap
    }

    /// remote-b truth after `tab.create` on `w-new`: `t-new2`/`p-new2`
    /// becomes the workspace's active tab and focused pane.
    fn remote_b_tabbed_snapshot() -> Value {
        let mut snap = remote_b_created_snapshot();
        snap["tabs"].as_array_mut().unwrap().push(json!({
            "tab_id": "t-new2", "workspace_id": "w-new", "focused": true,
            "label": "", "number": 2, "pane_count": 1,
        }));
        snap["panes"].as_array_mut().unwrap().push(json!({
            "pane_id": "p-new2", "tab_id": "t-new2", "workspace_id": "w-new",
            "focused": true, "terminal_id": "term-new2", "revision": 1,
        }));
        snap["layouts"].as_array_mut().unwrap().push(json!({
            "workspace_id": "w-new", "tab_id": "t-new2", "focused_pane_id": "p-new2",
            "panes": [{ "pane_id": "p-new2", "focused": true,
                "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 }
            }]
        }));
        snap["workspaces"].as_array_mut().unwrap().iter_mut()
            .find(|ws| ws["workspace_id"] == "w-new")
            .unwrap()["active_tab_id"] = json!("t-new2");
        snap["workspaces"].as_array_mut().unwrap().iter_mut()
            .find(|ws| ws["workspace_id"] == "w-new")
            .unwrap()["tab_count"] = json!(2);
        snap["focused_pane_id"] = json!("p-new2");
        snap
    }

    /// Cross-machine rig (issue #1767): local + two remotes with
    /// distinct workspace/pane ids; the user sits on the local
    /// workspace while workspace/tab creation and pane input run
    /// against remote-b.
    fn cross_machine_fixture() -> TabFixture {
        let mut rig = workspace_create_fixture();
        let parse = |snapshot: Value| -> SessionSnapshot {
            serde_json::from_value(snapshot).unwrap()
        };
        rig.app.bridge.snapshots.insert(
            "local".into(),
            parse(cross_machine_snapshot("w-local", "t-local", "p-local", "term-local", "Local ws")),
        );
        rig.app.bridge.snapshots.insert(
            "remote-a".into(),
            parse(cross_machine_snapshot("w-ra", "t-ra", "p-ra", "term-ra", "Remote A ws")),
        );
        rig.app.bridge.snapshots.insert(
            "remote-b".into(),
            parse(cross_machine_snapshot("w-rb", "t-rb", "p-rb", "term-rb", "Remote B ws")),
        );
        rig.app.router.navigate(&Router::workspace_hash("local", "w-local"));
        rig.settle();
        rig
    }

    /// `workspace.create` RPCs observed on the wire, as
    /// `(request_id, machine)`.
    fn workspace_create_requests(
        frames: &[protocol_codec::ClientFrame],
    ) -> Vec<(String, Option<String>)> {
        frames.iter().filter_map(|frame| match frame {
            protocol_codec::ClientFrame::Rpc { id, machine, method, .. }
                if method == "workspace.create" =>
            {
                Some((id.clone(), machine.clone()))
            }
            _ => None,
        }).collect()
    }

    fn inject_rpc_result(rig: &mut TabFixture, machine: &str, id: &str, workspace_id: &str) {
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": machine, "id": id, "ok": true,
            "result": { "workspace": { "workspace_id": workspace_id } },
        }));
        rig.settle();
    }

    fn inject_snapshot(rig: &mut TabFixture, machine: &str, snapshot: &Value) {
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "snapshot", "machine": machine, "snapshot": snapshot,
        }));
        rig.settle();
    }

    /// `(terminal_id, bytes)` ledger shared by the link factory and
    /// its resolved links.
    type LinkWrites = Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>;

    /// Attach-link fake for the terminal leg: resolves every open with
    /// a link whose `writable()` mirrors the request, and records each
    /// `write` so the test can prove input reached the remote session's
    /// link — not just the client-side outbox.
    struct RecordingLinkFactory {
        opens: Arc<std::sync::Mutex<Vec<(String, bool)>>>,
        writes: LinkWrites,
    }

    impl RecordingLinkFactory {
        fn new() -> Self {
            Self {
                opens: Arc::new(std::sync::Mutex::new(Vec::new())),
                writes: Arc::new(std::sync::Mutex::new(Vec::new())),
            }
        }
    }

    struct FixtureLink {
        writable: bool,
        terminal_id: String,
        writes: LinkWrites,
    }

    impl herdr_bridge::client_link::TerminalLink for FixtureLink {
        fn writable(&self) -> bool {
            self.writable
        }
        fn write(&self, data: &[u8]) {
            self.writes
                .lock()
                .unwrap()
                .push((self.terminal_id.clone(), data.to_vec()));
        }
        fn resize(&self, _cols: u16, _rows: u16, _w: u32, _h: u32) {}
        fn scroll(
            &self,
            _direction: herdr_bridge::client_link::ScrollDirection,
            _lines: u16,
            _column: Option<u16>,
            _row: Option<u16>,
            _modifiers: u8,
        ) {
        }
        fn mouse(
            &self,
            _action: herdr_bridge::client_link::MouseAction,
            _button: Option<herdr_bridge::client_link::MouseButton>,
            _column: u16,
            _row: u16,
            _modifiers: u8,
        ) {
        }
        fn close(&self) {}
    }

    impl herdr_bridge::attach::LinkFactory for RecordingLinkFactory {
        fn open(
            &self,
            req: herdr_bridge::attach::AttachRequest,
            _handlers: herdr_bridge::client_link::LinkHandlers,
            on_ready: herdr_bridge::attach::OnReady,
        ) {
            self.opens
                .lock()
                .unwrap()
                .push((req.terminal_id.clone(), req.writable));
            on_ready(Ok(Arc::new(FixtureLink {
                writable: req.writable,
                terminal_id: req.terminal_id.clone(),
                writes: self.writes.clone(),
            })));
        }
    }

    /// Issue #1767 cross-scenario leg: remote workspace creation → tab
    /// creation → pane input routing, with the workspace.create
    /// `rpc_result` and its confirming snapshot delivered delayed and
    /// independently, plus seeded misrouting faults.
    ///
    /// Leg 1 (detector sensitivity, remote-a): a `rpc_result` stamped
    /// for the wrong machine and one carrying a `workspace_id` that
    /// only exists in *another* machine's snapshot must never navigate
    /// or select; a delayed duplicate must not double-send.
    ///
    /// Leg 2 (full chain, remote-b): confirm → tab strip → `tab.create`
    /// on the remote workspace → `terminal_input` routed to the remote
    /// machine's new pane and nowhere else.
    #[test]
    fn workspace_create_tab_and_pane_input_stay_on_the_remote_machine() {
        use protocol_codec::ClientFrame;

        let fake_a = FakeHerdr::start();
        fake_a.set_snapshot(cross_machine_snapshot("w-ra", "t-ra", "p-ra", "term-ra", "Remote A ws"));
        let fake_b = FakeHerdr::start();
        fake_b.set_snapshot(remote_b_created_snapshot());
        let links = RecordingLinkFactory::new();
        let link_writes = links.writes.clone();
        let link_opens = links.opens.clone();

        let mut rig = cross_machine_fixture();
        let frames = rig.app.bridge.record_client_frames();
        let pending_a = ShellRoute::Workspace {
            machine: Some("remote-a".into()),
            workspace_id: None,
        }.hash();
        let pending_b = ShellRoute::Workspace {
            machine: Some("remote-b".into()),
            workspace_id: None,
        }.hash();
        let confirmed_b = Router::workspace_hash("remote-b", "w-new");

        // ---- Leg 1: seeded faults on remote-a -------------------------
        click_device_add(&mut rig, "Remote A");
        rig.app.bridge.install_fixture_session("remote-a", fake_a.connector(), Arc::new(NoAttach));
        rig.app.bridge.poll();
        rig.settle();
        let sent_a = workspace_create_requests(&frames.borrow())
            .into_iter()
            .filter(|(_, machine)| machine.as_deref() == Some("remote-a"))
            .collect::<Vec<_>>();
        assert_eq!(sent_a.len(), 1, "exactly one workspace.create to remote-a");
        assert_eq!(rig.app.router.current_hash(), pending_a);

        // rpc_result stamped for a different machine: no pending
        // remote-b create exists, so it must be ignored entirely.
        inject_rpc_result(&mut rig, "remote-b", &sent_a[0].0, "w-new");
        assert_eq!(rig.app.router.current_hash(), pending_a);
        assert!(rig.app.bridge.has_pending_workspace_create("remote-a"));

        // rpc_result carrying a workspace_id that only exists in
        // remote-b's snapshot — plus remote-b's snapshot itself
        // arriving early. Neither may confirm or navigate remote-a.
        inject_rpc_result(&mut rig, "remote-a", &sent_a[0].0, "w-new");
        inject_snapshot(&mut rig, "remote-b", &remote_b_created_snapshot());
        assert_eq!(rig.app.router.current_hash(), pending_a);
        assert!(rig.app.bridge.has_pending_workspace_create("remote-a"));

        // Delayed duplicate of the same rpc_result: still one create,
        // still no navigation.
        inject_rpc_result(&mut rig, "remote-a", &sent_a[0].0, "w-new");
        assert_eq!(
            workspace_create_requests(&frames.borrow())
                .into_iter()
                .filter(|(_, machine)| machine.as_deref() == Some("remote-a"))
                .count(),
            1,
            "duplicate rpc_result must not re-send workspace.create"
        );
        assert_eq!(rig.app.router.current_hash(), pending_a);

        // ---- Leg 2: full chain on remote-b ----------------------------
        click_device_add(&mut rig, "Remote B");
        rig.app.bridge.install_fixture_session(
            "remote-b",
            fake_b.connector(),
            Arc::new(links),
        );
        rig.app.bridge.poll();
        rig.settle();
        // The fixture session's `ready` push is summary-stripped
        // (layouts removed); re-deliver the full confirming snapshot so
        // the canvas has the new workspace's pane geometry again.
        inject_snapshot(&mut rig, "remote-b", &remote_b_created_snapshot());
        let sent_b = workspace_create_requests(&frames.borrow())
            .into_iter()
            .filter(|(_, machine)| machine.as_deref() == Some("remote-b"))
            .collect::<Vec<_>>();
        assert_eq!(sent_b.len(), 1, "exactly one workspace.create to remote-b");
        assert_eq!(rig.app.router.current_hash(), pending_b);

        // Delayed ACK: the confirming snapshot for remote-b already
        // landed during leg 1's misroute probe, so the ACK alone
        // completes the correlation and navigates.
        inject_rpc_result(&mut rig, "remote-b", &sent_b[0].0, "w-new");
        assert_eq!(rig.app.router.current_hash(), confirmed_b);
        // The new workspace's tab strip is on screen.
        rig.bounds(Role::Button, "New tab");
        assert_eq!(
            rig.app.terminal.focused(),
            Some(TerminalHost::pane_key("remote-b", "p-new").as_str())
        );

        // User creates a tab on the remote workspace — the RPC must
        // carry remote-b's machine and the new workspace id.
        rig.click("New tab");
        let tab_creates = || frames.borrow().iter().filter_map(|frame| match frame {
            ClientFrame::Rpc { machine, method, params, .. }
                if method == "tab.create" =>
            {
                Some((machine.clone(), params.clone()))
            }
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(tab_creates().len(), 1, "exactly one tab.create");
        assert_eq!(tab_creates()[0].0.as_deref(), Some("remote-b"));
        assert_eq!(
            tab_creates()[0].1.as_ref().and_then(|p| p.get("workspace_id")),
            Some(&json!("w-new"))
        );

        // Remote truth moves forward: the new tab/pane become active.
        fake_b.set_snapshot(remote_b_tabbed_snapshot());
        inject_snapshot(&mut rig, "remote-b", &remote_b_tabbed_snapshot());
        rig.settle();
        assert_eq!(
            rig.app.terminal.focused(),
            Some(TerminalHost::pane_key("remote-b", "p-new2").as_str()),
            "the new remote pane must hold keyboard focus"
        );

        // Pane input: one keystroke must produce exactly one
        // terminal_input, addressed to remote-b's new pane — never a
        // stale local or remote-a pane.
        rig.frame(|input| input.text.push('x'));
        rig.settle();

        let mut inputs = Vec::new();
        for key in rig.app.terminal.mounted_pane_keys() {
            let Some(probe) = rig.app.terminal.probe(&key) else { continue };
            for frame in &probe.outbox {
                if frame["type"] == "terminal_input" {
                    inputs.push((
                        key.clone(),
                        frame["machine"].as_str().unwrap_or("").to_string(),
                        frame["paneId"].as_str().unwrap_or("").to_string(),
                        herdr_bridge::base64_decode(frame["data"].as_str().unwrap_or(""))
                            .unwrap_or_default(),
                    ));
                }
            }
        }
        assert_eq!(inputs.len(), 1, "exactly one terminal_input on the wire: {inputs:?}");
        assert_eq!(inputs[0].1, "remote-b");
        assert_eq!(inputs[0].2, "p-new2");
        assert_eq!(inputs[0].3, b"x".to_vec());
        assert!(
            inputs.iter().all(|(_, machine, pane, _)| {
                machine != "local" && pane != "p-local" && pane != "p-ra"
            }),
            "no input may reach a stale local/remote-a pane: {inputs:?}"
        );

        // The remote session's attach link saw the same bytes on the
        // pane's own terminal — delivery went through remote-b's
        // session, not a shared/local channel.
        let opens = link_opens.lock().unwrap();
        assert!(
            opens.iter().any(|(terminal, _)| terminal.as_str() == "term-new2"),
            "remote-b attach opened for the new pane's terminal: {opens:?}"
        );
        drop(opens);
        let writes = link_writes.lock().unwrap();
        assert!(!writes.is_empty(), "the remote link received pane input");
        assert!(
            writes.iter().all(|(terminal, _)| terminal == "term-new2"),
            "every delivered byte targets the new pane's terminal: {writes:?}"
        );
        let delivered: Vec<u8> = writes.iter().flat_map(|(_, data)| data.iter().copied()).collect();
        assert_eq!(delivered, b"x".to_vec());
    }

    /// Accessibility nodes matching `pred` on their label — used to
    /// pick one machine's row out of several identical workspace
    /// titles (the fixture gives every machine the same `w1`/`alpha`).
    fn labeled_bounds(
        context: &cpui::Context,
        role: Role,
        pred: impl Fn(&str) -> bool,
    ) -> Vec<cpui::Rect> {
        context
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                if node.role() != role {
                    return None;
                }
                let label = node.label()?;
                if !pred(label) {
                    return None;
                }
                node.bounds().map(|b| {
                    cpui::Rect::new(
                        b.x0 as f32,
                        b.y0 as f32,
                        b.width() as f32,
                        b.height() as f32,
                    )
                })
            })
            .collect()
    }

    fn pointer_click(rig: &mut TabFixture, rect: cpui::Rect) {
        let point = Some((rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
        rig.frame(|i| {
            i.pointer = point;
            i.pressed = true;
            i.down = true;
        });
        rig.frame(|i| {
            i.pointer = point;
            i.released = true;
            i.down = false;
        });
        rig.frame(|i| i.pointer = None);
        rig.settle();
    }

    #[test]
    fn workspace_create_pending_row_tracks_phases_and_other_machine_navigation() {
        use protocol_codec::ClientFrame;
        let fake = FakeHerdr::start();
        let mut rig = workspace_create_fixture();
        let frames = rig.app.bridge.record_client_frames();
        // No creating entry before the request.
        assert!(labeled_bounds(&rig.context, Role::ListItem, |l| {
            l.starts_with("New workspace —")
        })
        .is_empty());
        click_device_add(&mut rig, "Remote B");
        // The frame after the request already lists the identifiable
        // per-machine creating entry (Connecting — no session yet).
        let pending = rig.app.bridge.pending_workspace_creates();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].machine, "remote-b");
        assert_eq!(
            labeled_bounds(&rig.context, Role::ListItem, |l| {
                l == "New workspace — Connecting… on Remote B"
            })
            .len(),
            1
        );
        // A duplicate request while pending is a no-op.
        click_device_add(&mut rig, "Remote B");
        assert_eq!(rig.app.bridge.pending_workspace_creates().len(), 1);
        assert_eq!(workspace_create_connects(&frames.borrow()), ["remote-b"]);
        // Other-machine navigation stays usable during the pending
        // create: the Remote A `alpha` row sits between the Remote A
        // and Remote B folder headers.
        let header_y = |label: &str| rig.bounds(Role::Button, label).y;
        let remote_a_row = labeled_bounds(&rig.context, Role::ListItem, |l| {
            l.starts_with("alpha —")
        })
        .into_iter()
        .find(|r| r.y > header_y("Remote A") && r.y < header_y("Remote B"))
        .expect("Remote A workspace row");
        pointer_click(&mut rig, remote_a_row);
        assert_eq!(
            rig.app.router.current_hash(),
            Router::workspace_hash("remote-a", "w1")
        );
        // Navigation released the router's follow intent, but the
        // bridge-tracked create still shows its pending row — and the
        // canvas is no longer the pending placeholder.
        assert!(!rig.app.router.workspace_create_pending());
        assert_eq!(
            labeled_bounds(&rig.context, Role::ListItem, |l| {
                l.starts_with("New workspace —")
            })
            .len(),
            1
        );
        let observation = rig.app.shell.capture.as_ref().unwrap().last_shell().unwrap();
        assert_ne!(observation.canvas, "pending-workspace");
        // Back on a workspace route the row persists; installing the
        // session moves the phase to Sent ("Creating…").
        rig.app
            .router
            .navigate(&Router::workspace_hash("remote-b", "w1"));
        rig.settle();
        rig.app.bridge.install_fixture_session(
            "remote-b",
            fake.connector(),
            Arc::new(NoAttach),
        );
        rig.app.bridge.poll();
        rig.frame(|_| {});
        let creates: Vec<String> = frames
            .borrow()
            .iter()
            .filter_map(|frame| match frame {
                ClientFrame::Rpc {
                    id,
                    machine,
                    method,
                    ..
                } if method == "workspace.create" && machine.as_deref() == Some("remote-b") => {
                    Some(id.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(creates.len(), 1, "duplicate click must not resend");
        assert_eq!(
            labeled_bounds(&rig.context, Role::ListItem, |l| {
                l == "New workspace — Creating… on Remote B"
            })
            .len(),
            1
        );
        // Ack → Confirming phase carries the eventual workspace id.
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": "remote-b", "id": creates[0],
            "ok": true, "result": { "workspace": { "workspace_id": "actual" } },
        }));
        rig.frame(|_| {});
        let pending = rig.app.bridge.pending_workspace_creates();
        assert_eq!(pending[0].workspace_id.as_deref(), Some("actual"));
        assert_eq!(
            labeled_bounds(&rig.context, Role::ListItem, |l| {
                l == "New workspace — Confirming… on Remote B"
            })
            .len(),
            1
        );
        // The confirming snapshot lands the real workspace and the
        // pending row disappears.
        let mut snapshot = fake_herdr_snapshot();
        snapshot["workspaces"].as_array_mut().unwrap().push(json!({
            "workspace_id": "actual", "active_tab_id": "tab-actual",
            "label": "Created fixture",
        }));
        snapshot["tabs"].as_array_mut().unwrap().push(json!({
            "workspace_id": "actual", "tab_id": "tab-actual",
        }));
        snapshot["panes"].as_array_mut().unwrap().push(json!({
            "workspace_id": "actual", "tab_id": "tab-actual",
            "pane_id": "pane-actual",
        }));
        snapshot["layouts"].as_array_mut().unwrap().push(json!({
            "workspace_id": "actual", "tab_id": "tab-actual",
            "focused_pane_id": "pane-actual",
            "panes": [{ "pane_id": "pane-actual", "focused": true,
                "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 }
            }]
        }));
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "snapshot", "machine": "remote-b", "snapshot": snapshot,
        }));
        rig.settle();
        assert!(rig.app.bridge.pending_workspace_creates().is_empty());
        assert!(labeled_bounds(&rig.context, Role::ListItem, |l| {
            l.starts_with("New workspace —")
        })
        .is_empty());
        // The earlier navigation detached the follow intent, so the
        // confirmed create does not steal the route — the real
        // workspace row is what lands instead (no focus steal).
        assert_eq!(
            rig.app.router.current_hash(),
            Router::workspace_hash("remote-b", "w1")
        );
        assert!(!labeled_bounds(&rig.context, Role::ListItem, |l| {
            l.starts_with("Created fixture")
        })
        .is_empty());
    }

    #[test]
    fn workspace_create_failure_toasts_and_clears_the_pending_row() {
        use protocol_codec::ClientFrame;
        let fake = FakeHerdr::start();
        let mut rig = workspace_create_fixture();
        let frames = rig.app.bridge.record_client_frames();
        click_device_add(&mut rig, "Remote B");
        rig.app.bridge.install_fixture_session(
            "remote-b",
            fake.connector(),
            Arc::new(NoAttach),
        );
        rig.app.bridge.poll();
        let id = frames
            .borrow()
            .iter()
            .find_map(|frame| match frame {
                ClientFrame::Rpc {
                    id,
                    machine,
                    method,
                    ..
                } if method == "workspace.create" && machine.as_deref() == Some("remote-b") => {
                    Some(id.clone())
                }
                _ => None,
            })
            .expect("workspace.create was sent");
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": "remote-b", "id": id,
            "ok": false, "error": { "code": "workspace_failed", "message": "denied" },
        }));
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_workspace_creates().is_empty());
        assert!(labeled_bounds(&rig.context, Role::ListItem, |l| {
            l.starts_with("New workspace —")
        })
        .is_empty());
        assert!(rig.app.shell.toasts.manager.toasts().iter().any(|toast| {
            toast.title.contains("Could not create workspace")
        }));
        // The safe retry path stays open: a fresh request queues again.
        click_device_add(&mut rig, "Remote B");
        assert_eq!(rig.app.bridge.pending_workspace_creates().len(), 1);
    }

    fn tab_create_rig() -> (TabFixture, Rc<RefCell<Vec<protocol_codec::ClientFrame>>>) {
        let fake = FakeHerdr::start();
        let mut rig = TabFixture::new();
        let frames = rig.app.bridge.record_client_frames();
        rig.app.bridge.install_fixture_session(
            "local",
            fake.connector(),
            Arc::new(NoAttach),
        );
        rig.settle();
        (rig, frames)
    }

    fn tab_create_ids(
        frames: &Rc<RefCell<Vec<protocol_codec::ClientFrame>>>,
    ) -> Vec<String> {
        frames
            .borrow()
            .iter()
            .filter_map(|frame| match frame {
                protocol_codec::ClientFrame::Rpc {
                    id,
                    machine,
                    method,
                    ..
                } if method == "tab.create" && machine.as_deref() == Some("local") => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn tab_create_pending_pill_dedups_and_clears_on_the_confirming_snapshot() {
        let (mut rig, frames) = tab_create_rig();
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_none());
        rig.click("New tab");
        let ids = tab_create_ids(&frames);
        assert_eq!(ids.len(), 1);
        // The frame after the click already shows the identifiable
        // pending entry in the tab strip.
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_some());
        // A second click while pending is a no-op — no duplicate RPC.
        rig.click("New tab");
        assert_eq!(tab_create_ids(&frames).len(), 1);
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_some());
        // Ack alone does not clear the pill — the confirming snapshot
        // must list the tab the ack named (`t9`).
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": "local", "id": ids[0],
            "ok": true, "result": { "tab": { "tab_id": "t9" } },
        }));
        rig.frame(|_| {});
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_some());
        // An unrelated snapshot still does not confirm it.
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "snapshot", "machine": "local",
            "snapshot": fake_herdr_snapshot(),
        }));
        rig.frame(|_| {});
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_some());
        // The ack named `t9`, so a concurrent client's new tab in the
        // same workspace cannot satisfy this request's confirm.
        rig.snapshot().tabs.as_mut().unwrap().push(
            protocol_codec::TabInfo {
                workspace_id: Some("w1".into()),
                tab_id: Some("other-client-tab".into()),
                ..Default::default()
            },
        );
        rig.frame(|_| {});
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_some());
        // The real tab lands in the snapshot → pill gone, no toast.
        rig.snapshot().tabs.as_mut().unwrap().push(
            protocol_codec::TabInfo {
                workspace_id: Some("w1".into()),
                tab_id: Some("t9".into()),
                ..Default::default()
            },
        );
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_none());
        assert!(rig
            .app
            .shell
            .toasts
            .manager
            .toasts()
            .iter()
            .all(|toast| !toast.title.contains("Could not create tab")));
    }

    #[test]
    fn tab_create_failure_toasts_and_clears_the_pending_pill() {
        let (mut rig, frames) = tab_create_rig();
        rig.click("New tab");
        let ids = tab_create_ids(&frames);
        assert_eq!(ids.len(), 1);
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_some());
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": "local", "id": ids[0],
            "ok": false, "error": { "code": "tab_failed", "message": "denied" },
        }));
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_none());
        assert!(rig
            .app
            .shell
            .toasts
            .manager
            .toasts()
            .iter()
            .any(|toast| toast.title.contains("Could not create tab")));
        // Safe retry: a fresh click queues a new correlated request.
        rig.click("New tab");
        assert_eq!(tab_create_ids(&frames).len(), 2);
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_some());
    }

    #[test]
    fn tab_create_ack_without_tab_id_fails_closed_and_ignores_a_stray_tab() {
        let (mut rig, frames) = tab_create_rig();
        rig.click("New tab");
        let ids = tab_create_ids(&frames);
        assert_eq!(ids.len(), 1);
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_some());
        // herdr v0.9.5 `ResponseResult::TabCreated` always carries
        // `tab: TabInfo`; an ack that names no tab id is unconfirmed —
        // fail closed like `workspace.create`'s missing `workspace_id`
        // instead of settling on any new tab a snapshot happens to
        // list (issue #1766 re-audit).
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": "local", "id": ids[0],
            "ok": true, "result": { "tab": { "workspace_id": "w1" } },
        }));
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_none());
        assert!(rig
            .app
            .shell
            .toasts
            .manager
            .toasts()
            .iter()
            .any(|toast| toast.title.contains("Could not create tab")));
        // A snapshot that then lists an unrelated new tab — another
        // client's create on the same workspace — confirms nothing:
        // the request already resolved unconfirmed and stays gone.
        rig.snapshot().tabs.as_mut().unwrap().push(
            protocol_codec::TabInfo {
                workspace_id: Some("w1".into()),
                tab_id: Some("other-client-tab".into()),
                ..Default::default()
            },
        );
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — creating").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_none());
    }

    #[test]
    fn tab_create_snapshot_after_the_deadline_expires_instead_of_confirming() {
        let (mut rig, frames) = tab_create_rig();
        rig.click("New tab");
        let ids = tab_create_ids(&frames);
        assert_eq!(ids.len(), 1);
        // The ack names `t9` while still inside the deadline.
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": "local", "id": ids[0],
            "ok": true, "result": { "tab": { "tab_id": "t9" } },
        }));
        rig.frame(|_| {});
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_some());
        // The deadline passes before the confirming snapshot lands.
        rig.app
            .bridge
            .expire_tab_create_deadline_for_test("local", "w1");
        // Even though the snapshot now lists the acked tab, the
        // expired request fails distinctly — it must not silently
        // confirm past its deadline.
        rig.snapshot().tabs.as_mut().unwrap().push(
            protocol_codec::TabInfo {
                workspace_id: Some("w1".into()),
                tab_id: Some("t9".into()),
                ..Default::default()
            },
        );
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_none());
        assert!(rig
            .app
            .shell
            .toasts
            .manager
            .toasts()
            .iter()
            .any(|toast| toast.title.contains("Could not create tab")));
    }

    #[test]
    fn tab_create_ack_after_the_deadline_does_not_resurrect_the_request() {
        let (mut rig, frames) = tab_create_rig();
        rig.click("New tab");
        let ids = tab_create_ids(&frames);
        assert_eq!(ids.len(), 1);
        // The ack arrives only after the pending deadline — it must
        // not move the request into AwaitingSnapshot; the entry
        // expires distinctly on the next settle.
        rig.app
            .bridge
            .expire_tab_create_deadline_for_test("local", "w1");
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": "local", "id": ids[0],
            "ok": true, "result": { "tab": { "tab_id": "t9" } },
        }));
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_none());
        assert!(rig
            .app
            .shell
            .toasts
            .manager
            .toasts()
            .iter()
            .any(|toast| toast.title.contains("Could not create tab")));
        // A later snapshot listing the acked tab confirms nothing —
        // the request is already resolved.
        rig.snapshot().tabs.as_mut().unwrap().push(
            protocol_codec::TabInfo {
                workspace_id: Some("w1".into()),
                tab_id: Some("t9".into()),
                ..Default::default()
            },
        );
        rig.frame(|_| {});
        assert!(rig.app.bridge.pending_tab_create("local", "w1").is_none());
        assert!(tab_bounds(&rig.context, Role::ListItem, "New tab — confirming").is_none());
    }

    fn check_device_add_tooltip(dark: bool, scale: f32) {
        use cpui::accesskit::Role;
        use protocol_codec::ClientFrame;
        use std::time::{Duration, Instant};

        let mut bridge = BridgeHost::isolated_for_test();
        let frames = bridge.record_client_frames();
        bridge.machines = serde_json::from_value(json!([
            { "id": "local", "label": "Local fixture", "status": "online" },
            { "id": "remote", "label": "Lab", "status": "online" }
        ])).unwrap();
        bridge.snapshots.insert("local".into(), Default::default());
        bridge.snapshots.insert("remote".into(), Default::default());
        let mut shell = ShellView::new_for_test();
        shell.capture = Some(CaptureFrame::for_test());
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(1440.0, 900.0, scale, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(dark));
        let mut app = FixtureApp {
            shell,
            bridge,
            router: Router::new_default(),
            terminal: TerminalHost::new(fonts),
        };
        let bounds = |ctx: &cpui::Context, label: &str| {
            ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            }).unwrap_or_else(|| panic!("button {label} was not laid out"))
        };
        let center = |rect: cpui::accesskit::Rect| {
            (((rect.x0 + rect.x1) / 2.0) as f32, ((rect.y0 + rect.y1) / 2.0) as f32)
        };
        let now = Instant::now();
        context.inject_input(|input| input.time = Some(now));
        context.frame(&mut target, &mut app);
        let row = center(bounds(&context, "Lab"));
        context.inject_input(|input| input.pointer = Some(row));
        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);

        let plus_bounds = bounds(&context, "New workspace on Lab");
        let plus = center(plus_bounds);
        context.inject_input(|input| {
            input.time = Some(now + Duration::from_millis(16));
            input.pointer = Some(plus);
        });
        context.frame(&mut target, &mut app);
        assert!(app.shell.capture.as_ref().unwrap().last_shell().unwrap().overlays.is_empty());

        context.inject_input(|input| input.time = Some(now + Duration::from_millis(116)));
        context.frame(&mut target, &mut app);
        let overlays = &app.shell.capture.as_ref().unwrap().last_shell().unwrap().overlays;
        assert_eq!(overlays.len(), 1);
        assert_eq!(overlays[0].kind, CaptureOverlayKind::DeviceAddTooltip);
        assert_eq!(overlays[0].machine_id.as_deref(), Some("remote"));
        let tooltip_bounds = || {
            context.accessibility().nodes.into_iter().find_map(|(_, node)| {
                (node.role() == Role::Tooltip).then(|| node.bounds()).flatten()
            }).expect("device add tooltip bounds")
        };
        let tip = tooltip_bounds();
        if let Some(dir) = std::env::var_os("HOXAY_DEVICE_TOOLTIP_EVIDENCE_DIR") {
            let snapshot = target.snapshot();
            let x0 = ((tip.x0.min(plus_bounds.x0) - 12.0) * f64::from(scale)) as u32;
            let x1 = ((tip.x1.max(plus_bounds.x1) + 12.0) * f64::from(scale)) as u32;
            let y0 = ((plus_bounds.y0 - 4.0) * f64::from(scale)) as u32;
            let y1 = ((tip.y1 + 8.0) * f64::from(scale)) as u32;
            let crop = image::RgbaImage::from_fn(x1 - x0, y1 - y0, |x, y| {
                let [a, r, g, b] = snapshot.pixels[((y + y0) * snapshot.width + x + x0) as usize].to_be_bytes();
                image::Rgba([r, g, b, a])
            });
            let theme = if dark { "dark" } else { "light" };
            crop.save(std::path::Path::new(&dir).join(format!("{theme}-{scale}x.png")))
                .expect("save device add tooltip");
        }
        assert!((center(tip).0 - plus.0).abs() <= 1.0, "tooltip is centered on the add control: tip={tip:?}, plus={plus_bounds:?}");
        assert_eq!(tip.y0, plus_bounds.y1, "4 px from the centered 16 px glyph");
        assert_eq!(tip.y1 - tip.y0, 23.0, "Pen tooltip line box and insets");

        for elapsed in [120, 124, 128] {
            context.inject_input(|input| input.time = Some(now + Duration::from_millis(elapsed)));
            context.frame(&mut target, &mut app);
            assert!(context.accessibility().nodes.iter().any(|(_, node)| {
                node.role() == Role::Tooltip && node.bounds() == Some(tip)
            }), "tooltip stays at its anchor on successive frames");
        }

        context.inject_input(|input| {
            input.time = Some(now + Duration::from_millis(132));
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut target, &mut app);
        assert!(app.shell.capture.as_ref().unwrap().last_shell().unwrap().overlays.is_empty());

        let creates = || frames.borrow().iter().filter_map(|frame| match frame {
            ClientFrame::Rpc { machine, method, params, .. } if method == "workspace.create" => {
                Some((machine.clone(), params.clone()))
            }
            _ => None,
        }).collect::<Vec<_>>();
        let connects = || frames.borrow().iter().filter_map(|frame| match frame {
            ClientFrame::MachineConnect { machine, .. } => Some(machine.clone()),
            _ => None,
        }).collect::<Vec<_>>();
        assert!(creates().is_empty(), "a press cannot create a workspace");
        context.inject_input(|input| {
            input.time = Some(now + Duration::from_millis(148));
            input.released = true;
            input.down = false;
        });
        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        // Issue #1604: release ensures the machine session first — the
        // `workspace.create` RPC defers until `remote` is live, which
        // `isolated_for_test` never reaches; the pending entry is the
        // observable contract here (the flush itself is covered by
        // `sidebar_new_workspace_button_waits_for_a_session`).
        assert_eq!(connects(), ["remote".to_string()]);
        assert!(
            app.bridge.has_pending_workspace_create("remote"),
            "release must queue workspace.create until the session lands"
        );
        context.inject_input(|input| input.pointer = None);
        context.frame(&mut target, &mut app);
        assert!(app.shell.capture.as_ref().unwrap().last_shell().unwrap().overlays.is_empty());

        let node_id = |context: &cpui::Context, label| {
            context.accessibility().nodes.into_iter().find_map(|(id, node)| {
                (node.role() == Role::Button && node.label() == Some(label)).then_some(id)
            }).expect("device control")
        };
        let row_id = node_id(&context, "Lab");
        tab_to(&mut context, &mut target, &mut app, row_id);
        context.frame(&mut target, &mut app);
        let plus_id = node_id(&context, "New workspace on Lab");
        tab_to(&mut context, &mut target, &mut app, plus_id);
        let tooltip_shown = |app: &FixtureApp| {
            app.shell.capture.as_ref().unwrap().last_shell().unwrap().overlays.iter()
                .any(|overlay| overlay.kind == CaptureOverlayKind::DeviceAddTooltip
                    && overlay.machine_id.as_deref() == Some("remote"))
        };
        assert!(tooltip_shown(&app));
        context.inject_input(|input| input.keys.push(Key::Escape));
        for _ in 0..3 {
            context.frame(&mut target, &mut app);
            assert!(!tooltip_shown(&app));
            assert_eq!(context.accessibility().focus, plus_id);
        }
    }

    #[test]
    fn capture_binds_device_menu_state_and_keyboard_highlight() {
        use crate::startup::DeviceMenuAction;
        use cpui::accesskit::Role;
        use protocol_codec::ClientFrame;

        let mut bridge = BridgeHost::isolated_for_test();
        let frames = bridge.record_client_frames();
        let connection_actions = || {
            frames.borrow().iter().filter_map(|frame| match frame {
                ClientFrame::MachineDisconnect { machine, .. } => Some((false, machine.clone())),
                ClientFrame::MachineConnect { machine, .. } => Some((true, machine.clone())),
                _ => None,
            }).collect::<Vec<_>>()
        };
        bridge.machines = serde_json::from_value(json!([
            { "id": "local", "label": "Local fixture", "status": "online" },
            { "id": "lab", "label": "Lab fixture", "status": "connecting" },
        ])).unwrap();
        let mut shell = ShellView::new_for_test();
        shell.capture = Some(CaptureFrame::for_test());
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(false));
        let mut app = FixtureApp {
            shell,
            bridge,
            router: Router::new_default(),
            terminal: TerminalHost::new(fonts),
        };
        context.frame(&mut target, &mut app);
        let (trigger, node) = context.accessibility().nodes.into_iter().find(|(_, node)| {
            node.role() == Role::Button && node.label() == Some("Lab fixture")
        }).expect("device row");
        let bounds = node.bounds().unwrap();
        let at = (bounds.x0 as f32 + 15.0, bounds.y0 as f32 + 15.0);
        context.inject_input(|input| {
            input.pointer = Some(at);
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);
        let menu = context.accessibility().nodes.into_iter()
            .find(|(_, node)| node.role() == Role::Menu).expect("device menu").1;
        let menu_bounds = menu.bounds().unwrap();
        assert_eq!((menu_bounds.x0 as f32, menu_bounds.y0 as f32), at);

        let observation = |app: &FixtureApp| {
            let shell = app.shell.capture.as_ref().unwrap().last_shell().unwrap();
            shell.overlays.iter().find(|o| o.kind == CaptureOverlayKind::DeviceMenu).cloned()
        };
        let device = observation(&app).unwrap();
        assert_eq!(device.machine_id.as_deref(), Some("lab"));
        let items = device.device_items.unwrap();
        assert_eq!(items[0].action, DeviceMenuAction::Disconnect);
        assert_eq!(items[1].action, DeviceMenuAction::NewWorkspace);

        context.inject_input(|input| {
            input.pointer = None;
            input.keys.push(Key::Down);
        });
        context.frame(&mut target, &mut app);
        assert!(observation(&app).unwrap().device_items.unwrap()[0].highlighted);
        capture_context_menu(&target, menu_bounds, "device-light", 1.0);
        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut target, &mut app);
        assert!(observation(&app).is_none());
        assert_eq!(context.accessibility().focus, trigger);

        assert!(connection_actions().is_empty());
        context.inject_input(|input| {
            input.pointer = Some(at);
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);
        let item = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::MenuItem && node.label() == Some("Disconnect"))
                .then(|| node.bounds())
                .flatten()
        }).expect("disconnect menu item");
        let pointer = ((item.x0 + item.x1) as f32 / 2.0, (item.y0 + item.y1) as f32 / 2.0);
        context.inject_input(|input| {
            input.pointer = Some(pointer);
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut target, &mut app);
        assert!(observation(&app).is_some(), "press inside dismissed the menu");
        assert!(connection_actions().is_empty(), "disconnect fired before release");
        context.inject_input(|input| {
            input.released = true;
            input.down = false;
        });
        context.frame(&mut target, &mut app);
        // Exit fade (issue #1589): still mounted mid-fade, gone after
        // the eased value settles — pump virtual frames past theme.motion.
        assert!(
            observation(&app).is_some(),
            "menu must stay mounted mid-exit-fade"
        );
        let now = std::cell::Cell::new(std::time::Instant::now());
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut target, &mut app);
        }
        assert_eq!(connection_actions(), [(false, "lab".to_string())]);
        assert!(observation(&app).is_none());
        assert_eq!(context.accessibility().focus, trigger);

        // Reachability probes can mark a machine online without a session.
        app.bridge.machines[1].status = Some("online".into());
        context.frame(&mut target, &mut app);
        context.inject_input(|input| {
            input.shift = true;
            input.keys.push(Key::F10);
        });
        context.frame(&mut target, &mut app);
        assert_eq!(observation(&app).unwrap().device_items.unwrap()[0].action, DeviceMenuAction::Connect);
        context.inject_input(|input| {
            input.shift = false;
            input.keys.push(Key::Down);
        });
        context.frame(&mut target, &mut app);
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut target, &mut app);
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut target, &mut app);
        }
        assert!(observation(&app).is_none());
        assert_eq!(connection_actions(), [(false, "lab".to_string()), (true, "lab".to_string())]);
        assert_eq!(context.accessibility().focus, trigger);

        app.bridge.machines[1].enabled = Some(false);
        app.bridge.machines[1].status = Some("disabled".into());
        context.inject_input(|input| {
            input.pointer = Some(at);
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);
        let disabled = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::MenuItem && node.label() == Some("Connect")).then_some(node)
        }).expect("disabled device's Connect item");
        assert!(disabled.is_disabled());
        let bounds = disabled.bounds().unwrap();
        let pointer = (((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);
        context.inject_input(|input| { input.pointer = Some(pointer); input.pressed = true; input.down = true; });
        context.frame(&mut target, &mut app);
        context.inject_input(|input| { input.released = true; input.down = false; });
        context.frame(&mut target, &mut app);
        assert_eq!(connection_actions(), [(false, "lab".to_string()), (true, "lab".to_string())]);

        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut target, &mut app);
        let local = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::Button && node.label() == Some("Local fixture"))
                .then(|| node.bounds()).flatten()
        }).expect("local device row");
        context.inject_input(|input| {
            input.pointer = Some(((local.x0 + local.x1) as f32 / 2.0, (local.y0 + local.y1) as f32 / 2.0));
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);
        let local_action = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::MenuItem && matches!(node.label(), Some("Connect" | "Disconnect")))
                .then_some(node)
        }).expect("local connection item");
        assert!(local_action.is_disabled());
        let bounds = local_action.bounds().unwrap();
        context.inject_input(|input| {
            input.pointer = Some(((bounds.x0 + bounds.x1) as f32 / 2.0, (bounds.y0 + bounds.y1) as f32 / 2.0));
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut target, &mut app);
        context.inject_input(|input| { input.released = true; input.down = false; });
        context.frame(&mut target, &mut app);
        assert_eq!(connection_actions(), [(false, "lab".to_string()), (true, "lab".to_string())]);
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires an isolated herdr fixture declared in HOXAY_DEVICE_MENU_LIVE_SESSION"]
    fn device_menu_disconnects_and_reconnects_a_live_session() {
        use cpui::accesskit::Role;
        use herdr_bridge::client_session::{ClientSession, ConnectFactory, SessionHubOptions};
        use herdr_bridge::io::SocketConnector;
        use herdr_bridge::machines::SavedMachine;
        use protocol_codec::ClientFrame;
        use std::sync::Arc;

        const MACHINE: &str = "device-menu-fixture";
        const LABEL: &str = "Device menu fixture";
        const WORKSPACE: &str = "Device menu workspace";
        let fixture = herdr_bridge::live_guard::admit_live_session("HOXAY_DEVICE_MENU_LIVE_SESSION")
            .expect("isolated device menu fixture admission")
            .expect("set HOXAY_DEVICE_MENU_LIVE_SESSION to an isolated fixture");
        for key in ["HERDR_SOCKET", "HERDR_SOCKET_PATH"] {
            assert_eq!(std::env::var_os(key).as_deref(), Some(fixture.socket.as_os_str()), "pin {key} to the fixture before running the test");
        }
        let api = fixture.socket;
        let client = fixture.session_dir.join("herdr-client.sock");
        assert!(client.symlink_metadata().is_ok_and(|meta| {
            use std::os::unix::fs::FileTypeExt;
            meta.file_type().is_socket()
        }), "fixture's private client socket must exist");
        let connect: ConnectFactory = Arc::new(move |id, detail, send| {
            if id != MACHINE {
                return Err(herdr_bridge::HerdrError {
                    code: "fixture_only".into(), message: "only the fixture can connect".into(), fields: None,
                });
            }
            ClientSession::start(
                Arc::new(SocketConnector::new(api.to_string_lossy().into_owned())),
                Arc::new(SocketConnector::new(client.to_string_lossy().into_owned())),
                id.to_string(), detail, send,
            )
        });
        let machines = Arc::new(move || vec![SavedMachine {
            id: MACHINE.into(), label: LABEL.into(), target: "fixture".into(),
            session: fixture.session.clone(), enabled: true,
        }]);
        let mut bridge = BridgeHost::with_test_hub(SessionHubOptions {
            connect: Some(connect), list_machines: Some(machines),
            run_herdr: Some(Arc::new(|_, _| panic!("fixture cannot modify the machine registry"))),
            ..Default::default()
        });
        let actions = bridge.record_client_frames();
        let mut shell = ShellView::new_for_test();
        shell.capture = Some(CaptureFrame::for_test());
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router: Router::new_default(), terminal: TerminalHost::new(fonts) };
        let frame = |context: &mut cpui::Context, target: &mut cpui::Offscreen, app: &mut FixtureApp| {
            app.bridge.poll();
            context.frame(target, app);
        };
        let wait = |context: &mut cpui::Context, target: &mut cpui::Offscreen, app: &mut FixtureApp,
                    phase: &str, settled: &dyn Fn(&FixtureApp) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                frame(context, target, app);
                if settled(app) { break; }
                assert!(Instant::now() < deadline, "{phase}: {:?}", app.bridge.machine_errors);
                std::thread::sleep(Duration::from_millis(16));
            }
        };
        let state = |app: &FixtureApp| app.shell.capture.as_ref().unwrap().last_shell().unwrap().canvas;
        let live = |app: &FixtureApp| app.bridge.has_session(MACHINE) && state(app) == "live";
        let offline = |app: &FixtureApp| app.bridge.machines.iter()
            .any(|m| m.id.as_deref() == Some(MACHINE) && m.status.as_deref() == Some("offline"));
        let bounds = |context: &cpui::Context, role, label| context.accessibility().nodes.into_iter()
            .find_map(|(_, n)| (n.role() == role && n.label() == Some(label)).then(|| n.bounds()).flatten())
            .unwrap_or_else(|| panic!("missing {role:?} {label}"));
        let center = |rect: cpui::accesskit::Rect| (((rect.x0 + rect.x1) / 2.0) as f32, ((rect.y0 + rect.y1) / 2.0) as f32);
        let open_menu = |context: &mut cpui::Context, target: &mut cpui::Offscreen, app: &mut FixtureApp| {
            let pointer = center(bounds(context, Role::Button, LABEL));
            context.inject_input(|i| { i.pointer = Some(pointer); i.secondary = true; });
            frame(context, target, app);
        };
        let press = |context: &mut cpui::Context, pointer| context.inject_input(|i| {
            i.pointer = Some(pointer); i.pressed = true; i.down = true;
        });
        let release = |context: &mut cpui::Context| context.inject_input(|i| {
            i.released = true; i.down = false;
        });
        let capture = |phase: &str, target: &cpui::Offscreen, app: &FixtureApp| {
            let observation = app.shell.capture.as_ref().unwrap().last_shell().unwrap();
            assert_eq!(observation.machine, MACHINE);
            if let Some(dir) = std::env::var_os("HOXAY_DEVICE_MENU_EVIDENCE_DIR") {
                let snapshot = target.snapshot();
                let image = image::RgbaImage::from_fn(snapshot.width, snapshot.height, |x, y| {
                    let [a, r, g, b] = snapshot.pixels[(y * snapshot.width + x) as usize].to_be_bytes();
                    image::Rgba([r, g, b, a])
                });
                image.save(std::path::Path::new(&dir).join(format!("{phase}.png")))
                    .expect("save isolated device menu observation");
            }
            observation.visible_pane_ids.clone()
        };

        wait(&mut context, &mut target, &mut app, "registry", &offline);
        open_menu(&mut context, &mut target, &mut app);
        let connect_item = center(bounds(&context, Role::MenuItem, "Connect"));
        press(&mut context, connect_item);
        frame(&mut context, &mut target, &mut app);
        release(&mut context);
        wait(&mut context, &mut target, &mut app, "connect from menu", &|app| {
            app.bridge.has_session(MACHINE) && app.bridge.snapshots.contains_key(MACHINE)
        });
        let workspace = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::Button && node.label().is_some_and(|label| {
                label.strip_prefix(WORKSPACE).is_some_and(|rest| rest.starts_with(" — "))
            })).then(|| node.bounds()).flatten()
        }).expect("live fixture workspace row");
        let workspace = center(workspace);
        press(&mut context, workspace);
        frame(&mut context, &mut target, &mut app);
        release(&mut context);
        wait(&mut context, &mut target, &mut app, "selected fixture canvas", &live);
        let before = capture("before-disconnect", &target, &app);
        assert!(!before.is_empty(), "the live fixture must expose a pane");
        eprintln!("device-menu: initial Connect → live");

        open_menu(&mut context, &mut target, &mut app);
        let disconnect_item = center(bounds(&context, Role::MenuItem, "Disconnect"));
        press(&mut context, disconnect_item);
        frame(&mut context, &mut target, &mut app);
        assert!(live(&app), "press must not close the live session");
        release(&mut context);
        wait(&mut context, &mut target, &mut app, "disconnect from menu", &|app| {
            !app.bridge.has_session(MACHINE) && offline(app) && matches!(state(app), "stale" | "down")
        });
        eprintln!("device-menu: Disconnect release → {}", state(&app));
        app.bridge.send_client_frame(json!({"type":"list_machines"})).unwrap();
        frame(&mut context, &mut target, &mut app);
        assert!(offline(&app), "machine list must not resurrect a closed session's status");
        assert!(matches!(state(&app), "stale" | "down"));
        assert!(capture("after-disconnect", &target, &app).is_empty());
        let seq = app.bridge.snapshot_seq();

        open_menu(&mut context, &mut target, &mut app);
        bounds(&context, Role::MenuItem, "Connect");
        context.inject_input(|i| { i.pointer = None; i.keys.push(Key::Down); });
        frame(&mut context, &mut target, &mut app);
        context.inject_input(|i| i.keys.push(Key::Enter));
        wait(&mut context, &mut target, &mut app, "reconnect and receive fresh snapshot from menu", &|app| {
            live(app) && app.bridge.snapshot_seq() > seq
        });
        assert_eq!(capture("after-reconnect", &target, &app), before);
        let ledger: Vec<_> = actions.borrow().iter().filter_map(|f| match f {
            ClientFrame::MachineConnect { machine, .. } if machine == MACHINE => Some("connect"),
            ClientFrame::MachineDisconnect { machine, .. } if machine == MACHINE => Some("disconnect"),
            _ => None,
        }).collect();
        assert_eq!(ledger, ["connect", "disconnect", "connect"]);
        eprintln!("device-menu: Connect via keyboard → live; action ledger {ledger:?}");
    }

    #[test]
    fn overlapping_informational_tooltip_preserves_pointer_activation() {
        #[derive(Default)]
        struct TooltipFixture {
            hovered: bool,
            clicks: u32,
        }
        impl cpui::App for TooltipFixture {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let anchor = ui.button("Anchor").response();
                self.hovered = anchor.hovered();
                self.clicks += u32::from(anchor.clicked());
                if self.hovered {
                    let bounds = anchor.rect();
                    ui.tooltip_at(
                        cpui::Place::At(bounds.x, bounds.y),
                        cpui::Style::column().w(bounds.w).h(bounds.h),
                        |ui| { ui.text("Informational content"); },
                    );
                }
            }
        }

        let mut app = TooltipFixture::default();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let fonts = cpui::FontSet::default();
        let mut target = cpui::Offscreen::with_fonts(200.0, 120.0, 1.0, &fonts).unwrap();
        context.frame(&mut target, &mut app);
        let bounds = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.label() == Some("Anchor")).then(|| node.bounds()).flatten()
        }).unwrap();
        let pointer = ((bounds.x0 + bounds.x1) as f32 / 2.0, (bounds.y0 + bounds.y1) as f32 / 2.0);
        context.inject_input(|input| input.pointer = Some(pointer));
        for _ in 0..4 {
            context.frame(&mut target, &mut app);
            assert!(app.hovered);
        }
        context.inject_input(|input| {
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut target, &mut app);
        assert_eq!(app.clicks, 0);
        context.inject_input(|input| {
            input.released = true;
            input.down = false;
        });
        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        assert_eq!(app.clicks, 1);
    }

    #[test]
    fn narrow_agent_hover_card_keeps_its_anchor_hovered() {
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                check_agent_hover_card(dark, scale, 360.0, 600.0, false);
            }
        }
        check_agent_hover_card(true, 1.0, 1440.0, 900.0, false);
    }

    #[test]
    fn short_window_agent_hover_card_stays_inside_and_avoids_anchor() {
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                for width in [360.0, 449.0, 450.0, 470.0, 471.0, 1440.0] {
                    check_agent_hover_card(dark, scale, width, 320.0, false);
                }
            }
        }
    }

    #[test]
    fn short_window_hover_card_preserves_shadow_at_window_edge() {
        check_agent_hover_card(false, 1.0, 450.0, 320.0, false);
    }

    #[test]
    fn short_window_hover_card_with_directory_fits_at_placement_boundary() {
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                for width in [449.0, 450.0] {
                    check_agent_hover_card(dark, scale, width, 320.0, true);
                }
            }
        }
    }

    fn check_agent_hover_card(dark: bool, scale: f32, width: f32, height: f32, directory: bool) {
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert(
            "local".into(),
            serde_json::from_value(json!({
                "focused_workspace_id": "w1",
                "workspaces": [{ "workspace_id": "w1", "label": "ui-b" }],
                "agents": [{
                    "workspace_id": "w1", "pane_id": "agent-pane", "agent": "claude",
                    "name": "Review the layout changes with the long fixture label",
                    "title": "bun test --watch", "display_agent": "Claude",
                    "agent_status": "blocked",
                    "foreground_cwd": if directory { Some("/isolated/workspace") } else { None }
                }]
            })).unwrap(),
        );
        let mut shell = ShellView::new_for_test();
        shell.capture = Some(CaptureFrame::for_test());
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(width, height, scale, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(dark));
        let mut app = FixtureApp {
            shell,
            bridge,
            router: Router::new_default(),
            terminal: TerminalHost::new(fonts),
        };
        context.frame(&mut target, &mut app);
        let before_hover = target.snapshot().pixels.clone();
        let (anchor_id, anchor) = context.accessibility().nodes.into_iter().find_map(|(id, node)| {
            (node.role() == cpui::accesskit::Role::Button
                && node.label().is_some_and(|label| label.contains("bun test --watch")))
                .then(|| node.bounds().map(|bounds| (id, bounds)))
                .flatten()
        }).expect("agent row");
        let shown = |app: &FixtureApp| {
            app.shell.capture.as_ref().unwrap().last_shell().unwrap().overlays.iter()
                .any(|overlay| overlay.kind == CaptureOverlayKind::AgentHoverCard
                    && overlay.target_id.as_deref() == Some("agent-pane"))
        };
        // The right edge can contain the shelf scrollbar in short windows.
        // Retain the right-edge probe where the row is not scroll-clipped.
        let pointer_x = if height <= 320.0 { anchor.x0 as f32 + 15.0 } else { anchor.x1 as f32 - 5.0 };
        let pointer = (pointer_x, (anchor.y0 + anchor.y1) as f32 / 2.0);
        let capture_pixels = |target: &cpui::Offscreen, state: &str| {
            if let Some(dir) = std::env::var_os("HOXAY_AGENT_CARD_EVIDENCE_DIR") {
                let snapshot = target.snapshot();
                let image = image::RgbaImage::from_fn(snapshot.width, snapshot.height, |x, y| {
                    let [a, r, g, b] = snapshot.pixels[(y * snapshot.width + x) as usize].to_be_bytes();
                    image::Rgba([r, g, b, a])
                });
                let mode = if dark { "dark" } else { "light" };
                let band = if width <= 360.0 { "narrow" } else { "wide" };
                image.save(std::path::Path::new(&dir).join(format!("{band}-{width}x{height}-{mode}-{scale}x-{}-{state}.png", if directory { "cwd" } else { "default" })))
                    .expect("save agent hover card evidence");
            }
        };
        context.inject_input(|input| input.pointer = Some(pointer));
        for frame in 0..6 {
            context.frame(&mut target, &mut app);
            if !shown(&app) { capture_pixels(&target, "failed"); }
            assert!(shown(&app), "hover card disappeared on frame {frame}");
            let bounds = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
                (node.role() == cpui::accesskit::Role::Tooltip).then(|| node.bounds()).flatten()
            }).expect("hover card bounds");
            assert_eq!(bounds.x1 - bounds.x0, 238.0);
            assert_eq!(
                bounds.y1 - bounds.y0,
                if directory { 154.0 } else { 131.0 },
                "Pen 12 px content insets, 15 px title/details and 8 px gaps, including live metadata rows",
            );
            assert!(bounds.x0 >= 0.0 && bounds.x1 <= f64::from(width), "the card must fit beside its anchor");
            assert!(bounds.y0 >= 0.0 && bounds.y1 <= f64::from(height), "the card must fit vertically: {bounds:?}");
            let sidebar_max = (width - MAIN_CONTENT_MIN_WIDTH).max(SIDEBAR_MIN_WIDTH);
            let sidebar_width = app.shell.sidebar_width.clamp(SIDEBAR_MIN_WIDTH, sidebar_max);
            if sidebar_width + 238.0 + 25.0 <= width {
                assert_eq!(bounds.x0, f64::from(sidebar_width), "FO9PY places the card at the sidebar edge");
            } else {
                assert!(bounds.y1 <= anchor.y0 || bounds.y0 >= anchor.y1,
                    "narrow card must switch to vertical placement: {bounds:?}, {anchor:?}");
            }
            assert!(
                bounds.x0 >= anchor.x1 || bounds.x1 <= anchor.x0
                    || bounds.y0 >= anchor.y1 || bounds.y1 <= anchor.y0,
                "the hover card must leave its trigger row visible: card={bounds:?}, row={anchor:?}"
            );
            if frame == 5 {
                let snapshot = target.snapshot();
                let pixel = |logical: f64| (logical * f64::from(scale)) as u32;
                if !dark && width == 450.0 && height == 320.0 {
                    let right = (pixel(250.0) * snapshot.width + snapshot.width - 1) as usize;
                    let bottom = ((snapshot.height - 1) * snapshot.width + pixel(350.0)) as usize;
                    for index in [right, bottom] {
                        assert_eq!(snapshot.pixels[index], before_hover[index],
                            "shadow must not be cut at the final physical window pixel");
                    }
                    let x = pixel(bounds.x1 + 6.0);
                    let y = pixel(bounds.y0 + 50.0);
                    let shadow = (y * snapshot.width + x) as usize;
                    assert_ne!(snapshot.pixels[shadow], before_hover[shadow],
                        "shadow must still be drawn outside the card");
                }
                let text_columns = pixel(bounds.x0 + 32.0)..pixel(bounds.x0 + 120.0);
                for offset in [36.0, 60.0, 84.0].into_iter().chain(directory.then_some(108.0)) {
                    let text_rows = pixel(bounds.y0 + offset)..pixel(bounds.y0 + offset + 16.0);
                    let has_text = text_rows.into_iter().any(|y| text_columns.clone().any(|x| {
                        let red = snapshot.pixels[(y * snapshot.width + x) as usize] >> 16 & 0xff;
                        if dark { red > 110 } else { red < 120 }
                    }));
                    assert!(has_text, "the card must paint each detail label at offset {offset}");
                }
            }
        }
        capture_pixels(&target, "pointer");
        context.inject_input(|input| input.pointer = None);
        context.frame(&mut target, &mut app);
        assert!(!shown(&app));

        tab_to(&mut context, &mut target, &mut app, anchor_id);
        assert!(shown(&app));
        let keyboard_bounds = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == cpui::accesskit::Role::Tooltip).then(|| node.bounds()).flatten()
        }).expect("keyboard hover card bounds");
        assert!(keyboard_bounds.x0 >= 0.0 && keyboard_bounds.x1 <= f64::from(width)
            && keyboard_bounds.y0 >= 0.0 && keyboard_bounds.y1 <= f64::from(height),
            "keyboard hover card must fit the window: {keyboard_bounds:?}");
        assert!(keyboard_bounds.x0 >= anchor.x1 || keyboard_bounds.x1 <= anchor.x0
            || keyboard_bounds.y0 >= anchor.y1 || keyboard_bounds.y1 <= anchor.y0,
            "keyboard card must leave the anchor visible: {keyboard_bounds:?}, {anchor:?}");
        let sidebar_max = (width - MAIN_CONTENT_MIN_WIDTH).max(SIDEBAR_MIN_WIDTH);
        let sidebar_width = app.shell.sidebar_width.clamp(SIDEBAR_MIN_WIDTH, sidebar_max);
        if sidebar_width + 238.0 + 25.0 <= width {
            assert_eq!(keyboard_bounds.x0, f64::from(sidebar_width), "keyboard card must align to the sidebar edge");
        } else {
            assert!(keyboard_bounds.y1 <= anchor.y0 || keyboard_bounds.y0 >= anchor.y1,
                "narrow keyboard card must switch to vertical placement: {keyboard_bounds:?}, {anchor:?}");
        }
        capture_pixels(&target, "keyboard");
        context.inject_input(|input| input.keys.push(Key::Escape));
        for _ in 0..3 {
            context.frame(&mut target, &mut app);
            assert!(!shown(&app));
            assert_eq!(context.accessibility().focus, anchor_id);
        }
        context.inject_input(|input| input.keys.push(Key::Tab));
        context.frame(&mut target, &mut app);
        assert_ne!(context.accessibility().focus, anchor_id);
        tab_to(&mut context, &mut target, &mut app, anchor_id);
        assert!(shown(&app));
    }

    #[test]
    fn agent_menu_owns_input_and_returns_focus_to_its_row() {
        use cpui::accesskit::Role;
        use protocol_codec::ClientFrame;

        struct ObservedFixture {
            app: FixtureApp,
            consumed: Vec<bool>,
        }
        impl cpui::App for ObservedFixture {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let input = ui.input();
                let relevant = input.pressed || input.keys.contains(&Key::ContextMenu)
                    || input.keys.contains(&Key::Escape);
                self.app.ui(ui);
                if relevant {
                    self.consumed.push(self.app.terminal.overlay_open);
                }
            }
        }

        let mut bridge = BridgeHost::isolated_for_test();
        let frames = bridge.record_client_frames();
        bridge.snapshots.insert(
            "local".into(),
            serde_json::from_value(json!({
                "focused_workspace_id": "w1",
                "workspaces": [{ "workspace_id": "w1", "label": "Workspace", "active_tab_id": "t1" }],
                "tabs": [{ "workspace_id": "w1", "tab_id": "t1" }],
                "panes": [{ "tab_id": "t1", "pane_id": "agent-pane", "focused": true }],
                "agents": [{
                    "workspace_id": "w1", "pane_id": "agent-pane", "agent": "claude",
                    "name": "Review the layout changes", "agent_status": "blocked"
                }]
            })).unwrap(),
        );
        let fonts = cpui::FontSet::default();
        let mut window = cpui::Offscreen::with_fonts(980.0, 700.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = ObservedFixture {
            app: FixtureApp {
                shell: ShellView::new_for_test(),
                bridge,
                router: Router::new_default(),
                terminal: TerminalHost::new(fonts),
            },
            consumed: Vec::new(),
        };
        context.frame(&mut window, &mut app);
        let (trigger, row) = context.accessibility().nodes.into_iter().find(|(_, node)| {
            node.role() == Role::Button
                && node.label().is_some_and(|label| label.starts_with("Review the layout changes"))
        }).expect("agent row");
        let row = row.bounds().unwrap();
        let menu_present = |context: &cpui::Context| context.accessibility().nodes.iter()
            .any(|(_, node)| node.role() == Role::Menu);
        let pane_focuses = || frames.borrow().iter().filter_map(|frame| match frame {
            ClientFrame::Rpc { method, machine, params, .. } if method == "pane.focus" => {
                Some((machine.clone(), params.as_ref().and_then(|params| params.get("pane_id")).cloned()))
            }
            _ => None,
        }).collect::<Vec<_>>();

        tab_to(&mut context, &mut window, &mut app, trigger);
        context.inject_input(|input| input.keys.push(Key::ContextMenu));
        context.frame(&mut window, &mut app);
        assert!(menu_present(&context), "the focused agent row must open its menu from the keyboard");
        assert_eq!(app.consumed.pop(), Some(true), "the opening key must not reach the terminal");
        assert!(!context.accessibility().nodes.iter().any(|(_, node)| node.role() == Role::Tooltip));
        context.inject_input(|input| input.keys.push(Key::Down));
        context.frame(&mut window, &mut app);
        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut window, &mut app);
        assert!(!menu_present(&context));
        assert_eq!(app.consumed.pop(), Some(true), "Escape still belongs to the menu during dismissal");
        assert_eq!(context.accessibility().focus, trigger);
        assert!(pane_focuses().is_empty());

        let anchor = ((row.x0 + row.x1) as f32 / 2.0, (row.y0 + row.y1) as f32 / 2.0);
        context.inject_input(|input| {
            input.pointer = Some(anchor);
            input.secondary = true;
        });
        context.frame(&mut window, &mut app);
        let item = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::MenuItem && node.label() == Some("Focus")).then(|| node.bounds()).flatten()
        }).expect("Focus action");
        context.inject_input(|input| {
            input.pointer = Some(((item.x0 + item.x1) as f32 / 2.0, (item.y0 + item.y1) as f32 / 2.0));
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut window, &mut app);
        assert!(menu_present(&context));
        assert!(pane_focuses().is_empty(), "press alone must not dispatch");
        context.inject_input(|input| {
            input.down = false;
            input.released = true;
        });
        context.frame(&mut window, &mut app);
        // Exit fade (issue #1589): the menu stays mounted until the eased
        // value settles — pump virtual frames past theme.motion.
        assert!(menu_present(&context), "menu must stay mounted mid-exit-fade");
        let now = std::cell::Cell::new(std::time::Instant::now());
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut window, &mut app);
        }
        assert!(!menu_present(&context));
        assert_eq!(context.accessibility().focus, trigger);
        assert_eq!(pane_focuses(), [(Some("local".into()), Some(json!("agent-pane")))]);

        context.inject_input(|input| input.keys.push(Key::ContextMenu));
        context.frame(&mut window, &mut app);
        assert!(menu_present(&context));
        let viewport = window.snapshot();
        let outside = (viewport.width as f32 - 8.0, viewport.height as f32 / 2.0);
        context.inject_input(|input| {
            input.pointer = Some(outside);
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut window, &mut app);
        assert!(!menu_present(&context), "the outside press dismisses the menu");
        assert_eq!(app.consumed.pop(), Some(true), "that press still belongs to the menu");
        context.inject_input(|input| {
            input.down = false;
            input.released = true;
        });
        context.frame(&mut window, &mut app);
        assert!(!app.app.terminal.overlay_open);
        assert_eq!(pane_focuses(), [(Some("local".into()), Some(json!("agent-pane")))]);
    }

    #[test]
    fn capture_binds_workspace_menu_actions_to_the_target_row() {
        use crate::startup::WorkspaceMenuAction;
        use cpui::accesskit::Role;

        let mut bridge = BridgeHost::isolated_for_test();
        let frames = bridge.record_client_frames();
        bridge.snapshots.insert(
            "local".into(),
            serde_json::from_value(json!({
                "focused_workspace_id": "w1",
                "workspaces": [
                    { "workspace_id": "w1", "label": "First fixture", "pane_count": 1 },
                    { "workspace_id": "w2", "label": "Second fixture", "pane_count": 1 }
                ]
            }))
            .unwrap(),
        );
        let mut shell = ShellView::new_for_test();
        shell.capture = Some(CaptureFrame::for_test());
        shell.panel.store.storage_mut().set_json(
            crate::settings::GENERAL_KEY,
            json!({ "confirmCloseWorkspace": true }),
        );
        let mut router = Router::new_default();
        router.navigate(&Router::workspace_hash("local", "w1"));
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp {
            shell,
            bridge,
            router,
            terminal: TerminalHost::new(fonts),
        };
        context.frame(&mut target, &mut app);

        let (trigger, row) = context
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, node)| {
                node.role() == Role::Button
                    && node
                        .label()
                        .is_some_and(|label| label.starts_with("Second fixture —"))
            })
            .expect("second workspace row");
        let bounds = row.bounds().unwrap();
        let pointer = (bounds.x0 as f32 + 12.0, bounds.y0 as f32 + 12.0);
        context.inject_input(|input| {
            input.pointer = Some(pointer);
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);
        let menu = context
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, node)| node.role() == Role::Menu)
            .expect("workspace menu")
            .1;
        let bounds = menu.bounds().unwrap();
        assert_eq!((bounds.x0 as f32, bounds.y0 as f32), pointer);

        let observe = |app: &FixtureApp, kind| {
            app.shell
                .capture
                .as_ref()
                .unwrap()
                .last_shell()
                .unwrap()
                .overlays
                .iter()
                .find(|overlay| overlay.kind == kind)
                .cloned()
        };
        let workspace_menu = CaptureOverlayKind::WorkspaceMenu;
        let recorded = observe(&app, workspace_menu).unwrap();
        assert_eq!(recorded.machine_id.as_deref(), Some("local"));
        assert_eq!(recorded.target_id.as_deref(), Some("w2"));
        assert_eq!(
            recorded.workspace_items.unwrap().map(|item| item.action),
            [
                WorkspaceMenuAction::Focus,
                WorkspaceMenuAction::Rename,
                WorkspaceMenuAction::NewWorkspace,
                WorkspaceMenuAction::CopyId,
                WorkspaceMenuAction::Close,
            ]
        );

        context.inject_input(|input| {
            input.pointer = None;
            input.keys.push(Key::Down);
        });
        context.frame(&mut target, &mut app);
        context.inject_input(|input| input.keys.push(Key::Down));
        context.frame(&mut target, &mut app);
        assert!(
            observe(&app, workspace_menu)
                .unwrap()
                .workspace_items
                .unwrap()[1]
                .highlighted
        );
        capture_context_menu(&target, bounds, "workspace-dark", 1.0);
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut target, &mut app);
        {
            let rename = app.bridge.rename.borrow();
            let RenameTarget { kind, id, label, machine, .. } = rename.as_ref().expect("rename opened");
            assert_eq!(
                (
                    *kind,
                    id.as_str(),
                    label.as_str(),
                    machine.as_str()
                ),
                ("workspace", "w2", "Second fixture", "local")
            );
        }
        // Let the menu's exit fade settle so Escape below belongs to
        // the rename dialog alone (issue #1589).
        let now = std::cell::Cell::new(std::time::Instant::now());
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut target, &mut app);
        }
        context.inject_input(|input| input.text.push('名'));
        context.frame(&mut target, &mut app);
        assert_eq!(rename_input_value(&context), "名");
        context.inject_input(|input| input.keys.push(Key::Backspace));
        context.frame(&mut target, &mut app);
        for _ in 0..3 {
            context.frame(&mut target, &mut app);
            assert_eq!(rename_input_value(&context), "");
        }
        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut target, &mut app);
        assert!(app.bridge.rename.borrow().is_none());
        context.frame(&mut target, &mut app);
        assert_eq!(context.accessibility().focus, trigger);
        assert!(!frames.borrow().iter().any(|frame| matches!(
            frame, protocol_codec::ClientFrame::Rpc { method, .. } if method == "workspace.rename"
        )));

        context.inject_input(|input| {
            input.pointer = Some(pointer);
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);
        context.inject_input(|input| {
            input.pointer = None;
            input.keys.push(Key::Escape);
        });
        context.frame(&mut target, &mut app);
        assert!(observe(&app, workspace_menu).is_none());
        assert_eq!(context.accessibility().focus, trigger);

        context.inject_input(|input| {
            input.pointer = Some(pointer);
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);
        // Let the fade-in settle so the exit fade below has progress
        // to play (issue #1589).
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut target, &mut app);
        }
        let rename = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::MenuItem && node.label() == Some("Rename…"))
                .then(|| node.bounds())
                .flatten()
        }).expect("rename menu item");
        let item_pointer = ((rename.x0 + rename.x1) as f32 / 2.0, (rename.y0 + rename.y1) as f32 / 2.0);
        context.inject_input(|input| {
            input.pointer = Some(item_pointer);
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut target, &mut app);
        assert!(observe(&app, workspace_menu).is_some(), "press inside dismissed the menu");
        context.inject_input(|input| {
            input.pointer = Some(item_pointer);
            input.released = true;
            input.down = false;
        });
        context.frame(&mut target, &mut app);
        // Exit fade (issue #1589): still mounted mid-fade, gone after
        // the eased value settles — pump virtual frames past theme.motion.
        assert!(
            observe(&app, workspace_menu).is_some(),
            "menu must stay mounted mid-exit-fade"
        );
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut target, &mut app);
        }
        assert!(observe(&app, workspace_menu).is_none());
        {
            let rename = app.bridge.rename.borrow();
            assert_eq!(rename.as_ref().map(|target| target.id.as_str()), Some("w2"));
        }
        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut target, &mut app);
        assert!(app.bridge.rename.borrow().is_none());
        assert_eq!(context.accessibility().focus, trigger);

        context.inject_input(|input| {
            input.shift = true;
            input.keys.push(Key::F10);
        });
        context.frame(&mut target, &mut app);
        assert_eq!(
            observe(&app, workspace_menu).unwrap().target_id.as_deref(),
            Some("w2")
        );
        context.inject_input(|input| {
            input.shift = false;
            input.keys.push(Key::Up);
        });
        context.frame(&mut target, &mut app);
        assert!(
            observe(&app, workspace_menu)
                .unwrap()
                .workspace_items
                .unwrap()[4]
                .highlighted
        );
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut target, &mut app);
        let dialog = CaptureOverlayKind::CloseWorkspace;
        assert_eq!(
            observe(&app, dialog).unwrap().target_id.as_deref(),
            Some("w2")
        );
        // Let the menu's exit fade settle so Escape below belongs to
        // the confirm dialog alone (issue #1589).
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut target, &mut app);
        }
        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut target, &mut app);
        context.frame(&mut target, &mut app);
        assert!(observe(&app, dialog).is_none());
        assert_eq!(context.accessibility().focus, trigger);
    }

    /// Issue #1404: once a menu choice starts the exit fade, the
    /// light-dismiss layer must stop covering the window — the next
    /// press belongs to the UI beneath (the Web
    /// `data-ending-style:pointer-events-none` contract), not to the
    /// fading overlay.
    #[test]
    fn workspace_menu_exit_fade_lets_the_next_press_reach_the_row() {
        use cpui::accesskit::Role;
        use protocol_codec::ClientFrame;

        let mut bridge = BridgeHost::isolated_for_test();
        let frames = bridge.record_client_frames();
        bridge.snapshots.insert(
            "local".into(),
            serde_json::from_value(json!({
                "focused_workspace_id": "w1",
                "workspaces": [
                    { "workspace_id": "w1", "label": "First fixture", "pane_count": 1 },
                    { "workspace_id": "w2", "label": "Second fixture", "pane_count": 1 },
                    { "workspace_id": "w3", "label": "Third fixture", "pane_count": 1 }
                ]
            }))
            .unwrap(),
        );
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp {
            shell,
            bridge,
            router,
            terminal: TerminalHost::new(fonts),
        };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                    offscreen: &mut cpui::Offscreen,
                    app: &mut FixtureApp| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        let row_center = |context: &cpui::Context, prefix: &str| {
            context
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == Role::Button
                        && node.label().is_some_and(|label| label.starts_with(prefix)))
                    .then(|| node.bounds())
                    .flatten()
                })
                .map(|bounds| {
                    (
                        ((bounds.x0 + bounds.x1) / 2.0) as f32,
                        ((bounds.y0 + bounds.y1) / 2.0) as f32,
                    )
                })
                .unwrap_or_else(|| panic!("missing workspace row {prefix}"))
        };
        let press_at = |context: &mut cpui::Context, point: (f32, f32)| {
            context.inject_input(|input| {
                input.pointer = Some(point);
                input.secondary = false;
                input.pressed = true;
                input.down = true;
            });
        };
        let release_at = |context: &mut cpui::Context, point: (f32, f32)| {
            context.inject_input(|input| {
                input.pointer = Some(point);
                input.released = true;
                input.down = false;
            });
        };

        // Right-click the first row: the menu opens at the press point
        // and its panel hangs over the rows below it.
        let first = row_center(&context, "First fixture —");
        context.inject_input(|input| {
            input.pointer = Some(first);
            input.secondary = true;
        });
        pump(&mut context, &mut offscreen, &mut app);

        // Choose "Focus": the action dispatches and the exit fade starts.
        let focus_item = context
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == Role::MenuItem && node.label() == Some("Focus"))
                    .then(|| node.bounds())
                    .flatten()
            })
            .map(|bounds| {
                (
                    ((bounds.x0 + bounds.x1) / 2.0) as f32,
                    ((bounds.y0 + bounds.y1) / 2.0) as f32,
                )
            })
            .expect("Focus menu item");
        press_at(&mut context, focus_item);
        pump(&mut context, &mut offscreen, &mut app);
        release_at(&mut context, focus_item);
        pump(&mut context, &mut offscreen, &mut app);
        assert!(
            context
                .accessibility()
                .nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Menu),
            "menu must stay mounted mid-exit-fade"
        );

        // The next press lands on the second workspace row — underneath
        // the still-fading panel — and must reach the row.
        let menu_bounds = context
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == Role::Menu).then(|| node.bounds()).flatten()
            })
            .expect("fading menu bounds");
        let second = row_center(&context, "Second fixture —");
        let inside_panel = second.0 >= menu_bounds.x0 as f32
            && second.0 <= menu_bounds.x1 as f32
            && second.1 >= menu_bounds.y0 as f32
            && second.1 <= menu_bounds.y1 as f32;
        assert!(
            inside_panel,
            "the press must land inside the fading panel to cover the inert path"
        );
        press_at(&mut context, second);
        pump(&mut context, &mut offscreen, &mut app);
        release_at(&mut context, second);
        pump(&mut context, &mut offscreen, &mut app);

        let focused: Vec<String> = frames
            .borrow()
            .iter()
            .filter_map(|frame| match frame {
                ClientFrame::Rpc {
                    method, params, ..
                } if method == "workspace.focus" => params
                    .as_ref()
                    .and_then(|params| params.get("workspace_id"))
                    .and_then(|id| id.as_str())
                    .map(str::to_owned),
                _ => None,
            })
            .collect();
        assert_eq!(
            focused.last().map(String::as_str),
            Some("w2"),
            "the press during the exit fade must reach the second workspace row"
        );
    }

    #[test]
    fn capture_binds_the_tab_menu_variants_through_pointer_and_keyboard() {
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                check_tab_menu_variants(dark, scale);
            }
        }
    }

    fn check_tab_menu_variants(dark: bool, scale: f32) {
        use cpui::accesskit::{Action, ActionRequest, Role, TreeId};

        let mut bridge = BridgeHost::isolated_for_test();
        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "active_tab_id": "t1" }],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1", "label": "First fixture tab" },
                { "workspace_id": "w1", "tab_id": "t2", "label": "Second fixture tab" }
            ],
            "panes": [{ "pane_id": "p1", "tab_id": "t1", "focused": true }]
        })).unwrap();
        bridge.snapshots.insert("local".into(), snapshot);
        let mut shell = ShellView::new_for_test();
        shell.capture = Some(CaptureFrame::for_test());
        let mut router = Router::new_default();
        router.navigate(&Router::workspace_hash("local", "w1"));
        let fonts = cpui::FontSet::default();
        let mut target = cpui::Offscreen::with_fonts(1440.0, 900.0, scale, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(dark));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
        context.frame(&mut target, &mut app);

        let (tab, node) = context.accessibility().nodes.into_iter().find(|(_, node)| {
            node.role() == Role::Button && node.label() == Some("First fixture tab")
        }).expect("tab button");
        let rect = node.bounds().unwrap();
        let pointer = (rect.x0 as f32 + 4.0, rect.y0 as f32 + 4.0);
        context.inject_input(|input| {
            input.pointer = Some(pointer);
            input.secondary = true;
        });
        context.frame(&mut target, &mut app);

        let menu = context.accessibility().nodes.into_iter()
            .find(|(_, node)| node.role() == Role::Menu).expect("tab menu").1;
        let bounds = menu.bounds().unwrap();
        assert_eq!((bounds.x0 as f32, bounds.y0 as f32), pointer);
        assert_eq!(bounds.x1 - bounds.x0, 216.0);
        // Settle the #1552 open fade: the pixel assertions below read
        // the final-state panel, and real `Instant::now` deltas between
        // test frames are ~0 — step virtual frame time instead.
        let now = std::cell::Cell::new(std::time::Instant::now());
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut target, &mut app);
        }
        let recorded = |app: &FixtureApp| {
            let overlays = &app.shell.capture.as_ref().unwrap().last_shell().unwrap().overlays;
            overlays.iter().find(|overlay| overlay.kind == CaptureOverlayKind::TabMenu).cloned()
        };
        let initial = recorded(&app).expect("recorded tab menu");
        assert_eq!(initial.target_id.as_deref(), Some("t1"));
        assert_eq!(
            initial.tab_items.iter().map(|item| item.enabled).collect::<Vec<_>>(),
            [false, true, false, true, true]
        );
        let highlight_sample = |target: &cpui::Offscreen| {
            let frame = target.snapshot();
            let x = ((bounds.x1 - 24.0) * f64::from(scale)).round() as usize;
            let y = ((bounds.y0 + 46.0) * f64::from(scale)).round() as usize;
            let [_, r, g, b] = frame.pixels[y * frame.width as usize + x].to_be_bytes();
            [r, g, b]
        };
        let rest = highlight_sample(&target);

        context.inject_input(|input| {
            input.pointer = None;
            input.keys.push(Key::Down);
        });
        context.frame(&mut target, &mut app);
        let focused = recorded(&app).unwrap();
        assert_eq!(
            focused.tab_items.iter().filter(|item| item.highlighted).map(|item| item.action).collect::<Vec<_>>(),
            [TabMenuAction::Rename]
        );
        let first_item = context.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::MenuItem && node.label() == Some("Focus tab"))
                .then(|| node.bounds()).flatten()
        }).expect("disabled tab item bounds");
        let name = if dark { "tab-dark" } else { "tab-light" };
        capture_context_menu(&target, bounds, name, scale);
        assert_eq!(
            (first_item.x0 - bounds.x0, first_item.y0 - bounds.y0, bounds.y1 - bounds.y0),
            (4.0, 4.0, 157.0),
            "Pen menu inset includes its inner stroke, with five 28 px rows and one 9 px separator",
        );
        for (index, value) in highlight_sample(&target).into_iter().enumerate() {
            let expected = if dark {
                let under = f32::from(rest[index]);
                under + (255.0 - under) * (10.0 / 255.0)
            } else {
                f32::from([244_u8, 244, 245][index])
            };
            assert!(
                (f32::from(value) - expected).abs() <= 2.0,
                "Pen highlight over the glass at {scale}×, dark={dark}: expected {expected}, got {value}",
            );
        }
        let mut changed_theme = crate::story_app::cpui_theme(!dark);
        changed_theme.motion = 0.0;
        context.set_theme(changed_theme);
        context.frame(&mut target, &mut app);
        let rethemed = recorded(&app).expect("theme change keeps the menu open");
        assert_eq!(rethemed.target_id.as_deref(), Some("t1"));
        assert!(rethemed.tab_items.iter().any(|item| item.action == TabMenuAction::Rename && item.highlighted));
        let changed_fill = highlight_sample(&target)[0];
        assert!(if dark { changed_fill > 230 } else { changed_fill < 40 },
            "an open menu must reflect the new theme: {changed_fill}");
        context.inject_input(|input| input.keys.push(Key::Escape));
        context.frame(&mut target, &mut app);
        assert!(recorded(&app).is_none());
        assert_eq!(context.accessibility().focus, tab);

        assert!(context.accessibility_action(ActionRequest {
            action: Action::Focus, target_tree: TreeId::ROOT, target_node: tab, data: None,
        }));
        context.inject_input(|input| input.keys.push(Key::ContextMenu));
        context.frame(&mut target, &mut app);
        assert_eq!(recorded(&app).unwrap().target_id.as_deref(), Some("t1"));
        context.inject_input(|input| {
            input.pointer = Some((900.0, 640.0));
            input.pressed = true;
        });
        context.frame(&mut target, &mut app);
        assert!(recorded(&app).is_none());
        assert!(context.accessibility_action(ActionRequest {
            action: Action::Focus, target_tree: TreeId::ROOT, target_node: tab, data: None,
        }));
        context.inject_input(|input| {
            input.pointer = None;
            input.shift = true;
            input.keys.push(Key::F10);
        });
        context.frame(&mut target, &mut app);
        assert_eq!(recorded(&app).unwrap().target_id.as_deref(), Some("t1"));
        context.inject_input(|input| input.shift = false);
        context.inject_input(|input| input.keys.push(Key::Down));
        context.frame(&mut target, &mut app);
        context.inject_input(|input| input.keys.push(Key::Enter));
        context.frame(&mut target, &mut app);
        assert!(recorded(&app).is_none());
        assert_eq!(app.bridge.rename.borrow().as_ref().map(|rename| rename.id.as_str()), Some("t1"));
    }

    #[test]
    fn pen_pane_strokes_composite_over_the_card_fill() {
        struct PaneStroke {
            dark: bool,
        }

        impl cpui::App for PaneStroke {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let tokens = crate::tokens::tokens(self.dark);
                ui.row().p(8.0).gap(8.0).children(|ui| {
                    for border in [tokens.pane_border_focused, tokens.raised_border] {
                        ui.column()
                            .w(32.0)
                            .h(40.0)
                            .bg(tokens.card)
                            .border(1.0, border)
                            .rounded(12.0)
                            .children(|_| {});
                    }
                });
            }
        }

        for (dark, focused, unfocused, card) in [
            (true, 0x535353, 0x2f2f2f, 0x0d0d0d),
            (false, 0xdddddd, 0xe3e3e3, 0xffffff),
        ] {
            for scale in [1usize, 2] {
                let fonts = cpui::FontSet::default();
                let mut target =
                    cpui::Offscreen::with_fonts(96.0, 56.0, scale as f32, &fonts).unwrap();
                let mut ctx = cpui::Context::new(crate::story_app::cpui_theme(dark));
                ctx.frame(&mut target, &mut PaneStroke { dark });

                let snapshot = target.snapshot();
                let rgb = |x| snapshot.pixels[(28 * scale) * (96 * scale) + x * scale] & 0x00ff_ffff;
                assert_eq!(rgb(8), focused, "focused edge at {scale}×, dark={dark}");
                assert_eq!(rgb(48), unfocused, "unfocused edge at {scale}×, dark={dark}");
                assert_eq!(rgb(24), card, "card fill at {scale}×, dark={dark}");
            }
        }
    }

    #[test]
    fn pen_menu_backdrop_blur_preserves_corners_and_matches_full_redraw() {
        use cpui::{Color, Place, Style};

        struct BackdropFixture {
            stripe: Color,
            menu: Option<Style>,
        }
        impl cpui::App for BackdropFixture {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.row().w_fill().h_fill().children(|ui| {
                    ui.column().w(62.0).h_fill().bg(self.stripe);
                    ui.column().w_fill().h_fill().bg(Color::hex(0x0000ff));
                });
                if let Some(menu) = self.menu {
                    ui.overlay(Place::At(64.0, 40.0)).style(menu).children(|_| {});
                }
            }
        }
        for dark in [true, false] {
            for scale in [1usize, 2] {
                let fonts = crate::tokens::product_fonts();
                let mut target = cpui::Offscreen::with_fonts(480.0, 240.0, scale as f32, &fonts).unwrap();
                let mut ctx = cpui::Context::new(crate::story_app::cpui_theme(dark));
                let menu = context_menu_style(tokens(dark)).h(56.0);
                let mut app = BackdropFixture {
                    stripe: Color::hex(0xff0000),
                    menu: Some(menu.backdrop_blur(0.0)),
                };
                let x = |x, y| (y * scale) * (480 * scale) + (x * scale);
                ctx.frame(&mut target, &mut app);
                let corner = target.snapshot().pixels[x(64, 40)];
                let outside = target.snapshot().pixels[x(63, 64)];
                let sample = x(66, 64);
                let flat = target.snapshot().pixels[sample];

                app.menu = Some(menu);
                ctx.frame(&mut target, &mut app);
                assert_eq!(target.snapshot().pixels[x(64, 40)], corner);
                assert_eq!(target.snapshot().pixels[x(63, 64)], outside);
                let blurred = target.snapshot().pixels[sample];
                assert_ne!(blurred, flat, "the menu must blur the edge in dark={dark} at {scale}×");

                // The changed stripe never reaches the menu footprint.
                app.stripe = Color::hex(0x00ff00);
                ctx.frame(&mut target, &mut app);
                let partial = target.snapshot().pixels.to_vec();
                assert_ne!(partial[sample], blurred);
                target.invalidate();
                ctx.frame(&mut target, &mut app);
                assert_eq!(target.snapshot().pixels, partial);

                app.menu = None;
                ctx.frame(&mut target, &mut app);
                let closed = target.snapshot().pixels.to_vec();
                target.invalidate();
                ctx.frame(&mut target, &mut app);
                assert_eq!(target.snapshot().pixels, closed);
                assert_eq!(closed[sample] & 0x00ff_ffff, 0x0000ff);
            }
        }
    }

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

    /// #1217: `context_menu_place` anchors at the secondary press
    /// edge's own position — a batched press+release must open the
    /// menu where the press happened, not at the frame's latest
    /// pointer. Flag-only synthetic input keeps the `input.pointer`
    /// fallback.
    #[test]
    fn context_menu_place_prefers_press_edge_position() {
        use cpui::{App, Context, Frame, Offscreen, Place, PointerButton, PointerEdge, Rect};
        use std::cell::RefCell;
        use std::rc::Rc;

        struct Rig {
            seen: Rc<RefCell<Option<Place>>>,
        }
        impl App for Rig {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.row().pt(100.0).pl(100.0).children(|ui| {
                    let response = ui.button("target").response();
                    if response.secondary_clicked() {
                        *self.seen.borrow_mut() = context_menu_place(ui, &response);
                    }
                });
            }
            fn paint(&mut self, _tag: u32, _frame: &mut Frame<'_>, _rect: Rect) {}
        }

        let fonts = cpui::FontSet::default();
        let mut off = Offscreen::with_fonts(800.0, 600.0, 1.0, &fonts).expect("offscreen");
        let mut ctx = Context::new(crate::story_app::cpui_theme(true));
        let seen = Rc::new(RefCell::new(None));
        let mut app = Rig {
            seen: seen.clone(),
        };
        // One warm frame so last frame's hit regions exist —
        // `ctx.secondary` hit-tests against them.
        ctx.frame(&mut off, &mut app);

        // Press edge at (110,110) — inside the button — while the
        // frame's aggregate pointer already moved to (700,500).
        ctx.inject_input(|input| {
            input.secondary = true;
            input.pointer = Some((700.0, 500.0));
            input.pointer_edges.push(PointerEdge {
                button: PointerButton::Secondary,
                down: true,
                pos: Some((110.0, 110.0)),
            });
        });
        ctx.frame(&mut off, &mut app);
        assert_eq!(
            *seen.borrow(),
            Some(Place::At(110.0, 110.0)),
            "menu must anchor at the press edge, not the drifted pointer"
        );

        // Flag-only synthetic input (no edges): the pointer position
        // is the anchor, preserving the pre-#1217 fallback.
        *seen.borrow_mut() = None;
        ctx.inject_input(|input| {
            input.secondary = true;
            input.pointer = Some((120.0, 115.0));
        });
        ctx.frame(&mut off, &mut app);
        assert_eq!(*seen.borrow(), Some(Place::At(120.0, 115.0)));
    }

    /// #1217: application-owned menu panels cap at the viewport room
    /// (`panel_layer`'s `max-h` scroll body, canonical
    /// `max-h-(--available-height) overflow-y-auto`) — a tall menu
    /// must never paint past the window edge.
    #[test]
    fn context_menu_content_scrolls_within_viewport() {
        use cpui::{App, Context, Frame, Offscreen, Place, Rect};

        struct MenuRig;
        impl App for MenuRig {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let trigger = ui.button("target").response();
                ui.context_menu_content(
                    Place::At(400.0, 140.0),
                    crate::components::menu::floating_glass_style(
                        crate::tokens::tokens(ui.theme().is_dark()),
                    ),
                    &trigger,
                    true,
                    |ui| {
                        for i in 0..60 {
                            ui.menu_item(format!("item {i}"));
                        }
                    },
                );
            }
            fn paint(&mut self, _tag: u32, _frame: &mut Frame<'_>, _rect: Rect) {}
        }

        let fonts = cpui::FontSet::default();
        // Short window: 60 items cannot fit — the scroll cap must engage.
        let mut off = Offscreen::with_fonts(800.0, 300.0, 1.0, &fonts).expect("offscreen");
        let mut ctx = Context::new(crate::story_app::cpui_theme(true));
        let mut app = MenuRig;
        for _ in 0..2 {
            ctx.frame(&mut off, &mut app);
        }
        let nodes = ctx.accessibility().nodes.clone();
        let obs = crate::observe::observe(&nodes);
        let menu = obs
            .nodes
            .iter()
            .find(|n| n.role == "menu")
            .expect("context menu rendered");
        assert!(
            menu.bounds.h <= 300.0 - 2.0 * cpui::FLOAT_GAP + 0.5,
            "menu height {} exceeds the viewport-bounded cap",
            menu.bounds.h
        );
        assert!(
            menu.bounds.y + menu.bounds.h <= 300.0 - cpui::FLOAT_GAP + 0.5,
            "menu bottom {} escapes the 300px window",
            menu.bounds.y + menu.bounds.h
        );
    }
    /// Two workspaces on `local`; dragging the first row below the
    /// second commits exactly one `workspace.move` and no row click
    /// (`workspace.focus` / navigation) — the press-edge arm keeps
    /// `drag.active` reachable and the release click suppressed.
    #[test]
    fn sidebar_workspace_drag_commits_move_without_row_click() {
        use cpui::accesskit::Role;
        use protocol_codec::ClientFrame;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true, "label": "alpha" },
                { "workspace_id": "w2", "active_tab_id": "t2", "label": "beta" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1" },
                { "workspace_id": "w2", "tab_id": "t2" }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true },
                { "pane_id": "p2", "tab_id": "t2", "workspace_id": "w2" }
            ],
            "layouts": [
                { "workspace_id": "w1", "tab_id": "t1", "focused_pane_id": "p1" },
                { "workspace_id": "w2", "tab_id": "t2", "focused_pane_id": "p2" }
            ]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        let commands = bridge.record_client_frames();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
        context.frame(&mut offscreen, &mut app);
        context.frame(&mut offscreen, &mut app);

        let row_bounds = |context: &cpui::Context, prefix: &str| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button
                    && node.label().is_some_and(|l| l.starts_with(prefix)))
                .then(|| node.bounds())
                .flatten()
            })
        };
        let a = row_bounds(&context, "alpha").expect("alpha workspace row");
        let b = row_bounds(&context, "beta").expect("beta workspace row");
        let start = ((a.x0 + a.x1) / 2.0, (a.y0 + a.y1) / 2.0);
        let (sx, sy) = (start.0 as f32, start.1 as f32);
        let ey = b.y1 as f32 - 2.0;
        // Press edge arms the drag; held frames past 4px activate it.
        context.inject_input(|input| {
            input.pointer = Some((sx, sy));
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut offscreen, &mut app);
        for k in 1..=6 {
            let y = sy + (ey - sy) * k as f32 / 6.0;
            context.inject_input(|input| {
                input.pointer = Some((sx, y));
                input.down = true;
            });
            context.frame(&mut offscreen, &mut app);
        }
        context.inject_input(|input| {
            input.pointer = Some((sx, ey));
            input.released = true;
            input.down = false;
        });
        context.frame(&mut offscreen, &mut app);
        context.frame(&mut offscreen, &mut app);

        let frames = commands.borrow();
        let moves: Vec<&serde_json::Map<String, serde_json::Value>> = frames
            .iter()
            .filter_map(|frame| match frame {
                ClientFrame::Rpc {
                    method,
                    params: Some(params),
                    ..
                } if method == "workspace.move" => Some(params),
                _ => None,
            })
            .collect();
        assert_eq!(moves.len(), 1, "workspace.move must fire exactly once");
        assert_eq!(moves[0].get("workspace_id").and_then(|v| v.as_str()), Some("w1"));
        assert_eq!(moves[0].get("insert_index").and_then(|v| v.as_u64()), Some(2));
        assert!(
            !frames.iter().any(|frame| matches!(
                frame,
                ClientFrame::Rpc { method, .. }
                    if method == "workspace.focus" || method == "workspace.create"
            )),
            "drag release must not fire a workspace row click"
        );
        assert!(
            matches!(
                app.router.route(),
                ShellRoute::Workspace { workspace_id: None, .. }
            ),
            "drag release must not navigate"
        );
    }

    /// Same drag, but the dragged row carries `worktree.repo_key` shared
    /// with a sibling (issue #1283): the commit must issue one
    /// `workspace.move_block` for the whole block — dragged row first —
    /// anchored before the first non-block row at the insert point, and
    /// no single `workspace.move`.
    #[test]
    fn sidebar_workspace_drag_commits_move_block_for_repo_keyed_rows() {
        use cpui::accesskit::Role;
        use protocol_codec::ClientFrame;

        let wt = |repo_key: &str| {
            json!({ "repo_key": repo_key, "is_linked_worktree": false })
        };
        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true,
                  "label": "alpha", "worktree": wt("repo-a") },
                { "workspace_id": "w2", "active_tab_id": "t2",
                  "label": "beta", "worktree": wt("repo-a") },
                { "workspace_id": "w3", "active_tab_id": "t3", "label": "gamma" },
                { "workspace_id": "w4", "active_tab_id": "t4", "label": "delta" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1" },
                { "workspace_id": "w2", "tab_id": "t2" },
                { "workspace_id": "w3", "tab_id": "t3" },
                { "workspace_id": "w4", "tab_id": "t4" }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true },
                { "pane_id": "p2", "tab_id": "t2", "workspace_id": "w2" },
                { "pane_id": "p3", "tab_id": "t3", "workspace_id": "w3" },
                { "pane_id": "p4", "tab_id": "t4", "workspace_id": "w4" }
            ],
            "layouts": [
                { "workspace_id": "w1", "tab_id": "t1", "focused_pane_id": "p1" },
                { "workspace_id": "w2", "tab_id": "t2", "focused_pane_id": "p2" },
                { "workspace_id": "w3", "tab_id": "t3", "focused_pane_id": "p3" },
                { "workspace_id": "w4", "tab_id": "t4", "focused_pane_id": "p4" }
            ]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        let commands = bridge.record_client_frames();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
        context.frame(&mut offscreen, &mut app);
        context.frame(&mut offscreen, &mut app);

        let row_bounds = |context: &cpui::Context, prefix: &str| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button
                    && node.label().is_some_and(|l| l.starts_with(prefix)))
                .then(|| node.bounds())
                .flatten()
            })
        };
        let a = row_bounds(&context, "alpha").expect("alpha workspace row");
        let g = row_bounds(&context, "gamma").expect("gamma workspace row");
        let start = ((a.x0 + a.x1) / 2.0, (a.y0 + a.y1) / 2.0);
        let (sx, sy) = (start.0 as f32, start.1 as f32);
        // Release inside gamma's lower half → insert index 3 (before w4).
        let ey = g.y1 as f32 - 2.0;
        context.inject_input(|input| {
            input.pointer = Some((sx, sy));
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut offscreen, &mut app);
        for k in 1..=6 {
            let y = sy + (ey - sy) * k as f32 / 6.0;
            context.inject_input(|input| {
                input.pointer = Some((sx, y));
                input.down = true;
            });
            context.frame(&mut offscreen, &mut app);
        }
        context.inject_input(|input| {
            input.pointer = Some((sx, ey));
            input.released = true;
            input.down = false;
        });
        context.frame(&mut offscreen, &mut app);
        context.frame(&mut offscreen, &mut app);

        let frames = commands.borrow();
        let blocks: Vec<&serde_json::Map<String, serde_json::Value>> = frames
            .iter()
            .filter_map(|frame| match frame {
                ClientFrame::Rpc {
                    method,
                    params: Some(params),
                    ..
                } if method == "workspace.move_block" => Some(params),
                _ => None,
            })
            .collect();
        assert_eq!(blocks.len(), 1, "workspace.move_block must fire exactly once");
        let ids: Vec<&str> = blocks[0]
            .get("workspace_ids")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(ids, ["w1", "w2"], "block ids are dragged row first, then display order");
        assert_eq!(
            blocks[0].get("before_workspace_id").and_then(|v| v.as_str()),
            Some("w4"),
            "block lands before the first non-block row at the insert point"
        );
        assert!(
            !frames.iter().any(|frame| matches!(
                frame,
                ClientFrame::Rpc { method, .. } if method == "workspace.move"
            )),
            "a repo-keyed drag must not fall back to single workspace.move"
        );
    }

    /* -------- in-memory herdr for session-backed bridge tests (#1604) -- */

    /// Minimal fake herdr over `herdr_bridge::mem` — the same wire
    /// contract `herdr-bridge/tests/client/session.rs` scripts:
    /// `session.snapshot` answers per connection, `events.subscribe`
    /// stays open, every other RPC echoes a result.
    struct FakeHerdr {
        hub: Arc<herdr_bridge::mem::MemHubOwned>,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
        /// `session.snapshot` payload — mutable so a test can move the
        /// fake's remote truth forward (workspace/tab/pane creation)
        /// between steps without rebuilding the rig.
        snapshot: Arc<std::sync::Mutex<Value>>,
    }

    impl FakeHerdr {
        fn start() -> Self {
            let hub = Arc::new(herdr_bridge::mem::MemHubOwned::new());
            let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let snapshot = Arc::new(std::sync::Mutex::new(fake_herdr_snapshot()));
            let worker_hub = hub.clone();
            let worker_shutdown = shutdown.clone();
            let worker_snapshot = snapshot.clone();
            let thread = std::thread::spawn(move || {
                use std::sync::atomic::Ordering;
                while !worker_shutdown.load(Ordering::SeqCst) {
                    let Some(end) = worker_hub.accept(Duration::from_millis(50)) else {
                        continue;
                    };
                    let snapshot = worker_snapshot.clone();
                    std::thread::spawn(move || Self::handle(end, snapshot));
                }
            });
            Self {
                hub,
                shutdown,
                thread: Some(thread),
                snapshot,
            }
        }

        /// Replace the snapshot `session.snapshot` answers with.
        fn set_snapshot(&self, snapshot: Value) {
            *self.snapshot.lock().unwrap() = snapshot;
        }

        fn connector(&self) -> Arc<dyn herdr_bridge::io::Connector> {
            Arc::new(self.hub.connector())
        }

        fn handle(
            mut end: herdr_bridge::mem::MemEnd,
            snapshot: Arc<std::sync::Mutex<Value>>,
        ) {
            use std::io::Read;
            let Some(request) = read_request_line(&mut end) else {
                return;
            };
            match request["method"].as_str() {
                Some("session.snapshot") => {
                    write_json_line(
                        &mut end,
                        &json!({
                            "id": request["id"],
                            "result": { "snapshot": snapshot.lock().unwrap().clone() },
                        }),
                    );
                    end.close();
                }
                Some("events.subscribe") => {
                    write_json_line(
                        &mut end,
                        &json!({
                            "id": request["id"],
                            "result": { "type": "subscription_started" },
                        }),
                    );
                    // The subscription lives for the session's life —
                    // drain until the client hangs up.
                    let mut buf = [0u8; 8192];
                    while matches!(end.read(&mut buf), Ok(n) if n > 0) {}
                    end.close();
                }
                _ => {
                    write_json_line(
                        &mut end,
                        &json!({
                            "id": request["id"],
                            "result": {
                                "method": request["method"],
                                "params": request["params"],
                            },
                        }),
                    );
                    end.close();
                }
            }
        }
    }

    impl Drop for FakeHerdr {
        fn drop(&mut self) {
            self.shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn fake_herdr_snapshot() -> Value {
        json!({
            "protocol": 22,
            "version": "test",
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "label": "alpha", "active_tab_id": "t1",
                  "focused": true, "tab_count": 1, "pane_count": 1 }
            ],
            "tabs": [
                { "tab_id": "t1", "workspace_id": "w1", "focused": true,
                  "label": "", "number": 1, "pane_count": 1 }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1",
                  "focused": true, "terminal_id": "term-1", "revision": 1 }
            ],
            "agents": [],
            "layouts": [{
                "workspace_id": "w1", "tab_id": "t1", "focused_pane_id": "p1",
                "panes": [{ "pane_id": "p1", "focused": true,
                    "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 }
                }]
            }]
        })
    }

    fn read_request_line(end: &mut herdr_bridge::mem::MemEnd) -> Option<Value> {
        use std::io::Read;
        let mut byte = [0u8; 1];
        let mut line = Vec::new();
        loop {
            match end.read(&mut byte) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            if byte[0] == b'\n' {
                break;
            }
            line.push(byte[0]);
            if line.len() > 1 << 20 {
                return None;
            }
        }
        serde_json::from_slice(&line).ok()
    }

    fn write_json_line(end: &mut herdr_bridge::mem::MemEnd, frame: &Value) {
        use std::io::Write;
        let mut bytes = serde_json::to_vec(frame).unwrap();
        bytes.push(b'\n');
        let _ = end.write_all(&bytes);
        let _ = end.flush();
    }

    /// The test never attaches a terminal — refuse link opens.
    struct NoAttach;

    impl herdr_bridge::attach::LinkFactory for NoAttach {
        fn open(
            &self,
            _req: herdr_bridge::attach::AttachRequest,
            _handlers: herdr_bridge::client_link::LinkHandlers,
            on_ready: herdr_bridge::attach::OnReady,
        ) {
            on_ready(Err("test rig has no attach transport".into()));
        }
    }

    /// Sidebar header "New workspace" (issue #1604): a real pointer
    /// click must emit `machine_connect`, then `workspace.create
    /// {focus: true}` once the machine session lands — the canonical
    /// `newWorkspace` ordering (`connection.ts` awaits `ensureMachine`
    /// first; the hub refuses RPCs while connecting).
    #[test]
    fn sidebar_new_workspace_button_waits_for_a_session() {
        use cpui::accesskit::Role;
        use herdr_bridge::client_session::{ClientSession, ConnectFactory, SessionHubOptions};
        use herdr_bridge::machines::SavedMachine;
        use protocol_codec::ClientFrame;
        use std::sync::{Condvar, Mutex};

        let fake = FakeHerdr::start();
        // Gate the connect factory so the session lands only when the
        // test releases it — the click must defer `workspace.create`
        // instead of firing it into a connecting machine.
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_factory = gate.clone();
        let api = fake.connector();
        let connect: ConnectFactory = Arc::new(move |id, detail, send| {
            if id != "local" {
                return Err(herdr_bridge::HerdrError {
                    code: "fixture_only".into(),
                    message: "only the local fixture can connect".into(),
                    fields: None,
                });
            }
            let (lock, cv) = &*gate_factory;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
            drop(open);
            ClientSession::with_factory(
                api.clone(),
                Arc::new(NoAttach),
                id.to_string(),
                detail,
                send,
            )
        });
        let machines = Arc::new(|| -> Vec<SavedMachine> { Vec::new() });
        let mut bridge = BridgeHost::with_test_hub(SessionHubOptions {
            connect: Some(connect),
            list_machines: Some(machines),
            run_herdr: Some(Arc::new(|_, _| panic!("fixture cannot modify the registry"))),
            refresh_interval: Some(Duration::from_secs(3600)),
            ..Default::default()
        });
        let commands = bridge.record_client_frames();
        bridge.machines = serde_json::from_value(json!([
            { "id": "local", "label": "Local", "kind": "local", "status": "online" }
        ]))
        .unwrap();
        bridge
            .snapshots
            .insert("local".into(), serde_json::from_value(fake_herdr_snapshot()).unwrap());
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
        context.frame(&mut offscreen, &mut app);
        context.frame(&mut offscreen, &mut app);

        let creates = |commands: &Rc<RefCell<Vec<ClientFrame>>>| -> Vec<(String, Option<bool>)> {
            commands
                .borrow()
                .iter()
                .filter_map(|frame| match frame {
                    ClientFrame::Rpc {
                        machine,
                        method,
                        params,
                        ..
                    } if method == "workspace.create" => Some((
                        machine.clone().unwrap_or_else(|| "local".into()),
                        params
                            .as_ref()
                            .and_then(|p| p.get("focus"))
                            .and_then(|v| v.as_bool()),
                    )),
                    _ => None,
                })
                .collect()
        };

        let bounds = context
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some("New workspace"))
                    .then(|| node.bounds())
                    .flatten()
            })
            .expect("sidebar header New workspace button");
        let point = (
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.pressed = true;
            input.down = true;
        });
        context.frame(&mut offscreen, &mut app);
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.released = true;
            input.down = false;
        });
        context.frame(&mut offscreen, &mut app);

        // The machine is still connecting: `machine_connect` went out,
        // `workspace.create` must NOT — the hub would refuse it
        // (`machine_unavailable`/`machine_connecting`) and the create
        // would be lost (the #1604 bug).
        for _ in 0..3 {
            app.bridge.poll();
            context.frame(&mut offscreen, &mut app);
        }
        {
            let frames = commands.borrow();
            let connects: Vec<&str> = frames
                .iter()
                .filter_map(|frame| match frame {
                    ClientFrame::MachineConnect { machine, .. } => Some(machine.as_str()),
                    _ => None,
                })
                .collect();
            assert!(
                connects.contains(&"local"),
                "create must ensure the machine session first: {connects:?}"
            );
        }
        assert!(
            creates(&commands).is_empty(),
            "workspace.create must wait for the session, not fire into a connecting machine"
        );
        assert!(!app.bridge.has_session("local"));

        // Session lands → the deferred create flushes on the next poll.
        {
            let (lock, cv) = &*gate;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            app.bridge.poll();
            context.frame(&mut offscreen, &mut app);
            if !creates(&commands).is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "deferred workspace.create never flushed: {:?}",
                app.bridge.machine_errors
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        let flushed = creates(&commands);
        assert_eq!(flushed.len(), 1, "one workspace.create per click");
        assert_eq!(flushed[0].0, "local");
        assert_eq!(
            flushed[0].1,
            Some(true),
            "canonical newWorkspace passes focus: true"
        );
        assert_eq!(
            app.router.current_hash(),
            ShellRoute::Workspace { machine: Some("local".into()), workspace_id: None }.hash(),
            "create stays scoped to the selected machine"
        );
    }

    /// The focused pane's ⋯ trigger is mounted without hover and toggles
    /// the actions menu open → closed → open through real clicks.
    #[test]
    fn pane_overflow_trigger_toggles_the_actions_menu() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true, "label": "alpha" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1", "focused": true }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true, "label": "left" },
                { "pane_id": "p2", "tab_id": "t1", "workspace_id": "w1", "label": "right" }
            ],
            "layouts": [{
                "workspace_id": "w1",
                "tab_id": "t1",
                "focused_pane_id": "p1",
                "panes": [
                    { "pane_id": "p1", "focused": true,
                      "rect": { "x": 0.0, "y": 0.0, "width": 0.5, "height": 1.0 } },
                    { "pane_id": "p2",
                      "rect": { "x": 0.5, "y": 0.0, "width": 0.5, "height": 1.0 } }
                ]
            }]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
        context.frame(&mut offscreen, &mut app);
        context.frame(&mut offscreen, &mut app);

        let menu_open = |context: &cpui::Context| {
            context.accessibility().nodes.iter().any(|(_, node)| {
                node.role() == Role::Menu && node.label() == Some("Pane actions")
            })
        };
        let trigger = || {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some("Pane actions"))
                    .then(|| node.bounds())
                    .flatten()
            })
        };
        // Always mounted on the focused pane — no hover required — and
        // only once (the unfocused pane keeps no trigger).
        let bounds = trigger().expect("⋯ trigger mounted on the focused pane");
        assert!(trigger().is_some());
        let count = context
            .accessibility()
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.role() == Role::Button && node.label() == Some("Pane actions")
            })
            .count();
        assert_eq!(count, 1, "only the focused pane carries the ⋯ trigger");
        // Click the top padding of the 20px button — the centered icon
        // glyph is a hit-blocking leaf (same convention as the header
        // icon buttons).
        let point = ((bounds.x0 + bounds.x1) / 2.0, bounds.y0 + 3.0);
        let click = |context: &mut cpui::Context,
                     offscreen: &mut cpui::Offscreen,
                     app: &mut FixtureApp| {
            let point = (point.0 as f32, point.1 as f32);
            context.inject_input(|input| {
                input.pointer = Some(point);
                input.pressed = true;
                input.down = true;
            });
            context.frame(offscreen, app);
            context.inject_input(|input| {
                input.pointer = Some(point);
                input.released = true;
                input.down = false;
            });
            context.frame(offscreen, app);
            context.frame(offscreen, app);
        };
        click(&mut context, &mut offscreen, &mut app);
        assert!(menu_open(&context), "first ⋯ click opens the actions menu");
        click(&mut context, &mut offscreen, &mut app);
        // Exit fade (issue #1586): the menu stays mounted until the
        // eased value settles — pump virtual frames past theme.motion.
        let now = std::cell::Cell::new(std::time::Instant::now());
        for _ in 0..12 {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(&mut offscreen, &mut app);
        }
        assert!(!menu_open(&context), "second ⋯ click toggles the menu closed");
        click(&mut context, &mut offscreen, &mut app);
        assert!(menu_open(&context), "third ⋯ click reopens the menu");
    }

    /// The ⋯ actions menu fades in over `theme.motion` on open
    /// (issue #1552): the panel must paint at partial opacity on early
    /// frames and reach full strength once the transition settles.
    /// Before the fade the first painted frame was already final —
    /// the same center pixel read identically at every step.
    #[test]
    fn pane_actions_menu_fades_in_on_open() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true, "label": "alpha" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1", "focused": true }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true, "label": "left" },
                { "pane_id": "p2", "tab_id": "t1", "workspace_id": "w1", "label": "right" }
            ],
            "layouts": [{
                "workspace_id": "w1",
                "tab_id": "t1",
                "focused_pane_id": "p1",
                "panes": [
                    { "pane_id": "p1", "focused": true,
                      "rect": { "x": 0.0, "y": 0.0, "width": 0.5, "height": 1.0 } },
                    { "pane_id": "p2",
                      "rect": { "x": 0.5, "y": 0.0, "width": 0.5, "height": 1.0 } }
                ]
            }]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };

        // Virtual frame time: real `Instant::now` deltas between pump
        // frames are ~0, which would freeze every transition under test.
        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                    offscreen: &mut cpui::Offscreen,
                    app: &mut FixtureApp| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        let bounds = || {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some("Pane actions"))
                    .then(|| node.bounds())
                    .flatten()
            })
        };
        let trigger = bounds().expect("⋯ trigger mounted on the focused pane");
        let point = (
            ((trigger.x0 + trigger.x1) / 2.0) as f32,
            (trigger.y0 + 3.0) as f32,
        );
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.pressed = true;
            input.down = true;
        });
        pump(&mut context, &mut offscreen, &mut app);
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.released = true;
            input.down = false;
        });
        // Four frames after the opening click — inside the ~0.12s
        // motion window at 16ms/frame.
        for _ in 0..4 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        fn menu_center(context: &cpui::Context) -> Option<(usize, usize)> {
            context
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == Role::Menu && node.label() == Some("Pane actions"))
                        .then(|| node.bounds())
                        .flatten()
                        .map(|b| {
                            (
                                ((b.x0 + b.x1) / 2.0) as usize,
                                ((b.y0 + b.y1) / 2.0) as usize,
                            )
                        })
                })
        }
        fn pixel(offscreen: &cpui::Offscreen, x: usize, y: usize) -> (u8, u8, u8, u8) {
            let snap = offscreen.snapshot();
            let [a, r, g, b] = snap.pixels[y * snap.width as usize + x].to_be_bytes();
            (a, r, g, b)
        }
        let (mx, my) = menu_center(&context).expect("menu open mid-fade");
        let early = pixel(&offscreen, mx, my);

        // ~0.24s more settles the 0.12s transition well past its end.
        for _ in 0..15 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        let (mx, my) = menu_center(&context).expect("menu still open after settle");
        let late = pixel(&offscreen, mx, my);
        assert_ne!(
            early, late,
            "menu panel must fade in: early={early:?} late={late:?}"
        );
    }

    /// The ⋯ actions menu fades out over `theme.motion` on dismiss
    /// (issue #1586) — the Web leg's `data-ending-style` exit. Before
    /// the closing retention the slot cleared on the dismiss frame and
    /// the popup vanished in one frame.
    #[test]
    fn pane_actions_menu_fades_out_on_close() {
        use cpui::accesskit::Role;
        use protocol_codec::ClientFrame;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true, "label": "alpha" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1", "focused": true }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true, "label": "left" },
                { "pane_id": "p2", "tab_id": "t1", "workspace_id": "w1", "label": "right" }
            ],
            "layouts": [{
                "workspace_id": "w1",
                "tab_id": "t1",
                "focused_pane_id": "p1",
                "panes": [
                    { "pane_id": "p1", "focused": true,
                      "rect": { "x": 0.0, "y": 0.0, "width": 0.5, "height": 1.0 } },
                    { "pane_id": "p2",
                      "rect": { "x": 0.5, "y": 0.0, "width": 0.5, "height": 1.0 } }
                ]
            }]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        let commands = bridge.record_client_frames();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                    offscreen: &mut cpui::Offscreen,
                    app: &mut FixtureApp| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        fn menu_center(context: &cpui::Context) -> Option<(usize, usize)> {
            context
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == Role::Menu && node.label() == Some("Pane actions"))
                        .then(|| node.bounds())
                        .flatten()
                        .map(|b| {
                            (
                                ((b.x0 + b.x1) / 2.0) as usize,
                                ((b.y0 + b.y1) / 2.0) as usize,
                            )
                        })
                })
        }
        fn pixel(offscreen: &cpui::Offscreen, x: usize, y: usize) -> (u8, u8, u8, u8) {
            let snap = offscreen.snapshot();
            let [a, r, g, b] = snap.pixels[y * snap.width as usize + x].to_be_bytes();
            (a, r, g, b)
        }
        let trigger = context
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some("Pane actions"))
                    .then(|| node.bounds())
                    .flatten()
            })
            .expect("⋯ trigger mounted on the focused pane");
        let point = (
            ((trigger.x0 + trigger.x1) / 2.0) as f32,
            (trigger.y0 + 3.0) as f32,
        );
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.pressed = true;
            input.down = true;
        });
        pump(&mut context, &mut offscreen, &mut app);
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.released = true;
            input.down = false;
        });
        for _ in 0..15 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        let (mx, my) = menu_center(&context).expect("menu open after settle");
        let settled = pixel(&offscreen, mx, my);

        // Outside press light-dismisses — the slot marks `closing` and
        // the popup must stay mounted through the exit fade.
        let outside = (60.0_f32, 740.0_f32);
        context.inject_input(|input| {
            input.pointer = Some(outside);
            input.pressed = true;
            input.down = true;
        });
        pump(&mut context, &mut offscreen, &mut app);
        context.inject_input(|input| {
            input.pointer = Some(outside);
            input.released = true;
            input.down = false;
        });
        pump(&mut context, &mut offscreen, &mut app);
        for _ in 0..3 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        let (mx, my) = menu_center(&context).expect("menu still mounted mid-exit-fade");
        let fading = pixel(&offscreen, mx, my);
        assert_ne!(
            settled, fading,
            "menu panel must fade out: settled={settled:?} fading={fading:?}"
        );

        // A click landing mid-fade must not dispatch (Web
        // `data-ending-style` pointer-events-none equivalent).
        let zoom_item = context
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == Role::MenuItem && node.label() == Some("Zoom"))
                    .then(|| node.bounds())
                    .flatten()
            })
            .expect("Zoom item still hit-testable mid-fade");
        let item_point = (
            ((zoom_item.x0 + zoom_item.x1) / 2.0) as f32,
            ((zoom_item.y0 + zoom_item.y1) / 2.0) as f32,
        );
        context.inject_input(|input| {
            input.pointer = Some(item_point);
            input.pressed = true;
            input.down = true;
        });
        pump(&mut context, &mut offscreen, &mut app);
        context.inject_input(|input| {
            input.pointer = Some(item_point);
            input.released = true;
            input.down = false;
        });
        for _ in 0..12 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        assert!(
            menu_center(&context).is_none(),
            "menu must unmount once the exit fade settles"
        );
        let zooms = commands.borrow().iter().filter(|frame| {
            matches!(frame, ClientFrame::Rpc { method, .. } if method == "pane.zoom")
        }).count();
        assert_eq!(zooms, 0, "mid-fade item click must not dispatch pane.zoom");
    }

    fn rename_input_value(context: &cpui::Context) -> String {
        let tree = context.accessibility();
        let (_, input) = tree.nodes.iter()
            .find(|(id, node)| *id == tree.focus && node.role() == Role::TextInput)
            .expect("rename input is focused");
        input.value().unwrap_or_default().to_owned()
    }

    #[test]
    fn rename_dialog_preserves_blank_draft_and_submits_each_kind_once() {
        use protocol_codec::ClientFrame;

        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), SessionSnapshot::default());
        let frames = bridge.record_client_frames();
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut theme = crate::story_app::cpui_theme(true);
        theme.motion = 0.0;
        let mut context = cpui::Context::new(theme);
        let mut app = FixtureApp {
            shell: ShellView::new_for_test(),
            bridge,
            router: Router::new_default(),
            terminal: TerminalHost::new(fonts),
        };
        let renames = || {
            frames.borrow().iter().filter_map(|frame| match frame {
                ClientFrame::Rpc { method, machine, params, .. } if method.ends_with(".rename") => {
                    Some((method.clone(), machine.clone(), params.clone()))
                }
                _ => None,
            }).collect::<Vec<_>>()
        };
        let mut expected = Vec::new();
        context.frame(&mut target, &mut app);
        for (kind, id) in [("workspace", "w1"), ("tab", "t1"), ("pane", "p1")] {
            for replacement in ["", "   ", "  更新  "] {
                *app.bridge.rename.borrow_mut() = Some(RenameTarget {
                    kind,
                    id: id.into(),
                    label: "元の名前 🐈".into(),
                    machine: "local".into(),
                    return_focus: None,
                });
                context.frame(&mut target, &mut app);
                let input = context.accessibility().nodes.into_iter()
                    .find_map(|(id, node)| {
                        (node.role() == Role::TextInput && node.value() == Some("元の名前 🐈"))
                            .then_some(id)
                    })
                    .expect("rename input");
                tab_to(&mut context, &mut target, &mut app, input);
                assert_eq!(rename_input_value(&context), "元の名前 🐈");
                if replacement.is_empty() {
                    context.inject_input(|input| input.keys.push(Key::Backspace));
                } else {
                    context.inject_input(|input| input.text.push_str(replacement));
                }
                for _ in 0..3 {
                    context.frame(&mut target, &mut app);
                    assert_eq!(rename_input_value(&context), replacement, "{kind} draft");
                }
                assert_eq!(renames(), expected);
                context.inject_input(|input| input.keys.push(Key::Enter));
                context.frame(&mut target, &mut app);
                context.frame(&mut target, &mut app);
                assert!(app.bridge.rename.borrow().is_none());
                if !replacement.trim().is_empty() {
                    let id_key = format!("{kind}_id");
                    let params = json!({ id_key: id, "label": replacement.trim() });
                    expected.push((
                        format!("{kind}.rename"),
                        Some("local".into()),
                        params.as_object().cloned(),
                    ));
                }
                assert_eq!(renames(), expected);
            }
        }
    }

    /// Modal dialogs mount only while open, so their appear transition
    /// rides `Ui::fade` (issue #1555): scrim alpha and panel opacity
    /// start near 0 and settle at 1. Pixel-sample the dialog center a
    /// few frames after `bridge.rename` opens it versus after the
    /// motion window — they must differ (FAIL on the pre-fade build,
    /// where both are the settled popover pixel).
    #[test]
    fn rename_dialog_fades_in_on_open() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true, "label": "alpha" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1", "focused": true }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true, "label": "left" }
            ],
            "layouts": [{
                "workspace_id": "w1",
                "tab_id": "t1",
                "focused_pane_id": "p1",
                "panes": [
                    { "pane_id": "p1", "focused": true,
                      "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 } }
                ]
            }]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                    offscreen: &mut cpui::Offscreen,
                    app: &mut FixtureApp| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        *app.bridge.rename.borrow_mut() = Some(RenameTarget {
            kind: "workspace",
            id: "w1".to_string(),
            label: "alpha".to_string(),
            machine: "local".to_string(),
            return_focus: None,
        });
        // Four frames after the open — inside the motion window.
        for _ in 0..4 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        fn dialog_center(context: &cpui::Context) -> Option<(usize, usize)> {
            context
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == Role::Dialog && node.label() == Some("Rename workspace"))
                        .then(|| node.bounds())
                        .flatten()
                        .map(|b| {
                            (
                                ((b.x0 + b.x1) / 2.0) as usize,
                                ((b.y0 + b.y1) / 2.0) as usize,
                            )
                        })
                })
        }
        fn pixel(offscreen: &cpui::Offscreen, x: usize, y: usize) -> (u8, u8, u8, u8) {
            let snap = offscreen.snapshot();
            let [a, r, g, b] = snap.pixels[y * snap.width as usize + x].to_be_bytes();
            (a, r, g, b)
        }
        let (dx, dy) = dialog_center(&context).expect("rename dialog open mid-fade");
        let early = pixel(&offscreen, dx, dy);

        for _ in 0..15 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        let (dx, dy) = dialog_center(&context).expect("rename dialog still open after settle");
        let late = pixel(&offscreen, dx, dy);
        assert_ne!(
            early, late,
            "rename dialog must fade in: early={early:?} late={late:?}"
        );
    }

    /// Thumb-press + hold must arm `ScrollDrag` once. Two defects lived
    /// here (issue #1546): the arm/hover read the *overlay container's*
    /// response, but the inner canvas is the topmost widget under the
    /// pointer so the container's `hovered`/`pressed` were always false
    /// — the strip never responded at all; and `pressed()` is
    /// level-held (`ctx.active`), so gating the arm on it alone rebuilt
    /// the drag every frame — resetting `grab` and the 33ms /
    /// `last_offset` throttle, emitting `pane.scroll` at frame rate.
    /// The isolated hub has no session, so each attempted `pane.scroll`
    /// returns an `rpc_result` refusal on the wire log — one entry per
    /// send.
    #[test]
    fn pane_scrollbar_drag_arms_once_and_throttles_scroll_sends() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true, "label": "alpha" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1", "focused": true }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true }
            ],
            "layouts": [{
                "workspace_id": "w1",
                "tab_id": "t1",
                "focused_pane_id": "p1",
                "panes": [
                    { "pane_id": "p1", "focused": true,
                      "rect": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 } }
                ]
            }]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        // Mid-scrollback seed puts the thumb mid-track with travel room.
        bridge.note_pane_scroll_for_test("local", "p1", 100, 200, 50);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };
        // Pump until the mount's cell grid is measured — scrollbar
        // `viewport_rows` reads it, and thumb geometry needs rows > 0.
        let pane_key = TerminalHost::pane_key("local", "p1");
        for _ in 0..60 {
            context.frame(&mut offscreen, &mut app);
            if app
                .terminal
                .scrollbar_metrics(&pane_key)
                .is_some_and(|m| m.viewport_rows > 0.0)
            {
                break;
            }
        }
        context.frame(&mut offscreen, &mut app);

        let strip = || {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::ScrollBar && node.label() == Some("Scroll pane p1"))
                    .then(|| node.bounds())
                    .flatten()
            })
        };
        let bounds = strip().expect("pane scrollbar strip");
        let metrics = app
            .terminal
            .scrollbar_metrics(&pane_key)
            .expect("scrollbar metrics on the mounted pane");
        let (thumb_top, thumb_len) = metrics.thumb().expect("scrollable thumb");
        let press = (
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            (bounds.y0 + (thumb_top + thumb_len / 2.0) * (bounds.y1 - bounds.y0)) as f32,
        );

        // Press edge arms the drag; held frames drag the thumb upward
        // (toward older scrollback) in 10 steps. `input.time` is frozen
        // so the 33ms send throttle is deterministic — every frame
        // shares one instant, so only the first eligible frame may send.
        let frozen = std::time::Instant::now();
        context.inject_input(|input| {
            input.pointer = Some(press);
            input.pressed = true;
            input.down = true;
            input.time = Some(frozen);
        });
        context.frame(&mut offscreen, &mut app);
        for k in 1..=10 {
            context.inject_input(|input| {
                input.pointer = Some((press.0, press.1 - k as f32 * 4.0));
                input.down = true;
                input.time = Some(frozen);
            });
            context.frame(&mut offscreen, &mut app);
        }
        context.inject_input(|input| {
            input.pointer = Some((press.0, press.1 - 40.0));
            input.released = true;
            input.down = false;
            input.time = Some(frozen);
        });
        context.frame(&mut offscreen, &mut app);
        context.frame(&mut offscreen, &mut app);

        let scroll_sends = app
            .bridge
            .wire_log()
            .unwrap_or_default()
            .iter()
            .filter(|v| {
                v.get("id")
                    .and_then(|id| id.as_str())
                    .is_some_and(|id| id.starts_with("ui-scroll-"))
            })
            .count();
        assert_eq!(
            scroll_sends, 1,
            "frozen-time drag must send exactly one pane.scroll \
             (re-arming every frame would send once per held frame)"
        );
    }

    /// Agents dock shelf disclosure animates through `ui.animate`
    /// (issue #1549): collapsing a shelf must shrink its row list over
    /// several frames. Before the animation the toggle dropped the
    /// rows on the first frame — the list node simply vanished.
    #[test]
    fn agents_dock_shelf_collapse_animates_rows_height() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "label": "alpha" }],
            "agents": [{
                "workspace_id": "w1", "pane_id": "p1", "agent": "claude",
                "name": "Review the layout", "agent_status": "blocked"
            }]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        // `motion = 0` would collapse the transition under test — the
        // theme's real 0.12s motion is the point of the fixture.
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                        offscreen: &mut cpui::Offscreen,
                        app: &mut FixtureApp| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| input.time = Some(now.get()));
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        let list_height = |context: &cpui::Context| {
            context
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == Role::List && node.label() == Some("Attention agents"))
                        .then(|| node.bounds())
                        .flatten()
                        .map(|b| b.y1 - b.y0)
                })
        };
        let header = || {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button
                    && node.label().is_some_and(|l| l.starts_with("Attention,")))
                .then(|| node.bounds())
                .flatten()
            })
        };

        let full = list_height(&context).expect("expanded shelf renders its row list");
        assert!(full > 0.0);

        // Click the shelf header — the real disclosure path.
        let bounds = header().expect("Attention shelf header");
        let point = (
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.pressed = true;
            input.down = true;
        });
        pump(&mut context, &mut offscreen, &mut app);
        context.inject_input(|input| {
            input.pointer = Some(point);
            input.released = true;
            input.down = false;
        });
        pump(&mut context, &mut offscreen, &mut app);
        pump(&mut context, &mut offscreen, &mut app);

        // Mid-transition the row list still exists at a fraction of its
        // expanded height — an instant collapse would already be gone.
        let mid = list_height(&context)
            .expect("collapsing shelf keeps rendering rows mid-transition");
        assert!(
            mid > 0.0 && mid < full,
            "collapse must interpolate: full={full}, mid={mid}"
        );

        // ~0.12s of motion at 16ms/frame settles inside 15 frames; the
        // collapsed shelf then renders header-only — no list node.
        for _ in 0..15 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        assert!(
            list_height(&context).is_none(),
            "settled collapsed shelf renders no row list"
        );
    }

    /// Sidebar collapse/expand eases the column width through
    /// `ui.animate` (issue #1558): toggling must pass through
    /// intermediate widths over several frames. Before the animation
    /// the column unmounted on the toggle frame — the list node was
    /// simply gone.
    #[test]
    fn sidebar_toggle_animates_column_width() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "label": "alpha" }],
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp {
            shell,
            bridge,
            router,
            terminal: TerminalHost::new(fonts),
        };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump =
            |context: &mut cpui::Context, offscreen: &mut cpui::Offscreen, app: &mut FixtureApp| {
                now.set(now.get() + std::time::Duration::from_millis(16));
                context.inject_input(|input| input.time = Some(now.get()));
                context.frame(offscreen, app);
            };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        // The "Workspaces" list fills the sidebar column, so its bounds
        // width tracks `sidebar_shown`.
        let list_width = |context: &cpui::Context| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::List && node.label() == Some("Workspaces"))
                    .then(|| node.bounds())
                    .flatten()
                    .map(|b| b.x1 - b.x0)
            })
        };

        let full = list_width(&context).expect("open sidebar renders the Workspaces list");
        assert!(full > 0.0);

        app.shell.toggle_sidebar();
        let mut saw_intermediate = false;
        for _ in 0..12 {
            pump(&mut context, &mut offscreen, &mut app);
            if let Some(w) = list_width(&context) {
                assert!(
                    w <= full + 1.0,
                    "collapse must not grow the column: full={full}, w={w}"
                );
                if w > 1.0 && w < full - 1.0 {
                    saw_intermediate = true;
                }
            }
        }
        assert!(
            saw_intermediate,
            "collapse must interpolate through intermediate widths, full={full}"
        );
        for _ in 0..15 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        assert!(
            list_width(&context).is_none(),
            "settled closed sidebar unmounts the Workspaces list"
        );
    }

    /// Docked right-panel open/close eases the column width through
    /// `ui.animate` (issue #1561): closing must pass through
    /// intermediate widths over several frames. Before the animation
    /// the panel unmounted on the toggle frame — the tab chip was
    /// simply gone.
    #[test]
    fn docked_panel_close_animates_column_width() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "label": "alpha" }],
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp {
            shell,
            bridge,
            router,
            terminal: TerminalHost::new(fonts),
        };

        // Open the panel through the real surface-drain path — the
        // same one menu items and the palette take.
        *app.bridge.open_surface.borrow_mut() =
            Some(crate::right_panel::RightPanelSurface::Machines {
                id: "machines".into(),
            });

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump =
            |context: &mut cpui::Context, offscreen: &mut cpui::Offscreen, app: &mut FixtureApp| {
                now.set(now.get() + std::time::Duration::from_millis(16));
                context.inject_input(|input| input.time = Some(now.get()));
                context.frame(offscreen, app);
            };
        for _ in 0..10 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        // The first tab chip sits at the panel's left edge, so its
        // bounds.x0 tracks `win_w - panel_w * open_t`.
        let chip_left = |context: &cpui::Context| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::ListItem && node.label() == Some("Machines"))
                    .then(|| node.bounds())
                    .flatten()
                    .map(|b| b.x0)
            })
        };

        let open_left = chip_left(&context).expect("open panel renders the Machines chip");

        let scope = scope_key("local", "w1");
        app.shell.panel.store.set_panel_open(&scope, false);
        let mut saw_intermediate = false;
        for _ in 0..12 {
            pump(&mut context, &mut offscreen, &mut app);
            if let Some(x0) = chip_left(&context) {
                if x0 > open_left + 1.0 && x0 < 1200.0 - 1.0 {
                    saw_intermediate = true;
                }
            }
        }
        assert!(
            saw_intermediate,
            "collapse must interpolate the panel's left edge, open_left={open_left}"
        );
        for _ in 0..15 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        assert!(
            chip_left(&context).is_none(),
            "settled closed panel unmounts the Machines chip"
        );
    }

    /// Fullscreen sidebar-header reveal eases the `TOPBAR_H` body
    /// offset through `ui.animate` (issue #1567): hovering the top
    /// strip must pass the search field through intermediate y
    /// positions instead of snapping. Before the animation the header
    /// mounted/unmounted on the hover frame. The reveal itself is
    /// macOS/Windows-only (`sidebar_header_visible`), so the test is
    /// gated to those targets — on Linux fullscreen keeps the header.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn fullscreen_header_reveal_animates_body_offset() {
        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "label": "alpha" }],
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp {
            shell,
            bridge,
            router,
            terminal: TerminalHost::new(fonts),
        };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump =
            |context: &mut cpui::Context, offscreen: &mut cpui::Offscreen, app: &mut FixtureApp| {
                now.set(now.get() + std::time::Duration::from_millis(16));
                context.inject_input(|input| input.time = Some(now.get()));
                context.frame(offscreen, app);
            };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }

        let search_top = |context: &cpui::Context| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.placeholder() == Some("Search"))
                    .then(|| node.bounds())
                    .flatten()
                    .map(|b| b.y0)
            })
        };
        let windowed_top = search_top(&context).expect("windowed search field");

        context.set_window_fullscreen(true);
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app);
        }
        let hidden_top = search_top(&context).expect("fullscreen search field");
        assert!(
            (windowed_top - hidden_top - f64::from(crate::window_state::PRODUCT_TOPBAR_HEIGHT))
                .abs()
                < 1.0,
            "hidden header must lift the search field by TOPBAR_H: {windowed_top} -> {hidden_top}"
        );

        let pump_hover =
            |context: &mut cpui::Context, offscreen: &mut cpui::Offscreen, app: &mut FixtureApp| {
                now.set(now.get() + std::time::Duration::from_millis(16));
                context.inject_input(|input| {
                    input.time = Some(now.get());
                    input.pointer = Some((20.0, 24.0));
                });
                context.frame(offscreen, app);
            };
        let mut saw_intermediate = false;
        for _ in 0..12 {
            pump_hover(&mut context, &mut offscreen, &mut app);
            if let Some(y) = search_top(&context) {
                if y > hidden_top + 1.0 && y < windowed_top - 1.0 {
                    saw_intermediate = true;
                }
            }
        }
        assert!(
            saw_intermediate,
            "reveal must interpolate the search field's y, hidden={hidden_top} shown={windowed_top}"
        );
        for _ in 0..15 {
            pump_hover(&mut context, &mut offscreen, &mut app);
        }
        let settled = search_top(&context).expect("revealed search field");
        assert!(
            (settled - windowed_top).abs() < 1.0,
            "settled reveal restores the windowed offset: {settled} vs {windowed_top}"
        );
    }

    fn overflowing_tabs_fixture(dark: bool) -> (cpui::Context, cpui::Offscreen, FixtureApp) {
        let tabs: Vec<_> = (0..9)
            .map(|n| json!({
                "workspace_id": "w1", "tab_id": format!("t{n}"), "label": format!("Workspace tab {n}")
            }))
            .collect();
        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "label": "alpha", "active_tab_id": "t8" }],
            "tabs": tabs,
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.machines[0].status = Some("offline".into());
        bridge.snapshots.insert("local".into(), snapshot);
        let mut shell = ShellView::new_for_test();
        let scope = scope_key("local", "w1");
        for surface in [
            RightPanelSurface::Projects { id: "projects".into() },
            RightPanelSurface::Scripts { id: "scripts".into() },
            RightPanelSurface::Worktrees { id: "worktrees".into() },
            RightPanelSurface::Artifacts { id: "artifacts".into() },
            RightPanelSurface::Handoffs { id: "handoffs".into() },
            RightPanelSurface::Textgen { id: "textgen".into() },
        ] {
            shell.panel.store.open_surface(&scope, surface);
        }
        let fonts = crate::tokens::product_fonts();
        (
            cpui::Context::new(crate::story_app::cpui_theme(dark)),
            cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap(),
            FixtureApp {
                shell,
                bridge,
                router: Router::new_default(),
                terminal: TerminalHost::new(fonts),
            },
        )
    }

    fn tab_bounds(context: &cpui::Context, role: Role, label: &str) -> Option<cpui::Rect> {
        context.accessibility().nodes.iter().find_map(|(_, node)| {
            (node.role() == role && node.label() == Some(label))
                .then(|| node.bounds())
                .flatten()
                .map(|b| cpui::Rect::new(b.x0 as f32, b.y0 as f32, b.width() as f32, b.height() as f32))
        })
    }

    #[test]
    fn tab_overflow_fixture_capture() {
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            let (mut context, mut target, mut app) = overflowing_tabs_fixture(dark);
            let start = Instant::now();
            for frame in 0..24 {
                context.inject_input(|input| input.time = Some(start + Duration::from_millis(frame * 16)));
                context.frame(&mut target, &mut app);
            }
            let mut geometry = String::new();
            for (role, label) in [
                (Role::List, "Workspace tabs"),
                (Role::ListItem, "Workspace tab 8"),
                (Role::Button, "New tab"),
                (Role::List, "Panel tabs"),
                (Role::ListItem, "Text Generation"),
                (Role::Button, "Close Text Generation"),
                (Role::Button, "Add surface"),
                (Role::Button, "Hide panel"),
            ] {
                let bounds = tab_bounds(&context, role, label);
                geometry.push_str(&format!("{role:?} {label}: {bounds:?}\n"));
            }
            assert!(tab_bounds(&context, Role::Button, "Add surface").is_some());
            if let Some(dir) = std::env::var_os("HOXAY_TAB_EVIDENCE_DIR") {
                let dir = std::path::Path::new(&dir);
                let snapshot = target.snapshot();
                let image = image::RgbaImage::from_fn(snapshot.width, snapshot.height, |x, y| {
                    let [a, r, g, b] = snapshot.pixels[(y * snapshot.width + x) as usize].to_be_bytes();
                    image::Rgba([r, g, b, a])
                });
                image.save(dir.join(format!("{theme}.png"))).unwrap();
                std::fs::write(dir.join(format!("{theme}-rects.txt")), geometry).unwrap();
            }
        }
    }

    struct TabFixture {
        context: cpui::Context,
        target: cpui::Offscreen,
        app: FixtureApp,
        now: Instant,
    }

    impl TabFixture {
        fn new() -> Self {
            let (context, target, app) = overflowing_tabs_fixture(true);
            Self { context, target, app, now: Instant::now() }
        }

        fn frame(&mut self, input: impl FnOnce(&mut cpui::Input)) {
            self.now += Duration::from_millis(16);
            self.context.inject_input(|i| {
                i.time = Some(self.now);
                input(i);
            });
            self.context.frame(&mut self.target, &mut self.app);
        }

        fn settle(&mut self) {
            for _ in 0..18 {
                self.frame(|_| {});
            }
        }

        fn bounds(&self, role: Role, label: &str) -> cpui::Rect {
            tab_bounds(&self.context, role, label)
                .unwrap_or_else(|| panic!("missing {role:?} {label}"))
        }

        fn assert_revealed(&self, strip: &str, role: Role, label: &str) {
            let viewport = self.bounds(Role::List, strip);
            let chip = self.bounds(role, label);
            assert!(
                chip.w > 0.0 && chip.x >= viewport.x - 1.0
                    && chip.x + chip.w <= viewport.x + viewport.w + 1.0,
                "{label}: {chip:?} not inside {strip}: {viewport:?}",
            );
        }

        fn click(&mut self, label: &str) {
            let r = self.bounds(Role::Button, label);
            let point = Some((r.x + r.w / 2.0, r.y + r.h / 2.0));
            self.frame(|i| { i.pointer = point; i.pressed = true; i.down = true; });
            self.frame(|i| { i.pointer = point; i.released = true; i.down = false; });
            self.frame(|i| i.pointer = None);
            self.settle();
        }

        fn focus_button(&mut self, label: &str) {
            use cpui::accesskit::{Action, ActionRequest, TreeId};
            let id = self.context.accessibility().nodes.iter().find_map(|(id, node)| {
                (node.role() == Role::Button && node.label() == Some(label)).then_some(*id)
            }).unwrap_or_else(|| panic!("missing button {label}"));
            assert!(self.context.accessibility_action(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: id,
                data: None,
            }));
            self.frame(|_| {});
            assert_eq!(self.context.accessibility().focus, id);
        }

        fn assert_left_overflow(&self, strip: &str, chip: &str) {
            let viewport = self.bounds(Role::List, strip);
            let first = self.bounds(Role::ListItem, chip);
            assert!(first.x < viewport.x - 1.0, "{first:?} does not overflow {viewport:?}");
        }

        fn select_tab(&mut self, id: &str) {
            self.snapshot().workspaces.as_mut().unwrap()[0].active_tab_id = Some(id.into());
        }

        fn snapshot(&mut self) -> &mut SessionSnapshot {
            self.app.bridge.snapshots.get_mut("local").unwrap()
        }
    }

    fn dialog_evidence(rig: &TabFixture, name: &str) {
        if let Some(dir) = std::env::var_os("HOXAY_DIALOG_EVIDENCE_DIR") {
            let frame = rig.target.snapshot();
            image::RgbaImage::from_fn(frame.width, frame.height, |x, y| {
                let [a, r, g, b] = frame.pixels[(y * frame.width + x) as usize].to_be_bytes();
                image::Rgba([r, g, b, a])
            })
            .save(std::path::Path::new(&dir).join(format!("{name}.png")))
            .unwrap();
        }
    }

    fn dialog_tab(rig: &mut TabFixture, backwards: bool) {
        rig.frame(|input| {
            input.shift = backwards;
            input.keys.push(Key::Tab);
        });
        rig.frame(|input| input.shift = false);
    }

    fn assert_dialog_focus(rig: &TabFixture, role: Role, label: Option<&str>) {
        let tree = rig.context.accessibility();
        let node = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap().1.clone();
        assert_eq!((node.role(), node.label()), (role, label));
    }

    #[test]
    fn rename_modal_traps_focus_and_keyboard_cancel_does_not_submit() {
        let mut rig = TabFixture::new();
        rig.settle();
        rig.focus_button("Hide panel");
        let trigger = rig.context.accessibility().focus;
        let frames = rig.app.bridge.record_client_frames();
        let open = |rig: &mut TabFixture, label: &str| {
            *rig.app.bridge.rename.borrow_mut() = Some(RenameTarget {
                kind: "workspace",
                id: "w1".into(),
                machine: "local".into(),
                label: label.into(),
                return_focus: None,
            });
            rig.settle();
            assert_dialog_focus(rig, Role::TextInput, None);
        };
        let renames = || {
            frames.borrow().iter().filter(|frame| matches!(
                frame, protocol_codec::ClientFrame::Rpc { method, .. } if method == "workspace.rename"
            )).count()
        };
        open(&mut rig, "alpha");
        dialog_evidence(&rig, "rename-focus");
        dialog_tab(&mut rig, false);
        assert_dialog_focus(&rig, Role::Button, Some("Cancel"));
        dialog_tab(&mut rig, false);
        assert_dialog_focus(&rig, Role::Button, Some("Save"));
        dialog_tab(&mut rig, false);
        assert_dialog_focus(&rig, Role::TextInput, None);
        dialog_tab(&mut rig, true);
        assert_dialog_focus(&rig, Role::Button, Some("Save"));
        dialog_tab(&mut rig, true);
        assert_dialog_focus(&rig, Role::Button, Some("Cancel"));
        rig.frame(|input| input.keys.push(Key::Enter));
        rig.settle();
        assert!(rig.app.bridge.rename.borrow().is_none());
        assert_eq!(renames(), 0);
        assert_eq!(rig.context.accessibility().focus, trigger);

        open(&mut rig, "alpha");
        rig.frame(|input| input.keys.push(Key::Backspace));
        dialog_tab(&mut rig, true);
        assert_dialog_focus(&rig, Role::Button, Some("Cancel"));
        rig.frame(|input| input.keys.push(Key::Escape));
        rig.settle();
        assert!(rig.app.bridge.rename.borrow().is_none());
        assert_eq!(rig.context.accessibility().focus, trigger);
        assert_eq!(renames(), 0);

        open(&mut rig, "beta");
        dialog_tab(&mut rig, true);
        assert_dialog_focus(&rig, Role::Button, Some("Save"));
        rig.frame(|input| input.keys.push(Key::Enter));
        rig.settle();
        assert!(rig.app.bridge.rename.borrow().is_none());
        assert_eq!(rig.context.accessibility().focus, trigger);
        assert_eq!(renames(), 1);
    }

    #[test]
    fn pane_message_modal_traps_focus_and_restores_it_on_confirmation() {
        let mut rig = TabFixture::new();
        rig.settle();
        rig.focus_button("Hide panel");
        let trigger = rig.context.accessibility().focus;
        let bridge = &mut rig.app.bridge;
        bridge.machines[0].status = Some("online".into());
        let frames = bridge.record_client_frames();
        let open = |rig: &mut TabFixture| {
            PaneMessage::open(&rig.app.bridge.message, "p1".into(), Some("agent".into()), "local".into());
            rig.settle();
            assert_dialog_focus(rig, Role::MultilineTextInput, None);
        };
        open(&mut rig);
        dialog_evidence(&rig, "pane-message-focus");
        dialog_tab(&mut rig, true);
        assert_dialog_focus(&rig, Role::Button, Some("Cancel"));
        dialog_tab(&mut rig, false);
        assert_dialog_focus(&rig, Role::MultilineTextInput, None);
        rig.frame(|input| input.text.push_str("test message"));
        dialog_tab(&mut rig, false);
        assert_dialog_focus(&rig, Role::Button, Some("Cancel"));
        pane_message_chord(&mut rig);
        assert!(pane_message_requests(&frames.borrow()).is_empty());
        rig.frame(|input| input.keys.push(Key::Enter));
        rig.settle();
        assert!(rig.app.bridge.message.borrow().is_none());
        assert_eq!(rig.context.accessibility().focus, trigger);

        open(&mut rig);
        rig.frame(|input| input.text.push_str("confirmed message"));
        dialog_tab(&mut rig, true);
        assert_dialog_focus(&rig, Role::Button, Some("Send prompt"));
        rig.frame(|input| input.keys.push(Key::Enter));
        rig.settle();
        let sent = pane_message_requests(&frames.borrow());
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1, "agent.prompt");
        assert_eq!(sent[0].2, json!({"target": "p1", "text": "confirmed message"}));
        pane_message_result(&mut rig, &sent[0].0, true);
        assert!(rig.app.bridge.message.borrow().is_none());
        assert_eq!(rig.context.accessibility().focus, trigger);
        rig.frame(|input| input.keys.push(Key::Enter));
        rig.settle();
        assert!(tab_bounds(&rig.context, Role::Button, "Hide panel").is_none());
        assert_eq!(pane_message_requests(&frames.borrow()), sent);
    }

    #[test]
    fn rename_and_pane_message_scrims_dismiss_without_clicking_through() {
        let mut rig = TabFixture::new();
        rig.settle();
        let hide = rig.bounds(Role::Button, "Hide panel");
        let point = Some((hide.x + hide.w / 2.0, hide.y + hide.h / 2.0));
        let frames = rig.app.bridge.record_client_frames();
        for rename in [true, false] {
            if rename {
                *rig.app.bridge.rename.borrow_mut() = Some(RenameTarget {
                    kind: "workspace",
                    id: "w1".into(),
                    machine: "local".into(),
                    label: "alpha".into(),
                    return_focus: None,
                });
            } else {
                PaneMessage::open(&rig.app.bridge.message, "p1".into(), None, "local".into());
            }
            rig.settle();
            rig.frame(|input| { input.pointer = point; input.pressed = true; input.down = true; });
            rig.frame(|input| { input.pointer = point; input.released = true; input.down = false; });
            rig.frame(|input| input.pointer = None);
            rig.settle();
            assert!(rig.app.bridge.rename.borrow().is_none());
            assert!(rig.app.bridge.message.borrow().is_none());
            assert!(tab_bounds(&rig.context, Role::Button, "Hide panel").is_some());
            assert!(!frames.borrow().iter().any(|frame| matches!(frame, protocol_codec::ClientFrame::Rpc { .. })));
        }
    }

    fn pane_message_fixture(
        agent: Option<&str>,
        text: &str,
    ) -> (TabFixture, std::rc::Rc<std::cell::RefCell<Vec<protocol_codec::ClientFrame>>>) {
        let mut rig = TabFixture::new();
        let bridge = &mut rig.app.bridge;
        bridge.machines[0].status = Some("online".into());
        let frames = bridge.record_client_frames();
        PaneMessage::open(&bridge.message, "p1".into(), agent.map(str::to_owned), "local".into());
        bridge.message.borrow_mut().as_mut().unwrap().text = text.into();
        rig.settle();
        (rig, frames)
    }

    fn pane_message_requests(frames: &[protocol_codec::ClientFrame]) -> Vec<(String, String, serde_json::Value)> {
        use protocol_codec::ClientFrame;
        frames.iter().filter_map(|frame| match frame {
            ClientFrame::Rpc { id, machine, method, params, .. }
                if matches!(method.as_str(), "pane.send_text" | "pane.send_keys" | "agent.prompt") =>
            {
                assert_eq!(machine.as_deref(), Some("local"));
                Some((id.clone(), method.clone(), json!(params)))
            }
            _ => None,
        }).collect()
    }

    fn pane_message_chord(rig: &mut TabFixture) {
        rig.frame(|input| {
            input.ctrl = true;
            input.keys.push(Key::Enter);
        });
        rig.frame(|input| input.ctrl = false);
    }

    fn pane_message_result(rig: &mut TabFixture, id: &str, ok: bool) {
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "id": id, "machine": "local", "ok": ok,
        }));
        rig.settle();
    }

    #[test]
    fn pane_message_waits_for_text_ack_before_sending_enter() {
        let (mut rig, frames) = pane_message_fixture(None, "first line\nsecond line");
        let requests = || pane_message_requests(&frames.borrow());
        rig.click("Send");
        let sent = requests();
        assert_eq!(
            sent.iter().map(|(_, method, _)| method.as_str()).collect::<Vec<_>>(),
            ["pane.send_text"],
            "Enter must wait for an acknowledgment of the text",
        );
        assert_eq!(sent[0].2, json!({ "pane_id": "p1", "text": "first line\nsecond line" }));
        assert!(rig.app.bridge.message.borrow().is_some());
        pane_message_chord(&mut rig);
        for frame in [
            json!({"type":"rpc_result", "id":sent[0].0, "machine":"remote", "ok":true}),
            json!({"type":"rpc_result", "id":sent[0].0, "ok":true}),
            json!({"type":"rpc_result", "id":"pane-message-old", "machine":"local", "ok":true}),
        ] {
            rig.app.bridge.inject_server_frame_for_test(frame);
        }
        assert_eq!(requests(), sent);
        pane_message_result(&mut rig, &sent[0].0, true);
        let sent = requests();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].1, "pane.send_keys");
        assert_eq!(sent[1].2, json!({ "pane_id": "p1", "keys": ["enter"] }));
        assert!(rig.app.bridge.message.borrow().is_some());
        pane_message_result(&mut rig, &sent[0].0, true);
        assert!(rig.app.bridge.message.borrow().is_some());
        pane_message_result(&mut rig, &sent[1].0, true);
        assert!(rig.app.bridge.message.borrow().is_none());
        assert_eq!(requests(), sent);
    }

    #[test]
    fn pane_message_failed_enter_retries_only_enter() {
        let draft = "  first\n\nsecond  ";
        let (mut rig, frames) = pane_message_fixture(None, draft);
        let requests = || pane_message_requests(&frames.borrow());
        pane_message_chord(&mut rig);
        let text_id = requests()[0].0.clone();
        pane_message_result(&mut rig, &text_id, true);
        let enter_id = requests()[1].0.clone();
        pane_message_result(&mut rig, &enter_id, false);
        pane_message_chord(&mut rig);
        assert_eq!(requests().len(), 2);
        PaneMessage::open(&rig.app.bridge.message, "p2".into(), Some("agent".into()), "remote".into());
        {
            let slot = rig.app.bridge.message.borrow();
            let message = slot.as_ref().unwrap();
            assert_eq!((&*message.pane_id, &*message.machine, &*message.text), ("p1", "local", draft));
            assert!(message.retry_enter() && message.read_only());
        }
        if let Some(file) = std::env::var_os("HOXAY_PANE_MESSAGE_EVIDENCE_FILE") {
            let frame = rig.target.snapshot();
            image::RgbaImage::from_fn(frame.width, frame.height, |x, y| {
                let [a, r, g, b] = frame.pixels[(y * frame.width + x) as usize].to_be_bytes();
                image::Rgba([r, g, b, a])
            }).save(file).unwrap();
        }
        let dialog = rig.bounds(Role::Dialog, "Send text");
        assert!((dialog.x + dialog.w / 2.0 - 600.0).abs() <= 1.0, "{dialog:?}");
        rig.click("Retry Enter");
        let sent = requests();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2].1, "pane.send_keys");
        assert_eq!(sent[2].2, sent[1].2);
        assert_ne!(sent[2].0, enter_id);
        pane_message_result(&mut rig, &enter_id, true);
        assert!(rig.app.bridge.message.borrow().is_some());
        pane_message_result(&mut rig, &sent[2].0, true);
        assert!(rig.app.bridge.message.borrow().is_none());
    }

    #[test]
    fn pane_message_does_not_advance_after_failure_or_session_change() {
        for interruption in [
            "rejected", "malformed", "disconnect", "remove", "status", "registry", "ready", "closed",
        ] {
            let (mut rig, frames) = pane_message_fixture(None, "keep this\n");
            let requests = || pane_message_requests(&frames.borrow());
            pane_message_chord(&mut rig);
            let id = requests()[0].0.clone();
            match interruption {
                "rejected" => pane_message_result(&mut rig, &id, false),
                "disconnect" => rig.app.bridge.machine_disconnect("local"),
                "remove" => rig.app.bridge.machine_remove("local"),
                kind => {
                    let frame = match kind {
                        "malformed" => json!({"type":"rpc_result", "id":id, "machine":"local", "ok":"true"}),
                        "status" => json!({"type":"machine_status", "machine":{"id":"local","status":"offline"}}),
                        "registry" => json!({"type":"machines","machines":[{"id":"local","status":"reconnecting"}]}),
                        "ready" => {
                            let snapshot = rig.snapshot().clone();
                            json!({"type":"ready","machine":"local","snapshot":snapshot})
                        }
                        "closed" => json!({"type":"terminal_closed","machine":"local","paneId":"p1"}),
                        _ => unreachable!(),
                    };
                    rig.app.bridge.inject_server_frame_for_test(frame);
                }
            }
            rig.app.bridge.inject_server_frame_for_test(json!({
                "type":"machine_status", "machine":{"id":"local","status":"online"},
            }));
            pane_message_result(&mut rig, &id, true);
            assert_eq!(requests().len(), 1, "{interruption}");
            let slot = rig.app.bridge.message.borrow();
            let message = slot.as_ref().unwrap();
            assert_eq!(message.text, "keep this\n", "{interruption}");
            assert!(matches!(message.status(), Some((_, true))), "{interruption}");
        }
    }

    #[test]
    fn pane_message_cannot_retry_enter_after_reconnect() {
        let (mut rig, frames) = pane_message_fixture(None, "keep draft");
        let requests = || pane_message_requests(&frames.borrow());
        pane_message_chord(&mut rig);
        pane_message_result(&mut rig, &requests()[0].0, true);
        let enter_id = requests()[1].0.clone();
        pane_message_result(&mut rig, &enter_id, false);
        let snapshot = rig.snapshot().clone();
        rig.app.bridge.machine_disconnect("local");
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type":"ready","machine":"local","snapshot":snapshot,
        }));
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type":"machine_status","machine":{"id":"local","status":"online"},
        }));
        pane_message_chord(&mut rig);
        pane_message_result(&mut rig, &enter_id, true);
        assert_eq!(requests().len(), 2);
        {
            let slot = rig.app.bridge.message.borrow();
            let message = slot.as_ref().unwrap();
            assert_eq!(message.text, "keep draft");
            assert!(!message.can_submit());
        }
        rig.click("Cancel");
        assert!(rig.app.bridge.message.borrow().is_none());
    }

    #[test]
    fn pane_message_blank_chord_preserves_draft_and_prompt_is_single_rpc() {
        let (mut rig, frames) = pane_message_fixture(Some("agent"), "  ");
        let requests = || pane_message_requests(&frames.borrow());
        pane_message_chord(&mut rig);
        assert!(requests().is_empty());
        assert_eq!(rig.app.bridge.message.borrow().as_ref().unwrap().text, "  ");
        let tree = rig.context.accessibility();
        assert!(tree.nodes.iter().any(|(id, node)| {
            *id == tree.focus && node.role() == Role::MultilineTextInput
        }));
        rig.frame(|input| input.text.push_str("first\nsecond"));
        pane_message_chord(&mut rig);
        pane_message_chord(&mut rig);
        rig.frame(|input| input.text.push('x'));
        let sent = requests();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1, "agent.prompt");
        assert_eq!(sent[0].2, json!({"target":"p1","text":"first\nsecond"}));
        assert_eq!(rig.app.bridge.message.borrow().as_ref().unwrap().text, "  first\nsecond");
        pane_message_result(&mut rig, &sent[0].0, true);
        assert!(rig.app.bridge.message.borrow().is_none());
        assert_eq!(requests(), sent);
    }

    #[test]
    fn pane_message_timeout_and_cancel_drop_stale_ack_without_sending_enter() {
        let (mut rig, frames) = pane_message_fixture(None, "draft");
        let requests = || pane_message_requests(&frames.borrow());
        pane_message_chord(&mut rig);
        let timed_out = requests()[0].0.clone();
        rig.now += Duration::from_secs(31);
        rig.frame(|_| {});
        pane_message_result(&mut rig, &timed_out, true);
        assert_eq!(requests().len(), 1);
        {
            let slot = rig.app.bridge.message.borrow();
            let message = slot.as_ref().unwrap();
            assert_eq!(message.text, "draft");
            assert!(matches!(message.status(), Some(("No confirmation arrived. Check the pane before retrying.", true))));
        }
        pane_message_chord(&mut rig);
        assert_eq!(requests().len(), 1);
        rig.click("Send");
        let cancelled = requests()[1].0.clone();
        rig.frame(|input| {
            input.ctrl = true;
            input.keys.extend([Key::Enter, Key::Escape]);
        });
        assert!(rig.app.bridge.message.borrow().is_none());
        pane_message_result(&mut rig, &cancelled, true);
        assert_eq!(requests().len(), 2);
    }

    #[test]
    fn pane_message_offline_submit_keeps_draft_without_dispatching() {
        let (mut rig, frames) = pane_message_fixture(None, "keep draft");
        rig.app.bridge.machines[0].status = Some("offline".into());
        pane_message_chord(&mut rig);
        assert!(pane_message_requests(&frames.borrow()).is_empty());
        let slot = rig.app.bridge.message.borrow();
        let message = slot.as_ref().unwrap();
        assert_eq!(message.text, "keep draft");
        assert!(matches!(message.status(), Some(("The target machine is offline. Your draft was kept.", true))));
    }

    #[test]
    fn tab_workspace_reveal_defers_drag_and_fits_long_new_selection() {
        let mut rig = TabFixture::new();
        const STRIP: &str = "Workspace tabs";
        const FIRST: &str = "Workspace tab 0";
        const LAST: &str = "Workspace tab 8";
        rig.app.shell.panel.panel_width = 390.0;
        rig.select_tab("t0");
        rig.settle();
        rig.assert_revealed(STRIP, Role::ListItem, FIRST);
        let first = rig.bounds(Role::Button, FIRST);
        let viewport = rig.bounds(Role::List, STRIP);
        let (x, y) = (first.x + first.w / 2.0, first.y + first.h / 2.0);
        rig.frame(|i| { i.pointer = Some((x, y)); i.pressed = true; i.down = true; });
        rig.frame(|i| { i.pointer = Some((x + 8.0, y)); i.down = true; });
        assert!(rig.app.shell.panel.cx.tab_drag.as_ref().is_some_and(|drag| drag.active));
        rig.select_tab("t8");
        rig.settle();
        rig.assert_revealed(STRIP, Role::ListItem, FIRST);
        let last = rig.bounds(Role::ListItem, LAST);
        assert!(last.x >= viewport.x + viewport.w);
        rig.frame(|i| { i.pointer = Some((x, y + 80.0)); i.released = true; i.down = false; });
        rig.frame(|i| i.pointer = None);
        rig.settle();
        rig.assert_revealed(STRIP, Role::ListItem, LAST);

        let label = format!("New workspace tab {}", "long descriptive name ".repeat(16));
        rig.snapshot().tabs.as_mut().unwrap().push(protocol_codec::TabInfo {
            workspace_id: Some("w1".into()),
            tab_id: Some("t9".into()),
            label: Some(label.clone()),
            ..Default::default()
        });
        rig.select_tab("t9");
        rig.settle();
        rig.assert_revealed(STRIP, Role::ListItem, &label);
        rig.assert_revealed(STRIP, Role::Button, &label);

        let wide = rig.bounds(Role::List, STRIP).w;
        rig.assert_left_overflow(STRIP, FIRST);
        rig.app.shell.panel.panel_width = 540.0;
        rig.settle();
        let narrow = rig.bounds(Role::List, STRIP);
        assert!(narrow.w < wide - 20.0);
        rig.assert_left_overflow(STRIP, FIRST);
        rig.assert_revealed(STRIP, Role::ListItem, &label);

        let active = rig.bounds(Role::Button, &label);
        rig.frame(|i| i.pointer = Some((active.x + active.w / 2.0, active.y + active.h / 2.0)));
        rig.settle();
        rig.assert_revealed(STRIP, Role::Button, &format!("Close {label}"));
        rig.frame(|i| i.pointer = None);
        rig.settle();

        rig.frame(|i| {
            i.pointer = Some((narrow.x + narrow.w / 2.0, narrow.y + narrow.h / 2.0));
            i.scroll_x = -90.0;
        });
        rig.frame(|i| i.pointer = None);
        rig.settle();
        let scrolled = rig.bounds(Role::ListItem, &label);
        assert!(scrolled.x + scrolled.w > narrow.x + narrow.w + 20.0);
        rig.settle();
        assert_eq!(rig.bounds(Role::ListItem, &label), scrolled);

        rig.snapshot().tabs.as_mut().unwrap().pop();
        rig.select_tab("t8");
        rig.settle();
        rig.assert_revealed(STRIP, Role::ListItem, LAST);

        rig.snapshot().workspaces.as_mut().unwrap()[0].label = Some("long workspace ".repeat(8));
        rig.app.shell.panel.panel_width = 1200.0;
        rig.settle();
        let viewport = rig.bounds(Role::List, STRIP);
        assert!(viewport.w >= 100.0, "long breadcrumb crowds tabs: {viewport:?}");
        rig.assert_left_overflow(STRIP, FIRST);
        rig.assert_revealed(STRIP, Role::ListItem, LAST);
        let new_tab = rig.bounds(Role::Button, "New tab");
        let context = rig.bounds(Role::Button, "Context");
        assert!(new_tab.w >= 23.0 && new_tab.x >= viewport.right()
            && new_tab.right() <= context.x, "clipped New tab: {new_tab:?}");
    }

    #[test]
    fn tab_workspace_keyboard_switch_reveals_confirmed_selection_once() {
        use protocol_codec::ClientFrame;

        let mut rig = TabFixture::new();
        const STRIP: &str = "Workspace tabs";
        const LAST: &str = "Workspace tab 8";
        rig.select_tab("t0");
        let frames = rig.app.bridge.record_client_frames();
        rig.settle();
        assert!(rig.bounds(Role::ListItem, LAST).x >= rig.bounds(Role::List, STRIP).right());
        rig.focus_button(LAST);
        rig.frame(|i| i.keys.push(Key::Enter));
        let requests = || {
            frames.borrow().iter().filter_map(|frame| match frame {
                ClientFrame::Rpc { id, machine, method, params, .. } if method == "tab.focus" => {
                    assert_eq!(machine.as_deref(), Some("local"));
                    assert_eq!(params.as_ref().and_then(|p| p.get("tab_id")), Some(&json!("t8")));
                    Some(id.clone())
                }
                _ => None,
            }).collect::<Vec<_>>()
        };
        let ids = requests();
        assert_eq!(ids.len(), 1);
        let mut snapshot = rig.snapshot().clone();
        snapshot.focused_tab_id = Some("t8".into());
        snapshot.workspaces.as_mut().unwrap()[0].active_tab_id = Some("t8".into());
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "rpc_result", "id": ids[0], "machine": "local", "ok": true, "result": {},
        }));
        rig.app.bridge.inject_server_frame_for_test(json!({
            "type": "snapshot", "machine": "local", "snapshot": snapshot,
        }));
        rig.settle();
        assert_eq!(rig.snapshot().focused_tab_id.as_deref(), Some("t8"));
        rig.assert_revealed(STRIP, Role::ListItem, LAST);
        assert_eq!(requests(), ids);
    }

    #[test]
    fn projects_menu_keyboard_selection_and_refresh_read_back_the_registry() {
        let mut rig = TabFixture::new();
        let scope = scope_key("local", "w1");
        rig.app.shell.panel.store.close_surface(&scope, "projects");
        rig.app.shell.panel.panel_width = 360.0;
        rig.app.bridge.machines[0].status = Some("online".into());
        let frames = rig.app.bridge.record_client_frames();
        let reply = |rig: &mut TabFixture, command: &str, args: &[&str], result: Value| {
            let mut frames = frames.borrow_mut();
            let index = frames
                .iter()
                .position(|frame| {
                    matches!(frame,
                        protocol_codec::ClientFrame::PluginList { id, .. }
                        | protocol_codec::ClientFrame::PluginCall { id, .. }
                            if id.starts_with("surf-projects-")
                    )
                })
                .expect("missing Projects request");
            let wire = serde_json::to_value(frames.remove(index)).unwrap();
            drop(frames);
            assert_eq!(wire["machine"], "local");
            if command == "plugin_list" {
                assert_eq!(wire["type"], "plugin_list");
            } else {
                assert_eq!(wire["type"], "plugin_call");
                assert_eq!(wire["plugin"], "rebuildup.projects");
                assert_eq!(wire["command"], command);
                assert_eq!(wire.get("args").cloned().unwrap_or(json!([])), json!(args));
            }
            rig.app.bridge.inject_server_frame_for_test(json!({
                "type":"rpc_result", "machine":"local", "id":wire["id"], "ok":true, "result":result
            }));
            rig.settle();
        };
        rig.settle();
        rig.click("Add surface");
        let menu = rig.bounds(Role::MenuItem, "Projects");
        let point = Some((menu.x + menu.w / 2.0, menu.y + menu.h / 2.0));
        rig.frame(|i| {
            i.pointer = point;
            i.pressed = true;
            i.down = true;
        });
        rig.frame(|i| {
            i.pointer = point;
            i.released = true;
            i.down = false;
        });
        rig.frame(|i| i.pointer = None);
        rig.settle();
        for root in ["/before", "/after"] {
            let plugins = json!({"plugins":[{
                "plugin_id":"rebuildup.projects", "plugin_root":"/isolated/projects"
            }]});
            let capability = json!({
                "contract":"herdr-plugins.projects/v1", "commands":["list","repos"]
            });
            let list = json!({"command":"list", "projects":[
                {"id":"a","title":"Same"}, {"id":"b","title":"Same"}
            ]});
            reply(&mut rig, "plugin_list", &[], plugins);
            reply(&mut rig, "capability", &[], capability);
            reply(&mut rig, "list", &[], list);
            if root == "/before" {
                rig.focus_button("Same (b)");
                rig.frame(|i| i.keys.push(Key::Enter));
                rig.settle();
            }
            let repos = json!({
                "command":"repos list", "project_id":"b", "repos":[{"root":root}], "skipped":[]
            });
            reply(&mut rig, "repos", &["list", "b"], repos);
            let visible = |rig: &TabFixture, value: &str| {
                rig.context
                    .accessibility()
                    .nodes
                    .iter()
                    .any(|(_, node)| node.value() == Some(value))
            };
            assert!(visible(&rig, root));
            if root == "/before" {
                rig.click("Refresh projects");
            }
            assert!(!visible(&rig, "/before"));
        }
    }

    #[test]
    fn tab_panel_keyboard_switch_reveals_chip_and_replaces_body_once() {
        let mut rig = TabFixture::new();
        const STRIP: &str = "Panel tabs";
        const LABEL: &str = "Projects";
        let scope = scope_key("local", "w1");
        rig.app.shell.panel.panel_width = 360.0;
        rig.settle();
        let before = rig.app.shell.panel.store.get(&scope);
        assert_eq!(before.active_surface_id.as_deref(), Some("textgen"));
        assert!(rig.bounds(Role::ListItem, LABEL).right() <= rig.bounds(Role::List, STRIP).x);
        rig.focus_button(LABEL);
        assert_eq!(rig.app.shell.panel.store.get(&scope), before);
        rig.frame(|i| i.keys.push(Key::Enter));
        rig.settle();

        let after = rig.app.shell.panel.store.get(&scope);
        assert_eq!(after.active_surface_id.as_deref(), Some("projects"));
        assert_eq!(after.surfaces, before.surfaces);
        assert_eq!(rig.app.shell.panel.panel_chip_activations, 1);
        rig.assert_revealed(STRIP, Role::ListItem, LABEL);
        rig.assert_revealed(STRIP, Role::Button, "Close Projects");
        let tree = rig.context.accessibility();
        rig.bounds(Role::Heading, "Projects unavailable");
        assert!(!tree.nodes.iter().any(|(_, node)| {
            node.value().is_some_and(|value| value.starts_with("textgen surface"))
        }));
    }

    #[test]
    fn tab_panel_reveal_keeps_overflow_actions_and_selected_body_in_sync() {
        let mut rig = TabFixture::new();
        const STRIP: &str = "Panel tabs";
        let scope = scope_key("local", "w1");
        rig.settle();
        rig.assert_revealed(STRIP, Role::ListItem, "Text Generation");
        rig.assert_revealed(STRIP, Role::Button, "Close Text Generation");
        rig.assert_left_overflow(STRIP, "Projects");
        let wide = rig.bounds(Role::List, STRIP).w;
        rig.app.shell.panel.panel_width = 360.0;
        rig.settle();
        let narrow = rig.bounds(Role::List, STRIP);
        assert!(narrow.w < wide - 20.0);
        rig.assert_revealed(STRIP, Role::ListItem, "Text Generation");
        rig.assert_left_overflow(STRIP, "Projects");

        rig.click("Scroll tabs left");
        let scrolled = rig.bounds(Role::ListItem, "Text Generation");
        assert!(scrolled.x + scrolled.w > narrow.x + narrow.w + 20.0);
        rig.settle();
        assert_eq!(rig.bounds(Role::ListItem, "Text Generation"), scrolled);
        rig.click("Scroll tabs right");
        rig.assert_revealed(STRIP, Role::ListItem, "Text Generation");
        rig.click("Close Text Generation");
        assert_eq!(rig.app.shell.panel.store.get(&scope).active_surface_id.as_deref(), Some("handoffs"));
        rig.assert_revealed(STRIP, Role::ListItem, "Handoffs");
        assert!(rig.context.accessibility().nodes.iter().any(|(_, node)| {
            node.value().is_some_and(|value| value.starts_with("handoffs surface"))
        }));

        let pane = "feature-pane-with-a-long-branch-name-".repeat(8);
        rig.app.shell.panel.store.open_surface(&scope, RightPanelSurface::git(&pane));
        rig.settle();
        let name = format!("Source Control · {pane}");
        rig.assert_revealed(STRIP, Role::ListItem, &name);
        rig.assert_revealed(STRIP, Role::Button, &format!("Close {name}"));

        rig.click("Add surface");
        assert!(rig.app.shell.panel.cx.panel_add_menu.borrow().is_some());
        rig.frame(|i| i.keys.push(Key::Escape));
        rig.settle();
        rig.click("Hide panel");
        let state = rig.app.shell.panel.store.get(&scope);
        assert!(!state.is_open);
        assert_eq!(state.active_surface_id.as_deref(), Some(format!("git:{pane}").as_str()));
    }

    /// The tab pill's × reveal eases width+opacity through `ui.animate`
    /// (issue #1571): hovering a pill must pass the close button
    /// through intermediate widths instead of mounting it at full
    /// size. Before the animation the button appeared/disappeared on
    /// the hover frame.
    #[test]
    fn tab_pill_close_reveal_animates_width() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "label": "alpha", "active_tab_id": "t1" }],
            "tabs": [{ "workspace_id": "w1", "tab_id": "t1" }],
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp {
            shell,
            bridge,
            router,
            terminal: TerminalHost::new(fonts),
        };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                    offscreen: &mut cpui::Offscreen,
                    app: &mut FixtureApp,
                    pointer: Option<(f32, f32)>| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| {
                input.time = Some(now.get());
                input.pointer = pointer;
            });
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app, None);
        }

        let pill_center = |context: &cpui::Context| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some("tab"))
                    .then(|| node.bounds())
                    .flatten()
                    .map(|b| ((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0))
            })
        };
        let center = pill_center(&context).expect("tab pill");

        let close_width = |context: &cpui::Context| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some("Close tab"))
                    .then(|| node.bounds())
                    .flatten()
                    .map(|b| (b.x1 - b.x0) as f32)
            })
        };

        let mut saw_intermediate = false;
        for _ in 0..14 {
            pump(&mut context, &mut offscreen, &mut app, Some(center));
            if let Some(w) = close_width(&context) {
                if w > 0.5 && w < 13.5 {
                    saw_intermediate = true;
                }
            }
        }
        assert!(
            saw_intermediate,
            "close reveal must interpolate the button width, not pop to 14px"
        );
        for _ in 0..10 {
            pump(&mut context, &mut offscreen, &mut app, Some(center));
        }
        let settled = close_width(&context).expect("settled close button");
        assert!(
            (settled - 14.0).abs() < 1.0,
            "settled reveal restores full width: {settled}"
        );

        // Leaving the pill eases back to zero and unmounts.
        for _ in 0..14 {
            pump(&mut context, &mut offscreen, &mut app, None);
        }
        assert!(
            close_width(&context).is_none(),
            "close button must unmount once the reveal settles closed"
        );
    }

    /// #1583: sidebar workspace/agent row hover backgrounds ease like
    /// the Web leg's `transition-colors` instead of snapping via
    /// `.hover()`. Observed through the offscreen pixel buffer: the
    /// row's dominant (background) color must pass through intermediate
    /// values on both enter and leave.
    #[test]
    fn sidebar_row_hover_background_eases() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [
                { "workspace_id": "w1", "label": "alpha", "active_tab_id": "t1" },
                { "workspace_id": "w2", "label": "beta", "active_tab_id": "t2" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1" },
                { "workspace_id": "w2", "tab_id": "t2" }
            ],
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp {
            shell,
            bridge,
            router,
            terminal: TerminalHost::new(fonts),
        };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                    offscreen: &mut cpui::Offscreen,
                    app: &mut FixtureApp,
                    pointer: Option<(f32, f32)>| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| {
                input.time = Some(now.get());
                input.pointer = pointer;
            });
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app, None);
        }

        // The workspace row's Button node — label is `{title} — {meta}`.
        let row_center = |context: &cpui::Context| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button
                    && node.label().is_some_and(|l| l.starts_with("beta")))
                .then(|| node.bounds())
                .flatten()
                .map(|b| ((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0))
            })
        };
        let center = row_center(&context).expect("workspace row");

        // Dominant pixel inside the row bounds — the row background
        // covers most of the area; text/icons are a minority.
        let mode_color = |offscreen: &cpui::Offscreen,
                          context: &cpui::Context|
         -> Option<u32> {
            let b = context
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.role() == Role::Button
                        && node.label().is_some_and(|l| l.starts_with("beta")))
                    .then(|| node.bounds())
                    .flatten()
                })?;
            let frame = offscreen.snapshot();
            let (x0, y0) = ((b.x0 + 3.0) as u32, (b.y0 + 3.0) as u32);
            let (x1, y1) = ((b.x1 - 3.0) as u32, (b.y1 - 3.0) as u32);
            let mut counts: std::collections::HashMap<u32, u32> =
                std::collections::HashMap::new();
            for y in y0..y1.min(frame.height) {
                for x in x0..x1.min(frame.width) {
                    let px = frame.pixels[(y * frame.width + x) as usize];
                    *counts.entry(px).or_default() += 1;
                }
            }
            counts.into_iter().max_by_key(|(_, n)| *n).map(|(px, _)| px)
        };

        let base = mode_color(&offscreen, &context).expect("base row color");

        // Hover in: pump while sampling — the ease must show
        // intermediate colors, not a single snap to the hover tint.
        let mut enter_colors: Vec<u32> = Vec::new();
        for _ in 0..14 {
            pump(&mut context, &mut offscreen, &mut app, Some(center));
            if let Some(px) = mode_color(&offscreen, &context) {
                enter_colors.push(px);
            }
        }
        let settled = *enter_colors.last().expect("settled hover color");
        let intermediates = enter_colors
            .iter()
            .filter(|px| {
                **px != base
                    && **px != settled
                    && px.abs_diff(base) > 1
                    && px.abs_diff(settled) > 1
            })
            .count();
        assert!(
            intermediates >= 2,
            "hover background must ease through intermediate values: base={base:#x} settled={settled:#x} samples={enter_colors:?}"
        );
        assert_ne!(
            base, settled,
            "hover must change the row background at all"
        );

        // Hover out: the ease returns toward the base color.
        let mut exit_colors: Vec<u32> = Vec::new();
        for _ in 0..14 {
            pump(&mut context, &mut offscreen, &mut app, None);
            if let Some(px) = mode_color(&offscreen, &context) {
                exit_colors.push(px);
            }
        }
        let returned = *exit_colors.last().expect("returned row color");
        assert!(
            returned.abs_diff(base) <= 2,
            "hover-out must restore the base row color: base={base:#x} returned={returned:#x}"
        );
    }

    /// Issue #1594: the pane title-bar control buttons ease their hover
    /// background through `ui.animate` like the Web leg's
    /// `transition-colors` — sampled mid-transition the pixel must pass
    /// through values between the resting and hover tints.
    #[test]
    fn pane_control_hover_background_eases() {
        use cpui::accesskit::Role;

        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "focused_pane_id": "p1",
            "workspaces": [
                { "workspace_id": "w1", "active_tab_id": "t1", "focused": true, "label": "alpha" }
            ],
            "tabs": [
                { "workspace_id": "w1", "tab_id": "t1", "focused": true }
            ],
            "panes": [
                { "pane_id": "p1", "tab_id": "t1", "workspace_id": "w1", "focused": true, "label": "left" },
                { "pane_id": "p2", "tab_id": "t1", "workspace_id": "w1", "focused": false, "label": "right" }
            ],
            "layouts": [{
                "workspace_id": "w1",
                "tab_id": "t1",
                "focused_pane_id": "p1",
                "panes": [
                    { "pane_id": "p1", "focused": true,
                      "rect": { "x": 0.0, "y": 0.0, "width": 0.5, "height": 1.0 } },
                    { "pane_id": "p2", "focused": false,
                      "rect": { "x": 0.5, "y": 0.0, "width": 0.5, "height": 1.0 } }
                ]
            }]
        }))
        .unwrap();
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.snapshots.insert("local".into(), snapshot);
        let shell = ShellView::new_for_test();
        let router = Router::new_default();
        let fonts = crate::tokens::product_fonts();
        let mut offscreen = cpui::Offscreen::with_fonts(1200.0, 800.0, 1.0, &fonts).unwrap();
        let mut context = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = FixtureApp { shell, bridge, router, terminal: TerminalHost::new(fonts) };

        let now = std::cell::Cell::new(std::time::Instant::now());
        let pump = |context: &mut cpui::Context,
                    offscreen: &mut cpui::Offscreen,
                    app: &mut FixtureApp,
                    pointer: Option<(f32, f32)>| {
            now.set(now.get() + std::time::Duration::from_millis(16));
            context.inject_input(|input| {
                input.time = Some(now.get());
                input.pointer = pointer;
            });
            context.frame(offscreen, app);
        };
        for _ in 0..8 {
            pump(&mut context, &mut offscreen, &mut app, None);
        }

        // The "Close pane" title-bar button's Button node.
        let button_bounds = |context: &cpui::Context| {
            context.accessibility().nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some("Close pane"))
                    .then(|| node.bounds())
                    .flatten()
            })
        };
        let bounds = button_bounds(&context).expect("close-pane control");
        let center = (
            (bounds.x0 + bounds.x1) as f32 / 2.0,
            (bounds.y0 + bounds.y1) as f32 / 2.0,
        );

        // Dominant pixel inside the 20px button — the eased background
        // covers the whole button; the glyph is a minority.
        let mode_color = |offscreen: &cpui::Offscreen,
                          context: &cpui::Context|
         -> Option<u32> {
            let b = button_bounds(context)?;
            let frame = offscreen.snapshot();
            let (x0, y0) = ((b.x0 + 2.0) as u32, (b.y0 + 2.0) as u32);
            let (x1, y1) = ((b.x1 - 2.0) as u32, (b.y1 - 2.0) as u32);
            let mut counts: std::collections::HashMap<u32, u32> =
                std::collections::HashMap::new();
            for y in y0..y1.min(frame.height) {
                for x in x0..x1.min(frame.width) {
                    let px = frame.pixels[(y * frame.width + x) as usize];
                    *counts.entry(px).or_default() += 1;
                }
            }
            counts.into_iter().max_by_key(|(_, n)| *n).map(|(px, _)| px)
        };

        let base = mode_color(&offscreen, &context).expect("base control color");

        let mut enter_colors: Vec<u32> = Vec::new();
        for _ in 0..14 {
            pump(&mut context, &mut offscreen, &mut app, Some(center));
            if let Some(px) = mode_color(&offscreen, &context) {
                enter_colors.push(px);
            }
        }
        let settled = *enter_colors.last().expect("settled hover color");
        let intermediates = enter_colors
            .iter()
            .filter(|px| {
                **px != base
                    && **px != settled
                    && px.abs_diff(base) > 1
                    && px.abs_diff(settled) > 1
            })
            .count();
        assert!(
            intermediates >= 2,
            "control hover background must ease through intermediate values: base={base:#x} settled={settled:#x} samples={enter_colors:?}"
        );
        assert_ne!(base, settled, "hover must change the control background");

        let mut exit_colors: Vec<u32> = Vec::new();
        for _ in 0..14 {
            pump(&mut context, &mut offscreen, &mut app, None);
            if let Some(px) = mode_color(&offscreen, &context) {
                exit_colors.push(px);
            }
        }
        let returned = *exit_colors.last().expect("returned control color");
        assert!(
            returned.abs_diff(base) <= 2,
            "hover-out must restore the base control color: base={base:#x} returned={returned:#x}"
        );
    }
}
