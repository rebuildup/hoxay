//! Projects registry state layer (issue #252; CPUI leg of issue
//! #939) — the Rust port of `src/shell/plugins/code/projects.ts`, mirroring the
//! `project_scripts.rs`/`secrets.rs` staged-reference pattern.
//!
//! `rebuildup.projects` on the host owns the session/host-scoped
//! project registry through the `herdr-plugins.projects/v1`
//! contract, pinned at rebuildup/hoxay-plugins@2dcb2abf: `list`,
//! `show`, `discover`, `register`, `update`,
//! `archive`/`unarchive`/`pin`/`unpin`, `settings get|set|unset`,
//! `repos list|add|remove`, `capability`. Registry state is
//! host-global (not pane-scoped), so every call takes only
//! `machine`. `capability.commands` advertises top-level words
//! only; mutations gate on `mutation_commands` entries that carry
//! the subcommand (`"settings set"`, `"repos add"`, …).
//!
//! All documents are defensive projections: foreign contracts, a
//! missing or mismatched `command`/`op`, and malformed payloads
//! reject rather than render as fake data. The `scripts *`
//! commands belong to issue #253 (`project_scripts.rs`) and are
//! not consumed here — though their error kinds stay in the shared
//! classifier so a script error is never degraded.
//!
//! Like the sibling stores this is pure state: `plugin_call` frame
//! issuance stays in the view/host (#940). The shared capability
//! probe (`ProjectsCapability`, `ProjectsCapabilityCache`) and the
//! boundary classifier types live in `project_scripts.rs`; this
//! module adds the registry document parsers, the mutation argv
//! builders and `classify_projects_error` with the full contract
//! kind set.

use serde_json::Value;

use crate::inbox::plugin_boundary_reason;
use crate::project_scripts::{ProjectsCapability, ProjectsError, ProjectsUnavailableReason};

pub const PROJECTS_PLUGIN_ID: &str = "rebuildup.projects";
pub const PROJECTS_CONTRACT_PREFIX: &str = "herdr-plugins.projects/";

/* ------------------------------ helpers ------------------------------- */

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn s(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn bool_opt(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool) == Some(true)
}

/* --------------------------- error kinds ------------------------------ */

/// `PROJECTS_ERROR_KINDS` — contract `error.kind` values preserved
/// through plugin_call (projects-v1 @2dcb2abf): registry kinds, git
/// kinds surfaced by repo resolution, the script kinds shared with
/// #253, the shell-family resolution kinds, and the pane-scoped
/// kinds reachable via scripts run/stop.
const PROJECTS_ERROR_KINDS: [&str; 27] = [
    // registry
    "project_not_found",
    "project_exists",
    "repo_already_registered",
    "repo_not_found",
    "invalid_project_id",
    "settings_key_not_allowed",
    // git contract kinds (resolveRepo / live inspection)
    "not_a_repo",
    "bare_repo",
    "git_missing",
    "git_error",
    "timeout",
    "usage",
    // script contract kinds (shared with #253)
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
    // Shell-family resolution kinds (#67)
    "shell_unknown",
    "not_a_shell",
    "invalid_shell",
    // pane-scoped kinds reachable via scripts run/stop
    "pane_not_found",
    "no_pane_cwd",
];

