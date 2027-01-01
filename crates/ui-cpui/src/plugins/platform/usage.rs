//! Usage plugin surface state (issue #716) — the Rust port of
//! `src/shell/plugins/platform/usage.ts`, the ADR-0011 consumer of the
//! `rebuildup.usage` plugin (`herdr-plugins.usage/v1` pinned at
//! rebuildup/hoxay-plugins@d23205af).
//!
//! Semantics ported one-to-one:
//!
//! - Defensive document projections: a foreign `contract`, a missing
//!   `providers`/`hubs`/`totals`/`coverage`/`comparisons` array, or a
//!   malformed entry rejects (or is skipped) rather than rendering
//!   fabricated data. Nullable token/cost fields stay `None`, never
//!   zero-fabricated; the cache-token accounting tri-state
//!   (`reported`|`unsupported`|`unknown`) passes through verbatim.
//! - argv builders reproduce the pinned `cli.ts parseArgs` shapes;
//!   `--from`/`--to` are ISO-8601 instants — zone-less local input is
//!   normalized to a UTC `...Z` instant client-side (the Electron
//!   `new Date(v).toISOString()` path) before it reaches argv.
//! - Capability gating: `supports` checks the flat `commands` list;
//!   `supports_mutation` is fail-closed — usage-v1 is read-only
//!   (`mutation_commands: []`, empty local allowlist) so it can never
//!   return true until a future contract revision extends the
//!   allowlist deliberately.
//! - Error classification maps bridge `plugin_*` codes through the
//!   shared boundary table (`git::plugin_boundary_reason`) plus
//!   `conversations_unavailable` → unreachable; everything else stays
//!   a plugin-side `error` with the plugin's own wording. The
//!   plugin's structured `error.hint` rides `ApiError.fields`
//!   verbatim.
//!
//! CPUI leg of issue #939 — mirrors `crates/herdr-ui/src/plugins/platform/usage.rs`.
//! Like the herdr-ui module this is pure state:
//! pure state: document parsing, argv construction, gating verdicts
//! and the per-machine status machine. Frame issuance and
//! `rpc_result` correlation live in the view layer (the dialog
//! suite), which is also where the TS store's snapshot-push refresh
//! triggers land.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

pub const USAGE_PLUGIN_ID: &str = "rebuildup.usage";
pub const USAGE_CONTRACT_PREFIX: &str = "herdr-plugins.usage/";
/// Read commands the surface requires before it may render.
pub const REQUIRED_COMMANDS: [&str; 4] = ["usage", "quota", "cost", "divergence"];
/// Mutation commands the surface may invoke — usage-v1 is read-only,
/// so the allowlist is intentionally empty and
/// [`supports_mutation`] can never return true.
pub const USAGE_MUTATION_COMMANDS: [&str; 0] = [];
/// Bridge timeout for the index-aggregating reads (`usage`/`cost`/
/// `divergence`) — each rescans the conversations index plugin-side
/// and can exceed the 15 s bridge default (issue #417); 60 s stays
/// well under the 120 s bridge maximum.
pub const USAGE_AGGREGATION_TIMEOUT_MS: u64 = 60_000;

/* ------------------------------ model --------------------------------- */

/// `UsageSourceInfo` — per-source row of the capability `sources`
/// matrix (additive).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageSourceInfo {
    pub id: String,
    pub kind: Option<String>,
    /// `available` | `unavailable` upstream; open string.
    pub status: String,
    pub detail: Option<String>,
}

/// `UsageCapability` — per-host capability probe document.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageCapability {
    pub contract: String,
    pub version: String,
    pub read_only: bool,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub sources: Vec<UsageSourceInfo>,
}

/* ---- quota ---- */

/// `UsageCacheInfo` — plugin-side cache metadata.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageCacheInfo {
    pub hit: Option<bool>,
    pub age_seconds: Option<f64>,
    pub ttl_seconds: Option<f64>,
}

/// `UsageQuotaWindow` — one subscription window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageQuotaWindow {
    pub id: Option<String>,
    pub label: Option<String>,
    /// `session` | `weekly` | `monthly` | `other` upstream; open.
    pub kind: Option<String>,
    pub used_percent: Option<f64>,
    pub resets_at: Option<String>,
    pub window_duration_mins: Option<f64>,
}

/// `UsageQuotaAccount` — one quota-carrying account inside a hub.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageQuotaAccount {
    pub account: Option<String>,
    pub provider: Option<String>,
    /// Provider status taxonomy plus per-account outcomes; open.
    pub status: String,
    pub detail: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<UsageQuotaWindow>,
    pub checked_at: Option<String>,
    pub reset_credits_available: Option<f64>,
}

/// `UsageQuotaHub` — one CLIProxyAPI-equivalent hub report.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageQuotaHub {
    pub id: Option<String>,
    pub kind: Option<String>,
    pub endpoint: Option<String>,
    pub status: String,
    pub detail: Option<String>,
    pub checked_at: Option<String>,
    pub fetched_at: Option<String>,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub cache: Option<UsageCacheInfo>,
    pub accounts: Vec<UsageQuotaAccount>,
}

/// `UsageQuotaProvider` — one provider quota entry.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageQuotaProvider {
    pub provider: String,
    /// `ok|unsupported|no_credential|credential_expired|request_failed`.
    pub status: String,
    pub detail: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<UsageQuotaWindow>,
    pub checked_at: Option<String>,
    pub fetched_at: Option<String>,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub reset_credits_available: Option<f64>,
    pub cache: Option<UsageCacheInfo>,
}

/// `UsageQuotaReport` — the `quota` response document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageQuotaReport {
    pub cache_ttl_seconds: Option<f64>,
    pub providers: Vec<UsageQuotaProvider>,
    pub hubs: Vec<UsageQuotaHub>,
    pub generated_at: Option<String>,
}

/* ---- usage / cost aggregation ---- */

/// `UsageWindow`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageWindow {
    pub from: Option<String>,
    pub to: Option<String>,
}

/// `UsageFilters` (report echo, distinct from the argv options).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageReportFilters {
    pub pane_id: Option<String>,
    pub session_id: Option<String>,
    pub provider: Option<String>,
}

/// `UsageTotals` — token sums; nullable fields stay null.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageTotals {
    pub events: f64,
    pub sessions_with_usage: f64,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_input_tokens: f64,
    pub cache_creation_input_tokens: f64,
    /// Nullable upstream — absent means "no event reported".
    pub thinking_tokens: Option<f64>,
    pub thinking_token_events: f64,
    pub total_tokens: f64,
    pub provider_reported_cost_usd: Option<f64>,
    pub provider_reported_cost_events: f64,
    pub excluded_untimestamped_events: f64,
    pub duplicate_events_skipped: f64,
    pub events_without_event_id: f64,
}

/// `UsageBreakdownEntry` — one breakdown row; `key` is null for
/// unreported dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageBreakdownEntry {
    pub key: Option<String>,
    pub events: f64,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_input_tokens: f64,
    pub cache_creation_input_tokens: f64,
    pub thinking_tokens: Option<f64>,
    pub total_tokens: f64,
    pub provider_reported_cost_usd: Option<f64>,
}

/// `UsageBreakdowns`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageBreakdowns {
    pub by_provider: Vec<UsageBreakdownEntry>,
    pub by_model: Vec<UsageBreakdownEntry>,
    pub by_host: Vec<UsageBreakdownEntry>,
    pub by_project: Vec<UsageBreakdownEntry>,
    pub by_session: Vec<UsageBreakdownEntry>,
    pub by_pane: Vec<UsageBreakdownEntry>,
}

/// Breakdown dimension ids (`USAGE_BREAKDOWN_DIMENSIONS` order).
pub const USAGE_BREAKDOWN_DIMENSIONS: [&str; 6] = [
    "by_provider",
    "by_model",
    "by_host",
    "by_project",
    "by_session",
    "by_pane",
];

/// `UsageCacheTokenProvider` — per-provider cache-token tri-state.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageCacheTokenProvider {
    pub provider: String,
    /// `reported` | `unsupported` | `unknown` verbatim.
    pub status: String,
    pub events: f64,
    pub cache_read_input_tokens: f64,
    pub cache_creation_input_tokens: f64,
    pub detail: Option<String>,
}

/// `UsageCoverageProvider`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageCoverageProvider {
    pub provider: String,
    pub provider_status: Option<String>,
    pub sessions: f64,
    pub sessions_ok: f64,
    pub sessions_with_issues: f64,
    pub usage_events: f64,
}

/// `UsageCoverage` — registry truth separate from measured totals.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageCoverage {
    pub sessions_total: f64,
    pub sessions_ok: f64,
    pub sessions_with_issues: f64,
    pub sessions_stale: f64,
    pub sessions_events_missing: f64,
    pub providers: Vec<UsageCoverageProvider>,
}

/// `UsageSource`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageSource {
    pub plugin: Option<String>,
    pub contract: Option<String>,
    pub plugin_root: Option<String>,
    pub resolved_via: Option<String>,
    pub pages: Option<f64>,
    pub complete: Option<bool>,
}

/// Shared shape of `usage` and `cost` responses.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageReport {
    pub window: UsageWindow,
    pub filters: UsageReportFilters,
    pub totals: UsageTotals,
    pub cache_tokens: Vec<UsageCacheTokenProvider>,
    pub breakdowns: UsageBreakdowns,
    pub coverage: UsageCoverage,
    pub source: Option<UsageSource>,
    pub warnings: Vec<String>,
    /// Plugin-provided hint (e.g. suggests `rebuildup.conversations index`).
    pub hint: Option<String>,
    pub generated_at: Option<String>,
}

/// `UsageUnpricedModel`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageUnpricedModel {
    pub key: Option<String>,
    pub events: f64,
    pub total_tokens: f64,
}

/// `UsagePricingInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsagePricingInfo {
    pub status: String,
    pub source: Option<String>,
    pub fetched_at: Option<String>,
    pub cache: Option<UsageCacheInfo>,
    pub known_models: Option<f64>,
    pub user_overrides: Option<f64>,
    pub detail: Option<String>,
}

/// `UsageCostModelRow` — breakdown fields plus the estimate columns.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageCostModelRow {
    pub entry: UsageBreakdownEntry,
    pub estimated_cost_usd: Option<f64>,
    /// `model_priced` | `unpriced` upstream; open string.
    pub cost_source: Option<String>,
}

/// `UsageCostBlock` — always an estimate, never a bill.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageCostBlock {
    pub estimate: bool,
    pub disclaimer: Option<String>,
    pub estimated_cost_usd: Option<f64>,
    pub estimate_complete: bool,
    pub priced_models: f64,
    pub unpriced_models: Vec<UsageUnpricedModel>,
    pub provider_reported_cost_usd: Option<f64>,
    pub pricing: Option<UsagePricingInfo>,
    pub by_model: Vec<UsageCostModelRow>,
}

/// `UsageCostReport` — the `cost` document.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageCostReport {
    pub report: UsageReport,
    pub cost: Option<UsageCostBlock>,
}

/* ---- divergence ---- */

/// `UsageDivergenceQuota`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageDivergenceQuota {
    pub status: String,
    pub detail: Option<String>,
    pub plan: Option<String>,
    pub checked_at: Option<String>,
    pub stale: bool,
    pub windows: Vec<UsageQuotaWindow>,
}

/// `UsageDivergenceMeasured`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageDivergenceMeasured {
    pub events: f64,
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub cache_read_input_tokens: f64,
    pub cache_creation_input_tokens: f64,
    pub total_tokens: f64,
}

