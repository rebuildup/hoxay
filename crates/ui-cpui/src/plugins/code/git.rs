//! Git surface state layer (issues #220/#227/#228/#229; CPUI leg of
//! issue #939) — the Rust port of `src/shell/plugins/code/git.ts`, mirroring the
//! `secrets.rs`/`mcp.rs` staged-reference pattern.
//!
//! `rebuildup.git` on the pane's host owns repository reads through
//! the `herdr-plugins.git/v1` contract, pinned at
//! rebuildup/hoxay-plugins@d057830 (release-0-2-0, strict option
//! parsing — ADR-0018): `status`, `files`, `diff`, `log`, `compare`,
//! `remote`, `capability` reads plus the #228 mutation commands
//! (`stage`/`unstage`/`commit`/`branch`/`upstream`/`fetch`/`push`)
//! and the #229 forge `pr` surface (`status`/`list`/`view`/`create`
//! via the host's `gh`). Hosts may still run the older Stage-1 build
//! (`status`/`diff`/`project` only, drifted `diff`/`stat` field
//! names), so every parser tolerates additive fields and the drifted
//! names, and `gitCapabilityFromDoc` reports which commands a host
//! actually advertises.
//!
//! Freshness is pull-based: callers refresh on open and on demand.
//! Like the sibling stores this is pure state: `plugin_call` frame
//! issuance stays in the view/host (#940). The TS module-level
//! `entries`/`inflight`/`capabilityCache` maps keyed by
//! `machine\npane` are [`GitStore`]; the surface-local `useState`
//! slots (section, selections, form fields, per-section outcomes)
//! are fixture state in `components/git_surface.rs`.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

pub const GIT_PLUGIN_ID: &str = "rebuildup.git";
pub const GIT_CONTRACT_PREFIX: &str = "herdr-plugins.git/";

/// `capability` cache TTLs — 30s on success, 10s on failure.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;

/// `useGitStatus` default staleness window.
pub const STATUS_TTL_MS: u64 = 15_000;

/// Fetch/push are network-facing; the plugin's own remote default is
/// 60s and the bridge caps timeout_ms at 120s.
pub const GIT_REMOTE_TIMEOUT_MS: u64 = 120_000;

/* --------------------------- status documents ------------------------- */

/// Boundary-level unavailability (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl GitUnavailableReason {
    /// The wire word — `UNAVAILABLE_LABELS` renders it verbatim.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Disabled => "disabled",
            Self::Incompatible => "incompatible",
            Self::Unreachable => "unreachable",
            Self::Error => "error",
        }
    }

    /// `UNAVAILABLE_LABELS` — the surface's status-line label.
    pub fn label(self) -> &'static str {
        match self {
            Self::NotInstalled => "git plugin not installed",
            Self::Disabled => "git plugin disabled",
            Self::Incompatible => "git contract incompatible",
            Self::Unreachable => "git host unreachable",
            Self::Error => "git unavailable",
        }
    }
}

/// `GitStatusState` — the tagged union the surface consumes.
/// `repo_error.code` stays a raw string like the TS
/// `GitRepoErrorKind | string` (contract kinds plus plugin kinds like
/// `gh_missing`/`gh_error` that flow through the same channel).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum GitStatusState {
    Loading,
    Ready { status: GitStatusReport },
    Unavailable {
        reason: String,
        #[serde(default)]
        detail: String,
    },
    #[serde(rename = "repo_error")]
    RepoError {
        code: String,
        #[serde(default)]
        detail: String,
        /// Bounded contract extras forwarded by the bridge (issue #257).
        #[serde(default)]
        fields: Option<Value>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GitRepoInfo {
    pub root: String,
    pub git_dir: String,
    pub git_common_dir: String,
    pub bare: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GitBranchInfo {
    pub name: String,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: Option<f64>,
    pub behind: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GitChangesInfo {
    pub staged: f64,
    pub unstaged: f64,
    pub untracked: f64,
    pub conflicted: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GitStatusReport {
    pub pane_id: String,
    pub generated_at: Option<String>,
    pub repo: GitRepoInfo,
    pub branch: GitBranchInfo,
    pub changes: GitChangesInfo,
    pub warnings: Vec<String>,
}

/* ------------------------------ diff --------------------------------- */

/// `diff` output formats; exactly one output field is non-null per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitDiffFormat {
    Patch,
    Stat,
    NameStatus,
    Numstat,
}

impl GitDiffFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Patch => "patch",
            Self::Stat => "stat",
            Self::NameStatus => "name-status",
            Self::Numstat => "numstat",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "patch" => Self::Patch,
            "stat" => Self::Stat,
            "name-status" => Self::NameStatus,
            "numstat" => Self::Numstat,
            _ => return None,
        })
    }
}

/// Document keys that can carry diff text (0.2.x names + Stage-1 drift).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitDiffField {
    Output,
    StatOutput,
    NameStatusOutput,
    NumstatOutput,
    Diff,
    Stat,
}

impl GitDiffField {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Output => "output",
            Self::StatOutput => "stat_output",
            Self::NameStatusOutput => "name_status_output",
            Self::NumstatOutput => "numstat_output",
            Self::Diff => "diff",
            Self::Stat => "stat",
        }
    }
}