/// `classifyProjectsError` — boundary codes map to unavailable
/// reasons; every known plugin kind keeps its code verbatim;
/// unknown codes degrade to `plugin_error` rather than collapsing
/// into a fake success. `fields` carries the bounded contract
/// extras forwarded by the bridge in `ApiError.fields` (issue
/// #257) — verbatim object or absent.
pub fn classify_projects_error(code: &str, detail: &str, fields: Option<&Value>) -> ProjectsError {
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

/// `pluginErrorLabel` — the surface's plugin-kind → label table
/// (registry + git + usage kinds the registry surface can meet;
/// script kinds keep their generic fallback).
fn plugin_error_label(code: &str) -> String {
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

/// `UNAVAILABLE_LABELS` — the surface's unavailable-reason labels.
pub fn unavailable_label(reason: ProjectsUnavailableReason) -> &'static str {
    match reason {
        ProjectsUnavailableReason::NotInstalled => "projects plugin not installed",
        ProjectsUnavailableReason::Disabled => "projects plugin disabled",
        ProjectsUnavailableReason::Incompatible => "projects contract incompatible",
        ProjectsUnavailableReason::Unreachable => "projects host unreachable",
        ProjectsUnavailableReason::Error => "projects unavailable",
    }
}

/// `projectsErrorText` — one-line classified reason for a failed
/// projects call: `"{unavailable label}[ — detail]"` or
/// `"{plugin label}[ — detail]"`.
pub fn projects_error_text(error: &ProjectsError) -> String {
    match error {
        ProjectsError::Unavailable { reason, detail } => {
            let mut base = unavailable_label(*reason).to_string();
            if !detail.is_empty() {
                base.push_str(&format!(" — {detail}"));
            }
            base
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

/* ------------------------------ model -------------------------------- */

/// `ProjectRepo` — stored repo membership.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ProjectRepo {
    pub root: String,
    /// Normalized `host/path` remote identity (#69); `None` without
    /// a remote.
    pub remote: Option<String>,
    pub added_at: Option<String>,
}

/// `Project` — one registry entry.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub repos: Vec<ProjectRepo>,
    pub pinned: bool,
    pub archived: bool,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// `ProjectsListResult` — `list` document (`{command:"list",
/// projects, generated_at}`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectsList {
    pub projects: Vec<Project>,
    pub generated_at: Option<String>,
}

/// `ProjectShowResult` — `show` document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectShow {
    pub project: Project,
    pub generated_at: Option<String>,
}

/// `DiscoveredRepo` — one git repo discovered from session pane
/// cwds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiscoveredRepo {
    pub cwd: String,
    pub root: String,
    /// Remote identity, path case preserved verbatim (#69).
    pub remote: Option<String>,
    /// Project id owning this repo root, or `None` when
    /// unregistered.
    pub registered_project_id: Option<String>,
}

/// `DiscoverSkipped` — a pane cwd that could not be inspected.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DiscoverSkipped {
    pub cwd: String,
    pub reason: String,
}

/// `ProjectsDiscoverResult` — `discover` document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectsDiscover {
    pub repos: Vec<DiscoveredRepo>,
    pub skipped: Vec<DiscoverSkipped>,
    pub generated_at: Option<String>,
}

/// `ProjectRepoLive` — `repos list` row: stored membership plus
/// live git inspection.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ProjectRepoLive {
    pub root: String,
    pub remote: Option<String>,
    pub added_at: Option<String>,
    /// Live branch name; `None` when the checkout is unreachable.
    pub branch: Option<String>,
    /// Live dirty flag; `None` when the checkout is unreachable.
    pub dirty: Option<bool>,
    /// Live submodule probe (#69 tri-state): `Some(true)` =
    /// submodules present, `Some(false)` = probed and none,
    /// `None` = unknown — never reported as `false`.
    pub has_submodules: Option<bool>,
}

/// `ProjectRepoSkipped` — a registered root whose live inspection
/// failed.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ProjectRepoSkipped {
    pub root: String,
    pub reason: String,
}

/// `ProjectReposResult` — `repos list` document
/// (`{command:"repos list", project_id, repos, skipped}`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectRepos {
    pub project_id: String,
    pub repos: Vec<ProjectRepoLive>,
    pub skipped: Vec<ProjectRepoSkipped>,
    pub generated_at: Option<String>,
}

