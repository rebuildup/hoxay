//! Artifact plugin surface state (issue #716) — the Rust port of
//! `src/shell/plugins/activity/artifacts.ts`, the ADR-0011 consumer of the
//! `rebuildup.artifacts` plugin (`herdr-plugins.artifacts/v1` pinned
//! at rebuildup/hoxay-plugins@d23205af, v0.9.0 — artifacts-v1,
//! plugin v0.2.0+).
//!
//! Semantics ported one-to-one:
//!
//! - Defensive document projections: data documents (`export`,
//!   `search`, `verify`, mutation results) allow an absent `contract`
//!   key but reject a foreign contract prefix; the `capability`
//!   document requires the prefix outright. Entries without an
//!   `artifact_id` are skipped — index-level parse failures are
//!   already reported via the `corrupt` id list.
//! - argv builders reproduce the pinned `cli.ts parseArgs` shapes:
//!   `export`/`search` share `[--kind] [--pane] [--agent]
//!   [--created-by] [--limit]` (the contract's `--session` record
//!   filter is deliberately never emitted — it collides with the
//!   CallOptions session selector upstream), `search` appends
//!   `[--since] [--until]` after the filters with the query as the
//!   first positional, `verify` takes an optional id positional,
//!   `register` is `--path`-only (`--stdin` bytes cannot cross the
//!   `plugin_call` envelope), `delete` adds `--force` only on
//!   explicit opt-in, `deliver` emits exactly one of `--agent`/`--pane`,
//!   `gc` requires `--older-than` with `--dry-run` opt-in.
//! - Mutation gating is the local `ARTIFACTS_MUTATION_COMMANDS`
//!   allowlist intersected with advertised `mutation_commands` AND
//!   `commands` — a partial plugin build fails closed.
//! - Error classification maps bridge `plugin_*` codes through the
//!   shared boundary table plus `session_unreachable` → `unreachable`
//!   (the plugin cannot reach the live herdr session for
//!   owner/staleness checks); every other code stays a plugin-side
//!   `error` with verbatim detail. The structured `error.hint` rides
//!   `ApiError.fields` verbatim.
//! - `export` (no args) is the eager per-machine read; an export
//!   failure keeps the machine `ready` with `report_error` set —
//!   last-good data is retained. `search`/`verify` are lazy surface
//!   fetches, never cached store-side.
//!
//! Like [`crate::handoffs::HandoffStore`] this module is pure state:
//! document parsing, argv construction, gating verdicts, the
//! per-machine status machine and the dialog view state. Frame
//! issuance and `rpc_result` correlation live in the view layer
//! (the dialog suite), which is also where the TS store's
//! snapshot-push refresh triggers land.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::git::{plugin_boundary_reason, PluginBoundaryReason};
use crate::usage::iso_instant;

pub const ARTIFACTS_PLUGIN_ID: &str = "rebuildup.artifacts";
pub const ARTIFACTS_CONTRACT_PREFIX: &str = "herdr-plugins.artifacts/";
/// Read commands the surface requires (`export`/`search`/`verify`).
pub const REQUIRED_COMMANDS: [&str; 3] = ["export", "search", "verify"];
/// Mutation commands this surface may invoke (issue #455).
pub const ARTIFACTS_MUTATION_COMMANDS: [&str; 4] = ["register", "delete", "deliver", "gc"];
/// `MUTATION_TIMEOUT_MS` — register can hash/copy payloads, `gc`
/// walks the index, `deliver` round-trips a herdr RPC.
pub const MUTATION_TIMEOUT_MS: u64 = 60_000;
/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` — the surface
/// `artifactsCapability` probe cache.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
/// `useDebouncedOptions` — the registry filter debounce.
pub const ARTIFACTS_FILTER_DEBOUNCE_MS: u64 = 400;
/// `FALLBACK_KINDS` — kind select options when the capability probe
/// has not resolved or advertises none.
pub const FALLBACK_KINDS: [&str; 5] = ["html", "image", "pdf", "file", "other"];
/// `CREATED_BY_VALUES` — `owner.created_by` contract values.
pub const CREATED_BY_VALUES: [&str; 6] = ["pane", "agent", "handoff", "script", "cli", "unknown"];

/* ------------------------------ model --------------------------------- */

/// `ArtifactsUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10) plus the plugin-side `error` bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl ArtifactsUnavailableReason {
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
/// `export` failure keeps the machine `ready` with `report_error`
/// set; last-good `report` data is retained.
#[derive(Debug, Clone, Default)]
pub struct ArtifactsMachineState {
    pub status: Option<ArtifactsMachineStatus>,
    /// Latest `export` report; `None` until the first successful fetch.
    pub report: Option<ArtifactsExportReport>,
    /// Classified failure detail when the last export fetch failed.
    pub report_error: Option<String>,
}

/* ---- capability ---- */

/// `ArtifactsCapability` — per-host capability probe document.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsCapability {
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

/* ---- record model ---- */

/// `ArtifactsOwner` — owner identity block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsOwner {
    pub pane_id: Option<String>,
    pub agent_session: Option<String>,
    pub created_by: Option<String>,
}

/// `ArtifactsStorage` — storage location; `resolved_path` is a path a
/// consumer may open, never payload bytes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsStorage {
    pub mode: Option<String>,
    pub ref_: Option<String>,
    pub resolved_path: Option<String>,
}

/// `ArtifactsMeta` — advisory meta; html records carry the
/// render-isolation notice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsMeta {
    pub render: Option<ArtifactsRenderMeta>,
}

/// `meta.render` — `{isolation, policy}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsRenderMeta {
    pub isolation: Option<String>,
    pub policy: Option<String>,
}

/// `ArtifactRecord` — one annotated artifact record: the contract's
/// record plus the read-time annotations (`missing_ref`,
/// `owner_stale`, recomputed `oversize`, merged `warnings`). Fields
/// stay nullable/open so additive contract values render verbatim.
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

/// Shared body of `export`/`list`/`search` responses.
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

/// `export`/`list`/`search` response: the index body plus a `query`
/// echo that is only populated by `search`.
pub type ArtifactsExportReport = ArtifactsIndexReport;
pub type ArtifactsSearchReport = ArtifactsIndexReport;

/// `ArtifactVerification` — per-artifact `verify` verdict (`status`
/// is verbatim ok|corrupt|missing).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactVerification {
    pub artifact_id: String,
    pub status: String,
    pub issues: Vec<String>,
    pub checks: ArtifactVerifyChecks,
    pub artifact: Option<ArtifactRecord>,
}

/// `verify` check booleans — all nullable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactVerifyChecks {
    pub payload_exists: Option<bool>,
    pub sha256_match: Option<bool>,
    pub size_match: Option<bool>,
    pub mime_match: Option<bool>,
}

/// `verify` summary counts — all nullable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsVerifySummary {
    pub total: Option<f64>,
    pub ok: Option<f64>,
    pub corrupt: Option<f64>,
    pub missing: Option<f64>,
}

/// `verify` response: per-artifact results + summary + index honesty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsVerifyReport {
    pub results: Vec<ArtifactVerification>,
    pub summary: ArtifactsVerifySummary,
    pub orphans: Vec<String>,
    pub corrupt: Vec<String>,
}

/* ---- mutation results ---- */

/// `delete` success body: `{artifact_id, storage_mode, removed_payload}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsDeleteResult {
    pub artifact_id: Option<String>,
    pub storage_mode: Option<String>,
    pub removed_payload: Option<bool>,
}

/// `deliver` target block `{kind, pane_id}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsDeliverTarget {
    pub kind: Option<String>,
    pub pane_id: Option<String>,
}

/// `deliver` success body: `{target, method, message, artifact}`.
/// `message` is the exact text sent — rendered verbatim.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsDeliverResult {
    pub artifact_id: Option<String>,
    pub target: ArtifactsDeliverTarget,
    pub method: Option<String>,
    pub message: Option<String>,
    pub artifact: Option<ArtifactRecord>,
}

/// One `gc` entry — `action`/`reason` stay verbatim contract words.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsGcEntry {
    pub artifact_id: String,
    /// `deleted` | `would_delete` | `skipped` (verbatim).
    pub action: Option<String>,
    /// `referenced` | `invalid_created_at` | `delete_failed` (verbatim).
    pub reason: Option<String>,
    pub storage_mode: Option<String>,
    pub removed_payload: Option<bool>,
    pub error: Option<String>,
}

/// `gc` totals — all nullable.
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

/// `gc` report: policy echo + per-entry actions + totals + honesty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsGcReport {
    /// `policy.older_than` echo.
    pub older_than: Option<String>,
    pub dry_run: Option<bool>,
    pub evaluated: Option<f64>,
    pub expired: Option<f64>,
    pub entries: Vec<ArtifactsGcEntry>,
    pub totals: ArtifactsGcTotals,
    pub orphans: Vec<String>,
    pub corrupt: Vec<String>,
}

/* ------------------------------ doc helpers --------------------------- */

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn s(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

fn boolean(value: Option<&Value>) -> Option<bool> {
    value.and_then(Value::as_bool)
}

fn bool_true(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool) == Some(true)
}

fn str_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Contract guard shared by every document parser: an absent `contract`
/// key is tolerated, a foreign prefix rejects.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None => true,
        Some(v) => v
            .as_str()
            .is_some_and(|c| c.starts_with(ARTIFACTS_CONTRACT_PREFIX)),
    }
}

fn owner_from_doc(raw: Option<&Value>) -> ArtifactsOwner {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return ArtifactsOwner::default();
    };
    ArtifactsOwner {
        pane_id: s(raw.get("pane_id")),
        agent_session: s(raw.get("agent_session")),
        created_by: s(raw.get("created_by")),
    }
}

fn storage_from_doc(raw: Option<&Value>) -> ArtifactsStorage {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return ArtifactsStorage::default();
    };
    ArtifactsStorage {
        mode: s(raw.get("mode")),
        ref_: s(raw.get("ref")),
        resolved_path: s(raw.get("resolved_path")),
    }
}

fn meta_from_doc(raw: Option<&Value>) -> Option<ArtifactsMeta> {
    let raw = raw.filter(|v| is_record(v))?;
    let render = raw.get("render").filter(|v| is_record(v));
    Some(ArtifactsMeta {
        render: render.map(|r| ArtifactsRenderMeta {
            isolation: s(r.get("isolation")),
            policy: s(r.get("policy")),
        }),
    })
}

