//! Stall forensics for the native GPUI host (issue #715) — the port of
//! the Electron renderer probe `src/lib/client/diagProbe.ts` (issue #649).
//!
//! #649's packaged-app soak showed intermittent >10 s windows where a
//! workspace switch never reflected. On the Electron path every *wait*
//! is bounded, so a recurrence means one of four layers stopped turning:
//! the UI thread, the UI→bridge hop, the bridge session, or herdr
//! itself. This module keeps just enough timestamped evidence to tell
//! them apart after the fact:
//!
//! - a bounded ring of probe events (navigations, stalls, stale
//!   ledgers),
//! - the set of in-flight bridge RPCs / attach subscribes with send
//!   timestamps,
//! - last-seen timestamps for navigations, bridge frames, snapshot
//!   pushes and rpc_results,
//! - a heartbeat measuring UI-thread lag (the `setInterval` analogue —
//!   a blocked main thread shows up here directly),
//! - a frame-due probe: bridge-driven repaints that should have
//!   rendered but did not.
//!
//! Stall-grade events append a full [`Forensics::dump_json`] snapshot
//! as one JSON line to `logs/diag.jsonl` under the profile config dir
//! (the `<userData>/logs/herdr-t3.log` analogue — `persist::config_dir`
//! resolves the same `herdr-t3` profile dir). Dumps are throttled; the
//! ring and ledgers are always current for [`Forensics::dump_json`]
//! callers (tests, diagnostics surfaces).
//!
//! Read-only diagnostics: nothing here gates, delays or alters app
//! behavior. All fields are metadata only — never terminal data,
//! prompts or RPC params.
//!
//! ## Steady-state cost
//!
//! - `note_bridge_frame`: one `HashMap` hit + counter per server frame
//!   (no allocation on the hot path).
//! - `note_rpc_sent`/`note_rpc_settled`: one map op per RPC — RPCs are
//!   action-paced, not per-frame.
//! - `heartbeat`: every 250 ms (4 Hz), a few integer compares plus a
//!   bounded sweep of the pending ledgers.
//! - `note_render`: three field writes per rendered frame.
//! - Ring pushes allocate only on probe events (navigations, stalls),
//!   never per frame.
//!
//! ## Semantics mapping vs `diagProbe.ts`
//!
//! | diagProbe.ts (Electron)          | forensics.rs (GPUI)                          |
//! |----------------------------------|----------------------------------------------|
//! | `events` ring (256)              | `events` ring (`MAX_EVENTS` = 2048)          |
//! | `pendingRpcs` map                | `pending_rpcs` (cap `MAX_PENDING_RPCS`)      |
//! | `noteRpcSent`/`noteRpcSettled`   | `note_rpc_sent`/`note_rpc_settled`           |
//! | `noteRpcTimeout` (client bound)  | `rpc_stale` sweep at `RPC_STALE_MS`          |
//! | `noteBridgeFrame` counters       | `note_bridge_frame` (same counter map)       |
//! | `noteSnapshotPush`               | `note_snapshot_push` (`ready`/`snapshot`)    |
//! | `noteRpcResult`                  | `note_rpc_result` (`rpc_result` frames)      |
//! | `noteNavigate`                   | `note_navigate` (workspace/machine select)   |
//! | 250 ms `setInterval` heartbeat   | 250 ms `spawn_forensics` task; lag = tick gap - interval |
//! | `event_loop_stall` (>1 s lag)    | `event_loop_stall` (same 1 s threshold)      |
//! | `observe_snapshot_bound`         | N/A — no observe() RPC on the native path    |
//! | `window.__herdrT3Diag.dump()`    | `AppView::forensics_diagnostics_json()` + `logs/diag.jsonl` dumps |
//! | `herdrT3.diag()` → userData log  | `write_dump` → `<config>/logs/diag.jsonl`    |
//! | (no analogue)                    | `pending_frames`: `subscribe_terminal` ledger, resolved by first `terminal_data`/`terminal_closed`/unsubscribe/detach |
//! | (no analogue)                    | `frame_due`/`note_render`: notify→render latency for bridge-driven repaints (`frame_stall`) |
//! | (no analogue)                    | `egress_pending`: AttachEgress queue depth sampled per heartbeat |
//!
//! Timestamps are monotonic milliseconds since probe start (`t` /
//! `uptimeMs`); `ts`/`now` are wall-clock unix ms derived from
//! `started_unix_ms + uptime` so log lines correlate with the rest of
//! the system clock.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

/// Ring capacity — ~34 s of navigate/stall events at probe rates;
/// terminal traffic never enters the ring (counters only).
pub const MAX_EVENTS: usize = 2048;
/// Trailing events included in each dump.
pub const DUMP_EVENTS: usize = 64;
/// Pending-RPC ledger cap; oldest entry evicts past it (RPCs are
/// action-paced — 256 in flight means the ledger itself is the bug).
pub const MAX_PENDING_RPCS: usize = 256;
/// Pending-attach ledger cap (one subscribe per mounted pane; the
/// canvas never legitimately exceeds this).
pub const MAX_PENDING_FRAMES: usize = 256;
/// Heartbeat cadence — the TS `HEARTBEAT_MS`.
pub const HEARTBEAT_MS: u64 = 250;
/// UI-thread lag beyond this counts as a stall (TS `STALL_LAG_MS`).
pub const STALL_LAG_MS: u64 = 1_000;
/// Minimum spacing between forwarded stall events (TS
/// `STALL_EVENT_MIN_INTERVAL_MS`).
pub const STALL_EVENT_MIN_INTERVAL_MS: u64 = 1_000;
/// Trailing window over which the reported lag peak is computed (TS
/// `LAG_WINDOW_MS`).
pub const LAG_WINDOW_MS: u64 = 5_000;
/// Bridge-driven repaint due longer than this without a render is a
/// `frame_stall` — the native analogue of "the frame never turned".
pub const FRAME_STALL_MS: u64 = 500;
/// An RPC unanswered this long is swept as `rpc_stale` — the native
/// analogue of `noteRpcTimeout` (the bridge has no client-side RPC
/// bound, so the probe supplies the evidence instead).
pub const RPC_STALE_MS: u64 = 30_000;
/// A `subscribe_terminal` with no `terminal_data`/`terminal_closed`
/// this long is swept as `attach_stale`.
pub const SUBSCRIBE_STALE_MS: u64 = 15_000;
/// AttachEgress ops buffered across all panes beyond this is worth a
/// `egress_queue_high` event (promotion-pending input, issue #584).
pub const EGRESS_PENDING_WARN: usize = 512;
/// Minimum spacing between stall-triggered dump writes.
pub const DUMP_MIN_INTERVAL_MS: u64 = 5_000;
/// Log file name under `<config>/logs/` — the native analogue of
/// Electron's `<userData>/logs/herdr-t3.log` forwarding.
pub const DIAG_LOG_FILE: &str = "diag.jsonl";
/// Pending entries included in dumps (TS `pendingSnapshot` cap).
const PENDING_SNAPSHOT_MAX: usize = 12;

/// One ring-buffer entry. `t` is monotonic uptime ms; `fields` is a
/// JSON object of metadata (never payloads).
#[derive(Debug, Clone)]
pub struct ProbeEvent {
    pub t: u64,
    pub kind: String,
    pub fields: Map<String, Value>,
}

#[derive(Debug)]
struct PendingRpc {
    /// Frame type that carried the id (`rpc`, `plugin_call`, …).
    kind: String,
    /// Method label (`pane.focus`, `plugin_call:git.status`, …).
    method: String,
    /// Machine/target the request was routed to.
    peer: String,
    sent_at: u64,
}

#[derive(Debug)]
struct PendingFrame {
    kind: &'static str,
    machine: String,
    pane_id: String,
    sent_at: u64,
}

/* ---------------- perf-gpui measurement state (issue #791) ------------ */

