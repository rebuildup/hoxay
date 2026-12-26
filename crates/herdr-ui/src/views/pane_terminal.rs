//! Per-pane terminal attach state (issue #641): one [`TerminalView`]
//! GPUI entity plus the bridge egress that carries its host output.
//!
//! Mirrors `src/components/pane/terminal.tsx` + `src/lib/pane/operator.ts`:
//!
//! - **Attach lifecycle** — the view subscribes `subscribe_terminal`
//!   with `writable:false` (ObserveTerminal, issue #571) once the
//!   surface reports its grid; `writable:true` only when the session
//!   already granted this pane the operator role. Detach sends
//!   `unsubscribe_terminal` and disposes the surface.
//! - **Egress gating (issue #584)** — every attach-bound op goes
//!   through [`AttachEgress`]: while the slot observes, user input
//!   (keys, IME commits, encoded mouse/wheel reports, paste bytes)
//!   calls `operator_intent` and buffers in order; engine query
//!   replies buffer without promoting; promotion flushes behind the
//!   mode flip so the first keystroke is never lost. A writable→observe
//!   demotion discards the queue — a stale keystroke must never flush
//!   onto a later promotion.
//! - **Scroll** — wheel on a writable pane sends `terminal_scroll`
//!   (AttachScroll, server-arbitrated); on an observe pane it moves the
//!   shared viewport through the `pane.scroll` RPC via
//!   `observe_scroll_target`, exactly like the TS host. The C4
//!   per-client `ClientViewport` still tracks offsets locally and its
//!   `ScrollViewport` reports are forwarded as `pane.scroll` targets —
//!   the only scroll authority herdr protocol v22 exposes (per-client
//!   independence stays an advertised-unavailable capability, C5.8).
//! - **History (C3)** — `TerminalDataPlane::plan_history_delivery`
//!   fetches are surfaced as dropped-and-counted: `AttachHistoryRead`/
//!   `TerminalHistoryPage` are v23+ wire forms that do not exist yet,
//!   so no page is fabricated.
//!
//! Everything the handlers emit lands in [`PaneLink::outbox`] (a bounded
//! diagnostic ledger) before it reaches the hub — tests and diagnostics
//! can assert the exact client frames without a live herdr.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::forensics::Forensics;
use gpui::{AppContext, Hsla};
use herdr_bridge::client_session::SessionHub;
use herdr_bridge::egress::{
    observe_scroll_target, AttachEgress, AttachEgressOptions, MouseActionKind, ScrollInfo,
};
use serde_json::{json, Value};
use terminal_core::SessionOptions;
use terminal_surface::SurfaceColors;
use terminal_view::{
    GpuiTextMetrics, HostAction, SurfaceConfig, SurfaceHandlers, TerminalSurface, TerminalView,
    TerminalViewConfig,
};
use ui_kit::tokens::Palette;

/// Bound on the diagnostic frame ledger — the TS bridge has no such
/// log; this exists for tests/diagnostics only and never gates sends.
const OUTBOX_MAX: usize = 512;

/// BEL indicator lifetime — the 900 ms dot `PaneTerminal.tsx` `onBell`
/// shows (`setTimeout(() => setBell(false), 900)`, issue #752). Each
/// new bell re-arms it; the view polls/drains on its own cadence.
pub const BELL_VISIBLE_MS: u64 = 900;

/// Stable per-pane viewport client id for the C4 data plane — FNV-1a
/// with the low bit set so the id is never 0 (same scheme as
/// `ui-test-host::pane_client_id`).
pub fn pane_client_id(pane_id: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in pane_id.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h | 1
}

/// `#rrggbb` for a palette colour — `SurfaceColors` speaks CSS strings.
fn hsla_hex(c: Hsla) -> String {
    let rgba = c.to_rgb();
    format!(
        "#{:02x}{:02x}{:02x}",
        (rgba.r * 255.0).round() as u8,
        (rgba.g * 255.0).round() as u8,
        (rgba.b * 255.0).round() as u8,
    )
}

