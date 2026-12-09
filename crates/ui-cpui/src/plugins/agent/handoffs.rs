//! Handoff plugin surface state (issue #716) — the Rust port of
//! `src/shell/plugins/agent/handoffs.ts`, the ADR-0011 consumer of the
//! `rebuildup.handoff` plugin (`herdr-plugins.handoff/v1` pinned at
//! rebuildup/hoxay-plugins@d23205af, v0.9.0 — v1 stable since plugin
//! v0.6.0).
//!
//! Semantics ported one-to-one:
//!
//! - Defensive document projections: data documents (`list`,
//!   `status`, `resume-info`, mutation results) allow an absent
//!   `contract` key but reject a foreign contract prefix; the
//!   `capability` document requires the prefix outright. Malformed
//!   entries are skipped, never fabricated; the payload-ref union is
//!   flattened with unknown future `kind`s kept verbatim.
//! - argv builders reproduce the pinned `cli.ts parseArgs` shapes:
//!   `status` always carries `--no-reconcile` (the read surface never
//!   writes), `--remote` is execute-only, `delegate` validates
//!   `--strategy` against `HANDOFF_STRATEGIES`, `create` is never
//!   emitted.
//! - Mutation gating is the local `HANDOFF_MUTATION_COMMANDS`
//!   allowlist intersected with advertised `commands`, plus
//!   `mutation_commands` membership when the plugin advertises that
//!   field (plugin ≥ v0.7.0; the pinned v0.9.0 build predates it and
//!   falls back to the allowlist + `commands` check).
//! - Error classification maps bridge `plugin_*` codes through the
//!   shared boundary table (`git::plugin_boundary_reason`); every
//!   other code stays a plugin-side `error` with verbatim detail.
//!   The structured `error.hint` rides `ApiError.fields` verbatim.
//! - `list` is the eager read (`--limit 500`, the contract maximum);
//!   a list failure keeps the machine `ready` with `list_error` set —
//!   `status`/`resume-info` may still work. `status`/`resume-info`
//!   are pure surface fetches, never cached store-side.
//!
//! Like [`crate::usage::UsageStore`] this module is pure state:
//! document parsing, argv construction, gating verdicts, the
//! per-machine status machine and the dialog view state. Frame
//! issuance and `rpc_result` correlation live in the view layer
//! (the dialog suite), which is also where the TS store's
//! snapshot-push refresh triggers land.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

pub const HANDOFF_PLUGIN_ID: &str = "rebuildup.handoff";
pub const HANDOFF_CONTRACT_PREFIX: &str = "herdr-plugins.handoff/";
/// Read commands the surface requires.
pub const REQUIRED_COMMANDS: [&str; 3] = ["list", "status", "resume-info"];
/// Mutation commands this surface may invoke (issue #451). `create`
/// stays out of scope — records are authored by agents via CLI/MCP.
pub const HANDOFF_MUTATION_COMMANDS: [&str; 3] = ["execute", "delegate", "merge-back"];
/// `strategy` values `create`/`delegate` accept (contract field
/// semantics).
pub const HANDOFF_STRATEGIES: [&str; 4] = [
    "native_resume",
    "portable_context",
    "checkpoint_ref",
    "manual",
];
/// `MUTATION_TIMEOUT_MS` — execute/delegate/merge-back run the full
/// execute pipeline plugin-side and can far exceed the bridge
/// default.
pub const MUTATION_TIMEOUT_MS: u64 = 120_000;

/* ------------------------------ model --------------------------------- */

/// `HandoffUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10) plus the plugin-side `error` bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl HandoffUnavailableReason {
    /// The TS string-union word (`not_installed`, …) — surfaces in
    /// `list_error`/error text verbatim.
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
pub fn unavailable_label(reason: HandoffUnavailableReason) -> &'static str {
    match reason {
        HandoffUnavailableReason::NotInstalled => "handoff plugin not installed",
        HandoffUnavailableReason::Disabled => "handoff plugin disabled",
        HandoffUnavailableReason::Incompatible => "handoff contract incompatible",
        HandoffUnavailableReason::Unreachable => "handoff host unreachable",
        HandoffUnavailableReason::Error => "handoffs unavailable",
    }
}

/// `HandoffMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum HandoffMachineStatus {
    Loading,
    Ready { contract: String, version: String },
    Unavailable {
        reason: HandoffUnavailableReason,
        detail: Option<String>,
    },
}

/// `HandoffMachineState` — one machine's handoff projection. A `list`
/// failure keeps the machine `ready` with `list_error` set.
#[derive(Debug, Clone, Default)]
pub struct HandoffMachineState {
    pub status: Option<HandoffMachineStatus>,
    /// Latest `list` report; `None` until the first successful fetch.
    pub list: Option<HandoffListReport>,
    /// Classified failure detail when the last list fetch failed.
    pub list_error: Option<String>,
}

/* ---- capability ---- */

/// `HandoffCapability` — per-host capability probe document.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffCapability {
    pub contract: String,
    pub version: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    /// True when the capability document carried a
    /// `mutation_commands` field at all (plugin ≥ v0.7.0). The pinned
    /// v0.9.0 build predates it; `false` selects the conservative
    /// allowlist + `commands` fallback in [`supports_mutation`].
    pub has_mutation_commands: bool,
    /// `same_host_and_remote_saved_machines` etc.; open string.
    pub execution: Option<String>,
}

/* ---- record model ---- */

/// `HandoffAgentSessionRef` — `agent_session` fingerprint carried on
/// transfer/execution blocks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffAgentSessionRef {
    pub agent: Option<String>,
    pub kind: Option<String>,
    pub value: Option<String>,
}

/// `HandoffTransfer` — source identity captured at create time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffTransfer {
    pub host: Option<String>,
    pub herdr_session: Option<String>,
    /// Internal namespace discriminator; present on full records.
    pub session_key: Option<String>,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub pane_id: Option<String>,
    pub cwd: Option<String>,
    pub provider_kind: Option<String>,
    pub agent_session: Option<HandoffAgentSessionRef>,
    pub state_change_seq: Option<f64>,
}

/// `HandoffRelationship` — lineage link; `kind` is an open string for
/// additive tolerance.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffRelationship {
    pub kind: String,
    pub parent_id: String,
    pub note: Option<String>,
}

/// `HandoffTargetSpec` — recorded destination intent
/// (`record.target`); `None` hint fields stay unresolved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffTargetSpec {
    pub pane_id: Option<String>,
    pub workspace_id: Option<String>,
    /// Opaque provider/route hint — never resolved by the plugin.
    pub provider_hint: Option<String>,
    pub note: Option<String>,
}

/// `HandoffPayloadRef` — normalized payload ref. The contract's
/// discriminated union is flattened for display; unknown future kinds
/// keep `kind` verbatim with null detail fields.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffPayloadRef {
    pub kind: String,
    pub plugin: Option<String>,
    /// `conversation_session` key `<provider>:<session-id>`.
    pub session_key: Option<String>,
    /// `checkpoint`/`handoff_record` entry id.
    pub id: Option<String>,
    /// `external` target class: `uri` | `path` | `issue`.
    pub target: Option<String>,
    /// `external` pointer value — never fetched or verified.
    pub value: Option<String>,
    pub label: Option<String>,
    pub event_refs: Vec<String>,
}

/// `HandoffPayloadExcerpt`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffPayloadExcerpt {
    pub text: String,
    pub truncated: bool,
    /// `note` in v1; open string for additive tolerance.
    pub source: Option<String>,
}

/// `HandoffPayload`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffPayload {
    pub refs: Vec<HandoffPayloadRef>,
    pub excerpt: Option<HandoffPayloadExcerpt>,
    pub requirements: Vec<String>,
}

/* ---- execution record ---- */

/// `HandoffExecutionTarget`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffExecutionTarget {
    pub pane_id: Option<String>,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    /// True when the plugin created the surface.
    pub created: bool,
}

/// `HandoffExecutionAgent`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffExecutionAgent {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub pane_id: Option<String>,
    pub agent_session: Option<HandoffAgentSessionRef>,
    pub state_change_seq: Option<f64>,
    pub agent_status: Option<String>,
}

/// `HandoffExecutionError`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffExecutionError {
    pub step: Option<String>,
    pub message: Option<String>,
    pub at: Option<String>,
}

/// `HandoffExecutionObservation`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffExecutionObservation {
    pub agent_status: Option<String>,
    pub pane_present: Option<bool>,
    pub checked_at: Option<String>,
}

/// `HandoffRemoteExecution` — shared by `execution.remote` and
/// `remote_check`/mutation `remote` blocks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffRemoteExecution {
    pub machine_id: Option<String>,
    pub label: Option<String>,
    pub target: Option<String>,
    pub session: Option<String>,
    pub enabled: bool,
    pub probed_at: Option<String>,
    pub server_version: Option<String>,
    pub protocol: Option<f64>,
}

/// `HandoffExecutionWorktree`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffExecutionWorktree {
    pub path: Option<String>,
    pub branch: Option<String>,
    pub is_linked_worktree: bool,
    pub workspace_id: Option<String>,
}

/// `HandoffExecution` — present once `execute` has run.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffExecution {
    pub decided_at: Option<String>,
    /// `native_resume` | `portable_context`; may differ from
    /// `record.strategy`.
    pub strategy_used: Option<String>,
    pub provider_kind: Option<String>,
    pub decision: Option<String>,
    pub resume_args: Option<Vec<String>>,
    pub target: Option<HandoffExecutionTarget>,
    pub agent: Option<HandoffExecutionAgent>,
    pub prompt: Option<HandoffExecutionPrompt>,
    pub error: Option<HandoffExecutionError>,
    pub cleaned_up: bool,
    pub observed: Option<HandoffExecutionObservation>,
    pub remote: Option<HandoffRemoteExecution>,
    pub worktree: Option<HandoffExecutionWorktree>,
}

/// `execution.prompt` block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffExecutionPrompt {
    pub delivered_at: Option<String>,
    pub chars: Option<f64>,
    pub waited: bool,
}

/// `HandoffRecord` — full `handoff` record returned by `status` (and
/// embedded shapes).
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffRecord {
    pub id: String,
    pub status: String,
    pub strategy: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub transfer: Option<HandoffTransfer>,
    pub target: Option<HandoffTargetSpec>,
    pub relationship: Option<HandoffRelationship>,
    pub payload: HandoffPayload,
    pub execution: Option<HandoffExecution>,
}

/* ---- checks ---- */

/// `HandoffCheck` — staleness verdict computed plugin-side at read
/// time; `state` is `ok` | `stale` | `unchecked`, `reason` carries the
/// plugin's own reason string verbatim.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffCheck {
    pub state: String,
    pub reason: Option<String>,
}

/// `HandoffTargetCheck`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffTargetCheck {
    pub state: String,
    pub reason: Option<String>,
    pub agent_status: Option<String>,
    pub pane_present: Option<bool>,
    pub agent_session: Option<HandoffAgentSessionRef>,
    pub state_change_seq: Option<f64>,
}

/// `HandoffRemoteCheck`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffRemoteCheck {
    pub state: String,
    pub reason: Option<String>,
    pub machine_id: Option<String>,
    pub label: Option<String>,
    pub target: Option<String>,
    pub session: Option<String>,
    pub server_version: Option<String>,
    pub protocol: Option<f64>,
    pub note: Option<String>,
}

/* ---- list ---- */

/// `HandoffListItem` — one `list` row: a record summary plus derived
/// fields.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffListItem {
    pub id: String,
    pub status: String,
    pub strategy: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub relationship: Option<HandoffRelationship>,
    /// Derived child count (records whose parent_id is this id).
    pub child_count: f64,
    pub transfer: Option<HandoffTransfer>,
    pub target: Option<HandoffTargetSpec>,
    /// `execution.target.pane_id` once executed; `None` otherwise.
    pub target_pane_id: Option<String>,
    pub ref_count: f64,
    pub has_excerpt: bool,
    pub transfer_check: HandoffCheck,
}

/// `HandoffListReport`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffListReport {
    pub total: f64,
    pub count: f64,
    pub truncated: bool,
    pub items: Vec<HandoffListItem>,
    pub state_file: Option<String>,
    pub generated_at: Option<String>,
}

/* ---- status ---- */

/// `HandoffRefResolution` — `payload_resolution[]` entry: owner-CLI
/// verdict per payload ref.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffRefResolution {
    pub refr: HandoffPayloadRef,
    /// `resolved` | `missing_ref` | `unchecked` | `error` | `external`.
    pub state: String,
    pub detail: Option<String>,
}

/// `HandoffLineageChild`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffLineageChild {
    pub id: String,
    pub status: Option<String>,
    pub kind: Option<String>,
    pub created_at: Option<String>,
}

/// `HandoffLineage`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffLineageParent {
    pub id: String,
    pub status: Option<String>,
    pub missing: bool,
}

/// `lineage.parent` block.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffLineage {
    pub relationship: Option<HandoffRelationship>,
    pub parent: Option<HandoffLineageParent>,
    pub parent_missing: bool,
    pub children: Vec<HandoffLineageChild>,
}

/// `HandoffStatusReport`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffStatusReport {
    pub handoff: HandoffRecord,
    pub lineage: Option<HandoffLineage>,
    pub transfer_check: HandoffCheck,
    pub target_check: Option<HandoffTargetCheck>,
    pub remote_check: Option<HandoffRemoteCheck>,
    /// `None` when `--no-resolve-refs` was passed; this client never
    /// does.
    pub payload_resolution: Option<Vec<HandoffRefResolution>>,
    pub missing_refs: Option<f64>,
    pub state_file: Option<String>,
    pub generated_at: Option<String>,
}

/* ---- resume-info ---- */

/// `HandoffResumeProvider` — one provider row of the native-resume
/// capability table.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffResumeProvider {
    pub kind: String,
    /// `supported` | `unsupported` | `unknown` — verbatim, never
    /// guessed.
    pub native_resume: String,
    pub session_id_source: Option<String>,
    pub resume_args_template: Option<Vec<String>>,
    pub model_flag: Option<String>,
    pub notes: Option<String>,
}

/// `HandoffResumeInfoReport`.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffResumeInfoReport {
    pub providers: Vec<HandoffResumeProvider>,
    pub notes: Vec<String>,
    pub generated_at: Option<String>,
}