const DIFF_FIELD_FOR_FORMAT: [(GitDiffFormat, GitDiffField); 4] = [
    (GitDiffFormat::Patch, GitDiffField::Output),
    (GitDiffFormat::Stat, GitDiffField::StatOutput),
    (GitDiffFormat::NameStatus, GitDiffField::NameStatusOutput),
    (GitDiffFormat::Numstat, GitDiffField::NumstatOutput),
];

/// Drifted Stage-1 field names, checked after the 0.2.x names.
const DIFF_DRIFT_FIELDS: [GitDiffField; 2] = [GitDiffField::Diff, GitDiffField::Stat];

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GitDiffResult {
    pub format: String,
    pub field: String,
    pub text: String,
    pub staged: bool,
    pub truncated: bool,
    pub bytes: f64,
}

impl Default for GitDiffResult {
    fn default() -> Self {
        GitDiffResult {
            format: "patch".to_string(),
            field: "output".to_string(),
            text: String::new(),
            staged: false,
            truncated: false,
            bytes: 0.0,
        }
    }
}

/* ------------------------------ files -------------------------------- */

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GitFileEntry {
    pub path: String,
    pub old_path: Option<String>,
    /// Index/worktree status letters as reported (e.g. "M", " ", "?").
    pub index: Option<String>,
    pub worktree: Option<String>,
    pub kind: String,
    pub staged: bool,
    pub unstaged: bool,
    /// true/false for tracked entries, null for untracked/conflicted/ignored.
    pub binary: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GitFilesResult {
    pub files: Vec<GitFileEntry>,
    pub pathspec: Vec<String>,
    pub repo_root: Option<String>,
    pub generated_at: Option<String>,
}

/* ------------------------------- log --------------------------------- */

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitPerson {
    pub name: String,
    pub email: String,
    /// ISO-8601 commit timestamp, or null when absent/malformed.
    pub date: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitLogCommit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: GitPerson,
    pub committer: GitPerson,
    pub subject: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitLogResult {
    pub commits: Vec<GitLogCommit>,
    pub has_more: bool,
    pub limit: Option<f64>,
    pub skip: Option<f64>,
    pub repo_root: Option<String>,
    pub generated_at: Option<String>,
}

/* ----------------------------- compare ------------------------------- */

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitCompareFile {
    pub status: String,
    pub path: String,
    pub old_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitCompareResult {
    pub base: Option<String>,
    pub head: Option<String>,
    pub merge_base: Option<String>,
    pub ahead: Option<f64>,
    pub behind: Option<f64>,
    pub files: Vec<GitCompareFile>,
    pub stat: Option<String>,
    pub patch: Option<String>,
    pub patch_truncated: bool,
    pub patch_bytes: Option<f64>,
    pub repo_root: Option<String>,
    pub generated_at: Option<String>,
}

/* ---------------------------- capability ------------------------------ */

/// Per-host capability probe (`capability` command). `commands` is the
/// authoritative read surface; `mutation_commands` gates the #228
/// mutation/remote helpers below (`remote` itself is a read command
/// and gates on `commands`).
#[derive(Debug, Clone, PartialEq)]
pub struct GitCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub read_only: bool,
}

/* --------------------------- error classification --------------------- */

/// Plugin-reported repository states (`error.kind`). The full set is
/// wider than the TS `GitRepoErrorKind` union — forge kinds
/// (`gh_missing`/`gh_error`) ride the same channel through
/// `classifyForgeError`.
pub const REPO_ERROR_KINDS: &[&str] = &[
    "not_a_repo",
    "bare_repo",
    "git_missing",
    "pane_not_found",
    "no_pane_cwd",
    "timeout",
    "git_error",
    "usage",
    "gh_missing",
    "gh_error",
];

/// `classifyGitError` result — the classified state plus the plugin's
/// structured `error.kind`/`error.hint` carried across the bridge in
/// `ApiError.fields` (verbatim; never invented).
#[derive(Debug, Clone, PartialEq)]
pub enum GitClassified {
    Unavailable {
        reason: GitUnavailableReason,
        detail: String,
    },
    RepoError {
        code: String,
        detail: String,
        fields: Option<Value>,
    },
}

/// Boundary codes map to unavailable reasons; plugin-side failure
/// kinds in `REPO_ERROR_KINDS` keep their code; everything else
/// collapses to `git_error` — never a fake success.
pub fn classify_git_error(code: &str, detail: &str, fields: Option<Value>) -> GitClassified {
    if let Some(boundary) = plugin_boundary_reason(code) {
        let reason = match boundary {
            PluginBoundaryReason::NotInstalled => GitUnavailableReason::NotInstalled,
            PluginBoundaryReason::Disabled => GitUnavailableReason::Disabled,
            PluginBoundaryReason::Incompatible => GitUnavailableReason::Incompatible,
            PluginBoundaryReason::Unreachable => GitUnavailableReason::Unreachable,
        };
        return GitClassified::Unavailable {
            reason,
            detail: detail.to_string(),
        };
    }
    let code = if REPO_ERROR_KINDS.contains(&code) {
        code.to_string()
    } else {
        "git_error".to_string()
    };
    GitClassified::RepoError {
        code,
        detail: detail.to_string(),
        fields,
    }
}

/// `classifyForgeError` — `gh_missing`/`gh_error` keep their plugin
/// kind so the UI can say "install/authenticate gh" instead of a
/// generic git error. Everything else delegates to
/// `classifyGitError`.
pub fn classify_forge_error(code: &str, detail: &str, fields: Option<Value>) -> GitClassified {
    if code == "gh_missing" || code == "gh_error" {
        return GitClassified::RepoError {
            code: code.to_string(),
            detail: detail.to_string(),
            fields,
        };
    }
    classify_git_error(code, detail, fields)
}

/* --------------------------- doc parsers ------------------------------ */

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn jstr<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn jnum(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn jbool(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn jstr_array(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Contract guard shared by every document parser: foreign contracts reject.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.starts_with(GIT_CONTRACT_PREFIX),
        _ => false,
    }
}

/// Defensive projection of the `status` document (additive fields ignored).
pub fn git_status_from_doc(doc: &Value) -> Option<GitStatusReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let repo = doc.get("repo")?;
    let branch = doc.get("branch")?;
    let changes = doc.get("changes")?;
    if !(is_record(repo) && is_record(branch) && is_record(changes)) {
        return None;
    }
    let pane_id = jstr(doc, "pane_id")?;
    let root = jstr(repo, "root")?;
    Some(GitStatusReport {
        pane_id: pane_id.to_string(),
        generated_at: jstr(doc, "generated_at").map(str::to_string),
        repo: GitRepoInfo {
            root: root.to_string(),
            git_dir: jstr(repo, "git_dir").unwrap_or("").to_string(),
            git_common_dir: jstr(repo, "git_common_dir").unwrap_or("").to_string(),
            bare: jbool(repo, "bare"),
        },
        branch: GitBranchInfo {
            name: jstr(branch, "name").unwrap_or("HEAD").to_string(),
            detached: jbool(branch, "detached"),
            upstream: jstr(branch, "upstream").map(str::to_string),
            ahead: jnum(branch, "ahead"),
            behind: jnum(branch, "behind"),
        },
        changes: GitChangesInfo {
            staged: jnum(changes, "staged").unwrap_or(0.0),
            unstaged: jnum(changes, "unstaged").unwrap_or(0.0),
            untracked: jnum(changes, "untracked").unwrap_or(0.0),
            conflicted: jnum(changes, "conflicted").unwrap_or(0.0),
        },
        warnings: jstr_array(doc, "warnings"),
    })
}

/// Project a `diff` document. Reads the 0.2.x output fields
/// (`output`/`stat_output`/`name_status_output`/`numstat_output`)
/// selected by `format`, falling back to the drifted Stage-1
/// `diff`/`stat` names so both plugin generations work during the
/// rollout window (ADR-0012).
pub fn git_diff_from_doc(doc: &Value, requested_format: GitDiffFormat) -> Option<GitDiffResult> {
    if !contract_allowed(doc) {
        return None;
    }
    let format = doc
        .get("format")
        .and_then(Value::as_str)
        .and_then(GitDiffFormat::parse)
        .unwrap_or(requested_format);
    let preferred = DIFF_FIELD_FOR_FORMAT
        .iter()
        .find(|(f, _)| *f == format)
        .map(|(_, field)| *field)
        .unwrap_or(GitDiffField::Output);
    // Drifted Stage-1 names map onto patch/stat; the matching one is
    // tried before the other so a `--stat` request never returns the
    // `diff` text.
    let drift_for_format = match format {
        GitDiffFormat::Patch => Some(GitDiffField::Diff),
        GitDiffFormat::Stat => Some(GitDiffField::Stat),
        _ => None,
    };
    let mut candidates: Vec<GitDiffField> = vec![preferred];
    if let Some(drift) = drift_for_format {
        if !candidates.contains(&drift) {
            candidates.push(drift);
        }
    }
    for field in DIFF_DRIFT_FIELDS {
        if !candidates.contains(&field) {
            candidates.push(field);
        }
    }
    // If the preferred field is empty but another 0.2.x field carries
    // text, still surface it rather than dropping the diff.
    for (_, field) in DIFF_FIELD_FOR_FORMAT {
        if !candidates.contains(&field) {
            candidates.push(field);
        }
    }
    let mut field = preferred;
    let mut text = String::new();
    for candidate in &candidates {
        if let Some(value) = doc.get(candidate.as_str()).and_then(Value::as_str) {
            if !value.is_empty() {
                field = *candidate;
                text = value.to_string();
                break;
            }
        }
    }
    Some(GitDiffResult {
        format: format.as_str().to_string(),
        field: field.as_str().to_string(),
        text: text.clone(),
        staged: jbool(doc, "staged"),
        truncated: jbool(doc, "truncated"),
        bytes: jnum(doc, "bytes").unwrap_or(text.len() as f64),
    })
}

/// Defensive projection of the `files` document.
pub fn git_files_from_doc(doc: &Value) -> Option<GitFilesResult> {
    if !contract_allowed(doc) {
        return None;
    }
    jstr(doc, "pane_id")?;
    let raw_files = doc.get("files")?.as_array()?;
    let mut files = Vec::new();
    for raw in raw_files {
        if !is_record(raw) {
            continue;
        }
        let Some(path) = jstr(raw, "path") else {
            continue;
        };
        files.push(GitFileEntry {
            path: path.to_string(),
            // v0.7.0 emits `oldPath`; retain the earlier wire spelling.
            old_path: jstr(raw, "old_path")
                .or_else(|| jstr(raw, "oldPath"))
                .map(str::to_string),
            index: jstr(raw, "index").map(str::to_string),
            worktree: jstr(raw, "worktree").map(str::to_string),
            kind: jstr(raw, "kind").unwrap_or("modified").to_string(),
            staged: jbool(raw, "staged"),
            unstaged: jbool(raw, "unstaged"),
            binary: raw.get("binary").and_then(Value::as_bool),
        });
    }
    let pathspec = match doc.get("pathspec") {
        Some(Value::Array(_)) => jstr_array(doc, "pathspec"),
        Some(v) if v.is_string() => vec![v.as_str().unwrap_or("").to_string()],
        _ => Vec::new(),
    };
    Some(GitFilesResult {
        files,
        pathspec,
        repo_root: jstr(doc, "repo_root").map(str::to_string),
        generated_at: jstr(doc, "generated_at").map(str::to_string),
    })
}

fn git_person_from_doc(raw: Option<&Value>) -> GitPerson {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return GitPerson::default();
    };
    GitPerson {
        name: jstr(raw, "name").unwrap_or("").to_string(),
        email: jstr(raw, "email").unwrap_or("").to_string(),
        date: jstr(raw, "date").map(str::to_string),
    }
}

/// Defensive projection of the `log` document.
pub fn git_log_from_doc(doc: &Value) -> Option<GitLogResult> {
    if !contract_allowed(doc) {
        return None;
    }
    jstr(doc, "pane_id")?;
    let commits_raw = doc.get("commits")?.as_array()?;
    let mut commits = Vec::new();
    for raw in commits_raw {
        if !is_record(raw) {
            continue;
        }
        let Some(sha) = jstr(raw, "sha") else {
            continue;
        };
        commits.push(GitLogCommit {
            sha: sha.to_string(),
            parents: raw
                .get("parents")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            author: git_person_from_doc(raw.get("author")),
            committer: git_person_from_doc(raw.get("committer")),
            subject: jstr(raw, "subject").unwrap_or("").to_string(),
        });
    }
    Some(GitLogResult {
        commits,
        has_more: jbool(doc, "has_more"),
        limit: jnum(doc, "limit"),
        skip: jnum(doc, "skip"),
        repo_root: jstr(doc, "repo_root").map(str::to_string),
        generated_at: jstr(doc, "generated_at").map(str::to_string),
    })
}

/// Defensive projection of the `compare` document.
pub fn git_compare_from_doc(doc: &Value) -> Option<GitCompareResult> {
    if !contract_allowed(doc) {
        return None;
    }
    jstr(doc, "pane_id")?;
    let raw_files = doc.get("files")?.as_array()?;
    let mut files = Vec::new();
    for raw in raw_files {
        if !is_record(raw) {
            continue;
        }
        let Some(path) = jstr(raw, "path") else {
            continue;
        };
        files.push(GitCompareFile {
            status: jstr(raw, "status").unwrap_or("").to_string(),
            path: path.to_string(),
            old_path: jstr(raw, "old_path").map(str::to_string),
        });
    }
    Some(GitCompareResult {
        base: jstr(doc, "base").map(str::to_string),
        head: jstr(doc, "head").map(str::to_string),
        merge_base: jstr(doc, "merge_base").map(str::to_string),
        ahead: jnum(doc, "ahead"),
        behind: jnum(doc, "behind"),
        files,
        stat: jstr(doc, "stat").map(str::to_string),
        patch: jstr(doc, "patch").map(str::to_string),
        patch_truncated: jbool(doc, "patch_truncated"),
        patch_bytes: doc.get("patch_bytes").and_then(Value::as_f64),
        repo_root: jstr(doc, "repo_root").map(str::to_string),
        generated_at: jstr(doc, "generated_at").map(str::to_string),
    })
}

/// Normalize a `capability` document; null when the contract is foreign.
pub fn git_capability_from_doc(doc: &Value) -> Option<GitCapability> {
    let contract = doc.get("contract").and_then(Value::as_str)?;
    if !contract.starts_with(GIT_CONTRACT_PREFIX) {
        return None;
    }
    Some(GitCapability {
        contract_ok: true,
        contract: contract.to_string(),
        commands: jstr_array(doc, "commands").into_iter().collect(),
        mutation_commands: jstr_array(doc, "mutation_commands").into_iter().collect(),
        read_only: jbool(doc, "read_only"),
    })
}

/* ------------------------------- forge -------------------------------- */

/// `pr list` row — the plugin's fixed gh --json projection.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitPrSummary {
    pub number: f64,
    pub title: String,
    /// gh state: OPEN / CLOSED / MERGED.
    pub state: String,
    pub is_draft: bool,
    pub author: GitPrActor,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub updated_at: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitPrActor {
    pub login: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitPrCheck {
    pub name: Option<String>,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub workflow: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitPrReview {
    pub author: Option<String>,
    pub state: Option<String>,
    pub submitted_at: Option<String>,
}

/// Bounded `pr view`/`pr status` projection (plugin caps
/// body/reviews/checks).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitPrView {
    pub number: f64,
    pub title: String,
    pub state: String,
    pub is_draft: bool,
    pub author: GitPrActor,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub mergeable: Option<String>,
    pub merge_state_status: Option<String>,
    pub review_decision: Option<String>,
    pub url: String,
    pub body: String,
    pub body_truncated: bool,
    pub additions: Option<f64>,
    pub deletions: Option<f64>,
    pub changed_files: Option<f64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub checks: Vec<GitPrCheck>,
    pub checks_truncated: bool,
    pub reviews: Vec<GitPrReview>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitPrBase {
    pub pane_id: String,
    pub repo_root: Option<String>,
    /// Forge repo `owner/name` as resolved by the plugin.
    pub repo: Option<String>,
    pub generated_at: Option<String>,
}

/// `pr list` result document (`action: "list"`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitPrListResult {
    #[serde(flatten)]
    pub base: GitPrBase,
    pub action: String,
    pub prs: Vec<GitPrSummary>,
}

/// `pr status` result document (`action: "status"`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitPrStatusResult {
    #[serde(flatten)]
    pub base: GitPrBase,
    pub action: String,
    pub branch: String,
    pub detached: bool,
    /// null = no open PR for the branch (normal state).
    pub pr: Option<GitPrView>,
}

/// `pr view` result document (`action: "view"`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitPrViewResult {
    #[serde(flatten)]
    pub base: GitPrBase,
    pub action: String,
    pub pr: GitPrView,
}

