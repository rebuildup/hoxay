//! Projects plugin surface state (issue #253; CPUI leg of issue
//! #939) — the Rust port of `src/shell/plugins/code/projectScripts.ts`, the
//! ADR-0011/0014 consumer of the `rebuildup.projects` plugin
//! (`herdr-plugins.projects/v1` pinned at
//! rebuildup/hoxay-plugins@2dcb2abf, schema v2 run records +
//! shell-family fields — ADR-0015/0019/0020;
//! docs/migration/contracts/plugin/projects.md).
//!
//! Semantics ported one-to-one:
//!
//! - `plugin_call` carries only the TOP-LEVEL command word (`list`,
//!   `scripts`); subcommands travel as argv (`scripts list <target>`
//!   → command "scripts", args ["list", target]). `capability.commands`
//!   advertises top-level words and `mutation_commands` carries
//!   command+subcommand pairs ("scripts run", "scripts stop"), so
//!   gating maps pairs, never bare words.
//! - `scripts results`/`logs` lazily re-scan owned pane scrollback
//!   for the `__HERDR_DONE_<run-id>__=<code>` receipt (upstream #68,
//!   ADR-0019) and may finalize a `running` record to
//!   `success`/`failed` on refresh — the client renders whatever the
//!   plugin returns and never upgrades a record itself.
//! - Honest-state rules (ADR-0014/0015/0019): `running` does NOT mean
//!   the process is alive; `stopping`/`stop_unconfirmed` are in-flight
//!   stop confirmation states, never terminal success or plain
//!   failure; `stale_pane` outcomes mean ownership re-validation
//!   failed and no pane was touched; `runOn*` flags are inert
//!   metadata (hoxay-plugins#60) — no upstream execution mapping.
//! - Multi-repo `scripts run` without `--repo` fails `repo_ambiguous`;
//!   the repo selector is explicit and nothing is auto-picked. The
//!   contract error's `fields.repos` (issue #257) supplies candidates
//!   on new plugin revisions; older revisions fall back to the
//!   project list's registered members.
//! - `--shell` is emitted only for an explicit `sh|cmd|powershell` —
//!   `auto`/absent omits the flag so the plugin's detection chain
//!   (and `shell_source` recording) applies. `shell_unknown`/
//!   `not_a_shell`/`invalid_shell` abort BEFORE injection and persist
//!   no run record — plugin errors, never run failures.
//!
//! Like the sibling stores this module is pure state: document
//! parsing, gating verdicts, argv builders and the capability probe
//! cache. Frame issuance and `rpc_result` correlation live in the
//! view layer.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::plugin_boundary_reason;

pub const PROJECTS_PLUGIN_ID: &str = "rebuildup.projects";
pub const PROJECTS_CONTRACT_PREFIX: &str = "herdr-plugins.projects/";
/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` — the
/// `projectScriptsCapability` probe cache lifetimes.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;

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

fn bool_opt(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool) == Some(true)
}

fn num_opt(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

/* ------------------------------ errors -------------------------------- */

/// `ProjectsUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl ProjectsUnavailableReason {
    /// The TS string-union word.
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

/// `ProjectsError` — classified failure for any projects-plugin
/// call. `Unavailable` is a boundary failure (plugin
/// missing/disabled/foreign contract); `Plugin` preserves the
/// plugin's `error.kind` verbatim so `repo_ambiguous`,
/// `unknown_script`, `run_not_found`, git kinds etc. stay distinct.
/// `fields` carries the bounded contract extras forwarded by the
/// bridge in `ApiError.fields` (issue #257) — verbatim or absent.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjectsError {
    Unavailable {
        reason: ProjectsUnavailableReason,
        detail: String,
    },
    Plugin {
        code: String,
        detail: String,
        fields: Option<Value>,
    },
}

/// `PROJECTS_ERROR_KINDS` — plugin `error.kind` values from the
/// projects-v1 contract (registry, script resolution, runner,
/// shell-family resolution, git passthrough).
const PROJECTS_ERROR_KINDS: [&str; 25] = [
    "project_not_found",
    "project_exists",
    "repo_already_registered",
    "repo_not_found",
    "invalid_project_id",
    "settings_key_not_allowed",
    "t3json_invalid",
    "invalid_script_list",
    "unknown_script",
    "ambiguous_script",
    "no_repos",
    "repo_ambiguous",
    "ambiguous_run",
    "run_not_found",
    "no_running_runs",
    "script_run_error",
    "shell_unknown",
    "not_a_shell",
    "invalid_shell",
    "not_a_repo",
    "bare_repo",
    "git_missing",
    "timeout",
    "git_error",
    "usage",
];

