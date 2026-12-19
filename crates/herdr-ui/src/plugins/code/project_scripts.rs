//! Project Scripts surface state layer — Rust port of
//! `src/shell/plugins/code/projectScripts.ts` (issues #253/#716).
//!
//! `rebuildup.projects` on the host owns the project registry and
//! script run records through the `herdr-plugins.projects/v1`
//! contract — the SAME plugin and contract as the registry surface
//! (`projects.rs`), so the capability type, probe document parser,
//! boundary classification and [`ProjectsStore`] are shared. What
//! differs is the command set: `plugin_call` carries the TOP-LEVEL
//! command word (`list`, `scripts`); subcommands travel as argv —
//! `scripts list <target>` is command `"scripts"` with args
//! `["list", target]`. `capability.commands` advertises top-level
//! words and `mutation_commands` carries the command+subcommand pair
//! (`"scripts run"`, `"scripts stop"`), so gating maps pairs, never
//! bare words.
//!
//! `scripts results`/`logs` lazily re-scan owned pane scrollback for
//! the `__HERDR_DONE_<run-id>__=<code>` receipt and may finalize a
//! `running` record — the client renders whatever the plugin returns
//! and never upgrades a record itself.
//!
//! Honest-state rules (ADR-0014/0015/0019): `running` does NOT mean
//! the process is alive; `stopping`/`stop_unconfirmed` are in-flight
//! stop confirmation states, never terminal; `stale_pane` outcomes
//! mean ownership re-validation failed and no pane was touched;
//! `runOn*` flags are inert metadata with no upstream execution
//! mapping (hoxay-plugins#60) — shown "not wired", never as live
//! triggers.

use serde_json::Value;

use crate::git::plugin_boundary_reason;
use crate::projects::ProjectsUnavailableReason;

pub use crate::projects::{
    projects_capability_from_doc as capability_from_doc,
    supports as capability_supports,
    supports_mutation as capability_supports_mutation,
    unavailable_label, ProjectsCapability, PROJECTS_CONTRACT_PREFIX,
    PROJECTS_PLUGIN_ID,
};

/* ------------------------- error classification ----------------------- */

/// Contract `error.kind` values from the projects-v1 contract — the
/// scripts surface's set (the registry-only `pane_not_found`/
/// `no_pane_cwd` kinds are absent here exactly like the TS).
const PROJECT_SCRIPTS_ERROR_KINDS: &[&str] = &[
    // Registry.
    "project_not_found",
    "project_exists",
    "repo_already_registered",
    "repo_not_found",
    "invalid_project_id",
    "settings_key_not_allowed",
    "t3json_invalid",
    "invalid_script_list",
    // Script resolution.
    "unknown_script",
    "ambiguous_script",
    "no_repos",
    "repo_ambiguous",
    // Script runner.
    "ambiguous_run",
    "run_not_found",
    "no_running_runs",
    "script_run_error",
    // Shell-family resolution (#67, ADR-0020).
    "shell_unknown",
    "not_a_shell",
    "invalid_shell",
    // Git passthrough kinds.
    "not_a_repo",
    "bare_repo",
    "git_missing",
    "timeout",
    "git_error",
    "usage",
];

/// `ProjectsError` — boundary unavailability or a plugin-side error
/// preserving the contract `error.kind` verbatim (`repo_ambiguous`,
/// `unknown_script`, `run_not_found`, git kinds, … stay distinct).
#[derive(Debug, Clone, PartialEq)]
pub enum ClassifiedScriptsError {
    Unavailable {
        reason: ProjectsUnavailableReason,
        detail: String,
    },
    Plugin {
        code: String,
        detail: String,
        /// Bridge error extras (`ApiError.fields`) — `repos` on
        /// `repo_ambiguous` (issue #257) stays verbatim.
        fields: Option<Value>,
    },
}

/// `classifyProjectScriptsError` — boundary codes map to
/// `unavailable` reasons; every known plugin kind keeps its code;
/// unknown codes degrade to `plugin_error`.
pub fn classify_project_scripts_error(
    code: &str,
    detail: &str,
    fields: Option<&Value>,
) -> ClassifiedScriptsError {
    if let Some(boundary) = plugin_boundary_reason(code) {
        let reason = match boundary {
            crate::git::PluginBoundaryReason::NotInstalled => {
                ProjectsUnavailableReason::NotInstalled
            }
            crate::git::PluginBoundaryReason::Disabled => {
                ProjectsUnavailableReason::Disabled
            }
            crate::git::PluginBoundaryReason::Incompatible => {
                ProjectsUnavailableReason::Incompatible
            }
            crate::git::PluginBoundaryReason::Unreachable => {
                ProjectsUnavailableReason::Unreachable
            }
        };
        return ClassifiedScriptsError::Unavailable {
            reason,
            detail: detail.to_string(),
        };
    }
    let code = if PROJECT_SCRIPTS_ERROR_KINDS.contains(&code) {
        code
    } else {
        "plugin_error"
    };
    ClassifiedScriptsError::Plugin {
        code: code.to_string(),
        detail: detail.to_string(),
        fields: fields.cloned(),
    }
}