/// `UsageDivergenceComparison`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageDivergenceComparison {
    pub provider: String,
    /// `different_units` | `no_measured_usage` | `quota_unavailable` | `no_data`.
    pub verdict: String,
    pub detail: Option<String>,
    pub quota: Option<UsageDivergenceQuota>,
    pub measured: Option<UsageDivergenceMeasured>,
    pub window_alignment: Option<String>,
}

/// `UsageDivergenceReport` — the `divergence` document.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageDivergenceReport {
    pub window: UsageWindow,
    pub filters: UsageReportFilters,
    pub comparisons: Vec<UsageDivergenceComparison>,
    pub hubs: Vec<UsageQuotaHub>,
    pub notes: Vec<String>,
    pub source: Option<UsageSource>,
    pub hint: Option<String>,
    pub generated_at: Option<String>,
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

fn str_set(v: Option<&Value>) -> HashSet<String> {
    str_vec(v).into_iter().collect()
}

/// Contract guard shared by every document parser: absent contract or
/// the `herdr-plugins.usage/` prefix only — a foreign contract rejects
/// the whole document. TS `contract === undefined` maps to a missing
/// key; an explicit `null` (or non-string) rejects.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None => true,
        Some(Value::String(c)) => c.starts_with(USAGE_CONTRACT_PREFIX),
        _ => false,
    }
}

fn cache_info_from_doc(raw: Option<&Value>) -> Option<UsageCacheInfo> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(UsageCacheInfo {
        hit: boolean(raw.get("hit")),
        age_seconds: num(raw.get("age_seconds")),
        ttl_seconds: num(raw.get("ttl_seconds")),
    })
}

fn quota_window_from_doc(raw: &Value) -> Option<UsageQuotaWindow> {
    if !is_record(raw) {
        return None;
    }
    Some(UsageQuotaWindow {
        id: s(raw.get("id")),
        label: s(raw.get("label")),
        kind: s(raw.get("kind")),
        used_percent: num(raw.get("used_percent")),
        resets_at: s(raw.get("resets_at")),
        window_duration_mins: num(raw.get("window_duration_mins")),
    })
}

fn quota_windows_from_doc(raw: Option<&Value>) -> Vec<UsageQuotaWindow> {
    raw.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(quota_window_from_doc).collect())
        .unwrap_or_default()
}

fn quota_account_from_doc(raw: &Value) -> Option<UsageQuotaAccount> {
    if !is_record(raw) {
        return None;
    }
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    Some(UsageQuotaAccount {
        account: s(raw.get("account")),
        provider: s(raw.get("provider")),
        status,
        detail: s(raw.get("detail")),
        plan: s(raw.get("plan")),
        windows: quota_windows_from_doc(raw.get("windows")),
        checked_at: s(raw.get("checked_at")),
        reset_credits_available: num(raw.get("reset_credits_available")),
    })
}

fn quota_hub_from_doc(raw: &Value) -> Option<UsageQuotaHub> {
    if !is_record(raw) {
        return None;
    }
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    let accounts = raw
        .get("accounts")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(quota_account_from_doc).collect())
        .unwrap_or_default();
    Some(UsageQuotaHub {
        id: s(raw.get("id")),
        kind: s(raw.get("kind")),
        endpoint: s(raw.get("endpoint")),
        status,
        detail: s(raw.get("detail")),
        checked_at: s(raw.get("checked_at")),
        fetched_at: s(raw.get("fetched_at")),
        stale: bool_true(raw.get("stale")),
        stale_reason: s(raw.get("stale_reason")),
        cache: cache_info_from_doc(raw.get("cache")),
        accounts,
    })
}

fn quota_provider_from_doc(raw: &Value) -> Option<UsageQuotaProvider> {
    if !is_record(raw) {
        return None;
    }
    let provider = s(raw.get("provider")).filter(|p| !p.is_empty())?;
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    Some(UsageQuotaProvider {
        provider,
        status,
        detail: s(raw.get("detail")),
        plan: s(raw.get("plan")),
        windows: quota_windows_from_doc(raw.get("windows")),
        checked_at: s(raw.get("checked_at")),
        fetched_at: s(raw.get("fetched_at")),
        stale: bool_true(raw.get("stale")),
        stale_reason: s(raw.get("stale_reason")),
        reset_credits_available: num(raw.get("reset_credits_available")),
        cache: cache_info_from_doc(raw.get("cache")),
    })
}

/// `usageQuotaFromDoc` — `None` on a foreign contract or missing
/// `providers`/`hubs` arrays.
pub fn quota_from_doc(doc: &Value) -> Option<UsageQuotaReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let providers_raw = doc.get("providers")?.as_array()?;
    let hubs_raw = doc.get("hubs")?.as_array()?;
    let providers = providers_raw
        .iter()
        .filter_map(quota_provider_from_doc)
        .collect();
    let hubs = hubs_raw.iter().filter_map(quota_hub_from_doc).collect();
    let cache_ttl_seconds = doc
        .get("cache")
        .filter(|c| is_record(c))
        .and_then(|c| num(c.get("ttl_seconds")));
    Some(UsageQuotaReport {
        cache_ttl_seconds,
        providers,
        hubs,
        generated_at: s(doc.get("generated_at")),
    })
}

fn window_from_doc(raw: Option<&Value>) -> UsageWindow {
    let record = raw.filter(|v| is_record(v));
    UsageWindow {
        from: record.and_then(|r| s(r.get("from"))),
        to: record.and_then(|r| s(r.get("to"))),
    }
}

fn report_filters_from_doc(raw: Option<&Value>) -> UsageReportFilters {
    let record = raw.filter(|v| is_record(v));
    UsageReportFilters {
        pane_id: record.and_then(|r| s(r.get("pane_id"))),
        session_id: record.and_then(|r| s(r.get("session_id"))),
        provider: record.and_then(|r| s(r.get("provider"))),
    }
}

fn totals_from_doc(raw: Option<&Value>) -> Option<UsageTotals> {
    let raw = raw.filter(|v| is_record(v))?;
    let events = num(raw.get("events"))?;
    let total_tokens = num(raw.get("total_tokens"))?;
    Some(UsageTotals {
        events,
        sessions_with_usage: num_or(raw.get("sessions_with_usage"), 0.0),
        input_tokens: num_or(raw.get("input_tokens"), 0.0),
        output_tokens: num_or(raw.get("output_tokens"), 0.0),
        cache_read_input_tokens: num_or(raw.get("cache_read_input_tokens"), 0.0),
        cache_creation_input_tokens: num_or(raw.get("cache_creation_input_tokens"), 0.0),
        thinking_tokens: num(raw.get("thinking_tokens")),
        thinking_token_events: num_or(raw.get("thinking_token_events"), 0.0),
        total_tokens,
        provider_reported_cost_usd: num(raw.get("provider_reported_cost_usd")),
        provider_reported_cost_events: num_or(raw.get("provider_reported_cost_events"), 0.0),
        excluded_untimestamped_events: num_or(raw.get("excluded_untimestamped_events"), 0.0),
        duplicate_events_skipped: num_or(raw.get("duplicate_events_skipped"), 0.0),
        events_without_event_id: num_or(raw.get("events_without_event_id"), 0.0),
    })
}

fn breakdown_entry_from_doc(raw: &Value) -> Option<UsageBreakdownEntry> {
    if !is_record(raw) {
        return None;
    }
    let events = num(raw.get("events"))?;
    let total_tokens = num(raw.get("total_tokens"))?;
    Some(UsageBreakdownEntry {
        key: s(raw.get("key")),
        events,
        input_tokens: num_or(raw.get("input_tokens"), 0.0),
        output_tokens: num_or(raw.get("output_tokens"), 0.0),
        cache_read_input_tokens: num_or(raw.get("cache_read_input_tokens"), 0.0),
        cache_creation_input_tokens: num_or(raw.get("cache_creation_input_tokens"), 0.0),
        thinking_tokens: num(raw.get("thinking_tokens")),
        total_tokens,
        provider_reported_cost_usd: num(raw.get("provider_reported_cost_usd")),
    })
}

fn breakdown_array_from_doc(raw: Option<&Value>) -> Vec<UsageBreakdownEntry> {
    raw.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(breakdown_entry_from_doc).collect())
        .unwrap_or_default()
}

fn breakdowns_from_doc(raw: Option<&Value>) -> UsageBreakdowns {
    let record = raw.filter(|v| is_record(v));
    let get = |k: &str| record.and_then(|r| r.get(k));
    UsageBreakdowns {
        by_provider: breakdown_array_from_doc(get("by_provider")),
        by_model: breakdown_array_from_doc(get("by_model")),
        by_host: breakdown_array_from_doc(get("by_host")),
        by_project: breakdown_array_from_doc(get("by_project")),
        by_session: breakdown_array_from_doc(get("by_session")),
        by_pane: breakdown_array_from_doc(get("by_pane")),
    }
}

fn cache_token_provider_from_doc(raw: &Value) -> Option<UsageCacheTokenProvider> {
    if !is_record(raw) {
        return None;
    }
    let provider = s(raw.get("provider")).filter(|p| !p.is_empty())?;
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    Some(UsageCacheTokenProvider {
        provider,
        status,
        events: num_or(raw.get("events"), 0.0),
        cache_read_input_tokens: num_or(raw.get("cache_read_input_tokens"), 0.0),
        cache_creation_input_tokens: num_or(raw.get("cache_creation_input_tokens"), 0.0),
        detail: s(raw.get("detail")),
    })
}

fn coverage_provider_from_doc(raw: &Value) -> Option<UsageCoverageProvider> {
    if !is_record(raw) {
        return None;
    }
    let provider = s(raw.get("provider")).filter(|p| !p.is_empty())?;
    Some(UsageCoverageProvider {
        provider,
        provider_status: s(raw.get("provider_status")),
        sessions: num_or(raw.get("sessions"), 0.0),
        sessions_ok: num_or(raw.get("sessions_ok"), 0.0),
        sessions_with_issues: num_or(raw.get("sessions_with_issues"), 0.0),
        usage_events: num_or(raw.get("usage_events"), 0.0),
    })
}

fn coverage_from_doc(raw: Option<&Value>) -> Option<UsageCoverage> {
    let raw = raw.filter(|v| is_record(v))?;
    let sessions_total = num(raw.get("sessions_total"))?;
    let providers = raw
        .get("providers")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(coverage_provider_from_doc).collect())
        .unwrap_or_default();
    Some(UsageCoverage {
        sessions_total,
        sessions_ok: num_or(raw.get("sessions_ok"), 0.0),
        sessions_with_issues: num_or(raw.get("sessions_with_issues"), 0.0),
        sessions_stale: num_or(raw.get("sessions_stale"), 0.0),
        sessions_events_missing: num_or(raw.get("sessions_events_missing"), 0.0),
        providers,
    })
}

fn source_from_doc(raw: Option<&Value>) -> Option<UsageSource> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(UsageSource {
        plugin: s(raw.get("plugin")),
        contract: s(raw.get("contract")),
        plugin_root: s(raw.get("plugin_root")),
        resolved_via: s(raw.get("resolved_via")),
        pages: num(raw.get("pages")),
        complete: boolean(raw.get("complete")),
    })
}