/* ---- mutation results ---- */

/// `HandoffMutationResult` — normalized mutation outcome. `outcome`
/// is the plugin's verbatim word (`delivered`/`done`/`recorded`/
/// `failed`/`dry_run`); `record` is the post-mutation handoff record
/// (never auto-applied anywhere — the surface only displays it).
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffMutationResult {
    pub command: String,
    pub outcome: Option<String>,
    pub dry_run: bool,
    pub record: HandoffRecord,
    pub parent_id: Option<String>,
    pub child_id: Option<String>,
    pub remote: Option<HandoffRemoteExecution>,
}

/* --------------------------- doc parsers ------------------------------ */

fn is_record(v: &Value) -> bool {
    v.is_object()
}

fn s(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|n| n.is_finite())
}

fn num_or(v: Option<&Value>, default: f64) -> f64 {
    num(v).unwrap_or(default)
}

fn boolean(v: Option<&Value>) -> Option<bool> {
    v.and_then(Value::as_bool)
}

fn bool_true(v: Option<&Value>) -> bool {
    v.and_then(Value::as_bool) == Some(true)
}

fn str_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn str_opt_vec(v: Option<&Value>) -> Option<Vec<String>> {
    v.and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    })
}

fn str_set(v: Option<&Value>) -> HashSet<String> {
    str_vec(v).into_iter().collect()
}

/// Contract guard shared by every *data* document parser: absent
/// contract or the `herdr-plugins.handoff/` prefix only — a foreign
/// contract rejects the whole document. TS `contract === undefined`
/// maps to a missing key; an explicit `null` (or non-string) rejects.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None => true,
        Some(Value::String(c)) => c.starts_with(HANDOFF_CONTRACT_PREFIX),
        _ => false,
    }
}

fn agent_session_from_doc(raw: Option<&Value>) -> Option<HandoffAgentSessionRef> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(HandoffAgentSessionRef {
        agent: s(raw.get("agent")),
        kind: s(raw.get("kind")),
        value: s(raw.get("value")),
    })
}

fn transfer_from_doc(raw: Option<&Value>) -> Option<HandoffTransfer> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(HandoffTransfer {
        host: s(raw.get("host")),
        herdr_session: s(raw.get("herdr_session")),
        session_key: s(raw.get("session_key")),
        workspace_id: s(raw.get("workspace_id")),
        tab_id: s(raw.get("tab_id")),
        pane_id: s(raw.get("pane_id")),
        cwd: s(raw.get("cwd")),
        provider_kind: s(raw.get("provider_kind")),
        agent_session: agent_session_from_doc(raw.get("agent_session")),
        state_change_seq: num(raw.get("state_change_seq")),
    })
}

fn relationship_from_doc(raw: Option<&Value>) -> Option<HandoffRelationship> {
    let raw = raw.filter(|v| is_record(v))?;
    let kind = s(raw.get("kind")).filter(|k| !k.is_empty())?;
    let parent_id = s(raw.get("parent_id")).filter(|p| !p.is_empty())?;
    Some(HandoffRelationship {
        kind,
        parent_id,
        note: s(raw.get("note")),
    })
}

fn target_spec_from_doc(raw: Option<&Value>) -> Option<HandoffTargetSpec> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(HandoffTargetSpec {
        pane_id: s(raw.get("pane_id")),
        workspace_id: s(raw.get("workspace_id")),
        provider_hint: s(raw.get("provider_hint")),
        note: s(raw.get("note")),
    })
}

fn payload_ref_from_doc(raw: &Value) -> Option<HandoffPayloadRef> {
    if !is_record(raw) {
        return None;
    }
    let kind = s(raw.get("kind")).filter(|k| !k.is_empty())?;
    Some(HandoffPayloadRef {
        kind,
        plugin: s(raw.get("plugin")),
        session_key: s(raw.get("session_key")),
        id: s(raw.get("id")),
        target: s(raw.get("target")),
        value: s(raw.get("value")),
        label: s(raw.get("label")),
        event_refs: str_vec(raw.get("event_refs")),
    })
}

fn payload_from_doc(raw: Option<&Value>) -> HandoffPayload {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return HandoffPayload::default();
    };
    let refs = raw
        .get("refs")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(payload_ref_from_doc).collect())
        .unwrap_or_default();
    let excerpt = raw
        .get("excerpt")
        .filter(|v| is_record(v))
        .and_then(|e| {
            let text = s(e.get("text"))?;
            Some(HandoffPayloadExcerpt {
                text,
                truncated: bool_true(e.get("truncated")),
                source: s(e.get("source")),
            })
        });
    HandoffPayload {
        refs,
        excerpt,
        requirements: str_vec(raw.get("requirements")),
    }
}

fn execution_from_doc(raw: Option<&Value>) -> Option<HandoffExecution> {
    let raw = raw.filter(|v| is_record(v))?;
    let target = raw.get("target").filter(|v| is_record(v)).map(|t| {
        HandoffExecutionTarget {
            pane_id: s(t.get("pane_id")),
            workspace_id: s(t.get("workspace_id")),
            tab_id: s(t.get("tab_id")),
            created: bool_true(t.get("created")),
        }
    });
    let agent = raw.get("agent").filter(|v| is_record(v)).map(|a| {
        HandoffExecutionAgent {
            name: s(a.get("name")),
            kind: s(a.get("kind")),
            pane_id: s(a.get("pane_id")),
            agent_session: agent_session_from_doc(a.get("agent_session")),
            state_change_seq: num(a.get("state_change_seq")),
            agent_status: s(a.get("agent_status")),
        }
    });
    let prompt = raw.get("prompt").filter(|v| is_record(v)).map(|p| {
        HandoffExecutionPrompt {
            delivered_at: s(p.get("delivered_at")),
            chars: num(p.get("chars")),
            waited: bool_true(p.get("waited")),
        }
    });
    let error = raw.get("error").filter(|v| is_record(v)).map(|e| {
        HandoffExecutionError {
            step: s(e.get("step")),
            message: s(e.get("message")),
            at: s(e.get("at")),
        }
    });
    let observed = raw.get("observed").filter(|v| is_record(v)).map(|o| {
        HandoffExecutionObservation {
            agent_status: s(o.get("agent_status")),
            pane_present: boolean(o.get("pane_present")),
            checked_at: s(o.get("checked_at")),
        }
    });
    let remote = remote_execution_from_doc(raw.get("remote"));
    let worktree = raw.get("worktree").filter(|v| is_record(v)).map(|w| {
        HandoffExecutionWorktree {
            path: s(w.get("path")),
            branch: s(w.get("branch")),
            is_linked_worktree: bool_true(w.get("is_linked_worktree")),
            workspace_id: s(w.get("workspace_id")),
        }
    });
    Some(HandoffExecution {
        decided_at: s(raw.get("decided_at")),
        strategy_used: s(raw.get("strategy_used")),
        provider_kind: s(raw.get("provider_kind")),
        decision: s(raw.get("decision")),
        resume_args: str_opt_vec(raw.get("resume_args")),
        target,
        agent,
        prompt,
        error,
        cleaned_up: bool_true(raw.get("cleaned_up")),
        observed,
        remote,
        worktree,
    })
}

fn remote_execution_from_doc(raw: Option<&Value>) -> Option<HandoffRemoteExecution> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(HandoffRemoteExecution {
        machine_id: s(raw.get("machine_id")),
        label: s(raw.get("label")),
        target: s(raw.get("target")),
        session: s(raw.get("session")),
        enabled: bool_true(raw.get("enabled")),
        probed_at: s(raw.get("probed_at")),
        server_version: s(raw.get("server_version")),
        protocol: num(raw.get("protocol")),
    })
}

/// `handoffRecordFromDoc` — requires `id`; everything else is
/// tolerant — a partial record still renders what it carries.
pub fn record_from_doc(doc: &Value) -> Option<HandoffRecord> {
    if !is_record(doc) {
        return None;
    }
    let id = s(doc.get("id")).filter(|i| !i.is_empty())?;
    Some(HandoffRecord {
        id,
        status: s(doc.get("status")).unwrap_or_else(|| "unknown".to_string()),
        strategy: s(doc.get("strategy")),
        created_at: s(doc.get("created_at")),
        updated_at: s(doc.get("updated_at")),
        transfer: transfer_from_doc(doc.get("transfer")),
        target: target_spec_from_doc(doc.get("target")),
        relationship: relationship_from_doc(doc.get("relationship")),
        payload: payload_from_doc(doc.get("payload")),
        execution: execution_from_doc(doc.get("execution")),
    })
}

fn check_from_doc(raw: Option<&Value>) -> HandoffCheck {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return HandoffCheck {
            state: "unknown".to_string(),
            reason: None,
        };
    };
    HandoffCheck {
        state: s(raw.get("state")).unwrap_or_else(|| "unknown".to_string()),
        reason: s(raw.get("reason")),
    }
}

fn target_check_from_doc(raw: Option<&Value>) -> Option<HandoffTargetCheck> {
    let raw = raw.filter(|v| is_record(v))?;
    let base = check_from_doc(Some(raw));
    Some(HandoffTargetCheck {
        state: base.state,
        reason: base.reason,
        agent_status: s(raw.get("agent_status")),
        pane_present: boolean(raw.get("pane_present")),
        agent_session: agent_session_from_doc(raw.get("agent_session")),
        state_change_seq: num(raw.get("state_change_seq")),
    })
}

fn remote_check_from_doc(raw: Option<&Value>) -> Option<HandoffRemoteCheck> {
    let raw = raw.filter(|v| is_record(v))?;
    let base = check_from_doc(Some(raw));
    Some(HandoffRemoteCheck {
        state: base.state,
        reason: base.reason,
        machine_id: s(raw.get("machine_id")),
        label: s(raw.get("label")),
        target: s(raw.get("target")),
        session: s(raw.get("session")),
        server_version: s(raw.get("server_version")),
        protocol: num(raw.get("protocol")),
        note: s(raw.get("note")),
    })
}

fn list_item_from_doc(raw: &Value) -> Option<HandoffListItem> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id")).filter(|i| !i.is_empty())?;
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    Some(HandoffListItem {
        id,
        status,
        strategy: s(raw.get("strategy")),
        created_at: s(raw.get("created_at")),
        updated_at: s(raw.get("updated_at")),
        relationship: relationship_from_doc(raw.get("relationship")),
        child_count: num_or(raw.get("child_count"), 0.0),
        transfer: transfer_from_doc(raw.get("transfer")),
        target: target_spec_from_doc(raw.get("target")),
        target_pane_id: s(raw.get("target_pane_id")),
        ref_count: num_or(raw.get("ref_count"), 0.0),
        has_excerpt: bool_true(raw.get("has_excerpt")),
        transfer_check: check_from_doc(raw.get("transfer_check")),
    })
}

/// `handoffListFromDoc` — `None` on a foreign contract or missing
/// `items` array.
pub fn list_from_doc(doc: &Value) -> Option<HandoffListReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let items_raw = doc.get("items")?.as_array()?;
    let items: Vec<HandoffListItem> = items_raw.iter().filter_map(list_item_from_doc).collect();
    Some(HandoffListReport {
        total: num_or(doc.get("total"), items.len() as f64),
        count: num_or(doc.get("count"), items.len() as f64),
        truncated: bool_true(doc.get("truncated")),
        items,
        state_file: s(doc.get("state_file")),
        generated_at: s(doc.get("generated_at")),
    })
}

fn ref_resolution_from_doc(raw: &Value) -> Option<HandoffRefResolution> {
    if !is_record(raw) {
        return None;
    }
    let state = s(raw.get("state")).filter(|st| !st.is_empty())?;
    let refr = payload_ref_from_doc(raw.get("ref")?)?;
    Some(HandoffRefResolution {
        refr,
        state,
        detail: s(raw.get("detail")),
    })
}

