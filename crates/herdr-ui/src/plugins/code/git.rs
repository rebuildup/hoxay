//! Plugin-backed Git store port (issues #667/#685) — the Rust
//! counterpart of the `src/shell/plugins/code/git.ts` slice the source-control
//! dialog consumes: `capability`, `status`, `files`, `diff`, `log`,
//! `compare`, `remote` reads plus the `stage`, `unstage`, `commit`,
//! `branch`, `upstream`, `fetch`, `push` mutations and the forge `pr`
//! commands, all through `plugin_call` frames against `rebuildup.git`
//! (`herdr-plugins.git/v1`, ADR-0011/0012).
//!
//! Scope note: the TS `GitSurface` is a six-section surface
//! (changes/commit/history/compare/sync/PRs). Issue #667 ported
//! changes + commit as a modal dialog; issue #685 ports the remaining
//! sections — `log` history, `compare`, the sync blocks
//! (`branch`/`upstream`/`remote`/`fetch`/`push`) and the forge `pr`
//! surface (`status`/`list`/`view`/`create` via the host's `gh`) — into
//! the same dialog behind a section switcher, keeping the TS
//! capability gating and honest unavailable states.
//!
//! Capability honesty: every section gates on the host's advertised
//! `capability.commands` / `mutation_commands`; a `None` capability
//! means the probe itself failed (plugin missing/disabled/unreachable)
//! and `supports*` returns `None` — "still probing" in TS terms is
//! represented by the view's own probe state, not fabricated support.

use std::collections::HashSet;

use serde_json::Value;

pub const GIT_PLUGIN_ID: &str = "rebuildup.git";
pub const GIT_CONTRACT_PREFIX: &str = "herdr-plugins.git/";

/// `DiffBody` fetch bound — `maxBytes: 512 * 1024`.
pub const DIFF_MAX_BYTES: u64 = 512 * 1024;

/* ------------------------------ types -------------------------------- */

/// `GitUnavailableReason` — boundary-level unavailability (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl GitUnavailableReason {
    /// `UNAVAILABLE_LABELS`.
    pub fn label(self) -> &'static str {
        match self {
            GitUnavailableReason::NotInstalled => "git plugin not installed",
            GitUnavailableReason::Disabled => "git plugin disabled",
            GitUnavailableReason::Incompatible => "git contract incompatible",
            GitUnavailableReason::Unreachable => "git host unreachable",
            GitUnavailableReason::Error => "git unavailable",
        }
    }
}

/// `GitStatusState` — `Loading`/`Ready`/`Unavailable`/`RepoError`.
#[derive(Debug, Clone, PartialEq)]
pub enum GitStatusState {
    Loading,
    Ready(Box<GitStatusReport>),
    Unavailable {
        reason: GitUnavailableReason,
        detail: String,
    },
    RepoError {
        /// Plugin-reported `error.kind` (or a classified fallback like
        /// `git_error`); kept as an open string like the TS union.
        code: String,
        detail: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitRepoInfo {
    pub root: String,
    pub git_dir: String,
    pub git_common_dir: String,
    pub bare: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitBranchInfo {
    pub name: String,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: Option<f64>,
    pub behind: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitChangesInfo {
    pub staged: f64,
    pub unstaged: f64,
    pub untracked: f64,
    pub conflicted: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GitStatusReport {
    pub pane_id: String,
    pub generated_at: Option<String>,
    pub repo: GitRepoInfo,
    pub branch: GitBranchInfo,
    pub changes: GitChangesInfo,
    pub warnings: Vec<String>,
}

impl GitStatusReport {
    /// `total` changed count from `StatusBody`.
    pub fn total_changes(&self) -> f64 {
        self.changes.staged + self.changes.unstaged + self.changes.untracked + self.changes.conflicted
    }

    /// `linkedWorktree` — git dir differs from the common dir.
    pub fn linked_worktree(&self) -> bool {
        !self.repo.git_common_dir.is_empty()
            && !self.repo.git_dir.is_empty()
            && self.repo.git_dir != self.repo.git_common_dir
    }
}

/* ------------------------------- files -------------------------------- */

/// `GitFileKind` — kept as an open string like the TS union.
#[derive(Debug, Clone, PartialEq)]
pub struct GitFileEntry {
    pub path: String,
    pub old_path: Option<String>,
    /// Index/worktree status letters as reported (e.g. "M", " ", "?").
    pub index: Option<String>,
    pub worktree: Option<String>,
    pub kind: String,
    pub staged: bool,
    pub unstaged: bool,
    /// true/false for tracked entries, None for untracked/conflicted.
    pub binary: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GitFilesResult {
    pub files: Vec<GitFileEntry>,
    pub pathspec: Vec<String>,
    pub repo_root: Option<String>,
    pub generated_at: Option<String>,
}

impl GitFileEntry {
    /// `groupOf` — staged/unstaged/untracked/conflicted bucket.
    pub fn group(&self) -> FileGroup {
        if self.kind == "conflicted" {
            FileGroup::Conflicted
        } else if self.kind == "untracked" || self.kind == "ignored" {
            FileGroup::Untracked
        } else if self.staged {
            FileGroup::Staged
        } else if self.unstaged {
            FileGroup::Unstaged
        } else {
            FileGroup::None
        }
    }

    /// `statusLetters` — the two-letter XY display.
    pub fn status_letters(&self) -> String {
        let index = self.index.as_deref().unwrap_or("");
        let worktree = self.worktree.as_deref().unwrap_or("");
        if index.is_empty() && worktree.is_empty() {
            return match self.kind.as_str() {
                "untracked" => "?".to_string(),
                "conflicted" => "U".to_string(),
                "added" => "A".to_string(),
                "deleted" => "D".to_string(),
                "renamed" => "R".to_string(),
                "copied" => "C".to_string(),
                _ => "M".to_string(),
            };
        }
        let combined = format!("{index}{worktree}");
        let trimmed = combined.trim_end();
        if trimmed.is_empty() {
            "M".to_string()
        } else {
            trimmed.to_string()
        }
    }

    /// `fileLabel` — renamed/copied show `old → new`.
    pub fn label(&self) -> String {
        if (self.kind == "renamed" || self.kind == "copied")
            && self.old_path.is_some()
        {
            return format!(
                "{} → {}",
                self.old_path.as_deref().unwrap_or(""),
                self.path
            );
        }
        self.path.clone()
    }
}

/// `FileGroup` — `GROUP_ORDER` order is the declaration order here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileGroup {
    Staged,
    Unstaged,
    Untracked,
    Conflicted,
    /// `groupOf` returned null — grouped nowhere (kept for fidelity).
    None,
}

impl FileGroup {
    pub const ORDER: [FileGroup; 4] = [
        FileGroup::Staged,
        FileGroup::Unstaged,
        FileGroup::Untracked,
        FileGroup::Conflicted,
    ];

    /// `GROUP_LABELS`.
    pub fn label(self) -> &'static str {
        match self {
            FileGroup::Staged => "Staged",
            FileGroup::Unstaged => "Unstaged",
            FileGroup::Untracked => "Untracked",
            FileGroup::Conflicted => "Conflicted",
            FileGroup::None => "",
        }
    }
}

/* -------------------------------- diff --------------------------------- */

/// `GitDiffFormat`.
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
            GitDiffFormat::Patch => "patch",
            GitDiffFormat::Stat => "stat",
            GitDiffFormat::NameStatus => "name-status",
            GitDiffFormat::Numstat => "numstat",
        }
    }
}

/// `GitDiffField`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffField {
    Output,
    StatOutput,
    NameStatusOutput,
    NumstatOutput,
    Diff,
    Stat,
}

