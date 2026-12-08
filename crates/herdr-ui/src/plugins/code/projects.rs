//! Projects surface state layer — Rust port of `src/shell/plugins/code/projects.ts`
//! (issues #252/#716).
//!
//! `rebuildup.projects` on the host owns the session/host-scoped
//! project registry through the `herdr-plugins.projects/v1` contract.
//! Commands are top-level words (`list`, `show`, `discover`,
//! `register`, `update`, `archive`/`unarchive`/`pin`/`unpin`,
//! `settings`, `repos`, `capability`); subcommands travel as argv —
//! `settings get <id>` is command `"settings"` with args
//! `["get", id]`, `repos add <id> --path …` is command `"repos"` with
//! args `["add", id, "--path", …]`. `capability.commands` advertises
//! top-level words only; `mutation_commands` carries the
//! command+subcommand pair (`"settings set"`, `"repos add"`, …) and
//! gates every write control.
//!
//! Registry state is host-global (not pane-scoped), so every call
//! takes only `machine`. The `scripts *` commands belong to the
//! project-scripts surface (`project_scripts.rs`).
//!
//! All documents are defensive projections: foreign contracts, a
//! missing or mismatched `command`/`op`, and malformed payloads
//! reject rather than render as fake data. Plugin `error.kind`
//! values arrive as plugin_call `error.code` and are preserved by
//! [`classify_projects_error`].
//!
//! The TS keeps no per-machine status store: the surface state is
//! the `capability` probe cache (30 s ok / 10 s err TTL, inflight
//! dedup) plus component-local list/selection/detail state, which
//! the view layer owns. [`ProjectsStore`] mirrors the module-level
//! `capabilityCache`/`capabilityInflight` only — and is shared with
//! the project-scripts surface, which probes the same plugin and
//! contract (the TS modules keep two identical caches; one store is
//! the honest equivalent since both dialogs can never be mounted at
//! once).

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::git::{plugin_boundary_reason, PluginBoundaryReason};

pub const PROJECTS_PLUGIN_ID: &str = "rebuildup.projects";
pub const PROJECTS_CONTRACT_PREFIX: &str = "herdr-plugins.projects/";

const CAPABILITY_TTL_MS: u64 = 30_000;
const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;

/* ------------------------- error classification ----------------------- */

/// Boundary-level unavailability (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl ProjectsUnavailableReason {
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

/// `UNAVAILABLE_LABELS` — the surface's one-line reason text (shared
/// verbatim by both projects surfaces).
pub fn unavailable_label(reason: ProjectsUnavailableReason) -> &'static str {
    match reason {
        ProjectsUnavailableReason::NotInstalled => "projects plugin not installed",
        ProjectsUnavailableReason::Disabled => "projects plugin disabled",
        ProjectsUnavailableReason::Incompatible => "projects contract incompatible",
        ProjectsUnavailableReason::Unreachable => "projects host unreachable",
        ProjectsUnavailableReason::Error => "projects unavailable",
    }
}

/// Contract `error.kind` values preserved through plugin_call
/// (projects-v1 @2dcb2abf) — the registry surface's set: registry
/// kinds, the git kinds surfaced by repo resolution, and the script
/// kinds shared with the #253 surface so a script error is never
/// degraded to a generic failure here.
const PROJECTS_ERROR_KINDS: &[&str] = &[
    // Registry.
    "project_not_found",
    "project_exists",
    "repo_already_registered",
    "repo_not_found",
    "invalid_project_id",
    "settings_key_not_allowed",
    // Git contract kinds (resolveRepo / live inspection).
    "not_a_repo",
    "bare_repo",
    "git_missing",
    "git_error",
    "timeout",
    "usage",
    // Script contract kinds (shared with the scripts surface).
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
    // Shell-family resolution kinds (#67): pre-injection `scripts run`
    // aborts plus the `--shell` value error.
    "shell_unknown",
    "not_a_shell",
    "invalid_shell",
    // Pane-scoped kinds reachable via scripts run/stop.
    "pane_not_found",
    "no_pane_cwd",
];

/// `ProjectsCallError` — boundary unavailability or a plugin-side
/// error with verbatim detail and bounded contract `fields`
/// forwarded by the bridge.
#[derive(Debug, Clone, PartialEq)]
pub enum ClassifiedProjectsError {
    Unavailable {
        reason: ProjectsUnavailableReason,
        detail: String,
    },
    Plugin {
        code: String,
        detail: String,
        /// Bridge error extras (`ApiError.fields`) — kept as the raw
        /// JSON object so contract fields stay verbatim.
        fields: Option<Value>,
    },
}

/// `classifyProjectsError` — boundary codes map to `unavailable`
/// reasons; every known plugin kind keeps its code; unknown codes
/// degrade to `plugin_error`.
pub fn classify_projects_error(
    code: &str,
    detail: &str,
    fields: Option<&Value>,
) -> ClassifiedProjectsError {
    if let Some(boundary) = plugin_boundary_reason(code) {
        let reason = match boundary {
            PluginBoundaryReason::NotInstalled => ProjectsUnavailableReason::NotInstalled,
            PluginBoundaryReason::Disabled => ProjectsUnavailableReason::Disabled,
            PluginBoundaryReason::Incompatible => ProjectsUnavailableReason::Incompatible,
            PluginBoundaryReason::Unreachable => ProjectsUnavailableReason::Unreachable,
        };
        return ClassifiedProjectsError::Unavailable {
            reason,
            detail: detail.to_string(),
        };
    }
    let code = if PROJECTS_ERROR_KINDS.contains(&code) {
        code
    } else {
        "plugin_error"
    };
    ClassifiedProjectsError::Plugin {
        code: code.to_string(),
        detail: detail.to_string(),
        fields: fields.cloned(),
    }
}