fn lineage_from_doc(raw: Option<&Value>) -> Option<HandoffLineage> {
    let raw = raw.filter(|v| is_record(v))?;
    let parent = raw.get("parent").filter(|v| is_record(v)).map(|p| {
        HandoffLineageParent {
            id: s(p.get("id")).unwrap_or_default(),
            status: s(p.get("status")),
            missing: bool_true(p.get("missing")),
        }
    });
    let children = raw
        .get("children")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|entry| {
                    if !is_record(entry) {
                        return None;
                    }
                    let id = s(entry.get("id")).filter(|i| !i.is_empty())?;
                    Some(HandoffLineageChild {
                        id,
                        status: s(entry.get("status")),
                        kind: s(entry.get("kind")),
                        created_at: s(entry.get("created_at")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(HandoffLineage {
        relationship: relationship_from_doc(raw.get("relationship")),
        parent,
        parent_missing: bool_true(raw.get("parent_missing")),
        children,
    })
}

/// `handoffStatusFromDoc` — `None` on a foreign contract or missing
/// record.
pub fn status_from_doc(doc: &Value) -> Option<HandoffStatusReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let handoff_raw = doc.get("handoff")?;
    let handoff = handoff_raw.as_object().and_then(|_| record_from_doc(handoff_raw))?;
    let payload_resolution = doc.get("payload_resolution").and_then(Value::as_array).map(|a| {
        a.iter().filter_map(ref_resolution_from_doc).collect()
    });
    Some(HandoffStatusReport {
        handoff,
        lineage: lineage_from_doc(doc.get("lineage")),
        transfer_check: check_from_doc(doc.get("transfer_check")),
        target_check: target_check_from_doc(doc.get("target_check")),
        remote_check: remote_check_from_doc(doc.get("remote_check")),
        payload_resolution,
        missing_refs: num(doc.get("missing_refs")),
        state_file: s(doc.get("state_file")),
        generated_at: s(doc.get("generated_at")),
    })
}

fn resume_provider_from_doc(raw: &Value) -> Option<HandoffResumeProvider> {
    if !is_record(raw) {
        return None;
    }
    let kind = s(raw.get("kind")).filter(|k| !k.is_empty())?;
    let native_resume = s(raw.get("native_resume")).filter(|n| !n.is_empty())?;
    Some(HandoffResumeProvider {
        kind,
        native_resume,
        session_id_source: s(raw.get("session_id_source")),
        resume_args_template: str_opt_vec(raw.get("resume_args_template")),
        model_flag: s(raw.get("model_flag")),
        notes: s(raw.get("notes")),
    })
}

/// `handoffResumeInfoFromDoc` — `None` on a foreign contract or
/// missing `providers` array.
pub fn resume_info_from_doc(doc: &Value) -> Option<HandoffResumeInfoReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let providers_raw = doc.get("providers")?.as_array()?;
    let providers: Vec<HandoffResumeProvider> =
        providers_raw.iter().filter_map(resume_provider_from_doc).collect();
    Some(HandoffResumeInfoReport {
        providers,
        notes: str_vec(doc.get("notes")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `handoffCapabilityFromDoc` — `None` on a foreign/missing contract.
/// Unlike the data parsers the `contract` key is REQUIRED here and
/// must carry the prefix.
pub fn capability_from_doc(doc: &Value) -> Option<HandoffCapability> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(HANDOFF_CONTRACT_PREFIX) {
        return None;
    }
    Some(HandoffCapability {
        contract,
        version: s(doc.get("version")).unwrap_or_default(),
        commands: str_set(doc.get("commands")),
        mutation_commands: str_set(doc.get("mutation_commands")),
        has_mutation_commands: doc.get("mutation_commands").is_some(),
        execution: s(doc.get("execution")),
    })
}

/// `handoffMutationFromDoc` — `None` on a foreign contract, a
/// mismatched `command` word, or a missing/unparseable `handoff`
/// record (a success document without the record is malformed, not a
/// partial success).
pub fn mutation_from_doc(doc: &Value, expected_command: &str) -> Option<HandoffMutationResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if s(doc.get("command")).as_deref() != Some(expected_command) {
        return None;
    }
    let handoff_raw = doc.get("handoff")?;
    let record = record_from_doc(handoff_raw)?;
    let dry_run = bool_true(doc.get("dry_run"));
    Some(HandoffMutationResult {
        command: expected_command.to_string(),
        outcome: s(doc.get("outcome")).or_else(|| dry_run.then(|| "dry_run".to_string())),
        dry_run,
        record,
        parent_id: s(doc.get("parent")),
        child_id: s(doc.get("child")),
        remote: remote_execution_from_doc(doc.get("remote")),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `classifyHandoffError` result — boundary unavailability or a
/// plugin-side `error` with verbatim detail.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedHandoffError {
    pub reason: HandoffUnavailableReason,
    pub detail: String,
}

/// `classifyHandoffError` — boundary codes map via the shared table;
/// every other code (handoff_not_found, unsupported_strategy,
/// other_session, plugin-side kinds, plain failures) stays `error`
/// with the plugin's own wording.
pub fn classify_handoff_error(code: &str, detail: &str) -> ClassifiedHandoffError {
    let reason = match plugin_boundary_reason(code) {
        Some(PluginBoundaryReason::NotInstalled) => HandoffUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => HandoffUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => HandoffUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => HandoffUnavailableReason::Unreachable,
        None => HandoffUnavailableReason::Error,
    };
    ClassifiedHandoffError {
        reason,
        detail: detail.to_string(),
    }
}

/// `handoffErrorHint` — the plugin's structured `error.hint` carried
/// across the bridge in `ApiError.fields`. Verbatim or `None` — never
/// an invented suggestion.
pub fn error_hint(fields: Option<&Value>) -> Option<String> {
    fields?.get("hint")?.as_str().map(str::to_string)
}

/// `errorText` — the surface's failure phrasing:
/// `reason[ — detail][ (hint)]`. The reason prints as the TS
/// string-union word verbatim.
pub fn error_text(classified: &ClassifiedHandoffError, hint: Option<&str>) -> String {
    let mut text = classified.reason.as_str().to_string();
    if !classified.detail.is_empty() {
        text.push_str(" — ");
        text.push_str(&classified.detail);
    }
    if let Some(hint) = hint {
        text.push_str(" (");
        text.push_str(hint);
        text.push(')');
    }
    text
}

/// `listError` phrasing — classified reason + detail, NO hint (the
/// TS store composes `${reason}${detail ? ` — ${detail}` : ""}`).
pub fn list_error_text(classified: &ClassifiedHandoffError) -> String {
    let mut text = classified.reason.as_str().to_string();
    if !classified.detail.is_empty() {
        text.push_str(" — ");
        text.push_str(&classified.detail);
    }
    text
}

/* --------------------------- argv builders (pure) --------------------- */

/// `list [--status S] [--limit N]` options. `limit` mirrors the TS
/// `Number.isInteger && 1..=500` guard.
#[derive(Debug, Clone, Default)]
pub struct ListArgs {
    pub status: Option<String>,
    pub limit: Option<f64>,
}

/// `handoffListArgs`.
pub fn list_args(opts: &ListArgs) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(status) = opts.status.as_deref() {
        if !status.is_empty() {
            args.push("--status".to_string());
            args.push(status.to_string());
        }
    }
    if let Some(limit) = opts.limit {
        if limit.is_finite() && limit.fract() == 0.0 && (1.0..=500.0).contains(&limit) {
            args.push("--limit".to_string());
            args.push(format!("{}", limit as i64));
        }
    }
    args
}

/// `handoffStatusArgs` — `status <handoff-id> [--no-reconcile]`. This
/// read surface always passes `--no-reconcile`: the contract's lazy
/// `delivered → done` reconciliation persists plugin state, and a
/// read must not write. `--no-resolve-refs` is deliberately NOT
/// passed — payload ref resolution through owner plugin CLIs is the
/// point of the detail view.
pub fn status_args(handoff_id: &str) -> Vec<String> {
    vec![handoff_id.to_string(), "--no-reconcile".to_string()]
}

/// `handoffResumeInfoArgs` — `resume-info [--provider KIND]`; no args
/// returns the full table.
pub fn resume_info_args(provider: Option<&str>) -> Vec<String> {
    match provider {
        Some(p) if !p.is_empty() => vec!["--provider".to_string(), p.to_string()],
        _ => Vec::new(),
    }
}

/* ---- mutations ---- */

/// `HandoffTargetChoice` — the contract's four mutually exclusive
/// surface choices plus the plugin default. `Auto` emits no flag: the
/// plugin applies its own precedence (`--target-pane`/recorded
/// workspace intent → new workspace).
#[derive(Debug, Clone, PartialEq)]
pub enum HandoffTargetChoice {
    Auto,
    Pane { pane_id: String },
    Workspace { workspace_id: String },
    NewWorkspace,
    Worktree { branch: Option<String>, base: Option<String> },
}

/// `HandoffExecuteFlags` — flags shared by `execute` and `delegate`
/// (the execute pipeline).
#[derive(Debug, Clone, Default)]
pub struct HandoffExecuteFlags {
    pub target: Option<HandoffTargetChoice>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub wait_ms: Option<f64>,
    pub cleanup_on_failure: bool,
}

fn push_non_empty(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(v) = value {
        if !v.is_empty() {
            args.push(flag.to_string());
            args.push(v.to_string());
        }
    }
}

fn push_target_args(args: &mut Vec<String>, target: Option<&HandoffTargetChoice>) {
    let Some(target) = target else { return };
    match target {
        HandoffTargetChoice::Auto => {}
        HandoffTargetChoice::Pane { pane_id } => {
            push_non_empty(args, "--target-pane", Some(pane_id.as_str()));
        }
        HandoffTargetChoice::Workspace { workspace_id } => {
            push_non_empty(args, "--target-workspace", Some(workspace_id.as_str()));
        }
        HandoffTargetChoice::NewWorkspace => args.push("--new-workspace".to_string()),
        HandoffTargetChoice::Worktree { branch, base } => {
            args.push("--worktree".to_string());
            push_non_empty(args, "--worktree-branch", branch.as_deref());
            push_non_empty(args, "--worktree-base", base.as_deref());
        }
    }
}

/// `--wait-ms` guard — `Number.isInteger(waitMs) && waitMs >= 0`.
fn push_wait_ms(args: &mut Vec<String>, wait_ms: Option<f64>) {
    if let Some(n) = wait_ms {
        if n.is_finite() && n.fract() == 0.0 && (0.0..=9_007_199_254_740_992.0).contains(&n) {
            args.push("--wait-ms".to_string());
            args.push(format!("{}", n as i64));
        }
    }
}

fn push_execute_flag_args(args: &mut Vec<String>, flags: &HandoffExecuteFlags) {
    push_target_args(args, flags.target.as_ref());
    push_non_empty(args, "--provider", flags.provider.as_deref());
    push_non_empty(args, "--model", flags.model.as_deref());
    push_wait_ms(args, flags.wait_ms);
    if flags.cleanup_on_failure {
        args.push("--cleanup-on-failure".to_string());
    }
}

/// `handoffExecuteArgs` — `execute <handoff-id> [target flags]
/// [--remote MACHINE] [--provider HINT] [--model M] [--wait-ms MS]
/// [--cleanup-on-failure]`. `--remote` selects a saved herdr machine
/// on the plugin host (cross-machine execute, contract T3); it is only
/// meaningful when `capability.execution` advertises remote machines —
/// the surface gates the input on that, and the plugin probes the
/// machine BEFORE any mutation.
pub fn execute_args(handoff_id: &str, flags: &HandoffExecuteFlags, remote: Option<&str>) -> Vec<String> {
    let mut args = vec![handoff_id.to_string()];
    push_non_empty(&mut args, "--remote", remote);
    push_execute_flag_args(&mut args, flags);
    args
}

/// `handoffDelegateArgs` options — `delegate <parent-handoff-id>
/// [--task TEXT] [--strategy S] [--link-note TEXT] [--no-execute]
/// [execute flags]`. Same-session only in v1 — `--remote` is a plugin
/// usage error and is never emitted.
#[derive(Debug, Clone, Default)]
pub struct HandoffDelegateOptions {
    pub task: Option<String>,
    pub strategy: Option<String>,
    pub link_note: Option<String>,
    pub no_execute: bool,
    pub flags: HandoffExecuteFlags,
}

/// `handoffDelegateArgs`.
pub fn delegate_args(parent_id: &str, opts: &HandoffDelegateOptions) -> Vec<String> {
    let mut args = vec![parent_id.to_string()];
    push_non_empty(&mut args, "--task", opts.task.as_deref());
    if let Some(strategy) = opts.strategy.as_deref() {
        if !strategy.is_empty() && HANDOFF_STRATEGIES.contains(&strategy) {
            args.push("--strategy".to_string());
            args.push(strategy.to_string());
        }
    }
    push_non_empty(&mut args, "--link-note", opts.link_note.as_deref());
    push_execute_flag_args(&mut args, &opts.flags);
    if opts.no_execute {
        args.push("--no-execute".to_string());
    }
    args
}

/// `handoffMergeBackArgs` options — `merge-back <child-handoff-id>
/// [--task TEXT] [--wait-ms MS] [--link-note TEXT] [--no-execute]`.
/// Creates a subagent_result / merge_back record and delivers it via
/// `agent.prompt` to the delegating agent's EXISTING pane —
/// `agent.start` is never called on a pane that already runs an agent.
#[derive(Debug, Clone, Default)]
pub struct HandoffMergeBackOptions {
    pub task: Option<String>,
    pub wait_ms: Option<f64>,
    pub link_note: Option<String>,
    pub no_execute: bool,
}

/// `handoffMergeBackArgs`.
pub fn merge_back_args(child_id: &str, opts: &HandoffMergeBackOptions) -> Vec<String> {
    let mut args = vec![child_id.to_string()];
    push_non_empty(&mut args, "--task", opts.task.as_deref());
    push_wait_ms(&mut args, opts.wait_ms);
    push_non_empty(&mut args, "--link-note", opts.link_note.as_deref());
    if opts.no_execute {
        args.push("--no-execute".to_string());
    }
    args
}

/* ------------------------- capability gating -------------------------- */

/// `cap` argument shape for [`supports`]/[`supports_mutation`]:
/// `None` = still probing, `Some(None)` = boundary failure cached,
/// `Some(Some(cap))` = parsed capability.
pub type CapabilityLookup<'a> = Option<Option<&'a HandoffCapability>>;

/// `handoffsSupports` — `None` cap = still probing; `false` covers a
/// null cap (boundary failure) or a missing command.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(c)) => Some(c.commands.contains(command)),
    }
}

/// `handoffsSupportsMutation` (issue #451). A command must be in the
/// local [`HANDOFF_MUTATION_COMMANDS`] allowlist AND advertised as a
/// top-level `command`. When the capability document carries
/// `mutation_commands` (plugin ≥ v0.7.0), membership there is required
/// too; the pinned v0.9.0 build predates the field, so its absence
/// falls back to the allowlist + `commands` check — conservative
/// because the allowlist names only commands this client deliberately
/// invokes. `None` cap = still probing.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    let cap = match cap {
        None => return None,
        Some(None) => return Some(false),
        Some(Some(c)) => c,
    };
    if !HANDOFF_MUTATION_COMMANDS.contains(&command) {
        return Some(false);
    }
    if !cap.commands.contains(command) {
        return Some(false);
    }
    if cap.has_mutation_commands {
        return Some(cap.mutation_commands.contains(command));
    }
    Some(true)
}

/// `capabilityOk` — the refresh-flow capability check: contract
/// prefix AND every `REQUIRED_COMMANDS` entry present in `commands`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(HANDOFF_CONTRACT_PREFIX) {
        return None;
    }
    let commands = doc.get("commands")?.as_array()?;
    for required in REQUIRED_COMMANDS {
        if !commands.iter().any(|c| c.as_str() == Some(required)) {
            return None;
        }
    }
    Some((contract, s(doc.get("version")).unwrap_or_default()))
}

/* ------------------------------ store --------------------------------- */

