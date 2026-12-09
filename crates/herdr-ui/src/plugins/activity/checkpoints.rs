//! Checkpoints surface state layer — Rust port of
//! `src/shell/plugins/activity/checkpoints.ts` (issue #716).
//!
//! `rebuildup.checkpoints` on the host owns hidden-ref worktree
//! checkpoints through the `herdr-plugins.checkpoints/v1` contract.
//! Commands are flat words (`create`, `save`, `list`, `show`, `diff`,
//! `plan`, `restore`, `restore-group`, `delete`, `gc`, `prune`)
//! carried as the `plugin_call` command; `capability.commands`
//! advertises the same words and `mutation_commands` carries the
//! mutating subset.
//!
//! Honest-state rules (ADR-0016/0017): `show`/`plan` keep
//! `ref.exists:false` visible, `delete` is idempotent
//! (`ref_existed:false` + `warnings`), partial group outcomes arrive
//! as `ok:false` + a bridge-attached `error` block with the full
//! per-repo report — every parser preserves them verbatim.
//!
//! The TS keeps no per-machine status store: the surface state is
//! the `capability` probe cache (30 s ok / 10 s err TTL, inflight
//! dedup) plus component-local list/selection/dialog state, which
//! the view layer owns. [`CheckpointsStore`] mirrors the module-level
//! `capabilityCache`/`capabilityInflight` only.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::git::{plugin_boundary_reason, PluginBoundaryReason};

pub const CHECKPOINTS_PLUGIN_ID: &str = "rebuildup.checkpoints";
pub const CHECKPOINTS_CONTRACT_PREFIX: &str = "herdr-plugins.checkpoints/";

const CAPABILITY_TTL_MS: u64 = 30_000;
const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;

/* ------------------------- error classification ----------------------- */

/// Boundary-level unavailability (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl CheckpointsUnavailableReason {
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

/// `UNAVAILABLE_LABELS` — the surface's one-line reason text.
pub fn unavailable_label(reason: CheckpointsUnavailableReason) -> &'static str {
    match reason {
        CheckpointsUnavailableReason::NotInstalled => "checkpoints plugin not installed",
        CheckpointsUnavailableReason::Disabled => "checkpoints plugin disabled",
        CheckpointsUnavailableReason::Incompatible => "checkpoints contract incompatible",
        CheckpointsUnavailableReason::Unreachable => "checkpoints host unreachable",
        CheckpointsUnavailableReason::Error => "checkpoints unavailable",
    }
}

/// Plugin `error.kind` values from the checkpoints-v1 contract —
/// unknown codes degrade to `plugin_error` rather than collapsing
/// into a fake success.
const CHECKPOINTS_ERROR_KINDS: &[&str] = &[
    // Repo resolution / capture refusals.
    "not_a_repo",
    "bare_repo",
    "empty_repo",
    "sparse_checkout",
    // State lookups.
    "unknown_checkpoint",
    "cross_repo",
    // Pane resolution (create via pane id).
    "pane_not_found",
    "no_pane_cwd",
    // plan/restore target resolution and safety gates (contract v1 rev 2).
    "repo_mismatch",
    "checkpoint_ref_missing",
    "shared_worktree",
    "session_unreachable",
    // Restore mutation/verify failures (carry pre_restore_* fields).
    "restore_failed",
    "clean_failed",
    "clean_incomplete",
    "restore_verify_failed",
    // Multi-repo groups + retention (contract rev 3).
    "unknown_group",
    // Partial group outcomes.
    "partial_save",
    "partial_restore",
    // gc/prune when NO repo could be evaluated/scanned.
    "unreachable_repos",
    // Shared git-core spawn failures.
    "git_missing",
    "timeout",
    "git_error",
    "usage",
];

/// `CheckpointsError` — boundary unavailability or a plugin-side
/// error with verbatim detail and bounded contract `fields`
/// (`panes`, `pre_restore_*`, …) forwarded by the bridge.
#[derive(Debug, Clone, PartialEq)]
pub enum ClassifiedCheckpointsError {
    Unavailable {
        reason: CheckpointsUnavailableReason,
        detail: String,
    },
    Plugin {
        code: String,
        detail: String,
        /// Bridge error extras (`ApiError.fields`) — kept as the raw
        /// JSON object so `panes`/`pre_restore_*` stay verbatim.
        fields: Option<Value>,
    },
}

/// `classifyCheckpointsError` — boundary codes map to `unavailable`
/// reasons; every known plugin kind keeps its code; unknown codes
/// degrade to `plugin_error`.
pub fn classify_checkpoints_error(
    code: &str,
    detail: &str,
    fields: Option<&Value>,
) -> ClassifiedCheckpointsError {
    if let Some(boundary) = plugin_boundary_reason(code) {
        let reason = match boundary {
            PluginBoundaryReason::NotInstalled => CheckpointsUnavailableReason::NotInstalled,
            PluginBoundaryReason::Disabled => CheckpointsUnavailableReason::Disabled,
            PluginBoundaryReason::Incompatible => CheckpointsUnavailableReason::Incompatible,
            PluginBoundaryReason::Unreachable => CheckpointsUnavailableReason::Unreachable,
        };
        return ClassifiedCheckpointsError::Unavailable {
            reason,
            detail: detail.to_string(),
        };
    }
    let code = if CHECKPOINTS_ERROR_KINDS.contains(&code) {
        code
    } else {
        "plugin_error"
    };
    ClassifiedCheckpointsError::Plugin {
        code: code.to_string(),
        detail: detail.to_string(),
        fields: fields.cloned(),
    }
}

/// `PLUGIN_ERROR_LABELS` — the surface's per-kind one-liner.
pub fn plugin_error_label(code: &str) -> String {
    let label = match code {
        "not_a_repo" => "not a git repository",
        "bare_repo" => "bare repository (no work tree)",
        "empty_repo" => "repository has no commits yet",
        "sparse_checkout" => "sparse checkout not supported by checkpoints v1",
        "unknown_checkpoint" => "unknown checkpoint",
        "cross_repo" => "checkpoints belong to different repositories",
        "pane_not_found" => "pane not found in session snapshot",
        "no_pane_cwd" => "pane has no cwd",
        "git_missing" => "git not found on the host",
        "timeout" => "git command timed out",
        "git_error" => "git error",
        "usage" => "invalid arguments",
        "repo_mismatch" => "target is not a worktree of this repository",
        "checkpoint_ref_missing" => "checkpoint hidden ref no longer exists",
        "shared_worktree" => "worktree is shared by other live panes",
        "session_unreachable" => "herdr session unreachable — isolation cannot be proven",
        "restore_failed" => "restore failed",
        "clean_failed" => "untracked-file cleanup failed",
        "clean_incomplete" => "untracked-file cleanup did not converge",
        "restore_verify_failed" => "post-restore verification failed",
        "unknown_group" => "unknown checkpoint group",
        "partial_save" => "partial group save — see per-repo results",
        "partial_restore" => "partial group restore — see per-repo results",
        "unreachable_repos" => "no repository could be evaluated",
        "plugin_error" => "checkpoints plugin error",
        _ => return format!("checkpoints error ({code})"),
    };
    label.to_string()
}

/// `checkpointsErrorText` — one-line classified reason for a failed
/// plugin call: the unavailable label, or `label — detail`.
pub fn checkpoints_error_text(classified: &ClassifiedCheckpointsError) -> String {
    match classified {
        ClassifiedCheckpointsError::Unavailable { reason, .. } => {
            unavailable_label(*reason).to_string()
        }
        ClassifiedCheckpointsError::Plugin { code, detail, .. } => {
            let mut text = plugin_error_label(code);
            if !detail.is_empty() {
                text.push_str(" — ");
                text.push_str(detail);
            }
            text
        }
    }
}

/// `errorFieldStrings` — string list carried in a classified plugin
/// error's `fields` (`panes`, …).
pub fn error_field_strings(classified: &ClassifiedCheckpointsError, key: &str) -> Vec<String> {
    let ClassifiedCheckpointsError::Plugin {
        fields: Some(fields),
        ..
    } = classified
    else {
        return Vec::new();
    };
    fields
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// `errorFieldString` — single string field (`pre_restore_checkpoint_id`,
/// `pre_restore_ref`, …).
pub fn error_field_string(classified: &ClassifiedCheckpointsError, key: &str) -> Option<String> {
    let ClassifiedCheckpointsError::Plugin {
        fields: Some(fields),
        ..
    } = classified
    else {
        return None;
    };
    fields.get(key).and_then(Value::as_str).map(str::to_string)
}

/* ------------------------------ capability ---------------------------- */

/// `CheckpointsCapability` — the `capability` probe document.
/// `contract_ok` is always true for a parsed doc (foreign contracts
/// reject upstream); kept for parity with the TS shape.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointsCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub read_only: bool,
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

fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

fn num_i64(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_i64)
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// Contract guard shared by every document parser: a `contract`
/// field, when present, must carry the checkpoints prefix.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(CHECKPOINTS_CONTRACT_PREFIX),
    }
}

/// `checkpointsCapabilityFromDoc` — normalize a `capability`
/// document; `None` when the contract is foreign/missing.
pub fn checkpoints_capability_from_doc(doc: &Value) -> Option<CheckpointsCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(CHECKPOINTS_CONTRACT_PREFIX) {
        return None;
    }
    Some(CheckpointsCapability {
        contract_ok: true,
        contract: contract.to_string(),
        commands: s_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: s_vec(doc.get("mutation_commands")).into_iter().collect(),
        read_only: doc.get("read_only").and_then(Value::as_bool) == Some(true),
    })
}

/// `supports` — true when the host advertises a top-level `command`;
/// `None` cap = still probing, `Some(None)` = unsupported.
pub type CapabilityLookup<'a> = Option<Option<&'a CheckpointsCapability>>;

pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `supportsMutation` — `mutation_commands` membership only (no
/// local allowlist like controls/secrets — the contract's own
/// declaration is the gate).
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.mutation_commands.contains(command)),
    }
}

/* ------------------------------ documents ------------------------------ */

/// `CheckpointEntryKind` — `manual`/`auto`/`pre_restore`; absent on
/// pre-#74 entries = manual; unknown future kinds pass through
/// verbatim (kept as `String`, never relabelled).
pub type CheckpointEntryKind = String;

/// `CheckpointEntry` — one checkpoint state entry.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointEntry {
    pub id: String,
    pub repo_root: String,
    pub repo_key: String,
    pub ref_: String,
    pub commit: String,
    pub head_sha: String,
    pub branch: Option<String>,
    pub created_at: String,
    pub label: Option<String>,
    pub kind: CheckpointEntryKind,
    /// Shared `save`-group id (`grp-…`); absent → `None`.
    pub group_id: Option<String>,
    pub files_summary: Option<String>,
    pub files_summary_truncated: bool,
    pub submodules: Vec<String>,
}

/// `checkpointKindFromDoc`.
fn checkpoint_kind_from_doc(raw: Option<&Value>) -> CheckpointEntryKind {
    let Some(kind) = s(raw) else {
        return "manual".to_string();
    };
    if kind.is_empty() {
        return "manual".to_string();
    }
    kind
}

/// `checkpointEntryFromDoc` — `None` when a required field is missing.
pub fn checkpoint_entry_from_doc(raw: Option<&Value>) -> Option<CheckpointEntry> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    if id.is_empty() {
        return None;
    }
    let repo_root = s(raw.get("repo_root"))?;
    if repo_root.is_empty() {
        return None;
    }
    let ref_ = s(raw.get("ref"))?;
    let commit = s(raw.get("commit"))?;
    let head_sha = s(raw.get("head_sha"))?;
    Some(CheckpointEntry {
        id,
        repo_root,
        repo_key: s(raw.get("repo_key")).unwrap_or_default(),
        ref_,
        commit,
        head_sha,
        branch: s(raw.get("branch")),
        created_at: s(raw.get("created_at")).unwrap_or_default(),
        label: s(raw.get("label")),
        kind: checkpoint_kind_from_doc(raw.get("kind")),
        group_id: s(raw.get("group_id")),
        files_summary: s(raw.get("files_summary")),
        files_summary_truncated: raw.get("files_summary_truncated").and_then(Value::as_bool)
            == Some(true),
        submodules: s_vec(raw.get("submodules")),
    })
}

/// `AutoCaptureSkipped` — one skipped work-unit mark.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoCaptureSkipped {
    pub pane_id: String,
    pub reason: String,
}

/// `AutoCapturesReport` — the optional `auto_captures` drain block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AutoCapturesReport {
    /// Checkpoint ids produced by this drain, in capture order.
    pub captured: Vec<String>,
    pub skipped: Vec<AutoCaptureSkipped>,
    /// True when the herdr snapshot was unreachable; marks stay pending.
    pub session_unreachable: bool,
}

/// `autoCapturesFromDoc` — `None` when absent/malformed OR
/// present-but-empty (the TS normalizes the empty block away).
pub fn auto_captures_from_doc(doc: &Value) -> Option<AutoCapturesReport> {
    let raw = doc.get("auto_captures")?;
    if !is_record(raw) {
        return None;
    }
    let mut skipped = Vec::new();
    if let Some(items) = raw.get("skipped").and_then(Value::as_array) {
        for item in items {
            let (Some(pane_id), Some(reason)) = (
                s(item.get("pane_id")).filter(|p| !p.is_empty()),
                s(item.get("reason")).filter(|r| !r.is_empty()),
            ) else {
                continue;
            };
            skipped.push(AutoCaptureSkipped { pane_id, reason });
        }
    }
    let report = AutoCapturesReport {
        captured: s_vec(raw.get("captured")),
        skipped,
        session_unreachable: raw.get("session_unreachable").and_then(Value::as_bool) == Some(true),
    };
    if report.captured.is_empty() && report.skipped.is_empty() && !report.session_unreachable {
        return None;
    }
    Some(report)
}