/// `PLUGIN_ERROR_LABELS` — the registry surface's per-kind
/// one-liner.
pub fn plugin_error_label(code: &str) -> String {
    let label = match code {
        "project_not_found" => "project not found",
        "project_exists" => "project id already exists",
        "repo_already_registered" => "repo already registered to a project",
        "repo_not_found" => "repo not found in project",
        "invalid_project_id" => "invalid project id",
        "settings_key_not_allowed" => "settings key not allowed",
        "not_a_repo" => "not a git repository",
        "bare_repo" => "bare repository (no work tree)",
        "git_missing" => "git not found on the host",
        "timeout" => "git command timed out",
        "git_error" => "git error",
        "usage" => "invalid arguments",
        "plugin_error" => "plugin error",
        _ => return format!("plugin error ({code})"),
    };
    label.to_string()
}

/// `projectsErrorText` — one-line classified reason for a failed
/// projects call: the unavailable label, or `label — detail`.
pub fn projects_error_text(classified: &ClassifiedProjectsError) -> String {
    match classified {
        ClassifiedProjectsError::Unavailable { reason, .. } => {
            unavailable_label(*reason).to_string()
        }
        ClassifiedProjectsError::Plugin { code, detail, .. } => {
            let mut text = plugin_error_label(code);
            if !detail.is_empty() {
                text.push_str(" — ");
                text.push_str(detail);
            }
            text
        }
    }
}

/* ------------------------------ capability ---------------------------- */

/// `ProjectsCapability` — the `capability` probe document.
/// `contract_ok` is always true for a parsed doc (foreign contracts
/// reject upstream); kept for parity with the TS shape.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub read_only: bool,
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn s(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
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

/// Contract guard shared by every document parser: a `contract`
/// field, when present, must carry the projects prefix.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(PROJECTS_CONTRACT_PREFIX),
    }
}

/// `command` must match the requested top-level word when present.
fn command_matches(doc: &Value, command: &str) -> bool {
    match doc.get("command").and_then(Value::as_str) {
        None => true,
        Some(c) => c == command,
    }
}

/// `projectsCapabilityFromDoc` — normalize a `capability` document;
/// `None` on a foreign/missing contract.
pub fn projects_capability_from_doc(doc: &Value) -> Option<ProjectsCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(PROJECTS_CONTRACT_PREFIX) {
        return None;
    }
    Some(ProjectsCapability {
        contract_ok: true,
        contract: contract.to_string(),
        commands: s_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: s_vec(doc.get("mutation_commands"))
            .into_iter()
            .collect(),
        read_only: doc.get("read_only").and_then(Value::as_bool) == Some(true),
    })
}

/// `projectsSupports` — true when the host advertises a top-level
/// `command`; `None` cap = still probing, `Some(None)` = unsupported.
pub type CapabilityLookup<'a> = Option<Option<&'a ProjectsCapability>>;

pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `projectsSupportsMutation` — same probe against
/// `mutation_commands` (entries may carry subcommands like
/// `"settings set"`).
pub fn supports_mutation(cap: CapabilityLookup<'_>, mutation: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.mutation_commands.contains(mutation)),
    }
}

/* ------------------------------ documents ------------------------------ */

/// Stored repo membership (`ProjectRepo` in the contract).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRepo {
    pub root: String,
    /// Normalized `host/path` remote identity (#69); null without a
    /// remote.
    pub remote: Option<String>,
    pub added_at: Option<String>,
}

/// `Project` — one registry entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub repos: Vec<ProjectRepo>,
    pub pinned: bool,
    pub archived: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// `ProjectsListResult` — the `list` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsListResult {
    pub projects: Vec<Project>,
    pub generated_at: Option<String>,
}

/// `ProjectShowResult` — the `show` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectShowResult {
    pub project: Project,
    pub generated_at: Option<String>,
}

/// One git repo discovered from session pane cwds.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredRepo {
    pub cwd: String,
    pub root: String,
    pub remote: Option<String>,
    /// Project id owning this repo root, or null when unregistered.
    pub registered_project_id: Option<String>,
}

/// `DiscoverSkipped` — a pane cwd that did not yield a repo.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoverSkipped {
    pub cwd: String,
    pub reason: String,
}

/// `ProjectsDiscoverResult` — the `discover` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsDiscoverResult {
    pub repos: Vec<DiscoveredRepo>,
    pub skipped: Vec<DiscoverSkipped>,
    pub generated_at: Option<String>,
}

/// `ProjectRepoLive` — `repos list` row: stored membership plus live
/// git inspection.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRepoLive {
    pub root: String,
    pub remote: Option<String>,
    pub added_at: Option<String>,
    /// Live branch name; null when the checkout is unreachable.
    pub branch: Option<String>,
    /// Live dirty flag; null when the checkout is unreachable.
    pub dirty: Option<bool>,
    /// Live submodule probe (#69 tri-state): `None` = unknown —
    /// never reported as `false`.
    pub has_submodules: Option<bool>,
}

/// `ProjectRepoSkipped` — a stored member whose live probe failed.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRepoSkipped {
    pub root: String,
    pub reason: String,
}

/// `ProjectReposResult` — the `repos list` document.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectReposResult {
    pub project_id: String,
    pub repos: Vec<ProjectRepoLive>,
    pub skipped: Vec<ProjectRepoSkipped>,
    pub generated_at: Option<String>,
}

/// `settings` document op — `get`/`set`/`unset` (unknown future ops
/// still parse; `op` is kept verbatim).
pub type ProjectSettingsOp = String;

/// `ProjectSettingsResult` — whole-map `get` carries `settings`;
/// key `get` carries `key`/`value`; `set`/`unset` echo the resulting
/// `settings` map.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSettingsResult {
    pub op: ProjectSettingsOp,
    pub project: String,
    pub key: Option<String>,
    pub value: Option<String>,
    pub settings: Option<HashMap<String, String>>,
    pub generated_at: Option<String>,
}

/// `projectMutationFromDoc` result — `{project, command,
/// generated_at}` shared by `register`, `update`, flag setters and
/// `repos add|remove`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectMutationResult {
    pub project: Project,
    pub command: String,
    pub generated_at: Option<String>,
}

