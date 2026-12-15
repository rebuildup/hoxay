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

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use herdr_bridge::plugins::{plugin_herdr_skew, PluginListEntry};
use serde_json::{json, Map, Value};

use crate::bridge_host::{BridgeHost, PluginCallSpec, RpcResultFrame};
use crate::git::{
    classify_git_error, git_pr_status_args, git_pr_status_from_doc, git_status_from_doc,
    GitClassified, GitPrStatusResult, GitStatusReport, GitStatusState, GitStore, GIT_PLUGIN_ID,
    GIT_REMOTE_TIMEOUT_MS,
};
use crate::project_scripts::{
    classify_project_scripts_error, project_scripts_list_args, project_scripts_list_from_doc,
    project_scripts_logs_args, project_scripts_results_args, project_scripts_run_args,
    project_scripts_stop_args, projects_capability_from_doc, projects_list_args,
    projects_list_from_doc, repo_ambiguous_repo_roots, script_logs_from_doc,
    script_results_from_doc, script_run_result_from_doc, script_stop_from_doc, scripts_error_text,
    ProjectScript, ProjectScriptsListResult, ProjectSummary, ProjectsCapability,
    ProjectsCapabilityCache, ProjectsListResult, ScriptLogsResult, ScriptRun,
    PROJECTS_PLUGIN_ID,
};
use crate::projects as projects_domain;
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
    bad_output as automations_bad_output, automations_capability_from_doc,
    automations_delete_args, automations_list_args, automations_list_from_doc,
    automations_reconcile_args, automations_run_now_args, automations_runs_args,
    automations_runs_from_doc, automations_set_enabled_args,
    capability_ok as automations_capability_ok, classify_automations_error,
    mutation_error_text, AutomationsCapabilityProbe, AutomationsDialog,
    AutomationsMachineStatus, AutomationsRun, AutomationsRunsState, AutomationsStore,
    AutomationsTask, AutomationsUnavailableReason, PendingAutomation, PendingAutomationKind,
    AUTOMATIONS_PLUGIN_ID, RUNS_LIMIT,
};
use crate::conversations::{
    capability_from_doc as conversations_capability_from_doc,
    capability_ok as conversations_capability_ok, classify_conversations_error,
    error_text as conversations_error_text, event_key as conversations_event_key,
    history_args, history_from_doc, index_from_doc, index_notice_text, search_args,
    search_from_doc, sessions_args, sessions_from_doc, show_args, show_from_doc,
    show_ref as model_show_ref, ConversationsDialog, ConversationsEvent,
    ConversationsMachineStatus, ConversationsSearchResult, ConversationsSession,
    ConversationsShowPage, ConversationsShowState, ConversationsStore, ReadOptions,
    ConversationsUnavailableReason, SessionHistory, CONVERSATIONS_PLUGIN_ID,
    HISTORY_PAGE_LIMIT, SEARCH_PAGE_LIMIT,
};
use crate::secrets::{
    capability_ok as secrets_capability_ok, classify_secrets_error,
    error_text as secrets_error_text, secrets_capability_from_doc, secrets_inject_args,
    secrets_inject_from_doc, secrets_resolve_args, secrets_resolve_from_doc, secrets_run_args,
    supports as secrets_supports, SecretsCapability, SecretsCapabilityCache, SecretsError,
    SecretsInjectOptions,
    SecretsInjectResult, SecretsMachineStatus, SecretsReachability, SecretsResolveReport,
    SecretsStore, SecretsUnavailableReason, SECRETS_PLUGIN_ID,
};
use crate::usage::{
    aggregation_args, capability_from_doc as usage_capability_from_doc,
    capability_ok as usage_capability_ok, classify_usage_error, describe_usage_error,
    divergence_from_doc, quota_args, quota_from_doc, usage_cost_from_doc, usage_report_from_doc,
    QuotaArgs, UsageBreakdownEntry, UsageBreakdowns, UsageCacheInfo,
    UsageCacheTokenProvider, UsageCapability, UsageCapabilityProbe, UsageCostBlock,
    UsageCostModelRow, UsageCostReport, UsageCoverage, UsageDialog, UsageDivergenceComparison,
    UsageDivergenceMeasured, UsageDivergenceQuota, UsageDivergenceReport, UsageErrorInfo,
    UsageMachineStatus, UsagePricingInfo, UsageQuotaAccount, UsageQuotaHub, UsageQuotaProvider,
    UsageQuotaReport, UsageQuotaWindow, UsageReport, UsageSource, UsageStore,
    UsageTotals, UsageUnavailableReason, UsageUnpricedModel, USAGE_AGGREGATION_TIMEOUT_MS,
    USAGE_PLUGIN_ID,
};
use protocol_codec::{SessionSnapshot, WorktreeListEntry, WorktreeListResult, WorkspaceInfo};

/// Capture-harness readiness hook (#1015): when
/// `HOXAY_CPUI_SURFACE_READY_FILE` is set, the first surface props
/// build that reports a non-`loading` status creates the file so
/// `scripts/capture22/cpui.sh` can wait for the right-panel surface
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
    /// `probe --all` — user-initiated live probe (MachinesSurfaceState).
    MachinesProbeAll { machine: String },
    /// `probe <selector>` — one saved machine's live probe.
    MachinesRowProbe { machine: String, selector: String },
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
    /// `worktree.list` for the `worktrees` surface — the component's
    /// own fetch (canonical `WorktreesSurface.load`, independent of
    /// the `wt-` branch-index cache in `worktrees.rs`).
    WorktreesList { scope: String, request_key: String },
    /// `worktree.open`/`create`/`remove` awaiting its verdict.
    WorktreesMutation {
        scope: String,
        method: &'static str,
    },
    /// `plugin_list` step of the mcp refresh chain (#454).
    McpPluginList { machine: String },
    /// `capability` step — terminal read of the mcp refresh chain.
    McpCapability { machine: String },
    /// `plugin_list` step of the usage refresh chain (#417).
    UsagePluginList { machine: String },
    /// `capability` step of the usage refresh chain — on pass the
    /// `quota` read follows (stashed contract/version ride the frame).
    UsageCapability { machine: String },
    /// `quota` step — terminal read of the usage refresh chain.
    UsageQuota {
        machine: String,
        contract: String,
        version: String,
    },
    /// `capability` probe for the open surface's conversations-index
    /// warning — the `usageCapability` 30s/10s TTL cache path,
    /// distinct from the refresh chain's inline capability read.
    UsageSurfaceCapability { machine: String },
    /// One lazy section fetch (`usage`/`cost`/`divergence`) under the
    /// issued options signature — stale keys drop like the TS
    /// `cancelled` cleanup.
    UsageSection {
        machine: String,
        section: &'static str,
        key: String,
    },
    /// `plugin_list` step of the automations refresh chain.
    AutomationsPluginList { machine: String },
    /// `capability` step of the automations refresh chain.
    AutomationsCapability { machine: String },
    /// `list` step — terminal read of the automations refresh chain;
    /// the contract/version ride the frame for `apply_ready`.
    AutomationsList {
        machine: String,
        contract: String,
        version: String,
    },
    /// `capability` probe for the open surface's mutation gating —
    /// the `automationsCapability` 30s/10s TTL cache path, distinct
    /// from the refresh chain's inline capability read.
    AutomationsSurfaceCapability { machine: String },
    /// Lazy `runs --task <id> --limit 20` read for an expanded row;
    /// `apply_runs` drops it when the task collapsed meanwhile (the
    /// TS `cancelled` guard).
    AutomationsRuns { machine: String, task_id: String },
    /// One confirm-gated lifecycle mutation (`set-enabled` /
    /// `run-now` / `delete` / header `reconcile`); `enabled` carries
    /// the `set-enabled` argument.
    AutomationsMutation {
        machine: String,
        command: &'static str,
        task_id: Option<String>,
        enabled: Option<bool>,
    },
    /// `plugin_list` step of the conversations refresh chain.
    ConversationsPluginList { machine: String },
    /// `capability` step of the conversations refresh chain.
    ConversationsCapability { machine: String },
    /// `sessions` step — terminal read; contract/version ride the
    /// frame for `apply_ready`.
    ConversationsSessions {
        machine: String,
        contract: String,
        version: String,
    },
    /// `capability` probe for the surface's `cap` prop — the
    /// `conversationsCapability` 30 s/10 s TTL cache path, distinct
    /// from the refresh chain's inline capability read.
    ConversationsSurfaceCapability { machine: String },
    /// `history` read — first page on session expand (`cursor: None`)
    /// or `Load more` (`cursor: Some`); `seq` is the issued
    /// `historySeq` generation for the stale-drop guard.
    ConversationsHistory {
        machine: String,
        session_key: String,
        cursor: Option<String>,
        seq: u64,
    },
    /// `show` read for an expanded event row; `seq` is the issued
    /// `showSeq` generation.
    ConversationsShow {
        machine: String,
        event_key: String,
        session_key: String,
        reference: String,
        seq: u64,
    },
    /// `search` read — first page (`cursor: None`) or `Load more`.
    ConversationsSearch {
        machine: String,
        query: String,
        cursor: Option<String>,
    },
    /// `index` mutation (`Index now`) — 120 s bridge-max timeout.
    ConversationsIndex { machine: String },
    /// `plugin_list` step of the secrets refresh chain.
    SecretsPluginList { machine: String },
    /// `capability` step — terminal read of the secrets refresh
    /// chain (the capability document IS the eager read).
    SecretsCapability { machine: String },
    /// `capability --probe` — `ProviderSection`'s on-demand
    /// reachability probe.
    SecretsProbe { machine: String },
    /// `resolve --binding ...` — `ResolveSection`'s metadata-only
    /// preview; `names` are the selected binding names at dispatch.
    SecretsResolve {
        machine: String,
        names: Vec<String>,
    },
    /// `run --binding ... -- <cmd>` — confirm-gated mutation; the
    /// 120 s bridge timeout rides the call like the TS `timeoutMs`.
    SecretsRun {
        machine: String,
        names: Vec<String>,
        command: String,
        args: Vec<String>,
    },
    /// `inject --binding ... --surface ...` — confirm-gated mutation.
    SecretsInject {
        machine: String,
        names: Vec<String>,
        options: SecretsInjectOptions,
    },
    /// `status` read for the context card's Version Control slice —
    /// the `useGitStatus` 15 s TTL path, deduped per pane.
    CardGitStatus { machine: String, pane_id: String },
    /// One TTL-cached context-card slice read (`sliceCache` port,
    /// issue #567): `pr:{pane}` / `projects` / `scripts:{project}:{root}`
    /// / `checkpoints:{root}`.
    CardSlice {
        machine: String,
        kind: CardSliceKind,
        key: String,
    },
    /// `scripts run` mutation from the card's Project scripts rows —
    /// success/failure lands as a `pushNotice` like the TS
    /// `runScript` catch/finally.
    CardScriptRun {
        machine: String,
        project_id: String,
        name: String,
        repo: Option<String>,
    },
    /// `capability` probe for the open projects surface's `cap` prop —
    /// the `projectsCapability` 30 s/10 s TTL cache path. Unlike the
    /// store-backed surfaces this is a direct `plugin_call` (the TS
    /// `callProjects` helper issues no `plugin_list` gate).
    ProjectsSurfaceCapability { machine: String },
    /// `list [--all]` — the surface's registry read; `all` rides the
    /// frame only for debugging (the result applies unconditionally,
    /// matching the TS promise ordering).
    ProjectsList { machine: String, all: bool },
    /// `repos list <id>` — the detail section's live repo inspection.
    ProjectsRepos { machine: String, project_id: String },
    /// `settings get <id>` — the detail section's overrides read.
    ProjectsSettings { machine: String, project_id: String },
    /// `discover` — the on-demand session-pane repo discovery read.
    ProjectsDiscover { machine: String },
    /// Registry mutation (`register`/`update`/flag/settings/repos) —
    /// `op` carries the argv inputs plus the notice/refresh context
    /// the result handler derives.
    ProjectsMutation { machine: String, op: ProjectsMutationOp },
    /// `capability` probe for the open project-scripts surface's
    /// `cap` prop — the `projectScriptsCapability` TTL-cache path
    /// (shares `projects_capability_cache` with the projects
    /// surface; both probe the same plugin contract).
    ScriptsSurfaceCapability { machine: String },
    /// `list` — the projects picker's registry read
    /// (`fetchProjectsList`, no `--all`).
    ScriptsProjectsList { machine: String },
    /// `scripts results` — the runs picker's run-record read.
    ScriptsRunsList { machine: String },
    /// `scripts list <project> [--repo PATH]` — the scripts pane
    /// read. `sig` is the effect signature the fetch was issued
    /// under; the result drops when the signature has since moved
    /// (the TS `cancelled` cleanup parity).
    ScriptsScriptsList {
        machine: String,
        sig: ScriptsEffectSig,
    },
    /// `scripts logs <run-id>` — the run detail's bounded log tail.
    /// Applies only while `run_id` is still the selected run's id
    /// (the TS `cancelled` cleanup parity).
    ScriptsLogs { machine: String, run_id: String },
    /// `scripts run|stop` mutation — `op` carries the argv inputs.
    ScriptsMutation { machine: String, op: ScriptsMutationOp },
}

/// The scripts-list effect signature — `(selected project id,
/// effective repo, scripts supported, refresh key)`. Stored on the
/// issued `PendingCall` so a stale response drops like the TS
/// effect's `cancelled` flag.
#[derive(Debug, Clone, PartialEq)]
struct ScriptsEffectSig {
    project_id: Option<String>,
    repo: Option<String>,
    supported: Option<bool>,
    refresh_key: u64,
}

/// One issued project-scripts mutation — argv inputs captured at
/// dispatch (`ProjectScriptsSurface.tsx` `runScript`/`stopRun`).
#[derive(Debug)]
enum ScriptsMutationOp {
    /// `scripts run <project> <name> [--repo PATH] [--shell FAMILY]`.
    Run {
        project_id: String,
        name: String,
        repo: Option<String>,
        shell: String,
    },
    /// `scripts stop <run-id>`.
    Stop { run_id: String },
}

/// One issued projects mutation — argv inputs captured at dispatch
/// plus the context the result handler needs for the `pushNotice`
/// text and the post-mutation refresh (`ProjectsSurface.tsx`
/// `useProjectsMutation`/`mutate`/`onRegistered`).
#[derive(Debug)]
enum ProjectsMutationOp {
    /// Detail rename — `update <id> --title T`.
    Rename { project_id: String, title: String },
    /// `pin|unpin|archive|unarchive <id>` — `command` is the flag
    /// word, `label` the notice verb ("Pin", "Unarchive", …).
    Flag {
        project_id: String,
        command: &'static str,
        label: String,
    },
    /// `repos add|remove <id> --path DIR…`.
    Repos {
        project_id: String,
        action: &'static str,
        paths: Vec<String>,
    },
    /// `settings set <id> <key> <value>` — `key` is already trimmed,
    /// `value` verbatim (the TS passes `settingValue` untrimmed).
    SettingsSet {
        project_id: String,
        key: String,
        value: String,
    },
    /// `settings unset <id> <key>`.
    SettingsUnset { project_id: String, key: String },
    /// Register form submit — `register <path> [--title T] [--id ID]`.
    Register { path: String, title: String, id: String },
    /// Discover-row quick register — `register <root>`.
    DiscoverRegister { root: String },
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

/// Surface-local UI state for the `worktrees` surface — the
/// `WorktreesSurface` component's `useState` slots (`listState`,
/// `error`, `busy`, `confirmRemove`, `forceRemove`), keyed by
/// right-panel scope. The branch/base/label create-form fields are NOT
/// here: they live in `MountCx.worktrees` as real `ui.text_input`
/// buffers (the component owns them; actions read them back through
/// `MountCx`).
#[derive(Debug, Default)]
pub struct WorktreesUiState {
    /// The `listParams`-derived request key the surface currently
    /// resolves against (`null` when unresolvable — canonical
    /// `requestKey === null` renders the not-a-repo empty state).
    pub request_key: Option<String>,
    /// Last completed `worktree.list` outcome keyed by its request
    /// key — canonical `listState {key, result, error}`; a stale key
    /// reads as "loading" exactly like the TS `current` gate.
    pub outcome: Option<(String, Result<WorktreeListResult, String>)>,
    /// Request keys with a `worktree.list` call in flight.
    pub inflight: HashSet<String>,
    /// Set when a (re)fetch is owed — mount/key-change parity with the
    /// canonical effect, plus the post-mutation `load()`.
    pub reload: bool,
    /// Mutation failure text (`Worktree action failed` alert).
    pub error: Option<String>,
    /// `busy` — the in-flight mutation key (`open:{path}`,
    /// `remove:{path}`, `create`); any `Some` disables every action.
    pub busy: Option<String>,
    /// `confirmRemove` — `(requestKey, entry)` pending removal
    /// confirmation; the canonical key gate (`confirmRemove.key ===
    /// requestKey`) closes the dialog by derivation on repo switch.
    pub confirm: Option<(String, WorktreeListEntry)>,
    /// `forceRemove` — the confirm dialog's force toggle.
    pub force_remove: bool,
}

impl WorktreesUiState {
    /// Canonical `current` — the stored outcome only counts while its
    /// key matches the live request key.
    fn current(&self) -> Option<&Result<WorktreeListResult, String>> {
        self.outcome
            .as_ref()
            .and_then(|(k, v)| (Some(k) == self.request_key.as_ref()).then_some(v))
    }

    /// `result` — `current?.result ?? null`.
    fn result(&self) -> Option<&WorktreeListResult> {
        self.current().and_then(|r| r.as_ref().ok())
    }

    /// `listError` — `current?.error ?? null`.
    fn list_error(&self) -> Option<&str> {
        self.current().and_then(|r| r.as_ref().err().map(String::as_str))
    }

    /// `loading` — `requestKey !== null && current === null`.
    fn loading(&self) -> bool {
        self.request_key.is_some() && self.current().is_none()
    }
}

/// `PendingMutation` — the secrets confirm dialog's payload
/// (`SecretsSurface.tsx`): inject carries the built options, run
/// carries the trimmed command + raw args string (split on
/// whitespace at confirm like the TS `cmdArgs`).
#[derive(Debug, Clone)]
pub enum SecretsPending {
    Inject { options: SecretsInjectOptions },
    Run { command: String, args: String },
}

/// Surface-local UI state for the `secrets` surface — every
/// component `useState` slot the canonical `SecretsSurface` /
/// `ProviderSection` / `ResolveSection` / `MutationsSection` own,
/// kept per machine like `ConversationsDialog`. The six text inputs
/// are NOT here: they live in `MountCx.named_inputs` as real
/// `ui.text_input` buffers; `ensure_secrets` mirrors them back each
/// frame (the `conversations` search-input pattern).
#[derive(Debug)]
pub struct SecretsDialog {
    /// `selected` — the binding-name set the cards toggle; the
    /// surface resolves `selectedBindings` in capability order.
    pub selected: std::collections::BTreeSet<String>,
    /// `SecretsSurface.refreshing` — the manual Refresh button's
    /// in-flight flag (distinct from the store's inflight dedup).
    pub refreshing: bool,
    /// `ProviderSection` slots.
    pub probing: bool,
    pub probe: Option<SecretsReachability>,
    pub probe_error: Option<String>,
    /// `ResolveSection` slots.
    pub resolve_report: Option<SecretsResolveReport>,
    pub resolve_loading: bool,
    pub resolve_error: Option<String>,
    /// `MutationsSection` slots.
    pub pending: Option<SecretsPending>,
    pub busy: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
    pub inject_result: Option<SecretsInjectResult>,
    /// Form fields — select-driven values stay at their canonical
    /// defaults (`workspace`/`right`) because the fixture's closed
    /// `Select` emits no change events (recorded diff).
    pub inject_surface: String,
    pub inject_workspace: String,
    pub inject_target_pane: String,
    pub inject_direction: String,
    pub inject_cwd: String,
    pub inject_label: String,
    pub run_command: String,
    pub run_args: String,
}

impl SecretsDialog {
    pub fn new(_machine: &str) -> Self {
        Self {
            selected: std::collections::BTreeSet::new(),
            refreshing: false,
            probing: false,
            probe: None,
            probe_error: None,
            resolve_report: None,
            resolve_loading: false,
            resolve_error: None,
            pending: None,
            busy: false,
            notice: None,
            error: None,
            inject_result: None,
            inject_surface: "workspace".to_string(),
            inject_workspace: String::new(),
            inject_target_pane: String::new(),
            inject_direction: "right".to_string(),
            inject_cwd: String::new(),
            inject_label: String::new(),
            run_command: String::new(),
            run_args: String::new(),
        }
    }

    /// `selectedBindings`/`selectedNames` — capability-order filter
    /// of the selection, exactly like the TS `useMemo` chain.
    fn selected_names(&self, capability: Option<&SecretsCapability>) -> Vec<String> {
        capability
            .map(|cap| {
                cap.bindings
                    .iter()
                    .filter(|b| self.selected.contains(&b.name))
                    .map(|b| b.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Projects `cap` tri-state — `undefined` probing, `null` boundary
/// failure, doc ready (`ProjectsSurface.tsx` `cap` useState).
#[derive(Debug)]
enum ProjectsCap {
    Probing,
    Unavailable,
    Ready(ProjectsCapability),
}

/// `DetailSection`'s `useState` slots — mounted iff a project is
/// selected; the canonical unmount destroys all of it, so the port
/// keeps it inside an `Option` on the surface state.
#[derive(Debug)]
struct ProjectsDetailState {
    /// Last applied repos/settings effect signature
    /// `(project_id, repos_supported, settings_supported, refresh_key)`
    /// — the React effect dep stand-in.
    effect_sig: Option<(String, Option<bool>, Option<bool>, u64)>,
    /// Last `(project.id, project.title)` the title-draft effect saw.
    title_synced: Option<(String, String)>,
    title_draft: String,
    repo_paths: String,
    setting_key: String,
    setting_value: String,
    /// `mutations.busy` — one flag shared by every detail mutation.
    busy: bool,
    repos: Option<projects_domain::ProjectRepos>,
    repos_error: Option<String>,
    repos_loading: bool,
    settings: Option<projects_domain::ProjectSettings>,
    settings_error: Option<String>,
    settings_loading: bool,
}

impl ProjectsDetailState {
    fn new(project_id: &str, title: &str) -> Self {
        Self {
            effect_sig: None,
            title_synced: Some((project_id.to_string(), title.to_string())),
            title_draft: title.to_string(),
            repo_paths: String::new(),
            setting_key: String::new(),
            setting_value: String::new(),
            busy: false,
            repos: None,
            repos_error: None,
            repos_loading: false,
            settings: None,
            settings_error: None,
            settings_loading: false,
        }
    }
}

/// `ProjectsSurface` + section `useState` slots per machine — the
/// surface-local state the canonical component owns. There is no
/// shared store: registry reads are per-surface fetches gated on the
/// probed `cap`, not a machine-scoped store like conversations.
#[derive(Debug)]
pub struct ProjectsUiState {
    cap: ProjectsCap,
    list: Option<projects_domain::ProjectsList>,
    list_error: Option<String>,
    list_loading: bool,
    show_archived: bool,
    selected_id: Option<String>,
    /// `refreshKey` — bumped by Refresh and every successful mutation;
    /// both the list and detail effects depend on it (and the list
    /// effect clears `selectedId` on every bump, matching the TS).
    refresh_key: u64,
    /// Last applied list-effect signature `(show_archived,
    /// refresh_key, list_supported)`.
    list_sig: Option<(bool, u64, Option<bool>)>,
    /// `DetailSection` state — `Some` iff a project is selected.
    detail: Option<ProjectsDetailState>,
    /// `DiscoverSection` slots — always mounted in the canonical view
    /// (the cap gate lives inside the view, not the section).
    discover_result: Option<projects_domain::ProjectsDiscover>,
    discover_loading: bool,
    discover_busy_root: Option<String>,
    /// `RegisterSection` slots — mounted iff the `register` mutation
    /// is advertised; fields reset on each mount edge like the TS
    /// `useState("")` initializers.
    register_mounted: bool,
    reg_path: String,
    reg_title: String,
    reg_id: String,
    reg_busy: bool,
    /// Set by a successful register mutation — `ensure_projects`
    /// consumes it to clear the three form fields (the RPC result
    /// handler has no `named_inputs` access).
    reg_clear_pending: bool,
}

impl ProjectsUiState {
    fn new() -> Self {
        Self {
            cap: ProjectsCap::Probing,
            list: None,
            list_error: None,
            list_loading: false,
            show_archived: false,
            selected_id: None,
            refresh_key: 0,
            list_sig: None,
            detail: None,
            discover_result: None,
            discover_loading: false,
            discover_busy_root: None,
            register_mounted: false,
            reg_path: String::new(),
            reg_title: String::new(),
            reg_id: String::new(),
            reg_busy: false,
            reg_clear_pending: false,
        }
    }
}

/// `ProjectScriptsSurface` + section `useState` slots per machine —
/// the surface-local state the canonical component owns
/// (`ProjectScriptsSurface.tsx`). There is no shared store: every
/// read is a per-surface `plugin_call` gated on the probed `cap`.
#[derive(Debug)]
pub struct ScriptsUiState {
    cap: ProjectsCap,
    /// Projects picker — `projectsResult`/`projectsError`/
    /// `projectsLoading`.
    projects: Option<ProjectsListResult>,
    projects_error: Option<String>,
    projects_loading: bool,
    /// `selectedProjectId` — the explicit pick; the `loadProjects`
    /// result handler keeps it valid-or-first like the TS
    /// `setSelectedProjectId` updater.
    selected_project_id: Option<String>,
    /// `repoRoot` — the multi-repo pick; `effectiveRepo` derives it.
    repo_root: Option<String>,
    /// `shell` — `"auto"` default; only explicit families reach argv.
    shell: String,
    /// Scripts pane — `scriptsResult`/`scriptsError`/`scriptsLoading`
    /// + the fixture's `busyName` extension.
    scripts: Option<ProjectScriptsListResult>,
    scripts_error: Option<String>,
    scripts_loading: bool,
    busy_name: Option<String>,
    /// Runs pane — `runs`/`runsError`/`runsLoading`.
    runs: Option<Vec<ScriptRun>>,
    runs_error: Option<String>,
    runs_loading: bool,
    selected_run_id: Option<String>,
    /// Run detail — `runLogs`/`runLogsError`/`runLogsLoading`.
    logs: Option<ScriptLogsResult>,
    logs_error: Option<String>,
    logs_loading: bool,
    stop_busy: bool,
    /// `refreshKey` — bumped by Refresh-runs (`refreshAll`), every
    /// successful `run`, and the runs-pane refresh; the runs and
    /// scripts-list effects depend on it (the projects list effect
    /// does not — `loadProjects` is called directly instead).
    refresh_key: u64,
    /// Last applied projects effect signature `listSupported`.
    projects_sig: Option<Option<bool>>,
    /// Last applied runs effect signature `(scriptsSupported,
    /// refreshKey)`.
    runs_sig: Option<(Option<bool>, u64)>,
    /// Last applied scripts-list effect signature.
    scripts_sig: Option<ScriptsEffectSig>,
    /// Last applied project-reset effect signature — the resolved
    /// `selectedProject?.id`.
    reset_sig: Option<Option<String>>,
    /// Last applied logs effect signature — the resolved
    /// `detailRunId`.
    logs_sig: Option<Option<String>>,
}

impl ScriptsUiState {
    fn new() -> Self {
        Self {
            cap: ProjectsCap::Probing,
            projects: None,
            projects_error: None,
            projects_loading: false,
            selected_project_id: None,
            repo_root: None,
            shell: "auto".to_string(),
            scripts: None,
            scripts_error: None,
            scripts_loading: false,
            busy_name: None,
            runs: None,
            runs_error: None,
            runs_loading: false,
            selected_run_id: None,
            logs: None,
            logs_error: None,
            logs_loading: false,
            stop_busy: false,
            refresh_key: 0,
            projects_sig: None,
            runs_sig: None,
            scripts_sig: None,
            reset_sig: None,
            logs_sig: None,
        }
    }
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
    contract: String,
    version: String,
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

/// All product surface data. One instance lives on `ProductApp`;
/// `poll` runs once per frame before render.
#[derive(Default)]
pub struct SurfaceDataHost {
    machines: MachinesStore,
    /// `MachinesSurfaceState` per host machine — the surface-local
    /// useState slots (probing_all, row probes).
    machines_ui: HashMap<String, MachinesSurfaceState>,
    /// Machines refresh chains in flight (capability→list contract
    /// verdict stashed for the list step).
    machines_flow: HashMap<String, MachinesFlow>,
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
    worktrees_ui: HashMap<String, WorktreesUiState>,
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
    usage_dialogs: HashMap<String, UsageDialog>,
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
    automations_dialogs: HashMap<String, AutomationsDialog>,
    /// Machines with a user-initiated automations refresh in flight —
    /// the surface's `refreshing` prop.
    automations_refreshing: HashSet<String>,
    /// Last seen `MachineInfo.status` per machine for the automations
    /// lifecycle wiring (`initAutomations` online-transition arm).
    automations_status: HashMap<String, String>,
    /// `pushNotice` queue — mutation/reconcile outcomes drain into the
    /// shell toast pipeline once per frame.
    automations_notices: Vec<AutomationsNotice>,
    /// Conversations store (`conversations.ts` port) — plugin discovery
    /// → capability → `sessions` per machine, 15 s snapshot throttle.
    conversations: ConversationsStore,
    /// Open `ConversationsSurface` dialogs per machine — expansion,
    /// paged histories, search, `show` slots, index busy
    /// (`ConversationsDialog` port).
    conversations_dialogs: HashMap<String, ConversationsDialog>,
    /// Machines with a user-initiated conversations refresh in flight —
    /// the surface's `refreshing` prop.
    conversations_refreshing: HashSet<String>,
    /// Last seen `MachineInfo.status` per machine for the conversations
    /// lifecycle wiring (`initConversations` online-transition arm).
    conversations_status: HashMap<String, String>,
    /// `pushNotice` queue — `Index now` outcomes.
    conversations_notices: Vec<AutomationsNotice>,
    /// Secrets store (`secrets.ts` port) — plugin discovery →
    /// `capability` per machine; the capability document IS the read.
    secrets: SecretsStore,
    /// `secretsCapability`'s 30 s/10 s TTL cache — the probe path is
    /// unused by the surface today (the refresh chain reads
    /// capability inline) but the port keeps parity for future
    /// consumers.
    #[allow(dead_code)]
    secrets_capability_cache: SecretsCapabilityCache,
    /// Open `SecretsSurface` dialogs per machine — selection,
    /// provider probe, resolve report, mutation form + pending
    /// confirm (`SecretsDialog` port of the four section
    /// components' `useState` slots).
    secrets_dialogs: HashMap<String, SecretsDialog>,
    /// Last seen `MachineInfo.status` per machine for the secrets
    /// lifecycle wiring (`initSecrets` online-transition arm).
    secrets_status: HashMap<String, String>,
    /// `initSecrets`' `scheduleRefresh` debounce — last delivered
    /// `snapshot_seq` and the 800 ms quiet deadline after which every
    /// known machine revalidates (the TS `onSnapshot` timer port).
    secrets_last_snapshot_seq: u64,
    secrets_quiet_deadline: Option<u64>,
    secrets_quiet_fired: bool,
    /// Projects surface state per machine (`ProjectsSurface` +
    /// section `useState` port, issue #252 surface wiring).
    projects_ui: HashMap<String, ProjectsUiState>,
    /// `projectsCapability`'s 30 s/10 s TTL cache + inflight dedup —
    /// the shared `ProjectsCapabilityCache` (`project_scripts.rs`).
    projects_capability_cache: ProjectsCapabilityCache,
    /// `pushNotice` queue — projects mutation/discover outcomes.
    projects_notices: Vec<AutomationsNotice>,
    /// Project-scripts surface state per machine
    /// (`ProjectScriptsSurface` + section `useState` port).
    scripts_ui: HashMap<String, ScriptsUiState>,
    /// `pushNotice` queue — scripts run/stop outcomes.
    scripts_notices: Vec<AutomationsNotice>,
    /// `useGitStatus` store (`git.ts` port) — the context card's
    /// Version Control status slice; the git surface driver reuses it
    /// when that surface lands.
    git: GitStore,
    /// Pane keys (`{machine}\n{pane}`) with a `status` read in flight —
    /// the `refreshGitStatus` `inflight` dedupe.
    card_git_inflight: HashSet<String>,
    /// `sliceCache` entries for the card's plugin slices —
    /// `sliceCacheKey(machine, key)` → slice + stamp.
    card_slices: HashMap<String, CardSliceEntry>,
    /// Slice keys with an rpc in flight — `sliceInflight` dedupe.
    card_inflight: HashSet<String>,
    /// `busyScript` — script names with a `scripts run` in flight,
    /// keyed `{scope}\n{project_id}\n{name}`.
    card_script_busy: HashSet<String>,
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
        for frame in bridge.drain_rpc_results() {
            if !self.pending.contains_key(&frame.id) {
                passthrough.push(frame);
                continue;
            }
            self.handle_rpc_result(&frame, bridge);
        }
    }

    /// Ensure the machines surface for `machine` has fresh data —
    /// the TS surface's mount effect: refresh when due and not already
    /// in flight.
    pub fn ensure_machines(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.machines.refresh_due(machine, now_ms) || self.machines.is_refreshing(machine) {
            return;
        }
        if !self.machines.begin_refresh(machine, now_ms) {
            return;
        }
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
        let _ = bridge.send_client_frame(frame);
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
            "click:Refresh machines" => {
                self.machines.end_refresh(machine);
                self.ensure_machines(bridge, machine, now_ms);
            }
            "click:Probe all" => self.start_probe_all(bridge, machine),
            // Row probes carry the saved-machine id via the button's
            // `eventId` (`click:Probe:{id}`); the accessible name stays
            // "Probe"/"Probing…".
            e if e.starts_with("click:Probe:") => {
                let selector = &e["click:Probe:".len()..];
                if !selector.is_empty() {
                    self.start_row_probe(bridge, machine, selector);
                }
            }
            _ => {}
        }
    }

    fn start_probe_all(&mut self, bridge: &BridgeHost, machine: &str) {
        let ui = self.machines_ui(machine);
        if ui.probing_all {
            return;
        }
        ui.probing_all = true;
        ui.probe_error = None;
        let id = self.call_id("machines-probe");
        self.pending.insert(
            id.clone(),
            PendingCall::MachinesProbeAll {
                machine: machine.to_string(),
            },
        );
        let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (MACHINES_PLUGIN_ID).to_string(),
                command: ("probe").to_string(),
                args: machines_probe_args(None),
                stdin: None,
                timeout_ms: Some(120_000),
            },
            &id);
    }

    /// `probeRow(id)` — one saved machine's live probe. The selector is
    /// the saved-machine id (the TS passes `item.machine.id`).
    fn start_row_probe(&mut self, bridge: &BridgeHost, machine: &str, selector: &str) {
        let ui = self.machines_ui(machine);
        if ui.row_probe(selector).busy {
            return;
        }
        ui.row_probe(selector).busy = true;
        ui.row_probe(selector).error = None;
        let id = self.call_id("machines-probe-row");
        self.pending.insert(
            id.clone(),
            PendingCall::MachinesRowProbe {
                machine: machine.to_string(),
                selector: selector.to_string(),
            },
        );
        let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (MACHINES_PLUGIN_ID).to_string(),
                command: ("probe").to_string(),
                args: machines_probe_args(Some(selector)),
                stdin: None,
                timeout_ms: Some(120_000),
            },
            &id);
    }

