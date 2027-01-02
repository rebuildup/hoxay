//! Bridge wiring for the product host (issue #618, SSH connect path
//! issue #646).
//!
//! Owns a `herdr_bridge::client_session::SessionHub` configured with
//! the production `ConnectFactory`: `local` sessions go through the
//! herdr socket connectors, saved SSH machines through
//! `herdr_bridge::ssh` (endpoint probing + `remote-api-bridge`/
//! `remote-client-bridge` ssh transports). The hub routes
//! `ClientFrame`s exactly like the TS `machine-manager`, and
//! `ServerFrame` JSON arrives on a channel the GPUI view drains on its
//! poll tick.
//!
//! Scope honesty:
//! - Remote machines use the same ssh transport as the TS bridge;
//!   machines whose endpoints cannot be resolved surface the TS
//!   failure classes (`auth_required`/`unreachable`/`incompatible`/
//!   `error`) rather than pretending a session exists.
//! - Terminal attach frames (`subscribe_terminal`, `terminal_data`,
//!   `terminal_closed`) are decoded and tracked (closed-pane set feeds
//!   the placeholder state) but no `TerminalLink` consumer exists yet —
//!   that is issue #620.
//! - Mutating RPCs the shell issues (`workspace.focus`, `tab.focus`,
//!   `pane.focus`, `machine_select`) go through the codec guard
//!   (`decode_client_frame`) — the same acceptance set the WS ingress
//!   applies.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::bridge_status::BridgeStatus;
use crate::forensics::Forensics;
use crate::router::Router;
use crate::startup;
use herdr_bridge::client_session::{ClientSession, ConnectFactory, SessionHub, SessionHubOptions};
use herdr_bridge::io::Connector;
use herdr_bridge::machines::{self, MachineListSource, MachineMetadataLoader};
use herdr_bridge::ssh::{self, EndpointResolver, SshTransport};
use herdr_bridge::local_connector;
use protocol_codec::{self, ClientFrame, MachineInfo, SessionSnapshot};
use serde_json::{json, Map, Value};
use state_projections::focus_intent::{
    apply_focus_intent, focus_matches, FocusIntent, FOCUS_INTENT_TTL,
};
use terminal_render::memory_host::{BoundedOpQueue, SLOT_QUEUE_MAX_BYTES, SLOT_QUEUE_MAX_OPS};

/// Bound on server frames queued for the UI poll — the `sync_channel`
/// capacity (issue #713). `terminal_data` JSON (base64 viewport
/// renders, ~5 KiB each) dominates; 2048 frames is tens of MB worst
/// case across all machines — the cap exists so a stalled UI applies
/// backpressure (producers wait, then shed) instead of growing memory
/// without bound. Ordering is preserved: frames are never reordered,
/// only shed past [`BRIDGE_FRAME_SEND_TIMEOUT`].
const BRIDGE_FRAME_QUEUE_MAX: usize = 2048;
/// How long a producer waits for queue space before shedding the frame.
/// Long enough that ordinary UI jank (the 50 ms poll cadence plus
/// render hitches) never drops; short enough that a wedged UI cannot
/// park every session/attach worker forever. Shed frames are counted
/// ([`BridgeHost::frames_dropped`]) and logged — `terminal_data` loss
/// self-heals (each frame is a self-contained viewport repaint), while
/// a shed control frame (`snapshot`, `rpc_result`, `terminal_closed`)
/// stays missing until the next authoritative push; that trade is
/// documented rather than silent.
const BRIDGE_FRAME_SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// Element/byte ceilings for [`BridgeHost::terminal_inbound`] — the
/// same scale as the attach op queue (`SLOT_QUEUE_MAX_OPS` /
/// `SLOT_QUEUE_MAX_BYTES`, the issue #499 bound pattern): a stalled UI
/// sheds the oldest queued frames instead of growing memory without
/// bound (issue #713).
const TERMINAL_INBOUND_MAX_OPS: usize = SLOT_QUEUE_MAX_OPS;
const TERMINAL_INBOUND_MAX_BYTES: usize = SLOT_QUEUE_MAX_BYTES;

/// rpc id prefix for focus intents (issue #1637) — `focus-intent-{gen}`
/// correlates an `rpc_result` failure back to the intent generation
/// that issued it. Distinct from the attach channel's `ui-focus-*`
/// ids (`terminal/attach.rs`) and the palette's `palette-focus-*`.
const FOCUS_RPC_PREFIX: &str = "focus-intent-";

const PANE_MESSAGE_RPC_PREFIX: &str = "pane-message-";
const WORKSPACE_CREATE_RPC_PREFIX: &str = "workspace-create-";
const PANE_MESSAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// Upper bound on a workspace creation, including connecting and confirmation.
const PENDING_WORKSPACE_CREATE_TIMEOUT: Duration = Duration::from_secs(45);

enum CreatePhase {
    Connecting,
    Sent { session: u64 },
    AwaitingSnapshot { session: u64, workspace_id: String },
}

struct WorkspaceCreate {
    id: String,
    deadline: Instant,
    phase: CreatePhase,
}

struct WorkspaceCreateOutcome {
    machine: String,
    id: String,
    reason: &'static str,
}

const TAB_CREATE_RPC_PREFIX: &str = "tab-create-";
/// Upper bound on a tab creation, including the snapshot confirm —
/// same shape as [`PENDING_WORKSPACE_CREATE_TIMEOUT`].
const PENDING_TAB_CREATE_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone)]
enum TabCreatePhase {
    /// `tab.create` sent on the recorded session generation; awaiting
    /// the correlated `rpc_result`.
    Sent { session: u64 },
    /// Ack received; awaiting a snapshot that lists the created tab
    /// for the workspace. `tab_id` is the id herdr's ack named —
    /// herdr v0.9.5 `ResponseResult::TabCreated` always carries
    /// `tab: TabInfo` (`src/api/schema/response.rs`), so the confirm
    /// waits for that exact tab and a concurrent client-side create
    /// on the same workspace cannot satisfy it. An ack without an
    /// id fails closed instead of entering this phase (issue #1766
    /// re-audit): an arbitrary new tab is never proof of our create.
    AwaitingSnapshot { session: u64, tab_id: String },
}

/// One in-flight `tab.create` (issue #1766) — keyed by
/// `(machine, workspace)` so a second click while pending is a no-op
/// instead of a duplicate RPC. Confirmation is id-only: the ack must
/// name the created `tab_id` and the confirming snapshot must list
/// that same id — there is no baseline fallback, so a tab another
/// client created meanwhile stays unconfirmed.
struct TabCreate {
    id: String,
    machine: String,
    workspace_id: String,
    deadline: Instant,
    phase: TabCreatePhase,
}

struct TabCreateOutcome {
    machine: String,
    reason: &'static str,
}

/// Sidebar read model for one in-flight `workspace.create` (issue
/// #1766): the machine key, the lifecycle phase and — once herdr acks
/// — the confirmed workspace id. Correlation stays internal: the
/// private request keeps the RPC id and session generation.
#[derive(Clone, Debug)]
pub(crate) struct PendingWorkspaceCreate {
    pub machine: String,
    pub phase: PendingWorkspaceCreatePhase,
    /// The id herdr's ack named — `Some` only while Confirming. The
    /// sidebar renders the phase, not the raw id; the field stays so
    /// callers/tests can correlate the pending row with the workspace
    /// that is about to land.
    #[allow(dead_code)]
    pub workspace_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingWorkspaceCreatePhase {
    /// `machine_connect` still in flight — the RPC has not been sent.
    Connecting,
    /// `workspace.create` sent on a live session; awaiting the ack.
    Sent,
    /// Ack received; awaiting the confirming snapshot.
    Confirming,
}

/// Tab-strip read model for one in-flight `tab.create` (issue #1766).
#[derive(Clone, Debug)]
pub(crate) struct PendingTabCreate {
    pub phase: PendingTabCreatePhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingTabCreatePhase {
    /// RPC sent; awaiting the correlated ack.
    Sent,
    /// Ack received; awaiting the confirming snapshot.
    AwaitingSnapshot,
}

/// Pending-map key for `tab.create` — one in-flight create per
/// `(machine, workspace)` pair.
fn tab_create_key(machine: &str, workspace_id: &str) -> String {
    format!("{machine}\u{1f}{workspace_id}")
}

/// Estimated queued bytes of one [`TerminalInbound`] — `Data` payloads
/// dominate and are counted exactly; control frames are a few small
/// strings, so the enum's inline size is a fair charge.
fn inbound_frame_bytes(frame: &TerminalInbound) -> usize {
    match frame {
        TerminalInbound::Data { bytes, .. }
        | TerminalInbound::Clipboard { data: bytes, .. } => bytes.len(),
        _ => std::mem::size_of::<TerminalInbound>(),
    }
}

/// One server frame into the bounded UI queue — `try_send` applies
/// backpressure to the producing session/attach worker: while the
/// queue stays full the producer retries until `timeout`, then sheds
/// the frame (counted + throttled log). `SyncSender::send_timeout` is
/// still unstable, so the wait is a bounded `try_send` retry loop —
/// same semantics, std-only. See [`BRIDGE_FRAME_QUEUE_MAX`] for the
/// drop-policy rationale. A disconnected receiver (host shutdown)
/// sheds silently.
fn push_bridge_frame(
    tx: &SyncSender<Value>,
    dropped: &AtomicUsize,
    mut frame: Value,
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    loop {
        match tx.try_send(frame) {
            Ok(()) => return,
            Err(TrySendError::Disconnected(_)) => return,
            Err(TrySendError::Full(returned)) => {
                frame = returned;
                let now = Instant::now();
                if now >= deadline {
                    let n = dropped.fetch_add(1, Ordering::Relaxed) + 1;
                    if n == 1 || n.is_multiple_of(256) {
                        let kind = frame
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or("?");
                        eprintln!(
                            "herdr-ui: bridge frame queue full for {timeout:?} — \
                             shedding {kind} frame ({n} shed total)"
                        );
                    }
                    return;
                }
                std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
            }
        }
    }
}

/// Machine id for the directly-connected herdr endpoint — mirrors
/// `LOCAL_MACHINE` in `client_session.rs` / `bridge-core.ts`.
pub const LOCAL_MACHINE: &str = "local";

/// Plugin-call request id prefix — `herdr-ui/plugins.rs`
/// `PLUGIN_ID_PREFIX` ("plg-"); kept as a literal so the host stays
/// framework-independent.
const PLUGIN_ID_PREFIX: &str = "plg-";
/// Pane-link request id prefix — `herdr-ui/pane_terminal.rs`
/// `LINK_ID_PREFIX` ("lnk-", issue #751). `pub(crate)` so
/// `surface_data` can route link results to their owner.
pub(crate) const LINK_ID_PREFIX: &str = "lnk-";
/// Worktree branch-index request id prefix — `worktrees.ts`
/// `fetchRepo` ids (issue #109/#954). Routine failures (non-git
/// cwds) must not mark machine health.
pub(crate) const WT_ID_PREFIX: &str = "wt-";

/// Terminal-direction frames the view must consume (issue #641): the
/// attach stream's client-bound half, drained by `AppView` each poll.
/// `terminal_data` payloads arrive base64-encoded on the wire and are
/// decoded here — the surface only ever sees raw bytes.
/// One `rpc_result` server frame, kept for view-side correlation —
/// `id` matches the client `rpc` frame's id, `result` is the payload
/// on success (`None` on failure).
#[derive(Debug, Clone)]
pub struct RpcResultFrame {
    pub id: String,
    pub machine: String,
    pub ok: bool,
    pub result: Option<Value>,
    /// `error: {code, message, fields?}` payload on failure — plugin
    /// boundary failures carry the bounded contract extras here
    /// (issue #257); `None` on success.
    pub error: Option<Value>,
}

impl RpcResultFrame {
    /// `error.code` on failure — the plugin-boundary vocabulary
    /// (`plugin_*`, `machine_unavailable`, …) surfaces classify on.
    pub fn error_code(&self) -> Option<&str> {
        self.error.as_ref()?.get("code")?.as_str()
    }