/// `PLUGIN_ERROR_LABELS` — the scripts surface's per-kind one-liner
/// (richer than the registry table: it covers every script kind).
pub fn plugin_error_label(code: &str) -> String {
    let label = match code {
        "project_not_found" => "project not found",
        "project_exists" => "project id already exists",
        "repo_already_registered" => "repo already registered to another project",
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
        // Shell-family resolution (#67): both abort BEFORE injection —
        // the pane is closed and NO run record is persisted.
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
/// projects call.
pub fn projects_error_text(classified: &ClassifiedScriptsError) -> String {
    match classified {
        ClassifiedScriptsError::Unavailable { reason, .. } => {
            unavailable_label(*reason).to_string()
        }
        ClassifiedScriptsError::Plugin { code, detail, .. } => {
            let mut text = plugin_error_label(code);
            if !detail.is_empty() {
                text.push_str(" — ");
                text.push_str(detail);
            }
            text
        }
    }
}

/// `repoAmbiguousRepoRoots` — repo roots a `repo_ambiguous` contract
/// error carries in `fields.repos` (issue #257); `None` when the
/// error has no usable `repos` list (older plugin revisions emit
/// kind+message only — callers keep their `list`-derived candidates
/// as the fallback).
pub fn repo_ambiguous_repo_roots(classified: &ClassifiedScriptsError) -> Option<Vec<String>> {
    let ClassifiedScriptsError::Plugin {
        fields: Some(fields),
        ..
    } = classified
    else {
        return None;
    };
    let repos = fields.get("repos")?.as_array()?;
    let roots: Vec<String> = repos
        .iter()
        .filter_map(|r| r.as_str())
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .collect();
    (!roots.is_empty()).then_some(roots)
}

/* ------------------------------ capability ---------------------------- */

/* ------------------------- project list (picker) ---------------------- */

/// One registered repo membership as reported by `list` — the
/// scripts surface's slimmer `ProjectRepoRef` (no `added_at`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRepoRef {
    pub root: String,
    pub remote: Option<String>,
}

/// Registry `Project` projection for the picker (additive fields
/// ignored).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSummary {
    pub id: String,
    pub title: String,
    pub repos: Vec<ProjectRepoRef>,
    pub pinned: bool,
    pub archived: bool,
}

/// `ProjectsListResult` — the picker `list` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsListResult {
    pub projects: Vec<ProjectSummary>,
    pub generated_at: Option<String>,
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn s(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn bool_v(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool) == Some(true)
}

/// `projectSummaryFromDoc`.
fn project_summary_from_doc(raw: Option<&Value>) -> Option<ProjectSummary> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    if id.is_empty() {
        return None;
    }
    let mut repos = Vec::new();
    if let Some(repos_raw) = raw.get("repos").and_then(Value::as_array) {
        for repo in repos_raw {
            if !is_record(repo) {
                continue;
            }
            let Some(root) = s(repo.get("root")) else {
                continue;
            };
            if root.is_empty() {
                continue;
            }
            repos.push(ProjectRepoRef {
                root,
                remote: s(repo.get("remote")),
            });
        }
    }
    Some(ProjectSummary {
        title: s(raw.get("title")).unwrap_or_else(|| id.clone()),
        id,
        repos,
        pinned: bool_v(raw.get("pinned")),
        archived: bool_v(raw.get("archived")),
    })
}

/// `projectsListFromDoc` — defensive projection of the `list`
/// document (non-archived unless `--all`).
pub fn projects_list_from_doc(doc: &Value) -> Option<ProjectsListResult> {
    // Contract guard: `contract` absent or projects-prefixed.
    if let Some(contract) = doc.get("contract").and_then(Value::as_str) {
        if !contract.starts_with(crate::projects::PROJECTS_CONTRACT_PREFIX) {
            return None;
        }
    }
    if let Some(command) = doc.get("command").and_then(Value::as_str) {
        if command != "list" {
            return None;
        }
    }
    let raw_projects = doc.get("projects").and_then(Value::as_array)?;
    let mut projects = Vec::new();
    for raw in raw_projects {
        if let Some(project) = project_summary_from_doc(Some(raw)) {
            projects.push(project);
        }
    }
    Some(ProjectsListResult {
        projects,
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------------- scripts -------------------------------- */

/// A resolved script definition. Optional upstream fields are
/// omitted (not nulled) when the source layer does not carry them;
/// `source` reports the resolution layer (`override`/`env-default`/
/// `t3.json`/`builtin`). `runOn*` flags are inert metadata.
#[derive(Debug, Clone, PartialEq)]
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

/// `projectScriptFromDoc`.
fn project_script_from_doc(raw: Option<&Value>) -> Option<ProjectScript> {
    let raw = raw?;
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
        run_on_worktree_create: bool_v(raw.get("runOnWorktreeCreate")),
        run_on_settle: bool_v(raw.get("runOnSettle")),
        stop_on_settle: bool_v(raw.get("stopOnSettle")),
        async_run: bool_v(raw.get("async")),
        preview_url: s(raw.get("previewUrl")),
        auto_open_preview: bool_v(raw.get("autoOpenPreview")),
        source: s(raw.get("source")).unwrap_or_default(),
    })
}

/// `ProjectScriptsListResult` — the `scripts list` document.
/// `project_id` is null for a bare repo path.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectScriptsListResult {
    pub project_id: Option<String>,
    pub repo_root: Option<String>,
    pub scripts: Vec<ProjectScript>,
    pub generated_at: Option<String>,
}