/// `classifyProjectScriptsError` — boundary codes map to
/// `unavailable` reasons; every known plugin kind keeps its code;
/// unknown codes degrade to `plugin_error` rather than collapsing
/// into a fake success.
pub fn classify_project_scripts_error(
    code: &str,
    detail: &str,
    fields: Option<&Value>,
) -> ProjectsError {
    let fields = fields.filter(|f| f.is_object()).cloned();
    if let Some(boundary) = plugin_boundary_reason(code) {
        let reason = match boundary {
            crate::inbox::PluginBoundaryReason::NotInstalled => {
                ProjectsUnavailableReason::NotInstalled
            }
            crate::inbox::PluginBoundaryReason::Disabled => ProjectsUnavailableReason::Disabled,
            crate::inbox::PluginBoundaryReason::Incompatible => {
                ProjectsUnavailableReason::Incompatible
            }
            crate::inbox::PluginBoundaryReason::Unreachable => {
                ProjectsUnavailableReason::Unreachable
            }
        };
        return ProjectsError::Unavailable {
            reason,
            detail: detail.to_string(),
        };
    }
    let code = if PROJECTS_ERROR_KINDS.contains(&code) {
        code.to_string()
    } else {
        "plugin_error".to_string()
    };
    ProjectsError::Plugin {
        code,
        detail: detail.to_string(),
        fields,
    }
}

/* ------------------------- surface error text ------------------------ */

/// `UNAVAILABLE_LABELS` — `ProjectScriptsSurface.tsx`'s
/// unavailable-reason labels (distinct wording from the projects
/// registry surface).
fn unavailable_label(reason: ProjectsUnavailableReason) -> &'static str {
    match reason {
        ProjectsUnavailableReason::NotInstalled => "projects plugin not installed",
        ProjectsUnavailableReason::Disabled => "projects plugin disabled",
        ProjectsUnavailableReason::Incompatible => "projects contract incompatible",
        ProjectsUnavailableReason::Unreachable => "projects host unreachable",
        ProjectsUnavailableReason::Error => "projects unavailable",
    }
}

/// `PLUGIN_ERROR_LABELS` — `ProjectScriptsSurface.tsx`'s
/// plugin-error labels (distinct wording from the projects registry
/// surface).
fn plugin_error_label(code: &str) -> String {
    let label = match code {
        "project_not_found" => "project not found",
        "project_exists" => "project id already exists",
        "repo_already_registered" => {
            "repo already registered to another project"
        }
        "repo_not_found" => "repo not found",
        "invalid_project_id" => "invalid project id",
        "settings_key_not_allowed" => "settings key not allowed",
        "t3json_invalid" => "invalid t3.json",
        "invalid_script_list" => "invalid script list",
        "unknown_script" => "unknown script",
        "ambiguous_script" => "ambiguous script name",
        "no_repos" => "project has no repos",
        "repo_ambiguous" => "repo required — pick one explicitly",
        "ambiguous_run" => "ambiguous run id",
        "run_not_found" => "run not found",
        "no_running_runs" => "no running runs",
        "script_run_error" => "script run error",
        "shell_unknown" => {
            "detected shell is not supported (fish/nu/…) — pick a shell explicitly"
        }
        "not_a_shell" => {
            "pane is not running a supported shell — pick a shell explicitly"
        }
        "invalid_shell" => "invalid --shell value",
        "not_a_repo" => "not a git repository",
        "bare_repo" => "bare repository (no work tree)",
        "git_missing" => "git not found on the host",
        "timeout" => "git command timed out",
        "git_error" => "git error",
        "usage" => "invalid arguments",
        "plugin_error" => "projects plugin error",
        _ => return format!("projects error ({code})"),
    };
    label.to_string()
}

