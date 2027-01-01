//! Logical-session plugin surface state (issue #981, mutations #990) —
//! the Rust port of `src/shell/plugins/agent/sessions.ts`, the ADR-0011 consumer of
//! the `rebuildup.sessions` plugin (`herdr-plugins.session/v1`).
//!
//! Semantics ported one-to-one:
//!
//! - READS + ALLOWLISTED MUTATIONS: `capability`/`list`/`show` are
//!   always consumed; `SESSIONS_MUTATION_COMMANDS` is the local
//!   `close`/`fork` allowlist — `sessionsSupportsMutation` fails
//!   closed unless the allowlist AND the plugin's advertised
//!   `mutation_commands` ∩ `commands` all agree.
//! - `list` rows are compact summaries; full bindings/executions/
//!   external_refs come from a per-session `show` fetched lazily —
//!   the detail cache is keyed `machine\nsession_id` with its own
//!   inflight dedup.
//! - A `list` failure keeps the machine `ready` with `listError` set
//!   and the previous rows — a transient outage must not un-render
//!   the surface (same honesty rule as usage/mcp).
//! - Navigation: `herdr.agent_session:` bindings parse to the
//!   AgentSessionInfo triple and resolve against the live snapshot
//!   (agents first, panes fallback); anything unresolvable renders
//!   read-only — the logical layer never verifies native liveness.
//! - Freshness mirrors the TS store: snapshot pushes are debounced
//!   and rate-limited per machine (`SNAPSHOT_REFRESH_MIN_MS`); no
//!   polling loop.
//!
//! CPUI leg of issue #939 — pure state: document parsing, gating
//! verdicts, argv builders, the per-machine status machine, the lazy
//! `show` detail cache and the mutation plumbing. Frame issuance and
//! `plugin_call` correlation live in the view/host layer (#940).

use std::collections::{HashMap, HashSet};

use protocol_codec::{AgentSessionInfo, SessionSnapshot};
use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

/// `SNAPSHOT_REFRESH_MIN_MS` — the shared per-machine refresh throttle
/// (same value as the other plugin stores; inlined).
pub const SNAPSHOT_REFRESH_MIN_MS: u64 = 15_000;

pub const SESSIONS_PLUGIN_ID: &str = "rebuildup.sessions";
pub const SESSIONS_CONTRACT_PREFIX: &str = "herdr-plugins.session/";
/// `REQUIRED_COMMANDS` — read commands this surface requires.
pub const REQUIRED_COMMANDS: [&str; 3] = ["capability", "list", "show"];
/// `LIST_LIMIT` — `list` page size; the CLI clamps to 500.
pub const LIST_LIMIT: u64 = 500;
/// `SESSIONS_MUTATION_COMMANDS` — the safe human subset (`close` is
/// terminal + CAS-guarded, `fork` mints a child). `create`/`adopt`/
/// `bind`/`observe`/`transfer` stay agent/CLI side.
pub const SESSIONS_MUTATION_COMMANDS: [&str; 2] = ["close", "fork"];
/// `FORK_RELATIONSHIPS` — the dialog's select options, verbatim order.
pub const FORK_RELATIONSHIPS: [&str; 3] = ["fork", "branch", "continue"];

fn s(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(str::to_string)
}

fn n(value: Option<&Value>) -> Option<f64> {
    value?.as_f64()
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// `recordMap` — string-valued entries of a JSON object.
fn string_map(value: Option<&Value>) -> Vec<(String, String)> {
    let Some(obj) = value.and_then(Value::as_object) else {
        return Vec::new();
    };
    obj.iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect()
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/* ------------------------------ model --------------------------------- */

/// `SessionsUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10) plus the plugin-side `error` bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl SessionsUnavailableReason {
    /// The TS string-union word — surfaces in error text verbatim.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Disabled => "disabled",
            Self::Incompatible => "incompatible",
            Self::Unreachable => "unreachable",
            Self::Error => "error",
        }
    }
}

/// `UNAVAILABLE_LABELS` — the surface's human phrasing per reason.
pub fn unavailable_label(reason: SessionsUnavailableReason) -> &'static str {
    match reason {
        SessionsUnavailableReason::NotInstalled => "sessions plugin not installed",
        SessionsUnavailableReason::Disabled => "sessions plugin disabled",
        SessionsUnavailableReason::Incompatible => "sessions contract incompatible",
        SessionsUnavailableReason::Unreachable => "sessions host unreachable",
        SessionsUnavailableReason::Error => "sessions unavailable",
    }
}

/// `SessionsMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionsMachineStatus {
    Loading,
    Ready { contract: String, version: String },
    Unavailable {
        reason: SessionsUnavailableReason,
        detail: Option<String>,
    },
}

/// `SessionsErrorInfo` — classified list/detail failure.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionsErrorInfo {
    /// One-line reason with the plugin's recovery hint when present.
    pub summary: String,
    /// Raw plugin/bridge detail; render as secondary text, never merged.
    pub detail: Option<String>,
}

/// `SessionsMachineState`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionsMachineState {
    pub status: SessionsMachineStatus,
    /// Latest `list` summary rows; empty until the first success.
    pub sessions: Vec<SessionSummary>,
    /// Contract `total` (pre-pagination count); `None` until first fetch.
    pub total: Option<f64>,
    /// Classified failure of the last list fetch; ready stays usable.
    pub list_error: Option<SessionsErrorInfo>,
    /// A `list` round-trip has resolved at least once — `Ready` alone
    /// precedes the first rows (capability resolves before `list`).
    pub list_loaded: bool,
    /// Last successful `capability` probe; `None` until one succeeds.
    pub capability: Option<SessionsCapability>,
}

impl Default for SessionsMachineState {
    /// The TS `EMPTY` projection.
    fn default() -> Self {
        Self {
            status: SessionsMachineStatus::Loading,
            sessions: Vec::new(),
            total: None,
            list_error: None,
            list_loaded: false,
            capability: None,
        }
    }
}

/// `SessionSummary` — compact `list` row.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub status: String,
    pub revision: f64,
    pub origin: String,
    pub parent: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub bindings: f64,
    pub executions: f64,
    pub last_runtime: Option<String>,
}