/// `projectRepoFromDoc`.
fn project_repo_from_doc(raw: Option<&Value>) -> Option<ProjectRepo> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let root = s(raw.get("root"))?;
    Some(ProjectRepo {
        root,
        remote: s(raw.get("remote")),
        added_at: s(raw.get("added_at")),
    })
}

/// `projectFromDoc`.
pub fn project_from_doc(raw: Option<&Value>) -> Option<Project> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    let title = s(raw.get("title"))?;
    let mut repos = Vec::new();
    if let Some(repos_raw) = raw.get("repos").and_then(Value::as_array) {
        for repo in repos_raw {
            if let Some(parsed) = project_repo_from_doc(Some(repo)) {
                repos.push(parsed);
            }
        }
    }
    Some(Project {
        id,
        title,
        repos,
        pinned: raw.get("pinned").and_then(Value::as_bool) == Some(true),
        archived: raw.get("archived").and_then(Value::as_bool) == Some(true),
        created_at: s(raw.get("created_at")),
        updated_at: s(raw.get("updated_at")),
    })
}

/// `projectsListFromDoc` — `{command:"list", projects, generated_at}`.
pub fn projects_list_from_doc(doc: &Value) -> Option<ProjectsListResult> {
    if !contract_allowed(doc) || !command_matches(doc, "list") {
        return None;
    }
    let raw_projects = doc.get("projects").and_then(Value::as_array)?;
    let mut projects = Vec::new();
    for raw in raw_projects {
        if let Some(project) = project_from_doc(Some(raw)) {
            projects.push(project);
        }
    }
    Some(ProjectsListResult {
        projects,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectShowFromDoc` — `{command:"show", project, generated_at}`.
pub fn project_show_from_doc(doc: &Value) -> Option<ProjectShowResult> {
    if !contract_allowed(doc) || !command_matches(doc, "show") {
        return None;
    }
    let project = project_from_doc(doc.get("project"))?;
    Some(ProjectShowResult {
        project,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectsDiscoverFromDoc`.
pub fn projects_discover_from_doc(doc: &Value) -> Option<ProjectsDiscoverResult> {
    if !contract_allowed(doc) || !command_matches(doc, "discover") {
        return None;
    }
    let repos_raw = doc.get("repos").and_then(Value::as_array)?;
    let skipped_raw = doc.get("skipped").and_then(Value::as_array)?;
    let mut repos = Vec::new();
    for raw in repos_raw {
        if !is_record(raw) {
            continue;
        }
        let (Some(cwd), Some(root)) = (s(raw.get("cwd")), s(raw.get("root"))) else {
            continue;
        };
        repos.push(DiscoveredRepo {
            cwd,
            root,
            remote: s(raw.get("remote")),
            registered_project_id: s(raw.get("registered_project_id")),
        });
    }
    let mut skipped = Vec::new();
    for raw in skipped_raw {
        if !is_record(raw) {
            continue;
        }
        let Some(cwd) = s(raw.get("cwd")) else {
            continue;
        };
        skipped.push(DiscoverSkipped {
            cwd,
            reason: s(raw.get("reason")).unwrap_or_else(|| "unknown".to_string()),
        });
    }
    Some(ProjectsDiscoverResult {
        repos,
        skipped,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectReposFromDoc` — `{command:"repos list", project_id, repos,
/// skipped}`.
pub fn project_repos_from_doc(doc: &Value) -> Option<ProjectReposResult> {
    if !contract_allowed(doc) {
        return None;
    }
    // The contract uses a two-word command for the repos subcommands.
    if let Some(doc_command) = doc.get("command").and_then(Value::as_str) {
        if doc_command != "repos list" {
            return None;
        }
    }
    let project_id = s(doc.get("project_id"))?;
    let repos_raw = doc.get("repos").and_then(Value::as_array)?;
    let skipped_raw = doc.get("skipped").and_then(Value::as_array)?;
    let mut repos = Vec::new();
    for raw in repos_raw {
        if !is_record(raw) {
            continue;
        }
        let Some(root) = s(raw.get("root")) else {
            continue;
        };
        repos.push(ProjectRepoLive {
            root,
            remote: s(raw.get("remote")),
            added_at: s(raw.get("added_at")),
            branch: s(raw.get("branch")),
            dirty: raw.get("dirty").and_then(Value::as_bool),
            has_submodules: raw.get("has_submodules").and_then(Value::as_bool),
        });
    }
    let mut skipped = Vec::new();
    for raw in skipped_raw {
        if !is_record(raw) {
            continue;
        }
        let Some(root) = s(raw.get("root")) else {
            continue;
        };
        skipped.push(ProjectRepoSkipped {
            root,
            reason: s(raw.get("reason")).unwrap_or_else(|| "unknown".to_string()),
        });
    }
    Some(ProjectReposResult {
        project_id,
        repos,
        skipped,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `settingsMapFromDoc` — string-valued entries only.
fn settings_map_from_doc(raw: Option<&Value>) -> Option<HashMap<String, String>> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let mut out = HashMap::new();
    if let Some(map) = raw.as_object() {
        for (key, value) in map {
            if let Some(v) = value.as_str() {
                out.insert(key.clone(), v.to_string());
            }
        }
    }
    Some(out)
}

/// `projectSettingsFromDoc` — `{command:"settings", op, project, …}`;
/// `op` must equal the requested op.
pub fn project_settings_from_doc(
    doc: &Value,
    op: &str,
) -> Option<ProjectSettingsResult> {
    if !contract_allowed(doc) || !command_matches(doc, "settings") {
        return None;
    }
    if doc.get("op").and_then(Value::as_str) != Some(op) {
        return None;
    }
    let project = s(doc.get("project"))?;
    Some(ProjectSettingsResult {
        op: op.to_string(),
        project,
        key: s(doc.get("key")),
        value: s(doc.get("value")),
        settings: settings_map_from_doc(doc.get("settings")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectMutationFromDoc` — shared `{project, command,
/// generated_at}` shape for `register`, `update`, flag setters and
/// `repos add|remove`; `command` is the requested command string
/// (two-word for the repos subcommands).
pub fn project_mutation_from_doc(
    doc: &Value,
    command: &str,
) -> Option<ProjectMutationResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if let Some(doc_command) = doc.get("command").and_then(Value::as_str) {
        if doc_command != command {
            return None;
        }
    }
    let project = project_from_doc(doc.get("project"))?;
    Some(ProjectMutationResult {
        project,
        command: command.to_string(),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------- argv builders (pure) ----------------------- */

fn trimmed_nonempty(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Public trim-or-none for view-layer arg building.
pub fn trimmed_nonempty_pub(raw: &str) -> Option<String> {
    trimmed_nonempty(raw)
}

/// `projectsListArgs` — `["--all"]` includes archived projects.
pub fn projects_list_args(all: bool) -> Vec<String> {
    if all {
        vec!["--all".to_string()]
    } else {
        Vec::new()
    }
}

/// `projectsShowArgs`.
pub fn projects_show_args(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// `projectsDiscoverArgs` — no args.
pub fn projects_discover_args() -> Vec<String> {
    Vec::new()
}

/// `projectsRegisterArgs` — `{path, title?, id?}`; the repo path is
/// the positional argument.
pub fn projects_register_args(path: &str, title: Option<&str>, id: Option<&str>) -> Vec<String> {
    let mut args = vec![path.to_string()];
    if let Some(title) = title.and_then(trimmed_nonempty) {
        args.push("--title".to_string());
        args.push(title);
    }
    if let Some(id) = id.and_then(trimmed_nonempty) {
        args.push("--id".to_string());
        args.push(id);
    }
    args
}

/// `ProjectsUpdateOptions` — title/pin/archive/repo membership in
/// one locked write.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectsUpdateOptions {
    pub title: Option<String>,
    /// true → `--pinned`, false → `--unpinned`, None → neither.
    pub pinned: Option<bool>,
    /// true → `--archived`, false → `--unarchived`, None → neither.
    pub archived: Option<bool>,
    pub repo_add: Vec<String>,
    pub repo_remove: Vec<String>,
}

/// `projectsUpdateArgs`.
pub fn projects_update_args(id: &str, opts: &ProjectsUpdateOptions) -> Vec<String> {
    let mut args = vec![id.to_string()];
    if let Some(title) = opts.title.as_deref().and_then(trimmed_nonempty) {
        args.push("--title".to_string());
        args.push(title);
    }
    match opts.pinned {
        Some(true) => args.push("--pinned".to_string()),
        Some(false) => args.push("--unpinned".to_string()),
        None => {}
    }
    match opts.archived {
        Some(true) => args.push("--archived".to_string()),
        Some(false) => args.push("--unarchived".to_string()),
        None => {}
    }
    for path in &opts.repo_add {
        if trimmed_nonempty(path).is_some() {
            args.push("--repo-add".to_string());
            args.push(path.clone());
        }
    }
    for path in &opts.repo_remove {
        if trimmed_nonempty(path).is_some() {
            args.push("--repo-remove".to_string());
            args.push(path.clone());
        }
    }
    args
}

/// `ProjectsFlag` — the flag setter words; the word IS the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectsFlag {
    Archive,
    Unarchive,
    Pin,
    Unpin,
}

impl ProjectsFlag {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Archive => "archive",
            Self::Unarchive => "unarchive",
            Self::Pin => "pin",
            Self::Unpin => "unpin",
        }
    }
}

/// `projectsFlagArgs`.
pub fn projects_flag_args(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// `projectsSettingsGetArgs` — `["get", id, key?]`.
pub fn projects_settings_get_args(id: &str, key: Option<&str>) -> Vec<String> {
    let mut args = vec!["get".to_string(), id.to_string()];
    if let Some(key) = key.and_then(trimmed_nonempty) {
        args.push(key);
    }
    args
}

/// `projectsSettingsSetArgs` — `["set", id, key, ...value_parts]`;
/// the plugin joins remaining args with spaces, so `value_parts`
/// are pushed verbatim.
pub fn projects_settings_set_args(id: &str, key: &str, value_parts: &[String]) -> Vec<String> {
    let mut args = vec!["set".to_string(), id.to_string(), key.to_string()];
    args.extend(value_parts.iter().cloned());
    args
}

/// `projectsSettingsUnsetArgs` — `["unset", id, key]`.
pub fn projects_settings_unset_args(id: &str, key: &str) -> Vec<String> {
    vec!["unset".to_string(), id.to_string(), key.to_string()]
}

/// `projectsReposListArgs` — `["list", id]` (command `"repos"`).
pub fn projects_repos_list_args(id: &str) -> Vec<String> {
    vec!["list".to_string(), id.to_string()]
}

/// `projectsReposPathsArgs` — `[action, id, --path DIR…]`
/// (repeatable).
pub fn projects_repos_paths_args(action: &str, id: &str, paths: &[String]) -> Vec<String> {
    let mut args = vec![action.to_string(), id.to_string()];
    for path in paths {
        if trimmed_nonempty(path).is_some() {
            args.push("--path".to_string());
            args.push(path.clone());
        }
    }
    args
}

/* ------------------------------ store --------------------------------- */

/// `ProjectsStore` — the module-level `capabilityCache` /
/// `capabilityInflight` pair shared by both projects surfaces:
/// per-machine probe documents with the 30 s ok / 10 s err TTLs and
/// inflight dedup.
#[derive(Debug, Default)]
pub struct ProjectsStore {
    /// `capabilityCache` — `(cap, fetched_at_ms)`; `None` cap = cached
    /// failure (the TS caches `null` on ANY probe failure).
    capabilities: HashMap<String, (Option<ProjectsCapability>, u64)>,
    /// `capabilityInflight` — machines with a probe in flight.
    inflight: HashSet<String>,
}

impl ProjectsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// A cached capability entry still inside its TTL — `Some(Some)`
    /// ok doc, `Some(None)` cached failure, `None` = probe/expired.
    pub fn cached_capability(
        &self,
        machine: &str,
        now_ms: u64,
    ) -> Option<Option<ProjectsCapability>> {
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
        self.inflight.insert(machine.to_string())
    }

    /// Probe settled — release the inflight slot.
    pub fn end_capability_probe(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    /// Cache a probe verdict with its fetch timestamp — ANY failure
    /// caches `None` like the TS catch-all.
    pub fn cache_capability(
        &mut self,
        machine: &str,
        cap: Option<ProjectsCapability>,
        now_ms: u64,
    ) {
        self.capabilities.insert(machine.to_string(), (cap, now_ms));
    }

    /// Drop machines that left the machine list.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.capabilities.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
    }
}

/* --------------------------- fetch helpers ----------------------------- */

/// `badOutput(what)` — the TS parse-miss error text; the view layer
/// classifies it as `plugin_bad_output`.
pub fn bad_output(what: &str) -> String {
    format!("projects plugin returned an unrecognized {what} document")
}

/* ------------------------- presentation helpers ------------------------ */

/// `formatTime` — ISO → `YYYY-MM-DD HH:MM` like the shared
/// `handoffs::format_time`; invalid/empty → the raw string / `—`.
pub fn format_time(iso: Option<&str>) -> String {
    crate::handoffs::format_time(iso)
}

/// `UNSUPPORTED_TEXT` — the capability-gate empty row.
pub const UNSUPPORTED_TEXT: &str = "not supported by this plugin version";

/* ------------------------- dialog view state -------------------------- */

/// `ProjectsField` — the visible text inputs in render order, used by
/// `dialog_field_count`/`dialog_field_text` plumbing. Selects and
/// switches are pointer-only like the other plugin dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectsField {
    /// Detail "Title" rename draft (only when `update` is advertised).
    TitleDraft,
    /// Detail repo-paths textarea, one path per line (only when a
    /// repos mutation is advertised AND the repos list loaded).
    RepoPaths,
    /// Detail settings key (only when `settings set` is advertised).
    SettingKey,
    /// Detail settings value.
    SettingValue,
    /// Register form repo path.
    RegisterPath,
    /// Register form title.
    RegisterTitle,
    /// Register form id.
    RegisterId,
}

/// `DetailSection`'s per-project load state — keyed by `project_id`;
/// the view clears + refetches when the selection or the capability
/// verdict changes (the TS `useEffect([loadRepos, loadSettings,
/// reposSupported, settingsSupported, refreshKey])`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsDetailState {
    pub project_id: String,
    /* ---- repos ---- */
    pub repos: Option<ProjectReposResult>,
    pub repos_loading: bool,
    pub repos_error: Option<String>,
    /// Issued-key of the last `repos list` call —
    /// `project_id|supported|refresh_key`; a mismatch re-issues.
    pub repos_issued_key: Option<String>,
    /* ---- settings ---- */
    pub settings: Option<ProjectSettingsResult>,
    pub settings_loading: bool,
    pub settings_error: Option<String>,
    /// Same issued-key rule for `settings get`.
    pub settings_issued_key: Option<String>,
    /// Shared `useProjectsMutation` busy flag — every detail mutation
    /// (rename, flags, repos add/remove, settings set/unset) shares
    /// it like the TS hook.
    pub mutation_busy: bool,
}

/// `DiscoverSection` state — user-triggered only (no auto-load);
/// failures surface as toasts, never inline.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectsDiscoverState {
    pub result: Option<ProjectsDiscoverResult>,
    pub loading: bool,
    /// Root with a register call in flight (`busyRoot`) — disables
    /// every row's Register button.
    pub busy_root: Option<String>,
}

/// `RegisterSection` state — the whole section renders only when
/// `register` is advertised (`canRegister === true`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectsRegisterForm {
    pub path: String,
    pub title: String,
    pub id: String,
    pub busy: bool,
}

/// `ProjectsDialog` — the modal view state mirroring every `useState`
/// slot of `ProjectsSurface`. Capability is NOT stored here: the view
/// resolves it through `ProjectsStore`'s probe cache (the TS
/// module-level `capabilityCache`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectsDialog {
    pub machine: String,
    /* ---- list ---- */
    /// `showArchived` switch — included in the list args (`--all`).
    pub show_archived: bool,
    pub list: Option<ProjectsListResult>,
    pub list_loading: bool,
    pub list_error: Option<String>,
    /// Issued-key of the last `list` call — `show_archived`;
    /// `None` = never fetched / refresh pending.
    pub list_issued_key: Option<String>,
    pub selected_id: Option<String>,
    /// `refreshKey` — bumped by refresh/mutations/registrations; the
    /// TS effect clears `list`+`selectedId` and refetches on every
    /// bump, so [`Self::refresh_all`] mirrors that collapse.
    pub refresh_key: u64,
    /* ---- detail (per selected project) ---- */
    pub detail: Option<ProjectsDetailState>,
    /// `titleDraft` — resets to `project.title` when the project
    /// id/title changes (the TS `useEffect([project.id,
    /// project.title])`); `title_draft_key` records the dep tuple.
    pub title_draft: String,
    pub title_draft_key: Option<String>,
    /// `repoPaths`/`settingKey`/`settingValue` — DetailSection
    /// `useState` that persists across project switches but resets
    /// when the section unmounts (selection → null, i.e. every
    /// refresh).
    pub repo_paths: String,
    pub setting_key: String,
    pub setting_value: String,
    /* ---- discover + register ---- */
    pub discover: ProjectsDiscoverState,
    pub register: ProjectsRegisterForm,
}

impl ProjectsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            show_archived: false,
            list: None,
            list_loading: false,
            list_error: None,
            list_issued_key: None,
            selected_id: None,
            refresh_key: 0,
            detail: None,
            title_draft: String::new(),
            title_draft_key: None,
            repo_paths: String::new(),
            setting_key: String::new(),
            setting_value: String::new(),
            discover: ProjectsDiscoverState::default(),
            register: ProjectsRegisterForm::default(),
        }
    }

    /* ---------- selection ---------- */

    /// `selected` — the list project matching `selected_id`.
    pub fn selected_project<'a>(
        &self,
        list: Option<&'a ProjectsListResult>,
    ) -> Option<&'a Project> {
        let id = self.selected_id.as_deref()?;
        list?.projects.iter().find(|p| p.id == id)
    }

    /// `onSelect` — always sets (no toggle; clicking the selected row
    /// keeps it selected).
    pub fn select(&mut self, id: &str) {
        self.selected_id = Some(id.to_string());
    }

    /// After a `list` result lands — the TS keeps the selection only
    /// while the id still exists; otherwise the picker stays empty
    /// (unlike the scripts surface there is NO auto-pick of the first
    /// project).
    pub fn reconcile_selection(&mut self) {
        let valid = self
            .selected_id
            .as_deref()
            .is_some_and(|id| {
                self.list
                    .as_ref()
                    .is_some_and(|l| l.projects.iter().any(|p| p.id == id))
            });
        if !valid {
            self.selected_id = None;
        }
    }

    /* ---------- refresh ---------- */

    /// `bump`/`refreshAll` — the TS `refreshKey` effect clears `list`
    /// and `selectedId` and refetches; DetailSection unmounts, so
    /// every detail/form field resets.
    pub fn refresh_all(&mut self) {
        self.refresh_key += 1;
        self.list = None;
        self.list_loading = false;
        self.list_error = None;
        self.list_issued_key = None;
        self.selected_id = None;
        self.detail = None;
        self.title_draft.clear();
        self.title_draft_key = None;
        self.repo_paths.clear();
        self.setting_key.clear();
        self.setting_value.clear();
    }

    /// The `showArchived` switch — `loadList` deps change → same
    /// collapse as a refresh.
    pub fn set_show_archived(&mut self, show: bool) {
        if self.show_archived == show {
            return;
        }
        self.show_archived = show;
        self.refresh_all();
    }

    /// `list` issue key — the `loadList` dep tuple `(showArchived)`;
    /// refresh bumps surface as `list_issued_key = None`.
    pub fn list_params_key(&self) -> String {
        format!("{:?}", self.show_archived)
    }

    /// `fetchProjectsList` options from the switch.
    pub fn list_all(&self) -> bool {
        self.show_archived
    }

    /* ---------- detail ---------- */

    /// The detail `useEffect` dep key for one section —
    /// `project_id|supported|refresh_key`; `supported` is the
    /// tri-state resolved by the view (`true` only issues).
    pub fn detail_section_key(
        project_id: &str,
        supported: bool,
        refresh_key: u64,
    ) -> String {
        format!("{project_id}|{supported}|{refresh_key}")
    }

    /// `titleDraft` sync — the TS `useEffect([project.id,
    /// project.title])`: reseed when the dep tuple changes.
    pub fn sync_title_draft(&mut self, project: &Project) {
        let key = format!("{}\n{}", project.id, project.title);
        if self.title_draft_key.as_deref() != Some(key.as_str()) {
            self.title_draft_key = Some(key);
            self.title_draft = project.title.clone();
        }
    }

    /// `parsedRepoPaths` — non-empty trimmed lines of the textarea.
    pub fn parsed_repo_paths(&self) -> Vec<String> {
        self.repo_paths
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }

    /* ---------- mutation validity ---------- */

    /// Rename `disabled` — empty draft or unchanged title.
    pub fn rename_disabled(&self, project: &Project) -> bool {
        let draft = self.title_draft.trim();
        draft.is_empty() || draft == project.title
    }

    /// Rename submit options — `{title: titleDraft.trim()}`.
    pub fn rename_options(&self) -> ProjectsUpdateOptions {
        ProjectsUpdateOptions {
            title: Some(self.title_draft.trim().to_string()),
            ..ProjectsUpdateOptions::default()
        }
    }

    /// Repo add/remove `disabled` — no parsed paths.
    pub fn repo_paths_disabled(&self) -> bool {
        self.parsed_repo_paths().is_empty()
    }

    /// Settings set `disabled` — empty key or empty value (the TS
    /// checks `trim() === ""` on both but sends `settingValue`
    /// verbatim).
    pub fn settings_set_disabled(&self) -> bool {
        self.setting_key.trim().is_empty() || self.setting_value.trim().is_empty()
    }

    /* ---------- busy / close guards ---------- */

    /// Any in-flight mutation — the view's `close_blocked` refuses
    /// to dismiss the dialog mid-write.
    pub fn busy(&self) -> bool {
        self.register.busy
            || self.discover.busy_root.is_some()
            || self
                .detail
                .as_ref()
                .is_some_and(|d| d.mutation_busy)
    }

    /* ---------- field plumbing ---------- */

    /// The visible text inputs in render order. `cap` gates every
    /// mutation-gated field (`None` covers both "still probing" and
    /// "probe failed" — neither advertises mutations, like the TS
    /// `cap === null | undefined` branches); `detail` carries the
    /// repos-loaded flag the repo-paths textarea needs. When no
    /// project is selected the detail fields are absent (the TS
    /// unmounts DetailSection).
    pub fn field_specs(
        &self,
        cap: Option<&ProjectsCapability>,
        detail: Option<&ProjectsDetailState>,
    ) -> Vec<ProjectsField> {
        let mut fields = Vec::new();
        // `cap` flattening: `None` = probing or failed probe — both
        // resolve every `supportsMutation` to non-true like the TS.
        let lookup = cap.map(Some);
        if detail.is_some() {
            // Rename — `canUpdate === true`.
            if supports_mutation(lookup, "update") == Some(true) {
                fields.push(ProjectsField::TitleDraft);
            }
            // Repo paths — rendered inside the `repos !== null`
            // branch and only when an add/remove mutation is
            // advertised.
            let repos_mut = supports_mutation(lookup, "repos add") == Some(true)
                || supports_mutation(lookup, "repos remove") == Some(true);
            if repos_mut && detail.is_some_and(|d| d.repos.is_some()) {
                fields.push(ProjectsField::RepoPaths);
            }
            // Settings set — `canSettingsMutation("settings set")`.
            if supports_mutation(lookup, "settings set") == Some(true) {
                fields.push(ProjectsField::SettingKey);
                fields.push(ProjectsField::SettingValue);
            }
        }
        // Register section — the whole section renders only when
        // `register` is advertised (`canRegister === true`).
        if supports_mutation(lookup, "register") == Some(true) {
            fields.push(ProjectsField::RegisterPath);
            fields.push(ProjectsField::RegisterTitle);
            fields.push(ProjectsField::RegisterId);
        }
        fields
    }

    /// `field_specs` field → its current text.
    pub fn field_text(&self, field: ProjectsField) -> &str {
        match field {
            ProjectsField::TitleDraft => &self.title_draft,
            ProjectsField::RepoPaths => &self.repo_paths,
            ProjectsField::SettingKey => &self.setting_key,
            ProjectsField::SettingValue => &self.setting_value,
            ProjectsField::RegisterPath => &self.register.path,
            ProjectsField::RegisterTitle => &self.register.title,
            ProjectsField::RegisterId => &self.register.id,
        }
    }

    /// `field_specs` field → mutable slot for edits.
    pub fn field_slot(&mut self, field: ProjectsField) -> &mut String {
        match field {
            ProjectsField::TitleDraft => &mut self.title_draft,
            ProjectsField::RepoPaths => &mut self.repo_paths,
            ProjectsField::SettingKey => &mut self.setting_key,
            ProjectsField::SettingValue => &mut self.setting_value,
            ProjectsField::RegisterPath => &mut self.register.path,
            ProjectsField::RegisterTitle => &mut self.register.title,
            ProjectsField::RegisterId => &mut self.register.id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project_json() -> Value {
        json!({
            "id": "web",
            "title": "Web App",
            "repos": [{
                "root": "/repo/web",
                "remote": "github.com/acme/web",
                "added_at": "2026-01-01T00:00:00Z"
            }],
            "pinned": true,
            "archived": false,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-02T00:00:00Z"
        })
    }

    #[test]
    fn list_parses_projects_and_rejects_foreign_contract() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "list",
            "projects": [project_json()],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let list = projects_list_from_doc(&doc).unwrap();
        assert_eq!(list.projects.len(), 1);
        assert_eq!(list.projects[0].id, "web");
        assert!(list.projects[0].pinned);
        assert_eq!(list.projects[0].repos[0].root, "/repo/web");

        let foreign = json!({
            "contract": "herdr-plugins.other/v1",
            "command": "list",
            "projects": []
        });
        assert!(projects_list_from_doc(&foreign).is_none());

        let wrong_command = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "show",
            "projects": []
        });
        assert!(projects_list_from_doc(&wrong_command).is_none());
    }

    #[test]
    fn repos_list_parses_live_fields_and_skipped() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "repos list",
            "project_id": "web",
            "repos": [{
                "root": "/repo/web",
                "remote": "github.com/acme/web",
                "added_at": "2026-01-01T00:00:00Z",
                "branch": "main",
                "dirty": true,
                "has_submodules": null
            }],
            "skipped": [{"root": "/repo/gone", "reason": "not_a_repo"}],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let repos = project_repos_from_doc(&doc).unwrap();
        assert_eq!(repos.project_id, "web");
        assert_eq!(repos.repos[0].branch.as_deref(), Some("main"));
        assert_eq!(repos.repos[0].dirty, Some(true));
        assert_eq!(repos.repos[0].has_submodules, None);
        assert_eq!(repos.skipped[0].reason, "not_a_repo");
    }

    #[test]
    fn settings_doc_requires_matching_op() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "settings",
            "op": "get",
            "project": "web",
            "settings": {"display.title": "Web", "n": 3},
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let get = project_settings_from_doc(&doc, "get").unwrap();
        assert_eq!(get.settings.as_ref().unwrap()["display.title"], "Web");
        assert_eq!(get.settings.as_ref().unwrap().len(), 1);
        assert!(project_settings_from_doc(&doc, "set").is_none());
    }

    #[test]
    fn mutation_doc_parses_project_payload() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "repos add",
            "project": project_json(),
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let result = project_mutation_from_doc(&doc, "repos add").unwrap();
        assert_eq!(result.project.id, "web");
        assert!(project_mutation_from_doc(&doc, "repos remove").is_none());
    }

    #[test]
    fn capability_requires_projects_contract() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "commands": ["list", "settings"],
            "mutation_commands": ["settings set", "repos add"],
            "read_only": false
        });
        let cap = projects_capability_from_doc(&doc).unwrap();
        assert!(cap.commands.contains("list"));
        assert!(cap.mutation_commands.contains("settings set"));
        assert!(!cap.read_only);

        let lookup = Some(Some(&cap));
        assert_eq!(supports(lookup, "list"), Some(true));
        assert_eq!(supports(lookup, "scripts"), Some(false));
        assert_eq!(supports_mutation(lookup, "settings set"), Some(true));
        assert_eq!(supports_mutation(lookup, "settings"), Some(false));
        assert_eq!(supports(None, "list"), None);
        assert_eq!(supports(Some(None), "list"), Some(false));
    }

    #[test]
    fn argv_builders_match_contract() {
        assert_eq!(projects_list_args(false), Vec::<String>::new());
        assert_eq!(projects_list_args(true), vec!["--all"]);
        assert_eq!(projects_show_args("web"), vec!["web"]);
        assert_eq!(projects_discover_args(), Vec::<String>::new());
        assert_eq!(
            projects_register_args("/repo", Some(" Web "), Some("web")),
            vec!["/repo", "--title", "Web", "--id", "web"]
        );
        assert_eq!(
            projects_register_args("/repo", Some("  "), None),
            vec!["/repo"]
        );
        let update = projects_update_args(
            "web",
            &ProjectsUpdateOptions {
                title: Some("New".to_string()),
                pinned: Some(true),
                archived: Some(false),
                repo_add: vec!["/a".to_string(), " ".to_string()],
                repo_remove: vec!["/b".to_string()],
            },
        );
        assert_eq!(
            update,
            vec![
                "web", "--title", "New", "--pinned", "--unarchived",
                "--repo-add", "/a", "--repo-remove", "/b"
            ]
        );
        assert_eq!(projects_flag_args("web"), vec!["web"]);
        assert_eq!(
            projects_settings_get_args("web", Some("k")),
            vec!["get", "web", "k"]
        );
        assert_eq!(
            projects_settings_get_args("web", None),
            vec!["get", "web"]
        );
        assert_eq!(
            projects_settings_set_args("web", "k", &["v1".to_string(), "v2".to_string()]),
            vec!["set", "web", "k", "v1", "v2"]
        );
        assert_eq!(
            projects_settings_unset_args("web", "k"),
            vec!["unset", "web", "k"]
        );
        assert_eq!(projects_repos_list_args("web"), vec!["list", "web"]);
        assert_eq!(
            projects_repos_paths_args("add", "web", &["/a".to_string(), " ".to_string()]),
            vec!["add", "web", "--path", "/a"]
        );
    }

    #[test]
    fn classify_preserves_known_kinds_and_degrades_unknown() {
        let classified = classify_projects_error(
            "repo_ambiguous",
            "multiple repos",
            Some(&json!({"repos": ["/a", "/b"]})),
        );
        match classified {
            ClassifiedProjectsError::Plugin { code, fields, .. } => {
                assert_eq!(code, "repo_ambiguous");
                assert_eq!(
                    fields.unwrap()["repos"],
                    json!(["/a", "/b"])
                );
            }
            _ => panic!("expected plugin error"),
        }
        let unknown = classify_projects_error("something_new", "d", None);
        assert!(matches!(
            unknown,
            ClassifiedProjectsError::Plugin { code, .. } if code == "plugin_error"
        ));
        let boundary = classify_projects_error("plugin_not_installed", "d", None);
        assert!(matches!(
            boundary,
            ClassifiedProjectsError::Unavailable {
                reason: ProjectsUnavailableReason::NotInstalled,
                ..
            }
        ));
    }

    #[test]
    fn discover_parses_repos_and_skipped() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "discover",
            "repos": [{
                "cwd": "/repo/web/sub",
                "root": "/repo/web",
                "remote": "github.com/acme/web",
                "registered_project_id": null
            }],
            "skipped": [{"cwd": "/tmp", "reason": "not_a_repo"}],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let result = projects_discover_from_doc(&doc).unwrap();
        assert_eq!(result.repos[0].root, "/repo/web");
        assert_eq!(result.repos[0].registered_project_id, None);
        assert_eq!(result.skipped[0].cwd, "/tmp");
    }

    #[test]
    fn dialog_refresh_collapses_selection_and_fields() {
        let mut d = ProjectsDialog::new("local");
        d.show_archived = true;
        d.selected_id = Some("web".to_string());
        d.detail = Some(ProjectsDetailState {
            project_id: "web".to_string(),
            repos: None,
            repos_loading: false,
            repos_error: None,
            repos_issued_key: None,
            settings: None,
            settings_loading: false,
            settings_error: None,
            settings_issued_key: None,
            mutation_busy: false,
        });
        d.title_draft = "Web App".to_string();
        d.repo_paths = "/a\n/b".to_string();
        d.refresh_all();
        assert_eq!(d.refresh_key, 1);
        assert!(d.selected_id.is_none());
        assert!(d.detail.is_none());
        assert!(d.repo_paths.is_empty());
        assert!(d.list_issued_key.is_none());
    }

    #[test]
    fn field_specs_follow_capability_gates() {
        let mut d = ProjectsDialog::new("local");
        d.detail = Some(ProjectsDetailState {
            project_id: "web".to_string(),
            repos: Some(ProjectReposResult {
                project_id: "web".to_string(),
                repos: vec![],
                skipped: vec![],
                generated_at: None,
            }),
            repos_loading: false,
            repos_error: None,
            repos_issued_key: None,
            settings: None,
            settings_loading: false,
            settings_error: None,
            settings_issued_key: None,
            mutation_busy: false,
        });
        // No capability → only nothing mutation-gated.
        assert!(d.field_specs(None, d.detail.as_ref()).is_empty());
        let cap = ProjectsCapability {
            contract_ok: true,
            contract: "herdr-plugins.projects/v1".to_string(),
            commands: ["list".to_string()].into_iter().collect(),
            mutation_commands: [
                "update".to_string(),
                "repos add".to_string(),
                "settings set".to_string(),
                "register".to_string(),
            ]
            .into_iter()
            .collect(),
            read_only: false,
        };
        let fields = d.field_specs(Some(&cap), d.detail.as_ref());
        assert_eq!(
            fields,
            vec![
                ProjectsField::TitleDraft,
                ProjectsField::RepoPaths,
                ProjectsField::SettingKey,
                ProjectsField::SettingValue,
                ProjectsField::RegisterPath,
                ProjectsField::RegisterTitle,
                ProjectsField::RegisterId,
            ]
        );
        // Repos not loaded → RepoPaths hidden.
        d.detail.as_mut().unwrap().repos = None;
        let fields = d.field_specs(Some(&cap), d.detail.as_ref());
        assert!(!fields.contains(&ProjectsField::RepoPaths));
    }
}
