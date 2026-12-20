//! Artifacts plugin surface state (issue #396 read surface, #455
//! mutations; ADR-0011 boundary) — the Rust port of
//! `src/shell/plugins/activity/artifacts.ts`, the consumer of the
//! `rebuildup.artifacts` plugin (`herdr-plugins.artifacts/v1` pinned
//! at rebuildup/hoxay-plugins@d23205af, v0.9.0,
//! docs/contracts/artifacts-v1.md).
//!
//! Semantics ported one-to-one:
//!
//! - Read surface: `capability`, `export` (the contract-designated
//!   client read surface — the same annotated records as `list` plus
//!   `returned`/`complete`/`filters` echo), `search` (free-text over
//!   metadata, never payload bytes) and `verify` (read-only integrity
//!   re-check). `list`/`get` are not separately consumed.
//! - Mutations `register`/`delete`/`deliver`/`gc` are allowlisted;
//!   `register` is path-only (`--stdin` bytes cannot cross the
//!   `plugin_call` envelope). Mutation gating is the local
//!   `ARTIFACTS_MUTATION_COMMANDS` allowlist intersected with BOTH the
//!   advertised `mutation_commands` and flat `commands` lists —
//!   artifacts-v1 has advertised `mutation_commands` since plugin
//!   v0.2.0, so an older/partial build fails closed.
//! - Record/report documents are defensive projections: a foreign
//!   contract rejects, entries without `artifact_id` are skipped
//!   (index-level parse failures already surface via the `corrupt`
//!   id list), and `missing_ref`/`owner_stale`/`oversize`/
//!   `orphans`/`corrupt` stay verbatim honest degradation — never
//!   relabelled, never fabricated.
//! - The refresh chain is `plugin_list → boundary checks → capability
//!   → export`. An `export` failure keeps the machine `ready` with
//!   `reportError` set (last-good report retained); only the outer
//!   catch writes `unavailable`, and it retains the previous report
//!   only when the machine was previously `ready`.
//! - The surface's mutation gating reads the standalone
//!   `artifactsCapability` probe (30 s ok / 10 s err TTL + inflight
//!   dedup), separate from the refresh chain's `capabilityOk` read —
//!   the TS keeps the two paths apart.
//! - `search`/`verify` are lazy surface fetches — `verify` re-hashes
//!   every payload plugin-side, so it is never polled.
//!
//! Like [`crate::automations`] this module is pure state: document
//! parsing, argv builders, gating verdicts, the per-machine status
//! machine, the capability probe cache and the dialog view state.
//! Frame issuance and `rpc_result` correlation live in the view layer.
//!
//! CPUI leg of issue #939 — mirrors `src/shell/plugins/activity/artifacts.ts`.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};
use crate::mcp::SNAPSHOT_REFRESH_MIN_MS;

pub const ARTIFACTS_PLUGIN_ID: &str = "rebuildup.artifacts";
pub const ARTIFACTS_CONTRACT_PREFIX: &str = "herdr-plugins.artifacts/";
/// `REQUIRED_COMMANDS` — read commands the refresh chain requires in
/// the capability document's flat `commands` list.
pub const REQUIRED_COMMANDS: [&str; 3] = ["export", "search", "verify"];
/// `ARTIFACTS_MUTATION_COMMANDS` — the local allowlist intersected
/// with advertised `mutation_commands` AND `commands`.
pub const ARTIFACTS_MUTATION_COMMANDS: [&str; 4] =
    ["register", "delete", "deliver", "gc"];
/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` — the
/// `artifactsCapability` probe cache.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
/// `MUTATION_TIMEOUT_MS` — mutations can hash payloads (`register`),
/// walk the index (`gc`), or round-trip a herdr RPC (`deliver`).
pub const MUTATION_TIMEOUT_MS: u64 = 60_000;

fn s(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(str::to_string)
}

fn s_vec(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn n(value: Option<&Value>) -> Option<f64> {
    value?.as_f64()
}

fn b(value: Option<&Value>) -> Option<bool> {
    value?.as_bool()
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

/* --------------------------- machine status --------------------------- */

/// `ArtifactsUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl ArtifactsUnavailableReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ArtifactsUnavailableReason::NotInstalled => "not_installed",
            ArtifactsUnavailableReason::Disabled => "disabled",
            ArtifactsUnavailableReason::Incompatible => "incompatible",
            ArtifactsUnavailableReason::Unreachable => "unreachable",
            ArtifactsUnavailableReason::Error => "error",
        }
    }
}

/// `UNAVAILABLE_LABELS` — the surface's verbatim reason copy.
pub fn unavailable_label(reason: ArtifactsUnavailableReason) -> &'static str {
    match reason {
        ArtifactsUnavailableReason::NotInstalled => "artifacts plugin not installed",
        ArtifactsUnavailableReason::Disabled => "artifacts plugin disabled",
        ArtifactsUnavailableReason::Incompatible => "artifacts contract incompatible",
        ArtifactsUnavailableReason::Unreachable => "artifacts host unreachable",
        ArtifactsUnavailableReason::Error => "artifacts unavailable",
    }
}

/// `ArtifactsMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactsMachineStatus {
    Loading,
    Ready { contract: String, version: String },
    Unavailable {
        reason: ArtifactsUnavailableReason,
        detail: Option<String>,
    },
}