/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` (the surface
/// `handoffCapability` probe cache) and `SNAPSHOT_REFRESH_MIN_MS` —
/// the same per-machine refresh throttle the sibling plugin stores
/// apply to the dialog-open window.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
pub const SNAPSHOT_REFRESH_MIN_MS: u64 = 15_000;

/// `HandoffStore` — the per-machine projection map plus the refresh
/// dedup the TS `inflight` map provides. Frame issuance stays in the
/// view; this type owns status/list truth.
#[derive(Debug, Default)]
pub struct HandoffStore {
    states: HashMap<String, HandoffMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// Capability documents keyed by machine with fetch timestamps —
    /// the TS `capabilityCache` TTLs (30 s ok / 10 s err) feeding the
    /// surface's `handoffCapability` probe.
    capabilities: HashMap<String, (Option<HandoffCapability>, u64)>,
    /// Machines with a `handoffCapability` probe in flight (the TS
    /// `capabilityInflight` dedup).
    capability_inflight: HashSet<String>,
    /// `lastRefreshAt` — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
}

impl HandoffStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getHandoffState` — `None` ≡ the TS `EMPTY` loading row.
    pub fn state(&self, machine: &str) -> Option<&HandoffMachineState> {
        self.states.get(machine)
    }

    /// `states.get(machine) ?? EMPTY` — a missing machine reads as
    /// loading with no list.
    pub fn state_or_loading(&self, machine: &str) -> HandoffMachineState {
        self.states.get(machine).cloned().unwrap_or(HandoffMachineState {
            status: Some(HandoffMachineStatus::Loading),
            list: None,
            list_error: None,
        })
    }

    /// Begin a refresh for `machine`: mark loading (unless already
    /// ready — the TS keeps the list row while revalidating), claim
    /// the inflight slot and stamp `lastRefreshAt`. `false` when a
    /// refresh is already in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let previous_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(HandoffMachineStatus::Ready { .. })
        );
        if !previous_ready {
            self.states.insert(
                machine.to_string(),
                HandoffMachineState {
                    status: Some(HandoffMachineStatus::Loading),
                    list: None,
                    list_error: None,
                },
            );
        }
        true
    }

    /// The refresh settled — release the inflight slot. Callers that
    /// abandon a refresh mid-flight must still call this.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    pub fn is_refreshing(&self, machine: &str) -> bool {
        self.inflight.contains(machine)
    }

    /// `refreshHandoffs` ready transition — status only; the caller
    /// carries the previous list through like the TS `previous.list`.
    pub fn apply_ready_kept(&mut self, machine: &str, contract: String, version: String) {
        let list = match self.states.get(machine) {
            Some(prev)
                if matches!(prev.status, Some(HandoffMachineStatus::Ready { .. })) =>
            {
                prev.list.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            HandoffMachineState {
                status: Some(HandoffMachineStatus::Ready { contract, version }),
                list,
                list_error: None,
            },
        );
    }

    /// `refreshHandoffs` list success — ready status + the parsed
    /// report.
    pub fn apply_list(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        list: HandoffListReport,
    ) {
        self.states.insert(
            machine.to_string(),
            HandoffMachineState {
                status: Some(HandoffMachineStatus::Ready { contract, version }),
                list: Some(list),
                list_error: None,
            },
        );
    }

    /// `refreshHandoffs` list failure — stays `ready`, keeps the last
    /// good list, records the classified `listError` text.
    pub fn apply_list_error(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        error: String,
    ) {
        let list = self
            .states
            .get(machine)
            .and_then(|s| s.list.clone());
        self.states.insert(
            machine.to_string(),
            HandoffMachineState {
                status: Some(HandoffMachineStatus::Ready { contract, version }),
                list,
                list_error: Some(error),
            },
        );
    }

    /// Hard unavailability (plugin missing/disabled/incompatible or a
    /// boundary failure before the ready transition) — the TS early
    /// exits all set `list: null, listError: null`.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: HandoffUnavailableReason,
        detail: Option<String>,
    ) {
        self.states.insert(
            machine.to_string(),
            HandoffMachineState {
                status: Some(HandoffMachineStatus::Unavailable { reason, detail }),
                list: None,
                list_error: None,
            },
        );
    }

    /// `refreshHandoffs` catch tail — classified unavailability while
    /// KEEPING the last good list when the previous state was ready
    /// (the TS `previous?.status.kind === "ready" ? previous.list :
    /// null`).
    pub fn apply_refresh_failed(
        &mut self,
        machine: &str,
        reason: HandoffUnavailableReason,
        detail: Option<String>,
    ) {
        let list = match self.states.get(machine) {
            Some(prev)
                if matches!(prev.status, Some(HandoffMachineStatus::Ready { .. })) =>
            {
                prev.list.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            HandoffMachineState {
                status: Some(HandoffMachineStatus::Unavailable { reason, detail }),
                list,
                list_error: None,
            },
        );
    }

    /// Capability cache read — `None` = probing, `Some(None)` =
    /// boundary failure cached, `Some(Some(cap))` = parsed document.
    /// TTLs: 30 s ok / 10 s err.
    pub fn cached_capability(&self, machine: &str, now_ms: u64) -> Option<Option<HandoffCapability>> {
        let (cap, at) = self.capabilities.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        if now_ms.saturating_sub(*at) < ttl {
            Some(cap.clone())
        } else {
            None
        }
    }

    /// Claim the capability-probe slot (the TS `capabilityInflight`
    /// dedup). `false` while one is in flight.
    pub fn begin_capability_probe(&mut self, machine: &str) -> bool {
        self.capability_inflight.insert(machine.to_string())
    }

    /// Release the capability-probe slot — call on every settle path.
    pub fn end_capability_probe(&mut self, machine: &str) {
        self.capability_inflight.remove(machine);
    }

    /// Per-machine throttle: `true` when no refresh has run yet or the
    /// last one started at least [`SNAPSHOT_REFRESH_MIN_MS`] ago.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        match self.last_refresh_at.get(machine) {
            None => true,
            Some(at) => now_ms.saturating_sub(*at) >= SNAPSHOT_REFRESH_MIN_MS,
        }
    }

    /// Record a capability probe result (success or boundary failure).
    pub fn cache_capability(&mut self, machine: &str, cap: Option<HandoffCapability>, now_ms: u64) {
        self.capabilities
            .insert(machine.to_string(), (cap, now_ms));
    }

    /// Machine went offline/disabled or vanished — drop its state and
    /// cached capability like the TS `onMachineStatus`/`onMachines`
    /// cleanup.
    pub fn remove_machine(&mut self, machine: &str) {
        self.states.remove(machine);
        self.inflight.remove(machine);
        self.capabilities.remove(machine);
        self.capability_inflight.remove(machine);
        self.last_refresh_at.remove(machine);
    }

    /// `onMachines` cleanup reduced to the render sync: drop every
    /// machine no longer in the bridge's machine list.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
        self.capabilities.retain(|m, _| keep.contains(m));
        self.capability_inflight.retain(|m| keep.contains(m));
        self.last_refresh_at.retain(|m, _| keep.contains(m));
    }

    /// TTL-checked capability lookup by reference — the surface's
    /// `handoffsSupports`/`supportsMutation` gate reads this every
    /// render.
    pub fn capability_lookup<'a>(
        &'a self,
        machine: &str,
        now_ms: u64,
    ) -> CapabilityLookup<'a> {
        let (cap, at) = self.capabilities.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        if now_ms.saturating_sub(*at) < ttl {
            Some(cap.as_ref())
        } else {
            None
        }
    }
}

/* ------------------------- dialog view state -------------------------- */

/// `HANDOFF_STATUSES` — the six record statuses the filter select
/// offers (contract order).
pub const HANDOFF_STATUSES: [&str; 6] = [
    "pending",
    "ready",
    "delivered",
    "done",
    "failed",
    "superseded",
];

/// `LINEAGE_KINDS` — recognized lineage kinds; anything else renders
/// as `lineage:<kind>`.
pub const LINEAGE_KINDS: [&str; 5] = [
    "fork",
    "provider_handoff",
    "merge_back",
    "subagent_spawn",
    "subagent_result",
];

/// `isLineageKind`.
pub fn is_lineage_kind(kind: &str) -> bool {
    LINEAGE_KINDS.contains(&kind)
}

/// The surface-level capability probe state — the TS `cap`
/// `useState<HandoffCapability | null | undefined>`: `undefined`
/// while probing, `null` on boundary/foreign-contract failure.
#[derive(Debug, Clone, PartialEq)]
pub enum HandoffCapabilityProbe {
    Probing,
    Failed,
    Ready(HandoffCapability),
}

/// The lazy `list --status` refetch state — the TS `filtered`
/// `useState<{report, loading, error} | null>`. `None` on the dialog
/// means "all statuses" (the store list is the unfiltered view).
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffFilteredList {
    pub report: Option<HandoffListReport>,
    pub loading: bool,
    pub error: Option<String>,
}

/// `HandoffDetail` fetch state — the TS `report`/`loading`/`error`
/// triple keyed on `machine\nhandoffId` plus the `detailNonce`
/// invalidation signal. A nonce-only refetch keeps the previous
/// report rendered so the mutation dialog is not unmounted.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffDetailState {
    /// `${machine}\n${handoffId}` the held report belongs to.
    pub record_key: String,
    /// `detailNonce` the held/in-flight fetch ran under.
    pub nonce: u64,
    pub report: Option<HandoffStatusReport>,
    pub error: Option<String>,
    pub loading: bool,
}

/// `ResumeInfoSection` state — the collapsible provider resume
/// capability table; a pure surface fetch, never cached.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HandoffResumeState {
    pub open: bool,
    pub report: Option<HandoffResumeInfoReport>,
    pub loading: bool,
    pub error: Option<String>,
}

/// `HandoffMutationAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffMutationAction {
    Execute,
    Delegate,
    MergeBack,
}

impl HandoffMutationAction {
    /// The plugin command word.
    pub fn command(self) -> &'static str {
        match self {
            Self::Execute => "execute",
            Self::Delegate => "delegate",
            Self::MergeBack => "merge-back",
        }
    }

    /// `MUTATION_TITLES`.
    pub fn title(self) -> &'static str {
        match self {
            Self::Execute => "Execute handoff?",
            Self::Delegate => "Delegate from handoff?",
            Self::MergeBack => "Merge result back?",
        }
    }

    /// `MUTATION_CONFIRM`.
    pub fn confirm_label(self) -> &'static str {
        match self {
            Self::Execute => "Execute",
            Self::Delegate => "Delegate",
            Self::MergeBack => "Merge back",
        }
    }

    /// `MUTATION_DESCRIPTIONS`.
    pub fn description(self) -> &'static str {
        match self {
            Self::Execute => {
                "Runs the handoff end-to-end: staleness gate → strategy decision → target surface (optionally a remote saved machine) → agent.start → payload prompt → delivered. The record must be pending/ready with an ok transfer check; the plugin refuses stale sources before any mutation."
            }
            Self::Delegate => {
                "Creates a child handoff record (subagent_spawn) bound to this record's pane, then runs the normal execute pipeline as a new agent — unless 'record only' is set. Same-session only in v1; --remote is never sent."
            }
            Self::MergeBack => {
                "Creates a result record (subagent_result/merge_back) reporting on this child and delivers it via agent.prompt to the delegating agent's EXISTING pane — agent.start is never called on a pane that already runs an agent — unless 'record only' is set."
            }
        }
    }
}

/// `targetMode` select values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffTargetMode {
    Auto,
    Pane,
    Workspace,
    NewWorkspace,
    Worktree,
}

impl HandoffTargetMode {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::NewWorkspace,
        Self::Worktree,
        Self::Pane,
        Self::Workspace,
    ];

    /// Select-item label (TS `SelectItem` text).
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "plugin default",
            Self::NewWorkspace => "new workspace",
            Self::Worktree => "new worktree",
            Self::Pane => "existing pane…",
            Self::Workspace => "workspace tab…",
        }
    }
}

/// `HandoffMutationDialog` form state — every `useState` field plus
/// the busy/error/result slots. Strings stay raw text; parsing and
/// validation live in the methods below.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffMutationForm {
    pub action: HandoffMutationAction,
    pub task: String,
    pub link_note: String,
    /// `"inherit"` or a [`HANDOFF_STRATEGIES`] member.
    pub strategy: String,
    pub target_mode: HandoffTargetMode,
    pub pane_id: String,
    pub workspace_id: String,
    pub worktree_branch: String,
    pub worktree_base: String,
    pub provider: String,
    pub model: String,
    /// Raw `--wait-ms` text (empty = unset).
    pub wait_ms: String,
    /// `--remote` text (execute only, capability-gated).
    pub remote: String,
    pub cleanup_on_failure: bool,
    pub no_execute: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub result: Option<HandoffMutationResult>,
}

impl HandoffMutationForm {
    pub fn new(action: HandoffMutationAction) -> Self {
        Self {
            action,
            task: String::new(),
            link_note: String::new(),
            strategy: "inherit".to_string(),
            target_mode: HandoffTargetMode::Auto,
            pane_id: String::new(),
            workspace_id: String::new(),
            worktree_branch: String::new(),
            worktree_base: String::new(),
            provider: String::new(),
            model: String::new(),
            wait_ms: String::new(),
            remote: String::new(),
            cleanup_on_failure: false,
            no_execute: false,
            busy: false,
            error: None,
            result: None,
        }
    }

    pub fn is_execute(&self) -> bool {
        self.action == HandoffMutationAction::Execute
    }

    pub fn is_delegate(&self) -> bool {
        self.action == HandoffMutationAction::Delegate
    }

    /// `showsExecuteFlags = isExecute || isDelegate`.
    pub fn shows_execute_flags(&self) -> bool {
        matches!(
            self.action,
            HandoffMutationAction::Execute | HandoffMutationAction::Delegate
        )
    }

    /// `remoteSupported` — execute only AND `cap.execution` contains
    /// "remote".
    pub fn remote_supported(&self, execution: Option<&str>) -> bool {
        self.is_execute() && execution.is_some_and(|e| e.contains("remote"))
    }

    /// `waitRaw`/`waitNum` — `None` when the field is blank; `Some(n)`
    /// for a parsed number (validity checked separately).
    pub fn wait_ms_value(&self) -> Option<f64> {
        let raw = self.wait_ms.trim();
        if raw.is_empty() {
            return None;
        }
        raw.parse::<f64>().ok()
    }

    /// `waitValid` — blank is valid; otherwise a non-negative integer.
    pub fn wait_ms_valid(&self) -> bool {
        match self.wait_ms_value() {
            None => true,
            Some(n) => n.is_finite() && n.fract() == 0.0 && n >= 0.0,
        }
    }

    /// `targetValid` — pane/workspace modes require their id field.
    pub fn target_valid(&self) -> bool {
        (self.target_mode != HandoffTargetMode::Pane || !self.pane_id.trim().is_empty())
            && (self.target_mode != HandoffTargetMode::Workspace
                || !self.workspace_id.trim().is_empty())
    }