/// `SessionObjective`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionObjective {
    pub refs: Vec<String>,
    pub note: Option<String>,
}

/// `SessionParent`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionParent {
    pub session_id: String,
    pub relationship: String,
}

/// `SessionNativeBinding`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionNativeBinding {
    pub binding_id: String,
    pub kind: String,
    pub session_namespace: String,
    pub session_ref: String,
    pub run_ref: Option<String>,
    pub cwd: Option<String>,
    pub first_seen_at: String,
    pub last_seen_at: String,
    pub status: String,
    pub source: String,
}

/// `SessionExternalRef`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionExternalRef {
    pub kind: String,
    pub value: String,
}

/// `SessionExecutionSurface`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionExecutionSurface {
    pub kind: String,
    /// `refs` map in document order.
    pub refs: Vec<(String, String)>,
}

/// `SessionGenerationRef`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionGenerationRef {
    pub agent_session: Option<String>,
    pub seq: Option<f64>,
}

/// `SessionExecution`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionExecution {
    pub seq: f64,
    pub observed_at: String,
    pub runtime: String,
    pub host: Option<String>,
    pub surface: SessionExecutionSurface,
    pub route: Option<String>,
    pub cwd: Option<String>,
    pub generation: Option<SessionGenerationRef>,
    pub external: Vec<SessionExternalRef>,
    pub intent: Option<String>,
    pub note: Option<String>,
}

/// `SessionDetail` — the `show` document payload (`doc.session`).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionDetail {
    pub id: String,
    pub status: String,
    pub revision: f64,
    pub origin: String,
    pub objective: SessionObjective,
    pub parent: Option<SessionParent>,
    pub bindings: Vec<SessionNativeBinding>,
    pub executions: Vec<SessionExecution>,
    pub external_refs: Vec<SessionExternalRef>,
    pub created_at: String,
    pub updated_at: String,
}

/// `SessionDetailState` — per-session `show` fetch state.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionDetailState {
    Idle,
    Loading,
    Ready { session: Box<SessionDetail> },
    Error { summary: String, detail: Option<String> },
}

/// `SessionsCapability`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionsCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub version: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
}

/* --------------------------- doc parsers ------------------------------ */

/// `contractAllowed` — foreign contracts reject; a missing contract
/// field is tolerated (the TS `undefined` arm).
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None => true,
        Some(Value::String(c)) => c.starts_with(SESSIONS_CONTRACT_PREFIX),
        Some(_) => false,
    }
}

/// `sessionsCapabilityFromDoc` — `contractOk=false` on a foreign
/// contract (never `None` — the TS parser always returns a document).
pub fn sessions_capability_from_doc(doc: &Value) -> SessionsCapability {
    let contract_ok = doc
        .get("contract")
        .and_then(Value::as_str)
        .map(|c| c.starts_with(SESSIONS_CONTRACT_PREFIX))
        .unwrap_or(false);
    SessionsCapability {
        contract_ok,
        contract: s(doc.get("contract")).unwrap_or_default(),
        version: s(doc.get("version")).unwrap_or_default(),
        commands: string_list(doc.get("commands")).into_iter().collect(),
        mutation_commands: string_list(doc.get("mutation_commands"))
            .into_iter()
            .collect(),
    }
}

fn summary_from_doc(raw: &Value) -> Option<SessionSummary> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id")).filter(|i| !i.is_empty())?;
    let status = s(raw.get("status"))?;
    let parent = raw.get("parent").and_then(Value::as_str);
    Some(SessionSummary {
        id,
        status,
        revision: n(raw.get("revision")).unwrap_or(0.0),
        origin: s(raw.get("origin")).unwrap_or_default(),
        parent: parent.filter(|p| !p.is_empty()).map(str::to_string),
        created_at: s(raw.get("created_at")).unwrap_or_default(),
        updated_at: s(raw.get("updated_at")).unwrap_or_default(),
        bindings: n(raw.get("bindings")).unwrap_or(0.0),
        executions: n(raw.get("executions")).unwrap_or(0.0),
        last_runtime: s(raw.get("last_runtime")),
    })
}

/// `sessionsListFromDoc` → summary rows + total; `None` on foreign
/// contract.
pub fn sessions_list_from_doc(doc: &Value) -> Option<(Vec<SessionSummary>, Option<f64>)> {
    if !contract_allowed(doc) {
        return None;
    }
    let sessions = doc
        .get("sessions")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(summary_from_doc).collect())
        .unwrap_or_default();
    Some((sessions, n(doc.get("total"))))
}

fn external_ref_from_doc(raw: &Value) -> Option<SessionExternalRef> {
    if !is_record(raw) {
        return None;
    }
    let kind = s(raw.get("kind"))?;
    let value = s(raw.get("value"))?;
    Some(SessionExternalRef { kind, value })
}

fn binding_from_doc(raw: &Value) -> Option<SessionNativeBinding> {
    if !is_record(raw) {
        return None;
    }
    let binding_id = s(raw.get("binding_id"))?;
    let kind = s(raw.get("kind"))?;
    let ns = s(raw.get("session_namespace"))?;
    let ref_ = s(raw.get("session_ref"))?;
    if binding_id.is_empty() || ns.is_empty() || ref_.is_empty() {
        return None;
    }
    Some(SessionNativeBinding {
        binding_id,
        kind,
        session_namespace: ns,
        session_ref: ref_,
        run_ref: s(raw.get("run_ref")),
        cwd: s(raw.get("cwd")),
        first_seen_at: s(raw.get("first_seen_at")).unwrap_or_default(),
        last_seen_at: s(raw.get("last_seen_at")).unwrap_or_default(),
        status: s(raw.get("status")).unwrap_or_default(),
        source: s(raw.get("source")).unwrap_or_default(),
    })
}