/// `ArtifactsMachineState` — one machine's artifacts projection. An
/// `export` failure keeps the machine `ready` with `report_error` set.
#[derive(Debug, Clone, Default)]
pub struct ArtifactsMachineState {
    pub status: Option<ArtifactsMachineStatus>,
    /// Latest `export` report; `None` until the first successful fetch.
    pub report: Option<ArtifactsExportReport>,
    /// Classified failure detail when the last export fetch failed.
    pub report_error: Option<String>,
}

/* ------------------------------ model --------------------------------- */

/// `ArtifactsCapability` — per-host capability probe document. The
/// TS `commands`/`mutationCommands` are `Set`s → `HashSet`s.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub version: String,
    pub read_only: bool,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    /// `kinds` advertised by the contract (html/image/pdf/file/other).
    pub kinds: Vec<String>,
    /// `storage_modes` advertised by the contract (state_copy/path_ref).
    pub storage_modes: Vec<String>,
}

/// `ArtifactsOwner`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsOwner {
    pub pane_id: Option<String>,
    pub agent_session: Option<String>,
    pub created_by: Option<String>,
}

/// `ArtifactsStorage` — `resolved_path` is an absolute path a consumer
/// may open; payload bytes never cross this surface.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsStorage {
    pub mode: Option<String>,
    pub reference: Option<String>,
    pub resolved_path: Option<String>,
}

/// `ArtifactsMetaRender` — the advisory html render-isolation notice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsMetaRender {
    pub isolation: Option<String>,
    pub policy: Option<String>,
}

/// `ArtifactsMeta`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsMeta {
    pub render: Option<ArtifactsMetaRender>,
}

/// `ArtifactRecord` — one annotated artifact record: the contract's
/// record plus read-time annotations (`missing_ref`, `owner_stale`,
/// recomputed `oversize`, merged `warnings`). Nullable fields stay
/// open so additive contract values render verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactRecord {
    pub artifact_id: String,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub host: Option<String>,
    pub session: Option<String>,
    pub owner: ArtifactsOwner,
    pub storage: ArtifactsStorage,
    pub size: Option<f64>,
    pub mime: Option<String>,
    pub sha256: Option<String>,
    pub oversize: bool,
    pub created_at: Option<String>,
    pub refs: Vec<String>,
    pub warnings: Vec<String>,
    /// Payload missing/unsafe — verbatim honest degradation.
    pub missing_ref: bool,
    /// Owner pane absent from the live snapshot — verbatim.
    pub owner_stale: bool,
    pub meta: Option<ArtifactsMeta>,
}

/// `ArtifactsIndexReport` — shared body of `export`/`list`/`search`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsIndexReport {
    pub artifacts: Vec<ArtifactRecord>,
    /// Filtered total before the page cap (`None` when unreported).
    pub total: Option<f64>,
    /// Page size actually returned (export only).
    pub returned: Option<f64>,
    /// `false` when `--limit` truncated the page — honest truncation.
    pub complete: Option<bool>,
    /// Plugin echo of applied filters (export only).
    pub filters: Option<HashMap<String, String>>,
    /// Payload dirs with no index record — verbatim ids.
    pub orphans: Vec<String>,
    /// Index ids whose records failed parsing — verbatim ids.
    pub corrupt: Vec<String>,
    pub session: Option<String>,
    pub generated_at: Option<String>,
}

/// `ArtifactsExportReport` — the index body plus a `query` echo that
/// is only populated by `search` (`None` elsewhere).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsExportReport {
    pub artifacts: Vec<ArtifactRecord>,
    pub total: Option<f64>,
    pub returned: Option<f64>,
    pub complete: Option<bool>,
    pub filters: Option<HashMap<String, String>>,
    pub orphans: Vec<String>,
    pub corrupt: Vec<String>,
    pub session: Option<String>,
    pub generated_at: Option<String>,
    pub query: Option<String>,
}

/// `ArtifactVerificationChecks` — nullable per-check verdicts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactVerificationChecks {
    pub payload_exists: Option<bool>,
    pub sha256_match: Option<bool>,
    pub size_match: Option<bool>,
    pub mime_match: Option<bool>,
}

/// `ArtifactVerification` — per-artifact `verify` verdict; `status`
/// is verbatim `ok`|`corrupt`|`missing`.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactVerification {
    pub artifact_id: String,
    pub status: String,
    pub issues: Vec<String>,
    pub checks: ArtifactVerificationChecks,
    pub artifact: Option<ArtifactRecord>,
}

/// `ArtifactsVerifySummary`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsVerifySummary {
    pub total: Option<f64>,
    pub ok: Option<f64>,
    pub corrupt: Option<f64>,
    pub missing: Option<f64>,
}

/// `ArtifactsVerifyReport` — per-artifact results + summary + index
/// honesty fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsVerifyReport {
    pub results: Vec<ArtifactVerification>,
    pub summary: ArtifactsVerifySummary,
    pub orphans: Vec<String>,
    pub corrupt: Vec<String>,
}

/// `ArtifactsDeleteResult` — `delete` success body
/// `{artifact_id, storage_mode, removed_payload}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsDeleteResult {
    pub artifact_id: Option<String>,
    pub storage_mode: Option<String>,
    pub removed_payload: Option<bool>,
}

/// `ArtifactsDeliverTarget` — `{kind, pane_id}` echo.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsDeliverTarget {
    pub kind: Option<String>,
    pub pane_id: Option<String>,
}

