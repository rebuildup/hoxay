//! Automations plugin surface state (issue #716) — the Rust port of
//! `src/shell/plugins/activity/automations.ts`, the ADR-0011 consumer of the
//! `rebuildup.automations` plugin (`herdr-plugins.automations/v1`
//! pinned at rebuildup/hoxay-plugins@6c1cfa5, v0.7.0 —
//! docs/contracts/automations-v1.md; issues #361/#362).
//!
//! Semantics ported one-to-one:
//!
//! - Read surface: `capability`, `list`, `get`, `runs`. Lifecycle
//!   mutations `set-enabled`/`run-now`/`delete`/`reconcile` are
//!   allowlisted; driver commands (`fire`/`tick`/`watch`/`schedule`)
//!   and `create`/`update` stay absent — long-running or outside the
//!   `plugin_call` envelope / complex JSON authoring.
//! - Mutation gating: the v1 capability document has NO
//!   `mutation_commands` field, so `automations_supports_mutation`
//!   requires the command in the local allowlist AND the advertised
//!   flat `commands` list.
//! - Task/run documents are defensive projections: a foreign
//!   contract, a missing `tasks`/`runs` array, or a malformed entry
//!   rejects (or is skipped) rather than rendering fabricated data.
//!   Derived `missed` runs arrive with `run_id: null` +
//!   `derived: true` — rendered as derived, never as executed runs.
//! - The refresh chain is `plugin_list → capability → list`
//!   (`capabilityOk` requires contract prefix + `list`/`get`/`runs`
//!   in `commands`). Boundary early exits CLEAR the task list
//!   (`tasks: []`); only the outer catch retains last-good tasks —
//!   and only when the machine was previously `ready`.
//! - The surface's mutation gating reads the standalone
//!   `automationsCapability` probe (30 s ok / 10 s err TTL + inflight
//!   dedup), separate from the refresh chain's `capabilityOk` read —
//!   the TS keeps the two paths apart.
//! - Run history is fetched lazily per expanded task via `runs
//!   --task <id> --limit 20`.
//!
//! Like [`crate::textgen::TextgenStore`] this module is pure state:
//! document parsing, argv builders, gating verdicts, the per-machine
//! status machine, the capability probe cache and the dialog view
//! state. Frame issuance and `rpc_result` correlation live in the
//! view layer.
//!
//! CPUI leg of issue #939 — mirrors `crates/herdr-ui/src/plugins/activity/automations.rs`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};
use crate::mcp::SNAPSHOT_REFRESH_MIN_MS;

pub const AUTOMATIONS_PLUGIN_ID: &str = "rebuildup.automations";
pub const AUTOMATIONS_CONTRACT_PREFIX: &str = "herdr-plugins.automations/";
/// Read commands this surface requires.
pub const REQUIRED_COMMANDS: [&str; 3] = ["list", "get", "runs"];
/// `AUTOMATIONS_MUTATION_COMMANDS` — the local allowlist intersected
/// with advertised `commands` (the v1 document has no
/// `mutation_commands` field).
pub const AUTOMATIONS_MUTATION_COMMANDS: [&str; 4] =
    ["set-enabled", "run-now", "delete", "reconcile"];
/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` — the
/// `automationsCapability` probe cache.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
/// `TaskRuns` fetch bound — `runs --task <id> --limit 20`.
pub const RUNS_LIMIT: u64 = 20;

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

fn num(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|n| n.is_finite())
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// `strArray` for `commands`/`schedules`/`reserved_schedules`.
fn string_set(value: Option<&Value>) -> HashSet<String> {
    s_vec(value).into_iter().collect()
}

/// `numArray` — all-finite number array or `None` (the TS returns
/// null when ANY entry is non-numeric).
fn num_array(value: Option<&Value>) -> Option<Vec<f64>> {
    let arr = value?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        out.push(v.as_f64().filter(|n| n.is_finite())?);
    }
    Some(out)
}

/// `stringMap`-style filter→`BTreeMap` for schedule `filter` and
/// destination passthroughs — string-valued entries only.
fn string_map(value: Option<&Value>) -> BTreeMap<String, String> {
    value
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/* ------------------------------ model --------------------------------- */

/// `AutomationsUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10) plus the plugin-side `error` bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl AutomationsUnavailableReason {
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
pub fn unavailable_label(reason: AutomationsUnavailableReason) -> &'static str {
    match reason {
        AutomationsUnavailableReason::NotInstalled => "automations plugin not installed",
        AutomationsUnavailableReason::Disabled => "automations plugin disabled",
        AutomationsUnavailableReason::Incompatible => "automations contract incompatible",
        AutomationsUnavailableReason::Unreachable => "automations host unreachable",
        AutomationsUnavailableReason::Error => "automations unavailable",
    }
}

/// `AutomationsMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum AutomationsMachineStatus {
    Loading,
    Ready {
        contract: String,
        version: String,
    },
    Unavailable {
        reason: AutomationsUnavailableReason,
        detail: Option<String>,
    },
}

/// `AutomationsMachineState`.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationsMachineState {
    pub status: Option<AutomationsMachineStatus>,
    /// Task views from `list`; empty unless ready.
    pub tasks: Vec<AutomationsTask>,
}

/// `AutomationsSchedule` — normalized schedule; `type` is preserved
/// verbatim (including reserved `webhook` and unknown future types).
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationsSchedule {
    pub kind: String,
    /// interval
    pub every_ms: Option<f64>,
    /// fixed_time
    pub time_of_day: Option<String>,
    pub weekdays: Option<Vec<f64>>,
    pub time_zone: Option<String>,
    /// once
    pub run_at: Option<String>,
    /// event
    pub on: Option<String>,
    pub filter: Option<BTreeMap<String, String>>,
    pub debounce_ms: Option<f64>,
    pub cooldown_ms: Option<f64>,
    pub max_fires: Option<f64>,
}

impl AutomationsSchedule {
    fn empty(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            every_ms: None,
            time_of_day: None,
            weekdays: None,
            time_zone: None,
            run_at: None,
            on: None,
            filter: None,
            debounce_ms: None,
            cooldown_ms: None,
            max_fires: None,
        }
    }
}

/// `AutomationsDestination` — `surface` is a short summary of the
/// launch target, never a fabricated identity.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationsDestination {
    pub kind: String,
    pub pane_id: Option<String>,
    pub agent: Option<String>,
    pub surface: Option<String>,
    pub via: Option<String>,
}

/// `AutomationsTask` — task view as returned by `list`/`get`.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationsTask {
    pub task_id: String,
    pub name: String,
    pub prompt: String,
    pub schedule: AutomationsSchedule,
    pub enabled: bool,
    pub misfire: Option<String>,
    pub destination: AutomationsDestination,
    pub created_by: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub enabled_at: Option<String>,
    pub disabled_at: Option<String>,
    pub schedule_anchor_at: Option<String>,
    pub last_run_at: Option<String>,
    pub run_count: f64,
    /// Derived at read; `None` when disabled or no future occurrence.
    pub next_run_at: Option<String>,
    /// Derived driver coverage; `state` is an open string.
    pub driver_state: String,
    pub driver_detail: Option<String>,
    pub missed_total: f64,
    pub missed_truncated: bool,
}