/// Bridge-side send path shared by every egress closure: records the
/// frame in the diagnostic ledger, then routes it through the hub's
/// codec guard exactly like `BridgeHost::send_client_frame`.
#[derive(Clone)]
pub struct PaneLink {
    pub machine: String,
    pub pane_id: String,
    /// `None` in fixture mounts — frames are ledgered but never sent.
    pub hub: Option<Arc<SessionHub>>,
    /// Fixture mounts have no attach slot: report writable/operator so
    /// egress ops reach the ledger immediately instead of buffering
    /// against a promotion that can never land.
    fixture_writable: bool,
    /// `subscribe_terminal`'s takeover flag (issue #644): set when the
    /// user takes over a pane whose attach was refused (`attached
    /// client` close reason) — mirrors the TS `takeover` state in
    /// `PaneTerminal.tsx`.
    pub takeover: bool,
    /// Diagnostic frame ledger (bounded).
    pub outbox: Arc<Mutex<Vec<Value>>>,
    /// Stall-forensics probe (issue #715) — attach-frame ledger +
    /// `pane.scroll` RPC sends land here. `None` only in bare test
    /// constructions.
    pub forensics: Option<Arc<Mutex<Forensics>>>,
}

impl PaneLink {
    pub fn new(
        machine: String,
        pane_id: String,
        hub: Option<Arc<SessionHub>>,
        outbox: Arc<Mutex<Vec<Value>>>,
    ) -> Self {
        Self {
            machine,
            pane_id,
            hub,
            fixture_writable: false,
            takeover: false,
            outbox,
            forensics: None,
        }
    }

    /// Fixture/test mount: no hub, but behave as a writable attach so
    /// handlers emit frames into the diagnostic ledger.
    pub fn new_fixture(machine: String, pane_id: String, outbox: Arc<Mutex<Vec<Value>>>) -> Self {
        Self {
            machine,
            pane_id,
            hub: None,
            fixture_writable: true,
            takeover: false,
            outbox,
            forensics: None,
        }
    }

    /// Record + dispatch one client frame (`{"type": ..., ...}`).
    pub fn send(&self, frame: Value) {
        {
            let mut log = self.outbox.lock().unwrap();
            if log.len() >= OUTBOX_MAX {
                log.remove(0);
            }
            log.push(frame.clone());
        }
        self.note_forensics(&frame);
        if let Some(hub) = &self.hub {
            if let Ok(frame) = protocol_codec::decode_client_frame(&frame) {
                hub.handle_frame(&frame);
            }
        }
    }

    /// Forensics hooks (issue #715): `subscribe_terminal` enters the
    /// pending-frame ledger (resolved by first `terminal_data`,
    /// `terminal_closed`, unsubscribe or detach — resolved view-side
    /// in `AppView`); `unsubscribe_terminal` resolves it as dropped;
    /// `rpc` frames (observe-mode `pane.scroll`) join the pending-RPC
    /// ledger — they bypass `BridgeHost::send_client_frame`, so the
    /// link records them itself. Everything else is fire-and-forget
    /// on protocol v22 and stays unledgered.
    fn note_forensics(&self, frame: &Value) {
        let Some(forensics) = &self.forensics else {
            return;
        };
        let mut f = forensics.lock().unwrap();
        match frame.get("type").and_then(Value::as_str) {
            Some("subscribe_terminal") => {
                f.note_frame_sent("subscribe_terminal", &self.machine, &self.pane_id);
                f.note_attach();
            }
            Some("unsubscribe_terminal") => {
                f.note_frame_resolved(&self.machine, &self.pane_id);
                f.note_detach();
            }
            Some("rpc") => {
                let id = frame.get("id").and_then(Value::as_str).unwrap_or("");
                let method = frame
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let peer = frame
                    .get("machine")
                    .and_then(Value::as_str)
                    .unwrap_or(&self.machine);
                f.note_rpc_sent(id, "rpc", method, peer);
            }
            _ => {}
        }
    }

    pub(crate) fn terminal_input(&self, data: &[u8]) {
        self.send(json!({
            "type": "terminal_input",
            "machine": self.machine,
            "paneId": self.pane_id,
            "data": herdr_bridge::base64_encode(data),
        }));
    }

    fn terminal_resize(&self, cols: u32, rows: u32) {
        self.send(json!({
            "type": "terminal_resize",
            "machine": self.machine,
            "paneId": self.pane_id,
            "cols": cols,
            "rows": rows,
        }));
    }

    fn terminal_mouse(
        &self,
        action: &str,
        button: Option<&str>,
        column: f64,
        row: f64,
        modifiers: u8,
    ) {
        // The v22 codec requires integer cell coordinates
        // (`is_integer` = `fract() == 0.0`).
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
        self.send(frame);
    }

    fn terminal_scroll(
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
        self.send(frame);
    }

    pub fn subscribe_terminal(&self, cols: u32, rows: u32, writable: bool) {
        self.send(json!({
            "type": "subscribe_terminal",
            "machine": self.machine,
            "paneId": self.pane_id,
            "cols": cols,
            "rows": rows,
            "takeover": self.takeover,
            "writable": writable,
        }));
    }