/// `CheckpointsListResult` — `list` document, newest first,
/// plugin-paginated.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointsListResult {
    pub repo_root: Option<String>,
    /// Active `--group` filter echoed by the plugin.
    pub group: Option<String>,
    pub count: i64,
    pub total: i64,
    pub truncated: bool,
    pub checkpoints: Vec<CheckpointEntry>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

/// `checkpointsListFromDoc`.
pub fn checkpoints_list_from_doc(doc: &Value) -> Option<CheckpointsListResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("list") {
        return None;
    }
    let raw_entries = doc.get("checkpoints")?.as_array()?;
    let mut checkpoints = Vec::new();
    for raw in raw_entries {
        if let Some(entry) = checkpoint_entry_from_doc(Some(raw)) {
            checkpoints.push(entry);
        }
    }
    let len = checkpoints.len() as i64;
    Some(CheckpointsListResult {
        repo_root: s(doc.get("repo_root")),
        group: s(doc.get("group")),
        count: num(doc.get("count")).map(|n| n as i64).unwrap_or(len),
        total: num(doc.get("total")).map(|n| n as i64).unwrap_or(len),
        truncated: doc.get("truncated").and_then(Value::as_bool) == Some(true),
        checkpoints,
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `CheckpointRefStatus` — hidden-ref probe; `exists:false` stays honest.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointRefStatus {
    pub name: String,
    pub exists: bool,
    pub oid: Option<String>,
}

fn ref_status_from_doc(raw: Option<&Value>) -> Option<CheckpointRefStatus> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let name = s(raw.get("name"))?;
    Some(CheckpointRefStatus {
        name,
        exists: raw.get("exists").and_then(Value::as_bool) == Some(true),
        oid: s(raw.get("oid")),
    })
}

/// `CheckpointSummary` — bounded `git show --stat`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointSummary {
    pub output: String,
    pub truncated: bool,
    pub bytes: i64,
}

/// `CheckpointShowResult` — entry + ref probe + bounded stat.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointShowResult {
    pub checkpoint: CheckpointEntry,
    pub repo_root: Option<String>,
    pub ref_: Option<CheckpointRefStatus>,
    pub summary: Option<CheckpointSummary>,
    pub summary_error: Option<String>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

/// `checkpointShowFromDoc`.
pub fn checkpoint_show_from_doc(doc: &Value) -> Option<CheckpointShowResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("show") {
        return None;
    }
    let checkpoint = checkpoint_entry_from_doc(doc.get("checkpoint"))?;
    let summary = doc.get("summary").and_then(|raw| {
        if !is_record(raw) {
            return None;
        }
        let output = s(raw.get("output"))?;
        Some(CheckpointSummary {
            output: output.clone(),
            truncated: raw.get("truncated").and_then(Value::as_bool) == Some(true),
            bytes: num(raw.get("bytes"))
                .map(|n| n as i64)
                .unwrap_or(output.len() as i64),
        })
    });
    Some(CheckpointShowResult {
        checkpoint,
        repo_root: s(doc.get("repo_root")),
        ref_: ref_status_from_doc(doc.get("ref")),
        summary,
        summary_error: s(doc.get("summary_error")),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `CheckpointDiffSide` — `HEAD` or a checkpoint resolved to its ref.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointDiffSide {
    pub kind: String,
    pub id: Option<String>,
    pub rev: String,
    pub commit: Option<String>,
}

fn diff_side_from_doc(raw: Option<&Value>) -> Option<CheckpointDiffSide> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let kind = s(raw.get("kind"))?;
    let rev = s(raw.get("rev"))?;
    Some(CheckpointDiffSide {
        kind,
        id: s(raw.get("id")),
        rev,
        commit: s(raw.get("commit")),
    })
}

/// `CheckpointDiffResult` — bounded `git diff --no-color`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointDiffResult {
    pub repo_root: Option<String>,
    pub a: CheckpointDiffSide,
    pub b: CheckpointDiffSide,
    pub patch: String,
    pub truncated: bool,
    pub bytes: i64,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

/// `checkpointDiffFromDoc`.
pub fn checkpoint_diff_from_doc(doc: &Value) -> Option<CheckpointDiffResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("diff") {
        return None;
    }
    let a = diff_side_from_doc(doc.get("a"))?;
    let b = diff_side_from_doc(doc.get("b"))?;
    let patch = s(doc.get("patch"))?;
    Some(CheckpointDiffResult {
        repo_root: s(doc.get("repo_root")),
        a,
        b,
        bytes: num(doc.get("bytes"))
            .map(|n| n as i64)
            .unwrap_or(patch.len() as i64),
        truncated: doc.get("truncated").and_then(Value::as_bool) == Some(true),
        patch,
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `CheckpointCreateResult` — the new entry plus capture warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointCreateResult {
    pub pane_id: Option<String>,
    pub repo_root: Option<String>,
    pub checkpoint: CheckpointEntry,
    pub warnings: Vec<String>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

/// `checkpointCreateFromDoc` — requires `ok:true` + a full entry.
pub fn checkpoint_create_from_doc(doc: &Value) -> Option<CheckpointCreateResult> {
    if !contract_allowed(doc)
        || doc.get("command").and_then(Value::as_str) != Some("create")
        || doc.get("ok").and_then(Value::as_bool) != Some(true)
    {
        return None;
    }
    let checkpoint = checkpoint_entry_from_doc(doc.get("checkpoint"))?;
    Some(CheckpointCreateResult {
        pane_id: s(doc.get("pane_id")),
        repo_root: s(doc.get("repo_root")),
        checkpoint,
        warnings: s_vec(doc.get("warnings")),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `CheckpointDeleteResult` — idempotent; `ref_existed:false` +
/// `warnings` when the ref was already gone.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointDeleteResult {
    pub id: String,
    pub ref_: String,
    pub ref_existed: bool,
    pub warnings: Vec<String>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

/// `checkpointDeleteFromDoc`.
pub fn checkpoint_delete_from_doc(doc: &Value) -> Option<CheckpointDeleteResult> {
    if !contract_allowed(doc)
        || doc.get("command").and_then(Value::as_str) != Some("delete")
        || doc.get("ok").and_then(Value::as_bool) != Some(true)
    {
        return None;
    }
    let id = s(doc.get("id"))?;
    if id.is_empty() {
        return None;
    }
    Some(CheckpointDeleteResult {
        id,
        ref_: s(doc.get("ref")).unwrap_or_default(),
        ref_existed: doc.get("ref_existed").and_then(Value::as_bool) == Some(true),
        warnings: s_vec(doc.get("warnings")),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `CheckpointPlanResult` — read-only restore preview;
/// `untracked_to_delete` counts files `git clean -fd` would
/// PERMANENTLY delete.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointPlanResult {
    pub checkpoint: CheckpointEntry,
    pub repo_root: Option<String>,
    pub commit: Option<String>,
    pub ref_: Option<CheckpointRefStatus>,
    pub files_to_change: i64,
    pub untracked_to_delete: i64,
    pub already_matches: bool,
    pub warnings: Vec<String>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

/// `checkpointPlanFromDoc`.
pub fn checkpoint_plan_from_doc(doc: &Value) -> Option<CheckpointPlanResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("plan") {
        return None;
    }
    let checkpoint = checkpoint_entry_from_doc(doc.get("checkpoint"))?;
    let raw_plan = doc.get("plan")?;
    if !is_record(raw_plan) {
        return None;
    }
    let files_to_change = num(raw_plan.get("files_to_change"))? as i64;
    let untracked_to_delete = num(raw_plan.get("untracked_to_delete"))? as i64;
    Some(CheckpointPlanResult {
        checkpoint,
        repo_root: s(doc.get("repo_root")),
        commit: s(doc.get("commit")),
        ref_: ref_status_from_doc(doc.get("ref")),
        files_to_change,
        untracked_to_delete,
        already_matches: raw_plan.get("already_matches").and_then(Value::as_bool) == Some(true),
        warnings: s_vec(doc.get("warnings")),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `CheckpointRestoreIsolation` — `isolated`/`single_pane`/`no_panes`/
/// `forced`; unknown values stay `None` (the TS drops them).
pub type CheckpointRestoreIsolation = String;

const RESTORE_ISOLATIONS: &[&str] = &["isolated", "single_pane", "no_panes", "forced"];

fn isolation_from_doc(raw: Option<&Value>) -> Option<CheckpointRestoreIsolation> {
    let value = s(raw)?;
    RESTORE_ISOLATIONS
        .contains(&value.as_str())
        .then_some(value)
}

/// `CheckpointPreRestore` — the mandatory backup checkpoint.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointPreRestore {
    pub id: String,
    pub ref_: String,
    pub commit: String,
    pub label: Option<String>,
}

fn pre_restore_from_doc(raw: Option<&Value>) -> Option<CheckpointPreRestore> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    let ref_ = s(raw.get("ref"))?;
    let commit = s(raw.get("commit"))?;
    Some(CheckpointPreRestore {
        id,
        ref_,
        commit,
        label: s(raw.get("label")),
    })
}

/// `CheckpointRestoreResult` — `pre_restore` is the recovery path
/// for every later failure.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointRestoreResult {
    pub checkpoint: CheckpointEntry,
    pub repo_root: Option<String>,
    pub restored_commit: Option<String>,
    pub pre_restore: Option<CheckpointPreRestore>,
    pub isolation: Option<CheckpointRestoreIsolation>,
    pub sharing_panes: Vec<String>,
    pub clean_passes: Option<i64>,
    pub warnings: Vec<String>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

/// `checkpointRestoreFromDoc` — requires `ok:true`.
pub fn checkpoint_restore_from_doc(doc: &Value) -> Option<CheckpointRestoreResult> {
    if !contract_allowed(doc)
        || doc.get("command").and_then(Value::as_str) != Some("restore")
        || doc.get("ok").and_then(Value::as_bool) != Some(true)
    {
        return None;
    }
    let checkpoint = checkpoint_entry_from_doc(doc.get("checkpoint"))?;
    Some(CheckpointRestoreResult {
        checkpoint,
        repo_root: s(doc.get("repo_root")),
        restored_commit: s(doc.get("restored_commit")),
        pre_restore: pre_restore_from_doc(doc.get("pre_restore")),
        isolation: isolation_from_doc(doc.get("isolation")),
        sharing_panes: s_vec(doc.get("sharing_panes")),
        clean_passes: num_i64(doc.get("clean_passes")),
        warnings: s_vec(doc.get("warnings")),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/* -------------------- group + retention documents (rev 3) ------------- */

/// `CheckpointDocError` — contract error block the bridge attaches
/// on the partial-failure convention (stdout report + stderr error +
/// exit 1).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointDocError {
    pub kind: String,
    pub message: String,
}

/// `checkpointDocErrorFromDoc`.
pub fn checkpoint_doc_error_from_doc(doc: &Value) -> Option<CheckpointDocError> {
    let raw = doc.get("error")?;
    if !is_record(raw) {
        return None;
    }
    let kind = s(raw.get("kind"))?;
    if kind.is_empty() {
        return None;
    }
    let message = s(raw.get("message"))?;
    Some(CheckpointDocError { kind, message })
}

/// `CheckpointUnreachableRepo` — per-repo `{repo_root, kind, message}`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointUnreachableRepo {
    pub repo_root: String,
    pub kind: String,
    pub message: String,
}

fn unreachable_repo_from_doc(raw: &Value) -> Option<CheckpointUnreachableRepo> {
    if !is_record(raw) {
        return None;
    }
    let repo_root = s(raw.get("repo_root"))?;
    if repo_root.is_empty() {
        return None;
    }
    Some(CheckpointUnreachableRepo {
        repo_root,
        kind: s(raw.get("kind")).unwrap_or_default(),
        message: s(raw.get("message")).unwrap_or_default(),
    })
}

fn unreachable_repos_from_doc(raw: Option<&Value>) -> Vec<CheckpointUnreachableRepo> {
    raw.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(unreachable_repo_from_doc).collect())
        .unwrap_or_default()
}

/* ---- save ---- */

/// `CheckpointSaveRepoOk` — one repo captured under the group.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointSaveRepoOk {
    pub repo_root: String,
    pub checkpoint: CheckpointEntry,
}

/// `CheckpointSaveRepoFail` — one repo failed; error verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointSaveRepoFail {
    pub repo_root: String,
    pub kind: String,
    pub message: String,
}

/// `CheckpointSaveRepoResult` — per-repo outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum CheckpointSaveRepoResult {
    Ok(Box<CheckpointSaveRepoOk>),
    Fail(Box<CheckpointSaveRepoFail>),
}

impl CheckpointSaveRepoResult {
    pub fn ok(&self) -> bool {
        matches!(self, Self::Ok(_))
    }
}

/// `CheckpointSkippedPane` — live-discovery non-repo cwd skip.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointSkippedPane {
    pub pane_id: String,
    pub reason: String,
}

/// `CheckpointSaveResult` — `ok` only when EVERY repo captured;
/// partial outcomes keep the per-repo report + attached error.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointSaveResult {
    pub ok: bool,
    pub group: Option<String>,
    pub total: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub results: Vec<CheckpointSaveRepoResult>,
    pub skipped_panes: Vec<CheckpointSkippedPane>,
    pub error: Option<CheckpointDocError>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

fn save_repo_result_from_doc(raw: &Value) -> Option<CheckpointSaveRepoResult> {
    if !is_record(raw) {
        return None;
    }
    let repo_root = s(raw.get("repo_root"))?;
    if repo_root.is_empty() {
        return None;
    }
    if raw.get("ok").and_then(Value::as_bool) == Some(true) {
        let checkpoint = checkpoint_entry_from_doc(raw.get("checkpoint"))?;
        return Some(CheckpointSaveRepoResult::Ok(Box::new(CheckpointSaveRepoOk {
            repo_root,
            checkpoint,
        })));
    }
    let err = raw.get("error")?;
    if is_record(err) {
        let kind = s(err.get("kind"))?;
        if !kind.is_empty() {
            if let Some(message) = s(err.get("message")) {
                return Some(CheckpointSaveRepoResult::Fail(Box::new(CheckpointSaveRepoFail {
                    repo_root,
                    kind,
                    message,
                })));
            }
        }
    }
    None
}

fn skipped_panes_from_doc(raw: Option<&Value>) -> Vec<CheckpointSkippedPane> {
    raw.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|item| {
                    let pane_id = s(item.get("pane_id")).filter(|p| !p.is_empty())?;
                    let reason = s(item.get("reason")).filter(|r| !r.is_empty())?;
                    Some(CheckpointSkippedPane { pane_id, reason })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `checkpointSaveFromDoc`.
pub fn checkpoint_save_from_doc(doc: &Value) -> Option<CheckpointSaveResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("save") {
        return None;
    }
    let raw_results = doc.get("results")?.as_array()?;
    let mut results = Vec::new();
    for raw in raw_results {
        if let Some(parsed) = save_repo_result_from_doc(raw) {
            results.push(parsed);
        }
    }
    let len = results.len() as i64;
    let succeeded = results.iter().filter(|r| r.ok()).count() as i64;
    Some(CheckpointSaveResult {
        ok: doc.get("ok").and_then(Value::as_bool) == Some(true),
        group: s(doc.get("group")),
        total: num(doc.get("total")).map(|n| n as i64).unwrap_or(len),
        succeeded: num(doc.get("succeeded"))
            .map(|n| n as i64)
            .unwrap_or(succeeded),
        failed: num(doc.get("failed"))
            .map(|n| n as i64)
            .unwrap_or(len - succeeded),
        results,
        skipped_panes: skipped_panes_from_doc(doc.get("skipped_panes")),
        error: checkpoint_doc_error_from_doc(doc),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ---- restore-group ---- */

/// `CheckpointGroupRestoreOk` — one member restored.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointGroupRestoreOk {
    pub id: String,
    pub repo_root: String,
    pub checkpoint: Option<CheckpointEntry>,
    pub restored_commit: Option<String>,
    pub pre_restore: Option<CheckpointPreRestore>,
    pub isolation: Option<CheckpointRestoreIsolation>,
    pub sharing_panes: Vec<String>,
    pub clean_passes: Option<i64>,
    pub warnings: Vec<String>,
}

/// `CheckpointGroupRestoreFail` — one member failed; error fields
/// (`panes`, `pre_restore_*`, …) pass through verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointGroupRestoreFail {
    pub id: String,
    pub repo_root: String,
    pub kind: String,
    pub message: String,
    /// Extra error keys beyond `kind`/`message` — the TS
    /// `Record<string, unknown>` fields bag.
    pub fields: Value,
    pub pre_restore: Option<CheckpointPreRestore>,
}

/// `CheckpointGroupRestoreResult` — per-member outcome.
#[derive(Debug, Clone, PartialEq)]
pub enum CheckpointGroupRestoreResult {
    Ok(Box<CheckpointGroupRestoreOk>),
    Fail(Box<CheckpointGroupRestoreFail>),
}

impl CheckpointGroupRestoreResult {
    pub fn ok(&self) -> bool {
        matches!(self, Self::Ok(_))
    }
}

/// `CheckpointRestoreGroupResult` — `ok` only when EVERY member
/// restored; partial outcomes keep the per-repo report.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointRestoreGroupResult {
    pub ok: bool,
    pub group: Option<String>,
    pub total: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub results: Vec<CheckpointGroupRestoreResult>,
    pub error: Option<CheckpointDocError>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

fn group_restore_result_from_doc(raw: &Value) -> Option<CheckpointGroupRestoreResult> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    if id.is_empty() {
        return None;
    }
    let repo_root = s(raw.get("repo_root"))?;
    if repo_root.is_empty() {
        return None;
    }
    let pre_restore = pre_restore_from_doc(raw.get("pre_restore"));
    if raw.get("ok").and_then(Value::as_bool) == Some(true) {
        return Some(CheckpointGroupRestoreResult::Ok(Box::new(CheckpointGroupRestoreOk {
            id,
            repo_root,
            checkpoint: checkpoint_entry_from_doc(raw.get("checkpoint")),
            restored_commit: s(raw.get("restored_commit")),
            pre_restore,
            isolation: isolation_from_doc(raw.get("isolation")),
            sharing_panes: s_vec(raw.get("sharing_panes")),
            clean_passes: num_i64(raw.get("clean_passes")),
            warnings: s_vec(raw.get("warnings")),
        })));
    }
    let err = raw.get("error")?;
    if !is_record(err) {
        return None;
    }
    let kind = s(err.get("kind"))?;
    if kind.is_empty() {
        return None;
    }
    let message = s(err.get("message"))?;
    // Extra error keys pass through as fields.
    let mut fields = serde_json::Map::new();
    if let Some(obj) = err.as_object() {
        for (key, value) in obj {
            if key != "kind" && key != "message" {
                fields.insert(key.clone(), value.clone());
            }
        }
    }
    Some(CheckpointGroupRestoreResult::Fail(
        Box::new(CheckpointGroupRestoreFail {
            id,
            repo_root,
            kind,
            message,
            fields: Value::Object(fields),
            pre_restore,
        }),
    ))
}

/// `checkpointRestoreGroupFromDoc`.
pub fn checkpoint_restore_group_from_doc(doc: &Value) -> Option<CheckpointRestoreGroupResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("restore-group")
    {
        return None;
    }
    let raw_results = doc.get("results")?.as_array()?;
    let mut results = Vec::new();
    for raw in raw_results {
        if let Some(parsed) = group_restore_result_from_doc(raw) {
            results.push(parsed);
        }
    }
    let len = results.len() as i64;
    let succeeded = results.iter().filter(|r| r.ok()).count() as i64;
    Some(CheckpointRestoreGroupResult {
        ok: doc.get("ok").and_then(Value::as_bool) == Some(true),
        group: s(doc.get("group")),
        total: num(doc.get("total")).map(|n| n as i64).unwrap_or(len),
        succeeded: num(doc.get("succeeded"))
            .map(|n| n as i64)
            .unwrap_or(succeeded),
        failed: num(doc.get("failed"))
            .map(|n| n as i64)
            .unwrap_or(len - succeeded),
        results,
        error: checkpoint_doc_error_from_doc(doc),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ---- gc ---- */

/// `CheckpointGcError` — per-id gc failure.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointGcError {
    pub id: String,
    pub message: String,
}

/// `CheckpointGcRepoReport` — one repo's retention evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointGcRepoReport {
    pub repo_root: String,
    pub evaluated: i64,
    /// Ids actually evicted; `None` on dry-run (`would_delete` set).
    pub deleted: Option<Vec<String>>,
    pub would_delete: Option<Vec<String>>,
    /// Ids exempt as young pre_restore entries.
    pub protected_ids: Vec<String>,
    pub kept: i64,
    pub errors: Vec<CheckpointGcError>,
}

/// `CheckpointGcPolicy` — effective policy echoed by the plugin.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointGcPolicy {
    pub max_count: i64,
    pub max_age_days: i64,
    pub pre_restore_protect_days: i64,
}

/// `CheckpointGcTotals`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointGcTotals {
    pub evaluated: i64,
    pub deleted: Option<i64>,
    pub would_delete: Option<i64>,
    pub protected: i64,
    pub kept: i64,
    pub errors: i64,
}

/// `CheckpointGcResult` — `ok:false` only when NO repo could be
/// evaluated (`unreachable_repos`).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointGcResult {
    pub ok: bool,
    pub dry_run: bool,
    pub policy: Option<CheckpointGcPolicy>,
    pub repos: Vec<CheckpointGcRepoReport>,
    pub unreachable: Vec<CheckpointUnreachableRepo>,
    pub totals: CheckpointGcTotals,
    pub error: Option<CheckpointDocError>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

fn gc_repo_report_from_doc(raw: &Value) -> Option<CheckpointGcRepoReport> {
    if !is_record(raw) {
        return None;
    }
    let repo_root = s(raw.get("repo_root"))?;
    if repo_root.is_empty() {
        return None;
    }
    let mut errors = Vec::new();
    if let Some(items) = raw.get("errors").and_then(Value::as_array) {
        for item in items {
            let (Some(id), Some(message)) = (s(item.get("id")), s(item.get("message"))) else {
                continue;
            };
            errors.push(CheckpointGcError { id, message });
        }
    }
    Some(CheckpointGcRepoReport {
        repo_root,
        evaluated: num(raw.get("evaluated")).map(|n| n as i64).unwrap_or(0),
        deleted: raw.get("deleted").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        }),
        would_delete: raw.get("would_delete").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        }),
        protected_ids: s_vec(raw.get("protected")),
        kept: num(raw.get("kept")).map(|n| n as i64).unwrap_or(0),
        errors,
    })
}

/// `checkpointGcFromDoc`.
pub fn checkpoint_gc_from_doc(doc: &Value) -> Option<CheckpointGcResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("gc") {
        return None;
    }
    let raw_repos = doc.get("repos")?.as_array()?;
    let mut repos = Vec::new();
    for raw in raw_repos {
        if let Some(parsed) = gc_repo_report_from_doc(raw) {
            repos.push(parsed);
        }
    }
    let policy = doc.get("policy").and_then(|raw| {
        is_record(raw).then(|| CheckpointGcPolicy {
            max_count: num(raw.get("max_count")).map(|n| n as i64).unwrap_or(0),
            max_age_days: num(raw.get("max_age_days")).map(|n| n as i64).unwrap_or(0),
            pre_restore_protect_days: num(raw.get("pre_restore_protect_days"))
                .map(|n| n as i64)
                .unwrap_or(0),
        })
    });
    let totals = doc.get("totals").and_then(|raw| {
        is_record(raw).then(|| CheckpointGcTotals {
            evaluated: num(raw.get("evaluated")).map(|n| n as i64).unwrap_or(0),
            deleted: num(raw.get("deleted")).map(|n| n as i64),
            would_delete: num(raw.get("would_delete")).map(|n| n as i64),
            protected: num(raw.get("protected")).map(|n| n as i64).unwrap_or(0),
            kept: num(raw.get("kept")).map(|n| n as i64).unwrap_or(0),
            errors: num(raw.get("errors")).map(|n| n as i64).unwrap_or(0),
        })
    });
    Some(CheckpointGcResult {
        ok: doc.get("ok").and_then(Value::as_bool) == Some(true),
        dry_run: doc.get("dry_run").and_then(Value::as_bool) == Some(true),
        policy,
        repos,
        unreachable: unreachable_repos_from_doc(doc.get("unreachable")),
        totals: totals.unwrap_or_default(),
        error: checkpoint_doc_error_from_doc(doc),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ---- prune ---- */

/// `CheckpointPruneError` — per-ref prune failure.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointPruneError {
    pub ref_: String,
    pub message: String,
}

/// `CheckpointPruneRepoReport` — one repo's orphan-ref scan.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointPruneRepoReport {
    pub repo_root: String,
    pub scanned: i64,
    /// Hidden refs no state entry references.
    pub orphans: Vec<String>,
    /// Refs actually deleted; `None` on dry-run.
    pub deleted: Option<Vec<String>>,
    pub errors: Vec<CheckpointPruneError>,
}

/// `CheckpointPruneTotals`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointPruneTotals {
    pub scanned: i64,
    pub orphans: i64,
    pub deleted: Option<i64>,
    pub would_delete: Option<i64>,
    pub errors: i64,
}