/// `AutomationsRun` — run view as returned by `runs`. Stored runs
/// carry `run_id`; lazily derived missed occurrences carry
/// `run_id: None`, `derived: true` and are never reported as
/// executed.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationsRun {
    pub run_id: Option<String>,
    pub task_id: String,
    pub trigger: String,
    pub scheduled_for: Option<String>,
    pub status: String,
    pub derived: bool,
    pub created_at: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub result_summary: Option<String>,
    pub agent_status: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

/// `AutomationsCapability` — the per-host `capability` probe
/// document.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationsCapability {
    pub contract: String,
    pub version: String,
    pub commands: HashSet<String>,
    pub schedules: HashSet<String>,
    pub reserved_schedules: HashSet<String>,
    pub hook_events: Vec<String>,
}

/* --------------------------- doc parsers ------------------------------ */

/// `contractAllowed` — foreign contract tags reject; a missing
/// `contract` field is tolerated (the plugin always emits it, but
/// the TS guard only rejects a present-and-foreign value).
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None => true,
        Some(Value::String(c)) => c.starts_with(AUTOMATIONS_CONTRACT_PREFIX),
        Some(_) => false,
    }
}

/// `destinationSurfaceSummary` — `workspace <id>` / `new workspace` /
/// `tab <id>` / null.
fn destination_surface_summary(raw: Option<&Value>) -> Option<String> {
    let raw = raw.filter(|v| is_record(v))?;
    if let Some(id) = s(raw.get("workspace_id")) {
        return Some(format!("workspace {id}"));
    }
    if raw.get("new_workspace") == Some(&Value::Bool(true)) {
        return Some("new workspace".to_string());
    }
    s(raw.get("tab_id")).map(|id| format!("tab {id}"))
}

/// `scheduleFromDoc` — per-type field extraction; reserved/unknown
/// types keep only `type`.
fn schedule_from_doc(raw: Option<&Value>) -> AutomationsSchedule {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return AutomationsSchedule::empty("unknown");
    };
    let kind = s(raw.get("type")).unwrap_or_else(|| "unknown".to_string());
    let mut schedule = AutomationsSchedule::empty(&kind);
    match kind.as_str() {
        "interval" => schedule.every_ms = num(raw.get("every_ms")),
        "fixed_time" => {
            schedule.time_of_day = s(raw.get("time_of_day"));
            schedule.weekdays = num_array(raw.get("weekdays"));
            schedule.time_zone = s(raw.get("time_zone"));
        }
        "once" => schedule.run_at = s(raw.get("run_at")),
        "event" => {
            schedule.on = s(raw.get("on"));
            let filter = string_map(raw.get("filter"));
            schedule.filter = (!filter.is_empty()).then_some(filter);
            schedule.debounce_ms = num(raw.get("debounce_ms"));
            schedule.cooldown_ms = num(raw.get("cooldown_ms"));
            schedule.max_fires = num(raw.get("max_fires"));
        }
        _ => {}
    }
    schedule
}

/// `destinationFromDoc`.
fn destination_from_doc(raw: Option<&Value>) -> AutomationsDestination {
    let empty = AutomationsDestination {
        kind: "unknown".to_string(),
        pane_id: None,
        agent: None,
        surface: None,
        via: None,
    };
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return empty;
    };
    let kind = s(raw.get("kind")).unwrap_or_else(|| "unknown".to_string());
    AutomationsDestination {
        surface: if kind == "launch" {
            destination_surface_summary(raw.get("surface"))
        } else {
            None
        },
        kind,
        pane_id: s(raw.get("pane_id")),
        agent: s(raw.get("agent")),
        via: s(raw.get("via")),
    }
}

/// `driverFromDoc` — flattened to `driver_state`/`driver_detail`.
fn driver_from_doc(raw: Option<&Value>) -> (String, Option<String>) {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return ("unknown".to_string(), None);
    };
    (
        s(raw.get("state")).unwrap_or_else(|| "unknown".to_string()),
        s(raw.get("detail")),
    )
}

/// `automationsTaskFromDoc` — one task view; `None` when required
/// identity fields are missing/foreign.
pub fn automations_task_from_doc(raw: &Value) -> Option<AutomationsTask> {
    if !is_record(raw) {
        return None;
    }
    // Task records carry their own contract tag; a foreign tag
    // rejects the entry rather than rendering another contract's
    // shape.
    if let Some(record_contract) = raw.get("contract").and_then(Value::as_str) {
        if !record_contract.starts_with(AUTOMATIONS_CONTRACT_PREFIX) {
            return None;
        }
    }
    let task_id = s(raw.get("task_id")).filter(|id| !id.is_empty())?;
    let name = s(raw.get("name"))?;
    let (driver_state, driver_detail) = driver_from_doc(raw.get("driver"));
    Some(AutomationsTask {
        task_id,
        name,
        prompt: s(raw.get("prompt")).unwrap_or_default(),
        schedule: schedule_from_doc(raw.get("schedule")),
        enabled: raw.get("enabled") == Some(&Value::Bool(true)),
        misfire: s(raw.get("misfire")),
        destination: destination_from_doc(raw.get("destination")),
        created_by: s(raw.get("created_by")),
        created_at: s(raw.get("created_at")),
        updated_at: s(raw.get("updated_at")),
        enabled_at: s(raw.get("enabled_at")),
        disabled_at: s(raw.get("disabled_at")),
        schedule_anchor_at: s(raw.get("schedule_anchor_at")),
        last_run_at: s(raw.get("last_run_at")),
        run_count: num(raw.get("run_count")).unwrap_or(0.0),
        next_run_at: s(raw.get("next_run_at")),
        driver_state,
        driver_detail,
        missed_total: num(raw.get("missed_total")).unwrap_or(0.0),
        missed_truncated: raw.get("missed_truncated") == Some(&Value::Bool(true)),
    })
}

/// `automationsListFromDoc` — `{contract, ok:true, tasks:[…]}`;
/// malformed entries are skipped, never fabricated.
pub fn automations_list_from_doc(doc: &Value) -> Option<Vec<AutomationsTask>> {
    if !contract_allowed(doc) {
        return None;
    }
    let raw_tasks = doc.get("tasks")?.as_array()?;
    Some(
        raw_tasks
            .iter()
            .filter_map(automations_task_from_doc)
            .collect(),
    )
}

/// `automationsGetFromDoc` — `{contract, ok:true, task:{…}}`.
pub fn automations_get_from_doc(doc: &Value) -> Option<AutomationsTask> {
    if !contract_allowed(doc) {
        return None;
    }
    automations_task_from_doc(doc.get("task")?)
}

