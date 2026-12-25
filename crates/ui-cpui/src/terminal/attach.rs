//! Per-pane herdr attach binding — the CPUI counterpart of
//! `herdr-ui`'s `pane_terminal.rs` (`PaneLink` + `PaneIo` + the
//! `AppView` sync/drain passes), minus the GPUI entity (issue #938,
//! slice 4b).
//!
//! The wire contract is identical to the GPUI leg: every attach-bound
//! op is a `ClientFrame` JSON (`terminal_input`/`terminal_resize`/
//! `terminal_mouse`/`terminal_scroll`/`subscribe_terminal`/
//! `unsubscribe_terminal`/`rpc`) recorded in a bounded diagnostic
//! ledger before dispatch through the injected send path. Inbound
//! `terminal_data`/`terminal_mouse_capture`/`terminal_closed` server
//! frames arrive via the `feed_*` methods — the app layer routes them
//! by `pane_id` exactly like `AppView` does.
//!
//! Egress gating (issue #584) is preserved verbatim through
//! `herdr_bridge::egress::AttachEgress`: input/mouse ops buffer while
//! the slot observes and promote via the injected `intent` callback;
//! engine query replies drain through `egress.reply` without
//! promoting; a writable→observe demotion discards the queue.
//!
//! Recorded gaps versus the GPUI leg (tracked on #938):
//!
//! - `pane.link.resolve`/`activate` RPCs and the press tail are wired
//!   (issue #751); the hover-probe debounce, region install and URL
//!   open live host-side in `terminal_host.rs`.
//! - `HostAction::Scroll`/`SelectionChange` carry no host handler on
//!   the GPUI leg either — they are drained and dropped here too.
//! - Scroll/IME/focus `HostRequest`s are returned to the view in
//!   [`AttachPump::requests`]; acting on them is view-side work.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use herdr_bridge::egress::{
    observe_scroll_target, AttachEgress, AttachEgressOptions, MouseActionKind, ScrollInfo,
};
use serde_json::{json, Value};
use terminal_core::SessionOptions;
use terminal_surface::HostScrollInfo;

use super::surface::{HostAction, HostRequest, TerminalSurface};

/// Bound on the diagnostic frame ledger — mirrors `PaneLink::OUTBOX_MAX`.
const OUTBOX_MAX: usize = 512;

/// `rpc` id prefixes — same wire vocabulary as `herdr-ui`'s
/// `pane_terminal.rs` (`ui-*` for host RPCs, `lnk-*` exempted from
/// `machine_errors` umbrella handling).
const LINK_RESOLVE_PREFIX: &str = "lnk-res-";
/// `pub(crate)` — `terminal_host` matches activate results on it.
pub(crate) const LINK_ACTIVATE_PREFIX: &str = "lnk-act-";