/// Ring capacities for the perf-gpui report legs. Frame intervals and
/// resource samples are the hot rings; input/RPC events are
/// action-paced.
pub const PERF_FRAME_RING: usize = 8192;
pub const PERF_INPUT_RING: usize = 4096;
pub const PERF_PENDING_INPUTS: usize = 128;
pub const PERF_SAMPLE_RING: usize = 4096;
pub const PERF_RPC_RING: usize = 8192;
pub const PERF_SWITCH_RING: usize = 256;
/// Intervals beyond this are idle gaps, not frames (the Electron
/// bench's `d < 1000` filter, `perf-frame-bench.ts`).
pub const PERF_FRAME_GAP_MS: u64 = 1_000;
/// Native `longtask_*` definition (schema v1): a rendered frame whose
/// interval exceeded the 16.7 ms frame budget — there is no DOM Long
/// Tasks API on the native side.
pub const PERF_FRAME_BUDGET_MS: u64 = 16;

/// `HOXAY_PERF_DUMP_MS` — periodic `"perf"` dump cadence in
/// milliseconds; unset, `0` or unparseable disables it (issue #1603).
fn perf_dump_interval() -> Option<u64> {
    std::env::var("HOXAY_PERF_DUMP_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&ms| ms > 0)
}

/// One resource sample — RSS/heap/cpu at a heartbeat cadence.
#[derive(Debug, Clone, Copy)]
pub struct PerfSample {
    /// Probe uptime ms.
    pub t: u64,
    pub rss_mb: Option<u64>,
    /// Aggregate session-probe bytes → MiB (MemoryHost `budget.total_bytes`).
    pub heap_mb: Option<u64>,
    /// Cumulative process CPU-ms (`os_mem::process_cpu_time_ms`).
    pub cpu_ms: Option<u64>,
}

/// Cumulative perf counters captured at a leg-window edge — the report
/// emits `end - start` deltas so traffic outside the window never
/// bleeds into a leg (issue #796).
#[derive(Debug, Clone, Default)]
pub struct PerfCounters {
    pub delivery_bytes_total: u64,
    pub attach_count: u64,
    pub detach_count: u64,
    /// Settled-RPC counts by method label at capture time.
    pub rpc_totals: HashMap<String, u64>,
}

/// A named workload leg the driver can bracket — the
/// `herdr-t3/perf-gpui` leg names (issue #796).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerfLeg {
    Storm,
    Switch,
    TerminalIo,
    Hidden,
}

impl PerfLeg {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Storm => "storm",
            Self::Switch => "switch",
            Self::TerminalIo => "terminal_io",
            Self::Hidden => "hidden",
        }
    }

    /// Parse the `HOXAY_PERF_SCENARIO` leg token.
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim() {
            "storm" => Some(Self::Storm),
            "switch" => Some(Self::Switch),
            "terminal_io" => Some(Self::TerminalIo),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }
}

/// An open leg window — start edge only; closing snapshots the end
/// counters into a [`LegWindow`].
#[derive(Debug, Clone)]
pub struct OpenLeg {
    pub leg: PerfLeg,
    pub start_ms: u64,
    pub start: PerfCounters,
}

/// A closed workload leg window with counter snapshots at both edges.
#[derive(Debug, Clone)]
pub struct LegWindow {
    pub leg: PerfLeg,
    pub start_ms: u64,
    pub end_ms: u64,
    pub start: PerfCounters,
    pub end: PerfCounters,
}

/// Timestamped rings the `herdr-t3/perf-gpui` report window-filters
/// (issue #791). Everything is monotonic-uptime ms so windows compare
/// against `activity_at`/leg bounds without wall-clock skew.
#[derive(Debug, Default)]
pub struct PerfState {
    /// `(render_end_ms, interval_ms)` — interval since the previous
    /// `note_render`, gaps > `PERF_FRAME_GAP_MS` dropped.
    pub frame_intervals: VecDeque<(u64, u64)>,
    /// Input-event timestamps awaiting the next render — the
    /// `pendingInputs` analogue.
    pub pending_inputs: VecDeque<u64>,
    /// `(landed_ms, latency_ms)` — input dispatch → next `note_render`.
    pub input_latencies: VecDeque<(u64, u64)>,
    /// `(t_ms, method)` for every settled correlated RPC.
    pub rpc_events: VecDeque<(u64, String)>,
    /// Cumulative settled-RPC counts by method label — survives ring
    /// eviction, feeds `rpc_counts`-style diagnostics.
    pub rpc_totals: HashMap<String, u64>,
    /// Heartbeat resource samples (1 Hz).
    pub samples: VecDeque<PerfSample>,
    /// First user input or navigation — ends the `idle` leg window.
    pub activity_at: Option<u64>,
    /// Cumulative delivery/attach counters (terminal_io/hidden legs).
    pub delivery_bytes_total: u64,
    pub attach_count: u64,
    pub detach_count: u64,
    /// `(landed_ms, latency_ms)` — workspace-switch issue → first
    /// `note_render` after it (the `switch` leg's `switch_latency`,
    /// issue #796).
    pub switch_latencies: VecDeque<(u64, u64)>,
    /// Workspace-switch issue awaiting the next render.
    pending_switch: Option<u64>,
    /// Driver-bracketed leg windows (issue #796).
    pub leg_windows: Vec<LegWindow>,
    pub open_leg: Option<OpenLeg>,
}

/// Point-in-time copy of [`PerfState`] for report assembly — cloning
/// the rings once per write (5 s cadence) is cheaper than fine-grained
/// window bookkeeping in the hot paths.
#[derive(Debug, Clone, Default)]
pub struct PerfSnapshot {
    pub uptime_ms: u64,
    pub activity_at: Option<u64>,
    pub frame_intervals: Vec<(u64, u64)>,
    pub input_latencies: Vec<(u64, u64)>,
    pub rpc_events: Vec<(u64, String)>,
    pub rpc_totals: HashMap<String, u64>,
    pub samples: Vec<PerfSample>,
    pub delivery_bytes_total: u64,
    pub attach_count: u64,
    pub detach_count: u64,
    /// `(landed_ms, latency_ms)` switch-issue → first render.
    pub switch_latencies: Vec<(u64, u64)>,
    /// Closed leg windows, oldest first.
    pub leg_windows: Vec<LegWindow>,
    /// Currently open leg window, if any.
    pub open_leg: Option<OpenLeg>,
}