/// `projectScriptsListFromDoc` — `command` must be exactly
/// `"scripts list"` (unlike the top-level-word parsers, a missing
/// command rejects).
pub fn project_scripts_list_from_doc(doc: &Value) -> Option<ProjectScriptsListResult> {
    if let Some(contract) = doc.get("contract").and_then(Value::as_str) {
        if !contract.starts_with(crate::projects::PROJECTS_CONTRACT_PREFIX) {
            return None;
        }
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts list") {
        return None;
    }
    let raw_scripts = doc.get("scripts").and_then(Value::as_array)?;
    let mut scripts = Vec::new();
    for raw in raw_scripts {
        if let Some(script) = project_script_from_doc(Some(raw)) {
            scripts.push(script);
        }
    }
    Some(ProjectScriptsListResult {
        project_id: s(doc.get("project_id")),
        repo_root: s(doc.get("repo_root")),
        scripts,
        generated_at: s(doc.get("generated_at")),
    })
}

/* --------------------------- run records ------------------------------- */

/// `ScriptRunResult` — `running | stopping | stop_unconfirmed |
/// success | failed | stopped | unknown`; unknown future values pass
/// through as strings rather than being fabricated away.
pub type ScriptRunResult = String;

/// Active results that `scripts stop`/`results` still reconcile (v2).
pub const SCRIPT_RUN_ACTIVE_RESULTS: &[&str] = &["running", "stopping", "stop_unconfirmed"];

/// `isActiveScriptRunResult` — true while a run record is still in
/// the active (reconcilable) set.
pub fn is_active_script_run_result(result: &str) -> bool {
    SCRIPT_RUN_ACTIVE_RESULTS.contains(&result)
}

/// `ScriptRunScriptRef`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptRunScriptRef {
    pub id: Option<String>,
    pub name: Option<String>,
    pub command: Option<String>,
    pub source: Option<String>,
}

/// `ScriptRunRepoRef`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptRunRepoRef {
    pub root: Option<String>,
    pub remote: Option<String>,
}

/// `ScriptRun` — persisted run record. Displayed exactly as
/// returned: `running` does not assert liveness and `unknown` is an
/// honest "pane vanished", never upgraded to `success`.
#[derive(Debug, Clone, PartialEq)]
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
    /// Schema v2 ownership fields (#66): `host` + `session_key`
    /// identify the owning herdr session; `stop_requested_at` marks
    /// when a stop was requested. v1 records lack all three.
    pub host: Option<String>,
    pub session_key: Option<String>,
    pub stop_requested_at: Option<String>,
    /// Shell family used for the run's marker line (#67); `None` on
    /// pre-#67 records; unknown future values pass through.
    pub shell_family: Option<String>,
    /// How `shell_family` was resolved (`flag`/`process_info`/
    /// `host_default`); `None` on pre-#67 records.
    pub shell_source: Option<String>,
    pub log_path: Option<String>,
    pub error: Option<String>,
}

/// `scriptRunScriptFromDoc`.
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

/// `scriptRunRepoFromDoc`.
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

/// `scriptRunFromDoc` — `None` without a non-empty `run_id`.
pub fn script_run_from_doc(raw: Option<&Value>) -> Option<ScriptRun> {
    let raw = raw?;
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
        exit_code: raw.get("exit_code").and_then(Value::as_f64),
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

/// `ScriptRunOutcome` — `action` is `stopped | already_finished |
/// pane_gone | stale_pane | stop_unconfirmed` (schema v2); unknown
/// future actions pass through.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptRunOutcome {
    pub run: ScriptRun,
    pub action: String,
}

/// `ScriptRunDoc` — the `scripts run` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptRunDoc {
    pub run: ScriptRun,
    pub generated_at: Option<String>,
}

/// `ScriptStopResult` — the `scripts stop` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptStopResult {
    pub outcomes: Vec<ScriptRunOutcome>,
    pub generated_at: Option<String>,
}

/// `ScriptResultsResult` — the `scripts results` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptResultsResult {
    pub project_id: Option<String>,
    pub runs: Vec<ScriptRun>,
    pub generated_at: Option<String>,
}