fn execution_from_doc(raw: &Value) -> Option<SessionExecution> {
    if !is_record(raw) {
        return None;
    }
    let seq = n(raw.get("seq"))?;
    let runtime = s(raw.get("runtime"))?;
    let observed_at = s(raw.get("observed_at"))?;
    let surface_raw = raw.get("surface").filter(|v| is_record(v));
    let surface_kind = surface_raw.and_then(|v| s(v.get("kind")))?;
    let generation_raw = raw.get("generation").filter(|v| is_record(v));
    let external = raw
        .get("external")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(external_ref_from_doc).collect())
        .unwrap_or_default();
    Some(SessionExecution {
        seq,
        observed_at,
        runtime,
        host: s(raw.get("host")),
        surface: SessionExecutionSurface {
            kind: surface_kind,
            refs: string_map(surface_raw.and_then(|v| v.get("refs"))),
        },
        route: s(raw.get("route")),
        cwd: s(raw.get("cwd")),
        generation: generation_raw.map(|g| SessionGenerationRef {
            agent_session: s(g.get("agent_session")),
            seq: n(g.get("seq")),
        }),
        external,
        intent: s(raw.get("intent")),
        note: s(raw.get("note")),
    })
}

fn detail_from_doc(raw: &Value) -> Option<SessionDetail> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id")).filter(|i| !i.is_empty())?;
    let status = s(raw.get("status"))?;
    let objective_raw = raw.get("objective").filter(|v| is_record(v));
    let parent_raw = raw.get("parent").filter(|v| is_record(v));
    let bindings = raw
        .get("bindings")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(binding_from_doc).collect())
        .unwrap_or_default();
    let executions = raw
        .get("executions")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(execution_from_doc).collect())
        .unwrap_or_default();
    let external_refs = raw
        .get("external_refs")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(external_ref_from_doc).collect())
        .unwrap_or_default();
    Some(SessionDetail {
        id,
        status,
        revision: n(raw.get("revision")).unwrap_or(0.0),
        origin: s(raw.get("origin")).unwrap_or_default(),
        objective: SessionObjective {
            refs: string_list(objective_raw.and_then(|v| v.get("refs"))),
            note: objective_raw.and_then(|v| s(v.get("note"))),
        },
        parent: parent_raw.map(|p| SessionParent {
            session_id: s(p.get("session_id")).unwrap_or_default(),
            relationship: s(p.get("relationship")).unwrap_or_default(),
        }),
        bindings,
        executions,
        external_refs,
        created_at: s(raw.get("created_at")).unwrap_or_default(),
        updated_at: s(raw.get("updated_at")).unwrap_or_default(),
    })
}

/// `sessionDetailFromDoc` — `show` document → full record; `None` on
/// foreign contract/malformed.
pub fn session_detail_from_doc(doc: &Value) -> Option<SessionDetail> {
    if !contract_allowed(doc) {
        return None;
    }
    detail_from_doc(doc.get("session")?)
}

/* ------------------------------ errors -------------------------------- */

/// `ClassifiedSessionsError` — the `classifySessionsError` verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedSessionsError {
    pub reason: SessionsUnavailableReason,
    pub detail: String,
}

/// `classifySessionsError` — boundary codes map via the shared table;
/// everything else is `error` with the plugin's own detail — sessions-
/// v1 `kind` values stay `error` with verbatim wording.
pub fn classify_sessions_error(code: Option<&str>, detail: &str) -> ClassifiedSessionsError {
    let reason = match code.and_then(plugin_boundary_reason) {
        Some(PluginBoundaryReason::NotInstalled) => SessionsUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => SessionsUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => SessionsUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => SessionsUnavailableReason::Unreachable,
        None => SessionsUnavailableReason::Error,
    };
    ClassifiedSessionsError {
        reason,
        detail: detail.to_string(),
    }
}

/// `describeSessionsError` — section-facing error text: short label +
/// verbatim detail.
pub fn describe_sessions_error(classified: &ClassifiedSessionsError) -> SessionsErrorInfo {
    const LABELS: [(&str, &str); 5] = [
        ("not_installed", "plugin not installed"),
        ("disabled", "plugin disabled"),
        ("incompatible", "contract incompatible"),
        ("unreachable", "host unreachable"),
        ("error", "request failed"),
    ];
    SessionsErrorInfo {
        summary: LABELS
            .iter()
            .find(|(k, _)| *k == classified.reason.as_str())
            .map(|(_, v)| v.to_string())
            .unwrap_or_else(|| "request failed".to_string()),
        detail: if classified.detail.is_empty() {
            None
        } else {
            Some(classified.detail.clone())
        },
    }
}

/* ------------------------------ gating -------------------------------- */

/// `sessionsSupports` — `None` cap = probing, `Some(None)` =
/// unsupported (the TS `undefined`/`null` tri-state flattened like
/// the other plugin stores).
pub type CapabilityLookup<'a> = Option<Option<&'a SessionsCapability>>;

pub fn sessions_supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `sessionsSupportsMutation` — the local allowlist ∩ advertised
/// `mutation_commands` ∩ `commands`; fails closed on older plugin
/// builds.
pub fn sessions_supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => {
            if !SESSIONS_MUTATION_COMMANDS.contains(&command) {
                return Some(false);
            }
            Some(cap.mutation_commands.contains(command) && cap.commands.contains(command))
        }
    }
}

/* ------------------------- navigation helpers ------------------------ */

const HERDR_AGENT_SESSION_PREFIX: &str = "herdr.agent_session:";

/// `herdrAgentSessionFromBinding` — parse a `herdr.agent_session:`
/// binding into the AgentSessionInfo triple. `session_ref` is the
/// adopt-time composite `agent:kind:value`; `value` may itself contain
/// colons, so only the first two separators split. `None` for
/// non-herdr namespaces or malformed refs.
pub fn herdr_agent_session_from_binding(
    binding: &SessionNativeBinding,
) -> Option<AgentSessionInfo> {
    if !binding.session_namespace.starts_with(HERDR_AGENT_SESSION_PREFIX) {
        return None;
    }
    let reference = binding.session_ref.as_str();
    let first = reference.find(':')?;
    if first == 0 {
        return None;
    }
    let second = reference[first + 1..].find(':').map(|i| i + first + 1)?;
    if second <= first + 1 || second == reference.len() - 1 {
        return None;
    }
    Some(AgentSessionInfo {
        agent: Some(reference[..first].to_string()),
        kind: Some(reference[first + 1..second].to_string()),
        source: Some("agent_session".to_string()),
        value: Some(reference[second + 1..].to_string()),
        ..Default::default()
    })
}