impl DiffField {
    fn key(self) -> &'static str {
        match self {
            DiffField::Output => "output",
            DiffField::StatOutput => "stat_output",
            DiffField::NameStatusOutput => "name_status_output",
            DiffField::NumstatOutput => "numstat_output",
            DiffField::Diff => "diff",
            DiffField::Stat => "stat",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GitDiffResult {
    pub format: GitDiffFormat,
    pub text: String,
    pub staged: bool,
    pub truncated: bool,
    pub bytes: f64,
}

/* ---------------------------- capability ------------------------------ */

/// `GitCapability` — per-host probe result.
#[derive(Debug, Clone, PartialEq)]
pub struct GitCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub read_only: bool,
}

/// `capability` TTLs — `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS`.
/// The dialog re-probes on every open (its lifetime is one open), so
/// these constants document the TS cache window rather than drive one.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;

/// `REPO_ERROR_KINDS`.
const REPO_ERROR_KINDS: &[&str] = &[
    "not_a_repo",
    "bare_repo",
    "git_missing",
    "pane_not_found",
    "no_pane_cwd",
    "timeout",
    "git_error",
    "usage",
    // Forge kinds preserved verbatim through `classifyForgeError`.
    "gh_missing",
    "gh_error",
];

/* ------------------------------ helpers -------------------------------- */

fn is_record(v: &Value) -> bool {
    v.is_object()
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|n| n.is_finite())
}

fn s(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}

fn str_array(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None | Some(Value::Null) => true,
        Some(Value::String(c)) => c.starts_with(GIT_CONTRACT_PREFIX),
        _ => false,
    }
}

/* ------------------------------- parsers ------------------------------- */

/// `gitStatusFromDoc` — defensive projection; `None` on foreign
/// contract or missing required fields.
pub fn git_status_from_doc(doc: &Value) -> Option<GitStatusReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let repo = doc.get("repo").filter(|r| is_record(r))?;
    let branch = doc.get("branch").filter(|b| is_record(b))?;
    let changes = doc.get("changes").filter(|c| is_record(c))?;
    let pane_id = s(doc.get("pane_id"))?;
    let root = s(repo.get("root"))?;
    let warnings = doc
        .get("warnings")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|w| w.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(GitStatusReport {
        pane_id,
        generated_at: s(doc.get("generated_at")),
        repo: GitRepoInfo {
            root,
            git_dir: s(repo.get("git_dir")).unwrap_or_default(),
            git_common_dir: s(repo.get("git_common_dir")).unwrap_or_default(),
            bare: repo.get("bare").and_then(Value::as_bool) == Some(true),
        },
        branch: GitBranchInfo {
            name: s(branch.get("name")).unwrap_or_else(|| "HEAD".to_string()),
            detached: branch.get("detached").and_then(Value::as_bool) == Some(true),
            upstream: s(branch.get("upstream")),
            ahead: num(branch.get("ahead")),
            behind: num(branch.get("behind")),
        },
        changes: GitChangesInfo {
            staged: num(changes.get("staged")).unwrap_or(0.0),
            unstaged: num(changes.get("unstaged")).unwrap_or(0.0),
            untracked: num(changes.get("untracked")).unwrap_or(0.0),
            conflicted: num(changes.get("conflicted")).unwrap_or(0.0),
        },
        warnings,
    })
}

/// `gitFilesFromDoc`.
pub fn git_files_from_doc(doc: &Value) -> Option<GitFilesResult> {
    if !contract_allowed(doc) {
        return None;
    }
    s(doc.get("pane_id"))?;
    let raw_files = doc.get("files")?.as_array()?;
    let mut files = Vec::new();
    for raw in raw_files {
        if !is_record(raw) {
            continue;
        }
        let Some(path) = s(raw.get("path")) else {
            continue;
        };
        let binary = raw.get("binary").and_then(Value::as_bool);
        files.push(GitFileEntry {
            path,
            old_path: s(raw.get("old_path")),
            index: s(raw.get("index")),
            worktree: s(raw.get("worktree")),
            kind: s(raw.get("kind")).unwrap_or_else(|| "modified".to_string()),
            staged: raw.get("staged").and_then(Value::as_bool) == Some(true),
            unstaged: raw.get("unstaged").and_then(Value::as_bool) == Some(true),
            binary,
        });
    }
    let pathspec = match doc.get("pathspec") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(p)) => vec![p.clone()],
        _ => Vec::new(),
    };
    Some(GitFilesResult {
        files,
        pathspec,
        repo_root: s(doc.get("repo_root")),
        generated_at: s(doc.get("generated_at")),
    })
}

fn format_for(doc_format: Option<&Value>, requested: GitDiffFormat) -> GitDiffFormat {
    match doc_format.and_then(Value::as_str) {
        Some("patch") => GitDiffFormat::Patch,
        Some("stat") => GitDiffFormat::Stat,
        Some("name-status") => GitDiffFormat::NameStatus,
        Some("numstat") => GitDiffFormat::Numstat,
        _ => requested,
    }
}

fn field_for_format(format: GitDiffFormat) -> DiffField {
    match format {
        GitDiffFormat::Patch => DiffField::Output,
        GitDiffFormat::Stat => DiffField::StatOutput,
        GitDiffFormat::NameStatus => DiffField::NameStatusOutput,
        GitDiffFormat::Numstat => DiffField::NumstatOutput,
    }
}

const ALL_DIFF_FIELDS: [DiffField; 6] = [
    DiffField::Output,
    DiffField::StatOutput,
    DiffField::NameStatusOutput,
    DiffField::NumstatOutput,
    DiffField::Diff,
    DiffField::Stat,
];

/// `gitDiffFromDoc` — 0.2.x output fields first, drifted Stage-1
/// `diff`/`stat` names after; an all-empty doc is still valid.
pub fn git_diff_from_doc(doc: &Value, requested: GitDiffFormat) -> Option<GitDiffResult> {
    if !contract_allowed(doc) {
        return None;
    }
    let format = format_for(doc.get("format"), requested);
    let preferred = field_for_format(format);
    // Drifted Stage-1 names map onto patch/stat only.
    let drift_for_format = match format {
        GitDiffFormat::Patch => Some(DiffField::Diff),
        GitDiffFormat::Stat => Some(DiffField::Stat),
        _ => None,
    };
    let mut candidates: Vec<DiffField> = vec![preferred];
    if let Some(d) = drift_for_format {
        candidates.push(d);
    }
    for f in [DiffField::Diff, DiffField::Stat] {
        if !candidates.contains(&f) {
            candidates.push(f);
        }
    }
    for f in ALL_DIFF_FIELDS {
        if !candidates.contains(&f) {
            candidates.push(f);
        }
    }
    let mut text = String::new();
    for candidate in &candidates {
        if let Some(v) = doc.get(candidate.key()).and_then(Value::as_str) {
            if !v.is_empty() {
                text = v.to_string();
                break;
            }
        }
    }
    let bytes = num(doc.get("bytes")).unwrap_or(text.chars().count() as f64);
    Some(GitDiffResult {
        format,
        text,
        staged: doc.get("staged").and_then(Value::as_bool) == Some(true),
        truncated: doc.get("truncated").and_then(Value::as_bool) == Some(true),
        bytes,
    })
}

/// `gitCapabilityFromDoc` — `None` on foreign/missing contract.
pub fn git_capability_from_doc(doc: &Value) -> Option<GitCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(GIT_CONTRACT_PREFIX) {
        return None;
    }
    Some(GitCapability {
        contract_ok: true,
        contract: contract.to_string(),
        commands: str_array(doc.get("commands")).into_iter().collect(),
        mutation_commands: str_array(doc.get("mutation_commands")).into_iter().collect(),
        read_only: doc.get("read_only").and_then(Value::as_bool) == Some(true),
    })
}