/// `ScriptLogsResult` — the `scripts logs` document (`log` may be
/// null).
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptLogsResult {
    pub run_id: String,
    pub run: Option<ScriptRun>,
    pub log_path: Option<String>,
    pub log: Option<String>,
    pub generated_at: Option<String>,
}

fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(crate::projects::PROJECTS_CONTRACT_PREFIX),
    }
}

/// `scriptRunResultFromDoc` — `command` must be `"scripts run"`.
pub fn script_run_result_from_doc(doc: &Value) -> Option<ScriptRunDoc> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts run") {
        return None;
    }
    let run = script_run_from_doc(doc.get("run"))?;
    Some(ScriptRunDoc {
        run,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `scriptStopFromDoc` — `command` must be `"scripts stop"`.
pub fn script_stop_from_doc(doc: &Value) -> Option<ScriptStopResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts stop") {
        return None;
    }
    let raw_outcomes = doc.get("outcomes").and_then(Value::as_array)?;
    let mut outcomes = Vec::new();
    for raw in raw_outcomes {
        if !is_record(raw) {
            continue;
        }
        let Some(run) = script_run_from_doc(raw.get("run")) else {
            continue;
        };
        outcomes.push(ScriptRunOutcome {
            run,
            action: s(raw.get("action")).unwrap_or_default(),
        });
    }
    Some(ScriptStopResult {
        outcomes,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `scriptResultsFromDoc` — `command` must be `"scripts results"`.
pub fn script_results_from_doc(doc: &Value) -> Option<ScriptResultsResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("scripts results") {
        return None;
    }
    let raw_runs = doc.get("runs").and_then(Value::as_array)?;
    let mut runs = Vec::new();
    for raw in raw_runs {
        if let Some(run) = script_run_from_doc(Some(raw)) {
            runs.push(run);
        }
    }
    Some(ScriptResultsResult {
        project_id: s(doc.get("project_id")),
        runs,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `scriptLogsFromDoc` — `command` must be `"scripts logs"` and
/// `run_id` non-empty.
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
        run: script_run_from_doc(doc.get("run")),
        log_path: s(doc.get("log_path")),
        log: s(doc.get("log")),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------- argv builders (pure) ------------------------ */

fn trimmed_nonempty(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// `projectScriptsListArgs` — `["list", target]` plus
/// `["--repo", PATH]` when set.
pub fn project_scripts_list_args(target: &str, repo: Option<&str>) -> Vec<String> {
    let mut args = vec!["list".to_string(), target.to_string()];
    if let Some(repo) = repo.and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    }
    args
}

/// `ProjectScriptShell` — `--shell` values accepted by
/// `scripts run` (#67). `Auto` is the contract default — the plugin
/// resolves flag → `pane.process_info` foreground → host-OS default
/// and records `shell_source` on the run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProjectScriptShell {
    #[default]
    Auto,
    Sh,
    Cmd,
    Powershell,
}

impl ProjectScriptShell {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Sh => "sh",
            Self::Cmd => "cmd",
            Self::Powershell => "powershell",
        }
    }
}

/// `projectScriptsRunArgs` — `["run", project, name]` plus
/// `["--repo", PATH]`/`["--shell", FAMILY]`; `--shell` is emitted
/// only for an explicit family (`auto`/absent omits the flag so the
/// plugin's detection chain applies).
pub fn project_scripts_run_args(
    project_id: &str,
    name: &str,
    repo: Option<&str>,
    shell: ProjectScriptShell,
) -> Vec<String> {
    let mut args = vec![
        "run".to_string(),
        project_id.to_string(),
        name.to_string(),
    ];
    if let Some(repo) = repo.and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    }
    if shell != ProjectScriptShell::Auto {
        args.push("--shell".to_string());
        args.push(shell.as_str().to_string());
    }
    args
}

/// `projectScriptsStopArgs` — `["stop", target]`.
pub fn project_scripts_stop_args(target: &str) -> Vec<String> {
    vec!["stop".to_string(), target.to_string()]
}

/// `projectScriptsResultsArgs` — `["results"]` or
/// `["results", project]`.
pub fn project_scripts_results_args(project_id: Option<&str>) -> Vec<String> {
    match project_id.and_then(trimmed_nonempty) {
        Some(id) => vec!["results".to_string(), id],
        None => vec!["results".to_string()],
    }
}

/// `projectScriptsLogsArgs` — `["logs", run_id]`.
pub fn project_scripts_logs_args(run_id: &str) -> Vec<String> {
    vec!["logs".to_string(), run_id.to_string()]
}

/* ------------------------------ fetch helpers ----------------------------- */

/// `badOutput(command)` — the TS parse-miss error text.
pub fn bad_output(command: &str) -> String {
    format!("projects plugin returned an unrecognized {command} document")
}

/* ------------------------- presentation helpers ------------------------ */

/// `UNSUPPORTED_TEXT` — the capability-gate empty row.
pub const UNSUPPORTED_TEXT: &str = "not supported by this plugin version";

/// `formatTime` — ISO → `YYYY-MM-DD HH:MM` via the shared helper.
pub fn format_time(iso: Option<&str>) -> String {
    crate::handoffs::format_time(iso)
}

/// `StatusBadgeStatus` for a run result — `success`→ok, `failed`→
/// error, the in-flight set→warning, everything else (stopped /
/// unknown / unrecognized)→neutral, never presented as success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptRunBadge {
    Ok,
    Error,
    Warning,
    Neutral,
}