/// `artifactRecordFromDoc` — tolerant annotated-record parser;
/// entries without an `artifact_id` return `None`.
pub fn artifact_record_from_doc(raw: &Value) -> Option<ArtifactRecord> {
    if !is_record(raw) {
        return None;
    }
    let artifact_id = s(raw.get("artifact_id")).filter(|i| !i.is_empty())?;
    Some(ArtifactRecord {
        artifact_id,
        kind: s(raw.get("kind")),
        title: s(raw.get("title")),
        host: s(raw.get("host")),
        session: s(raw.get("session")),
        owner: owner_from_doc(raw.get("owner")),
        storage: storage_from_doc(raw.get("storage")),
        size: num(raw.get("size")),
        mime: s(raw.get("mime")),
        sha256: s(raw.get("sha256")),
        oversize: bool_true(raw.get("oversize")),
        created_at: s(raw.get("created_at")),
        refs: str_array(raw.get("refs")),
        warnings: str_array(raw.get("warnings")),
        missing_ref: bool_true(raw.get("missing_ref")),
        owner_stale: bool_true(raw.get("owner_stale")),
        meta: meta_from_doc(raw.get("meta")),
    })
}

fn artifact_array_from_doc(raw: Option<&Value>) -> Vec<ArtifactRecord> {
    raw.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(artifact_record_from_doc).collect())
        .unwrap_or_default()
}

fn filters_from_doc(raw: Option<&Value>) -> Option<HashMap<String, String>> {
    let raw = raw.filter(|v| is_record(v))?;
    let out: HashMap<String, String> = raw
        .as_object()?
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect();
    (!out.is_empty()).then_some(out)
}

/// Shared `export`/`list`/`search` body; `None` on foreign contract
/// or missing `artifacts`.
fn artifacts_index_from_doc(doc: &Value) -> Option<ArtifactsIndexReport> {
    if !contract_allowed(doc) {
        return None;
    }
    if !doc.get("artifacts").is_some_and(Value::is_array) {
        return None;
    }
    Some(ArtifactsIndexReport {
        artifacts: artifact_array_from_doc(doc.get("artifacts")),
        total: num(doc.get("total")),
        returned: num(doc.get("returned")),
        complete: boolean(doc.get("complete")),
        filters: filters_from_doc(doc.get("filters")),
        orphans: str_array(doc.get("orphans")),
        corrupt: str_array(doc.get("corrupt")),
        session: s(doc.get("session")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `artifactsExportFromDoc` — `export`/`list` document; `None` on a
/// foreign contract or malformed payload.
pub fn artifacts_export_from_doc(doc: &Value) -> Option<ArtifactsIndexReport> {
    artifacts_index_from_doc(doc)
}

/// `artifactsSearchFromDoc` — the index body plus the query echo;
/// parsed identically to `export`.
pub fn artifacts_search_from_doc(doc: &Value) -> Option<ArtifactsIndexReport> {
    artifacts_index_from_doc(doc)
}

fn verification_from_doc(raw: &Value) -> Option<ArtifactVerification> {
    if !is_record(raw) {
        return None;
    }
    let artifact_id = s(raw.get("artifact_id")).filter(|i| !i.is_empty())?;
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    let checks_raw = raw.get("checks").filter(|v| is_record(v));
    let get_check = |key: &str| checks_raw.and_then(|c| boolean(c.get(key)));
    Some(ArtifactVerification {
        artifact_id,
        status,
        issues: str_array(raw.get("issues")),
        checks: ArtifactVerifyChecks {
            payload_exists: get_check("payload_exists"),
            sha256_match: get_check("sha256_match"),
            size_match: get_check("size_match"),
            mime_match: get_check("mime_match"),
        },
        artifact: raw.get("artifact").and_then(artifact_record_from_doc),
    })
}

/// `artifactsVerifyFromDoc` — `None` on a foreign contract or
/// missing `results`.
pub fn artifacts_verify_from_doc(doc: &Value) -> Option<ArtifactsVerifyReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let results_raw = doc.get("results")?.as_array()?;
    let results: Vec<ArtifactVerification> =
        results_raw.iter().filter_map(verification_from_doc).collect();
    let summary_raw = doc.get("summary").filter(|v| is_record(v));
    Some(ArtifactsVerifyReport {
        results,
        summary: ArtifactsVerifySummary {
            total: summary_raw.and_then(|s| num(s.get("total"))),
            ok: summary_raw.and_then(|s| num(s.get("ok"))),
            corrupt: summary_raw.and_then(|s| num(s.get("corrupt"))),
            missing: summary_raw.and_then(|s| num(s.get("missing"))),
        },
        orphans: str_array(doc.get("orphans")),
        corrupt: str_array(doc.get("corrupt")),
    })
}

/// `artifactsCapabilityFromDoc` — `None` on a foreign/missing
/// contract (the `contract` key is REQUIRED here, unlike the data
/// parsers).
pub fn artifacts_capability_from_doc(doc: &Value) -> Option<ArtifactsCapability> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(ARTIFACTS_CONTRACT_PREFIX) {
        return None;
    }
    Some(ArtifactsCapability {
        contract,
        version: s(doc.get("version")).unwrap_or_default(),
        read_only: bool_true(doc.get("read_only")),
        commands: str_array(doc.get("commands")).into_iter().collect(),
        mutation_commands: str_array(doc.get("mutation_commands")).into_iter().collect(),
        kinds: str_array(doc.get("kinds")),
        storage_modes: str_array(doc.get("storage_modes")),
    })
}

/// `artifactsDeleteFromDoc`.
pub fn artifacts_delete_from_doc(doc: &Value) -> Option<ArtifactsDeleteResult> {
    if !contract_allowed(doc) {
        return None;
    }
    Some(ArtifactsDeleteResult {
        artifact_id: s(doc.get("artifact_id")),
        storage_mode: s(doc.get("storage_mode")),
        removed_payload: boolean(doc.get("removed_payload")),
    })
}

/// `artifactsDeliverFromDoc`.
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
    let artifact_id = s(raw.get("artifact_id")).filter(|i| !i.is_empty())?;
    Some(ArtifactsGcEntry {
        artifact_id,
        action: s(raw.get("action")),
        reason: s(raw.get("reason")),
        storage_mode: s(raw.get("storage_mode")),
        removed_payload: boolean(raw.get("removed_payload")),
        error: s(raw.get("error")),
    })
}

/// `artifactsGcFromDoc` — `None` on a foreign contract or missing
/// `entries`.
pub fn artifacts_gc_from_doc(doc: &Value) -> Option<ArtifactsGcReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let entries_raw = doc.get("entries")?.as_array()?;
    let entries: Vec<ArtifactsGcEntry> =
        entries_raw.iter().filter_map(gc_entry_from_doc).collect();
    let policy_raw = doc.get("policy").filter(|v| is_record(v));
    let totals_raw = doc.get("totals").filter(|v| is_record(v));
    let t = |key: &str| totals_raw.and_then(|t| num(t.get(key)));
    Some(ArtifactsGcReport {
        older_than: policy_raw.and_then(|p| s(p.get("older_than"))),
        dry_run: boolean(doc.get("dry_run")),
        evaluated: num(doc.get("evaluated")),
        expired: num(doc.get("expired")),
        entries,
        totals: ArtifactsGcTotals {
            evaluated: t("evaluated"),
            expired: t("expired"),
            deleted: t("deleted"),
            would_delete: t("would_delete"),
            skipped_referenced: t("skipped_referenced"),
            skipped_other: t("skipped_other"),
            kept: t("kept"),
            errors: t("errors"),
        },
        orphans: str_array(doc.get("orphans")),
        corrupt: str_array(doc.get("corrupt")),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `classifyArtifactsError` result — boundary unavailability or a
/// plugin-side `error` with verbatim detail.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedArtifactsError {
    pub reason: ArtifactsUnavailableReason,
    pub detail: String,
}

/// `classifyArtifactsError` — boundary codes map via the shared table
/// plus `session_unreachable` (the plugin cannot reach the live herdr
/// session for owner/staleness checks); every other code
/// (`state_corrupt`, `lock_timeout`, `artifact_not_found`, …) stays
/// `error` with the plugin's own wording.
pub fn classify_artifacts_error(code: &str, detail: &str) -> ClassifiedArtifactsError {
    let reason = if code == "session_unreachable" {
        ArtifactsUnavailableReason::Unreachable
    } else {
        match plugin_boundary_reason(code) {
            Some(PluginBoundaryReason::NotInstalled) => ArtifactsUnavailableReason::NotInstalled,
            Some(PluginBoundaryReason::Disabled) => ArtifactsUnavailableReason::Disabled,
            Some(PluginBoundaryReason::Incompatible) => {
                ArtifactsUnavailableReason::Incompatible
            }
            Some(PluginBoundaryReason::Unreachable) => ArtifactsUnavailableReason::Unreachable,
            None => ArtifactsUnavailableReason::Error,
        }
    };
    ClassifiedArtifactsError {
        reason,
        detail: detail.to_string(),
    }
}

/// `artifactsErrorHint` — the plugin's structured `error.hint` carried
/// across the bridge in `ApiError.fields`. Verbatim or `None`.
pub fn error_hint(fields: Option<&Value>) -> Option<String> {
    fields?.get("hint")?.as_str().map(str::to_string)
}

/// `errorText` — the surface's failure phrasing:
/// `reason[ — detail][ (hint)]`.
pub fn error_text(classified: &ClassifiedArtifactsError, hint: Option<&str>) -> String {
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

/// The export-failure phrasing — classified reason + detail, NO hint
/// (the TS store composes `${reason}${detail ? ` — ${detail}` : ""}`).
pub fn report_error_text(classified: &ClassifiedArtifactsError) -> String {
    let mut text = classified.reason.as_str().to_string();
    if !classified.detail.is_empty() {
        text.push_str(" — ");
        text.push_str(&classified.detail);
    }
    text
}

/* --------------------------- argv builders (pure) --------------------- */

/// `ArtifactsReadOptions` — the shared filter/limit options for
/// `export`/`search`. `limit` mirrors the TS
/// `Number.isInteger && > 0` guard. The contract's `--session`
/// record-session filter is deliberately absent — the CLI's top-level
/// `parseArgs` consumes it as the herdr CallOptions session selector
/// before command flags are parsed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsReadOptions {
    pub kind: Option<String>,
    pub pane_id: Option<String>,
    pub agent_session: Option<String>,
    pub created_by: Option<String>,
    pub limit: Option<f64>,
}

fn push_non_empty(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(v) = value {
        if !v.is_empty() {
            args.push(flag.to_string());
            args.push(v.to_string());
        }
    }
}

/// `artifactsReadArgs` — `[--kind K] [--pane P] [--agent A]
/// [--created-by C] [--limit N]` in contract order.
pub fn artifacts_read_args(options: &ArtifactsReadOptions) -> Vec<String> {
    let mut args = Vec::new();
    push_non_empty(&mut args, "--kind", options.kind.as_deref());
    push_non_empty(&mut args, "--pane", options.pane_id.as_deref());
    push_non_empty(&mut args, "--agent", options.agent_session.as_deref());
    push_non_empty(&mut args, "--created-by", options.created_by.as_deref());
    if let Some(limit) = options.limit {
        if limit.is_finite() && limit.fract() == 0.0 && limit > 0.0 {
            args.push("--limit".to_string());
            args.push(format!("{}", limit as i64));
        }
    }
    args
}

/// `artifactsSearchArgs` — `search <query> [filters] [--since ISO]
/// [--until ISO] [--limit N]`… note the TS order: read args first,
/// then since/until appended, with the trimmed query prepended as the
/// first positional.
pub fn artifacts_search_args(
    query: &str,
    options: &ArtifactsReadOptions,
    since: Option<&str>,
    until: Option<&str>,
) -> Vec<String> {
    let mut args = artifacts_read_args(options);
    push_non_empty(&mut args, "--since", since);
    push_non_empty(&mut args, "--until", until);
    let mut out = vec![query.trim().to_string()];
    out.extend(args);
    out
}

/// `artifactsVerifyArgs` — `verify [artifact_id]`; no args verifies
/// the whole index.
pub fn artifacts_verify_args(artifact_id: Option<&str>) -> Vec<String> {
    match artifact_id {
        Some(id) if !id.is_empty() => vec![id.to_string()],
        _ => Vec::new(),
    }
}

/* ---- mutations ---- */

/// `ArtifactsRegisterOptions` — `register --path FILE [--kind KIND]
/// [--storage state_copy|path_ref] [--title TEXT] [--pane PANE]
/// [--created-by CREATED_BY] [--ref REF ...]`. `--stdin` is
/// deliberately unsupported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactsRegisterOptions {
    pub path: String,
    pub kind: Option<String>,
    pub storage: Option<String>,
    pub title: Option<String>,
    pub pane_id: Option<String>,
    pub created_by: Option<String>,
    pub refs: Vec<String>,
}

/// `artifactsRegisterArgs` — an empty trimmed `path` yields `[]`.
pub fn artifacts_register_args(options: &ArtifactsRegisterOptions) -> Vec<String> {
    let path = options.path.trim();
    if path.is_empty() {
        return Vec::new();
    }
    let mut args = vec!["--path".to_string(), path.to_string()];
    push_non_empty(&mut args, "--kind", options.kind.as_deref().filter(|k| !k.is_empty()));
    push_non_empty(&mut args, "--storage", options.storage.as_deref().filter(|k| !k.is_empty()));
    if let Some(title) = options.title.as_deref() {
        let t = title.trim();
        if !t.is_empty() {
            args.push("--title".to_string());
            args.push(t.to_string());
        }
    }
    if let Some(pane) = options.pane_id.as_deref() {
        let p = pane.trim();
        if !p.is_empty() {
            args.push("--pane".to_string());
            args.push(p.to_string());
        }
    }
    push_non_empty(&mut args, "--created-by", options.created_by.as_deref());
    for refr in &options.refs {
        let trimmed = refr.trim();
        if !trimmed.is_empty() {
            args.push("--ref".to_string());
            args.push(trimmed.to_string());
        }
    }
    args
}

/// `artifactsDeleteArgs` — `delete <id> [--force]`; `--force` only on
/// explicit opt-in for referenced records.
pub fn artifacts_delete_args(artifact_id: &str, force: bool) -> Vec<String> {
    if force {
        vec![artifact_id.to_string(), "--force".to_string()]
    } else {
        vec![artifact_id.to_string()]
    }
}

/// `ArtifactsDeliverTargetKind` — `agent` sends via `agent.prompt`,
/// `pane` via `pane.send_text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactsDeliverTargetKind {
    Agent,
    Pane,
}