/// Shared `usage`/`cost` body; `None` on foreign contract or missing
/// totals/coverage.
fn usage_report_base_from_doc(doc: &Value) -> Option<UsageReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let totals = totals_from_doc(doc.get("totals"))?;
    let coverage = coverage_from_doc(doc.get("coverage"))?;
    let cache_tokens = doc
        .get("cache_tokens")
        .filter(|c| is_record(c))
        .and_then(|c| c.get("providers"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(cache_token_provider_from_doc).collect())
        .unwrap_or_default();
    Some(UsageReport {
        window: window_from_doc(doc.get("window")),
        filters: report_filters_from_doc(doc.get("filters")),
        totals,
        cache_tokens,
        breakdowns: breakdowns_from_doc(doc.get("breakdowns")),
        coverage,
        source: source_from_doc(doc.get("source")),
        warnings: str_vec(doc.get("warnings")),
        hint: s(doc.get("hint")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `usageReportFromDoc` — `None` on a foreign contract or malformed
/// payload.
pub fn usage_report_from_doc(doc: &Value) -> Option<UsageReport> {
    usage_report_base_from_doc(doc)
}

fn cost_model_row_from_doc(raw: &Value) -> Option<UsageCostModelRow> {
    let entry = breakdown_entry_from_doc(raw)?;
    Some(UsageCostModelRow {
        entry,
        estimated_cost_usd: num(raw.get("estimated_cost_usd")),
        cost_source: s(raw.get("cost_source")),
    })
}

fn pricing_from_doc(raw: Option<&Value>) -> Option<UsagePricingInfo> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(UsagePricingInfo {
        status: s(raw.get("status")).unwrap_or_else(|| "unknown".to_string()),
        source: s(raw.get("source")),
        fetched_at: s(raw.get("fetched_at")),
        cache: cache_info_from_doc(raw.get("cache")),
        known_models: num(raw.get("known_models")),
        user_overrides: num(raw.get("user_overrides")),
        detail: s(raw.get("detail")),
    })
}

fn cost_block_from_doc(raw: Option<&Value>) -> Option<UsageCostBlock> {
    let raw = raw.filter(|v| is_record(v))?;
    let unpriced_models = raw
        .get("unpriced_models")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|entry| {
                    if !is_record(entry) {
                        return None;
                    }
                    let events = num(entry.get("events"))?;
                    let total_tokens = num(entry.get("total_tokens"))?;
                    Some(UsageUnpricedModel {
                        key: s(entry.get("key")),
                        events,
                        total_tokens,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let by_model = raw
        .get("by_model")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(cost_model_row_from_doc).collect())
        .unwrap_or_default();
    Some(UsageCostBlock {
        estimate: bool_true(raw.get("estimate")),
        disclaimer: s(raw.get("disclaimer")),
        estimated_cost_usd: num(raw.get("estimated_cost_usd")),
        estimate_complete: bool_true(raw.get("estimate_complete")),
        priced_models: num_or(raw.get("priced_models"), 0.0),
        unpriced_models,
        provider_reported_cost_usd: num(raw.get("provider_reported_cost_usd")),
        pricing: pricing_from_doc(raw.get("pricing")),
        by_model,
    })
}

/// `usageCostFromDoc` — the usage body plus the `cost` estimate block.
pub fn usage_cost_from_doc(doc: &Value) -> Option<UsageCostReport> {
    let report = usage_report_base_from_doc(doc)?;
    Some(UsageCostReport {
        report,
        cost: cost_block_from_doc(doc.get("cost")),
    })
}

fn divergence_quota_from_doc(raw: Option<&Value>) -> Option<UsageDivergenceQuota> {
    let raw = raw.filter(|v| is_record(v))?;
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    Some(UsageDivergenceQuota {
        status,
        detail: s(raw.get("detail")),
        plan: s(raw.get("plan")),
        checked_at: s(raw.get("checked_at")),
        stale: bool_true(raw.get("stale")),
        windows: quota_windows_from_doc(raw.get("windows")),
    })
}

fn divergence_measured_from_doc(raw: Option<&Value>) -> Option<UsageDivergenceMeasured> {
    let raw = raw.filter(|v| is_record(v))?;
    let events = num(raw.get("events"))?;
    let total_tokens = num(raw.get("total_tokens"))?;
    Some(UsageDivergenceMeasured {
        events,
        input_tokens: num_or(raw.get("input_tokens"), 0.0),
        output_tokens: num_or(raw.get("output_tokens"), 0.0),
        cache_read_input_tokens: num_or(raw.get("cache_read_input_tokens"), 0.0),
        cache_creation_input_tokens: num_or(raw.get("cache_creation_input_tokens"), 0.0),
        total_tokens,
    })
}

fn divergence_comparison_from_doc(raw: &Value) -> Option<UsageDivergenceComparison> {
    if !is_record(raw) {
        return None;
    }
    let provider = s(raw.get("provider")).filter(|p| !p.is_empty())?;
    let verdict = s(raw.get("verdict")).filter(|v| !v.is_empty())?;
    Some(UsageDivergenceComparison {
        provider,
        verdict,
        detail: s(raw.get("detail")),
        quota: divergence_quota_from_doc(raw.get("quota")),
        measured: divergence_measured_from_doc(raw.get("measured")),
        window_alignment: s(raw.get("window_alignment")),
    })
}

/// `usageDivergenceFromDoc` — `None` on a foreign contract or missing
/// `comparisons` array.
pub fn divergence_from_doc(doc: &Value) -> Option<UsageDivergenceReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let comparisons_raw = doc.get("comparisons")?.as_array()?;
    let comparisons = comparisons_raw
        .iter()
        .filter_map(divergence_comparison_from_doc)
        .collect();
    let hubs = doc
        .get("hubs")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(quota_hub_from_doc).collect())
        .unwrap_or_default();
    Some(UsageDivergenceReport {
        window: window_from_doc(doc.get("window")),
        filters: report_filters_from_doc(doc.get("filters")),
        comparisons,
        hubs,
        notes: str_vec(doc.get("notes")),
        source: source_from_doc(doc.get("source")),
        hint: s(doc.get("hint")),
        generated_at: s(doc.get("generated_at")),
    })
}

fn source_info_from_doc(raw: &Value) -> Option<UsageSourceInfo> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id")).filter(|i| !i.is_empty())?;
    let status = s(raw.get("status")).filter(|st| !st.is_empty())?;
    Some(UsageSourceInfo {
        id,
        kind: s(raw.get("kind")),
        status,
        detail: s(raw.get("detail")),
    })
}

/// `usageCapabilityFromDoc` — `None` on a foreign/missing contract.
pub fn capability_from_doc(doc: &Value) -> Option<UsageCapability> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(USAGE_CONTRACT_PREFIX) {
        return None;
    }
    let sources = doc
        .get("sources")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(source_info_from_doc).collect())
        .unwrap_or_default();
    Some(UsageCapability {
        contract,
        version: s(doc.get("version")).unwrap_or_default(),
        read_only: bool_true(doc.get("read_only")),
        commands: str_set(doc.get("commands")),
        mutation_commands: str_set(doc.get("mutation_commands")),
        sources,
    })
}

/* ------------------------------ errors -------------------------------- */

/// `UsageUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl UsageUnavailableReason {
    /// The TS `UNAVAILABLE_LABELS` keys (`not_installed`, …).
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

/// `classifyUsageError` — boundary codes map via the shared table
/// plus `conversations_unavailable` (the usage plugin cannot resolve
/// the conversations index source) → unreachable; everything else is
/// a plugin-side `error` with the plugin's own wording.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedUsageError {
    pub reason: UsageUnavailableReason,
    pub detail: String,
}

pub fn classify_usage_error(code: &str, detail: &str) -> ClassifiedUsageError {
    let boundary = plugin_boundary_reason(code).or(if code == "conversations_unavailable" {
        Some(PluginBoundaryReason::Unreachable)
    } else {
        None
    });
    let reason = match boundary {
        Some(PluginBoundaryReason::NotInstalled) => UsageUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => UsageUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => UsageUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => UsageUnavailableReason::Unreachable,
        None => UsageUnavailableReason::Error,
    };
    ClassifiedUsageError {
        reason,
        detail: detail.to_string(),
    }
}

/// `usageErrorHint` — the plugin's structured `error.hint` carried
/// across the bridge in `ApiError.fields`; verbatim or `None`.
pub fn usage_error_hint(fields: Option<&Value>) -> Option<String> {
    fields
        .filter(|f| is_record(f))
        .and_then(|f| s(f.get("hint")))
}

/// `ERROR_SUMMARY_LABELS` — section-facing failure summary.
pub fn error_summary_label(reason: UsageUnavailableReason) -> &'static str {
    match reason {
        UsageUnavailableReason::NotInstalled => "plugin not installed",
        UsageUnavailableReason::Disabled => "plugin disabled",
        UsageUnavailableReason::Incompatible => "contract incompatible",
        UsageUnavailableReason::Unreachable => "host unreachable",
        UsageUnavailableReason::Error => "request failed",
    }
}

/// `UsageErrorInfo` — section-facing failure text: short summary +
/// verbatim detail kept separate.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageErrorInfo {
    /// One-line reason with the plugin's recovery hint, e.g.
    /// "timed out (retry)".
    pub summary: String,
    /// Raw plugin/bridge detail; render as secondary text.
    pub detail: Option<String>,
}

/// `describeUsageError` — `plugin_timeout` gets the short "timed out"
/// summary (issue #417); the plugin hint rides the summary in parens.
pub fn describe_usage_error(code: &str, detail: &str, fields: Option<&Value>) -> UsageErrorInfo {
    let classified = classify_usage_error(code, detail);
    let hint = usage_error_hint(fields);
    let label = if code == "plugin_timeout" {
        "timed out".to_string()
    } else {
        error_summary_label(classified.reason).to_string()
    };
    UsageErrorInfo {
        summary: match hint {
            Some(h) => format!("{label} ({h})"),
            None => label,
        },
        detail: if classified.detail.is_empty() {
            None
        } else {
            Some(classified.detail)
        },
    }
}

/// Surface-facing unavailability note (`UNAVAILABLE_LABELS` keys
/// with the surface's own "usage …" wording).
pub fn unavailable_label(reason: UsageUnavailableReason) -> &'static str {
    match reason {
        UsageUnavailableReason::NotInstalled => "usage plugin not installed",
        UsageUnavailableReason::Disabled => "usage plugin disabled",
        UsageUnavailableReason::Incompatible => "usage contract incompatible",
        UsageUnavailableReason::Unreachable => "usage host unreachable",
        UsageUnavailableReason::Error => "usage unavailable",
    }
}

/* --------------------------- argv builders (pure) --------------------- */

/// Options for [`quota_args`]: `quota [--provider ID] [--refresh]
/// [--timeout MS]`.
#[derive(Debug, Clone, Default)]
pub struct QuotaArgs {
    pub provider: Option<String>,
    pub refresh: bool,
    pub timeout_ms: Option<u64>,
}

pub fn quota_args(opts: &QuotaArgs) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(provider) = opts.provider.as_deref().filter(|p| !p.is_empty()) {
        args.push("--provider".to_string());
        args.push(provider.to_string());
    }
    if opts.refresh {
        args.push("--refresh".to_string());
    }
    if let Some(timeout) = opts.timeout_ms.filter(|t| *t > 0) {
        args.push("--timeout".to_string());
        args.push(timeout.to_string());
    }
    args
}

/// Options for [`aggregation_args`] — the shared selector/source args
/// for `usage`/`cost`/`divergence`: `[--pane PANE] [--session-id ID]
/// [--provider ID] [--from ISO] [--to ISO] [--session NAME]
/// [--socket PATH] [--timeout MS] [--offline] [--refresh]`.
#[derive(Debug, Clone, Default)]
pub struct AggregationArgs {
    pub pane_id: Option<String>,
    pub session_id: Option<String>,
    pub provider: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub session_name: Option<String>,
    pub socket_path: Option<String>,
    pub timeout_ms: Option<u64>,
    pub offline: bool,
    pub refresh: bool,
}

fn push_flag(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        args.push(flag.to_string());
        args.push(v.to_string());
    }
}