/// `runFromDoc` — the `derived`/`run_id` consistency rule: a stored
/// run always carries an id; a derived entry carries `run_id: null`.
fn run_from_doc(raw: &Value) -> Option<AutomationsRun> {
    if !is_record(raw) {
        return None;
    }
    if let Some(record_contract) = raw.get("contract").and_then(Value::as_str) {
        if !record_contract.starts_with(AUTOMATIONS_CONTRACT_PREFIX) {
            return None;
        }
    }
    let task_id = s(raw.get("task_id")).filter(|id| !id.is_empty())?;
    let status = s(raw.get("status"))?;
    let run_id_raw = raw.get("run_id");
    let derived = raw.get("derived") == Some(&Value::Bool(true));
    let run_id = if derived {
        if run_id_raw != Some(&Value::Null) {
            return None;
        }
        None
    } else {
        match run_id_raw.and_then(Value::as_str) {
            Some(id) if !id.is_empty() => Some(id.to_string()),
            _ => return None,
        }
    };
    let result = raw.get("result").filter(|v| is_record(v));
    let error = raw.get("error").filter(|v| is_record(v));
    Some(AutomationsRun {
        run_id,
        task_id,
        trigger: s(raw.get("trigger")).unwrap_or_else(|| "unknown".to_string()),
        scheduled_for: s(raw.get("scheduled_for")),
        status,
        derived,
        created_at: s(raw.get("created_at")),
        started_at: s(raw.get("started_at")),
        finished_at: s(raw.get("finished_at")),
        result_summary: result.and_then(|r| s(r.get("summary"))),
        agent_status: result.and_then(|r| s(r.get("agent_status"))),
        error_code: error.and_then(|e| s(e.get("code"))),
        error_message: error.and_then(|e| s(e.get("message"))),
    })
}

/// `automationsRunsFromDoc` — `{contract, ok:true, runs:[…]}`
/// newest-first; malformed entries are skipped.
pub fn automations_runs_from_doc(doc: &Value) -> Option<Vec<AutomationsRun>> {
    if !contract_allowed(doc) {
        return None;
    }
    let raw_runs = doc.get("runs")?.as_array()?;
    Some(raw_runs.iter().filter_map(run_from_doc).collect())
}

/// `automationsCapabilityFromDoc` — `None` on a foreign/missing
/// contract; missing `commands` yields an empty set (reads gate on
/// `supports`, mutations on `supports_mutation`).
pub fn automations_capability_from_doc(doc: &Value) -> Option<AutomationsCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(AUTOMATIONS_CONTRACT_PREFIX) {
        return None;
    }
    Some(AutomationsCapability {
        contract: contract.to_string(),
        version: doc
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        commands: string_set(doc.get("commands")),
        schedules: string_set(doc.get("schedules")),
        reserved_schedules: string_set(doc.get("reserved_schedules")),
        hook_events: s_vec(doc.get("hook_events")),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `ClassifiedAutomationsError` — the `classifyAutomationsError`
/// verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedAutomationsError {
    pub reason: AutomationsUnavailableReason,
    pub detail: String,
}

/// `classifyAutomationsError` — boundary codes map via the shared
/// table; plugin-side `error.code` values (`task_not_found`,
/// `invalid_occurrence`, …) stay `error` with the plugin's own
/// wording — nothing is fabricated.
pub fn classify_automations_error(code: &str, detail: &str) -> ClassifiedAutomationsError {
    let reason = match plugin_boundary_reason(code) {
        Some(PluginBoundaryReason::NotInstalled) => {
            AutomationsUnavailableReason::NotInstalled
        }
        Some(PluginBoundaryReason::Disabled) => AutomationsUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => {
            AutomationsUnavailableReason::Incompatible
        }
        Some(PluginBoundaryReason::Unreachable) => {
            AutomationsUnavailableReason::Unreachable
        }
        None => AutomationsUnavailableReason::Error,
    };
    ClassifiedAutomationsError {
        reason,
        detail: detail.to_string(),
    }
}

/// `mutationErrorText` — `reason[ — detail]` for notice bodies.
pub fn mutation_error_text(classified: &ClassifiedAutomationsError) -> String {
    if classified.detail.is_empty() {
        classified.reason.as_str().to_string()
    } else {
        format!("{} — {}", classified.reason.as_str(), classified.detail)
    }
}

/* --------------------------- schedule text ---------------------------- */

const WEEKDAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// `formatEveryMs` — largest exact unit wins (`1h`, `30m`, `45s`,
/// `500ms`).
fn format_every_ms(ms: f64) -> String {
    let units: [(f64, &str); 4] = [
        (86_400_000.0, "d"),
        (3_600_000.0, "h"),
        (60_000.0, "m"),
        (1_000.0, "s"),
    ];
    for (size, suffix) in units {
        if ms >= size && ms % size == 0.0 {
            return format!("{}{suffix}", ms / size);
        }
    }
    format!("{ms}ms")
}

/// `automationsScheduleSummary` — one-line schedule summary; unknown
/// and reserved (`webhook`) types render verbatim, never an
/// invented cadence.
pub fn automations_schedule_summary(schedule: &AutomationsSchedule) -> String {
    match schedule.kind.as_str() {
        "interval" => match schedule.every_ms {
            Some(ms) => format!("every {}", format_every_ms(ms)),
            None => "interval (invalid)".to_string(),
        },
        "fixed_time" => {
            let time = schedule.time_of_day.as_deref().unwrap_or("?");
            let days = match &schedule.weekdays {
                None => "daily".to_string(),
                Some(days) => days
                    .iter()
                    .map(|d| {
                        WEEKDAY_NAMES
                            .get(*d as usize)
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| d.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            let zone = schedule
                .time_zone
                .as_ref()
                .map(|z| format!(" ({z})"))
                .unwrap_or_default();
            format!("{days} at {time}{zone}")
        }
        "once" => match &schedule.run_at {
            Some(at) => format!("once at {at}"),
            None => "once (invalid)".to_string(),
        },
        "event" => {
            let on = schedule.on.as_deref().unwrap_or("unknown event");
            let filters = match &schedule.filter {
                None => String::new(),
                Some(filter) => format!(
                    " {}",
                    filter
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
            };
            format!("on {on}{filters}")
        }
        "webhook" => "webhook (unsupported in v1)".to_string(),
        other => other.to_string(),
    }
}

/* ------------------------------ calls --------------------------------- */

/// `badOutput` — the `plugin_bad_output` phrasing every doc parser
/// failure shares.
pub fn bad_output(what: &str) -> String {
    format!("automations plugin returned an unrecognized {what} document")
}

/* ------------------------- argv builders (pure) ----------------------- */

/// `automationsListArgs` — `list [--enabled true|false] [--limit N]`.
pub fn automations_list_args(enabled: Option<bool>, limit: Option<u64>) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(enabled) = enabled {
        args.push("--enabled".to_string());
        args.push(if enabled { "true" } else { "false" }.to_string());
    }
    if let Some(limit) = limit.filter(|l| *l > 0) {
        args.push("--limit".to_string());
        args.push(limit.to_string());
    }
    args
}

/// `automationsGetArgs` — `get <task_id>`.
pub fn automations_get_args(task_id: &str) -> Vec<String> {
    vec![task_id.to_string()]
}

/// `automationsRunsArgs` — `runs [--task <id>] [--status S]
/// [--limit N] [--stored-only]`.
pub fn automations_runs_args(
    task_id: Option<&str>,
    status: Option<&str>,
    limit: Option<u64>,
    stored_only: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(task) = task_id.filter(|t| !t.is_empty()) {
        args.push("--task".to_string());
        args.push(task.to_string());
    }
    if let Some(status) = status.filter(|s| !s.is_empty()) {
        args.push("--status".to_string());
        args.push(status.to_string());
    }
    if let Some(limit) = limit.filter(|l| *l > 0) {
        args.push("--limit".to_string());
        args.push(limit.to_string());
    }
    if stored_only {
        args.push("--stored-only".to_string());
    }
    args
}

/// `automationsSetEnabledArgs` — `set-enabled <task_id>
/// <true|false>`; `false` materializes owed missed runs first.
pub fn automations_set_enabled_args(task_id: &str, enabled: bool) -> Vec<String> {
    vec![
        task_id.to_string(),
        if enabled { "true" } else { "false" }.to_string(),
    ]
}

/// `automationsRunNowArgs` — `run-now <task_id>`; never collides
/// with the occurrence key.
pub fn automations_run_now_args(task_id: &str) -> Vec<String> {
    vec![task_id.to_string()]
}

/// `automationsDeleteArgs` — `delete <task_id>`; removes the task
/// AND its run records.
pub fn automations_delete_args(task_id: &str) -> Vec<String> {
    vec![task_id.to_string()]
}

/// `automationsReconcileArgs` — `reconcile [--task <task_id>]`;
/// materializes derived missed occurrences (a write).
pub fn automations_reconcile_args(task_id: Option<&str>) -> Vec<String> {
    match task_id.filter(|t| !t.is_empty()) {
        Some(task) => vec!["--task".to_string(), task.to_string()],
        None => Vec::new(),
    }
}

/* ---------------------------- capability ------------------------------ */

/// `capabilityOk` — the refresh-chain gate: contract prefix plus the
/// required `commands` entries (`list`/`get`/`runs`). Returns
/// `(contract, version)`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(AUTOMATIONS_CONTRACT_PREFIX) {
        return None;
    }
    let commands = doc.get("commands")?.as_array()?;
    for required in REQUIRED_COMMANDS {
        if !commands.iter().any(|c| c.as_str() == Some(required)) {
            return None;
        }
    }
    Some((
        contract.to_string(),
        doc.get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    ))
}

/// `CapabilityLookup` — the TS `cap: AutomationsCapability | null |
/// undefined` shape used by the gating helpers.
pub type CapabilityLookup<'a> = Option<Option<&'a AutomationsCapability>>;

/// `automationsSupports` — true when the host advertises a
/// top-level `command`; `None` cap = probing, `Some(None)` =
/// unsupported.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `automationsSupportsMutation` — the local allowlist intersected
/// with advertised `commands` (the v1 document has no
/// `mutation_commands` field); `None` cap = probing.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => {
            if !AUTOMATIONS_MUTATION_COMMANDS.contains(&command) {
                return Some(false);
            }
            Some(cap.commands.contains(command))
        }
    }
}