/// `ArtifactsDeliverOptions` — `deliver <id> --pane|--agent PANE
/// [--note TEXT]`; exactly one target flag is emitted.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsDeliverOptions {
    pub artifact_id: String,
    pub target_kind: ArtifactsDeliverTargetKind,
    pub pane_id: String,
    pub note: Option<String>,
}

/// `artifactsDeliverArgs`.
pub fn artifacts_deliver_args(options: &ArtifactsDeliverOptions) -> Vec<String> {
    let mut args = vec![
        options.artifact_id.clone(),
        match options.target_kind {
            ArtifactsDeliverTargetKind::Agent => "--agent",
            ArtifactsDeliverTargetKind::Pane => "--pane",
        }
        .to_string(),
        options.pane_id.trim().to_string(),
    ];
    if let Some(note) = options.note.as_deref() {
        let n = note.trim();
        if !n.is_empty() {
            args.push("--note".to_string());
            args.push(n.to_string());
        }
    }
    args
}

/// `ArtifactsGcOptions` — `gc --older-than ISO [--dry-run]`.
#[derive(Debug, Clone, PartialEq)]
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

/* ------------------------- capability gating -------------------------- */

/// `CapabilityLookup` — the TS `cap: ArtifactsCapability | null |
/// undefined` tri-state reduced to `Option<Option<&…>>`:
/// `None` = still probing, `Some(None)` = boundary/foreign-contract
/// failure, `Some(Some(cap))` = resolved document.
pub type CapabilityLookup<'a> = Option<Option<&'a ArtifactsCapability>>;

/// `artifactsSupports` — true when the host advertises a top-level
/// `command`; `None` (probing) → `None`, failed probe → `Some(false)`.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `artifactsSupportsMutation` — a command is offerable only when it
/// is in the local allowlist AND advertised in BOTH
/// `mutation_commands` and the flat `commands` list; an older or
/// partial plugin build fails closed.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    let cap = match cap {
        None => return None,
        Some(None) => return Some(false),
        Some(Some(cap)) => cap,
    };
    if !ARTIFACTS_MUTATION_COMMANDS.contains(&command) {
        return Some(false);
    }
    Some(cap.mutation_commands.contains(command) && cap.commands.contains(command))
}

/// `capabilityOk` — the refresh-flow capability check: contract
/// prefix AND every `REQUIRED_COMMANDS` entry present in `commands`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(ARTIFACTS_CONTRACT_PREFIX) {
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

/// `SNAPSHOT_REFRESH_MIN_MS` — the same per-machine refresh throttle
/// the sibling plugin stores apply to the dialog-open window.
pub const SNAPSHOT_REFRESH_MIN_MS: u64 = 15_000;

/// `ArtifactsStore` — the per-machine projection map plus the
/// refresh dedup the TS `inflight` map provides. Frame issuance
/// stays in the view; this type owns status/report truth.
#[derive(Debug, Default)]
pub struct ArtifactsStore {
    states: HashMap<String, ArtifactsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// Capability documents keyed by machine with fetch timestamps —
    /// the TS `capabilityCache` TTLs (30 s ok / 10 s err) feeding the
    /// surface's `artifactsCapability` probe.
    capabilities: HashMap<String, (Option<ArtifactsCapability>, u64)>,
    /// Machines with an `artifactsCapability` probe in flight (the TS
    /// `capabilityInflight` dedup).
    capability_inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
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

    /// `refresh_due` — the dialog-open window throttle: a refresh may
    /// start when none ran in the last `SNAPSHOT_REFRESH_MIN_MS`.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        self.last_refresh_at
            .get(machine)
            .map(|t| now_ms.saturating_sub(*t) >= SNAPSHOT_REFRESH_MIN_MS)
            .unwrap_or(true)
    }

    /// `refreshArtifacts` step 0 — the TS inflight dedup plus the
    /// "reset to loading unless already ready" transition. Returns
    /// `false` when a refresh is already in flight.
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

    /// `setState(unavailable)` — a boundary/plugin-list verdict.
    /// Keeps a previous `ready` report like the TS `report` carry-over
    /// on the outer catch… note the early-exit paths (not_installed/
    /// disabled/incompatible) set `report: null` in TS; only the outer
    /// catch keeps the last-good report. This method is the early-exit
    /// shape: report cleared.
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

    /// The outer `catch` of `refreshArtifacts` — `unavailable` with
    /// the classified reason/detail, keeping the last-good report.
    pub fn apply_refresh_failed(
        &mut self,
        machine: &str,
        reason: ArtifactsUnavailableReason,
        detail: String,
    ) {
        let report = self
            .states
            .get(machine)
            .filter(|s| {
                matches!(
                    s.status.as_ref(),
                    Some(ArtifactsMachineStatus::Ready { .. })
                )
            })
            .and_then(|s| s.report.clone());
        self.states.insert(
            machine.to_string(),
            ArtifactsMachineState {
                status: Some(ArtifactsMachineStatus::Unavailable {
                    reason,
                    detail: Some(detail),
                }),
                report,
                report_error: None,
            },
        );
    }

    /// `setState(ready …)` after `capabilityOk` — keeps the previous
    /// report when the machine was already `ready`.
    pub fn apply_ready_kept(&mut self, machine: &str, contract: String, version: String) {
        let report = self
            .states
            .get(machine)
            .filter(|s| {
                matches!(
                    s.status.as_ref(),
                    Some(ArtifactsMachineStatus::Ready { .. })
                )
            })
            .and_then(|s| s.report.clone());
        self.states.insert(
            machine.to_string(),
            ArtifactsMachineState {
                status: Some(ArtifactsMachineStatus::Ready { contract, version }),
                report,
                report_error: None,
            },
        );
    }

    /// Successful `export` — applies the report under the current (or
    /// freshly-readied) status and clears `report_error`.
    pub fn apply_export(&mut self, machine: &str, report: ArtifactsExportReport) {
        let state = self
            .states
            .entry(machine.to_string())
            .or_insert_with(|| ArtifactsMachineState {
                status: Some(ArtifactsMachineStatus::Loading),
                report: None,
                report_error: None,
            });
        state.report = Some(report);
        state.report_error = None;
    }

    /// Failed `export` — keeps the machine `ready` (or readies it with
    /// the capability verdict), retains the last-good report and sets
    /// `report_error`.
    pub fn apply_export_error(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        error: String,
    ) {
        let state = self
            .states
            .entry(machine.to_string())
            .or_insert_with(|| ArtifactsMachineState {
                status: None,
                report: None,
                report_error: None,
            });
        if !matches!(
            state.status.as_ref(),
            Some(ArtifactsMachineStatus::Ready { .. })
        ) {
            state.status = Some(ArtifactsMachineStatus::Ready { contract, version });
        }
        state.report_error = Some(error);
    }

    /// Drop machines that left the machine list (the TS `onMachines`
    /// prune).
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
    pub fn cached_capability(&self, machine: &str, now_ms: u64) -> Option<Option<ArtifactsCapability>> {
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
    pub fn cache_capability(&mut self, machine: &str, cap: Option<ArtifactsCapability>, now_ms: u64) {
        self.capabilities
            .insert(machine.to_string(), (cap, now_ms));
    }

    /// The dialog's probe lookup — `None` while probing, `Some(None)`
    /// on failure, `Some(Some(cap))` when resolved.
    pub fn capability_lookup<'a>(
        &'a self,
        dialog_capability: &'a ArtifactsCapabilityProbe,
    ) -> CapabilityLookup<'a> {
        match dialog_capability {
            ArtifactsCapabilityProbe::Probing => None,
            ArtifactsCapabilityProbe::Failed => Some(None),
            ArtifactsCapabilityProbe::Ready(cap) => Some(Some(cap)),
        }
    }
}