/// `GitMutationBase`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitMutationBase {
    pub pane_id: String,
    pub repo_root: Option<String>,
    pub command: String,
}

/// `gitMutationFromDoc` — foreign contracts, `ok !== true`, a
/// mismatched `command`, or a missing `pane_id` all reject: a mutation
/// must never be reported as success on a malformed doc.
pub fn git_mutation_from_doc(doc: &Value, command: &str) -> Option<GitMutationBase> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    if let Some(doc_command) = doc.get("command").and_then(Value::as_str) {
        if doc_command != command {
            return None;
        }
    }
    let pane_id = s(doc.get("pane_id"))?;
    Some(GitMutationBase {
        pane_id,
        repo_root: s(doc.get("repo_root")),
        command: command.to_string(),
    })
}

/// `GitCommitResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitCommitResult {
    pub base: GitMutationBase,
    pub sha: String,
    pub summary: String,
}

/// `gitCommit` doc projection — `sha`/`summary` default to "" like TS.
pub fn git_commit_from_doc(doc: &Value) -> Option<GitCommitResult> {
    let base = git_mutation_from_doc(doc, "commit")?;
    Some(GitCommitResult {
        base,
        sha: s(doc.get("sha")).unwrap_or_default(),
        summary: s(doc.get("summary")).unwrap_or_default(),
    })
}

/* ------------------------- error classification ------------------------ */

/// `PluginBoundaryReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginBoundaryReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
}

/// `pluginBoundaryReason` — the single boundary-code → reason table
/// shared by every plugin surface (issue #538). `plugin_timeout`,
/// `plugin_cancelled` and `plugin_exec_failed` map to `unreachable`: the plugin process could
/// not be reached to completion — never a plugin-reported domain
/// failure. `plugin_error` is deliberately absent: it is the plugin's
/// own generic failure and stays a domain error.
pub fn plugin_boundary_reason(code: &str) -> Option<PluginBoundaryReason> {
    Some(match code {
        "plugin_not_installed" => PluginBoundaryReason::NotInstalled,
        "plugin_disabled" => PluginBoundaryReason::Disabled,
        "plugin_incompatible" | "plugin_unsupported_command" | "plugin_bad_output" => {
            PluginBoundaryReason::Incompatible
        }
        "plugin_host_unreachable"
        | "plugin_timeout"
        | "plugin_cancelled"
        | "plugin_exec_failed"
        | "machine_unavailable"
        | "connect_failed"
        | "unreachable" => PluginBoundaryReason::Unreachable,
        _ => return None,
    })
}

/// `classifyGitError` result — boundary unavailability or a
/// plugin-side repository error.
#[derive(Debug, Clone, PartialEq)]
pub enum ClassifiedGitError {
    Unavailable {
        reason: PluginBoundaryReason,
        detail: String,
    },
    RepoError {
        code: String,
        detail: String,
    },
}

/// `classifyGitError` — boundary codes map via the shared table; known
/// plugin `kind`s stay verbatim; unknown codes degrade to `git_error`,
/// never a fake success.
pub fn classify_git_error(code: &str, detail: &str) -> ClassifiedGitError {
    if let Some(reason) = plugin_boundary_reason(code) {
        return ClassifiedGitError::Unavailable {
            reason,
            detail: detail.to_string(),
        };
    }
    let resolved = if REPO_ERROR_KINDS.contains(&code) {
        code.to_string()
    } else {
        "git_error".to_string()
    };
    ClassifiedGitError::RepoError {
        code: resolved,
        detail: detail.to_string(),
    }
}

/// `GitStatusState` from a classified error — the status-section
/// equivalent of `classifyGitError`'s return union.
pub fn git_status_from_error(error: &ClassifiedGitError) -> GitStatusState {
    match error {
        ClassifiedGitError::Unavailable { reason, detail } => GitStatusState::Unavailable {
            reason: match reason {
                PluginBoundaryReason::NotInstalled => GitUnavailableReason::NotInstalled,
                PluginBoundaryReason::Disabled => GitUnavailableReason::Disabled,
                PluginBoundaryReason::Incompatible => GitUnavailableReason::Incompatible,
                PluginBoundaryReason::Unreachable => GitUnavailableReason::Unreachable,
            },
            detail: detail.clone(),
        },
        ClassifiedGitError::RepoError { code, detail } => GitStatusState::RepoError {
            code: code.clone(),
            detail: detail.clone(),
        },
    }
}

/// `REPO_ERROR_LABELS` (+ forge kinds).
pub fn repo_error_label(code: &str) -> String {
    let label = match code {
        "not_a_repo" => "not a git repository",
        "bare_repo" => "bare repository (no work tree)",
        "git_missing" => "git not found on the host",
        "pane_not_found" => "pane no longer exists",
        "no_pane_cwd" => "pane has no working directory",
        "timeout" => "git command timed out",
        "usage" => "plugin usage error",
        "git_error" => "git error",
        "gh_missing" => "gh CLI not found on the host",
        "gh_error" => "gh error — check `gh auth status` on the host",
        other => return format!("git error ({other})"),
    };
    label.to_string()
}

/// `gitErrorText` — one-line classified reason for a failed call.
pub fn git_error_text(error: &ClassifiedGitError) -> String {
    match error {
        ClassifiedGitError::Unavailable { reason, .. } => match reason {
            PluginBoundaryReason::NotInstalled => {
                GitUnavailableReason::NotInstalled.label().to_string()
            }
            PluginBoundaryReason::Disabled => GitUnavailableReason::Disabled.label().to_string(),
            PluginBoundaryReason::Incompatible => {
                GitUnavailableReason::Incompatible.label().to_string()
            }
            PluginBoundaryReason::Unreachable => {
                GitUnavailableReason::Unreachable.label().to_string()
            }
        },
        ClassifiedGitError::RepoError { code, detail } => {
            if detail.is_empty() {
                repo_error_label(code)
            } else {
                format!("{} — {}", repo_error_label(code), detail)
            }
        }
    }
}

/// `supports` — `None` while the probe is in flight (capability not yet
/// resolved), `Some(false)` when the plugin does not advertise the
/// command, `Some(true)` when it does.
pub fn supports(cap: Option<&GitCapability>, command: &str) -> Option<bool> {
    let cap = cap?;
    Some(cap.commands.contains(command))
}

/// `supportsMutation` — same probe against `mutation_commands`.
pub fn supports_mutation(cap: Option<&GitCapability>, command: &str) -> Option<bool> {
    let cap = cap?;
    Some(cap.mutation_commands.contains(command))
}

/* ------------------------------ argv ----------------------------------- */

/// `pushOption` — under strict option parsing a `-`-prefixed value must
/// use the `--name=value` form.
pub fn push_option(args: &mut Vec<String>, name: &str, value: &str) {
    if value.starts_with('-') {
        args.push(format!("{name}={value}"));
    } else {
        args.push(name.to_string());
        args.push(value.to_string());
    }
}

/// `gitStageArgs`/`gitUnstageArgs` — identical argv; only the command
/// differs.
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

/// `gitCommitArgs` — one `-m` per non-empty message, explicit
/// `--allow-empty` only; the plugin never guesses an empty commit.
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