    /* ------------------------- rpc_result routing -------------------- */

    fn handle_rpc_result(&mut self, frame: &RpcResultFrame, bridge: &BridgeHost) {
        let Some(pending) = self.pending.remove(&frame.id) else {
            return;
        };
        match pending {
            PendingCall::MachinesPluginList { machine } => {
                self.machines_plugin_list_result(&machine, frame, bridge);
            }
            PendingCall::MachinesCapability { machine } => {
                self.machines_capability_result(&machine, frame, bridge);
            }
            PendingCall::MachinesList { machine } => {
                self.machines_list_result(&machine, frame);
            }
            PendingCall::MachinesProbeAll { machine } => {
                self.machines_probe_result(&machine, frame, bridge, true);
            }
            PendingCall::MachinesRowProbe { machine, selector } => {
                self.machines_row_probe_result(&machine, &selector, frame, bridge);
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
            PendingCall::WorktreesList {
                scope,
                request_key,
            } => {
                self.worktrees_list_result(&scope, &request_key, frame);
            }
            PendingCall::WorktreesMutation { scope, method } => {
                self.worktrees_mutation_result(&scope, method, frame);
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
            PendingCall::UsageSurfaceCapability { machine } => {
                self.usage_surface_capability_result(&machine, frame, self.frame_now_ms);
            }
            PendingCall::UsageSection {
                machine,
                section,
                key,
            } => {
                self.usage_section_result(&machine, section, &key, frame);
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
            PendingCall::AutomationsSurfaceCapability { machine } => {
                self.automations_surface_capability_result(&machine, frame, self.frame_now_ms);
            }
            PendingCall::AutomationsRuns { machine, task_id } => {
                self.automations_runs_result(&machine, &task_id, frame);
            }
            PendingCall::AutomationsMutation {
                machine,
                command,
                task_id,
                enabled,
            } => {
                self.automations_mutation_result(
                    &machine,
                    command,
                    task_id.as_deref(),
                    enabled,
                    frame,
                    bridge,
                    self.frame_now_ms,
                );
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
            PendingCall::ConversationsSurfaceCapability { machine } => {
                self.conversations_surface_capability_result(&machine, frame, self.frame_now_ms);
            }
            PendingCall::ConversationsHistory {
                machine,
                session_key,
                cursor,
                seq,
            } => {
                self.conversations_history_result(&machine, &session_key, cursor.as_deref(), seq, frame);
            }
            PendingCall::ConversationsShow {
                machine,
                event_key,
                session_key,
                reference,
                seq,
            } => {
                self.conversations_show_result(
                    &machine,
                    &event_key,
                    &session_key,
                    &reference,
                    seq,
                    frame,
                );
            }
            PendingCall::ConversationsSearch {
                machine,
                query,
                cursor,
            } => {
                self.conversations_search_result(&machine, &query, cursor.as_deref(), frame);
            }
            PendingCall::ConversationsIndex { machine } => {
                self.conversations_index_result(&machine, frame, bridge, self.frame_now_ms);
            }
            PendingCall::SecretsPluginList { machine } => {
                self.secrets_plugin_list_result(&machine, frame, bridge);
            }
            PendingCall::SecretsCapability { machine } => {
                self.secrets_capability_result(&machine, frame);
            }
            PendingCall::SecretsProbe { machine } => {
                self.secrets_probe_result(&machine, frame);
            }
            PendingCall::SecretsResolve { machine, names } => {
                self.secrets_resolve_result(&machine, &names, frame);
            }
            PendingCall::SecretsRun {
                machine,
                names,
                command,
                args,
            } => {
                self.secrets_mutation_result(&machine, "run", &names, &command, &args, frame);
            }
            PendingCall::SecretsInject {
                machine,
                names,
                options,
            } => {
                self.secrets_inject_result(&machine, &names, &options, frame);
            }
            PendingCall::ProjectsSurfaceCapability { machine } => {
                self.projects_surface_capability_result(&machine, frame, self.frame_now_ms);
            }
            PendingCall::ProjectsList { machine, all } => {
                self.projects_list_result(&machine, all, frame);
            }
            PendingCall::ProjectsRepos {
                machine,
                project_id,
            } => {
                self.projects_repos_result(&machine, &project_id, frame);
            }
            PendingCall::ProjectsSettings {
                machine,
                project_id,
            } => {
                self.projects_settings_result(&machine, &project_id, frame);
            }
            PendingCall::ProjectsDiscover { machine } => {
                self.projects_discover_result(&machine, frame);
            }
            PendingCall::ProjectsMutation { machine, op } => {
                self.projects_mutation_result(&machine, op, frame, bridge);
            }
            PendingCall::ScriptsSurfaceCapability { machine } => {
                self.scripts_surface_capability_result(&machine, frame, self.frame_now_ms);
            }
            PendingCall::ScriptsProjectsList { machine } => {
                self.scripts_projects_result(&machine, frame);
            }
            PendingCall::ScriptsRunsList { machine } => {
                self.scripts_runs_result(&machine, frame);
            }
            PendingCall::ScriptsScriptsList { machine, sig } => {
                self.scripts_scripts_result(&machine, &sig, frame);
            }
            PendingCall::ScriptsLogs { machine, run_id } => {
                self.scripts_logs_result(&machine, &run_id, frame);
            }
            PendingCall::ScriptsMutation { machine, op } => {
                self.scripts_mutation_result(&machine, op, frame, bridge);
            }
            PendingCall::CardGitStatus { machine, pane_id } => {
                self.card_git_status_result(&machine, &pane_id, frame);
            }
            PendingCall::CardSlice {
                machine,
                kind,
                key,
            } => {
                self.card_slice_result(&machine, kind, &key, frame);
            }
            PendingCall::CardScriptRun {
                machine,
                project_id,
                name,
                repo,
            } => {
                self.card_script_run_result(&machine, &project_id, &name, repo.as_deref(), frame);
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
                let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (MACHINES_PLUGIN_ID).to_string(),
                command: ("capability").to_string(),
                args: Vec::new(),
                stdin: None,
                timeout_ms: None,
            },
            &id);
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
                self.machines_flow
                    .insert(machine.to_string(), MachinesFlow { contract, version });
                let id = self.call_id("machines-list2");
                self.pending.insert(
                    id.clone(),
                    PendingCall::MachinesList {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(machine,
            PluginCallSpec {
                plugin: (MACHINES_PLUGIN_ID).to_string(),
                command: ("list").to_string(),
                args: machines_list_args(),
                stdin: None,
                timeout_ms: None,
            },
            &id);
            }
        }
    }

    /// Step 3 — `list` document; success readies with the report,
    /// failure keeps the ready row and sets `listError`.
    fn machines_list_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let flow = self
            .machines_flow
            .get(machine)
            .cloned()
            .unwrap_or(MachinesFlow {
                contract: String::new(),
                version: String::new(),
            });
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

    /// Probe result — outcomes are data; the plugin already recorded
    /// last-known metadata, so the surface re-lists to pick it up
    /// (the TS probe flow ends with a refresh). An `ok` frame whose
    /// document fails `machinesProbeFromDoc` is the TS `badOutput`
    /// throw, surfaced through the same classify path.
    fn machines_probe_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
        all: bool,
    ) {
        let ui = self.machines_ui(machine);
        if all {
            ui.probing_all = false;
            ui.probe_error = probe_frame_error(frame);
        }
        // A settled probe refreshes the list so last-known metadata
        // shows — same as the TS post-probe refresh.
        self.ensure_machines(bridge, machine, u64::MAX);
    }

    /// Row probe result — `probeRow` writes `{busy:false, error}` on
    /// the row slot; `errorText(e)` is `classifyMachinesError`.
    fn machines_row_probe_result(
        &mut self,
        machine: &str,
        selector: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        let ui = self.machines_ui(machine);
        let row = ui.row_probe(selector);
        row.busy = false;
        row.error = probe_frame_error(frame);
        self.ensure_machines(bridge, machine, u64::MAX);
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

    /// `listParams`/`requestKey` resolution — `workspace.worktree` →
    /// `{workspace_id}`; otherwise the workspace's first pane cwd →
    /// `{cwd}`; unresolvable → `None` (canonical `listParams === null`).
    fn worktrees_request(
        workspace: Option<&WorkspaceInfo>,
        snapshot: Option<&SessionSnapshot>,
    ) -> Option<serde_json::Value> {
        let workspace = workspace?;
        let snapshot = snapshot?;
        let ws_id = workspace.workspace_id.as_deref()?;
        if workspace.worktree.is_some() {
            return Some(json!({ "workspace_id": ws_id }));
        }
        let cwd = crate::worktrees::workspace_cwd(
            ws_id,
            snapshot.panes.as_deref().unwrap_or(&[]),
        )?;
        Some(json!({ "cwd": cwd }))
    }

    /// `WorktreesSurface` mount/key-change ensure — issues the
    /// component's own `worktree.list` once per request key (and again
    /// after every successful mutation, the canonical `load()` in
    /// `run()`'s `.then`). Keep-mounted: called for every open
    /// worktrees surface each frame; the `reload`/`inflight` gates make
    /// repeats no-ops.
    pub fn ensure_worktrees(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        workspace: Option<&WorkspaceInfo>,
        snapshot: Option<&SessionSnapshot>,
    ) {
        let params = Self::worktrees_request(workspace, snapshot);
        let request_key = params.as_ref().map(|p| {
            // Canonical `${machine}${JSON.stringify(listParams)}` —
            // serde's compact JSON matches `JSON.stringify` key order
            // for these single-key objects.
            format!(
                "{machine}{}",
                serde_json::to_string(p).unwrap_or_default()
            )
        });
        let ui = self.worktrees_ui.entry(scope.to_string()).or_default();
        if ui.request_key != request_key {
            ui.request_key = request_key.clone();
            ui.reload = true;
        }
        let Some(key) = request_key else { return };
        if !ui.reload || ui.inflight.contains(&key) {
            return;
        }
        ui.reload = false;
        ui.inflight.insert(key.clone());
        let id = self.call_id("wt-list");
        self.pending.insert(
            id.clone(),
            PendingCall::WorktreesList {
                scope: scope.to_string(),
                request_key: key.clone(),
            },
        );
        // Send failure ≈ the canonical `.catch` — store the keyed
        // error outcome instead of leaking the inflight mark.
        if bridge
            .rpc_with_id(machine, "worktree.list", params.unwrap(), &id)
            .is_err()
        {
            self.pending.remove(&id);
            if let Some(ui) = self.worktrees_ui.get_mut(scope) {
                ui.inflight.remove(&key);
                ui.outcome = Some((key, Err("worktree.list send failed".to_string())));
            }
        }
    }

    /// Scope sweep — the canonical surface unmounts (and loses its
    /// `useState`) when its panel scope is not the rendered one, so
    /// only the live scope keeps `worktrees_ui` state. Called once per
    /// `right_panel` render, before the `is_open` early return.
    pub fn worktrees_retain_scope(&mut self, scope: &str) {
        self.worktrees_ui.retain(|k, _| k == scope);
    }

    /// `worktrees.surface` click routing — `click:Open:{path}` /
    /// `click:Focus:{path}` / `click:Remove:{path}` carry the entry
    /// path via the Button `eventId`; the confirm dialog's Cancel /
    /// Remove / Force-removal rows are bare labels. `cx` supplies the
    /// component-owned create-form fields; `workspace_id` is the
    /// canonical `workspace?.workspace_id` mutation fallback.
    pub fn worktrees_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        workspace_id: Option<&str>,
        event: &str,
        cx: &crate::mount::MountCx,
    ) {
        let ui_busy = self
            .worktrees_ui
            .get(scope)
            .map(|u| u.busy.is_some())
            .unwrap_or(false);
        if event == "click:Force removal" {
            if let Some(ui) = self.worktrees_ui.get_mut(scope) {
                ui.force_remove = !ui.force_remove;
            }
            return;
        }
        if event == "click:Cancel" {
            if let Some(ui) = self.worktrees_ui.get_mut(scope) {
                ui.confirm = None;
                ui.force_remove = false;
            }
            return;
        }
        // Confirm-dialog submit — canonical `removeEntry` requires the
        // pinned entry's `open_workspace_id`; guarded again here.
        if event == "click:Remove" {
            let (workspace_id, busy_key, force) = {
                let Some(ui) = self.worktrees_ui.get(scope) else {
                    return;
                };
                if ui.busy.is_some() {
                    return;
                }
                let Some((_, entry)) = ui.confirm.clone() else {
                    return;
                };
                let Some(workspace_id) = entry.open_workspace_id.clone() else {
                    return;
                };
                (
                    workspace_id,
                    format!("remove:{}", entry.path.clone().unwrap_or_default()),
                    ui.force_remove,
                )
            };
            let id = self.call_id("wt-mut");
            let Some(ui) = self.worktrees_ui.get_mut(scope) else {
                return;
            };
            ui.busy = Some(busy_key);
            ui.error = None;
            self.pending.insert(
                id.clone(),
                PendingCall::WorktreesMutation {
                    scope: scope.to_string(),
                    method: "worktree.remove",
                },
            );
            let _ = bridge.rpc_with_id(
                machine,
                "worktree.remove",
                json!({
                    "workspace_id": workspace_id,
                    "force": force,
                }),
                &id,
            );
            return;
        }
        // Create — `createWorktree`; disabled-state parity is enforced
        // by the component, rechecked here against live state.
        if event == "click:New worktree" {
            if ui_busy {
                return;
            }
            let Some(ui) = self.worktrees_ui.get(scope) else {
                return;
            };
            let Some(result) = ui.result().cloned() else {
                return;
            };
            // `sourceWorkspaceId` — `result?.source.source_workspace_id
            // ?? workspace?.workspace_id`.
            let source_workspace_id = result
                .source
                .as_ref()
                .and_then(|s| s.source_workspace_id.clone())
                .or_else(|| workspace_id.map(str::to_string));
            let Some(source_workspace_id) = source_workspace_id else {
                return;
            };
            // Form fields live in `MountCx.worktrees` keyed by scope.
            let fields = cx
                .worktrees
                .get(scope)
                .map(|f| {
                    let fields = f.borrow();
                    let out = (
                        fields.branch.borrow().trim().to_string(),
                        fields.base.borrow().trim().to_string(),
                        fields.label.borrow().trim().to_string(),
                    );
                    out
                })
                .unwrap_or_default();
            let (branch, base, label) = fields;
            let mut params = json!({
                "workspace_id": source_workspace_id,
                "focus": true,
            });
            if !branch.is_empty() {
                params["branch"] = json!(branch);
            }
            if !base.is_empty() {
                params["base"] = json!(base);
            }
            if !label.is_empty() {
                params["label"] = json!(label);
            }
            let ui = self.worktrees_ui.get_mut(scope).unwrap();
            ui.busy = Some("create".to_string());
            ui.error = None;
            let id = self.call_id("wt-mut");
            self.pending.insert(
                id.clone(),
                PendingCall::WorktreesMutation {
                    scope: scope.to_string(),
                    method: "worktree.create",
                },
            );
            let _ = bridge.rpc_with_id(machine, "worktree.create", params, &id);
            return;
        }
        // Per-entry actions — `click:{Open|Focus|Remove}:{path}`.
        for (prefix, is_remove) in [
            ("click:Open:", false),
            ("click:Focus:", false),
            ("click:Remove:", true),
        ] {
            let Some(path) = event.strip_prefix(prefix) else {
                continue;
            };
            if path.is_empty() || ui_busy {
                return;
            }
            let Some(ui) = self.worktrees_ui.get(scope) else {
                return;
            };
            let Some(result) = ui.result() else {
                return;
            };
            let Some(entry) = result
                .worktrees
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|e| e.path.as_deref() == Some(path))
                .cloned()
            else {
                return;
            };
            if is_remove {
                // `setConfirmRemove({entry, key: requestKey ?? ""})` —
                // opens the modal, keyed so a repo switch closes it.
                let key = self
                    .worktrees_ui
                    .get(scope)
                    .and_then(|u| u.request_key.clone())
                    .unwrap_or_default();
                self.worktrees_ui
                    .get_mut(scope)
                    .unwrap()
                    .confirm = Some((key, entry));
                return;
            }
            // `openEntry` — `worktree.open` against the resolved
            // source workspace (`result.source.source_workspace_id ??
            // workspace.workspace_id`).
            let source_workspace_id = result
                .source
                .as_ref()
                .and_then(|s| s.source_workspace_id.clone())
                .or_else(|| workspace_id.map(str::to_string));
            let Some(source_workspace_id) = source_workspace_id else {
                return;
            };
            let ui = self.worktrees_ui.get_mut(scope).unwrap();
            ui.busy = Some(format!("open:{path}"));
            ui.error = None;
            let id = self.call_id("wt-mut");
            self.pending.insert(
                id.clone(),
                PendingCall::WorktreesMutation {
                    scope: scope.to_string(),
                    method: "worktree.open",
                },
            );
            let _ = bridge.rpc_with_id(
                machine,
                "worktree.open",
                json!({
                    "workspace_id": source_workspace_id,
                    "path": path,
                    "focus": true,
                }),
                &id,
            );
            return;
        }
    }

    /// `worktree.list` rpc_result — store the outcome under its
    /// request key (the TS `setListState({key, result, error})`).
    fn worktrees_list_result(
        &mut self,
        scope: &str,
        request_key: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(ui) = self.worktrees_ui.get_mut(scope) else {
            return;
        };
        ui.inflight.remove(request_key);
        let outcome = if frame.ok {
            frame
                .result
                .clone()
                .and_then(|v| serde_json::from_value::<WorktreeListResult>(v).ok())
                .map(Ok)
                .unwrap_or_else(|| Err("malformed worktree.list result".to_string()))
        } else {
            Err(frame
                .error_message()
                .or_else(|| frame.error_code())
                .unwrap_or("worktree.list failed")
                .to_string())
        };
        ui.outcome = Some((request_key.to_string(), outcome));
    }

    /// Mutation rpc_result — canonical `run().finally`: clear `busy`,
    /// surface the verbatim error, reload the list on success, and
    /// (remove only) close the confirm dialog + reset force either way.
    fn worktrees_mutation_result(
        &mut self,
        scope: &str,
        method: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(ui) = self.worktrees_ui.get_mut(scope) else {
            return;
        };
        ui.busy = None;
        if method == "worktree.remove" {
            ui.confirm = None;
            ui.force_remove = false;
        }
        if !frame.ok {
            ui.error = Some(
                frame
                    .error_message()
                    .or_else(|| frame.error_code())
                    .unwrap_or("request failed")
                    .to_string(),
            );
            return;
        }
        // `load()` after a successful mutation — owed refetch.
        ui.reload = true;
    }

    /// `worktrees_props` — the prop bag for
    /// `components::worktrees_surface::render`. All presentational
    /// derivations (`current`/`loading`/`createDisabled`/`repoName`)
    /// happen here so the component stays a faithful view port.
    pub fn worktrees_props(
        &self,
        scope: &str,
        workspace: Option<&WorkspaceInfo>,
    ) -> Value {
        let ui = self.worktrees_ui.get(scope);
        // `listParams !== null` — the request key is `Some` exactly
        // when the last ensure resolved a repo target.
        let has_target = ui.is_some_and(|u| u.request_key.is_some());
        let loading = ui.map(|u| u.loading()).unwrap_or(false);
        let list_error = ui.and_then(|u| u.list_error().map(str::to_string));
        let result = ui.and_then(|u| u.result());
        let entries = result
            .and_then(|r| r.worktrees.clone())
            .unwrap_or_default()
            .iter()
            .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
            .collect::<Vec<_>>();
        let has_result = result.is_some();
        let error = ui.and_then(|u| u.error.clone());
        let busy = ui.map(|u| u.busy.is_some()).unwrap_or(false);
        // `confirmEntry` — `confirmRemove.key === requestKey` gate:
        // a stored key only counts while it matches the live request
        // key (repo switch closes the dialog by derivation).
        let confirm = ui
            .and_then(|u| {
                u.confirm.as_ref().and_then(|(key, entry)| {
                    (u.request_key.as_deref() == Some(key.as_str()) && !key.is_empty())
                        .then(|| serde_json::to_value(entry).unwrap_or(Value::Null))
                })
            });
        let force_remove = ui.map(|u| u.force_remove).unwrap_or(false);
        // `sourceWorkspaceId` — `result?.source.source_workspace_id ??
        // workspace?.workspace_id`.
        let source_workspace_id = result
            .and_then(|r| r.source.as_ref())
            .and_then(|s| s.source_workspace_id.clone())
            .or_else(|| {
                workspace.and_then(|w| w.workspace_id.clone())
            });
        // `createDisabled` — verbatim canonical expression.
        let create_disabled = busy
            || source_workspace_id.is_none()
            || !has_target
            || (!has_result && (list_error.is_some() || error.is_some()));
        let repo_name = result
            .and_then(|r| r.source.as_ref())
            .and_then(|s| s.repo_name.clone())
            .or_else(|| {
                workspace
                    .and_then(|w| w.worktree.as_ref())
                    .and_then(|t| t.repo_name.clone())
            });
        json!({
            "stateKey": scope,
            "hasTarget": has_target,
            "repoName": repo_name,
            "loading": loading,
            "listError": list_error,
            "entries": entries,
            "hasResult": has_result,
            "error": error,
            "busy": busy,
            "confirm": confirm,
            "forceRemove": force_remove,
            "createDisabled": create_disabled,
        })
    }

    /* ---------------------- mcp surface (#454) ---------------------- */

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

    /// `click:Refresh mcp` — the surface's manual refresh: canonical
    /// sets `refreshing` for the promise's duration; the store dedup
    /// returns the in-flight chain when one exists.
    pub fn mcp_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str, now_ms: u64) {
        if event != "click:Refresh mcp" {
            return;
        }
        self.mcp_refreshing.insert(machine.to_string());
        // `refreshMcp` dedups on inflight — when a chain is already
        // running the manual flag still clears at its settle via
        // `mcp_settle`; otherwise start a fresh one.
        if !self.mcp.is_refreshing(machine) {
            self.start_mcp_refresh(bridge, machine, now_ms);
        }
    }

    /// Chain settle — release the store inflight slot and the
    /// surface's `refreshing` flag together (the TS `.finally`).
    fn mcp_settle(&mut self, machine: &str) {
        self.mcp.end_refresh(machine);
        self.mcp_refreshing.remove(machine);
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

    /// `McpSurfaceFixture` props — the live store state plus the
    /// manual `refreshing` flag, in the component's camelCase shape.
    pub fn mcp_props(&self, machine: &str) -> Value {
        let state = self.mcp.state(machine);
        let status = match state.and_then(|s| s.status.as_ref()) {
            None | Some(McpMachineStatus::Loading) => json!({ "kind": "loading" }),
            Some(McpMachineStatus::Ready { contract, version }) => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            Some(McpMachineStatus::Unavailable { reason, detail }) => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
        };
        let capability = state
            .and_then(|s| s.capability.as_ref())
            .map(mcp_capability_json);
        json!({
            "state": {
                "status": status,
                "capability": capability,
                "capabilityError": state.and_then(|s| s.capability_error.clone()),
            },
            "refreshing": self.mcp_refreshing.contains(machine),
        })
    }

    /* ------------------------------ usage (#417) ------------------------ */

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
        inputs: &HashMap<String, Rc<RefCell<String>>>,
    ) {
        // Filter readback — the `stateKey`-named inputs are the
        // `filters` `useState`; edits arm the 400 ms debounce.
        {
            let dialog = self
                .usage_dialogs
                .entry(machine.to_string())
                .or_insert_with(|| UsageDialog::new(machine));
            let mut changed = false;
            for (suffix, slot) in [
                ("provider", &mut dialog.provider),
                ("from", &mut dialog.from),
                ("to", &mut dialog.to),
            ] {
                let key = format!("usage:{machine}:{suffix}");
                if let Some(cell) = inputs.get(&key) {
                    let value = cell.borrow().clone();
                    if *slot != value {
                        *slot = value;
                        changed = true;
                    }
                }
            }
            if changed {
                dialog.note_filters_changed(now_ms);
            }
        }
        // Surface capability probe — `usageCapability(machine)` with
        // the store's 30 s/10 s TTL cache (`cap ?? null` prop).
        {
            let dialog = self.usage_dialogs.get(machine);
            if let Some(d) = dialog {
                if matches!(d.capability, UsageCapabilityProbe::Probing) {
                    match self.usage.cached_capability(machine, now_ms) {
                        Some(Some(cap)) => {
                            if let Some(d) = self.usage_dialogs.get_mut(machine) {
                                d.capability = UsageCapabilityProbe::Ready(cap);
                            }
                        }
                        Some(None) => {
                            if let Some(d) = self.usage_dialogs.get_mut(machine) {
                                d.capability = UsageCapabilityProbe::Failed;
                            }
                        }
                        None => {
                            if self.usage.begin_capability_probe(machine) {
                                let id = self.call_id("usage-cap-probe");
                                self.pending.insert(
                                    id.clone(),
                                    PendingCall::UsageSurfaceCapability {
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
                }
            }
        }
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
        // Lazy sections — `sections_due` folds the mount-immediate
        // first issue, the 400 ms debounce and the issued-key compare.
        let due = self
            .usage_dialogs
            .get(machine)
            .and_then(|d| d.sections_due(now_ms));
        if let Some(key) = due {
            let args = self
                .usage_dialogs
                .get(machine)
                .map(|d| d.aggregation_args())
                .unwrap_or_default();
            let argv = aggregation_args(&args);
            for section in ["usage", "cost", "divergence"] {
                let id = self.call_id("usage-section");
                self.pending.insert(
                    id.clone(),
                    PendingCall::UsageSection {
                        machine: machine.to_string(),
                        section,
                        key: key.clone(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (USAGE_PLUGIN_ID).to_string(),
                    command: (section).to_string(),
                    args: argv.clone(),
                    stdin: None,
                    timeout_ms: Some(USAGE_AGGREGATION_TIMEOUT_MS),
                },
                &id,
            );
            }
            if let Some(d) = self.usage_dialogs.get_mut(machine) {
                d.note_sections_issued(key);
            }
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
        self.usage_dialogs.retain(|m, _| keep.contains(m));
        self.usage_refreshing.retain(|m| keep.contains(m));
        for machine in transitions {
            self.start_usage_refresh(bridge, &machine, now_ms);
        }
    }

    /// `click:Refresh usage` — canonical sets `refreshing` for the
    /// promise's duration; the store dedup returns the in-flight
    /// chain when one exists.
    pub fn usage_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str, now_ms: u64) {
        if event != "click:Refresh usage" {
            return;
        }
        self.usage_refreshing.insert(machine.to_string());
        if !self.usage.is_refreshing(machine) {
            self.start_usage_refresh(bridge, machine, now_ms);
        }
    }

    /// Refresh settle — the TS `.finally` releases the store inflight
    /// slot and the surface `refreshing` flag together.
    fn usage_settle(&mut self, machine: &str) {
        self.usage.end_refresh(machine);
        self.usage_refreshing.remove(machine);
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

    /// `usageCapability` probe settle — TTL-cache the parsed document
    /// (or the boundary failure as `None`) and resolve the dialog's
    /// `cap` slot: `Ready` / `Failed` (`null` ≡ probing over).
    fn usage_surface_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        now_ms: u64,
    ) {
        self.usage.end_capability_probe(machine);
        let parsed = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(usage_capability_from_doc)
        } else {
            None
        };
        self.usage.cache_capability(machine, parsed.clone(), now_ms);
        if let Some(d) = self.usage_dialogs.get_mut(machine) {
            d.capability = match parsed {
                Some(cap) => UsageCapabilityProbe::Ready(cap),
                None => UsageCapabilityProbe::Failed,
            };
        }
    }

    /// One lazy section settle — the TS `cancelled` cleanup drops
    /// results whose options signature was superseded
    /// (`issued_key != key`); success clears the error and keeps any
    /// prior report untouched on failure (canonical `setError` only).
    fn usage_section_result(
        &mut self,
        machine: &str,
        section: &'static str,
        key: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(dialog) = self.usage_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.issued_key.as_deref() != Some(key) {
            return;
        }
        let bad_output = |what: &str| {
            describe_usage_error(
                "plugin_bad_output",
                &format!("usage plugin returned an unrecognized {what} document"),
                None,
            )
        };
        let failure = |frame: &RpcResultFrame| {
            let (code, detail) = rpc_error_parts(frame);
            let fields = frame
                .error
                .as_ref()
                .and_then(|e| e.get("fields"))
                .cloned();
            describe_usage_error(&code, &detail, fields.as_ref())
        };
        match section {
            "usage" => {
                if frame.ok {
                    match frame.result.as_ref().and_then(usage_report_from_doc) {
                        Some(report) => {
                            dialog.usage.report = Some(report);
                            dialog.usage.error = None;
                        }
                        None => dialog.usage.error = Some(bad_output("usage")),
                    }
                } else {
                    dialog.usage.error = Some(failure(frame));
                }
            }
            "cost" => {
                if frame.ok {
                    match frame.result.as_ref().and_then(usage_cost_from_doc) {
                        Some(report) => {
                            dialog.cost.report = Some(report);
                            dialog.cost.error = None;
                        }
                        None => dialog.cost.error = Some(bad_output("cost")),
                    }
                } else {
                    dialog.cost.error = Some(failure(frame));
                }
            }
            "divergence" => {
                if frame.ok {
                    match frame
                        .result
                        .as_ref()
                        .and_then(divergence_from_doc)
                    {
                        Some(report) => {
                            dialog.divergence.report = Some(report);
                            dialog.divergence.error = None;
                        }
                        None => dialog.divergence.error = Some(bad_output("divergence")),
                    }
                } else {
                    dialog.divergence.error = Some(failure(frame));
                }
            }
            _ => {}
        }
    }

    /// `UsageSurfaceFixture` props — live store state + dialog slots
    /// serialized into the component's serde shape (`quotaError`
    /// camelCase per `StateProps`; everything else snake_case).
    pub fn usage_props(&self, machine: &str) -> Value {
        let state = self.usage.state_or_loading(machine);
        let status = match &state.status {
            None | Some(UsageMachineStatus::Loading) => json!({ "kind": "loading" }),
            Some(UsageMachineStatus::Ready { contract, version }) => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            Some(UsageMachineStatus::Unavailable { reason, detail }) => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
        };
        let capability = self
            .usage_dialogs
            .get(machine)
            .and_then(|d| match &d.capability {
                UsageCapabilityProbe::Ready(cap) => Some(usage_capability_json(cap)),
                _ => None,
            });
        let empty_dialog = UsageDialog::new(machine);
        let dialog = self.usage_dialogs.get(machine).unwrap_or(&empty_dialog);
        json!({
            "machine": machine,
            "state": {
                "status": status,
                "quota": state.quota.as_ref().map(usage_quota_report_json),
                "quotaError": state.quota_error.as_ref().map(usage_error_info_json),
            },
            "capability": capability,
            "refreshing": self.usage_refreshing.contains(machine),
            "filters": {
                "provider": dialog.provider,
                "from": dialog.from,
                "to": dialog.to,
            },
            "usage": {
                "report": dialog.usage.report.as_ref().map(usage_report_json),
                "error": dialog.usage.error.as_ref().map(usage_error_info_json),
                "dimension": dialog.dimension.as_str(),
            },
            "cost": {
                "report": dialog.cost.report.as_ref().map(usage_cost_report_json),
                "error": dialog.cost.error.as_ref().map(usage_error_info_json),
            },
            "divergence": {
                "report": dialog.divergence.report.as_ref().map(usage_divergence_report_json),
                "error": dialog.divergence.error.as_ref().map(usage_error_info_json),
            },
        })
    }

    /* ---------------------------- automations (#362) ------------------- */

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
        // Surface capability probe — `automationsCapability(machine)`
        // with the store's 30 s/10 s TTL cache.
        {
            let dialog = self
                .automations_dialogs
                .entry(machine.to_string())
                .or_insert_with(|| AutomationsDialog::new(machine));
            if matches!(dialog.capability, AutomationsCapabilityProbe::Probing) {
                match self.automations.cached_capability(machine, now_ms) {
                    Some(Some(cap)) => {
                        if let Some(d) = self.automations_dialogs.get_mut(machine) {
                            d.capability = AutomationsCapabilityProbe::Ready(Box::new(cap));
                        }
                    }
                    Some(None) => {
                        if let Some(d) = self.automations_dialogs.get_mut(machine) {
                            d.capability = AutomationsCapabilityProbe::Failed;
                        }
                    }
                    None => {
                        if self.automations.begin_capability_probe(machine) {
                            let id = self.call_id("auto-cap-probe");
                            self.pending.insert(
                                id.clone(),
                                PendingCall::AutomationsSurfaceCapability {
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
            }
        }
        // Lazy runs — expanded tasks without a cached/in-flight entry
        // issue `runs --task <id> --limit 20` (the `TaskRuns` mount
        // effect; collapse → `end_runs`, re-expand refetches).
        let due: Vec<String> = self
            .automations_dialogs
            .get(machine)
            .map(|d| {
                d.expanded
                    .iter()
                    .filter(|id| !d.runs.contains_key(*id))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        for task_id in due {
            let should_fetch = self
                .automations_dialogs
                .get_mut(machine)
                .map(|d| d.begin_runs(&task_id))
                .unwrap_or(false);
            if !should_fetch {
                continue;
            }
            let id = self.call_id("auto-runs");
            self.pending.insert(
                id.clone(),
                PendingCall::AutomationsRuns {
                    machine: machine.to_string(),
                    task_id: task_id.clone(),
                },
            );
            let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (AUTOMATIONS_PLUGIN_ID).to_string(),
                    command: ("runs").to_string(),
                    args: automations_runs_args(Some(&task_id), None, Some(RUNS_LIMIT), false),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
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
        self.automations_dialogs.retain(|m, _| keep.contains(m));
        self.automations_refreshing.retain(|m| keep.contains(m));
        for machine in transitions {
            self.start_automations_refresh(bridge, &machine, now_ms);
        }
    }

    /// Surface click routing — header Refresh/Reconcile, row
    /// disclosure toggles, lifecycle action buttons, and the pending
    /// confirm dialog. Event shapes: `click:{label}` for the two
    /// header buttons (aria-label wins), `click:task-toggle:{id}`,
    /// `click:{Disable|Enable|Run now|Delete}:{task_id}` (button
    /// `eventId`), `:{pending-confirm}` / `:{pending-cancel}` on the
    /// dialog footer.
    pub fn automations_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        event: &str,
        now_ms: u64,
    ) {
        if event == "click:Refresh automations" {
            self.automations_refreshing.insert(machine.to_string());
            // `refreshAutomations` dedups on the inflight slot — when a
            // chain is already running the manual flag still clears at
            // its settle via `automations_settle`.
            self.start_automations_refresh(bridge, machine, now_ms);
            return;
        }
        if event == "click:Reconcile missed runs" {
            if let Some(d) = self.automations_dialogs.get_mut(machine) {
                d.reconcile_busy = true;
            }
            let id = self.call_id("auto-mutate");
            self.pending.insert(
                id.clone(),
                PendingCall::AutomationsMutation {
                    machine: machine.to_string(),
                    command: "reconcile",
                    task_id: None,
                    enabled: None,
                },
            );
            let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (AUTOMATIONS_PLUGIN_ID).to_string(),
                    command: ("reconcile").to_string(),
                    args: automations_reconcile_args(None),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            return;
        }
        if let Some(task_id) = event.strip_prefix("click:task-toggle:") {
            if let Some(d) = self.automations_dialogs.get_mut(machine) {
                if d.expanded.contains(task_id) {
                    d.expanded.remove(task_id);
                    // Collapse drops the runs entry — the in-flight
                    // result is dropped by `apply_runs`' expanded
                    // guard (the TS `cancelled` flag).
                    d.end_runs(task_id);
                } else {
                    d.expanded.insert(task_id.to_string());
                }
            }
            return;
        }
        if event.ends_with(":pending-confirm") {
            // Capture the pending record BEFORE clearing — its kind +
            // task id drive the mutation (`confirmPending`).
            let pending = self
                .automations_dialogs
                .get(machine)
                .and_then(|d| d.pending.clone());
            if let Some(d) = self.automations_dialogs.get_mut(machine) {
                d.pending = None;
            }
            if let Some(p) = pending {
                self.automations_dispatch_pending(bridge, machine, p, now_ms);
            }
            return;
        }
        if event.ends_with(":pending-cancel") {
            if let Some(d) = self.automations_dialogs.get_mut(machine) {
                d.clear_pending();
            }
            return;
        }
        for (prefix, action) in [
            ("click:Disable:", 0u8),
            ("click:Enable:", 1),
            ("click:Run now:", 2),
            ("click:Delete:", 3),
        ] {
            if let Some(task_id) = event.strip_prefix(prefix) {
                self.automations_row_action(bridge, machine, task_id, action, now_ms);
                return;
            }
        }
    }

    /// Row lifecycle buttons — `Disable`/`Run now`/`Delete` open the
    /// confirm (`onPendingMutation`); `Enable` mutates directly
    /// (`onEnableTask`, no confirm).
    fn automations_row_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        task_id: &str,
        action: u8,
        now_ms: u64,
    ) {
        let task = self
            .automations
            .state(machine)
            .and_then(|s| s.tasks.iter().find(|t| t.task_id == task_id))
            .cloned();
        let Some(task) = task else { return };
        match action {
            0 => {
                if let Some(d) = self.automations_dialogs.get_mut(machine) {
                    d.open_pending(PendingAutomationKind::Disable, &task);
                }
            }
            1 => {
                self.automations_begin_mutation(
                    bridge,
                    machine,
                    "set-enabled",
                    Some(task_id.to_string()),
                    Some(true),
                    now_ms,
                );
            }
            2 => {
                if let Some(d) = self.automations_dialogs.get_mut(machine) {
                    d.open_pending(PendingAutomationKind::RunNow, &task);
                }
            }
            _ => {
                if let Some(d) = self.automations_dialogs.get_mut(machine) {
                    d.open_pending(PendingAutomationKind::Delete, &task);
                }
            }
        }
    }

    /// `confirmPending` — the pending kind maps to its mutation
    /// (`runMutation` sets `busyTaskId` for the row).
    fn automations_dispatch_pending(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        pending: PendingAutomation,
        now_ms: u64,
    ) {
        let task_id = pending.task_id;
        match pending.kind {
            PendingAutomationKind::Disable => self.automations_begin_mutation(
                bridge,
                machine,
                "set-enabled",
                Some(task_id),
                Some(false),
                now_ms,
            ),
            PendingAutomationKind::RunNow => self.automations_begin_mutation(
                bridge,
                machine,
                "run-now",
                Some(task_id),
                None,
                now_ms,
            ),
            PendingAutomationKind::Delete => self.automations_begin_mutation(
                bridge,
                machine,
                "delete",
                Some(task_id),
                None,
                now_ms,
            ),
        }
    }

    /// `runMutation` step 0 — `busyTaskId`/`reconcileBusy` claim, then
    /// the `plugin_call`. Task mutations clear `busy_task` + `pending`
    /// in the result handler's `finally`; reconcile clears its own
    /// flag.
    fn automations_begin_mutation(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        command: &'static str,
        task_id: Option<String>,
        enabled: Option<bool>,
        _now_ms: u64,
    ) {
        if let Some(d) = self.automations_dialogs.get_mut(machine) {
            if command == "reconcile" {
                d.reconcile_busy = true;
            } else if let Some(tid) = task_id.as_deref() {
                d.busy_task = Some(tid.to_string());
            }
        }
        let argv = match command {
            "set-enabled" => automations_set_enabled_args(
                task_id.as_deref().unwrap_or(""),
                enabled.unwrap_or(false),
            ),
            "run-now" => automations_run_now_args(task_id.as_deref().unwrap_or("")),
            "delete" => automations_delete_args(task_id.as_deref().unwrap_or("")),
            _ => automations_reconcile_args(None),
        };
        let id = self.call_id("auto-mutate");
        self.pending.insert(
            id.clone(),
            PendingCall::AutomationsMutation {
                machine: machine.to_string(),
                command,
                task_id,
                enabled,
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (AUTOMATIONS_PLUGIN_ID).to_string(),
                    command: (command).to_string(),
                    args: argv,
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    /// Refresh settle — the TS `.finally` releases the store inflight
    /// slot and the surface `refreshing` flag together.
    fn automations_settle(&mut self, machine: &str) {
        self.automations.end_refresh(machine);
        self.automations_refreshing.remove(machine);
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

    /// `automationsCapability` probe settle — TTL-cache the parsed
    /// document (or the boundary failure as `None`) and resolve the
    /// dialog's `cap` slot.
    fn automations_surface_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        now_ms: u64,
    ) {
        self.automations.end_capability_probe(machine);
        let parsed = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(automations_capability_from_doc)
        } else {
            None
        };
        self.automations.cache_capability(machine, parsed.clone(), now_ms);
        if let Some(d) = self.automations_dialogs.get_mut(machine) {
            d.capability = match parsed {
                Some(cap) => AutomationsCapabilityProbe::Ready(Box::new(cap)),
                None => AutomationsCapabilityProbe::Failed,
            };
        }
    }

    /// `runs` settle — `apply_runs` drops the result when the task is
    /// no longer expanded (the TS `cancelled` guard); failures store
    /// the classified detail verbatim.
    fn automations_runs_result(&mut self, machine: &str, task_id: &str, frame: &RpcResultFrame) {
        let state = if frame.ok {
            match frame.result.as_ref().and_then(automations_runs_from_doc) {
                Some(runs) => AutomationsRunsState::Ready(runs),
                None => AutomationsRunsState::Error(automations_bad_output("runs")),
            }
        } else {
            let (code, detail) = rpc_error_parts(frame);
            AutomationsRunsState::Error(classify_automations_error(&code, &detail).detail)
        };
        if let Some(d) = self.automations_dialogs.get_mut(machine) {
            d.apply_runs(task_id, state);
        }
    }

    /// Mutation/reconcile settle — `runMutation`'s `finally` plus the
    /// `pushNotice` outcomes: success pushes the done text then
    /// refreshes; failure pushes `Mutation failed`/`Reconcile failed`
    /// with `mutationErrorText`. `reconcile` additionally parses the
    /// plugin-reported `materialized` count (`badOutput` on a
    /// missing/non-numeric field).
    #[allow(clippy::too_many_arguments)]
    fn automations_mutation_result(
        &mut self,
        machine: &str,
        command: &'static str,
        task_id: Option<&str>,
        enabled: Option<bool>,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
        now_ms: u64,
    ) {
        let mut refresh = false;
        if command == "reconcile" {
            if frame.ok {
                let materialized = frame
                    .result
                    .as_ref()
                    .and_then(|d| d.get("materialized"))
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite());
                match materialized {
                    Some(n) => {
                        let n = n as u64;
                        let title = if n == 0 {
                            "Reconcile: no missed runs to materialize".to_string()
                        } else {
                            format!(
                                "Reconcile: {n} missed run{} materialized",
                                if n == 1 { "" } else { "s" }
                            )
                        };
                        self.automations_notices.push(("info", title, None));
                        refresh = true;
                    }
                    None => {
                        let classified = classify_automations_error(
                            "plugin_bad_output",
                            &automations_bad_output("reconcile"),
                        );
                        self.automations_notices.push((
                            "error",
                            "Reconcile failed".to_string(),
                            Some(mutation_error_text(&classified)),
                        ));
                    }
                }
            } else {
                let (code, detail) = rpc_error_parts(frame);
                let classified = classify_automations_error(&code, &detail);
                self.automations_notices.push((
                    "error",
                    "Reconcile failed".to_string(),
                    Some(mutation_error_text(&classified)),
                ));
            }
        } else {
            if frame.ok {
                let done = match command {
                    "set-enabled" => {
                        if enabled.unwrap_or(false) {
                            "task enabled"
                        } else {
                            "task disabled"
                        }
                    }
                    "run-now" => "manual run recorded",
                    "delete" => "task deleted",
                    _ => "done",
                };
                self.automations_notices
                    .push(("info", done.to_string(), None));
                refresh = true;
            } else {
                let (code, detail) = rpc_error_parts(frame);
                let classified = classify_automations_error(&code, &detail);
                self.automations_notices.push((
                    "error",
                    "Mutation failed".to_string(),
                    Some(mutation_error_text(&classified)),
                ));
            }
        }
        // `finally` — busy/pending clear regardless of outcome.
        if let Some(d) = self.automations_dialogs.get_mut(machine) {
            d.busy_task = None;
            d.pending = None;
            d.reconcile_busy = false;
        }
        if refresh {
            // `await refreshAutomations(machine)` — dedup'd.
            self.start_automations_refresh(bridge, machine, now_ms);
        }
        let _ = task_id;
    }

    /// Drain queued `pushNotice` outcomes for the shell toast
    /// pipeline (once per frame, beside `inbox.take_notices`).
    pub fn take_automations_notices(&mut self) -> Vec<AutomationsNotice> {
        std::mem::take(&mut self.automations_notices)
    }

    /// `AutomationsSurfaceFixture` props — live store state + dialog
    /// slots serialized into the component's camelCase `FixtureProps`
    /// shape (`state`/`cap`/`refreshing`/`reconcileBusy`/
    /// `expandedTasks`/`runsByTask`/`pending`/`busyTaskId`).
    pub fn automations_props(&self, machine: &str) -> Value {
        let state = self.automations.state(machine);
        let status = match state.and_then(|s| s.status.as_ref()) {
            None | Some(AutomationsMachineStatus::Loading) => json!({ "kind": "loading" }),
            Some(AutomationsMachineStatus::Ready { contract, version }) => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            Some(AutomationsMachineStatus::Unavailable { reason, detail }) => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
        };
        let tasks = state
            .map(|s| s.tasks.iter().map(automations_task_json).collect::<Vec<_>>())
            .unwrap_or_default();
        let empty_dialog = AutomationsDialog::new(machine);
        let dialog = self.automations_dialogs.get(machine).unwrap_or(&empty_dialog);
        let cap = match &dialog.capability {
            AutomationsCapabilityProbe::Ready(cap) => json!({
                "commands": cap.commands.iter().cloned().collect::<Vec<_>>(),
            }),
            _ => Value::Null,
        };
        let runs_by_task = dialog
            .runs
            .iter()
            .map(|(task_id, runs)| {
                let view = match runs {
                    AutomationsRunsState::Loading => json!({ "status": "loading" }),
                    AutomationsRunsState::Ready(runs) => json!({
                        "status": "ready",
                        "runs": runs.iter().map(automations_run_json).collect::<Vec<_>>(),
                    }),
                    AutomationsRunsState::Error(error) => json!({
                        "status": "error",
                        "error": error,
                    }),
                };
                (task_id.clone(), view)
            })
            .collect::<serde_json::Map<_, _>>();
        let pending = dialog.pending.as_ref().map(|p| {
            json!({
                "taskId": p.task_id,
                "kind": match p.kind {
                    PendingAutomationKind::Disable => "disable",
                    PendingAutomationKind::RunNow => "run-now",
                    PendingAutomationKind::Delete => "delete",
                },
            })
        });
        json!({
            "state": {
                "status": status,
                "tasks": tasks,
            },
            "cap": cap,
            "refreshing": self.automations_refreshing.contains(machine),
            "reconcileBusy": dialog.reconcile_busy,
            "expandedTasks": dialog.expanded.iter().cloned().collect::<Vec<_>>(),
            "runsByTask": Value::Object(runs_by_task),
            "pending": pending,
            "busyTaskId": dialog.busy_task,
        })
    }

    /* -------------------------- conversations (#422) ------------------ */

    /// `ConversationsSurface` mount path — search-query readback,
    /// store refresh while loading (plus the mounted `refresh_due`
    /// heartbeat), and the `conversationsCapability` TTL probe.
    pub fn ensure_conversations(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        now_ms: u64,
        named_inputs: &HashMap<String, Rc<RefCell<String>>>,
    ) {
        // The dialog's client-side slots are component state — create
        // on mount like the TS `useState` initializers.
        self.conversations_dialogs
            .entry(machine.to_string())
            .or_insert_with(|| ConversationsDialog::new(machine));
        // `onQueryChange` — the search box's `stateKey`-named slot
        // readback lands in `search.query` (typed text survives the
        // product path's non-resetting `node_counter`).
        let input_key = format!("conversations:{machine}:search");
        if let Some(slot) = named_inputs.get(&input_key) {
            let query = slot.borrow().clone();
            if let Some(d) = self.conversations_dialogs.get_mut(machine) {
                if d.search.query != query {
                    d.search.query = query;
                }
            }
        }
        let loading = matches!(
            self.conversations.state(machine).and_then(|s| s.status.as_ref()),
            None | Some(ConversationsMachineStatus::Loading)
        );
        if (loading || self.conversations.refresh_due(machine, now_ms))
            && !self.conversations_refreshing.contains(machine)
        {
            self.start_conversations_refresh(bridge, machine, now_ms);
        }
        // `conversationsCapability(machine)` — TTL cache; issue the
        // probe only when the cache is cold and none is in flight.
        if self.conversations.cached_capability(machine, now_ms).is_none()
            && self.conversations.begin_capability_probe(machine)
        {
            let id = self.call_id("conv-cap");
            self.pending.insert(
                id.clone(),
                PendingCall::ConversationsSurfaceCapability {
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
        self.conversations_dialogs.retain(|m, _| keep.contains(m));
        self.conversations_refreshing.retain(|m| keep.contains(m));
        for machine in transitions {
            self.start_conversations_refresh(bridge, &machine, now_ms);
        }
    }

    /// Surface click routing — header Refresh/Index now, the search
    /// form's submit + load-more, session/event disclosure toggles,
    /// and per-session `Load more`. Event shapes: `click:{aria-label}`
    /// for header buttons, `click:Search:search-submit`,
    /// `click:Load more:{session_key|search}`, `click:session-toggle:
    /// {key}`, `click:event-toggle:{eventKey}`.
    pub fn conversations_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        event: &str,
        now_ms: u64,
    ) {
        if event == "click:Refresh conversations" {
            self.conversations_refreshing.insert(machine.to_string());
            self.start_conversations_refresh(bridge, machine, now_ms);
            return;
        }
        if event == "click:Index now" {
            if let Some(d) = self.conversations_dialogs.get_mut(machine) {
                d.index_busy = true;
            }
            let id = self.call_id("conv-index");
            self.pending.insert(
                id.clone(),
                PendingCall::ConversationsIndex {
                    machine: machine.to_string(),
                },
            );
            let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (CONVERSATIONS_PLUGIN_ID).to_string(),
                    command: ("index").to_string(),
                    args: Vec::new(),
                    stdin: None,
                    timeout_ms: Some(120_000),
                },
                &id,
            );
            return;
        }
        if event == "click:Search:search-submit" {
            self.conversations_run_search(bridge, machine, None);
            return;
        }
        if event == "click:Load more:search" {
            let cursor = self
                .conversations_dialogs
                .get(machine)
                .and_then(|d| d.search.pages.last())
                .filter(|p| p.has_more)
                .and_then(|p| p.next_cursor.clone());
            if cursor.is_some() {
                self.conversations_run_search(bridge, machine, cursor);
            }
            return;
        }
        if let Some(session_key) = event.strip_prefix("click:Load more:") {
            if session_key != "search" {
                self.conversations_load_more_history(bridge, machine, session_key);
            }
            return;
        }
        if let Some(session_key) = event.strip_prefix("click:session-toggle:") {
            self.conversations_toggle_session(bridge, machine, session_key);
            return;
        }
        if let Some(event_key) = event.strip_prefix("click:event-toggle:") {
            self.conversations_toggle_event(bridge, machine, event_key);
        }
    }

    /// `runSearch` — first page (`cursor: None`) or `Load more`;
    /// guards on blank query and the in-flight flag exactly like the
    /// TS `searchView.loading` check (loadingMore shares `loading`'s
    /// guard upstream via the disabled button).
    fn conversations_run_search(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        cursor: Option<String>,
    ) {
        let dialog = match self.conversations_dialogs.get_mut(machine) {
            Some(d) => d,
            None => return,
        };
        let query = dialog.search.query.trim().to_string();
        if query.is_empty() || dialog.search.loading {
            return;
        }
        dialog.search.error = None;
        if cursor.is_none() {
            dialog.search.loading = true;
        } else {
            dialog.search.loading_more = true;
        }
        let id = self.call_id("conv-search");
        self.pending.insert(
            id.clone(),
            PendingCall::ConversationsSearch {
                machine: machine.to_string(),
                query: query.clone(),
                cursor: cursor.clone(),
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (CONVERSATIONS_PLUGIN_ID).to_string(),
                    command: ("search").to_string(),
                    args: search_args(
                &query,
                &ReadOptions {
                    limit: Some(SEARCH_PAGE_LIMIT),
                    cursor,
                    ..Default::default()
                },
            ),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    /// `toggleSession` — disclosure + lazy first `history` page in
    /// one handler; collapse drops the entry, its event expansions
    /// and `show` slots, and bumps both seq generations.
    fn conversations_toggle_session(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        session_key: &str,
    ) {
        let session_known = self
            .conversations
            .state(machine)
            .map(|s| s.sessions.iter().any(|x| x.key == session_key))
            .unwrap_or(false);
        if !session_known {
            return;
        }
        let Some(dialog) = self.conversations_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.expanded.contains(session_key) {
            // Collapse — `historySeq` bump invalidates the in-flight
            // read; nested event expansions + show slots drop with it.
            let prefix = format!("{session_key}:");
            let dropped: Vec<String> = dialog
                .open_shows
                .iter()
                .filter(|k| k.starts_with(&prefix))
                .cloned()
                .collect();
            dialog.expanded.remove(session_key);
            dialog.histories.remove(session_key);
            let seq = dialog.history_seq.get(session_key).copied().unwrap_or(0) + 1;
            dialog.history_seq.insert(session_key.to_string(), seq);
            for event_key in dropped {
                dialog.open_shows.remove(&event_key);
                dialog.shows.remove(&event_key);
                let sseq = dialog.show_seq.get(&event_key).copied().unwrap_or(0) + 1;
                dialog.show_seq.insert(event_key, sseq);
            }
            return;
        }
        dialog.expanded.insert(session_key.to_string());
        let seq = dialog.history_seq.get(session_key).copied().unwrap_or(0) + 1;
        dialog.history_seq.insert(session_key.to_string(), seq);
        dialog.histories.insert(
            session_key.to_string(),
            SessionHistory {
                requested: true,
                ..Default::default()
            },
        );
        let id = self.call_id("conv-history");
        self.pending.insert(
            id.clone(),
            PendingCall::ConversationsHistory {
                machine: machine.to_string(),
                session_key: session_key.to_string(),
                cursor: None,
                seq,
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (CONVERSATIONS_PLUGIN_ID).to_string(),
                    command: ("history").to_string(),
                    args: history_args(&ReadOptions {
                session_id: Some(session_key.to_string()),
                limit: Some(HISTORY_PAGE_LIMIT),
                ..Default::default()
            }),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    /// `loadMoreHistory` — appends the next `history` page under the
    /// current `historySeq` generation (no bump — collapse is what
    /// invalidates).
    fn conversations_load_more_history(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        session_key: &str,
    ) {
        let cursor = {
            let Some(d) = self.conversations_dialogs.get_mut(machine) else {
                return;
            };
            let Some(h) = d.histories.get_mut(session_key) else {
                return;
            };
            if h.pages.is_empty() || h.loading_more {
                return;
            }
            let last = h.pages.last().unwrap();
            if !last.has_more {
                return;
            }
            let Some(cursor) = last.next_cursor.clone() else {
                return;
            };
            h.loading_more = true;
            h.error = None;
            cursor
        };
        let seq = self
            .conversations_dialogs
            .get(machine)
            .and_then(|d| d.history_seq.get(session_key).copied())
            .unwrap_or(0);
        let id = self.call_id("conv-history");
        self.pending.insert(
            id.clone(),
            PendingCall::ConversationsHistory {
                machine: machine.to_string(),
                session_key: session_key.to_string(),
                cursor: Some(cursor.clone()),
                seq,
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (CONVERSATIONS_PLUGIN_ID).to_string(),
                    command: ("history").to_string(),
                    args: history_args(&ReadOptions {
                session_id: Some(session_key.to_string()),
                limit: Some(HISTORY_PAGE_LIMIT),
                cursor: Some(cursor),
                ..Default::default()
            }),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    /// `toggleEvent` — disclosure + lazy `show` in one handler. The
    /// event is re-derived from the session's accumulated history
    /// (`conversationsEventKey` match) so the `show` ref matches the
    /// row's; an unresolvable ref is a noop like the TS early return.
    fn conversations_toggle_event(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        event_key: &str,
    ) {
        if self
            .conversations_dialogs
            .get(machine)
            .is_some_and(|d| d.open_shows.contains(event_key))
        {
            let dialog = self.conversations_dialogs.get_mut(machine).unwrap();
            dialog.open_shows.remove(event_key);
            dialog.shows.remove(event_key);
            let seq = dialog.show_seq.get(event_key).copied().unwrap_or(0) + 1;
            dialog.show_seq.insert(event_key.to_string(), seq);
            return;
        }
        // Locate (session_key, event) — `eventKey` embeds the session
        // key as `<session.key>:<suffix>`; session keys themselves may
        // contain ':', so match on the known session prefix.
        let found = self.conversations_find_event(machine, event_key);
        let Some((session_key, reference)) = found else { return };
        let dialog = match self.conversations_dialogs.get_mut(machine) {
            Some(d) => d,
            None => return,
        };
        dialog.open_shows.insert(event_key.to_string());
        dialog.shows
            .insert(event_key.to_string(), ConversationsShowState::Loading);
        let seq = dialog.show_seq.get(event_key).copied().unwrap_or(0) + 1;
        dialog.show_seq.insert(event_key.to_string(), seq);
        let id = self.call_id("conv-show");
        self.pending.insert(
            id.clone(),
            PendingCall::ConversationsShow {
                machine: machine.to_string(),
                event_key: event_key.to_string(),
                session_key: session_key.clone(),
                reference: reference.clone(),
                seq,
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (CONVERSATIONS_PLUGIN_ID).to_string(),
                    command: ("show").to_string(),
                    args: show_args(
                &reference,
                &ReadOptions {
                    session_id: Some(session_key),
                    ..Default::default()
                },
            ),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    /// `findHistoryEvent` — resolve an expansion key to its event
    /// inside the machine's accumulated history pages, then derive
    /// the `show` reference. `None` when the event or ref is absent.
    fn conversations_find_event(
        &self,
        machine: &str,
        event_key: &str,
    ) -> Option<(String, String)> {
        let state = self.conversations.state(machine)?;
        let dialog = self.conversations_dialogs.get(machine)?;
        for session in &state.sessions {
            if !dialog.expanded.contains(&session.key) {
                continue;
            }
            let prefix = format!("{}:", session.key);
            if !event_key.starts_with(&prefix) {
                continue;
            }
            let Some(history) = dialog.histories.get(&session.key) else {
                continue;
            };
            if history.pages.is_empty() {
                continue;
            }
            let events: Vec<&ConversationsEvent> = history
                .pages
                .iter()
                .flat_map(|p| p.events.iter())
                .collect();
            let suffix = &event_key[prefix.len()..];
            let index = suffix.parse::<usize>().ok();
            let mut found = None;
            if let Some(i) = index {
                if i < events.len()
                    && conversations_event_key(&session.key, events[i], i) == event_key
                {
                    found = Some(events[i]);
                }
            }
            if found.is_none() {
                for (i, event) in events.iter().enumerate() {
                    if conversations_event_key(&session.key, event, i) == event_key {
                        found = Some(event);
                        break;
                    }
                }
            }
            let event = found?;
            return model_show_ref(event).map(|r| (session.key.clone(), r));
        }
        None
    }

    /// `plugin_bad_output` detail text — the TS `badOutput(what)`
    /// message shape.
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

    /// Refresh settle — the TS `.finally` releases the store inflight
    /// slot and the surface `refreshing` flag together.
    fn conversations_settle(&mut self, machine: &str) {
        self.conversations.end_refresh(machine);
        self.conversations_refreshing.remove(machine);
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

    /// `conversationsCapability` settle — TTL-cache the parsed doc
    /// (or the boundary failure as `None`).
    fn conversations_surface_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        now_ms: u64,
    ) {
        self.conversations.end_capability_probe(machine);
        let parsed = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(conversations_capability_from_doc)
        } else {
            None
        };
        self.conversations
            .cache_capability(machine, parsed, now_ms);
    }

    /// `history` settle — first page replaces the loading slot,
    /// `Load more` appends; the `historySeq` generation guards every
    /// write (collapse bumps → late results drop). First-page failure
    /// stores `error` (→ `failed` view); later-page failure stores it
    /// as `load_error` on the ready slot.
    fn conversations_history_result(
        &mut self,
        machine: &str,
        session_key: &str,
        cursor: Option<&str>,
        seq: u64,
        frame: &RpcResultFrame,
    ) {
        let Some(dialog) = self.conversations_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.history_seq.get(session_key).copied() != Some(seq) {
            return;
        }
        if !dialog.histories.contains_key(session_key) {
            return;
        }
        let page = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(history_from_doc)
        } else {
            None
        };
        let error = if frame.ok && page.is_some() {
            None
        } else if frame.ok {
            Some(Self::conversations_bad_output("history"))
        } else {
            Some(Self::conversations_frame_error_text(frame))
        };
        match cursor {
            None => {
                dialog.histories.insert(
                    session_key.to_string(),
                    SessionHistory {
                        requested: true,
                        pages: page.into_iter().collect(),
                        error,
                        loading_more: false,
                    },
                );
            }
            Some(_) => {
                if let Some(history) = dialog.histories.get_mut(session_key) {
                    match page {
                        Some(p) => {
                            history.pages.push(p);
                            history.loading_more = false;
                            history.error = None;
                        }
                        None => {
                            history.loading_more = false;
                            history.error = error;
                        }
                    }
                }
            }
        }
    }

    /// `show` settle — `showSeq` generation + still-open guards;
    /// failures store the `errorText` string verbatim.
    fn conversations_show_result(
        &mut self,
        machine: &str,
        event_key: &str,
        _session_key: &str,
        _reference: &str,
        seq: u64,
        frame: &RpcResultFrame,
    ) {
        let Some(dialog) = self.conversations_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.show_seq.get(event_key).copied() != Some(seq)
            || !dialog.open_shows.contains(event_key)
        {
            return;
        }
        let state = if frame.ok {
            match frame.result.as_ref().and_then(show_from_doc) {
                Some(page) => ConversationsShowState::Ready(page),
                None => ConversationsShowState::Error(Self::conversations_bad_output("show")),
            }
        } else {
            ConversationsShowState::Error(Self::conversations_frame_error_text(frame))
        };
        dialog.shows.insert(event_key.to_string(), state);
    }

    /// `search` settle — first page replaces `pages`, `Load more`
    /// appends; `searched` records the ISSUED query (the TS closure's
    /// `q`), failures set `error` and clear both loading flags.
    fn conversations_search_result(
        &mut self,
        machine: &str,
        query: &str,
        cursor: Option<&str>,
        frame: &RpcResultFrame,
    ) {
        let Some(dialog) = self.conversations_dialogs.get_mut(machine) else {
            return;
        };
        let page = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(search_from_doc)
        } else {
            None
        };
        match (cursor, page) {
            (None, Some(p)) => {
                dialog.search.pages = vec![p];
                dialog.search.searched = Some(query.to_string());
                dialog.search.loading = false;
                dialog.search.error = None;
            }
            (Some(_), Some(p)) => {
                dialog.search.pages.push(p);
                dialog.search.searched = Some(query.to_string());
                dialog.search.loading_more = false;
                dialog.search.error = None;
            }
            (_, None) => {
                let text = if frame.ok {
                    Self::conversations_bad_output("search")
                } else {
                    Self::conversations_frame_error_text(frame)
                };
                dialog.search.loading = false;
                dialog.search.loading_more = false;
                dialog.search.error = Some(text);
            }
        }
    }

    /// `indexNow` settle — success pushes the plugin-reported counts
    /// notice (`indexNoticeText`) then refreshes; failure pushes
    /// `Index failed` + `errorText`; `indexBusy` clears in `finally`.
    fn conversations_index_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
        now_ms: u64,
    ) {
        let mut refresh = false;
        if frame.ok {
            match frame.result.as_ref().and_then(index_from_doc) {
                Some(summary) => {
                    self.conversations_notices.push((
                        "info",
                        index_notice_text(&summary),
                        None,
                    ));
                    refresh = true;
                }
                None => {
                    self.conversations_notices.push((
                        "error",
                        "Index failed".to_string(),
                        Some(Self::conversations_bad_output("index")),
                    ));
                }
            }
        } else {
            self.conversations_notices.push((
                "error",
                "Index failed".to_string(),
                Some(Self::conversations_frame_error_text(frame)),
            ));
        }
        if let Some(d) = self.conversations_dialogs.get_mut(machine) {
            d.index_busy = false;
        }
        if refresh {
            self.start_conversations_refresh(bridge, machine, now_ms);
        }
    }

    /// Drain queued `pushNotice` outcomes for the shell toast
    /// pipeline.
    pub fn take_conversations_notices(&mut self) -> Vec<AutomationsNotice> {
        std::mem::take(&mut self.conversations_notices)
    }

    /// `ConversationsSurfaceFixture` props — live store state +
    /// dialog slots serialized into the component's camelCase
    /// `FixtureProps` shape (`state`/`cap`/`refreshing`/`indexBusy`/
    /// `search`/`expandedSessions`/`historyBySession`/`expandedEvents`/
    /// `showByEvent`).
    pub fn conversations_props(&self, machine: &str, now_ms: u64) -> Value {
        let state = self.conversations.state(machine);
        let status = match state.and_then(|s| s.status.as_ref()) {
            None | Some(ConversationsMachineStatus::Loading) => json!({ "kind": "loading" }),
            Some(ConversationsMachineStatus::Ready { contract, version }) => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            Some(ConversationsMachineStatus::Unavailable { reason, detail }) => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
        };
        let sessions = state
            .map(|s| {
                s.sessions
                    .iter()
                    .map(conversations_session_json)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let cap = match self.conversations.capability_lookup(machine, now_ms) {
            Some(Some(cap)) => {
                let mut commands: Vec<String> =
                    cap.commands.iter().cloned().collect();
                let mut mutation: Vec<String> =
                    cap.mutation_commands.iter().cloned().collect();
                commands.sort_unstable();
                mutation.sort_unstable();
                json!({
                    "commands": commands,
                    "mutationCommands": mutation,
                })
            }
            _ => Value::Null,
        };
        let empty_dialog = ConversationsDialog::new(machine);
        let dialog = self
            .conversations_dialogs
            .get(machine)
            .unwrap_or(&empty_dialog);
        // `historyBySession` — only expanded sessions with a slot;
        // the view derives loading/failed/ready from the fetch state.
        let mut history_by_session = serde_json::Map::new();
        if let Some(state) = state {
            for session in &state.sessions {
                if !dialog.expanded.contains(&session.key) {
                    continue;
                }
                history_by_session.insert(
                    session.key.clone(),
                    conversations_history_view_json(
                        session,
                        dialog.histories.get(&session.key),
                    ),
                );
            }
        }
        let show_by_event = dialog
            .shows
            .iter()
            .map(|(event_key, slot)| (event_key.clone(), conversations_show_view_json(slot)))
            .collect::<serde_json::Map<_, _>>();
        let mut expanded_sessions: Vec<String> =
            dialog.expanded.iter().cloned().collect();
        expanded_sessions.sort_unstable();
        let mut expanded_events: Vec<String> =
            dialog.open_shows.iter().cloned().collect();
        expanded_events.sort_unstable();
        json!({
            "machine": machine,
            "state": {
                "status": status,
                "sessions": sessions,
            },
            "cap": cap,
            "refreshing": self.conversations_refreshing.contains(machine),
            "indexBusy": dialog.index_busy,
            "search": conversations_search_props_json(&dialog.search),
            "expandedSessions": expanded_sessions,
            "historyBySession": Value::Object(history_by_session),
            "expandedEvents": expanded_events,
            "showByEvent": Value::Object(show_by_event),
        })
    }

    /* ------------------------- props building ------------------------ */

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

    /* ------------------------------ secrets (#939) --------------------- */

    /// `SecretsSurface` mount path — dialog creation, the six
    /// text-input readbacks (`stateKey`-named slots), and the
    /// `status.kind === "loading"` refresh effect. There is no
    /// surface-capability probe: the refresh chain's inline
    /// `capability` read already produces the document every section
    /// gates on.
    pub fn ensure_secrets(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        named_inputs: &HashMap<String, Rc<RefCell<String>>>,
    ) {
        self.secrets_dialogs
            .entry(machine.to_string())
            .or_insert_with(|| SecretsDialog::new(machine));
        // `onChange` readback — typed text lands in the dialog's form
        // fields; unmounted inputs (select-gated rows) keep their last
        // value like the canonical `useState` slots do.
        for (field, key) in [
            ("inject_workspace", format!("secrets:{machine}:inject-workspace")),
            ("inject_target_pane", format!("secrets:{machine}:inject-pane")),
            ("inject_cwd", format!("secrets:{machine}:inject-cwd")),
            ("inject_label", format!("secrets:{machine}:inject-label")),
            ("run_command", format!("secrets:{machine}:run-command")),
            ("run_args", format!("secrets:{machine}:run-args")),
        ] {
            let Some(slot) = named_inputs.get(&key) else { continue };
            let value = slot.borrow().clone();
            if let Some(d) = self.secrets_dialogs.get_mut(machine) {
                let target = match field {
                    "inject_workspace" => &mut d.inject_workspace,
                    "inject_target_pane" => &mut d.inject_target_pane,
                    "inject_cwd" => &mut d.inject_cwd,
                    "inject_label" => &mut d.inject_label,
                    "run_command" => &mut d.run_command,
                    _ => &mut d.run_args,
                };
                if *target != value {
                    *target = value;
                }
            }
        }
        // `useEffect` — `state.status.kind === "loading"` →
        // `refreshSecrets(machine)`; the store's inflight dedup makes
        // the per-frame call a no-op while a chain runs.
        let loading = matches!(
            self.secrets.state(machine).map(|s| &s.status),
            None | Some(SecretsMachineStatus::Loading)
        );
        if loading {
            self.start_secrets_refresh(bridge, machine);
        }
    }

    /// `refreshSecrets` step 0 — inflight dedup + the "reset to
    /// loading (capability cleared) unless already ready" transition
    /// (inside `begin_refresh`), then `plugin_list`.
    fn start_secrets_refresh(&mut self, bridge: &BridgeHost, machine: &str) {
        if !self.secrets.begin_refresh(machine) {
            return;
        }
        let id = self.call_id("sec-list");
        self.pending.insert(
            id.clone(),
            PendingCall::SecretsPluginList {
                machine: machine.to_string(),
            },
        );
        let _ = bridge.send_client_frame(json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        }));
    }

    /// `initSecrets` lifecycle — `onMachineStatus` online → refresh,
    /// offline|disabled → `states.delete`; `onMachines` first-sight →
    /// refresh + prune; plus `scheduleRefresh`'s 800 ms post-snapshot
    /// debounce revalidating every known machine.
    pub fn secrets_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut refresh = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if matches!(status.as_str(), "offline" | "disabled") {
                // `states.delete(machine.id)`.
                self.secrets.remove_machine(&id);
                self.secrets_status.insert(id, status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.secrets_status.insert(id.clone(), status.clone());
            // `onMachines` first sight (`!states.has`) OR
            // `onMachineStatus` online transition.
            let first_sight = self.secrets.state(&id).is_none();
            if first_sight
                || ((prev.is_none() || prev.as_deref() != Some(status.as_str()))
                    && status == "online")
            {
                refresh.push(id);
            }
        }
        self.secrets.prune(&keep);
        self.secrets_status.retain(|m, _| keep.contains(m));
        self.secrets_dialogs.retain(|m, _| keep.contains(m));
        for machine in refresh {
            self.start_secrets_refresh(bridge, &machine);
        }
        // `scheduleRefresh` — every delivered snapshot resets the
        // 800 ms timer; on quiet every machine that has ever resolved
        // revalidates (`states.keys()`).
        let seq = bridge.snapshot_seq();
        if seq != self.secrets_last_snapshot_seq {
            self.secrets_last_snapshot_seq = seq;
            self.secrets_quiet_deadline = Some(now_ms.saturating_add(800));
            self.secrets_quiet_fired = false;
        }
        if !self.secrets_quiet_fired
            && self.secrets_quiet_deadline.is_some_and(|d| now_ms >= d)
        {
            self.secrets_quiet_fired = true;
            let machines: Vec<String> = self.secrets_status.keys().cloned().collect();
            for machine in machines {
                self.start_secrets_refresh(bridge, &machine);
            }
        }
    }

    /// Surface click routing — header Refresh, the provider probe,
    /// resolve preview, binding-card toggles, the inject/run request
    /// buttons, and the confirm dialog's Cancel/confirm. Event shapes:
    /// `click:{aria-label}` for the icon buttons,
    /// `click:binding-toggle:{name}` for the selection cards (the
    /// fixture's hand-rendered `<button aria-pressed>` analogue).
    pub fn secrets_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str) {
        match event {
            "click:Refresh secrets" => {
                if let Some(d) = self.secrets_dialogs.get_mut(machine) {
                    d.refreshing = true;
                }
                self.start_secrets_refresh(bridge, machine);
            }
            "click:Probe reachability" | "click:Probing…" => {
                self.secrets_probe(bridge, machine);
            }
            "click:Preview resolve" | "click:Resolving…" => {
                self.secrets_run_resolve(bridge, machine);
            }
            "click:Inject…" => {
                self.secrets_request_inject(machine);
            }
            "click:Run…" => {
                self.secrets_request_run(machine);
            }
            "click:Cancel" => {
                if let Some(d) = self.secrets_dialogs.get_mut(machine) {
                    if !d.busy {
                        d.pending = None;
                    }
                }
            }
            "click:Inject" | "click:Run" => {
                self.secrets_confirm_pending(bridge, machine);
            }
            _ => {
                if let Some(rest) = event.strip_prefix("click:secrets-cycle:") {
                    // Cycling-select stand-in (recorded diff — the Web
                    // leg opens a dropdown; here activation advances
                    // to the next option).
                    if let Some((field, value)) = rest.split_once(':') {
                        if let Some(d) = self.secrets_dialogs.get_mut(machine) {
                            match field {
                                "inject-surface"
                                    if ["workspace", "tab", "pane"].contains(&value) =>
                                {
                                    d.inject_surface = value.to_string();
                                }
                                "inject-direction" if ["right", "down"].contains(&value) => {
                                    d.inject_direction = value.to_string();
                                }
                                _ => {}
                            }
                        }
                    }
                } else if let Some(name) = event.strip_prefix("click:binding-toggle:") {
                    if let Some(d) = self.secrets_dialogs.get_mut(machine) {
                        if !d.selected.remove(name) {
                            d.selected.insert(name.to_string());
                        }
                    }
                }
            }
        }
    }

    /// `runProbe` — `capability --probe`; the reachability document's
    /// `provider.reachability` lands in `probe` (null falls back to
    /// the capability document's last report in the view).
    fn secrets_probe(&mut self, bridge: &BridgeHost, machine: &str) {
        let Some(d) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        if d.probing {
            return;
        }
        d.probing = true;
        d.probe_error = None;
        let id = self.call_id("sec-probe");
        self.pending.insert(
            id.clone(),
            PendingCall::SecretsProbe {
                machine: machine.to_string(),
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (SECRETS_PLUGIN_ID).to_string(),
                    command: ("capability").to_string(),
                    args: vec!["--probe".to_string()],
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    /// `runResolve` — guards on empty selection / in-flight /
    /// `secretsSupports(cap, "resolve")`, then `resolve --binding ...`.
    fn secrets_run_resolve(&mut self, bridge: &BridgeHost, machine: &str) {
        let capability = self
            .secrets
            .state(machine)
            .and_then(|s| s.capability.clone());
        let names = self
            .secrets_dialogs
            .get(machine)
            .map(|d| d.selected_names(capability.as_ref()))
            .unwrap_or_default();
        let loading = self
            .secrets_dialogs
            .get(machine)
            .map(|d| d.resolve_loading)
            .unwrap_or(false);
        if names.is_empty()
            || loading
            || !secrets_supports(capability.as_ref(), "resolve")
        {
            return;
        }
        if let Some(d) = self.secrets_dialogs.get_mut(machine) {
            d.resolve_loading = true;
            d.resolve_error = None;
        }
        let id = self.call_id("sec-resolve");
        self.pending.insert(
            id.clone(),
            PendingCall::SecretsResolve {
                machine: machine.to_string(),
                names: names.clone(),
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (SECRETS_PLUGIN_ID).to_string(),
                    command: ("resolve").to_string(),
                    args: secrets_resolve_args(&names),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    /// `onRequestInject` — builds `SecretsInjectOptions` from the form
    /// fields verbatim (trimmed non-empty strings only; `direction`
    /// rides only for `pane` surfaces).
    fn secrets_request_inject(&mut self, machine: &str) {
        let Some(d) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        let trimmed = |s: &str| {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        let options = SecretsInjectOptions {
            surface: d.inject_surface.clone(),
            workspace_id: trimmed(&d.inject_workspace),
            target_pane_id: trimmed(&d.inject_target_pane),
            direction: (d.inject_surface == "pane")
                .then(|| d.inject_direction.clone()),
            cwd: trimmed(&d.inject_cwd),
            label: trimmed(&d.inject_label),
            focus: false,
            ratio: None,
        };
        d.pending = Some(SecretsPending::Inject { options });
    }

    /// `onRequestRun` — `runCommand.trim()` + the raw args string.
    fn secrets_request_run(&mut self, machine: &str) {
        let Some(d) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        let command = d.run_command.trim().to_string();
        if command.is_empty() {
            return;
        }
        let args = d.run_args.clone();
        d.pending = Some(SecretsPending::Run { command, args });
    }

    /// `confirmPending` — `busy`/empty-selection guards, then the
    /// pending kind maps to its `plugin_call` (`inject` verbatim
    /// options; `run` splits args on whitespace and rides the 120 s
    /// bridge timeout). `busy` latches until the result's `finally`.
    fn secrets_confirm_pending(&mut self, bridge: &BridgeHost, machine: &str) {
        let (pending, names) = {
            let Some(d) = self.secrets_dialogs.get_mut(machine) else {
                return;
            };
            if d.busy || d.pending.is_none() {
                return;
            }
            let capability = self
                .secrets
                .state(machine)
                .and_then(|s| s.capability.clone());
            let names = d.selected_names(capability.as_ref());
            if names.is_empty() {
                return;
            }
            d.busy = true;
            d.error = None;
            d.notice = None;
            (d.pending.clone().unwrap(), names)
        };
        match pending {
            SecretsPending::Inject { options } => {
                let id = self.call_id("sec-inject");
                self.pending.insert(
                    id.clone(),
                    PendingCall::SecretsInject {
                        machine: machine.to_string(),
                        names: names.clone(),
                        options: options.clone(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (SECRETS_PLUGIN_ID).to_string(),
                    command: ("inject").to_string(),
                    args: secrets_inject_args(&names, &options),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
            }
            SecretsPending::Run { command, args } => {
                // `pending.args.trim() === "" ? [] : split(/\s+/)`.
                let trimmed = args.trim();
                let cmd_args: Vec<String> = if trimmed.is_empty() {
                    Vec::new()
                } else {
                    trimmed.split_whitespace().map(str::to_string).collect()
                };
                let id = self.call_id("sec-run");
                self.pending.insert(
                    id.clone(),
                    PendingCall::SecretsRun {
                        machine: machine.to_string(),
                        names: names.clone(),
                        command: command.clone(),
                        args: cmd_args.clone(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (SECRETS_PLUGIN_ID).to_string(),
                    command: ("run").to_string(),
                    args: secrets_run_args(&names, &command, &cmd_args),
                    stdin: None,
                    timeout_ms: Some(120_000),
                },
                &id,
            );
            }
        }
    }

    /// Refresh settle — the TS `.finally` releases the store inflight
    /// slot and the surface `refreshing` flag together.
    fn secrets_settle(&mut self, machine: &str) {
        self.secrets.end_refresh(machine);
        if let Some(d) = self.secrets_dialogs.get_mut(machine) {
            d.refreshing = false;
        }
    }

    /// `refreshSecrets` step 1 — `plugin_list`; gate chain mirrors
    /// the TS: not_installed → disabled → skew → capability.
    fn secrets_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail, kind, hint) = secrets_error_parts(frame);
            self.secrets.apply_refresh_failed(machine, &code, &detail, kind.as_deref(), hint.as_deref());
            self.secrets_settle(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == SECRETS_PLUGIN_ID);
        match entry {
            None => {
                self.secrets.apply_unavailable(
                    machine,
                    SecretsUnavailableReason::NotInstalled,
                    None,
                );
                self.secrets_settle(machine);
            }
            Some(e) if !e.enabled => {
                self.secrets.apply_unavailable(
                    machine,
                    SecretsUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.secrets_settle(machine);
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
                    self.secrets.apply_unavailable(
                        machine,
                        SecretsUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.secrets_settle(machine);
                    return;
                }
                let id = self.call_id("sec-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::SecretsCapability {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (SECRETS_PLUGIN_ID).to_string(),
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

    /// `refreshSecrets` step 2 — `capabilityOk` gate → `incompatible`
    /// (contract detail verbatim), pass → `apply_ready` with the
    /// parsed document (`parsed ?? previous` inside the store).
    fn secrets_capability_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        if !frame.ok {
            let (code, detail, kind, hint) = secrets_error_parts(frame);
            self.secrets.apply_refresh_failed(machine, &code, &detail, kind.as_deref(), hint.as_deref());
            self.secrets_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match secrets_capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.secrets.apply_unavailable(
                    machine,
                    SecretsUnavailableReason::Incompatible,
                    detail,
                );
                self.secrets_settle(machine);
            }
            Some((contract, version)) => {
                let parsed = secrets_capability_from_doc(&doc);
                self.secrets.apply_ready(machine, contract, version, parsed);
                self.secrets_settle(machine);
            }
        }
    }

    /// `fetchSecretsProbe` settle — `cap.provider?.reachability ??
    /// null` into `probe`; transport/boundary/unparseable failures
    /// land in `probeError` as the component's `errorText`.
    fn secrets_probe_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(d) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        d.probing = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(secrets_capability_from_doc)
            {
                Some(cap) => {
                    d.probe = cap.provider.and_then(|p| p.reachability);
                    d.probe_error = None;
                }
                None => {
                    d.probe = None;
                    d.probe_error = Some(secrets_bad_output_text("capability --probe"));
                }
            }
        } else {
            d.probe = None;
            d.probe_error = Some(secrets_frame_error_text(frame));
        }
    }

    /// `fetchSecretsResolve` settle — a parsed report lands even with
    /// `ok:false` (per-binding statuses ARE the answer); a foreign/
    /// malformed document is `plugin_bad_output`, a boundary failure
    /// the classified `errorText`. Both clear `report` like the TS
    /// `.catch` arm.
    fn secrets_resolve_result(
        &mut self,
        machine: &str,
        _names: &[String],
        frame: &RpcResultFrame,
    ) {
        let Some(d) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        d.resolve_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(secrets_resolve_from_doc)
            {
                Some(report) => {
                    d.resolve_report = Some(report);
                    d.resolve_error = None;
                }
                None => {
                    d.resolve_report = None;
                    d.resolve_error = Some(secrets_bad_output_text("resolve"));
                }
            }
        } else {
            d.resolve_report = None;
            d.resolve_error = Some(secrets_frame_error_text(frame));
        }
    }

    /// `runSecretsCommand` settle — `done()` clears `busy`+`pending`
    /// either way; a silent successful child still lands here only
    /// via a bridge-level error (never fabricated success), while an
    /// `ok` frame reports the honest "output not streamed" notice.
    fn secrets_mutation_result(
        &mut self,
        machine: &str,
        _command: &str,
        _names: &[String],
        _run_command: &str,
        _args: &[String],
        frame: &RpcResultFrame,
    ) {
        let Some(d) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        d.busy = false;
        d.pending = None;
        if frame.ok {
            d.notice = Some(
                "run completed (child output is not streamed through this surface)"
                    .to_string(),
            );
            d.error = None;
        } else {
            d.error = Some(secrets_frame_error_text(frame));
        }
    }

    /// `injectSecretsEnv` settle — ids + env NAMES only; the notice
    /// is `surface created — env: {names | "(none)"}`.
    fn secrets_inject_result(
        &mut self,
        machine: &str,
        _names: &[String],
        _options: &SecretsInjectOptions,
        frame: &RpcResultFrame,
    ) {
        let Some(d) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        d.busy = false;
        d.pending = None;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(secrets_inject_from_doc)
            {
                Some(result) => {
                    let env = if result.env_names.is_empty() {
                        "(none)".to_string()
                    } else {
                        result.env_names.join(", ")
                    };
                    d.notice = Some(format!("surface created — env: {env}"));
                    d.inject_result = Some(result);
                    d.error = None;
                }
                None => {
                    d.error = Some(secrets_bad_output_text("inject"));
                }
            }
        } else {
            d.error = Some(secrets_frame_error_text(frame));
        }
    }

    /// `SecretsSurfaceFixture` props — live store state + dialog
    /// slots serialized into the component's camelCase `FixtureProps`
    /// shape (`status`/`capabilityError`/`cap`/`refreshing`/`selected`/
    /// `provider`/`resolve`/`mutations`).
    pub fn secrets_props(&self, machine: &str) -> Value {
        let state = self.secrets.state(machine);
        let status = match state.map(|s| &s.status) {
            None | Some(SecretsMachineStatus::Loading) => json!({ "kind": "loading" }),
            Some(SecretsMachineStatus::Ready { contract, version }) => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            Some(SecretsMachineStatus::Unavailable { reason, detail }) => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
        };
        let capability = state.and_then(|s| s.capability.as_ref());
        let cap = capability.map(secrets_capability_json);
        let empty_dialog = SecretsDialog::new(machine);
        let d = self.secrets_dialogs.get(machine).unwrap_or(&empty_dialog);
        json!({
            "machine": machine,
            "status": status,
            "capabilityError": state.and_then(|s| s.capability_error.as_deref()),
            "cap": cap,
            "refreshing": d.refreshing,
            "selected": d.selected.iter().cloned().collect::<Vec<_>>(),
            "provider": {
                "probing": d.probing,
                "probe": d.probe.as_ref().map(|r| json!({
                    "status": r.status,
                    "detail": r.detail,
                })),
                "error": d.probe_error,
            },
            "resolve": {
                "report": d.resolve_report.as_ref().map(|r| json!({
                    "ok": r.ok,
                    "bindings": r.bindings.iter().map(|b| json!({
                        "name": b.name,
                        "env": b.env,
                        "ref": b.refr,
                        "status": b.status,
                        "detail": b.detail,
                    })).collect::<Vec<_>>(),
                    "generatedAt": r.generated_at,
                })),
                "loading": d.resolve_loading,
                "error": d.resolve_error,
            },
            "mutations": {
                "injectSurface": d.inject_surface,
                "injectWorkspace": d.inject_workspace,
                "injectTargetPane": d.inject_target_pane,
                "injectDirection": d.inject_direction,
                "injectCwd": d.inject_cwd,
                "injectLabel": d.inject_label,
                "runCommand": d.run_command,
                "runArgs": d.run_args,
                "pending": d.pending.as_ref().map(|p| match p {
                    SecretsPending::Inject { options } => json!({
                        "kind": "inject",
                        "options": {
                            "surface": options.surface,
                            "workspaceId": options.workspace_id,
                            "targetPaneId": options.target_pane_id,
                            "direction": options.direction,
                            "cwd": options.cwd,
                            "label": options.label,
                        },
                    }),
                    SecretsPending::Run { command, args } => json!({
                        "kind": "run",
                        "command": command,
                        "args": args,
                    }),
                }),
                "busy": d.busy,
                "notice": d.notice,
                "error": d.error,
                "injectResult": d.inject_result.as_ref().map(|r| json!({
                    "surface": r.surface,
                    "paneId": r.pane_id,
                    "tabId": r.tab_id,
                    "workspaceId": r.workspace_id,
                    "envNames": r.env_names,
                })),
            },
        })
    }

    /* ------------------------- projects surface (#252) ------------------ */

    /// Input-slot key — `projects:{machine}:{field}` — the
    /// `stateKey`-named `Input` buffers the component emits.
    fn projects_input_key(machine: &str, field: &str) -> String {
        format!("projects:{machine}:{field}")
    }

    /// Overwrite a named input buffer when the slot exists — the
    /// product mount's reset path (detail remount seeds, register
    /// success clear). A missing slot means the input has not mounted
    /// yet; its `value` prop seeds the fresh state instead.
    fn projects_write_input(
        named_inputs: &HashMap<String, Rc<RefCell<String>>>,
        key: &str,
        value: &str,
    ) {
        if let Some(slot) = named_inputs.get(key) {
            *slot.borrow_mut() = value.to_string();
        }
    }

    /// `cap` → the tri-state the registry helpers gate on.
    fn projects_cap_state(cap: &ProjectsCap) -> projects_domain::ProjectsCapState<'_> {
        match cap {
            ProjectsCap::Probing => projects_domain::ProjectsCapState::Probing,
            ProjectsCap::Unavailable => projects_domain::ProjectsCapState::Unavailable,
            ProjectsCap::Ready(c) => projects_domain::ProjectsCapState::Ready(c),
        }
    }

    /// The `Project` behind `selectedId` — `None` once the list no
    /// longer carries it (the TS `projects.find` chain).
    fn projects_selected(state: &ProjectsUiState) -> Option<&projects_domain::Project> {
        let id = state.selected_id.as_deref()?;
        state
            .list
            .as_ref()?
            .projects
            .iter()
            .find(|p| p.id == id)
    }

    /// Mirror the four detail input buffers back into the dialog
    /// fields — the `onChange` parity read (the product mount owns
    /// the editable text; the canonical state mirrors it).
    fn projects_read_detail_inputs(
        detail: &mut ProjectsDetailState,
        machine: &str,
        named_inputs: &HashMap<String, Rc<RefCell<String>>>,
    ) {
        let slots = [
            ("title-draft", &mut detail.title_draft),
            ("repo-paths", &mut detail.repo_paths),
            ("setting-key", &mut detail.setting_key),
            ("setting-value", &mut detail.setting_value),
        ];
        for (field, slot) in slots {
            let key = Self::projects_input_key(machine, field);
            if let Some(input) = named_inputs.get(&key) {
                let value = input.borrow().clone();
                if *slot != value {
                    *slot = value;
                }
            }
        }
    }

    /// Drive the open projects surfaces — the `ProjectsSurface`
    /// mount + section `useEffect` port. Called from the
    /// keep-mounted pump for every mounted `"projects"` surface.
    pub fn ensure_projects(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        now_ms: u64,
        named_inputs: &HashMap<String, Rc<RefCell<String>>>,
    ) {
        self.projects_ui
            .entry(machine.to_string())
            .or_insert_with(ProjectsUiState::new);

        /// Reads to issue once the state pass finishes — `call_id`
        /// needs `&mut self`, so they queue here.
        enum Issue {
            Capability,
            List { all: bool },
            Repos { project_id: String },
            Settings { project_id: String },
        }
        let mut issues = Vec::new();

        {
            let state = self.projects_ui.get_mut(machine).unwrap();

            // `useEffect(() => { projectsCapability(machine).then(setCap) },
            // [machine])` — the 30 s/10 s TTL cache + inflight dedup;
            // a settled `null` maps to `cap: null` (unavailable).
            if matches!(state.cap, ProjectsCap::Probing) {
                match self.projects_capability_cache.cached(machine, now_ms) {
                    Some(Some(cap)) => state.cap = ProjectsCap::Ready(cap),
                    Some(None) => state.cap = ProjectsCap::Unavailable,
                    None => {
                        if self.projects_capability_cache.begin_probe(machine) {
                            issues.push(Issue::Capability);
                        }
                    }
                }
            }
            let cap_state = Self::projects_cap_state(&state.cap);

            // List effect — deps `(showArchived, refreshKey,
            // listSupported)`; every change clears the list +
            // selection like the TS `setList(null); setSelectedId(null)`.
            let list_supported = projects_domain::projects_supports(&cap_state, "list");
            let list_sig = (state.show_archived, state.refresh_key, list_supported);
            if state.list_sig != Some(list_sig) {
                state.list_sig = Some(list_sig);
                state.list = None;
                state.list_error = None;
                state.selected_id = None;
                if list_supported == Some(true) {
                    state.list_loading = true;
                    issues.push(Issue::List {
                        all: state.show_archived,
                    });
                }
            }

            // `DetailSection` mount — the canonical unmount destroys
            // all detail state; `None` selection ⇒ `detail: null`.
            let selected =
                Self::projects_selected(state).map(|p| (p.id.clone(), p.title.clone()));
            match selected {
                Some((project_id, title)) => {
                    if state.detail.is_none() {
                        state.detail = Some(ProjectsDetailState::new(&project_id, &title));
                        // Mount seeds — overwrite the live buffers so a
                        // remount cannot resurrect the previous project's
                        // drafts (the `useState(title)` initializer).
                        let title_key = Self::projects_input_key(machine, "title-draft");
                        Self::projects_write_input(named_inputs, &title_key, &title);
                        for field in ["repo-paths", "setting-key", "setting-value"] {
                            let key = Self::projects_input_key(machine, field);
                            Self::projects_write_input(named_inputs, &key, "");
                        }
                    }
                    let detail = state.detail.as_mut().unwrap();
                    // `useEffect([project.id, project.title])` — the
                    // title draft re-seeds when identity changes.
                    let synced = (project_id.clone(), title.clone());
                    if detail.title_synced.as_ref() != Some(&synced) {
                        detail.title_synced = Some(synced);
                        detail.title_draft = title.clone();
                        let title_key = Self::projects_input_key(machine, "title-draft");
                        Self::projects_write_input(named_inputs, &title_key, &title);
                    }
                    // `useEffect([project.id, reposSupported,
                    // settingsSupported, refreshKey])` — live repo +
                    // settings inspection; every dep change clears both
                    // slots like the TS `setRepos(null)` chain.
                    let repos_supported =
                        projects_domain::projects_supports(&cap_state, "repos");
                    let settings_supported =
                        projects_domain::projects_supports(&cap_state, "settings");
                    let effect_sig = (
                        project_id.clone(),
                        repos_supported,
                        settings_supported,
                        state.refresh_key,
                    );
                    if detail.effect_sig.as_ref() != Some(&effect_sig) {
                        detail.effect_sig = Some(effect_sig);
                        detail.repos = None;
                        detail.repos_error = None;
                        detail.settings = None;
                        detail.settings_error = None;
                        if repos_supported == Some(true) {
                            detail.repos_loading = true;
                            issues.push(Issue::Repos {
                                project_id: project_id.clone(),
                            });
                        }
                        if settings_supported == Some(true) {
                            detail.settings_loading = true;
                            issues.push(Issue::Settings {
                                project_id: project_id.clone(),
                            });
                        }
                    }
                    Self::projects_read_detail_inputs(detail, machine, named_inputs);
                }
                None => state.detail = None,
            }

            // `RegisterSection` mount edge — mounted iff the
            // `register` mutation is advertised; the TS `useState("")`
            // initializers mean each mount starts blank.
            let register_mounted =
                projects_domain::projects_supports_mutation(&cap_state, "register")
                    == Some(true);
            if register_mounted && !state.register_mounted {
                state.reg_path.clear();
                state.reg_title.clear();
                state.reg_id.clear();
                for field in ["register-path", "register-title", "register-id"] {
                    let key = Self::projects_input_key(machine, field);
                    Self::projects_write_input(named_inputs, &key, "");
                }
            }
            state.register_mounted = register_mounted;
            // A successful register clears the form — the result
            // handler flags it because it cannot reach the buffers.
            if state.reg_clear_pending {
                state.reg_clear_pending = false;
                state.reg_path.clear();
                state.reg_title.clear();
                state.reg_id.clear();
                for field in ["register-path", "register-title", "register-id"] {
                    let key = Self::projects_input_key(machine, field);
                    Self::projects_write_input(named_inputs, &key, "");
                }
            }
            // `onChange` parity — the live buffers mirror into the
            // dialog fields every frame.
            if register_mounted {
                let slots = [
                    ("register-path", &mut state.reg_path),
                    ("register-title", &mut state.reg_title),
                    ("register-id", &mut state.reg_id),
                ];
                for (field, slot) in slots {
                    let key = Self::projects_input_key(machine, field);
                    if let Some(input) = named_inputs.get(&key) {
                        let value = input.borrow().clone();
                        if *slot != value {
                            *slot = value;
                        }
                    }
                }
            }
        }

        for issue in issues {
            let id = self.call_id("proj-read");
            match issue {
                Issue::Capability => {
                    self.pending.insert(
                        id.clone(),
                        PendingCall::ProjectsSurfaceCapability {
                            machine: machine.to_string(),
                        },
                    );
                    let _ = bridge.plugin_call(
                        machine,
                        PluginCallSpec {
                            plugin: PROJECTS_PLUGIN_ID.to_string(),
                            command: "capability".to_string(),
                            args: vec![],
                            stdin: None,
                            timeout_ms: None,
                        },
                        &id,
                    );
                }
                Issue::List { all } => {
                    self.pending.insert(
                        id.clone(),
                        PendingCall::ProjectsList {
                            machine: machine.to_string(),
                            all,
                        },
                    );
                    let _ = bridge.plugin_call(
                        machine,
                        PluginCallSpec {
                            plugin: PROJECTS_PLUGIN_ID.to_string(),
                            command: "list".to_string(),
                            args: projects_domain::projects_list_args(all),
                            stdin: None,
                            timeout_ms: None,
                        },
                        &id,
                    );
                }
                Issue::Repos { project_id } => {
                    self.pending.insert(
                        id.clone(),
                        PendingCall::ProjectsRepos {
                            machine: machine.to_string(),
                            project_id: project_id.clone(),
                        },
                    );
                    let _ = bridge.plugin_call(
                        machine,
                        PluginCallSpec {
                            plugin: PROJECTS_PLUGIN_ID.to_string(),
                            command: "repos".to_string(),
                            args: projects_domain::projects_repos_list_args(&project_id),
                            stdin: None,
                            timeout_ms: None,
                        },
                        &id,
                    );
                }
                Issue::Settings { project_id } => {
                    self.pending.insert(
                        id.clone(),
                        PendingCall::ProjectsSettings {
                            machine: machine.to_string(),
                            project_id: project_id.clone(),
                        },
                    );
                    let _ = bridge.plugin_call(
                        machine,
                        PluginCallSpec {
                            plugin: PROJECTS_PLUGIN_ID.to_string(),
                            command: "settings".to_string(),
                            args: projects_domain::projects_settings_get_args(
                                &project_id, None,
                            ),
                            stdin: None,
                            timeout_ms: None,
                        },
                        &id,
                    );
                }
            }
        }
    }

    /// Route one `click:*` event from the mounted projects surface —
    /// the `clickEvent` dispatch port (`ProjectsSurface.tsx`
    /// `onClick` handlers).
    pub fn projects_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str) {
        /// What to issue after the state mutation — `call_id` needs
        /// `&mut self`, so dispatch resolves under one borrow first.
        enum Dispatch {
            DiscoverLoad,
            Mutation(ProjectsMutationOp),
        }
        let dispatch = {
            let Some(state) = self.projects_ui.get_mut(machine) else {
                return;
            };
            match event {
                "click:Show archived" => {
                    state.show_archived = !state.show_archived;
                    return;
                }
                "click:Refresh projects" => {
                    state.refresh_key += 1;
                    return;
                }
                "click:Discover repositories" | "click:Refresh discovery results" => {
                    if state.discover_loading {
                        return;
                    }
                    state.discover_loading = true;
                    Some(Dispatch::DiscoverLoad)
                }
                _ => {
                    if let Some(id) = event.strip_prefix("click:project-select:") {
                        state.selected_id = Some(id.to_string());
                        return;
                    }
                    let detail_event = matches!(
                        event,
                        "click:Rename"
                            | "click:Pin"
                            | "click:Unpin"
                            | "click:Archive"
                            | "click:Unarchive"
                            | "click:Add repos"
                            | "click:Remove repos"
                            | "click:Set"
                    ) || event.starts_with("click:Unset:");
                    if detail_event {
                        let op = {
                            let Some(detail) = state.detail.as_ref() else {
                                return;
                            };
                            if detail.busy {
                                return;
                            }
                            let Some(project_id) = state.selected_id.clone() else {
                                return;
                            };
                            match event {
                                "click:Rename" => {
                                    let title = detail.title_draft.trim().to_string();
                                    if title.is_empty() {
                                        return;
                                    }
                                    ProjectsMutationOp::Rename { project_id, title }
                                }
                                "click:Pin" | "click:Unpin" | "click:Archive"
                                | "click:Unarchive" => {
                                    let (command, label) = match event {
                                        "click:Pin" => ("pin", "Pinned"),
                                        "click:Unpin" => ("unpin", "Unpinned"),
                                        "click:Archive" => ("archive", "Archived"),
                                        _ => ("unarchive", "Unarchived"),
                                    };
                                    ProjectsMutationOp::Flag {
                                        project_id,
                                        command,
                                        label: label.to_string(),
                                    }
                                }
                                "click:Add repos" | "click:Remove repos" => {
                                    let action = if event == "click:Add repos" {
                                        "add"
                                    } else {
                                        "remove"
                                    };
                                    let paths: Vec<String> = detail
                                        .repo_paths
                                        .split('\n')
                                        .map(str::trim)
                                        .filter(|line| !line.is_empty())
                                        .map(str::to_string)
                                        .collect();
                                    if paths.is_empty() {
                                        return;
                                    }
                                    ProjectsMutationOp::Repos {
                                        project_id,
                                        action,
                                        paths,
                                    }
                                }
                                "click:Set" => {
                                    let key = detail.setting_key.trim().to_string();
                                    let value = detail.setting_value.clone();
                                    if key.is_empty() || value.trim().is_empty() {
                                        return;
                                    }
                                    ProjectsMutationOp::SettingsSet {
                                        project_id,
                                        key,
                                        value,
                                    }
                                }
                                _ => {
                                    let key = event["click:Unset:".len()..].to_string();
                                    if key.is_empty() {
                                        return;
                                    }
                                    ProjectsMutationOp::SettingsUnset { project_id, key }
                                }
                            }
                        };
                        if let Some(detail) = state.detail.as_mut() {
                            detail.busy = true;
                        }
                        Some(Dispatch::Mutation(op))
                    } else if event == "click:Register" {
                        if state.reg_busy {
                            return;
                        }
                        let path = state.reg_path.trim().to_string();
                        if path.is_empty() {
                            return;
                        }
                        state.reg_busy = true;
                        Some(Dispatch::Mutation(ProjectsMutationOp::Register {
                            path,
                            title: state.reg_title.clone(),
                            id: state.reg_id.clone(),
                        }))
                    } else if let Some(root) = event.strip_prefix("click:Register:") {
                        if state.discover_busy_root.is_some() || root.is_empty() {
                            return;
                        }
                        state.discover_busy_root = Some(root.to_string());
                        Some(Dispatch::Mutation(ProjectsMutationOp::DiscoverRegister {
                            root: root.to_string(),
                        }))
                    } else {
                        return;
                    }
                }
            }
        };
        let Some(dispatch) = dispatch else {
            return;
        };
        match dispatch {
            Dispatch::DiscoverLoad => {
                let id = self.call_id("proj-discover");
                self.pending.insert(
                    id.clone(),
                    PendingCall::ProjectsDiscover {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: PROJECTS_PLUGIN_ID.to_string(),
                        command: "discover".to_string(),
                        args: projects_domain::projects_discover_args(),
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                );
            }
            Dispatch::Mutation(op) => {
                let (command, args) = Self::projects_mutation_call(&op);
                let id = self.call_id("proj-mut");
                self.pending.insert(
                    id.clone(),
                    PendingCall::ProjectsMutation {
                        machine: machine.to_string(),
                        op,
                    },
                );
                let _ = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: PROJECTS_PLUGIN_ID.to_string(),
                        command,
                        args,
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                );
            }
        }
    }

    /// `(command, args)` for one mutation op — the argv builders in
    /// `crate::projects` keep the wire shape identical to the TS
    /// `buildArgv` calls.
    fn projects_mutation_call(op: &ProjectsMutationOp) -> (String, Vec<String>) {
        match op {
            ProjectsMutationOp::Rename { project_id, title } => (
                "update".to_string(),
                projects_domain::projects_update_args(
                    project_id,
                    &projects_domain::ProjectsUpdateOptions {
                        title: Some(title.clone()),
                        ..Default::default()
                    },
                ),
            ),
            ProjectsMutationOp::Flag {
                project_id,
                command,
                ..
            } => (
                command.to_string(),
                projects_domain::projects_flag_args(project_id),
            ),
            ProjectsMutationOp::Repos {
                project_id,
                action,
                paths,
            } => (
                "repos".to_string(),
                projects_domain::projects_repos_paths_args(action, project_id, paths),
            ),
            ProjectsMutationOp::SettingsSet {
                project_id,
                key,
                value,
            } => (
                "settings".to_string(),
                projects_domain::projects_settings_set_args(
                    project_id,
                    key,
                    std::slice::from_ref(value),
                ),
            ),
            ProjectsMutationOp::SettingsUnset { project_id, key } => (
                "settings".to_string(),
                projects_domain::projects_settings_unset_args(project_id, key),
            ),
            ProjectsMutationOp::Register { path, title, id } => (
                "register".to_string(),
                projects_domain::projects_register_args(
                    path,
                    Some(title.as_str()),
                    Some(id.as_str()),
                ),
            ),
            ProjectsMutationOp::DiscoverRegister { root } => (
                "register".to_string(),
                projects_domain::projects_register_args(root, None, None),
            ),
        }
    }

    /// `pushNotice` queue drain — same shape as the other surfaces.
    pub fn take_projects_notices(&mut self) -> Vec<AutomationsNotice> {
        std::mem::take(&mut self.projects_notices)
    }

    /// Lifecycle sync — drop UI state + cache entries for machines
    /// that left `bridge.machines` (the TS keeps everything; the port
    /// prunes departed machines like the other surface states).
    pub fn projects_sync_machines(&mut self, bridge: &BridgeHost, _now_ms: u64) {
        let keep: HashSet<String> = bridge
            .machines
            .iter()
            .filter_map(|m| m.id.clone())
            .collect();
        self.projects_ui.retain(|m, _| keep.contains(m));
        self.projects_capability_cache.prune(&keep);
    }

    /// The `plugin_call` error → `pushNotice`/`*Error` text — the
    /// `classifyProjectsError` → `projectsErrorText` chain.
    fn projects_frame_error_text(frame: &RpcResultFrame) -> String {
        let (code, detail) = rpc_error_parts(frame);
        let fields = frame
            .error
            .as_ref()
            .and_then(|e| e.get("fields"))
            .filter(|f| f.is_object());
        projects_domain::projects_error_text(&projects_domain::classify_projects_error(
            &code, &detail, fields,
        ))
    }

    /// `ok` + unparseable doc → the `plugin_bad_output` classification
    /// (same message shape as the other surfaces).
    fn projects_bad_output_text(what: &str) -> String {
        projects_domain::projects_error_text(
            &projects_domain::classify_projects_error(
                projects_domain::PLUGIN_BAD_OUTPUT,
                &format!("projects plugin returned an unrecognized {what} document"),
                None,
            ),
        )
    }

    /// `capability` result — cache write + `setCap` parity. A failed
    /// or unparseable probe maps to `cap: null` (`Unavailable`).
    fn projects_surface_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        now_ms: u64,
    ) {
        self.projects_capability_cache.end_probe(machine);
        let parsed = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(projects_capability_from_doc)
        } else {
            None
        };
        self.projects_capability_cache
            .cache(machine, parsed.clone(), now_ms);
        if let Some(state) = self.projects_ui.get_mut(machine) {
            state.cap = match parsed {
                Some(cap) => ProjectsCap::Ready(cap),
                None => ProjectsCap::Unavailable,
            };
        }
    }

    /// `list` result — `setList`/`setListError`/`setListLoading`
    /// parity; a failed or unparseable response clears the list.
    fn projects_list_result(&mut self, machine: &str, _all: bool, frame: &RpcResultFrame) {
        let Some(state) = self.projects_ui.get_mut(machine) else {
            return;
        };
        state.list_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(projects_domain::projects_list_from_doc)
            {
                Some(list) => {
                    state.list = Some(list);
                    state.list_error = None;
                }
                None => {
                    state.list = None;
                    state.list_error = Some(Self::projects_bad_output_text("list"));
                }
            }
        } else {
            state.list = None;
            state.list_error = Some(Self::projects_frame_error_text(frame));
        }
    }

    /// `repos list` result — applies to the mounted detail section
    /// unconditionally, matching the TS closure (a project switch
    /// mid-flight lands on the new selection, faithful to React).
    fn projects_repos_result(
        &mut self,
        machine: &str,
        _project_id: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(state) = self.projects_ui.get_mut(machine) else {
            return;
        };
        let Some(detail) = state.detail.as_mut() else {
            return;
        };
        detail.repos_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(projects_domain::project_repos_from_doc)
            {
                Some(repos) => {
                    detail.repos = Some(repos);
                    detail.repos_error = None;
                }
                None => {
                    detail.repos = None;
                    detail.repos_error = Some(Self::projects_bad_output_text("repos"));
                }
            }
        } else {
            detail.repos = None;
            detail.repos_error = Some(Self::projects_frame_error_text(frame));
        }
    }

    /// `settings get` result — same apply shape as repos.
    fn projects_settings_result(
        &mut self,
        machine: &str,
        _project_id: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(state) = self.projects_ui.get_mut(machine) else {
            return;
        };
        let Some(detail) = state.detail.as_mut() else {
            return;
        };
        detail.settings_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(|doc| projects_domain::project_settings_from_doc(doc, "get"))
            {
                Some(settings) => {
                    detail.settings = Some(settings);
                    detail.settings_error = None;
                }
                None => {
                    detail.settings = None;
                    detail.settings_error = Some(Self::projects_bad_output_text("settings"));
                }
            }
        } else {
            detail.settings = None;
            detail.settings_error = Some(Self::projects_frame_error_text(frame));
        }
    }

    /// `discover` result — `setDiscoverResult`/`pushNotice` parity:
    /// a failed or unparseable response clears the result AND raises
    /// an error notice ("Discover failed").
    fn projects_discover_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(state) = self.projects_ui.get_mut(machine) else {
            return;
        };
        state.discover_loading = false;
        let outcome = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(projects_domain::projects_discover_from_doc)
        } else {
            None
        };
        match outcome {
            Some(result) => state.discover_result = Some(result),
            None => {
                state.discover_result = None;
                let body = if frame.ok {
                    Self::projects_bad_output_text("discover")
                } else {
                    Self::projects_frame_error_text(frame)
                };
                self.projects_notices
                    .push(("error", "Discover failed".to_string(), Some(body)));
            }
        }
    }

    /// Mutation result — the `useProjectsMutation` + `mutate` +
    /// `onRegistered` port. Success pushes the notice, clears the
    /// busy flag and bumps `refreshKey` (register ops additionally
    /// select the new project / re-run discovery / clear the form);
    /// failure pushes the classified error notice and clears busy
    /// without refreshing.
    fn projects_mutation_result(
        &mut self,
        machine: &str,
        op: ProjectsMutationOp,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        /// What the parsed doc carries — `Project` for update/flag/
        /// repos/register payloads; settings ops only need the parse
        /// to succeed (the notice text comes from the op, not the doc).
        enum Parsed {
            Project(projects_domain::ProjectDoc),
            Settings,
        }

        // `(command, what)` for the `plugin_bad_output` classification.
        let command_storage;
        let (command, what) = match &op {
            ProjectsMutationOp::Rename { .. } => ("update", "update"),
            ProjectsMutationOp::Flag { command, .. } => (*command, *command),
            ProjectsMutationOp::Repos { action, .. } => {
                command_storage = format!("repos {action}");
                (command_storage.as_str(), command_storage.as_str())
            }
            ProjectsMutationOp::SettingsSet { .. } => ("set", "settings set"),
            ProjectsMutationOp::SettingsUnset { .. } => ("unset", "settings unset"),
            ProjectsMutationOp::Register { .. }
            | ProjectsMutationOp::DiscoverRegister { .. } => ("register", "register"),
        };

        let parsed = if !frame.ok {
            None
        } else {
            let doc = frame.result.clone().unwrap_or(Value::Null);
            match &op {
                ProjectsMutationOp::SettingsSet { .. }
                | ProjectsMutationOp::SettingsUnset { .. } => {
                    projects_domain::project_settings_from_doc(&doc, command)
                        .map(|_| Parsed::Settings)
                }
                _ => projects_domain::project_mutation_from_doc(&doc, command)
                    .map(Parsed::Project),
            }
        };

        let Some(state) = self.projects_ui.get_mut(machine) else {
            return;
        };

        match parsed {
            Some(doc) if frame.ok => {
                // Success notice text — the `pushNotice` parity.
                let notice = match (&op, &doc) {
                    (ProjectsMutationOp::Rename { title, .. }, _) => {
                        format!("Renamed to \"{title}\"")
                    }
                    (
                        ProjectsMutationOp::Flag {
                            project_id, label, ..
                        },
                        _,
                    ) => format!("{label} {project_id}"),
                    (ProjectsMutationOp::Repos { action, .. }, Parsed::Project(d)) => {
                        if *action == "add" {
                            format!("Added repos to {}", d.project.id)
                        } else {
                            format!("Removed repos from {}", d.project.id)
                        }
                    }
                    (ProjectsMutationOp::Repos { .. }, _) => "Repos updated".to_string(),
                    (ProjectsMutationOp::SettingsSet { key, .. }, _) => {
                        format!("Set {key}")
                    }
                    (ProjectsMutationOp::SettingsUnset { key, .. }, _) => {
                        format!("Unset {key}")
                    }
                    (
                        ProjectsMutationOp::Register { .. }
                        | ProjectsMutationOp::DiscoverRegister { .. },
                        Parsed::Project(d),
                    ) => format!("Registered \"{}\"", d.project.title),
                    (_, Parsed::Settings) => String::new(),
                };
                self.projects_notices
                    .push(("info", notice, None));

                match &op {
                    ProjectsMutationOp::Rename { .. }
                    | ProjectsMutationOp::Flag { .. }
                    | ProjectsMutationOp::Repos { .. }
                    | ProjectsMutationOp::SettingsSet { .. }
                    | ProjectsMutationOp::SettingsUnset { .. } => {
                        if let Some(detail) = state.detail.as_mut() {
                            detail.busy = false;
                        }
                        state.refresh_key += 1;
                    }
                    ProjectsMutationOp::Register { .. } => {
                        state.reg_busy = false;
                        state.reg_clear_pending = true;
                        state.refresh_key += 1;
                    }
                    ProjectsMutationOp::DiscoverRegister { .. } => {
                        state.discover_busy_root = None;
                        state.refresh_key += 1;
                        // `onRegistered` — re-run discovery so the
                        // just-registered root drops out of the list.
                        state.discover_loading = true;
                        let id = self.call_id("proj-discover");
                        self.pending.insert(
                            id.clone(),
                            PendingCall::ProjectsDiscover {
                                machine: machine.to_string(),
                            },
                        );
                        let _ = bridge.plugin_call(
                            machine,
                            PluginCallSpec {
                                plugin: PROJECTS_PLUGIN_ID.to_string(),
                                command: "discover".to_string(),
                                args: projects_domain::projects_discover_args(),
                                stdin: None,
                                timeout_ms: None,
                            },
                            &id,
                        );
                    }
                }
            }
            _ => {
                // Failure — `mutations.run` catch parity: classified
                // error notice, busy cleared, no refresh.
                let (title, body) = if frame.ok {
                    (
                        "Projects mutation failed".to_string(),
                        Some(Self::projects_bad_output_text(what)),
                    )
                } else {
                    (
                        if matches!(
                            op,
                            ProjectsMutationOp::Register { .. }
                                | ProjectsMutationOp::DiscoverRegister { .. }
                        ) {
                            "Register failed".to_string()
                        } else {
                            "Projects mutation failed".to_string()
                        },
                        Some(Self::projects_frame_error_text(frame)),
                    )
                };
                self.projects_notices
                    .push(("error", title, body));
                match &op {
                    ProjectsMutationOp::Rename { .. }
                    | ProjectsMutationOp::Flag { .. }
                    | ProjectsMutationOp::Repos { .. }
                    | ProjectsMutationOp::SettingsSet { .. }
                    | ProjectsMutationOp::SettingsUnset { .. } => {
                        if let Some(detail) = state.detail.as_mut() {
                            detail.busy = false;
                        }
                    }
                    ProjectsMutationOp::Register { .. } => state.reg_busy = false,
                    ProjectsMutationOp::DiscoverRegister { .. } => {
                        state.discover_busy_root = None;
                    }
                }
            }
        }
    }

    /// Serialize one registry `Project` — the fixture's snake_case
    /// domain shape (`remote`/`added_at` optional → `null`).
    fn projects_project_json(p: &projects_domain::Project) -> Value {
        json!({
            "id": p.id.as_str(),
            "title": p.title.as_str(),
            "repos": p
                .repos
                .iter()
                .map(|r| {
                    json!({
                        "root": r.root.as_str(),
                        "remote": r.remote.as_deref(),
                        "added_at": r.added_at.as_deref(),
                    })
                })
                .collect::<Vec<_>>(),
            "pinned": p.pinned,
            "archived": p.archived,
            "created_at": p.created_at.as_deref(),
            "updated_at": p.updated_at.as_deref(),
        })
    }

    fn projects_list_json(list: &projects_domain::ProjectsList) -> Value {
        json!({
            "projects": list
                .projects
                .iter()
                .map(Self::projects_project_json)
                .collect::<Vec<_>>(),
            "generated_at": list.generated_at.as_deref(),
        })
    }

    /// `ProjectReposResult` — live repo rows plus the skipped list;
    /// `branch`/`dirty`/`has_submodules` stay `null` when the
    /// checkout is unreachable (the TS tri-state).
    fn projects_repos_json(repos: &projects_domain::ProjectRepos) -> Value {
        json!({
            "project_id": repos.project_id.as_str(),
            "repos": repos
                .repos
                .iter()
                .map(|r| {
                    json!({
                        "root": r.root.as_str(),
                        "remote": r.remote.as_deref(),
                        "added_at": r.added_at.as_deref(),
                        "branch": r.branch.as_deref(),
                        "dirty": r.dirty,
                        "has_submodules": r.has_submodules,
                    })
                })
                .collect::<Vec<_>>(),
            "skipped": repos
                .skipped
                .iter()
                .map(|s| json!({"root": s.root.as_str(), "reason": s.reason.as_str()}))
                .collect::<Vec<_>>(),
            "generated_at": repos.generated_at.as_deref(),
        })
    }

    /// `ProjectSettingsResult` — `settings` is the ordered string map
    /// (`Object.entries` order); `None` stays `null` like the TS.
    fn projects_settings_json(settings: &projects_domain::ProjectSettings) -> Value {
        let map = settings.settings.as_ref().map(|entries| {
            entries
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect::<serde_json::Map<String, Value>>()
        });
        json!({
            "op": settings.op.as_str(),
            "project": settings.project.as_str(),
            "key": settings.key.as_deref(),
            "value": settings.value.as_deref(),
            "settings": map,
            "generated_at": settings.generated_at.as_deref(),
        })
    }

    /// `ProjectsDiscoverResult` — session-pane repo rows plus the
    /// skipped cwds (`cwd`/`reason` pairs).
    fn projects_discover_json(discover: &projects_domain::ProjectsDiscover) -> Value {
        json!({
            "repos": discover
                .repos
                .iter()
                .map(|r| {
                    json!({
                        "cwd": r.cwd.as_str(),
                        "root": r.root.as_str(),
                        "remote": r.remote.as_deref(),
                        "registered_project_id": r.registered_project_id.as_deref(),
                    })
                })
                .collect::<Vec<_>>(),
            "skipped": discover
                .skipped
                .iter()
                .map(|s| json!({"cwd": s.cwd.as_str(), "reason": s.reason.as_str()}))
                .collect::<Vec<_>>(),
            "generated_at": discover.generated_at.as_deref(),
        })
    }

    /// The `projects` surface props — the `ProjectsSurfaceProps`
    /// camelCase envelope the fixture consumes. `cap` stays absent
    /// while probing (the fixture's tri-state), `null` on boundary
    /// failure, object when ready; `detail` is present iff a project
    /// is selected (the `DetailSection` mount edge).
    pub fn projects_props(&self, machine: &str) -> Value {
        let Some(state) = self.projects_ui.get(machine) else {
            return json!({ "machine": machine });
        };
        let mut props = json!({
            "machine": machine,
            "listError": state.list_error.as_deref(),
            "listLoading": state.list_loading,
            "showArchived": state.show_archived,
            "selectedId": state.selected_id.as_deref(),
            "list": state.list.as_ref().map(Self::projects_list_json),
            "discover": {
                "result": state.discover_result.as_ref().map(Self::projects_discover_json),
                "loading": state.discover_loading,
                "busyRoot": state.discover_busy_root.as_deref(),
            },
            "register": {
                "path": state.reg_path.as_str(),
                "title": state.reg_title.as_str(),
                "id": state.reg_id.as_str(),
                "busy": state.reg_busy,
            },
        });
        match &state.cap {
            ProjectsCap::Probing => {}
            ProjectsCap::Unavailable => props["cap"] = Value::Null,
            ProjectsCap::Ready(cap) => {
                let mut commands: Vec<&str> =
                    cap.commands.iter().map(String::as_str).collect();
                let mut mutations: Vec<&str> = cap
                    .mutation_commands
                    .iter()
                    .map(String::as_str)
                    .collect();
                commands.sort_unstable();
                mutations.sort_unstable();
                props["cap"] = json!({
                    "contractOk": cap.contract_ok,
                    "contract": cap.contract.as_str(),
                    "commands": commands,
                    "mutationCommands": mutations,
                    "readOnly": cap.read_only,
                });
            }
        }
        if let (Some(detail), Some(project)) =
            (state.detail.as_ref(), Self::projects_selected(state))
        {
            props["detail"] = json!({
                "project": Self::projects_project_json(project),
                "repos": detail.repos.as_ref().map(Self::projects_repos_json),
                "reposError": detail.repos_error.as_deref(),
                "reposLoading": detail.repos_loading,
                "settings": detail
                    .settings
                    .as_ref()
                    .map(Self::projects_settings_json),
                "settingsError": detail.settings_error.as_deref(),
                "settingsLoading": detail.settings_loading,
                "titleDraft": detail.title_draft.as_str(),
                "repoPaths": detail.repo_paths.as_str(),
                "settingKey": detail.setting_key.as_str(),
                "settingValue": detail.setting_value.as_str(),
                "busy": detail.busy,
            });
        }
        props
    }

    /* ------------------- project scripts surface (#1381) ---------------- */

    /// The `Project` behind `selectedProjectId` — `None` when the
    /// pick is unset or the list no longer carries it (the TS
    /// `projectsResult?.projects.find` chain).
    fn scripts_selected_project(
        state: &ScriptsUiState,
    ) -> Option<&ProjectSummary> {
        let id = state.selected_project_id.as_deref()?;
        state
            .projects
            .as_ref()?
            .projects
            .iter()
            .find(|p| p.id == id)
    }

    /// `effectiveRepo` — `repoRoot` only for multi-repo projects;
    /// single-repo projects never send `--repo` (the plugin defaults
    /// to the first registered repo).
    fn scripts_effective_repo(
        multi_repo: bool,
        repo_root: Option<&str>,
    ) -> Option<String> {
        if multi_repo {
            repo_root.map(str::to_string)
        } else {
            None
        }
    }

    /// `detailRunId` — the selected run's id resolved through the
    /// runs list (`selectedRun?.run_id ?? null`).
    fn scripts_detail_run_id(state: &ScriptsUiState) -> Option<String> {
        let id = state.selected_run_id.as_deref()?;
        state
            .runs
            .as_ref()?
            .iter()
            .find(|r| r.run_id == id)
            .map(|r| r.run_id.clone())
    }

    /// Issue one scripts-surface read/mutation — the shared
    /// `plugin_call` dispatch for `ensure_scripts`,
    /// `scripts_action` and the mutation result's `loadRuns`.
    fn scripts_issue(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        prefix: &str,
        command: &str,
        args: Vec<String>,
        pending: PendingCall,
    ) {
        let id = self.call_id(prefix);
        self.pending.insert(id.clone(), pending);
        let _ = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: PROJECTS_PLUGIN_ID.to_string(),
                command: command.to_string(),
                args,
                stdin: None,
                timeout_ms: None,
            },
            &id,
        );
    }

    /// `loadProjects` — the projects-picker fetch shared by the
    /// support-gated effect, Refresh-projects and `refreshAll`.
    fn scripts_load_projects(&mut self, bridge: &BridgeHost, machine: &str) {
        if let Some(state) = self.scripts_ui.get_mut(machine) {
            state.projects_loading = true;
            state.projects_error = None;
        }
        self.scripts_issue(
            bridge,
            machine,
            "scr-proj",
            "list",
            projects_list_args(false),
            PendingCall::ScriptsProjectsList {
                machine: machine.to_string(),
            },
        );
    }

    /// `loadRuns` — the runs-picker fetch shared by the
    /// support+refreshKey-gated effect, `refreshAll`, `runScript`
    /// success and `stopRun` success.
    fn scripts_load_runs(&mut self, bridge: &BridgeHost, machine: &str) {
        if let Some(state) = self.scripts_ui.get_mut(machine) {
            state.runs_loading = true;
            state.runs_error = None;
        }
        self.scripts_issue(
            bridge,
            machine,
            "scr-runs",
            "scripts",
            project_scripts_results_args(None),
            PendingCall::ScriptsRunsList {
                machine: machine.to_string(),
            },
        );
    }

    /// Drive the open project-scripts surfaces — the
    /// `ProjectScriptsSurface` mount + section `useEffect` port.
    /// Called from the keep-mounted pump for every mounted
    /// `"scripts"` surface.
    pub fn ensure_scripts(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        self.scripts_ui
            .entry(machine.to_string())
            .or_insert_with(ScriptsUiState::new);

        /// Reads to issue once the state pass finishes — `call_id`
        /// needs `&mut self`, so they queue here.
        enum Issue {
            Capability,
            ProjectsList,
            RunsList,
            ScriptsList { sig: ScriptsEffectSig },
            Logs { run_id: String },
        }
        let mut issues = Vec::new();

        {
            let state = self.scripts_ui.get_mut(machine).unwrap();

            // `useEffect(() => { projectScriptsCapability(machine)
            // .then(setCap) }, [machine])` — the shared 30 s/10 s TTL
            // cache + inflight dedup.
            if matches!(state.cap, ProjectsCap::Probing) {
                match self.projects_capability_cache.cached(machine, now_ms) {
                    Some(Some(cap)) => state.cap = ProjectsCap::Ready(cap),
                    Some(None) => state.cap = ProjectsCap::Unavailable,
                    None => {
                        if self.projects_capability_cache.begin_probe(machine) {
                            issues.push(Issue::Capability);
                        }
                    }
                }
            }
            let cap_state = Self::projects_cap_state(&state.cap);
            let projects_supported =
                projects_domain::projects_supports(&cap_state, "list");
            let scripts_supported =
                projects_domain::projects_supports(&cap_state, "scripts");

            // Owned resolution snapshot — the `&ProjectSummary`
            // cannot outlive the field mutations below.
            let (resolved_id, first_repo_root, repo_count) = {
                let resolved = Self::scripts_selected_project(state);
                (
                    resolved.map(|p| p.id.clone()),
                    resolved
                        .and_then(|p| p.repos.first())
                        .map(|r| r.root.clone()),
                    resolved.map(|p| p.repos.len()).unwrap_or(0),
                )
            };

            // Project-reset effect — deps `[selectedProject?.id]`;
            // runs before the scripts-list effect so `effectiveRepo`
            // is already the new project's first root (the TS lets
            // the stale-repo fetch fire then cancels it — same net
            // result, one fewer wire call).
            if state.reset_sig != Some(resolved_id.clone()) {
                state.reset_sig = Some(resolved_id.clone());
                state.repo_root = first_repo_root;
                state.selected_run_id = None;
                state.scripts = None;
                state.scripts_error = None;
                state.scripts_loading = false;
                state.busy_name = None;
                state.shell = "auto".to_string();
            }

            // Projects effect — deps `[projectsSupported]`; fires
            // `loadProjects` when supported (no refreshKey dep).
            if state.projects_sig != Some(projects_supported) {
                state.projects_sig = Some(projects_supported);
                if projects_supported == Some(true) {
                    issues.push(Issue::ProjectsList);
                }
            }

            // Runs effect — deps `[scriptsSupported, refreshKey]`;
            // `loadRuns` clears the error + sets loading but keeps
            // the previous runs visible while refetching.
            let runs_sig = (scripts_supported, state.refresh_key);
            if state.runs_sig != Some(runs_sig) {
                state.runs_sig = Some(runs_sig);
                if scripts_supported == Some(true) {
                    issues.push(Issue::RunsList);
                }
            }

            // Scripts-list effect — deps `[selectedProject?.id,
            // effectiveRepo, scriptsSupported, refreshKey]`; clears
            // the slot on every dep change like the TS.
            let effective_repo =
                Self::scripts_effective_repo(repo_count > 1, state.repo_root.as_deref());
            let scripts_sig = ScriptsEffectSig {
                project_id: resolved_id.clone(),
                repo: effective_repo.clone(),
                supported: scripts_supported,
                refresh_key: state.refresh_key,
            };
            if state.scripts_sig.as_ref() != Some(&scripts_sig) {
                state.scripts_sig = Some(scripts_sig.clone());
                state.scripts = None;
                state.scripts_error = None;
                state.scripts_loading = false;
                if resolved_id.is_some() && scripts_supported == Some(true) {
                    state.scripts_loading = true;
                    issues.push(Issue::ScriptsList { sig: scripts_sig });
                }
            }

            // Logs effect — deps `[detailRunId]`; clears the slot on
            // every change like the TS.
            let detail_run_id = Self::scripts_detail_run_id(state);
            if state.logs_sig.as_ref() != Some(&detail_run_id) {
                state.logs_sig = Some(detail_run_id.clone());
                state.logs = None;
                state.logs_error = None;
                state.logs_loading = false;
                if let Some(run_id) = detail_run_id {
                    state.logs_loading = true;
                    issues.push(Issue::Logs { run_id });
                }
            }
        }

        for issue in issues {
            match issue {
                Issue::Capability => {
                    self.scripts_issue(
                        bridge,
                        machine,
                        "scr-cap",
                        "capability",
                        vec![],
                        PendingCall::ScriptsSurfaceCapability {
                            machine: machine.to_string(),
                        },
                    );
                }
                Issue::ProjectsList => self.scripts_load_projects(bridge, machine),
                Issue::RunsList => self.scripts_load_runs(bridge, machine),
                Issue::ScriptsList { sig } => {
                    let Some(project_id) = sig.project_id.clone() else {
                        continue;
                    };
                    let args =
                        project_scripts_list_args(&project_id, sig.repo.as_deref());
                    self.scripts_issue(
                        bridge,
                        machine,
                        "scr-list",
                        "scripts",
                        args,
                        PendingCall::ScriptsScriptsList {
                            machine: machine.to_string(),
                            sig,
                        },
                    );
                }
                Issue::Logs { run_id } => {
                    self.scripts_issue(
                        bridge,
                        machine,
                        "scr-logs",
                        "scripts",
                        project_scripts_logs_args(&run_id),
                        PendingCall::ScriptsLogs {
                            machine: machine.to_string(),
                            run_id,
                        },
                    );
                }
            }
        }
    }

    /// Route one `click:*` event from the mounted scripts surface —
    /// the `onClick`/`onRefresh` dispatch port
    /// (`ProjectScriptsSurface.tsx`).
    pub fn scripts_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str) {
        /// What to issue after the state mutation.
        enum Dispatch {
            ProjectsList,
            RunsList,
            Mutation(ScriptsMutationOp),
        }
        let mut dispatches: Vec<Dispatch> = Vec::new();
        {
            let Some(state) = self.scripts_ui.get_mut(machine) else {
                return;
            };
            if let Some(id) = event.strip_prefix("click:project-select:") {
                if !id.is_empty() {
                    state.selected_project_id = Some(id.to_string());
                }
                return;
            }
            if let Some(run_id) = event.strip_prefix("click:run-select:") {
                if run_id.is_empty() {
                    return;
                }
                // `setSelectedRunId(prev => prev === run.run_id ?
                // null : run.run_id)` — row click toggles.
                state.selected_run_id = if state.selected_run_id.as_deref()
                    == Some(run_id)
                {
                    None
                } else {
                    Some(run_id.to_string())
                };
                return;
            }
            match event {
                "click:Refresh projects:refresh-projects" => {
                    // `onRefreshProjects={loadProjects}`.
                    state.projects_loading = true;
                    state.projects_error = None;
                    dispatches.push(Dispatch::ProjectsList);
                }
                "click:Refresh runs:refresh-runs" => {
                    // `onRefreshRuns={refreshAll}` — refreshKey++ +
                    // loadProjects + loadRuns; the key bump also
                    // retriggers the scripts/runs effects next
                    // ensure (the TS double-fetches runs the same
                    // way).
                    state.refresh_key += 1;
                    state.projects_loading = true;
                    state.projects_error = None;
                    state.runs_loading = true;
                    state.runs_error = None;
                    dispatches.push(Dispatch::ProjectsList);
                    dispatches.push(Dispatch::RunsList);
                }
                _ => {
                    if let Some(name) = event.strip_prefix("click:Run:") {
                        if name.is_empty() {
                            return;
                        }
                        // `runScript` — needs the resolved project;
                        // `busyName` is per-script so different
                        // scripts may overlap like the TS.
                        let Some(project) =
                            Self::scripts_selected_project(state)
                        else {
                            return;
                        };
                        let project_id = project.id.clone();
                        let repo = Self::scripts_effective_repo(
                            project.repos.len() > 1,
                            state.repo_root.as_deref(),
                        );
                        let shell = state.shell.clone();
                        state.busy_name = Some(name.to_string());
                        dispatches.push(Dispatch::Mutation(ScriptsMutationOp::Run {
                            project_id,
                            name: name.to_string(),
                            repo,
                            shell,
                        }));
                    } else if let Some(run_id) = event.strip_prefix("click:Stop:") {
                        if run_id.is_empty() || state.stop_busy {
                            return;
                        }
                        state.stop_busy = true;
                        dispatches.push(Dispatch::Mutation(ScriptsMutationOp::Stop {
                            run_id: run_id.to_string(),
                        }));
                    }
                }
            }
        }
        for dispatch in dispatches {
            match dispatch {
                Dispatch::ProjectsList => self.scripts_load_projects(bridge, machine),
                Dispatch::RunsList => self.scripts_load_runs(bridge, machine),
                Dispatch::Mutation(op) => {
                    let (command, args) = match &op {
                        ScriptsMutationOp::Run {
                            project_id,
                            name,
                            repo,
                            shell,
                        } => (
                            "scripts".to_string(),
                            project_scripts_run_args(
                                project_id,
                                name,
                                repo.as_deref(),
                                Some(shell.as_str()),
                            ),
                        ),
                        ScriptsMutationOp::Stop { run_id } => (
                            "scripts".to_string(),
                            project_scripts_stop_args(run_id),
                        ),
                    };
                    self.scripts_issue(
                        bridge,
                        machine,
                        "scr-mut",
                        &command,
                        args,
                        PendingCall::ScriptsMutation {
                            machine: machine.to_string(),
                            op,
                        },
                    );
                }
            }
        }
    }

    /// Prune per-machine scripts state with the machine set —
    /// mirrors `projects_sync_machines` (the shared capability cache
    /// is pruned there).
    pub fn scripts_sync_machines(&mut self, bridge: &BridgeHost, _now_ms: u64) {
        let keep: HashSet<String> = bridge
            .machines
            .iter()
            .filter_map(|m| m.id.clone())
            .collect();
        self.scripts_ui.retain(|m, _| keep.contains(m));
    }

    /// `pushNotice` queue — scripts run/stop outcomes.
    pub fn take_scripts_notices(&mut self) -> Vec<AutomationsNotice> {
        std::mem::take(&mut self.scripts_notices)
    }

    /// The `plugin_call` error → surface `*Error`/`pushNotice` text —
    /// the `classifyProjectScriptsError` → `projectsErrorText`
    /// chain (`ProjectScriptsSurface.tsx` tables, distinct wording
    /// from the projects registry surface).
    fn scripts_frame_error_text(frame: &RpcResultFrame) -> String {
        let (code, detail) = rpc_error_parts(frame);
        let fields = frame
            .error
            .as_ref()
            .and_then(|e| e.get("fields"))
            .filter(|f| f.is_object());
        scripts_error_text(&classify_project_scripts_error(
            &code, &detail, fields,
        ))
    }

    /// `ok` + unparseable doc → the `plugin_bad_output` classification
    /// (the TS `badOutput(command)` message shape).
    fn scripts_bad_output_text(what: &str) -> String {
        scripts_error_text(&classify_project_scripts_error(
            projects_domain::PLUGIN_BAD_OUTPUT,
            &format!("projects plugin returned an unrecognized {what} document"),
            None,
        ))
    }

    /// `capability` result — shared-cache write + `setCap` parity.
    /// A failed or unparseable probe maps to `cap: null`
    /// (`Unavailable`).
    fn scripts_surface_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        now_ms: u64,
    ) {
        self.projects_capability_cache.end_probe(machine);
        let parsed = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(projects_capability_from_doc)
        } else {
            None
        };
        self.projects_capability_cache
            .cache(machine, parsed.clone(), now_ms);
        if let Some(state) = self.scripts_ui.get_mut(machine) {
            state.cap = match parsed {
                Some(cap) => ProjectsCap::Ready(cap),
                None => ProjectsCap::Unavailable,
            };
        }
    }

    /// `list` result — `setProjectsResult`/`setProjectsError`/
    /// `setProjectsLoading` + the `setSelectedProjectId` validity
    /// fallback parity; a failed or unparseable response clears the
    /// result.
    fn scripts_projects_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(state) = self.scripts_ui.get_mut(machine) else {
            return;
        };
        state.projects_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(projects_list_from_doc)
            {
                Some(result) => {
                    // `prev !== null && list.some(p => p.id ===
                    // prev) ? prev : (first?.id ?? null)`.
                    let keep = state
                        .selected_project_id
                        .as_deref()
                        .map(|id| result.projects.iter().any(|p| p.id == id))
                        .unwrap_or(false);
                    if !keep {
                        state.selected_project_id = result
                            .projects
                            .first()
                            .map(|p| p.id.clone());
                    }
                    state.projects = Some(result);
                    state.projects_error = None;
                }
                None => {
                    state.projects = None;
                    state.projects_error = Some(Self::scripts_bad_output_text("list"));
                }
            }
        } else {
            state.projects = None;
            state.projects_error = Some(Self::scripts_frame_error_text(frame));
        }
    }

    /// `scripts results` result — `setRuns(result.runs)` parity; a
    /// failed or unparseable response clears the runs.
    fn scripts_runs_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(state) = self.scripts_ui.get_mut(machine) else {
            return;
        };
        state.runs_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(script_results_from_doc)
            {
                Some(result) => {
                    state.runs = Some(result.runs);
                    state.runs_error = None;
                }
                None => {
                    state.runs = None;
                    state.runs_error = Some(Self::scripts_bad_output_text("results"));
                }
            }
        } else {
            state.runs = None;
            state.runs_error = Some(Self::scripts_frame_error_text(frame));
        }
    }

    /// `scripts list` result — applies only while the issued effect
    /// signature is still current (the TS `cancelled` cleanup
    /// parity); a dropped response leaves the newer fetch's slots
    /// untouched.
    fn scripts_scripts_result(
        &mut self,
        machine: &str,
        sig: &ScriptsEffectSig,
        frame: &RpcResultFrame,
    ) {
        let Some(state) = self.scripts_ui.get_mut(machine) else {
            return;
        };
        if state.scripts_sig.as_ref() != Some(sig) {
            return;
        }
        state.scripts_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(project_scripts_list_from_doc)
            {
                Some(result) => {
                    state.scripts = Some(result);
                    state.scripts_error = None;
                }
                None => {
                    state.scripts = None;
                    state.scripts_error =
                        Some(Self::scripts_bad_output_text("scripts list"));
                }
            }
        } else {
            state.scripts = None;
            state.scripts_error = Some(Self::scripts_frame_error_text(frame));
        }
    }

    /// `scripts logs` result — applies only while `run_id` is still
    /// the selected run's id (the TS `cancelled` cleanup parity).
    fn scripts_logs_result(
        &mut self,
        machine: &str,
        run_id: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(state) = self.scripts_ui.get_mut(machine) else {
            return;
        };
        if Self::scripts_detail_run_id(state).as_deref() != Some(run_id) {
            return;
        }
        state.logs_loading = false;
        if frame.ok {
            match frame
                .result
                .as_ref()
                .and_then(script_logs_from_doc)
            {
                Some(result) => {
                    state.logs = Some(result);
                    state.logs_error = None;
                }
                None => {
                    state.logs = None;
                    state.logs_error =
                        Some(Self::scripts_bad_output_text("logs"));
                }
            }
        } else {
            state.logs = None;
            state.logs_error = Some(Self::scripts_frame_error_text(frame));
        }
    }

    /// `STOP_ACTION_LABELS` — the stop-outcome summary labels.
    fn scripts_stop_action_label(action: &str) -> &str {
        match action {
            "stopped" => "stopped",
            "already_finished" => "already finished",
            "pane_gone" => "pane already gone",
            "stale_pane" => "stale pane — not owned, untouched",
            "stop_unconfirmed" => "stop unconfirmed",
            _ => action,
        }
    }

    /// Mutation result — the `runScript`/`stopRun` port. Success
    /// pushes the info notice and refreshes runs (`run` additionally
    /// bumps `refreshKey` for the scripts-list effect); failure
    /// pushes the classified error notice (`repo_ambiguous` appends
    /// the contract `fields.repos` candidates, falling back to the
    /// project's registered roots — issue #257) and clears busy
    /// without refreshing.
    fn scripts_mutation_result(
        &mut self,
        machine: &str,
        op: ScriptsMutationOp,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        /// What the parsed doc carries — the started run record or
        /// the stop outcomes.
        enum Parsed {
            Run(Box<ScriptRun>),
            Stop(Vec<crate::project_scripts::ScriptRunOutcome>),
        }

        let parsed: Option<Parsed> = if !frame.ok {
            None
        } else {
            let doc = frame.result.clone().unwrap_or(Value::Null);
            match &op {
                ScriptsMutationOp::Run { .. } => script_run_result_from_doc(&doc)
                    .and_then(|d| d.run)
                    .map(|r| Parsed::Run(Box::new(r))),
                ScriptsMutationOp::Stop { .. } => {
                    script_stop_from_doc(&doc).map(|d| Parsed::Stop(d.outcomes))
                }
            }
        };

        let Some(state) = self.scripts_ui.get_mut(machine) else {
            return;
        };

        match parsed {
            Some(Parsed::Run(started)) => {
                // `runScript` success — `Started "{name}"` notice
                // with the returned `result` verbatim, refreshKey++
                // (scripts-list effect) + loadRuns.
                let ScriptsMutationOp::Run { name, .. } = &op else {
                    return;
                };
                let shown = started
                    .script
                    .as_ref()
                    .and_then(|s| s.name.clone())
                    .unwrap_or_else(|| name.clone());
                self.scripts_notices.push((
                    "info",
                    format!("Started \"{shown}\""),
                    Some(started.result.clone()),
                ));
                state.busy_name = None;
                state.refresh_key += 1;
                self.scripts_load_runs(bridge, machine);
            }
            Some(Parsed::Stop(outcomes)) => {
                // `stopRun` success — `Stop requested` notice with
                // the per-outcome summary, then loadRuns (no
                // refreshKey bump in the TS).
                let summary = outcomes
                    .iter()
                    .map(|o| {
                        format!(
                            "{}: {}",
                            o.run.run_id,
                            Self::scripts_stop_action_label(&o.action)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                self.scripts_notices.push((
                    "info",
                    "Stop requested".to_string(),
                    if summary.is_empty() {
                        None
                    } else {
                        Some(summary)
                    },
                ));
                state.stop_busy = false;
                self.scripts_load_runs(bridge, machine);
            }
            None => {
                // Failure — classified error notice, busy cleared,
                // no refresh (`runScript`/`stopRun` catch parity).
                let title = match &op {
                    ScriptsMutationOp::Run { .. } => "Could not run script",
                    ScriptsMutationOp::Stop { .. } => "Could not stop script run",
                }
                .to_string();
                let body = if frame.ok {
                    Some(match &op {
                        ScriptsMutationOp::Run { .. } => {
                            Self::scripts_bad_output_text("scripts run")
                        }
                        ScriptsMutationOp::Stop { .. } => {
                            Self::scripts_bad_output_text("scripts stop")
                        }
                    })
                } else {
                    let (code, detail) = rpc_error_parts(frame);
                    let fields = frame
                        .error
                        .as_ref()
                        .and_then(|e| e.get("fields"))
                        .filter(|f| f.is_object());
                    let classified =
                        classify_project_scripts_error(&code, &detail, fields);
                    let mut text = scripts_error_text(&classified);
                    if let crate::project_scripts::ProjectsError::Plugin {
                        code, ..
                    } = &classified
                    {
                        if code == "repo_ambiguous" {
                            // Issue #257 — contract `fields.repos`
                            // first, registered roots as the
                            // pre-fields fallback.
                            let candidates = repo_ambiguous_repo_roots(fields)
                                .or_else(|| {
                                    Self::scripts_selected_project(state).map(|p| {
                                        p.repos
                                            .iter()
                                            .map(|r| r.root.clone())
                                            .collect::<Vec<_>>()
                                    })
                                })
                                .unwrap_or_default();
                            if !candidates.is_empty() {
                                text.push_str(&format!(
                                    " — candidates: {}",
                                    candidates.join(", ")
                                ));
                            }
                        }
                    }
                    Some(text)
                };
                self.scripts_notices.push(("error", title, body));
                match &op {
                    ScriptsMutationOp::Run { .. } => state.busy_name = None,
                    ScriptsMutationOp::Stop { .. } => state.stop_busy = false,
                }
            }
        }
    }

    /// Serialize one picker `ProjectSummary` — the fixture's
    /// snake_case shape (`remote` optional → `null`).
    fn scripts_project_json(p: &ProjectSummary) -> Value {
        json!({
            "id": p.id.as_str(),
            "title": p.title.as_str(),
            "repos": p
                .repos
                .iter()
                .map(|r| {
                    json!({
                        "root": r.root.as_str(),
                        "remote": r.remote.as_deref(),
                    })
                })
                .collect::<Vec<_>>(),
            "pinned": p.pinned,
            "archived": p.archived,
        })
    }

    fn scripts_projects_json(list: &ProjectsListResult) -> Value {
        json!({
            "projects": list
                .projects
                .iter()
                .map(Self::scripts_project_json)
                .collect::<Vec<_>>(),
            "generated_at": list.generated_at.as_deref(),
        })
    }

    /// Serialize one resolved `ProjectScript` — the fixture's
    /// camelCase TS shape (`runOnWorktreeCreate`, `asyncRun`, …).
    fn scripts_script_json(s: &ProjectScript) -> Value {
        json!({
            "id": s.id.as_str(),
            "name": s.name.as_str(),
            "command": s.command.as_str(),
            "icon": s.icon.as_deref(),
            "runOnWorktreeCreate": s.run_on_worktree_create,
            "runOnSettle": s.run_on_settle,
            "stopOnSettle": s.stop_on_settle,
            "asyncRun": s.async_run,
            "previewUrl": s.preview_url.as_deref(),
            "autoOpenPreview": s.auto_open_preview,
            "source": s.source.as_str(),
        })
    }

    fn scripts_list_json(result: &ProjectScriptsListResult) -> Value {
        json!({
            "project_id": result.project_id.as_deref(),
            "repo_root": result.repo_root.as_deref(),
            "scripts": result
                .scripts
                .iter()
                .map(Self::scripts_script_json)
                .collect::<Vec<_>>(),
            "generated_at": result.generated_at.as_deref(),
        })
    }

    /// Serialize one `ScriptRun` — the fixture's snake_case domain
    /// shape (schema v2 + #67 shell fields).
    fn scripts_run_json(r: &ScriptRun) -> Value {
        json!({
            "run_id": r.run_id.as_str(),
            "project_id": r.project_id.as_deref(),
            "script": r.script.as_ref().map(|s| json!({
                "id": s.id.as_deref(),
                "name": s.name.as_deref(),
                "command": s.command.as_deref(),
                "source": s.source.as_deref(),
            })),
            "repo": r.repo.as_ref().map(|s| json!({
                "root": s.root.as_deref(),
                "remote": s.remote.as_deref(),
            })),
            "pane_id": r.pane_id.as_deref(),
            "workspace_id": r.workspace_id.as_deref(),
            "tab_id": r.tab_id.as_deref(),
            "cwd": r.cwd.as_deref(),
            "command_line": r.command_line.as_deref(),
            "script_path": r.script_path.as_deref(),
            "started_at": r.started_at.as_deref(),
            "finished_at": r.finished_at.as_deref(),
            "exit_code": r.exit_code,
            "result": r.result.as_str(),
            "host": r.host.as_deref(),
            "session_key": r.session_key.as_deref(),
            "stop_requested_at": r.stop_requested_at.as_deref(),
            "shell_family": r.shell_family.as_deref(),
            "shell_source": r.shell_source.as_deref(),
            "log_path": r.log_path.as_deref(),
            "error": r.error.as_deref(),
        })
    }

    fn scripts_logs_json(result: &ScriptLogsResult) -> Value {
        json!({
            "run_id": result.run_id.as_str(),
            "run": result.run.as_ref().map(Self::scripts_run_json),
            "log_path": result.log_path.as_deref(),
            "log": result.log.as_deref(),
            "generated_at": result.generated_at.as_deref(),
        })
    }

    /// The `scripts` surface props — the `ProjectScriptsSurface`
    /// prop envelope the fixture consumes. `cap` stays absent while
    /// probing (the fixture's tri-state), `null` on boundary
    /// failure, object when ready; `selectedProjectId` is always
    /// present (`null` = none selected, matching the TS container).
    pub fn scripts_props(&self, machine: &str) -> Value {
        let Some(state) = self.scripts_ui.get(machine) else {
            return json!({ "machine": machine });
        };
        let mut props = json!({
            "machine": machine,
            "selectedProjectId": state.selected_project_id.as_deref(),
            "repoRoot": state.repo_root.as_deref(),
            "shell": state.shell.as_str(),
            "stopBusy": state.stop_busy,
            "selectedRunId": state.selected_run_id.as_deref(),
            "projects": {
                "result": state.projects.as_ref().map(Self::scripts_projects_json),
                "loading": state.projects_loading,
                "error": state.projects_error.as_deref(),
            },
            "scripts": {
                "result": state.scripts.as_ref().map(Self::scripts_list_json),
                "loading": state.scripts_loading,
                "error": state.scripts_error.as_deref(),
                "busyName": state.busy_name.as_deref(),
            },
            "runs": {
                "runs": state.runs.as_ref().map(|runs| {
                    runs.iter()
                        .map(Self::scripts_run_json)
                        .collect::<Vec<_>>()
                }),
                "loading": state.runs_loading,
                "error": state.runs_error.as_deref(),
            },
            "runLogs": {
                "result": state.logs.as_ref().map(Self::scripts_logs_json),
                "loading": state.logs_loading,
                "error": state.logs_error.as_deref(),
            },
        });
        match &state.cap {
            ProjectsCap::Probing => {}
            ProjectsCap::Unavailable => props["cap"] = Value::Null,
            ProjectsCap::Ready(cap) => {
                let mut commands: Vec<&str> =
                    cap.commands.iter().map(String::as_str).collect();
                let mut mutations: Vec<&str> = cap
                    .mutation_commands
                    .iter()
                    .map(String::as_str)
                    .collect();
                commands.sort_unstable();
                mutations.sort_unstable();
                props["cap"] = json!({
                    "contractOk": cap.contract_ok,
                    "contract": cap.contract.as_str(),
                    "commands": commands,
                    "mutationCommands": mutations,
                    "readOnly": cap.read_only,
                });
            }
        }
        props
    }

    /* ----------------- context card slices (#390/#567) ----------------- */

    /// `useGitStatus` TTL — the hook's default `ttlMs` (15 s).
    const CARD_GIT_STATUS_TTL_MS: u64 = 15_000;
    /// `SLICE_CACHE_TTL` — `dataMs`/`errorMs` from `sliceCache.ts`.
    const CARD_SLICE_DATA_TTL_MS: u64 = 30_000;
    const CARD_SLICE_ERROR_TTL_MS: u64 = 10_000;
    /// `CHECKPOINT_PREVIEW_COUNT` — the card's `list --limit`.
    const CARD_CHECKPOINT_PREVIEW_COUNT: i64 = 5;

    /// `useContextCardData` ensure — drives the card's plugin slices
    /// while its Version Control / Project scripts / Checkpoints
    /// sections are visible. `vis` carries the three item-toggle
    /// flags; git status stays enabled while any of them is on
    /// because it is the repo-root source for the scripts and
    /// checkpoints slices (canonical `useContextCardData` gating).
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

    /// `busyScript` — a `scripts run` is in flight for this script.
    pub fn card_script_busy(&self, machine: &str, project_id: &str, name: &str) -> bool {
        self.card_script_busy
            .contains(&format!("{machine}\n{project_id}\n{name}"))
    }

    /// `runScript` — confirm-free `scripts run` mutation; the outcome
    /// lands as a `pushNotice` (`Started "…"` / `Could not run "…"`).
    pub fn card_script_run(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        project_id: &str,
        name: &str,
        repo: Option<String>,
    ) {
        let busy_key = format!("{machine}\n{project_id}\n{name}");
        if !self.card_script_busy.insert(busy_key) {
            return;
        }
        let id = self.call_id("card-script-run");
        self.pending.insert(
            id.clone(),
            PendingCall::CardScriptRun {
                machine: machine.to_string(),
                project_id: project_id.to_string(),
                name: name.to_string(),
                repo: repo.clone(),
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (PROJECTS_PLUGIN_ID).to_string(),
                    command: ("scripts").to_string(),
                    args: project_scripts_run_args(project_id, name, repo.as_deref(), None),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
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

    /// `runScript` settle — `Started "…"` on a parsed run document,
    /// `Could not run "…"` + the error text otherwise; `busyScript`
    /// clears either way (`finally`).
    fn card_script_run_result(
        &mut self,
        machine: &str,
        project_id: &str,
        name: &str,
        _repo: Option<&str>,
        frame: &RpcResultFrame,
    ) {
        self.card_script_busy
            .remove(&format!("{machine}\n{project_id}\n{name}"));
        let ok = frame.ok
            && frame
                .result
                .as_ref()
                .and_then(script_run_result_from_doc)
                .is_some();
        if ok {
            self.card_notices
                .push(("info", format!("Started \"{name}\""), None));
        } else {
            let detail = if frame.ok {
                "projects plugin returned an unrecognized scripts run document".to_string()
            } else {
                rpc_error_parts(frame).1
            };
            self.card_notices.push((
                "error",
                format!("Could not run \"{name}\""),
                Some(detail),
            ));
        }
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

/// `McpCapability` → the fixture's camelCase `CapabilityProps`.
fn mcp_capability_json(cap: &crate::mcp::McpCapability) -> Value {
    json!({
        "contract": cap.contract,
        "contractStatus": cap.contract_status,
        "version": cap.version,
        "plugin": cap.plugin,
        "socket": cap.socket,
        "sessionResolution": cap.session_resolution.as_ref().map(|r| json!({
            "resolvedVia": r.resolved_via,
            "sessionName": r.session_name,
            "rule": r.rule,
        })),
        "session": cap.session.as_ref().map(|s| json!({
            "reachable": s.reachable,
            "sessionName": s.session_name,
            "error": s.error,
        })),
        "accessLevels": cap.access_levels.as_ref().map(|a| json!({
            "levels": a.levels,
            "defaultLevel": a.default_level,
            "semantics": a.semantics,
            "t3Mapping": a.t3_mapping.iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect::<Map<String, Value>>(),
        })),
        "negotiatedAccessLevel": cap.negotiated_access_level,
        "tools": cap.tools.iter().map(|t| json!({
            "name": t.name,
            "access": t.access,
            "readOnly": t.read_only,
            "status": t.status,
            "backsOnto": t.backs_onto,
        })).collect::<Vec<_>>(),
        "plugins": cap.plugins.iter().map(|p| json!({
            "plugin": p.plugin,
            "contract": p.contract,
            "available": p.available,
            "resolvedVia": p.resolved_via,
            "error": p.error,
        })).collect::<Vec<_>>(),
        "errorCodes": cap.error_codes,
        "upstreamGaps": cap.upstream_gaps,
        "surfaces": cap.surfaces.iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect::<Map<String, Value>>(),
        "remote": cap.remote.as_ref().map(|r| json!({
            "status": r.status,
            "tracking": r.tracking,
            "note": r.note,
        })),
        "stateNote": cap.state_note,
    })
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
fn probe_frame_error(frame: &RpcResultFrame) -> Option<String> {
    if !frame.ok {
        let (code, detail) = rpc_error_parts(frame);
        let (reason, detail) = classify_machines_error(&code, &detail);
        return Some(error_text(reason, &detail));
    }
    let doc = frame.result.clone().unwrap_or(Value::Null);
    if machines_probe_from_doc(&doc).is_none() {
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

fn usage_error_info_json(e: &UsageErrorInfo) -> Value {
    json!({ "summary": e.summary, "detail": e.detail })
}

fn usage_cache_info_json(c: &UsageCacheInfo) -> Value {
    json!({ "hit": c.hit, "age_seconds": c.age_seconds })
}

fn usage_quota_window_json(w: &UsageQuotaWindow) -> Value {
    json!({
        "id": w.id,
        "label": w.label,
        "kind": w.kind,
        "used_percent": w.used_percent,
        "resets_at": w.resets_at,
        "window_duration_mins": w.window_duration_mins,
    })
}

fn usage_quota_windows_json(windows: &[UsageQuotaWindow]) -> Value {
    Value::Array(windows.iter().map(usage_quota_window_json).collect())
}

fn usage_quota_provider_json(p: &UsageQuotaProvider) -> Value {
    json!({
        "provider": p.provider,
        "status": p.status,
        "detail": p.detail,
        "plan": p.plan,
        "windows": usage_quota_windows_json(&p.windows),
        "checked_at": p.checked_at,
        "stale": p.stale,
        "stale_reason": p.stale_reason,
        "reset_credits_available": p.reset_credits_available,
        "cache": p.cache.as_ref().map(usage_cache_info_json),
    })
}

fn usage_quota_account_json(a: &UsageQuotaAccount) -> Value {
    json!({
        "account": a.account,
        "provider": a.provider,
        "status": a.status,
        "detail": a.detail,
        "plan": a.plan,
        "windows": usage_quota_windows_json(&a.windows),
    })
}

fn usage_quota_hub_json(h: &UsageQuotaHub) -> Value {
    json!({
        "id": h.id,
        "status": h.status,
        "detail": h.detail,
        "stale": h.stale,
        "stale_reason": h.stale_reason,
        "endpoint": h.endpoint,
        "accounts": h.accounts.iter().map(usage_quota_account_json).collect::<Vec<_>>(),
    })
}

fn usage_quota_report_json(q: &UsageQuotaReport) -> Value {
    json!({
        "cache_ttl_seconds": q.cache_ttl_seconds,
        "providers": q.providers.iter().map(usage_quota_provider_json).collect::<Vec<_>>(),
        "hubs": q.hubs.iter().map(usage_quota_hub_json).collect::<Vec<_>>(),
    })
}

fn usage_totals_json(t: &UsageTotals) -> Value {
    json!({
        "events": t.events,
        "input_tokens": t.input_tokens,
        "output_tokens": t.output_tokens,
        "cache_read_input_tokens": t.cache_read_input_tokens,
        "cache_creation_input_tokens": t.cache_creation_input_tokens,
        "thinking_tokens": t.thinking_tokens,
        "total_tokens": t.total_tokens,
        "provider_reported_cost_usd": t.provider_reported_cost_usd,
        "provider_reported_cost_events": t.provider_reported_cost_events,
    })
}

fn usage_breakdown_entry_json(e: &UsageBreakdownEntry) -> Value {
    json!({
        "key": e.key,
        "events": e.events,
        "input_tokens": e.input_tokens,
        "output_tokens": e.output_tokens,
        "cache_read_input_tokens": e.cache_read_input_tokens,
        "cache_creation_input_tokens": e.cache_creation_input_tokens,
        "total_tokens": e.total_tokens,
        "thinking_tokens": e.thinking_tokens,
        "provider_reported_cost_usd": e.provider_reported_cost_usd,
    })
}

fn usage_breakdowns_entries_json(entries: &[UsageBreakdownEntry]) -> Value {
    Value::Array(entries.iter().map(usage_breakdown_entry_json).collect())
}

fn usage_breakdowns_json(b: &UsageBreakdowns) -> Value {
    json!({
        "by_provider": usage_breakdowns_entries_json(&b.by_provider),
        "by_model": usage_breakdowns_entries_json(&b.by_model),
        "by_host": usage_breakdowns_entries_json(&b.by_host),
        "by_project": usage_breakdowns_entries_json(&b.by_project),
        "by_session": usage_breakdowns_entries_json(&b.by_session),
        "by_pane": usage_breakdowns_entries_json(&b.by_pane),
    })
}

fn usage_coverage_json(c: &UsageCoverage) -> Value {
    json!({
        "sessions_total": c.sessions_total,
        "sessions_ok": c.sessions_ok,
        "sessions_with_issues": c.sessions_with_issues,
        "sessions_stale": c.sessions_stale,
        "sessions_events_missing": c.sessions_events_missing,
    })
}

fn usage_source_json(s: &UsageSource) -> Value {
    json!({ "complete": s.complete })
}

fn usage_report_json(r: &UsageReport) -> Value {
    json!({
        "totals": usage_totals_json(&r.totals),
        "cache_tokens": {
            "providers": r.cache_tokens.iter().map(|p: &UsageCacheTokenProvider| json!({
                "provider": p.provider,
                "status": p.status,
                "events": p.events,
                "cache_read_input_tokens": p.cache_read_input_tokens,
                "cache_creation_input_tokens": p.cache_creation_input_tokens,
                "detail": p.detail,
            })).collect::<Vec<_>>(),
        },
        "breakdowns": usage_breakdowns_json(&r.breakdowns),
        "coverage": usage_coverage_json(&r.coverage),
        "source": r.source.as_ref().map(usage_source_json),
        "warnings": r.warnings,
        "hint": r.hint,
    })
}

fn usage_cost_block_json(c: &UsageCostBlock) -> Value {
    json!({
        "disclaimer": c.disclaimer,
        "estimated_cost_usd": c.estimated_cost_usd,
        "estimate_complete": c.estimate_complete,
        "priced_models": c.priced_models,
        "unpriced_models": c.unpriced_models.iter().map(|u: &UsageUnpricedModel| json!({
            "key": u.key,
        })).collect::<Vec<_>>(),
        "provider_reported_cost_usd": c.provider_reported_cost_usd,
        "pricing": c.pricing.as_ref().map(|p: &UsagePricingInfo| json!({
            "status": p.status,
            "known_models": p.known_models,
            "user_overrides": p.user_overrides,
        })),
        "by_model": c.by_model.iter().map(|m: &UsageCostModelRow| {
            let mut row = usage_breakdown_entry_json(&m.entry);
            row["estimated_cost_usd"] = json!(m.estimated_cost_usd);
            row["cost_source"] = json!(m.cost_source);
            row
        }).collect::<Vec<_>>(),
    })
}

fn usage_cost_report_json(c: &UsageCostReport) -> Value {
    // `CostReportProps` flattens `ReportProps` — merge the report
    // fields with the `cost` key at the top level.
    let mut report = usage_report_json(&c.report);
    if let Value::Object(map) = &mut report {
        map.insert("cost".to_string(), c.cost.as_ref().map(usage_cost_block_json).unwrap_or(Value::Null));
    }
    report
}

fn usage_divergence_quota_json(q: &UsageDivergenceQuota) -> Value {
    json!({
        "status": q.status,
        "plan": q.plan,
        "stale": q.stale,
        "windows": usage_quota_windows_json(&q.windows),
    })
}

fn usage_divergence_comparison_json(c: &UsageDivergenceComparison) -> Value {
    json!({
        "provider": c.provider,
        "verdict": c.verdict,
        "detail": c.detail,
        "quota": c.quota.as_ref().map(usage_divergence_quota_json),
        "measured": c.measured.as_ref().map(|m: &UsageDivergenceMeasured| json!({
            "events": m.events,
            "total_tokens": m.total_tokens,
        })),
        "window_alignment": c.window_alignment,
    })
}

fn usage_divergence_report_json(d: &UsageDivergenceReport) -> Value {
    json!({
        "comparisons": d.comparisons.iter().map(usage_divergence_comparison_json).collect::<Vec<_>>(),
        "notes": d.notes,
        "hint": d.hint,
    })
}

fn usage_capability_json(c: &UsageCapability) -> Value {
    json!({
        "contract": c.contract,
        "version": c.version,
        "sources": c.sources.iter().map(|s| json!({
            "id": s.id,
            "status": s.status,
            "detail": s.detail,
        })).collect::<Vec<_>>(),
    })
}

/* ------------------ automations props serializers (#362) ---------------- */
//
// Field names mirror `components/automations_surface.rs`
// `FixtureProps`/`TaskProps`/`RunProps` verbatim — snake_case
// throughout (`FixtureProps` itself is `rename_all = "camelCase"`,
// handled at the `automations_props` top level).

fn automations_schedule_json(s: &crate::automations::AutomationsSchedule) -> Value {
    json!({
        "type": s.kind,
        "every_ms": s.every_ms,
        "time_of_day": s.time_of_day,
        "weekdays": s.weekdays.as_ref().map(|d| {
            d.iter().map(|w| json!(w.round() as u64)).collect::<Vec<_>>()
        }),
        "time_zone": s.time_zone,
        "run_at": s.run_at,
        "on": s.on,
        "filter": s.filter.as_ref().map(|f| {
            f.iter()
                .map(|(k, v)| (k.clone(), json!(v)))
                .collect::<serde_json::Map<_, _>>()
        }),
    })
}

fn automations_destination_json(d: &crate::automations::AutomationsDestination) -> Value {
    json!({
        "kind": d.kind,
        "pane_id": d.pane_id,
        "agent": d.agent,
        "surface": d.surface,
    })
}

fn automations_task_json(t: &AutomationsTask) -> Value {
    json!({
        "task_id": t.task_id,
        "name": t.name,
        "schedule": automations_schedule_json(&t.schedule),
        "enabled": t.enabled,
        "destination": automations_destination_json(&t.destination),
        "next_run_at": t.next_run_at,
        "run_count": t.run_count as u64,
        "missed_total": t.missed_total as u64,
        "missed_truncated": t.missed_truncated,
        "driver": {
            "state": t.driver_state,
            "detail": t.driver_detail,
        },
    })
}

fn automations_run_json(r: &AutomationsRun) -> Value {
    json!({
        "trigger": r.trigger,
        "scheduled_for": r.scheduled_for,
        "status": r.status,
        "derived": r.derived,
        "created_at": r.created_at,
        "finished_at": r.finished_at,
        "result_summary": r.result_summary,
        "agent_status": r.agent_status,
        "error_code": r.error_code,
        "error_message": r.error_message,
    })
}

/* --------------------- conversations serializers ---------------------- */

/// `SessionProps` — snake_case keys the fixture deserializes.
fn conversations_session_json(s: &ConversationsSession) -> Value {
    json!({
        "key": s.key,
        "provider": s.provider,
        "session_id": s.session_id,
        "cwd": s.cwd,
        "status": s.status,
        "error": s.error,
        "stale": s.stale,
        "stale_reason": s.stale_reason,
        "event_count": s.event_count.map(|n| n as u64),
        "last_event_at": s.last_event_at,
        "transcript_present": s.transcript_present,
        "identity": s.identity.as_ref().map(|i| json!({ "pane_id": i.pane_id })),
        "live": s.live.as_ref().map(|l| json!({ "pane_id": l.pane_id })),
    })
}

/// `EventProps` — `type` is the wire name for `event_type`.
fn conversations_event_json(e: &ConversationsEvent) -> Value {
    json!({
        "event_id": e.event_id,
        "type": e.event_type,
        "timestamp": e.timestamp,
        "turn_index": e.turn_index.map(|n| n as i64),
        "model": e.model,
        "text": e.text,
        "text_truncated": e.text_truncated,
        "tool_use_id": e.tool_use_id,
        "tool_name": e.tool_name,
        "is_error": e.is_error,
        "subtype": e.subtype,
        "sidechain": e.sidechain,
    })
}

/// `HistoryViewProps` derivation — `pages`/`error`/`loading_more`
/// collapse to the tagged `loading|failed|ready` view; `load_error`
/// only surfaces on a ready slot (first-page failure is `failed`).
fn conversations_history_view_json(
    session: &ConversationsSession,
    history: Option<&SessionHistory>,
) -> Value {
    let Some(h) = history else {
        return json!({ "status": "loading" });
    };
    if h.pages.is_empty() {
        return match &h.error {
            Some(error) => json!({ "status": "failed", "error": error }),
            None => json!({ "status": "loading" }),
        };
    }
    let last = h.pages.last().unwrap();
    let events: Vec<Value> = h
        .pages
        .iter()
        .flat_map(|p| p.events.iter().map(conversations_event_json))
        .collect();
    json!({
        "status": "ready",
        "events": events,
        "eventsPresent": last.events_present.or(session.events_present),
        "hasMore": last.has_more,
        "nextCursor": last.next_cursor,
        "loadingMore": h.loading_more,
        "malformedLines": last.malformed_lines as u64,
        "duplicatesSkipped": last.duplicates_skipped as u64,
        "loadError": h.error,
    })
}

/// `ShowPageProps` — `ref`/`selector_note` keep their wire names;
/// `sessions` is opaque to the fixture (only `.length` renders).
fn conversations_show_page_json(page: &ConversationsShowPage) -> Value {
    json!({
        "ref": page.reference,
        "resolvedKind": page.resolved_kind,
        "selector_note": page.selector_note,
        "results": page.results.iter().map(|m| json!({
            "session_key": m.session_key,
            "matched_fields": m.matched_fields,
            "event": m.event.as_ref().map(conversations_event_json),
        })).collect::<Vec<_>>(),
        "matched": page.matched.map(|n| n as u64),
        "truncated": page.truncated,
        "sessions": page.sessions.iter().map(conversations_session_json).collect::<Vec<_>>(),
    })
}

/// `ShowViewProps` — the tagged `loading|failed|ready` slot.
fn conversations_show_view_json(slot: &ConversationsShowState) -> Value {
    match slot {
        ConversationsShowState::Loading => json!({ "status": "loading" }),
        ConversationsShowState::Error(error) => {
            json!({ "status": "failed", "error": error })
        }
        ConversationsShowState::Ready(page) => {
            json!({ "status": "ready", "page": conversations_show_page_json(page) })
        }
    }
}

/// `SearchResultProps` — snake_case keys; `type` for `event_type`.
fn conversations_search_result_json(r: &ConversationsSearchResult) -> Value {
    json!({
        "session_key": r.session_key,
        "event_id": r.event_id,
        "type": r.event_type,
        "timestamp": r.timestamp,
        "matched_fields": r.matched_fields,
        "event": r.event.as_ref().map(conversations_event_json),
    })
}

/// `SearchProps` — `pages` flatten into `results`; paging/restart
/// meta come from the LAST page like the TS `searchView` fold.
fn conversations_search_props_json(search: &crate::conversations::ConversationsSearchState) -> Value {
    let last = search.pages.last();
    let results: Vec<Value> = search
        .pages
        .iter()
        .flat_map(|p| p.results.iter().map(conversations_search_result_json))
        .collect();
    json!({
        "query": search.query,
        "loading": search.loading,
        "loadingMore": search.loading_more,
        "error": search.error,
        "searched": search.searched,
        "results": results,
        "hasMore": last.map(|p| p.has_more).unwrap_or(false),
        "nextCursor": last.and_then(|p| p.next_cursor.clone()),
        "restartedSessions": last.map(|p| p.restarted_sessions.clone()).unwrap_or_default(),
    })
}

/* --------------------- secrets helpers + serializers ------------------ */

/// `(code, detail, kind, hint)` from an rpc_result error payload —
/// `kind`/`hint` ride `error.fields` like the TS `ApiError.fields`
/// extras (`secretsErrorKind`/`secretsErrorHint`).
fn secrets_error_parts(frame: &RpcResultFrame) -> (String, String, Option<String>, Option<String>) {
    let code = frame.error_code().unwrap_or("plugin_error").to_string();
    let detail = frame.error_message().unwrap_or(code.as_str()).to_string();
    let fields = frame.error.as_ref().and_then(|e| e.get("fields"));
    let pick = |key: &str| {
        fields
            .and_then(|f| f.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    (code, detail, pick("kind"), pick("hint"))
}

/// The component's `errorText(error)` — classified reason + detail +
/// `[kind]` + `(hint)` verbatim (`secrets.rs::error_text`).
fn secrets_frame_error_text(frame: &RpcResultFrame) -> String {
    let (code, detail, kind, hint) = secrets_error_parts(frame);
    secrets_error_text(&classify_secrets_error(
        &code,
        &detail,
        kind.as_deref(),
        hint.as_deref(),
    ))
}

/// `badOutput(what)` rendered through the same `errorText` — a
/// `plugin_bad_output`-coded `SecretsError` so the surface text is
/// `error — secrets plugin returned an unrecognized {what} document`.
fn secrets_bad_output_text(what: &str) -> String {
    secrets_error_text(&SecretsError {
        reason: SecretsUnavailableReason::Error,
        detail: format!("secrets plugin returned an unrecognized {what} document"),
        kind: None,
        hint: None,
    })
}

/// `SecretsCapability` → the fixture's `CapProps` (camelCase; sets
/// serialize sorted for determinism).
fn secrets_capability_json(cap: &SecretsCapability) -> Value {
    let provider = cap.provider.as_ref().map(|p| {
        json!({
            "name": p.name,
            "domain": p.domain,
            "cli": p.cli.as_ref().map(|c| json!({
                "bin": c.bin,
                "available": c.available,
                "version": c.version,
                "detail": c.detail,
            })),
            "projectIdConfigured": p.project_id_configured,
            "reachability": p.reachability.as_ref().map(|r| json!({
                "status": r.status,
                "detail": r.detail,
            })),
        })
    });
    let mut commands: Vec<String> = cap.commands.iter().cloned().collect();
    commands.sort();
    let mut mutation_commands: Vec<String> = cap.mutation_commands.iter().cloned().collect();
    mutation_commands.sort();
    json!({
        "contract": cap.contract,
        "version": cap.version,
        "plugin": cap.plugin,
        "provider": provider,
        "bindings": cap.bindings.iter().map(|b| json!({
            "name": b.name,
            "env": b.env,
            "ref": b.refr,
            "projectId": b.project_id,
        })).collect::<Vec<_>>(),
        "invalidBindings": cap.invalid_bindings.iter().map(|b| json!({
            "name": b.name,
            "error": b.error,
        })).collect::<Vec<_>>(),
        "configWarnings": cap.config_warnings,
        "commands": commands,
        "mutationCommands": mutation_commands,
        "generatedAt": cap.generated_at,
    })
}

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
    fn probe_frame_error_ok_doc_is_none() {
        assert_eq!(probe_frame_error(&frame(true, probe_doc())), None);
    }

    #[test]
    fn probe_frame_error_bad_doc_is_bad_output() {
        // `ok` + unrecognized document = TS `badOutput("probe")`.
        let err = probe_frame_error(&frame(true, json!({"command": "list"}))).unwrap();
        assert!(err.contains("unrecognized probe document"), "{err}");
    }

    #[test]
    fn probe_frame_error_failed_frame_classifies() {
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "machine_unavailable", "message": "ssh down"}));
        let err = probe_frame_error(&f).unwrap();
        assert!(
            err.contains("machine_unavailable") || err.contains("ssh down"),
            "{err}"
        );
    }

    /* ---------------------- worktrees surface ---------------------- */

    fn wt_scope_state(host: &mut SurfaceDataHost, scope: &str, key: &str) {
        host.worktrees_ui
            .entry(scope.to_string())
            .or_default()
            .request_key = Some(key.to_string());
    }

    #[test]
    fn worktrees_stale_outcome_key_reads_as_loading() {
        // Canonical `current` gate — an outcome stored under a
        // different request key never surfaces; the surface reads
        // "loading" until the live key resolves.
        let mut host = SurfaceDataHost::new();
        wt_scope_state(&mut host, "m\nw", "k1");
        host.worktrees_ui.get_mut("m\nw").unwrap().outcome = Some((
            "k0".to_string(),
            Ok(WorktreeListResult::default()),
        ));
        let props = host.worktrees_props("m\nw", None);
        assert_eq!(props["loading"], json!(true));
        assert_eq!(props["hasResult"], json!(false));
        assert_eq!(props["hasTarget"], json!(true));
    }

    #[test]
    fn worktrees_list_result_feeds_props() {
        let mut host = SurfaceDataHost::new();
        wt_scope_state(&mut host, "m\nw", "k1");
        host.worktrees_list_result(
            "m\nw",
            "k1",
            &frame(
                true,
                json!({
                    "source": {
                        "repo_name": "hoxay",
                        "source_workspace_id": "ws-src"
                    },
                    "worktrees": [{
                        "path": "/repo/wt-a",
                        "branch": "feat/a",
                        "open_workspace_id": "ws-open",
                        "is_linked_worktree": true
                    }]
                }),
            ),
        );
        let props = host.worktrees_props("m\nw", None);
        assert_eq!(props["loading"], json!(false));
        assert_eq!(props["hasResult"], json!(true));
        assert_eq!(props["repoName"], json!("hoxay"));
        assert_eq!(props["entries"].as_array().unwrap().len(), 1);
        // `createDisabled` — source workspace resolved + result ok.
        assert_eq!(props["createDisabled"], json!(false));
    }

    #[test]
    fn worktrees_confirm_requires_live_request_key() {
        // `confirmRemove.key === requestKey` — a confirm pinned under
        // a stale key must not render (repo switch closes by
        // derivation).
        let mut host = SurfaceDataHost::new();
        wt_scope_state(&mut host, "m\nw", "k2");
        let entry = WorktreeListEntry {
            path: Some("/repo/wt-a".to_string()),
            ..Default::default()
        };
        host.worktrees_ui.get_mut("m\nw").unwrap().confirm =
            Some(("k1".to_string(), entry));
        assert_eq!(host.worktrees_props("m\nw", None)["confirm"], Value::Null);
        host.worktrees_ui.get_mut("m\nw").unwrap().confirm =
            Some(("k2".to_string(), WorktreeListEntry {
                path: Some("/repo/wt-a".to_string()),
                ..Default::default()
            }));
        assert!(host.worktrees_props("m\nw", None)["confirm"].is_object());
    }

    #[test]
    fn worktrees_create_disabled_parity() {
        let mut host = SurfaceDataHost::new();
        // No request key (listParams null) → disabled even with a
        // resolvable workspace.
        let ws = WorkspaceInfo {
            workspace_id: Some("w1".to_string()),
            ..Default::default()
        };
        assert_eq!(
            host.worktrees_props("m\nw", Some(&ws))["createDisabled"],
            json!(true)
        );
        // Request key + error outcome, no result → disabled (the
        // issue-#417 dead-action guard).
        wt_scope_state(&mut host, "m\nw", "k1");
        host.worktrees_ui.get_mut("m\nw").unwrap().outcome = Some((
            "k1".to_string(),
            Err("boom".to_string()),
        ));
        assert_eq!(
            host.worktrees_props("m\nw", Some(&ws))["createDisabled"],
            json!(true)
        );
        // Busy always disables.
        host.worktrees_ui.get_mut("m\nw").unwrap().busy =
            Some("create".to_string());
        host.worktrees_ui.get_mut("m\nw").unwrap().outcome = Some((
            "k1".to_string(),
            Ok(WorktreeListResult {
                source: Some(protocol_codec::WorktreeListSource {
                    source_workspace_id: Some("ws-src".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
        ));
        assert_eq!(
            host.worktrees_props("m\nw", Some(&ws))["createDisabled"],
            json!(true)
        );
    }

    /* --------------------------- mcp surface ------------------------ */

    #[test]
    fn mcp_props_empty_state_is_loading() {
        // TS `EMPTY` — never-resolved machine reads `loading`.
        let host = SurfaceDataHost::new();
        let props = host.mcp_props("m1");
        assert_eq!(props["state"]["status"], json!({ "kind": "loading" }));
        assert_eq!(props["state"]["capability"], Value::Null);
        assert_eq!(props["refreshing"], json!(false));
    }

    #[test]
    fn mcp_capability_result_readies_with_parsed_doc() {
        let mut host = SurfaceDataHost::new();
        host.mcp.begin_refresh("m1", 0);
        host.mcp_capability_result(
            "m1",
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.mcp/v1",
                    "contract_status": "stable",
                    "version": "0.9.0",
                    "commands": ["capability"],
                    "tools": [{
                        "name": "sessions.list",
                        "access": "read-only",
                        "read_only": true,
                        "status": "implemented"
                    }]
                }),
            ),
        );
        let props = host.mcp_props("m1");
        assert_eq!(
            props["state"]["status"],
            json!({ "kind": "ready", "contract": "herdr-plugins.mcp/v1", "version": "0.9.0" })
        );
        let cap = &props["state"]["capability"];
        assert_eq!(cap["contract"], json!("herdr-plugins.mcp/v1"));
        assert_eq!(cap["tools"][0]["name"], json!("sessions.list"));
        assert_eq!(cap["tools"][0]["readOnly"], json!(true));
        // Chain settled — no inflight, no manual refreshing flag.
        assert!(!host.mcp.is_refreshing("m1"));
        assert_eq!(props["refreshing"], json!(false));
    }

    #[test]
    fn mcp_capability_result_foreign_contract_is_incompatible() {
        let mut host = SurfaceDataHost::new();
        host.mcp.begin_refresh("m1", 0);
        host.mcp_capability_result(
            "m1",
            &frame(true, json!({ "contract": "herdr-plugins.other/v9" })),
        );
        let props = host.mcp_props("m1");
        assert_eq!(
            props["state"]["status"]["kind"],
            json!("unavailable")
        );
        assert_eq!(
            props["state"]["status"]["reason"],
            json!("incompatible")
        );
        assert!(!host.mcp.is_refreshing("m1"));
    }

    #[test]
    fn mcp_failed_frame_classifies_and_settles() {
        let mut host = SurfaceDataHost::new();
        host.mcp.begin_refresh("m1", 0);
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "unreachable", "message": "ssh down"}));
        host.mcp_capability_result("m1", &f);
        let props = host.mcp_props("m1");
        assert_eq!(props["state"]["status"]["kind"], json!("unavailable"));
        assert!(!host.mcp.is_refreshing("m1"));
    }

    /* ---------------------------- usage surface --------------------- */

    fn usage_dialog<'a>(host: &'a mut SurfaceDataHost, machine: &str) -> &'a mut UsageDialog {
        host.usage_dialogs
            .entry(machine.to_string())
            .or_insert_with(|| UsageDialog::new(machine))
    }

    fn usage_report_doc() -> Value {
        json!({
            "totals": { "events": 3, "total_tokens": 1200 },
            "coverage": { "sessions_total": 2, "sessions_ok": 2 }
        })
    }

    #[test]
    fn usage_props_empty_state_is_loading() {
        // TS `EMPTY` + `cap ?? null` — never-resolved machine reads
        // loading with null capability and empty filter/section slots.
        let host = SurfaceDataHost::new();
        let props = host.usage_props("m1");
        assert_eq!(props["machine"], json!("m1"));
        assert_eq!(props["state"]["status"], json!({ "kind": "loading" }));
        assert_eq!(props["state"]["quota"], Value::Null);
        assert_eq!(props["state"]["quotaError"], Value::Null);
        assert_eq!(props["capability"], Value::Null);
        assert_eq!(props["refreshing"], json!(false));
        assert_eq!(props["filters"]["provider"], json!(""));
        assert_eq!(props["usage"]["report"], Value::Null);
        assert_eq!(props["usage"]["dimension"], json!("by_provider"));
        assert_eq!(props["cost"]["report"], Value::Null);
        assert_eq!(props["divergence"]["report"], Value::Null);
    }

    #[test]
    fn usage_quota_result_readies_and_feeds_props() {
        let mut host = SurfaceDataHost::new();
        host.usage.begin_refresh("m1", 0);
        host.usage_quota_result(
            "m1",
            "herdr-plugins.usage/v1",
            "1.2.0",
            &frame(
                true,
                json!({
                    "providers": [{
                        "provider": "claude",
                        "status": "ok",
                        "plan": "pro",
                        "windows": [{
                            "id": "five_hour",
                            "label": "5h",
                            "kind": "session",
                            "used_percent": 42.5,
                            "resets_at": "2026-01-03T05:00:00Z"
                        }]
                    }],
                    "hubs": []
                }),
            ),
            0,
        );
        let props = host.usage_props("m1");
        assert_eq!(
            props["state"]["status"],
            json!({ "kind": "ready", "contract": "herdr-plugins.usage/v1", "version": "1.2.0" })
        );
        let provider = &props["state"]["quota"]["providers"][0];
        assert_eq!(provider["provider"], json!("claude"));
        assert_eq!(provider["windows"][0]["used_percent"], json!(42.5));
        assert!(!host.usage.is_refreshing("m1"));
    }

    #[test]
    fn usage_quota_failure_keeps_ready_and_last_quota() {
        // Canonical: a quota failure keeps the machine `ready` with
        // `quotaError` set and the last good quota row.
        let mut host = SurfaceDataHost::new();
        host.usage_quota_result(
            "m1",
            "c",
            "v",
            &frame(true, json!({ "providers": [], "hubs": [] })),
            0,
        );
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_timeout", "message": "timed out"}));
        host.usage_quota_result("m1", "c", "v", &f, 0);
        let props = host.usage_props("m1");
        assert_eq!(props["state"]["status"]["kind"], json!("ready"));
        assert!(props["state"]["quota"].is_object());
        assert_eq!(
            props["state"]["quotaError"]["summary"],
            json!("timed out")
        );
    }

    #[test]
    fn usage_section_result_drops_stale_key_and_settles() {
        // The TS `cancelled` cleanup: a response issued under a
        // superseded options signature never lands.
        let mut host = SurfaceDataHost::new();
        usage_dialog(&mut host, "m1").note_sections_issued("k1".to_string());
        host.usage_section_result("m1", "usage", "k0", &frame(true, usage_report_doc()));
        assert_eq!(host.usage_props("m1")["usage"]["report"], Value::Null);
        host.usage_section_result("m1", "usage", "k1", &frame(true, usage_report_doc()));
        let props = host.usage_props("m1");
        assert_eq!(props["usage"]["report"]["totals"]["events"], json!(3.0));
        assert_eq!(props["usage"]["error"], Value::Null);
    }

    #[test]
    fn usage_section_error_keeps_prior_report() {
        // Canonical `.catch` sets only the error — the last good
        // report stays rendered alongside it.
        let mut host = SurfaceDataHost::new();
        usage_dialog(&mut host, "m1").note_sections_issued("k1".to_string());
        host.usage_section_result("m1", "cost", "k1", &frame(true, usage_report_doc()));
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_error", "message": "index gone"}));
        host.usage_section_result("m1", "cost", "k1", &f);
        let props = host.usage_props("m1");
        assert!(props["cost"]["report"].is_object());
        assert!(props["cost"]["error"]["summary"].is_string());
    }

    #[test]
    fn usage_surface_capability_result_caches_and_resolves() {
        // `usageCapability` settle — parsed doc caches under the 30 s
        // TTL and the dialog's `cap` slot reads `Ready`.
        let mut host = SurfaceDataHost::new();
        host.usage_dialogs
            .insert("m1".to_string(), UsageDialog::new("m1"));
        assert!(host.usage.begin_capability_probe("m1"));
        host.usage_surface_capability_result(
            "m1",
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.usage/v1",
                    "version": "1.0.0",
                    "commands": ["usage", "quota", "cost", "divergence"],
                    "sources": [{"id": "conversations-index", "status": "available"}]
                }),
            ),
            1_000,
        );
        let props = host.usage_props("m1");
        assert_eq!(props["capability"]["contract"], json!("herdr-plugins.usage/v1"));
        assert_eq!(
            props["capability"]["sources"][0]["id"],
            json!("conversations-index")
        );
        // Cached probe — the next `cached_capability` read hits the TTL.
        assert!(host.usage.cached_capability("m1", 2_000).is_some());
    }

    /* -------------------------- automations surface ------------------ */

    #[test]
    fn automations_props_empty_state_is_loading() {
        // Never-resolved machine — `loading` status, empty task list,
        // null capability, all dialog slots at rest.
        let host = SurfaceDataHost::new();
        let props = host.automations_props("m1");
        assert_eq!(props["state"]["status"], json!({ "kind": "loading" }));
        assert_eq!(props["state"]["tasks"], json!([]));
        assert_eq!(props["cap"], Value::Null);
        assert_eq!(props["refreshing"], json!(false));
        assert_eq!(props["reconcileBusy"], json!(false));
        assert_eq!(props["expandedTasks"], json!([]));
        assert_eq!(props["runsByTask"], json!({}));
        assert_eq!(props["pending"], Value::Null);
        assert_eq!(props["busyTaskId"], Value::Null);
    }

    #[test]
    fn automations_list_result_readies_with_parsed_tasks() {
        let mut host = SurfaceDataHost::new();
        host.automations.begin_refresh("m1", 0);
        host.automations_list_result(
            "m1",
            "herdr-plugins.automations/v1",
            "1.4.0",
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.automations/v1",
                    "ok": true,
                    "tasks": [{
                        "task_id": "t1",
                        "name": "nightly digest",
                        "schedule": { "type": "interval", "every_ms": 3600000 },
                        "enabled": true,
                        "destination": { "kind": "pane", "pane_id": "p1" },
                        "run_count": 7,
                        "next_run_at": "2025-01-01T00:00:00Z",
                        "driver": { "state": "os-scheduler", "detail": "armed" }
                    }]
                }),
            ),
        );
        let props = host.automations_props("m1");
        assert_eq!(
            props["state"]["status"],
            json!({
                "kind": "ready",
                "contract": "herdr-plugins.automations/v1",
                "version": "1.4.0"
            })
        );
        let task = &props["state"]["tasks"][0];
        assert_eq!(task["task_id"], json!("t1"));
        assert_eq!(task["run_count"], json!(7));
        assert_eq!(task["schedule"]["type"], json!("interval"));
        assert_eq!(task["schedule"]["every_ms"], json!(3600000.0));
        assert_eq!(task["driver"]["state"], json!("os-scheduler"));
        assert_eq!(task["driver"]["detail"], json!("armed"));
        // Chain settled — the inflight slot released (`begin_refresh`
        // only returns true when it claims the slot).
        assert!(host.automations.begin_refresh("m1", 1000));
    }

    #[test]
    fn automations_list_result_bad_doc_is_list_failed() {
        // Foreign contract → `automationsListFromDoc` returns None →
        // `plugin_bad_output` classified → `incompatible` unavailable.
        let mut host = SurfaceDataHost::new();
        host.automations.begin_refresh("m1", 0);
        host.automations_list_result(
            "m1",
            "herdr-plugins.automations/v1",
            "1.4.0",
            &frame(true, json!({ "contract": "herdr-plugins.other/v9", "tasks": [] })),
        );
        let props = host.automations_props("m1");
        assert_eq!(props["state"]["status"]["kind"], json!("unavailable"));
        assert_eq!(
            props["state"]["status"]["reason"],
            json!("incompatible")
        );
    }

    #[test]
    fn automations_capability_result_foreign_contract_is_incompatible() {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        host.automations.begin_refresh("m1", 0);
        host.automations_capability_result(
            "m1",
            &frame(true, json!({ "contract": "herdr-plugins.other/v9" })),
            &bridge,
        );
        let props = host.automations_props("m1");
        assert_eq!(props["state"]["status"]["kind"], json!("unavailable"));
        assert_eq!(
            props["state"]["status"]["reason"],
            json!("incompatible")
        );
    }

    #[test]
    fn automations_surface_capability_result_caches_and_gates_cap() {
        // `automationsCapability` settle — the parsed doc caches under
        // the 30 s TTL and the dialog's `cap` slot feeds the fixture's
        // mutation gating (`commands` allowlist ∩ MUTATION_COMMANDS).
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        host.automations_dialogs
            .insert("m1".to_string(), AutomationsDialog::new("m1"));
        assert!(host.automations.begin_capability_probe("m1"));
        host.automations_surface_capability_result(
            "m1",
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.automations/v1",
                    "version": "1.4.0",
                    "commands": ["list", "get", "runs", "set-enabled", "run-now", "delete", "reconcile"],
                    "schedules": ["interval", "fixed_time", "once", "event"],
                    "hook_events": []
                }),
            ),
            1_000,
        );
        let props = host.automations_props("m1");
        let commands = props["cap"]["commands"].as_array().unwrap();
        assert!(commands.iter().any(|c| c == "set-enabled"));
        // Cached probe — the next `cached_capability` read hits TTL.
        assert!(host.automations.cached_capability("m1", 2_000).is_some());
        let _ = bridge;
    }

    /* ------------------------- conversations (#422) -------------------- */

    const CONV_CONTRACT: &str = "herdr-plugins.conversations/v1";

    fn conv_session_json() -> Value {
        json!({
            "key": "claude:sess-1",
            "provider": "claude",
            "provider_status": "supported",
            "session_id": "sess-1",
            "cwd": "/repo/proj",
            "status": "ok",
            "error": null,
            "identity": { "pane_id": "w1:p1" },
            "live": null,
            "stale": false,
            "stale_reason": null,
            "event_count": 2,
            "last_event_at": "2026-01-01T00:00:05.000Z",
            "transcript_present": true,
        })
    }

    fn conv_sessions_doc() -> Value {
        json!({
            "contract": CONV_CONTRACT,
            "sessions": [conv_session_json()],
        })
    }

    fn conv_ready_host() -> SurfaceDataHost {
        let mut host = SurfaceDataHost::new();
        host.conversations.begin_refresh("m1", 0);
        let sessions = sessions_from_doc(&conv_sessions_doc()).unwrap();
        host.conversations
            .apply_ready("m1", CONV_CONTRACT.to_string(), "0.9.0".to_string(), sessions);
        host.conversations_dialogs
            .insert("m1".to_string(), ConversationsDialog::new("m1"));
        host
    }

    #[test]
    fn conversations_props_empty_state_is_loading() {
        let host = SurfaceDataHost::new();
        let props = host.conversations_props("m1", 1_000);
        assert_eq!(props["state"]["status"], json!({ "kind": "loading" }));
        assert_eq!(props["state"]["sessions"], json!([]));
        assert_eq!(props["cap"], Value::Null);
        assert_eq!(props["machine"], json!("m1"));
        assert_eq!(props["refreshing"], json!(false));
        assert_eq!(props["indexBusy"], json!(false));
        assert_eq!(props["search"]["query"], json!(""));
        assert_eq!(props["expandedSessions"], json!([]));
        assert_eq!(props["historyBySession"], json!({}));
        assert_eq!(props["expandedEvents"], json!([]));
        assert_eq!(props["showByEvent"], json!({}));
    }

    #[test]
    fn conversations_sessions_result_readies_and_feeds_props() {
        let mut host = SurfaceDataHost::new();
        host.conversations.begin_refresh("m1", 0);
        host.conversations_sessions_result(
            "m1",
            CONV_CONTRACT,
            "0.9.0",
            &frame(true, conv_sessions_doc()),
        );
        let props = host.conversations_props("m1", 1_000);
        assert_eq!(
            props["state"]["status"],
            json!({
                "kind": "ready",
                "contract": CONV_CONTRACT,
                "version": "0.9.0"
            })
        );
        let session = &props["state"]["sessions"][0];
        assert_eq!(session["key"], json!("claude:sess-1"));
        assert_eq!(session["event_count"], json!(2));
        assert_eq!(session["identity"]["pane_id"], json!("w1:p1"));
        // Chain settled — the inflight slot released.
        assert!(host.conversations.begin_refresh("m1", 1_000));
    }

    #[test]
    fn conversations_toggle_session_loads_history_into_props() {
        let mut host = conv_ready_host();
        let bridge = BridgeHost::for_test();
        host.conversations_toggle_session(&bridge, "m1", "claude:sess-1");
        // First-page fetch issued under historySeq generation 1.
        assert_eq!(
            host.conversations_dialogs["m1"].history_seq["claude:sess-1"],
            1
        );
        let mut props = host.conversations_props("m1", 1_000);
        assert_eq!(
            props["historyBySession"]["claude:sess-1"]["status"],
            json!("loading")
        );
        // History page settles → the view derives ready + events.
        host.conversations_history_result(
            "m1",
            "claude:sess-1",
            None,
            1,
            &frame(
                true,
                json!({
                    "contract": CONV_CONTRACT,
                    "session": conv_session_json(),
                    "events": [{
                        "event_id": "u-1",
                        "type": "user_message",
                        "timestamp": "2026-01-01T00:00:00.000Z",
                        "text": "fix the bug",
                    }],
                    "page": {
                        "limit": 100, "offset": 0, "returned": 1,
                        "next_cursor": null, "has_more": false,
                        "malformed_lines": 0, "duplicates_skipped": 0,
                    },
                }),
            ),
        );
        props = host.conversations_props("m1", 1_000);
        let slot = &props["historyBySession"]["claude:sess-1"];
        assert_eq!(slot["status"], json!("ready"));
        assert_eq!(slot["events"][0]["type"], json!("user_message"));
        assert_eq!(slot["events"][0]["text"], json!("fix the bug"));
        assert_eq!(slot["hasMore"], json!(false));
        // Stale generation drops — collapse bumped seq to 2.
        host.conversations_toggle_session(&bridge, "m1", "claude:sess-1");
        host.conversations_history_result(
            "m1",
            "claude:sess-1",
            None,
            1,
            &frame(true, conv_sessions_doc()),
        );
        assert!(!host.conversations_dialogs["m1"]
            .histories
            .contains_key("claude:sess-1"));
    }

    #[test]
    fn conversations_index_result_notice_and_busy_clear() {
        let mut host = conv_ready_host();
        let bridge = BridgeHost::for_test();
        host.conversations_dialogs
            .get_mut("m1")
            .unwrap()
            .index_busy = true;
        host.conversations_index_result(
            "m1",
            &frame(
                true,
                json!({
                    "contract": CONV_CONTRACT,
                    "indexed": [{
                        "key": "claude:sess-1", "events_appended": 6,
                        "reindexed": false, "malformed_lines": 0,
                    }],
                    "skipped": [],
                    "sessions_indexed": 1,
                    "events_appended": 6,
                }),
            ),
            &bridge,
            1_000,
        );
        assert!(!host.conversations_dialogs["m1"].index_busy);
        let notices = host.take_conversations_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "info");
        assert!(notices[0].1.contains("1 session indexed"));
        // Success tail refreshes the store.
        assert!(host.conversations.is_refreshing("m1"));
    }

    /* ---------------------------- secrets (#939) ---------------------- */

    fn secrets_capability_doc() -> Value {
        json!({
            "contract": "herdr-plugins.secrets/v1",
            "version": "0.9.0",
            "plugin": "rebuildup.secrets",
            "provider": {
                "name": "infisical",
                "domain": "https://app.infisical.com",
                "cli": {"bin": "infisical", "available": true, "version": "0.43.0", "detail": null},
                "project_id_configured": true,
                "reachability": {"status": "ok", "detail": null}
            },
            "bindings": [
                {"name": "DB_PASSWORD", "env": "DB_PASSWORD", "ref": "prod#DB_PASSWORD", "projectId": "p1"},
                {"name": "API_KEY", "env": "API_KEY", "ref": "prod#API_KEY", "projectId": null}
            ],
            "invalid_bindings": [{"name": "BAD", "error": "missing ref"}],
            "config_warnings": ["deprecated key"],
            "commands": ["capability", "resolve", "run", "inject", "config"],
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    fn secrets_ready_host() -> SurfaceDataHost {
        let mut host = SurfaceDataHost::new();
        let parsed = secrets_capability_from_doc(&secrets_capability_doc());
        host.secrets.apply_ready(
            "m1",
            "herdr-plugins.secrets/v1".to_string(),
            "0.9.0".to_string(),
            parsed,
        );
        host.secrets_dialogs
            .insert("m1".to_string(), SecretsDialog::new("m1"));
        host
    }

    #[test]
    fn secrets_props_empty_state_is_loading() {
        let host = SurfaceDataHost::new();
        let props = host.secrets_props("m1");
        assert_eq!(props["machine"], json!("m1"));
        assert_eq!(props["status"], json!({ "kind": "loading" }));
        assert_eq!(props["cap"], Value::Null);
        assert_eq!(props["refreshing"], json!(false));
        assert_eq!(props["selected"], json!([]));
        assert_eq!(props["mutations"]["pending"], Value::Null);
        assert_eq!(props["mutations"]["busy"], json!(false));
    }

    #[test]
    fn secrets_capability_result_readies_and_feeds_props() {
        let mut host = SurfaceDataHost::new();
        host.secrets.begin_refresh("m1");
        host.secrets_capability_result("m1", &frame(true, secrets_capability_doc()));
        let props = host.secrets_props("m1");
        assert_eq!(
            props["status"],
            json!({
                "kind": "ready",
                "contract": "herdr-plugins.secrets/v1",
                "version": "0.9.0"
            })
        );
        let cap = &props["cap"];
        assert_eq!(cap["bindings"].as_array().unwrap().len(), 2);
        assert_eq!(cap["bindings"][0]["name"], json!("DB_PASSWORD"));
        assert_eq!(cap["bindings"][0]["ref"], json!("prod#DB_PASSWORD"));
        assert_eq!(cap["invalidBindings"][0]["name"], json!("BAD"));
        assert_eq!(cap["provider"]["projectIdConfigured"], json!(true));
        // `commands` serialize sorted for determinism.
        let commands = cap["commands"].as_array().unwrap();
        let mut sorted = commands.clone();
        sorted.sort_by_key(|c| c.as_str().unwrap().to_string());
        assert_eq!(*commands, sorted);
        // Chain settled — the inflight slot released.
        assert!(host.secrets.begin_refresh("m1"));
    }

    #[test]
    fn secrets_plugin_list_gate_not_installed() {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        host.secrets.begin_refresh("m1");
        host.secrets_plugin_list_result(
            "m1",
            &frame(true, json!({ "plugins": [] })),
            &bridge,
        );
        let props = host.secrets_props("m1");
        assert_eq!(props["status"]["kind"], json!("unavailable"));
        assert_eq!(props["status"]["reason"], json!("not_installed"));
        assert!(host.secrets.begin_refresh("m1"));
    }

    #[test]
    fn secrets_binding_toggle_and_resolve_guard() {
        let mut host = secrets_ready_host();
        let bridge = BridgeHost::for_test();
        // No selection → `runResolve` guards out (no pending call).
        host.secrets_action(&bridge, "m1", "click:Preview resolve");
        assert!(!host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::SecretsResolve { .. })));
        // Toggle a declared binding → selection + resolve issues.
        host.secrets_action(&bridge, "m1", "click:binding-toggle:DB_PASSWORD");
        host.secrets_action(&bridge, "m1", "click:binding-toggle:API_KEY");
        host.secrets_action(&bridge, "m1", "click:binding-toggle:DB_PASSWORD");
        assert_eq!(
            host.secrets_dialogs["m1"].selected.iter().collect::<Vec<_>>(),
            vec!["API_KEY"]
        );
        host.secrets_action(&bridge, "m1", "click:Preview resolve");
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::SecretsResolve { names, .. } if names == &vec!["API_KEY".to_string()])));
        let props = host.secrets_props("m1");
        assert_eq!(props["selected"], json!(["API_KEY"]));
        assert_eq!(props["resolve"]["loading"], json!(true));
    }

    #[test]
    fn secrets_confirm_run_builds_whitespace_split_args() {
        let mut host = secrets_ready_host();
        let bridge = BridgeHost::for_test();
        {
            let d = host.secrets_dialogs.get_mut("m1").unwrap();
            d.selected.insert("DB_PASSWORD".to_string());
            d.run_command = "  infisical run -- printenv  ".to_string();
            d.run_args = "FOO=1  BAR=2 ".to_string();
        }
        host.secrets_action(&bridge, "m1", "click:Run…");
        assert!(matches!(
            host.secrets_dialogs["m1"].pending,
            Some(SecretsPending::Run { .. })
        ));
        host.secrets_action(&bridge, "m1", "click:Run");
        let run = host
            .pending
            .values()
            .find_map(|p| match p {
                PendingCall::SecretsRun {
                    names,
                    command,
                    args,
                    ..
                } => Some((names.clone(), command.clone(), args.clone())),
                _ => None,
            })
            .expect("run call issued");
        assert_eq!(run.0, vec!["DB_PASSWORD".to_string()]);
        assert_eq!(run.1, "infisical run -- printenv");
        assert_eq!(run.2, vec!["FOO=1", "BAR=2"]);
        assert!(host.secrets_dialogs["m1"].busy);
    }

    #[test]
    fn secrets_probe_result_sets_reachability() {
        let mut host = secrets_ready_host();
        host.secrets_dialogs.get_mut("m1").unwrap().probing = true;
        let mut doc = secrets_capability_doc();
        doc["provider"]["reachability"] = json!({"status": "auth_missing", "detail": "token expired"});
        host.secrets_probe_result("m1", &frame(true, doc));
        let d = &host.secrets_dialogs["m1"];
        assert!(!d.probing);
        assert_eq!(
            d.probe.as_ref().map(|r| r.status.as_str()),
            Some("auth_missing")
        );
        assert_eq!(
            d.probe.as_ref().and_then(|r| r.detail.as_deref()),
            Some("token expired")
        );
    }

    #[test]
    fn secrets_inject_result_notice_and_ids() {
        let mut host = secrets_ready_host();
        {
            let d = host.secrets_dialogs.get_mut("m1").unwrap();
            d.busy = true;
            d.pending = Some(SecretsPending::Inject {
                options: SecretsInjectOptions {
                    surface: "workspace".to_string(),
                    ..Default::default()
                },
            });
        }
        host.secrets_inject_result(
            "m1",
            &["DB_PASSWORD".to_string()],
            &SecretsInjectOptions::default(),
            &frame(
                true,
                json!({
                    "command": "inject",
                    "ok": true,
                    "injected": {
                        "surface": "workspace",
                        "workspace_id": "ws-9",
                        "env_names": ["DB_PASSWORD"]
                    }
                }),
            ),
        );
        let d = &host.secrets_dialogs["m1"];
        assert!(!d.busy);
        assert!(d.pending.is_none());
        assert_eq!(
            d.notice.as_deref(),
            Some("surface created — env: DB_PASSWORD")
        );
        let result = d.inject_result.as_ref().unwrap();
        assert_eq!(result.workspace_id.as_deref(), Some("ws-9"));
        assert_eq!(result.env_names, vec!["DB_PASSWORD".to_string()]);
        let props = host.secrets_props("m1");
        assert_eq!(props["mutations"]["injectResult"]["envNames"], json!(["DB_PASSWORD"]));
    }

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

    fn projects_doc() -> Value {
        json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "list",
            "projects": [{"id": "hoxay", "title": "hoxay", "repos": [{"root": "/repo"}], "pinned": false, "archived": false}]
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
    fn card_slices_settle_and_resolve_project() {
        let mut host = SurfaceDataHost::new();
        host.frame_now_ms = 1000;
        // pr slice — the `pr` view inside the status result.
        host.card_slice_result("m1", CardSliceKind::Pr, "m1\npr:p1", &frame(true, pr_status_doc()));
        let pr = host.card_pr("m1", "p1", 2000).unwrap();
        assert_eq!(pr.pr.as_ref().unwrap().number, 42.0);
        assert!(pr.pr.as_ref().unwrap().is_draft);
        // projects slice → honest repo-root resolution.
        host.card_slice_result(
            "m1",
            CardSliceKind::Projects,
            "m1\nprojects",
            &frame(true, projects_doc()),
        );
        let project = host.card_project("m1", "/repo", 2000).unwrap();
        assert_eq!(project.id, "hoxay");
        assert!(host.card_project("m1", "/other", 2000).is_none());
        // Foreign contract rejects like the TS parser.
        host.card_slice_result(
            "m1",
            CardSliceKind::Projects,
            "m1\nprojects",
            &frame(true, json!({"contract": "other/v9", "command": "list", "projects": []})),
        );
        assert!(host.card_project("m1", "/repo", 2000).is_none());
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

    #[test]
    fn card_script_run_clears_busy_and_queues_notice() {
        let mut host = SurfaceDataHost::new();
        host.card_script_busy.insert("m1\nproj\nbuild".to_string());
        assert!(host.card_script_busy("m1", "proj", "build"));
        host.card_script_run_result(
            "m1",
            "proj",
            "build",
            None,
            &frame(
                true,
                json!({"contract": "herdr-plugins.projects/v1", "command": "scripts run", "run": {"run_id": "r1", "result": "running"}}),
            ),
        );
        assert!(!host.card_script_busy("m1", "proj", "build"));
        let notices = host.take_card_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "info");
        assert_eq!(notices[0].1, "Started \"build\"");
    }

    /* ---------------------- projects surface (#252) -------------------- */

    fn projects_cap_doc() -> Value {
        json!({
            "contract": "herdr-plugins.projects/v1",
            "commands": ["capability", "list", "show", "repos", "settings", "discover"],
            "mutation_commands": ["register", "update", "pin", "unpin", "archive", "unarchive", "repos add", "repos remove", "settings set", "settings unset"],
            "read_only": false,
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    fn projects_list_doc() -> Value {
        json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "list",
            "projects": [{
                "id": "hoxay",
                "title": "hoxay",
                "repos": [{"root": "/repo/hoxay", "remote": "github.com/rebuildup/hoxay", "added_at": "2026-01-01T00:00:00Z"}],
                "pinned": true,
                "archived": false,
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-02T00:00:00Z"
            }],
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    /// Drive ensure → capability result → ensure → list result so the
    /// surface reaches the ready+listed state.
    fn projects_ready_host() -> (SurfaceDataHost, BridgeHost) {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        let inputs = HashMap::new();
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsSurfaceCapability { .. })));
        host.projects_surface_capability_result("m1", &frame(true, projects_cap_doc()), 1000);
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsList { .. })));
        host.projects_list_result("m1", false, &frame(true, projects_list_doc()));
        (host, bridge)
    }

    #[test]
    fn projects_props_probing_has_no_cap_key() {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        let inputs = HashMap::new();
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        let props = host.projects_props("m1");
        assert_eq!(props["machine"], json!("m1"));
        // `cap` absent while probing — the fixture's tri-state.
        assert!(props.get("cap").is_none());
        assert_eq!(props["listLoading"], json!(false));
        assert!(props.get("detail").is_none());
    }

    #[test]
    fn projects_capability_failure_maps_to_null_cap() {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        let inputs = HashMap::new();
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        // Failed probe → `cap: null` (unavailable), no list issue.
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_error", "message": "boom"}));
        host.projects_surface_capability_result("m1", &f, 1000);
        let props = host.projects_props("m1");
        assert_eq!(props["cap"], Value::Null);
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        assert!(!host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsList { .. })));
    }