    pub fn unsubscribe_terminal(&self) {
        self.send(json!({
            "type": "unsubscribe_terminal",
            "machine": self.machine,
            "paneId": self.pane_id,
        }));
    }

    /// `pane.send_input` — the mode-aware paste channel (issue #434,
    /// TS `deliverPanePaste`): herdr routes the body through
    /// `encode_api_text` and wraps it in `\x1b[200~…\x1b[201~` iff the
    /// pane enabled bracketed paste — the attach stream carries no
    /// DECSET state, so the client engine could never bracket. `keys`
    /// stays empty so only the encoded text is sent. ESC bytes are
    /// blanked like the TS `sanitizePasteText` so clipboard text cannot
    /// terminate the server-side bracket early.
    fn pane_send_input(&self, text: &str) {
        let sanitized = text.replace('\u{1b}', " ");
        self.send(json!({
            "type": "rpc",
            "id": format!("ui-paste-{}", herdr_ui_rpc_id()),
            "method": "pane.send_input",
            "params": { "pane_id": self.pane_id, "text": sanitized, "keys": [] },
            "machine": self.machine,
        }));
    }

    /// `pane.scroll` RPC — the v22 scroll authority for observe-mode
    /// wheel gestures, C4 `ScrollViewport` reports and the pane
    /// scrollbar (issues #584/#641/#1398).
    pub(crate) fn pane_scroll_to(&self, offset_from_bottom: i64) {
        self.send(json!({
            "type": "rpc",
            "id": format!("ui-scroll-{}", herdr_ui_rpc_id()),
            "method": "pane.scroll",
            "params": { "pane_id": self.pane_id, "offset_from_bottom": offset_from_bottom },
            "machine": self.machine,
        }));
    }

    /// `pane.focus` RPC — the link-press tail of the TS
    /// `onLinkPointerDown` (issue #751): activating a link is an
    /// explicit pane action, so the pane is focused first.
    pub fn pane_focus(&self) {
        self.send(json!({
            "type": "rpc",
            "id": format!("ui-focus-{}", herdr_ui_rpc_id()),
            "method": "pane.focus",
            "params": { "pane_id": self.pane_id },
            "machine": self.machine,
        }));
    }

    /// `pane.link.resolve` RPC with a caller-chosen id — the response
    /// correlates back through `rpc_result` (issue #751). `col`/`row`
    /// are visible-viewport cells (`viewport_row` on the wire).
    pub fn pane_link_resolve(&self, id: &str, col: i64, row: i64) {
        self.send(json!({
            "type": "rpc",
            "id": id,
            "method": "pane.link.resolve",
            "params": { "pane_id": self.pane_id, "col": col, "viewport_row": row },
            "machine": self.machine,
        }));
    }

    /// `pane.link.activate` RPC — the release-on-same-cell half of the
    /// link gesture (issue #751); the `rpc_result` payload's `url` is
    /// what the host opens in the OS browser.
    pub fn pane_link_activate(&self, id: &str, col: i64, row: i64) {
        self.send(json!({
            "type": "rpc",
            "id": id,
            "method": "pane.link.activate",
            "params": { "pane_id": self.pane_id, "col": col, "viewport_row": row },
            "machine": self.machine,
        }));
    }

    /// Current writable state of the pane's attach slot — the egress
    /// `writable` probe. Fixture mounts report their fixture flag.
    pub fn writable(&self) -> bool {
        match &self.hub {
            Some(h) => h.pane_writable(&self.machine, &self.pane_id),
            None => self.fixture_writable,
        }
    }

    /// Whether the session granted this pane the operator role — the
    /// subscribe-time `writable` decision.
    pub fn is_operator(&self) -> bool {
        match &self.hub {
            Some(h) => h.pane_is_operator(&self.machine, &self.pane_id),
            None => self.fixture_writable,
        }
    }
}

/// `rpc` id prefixes for the pane-link requests (issue #751). The
/// umbrella `lnk-` prefix is what `BridgeHost` exempts from
/// `machine_errors` — a resolve miss on a link-less pane or an older
/// herdr without `pane.link.*` is the designed inert fallback, not
/// machine ill-health (the TS `.catch(() => {})` parity).
pub const LINK_ID_PREFIX: &str = "lnk-";
pub const LINK_RESOLVE_PREFIX: &str = "lnk-res-";
pub const LINK_ACTIVATE_PREFIX: &str = "lnk-act-";

pub(crate) fn herdr_ui_rpc_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