pub fn aggregation_args(opts: &AggregationArgs) -> Vec<String> {
    let mut args = Vec::new();
    push_flag(&mut args, "--pane", opts.pane_id.as_deref());
    push_flag(&mut args, "--session-id", opts.session_id.as_deref());
    push_flag(&mut args, "--provider", opts.provider.as_deref());
    push_flag(&mut args, "--from", opts.from.as_deref());
    push_flag(&mut args, "--to", opts.to.as_deref());
    push_flag(&mut args, "--session", opts.session_name.as_deref());
    push_flag(&mut args, "--socket", opts.socket_path.as_deref());
    if let Some(timeout) = opts.timeout_ms.filter(|t| *t > 0) {
        args.push("--timeout".to_string());
        args.push(timeout.to_string());
    }
    if opts.offline {
        args.push("--offline".to_string());
    }
    if opts.refresh {
        args.push("--refresh".to_string());
    }
    args
}

/* ------------------------- capability gating -------------------------- */

/// `cap` argument shape for [`supports`]/[`supports_mutation`]:
/// `None` = still probing, `Some(None)` = boundary failure cached,
/// `Some(Some(cap))` = parsed capability.
pub type Capability<'a> = Option<Option<&'a UsageCapability>>;

/// `usageSupports` — `None` cap = still probing; `false` covers a
/// null cap (boundary failure) or a missing command.
pub fn supports(cap: Capability<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(c)) => Some(c.commands.contains(command)),
    }
}

/// `usageSupportsMutation` — fail-closed: the local allowlist is
/// empty (usage-v1 is read-only), so this can never return true until
/// a future contract revision extends it deliberately. `null` cap =
/// still probing.
pub fn supports_mutation(cap: Capability<'_>, command: &str) -> Option<bool> {
    let cap = match cap {
        None => return None,
        Some(None) => return Some(false),
        Some(Some(c)) => c,
    };
    if !USAGE_MUTATION_COMMANDS.contains(&command) {
        return Some(false);
    }
    Some(cap.mutation_commands.contains(command) && cap.commands.contains(command))
}

/// `capabilityOk` — the refresh-flow capability check: contract
/// prefix AND every `REQUIRED_COMMANDS` entry present in `commands`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(USAGE_CONTRACT_PREFIX) {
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

/// `UsageMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum UsageMachineStatus {
    Loading,
    Ready {
        contract: String,
        version: String,
    },
    Unavailable {
        reason: UsageUnavailableReason,
        detail: Option<String>,
    },
}

/// `UsageMachineState` — one machine's usage projection. A quota
/// failure keeps the machine `ready` with `quota_error` set — the
/// index-dependent commands may still work, and a transient quota
/// outage must not un-render the rest of the surface.
#[derive(Debug, Clone, Default)]
pub struct UsageMachineState {
    pub status: Option<UsageMachineStatus>,
    /// Latest `quota` report; `None` until the first successful fetch
    /// (or after an unavailable transition cleared it).
    pub quota: Option<UsageQuotaReport>,
    /// Classified failure when the last quota fetch failed.
    pub quota_error: Option<UsageErrorInfo>,
}

/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` /
/// `SNAPSHOT_REFRESH_MIN_MS` (issue #422 throttle, same rule as
/// conversations).
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
pub const SNAPSHOT_REFRESH_MIN_MS: u64 = 15_000;

/// `UsageStore` — the per-machine projection map plus the refresh
/// dedup the TS `inflight` map provides. Frame issuance stays in the
/// view; this type owns status/quota truth.
#[derive(Debug, Default)]
pub struct UsageStore {
    states: HashMap<String, UsageMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// Capability documents keyed by machine with fetch timestamps —
    /// the TS `capabilityCache` TTLs (30 s ok / 10 s err).
    capabilities: HashMap<String, (Option<UsageCapability>, u64)>,
    /// `lastRefreshAt` — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
    /// Machines with a `usageCapability` probe in flight (the TS
    /// `capabilityInflight` dedup).
    capability_inflight: HashSet<String>,
}

impl UsageStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getUsageState` — `None` ≡ the TS `EMPTY` loading row.
    pub fn state(&self, machine: &str) -> Option<&UsageMachineState> {
        self.states.get(machine)
    }

    /// `states.get(machine) ?? EMPTY` — a missing machine reads as
    /// loading with no quota.
    pub fn state_or_loading(&self, machine: &str) -> UsageMachineState {
        self.states
            .get(machine)
            .cloned()
            .unwrap_or(UsageMachineState {
                status: Some(UsageMachineStatus::Loading),
                quota: None,
                quota_error: None,
            })
    }

    /// Begin a refresh for `machine`: mark loading (unless already
    /// ready — the TS keeps the quota row while revalidating), claim
    /// the inflight slot and stamp `lastRefreshAt`. `false` when a
    /// refresh is already in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let previous_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(UsageMachineStatus::Ready { .. })
        );
        if !previous_ready {
            self.states.insert(
                machine.to_string(),
                UsageMachineState {
                    status: Some(UsageMachineStatus::Loading),
                    quota: None,
                    quota_error: None,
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

    /// `refreshUsage` ready transition — status only; the caller
    /// carries the previous quota through like the TS `previous.quota`.
    pub fn apply_ready_kept(&mut self, machine: &str, contract: String, version: String) {
        let quota = match self.states.get(machine) {
            Some(prev) if matches!(prev.status, Some(UsageMachineStatus::Ready { .. })) => {
                prev.quota.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            UsageMachineState {
                status: Some(UsageMachineStatus::Ready { contract, version }),
                quota,
                quota_error: None,
            },
        );
    }

    /// `refreshUsage` quota success — ready status (kept) + the parsed
    /// report.
    pub fn apply_quota(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        quota: UsageQuotaReport,
    ) {
        self.states.insert(
            machine.to_string(),
            UsageMachineState {
                status: Some(UsageMachineStatus::Ready { contract, version }),
                quota: Some(quota),
                quota_error: None,
            },
        );
    }

    /// `refreshUsage` quota failure — stays `ready`, keeps the last
    /// good quota, records the classified `UsageErrorInfo`.
    pub fn apply_quota_error(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        error: UsageErrorInfo,
    ) {
        let quota = self.states.get(machine).and_then(|s| s.quota.clone());
        self.states.insert(
            machine.to_string(),
            UsageMachineState {
                status: Some(UsageMachineStatus::Ready { contract, version }),
                quota,
                quota_error: Some(error),
            },
        );
    }

    /// `refreshUsage` failure tail — classified unavailability while
    /// KEEPING the last good quota when the previous state was ready.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: UsageUnavailableReason,
        detail: Option<String>,
    ) {
        let quota = match self.states.get(machine) {
            Some(prev) if matches!(prev.status, Some(UsageMachineStatus::Ready { .. })) => {
                prev.quota.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            UsageMachineState {
                status: Some(UsageMachineStatus::Unavailable { reason, detail }),
                quota,
                quota_error: None,
            },
        );
    }

    /// Capability cache read — `None` = probing, `Some(None)` =
    /// boundary failure cached, `Some(Some(cap))` = parsed document.
    /// TTLs: 30 s ok / 10 s err.
    pub fn cached_capability(&self, machine: &str, now_ms: u64) -> Option<Option<UsageCapability>> {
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

    /// `scheduleRefresh`'s per-machine throttle: `true` when no
    /// refresh has run yet or the last one started at least
    /// [`SNAPSHOT_REFRESH_MIN_MS`] ago.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        match self.last_refresh_at.get(machine) {
            None => true,
            Some(at) => now_ms.saturating_sub(*at) >= SNAPSHOT_REFRESH_MIN_MS,
        }
    }

    /// Record a capability probe result (success or boundary failure).
    pub fn cache_capability(&mut self, machine: &str, cap: Option<UsageCapability>, now_ms: u64) {
        self.capabilities.insert(machine.to_string(), (cap, now_ms));
    }

    /// Machine went offline/disabled or vanished — drop its state and
    /// cached capability like the TS `onMachineStatus`/`onMachines`
    /// cleanup.
    pub fn remove_machine(&mut self, machine: &str) {
        self.states.remove(machine);
        self.inflight.remove(machine);
        self.capabilities.remove(machine);
        self.last_refresh_at.remove(machine);
        self.capability_inflight.remove(machine);
    }

    /// `onMachines` cleanup reduced to the render sync: drop every
    /// machine no longer in the bridge's machine list.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
        self.capabilities.retain(|m, _| keep.contains(m));
        self.last_refresh_at.retain(|m, _| keep.contains(m));
        self.capability_inflight.retain(|m| keep.contains(m));
    }

    /// TTL-checked capability lookup by reference — the surface's
    /// `usageSupports`/`supportsMutation` gate reads this every render.
    pub fn capability_lookup<'a>(&'a self, machine: &str, now_ms: u64) -> Capability<'a> {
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

/* ------------------------- dialog view state --------------------------- */

/// `USAGE_FILTER_DEBOUNCE_MS` — the TS `useDebouncedOptions` 400 ms
/// aggregation-options debounce.
pub const USAGE_FILTER_DEBOUNCE_MS: u64 = 400;

/// `UsageBreakdownDimension` — the six `USAGE_BREAKDOWN_DIMENSIONS`
/// selectors in contract order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageBreakdownDimension {
    ByProvider,
    ByModel,
    ByHost,
    ByProject,
    BySession,
    ByPane,
}

impl UsageBreakdownDimension {
    pub const ALL: [Self; 6] = [
        Self::ByProvider,
        Self::ByModel,
        Self::ByHost,
        Self::ByProject,
        Self::BySession,
        Self::ByPane,
    ];

    /// Contract id (`by_provider`, …).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ByProvider => "by_provider",
            Self::ByModel => "by_model",
            Self::ByHost => "by_host",
            Self::ByProject => "by_project",
            Self::BySession => "by_session",
            Self::ByPane => "by_pane",
        }
    }

    /// `DIMENSION_LABELS`.
    pub fn label(self) -> &'static str {
        dimension_label(self.as_str())
    }

    /// The report's entries for this dimension.
    pub fn entries(self, breakdowns: &UsageBreakdowns) -> &[UsageBreakdownEntry] {
        match self {
            Self::ByProvider => &breakdowns.by_provider,
            Self::ByModel => &breakdowns.by_model,
            Self::ByHost => &breakdowns.by_host,
            Self::ByProject => &breakdowns.by_project,
            Self::BySession => &breakdowns.by_session,
            Self::ByPane => &breakdowns.by_pane,
        }
    }
}

/// One lazy section's state — the TS `useState<report>` +
/// `useState<error>` pair. `loading` is derived (`report`/`error`
/// both `None`), matching the TS `report === null && error === null`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageSection<R> {
    pub report: Option<R>,
    pub error: Option<UsageErrorInfo>,
}

impl<R> Default for UsageSection<R> {
    fn default() -> Self {
        Self {
            report: None,
            error: None,
        }
    }
}

impl<R> UsageSection<R> {
    /// TS `loading = report === null && error === null`.
    pub fn loading(&self) -> bool {
        self.report.is_none() && self.error.is_none()
    }
}

/// The surface-level capability probe state — the TS `cap`
/// `useState<UsageCapability | null | undefined>`: `undefined` while
/// probing, `null` on boundary/foreign-contract failure.
#[derive(Debug, Clone, PartialEq)]
pub enum UsageCapabilityProbe {
    Probing,
    Failed,
    Ready(UsageCapability),
}

/* ----------------- local date-time → UTC instant --------------------- */

/// Calendar fields of a validated `YYYY-MM-DD[T ]HH:MM[:SS[.fff]]`
/// value; `millis` is already truncated/padded to milliseconds like
/// the plugin's `parse_hms_frac`.
#[derive(Debug, Clone, Copy)]
struct LocalDateTime {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    millis: i64,
}

fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard
/// Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Split a trailing zone designator off the time part, mirroring the
/// plugin's `split_zone`: `Z`/`z`, or `±HH[:MM|MM|H]`-family suffixes.
/// Returns `(core, zone)`; `zone` is `None` for local date-times.
fn split_zone(time: &str) -> Option<(&str, Option<&str>)> {
    let b = time.as_bytes();
    if let Some(&last) = b.last() {
        if last == b'Z' || last == b'z' {
            return Some((&time[..time.len() - 1], Some("Z")));
        }
    }
    for (i, ch) in time.char_indices() {
        if (ch == '+' || ch == '-') && i >= 5 {
            let zone = &time[i..];
            return valid_zone_offset(zone).then_some((&time[..i], Some(zone)));
        }
    }
    Some((time, None))
}

/// `±HH`, `±HHMM` or `±HH:MM` with `hh <= 23` and `mm <= 59` — the
/// shapes JS `Date` and the plugin's `parse_zone_offset` accept.
fn valid_zone_offset(zone: &str) -> bool {
    let b = zone.as_bytes();
    if b.len() < 3 || (b[0] != b'+' && b[0] != b'-') {
        return false;
    }
    let rest = &zone[1..];
    let (hh, mm) = if let Some(colon) = rest.find(':') {
        (&rest[..colon], &rest[colon + 1..])
    } else if rest.len() == 2 {
        (rest, "00")
    } else if rest.len() == 4 {
        (&rest[..2], &rest[2..])
    } else {
        return false;
    };
    hh.len() == 2
        && mm.len() == 2
        && hh.bytes().all(|c| c.is_ascii_digit())
        && mm.bytes().all(|c| c.is_ascii_digit())
        && hh.parse::<u32>().is_ok_and(|h| h <= 23)
        && mm.parse::<u32>().is_ok_and(|m| m <= 59)
}

/// Parse `HH:MM[:SS[.frac]]` into h/m/s + milliseconds. Two-digit
/// fields only, matching the `datetime-local` contract shape.
fn parse_hms(core: &str) -> Option<(u32, u32, u32, i64)> {
    let b = core.as_bytes();
    let two_digits = |i: usize| {
        b.get(i).is_some_and(u8::is_ascii_digit) && b.get(i + 1).is_some_and(u8::is_ascii_digit)
    };
    if b.len() < 5 || !two_digits(0) || b[2] != b':' || !two_digits(3) {
        return None;
    }
    let hour: u32 = core[0..2].parse().ok()?;
    let minute: u32 = core[3..5].parse().ok()?;
    let (mut second, mut millis) = (0u32, 0i64);
    if b.len() > 5 {
        if b[5] != b':' {
            return None;
        }
        let rest = &core[6..];
        let (sec_s, frac_s) = match rest.find('.') {
            Some(dot) => (&rest[..dot], &rest[dot + 1..]),
            None => (rest, ""),
        };
        if sec_s.len() != 2 || !sec_s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        second = sec_s.parse().ok()?;
        if rest.contains('.') {
            if frac_s.is_empty() || !frac_s.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let mut padded: String = frac_s.chars().take(3).collect();
            while padded.len() < 3 {
                padded.push('0');
            }
            millis = padded.parse().ok()?;
        }
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some((hour, minute, second, millis))
}

/// Local wall-clock fields → Unix epoch seconds in the **client's**
/// timezone (the Electron `new Date(local).getTime()` path), so the
/// plugin never re-interprets a zone-less value in the host's zone.
#[cfg(unix)]
fn local_epoch_secs(local: &LocalDateTime) -> Option<i64> {
    // `mktime` consults process timezone state that POSIX does not
    // guarantee thread-safe; filter edits are rare, so serialize.
    static MKTIME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = MKTIME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = local.year - 1900;
    tm.tm_mon = local.month as i32 - 1;
    tm.tm_mday = local.day as i32;
    tm.tm_hour = local.hour as i32;
    tm.tm_min = local.minute as i32;
    tm.tm_sec = local.second as i32;
    tm.tm_isdst = -1;
    let epoch = unsafe { libc::mktime(&mut tm) };
    // `mktime` reports failure as -1; a genuine 1969-12-31T23:59:59Z
    // local time is indistinguishable but irrelevant for usage filters.
    (epoch != -1).then_some(epoch as i64)
}

#[cfg(windows)]
fn local_epoch_secs(local: &LocalDateTime) -> Option<i64> {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::{
        GetDynamicTimeZoneInformation, GetTimeZoneInformation, GetTimeZoneInformationForYear,
        TzSpecificLocalTimeToSystemTime, DYNAMIC_TIME_ZONE_INFORMATION, TIME_ZONE_INFORMATION,
        TIME_ZONE_ID_INVALID,
    };
    let mut dynamic = DYNAMIC_TIME_ZONE_INFORMATION::default();
    if unsafe { GetDynamicTimeZoneInformation(&mut dynamic) } == TIME_ZONE_ID_INVALID {
        return None;
    }
    let mut zone = TIME_ZONE_INFORMATION::default();
    // `GetTimeZoneInformationForYear` resolves the rules in effect for
    // the target year (post-2006 dynamic zones); fall back to the
    // current-rules snapshot when it is unavailable.
    let ok = unsafe {
        GetTimeZoneInformationForYear(local.year as u16, &dynamic, &mut zone) != 0
            || GetTimeZoneInformation(&mut zone) != TIME_ZONE_ID_INVALID
    };
    if !ok {
        return None;
    }
    let local_st = SYSTEMTIME {
        wYear: local.year as u16,
        wMonth: local.month as u16,
        wDayOfWeek: 0,
        wDay: local.day as u16,
        wHour: local.hour as u16,
        wMinute: local.minute as u16,
        wSecond: local.second as u16,
        wMilliseconds: 0,
    };
    let mut utc = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    if unsafe { TzSpecificLocalTimeToSystemTime(&zone, &local_st, &mut utc) } == 0 {
        return None;
    }
    let days = days_from_civil(
        utc.wYear as i64,
        utc.wMonth as u32,
        utc.wDay as u32,
    );
    Some(
        days * 86_400
            + utc.wHour as i64 * 3_600
            + utc.wMinute as i64 * 60
            + utc.wSecond as i64,
    )
}

#[cfg(not(any(unix, windows)))]
fn local_epoch_secs(_local: &LocalDateTime) -> Option<i64> {
    None
}

/// `epoch` seconds + `millis` → `YYYY-MM-DDTHH:MM:SS.mmmZ`, the
/// `Date.prototype.toISOString()` shape the contract consumes.
fn format_utc_iso(epoch: i64, millis: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        secs / 3_600,
        (secs / 60) % 60,
        secs % 60
    )
}

/// `iso_instant` — the `aggregationOptions` date guard reduced to a
/// text field: empty/whitespace, non-ISO shapes and impossible dates
/// are omitted like the TS `Number.isNaN(date.getTime())` skip.
/// `YYYY-MM-DD` passes through verbatim (UTC-midnight semantics on
/// both sides); explicitly zoned date-times pass through verbatim
/// (the plugin resolves the same instant). Zone-less local
/// date-times convert to a UTC `...Z` instant here — the client
/// timezone — matching the Electron `new Date(v).toISOString()` path
/// instead of leaving the host plugin to guess its own zone.
pub fn iso_instant(raw: &str) -> Option<String> {
    iso_instant_at(raw, local_epoch_secs)
}

fn iso_instant_at(
    raw: &str,
    local_epoch: fn(&LocalDateTime) -> Option<i64>,
) -> Option<String> {
    let t = raw.trim();
    let b = t.as_bytes();
    let date_ok = b.len() >= 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[5].is_ascii_digit()
        && b[6].is_ascii_digit()
        && b[8].is_ascii_digit()
        && b[9].is_ascii_digit();
    if !date_ok {
        return None;
    }
    let year: i32 = t[0..4].parse().ok()?;
    let month: u32 = t[5..7].parse().ok()?;
    let day: u32 = t[8..10].parse().ok()?;
    if day == 0 || day > days_in_month(year, month) {
        return None;
    }
    if b.len() == 10 {
        return Some(t.to_string());
    }
    // Date-time needs the `T`/space + `HH:MM` shape; anything else is
    // dropped like an unparseable `datetime-local` value.
    if !(b.len() >= 16
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
        && b[11].is_ascii_digit()
        && b[12].is_ascii_digit()
        && b[14].is_ascii_digit()
        && b[15].is_ascii_digit())
    {
        return None;
    }
    let (core, zone) = split_zone(&t[11..])?;
    let (hour, minute, second, millis) = parse_hms(core)?;
    if zone.is_some() {
        return Some(t.to_string());
    }
    local_epoch(&LocalDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
        millis,
    })
    .map(|epoch| format_utc_iso(epoch, millis))
}

/// The open `UsageSurface` dialog's client-side state — filter text,
/// breakdown dimension, capability probe and the three lazy section
/// slots. Machine status/quota truth lives in [`UsageStore`], the
/// same split as the TS store/component boundary.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageDialog {
    pub machine: String,
    /// Surface capability probe (`usageCapability`) — feeds the
    /// conversations-index availability warning.
    pub capability: UsageCapabilityProbe,
    /// `UsageFilters.provider` raw text.
    pub provider: String,
    /// `UsageFilters.from` raw text (ISO instant or empty).
    pub from: String,
    /// `UsageFilters.to` raw text.
    pub to: String,
    /// Last filter edit timestamp (ms) — the debounce anchor.
    pub filters_changed_ms: Option<u64>,
    /// Breakdown dimension selector.
    pub dimension: UsageBreakdownDimension,
    /// A new generation even when Refresh or A → B → A repeats the same argv.
    pub revision: u64,
    /// Last issued aggregation-options signature — the TS effect
    /// dependency `[machine, options]` reduced to a key compare.
    pub issued_key: Option<String>,
    /// `usage` section state.
    pub usage: UsageSection<UsageReport>,
    /// `cost` section state.
    pub cost: UsageSection<UsageCostReport>,
    /// `divergence` section state.
    pub divergence: UsageSection<UsageDivergenceReport>,
}

impl UsageDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            capability: UsageCapabilityProbe::Probing,
            provider: String::new(),
            from: String::new(),
            to: String::new(),
            filters_changed_ms: None,
            dimension: UsageBreakdownDimension::ByProvider,
            revision: 0,
            issued_key: None,
            usage: UsageSection::default(),
            cost: UsageSection::default(),
            divergence: UsageSection::default(),
        }
    }

    /// `aggregationOptions(filters)` — the debounced selector args:
    /// trimmed provider, ISO-valid `from`/`to` only.
    pub fn aggregation_args(&self) -> AggregationArgs {
        AggregationArgs {
            provider: {
                let p = self.provider.trim();
                (!p.is_empty()).then(|| p.to_string())
            },
            from: iso_instant(&self.from),
            to: iso_instant(&self.to),
            ..Default::default()
        }
    }

    /// Signature of the current aggregation options — the value the
    /// issued `plugin_call`s carry and stale responses compare
    /// against (the TS `cancelled` cleanup).
    pub fn filters_key(&self) -> String {
        let args = self.aggregation_args();
        format!(
            "{}|{}|{}",
            args.provider.unwrap_or_default(),
            args.from.unwrap_or_default(),
            args.to.unwrap_or_default()
        )
    }

    /// Record a filter edit — arms the [`USAGE_FILTER_DEBOUNCE_MS`]
    /// debounce for the next section refetch.
    pub fn note_filters_changed(&mut self, now_ms: u64) {
        self.reset_sections();
        self.filters_changed_ms = Some(now_ms);
    }

    /// Invalidate the last request immediately, including during debounce.
    pub fn reset_sections(&mut self) {
        self.revision += 1;
        self.issued_key = None;
        self.filters_changed_ms = None;
        self.usage = UsageSection::default();
        self.cost = UsageSection::default();
        self.divergence = UsageSection::default();
    }

    /// Whether the three lazy sections should (re)issue now. Returns
    /// the options signature to issue under, or `None` when the
    /// issued key already matches or the debounce has not elapsed.
    /// The first issue (no `issued_key`) is immediate like the TS
    /// mount effect.
    pub fn sections_due(&self, now_ms: u64) -> Option<String> {
        let key = self.filters_key();
        if self.issued_key.as_deref() == Some(key.as_str()) {
            return None;
        }
        let ready = self
            .filters_changed_ms
            .map(|t| now_ms.saturating_sub(t) >= USAGE_FILTER_DEBOUNCE_MS)
            .unwrap_or(true);
        ready.then_some(key)
    }

    /// Mark the issued options signature after the three
    /// `plugin_call`s go out.
    pub fn note_sections_issued(&mut self, key: String) {
        self.issued_key = Some(key);
        self.filters_changed_ms = None;
    }
}