/* ------------------------- dialog view state --------------------------- */

/// The surface-level capability probe state — the TS `cap`
/// `useState<ArtifactsCapability | null | undefined>`: `undefined`
/// while probing, `null` on boundary/foreign-contract failure.
#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactsCapabilityProbe {
    Probing,
    Failed,
    Ready(ArtifactsCapability),
}

/// One lazy section's state — report + classified error text +
/// explicit `loading` flag (the TS `useState` triple).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsSection<R> {
    pub report: Option<R>,
    pub error: Option<String>,
    pub loading: bool,
}

impl<R> Default for ArtifactsSection<R> {
    fn default() -> Self {
        Self {
            report: None,
            error: None,
            loading: false,
        }
    }
}

impl<R> ArtifactsSection<R> {
    /// Begin a fetch — `loading` true, error cleared, report kept
    /// (the TS `setLoading(true); setError(null)` keeps `report`).
    pub fn begin(&mut self) {
        self.loading = true;
        self.error = None;
    }

    /// Fetch settled successfully.
    pub fn apply_report(&mut self, report: R) {
        self.report = Some(report);
        self.error = None;
        self.loading = false;
    }

    /// Fetch settled with a classified error text.
    pub fn apply_error(&mut self, error: String) {
        self.error = Some(error);
        self.loading = false;
    }
}

/// `ArtifactFilters` — the shared kind/pane/created-by filter set
/// (registry + search share it; search adds since/until).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtifactFilters {
    pub kind: String,
    pub pane_id: String,
    pub created_by: String,
}

/// `filtersActive` — any non-empty filter (kind/created-by verbatim,
/// pane trimmed).
pub fn filters_active(filters: &ArtifactFilters) -> bool {
    !filters.kind.is_empty() || !filters.pane_id.trim().is_empty() || !filters.created_by.is_empty()
}

/// `filtersToOptions` — the shared filter fields as read options.
pub fn filters_to_options(filters: &ArtifactFilters) -> ArtifactsReadOptions {
    ArtifactsReadOptions {
        kind: (!filters.kind.is_empty()).then(|| filters.kind.clone()),
        pane_id: {
            let p = filters.pane_id.trim();
            (!p.is_empty()).then(|| p.to_string())
        },
        created_by: (!filters.created_by.is_empty()).then(|| filters.created_by.clone()),
        ..Default::default()
    }
}

/// `ArtifactsRegisterOptions` builder from the form — `refs` is the
/// textarea's one-per-line convention.
pub fn register_options_from_form(
    path: &str,
    kind: &str,
    storage: &str,
    title: &str,
    pane_id: &str,
    created_by: &str,
    refs: &str,
) -> ArtifactsRegisterOptions {
    ArtifactsRegisterOptions {
        path: path.to_string(),
        kind: (!kind.is_empty()).then(|| kind.to_string()),
        storage: (!storage.is_empty()).then(|| storage.to_string()),
        title: (!title.trim().is_empty()).then(|| title.to_string()),
        pane_id: (!pane_id.trim().is_empty()).then(|| pane_id.to_string()),
        created_by: (!created_by.is_empty()).then(|| created_by.to_string()),
        refs: refs
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
    }
}

/// `ArtifactRowAction` — the two per-record mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactRowAction {
    Deliver,
    Delete,
}

impl ArtifactRowAction {
    /// The mutation command name.
    pub fn command(self) -> &'static str {
        match self {
            Self::Deliver => "deliver",
            Self::Delete => "delete",
        }
    }

    /// `ROW_ACTION_TITLES`.
    pub fn title(self) -> &'static str {
        match self {
            Self::Deliver => "Deliver artifact?",
            Self::Delete => "Delete artifact?",
        }
    }

    /// `ROW_ACTION_CONFIRM`.
    pub fn confirm_label(self) -> &'static str {
        match self {
            Self::Deliver => "Deliver",
            Self::Delete => "Delete",
        }
    }
}

/// `ArtifactMutationResult` — the verbatim result document of a
/// successful row mutation.
#[derive(Debug, Clone, PartialEq)]
pub enum ArtifactMutationResult {
    Deliver(Box<ArtifactsDeliverResult>),
    Delete(Box<ArtifactsDeleteResult>),
}

/// `ArtifactMutationDialog` state — one open row mutation at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactRowMutation {
    pub action: ArtifactRowAction,
    pub record: ArtifactRecord,
    pub target_kind: ArtifactsDeliverTargetKind,
    pub pane_id: String,
    pub note: String,
    pub force: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub result: Option<ArtifactMutationResult>,
}

impl ArtifactRowMutation {
    /// `ArtifactMutationDialog` mount state — `paneId` seeds from the
    /// record owner, `targetKind` defaults to `agent`.
    pub fn new(action: ArtifactRowAction, record: &ArtifactRecord) -> Self {
        Self {
            action,
            record: record.clone(),
            target_kind: ArtifactsDeliverTargetKind::Agent,
            pane_id: record.owner.pane_id.clone().unwrap_or_default(),
            note: String::new(),
            force: false,
            busy: false,
            error: None,
            result: None,
        }
    }

    /// `formValid` — deliver needs a non-empty target pane; delete is
    /// always valid (referenced records need the explicit `force`).
    pub fn form_valid(&self) -> bool {
        match self.action {
            ArtifactRowAction::Deliver => !self.pane_id.trim().is_empty(),
            ArtifactRowAction::Delete => true,
        }
    }

    /// `referenced` — the record carries refs; delete refuses without
    /// `--force`.
    pub fn referenced(&self) -> bool {
        !self.record.refs.is_empty()
    }

    /// The argv for the pending submit.
    pub fn args(&self) -> Vec<String> {
        match self.action {
            ArtifactRowAction::Deliver => artifacts_deliver_args(&ArtifactsDeliverOptions {
                artifact_id: self.record.artifact_id.clone(),
                target_kind: self.target_kind,
                pane_id: self.pane_id.clone(),
                note: Some(self.note.clone()),
            }),
            ArtifactRowAction::Delete => {
                artifacts_delete_args(&self.record.artifact_id, self.force)
            }
        }
    }
}

/// `RegisterArtifactDialog` state — registers an existing host path.
#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub struct ArtifactsRegisterForm {
    pub path: String,
    pub kind: String,
    pub storage: String,
    pub title: String,
    pub pane_id: String,
    pub created_by: String,
    /// One ref per line (`<plugin>:<kind>/<id>` convention).
    pub refs: String,
    pub busy: bool,
    pub error: Option<String>,
    /// The persisted record on success — the dialog's done state.
    pub record: Option<ArtifactRecord>,
}


impl ArtifactsRegisterForm {
    /// `formValid` — a non-empty trimmed path.
    pub fn form_valid(&self) -> bool {
        !self.path.trim().is_empty()
    }

    /// The register argv (empty when the path is blank — callers gate
    /// on `form_valid` like the TS `submit`).
    pub fn args(&self) -> Vec<String> {
        artifacts_register_args(&register_options_from_form(
            &self.path,
            &self.kind,
            &self.storage,
            &self.title,
            &self.pane_id,
            &self.created_by,
            &self.refs,
        ))
    }
}

/// `GcArtifactsDialog` state — age-based retention; `dry_run` defaults
/// to true (the safe first step).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsGcForm {
    /// `datetime-local` raw text; validity via [`iso_instant`].
    pub older_than: String,
    pub dry_run: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub report: Option<ArtifactsGcReport>,
}

impl Default for ArtifactsGcForm {
    fn default() -> Self {
        Self {
            older_than: String::new(),
            dry_run: true,
            busy: false,
            error: None,
            report: None,
        }
    }
}

impl ArtifactsGcForm {
    /// `olderThanValid` — a parseable date/time (the TS
    /// `!Number.isNaN(date.getTime())` guard, approximated by the
    /// shared ISO-shape check like the usage filters).
    pub fn older_than_valid(&self) -> bool {
        iso_instant(&self.older_than).is_some()
    }

    /// `formValid`.
    pub fn form_valid(&self) -> bool {
        self.older_than_valid()
    }