/// `pr create` result document (`action: "create"`, `ok: true`).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitPrCreateResult {
    #[serde(flatten)]
    pub base: GitPrBase,
    pub action: String,
    pub url: String,
    pub number: Option<f64>,
}

/* --------------------------- pr doc parsers --------------------------- */

/// `gitPrActor` — gh emits a bare login string or `{login}`.
fn git_pr_actor_from_doc(raw: Option<&Value>) -> GitPrActor {
    match raw {
        Some(Value::String(s)) => GitPrActor {
            login: Some(s.clone()),
        },
        Some(v) if v.is_object() => GitPrActor {
            login: jstr(v, "login").map(str::to_string),
        },
        _ => GitPrActor { login: None },
    }
}

/// `gitPrBaseFromDoc` — shared projection for `pr` documents:
/// foreign contracts, a mismatched `command`/`action`, or a missing
/// `pane_id` all reject.
fn git_pr_base_from_doc(doc: &Value, action: &str) -> Option<GitPrBase> {
    if !contract_allowed(doc) {
        return None;
    }
    if jstr(doc, "command") != Some("pr") || jstr(doc, "action") != Some(action) {
        return None;
    }
    let pane_id = jstr(doc, "pane_id")?;
    Some(GitPrBase {
        pane_id: pane_id.to_string(),
        repo_root: jstr(doc, "repo_root").map(str::to_string),
        repo: jstr(doc, "repo").map(str::to_string),
        generated_at: jstr(doc, "generated_at").map(str::to_string),
    })
}