/// `ArtifactsDeliverResult` — `deliver` success body. `message` is
/// the exact text sent — rendered verbatim.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsDeliverResult {
    pub artifact_id: Option<String>,
    pub target: ArtifactsDeliverTarget,
    pub method: Option<String>,
    pub message: Option<String>,
    pub artifact: Option<ArtifactRecord>,
}

/// `ArtifactsGcEntry` — one `gc` entry; `action`/`reason` stay
/// verbatim contract words.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsGcEntry {
    pub artifact_id: String,
    /// `deleted` | `would_delete` | `skipped` (verbatim).
    pub action: Option<String>,
    /// `referenced` | `invalid_created_at` | `delete_failed`.
    pub reason: Option<String>,
    pub storage_mode: Option<String>,
    pub removed_payload: Option<bool>,
    pub error: Option<String>,
}

/// `ArtifactsGcTotals`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsGcTotals {
    pub evaluated: Option<f64>,
    pub expired: Option<f64>,
    pub deleted: Option<f64>,
    pub would_delete: Option<f64>,
    pub skipped_referenced: Option<f64>,
    pub skipped_other: Option<f64>,
    pub kept: Option<f64>,
    pub errors: Option<f64>,
}

/// `ArtifactsGcReport` — policy echo + per-entry actions + totals +
/// honesty fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsGcReport {
    pub older_than: Option<String>,
    pub dry_run: Option<bool>,
    pub evaluated: Option<f64>,
    pub expired: Option<f64>,
    pub entries: Vec<ArtifactsGcEntry>,
    pub totals: ArtifactsGcTotals,
    pub orphans: Vec<String>,
    pub corrupt: Vec<String>,
}

/// `ArtifactMutationResult` — the deliver/delete union the row
/// dialog renders verbatim.
#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactMutationResult {
    Deliver(Box<ArtifactsDeliverResult>),
    Delete(Box<ArtifactsDeleteResult>),
}

/* --------------------------- doc parsers ------------------------------ */

/// `contractAllowed` — foreign contract tags reject; a missing
/// `contract` field is tolerated.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None => true,
        Some(Value::String(c)) => c.starts_with(ARTIFACTS_CONTRACT_PREFIX),
        Some(_) => false,
    }
}

fn owner_from_doc(raw: Option<&Value>) -> ArtifactsOwner {
    let Some(record) = raw.filter(|v| is_record(v)) else {
        return ArtifactsOwner::default();
    };
    ArtifactsOwner {
        pane_id: s(record.get("pane_id")),
        agent_session: s(record.get("agent_session")),
        created_by: s(record.get("created_by")),
    }
}

fn storage_from_doc(raw: Option<&Value>) -> ArtifactsStorage {
    let Some(record) = raw.filter(|v| is_record(v)) else {
        return ArtifactsStorage::default();
    };
    ArtifactsStorage {
        mode: s(record.get("mode")),
        reference: s(record.get("ref")),
        resolved_path: s(record.get("resolved_path")),
    }
}

fn meta_from_doc(raw: Option<&Value>) -> Option<ArtifactsMeta> {
    let record = raw.filter(|v| is_record(v))?;
    match record.get("render").filter(|v| is_record(v)) {
        None => Some(ArtifactsMeta { render: None }),
        Some(render) => Some(ArtifactsMeta {
            render: Some(ArtifactsMetaRender {
                isolation: s(render.get("isolation")),
                policy: s(render.get("policy")),
            }),
        }),
    }
}

/// `artifactRecordFromDoc` — tolerant annotated-record parser: entries
/// without a non-empty `artifact_id` return `None` and are skipped by
/// the list parsers.
pub fn artifact_record_from_doc(raw: &Value) -> Option<ArtifactRecord> {
    if !is_record(raw) {
        return None;
    }
    let artifact_id = s(raw.get("artifact_id"))?;
    if artifact_id.is_empty() {
        return None;
    }
    Some(ArtifactRecord {
        artifact_id,
        kind: s(raw.get("kind")),
        title: s(raw.get("title")),
        host: s(raw.get("host")),
        session: s(raw.get("session")),
        owner: owner_from_doc(raw.get("owner")),
        storage: storage_from_doc(raw.get("storage")),
        size: n(raw.get("size")),
        mime: s(raw.get("mime")),
        sha256: s(raw.get("sha256")),
        oversize: raw.get("oversize").and_then(Value::as_bool) == Some(true),
        created_at: s(raw.get("created_at")),
        refs: s_vec(raw.get("refs")),
        warnings: s_vec(raw.get("warnings")),
        missing_ref: raw.get("missing_ref").and_then(Value::as_bool) == Some(true),
        owner_stale: raw.get("owner_stale").and_then(Value::as_bool) == Some(true),
        meta: meta_from_doc(raw.get("meta")),
    })
}

fn artifact_array_from_doc(raw: Option<&Value>) -> Vec<ArtifactRecord> {
    raw.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(artifact_record_from_doc)
                .collect()
        })
        .unwrap_or_default()
}

fn filters_from_doc(raw: Option<&Value>) -> Option<HashMap<String, String>> {
    let record = raw.filter(|v| is_record(v))?;
    let out: HashMap<String, String> = record
        .as_object()?
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect();
    (!out.is_empty()).then_some(out)
}