/// Debounce state for the `pane.link.resolve` hover probe (issue
/// #751) — the TS `PaneTerminal.tsx` 120 ms timer: the cell under the
/// pointer and when it was first seen. `sent` latches once the RPC is
/// on the wire so a still pointer does not re-resolve every tick; a
/// cell change or a `None` probe resets it.
#[derive(Debug, Clone, Copy)]
pub struct LinkProbe {
    pub col: i64,
    pub row: i64,
    pub since: Instant,
    pub sent: bool,
}

/// Mutable per-pane IO state shared between the view's event handlers
/// (UI thread, `Rc`) and the bridge-facing closures (`Send` paths only
/// ever see [`PaneLink`]).
pub struct PaneIo {
    /// Attach-egress gate — input buffers while the slot observes.
    pub egress: AttachEgress,
    /// Server-authoritative scroll position for observe-mode wheel
    /// targets (`observe_scroll_target` input).
    pub scroll: ScrollInfo,
    /// Latest grid the surface measured — subscribe carries it, later
    /// changes go out as `terminal_resize`.
    pub grid: Option<(u32, u32)>,
    /// `subscribe_terminal` has been sent for the current attach.
    pub subscribed: bool,
    /// Last writable state seen by the sync pass — a true→false
    /// transition discards the egress queue (demotion, issue #584).
    pub last_writable: bool,
    /// Engine/attach death reason, surfaced as an honest pane badge.
    pub dead: Option<String>,
    /// Last BEL receipt — drives the 900 ms bell dot (issue #752).
    /// `None` while no bell is fresh; `AppView::sync_terminal_bells`
    /// drains the engine counter into this and expires stale marks.
    pub bell_at: Option<Instant>,
    /// Diagnostics: history-page fetches the data plane asked for that
    /// could not be delivered (C3 has no v22 wire form).
    pub history_fetches_dropped: u64,
    /// Pending `pane.link.resolve` hover probe (issue #751) — `None`
    /// while the pointer is off the surface.
    pub link_probe: Option<LinkProbe>,
    /// Whether link regions are currently installed on the surface —
    /// lets the sync pass skip redundant `set_link_regions` clears.
    pub link_regions_active: bool,
}

impl PaneIo {
    /// Build the egress gate for one pane: `writable` probes the live
    /// attach slot, `intent` promotes through `SessionHub::operator_intent`
    /// (the session layer decides demote/subscribe — issue #584).
    pub fn new(link: &PaneLink, scroll: ScrollInfo) -> Self {
        let writable_link = link.clone();
        let intent_link = link.clone();
        Self {
            egress: AttachEgress::new(AttachEgressOptions {
                writable: Box::new(move || writable_link.writable()),
                intent: Some(Box::new(move || {
                    if let Some(hub) = &intent_link.hub {
                        hub.operator_intent(&intent_link.machine, &intent_link.pane_id);
                    }
                })),
            }),
            scroll,
            grid: None,
            subscribed: false,
            last_writable: false,
            dead: None,
            bell_at: None,
            history_fetches_dropped: 0,
            link_probe: None,
            link_regions_active: false,
        }
    }

    /// Record a pane-link hover probe (issue #751) — the
    /// `on_link_probe` handler and the `inject_link_probe` test hook
    /// share this. A repeat of the current cell keeps the running
    /// debounce (the TS `link.cell` equality early-return); any other
    /// cell restarts it; `None` (pointer leave) clears it.
    pub fn set_link_probe(&mut self, cell: Option<(i64, i64)>) {
        match cell {
            Some((col, row))
                if self
                    .link_probe
                    .is_some_and(|p| p.col == col && p.row == row) => {}
            Some((col, row)) => {
                self.link_probe = Some(LinkProbe {
                    col,
                    row,
                    since: Instant::now(),
                    sent: false,
                });
            }
            None => self.link_probe = None,
        }
    }
}

/// The resolved terminal-settings inputs last applied to a surface —
/// compared field-wise (no per-render `String` key build, issue #741).
#[derive(Debug, Clone, PartialEq)]
pub struct AppliedSettings {
    /// Resolved font family — `None` for the surface default ("").
    pub font_family: Option<String>,
    pub font_size_bits: u64,
    /// `line_height` bits; `None` inside means "auto" (measure).
    pub line_height_bits: Option<u64>,
    pub scrollback: u32,
    pub copy_on_select: bool,
}

