//! Product application shell root (issue #1003/#1004, parent #940).
//!
//! `ProductApp` is the `cpui::App` the `hoxay-cpui` binary drives: one
//! native window hosting the hoxay shell. This slice owns the
//! entry/window lifecycle, theme application, the startup marks, the
//! shell router (`router.rs`, port of `src/shell/nav/router.ts`), the
//! composed shell (`shell.rs`, #1006), live terminal mounts
//! (`terminal_host.rs`, #1006) and the command palette overlay
//! (`palette.rs`, #1006).
//!
//! Global chords follow `shortcuts.rs` (the ported `App.tsx` /
//! `AppShell.tsx` predicates): ⌘K toggles the palette, ⌘B toggles the
//! sidebar. Every keystroke lands in `input.shortcuts`, so app chords
//! are detected by predicate — and while the palette is open or a
//! chord matched, `TerminalHost::suppress_input` keeps keys/pointer
//! from leaking into the focused terminal.
//!
//! Bridge lifecycle (issue #1005, ported from the GPUI `AppView`):
//! a 50 ms [`Waker`] tick drives [`Self::poll_bridge`] — the
//! `poll_bridge` analogue that drains server frames, declares the
//! selected machine (`machine_select`, issue #705 parity — without it
//! every session stays summary-detail and delivers no canvas data),
//! and feeds the stall-forensics probe (`forensics.rs`, issue #715).
//! The probe dumps to `<config>/logs/diag.jsonl`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpui::{App, Frame, Key, Rect, Ui, Waker, Window};
use serde_json::json;

use crate::bridge_host::BridgeHost;
use crate::forensics::{self, Forensics};
use crate::router::{Router, ShellRoute};
use protocol_codec::{PaneInfo, TabInfo};

/// Idle UI tick cadence — `forensics::HEARTBEAT_MS` (the TS
/// `HEARTBEAT_MS` = 250 ms). Bridge inbound frames wake the UI
/// directly through the producer notify wired in
/// [`BridgeHost::start`](crate::bridge_host::BridgeHost::start), so
/// this ticker only remains for cadence-bound work that must keep
/// running while idle — `heartbeat()` itself runs on this cadence so
/// the measured gap stays real UI-thread lag, not the poll interval
/// (issue #1171).
const IDLE_TICK: Duration = Duration::from_millis(forensics::HEARTBEAT_MS);

// HiddenOverlay clamps a maximized HWND to the work area (WM_NCCALCSIZE).
// Restore first so borderless fullscreen can cover the monitor. CPUI applies
// window requests *after* the frame and can rebuild the UI within a frame,
// so advance only on host observations, not on the next UI pass.
#[derive(Clone, Copy)]
enum MaximizedFullscreen {
    Idle,
    WaitingForNormal,
    WaitingForFullscreen,
    MaximizeOnExit,
}

#[derive(Debug, PartialEq)]
enum WindowRequest {
    ToggleMaximized,
    Fullscreen(bool),
}

impl MaximizedFullscreen {
    fn update(
        &mut self,
        fullscreen: bool,
        maximized: bool,
        requested: Option<bool>,
    ) -> Option<WindowRequest> {
        match *self {
            Self::Idle if requested == Some(true) && maximized => {
                *self = Self::WaitingForNormal;
                Some(WindowRequest::ToggleMaximized)
            }
            Self::WaitingForNormal if !maximized => {
                *self = Self::WaitingForFullscreen;
                Some(WindowRequest::Fullscreen(true))
            }
            Self::WaitingForFullscreen if fullscreen => {
                *self = Self::MaximizeOnExit;
                requested.map(WindowRequest::Fullscreen)
            }
            // Covers both the palette and the revealed caption's Restore.
            Self::MaximizeOnExit if !fullscreen => {
                *self = Self::Idle;
                (!maximized).then_some(WindowRequest::ToggleMaximized)
            }
            _ => requested.map(WindowRequest::Fullscreen),
        }
    }
}

/// The product root view. Owns shell state that later slices populate:
/// `router` (#1004, live), bridge-driven stores (#1005), composed
/// surfaces (#1006).
pub struct ProductApp {
    router: Router,
    /// Shell composition state (#1006) — sidebar machine pick,
    /// sidebar visibility.
    shell: crate::shell::ShellView,
    /// Live terminal mounts (#1006) — one `TerminalAttach` per visible
    /// pane, painted through `App::paint` on host-assigned tags.
    terminals: crate::terminal_host::TerminalHost,
    /// Command palette overlay state (#1006).
    palette: crate::palette::PaletteState,
    palette_jump: Option<crate::palette::PaletteJump>,
    maximized_fullscreen: MaximizedFullscreen,
    /// Keyboard-shortcut help overlay state (issue #1287).
    help: crate::help::HelpState,
    /// herdr-bridge host — started lazily on the first frame so
    /// `bridge.hostStart` lands after `window.open` in the startup
    /// marks (issue #609 ordering).
    bridge: Option<crate::bridge_host::BridgeHost>,
    /// Stall-forensics probe (issue #715 port) — shared with the
    /// bridge so correlated sends/results and inbound frame types land
    /// in the same ledger the heartbeat/dump reads. Dumps append to
    /// `<config>/logs/diag.jsonl`.
    forensics: Arc<Mutex<Forensics>>,
    /// Machine last declared to the hub via `machine_select` — the
    /// `declared_machine` half of the view's selection bookkeeping
    /// (issue #705 parity); `None` until the first declaration lands.
    declared_machine: Option<String>,
    /// Last frame's `FocusTarget` classification — captured after the
    /// widgets paint (the `editables`/`menu_items` registries only
    /// fill during the pass) and read by the chord guard next frame.
    /// One frame of lag, same as the IME target claim.
    focus_target: crate::shortcuts::FocusTarget,
    /// Popup ownership from the last render, including pointer-opened
    /// menus before an item has keyboard focus.
    popup_owns_input: bool,
    first_frame: bool,
    /// Stop flag for the UI-tick waker thread; `Some` once the first
    /// `ui()` pass captured the waker.
    ticker: Option<Arc<AtomicBool>>,
    /// Last forensics heartbeat instant — heartbeat runs on
    /// [`IDLE_TICK`] cadence, not per UI pass.
    last_heartbeat: Instant,
    /// `SheetBackdrop` tint (`bg-background/60`), refreshed each `ui()`
    /// pass so `App::paint` — which sees no `Ui` — can fill the scrim.
    scrim_color: cpui::Color,
    /// Last `os_reduced_motion` sample applied to the cpui themes
    /// (issue #1549); `None` until the first `ui()` pass syncs.
    motion_reduced: Option<bool>,
}

/// `Option<String>` wire id -> `Option<&str>` for chord dispatch
/// (`planAppChord` parity, issue #1278). Fn items keep the
/// borrow-through lifetime closures cannot express.
fn opt_tab_id(t: &TabInfo) -> Option<&str> {
    t.tab_id.as_deref()
}

fn opt_pane_id(p: &PaneInfo) -> Option<&str> {
    p.pane_id.as_deref()
}

impl ProductApp {
    pub fn new() -> Self {
        Self::with_fonts(crate::tokens::product_fonts())
    }

    /// Uses the window's font set for terminal metrics and cell layout.
    pub fn with_fonts(fonts: cpui::FontSet) -> Self {
        // Forensics dump log mirrors the GPUI host: `<config>/logs/
        // diag.jsonl` under the shared `herdr-t3` profile dir
        // (`startup::config_dir` — `HERDR_T3_CONFIG_DIR` wins). `None`
        // keeps the probe hermetic (dumps still count, no file).
        let forensics = Arc::new(Mutex::new(Forensics::new(
            crate::startup::config_dir()
                .map(|d| d.join("logs").join(forensics::DIAG_LOG_FILE)),
        )));
        Self::with_shell(fonts, crate::shell::ShellView::new(), forensics)
    }

    fn with_shell(
        fonts: cpui::FontSet,
        shell: crate::shell::ShellView,
        forensics: Arc<Mutex<Forensics>>,
    ) -> Self {
        ProductApp {
            router: Router::new_default(),
            shell,
            terminals: crate::terminal_host::TerminalHost::new(fonts),
            palette: crate::palette::PaletteState::new(),
            palette_jump: None,
            maximized_fullscreen: MaximizedFullscreen::Idle,
            help: crate::help::HelpState::new(),
            bridge: None,
            forensics,
            declared_machine: None,
            focus_target: crate::shortcuts::FocusTarget::Other,
            popup_owns_input: false,
            first_frame: false,
            ticker: None,
            last_heartbeat: Instant::now(),
            scrim_color: cpui::Color::hex(0x000000).alpha(0.60),
            motion_reduced: None,
        }
    }

    /// The shell router — actions call `navigate`; the view reads
    /// `route()`/`current_hash()` each frame.
    pub fn router(&self) -> &Router {
        &self.router
    }

    /// Mutable router access for navigation actions.
    pub fn router_mut(&mut self) -> &mut Router {
        &mut self.router
    }

    /// Current shell route.
    pub fn route(&self) -> &ShellRoute {
        self.router.route()
    }

    /// The bridge host — read-only accessor for tests/diagnostics.
    /// `None` until the first `ui()` pass starts it.
    pub fn bridge(&self) -> Option<&crate::bridge_host::BridgeHost> {
        self.bridge.as_ref()
    }

    /// The shared stall-forensics probe (issue #715 port).
    pub fn forensics(&self) -> &Arc<Mutex<Forensics>> {
        &self.forensics
    }

    /// Offscreen/live-evidence access to the terminal host (issue
    /// #938): mount probes read attach ledgers, selection state and
    /// paint rects between `ctx.frame` calls. Not part of the product
    /// surface — diagnostics only.
    #[doc(hidden)]
    pub fn terminals_mut(&mut self) -> &mut crate::terminal_host::TerminalHost {
        &mut self.terminals
    }