fn rpc_seq() -> u64 {
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

/// The attach-slot probes the egress `writable` gate and the
/// subscribe-time `writable` decision need. Production wires these to
/// `SessionHub::pane_writable`/`pane_is_operator`; fixtures use
/// constants.
#[derive(Clone)]
pub struct AttachProbes {
    /// Live attach-slot writability (writable AttachTerminal vs
    /// ObserveTerminal).
    pub writable: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Whether the session granted this pane the operator role — the
    /// subscribe-time `writable` flag.
    pub operator: Arc<dyn Fn() -> bool + Send + Sync>,
}

/// Send path + slot probes + diagnostic ledger — the CPUI port of
/// `PaneLink`. `Clone` shares the ledger and probes so egress closures
/// (`Send`) can carry a channel snapshot like the GPUI leg does.
#[derive(Clone)]
pub struct AttachChannel {
    machine: String,
    pane_id: String,
    /// `subscribe_terminal`'s takeover flag (issue #644) — set when the
    /// user takes over a pane whose attach was refused.
    takeover: Arc<AtomicBool>,
    send: Arc<dyn Fn(Value) + Send + Sync>,
    probes: AttachProbes,
    outbox: Arc<Mutex<VecDeque<Value>>>,
}

impl AttachChannel {
    /// `send` receives the frame JSON; production closes over
    /// `SessionHub::handle_frame` after `decode_client_frame` (the
    /// same codec guard the GPUI leg applies in `PaneLink::send`).
    pub fn new(
        machine: impl Into<String>,
        pane_id: impl Into<String>,
        send: Arc<dyn Fn(Value) + Send + Sync>,
        probes: AttachProbes,
    ) -> Self {
        Self {
            machine: machine.into(),
            pane_id: pane_id.into(),
            takeover: Arc::new(AtomicBool::new(false)),
            send,
            probes,
            outbox: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    /// The diagnostic ledger, oldest first (bounded at [`OUTBOX_MAX`]).
    pub fn frames(&self) -> Vec<Value> {
        self.outbox.lock().unwrap().iter().cloned().collect()
    }

    /// Arm the takeover flag for the next `subscribe_terminal`
    /// (attach-refusal retry, issue #644).
    pub fn set_takeover(&self, takeover: bool) {
        self.takeover.store(takeover, Ordering::Relaxed);
    }

    pub fn writable(&self) -> bool {
        (self.probes.writable)()
    }

    pub fn is_operator(&self) -> bool {
        (self.probes.operator)()
    }

    /// Record + dispatch one client frame.
    fn send_frame(&self, frame: Value) {
        {
            let mut log = self.outbox.lock().unwrap();
            if log.len() >= OUTBOX_MAX {
                log.pop_front();
            }
            log.push_back(frame.clone());
        }
        (self.send)(frame);
    }

    fn rpc_id(prefix: &str) -> String {
        format!("{prefix}-{}", rpc_seq())
    }

    fn input(&self, data: &[u8]) {
        self.send_frame(json!({
            "type": "terminal_input",
            "machine": self.machine,
            "paneId": self.pane_id,
            "data": herdr_bridge::base64_encode(data),
        }));
    }

    fn resize(&self, cols: u32, rows: u32, cell_width_px: u32, cell_height_px: u32) {
        self.send_frame(json!({
            "type": "terminal_resize",
            "machine": self.machine,
            "paneId": self.pane_id,
            "cols": cols,
            "rows": rows,
            "cellWidthPx": cell_width_px,
            "cellHeightPx": cell_height_px,
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn mouse(&self, action: &str, button: Option<&str>, column: f64, row: f64, modifiers: u8) {
        // The v22 codec requires integer cell coordinates.
        let mut frame = json!({
            "type": "terminal_mouse",
            "machine": self.machine,
            "paneId": self.pane_id,
            "action": action,
            "column": column.round() as i64,
            "row": row.round() as i64,
            "modifiers": modifiers,
        });
        match button {
            Some(b) => frame["button"] = json!(b),
            None => frame["button"] = Value::Null,
        }
        self.send_frame(frame);
    }

    fn scroll(
        &self,
        direction: &str,
        lines: u32,
        column: Option<f64>,
        row: Option<f64>,
        modifiers: u8,
    ) {
        let mut frame = json!({
            "type": "terminal_scroll",
            "machine": self.machine,
            "paneId": self.pane_id,
            "direction": direction,
            "lines": lines,
            "modifiers": modifiers,
        });
        if let (Some(c), Some(r)) = (column, row) {
            frame["column"] = json!(c.round() as i64);
            frame["row"] = json!(r.round() as i64);
        }
        self.send_frame(frame);
    }

    fn subscribe(
        &self,
        cols: u32,
        rows: u32,
        writable: bool,
        cell_width_px: u32,
        cell_height_px: u32,
    ) {
        self.send_frame(json!({
            "type": "subscribe_terminal",
            "machine": self.machine,
            "paneId": self.pane_id,
            "cols": cols,
            "rows": rows,
            "takeover": self.takeover.load(Ordering::Relaxed),
            "writable": writable,
            "cellWidthPx": cell_width_px,
            "cellHeightPx": cell_height_px,
        }));
    }

    fn unsubscribe(&self) {
        self.send_frame(json!({
            "type": "unsubscribe_terminal",
            "machine": self.machine,
            "paneId": self.pane_id,
        }));
    }

    /// `pane.scroll` RPC — the v22 scroll authority for observe-mode
    /// wheel gestures and the pane scrollbar (issues #584/#641/#1398).
    pub(crate) fn scroll_to(&self, offset_from_bottom: i64) {
        self.send_frame(json!({
            "type": "rpc",
            "id": Self::rpc_id("ui-scroll"),
            "method": "pane.scroll",
            "params": { "pane_id": self.pane_id, "offset_from_bottom": offset_from_bottom },
            "machine": self.machine,
        }));
    }

    /// `pane.focus` RPC — the link-press tail (`onLinkPointerDown`,
    /// issue #751).
    fn focus(&self) {
        self.send_frame(json!({
            "type": "rpc",
            "id": Self::rpc_id("ui-focus"),
            "method": "pane.focus",
            "params": { "pane_id": self.pane_id },
            "machine": self.machine,
        }));
    }

    /// `pane.link.resolve` RPC — the debounced hover probe (issue
    /// #751); the `rpc_result` payload's `regions` install on the
    /// surface. `col`/`row` are visible-viewport cells
    /// (`viewport_row` on the wire). Returns the wire id for host-side
    /// `rpc_result` correlation.
    fn link_resolve(&self, col: i64, row: i64) -> String {
        let id = format!("{LINK_RESOLVE_PREFIX}{}", rpc_seq());
        self.send_frame(json!({
            "type": "rpc",
            "id": id,
            "method": "pane.link.resolve",
            "params": { "pane_id": self.pane_id, "col": col, "viewport_row": row },
            "machine": self.machine,
        }));
        id
    }

    /// `pane.link.activate` RPC — release-on-same-cell (issue #751).
    fn link_activate(&self, col: i64, row: i64) {
        self.send_frame(json!({
            "type": "rpc",
            "id": format!("{LINK_ACTIVATE_PREFIX}{}", rpc_seq()),
            "method": "pane.link.activate",
            "params": { "pane_id": self.pane_id, "col": col, "viewport_row": row },
            "machine": self.machine,
        }));
    }
}

/// Queues owned by the engine session's callbacks, shared with the
/// attach binding — the [`session_options`] return so the caller can
/// build `SessionOptions` before the surface exists.
pub struct AttachSessionParts {
    /// Engine query-reply bytes (`on_reply`) — drained through
    /// `egress.reply`, never promoting (issue #584).
    pub replies: Arc<Mutex<VecDeque<Vec<u8>>>>,
    /// BEL counter (`on_bell`) — the view turns non-zero counts into
    /// the 900 ms bell dot (issue #752).
    pub bells: Arc<AtomicU64>,
    /// OSC 52 clipboard writes (`on_clipboard_write`) — decoded
    /// `text/*` payloads queued for the host's platform clipboard.
    pub clip_writes: Arc<Mutex<Vec<String>>>,
}

/// Build the `SessionOptions` for one attach-bound pane — port of
/// `pane_terminal.rs::session_options`: default grid (the surface
/// re-measures on first paint and `terminal_resize` corrects the pty),
/// `scrollback_lines` from terminal settings, reply/bell queues.
pub fn session_options(
    scrollback_lines: u32,
    selection_clipboard: Arc<Mutex<Option<String>>>,
) -> (SessionOptions, AttachSessionParts) {
    let replies: Arc<Mutex<VecDeque<Vec<u8>>>> = Arc::new(Mutex::new(VecDeque::new()));
    let bells = Arc::new(AtomicU64::new(0));
    let clip_writes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let replies_cb = Arc::clone(&replies);
    let bells_cb = Arc::clone(&bells);
    let clip_cb = Arc::clone(&clip_writes);
    let selection_cb = Arc::clone(&selection_clipboard);
    let mut options = SessionOptions {
        scrollback_lines: Some(scrollback_lines),
        ..SessionOptions::default()
    };
    options.callbacks.on_reply = Some(Box::new(move |bytes: &[u8]| {
        replies_cb.lock().unwrap().push_back(bytes.to_vec());
        Ok(())
    }));
    options.callbacks.on_bell = Some(Box::new(move || {
        bells_cb.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }));
    // OSC 52 — `PaneTerminal`'s `onClipboardWrite` with Ghostty's
    // location routing (issue #1275, `NSPasteboard.ghostty(_:)`):
    // `standard` -> platform clipboard queue, `selection` -> the
    // app-global selection slot, `primary` -> dropped (no primary
    // selection on macOS/Windows; the macOS apprt returns nil too).
    // First `text/*` mime wins per write; writes with no text part
    // are dropped like the TS `.find` miss.
    options.callbacks.on_clipboard_write = Some(Box::new(move |effect| {
        let Some(content) = effect
            .contents
            .iter()
            .find(|c| c.mime.starts_with("text/"))
        else {
            return Ok(());
        };
        let text = String::from_utf8_lossy(&content.data).into_owned();
        match effect.location {
            terminal_core::engine::ClipboardLocation::Standard => {
                clip_cb.lock().unwrap().push(text);
            }
            terminal_core::engine::ClipboardLocation::Selection => {
                *selection_cb.lock().unwrap() = Some(text);
            }
            terminal_core::engine::ClipboardLocation::Primary => {}
        }
        Ok(())
    }));
    (
        options,
        AttachSessionParts {
            replies,
            bells,
            clip_writes,
        },
    )
}

/// What one [`TerminalAttach::pump`] produced for the view: repaint
/// requests, blink-timer control and view-side `HostRequest`s.
#[derive(Default)]
pub struct AttachPump {
    /// a frame was requested (`ScheduleFrame` seen)
    pub repaint: bool,
    /// arm the cursor-blink timer with this delay
    pub blink_arm_ms: Option<u32>,
    /// disarm the cursor-blink timer
    pub blink_disarm: bool,
    /// view-side requests (IME anchor/view, focus, pointer capture,
    /// prevent-default) — acting on them is the host's job
    pub requests: Vec<HostRequest>,
    /// find-bar requests (issue #1414) — the mount's `TerminalHost`
    /// applies them to its per-pane `FindBar` state; the attach has no
    /// find UI of its own
    pub find_requests: Vec<FindRequest>,
}

/// A find-bar request the surface emitted for the host's per-pane
/// find state (issue #1414) — mirrors the Electron `onSearchSelection`/
/// `onEndSearch` surface options.
#[derive(Debug, Clone, PartialEq)]
pub enum FindRequest {
    /// `search_selection` chord — open the bar seeded with this text
    SearchSelection { text: String },
    /// `end_search` chord — close the bar and clear highlights
    EndSearch,
}

/// One mounted pane terminal's attach binding: surface + channel +
/// egress gate + scroll/subscribe bookkeeping — the framework-free
/// core of `PaneTerminal`/`PaneIo`.
pub struct TerminalAttach {
    /// The mounted surface — the view feeds pointer/key input and
    /// paints through this.
    pub surface: TerminalSurface,
    channel: AttachChannel,
    egress: AttachEgress,
    /// Server-authoritative scroll position for observe-mode wheel
    /// targets (`observe_scroll_target` input) — the app updates it
    /// from `pane.scroll` replies/`pane.scroll_changed`/snapshot.
    scroll: ScrollInfo,
    /// Latest grid the surface measured — subscribe carries it, later
    /// changes go out as `terminal_resize`.
    grid: Option<(u32, u32)>,
    /// `subscribe_terminal` has been sent for the current attach.
    subscribed: bool,
    /// Last writable state seen by [`Self::sync`] — a true→false
    /// transition discards the egress queue (demotion, issue #584).
    last_writable: bool,
    /// Engine/attach death reason, surfaced as an honest pane badge.
    /// Wire `terminal_closed` marks are *revocable*: they mirror the
    /// bridge's `closed_panes` entry and clear on the same revival
    /// triggers (issue #644/#1215); only an engine-side `Dead` action
    /// is permanent.
    pub dead: Option<String>,
    /// `dead` was set by a wire `terminal_closed` — cleared by
    /// [`Self::reconcile_dead`] once the bridge's closed mark is gone.
    dead_wire: bool,
    /// Diagnostics: history-page fetches the data plane asked for that
    /// could not be delivered (no v22 wire form).
    pub history_fetches_dropped: u64,
    /// Engine query replies queued by [`session_options`]' `on_reply` —
    /// drained through `egress.reply` in [`Self::sync`].
    replies: Arc<Mutex<VecDeque<Vec<u8>>>>,
    /// Clipboard sink for `SelectionCommit` — the view supplies the
    /// platform clipboard; `None` drops commits like an unwired host.
    write_clipboard: Option<Rc<dyn Fn(String)>>,
    /// `copyOnSelect` setting mirror (issue #440 contract, default
    /// OFF) — gates the clipboard write *and* the copy fx together,
    /// `terminal-view`'s `self.clipboard` parity. Shared with the
    /// host so a settings change applies to live mounts.
    copy_on_select: Rc<Cell<bool>>,
    /// Operating-intent promotion — production wires
    /// `SessionHub::operator_intent`.
    operator_intent: Option<Arc<dyn Fn() + Send + Sync>>,
    /// App-global selection clipboard (issue #1275) — Ghostty's named
    /// selection NSPasteboard equivalent, fed by OSC 52 `selection`
    /// writes in [`session_options`]; `SelectionPaste` host actions
    /// resolve it here. `None` drops requests like an unwired host.
    selection_clipboard: Option<Arc<Mutex<Option<String>>>>,
    /// The mount-time `pane_scroll` snapshot has been pushed into the
    /// surface's host-scroll contract (issue #1636) — set by
    /// [`Self::seed_host_scroll_once`] once the grid is measured; a
    /// `pane.scroll_changed` that lands first arms the core itself.
    host_scroll_seeded: bool,
    /// The mount-time `pane_scroll` lookup answered — `false` means the
    /// snapshot had not landed at mount, so seeding would arm the core
    /// with a guessed `(0, 0)`; the first `pane.scroll_changed` arms it
    /// instead (issue #1636).
    scroll_seed_known: bool,
}

impl TerminalAttach {
    /// Bind an attach channel to a mounted surface. `scroll` seeds the
    /// observe-mode wheel target bookkeeping; `replies` is the queue
    /// from [`session_options`]; `write_clipboard` receives committed
    /// selections; `operator_intent` promotes the pane on first input.
    pub fn new(
        surface: TerminalSurface,
        channel: AttachChannel,
        scroll: ScrollInfo,
        replies: Arc<Mutex<VecDeque<Vec<u8>>>>,
        write_clipboard: Option<Rc<dyn Fn(String)>>,
        operator_intent: Option<Arc<dyn Fn() + Send + Sync>>,
        selection_clipboard: Option<Arc<Mutex<Option<String>>>>,
    ) -> Self {
        let writable_probe = Arc::clone(&channel.probes.writable);
        let egress = AttachEgress::new(AttachEgressOptions {
            writable: Box::new(move || writable_probe()),
            intent: operator_intent
                .clone()
                .map(|f| Box::new(move || f()) as Box<dyn Fn() + Send + Sync>),
        });
        Self {
            surface,
            channel,
            egress,
            scroll,
            grid: None,
            subscribed: false,
            last_writable: false,
            dead: None,
            dead_wire: false,
            history_fetches_dropped: 0,
            replies,
            write_clipboard,
            copy_on_select: Rc::new(Cell::new(false)),
            operator_intent,
            selection_clipboard,
            host_scroll_seeded: false,
            scroll_seed_known: false,
        }
    }

    /// Record whether the mount-time `pane_scroll` snapshot answered —
    /// gates [`Self::seed_host_scroll_once`] (issue #1636).
    pub fn set_scroll_seed_known(&mut self, known: bool) {
        self.scroll_seed_known = known;
    }

    /// `set_clipboard(copy)` parity — the host's `copyOnSelect` mirror.
    pub fn set_copy_on_select(&mut self, cell: Rc<Cell<bool>>) {
        self.copy_on_select = cell;
    }

    /// Diagnostic frame ledger (oldest first).
    pub fn frames(&self) -> Vec<Value> {
        self.channel.frames()
    }

    /// Borrow the channel — takeover flag, probes, machine/pane ids.
    pub fn channel(&self) -> &AttachChannel {
        &self.channel
    }

    /// Mutable channel access (takeover arming on attach refusal).
    pub fn channel_mut(&mut self) -> &mut AttachChannel {
        &mut self.channel
    }

    /// Bytes held in the egress pending queue — surface output armed
    /// for the next writable promotion (observe-role mounts buffer
    /// every input op; issue #1016 diagnostics).
    pub fn pending_egress_bytes(&self) -> usize {
        self.egress.pending_bytes()
    }

    /// Update the observe-mode scroll bookkeeping (`pane.scroll`
    /// replies, `pane.scroll_changed`, snapshot seed).
    pub fn set_scroll(&mut self, info: ScrollInfo) {
        self.scroll = info;
    }

    /// Scrollbar metrics for the pane scrollbar overlay (issue #1398)
    /// — the `ScrollMetrics` triple from `scroll` plus the measured
    /// grid rows, the same `viewport_rows` fallback the GPUI leg uses.
    pub fn scrollbar_metrics(&self) -> state_projections::scrollbar::ScrollbarMetrics {
        state_projections::scrollbar::ScrollbarMetrics {
            offset_from_bottom: self.scroll.offset as f64,
            max_offset_from_bottom: self.scroll.max as f64,
            viewport_rows: self.grid.map(|(_, rows)| f64::from(rows)).unwrap_or(0.0),
        }
    }

    /// Cell pixel size announced to herdr (#1423): the engine's
    /// measured cell metrics rounded to px. `(0, 0)` until the first
    /// measure — herdr treats that as "unknown" and keeps its kitty
    /// graphics / pixel-mouse gates off, the pre-#1423 behavior.
    fn cell_px(&self) -> (u32, u32) {
        match self.surface.metrics() {
            Some(m) => (
                (m.cell_w.round() as u32).max(1),
                (m.cell_h.round() as u32).max(1),
            ),
            None => (0, 0),
        }
    }

    /// Mirror of the GPUI subscribe pass: send `subscribe_terminal`
    /// once, carrying the measured grid (80x24 default until the first
    /// `on_resize`), `writable` from the operator probe, then flush
    /// buffered egress ops behind it.
    pub fn subscribe(&mut self) {
        if self.subscribed {
            return;
        }
        let (cols, rows) = self.grid.unwrap_or((80, 24));
        let writable = self.channel.is_operator();
        let (cell_w, cell_h) = self.cell_px();
        self.channel.subscribe(cols, rows, writable, cell_w, cell_h);
        self.subscribed = true;
        self.last_writable = writable;
        self.egress.flush();
    }

    /// Whether `subscribe_terminal` is currently armed — the host's
    /// forensics attach-ledger notes the subscribe/unsubscribe
    /// transitions (issue #715 port).
    pub fn is_subscribed(&self) -> bool {
        self.subscribed
    }

    /// Whether a surface `Resize` has populated the measured grid —
    /// `subscribe()` only carries real dimensions once this is true;
    /// before it, subscribe falls back to (80, 24) and an observe
    /// attach renders at that announced size (#1015).
    pub fn has_grid(&self) -> bool {
        self.grid.is_some()
    }

    /// Send `unsubscribe_terminal` and mark the slot unsubscribed.
    /// The surface itself stays mounted — disposal is the view's call,
    /// like GPUI's detach path.
    pub fn unsubscribe(&mut self) {
        if !self.subscribed {
            return;
        }
        self.channel.unsubscribe();
        self.subscribed = false;
        self.last_writable = false;
        self.egress.discard();
    }

    /// Per-tick housekeeping — port of `AppView::sync_terminal_io`:
    /// drain engine query replies through `egress.reply`, detect
    /// writable→observe demotion (discard the queue), flush buffered
    /// ops once the slot is writable.
    pub fn sync(&mut self) {
        loop {
            let next = self.replies.lock().unwrap().pop_front();
            let Some(bytes) = next else { break };
            let data = bytes.clone();
            let len = data.len();
            let channel = self.channel.clone();
            self.egress.reply(move || channel.input(&data), len);
        }
        let writable = self.channel.writable();
        if self.last_writable && !writable {
            self.egress.discard();
        }
        self.last_writable = writable;
        self.egress.flush();
    }

    /// Drain the surface's host output into attach frames and view
    /// requests — port of `PaneTerminal`'s `SurfaceHandlers` closures.
    /// Call after any surface op that can queue effects.
    pub fn pump(&mut self) -> AttachPump {
        let mut out = AttachPump::default();
        // `ScrollRequest` can queue fresh output (the local-scroll
        // fallback), so drain until the queues stay empty — bounded to
        // keep a pathological effect loop from spinning forever.
        for _ in 0..8 {
            let (actions, requests) = self.surface.take_host_output();
            out.requests.extend(requests);
            if actions.is_empty() {
                break;
            }
            for action in actions {
                self.dispatch(action, &mut out);
            }
        }
        out
    }

    fn dispatch(&mut self, action: HostAction, out: &mut AttachPump) {
        match action {
            HostAction::Input { bytes } => self.send_input(bytes),
            HostAction::Paste { text } => self.paste_text(&text),
            HostAction::MouseReport {
                action: kind,
                button,
                column,
                row,
                modifiers,
            } => {
                let mouse_kind = match kind {
                    "press" | "repeat" => MouseActionKind::Press,
                    "release" => MouseActionKind::Release,
                    "motion" => MouseActionKind::Motion,
                    _ => MouseActionKind::Moved,
                };
                let action_str = kind.to_string();
                let button_owned = button.map(|b| b.to_string());
                let channel = self.channel.clone();
                self.egress.mouse(mouse_kind, move || {
                    channel.mouse(&action_str, button_owned.as_deref(), column, row, modifiers);
                });
            }
            HostAction::Wheel {
                direction,
                lines,
                column,
                row,
                modifiers,
            } => {
                // Writable → AttachScroll (`terminal_scroll`); observe →
                // `pane.scroll` RPC — scrolling history is viewing,
                // never operating intent (issue #584).
                if self.channel.writable() {
                    self.channel
                        .scroll(direction, lines, column, row, modifiers);
                    return;
                }
                let signed = if direction == "down" {
                    lines as i64
                } else {
                    -(lines as i64)
                };
                if let Some(target) = observe_scroll_target(self.scroll, signed) {
                    self.channel.scroll_to(target);
                }
            }
            HostAction::ScrollRequest { direction, lines } => {
                // Selection edge auto-scroll before the first
                // `pane.scroll_changed` has armed the core's host
                // projection (issue #1636): the authoritative viewport
                // still moves via `pane.scroll` — the TS `onScrollRequest`
                // path — never a local engine scroll, which would desync
                // the engine viewport from herdr's offset and strand
                // selection highlights on unrelated rows.
                let signed = if direction == "up" {
                    -(lines as i64)
                } else {
                    lines as i64
                };
                if let Some(target) = observe_scroll_target(self.scroll, signed) {
                    self.channel.scroll_to(target);
                }
            }
            HostAction::ScrollViewportRequest { rows } => {
                // Keyboard scroll chord (issue #1255): `pane.scroll` is
                // the authoritative viewport op on both writable and
                // observe panes — scrolling history is viewing, never
                // operating intent, so no promotion (same contract as
                // the Electron `scrollViewportTo` path).
                self.channel.scroll_to(rows);
            }
            HostAction::SelectionChange { .. } | HostAction::Scroll { .. } => {
                // No host handler on the GPUI leg either — dropped.
            }
            HostAction::SelectionPaste => {
                // `paste_from_selection` / middle-click `primary-paste`
                // (issue #1275): resolve the app-global selection
                // clipboard — an empty slot is a no-op like Ghostty's
                // UNAVAILABLE clipboard read. Paste is operating
                // intent, same as `paste_text`.
                let text = self
                    .selection_clipboard
                    .as_ref()
                    .and_then(|slot| slot.lock().unwrap().clone());
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    self.paste_text(&text);
                }
            }
            HostAction::SelectionCommit { text } => {
                // `copyOnSelect` default OFF (issue #440): the commit
                // still lands for the view's own bookkeeping, but the
                // OS clipboard write + copy fx only run when the
                // setting is on — explicit copy (Cmd+C) is the
                // commit-independent path.
                if self.copy_on_select.get() {
                    if let Some(write) = &self.write_clipboard {
                        write(text.clone());
                        self.surface.play_copy_fx();
                    }
                }
            }
            HostAction::Resize { cols, rows } => {
                self.grid = Some((cols, rows));
                if self.subscribed {
                    let (cell_w, cell_h) = self.cell_px();
                    self.channel.resize(cols, rows, cell_w, cell_h);
                }
            }
            HostAction::Dead { message } => {
                self.dead = Some(message);
                self.dead_wire = false;
            }
            HostAction::ScheduleFrame => out.repaint = true,
            HostAction::BlinkArm { delay_ms } => out.blink_arm_ms = Some(delay_ms),
            HostAction::BlinkDisarm => out.blink_disarm = true,
            HostAction::LinkPress { .. } => {
                // TS `onLinkPointerDown`: link activation is explicit
                // pane intent — promote, then focus.
                if let Some(intent) = &self.operator_intent {
                    intent();
                }
                self.channel.focus();
            }
            HostAction::LinkActivate { col, row } => {
                self.channel.link_activate(col, row);
            }
            HostAction::CopyText { text } => {
                // Scrollback copy-mode yank (issue #1265): an explicit
                // user copy — bypasses `copy_on_select` like the TS
                // `yankSelection` path.
                if let Some(write) = &self.write_clipboard {
                    write(text);
                    self.surface.play_copy_fx();
                }
            }
            HostAction::SearchSelection { text } => {
                // `search_selection` chord (issue #1414): forwarded to
                // the host's per-pane find state — the attach itself
                // owns no bar.
                out.find_requests
                    .push(FindRequest::SearchSelection { text });
            }
            HostAction::EndSearch => {
                // `end_search` chord (issue #1414): same forwarding.
                out.find_requests.push(FindRequest::EndSearch);
            }
        }
    }

    // ---- inbound server frames (routed by the app layer) -------------

    /// `terminal_data` payload bytes → engine write.
    pub fn feed_data(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.surface.write(bytes)
    }

    /// `terminal_mouse_capture` → engine mouse-capture mode.
    pub fn feed_mouse_capture(&mut self, enabled: bool) -> Result<(), String> {
        self.surface.set_mouse_capture(Some(enabled))
    }

    /// `terminal_keyboard_protocol` → engine keyboard encoding state.
    pub fn feed_keyboard_protocol(
        &mut self,
        flags: u16,
        modify_other_keys_level: u8,
    ) -> Result<(), String> {
        self.surface
            .set_keyboard_protocol(flags, modify_other_keys_level)
    }

    /// `terminal_closed` → revocable dead state mirroring the bridge's
    /// `closed_panes` mark; the view shows the placeholder badge like
    /// the GPUI leg until the mark clears on a revival trigger
    /// (issue #644/#1215 — a sticky dead badge would brick the pane
    /// after `machine_idle` even though the attach revives).
    pub fn feed_closed(&mut self, reason: Option<String>) {
        self.dead = Some(reason.unwrap_or_else(|| "closed".to_string()));
        self.dead_wire = true;
        self.subscribed = false;
    }

    /// Reconcile the dead state against the bridge's closed mark —
    /// `wire_reason` is `closed_panes[machine].get(pane_id)`. The
    /// badge mirrors the mark exactly like the GPUI leg's
    /// `closed.contains_key(&pane_id)`: a cleared mark (ready / detail
    /// upgrade / offline→online, the issue #644 revival triggers)
    /// revives a wire-close dead, a mark appearing after the mount
    /// was created marks it, and engine death (`dead_wire == false`
    /// with `dead` set) is unaffected.
    pub fn reconcile_dead(&mut self, wire_reason: Option<&str>) {
        match (self.dead_wire, wire_reason) {
            (true, None) => {
                self.dead = None;
                self.dead_wire = false;
            }
            (false, Some(reason)) if self.dead.is_none() => {
                self.dead = Some(reason.to_string());
                self.dead_wire = true;
            }
            _ => {}
        }
    }

    /// `pane.scroll_changed` → engine viewport projection.
    pub fn feed_host_scroll(&mut self, info: HostScrollInfo) -> Result<(), String> {
        // any delivered report arms the host-scroll contract — the
        // deferred snapshot seed must not push a second, staler one
        self.host_scroll_seeded = true;
        self.surface.host_scroll_changed(info)
    }

    /// Arm the surface's host-scroll contract from the mount-time
    /// `pane_scroll` snapshot once the grid is measured — the TS
    /// `session.snapshot` → `hostScrollChanged` seed (issue #1636).
    /// Until armed, selection coordinates stay in engine space and
    /// detach from the host viewport on the first scroll. A no-op
    /// before the first measure and after the first seed.
    pub fn seed_host_scroll_once(&mut self) {
        if self.host_scroll_seeded || !self.scroll_seed_known {
            return;
        }
        let Some(rows) = self
            .surface
            .metrics()
            .map(|s| i64::from(s.rows))
            .filter(|r| *r > 0)
        else {
            return;
        };
        self.host_scroll_seeded = true;
        let _ = self.feed_host_scroll(HostScrollInfo {
            offset_from_bottom: self.scroll.offset,
            max_offset_from_bottom: self.scroll.max,
            viewport_rows: rows,
        });
    }

    fn send_input(&mut self, bytes: Vec<u8>) {
        let len = bytes.len();
        let channel = self.channel.clone();
        self.egress.input(move || channel.input(&bytes), len);
    }

    /// herdr v22 interprets a complete paste frame using the target's live
    /// bracketed-paste mode. Use the same attach queue as keys.
    fn paste_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let mut bytes = Vec::with_capacity(text.len() + 12);
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend(
            text.bytes()
                .map(|byte| if byte == 0x1b { b' ' } else { byte }),
        );
        bytes.extend_from_slice(b"\x1b[201~");
        self.send_input(bytes);
    }

    /// Raw bytes into the pane's pty via the attach `terminal_input`
    /// channel — the awaiting-input badge's "Send Enter" (issue #1248):
    /// the same wire route engine-emitted `HostAction::Input` takes,
    /// bypassing the key encoder since the byte sequence is fixed.
    pub fn send_input_bytes(&mut self, data: &[u8]) {
        let data = data.to_vec();
        let len = data.len();
        let channel = self.channel.clone();
        self.egress.input(move || channel.input(&data), len);
    }

    /// `pane.link.resolve` hover probe — returns the wire id the host
    /// correlates back through `rpc_result` (issue #751).
    pub fn link_resolve(&mut self, col: i64, row: i64) -> String {
        self.channel.link_resolve(col, row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{FontKind, FontSet, Input, KeyCode, Mods, Shortcut};
    use terminal_surface::{MeasureInput, SurfaceRect};

    use crate::terminal::surface::SurfaceConfig;

    /// Recording send sink + flag probes — the fixture stand-in for a
    /// `SessionHub`.
    struct Fixture {
        sent: Arc<Mutex<Vec<Value>>>,
        writable: Arc<AtomicBool>,
        operator: Arc<AtomicBool>,
        intents: Arc<AtomicU64>,
    }

    impl Fixture {
        fn new(writable: bool, operator: bool) -> Self {
            Self {
                sent: Arc::new(Mutex::new(Vec::new())),
                writable: Arc::new(AtomicBool::new(writable)),
                operator: Arc::new(AtomicBool::new(operator)),
                intents: Arc::new(AtomicU64::new(0)),
            }
        }

        fn channel(&self) -> AttachChannel {
            let sent = Arc::clone(&self.sent);
            let writable = Arc::clone(&self.writable);
            let operator = Arc::clone(&self.operator);
            AttachChannel::new(
                "local",
                "w1:p1",
                Arc::new(move |frame: Value| sent.lock().unwrap().push(frame)),
                AttachProbes {
                    writable: Arc::new(move || writable.load(Ordering::Relaxed)),
                    operator: Arc::new(move || operator.load(Ordering::Relaxed)),
                },
            )
        }

        fn attach(&self) -> TerminalAttach {
            let (options, parts) = session_options(1000, Arc::new(Mutex::new(None)));
            let mut surface = TerminalSurface::new(
                options,
                SurfaceConfig {
                    has_on_mouse: true,
                    has_on_wheel: true,
                    ..SurfaceConfig::default()
                },
                &FontSet::default(),
                FontKind::Mono,
            )
            .expect("surface");
            surface
                .measure_host(MeasureInput {
                    host_width: 144.0,
                    host_height: 57.6,
                    advance: 7.2,
                    probe_line_height: 14.4,
                    dpr: 1.0,
                })
                .expect("measure");
            let intents = Arc::clone(&self.intents);
            TerminalAttach::new(
                surface,
                self.channel(),
                ScrollInfo { offset: 0, max: 0 },
                parts.replies,
                None,
                Some(Arc::new(move || {
                    intents.fetch_add(1, Ordering::Relaxed);
                })),
                None,
            )
        }

        fn frames(&self) -> Vec<Value> {
            self.sent.lock().unwrap().clone()
        }

        fn types(&self) -> Vec<String> {
            self.frames()
                .iter()
                .filter_map(|f| f.get("type").and_then(Value::as_str).map(str::to_string))
                .collect()
        }
    }

    fn type_text(t: &mut TerminalAttach, text: &str) {
        let mut input = Input::default();
        input.text.push_str(text);
        t.surface.feed_input(&input).expect("feed");
        t.pump();
    }

    #[test]
    fn subscribe_carries_operator_flag_and_takeover() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.channel().set_takeover(true);
        // subscribe needs &mut for interior mutability only via channel —
        // takeover lives behind AtomicBool so a shared ref arms it.
        t.subscribe();
        t.subscribe(); // idempotent
        let frames = f.frames();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], "subscribe_terminal");
        assert_eq!(frames[0]["writable"], true);
        assert_eq!(frames[0]["takeover"], true);
        assert_eq!(frames[0]["paneId"], "w1:p1");
    }

    #[test]
    fn writable_input_flushes_terminal_input_frame() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        type_text(&mut t, "hi");
        let frames = f.frames();
        let input = frames
            .iter()
            .find(|fr| fr["type"] == "terminal_input")
            .expect("terminal_input frame");
        assert_eq!(
            herdr_bridge::base64_decode(input["data"].as_str().unwrap()),
            Some(b"hi".to_vec())
        );
    }

    #[test]
    fn send_input_bytes_flushes_terminal_input_frame() {
        // Issue #1248: the badge's "Send Enter" rides the same
        // `terminal_input` wire route as engine `HostAction::Input`.
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        t.send_input_bytes(b"\r");
        let frames = f.frames();
        let input = frames
            .iter()
            .find(|fr| fr["type"] == "terminal_input")
            .expect("terminal_input frame");
        assert_eq!(
            herdr_bridge::base64_decode(input["data"].as_str().unwrap()),
            Some(b"\r".to_vec())
        );
    }

    #[test]
    fn observe_mode_buffers_input_until_promotion() {
        let f = Fixture::new(false, false);
        let mut t = f.attach();
        t.subscribe();
        assert_eq!(f.frames()[0]["writable"], false);
        type_text(&mut t, "hi");
        // Buffered: intent fired, no terminal_input frame yet.
        assert_eq!(f.intents.load(Ordering::Relaxed), 1);
        assert!(!f.types().contains(&"terminal_input".to_string()));
        // Promotion: writable flips, sync flushes behind the mode flip.
        f.writable.store(true, Ordering::Relaxed);
        t.sync();
        assert!(f.types().contains(&"terminal_input".to_string()));
    }

    #[test]
    fn demotion_discards_buffered_ops() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        // Demote before any input: last_writable true→false must not
        // corrupt state; then observe-mode input buffers.
        f.writable.store(false, Ordering::Relaxed);
        t.sync();
        type_text(&mut t, "stale");
        assert!(!f.types().contains(&"terminal_input".to_string()));
        // Re-promote: the buffered op flushes (it was queued in the
        // current observe epoch, not a stale one).
        f.writable.store(true, Ordering::Relaxed);
        t.sync();
        assert!(f.types().contains(&"terminal_input".to_string()));
    }

    #[test]
    fn observe_wheel_sends_pane_scroll_rpc_not_terminal_scroll() {
        let f = Fixture::new(false, false);
        let mut t = f.attach();
        t.set_scroll(ScrollInfo { offset: 4, max: 10 });
        t.subscribe();
        // Drive a wheel HostAction through the surface: pointer over
        // the rect then scroll.
        let rect = SurfaceRect {
            left: 0.0,
            top: 0.0,
        };
        let mut input = Input::default();
        input.pointer = Some((10.0, 10.0));
        input.scroll = 48.0; // ~3 lines down at 14.4px line height
        t.surface.feed_pointer(&input, rect).expect("wheel");
        t.surface.tick_frame(16.0).expect("tick");
        t.pump();
        let frames = f.frames();
        assert!(
            frames
                .iter()
                .any(|fr| fr["type"] == "rpc" && fr["method"] == "pane.scroll"),
            "observe wheel must emit pane.scroll rpc: {frames:?}"
        );
        assert!(
            !frames.iter().any(|fr| fr["type"] == "terminal_scroll"),
            "observe wheel must not emit terminal_scroll: {frames:?}"
        );
    }

    #[test]
    fn writable_wheel_sends_terminal_scroll() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        let rect = SurfaceRect {
            left: 0.0,
            top: 0.0,
        };
        let mut input = Input::default();
        input.pointer = Some((10.0, 10.0));
        input.scroll = 48.0;
        t.surface.feed_pointer(&input, rect).expect("wheel");
        t.surface.tick_frame(16.0).expect("tick");
        t.pump();
        let frames = f.frames();
        assert!(
            frames.iter().any(|fr| fr["type"] == "terminal_scroll"),
            "writable wheel must emit terminal_scroll: {frames:?}"
        );
    }

    #[test]
    fn resize_after_subscribe_emits_terminal_resize() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        // A different grid measure resizes the engine → Resize action.
        t.surface
            .measure_host(MeasureInput {
                host_width: 288.0,
                host_height: 115.2,
                advance: 7.2,
                probe_line_height: 14.4,
                dpr: 1.0,
            })
            .expect("remeasure");
        t.pump();
        let resize = f
            .frames()
            .into_iter()
            .find(|fr| fr["type"] == "terminal_resize")
            .expect("terminal_resize frame");
        // #1423: the measured cell metrics ride the resize as px so
        // herdr's `cell_size.is_known()` gate opens for kitty graphics.
        assert_eq!(resize["cellWidthPx"], 7);
        assert_eq!(resize["cellHeightPx"], 14);
    }

    #[test]
    fn feed_closed_marks_dead_and_unsubscribes() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        t.feed_closed(Some("pane gone".into()));
        assert_eq!(t.dead.as_deref(), Some("pane gone"));
        t.unsubscribe(); // already unsubscribed — no duplicate frame
        let unsubs = f
            .frames()
            .iter()
            .filter(|fr| fr["type"] == "unsubscribe_terminal")
            .count();
        assert_eq!(unsubs, 0);
    }

    #[test]
    fn wire_close_dead_revives_with_closed_mark() {
        // Issue #1215: `terminal_closed` (e.g. `machine_idle`) marks the
        // mount dead, but the mark mirrors the bridge's `closed_panes`
        // — once a revival trigger clears it, the badge must clear too
        // or the pane stays bricked after the attach resubscribes.
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.feed_closed(Some("machine_idle".into()));
        assert_eq!(t.dead.as_deref(), Some("machine_idle"));
        // Mark still present → dead persists.
        t.reconcile_dead(Some("machine_idle"));
        assert_eq!(t.dead.as_deref(), Some("machine_idle"));
        // Revival trigger cleared the mark → dead clears.
        t.reconcile_dead(None);
        assert!(t.dead.is_none());
        // A mark appearing for a never-closed mount marks it too —
        // the badge mirrors `closed_panes` like the GPUI leg.
        t.reconcile_dead(Some("pane gone"));
        assert_eq!(t.dead.as_deref(), Some("pane gone"));
    }

    #[test]
    fn engine_dead_is_not_revoked_by_closed_mark() {
        // `HostAction::Dead` is surface death, not a wire close — the
        // closed_panes reconcile must not revive it.
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.dispatch(
            HostAction::Dead {
                message: "engine".into(),
            },
            &mut AttachPump::default(),
        );
        assert_eq!(t.dead.as_deref(), Some("engine"));
        t.reconcile_dead(None);
        assert_eq!(t.dead.as_deref(), Some("engine"));
        // A wire mark must not overwrite engine death either.
        t.reconcile_dead(Some("machine_idle"));
        assert_eq!(t.dead.as_deref(), Some("engine"));
    }

    #[test]
    fn paste_text_emits_one_mode_aware_attach_frame() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.paste_text("日本語\n\u{1b}[201~b\r\n");
        let frames = f.frames();
        let input = frames
            .iter()
            .find(|frame| frame["type"] == "terminal_input")
            .expect("terminal input frame");
        let bytes = herdr_bridge::base64_decode(input["data"].as_str().unwrap()).unwrap();
        // An ESC from the clipboard cannot terminate the transport frame.
        assert_eq!(bytes, "\x1b[200~日本語\n [201~b\r\n\x1b[201~".as_bytes());
    }

    #[test]
    fn paste_promotes_observing_pane_only() {
        // Observe mode: paste promotes and waits for the writable link.
        let observing = Fixture::new(false, false);
        let mut t = observing.attach();
        t.paste_text("hi");
        assert_eq!(observing.intents.load(Ordering::Relaxed), 1);
        assert!(observing.frames().is_empty());
        observing.writable.store(true, Ordering::Relaxed);
        t.sync();
        assert_eq!(observing.frames()[0]["type"], "terminal_input");

        // Already writable: no promotion needed.
        let writable = Fixture::new(true, true);
        let mut t = writable.attach();
        t.paste_text("hi");
        assert_eq!(writable.intents.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn inbound_data_reaches_engine_and_pump_repaints() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.feed_data(b"hello\r\n").expect("write");
        let out = t.pump();
        assert!(out.repaint, "engine output must request a repaint");
    }

    /// Issue #1181/#440: a committed non-empty selection writes the OS
    /// clipboard *only* when `copyOnSelect` is on (default OFF) —
    /// `terminal-view`'s `self.clipboard` gate parity.
    #[test]
    fn selection_commit_respects_copy_on_select() {
        use std::cell::RefCell;

        for enabled in [false, true] {
            let clip = Rc::new(RefCell::new(Vec::<String>::new()));
            let sink = Rc::clone(&clip);
            let f = Fixture::new(true, true);
            let (options, parts) = session_options(1000, Arc::new(Mutex::new(None)));
            let mut surface = TerminalSurface::new(
                options,
                SurfaceConfig {
                    has_on_mouse: true,
                    has_on_wheel: true,
                    ..SurfaceConfig::default()
                },
                &FontSet::default(),
                FontKind::Mono,
            )
            .expect("surface");
            surface
                .measure_host(MeasureInput {
                    host_width: 144.0,
                    host_height: 57.6,
                    advance: 7.2,
                    probe_line_height: 14.4,
                    dpr: 1.0,
                })
                .expect("measure");
            let intents = Arc::clone(&f.intents);
            let mut t = TerminalAttach::new(
                surface,
                f.channel(),
                ScrollInfo { offset: 0, max: 0 },
                parts.replies,
                Some(Rc::new(move |text: String| {
                    sink.borrow_mut().push(text);
                })),
                Some(Arc::new(move || {
                    intents.fetch_add(1, Ordering::Relaxed);
                })),
                None,
            );
            let flag = Rc::new(Cell::new(enabled));
            t.set_copy_on_select(Rc::clone(&flag));

            t.feed_data(b"hello world, this is selectable text\r\n")
                .expect("write");
            t.pump();

            // Primary-drag across the first row — commits on release.
            let rect = SurfaceRect {
                left: 0.0,
                top: 0.0,
            };
            let mut input = Input::default();
            input.pointer = Some((5.0, 5.0));
            t.surface.feed_pointer(&input, rect).expect("hover");
            input.pressed = true;
            t.surface.feed_pointer(&input, rect).expect("press");
            input.pressed = false;
            input.down = true;
            input.pointer = Some((120.0, 5.0));
            t.surface.feed_pointer(&input, rect).expect("drag");
            input.down = false;
            input.released = true;
            t.surface.feed_pointer(&input, rect).expect("release");
            t.pump();

            let writes = clip.borrow();
            assert_eq!(
                writes.is_empty(),
                !enabled,
                "copy_on_select={enabled}: clipboard writes {writes:?}"
            );
            if enabled {
                assert!(
                    writes.iter().any(|t| t.contains("hello")),
                    "committed text missing: {writes:?}"
                );
            }
        }
    }
    /// Issue #1275: OSC 52 writes route by location — `standard` to
    /// the platform clipboard queue, `selection` to the app-global
    /// selection slot, `primary` dropped (no primary selection).
    #[test]
    fn osc52_writes_route_by_location() {
        use terminal_core::engine::{ClipboardContent, ClipboardLocation};
        use terminal_core::session::ClipboardWriteEffect;

        let slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let (options, parts) = session_options(1000, Arc::clone(&slot));
        let write = |location| ClipboardWriteEffect {
            location,
            contents: vec![ClipboardContent {
                mime: "text/plain".into(),
                data: b"sel-text".to_vec(),
            }],
        };
        let mut cb = options.callbacks.on_clipboard_write.expect("clipboard cb");

        cb(&write(ClipboardLocation::Selection)).expect("selection");
        assert_eq!(slot.lock().unwrap().as_deref(), Some("sel-text"));
        assert!(parts.clip_writes.lock().unwrap().is_empty());

        cb(&write(ClipboardLocation::Standard)).expect("standard");
        assert_eq!(parts.clip_writes.lock().unwrap().as_slice(), ["sel-text"]);
        // standard writes do not touch the selection slot
        assert_eq!(slot.lock().unwrap().as_deref(), Some("sel-text"));

        cb(&write(ClipboardLocation::Primary)).expect("primary");
        assert_eq!(parts.clip_writes.lock().unwrap().len(), 1);
    }

    /// Issue #1275: `SelectionPaste` resolves the app-global slot and
    /// delivers through `paste_text` (the ordered `terminal_input`
    /// attach frame, #938); an empty slot is a no-op like Ghostty's
    /// UNAVAILABLE clipboard read.
    #[test]
    fn selection_paste_resolves_slot_through_send_input() {
        let slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(Some("picked".into())));
        let (options, parts) = session_options(1000, Arc::clone(&slot));
        let f = Fixture::new(true, true);
        let mut surface = TerminalSurface::new(
            options,
            SurfaceConfig {
                has_on_mouse: true,
                has_on_wheel: true,
                ..SurfaceConfig::default()
            },
            &FontSet::default(),
            FontKind::Mono,
        )
        .expect("surface");
        surface
            .measure_host(MeasureInput {
                host_width: 144.0,
                host_height: 57.6,
                advance: 7.2,
                probe_line_height: 14.4,
                dpr: 1.0,
            })
            .expect("measure");
        let intents = Arc::clone(&f.intents);
        let mut t = TerminalAttach::new(
            surface,
            f.channel(),
            ScrollInfo { offset: 0, max: 0 },
            parts.replies,
            None,
            Some(Arc::new(move || {
                intents.fetch_add(1, Ordering::Relaxed);
            })),
            Some(Arc::clone(&slot)),
        );

        t.dispatch(HostAction::SelectionPaste, &mut AttachPump::default());
        let input = f
            .frames()
            .into_iter()
            .find(|fr| fr["type"] == "terminal_input")
            .expect("terminal_input frame");
        let bytes = herdr_bridge::base64_decode(input["data"].as_str().unwrap()).unwrap();
        assert_eq!(bytes, b"\x1b[200~picked\x1b[201~");

        // empty slot: request resolves to nothing
        *slot.lock().unwrap() = None;
        t.dispatch(HostAction::SelectionPaste, &mut AttachPump::default());
        assert_eq!(
            f.frames()
                .iter()
                .filter(|fr| fr["type"] == "terminal_input")
                .count(),
            1
        );
    }

    /// `search_selection`/`end_search` chords (issue #1414) surface as
    /// find-bar requests the host applies to its per-pane `FindBar`.
    #[test]
    fn search_chords_dispatch_to_find_requests() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        let mut out = AttachPump::default();
        t.dispatch(
            HostAction::SearchSelection {
                text: "alpha".into(),
            },
            &mut out,
        );
        t.dispatch(HostAction::EndSearch, &mut out);
        assert_eq!(
            out.find_requests,
            vec![
                FindRequest::SearchSelection {
                    text: "alpha".into()
                },
                FindRequest::EndSearch,
            ]
        );
    }

    fn chord_input(key: char, mods: Mods) -> Input {
        let mut input = Input::default();
        input.shortcuts.push(Shortcut {
            key: KeyCode::Char(key),
            mods,
        });
        input
    }

    #[test]
    fn search_selection_chord_requests_seeded_find() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        t.feed_data(b"alpha one\r\nbeta two\r\n").expect("feed");
        // select_all (platform chord) so `search_selection` has text —
        // Cmd+A on macOS, Ctrl+Shift+A elsewhere (issue #1414).
        let (key, mods) = if cfg!(target_os = "macos") {
            (
                KeyCode::Char('a'),
                Mods {
                    cmd: true,
                    ctrl: false,
                    alt: false,
                    shift: false,
                },
            )
        } else {
            (
                KeyCode::Char('a'),
                Mods {
                    cmd: false,
                    ctrl: true,
                    alt: false,
                    shift: true,
                },
            )
        };
        let mut select = Input::default();
        select.shortcuts.push(Shortcut { key, mods });
        t.surface.feed_input(&select).expect("select all");
        t.pump();

        // super+e -> `SearchSelection` carrying the selection text.
        t.surface
            .feed_input(&chord_input(
                'e',
                Mods {
                    cmd: true,
                    ctrl: false,
                    alt: false,
                    shift: false,
                },
            ))
            .expect("search_selection");
        let pump = t.pump();
        assert!(
            pump.find_requests.iter().any(|r| matches!(
                r,
                FindRequest::SearchSelection { text } if text.contains("alpha")
            )),
            "expected seeded SearchSelection request: {:?}",
            pump.find_requests
        );
    }

    #[test]
    fn end_search_chord_requests_close_only_while_active() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        t.subscribe();
        t.feed_data(b"alpha one\r\nbeta two\r\n").expect("feed");
        let end = || {
            chord_input(
                'f',
                Mods {
                    cmd: true,
                    ctrl: false,
                    alt: false,
                    shift: true,
                },
            )
        };

        // No active search — Ghostty's `self.search == null` fall-through.
        t.surface.feed_input(&end()).expect("feed");
        assert!(t.pump().find_requests.is_empty());

        // Arm the engine search, press again -> `EndSearch` once; the
        // core clears `search_active` so a repeat falls through.
        t.surface.search("alpha").expect("search");
        t.surface.feed_input(&end()).expect("feed");
        assert_eq!(t.pump().find_requests, vec![FindRequest::EndSearch]);
        t.surface.feed_input(&end()).expect("feed");
        assert!(t.pump().find_requests.is_empty());
    }

    /// Issue #1652: drag-select while the host viewport is scrolled
    /// must still produce a selection. The attach stream delivers
    /// viewport snapshots, so the engine holds no scrollback
    /// (`scrollback = 0`, `viewport_top = 0`) — the surface must map
    /// pointer rows onto engine rows 0.. rather than collapsing every
    /// row onto kept-row 0.
    #[test]
    fn select_while_host_scrolled() {
        let f = Fixture::new(true, true);
        let mut t = f.attach();
        // Fill the 4-row grid exactly — nothing scrolls off.
        t.feed_data(b"a0\r\na1\r\na2\r\na3").expect("write");
        t.pump();
        t.feed_host_scroll(HostScrollInfo {
            offset_from_bottom: 40,
            max_offset_from_bottom: 74,
            viewport_rows: 4,
        })
        .expect("host scroll");
        let rect = SurfaceRect { left: 0.0, top: 0.0 };
        let mut input = Input::default();
        input.pointer = Some((10.0, 10.0));
        t.surface.feed_pointer(&input, rect).expect("hover");
        input.pressed = true;
        t.surface.feed_pointer(&input, rect).expect("press");
        input.pressed = false;
        input.down = true;
        input.pointer = Some((100.0, 30.0));
        t.surface.feed_pointer(&input, rect).expect("drag");
        input.down = false;
        input.released = true;
        t.surface.feed_pointer(&input, rect).expect("release");
        t.pump();
        let sel = t.surface.get_selection_text().expect("sel text");
        assert!(
            sel.contains("a2"),
            "selection must reach the dragged-to row, got {sel:?}"
        );
    }
}