/// `indexSource`/`indexUnavailable` — the capability `sources` row
/// for `conversations-index`; `None` when the probe has not resolved.
pub fn index_source(cap: &UsageCapability) -> Option<&UsageSourceInfo> {
    cap.sources.iter().find(|s| s.id == "conversations-index")
}

/// Whether the index-unavailable warning shows: probe resolved and
/// the `conversations-index` source is not `available` (a missing row
/// counts as "not reported", matching the TS `?.status !==
/// "available"`). `Some(None)` = the sources matrix has no
/// `conversations-index` row; `Some(Some(_))` = the row exists but is
/// not `available`.
pub fn index_unavailable(cap: &UsageCapabilityProbe) -> Option<Option<&UsageSourceInfo>> {
    match cap {
        UsageCapabilityProbe::Ready(cap) => {
            let source = index_source(cap);
            if source.map(|s| s.status.as_str()) == Some("available") {
                None
            } else {
                Some(source)
            }
        }
        _ => None,
    }
}

/// Index-unavailable detail suffix — `"unavailable"`/`"not reported"`
/// plus the source detail, verbatim like the TS template. `None` =
/// no `conversations-index` row in the sources matrix.
pub fn index_unavailable_text(source: Option<Option<&UsageSourceInfo>>) -> String {
    let source = source.flatten();
    let mut text = match source {
        Some(s) if s.status == "unavailable" => "unavailable".to_string(),
        _ => "not reported".to_string(),
    };
    if let Some(detail) = source.and_then(|s| s.detail.as_deref()) {
        if !detail.is_empty() {
            text.push_str(" — ");
            text.push_str(detail);
        }
    }
    text
}

/* ------------------------- surface presentation ------------------------ */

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

/// `formatTokens` — `toLocaleString` thousands grouping for integers;
/// `None` renders the em dash.
pub fn format_tokens(value: Option<f64>) -> String {
    let Some(v) = value else {
        return "—".to_string();
    };
    let n = v as i64;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    if n < 0 {
        out.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `formatTokens` for a plain `number` field (non-null upstream).
pub fn format_count(value: f64) -> String {
    format_tokens(Some(value))
}

/// `formatUsd` — `$` + 6 decimals below $0.01 else 4; `None` → `—`.
pub fn format_usd(value: Option<f64>) -> String {
    let Some(v) = value else {
        return "—".to_string();
    };
    if v < 0.01 {
        format!("${v:.6}")
    } else {
        format!("${v:.4}")
    }
}

/// `formatPercent`.
pub fn format_percent(value: Option<f64>) -> String {
    match value {
        Some(v) => format!("{v}%"),
        None => "—".to_string(),
    }
}

/// `formatWindowDuration` — `5h`, `1h 30m`, `45m`.
pub fn format_window_duration(mins: f64) -> String {
    let m = mins as i64;
    if m % 60 == 0 {
        return format!("{}h", m / 60);
    }
    if m > 60 {
        return format!("{}h {}m", m / 60, m % 60);
    }
    format!("{m}m")
}

/// `DIMENSION_LABELS`.
pub fn dimension_label(dimension: &str) -> &'static str {
    match dimension {
        "by_provider" => "provider",
        "by_model" => "model",
        "by_host" => "host",
        "by_project" => "project",
        "by_session" => "session",
        "by_pane" => "pane",
        _ => "dimension",
    }
}

/// `quotaStatus` → badge variant name (`ok`→success,
/// `unsupported`→neutral, `no_credential`/`credential_expired`→
/// warning, `request_failed`→error, else neutral).
pub fn quota_status_variant(status: &str) -> &'static str {
    match status {
        "ok" => "success",
        "no_credential" | "credential_expired" => "warning",
        "request_failed" => "error",
        _ => "neutral",
    }
}

/// `cacheStatus` → badge variant name (`reported`→ok,
/// `unsupported`→neutral, `unknown`→warning, else neutral).
pub fn cache_status_variant(status: &str) -> &'static str {
    match status {
        "reported" => "success",
        "unknown" => "warning",
        _ => "neutral",
    }
}