/// `CheckpointPruneResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointPruneResult {
    pub ok: bool,
    pub dry_run: bool,
    pub repos: Vec<CheckpointPruneRepoReport>,
    pub unreachable: Vec<CheckpointUnreachableRepo>,
    pub totals: CheckpointPruneTotals,
    pub error: Option<CheckpointDocError>,
    pub auto_captures: Option<AutoCapturesReport>,
    pub generated_at: Option<String>,
}

fn prune_repo_report_from_doc(raw: &Value) -> Option<CheckpointPruneRepoReport> {
    if !is_record(raw) {
        return None;
    }
    let repo_root = s(raw.get("repo_root"))?;
    if repo_root.is_empty() {
        return None;
    }
    let mut errors = Vec::new();
    if let Some(items) = raw.get("errors").and_then(Value::as_array) {
        for item in items {
            let (Some(ref_), Some(message)) = (s(item.get("ref")), s(item.get("message"))) else {
                continue;
            };
            errors.push(CheckpointPruneError { ref_, message });
        }
    }
    Some(CheckpointPruneRepoReport {
        repo_root,
        scanned: num(raw.get("scanned")).map(|n| n as i64).unwrap_or(0),
        orphans: s_vec(raw.get("orphans")),
        deleted: raw.get("deleted").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        }),
        errors,
    })
}

/// `checkpointPruneFromDoc`.
pub fn checkpoint_prune_from_doc(doc: &Value) -> Option<CheckpointPruneResult> {
    if !contract_allowed(doc) || doc.get("command").and_then(Value::as_str) != Some("prune") {
        return None;
    }
    let raw_repos = doc.get("repos")?.as_array()?;
    let mut repos = Vec::new();
    for raw in raw_repos {
        if let Some(parsed) = prune_repo_report_from_doc(raw) {
            repos.push(parsed);
        }
    }
    let totals = doc.get("totals").and_then(|raw| {
        is_record(raw).then(|| CheckpointPruneTotals {
            scanned: num(raw.get("scanned")).map(|n| n as i64).unwrap_or(0),
            orphans: num(raw.get("orphans")).map(|n| n as i64).unwrap_or(0),
            deleted: num(raw.get("deleted")).map(|n| n as i64),
            would_delete: num(raw.get("would_delete")).map(|n| n as i64),
            errors: num(raw.get("errors")).map(|n| n as i64).unwrap_or(0),
        })
    });
    Some(CheckpointPruneResult {
        ok: doc.get("ok").and_then(Value::as_bool) == Some(true),
        dry_run: doc.get("dry_run").and_then(Value::as_bool) == Some(true),
        repos,
        unreachable: unreachable_repos_from_doc(doc.get("unreachable")),
        totals: totals.unwrap_or_default(),
        error: checkpoint_doc_error_from_doc(doc),
        auto_captures: auto_captures_from_doc(doc),
        generated_at: s(doc.get("generated_at")),
    })
}