/// One mounted pane terminal: the GPUI entity, its surface model, the
/// IO gate, and the bridge link.
pub struct PaneTerminal {
    pub view: gpui::Entity<TerminalView>,
    /// Shared surface handle — attach bytes, scroll reports, metrics
    /// and memory registration all go through here without entity
    /// access (kept so the sync pass needs no `App` borrow).
    pub surface: Rc<RefCell<TerminalSurface<GpuiTextMetrics>>>,
    pub io: Rc<RefCell<PaneIo>>,
    pub link: PaneLink,
    /// Engine query-reply bytes waiting for the egress `reply` path —
    /// drained by the sync pass (the `on_reply` callback fires on the
    /// engine thread inside `Arc<Mutex>` guards, so it can only queue).
    pub replies: Arc<Mutex<VecDeque<Vec<u8>>>>,
    /// BEL count since the last drain — the `on_bell` callback only
    /// increments (same engine-thread constraint as `replies`); the
    /// sync pass turns a non-zero count into `PaneIo::bell_at`.
    pub bells: Arc<AtomicU64>,
    /// Out-of-band OSC 52 clipboard writes queued by
    /// `terminal_clipboard` bridge frames (issue #1101) — the wire
    /// carries no location/mime so they map to `standard` text. The
    /// render pass drains them through `cx.write_to_clipboard` (the
    /// engine callback has no `cx`, same constraint as `bells`).
    pub clip_writes: Arc<Mutex<Vec<String>>>,
    /// Diagnostic frame ledger shared with [`PaneLink::outbox`].
    pub outbox: Arc<Mutex<Vec<Value>>>,
    /// The [`SurfaceColors`] last pushed to this surface — the theme
    /// re-push pass compares against it so an unchanged palette skips
    /// `set_colors` (issue #644).
    pub colors: SurfaceColors,
    /// Settings-apply state last pushed to this surface (font family/
    /// size/line-height, scrollback cap, copy-on-select) — the sync
    /// pass compares field-wise each render and skips engine calls
    /// while it matches (issue #657). Stored as the *resolved* inputs
    /// so the per-render check allocates nothing (issue #741 — the
    /// previous `format!` key allocated one String per terminal per
    /// render).
    pub settings_applied: Option<AppliedSettings>,
    /// The mount-time `pane_scroll` snapshot answered — the sync pass
    /// arms the surface's host-scroll contract from it once the grid
    /// is measured (the TS `session.snapshot` → `hostScrollChanged`
    /// seed, issue #1636). `false` for fixture panes and for live
    /// panes whose snapshot had not landed at mount — those wait for
    /// the first `pane.scroll_changed`, which arms the core itself.
    pub host_scroll_seed_pending: bool,
    /// Background state last pushed to this surface
    /// (`background-opacity` + `background-image`, issue #807) — the
    /// sync pass compares against it like `colors`/`settings_applied`.
    pub bg_applied: Option<TerminalBackgroundState>,
}

/// Last background state pushed to a mounted surface — the resolved
/// inputs, so the per-render compare allocates nothing until an
/// actual Ghostty config change (issue #807).
#[derive(Clone, PartialEq)]
pub struct TerminalBackgroundState {
    /// `background-opacity` (window background alpha), default 1.
    pub opacity: f64,
    /// Resolved `background-image` identity — `None` = plain
    /// background color.
    pub image: Option<BackgroundImageState>,
}

/// One resolved `background-image` placement — path plus the scene
/// defaults already applied (`center`/`contain`/no-repeat/opacity 1,
/// the TS `setBackgroundImage` call-site defaults).
#[derive(Clone, PartialEq)]
pub struct BackgroundImageState {
    pub path: String,
    /// `background-image-opacity` (relative to `background-opacity`).
    pub opacity: f64,
    pub position: String,
    pub fit: String,
    pub repeat: bool,
    /// Natural pixel size — the decoded file's dimensions.
    pub width: u32,
    pub height: u32,
}

impl PaneTerminal {
    /// The diagnostics frame ledger for tests/diagnostics.
    pub fn frames(&self) -> Vec<Value> {
        self.outbox.lock().unwrap().clone()
    }

    /// Whether the 900 ms BEL dot is currently lit for this pane —
    /// the `bell` state `PaneTerminal.tsx` renders as the top-left
    /// dot (issue #752). Reads `PaneIo::bell_at`; expiry is enforced
    /// by the view's bell sync, this check is the render-time truth.
    pub fn bell_active(&self) -> bool {
        self.io
            .borrow()
            .bell_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(BELL_VISIBLE_MS))
    }
}