fn same_agent_session(a: Option<&AgentSessionInfo>, b: &AgentSessionInfo) -> bool {
    let Some(a) = a else { return false };
    a.agent == b.agent && a.kind == b.kind && a.value == b.value
}

/// `SessionBindingTarget` — resolved live snapshot target.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionBindingTarget {
    pub machine: String,
    pub workspace_id: String,
    pub tab_id: Option<String>,
    pub pane_id: String,
    pub agent_session: AgentSessionInfo,
}

/// `resolveSessionBindingTarget` — agents first (AgentInfo carries
/// workspace/tab/pane), then panes as fallback. `None` when the native
/// session is gone or never was on this host — never fabricates.
pub fn resolve_session_binding_target(
    machine: &str,
    binding: &SessionNativeBinding,
    snapshot: Option<&SessionSnapshot>,
) -> Option<SessionBindingTarget> {
    let agent_session = herdr_agent_session_from_binding(binding)?;
    let snapshot = snapshot?;
    for agent in snapshot.agents.iter().flatten() {
        if same_agent_session(agent.agent_session.as_ref(), &agent_session) {
            return Some(SessionBindingTarget {
                machine: machine.to_string(),
                workspace_id: agent.workspace_id.clone().unwrap_or_default(),
                tab_id: agent.tab_id.clone(),
                pane_id: agent.pane_id.clone().unwrap_or_default(),
                agent_session,
            });
        }
    }
    for pane in snapshot.panes.iter().flatten() {
        if same_agent_session(pane.agent_session.as_ref(), &agent_session) {
            return Some(SessionBindingTarget {
                machine: machine.to_string(),
                workspace_id: pane.workspace_id.clone().unwrap_or_default(),
                tab_id: pane.tab_id.clone(),
                pane_id: pane.pane_id.clone().unwrap_or_default(),
                agent_session,
            });
        }
    }
    None
}

/* ------------------------------ argv builders (pure) ----------------- */

/// `sessionsListArgs` tail — `--limit N [--status S]`. The command
/// word travels in `plugin_call`'s `command` field, not `args` (the
/// TS helper returns the full tail including `list`; the wire request
/// splits it, so the port drops it here).
pub fn sessions_list_args(status: Option<&str>, limit: u64) -> Vec<String> {
    let mut args = vec!["--limit".to_string(), limit.to_string()];
    if let Some(status) = status.filter(|s| !s.is_empty()) {
        args.push("--status".to_string());
        args.push(status.to_string());
    }
    args
}

/// `sessionShowArgs` tail — `<session-id>` (command travels separately).
pub fn session_show_args(session_id: &str) -> Vec<String> {
    vec![session_id.to_string()]
}

/// `sessionsCloseArgs` tail — `<session-id> --expected-revision N
/// [--note TEXT]` — CAS-guarded (command travels separately).
pub fn sessions_close_args(
    session_id: &str,
    expected_revision: f64,
    note: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        session_id.to_string(),
        "--expected-revision".to_string(),
        expected_revision.to_string(),
    ];
    if let Some(note) = note.filter(|n| !n.is_empty()) {
        args.push("--note".to_string());
        args.push(note.to_string());
    }
    args
}

/// `sessionsForkArgs` tail — `<parent-id> [--relationship R]
/// [--note TEXT]` — mints a child (command travels separately).
pub fn sessions_fork_args(
    parent_id: &str,
    relationship: Option<&str>,
    note: Option<&str>,
) -> Vec<String> {
    let mut args = vec![parent_id.to_string()];
    if let Some(relationship) = relationship.filter(|r| !r.is_empty()) {
        args.push("--relationship".to_string());
        args.push(relationship.to_string());
    }
    if let Some(note) = note.filter(|n| !n.is_empty()) {
        args.push("--note".to_string());
        args.push(note.to_string());
    }
    args
}

/* ------------------------------ store --------------------------------- */

/// `SessionsStore` — the per-machine projection map plus the refresh
/// dedup the TS `inflight`/`lastRefreshAt` maps provide, and the lazy
/// `show` detail cache keyed `machine\nsession_id`.
#[derive(Debug, Default)]
pub struct SessionsStore {
    states: HashMap<String, SessionsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
    /// `details` — lazy `show` cache keyed `machine\nsession_id`.
    details: HashMap<String, SessionDetailState>,
    /// `detailInflight` — `show` fetch dedup per key.
    detail_inflight: HashSet<String>,
}

fn detail_key(machine: &str, session_id: &str) -> String {
    format!("{machine}\n{session_id}")
}

