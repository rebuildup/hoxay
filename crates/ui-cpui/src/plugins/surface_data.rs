//! Product-side plugin surface data host (issue #1006, parent #940).
//!
//! Drives the ported surface stores (`machines.rs` and siblings) through
//! real bridge traffic — `plugin_list` discovery → `capability` →
//! `list`/`probe` `plugin_call`s — correlating `rpc_result` frames by
//! request id, exactly the chain `src/shell/plugins/platform/machines.ts`
//! `refreshMachines`/`machinesCapability` run in the Electron client.
//!
//! Frame-driven, not async: [`SurfaceDataHost::poll`] drains
//! `BridgeHost::drain_rpc_results` once per UI frame and advances each
//! surface's state machine; sends go through `send_client_frame` /
//! `plugin_call` with caller-chosen ids recorded in `pending`.
//!
//! Currently wired: `machines.surface` and `sessions.surface` (issue
//! #990 — the `sessions.ts` store chain, lazy `show` details, close/
//! fork mutations with CAS + capability gating, lifecycle prune, and
//! the `initSessions` machine-status wiring) — the pattern the
//! remaining surfaces follow (per-surface store + step enum + props
//! builder).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use herdr_bridge::plugins::{plugin_herdr_skew, PluginListEntry};
use serde_json::{json, Map, Value};

use crate::bridge_host::{BridgeHost, PluginCallSpec, RpcResultFrame};
use crate::git::{
    classify_git_error, git_capability_from_doc, git_diff_from_doc, git_files_from_doc,
    git_pr_status_args, git_pr_status_from_doc, git_status_from_doc, push_option, supports,
    GitClassified, GitDiffFormat, GitDiffResult, GitFilesResult, GitPrStatusResult,
    GitStatusReport, GitStatusState, GitStore, GIT_PLUGIN_ID, GIT_REMOTE_TIMEOUT_MS,
};
use crate::project_scripts::{
    project_scripts_list_args, project_scripts_list_from_doc,
    projects_list_args,
    projects_list_from_doc, ProjectScript, ProjectSummary, PROJECTS_PLUGIN_ID,
};
use crate::checkpoints::{
    checkpoints_list_args, checkpoints_list_from_doc, CheckpointEntry, CheckpointsListOpts,
    CHECKPOINTS_PLUGIN_ID,
};
use crate::machines::{
    capability_ok, classify_machines_error, error_text, machines_capability_from_doc,
    machines_list_args, machines_list_from_doc, machines_probe_args, machines_probe_from_doc,
    MachinesMachineState, MachinesMachineStatus, MachinesStore, MachinesSurfaceState,
    MACHINES_PLUGIN_ID,
};
use crate::mcp::{
    capability_ok as mcp_capability_ok, classify_mcp_error, mcp_capability_from_doc,
    McpMachineStatus, McpStore, McpUnavailableReason, MCP_PLUGIN_ID,
};
use crate::router::Router;
use crate::sessions::{
    classify_sessions_error, describe_sessions_error, resolve_session_binding_target,
    session_show_args, sessions_capability_from_doc, sessions_close_args, sessions_fork_args,
    sessions_list_args, sessions_list_from_doc, sessions_supports_mutation, SessionDetail,
    SessionDetailState, SessionsDialog, SessionsMachineStatus, SessionsStore,
    SESSIONS_CONTRACT_PREFIX, SESSIONS_PLUGIN_ID,
};
use crate::automations::{
    bad_output as automations_bad_output, automations_list_args, automations_list_from_doc,
    capability_ok as automations_capability_ok, classify_automations_error,
    AutomationsMachineStatus, AutomationsStore,
    AutomationsUnavailableReason, AUTOMATIONS_PLUGIN_ID, };
use crate::conversations::{
    capability_ok as conversations_capability_ok, classify_conversations_error,
    error_text as conversations_error_text,
    sessions_args, sessions_from_doc, ConversationsMachineStatus, ConversationsStore, ConversationsUnavailableReason, CONVERSATIONS_PLUGIN_ID,
    };
use crate::usage::{
    capability_ok as usage_capability_ok, classify_usage_error, describe_usage_error,
    quota_args, quota_from_doc, QuotaArgs, UsageMachineStatus, UsageStore,
    UsageUnavailableReason, USAGE_PLUGIN_ID,
};
use protocol_codec::{SessionSnapshot};

/// Capture-harness readiness hook (#1015): when
/// `HOXAY_CPUI_SURFACE_READY_FILE` is set, the first surface props
/// build that reports a non-`loading` status creates the file so
/// `scripts/capture/cpui.sh` can wait for the right-panel surface
/// to settle instead of racing the fixed settle sleep. Diagnostics
/// only — never affects rendering; a no-op when the env var is unset.
fn note_surface_settled() {
    static READY_FILE: OnceLock<Option<String>> = OnceLock::new();
    static WROTE: AtomicBool = AtomicBool::new(false);
    let Some(path) = READY_FILE
        .get_or_init(|| std::env::var("HOXAY_CPUI_SURFACE_READY_FILE").ok())
        .as_deref()
    else {
        return;
    };
    if WROTE.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::fs::write(path, b"settled\n");
}

/// Capture-harness state record (#1015 fail-closed evidence): the
/// marker file only proves *a* surface settled; the acceptance
/// manifest needs *which* surface on *which* machine reached *which*
/// terminal status (`ready` content vs `unavailable` error vs still
/// `loading`) so a same-state pair can be classified valid/invalid
/// instead of warned. Each record also carries `observations` — the
/// number of props builds that produced that exact state — so the
/// manifest evidences the terminal state persisted across rendered
/// frames rather than being a single transient frame.
///
/// The file is rewritten (not appended) on each new distinct state
/// and every 30 observations of an existing one, so the final snapshot
/// is current to ~0.5s at 60fps. JSONL under
/// `HOXAY_CPUI_SURFACE_STATE_FILE`. Diagnostics only — a no-op when
/// the env var is unset, and never affects rendering.
fn note_surface_state(surface: &str, machine: &str, status: &Value) {
    static STATE_FILE: OnceLock<Option<String>> = OnceLock::new();
    let Some(path) = STATE_FILE
        .get_or_init(|| std::env::var("HOXAY_CPUI_SURFACE_STATE_FILE").ok())
        .as_deref()
    else {
        return;
    };
    let kind = status.get("kind").and_then(Value::as_str).unwrap_or("unknown");
    if kind == "loading" {
        return;
    }
    // `detail` is deliberately omitted: it can carry local paths, and
    // this file is copied into the committed evidence tree. Surface,
    // machine, kind, reason, contract and version are the pairing
    // contract; full detail stays in the (uncommitted) app log.
    let mut record = json!({
        "surface": surface,
        "machine": machine,
        "kind": kind,
        "reason": status.get("reason").cloned().unwrap_or(Value::Null),
    });
    if kind == "ready" {
        record["contract"] = status.get("contract").cloned().unwrap_or(Value::Null);
        record["version"] = status.get("version").cloned().unwrap_or(Value::Null);
    }
    // Props rebuild every frame — count observations per distinct
    // terminal state instead of recording once per frame.
    static SEEN: OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> =
        OnceLock::new();
    let key = record.to_string();
    let mut seen = SEEN.get_or_init(Default::default).lock().unwrap();
    let count = seen.entry(key.clone()).or_insert(0);
    let is_new = *count == 0;
    *count += 1;
    let count = *count;
    if !is_new && !count.is_multiple_of(30) {
        return;
    }
    let mut lines: Vec<String> = seen
        .iter()
        .map(|(k, n)| {
            let mut v: Value = serde_json::from_str(k).unwrap_or(Value::Null);
            v["observations"] = json!(n);
            v.to_string()
        })
        .collect();
    lines.sort();
    drop(seen);
    let _ = std::fs::write(path, lines.join("\n") + "\n");
}

/// One in-flight bridge call awaiting its `rpc_result`.
#[derive(Debug)]
enum PendingCall {
    /// `plugin_list` step of the machines refresh chain.
    MachinesPluginList { machine: String },
    /// `capability` step — follows a successful plugin_list gate.
    MachinesCapability { machine: String },
    /// `list` step — terminal read of the refresh chain.
    MachinesList { machine: String },
    /// None is the explicit `probe --all` action, never a missing row id.
    MachinesProbe {
        machine: String,
        selector: Option<String>,
    },
    /// `plugin_list` step of the sessions refresh chain (#990).
    SessionsPluginList { machine: String },
    /// `capability` step — follows a successful plugin_list gate.
    SessionsCapability { machine: String },
    /// `list` step — terminal read of the sessions refresh chain.
    SessionsList { machine: String },
    /// Lazy `show` for one expanded session row.
    SessionsShow { machine: String, session_id: String },
    /// `close`/`fork` mutation awaiting its verdict — the dialog's
    /// busy flag clears and success/error/conflict lands here.
    SessionsMutation {
        machine: String,
        session_id: String,
        command: &'static str,
    },
    /// `pane.process_info` for an `agent-details` surface.
    AgentDetailsProcess { key: String },
    /// `agent.explain` for an `agent-details` surface.
    AgentDetailsExplain { key: String },
    /// `agent.read` (30 lines) for an `agent-details` surface.
    AgentDetailsRead { key: String },
    /// `status` read for the context card's Version Control slice —
    /// the `useGitStatus` 15 s TTL path, deduped per pane.
    /// `plugin_list` step of the conversations refresh chain.
    ConversationsPluginList { machine: String },
    /// `capability` step — follows a successful plugin_list gate.
    ConversationsCapability { machine: String },
    /// `sessions` step — terminal read; contract/version ride the
    /// frame for `apply_ready`.
    ConversationsSessions {
        machine: String,
        contract: String,
        version: String,
    },
    /// `plugin_list` step of the mcp refresh chain.
    McpPluginList { machine: String },
    /// `capability` step — follows a successful plugin_list gate.
    McpCapability { machine: String },
    /// `plugin_list` step of the usage refresh chain.
    UsagePluginList { machine: String },
    /// `capability` step — follows a successful plugin_list gate.
    UsageCapability { machine: String },
    /// Terminal read of the usage refresh chain.
    UsageQuota {
        machine: String,
        contract: String,
        version: String,
    },
    /// `plugin_list` step of the automations refresh chain.
    AutomationsPluginList { machine: String },
    /// `capability` step — follows a successful plugin_list gate.
    AutomationsCapability { machine: String },
    /// Terminal read of the automations refresh chain.
    AutomationsList {
        machine: String,
        contract: String,
        version: String,
    },
    CardGitStatus { machine: String, pane_id: String },
    /// `capability` probe for the git surface's command gate —
    /// per machine, cached on the shared [`GitStore`].
    GitCapability { machine: String },
    /// `status` read for an open `git` (Source Control) surface —
    /// same [`GitStore`] slot the context card reads.
    GitStatus { machine: String, pane_id: String },
    /// `files` listing for an open `git` surface.
    GitFiles { machine: String, pane_id: String },
    /// `diff` read for the surface's selected file.
    GitDiff {
        machine: String,
        pane_id: String,
        key: String,
        staged: bool,
    },
    /// One TTL-cached context-card slice read (`sliceCache` port,
    /// issue #567): `pr:{pane}` / `projects` / `scripts:{project}:{root}`
    /// / `checkpoints:{root}`.
    CardSlice {
        machine: String,
        kind: CardSliceKind,
        key: String,
    },
}

impl PendingCall {
    fn machines_host(&self) -> Option<&str> {
        match self {
            Self::MachinesPluginList { machine }
            | Self::MachinesCapability { machine }
            | Self::MachinesList { machine }
            | Self::MachinesProbe { machine, .. } => Some(machine),
            _ => None,
        }
    }
}

/// Which `sliceCache` entry a [`PendingCall::CardSlice`] settles —
/// the parser each response routes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardSliceKind {
    Pr,
    Projects,
    Scripts,
    Checkpoints,
}

/// `SliceResult` — per-key card slice state; a missing map entry is
/// the canonical `loading` kind. Ready variants carry the same inner
/// payload the TS `useSlice` fetchers return (`result.projects` /
/// `result.scripts` / `result.checkpoints` / the whole pr result).
#[derive(Debug, Clone)]
enum CardSliceState {
    ReadyPr(Box<GitPrStatusResult>),
    ReadyProjects(Vec<ProjectSummary>),
    ReadyScripts(Vec<ProjectScript>),
    ReadyCheckpoints(Vec<CheckpointEntry>),
    /// `unavailable` — the detail string the TS `SliceResult` carries
    /// (the card hides non-ready slices like the canonical `show`
    /// gates; retained for parity with `SliceResult`).
    #[allow(dead_code)]
    Unavailable(String),
}

/// `SliceCacheEntry` — slice plus its `Date.now()` stamp.
#[derive(Debug, Clone)]
struct CardSliceEntry {
    state: CardSliceState,
    at: u64,
}

/// `usePaneDiagnostics` slot for one `agent-details:{pane}` surface
/// (issue #390 hook, #922 surface) — the four fetch results plus the
/// issued flags. The canonical effect fires once per
/// `(paneId, machine, isAgent)` dependency change; the surface stays
/// mounted while open, so results persist until the dep flips.
#[derive(Debug, Default)]
pub struct AgentDetailsDiag {
    /// `pane.process_info` doc (`process_info` field) once resolved.
    pub process_info: Option<Value>,
    /// `pane.process_info` failure message — the independent failure
    /// arm the TSX renders as `process info unavailable: …`.
    pub process_error: Option<String>,
    /// `agent.explain` scalar entries (`String(value)` semantics).
    pub explain: Vec<(String, String)>,
    /// `agent.read` recent output (`read.text`).
    pub recent_output: Option<String>,
    /// `agent.read` `truncated` flag.
    pub output_truncated: bool,
    /// `isAgent` the fetch ran for — a flip re-issues like the
    /// canonical effect deps.
    is_agent: Option<bool>,
    /// Which of the three RPCs already went out.
    issued_process: bool,
    issued_explain: bool,
    issued_read: bool,
}

/// Diagnostics map key — `"{machine}\n{pane_id}"`, one slot per open
/// agent-details surface.
pub fn agent_details_key(machine: &str, pane_id: &str) -> String {
    format!("{machine}\n{pane_id}")
}









/// Surface-local UI state for the sessions surface — the component's
/// `useState` slots (`expandedId`, the pinned mutation dialog), keyed
/// by right-panel scope so sibling scopes keep independent state.
#[derive(Debug, Default)]
pub struct SessionsUiState {
    /// `expandedId` — the one expanded session row (`null` collapsed).
    pub expanded_id: Option<String>,
    /// `dialog` — `"fork" | "close" | null`; open only inside the
    /// expanded detail on the Web leg.
    pub dialog: Option<SessionsDialog>,
    /// The surface's local `refreshing` useState — set by the manual
    /// Refresh button, cleared when the chain settles (snapshot-push
    /// refreshes do not raise it, matching the TS callback scope).
    pub refreshing: bool,
}

/// `HOXAY_CPUI_SESSIONS_DRIVE` modes — the scripted mutation proof the
/// #990 issue asks for on real hardware. Each mode walks the same
/// `sessions_action` click path a pointer would, then writes a JSON
/// verdict file the run can collect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionsDriveMode {
    /// Expand → Fork dialog → submit; expects success.
    Fork,
    /// Expand → Close dialog → submit; expects success.
    Close,
    /// Expand → out-of-band `observe` bumps the revision → Close
    /// dialog → submit; expects the `stale_revision` conflict arm.
    CloseStale,
}

/// Scripted-drive progress — one frame-tick state machine. The
/// synthetic `click:*` records go through `MountCx.events` so the
/// ordinary right-panel drain routes them exactly like real input.
#[derive(Debug)]
struct SessionsDrive {
    mode: SessionsDriveMode,
    session_id: Option<String>,
    /// 0 pick+expand, 1 wait detail, 2 bump/settle, 3 open dialog,
    /// 4 submit, 5 await verdict, 6 done.
    step: u8,
    /// Frames to wait inside the current step.
    wait: u16,
    /// Step 5 saw the submitted dialog latch `busy` — distinguishes a
    /// routed submit (success clears the dialog) from events that
    /// never reached `sessions_action`.
    saw_busy: bool,
    done: bool,
}

impl SessionsDrive {
    fn new(mode: SessionsDriveMode) -> Self {
        Self {
            mode,
            session_id: None,
            step: 0,
            wait: 0,
            saw_busy: false,
            done: false,
        }
    }
}

/// Parse `HOXAY_CPUI_SESSIONS_DRIVE` once — unset/unknown disables.
fn sessions_drive_mode() -> Option<SessionsDriveMode> {
    static MODE: std::sync::OnceLock<Option<SessionsDriveMode>> = std::sync::OnceLock::new();
    *MODE.get_or_init(
        || match std::env::var("HOXAY_CPUI_SESSIONS_DRIVE").as_deref() {
            Ok("fork") => Some(SessionsDriveMode::Fork),
            Ok("close") => Some(SessionsDriveMode::Close),
            Ok("close-stale") => Some(SessionsDriveMode::CloseStale),
            _ => None,
        },
    )
}

/// Contract verdict carried between the capability and list steps —
/// `apply_list`/`apply_list_error` need the ready pair back.
#[derive(Debug, Clone)]
struct MachinesFlow {
    list_id: String,
    contract: String,
    version: String,
}

/// A registry id can be reassigned to another endpoint. Labels, versions
/// and connection status changes alone do not change the inventory owner.
struct MachinesEndpoint {
    kind: Option<String>,
    target: Option<String>,
    session: Option<String>,
}

/// Sessions-surface interaction context — `(machine, scope)` plus the
/// held snapshot, router and current machine carried as one unit so
/// the action/open helpers stay under the argument limit.
pub struct SessionsTarget<'a> {
    pub machine: &'a str,
    pub scope: &'a str,
    pub snapshot: Option<&'a SessionSnapshot>,
    pub router: &'a mut Router,
    pub current_machine: &'a str,
}

/* ---------------------- Source Control surface (#1753) ----------------- */

/// `files`/`diff` fetch slot — the TS section components' `useState`
/// triple (`result`/`error`/`loading`) plus the fetch stamp the
/// TTL checks read.
#[derive(Debug, Clone)]
pub enum GitFetchState<T> {
    Loading,
    Ready(T),
    /// `gitErrorText` input — the classified failure; the component
    /// formats it (single label source lives there).
    Failed(GitClassified),
}

#[derive(Debug, Clone)]
pub struct GitFetchSlot<T> {
    pub state: GitFetchState<T>,
    pub fetched_at: u64,
}

/// The surface's selected file — `staged` picks the diff side the
/// way the canonical `ChangesSection` does (staged group → `--staged`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileSelection {
    pub path: String,
    pub staged: bool,
}

/// `files` listing TTL — same cadence as the status read; an external
/// edit surfaces on the next window or on the explicit Refresh.
pub const GIT_FILES_TTL_MS: u64 = 15_000;
/// `diff` TTL — diffs are large, so they refetch on the same cadence
/// as the listing rather than every frame.
pub const GIT_DIFF_TTL_MS: u64 = 15_000;
/// `diff --max-bytes` — the canonical `DiffBody` cap (512 KiB).
pub const GIT_DIFF_MAX_BYTES: u64 = 512 * 1024;