/// `artifactsIndexFromDoc` — shared `export`/`list`/`search` body;
/// `None` on foreign contract or missing `artifacts`.
fn artifacts_index_from_doc(doc: &Value) -> Option<ArtifactsIndexReport> {
    if !contract_allowed(doc) {
        return None;
    }
    if !doc.get("artifacts").is_some_and(Value::is_array) {
        return None;
    }
    Some(ArtifactsIndexReport {
        artifacts: artifact_array_from_doc(doc.get("artifacts")),
        total: n(doc.get("total")),
        returned: n(doc.get("returned")),
        complete: b(doc.get("complete")),
        filters: filters_from_doc(doc.get("filters")),
        orphans: s_vec(doc.get("orphans")),
        corrupt: s_vec(doc.get("corrupt")),
        session: s(doc.get("session")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `artifactsExportFromDoc` — `export`/`list` document; `None` on a
/// foreign contract or malformed payload.
pub fn artifacts_export_from_doc(doc: &Value) -> Option<ArtifactsExportReport> {
    let base = artifacts_index_from_doc(doc)?;
    Some(ArtifactsExportReport {
        artifacts: base.artifacts,
        total: base.total,
        returned: base.returned,
        complete: base.complete,
        filters: base.filters,
        orphans: base.orphans,
        corrupt: base.corrupt,
        session: base.session,
        generated_at: base.generated_at,
        query: s(doc.get("query")),
    })
}

/// `artifactsSearchFromDoc` — the index body plus the query echo.
pub fn artifacts_search_from_doc(doc: &Value) -> Option<ArtifactsExportReport> {
    artifacts_export_from_doc(doc)
}

fn verification_from_doc(raw: &Value) -> Option<ArtifactVerification> {
    if !is_record(raw) {
        return None;
    }
    let artifact_id = s(raw.get("artifact_id"))?;
    let status = s(raw.get("status"))?;
    if artifact_id.is_empty() || status.is_empty() {
        return None;
    }
    let checks_raw = raw.get("checks").filter(|v| is_record(v));
    Some(ArtifactVerification {
        artifact_id,
        status,
        issues: s_vec(raw.get("issues")),
        checks: ArtifactVerificationChecks {
            payload_exists: checks_raw.and_then(|c| b(c.get("payload_exists"))),
            sha256_match: checks_raw.and_then(|c| b(c.get("sha256_match"))),
            size_match: checks_raw.and_then(|c| b(c.get("size_match"))),
            mime_match: checks_raw.and_then(|c| b(c.get("mime_match"))),
        },
        artifact: raw.get("artifact").and_then(artifact_record_from_doc),
    })
}

/// `artifactsVerifyFromDoc` — `verify` document; `None` on a foreign
/// contract or missing `results`.
pub fn artifacts_verify_from_doc(doc: &Value) -> Option<ArtifactsVerifyReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let results_raw = doc.get("results").and_then(Value::as_array)?;
    let results: Vec<ArtifactVerification> = results_raw
        .iter()
        .filter_map(verification_from_doc)
        .collect();
    let summary_raw = doc.get("summary").filter(|v| is_record(v));
    Some(ArtifactsVerifyReport {
        results,
        summary: ArtifactsVerifySummary {
            total: summary_raw.and_then(|s| n(s.get("total"))),
            ok: summary_raw.and_then(|s| n(s.get("ok"))),
            corrupt: summary_raw.and_then(|s| n(s.get("corrupt"))),
            missing: summary_raw.and_then(|s| n(s.get("missing"))),
        },
        orphans: s_vec(doc.get("orphans")),
        corrupt: s_vec(doc.get("corrupt")),
    })
}

/// `artifactsCapabilityFromDoc` — normalize a `capability` document;
/// `None` on a foreign/missing contract.
pub fn artifacts_capability_from_doc(doc: &Value) -> Option<ArtifactsCapability> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(ARTIFACTS_CONTRACT_PREFIX) {
        return None;
    }
    Some(ArtifactsCapability {
        contract_ok: true,
        contract,
        version: s(doc.get("version")).unwrap_or_default(),
        read_only: doc.get("read_only").and_then(Value::as_bool) == Some(true),
        commands: s_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: s_vec(doc.get("mutation_commands")).into_iter().collect(),
        kinds: s_vec(doc.get("kinds")),
        storage_modes: s_vec(doc.get("storage_modes")),
    })
}

/* ------------------------- mutation results ---------------------------- */

/// `artifactsDeleteFromDoc` — `delete` success body.
pub fn artifacts_delete_from_doc(doc: &Value) -> Option<ArtifactsDeleteResult> {
    if !contract_allowed(doc) {
        return None;
    }
    Some(ArtifactsDeleteResult {
        artifact_id: s(doc.get("artifact_id")),
        storage_mode: s(doc.get("storage_mode")),
        removed_payload: b(doc.get("removed_payload")),
    })
}

/// `artifactsDeliverFromDoc` — `deliver` success body; `message` is
/// the exact text sent, rendered verbatim.
pub fn artifacts_deliver_from_doc(doc: &Value) -> Option<ArtifactsDeliverResult> {
    if !contract_allowed(doc) {
        return None;
    }
    let target_raw = doc.get("target").filter(|v| is_record(v));
    Some(ArtifactsDeliverResult {
        artifact_id: s(doc.get("artifact_id")),
        target: ArtifactsDeliverTarget {
            kind: target_raw.and_then(|t| s(t.get("kind"))),
            pane_id: target_raw.and_then(|t| s(t.get("pane_id"))),
        },
        method: s(doc.get("method")),
        message: s(doc.get("message")),
        artifact: doc.get("artifact").and_then(artifact_record_from_doc),
    })
}

fn gc_entry_from_doc(raw: &Value) -> Option<ArtifactsGcEntry> {
    if !is_record(raw) {
        return None;
    }
    let artifact_id = s(raw.get("artifact_id"))?;
    if artifact_id.is_empty() {
        return None;
    }
    Some(ArtifactsGcEntry {
        artifact_id,
        action: s(raw.get("action")),
        reason: s(raw.get("reason")),
        storage_mode: s(raw.get("storage_mode")),
        removed_payload: b(raw.get("removed_payload")),
        error: s(raw.get("error")),
    })
}

/// `artifactsGcFromDoc` — `gc` document; `None` on a foreign contract
/// or missing `entries`.
pub fn artifacts_gc_from_doc(doc: &Value) -> Option<ArtifactsGcReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let entries_raw = doc.get("entries").and_then(Value::as_array)?;
    let entries: Vec<ArtifactsGcEntry> = entries_raw.iter().filter_map(gc_entry_from_doc).collect();
    let policy_raw = doc.get("policy").filter(|v| is_record(v));
    let totals_raw = doc.get("totals").filter(|v| is_record(v));
    Some(ArtifactsGcReport {
        older_than: policy_raw.and_then(|p| s(p.get("older_than"))),
        dry_run: b(doc.get("dry_run")),
        evaluated: n(doc.get("evaluated")),
        expired: n(doc.get("expired")),
        entries,
        totals: ArtifactsGcTotals {
            evaluated: totals_raw.and_then(|t| n(t.get("evaluated"))),
            expired: totals_raw.and_then(|t| n(t.get("expired"))),
            deleted: totals_raw.and_then(|t| n(t.get("deleted"))),
            would_delete: totals_raw.and_then(|t| n(t.get("would_delete"))),
            skipped_referenced: totals_raw.and_then(|t| n(t.get("skipped_referenced"))),
            skipped_other: totals_raw.and_then(|t| n(t.get("skipped_other"))),
            kept: totals_raw.and_then(|t| n(t.get("kept"))),
            errors: totals_raw.and_then(|t| n(t.get("errors"))),
        },
        orphans: s_vec(doc.get("orphans")),
        corrupt: s_vec(doc.get("corrupt")),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `ClassifiedArtifactsError` — the `classifyArtifactsError` verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedArtifactsError {
    pub reason: ArtifactsUnavailableReason,
    pub detail: String,
}

/// `classifyArtifactsError` — boundary codes map via the shared
/// table; `session_unreachable` (the plugin cannot reach the live
/// herdr session for owner/staleness checks) maps to `unreachable`
/// via the TS `extraUnreachable` argument. Plugin-side `error.kind`
/// values (`state_corrupt`, `lock_timeout`, `artifact_not_found`, …)
/// stay `error` with the plugin's own wording — nothing is
/// fabricated.
pub fn classify_artifacts_error(code: &str, detail: &str) -> ClassifiedArtifactsError {
    let reason = match plugin_boundary_reason(code) {
        Some(PluginBoundaryReason::NotInstalled) => ArtifactsUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => ArtifactsUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => ArtifactsUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => ArtifactsUnavailableReason::Unreachable,
        None if code == "session_unreachable" => ArtifactsUnavailableReason::Unreachable,
        None => ArtifactsUnavailableReason::Error,
    };
    ClassifiedArtifactsError {
        reason,
        detail: detail.to_string(),
    }
}

/// `artifactsErrorHint` — the plugin's structured `error.hint` carried
/// across the bridge in `ApiError.fields`; verbatim or `None`.
pub fn artifacts_error_hint(fields: Option<&Value>) -> Option<String> {
    fields?.get("hint").and_then(Value::as_str).map(str::to_string)
}

/// `badOutput` — the unrecognized-document error the fetch wrappers
/// throw; `code = "plugin_bad_output"` classifies as `incompatible`.
pub fn bad_output(what: &str) -> String {
    format!("artifacts plugin returned an unrecognized {what} document")
}

/* --------------------------- argv builders (pure) --------------------- */

/// `ArtifactsReadOptions` — shared filter/limit args for
/// `export`/`search`. The contract's record-session `--session` filter
/// is deliberately NEVER emitted: the CLI's top-level `parseArgs`
/// consumes `--session` as the herdr CallOptions session selector
/// before command flags are parsed — passing it would retarget the
/// live session, not filter records (recorded in
/// docs/migration/contracts/plugin/activity/artifacts.md).
#[derive(Debug, Clone, Default)]
pub struct ArtifactsReadOptions {
    pub kind: Option<String>,
    pub pane_id: Option<String>,
    pub agent_session: Option<String>,
    pub created_by: Option<String>,
    pub limit: Option<u64>,
}

/// `artifactsReadArgs` — `[--kind KIND] [--pane PANE] [--agent
/// SESSION] [--created-by CREATED_BY] [--limit N]`.
pub fn artifacts_read_args(options: &ArtifactsReadOptions) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(kind) = options.kind.as_deref().filter(|k| !k.is_empty()) {
        args.push("--kind".to_string());
        args.push(kind.to_string());
    }
    if let Some(pane) = options.pane_id.as_deref().filter(|p| !p.is_empty()) {
        args.push("--pane".to_string());
        args.push(pane.to_string());
    }
    if let Some(agent) = options.agent_session.as_deref().filter(|a| !a.is_empty()) {
        args.push("--agent".to_string());
        args.push(agent.to_string());
    }
    if let Some(created_by) = options.created_by.as_deref().filter(|c| !c.is_empty()) {
        args.push("--created-by".to_string());
        args.push(created_by.to_string());
    }
    if let Some(limit) = options.limit.filter(|l| *l > 0) {
        args.push("--limit".to_string());
        args.push(limit.to_string());
    }
    args
}

/// `artifactsSearchArgs` — `search <query> [filters] [--since ISO]
/// [--until ISO] [--limit N]`; the trimmed query is always first.
pub fn artifacts_search_args(
    query: &str,
    options: &ArtifactsReadOptions,
    since: Option<&str>,
    until: Option<&str>,
) -> Vec<String> {
    let mut args = artifacts_read_args(options);
    if let Some(since) = since.filter(|v| !v.is_empty()) {
        args.push("--since".to_string());
        args.push(since.to_string());
    }
    if let Some(until) = until.filter(|v| !v.is_empty()) {
        args.push("--until".to_string());
        args.push(until.to_string());
    }
    let mut out = vec![query.trim().to_string()];
    out.extend(args);
    out
}

/// `artifactsVerifyArgs` — `verify [artifact_id]`; no args verifies
/// the whole index.
pub fn artifacts_verify_args(artifact_id: Option<&str>) -> Vec<String> {
    match artifact_id.filter(|id| !id.is_empty()) {
        Some(id) => vec![id.to_string()],
        None => Vec::new(),
    }
}

/* ----------------------------- mutations ------------------------------ */

/// `ArtifactsRegisterOptions` — `register --path FILE [--kind KIND]
/// [--storage state_copy|path_ref] [--title TEXT] [--pane PANE]
/// [--created-by CREATED_BY] [--ref REF ...]`. `--stdin` is
/// deliberately unsupported.
#[derive(Debug, Clone, Default)]
pub struct ArtifactsRegisterOptions {
    pub path: String,
    pub kind: Option<String>,
    pub storage: Option<String>,
    pub title: Option<String>,
    pub pane_id: Option<String>,
    pub created_by: Option<String>,
    pub refs: Vec<String>,
}

/// `artifactsRegisterArgs` — an empty `path` yields `[]` (callers gate
/// the form on it; the plugin would usage-fail anyway).
pub fn artifacts_register_args(options: &ArtifactsRegisterOptions) -> Vec<String> {
    let path = options.path.trim();
    if path.is_empty() {
        return Vec::new();
    }
    let mut args = vec!["--path".to_string(), path.to_string()];
    if let Some(kind) = options.kind.as_deref().filter(|k| !k.is_empty()) {
        args.push("--kind".to_string());
        args.push(kind.to_string());
    }
    if let Some(storage) = options.storage.as_deref().filter(|s| !s.is_empty()) {
        args.push("--storage".to_string());
        args.push(storage.to_string());
    }
    if let Some(title) = options.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        args.push("--title".to_string());
        args.push(title.to_string());
    }
    if let Some(pane) = options.pane_id.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        args.push("--pane".to_string());
        args.push(pane.to_string());
    }
    if let Some(created_by) = options.created_by.as_deref().filter(|c| !c.is_empty()) {
        args.push("--created-by".to_string());
        args.push(created_by.to_string());
    }
    for reference in &options.refs {
        let trimmed = reference.trim();
        if !trimmed.is_empty() {
            args.push("--ref".to_string());
            args.push(trimmed.to_string());
        }
    }
    args
}

/// `artifactsDeleteArgs` — `delete <artifact_id> [--force]`. The
/// surface only sends `--force` after explicit user opt-in.
pub fn artifacts_delete_args(artifact_id: &str, force: bool) -> Vec<String> {
    if force {
        vec![artifact_id.to_string(), "--force".to_string()]
    } else {
        vec![artifact_id.to_string()]
    }
}

/// `ArtifactsDeliverTargetKind` — exactly one target flag is emitted:
/// `--agent` takes the pane hosting a live agent (`agent.prompt`),
/// `--pane` sends literal text via `pane.send_text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactsDeliverTargetKind {
    Pane,
    Agent,
}