impl SessionsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getSessionsState` — `None` is the TS `EMPTY` projection
    /// (`{kind:"loading"}`).
    pub fn state(&self, machine: &str) -> Option<&SessionsMachineState> {
        self.states.get(machine)
    }

    /// `getSessionDetail` — `None` is the TS `DETAIL_IDLE`.
    pub fn detail(&self, machine: &str, session_id: &str) -> Option<&SessionDetailState> {
        self.details.get(&detail_key(machine, session_id))
    }

    /// All cached `show` entries for `machine` — `(session_id, state)`
    /// pairs for props assembly (the TS `details` map filtered by
    /// machine prefix).
    pub fn machine_details(&self, machine: &str) -> Vec<(&str, &SessionDetailState)> {
        let prefix = format!("{machine}\n");
        self.details
            .iter()
            .filter_map(|(k, v)| {
                k.strip_prefix(&prefix)
                    .map(|id| (id, v))
            })
            .collect()
    }

    /// A refresh chain is in flight for `machine` — the TS `inflight`
    /// dedup slot; props use it for the surface `refreshing` flag.
    pub fn is_refreshing(&self, machine: &str) -> bool {
        self.inflight.contains(machine)
    }

    /// The snapshot-push throttle: a refresh may start when none ran
    /// in the last `SNAPSHOT_REFRESH_MIN_MS`.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        self.last_refresh_at
            .get(machine)
            .map(|t| now_ms.saturating_sub(*t) >= SNAPSHOT_REFRESH_MIN_MS)
            .unwrap_or(true)
    }

    /// `refreshSessions` step 0 — the TS inflight dedup plus the
    /// "reset to loading unless already ready" transition. Returns
    /// `false` when a refresh is in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let was_ready = matches!(
            self.states.get(machine).map(|s| &s.status),
            Some(SessionsMachineStatus::Ready { .. })
        );
        if !was_ready {
            self.states.insert(machine.to_string(), SessionsMachineState::default());
        }
        true
    }

    /// Refresh settled — release the inflight slot.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    /// `setState(unavailable …)` — a boundary/plugin-list verdict; the
    /// TS store carries `sessions: []`, `total: null`, `listError:
    /// null`, `capability: null` on every unavailable path.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: SessionsUnavailableReason,
        detail: Option<String>,
    ) {
        self.states.insert(
            machine.to_string(),
            SessionsMachineState {
                status: SessionsMachineStatus::Unavailable { reason, detail },
                sessions: Vec::new(),
                total: None,
                list_error: None,
                list_loaded: false,
                capability: None,
            },
        );
    }

    /// The outer `catch` of `refreshSessions` — `unavailable` with the
    /// classified reason/detail.
    pub fn apply_refresh_failed(&mut self, machine: &str, classified: &ClassifiedSessionsError) {
        self.apply_unavailable(
            machine,
            classified.reason,
            Some(classified.detail.clone()),
        );
    }

    /// `setState(ready …)` after `capabilityOk` — keeps the previous
    /// rows/total when the machine was already ready, exactly like the
    /// TS `keepSessions`/`previous.total` arms.
    pub fn apply_ready(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        capability: SessionsCapability,
    ) {
        let previous = self.states.get(machine);
        let was_ready = matches!(previous.map(|s| &s.status), Some(SessionsMachineStatus::Ready { .. }));
        self.states.insert(
            machine.to_string(),
            SessionsMachineState {
                status: SessionsMachineStatus::Ready { contract, version },
                sessions: if was_ready {
                    previous.map(|s| s.sessions.clone()).unwrap_or_default()
                } else {
                    Vec::new()
                },
                total: if was_ready {
                    previous.and_then(|s| s.total)
                } else {
                    None
                },
                list_error: None,
                list_loaded: previous.map(|s| s.list_loaded).unwrap_or(false),
                capability: Some(capability),
            },
        );
    }

    /// The `list` success arm — parsed rows + contract total; the
    /// status falls back to the current status or the fresh ready
    /// verdict (the TS `current?.status ?? ready` arm).
    pub fn apply_list_ok(
        &mut self,
        machine: &str,
        sessions: Vec<SessionSummary>,
        total: Option<f64>,
        fallback_contract: &str,
        fallback_version: &str,
    ) {
        let current = self.states.get(machine);
        let status = current
            .map(|s| s.status.clone())
            .unwrap_or_else(|| SessionsMachineStatus::Ready {
                contract: fallback_contract.to_string(),
                version: fallback_version.to_string(),
            });
        let capability = current.and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            SessionsMachineState {
                status,
                sessions,
                total,
                list_error: None,
                list_loaded: true,
                capability,
            },
        );
    }

    /// The `list` failure arms — `ready` stays usable with
    /// `listError` set; `sessions`/`total` keep their previous values
    /// (the TS `current?.sessions ?? keepSessions` arm). `malformed`
    /// is the TS `{summary:"request failed", detail:"malformed list
    /// document"}` literal; otherwise the classified description.
    pub fn apply_list_error(
        &mut self,
        machine: &str,
        error: SessionsErrorInfo,
        fallback_contract: &str,
        fallback_version: &str,
    ) {
        let current = self.states.get(machine);
        let status = current
            .map(|s| s.status.clone())
            .unwrap_or_else(|| SessionsMachineStatus::Ready {
                contract: fallback_contract.to_string(),
                version: fallback_version.to_string(),
            });
        self.states.insert(
            machine.to_string(),
            SessionsMachineState {
                status,
                sessions: current.map(|s| s.sessions.clone()).unwrap_or_default(),
                total: current.and_then(|s| s.total),
                list_error: Some(error),
                list_loaded: true,
                capability: current.and_then(|s| s.capability.clone()),
            },
        );
    }

    /// The malformed-`list`-document literal the TS store writes.
    pub fn malformed_list_error() -> SessionsErrorInfo {
        SessionsErrorInfo {
            summary: "request failed".to_string(),
            detail: Some("malformed list document".to_string()),
        }
    }

    /// Drop machines that left the machine list (the TS `onMachines`
    /// prune) plus their detail entries.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
        self.last_refresh_at.retain(|m, _| keep.contains(m));
        self.details.retain(|k, _| {
            k.split_once('\n')
                .map(|(m, _)| keep.contains(m))
                .unwrap_or(false)
        });
        self.detail_inflight.retain(|k| {
            k.split_once('\n')
                .map(|(m, _)| keep.contains(m))
                .unwrap_or(false)
        });
    }

    /* ---- lazy `show` detail cache (the TS `details` map) ---- */

    /// `fetchSessionDetail` step 0 — set `loading` unless the entry is
    /// already `ready`/`error`; returns `false` when a fetch is in
    /// flight for the key.
    pub fn begin_detail(&mut self, machine: &str, session_id: &str) -> bool {
        let key = detail_key(machine, session_id);
        if !self.detail_inflight.insert(key.clone()) {
            return false;
        }
        let current = self.details.get(&key);
        let terminal = matches!(
            current,
            Some(SessionDetailState::Ready { .. }) | Some(SessionDetailState::Error { .. })
        );
        if !terminal {
            self.details.insert(key, SessionDetailState::Loading);
        }
        true
    }

    /// Detail fetch settled — release the inflight slot.
    pub fn end_detail(&mut self, machine: &str, session_id: &str) {
        self.detail_inflight.remove(&detail_key(machine, session_id));
    }

    /// Store a `show` verdict — `ready` with the parsed session or
    /// `error` with the classified description.
    pub fn set_detail(&mut self, machine: &str, session_id: &str, state: SessionDetailState) {
        self.details
            .insert(detail_key(machine, session_id), state);
    }

    /// `invalidateSessionDetail` — drop a cached detail so the next
    /// expand refetches fresh state (CAS-conflict recovery).
    pub fn invalidate_detail(&mut self, machine: &str, session_id: &str) {
        self.details.remove(&detail_key(machine, session_id));
    }

    /// The malformed-`show`-document literal the TS store writes.
    pub fn malformed_show_error() -> SessionDetailState {
        SessionDetailState::Error {
            summary: "request failed".to_string(),
            detail: Some("malformed show document".to_string()),
        }
    }
}