    #[test]
    fn projects_list_result_feeds_props() {
        let (host, _bridge) = projects_ready_host();
        let props = host.projects_props("m1");
        assert_eq!(props["list"]["projects"][0]["id"], json!("hoxay"));
        assert_eq!(props["list"]["projects"][0]["repos"][0]["root"], json!("/repo/hoxay"));
        assert_eq!(props["cap"]["commands"], json!(["capability", "discover", "list", "repos", "settings", "show"]));
        assert_eq!(props["cap"]["mutationCommands"], json!(["archive", "pin", "register", "repos add", "repos remove", "settings set", "settings unset", "unarchive", "unpin", "update"]));
        // Register section mounts — `register` mutation advertised.
        assert_eq!(props["register"]["busy"], json!(false));
    }

    #[test]
    fn projects_select_mounts_detail_and_issues_reads() {
        let (mut host, bridge) = projects_ready_host();
        let inputs = HashMap::new();
        host.projects_action(&bridge, "m1", "click:project-select:hoxay");
        assert_eq!(host.projects_props("m1")["selectedId"], json!("hoxay"));
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        // Detail mount → repos + settings reads issue.
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsRepos { project_id, .. } if project_id == "hoxay")));
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsSettings { project_id, .. } if project_id == "hoxay")));
        let repos_doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "repos list",
            "project_id": "hoxay",
            "repos": [{"root": "/repo/hoxay", "remote": "github.com/rebuildup/hoxay", "added_at": "2026-01-01T00:00:00Z", "branch": "main", "dirty": false, "has_submodules": null}],
            "skipped": [],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        host.projects_repos_result("m1", "hoxay", &frame(true, repos_doc));
        let props = host.projects_props("m1");
        assert_eq!(props["detail"]["project"]["id"], json!("hoxay"));
        assert_eq!(props["detail"]["repos"]["repos"][0]["branch"], json!("main"));
        assert_eq!(props["detail"]["titleDraft"], json!("hoxay"));
    }

    #[test]
    fn projects_refresh_bumps_key_and_refetches() {
        let (mut host, bridge) = projects_ready_host();
        let inputs = HashMap::new();
        host.projects_action(&bridge, "m1", "click:Refresh projects");
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        // refreshKey bump → list effect re-ran → a fresh ProjectsList
        // call is pending.
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsList { .. })));
        assert!(host.projects_props("m1")["list"].is_null());
    }

    #[test]
    fn projects_register_submit_mutation_and_clear() {
        let (mut host, bridge) = projects_ready_host();
        // Type into the register path input — the named buffer mirrors
        // into `reg_path` on the next ensure.
        let mut inputs: HashMap<String, Rc<RefCell<String>>> = HashMap::new();
        inputs.insert(
            "projects:m1:register-path".to_string(),
            Rc::new(RefCell::new("/repo/new".to_string())),
        );
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        host.projects_action(&bridge, "m1", "click:Register");
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsMutation { op: ProjectsMutationOp::Register { path, .. }, .. } if path == "/repo/new")));
        // Success → notice + busy clear + form-clear flag; the next
        // ensure consumes it into the live buffer.
        host.projects_mutation_result(
            "m1",
            ProjectsMutationOp::Register {
                path: "/repo/new".to_string(),
                title: String::new(),
                id: String::new(),
            },
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.projects/v1",
                    "command": "register",
                    "project": {"id": "new", "title": "new", "repos": [{"root": "/repo/new"}], "pinned": false, "archived": false}
                }),
            ),
            &bridge,
        );
        let notices = host.take_projects_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "info");
        assert_eq!(notices[0].1, "Registered \"new\"");
        assert!(host.projects_props("m1")["register"]["busy"] == json!(false));
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        assert_eq!(*inputs["projects:m1:register-path"].borrow(), "");
        assert_eq!(host.projects_props("m1")["register"]["path"], json!(""));
    }

    #[test]
    fn projects_mutation_failure_notices_without_refresh() {
        let (mut host, bridge) = projects_ready_host();
        host.projects_action(&bridge, "m1", "click:project-select:hoxay");
        let inputs = HashMap::new();
        host.ensure_projects(&bridge, "m1", 1000, &inputs);
        // Feed the detail reads so `detail` is fully mounted, then a
        // flag mutation fails → error notice + busy cleared + no
        // refreshKey bump (list stays populated).
        host.projects_repos_result(
            "m1",
            "hoxay",
            &frame(
                true,
                json!({"contract": "herdr-plugins.projects/v1", "command": "repos list", "project_id": "hoxay", "repos": [], "skipped": []}),
            ),
        );
        host.projects_settings_result(
            "m1",
            "hoxay",
            &frame(
                true,
                json!({"contract": "herdr-plugins.projects/v1", "command": "settings get", "op": "get", "project": "hoxay", "settings": {"display.title": "Hoxay"}}),
            ),
        );
        host.projects_action(&bridge, "m1", "click:Pin");
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_error", "message": "registry locked"}));
        host.projects_mutation_result(
            "m1",
            ProjectsMutationOp::Flag {
                project_id: "hoxay".to_string(),
                command: "pin",
                label: "Pinned".to_string(),
            },
            &f,
            &bridge,
        );
        let notices = host.take_projects_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "error");
        assert_eq!(notices[0].1, "Projects mutation failed");
        assert_eq!(host.projects_props("m1")["detail"]["busy"], json!(false));
        // No refresh — the list doc is still live.
        assert_eq!(
            host.projects_props("m1")["list"]["projects"][0]["id"],
            json!("hoxay")
        );
    }

    #[test]
    fn projects_discover_load_and_register_row() {
        let (mut host, bridge) = projects_ready_host();
        host.projects_action(&bridge, "m1", "click:Discover repositories");
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsDiscover { .. })));
        host.projects_discover_result(
            "m1",
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.projects/v1",
                    "command": "discover",
                    "repos": [{"cwd": "/repo/x", "root": "/repo/x", "remote": null, "registered_project_id": null}],
                    "skipped": [{"cwd": "/tmp", "reason": "not a repo"}],
                    "generated_at": "2026-01-03T00:00:00Z"
                }),
            ),
        );
        let props = host.projects_props("m1");
        assert_eq!(props["discover"]["result"]["repos"][0]["root"], json!("/repo/x"));
        assert_eq!(props["discover"]["result"]["skipped"][0]["reason"], json!("not a repo"));
        // Discover-row register → `register <root>` mutation + busy root.
        host.projects_action(&bridge, "m1", "click:Register:/repo/x");
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ProjectsMutation { op: ProjectsMutationOp::DiscoverRegister { root }, .. } if root == "/repo/x")));
        assert_eq!(host.projects_props("m1")["discover"]["busyRoot"], json!("/repo/x"));
    }

    /* ------------------- project scripts surface ------------------- */

    fn scripts_cap_doc() -> Value {
        json!({
            "contract": "herdr-plugins.projects/v1",
            "commands": ["capability", "list", "scripts"],
            "mutation_commands": ["scripts run", "scripts stop"],
            "read_only": false,
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    fn scripts_projects_doc() -> Value {
        json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "list",
            "projects": [{
                "id": "hoxay",
                "title": "hoxay",
                "repos": [{"root": "/repo/hoxay", "remote": "github.com/rebuildup/hoxay"}],
                "pinned": false,
                "archived": false
            }],
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    fn scripts_list_doc() -> Value {
        json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts list",
            "project_id": "hoxay",
            "repo_root": "/repo/hoxay",
            "scripts": [{
                "id": "dev",
                "name": "dev",
                "command": "bun run dev",
                "icon": null,
                "run_on_worktree_create": false,
                "run_on_settle": false,
                "stop_on_settle": false,
                "async_run": false,
                "preview_url": null,
                "auto_open_preview": false,
                "source": "t3.json"
            }],
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    fn scripts_run_doc(run_id: &str, result: &str) -> Value {
        json!({
            "run_id": run_id,
            "project_id": "hoxay",
            "script": {"id": "dev", "name": "dev", "command": "bun run dev", "source": "t3.json"},
            "repo": {"root": "/repo/hoxay", "remote": null},
            "result": result,
            "started_at": "2026-01-03T00:00:00Z"
        })
    }

    fn scripts_results_doc() -> Value {
        json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts results",
            "project_id": null,
            "runs": [scripts_run_doc("run-1", "success")],
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    /// Drive ensure → capability → projects+runs results so the
    /// surface reaches ready+listed+auto-selected state.
    fn scripts_ready_host() -> (SurfaceDataHost, BridgeHost) {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        host.ensure_scripts(&bridge, "m1", 1000);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsSurfaceCapability { .. })));
        host.scripts_surface_capability_result("m1", &frame(true, scripts_cap_doc()), 1000);
        host.ensure_scripts(&bridge, "m1", 1000);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsProjectsList { .. })));
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsRunsList { .. })));
        host.scripts_projects_result("m1", &frame(true, scripts_projects_doc()));
        host.scripts_runs_result("m1", &frame(true, scripts_results_doc()));
        // Auto-select landed → next ensure issues the scripts list.
        host.ensure_scripts(&bridge, "m1", 1000);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsScriptsList { .. })));
        host.scripts_scripts_result(
            "m1",
            &ScriptsEffectSig {
                project_id: Some("hoxay".to_string()),
                repo: None,
                supported: Some(true),
                refresh_key: 0,
            },
            &frame(true, scripts_list_doc()),
        );
        (host, bridge)
    }

    #[test]
    fn scripts_props_probing_has_no_cap_key() {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        host.ensure_scripts(&bridge, "m1", 1000);
        let props = host.scripts_props("m1");
        assert_eq!(props["machine"], json!("m1"));
        // `cap` absent while probing — the fixture's tri-state.
        assert!(props.get("cap").is_none());
        assert_eq!(props["selectedProjectId"], Value::Null);
    }

    #[test]
    fn scripts_capability_failure_maps_to_null_cap() {
        let mut host = SurfaceDataHost::new();
        let bridge = BridgeHost::for_test();
        host.ensure_scripts(&bridge, "m1", 1000);
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({"code": "plugin_error", "message": "boom"}));
        host.scripts_surface_capability_result("m1", &f, 1000);
        let props = host.scripts_props("m1");
        assert_eq!(props["cap"], Value::Null);
        host.ensure_scripts(&bridge, "m1", 1000);
        assert!(!host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsProjectsList { .. })));
    }

    #[test]
    fn scripts_list_result_feeds_props_and_auto_selects() {
        let (host, _bridge) = scripts_ready_host();
        let props = host.scripts_props("m1");
        assert_eq!(props["projects"]["result"]["projects"][0]["id"], json!("hoxay"));
        // `loadProjects` fallback — first project auto-selected.
        assert_eq!(props["selectedProjectId"], json!("hoxay"));
        assert_eq!(props["scripts"]["result"]["scripts"][0]["name"], json!("dev"));
        assert_eq!(props["scripts"]["result"]["scripts"][0]["runOnWorktreeCreate"], json!(false));
        assert_eq!(props["cap"]["commands"], json!(["capability", "list", "scripts"]));
        assert_eq!(props["cap"]["mutationCommands"], json!(["scripts run", "scripts stop"]));
        assert_eq!(props["runs"]["runs"][0]["run_id"], json!("run-1"));
    }

    #[test]
    fn scripts_run_select_fetches_logs() {
        let (mut host, bridge) = scripts_ready_host();
        // Toggle the run row on.
        host.scripts_action(&bridge, "m1", "click:run-select:run-1");
        assert_eq!(host.scripts_props("m1")["selectedRunId"], json!("run-1"));
        host.ensure_scripts(&bridge, "m1", 1000);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsLogs { run_id, .. } if run_id == "run-1")));
        host.scripts_logs_result(
            "m1",
            "run-1",
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.projects/v1",
                    "command": "scripts logs",
                    "run_id": "run-1",
                    "run": scripts_run_doc("run-1", "success"),
                    "log_path": "/tmp/run-1.log",
                    "log": "line one\nline two",
                    "generated_at": "2026-01-03T00:00:00Z"
                }),
            ),
        );
        let props = host.scripts_props("m1");
        assert_eq!(props["runLogs"]["result"]["log"], json!("line one\nline two"));
        // Second click toggles the selection off → logs cleared.
        host.scripts_action(&bridge, "m1", "click:run-select:run-1");
        assert_eq!(host.scripts_props("m1")["selectedRunId"], Value::Null);
        host.ensure_scripts(&bridge, "m1", 1000);
        assert_eq!(host.scripts_props("m1")["runLogs"]["result"], Value::Null);
    }

    #[test]
    fn scripts_run_mutation_notices_and_refreshes() {
        let (mut host, bridge) = scripts_ready_host();
        host.scripts_action(&bridge, "m1", "click:Run:dev");
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsMutation { op: ScriptsMutationOp::Run { name, project_id, .. }, .. } if name == "dev" && project_id == "hoxay")));
        assert_eq!(host.scripts_props("m1")["scripts"]["busyName"], json!("dev"));
        host.scripts_mutation_result(
            "m1",
            ScriptsMutationOp::Run {
                project_id: "hoxay".to_string(),
                name: "dev".to_string(),
                repo: None,
                shell: "auto".to_string(),
            },
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.projects/v1",
                    "command": "scripts run",
                    "run": scripts_run_doc("run-2", "running"),
                    "generated_at": "2026-01-03T00:00:00Z"
                }),
            ),
            &bridge,
        );
        let notices = host.take_scripts_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "info");
        assert_eq!(notices[0].1, "Started \"dev\"");
        assert_eq!(notices[0].2.as_deref(), Some("running"));
        assert_eq!(host.scripts_props("m1")["scripts"]["busyName"], Value::Null);
        // refreshKey bump + loadRuns → ensure re-issues runs + scripts.
        host.ensure_scripts(&bridge, "m1", 1000);
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsRunsList { .. })));
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsScriptsList { .. })));
    }

    #[test]
    fn scripts_run_failure_repo_ambiguous_lists_candidates() {
        let (mut host, bridge) = scripts_ready_host();
        let mut f = frame(false, Value::Null);
        f.error = Some(json!({
            "code": "repo_ambiguous",
            "message": "multiple repos",
            "fields": {"repos": ["/repo/a", "/repo/b"]}
        }));
        host.scripts_mutation_result(
            "m1",
            ScriptsMutationOp::Run {
                project_id: "hoxay".to_string(),
                name: "dev".to_string(),
                repo: None,
                shell: "auto".to_string(),
            },
            &f,
            &bridge,
        );
        let notices = host.take_scripts_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "error");
        assert_eq!(notices[0].1, "Could not run script");
        let body = notices[0].2.clone().unwrap_or_default();
        assert!(body.contains("repo required — pick one explicitly"));
        assert!(body.contains("candidates: /repo/a, /repo/b"));
    }

    #[test]
    fn scripts_stop_mutation_notices_and_loads_runs() {
        let (mut host, bridge) = scripts_ready_host();
        // Select an active run first so Stop is reachable.
        host.scripts_action(&bridge, "m1", "click:run-select:run-1");
        host.scripts_action(&bridge, "m1", "click:Stop:run-1");
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsMutation { op: ScriptsMutationOp::Stop { run_id }, .. } if run_id == "run-1")));
        assert_eq!(host.scripts_props("m1")["stopBusy"], json!(true));
        host.scripts_mutation_result(
            "m1",
            ScriptsMutationOp::Stop {
                run_id: "run-1".to_string(),
            },
            &frame(
                true,
                json!({
                    "contract": "herdr-plugins.projects/v1",
                    "command": "scripts stop",
                    "outcomes": [{"run": scripts_run_doc("run-1", "stopped"), "action": "stopped"}],
                    "generated_at": "2026-01-03T00:00:00Z"
                }),
            ),
            &bridge,
        );
        let notices = host.take_scripts_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].1, "Stop requested");
        assert_eq!(
            notices[0].2.as_deref(),
            Some("run-1: stopped")
        );
        assert_eq!(host.scripts_props("m1")["stopBusy"], json!(false));
        // loadRuns issued directly.
        assert!(host
            .pending
            .values()
            .any(|p| matches!(p, PendingCall::ScriptsRunsList { .. })));
    }
}