/// Host-action → client-frame mapping for one pane. All callbacks are
/// `Rc` (UI thread only); the `Send` requirement of egress `run`
/// closures is satisfied because they capture only [`PaneLink`].
fn surface_handlers(
    io: &Rc<RefCell<PaneIo>>,
    link: &PaneLink,
    selection_clipboard: &Arc<Mutex<Option<String>>>,
) -> SurfaceHandlers {
    let mut handlers = SurfaceHandlers::default();

    // ---- encoded user input: keys, IME commits, paste, engine-encoded
    // mouse/wheel reports — genuine operating intent (egress.input).
    {
        let io = Rc::clone(io);
        let link = link.clone();
        handlers.on_input = Some(Rc::new(move |bytes: &[u8]| {
            let data = bytes.to_vec();
            let len = data.len();
            let run_link = link.clone();
            io.borrow_mut()
                .egress
                .input(move || run_link.terminal_input(&data), len);
        }));
    }

    // ---- structured AttachMouse report: press is click intent,
    // motion/release only count inside a buffered press gesture.
    {
        let io = Rc::clone(io);
        let link = link.clone();
        handlers.on_mouse_report = Some(Rc::new(move |action: &HostAction| {
            let HostAction::MouseReport {
                action: kind,
                button,
                column,
                row,
                modifiers,
            } = action
            else {
                return;
            };
            let mouse_kind = match *kind {
                "press" | "repeat" => MouseActionKind::Press,
                "release" => MouseActionKind::Release,
                "motion" => MouseActionKind::Motion,
                _ => MouseActionKind::Moved,
            };
            let action_str = (*kind).to_string();
            let button_owned = (*button).map(|b| b.to_string());
            let (column, row, modifiers) = (*column, *row, *modifiers);
            let run_link = link.clone();
            io.borrow_mut().egress.mouse(mouse_kind, move || {
                run_link.terminal_mouse(
                    &action_str,
                    button_owned.as_deref(),
                    column,
                    row,
                    modifiers,
                );
            });
        }));
    }

    // ---- wheel: writable → AttachScroll (`terminal_scroll`); observe →
    // `pane.scroll` RPC through `observe_scroll_target`. Scrolling
    // history is viewing, never operating intent (issue #584).
    {
        let io = Rc::clone(io);
        let link = link.clone();
        handlers.on_wheel = Some(Rc::new(move |action: &HostAction| {
            let HostAction::Wheel {
                direction,
                lines,
                column,
                row,
                modifiers,
            } = action
            else {
                return;
            };
            let direction = *direction;
            let lines = *lines;
            let (column, row, modifiers) = (*column, *row, *modifiers);
            if link.writable() {
                link.terminal_scroll(direction, lines, column, row, modifiers);
                return;
            }
            let signed = if direction == "down" {
                lines as i64
            } else {
                -(lines as i64)
            };
            let target = {
                let guard = io.borrow();
                observe_scroll_target(guard.scroll, signed)
            };
            if let Some(target) = target {
                link.pane_scroll_to(target);
            }
        }));
    }

    // ---- C4 `ScrollViewport`: no `AttachScrollViewport` wire form on
    // protocol v22 — forward the client offset as a `pane.scroll` RPC
    // (the shared viewport authority; per-client independence remains
    // an advertised-unavailable capability).
    {
        let link = link.clone();
        handlers.on_scroll_viewport = Some(Rc::new(move |offset: u64| {
            link.pane_scroll_to(offset.min(i64::MAX as u64) as i64);
        }));
    }

    // ---- selection edge auto-scroll `scroll_request` (issue #1636):
    // before the core's host projection is armed it still emits the
    // relative request — resolve it to an absolute `pane.scroll` target
    // like the TS `onScrollRequest`. A local engine scroll would desync
    // the engine viewport from herdr's offset and strand selection
    // highlights on unrelated rows.
    {
        let io = Rc::clone(io);
        let link = link.clone();
        handlers.on_scroll_request = Some(Rc::new(move |direction: &'static str, lines: u32| {
            let signed = if direction == "up" {
                -(lines as i64)
            } else {
                lines as i64
            };
            let target = {
                let guard = io.borrow();
                observe_scroll_target(guard.scroll, signed)
            };
            if let Some(target) = target {
                link.pane_scroll_to(target);
            }
        }));
    }

    // ---- clipboard paste: newline-bearing insertText arrives as raw
    // text (issue #434) — deliver through `pane.send_input`, which
    // wraps bracketed paste iff the pane enabled mode 2004.
    {
        let link = link.clone();
        handlers.on_paste_text = Some(Rc::new(move |text: &str| {
            link.pane_send_input(text);
        }));
    }

    // ---- `paste_from_selection` chord (issue #1275): resolve the
    // app-global selection slot and deliver through the same
    // mode-aware channel — an empty slot is a no-op like Ghostty's
    // UNAVAILABLE clipboard read.
    {
        let link = link.clone();
        let slot = Arc::clone(selection_clipboard);
        handlers.on_selection_paste = Some(Rc::new(move || {
            let text = slot.lock().unwrap().clone();
            if let Some(text) = text.filter(|t| !t.is_empty()) {
                link.pane_send_input(&text);
            }
        }));
    }

    // ---- C3 history pages: `AttachHistoryRead` is v23+ surface — the
    // fetch is counted and dropped, never fabricated.
    {
        let io = Rc::clone(io);
        handlers.on_history_fetch = Some(Rc::new(move |_fetch| {
            io.borrow_mut().history_fetches_dropped += 1;
        }));
    }

    // ---- pane links (issue #751): hover probe → debounced
    // `pane.link.resolve` (the sync pass fires it), press → operator
    // intent + `pane.focus`, release-on-cell → `pane.link.activate`.
    {
        let io = Rc::clone(io);
        handlers.on_link_probe = Some(Rc::new(move |cell: Option<(i64, i64)>| {
            io.borrow_mut().set_link_probe(cell);
        }));
    }
    {
        let link = link.clone();
        handlers.on_link_press = Some(Rc::new(move |_col: i64, _row: i64| {
            // TS `onLinkPointerDown`: activating a link is an explicit
            // action on the pane — promote to operator, then focus
            // (`intentRef.current?.()` + `pane.focus` rpc).
            if let Some(hub) = &link.hub {
                hub.operator_intent(&link.machine, &link.pane_id);
            }
            link.pane_focus();
        }));
    }
    {
        let link = link.clone();
        handlers.on_link_activate = Some(Rc::new(move |col: i64, row: i64| {
            let id = format!("{}{}", LINK_ACTIVATE_PREFIX, herdr_ui_rpc_id());
            link.pane_link_activate(&id, col, row);
        }));
    }

    // ---- grid changes → `terminal_resize` once subscribed (resize
    // flows on observe links too — it is not input-class).
    {
        let io = Rc::clone(io);
        let link = link.clone();
        handlers.on_resize = Some(Rc::new(move |cols: u32, rows: u32| {
            let mut guard = io.borrow_mut();
            guard.grid = Some((cols, rows));
            if guard.subscribed {
                link.terminal_resize(cols, rows);
            }
        }));
    }

    // ---- engine death → honest pane state.
    {
        let io = Rc::clone(io);
        handlers.on_dead = Some(Rc::new(move |message: &str| {
            io.borrow_mut().dead = Some(message.to_string());
        }));
    }

    handlers
}