/// `resultStatus`.
pub fn result_status(result: &str) -> ScriptRunBadge {
    match result {
        "success" => ScriptRunBadge::Ok,
        "failed" => ScriptRunBadge::Error,
        "running" | "stopping" | "stop_unconfirmed" => ScriptRunBadge::Warning,
        _ => ScriptRunBadge::Neutral,
    }
}

/// `STOP_ACTION_LABELS`/`stopActionLabel` — human labels for
/// `scripts stop` outcome actions (schema v2).
pub fn stop_action_label(action: &str) -> String {
    match action {
        "stopped" => "stopped".to_string(),
        "already_finished" => "already finished".to_string(),
        "pane_gone" => "pane already gone".to_string(),
        "stale_pane" => "stale pane — not owned, untouched".to_string(),
        "stop_unconfirmed" => "stop unconfirmed".to_string(),
        other => other.to_string(),
    }
}

/// `SCRIPT_SOURCE_LABELS`/`scriptSourceLabel`.
pub fn script_source_label(source: &str) -> String {
    match source {
        "override" => "override".to_string(),
        "env-default" => "env default".to_string(),
        "t3.json" => "t3.json".to_string(),
        "builtin" => "builtin".to_string(),
        other => other.to_string(),
    }
}

/// `SHELL_SOURCE_LABELS`/`shellSourceLabel` — `host_default` is the
/// plugin's conservative host-OS fallback, shown as an auto-detected
/// default, never a user choice.
pub fn shell_source_label(source: &str) -> String {
    match source {
        "flag" => "explicit (--shell)".to_string(),
        "process_info" => "detected from pane".to_string(),
        "host_default" => "host default (auto-detected)".to_string(),
        other => other.to_string(),
    }
}

/// `AutoFlags` text — the inert auto-trigger flags joined like the
/// TS tooltip trigger (`Auto: worktree create, settle · not
/// wired`); `None` when no flags are declared.
pub fn auto_flags_text(script: &ProjectScript) -> Option<String> {
    let mut flags: Vec<&str> = Vec::new();
    if script.run_on_worktree_create {
        flags.push("worktree create");
    }
    if script.run_on_settle {
        flags.push("settle");
    }
    if script.stop_on_settle {
        flags.push("stop on settle");
    }
    if script.async_run {
        flags.push("async");
    }
    if flags.is_empty() {
        return None;
    }
    Some(format!("Auto: {} · not wired", flags.join(", ")))
}

/// The `AutoFlags` tooltip body — the upstream-mapping disclaimer.
pub const AUTO_FLAGS_TOOLTIP: &str = "Declared in the script definition, but upstream has no execution mapping for auto triggers yet (hoxay-plugins#60). Listed as inert metadata only.";

/* ------------------------- dialog view state -------------------------- */

/// `ScriptsPane` state — the TS remounts the pane via
/// `key={selectedProject.id}`, so EVERY field resets on project
/// change (result, busy, shell back to `auto`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectScriptsPane {
    pub project_id: String,
    pub result: Option<ProjectScriptsListResult>,
    pub loading: bool,
    pub error: Option<String>,
    /// Issued-key of the last `scripts list` call —
    /// `project_id|effective_repo|refresh_key`; a mismatch re-issues.
    pub issued_key: Option<String>,
    /// `busyName` — the script name with a `run` in flight.
    pub busy_name: Option<String>,
    /// `shell` — `auto` = contract default (detection chain).
    pub shell: ProjectScriptShell,
    /// `repoRoot` — the explicit multi-repo pick; initialized to the
    /// first member root on project change.
    pub repo_root: Option<String>,
}

impl ProjectScriptsPane {
    /// Fresh pane for `project` — `repoRoot` seeds to the first
    /// member root like the TS `setRepoRoot(...repos[0]?.root)`.
    pub fn new(project: &ProjectSummary) -> Self {
        Self {
            project_id: project.id.clone(),
            result: None,
            loading: false,
            error: None,
            issued_key: None,
            busy_name: None,
            shell: ProjectScriptShell::Auto,
            repo_root: project.repos.first().map(|r| r.root.clone()),
        }
    }

    /// `effectiveRepo` — `--repo` is only sent for multi-repo
    /// projects: `scripts list` defaults to the first registered
    /// repo while `scripts run` REQUIRES an explicit `--repo`
    /// (`repo_ambiguous` otherwise — never auto-picked).
    pub fn effective_repo(&self, project: &ProjectSummary) -> Option<String> {
        if project.repos.len() > 1 {
            self.repo_root.clone()
        } else {
            None
        }
    }