/* ------------------------- dialog view state --------------------------- */

/// The dialog owns the revision the user reviewed, not a pointer into
/// the changing list/detail cache. `None` relationship means Close.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SessionsDialog {
    pub machine: String,
    pub session_id: String,
    pub revision: f64,
    pub relationship: Option<String>,
    pub note: String,
    pub error: Option<String>,
    pub stage: SessionStage,
    pub pending: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SessionStage {
    Edit,
    /// No writes until a newer `show` is displayed for explicit review.
    Reload,
    Review,
    Closed,
    /// Mutation acknowledged. Only reads are legal from here on.
    Verify(String),
    Unverified,
}

impl SessionsDialog {
    pub fn command(&self) -> &'static str {
        if self.relationship.is_some() {
            "fork"
        } else {
            "close"
        }
    }

    pub fn editable(&self) -> bool {
        self.pending.is_none() && matches!(self.stage, SessionStage::Edit | SessionStage::Review)
    }

    pub fn conflict(&self) -> bool {
        matches!(
            self.stage,
            SessionStage::Reload | SessionStage::Review | SessionStage::Closed
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    const CONTRACT: &str = "herdr-plugins.session/v1";

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "version": "0.1.0",
            "commands": ["capability", "list", "show", "close", "fork"],
            "mutation_commands": ["close", "fork"],
        })
    }

    fn summary_doc() -> Value {
        json!({
            "id": "ses_01J5XKQ8Z3N4P6R7S8T9V0W1X2",
            "status": "active",
            "revision": 4,
            "origin": "adopt",
            "parent": null,
            "created_at": "2026-02-01T00:00:00.000Z",
            "updated_at": "2026-02-10T12:30:00.000Z",
            "bindings": 2,
            "executions": 3,
            "last_runtime": "herdr",
        })
    }

    #[test]
    fn constants_match_the_pinned_contract() {
        assert_eq!(SESSIONS_PLUGIN_ID, "rebuildup.sessions");
        assert_eq!(SESSIONS_CONTRACT_PREFIX, "herdr-plugins.session/");
        assert_eq!(REQUIRED_COMMANDS, ["capability", "list", "show"]);
        assert_eq!(SESSIONS_MUTATION_COMMANDS, ["close", "fork"]);
        assert_eq!(LIST_LIMIT, 500);
    }

    #[test]
    fn capability_parses_commands_and_mutation_commands() {
        let cap = sessions_capability_from_doc(&capability_doc());
        assert!(cap.contract_ok);
        assert_eq!(cap.contract, CONTRACT);
        assert_eq!(cap.version, "0.1.0");
        assert!(cap.commands.contains("show"));
        assert!(cap.mutation_commands.contains("fork"));
        // Foreign contract → contractOk false but the doc still parses.
        let foreign = sessions_capability_from_doc(
            &json!({"contract": "herdr-plugins.secrets/v1", "commands": ["list"]}),
        );
        assert!(!foreign.contract_ok);
        assert!(foreign.commands.contains("list"));
    }

    #[test]
    fn list_parser_reads_summaries_and_total() {
        let doc = json!({
            "contract": CONTRACT,
            "sessions": [summary_doc(), {"id": "", "status": "x"}, "junk"],
            "total": 7,
        });
        let (sessions, total) = sessions_list_from_doc(&doc).expect("list parses");
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "ses_01J5XKQ8Z3N4P6R7S8T9V0W1X2");
        assert_eq!(sessions[0].status, "active");
        assert_eq!(sessions[0].revision, 4.0);
        assert_eq!(sessions[0].bindings, 2.0);
        assert_eq!(sessions[0].executions, 3.0);
        assert_eq!(sessions[0].last_runtime.as_deref(), Some("herdr"));
        assert_eq!(total, Some(7.0));
        // Foreign contract rejects.
        assert!(sessions_list_from_doc(
            &json!({"contract": "other/v9", "sessions": []})
        )
        .is_none());
    }

    #[test]
    fn detail_parser_reads_bindings_executions_refs() {
        let doc = json!({
            "contract": CONTRACT,
            "session": {
                "id": "ses_1",
                "status": "active",
                "revision": 2,
                "origin": "create",
                "objective": {"refs": ["r1"], "note": "why"},
                "parent": {"session_id": "ses_0", "relationship": "fork"},
                "bindings": [{
                    "binding_id": "b1",
                    "kind": "agent",
                    "session_namespace": "herdr.agent_session:",
                    "session_ref": "claude:id:sess-1",
                    "run_ref": null,
                    "cwd": "/repo",
                    "first_seen_at": "2026-01-01T00:00:00Z",
                    "last_seen_at": "2026-01-02T00:00:00Z",
                    "status": "active",
                    "source": "adopt",
                }],
                "executions": [{
                    "seq": 1,
                    "observed_at": "2026-01-03T00:00:00Z",
                    "runtime": "herdr",
                    "host": "macbook",
                    "surface": {"kind": "pane", "refs": {"pane_id": "w1:p1"}},
                    "route": null,
                    "cwd": null,
                    "generation": {"agent_session": "sess-1", "seq": 3},
                    "external": [{"kind": "url", "value": "https://x"}],
                    "intent": null,
                    "note": null,
                }],
                "external_refs": [{"kind": "issue", "value": "#42"}],
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-04T00:00:00Z",
            },
        });
        let detail = session_detail_from_doc(&doc).expect("detail parses");
        assert_eq!(detail.id, "ses_1");
        assert_eq!(detail.objective.refs, vec!["r1"]);
        assert_eq!(detail.objective.note.as_deref(), Some("why"));
        let parent = detail.parent.as_ref().expect("parent");
        assert_eq!(parent.session_id, "ses_0");
        assert_eq!(parent.relationship, "fork");
        assert_eq!(detail.bindings.len(), 1);
        assert_eq!(detail.bindings[0].session_namespace, "herdr.agent_session:");
        assert_eq!(detail.executions.len(), 1);
        assert_eq!(detail.executions[0].seq, 1.0);
        assert_eq!(
            detail.executions[0].surface.refs,
            vec![("pane_id".to_string(), "w1:p1".to_string())]
        );
        assert_eq!(detail.external_refs[0].value, "#42");
        // Missing surface.kind rejects the execution row.
        let bad = json!({
            "contract": CONTRACT,
            "session": {"id": "x", "status": "active",
                "executions": [{"seq": 1, "runtime": "r", "observed_at": "t", "surface": {}}]},
        });
        let d = session_detail_from_doc(&bad).expect("detail parses");
        assert!(d.executions.is_empty());
    }

    #[test]
    fn error_classification_maps_boundary_codes() {
        let cases = [
            (Some("plugin_not_installed"), SessionsUnavailableReason::NotInstalled),
            (Some("plugin_disabled"), SessionsUnavailableReason::Disabled),
            (Some("plugin_incompatible"), SessionsUnavailableReason::Incompatible),
            (Some("plugin_timeout"), SessionsUnavailableReason::Unreachable),
        ];
        for (code, reason) in cases {
            let classified = classify_sessions_error(code, "detail");
            assert_eq!(classified.reason, reason, "{code:?}");
        }
        // sessions-v1 kind errors stay `error` with verbatim detail.
        let classified = classify_sessions_error(Some("stale_revision"), "rev moved");
        assert_eq!(classified.reason, SessionsUnavailableReason::Error);
        assert_eq!(classified.detail, "rev moved");
        let info = describe_sessions_error(&classified);
        assert_eq!(info.summary, "request failed");
        assert_eq!(info.detail.as_deref(), Some("rev moved"));
    }

    #[test]
    fn gating_tri_state_and_mutation_allowlist() {
        let cap = sessions_capability_from_doc(&capability_doc());
        assert_eq!(sessions_supports(None, "list"), None);
        assert_eq!(sessions_supports(Some(None), "list"), Some(false));
        assert_eq!(sessions_supports(Some(Some(&cap)), "list"), Some(true));
        assert_eq!(sessions_supports(Some(Some(&cap)), "nope"), Some(false));
        // close/fork are allowlisted and advertised → true.
        assert_eq!(
            sessions_supports_mutation(Some(Some(&cap)), "close"),
            Some(true)
        );
        assert_eq!(
            sessions_supports_mutation(Some(Some(&cap)), "fork"),
            Some(true)
        );
        // Non-allowlisted commands fail closed even when advertised.
        let mut doc = capability_doc();
        doc["commands"] = json!(["capability", "list", "show", "create"]);
        doc["mutation_commands"] = json!(["create", "close"]);
        let cap2 = sessions_capability_from_doc(&doc);
        assert_eq!(
            sessions_supports_mutation(Some(Some(&cap2)), "create"),
            Some(false)
        );
        // Advertised command missing from commands fails closed.
        let mut doc = capability_doc();
        doc["commands"] = json!(["capability", "list", "show"]);
        let cap3 = sessions_capability_from_doc(&doc);
        assert_eq!(
            sessions_supports_mutation(Some(Some(&cap3)), "close"),
            Some(false)
        );
        // Old plugin without mutation_commands fails closed.
        let mut doc = capability_doc();
        doc.as_object_mut().unwrap().remove("mutation_commands");
        let cap4 = sessions_capability_from_doc(&doc);
        assert_eq!(
            sessions_supports_mutation(Some(Some(&cap4)), "close"),
            Some(false)
        );
    }

    #[test]
    fn herdr_binding_parses_triple_and_rejects_foreign() {
        let binding = SessionNativeBinding {
            binding_id: "b1".into(),
            kind: "agent".into(),
            session_namespace: "herdr.agent_session:".into(),
            session_ref: "claude:id:sess:with:colons".into(),
            run_ref: None,
            cwd: None,
            first_seen_at: String::new(),
            last_seen_at: String::new(),
            status: "active".into(),
            source: "adopt".into(),
        };
        let parsed = herdr_agent_session_from_binding(&binding).expect("parses");
        assert_eq!(parsed.agent.as_deref(), Some("claude"));
        assert_eq!(parsed.kind.as_deref(), Some("id"));
        assert_eq!(parsed.value.as_deref(), Some("sess:with:colons"));
        assert_eq!(parsed.source.as_deref(), Some("agent_session"));
        // Foreign namespace and malformed refs reject.
        let mut foreign = binding.clone();
        foreign.session_namespace = "other.ns:".into();
        assert!(herdr_agent_session_from_binding(&foreign).is_none());
        let mut malformed = binding.clone();
        malformed.session_ref = "claude".into();
        assert!(herdr_agent_session_from_binding(&malformed).is_none());
        let mut trailing = binding.clone();
        trailing.session_ref = "claude:id:".into();
        assert!(herdr_agent_session_from_binding(&trailing).is_none());
    }

    #[test]
    fn binding_target_resolves_agents_then_panes() {
        use protocol_codec::{AgentInfo, PaneInfo};
        let binding = SessionNativeBinding {
            binding_id: "b1".into(),
            kind: "agent".into(),
            session_namespace: "herdr.agent_session:".into(),
            session_ref: "claude:id:sess-1".into(),
            run_ref: None,
            cwd: None,
            first_seen_at: String::new(),
            last_seen_at: String::new(),
            status: "active".into(),
            source: "adopt".into(),
        };
        let session = AgentSessionInfo {
            agent: Some("claude".into()),
            kind: Some("id".into()),
            source: Some("agent_session".into()),
            value: Some("sess-1".into()),
            ..Default::default()
        };
        let snapshot = SessionSnapshot {
            agents: Some(vec![AgentInfo {
                agent_session: Some(session.clone()),
                workspace_id: Some("w1".into()),
                tab_id: Some("t1".into()),
                pane_id: Some("w1:p1".into()),
                ..Default::default()
            }]),
            panes: Some(vec![PaneInfo {
                agent_session: Some(session.clone()),
                workspace_id: Some("w2".into()),
                tab_id: Some("t2".into()),
                pane_id: Some("w2:p2".into()),
                ..Default::default()
            }]),
            ..Default::default()
        };
        let target = resolve_session_binding_target("macbook", &binding, Some(&snapshot))
            .expect("agent match wins");
        assert_eq!(target.workspace_id, "w1");
        assert_eq!(target.tab_id.as_deref(), Some("t1"));
        assert_eq!(target.pane_id, "w1:p1");
        // No agents → pane fallback.
        let snapshot = SessionSnapshot {
            panes: snapshot.panes.clone(),
            ..Default::default()
        };
        let target = resolve_session_binding_target("macbook", &binding, Some(&snapshot))
            .expect("pane fallback");
        assert_eq!(target.pane_id, "w2:p2");
        // No snapshot / no match → None, never fabricated.
        assert!(resolve_session_binding_target("macbook", &binding, None).is_none());
        assert!(
            resolve_session_binding_target("macbook", &binding, Some(&SessionSnapshot::default()))
                .is_none()
        );
    }

    #[test]
    fn argv_builders_emit_contract_flags() {
        assert_eq!(
            sessions_list_args(None, LIST_LIMIT),
            vec!["--limit", "500"]
        );
        assert_eq!(
            sessions_list_args(Some("active"), 10),
            vec!["--limit", "10", "--status", "active"]
        );
        assert_eq!(session_show_args("ses_1"), vec!["ses_1"]);
        assert_eq!(
            sessions_close_args("ses_1", 4.0, Some("done")),
            vec!["ses_1", "--expected-revision", "4", "--note", "done"]
        );
        assert_eq!(
            sessions_close_args("ses_1", 4.0, None),
            vec!["ses_1", "--expected-revision", "4"]
        );
        assert_eq!(
            sessions_fork_args("ses_1", Some("branch"), Some("wip")),
            vec!["ses_1", "--relationship", "branch", "--note", "wip"]
        );
        assert_eq!(sessions_fork_args("ses_1", None, None), vec!["ses_1"]);
    }

    #[test]
    fn store_refresh_flow_keeps_rows_on_list_error() {
        let mut store = SessionsStore::new();
        let cap = sessions_capability_from_doc(&capability_doc());
        store.apply_ready("m1", CONTRACT.into(), "0.1.0".into(), cap);
        let (sessions, total) = sessions_list_from_doc(&json!({
            "contract": CONTRACT,
            "sessions": [summary_doc()],
            "total": 1,
        }))
        .unwrap();
        store.apply_list_ok("m1", sessions, total, CONTRACT, "0.1.0");
        // List error keeps ready + rows + sets listError.
        store.apply_list_error(
            "m1",
            SessionsErrorInfo {
                summary: "request failed".into(),
                detail: Some("timed out".into()),
            },
            CONTRACT,
            "0.1.0",
        );
        let state = store.state("m1").expect("state");
        assert!(matches!(state.status, SessionsMachineStatus::Ready { .. }));
        assert_eq!(state.sessions.len(), 1);
        assert_eq!(state.total, Some(1.0));
        assert_eq!(
            state.list_error.as_ref().map(|e| e.detail.as_deref()),
            Some(Some("timed out"))
        );
        // Unavailable clears everything.
        store.apply_unavailable("m1", SessionsUnavailableReason::NotInstalled, None);
        let state = store.state("m1").expect("state");
        assert!(matches!(
            state.status,
            SessionsMachineStatus::Unavailable {
                reason: SessionsUnavailableReason::NotInstalled,
                ..
            }
        ));
        assert!(state.sessions.is_empty());
        assert!(state.capability.is_none());
    }

    #[test]
    fn store_begin_refresh_dedups_and_resets_loading() {
        let mut store = SessionsStore::new();
        assert!(store.begin_refresh("m1", 0));
        assert!(!store.begin_refresh("m1", 1));
        store.end_refresh("m1");
        // A ready machine is NOT reset to loading by a refresh begin.
        let cap = sessions_capability_from_doc(&capability_doc());
        store.apply_ready("m2", CONTRACT.into(), "0.1.0".into(), cap);
        assert!(store.begin_refresh("m2", 2));
        assert!(matches!(
            store.state("m2").map(|s| &s.status),
            Some(SessionsMachineStatus::Ready { .. })
        ));
        store.end_refresh("m2");
    }

    #[test]
    fn store_detail_cache_dedups_and_invalidates() {
        let mut store = SessionsStore::new();
        assert!(store.begin_detail("m1", "ses_1"));
        assert!(!store.begin_detail("m1", "ses_1")); // in-flight dedup
        store.end_detail("m1", "ses_1");
        // terminal states are not reset to loading on re-begin.
        store.set_detail(
            "m1",
            "ses_1",
            SessionDetailState::Error {
                summary: "request failed".into(),
                detail: None,
            },
        );
        assert!(store.begin_detail("m1", "ses_1"));
        assert!(matches!(
            store.detail("m1", "ses_1"),
            Some(SessionDetailState::Error { .. })
        ));
        store.end_detail("m1", "ses_1");
        store.invalidate_detail("m1", "ses_1");
        assert!(store.detail("m1", "ses_1").is_none());
    }

    #[test]
    fn store_prune_drops_unknown_machines_and_details() {
        let mut store = SessionsStore::new();
        let cap = sessions_capability_from_doc(&capability_doc());
        store.apply_ready("m1", CONTRACT.into(), "0.1.0".into(), cap.clone());
        store.apply_ready("m2", CONTRACT.into(), "0.1.0".into(), cap);
        store.set_detail("m2", "ses_9", SessionDetailState::Loading);
        let keep: HashSet<String> = ["m1".to_string()].into_iter().collect();
        store.prune(&keep);
        assert!(store.state("m2").is_none());
        assert!(store.detail("m2", "ses_9").is_none());
        assert!(store.state("m1").is_some());
    }

    #[test]
    fn refresh_due_throttles_within_window() {
        let mut store = SessionsStore::new();
        assert!(store.refresh_due("m1", 0));
        store.begin_refresh("m1", 1_000);
        store.end_refresh("m1");
        assert!(!store.refresh_due("m1", 5_000));
        assert!(store.refresh_due("m1", 1_000 + SNAPSHOT_REFRESH_MIN_MS));
    }
}