/// `SurfaceColors` from the ui-kit terminal palette roles, including
/// the full 16-slot ANSI ramp (`Palette::terminal_ansi`, ported from
/// the TS `FALLBACK_ANSI`/`FALLBACK_ANSI_LIGHT` in `src/lib/prefs/theme.ts`).
/// `cursor_text` is the Ghostty `cursor-text` value while appearance
/// sync is active (issue #807; `None` keeps the engine default).
pub(crate) fn surface_colors(p: &Palette, cursor_text: Option<&str>) -> SurfaceColors {
    SurfaceColors {
        foreground: hsla_hex(p.terminal_foreground),
        background: hsla_hex(p.terminal_background),
        cursor: hsla_hex(p.terminal_cursor),
        cursor_text: cursor_text.map(str::to_string),
        ansi: p.terminal_ansi.iter().map(|c| hsla_hex(*c)).collect(),
    }
}

/// Build the `SessionOptions` for one pane: default 80x24 grid (the
/// surface re-measures on first paint and `terminal_resize` corrects
/// the pty) plus the `on_reply` queue — engine answers to the
/// program's queries are held with user input but never promote
/// (issue #584 `egress.reply`).
///
/// `scrollback_lines` comes from the terminal settings section — the
/// TS `PaneTerminal` always passes `scrollbackLines` at construction,
/// so the native path does too: construction applies the line cap AND
/// the paired `SCROLLBACK_MAX_BYTES` byte cap instead of leaving
/// history on the module default until the first settings sync
/// (issue #713).
fn session_options(
    replies: Arc<Mutex<VecDeque<Vec<u8>>>>,
    bells: Arc<AtomicU64>,
    scrollback_lines: u32,
    selection_clipboard: Arc<Mutex<Option<String>>>,
) -> SessionOptions {
    let mut options = SessionOptions { scrollback_lines: Some(scrollback_lines), ..Default::default() };
    options.callbacks.on_reply = Some(Box::new(move |bytes: &[u8]| {
        replies.lock().unwrap().push_back(bytes.to_vec());
        Ok(())
    }));
    // BEL → bell-dot counter (issue #752): the TS `onBell` sets a
    // 900 ms flag; here the callback can only bump a counter (engine
    // thread, `Arc` guards) and `AppView::sync_terminal_bells` turns
    // it into `PaneIo::bell_at` on the UI side.
    options.callbacks.on_bell = Some(Box::new(move || {
        bells.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }));
    // OSC 52 `selection` writes feed the app-global selection slot
    // (issue #1275 — Ghostty's named selection NSPasteboard
    // equivalent): `paste_from_selection` resolves it. `standard` has
    // no GPUI clipboard write path in the engine callback (needs
    // `cx`), and `primary` has no primary selection — both stay
    // dropped as before.
    options.callbacks.on_clipboard_write = Some(Box::new(move |effect| {
        if effect.location != terminal_core::engine::ClipboardLocation::Selection {
            return Ok(());
        }
        if let Some(content) = effect
            .contents
            .iter()
            .find(|c| c.mime.starts_with("text/"))
        {
            *selection_clipboard.lock().unwrap() =
                Some(String::from_utf8_lossy(&content.data).into_owned());
        }
        Ok(())
    }));
    options
}