    /// The `load` dep-tuple key — `(project.id, effectiveRepo)` plus
    /// the surface `refreshKey`; the view appends the capability
    /// verdict so a `supported` flip re-issues.
    pub fn params_key(&self, project: &ProjectSummary, refresh_key: u64) -> String {
        format!(
            "{}|{:?}|{}",
            project.id,
            self.effective_repo(project),
            refresh_key
        )
    }
}

/// `RunDetail` state — lazy `scripts logs` read keyed by `run_id`;
/// the view clears + refetches when the selection changes (the TS
/// `useEffect([machine, run.run_id])`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectScriptsRunDetail {
    pub run_id: String,
    pub logs: Option<ScriptLogsResult>,
    pub loading: bool,
    pub error: Option<String>,
}

/// `ProjectScriptsDialog` — the modal view state mirroring every
/// `useState` slot of `ProjectScriptsSurface`. Capability is NOT
/// stored here: the view resolves it through the shared
/// `ProjectsStore` probe cache.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectScriptsDialog {
    pub machine: String,
    /* ---- projects picker ---- */
    pub projects: Option<ProjectsListResult>,
    pub projects_loading: bool,
    pub projects_error: Option<String>,
    /// Issued-key of the last picker `list` call — constant `"list"`
    /// while issued; `None` = never fetched / refresh pending. The
    /// TS `loadProjects` deps are `(machine)` only — `refreshKey`
    /// does NOT refetch the picker (only `refreshAll`'s direct call
    /// does, mirrored by `refresh_all` clearing this key).
    pub projects_issued_key: Option<String>,
    pub selected_project_id: Option<String>,
    /* ---- scripts pane (per selected project) ---- */
    pub pane: Option<ProjectScriptsPane>,
    /* ---- runs ---- */
    pub runs: Option<Vec<ScriptRun>>,
    pub runs_loading: bool,
    pub runs_error: Option<String>,
    /// Issued-key of the last `scripts results` call —
    /// `refresh_key`; `None` = never fetched / refresh pending.
    pub runs_issued_key: Option<String>,
    pub selected_run_id: Option<String>,
    pub run_detail: Option<ProjectScriptsRunDetail>,
    /// `refreshKey` — bumped by `refreshAll` and by a successful
    /// `run` (`onRan`); the scripts pane and runs refetch on it.
    pub refresh_key: u64,
    /// `stopBusy` — shared by every stop control.
    pub stop_busy: bool,
}