    /// The gc argv — `older_than` normalizes zone-less local text to a
    /// UTC instant like the usage filters; explicit zones and dates
    /// pass through verbatim. `form_valid` already gates invalid input.
    pub fn args(&self) -> Vec<String> {
        artifacts_gc_args(&ArtifactsGcOptions {
            older_than: iso_instant(&self.older_than)
                .unwrap_or_else(|| self.older_than.trim().to_string()),
            dry_run: self.dry_run,
        })
    }
}

/// The open `ArtifactsSurface` dialog's client-side state — filters,
/// search/verify lazy sections, the mutation nonce and the three
/// mutation forms. Machine status/report truth lives in
/// [`ArtifactsStore`], the same split as the TS store/component
/// boundary.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactsDialog {
    pub machine: String,
    /// Surface capability probe (`artifactsCapability`) — feeds the
    /// mutation/supports gates and the kind select.
    pub capability: ArtifactsCapabilityProbe,
    /// Registry filter bar (shared with search's kind/pane/created-by).
    pub filters: ArtifactFilters,
    /// Search-only `since`/`until` bounds (`datetime-local` text).
    pub since: String,
    pub until: String,
    /// Search query text.
    pub query: String,
    /// Last filter edit timestamp (ms) — the debounce anchor.
    pub filters_changed_ms: Option<u64>,
    /// Bumped after any successful mutation so the registry section
    /// refetches the post-mutation index (the TS `mutationNonce`).
    pub mutation_nonce: u64,
    /// Last issued registry fetch signature `"nonce\nsig"` — the TS
    /// `[machine, options, refreshNonce]` effect deps reduced to a
    /// key compare.
    pub registry_issued: Option<String>,
    /// Registry section state (the debounced filtered `export`).
    pub registry: ArtifactsSection<ArtifactsExportReport>,
    /// Search section state.
    pub search: ArtifactsSection<ArtifactsSearchReport>,
    /// `searched` — the query echo shown with results.
    pub searched: Option<String>,
    /// Verify section state.
    pub verify: ArtifactsSection<ArtifactsVerifyReport>,
    /// `RegisterArtifactDialog` — `Some` while open.
    pub register: Option<ArtifactsRegisterForm>,
    /// `GcArtifactsDialog` — `Some` while open.
    pub gc: Option<ArtifactsGcForm>,
    /// `ArtifactMutationDialog` — `Some` while open.
    pub row_mutation: Option<ArtifactRowMutation>,
}

impl ArtifactsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            capability: ArtifactsCapabilityProbe::Probing,
            filters: ArtifactFilters::default(),
            since: String::new(),
            until: String::new(),
            query: String::new(),
            filters_changed_ms: None,
            mutation_nonce: 0,
            registry_issued: None,
            // The TS RegistrySection mounts with `loading = true` —
            // its export effect fires on first render.
            registry: ArtifactsSection {
                report: None,
                error: None,
                loading: true,
            },
            search: ArtifactsSection::default(),
            searched: None,
            verify: ArtifactsSection::default(),
            register: None,
            gc: None,
            row_mutation: None,
        }
    }

    /// The capability lookup for gating helpers.
    pub fn capability_lookup(&self) -> CapabilityLookup<'_> {
        match &self.capability {
            ArtifactsCapabilityProbe::Probing => None,
            ArtifactsCapabilityProbe::Failed => Some(None),
            ArtifactsCapabilityProbe::Ready(cap) => Some(Some(cap)),
        }
    }

    /// `kinds` — the capability-advertised kinds or the fallback list.
    pub fn kinds(&self) -> &[String] {
        match &self.capability {
            ArtifactsCapabilityProbe::Ready(cap) if !cap.kinds.is_empty() => &cap.kinds,
            _ => &[],
        }
    }

    /// The kind select options — capability kinds or `FALLBACK_KINDS`.
    pub fn kind_options(&self) -> Vec<String> {
        let kinds = self.kinds();
        if kinds.is_empty() {
            FALLBACK_KINDS.iter().map(|k| k.to_string()).collect()
        } else {
            kinds.to_vec()
        }
    }

    /// `filtersToOptions(filters)` for the registry/search reads.
    pub fn read_options(&self) -> ArtifactsReadOptions {
        filters_to_options(&self.filters)
    }

    /// The registry fetch signature — `"nonce\nkind|pane|created_by"`.
    /// The nonce is the mutation invalidation signal; the filter part
    /// is the debounced options signature.
    fn registry_signature(&self) -> String {
        let f = &self.filters;
        format!(
            "{}\n{}|{}|{}",
            self.mutation_nonce,
            f.kind,
            f.pane_id.trim(),
            f.created_by
        )
    }

    /// Record a filter edit — arms the
    /// [`ARTIFACTS_FILTER_DEBOUNCE_MS`] debounce and mirrors the TS
    /// `onFiltersChange` which also copies kind/pane/created-by into
    /// the search filters (they share `filters`; only since/until are
    /// search-local, already separate fields).
    pub fn note_filters_changed(&mut self, now_ms: u64) {
        self.filters_changed_ms = Some(now_ms);
    }

    /// The registry section should (re)issue now. Returns the issued
    /// signature to store, or `None` when the issued key already
    /// matches. A `mutation_nonce` change refetches immediately (the
    /// TS `refreshNonce` dep bypasses the options debounce); a pure
    /// filter change waits out the 400 ms debounce like
    /// `useDebouncedOptions`.
    pub fn registry_due(&self, now_ms: u64) -> Option<String> {
        let key = self.registry_signature();
        let Some(issued) = &self.registry_issued else {
            return Some(key);
        };
        if issued == &key {
            return None;
        }
        let issued_nonce = issued.split('\n').next().unwrap_or("");
        let current_nonce = key.split('\n').next().unwrap_or("");
        if issued_nonce != current_nonce {
            return Some(key);
        }
        // Filter-only change — the debounce must elapse.
        match self.filters_changed_ms {
            Some(t) if now_ms.saturating_sub(t) < ARTIFACTS_FILTER_DEBOUNCE_MS => None,
            _ => Some(key),
        }
    }

    /// Mark the issued registry signature after the `export` call
    /// goes out.
    pub fn note_registry_issued(&mut self, key: String) {
        self.registry_issued = Some(key);
    }

    /// Apply a registry `export` result — only while the issued
    /// signature is still current (the TS `cancelled` cleanup).
    pub fn apply_registry_report(&mut self, key: &str, report: ArtifactsExportReport) {
        if self.registry_issued.as_deref() != Some(key) {
            return;
        }
        self.registry.apply_report(report);
    }

    /// Apply a registry `export` failure — same staleness guard.
    pub fn apply_registry_error(&mut self, key: &str, error: String) {
        if self.registry_issued.as_deref() != Some(key) {
            return;
        }
        self.registry.apply_error(error);
    }

    /// `onMutated` — bump the nonce (registry refetch) and signal the
    /// store refresh; returns nothing, the view issues the frames.
    pub fn note_mutated(&mut self) {
        self.mutation_nonce += 1;
    }

    /// `runSearch` guard — empty query or in-flight submit is a no-op.
    pub fn search_can_submit(&self) -> bool {
        !self.query.trim().is_empty() && !self.search.loading
    }

    /// Begin a search submit — clears the error and marks loading.
    pub fn begin_search(&mut self) {
        self.search.begin();
    }

    /// `runVerify` guard.
    pub fn verify_can_submit(&self) -> bool {
        !self.verify.loading
    }

    /// Begin a verify submit.
    pub fn begin_verify(&mut self) {
        self.verify.begin();
    }

    /// `runSearch` success — report + the `searched` query echo.
    pub fn apply_search_report(&mut self, report: ArtifactsSearchReport) {
        self.searched = Some(self.query.trim().to_string());
        self.search.apply_report(report);
    }

    /// `runSearch`/`runVerify` failure text — `errorText(e)` phrasing.
    pub fn apply_search_error(&mut self, error: String) {
        self.search.apply_error(error);
    }

    /// Verify result.
    pub fn apply_verify_report(&mut self, report: ArtifactsVerifyReport) {
        self.verify.apply_report(report);
    }

    /// Verify failure.
    pub fn apply_verify_error(&mut self, error: String) {
        self.verify.apply_error(error);
    }
}

/* --------------------------- presentation ------------------------------ */

/// `formatTime` — ISO → `YYYY-MM-DD HH:MM` like the sibling surfaces'
/// `format_time` (invalid input renders verbatim, `None` → `—`).
pub fn format_time(iso: Option<&str>) -> String {
    crate::handoffs::format_time(iso)
}

/// `formatBytes` — `size` → `B`/`KiB`/`MiB`/`GiB` with the TS precision
/// rule (`>= 10` → 1 decimal, else 2); `None` → `—`.
pub fn format_bytes(size: Option<f64>) -> String {
    let Some(size) = size else {
        return "—".to_string();
    };
    if size < 1024.0 {
        return format!("{} B", size as i64);
    }
    let units = ["KiB", "MiB", "GiB"];
    let mut value = size / 1024.0;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let decimals = if value >= 10.0 { 1 } else { 2 };
    format!("{value:.decimals$} {}", units[unit])
}

/// `artifactFilename` — basename of the storage ref, falling back to
/// the artifact id.
pub fn artifact_filename(record: &ArtifactRecord) -> String {
    let Some(r) = record.storage.ref_.as_deref() else {
        return record.artifact_id.clone();
    };
    if r.is_empty() {
        return record.artifact_id.clone();
    }
    match r.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => record.artifact_id.clone(),
    }
}

/// `verifyStatus` → badge variant name (`ok`→success, `corrupt`→error,
/// `missing`→warning, else neutral).
pub fn verify_status_variant(status: &str) -> &'static str {
    match status {
        "ok" => "success",
        "corrupt" => "error",
        "missing" => "warning",
        _ => "neutral",
    }
}

/// `gcActionStatus` — `deleted`/`would_delete` → warning, else neutral.
pub fn gc_action_variant(action: &str) -> &'static str {
    match action {
        "deleted" | "would_delete" => "warning",
        _ => "neutral",
    }
}

/// `HonestFlags` warnings filter — the three flag-named warnings are
/// rendered as dedicated badges; the rest render verbatim.
pub fn extra_warnings(record: &ArtifactRecord) -> Vec<&str> {
    record
        .warnings
        .iter()
        .map(String::as_str)
        .filter(|w| {
            !matches!(*w, "storage_ref_missing" | "owner_stale" | "oversize")
        })
        .collect()
}