/// `ProjectSettingsResult` — `settings` document. Whole-map `get`
/// carries `settings`; key `get` carries `key`/`value` (value
/// `None` when unset); `set`/`unset` echo the resulting map.
/// `settings` preserves document order (the view renders
/// `Object.entries` order).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectSettings {
    /// `op` — `"get"` | `"set"` | `"unset"` | foreign word.
    pub op: String,
    pub project: String,
    pub key: Option<String>,
    pub value: Option<String>,
    /// Present on whole-map get and on set/unset responses.
    pub settings: Option<Vec<(String, String)>>,
    pub generated_at: Option<String>,
}

/// `ProjectDocResult` — mutation documents that return a `project`
/// payload (`register`, `update`, flag setters, `repos add|remove`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectDoc {
    pub project: Project,
    pub command: String,
    pub generated_at: Option<String>,
}

/* --------------------------- doc parsers ------------------------------ */

/// Contract guard shared by every document parser: foreign
/// contracts reject.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(PROJECTS_CONTRACT_PREFIX),
    }
}

/// `commandMatches` — `command` must match the requested top-level
/// word when present.
fn command_matches(doc: &Value, command: &str) -> bool {
    match doc.get("command").and_then(Value::as_str) {
        None => true,
        Some(c) => c == command,
    }
}

fn project_repo_from_doc(raw: &Value) -> Option<ProjectRepo> {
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

fn project_from_doc(raw: &Value) -> Option<Project> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    let title = s(raw.get("title"))?;
    let repos = raw
        .get("repos")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(project_repo_from_doc).collect())
        .unwrap_or_default();
    Some(Project {
        id,
        title,
        repos,
        pinned: bool_opt(raw.get("pinned")),
        archived: bool_opt(raw.get("archived")),
        created_at: s(raw.get("created_at")),
        updated_at: s(raw.get("updated_at")),
    })
}