/// `diff` argv — `[pane] [--staged] [--format-flag] [--path …]
/// [--max-bytes N]`. The dialog requests patch format only.
pub fn git_diff_args(
    pane_id: &str,
    staged: bool,
    paths: &[String],
    max_bytes: Option<u64>,
) -> Vec<String> {
    let mut args = vec![pane_id.to_string()];
    if staged {
        args.push("--staged".to_string());
    }
    // `format === "patch"` emits no flag (the plugin default).
    for path in paths {
        if !path.is_empty() {
            push_option(&mut args, "--path", path);
        }
    }
    if let Some(bytes) = max_bytes {
        push_option(&mut args, "--max-bytes", &bytes.to_string());
    }
    args
}

/// `files` argv — `[pane] [--path …]`.
pub fn git_files_args(pane_id: &str, paths: &[String]) -> Vec<String> {
    let mut args = vec![pane_id.to_string()];
    for path in paths {
        if !path.is_empty() {
            push_option(&mut args, "--path", path);
        }
    }
    args
}

/* ------------------------------- log --------------------------------- */

/// `GitPerson` — name/email/date projection (`date` ISO-8601 or null).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitPerson {
    pub name: String,
    pub email: String,
    pub date: Option<String>,
}

/// `GitLogCommit`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitLogCommit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: GitPerson,
    pub committer: GitPerson,
    pub subject: String,
}

/// `GitLogResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitLogResult {
    pub commits: Vec<GitLogCommit>,
    pub has_more: bool,
    pub limit: Option<f64>,
    pub skip: Option<f64>,
    pub repo_root: Option<String>,
    pub generated_at: Option<String>,
}

fn git_person_from_doc(raw: Option<&Value>) -> GitPerson {
    let Some(raw) = raw.filter(|r| is_record(r)) else {
        return GitPerson::default();
    };
    GitPerson {
        name: s(raw.get("name")).unwrap_or_default(),
        email: s(raw.get("email")).unwrap_or_default(),
        date: s(raw.get("date")),
    }
}

/// `gitLogFromDoc` — requires `pane_id` + a `commits` array.
pub fn git_log_from_doc(doc: &Value) -> Option<GitLogResult> {
    if !contract_allowed(doc) {
        return None;
    }
    s(doc.get("pane_id"))?;
    let commits = doc.get("commits")?.as_array()?;
    let mut out = Vec::new();
    for raw in commits {
        if !is_record(raw) {
            continue;
        }
        let Some(sha) = s(raw.get("sha")) else {
            continue;
        };
        out.push(GitLogCommit {
            sha,
            parents: str_array(raw.get("parents")),
            author: git_person_from_doc(raw.get("author")),
            committer: git_person_from_doc(raw.get("committer")),
            subject: s(raw.get("subject")).unwrap_or_default(),
        });
    }
    Some(GitLogResult {
        commits: out,
        has_more: doc.get("has_more").and_then(Value::as_bool) == Some(true),
        limit: num(doc.get("limit")),
        skip: num(doc.get("skip")),
        repo_root: s(doc.get("repo_root")),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ----------------------------- compare ------------------------------- */

/// `GitCompareFile`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitCompareFile {
    pub status: String,
    pub path: String,
    pub old_path: Option<String>,
}

/// `GitCompareResult`.
#[derive(Debug, Clone, PartialEq)]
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

/// `gitCompareFromDoc` — requires `pane_id` + a `files` array.
pub fn git_compare_from_doc(doc: &Value) -> Option<GitCompareResult> {
    if !contract_allowed(doc) {
        return None;
    }
    s(doc.get("pane_id"))?;
    let raw_files = doc.get("files")?.as_array()?;
    let mut files = Vec::new();
    for raw in raw_files {
        if !is_record(raw) {
            continue;
        }
        let Some(path) = s(raw.get("path")) else {
            continue;
        };
        files.push(GitCompareFile {
            status: s(raw.get("status")).unwrap_or_default(),
            path,
            old_path: s(raw.get("old_path")),
        });
    }
    Some(GitCompareResult {
        base: s(doc.get("base")),
        head: s(doc.get("head")),
        merge_base: s(doc.get("merge_base")),
        ahead: num(doc.get("ahead")),
        behind: num(doc.get("behind")),
        files,
        stat: s(doc.get("stat")),
        patch: s(doc.get("patch")),
        patch_truncated: doc.get("patch_truncated").and_then(Value::as_bool) == Some(true),
        patch_bytes: num(doc.get("patch_bytes")),
        repo_root: s(doc.get("repo_root")),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------------- remote ------------------------------ */

/// `GitRemoteInfo` — credentials already stripped plugin-side.
#[derive(Debug, Clone, PartialEq)]
pub struct GitRemoteInfo {
    pub name: String,
    pub url: String,
    pub push_url: String,
}

/// `GitRemoteResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitRemoteResult {
    pub pane_id: String,
    pub repo_root: Option<String>,
    pub remotes: Vec<GitRemoteInfo>,
}

/// `gitRemote` doc validation — unlike the mutation results the TS
/// does not require `ok === true` here; only the contract, an optional
/// `command` match, `pane_id` and the `remotes` array are checked.
pub fn git_remote_from_doc(doc: &Value) -> Option<GitRemoteResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if let Some(doc_command) = doc.get("command").and_then(Value::as_str) {
        if doc_command != "remote" {
            return None;
        }
    }
    let pane_id = s(doc.get("pane_id"))?;
    let raw_remotes = doc.get("remotes")?.as_array()?;
    let mut remotes = Vec::new();
    for raw in raw_remotes {
        if !is_record(raw) {
            continue;
        }
        let Some(name) = s(raw.get("name")) else {
            continue;
        };
        let url = s(raw.get("url")).unwrap_or_default();
        // TS reads `pushUrl` then falls back to `url`.
        let push_url = s(raw.get("pushUrl")).or_else(|| s(raw.get("url"))).unwrap_or_default();
        remotes.push(GitRemoteInfo { name, url, push_url });
    }
    Some(GitRemoteResult {
        pane_id,
        repo_root: s(doc.get("repo_root")),
        remotes,
    })
}

/* ------------------------- sync mutation results --------------------- */

/// `GitBranchResult` — `action` is the requested verb (`create`/`switch`).
#[derive(Debug, Clone, PartialEq)]
pub struct GitBranchResult {
    pub base: GitMutationBase,
    pub action: String,
    pub name: String,
    pub output: String,
}

/// `gitBranchCreate`/`gitBranchSwitch` doc projection.
pub fn git_branch_from_doc(doc: &Value, action: &str) -> Option<GitBranchResult> {
    let base = git_mutation_from_doc(doc, "branch")?;
    Some(GitBranchResult {
        base,
        action: action.to_string(),
        name: s(doc.get("name")).unwrap_or_default(),
        output: s(doc.get("output")).unwrap_or_default(),
    })
}

/// `GitUpstreamResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitUpstreamResult {
    pub base: GitMutationBase,
    pub upstream: String,
    pub output: String,
}

pub fn git_upstream_from_doc(doc: &Value) -> Option<GitUpstreamResult> {
    let base = git_mutation_from_doc(doc, "upstream")?;
    Some(GitUpstreamResult {
        base,
        upstream: s(doc.get("upstream")).unwrap_or_default(),
        output: s(doc.get("output")).unwrap_or_default(),
    })
}

/// `GitFetchResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitFetchResult {
    pub base: GitMutationBase,
    pub remote: Option<String>,
    pub prune: bool,
    pub output: String,
}

pub fn git_fetch_from_doc(doc: &Value) -> Option<GitFetchResult> {
    let base = git_mutation_from_doc(doc, "fetch")?;
    Some(GitFetchResult {
        base,
        remote: s(doc.get("remote")),
        prune: doc.get("prune").and_then(Value::as_bool) == Some(true),
        output: s(doc.get("output")).unwrap_or_default(),
    })
}

/// `GitPushResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitPushResult {
    pub base: GitMutationBase,
    pub remote: Option<String>,
    pub refspec: Option<String>,
    pub set_upstream: bool,
    pub force_with_lease: bool,
    pub output: String,
}