impl ArtifactsDeliverTargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ArtifactsDeliverTargetKind::Pane => "pane",
            ArtifactsDeliverTargetKind::Agent => "agent",
        }
    }
}

/// `ArtifactsDeliverOptions`.
#[derive(Debug, Clone)]
pub struct ArtifactsDeliverOptions {
    pub artifact_id: String,
    pub target_kind: ArtifactsDeliverTargetKind,
    pub pane_id: String,
    pub note: Option<String>,
}

/// `artifactsDeliverArgs` — `deliver <id> --pane|--agent PANE
/// [--note TEXT]`.
pub fn artifacts_deliver_args(options: &ArtifactsDeliverOptions) -> Vec<String> {
    let mut args = vec![
        options.artifact_id.clone(),
        match options.target_kind {
            ArtifactsDeliverTargetKind::Agent => "--agent".to_string(),
            ArtifactsDeliverTargetKind::Pane => "--pane".to_string(),
        },
        options.pane_id.trim().to_string(),
    ];
    if let Some(note) = options.note.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        args.push("--note".to_string());
        args.push(note.to_string());
    }
    args
}

/// `ArtifactsGcOptions` — `gc --older-than ISO [--dry-run]`;
/// `--dry-run` is the safe first step the dialog defaults to.
#[derive(Debug, Clone)]
pub struct ArtifactsGcOptions {
    pub older_than: String,
    pub dry_run: bool,
}