/// `ownerBits` — `pane … · agent … · by …` joined line.
pub fn owner_bits(record: &ArtifactRecord) -> String {
    let mut bits = Vec::new();
    if let Some(pane) = &record.owner.pane_id {
        bits.push(format!("pane {pane}"));
    }
    if let Some(agent) = &record.owner.agent_session {
        bits.push(format!("agent {agent}"));
    }
    if let Some(by) = &record.owner.created_by {
        bits.push(format!("by {by}"));
    }
    bits.join(" · ")
}

/// `host / session` display line — `None` when both are absent.
pub fn host_session_text(record: &ArtifactRecord) -> Option<String> {
    let parts: Vec<&str> = [record.host.as_deref(), record.session.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| parts.join(" / "))
}

/// `artifactIdentityLines` — the confirmation dialog's identity block.
pub fn artifact_identity_lines(record: &ArtifactRecord) -> Vec<String> {
    let mut lines = vec![
        format!(
            "artifact {}{}",
            record.artifact_id,
            record
                .kind
                .as_deref()
                .map(|k| format!(" ({k})"))
                .unwrap_or_default()
        ),
        record
            .title
            .clone()
            .unwrap_or_else(|| artifact_filename(record)),
        format!(
            "created {} · {}{}",
            format_time(record.created_at.as_deref()),
            format_bytes(record.size),
            record
                .mime
                .as_deref()
                .map(|m| format!(" · {m}"))
                .unwrap_or_default()
        ),
    ];
    if let Some(host_bits) = host_session_text(record).filter(|s| !s.is_empty()) {
        lines.push(format!("host/session {host_bits}"));
    }
    if let Some(mode) = &record.storage.mode {
        lines.push(format!("storage {mode}"));
    }
    if let Some(path) = &record.storage.resolved_path {
        lines.push(format!("path {path}"));
    }
    if !record.refs.is_empty() {
        lines.push(format!("refs {}", record.refs.join(", ")));
    }
    if record.missing_ref {
        lines.push("missing_ref — payload absent or unsafe".to_string());
    }
    if record.owner_stale {
        lines.push("owner_stale — owner pane not in live snapshot".to_string());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.artifacts/v1";

    fn record_doc() -> Value {
        json!({
            "artifact_id": "art-1",
            "kind": "html",
            "title": "Report",
            "host": "macbook",
            "session": "default",
            "owner": {"pane_id": "w1:p1", "agent_session": "sess-1", "created_by": "agent"},
            "storage": {"mode": "state_copy", "ref": "art-1.html", "resolved_path": "/state/artifacts/art-1.html"},
            "size": 2048,
            "mime": "text/html",
            "sha256": "abc123",
            "oversize": false,
            "created_at": "2026-02-01T00:00:00.000Z",
            "refs": ["handoff:record/h-1"],
            "warnings": ["storage_ref_missing", "custom_warn"],
            "missing_ref": false,
            "owner_stale": true,
            "meta": {"render": {"isolation": "required", "policy": "client"}}
        })
    }

    fn export_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "export",
            "artifacts": [record_doc(), {"junk": true}, {"artifact_id": ""}],
            "total": 3,
            "returned": 1,
            "complete": false,
            "filters": {"kind": "html"},
            "orphans": ["orphan-1"],
            "corrupt": ["corrupt-1"],
            "session": "default",
            "generated_at": "2026-02-01T01:00:00.000Z",
            "query": null
        })
    }

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "plugin": "rebuildup.artifacts",
            "version": "0.2.0",
            "read_only": false,
            "commands": ["export", "search", "verify", "register", "delete", "deliver", "gc", "capability"],
            "mutation_commands": ["register", "delete", "deliver", "gc"],
            "kinds": ["html", "image", "pdf", "file", "other"],
            "storage_modes": ["state_copy", "path_ref"],
            "generated_at": "2026-02-01T00:00:00.000Z"
        })
    }

    fn verify_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "verify",
            "results": [
                {
                    "artifact_id": "art-1",
                    "status": "corrupt",
                    "issues": ["sha256 mismatch"],
                    "checks": {"payload_exists": true, "sha256_match": false, "size_match": true, "mime_match": null},
                    "artifact": record_doc()
                },
                {"junk": true}
            ],
            "summary": {"total": 2, "ok": 1, "corrupt": 1, "missing": 0},
            "orphans": [],
            "corrupt": ["corrupt-1"]
        })
    }

    fn gc_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "gc",
            "policy": {"older_than": "2026-01-01T00:00:00.000Z"},
            "dry_run": true,
            "evaluated": 5,
            "expired": 2,
            "entries": [
                {"artifact_id": "art-1", "action": "would_delete", "reason": null, "storage_mode": "state_copy", "removed_payload": null, "error": null},
                {"artifact_id": "art-2", "action": "skipped", "reason": "referenced", "storage_mode": "path_ref", "removed_payload": false, "error": null},
                {"junk": true}
            ],
            "totals": {"evaluated": 5, "expired": 2, "deleted": 0, "would_delete": 2, "skipped_referenced": 1, "skipped_other": 2, "kept": 3, "errors": 0},
            "orphans": ["orphan-1"],
            "corrupt": []
        })
    }

    /* ------------------------------ constants ------------------------ */

    #[test]
    fn constants_match_pinned_contract() {
        assert_eq!(ARTIFACTS_PLUGIN_ID, "rebuildup.artifacts");
        assert_eq!(ARTIFACTS_CONTRACT_PREFIX, "herdr-plugins.artifacts/");
        assert_eq!(REQUIRED_COMMANDS, ["export", "search", "verify"]);
        assert_eq!(
            ARTIFACTS_MUTATION_COMMANDS,
            ["register", "delete", "deliver", "gc"]
        );
    }

    /* ------------------------------ parsers -------------------------- */

    #[test]
    fn record_parser_tolerant_and_skips_missing_id() {
        let rec = artifact_record_from_doc(&record_doc()).unwrap();
        assert_eq!(rec.artifact_id, "art-1");
        assert_eq!(rec.kind.as_deref(), Some("html"));
        assert_eq!(rec.owner.pane_id.as_deref(), Some("w1:p1"));
        assert_eq!(rec.storage.resolved_path.as_deref(), Some("/state/artifacts/art-1.html"));
        assert_eq!(rec.refs, vec!["handoff:record/h-1"]);
        assert!(rec.owner_stale);
        assert!(!rec.missing_ref);
        assert_eq!(
            rec.meta.as_ref().and_then(|m| m.render.as_ref()).and_then(|r| r.isolation.as_deref()),
            Some("required")
        );
        assert!(artifact_record_from_doc(&json!({"junk": true})).is_none());
        assert!(artifact_record_from_doc(&json!({"artifact_id": ""})).is_none());
        assert!(artifact_record_from_doc(&json!([])).is_none());
    }

    #[test]
    fn export_parser_skips_malformed_entries() {
        let report = artifacts_export_from_doc(&export_doc()).unwrap();
        assert_eq!(report.artifacts.len(), 1);
        assert_eq!(report.artifacts[0].artifact_id, "art-1");
        assert_eq!(report.total, Some(3.0));
        assert_eq!(report.returned, Some(1.0));
        assert_eq!(report.complete, Some(false));
        assert_eq!(report.filters.as_ref().unwrap().get("kind").unwrap(), "html");
        assert_eq!(report.orphans, vec!["orphan-1"]);
        assert_eq!(report.corrupt, vec!["corrupt-1"]);
    }

    #[test]
    fn contract_guard_allows_absent_rejects_foreign() {
        let mut doc = export_doc();
        doc.as_object_mut().unwrap().remove("contract");
        assert!(artifacts_export_from_doc(&doc).is_some());
        doc["contract"] = json!("herdr-plugins.other/v1");
        assert!(artifacts_export_from_doc(&doc).is_none());
        doc["contract"] = json!(42);
        assert!(artifacts_export_from_doc(&doc).is_none());
        // Missing artifacts array rejects.
        let mut doc = export_doc();
        doc.as_object_mut().unwrap().remove("artifacts");
        assert!(artifacts_export_from_doc(&doc).is_none());
    }

    #[test]
    fn verify_parser() {
        let report = artifacts_verify_from_doc(&verify_doc()).unwrap();
        assert_eq!(report.results.len(), 1);
        let r = &report.results[0];
        assert_eq!(r.status, "corrupt");
        assert_eq!(r.checks.sha256_match, Some(false));
        assert_eq!(r.checks.mime_match, None);
        assert_eq!(r.artifact.as_ref().unwrap().artifact_id, "art-1");
        assert_eq!(report.summary.corrupt, Some(1.0));
        assert_eq!(report.corrupt, vec!["corrupt-1"]);
        assert!(artifacts_verify_from_doc(&json!({"contract": CONTRACT})).is_none());
    }

    #[test]
    fn gc_parser() {
        let report = artifacts_gc_from_doc(&gc_doc()).unwrap();
        assert_eq!(report.entries.len(), 2);
        assert_eq!(report.entries[0].action.as_deref(), Some("would_delete"));
        assert_eq!(report.entries[1].reason.as_deref(), Some("referenced"));
        assert_eq!(report.older_than.as_deref(), Some("2026-01-01T00:00:00.000Z"));
        assert_eq!(report.dry_run, Some(true));
        assert_eq!(report.totals.would_delete, Some(2.0));
        assert_eq!(report.totals.errors, Some(0.0));
    }

    #[test]
    fn capability_parser_requires_contract() {
        let cap = artifacts_capability_from_doc(&capability_doc()).unwrap();
        assert_eq!(cap.contract, CONTRACT);
        assert!(!cap.read_only);
        assert!(cap.commands.contains("export"));
        assert!(cap.mutation_commands.contains("gc"));
        assert_eq!(cap.kinds.len(), 5);
        // Missing/foreign contract rejects.
        assert!(artifacts_capability_from_doc(&json!({"commands": []})).is_none());
        let mut foreign = capability_doc();
        foreign["contract"] = json!("herdr-plugins.other/v1");
        assert!(artifacts_capability_from_doc(&foreign).is_none());
    }

    /* --------------------------- argv builders ----------------------- */

    #[test]
    fn read_args_contract_order() {
        let args = artifacts_read_args(&ArtifactsReadOptions {
            kind: Some("html".to_string()),
            pane_id: Some("w1:p1".to_string()),
            agent_session: Some("sess-1".to_string()),
            created_by: Some("agent".to_string()),
            limit: Some(50.0),
        });
        assert_eq!(
            args,
            vec!["--kind", "html", "--pane", "w1:p1", "--agent", "sess-1", "--created-by", "agent", "--limit", "50"]
        );
        // Empty strings and bad limits drop out.
        let args = artifacts_read_args(&ArtifactsReadOptions {
            kind: Some(String::new()),
            limit: Some(0.0),
            ..Default::default()
        });
        assert!(args.is_empty());
        let args = artifacts_read_args(&ArtifactsReadOptions {
            limit: Some(1.5),
            ..Default::default()
        });
        assert!(args.is_empty());
    }

    #[test]
    fn search_args_query_first_then_filters_then_bounds() {
        let args = artifacts_search_args(
            "  report  ",
            &ArtifactsReadOptions {
                kind: Some("html".to_string()),
                ..Default::default()
            },
            Some("2026-01-01T00:00:00.000Z"),
            Some("2026-02-01T00:00:00.000Z"),
        );
        assert_eq!(
            args,
            vec![
                "report", "--kind", "html", "--since", "2026-01-01T00:00:00.000Z",
                "--until", "2026-02-01T00:00:00.000Z"
            ]
        );
        assert_eq!(artifacts_search_args("q", &Default::default(), None, None), vec!["q"]);
    }

    #[test]
    fn verify_args_optional_positional() {
        assert!(artifacts_verify_args(None).is_empty());
        assert!(artifacts_verify_args(Some("")).is_empty());
        assert_eq!(artifacts_verify_args(Some("art-1")), vec!["art-1"]);
    }

    #[test]
    fn register_args_path_only_and_optional_fields() {
        // Empty path → empty args (the TS client-side usage guard).
        assert!(artifacts_register_args(&ArtifactsRegisterOptions::default()).is_empty());
        let args = artifacts_register_args(&ArtifactsRegisterOptions {
            path: "  /tmp/report.html  ".to_string(),
            kind: Some("html".to_string()),
            storage: Some("path_ref".to_string()),
            title: Some(" Q3 report ".to_string()),
            pane_id: Some(" w1:p1 ".to_string()),
            created_by: Some("agent".to_string()),
            refs: vec!["handoff:record/h-1".to_string(), "  ".to_string(), "conversations:event/e-1".to_string()],
        });
        assert_eq!(
            args,
            vec![
                "--path", "/tmp/report.html", "--kind", "html", "--storage", "path_ref",
                "--title", "Q3 report", "--pane", "w1:p1", "--created-by", "agent",
                "--ref", "handoff:record/h-1", "--ref", "conversations:event/e-1"
            ]
        );
    }

    #[test]
    fn delete_args_force_opt_in() {
        assert_eq!(artifacts_delete_args("art-1", false), vec!["art-1"]);
        assert_eq!(artifacts_delete_args("art-1", true), vec!["art-1", "--force"]);
    }

    #[test]
    fn deliver_args_exactly_one_target() {
        let args = artifacts_deliver_args(&ArtifactsDeliverOptions {
            artifact_id: "art-1".to_string(),
            target_kind: ArtifactsDeliverTargetKind::Agent,
            pane_id: " w1:p1 ".to_string(),
            note: Some(" see attached ".to_string()),
        });
        assert_eq!(args, vec!["art-1", "--agent", "w1:p1", "--note", "see attached"]);
        let args = artifacts_deliver_args(&ArtifactsDeliverOptions {
            artifact_id: "art-1".to_string(),
            target_kind: ArtifactsDeliverTargetKind::Pane,
            pane_id: "w1:p1".to_string(),
            note: None,
        });
        assert_eq!(args, vec!["art-1", "--pane", "w1:p1"]);
        // Blank note drops the flag.
        let args = artifacts_deliver_args(&ArtifactsDeliverOptions {
            artifact_id: "art-1".to_string(),
            target_kind: ArtifactsDeliverTargetKind::Pane,
            pane_id: "w1:p1".to_string(),
            note: Some("   ".to_string()),
        });
        assert_eq!(args, vec!["art-1", "--pane", "w1:p1"]);
    }

    #[test]
    fn gc_args() {
        assert_eq!(
            artifacts_gc_args(&ArtifactsGcOptions {
                older_than: "2026-01-01T00:00:00.000Z".to_string(),
                dry_run: true,
            }),
            vec!["--older-than", "2026-01-01T00:00:00.000Z", "--dry-run"]
        );
        assert_eq!(
            artifacts_gc_args(&ArtifactsGcOptions {
                older_than: "2026-01-01T00:00:00.000Z".to_string(),
                dry_run: false,
            }),
            vec!["--older-than", "2026-01-01T00:00:00.000Z"]
        );
    }

    /* --------------------------- error paths ------------------------ */

    #[test]
    fn classify_boundary_plus_session_unreachable() {
        assert_eq!(
            classify_artifacts_error("plugin_not_installed", "no plugin").reason,
            ArtifactsUnavailableReason::NotInstalled
        );
        assert_eq!(
            classify_artifacts_error("session_unreachable", "herdr session gone").reason,
            ArtifactsUnavailableReason::Unreachable
        );
        assert_eq!(
            classify_artifacts_error("plugin_timeout", "timed out").reason,
            ArtifactsUnavailableReason::Unreachable
        );
        let domain = classify_artifacts_error("state_corrupt", "index unreadable");
        assert_eq!(domain.reason, ArtifactsUnavailableReason::Error);
        assert_eq!(domain.detail, "index unreadable");
    }

    #[test]
    fn error_text_hint_verbatim() {
        let classified = classify_artifacts_error("artifact_not_found", "art-9 absent");
        assert_eq!(error_text(&classified, None), "error — art-9 absent");
        assert_eq!(
            error_text(&classified, Some("run verify first")),
            "error — art-9 absent (run verify first)"
        );
        assert_eq!(error_hint(Some(&json!({"hint": "retry later"}))), Some("retry later".to_string()));
        assert_eq!(error_hint(Some(&json!({"other": 1}))), None);
        assert_eq!(error_hint(None), None);
    }

    #[test]
    fn capability_ok_requires_read_commands() {
        let doc = capability_doc();
        let (contract, version) = capability_ok(&doc).unwrap();
        assert_eq!(contract, CONTRACT);
        assert_eq!(version, "0.2.0");
        // Missing a required command → incompatible.
        let mut bad = capability_doc();
        bad["commands"] = json!(["export", "search"]);
        assert!(capability_ok(&bad).is_none());
        // Foreign contract → incompatible.
        let mut foreign = capability_doc();
        foreign["contract"] = json!("herdr-plugins.other/v1");
        assert!(capability_ok(&foreign).is_none());
    }

    /* ------------------------- capability gating -------------------- */

    #[test]
    fn supports_and_mutation_gating() {
        let cap = artifacts_capability_from_doc(&capability_doc()).unwrap();
        // Probing → None; failed → Some(false); resolved → verdict.
        assert_eq!(supports(None, "export"), None);
        assert_eq!(supports(Some(None), "export"), Some(false));
        assert_eq!(supports(Some(Some(&cap)), "export"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "nope"), Some(false));
        // Mutations: allowlist ∩ mutation_commands ∩ commands.
        assert_eq!(supports_mutation(Some(Some(&cap)), "register"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&cap)), "export"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&cap)), "create"), Some(false));
        // A capability missing mutation_commands fails closed.
        let mut partial = capability_doc();
        partial.as_object_mut().unwrap().remove("mutation_commands");
        let cap2 = artifacts_capability_from_doc(&partial).unwrap();
        assert_eq!(supports_mutation(Some(Some(&cap2)), "register"), Some(false));
        assert_eq!(supports(Some(Some(&cap2)), "export"), Some(true));
    }

    /* -------------------------------- store ------------------------- */

    #[test]
    fn store_refresh_lifecycle() {
        let mut store = ArtifactsStore::new();
        assert!(store.begin_refresh("local", 1000));
        assert!(!store.begin_refresh("local", 1001), "inflight dedup");
        assert!(!store.refresh_due("local", 2000));
        store.apply_ready_kept("local", CONTRACT.to_string(), "0.2.0".to_string());
        store.apply_export(
            "local",
            artifacts_export_from_doc(&export_doc()).unwrap(),
        );
        store.end_refresh("local");
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            Some(ArtifactsMachineStatus::Ready { .. })
        ));
        assert_eq!(state.report.as_ref().unwrap().artifacts.len(), 1);
        assert!(store.refresh_due("local", 1000 + SNAPSHOT_REFRESH_MIN_MS));
        assert!(!store.refresh_due("local", 1000 + SNAPSHOT_REFRESH_MIN_MS - 1));
    }

    #[test]
    fn store_export_error_keeps_ready_and_report() {
        let mut store = ArtifactsStore::new();
        store.begin_refresh("local", 0);
        store.apply_ready_kept("local", CONTRACT.to_string(), "0.2.0".to_string());
        store.apply_export("local", artifacts_export_from_doc(&export_doc()).unwrap());
        // Second refresh: export fails → ready kept, last-good report
        // retained, report_error set.
        store.begin_refresh("local", SNAPSHOT_REFRESH_MIN_MS + 1);
        store.apply_ready_kept("local", CONTRACT.to_string(), "0.2.0".to_string());
        store.apply_export_error(
            "local",
            CONTRACT.to_string(),
            "0.2.0".to_string(),
            "error — payload unreadable".to_string(),
        );
        store.end_refresh("local");
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            Some(ArtifactsMachineStatus::Ready { .. })
        ));
        assert_eq!(state.report.as_ref().unwrap().artifacts.len(), 1);
        assert_eq!(state.report_error.as_deref(), Some("error — payload unreadable"));
    }

    #[test]
    fn store_refresh_failed_keeps_last_good_report() {
        let mut store = ArtifactsStore::new();
        store.begin_refresh("local", 0);
        store.apply_ready_kept("local", CONTRACT.to_string(), "0.2.0".to_string());
        store.apply_export("local", artifacts_export_from_doc(&export_doc()).unwrap());
        store.end_refresh("local");
        // plugin_list itself fails on the next refresh → unavailable
        // but the last-good report survives (the TS outer catch).
        store.begin_refresh("local", SNAPSHOT_REFRESH_MIN_MS + 1);
        store.apply_refresh_failed(
            "local",
            ArtifactsUnavailableReason::Unreachable,
            "host gone".to_string(),
        );
        store.end_refresh("local");
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            Some(ArtifactsMachineStatus::Unavailable {
                reason: ArtifactsUnavailableReason::Unreachable,
                ..
            })
        ));
        assert_eq!(state.report.as_ref().unwrap().artifacts.len(), 1);
    }

    #[test]
    fn store_capability_ttls() {
        let mut store = ArtifactsStore::new();
        let cap = artifacts_capability_from_doc(&capability_doc()).unwrap();
        store.cache_capability("local", Some(cap.clone()), 10_000);
        assert!(store.cached_capability("local", 10_000 + CAPABILITY_TTL_MS - 1).is_some());
        assert!(store.cached_capability("local", 10_000 + CAPABILITY_TTL_MS).is_none());
        // Failure entries use the shorter TTL.
        store.cache_capability("local", None, 20_000);
        assert_eq!(
            store.cached_capability("local", 20_000 + CAPABILITY_ERROR_TTL_MS - 1),
            Some(None)
        );
        assert!(store.cached_capability("local", 20_000 + CAPABILITY_ERROR_TTL_MS).is_none());
        // Inflight dedup.
        assert!(store.begin_capability_probe("local"));
        assert!(!store.begin_capability_probe("local"));
        store.end_capability_probe("local");
        assert!(store.begin_capability_probe("local"));
        // Prune drops everything for removed machines.
        let keep: HashSet<String> = ["other".to_string()].into_iter().collect();
        store.prune(&keep);
        assert!(store.state("local").is_none());
        assert!(store.cached_capability("local", 0).is_none());
    }

    /* --------------------------- dialog state ----------------------- */

    fn dialog() -> ArtifactsDialog {
        ArtifactsDialog::new("local")
    }

    #[test]
    fn dialog_registry_due_first_immediate_then_debounced() {
        let mut d = dialog();
        // First issue is immediate (the TS mount effect).
        let key = d.registry_due(1000).unwrap();
        d.note_registry_issued(key.clone());
        assert!(d.registry_due(1001).is_none());
        // Filter edit arms the 400 ms debounce.
        d.filters.kind = "html".to_string();
        d.note_filters_changed(2000);
        assert!(d.registry_due(2000).is_none(), "debounce not elapsed");
        assert!(d.registry_due(2399).is_none(), "boundary still inside");
        let key2 = d.registry_due(2400).expect("due after debounce");
        assert_ne!(key2, key);
        d.note_registry_issued(key2);
        assert!(d.registry_due(2402).is_none());
    }

    #[test]
    fn dialog_registry_nonce_bypasses_debounce() {
        let mut d = dialog();
        let key = d.registry_due(0).unwrap();
        d.note_registry_issued(key);
        d.filters.pane_id = "w1:p1".to_string();
        d.note_filters_changed(100);
        // Mutation nonce bump refetches immediately despite debounce.
        d.note_mutated();
        assert!(d.registry_due(150).is_some());
    }

    #[test]
    fn dialog_registry_stale_response_dropped() {
        let mut d = dialog();
        let key = d.registry_due(0).unwrap();
        d.note_registry_issued(key.clone());
        // A newer fetch issued before the old one resolved.
        d.note_mutated();
        let key2 = d.registry_due(1).unwrap();
        d.note_registry_issued(key2.clone());
        d.apply_registry_report(&key, artifacts_export_from_doc(&export_doc()).unwrap());
        assert!(d.registry.report.is_none(), "stale report applied");
        d.apply_registry_error(&key, "boom".to_string());
        assert!(d.registry.error.is_none());
        d.apply_registry_report(&key2, artifacts_export_from_doc(&export_doc()).unwrap());
        assert_eq!(d.registry.report.as_ref().unwrap().artifacts.len(), 1);
    }

    #[test]
    fn dialog_filters_active_and_options() {
        let mut d = dialog();
        assert!(!filters_active(&d.filters));
        d.filters.pane_id = "  w1:p1  ".to_string();
        assert!(filters_active(&d.filters));
        let opts = d.read_options();
        assert_eq!(opts.pane_id.as_deref(), Some("w1:p1"));
        assert_eq!(opts.kind, None);
        // Search bounds only emit when ISO-shaped; the zoned value
        // stays verbatim so the assertion is host-zone independent.
        d.since = "2026-01-01T00:00:00Z".to_string();
        d.until = "garbage".to_string();
        let args = artifacts_search_args(
            &d.query,
            &d.read_options(),
            iso_instant(&d.since).as_deref(),
            iso_instant(&d.until).as_deref(),
        );
        assert_eq!(
            args,
            vec!["", "--pane", "w1:p1", "--since", "2026-01-01T00:00:00Z"]
        );
    }

    #[test]
    fn dialog_search_submit_guards() {
        let mut d = dialog();
        assert!(!d.search_can_submit(), "empty query cannot submit");
        d.query = "   ".to_string();
        assert!(!d.search_can_submit());
        d.query = "report".to_string();
        assert!(d.search_can_submit());
        d.begin_search();
        assert!(d.search.loading);
        assert!(!d.search_can_submit(), "in-flight cannot resubmit");
        d.apply_search_report(artifacts_search_from_doc(&export_doc()).unwrap());
        assert!(!d.search.loading);
        assert_eq!(d.searched.as_deref(), Some("report"));
        assert_eq!(d.search.report.as_ref().unwrap().artifacts.len(), 1);
    }

    #[test]
    fn dialog_verify_submit() {
        let mut d = dialog();
        assert!(d.verify_can_submit());
        d.begin_verify();
        assert!(d.verify.loading);
        assert!(!d.verify_can_submit());
        d.apply_verify_report(artifacts_verify_from_doc(&verify_doc()).unwrap());
        assert!(!d.verify.loading);
        assert_eq!(d.verify.report.as_ref().unwrap().results.len(), 1);
    }

    #[test]
    fn dialog_row_mutation_deliver_and_delete() {
        let rec = artifact_record_from_doc(&record_doc()).unwrap();
        let mut m = ArtifactRowMutation::new(ArtifactRowAction::Deliver, &rec);
        assert_eq!(m.pane_id, "w1:p1", "pane seeds from owner");
        assert!(m.form_valid());
        m.note = "check this".to_string();
        assert_eq!(
            m.args(),
            vec!["art-1", "--agent", "w1:p1", "--note", "check this"]
        );
        // Empty pane invalidates deliver.
        m.pane_id = "  ".to_string();
        assert!(!m.form_valid());
        // Delete: referenced record → force required for --force.
        let mut del = ArtifactRowMutation::new(ArtifactRowAction::Delete, &rec);
        assert!(del.referenced());
        assert_eq!(del.args(), vec!["art-1"]);
        del.force = true;
        assert_eq!(del.args(), vec!["art-1", "--force"]);
        // Unreferenced record → no force warning path.
        let mut plain = rec.clone();
        plain.refs.clear();
        let del2 = ArtifactRowMutation::new(ArtifactRowAction::Delete, &plain);
        assert!(!del2.referenced());
    }

    #[test]
    fn dialog_register_and_gc_forms() {
        let mut reg = ArtifactsRegisterForm::default();
        assert!(!reg.form_valid());
        assert!(reg.args().is_empty());
        reg.path = " /tmp/a.html ".to_string();
        reg.kind = "html".to_string();
        reg.refs = "handoff:record/h-1\n\n conversations:event/e-1 \n".to_string();
        assert!(reg.form_valid());
        assert_eq!(
            reg.args(),
            vec!["--path", "/tmp/a.html", "--kind", "html", "--ref", "handoff:record/h-1", "--ref", "conversations:event/e-1"]
        );
        // GC: dry-run default, ISO-shaped older_than required.
        let mut gc = ArtifactsGcForm::default();
        assert!(gc.dry_run);
        assert!(!gc.form_valid());
        gc.older_than = "2026-01-01T00:00:00Z".to_string();
        assert!(gc.form_valid());
        assert_eq!(
            gc.args(),
            vec!["--older-than", "2026-01-01T00:00:00Z", "--dry-run"]
        );
        gc.dry_run = false;
        gc.older_than = "junk".to_string();
        assert!(!gc.form_valid());
    }

    #[test]
    fn presentation_helpers() {
        let rec = artifact_record_from_doc(&record_doc()).unwrap();
        assert_eq!(artifact_filename(&rec), "art-1.html");
        assert_eq!(format_bytes(Some(512.0)), "512 B");
        assert_eq!(format_bytes(Some(2048.0)), "2.00 KiB");
        assert_eq!(format_bytes(Some(15.0 * 1024.0 * 1024.0)), "15.0 MiB");
        assert_eq!(format_bytes(None), "—");
        assert_eq!(verify_status_variant("ok"), "success");
        assert_eq!(verify_status_variant("corrupt"), "error");
        assert_eq!(verify_status_variant("missing"), "warning");
        assert_eq!(verify_status_variant("weird"), "neutral");
        assert_eq!(gc_action_variant("deleted"), "warning");
        assert_eq!(gc_action_variant("skipped"), "neutral");
        // Flag-named warnings are filtered out of extra_warnings.
        assert_eq!(extra_warnings(&rec), vec!["custom_warn"]);
        assert_eq!(owner_bits(&rec), "pane w1:p1 · agent sess-1 · by agent");
        assert_eq!(host_session_text(&rec).as_deref(), Some("macbook / default"));
        let lines = artifact_identity_lines(&rec);
        assert!(lines[0].contains("art-1 (html)"));
        assert!(lines.iter().any(|l| l == "storage state_copy"));
        assert!(lines.iter().any(|l| l == "path /state/artifacts/art-1.html"));
        assert!(lines.iter().any(|l| l == "refs handoff:record/h-1"));
        assert!(lines.iter().any(|l| l == "owner_stale — owner pane not in live snapshot"));
    }
}