pub fn git_push_from_doc(doc: &Value) -> Option<GitPushResult> {
    let base = git_mutation_from_doc(doc, "push")?;
    Some(GitPushResult {
        base,
        remote: s(doc.get("remote")),
        refspec: s(doc.get("refspec")),
        set_upstream: doc.get("set_upstream").and_then(Value::as_bool) == Some(true),
        force_with_lease: doc.get("force_with_lease").and_then(Value::as_bool) == Some(true),
        output: s(doc.get("output")).unwrap_or_default(),
    })
}

/* ------------------------------- forge -------------------------------- */

/// `GitPrActor` — `author` is a login string or `{login}` object.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitPrActor {
    pub login: Option<String>,
}

fn git_pr_actor(raw: Option<&Value>) -> GitPrActor {
    match raw {
        Some(Value::String(login)) => GitPrActor {
            login: Some(login.clone()),
        },
        Some(v) if is_record(v) => GitPrActor {
            login: s(v.get("login")),
        },
        _ => GitPrActor::default(),
    }
}

/// `GitPrSummary` — a `pr list` row.
#[derive(Debug, Clone, PartialEq)]
pub struct GitPrSummary {
    pub number: f64,
    pub title: String,
    pub state: String,
    pub is_draft: bool,
    pub author: GitPrActor,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub updated_at: Option<String>,
    pub url: String,
}

fn git_pr_summary_from_doc(raw: &Value) -> Option<GitPrSummary> {
    if !is_record(raw) {
        return None;
    }
    let number = num(raw.get("number"))?;
    Some(GitPrSummary {
        number,
        title: s(raw.get("title")).unwrap_or_default(),
        state: s(raw.get("state")).unwrap_or_default(),
        is_draft: raw.get("isDraft").and_then(Value::as_bool) == Some(true),
        author: git_pr_actor(raw.get("author")),
        head_ref_name: s(raw.get("headRefName")).unwrap_or_default(),
        base_ref_name: s(raw.get("baseRefName")).unwrap_or_default(),
        updated_at: s(raw.get("updatedAt")),
        url: s(raw.get("url")).unwrap_or_default(),
    })
}

/// `GitPrCheck`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitPrCheck {
    pub name: Option<String>,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub workflow: Option<String>,
}

/// `GitPrReview`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitPrReview {
    pub author: Option<String>,
    pub state: Option<String>,
    pub submitted_at: Option<String>,
}

/// `GitPrView` — bounded `pr view`/`pr status` projection.
#[derive(Debug, Clone, PartialEq)]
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