/// `{machine}\n{pane}\n{staged}\n{path}` — diff slots are keyed by the
/// full request identity so a same-named pane on another machine or a
/// different staged side never shares a result.
fn git_diff_key(machine: &str, pane_id: &str, staged: bool, path: &str) -> String {
    format!(
        "{}\n{}\n{}\n{}",
        machine,
        pane_id,
        if staged { "staged" } else { "unstaged" },
        path
    )
}

/// `gitErrorText`'s classified failure → the props JSON the component
/// formats (`{kind, reason|code, detail}`).
fn git_classified_prop(c: &GitClassified) -> Value {
    match c {
        GitClassified::Unavailable { reason, detail } => json!({
            "kind": "unavailable",
            "reason": reason.as_str(),
            "detail": detail,
        }),
        GitClassified::RepoError {
            code, detail, ..
        } => json!({
            "kind": "repo_error",
            "code": code,
            "detail": detail,
        }),
    }
}

/// `plugin_call` failure → [`GitClassified`] for the files/diff slots
/// (`classifyGitError`, never `classifyForgeError` — these are plain
/// git reads).
fn git_call_classified(frame: &RpcResultFrame) -> GitClassified {
    let (code, detail) = rpc_error_parts(frame);
    let fields = frame.error.as_ref().and_then(|e| e.get("fields")).cloned();
    classify_git_error(&code, &detail, fields)
}

/// All product surface data. One instance lives on `ProductApp`;
/// `poll` runs once per frame before render.
#[derive(Default)]
pub struct SurfaceDataHost {
    machines: MachinesStore,
    machines_endpoints: HashMap<String, MachinesEndpoint>,
    /// `MachinesSurfaceState` per host machine — the surface-local
    /// useState slots (probing_all, row probes).
    machines_ui: HashMap<String, MachinesSurfaceState>,
    /// Machines refresh chains in flight (capability→list contract
    /// verdict stashed for the list step).
    machines_flow: HashMap<String, MachinesFlow>,
    /// Successful probes stay busy until the list reads their saved metadata.
    machines_readback: HashMap<String, Vec<Option<String>>>,
    /// request id → pending call.
    pending: HashMap<String, PendingCall>,
    next_id: u64,
    /// Sessions store — the `sessions.ts` state layer (#990).
    sessions: SessionsStore,
    /// Env-gated scripted drive for live-device proof (#990) —
    /// `HOXAY_CPUI_SESSIONS_DRIVE`; `None` in normal runs.
    sessions_drive: Option<SessionsDrive>,
    /// Sessions `capability`→`list` contract verdict stashed between
    /// steps (the `MachinesFlow` analog).
    sessions_flow: HashMap<String, (String, String)>,
    /// Sessions surface UI state per right-panel scope.
    sessions_ui: HashMap<String, SessionsUiState>,
    /// Last seen `MachineInfo.status` per machine — the
    /// `onMachineStatus` online-transition detector for the sessions
    /// lifecycle wiring (`initSessions`).
    sessions_status: HashMap<String, String>,
    /// `now_ms` from the latest `poll` — mutation results need a
    /// timestamp for the post-mutation `refreshSessions` stamp.
    frame_now_ms: u64,
    /// `usePaneDiagnostics` slots for open `agent-details` surfaces,
    /// keyed by [`agent_details_key`].
    agent_details: HashMap<String, AgentDetailsDiag>,
    /// `WorktreesSurface` UI state per right-panel scope.
    /// MCP diagnostics store (`mcp.ts` port, issue #454) — plugin
    /// discovery → `capability` document per machine.
    mcp: McpStore,
    /// Machines with a user-initiated refresh in flight — the
    /// surface's `refreshing` prop (canonical local `useState`,
    /// distinct from the store's own inflight dedup).
    mcp_refreshing: HashSet<String>,
    /// Last seen `MachineInfo.status` per machine for the mcp
    /// lifecycle wiring (`initMcp` online-transition arm).
    mcp_status: HashMap<String, String>,
    /// Usage store (`usage.ts` port) — plugin discovery → capability →
    /// `quota` per machine, 15s snapshot-refresh throttle (#422).
    usage: UsageStore,
    /// Open `UsageSurface` dialogs per machine — filter text,
    /// dimension, capability probe and the three lazy section slots
    /// (`UsageDialog` port).
    /// Machines with a user-initiated usage refresh in flight — the
    /// surface's `refreshing` prop.
    usage_refreshing: HashSet<String>,
    /// Last seen `MachineInfo.status` per machine for the usage
    /// lifecycle wiring (`initUsage` online-transition arm).
    usage_status: HashMap<String, String>,
    /// Automations store (`automations.ts` port) — plugin discovery →
    /// capability → `list` per machine, 15s snapshot-refresh throttle.
    automations: AutomationsStore,
    /// Open `AutomationsSurface` dialogs per machine — capability
    /// probe, expansion + lazy runs, pending confirm, busy flags
    /// (`AutomationsDialog` port).
    /// Machines with a user-initiated automations refresh in flight —
    /// the surface's `refreshing` prop.
    automations_refreshing: HashSet<String>,
    /// Last seen `MachineInfo.status` per machine for the automations
    /// lifecycle wiring (`initAutomations` online-transition arm).
    automations_status: HashMap<String, String>,
    /// `pushNotice` queue — mutation/reconcile outcomes drain into the
    /// shell toast pipeline once per frame.
    /// Conversations store (`conversations.ts` port) — plugin discovery
    /// → capability → `sessions` per machine, 15 s snapshot throttle.
    conversations: ConversationsStore,
    /// Open `ConversationsSurface` dialogs per machine — expansion,
    /// paged histories, search, `show` slots, index busy
    /// (`ConversationsDialog` port).
    /// Machines with a user-initiated conversations refresh in flight —
    /// the surface's `refreshing` prop.
    conversations_refreshing: HashSet<String>,
    /// Last seen `MachineInfo.status` per machine for the conversations
    /// lifecycle wiring (`initConversations` online-transition arm).
    conversations_status: HashMap<String, String>,
    /// `pushNotice` queue — `Index now` outcomes.
    /// Secrets store (`secrets.ts` port) — plugin discovery →
    /// `capability` per machine; the capability document IS the read.
    /// `secretsCapability`'s 30 s/10 s TTL cache — the probe path is
    /// unused by the surface today (the refresh chain reads
    /// capability inline) but the port keeps parity for future
    /// consumers.
    #[allow(dead_code)]
    /// Open `SecretsSurface` dialogs per machine — selection,
    /// provider probe, resolve report, mutation form + pending
    /// confirm (`SecretsDialog` port of the four section
    /// components' `useState` slots).
    /// Last seen `MachineInfo.status` per machine for the secrets
    /// lifecycle wiring (`initSecrets` online-transition arm).
    /// `initSecrets`' `scheduleRefresh` debounce — last delivered
    /// `snapshot_seq` and the 800 ms quiet deadline after which every
    /// known machine revalidates (the TS `onSnapshot` timer port).
    /// Projects surface state per machine (`ProjectsSurface` +
    /// section `useState` port, issue #252 surface wiring).
    /// `projectsCapability`'s 30 s/10 s TTL cache + inflight dedup —
    /// the shared `ProjectsCapabilityCache` (`project_scripts.rs`).
    /// `pushNotice` queue — projects mutation/discover outcomes.
    /// Project-scripts surface state per machine
    /// (`ProjectScriptsSurface` + section `useState` port).
    /// `pushNotice` queue — scripts run/stop outcomes.
    /// `useGitStatus` store (`git.ts` port) — the context card's
    /// Version Control status slice; the git surface driver reuses it
    /// when that surface lands.
    git: GitStore,
    /// Pane keys (`{machine}\n{pane}`) with a `status` read in flight —
    /// the `refreshGitStatus` `inflight` dedupe.
    card_git_inflight: HashSet<String>,
    /// Source Control surface state (issue #1753) — the `git.ts`
    /// surface driver's `files`/`diff` fetch slots plus the
    /// surface-local selection (`useState` stand-in), all keyed by
    /// `{machine}\n{pane}` so same-named panes on other machines
    /// never share data.
    git_surface_files: HashMap<String, GitFetchSlot<GitFilesResult>>,
    /// `diff` slots keyed `{machine}\n{pane}\n{staged}\n{path}` —
    /// one live result per open selection, like the TS `DiffBody`
    /// `useState`.
    git_surface_diffs: HashMap<String, GitFetchSlot<GitDiffResult>>,
    /// Selected file per `{machine}\n{pane}` — `null` shows the
    /// change list, `Some` opens that file's diff (the surface's
    /// drill-in navigation state).
    git_surface_sel: HashMap<String, Option<GitFileSelection>>,
    /// In-flight dedupe sets mirroring the TS `inflight` maps.
    git_status_inflight: HashSet<String>,
    git_capability_inflight: HashSet<String>,
    git_files_inflight: HashSet<String>,
    git_diff_inflight: HashSet<String>,
    /// `sliceCache` entries for the card's plugin slices —
    /// `sliceCacheKey(machine, key)` → slice + stamp.
    card_slices: HashMap<String, CardSliceEntry>,
    /// Slice keys with an rpc in flight — `sliceInflight` dedupe.
    card_inflight: HashSet<String>,
    /// `busyScript` — script names with a `scripts run` in flight,
    /// keyed `{scope}\n{project_id}\n{name}`.
    /// `pushNotice` queue — `runScript` outcomes.
    card_notices: Vec<AutomationsNotice>,
}