    /// Spawn the idle-tick waker thread once — CPUI's `App` trait has
    /// no background executor, so a plain thread wakes the window on
    /// [`IDLE_TICK`]. Bridge frames wake it directly through the
    /// producer notify (issue #1171); this tick only keeps
    /// cadence-bound work (forensics heartbeat, toast/exit clocks)
    /// alive while nothing else repaints. The flag stops it on window
    /// close; an already-queued wake after exit is a harmless no-op
    /// redraw request.
    fn start_ticker(&mut self, waker: Waker) {
        if self.ticker.is_some() {
            return;
        }
        let running = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&running);
        std::thread::spawn(move || loop {
            std::thread::sleep(IDLE_TICK);
            if !flag.load(Ordering::Relaxed) {
                break;
            }
            waker.wake();
        });
        self.ticker = Some(running);
    }

    /// One UI-tick bridge pass — the `poll_bridge` analogue. Drains
    /// server frames into host state and feeds the probe's
    /// render/heartbeat clocks. The machine command takes only its
    /// correlated reply before `surface_data` drains the other results.
    /// `TerminalHost` owns the terminal inbound stream.
    fn poll_bridge(&mut self) {
        let Some(bridge) = self.bridge.as_mut() else {
            return;
        };
        let model_changed = bridge.poll();
        if self.palette_jump.as_mut().is_some_and(|jump| {
            jump.poll(bridge, &mut self.router, self.shell.machine())
        }) {
            self.palette_jump = None;
        }

        // Frame-due marks bridge/poll work that should have rendered —
        // cleared by `note_render` below; a due that outlives
        // `FRAME_STALL_MS` becomes a `frame_stall` event.
        {
            let mut f = self.forensics.lock().unwrap();
            if model_changed {
                f.note_frame_due();
            }
            f.note_render();
        }

        // Heartbeat on its own cadence — the gap between calls is the
        // UI-thread-lag measurement (a blocked UI thread delays the
        // next heartbeat exactly like the TS `setInterval` analogue).
        if self.last_heartbeat.elapsed() >= IDLE_TICK {
            self.last_heartbeat = Instant::now();
            self.forensics.lock().unwrap().heartbeat();
        }
    }

    /// Declare the effective machine to the hub — `useMachineSelection`
    /// parity (issue #705): without `machine_select` every session,
    /// `local` included, stays summary-detail and delivers no canvas
    /// data. Runs after `shell.ui` so `shell.machine()` carries this
    /// frame's resolved selection (route → sidebar pick → registry →
    /// `"local"`). Codec-guarded like every client→bridge frame; only
    /// declare once the frame is actually accepted.
    fn declare_machine(&mut self) {
        if self.router.workspace_create_pending() {
            return;
        }
        let Some(bridge) = self.bridge.as_mut() else {
            return;
        };
        let desired = self.shell.machine().to_string();
        if matches!(self.router.route(), ShellRoute::Workspace { machine: Some(_), workspace_id: None })
            && !bridge.has_session(&desired)
        {
            return;
        }
        if self.declared_machine.as_deref() == Some(desired.as_str()) {
            return;
        }
        if bridge
            .send_client_frame(json!({
                "type": "machine_select",
                "machine": desired,
            }))
            .is_ok()
        {
            self.declared_machine = Some(desired);
        }
    }

    fn focused_workspace_pane(&self, bridge: &BridgeHost) -> Option<(String, String)> {
        if self.router.workspace_create_pending() {
            return None;
        }
        let ShellRoute::Workspace { machine, workspace_id } = self.router.route() else {
            return None;
        };
        let machine = machine.as_deref().unwrap_or_else(|| self.shell.machine());
        let snapshot = bridge.snapshots.get(machine)?;
        let view = state_projections::derive_workspace(Some(snapshot), workspace_id.as_deref());
        if workspace_id.as_deref().is_some_and(|id| {
            view.workspace.and_then(|ws| ws.workspace_id.as_deref()) != Some(id)
        }) {
            return None;
        }
        Some((machine.to_owned(), view.focused_pane?.pane_id.clone()?))
    }

    /// Execute a registry `global`-context chord against the routed
    /// workspace (issue #1278). Mirrors `planAppChord` in
    /// `src/lib/model/appChords.ts`: same action ids, same RPC shapes,
    /// same empty-target swallow. Focus-changing ops need no explicit
    /// refocus here — the pushed snapshot drives terminal remounts.
    fn dispatch_app_chord(&mut self, action_id: &str, arg: Option<&str>) {
        // `app.settings` (⌘, / Ctrl+, — issue #1605) toggles the
        // settings route from either side: workspace → `#/settings`,
        // settings → `close_settings` back to the last main route.
        // Handled before the Workspace-route early return so the
        // chord works while settings is open.
        if action_id == "app.settings" {
            if matches!(self.router.route(), ShellRoute::Settings { .. }) {
                self.router.close_settings();
            } else {
                self.router.navigate(&Router::settings_hash(None));
            }
            return;
        }
        if self.router.workspace_create_pending() {
            return;
        }
        let route = self.router.route().clone();
        let ShellRoute::Workspace {
            machine: route_machine,
            workspace_id,
        } = route
        else {
            return;
        };
        let machine = route_machine.unwrap_or_else(|| self.shell.machine().to_string());
        let Some(bridge) = self.bridge.as_ref() else {
            return;
        };
        let Some(snapshot) = bridge.snapshots.get(&machine) else {
            return;
        };
        let view =
            state_projections::derive_workspace(Some(snapshot), workspace_id.as_deref());
        match action_id {
            "tab.create" => {
                if let Some(ws) = view.workspace.and_then(|w| w.workspace_id.as_deref()) {
                    // Correlated pending create (issue #1766) — the
                    // strip pill and dedup guard live in the bridge.
                    let _ = bridge.create_tab(&machine, ws);
                }
            }
            "tab.close" => {
                if let Some(id) = view.active_tab.and_then(opt_tab_id) {
                    let _ = bridge.rpc(&machine, "tab.close", json!({ "tab_id": id }));
                }
            }
            "tab.next" | "tab.previous" => {
                if view.tabs.len() >= 2 {
                    if let Some(cur) = view.active_tab.and_then(opt_tab_id) {
                        let i = view
                            .tabs
                            .iter()
                            .copied()
                            .position(|t| opt_tab_id(t) == Some(cur))
                            .unwrap_or(0);
                        let next = if action_id == "tab.next" {
                            (i + 1) % view.tabs.len()
                        } else {
                            (i + view.tabs.len() - 1) % view.tabs.len()
                        };
                        if let Some(id) = view.tabs.get(next).copied().and_then(opt_tab_id) {
                            if id != cur {
                                // Issue #1637: `focus_tab` records the
                                // local intent — the strip repaints
                                // next frame, not after the snapshot.
                                bridge.focus_tab(&machine, id);
                            }
                        }
                    }
                }
            }
            "tab.goto" => {
                let n = arg.and_then(|a| a.parse::<usize>().ok()).unwrap_or(0);
                if let Some(id) = n
                    .checked_sub(1)
                    .and_then(|i| view.tabs.get(i).copied())
                    .and_then(opt_tab_id)
                {
                    bridge.focus_tab(&machine, id);
                }
            }
            "tab.last" => {
                if let Some(id) = view.tabs.last().copied().and_then(opt_tab_id) {
                    bridge.focus_tab(&machine, id);
                }
            }
            "pane.split_right" | "pane.split_down" => {
                // Explicit `target_pane_id` — the pointer/menu contract
                // (workspace.tsx / shell.rs); an implicit target could
                // hit a different pane when the server focus snapshot
                // is stale (issue #1278 review).
                if let Some(id) = view.focused_pane.and_then(opt_pane_id) {
                    let _ = bridge.rpc(
                        &machine,
                        "pane.split",
                        json!({
                            "direction": if action_id == "pane.split_right" { "right" } else { "down" },
                            "target_pane_id": id,
                            "focus": true,
                        }),
                    );
                }
            }
            "pane.close" => {
                if let Some(id) = view.focused_pane.and_then(opt_pane_id) {
                    let _ = bridge.rpc(&machine, "pane.close", json!({ "pane_id": id }));
                }
            }
            "pane.zoom" => {
                if let Some(id) = view.focused_pane.and_then(opt_pane_id) {
                    let _ = bridge.rpc(&machine, "pane.zoom", json!({ "pane_id": id }));
                }
            }
            "pane.cycle" if view.tab_panes.len() >= 2 => {
                if let Some(cur) = view.focused_pane.and_then(opt_pane_id) {
                    let i = view
                        .tab_panes
                        .iter()
                        .copied()
                        .position(|p| opt_pane_id(p) == Some(cur))
                        .unwrap_or(0);
                    let delta: isize = if arg == Some("previous") { -1 } else { 1 };
                    let next = (i as isize + delta + view.tab_panes.len() as isize)
                        % view.tab_panes.len() as isize;
                    if let Some(id) = view
                        .tab_panes
                        .get(next as usize)
                        .copied()
                        .and_then(opt_pane_id)
                    {
                        if id != cur {
                            bridge.focus_pane(&machine, id);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl App for ProductApp {
    /// `ui.custom` paint dispatch — terminal surfaces paint here on
    /// their host-assigned tags (issue #1006).
    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == crate::grain::SIDEBAR_TAG {
            crate::grain::paint(frame, rect, &[]);
        } else if tag == crate::grain::CONTENT_TAG {
            // Tiles under opaque terminal mounts are invisible — skip
            // them so ambient frames don't pay the full-window blend
            // (issue #1180).
            let occluders = self.terminals.grain_occluders();
            crate::grain::paint(frame, rect, &occluders);
        } else if tag == crate::components::sheet::SCRIM_TAG {
            crate::components::sheet::paint_scrim(frame, rect, self.scrim_color);
        } else {
            self.terminals.paint(tag, frame, rect);
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        if !self.first_frame {
            self.first_frame = true;
            crate::startup::mark("view.firstFrame");
            // DPI contract evidence (L1a §5): the display scale factor
            // at first frame, recorded in the smoke's mark stream.
            crate::startup::mark(&format!("window.scale={}", ui.scale_factor()));
            self.start_ticker(ui.waker());
        }
        // `prefers-reduced-motion` sample (issue #1549) — the same
        // per-render OS probe the GPUI leg runs. `theme.motion = 0`
        // collapses every cpui transition to its target. Themes are
        // only re-set on a real toggle: the steady `false` state is
        // already baked by `hoxay-cpui` startup, and test rigs that
        // build a single-theme `Context` must not have their theme
        // pair replaced under them.
        let reduced = crate::motion_a11y::os_reduced_motion();
        let was_reduced = self.motion_reduced.unwrap_or(false);
        self.motion_reduced = Some(reduced);
        if reduced != was_reduced {
            let mut light = crate::story_app::cpui_theme(false);
            let mut dark = crate::story_app::cpui_theme(true);
            if reduced {
                light.motion = 0.0;
                dark.motion = 0.0;
            }
            ui.set_themes(light, dark);
        }
        if self.bridge.is_none() {
            // `BridgeHost::start` marks `bridge.hostStart`, builds the
            // production `ConnectFactory` (local → `ensure_local_server`
            // + socket connectors; others → ssh) and defers `SessionHub::
            // start` to a worker so registry IO never blocks first frame.
            // The producer notify wakes the UI as soon as a server
            // frame lands in the queue — the idle tick only covers
            // cadence-bound work, so inbound latency no longer waits
            // out a poll interval (issue #1171).
            let notify_waker = ui.waker();
            let mut bridge = crate::bridge_host::BridgeHost::start(Some(Arc::new(
                move || notify_waker.wake(),
            )));
            bridge.set_forensics(self.forensics.clone());
            self.terminals.set_forensics(self.forensics.clone());
            self.bridge = Some(bridge);
        }
        self.poll_bridge();

        // ---- global input: chords + palette keystrokes ---------------
        // Snapshot the input fields so the `Ui` borrow ends before
        // render. `input.shortcuts` carries every key press with its
        // modifiers — chord predicates decide what the app owns.
        let (shortcuts, keys, text, preedit) = {
            let input = ui.input();
            (
                input.shortcuts.clone(),
                input.keys.clone(),
                input.text.clone(),
                input.preedit.clone(),
            )
        };
        // Input→paint probe (issue #1603): any input delivered this
        // pass is timestamped; the next `note_render` flushes it as
        // an input-latency sample — the CPUI analogue of the GPUI
        // leg's key/mouse/scroll-wheel `note_input` calls.
        {
            let input = ui.input();
            if !input.shortcuts.is_empty()
                || !input.keys.is_empty()
                || !input.text.is_empty()
                || input.scroll != 0.0
                || input.scroll_x != 0.0
                || input.pressed
                || input.released
                || !input.pointer_edges.is_empty()
            {
                self.forensics.lock().unwrap().note_input();
            }
        }
        let mut app_chord = false;
        // Issue #1605: the settings modal is a dialog, so
        // `popup_owns_input` stays true for its whole lifetime —
        // `/` must still reach the settings nav search. A nested
        // machine dialog keeps its own claim.
        let settings_search_allowed = ui
            .is_dialog_open(crate::settings_view::SETTINGS_DIALOG_KEY)
            && !ui.is_dialog_open(crate::settings_view::MACHINE_DIALOG_KEY);
        for s in &shortcuts {
            if crate::shortcuts::palette_chord(s.key, &s.mods) {
                // ⌘K swaps overlays — two modals never stack (the
                // goto/palette rule extended to help, issue #1287).
                self.help.open = false;
                self.palette_jump = None;
                self.palette.toggle();
                app_chord = true;
            }
            if crate::shortcuts::help_chord(s.key, &s.mods) {
                // mod+/ — the `help` keybind equivalent (issue #1287).
                self.palette.open = false;
                self.help.toggle();
                app_chord = true;
            }
            if crate::shortcuts::sidebar_chord(s.key, &s.mods) {
                self.shell.toggle_sidebar();
                app_chord = true;
            }
            if let Some(direction) = crate::shortcuts::pane_focus_chord(s.key, &s.mods) {
                // WorkspaceCanvas.tsx capture-phase handler:
                // ⌘/Ctrl+Alt+Arrow → `pane.focus_direction` on the
                // focused pane. The DOM guard skips editable targets
                // (the `.ghostty-input` terminal exemption maps to
                // `FocusTarget::Terminal`), open dialogs/menus and the
                // command palette — the palette-open check plus the
                // previous frame's focus probes are those guards here.
                if !self.palette.open
                    && !self.help.open
                    && !self.popup_owns_input
                    && !crate::shortcuts::is_editable_target(self.focus_target)
                {
                    if let Some(bridge) = self.bridge.as_ref() {
                        if let Some((machine, pane_id)) = self.focused_workspace_pane(bridge) {
                            let _ = bridge.rpc(
                                &machine,
                                "pane.focus_direction",
                                serde_json::json!({
                                    "pane_id": pane_id,
                                    "direction": direction,
                                }),
                            );
                            app_chord = true;
                        }
                    }
                }
            }
            if let Some(direction) = crate::shortcuts::pane_resize_chord(s.key, &s.mods) {
                // WorkspaceCanvas.tsx `pane.resize` chord (issue #1264):
                // same editable/overlay guards as pane focus; each press
                // is one herdr `pane.resize` step on the focused pane.
                if !self.palette.open
                    && !self.help.open
                    && !self.popup_owns_input
                    && !crate::shortcuts::is_editable_target(self.focus_target)
                {
                    if let Some(bridge) = self.bridge.as_ref() {
                        if let Some((machine, pane_id)) = self.focused_workspace_pane(bridge) {
                            let _ = bridge.rpc(
                                &machine,
                                "pane.resize",
                                serde_json::json!({
                                    "pane_id": pane_id,
                                    "direction": direction,
                                }),
                            );
                            app_chord = true;
                        }
                    }
                }
            }
            if crate::shortcuts::pane_equalize_chord(s.key, &s.mods) {
                // WorkspaceCanvas.tsx `pane.equalize` chord (issue
                // #1264): synthesizes Ghostty equalize_splits — a
                // correlated `layout.export` fans out per-split
                // `layout.set_split_ratio` calls through the shell's
                // `eqz-` passthrough. Same editable/overlay guards as
                // the resize chord.
                if !self.palette.open
                    && !self.help.open
                    && !self.popup_owns_input
                    && !crate::shortcuts::is_editable_target(self.focus_target)
                {
                    if let Some(bridge) = self.bridge.as_ref() {
                        if let Some((machine, pane_id)) = self.focused_workspace_pane(bridge) {
                            self.shell.pane_equalize.start(bridge, &machine, &pane_id);
                            app_chord = true;
                        }
                    }
                }
            }
            if crate::shortcuts::last_pane_chord(s.key, &s.mods) {
                // WorkspaceCanvas.tsx last-pane chord (issue #1286):
                // `mod`+Backquote → herdr `LastPane` — jump to the
                // pane focused before the current one. Same editable/
                // overlay guards as the direction chords; a missing
                // target falls through like herdr's no-op.
                if !self.palette.open
                    && !self.popup_owns_input
                    && !crate::shortcuts::is_editable_target(self.focus_target)
                {
                    if let Some(bridge) = self.bridge.as_ref() {
                        let machine = self.shell.machine().to_string();
                        if let Some((workspace_id, pane_id)) =
                            bridge.last_pane_target(&machine)
                        {
                            bridge.select_workspace(&machine, &workspace_id, &machine);
                            self.router.navigate(&Router::workspace_hash(
                                &machine,
                                &workspace_id,
                            ));
                            bridge.focus_pane(&machine, &pane_id);
                            app_chord = true;
                        }
                    }
                }
            }
            if crate::shortcuts::find_chord(s.key, &s.mods) {
                // The find chord opens the focused pane's find bar
                // (Electron `setSearchOpen(true)`, issue #1243) and
                // stays out of the pty like the DOM preventDefault.
                app_chord = true;
                if let Some(bridge) = self.bridge.as_ref() {
                    if let Some((machine, pane_id)) = self.focused_workspace_pane(bridge) {
                        let pane_key =
                            crate::terminal_host::TerminalHost::pane_key(&machine, &pane_id);
                        self.terminals.open_find(&pane_key);
                    }
                }
            }
            if let Some(m) = crate::shortcuts::app_chord(s.key, &s.mods) {
                // Registry tab/pane workspace chords (issue #1278) —
                // `planAppChord` parity. Overlays own the keyboard
                // while open (the Electron overlay-open swallow), so
                // the chord is consumed but not dispatched; a matched
                // chord with no reachable target is likewise consumed
                // so ⌘W can never fall through to a window accelerator.
                // The dispatch guard mirrors the Electron editable/
                // dialog contract: popup focus, editable targets and
                // an active IME composition keep their keys. Key
                // repeat cannot be detected — cpui `Input` carries
                // press events only, no repeat flag (terminal/input.rs
                // documents the same gap).
                // Issue #1605: the settings surface is itself a modal
                // dialog, so `popup_owns_input` is always true on its
                // route — but `app.settings` (⌘,) must still toggle it
                // closed, matching `dispatch_app_chord`'s contract.
                let settings_modal = matches!(self.router.route(), ShellRoute::Settings { .. })
                    && ui.is_dialog_open(crate::settings_view::SETTINGS_DIALOG_KEY);
                if !self.palette.open
                    && !self.help.open
                    && (!self.popup_owns_input
                        || (settings_modal && m.action_id == "app.settings"))
                    && !crate::shortcuts::is_editable_target(self.focus_target)
                    && preedit.is_empty()
                {
                    self.dispatch_app_chord(&m.action_id, m.arg.as_deref());
                }
                app_chord = true;
            }
            if crate::shortcuts::settings_search_chord(s.key, &s.mods) {
                // `settings.search` (`/`, issue #1605) — focuses the
                // settings nav search. Only consumed on the settings
                // route; everywhere else `/` falls through to the
                // focused surface like the DOM handler.
                if matches!(self.router.route(), ShellRoute::Settings { .. })
                    && !self.palette.open
                    && !self.help.open
                    && (!self.popup_owns_input || settings_search_allowed)
                    && !crate::shortcuts::is_editable_target(self.focus_target)
                {
                    self.shell.settings_view().request_search_focus();
                    app_chord = true;
                }
            }
        }
        // Suppression uses the overlay state at frame start: a key that
        // closes help/palette inside `handle_input` (Escape) must not
        // leak into the focused terminal on the same frame — the same
        // frame-start rule `overlay_open` applies to the pointer.
        // Issue #1605: the settings modal is a dialog, so it joins the
        // overlay set — keys/pointer/scroll stay out of the workspace
        // terminal mounted beneath the scrim.
        let overlay_open = self.palette.open
            || self.help.open
            || ui.is_dialog_open(crate::settings_view::SETTINGS_DIALOG_KEY);
        if !overlay_open
            && !app_chord
            && !self.popup_owns_input
            && !ui.input().pressed
            && preedit.is_empty()
            && self.bridge.is_some()
            && shortcuts.iter().any(|s| {
                crate::shortcuts::sidebar_search_chord(s.key, &s.mods, self.focus_target)
            })
        {
            self.shell.focus_sidebar_search();
        }
        self.help.handle_input(&keys, &text);
        // Escape leaves the settings route (issue #1605) — the modal's
        // close affordance alongside the header button and the ⌘,
        // toggle. Editable focus keeps its own Escape semantics (a
        // settings text field clears/blurs instead), matching the
        // overlay guard contract the chords apply.
        if matches!(self.router.route(), ShellRoute::Settings { .. })
            && keys.contains(&Key::Escape)
            && !self.palette.open
            && !self.help.open
            && !self.popup_owns_input
            && !crate::shortcuts::is_editable_target(self.focus_target)
        {
            self.router.close_settings();
        }
        self.terminals.suppress_input =
            overlay_open || self.palette.open || self.help.open || app_chord;
        self.terminals.modal_owns_input = overlay_open || self.palette.open || self.help.open;

        self.terminals.apply_window_appearance(ui, self.shell.appearance_mode());
        let theme = ui.theme();
        self.scrim_color = theme.background.alpha(0.60);
        let mut bridge = self.bridge.as_mut();
        let mut rendered = None;

        // Root stack: body first, palette overlay last so it paints
        // and hit-tests on top. No full-width topbar — the contract's
        // 52px header rows live inside the sidebar and content
        // regions (`docs/design/cpui/app-shell-layout.md` §1).
        ui.stack().fill().children(|ui| {
            // `surface-grain` parity: the canonical `SidebarInset`
            // layers the same turbulence tile over `bg-background`;
            // paint it under the whole body so header/gap areas match
            // while opaque surfaces (sidebar, terminals, panels)
            // cover it exactly like the web render.
            ui.stack()
                .fill()
                .bg(theme.background)
                .text_color(theme.foreground)
                .children(|ui| {
                    if theme.is_dark() {
                        ui.custom(
                            crate::grain::CONTENT_TAG,
                            cpui::Sizing::FILL,
                            cpui::Sizing::FILL,
                            // The tile is static; theme and size changes already redraw it.
                            cpui::CustomOptions::new().revision(0),
                        );
                    }
                    ui.column().fill().children(|ui| {
                    // Body: composed shell (#1006) — sidebar + canvas
                    // driven by live bridge snapshots once the host is
                    // up; honest empty states before the first snapshot.
                    match bridge.as_mut() {
                        Some(bridge) => {
                            rendered = self.shell.render(
                                ui,
                                bridge,
                                &mut self.router,
                                &mut self.terminals,
                            );
                        }
                        None => {
                            ui.row().w_fill().h_fill().p(24.0).children(|ui| {
                                ui.text("Starting bridge…")
                                    .text_sm()
                                    .text_color(theme.muted_foreground);
                            });
                        }
                    }
                    });
                });

            // Command palette overlay — actions come from the same
            // live snapshot the sidebar renders.
            let actions = if self.palette.open && !self.palette.is_goto() {
                bridge.as_ref().map(|bridge| {
                    crate::palette::PaletteState::actions(bridge, &self.shell, ui.is_fullscreen())
                }).unwrap_or_default()
            } else {
                Vec::new()
            };
            let rows = if self.palette.is_goto() {
                bridge.as_ref().map(|bridge| crate::palette::goto_rows(bridge, &self.shell))
                    .unwrap_or_default()
            } else {
                crate::palette::GotoTargets::default()
            };
            // Release a closing help dialog before opening the palette,
            // so the new dialog saves the underlying control as its
            // return target rather than the outgoing help editor.
            if !self.help.open {
                crate::help::help_overlay(ui, &mut self.help);
            }
            let shown = crate::palette::palette_overlay(ui, &mut self.palette, &actions, &rows);
            if let (true, Some(shell)) = (shown, &mut rendered) {
                let kind = if self.palette.is_goto() {
                    crate::startup::CaptureOverlayKind::GoTo
                } else {
                    crate::startup::CaptureOverlayKind::CommandPalette
                };
                shell.overlay(kind, None, None);
            }

            // Palette teardown precedes opening help for the reverse
            // transition, preserving the same underlying focus target.
            let shown = self.help.open && crate::help::help_overlay(ui, &mut self.help);
            if let (true, Some(shell)) = (shown, &mut rendered) {
                shell.overlay(crate::startup::CaptureOverlayKind::KeyboardHelp, None, None);
            }
        });
        self.shell.finish_capture(theme.is_dark(), rendered);

        // Declare this frame's effective machine — after `shell.ui`
        // resolved it (route → sidebar pick → registry → `"local"`).
        self.declare_machine();

        if let Some(target) = self.palette.take_goto() {
            if let Some(bridge) = self.bridge.as_ref() {
                self.palette_jump = crate::palette::PaletteJump::start_goto(target, bridge, &mut self.router);
            }
        }

        // Dispatch after rendering so the palette releases focus first.
        let mut fullscreen_request = None;
        if let Some(action) = self.palette.take_pending() {
            self.palette_jump = None;
            match &action.run {
                crate::palette::PaletteRun::Panel { surface } => {
                    if let Some(bridge) = self.bridge.as_mut() {
                        let machine = self.shell.machine().to_string();
                        let ws = bridge
                            .snapshots
                            .get(&machine)
                            .and_then(|s| s.focused_workspace_id.clone())
                            .unwrap_or_default();
                        let scope =
                            crate::right_panel::scope_key(&machine, &ws);
                        self.shell.panel.store.open_surface(&scope, surface.clone());
                        self.shell.panel.store.set_panel_open(&scope, true);
                    }
                }
                // "Keyboard shortcuts" palette row (issue #1287) —
                // opens the help overlay the mod+/ chord toggles.
                crate::palette::PaletteRun::Help => {
                    self.help.toggle();
                }
                crate::palette::PaletteRun::ToggleSidebar => self.shell.toggle_sidebar(),
                crate::palette::PaletteRun::SetFullscreen(enabled) => {
                    fullscreen_request = Some(*enabled);
                }
                crate::palette::PaletteRun::Machine { machine } => {
                    if let Some(bridge) = self.bridge.as_ref() {
                        self.palette_jump = crate::palette::PaletteJump::start(
                            machine.clone(), bridge, &mut self.router,
                        );
                    }
                }
                _ => {
                    if let Some(bridge) = self.bridge.as_mut() {
                        crate::palette::run_action(&action, bridge, &mut self.router, self.shell.machine());
                    }
                }
            }
        }

        if cfg!(windows) {
            if let Some(request) = self.maximized_fullscreen.update(
                ui.is_fullscreen(),
                ui.is_maximized(),
                fullscreen_request,
            ) {
                match request {
                    WindowRequest::ToggleMaximized => ui.toggle_maximized(),
                    WindowRequest::Fullscreen(enabled) => ui.set_fullscreen(enabled),
                }
                ui.request_repaint();
            }
        }

        // Capture this frame's focus classification for next frame's
        // chord guard — the `editables`/`menu_items`/`modal` registries
        // only fill while the widgets above painted. The same latch
        // feeds `TerminalHost`: its `frame` pass runs mid-render before
        // the find bar's input re-registers, so the live
        // `Ui::focused_text` there can never see it (issue #1016).
        let focused_text = ui.focused_text();
        self.terminals.set_focused_text(focused_text);
        self.focus_target = if focused_text {
            crate::shortcuts::FocusTarget::EditableText
        } else if self.terminals.focused().is_some() {
            crate::shortcuts::FocusTarget::Terminal
        } else {
            crate::shortcuts::FocusTarget::Other
        };
        // Issue #1605: an open settings dialog owns input even while
        // nothing inside it holds focus (a panel click can leave
        // `focused_in_popup` false) — workspace chords behind the modal
        // stay suppressed for the dialog's whole lifetime.
        self.popup_owns_input = ui.focused_in_popup()
            || self.terminals.overlay_open
            || ui.is_dialog_open(crate::settings_view::SETTINGS_DIALOG_KEY);
    }

    /// Stop the UI-tick waker thread when the window closes — `App`
    /// exits after the last `close_requested` returns true.
    fn close_requested(&mut self, _window: Window) -> bool {
        if let Some(flag) = &self.ticker {
            flag.store(false, Ordering::Relaxed);
        }
        true
    }
}

impl Default for ProductApp {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "machines_tests.rs"]
mod machines_tests;
#[cfg(test)]
#[path = "git_tests.rs"]
mod git_tests;
#[cfg(test)]
#[path = "projects_tests.rs"]
mod projects_tests;
#[cfg(test)]
#[path = "sessions_tests.rs"]
mod sessions_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::accesskit::Role;
    use cpui::{Context, Offscreen, Shortcut};

    #[test]
    fn tab_menu_blocks_sidebar_search_until_dismissed() {
        let fonts = crate::tokens::product_fonts();
        let mut bridge = crate::bridge_host::BridgeHost::isolated_for_test();
        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "active_tab_id": "t1" }],
            "tabs": [{ "workspace_id": "w1", "tab_id": "t1", "label": "Fixture tab" }]
        })).unwrap();
        bridge.snapshots.insert("local".into(), snapshot);
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(bridge);
        app.router.navigate(&Router::workspace_hash("local", "w1"));
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(960.0, 620.0, 1.0, &fonts).unwrap();
        cx.frame(&mut window, &mut app);

        let tree = cx.accessibility();
        let (search_id, _) = tree.nodes.iter()
            .find(|(_, node)| node.role() == Role::TextInput && node.placeholder() == Some("Search"))
            .expect("sidebar search");
        let tab = tree.nodes.iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Fixture tab"))
            .expect("workspace tab").1.bounds().unwrap();
        cx.inject_input(|input| {
            input.pointer = Some((tab.x0 as f32 + 4.0, tab.y0 as f32 + 4.0));
            input.secondary = true;
        });
        cx.frame(&mut window, &mut app);
        let menu_open = |cx: &Context| cx.accessibility().nodes.iter()
            .any(|(_, node)| node.role() == Role::Menu);
        assert!(menu_open(&cx));
        assert_eq!(app.focus_target, crate::shortcuts::FocusTarget::Other);
        let tree_after_open = cx.accessibility();
        assert!(!tree_after_open.nodes.iter().any(|(id, node)| {
            *id == tree_after_open.focus && node.role() == Role::MenuItem
        }));

        let slash = |cx: &mut Context| cx.inject_input(|input| {
            input.shortcuts.push(Shortcut::new('/'));
            input.text.push('/');
        });
        slash(&mut cx);
        cx.frame(&mut window, &mut app);
        assert!(menu_open(&cx));
        assert_ne!(cx.accessibility().focus, *search_id, "search must not take focus from an open tab menu");

        cx.inject_input(|input| input.keys.push(cpui::Key::Escape));
        cx.frame(&mut window, &mut app);
        assert!(!menu_open(&cx));
        slash(&mut cx);
        cx.frame(&mut window, &mut app);
        assert_eq!(cx.accessibility().focus, *search_id, "search is available after dismissing the menu");
    }

    #[test]
    fn command_palette_owns_the_editor_and_restores_sidebar_focus() {
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(crate::bridge_host::BridgeHost::isolated_for_test());
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(960.0, 620.0, 1.0, &fonts).unwrap();

        for _ in 0..3 {
            cx.frame(&mut window, &mut app);
        }
        let sidebar = cx.accessibility().nodes.into_iter()
            .find_map(|(id, node)| (node.role() == Role::TextInput && node.placeholder() == Some("Search")).then_some(id))
            .expect("sidebar query");
        cx.inject_input(|input| {
            input.shortcuts.push(Shortcut::new('/'));
            input.text.push('/');
        });
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert_eq!(cx.accessibility().focus, sidebar);
        cx.inject_input(|input| input.text.push_str("kept"));
        cx.frame(&mut window, &mut app);
        let sidebar_value = |cx: &Context| {
            cx.accessibility().nodes.into_iter().find_map(|(id, node)| {
                (id == sidebar && node.role() == Role::TextInput)
                    .then(|| node.value().unwrap_or("").to_owned())
            })
        };
        assert_eq!(sidebar_value(&cx).as_deref(), Some("kept"));

        cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.text.push_str("termina"));
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert!(sidebar_value(&cx).is_none(), "the modal excludes the background editor");

        let editor = cx.accessibility().focus;
        assert_ne!(editor, sidebar, "the palette owns the keyboard focus");
        let query_value = |cx: &Context| {
            cx.accessibility().nodes.into_iter().find_map(|(id, node)| {
                (id == editor && node.role() == Role::TextInput)
                    .then(|| node.value().unwrap_or("").to_owned())
            })
        };
        assert_eq!(query_value(&cx).as_deref(), Some("termina"));
        cx.inject_input(|input| input.keys.push(cpui::Key::Left));
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.keys.push(cpui::Key::Up));
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.preedit.push('補'));
        cx.frame(&mut window, &mut app);
        assert_eq!(query_value(&cx).as_deref(), Some("termina"), "preedit does not replace the committed query");
        cx.inject_input(|input| {
            input.preedit.clear();
            input.text.push('x');
        });
        cx.frame(&mut window, &mut app);
        assert_eq!(query_value(&cx).as_deref(), Some("terminxa"), "navigation arrows leave the editing caret in place");

        cx.inject_input(|input| input.keys.push(cpui::Key::Escape));
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert_eq!(cx.accessibility().focus, sidebar);
        assert_eq!(sidebar_value(&cx).as_deref(), Some("kept"), "palette typing never reaches the sidebar");

        cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        cx.frame(&mut window, &mut app);
        assert_ne!(cx.accessibility().focus, sidebar);
        cx.inject_input(|input| {
            input.pointer = Some((5.0, 150.0));
            input.pressed = true;
            input.down = true;
        });
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| {
            input.released = true;
            input.down = false;
        });
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert_eq!(cx.accessibility().focus, sidebar, "the scrim also restores focus");
        assert_eq!(sidebar_value(&cx).as_deref(), Some("kept"));
    }

    #[test]
    fn fullscreen_restores_maximized_once_after_palette_or_caption_exit() {
        use WindowRequest::{Fullscreen, ToggleMaximized};

        for palette_exit in [true, false] {
            let mut state = MaximizedFullscreen::Idle;
            assert_eq!(state.update(false, true, Some(true)), Some(ToggleMaximized));
            assert_eq!(state.update(false, true, None), None, "same-frame rebuild");
            assert_eq!(state.update(false, false, None), Some(Fullscreen(true)));
            assert_eq!(state.update(false, false, None), None, "await host entry");
            assert_eq!(state.update(true, false, None), None);
            if palette_exit {
                assert_eq!(
                    state.update(true, false, Some(false)),
                    Some(Fullscreen(false))
                );
            }
            assert_eq!(state.update(true, false, None), None, "await host exit");
            assert_eq!(state.update(false, false, None), Some(ToggleMaximized));
            assert_eq!(state.update(false, false, None), None);
            assert_eq!(state.update(false, true, None), None);
        }
    }

    #[test]
    fn fullscreen_from_normal_leaves_placement_to_the_window_host() {
        let mut state = MaximizedFullscreen::Idle;
        assert_eq!(
            state.update(false, false, Some(true)),
            Some(WindowRequest::Fullscreen(true))
        );
        assert_eq!(
            state.update(true, false, Some(false)),
            Some(WindowRequest::Fullscreen(false))
        );
        assert_eq!(state.update(false, false, None), None);
    }

    #[test]
    fn command_palette_fullscreen_is_windows_only_and_preserves_pane_input() {
        let fonts = crate::tokens::product_fonts();
        let mut bridge = BridgeHost::isolated_for_test();
        let frames = bridge.record_client_frames();
        bridge.machines[0].status = Some("online".into());
        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "active_tab_id": "t1" }],
            "tabs": [{ "workspace_id": "w1", "tab_id": "t1" }],
            "panes": [{ "pane_id": "p1", "tab_id": "t1", "focused": true }]
        }))
        .unwrap();
        bridge.snapshots.insert("local".into(), snapshot);
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(bridge);
        app.router.navigate(&Router::workspace_hash("local", "w1"));
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(960.0, 620.0, 1.0, &fonts).unwrap();
        let pane = crate::terminal_host::TerminalHost::pane_key("local", "p1");
        cx.frame(&mut window, &mut app);
        assert_eq!(app.terminals.focused(), Some(pane.as_str()));

        for (fullscreen, label) in [(false, "Enter Full Screen"), (true, "Exit Full Screen")] {
            cx.set_window_fullscreen(fullscreen);
            cx.inject_input(|input| input.shortcuts.push(Shortcut::new('k').ctrl()));
            cx.frame(&mut window, &mut app);
            cx.inject_input(|input| input.text.push_str("fullscreen"));
            cx.frame(&mut window, &mut app);
            assert!(app.palette.open && app.terminals.suppress_input);
            let rows: Vec<_> = cx
                .accessibility()
                .nodes
                .into_iter()
                .filter(|(_, node)| node.role() == Role::ListBoxOption)
                .filter_map(|(_, node)| node.label().map(str::to_owned))
                .collect();
            if cfg!(windows) {
                assert_eq!(rows, [label]);
                cx.inject_input(|input| input.keys.push(Key::Enter));
            } else {
                assert!(rows.is_empty());
                cx.inject_input(|input| input.keys.push(Key::Escape));
            }
            let output = cx.frame(&mut window, &mut app);
            assert_eq!(output.fullscreen, cfg!(windows).then_some(!fullscreen));
            assert!(!output.toggle_maximized);
            cx.frame(&mut window, &mut app);
            assert!(!app.palette.open && !app.terminals.suppress_input);
            assert_eq!(app.terminals.focused(), Some(pane.as_str()));
        }
        assert!(!frames
            .borrow()
            .iter()
            .any(|frame| matches!(frame, protocol_codec::ClientFrame::TerminalInput { .. })));
        cx.set_window_fullscreen(false);
        cx.inject_input(|input| {
            input.shortcuts.push(Shortcut::new(Key::F11));
            input.keys.push(Key::F11);
        });
        let output = cx.frame(&mut window, &mut app);
        assert_eq!(output.fullscreen, None);
        assert!(
            !app.terminals.suppress_input,
            "F11 stays available to the pane"
        );
    }

    #[test]
    fn command_palette_lists_shell_actions_and_live_remote_workspaces() {
        let fonts = crate::tokens::product_fonts();
        let forensics = Arc::new(Mutex::new(Forensics::new(None)));
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            forensics.clone(),
        );
        app.first_frame = true;
        let mut bridge = crate::bridge_host::BridgeHost::isolated_for_test();
        let observed_frames = bridge.record_client_frames();
        bridge.set_forensics(forensics.clone());
        bridge.machines = serde_json::from_value(json!([
            { "id": "local", "label": "Local", "status": "online" },
            { "id": "lab", "label": "Lab", "status": "online" },
            { "id": "old", "label": "Archive", "status": "disabled", "enabled": false }
        ])).unwrap();
        let snapshot = |workspaces| serde_json::from_value(json!({ "workspaces": workspaces })).unwrap();
        bridge.snapshots.insert("lab".into(), snapshot(json!([
            { "workspace_id": "herdr", "label": "herdr" },
            { "workspace_id": "win-build", "label": "win-build" }
        ])));
        bridge.snapshots.insert("old".into(), snapshot(json!([
            { "workspace_id": "stale", "label": "Stale workspace" }
        ])));
        app.bridge = Some(bridge);

        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        let open = |cx: &mut Context| cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        let options = |cx: &Context| {
            let mut rows: Vec<_> = cx.accessibility().nodes.into_iter().filter_map(|(_, node)| {
                if node.role() != Role::ListBoxOption {
                    return None;
                }
                Some((node.bounds()?.y0, node.label()?.to_owned()))
            }).collect();
            rows.sort_by(|a, b| a.0.total_cmp(&b.0));
            rows.into_iter().map(|(_, label)| label).collect::<Vec<_>>()
        };
        cx.frame(&mut window, &mut app);
        open(&mut cx);
        cx.frame(&mut window, &mut app);
        assert_eq!(&options(&cx)[..4], [
            "New workspace", "Toggle sidebar", "Open settings", "Go to workspace, tab or pane…",
        ]);

        cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
        cx.frame(&mut window, &mut app);
        // The forensics `pendingRpcs` dump is capped at the oldest
        // entries, and surface auto-ensure fills it before this pick —
        // assert on the recorded client frames instead. Issue #1604:
        // `workspace.create` defers until the machine session is live;
        // `isolated_for_test` has no connect factory, so the observable
        // contract here is `machine_connect` + the pending create.
        let connects: Vec<_> = observed_frames.borrow().iter().filter_map(|frame| match frame {
            protocol_codec::ClientFrame::MachineConnect { machine, .. } => {
                Some(machine.clone())
            }
            _ => None,
        }).collect();
        assert_eq!(connects, ["local".to_string()]);
        assert!(
            app.bridge.as_ref().unwrap().has_pending_workspace_create("local"),
            "New workspace must queue the create until the session lands"
        );

        open(&mut cx);
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.keys.push(cpui::Key::Down));
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert!(!cx.accessibility().nodes.iter().any(|(_, node)| node.placeholder() == Some("Search")));

        open(&mut cx);
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.text.push_str("lab"));
        cx.frame(&mut window, &mut app);
        assert_eq!(options(&cx), ["herdr — Lab", "win-build — Lab", "Machine: Lab"]);
        capture_palette_evidence(&window, "lab-results", true, 1.0);
        cx.inject_input(|input| input.keys.push(cpui::Key::Down));
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
        cx.frame(&mut window, &mut app);
        assert_eq!(app.router.route(), &crate::router::ShellRoute::Workspace {
            machine: Some("lab".into()),
            workspace_id: Some("win-build".into()),
        });
        let focus: Vec<_> = observed_frames.borrow().iter().filter_map(|frame| match frame {
            protocol_codec::ClientFrame::Rpc { method, machine, .. } if method == "workspace.focus" => {
                Some(machine.clone().unwrap_or_else(|| "local".into()))
            }
            _ => None,
        }).collect();
        assert_eq!(focus, ["lab".to_string()]);

        open(&mut cx);
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.text.push_str("archive"));
        cx.frame(&mut window, &mut app);
        assert_eq!(options(&cx), ["Machine: Archive"]);
        cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
        cx.frame(&mut window, &mut app);
        assert_eq!(app.router.current_hash(), "#/settings/connections");
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires an isolated herdr fixture declared in HOXAY_DEVICE_MENU_LIVE_SESSION"]
    fn command_palette_connects_and_reads_a_live_machine() {
        use herdr_bridge::client_session::{ClientSession, ConnectFactory, SessionHubOptions};
        use herdr_bridge::io::SocketConnector;
        use herdr_bridge::machines::SavedMachine;

        const MACHINE: &str = "palette-lab";
        let fixture = herdr_bridge::live_guard::admit_live_session("HOXAY_DEVICE_MENU_LIVE_SESSION")
            .expect("isolated palette fixture admission")
            .expect("set HOXAY_DEVICE_MENU_LIVE_SESSION");
        for key in ["HERDR_SOCKET", "HERDR_SOCKET_PATH"] {
            assert_eq!(std::env::var_os(key).as_deref(), Some(fixture.socket.as_os_str()));
        }
        let api = fixture.socket;
        let client = fixture.session_dir.join("herdr-client.sock");
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let fixture_connections = connections.clone();
        let connect: ConnectFactory = Arc::new(move |id, detail, send| {
            if id != MACHINE {
                return Err(herdr_bridge::HerdrError {
                    code: "fixture_only".into(),
                    message: "only the isolated fixture can connect".into(),
                    fields: None,
                });
            }
            fixture_connections.fetch_add(1, Ordering::Relaxed);
            ClientSession::start(
                Arc::new(SocketConnector::new(api.to_string_lossy().into_owned())),
                Arc::new(SocketConnector::new(client.to_string_lossy().into_owned())),
                id.to_string(), detail, send,
            )
        });
        let machines = Arc::new(move || vec![SavedMachine {
            id: MACHINE.into(), label: "Lab".into(), target: "fixture".into(),
            session: fixture.session.clone(), enabled: true,
        }]);
        let mut bridge = crate::bridge_host::BridgeHost::with_test_hub(SessionHubOptions {
            connect: Some(connect),
            list_machines: Some(machines),
            run_herdr: Some(Arc::new(|_, _| panic!("fixture cannot modify the registry"))),
            ..Default::default()
        });
        let forensics = Arc::new(Mutex::new(Forensics::new(None)));
        bridge.set_forensics(forensics.clone());
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(), crate::shell::ShellView::new_for_test(), forensics.clone(),
        );
        app.first_frame = true;
        app.router.navigate("#/w/local/hold");
        app.bridge = Some(bridge);
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        cx.frame(&mut window, &mut app);
        assert!(!app.bridge.as_ref().unwrap().has_session(MACHINE));

        for expected in [1, 2] {
            let origin = app.router.current_hash().to_string();
            cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
            cx.frame(&mut window, &mut app);
            cx.inject_input(|input| input.text.push_str("Machine: Lab"));
            cx.frame(&mut window, &mut app);
            assert!(cx.accessibility().nodes.iter().any(|(_, node)|
                node.role() == Role::ListBoxOption && node.label() == Some("Machine: Lab")));
            cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
            cx.frame(&mut window, &mut app);
            assert_eq!(app.router.current_hash(), origin);
            assert!(app.palette_jump.is_some());

            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                cx.frame(&mut window, &mut app);
                if forensics.lock().unwrap().perf_snapshot().rpc_totals.get("workspace.focus") == Some(&expected) {
                    break;
                }
                assert!(Instant::now() < deadline, "route={} rpc={:?} errors={:?}",
                    app.router.current_hash(), forensics.lock().unwrap().perf_snapshot().rpc_totals,
                    app.bridge.as_ref().unwrap().machine_errors);
                std::thread::sleep(Duration::from_millis(16));
            }
        }
        let bridge = app.bridge.as_ref().unwrap();
        let snapshot = &bridge.snapshots[MACHINE];
        let workspace = snapshot.focused_workspace_id.as_deref().expect("live workspace id");
        assert_eq!(app.router.current_hash(), Router::workspace_hash(MACHINE, workspace));
        assert!(snapshot.workspaces.as_ref().unwrap().iter().any(|value|
            value.workspace_id.as_deref() == Some(workspace) && value.label.as_deref() == Some("Device menu workspace")));
        let rpc = forensics.lock().unwrap().perf_snapshot().rpc_totals;
        assert_eq!(rpc.get("session.snapshot"), Some(&2));
        assert_eq!(rpc.get("workspace.focus"), Some(&2));
        assert_eq!(connections.load(Ordering::Relaxed), 1, "the second selection reuses the session");
        eprintln!("Machine: Lab → {} (two live reads, two focus requests, one connection)",
            app.router.current_hash());

        for (index, (query, method)) in [
            ("Earlier workspace", "workspace.focus"),
            ("Jump tab", "tab.focus"),
            ("Jump terminal", "pane.focus"),
        ].into_iter().enumerate() {
            let snapshot = &app.bridge.as_ref().unwrap().snapshots[MACHINE];
            if method == "pane.focus" {
                assert!(snapshot.panes.iter().flatten().any(|pane|
                    pane.pane_id == snapshot.focused_pane_id && pane.label.as_deref() != Some(query)));
            }
            if method == "tab.focus" {
                let active = snapshot.workspaces.iter().flatten()
                    .find(|workspace| workspace.workspace_id.as_deref() == Some("w2"))
                    .and_then(|workspace| workspace.active_tab_id.as_ref());
                let target = snapshot.tabs.iter().flatten()
                    .find(|tab| tab.label.as_deref() == Some(query))
                    .and_then(|tab| tab.tab_id.as_ref());
                assert!(active.is_some() && target.is_some() && active != target);
            }
            cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
            cx.frame(&mut window, &mut app);
            cx.inject_input(|input| input.text.push_str("Go to workspace, tab"));
            cx.frame(&mut window, &mut app);
            cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
            cx.frame(&mut window, &mut app);
            assert!(app.palette.is_goto());
            if index > 0 {
                cx.inject_input(|input| input.keys.push(cpui::Key::SelectAll));
                cx.frame(&mut window, &mut app);
            }
            cx.inject_input(|input| input.text.push_str(query));
            cx.frame(&mut window, &mut app);
            let mut options: Vec<_> = cx.accessibility().nodes.into_iter().filter_map(|(_, node)| {
                if node.role() != Role::ListBoxOption {
                    return None;
                }
                Some((node.bounds()?.y0, node.label()?.to_owned()))
            }).collect();
            options.sort_by(|a, b| a.0.total_cmp(&b.0));
            let index_of_target = options.iter().position(|(_, label)| label.starts_with(query))
                .unwrap_or_else(|| panic!("missing Go To result for {query}: {options:?}"));
            for _ in 0..index_of_target {
                cx.inject_input(|input| input.keys.push(cpui::Key::Down));
                cx.frame(&mut window, &mut app);
            }
            cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
            cx.frame(&mut window, &mut app);
            let expected_workspace_focus = 3 + index as u64;
            let expected_workspace = if index == 0 { "w1" } else { "w2" };
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                cx.frame(&mut window, &mut app);
                let rpc = forensics.lock().unwrap().perf_snapshot().rpc_totals;
                let snapshot = &app.bridge.as_ref().unwrap().snapshots[MACHINE];
                let focused = snapshot.focused_workspace_id.as_deref() == Some(expected_workspace)
                    && match method {
                        "tab.focus" => snapshot.tabs.iter().flatten().any(|tab|
                            tab.tab_id == snapshot.focused_tab_id && tab.label.as_deref() == Some(query)),
                        "pane.focus" => snapshot.panes.iter().flatten().any(|pane|
                            pane.pane_id == snapshot.focused_pane_id && pane.label.as_deref() == Some(query)),
                        _ => true,
                    };
                if rpc.get("workspace.focus") == Some(&expected_workspace_focus)
                    && (method == "workspace.focus" || rpc.get(method) == Some(&1)) && focused {
                    break;
                }
                assert!(Instant::now() < deadline, "Go To {query}: {} {rpc:?}", app.router.current_hash());
                std::thread::sleep(Duration::from_millis(16));
            }
            assert_eq!(app.router.current_hash(), Router::workspace_hash(MACHINE, expected_workspace));
            eprintln!("Go To {query} → {} ({method}, option {})", app.router.current_hash(), index_of_target + 1);
        }
    }

    #[test]
    fn command_palette_opens_goto_and_keeps_status_results_on_the_matching_machine() {
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(), crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        let mut bridge = crate::bridge_host::BridgeHost::isolated_for_test();
        bridge.machines = serde_json::from_value(json!([
            { "id": "local", "label": "Local", "status": "online" },
            { "id": "lab", "label": "Lab", "status": "online" },
            { "id": "archive", "label": "Archive", "status": "offline" }
        ])).unwrap();
        for (machine, workspace, tab, pane, status) in [
            ("local", "Home", "Compile", "Fix client", "working"),
            ("lab", "Lab workspace", "Build tab", "Fix renderer", "blocked"),
            ("archive", "Archive", "Gone", "Fix legacy", "blocked"),
        ] {
            bridge.snapshots.insert(machine.into(), serde_json::from_value(json!({
                "workspaces": [{ "workspace_id": "w1", "label": workspace }],
                "tabs": [{ "workspace_id": "w1", "tab_id": "t1", "label": tab }],
                "panes": [{ "workspace_id": "w1", "tab_id": "t1", "pane_id": "p1", "label": pane }],
                "agents": [{ "workspace_id": "w1", "pane_id": "p1", "agent": "claude", "agent_status": status }],
            })).unwrap());
        }
        app.bridge = Some(bridge);
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        cx.frame(&mut window, &mut app);
        let open = |cx: &mut Context| cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        let press = |cx: &mut Context, key| cx.inject_input(|input| input.keys.push(key));
        open(&mut cx);
        cx.frame(&mut window, &mut app);
        capture_palette_evidence(&window, "goto-entry", true, 1.0);
        for _ in 0..3 {
            press(&mut cx, cpui::Key::Down);
            cx.frame(&mut window, &mut app);
        }
        press(&mut cx, cpui::Key::Enter);
        cx.frame(&mut window, &mut app);
        assert!(app.palette.is_goto());
        assert!(cx.accessibility().nodes.iter().any(|(id, node)| {
            *id == cx.accessibility().focus && node.role() == Role::TextInput
                && node.placeholder().is_some_and(|value| value.starts_with("Go to workspace"))
        }));
        cx.inject_input(|input| input.text.push_str("blocked fix"));
        cx.frame(&mut window, &mut app);
        let mut options: Vec<_> = cx.accessibility().nodes.into_iter().filter_map(|(_, node)| {
            (node.role() == Role::ListBoxOption).then(|| node.label().unwrap_or_default().to_owned())
        }).collect();
        options.sort();
        assert_eq!(options, ["Build tab", "Fix renderer", "Lab workspace"]);
        capture_palette_evidence(&window, "goto-status", true, 1.0);
        cx.inject_input(|input| input.text.push_str(" nowhere"));
        cx.frame(&mut window, &mut app);
        press(&mut cx, cpui::Key::Enter);
        cx.frame(&mut window, &mut app);
        assert!(app.palette.is_goto());
        assert!(cx.accessibility().nodes.iter().any(|(_, node)| {
            node.value().or_else(|| node.label()) == Some("No matches.")
        }));
        press(&mut cx, cpui::Key::Escape);
        cx.frame(&mut window, &mut app);
        assert!(!app.palette.open);
        assert!(app.palette_jump.is_none());
    }

    #[test]
    fn command_palette_reveals_keyboard_selection_in_a_long_result_list() {
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(), crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        let mut bridge = crate::bridge_host::BridgeHost::isolated_for_test();
        bridge.machines = serde_json::from_value(json!([
            { "id": "local", "label": "Local", "status": "online" }
        ])).unwrap();
        let workspaces: Vec<_> = (1..=30).map(|n| json!({
            "workspace_id": format!("w{n}"), "label": format!("Fixture Project {n:02}"),
        })).collect();
        bridge.snapshots.insert("local".into(), serde_json::from_value(json!({
            "workspaces": workspaces,
        })).unwrap());
        app.bridge = Some(bridge);
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap();
        let open = |cx: &mut Context| cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        let press = |cx: &mut Context, key| cx.inject_input(|input| input.keys.push(key));
        let row = |cx: &Context, label: &str| cx.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == Role::ListBoxOption && node.label() == Some(label)).then(|| node.bounds()).flatten()
        });
        let visible = |cx: &Context, label: &str| {
            row(cx, label).is_some_and(|bounds| bounds.y0 >= 137.0 && bounds.y1 <= 549.0)
        };
        cx.frame(&mut window, &mut app);
        open(&mut cx);
        cx.frame(&mut window, &mut app);
        press(&mut cx, cpui::Key::Up);
        cx.frame(&mut window, &mut app);
        capture_palette_evidence(&window, "scroll-default-wrap", true, 1.0);
        assert!(visible(&cx, "Machine: Local"), "the wrapped default selection is visible");

        cx.inject_input(|input| input.text.push_str("Fixture Project"));
        cx.frame(&mut window, &mut app);
        assert!(visible(&cx, "Fixture Project 01"), "editing reveals the new first result");
        for _ in 0..15 {
            press(&mut cx, cpui::Key::Down);
            cx.frame(&mut window, &mut app);
        }
        capture_palette_evidence(&window, "scroll-query-selection", true, 1.0);
        assert!(visible(&cx, "Fixture Project 16"), "arrow navigation reveals the selected result beyond the first viewport");
        press(&mut cx, cpui::Key::Enter);
        cx.frame(&mut window, &mut app);
        assert_eq!(app.router.current_hash(), "#/w/local/w16");

        open(&mut cx);
        cx.frame(&mut window, &mut app);
        assert!(visible(&cx, "New workspace"), "a new palette starts at the top");
        cx.inject_input(|input| input.text.push_str("Fixture Project"));
        cx.frame(&mut window, &mut app);
        press(&mut cx, cpui::Key::Up);
        cx.frame(&mut window, &mut app);
        assert!(visible(&cx, "Fixture Project 30"), "the wrapped query selection is visible");
        press(&mut cx, cpui::Key::Down);
        cx.frame(&mut window, &mut app);
        assert!(visible(&cx, "Fixture Project 01"), "wrapping forward reveals the group heading and first item");
    }

    #[test]
    fn command_palette_renders_pen_states_through_product_shortcuts() {
        for dark in [true, false] {
            for scale in [1.0, 2.0] {
                check_palette_states(dark, scale);
            }
        }
    }

    fn check_palette_states(dark: bool, scale: f32) {
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(crate::bridge_host::BridgeHost::isolated_for_test());
        let mut cx = Context::new(crate::story_app::cpui_theme(dark));
        let mut window = Offscreen::with_fonts(1440.0, 900.0, scale, &fonts).unwrap();
        cx.frame(&mut window, &mut app);
        let bounds = |cx: &Context| {
            cx.accessibility().nodes.into_iter().find_map(|(_, node)| {
                (node.role() == Role::Dialog && node.label() == Some("Command palette"))
                    .then(|| node.bounds())
                    .flatten()
            })
        };
        let open = |cx: &mut Context| {
            cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        };
        // Settle the #1552 open fade before reading geometry/pixels:
        // real `Instant::now` deltas between test frames are ~0, so
        // step virtual frame time at a 60 Hz cadence instead.
        fn settle(
            now: &std::cell::Cell<std::time::Instant>,
            cx: &mut Context,
            window: &mut Offscreen,
            app: &mut ProductApp,
        ) {
            for _ in 0..12 {
                now.set(now.get() + std::time::Duration::from_millis(16));
                cx.inject_input(|input| input.time = Some(now.get()));
                cx.frame(window, app);
            }
        }
        let now = std::cell::Cell::new(std::time::Instant::now());
        open(&mut cx);
        cx.frame(&mut window, &mut app);
        settle(&now, &mut cx, &mut window, &mut app);
        capture_palette_evidence(&window, "default", dark, scale);
        let default = bounds(&cx).expect("palette opened from the product shortcut");
        assert_eq!(
            (default.x0, default.y0, default.x1, default.y1),
            (432.0, 90.0, 1008.0, 590.0),
            "nuoTs/NnxDT default position and size"
        );
        assert_palette_stroke(&window, dark, scale, default.y1);
        assert_palette_footer_divider(&window, dark, scale, default.y1);

        cx.inject_input(|input| input.text.push_str("terminal"));
        cx.frame(&mut window, &mut app);
        capture_palette_evidence(&window, "query", dark, scale);
        let query = bounds(&cx).expect("palette query");
        assert_eq!(query, default, "filtered results retain the 500 px card");
        assert_palette_stroke(&window, dark, scale, query.y1);
        assert!(cx.accessibility().nodes.iter().any(|(_, node)| {
            node.role() == Role::ListBoxOption && node.label() == Some("Settings: terminal")
        }));

        cx.inject_input(|input| input.text.push_str("zzzz"));
        cx.frame(&mut window, &mut app);
        capture_palette_evidence(&window, "empty", dark, scale);
        let empty = bounds(&cx).expect("empty palette");
        assert_eq!((empty.y0, empty.y1), (90.0, 510.0));
        assert_palette_stroke(&window, dark, scale, empty.y1);
        let tree = cx.accessibility();
        assert!(tree.nodes.iter().any(|(_, node)| node.value() == Some("No results found.") || node.label() == Some("No results found.")));
        assert!(!tree.nodes.iter().any(|(_, node)| {
            matches!(node.value().or_else(|| node.label()), Some("Navigate" | "Select"))
        }));

        cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
        cx.frame(&mut window, &mut app);
        assert_eq!(bounds(&cx), Some(empty), "Enter keeps the empty palette visible");
        cx.inject_input(|input| input.keys.push(cpui::Key::Escape));
        cx.frame(&mut window, &mut app);
        assert!(bounds(&cx).is_none());
        open(&mut cx);
        cx.frame(&mut window, &mut app);
        settle(&now, &mut cx, &mut window, &mut app);
        assert_eq!(bounds(&cx), Some(default));
        cx.inject_input(|input| input.text.push_str("settings"));
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.keys.push(cpui::Key::Down));
        cx.frame(&mut window, &mut app);
        cx.inject_input(|input| input.keys.push(cpui::Key::Enter));
        cx.frame(&mut window, &mut app);
        assert!(bounds(&cx).is_none(), "Enter dispatches the selected action and closes");
        assert_eq!(app.router.route(), &crate::router::ShellRoute::Settings {
            section: Some("general".into()),
        });
    }

    fn assert_palette_stroke(window: &Offscreen, dark: bool, scale: f32, bottom: f64) {
        let frame = window.snapshot();
        let left = (432.0 * scale) as usize;
        let bottom = (bottom * f64::from(scale)) as usize;
        let y = (160.0 * scale) as usize;
        let x = (720.0 * scale) as usize;
        let sample = |x: usize, y: usize| f32::from(frame.pixels[y * frame.width as usize + x].to_be_bytes()[1]);
        let color = crate::tokens::tokens(dark).overlay_border;
        let red = color.r * 255.0;
        let coverage = scale / 2.0;
        for (edge, under) in [
            ((left - 1, y), (left - 3, y)),
            ((left, y), (left + 3, y)),
            ((x, bottom - 1), (x, bottom - 4)),
            ((x, bottom), (x, bottom + 3)),
        ] {
            let under = sample(under.0, under.1);
            let expected = under + (red - under) * color.a * coverage;
            let actual = sample(edge.0, edge.1);
            assert!((actual - expected).abs() <= 2.0,
                "centered stroke at {edge:?}, {scale}×, dark={dark}: expected {expected}, got {actual}");
        }
    }

    fn assert_palette_footer_divider(window: &Offscreen, dark: bool, scale: f32, bottom: f64) {
        let frame = window.snapshot();
        let x = (714.0 * scale) as usize;
        let divider = ((bottom - 40.0) * f64::from(scale)) as usize;
        let sample = |y: usize| f32::from(frame.pixels[y * frame.width as usize + x].to_be_bytes()[1]);
        let color = crate::tokens::tokens(dark).hairline;
        for (edge, under) in [(divider - 1, divider - 3), (divider, divider + 3)] {
            let under = sample(under);
            let expected = under + (color.r * 255.0 - under) * color.a * scale / 2.0;
            let actual = sample(edge);
            assert!((actual - expected).abs() <= 2.0,
                "footer divider at {edge}, {scale}×, dark={dark}: expected {expected}, got {actual}");
        }
    }

    #[test]
    fn centered_stroke_redraws_and_clears_both_sides_of_the_edge() {
        struct StrokeFixture {
            color: Option<cpui::Color>,
        }
        impl App for StrokeFixture {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                ui.column().fill().bg(cpui::Color::hex(0x101010)).children(|_| {});
                let card = cpui::Style::column().w(80.0).h(72.0).rounded(12.0)
                    .bg(cpui::Color::hex(0x202020).alpha(0.75))
                    .when_some(self.color, |style, color| style.centered_stroke(1.0, color));
                ui.overlay(cpui::Place::At(60.0, 40.0)).style(card).children(|_| {});
            }
        }

        let mut app = StrokeFixture { color: Some(cpui::Color::hex(0xffffff).alpha(0.4)) };
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::new(200.0, 160.0, 1.0).unwrap();
        let sample = |target: &Offscreen| {
            let frame = target.snapshot();
            [frame.pixels[76 * 200 + 59], frame.pixels[76 * 200 + 60]]
        };
        cx.frame(&mut window, &mut app);
        let bright = sample(&window);
        app.color = Some(cpui::Color::hex(0xffffff).alpha(0.2));
        cx.frame(&mut window, &mut app);
        let dim = sample(&window);
        app.color = None;
        cx.frame(&mut window, &mut app);
        let clear = sample(&window);
        for ((bright, dim), clear) in bright.into_iter().zip(dim).zip(clear) {
            assert!(bright > dim && dim > clear);
        }
        let partial = window.snapshot().pixels.to_vec();
        window.invalidate();
        cx.frame(&mut window, &mut app);
        assert_eq!(window.snapshot().pixels, partial);
    }

    fn capture_palette_evidence(window: &Offscreen, state: &str, dark: bool, scale: f32) {
        if let Some(dir) = std::env::var_os("HOXAY_PALETTE_EVIDENCE_DIR") {
            let frame = window.snapshot();
            let scale = scale as u32;
            let x0 = 384 * scale;
            let y0 = 48 * scale;
            let image = image::RgbaImage::from_fn(672 * scale, 624 * scale, |x, y| {
                let [a, r, g, b] =
                    frame.pixels[((y + y0) * frame.width + x + x0) as usize].to_be_bytes();
                image::Rgba([r, g, b, a])
            });
            let theme = if dark { "dark" } else { "light" };
            image.save(std::path::Path::new(&dir).join(format!("{theme}-{scale}x-{state}.png")))
                .expect("save palette capture");
        }
    }

    #[test]
    fn keyboard_help_contains_focus_and_preserves_shelf_state() {
        let fonts = crate::tokens::product_fonts();
        let mut bridge = crate::bridge_host::BridgeHost::isolated_for_test();
        let snapshot = serde_json::from_value(json!({
            "focused_workspace_id": "w1",
            "workspaces": [{ "workspace_id": "w1", "active_tab_id": "t1" }],
            "tabs": [{ "workspace_id": "w1", "tab_id": "t1" }],
            "panes": [{ "pane_id": "p1", "tab_id": "t1", "focused": true }],
            "agents": [{ "agent": "claude", "name": "blocked-agent", "pane_id": "p1",
                         "workspace_id": "w1", "tab_id": "t1", "agent_status": "blocked" }]
        })).unwrap();
        bridge.snapshots.insert("local".into(), snapshot);
        let mut app = ProductApp::with_shell(fonts.clone(), crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))));
        app.first_frame = true;
        app.bridge = Some(bridge);
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(960.0, 620.0, 1.0, &fonts).unwrap();
        for _ in 0..4 { cx.frame(&mut window, &mut app); }
        let shelf = |cx: &Context| cx.accessibility().nodes.into_iter().find_map(|(id, node)| {
            (node.label() == Some("Attention, 1")).then(|| (id, node.is_expanded()))
        }).expect("attention shelf");
        let (shelf_id, state) = shelf(&cx);
        assert_eq!(state, Some(true));
        for _ in 0..80 {
            if cx.accessibility().focus == shelf_id { break; }
            cx.inject_input(|input| input.keys.push(cpui::Key::Tab));
            cx.frame(&mut window, &mut app);
        }
        assert_eq!(cx.accessibility().focus, shelf_id);
        app.help.open = true;
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        let search = cx.accessibility().nodes.into_iter().find_map(|(id, node)| {
            (node.placeholder() == Some("Search shortcuts")).then_some(id)
        }).expect("help search");
        for reverse in [false, true, false] {
            cx.inject_input(|input| { input.shift = reverse; input.keys.push(cpui::Key::Tab); });
            cx.frame(&mut window, &mut app);
            assert_eq!(cx.accessibility().focus, search, "Tab stays in keyboard help");
        }
        cx.inject_input(|input| input.keys.push(cpui::Key::Escape));
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        assert!(!app.help.open);
        assert_eq!(shelf(&cx).1, Some(true), "help did not toggle the shelf behind it");
        assert_eq!(cx.accessibility().focus, shelf_id, "closing help restores focus");

        app.help.open = true;
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        assert!(app.palette.open && !app.help.open);
        cx.inject_input(|input| input.keys.push(cpui::Key::Escape));
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        assert_eq!(cx.accessibility().focus, shelf_id, "Help → palette → close restores shelf focus");

        cx.inject_input(|input| input.shortcuts.push(Shortcut::command('k')));
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        cx.inject_input(|input| input.shortcuts.push(Shortcut::command('/')));
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        assert!(app.help.open && !app.palette.open);
        cx.inject_input(|input| input.keys.push(cpui::Key::Escape));
        for _ in 0..3 { cx.frame(&mut window, &mut app); }
        assert_eq!(cx.accessibility().focus, shelf_id, "palette → Help → close restores shelf focus");
    }

    #[test]
    fn slash_focuses_sidebar_search_without_inserting_the_trigger() {
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(crate::bridge_host::BridgeHost::isolated_for_test());
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(960.0, 620.0, 1.0, &fonts).unwrap();
        for _ in 0..3 {
            cx.frame(&mut window, &mut app);
        }
        let (id, _) = cx.accessibility().nodes.into_iter()
            .find(|(_, node)| node.role() == Role::TextInput && node.placeholder() == Some("Search"))
            .expect("sidebar search input");
        let value = |cx: &Context| {
            cx.accessibility().nodes.into_iter().find_map(|(node_id, node)| {
                (node_id == id).then(|| node.value().map(str::to_owned)).flatten()
            })
        };
        assert_ne!(cx.accessibility().focus, id);

        let slash = |cx: &mut Context| {
            cx.inject_input(|input| {
                input.shortcuts.push(Shortcut::new('/'));
                input.text.push('/');
            });
        };
        app.focus_target = crate::shortcuts::FocusTarget::Terminal;
        slash(&mut cx);
        cx.frame(&mut window, &mut app);
        assert_ne!(cx.accessibility().focus, id, "terminal focus keeps slash");
        assert!(!app.terminals.suppress_input, "slash stays available to the terminal");

        slash(&mut cx);
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert_eq!(cx.accessibility().focus, id);
        assert_eq!(value(&cx).as_deref(), Some(""));

        slash(&mut cx);
        cx.frame(&mut window, &mut app);
        assert_eq!(value(&cx).as_deref(), Some("/"), "editing keeps slash as text");
    }

    #[test]
    fn settings_chord_toggles_route_and_escape_closes() {
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(crate::bridge_host::BridgeHost::isolated_for_test());
        app.router.navigate(&Router::workspace_hash("local", "w1"));
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(960.0, 620.0, 1.0, &fonts).unwrap();
        for _ in 0..3 {
            cx.frame(&mut window, &mut app);
        }

        let is_settings = |app: &ProductApp| {
            matches!(app.router.route(), ShellRoute::Settings { .. })
        };
        let settings_chord = |cx: &mut Context| {
            cx.inject_input(|input| input.shortcuts.push(Shortcut::command(',')));
        };

        // ⌘, opens the settings route from the workspace (issue #1605).
        settings_chord(&mut cx);
        cx.frame(&mut window, &mut app);
        assert!(is_settings(&app));

        // `/` focuses the settings nav search.
        cx.inject_input(|input| {
            input.shortcuts.push(Shortcut::new('/'));
            input.text.push('/');
        });
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        let tree = cx.accessibility();
        let focused = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .map(|(_, node)| node);
        assert!(
            focused
                .map(|node| {
                    node.role() == Role::TextInput
                        && node.placeholder() == Some("Search settings")
                })
                .unwrap_or(false),
            "settings search takes `/` focus"
        );

        // Escape closes the modal even while the search field holds
        // focus — `dialog_content` claims Escape for the topmost
        // dialog before field widgets render, so the route-level
        // editable guard no longer applies on this surface (issue
        // #1605 modal contract).
        cx.inject_input(|input| input.keys.push(cpui::Key::Escape));
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert!(!is_settings(&app), "Escape closes the settings modal");

        // ⌘, reopens. The search field keeps focus across the reopen
        // (dialog focus restore), so the editable-target guard
        // swallows the chord there — Electron `isEditableTarget`
        // parity. Tab to a non-editable control, then ⌘, toggles back
        // to the workspace route.
        settings_chord(&mut cx);
        cx.frame(&mut window, &mut app);
        assert!(is_settings(&app));
        settings_chord(&mut cx);
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);
        assert!(is_settings(&app), "⌘, inside the focused field is swallowed");
        for _ in 0..12 {
            let tree = cx.accessibility();
            let editing = tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .map(|(_, node)| node.role() == Role::TextInput)
                .unwrap_or(false);
            if !editing {
                break;
            }
            cx.inject_input(|input| input.keys.push(cpui::Key::Tab));
            cx.frame(&mut window, &mut app);
        }
        settings_chord(&mut cx);
        cx.frame(&mut window, &mut app);
        assert!(!is_settings(&app));
        assert_eq!(app.router.current_hash(), "#/w/local/w1");
    }

    #[test]
    fn settings_nav_rows_are_accessible_buttons() {
        // Issue #1617: the settings section nav must expose an
        // accessibility action — a plain row leaves the update surface
        // unreachable for assistive tech and for the qualified GUI
        // automation route (AXStaticText carries no press action).
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(crate::bridge_host::BridgeHost::isolated_for_test());
        app.router.navigate(&Router::workspace_hash("local", "w1"));
        let mut cx = Context::new(crate::story_app::cpui_theme(true));
        let mut window = Offscreen::with_fonts(960.0, 620.0, 1.0, &fonts).unwrap();
        for _ in 0..3 {
            cx.frame(&mut window, &mut app);
        }
        cx.inject_input(|input| input.shortcuts.push(Shortcut::command(',')));
        cx.frame(&mut window, &mut app);
        cx.frame(&mut window, &mut app);

        let labels: Vec<String> = cx
            .accessibility()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button)
            .filter_map(|(_, node)| node.label().map(str::to_string))
            .collect();
        for section in ["General", "Terminal", "Appearance", "About"] {
            assert!(
                labels.iter().any(|l| l == section),
                "settings nav exposes {section:?} as a button (got: {labels:?})"
            );
        }
    }
}