/* ------------------------- argv builders (pure) ------------------------ */

fn trimmed_nonempty(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Public trim-or-none for view-layer arg building.
pub fn trimmed_nonempty_pub(raw: &str) -> Option<String> {
    trimmed_nonempty(raw)
}

fn positive_int_opt(value: Option<i64>) -> Option<i64> {
    value.filter(|v| *v > 0)
}

/// `checkpointsListArgs` — `list [--repo PATH] [--group G] [--limit N]`.
#[derive(Debug, Clone, Default)]
pub struct CheckpointsListOpts {
    pub repo: Option<String>,
    pub group: Option<String>,
    pub limit: Option<i64>,
}

pub fn checkpoints_list_args(opts: &CheckpointsListOpts) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(repo) = opts.repo.as_deref().and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    }
    if let Some(group) = opts.group.as_deref().and_then(trimmed_nonempty) {
        args.push("--group".to_string());
        args.push(group);
    }
    if let Some(limit) = positive_int_opt(opts.limit) {
        args.push("--limit".to_string());
        args.push(limit.to_string());
    }
    args
}

/// `checkpointShowArgs` — `show <id> [--max-bytes N]`.
pub fn checkpoint_show_args(id: &str, max_bytes: Option<i64>) -> Vec<String> {
    let mut args = vec![id.to_string()];
    if let Some(n) = max_bytes.filter(|v| *v > 0) {
        args.push("--max-bytes".to_string());
        args.push(n.to_string());
    }
    args
}

/// `checkpointDiffArgs` — `diff <a> <b> [--max-bytes N]`.
pub fn checkpoint_diff_args(a: &str, b: &str, max_bytes: Option<i64>) -> Vec<String> {
    let mut args = vec![a.to_string(), b.to_string()];
    if let Some(n) = max_bytes.filter(|v| *v > 0) {
        args.push("--max-bytes".to_string());
        args.push(n.to_string());
    }
    args
}

/// `checkpointCreateArgs` — `create (--repo PATH | <pane_id>)
/// [--label TEXT] [--auto]`; repo and pane are mutually exclusive
/// (repo wins if both are somehow supplied, like the TS).
#[derive(Debug, Clone, Default)]
pub struct CheckpointCreateTarget {
    pub repo: Option<String>,
    pub pane_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CheckpointCreateOpts {
    pub label: Option<String>,
    pub auto: bool,
}

pub fn checkpoint_create_args(
    target: &CheckpointCreateTarget,
    opts: &CheckpointCreateOpts,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(repo) = target.repo.as_deref().and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    } else if let Some(pane) = target.pane_id.as_deref().and_then(trimmed_nonempty) {
        args.push(pane);
    }
    if let Some(label) = opts.label.as_deref().and_then(trimmed_nonempty) {
        args.push("--label".to_string());
        args.push(label);
    }
    if opts.auto {
        args.push("--auto".to_string());
    }
    args
}

/// `checkpointDeleteArgs` — `delete <id>`.
pub fn checkpoint_delete_args(id: &str) -> Vec<String> {
    vec![id.to_string()]
}

/// `checkpointPlanArgs` — `plan <id> [--repo PATH]`.
pub fn checkpoint_plan_args(id: &str, repo: Option<&str>) -> Vec<String> {
    let mut args = vec![id.to_string()];
    if let Some(repo) = repo.and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    }
    args
}

/// `checkpointRestoreArgs` — `restore <id> [--repo PATH] [--force]`;
/// `--force` only ever follows an explicit user action.
pub fn checkpoint_restore_args(id: &str, repo: Option<&str>, force: bool) -> Vec<String> {
    let mut args = vec![id.to_string()];
    if let Some(repo) = repo.and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    }
    if force {
        args.push("--force".to_string());
    }
    args
}

/// `checkpointSaveArgs` — `save` repo-set resolution: repeated
/// `--repo PATH` flags win over `--pane ID`; neither means live
/// discovery. `--label` applies to every captured entry.
#[derive(Debug, Clone, Default)]
pub struct CheckpointSaveTarget {
    pub repos: Vec<String>,
    pub pane_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CheckpointSaveOpts {
    pub label: Option<String>,
}

pub fn checkpoint_save_args(
    target: &CheckpointSaveTarget,
    opts: &CheckpointSaveOpts,
) -> Vec<String> {
    let mut args = Vec::new();
    let repos: Vec<String> = target
        .repos
        .iter()
        .filter_map(|r| trimmed_nonempty(r))
        .collect();
    if !repos.is_empty() {
        for repo in repos {
            args.push("--repo".to_string());
            args.push(repo);
        }
    } else if let Some(pane) = target.pane_id.as_deref().and_then(trimmed_nonempty) {
        args.push("--pane".to_string());
        args.push(pane);
    }
    if let Some(label) = opts.label.as_deref().and_then(trimmed_nonempty) {
        args.push("--label".to_string());
        args.push(label);
    }
    args
}

/// `checkpointRestoreGroupArgs` — `restore-group <id> [--force]`;
/// `--repo` is rejected upstream.
pub fn checkpoint_restore_group_args(group_id: &str, force: bool) -> Vec<String> {
    let mut args = vec![group_id.to_string()];
    if force {
        args.push("--force".to_string());
    }
    args
}

/// `checkpointGcArgs` — `gc [--repo PATH] [--dry-run] [--max-count N]
/// [--max-age-days N] [--protect-days N]`; policy flags only when set.
#[derive(Debug, Clone, Default)]
pub struct CheckpointGcOpts {
    pub repo: Option<String>,
    pub dry_run: bool,
    pub max_count: Option<i64>,
    pub max_age_days: Option<i64>,
    pub protect_days: Option<i64>,
}

pub fn checkpoint_gc_args(opts: &CheckpointGcOpts) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(repo) = opts.repo.as_deref().and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    }
    if opts.dry_run {
        args.push("--dry-run".to_string());
    }
    if let Some(n) = positive_int_opt(opts.max_count) {
        args.push("--max-count".to_string());
        args.push(n.to_string());
    }
    if let Some(n) = positive_int_opt(opts.max_age_days) {
        args.push("--max-age-days".to_string());
        args.push(n.to_string());
    }
    if let Some(n) = positive_int_opt(opts.protect_days) {
        args.push("--protect-days".to_string());
        args.push(n.to_string());
    }
    args
}

/// `checkpointPruneArgs` — `prune [--repo PATH] [--dry-run]`.
#[derive(Debug, Clone, Default)]
pub struct CheckpointPruneOpts {
    pub repo: Option<String>,
    pub dry_run: bool,
}

pub fn checkpoint_prune_args(opts: &CheckpointPruneOpts) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(repo) = opts.repo.as_deref().and_then(trimmed_nonempty) {
        args.push("--repo".to_string());
        args.push(repo);
    }
    if opts.dry_run {
        args.push("--dry-run".to_string());
    }
    args
}

/* --------------------------- fetch helpers ----------------------------- */

/// `badOutput(command)` — the TS parse-miss error text; the view
/// layer classifies it as `plugin_bad_output`.
pub fn bad_output(command: &str) -> String {
    format!("checkpoints plugin returned an unrecognized {command} document")
}

/* ------------------------- presentation helpers ------------------------ */

/// `KIND_LABELS`/`kindLabel` — `manual`/`auto`/`pre-restore`; unknown
/// kinds render verbatim.
pub fn kind_label(kind: &str) -> String {
    match kind {
        "manual" => "manual".to_string(),
        "auto" => "auto".to_string(),
        "pre_restore" => "pre-restore".to_string(),
        other => other.to_string(),
    }
}

/// `repoLabel` — basename of the repo root (trailing slashes
/// stripped); falls back to the root itself.
pub fn repo_label(root: &str) -> String {
    let trimmed = root.trim_end_matches('/');
    trimmed
        .rsplit('/')
        .find(|p| !p.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| root.to_string())
}

/// `checkpointTitle` — label when non-empty, else the id.
pub fn checkpoint_title(entry: &CheckpointEntry) -> String {
    match entry.label.as_deref() {
        Some(label) if !label.is_empty() => label.to_string(),
        _ => entry.id.clone(),
    }
}

/// `formatTime` — ISO → `YYYY-MM-DD HH:MM` like the shared
/// `handoffs::format_time`; invalid/empty → the raw string / `—`.
pub fn format_time(iso: Option<&str>) -> String {
    crate::handoffs::format_time(iso)
}

/// `describeAutoCaptures` — the honest drain-outcome suffix appended
/// to mutation notices; empty string when the report is `None`.
pub fn describe_auto_captures(report: Option<&AutoCapturesReport>) -> String {
    let Some(report) = report else {
        return String::new();
    };
    let mut parts: Vec<String> = Vec::new();
    if !report.captured.is_empty() {
        parts.push(format!(
            "{} work-unit checkpoint{} auto-captured",
            report.captured.len(),
            if report.captured.len() == 1 { "" } else { "s" }
        ));
    }
    if !report.skipped.is_empty() {
        let skips = report
            .skipped
            .iter()
            .map(|s| format!("{}: {}", s.pane_id, s.reason))
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!("{} skipped ({skips})", report.skipped.len()));
    }
    if report.session_unreachable {
        parts.push("session unreachable — captures stay pending".to_string());
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" — auto-capture: {}", parts.join("; "))
    }
}

/* ------------------------------ store --------------------------------- */

/// `CheckpointsStore` — the module-level `capabilityCache` /
/// `capabilityInflight` pair: per-machine probe documents with the
/// 30 s ok / 10 s err TTLs and inflight dedup.
#[derive(Debug, Default)]
pub struct CheckpointsStore {
    /// `capabilityCache` — `(cap, fetched_at_ms)`; `None` cap = cached
    /// failure (the TS caches `null` on ANY probe failure).
    capabilities: HashMap<String, (Option<CheckpointsCapability>, u64)>,
    /// `capabilityInflight` — machines with a probe in flight.
    inflight: HashSet<String>,
}

impl CheckpointsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// A cached capability entry still inside its TTL — `Some(Some)`
    /// ok doc, `Some(None)` cached failure, `None` = probe/expired.
    pub fn cached_capability(
        &self,
        machine: &str,
        now_ms: u64,
    ) -> Option<Option<CheckpointsCapability>> {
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
        cap: Option<CheckpointsCapability>,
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

/* ------------------------- dialog view state -------------------------- */

/// `LIMIT_OPTIONS` — the list-limit select choices.
pub const LIMIT_OPTIONS: &[i64] = &[50, 100, 200, 500];

/// Which nested modal is open over the surface. The TS renders
/// `RestoreDialog`/`RestoreGroupDialog`/`MaintenanceDialog`/delete
/// confirm as separate `<Dialog>`s above the docked surface; the
/// GPUI port swaps the dialog body while the surface state below
/// stays mounted (same state-preservation the TS gets from the
/// parent staying mounted).
#[derive(Debug, Clone, PartialEq)]
pub enum CheckpointsOverlay {
    /// `RestoreDialog` for one entry.
    Restore { entry: CheckpointEntry },
    /// `RestoreGroupDialog` — `members` are the visible list entries
    /// sharing the group id (the plugin restores ALL state entries
    /// under the id, so this may be a subset).
    RestoreGroup {
        group_id: String,
        members: Vec<CheckpointEntry>,
    },
    /// `MaintenanceDialog` (gc + prune sections).
    Maintenance,
    /// Delete confirm for one entry.
    Delete { entry: CheckpointEntry },
}

/// `GROUP_FORCE_KINDS` — failure kinds that make `--force` an honest
/// retry option.
pub fn group_force_kind(kind: &str) -> bool {
    matches!(kind, "shared_worktree" | "session_unreachable")
}

/// `CreateForm` mode — `pane` targets the focused pane's repo;
/// `repo` takes an explicit path. Without a focused pane the form
/// effectively runs in `repo` mode (the TS `effectiveMode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CheckpointCreateMode {
    #[default]
    Pane,
    Repo,
}

/// `CreateForm` state — reset fields on submit success like the TS
/// `setLabel("")` (mode/repoPath/auto persist).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointsCreateForm {
    pub mode: CheckpointCreateMode,
    pub repo_path: String,
    pub label: String,
    pub auto: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

/// `SaveGroupForm` mode — live discovery (default), the focused
/// pane's repo, or an explicit repo list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CheckpointSaveMode {
    #[default]
    Discover,
    Pane,
    Repos,
}

/// `SaveGroupForm` state — `result` keeps the last save report
/// visible until the next submit (the TS never clears it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointsSaveForm {
    pub mode: CheckpointSaveMode,
    pub repos_text: String,
    pub label: String,
    pub busy: bool,
    pub error: Option<String>,
    pub result: Option<CheckpointSaveResult>,
}

/// `CheckpointDetail` load state — keyed by `entry_id`; the view
/// clears + refetches when the selection changes (the TS
/// `useEffect([machine, entry.id])`).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointsDetailState {
    pub entry_id: String,
    pub show: Option<CheckpointShowResult>,
    pub loading: bool,
    pub error: Option<String>,
}

/// `RestoreDialog` state — fresh on every open (the TS mounts a new
/// component per `restoreOpen`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointsRestoreState {
    pub repo_override: String,
    pub plan: Option<CheckpointPlanResult>,
    pub plan_loading: bool,
    pub plan_error: Option<String>,
    pub busy: bool,
    pub result: Option<CheckpointRestoreResult>,
    pub failure: Option<ClassifiedCheckpointsError>,
}