/// `projectsListFromDoc` — `list` document:
/// `{command:"list", projects, generated_at}`.
pub fn projects_list_from_doc(doc: &Value) -> Option<ProjectsList> {
    if !contract_allowed(doc) || !command_matches(doc, "list") {
        return None;
    }
    let raw_projects = doc.get("projects")?.as_array()?;
    let projects = raw_projects.iter().filter_map(project_from_doc).collect();
    Some(ProjectsList {
        projects,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectShowFromDoc` — `show` document:
/// `{command:"show", project, generated_at}`.
pub fn project_show_from_doc(doc: &Value) -> Option<ProjectShow> {
    if !contract_allowed(doc) || !command_matches(doc, "show") {
        return None;
    }
    let project = project_from_doc(doc.get("project")?)?;
    Some(ProjectShow {
        project,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectsDiscoverFromDoc` — `discover` document.
pub fn projects_discover_from_doc(doc: &Value) -> Option<ProjectsDiscover> {
    if !contract_allowed(doc) || !command_matches(doc, "discover") {
        return None;
    }
    let repos_raw = doc.get("repos")?.as_array()?;
    let skipped_raw = doc.get("skipped")?.as_array()?;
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
    Some(ProjectsDiscover {
        repos,
        skipped,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectReposFromDoc` — `repos list` document:
/// `{command:"repos list", project_id, repos, skipped}`. The
/// contract uses a two-word command for the repos subcommands.
pub fn project_repos_from_doc(doc: &Value) -> Option<ProjectRepos> {
    if !contract_allowed(doc) {
        return None;
    }
    if let Some(command) = doc.get("command").and_then(Value::as_str) {
        if command != "repos list" {
            return None;
        }
    }
    let project_id = s(doc.get("project_id"))?;
    let repos_raw = doc.get("repos")?.as_array()?;
    let skipped_raw = doc.get("skipped")?.as_array()?;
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
    Some(ProjectRepos {
        project_id,
        repos,
        skipped,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `settingsMapFromDoc` — string-valued entries only, document
/// order preserved.
fn settings_map_from_doc(raw: Option<&Value>) -> Option<Vec<(String, String)>> {
    let obj = raw?.as_object()?;
    let out: Vec<(String, String)> = obj
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|vs| (k.clone(), vs.to_string())))
        .collect();
    Some(out)
}

/// `projectSettingsFromDoc` — `settings` document:
/// `{command:"settings", op, project, …}` for `op` ∈ get/set/unset.
pub fn project_settings_from_doc(doc: &Value, op: &str) -> Option<ProjectSettings> {
    if !contract_allowed(doc) || !command_matches(doc, "settings") {
        return None;
    }
    if doc.get("op").and_then(Value::as_str) != Some(op) {
        return None;
    }
    let project = s(doc.get("project"))?;
    Some(ProjectSettings {
        op: op.to_string(),
        project,
        key: s(doc.get("key")),
        value: s(doc.get("value")),
        settings: settings_map_from_doc(doc.get("settings")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `projectMutationFromDoc` — mutation/read documents that return
/// a `project` payload share `{contract, command, project,
/// generated_at}`; `command` must match when present.
pub fn project_mutation_from_doc(doc: &Value, command: &str) -> Option<ProjectDoc> {
    if !contract_allowed(doc) {
        return None;
    }
    if let Some(doc_command) = doc.get("command").and_then(Value::as_str) {
        if doc_command != command {
            return None;
        }
    }
    let project = project_from_doc(doc.get("project")?)?;
    Some(ProjectDoc {
        project,
        command: command.to_string(),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------- argv builders (pure) ----------------------- */

/// `projectsListArgs` — `list [--all]`; `--all` includes archived
/// projects.
pub fn projects_list_args(all: bool) -> Vec<String> {
    if all {
        vec!["--all".to_string()]
    } else {
        Vec::new()
    }
}

/// `projectsShowArgs` — `show <id>`.
pub fn projects_show_args(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// `projectsDiscoverArgs` — `discover`, no args.
pub fn projects_discover_args() -> Vec<String> {
    Vec::new()
}

/// `projectsRegisterArgs` — `register <repo-path> [--title T]
/// [--id ID]`. The repo path is positional; `--path` is the
/// documented alternative but the positional form keeps argv
/// unambiguous.
pub fn projects_register_args(path: &str, title: Option<&str>, id: Option<&str>) -> Vec<String> {
    let mut args = vec![path.to_string()];
    let title = title.map(str::trim).unwrap_or("");
    if !title.is_empty() {
        args.push("--title".to_string());
        args.push(title.to_string());
    }
    let id = id.map(str::trim).unwrap_or("");
    if !id.is_empty() {
        args.push("--id".to_string());
        args.push(id.to_string());
    }
    args
}

/// `ProjectsUpdateOptions` — `update <id>` fields; `pinned`/
/// `archived` are tri-state (`None` → neither flag).
#[derive(Debug, Clone, Default)]
pub struct ProjectsUpdateOptions {
    pub title: Option<String>,
    /// `true` → `--pinned`, `false` → `--unpinned`.
    pub pinned: Option<bool>,
    /// `true` → `--archived`, `false` → `--unarchived`.
    pub archived: Option<bool>,
    pub repo_add: Vec<String>,
    pub repo_remove: Vec<String>,
}

/// `projectsUpdateArgs` — `update <id> [--title T]
/// [--pinned|--unpinned] [--archived|--unarchived]
/// [--repo-add PATH]… [--repo-remove PATH]…`.
pub fn projects_update_args(id: &str, options: &ProjectsUpdateOptions) -> Vec<String> {
    let mut args = vec![id.to_string()];
    let title = options.title.as_deref().map(str::trim).unwrap_or("");
    if !title.is_empty() {
        args.push("--title".to_string());
        args.push(title.to_string());
    }
    match options.pinned {
        Some(true) => args.push("--pinned".to_string()),
        Some(false) => args.push("--unpinned".to_string()),
        None => {}
    }
    match options.archived {
        Some(true) => args.push("--archived".to_string()),
        Some(false) => args.push("--unarchived".to_string()),
        None => {}
    }
    for path in &options.repo_add {
        if !path.trim().is_empty() {
            args.push("--repo-add".to_string());
            args.push(path.clone());
        }
    }
    for path in &options.repo_remove {
        if !path.trim().is_empty() {
            args.push("--repo-remove".to_string());
            args.push(path.clone());
        }
    }
    args
}

/// `projectsFlagArgs` — `archive|unarchive|pin|unpin <id>`; the
/// word is the command itself.
pub fn projects_flag_args(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// `projectsSettingsGetArgs` — `settings get <id> [key]`.
pub fn projects_settings_get_args(id: &str, key: Option<&str>) -> Vec<String> {
    let mut args = vec!["get".to_string(), id.to_string()];
    let trimmed = key.map(str::trim).unwrap_or("");
    if !trimmed.is_empty() {
        args.push(trimmed.to_string());
    }
    args
}

/// `projectsSettingsSetArgs` — `settings set <id> <key>
/// <value…>`; the plugin joins remaining args with spaces, so
/// `value_parts` are pushed verbatim (one element per part).
pub fn projects_settings_set_args(id: &str, key: &str, value_parts: &[String]) -> Vec<String> {
    let mut args = vec!["set".to_string(), id.to_string(), key.to_string()];
    args.extend(value_parts.iter().cloned());
    args
}

/// `projectsSettingsUnsetArgs` — `settings unset <id> <key>`.
pub fn projects_settings_unset_args(id: &str, key: &str) -> Vec<String> {
    vec!["unset".to_string(), id.to_string(), key.to_string()]
}

/// `projectsReposListArgs` — `repos list <id>`; command `"repos"`,
/// first arg is the subcommand.
pub fn projects_repos_list_args(id: &str) -> Vec<String> {
    vec!["list".to_string(), id.to_string()]
}

/// `projectsReposPathsArgs` — `repos add|remove <id> --path DIR`
/// (repeatable).
pub fn projects_repos_paths_args(action: &str, id: &str, paths: &[String]) -> Vec<String> {
    let mut args = vec![action.to_string(), id.to_string()];
    for path in paths {
        if !path.trim().is_empty() {
            args.push("--path".to_string());
            args.push(path.clone());
        }
    }
    args
}

/// `badOutput` — the `plugin_bad_output` code thrown when a
/// document fails its parser (the host maps it through
/// `classifyProjectsError` like any other plugin_call failure).
pub const PLUGIN_BAD_OUTPUT: &str = "plugin_bad_output";

/* ------------------------- capability gating -------------------------- */

/// Tri-state capability probe mirroring the TS `cap` union:
/// `undefined` → probing, `null` → boundary failure, doc → ready.
#[derive(Debug, Clone, Copy)]
pub enum ProjectsCapState<'a> {
    Probing,
    Unavailable,
    Ready(&'a ProjectsCapability),
}

/// `projectsSupports` — true when the host advertises a
/// top-level `command`; `None` while probing.
pub fn projects_supports(cap: &ProjectsCapState, command: &str) -> Option<bool> {
    match cap {
        ProjectsCapState::Probing => None,
        ProjectsCapState::Unavailable => Some(false),
        ProjectsCapState::Ready(c) => Some(c.commands.contains(command)),
    }
}

/// `projectsSupportsMutation` — same probe against
/// `mutation_commands` (entries may carry subcommands).
pub fn projects_supports_mutation(cap: &ProjectsCapState, mutation: &str) -> Option<bool> {
    match cap {
        ProjectsCapState::Probing => None,
        ProjectsCapState::Unavailable => Some(false),
        ProjectsCapState::Ready(c) => Some(c.mutation_commands.contains(mutation)),
    }
}

/* -------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cap(commands: &[&str], mutations: &[&str]) -> ProjectsCapability {
        ProjectsCapability {
            contract_ok: true,
            contract: format!("{PROJECTS_CONTRACT_PREFIX}v1"),
            commands: commands.iter().map(|c| c.to_string()).collect(),
            mutation_commands: mutations.iter().map(|c| c.to_string()).collect(),
            read_only: false,
        }
    }

    #[test]
    fn list_parses_full_project_shape() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "list",
            "projects": [{
                "id": "hoxay",
                "title": "hoxay",
                "repos": [{"root": "/repo", "remote": "github.com/a/b", "added_at": "2026-01-01"}],
                "pinned": true,
                "archived": false,
                "created_at": "2026-01-01T00:00:00Z",
                "updated_at": null
            }],
            "generated_at": "2026-01-02T00:00:00Z"
        });
        let list = projects_list_from_doc(&doc).unwrap();
        assert_eq!(list.projects.len(), 1);
        let p = &list.projects[0];
        assert_eq!(p.id, "hoxay");
        assert_eq!(p.repos[0].added_at.as_deref(), Some("2026-01-01"));
        assert!(p.pinned);
        assert!(!p.archived);
        assert_eq!(p.created_at.as_deref(), Some("2026-01-01T00:00:00Z"));
        assert_eq!(p.updated_at, None);
        assert_eq!(list.generated_at.as_deref(), Some("2026-01-02T00:00:00Z"));
    }

    #[test]
    fn list_rejects_foreign_contract_and_wrong_command() {
        assert!(projects_list_from_doc(&json!({
            "contract": "other/v9", "command": "list", "projects": []
        }))
        .is_none());
        assert!(projects_list_from_doc(&json!({
            "contract": "herdr-plugins.projects/v1", "command": "show", "projects": []
        }))
        .is_none());
        // Missing command word is tolerated.
        assert!(projects_list_from_doc(&json!({
            "contract": "herdr-plugins.projects/v1", "projects": []
        }))
        .is_some());
    }

    #[test]
    fn project_requires_id_and_title() {
        let doc = json!({
            "command": "show",
            "project": {"id": "x"},
            "generated_at": null
        });
        assert!(project_show_from_doc(&doc).is_none());
    }

    #[test]
    fn repos_list_preserves_submodule_tri_state() {
        let doc = json!({
            "command": "repos list",
            "project_id": "hoxay",
            "repos": [
                {"root": "/a", "branch": "main", "dirty": true, "has_submodules": true},
                {"root": "/b", "branch": null, "dirty": null, "has_submodules": null}
            ],
            "skipped": [{"root": "/c", "reason": "not_a_repo"}],
            "generated_at": null
        });
        let repos = project_repos_from_doc(&doc).unwrap();
        assert_eq!(repos.repos[0].has_submodules, Some(true));
        assert_eq!(repos.repos[1].has_submodules, None);
        assert_eq!(repos.repos[1].dirty, None);
        assert_eq!(repos.skipped[0].reason, "not_a_repo");
        // Two-word command guard: "repos add" docs reject.
        assert!(project_repos_from_doc(&json!({
            "command": "repos add", "project_id": "x", "repos": [], "skipped": []
        }))
        .is_none());
    }

    #[test]
    fn settings_map_preserves_order_and_string_values() {
        let doc = json!({
            "command": "settings",
            "op": "get",
            "project": "hoxay",
            "settings": {"zeta": "1", "alpha": "2", "num": 3},
            "generated_at": null
        });
        let settings = project_settings_from_doc(&doc, "get").unwrap();
        let map = settings.settings.unwrap();
        assert_eq!(
            map,
            vec![
                ("zeta".to_string(), "1".to_string()),
                ("alpha".to_string(), "2".to_string()),
            ]
        );
        // op mismatch rejects.
        assert!(project_settings_from_doc(&doc, "set").is_none());
    }

    #[test]
    fn argv_builders_match_contract() {
        assert_eq!(projects_list_args(true), vec!["--all"]);
        assert!(projects_list_args(false).is_empty());
        assert_eq!(
            projects_register_args("/repo", Some(" T "), Some(" id ")),
            vec!["/repo", "--title", "T", "--id", "id"]
        );
        assert_eq!(
            projects_register_args("/repo", Some("  "), None),
            vec!["/repo"]
        );
        let update = projects_update_args(
            "hoxay",
            &ProjectsUpdateOptions {
                title: Some("New".to_string()),
                pinned: Some(true),
                archived: Some(false),
                repo_add: vec!["/a".to_string(), "  ".to_string()],
                repo_remove: vec!["/b".to_string()],
            },
        );
        assert_eq!(
            update,
            vec![
                "hoxay",
                "--title",
                "New",
                "--pinned",
                "--unarchived",
                "--repo-add",
                "/a",
                "--repo-remove",
                "/b"
            ]
        );
        assert_eq!(
            projects_settings_get_args("hoxay", Some(" key ")),
            vec!["get", "hoxay", "key"]
        );
        assert_eq!(
            projects_settings_set_args("hoxay", "k", &["v1".to_string(), "v2".to_string()]),
            vec!["set", "hoxay", "k", "v1", "v2"]
        );
        assert_eq!(
            projects_repos_paths_args("add", "hoxay", &["/x".to_string()]),
            vec!["add", "hoxay", "--path", "/x"]
        );
    }

    #[test]
    fn classify_maps_boundary_and_keeps_plugin_kinds() {
        let e = classify_projects_error("plugin_not_installed", "gone", None);
        assert!(matches!(
            e,
            ProjectsError::Unavailable {
                reason: ProjectsUnavailableReason::NotInstalled,
                ..
            }
        ));
        let e = classify_projects_error("repo_ambiguous", "two repos", None);
        match e {
            ProjectsError::Plugin { code, .. } => assert_eq!(code, "repo_ambiguous"),
            _ => panic!("expected plugin error"),
        }
        // Pane-scoped kinds stay verbatim (full contract set).
        let e = classify_projects_error("pane_not_found", "no pane", None);
        match e {
            ProjectsError::Plugin { code, .. } => assert_eq!(code, "pane_not_found"),
            _ => panic!("expected plugin error"),
        }
        let e = classify_projects_error("something_new", "?", None);
        match e {
            ProjectsError::Plugin { code, .. } => assert_eq!(code, "plugin_error"),
            _ => panic!("expected plugin_error fallback"),
        }
    }

    #[test]
    fn gating_is_tri_state() {
        let ready = ProjectsCapState::Ready(&cap(&["list", "repos"], &["update", "repos add"]));
        assert_eq!(projects_supports(&ready, "list"), Some(true));
        assert_eq!(projects_supports(&ready, "discover"), Some(false));
        assert_eq!(projects_supports_mutation(&ready, "repos add"), Some(true));
        assert_eq!(
            projects_supports_mutation(&ready, "settings set"),
            Some(false)
        );
        let probing = ProjectsCapState::Probing;
        assert_eq!(projects_supports(&probing, "list"), None);
        let down = ProjectsCapState::Unavailable;
        assert_eq!(projects_supports(&down, "list"), Some(false));
    }

    #[test]
    fn error_text_matches_surface_labels() {
        let e = classify_projects_error("plugin_disabled", "off", None);
        assert_eq!(projects_error_text(&e), "projects plugin disabled — off");
        let e = classify_projects_error("not_a_repo", "bad", None);
        assert_eq!(projects_error_text(&e), "not a git repository — bad");
        let e = classify_projects_error("mystery", "?", None);
        assert_eq!(projects_error_text(&e), "plugin error — ?");
    }

    #[test]
    fn mutation_doc_parses_project_payload() {
        let doc = json!({
            "contract": "herdr-plugins.projects/v1",
            "command": "update",
            "project": {"id": "hoxay", "title": "hoxay", "repos": [], "pinned": false, "archived": false},
            "generated_at": "t"
        });
        let r = project_mutation_from_doc(&doc, "update").unwrap();
        assert_eq!(r.project.id, "hoxay");
        assert_eq!(r.command, "update");
        // Command mismatch rejects.
        assert!(project_mutation_from_doc(&doc, "register").is_none());
    }
}