    /// `formValid`.
    pub fn form_valid(&self) -> bool {
        self.wait_ms_valid() && self.target_valid()
    }

    /// `targetChoice()`.
    pub fn target_choice(&self) -> HandoffTargetChoice {
        match self.target_mode {
            HandoffTargetMode::Pane => HandoffTargetChoice::Pane {
                pane_id: self.pane_id.trim().to_string(),
            },
            HandoffTargetMode::Workspace => HandoffTargetChoice::Workspace {
                workspace_id: self.workspace_id.trim().to_string(),
            },
            HandoffTargetMode::NewWorkspace => HandoffTargetChoice::NewWorkspace,
            HandoffTargetMode::Worktree => HandoffTargetChoice::Worktree {
                branch: {
                    let b = self.worktree_branch.trim();
                    (!b.is_empty()).then(|| b.to_string())
                },
                base: {
                    let b = self.worktree_base.trim();
                    (!b.is_empty()).then(|| b.to_string())
                },
            },
            HandoffTargetMode::Auto => HandoffTargetChoice::Auto,
        }
    }

    /// `execFlags()`.
    pub fn exec_flags(&self) -> HandoffExecuteFlags {
        HandoffExecuteFlags {
            target: Some(self.target_choice()),
            provider: {
                let p = self.provider.trim();
                (!p.is_empty()).then(|| p.to_string())
            },
            model: {
                let m = self.model.trim();
                (!m.is_empty()).then(|| m.to_string())
            },
            wait_ms: self.wait_ms_value().filter(|_| self.wait_ms_valid()),
            cleanup_on_failure: self.cleanup_on_failure,
        }
    }

    /// `strategy` arg value — `"inherit"` or an out-of-contract string
    /// maps to `None` (the TS `strategy === "inherit" ||
    /// !HANDOFF_STRATEGIES.includes(strategy) ? undefined : strategy`).
    fn strategy_arg(&self) -> Option<String> {
        let strategy = self.strategy.as_str();
        if strategy == "inherit" || !HANDOFF_STRATEGIES.contains(&strategy) {
            None
        } else {
            Some(strategy.to_string())
        }
    }

    fn non_empty(text: &str) -> Option<String> {
        let t = text.trim();
        (!t.is_empty()).then(|| t.to_string())
    }

    /// The `plugin_call` args for this form's action against
    /// `handoff_id` — the same argv the TS `submit` paths build via
    /// `executeHandoff`/`delegateHandoff`/`mergeBackHandoff`.
    pub fn mutation_args(&self, handoff_id: &str) -> Vec<String> {
        match self.action {
            HandoffMutationAction::Execute => {
                let remote = Self::non_empty(&self.remote);
                execute_args(handoff_id, &self.exec_flags(), remote.as_deref())
            }
            HandoffMutationAction::Delegate => delegate_args(
                handoff_id,
                &HandoffDelegateOptions {
                    task: Self::non_empty(&self.task),
                    strategy: self.strategy_arg(),
                    link_note: Self::non_empty(&self.link_note),
                    no_execute: self.no_execute,
                    flags: self.exec_flags(),
                },
            ),
            HandoffMutationAction::MergeBack => merge_back_args(
                handoff_id,
                &HandoffMergeBackOptions {
                    task: Self::non_empty(&self.task),
                    wait_ms: self.wait_ms_value().filter(|_| self.wait_ms_valid()),
                    link_note: Self::non_empty(&self.link_note),
                    no_execute: self.no_execute,
                },
            ),
        }
    }
}

/// `mutationIdentityLines` — the compact target-identity block the
/// confirmation dialog always shows before anything is sent.
pub fn mutation_identity_lines(record: &HandoffRecord) -> Vec<String> {
    let mut lines = vec![format!("record {} ({})", record.id, record.status)];
    if let Some(transfer) = &record.transfer {
        let mut parts: Vec<String> = Vec::new();
        if let Some(pane) = &transfer.pane_id {
            parts.push(format!("pane {pane}"));
        }
        if let Some(ws) = &transfer.workspace_id {
            parts.push(format!("ws {ws}"));
        }
        if let Some(host) = &transfer.host {
            parts.push(format!("host {host}"));
        }
        if let Some(session) = &transfer.herdr_session {
            parts.push(format!("session {session}"));
        }
        if !parts.is_empty() {
            lines.push(format!("source: {}", parts.join(" · ")));
        }
        if let Some(provider) = &transfer.provider_kind {
            lines.push(format!("provider {provider}"));
        }
        if let Some(cwd) = &transfer.cwd {
            lines.push(format!("cwd {cwd}"));
        }
        if let Some(value) = transfer
            .agent_session
            .as_ref()
            .and_then(|a| a.value.as_deref())
        {
            lines.push(format!("agent_session {value}"));
        }
    }
    if let Some(rel) = &record.relationship {
        lines.push(format!(
            "lineage {} → parent {}",
            rel.kind, rel.parent_id
        ));
    }
    lines
}

/// The open `HandoffsSurface` dialog's client-side state — capability
/// probe, status filter, selection/detail, resume-info section and
/// the mutation form. Machine status/list truth lives in
/// [`HandoffStore`], the same split as the TS store/component
/// boundary.
#[derive(Debug, Clone, PartialEq)]
pub struct HandoffDialog {
    pub machine: String,
    /// Surface capability probe (`handoffCapability`) — feeds the
    /// mutation gating and the contract line.
    pub capability: HandoffCapabilityProbe,
    /// `statusFilter` — `"all"` or one of [`HANDOFF_STATUSES`].
    pub status_filter: String,
    /// The lazy `list --status` refetch; `None` = unfiltered.
    pub filtered: Option<HandoffFilteredList>,
    /// Issued filter signature (`machine\nstatusFilter`) — stale
    /// responses drop like the TS `cancelled` cleanup.
    pub issued_filter_key: Option<String>,
    /// `selectedId` — the open record detail, if any.
    pub selected_id: Option<String>,
    /// `detailNonce` — bumped after a mutation so status refetches
    /// the post-mutation record.
    pub detail_nonce: u64,
    /// `HandoffDetail` fetch state for `selected_id`.
    pub detail: Option<HandoffDetailState>,
    /// `ResumeInfoSection` state.
    pub resume: HandoffResumeState,
    /// `HandoffMutationDialog` form state, when open.
    pub mutation: Option<HandoffMutationForm>,
}

impl HandoffDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            capability: HandoffCapabilityProbe::Probing,
            status_filter: "all".to_string(),
            filtered: None,
            issued_filter_key: None,
            selected_id: None,
            detail_nonce: 0,
            detail: None,
            resume: HandoffResumeState::default(),
            mutation: None,
        }
    }

    /// `cap` as the TS `HandoffCapability | null | undefined` —
    /// `None` = probing, `Some(None)` = boundary failure,
    /// `Some(Some(cap))` = parsed document.
    pub fn capability_lookup(&self) -> CapabilityLookup<'_> {
        match &self.capability {
            HandoffCapabilityProbe::Probing => None,
            HandoffCapabilityProbe::Failed => Some(None),
            HandoffCapabilityProbe::Ready(cap) => Some(Some(cap)),
        }
    }

    /// `cap.execution` for the remote-field gate.
    pub fn capability_execution(&self) -> Option<&str> {
        match &self.capability {
            HandoffCapabilityProbe::Ready(cap) => cap.execution.as_deref(),
            _ => None,
        }
    }

    /// The filter signature the issued `plugin_call`s carry.
    pub fn filter_key(&self) -> String {
        format!("{}\n{}", self.machine, self.status_filter)
    }

    /// Whether the lazy filtered `list --status` should (re)issue —
    /// `Some(key)` when the filter is not `"all"` and the issued key
    /// differs. The TS effect fires immediately on filter change (no
    /// debounce).
    pub fn filtered_due(&self) -> Option<String> {
        if self.status_filter == "all" {
            return None;
        }
        let key = self.filter_key();
        (self.issued_filter_key.as_deref() != Some(key.as_str())).then_some(key)
    }

    /// Record the issued filter signature after the `plugin_call`
    /// goes out; also clears the previous filtered state like the TS
    /// `setFiltered({report:null, loading:true, error:null})`.
    pub fn note_filtered_issued(&mut self, key: String) {
        self.issued_filter_key = Some(key);
        self.filtered = Some(HandoffFilteredList {
            report: None,
            loading: true,
            error: None,
        });
    }

    /// A filtered `list` response landed — keep it only when the
    /// issued signature still matches (the TS `cancelled` cleanup).
    /// Returns whether it applied.
    pub fn apply_filtered_report(&mut self, key: &str, report: HandoffListReport) -> bool {
        if self.issued_filter_key.as_deref() != Some(key) {
            return false;
        }
        if let Some(f) = &mut self.filtered {
            f.report = Some(report);
            f.loading = false;
            f.error = None;
        }
        true
    }

    /// A filtered `list` failure landed — same staleness rule.
    pub fn apply_filtered_error(&mut self, key: &str, error: String) -> bool {
        if self.issued_filter_key.as_deref() != Some(key) {
            return false;
        }
        self.filtered = Some(HandoffFilteredList {
            report: None,
            loading: false,
            error: Some(error),
        });
        true
    }

    /// `${machine}\n${handoffId}\n${detailNonce}` — the fetch
    /// signature for the open detail; `None` when nothing is
    /// selected.
    pub fn detail_key(&self) -> Option<String> {
        self.selected_id
            .as_ref()
            .map(|id| format!("{}\n{}\n{}", self.machine, id, self.detail_nonce))
    }

    /// Whether the `status` fetch for the selection is due — the TS
    /// `[machine, handoffId, refreshNonce]` effect reduced to a key
    /// compare. Returns the fetch key when due.
    pub fn detail_due(&self) -> Option<String> {
        let key = self.detail_key()?;
        let parts: Vec<&str> = key.split('\n').collect();
        if parts.len() != 3 {
            return None;
        }
        let record_key = format!("{}\n{}", parts[0], parts[1]);
        let nonce: u64 = parts[2].parse().unwrap_or(0);
        match &self.detail {
            Some(d) if d.record_key == record_key && d.nonce == nonce => None,
            _ => Some(key),
        }
    }

    /// The fetch started — mark loading, clear the error, and reset
    /// the report when the record key changed (the TS `detailKeyRef`
    /// reset); a nonce-only refetch keeps the previous report.
    pub fn note_detail_started(&mut self, key: &str) {
        let parts: Vec<&str> = key.split('\n').collect();
        if parts.len() != 3 {
            return;
        }
        let record_key = format!("{}\n{}", parts[0], parts[1]);
        let nonce: u64 = parts[2].parse().unwrap_or(0);
        let keep_report = self
            .detail
            .as_ref()
            .is_some_and(|d| d.record_key == record_key);
        self.detail = Some(HandoffDetailState {
            record_key,
            nonce,
            report: if keep_report {
                self.detail.as_ref().and_then(|d| d.report.clone())
            } else {
                None
            },
            error: None,
            loading: true,
        });
    }

    /// A `status` response landed — apply only while the fetch key is
    /// still current (the TS `cancelled` cleanup). Returns whether it
    /// applied.
    pub fn apply_detail_report(&mut self, key: &str, report: HandoffStatusReport) -> bool {
        if self.detail_key().as_deref() != Some(key) {
            return false;
        }
        if let Some(d) = &mut self.detail {
            d.report = Some(report);
            d.error = None;
            d.loading = false;
        }
        true
    }

    /// A `status` failure landed — same staleness rule.
    pub fn apply_detail_error(&mut self, key: &str, error: String) -> bool {
        if self.detail_key().as_deref() != Some(key) {
            return false;
        }
        if let Some(d) = &mut self.detail {
            d.error = Some(error);
            d.loading = false;
        }
        true
    }

    /// `onMutated` — bump `detailNonce` so the open detail refetches
    /// the post-mutation record (the list refresh is the caller's).
    pub fn note_mutated(&mut self) {
        self.detail_nonce += 1;
    }

    /// `ResumeInfoSection.load` — mark the fetch in flight.
    pub fn begin_resume(&mut self) {
        self.resume.loading = true;
        self.resume.error = None;
    }

    /// Whether the resume-info fetch should fire — the TS toggle
    /// loads when `report === null && !loading`.
    pub fn resume_due(&self) -> bool {
        self.resume.open && self.resume.report.is_none() && !self.resume.loading
    }

    /// Toggle the resume section; returns whether a fetch is now due
    /// (the caller issues it).
    pub fn toggle_resume(&mut self) -> bool {
        self.resume.open = !self.resume.open;
        self.resume_due()
    }

    /// Apply a `resume-info` response — staleness is the caller's
    /// dialog-open check (the section resets on machine change like
    /// the TS `[machine]` effect).
    pub fn apply_resume_report(&mut self, report: HandoffResumeInfoReport) {
        self.resume.report = Some(report);
        self.resume.loading = false;
        self.resume.error = None;
    }

    /// Apply a `resume-info` failure.
    pub fn apply_resume_error(&mut self, error: String) {
        self.resume.error = Some(error);
        self.resume.loading = false;
    }
}

/* ------------------------- surface presentation ----------------------- */

/// `formatTime` — ISO-8601 renders as `YYYY-MM-DD HH:MM`; anything
/// else (including `None`) stays verbatim like the TS `NaN` fallback.
pub fn format_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };
    let b = iso.as_bytes();
    if b.len() >= 16
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
    {
        let mut out = String::with_capacity(16);
        out.push_str(&iso[..10]);
        out.push(' ');
        out.push_str(&iso[11..16]);
        return out;
    }
    iso.to_string()
}

/// `handoffStatus` → badge variant name (`pending`→neutral,
/// `ready`→info, `delivered`→warning, `done`→success, `failed`→error,
/// else neutral).
pub fn handoff_status_variant(status: &str) -> &'static str {
    match status {
        "ready" => "info",
        "delivered" => "warning",
        "done" => "success",
        "failed" => "error",
        _ => "neutral",
    }
}

/// `checkStatus` → badge variant name (`ok`/`resolved`→success,
/// `stale`/`missing_ref`→warning, `unchecked`/`external`→neutral,
/// `error`→error, else neutral).
pub fn check_status_variant(state: &str) -> &'static str {
    match state {
        "ok" | "resolved" => "success",
        "stale" | "missing_ref" => "warning",
        "error" => "error",
        _ => "neutral",
    }
}