impl CheckpointsRestoreState {
    /// `repoArg` — trimmed override or `None`.
    pub fn repo_arg(&self) -> Option<String> {
        trimmed_nonempty(&self.repo_override)
    }

    /// `canForce` — the failure kind offers a labelled `--force`
    /// retry (`shared_worktree`/`session_unreachable` only).
    pub fn can_force(&self) -> bool {
        matches!(
            &self.failure,
            Some(ClassifiedCheckpointsError::Plugin { code, .. })
                if group_force_kind(code)
        )
    }

    /// `sharingPanes` — `error.fields.panes` verbatim.
    pub fn sharing_panes(&self) -> Vec<String> {
        self.failure
            .as_ref()
            .map(|f| error_field_strings(f, "panes"))
            .unwrap_or_default()
    }

    /// `preRestoreId` — `error.fields.pre_restore_checkpoint_id`.
    pub fn pre_restore_id(&self) -> Option<String> {
        self.failure
            .as_ref()
            .and_then(|f| error_field_string(f, "pre_restore_checkpoint_id"))
    }
}

/// `RestoreGroupDialog` state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckpointsRestoreGroupState {
    pub busy: bool,
    pub result: Option<CheckpointRestoreGroupResult>,
    pub failure: Option<ClassifiedCheckpointsError>,
}

impl CheckpointsRestoreGroupState {
    /// `canForce` — any FAILED member hit a force-eligible kind.
    pub fn can_force(&self) -> bool {
        self.result
            .as_ref()
            .map(|r| {
                r.results.iter().any(|item| match item {
                    CheckpointGroupRestoreResult::Fail(f) => group_force_kind(&f.kind),
                    _ => false,
                })
            })
            .unwrap_or(false)
    }
}

/// `DiffPane` state — `side_a`/`side_b` are `"HEAD"` or a checkpoint
/// id; the view resets them when the selected entry changes (the TS
/// `useEffect([defaultA])`).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointsDiffState {
    pub side_a: String,
    pub side_b: String,
    pub result: Option<CheckpointDiffResult>,
    pub loading: bool,
    pub error: Option<String>,
}

impl Default for CheckpointsDiffState {
    fn default() -> Self {
        Self {
            side_a: "HEAD".to_string(),
            side_b: "HEAD".to_string(),
            result: None,
            loading: false,
            error: None,
        }
    }
}

impl CheckpointsDiffState {
    /// The TS `useEffect([defaultA])` reset — `sideA = defaultA ??
    /// "HEAD"`, `sideB = "HEAD"`, result/error cleared.
    pub fn reset_for(&mut self, default_a: Option<&str>) {
        self.side_a = default_a.unwrap_or("HEAD").to_string();
        self.side_b = "HEAD".to_string();
        self.result = None;
        self.error = None;
        self.loading = false;
    }
}

/// `busy` slot shared by the gc/prune sections — `"preview"` |
/// `"run"` | null.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointsMaintBusy {
    Preview,
    Run,
}

/// Which maintenance section a run targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointsMaintSection {
    Gc,
    Prune,
}

/// `policyInt` — trimmed empty → unset; positive integer → value;
/// anything else → invalid (`None` inside `Parsed`, surfaced as
/// `params_valid == false`).
/// `policyInt` failure — a non-empty policy field that is not a
/// positive integer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPolicyInt;

fn policy_int(raw: &str) -> Result<Option<i64>, InvalidPolicyInt> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<i64>() {
        Ok(v) if v > 0 => Ok(Some(v)),
        _ => Err(InvalidPolicyInt),
    }
}

/// Parsed gc parameters — `None` fields are plugin defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointsGcParsed {
    pub repo: Option<String>,
    pub max_count: Option<i64>,
    pub max_age_days: Option<i64>,
    pub protect_days: Option<i64>,
}

/// `GcSection` state — the execute button stays disabled until a
/// dry-run preview of the SAME parameters lands (`paramsKey`
/// equality, not assumption).
#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub struct CheckpointsGcState {
    pub repo: String,
    pub max_count: String,
    pub max_age_days: String,
    pub protect_days: String,
    pub busy: Option<CheckpointsMaintBusy>,
    pub error: Option<String>,
    pub preview: Option<CheckpointGcResult>,
    pub preview_params: Option<String>,
    pub executed: Option<CheckpointGcResult>,
}


impl CheckpointsGcState {
    /// `parsed` — `Err(InvalidPolicyInt)` when any non-empty policy
    /// field is not a positive integer (`paramsValid === false`).
    pub fn parsed(&self) -> Result<CheckpointsGcParsed, InvalidPolicyInt> {
        Ok(CheckpointsGcParsed {
            repo: trimmed_nonempty(&self.repo),
            max_count: policy_int(&self.max_count)?,
            max_age_days: policy_int(&self.max_age_days)?,
            protect_days: policy_int(&self.protect_days)?,
        })
    }

    /// `paramsKey` — canonical equality key for the parsed params
    /// (the TS `JSON.stringify(parsed)`; only ever compared, never
    /// displayed).
    pub fn params_key(&self) -> Option<String> {
        let parsed = self.parsed().ok()?;
        Some(format!(
            "{:?}|{:?}|{:?}|{:?}",
            parsed.repo, parsed.max_count, parsed.max_age_days, parsed.protect_days
        ))
    }

    /// `canRun` — a preview exists AND was taken with these params.
    pub fn can_run(&self) -> bool {
        match (self.preview.is_some(), self.params_key()) {
            (true, Some(key)) => self.preview_params.as_deref() == Some(key.as_str()),
            _ => false,
        }
    }

    /// `run(dryRun)` bookkeeping — preview stores params, execute
    /// consumes the preview (the TS `setPreview(null)`).
    pub fn record_result(&mut self, dry_run: bool, result: CheckpointGcResult) {
        if dry_run {
            self.preview_params = self.params_key();
            self.preview = Some(result);
        } else {
            self.executed = Some(result);
            self.preview = None;
            self.preview_params = None;
        }
    }
}

/// `PruneSection` state — same mandatory dry-run gate as gc.
#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub struct CheckpointsPruneState {
    pub repo: String,
    pub busy: Option<CheckpointsMaintBusy>,
    pub error: Option<String>,
    pub preview: Option<CheckpointPruneResult>,
    pub preview_params: Option<String>,
    pub executed: Option<CheckpointPruneResult>,
}


impl CheckpointsPruneState {
    /// `repoArg`/`paramsKey` — `{repo: trimmed-or-null}`.
    pub fn params_key(&self) -> String {
        format!("{:?}", trimmed_nonempty(&self.repo))
    }

    /// `canRun`.
    pub fn can_run(&self) -> bool {
        self.preview.is_some() && self.preview_params.as_deref() == Some(self.params_key().as_str())
    }

    /// `run(dryRun)` bookkeeping.
    pub fn record_result(&mut self, dry_run: bool, result: CheckpointPruneResult) {
        if dry_run {
            self.preview_params = Some(self.params_key());
            self.preview = Some(result);
        } else {
            self.executed = Some(result);
            self.preview = None;
            self.preview_params = None;
        }
    }
}

/// `CheckpointsField` — the visible text inputs in render order,
/// used by `dialog_field_count`/`dialog_field_text` plumbing. Selects
/// and switches are pointer-only like the other plugin dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointsField {
    /// List filter "repo path" draft.
    RepoDraft,
    /// List filter "group id" draft.
    GroupDraft,
    /// Create form repo path (only in repo mode).
    CreateRepoPath,
    /// Create form label.
    CreateLabel,
    /// Save form repo list textarea (only in repos mode).
    SaveReposText,
    /// Save form label.
    SaveLabel,
    /// Restore dialog worktree override.
    RestoreRepoOverride,
    /// Gc repo scope.
    GcRepo,
    /// Gc max count.
    GcMaxCount,
    /// Gc max age days.
    GcMaxAgeDays,
    /// Gc pre-restore protect days.
    GcProtectDays,
    /// Prune repo scope.
    PruneRepo,
}

/// `CheckpointsDialog` — the modal view state mirroring every
/// `useState` slot of `CheckpointsSurface` plus its nested dialogs.
/// Capability is NOT stored here: the view resolves it through
/// `CheckpointsStore`'s probe cache (the TS module-level
/// `capabilityCache`).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckpointsDialog {
    pub machine: String,
    /* ---- list + filters ---- */
    pub repo_draft: String,
    pub repo_filter: String,
    pub group_draft: String,
    pub group_filter: String,
    /// `limit` — one of `LIMIT_OPTIONS`, default 100.
    pub limit: i64,
    pub list: Option<CheckpointsListResult>,
    pub list_loading: bool,
    pub list_error: Option<String>,
    /// Params key of the last issued `list` call — the TS `loadList`
    /// dep tuple `(repoFilter, groupFilter, limit, refreshKey)`; a
    /// mismatch re-issues. `None` = never fetched / refresh pending.
    pub list_issued_key: Option<String>,
    /// `defaultA` the diff pane was last reset for — the TS
    /// `useEffect([defaultA])` dep.
    pub diff_default: Option<String>,
    pub selected_id: Option<String>,
    /* ---- surface-level delete feedback ---- */
    pub delete_busy: bool,
    pub delete_error: Option<String>,
    pub delete_notice: Option<String>,
    /* ---- forms ---- */
    pub create: CheckpointsCreateForm,
    pub save: CheckpointsSaveForm,
    pub detail: Option<CheckpointsDetailState>,
    pub diff: CheckpointsDiffState,
    pub gc: CheckpointsGcState,
    pub prune: CheckpointsPruneState,
    /* ---- nested overlay ---- */
    pub overlay: Option<CheckpointsOverlay>,
    pub restore: CheckpointsRestoreState,
    pub restore_group: CheckpointsRestoreGroupState,
}