/// `artifactsGcArgs`.
pub fn artifacts_gc_args(options: &ArtifactsGcOptions) -> Vec<String> {
    let mut args = vec!["--older-than".to_string(), options.older_than.clone()];
    if options.dry_run {
        args.push("--dry-run".to_string());
    }
    args
}

/* ---------------------------- capability ------------------------------ */

/// `CapabilityLookup` — the `artifactsSupports`/`artifactsSupportsMutation`
/// cap argument: `None` = still probing (`undefined`), `Some(None)` =
/// probe failed/unavailable (`null`), `Some(Some)` = probed document.
pub type CapabilityLookup<'a> = Option<Option<&'a ArtifactsCapability>>;

/// `capabilityOk` — the refresh chain's capability gate: contract
/// prefix + every `REQUIRED_COMMANDS` entry in the flat `commands`
/// list. Returns `(contract, version)`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(ARTIFACTS_CONTRACT_PREFIX) {
        return None;
    }
    let commands = doc.get("commands").and_then(Value::as_array)?;
    for required in REQUIRED_COMMANDS {
        let found = commands.iter().any(|c| c.as_str() == Some(required));
        if !found {
            return None;
        }
    }
    Some((contract, s(doc.get("version")).unwrap_or_default()))
}

/// `artifactsSupports` — true when the host advertises a top-level
/// `command`; `None` cap = probing, `Some(None)` = unavailable.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `artifactsSupportsMutation` — a command is offerable only when it
/// is in the local allowlist AND advertised in BOTH
/// `mutation_commands` and the flat `commands` list.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    let cap = match cap {
        None => return None,
        Some(None) => return Some(false),
        Some(Some(cap)) => cap,
    };
    if !ARTIFACTS_MUTATION_COMMANDS.contains(&command) {
        return Some(false);
    }
    Some(
        cap.mutation_commands.contains(command) && cap.commands.contains(command),
    )
}