/// `gitPrViewFromDoc` — bounded `pr view`/`pr status` projection.
/// `number` is the only required field; checks ride
/// `statusCheckRollup`, reviews `reviews` (both lenient arrays).
fn git_pr_view_from_doc(raw: Option<&Value>) -> Option<GitPrView> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let number = jnum(raw, "number")?;
    let checks = raw
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|c| c.is_object())
                .map(|c| GitPrCheck {
                    name: jstr(c, "name").map(str::to_string),
                    status: jstr(c, "status").map(str::to_string),
                    conclusion: jstr(c, "conclusion").map(str::to_string),
                    workflow: jstr(c, "workflow").map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default();
    let reviews = raw
        .get("reviews")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|r| r.is_object())
                .map(|r| GitPrReview {
                    author: jstr(r, "author").map(str::to_string),
                    state: jstr(r, "state").map(str::to_string),
                    submitted_at: jstr(r, "submittedAt").map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(GitPrView {
        number,
        title: jstr(raw, "title").unwrap_or("").to_string(),
        state: jstr(raw, "state").unwrap_or("").to_string(),
        is_draft: jbool(raw, "isDraft"),
        author: git_pr_actor_from_doc(raw.get("author")),
        head_ref_name: jstr(raw, "headRefName").unwrap_or("").to_string(),
        base_ref_name: jstr(raw, "baseRefName").unwrap_or("").to_string(),
        mergeable: jstr(raw, "mergeable").map(str::to_string),
        merge_state_status: jstr(raw, "mergeStateStatus").map(str::to_string),
        review_decision: jstr(raw, "reviewDecision").map(str::to_string),
        url: jstr(raw, "url").unwrap_or("").to_string(),
        body: jstr(raw, "body").unwrap_or("").to_string(),
        body_truncated: jbool(raw, "body_truncated"),
        additions: jnum(raw, "additions"),
        deletions: jnum(raw, "deletions"),
        changed_files: jnum(raw, "changedFiles"),
        created_at: jstr(raw, "createdAt").map(str::to_string),
        updated_at: jstr(raw, "updatedAt").map(str::to_string),
        checks,
        checks_truncated: jbool(raw, "checks_truncated"),
        reviews,
    })
}

/// `gitPrStatusFromDoc` — `pr status` result document; `pr: null` is
/// the normal no-open-PR state, an unparseable `pr` degrades to null
/// rather than rejecting the document.
pub fn git_pr_status_from_doc(doc: &Value) -> Option<GitPrStatusResult> {
    let base = git_pr_base_from_doc(doc, "status")?;
    let branch = jstr(doc, "branch")?;
    let pr = match doc.get("pr") {
        None | Some(Value::Null) => None,
        Some(raw) => git_pr_view_from_doc(Some(raw)),
    };
    Some(GitPrStatusResult {
        base,
        action: "status".to_string(),
        branch: branch.to_string(),
        detached: jbool(doc, "detached"),
        pr,
    })
}

/* ---------------------------- mutations ------------------------------- */

/// Mutation documents (git-v1 @d057830, issue #228) share
/// `{contract, command, pane_id, repo_root, ok:true, ...}`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitMutationBase {
    pub pane_id: String,
    pub repo_root: Option<String>,
    pub command: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitStageResult {
    #[serde(flatten)]
    pub base: GitMutationBase,
    pub all: bool,
    pub paths: Vec<String>,
    pub output: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitCommitResult {
    #[serde(flatten)]
    pub base: GitMutationBase,
    pub sha: String,
    pub summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitBranchResult {
    #[serde(flatten)]
    pub base: GitMutationBase,
    pub action: String,
    pub name: String,
    pub output: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitUpstreamResult {
    #[serde(flatten)]
    pub base: GitMutationBase,
    pub upstream: String,
    pub output: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitFetchResult {
    #[serde(flatten)]
    pub base: GitMutationBase,
    pub remote: Option<String>,
    pub prune: bool,
    pub output: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitPushResult {
    #[serde(flatten)]
    pub base: GitMutationBase,
    pub remote: Option<String>,
    pub refspec: Option<String>,
    pub set_upstream: bool,
    pub force_with_lease: bool,
    pub output: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitRemoteInfo {
    pub name: String,
    /// Fetch URL; credentials already stripped by the plugin.
    pub url: String,
    /// Push URL (falls back to `url` plugin-side); credentials stripped.
    pub push_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GitRemoteResult {
    pub pane_id: String,
    pub repo_root: Option<String>,
    pub remotes: Vec<GitRemoteInfo>,
}

/// Light validation shared by every mutation document: foreign
/// contracts, `ok !== true`, a mismatched `command`, or a missing
/// `pane_id` all reject — a mutation must never be reported as
/// success on a malformed doc.
pub fn git_mutation_from_doc(doc: &Value, command: &str) -> Option<GitMutationBase> {
    if !contract_allowed(doc) {
        return None;
    }
    if !jbool(doc, "ok") {
        return None;
    }
    if let Some(doc_command) = jstr(doc, "command") {
        if doc_command != command {
            return None;
        }
    }
    Some(GitMutationBase {
        pane_id: jstr(doc, "pane_id")?.to_string(),
        repo_root: jstr(doc, "repo_root").map(str::to_string),
        command: command.to_string(),
    })
}

/* ------------------------- argv builders (pure) ------------------------ */

/// Push a `--name value` pair. Under strict option parsing (git-v1
/// @d057830, upstream #64) a `-`-prefixed token is always an option,
/// so a value that itself starts with `-` must use the `--name=value`
/// form — the separate form would be rejected as "requires a value"
/// (exit 2), and a bare `--session`/`--timeout`/`--socket` token would
/// additionally be eaten by the plugin's global-flag pre-scan. Both
/// forms are documented; `flag_value`/`flag_values` read either.
pub fn push_option(args: &mut Vec<String>, name: &str, value: &str) {
    if value.starts_with('-') {
        args.push(format!("{name}={value}"));
    } else {
        args.push(name.to_string());
        args.push(value.to_string());
    }
}

/// Pure argv builders for the mutation commands — exported so tests
/// can pin the exact contract shape (pane first, flags as separate
/// elements, repeated `-m`/`--path` pairs) without a plugin host.
pub fn git_stage_args(pane_id: &str, all: bool, paths: &[String]) -> Vec<String> {
    let mut args = vec![pane_id.to_string()];
    if all {
        args.push("--all".to_string());
    }
    for path in paths {
        if !path.is_empty() {
            push_option(&mut args, "--path", path);
        }
    }
    args
}

/// Same argv shape as stage; only the command differs.
pub fn git_unstage_args(pane_id: &str, all: bool, paths: &[String]) -> Vec<String> {
    git_stage_args(pane_id, all, paths)
}

pub fn git_commit_args(pane_id: &str, messages: &[String], allow_empty: bool) -> Vec<String> {
    let mut args = vec![pane_id.to_string()];
    for message in messages {
        if !message.trim().is_empty() {
            push_option(&mut args, "-m", message);
        }
    }
    if allow_empty {
        args.push("--allow-empty".to_string());
    }
    args
}

pub fn git_branch_args(
    action: &str,
    pane_id: &str,
    name: &str,
    switch_to: bool,
) -> Vec<String> {
    let mut args = vec!["branch".to_string(), action.to_string(), pane_id.to_string(), name.to_string()];
    if action == "create" && switch_to {
        args.push("--switch".to_string());
    }
    args
}

pub fn git_upstream_args(pane_id: &str, upstream: &str) -> Vec<String> {
    vec!["upstream".to_string(), pane_id.to_string(), upstream.to_string()]
}

pub fn git_fetch_args(pane_id: &str, remote: Option<&str>, prune: bool) -> Vec<String> {
    let mut args = vec!["fetch".to_string(), pane_id.to_string()];
    let remote = remote.map(str::trim).unwrap_or("");
    if !remote.is_empty() {
        args.push(remote.to_string());
    }
    if prune {
        args.push("--prune".to_string());
    }
    args
}

/// `push <pane> [remote] [refspec] [--set-upstream]
/// [--force-with-lease]`. The contract has no plain `--force`;
/// non-fast-forward surfaces as `git_error`, never a silent retry.
/// Returns `Err("usage")` when a refspec is given without a remote —
/// the positional pair would mis-bind plugin-side.
pub fn git_push_args(
    pane_id: &str,
    remote: Option<&str>,
    refspec: Option<&str>,
    set_upstream: bool,
    force_with_lease: bool,
) -> Result<Vec<String>, &'static str> {
    let mut args = vec!["push".to_string(), pane_id.to_string()];
    let remote = remote.map(str::trim).unwrap_or("");
    let refspec = refspec.map(str::trim).unwrap_or("");
    // `[remote] [refspec]` are positional: a refspec without a remote
    // would be bound as the remote plugin-side, so the pair is only
    // emitted together (strict parsing makes the mis-binding a
    // usage/git error rather than the intended push).
    if !remote.is_empty() {
        args.push(remote.to_string());
    }
    if !refspec.is_empty() {
        if remote.is_empty() {
            return Err("push refspec requires a remote");
        }
        args.push(refspec.to_string());
    }
    if set_upstream {
        args.push("--set-upstream".to_string());
    }
    if force_with_lease {
        args.push("--force-with-lease".to_string());
    }
    Ok(args)
}

/// `remote <pane>` — read-only remote list (credentials stripped).
pub fn git_remote_args(pane_id: &str) -> Vec<String> {
    vec![pane_id.to_string()]
}

/* ------------------------------- forge argv ---------------------------- */

/// `pr list <pane> [--state] [--limit] [--head] [--repo]`.
pub fn git_pr_list_args(
    pane_id: &str,
    state: Option<&str>,
    limit: Option<u64>,
    head: Option<&str>,
    repo: Option<&str>,
) -> Vec<String> {
    let mut args = vec!["list".to_string(), pane_id.to_string()];
    if let Some(state) = state {
        push_option(&mut args, "--state", state);
    }
    if let Some(limit) = limit {
        push_option(&mut args, "--limit", &limit.to_string());
    }
    let head = head.map(str::trim).unwrap_or("");
    if !head.is_empty() {
        push_option(&mut args, "--head", head);
    }
    let repo = repo.map(str::trim).unwrap_or("");
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/// `pr status <pane> [--repo]`.
pub fn git_pr_status_args(pane_id: &str, repo: Option<&str>) -> Vec<String> {
    let mut args = vec!["status".to_string(), pane_id.to_string()];
    let repo = repo.map(str::trim).unwrap_or("");
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/// `pr view <pane> <number> [--repo]` — bounded detail projection.
pub fn git_pr_view_args(pane_id: &str, number: u64, repo: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "view".to_string(),
        pane_id.to_string(),
        number.to_string(),
    ];
    let repo = repo.map(str::trim).unwrap_or("");
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/// `git pr create` option bundle — everything after `pane_id` carried
/// as one unit so the arg builder stays under the argument limit.
pub struct PrCreateSpec<'a> {
    pub title: &'a str,
    pub body: Option<&'a str>,
    pub body_file: Option<&'a str>,
    pub draft: bool,
    pub base: Option<&'a str>,
    pub head: Option<&'a str>,
    pub repo: Option<&'a str>,
}

/// `pr create <pane> --title T [--body B | --body-file PATH] [--draft]
/// [--base] [--head] [--repo]`. The branch must already be pushed;
/// gh's own push/prompt flow is not driven (GH_PROMPT_DISABLED
/// plugin-side).
pub fn git_pr_create_args(pane_id: &str, spec: PrCreateSpec<'_>) -> Vec<String> {
    let PrCreateSpec {
        title,
        body,
        body_file,
        draft,
        base,
        head,
        repo,
    } = spec;
    let mut args = vec!["create".to_string(), pane_id.to_string()];
    push_option(&mut args, "--title", title);
    if let Some(body) = body {
        if body_file.is_none() {
            push_option(&mut args, "--body", body);
        }
    }
    if let Some(body_file) = body_file {
        push_option(&mut args, "--body-file", body_file);
    }
    if draft {
        args.push("--draft".to_string());
    }
    let base = base.map(str::trim).unwrap_or("");
    if !base.is_empty() {
        push_option(&mut args, "--base", base);
    }
    let head = head.map(str::trim).unwrap_or("");
    if !head.is_empty() {
        push_option(&mut args, "--head", head);
    }
    let repo = repo.map(str::trim).unwrap_or("");
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/* ------------------------------ capability ---------------------------- */

/// `supports` — true when the host's plugin advertises `command`;
/// `None` while the probe is still in flight (`cap === undefined`),
/// `Some(false)` when the probe failed or the command is absent.
pub fn supports(cap: Option<&GitCapability>, command: &str) -> Option<bool> {
    cap.map(|cap| cap.commands.contains(command))
}

/// Same probe against `mutation_commands` (stage/commit/branch/…).
pub fn supports_mutation(cap: Option<&GitCapability>, command: &str) -> Option<bool> {
    cap.map(|cap| cap.mutation_commands.contains(command))
}

/// Tri-state capability the fixture mirrors: absent prop = probing
/// (`None`), explicit `null` = plugin unavailable (`Some(None)`),
/// object = probed capability (`Some(Some(cap))`).
#[derive(Debug, Clone)]
pub enum CapTriState {
    Probing,
    Unavailable,
    Ready(GitCapability),
}

impl CapTriState {
    /// The `cap` argument the section helpers consume: `None` while
    /// probing, `None`-capability distinction preserved by callers
    /// checking `Unavailable` first.
    pub fn as_cap(&self) -> Option<Option<&GitCapability>> {
        match self {
            Self::Probing => None,
            Self::Unavailable => Some(None),
            Self::Ready(cap) => Some(Some(cap)),
        }
    }
}

/* --------------------------------- store -------------------------------- */

/// `keyOf` — `"{machine}\n{pane}"` cache key.
pub fn key_of(machine: &str, pane_id: &str) -> String {
    format!("{machine}\n{pane_id}")
}

/// `GitCacheEntry` — the cached status state plus its fetch stamp.
#[derive(Debug, Clone)]
pub struct GitCacheEntry {
    pub state: GitStatusState,
    pub fetched_at: u64,
}

/// The TS module-level `entries`/`inflight`/`capabilityCache` maps
/// keyed by machine\npane (or machine for capability). Pure state —
/// `plugin_call` issuance stays in the view/host (#940); `refresh`
/// here records the classified outcome the caller supplies.
#[derive(Debug, Default)]
pub struct GitStore {
    pub entries: HashMap<String, GitCacheEntry>,
    /// Per-machine capability probe results (`None` cap = boundary
    /// failure cached under the error TTL).
    pub capabilities: HashMap<String, (Option<GitCapability>, u64)>,
}

impl GitStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getGitStatus` — loading when nothing is cached.
    pub fn status(&self, machine: &str, pane_id: &str) -> GitStatusState {
        self.entries
            .get(&key_of(machine, pane_id))
            .map(|e| e.state.clone())
            .unwrap_or(GitStatusState::Loading)
    }

    /// Both branches of `refreshGitStatus` call `entries.set`: even a
    /// transient failure replaces the previous report with its classification.
    pub fn record_status(&mut self, machine: &str, pane_id: &str, state: GitStatusState, now_ms: u64) {
        self.entries.insert(
            key_of(machine, pane_id),
            GitCacheEntry {
                state,
                fetched_at: now_ms,
            },
        );
    }

    /// `useGitStatus` staleness check — `true` when the entry is
    /// missing or older than `ttl_ms`.
    pub fn status_stale(&self, machine: &str, pane_id: &str, now_ms: u64, ttl_ms: u64) -> bool {
        match self.entries.get(&key_of(machine, pane_id)) {
            None => true,
            Some(entry) => now_ms.saturating_sub(entry.fetched_at) > ttl_ms,
        }
    }

    /// `gitCapability` cache read — `Some(Some(cap))` fresh hit,
    /// `Some(None)` cached boundary failure, `None` needs a probe.
    pub fn capability(&self, machine: &str, now_ms: u64) -> Option<Option<GitCapability>> {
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

    pub fn record_capability(&mut self, machine: &str, cap: Option<GitCapability>, now_ms: u64) {
        self.capabilities
            .insert(machine.to_string(), (cap, now_ms));
    }
}

impl GitFileEntry {
    /// Mixed index/worktree changes have two independently readable sides.
    /// Conflicts and untracked files belong to the working tree only.
    pub fn has_side(&self, staged: bool) -> bool {
        match self.kind.as_str() {
            "conflicted" | "untracked" | "ignored" => !staged,
            _ if staged => self.staged,
            _ => self.unstaged,
        }
    }
}

#[test]
fn git_files_preserves_rename_source_in_both_wire_spellings() {
    let listing = git_files_from_doc(&serde_json::json!({
        "contract": "herdr-plugins.git/v1", "command": "files", "pane_id": "w1:p1",
        "files": [
            {"kind": "renamed", "path": "note.txt", "oldPath": "before.txt"},
            {"kind": "renamed", "path": "next.txt", "old_path": "legacy.txt"},
            {"kind": "modified", "path": "other.txt", "oldPath": null}
        ]
    }))
    .unwrap();
    assert_eq!(listing.files[0].old_path.as_deref(), Some("before.txt"));
    assert_eq!(listing.files[1].old_path.as_deref(), Some("legacy.txt"));
    assert!(listing.files[2].old_path.is_none());
}