/* ------------------------------ store --------------------------------- */

/// `AutomationsStore` — the per-machine projection map plus the
/// refresh dedup the TS `inflight` map provides, and the
/// `automationsCapability` probe cache (30 s ok / 10 s err) with its
/// own inflight dedup.
#[derive(Debug, Default)]
pub struct AutomationsStore {
    states: HashMap<String, AutomationsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
    /// Capability probe documents keyed by machine with fetch
    /// timestamps — the TS `capabilityCache` TTLs.
    capabilities: HashMap<String, (Option<AutomationsCapability>, u64)>,
    /// Machines with an `automationsCapability` probe in flight.
    capability_inflight: HashSet<String>,
}

impl AutomationsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getAutomationsState` — `None` is the TS `EMPTY` projection
    /// (`{kind:"loading"}`, no tasks).
    pub fn state(&self, machine: &str) -> Option<&AutomationsMachineState> {
        self.states.get(machine)
    }

    /// `automationsReady` — the task list may render only in
    /// `ready`.
    pub fn ready(&self, machine: &str) -> bool {
        matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(AutomationsMachineStatus::Ready { .. })
        )
    }

    /// The dialog-open window throttle: a refresh may start when
    /// none ran in the last `SNAPSHOT_REFRESH_MIN_MS`.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        self.last_refresh_at
            .get(machine)
            .map(|t| now_ms.saturating_sub(*t) >= SNAPSHOT_REFRESH_MIN_MS)
            .unwrap_or(true)
    }

    /// `refreshAutomations` step 0 — the TS inflight dedup plus the
    /// "reset to loading (tasks cleared) unless already ready"
    /// transition. Returns `false` when a refresh is in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let was_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(AutomationsMachineStatus::Ready { .. })
        );
        if !was_ready {
            self.states.insert(
                machine.to_string(),
                AutomationsMachineState {
                    status: Some(AutomationsMachineStatus::Loading),
                    tasks: Vec::new(),
                },
            );
        }
        true
    }

    /// Refresh settled — release the inflight slot.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    /// `setState(unavailable)` on the plugin-list/capabilityOk early
    /// exits — the TS writes `tasks: []` on EVERY one of these
    /// paths, so last-good rows do NOT survive a boundary verdict.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: AutomationsUnavailableReason,
        detail: Option<String>,
    ) {
        self.states.insert(
            machine.to_string(),
            AutomationsMachineState {
                status: Some(AutomationsMachineStatus::Unavailable { reason, detail }),
                tasks: Vec::new(),
            },
        );
    }

    /// The outer `catch` of `refreshAutomations` — `unavailable` with
    /// the classified reason/detail; tasks survive ONLY when the
    /// machine was previously `ready` (the TS
    /// `previous?.status.kind === "ready" ? previous.tasks : []`).
    pub fn apply_refresh_failed(&mut self, machine: &str, classified: &ClassifiedAutomationsError) {
        let tasks = match self.states.get(machine) {
            Some(state) if matches!(state.status, Some(AutomationsMachineStatus::Ready { .. })) => {
                state.tasks.clone()
            }
            _ => Vec::new(),
        };
        self.states.insert(
            machine.to_string(),
            AutomationsMachineState {
                status: Some(AutomationsMachineStatus::Unavailable {
                    reason: classified.reason,
                    detail: Some(classified.detail.clone()),
                }),
                tasks,
            },
        );
    }

    /// `setState(ready …)` after `capabilityOk` + a successful `list`
    /// parse — `tasks` is the fresh document.
    pub fn apply_ready(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        tasks: Vec<AutomationsTask>,
    ) {
        self.states.insert(
            machine.to_string(),
            AutomationsMachineState {
                status: Some(AutomationsMachineStatus::Ready { contract, version }),
                tasks,
            },
        );
    }

    /// The `list` result handler's failure path — `badOutput("list")`
    /// routes through the outer catch (classified `plugin_bad_output`
    /// → `incompatible`, last-good tasks retained when ready).
    pub fn apply_list_failed(&mut self, machine: &str, classified: &ClassifiedAutomationsError) {
        self.apply_refresh_failed(machine, classified);
        self.end_refresh(machine);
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
    pub fn cached_capability(
        &self,
        machine: &str,
        now_ms: u64,
    ) -> Option<Option<AutomationsCapability>> {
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
        cap: Option<AutomationsCapability>,
        now_ms: u64,
    ) {
        self.capabilities.insert(machine.to_string(), (cap, now_ms));
    }
}

/* ------------------------- dialog view state --------------------------- */

/// `PendingMutation` — the confirm-gated lifecycle mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingAutomationKind {
    /// `set-enabled false` — owed missed runs materialize first.
    Disable,
    RunNow,
    Delete,
}

/// The open mutation confirm — task identity + display name +
/// destination summary captured at click time for the `PENDING_COPY`
/// description.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingAutomation {
    pub kind: PendingAutomationKind,
    pub task_id: String,
    pub name: String,
    /// `destinationSummary(task)` resolved when the confirm opened.
    pub destination: String,
}

/// `TaskRuns` result — keyed by task inside the dialog; a machine
/// switch reads as loading like the TS `requestKey` guard (the
/// dialog is single-machine so `task_id` suffices).
#[derive(Debug, Clone, PartialEq)]
pub enum AutomationsRunsState {
    Loading,
    Ready(Vec<AutomationsRun>),
    Error(String),
}

/// The surface-level capability probe state — the TS `capResult`
/// (`AutomationsCapability | null | undefined`): `Probing` while the
/// `automationsCapability` call is in flight, `Failed` on boundary
/// failure, `Ready` with the parsed document.
#[derive(Debug, Clone, PartialEq)]
pub enum AutomationsCapabilityProbe {
    Probing,
    Failed,
    Ready(Box<AutomationsCapability>),
}

/// `AutomationsSurface` modal state — machine, the capability probe,
/// per-task expansion + lazy run history, and the mutation confirm
/// flow.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationsDialog {
    pub machine: String,
    pub capability: AutomationsCapabilityProbe,
    /// Expanded task ids (the TS per-row `expanded` state).
    pub expanded: BTreeSet<String>,
    /// Lazy `runs` reads keyed by `task_id`.
    pub runs: HashMap<String, AutomationsRunsState>,
    /// Open mutation confirm (`pending` in the TS `TaskActions`).
    pub pending: Option<PendingAutomation>,
    /// `busy` — the task id whose mutation is in flight (`None` =
    /// idle). The TS `busy` is per `TaskActions` row, so only that
    /// row's controls disable and show "working…".
    pub busy_task: Option<String>,
    /// `reconcileBusy` — the header reconcile action is in flight.
    pub reconcile_busy: bool,
}

impl AutomationsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            capability: AutomationsCapabilityProbe::Probing,
            expanded: BTreeSet::new(),
            runs: HashMap::new(),
            pending: None,
            busy_task: None,
            reconcile_busy: false,
        }
    }

    /// The dialog's probe lookup — `None` while probing,
    /// `Some(None)` on failure, `Some(Some(cap))` when resolved.
    pub fn capability_lookup(&self) -> CapabilityLookup<'_> {
        match &self.capability {
            AutomationsCapabilityProbe::Probing => None,
            AutomationsCapabilityProbe::Failed => Some(None),
            AutomationsCapabilityProbe::Ready(cap) => Some(Some(cap)),
        }
    }

    /// `TaskActions` visibility — the mutation row renders only when
    /// the probe resolved AND at least one mutation is supported.
    pub fn actions_visible(&self) -> bool {
        let lookup = self.capability_lookup();
        ["set-enabled", "run-now", "delete"]
            .iter()
            .any(|c| supports_mutation(lookup, c) == Some(true))
    }

    /// `canReconcile` — the header reconcile button's gate.
    pub fn can_reconcile(&self) -> bool {
        supports_mutation(self.capability_lookup(), "reconcile") == Some(true)
    }

    /// `PENDING_COPY` — title/description/confirm label for the open
    /// mutation (the TS builds these per pending kind).
    pub fn pending_copy(&self) -> Option<(&'static str, String, &'static str)> {
        let pending = self.pending.as_ref()?;
        let (title, confirm) = match pending.kind {
            PendingAutomationKind::Disable => ("Disable task?", "Disable"),
            PendingAutomationKind::RunNow => ("Run task now?", "Run now"),
            PendingAutomationKind::Delete => ("Delete task?", "Delete"),
        };
        let description = match pending.kind {
            PendingAutomationKind::Disable => format!(
                "\"{}\" stops firing. Owed missed occurrences are materialized as missed runs before the enabled window closes — they will not silently forgive.",
                pending.name
            ),
            PendingAutomationKind::RunNow => format!(
                "Creates a manual run of \"{}\" and delivers its prompt to {} immediately, outside the schedule.",
                pending.name, pending.destination
            ),
            PendingAutomationKind::Delete => format!(
                "\"{}\" and all of its run records are removed permanently. This cannot be undone.",
                pending.name
            ),
        };
        Some((title, description, confirm))
    }

    /// `setPending(kind)` — open the confirm for a destructive
    /// mutation; the pending record snapshots the display fields the
    /// copy needs so a mid-flight list refresh cannot rewrite it.
    pub fn open_pending(&mut self, kind: PendingAutomationKind, task: &AutomationsTask) {
        self.pending = Some(PendingAutomation {
            kind,
            task_id: task.task_id.clone(),
            name: task.name.clone(),
            destination: destination_summary(task),
        });
    }

    /// The mutation a pending confirm would run — the TS
    /// `confirmPending` switch.
    pub fn pending_mutation(&self) -> Option<PendingAutomationKind> {
        self.pending.as_ref().map(|p| p.kind)
    }

    /// `setPending(null)` — dismiss the confirm (cancel path; the
    /// busy guard lives in the view).
    pub fn clear_pending(&mut self) {
        self.pending = None;
    }

    /// `TaskRuns` mount — mark a task's runs read in flight and
    /// report whether the caller should issue the `runs` call.
    pub fn begin_runs(&mut self, task_id: &str) -> bool {
        if self.runs.contains_key(task_id) {
            return false;
        }
        self.runs
            .insert(task_id.to_string(), AutomationsRunsState::Loading);
        true
    }

    /// `TaskRuns` unmount — drop the cached result so a re-expand
    /// refetches (the TS `cancelled` flag drops the in-flight result;
    /// the view additionally ignores late results for collapsed tasks).
    pub fn end_runs(&mut self, task_id: &str) {
        self.runs.remove(task_id);
    }

    /// Store a `runs` result — `None` when the task is no longer
    /// expanded (the TS `cancelled` guard).
    pub fn apply_runs(
        &mut self,
        task_id: &str,
        state: AutomationsRunsState,
    ) -> bool {
        if !self.expanded.contains(task_id) {
            return false;
        }
        self.runs.insert(task_id.to_string(), state);
        true
    }
}

/// `destinationSummary` — pane/launch/kind fallback for the run-now
/// confirm copy. Looks the task up in the store's last list; the
/// pending record carries the id so a stale row still resolves.
pub fn destination_summary(task: &AutomationsTask) -> String {
    let d = &task.destination;
    match d.kind.as_str() {
        "pane" => match &d.pane_id {
            Some(id) => format!("pane {id}"),
            None => "pane (unknown)".to_string(),
        },
        "launch" => {
            let parts: Vec<String> = [
                d.agent.clone().unwrap_or_else(|| "agent".to_string()),
                d.surface.clone().unwrap_or_else(|| "surface".to_string()),
            ]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect();
            if parts.is_empty() {
                "launch".to_string()
            } else {
                parts.join(" → ")
            }
        }
        other => other.to_string(),
    }
}

/* ------------------------- surface presentation ----------------------- */

/// `formatTime` — same ISO → `YYYY-MM-DD HH:MM` rule as the sibling
/// surfaces (invalid input verbatim, `None` → `—`).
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

/// `driverStatus` → badge variant name (`os-scheduler`/`watch`→ok,
/// `install_failed`→error, `stale`→warning, else neutral).
pub fn driver_status_variant(state: &str) -> &'static str {
    match state {
        "os-scheduler" | "watch" => "success",
        "install_failed" => "error",
        "stale" => "warning",
        _ => "neutral",
    }
}

/// `runStatus` → badge variant name (`success`→ok, `failed`→error,
/// `missed`/`skipped`→warning, `running`/`scheduled`→info, else
/// neutral).
pub fn run_status_variant(status: &str) -> &'static str {
    match status {
        "success" => "success",
        "failed" => "error",
        "missed" | "skipped" => "warning",
        "running" | "scheduled" => "info",
        _ => "neutral",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.automations/v1";

    fn task_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "task_id": "task_01J",
            "name": "nightly review",
            "prompt": "Review open PRs and summarize.",
            "schedule": {"type": "interval", "every_ms": 86_400_000},
            "enabled": true,
            "misfire": "skip",
            "destination": {"kind": "pane", "pane_id": "w1:t1:p1"},
            "created_by": "cli",
            "created_at": "2026-03-01T00:00:00.000Z",
            "updated_at": "2026-03-01T00:00:00.000Z",
            "enabled_at": "2026-03-01T00:00:00.000Z",
            "disabled_at": null,
            "schedule_anchor_at": "2026-03-01T00:00:00.000Z",
            "last_run_at": null,
            "run_count": 0,
            "next_run_at": "2026-03-02T00:00:00.000Z",
            "driver": {"state": "os-scheduler", "detail": "launchd entry installed"},
            "missed_total": 0,
            "missed_truncated": false,
        })
    }

    fn stored_run_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "run_id": "run_01J",
            "task_id": "task_01J",
            "trigger": "schedule",
            "scheduled_for": "2026-03-01T09:00:00.000Z",
            "status": "success",
            "created_at": "2026-03-01T09:00:01.000Z",
            "started_at": "2026-03-01T09:00:02.000Z",
            "finished_at": "2026-03-01T09:05:00.000Z",
            "destination_snapshot": {"pane_id": "w1:t1:p1"},
            "result": {"summary": "done", "agent_status": "done", "agent_status_at": "2026-03-01T09:04:00.000Z"},
            "error": null,
        })
    }

    fn derived_run_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "run_id": null,
            "task_id": "task_01J",
            "trigger": "schedule",
            "scheduled_for": "2026-03-01T10:00:00.000Z",
            "status": "missed",
            "derived": true,
            "created_at": null,
            "started_at": null,
            "finished_at": null,
            "destination_snapshot": null,
            "result": null,
            "error": {"code": "missed", "message": "occurrence passed with no run record"},
        })
    }

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "plugin": "rebuildup.automations",
            "version": "0.7.0",
            "contract_status": "stable",
            "commands": [
                "capability", "create", "list", "get", "update",
                "set-enabled", "delete", "run-now", "runs", "reconcile",
                "fire", "tick", "watch", "schedule"
            ],
            "planned_commands": [],
            "schedules": ["interval", "fixed_time", "once", "event"],
            "reserved_schedules": ["webhook"],
            "hook_entrypoint": "src/hook.ts",
            "hook_events": ["pane.agent_status_changed"],
            "state_file": "state.json",
        })
    }

    #[test]
    fn argv_builders_match_the_contract() {
        assert!(automations_list_args(None, None).is_empty());
        assert_eq!(
            automations_list_args(Some(true), Some(10)),
            vec!["--enabled", "true", "--limit", "10"]
        );
        assert_eq!(
            automations_list_args(Some(false), None),
            vec!["--enabled", "false"]
        );
        assert!(automations_list_args(None, Some(0)).is_empty());
        assert_eq!(automations_get_args("task_01J"), vec!["task_01J"]);
        assert!(automations_runs_args(None, None, None, false).is_empty());
        assert_eq!(
            automations_runs_args(Some("task_01J"), None, Some(5), true),
            vec!["--task", "task_01J", "--limit", "5", "--stored-only"]
        );
        assert_eq!(
            automations_runs_args(None, Some("failed"), None, false),
            vec!["--status", "failed"]
        );
    }

    #[test]
    fn mutation_argv_matches_the_cli() {
        assert_eq!(
            automations_set_enabled_args("task_01J", true),
            vec!["task_01J", "true"]
        );
        assert_eq!(
            automations_set_enabled_args("task_01J", false),
            vec!["task_01J", "false"]
        );
        assert_eq!(automations_run_now_args("task_01J"), vec!["task_01J"]);
        assert_eq!(automations_delete_args("task_01J"), vec!["task_01J"]);
        assert!(automations_reconcile_args(None).is_empty());
        assert_eq!(
            automations_reconcile_args(Some("task_01J")),
            vec!["--task", "task_01J"]
        );
        assert!(automations_reconcile_args(Some("")).is_empty());
    }

    #[test]
    fn constants_match_the_pinned_contract() {
        assert_eq!(AUTOMATIONS_PLUGIN_ID, "rebuildup.automations");
        assert_eq!(AUTOMATIONS_CONTRACT_PREFIX, "herdr-plugins.automations/");
    }

    #[test]
    fn list_parses_task_views_with_derived_fields() {
        let tasks = automations_list_from_doc(&json!({
            "contract": CONTRACT, "ok": true, "tasks": [task_doc()]
        }))
        .expect("list parses");
        assert_eq!(tasks.len(), 1);
        let task = &tasks[0];
        assert_eq!(task.task_id, "task_01J");
        assert_eq!(task.name, "nightly review");
        assert!(task.enabled);
        assert_eq!(
            task.next_run_at.as_deref(),
            Some("2026-03-02T00:00:00.000Z")
        );
        assert_eq!(task.driver_state, "os-scheduler");
        assert_eq!(
            task.driver_detail.as_deref(),
            Some("launchd entry installed")
        );
        assert_eq!(task.missed_total, 0.0);
        assert_eq!(task.schedule.kind, "interval");
        assert_eq!(task.schedule.every_ms, Some(86_400_000.0));
        assert_eq!(task.destination.kind, "pane");
        assert_eq!(task.destination.pane_id.as_deref(), Some("w1:t1:p1"));
    }

    #[test]
    fn list_rejects_foreign_contract_and_malformed_payloads() {
        assert!(automations_list_from_doc(&json!({
            "contract": "herdr-plugins.inbox/v1", "tasks": []
        }))
        .is_none());
        assert!(automations_list_from_doc(&json!({"contract": CONTRACT})).is_none());
        assert!(automations_list_from_doc(&json!({
            "contract": CONTRACT, "tasks": "nope"
        }))
        .is_none());
        assert!(automations_list_from_doc(&json!({})).is_none());
    }

    #[test]
    fn list_skips_malformed_task_entries_instead_of_fabricating() {
        let mut foreign = task_doc();
        foreign["contract"] = json!("other/v9");
        let tasks = automations_list_from_doc(&json!({
            "contract": CONTRACT,
            "tasks": [
                task_doc(),
                {"task_id": "task_bad"},
                "junk",
                foreign,
            ]
        }))
        .expect("list parses");
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].task_id, "task_01J");
    }

    #[test]
    fn get_parses_a_single_task_and_rejects_foreign_docs() {
        let task = automations_get_from_doc(&json!({
            "contract": CONTRACT, "ok": true, "task": task_doc()
        }))
        .expect("get parses");
        assert_eq!(task.task_id, "task_01J");
        assert!(automations_get_from_doc(&json!({
            "contract": "other/v1", "task": task_doc()
        }))
        .is_none());
        assert!(automations_get_from_doc(&json!({
            "contract": CONTRACT, "task": null
        }))
        .is_none());
    }

    #[test]
    fn runs_parses_stored_and_derived_missed_entries_honestly() {
        let runs = automations_runs_from_doc(&json!({
            "contract": CONTRACT, "ok": true,
            "runs": [stored_run_doc(), derived_run_doc()]
        }))
        .expect("runs parses");
        assert_eq!(runs.len(), 2);
        let stored = &runs[0];
        assert_eq!(stored.run_id.as_deref(), Some("run_01J"));
        assert!(!stored.derived);
        assert_eq!(stored.status, "success");
        assert_eq!(stored.result_summary.as_deref(), Some("done"));
        assert_eq!(stored.agent_status.as_deref(), Some("done"));
        let derived = &runs[1];
        assert!(derived.run_id.is_none());
        assert!(derived.derived);
        assert_eq!(derived.status, "missed");
        assert_eq!(derived.error_code.as_deref(), Some("missed"));
    }

    #[test]
    fn runs_rejects_derived_flag_without_run_id_null_and_vice_versa() {
        // A stored run with run_id:null but no derived flag is malformed.
        let mut bad_stored = stored_run_doc();
        bad_stored["run_id"] = Value::Null;
        assert!(automations_runs_from_doc(&json!({
            "contract": CONTRACT, "runs": [bad_stored]
        }))
        .expect("runs parses")
        .is_empty());
        // A derived entry carrying a run_id contradicts the contract.
        let mut bad_derived = derived_run_doc();
        bad_derived["run_id"] = json!("run_fake");
        assert!(automations_runs_from_doc(&json!({
            "contract": CONTRACT, "runs": [bad_derived]
        }))
        .expect("runs parses")
        .is_empty());
        assert!(automations_runs_from_doc(&json!({
            "contract": "other/v1", "runs": []
        }))
        .is_none());
        assert!(automations_runs_from_doc(&json!({"contract": CONTRACT})).is_none());
    }

    #[test]
    fn task_parser_keeps_unknown_schedule_types_verbatim() {
        let mut doc = task_doc();
        doc["schedule"] = json!({"type": "webhook", "token": "x"});
        let task = automations_task_from_doc(&doc).expect("task parses");
        assert_eq!(task.schedule.kind, "webhook");
        assert!(task.schedule.every_ms.is_none());
        assert_eq!(
            automations_schedule_summary(&task.schedule),
            "webhook (unsupported in v1)"
        );
    }

    #[test]
    fn schedule_summaries_render_known_kinds() {
        let interval = AutomationsSchedule {
            every_ms: Some(3_600_000.0),
            ..AutomationsSchedule::empty("interval")
        };
        assert_eq!(automations_schedule_summary(&interval), "every 1h");
        let fixed = AutomationsSchedule {
            time_of_day: Some("09:30".to_string()),
            weekdays: Some(vec![1.0, 2.0, 3.0, 4.0, 5.0]),
            time_zone: Some("Asia/Tokyo".to_string()),
            ..AutomationsSchedule::empty("fixed_time")
        };
        assert_eq!(
            automations_schedule_summary(&fixed),
            "Mon Tue Wed Thu Fri at 09:30 (Asia/Tokyo)"
        );
        let event = AutomationsSchedule {
            on: Some("pane.agent_status_changed".to_string()),
            filter: Some(
                [("agent".to_string(), "claude".to_string())]
                    .into_iter()
                    .collect(),
            ),
            ..AutomationsSchedule::empty("event")
        };
        assert_eq!(
            automations_schedule_summary(&event),
            "on pane.agent_status_changed agent=claude"
        );
        let invalid = AutomationsSchedule::empty("interval");
        assert_eq!(automations_schedule_summary(&invalid), "interval (invalid)");
    }

    #[test]
    fn capability_parses_the_v1_document() {
        let cap = automations_capability_from_doc(&capability_doc()).expect("capability parses");
        assert!(cap.commands.contains("list"));
        assert!(cap.commands.contains("runs"));
        assert!(cap.reserved_schedules.contains("webhook"));
        assert_eq!(cap.hook_events, vec!["pane.agent_status_changed"]);
    }

    #[test]
    fn capability_rejects_foreign_contracts() {
        assert!(automations_capability_from_doc(&json!({
            "contract": "herdr-plugins.inbox/v1"
        }))
        .is_none());
        // Contract prefix alone (no version suffix yet) still parses.
        assert!(automations_capability_from_doc(&json!({"contract": CONTRACT})).is_some());
        let no_commands = automations_capability_from_doc(&json!({
            "contract": CONTRACT, "commands": "list"
        }))
        .expect("prefix contract parses");
        assert!(no_commands.commands.is_empty());
        assert_eq!(supports(Some(Some(&no_commands)), "list"), Some(false));
    }

    #[test]
    fn mutation_gating_uses_the_local_allowlist_plus_advertised_commands() {
        let cap = automations_capability_from_doc(&capability_doc()).expect("capability parses");
        for command in AUTOMATIONS_MUTATION_COMMANDS {
            assert_eq!(supports_mutation(Some(Some(&cap)), command), Some(true));
        }
        // Non-allowlisted commands are never mutations even when
        // advertised: create/update stay out of scope and driver
        // commands are long-running executions.
        for command in [
            "create",
            "update",
            "fire",
            "tick",
            "watch",
            "schedule",
            "capability",
        ] {
            assert_eq!(supports_mutation(Some(Some(&cap)), command), Some(false));
        }
        // Allowlisted but unadvertised (older/partial build) → false.
        let partial = automations_capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": ["capability", "list", "get", "runs", "set-enabled"]
        }))
        .expect("partial parses");
        assert_eq!(
            supports_mutation(Some(Some(&partial)), "set-enabled"),
            Some(true)
        );
        assert_eq!(
            supports_mutation(Some(Some(&partial)), "run-now"),
            Some(false)
        );
        assert_eq!(
            supports_mutation(Some(Some(&partial)), "delete"),
            Some(false)
        );
        assert_eq!(
            supports_mutation(Some(Some(&partial)), "reconcile"),
            Some(false)
        );
        // Probe states mirror supports: undefined = probing.
        assert_eq!(supports_mutation(None, "delete"), None);
        assert_eq!(supports_mutation(Some(None), "delete"), Some(false));
    }

    #[test]
    fn capability_ok_gates_contract_and_required_commands() {
        let ok = capability_ok(&capability_doc()).expect("capabilityOk");
        assert_eq!(ok.0, CONTRACT);
        assert_eq!(ok.1, "0.7.0");
        assert!(capability_ok(
            &json!({"contract": "herdr-plugins.inbox/v1", "commands": ["list","get","runs"]})
        )
        .is_none());
        assert!(capability_ok(&json!({"contract": CONTRACT})).is_none());
        assert!(capability_ok(&json!({
            "contract": CONTRACT, "commands": ["list", "get"]
        }))
        .is_none());
    }

    #[test]
    fn error_classification_maps_boundary_codes() {
        for (code, reason) in [
            (
                "plugin_not_installed",
                AutomationsUnavailableReason::NotInstalled,
            ),
            ("plugin_disabled", AutomationsUnavailableReason::Disabled),
            (
                "plugin_incompatible",
                AutomationsUnavailableReason::Incompatible,
            ),
            (
                "plugin_unsupported_command",
                AutomationsUnavailableReason::Incompatible,
            ),
            (
                "plugin_bad_output",
                AutomationsUnavailableReason::Incompatible,
            ),
            (
                "plugin_host_unreachable",
                AutomationsUnavailableReason::Unreachable,
            ),
            ("connect_failed", AutomationsUnavailableReason::Unreachable),
            ("unreachable", AutomationsUnavailableReason::Unreachable),
            (
                "machine_unavailable",
                AutomationsUnavailableReason::Unreachable,
            ),
            ("task_not_found", AutomationsUnavailableReason::Error),
            ("socket_unavailable", AutomationsUnavailableReason::Error),
            ("boom", AutomationsUnavailableReason::Error),
        ] {
            let classified = classify_automations_error(code, "detail");
            assert_eq!(classified.reason, reason, "{code}");
        }
        // Detail carries the plugin message verbatim.
        let classified = classify_automations_error("plugin_not_installed", "no such plugin");
        assert_eq!(classified.detail, "no such plugin");
        assert_eq!(
            mutation_error_text(&classified),
            "not_installed — no such plugin"
        );
    }

    #[test]
    fn store_early_exits_clear_tasks_but_catch_retains_when_ready() {
        let mut store = AutomationsStore::new();
        let tasks = vec![automations_task_from_doc(&task_doc()).expect("task parses")];
        store.apply_ready("m1", CONTRACT.into(), "0.7.0".into(), tasks.clone());
        // Boundary early exit clears the list.
        store.apply_unavailable("m1", AutomationsUnavailableReason::NotInstalled, None);
        assert!(store.state("m1").expect("state").tasks.is_empty());
        // Catch path retains last-good tasks only when previously ready.
        store.apply_ready("m1", CONTRACT.into(), "0.7.0".into(), tasks.clone());
        store.apply_refresh_failed(
            "m1",
            &classify_automations_error("plugin_timeout", "timed out"),
        );
        let state = store.state("m1").expect("state");
        assert_eq!(state.tasks.len(), 1);
        // A never-ready machine gets empty tasks on catch.
        store.apply_refresh_failed(
            "m2",
            &classify_automations_error("plugin_timeout", "timed out"),
        );
        assert!(store.state("m2").expect("state").tasks.is_empty());
    }

    #[test]
    fn store_begin_refresh_dedups_and_resets_loading() {
        let mut store = AutomationsStore::new();
        assert!(store.begin_refresh("m1", 0));
        assert!(!store.begin_refresh("m1", 1));
        store.end_refresh("m1");
        assert!(store.begin_refresh("m1", 2));
        assert!(matches!(
            store.state("m1").and_then(|s| s.status.as_ref()),
            Some(AutomationsMachineStatus::Loading)
        ));
        store.end_refresh("m1");
        // Ready machines keep their tasks through a refresh start.
        let tasks = vec![automations_task_from_doc(&task_doc()).expect("task parses")];
        store.apply_ready("m1", CONTRACT.into(), "0.7.0".into(), tasks.clone());
        assert!(store.begin_refresh("m1", 3));
        assert_eq!(store.state("m1").expect("state").tasks.len(), 1);
        store.end_refresh("m1");
    }

    #[test]
    fn store_capability_probe_cache_ttls() {
        let mut store = AutomationsStore::new();
        let cap = automations_capability_from_doc(&capability_doc()).expect("parses");
        store.cache_capability("m1", Some(cap.clone()), 1_000);
        assert_eq!(
            store.cached_capability("m1", 2_000),
            Some(Some(cap.clone()))
        );
        assert_eq!(
            store.cached_capability("m1", 30_999),
            Some(Some(cap.clone()))
        );
        assert_eq!(store.cached_capability("m1", 31_000), None);
        store.cache_capability("m2", None, 1_000);
        assert_eq!(store.cached_capability("m2", 10_999), Some(None));
        assert_eq!(store.cached_capability("m2", 11_000), None);
        assert!(store.begin_capability_probe("m3"));
        assert!(!store.begin_capability_probe("m3"));
        store.end_capability_probe("m3");
        assert!(store.begin_capability_probe("m3"));
        store.end_capability_probe("m3");
    }

    #[test]
    fn store_prune_drops_unknown_machines() {
        let mut store = AutomationsStore::new();
        let tasks = vec![automations_task_from_doc(&task_doc()).expect("task parses")];
        store.apply_ready("m1", CONTRACT.into(), "0.7.0".into(), tasks);
        store.begin_refresh("m2", 0);
        let keep: HashSet<String> = ["m1".to_string()].into_iter().collect();
        store.prune(&keep);
        assert!(store.state("m2").is_none());
        assert!(store.state("m1").is_some());
    }

    #[test]
    fn dialog_probe_lookup_and_gates() {
        let mut dialog = AutomationsDialog::new("local");
        assert_eq!(dialog.capability_lookup(), None);
        assert!(!dialog.actions_visible());
        assert!(!dialog.can_reconcile());
        dialog.capability = AutomationsCapabilityProbe::Failed;
        assert_eq!(dialog.capability_lookup(), Some(None));
        assert!(!dialog.actions_visible());
        dialog.capability = AutomationsCapabilityProbe::Ready(
            Box::new(automations_capability_from_doc(&capability_doc()).expect("parses")),
        );
        assert!(dialog.actions_visible());
        assert!(dialog.can_reconcile());
    }

    #[test]
    fn pending_copy_matches_the_ts_phrasing() {
        let mut dialog = AutomationsDialog::new("local");
        dialog.pending = Some(PendingAutomation {
            kind: PendingAutomationKind::RunNow,
            task_id: "task_01J".into(),
            name: "nightly review".into(),
            destination: "pane w1:t1:p1".into(),
        });
        let (title, description, confirm) = dialog.pending_copy().expect("copy");
        assert_eq!(title, "Run task now?");
        assert_eq!(confirm, "Run now");
        assert!(description.contains("nightly review"));
        assert!(description.contains("pane w1:t1:p1"));
        dialog.pending = Some(PendingAutomation {
            kind: PendingAutomationKind::Delete,
            task_id: "task_01J".into(),
            name: "nightly review".into(),
            destination: String::new(),
        });
        let (title, _, confirm) = dialog.pending_copy().expect("copy");
        assert_eq!(title, "Delete task?");
        assert_eq!(confirm, "Delete");
        assert!(dialog.pending_copy().is_some());
        dialog.pending = None;
        assert!(dialog.pending_copy().is_none());
    }

    #[test]
    fn destination_summary_renders_pane_and_launch() {
        let task = automations_task_from_doc(&task_doc()).expect("task parses");
        assert_eq!(destination_summary(&task), "pane w1:t1:p1");
        let mut launch = task_doc();
        launch["destination"] = json!({
            "kind": "launch", "agent": "claude", "pane_id": null,
            "surface": {"new_workspace": true}, "via": "spawn"
        });
        let launch_task = automations_task_from_doc(&launch).expect("task parses");
        assert_eq!(
            launch_task.destination.surface.as_deref(),
            Some("new workspace")
        );
        assert_eq!(destination_summary(&launch_task), "claude → new workspace");
    }
}