/* ------------------------------ store --------------------------------- */

/// `ArtifactsStore` — the per-machine projection map plus the refresh
/// dedup the TS `inflight` map provides, and the
/// `artifactsCapability` probe cache (30 s ok / 10 s err) with its own
/// inflight dedup.
#[derive(Debug, Default)]
pub struct ArtifactsStore {
    states: HashMap<String, ArtifactsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
    /// Capability probe documents keyed by machine with fetch
    /// timestamps — the TS `capabilityCache` TTLs.
    capabilities: HashMap<String, (Option<ArtifactsCapability>, u64)>,
    /// Machines with an `artifactsCapability` probe in flight.
    capability_inflight: HashSet<String>,
}

impl ArtifactsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getArtifactsState` — `None` is the TS `EMPTY` projection
    /// (`{kind:"loading"}`, no report).
    pub fn state(&self, machine: &str) -> Option<&ArtifactsMachineState> {
        self.states.get(machine)
    }

    /// The dialog-open window throttle: a refresh may start when none
    /// ran in the last `SNAPSHOT_REFRESH_MIN_MS`.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        self.last_refresh_at
            .get(machine)
            .map(|t| now_ms.saturating_sub(*t) >= SNAPSHOT_REFRESH_MIN_MS)
            .unwrap_or(true)
    }

    /// `refreshArtifacts` step 0 — the TS inflight dedup plus the
    /// "reset to loading (report cleared) unless already ready"
    /// transition. Returns `false` when a refresh is in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let was_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(ArtifactsMachineStatus::Ready { .. })
        );
        if !was_ready {
            self.states.insert(
                machine.to_string(),
                ArtifactsMachineState {
                    status: Some(ArtifactsMachineStatus::Loading),
                    report: None,
                    report_error: None,
                },
            );
        }
        true
    }

    /// Refresh settled — release the inflight slot.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    /// The plugin-list/boundary early exits — the TS writes
    /// `report: null, reportError: null` on EVERY one of these paths,
    /// so last-good data does NOT survive a boundary verdict.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: ArtifactsUnavailableReason,
        detail: Option<String>,
    ) {
        self.states.insert(
            machine.to_string(),
            ArtifactsMachineState {
                status: Some(ArtifactsMachineStatus::Unavailable { reason, detail }),
                report: None,
                report_error: None,
            },
        );
    }

    /// `setState(ready …)` after `capabilityOk` — `report` carries the
    /// previous ready report forward (the TS
    /// `previous?.status.kind === "ready" ? previous.report : null`).
    pub fn apply_capability_ready(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
    ) {
        let report = match self.states.get(machine) {
            Some(state)
                if matches!(state.status, Some(ArtifactsMachineStatus::Ready { .. })) =>
            {
                state.report.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            ArtifactsMachineState {
                status: Some(ArtifactsMachineStatus::Ready { contract, version }),
                report,
                report_error: None,
            },
        );
    }

    /// The `export` success handler — status stays whatever the
    /// capability step wrote (the TS `current?.status ?? ready`), the
    /// report is the fresh document.
    pub fn apply_export_ready(&mut self, machine: &str, report: ArtifactsExportReport) {
        if let Some(state) = self.states.get_mut(machine) {
            state.report = Some(report);
            state.report_error = None;
        }
    }

    /// The `export` failure handler — the machine stays `ready` (or
    /// becomes ready with the capability contract) and `report_error`
    /// records `reason[ — detail]`; last-good `report` is retained.
    pub fn apply_export_failed(
        &mut self,
        machine: &str,
        fallback_contract: &str,
        fallback_version: &str,
        classified: &ClassifiedArtifactsError,
    ) {
        let state = self
            .states
            .entry(machine.to_string())
            .or_insert_with(|| ArtifactsMachineState {
                status: Some(ArtifactsMachineStatus::Ready {
                    contract: fallback_contract.to_string(),
                    version: fallback_version.to_string(),
                }),
                report: None,
                report_error: None,
            });
        if state.status.is_none() {
            state.status = Some(ArtifactsMachineStatus::Ready {
                contract: fallback_contract.to_string(),
                version: fallback_version.to_string(),
            });
        }
        state.report_error = Some(if classified.detail.is_empty() {
            classified.reason.as_str().to_string()
        } else {
            format!("{} — {}", classified.reason.as_str(), classified.detail)
        });
    }

    /// The outer `catch` of `refreshArtifacts` — `unavailable` with
    /// the classified reason/detail; the report survives ONLY when the
    /// machine was previously `ready`.
    pub fn apply_refresh_failed(&mut self, machine: &str, classified: &ClassifiedArtifactsError) {
        let report = match self.states.get(machine) {
            Some(state)
                if matches!(state.status, Some(ArtifactsMachineStatus::Ready { .. })) =>
            {
                state.report.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            ArtifactsMachineState {
                status: Some(ArtifactsMachineStatus::Unavailable {
                    reason: classified.reason,
                    detail: Some(classified.detail.clone()),
                }),
                report,
                report_error: None,
            },
        );
    }

    /// Drop machines that left the machine list or went
    /// offline/disabled (the TS `onMachines`/`onMachineStatus` prune).
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
        self.last_refresh_at.retain(|m, _| keep.contains(m));
        self.capabilities.retain(|m, _| keep.contains(m));
        self.capability_inflight.retain(|m| keep.contains(m));
    }

    /* ---- capability probe cache (the TS `capabilityCache`) ---- */

    /// A cached capability entry still inside its TTL — `Some(Some)`
    /// ok doc, `Some(None)` cached failure, `None` = probe/expired.
    pub fn cached_capability(
        &self,
        machine: &str,
        now_ms: u64,
    ) -> Option<Option<ArtifactsCapability>> {
        let (cap, at) = self.capabilities.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        (now_ms.saturating_sub(*at) < ttl).then(|| cap.clone())
    }

    /// Begin a `capability` probe — `false` when one is already in
    /// flight (the TS `capabilityInflight` dedup).
    pub fn begin_capability_probe(&mut self, machine: &str) -> bool {
        self.capability_inflight.insert(machine.to_string())
    }

    /// Probe settled — release the inflight slot.
    pub fn end_capability_probe(&mut self, machine: &str) {
        self.capability_inflight.remove(machine);
    }

    /// Cache a probe verdict with its fetch timestamp.
    pub fn cache_capability(
        &mut self,
        machine: &str,
        cap: Option<ArtifactsCapability>,
        now_ms: u64,
    ) {
        self.capabilities.insert(machine.to_string(), (cap, now_ms));
    }
}

/* ------------------------- surface view helpers ------------------------ */

/// `formatTime` — `toLocaleString` has no CPUI analogue; ISO-slice
/// `YYYY-MM-DD HH:MM` (fixtures keep timestamps null → `—`).
pub fn format_time(iso: Option<&str>) -> String {
    match iso {
        Some(value) if value.len() >= 16 => {
            format!("{} {}", &value[..10], &value[11..16])
        }
        Some(value) => value.to_string(),
        None => "—".to_string(),
    }
}

/// `formatBytes` — human-readable byte size; `None` → `—`.
pub fn format_bytes(size: Option<f64>) -> String {
    let Some(size) = size else {
        return "—".to_string();
    };
    if size < 1024.0 {
        return format!("{} B", size as u64);
    }
    const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
    let mut value = size / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let decimals = if value >= 10.0 { 1 } else { 2 };
    format!("{:.*} {}", decimals, value, UNITS[unit])
}

/// `artifactFilename` — basename of `storage.ref` (the plugin's
/// sanitized filename), else the artifact id.
pub fn artifact_filename(record: &ArtifactRecord) -> String {
    match record.storage.reference.as_deref() {
        Some(reference) if !reference.is_empty() => reference
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(&record.artifact_id)
            .to_string(),
        _ => record.artifact_id.clone(),
    }
}

/// `verifyStatus` — verify verdict → `StatusBadgeStatus`.
pub fn verify_status_variant(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "corrupt" => "error",
        "missing" => "warning",
        _ => "neutral",
    }
}

/// `gcActionStatus` — gc per-entry action → `StatusBadgeStatus`.
pub fn gc_action_status_variant(action: &str) -> &'static str {
    if action == "deleted" || action == "would_delete" {
        "warning"
    } else {
        "neutral"
    }
}