impl ProjectScriptsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            projects: None,
            projects_loading: false,
            projects_error: None,
            projects_issued_key: None,
            selected_project_id: None,
            pane: None,
            runs: None,
            runs_loading: false,
            runs_error: None,
            runs_issued_key: None,
            selected_run_id: None,
            run_detail: None,
            refresh_key: 0,
            stop_busy: false,
        }
    }

    /* ---------- selection ---------- */

    /// `selectedProject` — the picker project matching
    /// `selected_project_id`.
    pub fn selected_project<'a>(
        &self,
        projects: Option<&'a ProjectsListResult>,
    ) -> Option<&'a ProjectSummary> {
        let id = self.selected_project_id.as_deref()?;
        projects?.projects.iter().find(|p| p.id == id)
    }

    /// Picker row click — `setSelectedProjectId`; the parent
    /// `useEffect([selectedProject?.id])` resets `repoRoot` +
    /// `selectedRunId`, and the keyed ScriptsPane remounts (all pane
    /// state resets — modeled by `pane = None`, recreated by the
    /// view's sync once the project resolves).
    pub fn select_project(&mut self, id: &str) {
        if self.selected_project_id.as_deref() == Some(id) {
            return;
        }
        self.selected_project_id = Some(id.to_string());
        self.pane = None;
        self.selected_run_id = None;
        self.run_detail = None;
    }

    /// After a picker `list` result lands — the TS auto-selects the
    /// first project when the current selection no longer exists
    /// (`result.projects[0]?.id ?? null`).
    pub fn reconcile_selection(&mut self) {
        let valid = self
            .selected_project_id
            .as_deref()
            .is_some_and(|id| {
                self.projects
                    .as_ref()
                    .is_some_and(|l| l.projects.iter().any(|p| p.id == id))
            });
        if !valid {
            self.selected_project_id = self
                .projects
                .as_ref()
                .and_then(|l| l.projects.first())
                .map(|p| p.id.clone());
            // The selection change resets pane/run state like
            // `select_project` (the TS effect fires on the id change).
            self.pane = None;
            self.selected_run_id = None;
            self.run_detail = None;
        }
    }

    /// Runs-row click — `onSelectRun` toggles (clicking the selected
    /// row clears it).
    pub fn toggle_run(&mut self, run_id: &str) {
        self.selected_run_id = if self.selected_run_id.as_deref() == Some(run_id) {
            None
        } else {
            Some(run_id.to_string())
        };
        self.run_detail = None;
    }

    /* ---------- refresh ---------- */

    /// `refreshAll` — the runs-pane refresh button:
    /// `setRefreshKey(k+1)` + `loadProjects()` + `loadRuns()`.
    pub fn refresh_all(&mut self) {
        self.refresh_key += 1;
        self.projects_issued_key = None;
        self.runs_issued_key = None;
    }

    /// `onRan` — after a successful `scripts run`: `refreshKey` bump
    /// + `loadRuns()` (the pane's own `load()` follows via its dep
    ///   tuple).
    pub fn on_ran(&mut self) {
        self.refresh_key += 1;
        self.runs_issued_key = None;
    }

    /// After a successful `scripts stop` — the TS calls `loadRuns()`
    /// only (no refreshKey bump).
    pub fn runs_stale(&mut self) {
        self.runs_issued_key = None;
    }

    /* ---------- busy / close guards ---------- */

    /// Any in-flight mutation — the view's `close_blocked` refuses
    /// to dismiss the dialog mid-write.
    pub fn busy(&self) -> bool {
        self.stop_busy
            || self
                .pane
                .as_ref()
                .is_some_and(|p| p.busy_name.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run_json() -> Value {
        json!({
            "run_id": "run-1",
            "project_id": "web",
            "script": {"id": "dev", "name": "dev", "command": "vite", "source": "t3.json"},
            "repo": {"root": "/repo/web", "remote": "github.com/acme/web"},
            "pane_id": "p1",
            "workspace_id": "w1",
            "tab_id": "t1",
            "cwd": "/repo/web",
            "command_line": "npm run dev",
            "script_path": "/tmp/run.sh",
            "started_at": "2026-01-01T00:00:00Z",
            "finished_at": null,
            "exit_code": null,
            "result": "running",
            "host": "local",
            "session_key": "sess",
            "stop_requested_at": null,
            "shell_family": "sh",
            "shell_source": "process_info",
            "log_path": "/tmp/run.log",
            "error": null
        })
    }

    #[test]
    fn picker_list_parses_summaries() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "list",
            "projects": [{
                "id": "web",
                "title": "Web",
                "repos": [{"root": "/a", "remote": null}, {"root": ""}],
                "pinned": true,
                "archived": false
            }],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let list = projects_list_from_doc(&doc).unwrap();
        assert_eq!(list.projects[0].repos.len(), 1);
        assert!(list.projects[0].pinned);
        // Missing title falls back to id.
        let doc2 = json!({
            "contract": "herdr-plugins.projects/v1",
            "projects": [{"id": "x", "repos": []}]
        });
        let list2 = projects_list_from_doc(&doc2).unwrap();
        assert_eq!(list2.projects[0].title, "x");
    }

    #[test]
    fn scripts_list_requires_exact_command() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts list",
            "project_id": "web",
            "repo_root": "/repo/web",
            "scripts": [{
                "id": "dev",
                "name": "dev",
                "command": "vite",
                "runOnWorktreeCreate": true,
                "runOnSettle": false,
                "stopOnSettle": true,
                "async": true,
                "source": "t3.json"
            }],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let list = project_scripts_list_from_doc(&doc).unwrap();
        assert_eq!(list.scripts.len(), 1);
        assert!(list.scripts[0].run_on_worktree_create);
        assert!(list.scripts[0].async_run);
        // Wrong/missing command rejects.
        let bad = json!({"contract": "herdr-plugins.projects/v1", "command": "list", "scripts": []});
        assert!(project_scripts_list_from_doc(&bad).is_none());
        let missing = json!({"contract": "herdr-plugins.projects/v1", "scripts": []});
        assert!(project_scripts_list_from_doc(&missing).is_none());
    }

    #[test]
    fn run_doc_parsers_preserve_schema_v2_fields() {
        let run_doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts run",
            "run": run_json(),
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let doc = script_run_result_from_doc(&run_doc).unwrap();
        assert_eq!(doc.run.run_id, "run-1");
        assert_eq!(doc.run.shell_family.as_deref(), Some("sh"));
        assert!(is_active_script_run_result(&doc.run.result));

        let results_doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts results",
            "project_id": "web",
            "runs": [run_json()],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let results = script_results_from_doc(&results_doc).unwrap();
        assert_eq!(results.runs.len(), 1);

        let logs_doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts logs",
            "run_id": "run-1",
            "run": run_json(),
            "log_path": "/tmp/run.log",
            "log": "line1\nline2",
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let logs = script_logs_from_doc(&logs_doc).unwrap();
        assert_eq!(logs.log.as_deref(), Some("line1\nline2"));

        let stop_doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "scripts stop",
            "outcomes": [{"run": run_json(), "action": "stale_pane"}],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let stop = script_stop_from_doc(&stop_doc).unwrap();
        assert_eq!(stop.outcomes[0].action, "stale_pane");
        assert_eq!(
            stop_action_label(&stop.outcomes[0].action),
            "stale pane — not owned, untouched"
        );
    }

    #[test]
    fn argv_builders_match_contract() {
        assert_eq!(
            project_scripts_list_args("web", Some(" /repo ")),
            vec!["list", "web", "--repo", "/repo"]
        );
        assert_eq!(
            project_scripts_list_args("web", None),
            vec!["list", "web"]
        );
        assert_eq!(
            project_scripts_run_args("web", "dev", Some("/r"), ProjectScriptShell::Sh),
            vec!["run", "web", "dev", "--repo", "/r", "--shell", "sh"]
        );
        // `auto` omits --shell entirely.
        assert_eq!(
            project_scripts_run_args("web", "dev", None, ProjectScriptShell::Auto),
            vec!["run", "web", "dev"]
        );
        assert_eq!(project_scripts_stop_args("run-1"), vec!["stop", "run-1"]);
        assert_eq!(project_scripts_results_args(None), vec!["results"]);
        assert_eq!(
            project_scripts_results_args(Some("web")),
            vec!["results", "web"]
        );
        assert_eq!(project_scripts_logs_args("run-1"), vec!["logs", "run-1"]);
    }

    #[test]
    fn classify_and_repo_ambiguous_fields() {
        let classified = classify_project_scripts_error(
            "repo_ambiguous",
            "pick one",
            Some(&json!({"repos": ["/a", "/b"]})),
        );
        assert_eq!(
            repo_ambiguous_repo_roots(&classified),
            Some(vec!["/a".to_string(), "/b".to_string()])
        );
        let no_fields = classify_project_scripts_error("repo_ambiguous", "pick one", None);
        assert_eq!(repo_ambiguous_repo_roots(&no_fields), None);
        // `pane_not_found` is NOT in the scripts kind set → plugin_error.
        let pane = classify_project_scripts_error("pane_not_found", "d", None);
        assert!(matches!(
            pane,
            ClassifiedScriptsError::Plugin { code, .. } if code == "plugin_error"
        ));
        let boundary = classify_project_scripts_error("plugin_disabled", "d", None);
        assert!(matches!(
            boundary,
            ClassifiedScriptsError::Unavailable {
                reason: ProjectsUnavailableReason::Disabled,
                ..
            }
        ));
    }

    #[test]
    fn dialog_selection_and_pane_reset() {
        let mut d = ProjectScriptsDialog::new("local");
        let project = ProjectSummary {
            id: "web".to_string(),
            title: "Web".to_string(),
            repos: vec![
                ProjectRepoRef { root: "/a".to_string(), remote: None },
                ProjectRepoRef { root: "/b".to_string(), remote: None },
            ],
            pinned: false,
            archived: false,
        };
        d.select_project("web");
        // Sync creates the pane (view-side); emulate via new().
        let mut pane = ProjectScriptsPane::new(&project);
        assert_eq!(pane.repo_root.as_deref(), Some("/a"));
        assert_eq!(pane.effective_repo(&project).as_deref(), Some("/a"));
        pane.shell = ProjectScriptShell::Powershell;
        // Single-repo project → no --repo.
        let single = ProjectSummary {
            repos: vec![ProjectRepoRef { root: "/a".to_string(), remote: None }],
            ..project.clone()
        };
        assert_eq!(pane.effective_repo(&single), None);
        // params_key carries project+repo+refresh.
        assert_eq!(
            pane.params_key(&project, 3),
            "web|Some(\"/a\")|3"
        );
        // Run toggle.
        d.selected_run_id = Some("run-1".to_string());
        d.toggle_run("run-1");
        assert!(d.selected_run_id.is_none());
        d.toggle_run("run-2");
        assert_eq!(d.selected_run_id.as_deref(), Some("run-2"));
    }

    #[test]
    fn auto_flags_and_result_status() {
        let script = ProjectScript {
            id: "dev".to_string(),
            name: "dev".to_string(),
            command: "vite".to_string(),
            icon: None,
            run_on_worktree_create: true,
            run_on_settle: true,
            stop_on_settle: false,
            async_run: true,
            preview_url: None,
            auto_open_preview: false,
            source: "t3.json".to_string(),
        };
        assert_eq!(
            auto_flags_text(&script).as_deref(),
            Some("Auto: worktree create, settle, async · not wired")
        );
        let plain = ProjectScript {
            run_on_worktree_create: false,
            run_on_settle: false,
            stop_on_settle: false,
            async_run: false,
            ..script.clone()
        };
        assert_eq!(auto_flags_text(&plain), None);
        assert_eq!(result_status("success"), ScriptRunBadge::Ok);
        assert_eq!(result_status("failed"), ScriptRunBadge::Error);
        assert_eq!(result_status("stopping"), ScriptRunBadge::Warning);
        assert_eq!(result_status("stop_unconfirmed"), ScriptRunBadge::Warning);
        assert_eq!(result_status("stopped"), ScriptRunBadge::Neutral);
        assert_eq!(result_status("unknown"), ScriptRunBadge::Neutral);
        assert_eq!(result_status("something_new"), ScriptRunBadge::Neutral);
    }
}