/// One queued `pushNotice` — `(kind, title, body)`; the shell maps
/// `kind` onto `NoticeKind` (`info`/`error` only — automations never
/// pushes attention notices).
pub type AutomationsNotice = (&'static str, String, Option<String>);

impl SurfaceDataHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read access to the automations store — the context card's
    /// store-backed slice (`useAutomationsState`).
    pub fn automations(&self) -> &AutomationsStore {
        &self.automations
    }

    /// Read access to the conversations store — the context card's
    /// past-sessions slice (`useConversationsState`).
    pub fn conversations(&self) -> &ConversationsStore {
        &self.conversations
    }

    /// Read access to the usage store — the context card's quota
    /// slice (`useUsageState`).
    pub fn usage(&self) -> &UsageStore {
        &self.usage
    }

    fn call_id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("surf-{prefix}-{}", self.next_id)
    }

    /* ------------------------- per-frame pump ------------------------ */

    /// Drain rpc_results and advance surface state machines. Call once
    /// per frame after `bridge.poll()`. Frames this host did not claim
    /// (no matching `pending` entry — `lnk-` pane links, `wt-` worktree
    /// fetches, `ui-` fire-and-forget calls) pass through untouched for
    /// the other per-frame consumers to filter by prefix.
    pub fn poll(
        &mut self,
        bridge: &mut BridgeHost,
        passthrough: &mut Vec<RpcResultFrame>,
        now_ms: u64,
    ) {
        self.frame_now_ms = now_ms;
        self.prune_machines(bridge);
        for frame in bridge.drain_rpc_results() {
            if !self.pending.contains_key(&frame.id) {
                passthrough.push(frame);
                continue;
            }
            self.handle_rpc_result(&frame, bridge);
        }
    }

    /// Invalidate old ids before accepting any queued replies. The request
    /// counter never resets, including when the same registry id reappears.
    fn prune_machines(&mut self, bridge: &BridgeHost) {
        let previous = self.machines_endpoints.len();
        self.machines_endpoints.retain(|id, endpoint| {
            let keep = bridge.machines.iter().any(|info| {
                info.id.as_ref() == Some(id)
                    && info.enabled != Some(false)
                    && info.kind == endpoint.kind
                    && info.target == endpoint.target
                    && info.session == endpoint.session
            });
            if !keep {
                self.machines.remove_machine(id);
                self.machines_ui.remove(id);
                self.machines_flow.remove(id);
                self.machines_readback.remove(id);
            }
            keep
        });
        if self.machines_endpoints.len() != previous {
            self.pending.retain(|_, call| {
                call.machines_host()
                    .is_none_or(|id| self.machines_endpoints.contains_key(id))
            });
        }
    }

    /// Ensure the machines surface for `machine` has fresh data —
    /// the TS surface's mount effect: refresh when due and not already
    /// in flight.
    pub fn ensure_machines(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if self.machines.refresh_due(machine, now_ms) {
            self.refresh_machines_now(bridge, machine, now_ms);
        }
    }

    /// Explicit refresh and post-probe reads bypass the mount TTL, not
    /// the per-host in-flight guard. Always stamp the real frame time.
    fn refresh_machines_now(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        // A stale workspace route can still mount its panel after removal.
        let Some(info) = bridge
            .machines
            .iter()
            .find(|info| info.id.as_deref() == Some(machine) && info.enabled != Some(false))
        else {
            return;
        };
        if !self.machines.begin_refresh(machine, now_ms) {
            return;
        }
        self.machines_endpoints
            .entry(machine.to_owned())
            .or_insert_with(|| MachinesEndpoint {
                kind: info.kind.clone(),
                target: info.target.clone(),
                session: info.session.clone(),
            });
        let id = self.call_id("machines-list");
        self.pending.insert(
            id.clone(),
            PendingCall::MachinesPluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        if let Err(error) = bridge.send_client_frame(frame) {
            self.machines_send_failed(machine, &id, error);
        }
    }

    /// A codec refusal never queues an rpc_result, so settle it here.
    fn machines_send_failed(&mut self, machine: &str, id: &str, error: String) {
        self.pending.remove(id);
        if let Some(flow) = self.machines_flow.remove(machine) {
            self.machines
                .apply_list_error(machine, flow.contract, flow.version, error);
            self.machines.end_refresh(machine);
        } else {
            self.machines
                .apply_refresh_failed(machine, "plugin_error", &error);
        }
        self.finish_machines_readback(machine);
    }

    /// `MachinesSurfaceState` for the surface's host machine.
    pub fn machines_ui(&mut self, machine: &str) -> &mut MachinesSurfaceState {
        self.machines_ui
            .entry(machine.to_string())
            .or_insert_with(|| MachinesSurfaceState::new(machine))
    }

    /// Store row for props building (read-only view).
    pub fn machines_state(&self, machine: &str) -> MachinesMachineState {
        self.machines.state_or_loading(machine)
    }

    /// `refreshing` prop — a refresh chain is in flight for `machine`.
    pub fn machines_refreshing(&self, machine: &str) -> bool {
        self.machines.is_refreshing(machine)
    }

    /// User actions from the rendered surface's click events.
    /// `click:Refresh machines` re-runs the chain; `click:Probe all`
    /// and row `click:Probe` issue live probes.
    pub fn machines_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        event: &str,
        now_ms: u64,
    ) {
        match event {
            "click:Refresh machines" if !self.machines.is_refreshing(machine) => {
                bridge.hub().plugins().invalidate(machine);
                self.refresh_machines_now(bridge, machine, now_ms);
            }
            "click:Probe all" => self.start_machines_probe(bridge, machine, None),
            // Row probes carry the saved-machine id via the button's
            // `eventId` (`click:Probe:{id}`); the accessible name stays
            // "Probe"/"Probing…".
            e if e.starts_with("click:Probe:") => {
                let selector = &e["click:Probe:".len()..];
                if !selector.is_empty() && selector != "--all" {
                    self.start_machines_probe(bridge, machine, Some(selector));
                }
            }
            _ => {}
        }
    }

    fn start_machines_probe(&mut self, bridge: &BridgeHost, machine: &str, selector: Option<&str>) {
        let Some(list) = self.machines.state(machine).and_then(|s| s.list.as_ref()) else {
            return;
        };
        if list.machines.is_empty()
            || selector.is_some_and(|id| !list.machines.iter().any(|item| item.machine.id == id))
        {
            return;
        }
        let ui = self.machines_ui(machine);
        // A bulk probe includes every row. Independent rows may still
        // run concurrently, but never overlap a bulk probe or readback.
        if ui.probing_all || (selector.is_none() && ui.busy()) {
            return;
        }
        let prefix = if let Some(id) = selector {
            let row = ui.row_probe(id);
            if row.busy {
                return;
            }
            row.busy = true;
            row.error = None;
            "machines-probe-row"
        } else {
            ui.probing_all = true;
            ui.probe_error = None;
            "machines-probe"
        };
        let id = self.call_id(prefix);
        if let Err(error) = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: MACHINES_PLUGIN_ID.to_owned(),
                command: "probe".to_owned(),
                args: machines_probe_args(selector),
                stdin: None,
                timeout_ms: Some(crate::machines::PROBE_TIMEOUT_MS),
            },
            &id,
        ) {
            self.finish_machines_probe(machine, selector, Some(error));
            return;
        }
        self.pending.insert(
            id,
            PendingCall::MachinesProbe {
                machine: machine.to_owned(),
                selector: selector.map(str::to_owned),
            },
        );
    }

    /* ------------------------- rpc_result routing -------------------- */

    fn handle_rpc_result(&mut self, frame: &RpcResultFrame, bridge: &BridgeHost) {
        // Do not consume the real pending request on a wrong-host reply.
        if self
            .pending
            .get(&frame.id)
            .and_then(PendingCall::machines_host)
            .is_some_and(|host| host != frame.machine.as_str())
        {
            return;
        }
        let Some(pending) = self.pending.remove(&frame.id) else {
            return;
        };
        match pending {
            PendingCall::MachinesPluginList { machine } => {
                self.machines_plugin_list_result(&machine, frame, bridge);
                self.finish_machines_readback(&machine);
            }
            PendingCall::MachinesCapability { machine } => {
                self.machines_capability_result(&machine, frame, bridge);
                self.finish_machines_readback(&machine);
            }
            PendingCall::MachinesList { machine } => {
                self.machines_list_result(&machine, frame);
                self.finish_machines_readback(&machine);
            }
            PendingCall::MachinesProbe { machine, selector } => {
                self.machines_probe_result(&machine, selector, frame, bridge);
            }
            PendingCall::SessionsPluginList { machine } => {
                self.sessions_plugin_list_result(&machine, frame, bridge);
            }
            PendingCall::SessionsCapability { machine } => {
                self.sessions_capability_result(&machine, frame, bridge);
            }
            PendingCall::SessionsList { machine } => {
                self.sessions_list_result(&machine, frame);
            }
            PendingCall::SessionsShow {
                machine,
                session_id,
            } => {
                self.sessions_show_result(&machine, &session_id, frame);
            }
            PendingCall::SessionsMutation {
                machine,
                session_id,
                command,
            } => {
                self.sessions_mutation_result(&machine, &session_id, command, frame, bridge);
            }
            PendingCall::AgentDetailsProcess { key } => {
                self.agent_details_process_result(&key, frame);
            }
            PendingCall::AgentDetailsExplain { key } => {
                self.agent_details_explain_result(&key, frame);
            }
            PendingCall::AgentDetailsRead { key } => {
                self.agent_details_read_result(&key, frame);
            }
            PendingCall::ConversationsPluginList { machine } => {
                self.conversations_plugin_list_result(&machine, frame, bridge);
            }
            PendingCall::ConversationsCapability { machine } => {
                self.conversations_capability_result(&machine, frame, bridge);
            }
            PendingCall::ConversationsSessions {
                machine,
                contract,
                version,
            } => {
                self.conversations_sessions_result(&machine, &contract, &version, frame);
            }
            PendingCall::McpPluginList { machine } => {
                self.mcp_plugin_list_result(&machine, frame, bridge);
            }
            PendingCall::McpCapability { machine } => {
                self.mcp_capability_result(&machine, frame);
            }
            PendingCall::UsagePluginList { machine } => {
                self.usage_plugin_list_result(&machine, frame, bridge);
            }
            PendingCall::UsageCapability { machine } => {
                self.usage_capability_result(&machine, frame, bridge);
            }
            PendingCall::UsageQuota {
                machine,
                contract,
                version,
            } => {
                self.usage_quota_result(&machine, &contract, &version, frame, self.frame_now_ms);
            }
            PendingCall::AutomationsPluginList { machine } => {
                self.automations_plugin_list_result(&machine, frame, bridge);
            }
            PendingCall::AutomationsCapability { machine } => {
                self.automations_capability_result(&machine, frame, bridge);
            }
            PendingCall::AutomationsList {
                machine,
                contract,
                version,
            } => {
                self.automations_list_result(&machine, &contract, &version, frame);
            }
            PendingCall::CardGitStatus { machine, pane_id } => {
                self.card_git_status_result(&machine, &pane_id, frame);
            }
            PendingCall::GitCapability { machine } => {
                self.git_capability_result(&machine, frame);
            }
            PendingCall::GitStatus { machine, pane_id } => {
                self.git_status_result(&machine, &pane_id, frame);
            }
            PendingCall::GitFiles { machine, pane_id } => {
                self.git_files_result(&machine, &pane_id, frame);
            }
            PendingCall::GitDiff {
                machine,
                pane_id,
                key,
                staged,
            } => {
                self.git_diff_result(&machine, &pane_id, &key, staged, frame);
            }
            PendingCall::CardSlice {
                machine,
                kind,
                key,
            } => {
                self.card_slice_result(&machine, kind, &key, frame);
            }
        }
    }

    /* ------------------- agent-details diagnostics (#922) ------------ */

    /// `usePaneDiagnostics` ensure — issues the whitelisted
    /// `pane.process_info` / `agent.explain` / `agent.read` RPCs once
    /// per `(machine, paneId, isAgent)` signature, exactly the hook's
    /// mount + dep-change semantics. Each fetch fails independently.
    pub fn ensure_agent_details(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        pane_id: &str,
        is_agent: bool,
    ) {
        let key = agent_details_key(machine, pane_id);
        // Collect the calls to issue inside the entry borrow, then
        // send after it drops (`call_id`/`pending` need `&mut self`).
        let mut issue: Vec<(&'static str, Value, PendingCall)> = Vec::new();
        {
            let entry = self.agent_details.entry(key.clone()).or_default();
            let agent_calls_done = !is_agent || (entry.issued_explain && entry.issued_read);
            let need = entry.is_agent != Some(is_agent)
                || !entry.issued_process
                || (is_agent && !agent_calls_done);
            if !need {
                return;
            }
            if entry.is_agent != Some(is_agent) {
                // Dep flip — the effect cleanup resets every slot.
                *entry = AgentDetailsDiag::default();
            }
            entry.is_agent = Some(is_agent);
            if !entry.issued_process {
                entry.issued_process = true;
                issue.push((
                    "pane.process_info",
                    json!({ "pane_id": pane_id }),
                    PendingCall::AgentDetailsProcess { key: key.clone() },
                ));
            }
            if is_agent && !entry.issued_explain {
                entry.issued_explain = true;
                issue.push((
                    "agent.explain",
                    json!({ "target": pane_id }),
                    PendingCall::AgentDetailsExplain { key: key.clone() },
                ));
            }
            if is_agent && !entry.issued_read {
                entry.issued_read = true;
                issue.push((
                    "agent.read",
                    json!({
                        "target": pane_id,
                        "lines": 30,
                        "format": "text",
                        "strip_ansi": true,
                    }),
                    PendingCall::AgentDetailsRead { key: key.clone() },
                ));
            }
        }
        for (method, params, pending) in issue {
            let id = self.call_id("ad");
            self.pending.insert(id.clone(), pending);
            let _ = bridge.rpc_with_id(machine, method, params, &id);
        }
    }

    /// `paneId === null` arm of the canonical effect — the hook resets
    /// every slot when the tracked pane leaves the snapshot, so a
    /// later reopen refetches instead of showing stale diagnostics.
    pub fn reset_agent_details(&mut self, machine: &str, pane_id: &str) {
        self.agent_details
            .remove(&agent_details_key(machine, pane_id));
    }

    /// Diagnostics slot for the render pass — `None` until the first
    /// `ensure` creates it.
    pub fn agent_details_diag(&self, key: &str) -> Option<&AgentDetailsDiag> {
        self.agent_details.get(key)
    }

    /// `pane.process_info` reply — ok lands the doc's `process_info`
    /// field; failure records the message (the TSX error arm).
    fn agent_details_process_result(&mut self, key: &str, frame: &RpcResultFrame) {
        let Some(entry) = self.agent_details.get_mut(key) else {
            return;
        };
        if frame.ok {
            entry.process_info = frame
                .result
                .as_ref()
                .and_then(|v| v.get("process_info"))
                .cloned();
        } else {
            entry.process_error = Some(
                frame
                    .error_message()
                    .map(str::to_string)
                    .unwrap_or_else(|| "request failed".to_string()),
            );
        }
    }

    /// `agent.explain` reply — scalar entries only, `String(value)`
    /// semantics like the TSX `explainEntries` filter.
    fn agent_details_explain_result(&mut self, key: &str, frame: &RpcResultFrame) {
        let Some(entry) = self.agent_details.get_mut(key) else {
            return;
        };
        if !frame.ok {
            return;
        }
        let Some(explain) = frame
            .result
            .as_ref()
            .and_then(|v| v.get("explain"))
            .and_then(Value::as_object)
        else {
            return;
        };
        entry.explain = explain
            .iter()
            .filter(|(_, v)| {
                v.is_null() || matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_))
            })
            .map(|(k, v)| {
                let s = match v {
                    Value::Null => "null".to_string(),
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => String::new(),
                };
                (k.clone(), s)
            })
            .collect();
    }

    /// `agent.read` reply — `read.text`/`read.truncated`; failures are
    /// swallowed like the canonical `.catch(() => {})`.
    fn agent_details_read_result(&mut self, key: &str, frame: &RpcResultFrame) {
        let Some(entry) = self.agent_details.get_mut(key) else {
            return;
        };
        if !frame.ok {
            return;
        }
        if let Some(read) = frame.result.as_ref().and_then(|v| v.get("read")) {
            if let Some(text) = read.get("text").and_then(Value::as_str) {
                entry.recent_output = Some(text.to_string());
                entry.output_truncated =
                    read.get("truncated").and_then(Value::as_bool) == Some(true);
            }
        }
    }

    /// Step 1 — `plugin_list` entries; gate chain mirrors
    /// `refreshMachines`: not_installed → disabled → skew → capability.
    fn machines_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            self.machines.apply_refresh_failed(machine, &code, &detail);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == MACHINES_PLUGIN_ID);
        match entry {
            None => {
                self.machines.apply_unavailable(
                    machine,
                    crate::machines::MachinesUnavailableReason::NotInstalled,
                    None,
                );
                self.machines.end_refresh(machine);
            }
            Some(e) if !e.enabled => {
                self.machines.apply_unavailable(
                    machine,
                    crate::machines::MachinesUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.machines.end_refresh(machine);
            }
            Some(e) => {
                // ADR-0011 §10 skew — host herdr version from the
                // machine registry, same source the TS reads.
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.machines.apply_unavailable(
                        machine,
                        crate::machines::MachinesUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.machines.end_refresh(machine);
                    return;
                }
                let id = self.call_id("machines-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::MachinesCapability {
                        machine: machine.to_string(),
                    },
                );
                if let Err(error) = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: MACHINES_PLUGIN_ID.to_owned(),
                        command: "capability".to_owned(),
                        args: Vec::new(),
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                ) {
                    self.machines_send_failed(machine, &id, error);
                }
            }
        }
    }

    /// Step 2 — `capability` document; contract miss → unavailable,
    /// verdict → `apply_ready_kept` then the `list` call.
    fn machines_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            self.machines.apply_refresh_failed(machine, &code, &detail);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.machines.apply_unavailable(
                    machine,
                    crate::machines::MachinesUnavailableReason::Incompatible,
                    detail,
                );
                self.machines.end_refresh(machine);
            }
            Some((contract, version)) => {
                let capability = machines_capability_from_doc(&doc);
                self.machines.apply_ready_kept(
                    machine,
                    contract.clone(),
                    version.clone(),
                    capability,
                );
                let id = self.call_id("machines-list2");
                self.machines_flow.insert(
                    machine.to_owned(),
                    MachinesFlow {
                        list_id: id.clone(),
                        contract,
                        version,
                    },
                );
                self.pending.insert(
                    id.clone(),
                    PendingCall::MachinesList {
                        machine: machine.to_string(),
                    },
                );
                if let Err(error) = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: MACHINES_PLUGIN_ID.to_owned(),
                        command: "list".to_owned(),
                        args: machines_list_args(),
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                ) {
                    self.machines_send_failed(machine, &id, error);
                }
            }
        }
    }

    /// Step 3 — `list` document; success readies with the report,
    /// failure keeps the ready row and sets `listError`.
    fn machines_list_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(flow) = self.machines_flow.remove(machine) else {
            return;
        };
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let (reason, detail) = classify_machines_error(&code, &detail);
            self.machines.apply_list_error(
                machine,
                flow.contract,
                flow.version,
                error_text(reason, &detail),
            );
            self.machines.end_refresh(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match machines_list_from_doc(&doc) {
            Some(report) => {
                self.machines
                    .apply_list(machine, flow.contract, flow.version, report);
            }
            None => {
                // `badOutput("list")` — unrecognized document.
                self.machines.apply_list_error(
                    machine,
                    flow.contract.clone(),
                    flow.version.clone(),
                    error_text(
                        crate::machines::MachinesUnavailableReason::Error,
                        "unrecognized list document",
                    ),
                );
            }
        }
        self.machines.end_refresh(machine);
    }

    /// Like `runProbe`, only successful probes require a list readback.
    fn machines_probe_result(
        &mut self,
        machine: &str,
        selector: Option<String>,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if let Some(error) = probe_frame_error(frame, selector.as_deref()) {
            self.finish_machines_probe(machine, selector.as_deref(), Some(error));
            return;
        }
        bridge.hub().plugins().invalidate(machine);
        self.machines_readback
            .entry(machine.to_owned())
            .or_default()
            .push(selector);
        // Join an in-flight discovery/capability chain. A list already
        // sent, however, may predate the probe write: retire just that
        // request so its late response cannot replace the newer inventory.
        if let Some(flow) = self.machines_flow.remove(machine) {
            self.pending.remove(&flow.list_id);
            self.machines.end_refresh(machine);
        }
        self.refresh_machines_now(bridge, machine, self.frame_now_ms);
    }

    fn finish_machines_readback(&mut self, machine: &str) {
        if self.machines.is_refreshing(machine) {
            return;
        }
        let Some(selectors) = self.machines_readback.remove(machine) else {
            return;
        };
        // Both a failed discovery and a failed list may retain the previous
        // rows. Their presence does not confirm this probe's readback.
        let error = match self.machines.state(machine) {
            Some(MachinesMachineState {
                status: MachinesMachineStatus::Ready { .. },
                list_error: Some(error),
                ..
            }) => Some(format!("list readback failed: {error}")),
            Some(MachinesMachineState {
                status: MachinesMachineStatus::Ready { .. },
                list: Some(_),
                ..
            }) => None,
            Some(MachinesMachineState {
                status: MachinesMachineStatus::Unavailable { reason, detail },
                ..
            }) => Some(format!(
                "list readback failed: {}",
                error_text(*reason, detail.as_deref().unwrap_or_default())
            )),
            _ => Some("list readback unavailable".to_owned()),
        };
        for selector in selectors {
            self.finish_machines_probe(machine, selector.as_deref(), error.clone());
        }
    }

    fn finish_machines_probe(
        &mut self,
        machine: &str,
        selector: Option<&str>,
        error: Option<String>,
    ) {
        let ui = self.machines_ui(machine);
        if let Some(id) = selector {
            let row = ui.row_probe(id);
            row.busy = false;
            row.error = error;
        } else {
            ui.probing_all = false;
            ui.probe_error = error;
        }
    }

    /* ------------------- sessions surface (#990) --------------------- */

    /// `scheduleRefresh` analog — the visible-surface pump: refresh
    /// when due (`SNAPSHOT_REFRESH_MIN_MS`) and not already in flight,
    /// then run the `plugin_list` → installed/enabled/skew gates →
    /// `capability` → `list` chain. Snapshot pushes arrive far more
    /// often than the throttle, so a per-frame call while the surface
    /// is open approximates the 800 ms-debounced schedule.
    pub fn ensure_sessions(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.sessions.refresh_due(machine, now_ms) || self.sessions.is_refreshing(machine) {
            return;
        }
        self.start_sessions_chain(bridge, machine, now_ms);
    }

    /// Direct `refreshSessions` — the mount effect, Refresh button and
    /// post-mutation paths bypass the snapshot throttle (only the
    /// `inflight` dedup applies, inside `begin_refresh`).
    pub fn refresh_sessions_now(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if self.sessions.is_refreshing(machine) {
            return;
        }
        self.start_sessions_chain(bridge, machine, now_ms);
    }

    /// `refreshSessions` steps 1–3 kickoff — `begin_refresh` dedups
    /// and stamps `last_refresh_at`, then the `plugin_list` gate frame.
    fn start_sessions_chain(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.sessions.begin_refresh(machine, now_ms) {
            return;
        }
        let id = self.call_id("sessions-list");
        self.pending.insert(
            id.clone(),
            PendingCall::SessionsPluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        let _ = bridge.send_client_frame(frame);
    }

    /// `initSessions` lifecycle wiring — run once per frame: the
    /// `onMachines` prune drops departed machines (and their detail
    /// entries + flow verdicts + UI scopes), `onMachineStatus` drops
    /// offline/disabled machines the same way, and an `online`
    /// transition triggers an unthrottled `refreshSessions`.
    pub fn sessions_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut online_now = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            let departed_status = matches!(status.as_str(), "offline" | "disabled");
            if departed_status {
                self.sessions_status.insert(id.clone(), status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.sessions_status.insert(id.clone(), status.clone());
            if prev.as_deref() != Some(status.as_str()) && status == "online" {
                online_now.push(id);
            }
        }
        self.sessions.prune(&keep);
        self.sessions_flow.retain(|m, _| keep.contains(m));
        self.sessions_status.retain(|m, _| keep.contains(m));
        self.sessions_ui.retain(|scope, _| {
            scope
                .split('\n')
                .next()
                .map(|m| keep.contains(m))
                .unwrap_or(false)
        });
        for machine in online_now {
            self.refresh_sessions_now(bridge, &machine, now_ms);
        }
    }

    /// `fetchSessionDetail` — lazy `show` for the expanded row;
    /// idempotent per machine+id via the store's inflight dedup, and
    /// skipped entirely while a `ready`/`error` verdict is cached
    /// (the next expand after `invalidate_detail` refetches).
    pub fn ensure_session_detail(&mut self, bridge: &BridgeHost, machine: &str, session_id: &str) {
        if matches!(
            self.sessions.detail(machine, session_id),
            Some(SessionDetailState::Ready { .. }) | Some(SessionDetailState::Error { .. })
        ) {
            return;
        }
        if !self.sessions.begin_detail(machine, session_id) {
            return;
        }
        let id = self.call_id("sessions-show");
        self.pending.insert(
            id.clone(),
            PendingCall::SessionsShow {
                machine: machine.to_string(),
                session_id: session_id.to_string(),
            },
        );
        let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (SESSIONS_PLUGIN_ID).to_string(),
                command: ("show").to_string(),
                args: session_show_args(session_id),
                stdin: None,
                timeout_ms: Some(15_000),
            },
            &id);
    }

    /// Sessions surface-local state for `scope` (created on demand).
    fn sessions_ui(&mut self, scope: &str) -> &mut SessionsUiState {
        self.sessions_ui.entry(scope.to_string()).or_default()
    }

    /// Click events from the rendered sessions surface — the
    /// `SessionsSurface` interaction handlers. Returns `true` when the
    /// event was claimed (the shell drains all `click:*` records
    /// through here before machines).
    pub fn sessions_action(
        &mut self,
        bridge: &BridgeHost,
        target: SessionsTarget<'_>,
        event: &str,
        now_ms: u64,
    ) -> bool {
        let SessionsTarget {
            machine,
            scope,
            snapshot,
            router,
            current_machine,
        } = target;
        match event {
            "click:Refresh sessions" => {
                // The TS `refresh` callback: local `refreshing` flag +
                // an unthrottled `refreshSessions`.
                self.sessions_ui(scope).refreshing = true;
                self.refresh_sessions_now(bridge, machine, now_ms);
                true
            }
            "click:Fork" | "click:Close" => {
                let is_fork = event == "click:Fork";
                let ui = self.sessions_ui(scope);
                if ui.expanded_id.is_none() {
                    return true;
                }
                ui.dialog = Some(if is_fork {
                    SessionsDialog::Fork {
                        relationship: "fork".to_string(),
                        note: String::new(),
                        busy: false,
                        error: None,
                        conflict: false,
                    }
                } else {
                    SessionsDialog::Close {
                        note: String::new(),
                        busy: false,
                        error: None,
                        conflict: false,
                    }
                });
                true
            }
            "click:Cancel" => {
                if let Some(ui) = self.sessions_ui.get_mut(scope) {
                    ui.dialog = None;
                }
                true
            }
            "click:Fork session" | "click:Close session" => {
                self.sessions_submit(bridge, machine, scope);
                true
            }
            e if e.starts_with("click:Open pane:") => {
                let binding_id = &e["click:Open pane:".len()..];
                self.sessions_open_pane(
                    bridge,
                    SessionsTarget {
                        machine,
                        scope,
                        snapshot,
                        router,
                        current_machine,
                    },
                    binding_id,
                );
                true
            }
            e if e.starts_with("click:") => {
                // Session-row toggle — `click:{accLabel}:{session_id}`;
                // only ids present in the store's list count (guards
                // against other surfaces' `click:{label}:{id}` events).
                if let Some((_, id)) = e["click:".len()..].rsplit_once(':') {
                    let known = self
                        .sessions
                        .state(machine)
                        .map(|s| s.sessions.iter().any(|row| row.id == id))
                        .unwrap_or(false);
                    if known {
                        let ui = self.sessions_ui(scope);
                        if ui.expanded_id.as_deref() == Some(id) {
                            ui.expanded_id = None;
                        } else {
                            ui.expanded_id = Some(id.to_string());
                            ui.dialog = None;
                            self.ensure_session_detail(bridge, machine, id);
                        }
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }

    /// `HOXAY_CPUI_SESSIONS_DRIVE` tick (#990 live-device proof). Walks
    /// the same `click:*` → `sessions_action` path real input takes;
    /// `close-stale` additionally issues an out-of-band `observe`
    /// `plugin_call` between the detail fetch and the Close submit so
    /// the CAS guard meets a bumped revision. Finishes by writing a
    /// JSON verdict to the temp dir — the artifact the issue's proof
    /// material collects.
    pub fn sessions_drive_tick(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        events: &mut Vec<String>,
    ) {
        let Some(mode) = sessions_drive_mode() else {
            return;
        };
        if self.sessions_drive.is_none() {
            self.sessions_drive = Some(SessionsDrive::new(mode));
        }
        if self.sessions_drive.as_ref().is_some_and(|d| d.done) {
            return;
        }
        let step = self.sessions_drive.as_ref().map(|d| d.step).unwrap_or(0);
        match step {
            // Pick the first active row and expand it — the toggle arm
            // of `sessions_action` claims `click:Drive:{id}` because
            // the id suffix matches a listed session.
            0 => {
                let state = self.sessions.state(machine);
                // `Ready` precedes the first `list` rows — wait for a
                // resolved round-trip (`list_loaded`) before picking.
                let ready = state.is_some_and(|s| {
                    s.list_loaded && matches!(s.status, SessionsMachineStatus::Ready { .. })
                });
                if !ready {
                    self.drive_wait_or_bust(scope, machine, "list-not-ready", 1800);
                    return;
                }
                if let Some(err) = state.and_then(|s| s.list_error.as_ref()) {
                    self.drive_finish(scope, machine, &format!("list-error:{}", err.summary));
                    return;
                }
                let target = state.and_then(|s| {
                    s.sessions
                        .iter()
                        .find(|r| r.status == "active")
                        .map(|r| r.id.clone())
                });
                match target {
                    Some(id) => {
                        let drive = self.sessions_drive.as_mut().unwrap();
                        drive.session_id = Some(id.clone());
                        drive.step = 1;
                        events.push(format!("click:Drive:{id}"));
                    }
                    None => self.drive_finish(scope, machine, "no-active-session"),
                }
            }
            // Wait for the lazy `show` detail (expansion triggers
            // `ensure_session_detail`); close-stale then bumps the
            // revision out-of-band before the dialog opens.
            1 => {
                let Some(session_id) = self
                    .sessions_drive
                    .as_ref()
                    .and_then(|d| d.session_id.clone())
                else {
                    self.drive_finish(scope, machine, "lost-session-id");
                    return;
                };
                match self.sessions.detail(machine, &session_id).cloned() {
                    Some(SessionDetailState::Ready { session }) => {
                        if mode == SessionsDriveMode::CloseStale {
                            let call_id = self.call_id("sessions-drive");
                            let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (SESSIONS_PLUGIN_ID).to_string(),
                command: ("observe").to_string(),
                args: vec![
                                    session_id,
                                    "--runtime".to_string(),
                                    "cpui-drive".to_string(),
                                    "--expected-revision".to_string(),
                                    session.revision.to_string(),
                                ],
                stdin: None,
                timeout_ms: Some(15_000),
            },
            &call_id);
                            let drive = self.sessions_drive.as_mut().unwrap();
                            drive.step = 2;
                            drive.wait = 45;
                        } else {
                            self.sessions_drive.as_mut().unwrap().step = 3;
                        }
                    }
                    Some(SessionDetailState::Error { summary, .. }) => {
                        self.drive_finish(scope, machine, &format!("detail-error:{summary}"));
                    }
                    _ => self.drive_wait_or_bust(scope, machine, "detail-timeout", 600),
                }
            }
            // Settle window for the out-of-band `observe` to commit.
            2 => {
                let drive = self.sessions_drive.as_mut().unwrap();
                drive.wait = drive.wait.saturating_sub(1);
                if drive.wait == 0 {
                    drive.step = 3;
                }
            }
            // Open the mutation dialog (`click:Fork` / `click:Close`).
            3 => {
                let label = match mode {
                    SessionsDriveMode::Fork => "click:Fork",
                    _ => "click:Close",
                };
                events.push(label.to_string());
                self.sessions_drive.as_mut().unwrap().step = 4;
            }
            // Submit the dialog (`click:Fork session` / `click:Close
            // session`) — the real `sessions_submit` CAS path.
            4 => {
                let label = match mode {
                    SessionsDriveMode::Fork => "click:Fork session",
                    _ => "click:Close session",
                };
                events.push(label.to_string());
                let drive = self.sessions_drive.as_mut().unwrap();
                drive.step = 5;
                drive.wait = 600;
            }
            // Await the verdict. `saw_busy` separates "dialog never
            // opened" (events did not route) from the success path,
            // which clears the dialog entirely.
            5 => {
                let dialog = self.sessions_ui.get(scope).and_then(|u| {
                    u.dialog.as_ref().map(|d| match d {
                        SessionsDialog::Fork {
                            busy,
                            error,
                            conflict,
                            ..
                        }
                        | SessionsDialog::Close {
                            busy,
                            error,
                            conflict,
                            ..
                        } => (*busy, error.is_some(), *conflict),
                    })
                });
                let (busy, has_error, conflict) = dialog.unwrap_or((false, false, false));
                if busy {
                    self.sessions_drive.as_mut().unwrap().saw_busy = true;
                }
                let saw_busy = self.sessions_drive.as_ref().is_some_and(|d| d.saw_busy);
                let dialog_open = self
                    .sessions_ui
                    .get(scope)
                    .is_some_and(|u| u.dialog.is_some());
                let outcome = if busy {
                    None
                } else if dialog_open {
                    if conflict {
                        Some("conflict")
                    } else if has_error {
                        Some("error")
                    } else {
                        None
                    }
                } else if saw_busy {
                    Some("success")
                } else {
                    None
                };
                if let Some(outcome) = outcome {
                    let expected = match mode {
                        SessionsDriveMode::CloseStale => outcome == "conflict",
                        _ => outcome == "success",
                    };
                    self.drive_finish_with(
                        scope,
                        machine,
                        if expected { "pass" } else { "fail" },
                        &format!("outcome={outcome}"),
                    );
                } else {
                    let wait = self.sessions_drive.as_ref().map(|d| d.wait).unwrap_or(0);
                    if wait == 0 {
                        self.drive_finish(scope, machine, "verdict-timeout");
                    } else {
                        let drive = self.sessions_drive.as_mut().unwrap();
                        drive.wait = drive.wait.saturating_sub(1);
                    }
                }
            }
            _ => self.drive_finish(scope, machine, "bad-step"),
        }
    }

    /// Advance the drive's settle counter or finish with a reason when
    /// the budget is exhausted.
    fn drive_wait_or_bust(&mut self, scope: &str, machine: &str, reason: &str, budget: u16) {
        let drive = self.sessions_drive.as_mut().unwrap();
        drive.wait = drive.wait.saturating_add(1);
        if drive.wait >= budget {
            self.drive_finish(scope, machine, reason);
        }
    }

    fn drive_finish(&mut self, scope: &str, machine: &str, reason: &str) {
        self.drive_finish_with(scope, machine, "fail", reason);
    }

    /// Write the verdict artifact — `hoxay-sessions-drive-<pid>.json`
    /// in the temp dir plus a stderr line naming the path.
    fn drive_finish_with(&mut self, scope: &str, machine: &str, verdict: &str, detail: &str) {
        let Some(drive) = self.sessions_drive.take() else {
            return;
        };
        let dialog = self.sessions_ui.get(scope).and_then(|u| {
            u.dialog.as_ref().map(|d| match d {
                SessionsDialog::Fork {
                    busy,
                    error,
                    conflict,
                    ..
                }
                | SessionsDialog::Close {
                    busy,
                    error,
                    conflict,
                    ..
                } => json!({
                    "busy": busy, "error": error, "conflict": conflict,
                }),
            })
        });
        let expanded = self
            .sessions_ui
            .get(scope)
            .and_then(|u| u.expanded_id.clone());
        let detail_state = drive
            .session_id
            .as_ref()
            .and_then(|id| self.sessions.detail(machine, id))
            .map(|d| match d {
                SessionDetailState::Ready { session } => json!({
                    "state": "ready", "status": session.status,
                    "revision": session.revision,
                }),
                SessionDetailState::Loading => json!({"state": "loading"}),
                SessionDetailState::Idle => json!({"state": "idle"}),
                SessionDetailState::Error { summary, .. } => {
                    json!({"state": "error", "summary": summary})
                }
            });
        let sessions = self.sessions.state(machine).map(|s| {
            s.sessions
                .iter()
                .map(|r| {
                    json!({
                        "id": r.id, "status": r.status, "revision": r.revision,
                        "origin": r.origin,
                    })
                })
                .collect::<Vec<_>>()
        });
        let mode = match drive.mode {
            SessionsDriveMode::Fork => "fork",
            SessionsDriveMode::Close => "close",
            SessionsDriveMode::CloseStale => "close-stale",
        };
        let doc = json!({
            "contract": "hoxay.sessions-drive/v1",
            "verdict": verdict,
            "detail": detail,
            "mode": mode,
            "machine": machine,
            "scope": scope,
            "session_id": drive.session_id,
            "expanded_id": expanded,
            "dialog": dialog,
            "detail_state": detail_state,
            "sessions": sessions,
        });
        let path =
            std::env::temp_dir().join(format!("hoxay-sessions-drive-{}.json", std::process::id()));
        if let Ok(text) = serde_json::to_string_pretty(&doc) {
            let _ = std::fs::write(&path, text);
        }
        eprintln!(
            "sessions-drive: verdict={verdict} detail={detail} artifact={}",
            path.display()
        );
        // Re-arm nothing — `done` equivalent: leave `sessions_drive`
        // populated-but-finished via a sentinel step.
        self.sessions_drive = Some(SessionsDrive {
            mode: drive.mode,
            session_id: drive.session_id,
            step: 6,
            wait: 0,
            saw_busy: drive.saw_busy,
            done: true,
        });
    }

    /// Dialog submit — `useSessionMutation.run` + `runSessionsCommand`
    /// parity: the capability gate fails closed before any argv leaves
    /// (`sessions mutation '<cmd>' is not supported on this host`),
    /// `busy` latches, CAS `close` reads the cached `show` revision.
    /// The dialog form fields are fixture-static on this leg (live
    /// input/select editing is unported app-shell scope), so
    /// `relationship`/`note` submit their defaults.
    fn sessions_submit(&mut self, bridge: &BridgeHost, machine: &str, scope: &str) {
        let (session_id, command, args) = {
            // Field-level borrow — `self.sessions` reads below must
            // not go through a `&mut self` helper.
            let ui = self.sessions_ui.entry(scope.to_string()).or_default();
            let Some(session_id) = ui.expanded_id.clone() else {
                return;
            };
            // `sessionsSupportsMutation(capability, command) !== true`
            // → the TS throw surfaces as the dialog's verbatim error.
            let (command, relationship, note) = match ui.dialog.as_ref() {
                Some(SessionsDialog::Fork {
                    relationship,
                    note,
                    busy,
                    ..
                }) if !*busy => ("fork", Some(relationship.clone()), note.clone()),
                Some(SessionsDialog::Close { note, busy, .. }) if !*busy => {
                    ("close", None, note.clone())
                }
                _ => return,
            };
            let lookup = self.sessions.state(machine).map(|s| s.capability.as_ref());
            if sessions_supports_mutation(lookup, command) != Some(true) {
                if let Some(dialog) = ui.dialog.as_mut() {
                    match dialog {
                        SessionsDialog::Fork { error, .. }
                        | SessionsDialog::Close { error, .. } => {
                            *error = Some(format!(
                                "sessions mutation '{command}' is not supported on this host"
                            ));
                        }
                    }
                }
                return;
            }
            // CAS revision comes from the cached `show` detail — the
            // same value the dialog description prints. Fork carries
            // no CAS guard.
            let args = if command == "fork" {
                sessions_fork_args(&session_id, relationship.as_deref(), Some(note.as_str()))
            } else {
                let revision = match self.sessions.detail(machine, &session_id) {
                    Some(SessionDetailState::Ready { session }) => session.revision,
                    _ => return,
                };
                sessions_close_args(&session_id, revision, Some(note.as_str()))
            };
            // Latch busy only once the call is actually issued.
            match ui.dialog.as_mut() {
                Some(SessionsDialog::Fork { busy, .. })
                | Some(SessionsDialog::Close { busy, .. }) => *busy = true,
                _ => {}
            }
            (session_id, command, args)
        };
        let id = self.call_id("sessions-mut");
        self.pending.insert(
            id.clone(),
            PendingCall::SessionsMutation {
                machine: machine.to_string(),
                session_id,
                command,
            },
        );
        let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (SESSIONS_PLUGIN_ID).to_string(),
                command: (command).to_string(),
                args,
                stdin: None,
                timeout_ms: Some(15_000),
            },
            &id);
    }

    /// `jump` in `BindingRow` — resolve the native binding to its
    /// pane, then `selectWorkspace` + `pane.focus` + workspace
    /// navigation (the toast action's `focusAgent` path).
    fn sessions_open_pane(
        &mut self,
        bridge: &BridgeHost,
        target: SessionsTarget<'_>,
        binding_id: &str,
    ) {
        let SessionsTarget {
            machine,
            scope,
            snapshot,
            router,
            current_machine,
        } = target;
        let session_id = match self
            .sessions_ui
            .get(scope)
            .and_then(|u| u.expanded_id.clone())
        {
            Some(id) => id,
            None => return,
        };
        let Some(SessionDetailState::Ready { session }) =
            self.sessions.detail(machine, &session_id)
        else {
            return;
        };
        let Some(binding) = session.bindings.iter().find(|b| b.binding_id == binding_id) else {
            return;
        };
        // `agentSession !== null` gate — `resolve_session_binding_target`
        // returns `None` for non-`herdr.agent_session:` bindings and
        // unresolvable targets (the fixture's "native session not
        // found" arm).
        let Some(target) = resolve_session_binding_target(machine, binding, snapshot) else {
            return;
        };
        bridge.select_workspace(&target.machine, &target.workspace_id, current_machine);
        router.navigate(&Router::workspace_hash(
            &target.machine,
            &target.workspace_id,
        ));
        bridge.focus_pane(&target.machine, &target.pane_id);
    }

    /// Step 1 — `plugin_list`; gate chain mirrors `refreshSessions`:
    /// not_installed → disabled → skew → capability.
    fn sessions_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let classified = classify_sessions_error(
                frame.error_code(),
                frame.error_message().unwrap_or("request failed"),
            );
            self.sessions.apply_refresh_failed(machine, &classified);
            self.sessions.end_refresh(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == SESSIONS_PLUGIN_ID);
        match entry {
            None => {
                self.sessions.apply_unavailable(
                    machine,
                    crate::sessions::SessionsUnavailableReason::NotInstalled,
                    None,
                );
                self.sessions.end_refresh(machine);
            }
            Some(e) if !e.enabled => {
                self.sessions.apply_unavailable(
                    machine,
                    crate::sessions::SessionsUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.sessions.end_refresh(machine);
            }
            Some(e) => {
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.sessions.apply_unavailable(
                        machine,
                        crate::sessions::SessionsUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.sessions.end_refresh(machine);
                    return;
                }
                let id = self.call_id("sessions-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::SessionsCapability {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (SESSIONS_PLUGIN_ID).to_string(),
                command: ("capability").to_string(),
                args: Vec::new(),
                stdin: None,
                timeout_ms: None,
            },
            &id);
            }
        }
    }

    /// Step 2 — `capability` document; `contractOk=false` →
    /// `unavailable/incompatible` with the contract string as detail.
    fn sessions_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let classified = classify_sessions_error(
                frame.error_code(),
                frame.error_message().unwrap_or("request failed"),
            );
            self.sessions.apply_refresh_failed(machine, &classified);
            self.sessions.end_refresh(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        let cap = sessions_capability_from_doc(&doc);
        if !cap.contract_ok {
            let detail = doc
                .get("contract")
                .and_then(Value::as_str)
                .map(str::to_string);
            self.sessions.apply_unavailable(
                machine,
                crate::sessions::SessionsUnavailableReason::Incompatible,
                detail,
            );
            self.sessions.end_refresh(machine);
            return;
        }
        self.sessions_flow.insert(
            machine.to_string(),
            (cap.contract.clone(), cap.version.clone()),
        );
        self.sessions
            .apply_ready(machine, cap.contract.clone(), cap.version.clone(), cap);
        let id = self.call_id("sessions-list");
        self.pending.insert(
            id.clone(),
            PendingCall::SessionsList {
                machine: machine.to_string(),
            },
        );
        let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (SESSIONS_PLUGIN_ID).to_string(),
                command: ("list").to_string(),
                args: sessions_list_args(None, 500),
                stdin: None,
                timeout_ms: None,
            },
            &id);
    }

    /// Step 3 — `list`; a failure keeps `ready` + `listError` with
    /// the previous rows (the honest-outage rule).
    fn sessions_list_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let (contract, version) = self.sessions_flow.get(machine).cloned().unwrap_or_default();
        if !frame.ok {
            let classified = classify_sessions_error(
                frame.error_code(),
                frame.error_message().unwrap_or("request failed"),
            );
            self.sessions.apply_list_error(
                machine,
                describe_sessions_error(&classified),
                &contract,
                &version,
            );
            self.sessions.end_refresh(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match sessions_list_from_doc(&doc) {
            Some((sessions, total)) => {
                self.sessions
                    .apply_list_ok(machine, sessions, total, &contract, &version);
            }
            None => {
                self.sessions.apply_list_error(
                    machine,
                    SessionsStore::malformed_list_error(),
                    &contract,
                    &version,
                );
            }
        }
        self.sessions.end_refresh(machine);
    }

    /// Lazy `show` — `ready` with the parsed session or `error` with
    /// the classified description; malformed doc → the TS literal.
    fn sessions_show_result(&mut self, machine: &str, session_id: &str, frame: &RpcResultFrame) {
        if !frame.ok {
            let classified = classify_sessions_error(
                frame.error_code(),
                frame.error_message().unwrap_or("request failed"),
            );
            self.sessions.set_detail(
                machine,
                session_id,
                SessionDetailState::Error {
                    summary: describe_sessions_error(&classified).summary,
                    detail: describe_sessions_error(&classified).detail,
                },
            );
            self.sessions.end_detail(machine, session_id);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match crate::sessions::session_detail_from_doc(&doc) {
            Some(session) => {
                self.sessions.set_detail(
                    machine,
                    session_id,
                    SessionDetailState::Ready { session: Box::new(session) },
                );
            }
            None => {
                self.sessions.set_detail(
                    machine,
                    session_id,
                    SessionsStore::malformed_show_error(),
                );
            }
        }
        self.sessions.end_detail(machine, session_id);
    }

    /// Mutation verdict — `useSessionMutation.run` parity: success
    /// invalidates the detail cache and runs `refreshSessions`; a
    /// failure writes the verbatim error into the dialog, and
    /// `stale_revision`/`session_closed` (`pluginErrorCode`) additionally
    /// flag `conflict` + invalidate + refresh — the mutation is never
    /// retried automatically.
    fn sessions_mutation_result(
        &mut self,
        machine: &str,
        session_id: &str,
        command: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        // Locate the dialog carrying this mutation — the submit set
        // `busy`; any scope's dialog for this session qualifies.
        let scope = self
            .sessions_ui
            .iter()
            .find(|(_, u)| {
                u.expanded_id.as_deref() == Some(session_id)
                    && matches!(
                        u.dialog,
                        Some(SessionsDialog::Fork { busy: true, .. })
                            | Some(SessionsDialog::Close { busy: true, .. })
                    )
            })
            .map(|(s, _)| s.clone());
        let now = self.frame_now_ms;
        if frame.ok {
            // `contractAllowed` — a foreign contract doc is a
            // `plugin_bad_output` failure, not a success.
            let doc = frame.result.clone().unwrap_or(Value::Null);
            let contract_ok = match doc.get("contract") {
                None => true,
                Some(Value::String(c)) => c.starts_with(SESSIONS_CONTRACT_PREFIX),
                Some(_) => false,
            };
            if !contract_ok {
                // `sessionsBadOutput(command)` — the verbatim TS
                // message including the command word.
                self.sessions_mutation_error(
                    scope.as_deref(),
                    &format!("sessions plugin returned an unrecognized {command} document"),
                );
                return;
            }
            self.sessions.invalidate_detail(machine, session_id);
            if let Some(scope) = &scope {
                if let Some(ui) = self.sessions_ui.get_mut(scope) {
                    ui.dialog = None;
                }
            }
            self.refresh_sessions_now(bridge, machine, now);
            return;
        }
        // `e.message` verbatim — the plugin boundary's `error.message`,
        // falling back to the code when the payload omits it.
        let text = frame
            .error_message()
            .or_else(|| frame.error_code())
            .unwrap_or("request failed")
            .to_string();
        let conflict = matches!(
            frame.error_code(),
            Some("stale_revision") | Some("session_closed")
        );
        if conflict {
            self.sessions.invalidate_detail(machine, session_id);
            self.refresh_sessions_now(bridge, machine, now);
        }
        self.sessions_mutation_error(scope.as_deref(), &text);
        if conflict {
            if let Some(scope) = &scope {
                if let Some(ui) = self.sessions_ui.get_mut(scope) {
                    match ui.dialog.as_mut() {
                        Some(SessionsDialog::Fork { conflict: c, .. })
                        | Some(SessionsDialog::Close { conflict: c, .. }) => *c = true,
                        _ => {}
                    }
                }
            }
        }
    }

    /// Write a mutation failure into the busy dialog — clears `busy`,
    /// stores the verbatim error text.
    fn sessions_mutation_error(&mut self, scope: Option<&str>, text: &str) {
        let Some(scope) = scope else { return };
        let Some(ui) = self.sessions_ui.get_mut(scope) else {
            return;
        };
        match ui.dialog.as_mut() {
            Some(SessionsDialog::Fork { busy, error, .. })
            | Some(SessionsDialog::Close { busy, error, .. }) => {
                *busy = false;
                *error = Some(text.to_string());
            }
            _ => {}
        }
    }

    /* ---------------------- worktrees surface (#114) ------------------ */








    /* ---------------------- mcp surface (#454) ---------------------- */

    /// `MachinesSurfaceFixture` props JSON built from the live store —
    /// the product leg of the fixture contract. Field names match the
    /// component's `FixtureProps` serde shape verbatim.
    pub fn machines_props(&mut self, machine: &str) -> Value {
        let state = self.machines.state_or_loading(machine);
        let status = match &state.status {
            MachinesMachineStatus::Loading => json!({ "kind": "loading" }),
            MachinesMachineStatus::Ready { contract, version } => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            MachinesMachineStatus::Unavailable { reason, detail } => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
        };
        if status.get("kind").and_then(Value::as_str) != Some("loading") {
            note_surface_settled();
            note_surface_state("machines", machine, &status);
        }
        let capability = state.capability.as_ref().map(|c| {
            let mut commands: Vec<String> = c.commands.iter().cloned().collect();
            commands.sort();
            json!({
                "contract": c.contract,
                "contractStatus": c.contract_status,
                "version": c.version,
                "commands": commands,
                "notes": c.notes,
            })
        });
        let list = state.list.as_ref().map(|l| {
            json!({
                "total": l.total,
                "machines": l.machines.iter().map(|item| json!({
                    "machine": {
                        "id": item.machine.id,
                        "label": item.machine.label,
                        "target": item.machine.target,
                        "session": item.machine.session,
                        "enabled": item.machine.enabled,
                        "selected": item.machine.selected,
                    },
                    "lastProbe": item.last_probe.as_ref().map(probe_json),
                })).collect::<Vec<_>>(),
                "stateFile": l.state_file,
                "generatedAt": l.generated_at,
            })
        });
        // Snapshot the surface-local slots up front — `machines_ui`
        // holds a &mut borrow, `is_refreshing` needs &self.machines.
        let (probing_all, probe_error, row_probes) = {
            let ui = self.machines_ui(machine);
            (
                ui.probing_all,
                ui.probe_error.clone(),
                ui.row_probes
                    .iter()
                    .map(|(id, r)| (id.clone(), (r.busy, r.error.clone())))
                    .collect::<Vec<_>>(),
            )
        };
        let row_probes = row_probes
            .into_iter()
            .map(|(id, (busy, error))| (id, json!({ "busy": busy, "error": error })))
            .collect::<Map<String, Value>>();
        let refreshing = self.machines.is_refreshing(machine);
        json!({
            "state": {
                "status": status,
                "capability": capability,
                "list": list,
                "listError": state.list_error,
            },
            "refreshing": refreshing,
            "probingAll": probing_all,
            "probeError": probe_error,
            "rowProbes": Value::Object(row_probes),
        })
    }

    /// Fixture props for `sessions.surface` — the
    /// `SessionsSurfaceView` prop bag: store projection + per-scope UI
    /// state (`expandedId`, dialog, local `refreshing`) + the live
    /// snapshot for `herdr.agent_session:` binding resolution. Also
    /// runs the expanded row's lazy `show` ensure (`useSessionDetail`'s
    /// idle→fetch effect).
    pub fn sessions_props(&mut self, bridge: &BridgeHost, machine: &str, scope: &str) -> Value {
        let expanded_id = self
            .sessions_ui
            .get(scope)
            .and_then(|u| u.expanded_id.clone());
        if let Some(id) = &expanded_id {
            self.ensure_session_detail(bridge, machine, id);
        }
        // The local `refreshing` flag clears once the chain settles —
        // `is_refreshing` is the inflight slot every result path ends.
        {
            let ui = self.sessions_ui.entry(scope.to_string()).or_default();
            if !self.sessions.is_refreshing(machine) {
                ui.refreshing = false;
            }
        }
        let state = self.sessions.state(machine).cloned().unwrap_or_default();
        let status = match &state.status {
            SessionsMachineStatus::Loading => json!({ "kind": "loading" }),
            SessionsMachineStatus::Ready { contract, version } => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            SessionsMachineStatus::Unavailable { reason, detail } => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
        };
        if status.get("kind").and_then(Value::as_str) != Some("loading") {
            note_surface_settled();
            note_surface_state("sessions", machine, &status);
        }
        let capability = state.capability.as_ref().map(|c| {
            let mut commands: Vec<String> = c.commands.iter().cloned().collect();
            commands.sort();
            let mut mutation_commands: Vec<String> = c.mutation_commands.iter().cloned().collect();
            mutation_commands.sort();
            json!({
                "commands": commands,
                "mutationCommands": mutation_commands,
            })
        });
        let sessions_json: Vec<Value> = state
            .sessions
            .iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "status": s.status,
                    "revision": s.revision,
                    "origin": s.origin,
                    "parent": s.parent,
                    "createdAt": s.created_at,
                    "updatedAt": s.updated_at,
                    "bindings": s.bindings,
                    "executions": s.executions,
                    "lastRuntime": s.last_runtime,
                })
            })
            .collect();
        let list_error = state
            .list_error
            .as_ref()
            .map(|e| json!({ "summary": e.summary, "detail": e.detail }));
        let details: Map<String, Value> = self
            .sessions
            .machine_details(machine)
            .into_iter()
            .map(|(id, detail)| (id.to_string(), session_detail_entry_json(detail)))
            .collect();
        let dialog = self
            .sessions_ui
            .get(scope)
            .and_then(|u| u.dialog.as_ref())
            .map(session_dialog_json);
        let refreshing = self
            .sessions_ui
            .get(scope)
            .map(|u| u.refreshing)
            .unwrap_or(false);
        let snapshot = bridge
            .snapshots
            .get(machine)
            .and_then(|s| serde_json::to_value(s).ok());
        json!({
            "machine": machine,
            "state": {
                "status": status,
                "sessions": sessions_json,
                "total": state.total,
                "listError": list_error,
                "capability": capability,
            },
            "expandedId": expanded_id,
            "refreshing": refreshing,
            "details": Value::Object(details),
            "snapshot": snapshot,
            "dialog": dialog,
        })
    }

    /// `useContextCardData` ensure — drives the card's plugin slices
    /// while its Version Control / Project scripts / Checkpoints
    /// sections are visible. `vis` carries the three item-toggle
    /// flags; git status stays enabled while any of them is on
    /// because it is the repo-root source for the scripts and
    /// checkpoints slices (canonical `useContextCardData` gating).
    const CARD_GIT_STATUS_TTL_MS: u64 = 15_000;
    const CARD_SLICE_DATA_TTL_MS: u64 = 30_000;
    const CARD_SLICE_ERROR_TTL_MS: u64 = 10_000;
    const CARD_CHECKPOINT_PREVIEW_COUNT: i64 = 5;
    /// `ConversationsSurface` mount path — search-query readback,
    /// store refresh while loading (plus the mounted `refresh_due`
    fn conversations_settle(&mut self, machine: &str) {
        self.conversations.end_refresh(machine);
        self.conversations_refreshing.remove(machine);
    }

    fn conversations_bad_output(what: &str) -> String {
        format!("conversations plugin returned an unrecognized {what} document")
    }

    /// `errorText(e)` — classified reason + detail + `fields` hint.
    fn conversations_frame_error_text(frame: &RpcResultFrame) -> String {
        let (code, detail) = rpc_error_parts(frame);
        let fields = frame
            .error
            .as_ref()
            .and_then(|e| e.get("fields"))
            .filter(|f| f.is_object());
        conversations_error_text(&code, &detail, fields)
    }

    /// heartbeat), and the `conversationsCapability` TTL probe.
    pub fn ensure_conversations(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        now_ms: u64,
    ) {
        let loading = matches!(
            self.conversations.state(machine).and_then(|s| s.status.as_ref()),
            None | Some(ConversationsMachineStatus::Loading)
        );
        if (loading || self.conversations.refresh_due(machine, now_ms))
            && !self.conversations_refreshing.contains(machine)
        {
            self.start_conversations_refresh(bridge, machine, now_ms);
        }
    }

    /// `initConversations` lifecycle — beside `automations_sync_machines`:
    /// online → refresh, offline|disabled → drop state, first
    /// sight/prune via `onMachines`.
    pub fn conversations_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut transitions = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if matches!(status.as_str(), "offline" | "disabled") {
                self.conversations.remove_machine(&id);
                self.conversations_status.insert(id, status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.conversations_status.insert(id.clone(), status.clone());
            if (prev.is_none() || prev.as_deref() != Some(status.as_str()))
                && status == "online"
            {
                transitions.push(id);
            }
        }
        self.conversations.prune(&keep);
        self.conversations_status.retain(|m, _| keep.contains(m));
        self.conversations_refreshing.retain(|m| keep.contains(m));
        for machine in transitions {
            self.start_conversations_refresh(bridge, &machine, now_ms);
        }
    }

    /// `refreshConversations` step 0 — inflight dedup + the
    /// "reset to loading (sessions cleared) unless already ready"
    /// transition (inside `begin_refresh`), then `plugin_list`.
    fn start_conversations_refresh(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.conversations.begin_refresh(machine, now_ms) {
            return;
        }
        let id = self.call_id("conv-list");
        self.pending.insert(
            id.clone(),
            PendingCall::ConversationsPluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        let _ = bridge.send_client_frame(frame);
    }

    /// `refreshConversations` step 1 — `plugin_list`; gate chain
    /// mirrors the TS: not_installed → disabled → skew → capability.
    fn conversations_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_conversations_error(&code, &detail);
            self.conversations.apply_unavailable(
                machine,
                classified.reason,
                Some(classified.detail.clone()),
            );
            // `apply_unavailable` keeps last-good sessions when the
            // previous state was ready — nothing else to do.
            self.conversations_settle(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == CONVERSATIONS_PLUGIN_ID);
        match entry {
            None => {
                self.conversations.apply_unavailable(
                    machine,
                    ConversationsUnavailableReason::NotInstalled,
                    None,
                );
                self.conversations_settle(machine);
            }
            Some(e) if !e.enabled => {
                self.conversations.apply_unavailable(
                    machine,
                    ConversationsUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.conversations_settle(machine);
            }
            Some(e) => {
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.conversations.apply_unavailable(
                        machine,
                        ConversationsUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.conversations_settle(machine);
                    return;
                }
                let id = self.call_id("conv-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::ConversationsCapability {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (CONVERSATIONS_PLUGIN_ID).to_string(),
                    command: ("capability").to_string(),
                    args: Vec::new(),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }
    }

    /// `refreshConversations` step 2 — `capabilityOk` gate →
    /// `incompatible`, pass → the `sessions` read.
    fn conversations_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_conversations_error(&code, &detail);
            self.conversations.apply_unavailable(
                machine,
                classified.reason,
                Some(classified.detail.clone()),
            );
            self.conversations_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match conversations_capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.conversations.apply_unavailable(
                    machine,
                    ConversationsUnavailableReason::Incompatible,
                    detail,
                );
                self.conversations_settle(machine);
            }
            Some((contract, version)) => {
                let id = self.call_id("conv-sessions");
                self.pending.insert(
                    id.clone(),
                    PendingCall::ConversationsSessions {
                        machine: machine.to_string(),
                        contract: contract.clone(),
                        version: version.clone(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (CONVERSATIONS_PLUGIN_ID).to_string(),
                    command: ("sessions").to_string(),
                    args: sessions_args(false),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }
    }

    /// `refreshConversations` step 3 — `sessions`; a parse failure is
    /// `badOutput("sessions")` → classified `plugin_bad_output` →
    /// `unavailable` keeping last-good sessions when previously ready.
    fn conversations_sessions_result(
        &mut self,
        machine: &str,
        contract: &str,
        version: &str,
        frame: &RpcResultFrame,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_conversations_error(&code, &detail);
            self.conversations.apply_unavailable(
                machine,
                classified.reason,
                Some(classified.detail.clone()),
            );
            self.conversations_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match sessions_from_doc(&doc) {
            Some(sessions) => {
                self.conversations.apply_ready(
                    machine,
                    contract.to_string(),
                    version.to_string(),
                    sessions,
                );
                self.conversations_settle(machine);
            }
            None => {
                let classified = classify_conversations_error(
                    "plugin_bad_output",
                    &Self::conversations_bad_output("sessions"),
                );
                self.conversations.apply_unavailable(
                    machine,
                    classified.reason,
                    Some(classified.detail.clone()),
                );
                self.conversations_settle(machine);
            }
        }
    }


    /// `McpSurface` mount effect — `state.status.kind === "loading"`
    /// → `refreshMcp(machine)`. The store's inflight dedup makes
    /// per-frame repeats no-ops; `ready`/`unavailable` verdicts hold
    /// until a lifecycle event or manual refresh (canonical parity —
    /// there is no poll).
    pub fn ensure_mcp(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        let loading = match self.mcp.state(machine) {
            None => true, // TS `EMPTY` — `{kind:"loading"}`.
            Some(s) => matches!(s.status, None | Some(McpMachineStatus::Loading)),
        };
        if !loading || self.mcp.is_refreshing(machine) {
            return;
        }
        self.start_mcp_refresh(bridge, machine, now_ms);
    }

    /// `refreshMcp` step 0 — the TS inflight dedup plus the "reset to
    /// loading unless already ready" transition, then `plugin_list`.
    fn start_mcp_refresh(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.mcp.begin_refresh(machine, now_ms) {
            return;
        }
        let id = self.call_id("mcp-list");
        self.pending.insert(
            id.clone(),
            PendingCall::McpPluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        let _ = bridge.send_client_frame(frame);
    }

    /// `initMcp` lifecycle — once per frame beside the sessions sync:
    /// `onMachines` prune + first-sight refresh, `onMachineStatus`
    /// online → refresh / offline|disabled → drop state.
    pub fn mcp_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut transitions = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if matches!(status.as_str(), "offline" | "disabled") {
                // `states.delete(machine.id)` + emit.
                self.mcp.remove(&id);
                self.mcp_status.insert(id, status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.mcp_status.insert(id.clone(), status.clone());
            // First sight counts as a transition — canonical
            // `onMachines` refreshes every never-resolved machine.
            if (prev.is_none() || prev.as_deref() != Some(status.as_str()))
                && status == "online"
            {
                transitions.push(id);
            }
        }
        self.mcp.prune(&keep);
        self.mcp_status.retain(|m, _| keep.contains(m));
        for machine in transitions {
            // `refreshMcp` — dedup'd; covers both the online arm and
            // the first-sight `onMachines` arm.
            self.start_mcp_refresh(bridge, &machine, now_ms);
        }
    }

    /// Step 1 — `plugin_list` entries; gate chain mirrors
    /// `refreshMcp`: not_installed → disabled → skew → capability.
    fn mcp_plugin_list_result(&mut self, machine: &str, frame: &RpcResultFrame, bridge: &BridgeHost) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_mcp_error(&code, &detail);
            self.mcp.apply_refresh_failed(machine, &classified);
            self.mcp_settle(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == MCP_PLUGIN_ID);
        match entry {
            None => {
                self.mcp
                    .apply_unavailable(machine, McpUnavailableReason::NotInstalled, None);
                self.mcp_settle(machine);
            }
            Some(e) if !e.enabled => {
                self.mcp.apply_unavailable(
                    machine,
                    McpUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.mcp_settle(machine);
            }
            Some(e) => {
                // ADR-0011 §10 skew — host herdr version from the
                // machine registry, same source the TS reads.
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.mcp.apply_unavailable(
                        machine,
                        McpUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.mcp_settle(machine);
                    return;
                }
                let id = self.call_id("mcp-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::McpCapability {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (MCP_PLUGIN_ID).to_string(),
                    command: ("capability").to_string(),
                    args: Vec::new(),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }
    }

    /// Step 2 — `capability` document; `capabilityOk` gate →
    /// `incompatible`, tolerant parse feeds `apply_ready` (a `None`
    /// parse keeps the previous capability, TS `parsed ?? previous`).
    fn mcp_capability_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_mcp_error(&code, &detail);
            self.mcp.apply_refresh_failed(machine, &classified);
            self.mcp_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match mcp_capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.mcp.apply_unavailable(
                    machine,
                    McpUnavailableReason::Incompatible,
                    detail,
                );
                self.mcp_settle(machine);
            }
            Some((contract, version)) => {
                let parsed = mcp_capability_from_doc(&doc);
                self.mcp.apply_ready(machine, contract, version, parsed);
                self.mcp_settle(machine);
            }
        }
    }

    /// `UsageSurface` mount path — the canonical container splits this
    /// across `UsageSurface` (store refresh + capability probe) and
    /// `UsageSurfaceWithSections` (debounced filter fetches); the port
    /// co-locates them because both drive the same `UsageDialog` slot.
    /// Per frame: filter-input readback → capability probe → store
    /// refresh → lazy section issues.
    pub fn ensure_usage(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        now_ms: u64,
    ) {
        // Store refresh — canonical `state.status.kind === "loading"`
        // → `refreshUsage`, plus the mounted-surface heartbeat arm of
        // `scheduleRefresh` (`refresh_due` throttle while open).
        let loading = matches!(
            self.usage.state(machine).and_then(|s| s.status.as_ref()),
            None | Some(UsageMachineStatus::Loading)
        );
        if (loading || self.usage.refresh_due(machine, now_ms))
            && !self.usage.is_refreshing(machine)
        {
            self.start_usage_refresh(bridge, machine, now_ms);
        }
    }

    /// `refreshUsage` step 0 — inflight dedup + the "reset to loading
    /// unless already ready" transition (inside `begin_refresh`), then
    /// `plugin_list`.
    fn start_usage_refresh(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.usage.begin_refresh(machine, now_ms) {
            return;
        }
        let id = self.call_id("usage-list");
        self.pending.insert(
            id.clone(),
            PendingCall::UsagePluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        let _ = bridge.send_client_frame(frame);
    }

    /// `initUsage` lifecycle — beside `mcp_sync_machines`: online →
    /// refresh, offline|disabled → drop state, first sight / prune via
    /// `onMachines`. Dialog slots are component state and survive like
    /// the canonical `useState` while the surface stays mounted; they
    /// are dropped only when the machine itself vanishes.
    pub fn usage_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut transitions = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if matches!(status.as_str(), "offline" | "disabled") {
                self.usage.remove_machine(&id);
                self.usage_status.insert(id, status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.usage_status.insert(id.clone(), status.clone());
            if (prev.is_none() || prev.as_deref() != Some(status.as_str()))
                && status == "online"
            {
                transitions.push(id);
            }
        }
        self.usage.prune(&keep);
        self.usage_status.retain(|m, _| keep.contains(m));
        self.usage_refreshing.retain(|m| keep.contains(m));
        for machine in transitions {
            self.start_usage_refresh(bridge, &machine, now_ms);
        }
    }

    /// `refreshUsage` step 1 — `plugin_list`; gate chain mirrors the
    /// TS: not_installed → disabled → skew → capability.
    fn usage_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_usage_error(&code, &detail);
            self.usage.apply_unavailable(
                machine,
                classified.reason,
                Some(classified.detail).filter(|d| !d.is_empty()),
            );
            self.usage_settle(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == USAGE_PLUGIN_ID);
        match entry {
            None => {
                self.usage
                    .apply_unavailable(machine, UsageUnavailableReason::NotInstalled, None);
                self.usage_settle(machine);
            }
            Some(e) if !e.enabled => {
                self.usage.apply_unavailable(
                    machine,
                    UsageUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.usage_settle(machine);
            }
            Some(e) => {
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.usage.apply_unavailable(
                        machine,
                        UsageUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.usage_settle(machine);
                    return;
                }
                let id = self.call_id("usage-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::UsageCapability {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (USAGE_PLUGIN_ID).to_string(),
                    command: ("capability").to_string(),
                    args: Vec::new(),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }
    }

    /// `refreshUsage` step 2 — `capabilityOk` gate → `incompatible`,
    /// pass → `ready` (quota carried through) then the `quota` read.
    fn usage_capability_result(&mut self, machine: &str, frame: &RpcResultFrame, bridge: &BridgeHost) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_usage_error(&code, &detail);
            self.usage.apply_unavailable(
                machine,
                classified.reason,
                Some(classified.detail).filter(|d| !d.is_empty()),
            );
            self.usage_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match usage_capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.usage.apply_unavailable(
                    machine,
                    UsageUnavailableReason::Incompatible,
                    detail,
                );
                self.usage_settle(machine);
            }
            Some((contract, version)) => {
                self.usage.apply_ready_kept(machine, contract.clone(), version.clone());
                let id = self.call_id("usage-quota");
                self.pending.insert(
                    id.clone(),
                    PendingCall::UsageQuota {
                        machine: machine.to_string(),
                        contract,
                        version,
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (USAGE_PLUGIN_ID).to_string(),
                    command: ("quota").to_string(),
                    args: quota_args(&QuotaArgs::default()),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }
    }

    /// `refreshUsage` step 3 — `quota` is index-independent and cheap;
    /// a failure keeps the machine `ready` with `quotaError` set (the
    /// index-dependent sections may still work).
    fn usage_quota_result(
        &mut self,
        machine: &str,
        contract: &str,
        version: &str,
        frame: &RpcResultFrame,
        _now_ms: u64,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let fields = frame
                .error
                .as_ref()
                .and_then(|e| e.get("fields"))
                .cloned();
            let info = describe_usage_error(&code, &detail, fields.as_ref());
            self.usage.apply_quota_error(
                machine,
                contract.to_string(),
                version.to_string(),
                info,
            );
            self.usage_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match quota_from_doc(&doc) {
            Some(report) => {
                self.usage.apply_quota(
                    machine,
                    contract.to_string(),
                    version.to_string(),
                    report,
                );
            }
            None => {
                let info = describe_usage_error(
                    "plugin_bad_output",
                    "usage plugin returned an unrecognized quota document",
                    None,
                );
                self.usage.apply_quota_error(
                    machine,
                    contract.to_string(),
                    version.to_string(),
                    info,
                );
            }
        }
        self.usage_settle(machine);
    }

    /// `AutomationsSurface` mount path — store refresh while loading
    /// (plus the mounted `refresh_due` heartbeat), the surface
    /// capability probe, and lazy `runs` reads for expanded rows.
    pub fn ensure_automations(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        let loading = matches!(
            self.automations.state(machine).and_then(|s| s.status.as_ref()),
            None | Some(AutomationsMachineStatus::Loading)
        );
        if (loading || self.automations.refresh_due(machine, now_ms))
            && !self.automations_refreshing.contains(machine)
        {
            // `begin_refresh` dedups on the inflight slot — the extra
            // `is_refreshing`-style guard keeps a manual refresh's
            // flag from being re-stamped by heartbeat attempts.
            self.start_automations_refresh(bridge, machine, now_ms);
        }
    }

    /// `refreshAutomations` step 0 — inflight dedup + the "reset to
    /// loading (tasks cleared) unless already ready" transition
    /// (inside `begin_refresh`), then `plugin_list`.
    fn start_automations_refresh(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.automations.begin_refresh(machine, now_ms) {
            return;
        }
        let id = self.call_id("auto-list");
        self.pending.insert(
            id.clone(),
            PendingCall::AutomationsPluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        let _ = bridge.send_client_frame(frame);
    }

    /// `initAutomations` lifecycle — beside `usage_sync_machines`:
    /// online → refresh, offline|disabled → drop state, first
    /// sight/prune via `onMachines`.
    pub fn automations_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut transitions = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if matches!(status.as_str(), "offline" | "disabled") {
                // `states.delete(machine.id)` — the id stays out of
                // `keep`, so the `prune` below drops its state,
                // inflight slot, refresh stamp and capability cache.
                self.automations_status.insert(id, status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.automations_status.insert(id.clone(), status.clone());
            if (prev.is_none() || prev.as_deref() != Some(status.as_str()))
                && status == "online"
            {
                transitions.push(id);
            }
        }
        self.automations.prune(&keep);
        self.automations_status.retain(|m, _| keep.contains(m));
        self.automations_refreshing.retain(|m| keep.contains(m));
        for machine in transitions {
            self.start_automations_refresh(bridge, &machine, now_ms);
        }
    }

    /// `refreshAutomations` step 1 — `plugin_list`; gate chain
    /// mirrors the TS: not_installed → disabled → skew → capability.
    fn automations_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_automations_error(&code, &detail);
            self.automations.apply_refresh_failed(machine, &classified);
            self.automations_settle(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == AUTOMATIONS_PLUGIN_ID);
        match entry {
            None => {
                self.automations.apply_unavailable(
                    machine,
                    AutomationsUnavailableReason::NotInstalled,
                    None,
                );
                self.automations_settle(machine);
            }
            Some(e) if !e.enabled => {
                self.automations.apply_unavailable(
                    machine,
                    AutomationsUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.automations_settle(machine);
            }
            Some(e) => {
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.automations.apply_unavailable(
                        machine,
                        AutomationsUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.automations_settle(machine);
                    return;
                }
                let id = self.call_id("auto-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::AutomationsCapability {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (AUTOMATIONS_PLUGIN_ID).to_string(),
                    command: ("capability").to_string(),
                    args: Vec::new(),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }
    }

    /// `refreshAutomations` step 2 — `capabilityOk` gate →
    /// `incompatible`, pass → the `list` read.
    fn automations_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_automations_error(&code, &detail);
            self.automations.apply_refresh_failed(machine, &classified);
            self.automations_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match automations_capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.automations.apply_unavailable(
                    machine,
                    AutomationsUnavailableReason::Incompatible,
                    detail,
                );
                self.automations_settle(machine);
            }
            Some((contract, version)) => {
                let id = self.call_id("auto-tasks");
                self.pending.insert(
                    id.clone(),
                    PendingCall::AutomationsList {
                        machine: machine.to_string(),
                        contract: contract.clone(),
                        version: version.clone(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (AUTOMATIONS_PLUGIN_ID).to_string(),
                    command: ("list").to_string(),
                    args: automations_list_args(None, None),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }
    }

    /// `refreshAutomations` step 3 — `list`; a parse failure routes
    /// through `apply_list_failed` (`plugin_bad_output` classified,
    /// last-good tasks retained when ready).
    fn automations_list_result(
        &mut self,
        machine: &str,
        contract: &str,
        version: &str,
        frame: &RpcResultFrame,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_automations_error(&code, &detail);
            self.automations.apply_list_failed(machine, &classified);
            self.automations_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match automations_list_from_doc(&doc) {
            Some(tasks) => {
                self.automations.apply_ready(
                    machine,
                    contract.to_string(),
                    version.to_string(),
                    tasks,
                );
                self.automations_settle(machine);
            }
            None => {
                let classified = classify_automations_error(
                    "plugin_bad_output",
                    &automations_bad_output("list"),
                );
                self.automations.apply_list_failed(machine, &classified);
                self.automations_settle(machine);
            }
        }
    }

    /// Chain settle — release the store inflight slot and the
    /// surface's `refreshing` flag together (the TS `.finally`).
    fn mcp_settle(&mut self, machine: &str) {
        self.mcp.end_refresh(machine);
        self.mcp_refreshing.remove(machine);
    }

    /// Refresh settle — the TS `.finally` releases the store inflight
    /// slot and the surface `refreshing` flag together.
    fn usage_settle(&mut self, machine: &str) {
        self.usage.end_refresh(machine);
        self.usage_refreshing.remove(machine);
    }

    /// Refresh settle — the TS `.finally` releases the store inflight
    /// slot and the surface `refreshing` flag together.
    fn automations_settle(&mut self, machine: &str) {
        self.automations.end_refresh(machine);
        self.automations_refreshing.remove(machine);
    }


    pub fn ensure_context_card_data(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        pane_id: &str,
        vis: (bool, bool, bool),
        now_ms: u64,
    ) {
        // Git status — `refreshGitStatus` deduped per pane; a previous
        // `ready` survives failures inside the store.
        if (vis.0 || vis.1 || vis.2) && !pane_id.is_empty() {
            let pane_key = format!("{machine}\n{pane_id}");
            if self.git.status_stale(machine, pane_id, now_ms, Self::CARD_GIT_STATUS_TTL_MS)
                && self.card_git_inflight.insert(pane_key)
            {
                let id = self.call_id("card-git-status");
                self.pending.insert(
                    id.clone(),
                    PendingCall::CardGitStatus {
                        machine: machine.to_string(),
                        pane_id: pane_id.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (GIT_PLUGIN_ID).to_string(),
                    command: ("status").to_string(),
                    args: vec![pane_id.to_string()],
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
        }

        // `repoRoot` — only a ready status resolves it; the slices
        // below stay unfetched while status is loading or failed
        // (canonical `repoRoot === null` arm).
        let repo_root = match self.git.status(machine, pane_id) {
            GitStatusState::Ready { status } if !status.repo.root.is_empty() => {
                Some(status.repo.root.clone())
            }
            _ => None,
        };

        // `pr:{paneId}` — `fetchGitPrStatus`, gated on the git item.
        if vis.0 && !pane_id.is_empty() {
            self.card_slice_issue(
                bridge,
                machine,
                CardSliceKind::Pr,
                format!("pr:{pane_id}"),
                GIT_PLUGIN_ID,
                "pr",
                git_pr_status_args(pane_id, None),
                Some(GIT_REMOTE_TIMEOUT_MS),
                now_ms,
            );
        }

        // `projects` — the registry read feeding repo → project
        // resolution; gated on the scripts item.
        if vis.1 {
            self.card_slice_issue(
                bridge,
                machine,
                CardSliceKind::Projects,
                "projects".to_string(),
                PROJECTS_PLUGIN_ID,
                "list",
                projects_list_args(false),
                None,
                now_ms,
            );
        }

        // Project resolution — honest matching only: a registered repo
        // root equal to the pane's git root (canonical `find`).
        let project = repo_root.as_deref().and_then(|root| {
            self.card_projects_fresh(machine, now_ms).and_then(|projects| {
                projects
                    .iter()
                    .find(|p| p.repos.iter().any(|r| r.root == root))
                    .cloned()
            })
        });
        if vis.1 {
            if let (Some(root), Some(project)) = (repo_root.clone(), project) {
                // `--repo` rides only for multi-repo projects.
                let repo = (project.repos.len() > 1).then_some(root.clone());
                self.card_slice_issue(
                    bridge,
                    machine,
                    CardSliceKind::Scripts,
                    format!("scripts:{}:{root}", project.id),
                    PROJECTS_PLUGIN_ID,
                    "scripts",
                    project_scripts_list_args(&project.id, repo.as_deref()),
                    None,
                    now_ms,
                );
            }
        }

        // `checkpoints:{repoRoot}` — gated on the checkpoints item.
        if vis.2 {
            if let Some(root) = repo_root {
                self.card_slice_issue(
                    bridge,
                    machine,
                    CardSliceKind::Checkpoints,
                    format!("checkpoints:{root}"),
                    CHECKPOINTS_PLUGIN_ID,
                    "list",
                    checkpoints_list_args(&CheckpointsListOpts {
                        repo: Some(root),
                        group: None,
                        limit: Some(Self::CARD_CHECKPOINT_PREVIEW_COUNT),
                    }),
                    None,
                    now_ms,
                );
            }
        }
    }

    /// `fetchSlice` — fresh entries resolve without a fetch; in-flight
    /// keys dedupe. `key` is the canonical slice suffix (`pr:{pane}`,
    /// `projects`, `scripts:{project}:{root}`, `checkpoints:{root}`);
    /// the cache key adds the machine like `sliceCacheKey`.
    #[allow(clippy::too_many_arguments)]
    fn card_slice_issue(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        kind: CardSliceKind,
        key: String,
        plugin: &'static str,
        command: &'static str,
        args: Vec<String>,
        timeout_ms: Option<u64>,
        now_ms: u64,
    ) {
        let cache_key = format!("{machine}\n{key}");
        if let Some(entry) = self.card_slices.get(&cache_key) {
            let ttl = if matches!(entry.state, CardSliceState::Unavailable(_)) {
                Self::CARD_SLICE_ERROR_TTL_MS
            } else {
                Self::CARD_SLICE_DATA_TTL_MS
            };
            if now_ms.saturating_sub(entry.at) < ttl {
                return;
            }
        }
        if !self.card_inflight.insert(cache_key.clone()) {
            return;
        }
        let id = self.call_id("card-slice");
        self.pending.insert(
            id.clone(),
            PendingCall::CardSlice {
                machine: machine.to_string(),
                kind,
                key: cache_key,
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (plugin).to_string(),
                    command: (command).to_string(),
                    args,
                    stdin: None,
                    timeout_ms,
                },
                &id,
            );
    }

    /// `freshSlice` read — `None` while loading or stale (the TS hook
    /// renders `LOADING` for both and refetches).
    fn card_slice_fresh(&self, machine: &str, key: &str, now_ms: u64) -> Option<&CardSliceEntry> {
        let entry = self.card_slices.get(&format!("{machine}\n{key}"))?;
        let ttl = if matches!(entry.state, CardSliceState::Unavailable(_)) {
            Self::CARD_SLICE_ERROR_TTL_MS
        } else {
            Self::CARD_SLICE_DATA_TTL_MS
        };
        (now_ms.saturating_sub(entry.at) < ttl).then_some(entry)
    }

    /// Ready `projects` slice — the fetcher's inner payload.
    fn card_projects_fresh(&self, machine: &str, now_ms: u64) -> Option<&[ProjectSummary]> {
        match self
            .card_slice_fresh(machine, "projects", now_ms)
            .map(|e| &e.state)
        {
            Some(CardSliceState::ReadyProjects(projects)) => Some(projects),
            _ => None,
        }
    }

    /// `data.project` — the registry project whose repo list contains
    /// `repo_root` (canonical honest `find`, no fuzzy matching).
    pub fn card_project(
        &self,
        machine: &str,
        repo_root: &str,
        now_ms: u64,
    ) -> Option<ProjectSummary> {
        self.card_projects_fresh(machine, now_ms).and_then(|projects| {
            projects
                .iter()
                .find(|p| p.repos.iter().any(|r| r.root == repo_root))
                .cloned()
        })
    }

    /// `useGitStatus` read — cached state regardless of staleness
    /// (the hook refetches but keeps rendering the last state).
    pub fn card_git_status(&self, machine: &str, pane_id: &str) -> GitStatusState {
        self.git.status(machine, pane_id)
    }

    /// `data.git` ready report — the Version Control rows' source.
    pub fn card_git_report(&self, machine: &str, pane_id: &str) -> Option<GitStatusReport> {
        match self.git.status(machine, pane_id) {
            GitStatusState::Ready { status } => Some(status),
            _ => None,
        }
    }

    /// `data.git.kind !== "loading"` — the section's `gitReady` gate.
    pub fn card_git_ready(&self, machine: &str, pane_id: &str) -> bool {
        !matches!(self.git.status(machine, pane_id), GitStatusState::Loading)
    }

    /// `data.pr` — the ready `pr status` slice (`pr` may still be
    /// `None` = no open PR).
    pub fn card_pr(&self, machine: &str, pane_id: &str, now_ms: u64) -> Option<GitPrStatusResult> {
        match self
            .card_slice_fresh(machine, &format!("pr:{pane_id}"), now_ms)
            .map(|e| &e.state)
        {
            Some(CardSliceState::ReadyPr(result)) => Some(result.as_ref().clone()),
            _ => None,
        }
    }

    /// `data.scripts` — the ready slice for the resolved key.
    pub fn card_scripts(
        &self,
        machine: &str,
        project_id: &str,
        repo_root: &str,
        now_ms: u64,
    ) -> Option<Vec<ProjectScript>> {
        match self
            .card_slice_fresh(machine, &format!("scripts:{project_id}:{repo_root}"), now_ms)
            .map(|e| &e.state)
        {
            Some(CardSliceState::ReadyScripts(scripts)) => Some(scripts.clone()),
            _ => None,
        }
    }

    /// `data.checkpoints` — the ready slice for the repo root.
    pub fn card_checkpoints(
        &self,
        machine: &str,
        repo_root: &str,
        now_ms: u64,
    ) -> Option<Vec<CheckpointEntry>> {
        match self
            .card_slice_fresh(machine, &format!("checkpoints:{repo_root}"), now_ms)
            .map(|e| &e.state)
        {
            Some(CardSliceState::ReadyCheckpoints(entries)) => Some(entries.clone()),
            _ => None,
        }
    }


    /// Drain queued `pushNotice` outcomes for the shell toast
    /// pipeline.
    pub fn take_card_notices(&mut self) -> Vec<AutomationsNotice> {
        std::mem::take(&mut self.card_notices)
    }

    /* ------------------------- rpc_result routing -------------------- */

    /// `refreshGitStatus` tail — record the outcome; the store keeps a
    /// previous `ready` on failure like the TS entries map.
    fn card_git_status_result(&mut self, machine: &str, pane_id: &str, frame: &RpcResultFrame) {
        self.card_git_inflight.remove(&format!("{machine}\n{pane_id}"));
        self.git_status_apply(machine, pane_id, frame);
    }

    /// Shared `status` frame → [`GitStore`] settle — used by the
    /// context card's `CardGitStatus` and the Source Control
    /// surface's `GitStatus` pending calls alike.
    fn git_status_apply(&mut self, machine: &str, pane_id: &str, frame: &RpcResultFrame) {
        let state = if frame.ok {
            match frame.result.as_ref().and_then(git_status_from_doc) {
                Some(status) => GitStatusState::Ready { status },
                None => GitStatusState::Unavailable {
                    reason: "incompatible".to_string(),
                    detail: "git plugin returned an unrecognized status document".to_string(),
                },
            }
        } else {
            let (code, detail) = rpc_error_parts(frame);
            let fields = frame.error.as_ref().and_then(|e| e.get("fields")).cloned();
            match classify_git_error(&code, &detail, fields) {
                GitClassified::Unavailable { reason, detail } => GitStatusState::Unavailable {
                    reason: reason.as_str().to_string(),
                    detail,
                },
                GitClassified::RepoError {
                    code,
                    detail,
                    fields,
                } => GitStatusState::RepoError {
                    code,
                    detail,
                    fields,
                },
            }
        };
        self.git.record_status(machine, pane_id, state, self.frame_now_ms);
    }

    /// `fetchSlice` settle — ready carries the fetcher's inner payload;
    /// failures cache `unavailable` under the shorter error TTL.
    fn card_slice_result(&mut self, machine: &str, kind: CardSliceKind, key: &str, frame: &RpcResultFrame) {
        let _ = machine;
        self.card_inflight.remove(key);
        let state = if !frame.ok {
            let (_code, detail) = rpc_error_parts(frame);
            CardSliceState::Unavailable(detail)
        } else {
            let parsed = match (kind, frame.result.as_ref()) {
                (CardSliceKind::Pr, Some(d)) => {
                    git_pr_status_from_doc(d).map(|r| CardSliceState::ReadyPr(Box::new(r)))
                }
                (CardSliceKind::Projects, Some(d)) => projects_list_from_doc(d)
                    .map(|r| CardSliceState::ReadyProjects(r.projects)),
                (CardSliceKind::Scripts, Some(d)) => project_scripts_list_from_doc(d)
                    .map(|r| CardSliceState::ReadyScripts(r.scripts)),
                (CardSliceKind::Checkpoints, Some(d)) => checkpoints_list_from_doc(d)
                    .map(|r| CardSliceState::ReadyCheckpoints(r.checkpoints)),
                _ => None,
            };
            parsed.unwrap_or_else(|| {
                CardSliceState::Unavailable(
                    match kind {
                        CardSliceKind::Pr => {
                            "git plugin returned an unrecognized pr status document"
                        }
                        CardSliceKind::Projects => {
                            "projects plugin returned an unrecognized list document"
                        }
                        CardSliceKind::Scripts => {
                            "projects plugin returned an unrecognized scripts list document"
                        }
                        CardSliceKind::Checkpoints => {
                            "checkpoints plugin returned an unrecognized list document"
                        }
                    }
                    .to_string(),
                )
            })
        };
        self.card_slices.insert(
            key.to_string(),
            CardSliceEntry {
                state,
                at: self.frame_now_ms,
            },
        );
    }

    /* ------------------- Source Control surface (#1753) -------------- */

    /// Ensure an open `git` surface has fresh data — the mount/pump
    /// path the shell calls every frame for every mounted surface.
    /// Read-only unit: `status` (shared [`GitStore`]), `capability`
    /// (command gate), `files` and the selected file's `diff`. All
    /// reads dedupe per `{machine}\n{pane}` key so stale or
    /// cross-machine responses cannot cross-contaminate.
    pub fn ensure_git_surface(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        pane_id: &str,
        now_ms: u64,
    ) {
        if pane_id.is_empty() {
            return;
        }
        let pane_key = crate::git::key_of(machine, pane_id);

        // `gitCapability` — per-machine probe, TTL-cached on the
        // shared store; boundary failure caches `None` under the
        // shorter error TTL like the TS `capabilityCache`.
        if self.git.capability(machine, now_ms).is_none()
            && self.git_capability_inflight.insert(machine.to_string())
        {
            let id = self.call_id("git-cap");
            self.pending.insert(
                id.clone(),
                PendingCall::GitCapability {
                    machine: machine.to_string(),
                },
            );
            let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: GIT_PLUGIN_ID.to_string(),
                    command: "capability".to_string(),
                    args: Vec::new(),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
        }
        let cap = self.git.capability(machine, now_ms);

        // `useGitStatus` — the shared store's 15 s TTL + inflight
        // dedupe; a previous `ready` survives failures.
        if self
            .git
            .status_stale(machine, pane_id, now_ms, crate::git::STATUS_TTL_MS)
            && self.git_status_inflight.insert(pane_key.clone())
        {
            let id = self.call_id("git-status");
            self.pending.insert(
                id.clone(),
                PendingCall::GitStatus {
                    machine: machine.to_string(),
                    pane_id: pane_id.to_string(),
                },
            );
            let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: GIT_PLUGIN_ID.to_string(),
                    command: "status".to_string(),
                    args: vec![pane_id.to_string()],
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
        }

        // `fetchGitFiles` — gated on a ready status and the host
        // advertising `files` (Stage-1 hosts get the capability note,
        // never a doomed call).
        let files_supported = match &cap {
            Some(Some(c)) => supports(Some(c), "files"),
            _ => None,
        };
        if files_supported == Some(true)
            && matches!(
                self.git.status(machine, pane_id),
                GitStatusState::Ready { .. }
            )
        {
            let stale = self
                .git_surface_files
                .get(&pane_key)
                .map(|s| now_ms.saturating_sub(s.fetched_at) > GIT_FILES_TTL_MS)
                .unwrap_or(true);
            if stale && self.git_files_inflight.insert(pane_key.clone()) {
                self.git_surface_files.insert(
                    pane_key.clone(),
                    GitFetchSlot {
                        state: GitFetchState::Loading,
                        fetched_at: now_ms,
                    },
                );
                let id = self.call_id("git-files");
                self.pending.insert(
                    id.clone(),
                    PendingCall::GitFiles {
                        machine: machine.to_string(),
                        pane_id: pane_id.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: GIT_PLUGIN_ID.to_string(),
                        command: "files".to_string(),
                        args: vec![pane_id.to_string()],
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                );
            }
        }

        // `fetchGitDiff` — only for the open selection; the slot key
        // carries machine/pane/staged/path so switching panes or
        // sides never reads another request's answer.
        let selection = self.git_surface_sel.get(&pane_key).cloned().flatten();
        if let Some(sel) = selection {
            let dkey = git_diff_key(machine, pane_id, sel.staged, &sel.path);
            let stale = self
                .git_surface_diffs
                .get(&dkey)
                .map(|s| now_ms.saturating_sub(s.fetched_at) > GIT_DIFF_TTL_MS)
                .unwrap_or(true);
            if stale && self.git_diff_inflight.insert(dkey.clone()) {
                self.git_surface_diffs.insert(
                    dkey.clone(),
                    GitFetchSlot {
                        state: GitFetchState::Loading,
                        fetched_at: now_ms,
                    },
                );
                let id = self.call_id("git-diff");
                self.pending.insert(
                    id.clone(),
                    PendingCall::GitDiff {
                        machine: machine.to_string(),
                        pane_id: pane_id.to_string(),
                        key: dkey.clone(),
                        staged: sel.staged,
                    },
                );
                let mut args = vec![pane_id.to_string()];
                if sel.staged {
                    args.push("--staged".to_string());
                }
                push_option(&mut args, "--path", &sel.path);
                push_option(&mut args, "--max-bytes", &GIT_DIFF_MAX_BYTES.to_string());
                let _ = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: GIT_PLUGIN_ID.to_string(),
                        command: "diff".to_string(),
                        args,
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                );
            }
        }
    }

    /// `git_surface` props — everything `render_live` needs, built
    /// fresh each frame from the stores (no fixture `io` specs).
    pub fn git_surface_props(&self, machine: &str, pane_id: Option<&str>) -> Value {
        let Some(pane_id) = pane_id else {
            return json!({ "paneId": Value::Null });
        };
        let pane_key = crate::git::key_of(machine, pane_id);

        let status = serde_json::to_value(self.git.status(machine, pane_id))
            .unwrap_or_else(|_| json!({ "kind": "loading" }));

        // `cap` — the fixture's tri-state shape: absent key = probing,
        // explicit null = probe failed, object = probed capability.
        let cap = self.git.capability(machine, self.frame_now_ms);
        let cap_json = match &cap {
            None => Value::Null,
            Some(None) => Value::Null,
            Some(Some(c)) => {
                let mut commands: Vec<&String> = c.commands.iter().collect();
                commands.sort();
                let mut mutations: Vec<&String> = c.mutation_commands.iter().collect();
                mutations.sort();
                json!({
                    "contractOk": c.contract_ok,
                    "contract": c.contract,
                    "commands": commands,
                    "mutationCommands": mutations,
                    "readOnly": c.read_only,
                })
            }
        };
        // Distinguish probing (key absent) from failed probe (null):
        // emit the key only when the probe has settled.
        let cap_entry = if cap.is_none() {
            Map::new()
        } else {
            let mut m = Map::new();
            m.insert("cap".to_string(), cap_json);
            m
        };

        let files_json = match self.git_surface_files.get(&pane_key) {
            None => json!({ "state": "loading" }),
            Some(slot) => match &slot.state {
                GitFetchState::Loading => json!({ "state": "loading" }),
                GitFetchState::Ready(r) => json!({
                    "state": "ready",
                    "result": serde_json::to_value(r).unwrap_or(Value::Null),
                }),
                GitFetchState::Failed(c) => json!({
                    "state": "error",
                    "error": git_classified_prop(c),
                }),
            },
        };

        let selected = self.git_surface_sel.get(&pane_key).cloned().flatten();
        let diff_json = selected.as_ref().map(|sel| {
            let dkey = git_diff_key(machine, pane_id, sel.staged, &sel.path);
            match self.git_surface_diffs.get(&dkey) {
                None => json!({ "state": "loading" }),
                Some(slot) => match &slot.state {
                    GitFetchState::Loading => json!({ "state": "loading" }),
                    GitFetchState::Ready(r) => json!({
                        "state": "ready",
                        "result": serde_json::to_value(r).unwrap_or(Value::Null),
                    }),
                    GitFetchState::Failed(c) => json!({
                        "state": "error",
                        "error": git_classified_prop(c),
                    }),
                },
            }
        });

        let mut props = Map::new();
        props.insert("paneId".to_string(), json!(pane_id));
        props.insert("status".to_string(), status);
        for (k, v) in cap_entry {
            props.insert(k, v);
        }
        props.insert("files".to_string(), files_json);
        match diff_json {
            Some(d) => {
                props.insert("diff".to_string(), d);
            }
            None => {
                props.insert("diff".to_string(), Value::Null);
            }
        }
        props.insert(
            "selected".to_string(),
            match &selected {
                Some(sel) => json!({ "path": sel.path, "staged": sel.staged }),
                None => Value::Null,
            },
        );
        Value::Object(props)
    }

    /// Surface click events (`click:*` drained by the shell) — the
    /// read unit's navigation: Refresh re-fetches status/files/diff,
    /// Back returns to the change list, a file row opens its diff.
    pub fn git_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        pane_id: &str,
        event: &str,
        now_ms: u64,
    ) {
        let pane_key = crate::git::key_of(machine, pane_id);
        match event {
            "click:Git refresh" => {
                // Force every slot stale while keeping the last good
                // state on screen (the TS refresh keeps `result`
                // until the reload settles — no flicker).
                if let Some(e) = self.git.entries.get_mut(&pane_key) {
                    e.fetched_at = 0;
                }
                if let Some(s) = self.git_surface_files.get_mut(&pane_key) {
                    s.fetched_at = 0;
                }
                let dprefix = format!("{pane_key}\n");
                for (k, s) in self.git_surface_diffs.iter_mut() {
                    if k.starts_with(&dprefix) {
                        s.fetched_at = 0;
                    }
                }
                self.ensure_git_surface(bridge, machine, pane_id, now_ms);
            }
            "click:Git back" => {
                if let Some(sel) = self.git_surface_sel.get_mut(&pane_key) {
                    *sel = None;
                }
            }
            e if e.starts_with("click:Git file:") => {
                // `click:Git file:{s|u}:{path}` — the flag byte picks
                // the diff side like the canonical group mapping;
                // re-clicking the open file returns to the list.
                let rest = &e["click:Git file:".len()..];
                let (staged, path) = match rest.as_bytes().first().copied() {
                    Some(b's') => (true, &rest[2..]),
                    Some(b'u') => (false, &rest[2..]),
                    _ => return,
                };
                if path.is_empty() {
                    return;
                }
                let entry = self.git_surface_sel.entry(pane_key).or_insert(None);
                let current = entry.clone();
                *entry = if current.as_ref().map(|c| c.path.as_str()).unwrap_or("") == path {
                    None
                } else {
                    Some(GitFileSelection {
                        path: path.to_string(),
                        staged,
                    })
                };
            }
            _ => {}
        }
    }

    /* ------------------- git surface rpc_result handlers ------------- */

    /// `capability` probe settle — `gitCapabilityFromDoc` normalizes;
    /// boundary failure caches `None` under the error TTL.
    fn git_capability_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        self.git_capability_inflight.remove(machine);
        let cap = if frame.ok {
            frame.result.as_ref().and_then(git_capability_from_doc)
        } else {
            None
        };
        self.git.record_capability(machine, cap, self.frame_now_ms);
    }

    /// `status` settle for the surface — shares the card's
    /// [`GitStore`] slot and classify path.
    fn git_status_result(&mut self, machine: &str, pane_id: &str, frame: &RpcResultFrame) {
        self.git_status_inflight
            .remove(&crate::git::key_of(machine, pane_id));
        self.git_status_apply(machine, pane_id, frame);
    }

    /// `files` settle — unrecognized documents and call failures both
    /// land as classified errors, never a fake empty list.
    fn git_files_result(&mut self, machine: &str, pane_id: &str, frame: &RpcResultFrame) {
        let key = crate::git::key_of(machine, pane_id);
        self.git_files_inflight.remove(&key);
        let state = if frame.ok {
            match frame.result.as_ref().and_then(git_files_from_doc) {
                Some(result) => GitFetchState::Ready(result),
                None => GitFetchState::Failed(GitClassified::RepoError {
                    code: "git_error".to_string(),
                    detail: "git plugin returned an unrecognized files document".to_string(),
                    fields: None,
                }),
            }
        } else {
            GitFetchState::Failed(git_call_classified(frame))
        };
        self.git_surface_files.insert(
            key,
            GitFetchSlot {
                state,
                fetched_at: self.frame_now_ms,
            },
        );
    }

    /// `diff` settle — keyed by the full request identity carried in
    /// the pending call, so a late response lands on its own slot.
    fn git_diff_result(
        &mut self,
        machine: &str,
        pane_id: &str,
        key: &str,
        staged: bool,
        frame: &RpcResultFrame,
    ) {
        let _ = (machine, pane_id);
        self.git_diff_inflight.remove(key);
        let state = if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(|d| git_diff_from_doc(d, GitDiffFormat::Patch))
            {
                // The plugin echoes `staged`; the TS spreads the
                // request side over the result — same here.
                Some(result) => GitFetchState::Ready(GitDiffResult { staged, ..result }),
                None => GitFetchState::Failed(GitClassified::RepoError {
                    code: "git_error".to_string(),
                    detail: "git plugin returned an unrecognized diff document".to_string(),
                    fields: None,
                }),
            }
        } else {
            GitFetchState::Failed(git_call_classified(frame))
        };
        self.git_surface_diffs.insert(
            key.to_string(),
            GitFetchSlot {
                state,
                fetched_at: self.frame_now_ms,
            },
        );
    }
}


/* --------------------------- free helpers ---------------------------- */

/// `SessionDetailState` → the fixture's `DetailEntryProps` union.
fn session_detail_entry_json(state: &SessionDetailState) -> Value {
    match state {
        SessionDetailState::Idle => json!({ "kind": "idle" }),
        SessionDetailState::Loading => json!({ "kind": "loading" }),
        SessionDetailState::Ready { session } => {
            json!({ "kind": "ready", "session": session_detail_json(session) })
        }
        SessionDetailState::Error { summary, detail } => {
            json!({ "kind": "error", "summary": summary, "detail": detail })
        }
    }
}

/// `SessionDetail` → the fixture's camelCase `DetailProps`.
fn session_detail_json(detail: &SessionDetail) -> Value {
    json!({
        "id": detail.id,
        "status": detail.status,
        "revision": detail.revision,
        "origin": detail.origin,
        "objective": {
            "refs": detail.objective.refs,
            "note": detail.objective.note,
        },
        "parent": detail.parent.as_ref().map(|p| json!({
            "sessionId": p.session_id,
            "relationship": p.relationship,
        })),
        "bindings": detail.bindings.iter().map(|b| json!({
            "bindingId": b.binding_id,
            "kind": b.kind,
            "sessionNamespace": b.session_namespace,
            "sessionRef": b.session_ref,
            "runRef": b.run_ref,
            "cwd": b.cwd,
            "firstSeenAt": b.first_seen_at,
            "lastSeenAt": b.last_seen_at,
            "status": b.status,
            "source": b.source,
        })).collect::<Vec<_>>(),
        "executions": detail.executions.iter().map(|e| json!({
            "seq": e.seq,
            "observedAt": e.observed_at,
            "runtime": e.runtime,
            "host": e.host,
            "surface": {
                "kind": e.surface.kind,
                "refs": e.surface.refs.iter()
                    .map(|(k, v)| (k.clone(), json!(v)))
                    .collect::<Map<String, Value>>(),
            },
            "route": e.route,
            "cwd": e.cwd,
            "generation": e.generation.as_ref().map(|g| json!({
                "agentSession": g.agent_session,
                "seq": g.seq,
            })),
            "external": e.external.iter().map(|r| json!({
                "kind": r.kind,
                "value": r.value,
            })).collect::<Vec<_>>(),
            "intent": e.intent,
            "note": e.note,
        })).collect::<Vec<_>>(),
        "externalRefs": detail.external_refs.iter().map(|r| json!({
            "kind": r.kind,
            "value": r.value,
        })).collect::<Vec<_>>(),
        "createdAt": detail.created_at,
        "updatedAt": detail.updated_at,
    })
}

/// `SessionsDialog` → the fixture's `DialogProps` union.
fn session_dialog_json(dialog: &SessionsDialog) -> Value {
    match dialog {
        SessionsDialog::Fork {
            relationship,
            note,
            busy,
            error,
            conflict,
        } => json!({
            "kind": "fork",
            "relationship": relationship,
            "note": note,
            "busy": busy,
            "error": error,
            "conflict": conflict,
        }),
        SessionsDialog::Close {
            note,
            busy,
            error,
            conflict,
        } => json!({
            "kind": "close",
            "note": note,
            "busy": busy,
            "error": error,
            "conflict": conflict,
        }),
    }
}


/// `(code, detail)` from an rpc_result error payload — the
/// `plugin_boundary_reason` vocabulary classifies on `code`.
fn rpc_error_parts(frame: &RpcResultFrame) -> (String, String) {
    let code = frame.error_code().unwrap_or("plugin_error").to_string();
    let detail = frame.error_message().unwrap_or(code.as_str()).to_string();
    (code, detail)
}

/// `plugin_list` result doc → entries (the `herdr-ui` PluginEntry
/// parse rule: skip rows missing `plugin_id`/`plugin_root`).
fn plugin_entries_from_doc(doc: Option<&Value>) -> Vec<PluginListEntry> {
    let plugins = doc.and_then(|d| d.get("plugins")).and_then(Value::as_array);
    let Some(plugins) = plugins else {
        return Vec::new();
    };
    plugins
        .iter()
        .filter_map(|v| {
            let plugin_id = v.get("plugin_id").and_then(Value::as_str)?;
            let plugin_root = v.get("plugin_root").and_then(Value::as_str)?;
            if plugin_id.is_empty() || plugin_root.is_empty() {
                return None;
            }
            Some(PluginListEntry {
                plugin_id: plugin_id.to_string(),
                name: v
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(plugin_id)
                    .to_string(),
                version: v
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                enabled: v.get("enabled").and_then(Value::as_bool) != Some(false),
                plugin_root: plugin_root.to_string(),
                description: v
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                min_herdr_version: v
                    .get("min_herdr_version")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                platforms: v
                    .get("platforms")
                    .and_then(Value::as_array)
                    .filter(|p| !p.is_empty())
                    .and_then(|p| {
                        p.iter()
                            .map(|v| v.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                    }),
            })
        })
        .collect()
}

/// Probe outcome for a settled frame — `None` on a parseable `ok`
/// document, else the `errorText(e)` string the surface renders.
/// `ok` + unrecognized doc = TS `badOutput("probe")`.
fn probe_frame_error(frame: &RpcResultFrame, selector: Option<&str>) -> Option<String> {
    if !frame.ok {
        let (code, detail) = rpc_error_parts(frame);
        let (reason, detail) = classify_machines_error(&code, &detail);
        return Some(error_text(reason, &detail));
    }
    let report = frame.result.as_ref().and_then(machines_probe_from_doc);
    if report.is_none_or(|report| {
        selector.is_some_and(|id| {
            !matches!(report.results.as_slice(), [row] if row.machine_id == id)
        })
    }) {
        let (reason, detail) = classify_machines_error(
            "plugin_bad_output",
            "machines plugin returned an unrecognized probe document",
        );
        return Some(error_text(reason, &detail));
    }
    None
}

fn probe_json(p: &crate::machines::MachinesProbe) -> Value {
    json!({
        "state": p.state,
        "probedAt": p.probed_at,
        "reachable": p.reachable,
        "serverVersion": p.server_version,
        "protocol": p.protocol,
        "pluginSurface": p.plugin_surface,
        "plugins": p.plugins.as_ref().map(|ps| ps.iter().map(|p| json!({
            "id": p.id, "name": p.name, "version": p.version,
        })).collect::<Vec<_>>()),
        "pluginSurfaceError": p.plugin_surface_error,
        "errorKind": p.error_kind,
        "error": p.error,
    })
}

/* ------------------ usage props serializers (#417) -------------------- */
//
// Field names mirror `components/usage_surface.rs` `FixtureProps`
// verbatim: everything snake_case except `StateProps.quotaError`
// (`rename_all = "camelCase"`). Fields the fixture does not read
// (`window`, `filters`, `generated_at`, coverage `providers`, quota
// `generated_at`/`fetched_at`, cache `ttl_seconds`) are omitted —
// serde `default` ignores nothing extra on the wire, but the fixture
// contract is the rendered subset.






















/* ------------------ automations props serializers (#362) ---------------- */
//
// Field names mirror `components/automations_surface.rs`
// `FixtureProps`/`TaskProps`/`RunProps` verbatim — snake_case
// throughout (`FixtureProps` itself is `rename_all = "camelCase"`,
// handled at the `automations_props` top level).





/* --------------------- conversations serializers ---------------------- */








/* --------------------- secrets helpers + serializers ------------------ */





#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ok: bool, result: Value) -> RpcResultFrame {
        RpcResultFrame {
            id: "t".to_string(),
            machine: "local".to_string(),
            ok,
            result: Some(result),
            error: None,
        }
    }

    fn probe_doc() -> Value {
        json!({
            "command": "probe",
            "total": 1,
            "results": [{
                "machine_id": "web-1",
                "state": "ok",
                "probed_at": "2026-01-03T00:00:00Z",
                "reachable": true,
                "server_version": "0.9.0",
                "protocol": 2,
                "plugin_surface": "supported",
                "plugins": [],
                "plugin_surface_error": null,
                "error_kind": null,
                "error": null
            }],
            "state_file": "/state/machines.json",
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    #[test]
    fn machines_codec_refusal_settles_readbacks_at_capability_and_list() {
        // Seed the preceding stage: this intentionally invalid id would
        // otherwise be rejected by discovery before reaching either send.
        let machine = "m".repeat(129);
        for (pending, result) in [
            (
                PendingCall::MachinesPluginList {
                    machine: machine.clone(),
                },
                json!({"plugins": [{"plugin_id": "rebuildup.machines", "plugin_root": "/fixture"}]}),
            ),
            (
                PendingCall::MachinesCapability {
                    machine: machine.clone(),
                },
                json!({"contract": "herdr-plugins.machines/v1", "commands": ["capability", "list", "probe"]}),
            ),
        ] {
            let mut bridge = BridgeHost::isolated_for_test();
            bridge.machines[0].id = Some(machine.clone());
            let sent = bridge.record_client_frames();
            let mut host = SurfaceDataHost::new();
            assert!(host.machines.begin_refresh(&machine, 0));
            host.pending.insert("previous".into(), pending);
            host.machines_ui(&machine).row_probe("saved-1").busy = true;
            host.machines_readback
                .insert(machine.clone(), vec![Some("saved-1".into())]);
            bridge.inject_server_frame_for_test(json!({
                "type": "rpc_result", "machine": machine, "id": "previous", "ok": true, "result": result
            }));
            host.poll(&mut bridge, &mut Vec::new(), 1);
            assert!(sent.borrow().is_empty());
            assert!(host.pending.is_empty());
            assert!(host.machines_flow.is_empty());
            assert!(host.machines_readback.is_empty());
            assert!(!host.machines_refreshing(&machine));
            let row = host.machines_ui(&machine).row_probe("saved-1");
            assert!(!row.busy);
            assert!(row.error.as_deref().unwrap().contains("invalid client frame"));
        }
    }

    #[test]
    fn probe_frame_error_ok_doc_is_none() {
        assert_eq!(
            probe_frame_error(&frame(true, probe_doc()), Some("web-1")),
            None
        );
        assert!(probe_frame_error(&frame(true, probe_doc()), Some("web-2")).is_some());
    }

    #[test]
    fn probe_frame_error_bad_doc_is_bad_output() {
        // `ok` + unrecognized document = TS `badOutput("probe")`.
        let err = probe_frame_error(&frame(true, json!({"command": "list"})), None).unwrap();
        assert!(err.contains("unrecognized probe document"), "{err}");
    }

    #[test]
    fn probe_frame_error_failed_frame_classifies() {
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "machine_unavailable", "message": "ssh down"}));
        let err = probe_frame_error(&f, None).unwrap();
        assert!(
            err.contains("machine_unavailable") || err.contains("ssh down"),
            "{err}"
        );
    }

    /* ---------------------- worktrees surface ---------------------- */






    /* --------------------------- mcp surface ------------------------ */





    /* ---------------------------- usage surface --------------------- */









    /* -------------------------- automations surface ------------------ */






    /* ------------------------- conversations (#422) -------------------- */

    const CONV_CONTRACT: &str = "herdr-plugins.conversations/v1";








    /* ---------------------------- secrets (#939) ---------------------- */










    /* --------------------- context card slices ---------------------- */

    fn git_status_doc() -> Value {
        json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "p1",
            "repo": {"root": "/repo", "git_dir": "/repo/.git", "git_common_dir": "/repo/.git", "bare": false},
            "branch": {"name": "main", "detached": false, "upstream": "origin/main", "ahead": 1.0, "behind": 0.0},
            "changes": {"staged": 1.0, "unstaged": 2.0, "untracked": 3.0, "conflicted": 0.0}
        })
    }

    fn pr_status_doc() -> Value {
        json!({
            "contract": "herdr-plugins.git/v1",
            "command": "pr",
            "action": "status",
            "pane_id": "p1",
            "branch": "main",
            "detached": false,
            "pr": {"number": 42.0, "title": "Add feature", "state": "OPEN", "isDraft": true, "url": "https://x/pr/42"}
        })
    }


    #[test]
    fn card_git_status_result_records_ready_and_repo_root() {
        let mut host = SurfaceDataHost::new();
        host.frame_now_ms = 1000;
        host.card_git_status_result("m1", "p1", &frame(true, git_status_doc()));
        assert!(host.card_git_ready("m1", "p1"));
        let report = host.card_git_report("m1", "p1").unwrap();
        assert_eq!(report.repo.root, "/repo");
        assert_eq!(report.branch.name, "main");
        assert!(matches!(
            host.card_git_status("m1", "p1"),
            GitStatusState::Ready { .. }
        ));
    }

    #[test]
    fn card_git_status_error_classifies() {
        let mut host = SurfaceDataHost::new();
        host.frame_now_ms = 1000;
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_disabled", "message": "off"}));
        host.card_git_status_result("m1", "p1", &f);
        match host.card_git_status("m1", "p1") {
            GitStatusState::Unavailable { reason, .. } => assert_eq!(reason, "disabled"),
            other => panic!("expected unavailable, got {other:?}"),
        }
    }


    #[test]
    fn card_slice_freshness_windows() {
        let mut host = SurfaceDataHost::new();
        host.frame_now_ms = 1000;
        host.card_slice_result(
            "m1",
            CardSliceKind::Checkpoints,
            "m1\ncheckpoints:/repo",
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.checkpoints/v1",
                    "command": "list",
                    "checkpoints": [{"id": "c1", "repo_root": "/repo", "repo_key": "k", "ref": "refs/x", "commit": "abc", "head_sha": "abc", "created_at": "2026-12-01T10:00:00Z", "kind": "manual"}]
                }),
            ),
        );
        // Fresh inside the 30 s data window.
        assert_eq!(host.card_checkpoints("m1", "/repo", 20_000).unwrap().len(), 1);
        // Stale past it → reads as loading (canonical freshSlice).
        assert!(host.card_checkpoints("m1", "/repo", 40_000).is_none());
        // Error slices expire under the shorter 10 s window.
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_error", "message": "boom"}));
        host.card_slice_result("m1", CardSliceKind::Checkpoints, "m1\ncheckpoints:/repo", &f);
        assert!(host.card_checkpoints("m1", "/repo", 11_000).is_none());
    }


    /* ---------------------- projects surface (#252) -------------------- */



    /* ------------------- project scripts surface ------------------- */






    /* ----------------- Source Control surface (#1753) ---------------- */

    fn git_capability_doc() -> Value {
        json!({
            "contract": "herdr-plugins.git/v1",
            "commands": ["status", "files", "diff", "log"],
            "mutation_commands": ["stage", "unstage"],
            "read_only": false
        })
    }

    fn git_files_doc() -> Value {
        json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "p1",
            "files": [
                {"path": "src/a.rs", "index": "M", "worktree": " ", "kind": "modified", "staged": false, "unstaged": true},
                {"path": "src/b.rs", "index": "M", "worktree": " ", "kind": "modified", "staged": true, "unstaged": false},
                {"path": "new.txt", "kind": "untracked", "staged": false, "unstaged": false}
            ]
        })
    }

    fn git_diff_doc() -> Value {
        json!({
            "contract": "herdr-plugins.git/v1",
            "format": "patch",
            "output": "@@ -1 +1 @@\n-old\n+new\n",
            "staged": false,
            "truncated": false,
            "bytes": 20.0
        })
    }

    /// Seed capability + status + files so the surface is `Ready`
    /// with a populated change list.
    fn git_surface_ready(host: &mut SurfaceDataHost) {
        host.frame_now_ms = 1000;
        host.git_capability_result("m1", &frame(true, git_capability_doc()));
        host.git_status_result("m1", "p1", &frame(true, git_status_doc()));
        host.git_files_result("m1", "p1", &frame(true, git_files_doc()));
    }

    #[test]
    fn git_surface_status_files_and_diff_results_record() {
        let mut host = SurfaceDataHost::new();
        git_surface_ready(&mut host);

        let props = host.git_surface_props("m1", Some("p1"));
        assert_eq!(props["status"]["kind"], "ready");
        assert_eq!(props["status"]["status"]["changes"]["unstaged"], 2.0);
        assert_eq!(props["files"]["state"], "ready");
        assert_eq!(
            props["files"]["result"]["files"].as_array().unwrap().len(),
            3
        );
        assert_eq!(props["cap"]["contract"], "herdr-plugins.git/v1");
        assert!(props["cap"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "files"));

        // Select a file → diff slot keyed by the full request identity.
        let bridge = BridgeHost::for_test();
        host.git_action(&bridge, "m1", "p1", "click:Git file:u:src/a.rs", 1000);
        let props = host.git_surface_props("m1", Some("p1"));
        assert_eq!(props["selected"]["path"], "src/a.rs");
        assert_eq!(props["selected"]["staged"], false);
        assert_eq!(props["diff"]["state"], "loading");

        let key = git_diff_key("m1", "p1", false, "src/a.rs");
        host.git_diff_result("m1", "p1", &key, false, &frame(true, git_diff_doc()));
        let props = host.git_surface_props("m1", Some("p1"));
        assert_eq!(props["diff"]["state"], "ready");
        assert!(props["diff"]["result"]["text"]
            .as_str()
            .unwrap()
            .contains("+new"));
        assert_eq!(props["diff"]["result"]["staged"], false);
    }

    #[test]
    fn git_surface_selection_isolated_per_machine_and_pane() {
        let mut host = SurfaceDataHost::new();
        git_surface_ready(&mut host);
        let bridge = BridgeHost::for_test();
        host.git_action(&bridge, "m1", "p1", "click:Git file:s:src/b.rs", 1000);

        // Same pane id on another machine shares nothing.
        let other = host.git_surface_props("m2", Some("p1"));
        assert!(other["selected"].is_null());
        assert_eq!(other["files"]["state"], "loading");
        // Re-click toggles the open file back to the list.
        host.git_action(&bridge, "m1", "p1", "click:Git file:s:src/b.rs", 1000);
        assert!(host.git_surface_props("m1", Some("p1"))["selected"].is_null());
        // Back clears any selection too.
        host.git_action(&bridge, "m1", "p1", "click:Git file:u:new.txt", 1000);
        host.git_action(&bridge, "m1", "p1", "click:Git back", 1000);
        assert!(host.git_surface_props("m1", Some("p1"))["selected"].is_null());
    }

    #[test]
    fn git_surface_error_states_classify() {
        let mut host = SurfaceDataHost::new();
        host.frame_now_ms = 1000;
        // Plugin missing → boundary classification, not a fake list.
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_not_installed", "message": "no plugin"}));
        host.git_status_result("m1", "p1", &f);
        let props = host.git_surface_props("m1", Some("p1"));
        assert_eq!(props["status"]["kind"], "unavailable");
        assert_eq!(props["status"]["reason"], "not_installed");

        // Non-repo → repo_error with its contract code.
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "not_a_repo", "message": "not a git repository"}));
        host.git_status_result("m1", "p1", &f);
        let props = host.git_surface_props("m1", Some("p1"));
        assert_eq!(props["status"]["kind"], "repo_error");
        assert_eq!(props["status"]["code"], "not_a_repo");

        // Files failure surfaces as a classified error slot.
        git_surface_ready(&mut host);
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "git_error", "message": "boom"}));
        host.git_files_result("m1", "p1", &f);
        let props = host.git_surface_props("m1", Some("p1"));
        assert_eq!(props["files"]["state"], "error");
        assert_eq!(props["files"]["error"]["kind"], "repo_error");
    }

    #[test]
    fn git_surface_ensure_dedupes_and_refresh_invalidates() {
        let mut host = SurfaceDataHost::new();
        // Epoch-scale clock — the TTL math assumes real `now_ms`.
        host.frame_now_ms = 1_000_000;
        let bridge = BridgeHost::for_test();
        host.ensure_git_surface(&bridge, "m1", "p1", 1_000_000);
        // capability + status issued once; files waits on both.
        assert_eq!(host.pending.len(), 2);
        host.ensure_git_surface(&bridge, "m1", "p1", 1_000_000);
        assert_eq!(host.pending.len(), 2);

        host.git_capability_result("m1", &frame(true, git_capability_doc()));
        host.git_status_result("m1", "p1", &frame(true, git_status_doc()));
        // ensure now issues the files read (capability + files
        // supported, status ready).
        host.ensure_git_surface(&bridge, "m1", "p1", 1_000_000);
        let files_pending = host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::GitFiles { .. }));
        assert!(files_pending);
        // Settle the files read and drain the ledger so the refresh
        // assertions below measure only the re-issue.
        host.git_files_result("m1", "p1", &frame(true, git_files_doc()));
        host.pending.clear();

        // Explicit refresh forces every slot stale → status + files
        // (and any open diff) re-issue on the next ensure.
        host.git_action(&bridge, "m1", "p1", "click:Git refresh", 1_000_000);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::GitStatus { .. })));
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::GitFiles { .. })));
    }
}