/// `verdictStatus` → badge variant name (`different_units`→info,
/// `no_measured_usage`/`quota_unavailable`→warning, else neutral).
pub fn verdict_status_variant(verdict: &str) -> &'static str {
    match verdict {
        "different_units" => "info",
        "no_measured_usage" | "quota_unavailable" => "warning",
        _ => "neutral",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.usage/v1";

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    fn quota_window() -> Value {
        json!({
            "id": "session",
            "label": "Session",
            "kind": "session",
            "used_percent": 42.5,
            "resets_at": "2026-11-30T05:00:00Z",
            "window_duration_mins": 300,
        })
    }

    fn quota_provider() -> Value {
        json!({
            "provider": "claude",
            "status": "ok",
            "detail": null,
            "plan": "pro",
            "windows": [quota_window()],
            "checked_at": "2026-11-30T01:00:00Z",
            "fetched_at": "2026-11-30T01:00:01Z",
            "stale": false,
            "stale_reason": null,
            "reset_credits_available": 2,
            "cache": { "hit": true, "age_seconds": 12.5, "ttl_seconds": 300 },
        })
    }

    fn quota_hub() -> Value {
        json!({
            "id": "hub-1",
            "kind": "cliproxy",
            "endpoint": "https://hub.example",
            "status": "ok",
            "detail": null,
            "checked_at": "2026-11-30T01:00:00Z",
            "fetched_at": "2026-11-30T01:00:02Z",
            "stale": true,
            "stale_reason": "ttl",
            "cache": null,
            "accounts": [{
                "account": "acct-1",
                "provider": "openai",
                "status": "ok",
                "detail": null,
                "plan": "team",
                "windows": [quota_window()],
                "checked_at": "2026-11-30T01:00:00Z",
                "reset_credits_available": null,
            }],
        })
    }

    fn quota_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "cache": { "ttl_seconds": 300 },
            "providers": [quota_provider()],
            "hubs": [quota_hub()],
            "generated_at": "2026-11-30T01:00:03Z",
        })
    }

    fn totals() -> Value {
        json!({
            "events": 10,
            "sessions_with_usage": 2,
            "input_tokens": 1000,
            "output_tokens": 500,
            "cache_read_input_tokens": 300,
            "cache_creation_input_tokens": 200,
            "thinking_tokens": null,
            "thinking_token_events": 0,
            "total_tokens": 2000,
            "provider_reported_cost_usd": 0.0123,
            "provider_reported_cost_events": 4,
            "excluded_untimestamped_events": 1,
            "duplicate_events_skipped": 2,
            "events_without_event_id": 3,
        })
    }

    fn coverage() -> Value {
        json!({
            "sessions_total": 5,
            "sessions_ok": 4,
            "sessions_with_issues": 1,
            "sessions_stale": 1,
            "sessions_events_missing": 0,
            "providers": [{
                "provider": "claude",
                "provider_status": "supported",
                "sessions": 3,
                "sessions_ok": 3,
                "sessions_with_issues": 0,
                "usage_events": 10,
            }],
        })
    }

    fn breakdown_entry() -> Value {
        json!({
            "key": "claude",
            "events": 10,
            "input_tokens": 1000,
            "output_tokens": 500,
            "cache_read_input_tokens": 300,
            "cache_creation_input_tokens": 200,
            "thinking_tokens": null,
            "total_tokens": 2000,
            "provider_reported_cost_usd": 0.0123,
        })
    }

    fn usage_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "window": { "from": "2026-11-01T00:00:00Z", "to": "2026-11-30T00:00:00Z" },
            "filters": { "pane_id": null, "session_id": null, "provider": "claude" },
            "totals": totals(),
            "cache_tokens": { "providers": [{
                "provider": "claude",
                "status": "reported",
                "events": 10,
                "cache_read_input_tokens": 300,
                "cache_creation_input_tokens": 200,
                "detail": null,
            }]},
            "breakdowns": {
                "by_provider": [breakdown_entry()],
                "by_model": [],
                "by_host": [],
                "by_project": [],
                "by_session": [],
                "by_pane": [],
            },
            "coverage": coverage(),
            "source": {
                "plugin": "rebuildup.conversations",
                "contract": "herdr-plugins.conversations/v1",
                "plugin_root": "/plugins/conversations",
                "resolved_via": "index",
                "pages": 2,
                "complete": true,
            },
            "warnings": ["w1"],
            "hint": "run index",
            "generated_at": "2026-11-30T01:00:03Z",
        })
    }

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "version": "0.9.0",
            "read_only": true,
            "commands": ["capability", "quota", "usage", "cost", "divergence"],
            "mutation_commands": [],
            "sources": [{
                "id": "conversations-index",
                "kind": "index",
                "status": "available",
                "detail": null,
            }],
        })
    }

    #[test]
    fn constants_match_pinned_contract() {
        assert_eq!(USAGE_PLUGIN_ID, "rebuildup.usage");
        assert_eq!(USAGE_CONTRACT_PREFIX, "herdr-plugins.usage/");
        assert!(USAGE_MUTATION_COMMANDS.is_empty());
    }

    #[test]
    fn quota_argv() {
        assert_eq!(quota_args(&QuotaArgs::default()), Vec::<String>::new());
        let opts = QuotaArgs {
            provider: Some("claude".to_string()),
            refresh: true,
            timeout_ms: Some(5_000),
        };
        assert_eq!(
            quota_args(&opts),
            v(&["--provider", "claude", "--refresh", "--timeout", "5000"])
        );
        let opts = QuotaArgs {
            provider: Some(String::new()),
            refresh: false,
            timeout_ms: Some(0),
        };
        assert_eq!(quota_args(&opts), Vec::<String>::new());
    }

    #[test]
    fn aggregation_argv_selector_and_source_flags() {
        assert_eq!(
            aggregation_args(&AggregationArgs::default()),
            Vec::<String>::new()
        );
        let opts = AggregationArgs {
            pane_id: Some("w1:p1".to_string()),
            session_id: Some("claude:s1".to_string()),
            provider: Some("codex".to_string()),
            from: Some("2026-11-01T00:00:00.000Z".to_string()),
            to: Some("2026-11-30T00:00:00.000Z".to_string()),
            session_name: Some("default".to_string()),
            socket_path: Some("/tmp/herdr.sock".to_string()),
            timeout_ms: Some(60_000),
            offline: true,
            refresh: true,
        };
        assert_eq!(
            aggregation_args(&opts),
            v(&[
                "--pane",
                "w1:p1",
                "--session-id",
                "claude:s1",
                "--provider",
                "codex",
                "--from",
                "2026-11-01T00:00:00.000Z",
                "--to",
                "2026-11-30T00:00:00.000Z",
                "--session",
                "default",
                "--socket",
                "/tmp/herdr.sock",
                "--timeout",
                "60000",
                "--offline",
                "--refresh",
            ])
        );
        // Empty strings never emit flags (TS `!== ""` guards).
        let opts = AggregationArgs {
            pane_id: Some(String::new()),
            provider: Some("  ".to_string()),
            ..Default::default()
        };
        // `--provider "  "` is non-empty upstream too — verbatim pass.
        assert_eq!(aggregation_args(&opts), v(&["--provider", "  "]));
    }

    #[test]
    fn quota_parses_verbatim_and_rejects_foreign() {
        let report = quota_from_doc(&quota_doc()).unwrap();
        assert_eq!(report.cache_ttl_seconds, Some(300.0));
        assert_eq!(report.providers.len(), 1);
        let provider = &report.providers[0];
        assert_eq!(provider.provider, "claude");
        assert_eq!(provider.status, "ok");
        assert_eq!(provider.plan.as_deref(), Some("pro"));
        assert_eq!(provider.reset_credits_available, Some(2.0));
        let window = &provider.windows[0];
        assert_eq!(window.used_percent, Some(42.5));
        assert_eq!(window.window_duration_mins, Some(300.0));
        assert_eq!(provider.cache.as_ref().unwrap().hit, Some(true));
        assert_eq!(report.hubs.len(), 1);
        let hub = &report.hubs[0];
        assert!(hub.stale);
        assert_eq!(hub.stale_reason.as_deref(), Some("ttl"));
        assert_eq!(hub.accounts.len(), 1);
        assert_eq!(hub.accounts[0].provider.as_deref(), Some("openai"));
        assert_eq!(report.generated_at.as_deref(), Some("2026-11-30T01:00:03Z"));

        assert!(quota_from_doc(
            &json!({"contract": "herdr-plugins.inbox/v1", "providers": [], "hubs": []})
        )
        .is_none());
        assert!(quota_from_doc(&json!({"contract": CONTRACT, "providers": []})).is_none());
        assert!(quota_from_doc(&json!({"contract": CONTRACT, "hubs": []})).is_none());
        assert!(quota_from_doc(&json!({})).is_none());
        // Malformed entries are skipped, not fabricated.
        let doc = json!({
            "contract": CONTRACT,
            "providers": [quota_provider(), {"provider": "x"}, "junk"],
            "hubs": [{"status": ""}, quota_hub()],
        });
        let report = quota_from_doc(&doc).unwrap();
        assert_eq!(report.providers.len(), 1);
        assert_eq!(report.hubs.len(), 1);
    }

    #[test]
    fn usage_report_parses_totals_breakdowns_coverage() {
        let report = usage_report_from_doc(&usage_doc()).unwrap();
        assert_eq!(report.totals.events, 10.0);
        assert_eq!(report.totals.total_tokens, 2000.0);
        assert_eq!(report.totals.thinking_tokens, None);
        assert_eq!(report.totals.provider_reported_cost_usd, Some(0.0123));
        assert_eq!(report.totals.duplicate_events_skipped, 2.0);
        assert_eq!(report.filters.provider.as_deref(), Some("claude"));
        assert_eq!(report.cache_tokens.len(), 1);
        assert_eq!(report.cache_tokens[0].status, "reported");
        assert_eq!(report.breakdowns.by_provider.len(), 1);
        assert_eq!(
            report.breakdowns.by_provider[0].key.as_deref(),
            Some("claude")
        );
        assert_eq!(report.coverage.sessions_total, 5.0);
        assert_eq!(report.coverage.providers.len(), 1);
        assert_eq!(report.source.as_ref().unwrap().complete, Some(true));
        assert_eq!(report.warnings, vec!["w1".to_string()]);
        assert_eq!(report.hint.as_deref(), Some("run index"));
    }

    #[test]
    fn empty_index_stays_honest() {
        let mut doc = usage_doc();
        doc["totals"] = json!({
            "events": 0,
            "sessions_with_usage": 0,
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_read_input_tokens": 0,
            "cache_creation_input_tokens": 0,
            "thinking_tokens": null,
            "thinking_token_events": 0,
            "total_tokens": 0,
            "provider_reported_cost_usd": null,
            "provider_reported_cost_events": 0,
            "excluded_untimestamped_events": 0,
            "duplicate_events_skipped": 0,
            "events_without_event_id": 0,
        });
        doc["hint"] = json!("no conversations index — run rebuildup.conversations index");
        let report = usage_report_from_doc(&doc).unwrap();
        assert_eq!(report.totals.events, 0.0);
        assert_eq!(report.totals.provider_reported_cost_usd, None);
        assert!(report.hint.is_some());

        // Missing totals/coverage reject the whole document.
        let mut bad = usage_doc();
        bad.as_object_mut().unwrap().remove("totals");
        assert!(usage_report_from_doc(&bad).is_none());
        let mut bad = usage_doc();
        bad.as_object_mut().unwrap().remove("coverage");
        assert!(usage_report_from_doc(&bad).is_none());
        assert!(usage_report_from_doc(&json!({"contract": "other/v1"})).is_none());
    }

    #[test]
    fn cost_report_parses_estimate_block() {
        let mut doc = usage_doc();
        doc["cost"] = json!({
            "estimate": true,
            "disclaimer": "estimated list-price cost, not a bill",
            "estimated_cost_usd": 1.2345,
            "estimate_complete": false,
            "priced_models": 1,
            "unpriced_models": [{"key": "unknown-model", "events": 2, "total_tokens": 100}],
            "provider_reported_cost_usd": 0.0123,
            "pricing": {
                "status": "ok",
                "source": "builtin",
                "fetched_at": "2026-11-30T01:00:00Z",
                "cache": {"hit": false, "age_seconds": null, "ttl_seconds": 3600},
                "known_models": 10,
                "user_overrides": 1,
                "detail": null,
            },
            "by_model": [{
                "key": "claude-test-1",
                "events": 10,
                "input_tokens": 1000,
                "output_tokens": 500,
                "cache_read_input_tokens": 300,
                "cache_creation_input_tokens": 200,
                "thinking_tokens": null,
                "total_tokens": 2000,
                "provider_reported_cost_usd": null,
                "estimated_cost_usd": 1.2345,
                "cost_source": "model_priced",
            }],
        });
        let report = usage_cost_from_doc(&doc).unwrap();
        let cost = report.cost.as_ref().unwrap();
        assert!(cost.estimate);
        assert_eq!(cost.estimated_cost_usd, Some(1.2345));
        assert!(!cost.estimate_complete);
        assert_eq!(cost.unpriced_models.len(), 1);
        assert_eq!(
            cost.unpriced_models[0].key.as_deref(),
            Some("unknown-model")
        );
        assert_eq!(cost.by_model.len(), 1);
        assert_eq!(
            cost.by_model[0].cost_source.as_deref(),
            Some("model_priced")
        );
        assert_eq!(cost.pricing.as_ref().unwrap().known_models, Some(10.0));
        // Absent cost block stays None — never fabricated.
        assert!(usage_cost_from_doc(&usage_doc()).unwrap().cost.is_none());
    }

    #[test]
    fn divergence_parses_verbatim() {
        let doc = json!({
            "contract": CONTRACT,
            "window": {"from": null, "to": null},
            "filters": {},
            "comparisons": [{
                "provider": "claude",
                "verdict": "different_units",
                "detail": null,
                "quota": {
                    "status": "ok",
                    "detail": null,
                    "plan": "pro",
                    "checked_at": "2026-11-30T01:00:00Z",
                    "stale": false,
                    "windows": [quota_window()],
                },
                "measured": {
                    "events": 10,
                    "input_tokens": 1000,
                    "output_tokens": 500,
                    "cache_read_input_tokens": 300,
                    "cache_creation_input_tokens": 200,
                    "total_tokens": 2000,
                },
                "window_alignment": "partial",
            }, {
                "provider": "codex",
                "verdict": "no_data",
            }],
            "hubs": [quota_hub()],
            "notes": ["n1"],
            "source": null,
            "hint": null,
            "generated_at": "2026-11-30T01:00:03Z",
        });
        let report = divergence_from_doc(&doc).unwrap();
        assert_eq!(report.comparisons.len(), 2);
        let first = &report.comparisons[0];
        assert_eq!(first.verdict, "different_units");
        assert_eq!(first.quota.as_ref().unwrap().windows.len(), 1);
        assert_eq!(first.measured.as_ref().unwrap().total_tokens, 2000.0);
        assert_eq!(first.window_alignment.as_deref(), Some("partial"));
        let second = &report.comparisons[1];
        assert_eq!(second.quota, None);
        assert_eq!(second.measured, None);
        assert_eq!(report.hubs.len(), 1);
        assert!(divergence_from_doc(&json!({"contract": CONTRACT})).is_none());
    }

    #[test]
    fn capability_parses_sources_and_rejects_foreign() {
        let cap = capability_from_doc(&capability_doc()).unwrap();
        assert!(cap.read_only);
        assert!(cap.commands.contains("usage"));
        assert!(cap.mutation_commands.is_empty());
        assert_eq!(cap.sources.len(), 1);
        assert_eq!(cap.sources[0].id, "conversations-index");
        assert!(capability_from_doc(&json!({"contract": "herdr-plugins.inbox/v1"})).is_none());
        assert!(capability_from_doc(&json!({"contract": "herdr-plugins.other/v1"})).is_none());
    }

    #[test]
    fn mutation_gating_fails_closed_read_only() {
        let cap = capability_from_doc(&capability_doc()).unwrap();
        let lookup: Capability<'_> = Some(Some(&cap));
        // Probing → None; boundary failure → false; advertised read
        // commands → true; mutations can never be true (empty
        // allowlist + empty mutation_commands).
        assert_eq!(supports(None, "usage"), None);
        assert_eq!(supports(Some(None), "usage"), Some(false));
        assert_eq!(supports(lookup, "usage"), Some(true));
        assert_eq!(supports(lookup, "nope"), Some(false));
        assert_eq!(supports_mutation(None, "index"), None);
        assert_eq!(supports_mutation(Some(None), "index"), Some(false));
        assert_eq!(supports_mutation(lookup, "index"), Some(false));
        assert_eq!(supports_mutation(lookup, "usage"), Some(false));
    }

    #[test]
    fn capability_ok_requires_prefix_and_all_commands() {
        let (contract, version) = capability_ok(&capability_doc()).unwrap();
        assert_eq!(contract, CONTRACT);
        assert_eq!(version, "0.9.0");
        let mut doc = capability_doc();
        doc["commands"] = json!(["usage", "quota"]);
        assert!(capability_ok(&doc).is_none());
        let mut doc = capability_doc();
        doc["contract"] = json!("herdr-plugins.other/v1");
        assert!(capability_ok(&doc).is_none());
    }

    #[test]
    fn classify_maps_boundary_codes_and_conversations_unavailable() {
        assert_eq!(
            classify_usage_error("plugin_not_installed", "x").reason,
            UsageUnavailableReason::NotInstalled
        );
        assert_eq!(
            classify_usage_error("plugin_disabled", "x").reason,
            UsageUnavailableReason::Disabled
        );
        for code in [
            "plugin_incompatible",
            "plugin_unsupported_command",
            "plugin_bad_output",
        ] {
            assert_eq!(
                classify_usage_error(code, "x").reason,
                UsageUnavailableReason::Incompatible
            );
        }
        for code in [
            "plugin_host_unreachable",
            "connect_failed",
            "unreachable",
            "machine_unavailable",
            "conversations_unavailable",
            "plugin_timeout",
        ] {
            assert_eq!(
                classify_usage_error(code, "x").reason,
                UsageUnavailableReason::Unreachable
            );
        }
        assert_eq!(
            classify_usage_error("conversations_error", "x").reason,
            UsageUnavailableReason::Error
        );
        assert_eq!(
            classify_usage_error("usage_error", "x").reason,
            UsageUnavailableReason::Error
        );
        assert_eq!(
            classify_usage_error("weird", "x").reason,
            UsageUnavailableReason::Error
        );
    }

    #[test]
    fn error_hint_and_describe() {
        let fields = json!({"hint": "retry later"});
        assert_eq!(
            usage_error_hint(Some(&fields)).as_deref(),
            Some("retry later")
        );
        assert_eq!(usage_error_hint(None), None);
        assert_eq!(usage_error_hint(Some(&json!({}))), None);

        // plugin_timeout → short "timed out" summary, detail verbatim.
        let info = describe_usage_error("plugin_timeout", "rebuildup.usage usage timed out", None);
        assert_eq!(info.summary, "timed out");
        assert_eq!(
            info.detail.as_deref(),
            Some("rebuildup.usage usage timed out")
        );
        // Hint rides the summary in parens.
        let info = describe_usage_error("plugin_timeout", "d", Some(&fields));
        assert_eq!(info.summary, "timed out (retry later)");
        // Other codes keep their label; empty detail → None.
        let info = describe_usage_error("plugin_disabled", "", None);
        assert_eq!(info.summary, "plugin disabled");
        assert_eq!(info.detail, None);
        let info = describe_usage_error("mystery", "boom", None);
        assert_eq!(info.summary, "request failed");
        assert_eq!(info.detail.as_deref(), Some("boom"));
    }

    #[test]
    fn store_keeps_quota_on_quota_error_and_unavailable() {
        let mut store = UsageStore::new();
        assert!(store.begin_refresh("m1", 1_000));
        assert!(!store.begin_refresh("m1", 1_001)); // inflight dedup
        store.end_refresh("m1");
        store.apply_ready_kept("m1", CONTRACT.into(), "0.9.0".into());
        store.apply_quota(
            "m1",
            CONTRACT.into(),
            "0.9.0".into(),
            quota_from_doc(&quota_doc()).unwrap(),
        );
        // Quota failure keeps ready + last good quota + error info.
        store.apply_quota_error(
            "m1",
            CONTRACT.into(),
            "0.9.0".into(),
            UsageErrorInfo {
                summary: "timed out".to_string(),
                detail: Some("d".to_string()),
            },
        );
        let state = store.state_or_loading("m1");
        assert!(matches!(
            state.status,
            Some(UsageMachineStatus::Ready { .. })
        ));
        assert!(state.quota.is_some());
        assert!(state.quota_error.is_some());
        // Unavailable keeps the last good quota like the TS store.
        store.apply_unavailable("m1", UsageUnavailableReason::Disabled, None);
        let state = store.state_or_loading("m1");
        assert!(matches!(
            state.status,
            Some(UsageMachineStatus::Unavailable {
                reason: UsageUnavailableReason::Disabled,
                ..
            })
        ));
        assert!(state.quota.is_some());
        assert!(state.quota_error.is_none());
        // Prune drops vanished machines.
        store.prune(&HashSet::new());
        assert!(store.state("m1").is_none());
    }

    #[test]
    fn refresh_throttle_and_capability_ttl() {
        let mut store = UsageStore::new();
        assert!(store.refresh_due("m1", 0));
        store.begin_refresh("m1", 1_000);
        store.end_refresh("m1");
        assert!(!store.refresh_due("m1", 5_000));
        assert!(store.refresh_due("m1", 16_000));

        let cap = capability_from_doc(&capability_doc()).unwrap();
        store.cache_capability("m1", Some(cap), 10_000);
        assert!(store.capability_lookup("m1", 20_000).is_some());
        assert!(store.capability_lookup("m1", 50_000).is_none()); // TTL expired
        store.cache_capability("m1", None, 60_000);
        assert!(matches!(store.capability_lookup("m1", 65_000), Some(None)));
        assert!(store.capability_lookup("m1", 75_000).is_none()); // err TTL 10s
    }

    #[test]
    fn presentation_formatters() {
        assert_eq!(format_time(None), "—");
        assert_eq!(
            format_time(Some("2026-11-30T01:02:03Z")),
            "2026-11-30 01:02"
        );
        assert_eq!(format_time(Some("not-a-date")), "not-a-date");
        assert_eq!(format_tokens(None), "—");
        assert_eq!(format_tokens(Some(1234567.0)), "1,234,567");
        assert_eq!(format_tokens(Some(0.0)), "0");
        assert_eq!(format_usd(None), "—");
        assert_eq!(format_usd(Some(0.5)), "$0.5000");
        assert_eq!(format_usd(Some(0.001)), "$0.001000");
        assert_eq!(format_percent(Some(42.5)), "42.5%");
        assert_eq!(format_percent(None), "—");
        assert_eq!(format_window_duration(300.0), "5h");
        assert_eq!(format_window_duration(90.0), "1h 30m");
        assert_eq!(format_window_duration(45.0), "45m");
        assert_eq!(dimension_label("by_model"), "model");
        assert_eq!(quota_status_variant("ok"), "success");
        assert_eq!(quota_status_variant("no_credential"), "warning");
        assert_eq!(quota_status_variant("unsupported"), "neutral");
        assert_eq!(cache_status_variant("reported"), "success");
        assert_eq!(cache_status_variant("unknown"), "warning");
        assert_eq!(verdict_status_variant("different_units"), "info");
        assert_eq!(verdict_status_variant("no_data"), "neutral");
        assert_eq!(
            unavailable_label(UsageUnavailableReason::NotInstalled),
            "usage plugin not installed"
        );
    }

    #[test]
    fn iso_instant_accepts_iso_shapes_only() {
        assert_eq!(iso_instant(""), None);
        assert_eq!(iso_instant("   "), None);
        assert_eq!(iso_instant("not-a-date"), None);
        // Impossible calendar dates are rejected like `Date.parse` NaN.
        assert_eq!(iso_instant("2026-13-99"), None);
        assert_eq!(iso_instant("2026-02-30"), None);
        assert_eq!(iso_instant("2026-01-01"), Some("2026-01-01".to_string()));
        // Explicitly zoned values pass through verbatim — the plugin
        // resolves the same instant regardless of host zone.
        assert_eq!(
            iso_instant("2026-01-01T12:30:00Z"),
            Some("2026-01-01T12:30:00Z".to_string())
        );
        assert_eq!(
            iso_instant("2026-01-01 12:30:45.000+09:00"),
            Some("2026-01-01 12:30:45.000+09:00".to_string())
        );
        // Malformed zone suffixes and trailing junk are invalid.
        assert_eq!(iso_instant("2026-01-01T12:30:00+99:00"), None);
        assert_eq!(iso_instant("2026-01-01T12:30abc"), None);
        assert_eq!(iso_instant("2026-01-01T25:00"), None);
        assert_eq!(iso_instant("2026-01-01abc"), None);
    }

    #[test]
    fn iso_instant_normalizes_zone_less_local_to_utc() {
        // Fixed UTC+09:00 client zone: local wall time minus the
        // offset, formatted like `Date.prototype.toISOString()`.
        let utc_plus_9 = |l: &LocalDateTime| {
            let naive = days_from_civil(l.year as i64, l.month, l.day) * 86_400
                + l.hour as i64 * 3_600
                + l.minute as i64 * 60
                + l.second as i64;
            Some(naive - 9 * 3_600)
        };
        assert_eq!(
            iso_instant_at("2026-06-01T12:30", utc_plus_9).as_deref(),
            Some("2026-06-01T03:30:00.000Z")
        );
        assert_eq!(
            iso_instant_at("2026-06-01 12:30:15.25", utc_plus_9).as_deref(),
            Some("2026-06-01T03:30:15.250Z")
        );
        // UTC+05:30 pushes a small local time into the previous UTC
        // day — the conversion must not clamp at midnight.
        let utc_plus_5_30 = |l: &LocalDateTime| {
            let naive = days_from_civil(l.year as i64, l.month, l.day) * 86_400
                + l.hour as i64 * 3_600
                + l.minute as i64 * 60
                + l.second as i64;
            Some(naive - (5 * 3_600 + 30 * 60))
        };
        assert_eq!(
            iso_instant_at("2026-06-01T02:30", utc_plus_5_30).as_deref(),
            Some("2026-05-31T21:00:00.000Z")
        );
        // A failed local-zone lookup drops the filter like NaN.
        assert_eq!(iso_instant_at("2026-06-01T12:30", |_| None), None);
    }

    #[test]
    fn dialog_filters_key_and_debounced_sections() {
        let mut d = UsageDialog::new("m1");
        // Empty filters → empty args, key "||".
        assert_eq!(d.filters_key(), "||");
        assert!(d.aggregation_args().provider.is_none());
        // First issue is immediate.
        assert_eq!(d.sections_due(0), Some("||".to_string()));
        d.note_sections_issued("||".to_string());
        assert_eq!(d.sections_due(1_000), None);
        // Edit → debounce arms; not due until 400 ms elapsed.
        d.provider = " claude ".to_string();
        d.note_filters_changed(2_000);
        assert_eq!(d.sections_due(2_100), None);
        assert_eq!(d.sections_due(2_400), Some("claude||".to_string()));
        // Issued key matches → no refetch.
        d.note_sections_issued("claude||".to_string());
        assert_eq!(d.sections_due(9_999), None);
        // from/to pass through when ISO-shaped; zoned values stay
        // verbatim so the assertion is independent of the host zone.
        d.from = "2026-01-01T00:00:00Z".to_string();
        d.to = "garbage".to_string();
        let args = d.aggregation_args();
        assert_eq!(args.from.as_deref(), Some("2026-01-01T00:00:00Z"));
        assert_eq!(args.to, None);
        assert_eq!(d.filters_key(), "claude|2026-01-01T00:00:00Z|");
    }

    #[test]
    fn index_unavailable_probe_states() {
        // Probing/Failed → no warning.
        assert_eq!(index_unavailable(&UsageCapabilityProbe::Probing), None);
        assert_eq!(index_unavailable(&UsageCapabilityProbe::Failed), None);
        // Ready with an available source → no warning.
        let mut cap = capability_from_doc(&capability_doc()).unwrap();
        cap.sources[0].status = "available".to_string();
        assert_eq!(
            index_unavailable(&UsageCapabilityProbe::Ready(cap.clone())),
            None
        );
        // Ready with unavailable source → warn with detail.
        cap.sources[0].status = "unavailable".to_string();
        cap.sources[0].detail = Some("index missing".to_string());
        let probe = UsageCapabilityProbe::Ready(cap);
        assert!(index_unavailable(&probe).is_some());
        assert_eq!(
            index_unavailable_text(index_unavailable(&probe)),
            "unavailable — index missing"
        );
        // Missing row → "not reported".
        let mut cap2 = capability_from_doc(&capability_doc()).unwrap();
        cap2.sources.clear();
        let probe2 = UsageCapabilityProbe::Ready(cap2);
        assert_eq!(
            index_unavailable_text(index_unavailable(&probe2)),
            "not reported"
        );
    }

    #[test]
    fn breakdown_dimension_entries_and_labels() {
        assert_eq!(UsageBreakdownDimension::ALL.len(), 6);
        assert_eq!(UsageBreakdownDimension::ByModel.as_str(), "by_model");
        assert_eq!(UsageBreakdownDimension::ByModel.label(), "model");
        let report = usage_report_from_doc(&usage_doc()).unwrap();
        let entries = UsageBreakdownDimension::ByProvider.entries(&report.breakdowns);
        assert_eq!(entries.len(), 1);
        assert!(UsageBreakdownDimension::ByPane
            .entries(&report.breakdowns)
            .is_empty());
    }
}