/// Everything [`create_terminal_view`] needs besides the entity
/// context — grouped so the constructor stays under the argument
/// limit.
pub struct TerminalViewArgs<'a> {
    pub terminal_id: &'a str,
    pub palette: &'a Palette,
    pub io: &'a Rc<RefCell<PaneIo>>,
    pub link: &'a PaneLink,
    pub replies: &'a Arc<Mutex<VecDeque<Vec<u8>>>>,
    pub bells: &'a Arc<AtomicU64>,
    pub scrollback_lines: u32,
    pub cursor_text: Option<&'a str>,
    /// App-global selection clipboard shared by every pane (issue
    /// #1275) — OSC 52 `selection` writes land here, the
    /// `SelectionPaste` host action resolves it.
    pub selection_clipboard: &'a Arc<Mutex<Option<String>>>,
    /// Shared scrollback copy-mode owner cell (issue #1265) — the
    /// shell passes one clone to every mounted view so a new entry
    /// exits the previous owner's mode (single-owner handoff).
    pub scrollback_owner: Option<terminal_view::ScrollbackOwner>,
}

/// Create the GPUI [`TerminalView`] entity for a pane. Called from the
/// view's render/sync pass — `cx.new` needs the entity context.
pub fn create_terminal_view<T>(
    args: TerminalViewArgs<'_>,
    cx: &mut gpui::Context<'_, T>,
) -> gpui::Entity<TerminalView> {
    let TerminalViewArgs {
        terminal_id,
        palette,
        io,
        link,
        replies,
        bells,
        scrollback_lines,
        cursor_text,
        selection_clipboard,
        scrollback_owner,
    } = args;
    let metrics = GpuiTextMetrics::new(cx.text_system().clone());
    // Every mounted surface is attach-bound: wheel must reach the host
    // (`HostAction::Wheel` → `terminal_scroll` / `pane.scroll`) instead of
    // scrolling the engine's local viewport — the TS `onWheel` callback
    // contract (issue #638). With the flag unset the core silently fell
    // through to `scroll_by`, so `offset_from_bottom` never moved.
    // Same contract for pointer reports: `HostAction::MouseReport` →
    // `on_mouse_report` → `egress.mouse` → `terminal_mouse` (the TS
    // `onMouse` → `terminalMouse` path, issue #706). With the flag unset
    // the core engine-encoded reports into `Input` bytes — or dropped
    // buttonless "moved" reports entirely — so mouse-reporting programs
    // (htop & co.) never saw structured reports on the GPUI path. The
    // server still gates every report on the pane's mouse-capture mode.
    let surface_config = SurfaceConfig { colors: surface_colors(palette, cursor_text), terminal_id: terminal_id.to_string(), has_on_wheel: true, has_on_mouse: true, ..Default::default() };
    cx.new(|cx| {
        TerminalView::new(
            session_options(
                Arc::clone(replies),
                Arc::clone(bells),
                scrollback_lines,
                Arc::clone(selection_clipboard),
            ),
            metrics,
            TerminalViewConfig {
                surface: surface_config,
                handlers: surface_handlers(io, link, selection_clipboard),
                clipboard: true,
                scrollback_owner,
                ..TerminalViewConfig::default()
            },
            cx,
        )
    })
}