fn git_pr_view_from_doc(raw: Option<&Value>) -> Option<GitPrView> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let number = num(raw.get("number"))?;
    let checks = raw
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|c| is_record(c))
                .map(|c| GitPrCheck {
                    name: s(c.get("name")),
                    status: s(c.get("status")),
                    conclusion: s(c.get("conclusion")),
                    workflow: s(c.get("workflow")),
                })
                .collect()
        })
        .unwrap_or_default();
    let reviews = raw
        .get("reviews")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|r| is_record(r))
                .map(|r| GitPrReview {
                    author: s(r.get("author")),
                    state: s(r.get("state")),
                    submitted_at: s(r.get("submittedAt")),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(GitPrView {
        number,
        title: s(raw.get("title")).unwrap_or_default(),
        state: s(raw.get("state")).unwrap_or_default(),
        is_draft: raw.get("isDraft").and_then(Value::as_bool) == Some(true),
        author: git_pr_actor(raw.get("author")),
        head_ref_name: s(raw.get("headRefName")).unwrap_or_default(),
        base_ref_name: s(raw.get("baseRefName")).unwrap_or_default(),
        mergeable: s(raw.get("mergeable")),
        merge_state_status: s(raw.get("mergeStateStatus")),
        review_decision: s(raw.get("reviewDecision")),
        url: s(raw.get("url")).unwrap_or_default(),
        body: s(raw.get("body")).unwrap_or_default(),
        body_truncated: raw.get("body_truncated").and_then(Value::as_bool) == Some(true),
        additions: num(raw.get("additions")),
        deletions: num(raw.get("deletions")),
        changed_files: num(raw.get("changedFiles")),
        created_at: s(raw.get("createdAt")),
        updated_at: s(raw.get("updatedAt")),
        checks,
        checks_truncated: raw.get("checks_truncated").and_then(Value::as_bool) == Some(true),
        reviews,
    })
}

/// `GitPrBase` — shared `pr` document projection; `command == "pr"`
/// and the requested `action` are both required.
#[derive(Debug, Clone, PartialEq)]
pub struct GitPrBase {
    pub pane_id: String,
    pub repo_root: Option<String>,
    pub repo: Option<String>,
    pub generated_at: Option<String>,
}

fn git_pr_base_from_doc(doc: &Value, action: &str) -> Option<GitPrBase> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("pr") {
        return None;
    }
    if doc.get("action").and_then(Value::as_str) != Some(action) {
        return None;
    }
    let pane_id = s(doc.get("pane_id"))?;
    Some(GitPrBase {
        pane_id,
        repo_root: s(doc.get("repo_root")),
        repo: s(doc.get("repo")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `GitPrListResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitPrListResult {
    pub base: GitPrBase,
    pub prs: Vec<GitPrSummary>,
}

pub fn git_pr_list_from_doc(doc: &Value) -> Option<GitPrListResult> {
    let base = git_pr_base_from_doc(doc, "list")?;
    let raw_prs = doc.get("prs")?.as_array()?;
    let prs = raw_prs.iter().filter_map(git_pr_summary_from_doc).collect();
    Some(GitPrListResult { base, prs })
}

/// `GitPrStatusResult` — `pr: None` is the normal "no open PR" state.
#[derive(Debug, Clone, PartialEq)]
pub struct GitPrStatusResult {
    pub base: GitPrBase,
    pub branch: String,
    pub detached: bool,
    pub pr: Option<GitPrView>,
}

pub fn git_pr_status_from_doc(doc: &Value) -> Option<GitPrStatusResult> {
    let base = git_pr_base_from_doc(doc, "status")?;
    let branch = s(doc.get("branch"))?;
    let pr = match doc.get("pr") {
        None | Some(Value::Null) => None,
        raw => git_pr_view_from_doc(raw),
    };
    Some(GitPrStatusResult {
        base,
        branch,
        detached: doc.get("detached").and_then(Value::as_bool) == Some(true),
        pr,
    })
}

/// `GitPrViewResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitPrViewResult {
    pub base: GitPrBase,
    pub pr: GitPrView,
}

pub fn git_pr_view_from_result_doc(doc: &Value) -> Option<GitPrViewResult> {
    let base = git_pr_base_from_doc(doc, "view")?;
    let pr = git_pr_view_from_doc(doc.get("pr"))?;
    Some(GitPrViewResult { base, pr })
}

/// `GitPrCreateResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct GitPrCreateResult {
    pub base: GitPrBase,
    pub url: String,
    pub number: Option<f64>,
}

pub fn git_pr_create_from_doc(doc: &Value) -> Option<GitPrCreateResult> {
    let base = git_pr_base_from_doc(doc, "create")?;
    if doc.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let url = s(doc.get("url"))?;
    Some(GitPrCreateResult {
        base,
        url,
        number: num(doc.get("number")),
    })
}

/* ------------------------------ argv (rest) --------------------------- */

/// `log` argv — `[pane] [--limit N] [--skip N]` (`--skip` only when >0).
pub fn git_log_args(pane_id: &str, limit: u32, skip: usize) -> Vec<String> {
    let mut args = vec![pane_id.to_string()];
    push_option(&mut args, "--limit", &limit.to_string());
    if skip > 0 {
        push_option(&mut args, "--skip", &skip.to_string());
    }
    args
}

/// `compare` argv — `[pane] [base [head]] [--max-bytes N]`; the
/// positional encoding matches `fetchGitCompare` exactly.
pub fn git_compare_args(pane_id: &str, base: &str, head: &str, max_bytes: Option<u64>) -> Vec<String> {
    let base = base.trim();
    let head = head.trim();
    let mut args = vec![pane_id.to_string()];
    if !base.is_empty() && !head.is_empty() {
        args.push(base.to_string());
        args.push(head.to_string());
    } else if !base.is_empty() {
        args.push(base.to_string());
    } else if !head.is_empty() {
        args.push("HEAD".to_string());
        args.push(head.to_string());
    }
    if let Some(bytes) = max_bytes {
        push_option(&mut args, "--max-bytes", &bytes.to_string());
    }
    args
}

/// `remote` argv — `[pane]`.
pub fn git_remote_args(pane_id: &str) -> Vec<String> {
    vec![pane_id.to_string()]
}

/// `branch` argv — `["branch", action, pane, name]` + `--switch` for
/// `create` with `switch_to`.
pub fn git_branch_args(action: &str, pane_id: &str, name: &str, switch_to: bool) -> Vec<String> {
    let mut args = vec![
        "branch".to_string(),
        action.to_string(),
        pane_id.to_string(),
        name.to_string(),
    ];
    if action == "create" && switch_to {
        args.push("--switch".to_string());
    }
    args
}

/// `upstream` argv — `["upstream", pane, ref]`.
pub fn git_upstream_args(pane_id: &str, upstream: &str) -> Vec<String> {
    vec![
        "upstream".to_string(),
        pane_id.to_string(),
        upstream.to_string(),
    ]
}

/// `fetch` argv — `["fetch", pane, remote?, --prune?]`.
pub fn git_fetch_args(pane_id: &str, remote: &str, prune: bool) -> Vec<String> {
    let mut args = vec!["fetch".to_string(), pane_id.to_string()];
    let remote = remote.trim();
    if !remote.is_empty() {
        args.push(remote.to_string());
    }
    if prune {
        args.push("--prune".to_string());
    }
    args
}

/// `push` argv — `["push", pane, remote?, refspec?, --set-upstream?,
/// --force-with-lease?]`. A refspec without a remote is a `usage`
/// error (the positional would bind as the remote plugin-side).
pub fn git_push_args(
    pane_id: &str,
    remote: &str,
    refspec: &str,
    set_upstream: bool,
    force_with_lease: bool,
) -> Result<Vec<String>, String> {
    let mut args = vec!["push".to_string(), pane_id.to_string()];
    let remote = remote.trim();
    let refspec = refspec.trim();
    if !remote.is_empty() {
        args.push(remote.to_string());
    }
    if !refspec.is_empty() {
        if remote.is_empty() {
            return Err("push refspec requires a remote".to_string());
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

/// `pr list` argv — `["list", pane, --state?, --limit?, --head?,
/// --repo?]`.
pub fn git_pr_list_args(
    pane_id: &str,
    state: Option<&str>,
    limit: Option<u32>,
    head: &str,
    repo: &str,
) -> Vec<String> {
    let mut args = vec!["list".to_string(), pane_id.to_string()];
    if let Some(state) = state {
        push_option(&mut args, "--state", state);
    }
    if let Some(limit) = limit {
        push_option(&mut args, "--limit", &limit.to_string());
    }
    let head = head.trim();
    if !head.is_empty() {
        push_option(&mut args, "--head", head);
    }
    let repo = repo.trim();
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/// `pr status` argv — `["status", pane, --repo?]`.
pub fn git_pr_status_args(pane_id: &str, repo: &str) -> Vec<String> {
    let mut args = vec!["status".to_string(), pane_id.to_string()];
    let repo = repo.trim();
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/// `pr view` argv — `["view", pane, number, --repo?]`.
pub fn git_pr_view_args(pane_id: &str, number: f64, repo: &str) -> Vec<String> {
    let mut args = vec![
        "view".to_string(),
        pane_id.to_string(),
        number.to_string(),
    ];
    let repo = repo.trim();
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/// `pr create` argv — `["create", pane, --title T, --body|--body-file,
/// --draft?, --base?, --head?, --repo?]`.
pub fn git_pr_create_args(
    pane_id: &str,
    title: &str,
    body: &str,
    draft: bool,
    base: &str,
    head: &str,
    repo: &str,
) -> Vec<String> {
    let mut args = vec!["create".to_string(), pane_id.to_string()];
    push_option(&mut args, "--title", title);
    if !body.is_empty() {
        push_option(&mut args, "--body", body);
    }
    if draft {
        args.push("--draft".to_string());
    }
    let base = base.trim();
    if !base.is_empty() {
        push_option(&mut args, "--base", base);
    }
    let head = head.trim();
    if !head.is_empty() {
        push_option(&mut args, "--head", head);
    }
    let repo = repo.trim();
    if !repo.is_empty() {
        push_option(&mut args, "--repo", repo);
    }
    args
}

/// `HistorySection` limit choices — `LOG_LIMITS`.
pub const LOG_LIMITS: [u32; 3] = [25, 50, 100];

/// `CompareSection` diff bound — `maxBytes: 256 * 1024`.
pub const COMPARE_MAX_BYTES: u64 = 256 * 1024;

/// Fetch/push/pr network budget — `GIT_REMOTE_TIMEOUT_MS` (the bridge
/// caps `timeout_ms` at 120 s).
pub const GIT_REMOTE_TIMEOUT_MS: u64 = 120_000;

/// `PR_LIST_STATES` — the list state filter choices, in order.
pub const PR_LIST_STATES: [&str; 4] = ["open", "closed", "merged", "all"];

/// `relativeTime` — "just now"/`Nm ago`/`Nh ago`/`Nd ago`/locale date.
/// ISO-8601 parsing is limited to the shapes git emits (RFC 3339); an
/// unparseable or absent timestamp renders "" like the TS `NaN` guard.
pub fn relative_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return String::new();
    };
    let Some(then) = parse_rfc3339_ms(iso) else {
        return String::new();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let seconds = ((now - then) / 1000).max(0);
    if seconds < 60 {
        return "just now".to_string();
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}d ago");
    }
    // `toLocaleDateString` analogue — ISO date prefix is the stable,
    // locale-independent rendering for a terminal-style surface.
    iso.get(..10).unwrap_or(iso).to_string()
}

/// Minimal RFC 3339 → epoch ms (`YYYY-MM-DDTHH:MM:SS[.fff]Z|±HH:MM`).
/// Returns `None` on any deviation — callers degrade to "".
fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        s.get(range)?.parse::<i64>().ok()
    };
    let year = num(0..4)?;
    let month = num(5..7)?;
    let day = num(8..10)?;
    let hour = num(11..13)?;
    let minute = num(14..16)?;
    let second = num(17..19)?;
    // Days-from-civil (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut ms = days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1000;
    // Fractional seconds — `i` ends on the first non-digit after `.`.
    let mut i = 19;
    if bytes.get(19) == Some(&b'.') {
        i = 20;
        let mut frac = 0i64;
        let mut digits = 0;
        while let Some(&b) = bytes.get(i) {
            if !b.is_ascii_digit() {
                break;
            }
            if digits < 3 {
                frac = frac * 10 + (b - b'0') as i64;
                digits += 1;
            }
            i += 1;
        }
        while digits < 3 {
            frac *= 10;
            digits += 1;
        }
        ms += frac;
    }
    // Zone offset — `Z` or `±HH:MM`.
    let zone = s.get(i.min(s.len())..).unwrap_or("");
    let offset_min = if zone == "Z" || zone.is_empty() {
        0
    } else if zone.len() >= 6 && (zone.starts_with('+') || zone.starts_with('-')) {
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let zh: i64 = zone.get(1..3)?.parse().ok()?;
        let zm: i64 = zone.get(4..6)?.parse().ok()?;
        sign * (zh * 60 + zm)
    } else {
        return None;
    };
    Some(ms - offset_min * 60_000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status_doc() -> Value {
        json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "p1",
            "generated_at": "2025-01-01T00:00:00Z",
            "repo": {"root": "/repo", "git_dir": "/repo/.git", "git_common_dir": "/repo/.git", "bare": false},
            "branch": {"name": "main", "detached": false, "upstream": "origin/main", "ahead": 2, "behind": 1},
            "changes": {"staged": 1, "unstaged": 2, "untracked": 3, "conflicted": 0},
            "warnings": [],
        })
    }

    #[test]
    fn status_parse_and_foreign_contract() {
        let s = git_status_from_doc(&status_doc()).unwrap();
        assert_eq!(s.branch.name, "main");
        assert_eq!(s.total_changes(), 6.0);
        assert!(!s.linked_worktree());
        let foreign = json!({"contract": "other/v1", "pane_id": "p", "repo": {}, "branch": {}, "changes": {}});
        assert!(git_status_from_doc(&foreign).is_none());
    }

    #[test]
    fn files_parse_groups_and_letters() {
        let doc = json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "p1",
            "files": [
                {"path": "a.rs", "index": "M", "worktree": " ", "kind": "modified", "staged": true, "unstaged": false},
                {"path": "b.rs", "kind": "untracked", "staged": false, "unstaged": true},
                {"path": "old.rs", "old_path": "older.rs", "kind": "renamed", "staged": true, "unstaged": false},
            ],
        });
        let f = git_files_from_doc(&doc).unwrap();
        assert_eq!(f.files[0].group(), FileGroup::Staged);
        assert_eq!(f.files[0].status_letters(), "M");
        assert_eq!(f.files[1].group(), FileGroup::Untracked);
        assert_eq!(f.files[1].status_letters(), "?");
        assert_eq!(f.files[2].label(), "older.rs → old.rs");
    }

    #[test]
    fn diff_field_fallback_order() {
        // Drifted Stage-1 `diff` field is found when 0.2.x fields absent.
        let doc = json!({
            "contract": "herdr-plugins.git/v1",
            "format": "patch",
            "diff": "patch text",
        });
        let d = git_diff_from_doc(&doc, GitDiffFormat::Patch).unwrap();
        assert_eq!(d.text, "patch text");
        assert_eq!(d.format, GitDiffFormat::Patch);
        // Empty doc is still valid with empty text.
        let empty = git_diff_from_doc(&json!({"contract": "herdr-plugins.git/v1"}), GitDiffFormat::Patch).unwrap();
        assert_eq!(empty.text, "");
    }

    #[test]
    fn capability_parse() {
        let doc = json!({
            "contract": "herdr-plugins.git/v1",
            "commands": ["status", "files", "diff"],
            "mutation_commands": ["stage", "commit"],
            "read_only": false,
        });
        let cap = git_capability_from_doc(&doc).unwrap();
        assert!(supports(Some(&cap), "status") == Some(true));
        assert!(supports(Some(&cap), "log") == Some(false));
        assert!(supports_mutation(Some(&cap), "commit") == Some(true));
        assert!(supports(None, "status").is_none());
        assert!(git_capability_from_doc(&json!({"contract": "x"})).is_none());
    }

    #[test]
    fn mutation_doc_validation() {
        let ok = json!({
            "contract": "herdr-plugins.git/v1",
            "ok": true,
            "command": "commit",
            "pane_id": "p1",
            "repo_root": "/repo",
            "sha": "abc123",
            "summary": "msg",
        });
        let c = git_commit_from_doc(&ok).unwrap();
        assert_eq!(c.sha, "abc123");
        // ok !== true rejects.
        let bad = json!({"contract": "herdr-plugins.git/v1", "ok": false, "pane_id": "p"});
        assert!(git_commit_from_doc(&bad).is_none());
        // Mismatched command rejects.
        let wrong = json!({"contract": "herdr-plugins.git/v1", "ok": true, "command": "push", "pane_id": "p"});
        assert!(git_mutation_from_doc(&wrong, "commit").is_none());
    }

    #[test]
    fn classify_boundary_and_repo_errors() {
        let b = classify_git_error("plugin_timeout", "deadline");
        assert!(matches!(
            b,
            ClassifiedGitError::Unavailable {
                reason: PluginBoundaryReason::Unreachable,
                ..
            }
        ));
        let r = classify_git_error("not_a_repo", "no git");
        assert!(matches!(
            r,
            ClassifiedGitError::RepoError { ref code, .. } if code == "not_a_repo"
        ));
        let u = classify_git_error("something_new", "?");
        assert!(matches!(
            u,
            ClassifiedGitError::RepoError { ref code, .. } if code == "git_error"
        ));
    }

    #[test]
    fn argv_builders() {
        assert_eq!(
            git_commit_args("p1", &["one".into(), " ".into(), "two".into()], true),
            vec!["p1", "-m", "one", "-m", "two", "--allow-empty"]
        );
        // `-`-prefixed values use `--name=value`.
        assert_eq!(
            git_stage_args("p1", false, &["-weird".to_string(), "ok.rs".to_string()]),
            vec!["p1", "--path=-weird", "--path", "ok.rs"]
        );
        assert_eq!(
            git_diff_args("p1", true, &["a.rs".into()], Some(1024)),
            vec!["p1", "--staged", "--path", "a.rs", "--max-bytes", "1024"]
        );
    }

    /* --------------------- #685: remaining sections ------------------- */

    #[test]
    fn log_parse_and_argv() {
        let doc = json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "p1",
            "commits": [
                {"sha": "abc1234def", "parents": ["p0"],
                 "author": {"name": "A", "email": "a@x", "date": "2025-01-02T03:04:05Z"},
                 "committer": {"name": "C"}, "subject": "first"},
                {"sha": "bad"},
            ],
            "has_more": true,
            "limit": 25,
            "skip": 0,
        });
        let l = git_log_from_doc(&doc).unwrap();
        assert_eq!(l.commits.len(), 2);
        assert_eq!(l.commits[0].sha, "abc1234def");
        assert_eq!(l.commits[0].author.date.as_deref(), Some("2025-01-02T03:04:05Z"));
        assert!(l.has_more);
        assert_eq!(
            git_log_args("p1", 50, 0),
            vec!["p1", "--limit", "50"]
        );
        assert_eq!(
            git_log_args("p1", 25, 50),
            vec!["p1", "--limit", "25", "--skip", "50"]
        );
        // Missing commits array rejects.
        assert!(git_log_from_doc(&json!({"contract": "herdr-plugins.git/v1", "pane_id": "p"})).is_none());
    }

    #[test]
    fn compare_parse_and_argv() {
        let doc = json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "p1",
            "base": "origin/main", "head": "HEAD", "merge_base": "mb123",
            "ahead": 2, "behind": 1,
            "files": [{"status": "M", "path": "a.rs", "old_path": null}],
            "stat": " a.rs | 2 +-", "patch": "diff --git", "patch_truncated": false,
            "patch_bytes": 100,
        });
        let c = git_compare_from_doc(&doc).unwrap();
        assert_eq!(c.files.len(), 1);
        assert_eq!(c.patch.as_deref(), Some("diff --git"));
        assert_eq!(c.ahead, Some(2.0));
        // Positional encoding: both / base-only / head-only / neither.
        assert_eq!(
            git_compare_args("p1", "main", "HEAD", Some(1024)),
            vec!["p1", "main", "HEAD", "--max-bytes", "1024"]
        );
        assert_eq!(git_compare_args("p1", " main ", "", None), vec!["p1", "main"]);
        assert_eq!(git_compare_args("p1", "", "feature", None), vec!["p1", "HEAD", "feature"]);
        assert_eq!(git_compare_args("p1", "", "", Some(256)), vec!["p1", "--max-bytes", "256"]);
    }

    #[test]
    fn remote_parse_and_argv() {
        let doc = json!({
            "contract": "herdr-plugins.git/v1",
            "ok": true, "command": "remote", "pane_id": "p1",
            "remotes": [
                {"name": "origin", "url": "https://x/r.git"},
                {"name": "up", "url": "https://x/u.git", "pushUrl": "git@x:u.git"},
            ],
        });
        let r = git_remote_from_doc(&doc).unwrap();
        assert_eq!(r.remotes.len(), 2);
        assert_eq!(r.remotes[1].push_url, "git@x:u.git");
        // push_url falls back to url.
        assert_eq!(r.remotes[0].push_url, "https://x/r.git");
        // Foreign command rejects; missing remotes array rejects.
        let wrong = json!({"contract": "herdr-plugins.git/v1", "command": "push", "pane_id": "p", "remotes": []});
        assert!(git_remote_from_doc(&wrong).is_none());
        assert_eq!(git_remote_args("p1"), vec!["p1"]);
    }

    #[test]
    fn sync_mutation_docs_and_argv() {
        let branch = json!({
            "contract": "herdr-plugins.git/v1", "ok": true, "command": "branch",
            "pane_id": "p1", "name": "feat", "output": "",
        });
        let b = git_branch_from_doc(&branch, "create").unwrap();
        assert_eq!(b.name, "feat");
        let up = json!({
            "contract": "herdr-plugins.git/v1", "ok": true, "command": "upstream",
            "pane_id": "p1", "upstream": "origin/main",
        });
        assert_eq!(git_upstream_from_doc(&up).unwrap().upstream, "origin/main");
        let push = json!({
            "contract": "herdr-plugins.git/v1", "ok": true, "command": "push",
            "pane_id": "p1", "set_upstream": true,
        });
        assert!(git_push_from_doc(&push).unwrap().set_upstream);
        assert_eq!(
            git_branch_args("create", "p1", "feat", true),
            vec!["branch", "create", "p1", "feat", "--switch"]
        );
        assert_eq!(
            git_branch_args("switch", "p1", "main", true),
            vec!["branch", "switch", "p1", "main"]
        );
        assert_eq!(
            git_upstream_args("p1", "origin/main"),
            vec!["upstream", "p1", "origin/main"]
        );
        assert_eq!(
            git_fetch_args("p1", " origin ", true),
            vec!["fetch", "p1", "origin", "--prune"]
        );
        assert_eq!(
            git_push_args("p1", "origin", "main", true, true).unwrap(),
            vec!["push", "p1", "origin", "main", "--set-upstream", "--force-with-lease"]
        );
        // Refspec without remote is a usage error, never argv.
        assert!(git_push_args("p1", "", "main", false, false).is_err());
        assert!(git_push_args("p1", "", "", false, false).unwrap().len() == 2);
    }

    #[test]
    fn pr_docs_and_argv() {
        let list = json!({
            "contract": "herdr-plugins.git/v1", "command": "pr", "action": "list",
            "pane_id": "p1", "repo": "o/r",
            "prs": [{"number": 7, "title": "T", "state": "OPEN", "isDraft": true,
                     "author": {"login": "me"}, "headRefName": "f", "baseRefName": "main",
                     "updatedAt": "2025-01-01T00:00:00Z", "url": "https://x/pr/7"}],
        });
        let l = git_pr_list_from_doc(&list).unwrap();
        assert_eq!(l.prs[0].number, 7.0);
        assert_eq!(l.prs[0].author.login.as_deref(), Some("me"));
        // Wrong action rejects.
        let wrong = json!({"contract": "herdr-plugins.git/v1", "command": "pr", "action": "view", "pane_id": "p", "pr": {"number": 1}});
        assert!(git_pr_list_from_doc(&wrong).is_none());
        // status: pr:null is the normal no-PR state.
        let status = json!({
            "contract": "herdr-plugins.git/v1", "command": "pr", "action": "status",
            "pane_id": "p1", "branch": "main", "detached": false, "pr": null,
        });
        let st = git_pr_status_from_doc(&status).unwrap();
        assert!(st.pr.is_none());
        // view doc requires a pr object with a number.
        let view = json!({
            "contract": "herdr-plugins.git/v1", "command": "pr", "action": "view",
            "pane_id": "p1", "pr": {"number": 7, "title": "T", "state": "OPEN",
                "statusCheckRollup": [{"name": "ci", "status": "COMPLETED", "conclusion": "SUCCESS"}],
                "reviews": [{"author": "r", "state": "APPROVED", "submittedAt": "2025-01-01T00:00:00Z"}]},
        });
        let v = git_pr_view_from_result_doc(&view).unwrap();
        assert_eq!(v.pr.checks.len(), 1);
        assert_eq!(v.pr.reviews[0].state.as_deref(), Some("APPROVED"));
        // create requires ok:true + url.
        let create = json!({
            "contract": "herdr-plugins.git/v1", "command": "pr", "action": "create",
            "pane_id": "p1", "ok": true, "url": "https://x/pr/9", "number": 9,
        });
        assert_eq!(git_pr_create_from_doc(&create).unwrap().number, Some(9.0));
        let bad_create = json!({"contract": "herdr-plugins.git/v1", "command": "pr", "action": "create", "pane_id": "p", "url": "u"});
        assert!(git_pr_create_from_doc(&bad_create).is_none());
        // argv shapes.
        assert_eq!(
            git_pr_list_args("p1", Some("open"), None, " feat ", "o/r"),
            vec!["list", "p1", "--state", "open", "--head", "feat", "--repo", "o/r"]
        );
        assert_eq!(
            git_pr_status_args("p1", ""),
            vec!["status", "p1"]
        );
        assert_eq!(
            git_pr_view_args("p1", 7.0, "o/r"),
            vec!["view", "p1", "7", "--repo", "o/r"]
        );
        assert_eq!(
            git_pr_create_args("p1", "T", "body", true, "main", "f", ""),
            vec!["create", "p1", "--title", "T", "--body", "body", "--draft", "--base", "main", "--head", "f"]
        );
    }

    #[test]
    fn relative_time_buckets() {
        assert_eq!(relative_time(None), "");
        assert_eq!(relative_time(Some("not a date")), "");
        // A far-past timestamp renders the ISO date prefix.
        let old = relative_time(Some("2020-01-02T03:04:05Z"));
        assert_eq!(old, "2020-01-02");
        // A future timestamp clamps to "just now" (TS `Math.max(0, …)`).
        assert_eq!(relative_time(Some("2999-01-01T00:00:00Z")), "just now");
        // Offset zones parse too.
        assert!(!relative_time(Some("2020-01-02T03:04:05+09:00")).is_empty());
    }
}