/// `resumeStatus` → badge variant name (`supported`→success,
/// `unsupported`→neutral, `unknown`→warning, else neutral).
pub fn resume_status_variant(status: &str) -> &'static str {
    match status {
        "supported" => "success",
        "unknown" => "warning",
        _ => "neutral",
    }
}

/// `refSummary` — one-line payload-ref label.
pub fn ref_summary(refr: &HandoffPayloadRef) -> String {
    match refr.kind.as_str() {
        "conversation_session" => refr
            .session_key
            .clone()
            .unwrap_or_else(|| "conversation session".to_string()),
        "checkpoint" => format!("checkpoint {}", refr.id.as_deref().unwrap_or("?")),
        "handoff_record" => format!("handoff {}", refr.id.as_deref().unwrap_or("?")),
        "external" => format!(
            "{}: {}",
            refr.target.as_deref().unwrap_or("external"),
            refr.value.as_deref().unwrap_or("?")
        ),
        kind => match &refr.plugin {
            Some(plugin) => format!("{kind} ({plugin})"),
            None => kind.to_string(),
        },
    }
}

/// `itemTargetLabel` — executed pane > hinted pane > workspace >
/// provider hint.
pub fn item_target_label(item: &HandoffListItem) -> Option<String> {
    if let Some(pane) = &item.target_pane_id {
        return Some(pane.clone());
    }
    if let Some(target) = &item.target {
        if let Some(pane) = &target.pane_id {
            return Some(pane.clone());
        }
        if let Some(ws) = &target.workspace_id {
            return Some(ws.clone());
        }
        if let Some(hint) = &target.provider_hint {
            return Some(format!("hint:{hint}"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.handoff/v1";

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    fn agent_session() -> Value {
        json!({"agent": "claude", "kind": "session", "value": "sess-uuid-1"})
    }

    fn transfer() -> Value {
        json!({
            "host": "macbook",
            "herdr_session": "default",
            "session_key": "macbook /Users/x/.config/herdr/herdr.sock",
            "workspace_id": "w1",
            "tab_id": "w1:t1",
            "pane_id": "w1:p1",
            "cwd": "/repo",
            "provider_kind": "claude",
            "agent_session": agent_session(),
            "state_change_seq": 7,
        })
    }

    fn relationship() -> Value {
        json!({
            "kind": "subagent_spawn",
            "parent_id": "ho-parent-1",
            "note": "delegated bounded task",
        })
    }

    fn payload() -> Value {
        json!({
            "refs": [
                {
                    "kind": "conversation_session",
                    "plugin": "rebuildup.conversations",
                    "session_key": "claude:sess-uuid-1",
                    "event_refs": ["u-1"],
                },
                {"kind": "checkpoint", "plugin": "rebuildup.checkpoints", "id": "m2x-abc"},
                {"kind": "handoff_record", "plugin": "rebuildup.handoff", "id": "ho-parent-1"},
                {"kind": "external", "target": "uri", "value": "https://example.com/issue/9", "label": "ticket"},
                {"kind": "future_ref_kind", "plugin": "rebuildup.future"},
            ],
            "excerpt": {"text": "bounded note", "truncated": false, "source": "note"},
            "requirements": ["keep the API stable"],
        })
    }

    fn execution() -> Value {
        json!({
            "decided_at": "2026-02-01T00:05:00.000Z",
            "strategy_used": "portable_context",
            "provider_kind": "claude",
            "decision": "provider \"claude\" supports native resume; session id known",
            "resume_args": ["--resume", "sess-uuid-1"],
            "target": {"pane_id": "w9:p1", "workspace_id": "w9", "tab_id": "w9:t1", "created": true},
            "agent": {
                "name": "handoff ho-child-1",
                "kind": "claude",
                "pane_id": "w9:p1",
                "agent_session": agent_session(),
                "state_change_seq": 5,
                "agent_status": "working",
            },
            "prompt": {"delivered_at": "2026-02-01T00:06:00.000Z", "chars": 4210, "waited": true},
            "error": null,
            "cleaned_up": false,
            "observed": {"agent_status": "done", "pane_present": true, "checked_at": "2026-02-01T00:20:00.000Z"},
            "remote": {
                "machine_id": "m1",
                "label": "Lab Box",
                "target": "lab.example.com",
                "session": "agents",
                "enabled": true,
                "probed_at": "2026-02-01T00:04:00.000Z",
                "server_version": "0.9.5",
                "protocol": 22,
            },
            "worktree": {"path": "/repo-wt", "branch": "handoff/x", "is_linked_worktree": true, "workspace_id": "w9"},
        })
    }

    fn record() -> Value {
        json!({
            "contract": CONTRACT,
            "id": "ho-child-1",
            "created_at": "2026-02-01T00:00:00.000Z",
            "updated_at": "2026-02-01T00:06:00.000Z",
            "status": "delivered",
            "strategy": "native_resume",
            "transfer": transfer(),
            "target": {"provider_hint": "claude.openrouter"},
            "relationship": relationship(),
            "payload": payload(),
            "execution": execution(),
        })
    }

    fn list_item() -> Value {
        json!({
            "id": "ho-child-1",
            "status": "delivered",
            "strategy": "native_resume",
            "created_at": "2026-02-01T00:00:00.000Z",
            "updated_at": "2026-02-01T00:06:00.000Z",
            "relationship": relationship(),
            "child_count": 2,
            "transfer": {
                "host": "macbook",
                "herdr_session": "default",
                "workspace_id": "w1",
                "tab_id": "w1:t1",
                "pane_id": "w1:p1",
                "provider_kind": "claude",
                "agent_session": agent_session(),
                "state_change_seq": 7,
            },
            "target": null,
            "target_pane_id": "w9:p1",
            "ref_count": 5,
            "has_excerpt": true,
            "transfer_check": {"state": "ok"},
        })
    }

    fn list_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "list",
            "total": 3,
            "count": 2,
            "truncated": true,
            "items": [list_item(), {"junk": true}],
            "state_file": "/state/plugins/rebuildup.handoff/state.json",
            "generated_at": "2026-02-01T01:00:00.000Z",
        })
    }

    fn empty_list_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "list",
            "total": 0,
            "count": 0,
            "truncated": false,
            "items": [],
            "state_file": "/state/plugins/rebuildup.handoff/state.json",
            "generated_at": "2026-02-01T01:00:00.000Z",
        })
    }

    fn status_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "status",
            "handoff": record(),
            "lineage": {
                "relationship": relationship(),
                "parent": {"id": "ho-parent-1", "status": "done", "missing": false},
                "parent_missing": false,
                "children": [
                    {"id": "ho-grandchild-1", "status": "pending", "kind": "subagent_result", "created_at": "2026-02-01T02:00:00.000Z"},
                ],
            },
            "transfer_check": {"state": "ok"},
            "target_check": {
                "state": "ok",
                "reason": null,
                "agent_status": "working",
                "pane_present": true,
                "agent_session": agent_session(),
                "state_change_seq": 9,
            },
            "remote_check": {
                "state": "ok",
                "machine_id": "m1",
                "label": "Lab Box",
                "target": "lab.example.com",
                "session": "agents",
                "server_version": "0.9.5",
                "protocol": 22,
            },
            "payload_resolution": [
                {"ref": payload()["refs"][0], "state": "resolved", "detail": "session claude:sess-uuid-1 present in conversations index"},
                {"ref": payload()["refs"][1], "state": "missing_ref", "detail": "checkpoint m2x-abc absent from checkpoints state"},
                {"ref": payload()["refs"][2], "state": "error", "detail": "handoff state unreadable"},
                {"ref": payload()["refs"][3], "state": "external", "detail": "uri: https://example.com/issue/9 (not fetched or verified)"},
                {"ref": payload()["refs"][4], "state": "unchecked", "detail": "owner cannot prove absence"},
            ],
            "missing_refs": 1,
            "state_file": "/state/plugins/rebuildup.handoff/state.json",
            "generated_at": "2026-02-01T01:00:00.000Z",
        })
    }

    fn resume_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "resume-info",
            "providers": [
                {
                    "kind": "claude",
                    "native_resume": "supported",
                    "session_id_source": "agent_session.value",
                    "resume_args_template": ["--resume", "{session_id}"],
                    "model_flag": "--model",
                    "notes": "claude CLI accepts `--resume <session-id>`",
                },
                {
                    "kind": "codex",
                    "native_resume": "supported",
                    "session_id_source": "agent_session.value",
                    "resume_args_template": ["resume", "{session_id}"],
                    "model_flag": "--model",
                    "notes": "codex CLI `resume <SESSION_ID>` subcommand",
                },
                {"junk": true},
            ],
            "notes": ["unknown providers fall back to portable_context"],
            "generated_at": "2026-02-01T01:00:00.000Z",
        })
    }

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "plugin": "rebuildup.handoff",
            "version": "0.6.0",
            "commands": [
                "create", "list", "status", "execute", "resume-info",
                "remote-probe", "delegate", "merge-back", "capability",
            ],
            "actions": [],
            "events": [],
            "startup": [],
            "execution": "same_host_and_remote_saved_machines",
            "generated_at": "2026-02-01T00:00:00.000Z",
        })
    }

    #[test]
    fn constants_match_pinned_contract() {
        assert_eq!(HANDOFF_PLUGIN_ID, "rebuildup.handoff");
        assert_eq!(HANDOFF_CONTRACT_PREFIX, "herdr-plugins.handoff/");
        assert_eq!(HANDOFF_MUTATION_COMMANDS, ["execute", "delegate", "merge-back"]);
        assert_eq!(
            HANDOFF_STRATEGIES,
            ["native_resume", "portable_context", "checkpoint_ref", "manual"]
        );
    }

    #[test]
    fn list_argv() {
        assert_eq!(list_args(&ListArgs::default()), Vec::<String>::new());
        assert_eq!(
            list_args(&ListArgs {
                status: Some("pending".to_string()),
                limit: Some(100.0),
            }),
            v(&["--status", "pending", "--limit", "100"])
        );
        assert_eq!(
            list_args(&ListArgs {
                status: Some(String::new()),
                limit: Some(0.0),
            }),
            Vec::<String>::new()
        );
        assert_eq!(
            list_args(&ListArgs {
                status: None,
                limit: Some(501.0),
            }),
            Vec::<String>::new()
        );
        assert_eq!(
            list_args(&ListArgs {
                status: None,
                limit: Some(1.5),
            }),
            Vec::<String>::new()
        );
    }

    #[test]
    fn status_argv_always_carries_no_reconcile() {
        assert_eq!(status_args("ho-abc"), v(&["ho-abc", "--no-reconcile"]));
    }

    #[test]
    fn resume_info_argv() {
        assert_eq!(resume_info_args(None), Vec::<String>::new());
        assert_eq!(resume_info_args(Some("claude")), v(&["--provider", "claude"]));
        assert_eq!(resume_info_args(Some("")), Vec::<String>::new());
    }

    #[test]
    fn execute_argv() {
        assert_eq!(execute_args("ho-1", &HandoffExecuteFlags::default(), None), v(&["ho-1"]));
        let flags = HandoffExecuteFlags {
            target: Some(HandoffTargetChoice::Worktree {
                branch: Some("handoff/x".to_string()),
                base: Some("main".to_string()),
            }),
            provider: Some("claude.openrouter".to_string()),
            model: Some("opus".to_string()),
            wait_ms: Some(30000.0),
            cleanup_on_failure: true,
        };
        assert_eq!(
            execute_args("ho-1", &flags, Some("lab-box")),
            v(&[
                "ho-1", "--remote", "lab-box", "--worktree", "--worktree-branch",
                "handoff/x", "--worktree-base", "main", "--provider", "claude.openrouter",
                "--model", "opus", "--wait-ms", "30000", "--cleanup-on-failure",
            ])
        );
        let pane = HandoffExecuteFlags {
            target: Some(HandoffTargetChoice::Pane {
                pane_id: "w1:p2".to_string(),
            }),
            ..Default::default()
        };
        assert_eq!(execute_args("ho-1", &pane, None), v(&["ho-1", "--target-pane", "w1:p2"]));
        let ws = HandoffExecuteFlags {
            target: Some(HandoffTargetChoice::Workspace {
                workspace_id: "w9".to_string(),
            }),
            ..Default::default()
        };
        assert_eq!(
            execute_args("ho-1", &ws, None),
            v(&["ho-1", "--target-workspace", "w9"])
        );
        let nw = HandoffExecuteFlags {
            target: Some(HandoffTargetChoice::NewWorkspace),
            ..Default::default()
        };
        assert_eq!(execute_args("ho-1", &nw, None), v(&["ho-1", "--new-workspace"]));
        // auto emits nothing; empty strings never become flags.
        let auto = HandoffExecuteFlags {
            target: Some(HandoffTargetChoice::Auto),
            ..Default::default()
        };
        assert_eq!(execute_args("ho-1", &auto, Some("")), v(&["ho-1"]));
        let bad_wait = HandoffExecuteFlags {
            wait_ms: Some(-1.0),
            ..Default::default()
        };
        assert_eq!(execute_args("ho-1", &bad_wait, None), v(&["ho-1"]));
        let frac_wait = HandoffExecuteFlags {
            wait_ms: Some(1.5),
            ..Default::default()
        };
        assert_eq!(execute_args("ho-1", &frac_wait, None), v(&["ho-1"]));
    }

    #[test]
    fn delegate_argv() {
        assert_eq!(delegate_args("ho-parent", &HandoffDelegateOptions::default()), v(&["ho-parent"]));
        let opts = HandoffDelegateOptions {
            task: Some("bounded task".to_string()),
            strategy: Some("native_resume".to_string()),
            link_note: Some("spawn for review".to_string()),
            no_execute: true,
            flags: HandoffExecuteFlags {
                target: Some(HandoffTargetChoice::Worktree {
                    branch: None,
                    base: None,
                }),
                wait_ms: Some(5000.0),
                ..Default::default()
            },
        };
        assert_eq!(
            delegate_args("ho-parent", &opts),
            v(&[
                "ho-parent", "--task", "bounded task", "--strategy", "native_resume",
                "--link-note", "spawn for review", "--worktree", "--wait-ms", "5000",
                "--no-execute",
            ])
        );
        // checkpoint_ref/manual are refused by the execute pipeline;
        // an out-of-contract strategy string is dropped, never emitted.
        let bogus = HandoffDelegateOptions {
            strategy: Some("bogus".to_string()),
            ..Default::default()
        };
        assert_eq!(delegate_args("ho-p", &bogus), v(&["ho-p"]));
        let checkpoint = HandoffDelegateOptions {
            strategy: Some("checkpoint_ref".to_string()),
            ..Default::default()
        };
        assert_eq!(
            delegate_args("ho-p", &checkpoint),
            v(&["ho-p", "--strategy", "checkpoint_ref"])
        );
    }

    #[test]
    fn merge_back_argv() {
        assert_eq!(
            merge_back_args("ho-child", &HandoffMergeBackOptions::default()),
            v(&["ho-child"])
        );
        let opts = HandoffMergeBackOptions {
            task: Some("done: fixed the bug".to_string()),
            wait_ms: Some(10000.0),
            link_note: Some("result".to_string()),
            no_execute: true,
        };
        assert_eq!(
            merge_back_args("ho-child", &opts),
            v(&[
                "ho-child", "--task", "done: fixed the bug", "--wait-ms", "10000",
                "--link-note", "result", "--no-execute",
            ])
        );
        let bad_wait = HandoffMergeBackOptions {
            wait_ms: Some(-1.0),
            ..Default::default()
        };
        assert_eq!(merge_back_args("ho-child", &bad_wait), v(&["ho-child"]));
    }

    #[test]
    fn list_parses_items_relationship_staleness_truncation() {
        let report = list_from_doc(&list_doc()).expect("list doc");
        assert_eq!(report.total, 3.0);
        assert_eq!(report.count, 2.0);
        assert!(report.truncated);
        assert_eq!(report.items.len(), 1);
        let item = &report.items[0];
        assert_eq!(item.id, "ho-child-1");
        assert_eq!(item.status, "delivered");
        assert_eq!(
            item.relationship.as_ref().map(|r| r.kind.as_str()),
            Some("subagent_spawn")
        );
        assert_eq!(
            item.relationship.as_ref().map(|r| r.parent_id.as_str()),
            Some("ho-parent-1")
        );
        assert_eq!(item.child_count, 2.0);
        assert_eq!(item.transfer_check.state, "ok");
        assert_eq!(item.target_pane_id.as_deref(), Some("w9:p1"));
        assert_eq!(item.ref_count, 5.0);
        assert!(item.has_excerpt);
        assert_eq!(
            item.transfer.as_ref().and_then(|t| t.pane_id.as_deref()),
            Some("w1:p1")
        );
        assert_eq!(
            item.transfer
                .as_ref()
                .and_then(|t| t.agent_session.as_ref())
                .and_then(|a| a.value.as_deref()),
            Some("sess-uuid-1")
        );
    }

    #[test]
    fn empty_list_stays_honest() {
        let report = list_from_doc(&empty_list_doc()).expect("empty list");
        assert_eq!(report.total, 0.0);
        assert!(report.items.is_empty());
        assert!(!report.truncated);
    }

    #[test]
    fn list_rejects_foreign_contract_and_missing_items() {
        assert!(list_from_doc(&json!({"contract": "herdr-plugins.usage/v1", "items": []})).is_none());
        assert!(list_from_doc(&json!({"contract": CONTRACT})).is_none());
        assert!(list_from_doc(&json!({"contract": CONTRACT, "items": "x"})).is_none());
        assert!(list_from_doc(&json!({})).is_none());
    }

    #[test]
    fn record_parser_keeps_payload_refs_execution_lineage() {
        let record = record_from_doc(&record()).expect("record");
        assert_eq!(record.id, "ho-child-1");
        assert_eq!(record.status, "delivered");
        assert_eq!(record.strategy.as_deref(), Some("native_resume"));
        assert!(record
            .transfer
            .as_ref()
            .and_then(|t| t.session_key.as_deref())
            .is_some_and(|k| k.contains("herdr.sock")));
        assert_eq!(
            record
                .transfer
                .as_ref()
                .and_then(|t| t.state_change_seq),
            Some(7.0)
        );
        assert_eq!(
            record.target.as_ref().and_then(|t| t.provider_hint.as_deref()),
            Some("claude.openrouter")
        );
        assert_eq!(record.payload.refs.len(), 5);
        // Unknown future ref kinds survive with kind verbatim, null details.
        let future = &record.payload.refs[4];
        assert_eq!(future.kind, "future_ref_kind");
        assert!(future.session_key.is_none());
        assert!(future.value.is_none());
        assert_eq!(
            record.payload.excerpt.as_ref().map(|e| e.text.as_str()),
            Some("bounded note")
        );
        assert_eq!(record.payload.requirements, ["keep the API stable"]);
        let exec = record.execution.as_ref().expect("execution");
        assert_eq!(exec.strategy_used.as_deref(), Some("portable_context"));
        assert!(exec
            .decision
            .as_deref()
            .is_some_and(|d| d.contains("native resume")));
        assert_eq!(
            exec.resume_args.as_deref(),
            Some(&["--resume".to_string(), "sess-uuid-1".to_string()][..])
        );
        assert_eq!(
            exec.target.as_ref().and_then(|t| t.pane_id.as_deref()),
            Some("w9:p1")
        );
        assert!(exec.target.as_ref().is_some_and(|t| t.created));
        assert_eq!(
            exec.agent.as_ref().and_then(|a| a.agent_status.as_deref()),
            Some("working")
        );
        assert_eq!(
            exec.prompt.as_ref().and_then(|p| p.chars),
            Some(4210.0)
        );
        assert!(exec.error.is_none());
        assert!(!exec.cleaned_up);
        assert_eq!(
            exec.observed.as_ref().and_then(|o| o.agent_status.as_deref()),
            Some("done")
        );
        assert_eq!(
            exec.remote.as_ref().and_then(|r| r.machine_id.as_deref()),
            Some("m1")
        );
        assert!(exec.remote.as_ref().is_some_and(|r| r.enabled));
        assert_eq!(
            exec.worktree.as_ref().and_then(|w| w.branch.as_deref()),
            Some("handoff/x")
        );
    }

    #[test]
    fn record_without_execution_parses_null() {
        let mut doc = record();
        doc.as_object_mut().unwrap().remove("execution");
        doc["status"] = json!("pending");
        let record = record_from_doc(&doc).expect("record");
        assert!(record.execution.is_none());
        assert_eq!(record.status, "pending");
    }

    #[test]
    fn status_parses_checks_lineage_resolutions_missing_refs() {
        let report = status_from_doc(&status_doc()).expect("status");
        assert_eq!(report.handoff.id, "ho-child-1");
        assert_eq!(report.transfer_check.state, "ok");
        assert_eq!(report.target_check.as_ref().map(|c| c.state.as_str()), Some("ok"));
        assert_eq!(
            report.target_check.as_ref().and_then(|c| c.agent_status.as_deref()),
            Some("working")
        );
        assert_eq!(
            report
                .target_check
                .as_ref()
                .and_then(|c| c.state_change_seq),
            Some(9.0)
        );
        assert_eq!(
            report.remote_check.as_ref().and_then(|c| c.machine_id.as_deref()),
            Some("m1")
        );
        assert_eq!(
            report.lineage.as_ref().and_then(|l| l.parent.as_ref()).map(|p| p.id.as_str()),
            Some("ho-parent-1")
        );
        assert_eq!(
            report.lineage.as_ref().map(|l| l.parent_missing),
            Some(false)
        );
        assert_eq!(
            report.lineage.as_ref().map(|l| l.children.len()),
            Some(1)
        );
        assert_eq!(
            report
                .lineage
                .as_ref()
                .and_then(|l| l.children.first())
                .and_then(|c| c.kind.as_deref()),
            Some("subagent_result")
        );
        let resolutions = report.payload_resolution.as_ref().expect("resolutions");
        assert_eq!(resolutions.len(), 5);
        // Every contract resolution state survives verbatim — error is
        // never collapsed into missing_ref.
        let states: Vec<&str> = resolutions.iter().map(|r| r.state.as_str()).collect();
        assert_eq!(
            states,
            ["resolved", "missing_ref", "error", "external", "unchecked"]
        );
        assert_eq!(
            resolutions[2].detail.as_deref(),
            Some("handoff state unreadable")
        );
        assert_eq!(report.missing_refs, Some(1.0));
    }

    #[test]
    fn status_tolerates_absent_optional_blocks() {
        let minimal = json!({
            "contract": CONTRACT,
            "command": "status",
            "handoff": {"id": "ho-x", "status": "pending"},
            "transfer_check": {"state": "unchecked", "reason": "snapshot_unavailable"},
            "payload_resolution": null,
            "missing_refs": null,
        });
        let report = status_from_doc(&minimal).expect("minimal status");
        assert_eq!(report.handoff.id, "ho-x");
        assert_eq!(report.transfer_check.reason.as_deref(), Some("snapshot_unavailable"));
        assert!(report.payload_resolution.is_none());
        assert!(report.missing_refs.is_none());
        assert!(report.lineage.is_none());
        assert!(report.target_check.is_none());
    }

    #[test]
    fn status_rejects_foreign_contract_and_missing_record() {
        assert!(status_from_doc(&json!({"contract": "other/v9", "handoff": record()})).is_none());
        assert!(status_from_doc(&json!({"contract": CONTRACT})).is_none());
        assert!(status_from_doc(&json!({"contract": CONTRACT, "handoff": {"status": "pending"}})).is_none());
    }

    #[test]
    fn resume_info_parses_provider_table_verbatim() {
        let report = resume_info_from_doc(&resume_doc()).expect("resume info");
        assert_eq!(report.providers.len(), 2);
        let claude = &report.providers[0];
        assert_eq!(claude.kind, "claude");
        assert_eq!(claude.native_resume, "supported");
        assert_eq!(claude.session_id_source.as_deref(), Some("agent_session.value"));
        assert_eq!(
            claude.resume_args_template.as_deref(),
            Some(&["--resume".to_string(), "{session_id}".to_string()][..])
        );
        assert_eq!(claude.model_flag.as_deref(), Some("--model"));
        assert!(report.notes[0].contains("portable_context"));
        assert!(resume_info_from_doc(&json!({"contract": "other/v9", "providers": []})).is_none());
        assert!(resume_info_from_doc(&json!({"contract": CONTRACT})).is_none());
        assert!(resume_info_from_doc(&json!({"contract": CONTRACT, "providers": "x"})).is_none());
    }

    #[test]
    fn capability_parses_v1_document() {
        let cap = capability_from_doc(&capability_doc()).expect("capability");
        assert_eq!(cap.version, "0.6.0");
        assert_eq!(
            cap.execution.as_deref(),
            Some("same_host_and_remote_saved_machines")
        );
        assert!(cap.commands.contains("list"));
        assert!(cap.commands.contains("status"));
        assert!(cap.commands.contains("resume-info"));
        assert!(cap.commands.contains("execute"));
        // The pinned v0.9.0 capability predates mutation_commands (#224);
        // the field is absent → has_mutation_commands false, empty set.
        assert!(!cap.has_mutation_commands);
        assert!(cap.mutation_commands.is_empty());
        assert_eq!(supports(Some(Some(&cap)), "list"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "status"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "resume-info"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "nope"), Some(false));
    }

    #[test]
    fn capability_rejects_foreign_contract() {
        assert!(capability_from_doc(&json!({"contract": "herdr-plugins.usage/v1"})).is_none());
        assert!(capability_from_doc(&json!({"contract": CONTRACT})).is_some());
        // Unlike data docs the contract key is REQUIRED for capability.
        assert!(capability_from_doc(&json!({"commands": ["list"]})).is_none());
    }

    #[test]
    fn mutation_gating() {
        let cap = capability_from_doc(&capability_doc()).expect("capability");
        // Pinned plugin (no mutation_commands field): allowlist +
        // advertised commands decide.
        for command in ["execute", "delegate", "merge-back"] {
            assert_eq!(supports_mutation(Some(Some(&cap)), command), Some(true));
        }
        for command in [
            "create", "list", "status", "resume-info", "remote-probe", "capability", "nope",
        ] {
            assert_eq!(supports_mutation(Some(Some(&cap)), command), Some(false));
        }
        // Plugin ≥ v0.7.0 advertises mutation_commands: membership there
        // is additionally required.
        let with_mutations = capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": ["capability", "list", "status", "resume-info", "execute", "delegate", "merge-back"],
            "mutation_commands": ["create", "status", "execute"],
        }))
        .expect("cap with mutations");
        assert!(with_mutations.has_mutation_commands);
        assert_eq!(supports_mutation(Some(Some(&with_mutations)), "execute"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&with_mutations)), "delegate"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&with_mutations)), "merge-back"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&with_mutations)), "create"), Some(false));
        let commands_only = capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": ["list", "status", "execute"],
            "mutation_commands": [],
        }))
        .expect("commands only");
        assert_eq!(supports_mutation(Some(Some(&commands_only)), "execute"), Some(false));
        // Probe states mirror supports: None = probing.
        assert_eq!(supports_mutation(None, "execute"), None);
        assert_eq!(supports_mutation(Some(None), "execute"), Some(false));
        assert_eq!(supports_mutation(Some(None), "list"), Some(false));
    }

    #[test]
    fn mutation_result_parsing() {
        let execute_doc = json!({
            "contract": CONTRACT,
            "command": "execute",
            "outcome": "delivered",
            "handoff": record(),
            "remote": {
                "machine_id": "m1",
                "label": "Lab Box",
                "target": "lab.example.com",
                "session": "agents",
                "enabled": true,
                "probed_at": "2026-02-01T00:04:00.000Z",
                "server_version": "0.9.5",
                "protocol": 22,
            },
            "state_file": "/state/plugins/rebuildup.handoff/state.json",
            "generated_at": "2026-02-01T01:00:00.000Z",
        });
        let result = mutation_from_doc(&execute_doc, "execute").expect("execute result");
        assert_eq!(result.command, "execute");
        assert_eq!(result.outcome.as_deref(), Some("delivered"));
        assert!(!result.dry_run);
        assert_eq!(result.record.id, "ho-child-1");
        assert_eq!(result.record.status, "delivered");
        assert_eq!(
            result
                .record
                .execution
                .as_ref()
                .and_then(|e| e.target.as_ref())
                .and_then(|t| t.pane_id.as_deref()),
            Some("w9:p1")
        );
        assert_eq!(
            result.remote.as_ref().and_then(|r| r.machine_id.as_deref()),
            Some("m1")
        );
        assert_eq!(
            result.remote.as_ref().and_then(|r| r.label.as_deref()),
            Some("Lab Box")
        );
        assert!(result.parent_id.is_none());
        assert!(result.child_id.is_none());

        let delegate = mutation_from_doc(
            &json!({
                "contract": CONTRACT,
                "command": "delegate",
                "outcome": "recorded",
                "handoff": {"id": "ho-new-child", "status": "pending"},
                "parent": "ho-child-1",
            }),
            "delegate",
        )
        .expect("delegate result");
        assert_eq!(delegate.outcome.as_deref(), Some("recorded"));
        assert_eq!(delegate.parent_id.as_deref(), Some("ho-child-1"));
        assert_eq!(delegate.record.id, "ho-new-child");

        let merge_back = mutation_from_doc(
            &json!({
                "contract": CONTRACT,
                "command": "merge-back",
                "outcome": "delivered",
                "handoff": {"id": "ho-result-1", "status": "delivered"},
                "child": "ho-child-1",
                "parent": "ho-parent-1",
            }),
            "merge-back",
        )
        .expect("merge-back result");
        assert_eq!(merge_back.child_id.as_deref(), Some("ho-child-1"));
        assert_eq!(merge_back.parent_id.as_deref(), Some("ho-parent-1"));
        assert!(merge_back.remote.is_none());

        let dry = mutation_from_doc(
            &json!({
                "contract": CONTRACT,
                "command": "execute",
                "dry_run": true,
                "handoff": {"id": "ho-x", "status": "pending"},
                "plan": {"surface": "workspace"},
            }),
            "execute",
        )
        .expect("dry run");
        assert!(dry.dry_run);
        assert_eq!(dry.outcome.as_deref(), Some("dry_run"));
        assert_eq!(dry.record.id, "ho-x");

        assert!(mutation_from_doc(
            &json!({"contract": "other/v9", "command": "execute", "handoff": record()}),
            "execute"
        )
        .is_none());
        assert!(mutation_from_doc(&execute_doc, "delegate").is_none());
        assert!(mutation_from_doc(
            &json!({"contract": CONTRACT, "command": "execute", "outcome": "done"}),
            "execute"
        )
        .is_none());
        assert!(mutation_from_doc(
            &json!({"contract": CONTRACT, "command": "execute"}),
            "execute"
        )
        .is_none());
    }

    #[test]
    fn classify_boundary_codes() {
        for (code, reason) in [
            ("plugin_not_installed", HandoffUnavailableReason::NotInstalled),
            ("plugin_disabled", HandoffUnavailableReason::Disabled),
            ("plugin_incompatible", HandoffUnavailableReason::Incompatible),
            ("plugin_unsupported_command", HandoffUnavailableReason::Incompatible),
            ("plugin_bad_output", HandoffUnavailableReason::Incompatible),
            ("plugin_host_unreachable", HandoffUnavailableReason::Unreachable),
            ("connect_failed", HandoffUnavailableReason::Unreachable),
            ("unreachable", HandoffUnavailableReason::Unreachable),
            ("machine_unavailable", HandoffUnavailableReason::Unreachable),
            ("plugin_timeout", HandoffUnavailableReason::Unreachable),
        ] {
            assert_eq!(classify_handoff_error(code, "boom").reason, reason, "{code}");
        }
    }

    #[test]
    fn classify_plugin_kinds_stay_error() {
        for code in ["handoff_not_found", "unsupported_strategy", "other_session", "usage"] {
            let classified = classify_handoff_error(code, "plugin said no");
            assert_eq!(classified.reason, HandoffUnavailableReason::Error);
            assert_eq!(classified.detail, "plugin said no");
        }
        assert_eq!(
            classify_handoff_error("plain_failure", "plain failure").reason,
            HandoffUnavailableReason::Error
        );
    }

    #[test]
    fn error_hint_verbatim() {
        let fields = json!({"hint": "run `rebuildup.handoff create` first", "extra": 1});
        assert_eq!(
            error_hint(Some(&fields)).as_deref(),
            Some("run `rebuildup.handoff create` first")
        );
        assert!(error_hint(None).is_none());
        assert!(error_hint(Some(&json!({"extra": 1}))).is_none());
    }

    #[test]
    fn error_text_composes_reason_detail_hint() {
        let classified = ClassifiedHandoffError {
            reason: HandoffUnavailableReason::Error,
            detail: "plugin said no".to_string(),
        };
        assert_eq!(error_text(&classified, Some("try again")), "error — plugin said no (try again)");
        assert_eq!(error_text(&classified, None), "error — plugin said no");
        let empty = ClassifiedHandoffError {
            reason: HandoffUnavailableReason::NotInstalled,
            detail: String::new(),
        };
        assert_eq!(error_text(&empty, None), "not_installed");
        assert_eq!(list_error_text(&classified), "error — plugin said no");
    }

    #[test]
    fn capability_ok_requires_prefix_and_required_commands() {
        assert!(capability_ok(&json!({"contract": "herdr-plugins.handoff/v1", "commands": ["list", "status", "resume-info"]})).is_some());
        assert!(capability_ok(&json!({"contract": "herdr-plugins.usage/v1", "commands": ["list", "status", "resume-info"]})).is_none());
        assert!(capability_ok(&json!({"contract": CONTRACT, "commands": ["list"]})).is_none());
        assert!(capability_ok(&json!({"commands": ["list", "status", "resume-info"]})).is_none());
    }

    #[test]
    fn mutation_form_args_and_validation() {
        let mut form = HandoffMutationForm::new(HandoffMutationAction::Execute);
        form.remote = "lab-box".to_string();
        form.target_mode = HandoffTargetMode::Worktree;
        form.worktree_branch = "handoff/x".to_string();
        form.provider = " claude ".to_string();
        form.wait_ms = "30000".to_string();
        form.cleanup_on_failure = true;
        assert!(form.form_valid());
        assert_eq!(
            form.mutation_args("ho-1"),
            v(&[
                "ho-1", "--remote", "lab-box", "--worktree", "--worktree-branch",
                "handoff/x", "--provider", "claude", "--wait-ms", "30000",
                "--cleanup-on-failure",
            ])
        );

        // wait_ms invalid blocks the form.
        form.wait_ms = "1.5".to_string();
        assert!(!form.wait_ms_valid());
        assert!(!form.form_valid());
        form.wait_ms = String::new();

        // pane mode requires the id.
        form.action = HandoffMutationAction::Delegate;
        form.target_mode = HandoffTargetMode::Pane;
        form.pane_id = "  ".to_string();
        assert!(!form.target_valid());
        form.pane_id = "w1:p2".to_string();
        assert!(form.form_valid());
        form.strategy = "native_resume".to_string();
        form.task = "bounded".to_string();
        form.no_execute = true;
        let args = form.mutation_args("ho-parent");
        assert_eq!(
            args,
            v(&[
                "ho-parent", "--task", "bounded", "--strategy", "native_resume",
                "--target-pane", "w1:p2", "--provider", "claude",
                "--cleanup-on-failure", "--no-execute",
            ])
        );
        // delegate never emits --remote even when the field is set.
        form.remote = "lab-box".to_string();
        assert!(!form.mutation_args("ho-parent").contains(&"--remote".to_string()));

        // merge-back carries only its own flag set.
        let mut mb = HandoffMutationForm::new(HandoffMutationAction::MergeBack);
        mb.task = "done".to_string();
        mb.wait_ms = "1000".to_string();
        assert_eq!(
            mb.mutation_args("ho-child"),
            v(&["ho-child", "--task", "done", "--wait-ms", "1000"])
        );
    }

    #[test]
    fn mutation_identity_lines_render() {
        let record = record_from_doc(&record()).expect("record");
        let lines = mutation_identity_lines(&record);
        assert_eq!(lines[0], "record ho-child-1 (delivered)");
        assert!(lines.iter().any(|l| l.contains("pane w1:p1")));
        assert!(lines.iter().any(|l| l.contains("host macbook")));
        assert!(lines.iter().any(|l| l.contains("session default")));
        assert!(lines.iter().any(|l| l.contains("provider claude")));
        assert!(lines.iter().any(|l| l.contains("cwd /repo")));
        assert!(lines.iter().any(|l| l.contains("agent_session sess-uuid-1")));
        assert!(lines
            .iter()
            .any(|l| l == "lineage subagent_spawn → parent ho-parent-1"));
    }

    #[test]
    fn dialog_filter_and_detail_keys() {
        let mut dialog = HandoffDialog::new("local");
        // Filter: "all" never fetches; a real status does, once.
        assert!(dialog.filtered_due().is_none());
        dialog.status_filter = "pending".to_string();
        let key = dialog.filtered_due().expect("filtered due");
        assert_eq!(key, "local\npending");
        dialog.note_filtered_issued(key.clone());
        assert!(dialog.filtered_due().is_none());
        assert!(dialog.filtered.as_ref().is_some_and(|f| f.loading));
        assert!(dialog.apply_filtered_report(&key, list_from_doc(&empty_list_doc()).unwrap()));
        assert!(dialog.filtered.as_ref().is_some_and(|f| !f.loading && f.report.is_some()));
        // Stale key drops.
        assert!(!dialog.apply_filtered_report("local\ndone", list_from_doc(&empty_list_doc()).unwrap()));

        // Detail: selection drives the fetch key; nonce bumps refetch.
        dialog.selected_id = Some("ho-1".to_string());
        let dkey = dialog.detail_due().expect("detail due");
        assert_eq!(dkey, "local\nho-1\n0");
        dialog.note_detail_started(&dkey);
        assert!(dialog.detail_due().is_none());
        let report = status_from_doc(&status_doc()).unwrap();
        assert!(dialog.apply_detail_report(&dkey, report));
        assert!(dialog.detail.as_ref().is_some_and(|d| d.report.is_some() && !d.loading));
        // Mutation bumps the nonce → due again, report kept while loading.
        dialog.note_mutated();
        let dkey2 = dialog.detail_due().expect("detail due after mutation");
        assert_eq!(dkey2, "local\nho-1\n1");
        dialog.note_detail_started(&dkey2);
        assert!(dialog.detail.as_ref().is_some_and(|d| d.report.is_some() && d.loading));
        // Deselect clears the due signal.
        dialog.selected_id = None;
        assert!(dialog.detail_due().is_none());
    }

    #[test]
    fn resume_section_lifecycle() {
        let mut dialog = HandoffDialog::new("local");
        assert!(!dialog.resume_due());
        assert!(dialog.toggle_resume());
        dialog.begin_resume();
        assert!(!dialog.resume_due());
        let report = resume_info_from_doc(&resume_doc()).unwrap();
        dialog.apply_resume_report(report);
        assert!(dialog.resume.report.is_some() && !dialog.resume.loading);
        // Reopening keeps the report (no refetch while it exists) —
        // toggle_resume reports no fetch due.
        assert!(!dialog.toggle_resume());
        assert!(!dialog.toggle_resume());
        assert!(!dialog.resume_due());
    }

    #[test]
    fn store_refresh_flow_states() {
        let mut store = HandoffStore::new();
        assert!(store.begin_refresh("local", 0));
        assert!(!store.begin_refresh("local", 1)); // inflight dedup
        store.end_refresh("local");
        // Capability ok → ready keeps nothing until list lands.
        store.begin_refresh("local", 2);
        store.apply_ready_kept("local", CONTRACT.to_string(), "0.6.0".to_string());
        assert!(matches!(
            store.state("local").and_then(|s| s.status.as_ref()),
            Some(HandoffMachineStatus::Ready { .. })
        ));
        // List failure keeps ready + records list_error.
        store.apply_list_error(
            "local",
            CONTRACT.to_string(),
            "0.6.0".to_string(),
            "error — boom".to_string(),
        );
        let state = store.state("local").unwrap();
        assert!(matches!(state.status, Some(HandoffMachineStatus::Ready { .. })));
        assert_eq!(state.list_error.as_deref(), Some("error — boom"));
        // List success clears the error.
        store.apply_list(
            "local",
            CONTRACT.to_string(),
            "0.6.0".to_string(),
            list_from_doc(&empty_list_doc()).unwrap(),
        );
        assert!(store.state("local").unwrap().list_error.is_none());
        assert!(store.state("local").unwrap().list.is_some());
        // Hard unavailable clears the list.
        store.apply_unavailable("local", HandoffUnavailableReason::NotInstalled, None);
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            Some(HandoffMachineStatus::Unavailable {
                reason: HandoffUnavailableReason::NotInstalled,
                ..
            })
        ));
        assert!(state.list.is_none());
        // Refresh-failed keeps the last good list only when prev ready.
        store.begin_refresh("local", 3);
        store.apply_ready_kept("local", CONTRACT.to_string(), "0.6.0".to_string());
        store.apply_list(
            "local",
            CONTRACT.to_string(),
            "0.6.0".to_string(),
            list_from_doc(&empty_list_doc()).unwrap(),
        );
        store.apply_refresh_failed("local", HandoffUnavailableReason::Unreachable, Some("down".to_string()));
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            Some(HandoffMachineStatus::Unavailable {
                reason: HandoffUnavailableReason::Unreachable,
                ..
            })
        ));
        assert!(state.list.is_some(), "last good list survives refresh failure");
        store.end_refresh("local");
    }

    #[test]
    fn capability_cache_ttl() {
        let mut store = HandoffStore::new();
        let cap = capability_from_doc(&capability_doc());
        store.cache_capability("local", cap.clone(), 1_000);
        assert!(store.cached_capability("local", 1_000 + CAPABILITY_TTL_MS - 1).is_some());
        assert!(store.cached_capability("local", 1_000 + CAPABILITY_TTL_MS).is_none());
        // Failure caches use the shorter TTL.
        store.cache_capability("local", None, 2_000);
        assert!(store.cached_capability("local", 2_000).is_some());
        assert!(store.cached_capability("local", 2_000 + CAPABILITY_ERROR_TTL_MS).is_none());
        // Probe dedup.
        assert!(store.begin_capability_probe("local"));
        assert!(!store.begin_capability_probe("local"));
        store.end_capability_probe("local");
        assert!(store.begin_capability_probe("local"));
    }
}