/// `projectsErrorText` — one-line classified reason for a failed
/// projects call: `"{unavailable label}"` or
/// `"{plugin label}[ — detail]"`. The TS surface does NOT append
/// `detail` for unavailable reasons (label table covers it).
pub fn scripts_error_text(error: &ProjectsError) -> String {
    match error {
        ProjectsError::Unavailable { reason, .. } => {
            unavailable_label(*reason).to_string()
        }
        ProjectsError::Plugin { code, detail, .. } => {
            let mut base = plugin_error_label(code);
            if !detail.is_empty() {
                base.push_str(&format!(" — {detail}"));
            }
            base
        }
    }
}

/// `repoAmbiguousRepoRoots` — repo roots a `repo_ambiguous` contract
/// error carries in `fields.repos` (issue #257). `None` when the
/// error has no usable `repos` list — older plugin revisions emit
/// kind+message only, so callers keep their `list`-derived candidates
/// as the fallback.
pub fn repo_ambiguous_repo_roots(fields: Option<&Value>) -> Option<Vec<String>> {
    let repos = fields?.get("repos")?.as_array()?;
    let roots: Vec<String> = repos
        .iter()
        .filter_map(|r| r.as_str())
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .collect();
    if roots.is_empty() {
        None
    } else {
        Some(roots)
    }
}

/* ------------------------------ capability ---------------------------- */

/// `ProjectsCapability` — per-host capability probe (`capability`
/// command). `commands` carries top-level words only (`list`,
/// `scripts`, …); `mutation_commands` carries command+subcommand
/// pairs (`"scripts run"`, `"scripts stop"`). `contract_ok` is false
/// for a foreign/missing contract.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub read_only: bool,
}

/// Contract guard shared by every document parser: foreign contracts
/// reject.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(PROJECTS_CONTRACT_PREFIX),
    }
}

/// `projectsCapabilityFromDoc` — normalize a `capability` document;
/// `None` when the contract is foreign.
pub fn projects_capability_from_doc(doc: &Value) -> Option<ProjectsCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(PROJECTS_CONTRACT_PREFIX) {
        return None;
    }
    Some(ProjectsCapability {
        contract_ok: true,
        contract: contract.to_string(),
        commands: s_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: s_vec(doc.get("mutation_commands")).into_iter().collect(),
        read_only: bool_opt(doc.get("read_only")),
    })
}

/// `projectScriptsCapability` — the module-level probe cache
/// (`capabilityCache`/`capabilityInflight`): 30 s ok / 10 s err TTL
/// plus inflight dedup. The TS returns a shared promise; the Rust
/// port exposes the cache transitions and lets the caller issue the
/// RPC.
#[derive(Debug, Default)]
pub struct ProjectsCapabilityCache {
    cache: HashMap<String, (Option<ProjectsCapability>, u64)>,
    inflight: HashSet<String>,
}

impl ProjectsCapabilityCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// A cached probe verdict still inside its TTL —
    /// `Some(Some)` ok doc, `Some(None)` cached failure, `None` =
    /// probe/expired.
    pub fn cached(&self, machine: &str, now_ms: u64) -> Option<Option<ProjectsCapability>> {
        let (cap, at) = self.cache.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        (now_ms.saturating_sub(*at) < ttl).then(|| cap.clone())
    }

    /// Begin a `capability` probe — `false` when one is already in
    /// flight (the TS `capabilityInflight` dedup).
    pub fn begin_probe(&mut self, machine: &str) -> bool {
        self.inflight.insert(machine.to_string())
    }

    /// Probe settled — release the inflight slot.
    pub fn end_probe(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    /// Cache a probe verdict with its fetch timestamp.
    pub fn cache(&mut self, machine: &str, cap: Option<ProjectsCapability>, now_ms: u64) {
        self.cache.insert(machine.to_string(), (cap, now_ms));
    }

    /// Drop machines that left the machine list.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.cache.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
    }
}

/* ------------------------- project list (picker) ---------------------- */

/// `ProjectRepoRef` — one registered repo membership as reported by
/// `list`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectRepoRef {
    pub root: String,
    pub remote: Option<String>,
}

/// `ProjectSummary` — registry `Project` projection for the picker
/// (additive fields ignored).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectSummary {
    pub id: String,
    pub title: String,
    pub repos: Vec<ProjectRepoRef>,
    pub pinned: bool,
    pub archived: bool,
}

/// `ProjectsListResult`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectsListResult {
    pub projects: Vec<ProjectSummary>,
    pub generated_at: Option<String>,
}