    /// `error.message` on failure — rendered verbatim as detail.
    pub fn error_message(&self) -> Option<&str> {
        self.error.as_ref()?.get("message")?.as_str()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalInbound {
    /// `terminal_data` — attach-stream bytes for one pane.
    Data {
        machine: String,
        pane_id: String,
        bytes: Vec<u8>,
    },
    /// `terminal_mouse_capture` — the pane's program toggled mouse
    /// reporting (herdr issue #169 surface flag).
    MouseCapture {
        machine: String,
        pane_id: String,
        enabled: bool,
    },
    /// `terminal_keyboard_protocol` — the pane's keyboard encoding
    /// state (herdr `DirectTerminalKeyboardProtocol`).
    KeyboardProtocol {
        machine: String,
        pane_id: String,
        flags: u16,
        modify_other_keys_level: u8,
    },
    /// `terminal_clipboard` — OSC 52 clipboard bytes the pane's program
    /// wrote (herdr `ServerMessage::Clipboard`, issue #1101). Upstream
    /// currently sends it only to foreground ClientShell clients
    /// (herdrdev/herdr#6381); the frame is already plumbed so it lands
    /// the day herdr routes it to attach clients.
    Clipboard {
        machine: String,
        pane_id: String,
        data: Vec<u8>,
    },
    /// `terminal_bell` — BELs parsed from one PTY read (herdr
    /// `ServerMessage::TerminalBell`, issue #1101). Same upstream
    /// delivery caveat as `Clipboard`.
    Bell {
        machine: String,
        pane_id: String,
        count: u64,
    },
    /// `pane.scroll_changed` herdr event — the server-authoritative
    /// shared viewport moved (wheel, `pane.scroll`, another client).
    ScrollChanged {
        machine: String,
        pane_id: String,
        offset: i64,
        max: i64,
        viewport_rows: u32,
    },
    /// `terminal_closed` — the attach slot ended (pane exit, takeover,
    /// `machine_idle` on a summary downgrade, link failure).
    Closed {
        machine: String,
        pane_id: String,
        reason: String,
    },
    /// `terminal_link_stage` — attach-link lifecycle telemetry
    /// (issue #1047 forensics); control-only, never painted.
    LinkStage {
        machine: String,
        pane_id: String,
        stage: String,
    },
}

/// Derive herdr's private client socket from the API socket path —
/// port of `clientSocketPath` in `server/client/link.ts`:
/// `herdr.sock` -> `herdr-client.sock` in the same directory,
/// `HERDR_CLIENT_SOCKET_PATH` overrides. Windows named-pipe mapping is
/// applied via `socket_address` (the `\\.\pipe\` marker rule).
pub fn client_socket_path() -> String {
    if let Ok(p) = std::env::var("HERDR_CLIENT_SOCKET_PATH") {
        if !p.trim().is_empty() {
            return herdr_bridge::socket_address(&p);
        }
    }
    let api = herdr_bridge::herdr_socket_path();
    // Same-dir stem swap as the TS helper (handles `/` and `\`).
    let (dir, base) = match api.rfind(['/', '\\']) {
        Some(i) => (&api[..=i], &api[i + 1..]),
        None => ("", api.as_str()),
    };
    let stem = base
        .strip_suffix(".sock")
        .or_else(|| base.strip_suffix(".SOCK"))
        .unwrap_or(base);
    herdr_bridge::socket_address(&format!("{dir}{stem}-client.sock"))
}

/// Active rename dialog and the control that opened its menu.
#[derive(Clone)]
pub struct RenameTarget {
    pub kind: &'static str,
    pub id: String,
    /// The active dialog's editable label, initialized from the target.
    pub label: String,
    pub machine: String,
    pub return_focus: Option<cpui::Response>,
}
/// Local focus intents pending remote acknowledgement (issue #1637).
/// `intents` holds the latest intent per machine (rapid repeats
/// supersede — only the newest click displays); `raw` stashes the
/// latest *remote* snapshot per overlaid machine so expiry/failure/
/// session reset restores remote truth verbatim.
#[derive(Default)]
struct FocusState {
    /// Monotonic generation — `focus-intent-{gen}` rpc ids correlate
    /// failures back to the issuing intent.
    seq: u64,
    intents: HashMap<String, FocusEntry>,
    raw: HashMap<String, SessionSnapshot>,
}

struct FocusEntry {
    intent: FocusIntent,
    /// `true` once the overlay has been merged into `snapshots[m]`.
    applied: bool,
    /// `true` once herdr's `rpc_result` ok arrived for this entry's
    /// `focus-intent-{gen}` id — the causal half of the ack contract
    /// (issue #1637 audit): snapshot fetches race, so a snapshot that
    /// merely *reports* the intent's ids may be causally older than
    /// the mutation; only a post-`rpc_ok` matching report acks.
    rpc_ok: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MessageStep {
    Text,
    Enter,
    Prompt,
}

enum MessageState {
    Editing,
    Pending { id: String, step: MessageStep, deadline: Instant },
    Failed { step: MessageStep, reason: &'static str },
    Interrupted,
}

pub struct PaneMessage {
    pub pane_id: String,
    pub agent: Option<String>,
    pub machine: String,
    pub text: String,
    state: MessageState,
}

impl PaneMessage {
    pub(crate) fn open(
        slot: &RefCell<Option<Self>>,
        pane_id: String,
        agent: Option<String>,
        machine: String,
    ) {
        slot.borrow_mut().get_or_insert_with(|| Self {
            pane_id,
            agent: agent.filter(|name| !name.is_empty()),
            machine,
            text: String::new(),
            state: MessageState::Editing,
        });
    }

    pub(crate) fn retry_enter(&self) -> bool {
        matches!(self.state, MessageState::Failed { step: MessageStep::Enter, .. })
    }

    pub(crate) fn read_only(&self) -> bool {
        self.retry_enter() || matches!(self.state, MessageState::Pending { .. } | MessageState::Interrupted)
    }

    pub(crate) fn can_submit(&self) -> bool {
        self.retry_enter() || (!self.read_only() && !self.text.trim().is_empty())
    }

    pub(crate) fn accepts_submit_chord(&self) -> bool {
        matches!(self.state, MessageState::Editing)
    }

    pub(crate) fn status(&self) -> Option<(&'static str, bool)> {
        match self.state {
            MessageState::Editing => None,
            MessageState::Pending { step, .. } => Some((match step {
                MessageStep::Text => "Sending text…",
                MessageStep::Enter => "Text sent. Sending Enter…",
                MessageStep::Prompt => "Sending prompt…",
            }, false)),
            MessageState::Failed { reason, .. } => Some((reason, true)),
            MessageState::Interrupted => Some(("The pane connection changed. Inspect the pane before sending anything else.", true)),
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        match self.state {
            MessageState::Pending { deadline, .. } => Some(deadline),
            _ => None,
        }
    }

    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        if let MessageState::Pending { step, deadline, .. } = self.state {
            if now >= deadline {
                self.fail(step, "No confirmation arrived. Check the pane before retrying.");
                return true;
            }
        }
        false
    }

    pub(crate) fn submit(&mut self, bridge: &BridgeHost, now: Instant) {
        if !self.can_submit() {
            return;
        }
        let step = if self.retry_enter() {
            MessageStep::Enter
        } else if self.agent.is_some() {
            MessageStep::Prompt
        } else {
            MessageStep::Text
        };
        self.dispatch(bridge, step, now);
    }

    fn fail(&mut self, step: MessageStep, reason: &'static str) {
        self.state = MessageState::Failed { step, reason };
    }

    fn interrupt(&mut self) -> bool {
        match self.state {
            MessageState::Pending { step: MessageStep::Enter, .. }
            | MessageState::Failed { step: MessageStep::Enter, .. } => {
                self.state = MessageState::Interrupted;
                true
            }
            MessageState::Pending { step, .. } => {
                self.fail(step, "The pane connection changed. Check the pane before retrying.");
                true
            }
            _ => false,
        }
    }

    fn dispatch(&mut self, bridge: &BridgeHost, step: MessageStep, now: Instant) {
        if !bridge.message_machine_online(&self.machine) {
            if step == MessageStep::Enter {
                self.state = MessageState::Interrupted;
            } else {
                self.fail(step, "The target machine is offline. Your draft was kept.");
            }
            return;
        }
        let text = self.text.trim();
        let (method, params) = match step {
            MessageStep::Text => ("pane.send_text", json!({"pane_id": self.pane_id, "text": text})),
            MessageStep::Enter => ("pane.send_keys", json!({"pane_id": self.pane_id, "keys": ["enter"]})),
            MessageStep::Prompt => ("agent.prompt", json!({"target": self.pane_id, "text": text})),
        };
        let id = format!("{PANE_MESSAGE_RPC_PREFIX}{}", uuidish());
        if bridge.rpc_with_id(&self.machine, method, params, &id).is_ok() {
            self.state = MessageState::Pending { id, step, deadline: now + PANE_MESSAGE_TIMEOUT };
        } else {
            self.fail(step, "Could not send the request. Your draft was kept.");
        }
    }
}

pub struct BridgeHost {
    hub: Arc<SessionHub>,
    /// ServerFrame JSON values emitted by sessions — bounded
    /// ([`BRIDGE_FRAME_QUEUE_MAX`]); producers shed past
    /// [`BRIDGE_FRAME_SEND_TIMEOUT`] (issue #713).
    frames: Receiver<Value>,
    /// Shed-frame counter shared with the send closure — surfaced via
    /// [`BridgeHost::frames_dropped`] for diagnostics/tests.
    frames_dropped: Arc<AtomicUsize>,
    /// Parsed per-machine snapshots (latest wins).
    pub snapshots: HashMap<String, SessionSnapshot>,
    /// `ready.capabilities` per machine (absent = none advertised).
    pub capabilities: HashMap<String, Vec<String>>,
    /// Machine registry as last reported by `machines` frames, with the
    /// local machine synthesized when absent.
    pub machines: Vec<MachineInfo>,
    /// Per-machine count of observed transitions into a non-`online`
    /// status — including a machine dropping out of a `machines` frame.
    /// Surface identity checks compare this tick so an
    /// online→unavailable→online flap inside a single poll still expires
    /// dependent state even when the connection epoch never moved
    /// (issue #1807).
    machine_unavailable_ticks: HashMap<String, u64>,
    /// Per-machine bridge errors (boot/connect/rpc failures).
    pub machine_errors: HashMap<String, String>,
    /// Pane → `terminal_closed` reason per machine. The mark is *not*
    /// permanent (issue #644): it clears on the same revival triggers
    /// the TS `PaneTerminal` resubscribes on — a `ready` frame (session
    /// (re)connect, the `connected` flip), a summary→full detail
    /// upgrade (`machine_idle` closes), a machine status transition to
    /// `online` (link recovery), and — view-side — a non-closed detach
    /// (workspace switch / pane leave, the TS unmount→remount path)
    /// or an explicit takeover.
    pub closed_panes: HashMap<String, HashMap<String, String>>,
    /// Terminal-direction frames queued for the view — drained via
    /// [`BridgeHost::drain_terminal_inbound`]. Bounded by count+bytes
    /// ([`TERMINAL_INBOUND_MAX_OPS`] / [`TERMINAL_INBOUND_MAX_BYTES`]);
    /// overflow sheds the oldest frames — `terminal_data` payloads are
    /// self-contained viewport repaints, so the newest frame converges
    /// the surface (issue #713).
    terminal_inbound: BoundedOpQueue<TerminalInbound>,
    /// Inbound shed counters (ops, bytes) — diagnostics/tests.
    terminal_inbound_dropped: (u64, u64),
    /// Server-authoritative scroll position per (machine, pane) —
    /// seeded from `panes[].scroll` in full snapshots and kept fresh by
    /// `pane.scroll_changed` events (issue #584 `ScrollInfo`).
    pane_scroll: HashMap<(String, String), (i64, i64)>,
    /// Machines whose session currently runs `SnapshotDetail::Summary`
    /// (issue #585 `machine_select` contract): their snapshots carry no
    /// canvas layout and no terminal delivery is expected — the view
    /// must not attach terminals for them.
    summary_machines: HashSet<String>,
    /// `rpc_result` frames queued for view-side consumers — the
    /// worktree branch index (issue #657) correlates on the request id;
    /// drained once per poll via [`BridgeHost::drain_rpc_results`].
    rpc_results: VecDeque<RpcResultFrame>,
    /// One-shot guard for the `bridge.ready` startup mark (issue #609).
    ready_marked: bool,
    /// Stall-forensics probe (issue #715) — shared with the view so
    /// RPC sends/results and inbound frame types land in the same
    /// ledger the heartbeat/dump reads. `None` in tests that build a
    /// bare host.
    forensics: Option<Arc<Mutex<Forensics>>>,
    /// Wire-bound JSON log for `isolated_for_test` rigs — hub-routed
    /// sends (attach `pane.scroll`, session `rpc_result` errors, …)
    /// bypass `send_client_frame`, so the recorder there never sees
    /// them; this captures what the hub's `send` sink emits.
    /// `None` on live bridges.
    wire_log: Option<Arc<Mutex<Vec<Value>>>>,
    #[cfg(test)]
    observed_client_frames: Option<Rc<RefCell<Vec<ClientFrame>>>>,
    /// `bridge-status.json` writer (issue #1129) — the Electron
    /// `reportStatus()` parity external verify (`verify.sh --live`)
    /// reads. Fed from `handle_frame_value` on the same triggers.
    status: BridgeStatus,
    /// Monotonic count of `snapshots` mutations — bumped once per
    /// delivered `ready`/`snapshot` frame and once per reconcile pass
    /// that rewrote a snapshot (focus-intent overlay apply/restore,
    /// issue #1637). The view's deferred-focus gate waits for a bump
    /// so it acts on the post-mutation snapshot, not the stale
    /// pre-RPC canvas (issue #684); seq-gated consumers (attention
    /// observe, worktree sync) treat it as "snapshots changed".
    snapshot_seq: u64,
    /// Set by a menu's Rename… item and cleared by the shell on submit or cancel.
    pub rename: Rc<RefCell<Option<RenameTarget>>>,
    /// The active pane message, retained until delivery is confirmed or the user cancels.
    pub message: Rc<RefCell<Option<PaneMessage>>>,
    /// Inline tab-rename target — `tab_id` while a `TabStrip` pill's
    /// label is swapped for a `ui.text_input` (the canonical
    /// double-click rename, issue #1015). `None` = no inline rename.
    pub tab_rename: Rc<RefCell<Option<String>>>,
    /// Editable draft for the inline tab-rename `ui.text_input`.
    pub tab_rename_draft: Rc<RefCell<String>>,
    /// Pending right-panel surface open — set by menu items (the ⋯
    /// pane-actions surface list, Details…, the panel "+" menu and
    /// `PanelEmptyState` rows); the shell drains it into
    /// `RightPanelStore::open_surface` for the active scope (#1015).
    pub open_surface: Rc<RefCell<Option<crate::right_panel::RightPanelSurface>>>,
    /// Pending `PaneCopyDialog` target `(machine, pane_id)` — set by
    /// the pane context menu's "Copy output…" item; the shell drains
    /// it into [`Self::copy_session`] (#1015).
    pub copy_pane: Rc<RefCell<Option<(String, String)>>>,
    /// Live `PaneCopyDialog` session — candidates load once on open
    /// (bounded transcript paging + scrollback + agent.read fallback);
    /// `cpc-` rpc_results advance it through the passthrough drain.
    pub copy_session: Rc<RefCell<Option<crate::pane_copy::PaneCopySession>>>,
    /// `workspace.create` requests deferred until their machine's
    /// session is live (issue #1604) — machine id → enqueue instant.
    /// The hub refuses `rpc` frames while a machine is still
    /// connecting (`machine_connecting`) and `machine_connect` on a
    /// live remote session drops it for a rebuild, so the canonical
    /// `newWorkspace` ordering (`ensureMachine` await, then create)
    /// cannot be two back-to-back frames. `poll` flushes each entry
    /// once `has_session` reports the connect landed, bounded by
    /// [`PENDING_WORKSPACE_CREATE_TIMEOUT`].
    pending_workspace_create: RefCell<HashMap<String, WorkspaceCreate>>,
    workspace_create_outcomes: RefCell<Vec<WorkspaceCreateOutcome>>,
    /// `tab.create` requests awaiting ack/snapshot confirmation
    /// (issue #1766) — `(machine, workspace)` → request. The tab
    /// strip's pending pill and the dedup guard both read this map;
    /// outcomes drain through [`Self::settle_tab_creates`].
    pending_tab_create: RefCell<HashMap<String, TabCreate>>,
    tab_create_outcomes: RefCell<Vec<TabCreateOutcome>>,
    /// Local focus intents + remote-truth stash (issue #1637) —
    /// `RefCell` because the focus APIs run from `&self` click
    /// handlers during render; the merge itself happens in `poll`
    /// (`&mut`) and `handle_frame_value`.
    focus: RefCell<FocusState>,
    /// Correlated focus-RPC failures `(machine, message)` — drained
    /// once per frame by the shell into the toast pipeline. Kept out
    /// of `machine_errors`: a routine "pane already gone" focus miss
    /// is surface data, not machine ill-health.
    focus_errors: VecDeque<(String, String)>,
}

/// `plugin_call` payload fields (ADR-0011) carried as one unit — the
/// frame builder stays under the argument limit and callers pass the
/// spec through unchanged.
#[derive(Debug, Clone)]
pub struct PluginCallSpec {
    pub plugin: String,
    pub command: String,
    pub args: Vec<String>,
    /// Written to the plugin CLI's stdin, then closed (issue #458).
    pub stdin: Option<String>,
    pub timeout_ms: Option<u64>,
}

impl BridgeHost {
    /// Bare host for unit tests — no hub workers, no connections;
    /// `send_client_frame`/`plugin_call` frames land on a drained
    /// channel the test can inspect.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        let (_tx, frames) = sync_channel::<Value>(BRIDGE_FRAME_QUEUE_MAX);
        let send: Arc<dyn Fn(Value) + Send + Sync> = Arc::new(|_| {});
        Self {
            hub: Arc::new(SessionHub::new(send, None)),
            frames,
            frames_dropped: Arc::new(AtomicUsize::new(0)),
            snapshots: HashMap::new(),
            capabilities: HashMap::new(),
            machines: vec![local_machine_info()],
            machine_unavailable_ticks: HashMap::new(),
            machine_errors: HashMap::new(),
            closed_panes: HashMap::new(),
            terminal_inbound: BoundedOpQueue::with_limits(
                TERMINAL_INBOUND_MAX_OPS,
                TERMINAL_INBOUND_MAX_BYTES,
            ),
            terminal_inbound_dropped: (0, 0),
            pane_scroll: HashMap::new(),
            summary_machines: HashSet::new(),
            rpc_results: VecDeque::new(),
            ready_marked: false,
            forensics: None,
            wire_log: None,
            #[cfg(test)]
            observed_client_frames: None,
            status: BridgeStatus::detached(),
            snapshot_seq: 0,
            rename: Rc::new(RefCell::new(None)),
            message: Rc::new(RefCell::new(None)),
            tab_rename: Rc::new(RefCell::new(None)),
            tab_rename_draft: Rc::new(RefCell::new(String::new())),
            open_surface: Rc::new(RefCell::new(None)),
            copy_pane: Rc::new(RefCell::new(None)),
            copy_session: Rc::new(RefCell::new(None)),
            pending_workspace_create: RefCell::new(HashMap::new()),
            workspace_create_outcomes: RefCell::new(Vec::new()),
            pending_tab_create: RefCell::new(HashMap::new()),
            tab_create_outcomes: RefCell::new(Vec::new()),
            focus: RefCell::new(FocusState::default()),
            focus_errors: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn record_client_frames(&mut self) -> Rc<RefCell<Vec<ClientFrame>>> {
        let frames = Rc::new(RefCell::new(Vec::new()));
        self.observed_client_frames = Some(frames.clone());
        frames
    }

    /// Snapshot of the wire-bound frames `isolated_for_test` recorded —
    /// `None` on live bridges. Hub-routed sends (attach `pane.scroll`,
    /// session `rpc_result` refusals, …) land here as raw JSON.
    #[doc(hidden)]
    pub fn wire_log(&self) -> Option<Vec<Value>> {
        self.wire_log
            .as_ref()
            .map(|log| log.lock().unwrap().clone())
    }

    #[cfg(test)]
    pub(crate) fn with_test_hub(options: SessionHubOptions) -> Self {
        let bridge = Self::with_fixture_hub(options);
        bridge.hub.start();
        bridge
    }

    #[cfg(test)]
    pub(crate) fn with_fixture_hub(options: SessionHubOptions) -> Self {
        let mut bridge = Self::isolated_for_test();
        let (tx, frames) = sync_channel(BRIDGE_FRAME_QUEUE_MAX);
        let dropped = bridge.frames_dropped.clone();
        let send = Arc::new(move |frame| {
            push_bridge_frame(&tx, &dropped, frame, BRIDGE_FRAME_SEND_TIMEOUT);
        });
        bridge.frames = frames;
        bridge.hub = Arc::new(SessionHub::with_options(send, options));
        bridge
    }

    #[cfg(test)]
    pub(crate) fn install_fixture_session(
        &self,
        machine: &str,
        api: Arc<dyn Connector>,
        attach: Arc<dyn herdr_bridge::attach::LinkFactory>,
    ) {
        let session = ClientSession::with_factory(
            api,
            attach,
            machine.to_owned(),
            herdr_bridge::attach::SnapshotDetail::Summary,
            self.hub.session_send(machine),
        ).expect("fixture session");
        self.hub.add_session(machine.to_owned(), session);
    }

    /// Create the host and start the hub on a worker thread: the
    /// initial registry refresh (endpoints.json + ssh-metadata reads,
    /// probe/connect worker spawns — issue #609) must not block the UI
    /// thread before first frame. The refresh's connect of `local`
    /// then runs the connect factory on its own hub worker
    /// (`ClientSession::start` blocks on the initial `session.snapshot`
    /// fetch) and picks up saved SSH machines for probing/on-demand
    /// connect. `notify`, when given, runs on the producing worker
    /// after each frame is queued — the UI wires it to its waker so
    /// inbound data schedules a repaint immediately instead of
    /// waiting out the idle tick (issue #1171).
    pub fn start(notify: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        startup::mark("bridge.hostStart");
        let (tx, frames) = sync_channel::<Value>(BRIDGE_FRAME_QUEUE_MAX);
        let frames_dropped = Arc::new(AtomicUsize::new(0));
        let send_dropped = Arc::clone(&frames_dropped);
        let send_notify = notify.clone();
        let send: Arc<dyn Fn(Value) + Send + Sync> = Arc::new(move |v| {
            push_bridge_frame(&tx, &send_dropped, v, BRIDGE_FRAME_SEND_TIMEOUT);
            if let Some(notify) = &send_notify {
                notify();
            }
        });

        // Production wiring (issue #646): the same sources the TS
        // machine-manager uses — herdr's endpoints.json registry,
        // ssh-metadata cache, `ssh` transport with endpoint probing.
        let list_machines: MachineListSource =
            Arc::new(|| machines::load_saved_machines(&machines::system_env));
        let load_metadata: MachineMetadataLoader =
            Arc::new(|id| machines::load_machine_metadata(id, &machines::system_env));
        let resolver = EndpointResolver::new(SshTransport::system());
        let ssh_connect = ssh::ssh_connect_factory(
            list_machines.clone(),
            load_metadata.clone(),
            resolver.clone(),
        );
        let ssh_probe = ssh::ssh_probe_fetcher(
            list_machines.clone(),
            load_metadata.clone(),
            resolver.clone(),
        );
        let ssh_plugins = ssh::ssh_plugin_host_resolver(
            list_machines.clone(),
            load_metadata.clone(),
            resolver,
        );
        // `local` keeps the direct socket connectors; every other
        // machine id goes through the ssh connect path. The hub only
        // invokes the factory for registry-known, enabled machines.
        let connect: ConnectFactory = Arc::new(move |machine, detail, send| {
            if machine == LOCAL_MACHINE {
                // ADR-0039 / issue #719: ensure the local herdr server is
                // running before connecting — hoxay launches but never
                // owns it. Runs on the hub worker thread (blocking is
                // expected there); a failure surfaces as the session's
                // normal boot error.
                herdr_bridge::lifecycle::ensure_local_server()?;
                let api: Arc<dyn Connector> = Arc::new(local_connector());
                let client: Arc<dyn Connector> =
                    Arc::new(herdr_bridge::io::SocketConnector::new(client_socket_path()));
                return ClientSession::start(api, client, machine.to_string(), detail, send);
            }
            ssh_connect(machine, detail, send)
        });
        let hub = Arc::new(SessionHub::with_options(
            send.clone(),
            SessionHubOptions {
                connect: Some(connect),
                list_machines: Some(list_machines),
                probe_snapshot: Some(ssh_probe),
                // ssh-metadata os → `MachineInfo.os` → the plugin
                // panel's remote platform verdict (issue #687).
                machine_metadata: Some(load_metadata),
                plugin_host: Some(ssh_plugins),
                ..Default::default()
            },
        ));
        // Issue #609: `SessionHub::start` runs the initial registry
        // `refresh()` synchronously — endpoints.json + per-machine
        // ssh-metadata file reads plus probe/connect worker spawns.
        // That IO must not sit between process spawn and the first
        // frame (the same reason `ClientSession::start`'s blocking
        // snapshot fetch already runs on a hub worker), so the whole
        // start — refresh and the 60 s timer thread — runs on a
        // dedicated thread. Frames still arrive on `frames` whenever
        // the connect factory's snapshot fetch completes.
        start_hub_deferred(hub.clone());

        Self {
            hub,
            frames,
            frames_dropped,
            snapshots: HashMap::new(),
            capabilities: HashMap::new(),
            machines: vec![local_machine_info()],
            machine_unavailable_ticks: HashMap::new(),
            machine_errors: HashMap::new(),
            closed_panes: HashMap::new(),
            terminal_inbound: BoundedOpQueue::with_limits(
                TERMINAL_INBOUND_MAX_OPS,
                TERMINAL_INBOUND_MAX_BYTES,
            ),
            terminal_inbound_dropped: (0, 0),
            pane_scroll: HashMap::new(),
            summary_machines: HashSet::new(),
            rpc_results: VecDeque::new(),
            ready_marked: false,
            forensics: None,
            wire_log: None,
            #[cfg(test)]
            observed_client_frames: None,
            status: BridgeStatus::start(),
            snapshot_seq: 0,
            rename: Rc::new(RefCell::new(None)),
            message: Rc::new(RefCell::new(None)),
            tab_rename: Rc::new(RefCell::new(None)),
            tab_rename_draft: Rc::new(RefCell::new(String::new())),
            open_surface: Rc::new(RefCell::new(None)),
            copy_pane: Rc::new(RefCell::new(None)),
            copy_session: Rc::new(RefCell::new(None)),
            pending_workspace_create: RefCell::new(HashMap::new()),
            workspace_create_outcomes: RefCell::new(Vec::new()),
            pending_tab_create: RefCell::new(HashMap::new()),
            tab_create_outcomes: RefCell::new(Vec::new()),
            focus: RefCell::new(FocusState::default()),
            focus_errors: VecDeque::new(),
        }
    }

    /// Attach the shared stall-forensics probe (issue #715) — the view
    /// owns it; the host records correlated client-frame sends and
    /// inbound frame arrivals against it.
    pub fn set_forensics(&mut self, forensics: Arc<Mutex<Forensics>>) {
        self.forensics = Some(forensics);
    }

    /// Server frames shed because the UI queue stayed full past
    /// [`BRIDGE_FRAME_SEND_TIMEOUT`] (issue #713) — diagnostics/tests.
    pub fn frames_dropped(&self) -> usize {
        self.frames_dropped.load(Ordering::Relaxed)
    }

    /// Inbound terminal frames shed by the queue bound, as
    /// `(ops, bytes)` (issue #713) — diagnostics/tests.
    pub fn terminal_inbound_dropped(&self) -> (u64, u64) {
        self.terminal_inbound_dropped
    }

    /// Queue one terminal-direction frame under the count+byte
    /// ceilings — drop-oldest on overflow so a stalled UI poll cannot
    /// grow memory without bound (issue #713). `terminal_data` payloads
    /// are self-contained viewport repaints, so shedding the oldest
    /// queued frames still converges the surface on the newest frame;
    /// control frames (`Closed`, `MouseCapture`, `ScrollChanged`) are
    /// re-asserted by later server traffic (`closed_panes` is already
    /// updated independent of the queue).
    fn queue_terminal_inbound(&mut self, frame: TerminalInbound) {
        let bytes = inbound_frame_bytes(&frame);
        // perf-gpui delivery counters (issue #791): count bytes only
        // for frames actually queued (shed frames never reach the
        // view), `terminal_closed` as a detach.
        let is_data = matches!(frame, TerminalInbound::Data { .. });
        let is_closed = matches!(frame, TerminalInbound::Closed { .. });
        let note_queued = |host: &Self, bytes: usize| {
            if let Some(f) = &host.forensics {
                let mut f = f.lock().unwrap();
                if is_data {
                    f.note_delivery_bytes(bytes as u64);
                }
                if is_closed {
                    f.note_detach();
                }
            }
        };
        let fits = |q: &BoundedOpQueue<TerminalInbound>| {
            q.len() < TERMINAL_INBOUND_MAX_OPS && q.bytes() + bytes <= TERMINAL_INBOUND_MAX_BYTES
        };
        if fits(&self.terminal_inbound) {
            // Infallible under the pre-check — same ceilings.
            let _ = self.terminal_inbound.push(frame, bytes);
            note_queued(self, bytes);
            return;
        }
        // Overflow: drop-oldest until the frame fits (or the queue
        // empties — a single frame larger than the byte ceiling can
        // never be queued and is shed like any other overflow).
        while !fits(&self.terminal_inbound) {
            let Some(oldest) = self.terminal_inbound.pop_front() else {
                break;
            };
            self.terminal_inbound_dropped.0 += 1;
            self.terminal_inbound_dropped.1 += inbound_frame_bytes(&oldest) as u64;
        }
        if fits(&self.terminal_inbound) {
            let _ = self.terminal_inbound.push(frame, bytes);
            note_queued(self, bytes);
        } else {
            self.terminal_inbound_dropped.0 += 1;
            self.terminal_inbound_dropped.1 += bytes as u64;
        }
    }

    /// Drain pending frames/messages. Returns `true` when anything
    /// model-relevant changed (caller rebuilds `ShellModel` + notifies).
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(frame) = self.frames.try_recv() {
            changed |= self.handle_frame_value(&frame);
        }
        // Reconcile-driven snapshot mutations (overlay apply, remote-
        // truth restore) are model changes too — without this the
        // next-frame local feedback would wait for an unrelated
        // inbound frame (issue #1637 audit).
        changed |= self.reconcile_focus_intents();
        changed |= self.advance_workspace_creates(Instant::now());
        changed
    }

    /// Route a client→bridge action. `frame_json` must be a valid
    /// `ClientFrame` object (`{"type": ..., ...}`); it is decoded through
    /// `protocol_codec::decode_client_frame` — the same guard the WS
    /// ingress applies — then handed to the hub.
    pub fn send_client_frame(&self, frame_json: Value) -> Result<(), String> {
        let frame: ClientFrame = protocol_codec::decode_client_frame(&frame_json)?;
        #[cfg(test)]
        if let Some(frames) = &self.observed_client_frames {
            frames.borrow_mut().push(frame.clone());
            // The isolated recorder drives replies with injected server frames.
            // Even without a connect factory the hub resolves local plugins
            // and could launch a real account query. Stop before dispatch.
            if self.wire_log.is_some()
                && matches!(
                    &frame,
                    ClientFrame::PluginList { machine, .. } | ClientFrame::PluginCall { machine, .. }
                        if machine.as_deref().unwrap_or(LOCAL_MACHINE) == LOCAL_MACHINE
                )
            {
                return Ok(());
            }
        }
        self.hub.handle_frame(&frame);
        self.note_rpc_sent(&frame);
        Ok(())
    }

    /// Forensics pending-RPC ledger (issue #715): every client frame
    /// type whose result arrives on the `rpc_result` channel registers
    /// with send time/kind/peer. Ids and labels only — params are never
    /// recorded.
    fn note_rpc_sent(&self, frame: &ClientFrame) {
        let Some(forensics) = &self.forensics else {
            return;
        };
        let (id, kind, method, peer): (&str, &str, String, String) = match frame {
            ClientFrame::Rpc {
                id,
                method,
                machine,
                ..
            } => (
                id.as_str(),
                "rpc",
                method.clone(),
                machine.clone().unwrap_or_else(|| LOCAL_MACHINE.to_string()),
            ),
            ClientFrame::PluginCall {
                id,
                machine,
                plugin,
                command,
                ..
            } => (
                id.as_str(),
                "plugin_call",
                format!("{plugin}.{command}"),
                machine.clone().unwrap_or_else(|| LOCAL_MACHINE.to_string()),
            ),
            ClientFrame::PluginList { id, machine, .. } => (
                id.as_str(),
                "plugin_list",
                "plugin_list".to_string(),
                machine.clone().unwrap_or_else(|| LOCAL_MACHINE.to_string()),
            ),
            ClientFrame::MachineAdd { id, target, .. } => (
                id.as_str(),
                "machine_add",
                "machine_add".to_string(),
                target.clone(),
            ),
            ClientFrame::MachineRemove { id, machine, .. } => (
                id.as_str(),
                "machine_remove",
                "machine_remove".to_string(),
                machine.clone(),
            ),
            ClientFrame::MachineUpdate { id, machine, .. } => (
                id.as_str(),
                "machine_update",
                "machine_update".to_string(),
                machine.clone(),
            ),
            _ => return,
        };
        forensics
            .lock()
            .unwrap()
            .note_rpc_sent(id, kind, &method, &peer);
    }

    /// Convenience: `rpc` client frame for `machine`.
    pub fn rpc(&self, machine: &str, method: &str, params: Value) -> Result<(), String> {
        self.rpc_with_id(machine, method, params, &format!("ui-{}", uuidish()))
    }

    /// `rpc` with a caller-chosen request id — view-side consumers that
    /// correlate `rpc_result` frames (the worktree branch index,
    /// issue #657) need a known id up front.
    pub fn rpc_with_id(
        &self,
        machine: &str,
        method: &str,
        params: Value,
        id: &str,
    ) -> Result<(), String> {
        let mut frame = Map::new();
        frame.insert("type".into(), json!("rpc"));
        frame.insert("id".into(), json!(id));
        frame.insert("method".into(), json!(method));
        frame.insert("params".into(), params);
        frame.insert("machine".into(), json!(machine));
        self.send_client_frame(Value::Object(frame))
    }

    fn message_machine_online(&self, machine: &str) -> bool {
        self.machines.iter().any(|info| {
            info.id.as_deref() == Some(machine) && info.status.as_deref() == Some("online")
        })
    }

    /// Monotonic count of observed unavailable transitions for
    /// `machine` — see the field docs (issue #1807).
    pub fn machine_unavailable_tick(&self, machine: &str) -> u64 {
        self.machine_unavailable_ticks
            .get(machine)
            .copied()
            .unwrap_or(0)
    }

    fn note_machine_unavailable(&mut self, id: &str) {
        *self
            .machine_unavailable_ticks
            .entry(id.to_string())
            .or_insert(0) += 1;
    }

    fn interrupt_message(&self, machine: &str, pane: Option<&str>) -> bool {
        self.message.borrow_mut().as_mut().is_some_and(|message| {
            message.machine == machine
                && pane.is_none_or(|pane| message.pane_id == pane)
                && message.interrupt()
        })
    }

    fn handle_message_result(&self, id: &str, sender: Option<&str>, frame: &Value) -> bool {
        let mut slot = self.message.borrow_mut();
        let Some(message) = slot.as_mut() else { return false };
        let MessageState::Pending { id: pending_id, step, .. } = &message.state else {
            return false;
        };
        if sender != Some(message.machine.as_str()) || id != pending_id {
            return false;
        }
        let step = *step;
        let now = Instant::now();
        if message.expire(now) {
            return true;
        }
        let ok = frame.get("ok").and_then(Value::as_bool);
        let connection_error = matches!(
            frame.pointer("/error/code").and_then(Value::as_str),
            Some("machine_unavailable" | "machine_connecting")
        );
        if !self.message_machine_online(&message.machine) || connection_error {
            return message.interrupt();
        }
        match ok {
            Some(true) if step == MessageStep::Text => {
                message.dispatch(self, MessageStep::Enter, now);
            }
            Some(true) => *slot = None,
            _ => message.fail(step, "The request was not confirmed. Check the pane before retrying."),
        }
        true
    }

    /// `plugin_call` client frame (ADR-0011) — one plugin contract
    /// command on `machine`; the result arrives as a correlated
    /// `rpc_result` (the plugin's JSON document on success, a coded
    /// `error` on failure). `stdin` is written to the plugin CLI's
    /// stdin and closed immediately (bounded, never logged — issue
    /// #458); `timeout_ms` is omitted when `None`.
    pub fn plugin_call(&self, machine: &str, call: PluginCallSpec, id: &str) -> Result<(), String> {
        let PluginCallSpec {
            plugin,
            command,
            args,
            stdin,
            timeout_ms,
        } = call;
        let mut frame = Map::new();
        frame.insert("type".into(), json!("plugin_call"));
        frame.insert("id".into(), json!(id));
        frame.insert("machine".into(), json!(machine));
        frame.insert("plugin".into(), json!(plugin));
        frame.insert("command".into(), json!(command));
        if !args.is_empty() {
            frame.insert(
                "args".into(),
                Value::Array(args.into_iter().map(Value::String).collect()),
            );
        }
        if let Some(stdin) = stdin {
            frame.insert("stdin".into(), json!(stdin));
        }
        if let Some(ms) = timeout_ms {
            frame.insert("timeout_ms".into(), json!(ms));
        }
        self.send_client_frame(Value::Object(frame))
    }

    /// Count of `snapshots` mutations so far — bumped per delivered
    /// snapshot and per reconcile-driven rewrite (issue #684
    /// deferred-focus gate, issue #1637).
    pub fn snapshot_seq(&self) -> u64 {
        self.snapshot_seq
    }

    /// Drain queued `rpc_result` frames (once per poll tick).
    pub fn drain_rpc_results(&mut self) -> Vec<RpcResultFrame> {
        self.rpc_results.drain(..).collect()
    }

    fn advance_workspace_creates(&self, now: Instant) -> bool {
        let mut changed = false;
        self.pending_workspace_create.borrow_mut().retain(|machine, request| {
            let session = self.hub.session_generation(machine);
            let reason = if now >= request.deadline {
                Some("Workspace creation was not confirmed. Check the workspace list before retrying.")
            } else {
                match (&request.phase, session) {
                    (CreatePhase::Connecting, Some(session)) => {
                        request.phase = CreatePhase::Sent { session };
                        changed = true;
                        self.rpc_with_id(machine, "workspace.create", json!({ "focus": true }), &request.id)
                            .err().map(|_| "The workspace request could not be sent.")
                    }
                    (CreatePhase::Sent { session: expected }
                    | CreatePhase::AwaitingSnapshot { session: expected, .. }, session)
                        if session != Some(*expected) =>
                    {
                        Some("The machine session changed. Check the workspace list before retrying.")
                    }
                    _ => None,
                }
            };
            if let Some(reason) = reason {
                self.workspace_create_outcomes.borrow_mut().push(WorkspaceCreateOutcome {
                    machine: machine.clone(),
                    id: request.id.clone(),
                    reason,
                });
                changed = true;
                false
            } else {
                true
            }
        });
        changed
    }

    fn interrupt_workspace_create(&self, machine: &str, reason: &'static str) -> bool {
        let Some(request) = self.pending_workspace_create.borrow_mut().remove(machine) else {
            return false;
        };
        self.workspace_create_outcomes.borrow_mut().push(WorkspaceCreateOutcome {
            machine: machine.to_owned(),
            id: request.id,
            reason,
        });
        true
    }

    fn handle_workspace_create_result(&self, id: &str, machine: &str, frame: &Value) -> bool {
        let now = Instant::now();
        let mut pending = self.pending_workspace_create.borrow_mut();
        let Some(request) = pending.get_mut(machine).filter(|request| request.id == id) else {
            return false;
        };
        let CreatePhase::Sent { session } = request.phase else {
            return false;
        };
        if now >= request.deadline || self.hub.session_generation(machine) != Some(session) {
            drop(pending);
            return self.advance_workspace_creates(now);
        }
        let workspace_id = frame.pointer("/result/workspace/workspace_id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty());
        if let (Some(true), Some(workspace_id)) = (frame.get("ok").and_then(Value::as_bool), workspace_id) {
            request.phase = CreatePhase::AwaitingSnapshot { session, workspace_id: workspace_id.to_owned() };
            true
        } else {
            drop(pending);
            self.interrupt_workspace_create(machine, "Workspace creation was not confirmed. Check the workspace list before retrying.")
        }
    }

    pub(crate) fn settle_workspace_creates(&self, router: &mut Router) -> Vec<(String, &'static str)> {
        let outcomes = std::mem::take(&mut *self.workspace_create_outcomes.borrow_mut());
        let mut errors = Vec::new();
        for WorkspaceCreateOutcome { machine, id, reason } in outcomes {
            router.settle_workspace_create(&id);
            errors.push((machine, reason));
        }

        let mut destination = None;
        let now = Instant::now();
        self.pending_workspace_create.borrow_mut().retain(|machine, request| {
            let CreatePhase::AwaitingSnapshot { session, workspace_id } = &request.phase else {
                return true;
            };
            let confirmed = now < request.deadline
                && self.hub.session_generation(machine) == Some(*session)
                && self.snapshots.get(machine).and_then(|snapshot| snapshot.workspaces.as_deref())
                    .is_some_and(|workspaces| workspaces.iter().any(|ws| {
                        ws.workspace_id.as_deref() == Some(workspace_id.as_str())
                    }));
            if !confirmed {
                return true;
            }
            if router.settle_workspace_create(&request.id) {
                destination = Some((machine.clone(), workspace_id.clone()));
            }
            false
        });
        if let Some((machine, workspace_id)) = destination {
            router.navigate(&Router::workspace_hash(&machine, &workspace_id));
        }
        errors
    }

    pub(crate) fn take_rpc_result(&mut self, id: &str, machine: &str) -> Option<RpcResultFrame> {
        let index = self.rpc_results.iter()
            .position(|frame| frame.id == id && frame.machine == machine)?;
        self.rpc_results.remove(index)
    }

    /// Read herdr's full snapshot through an installed session, independent of
    /// the summary/probe snapshots that drive the sidebar.
    pub(crate) fn request_machine_snapshot(&self, machine: &str) -> Result<String, String> {
        let id = format!("palette-snapshot-{}", uuidish());
        self.rpc_with_id(machine, "session.snapshot", json!({}), &id)?;
        Ok(id)
    }

    pub(crate) fn request_palette_focus(
        &self,
        machine: &str,
        method: &str,
        params: Value,
    ) -> Result<String, String> {
        let id = format!("palette-focus-{}", uuidish());
        self.rpc_with_id(machine, method, params, &id)?;
        Ok(id)
    }

    /// The machine the hub currently runs in full detail, if any.
    /// Whether the bridge has delivered its first `ready` frame — the
    /// signal behind the sidebar connection note (`Connecting to
    /// herdr…` / `Bridge disconnected — retrying…`, #1015).
    pub fn bridge_ready(&self) -> bool {
        self.ready_marked
    }

    /// Canonical `bridge.connection` analogue (`"connecting" | "open" |
    /// "closed"`, api.ts `onStatus`) for the sidebar connection note
    /// (#1015): the local machine's `machine_status` is the CPUI
    /// bridge's reachability signal — `online` maps to `open`,
    /// `connecting`/`reconnecting` to `connecting`, every other status
    /// (offline/error/auth/unreachable/disabled) to `closed`.
    pub fn bridge_connection(&self) -> &'static str {
        let status = self
            .machines
            .iter()
            .find(|m| m.id.as_deref() == Some(LOCAL_MACHINE))
            .and_then(|m| m.status.as_deref())
            .unwrap_or("connecting");
        match status {
            "online" => "open",
            "connecting" | "reconnecting" => "connecting",
            _ => "closed",
        }
    }

    pub fn selected_machine(&self) -> Option<String> {
        self.hub.selected()
    }

    /// Select a workspace: `machine_select` when crossing machines,
    /// then `workspace.focus` — the same call pair `bridge.ts
    /// selectWorkspace` issues (herdr owns the actual focus change; the
    /// snapshot refetch confirms it). `current_machine` is the view's
    /// tracked selection so redundant `machine_select` frames are not
    /// sent for same-machine clicks.
    pub fn select_workspace(&self, machine: &str, workspace_id: &str, current_machine: &str) {
        if machine != current_machine
            || (machine != LOCAL_MACHINE && self.selected_machine().as_deref() != Some(machine))
        {
            let _ = self.send_client_frame(json!({
                "type": "machine_select",
                "machine": machine,
            }));
        }
        // Issue #1637: the selection display is locally determinable —
        // record the intent so the overlay paints next frame; the
        // correlated `focus-intent-{gen}` id lets an rpc failure
        // expire it instead of faking success.
        let gen = self.note_focus_intent(machine, Some(workspace_id), None, None);
        let id = format!("{FOCUS_RPC_PREFIX}{gen}");
        if self
            .rpc_with_id(
                machine,
                "workspace.focus",
                json!({ "workspace_id": workspace_id }),
                &id,
            )
            .is_err()
        {
            self.expire_focus_intent(machine, gen);
        }
    }

    /// `machine_connect` client frame — lazily brings an enabled
    /// machine's session up so its summary snapshot (workspace list)
    /// reaches `snapshots[id]`. The hub dedups in-flight connects and
    /// existing sessions, so repeated calls are cheap no-ops; callers
    /// still track their own "requested" set to avoid frame spam after
    /// a failed attempt.
    pub fn machine_connect(&self, machine: &str) {
        let _ = self.send_client_frame(json!({
            "type": "machine_connect",
            "machine": machine,
        }));
    }

    /// Create and focus a workspace through the existing machine session.
    ///
    /// Canonical `newWorkspace` (`src/shell/bridge/connection.ts`)
    /// awaits `ensureMachine` before issuing `workspace.create`; the
    /// hub refuses `rpc` frames while a machine is still connecting
    /// (`machine_connecting`) and `machine_connect` on a live remote
    /// session drops it for a rebuild — firing both frames back-to-back
    /// therefore lost the create silently (issue #1604). A live
    /// session gets the RPC directly (no pointless reconnect); a cold
    /// one gets `machine_connect` plus a deferred create that `poll`
    /// flushes once the session lands.
    pub(crate) fn create_workspace(&self, machine: &str, router: &mut Router) -> bool {
        let mut pending = self.pending_workspace_create.borrow_mut();
        if pending.contains_key(machine) {
            return false;
        }
        let now = Instant::now();
        let id = format!("{WORKSPACE_CREATE_RPC_PREFIX}{}", uuidish());
        pending.insert(machine.to_owned(), WorkspaceCreate {
            id: id.clone(),
            deadline: now + PENDING_WORKSPACE_CREATE_TIMEOUT,
            phase: CreatePhase::Connecting,
        });
        drop(pending);
        router.begin_workspace_create(machine, id);
        if !self.hub.has_session(machine) {
            self.machine_connect(machine);
        }
        self.advance_workspace_creates(now);
        true
    }

    /// Test hook (issue #1604): whether a `workspace.create` is
    /// deferred waiting for `machine`'s session — `isolated_for_test`
    /// rigs have no connect factory, so the flush never lands there.
    #[cfg(test)]
    pub(crate) fn has_pending_workspace_create(&self, machine: &str) -> bool {
        self.pending_workspace_create
            .borrow()
            .contains_key(machine)
    }

    /// In-flight `workspace.create` requests for the sidebar's
    /// pending rows (issue #1766): one entry per machine — the map
    /// keys on machine, so a second create on the same machine is
    /// already a no-op in [`Self::create_workspace`]. `workspace_id`
    /// is `Some` only in the Confirming phase, once herdr's ack named
    /// the created workspace.
    pub(crate) fn pending_workspace_creates(&self) -> Vec<PendingWorkspaceCreate> {
        self.pending_workspace_create
            .borrow()
            .iter()
            .map(|(machine, request)| {
                let (phase, workspace_id) = match &request.phase {
                    CreatePhase::Connecting => (PendingWorkspaceCreatePhase::Connecting, None),
                    CreatePhase::Sent { .. } => (PendingWorkspaceCreatePhase::Sent, None),
                    CreatePhase::AwaitingSnapshot { workspace_id, .. } => (
                        PendingWorkspaceCreatePhase::Confirming,
                        Some(workspace_id.clone()),
                    ),
                };
                PendingWorkspaceCreate {
                    machine: machine.clone(),
                    phase,
                    workspace_id,
                }
            })
            .collect()
    }

    /// `tab.create` with pending-state correlation (issue #1766): the
    /// strip's "creating" pill reads [`Self::pending_tab_create`], a
    /// second click while pending is a no-op, and failures surface
    /// through [`Self::settle_tab_creates`]. Unlike `workspace.create`
    /// the machine session must already be live — the affordance only
    /// exists on a resolved canvas — so there is no deferred-connect
    /// phase; a missing session is an immediate outcome.
    pub(crate) fn create_tab(&self, machine: &str, workspace_id: &str) -> bool {
        let key = tab_create_key(machine, workspace_id);
        if self.pending_tab_create.borrow().contains_key(&key) {
            return false;
        }
        let Some(session) = self.hub.session_generation(machine) else {
            self.tab_create_outcomes.borrow_mut().push(TabCreateOutcome {
                machine: machine.to_owned(),
                reason: "The machine is not connected. Check the tab list before retrying.",
            });
            return false;
        };
        let id = format!("{TAB_CREATE_RPC_PREFIX}{}", uuidish());
        self.pending_tab_create.borrow_mut().insert(
            key.clone(),
            TabCreate {
                id: id.clone(),
                machine: machine.to_owned(),
                workspace_id: workspace_id.to_owned(),
                deadline: Instant::now() + PENDING_TAB_CREATE_TIMEOUT,
                phase: TabCreatePhase::Sent { session },
            },
        );
        if self
            .rpc_with_id(
                machine,
                "tab.create",
                json!({ "workspace_id": workspace_id, "focus": true }),
                &id,
            )
            .is_err()
        {
            self.pending_tab_create.borrow_mut().remove(&key);
            self.tab_create_outcomes.borrow_mut().push(TabCreateOutcome {
                machine: machine.to_owned(),
                reason: "The tab request could not be sent.",
            });
            return false;
        }
        true
    }

    /// Read model for the tab strip's pending pill (issue #1766) —
    /// `None` once the create confirmed, failed or was interrupted.
    pub(crate) fn pending_tab_create(
        &self,
        machine: &str,
        workspace_id: &str,
    ) -> Option<PendingTabCreate> {
        self.pending_tab_create
            .borrow()
            .get(&tab_create_key(machine, workspace_id))
            .map(|request| PendingTabCreate {
                phase: match &request.phase {
                    TabCreatePhase::Sent { .. } => PendingTabCreatePhase::Sent,
                    TabCreatePhase::AwaitingSnapshot { .. } => {
                        PendingTabCreatePhase::AwaitingSnapshot
                    }
                },
            })
    }

    /// Test hook (issue #1766 re-audit): pull `machine`/`workspace_id`'s
    /// pending `tab.create` deadline into the past so the next
    /// `settle_tab_creates` expires it — deadline-path tests cannot
    /// wait out [`PENDING_TAB_CREATE_TIMEOUT`].
    #[cfg(test)]
    pub(crate) fn expire_tab_create_deadline_for_test(
        &self,
        machine: &str,
        workspace_id: &str,
    ) {
        if let Some(request) = self
            .pending_tab_create
            .borrow_mut()
            .get_mut(&tab_create_key(machine, workspace_id))
        {
            request.deadline = Instant::now();
        }
    }

    /// Whether the machine's latest snapshot lists the tab the ack
    /// named for `request`'s workspace — the AwaitingSnapshot confirm
    /// (issue #1766). Id-only: herdr v0.9.5 `TabCreated` always carries
    /// `tab: TabInfo`, so a missing ack id never reaches this phase and
    /// a tab another client created on the same workspace cannot
    /// satisfy the confirm.
    fn snapshot_has_new_tab(&self, request: &TabCreate) -> bool {
        let TabCreatePhase::AwaitingSnapshot { tab_id, .. } = &request.phase else {
            return false;
        };
        self.snapshots
            .get(&request.machine)
            .and_then(|snapshot| snapshot.tabs.as_deref())
            .unwrap_or(&[])
            .iter()
            .any(|tab| {
                tab.workspace_id.as_deref() == Some(request.workspace_id.as_str())
                    && tab.tab_id.as_deref() == Some(tab_id.as_str())
            })
    }

    /// Advance + drain pending `tab.create` state — called once per
    /// rendered frame by the shell beside `settle_workspace_creates`.
    /// Session-change and deadline failures become `(machine, reason)`
    /// outcomes for the toast pipeline; an AwaitingSnapshot request
    /// confirms (removes silently — herdr already acked) when the
    /// snapshot shows the new tab. Returns the frame's failures.
    pub(crate) fn settle_tab_creates(&self) -> Vec<(String, &'static str)> {
        let now = Instant::now();
        let mut errors: Vec<(String, &'static str)> = std::mem::take(
            &mut *self.tab_create_outcomes.borrow_mut(),
        )
        .into_iter()
        .map(|outcome| (outcome.machine, outcome.reason))
        .collect();
        self.pending_tab_create.borrow_mut().retain(|_, request| {
            let session = match &request.phase {
                TabCreatePhase::Sent { session }
                | TabCreatePhase::AwaitingSnapshot { session, .. } => *session,
            };
            let live = self.hub.session_generation(&request.machine) == Some(session);
            // A snapshot that lands after the deadline expires the
            // request distinctly below — it must not silently confirm
            // (same gate as `settle_workspace_creates`, issue #1766
            // re-audit).
            let confirmed = now < request.deadline
                && live
                && matches!(&request.phase, TabCreatePhase::AwaitingSnapshot { .. })
                && self.snapshot_has_new_tab(request);
            if confirmed {
                return false;
            }
            let reason = if now >= request.deadline {
                Some("Tab creation was not confirmed. Check the tab list before retrying.")
            } else if !live {
                Some("The machine session changed. Check the tab list before retrying.")
            } else {
                None
            };
            match reason {
                Some(reason) => {
                    errors.push((request.machine.clone(), reason));
                    false
                }
                None => true,
            }
        });
        errors
    }

    fn interrupt_tab_creates(&self, machine: &str, reason: &'static str) -> bool {
        {
            let mut pending = self.pending_tab_create.borrow_mut();
            let keys: Vec<String> = pending
                .iter()
                .filter(|(_, request)| request.machine == machine)
                .map(|(key, _)| key.clone())
                .collect();
            if keys.is_empty() {
                return false;
            }
            for key in &keys {
                pending.remove(key);
            }
        }
        self.tab_create_outcomes.borrow_mut().push(TabCreateOutcome {
            machine: machine.to_owned(),
            reason,
        });
        true
    }

    fn handle_tab_create_result(&self, id: &str, machine: &str, frame: &Value) -> bool {
        let key = self
            .pending_tab_create
            .borrow()
            .iter()
            .find(|(_, request)| request.id == id && request.machine == machine)
            .map(|(key, _)| key.clone());
        let Some(key) = key else {
            return false;
        };
        let mut pending = self.pending_tab_create.borrow_mut();
        let Some(request) = pending.get_mut(&key) else {
            return false;
        };
        let session = match &request.phase {
            TabCreatePhase::Sent { session } => *session,
            // Duplicate/late ack for an already-confirming request.
            TabCreatePhase::AwaitingSnapshot { .. } => return true,
        };
        if self.hub.session_generation(machine) != Some(session) {
            // Stale ack — `settle_tab_creates` reports the session
            // change on the next frame.
            return true;
        }
        if Instant::now() >= request.deadline {
            // Late ack — `settle_tab_creates` expires the entry with
            // the deadline reason on the next frame; it must not
            // resurrect a confirm the deadline already ended.
            return true;
        }
        if frame.get("ok").and_then(Value::as_bool) == Some(true) {
            // Confirm only by the id herdr's ack named —
            // `/result/tab/tab_id`, the `ResponseResult::TabCreated`
            // `tab: TabInfo` shape (herdr v0.9.5
            // `src/api/schema/response.rs`). An ack without an id
            // fails closed like `workspace.create`'s missing
            // `workspace_id`: the create stays unconfirmed and the
            // outcome path lets the user check the tab list and
            // retry — an arbitrary new tab is never accepted as
            // proof (issue #1766 re-audit).
            let tab_id = frame
                .pointer("/result/tab/tab_id")
                .or_else(|| frame.pointer("/result/tab_id"))
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .map(str::to_owned);
            match tab_id {
                Some(tab_id) => {
                    request.phase = TabCreatePhase::AwaitingSnapshot { session, tab_id };
                }
                None => {
                    pending.remove(&key);
                    drop(pending);
                    self.tab_create_outcomes.borrow_mut().push(TabCreateOutcome {
                        machine: machine.to_owned(),
                        reason: "Tab creation was not confirmed. Check the tab list before retrying.",
                    });
                }
            }
        } else {
            pending.remove(&key);
            drop(pending);
            self.tab_create_outcomes.borrow_mut().push(TabCreateOutcome {
                machine: machine.to_owned(),
                reason: "Tab creation was not confirmed. Check the tab list before retrying.",
            });
        }
        true
    }

    /// `machine_disconnect` client frame — canonical
    /// `machineDisconnect` (`src/lib/client/api.ts`); the hub drops the
    /// machine's session and summary snapshot.
    pub fn machine_disconnect(&self, machine: &str) {
        self.interrupt_message(machine, None);
        self.interrupt_workspace_create(machine, "The machine disconnected. Check the workspace list before retrying.");
        self.interrupt_tab_creates(machine, "The machine disconnected. Check the tab list before retrying.");
        let _ = self.send_client_frame(json!({
            "type": "machine_disconnect",
            "machine": machine,
        }));
        // Issue #1637: the session is going away — expire any pending
        // focus intent so the overlay reverts to remote truth on the
        // next poll instead of pinning a focus the machine no longer
        // has.
        self.expire_focus_intent(machine, u64::MAX);
    }

    /// `machine_add` client frame — `machineAdd` parity
    /// (`src/lib/client/api.ts`, issue #1605): registers an SSH
    /// endpoint in herdr's own machine registry; `herdr machine add`
    /// may ask for approval in the user's terminal.
    pub fn machine_add(&self, label: &str, target: &str, session: Option<&str>) {
        let mut frame = json!({
            "type": "machine_add",
            "id": format!("ui-{}", uuidish()),
            "label": label,
            "target": target,
        });
        if let Some(session) = session.map(str::trim).filter(|s| !s.is_empty()) {
            frame["session"] = json!(session);
        }
        let _ = self.send_client_frame(frame);
    }

    /// `machine_remove` client frame — `machineRemove` parity; the
    /// registry entry leaves herdr's `endpoints.json`, running
    /// sessions disconnect, panes are not killed.
    pub fn machine_remove(&self, machine: &str) {
        self.interrupt_message(machine, None);
        self.interrupt_workspace_create(machine, "The machine was removed.");
        self.interrupt_tab_creates(machine, "The machine was removed. Check the tab list before retrying.");
        let _ = self.send_client_frame(json!({
            "type": "machine_remove",
            "id": format!("ui-{}", uuidish()),
            "machine": machine,
        }));
        // Same focus-intent expiry as `machine_disconnect` (issue #1637).
        self.expire_focus_intent(machine, u64::MAX);
    }

    /// `machine_update` client frame — `machineUpdate` parity; at
    /// least one of `label`/`enabled` must be `Some` (the codec
    /// rejects empty updates).
    pub fn machine_update(&self, machine: &str, label: Option<&str>, enabled: Option<bool>) {
        let mut frame = json!({
            "type": "machine_update",
            "id": format!("ui-{}", uuidish()),
            "machine": machine,
        });
        if let Some(label) = label {
            frame["label"] = json!(label);
        }
        if let Some(enabled) = enabled {
            frame["enabled"] = json!(enabled);
        }
        let _ = self.send_client_frame(frame);
    }

    /// `tab.focus` for the content tab strip.
    pub fn focus_tab(&self, machine: &str, tab_id: &str) {
        let gen = self.note_focus_intent(machine, None, Some(tab_id), None);
        let id = format!("{FOCUS_RPC_PREFIX}{gen}");
        if self
            .rpc_with_id(machine, "tab.focus", json!({ "tab_id": tab_id }), &id)
            .is_err()
        {
            self.expire_focus_intent(machine, gen);
        }
    }

    /// `pane.focus` for a canvas pane placeholder click.
    pub fn focus_pane(&self, machine: &str, pane_id: &str) {
        let gen = self.note_focus_intent(machine, None, None, Some(pane_id));
        let id = format!("{FOCUS_RPC_PREFIX}{gen}");
        if self
            .rpc_with_id(machine, "pane.focus", json!({ "pane_id": pane_id }), &id)
            .is_err()
        {
            self.expire_focus_intent(machine, gen);
        }
        // Operator-role bookkeeping (issue #584): real input intent, not
        // a bare focus — but pane.focus is what the TS canvas issues on
        // click, so mirror it exactly.
    }

    /// Record a local focus intent for `machine` (issue #1637) — the
    /// newest intent wins; the overlay merges on the next `poll` /
    /// snapshot pass. Returns the generation for `focus-intent-{gen}`
    /// rpc id correlation. Callers that issue the RPC through a
    /// non-correlated path (palette jump stages) do not call this —
    /// their sequenced navigation intentionally awaits acks.
    fn note_focus_intent(
        &self,
        machine: &str,
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
        pane_id: Option<&str>,
    ) -> u64 {
        let mut st = self.focus.borrow_mut();
        st.seq += 1;
        let gen = st.seq;
        st.intents.insert(
            machine.to_string(),
            FocusEntry {
                intent: FocusIntent {
                    workspace_id: workspace_id.map(str::to_string),
                    tab_id: tab_id.map(str::to_string),
                    pane_id: pane_id.map(str::to_string),
                    generation: gen,
                    deadline: Instant::now() + FOCUS_INTENT_TTL,
                },
                applied: false,
                rpc_ok: false,
            },
        );
        gen
    }

    /// Mark `machine`'s intent with `generation` expired — the next
    /// `poll` reconcile restores the stashed remote snapshot. Used
    /// when the RPC could not even be sent, or the session is being
    /// torn down (`machine_disconnect`/`machine_remove`).
    fn expire_focus_intent(&self, machine: &str, generation: u64) {
        let mut st = self.focus.borrow_mut();
        if let Some(entry) = st.intents.get_mut(machine) {
            if generation == u64::MAX || entry.intent.generation == generation {
                entry.intent.deadline = Instant::now();
            }
        }
    }

    /// Merge pending focus intents into `snapshots` and expire stale
    /// ones — runs on the UI poll tick so a click's overlay lands on
    /// the next frame, never inside a network wait (issue #1637).
    /// Expiry covers the TTL and explicit marks (send failure,
    /// disconnect/remove, correlated rpc failure). Returns `true` when
    /// any `snapshots` entry was rewritten — `poll` folds that into
    /// its model-changed flag and `snapshot_seq` so seq-gated
    /// consumers (attention observe, worktree sync) see the mutation.
    fn reconcile_focus_intents(&mut self) -> bool {
        let now = Instant::now();
        let expired: Vec<String> = {
            let st = self.focus.borrow();
            st.intents
                .iter()
                .filter(|(_, entry)| entry.intent.expired(now))
                .map(|(machine, _)| machine.clone())
                .collect()
        };
        let mut changed = false;
        for machine in expired {
            changed |= self.restore_focus_machine(&machine);
        }
        let pending: Vec<String> = self
            .focus
            .borrow()
            .intents
            .iter()
            .filter(|(_, entry)| !entry.applied)
            .map(|(machine, _)| machine.clone())
            .collect();
        if pending.is_empty() {
            if changed {
                self.snapshot_seq += 1;
            }
            return changed;
        }
        let mut st = self.focus.borrow_mut();
        // Split the map borrows once — `RefMut` derefs cannot prove
        // `intents`/`raw` disjoint across separate accesses.
        let FocusState { intents, raw, .. } = &mut *st;
        for machine in pending {
            let (Some(entry), Some(snapshot)) = (
                intents.get_mut(&machine),
                self.snapshots.get_mut(&machine),
            ) else {
                continue;
            };
            // First overlay for this machine: stash the remote truth
            // so expiry/failure/session reset restores it verbatim.
            // Later remote snapshots keep refreshing the stash inside
            // `handle_frame_value` while the intent stays pending.
            if !raw.contains_key(&machine) {
                raw.insert(machine.clone(), snapshot.clone());
            }
            let before = snapshot.clone();
            apply_focus_intent(snapshot, &entry.intent);
            entry.applied = true;
            changed |= *snapshot != before;
        }
        drop(st);
        if changed {
            self.snapshot_seq += 1;
        }
        changed
    }

    /// Drop `machine`'s intent and restore the stashed remote snapshot.
    /// The stash belongs to the machine's *displayed overlay*, not to
    /// the pending entry's `applied` flag (issue #1637 audit): a rapid
    /// repeat replaces the entry (`applied=false`) while the previous
    /// overlay is still on screen, so gating the restore on `applied`
    /// strands the stale focus until the next remote frame. Restoring
    /// whenever `raw` holds a snapshot returns the display to
    /// authoritative truth deterministically. Returns `true` when
    /// `snapshots[machine]` was rewritten.
    fn restore_focus_machine(&mut self, machine: &str) -> bool {
        let mut st = self.focus.borrow_mut();
        st.intents.remove(machine);
        let Some(raw) = st.raw.remove(machine) else {
            return false;
        };
        if self.snapshots.get(machine) == Some(&raw) {
            return false;
        }
        self.snapshots.insert(machine.to_string(), raw);
        true
    }

    /// Drain correlated focus-RPC failures — `(machine, message)` for
    /// the shell's toast pipeline (issue #1637). Called once per frame.
    pub fn drain_focus_errors(&mut self) -> Vec<(String, String)> {
        self.focus_errors.drain(..).collect()
    }

    /// Last-pane jump target (issue #1286) — herdr's `LastPane` guard:
    /// the session-tracked `previous_pane_id` resolves against the live
    /// snapshot and no-ops when it is still focused or no longer exists.
    /// Returns `(workspace_id, pane_id)` for the
    /// `select_workspace` + `focus_pane` jump.
    pub fn last_pane_target(&self, machine: &str) -> Option<(String, String)> {
        let pane_id = self.hub.last_pane(machine)?;
        let snap = self.snapshots.get(machine)?;
        if snap.focused_pane_id.as_deref() == Some(pane_id.as_str()) {
            return None;
        }
        let pane = snap
            .panes
            .as_ref()?
            .iter()
            .find(|p| p.pane_id.as_deref() == Some(pane_id.as_str()))?;
        let workspace_id = pane.workspace_id.clone()?;
        Some((workspace_id, pane_id))
    }

    /// Drain queued terminal-direction frames (attach stream data,
    /// mouse-capture flags, scroll reports, closes). Called once per
    /// poll tick by the view. The queue is bounded — see
    /// [`Self::queue_terminal_inbound`] for the shed policy.
    pub fn drain_terminal_inbound(&mut self) -> Vec<TerminalInbound> {
        self.terminal_inbound.drain()
    }

    /// Server-authoritative `(offset_from_bottom, max_offset_from_bottom)`
    /// for a pane, when known (snapshot seed or `pane.scroll_changed`).
    pub fn pane_scroll(&self, machine: &str, pane_id: &str) -> Option<(i64, i64)> {
        self.pane_scroll
            .get(&(machine.to_string(), pane_id.to_string()))
            .copied()
    }

    /// Whether `machine`'s session currently delivers summary-detail
    /// snapshots (issue #585) — summary machines get zero terminal
    /// delivery, so the view must not subscribe their panes.
    pub fn is_summary(&self, machine: &str) -> bool {
        self.summary_machines.contains(machine)
    }

    /// Machines with a connect attempt in flight — the
    /// `pendingMachines` analogue for the canvas session resolver
    /// (`resolveCanvasSession`, issue #1015 re-acceptance).
    pub fn pending_machines(&self) -> Vec<String> {
        self.hub.connecting()
    }

    /// Whether `machine` has a live `ClientSession` installed.
    pub fn has_session(&self, machine: &str) -> bool {
        self.hub.has_session(machine)
    }

    /// The session hub — pane-terminal egress closures capture the
    /// `Arc` so input ops can route `terminal_*` client frames without
    /// borrowing the view.
    pub fn hub(&self) -> Arc<SessionHub> {
        self.hub.clone()
    }

    /// A bridge with no connect factory and no hub worker — every
    /// session/probe/scroll query answers empty, client frames drop.
    /// Diagnostics/tests only (`TerminalHost` mounts, pointer-routing
    /// rigs); never wired to a real session.
    #[doc(hidden)]
    pub fn isolated_for_test() -> Self {
        let (_tx, frames) = sync_channel::<Value>(BRIDGE_FRAME_QUEUE_MAX);
        let wire_log = Arc::new(Mutex::new(Vec::<Value>::new()));
        let log = Arc::clone(&wire_log);
        let send: Arc<dyn Fn(Value) + Send + Sync> =
            Arc::new(move |v| log.lock().unwrap().push(v));
        Self {
            hub: Arc::new(SessionHub::new(send, None)),
            frames,
            frames_dropped: Arc::new(AtomicUsize::new(0)),
            snapshots: HashMap::new(),
            capabilities: HashMap::new(),
            machines: vec![local_machine_info()],
            machine_unavailable_ticks: HashMap::new(),
            machine_errors: HashMap::new(),
            closed_panes: HashMap::new(),
            terminal_inbound: BoundedOpQueue::with_limits(
                TERMINAL_INBOUND_MAX_OPS,
                TERMINAL_INBOUND_MAX_BYTES,
            ),
            terminal_inbound_dropped: (0, 0),
            pane_scroll: HashMap::new(),
            summary_machines: HashSet::new(),
            rpc_results: VecDeque::new(),
            ready_marked: false,
            forensics: None,
            wire_log: Some(wire_log),
            #[cfg(test)]
            observed_client_frames: None,
            status: BridgeStatus::detached(),
            snapshot_seq: 0,
            rename: Rc::new(RefCell::new(None)),
            message: Rc::new(RefCell::new(None)),
            tab_rename: Rc::new(RefCell::new(None)),
            tab_rename_draft: Rc::new(RefCell::new(String::new())),
            open_surface: Rc::new(RefCell::new(None)),
            copy_pane: Rc::new(RefCell::new(None)),
            copy_session: Rc::new(RefCell::new(None)),
            pending_workspace_create: RefCell::new(HashMap::new()),
            workspace_create_outcomes: RefCell::new(Vec::new()),
            pending_tab_create: RefCell::new(HashMap::new()),
            tab_create_outcomes: RefCell::new(Vec::new()),
            focus: RefCell::new(FocusState::default()),
            focus_errors: VecDeque::new(),
        }
    }

    /// Clear one pane's `terminal_closed` mark — the view-side half of
    /// attach revival (issue #644): takeover clicks and non-closed
    /// detaches (pane left the canvas, so a later return is a fresh
    /// mount like the TS unmount→remount path) call this so the next
    /// `sync_terminals` pass re-eligibles the pane.
    pub fn clear_closed(&mut self, machine: &str, pane_id: &str) {
        let empty = if let Some(panes) = self.closed_panes.get_mut(machine) {
            panes.remove(pane_id);
            panes.is_empty()
        } else {
            false
        };
        if empty {
            self.closed_panes.remove(machine);
        }
    }

    /// Record a `terminal_closed` mark without a wire frame — the
    /// view's test/diagnostic injection path (live hosts receive the
    /// real frame through [`BridgeHost::handle_frame_value`]).
    pub fn mark_closed(&mut self, machine: &str, pane_id: &str, reason: &str) {
        self.closed_panes
            .entry(machine.to_string())
            .or_default()
            .insert(pane_id.to_string(), reason.to_string());
    }

    /// Seed a pane's server-authoritative scroll position without a
    /// wire frame — the view's test injection path (live hosts receive
    /// `pane.scroll_changed` / snapshot seeds through
    /// [`BridgeHost::handle_frame_value`]). Queues `ScrollChanged` like
    /// a real event so already-mounted terminals pick it up.
    #[doc(hidden)]
    pub fn note_pane_scroll_for_test(
        &mut self,
        machine: &str,
        pane_id: &str,
        offset: i64,
        max: i64,
        viewport_rows: u32,
    ) {
        self.note_pane_scroll(machine, pane_id, offset, max, viewport_rows, true);
    }

    /// Bump `snapshot_seq` without a wire frame — the seq-gated
    /// consumers' test injection path (the secrets debounce reads it,
    /// #1823).
    #[doc(hidden)]
    pub fn bump_snapshot_seq_for_test(&mut self) {
        self.snapshot_seq += 1;
    }

    /// Inject one ServerFrame JSON value — the same entry `poll()`
    /// uses for session-emitted frames (issue #1635 isolated fixture:
    /// a compatible sender exercising `terminal_clipboard` /
    /// `terminal_bell` end-to-end without a live herdr).
    #[cfg(test)]
    pub(crate) fn inject_server_frame_for_test(&mut self, v: Value) {
        self.handle_frame_value(&v);
    }

    /// Apply one ServerFrame JSON value. Returns whether model state
    /// changed.
    pub(crate) fn handle_frame_value(&mut self, v: &Value) -> bool {
        let ty = v.get("type").and_then(Value::as_str).unwrap_or("");
        // Forensics frame counter + timestamp (issue #715) — O(1),
        // allocation-free on the hot path.
        if let Some(forensics) = &self.forensics {
            forensics.lock().unwrap().note_bridge_frame(ty);
        }
        let sender = v.get("machine").and_then(Value::as_str);
        // Unlike legacy snapshots, attach effects must name their endpoint.
        if matches!(ty, "terminal_clipboard" | "terminal_bell")
            && sender.is_none_or(|id| id.trim().is_empty())
        {
            return false;
        }
        let machine = sender.unwrap_or(LOCAL_MACHINE).to_string();
        match ty {
            "ready" | "snapshot" => {
                // Issue #1637: a `ready` frame starts a new session
                // epoch — pending focus intents from the previous
                // connection are dropped and the fresh snapshot is
                // authoritative again (no stale intent may outlive
                // the session it was issued against).
                let message_changed = if ty == "ready" {
                    let mut st = self.focus.borrow_mut();
                    st.intents.remove(&machine);
                    st.raw.remove(&machine);
                    self.interrupt_message(&machine, None)
                } else {
                    false
                };
                if let Some(forensics) = &self.forensics {
                    forensics.lock().unwrap().note_snapshot_push(&machine);
                }
                // Issue #609: the first `ready` frame means the local
                // session's initial `session.snapshot` landed — the
                // spawn→bridge-ready leg of the startup contract.
                if ty == "ready" && !self.ready_marked {
                    self.ready_marked = true;
                    startup::mark("bridge.ready");
                }
                let Some(snap_v) = v.get("snapshot") else {
                    return message_changed;
                };
                // A reachability probe (#212) or summary session (#585)
                // has workspace data but no live terminal stream.
                // Full-detail frames clear the mark.
                if v.get("detail").and_then(Value::as_str) == Some("summary")
                    || v.get("probe").and_then(Value::as_bool) == Some(true)
                {
                    self.summary_machines.insert(machine.clone());
                } else {
                    // A `ready` frame means a (re)started session — the
                    // TS `connected` flip that re-runs PaneTerminal's
                    // subscribe effect. A summary→full upgrade revives
                    // `machine_idle` closes the same way (issue #644).
                    let detail_upgrade = self.summary_machines.remove(&machine);
                    if ty == "ready" || detail_upgrade {
                        self.closed_panes.remove(&machine);
                    }
                }
                match protocol_codec::parse_session_snapshot(snap_v) {
                    Ok(mut snap) => {
                        // Issue #1129: the Electron `send()` hook reports
                        // every local ready/snapshot as bridge-status
                        // `ok` with pane/workspace counts.
                        if machine == LOCAL_MACHINE {
                            let panes = snap.panes.as_ref().map_or(0, Vec::len);
                            let workspaces = snap.workspaces.as_ref().map_or(0, Vec::len);
                            self.status
                                .note_ok(format!("{panes} panes, {workspaces} workspaces"));
                        }
                        self.seed_pane_scroll(&machine, &snap);
                        // Issue #1637 local-intent merge: while a focus
                        // intent is pending, the *remote* snapshot is
                        // stashed and the intent overlaid on top — a
                        // late/stale snapshot re-applies the overlay
                        // instead of clobbering newer local intent. A
                        // snapshot that already reports the intent's
                        // ids acks ONLY after herdr's `rpc_result` ok
                        // (`rpc_ok`): snapshot fetches race, so an
                        // id-matching report can be causally older than
                        // the mutation (issue #1637 audit). The intent
                        // then clears and remote truth is stored
                        // unmodified.
                        {
                            let mut st = self.focus.borrow_mut();
                            let FocusState { intents, raw, .. } = &mut *st;
                            let acked = intents.get(&machine).is_some_and(|e| {
                                e.rpc_ok && focus_matches(&snap, &e.intent)
                            });
                            if acked {
                                intents.remove(&machine);
                                raw.remove(&machine);
                            } else if let Some(entry) = intents.get_mut(&machine) {
                                raw.insert(machine.clone(), snap.clone());
                                apply_focus_intent(&mut snap, &entry.intent);
                                entry.applied = true;
                            }
                        }
                        self.snapshots.insert(machine.clone(), snap);
                        self.snapshot_seq += 1;
                    }
                    Err(e) => {
                        if machine == LOCAL_MACHINE {
                            self.status.note_err(e.as_str());
                        }
                        self.machine_errors.insert(machine.clone(), e);
                        return true;
                    }
                }
                if ty == "ready" {
                    if let Some(caps) = v.get("capabilities").and_then(Value::as_array) {
                        self.capabilities.insert(
                            machine.clone(),
                            caps.iter()
                                .filter_map(|c| c.as_str().map(str::to_string))
                                .collect(),
                        );
                    }
                }
                true
            }
            "machines" => {
                if let Some(list) = v.get("machines").and_then(Value::as_array) {
                    let parsed: Vec<MachineInfo> = list
                        .iter()
                        .filter_map(|m| serde_json::from_value(m.clone()).ok())
                        .collect();
                    let merged = merge_machines(&parsed);
                    // A machine that was online and is now absent or
                    // non-online in this frame counts as an unavailable
                    // transition even if a later frame in the same poll
                    // restores it (issue #1807).
                    let flapped: Vec<String> = self
                        .machines
                        .iter()
                        .filter_map(|old| {
                            let id = old.id.clone()?;
                            (old.status.as_deref() == Some("online")
                                && !merged.iter().any(|m| {
                                    m.id.as_deref() == Some(id.as_str())
                                        && m.status.as_deref() == Some("online")
                                }))
                            .then_some(id)
                        })
                        .collect();
                    for id in flapped {
                        self.note_machine_unavailable(&id);
                    }
                    self.machines = merged;
                    let pending_machines: Vec<String> = self
                        .pending_workspace_create
                        .borrow()
                        .keys()
                        .cloned()
                        .chain(
                            self.pending_tab_create
                                .borrow()
                                .values()
                                .map(|request| request.machine.clone()),
                        )
                        .collect();
                    let mut removed: Vec<String> = pending_machines
                        .into_iter()
                        .filter(|id| {
                            !self.machines.iter().any(|info| info.id.as_deref() == Some(id.as_str()))
                        })
                        .collect();
                    removed.sort();
                    removed.dedup();
                    for machine in removed {
                        self.interrupt_workspace_create(&machine, "The machine is no longer available.");
                        self.interrupt_tab_creates(&machine, "The machine is no longer available. Check the tab list before retrying.");
                    }
                    if let Some(message) = self.message.borrow_mut().as_mut() {
                        if !self.message_machine_online(&message.machine) {
                            message.interrupt();
                        }
                    }
                    return true;
                }
                false
            }
            "machine_status" => {
                if let Ok(info) = serde_json::from_value::<MachineInfo>(
                    v.get("machine").cloned().unwrap_or(Value::Null),
                ) {
                    if let Some(id) = info.id.clone() {
                        // Offline→online is the link-recovery signal —
                        // the same revival the TS subscribe effect gets
                        // from the `connected` prop flipping (issue #644).
                        // Steady-state `online` pushes (detail changes,
                        // refresh) must NOT clear: an `attached client`
                        // close would resubscribe-loop otherwise.
                        let was_online = self
                            .machines
                            .iter()
                            .find(|m| m.id.as_deref() == Some(id.as_str()))
                            .and_then(|m| m.status.as_deref())
                            == Some("online");
                        let now_online = info.status.as_deref() == Some("online");
                        if !matches!(info.status.as_deref(), Some("online" | "connecting" | "reconnecting")) {
                            self.interrupt_workspace_create(&id, "The machine is not connected. Check the workspace list before retrying.");
                            self.interrupt_tab_creates(&id, "The machine is not connected. Check the tab list before retrying.");
                        }
                        upsert_machine(&mut self.machines, info, &id);
                        if was_online && !now_online {
                            self.note_machine_unavailable(&id);
                        }
                        if !now_online {
                            self.interrupt_message(&id, None);
                        }
                        if now_online && !was_online {
                            self.closed_panes.remove(&id);
                        }
                        return true;
                    }
                }
                false
            }
            "rpc_result" => {
                // Queue every result for view-side consumers (the
                // worktree branch index correlates on `id`, issue
                // #657; the plugin panel on `plg-` ids, issue #668);
                // failed ones also surface as machine errors — except
                // plugin-scoped requests, whose failures are surface
                // data for the plugin panel, not machine health.
                let id = v
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                // Forensics: any rpc_result arrival + settle the
                // pending ledger entry for this id (issue #715).
                if let Some(forensics) = &self.forensics {
                    let mut f = forensics.lock().unwrap();
                    f.note_rpc_result();
                    f.note_rpc_settled(&id);
                }
                if id.starts_with(PANE_MESSAGE_RPC_PREFIX) {
                    return self.handle_message_result(&id, sender, v);
                }
                if id.starts_with(WORKSPACE_CREATE_RPC_PREFIX) {
                    return sender.is_some_and(|machine| self.handle_workspace_create_result(&id, machine, v));
                }
                if id.starts_with(TAB_CREATE_RPC_PREFIX) {
                    return sender.is_some_and(|machine| self.handle_tab_create_result(&id, machine, v));
                }
                self.rpc_results.push_back(RpcResultFrame {
                    id: id.clone(),
                    machine: machine.clone(),
                    ok: v.get("ok").and_then(Value::as_bool).unwrap_or(false),
                    result: v.get("result").cloned(),
                    error: v.get("error").cloned(),
                });
                // Issue #1637: a failed focus RPC expires its intent —
                // the overlay reverts to remote truth on the next
                // reconcile and the shell surfaces the error as a
                // toast. Exempt from `machine_errors`: a routine
                // "target already gone" focus miss is surface data,
                // not machine ill-health (same class as `lnk-`/`wt-`).
                let mut focus_changed = false;
                match v.get("ok").and_then(Value::as_bool) {
                    Some(false) => {
                        if let Some(gen) = id
                            .strip_prefix(FOCUS_RPC_PREFIX)
                            .and_then(|s| s.parse::<u64>().ok())
                        {
                            let mut st = self.focus.borrow_mut();
                            if st
                                .intents
                                .get(&machine)
                                .is_some_and(|e| e.intent.generation == gen)
                            {
                                if let Some(entry) = st.intents.get_mut(&machine) {
                                    entry.intent.deadline = Instant::now();
                                }
                                let msg = v
                                    .pointer("/error/message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("focus request failed")
                                    .to_string();
                                self.focus_errors.push_back((machine.clone(), msg));
                                // Toast queued + deadline marked — worth
                                // a repaint this pass, not next tick.
                                focus_changed = true;
                            }
                        }
                    }
                    Some(true) => {
                        // rpc ok is the causal half of the ack contract
                        // (issue #1637 audit): herdr processed the
                        // mutation, so the freshest *remote* report —
                        // the stash while overlaid, the live snapshot
                        // before first apply — matching the intent's ids
                        // is a valid ack even if no new snapshot has
                        // arrived yet (dedup can suppress an identical
                        // refetch). A not-yet-matching report keeps the
                        // intent pending for the next snapshot.
                        if let Some(gen) = id
                            .strip_prefix(FOCUS_RPC_PREFIX)
                            .and_then(|s| s.parse::<u64>().ok())
                        {
                            let mut st = self.focus.borrow_mut();
                            let FocusState { intents, raw, .. } = &mut *st;
                            if let Some(entry) = intents.get_mut(&machine) {
                                if entry.intent.generation == gen {
                                    entry.rpc_ok = true;
                                    let remote = match raw.get(&machine) {
                                        Some(r) => Some(r),
                                        None if !entry.applied => {
                                            self.snapshots.get(&machine)
                                        }
                                        None => None,
                                    };
                                    if remote.is_some_and(|r| {
                                        focus_matches(r, &entry.intent)
                                    }) {
                                        intents.remove(&machine);
                                        if let Some(truth) = raw.remove(&machine) {
                                            self.snapshots
                                                .insert(machine.clone(), truth);
                                            focus_changed = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
                // Pane-link requests (`lnk-`, issue #751) are exempt for
                // the same reason: a resolve/activate miss on a
                // link-less pane or an older herdr is the designed inert
                // fallback (the TS `.catch(() => {})`), not machine
                // ill-health.
                // Workspace badge requests (`wsg-`) are exempt the same
                // way: a `rebuildup.git status` miss on a non-git cwd is
                // the designed silent fallback, not machine ill-health.
                if v.get("ok").and_then(Value::as_bool) == Some(false)
                    && !id.starts_with(PLUGIN_ID_PREFIX)
                    // A saved-machine probe failure belongs to the
                    // Machines panel, not the host's canvas health.
                    && !id.starts_with("surf-machines-")
                    // Usage section and quota failures are panel state,
                    // not connectivity failures on the target machine.
                    && !id.starts_with("surf-usage-")
                    && !id.starts_with(LINK_ID_PREFIX)
                    && !id.starts_with(WT_ID_PREFIX)
                    && !id.starts_with(crate::workspace_git::WSG_ID_PREFIX)
                    && !id.starts_with(FOCUS_RPC_PREFIX)
                {
                    let msg = v
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("rpc failed")
                        .to_string();
                    // Issue #1129: the Electron `send()` hook flips
                    // bridge-status to `ok:false` on local
                    // boot/bridge-health failures only.
                    if machine == LOCAL_MACHINE && (id == "boot" || id == "bridge-health") {
                        self.status.note_err(msg.clone());
                    }
                    self.machine_errors.insert(machine, msg);
                    return true;
                }
                focus_changed
            }
            "terminal_closed" => {
                let pane = v.get("paneId").and_then(Value::as_str);
                if let Some(pane) = pane {
                    self.interrupt_message(&machine, Some(pane));
                    let reason = v
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("closed")
                        .to_string();
                    self.closed_panes
                        .entry(machine.clone())
                        .or_default()
                        .insert(pane.to_string(), reason.clone());
                    self.queue_terminal_inbound(TerminalInbound::Closed {
                        machine: machine.clone(),
                        pane_id: pane.to_string(),
                        reason,
                    });
                    return true;
                }
                false
            }
            "terminal_link_stage" => {
                let (Some(pane), Some(stage)) = (
                    v.get("paneId").and_then(Value::as_str),
                    v.get("stage").and_then(Value::as_str),
                ) else {
                    return false;
                };
                self.queue_terminal_inbound(TerminalInbound::LinkStage {
                    machine: machine.clone(),
                    pane_id: pane.to_string(),
                    stage: stage.to_string(),
                });
                false
            }
            "terminal_data" => {
                let (Some(pane), Some(data)) = (
                    v.get("paneId").and_then(Value::as_str),
                    v.get("data").and_then(Value::as_str),
                ) else {
                    return false;
                };
                // Malformed base64 is dropped, never partially applied —
                // the same rule `terminal_input` decode applies
                // client-side (client_session.rs).
                let Some(bytes) = herdr_bridge::base64_decode(data) else {
                    return false;
                };
                self.queue_terminal_inbound(TerminalInbound::Data {
                    machine: machine.clone(),
                    pane_id: pane.to_string(),
                    bytes,
                });
                // Terminal bytes are model-irrelevant for the shell
                // chrome: `poll_bridge` repaints via the non-empty
                // inbound drain, so returning `true` here would rebuild
                // the whole `ShellModel` on every attach frame (issue
                // #688 — the per-poll full-model rebuild under terminal
                // IO was pure waste).
                false
            }
            "terminal_mouse_capture" => {
                let (Some(pane), Some(enabled)) = (
                    v.get("paneId").and_then(Value::as_str),
                    v.get("enabled").and_then(Value::as_bool),
                ) else {
                    return false;
                };
                self.queue_terminal_inbound(TerminalInbound::MouseCapture {
                    machine: machine.clone(),
                    pane_id: pane.to_string(),
                    enabled,
                });
                // Surface-only state — repaint rides the inbound drain
                // (issue #688), no model rebuild.
                false
            }
            "terminal_clipboard" => {
                let (Some(pane), Some(data)) = (
                    v.get("paneId").and_then(Value::as_str),
                    v.get("data").and_then(Value::as_str),
                ) else {
                    return false;
                };
                // Malformed base64 is dropped, never partially applied —
                // same rule `terminal_data` applies.
                let Some(bytes) = herdr_bridge::base64_decode(data) else {
                    return false;
                };
                self.queue_terminal_inbound(TerminalInbound::Clipboard {
                    machine: machine.clone(),
                    pane_id: pane.to_string(),
                    data: bytes,
                });
                // Surface-only state — repaint rides the inbound drain
                // (issue #688), no model rebuild.
                false
            }
            "terminal_bell" => {
                let (Some(pane), Some(count)) = (
                    v.get("paneId").and_then(Value::as_str),
                    v.get("count").and_then(Value::as_u64),
                ) else {
                    return false;
                };
                self.queue_terminal_inbound(TerminalInbound::Bell {
                    machine: machine.clone(),
                    pane_id: pane.to_string(),
                    count,
                });
                // Surface-only state — repaint rides the inbound drain
                // (issue #688), no model rebuild.
                false
            }
            "terminal_keyboard_protocol" => {
                let (Some(pane), Some(flags), Some(level)) = (
                    v.get("paneId").and_then(Value::as_str),
                    v.get("flags").and_then(Value::as_u64),
                    v.get("modifyOtherKeysLevel").and_then(Value::as_u64),
                ) else {
                    return false;
                };
                self.queue_terminal_inbound(TerminalInbound::KeyboardProtocol {
                    machine: machine.clone(),
                    pane_id: pane.to_string(),
                    flags: flags as u16,
                    modify_other_keys_level: level as u8,
                });
                // Surface-only state — repaint rides the inbound drain
                // (issue #688), no model rebuild.
                false
            }
            "event" => self.handle_event_frame(v, &machine),
            // Anything else (rpc_result handled above, machine frames,
            // plugin results): no terminal-surface state.
            _ => false,
        }
    }

    /// `pane.scroll_changed` herdr events (issue #436): keep the
    /// server-authoritative scroll position fresh per pane and queue a
    /// `ScrollChanged` for the mounted surfaces to re-project against.
    /// Other event types are ignored — structure changes already arrive
    /// as snapshot refetches.
    fn handle_event_frame(&mut self, v: &Value, machine: &str) -> bool {
        // Wire shape (client_session.rs on_event):
        //   {"type":"event","machine":…,"event":{"event":"pane.scroll_changed",
        //     "data":{"pane_id":…,"scroll":{…}}}}
        let Some(inner) = v.get("event") else {
            return false;
        };
        if inner.get("event").and_then(Value::as_str) != Some("pane.scroll_changed") {
            return false;
        }
        let data = inner.get("data").cloned().unwrap_or(Value::Null);
        let pane_id = data.get("pane_id").and_then(Value::as_str);
        let scroll = data.get("scroll").cloned().unwrap_or(Value::Null);
        let (Some(pane_id), true) = (pane_id, scroll.is_object()) else {
            return false;
        };
        // Missing fields keep the previous position — the TS host's
        // `?? scrollInfo.current` merge (PaneTerminal.tsx).
        let stored = self
            .pane_scroll
            .get(&(machine.to_string(), pane_id.to_string()))
            .copied()
            .unwrap_or((0, 0));
        let num = |key: &str| -> Option<i64> {
            scroll
                .get(key)
                .and_then(Value::as_i64)
                .or_else(|| {
                    scroll
                        .get(key)
                        .and_then(Value::as_u64)
                        .map(|n| n as i64)
                })
        };
        let offset = num("offset_from_bottom").unwrap_or(stored.0);
        let max = num("max_offset_from_bottom").unwrap_or(stored.1);
        let viewport_rows = scroll
            .get("viewport_rows")
            .and_then(Value::as_u64)
            .map(|n| n as u32)
            .unwrap_or(0);
        self.note_pane_scroll(machine, pane_id, offset, max, viewport_rows, true);
        // Scroll reports move the surface viewport only — the shell
        // model carries no scroll state, so this must not trigger a
        // `rebuild_model` per wheel tick (issue #688).
        false
    }

    /// Record a pane's server-authoritative scroll position and queue a
    /// `ScrollChanged` for mounted surfaces. `force` preserves the
    /// event path's always-queue semantics; snapshot seeds and
    /// `pane.scroll` replies pass `false` so routine pushes do not
    /// repaint every mounted terminal (issue #736: a terminal mounted
    /// before the first full snapshot kept `ScrollInfo{0,0}` forever —
    /// `observe_scroll_target` needs `max > 0`, so observe-mode wheel
    /// gestures computed no target and the viewport never moved).
    fn note_pane_scroll(
        &mut self,
        machine: &str,
        pane_id: &str,
        offset: i64,
        max: i64,
        viewport_rows: u32,
        force: bool,
    ) {
        let key = (machine.to_string(), pane_id.to_string());
        let stored = self.pane_scroll.get(&key).copied().unwrap_or((0, 0));
        self.pane_scroll.insert(key, (offset, max));
        if !force && stored == (offset, max) {
            return;
        }
        self.queue_terminal_inbound(TerminalInbound::ScrollChanged {
            machine: machine.to_string(),
            pane_id: pane_id.to_string(),
            offset,
            max,
            viewport_rows,
        });
    }

    /// Seed `pane_scroll` from a full snapshot's `panes[].scroll` — the
    /// TS `session.snapshot` seed in `PaneTerminal` (issue #433/#436).
    /// Summary snapshots strip `scroll`, so nothing is seeded for them.
    /// A changed seed also reaches already-mounted terminals through
    /// `ScrollChanged` — the mount path only reads `pane_scroll` once,
    /// at construction (issue #736).
    fn seed_pane_scroll(&mut self, machine: &str, snap: &SessionSnapshot) {
        for pane in snap.panes.as_deref().unwrap_or(&[]) {
            let (Some(pane_id), Some(scroll)) = (&pane.pane_id, &pane.scroll) else {
                continue;
            };
            let offset = scroll
                .offset_from_bottom
                .as_ref()
                .and_then(|n| n.as_i64().or_else(|| n.as_u64().map(|u| u as i64)))
                .unwrap_or(0);
            // `max_offset_from_bottom` rides the codec's flatten `extra`
            // map (PaneScrollInfo only types the two known fields).
            let max = scroll
                .extra
                .get("max_offset_from_bottom")
                .and_then(|n| n.as_i64().or_else(|| n.as_u64().map(|u| u as i64)))
                .unwrap_or(0);
            let viewport_rows = scroll
                .viewport_rows
                .as_ref()
                .and_then(|n| n.as_i64().or_else(|| n.as_u64().map(|u| u as i64)))
                .unwrap_or(0)
                .max(0) as u32;
            self.note_pane_scroll(machine, pane_id, offset, max, viewport_rows, false);
        }
    }
}

impl Drop for BridgeHost {
    fn drop(&mut self) {
        self.hub.close();
    }
}

/// Run `SessionHub::start` — the initial registry `refresh()` plus the
/// 60 s refresh timer — on a worker thread (issue #609). The refresh
/// reads endpoints.json + per-machine ssh-metadata and spawns
/// probe/connect workers; that IO must not sit between process spawn
/// and the first frame. Extracted so tests can assert the deferred
/// start still delivers the initial `machines` frame.
fn start_hub_deferred(hub: Arc<SessionHub>) {
    std::thread::spawn(move || {
        startup::mark("bridge.hubStart");
        hub.start();
        startup::mark("bridge.hubStartDone");
    });
}

/// Monotonic-ish id source for client frames (the codec only requires
/// a string id; rpc_result correlation is not yet surfaced in the UI).
fn uuidish() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

/// Default local machine entry — synthesized so the sidebar always has
/// a group even before the first `machines` frame arrives.
fn local_machine_info() -> MachineInfo {
    serde_json::from_value(json!({
        "id": LOCAL_MACHINE,
        "label": "Local",
        "kind": "local",
        "enabled": true,
        "status": "connecting",
    }))
    .expect("static machine info")
}

/// Merge a `machines` frame into the registry, always keeping `local`
/// present (the hub's local session is not part of the remote registry
/// list in the TS bridge either — machine-manager adds it).
fn merge_machines(parsed: &[MachineInfo]) -> Vec<MachineInfo> {
    let mut out: Vec<MachineInfo> = parsed.to_vec();
    if !out.iter().any(|m| m.id.as_deref() == Some(LOCAL_MACHINE)) {
        out.insert(0, local_machine_info());
    }
    out
}

/// Insert or replace a machine by id, preserving order.
fn upsert_machine(list: &mut Vec<MachineInfo>, info: MachineInfo, id: &str) {
    if let Some(slot) = list.iter_mut().find(|m| m.id.as_deref() == Some(id)) {
        *slot = info;
    } else {
        list.push(info);
    }
}

#[cfg(test)]
mod tests {
    //! `terminal_closed` revival triggers (issue #644): the closed mark
    //! clears on the same events the TS `PaneTerminal` resubscribes on —
    //! `ready` (connected flip), summary→full detail upgrade
    //! (`machine_idle`), and an offline→online status transition — but
    //! never on steady-state traffic, which would resubscribe-loop an
    //! `attached client` refusal.

    use super::*;
    use std::sync::mpsc::channel;

    /// `bridge.ready` startup marks land in a process-global ring —
    /// serialize the tests that emit `ready` frames so counts stay
    /// deterministic under parallel test threads (issue #609).
    static READY_MARKS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn host() -> BridgeHost {
        BridgeHost::for_test()
    }

    #[test]
    fn workspace_create_times_out_without_retrying_or_navigating_elsewhere() {
        let mut bridge = BridgeHost::with_fixture_hub(SessionHubOptions {
            list_machines: Some(Arc::new(Vec::new)),
            run_herdr: Some(Arc::new(|_, _| panic!("fixture cannot modify the registry"))),
            ..Default::default()
        });
        let frames = bridge.record_client_frames();
        let mut router = Router::new_default();
        assert!(bridge.create_workspace("remote", &mut router));
        assert!(!bridge.create_workspace("remote", &mut router));
        let scoped_hash = router.current_hash().to_string();
        let deadline = bridge.pending_workspace_create.borrow()["remote"].deadline;
        assert!(bridge.advance_workspace_creates(deadline));
        assert_eq!(bridge.settle_workspace_creates(&mut router).len(), 1);
        assert_eq!(router.current_hash(), scoped_hash);
        assert!(!router.workspace_create_pending());
        assert!(!bridge.has_pending_workspace_create("remote"));
        assert_eq!(frames.borrow().len(), 1);
        assert!(matches!(&frames.borrow()[0], ClientFrame::MachineConnect { machine, .. } if machine == "remote"));
        assert!(bridge.create_workspace("remote", &mut router));
        assert!(router.workspace_create_pending());
        assert_eq!(frames.borrow().len(), 2);
    }

    fn snapshot_frame(detail: Option<&str>) -> Value {
        let mut frame = json!({
            "type": "snapshot",
            "snapshot": {
                "version": "22", "protocol": 22,
                "focused_workspace_id": "w1", "focused_tab_id": "w1:t1",
                "focused_pane_id": "w1:p1",
                "workspaces": [{
                    "workspace_id": "w1", "label": "ui-a", "number": 1,
                    "agent_status": "idle", "focused": true,
                    "pane_count": 1, "tab_count": 1, "active_tab_id": "w1:t1",
                    "worktree": null
                }],
                "tabs": [{
                    "tab_id": "w1:t1", "workspace_id": "w1", "label": "",
                    "number": 1, "agent_status": "idle", "focused": true,
                    "pane_count": 1
                }],
                "panes": [{
                    "pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
                    "agent_status": "idle", "focused": true, "revision": 1,
                    "terminal_id": "term-1"
                }],
                "agents": [],
                "layouts": []
            }
        });
        if let Some(d) = detail {
            frame["detail"] = json!(d);
        }
        frame
    }

    fn closed(host: &BridgeHost) -> bool {
        host.closed_panes
            .get(LOCAL_MACHINE)
            .is_some_and(|p| p.contains_key("w1:p1"))
    }

    #[test]
    fn terminal_closed_records_reason() {
        let mut h = host();
        assert!(h.handle_frame_value(&json!({
            "type": "terminal_closed", "machine": "local",
            "paneId": "w1:p1", "reason": "attached client"
        })));
        assert_eq!(
            h.closed_panes["local"]["w1:p1"],
            "attached client".to_string()
        );
        // The inbound queue carries the same close for the view.
        let inbound = h.drain_terminal_inbound();
        assert!(matches!(
            inbound.last(),
            Some(TerminalInbound::Closed { reason, .. }) if reason == "attached client"
        ));
    }

    #[test]
    fn steady_snapshot_does_not_clear_closed() {
        let mut h = host();
        h.handle_frame_value(&json!({
            "type": "terminal_closed", "machine": "local",
            "paneId": "w1:p1", "reason": "attached client"
        }));
        // Ordinary snapshot refetches must not revive — that would
        // resubscribe-loop an attach the server keeps refusing.
        h.handle_frame_value(&snapshot_frame(None));
        assert!(closed(&h));
    }

    #[test]
    fn ready_frame_clears_closed() {
        let _marks = READY_MARKS_LOCK.lock().unwrap();
        let mut h = host();
        h.handle_frame_value(&json!({
            "type": "terminal_closed", "machine": "local",
            "paneId": "w1:p1", "reason": "link failed"
        }));
        let mut ready = snapshot_frame(None);
        ready["type"] = json!("ready");
        h.handle_frame_value(&ready);
        assert!(!closed(&h));
    }

    #[test]
    fn detail_upgrade_clears_machine_idle_closes() {
        let mut h = host();
        // Summary downgrade closes every slot with `machine_idle`.
        h.handle_frame_value(&snapshot_frame(Some("summary")));
        h.handle_frame_value(&json!({
            "type": "terminal_closed", "machine": "local",
            "paneId": "w1:p1", "reason": "machine_idle"
        }));
        assert!(closed(&h));
        // Re-selecting the machine delivers a full-detail snapshot —
        // the upgrade revives the closed panes.
        h.handle_frame_value(&snapshot_frame(None));
        assert!(!closed(&h));
    }

    #[test]
    fn reachability_probe_does_not_supply_a_live_canvas() {
        let mut h = host();
        let mut probe = snapshot_frame(None);
        probe["machine"] = json!("lab");
        probe["probe"] = json!(true);
        assert!(h.handle_frame_value(&probe));
        assert!(h.snapshots.contains_key("lab"));
        assert!(h.is_summary("lab"));

        let mut live = snapshot_frame(None);
        live["machine"] = json!("lab");
        assert!(h.handle_frame_value(&live));
        assert!(!h.is_summary("lab"));
    }

    #[test]
    fn online_transition_clears_but_steady_online_does_not() {
        let mut h = host();
        h.handle_frame_value(&json!({
            "type": "machine_status", "machine": {"id": "local", "status": "offline"}
        }));
        h.handle_frame_value(&json!({
            "type": "terminal_closed", "machine": "local",
            "paneId": "w1:p1", "reason": "link failed"
        }));
        // offline → online: link recovered, revive.
        h.handle_frame_value(&json!({
            "type": "machine_status", "machine": {"id": "local", "status": "online"}
        }));
        assert!(!closed(&h));
        // A second online push (detail change, refresh) must NOT clear.
        h.handle_frame_value(&json!({
            "type": "terminal_closed", "machine": "local",
            "paneId": "w1:p1", "reason": "attached client"
        }));
        h.handle_frame_value(&json!({
            "type": "machine_status", "machine": {"id": "local", "status": "online"}
        }));
        assert!(closed(&h));
    }

    /// Issue #688: terminal-direction frames are surface-only — they
    /// must NOT report model-changed (that flag drives `rebuild_model`
    /// on every poll; under attach-stream traffic that was a full
    /// `ShellModel` rebuild per 50 ms tick). The repaint rides the
    /// inbound queue `poll_bridge` drains.
    #[test]
    fn terminal_frames_are_not_model_changes() {
        let mut h = host();
        assert!(!h.handle_frame_value(&json!({
            "type": "terminal_data", "machine": "local",
            "paneId": "w1:p1", "data": herdr_bridge::base64_encode(b"x")
        })));
        assert!(!h.handle_frame_value(&json!({
            "type": "terminal_mouse_capture", "machine": "local",
            "paneId": "w1:p1", "enabled": true
        })));
        assert!(!h.handle_frame_value(&json!({
            "type": "terminal_keyboard_protocol", "machine": "local",
            "paneId": "w1:p1", "flags": 15, "modifyOtherKeysLevel": 2
        })));
        assert!(!h.handle_frame_value(&json!({
            "type": "terminal_clipboard", "machine": "local",
            "paneId": "w1:p1", "data": "dGVzdA=="
        })));
        assert!(!h.handle_frame_value(&json!({
            "type": "terminal_bell", "machine": "local",
            "paneId": "w1:p1", "count": 3
        })));
        assert!(!h.handle_frame_value(&json!({
            "type": "event", "machine": "local",
            "event": {"event": "pane.scroll_changed",
                "data": {"pane_id": "w1:p1",
                    "scroll": {"offset_from_bottom": 3, "max_offset_from_bottom": 9,
                        "viewport_rows": 24}}}
        })));
        // …but the frames still reached the inbound queue the view
        // drains for repaint + surface routing.
        assert_eq!(h.terminal_inbound.len(), 6);
        // Model-relevant frames still report changed.
        assert!(h.handle_frame_value(&snapshot_frame(None)));
    }

    /// Issue #736: a full snapshot's `panes[].scroll` seed must reach
    /// already-mounted terminals — the mount path reads `pane_scroll`
    /// once at construction, so a terminal mounted before the first
    /// full snapshot (the summary→full upgrade every subscribe
    /// triggers) kept `ScrollInfo{0,0}` and observe-mode wheel gestures
    /// computed no `pane.scroll` target. The seed queues `ScrollChanged`
    /// on change only: routine snapshot pushes must not repaint.
    #[test]
    fn snapshot_scroll_seed_reaches_mounted_terminals_once() {
        let mut h = host();
        let mut snap = snapshot_frame(None);
        snap["snapshot"]["panes"][0]["scroll"] = json!({
            "offset_from_bottom": 0,
            "max_offset_from_bottom": 800,
            "viewport_rows": 24
        });
        h.handle_frame_value(&snap);
        let inbound = h.drain_terminal_inbound();
        assert!(inbound.iter().any(|f| matches!(
            f,
            TerminalInbound::ScrollChanged { offset: 0, max: 800, viewport_rows: 24, .. }
        )));
        assert_eq!(h.pane_scroll("local", "w1:p1"), Some((0, 800)));

        // Identical seed on the next snapshot push: recorded, not re-queued.
        h.handle_frame_value(&snap);
        assert!(h
            .drain_terminal_inbound()
            .iter()
            .all(|f| !matches!(f, TerminalInbound::ScrollChanged { .. })));

        // A moved seed queues again.
        snap["snapshot"]["panes"][0]["scroll"]["offset_from_bottom"] = json!(12);
        h.handle_frame_value(&snap);
        assert!(h.drain_terminal_inbound().iter().any(|f| matches!(
            f,
            TerminalInbound::ScrollChanged { offset: 12, max: 800, .. }
        )));
    }

    #[test]
    fn clear_closed_removes_single_pane() {
        let mut h = host();
        h.mark_closed("local", "w1:p1", "attached client");
        h.mark_closed("local", "w1:p2", "pane exited");
        h.clear_closed("local", "w1:p1");
        let panes = &h.closed_panes["local"];
        assert!(!panes.contains_key("w1:p1"));
        assert!(panes.contains_key("w1:p2"));
        h.clear_closed("local", "w1:p2");
        assert!(!h.closed_panes.contains_key("local"));
    }

    /// Issue #609: the deferred hub start must not block its caller —
    /// `start_hub_deferred` returns immediately while the worker's
    /// initial `refresh()` still pushes the `machines` frame. No
    /// connect factory and no probe are configured, so nothing here
    /// touches a live herdr session (registry file reads only).
    #[test]
    fn hub_start_deferred_still_delivers_machines_frame() {
        use std::time::{Duration, Instant};

        let (tx, rx) = channel::<Value>();
        let send: Arc<dyn Fn(Value) + Send + Sync> =
            Arc::new(move |v| {
                let _ = tx.send(v);
            });
        let hub = Arc::new(SessionHub::new(send, None));
        start_hub_deferred(hub);

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(v) if v.get("type").and_then(Value::as_str) == Some("machines") => break,
                Ok(_) => {}
                Err(_) => {
                    assert!(Instant::now() < deadline, "no machines frame within 10s");
                }
            }
        }
    }

    /// Issue #609: the `bridge.ready` startup mark fires exactly once,
    /// on the first `ready` frame — later `ready`/`snapshot` traffic
    /// and non-ready frames never re-mark.
    #[test]
    fn ready_mark_fires_once() {
        let _marks = READY_MARKS_LOCK.lock().unwrap();
        crate::startup::take_marks();
        let mut h = host();
        h.handle_frame_value(&json!({
            "type": "ready",
            "snapshot": {"version": "22", "protocol": 22,
                "workspaces": [], "tabs": [], "panes": []}
        }));
        h.handle_frame_value(&json!({
            "type": "snapshot",
            "snapshot": {"version": "22", "protocol": 22,
                "workspaces": [], "tabs": [], "panes": []}
        }));
        h.handle_frame_value(&json!({
            "type": "ready",
            "snapshot": {"version": "22", "protocol": 22,
                "workspaces": [], "tabs": [], "panes": []}
        }));
        let ready_marks = crate::startup::take_marks()
            .into_iter()
            .filter(|(stage, _)| stage == "bridge.ready")
            .count();
        assert_eq!(ready_marks, 1);
    }

    /// Issue #1101: `terminal_clipboard`/`terminal_bell` decode into
    /// typed inbound frames — clipboard `data` is base64 like
    /// `terminal_data`; bell carries the PTY-read count.
    #[test]
    fn terminal_clipboard_and_bell_decode_to_inbound() {
        let mut h = host();
        h.handle_frame_value(&json!({
            "type": "terminal_clipboard", "machine": "local",
            "paneId": "w1:p1", "data": "aGVsbG8="
        }));
        h.handle_frame_value(&json!({
            "type": "terminal_bell", "machine": "local",
            "paneId": "w1:p1", "count": 3
        }));
        // Malformed base64 is dropped, never partially applied.
        h.handle_frame_value(&json!({
            "type": "terminal_clipboard", "machine": "local",
            "paneId": "w1:p1", "data": "!!!"
        }));
        let inbound = h.drain_terminal_inbound();
        assert_eq!(inbound.len(), 2);
        assert!(matches!(
            &inbound[0],
            TerminalInbound::Clipboard { pane_id, data, .. }
                if pane_id == "w1:p1" && data == b"hello"
        ));
        assert!(matches!(
            &inbound[1],
            TerminalInbound::Bell { pane_id, count, .. }
                if pane_id == "w1:p1" && *count == 3
        ));
    }

    /// Issue #713: the terminal inbound queue is bounded by bytes —
    /// overflow sheds the OLDEST frames (counted) and keeps the newest,
    /// so a stalled UI poll cannot grow memory without bound.
    #[test]
    fn terminal_inbound_sheds_oldest_on_byte_overflow() {
        let mut h = host();
        // 3 × 4 MiB `terminal_data` payloads exceed the 8 MiB ceiling.
        for i in 0..3u8 {
            h.queue_terminal_inbound(TerminalInbound::Data {
                machine: "local".into(),
                pane_id: format!("w1:p{i}"),
                bytes: vec![i; 4 * 1024 * 1024],
            });
        }
        let (dropped_ops, dropped_bytes) = h.terminal_inbound_dropped();
        assert_eq!(dropped_ops, 1, "the first frame must be shed");
        assert_eq!(dropped_bytes, 4 * 1024 * 1024);
        let inbound = h.drain_terminal_inbound();
        assert_eq!(inbound.len(), 2);
        assert!(
            matches!(&inbound[0], TerminalInbound::Data { pane_id, .. } if pane_id == "w1:p1"),
            "newest frames survive — shed is oldest-first"
        );
        assert!(
            matches!(&inbound[1], TerminalInbound::Data { pane_id, .. } if pane_id == "w1:p2")
        );
    }

    /// Issue #713: the element bound sheds oldest-first too — control
    /// frames are small, so the op ceiling binds before the byte one.
    #[test]
    fn terminal_inbound_sheds_oldest_on_ops_overflow() {
        let mut h = host();
        for i in 0..(TERMINAL_INBOUND_MAX_OPS + 10) {
            h.queue_terminal_inbound(TerminalInbound::MouseCapture {
                machine: "local".into(),
                pane_id: format!("w1:p{i}"),
                enabled: true,
            });
        }
        assert_eq!(h.terminal_inbound.len(), TERMINAL_INBOUND_MAX_OPS);
        assert_eq!(h.terminal_inbound_dropped().0, 10);
        let inbound = h.drain_terminal_inbound();
        assert_eq!(inbound.len(), TERMINAL_INBOUND_MAX_OPS);
        assert!(
            matches!(inbound.last(), Some(TerminalInbound::MouseCapture { pane_id, .. })
                if *pane_id == format!("w1:p{}", TERMINAL_INBOUND_MAX_OPS + 9)),
            "the newest frame is retained"
        );
    }

    /// Issue #713: a single frame larger than the byte ceiling can
    /// never be queued — it is shed and counted, not grown around.
    #[test]
    fn terminal_inbound_sheds_oversized_frame() {
        let mut h = host();
        h.queue_terminal_inbound(TerminalInbound::Data {
            machine: "local".into(),
            pane_id: "w1:p1".into(),
            bytes: vec![0; TERMINAL_INBOUND_MAX_BYTES + 1],
        });
        assert_eq!(h.terminal_inbound.len(), 0);
        assert_eq!(h.terminal_inbound_dropped().0, 1);
    }

    /// Issue #713: the server-frame channel is bounded — a producer
    /// that finds it full past the send timeout sheds the frame and
    /// counts it instead of growing the queue.
    #[test]
    fn bridge_frame_sheds_when_queue_stays_full() {
        let (tx, rx) = sync_channel::<Value>(1);
        let dropped = AtomicUsize::new(0);
        push_bridge_frame(
            &tx,
            &dropped,
            json!({"type": "terminal_data", "machine": "local"}),
            Duration::from_secs(60),
        );
        // Queue is now full; a zero-timeout send exercises the shed
        // path deterministically (no 10 s test wait).
        push_bridge_frame(
            &tx,
            &dropped,
            json!({"type": "terminal_closed", "machine": "local"}),
            Duration::ZERO,
        );
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        // The queued frame kept its order — nothing was reordered.
        assert_eq!(rx.try_recv().unwrap()["type"], "terminal_data");
        // A disconnected receiver sheds silently (host shutting down).
        drop(rx);
        push_bridge_frame(
            &tx,
            &dropped,
            json!({"type": "snapshot"}),
            Duration::ZERO,
        );
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
    }

    /* -------------------- focus intents (issue #1637) ------------------ */

    /// Two-tab/two-pane snapshot fixture for the focus-overlay tests —
    /// `focused_*` args seed the remote-reported focus.
    fn focus_frame(focused_ws: &str, focused_tab: &str, focused_pane: &str) -> Value {
        json!({
            "type": "snapshot",
            "snapshot": {
                "version": "22", "protocol": 22,
                "focused_workspace_id": focused_ws,
                "focused_tab_id": focused_tab,
                "focused_pane_id": focused_pane,
                "workspaces": [
                    { "workspace_id": "w1", "label": "a", "active_tab_id": "w1:t1",
                      "focused": focused_ws == "w1" },
                    { "workspace_id": "w2", "label": "b", "active_tab_id": "w2:t1",
                      "focused": focused_ws == "w2" }
                ],
                "tabs": [
                    { "tab_id": "w1:t1", "workspace_id": "w1", "focused": focused_tab == "w1:t1" },
                    { "tab_id": "w1:t2", "workspace_id": "w1", "focused": focused_tab == "w1:t2" },
                    { "tab_id": "w2:t1", "workspace_id": "w2", "focused": focused_tab == "w2:t1" }
                ],
                "panes": [
                    { "pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
                      "focused": focused_pane == "w1:p1" },
                    { "pane_id": "w1:p2", "tab_id": "w1:t2", "workspace_id": "w1",
                      "focused": focused_pane == "w1:p2" },
                    { "pane_id": "w2:p1", "tab_id": "w2:t1", "workspace_id": "w2",
                      "focused": focused_pane == "w2:p1" }
                ],
                "layouts": [
                    { "workspace_id": "w1", "tab_id": "w1:t1", "focused_pane_id": "w1:p1" },
                    { "workspace_id": "w1", "tab_id": "w1:t2", "focused_pane_id": "w1:p2" },
                    { "workspace_id": "w2", "tab_id": "w2:t1", "focused_pane_id": "w2:p1" }
                ],
                "agents": []
            }
        })
    }

    #[test]
    fn focus_intent_overlays_until_remote_ack() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1")
        );

        // Local intent applies on the next poll — no RPC/snapshot
        // round-trip gates the display.
        h.focus_tab("local", "w1:t2");
        h.poll();
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );

        // A late/stale snapshot still reporting t1 must NOT clobber
        // the newer local intent — the overlay re-applies.
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );

        // The confirming snapshot acks once herdr's rpc_result ok has
        // arrived (the causal gate — issue #1637 audit): intent +
        // stash clear and the remote truth is stored unmodified.
        let gen = h.focus.borrow().intents["local"].intent.generation;
        h.handle_frame_value(&json!({
            "type": "rpc_result",
            "id": format!("{FOCUS_RPC_PREFIX}{gen}"),
            "machine": "local",
            "ok": true,
            "result": {}
        }));
        h.handle_frame_value(&focus_frame("w1", "w1:t2", "w1:p2"));
        assert!(h.focus.borrow().intents.is_empty());
        assert!(h.focus.borrow().raw.is_empty());
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );
    }

    #[test]
    fn focus_intent_ttl_restores_remote_snapshot() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_pane("local", "w1:p2");
        h.poll();
        // p2 lives in t2 — the pane intent resolves the whole chain.
        assert_eq!(
            h.snapshots["local"].focused_pane_id.as_deref(),
            Some("w1:p2")
        );
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );

        // Force expiry — the stashed remote snapshot returns verbatim.
        {
            let mut st = h.focus.borrow_mut();
            st.intents
                .get_mut("local")
                .unwrap()
                .intent
                .deadline = Instant::now();
        }
        h.poll();
        assert!(h.focus.borrow().intents.is_empty());
        assert!(h.focus.borrow().raw.is_empty());
        assert_eq!(
            h.snapshots["local"].focused_pane_id.as_deref(),
            Some("w1:p1")
        );
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1")
        );
    }

    #[test]
    fn focus_rpc_failure_expires_intent_and_reports() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        h.poll();
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );
        let gen = h.focus.borrow().intents["local"].intent.generation;

        h.handle_frame_value(&json!({
            "type": "rpc_result",
            "id": format!("{FOCUS_RPC_PREFIX}{gen}"),
            "machine": "local",
            "ok": false,
            "error": { "code": "not_found", "message": "tab not found" }
        }));
        h.poll();
        // Overlay reverted to remote truth; the failure is queued for
        // the toast pipeline and NOT recorded as machine ill-health.
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1")
        );
        assert!(h.focus.borrow().intents.is_empty());
        assert_eq!(h.machine_errors.get("local"), None);
        let errs = h.drain_focus_errors();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].0, "local");
        assert_eq!(errs[0].1, "tab not found");
    }

    #[test]
    fn ready_frame_drops_pending_intent() {
        // Emits a `ready` frame → `bridge.ready` startup mark; serialize
        // with `ready_mark_fires_once` like the other ready emitters.
        let _marks = READY_MARKS_LOCK.lock().unwrap();
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        h.poll();
        assert!(h.focus.borrow().intents.contains_key("local"));

        // A `ready` frame is a new session epoch — the pending intent
        // dies with the old connection and the fresh snapshot is
        // stored raw.
        let mut ready = focus_frame("w1", "w1:t1", "w1:p1");
        ready["type"] = json!("ready");
        h.handle_frame_value(&ready);
        assert!(h.focus.borrow().intents.is_empty());
        assert!(h.focus.borrow().raw.is_empty());
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1")
        );
    }

    #[test]
    fn machine_disconnect_expires_focus_intent() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        h.poll();
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );

        h.machine_disconnect("local");
        h.poll();
        assert!(h.focus.borrow().intents.is_empty());
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1")
        );
    }

    #[test]
    fn rapid_focus_repeats_keep_only_latest_intent() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        h.focus_pane("local", "w1:p2");
        h.poll();
        {
            let st = h.focus.borrow();
            assert_eq!(st.intents.len(), 1);
            let entry = &st.intents["local"];
            assert_eq!(entry.intent.pane_id.as_deref(), Some("w1:p2"));
            assert!(entry.intent.tab_id.is_none());
        }
        // Latest intent wins the display: p2's owning tab is t2.
        assert_eq!(
            h.snapshots["local"].focused_pane_id.as_deref(),
            Some("w1:p2")
        );
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );
    }

    /// Issue #1637 audit: a focus RPC failure landing *between* the
    /// intent replacement and the next reconcile poll must still roll
    /// the display back to the authoritative snapshot. Sequence:
    /// remote A → intent B applied (raw=A stashed) → intent C replaces
    /// the entry (`applied=false`) → C's `rpc_result` failure arrives
    /// before any poll applies C. The stash belongs to the machine's
    /// overlay, not to the pending entry — restore must not key on
    /// `applied` or B's overlay stays pinned forever.
    #[test]
    fn focus_failure_before_reconcile_restores_remote_snapshot() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        h.poll();
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );
        // C supersedes B before the next poll — the entry is replaced
        // (`applied=false`) while the display still carries B's overlay.
        h.focus_pane("local", "w1:p1");
        let gen = h.focus.borrow().intents["local"].intent.generation;
        h.handle_frame_value(&json!({
            "type": "rpc_result",
            "id": format!("{FOCUS_RPC_PREFIX}{gen}"),
            "machine": "local",
            "ok": false,
            "error": { "code": "not_found", "message": "pane not found" }
        }));
        h.poll();
        // Remote truth A returns verbatim — B must not stay stuck.
        assert!(h.focus.borrow().intents.is_empty());
        assert!(h.focus.borrow().raw.is_empty());
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1")
        );
        assert_eq!(
            h.snapshots["local"].focused_pane_id.as_deref(),
            Some("w1:p1")
        );
    }

    /// Same rollback defect via the disconnect path: `machine_disconnect`
    /// expires the intent; the stashed remote snapshot must restore even
    /// though the replacement entry never reached `applied=true`.
    #[test]
    fn focus_disconnect_before_reconcile_restores_remote_snapshot() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        h.poll();
        h.focus_pane("local", "w1:p1");
        h.machine_disconnect("local");
        h.poll();
        assert!(h.focus.borrow().intents.is_empty());
        assert!(h.focus.borrow().raw.is_empty());
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1")
        );
    }

    /// Issue #1637 audit: `poll()`'s changed flag and `snapshot_seq`
    /// must reflect reconcile-driven snapshot mutations — the overlay
    /// apply and the remote-truth restore both rewrite
    /// `snapshots[machine]` without any inbound frame, and the view
    /// only rebuilds the model / re-derives seq-gated state when the
    /// poll reports a change.
    #[test]
    fn poll_reports_reconcile_mutations() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        let seq0 = h.snapshot_seq();

        // Overlay apply with zero inbound frames → changed + seq bump.
        h.focus_tab("local", "w1:t2");
        assert!(h.poll(), "reconcile apply must report changed");
        assert!(h.snapshot_seq() > seq0);
        let seq1 = h.snapshot_seq();

        // A poll with nothing pending reports no change and no bump.
        assert!(!h.poll());
        assert_eq!(h.snapshot_seq(), seq1);

        // Restore on expiry → changed + seq bump again.
        {
            let mut st = h.focus.borrow_mut();
            st.intents
                .get_mut("local")
                .unwrap()
                .intent
                .deadline = Instant::now();
        }
        assert!(h.poll(), "reconcile restore must report changed");
        assert!(h.snapshot_seq() > seq1);
    }

    /// Issue #1637 audit (causality): snapshot fetches race — a
    /// causally-old snapshot can be delivered after a newer one (the
    /// bridge dedups on wire JSON, not on state age). ID equality alone
    /// must therefore NOT ack an intent: a snapshot reporting the
    /// intent's ids that arrives before the correlated `rpc_result`
    /// ok is not proof herdr processed the mutation. The ack requires
    /// `rpc_ok` — herdr's own acknowledgement — plus a matching remote
    /// report.
    #[test]
    fn stale_snapshot_cannot_ack_before_rpc_result() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        let gen = h.focus.borrow().intents["local"].intent.generation;

        // A stale/reordered snapshot already reporting t2 (generated
        // before herdr saw our RPC — e.g. an older in-flight fetch or
        // another client's earlier state) must not clear the intent.
        h.handle_frame_value(&focus_frame("w1", "w1:t2", "w1:p2"));
        {
            let st = h.focus.borrow();
            assert!(
                st.intents.contains_key("local"),
                "id-matching snapshot before rpc ok must not ack"
            );
        }
        // The overlay still pins the intent's display.
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );

        // herdr's rpc_result ok is the causal gate: the freshest remote
        // report (the stashed snapshot above) already matches, so the
        // intent acks immediately — no extra snapshot wait.
        h.handle_frame_value(&json!({
            "type": "rpc_result",
            "id": format!("{FOCUS_RPC_PREFIX}{gen}"),
            "machine": "local",
            "ok": true,
            "result": {}
        }));
        assert!(h.focus.borrow().intents.is_empty());
        assert!(h.focus.borrow().raw.is_empty());
    }

    /// Ack still requires a *matching* remote report after rpc ok —
    /// herdr acknowledging the RPC while the snapshot still shows the
    /// old focus (refetch in flight) keeps the intent pending until a
    /// matching snapshot lands.
    #[test]
    fn rpc_ok_without_matching_snapshot_keeps_intent() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        h.poll();
        let gen = h.focus.borrow().intents["local"].intent.generation;
        h.handle_frame_value(&json!({
            "type": "rpc_result",
            "id": format!("{FOCUS_RPC_PREFIX}{gen}"),
            "machine": "local",
            "ok": true,
            "result": {}
        }));
        // Remote truth still reports t1 → no ack; overlay stays.
        assert!(h.focus.borrow().intents.contains_key("local"));
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t2")
        );
        // The confirming snapshot acks now that rpc_ok is set.
        h.handle_frame_value(&focus_frame("w1", "w1:t2", "w1:p2"));
        assert!(h.focus.borrow().intents.is_empty());
        assert!(h.focus.borrow().raw.is_empty());
    }

    /// Reorder safety while pending: snapshots arriving out of causal
    /// order (newer fetch delivered before an older one finishes) are
    /// each re-overlaid — the displayed focus never regresses to a
    /// stale report, and the stash tracks the freshest *received*
    /// remote truth for the eventual restore.
    #[test]
    fn reordered_snapshots_stay_overlaid_while_pending() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.focus_tab("local", "w1:t2");
        let gen = h.focus.borrow().intents["local"].intent.generation;
        h.handle_frame_value(&json!({
            "type": "rpc_result",
            "id": format!("{FOCUS_RPC_PREFIX}{gen}"),
            "machine": "local",
            "ok": true,
            "result": {}
        }));
        // Newer remote report first, then a causally-older one — both
        // pre-ack candidates; the overlay must hold on each.
        h.handle_frame_value(&focus_frame("w1", "w1:t2", "w1:p2"));
        assert!(h.focus.borrow().intents.is_empty(), "post-rpc-ok match acks");
        // Second intent, then out-of-order delivery: the t1 snapshot
        // (older) arrives after the t2 one was already seen.
        h.focus_tab("local", "w1:t1");
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.handle_frame_value(&focus_frame("w1", "w1:t2", "w1:p2"));
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w1:t1"),
            "stale t2 report must not clobber the newer t1 intent"
        );
    }

    #[test]
    fn select_workspace_records_workspace_intent() {
        let mut h = host();
        h.handle_frame_value(&focus_frame("w1", "w1:t1", "w1:p1"));
        h.select_workspace("local", "w2", "local");
        h.poll();
        // The whole chain resolves from w2's stored active tab and
        // its layout's focused pane — selection paints next frame.
        assert_eq!(
            h.snapshots["local"].focused_workspace_id.as_deref(),
            Some("w2")
        );
        assert_eq!(
            h.snapshots["local"].focused_tab_id.as_deref(),
            Some("w2:t1")
        );
        assert_eq!(
            h.snapshots["local"].focused_pane_id.as_deref(),
            Some("w2:p1")
        );
    }
}