/// The probe. Single-threaded (UI thread) like the view it serves —
/// shared as `Arc<Mutex<Forensics>>`.
pub struct Forensics {
    /// Monotonic millisecond clock — `Instant`-backed in production,
    /// overridable for tests via [`Forensics::set_clock`].
    clock: Box<dyn Fn() -> u64 + Send + Sync>,
    /// Wall-clock unix ms at probe start; `now`/`ts` fields derive from
    /// it so dumps correlate with the system clock.
    started_unix_ms: u64,
    events: VecDeque<ProbeEvent>,
    pending_rpcs: HashMap<String, PendingRpc>,
    /// Attach-direction frames awaiting a wire reply — currently only
    /// `subscribe_terminal` (resolved by first `terminal_data`,
    /// `terminal_closed`, unsubscribe or pane detach). Input/resize/
    /// mouse/scroll frames are fire-and-forget on protocol v22 and are
    /// deliberately not ledgered.
    ///
    /// Nested `machine → pane` so the per-frame resolve path
    /// ([`Self::note_frame_resolved`], hit by every `terminal_data` at
    /// attach cadence) looks up by `&str` with zero allocation — a flat
    /// `(String, String)` key would allocate two Strings per attach
    /// frame forever after the subscribe resolved (issue #741).
    pending_frames: HashMap<String, HashMap<String, PendingFrame>>,
    /// Last workspace/machine navigation.
    last_navigate_at: Option<u64>,
    last_navigate_target: Option<String>,
    /// Last inbound server frame (any type).
    last_bridge_frame_at: Option<u64>,
    bridge_frame_counts: HashMap<String, u64>,
    /// Last `ready`/`snapshot` push.
    last_snapshot_push_at: Option<u64>,
    last_snapshot_machine: Option<String>,
    /// Last `rpc_result` arrival of any id.
    last_rpc_result_at: Option<u64>,
    /// Heartbeat state.
    last_heartbeat_at: u64,
    lag_window_max_ms: u64,
    lag_window_start_at: u64,
    /// Per-kind throttle for stall events (TS throttles
    /// `event_loop_stall` forwarding; distinct stall kinds must not
    /// starve each other out of the ring).
    stall_event_at: HashMap<String, u64>,
    /// Frame-due probe: set when bridge/poll work requests a repaint,
    /// cleared by `note_render`.
    frame_due_since: Option<u64>,
    last_render_at: Option<u64>,
    render_count: u64,
    last_render_latency_ms: Option<u64>,
    last_frame_stall_event_at: Option<u64>,
    /// Latest + windowed-peak AttachEgress pending-op depth.
    egress_pending: usize,
    egress_pending_peak: usize,
    last_dump_at: Option<u64>,
    dumps_written: u64,
    dump_path: Option<PathBuf>,
    /// `HOXAY_PERF_DUMP_MS` cadence (issue #1603 real-device evidence):
    /// `Some(ms)` writes a `"perf"` dump every `ms` of probe uptime so
    /// frame/input-latency rings can be read without waiting for a
    /// stall. `None` (unset/invalid/0) disables periodic dumps.
    perf_dump_interval_ms: Option<u64>,
    last_perf_dump_at: u64,
    /// Latest terminal-host diagnostics snapshot pushed by
    /// `TerminalHost::frame` (issue #1047) — per-mount subscribe/data/
    /// outbox state so stall dumps show whether frames ever left the
    /// client and whether inbound data arrived.
    terminal_diag: Option<Value>,
    /// perf-gpui measurement counters (issue #791) — see [`PerfState`].
    perf: PerfState,
    /// IME lifecycle counters (issue #938) — cumulative per-phase event
    /// counts plus the total, emitted alongside each `ime` ring event.
    ime_events: u64,
    ime_preedit: u64,
    ime_commit: u64,
    ime_cancel: u64,
    ime_other: u64,
    /// UI-thread liveness probe shared with the stall watchdog
    /// (issue #1288): unix ms of the last heartbeat. The watchdog reads
    /// it from its own thread — exactly while the UI thread is blocked
    /// and cannot update `last_heartbeat_at` itself.
    ui_alive_unix_ms: Arc<AtomicU64>,
    /// Most recent blocked-thread capture record written by the
    /// watchdog — `dump_json` cites it so stall dumps point at the
    /// stack artifact (`stall-sample-*.txt` / `stall-*.dmp`).
    stall_capture: Arc<Mutex<Option<Value>>>,
    stall_watch: Option<Arc<crate::stall_watch::StallWatch>>,
}

/// p50/p95/max (+ count) over a latency sample stream — computed only
/// inside `dump_json`, never on the per-frame path (issue #1603).
fn latency_summary(samples: impl Iterator<Item = u64>) -> Value {
    let mut v: Vec<u64> = samples.collect();
    if v.is_empty() {
        return json!({ "count": 0 });
    }
    v.sort_unstable();
    let pick = |q: f64| -> u64 {
        let idx = ((v.len() - 1) as f64 * q).round() as usize;
        v[idx.min(v.len() - 1)]
    };
    json!({
        "count": v.len(),
        "p50": pick(0.50),
        "p95": pick(0.95),
        "max": v[v.len() - 1],
    })
}

impl Forensics {
    /// Production probe writing dumps to `dump_path` (`None` disables
    /// file output — fixture mounts without a persist dir stay
    /// hermetic; `dump_json` still works).
    pub fn new(dump_path: Option<PathBuf>) -> Self {
        let start = std::time::Instant::now();
        let started_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut probe = Self::with_clock(
            Box::new(move || start.elapsed().as_millis() as u64),
            started_unix_ms,
            dump_path.clone(),
        );
        // The watchdog only exists when dumps land on disk — fixture
        // mounts (`None`) and clock-injected tests stay hermetic.
        if let Some(path) = &dump_path {
            if let Some(watch) = crate::stall_watch::StallWatch::production(path) {
                probe.ui_alive_unix_ms = Arc::clone(&watch.alive_unix_ms);
                probe.stall_capture = Arc::clone(&watch.last_capture);
                probe.stall_watch = Some(watch);
            }
        }
        probe
    }

    /// Clock-injecting constructor — tests drive time explicitly.
    pub(crate) fn with_clock(
        clock: Box<dyn Fn() -> u64 + Send + Sync>,
        started_unix_ms: u64,
        dump_path: Option<PathBuf>,
    ) -> Self {
        let now = (clock)();
        Self {
            clock,
            started_unix_ms,
            events: VecDeque::new(),
            pending_rpcs: HashMap::new(),
            pending_frames: HashMap::new(),
            last_navigate_at: None,
            last_navigate_target: None,
            last_bridge_frame_at: None,
            bridge_frame_counts: HashMap::new(),
            last_snapshot_push_at: None,
            last_snapshot_machine: None,
            last_rpc_result_at: None,
            last_heartbeat_at: now,
            lag_window_max_ms: 0,
            lag_window_start_at: now,
            stall_event_at: HashMap::new(),
            frame_due_since: None,
            last_render_at: None,
            render_count: 0,
            last_render_latency_ms: None,
            last_frame_stall_event_at: None,
            egress_pending: 0,
            egress_pending_peak: 0,
            last_dump_at: None,
            dumps_written: 0,
            dump_path,
            perf_dump_interval_ms: perf_dump_interval(),
            last_perf_dump_at: now,
            terminal_diag: None,
            perf: PerfState::default(),
            ime_events: 0,
            ime_preedit: 0,
            ime_commit: 0,
            ime_cancel: 0,
            ime_other: 0,
            ui_alive_unix_ms: Arc::new(AtomicU64::new(started_unix_ms + now)),
            stall_capture: Arc::new(Mutex::new(None)),
            stall_watch: None,
        }
    }