fn project_summary_from_doc(raw: &Value) -> Option<ProjectSummary> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    if id.is_empty() {
        return None;
    }
    let repos = raw
        .get("repos")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|r| is_record(r))
                .filter_map(|repo| {
                    let root = s(repo.get("root"))?;
                    if root.is_empty() {
                        return None;
                    }
                    Some(ProjectRepoRef {
                        root,
                        remote: s(repo.get("remote")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(ProjectSummary {
        id: id.clone(),
        title: s(raw.get("title")).unwrap_or(id),
        repos,
        pinned: bool_opt(raw.get("pinned")),
        archived: bool_opt(raw.get("archived")),
    })
}

/// `projectsListFromDoc` — defensive projection of the `list`
/// document (non-archived unless --all). `None` on foreign/malformed
/// docs.
pub fn projects_list_from_doc(doc: &Value) -> Option<ProjectsListResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if let Some(command) = doc.get("command").and_then(Value::as_str) {
        if command != "list" {
            return None;
        }
    }
    let raw_projects = doc.get("projects")?.as_array()?;
    let projects = raw_projects
        .iter()
        .filter_map(project_summary_from_doc)
        .collect();
    Some(ProjectsListResult {
        projects,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectsListArgs` — pure argv for the project `list` command
/// (`list [--all]`).
pub fn projects_list_args(all: bool) -> Vec<String> {
    if all {
        vec!["--all".to_string()]
    } else {
        Vec::new()
    }
}

/* ------------------------------- scripts -------------------------------- */

/// `ProjectScript` — a resolved script definition. Optional upstream
/// fields are omitted (not nulled) when the source layer does not
/// carry them; `source` reports the resolution layer
/// (`override`/`env-default`/`t3.json`/`builtin`). `run_on_*` flags are
/// inert metadata — no upstream execution mapping exists
/// (hoxay-plugins#60).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectScript {
    pub id: String,
    pub name: String,
    pub command: String,
    pub icon: Option<String>,
    pub run_on_worktree_create: bool,
    pub run_on_settle: bool,
    pub stop_on_settle: bool,
    /// t3.json `async` flag — display metadata only.
    pub async_run: bool,
    pub preview_url: Option<String>,
    pub auto_open_preview: bool,
    pub source: String,
}

fn project_script_from_doc(raw: &Value) -> Option<ProjectScript> {
    if !is_record(raw) {
        return None;
    }
    let name = s(raw.get("name"))?;
    let command = s(raw.get("command"))?;
    if name.is_empty() || command.is_empty() {
        return None;
    }
    Some(ProjectScript {
        id: s(raw.get("id")).unwrap_or_else(|| name.clone()),
        name,
        command,
        icon: s(raw.get("icon")),
        run_on_worktree_create: bool_opt(raw.get("runOnWorktreeCreate")),
        run_on_settle: bool_opt(raw.get("runOnSettle")),
        stop_on_settle: bool_opt(raw.get("stopOnSettle")),
        async_run: bool_opt(raw.get("async")),
        preview_url: s(raw.get("previewUrl")),
        auto_open_preview: bool_opt(raw.get("autoOpenPreview")),
        source: s(raw.get("source")).unwrap_or_default(),
    })
}

/// `ProjectScriptsListResult` — `project_id` is `None` for a bare
/// repo path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectScriptsListResult {
    pub project_id: Option<String>,
    pub repo_root: Option<String>,
    pub scripts: Vec<ProjectScript>,
    pub generated_at: Option<String>,
}

/// `projectScriptsListFromDoc` — `scripts list` document parser.
pub fn project_scripts_list_from_doc(doc: &Value) -> Option<ProjectScriptsListResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts list") {
        return None;
    }
    let raw_scripts = doc.get("scripts")?.as_array()?;
    let scripts = raw_scripts
        .iter()
        .filter_map(project_script_from_doc)
        .collect();
    Some(ProjectScriptsListResult {
        project_id: s(doc.get("project_id")),
        repo_root: s(doc.get("repo_root")),
        scripts,
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------------ script runs ----------------------------- */

/// `ScriptRunResult` — `running | stopping | stop_unconfirmed |
/// success | failed | stopped | unknown`; unknown future values pass
/// through verbatim (same tolerance as the TS string union).
pub type ScriptRunResult = String;

/// `SCRIPT_RUN_ACTIVE_RESULTS` — active results that
/// `scripts stop`/`results` still reconcile (schema v2).
pub const SCRIPT_RUN_ACTIVE_RESULTS: [&str; 3] = ["running", "stopping", "stop_unconfirmed"];

/// `isActiveScriptRunResult` — true while a run record is still in
/// the active (reconcilable) set.
pub fn is_active_script_run_result(result: &str) -> bool {
    SCRIPT_RUN_ACTIVE_RESULTS.contains(&result)
}

/// `ScriptRunScriptRef`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptRunScriptRef {
    pub id: Option<String>,
    pub name: Option<String>,
    pub command: Option<String>,
    pub source: Option<String>,
}

/// `ScriptRunRepoRef`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptRunRepoRef {
    pub root: Option<String>,
    pub remote: Option<String>,
}

/// `ScriptRun` — persisted run record. Displayed exactly as returned
/// — `running` does not assert liveness and `unknown` is an honest
/// "pane vanished", never upgraded to `success`. Schema v2 ownership
/// fields (`host`/`session_key`/`stop_requested_at`) and the #67
/// shell fields (`shell_family`/`shell_source`) stay `None` on
/// pre-v2/pre-#67 records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptRun {
    pub run_id: String,
    pub project_id: Option<String>,
    pub script: Option<ScriptRunScriptRef>,
    pub repo: Option<ScriptRunRepoRef>,
    pub pane_id: Option<String>,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub cwd: Option<String>,
    pub command_line: Option<String>,
    pub script_path: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub exit_code: Option<f64>,
    pub result: ScriptRunResult,
    pub host: Option<String>,
    pub session_key: Option<String>,
    pub stop_requested_at: Option<String>,
    pub shell_family: Option<String>,
    pub shell_source: Option<String>,
    pub log_path: Option<String>,
    pub error: Option<String>,
}

fn script_run_script_from_doc(raw: Option<&Value>) -> Option<ScriptRunScriptRef> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    Some(ScriptRunScriptRef {
        id: s(raw.get("id")),
        name: s(raw.get("name")),
        command: s(raw.get("command")),
        source: s(raw.get("source")),
    })
}

fn script_run_repo_from_doc(raw: Option<&Value>) -> Option<ScriptRunRepoRef> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    Some(ScriptRunRepoRef {
        root: s(raw.get("root")),
        remote: s(raw.get("remote")),
    })
}

/// `scriptRunFromDoc` — defensive projection of one `ScriptRun`
/// record.
pub fn script_run_from_doc(raw: &Value) -> Option<ScriptRun> {
    if !is_record(raw) {
        return None;
    }
    let run_id = s(raw.get("run_id"))?;
    if run_id.is_empty() {
        return None;
    }
    Some(ScriptRun {
        run_id,
        project_id: s(raw.get("project_id")),
        script: script_run_script_from_doc(raw.get("script")),
        repo: script_run_repo_from_doc(raw.get("repo")),
        pane_id: s(raw.get("pane_id")),
        workspace_id: s(raw.get("workspace_id")),
        tab_id: s(raw.get("tab_id")),
        cwd: s(raw.get("cwd")),
        command_line: s(raw.get("command_line")),
        script_path: s(raw.get("script_path")),
        started_at: s(raw.get("started_at")),
        finished_at: s(raw.get("finished_at")),
        exit_code: num_opt(raw.get("exit_code")),
        result: s(raw.get("result")).unwrap_or_else(|| "unknown".to_string()),
        host: s(raw.get("host")),
        session_key: s(raw.get("session_key")),
        stop_requested_at: s(raw.get("stop_requested_at")),
        shell_family: s(raw.get("shell_family")),
        shell_source: s(raw.get("shell_source")),
        log_path: s(raw.get("log_path")),
        error: s(raw.get("error")),
    })
}

/// `ScriptRunOutcome` — `run` + `action`
/// (`stopped | already_finished | pane_gone | stale_pane |
/// stop_unconfirmed`; schema v2). `stale_pane` means ownership
/// re-validation failed — zero pane side effects;
/// `stop_unconfirmed` means the stop was requested but exit stayed
/// unproven.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptRunOutcome {
    pub run: ScriptRun,
    pub action: String,
}