impl CheckpointsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            repo_draft: String::new(),
            repo_filter: String::new(),
            group_draft: String::new(),
            group_filter: String::new(),
            limit: 100,
            list: None,
            list_loading: false,
            list_error: None,
            list_issued_key: None,
            diff_default: None,
            selected_id: None,
            delete_busy: false,
            delete_error: None,
            delete_notice: None,
            create: CheckpointsCreateForm {
                mode: CheckpointCreateMode::Pane,
                ..CheckpointsCreateForm::default()
            },
            save: CheckpointsSaveForm {
                mode: CheckpointSaveMode::Discover,
                ..CheckpointsSaveForm::default()
            },
            detail: None,
            diff: CheckpointsDiffState::default(),
            gc: CheckpointsGcState::default(),
            prune: CheckpointsPruneState::default(),
            overlay: None,
            restore: CheckpointsRestoreState::default(),
            restore_group: CheckpointsRestoreGroupState::default(),
        }
    }

    /* ---------- derived selection helpers ---------- */

    /// `selectedEntry` — the list entry matching `selected_id`.
    pub fn selected_entry<'a>(&self, list: Option<&'a CheckpointsListResult>) -> Option<&'a CheckpointEntry> {
        let id = self.selected_id.as_deref()?;
        list?.checkpoints.iter().find(|e| e.id == id)
    }

    /// `onSelect` toggle — clicking the selected row clears it.
    pub fn toggle_selected(&mut self, id: &str) {
        self.selected_id = if self.selected_id.as_deref() == Some(id) {
            None
        } else {
            Some(id.to_string())
        };
    }

    /// `members` for a restore-group — every visible list entry
    /// sharing the group id (falls back to the clicked entry like
    /// the TS `?? [entry]`).
    pub fn group_members(
        &self,
        group_id: &str,
        fallback: &CheckpointEntry,
        list: Option<&CheckpointsListResult>,
    ) -> Vec<CheckpointEntry> {
        let members: Vec<CheckpointEntry> = list
            .map(|l| {
                l.checkpoints
                    .iter()
                    .filter(|e| e.group_id.as_deref() == Some(group_id))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if members.is_empty() {
            vec![fallback.clone()]
        } else {
            members
        }
    }

    /// Unique member repo roots for the restore-group dialog, in
    /// first-seen order (the TS `[...new Set(...)]`).
    pub fn group_member_repos(members: &[CheckpointEntry]) -> Vec<String> {
        let mut seen = Vec::new();
        for m in members {
            if !seen.contains(&m.repo_root) {
                seen.push(m.repo_root.clone());
            }
        }
        seen
    }

    /* ---------- create form ---------- */

    /// `effectiveMode` — `pane` only when a focused pane exists.
    pub fn create_effective_mode(&self, pane_present: bool) -> CheckpointCreateMode {
        if pane_present && self.create.mode == CheckpointCreateMode::Pane {
            CheckpointCreateMode::Pane
        } else {
            CheckpointCreateMode::Repo
        }
    }

    /// `targetValid`.
    pub fn create_target_valid(&self, pane_present: bool) -> bool {
        match self.create_effective_mode(pane_present) {
            CheckpointCreateMode::Pane => pane_present,
            CheckpointCreateMode::Repo => !self.create.repo_path.trim().is_empty(),
        }
    }

    /* ---------- save form ---------- */

    /// `effectiveMode` — `pane` degrades to `discover` without a
    /// focused pane.
    pub fn save_effective_mode(&self, pane_present: bool) -> CheckpointSaveMode {
        if self.save.mode == CheckpointSaveMode::Pane && !pane_present {
            CheckpointSaveMode::Discover
        } else {
            self.save.mode
        }
    }

    /// `repos` — non-empty trimmed lines of the textarea.
    pub fn save_repos(&self) -> Vec<String> {
        self.save
            .repos_text
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// `targetValid` — repos mode needs at least one path.
    pub fn save_target_valid(&self, pane_present: bool) -> bool {
        self.save_effective_mode(pane_present) != CheckpointSaveMode::Repos
            || !self.save_repos().is_empty()
    }

    /* ---------- list filters ---------- */

    /// Apply the drafts — the TS refresh button / Enter handler sets
    /// `repoFilter`/`groupFilter` from the drafts and bumps
    /// `refreshKey`.
    pub fn apply_filters(&mut self) {
        self.repo_filter = self.repo_draft.trim().to_string();
        self.group_filter = self.group_draft.trim().to_string();
    }

    /// `fetchCheckpointsList` options from the applied filters.
    pub fn list_opts(&self) -> CheckpointsListOpts {
        CheckpointsListOpts {
            repo: trimmed_nonempty(&self.repo_filter),
            group: trimmed_nonempty(&self.group_filter),
            limit: Some(self.limit),
        }
    }

    /// The `loadList` dep-tuple key — `(repoFilter, groupFilter,
    /// limit)`; `refreshKey` bumps surface as `list_issued_key =
    /// None` via [`Self::refresh_all`].
    pub fn list_params_key(&self) -> String {
        format!(
            "{:?}|{:?}|{}",
            self.repo_filter, self.group_filter, self.limit
        )
    }

    /// `refreshAll` — force a list refetch and clear the selection
    /// (the TS `setRefreshKey(k+1)` + `setSelectedId(null)`; the
    /// detail/diff reset follows the selection going `None`).
    pub fn refresh_all(&mut self) {
        self.selected_id = None;
        self.detail = None;
        self.list_issued_key = None;
        self.diff_default = None;
        self.diff.reset_for(None);
    }

    /* ---------- overlay ---------- */

    /// Open a nested overlay — resets its sub-state like a fresh TS
    /// mount (restore state cleared; gc/prune live under
    /// `Maintenance` and reset there).
    pub fn open_overlay(&mut self, overlay: CheckpointsOverlay) {
        match &overlay {
            CheckpointsOverlay::Restore { .. } => {
                self.restore = CheckpointsRestoreState::default();
            }
            CheckpointsOverlay::RestoreGroup { .. } => {
                self.restore_group = CheckpointsRestoreGroupState::default();
            }
            CheckpointsOverlay::Maintenance => {
                self.gc = CheckpointsGcState::default();
                self.prune = CheckpointsPruneState::default();
            }
            CheckpointsOverlay::Delete { .. } => {}
        }
        self.overlay = Some(overlay);
    }

    /// `onClose`/`onOpenChange(false)` — clears the overlay AND its
    /// sub-state (the TS unmounts the nested component).
    pub fn close_overlay(&mut self) {
        match self.overlay.take() {
            Some(CheckpointsOverlay::Restore { .. }) => {
                self.restore = CheckpointsRestoreState::default();
            }
            Some(CheckpointsOverlay::RestoreGroup { .. }) => {
                self.restore_group = CheckpointsRestoreGroupState::default();
            }
            Some(CheckpointsOverlay::Maintenance) => {
                self.gc = CheckpointsGcState::default();
                self.prune = CheckpointsPruneState::default();
            }
            _ => {}
        }
    }

    /// `close()` inside RestoreDialog — closes AND reports the
    /// restored flag so the view can `refreshAll` (the TS
    /// `onRestored` only fires when a result exists).
    pub fn close_restore(&mut self) -> bool {
        let had_result = self.restore.result.is_some();
        self.close_overlay();
        had_result
    }

    /// Same for the group dialog.
    pub fn close_restore_group(&mut self) -> bool {
        let had_result = self.restore_group.result.is_some();
        self.close_overlay();
        had_result
    }

    /* ---------- busy / close guards ---------- */

    /// Any in-flight mutation — the view's `close_blocked` refuses
    /// to dismiss the dialog mid-write (the TS dialogs have no
    /// explicit guard but unmounting mid-flight loses the result).
    pub fn busy(&self) -> bool {
        self.create.busy
            || self.save.busy
            || self.delete_busy
            || self.restore.busy
            || self.restore_group.busy
            || self.gc.busy.is_some()
            || self.prune.busy.is_some()
    }

    /* ---------- field plumbing ---------- */

    /// The visible text inputs in render order. `cap` gates the
    /// maintenance fields (`canGc`/`canPrune` are
    /// `supportsMutation` results resolved by the view); `pane_present`
    /// selects the effective create/save modes. When an overlay is
    /// open only ITS fields render — the surface body is swapped out
    /// like the TS modal covering the panel.
    pub fn field_specs(
        &self,
        cap: Option<&CheckpointsCapability>,
        pane_present: bool,
    ) -> Vec<CheckpointsField> {
        let mut fields = Vec::new();
        match &self.overlay {
            Some(CheckpointsOverlay::Restore { .. }) => {
                fields.push(CheckpointsField::RestoreRepoOverride);
            }
            Some(CheckpointsOverlay::Maintenance) => {
                if let Some(cap) = cap {
                    if supports_mutation(Some(Some(cap)), "gc") == Some(true) {
                        fields.push(CheckpointsField::GcRepo);
                        fields.push(CheckpointsField::GcMaxCount);
                        fields.push(CheckpointsField::GcMaxAgeDays);
                        fields.push(CheckpointsField::GcProtectDays);
                    }
                    if supports_mutation(Some(Some(cap)), "prune") == Some(true) {
                        fields.push(CheckpointsField::PruneRepo);
                    }
                }
            }
            Some(CheckpointsOverlay::RestoreGroup { .. })
            | Some(CheckpointsOverlay::Delete { .. }) => {}
            None => {
                fields.push(CheckpointsField::RepoDraft);
                fields.push(CheckpointsField::GroupDraft);
                if self.create_effective_mode(pane_present)
                    == CheckpointCreateMode::Repo
                {
                    fields.push(CheckpointsField::CreateRepoPath);
                }
                fields.push(CheckpointsField::CreateLabel);
                if self.save_effective_mode(pane_present) == CheckpointSaveMode::Repos {
                    fields.push(CheckpointsField::SaveReposText);
                }
                fields.push(CheckpointsField::SaveLabel);
            }
        }
        fields
    }

    /// `field_specs` field → its current text.
    pub fn field_text(&self, field: CheckpointsField) -> &str {
        match field {
            CheckpointsField::RepoDraft => &self.repo_draft,
            CheckpointsField::GroupDraft => &self.group_draft,
            CheckpointsField::CreateRepoPath => &self.create.repo_path,
            CheckpointsField::CreateLabel => &self.create.label,
            CheckpointsField::SaveReposText => &self.save.repos_text,
            CheckpointsField::SaveLabel => &self.save.label,
            CheckpointsField::RestoreRepoOverride => &self.restore.repo_override,
            CheckpointsField::GcRepo => &self.gc.repo,
            CheckpointsField::GcMaxCount => &self.gc.max_count,
            CheckpointsField::GcMaxAgeDays => &self.gc.max_age_days,
            CheckpointsField::GcProtectDays => &self.gc.protect_days,
            CheckpointsField::PruneRepo => &self.prune.repo,
        }
    }

    /// `field_specs` field → mutable slot for edits.
    pub fn field_slot(&mut self, field: CheckpointsField) -> &mut String {
        match field {
            CheckpointsField::RepoDraft => &mut self.repo_draft,
            CheckpointsField::GroupDraft => &mut self.group_draft,
            CheckpointsField::CreateRepoPath => &mut self.create.repo_path,
            CheckpointsField::CreateLabel => &mut self.create.label,
            CheckpointsField::SaveReposText => &mut self.save.repos_text,
            CheckpointsField::SaveLabel => &mut self.save.label,
            CheckpointsField::RestoreRepoOverride => &mut self.restore.repo_override,
            CheckpointsField::GcRepo => &mut self.gc.repo,
            CheckpointsField::GcMaxCount => &mut self.gc.max_count,
            CheckpointsField::GcMaxAgeDays => &mut self.gc.max_age_days,
            CheckpointsField::GcProtectDays => &mut self.gc.protect_days,
            CheckpointsField::PruneRepo => &mut self.prune.repo,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry_json() -> Value {
        json!({
            "id": "cp-1",
            "repo_root": "/repo",
            "repo_key": "abc",
            "ref": "refs/hoxay/checkpoints/cp-1",
            "commit": "deadbeef",
            "head_sha": "cafebabe",
            "branch": "main",
            "created_at": "2026-01-01T00:00:00Z",
            "label": "wip",
            "kind": "manual",
            "files_summary": "M src/a.rs",
            "files_summary_truncated": false,
            "submodules": []
        })
    }

    #[test]
    fn list_projects_entries_and_group_filter() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "list",
            "repo_root": "/repo",
            "group": "grp-1",
            "count": 1,
            "total": 1,
            "truncated": false,
            "checkpoints": [entry_json()],
            "generated_at": "2026-01-01T00:00:01Z"
        });
        let list = checkpoints_list_from_doc(&doc).expect("list parses");
        assert_eq!(list.checkpoints.len(), 1);
        assert_eq!(list.checkpoints[0].id, "cp-1");
        assert_eq!(list.group.as_deref(), Some("grp-1"));
        assert_eq!(list.checkpoints[0].kind, "manual");
        assert_eq!(list.checkpoints[0].group_id, None);
    }

    #[test]
    fn entry_kind_passthrough_and_unknown_verbatim() {
        let mut e = entry_json();
        e["kind"] = json!("auto");
        e["group_id"] = json!("grp-9");
        let entry = checkpoint_entry_from_doc(Some(&e)).unwrap();
        assert_eq!(entry.kind, "auto");
        assert_eq!(entry.group_id.as_deref(), Some("grp-9"));

        e["kind"] = json!("future_kind");
        let entry = checkpoint_entry_from_doc(Some(&e)).unwrap();
        assert_eq!(entry.kind, "future_kind");

        // Absent kind → manual (pre-#74 entries).
        let mut e2 = entry_json();
        e2.as_object_mut().unwrap().remove("kind");
        assert_eq!(checkpoint_entry_from_doc(Some(&e2)).unwrap().kind, "manual");
    }

    #[test]
    fn auto_captures_parses_and_normalizes_empty() {
        let doc = json!({
            "command": "create",
            "auto_captures": {
                "captured": ["cp-a", "cp-b"],
                "skipped": [{"pane_id": "w1:p1", "reason": "no_pane_cwd"}],
                "session_unreachable": true
            }
        });
        let report = auto_captures_from_doc(&doc).expect("report");
        assert_eq!(report.captured, vec!["cp-a", "cp-b"]);
        assert_eq!(report.skipped[0].pane_id, "w1:p1");
        assert!(report.session_unreachable);

        let empty = json!({"command": "create", "auto_captures": {"captured": [], "skipped": [], "session_unreachable": false}});
        assert!(auto_captures_from_doc(&empty).is_none());
        assert!(auto_captures_from_doc(&json!({"command": "create"})).is_none());
    }

    #[test]
    fn parsers_reject_foreign_wrong_command_malformed() {
        assert!(checkpoints_list_from_doc(&json!({
            "contract": "other/v1", "command": "list", "checkpoints": []
        }))
        .is_none());
        assert!(checkpoints_list_from_doc(&json!({
            "command": "show", "checkpoints": []
        }))
        .is_none());
        assert!(checkpoints_list_from_doc(&json!({"command": "list"})).is_none());
        assert!(checkpoint_show_from_doc(&json!({
            "command": "show", "checkpoint": {"id": "x"}
        }))
        .is_none());
        assert!(checkpoint_diff_from_doc(&json!({
            "command": "diff", "a": {"kind": "head", "rev": "HEAD"},
            "b": {"kind": "checkpoint", "rev": "refs/x"}, "patch": "p"
        }))
        .is_some());
        // diff side without rev is malformed.
        assert!(checkpoint_diff_from_doc(&json!({
            "command": "diff", "a": {"kind": "head"},
            "b": {"kind": "checkpoint", "rev": "refs/x"}, "patch": "p"
        }))
        .is_none());
    }

    #[test]
    fn show_keeps_ref_missing_honest() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "show",
            "checkpoint": entry_json(),
            "ref": {"name": "refs/hoxay/checkpoints/cp-1", "exists": false, "oid": null},
            "summary": null,
            "summary_error": "ref missing"
        });
        let show = checkpoint_show_from_doc(&doc).unwrap();
        assert!(!show.ref_.as_ref().unwrap().exists);
        assert_eq!(show.checkpoint.id, "cp-1");
        assert!(show.summary.is_none());
        assert_eq!(show.summary_error.as_deref(), Some("ref missing"));
    }

    #[test]
    fn create_requires_ok_and_full_entry() {
        let base = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "create",
            "ok": true,
            "checkpoint": entry_json(),
            "warnings": ["w1"]
        });
        assert!(checkpoint_create_from_doc(&base).is_some());
        let mut no_ok = base.clone();
        no_ok.as_object_mut().unwrap().remove("ok");
        assert!(checkpoint_create_from_doc(&no_ok).is_none());
        let mut bad_entry = base.clone();
        bad_entry["checkpoint"] = json!({"id": "x"});
        assert!(checkpoint_create_from_doc(&bad_entry).is_none());
    }

    #[test]
    fn delete_reports_ref_existed_and_warnings() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "delete",
            "ok": true,
            "id": "cp-1",
            "ref": "refs/x",
            "ref_existed": false,
            "warnings": ["ref already gone"]
        });
        let del = checkpoint_delete_from_doc(&doc).unwrap();
        assert!(!del.ref_existed);
        assert_eq!(del.warnings, vec!["ref already gone"]);
    }

    #[test]
    fn plan_projects_counts_ref_and_warnings() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "plan",
            "checkpoint": entry_json(),
            "commit": "deadbeef",
            "ref": {"name": "refs/x", "exists": true, "oid": "abc"},
            "plan": {"files_to_change": 3, "untracked_to_delete": 2, "already_matches": false},
            "warnings": ["untracked files will be deleted"]
        });
        let plan = checkpoint_plan_from_doc(&doc).unwrap();
        assert_eq!(plan.files_to_change, 3);
        assert_eq!(plan.untracked_to_delete, 2);
        assert!(!plan.already_matches);
        assert_eq!(plan.warnings.len(), 1);
        // Malformed plan (missing counts) rejects.
        let mut bad = doc.clone();
        bad["plan"] = json!({"files_to_change": 1});
        assert!(checkpoint_plan_from_doc(&bad).is_none());
    }

    #[test]
    fn restore_projects_pre_restore_isolation() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "restore",
            "ok": true,
            "checkpoint": entry_json(),
            "restored_commit": "deadbeef",
            "pre_restore": {"id": "cp-pre", "ref": "refs/pre", "commit": "abc", "label": "pre-restore"},
            "isolation": "single_pane",
            "sharing_panes": ["w1:p2"],
            "clean_passes": 2
        });
        let res = checkpoint_restore_from_doc(&doc).unwrap();
        assert_eq!(res.pre_restore.as_ref().unwrap().id, "cp-pre");
        assert_eq!(res.isolation.as_deref(), Some("single_pane"));
        assert_eq!(res.clean_passes, Some(2));

        // Unknown isolation → None; forced accepted.
        let mut d2 = doc.clone();
        d2["isolation"] = json!("forced");
        assert_eq!(
            checkpoint_restore_from_doc(&d2)
                .unwrap()
                .isolation
                .as_deref(),
            Some("forced")
        );
        d2["isolation"] = json!("mystery");
        assert_eq!(checkpoint_restore_from_doc(&d2).unwrap().isolation, None);
        // ok:false rejects.
        let mut d3 = doc.clone();
        d3["ok"] = json!(false);
        assert!(checkpoint_restore_from_doc(&d3).is_none());
    }

    #[test]
    fn argv_builders_match_contract() {
        assert_eq!(
            checkpoints_list_args(&CheckpointsListOpts {
                repo: Some(" /repo ".into()),
                group: Some("grp-1".into()),
                limit: Some(50),
            }),
            vec!["--repo", "/repo", "--group", "grp-1", "--limit", "50"]
        );
        assert_eq!(
            checkpoints_list_args(&CheckpointsListOpts::default()),
            Vec::<String>::new()
        );
        // limit must be a positive integer.
        assert_eq!(
            checkpoints_list_args(&CheckpointsListOpts {
                limit: Some(0),
                ..Default::default()
            }),
            Vec::<String>::new()
        );

        assert_eq!(
            checkpoint_show_args("cp-1", Some(4096)),
            vec!["cp-1", "--max-bytes", "4096"]
        );
        assert_eq!(checkpoint_show_args("cp-1", None), vec!["cp-1"]);
        assert_eq!(
            checkpoint_diff_args("HEAD", "cp-1", Some(1024)),
            vec!["HEAD", "cp-1", "--max-bytes", "1024"]
        );

        // create: repo XOR pane; label; --auto.
        assert_eq!(
            checkpoint_create_args(
                &CheckpointCreateTarget {
                    repo: Some("/repo".into()),
                    pane_id: Some("w1:p1".into()),
                },
                &CheckpointCreateOpts {
                    label: Some("lbl".into()),
                    auto: true,
                },
            ),
            vec!["--repo", "/repo", "--label", "lbl", "--auto"]
        );
        assert_eq!(
            checkpoint_create_args(
                &CheckpointCreateTarget {
                    repo: None,
                    pane_id: Some("w1:p1".into()),
                },
                &CheckpointCreateOpts::default(),
            ),
            vec!["w1:p1"]
        );
        assert_eq!(
            checkpoint_create_args(
                &CheckpointCreateTarget::default(),
                &CheckpointCreateOpts::default(),
            ),
            Vec::<String>::new()
        );

        assert_eq!(checkpoint_delete_args("cp-1"), vec!["cp-1"]);
        assert_eq!(
            checkpoint_plan_args("cp-1", Some("/repo")),
            vec!["cp-1", "--repo", "/repo"]
        );
        assert_eq!(
            checkpoint_restore_args("cp-1", Some("/repo"), true),
            vec!["cp-1", "--repo", "/repo", "--force"]
        );
        assert_eq!(checkpoint_restore_args("cp-1", None, false), vec!["cp-1"]);

        // save: repos win over pane; neither = discovery.
        assert_eq!(
            checkpoint_save_args(
                &CheckpointSaveTarget {
                    repos: vec!["/a".into(), " /b ".into(), "  ".into()],
                    pane_id: Some("w1:p1".into()),
                },
                &CheckpointSaveOpts {
                    label: Some("g".into()),
                },
            ),
            vec!["--repo", "/a", "--repo", "/b", "--label", "g"]
        );
        assert_eq!(
            checkpoint_save_args(
                &CheckpointSaveTarget {
                    repos: vec![],
                    pane_id: Some("w1:p1".into()),
                },
                &CheckpointSaveOpts::default(),
            ),
            vec!["--pane", "w1:p1"]
        );
        assert_eq!(
            checkpoint_save_args(
                &CheckpointSaveTarget::default(),
                &CheckpointSaveOpts::default()
            ),
            Vec::<String>::new()
        );

        assert_eq!(
            checkpoint_restore_group_args("grp-1", true),
            vec!["grp-1", "--force"]
        );
        assert_eq!(
            checkpoint_gc_args(&CheckpointGcOpts {
                repo: Some("/repo".into()),
                dry_run: true,
                max_count: Some(10),
                max_age_days: Some(30),
                protect_days: Some(7),
            }),
            vec![
                "--repo",
                "/repo",
                "--dry-run",
                "--max-count",
                "10",
                "--max-age-days",
                "30",
                "--protect-days",
                "7"
            ]
        );
        assert_eq!(
            checkpoint_prune_args(&CheckpointPruneOpts {
                repo: None,
                dry_run: true,
            }),
            vec!["--dry-run"]
        );
    }

    #[test]
    fn capability_parses_commands_and_mutations() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "commands": ["list", "show", "create", "save", "delete", "restore", "restore-group", "gc", "prune", "plan", "diff"],
            "mutation_commands": ["create", "save", "delete", "restore", "restore-group", "gc", "prune"],
            "read_only": false
        });
        let cap = checkpoints_capability_from_doc(&doc).unwrap();
        assert!(cap.contract_ok);
        assert!(cap.commands.contains("list"));
        assert!(cap.mutation_commands.contains("restore-group"));
        assert!(!cap.read_only);

        assert!(checkpoints_capability_from_doc(&json!({
            "contract": "other/v1", "commands": []
        }))
        .is_none());
        assert!(checkpoints_capability_from_doc(&json!({"commands": []})).is_none());

        // supports tri-state.
        assert_eq!(supports(None, "list"), None);
        assert_eq!(supports(Some(None), "list"), Some(false));
        assert_eq!(supports(Some(Some(&cap)), "list"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "bogus"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&cap)), "create"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&cap)), "list"), Some(false));
    }

    #[test]
    fn classify_maps_boundary_and_preserves_plugin_kinds() {
        // Boundary codes → unavailable.
        let c = classify_checkpoints_error("plugin_not_installed", "nope", None);
        assert!(matches!(
            c,
            ClassifiedCheckpointsError::Unavailable {
                reason: CheckpointsUnavailableReason::NotInstalled,
                ..
            }
        ));
        // Known plugin kinds keep their code.
        let c = classify_checkpoints_error("shared_worktree", "shared by panes", None);
        match &c {
            ClassifiedCheckpointsError::Plugin { code, .. } => {
                assert_eq!(code, "shared_worktree")
            }
            _ => panic!("expected plugin error"),
        }
        assert!(checkpoints_error_text(&c).contains("worktree is shared"));
        // Unknown codes degrade to plugin_error.
        let c = classify_checkpoints_error("weird_code", "detail", None);
        match &c {
            ClassifiedCheckpointsError::Plugin { code, .. } => {
                assert_eq!(code, "plugin_error")
            }
            _ => panic!("expected plugin error"),
        }
        // Fields pass through for pane/pre_restore rendering.
        let fields = json!({"panes": ["w1:p1"], "pre_restore_checkpoint_id": "cp-pre"});
        let c = classify_checkpoints_error("restore_failed", "boom", Some(&fields));
        assert_eq!(error_field_strings(&c, "panes"), vec!["w1:p1"]);
        assert_eq!(
            error_field_string(&c, "pre_restore_checkpoint_id").as_deref(),
            Some("cp-pre")
        );
    }

    #[test]
    fn save_parses_partial_honestly() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "save",
            "ok": false,
            "group": "grp-1",
            "total": 2,
            "succeeded": 1,
            "failed": 1,
            "results": [
                {"ok": true, "repo_root": "/a", "checkpoint": entry_json()},
                {"ok": false, "repo_root": "/b", "error": {"kind": "not_a_repo", "message": "nope"}}
            ],
            "skipped_panes": [{"pane_id": "w1:p9", "reason": "no_pane_cwd"}],
            "error": {"kind": "partial_save", "message": "1 of 2 repos failed"},
            "generated_at": "t"
        });
        let save = checkpoint_save_from_doc(&doc).unwrap();
        assert!(!save.ok);
        assert_eq!(save.results.len(), 2);
        assert!(save.results[0].ok());
        match &save.results[1] {
            CheckpointSaveRepoResult::Fail(f) => {
                assert_eq!(f.kind, "not_a_repo");
                assert_eq!(f.repo_root, "/b");
            }
            _ => panic!("expected fail"),
        }
        assert_eq!(save.error.as_ref().unwrap().kind, "partial_save");
        assert_eq!(save.skipped_panes[0].pane_id, "w1:p9");
        assert_eq!(save.succeeded, 1);
        assert_eq!(save.failed, 1);

        // Missing results array rejects.
        assert!(checkpoint_save_from_doc(&json!({
            "command": "save", "ok": true
        }))
        .is_none());
    }

    #[test]
    fn restore_group_parses_member_results_and_fields() {
        let doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "restore-group",
            "ok": false,
            "group": "grp-1",
            "total": 2,
            "succeeded": 1,
            "failed": 1,
            "results": [
                {
                    "ok": true, "id": "cp-1", "repo_root": "/a",
                    "checkpoint": entry_json(), "restored_commit": "deadbeef",
                    "pre_restore": {"id": "pre-1", "ref": "refs/pre", "commit": "abc", "label": null},
                    "isolation": "isolated", "sharing_panes": [], "clean_passes": 1,
                    "warnings": []
                },
                {
                    "ok": false, "id": "cp-2", "repo_root": "/b",
                    "error": {"kind": "shared_worktree", "message": "shared", "panes": ["w1:p1"], "pre_restore_checkpoint_id": "pre-2"},
                    "pre_restore": {"id": "pre-2", "ref": "refs/pre2", "commit": "def", "label": "x"}
                }
            ],
            "error": {"kind": "partial_restore", "message": "1 of 2 failed"}
        });
        let res = checkpoint_restore_group_from_doc(&doc).unwrap();
        assert!(!res.ok);
        assert_eq!(res.results.len(), 2);
        match &res.results[1] {
            CheckpointGroupRestoreResult::Fail(f) => {
                assert_eq!(f.kind, "shared_worktree");
                assert_eq!(f.fields["panes"], json!(["w1:p1"]));
                assert_eq!(f.fields["pre_restore_checkpoint_id"], json!("pre-2"));
                assert_eq!(f.pre_restore.as_ref().unwrap().id, "pre-2");
            }
            _ => panic!("expected fail"),
        }
    }

    #[test]
    fn gc_and_prune_parse_reports() {
        let gc_doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "gc",
            "ok": true,
            "dry_run": true,
            "policy": {"max_count": 20, "max_age_days": 30, "pre_restore_protect_days": 7},
            "repos": [{
                "repo_root": "/a", "evaluated": 5,
                "would_delete": ["cp-1", "cp-2"], "protected": ["cp-pre"],
                "kept": 3, "errors": [{"id": "cp-x", "message": "boom"}]
            }],
            "unreachable": [{"repo_root": "/b", "kind": "not_a_repo", "message": "no"}],
            "totals": {"evaluated": 5, "deleted": null, "would_delete": 2, "protected": 1, "kept": 3, "errors": 1}
        });
        let gc = checkpoint_gc_from_doc(&gc_doc).unwrap();
        assert!(gc.dry_run);
        assert_eq!(gc.policy.as_ref().unwrap().max_count, 20);
        assert_eq!(gc.repos[0].would_delete.as_ref().unwrap().len(), 2);
        assert_eq!(gc.repos[0].deleted, None);
        assert_eq!(gc.repos[0].errors[0].id, "cp-x");
        assert_eq!(gc.totals.would_delete, Some(2));
        assert_eq!(gc.unreachable.len(), 1);

        let prune_doc = json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "prune",
            "ok": true,
            "dry_run": false,
            "repos": [{
                "repo_root": "/a", "scanned": 10,
                "orphans": ["refs/orphan"], "deleted": ["refs/orphan"],
                "errors": []
            }],
            "totals": {"scanned": 10, "orphans": 1, "deleted": 1, "would_delete": null, "errors": 0}
        });
        let prune = checkpoint_prune_from_doc(&prune_doc).unwrap();
        assert!(!prune.dry_run);
        assert_eq!(
            prune.repos[0].deleted.as_ref().unwrap(),
            &vec!["refs/orphan".to_string()]
        );
        assert_eq!(prune.totals.orphans, 1);
    }

    #[test]
    fn store_probe_cache_ttl_and_dedup() {
        let mut store = CheckpointsStore::new();
        let cap = checkpoints_capability_from_doc(&json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "commands": ["list"]
        }))
        .unwrap();
        // Miss → probe; inflight dedup blocks a second begin.
        assert!(store.cached_capability("m", 0).is_none());
        assert!(store.begin_capability_probe("m"));
        assert!(!store.begin_capability_probe("m"));
        store.end_capability_probe("m");
        assert!(store.begin_capability_probe("m"));
        store.end_capability_probe("m");

        // Ok doc cached 30 s; failure cached 10 s.
        store.cache_capability("m", Some(cap.clone()), 1000);
        assert!(store.cached_capability("m", 1000 + 29_999).is_some());
        assert!(store.cached_capability("m", 1000 + 30_000).is_none());
        store.cache_capability("m", None, 2000);
        assert!(store.cached_capability("m", 2000 + 9_999).is_some());
        assert!(store.cached_capability("m", 2000 + 10_000).is_none());

        // Prune drops gone machines.
        let keep: HashSet<String> = ["other".to_string()].into_iter().collect();
        store.prune(&keep);
        assert!(store.cached_capability("m", 0).is_none());
    }

    #[test]
    fn presentation_helpers() {
        assert_eq!(kind_label("pre_restore"), "pre-restore");
        assert_eq!(kind_label("weird"), "weird");
        assert_eq!(repo_label("/a/b/repo/"), "repo");
        assert_eq!(repo_label("/"), "/");
        let entry = checkpoint_entry_from_doc(Some(&entry_json())).unwrap();
        assert_eq!(checkpoint_title(&entry), "wip");
        let no_label = CheckpointEntry {
            label: None,
            ..entry.clone()
        };
        assert_eq!(checkpoint_title(&no_label), "cp-1");
        assert_eq!(
            format_time(Some("2026-01-01T12:34:56Z")),
            "2026-01-01 12:34"
        );
        assert_eq!(format_time(None), "—");
        assert_eq!(
            bad_output("list"),
            "checkpoints plugin returned an unrecognized list document"
        );

        let report = AutoCapturesReport {
            captured: vec!["cp-1".to_string()],
            skipped: vec![AutoCaptureSkipped {
                pane_id: "w1:p1".to_string(),
                reason: "no_pane_cwd".to_string(),
            }],
            session_unreachable: true,
        };
        let text = describe_auto_captures(Some(&report));
        assert!(text.contains("1 work-unit checkpoint auto-captured"));
        assert!(text.contains("w1:p1: no_pane_cwd"));
        assert!(text.contains("session unreachable"));
        assert!(describe_auto_captures(None).is_empty());
    }

    /* -------------------- dialog view state -------------------- */

    fn dialog() -> CheckpointsDialog {
        CheckpointsDialog::new("local")
    }

    fn cap_doc() -> CheckpointsCapability {
        checkpoints_capability_from_doc(&json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "commands": ["list", "show", "diff", "plan", "create", "save", "delete", "restore", "restore-group", "gc", "prune"],
            "mutation_commands": ["create", "save", "delete", "restore", "restore-group", "gc", "prune"]
        }))
        .unwrap()
    }

    #[test]
    fn create_effective_mode_and_target_valid() {
        let mut d = dialog();
        // Default mode is pane; without a pane it degrades to repo.
        assert_eq!(d.create_effective_mode(false), CheckpointCreateMode::Repo);
        assert!(!d.create_target_valid(false)); // empty repo path
        assert!(d.create_target_valid(true)); // pane present
        d.create.repo_path = "  /repo  ".into();
        assert!(d.create_target_valid(false));
        d.create.mode = CheckpointCreateMode::Repo;
        assert_eq!(d.create_effective_mode(true), CheckpointCreateMode::Repo);
    }

    #[test]
    fn save_effective_mode_repos_and_target_valid() {
        let mut d = dialog();
        assert_eq!(d.save_effective_mode(false), CheckpointSaveMode::Discover);
        d.save.mode = CheckpointSaveMode::Pane;
        // Pane mode without a pane degrades to discover.
        assert_eq!(d.save_effective_mode(false), CheckpointSaveMode::Discover);
        assert!(d.save_effective_mode(true) == CheckpointSaveMode::Pane);
        d.save.mode = CheckpointSaveMode::Repos;
        assert!(!d.save_target_valid(false));
        d.save.repos_text = " /a \n\n /b \n".into();
        assert_eq!(d.save_repos(), vec!["/a", "/b"]);
        assert!(d.save_target_valid(false));
    }

    #[test]
    fn apply_filters_and_list_opts() {
        let mut d = dialog();
        d.repo_draft = "  /repo  ".into();
        d.group_draft = "grp-1".into();
        d.limit = 200;
        d.apply_filters();
        assert_eq!(d.repo_filter, "/repo");
        let opts = d.list_opts();
        assert_eq!(opts.repo.as_deref(), Some("/repo"));
        assert_eq!(opts.group.as_deref(), Some("grp-1"));
        assert_eq!(opts.limit, Some(200));
        // Empty drafts → unset filters.
        d.repo_draft.clear();
        d.apply_filters();
        assert!(d.list_opts().repo.is_none());
    }

    #[test]
    fn selection_toggle_and_group_members() {
        let mut d = dialog();
        let e1 = checkpoint_entry_from_doc(Some(&entry_json())).unwrap();
        let mut e2 = e1.clone();
        e2.id = "cp-2".into();
        e2.group_id = Some("grp-1".into());
        let mut e1g = e1.clone();
        e1g.group_id = Some("grp-1".into());
        let list = CheckpointsListResult {
            repo_root: None,
            group: None,
            count: 2,
            total: 2,
            truncated: false,
            checkpoints: vec![e1g.clone(), e2.clone()],
            auto_captures: None,
            generated_at: None,
        };
        d.toggle_selected("cp-1");
        assert_eq!(d.selected_id.as_deref(), Some("cp-1"));
        d.toggle_selected("cp-1");
        assert!(d.selected_id.is_none());
        // Members share the group id.
        let members = d.group_members("grp-1", &e1, Some(&list));
        assert_eq!(members.len(), 2);
        // Unknown group falls back to the clicked entry.
        let members = d.group_members("grp-x", &e1, Some(&list));
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].id, "cp-1");
        // Unique repos in first-seen order.
        let mut e3 = e2.clone();
        e3.repo_root = "/other".into();
        let repos = CheckpointsDialog::group_member_repos(&[e1g.clone(), e2.clone(), e3]);
        assert_eq!(repos, vec!["/repo", "/other"]);
    }

    #[test]
    fn overlay_open_close_resets_substate() {
        let mut d = dialog();
        let entry = checkpoint_entry_from_doc(Some(&entry_json())).unwrap();
        // Restore overlay gets a fresh state.
        d.restore.repo_override = "stale".into();
        d.open_overlay(CheckpointsOverlay::Restore {
            entry: entry.clone(),
        });
        assert!(d.restore.repo_override.is_empty());
        assert!(matches!(
            d.overlay,
            Some(CheckpointsOverlay::Restore { .. })
        ));
        // Close resets again.
        d.restore.repo_override = "x".into();
        assert!(!d.close_restore());
        assert!(d.overlay.is_none());
        assert!(d.restore.repo_override.is_empty());
        // Maintenance resets gc/prune.
        d.gc.repo = "r".into();
        d.open_overlay(CheckpointsOverlay::Maintenance);
        assert!(d.gc.repo.is_empty());
        d.close_overlay();
        assert!(d.overlay.is_none());
    }

    #[test]
    fn restore_state_force_and_fields() {
        let mut d = dialog();
        d.open_overlay(CheckpointsOverlay::Restore {
            entry: checkpoint_entry_from_doc(Some(&entry_json())).unwrap(),
        });
        // No failure → no force, no panes.
        assert!(!d.restore.can_force());
        assert!(d.restore.sharing_panes().is_empty());
        assert!(d.restore.pre_restore_id().is_none());
        // shared_worktree failure → force + panes + pre_restore id.
        let fields = json!({
            "panes": ["w1:p1", "w1:p2"],
            "pre_restore_checkpoint_id": "cp-pre"
        });
        d.restore.failure = Some(classify_checkpoints_error(
            "shared_worktree",
            "shared",
            Some(&fields),
        ));
        assert!(d.restore.can_force());
        assert_eq!(d.restore.sharing_panes(), vec!["w1:p1", "w1:p2"]);
        assert_eq!(d.restore.pre_restore_id().as_deref(), Some("cp-pre"));
        // repo_arg trims.
        d.restore.repo_override = "  /wt  ".into();
        assert_eq!(d.restore.repo_arg().as_deref(), Some("/wt"));
        d.restore.repo_override = "   ".into();
        assert!(d.restore.repo_arg().is_none());
    }

    #[test]
    fn diff_state_reset_for_selection() {
        let mut d = dialog();
        d.diff.side_a = "cp-1".into();
        d.diff.result = Some(CheckpointDiffResult {
            repo_root: None,
            a: CheckpointDiffSide {
                kind: "checkpoint".into(),
                id: Some("cp-1".into()),
                rev: "r".into(),
                commit: None,
            },
            b: CheckpointDiffSide {
                kind: "head".into(),
                id: None,
                rev: "HEAD".into(),
                commit: None,
            },
            patch: "p".into(),
            truncated: false,
            bytes: 1,
            auto_captures: None,
            generated_at: None,
        });
        d.diff.reset_for(Some("cp-2"));
        assert_eq!(d.diff.side_a, "cp-2");
        assert_eq!(d.diff.side_b, "HEAD");
        assert!(d.diff.result.is_none());
        d.diff.reset_for(None);
        assert_eq!(d.diff.side_a, "HEAD");
    }

    #[test]
    fn gc_params_validity_key_and_run_gate() {
        let mut gc = CheckpointsGcState::default();
        // Empty fields → valid, all unset.
        let parsed = gc.parsed().unwrap();
        assert_eq!(parsed.max_count, None);
        let key = gc.params_key().unwrap();
        // Invalid policy value → params_valid false.
        gc.max_count = "abc".into();
        assert!(gc.parsed().is_err());
        assert!(gc.params_key().is_none());
        gc.max_count = "0".into(); // not positive
        assert!(gc.parsed().is_err());
        gc.max_count = "10".into();
        gc.max_age_days = "30".into();
        gc.protect_days = "7".into();
        gc.repo = " /repo ".into();
        let key2 = gc.params_key().unwrap();
        assert_ne!(key, key2);
        // No preview → cannot run.
        assert!(!gc.can_run());
        // Preview with DIFFERENT params → cannot run.
        gc.preview = Some(CheckpointGcResult {
            ok: true,
            dry_run: true,
            policy: None,
            repos: vec![],
            unreachable: vec![],
            totals: CheckpointGcTotals::default(),
            error: None,
            auto_captures: None,
            generated_at: None,
        });
        gc.preview_params = Some("stale".into());
        assert!(!gc.can_run());
        // Preview with SAME params → can run; execute consumes it.
        gc.preview_params = Some(key2.clone());
        assert!(gc.can_run());
        let executed = CheckpointGcResult {
            dry_run: false,
            ..gc.preview.clone().unwrap()
        };
        gc.record_result(false, executed);
        assert!(gc.preview.is_none());
        assert!(gc.executed.is_some());
        assert!(!gc.can_run());
        // Dry-run preview stores the params key.
        gc.record_result(true, CheckpointGcResult {
            dry_run: true,
            ..gc.executed.clone().unwrap()
        });
        assert!(gc.can_run());
    }

    #[test]
    fn prune_params_key_and_run_gate() {
        let mut p = CheckpointsPruneState::default();
        assert_eq!(p.params_key(), "None");
        p.repo = " /repo ".into();
        assert_eq!(p.params_key(), "Some(\"/repo\")");
        assert!(!p.can_run());
        p.preview = Some(CheckpointPruneResult {
            ok: true,
            dry_run: true,
            repos: vec![],
            unreachable: vec![],
            totals: CheckpointPruneTotals::default(),
            error: None,
            auto_captures: None,
            generated_at: None,
        });
        p.preview_params = Some(p.params_key());
        assert!(p.can_run());
        // Editing the repo invalidates the preview.
        p.repo = "/other".into();
        assert!(!p.can_run());
    }

    #[test]
    fn field_specs_follow_overlay_and_modes() {
        let mut d = dialog();
        let cap = cap_doc();
        // Surface fields: drafts + create/save labels; repo path hidden
        // in pane mode (pane present), repos textarea hidden in
        // discover mode.
        let fields = d.field_specs(Some(&cap), true);
        assert_eq!(
            fields,
            vec![
                CheckpointsField::RepoDraft,
                CheckpointsField::GroupDraft,
                CheckpointsField::CreateLabel,
                CheckpointsField::SaveLabel,
            ]
        );
        // Repo mode + repos save mode reveal their fields.
        d.create.mode = CheckpointCreateMode::Repo;
        d.save.mode = CheckpointSaveMode::Repos;
        let fields = d.field_specs(Some(&cap), false);
        assert!(fields.contains(&CheckpointsField::CreateRepoPath));
        assert!(fields.contains(&CheckpointsField::SaveReposText));
        // Restore overlay → only the override field.
        d.open_overlay(CheckpointsOverlay::Restore {
            entry: checkpoint_entry_from_doc(Some(&entry_json())).unwrap(),
        });
        assert_eq!(
            d.field_specs(Some(&cap), true),
            vec![CheckpointsField::RestoreRepoOverride]
        );
        // Maintenance overlay → gc fields then prune field.
        d.close_overlay();
        d.open_overlay(CheckpointsOverlay::Maintenance);
        let fields = d.field_specs(Some(&cap), true);
        assert_eq!(
            fields,
            vec![
                CheckpointsField::GcRepo,
                CheckpointsField::GcMaxCount,
                CheckpointsField::GcMaxAgeDays,
                CheckpointsField::GcProtectDays,
                CheckpointsField::PruneRepo,
            ]
        );
        // field_text/field_slot round-trip.
        d.field_slot(CheckpointsField::GcRepo).push_str("/x");
        assert_eq!(d.field_text(CheckpointsField::GcRepo), "/x");
    }

    #[test]
    fn busy_blocks_close() {
        let mut d = dialog();
        assert!(!d.busy());
        d.create.busy = true;
        assert!(d.busy());
        d.create.busy = false;
        d.gc.busy = Some(CheckpointsMaintBusy::Preview);
        assert!(d.busy());
        d.gc.busy = None;
        assert!(!d.busy());
    }
}