    /// Test/diagnostic escape hatch: replace the monotonic clock
    /// (e.g. an `Rc<Cell<u64>>` the test advances). Production code
    /// never calls this.
    #[doc(hidden)]
    pub fn set_clock(&mut self, clock: Box<dyn Fn() -> u64 + Send + Sync>) {
        self.clock = clock;
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Wall-clock unix ms for dump correlation.
    fn unix_now(&self) -> u64 {
        self.started_unix_ms.saturating_add(self.now())
    }

    /* ------------------------------ event ring ------------------------- */

    fn push_event(&mut self, kind: &str, fields: Map<String, Value>) {
        self.events.push_back(ProbeEvent {
            t: self.now(),
            kind: kind.to_string(),
            fields,
        });
        while self.events.len() > MAX_EVENTS {
            self.events.pop_front();
        }
    }

    /// Record a stall-grade event: ring entry + throttled dump. The
    /// `event_loop_stall`-class signal — evidence must reach the log
    /// even when nobody is watching (the `herdrT3.diag()` forwarding
    /// analogue).
    fn stall_event(&mut self, kind: &str, fields: Map<String, Value>) {
        let now = self.now();
        let allowed = match self.stall_event_at.get(kind) {
            Some(&last) => now.saturating_sub(last) >= STALL_EVENT_MIN_INTERVAL_MS,
            None => true,
        };
        if allowed {
            self.stall_event_at.insert(kind.to_string(), now);
            self.push_event(kind, fields);
        }
        self.maybe_dump(kind);
    }

    /* ------------------------------ public API ------------------------- */

    /// Record a workspace/machine navigation — the `noteNavigate`
    /// analogue. Dedupes repeat selections like the TS hash check.
    pub fn note_navigate(&mut self, target: &str) {
        let now = self.now();
        self.last_navigate_at = Some(now);
        self.mark_activity(now);
        if self.last_navigate_target.as_deref() == Some(target) {
            return;
        }
        self.last_navigate_target = Some(target.to_string());
        let mut fields = Map::new();
        fields.insert("target".into(), json!(target));
        self.push_event("navigate", fields);
    }

    /// Record one inbound server frame type — counter + timestamp only
    /// (the `noteBridgeFrame` analogue; per-type counts, no ring
    /// entries, so attach-stream traffic stays cheap).
    pub fn note_bridge_frame(&mut self, ty: &str) {
        let now = self.now();
        self.last_bridge_frame_at = Some(now);
        // `get_mut` first: the hot path (terminal_data at attach
        // cadence) must not allocate a String key per frame.
        if let Some(count) = self.bridge_frame_counts.get_mut(ty) {
            *count += 1;
        } else {
            self.bridge_frame_counts.insert(ty.to_string(), 1);
        }
    }

    /// Record a `ready`/`snapshot` push — the `noteSnapshotPush`
    /// analogue.
    pub fn note_snapshot_push(&mut self, machine: &str) {
        self.last_snapshot_push_at = Some(self.now());
        self.last_snapshot_machine = Some(machine.to_string());
    }

    /// Record an `rpc_result` arrival of any id — distinguishes "no
    /// frames at all" from "frames but no answer".
    pub fn note_rpc_result(&mut self) {
        self.last_rpc_result_at = Some(self.now());
    }

    /// Register an outbound correlated client frame (`rpc`,
    /// `plugin_call`, `machine_*`) — the `noteRpcSent` analogue.
    /// `kind` is the frame type, `method` a short label, `peer` the
    /// target machine/host. Ids are opaque; params are never stored.
    pub fn note_rpc_sent(&mut self, id: &str, kind: &str, method: &str, peer: &str) {
        if id.is_empty() {
            return;
        }
        if self.pending_rpcs.len() >= MAX_PENDING_RPCS {
            // Evict the oldest — a full ledger means replies stopped
            // arriving; keep the newest evidence.
            if let Some(oldest) = self
                .pending_rpcs
                .iter()
                .min_by_key(|(_, p)| p.sent_at)
                .map(|(k, _)| k.clone())
            {
                self.pending_rpcs.remove(&oldest);
            }
        }
        self.pending_rpcs.insert(
            id.to_string(),
            PendingRpc {
                kind: kind.to_string(),
                method: method.to_string(),
                peer: peer.to_string(),
                sent_at: self.now(),
            },
        );
    }

    /// Clear an RPC waiter that settled (result arrived). The method
    /// label lands in the perf-gpui `rpc_events` ring before the
    /// pending entry drops (issue #791).
    pub fn note_rpc_settled(&mut self, id: &str) {
        if let Some(p) = self.pending_rpcs.remove(id) {
            let now = self.now();
            *self.perf.rpc_totals.entry(p.method.clone()).or_insert(0) += 1;
            self.perf.rpc_events.push_back((now, p.method));
            while self.perf.rpc_events.len() > PERF_RPC_RING {
                self.perf.rpc_events.pop_front();
            }
        }
    }

    /// Total pending attach frames across machines — the ledger cap
    /// and dump counters read this (nested map has no single `len`).
    fn pending_frame_count(&self) -> usize {
        self.pending_frames.values().map(HashMap::len).sum()
    }

    /// Store the latest terminal-host diagnostics snapshot (issue
    /// #1047) — `TerminalHost::frame` pushes a compact per-mount
    /// summary each pass; stall dumps then show subscribe/outbox/
    /// inbound-data state without needing a live probe.
    pub fn note_terminal_diag(&mut self, diag: Value) {
        self.terminal_diag = Some(diag);
    }

    /// Record an IME composition lifecycle transition observed at the
    /// focused terminal mount's `feed_input` boundary (#938 device
    /// verification): `preedit` when marked text first appears,
    /// `commit` when it clears carrying `input.text`, `cancel` when it
    /// clears empty. Content-independent metadata only (#1071 review):
    /// phase, character counts and cumulative counters — preedit/commit
    /// text is real user input and must never land in the diagnostic
    /// ring or dump log.
    pub fn note_ime(&mut self, phase: &str, preedit_chars: usize, text_chars: usize) {
        self.ime_events += 1;
        let phase_count = match phase {
            "preedit" => &mut self.ime_preedit,
            "commit" => &mut self.ime_commit,
            "cancel" => &mut self.ime_cancel,
            _ => &mut self.ime_other,
        };
        *phase_count += 1;
        let mut fields = Map::new();
        fields.insert("phase".into(), json!(phase));
        fields.insert("preedit_chars".into(), json!(preedit_chars));
        fields.insert("text_chars".into(), json!(text_chars));
        fields.insert("ime_events".into(), json!(self.ime_events));
        fields.insert("phase_count".into(), json!(*phase_count));
        self.push_event("ime", fields);
    }

    /// Register an attach-direction frame awaiting a wire reply —
    /// currently `subscribe_terminal`, resolved by the first
    /// `terminal_data` for the pane, a `terminal_closed`, an
    /// unsubscribe, or a detach. The pending-frame ledger analogue:
    /// send time, kind, peer.
    pub fn note_frame_sent(&mut self, kind: &'static str, machine: &str, pane_id: &str) {
        if self.pending_frame_count() >= MAX_PENDING_FRAMES {
            // Evict the oldest — a full ledger means replies stopped
            // arriving; keep the newest evidence.
            let oldest = self
                .pending_frames
                .iter()
                .flat_map(|(m, panes)| panes.iter().map(move |(p, f)| ((m.clone(), p.clone()), f.sent_at)))
                .min_by_key(|(_, sent_at)| *sent_at)
                .map(|(key, _)| key);
            if let Some((m, p)) = oldest {
                if let Some(panes) = self.pending_frames.get_mut(&m) {
                    panes.remove(&p);
                    if panes.is_empty() {
                        self.pending_frames.remove(&m);
                    }
                }
            }
        }
        let now = self.now();
        self.pending_frames
            .entry(machine.to_string())
            .or_default()
            .insert(
                pane_id.to_string(),
                PendingFrame {
                    kind,
                    machine: machine.to_string(),
                    pane_id: pane_id.to_string(),
                    sent_at: now,
                },
            );
    }

    /// Resolve/drop a pending attach frame for one pane (unsubscribe
    /// sent, pane detached, or attach ended). Hot path — runs once per
    /// inbound `terminal_data`/`terminal_closed`, so it must not
    /// allocate: the nested map resolves by `&str` (issue #741).
    pub fn note_frame_resolved(&mut self, machine: &str, pane_id: &str) {
        if let Some(panes) = self.pending_frames.get_mut(machine) {
            panes.remove(pane_id);
            if panes.is_empty() {
                self.pending_frames.remove(machine);
            }
        }
    }

    /// First `terminal_data` for a pane resolves its pending subscribe
    /// — proof the attach stream turned.
    pub fn note_terminal_data(&mut self, machine: &str, pane_id: &str) {
        self.note_frame_resolved(machine, pane_id);
    }

    /// `terminal_closed` resolves a pending subscribe as dropped (the
    /// attach slot ended before data flowed).
    pub fn note_terminal_closed(&mut self, machine: &str, pane_id: &str) {
        self.note_frame_resolved(machine, pane_id);
    }

    /// A bridge/poll-driven repaint was requested (`cx.notify` after
    /// drained frames). Cleared by [`Forensics::note_render`]; a due
    /// that outlives [`FRAME_STALL_MS`] is a `frame_stall`.
    pub fn note_frame_due(&mut self) {
        if self.frame_due_since.is_none() {
            self.frame_due_since = Some(self.now());
        }
    }

    /// A frame rendered — measure notify→render latency for
    /// bridge-driven repaints, plus the perf-gpui frame interval and
    /// pending input→paint flushes (issue #791).
    pub fn note_render(&mut self) {
        let now = self.now();
        self.render_count += 1;
        // Frame interval since the previous render — the rAF-interval
        // analogue. First render and >1 s gaps are not frames.
        if let Some(prev) = self.last_render_at {
            let interval = now.saturating_sub(prev);
            if interval > 0 && interval <= PERF_FRAME_GAP_MS {
                self.perf.frame_intervals.push_back((now, interval));
                while self.perf.frame_intervals.len() > PERF_FRAME_RING {
                    self.perf.frame_intervals.pop_front();
                }
            }
        }
        self.last_render_at = Some(now);
        // Inputs dispatched since the last render land their
        // input→paint latency here (the next-rAF flush analogue).
        while let Some(t) = self.perf.pending_inputs.pop_front() {
            let latency = now.saturating_sub(t);
            self.perf.input_latencies.push_back((now, latency));
            while self.perf.input_latencies.len() > PERF_INPUT_RING {
                self.perf.input_latencies.pop_front();
            }
        }
        // A pending workspace-switch issue resolves on the first
        // render after it — the switch leg's latency sample (issue
        // #796). Only the newest pending mark counts.
        if let Some(t) = self.perf.pending_switch.take() {
            let latency = now.saturating_sub(t);
            self.perf.switch_latencies.push_back((now, latency));
            while self.perf.switch_latencies.len() > PERF_SWITCH_RING {
                self.perf.switch_latencies.pop_front();
            }
        }
        if let Some(due) = self.frame_due_since.take() {
            let latency = now.saturating_sub(due);
            self.last_render_latency_ms = Some(latency);
            let throttle_ok = match self.last_frame_stall_event_at {
                Some(last) => now.saturating_sub(last) >= STALL_EVENT_MIN_INTERVAL_MS,
                None => true,
            };
            if latency >= FRAME_STALL_MS && throttle_ok {
                self.last_frame_stall_event_at = Some(now);
                let mut fields = Map::new();
                fields.insert("dueAgeMs".into(), json!(latency));
                fields.insert("pendingRpcs".into(), json!(self.pending_rpcs.len()));
                self.stall_event("frame_stall", fields);
            }
        }
    }

    /// Latest AttachEgress pending-op depth across mounted panes —
    /// sampled by the heartbeat (queue-depth signal).
    pub fn note_egress_depth(&mut self, depth: usize) {
        self.egress_pending = depth;
        if depth > self.egress_pending_peak {
            self.egress_pending_peak = depth;
        }
    }

    /* ---------------- perf-gpui probes (issue #791) -------------------- */

    /// First user input or navigation ends the `idle` leg window —
    /// idempotent, earliest timestamp wins.
    fn mark_activity(&mut self, now: u64) {
        if self.perf.activity_at.is_none() {
            self.perf.activity_at = Some(now);
        }
    }

    /// One trusted input event (key/wheel/pointer) dispatched by the
    /// window listener — timestamps it for the next render's
    /// input→paint flush and marks activity. The `pendingInputs.push`
    /// analogue; kind is not recorded (the Electron bench buckets by
    /// kind only for its own probe label).
    pub fn note_input(&mut self) {
        let now = self.now();
        self.mark_activity(now);
        self.perf.pending_inputs.push_back(now);
        while self.perf.pending_inputs.len() > PERF_PENDING_INPUTS {
            self.perf.pending_inputs.pop_front();
        }
    }

    /// One heartbeat resource sample (1 Hz caller cadence): RSS, the
    /// aggregate session-probe heap estimate and cumulative process
    /// CPU-ms. `None` fields mean the platform probe was unavailable —
    /// the report omits them rather than writing fake zeros.
    pub fn note_resource_sample(
        &mut self,
        rss_mb: Option<u64>,
        heap_mb: Option<u64>,
        cpu_ms: Option<u64>,
    ) {
        self.perf.samples.push_back(PerfSample {
            t: self.now(),
            rss_mb,
            heap_mb,
            cpu_ms,
        });
        while self.perf.samples.len() > PERF_SAMPLE_RING {
            self.perf.samples.pop_front();
        }
    }

    /// Decoded `terminal_data` payload bytes queued for the view —
    /// the delivery-bytes counter (`terminal_io`/`hidden` legs).
    pub fn note_delivery_bytes(&mut self, bytes: u64) {
        self.perf.delivery_bytes_total = self.perf.delivery_bytes_total.saturating_add(bytes);
    }

    /// `subscribe_terminal` sent — attach batch count.
    pub fn note_attach(&mut self) {
        self.perf.attach_count += 1;
    }

    /// `unsubscribe_terminal` sent or `terminal_closed` received —
    /// detach count.
    pub fn note_detach(&mut self) {
        self.perf.detach_count += 1;
    }

    /// Probe uptime ms — the driver reads it for phase deadlines
    /// (issue #796).
    pub fn now_ms(&self) -> u64 {
        self.now()
    }

    /// Mark a workspace-switch issue — the next `note_render` records
    /// `(landed, latency)` into the switch ring (issue #796). The
    /// driver calls this immediately before `select_workspace`.
    pub fn note_switch_begin(&mut self) {
        self.perf.pending_switch = Some(self.now());
    }

    /// Open a leg window, capturing the cumulative counters at the
    /// start edge. Replaces any still-open window (a driver that
    /// forgets to close gets its window force-closed at the next
    /// begin rather than silently merged).
    pub fn begin_leg_window(&mut self, leg: PerfLeg) {
        if self.perf.open_leg.is_some() {
            self.end_leg_window(self.perf.open_leg.as_ref().unwrap().leg);
        }
        let now = self.now();
        self.perf.open_leg = Some(OpenLeg {
            leg,
            start_ms: now,
            start: self.perf_counters(),
        });
    }

    /// Close the open leg window (must match `leg`), snapshotting the
    /// end counters into [`PerfState::leg_windows`]. Returns false
    /// when no matching window is open.
    pub fn end_leg_window(&mut self, leg: PerfLeg) -> bool {
        let Some(open) = self.perf.open_leg.take() else {
            return false;
        };
        if open.leg != leg {
            // Put it back — a mismatched close is a driver bug, not a
            // reason to drop the open window's evidence.
            self.perf.open_leg = Some(open);
            return false;
        }
        self.perf.leg_windows.push(LegWindow {
            leg,
            start_ms: open.start_ms,
            end_ms: self.now(),
            start: open.start,
            end: self.perf_counters(),
        });
        true
    }

    /// Current cumulative counters — the edge snapshot for leg windows.
    fn perf_counters(&self) -> PerfCounters {
        PerfCounters {
            delivery_bytes_total: self.perf.delivery_bytes_total,
            attach_count: self.perf.attach_count,
            detach_count: self.perf.detach_count,
            rpc_totals: self.perf.rpc_totals.clone(),
        }
    }

    /// Copy the perf rings for report assembly (`herdr-t3/perf-gpui`,
    /// issue #791). Called at the report-write cadence only.
    pub fn perf_snapshot(&self) -> PerfSnapshot {
        PerfSnapshot {
            uptime_ms: self.now(),
            activity_at: self.perf.activity_at,
            frame_intervals: self.perf.frame_intervals.iter().copied().collect(),
            input_latencies: self.perf.input_latencies.iter().copied().collect(),
            rpc_events: self.perf.rpc_events.iter().cloned().collect(),
            rpc_totals: self.perf.rpc_totals.clone(),
            samples: self.perf.samples.iter().copied().collect(),
            delivery_bytes_total: self.perf.delivery_bytes_total,
            attach_count: self.perf.attach_count,
            detach_count: self.perf.detach_count,
            switch_latencies: self.perf.switch_latencies.iter().copied().collect(),
            leg_windows: self.perf.leg_windows.clone(),
            open_leg: self.perf.open_leg.clone(),
        }
    }

    /// The 250 ms heartbeat — call on the probe cadence. `gap` is the
    /// wall time since the previous call; lag beyond the interval is
    /// UI-thread/executor stall evidence (the `setInterval` analogue:
    /// a blocked thread delays the next tick).
    pub fn heartbeat(&mut self) {
        let now = self.now();
        // Liveness for the stall watchdog (issue #1288): stamped in
        // wall-clock unix ms so the watchdog thread can compare it
        // against `SystemTime` without sharing this probe's clock.
        self.ui_alive_unix_ms
            .store(self.unix_now(), Ordering::Relaxed);
        let gap = now.saturating_sub(self.last_heartbeat_at);
        self.last_heartbeat_at = now;
        let lag = gap.saturating_sub(HEARTBEAT_MS);
        self.lag_window_max_ms = self.lag_window_max_ms.max(lag);
        self.egress_pending_peak = self.egress_pending_peak.max(self.egress_pending);
        if now.saturating_sub(self.lag_window_start_at) >= LAG_WINDOW_MS {
            self.lag_window_max_ms = 0;
            self.lag_window_start_at = now;
            self.egress_pending_peak = 0;
        }
        // Stale-ledger sweeps run before the stall checks so their
        // events are already in the ring when a same-tick stall dump
        // snapshots it.
        self.sweep_stale_rpcs(now);
        self.sweep_stale_frames(now);
        if lag >= STALL_LAG_MS {
            let mut fields = Map::new();
            fields.insert("lagMs".into(), json!(lag));
            fields.insert("pendingRpcs".into(), json!(self.pending_rpcs.len()));
            fields.insert("pendingFrames".into(), json!(self.pending_frame_count()));
            fields.insert("egressPending".into(), json!(self.egress_pending));
            self.stall_event("event_loop_stall", fields);
        }
        // Frame-due that never rendered — the notify was lost or the
        // render pass is stuck behind the stall the lag probe may have
        // just missed (e.g. stall shorter than the heartbeat gap).
        if let Some(due) = self.frame_due_since {
            let age = now.saturating_sub(due);
            let throttle_ok = match self.last_frame_stall_event_at {
                Some(last) => now.saturating_sub(last) >= STALL_EVENT_MIN_INTERVAL_MS,
                None => true,
            };
            if age >= FRAME_STALL_MS && throttle_ok {
                self.last_frame_stall_event_at = Some(now);
                let mut fields = Map::new();
                fields.insert("dueAgeMs".into(), json!(age));
                fields.insert("pendingRpcs".into(), json!(self.pending_rpcs.len()));
                self.stall_event("frame_stall", fields);
            }
        }
        if self.egress_pending > EGRESS_PENDING_WARN {
            let mut fields = Map::new();
            fields.insert("egressPending".into(), json!(self.egress_pending));
            fields.insert("peak".into(), json!(self.egress_pending_peak));
            self.stall_event("egress_queue_high", fields);
        }
        // Periodic perf dump (issue #1603 evidence): frame/input rings
        // are only counts in `dump_json`, so the cadence write is what
        // makes p50/p95/max readable after a measurement run.
        if let Some(interval) = self.perf_dump_interval_ms {
            if now.saturating_sub(self.last_perf_dump_at) >= interval {
                self.last_perf_dump_at = now;
                self.write_dump("perf");
            }
        }
    }

    /// Sweep RPCs unanswered past [`RPC_STALE_MS`] — the
    /// `noteRpcTimeout` analogue (one `rpc_stale` event per sweep,
    /// oldest-first detail capped).
    fn sweep_stale_rpcs(&mut self, now: u64) {
        let stale: Vec<(String, u64, String, String, String)> = self
            .pending_rpcs
            .iter()
            .filter(|(_, p)| now.saturating_sub(p.sent_at) >= RPC_STALE_MS)
            .map(|(id, p)| {
                (
                    id.clone(),
                    now.saturating_sub(p.sent_at),
                    p.kind.clone(),
                    p.method.clone(),
                    p.peer.clone(),
                )
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        stale.iter().for_each(|(id, _, _, _, _)| {
            self.pending_rpcs.remove(id);
        });
        let mut fields = Map::new();
        fields.insert("count".into(), json!(stale.len()));
        fields.insert(
            "oldest".into(),
            Value::Array(
                stale
                    .iter()
                    .take(5)
                    .map(|(_, age, kind, method, peer)| {
                        json!({"kind": kind, "method": method, "peer": peer, "ageMs": age})
                    })
                    .collect(),
            ),
        );
        fields.insert("pendingRpcs".into(), json!(self.pending_snapshot()));
        self.stall_event("rpc_stale", fields);
    }

    /// Sweep attach subscribes unanswered past
    /// [`SUBSCRIBE_STALE_MS`] — the pending-frame ledger's drop path.
    fn sweep_stale_frames(&mut self, now: u64) {
        // Filter on `sent_at` before cloning keys — the sweep runs every
        // heartbeat and must stay allocation-free while nothing is stale.
        let stale: Vec<((String, String), u64)> = self
            .pending_frames
            .iter()
            .flat_map(|(machine, panes)| {
                panes.iter().filter_map(move |(pane, f)| {
                    let age = now.saturating_sub(f.sent_at);
                    (age >= SUBSCRIBE_STALE_MS).then(|| ((machine.clone(), pane.clone()), age))
                })
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        for ((machine, pane), _) in &stale {
            self.note_frame_resolved(machine, pane);
        }
        let mut fields = Map::new();
        fields.insert("count".into(), json!(stale.len()));
        fields.insert(
            "oldest".into(),
            Value::Array(
                stale
                    .iter()
                    .take(5)
                    .map(|((machine, pane), age)| {
                        json!({"machine": machine, "paneId": pane, "ageMs": age})
                    })
                    .collect(),
            ),
        );
        self.stall_event("attach_stale", fields);
    }

    fn pending_snapshot(&self) -> Vec<Value> {
        let now = self.now();
        let mut pending: Vec<(&String, &PendingRpc)> = self.pending_rpcs.iter().collect();
        pending.sort_by_key(|(_, p)| p.sent_at);
        pending
            .into_iter()
            .take(PENDING_SNAPSHOT_MAX)
            .map(|(id, p)| {
                json!({
                    "id": id,
                    "kind": p.kind,
                    "method": p.method,
                    "peer": p.peer,
                    "ageMs": now.saturating_sub(p.sent_at),
                })
            })
            .collect()
    }

    fn pending_frame_snapshot(&self) -> Vec<Value> {
        let now = self.now();
        let mut pending: Vec<&PendingFrame> = self
            .pending_frames
            .values()
            .flat_map(HashMap::values)
            .collect();
        pending.sort_by_key(|f| f.sent_at);
        pending
            .into_iter()
            .take(PENDING_SNAPSHOT_MAX)
            .map(|f| {
                json!({
                    "kind": f.kind,
                    "machine": f.machine,
                    "paneId": f.pane_id,
                    "ageMs": now.saturating_sub(f.sent_at),
                })
            })
            .collect()
    }

    /* ------------------------------ dumps ------------------------------ */

    /// Stall dumps are throttled — a long stall must not turn the log
    /// into a write storm; the ring keeps full fidelity regardless.
    fn maybe_dump(&mut self, reason: &str) {
        let now = self.now();
        if let Some(last) = self.last_dump_at {
            if now.saturating_sub(last) < DUMP_MIN_INTERVAL_MS {
                return;
            }
        }
        self.write_dump(reason);
    }

    /// Append one JSON line to the dump log. Returns the path written,
    /// or `None` when no dump path is configured / the write failed
    /// (diagnostics never break the app). `dumps_written` counts
    /// attempts, not successes.
    pub fn write_dump(&mut self, reason: &str) -> Option<PathBuf> {
        self.dumps_written += 1;
        self.last_dump_at = Some(self.now());
        let path = self.dump_path.clone()?;
        let dump = self.dump_json(reason);
        let line = match serde_json::to_string(&dump) {
            Ok(line) => line,
            Err(_) => return None,
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        use std::io::Write;
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            Ok(mut f) => {
                if writeln!(f, "{line}").is_ok() {
                    Some(path)
                } else {
                    None
                }
            }
            Err(_) => None,
        }
    }

    /// Full probe state — the `diagDump()` analogue. `reason` labels
    /// the dump (`"manual"`, `"event_loop_stall"`, …).
    pub fn dump_json(&self, reason: &str) -> Value {
        let now = self.now();
        let age = |at: Option<u64>| at.map(|t| now.saturating_sub(t));
        let events: Vec<Value> = self
            .events
            .iter()
            .rev()
            .take(DUMP_EVENTS)
            .rev()
            .map(|e| {
                let mut obj = Map::new();
                obj.insert("t".into(), json!(e.t));
                obj.insert("ts".into(), json!(self.started_unix_ms.saturating_add(e.t)));
                obj.insert("kind".into(), json!(e.kind));
                for (k, v) in &e.fields {
                    obj.insert(k.clone(), v.clone());
                }
                Value::Object(obj)
            })
            .collect();
        json!({
            "now": self.unix_now(),
            "uptimeMs": now,
            "reason": reason,
            "app": crate::identity::current(),
            "pendingRpcs": self.pending_snapshot(),
            "pendingRpcCount": self.pending_rpcs.len(),
            "pendingFrames": self.pending_frame_snapshot(),
            "pendingFrameCount": self.pending_frame_count(),
            "lastNavigate": match self.last_navigate_at {
                Some(at) => json!({
                    "at": self.started_unix_ms.saturating_add(at),
                    "target": self.last_navigate_target,
                    "ageMs": now.saturating_sub(at),
                }),
                None => Value::Null,
            },
            "lastBridgeFrame": match self.last_bridge_frame_at {
                Some(at) => json!({
                    "at": self.started_unix_ms.saturating_add(at),
                    "ageMs": now.saturating_sub(at),
                }),
                None => Value::Null,
            },
            "bridgeFrameCounts": self.bridge_frame_counts,
            "lastSnapshotPush": match self.last_snapshot_push_at {
                Some(at) => json!({
                    "at": self.started_unix_ms.saturating_add(at),
                    "machine": self.last_snapshot_machine,
                    "ageMs": now.saturating_sub(at),
                }),
                None => Value::Null,
            },
            "lastRpcResultAgeMs": age(self.last_rpc_result_at),
            "eventLoopLagMs": self.lag_window_max_ms,
            "frame": {
                "renders": self.render_count,
                "lastRenderAgeMs": age(self.last_render_at),
                "lastRenderLatencyMs": self.last_render_latency_ms,
                "dueAgeMs": self.frame_due_since.map(|d| now.saturating_sub(d)),
            },
            "terminals": self.terminal_diag.clone().unwrap_or(Value::Null),
            "egressPending": self.egress_pending,
            "egressPendingPeak": self.egress_pending_peak,
            "dumpsWritten": self.dumps_written,
            // Blocked-thread stack evidence captured by the watchdog
            // while the UI thread was still stalled (issue #1288) —
            // `null` until the first capture.
            "stallCapture": self.stall_capture.lock().ok().and_then(|s| s.clone()),
            "perf": {
                "frameIntervals": self.perf.frame_intervals.len(),
                "inputLatencies": self.perf.input_latencies.len(),
                "rpcEvents": self.perf.rpc_events.len(),
                "rpcTotals": self.perf.rpc_totals,
                "samples": self.perf.samples.len(),
                "activityAt": self.perf.activity_at,
                "deliveryBytesTotal": self.perf.delivery_bytes_total,
                "attachCount": self.perf.attach_count,
                "detachCount": self.perf.detach_count,
                // p50/p95/max over the retained rings — the
                // before/after frame-time and input→paint evidence
                // (issue #1603). Counts stay alongside so a truncated
                // ring is visible.
                "frameIntervalMs": latency_summary(
                    self.perf.frame_intervals.iter().map(|(_, v)| *v),
                ),
                "inputLatencyMs": latency_summary(
                    self.perf.input_latencies.iter().map(|(_, v)| *v),
                ),
                "switchLatencyMs": latency_summary(
                    self.perf.switch_latencies.iter().map(|(_, v)| *v),
                ),
            },
            "events": events,
        })
    }
}

#[cfg(test)]
mod tests {
    //! Artificial-delay injection: a manual clock advances time and
    //! `heartbeat()`/`note_render()` turns the injected gap into stall
    //! evidence + a dump file — the issue #715 acceptance test.

    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    fn manual() -> (Forensics, Arc<AtomicU64>, PathBuf) {
        let now = Arc::new(AtomicU64::new(0));
        let clock_now = Arc::clone(&now);
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "herdr-ui-forensics-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("logs").join(DIAG_LOG_FILE);
        let f = Forensics::with_clock(
            Box::new(move || clock_now.load(Ordering::Relaxed)),
            1_700_000_000_000,
            Some(path.clone()),
        );
        (f, now, path)
    }

    fn dump_lines(path: &PathBuf) -> Vec<Value> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    #[test]
    fn ring_is_bounded() {
        let (mut f, _, _) = manual();
        for i in 0..(MAX_EVENTS + 100) {
            let mut fields = Map::new();
            fields.insert("i".into(), json!(i));
            f.push_event("test", fields);
        }
        assert_eq!(f.events.len(), MAX_EVENTS);
        // Oldest evicted: first surviving event is i=100.
        assert_eq!(f.events.front().unwrap().fields["i"], json!(100));
    }

    #[test]
    fn rpc_ledger_settles_and_stale_sweep_dumps() {
        let (mut f, now, path) = manual();
        f.note_rpc_sent("r1", "rpc", "workspace.focus", "local");
        f.note_rpc_sent("r2", "plugin_call", "git.status", "local");
        assert_eq!(f.pending_rpcs.len(), 2);
        f.note_rpc_result();
        f.note_rpc_settled("r1");
        assert_eq!(f.pending_rpcs.len(), 1);
        // Advance past RPC_STALE_MS and heartbeat → rpc_stale + dump.
        // (The same heartbeat gap also trips event_loop_stall — both
        // are stall-grade; the first maybe_dump wins the reason slot,
        // so assert on the ring contents, not the dump reason.)
        now.store(RPC_STALE_MS + HEARTBEAT_MS + 1, Ordering::Relaxed);
        f.heartbeat();
        assert!(f.pending_rpcs.is_empty());
        let dumps = dump_lines(&path);
        assert_eq!(dumps.len(), 1);
        assert!(dumps[0]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "rpc_stale"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn event_loop_stall_injects_dump() {
        let (mut f, now, path) = manual();
        f.note_bridge_frame("snapshot");
        f.note_snapshot_push("local");
        f.note_navigate("local/w1");
        // First heartbeat at t=0 (gap 0). Advance 2 s → lag ≈ 1750 ms.
        now.store(2_000, Ordering::Relaxed);
        f.heartbeat();
        let dump = f.dump_json("check");
        assert!(dump["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "event_loop_stall"));
        assert!(dump["eventLoopLagMs"].as_u64().unwrap() >= STALL_LAG_MS);
        // The stall wrote a dump line.
        let dumps = dump_lines(&path);
        assert!(!dumps.is_empty());
        assert_eq!(dumps.last().unwrap()["reason"], json!("event_loop_stall"));
        assert_eq!(dumps.last().unwrap()["dumpsWritten"].as_u64().unwrap(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn frame_due_latency_and_stall() {
        let (mut f, now, path) = manual();
        f.note_frame_due();
        // Render within bound → latency recorded, no stall.
        now.store(100, Ordering::Relaxed);
        f.note_render();
        assert_eq!(f.last_render_latency_ms, Some(100));
        // Due again, render after FRAME_STALL_MS → frame_stall.
        f.note_frame_due();
        now.store(100 + FRAME_STALL_MS + 50, Ordering::Relaxed);
        f.note_render();
        assert!(f.events.iter().any(|e| e.kind == "frame_stall"));
        // Due that never renders → heartbeat flags it (advance past
        // the per-kind throttle too).
        f.note_frame_due();
        now.store(
            now.load(Ordering::Relaxed) + FRAME_STALL_MS + STALL_EVENT_MIN_INTERVAL_MS + 10,
            Ordering::Relaxed,
        );
        f.heartbeat();
        assert!(f.events.iter().filter(|e| e.kind == "frame_stall").count() >= 2);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn attach_subscribe_ledger_resolves_and_stale_sweeps() {
        let (mut f, now, path) = manual();
        f.note_frame_sent("subscribe_terminal", "local", "w1:p1");
        f.note_frame_sent("subscribe_terminal", "local", "w1:p2");
        assert_eq!(f.pending_frame_count(), 2);
        // First terminal_data resolves p1 only.
        f.note_terminal_data("local", "w1:p1");
        assert_eq!(f.pending_frame_count(), 1);
        // p2 goes stale → attach_stale.
        now.store(SUBSCRIBE_STALE_MS + HEARTBEAT_MS + 1, Ordering::Relaxed);
        f.heartbeat();
        assert_eq!(f.pending_frame_count(), 0);
        assert!(f.events.iter().any(|e| e.kind == "attach_stale"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    /// Issue #741: `terminal_data`/`terminal_closed` for panes with no
    /// pending subscribe resolve to a no-op — the hot path must not
    /// create ledger entries (or machine buckets) for unattached panes.
    #[test]
    fn resolve_without_pending_is_noop() {
        let (mut f, _, _) = manual();
        f.note_terminal_data("local", "w9:p9");
        f.note_terminal_data("local", "w9:p9");
        f.note_terminal_closed("other", "w1:p1");
        f.note_frame_resolved("local", "w9:p9");
        assert_eq!(f.pending_frame_count(), 0);
        assert!(f.pending_frames.is_empty());
        let dump = f.dump_json("manual");
        assert_eq!(dump["pendingFrameCount"], json!(0));
        assert_eq!(
            dump["pendingFrames"].as_array().unwrap().len(),
            0,
            "no phantom pending frames in dumps"
        );
    }

    #[test]
    fn navigate_dedupes_and_counts_frames() {
        let (mut f, _, _) = manual();
        f.note_navigate("local/w1");
        f.note_navigate("local/w1");
        f.note_navigate("local/w2");
        assert_eq!(f.events.iter().filter(|e| e.kind == "navigate").count(), 2);
        f.note_bridge_frame("terminal_data");
        f.note_bridge_frame("terminal_data");
        f.note_bridge_frame("rpc_result");
        assert_eq!(f.bridge_frame_counts["terminal_data"], 2);
        assert_eq!(f.bridge_frame_counts["rpc_result"], 1);
        let dump = f.dump_json("manual");
        assert_eq!(dump["pendingRpcCount"], json!(0));
        assert!(dump["lastNavigate"]["target"] == json!("local/w2"));
    }

    #[test]
    fn dump_without_path_still_counts() {
        let f = Forensics::with_clock(Box::new(|| 0u64), 0, None);
        let mut f = f;
        assert!(f.write_dump("manual").is_none());
        assert_eq!(f.dumps_written, 1);
    }

    /* ---------------- perf-gpui counters (issue #791) ----------------- */

    #[test]
    fn perf_frame_intervals_drop_gaps_and_first_frame() {
        let (mut f, now, _p) = manual();
        f.note_render(); // t=0 — no interval yet
        now.store(16, Ordering::Relaxed);
        f.note_render(); // interval 16
        now.store(30, Ordering::Relaxed);
        f.note_render(); // interval 14
        now.store(2_000, Ordering::Relaxed);
        f.note_render(); // 1970 ms gap — dropped
        now.store(2_010, Ordering::Relaxed);
        f.note_render(); // interval 10
        let snap = f.perf_snapshot();
        let intervals: Vec<u64> = snap.frame_intervals.iter().map(|(_, d)| *d).collect();
        assert_eq!(intervals, vec![16, 14, 10]);
    }

    #[test]
    fn perf_input_latencies_flush_on_next_render() {
        let (mut f, now, _p) = manual();
        now.store(100, Ordering::Relaxed);
        f.note_input();
        now.store(105, Ordering::Relaxed);
        f.note_input();
        now.store(120, Ordering::Relaxed);
        f.note_render();
        let snap = f.perf_snapshot();
        let lats: Vec<u64> = snap.input_latencies.iter().map(|(_, l)| *l).collect();
        assert_eq!(lats, vec![20, 15]);
        // inputs mark activity — the idle window already ended
        assert_eq!(snap.activity_at, Some(100));
    }

    #[test]
    fn perf_navigate_marks_activity_once() {
        let (mut f, now, _p) = manual();
        now.store(50, Ordering::Relaxed);
        f.note_navigate("local/w1");
        now.store(80, Ordering::Relaxed);
        f.note_navigate("local/w2");
        assert_eq!(f.perf_snapshot().activity_at, Some(50));
    }

    #[test]
    fn perf_rpc_events_record_settled_methods() {
        let (mut f, now, _p) = manual();
        now.store(10, Ordering::Relaxed);
        f.note_rpc_sent("a", "rpc", "pane.list", "local");
        f.note_rpc_sent("b", "rpc", "worktree.list", "local");
        f.note_rpc_settled("a");
        f.note_rpc_settled("nonexistent"); // no event for unknown ids
        f.note_rpc_settled("b");
        let snap = f.perf_snapshot();
        let methods: Vec<&str> = snap.rpc_events.iter().map(|(_, m)| m.as_str()).collect();
        assert_eq!(methods, vec!["pane.list", "worktree.list"]);
    }

    #[test]
    fn perf_leg_windows_snapshot_counter_deltas() {
        let (mut f, now, _p) = manual();
        now.store(1_000, Ordering::Relaxed);
        f.note_delivery_bytes(100);
        f.note_attach();
        f.begin_leg_window(PerfLeg::Storm);
        now.store(2_000, Ordering::Relaxed);
        f.note_delivery_bytes(500);
        f.note_detach();
        assert!(f.end_leg_window(PerfLeg::Storm));
        // A second close is a no-op — the window was consumed.
        assert!(!f.end_leg_window(PerfLeg::Storm));
        let snap = f.perf_snapshot();
        assert_eq!(snap.leg_windows.len(), 1);
        let w = &snap.leg_windows[0];
        assert_eq!(w.leg, PerfLeg::Storm);
        assert_eq!((w.start_ms, w.end_ms), (1_000, 2_000));
        assert_eq!(
            w.end.delivery_bytes_total - w.start.delivery_bytes_total,
            500
        );
        assert_eq!(w.end.attach_count - w.start.attach_count, 0);
        assert_eq!(w.end.detach_count - w.start.detach_count, 1);
        assert!(snap.open_leg.is_none());
    }

    #[test]
    fn perf_switch_latency_records_issue_to_next_render() {
        let (mut f, now, _p) = manual();
        now.store(3_000, Ordering::Relaxed);
        f.note_switch_begin();
        now.store(3_040, Ordering::Relaxed);
        f.note_switch_begin(); // only the newest pending mark counts
        now.store(3_100, Ordering::Relaxed);
        f.note_render();
        let snap = f.perf_snapshot();
        let lats: Vec<(u64, u64)> = snap.switch_latencies.to_vec();
        assert_eq!(lats, vec![(3_100, 60)]);
    }

    #[test]
    fn perf_resource_samples_and_delivery_counters() {
        let (mut f, now, _p) = manual();
        now.store(1_000, Ordering::Relaxed);
        f.note_resource_sample(Some(100), Some(10), Some(5));
        now.store(2_000, Ordering::Relaxed);
        f.note_resource_sample(Some(110), None, Some(15));
        f.note_delivery_bytes(4_096);
        f.note_attach();
        f.note_detach();
        let snap = f.perf_snapshot();
        assert_eq!(snap.samples.len(), 2);
        assert_eq!(snap.samples[0].rss_mb, Some(100));
        assert_eq!(snap.samples[1].heap_mb, None);
        assert_eq!(snap.delivery_bytes_total, 4_096);
        assert_eq!(snap.attach_count, 1);
        assert_eq!(snap.detach_count, 1);
        // dump exposes the counters too
        let dump = f.dump_json("manual");
        assert_eq!(dump["perf"]["deliveryBytesTotal"], json!(4_096));
    }

    #[test]
    fn ime_events_record_metadata_only() {
        // #1071 review: IME forensics must never carry preedit/commit
        // text — only phase, character counts and cumulative counters.
        let (mut f, _, _p) = manual();
        f.note_ime("preedit", 5, 0);
        f.note_ime("commit", 0, 7);
        f.note_ime("cancel", 0, 0);
        f.note_ime("unexpected", 3, 4);
        let ime: Vec<_> = f.events.iter().filter(|e| e.kind == "ime").collect();
        assert_eq!(ime.len(), 4);
        for e in &ime {
            let mut keys: Vec<&str> = e.fields.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                ["ime_events", "phase", "phase_count", "preedit_chars", "text_chars"]
            );
            // `phase` is the only string field; every other value is a
            // number — no text body can ride along.
            for (k, v) in &e.fields {
                if k == "phase" {
                    assert!(v.is_string());
                } else {
                    assert!(v.is_number(), "non-numeric field {k}");
                }
            }
        }
        assert_eq!(ime[0].fields["ime_events"], json!(1));
        assert_eq!(ime[0].fields["phase_count"], json!(1));
        assert_eq!(ime[1].fields["ime_events"], json!(2));
        assert_eq!(ime[1].fields["phase_count"], json!(1));
        assert_eq!(ime[3].fields["ime_events"], json!(4));
        // The serialized dump carries no body-carrying keys either.
        let dump = serde_json::to_string(&f.dump_json("manual")).unwrap();
        assert!(!dump.contains("\"preedit\":"), "{dump}");
        assert!(!dump.contains("\"text\":"), "{dump}");
    }
}