/// `ScriptRunDoc`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptRunDoc {
    pub run: Option<ScriptRun>,
    pub generated_at: Option<String>,
}

/// `ScriptStopResult`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptStopResult {
    pub outcomes: Vec<ScriptRunOutcome>,
    pub generated_at: Option<String>,
}

/// `ScriptResultsResult`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptResultsResult {
    pub project_id: Option<String>,
    pub runs: Vec<ScriptRun>,
    pub generated_at: Option<String>,
}

/// `ScriptLogsResult` — bounded log tail (`log` may be null).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptLogsResult {
    pub run_id: String,
    pub run: Option<ScriptRun>,
    pub log_path: Option<String>,
    pub log: Option<String>,
    pub generated_at: Option<String>,
}

fn bad_output(command: &str) -> String {
    format!("projects plugin returned an unrecognized {command} document")
}

/// `scriptRunResultFromDoc` — `scripts run` document parser.
pub fn script_run_result_from_doc(doc: &Value) -> Option<ScriptRunDoc> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts run") {
        return None;
    }
    let run = script_run_from_doc(doc.get("run")?)?;
    Some(ScriptRunDoc {
        run: Some(run),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `scriptStopFromDoc` — `scripts stop` document parser.
pub fn script_stop_from_doc(doc: &Value) -> Option<ScriptStopResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts stop") {
        return None;
    }
    let raw_outcomes = doc.get("outcomes")?.as_array()?;
    let outcomes = raw_outcomes
        .iter()
        .filter(|o| is_record(o))
        .filter_map(|raw| {
            let run = script_run_from_doc(raw.get("run")?)?;
            Some(ScriptRunOutcome {
                run,
                action: s(raw.get("action")).unwrap_or_default(),
            })
        })
        .collect();
    Some(ScriptStopResult {
        outcomes,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `scriptResultsFromDoc` — `scripts results` document parser.
pub fn script_results_from_doc(doc: &Value) -> Option<ScriptResultsResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts results") {
        return None;
    }
    let raw_runs = doc.get("runs")?.as_array()?;
    let runs = raw_runs.iter().filter_map(script_run_from_doc).collect();
    Some(ScriptResultsResult {
        project_id: s(doc.get("project_id")),
        runs,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `scriptLogsFromDoc` — `scripts logs` document parser.
pub fn script_logs_from_doc(doc: &Value) -> Option<ScriptLogsResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts logs") {
        return None;
    }
    let run_id = s(doc.get("run_id"))?;
    if run_id.is_empty() {
        return None;
    }
    Some(ScriptLogsResult {
        run_id,
        run: doc.get("run").and_then(script_run_from_doc),
        log_path: s(doc.get("log_path")),
        log: doc.get("log").and_then(Value::as_str).map(str::to_string),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------- argv builders (pure) ------------------------ */

/// `projectScriptsListArgs` — `list <target> [--repo PATH]`; `--repo`
/// is only sent for multi-repo projects (the contract defaults to the
/// first registered repo for `scripts list`).
pub fn project_scripts_list_args(target: &str, repo: Option<&str>) -> Vec<String> {
    let mut args = vec!["list".to_string(), target.to_string()];
    let repo = repo.map(str::trim).unwrap_or("");
    if !repo.is_empty() {
        args.push("--repo".to_string());
        args.push(repo.to_string());
    }
    args
}

/// `ProjectScriptShell` — `auto | sh | cmd | powershell`.
pub type ProjectScriptShell = String;

/// `projectScriptsRunArgs` — `run <project> <name> [--repo PATH]
/// [--shell FAMILY]`. `--shell` is emitted only for an explicit
/// family: `auto` (or absent) is the contract default, so it is
/// omitted rather than sent as a no-op flag.
pub fn project_scripts_run_args(
    project_id: &str,
    name: &str,
    repo: Option<&str>,
    shell: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["run".to_string(), project_id.to_string(), name.to_string()];
    let repo = repo.map(str::trim).unwrap_or("");
    if !repo.is_empty() {
        args.push("--repo".to_string());
        args.push(repo.to_string());
    }
    if let Some(shell) = shell {
        if !shell.is_empty() && shell != "auto" {
            args.push("--shell".to_string());
            args.push(shell.to_string());
        }
    }
    args
}

/// `projectScriptsStopArgs` — `stop <target>`.
pub fn project_scripts_stop_args(target: &str) -> Vec<String> {
    vec!["stop".to_string(), target.to_string()]
}

/// `projectScriptsResultsArgs` — `results [project]`.
pub fn project_scripts_results_args(project_id: Option<&str>) -> Vec<String> {
    let id = project_id.map(str::trim).unwrap_or("");
    if id.is_empty() {
        vec!["results".to_string()]
    } else {
        vec!["results".to_string(), id.to_string()]
    }
}

/// `projectScriptsLogsArgs` — `logs <run-id>`.
pub fn project_scripts_logs_args(run_id: &str) -> Vec<String> {
    vec!["logs".to_string(), run_id.to_string()]
}

/// `badOutput(command)` — the TS parse-miss error text; the view
/// layer classifies it as `plugin_bad_output` (→ `incompatible`).
pub fn bad_output_error(command: &str) -> String {
    bad_output(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn capability_parses_commands_and_mutation_pairs() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "commands": ["list", "scripts"],
            "mutation_commands": ["scripts run", "scripts stop"],
            "read_only": false,
        });
        let cap = projects_capability_from_doc(&doc).unwrap();
        assert!(cap.contract_ok);
        assert!(cap.commands.contains("scripts"));
        assert!(cap.mutation_commands.contains("scripts run"));
        assert!(!cap.read_only);
    }

    #[test]
    fn capability_rejects_foreign_contract() {
        let doc = json!({"contract": "herdr-plugins.other/v1", "commands": ["list"]});
        assert!(projects_capability_from_doc(&doc).is_none());
    }

    #[test]
    fn classify_maps_boundary_and_plugin_kinds() {
        let e = classify_project_scripts_error("plugin_not_installed", "nope", None);
        assert!(matches!(
            e,
            ProjectsError::Unavailable {
                reason: ProjectsUnavailableReason::NotInstalled,
                ..
            }
        ));
        let e = classify_project_scripts_error("repo_ambiguous", "pick one", None);
        match e {
            ProjectsError::Plugin { code, .. } => assert_eq!(code, "repo_ambiguous"),
            _ => panic!("expected plugin error"),
        }
        let e = classify_project_scripts_error("something_new", "?", None);
        match e {
            ProjectsError::Plugin { code, .. } => assert_eq!(code, "plugin_error"),
            _ => panic!("expected plugin_error"),
        }
    }

    #[test]
    fn run_args_omit_auto_shell_and_empty_repo() {
        assert_eq!(
            project_scripts_run_args("p1", "build", Some("  "), Some("auto")),
            vec!["run", "p1", "build"]
        );
        assert_eq!(
            project_scripts_run_args("p1", "build", Some("/repo"), Some("sh")),
            vec!["run", "p1", "build", "--repo", "/repo", "--shell", "sh"]
        );
    }

    #[test]
    fn script_run_parses_v2_fields() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts results",
            "runs": [{
                "run_id": "r1",
                "result": "stopping",
                "exit_code": null,
                "host": "local",
                "session_key": "s1",
                "stop_requested_at": "2026-01-01T00:00:00Z",
                "shell_family": "sh",
                "shell_source": "flag",
                "script": {"id": "s", "name": "build"},
            }],
            "generated_at": null,
        });
        let res = script_results_from_doc(&doc).unwrap();
        assert_eq!(res.runs.len(), 1);
        let run = &res.runs[0];
        assert_eq!(run.result, "stopping");
        assert!(is_active_script_run_result(&run.result));
        assert_eq!(run.shell_family.as_deref(), Some("sh"));
        assert_eq!(run.script.as_ref().unwrap().name.as_deref(), Some("build"));
    }

    #[test]
    fn repo_ambiguous_roots_reads_fields() {
        let fields = json!({"repos": ["/a", "", 3, "/b"]});
        assert_eq!(
            repo_ambiguous_repo_roots(Some(&fields)),
            Some(vec!["/a".to_string(), "/b".to_string()])
        );
        assert_eq!(repo_ambiguous_repo_roots(None), None);
        assert_eq!(repo_ambiguous_repo_roots(Some(&json!({}))), None);
    }
}
