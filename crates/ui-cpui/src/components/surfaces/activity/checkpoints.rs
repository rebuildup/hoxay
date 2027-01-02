//! CPUI port of `CheckpointsSurfaceView`/`CheckpointsSurfaceFixture`
//! in `src/components/plugins/agents/CheckpointsSurface.tsx` (issue #939,
//! `checkpoints.surface`), driven by the `CheckpointsSurfaceFixture`
//! story fixture and the `checkpoints.rs` domain layer.
//!
//! The real surface needs the `plugin_call` bridge, so the fixture
//! resolves every `io.*` call spec synchronously: `pending` mounts
//! the real loading branch forever, `error` classifies through
//! `classify_checkpoints_error`/`checkpoints_error_text`, and
//! `result` is normalized back into a command document
//! (`command`/`ok` injected, `plan` fields nested, gc
//! `protected_ids`→`protected`, group-restore `error.fields`
//! flattened) and parsed by the same `*_from_doc` functions the
//! bridge uses — the shapes the TS fixture hands the view. Every
//! section keeps its real gating (`supports`/`supports_mutation`
//! tri-state), dry-run-preview gates, and mutation feedback
//! branches; nothing is stubbed at the render layer.
//!
//! Unlike sibling fixtures whose clicks are evidence-only noops, the
//! checkpoints story asserts post-click state (`then.text`:
//! "checkpoint cp-0002 captured", "saved 1/1 repos", "deleted
//! cp-0001", "restored commit", "dry-run preview", "diff --git"), so
//! `CheckpointsFixtureState` in `MountCx.checkpoints` holds the
//! fixture's `useState` slots — form fields, selection, dialogs,
//! per-mutation busy/error/notice — and click handlers mutate it
//! for real.
//!
//! Recorded approximations (same class as sibling surfaces):
//! `toLocaleString` has no CPUI analogue (`format_time` keeps the
//! `YYYY-MM-DD HH:MM` rung); `Textarea` renders `ui.textarea`;
//! `Tooltip` trigger/popup collapse to the trigger text; `Select`
//! popups render in-flow under the trigger (no anchored overlay, no
//! outside-click dismiss); `font-mono` maps to the mono face except
//! inside `ui.text_input`/`ui.textarea` (recorded); `truncate`,
//! `flex-wrap` spacing, `max-h-* overflow-auto` scroll clipping and
//! `Switch` visuals are approximations; the `@2xl` two-column split
//! and `@md`/`@sm` container breakpoints are approximated with a
//! fixed two-column row and stacked field rows; `pre` blocks keep
//! their text but lose scroll clipping.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use cpui::accesskit::Role;
use cpui::{CursorIcon, IconName, Key, Place, Sizing, Ui};
use serde_json::{json, Value};

use super::overlay::{hidden, surface as overlay_surface, type_line_height};
use crate::checkpoints::{
    self, auto_captures_note, checkpoint_create_from_doc, checkpoint_delete_from_doc,
    checkpoint_diff_from_doc, checkpoint_gc_from_doc, checkpoint_plan_from_doc,
    checkpoint_prune_from_doc, checkpoint_restore_from_doc,
    checkpoint_restore_group_from_doc, checkpoint_save_from_doc, checkpoint_show_from_doc,
    checkpoints_list_from_doc, checkpoint_title, checkpoints_error_text,
    classify_checkpoints_error, describe_auto_captures, error_field_string,
    error_field_strings, format_time, group_force_kind, group_restore_can_force,
    group_restore_error_fields, isolation_label, kind_label, plugin_error_label,
    policy_int, repo_label, supports, supports_mutation, AutoCapturesReport,
    CapabilityLookup, CheckpointDiffResult, CheckpointEntry, CheckpointGcResult,
    CheckpointPlanResult, CheckpointPruneResult, CheckpointRestoreGroupResult,
    CheckpointRestoreResult, CheckpointSaveResult, CheckpointShowResult,
    CheckpointsCapability, CheckpointsListResult, ClassifiedCheckpointsError,
    CheckpointGroupRestoreResult as GroupMember, LIMIT_OPTIONS, UNSUPPORTED_TEXT,
};
use crate::manifest::Node;
use crate::mount::MountCx;
use crate::tokens::RADIUS;

/* --------------------------- fixture state ---------------------------- */

/// Serializable text field — `Rc<RefCell<String>>` like
/// `MountCx.inputs`; fixture inputs start blank.
type Field = Rc<RefCell<String>>;

fn field() -> Field {
    Rc::new(RefCell::new(String::new()))
}

/// Click handler mutating fixture state — the static mount's
/// stand-in for the section components' `onClick` closures.
pub type CheckpointsAction = Rc<dyn Fn(&mut CheckpointsFixtureState)>;

/// `cap` tri-state — `undefined` prop = probing forever, `null` =
/// unavailable, object = ready capability.
#[derive(Debug, Clone)]
pub enum CapState {
    Probing,
    Unavailable,
    Ready(CheckpointsCapability),
}

impl CapState {
    fn lookup(&self) -> CapabilityLookup<'_> {
        match self {
            Self::Probing => None,
            Self::Unavailable => Some(None),
            Self::Ready(c) => Some(Some(c)),
        }
    }
}

/// `CreateForm` mode — `"pane" | "repo"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(Default)]
enum CreateMode {
    #[default]
    Pane,
    Repo,
}

#[derive(Debug, Default)]
pub struct CreateState {
    mode: CreateMode,
    repo_path: Field,
    label: Field,
    auto: bool,
    busy: bool,
    error: Option<String>,
    notice: Option<String>,
}


/// `SaveGroupForm` mode — `"discover" | "pane" | "repos"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SaveMode {
    #[default]
    Discover,
    Pane,
    Repos,
}

#[derive(Debug, Default)]
pub struct SaveState {
    mode: SaveMode,
    repos_text: Field,
    label: Field,
    busy: bool,
    error: Option<String>,
    result: Option<CheckpointSaveResult>,
}

/// `RestoreDialog` — mounts fresh per open like the React dialog.
#[derive(Debug)]
pub struct RestoreDialogState {
    entry: CheckpointEntry,
    repo_override: Field,
    busy: bool,
    result: Option<CheckpointRestoreResult>,
    failure: Option<ClassifiedCheckpointsError>,
}

/// `restoreGroup` selection + `RestoreGroupDialog` internals — the
/// dialog unmounts on close so the run state resets with it.
#[derive(Debug)]
pub struct RestoreGroupSel {
    group_id: String,
    members: Vec<CheckpointEntry>,
    busy: bool,
    result: Option<CheckpointRestoreGroupResult>,
    failure: Option<ClassifiedCheckpointsError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GcPhase {
    Preview,
    Run,
}

/// `GcSection` state — fields + dry-run gate (`preview_params`).
#[derive(Debug, Default)]
pub struct GcState {
    repo: Field,
    max_count: Field,
    max_age: Field,
    protect: Field,
    busy: Option<GcPhase>,
    error: Option<String>,
    preview: Option<CheckpointGcResult>,
    preview_params: Option<String>,
    executed: Option<CheckpointGcResult>,
}

/// `PruneSection` state — same dry-run gate.
#[derive(Debug, Default)]
pub struct PruneState {
    repo: Field,
    busy: Option<GcPhase>,
    error: Option<String>,
    preview: Option<CheckpointPruneResult>,
    preview_params: Option<String>,
    executed: Option<CheckpointPruneResult>,
}

/// `DiffPane` state — sides reset when `defaultA` (the selected
/// checkpoint) changes, like the React `useEffect`.
#[derive(Debug, Default)]
pub struct DiffState {
    side_a: String,
    side_b: String,
    base: Option<String>,
    res: Option<Res<CheckpointDiffResult>>,
}

/// `Select` popup open state — one at a time like the Web menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectId {
    CreateTarget,
    SaveSet,
    DiffA,
    DiffB,
    Limit,
}

/// Every `useState` slot the fixture view owns, keyed by the
/// fixture's `component_index` in `MountCx.checkpoints`.
#[derive(Debug)]
pub struct CheckpointsFixtureState {
    pub pane_id: Option<String>,
    pub cap: CapState,
    pub io: Value,
    /// `entries` prop — fallback domain for default results and the
    /// `entryFor` lookups (already parsed).
    pub entries: Vec<CheckpointEntry>,

    /* view */
    pub repo_draft: Field,
    pub repo_filter: String,
    pub group_draft: Field,
    pub group_filter: String,
    pub limit: i64,
    pub selected_id: Option<String>,
    pub confirm_delete: Option<CheckpointEntry>,
    pub restore_group: Option<RestoreGroupSel>,
    pub maintenance_open: bool,
    pub delete_busy: bool,
    pub delete_error: Option<String>,
    pub delete_notice: Option<String>,
    pub refresh_key: u64,
    /// `initialRestoreOpen` — the detail's `restoreOpen` useState
    /// seed (`restoreId !== null`); consumed once the dialog mounts.
    pub restore_open: bool,

    /* sections */
    pub create: CreateState,
    pub save: SaveState,
    pub restore_dialog: Option<RestoreDialogState>,
    pub gc: GcState,
    pub prune: PruneState,
    pub diff: DiffState,
    pub open_select: Option<SelectId>,
}

impl CheckpointsFixtureState {
    /// `CheckpointsSurfaceFixture` props → initial state. Absent
    /// `entries` defaults to `[FIXTURE_ENTRY]`; absent `io` is an
    /// empty spec (every call falls back to the default* results).
    fn from_props(props: &Value) -> Self {
        let pane_id = match props.get("paneId") {
            None => Some("pane-1".to_string()),
            Some(Value::Null) => None,
            Some(v) => v.as_str().map(str::to_string),
        };
        let cap = match props.get("cap") {
            None => CapState::Probing,
            Some(Value::Null) => CapState::Unavailable,
            Some(v) => CapState::Ready(cap_from_fixture(v)),
        };
        let entries = match props.get("entries") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| checkpoints::checkpoint_entry_from_doc(Some(v)))
                .collect::<Vec<_>>(),
            _ => vec![fixture_entry()],
        };
        // `confirmDeleteId`/`restoreGroupId` resolve against `entries`
        // like the fixture wrapper's `entryFor`/group filter.
        let confirm_delete = props
            .get("confirmDeleteId")
            .and_then(Value::as_str)
            .map(|id| entry_for(&entries, id));
        let restore_group = props
            .get("restoreGroupId")
            .and_then(Value::as_str)
            .map(|gid| {
                let mut members: Vec<CheckpointEntry> = entries
                    .iter()
                    .filter(|e| e.group_id.as_deref() == Some(gid))
                    .cloned()
                    .collect();
                if members.is_empty() {
                    members.push(entry_for(&entries, gid));
                }
                RestoreGroupSel {
                    group_id: gid.to_string(),
                    members,
                    busy: false,
                    result: None,
                    failure: None,
                }
            });
        CheckpointsFixtureState {
            pane_id,
            cap,
            io: props.get("io").cloned().unwrap_or_else(|| json!({})),
            entries,
            repo_draft: field(),
            repo_filter: String::new(),
            group_draft: field(),
            group_filter: String::new(),
            limit: 100,
            selected_id: props
                .get("selectedId")
                .and_then(Value::as_str)
                .map(str::to_string),
            confirm_delete,
            restore_group,
            maintenance_open: props
                .get("maintenanceOpen")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            delete_busy: false,
            delete_error: None,
            delete_notice: None,
            refresh_key: 0,
            restore_open: props
                .get("restoreId")
                .map(|v| !v.is_null())
                .unwrap_or(false),
            create: CreateState::default(),
            save: SaveState::default(),
            restore_dialog: None,
            gc: GcState::default(),
            prune: PruneState::default(),
            diff: DiffState {
                side_a: "HEAD".to_string(),
                side_b: "HEAD".to_string(),
                base: None,
                res: None,
            },
            open_select: None,
        }
    }

    /// `refreshAll` — bump the list reload and clear the selection.
    fn refresh_all(&mut self) {
        self.refresh_key += 1;
        self.selected_id = None;
    }

    /// The list-section refresh button — applies the drafts and
    /// reloads WITHOUT clearing the selection (unlike `refreshAll`).
    fn apply_filters(&mut self) {
        self.repo_filter = self.repo_draft.borrow().clone();
        self.group_filter = self.group_draft.borrow().clone();
        self.refresh_key += 1;
    }
}

/// `capFromFixture` — arrays normalize into the capability sets;
/// absent keys fall back to the FIXTURE_COMMANDS/MUTATIONS lists.
fn cap_from_fixture(v: &Value) -> CheckpointsCapability {
    const COMMANDS: &[&str] = &["list", "show", "diff", "plan"];
    const MUTATIONS: &[&str] = &[
        "create",
        "save",
        "delete",
        "restore",
        "restore-group",
        "gc",
        "prune",
    ];
    let names = |key: &str, fallback: &[&str]| -> HashSet<String> {
        match v.get(key).and_then(Value::as_array) {
            Some(arr) => arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            None => fallback.iter().map(|s| s.to_string()).collect(),
        }
    };
    CheckpointsCapability {
        contract_ok: v
            .get("contractOk")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        contract: v
            .get("contract")
            .and_then(Value::as_str)
            .unwrap_or("herdr-plugins.checkpoints/v1")
            .to_string(),
        commands: names("commands", COMMANDS),
        mutation_commands: names("mutationCommands", MUTATIONS),
        read_only: v
            .get("readOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/* ------------------------- fixture defaults --------------------------- */

/// `FIXTURE_ENTRY` — the canned checkpoint entry.
fn fixture_entry() -> CheckpointEntry {
    checkpoints::checkpoint_entry_from_doc(Some(&json!({
        "id": "cp-0001",
        "repo_root": "/repo/hoxay",
        "repo_key": "hoxay",
        "ref": "refs/herdr-plugins/checkpoints/hoxay/cp-0001",
        "commit": "0123456789abcdef0123456789abcdef01234567",
        "head_sha": "fedcba9876543210fedcba9876543210fedcba98",
        "branch": "main",
        "created_at": "",
        "label": "before refactor",
        "kind": "manual",
        "group_id": null,
        "files_summary": "M\tsrc/components/plugins/agents/CheckpointsSurface.tsx\nA\tsrc/shell/plugins/activity/checkpoints.ts",
        "files_summary_truncated": false,
        "submodules": [],
    })))
    .expect("fixture entry parses")
}

const GENERATED_AT: &str = "2025-01-01T00:00:00.000Z";
const GENERATED_AT_2: &str = "2025-01-02T00:00:00.000Z";
const FIXTURE_COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn default_list(entries: &[CheckpointEntry]) -> CheckpointsListResult {
    let len = entries.len() as i64;
    CheckpointsListResult {
        repo_root: None,
        group: None,
        count: len,
        total: len,
        truncated: false,
        checkpoints: entries.to_vec(),
        auto_captures: None,
        generated_at: Some(GENERATED_AT.to_string()),
    }
}

/// `entryFor` — the dispatch fallback: matching id, else the first
/// entry, else `FIXTURE_ENTRY`.
fn entry_for(entries: &[CheckpointEntry], id: &str) -> CheckpointEntry {
    entries
        .iter()
        .find(|e| e.id == id)
        .or_else(|| entries.first())
        .cloned()
        .unwrap_or_else(fixture_entry)
}

fn default_show(entry: &CheckpointEntry) -> CheckpointShowResult {
    CheckpointShowResult {
        checkpoint: entry.clone(),
        repo_root: Some(entry.repo_root.clone()),
        ref_: Some(checkpoints::CheckpointRefStatus {
            name: entry.ref_.clone(),
            exists: true,
            oid: Some(entry.commit.clone()),
        }),
        summary: Some(checkpoints::CheckpointSummary {
            output: " src/components/plugins/agents/CheckpointsSurface.tsx | 10 ++\n src/shell/plugins/activity/checkpoints.ts   | 20 ++++"
                .to_string(),
            truncated: false,
            bytes: 80,
        }),
        summary_error: None,
        auto_captures: None,
        generated_at: Some(GENERATED_AT.to_string()),
    }
}

fn diff_side(side: &str) -> checkpoints::CheckpointDiffSide {
    let is_head = side == "HEAD";
    checkpoints::CheckpointDiffSide {
        kind: if is_head { "head" } else { "checkpoint" }.to_string(),
        id: if is_head { None } else { Some(side.to_string()) },
        rev: if is_head {
            "HEAD".to_string()
        } else {
            format!("refs/herdr-plugins/checkpoints/hoxay/{side}")
        },
        commit: if is_head {
            None
        } else {
            Some(FIXTURE_COMMIT.to_string())
        },
    }
}

fn default_diff(a: &str, b: &str) -> CheckpointDiffResult {
    CheckpointDiffResult {
        repo_root: Some("/repo/hoxay".to_string()),
        a: diff_side(a),
        b: diff_side(b),
        patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n"
            .to_string(),
        truncated: false,
        bytes: 90,
        auto_captures: None,
        generated_at: Some(GENERATED_AT.to_string()),
    }
}

fn default_plan(entry: &CheckpointEntry) -> CheckpointPlanResult {
    CheckpointPlanResult {
        checkpoint: entry.clone(),
        repo_root: Some(entry.repo_root.clone()),
        commit: Some(entry.commit.clone()),
        ref_: Some(checkpoints::CheckpointRefStatus {
            name: entry.ref_.clone(),
            exists: true,
            oid: Some(entry.commit.clone()),
        }),
        files_to_change: 2,
        untracked_to_delete: 0,
        already_matches: false,
        warnings: Vec::new(),
        auto_captures: None,
        generated_at: Some(GENERATED_AT.to_string()),
    }
}

fn default_create() -> checkpoints::CheckpointCreateResult {
    let mut checkpoint = fixture_entry();
    checkpoint.id = "cp-0002".to_string();
    checkpoint.label = None;
    checkpoint.created_at = GENERATED_AT_2.to_string();
    checkpoints::CheckpointCreateResult {
        pane_id: None,
        repo_root: Some("/repo/hoxay".to_string()),
        checkpoint,
        warnings: Vec::new(),
        auto_captures: None,
        generated_at: Some(GENERATED_AT_2.to_string()),
    }
}

fn default_save() -> CheckpointSaveResult {
    let mut checkpoint = fixture_entry();
    checkpoint.id = "cp-0003".to_string();
    checkpoint.group_id = Some("grp-0001".to_string());
    CheckpointSaveResult {
        ok: true,
        group: Some("grp-0001".to_string()),
        total: 1,
        succeeded: 1,
        failed: 0,
        results: vec![checkpoints::CheckpointSaveRepoResult::Ok(
            Box::new(checkpoints::CheckpointSaveRepoOk {
                repo_root: "/repo/hoxay".to_string(),
                checkpoint,
            }),
        )],
        skipped_panes: Vec::new(),
        error: None,
        auto_captures: None,
        generated_at: Some(GENERATED_AT_2.to_string()),
    }
}

fn default_pre_restore() -> checkpoints::CheckpointPreRestore {
    checkpoints::CheckpointPreRestore {
        id: "cp-pre-1".to_string(),
        ref_: "refs/herdr-plugins/checkpoints/hoxay/cp-pre-1".to_string(),
        commit: "fedcba9876543210fedcba9876543210fedcba98".to_string(),
        label: Some("pre-restore:cp-0001".to_string()),
    }
}

fn default_restore(entry_id: &str) -> CheckpointRestoreResult {
    let mut checkpoint = fixture_entry();
    checkpoint.id = entry_id.to_string();
    CheckpointRestoreResult {
        checkpoint,
        repo_root: Some("/repo/hoxay".to_string()),
        restored_commit: Some(FIXTURE_COMMIT.to_string()),
        pre_restore: Some(default_pre_restore()),
        isolation: Some("isolated".to_string()),
        sharing_panes: Vec::new(),
        clean_passes: Some(1),
        warnings: Vec::new(),
        auto_captures: None,
        generated_at: Some(GENERATED_AT_2.to_string()),
    }
}

fn default_restore_group() -> CheckpointRestoreGroupResult {
    CheckpointRestoreGroupResult {
        ok: true,
        group: Some("grp-0001".to_string()),
        total: 1,
        succeeded: 1,
        failed: 0,
        results: vec![GroupMember::Ok(
            Box::new(checkpoints::CheckpointGroupRestoreOk {
                id: "cp-0001".to_string(),
                repo_root: "/repo/hoxay".to_string(),
                checkpoint: Some(fixture_entry()),
                restored_commit: Some(FIXTURE_COMMIT.to_string()),
                pre_restore: Some(default_pre_restore()),
                isolation: Some("isolated".to_string()),
                sharing_panes: Vec::new(),
                clean_passes: Some(1),
                warnings: Vec::new(),
            }),
        )],
        error: None,
        auto_captures: None,
        generated_at: Some(GENERATED_AT_2.to_string()),
    }
}

fn default_gc() -> CheckpointGcResult {
    CheckpointGcResult {
        ok: true,
        dry_run: true,
        policy: Some(checkpoints::CheckpointGcPolicy {
            max_count: 50,
            max_age_days: 30,
            pre_restore_protect_days: 7,
        }),
        repos: vec![checkpoints::CheckpointGcRepoReport {
            repo_root: "/repo/hoxay".to_string(),
            evaluated: 3,
            deleted: None,
            would_delete: Some(Vec::new()),
            protected_ids: Vec::new(),
            kept: 3,
            errors: Vec::new(),
        }],
        unreachable: Vec::new(),
        totals: checkpoints::CheckpointGcTotals {
            evaluated: 3,
            deleted: None,
            would_delete: Some(0),
            protected: 0,
            kept: 3,
            errors: 0,
        },
        error: None,
        auto_captures: None,
        generated_at: Some(GENERATED_AT_2.to_string()),
    }
}

fn default_prune() -> CheckpointPruneResult {
    CheckpointPruneResult {
        ok: true,
        dry_run: true,
        repos: vec![checkpoints::CheckpointPruneRepoReport {
            repo_root: "/repo/hoxay".to_string(),
            scanned: 5,
            orphans: Vec::new(),
            deleted: None,
            errors: Vec::new(),
        }],
        unreachable: Vec::new(),
        totals: checkpoints::CheckpointPruneTotals {
            scanned: 5,
            orphans: 0,
            deleted: None,
            would_delete: Some(0),
            errors: 0,
        },
        error: None,
        auto_captures: None,
        generated_at: Some(GENERATED_AT_2.to_string()),
    }
}

fn default_delete(id: &str) -> checkpoints::CheckpointDeleteResult {
    checkpoints::CheckpointDeleteResult {
        id: id.to_string(),
        ref_: format!("refs/herdr-plugins/checkpoints/hoxay/{id}"),
        ref_existed: true,
        warnings: Vec::new(),
        auto_captures: None,
        generated_at: Some(GENERATED_AT_2.to_string()),
    }
}

/* ------------------------- call resolution ---------------------------- */

/// One `io.*` call spec resolved synchronously — the static mount's
/// stand-in for the fixture's `Promise` (which settles on the next
/// microtask; `pending` never settles).
#[derive(Clone, Debug)]
enum Res<T> {
    Loading,
    Failed(String),
    Ready(T),
}

/// A spec object is recognised by its `result`/`error`/`pending`
/// keys; anything else is a per-argument dispatch map (`"*"`
/// fallback).
fn is_call_spec(v: &Value) -> bool {
    v.get("result").is_some() || v.get("error").is_some() || v.get("pending").is_some()
}

/// `resolveSpec` — dispatch maps resolve `key` then `"*"`; call
/// specs pass through. Absent spec → `None` (the fallback result).
fn effective_spec(spec: Option<&Value>, dispatch_key: Option<&str>) -> Option<Value> {
    let spec = spec?;
    if is_call_spec(spec) {
        return Some(spec.clone());
    }
    let key = dispatch_key?;
    spec.get(key)
        .or_else(|| spec.get("*"))
        .cloned()
        .filter(|v| v.is_object())
}

/// `spec.error` → classified one-line text (`checkpointsErrorText`).
fn spec_error_text(err: &Value) -> String {
    let classified = classify_checkpoints_error(
        err.get("code").and_then(Value::as_str).unwrap_or(""),
        err.get("detail").and_then(Value::as_str).unwrap_or(""),
        err.get("fields"),
    );
    checkpoints_error_text(&classified)
}

/// `spec.error` → the classified error itself (restore dialogs keep
/// the structured value for `fields` extraction).
fn spec_classified(spec: &Value) -> Option<ClassifiedCheckpointsError> {
    let err = spec.get("error")?;
    Some(classify_checkpoints_error(
        err.get("code").and_then(Value::as_str).unwrap_or(""),
        err.get("detail").and_then(Value::as_str).unwrap_or(""),
        err.get("fields"),
    ))
}

/// Normalize a fixture `result` (the TS *parsed* shape) back into a
/// command document the `*_from_doc` parsers accept: inject
/// `command`, `ok:true` where the parser requires it, nest the
/// `plan` preview fields, map gc `protected_ids`→`protected`, and
/// flatten group-restore `error.fields` into sibling keys (the wire
/// shape the parser re-collects).
fn fixture_doc(command: &str, result: &Value) -> Value {
    let mut doc = result.clone();
    let Some(obj) = doc.as_object_mut() else {
        return doc;
    };
    obj.insert("command".to_string(), json!(command));
    match command {
        "create" | "delete" | "restore" => {
            obj.entry("ok".to_string()).or_insert(Value::Bool(true));
        }
        "plan" => {
            if !obj.contains_key("plan") {
                let plan = json!({
                    "files_to_change": obj.get("files_to_change").cloned().unwrap_or(Value::Null),
                    "untracked_to_delete": obj.get("untracked_to_delete").cloned().unwrap_or(Value::Null),
                    "already_matches": obj.get("already_matches").cloned().unwrap_or(Value::Null),
                });
                obj.insert("plan".to_string(), plan);
            }
        }
        "gc" => {
            if let Some(repos) = obj.get_mut("repos").and_then(Value::as_array_mut) {
                for repo in repos.iter_mut() {
                    if let Some(ro) = repo.as_object_mut() {
                        if let Some(v) = ro.remove("protected_ids") {
                            ro.insert("protected".to_string(), v);
                        }
                    }
                }
            }
        }
        "restore-group" => {
            if let Some(results) = obj.get_mut("results").and_then(Value::as_array_mut) {
                for item in results.iter_mut() {
                    if let Some(err) = item
                        .as_object_mut()
                        .and_then(|io| io.get_mut("error"))
                        .and_then(Value::as_object_mut)
                    {
                        if let Some(Value::Object(map)) = err.remove("fields") {
                            for (k, v) in map {
                                err.entry(k).or_insert(v);
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    doc
}

/// Resolve one `io.*` call into a domain value — absent spec is the
/// `fallback()` result, `pending` loads forever, `error` classifies,
/// `result ?? fallback()` parses through the real `*_from_doc`
/// (malformed → fallback like a parser miss).
fn run_call<T>(
    spec: Option<&Value>,
    command: &str,
    fallback: impl FnOnce() -> T,
    parse: fn(&Value) -> Option<T>,
) -> Res<T> {
    let Some(spec) = spec else {
        return Res::Ready(fallback());
    };
    if spec.get("pending").and_then(Value::as_bool) == Some(true) {
        return Res::Loading;
    }
    if let Some(err) = spec.get("error") {
        if err.is_object() {
            return Res::Failed(spec_error_text(err));
        }
    }
    match spec.get("result") {
        Some(v) if !v.is_null() => {
            let doc = fixture_doc(command, v);
            match parse(&doc) {
                Some(parsed) => Res::Ready(parsed),
                None => Res::Ready(fallback()),
            }
        }
        _ => Res::Ready(fallback()),
    }
}

/* ------------------------------ node helpers -------------------------- */

/// Section-label accumulator — `<section>` accessible names are the
/// DOM `textContent` concatenation; helpers push every painted run.
type Sink = RefCell<String>;

fn push(sn: &Sink, s: &str) {
    sn.borrow_mut().push_str(s);
}

/// Styled text run + optional sink push. `mono` maps to the mono
/// face; `nowrap` uses cpui's truncate (the only nowrap).
#[derive(Clone, Copy, Default)]
struct Tx {
    medium: bool,
    mono: bool,
    nowrap: bool,
    /// Web `text-center` block text — the run claims the container
    /// width so wrapping engages and each line centers.
    center: bool,
}

fn tx(ui: &mut Ui<'_>, sn: Option<&Sink>, s: &str, size: f32, color: cpui::Color, st: Tx) {
    if let Some(sn) = sn {
        push(sn, s);
    }
    let mut col = ui.column().min_h(type_line_height(size)).justify_center();
    if st.center {
        col = col.w_fill();
    }
    col.children(|ui| {
        let mut el = ui.text(s.to_string()).text_size(size).text_color(color);
        if st.medium {
            el = el.font_medium();
        }
        if st.mono {
            el = el.mono();
        }
        if st.nowrap {
            el = el.truncate();
        }
        if st.center {
            el = el.text_align(cpui::Align::Center).w_fill();
        }
        drop(el);
    });
}

/// Plain run, pushed to the section sink.
fn ptxt(ui: &mut Ui<'_>, sn: &Sink, s: &str, size: f32, color: cpui::Color) {
    tx(ui, Some(sn), s, size, color, Tx::default());
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Muted,
    Error,
    Warning,
}

impl Tone {
    fn color(self, cx: &MountCx) -> cpui::Color {
        let t = &cx.tokens;
        match self {
            Self::Muted => t.muted_foreground,
            Self::Error => t.destructive,
            Self::Warning => t.warning_foreground,
        }
    }
}

/// `SurfaceNote` — `text-xs` line in the tone color.
fn note(ui: &mut Ui<'_>, sn: Option<&Sink>, s: &str, tone: Tone, cx: &MountCx) {
    tx(ui, sn, s, 12.0, tone.color(cx), Tx::default());
}

/// `MutationFeedback` — error (destructive) wins over notice.
fn mutation_feedback(
    ui: &mut Ui<'_>,
    sn: Option<&Sink>,
    error: Option<&str>,
    notice: Option<&str>,
    cx: &MountCx,
) {
    if let Some(e) = error {
        note(ui, sn, e, Tone::Error, cx);
    } else if let Some(n) = notice {
        note(ui, sn, n, Tone::Muted, cx);
    }
}

/// `AutoCapturesNote` — the standalone drain-outcome note.
fn auto_note(ui: &mut Ui<'_>, sn: Option<&Sink>, report: Option<&AutoCapturesReport>, cx: &MountCx) {
    if let Some(text) = auto_captures_note(report) {
        note(ui, sn, &text, Tone::Muted, cx);
    }
}

/// `SurfaceEmpty` — centered title (+ optional muted desc); `py` is
/// the caller's `py-*` class in px (`py-6` → 24, `py-4` → 16).
fn surface_empty(ui: &mut Ui<'_>, sn: &Sink, title: &str, desc: Option<&str>, py: f32, cx: &MountCx) {
    push(sn, title);
    if let Some(d) = desc {
        push(sn, d);
    }
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .py(py)
        .items_center()
        .children(|ui| {
            // Web `SurfaceEmpty` inherits `text-center`.
            tx(
                ui,
                None,
                title,
                14.0,
                t.foreground,
                Tx {
                    medium: true,
                    center: true,
                    ..Tx::default()
                },
            );
            if let Some(d) = desc {
                tx(
                    ui,
                    None,
                    d,
                    12.0,
                    t.muted_foreground,
                    Tx {
                        center: true,
                        ..Tx::default()
                    },
                );
            }
        });
}

/// `SurfaceLoadingRows` — `role="status"` skeleton block; the
/// sr-only label text joins the section textContent.
fn loading_rows_n(ui: &mut Ui<'_>, sn: &Sink, label: &str, rows: u64, cx: &mut MountCx) {
    push(sn, label);
    super::surface::render_loading_rows(
        ui,
        &json!({ "label": label, "rows": rows }),
        &[],
        cx,
    );
}

/// `StatusBadge size="sm"` — status→variant map + sm chrome.
fn status_badge(ui: &mut Ui<'_>, sn: &Sink, status: &str, label: &str, cx: &MountCx) {
    push(sn, label);
    let t = &cx.tokens;
    let variant = match status {
        "ok" => "success",
        "info" => "info",
        "warning" => "warning",
        "error" => "error",
        _ => "outline",
    };
    // badge.rs variant_look (sm rung: h16 min-w16 px3 font10 r4).
    let tint = |c: cpui::Color| c.alpha(if cx.dark { 0.16 } else { 0.08 });
    let (bg, border, fg) = match variant {
        "success" => (Some(tint(t.success)), None, t.success_foreground),
        "info" => (Some(tint(t.info)), None, t.info_foreground),
        "warning" => (Some(tint(t.warning)), None, t.warning_foreground),
        "error" => (Some(tint(t.destructive)), None, t.destructive_foreground),
        _ => (
            Some(if cx.dark {
                t.input.alpha(0.32)
            } else {
                t.background
            }),
            Some(t.input),
            t.foreground,
        ),
    };
    let mut row = ui
        .row()
        .h(16.0)
        .min_w(16.0)
        .px(3.0)
        .gap(4.0)
        .rounded(4.0)
        .items_center()
        .justify_center();
    if let Some(bg) = bg {
        row = row.bg(bg);
    }
    if let Some(border) = border {
        row = row.border(1.0, border);
    }
    row.children(|ui| {
        tx(ui, None, label, 10.0, fg, Tx { medium: true, ..Tx::default() });
    });
}

/// `KindBadge` — plain `text-2xs text-muted-foreground` kind label.
fn kind_badge(ui: &mut Ui<'_>, sn: &Sink, kind: &str, cx: &MountCx) {
    let label = kind_label(kind);
    ptxt(ui, sn, &label, 11.0, cx.tokens.muted_foreground);
}

/// `pre` block — `rounded-md border bg-muted/40 p-2 font-mono
/// text-2xs` multi-line text (scroll clipping not reproduced).
fn pre_block(ui: &mut Ui<'_>, sn: &Sink, text: &str, cx: &MountCx) {
    push(sn, text);
    let t = &cx.tokens;
    ui.column()
        .w_fill()
        .rounded(RADIUS)
        .border(1.0, t.border)
        .bg(t.muted.alpha(0.4))
        .p(8.0)
        .children(|ui| {
            drop(
                ui.text(text.to_string())
                    .text_size(11.0)
                    .text_color(t.foreground)
                    .mono(),
            );
        });
}

/* ------------------------- interactive primitives --------------------- */

#[derive(Clone, Copy, PartialEq)]
enum BtnKind {
    Secondary,
    Ghost,
    Destructive,
}

#[derive(Clone, Copy, PartialEq)]
enum BtnSize {
    Xs,
    Sm,
    IconXs,
}

/// `Button` — T3 button chrome per size/variant with a full-size
/// semantic canvas (click + Space/Enter). `acc` is the accessible
/// name (aria-label wins over child text like the Web leg);
/// `sn` collects the visible text for section labels.
#[allow(clippy::too_many_arguments)]
fn btn(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: Option<&Sink>,
    label: &str,
    acc: &str,
    kind: BtnKind,
    size: BtnSize,
    disabled: bool,
    icon: Option<(IconName, f32)>,
    action: Option<CheckpointsAction>,
) {
    let t = cx.tokens;
    // button.rs size_spec rungs: xs h24 px7 font12 gap4, sm h28
    // px9 font14 gap6, icon-xs 24×24 square.
    let (h, px, font, gap) = match size {
        BtnSize::Xs => (24.0, 7.0, 12.0, 4.0),
        BtnSize::Sm => (28.0, 9.0, 14.0, 6.0),
        BtnSize::IconXs => (24.0, 0.0, 12.0, 0.0),
    };
    // Every Web `buttonVariants` variant carries the 1px `border`
    // (border-transparent for secondary/ghost), which occupies layout
    // in the border-box — mirror it with a clear border color.
    let clear = cpui::Color::hex(0x000000).alpha(0.0);
    let (bg, fg, border) = match kind {
        BtnKind::Secondary => (Some(t.secondary), t.secondary_foreground, clear),
        BtnKind::Ghost => (None, t.foreground, clear),
        BtnKind::Destructive => (Some(t.destructive), cpui::Color::hex(0xffffff), t.destructive),
    };
    if let Some(sn) = sn {
        push(sn, label);
    }
    let a11y = if acc.is_empty() { label } else { acc };
    ui.stack().disabled(disabled).children(|ui| {
        let mut row = ui
            .row()
            .h(h)
            .when(size == BtnSize::IconXs, |r| r.w(24.0))
            .rounded(RADIUS)
            .items_center()
            .justify_center()
            .gap(gap)
            .px(px);
        if let Some(bg) = bg {
            row = row.bg(bg);
        }
        row = row.border(1.0, border);
        row = row.hover(move |s| match kind {
            BtnKind::Ghost => s.bg(t.accent),
            BtnKind::Secondary => s.bg(t.secondary.alpha(0.9)),
            BtnKind::Destructive => s.bg(t.destructive.alpha(0.9)),
        });
        if disabled {
            row = row.opacity(0.64);
        }
        let (_, response) = row.children_with_response(|ui| {
            if let Some((name, sz)) = icon {
                paint_glyph(ui, cx, name, sz, fg);
            }
            if !label.is_empty() {
                tx(ui, None, label, font, fg, Tx { medium: true, ..Tx::default() });
            }
        });
        if !disabled && response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .rounded(RADIUS)
            .aria_role(Role::Button)
            .aria_label(a11y.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        let activated = !disabled
            && (canvas.clicked()
                || ui.key_pressed_on(&canvas, Key::Space)
                || ui.key_pressed_on(&canvas, Key::Enter));
        cx.events.push(format!("click:{a11y}"));
        if activated {
            if let Some(a) = action {
                let mut g = st.borrow_mut();
                a(&mut g);
            }
        }
    });
}

/// Painted lucide-class glyph — bumps `assets_icon` like the
/// registered glyph components.
fn paint_glyph(ui: &mut Ui<'_>, cx: &mut MountCx, name: IconName, size: f32, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    // `[&_svg]:-mx-0.5` inside `ui.button` — same canvas
    // shrink as refresh_icon et al.
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(
            name,
            cpui::Rect::new(1.0 + idx, 1.0, size - 2.0, size - 2.0),
            color,
        );
    });
}

/// `Switch size="sm"` — track + knob with `role="switch"`, the
/// hidden-checkbox `textbox` surrogate (Base UI renders one), and
/// the adjacent label text pushed to the section sink.
/// `switch_ctl` activation pair — the fixture state cell plus the
/// click action carried as one unit.
struct SwitchTarget<'a> {
    st: &'a Rc<RefCell<CheckpointsFixtureState>>,
    action: CheckpointsAction,
}

fn switch_ctl(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: &Sink,
    checked: bool,
    aria: &str,
    text: &str,
    target: SwitchTarget<'_>,
) {
    let SwitchTarget { st, action } = target;
    let t = cx.tokens;
    ui.row().items_center().gap(8.0).children(|ui| {
        ui.stack().children(|ui| {
            let stack = ui
                .row()
                .w(28.0)
                .h(16.0)
                .rounded(9999.0)
                .items_center()
                .when(checked, |r| r.bg(t.primary).justify_end())
                .when(!checked, |r| r.bg(t.input).justify_start());
            let (_, response) = stack.children_with_response(|ui| {
                ui.row()
                    .w(12.0)
                    .h(12.0)
                    .px(2.0)
                    .items_center()
                    .justify_start()
                    .children(|ui| {
                        ui.column()
                            .w(12.0)
                            .h(12.0)
                            .rounded(9999.0)
                            .bg(if checked {
                                t.primary_foreground
                            } else {
                                t.background
                            });
                    });
            });
            if response.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            let activated = response.clicked();
            cx.events.push(format!("click:{aria}"));
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .aria_role(Role::Switch)
                .aria_label(aria.to_string())
                .aria_value(if checked { "true" } else { "false" })
                .paint(|_| {});
            if activated {
                let mut g = st.borrow_mut();
                action(&mut g);
            }
        });
        ptxt(ui, sn, text, 12.0, t.muted_foreground);
    });
    // Base UI renders a visually-hidden checkbox input per switch —
    // parked at the window origin like `switch.rs`/the Web `sr-only`.
    ui.overlay(Place::At(0.0, 0.0))
        .children(|ui| hidden(ui, Role::TextInput, ""));
}

/// `Input size="sm"` bound to a fixture field — h-6.5 (26px), px-9,
/// text-sm (14px), rounded-lg; `font="mono"` is a recorded diff
/// (`ui.text_input` has no mono face). Returns `submitted()` so
/// callers can apply Enter-key filters. A real `ui.text_input` so
/// the `type` action edits it.
fn field_input(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    slot: &Field,
    placeholder: &str,
    aria: &str,
) -> bool {
    let t = cx.tokens;
    let mut theme = ui.theme();
    theme.control_height_sm = 26.0;
    theme.control_height = 26.0;
    theme.control_height_lg = 26.0;
    theme.font_size_sm = 14.0;
    theme.font_size = 14.0;
    theme.spacing = 9.0 / 1.25;
    theme.radius = RADIUS;
    theme.surface = t.background;
    theme.border = t.input;
    theme.border_strong = t.input;
    theme.muted_foreground = t.placeholder;
    theme.disabled_opacity = 0.64;
    // `with_theme`, not `set_theme`: `set_theme` routes through
    // `Context::resolve_theme`'s animated fade, leaving `ctx.theme`
    // blended toward the app theme so the widget paints the wrong
    // surface every frame (same fix as components/input.rs).
    ui.with_theme(theme, |ui| {
        let mut value = slot.borrow_mut();
        let submitted = ui
            .text_input(&mut value)
            .placeholder(placeholder)
            .aria_label(aria)
            .submitted();
        drop(value);
        submitted
    })
}

/// `Textarea` — real `ui.textarea` (multiline, `min-h-14` ≈ 56px)
/// so the `type` action edits it like the product.
fn area_input(ui: &mut Ui<'_>, cx: &mut MountCx, slot: &Field, placeholder: &str, aria: &str) {
    let t = cx.tokens;
    let mut theme = ui.theme();
    theme.font_size = 14.0;
    theme.control_height = 32.0;
    theme.radius = 6.0;
    theme.surface = t.background;
    theme.border = t.input;
    theme.border_strong = t.input;
    theme.muted_foreground = t.placeholder;
    theme.disabled_opacity = 0.64;
    ui.with_theme(theme, |ui| {
        let mut value = slot.borrow_mut();
        {
            let mut el = ui
                .textarea(&mut value)
                .placeholder(placeholder)
                .w_fill()
                .multiline(3);
            el = el.aria_label(aria);
            drop(el);
        }
        drop(value);
    });
}

/// `Label` — `text-2xs font-medium text-muted-foreground`.
fn label(ui: &mut Ui<'_>, sn: &Sink, s: &str, cx: &MountCx) {
    tx(
        ui,
        Some(sn),
        s,
        11.0,
        cx.tokens.muted_foreground,
        Tx { medium: true, ..Tx::default() },
    );
}

/// `Select` — closed-state trigger is not enough here: the fixture
/// drives real state, so the popup renders in-flow under the trigger
/// while `open_select` matches. Trigger chrome mirrors
/// `select.rs` (`min-h-6 px-2 py-1 text-2xs`, chevron); the combobox
/// name is the select's raw `value` (`sel`) while `display` is the
/// shown label — matching the Web leg's observed names. The root's
/// hidden `TextInput` surrogate is emitted per select.
#[allow(clippy::too_many_arguments)]
fn select_ctl(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: Option<&Sink>,
    id: SelectId,
    sel: &str,
    display: &str,
    options: &[(String, String)],
    width: Option<f32>,
    open: bool,
) {
    let t = cx.tokens;
    // Base UI Select renders a visually-hidden input per root.
    ui.overlay(Place::At(0.0, 0.0))
        .children(|ui| hidden(ui, Role::TextInput, ""));
    if let Some(sn) = sn {
        push(sn, display);
    }
    let list_label: String = options.iter().map(|(_, l)| l.clone()).collect();
    // Web leg: the combobox accessible name is the select's raw
    // `value` ("pane"/"discover"/"cp-0001"), not the displayed label.
    overlay_surface(ui, Role::ComboBox, sel, width.is_none(), false, |ui| {
        let mut row = ui
            .row()
            .min_h(24.0)
            .px(8.0)
            .py(4.0)
            .gap(6.0)
            .rounded(6.0)
            .border(1.0, t.input)
            .bg(t.background)
            .items_center()
            .justify_between();
        if let Some(w) = width {
            row = row.w(w);
        }
        let (_, response) = row.children_with_response(|ui| {
            ui.row().gap(6.0).items_center().min_w(0.0).children(|ui| {
                tx(ui, None, display, 11.0, t.foreground, Tx { nowrap: true, ..Tx::default() });
            });
            paint_glyph(ui, cx, IconName::ChevronDown, 14.0, t.muted_foreground);
        });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let activated = response.clicked();
        cx.events.push(format!("click:{display}"));
        if activated {
            let mut g = st.borrow_mut();
            g.open_select = if g.open_select == Some(id) { None } else { Some(id) };
        }
    });
    if !open {
        return;
    }
    // `SelectContent` popup — in-flow approximation (recorded
    // positioning diff): `min-w-32 rounded-md border bg-popover p-1`.
    overlay_surface(ui, Role::ListBox, &list_label, true, false, |ui| {
        ui.column()
            .w_fill()
            .min_w(128.0)
            .rounded(6.0)
            .border(1.0, t.border)
            .bg(t.popover)
            .p(4.0)
            .children(|ui| {
                for (opt_value, opt_label) in options {
                    let selected = opt_value.as_str() == sel;
                    let label = opt_label.clone();
                    let opt_value = opt_value.clone();
                    overlay_surface(ui, Role::ListBoxOption, &label, true, false, |ui| {
                        ui.stack().w_fill().children(|ui| {
                            let row = ui
                                .row()
                                .w_fill()
                                .px(8.0)
                                .py(6.0)
                                .gap(6.0)
                                .rounded(4.0)
                                .items_center();
                            let (_, response) = row.children_with_response(|ui| {
                                if selected {
                                    paint_glyph(ui, cx, IconName::Check, 14.0, t.muted_foreground);
                                }
                                tx(
                                    ui,
                                    None,
                                    &label,
                                    14.0,
                                    t.foreground,
                                    Tx { nowrap: true, ..Tx::default() },
                                );
                            });
                            if response.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            let activated = response.clicked();
                            cx.events.push(format!("click:{label}"));
                            ui.canvas(Sizing::FILL, Sizing::FILL)
                                .aria_role(Role::ListBoxOption)
                                .aria_label(label.clone())
                                .paint(|_| {});
                            if activated {
                                let mut g = st.borrow_mut();
                                g.open_select = None;
                                let action: CheckpointsAction = match id {
                                    SelectId::CreateTarget => Rc::new(move |g| {
                                        g.create.mode = if opt_value == "repo" {
                                            CreateMode::Repo
                                        } else {
                                            CreateMode::Pane
                                        };
                                    }),
                                    SelectId::SaveSet => Rc::new(move |g| {
                                        g.save.mode = match opt_value.as_str() {
                                            "repos" => SaveMode::Repos,
                                            "pane" => SaveMode::Pane,
                                            _ => SaveMode::Discover,
                                        };
                                    }),
                                    SelectId::DiffA => Rc::new(move |g| {
                                        g.diff.side_a = opt_value.clone();
                                    }),
                                    SelectId::DiffB => Rc::new(move |g| {
                                        g.diff.side_b = opt_value.clone();
                                    }),
                                    SelectId::Limit => Rc::new(move |g| {
                                        if let Ok(n) = opt_value.parse::<i64>() {
                                            if n > 0 {
                                                g.limit = n;
                                            }
                                        }
                                    }),
                                };
                                action(&mut g);
                            }
                        });
                    });
                }
            });
    });
}

/// `SurfaceDetailsSection` — `<section>` (role + textContent label)
/// with hairline+`pt-3` except `first`, `min-h-8` header row (h3
/// title+count heading, right-side actions), then the body. The
/// section label collects every descendant text run via the sink
/// during build.
fn details_section<A, B>(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    first: bool,
    title: &str,
    count: Option<i64>,
    actions: A,
    build: B,
) where
    A: FnOnce(&mut Ui<'_>, &mut MountCx),
    B: FnOnce(&mut Ui<'_>, &Sink, &mut MountCx),
{
    let sn = Sink::default();
    push(&sn, title);
    if let Some(n) = count {
        push(&sn, &n.to_string());
    }
    ui.column().w_fill().children(|ui| {
        if !first {
            ui.row().w_fill().h(1.0).bg(cx.tokens.border.alpha(0.6));
        }
        ui.column()
            .w_fill()
            .gap(8.0)
            .when(!first, |c| c.pt(12.0))
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .min_h(32.0)
                    .items_center()
                    .justify_between()
                    .gap(8.0)
                    .children(|ui| {
                        ui.row()
                            .items_baseline()
                            .gap(6.0)
                            .min_w(0.0)
                            .children(|ui| {
                                let hlabel = match count {
                                    Some(n) => format!("{title}{n}"),
                                    None => title.to_string(),
                                };
                                ui.stack().children(|ui| {
                                    ui.row()
                                        .items_baseline()
                                        .gap(6.0)
                                        .children(|ui| {
                                            tx(
                                                ui,
                                                None,
                                                title,
                                                11.0,
                                                cx.tokens.muted_foreground,
                                                Tx { medium: true, ..Tx::default() },
                                            );
                                            if let Some(n) = count {
                                                tx(
                                                    ui,
                                                    None,
                                                    &n.to_string(),
                                                    11.0,
                                                    cx.tokens.muted_foreground,
                                                    Tx::default(),
                                                );
                                            }
                                        });
                                    ui.canvas(Sizing::FILL, Sizing::FILL)
                                        .aria_role(Role::Heading)
                                        .aria_label(hlabel)
                                        .paint(|_| {});
                                });
                            });
                        ui.row()
                            .items_center()
                            .gap(4.0)
                            .children(|ui| {
                                actions(ui, cx);
                            });
                    });
                build(ui, &sn, cx);
            });
        let section_label = sn.borrow().clone();
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Section)
            .aria_label(section_label)
            .paint(|_| {});
    });
}

/// `SurfaceGroupHeader` — `h-8 px-1` row: medium title + count,
/// accessory right (`ml-auto` approximated by a `w_fill` spacer row).
/// Plain divs on the Web leg (no role).
fn group_header(ui: &mut Ui<'_>, sn: &Sink, title: &str, accessory: Option<&str>, cx: &MountCx) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .h(32.0)
        .px(4.0)
        .items_center()
        .gap(4.0)
        .children(|ui| {
            ptxt(ui, sn, title, 12.0, t.foreground);
            ui.row().w_fill().justify_end().gap(4.0).children(|ui| {
                if let Some(a) = accessory {
                    ptxt(ui, sn, a, 11.0, t.foreground);
                }
            });
        });
}

/* ------------------------------- create -------------------------------- */

/// `CreateForm` — target select + repo path/pane hint, label,
/// auto-capture switch, capture button + mutation feedback.
fn create_form(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: &Sink,
) {
    let t = cx.tokens;
    let (pane_id, can_create, mode, effective_mode, target_valid) = {
        let g = st.borrow();
        (
            g.pane_id.clone(),
            supports_mutation(g.cap.lookup(), "create").unwrap_or(false),
            g.create.mode,
            if g.pane_id.is_some() && g.create.mode == CreateMode::Pane {
                CreateMode::Pane
            } else {
                CreateMode::Repo
            },
            {
                let g2 = st.borrow();
                if g2.pane_id.is_some() && g2.create.mode == CreateMode::Pane {
                    true
                } else {
                    !g2.create.repo_path.borrow().trim().is_empty()
                }
            },
        )
    };
    let _ = mode;
    let busy = st.borrow().create.busy;
    let can_submit = can_create && !busy && target_valid;

    // `grid @md:grid-cols-2` — at the story container width the first
    // row is two columns (Target | repo field/note); Label and the
    // auto row span both (`@md:col-span-2`).
    ui.column().w_fill().gap(8.0).children(|ui| {
        ui.row().w_fill().items_end().gap(8.0).children(|ui| {
            // Target select.
            ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                label(ui, sn, "Target", cx);
                let value = match effective_mode {
                    CreateMode::Pane => format!("Focused pane ({})", pane_id.as_deref().unwrap_or("")),
                    CreateMode::Repo => "Repository path".to_string(),
                };
                let mut options: Vec<(String, String)> = Vec::new();
                if pane_id.is_some() {
                    options.push((
                        "pane".to_string(),
                        format!("Focused pane ({})", pane_id.as_deref().unwrap_or("")),
                    ));
                }
                options.push(("repo".to_string(), "Repository path".to_string()));
                let open = st.borrow().open_select == Some(SelectId::CreateTarget);
                let sel = match effective_mode {
                    CreateMode::Pane => "pane",
                    CreateMode::Repo => "repo",
                };
                select_ctl(
                    ui, cx, st, Some(sn), SelectId::CreateTarget,
                    sel, &value, &options, None, open,
                );
            });
            match effective_mode {
                CreateMode::Repo => {
                    ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                        label(ui, sn, "Repo path", cx);
                        let slot = st.borrow().create.repo_path.clone();
                        field_input(ui, cx, &slot, "path/inside/repo", "path/inside/repo");
                    });
                }
                CreateMode::Pane => {
                    ui.row().w_fill().min_w(0.0).items_end().children(|ui| {
                        ptxt(
                            ui,
                            sn,
                            "captures the work tree of the pane's repo",
                            12.0,
                            t.muted_foreground,
                        );
                    });
                }
            }
        });
        // Label (optional).
        ui.column().w_fill().gap(4.0).children(|ui| {
            label(ui, sn, "Label (optional)", cx);
            let slot = st.borrow().create.label.clone();
            field_input(ui, cx, &slot, "e.g. before refactor", "e.g. before refactor");
        });
        // Auto switch + description.
        {
            let checked = st.borrow().create.auto;
            let slot_st = st.clone();
            let auto_text = "Record as auto — marks the entry kind:\"auto\" for agent-detected work-unit boundaries. It only labels this capture; the plugin's agent-status hook captures work-units automatically regardless.";
            ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                switch_ctl(ui,cx,sn,checked,"Record as auto checkpoint",auto_text,
        SwitchTarget {
            st: &slot_st,
            action: Rc::new(|g: &mut CheckpointsFixtureState| {
                        g.create.auto = !g.create.auto;
                    }),
        });
            });
        }
    });

    // Button row + unsupported note.
    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
        btn(
            ui, cx, st, Some(sn),
            if busy { "Capturing…" } else { "Capture checkpoint" },
            "", BtnKind::Secondary, BtnSize::Xs, !can_submit, None,
            Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                let effective_repo = g.pane_id.is_some() && g.create.mode == CreateMode::Pane;
                let repo_path = g.create.repo_path.borrow().trim().to_string();
                let label = g.create.label.borrow().trim().to_string();
                let auto = g.create.auto;
                let st = &mut g.create;
                st.busy = false;
                st.error = None;
                st.notice = None;
                let spec = g.io.get("create").cloned();
                if let Some(spec) = spec.as_ref() {
                    if spec.get("pending").and_then(Value::as_bool) == Some(true) {
                        st.busy = true;
                        return;
                    }
                    if let Some(err) = spec.get("error") {
                        if err.is_object() {
                            st.error = Some(spec_error_text(err));
                            return;
                        }
                    }
                }
                let res = run_call(
                    spec.as_ref(), "create", default_create, checkpoint_create_from_doc,
                );
                match res {
                    Res::Loading => st.busy = true,
                    Res::Failed(e) => st.error = Some(e),
                    Res::Ready(result) => {
                        let warnings = if result.warnings.is_empty() {
                            String::new()
                        } else {
                            format!(" — {}", result.warnings.join("; "))
                        };
                        st.notice = Some(format!(
                            "checkpoint {} captured{}{}{}",
                            result.checkpoint.id,
                            if result.checkpoint.kind == "auto" { " (kind:auto)" } else { "" },
                            warnings,
                            describe_auto_captures(result.auto_captures.as_ref()),
                        ));
                        *g.create.label.borrow_mut() = String::new();
                        g.refresh_all();
                    }
                }
                let _ = (effective_repo, repo_path, label, auto);
            })),
        );
        if !can_create {
            ptxt(
                ui,
                sn,
                &format!("{UNSUPPORTED_TEXT} (create)"),
                11.0,
                t.muted_foreground,
            );
        }
    });

    let (error, notice) = {
        let g = st.borrow();
        (g.create.error.clone(), g.create.notice.clone())
    };
    mutation_feedback(ui, Some(sn), error.as_deref(), notice.as_deref(), cx);
}

/* ---------------------------- save group ------------------------------- */

/// `SaveGroupReport` — per-repo result list for a `save` payload —
/// partial stays visible.
fn save_group_report(ui: &mut Ui<'_>, sn: &Sink, result: &CheckpointSaveResult, cx: &MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(6.0)
        .rounded(RADIUS)
        .border(1.0, t.border.alpha(0.6))
        .bg(t.muted.alpha(0.3))
        .p(8.0)
        .children(|ui| {
            // Header row — `flex flex-wrap items-center gap-2`.
            ui.row().w_fill().flex_wrap().items_center().gap(8.0).children(|ui| {
                let header = if result.ok {
                    format!("saved {}/{} repos", result.succeeded, result.total)
                } else {
                    format!(
                        "partial save — {}/{} repos captured",
                        result.succeeded, result.total
                    )
                };
                push(sn, &header);
                tx(ui, None, &header, 12.0, t.foreground, Tx { medium: true, ..Tx::default() });
                if let Some(group) = &result.group {
                    tx(
                        ui, Some(sn), group, 11.0, t.muted_foreground,
                        Tx { mono: true, nowrap: true, ..Tx::default() },
                    );
                }
            });
            // Per-repo rows.
            for item in &result.results {
                ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                    match item {
                        checkpoints::CheckpointSaveRepoResult::Ok(ok) => {
                            let label = repo_label(&ok.repo_root);
                            // `min-w-0 flex-1 truncate font-mono`.
                            ui.row().w_fill().min_w(0.0).children(|ui| {
                                tx(
                                    ui, Some(sn), &label, 12.0, t.foreground,
                                    Tx { mono: true, nowrap: true, ..Tx::default() },
                                );
                            });
                            push(sn, &ok.checkpoint.id);
                            tx(
                                ui, None, &ok.checkpoint.id, 11.0, t.muted_foreground,
                                Tx { mono: true, nowrap: true, ..Tx::default() },
                            );
                            if ok.checkpoint.kind != "manual" {
                                kind_badge(ui, sn, &ok.checkpoint.kind, cx);
                            }
                        }
                        checkpoints::CheckpointSaveRepoResult::Fail(fail) => {
                            let label = repo_label(&fail.repo_root);
                            ui.row().w_fill().min_w(0.0).children(|ui| {
                                tx(
                                    ui, Some(sn), &label, 12.0, t.foreground,
                                    Tx { mono: true, nowrap: true, ..Tx::default() },
                                );
                            });
                            let text = format!(
                                "{} — {}",
                                plugin_error_label(&fail.kind),
                                fail.message
                            );
                            note(ui, Some(sn), &text, Tone::Error, cx);
                        }
                    }
                });
            }
            if !result.skipped_panes.is_empty() {
                let text = format!(
                    "skipped panes (not repos): {}",
                    result
                        .skipped_panes
                        .iter()
                        .map(|p| format!("{} ({})", p.pane_id, p.reason))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                note(ui, Some(sn), &text, Tone::Muted, cx);
            }
            if let Some(err) = &result.error {
                let text = format!(
                    "{} — {}",
                    plugin_error_label(&err.kind),
                    err.message
                );
                note(ui, Some(sn), &text, Tone::Warning, cx);
            }
            auto_note(ui, Some(sn), result.auto_captures.as_ref(), cx);
        });
}

/// `SaveGroupForm` — repo-set select (discover/pane/repos) +
/// textarea/list + label + save button + report.
fn save_group_form(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: &Sink,
) {
    let t = cx.tokens;
    let (pane_id, can_save, effective_mode, target_valid, busy) = {
        let g = st.borrow();
        let effective = match g.save.mode {
            SaveMode::Pane if g.pane_id.is_none() => SaveMode::Discover,
            m => m,
        };
        let repos = g
            .save
            .repos_text
            .borrow()
            .split('\n')
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .count();
        (
            g.pane_id.clone(),
            supports_mutation(g.cap.lookup(), "save").unwrap_or(false),
            effective,
            effective != SaveMode::Repos || repos > 0,
            g.save.busy,
        )
    };
    let can_submit = can_save && !busy && target_valid;

    // `grid @md:grid-cols-2` — Repo set | repo field/note on the first
    // row; the Label field spans both columns.
    ui.column().w_fill().gap(8.0).children(|ui| {
        ui.row().w_fill().items_end().gap(8.0).children(|ui| {
            // Repo set select.
            ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                label(ui, sn, "Repo set", cx);
                let value = match effective_mode {
                    SaveMode::Discover => "All session repos (live discovery)".to_string(),
                    SaveMode::Pane => format!("Focused pane ({})", pane_id.as_deref().unwrap_or("")),
                    SaveMode::Repos => "Repository list".to_string(),
                };
                let mut options = vec![(
                    "discover".to_string(),
                    "All session repos (live discovery)".to_string(),
                )];
                if pane_id.is_some() {
                    options.push((
                        "pane".to_string(),
                        format!("Focused pane ({})", pane_id.as_deref().unwrap_or("")),
                    ));
                }
                options.push(("repos".to_string(), "Repository list".to_string()));
                let open = st.borrow().open_select == Some(SelectId::SaveSet);
                let sel = match effective_mode {
                    SaveMode::Discover => "discover",
                    SaveMode::Pane => "pane",
                    SaveMode::Repos => "repos",
                };
                select_ctl(
                    ui, cx, st, Some(sn), SelectId::SaveSet,
                    sel, &value, &options, None, open,
                );
            });
            match effective_mode {
                SaveMode::Repos => {
                    ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                        label(ui, sn, "Repo paths (one per line)", cx);
                        let slot = st.borrow().save.repos_text.clone();
                        area_input(ui, cx, &slot, "path/to/repo-a\npath/to/repo-b", "Save group repository paths");
                    });
                }
                SaveMode::Pane => {
                    ui.row().w_fill().min_w(0.0).items_end().children(|ui| {
                        ptxt(
                            ui,
                            sn,
                            "captures the work tree of the pane's repo only",
                            12.0,
                            t.muted_foreground,
                        );
                    });
                }
                SaveMode::Discover => {
                    ui.row().w_fill().min_w(0.0).items_end().children(|ui| {
                        ptxt(
                            ui,
                            sn,
                            "captures every repo resolved from live pane cwds; non-repo cwds are reported as skipped",
                            12.0,
                            t.muted_foreground,
                        );
                    });
                }
            }
        });
        // Label.
        ui.column().w_fill().gap(4.0).children(|ui| {
            label(ui, sn, "Label (optional — applied to every captured entry)", cx);
            let slot = st.borrow().save.label.clone();
            field_input(ui, cx, &slot, "e.g. release prep", "e.g. release prep");
        });
    });

    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
        btn(
            ui, cx, st, Some(sn),
            if busy { "Saving…" } else { "Save group" },
            "", BtnKind::Secondary, BtnSize::Xs, !can_submit, None,
            Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                let label = g.save.label.borrow().trim().to_string();
                let st = &mut g.save;
                st.busy = false;
                st.error = None;
                st.result = None;
                let spec = g.io.get("save").cloned();
                if let Some(spec) = spec.as_ref() {
                    if spec.get("pending").and_then(Value::as_bool) == Some(true) {
                        st.busy = true;
                        return;
                    }
                    if let Some(err) = spec.get("error") {
                        if err.is_object() {
                            st.error = Some(spec_error_text(err));
                            return;
                        }
                    }
                }
                let res = run_call(
                    spec.as_ref(), "save", default_save, checkpoint_save_from_doc,
                );
                match res {
                    Res::Loading => st.busy = true,
                    Res::Failed(e) => st.error = Some(e),
                    Res::Ready(result) => {
                        g.save.result = Some(result);
                        g.refresh_all();
                    }
                }
                let _ = label;
            })),
        );
        if !can_save {
            ptxt(
                ui,
                sn,
                &format!("{UNSUPPORTED_TEXT} (save)"),
                11.0,
                t.muted_foreground,
            );
        }
    });

    let (error, result) = {
        let g = st.borrow();
        (g.save.error.clone(), g.save.result.clone())
    };
    mutation_feedback(ui, Some(sn), error.as_deref(), None, cx);
    if let Some(result) = &result {
        save_group_report(ui, sn, result, cx);
    }
}

/* ------------------------------- list ---------------------------------- */

/// `CheckpointList` — selectable entry rows (title + repo·time·
/// branch, group/kind/submodules badges) + truncation note.
fn checkpoint_list(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: &Sink,
    result: &CheckpointsListResult,
) {
    let t = cx.tokens;
    let selected_id = st.borrow().selected_id.clone();
    ui.column().w_fill().max_h(288.0).gap(2.0).children(|ui| {
        for entry in &result.checkpoints {
            let selected = Some(&entry.id) == selected_id.as_ref();
            let title = checkpoint_title(entry);
            let meta = format!(
                "{} · {}{}",
                repo_label(&entry.repo_root),
                format_time(Some(&entry.created_at)),
                entry.branch.as_deref().map(|b| format!(" · {b}")).unwrap_or_default()
            );
            // Accessible name = the row's DOM textContent.
            let mut acc = title.clone();
            acc.push_str(&meta);
            if let Some(g) = &entry.group_id {
                acc.push_str(g);
            }
            if entry.kind != "manual" {
                acc.push_str(&kind_label(&entry.kind));
            }
            if !entry.submodules.is_empty() {
                acc.push_str("submodules");
            }
            let entry_id = entry.id.clone();
            // Composite row button — `bg-accent` when selected.
            ui.stack().w_fill().min_w(0.0).children(|ui| {
                let row = ui
                    .row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .gap(8.0)
                    .rounded(2.0)
                    .px(6.0)
                    .py(6.0)
                    .when(selected, |r| r.bg(t.accent));
                let (_, response) = row.children_with_response(|ui| {
                    // `min-w-0 flex-1` title block.
                    ui.column().w_fill().min_w(0.0).children(|ui| {
                        tx(
                            ui, Some(sn), &title, 12.0, t.foreground,
                            Tx { medium: true, nowrap: true, ..Tx::default() },
                        );
                        tx(
                            ui, Some(sn), &meta, 11.0, t.muted_foreground,
                            Tx { mono: true, nowrap: true, ..Tx::default() },
                        );
                    });
                    if let Some(gid) = &entry.group_id {
                        tx(
                            ui, Some(sn), gid, 11.0, t.muted_foreground,
                            Tx { mono: true, nowrap: true, ..Tx::default() },
                        );
                    }
                    // manual is the default provenance — badge only
                    // non-default kinds to keep rows quiet.
                    if entry.kind != "manual" {
                        kind_badge(ui, sn, &entry.kind, cx);
                    }
                    if !entry.submodules.is_empty() {
                        ptxt(ui, sn, "submodules", 11.0, t.muted_foreground);
                    }
                });
                if response.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                let activated = response.clicked();
                cx.events.push(format!("click:{acc}"));
                ui.canvas(Sizing::FILL, Sizing::FILL)
                    .aria_role(Role::Button)
                    .aria_label(acc.clone())
                    .paint(|_| {});
                if activated {
                    let mut g = st.borrow_mut();
                    g.selected_id = if g.selected_id.as_deref() == Some(entry_id.as_str()) {
                        None
                    } else {
                        Some(entry_id.clone())
                    };
                }
            });
        }
        if result.truncated {
            let text = format!(
                "showing {} of {} — raise the limit or narrow the repo filter",
                result.count, result.total
            );
            note(ui, Some(sn), &text, Tone::Muted, cx);
        }
    });
}

/* ------------------------------- restore -------------------------------- */

/// `PlanPreview` — read-only `plan` preview shown before any restore.
fn plan_preview(ui: &mut Ui<'_>, sn: &Sink, plan: &CheckpointPlanResult, cx: &MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        ui.row().w_fill().flex_wrap().items_center().gap(8.0).children(|ui| {
            ptxt(ui, sn, "files to change:", 12.0, t.muted_foreground);
            let v = plan.files_to_change.to_string();
            push(sn, &v);
            tx(ui, None, &v, 12.0, t.foreground, Tx { mono: true, nowrap: true, ..Tx::default() });
            ptxt(ui, sn, "untracked to delete:", 12.0, t.muted_foreground);
            let v = plan.untracked_to_delete.to_string();
            push(sn, &v);
            tx(ui, None, &v, 12.0, t.foreground, Tx { mono: true, nowrap: true, ..Tx::default() });
            if plan.already_matches {
                status_badge(ui, sn, "neutral", "already matches", cx);
            }
            if let Some(r) = &plan.ref_ {
                if !r.exists {
                    status_badge(ui, sn, "warning", "ref missing — planning recorded commit", cx);
                }
            }
        });
        if plan.untracked_to_delete > 0 {
            let n = plan.untracked_to_delete;
            let plural = if n == 1 { "" } else { "s" };
            // `N untracked file(s) will be permanently deleted by
            // restore (git clean -fd) — this cannot be undone.` with
            // "permanently deleted" font-medium.
            let full = format!(
                "{n} untracked file{plural} will be permanently deleted by restore (git clean -fd) — this cannot be undone."
            );
            push(sn, &full);
            ui.row().w_fill().flex_wrap().items_center().gap(0.0).children(|ui| {
                tx(
                    ui, None,
                    &format!("{n} untracked file{plural} will be "),
                    12.0, t.warning_foreground, Tx::default(),
                );
                tx(
                    ui, None, "permanently deleted", 12.0, t.warning_foreground,
                    Tx { medium: true, ..Tx::default() },
                );
                tx(
                    ui, None,
                    " by restore (git clean -fd) — this cannot be undone.",
                    12.0, t.warning_foreground, Tx::default(),
                );
            });
        }
        for warning in &plan.warnings {
            note(ui, Some(sn), warning, Tone::Muted, cx);
        }
    });
}

/* ------------------------------ dialog chrome --------------------------- */

/// Painted ghost close glyph — `dialog.rs`'s `close_glyph`
/// (32px hit area, `Close` icon, non-interactive paint-only).
fn close_glyph(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(32.0, 32.0)
        .rounded(6.0)
        .aria_role(Role::Button)
        .aria_label("Close".to_string())
        .paint(move |p| {
            if suppressed {
                return;
            }
            p.icon(IconName::Close, cpui::Rect::new(8.0, 8.0, 24.0, 24.0), color);
        });
}

/// `DialogContent` chrome — `Place::Fill` backdrop + centered glass
/// panel (`dialog.rs render_popup`), with interactive children
/// instead of manifest nodes. `width` is the `max-w-*` rung.
fn dialog_shell(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    width: f32,
    title: &str,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    let t = cx.tokens;
    let alpha = if cx.dark { 0.64 } else { 0.60 };
    ui.overlay(Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            ui.column().w_fill().h_fill().bg(t.background.alpha(alpha));
            ui.column()
                .w_fill()
                .h_fill()
                .items_center()
                .justify_center()
                .p(16.0)
                .children(|ui| {
                    overlay_surface(ui, Role::Dialog, title, false, false, |ui| {
                        ui.column()
                            .w(width)
                            .max_w(width)
                            .rounded(16.0)
                            .border(1.0, t.border)
                            .bg(t.popover)
                            .children(|ui| {
                                ui.stack().w_fill().children(|ui| {
                                    ui.column().w_fill().children(|ui| {
                                        build(ui, cx);
                                    });
                                    ui.row().w_fill().justify_end().children(|ui| {
                                        ui.column().pr(8.0).pt(8.0).children(|ui| {
                                            close_glyph(ui, cx);
                                        });
                                    });
                                });
                            });
                    });
                });
        });
    });
}

/// `DialogHeader` — `flex-col gap-2 p-6`: title (Role::Heading,
/// 20px semibold) + description parts (mono flag per segment).
/// Web drops bottom padding to `pb-3` when a `dialog-panel` sibling
/// exists (`in-[[data-slot=dialog-popup]:has([data-slot=dialog-panel])]:pb-3`).
fn dialog_header(
    ui: &mut Ui<'_>,
    cx: &MountCx,
    title: &str,
    desc: &[(String, bool)],
    has_panel: bool,
) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(8.0)
        .px(24.0)
        .pt(24.0)
        .pb(if has_panel { 12.0 } else { 24.0 })
        .children(|ui| {
        let hlabel = title.to_string();
        overlay_surface(ui, Role::Heading, &hlabel, true, false, |ui| {
            drop(
                ui.text(title.to_string())
                    .text_size(20.0)
                    .font_semibold()
                    .text_color(t.foreground),
            );
        });
        ui.row().w_fill().flex_wrap().items_center().gap(0.0).children(|ui| {
            for (text, mono) in desc {
                drop(
                    ui.text(text.clone())
                        .text_size(14.0)
                        .text_color(t.muted_foreground)
                        .when(*mono, |el| el.mono()),
                );
            }
        });
    });
}

/// `DialogPanel` — scroll-area body `p-6 space-y-4` → column gap-16.
/// Web overrides `pt-1` when a `dialog-header` sibling exists and `pb-1`
/// only when the footer lacks `border-t`; every current call site has a
/// bordered footer, so bottom stays 24.
fn dialog_panel<A>(ui: &mut Ui<'_>, cx: &mut MountCx, build: A)
where
    A: FnOnce(&mut Ui<'_>, &mut MountCx),
{
    ui.column()
        .w_fill()
        .gap(16.0)
        .px(24.0)
        .pt(4.0)
        .pb(24.0)
        .children(|ui| {
            build(ui, cx);
        });
}

/// `DialogFooter` — `border-t bg-muted/72 py-4 px-6` + row
/// `justify-end gap-2`.
fn dialog_footer(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    let t = cx.tokens;
    ui.column().w_fill().children(|ui| {
        ui.column().w_fill().h(1.0).bg(t.border);
        ui.row()
            .w_fill()
            .px(24.0)
            .py(16.0)
            .justify_end()
            .gap(8.0)
            .bg(t.muted.alpha(0.72))
            .children(|ui| {
                build(ui, cx);
            });
    });
}

/* ---------------------------- restore dialog ---------------------------- */

/// Classified plugin/unavailable failure text shared by the restore
/// dialogs (`failure.kind === "plugin" ? label — detail :
/// checkpointsErrorText`).
fn failure_text(failure: &ClassifiedCheckpointsError) -> String {
    match failure {
        ClassifiedCheckpointsError::Plugin { code, detail, .. } => {
            let label = plugin_error_label(code);
            if detail.is_empty() {
                label
            } else {
                format!("{label} — {detail}")
            }
        }
        ClassifiedCheckpointsError::Unavailable { .. } => {
            checkpoints_error_text(failure)
        }
    }
}

/// `RestoreDialog` — plan preview + repo override + gated restore +
/// failure/result blocks.
fn restore_dialog(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<CheckpointsFixtureState>>) {
    // Snapshot what the dialog needs (entry, plan spec, state).
    let (entry, busy, result_some, failure, repo_override_slot) = {
        let g = st.borrow();
        let Some(d) = &g.restore_dialog else { return };
        (
            d.entry.clone(),
            d.busy,
            d.result.is_some(),
            d.failure.clone(),
            d.repo_override.clone(),
        )
    };
    let title_text = checkpoint_title(&entry);
    let desc: Vec<(String, bool)> = vec![
        ("Restores the worktree and index of ".to_string(), false),
        (entry.repo_root.clone(), true),
        (" to checkpoint ".to_string(), false),
        (title_text.clone(), true),
        (
            ". A pre-restore checkpoint is always captured first as the recovery path; untracked files absent from the checkpoint are permanently deleted."
                .to_string(),
            false,
        ),
    ];

    // Plan resolution — dispatch on the checkpoint id like the TS
    // `fetchCheckpointPlan` (repo override does not change the key).
    let plan_res = {
        let g = st.borrow();
        let spec = effective_spec(g.io.get("plan"), Some(&entry.id));
        run_call(spec.as_ref(), "plan", || default_plan(&entry), checkpoint_plan_from_doc)
    };
    let plan_loading = matches!(plan_res, Res::Loading);
    let plan_ready = matches!(plan_res, Res::Ready(_));

    dialog_shell(ui, cx, 512.0, "Restore checkpoint?", |ui, cx| {
        let sn = Sink::default();
        let sn = &sn;
        dialog_header(ui, cx, "Restore checkpoint?", &desc, true);
        dialog_panel(ui, cx, |ui, cx| {
            ui.column().w_fill().gap(12.0).children(|ui| {
                // Target worktree override.
                ui.column().w_fill().gap(4.0).children(|ui| {
                    label(
                        ui, sn,
                        "Target worktree (optional — defaults to the checkpoint's repo root; another worktree of the same repository only)",
                        cx,
                    );
                    field_input(ui, cx, &repo_override_slot, &entry.repo_root, &entry.repo_root);
                });
                // Refresh preview.
                ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                    btn(
                        ui, cx, st, Some(sn),
                        if plan_loading { "Previewing…" } else { "Refresh preview" },
                        "", BtnKind::Ghost, BtnSize::Xs, plan_loading || busy, None, None,
                    );
                });
                // Plan area.
                match &plan_res {
                    Res::Loading => loading_rows_n(ui, sn, "Computing restore preview", 3, cx),
                    Res::Failed(e) => {
                        note(ui, Some(sn), &format!("preview unavailable: {e}"), Tone::Error, cx)
                    }
                    Res::Ready(plan) => {
                        plan_preview(ui, sn, plan, cx);
                        auto_note(ui, Some(sn), plan.auto_captures.as_ref(), cx);
                    }
                }

                // Failure block.
                if let Some(failure) = &failure {
                    let failure_code = match failure {
                        ClassifiedCheckpointsError::Plugin { code, .. } => Some(code.clone()),
                        _ => None,
                    };
                    let sharing_panes = error_field_strings(failure, "panes");
                    let pre_restore_id = error_field_string(failure, "pre_restore_checkpoint_id");
                    let can_force = failure_code
                        .as_deref()
                        .map(group_force_kind)
                        .unwrap_or(false);
                    ui.column()
                        .w_fill()
                        .gap(6.0)
                        .rounded(RADIUS)
                        .border(1.0, cx.tokens.destructive.alpha(0.4))
                        .p(8.0)
                        .children(|ui| {
                            let text = failure_text(failure);
                            note(ui, Some(sn), &text, Tone::Error, cx);
                            if !sharing_panes.is_empty() {
                                let text = format!("sharing panes: {}", sharing_panes.join(", "));
                                note(ui, Some(sn), &text, Tone::Muted, cx);
                            }
                            if let Some(pid) = pre_restore_id.clone() {
                                ui.column().w_fill().gap(6.0).children(|ui| {
                                    let text = format!(
                                        "A pre-restore checkpoint {pid} was captured before the failure — restore it to recover the previous state."
                                    );
                                    note(ui, Some(sn), &text, Tone::Muted, cx);
                                    ui.row().w_fill().children(|ui| {
                                        btn(
                                            ui, cx, st, Some(sn), "Open pre-restore checkpoint",
                                            "", BtnKind::Secondary, BtnSize::Xs, false, None,
                                            Some(Rc::new(move |g: &mut CheckpointsFixtureState| {
                                                g.refresh_all();
                                                g.selected_id = Some(pid.clone());
                                                g.restore_dialog = None;
                                            })),
                                        );
                                    });
                                });
                            }
                            if can_force {
                                ui.column().w_fill().gap(6.0).children(|ui| {
                                    note(
                                        ui, Some(sn),
                                        "Forcing bypasses the shared-worktree isolation check — other panes may be editing this worktree right now.",
                                        Tone::Warning, cx,
                                    );
                                    ui.row().w_fill().children(|ui| {
                                        btn(
                                            ui, cx, st, Some(sn),
                                            if busy { "Restoring…" } else { "Force restore anyway" },
                                            "", BtnKind::Destructive, BtnSize::Xs, busy, None,
                                            Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                                                run_restore(g, true);
                                            })),
                                        );
                                    });
                                });
                            }
                        });
                }

                // Result block.
                let result = {
                    let g = st.borrow();
                    g.restore_dialog.as_ref().and_then(|d| d.result.clone())
                };
                if let Some(res) = &result {
                    let t = cx.tokens;
                    ui.column()
                        .w_fill()
                        .gap(6.0)
                        .rounded(RADIUS)
                        .border(1.0, t.border.alpha(0.6))
                        .bg(t.muted.alpha(0.3))
                        .p(8.0)
                        .children(|ui| {
                            ui.column().w_fill().gap(2.0).children(|ui| {
                                let line = format!(
                                    "restored commit {}",
                                    res.restored_commit.as_deref().unwrap_or("—")
                                );
                                push(sn, &line);
                                tx(ui, None, &line, 12.0, t.foreground, Tx::default());
                                // The commit is font-mono in the Web leg —
                                // approximated inside the same line.
                                let iso = res
                                    .isolation
                                    .as_deref()
                                    .map(isolation_label)
                                    .unwrap_or_else(|| "—".to_string());
                                let mut line = format!("isolation: {iso}");
                                if !res.sharing_panes.is_empty() {
                                    line.push_str(&format!(" (sharing: {})", res.sharing_panes.join(", ")));
                                }
                                push(sn, &line);
                                tx(ui, None, &line, 12.0, t.foreground, Tx::default());
                                let line = format!(
                                    "clean passes: {}",
                                    res.clean_passes.map(|n| n.to_string()).unwrap_or_else(|| "—".to_string())
                                );
                                push(sn, &line);
                                tx(ui, None, &line, 12.0, t.foreground, Tx::default());
                                if let Some(pre) = &res.pre_restore {
                                    let line = format!("pre-restore checkpoint {} ", pre.id);
                                    push(sn, &line);
                                    tx(ui, None, &line, 12.0, t.foreground, Tx::default());
                                    push(sn, &pre.commit);
                                    tx(
                                        ui, None, &pre.commit, 12.0,
                                        t.muted_foreground,
                                        Tx { mono: true, nowrap: true, ..Tx::default() },
                                    );
                                    if let Some(label) = &pre.label {
                                        let line = format!(" ({label})");
                                        push(sn, &line);
                                        tx(ui, None, &line, 12.0, t.foreground, Tx::default());
                                    }
                                }
                            });
                            for warning in &res.warnings {
                                note(ui, Some(sn), warning, Tone::Muted, cx);
                            }
                            auto_note(ui, Some(sn), res.auto_captures.as_ref(), cx);
                        });
                }
            });
        });
        dialog_footer(ui, cx, |ui, cx| {
            btn(
                ui, cx, st, None,
                if result_some { "Done" } else { "Cancel" },
                "", BtnKind::Ghost, BtnSize::Sm, false, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                    let had_result = g
                        .restore_dialog
                        .as_ref()
                        .map(|d| d.result.is_some())
                        .unwrap_or(false);
                    g.restore_dialog = None;
                    if had_result {
                        g.refresh_all();
                    }
                })),
            );
            if !result_some {
                btn(
                    ui, cx, st, None,
                    if busy { "Restoring…" } else { "Restore" },
                    "", BtnKind::Destructive, BtnSize::Sm,
                    busy || !plan_ready, None,
                    Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                        run_restore(g, false);
                    })),
                );
            }
        });
    });
}

/// `runRestore` — resolve the `restore` spec synchronously.
fn run_restore(g: &mut CheckpointsFixtureState, force: bool) {
    let _ = force; // forwarded to the bridge args upstream; the fixture spec is force-agnostic
    let Some(dlg) = g.restore_dialog.as_mut() else { return };
    dlg.busy = true;
    dlg.failure = None;
    let spec = g.io.get("restore").cloned();
    let entry_id = dlg.entry.id.clone();
    if let Some(spec) = spec.as_ref() {
        if spec.get("pending").and_then(Value::as_bool) == Some(true) {
            return; // busy stays true forever
        }
        if spec.get("error").map(Value::is_object).unwrap_or(false) {
            dlg.failure = spec_classified(spec);
            dlg.busy = false;
            return;
        }
    }
    let res = run_call(
        spec.as_ref(),
        "restore",
        || default_restore(&entry_id),
        checkpoint_restore_from_doc,
    );
    match res {
        Res::Loading => {}
        Res::Failed(e) => {
            // A fetch-style error string still lands as a classified
            // plugin error so the failure block renders.
            dlg.failure = Some(ClassifiedCheckpointsError::Plugin {
                code: "plugin_error".to_string(),
                detail: e,
                fields: None,
            });
            dlg.busy = false;
        }
        Res::Ready(result) => {
            dlg.result = Some(result);
            dlg.busy = false;
        }
    }
}

/* --------------------------- restore group ------------------------------ */

/// `RestoreGroupDialog` — per-repo group restore with partial
/// results, `--force` retry gate and pre-restore recovery notes.
fn restore_group_dialog(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<CheckpointsFixtureState>>) {
    let (group_id, members, busy, result, failure) = {
        let g = st.borrow();
        let Some(sel) = &g.restore_group else { return };
        (
            sel.group_id.clone(),
            sel.members.clone(),
            sel.busy,
            sel.result.clone(),
            sel.failure.clone(),
        )
    };
    let member_repos: Vec<String> = {
        let mut seen = HashSet::new();
        members
            .iter()
            .map(|m| m.repo_root.clone())
            .filter(|r| seen.insert(r.clone()))
            .collect()
    };
    let can_force = result
        .as_ref()
        .map(|r| group_restore_can_force(&r.results))
        .unwrap_or(false);
    let suffix = if members.is_empty() {
        String::new()
    } else {
        format!(" ({} visible in the current list)", members.len())
    };
    let desc: Vec<(String, bool)> = vec![
        ("Restores every checkpoint recorded under group ".to_string(), false),
        (group_id.clone(), true),
        (
            " — one repo at a time, each through the full restore pipeline. A pre-restore checkpoint is captured per repo before any mutation; untracked files absent from each checkpoint are permanently deleted. The plugin restores all state entries under this group id"
                .to_string(),
            false,
        ),
        (suffix, false),
        (".".to_string(), false),
    ];
    let result_some = result.is_some();

    dialog_shell(ui, cx, 512.0, "Restore checkpoint group?", |ui, cx| {
        let sn = Sink::default();
        let sn = &sn;
        dialog_header(ui, cx, "Restore checkpoint group?", &desc, true);
        dialog_panel(ui, cx, |ui, cx| {
            ui.column().w_fill().gap(12.0).children(|ui| {
                // Member repos.
                if !member_repos.is_empty() {
                    ui.column().w_fill().gap(4.0).children(|ui| {
                        group_header(ui, sn, "Member repos", None, cx);
                        for root in &member_repos {
                            tx(
                                ui, Some(sn), root, 11.0, cx.tokens.foreground,
                                Tx { mono: true, nowrap: true, ..Tx::default() },
                            );
                        }
                    });
                }
                // Failure.
                if let Some(failure) = &failure {
                    note(ui, Some(sn), &failure_text(failure), Tone::Error, cx);
                }
                // Result.
                if let Some(res) = &result {
                    let t = cx.tokens;
                    ui.column().w_fill().gap(6.0).children(|ui| {
                        let header = if res.ok {
                            format!("restored {}/{} repos", res.succeeded, res.total)
                        } else {
                            format!(
                                "partial restore — {}/{} repos restored",
                                res.succeeded, res.total
                            )
                        };
                        push(sn, &header);
                        tx(
                            ui, None, &header, 12.0,
                            if res.ok { t.muted_foreground } else { t.warning_foreground },
                            Tx { medium: true, ..Tx::default() },
                        );
                        for item in &res.results {
                            match item {
                                GroupMember::Ok(ok) => {
                                    ui.column()
                                        .w_fill()
                                        .gap(2.0)
                                        .rounded(RADIUS)
                                        .border(1.0, t.border.alpha(0.6))
                                        .bg(t.muted.alpha(0.3))
                                        .p(8.0)
                                        .children(|ui| {
                                            ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                                                let label = repo_label(&ok.repo_root);
                                                ui.row().w_fill().min_w(0.0).children(|ui| {
                                                    tx(
                                                        ui, Some(sn), &label, 12.0, t.foreground,
                                                        Tx { mono: true, nowrap: true, ..Tx::default() },
                                                    );
                                                });
                                                push(sn, &ok.id);
                                                tx(
                                                    ui, None, &ok.id, 11.0, t.muted_foreground,
                                                    Tx { mono: true, nowrap: true, ..Tx::default() },
                                                );
                                                status_badge(ui, sn, "ok", "restored", cx);
                                            });
                                            // `commit X · isolation: Y · pre-restore Z`
                                            let line = format!(
                                                "commit {}",
                                                ok.restored_commit.as_deref().unwrap_or("—")
                                            );
                                            push(sn, &line);
                                            tx(ui, None, &line, 12.0, t.muted_foreground, Tx::default());
                                            if let Some(iso) = &ok.isolation {
                                                let line = format!(" · isolation: {}", isolation_label(iso));
                                                push(sn, &line);
                                                tx(ui, None, &line, 12.0, t.muted_foreground, Tx::default());
                                            }
                                            if let Some(pre) = &ok.pre_restore {
                                                let line = format!(" · pre-restore {}", pre.id);
                                                push(sn, &line);
                                                tx(ui, None, &line, 12.0, t.muted_foreground, Tx::default());
                                            }
                                        });
                                }
                                GroupMember::Fail(fail) => {
                                    ui.column()
                                        .w_fill()
                                        .gap(2.0)
                                        .rounded(RADIUS)
                                        .border(1.0, t.border.alpha(0.6))
                                        .bg(t.muted.alpha(0.3))
                                        .p(8.0)
                                        .children(|ui| {
                                            ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                                                let label = repo_label(&fail.repo_root);
                                                ui.row().w_fill().min_w(0.0).children(|ui| {
                                                    tx(
                                                        ui, Some(sn), &label, 12.0, t.foreground,
                                                        Tx { mono: true, nowrap: true, ..Tx::default() },
                                                    );
                                                });
                                                push(sn, &fail.id);
                                                tx(
                                                    ui, None, &fail.id, 11.0, t.muted_foreground,
                                                    Tx { mono: true, nowrap: true, ..Tx::default() },
                                                );
                                                status_badge(ui, sn, "error", "failed", cx);
                                            });
                                            ui.column().w_fill().gap(2.0).children(|ui| {
                                                let text = format!(
                                                    "{} — {}",
                                                    plugin_error_label(&fail.kind),
                                                    fail.message
                                                );
                                                note(ui, Some(sn), &text, Tone::Error, cx);
                                                let panes = group_restore_error_fields(
                                                    &fail.fields, "panes",
                                                );
                                                if !panes.is_empty() {
                                                    let text = format!(
                                                        "sharing panes: {}",
                                                        panes.join(", ")
                                                    );
                                                    note(ui, Some(sn), &text, Tone::Muted, cx);
                                                }
                                                let field_id = fail
                                                    .fields
                                                    .get("pre_restore_checkpoint_id")
                                                    .and_then(Value::as_str)
                                                    .map(str::to_string);
                                                let pre_id = field_id.or_else(|| {
                                                    fail.pre_restore.as_ref().map(|p| p.id.clone())
                                                });
                                                if let Some(pid) = pre_id {
                                                    let text = format!(
                                                        "pre-restore checkpoint {pid} captured before the failure"
                                                    );
                                                    note(ui, Some(sn), &text, Tone::Muted, cx);
                                                }
                                            });
                                        });
                                }
                            }
                        }
                        if let Some(err) = &res.error {
                            let text = format!(
                                "{} — {}",
                                plugin_error_label(&err.kind),
                                err.message
                            );
                            note(ui, Some(sn), &text, Tone::Warning, cx);
                        }
                        auto_note(ui, Some(sn), res.auto_captures.as_ref(), cx);
                    });
                }
                // --force retry gate.
                if can_force {
                    ui.column().w_fill().gap(6.0).children(|ui| {
                        note(
                            ui, Some(sn),
                            "Forcing bypasses the shared-worktree isolation check for every member — other panes may be editing these worktrees. Retrying re-runs the whole group, including repos that already restored.",
                            Tone::Warning, cx,
                        );
                        ui.row().w_fill().children(|ui| {
                            btn(
                                ui, cx, st, Some(sn),
                                if busy { "Restoring…" } else { "Retry group with --force" },
                                "", BtnKind::Destructive, BtnSize::Xs, busy, None,
                                Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                                    run_restore_group(g, true);
                                })),
                            );
                        });
                    });
                }
            });
        });
        dialog_footer(ui, cx, |ui, cx| {
            btn(
                ui, cx, st, None,
                if result_some { "Done" } else { "Cancel" },
                "", BtnKind::Ghost, BtnSize::Sm, false, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                    let had_result = g
                        .restore_group
                        .as_ref()
                        .map(|s| s.result.is_some())
                        .unwrap_or(false);
                    g.restore_group = None;
                    if had_result {
                        g.refresh_all();
                    }
                })),
            );
            if !result_some {
                btn(
                    ui, cx, st, None,
                    if busy { "Restoring…" } else { "Restore group" },
                    "", BtnKind::Destructive, BtnSize::Sm, busy, None,
                    Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                        run_restore_group(g, false);
                    })),
                );
            }
        });
    });
}

/// `run` for the group dialog — resolve the `restoreGroup` spec.
fn run_restore_group(g: &mut CheckpointsFixtureState, force: bool) {
    let _ = force;
    let Some(sel) = g.restore_group.as_mut() else { return };
    sel.busy = true;
    sel.failure = None;
    let spec = g.io.get("restoreGroup").cloned();
    if let Some(spec) = spec.as_ref() {
        if spec.get("pending").and_then(Value::as_bool) == Some(true) {
            return;
        }
        if spec.get("error").map(Value::is_object).unwrap_or(false) {
            sel.failure = spec_classified(spec);
            sel.busy = false;
            return;
        }
    }
    let res = run_call(
        spec.as_ref(),
        "restore-group",
        default_restore_group,
        checkpoint_restore_group_from_doc,
    );
    match res {
        Res::Loading => {}
        Res::Failed(e) => {
            sel.failure = Some(ClassifiedCheckpointsError::Plugin {
                code: "plugin_error".to_string(),
                detail: e,
                fields: None,
            });
            sel.busy = false;
        }
        Res::Ready(result) => {
            sel.result = Some(result);
            sel.busy = false;
        }
    }
}

/* ------------------------------ detail ---------------------------------- */

/// `CheckpointDetail` — id + action row, dl metadata, show fetch
/// (stat/files/submodules), restore dialog host.
#[allow(clippy::too_many_arguments)]
fn checkpoint_detail(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: &Sink,
    entry: &CheckpointEntry,
    list_entries: &[CheckpointEntry],
    can_delete: Option<bool>,
    can_plan: Option<bool>,
    can_restore: Option<bool>,
    can_restore_group: Option<bool>,
) {
    let t = cx.tokens;
    // `show` fetch — dispatch on the entry id.
    let show_res = {
        let g = st.borrow();
        let spec = effective_spec(g.io.get("show"), Some(&entry.id));
        run_call(
            spec.as_ref(),
            "show",
            || default_show(entry),
            checkpoint_show_from_doc,
        )
    };
    let ref_missing = match &show_res {
        Res::Ready(s) => s.ref_.as_ref().map(|r| !r.exists).unwrap_or(false),
        _ => false,
    };
    let show_auto = match &show_res {
        Res::Ready(s) => s.auto_captures.clone(),
        _ => None,
    };

    ui.column().w_fill().min_w(0.0).gap(8.0).children(|ui| {
        // Action row.
        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
            ui.row().w_fill().min_w(0.0).children(|ui| {
                tx(
                    ui, Some(sn), &entry.id, 11.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
            if can_restore == Some(true) {
                let dialog_entry = entry.clone();
                btn(
                    ui, cx, st, Some(sn), "Restore…", "", BtnKind::Secondary,
                    BtnSize::Xs, false, None,
                    Some(Rc::new(move |g: &mut CheckpointsFixtureState| {
                        // The dialog mounts fresh per open — snapshot
                        // the entry inside the state.
                        g.restore_dialog = Some(RestoreDialogState {
                            entry: dialog_entry.clone(),
                            repo_override: field(),
                            busy: false,
                            result: None,
                            failure: None,
                        });
                    })),
                );
            }
            if entry.group_id.is_some() && can_restore_group == Some(true) {
                let group_id = entry.group_id.clone().unwrap_or_default();
                // `onRestoreGroup` filters the CURRENT list result;
                // fall back to `[entry]` when nothing matches.
                let members: Vec<CheckpointEntry> = list_entries
                    .iter()
                    .filter(|e| e.group_id.as_deref() == Some(group_id.as_str()))
                    .cloned()
                    .collect();
                let members = if members.is_empty() {
                    vec![entry.clone()]
                } else {
                    members
                };
                btn(
                    ui, cx, st, Some(sn), "Restore group…", "", BtnKind::Secondary,
                    BtnSize::Xs, false, None,
                    Some(Rc::new(move |g: &mut CheckpointsFixtureState| {
                        g.restore_group = Some(RestoreGroupSel {
                            group_id: group_id.clone(),
                            members: members.clone(),
                            busy: false,
                            result: None,
                            failure: None,
                        });
                    })),
                );
            }
            if can_restore == Some(false) {
                ptxt(ui, sn, &format!("{UNSUPPORTED_TEXT} (restore)"), 11.0, t.muted_foreground);
            }
            if can_delete == Some(true) {
                let entry_clone = entry.clone();
                btn(
                    ui, cx, st, Some(sn), "Delete…", "", BtnKind::Secondary,
                    BtnSize::Xs, false, None,
                    Some(Rc::new(move |g: &mut CheckpointsFixtureState| {
                        g.confirm_delete = Some(entry_clone.clone());
                    })),
                );
            }
            if can_delete == Some(false) {
                ptxt(ui, sn, &format!("{UNSUPPORTED_TEXT} (delete)"), 11.0, t.muted_foreground);
            }
        });

        // dl metadata — `flex gap-2` rows, `dt w-16` muted label,
        // `dd min-w-0 flex-1` value.
        ui.column().w_fill().gap(4.0).children(|ui| {
            dl_row(ui, sn, cx, "repo", |ui| {
                // Tooltip collapses to the trigger text (recorded).
                tx(
                    ui, Some(sn), &entry.repo_root, 12.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
            dl_row(ui, sn, cx, "ref", |ui| {
                ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                    tx(
                        ui, Some(sn), &entry.ref_, 12.0, t.foreground,
                        Tx { mono: true, nowrap: true, ..Tx::default() },
                    );
                    if let Res::Ready(show) = &show_res {
                        if let Some(r) = &show.ref_ {
                            let (status, badge) = if r.exists {
                                ("ok", "exists")
                            } else {
                                ("warning", "ref missing")
                            };
                            status_badge(ui, sn, status, badge, cx);
                        }
                    }
                });
            });
            dl_row(ui, sn, cx, "commit", |ui| {
                tx(
                    ui, Some(sn), &entry.commit, 12.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
            dl_row(ui, sn, cx, "head", |ui| {
                let head = match &entry.branch {
                    Some(b) => format!("{} ({b})", entry.head_sha),
                    None => format!("{} (detached)", entry.head_sha),
                };
                tx(
                    ui, Some(sn), &head, 12.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
            dl_row(ui, sn, cx, "created", |ui| {
                let when = format_time(Some(&entry.created_at));
                ptxt(ui, sn, &when, 12.0, t.foreground);
            });
            dl_row(ui, sn, cx, "kind", |ui| {
                kind_badge(ui, sn, &entry.kind, cx);
            });
            if let Some(gid) = &entry.group_id {
                let gid = gid.clone();
                dl_row(ui, sn, cx, "group", move |ui| {
                    tx(
                        ui, Some(sn), &gid, 12.0, t.foreground,
                        Tx { mono: true, nowrap: true, ..Tx::default() },
                    );
                });
            }
            if let Some(label) = &entry.label {
                let label = label.clone();
                dl_row(ui, sn, cx, "label", move |ui| {
                    ptxt(ui, sn, &label, 12.0, t.foreground);
                });
            }
        });

        // `show?.auto_captures` — only the resolved payload carries it.
        auto_note(ui, Some(sn), show_auto.as_ref(), cx);

        if ref_missing {
            note(
                ui, Some(sn),
                "The hidden ref no longer exists — the state entry is still shown honestly; the checkpoint payload may be gone.",
                Tone::Warning, cx,
            );
        }

        match &show_res {
            Res::Loading => loading_rows_n(ui, sn, "Loading checkpoint", 3, cx),
            Res::Failed(e) => {
                note(ui, Some(sn), &format!("checkpoint unavailable: {e}"), Tone::Error, cx)
            }
            Res::Ready(show) => {
                if let Some(summary) = &show.summary {
                    group_header(
                        ui, sn, "Stat",
                        if summary.truncated { Some("(truncated)") } else { None },
                        cx,
                    );
                    pre_block(ui, sn, &summary.output, cx);
                } else if let Some(e) = &show.summary_error {
                    note(ui, Some(sn), &format!("stat unavailable: {e}"), Tone::Error, cx);
                }
                if let Some(files) = &entry.files_summary {
                    group_header(
                        ui, sn, "Changed files",
                        if entry.files_summary_truncated {
                            Some("(truncated)")
                        } else {
                            None
                        },
                        cx,
                    );
                    pre_block(ui, sn, files, cx);
                }
                if !entry.submodules.is_empty() {
                    let text = format!(
                        "submodule gitlinks recorded (worktree contents not captured): {}",
                        entry.submodules.join(", ")
                    );
                    note(ui, Some(sn), &text, Tone::Muted, cx);
                }
            }
        }

        if can_plan == Some(false) {
            note(ui, Some(sn), &format!("{UNSUPPORTED_TEXT} (plan)"), Tone::Muted, cx);
        }

        // `{restoreOpen ? <RestoreDialog/>}` — the dialog mounts while
        // `restore_dialog` is set (fresh state per open).
        restore_dialog(ui, cx, st);
    });
}

/// `dl` row — `dt w-16 shrink-0` muted label + `dd min-w-0 flex-1`
/// value cell.
fn dl_row(
    ui: &mut Ui<'_>,
    sn: &Sink,
    cx: &MountCx,
    dt: &str,
    dd: impl FnOnce(&mut Ui<'_>),
) {
    let muted = cx.tokens.muted_foreground;
    ui.row().w_fill().gap(8.0).children(|ui| {
        ui.column().w(64.0).children(|ui| {
            tx(ui, Some(sn), dt, 12.0, muted, Tx::default());
        });
        ui.row().w_fill().min_w(0.0).children(|ui| {
            dd(ui);
        });
    });
}

/* --------------------------------- diff --------------------------------- */

/// `DiffPane` — A/B selects (HEAD + every listed checkpoint),
/// compare button, bounded patch block. `defaultA` changes reset the
/// sides like the React `useEffect`.
fn diff_pane(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: &Sink,
    entries: &[CheckpointEntry],
    default_a: Option<&str>,
) {
    // `useEffect([defaultA])` — reset sides + result on selection
    // change; `base` records the last-seen default.
    {
        let mut g = st.borrow_mut();
        let want = default_a.map(str::to_string);
        if g.diff.base != want {
            g.diff.base = want.clone();
            g.diff.side_a = want.unwrap_or_else(|| "HEAD".to_string());
            g.diff.side_b = "HEAD".to_string();
            g.diff.res = None;
        }
    }
    let (side_a, side_b, res) = {
        let g = st.borrow();
        (g.diff.side_a.clone(), g.diff.side_b.clone(), g.diff.res.clone())
    };
    let loading = matches!(res, Some(Res::Loading));
    let options: Vec<(String, String)> = std::iter::once(("HEAD".to_string(), "HEAD".to_string()))
        .chain(entries.iter().map(|e| (e.id.clone(), checkpoint_title(e))))
        .collect();
    let t = cx.tokens;

    ui.column().w_fill().gap(8.0).children(|ui| {
        // `@sm:flex-row` approximated as a single row.
        ui.row().w_fill().items_end().gap(8.0).children(|ui| {
            ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                label(ui, sn, "A", cx);
                let open = st.borrow().open_select == Some(SelectId::DiffA);
                let display_a = options
                    .iter()
                    .find(|(v, _)| v == &side_a)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| side_a.clone());
                select_ctl(
                    ui, cx, st, Some(sn), SelectId::DiffA,
                    &side_a, &display_a, &options, None, open,
                );
            });
            ptxt(ui, sn, "→", 12.0, t.muted_foreground);
            ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                label(ui, sn, "B", cx);
                let open = st.borrow().open_select == Some(SelectId::DiffB);
                let display_b = options
                    .iter()
                    .find(|(v, _)| v == &side_b)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| side_b.clone());
                select_ctl(
                    ui, cx, st, Some(sn), SelectId::DiffB,
                    &side_b, &display_b, &options, None, open,
                );
            });
            let a = side_a.clone();
            let b = side_b.clone();
            btn(
                ui, cx, st, Some(sn),
                if loading { "Comparing…" } else { "Compare" },
                "", BtnKind::Secondary, BtnSize::Xs,
                loading || side_a == side_b, None,
                Some(Rc::new(move |g: &mut CheckpointsFixtureState| {
                    // `resolveSpec(spec.diff, "${a}..${b}")`.
                    let key = format!("{a}..{b}");
                    let spec = effective_spec(g.io.get("diff"), Some(&key));
                    let res = run_call(
                        spec.as_ref(),
                        "diff",
                        || default_diff(&a, &b),
                        checkpoint_diff_from_doc,
                    );
                    g.diff.res = Some(res);
                })),
            );
        });
        if side_a == side_b {
            note(ui, Some(sn), "pick two different sides", Tone::Muted, cx);
        }
        match &res {
            Some(Res::Failed(e)) => {
                note(ui, Some(sn), &format!("diff unavailable: {e}"), Tone::Error, cx)
            }
            Some(Res::Ready(result)) => {
                if result.truncated {
                    let text = format!(
                        "patch truncated at {} bytes — narrow the selection or raise --max-bytes via the CLI for the full diff",
                        result.bytes
                    );
                    note(ui, Some(sn), &text, Tone::Muted, cx);
                }
                let patch = if result.patch.is_empty() {
                    "(empty diff)"
                } else {
                    result.patch.as_str()
                };
                pre_block(ui, sn, patch, cx);
                auto_note(ui, Some(sn), result.auto_captures.as_ref(), cx);
            }
            _ => {}
        }
    });
}

/* --------------------------- maintenance ------------------------------- */

/// `IdList` — first 8 ids joined, then ` … +N more`; `none` when
/// empty. `mono` toggles the font (default true on the Web leg).
fn id_list_text(ids: &[String], mono: bool) -> String {
    if ids.is_empty() {
        return "none".to_string();
    }
    let shown = &ids[..ids.len().min(8)];
    let mut text = shown.join(", ");
    if ids.len() > shown.len() {
        text.push_str(&format!(" … +{} more", ids.len() - shown.len()));
    }
    let _ = mono;
    text
}

/// Renders `<prefix><IdList/>` — prefix muted, ids mono-or-plain.
fn id_list_line(
    ui: &mut Ui<'_>,
    sn: &Sink,
    prefix: &str,
    ids: &[String],
    mono: bool,
    cx: &MountCx,
) {
    let text = id_list_text(ids, mono);
    push(sn, prefix);
    push(sn, &text);
    let color = cx.tokens.muted_foreground;
    ui.row().w_fill().pl(12.0).items_center().gap(0.0).children(|ui| {
        ptxt(ui, sn, prefix, 12.0, color);
        tx(
            ui, None, &text, 12.0, color,
            Tx { mono, nowrap: true, ..Tx::default() },
        );
    });
}

/// `UnreachableRepos` — group header + per-repo plugin-error line.
fn unreachable_repos(
    ui: &mut Ui<'_>,
    sn: &Sink,
    repos: &[checkpoints::CheckpointUnreachableRepo],
    cx: &MountCx,
) {
    if repos.is_empty() {
        return;
    }
    ui.column().w_fill().gap(2.0).children(|ui| {
        group_header(ui, sn, "Unreachable (state untouched)", None, cx);
        for repo in repos {
            let kind = if repo.kind.is_empty() {
                "git_error"
            } else {
                repo.kind.as_str()
            };
            let label = plugin_error_label(kind);
            let rest = format!(" — {label}: {}", repo.message);
            push(sn, &repo.repo_root);
            push(sn, &rest);
            let muted = cx.tokens.muted_foreground;
            ui.row().w_fill().items_center().gap(0.0).children(|ui| {
                tx(
                    ui, None, &repo.repo_root, 12.0, muted,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
                tx(ui, None, &rest, 12.0, muted, Tx::default());
            });
        }
    });
}

/// Shared gc/prune report header row — dry-run badge + ok/error text.
fn report_header(
    ui: &mut Ui<'_>,
    sn: &Sink,
    dry_run: bool,
    ok: bool,
    error: Option<&checkpoints::CheckpointDocError>,
    cx: &MountCx,
) {
    let t = cx.tokens;
    ui.row().w_fill().flex_wrap().items_center().gap(8.0).children(|ui| {
        status_badge(
            ui, sn,
            if dry_run { "info" } else { "neutral" },
            if dry_run { "dry-run preview" } else { "executed" },
            cx,
        );
        let text = if ok {
            "ok".to_string()
        } else if let Some(err) = error {
            format!("{} — {}", plugin_error_label(&err.kind), err.message)
        } else {
            "not ok".to_string()
        };
        push(sn, &text);
        tx(ui, None, &text, 12.0, t.muted_foreground, Tx::default());
    });
}

/// `GcReportView` — bounded retention report card.
fn gc_report_view(ui: &mut Ui<'_>, sn: &Sink, result: &CheckpointGcResult, cx: &MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(6.0)
        .rounded(RADIUS)
        .border(1.0, t.border.alpha(0.6))
        .bg(t.muted.alpha(0.3))
        .p(8.0)
        .children(|ui| {
            report_header(ui, sn, result.dry_run, result.ok, result.error.as_ref(), cx);
            if let Some(policy) = &result.policy {
                let text = format!(
                    "policy: max-count {} · max-age-days {} · pre-restore protect-days {}",
                    policy.max_count, policy.max_age_days, policy.pre_restore_protect_days
                );
                push(sn, &text);
                tx(ui, None, &text, 12.0, t.muted_foreground, Tx::default());
            }
            for repo in &result.repos {
                ui.column().w_fill().gap(2.0).children(|ui| {
                    let evicted = if result.dry_run {
                        repo.would_delete.as_ref()
                    } else {
                        repo.deleted.as_ref()
                    };
                    let mut stats = format!(
                        " ({} evaluated · {} kept",
                        repo.evaluated, repo.kept
                    );
                    if !repo.protected_ids.is_empty() {
                        stats.push_str(&format!(" · {} protected", repo.protected_ids.len()));
                    }
                    if let Some(ev) = evicted {
                        if !ev.is_empty() {
                            stats.push_str(&format!(
                                " · {} {}",
                                ev.len(),
                                if result.dry_run { "would delete" } else { "deleted" }
                            ));
                        }
                    }
                    stats.push(')');
                    push(sn, &repo.repo_root);
                    push(sn, &stats);
                    ui.row().w_fill().items_center().gap(0.0).children(|ui| {
                        tx(
                            ui, None, &repo.repo_root, 12.0, t.foreground,
                            Tx { mono: true, nowrap: true, ..Tx::default() },
                        );
                        tx(ui, None, &stats, 12.0, t.muted_foreground, Tx::default());
                    });
                    if let Some(ev) = evicted {
                        if !ev.is_empty() {
                            let prefix = if result.dry_run {
                                "would delete: "
                            } else {
                                "deleted: "
                            };
                            id_list_line(ui, sn, prefix, ev, true, cx);
                        }
                    }
                    if !repo.errors.is_empty() {
                        let text = repo
                            .errors
                            .iter()
                            .map(|e| format!("{}: {}", e.id, e.message))
                            .collect::<Vec<_>>()
                            .join("; ");
                        push(sn, &text);
                        ui.row().w_fill().pl(12.0).children(|ui| {
                            tx(ui, None, &text, 12.0, t.destructive, Tx::default());
                        });
                    }
                });
            }
            unreachable_repos(ui, sn, &result.unreachable, cx);
            let totals = &result.totals;
            let evicted_n = if result.dry_run {
                totals.would_delete.unwrap_or(0)
            } else {
                totals.deleted.unwrap_or(0)
            };
            let totals_text = format!(
                "totals: {} evaluated · {} {} · {} protected · {} kept · {} errors",
                totals.evaluated,
                evicted_n,
                if result.dry_run { "would delete" } else { "deleted" },
                totals.protected,
                totals.kept,
                totals.errors,
            );
            push(sn, &totals_text);
            tx(ui, None, &totals_text, 12.0, t.muted_foreground, Tx::default());
            auto_note(ui, Some(sn), result.auto_captures.as_ref(), cx);
        });
}

/// `PruneReportView` — orphan-ref scan report card.
fn prune_report_view(ui: &mut Ui<'_>, sn: &Sink, result: &CheckpointPruneResult, cx: &MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(6.0)
        .rounded(RADIUS)
        .border(1.0, t.border.alpha(0.6))
        .bg(t.muted.alpha(0.3))
        .p(8.0)
        .children(|ui| {
            report_header(ui, sn, result.dry_run, result.ok, result.error.as_ref(), cx);
            for repo in &result.repos {
                ui.column().w_fill().gap(2.0).children(|ui| {
                    let mut stats = format!(
                        " ({} refs scanned · {} orphans",
                        repo.scanned,
                        repo.orphans.len()
                    );
                    if let Some(deleted) = &repo.deleted {
                        stats.push_str(&format!(" · {} deleted", deleted.len()));
                    }
                    stats.push(')');
                    push(sn, &repo.repo_root);
                    push(sn, &stats);
                    ui.row().w_fill().items_center().gap(0.0).children(|ui| {
                        tx(
                            ui, None, &repo.repo_root, 12.0, t.foreground,
                            Tx { mono: true, nowrap: true, ..Tx::default() },
                        );
                        tx(ui, None, &stats, 12.0, t.muted_foreground, Tx::default());
                    });
                    if !repo.orphans.is_empty() {
                        let prefix = if result.dry_run {
                            "orphan refs: "
                        } else {
                            "deleted refs: "
                        };
                        let ids: &[String] = if result.dry_run {
                            &repo.orphans
                        } else {
                            repo.deleted.as_deref().unwrap_or(&[])
                        };
                        id_list_line(ui, sn, prefix, ids, true, cx);
                    }
                    if !repo.errors.is_empty() {
                        let text = repo
                            .errors
                            .iter()
                            .map(|e| format!("{}: {}", e.ref_, e.message))
                            .collect::<Vec<_>>()
                            .join("; ");
                        push(sn, &text);
                        ui.row().w_fill().pl(12.0).children(|ui| {
                            tx(ui, None, &text, 12.0, t.destructive, Tx::default());
                        });
                    }
                });
            }
            unreachable_repos(ui, sn, &result.unreachable, cx);
            let totals = &result.totals;
            let evicted_n = if result.dry_run {
                totals.would_delete.unwrap_or(0)
            } else {
                totals.deleted.unwrap_or(0)
            };
            let totals_text = format!(
                "totals: {} scanned · {} orphans · {} {} · {} errors",
                totals.scanned,
                totals.orphans,
                evicted_n,
                if result.dry_run { "would delete" } else { "deleted" },
                totals.errors,
            );
            push(sn, &totals_text);
            tx(ui, None, &totals_text, 12.0, t.muted_foreground, Tx::default());
            auto_note(ui, Some(sn), result.auto_captures.as_ref(), cx);
        });
}

/* ------------------------------ gc section ------------------------------ */

/// Parsed gc policy fields → `(paramsValid, paramsKey)` — the
/// dry-run gate compares the key (`JSON.stringify(parsed)` — unset
/// fields drop out).
fn gc_params(g: &CheckpointsFixtureState) -> (bool, String) {
    let trimmed = |f: &Field| f.borrow().trim().to_string();
    let repo_raw = trimmed(&g.gc.repo);
    let repo = (!repo_raw.is_empty()).then_some(repo_raw);
    let max_count = policy_int(&trimmed(&g.gc.max_count));
    let max_age = policy_int(&trimmed(&g.gc.max_age));
    let protect = policy_int(&trimmed(&g.gc.protect));
    let valid = !max_count.is_err() && !max_age.is_err() && !protect.is_err();
    let mut m = serde_json::Map::new();
    if let Some(r) = &repo {
        m.insert("repo".to_string(), json!(r));
    }
    if let Ok(Some(n)) = max_count {
        m.insert("maxCount".to_string(), json!(n));
    }
    if let Ok(Some(n)) = max_age {
        m.insert("maxAgeDays".to_string(), json!(n));
    }
    if let Ok(Some(n)) = protect {
        m.insert("protectDays".to_string(), json!(n));
    }
    (valid, Value::Object(m).to_string())
}

/// `run(dryRun)` for gc — resolves the `gc` spec synchronously.
fn run_gc(g: &mut CheckpointsFixtureState, dry_run: bool) {
    let (valid, key) = gc_params(g);
    if !valid {
        return;
    }
    g.gc.busy = Some(if dry_run { GcPhase::Preview } else { GcPhase::Run });
    g.gc.error = None;
    let spec = g.io.get("gc").cloned();
    if let Some(spec) = spec.as_ref() {
        if spec.get("pending").and_then(Value::as_bool) == Some(true) {
            return; // busy stays set
        }
        if spec.get("error").map(Value::is_object).unwrap_or(false) {
            g.gc.error = Some(spec_error_text(spec.get("error").unwrap()));
            g.gc.busy = None;
            return;
        }
    }
    let res = run_call(spec.as_ref(), "gc", default_gc, checkpoint_gc_from_doc);
    match res {
        Res::Loading => {}
        Res::Failed(e) => {
            g.gc.error = Some(e);
            g.gc.busy = None;
        }
        Res::Ready(result) => {
            if dry_run {
                g.gc.preview = Some(result);
                g.gc.preview_params = Some(key);
            } else {
                g.gc.executed = Some(result);
                g.gc.preview = None;
                g.gc.preview_params = None;
            }
            g.gc.busy = None;
        }
    }
}

/// `GcSection` — bounded retention fields + mandatory dry-run gate.
fn gc_section(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: &Sink,
) {
    let t = cx.tokens;
    let (params_valid, params_key) = gc_params(&st.borrow());
    let busy = st.borrow().gc.busy;
    let can_run = st.borrow().gc.preview.is_some()
        && st.borrow().gc.preview_params.as_deref() == Some(params_key.as_str());
    let (error, preview, executed) = {
        let g = st.borrow();
        (g.gc.error.clone(), g.gc.preview.clone(), g.gc.executed.clone())
    };

    ui.column().w_fill().gap(8.0).children(|ui| {
        note(
            ui, Some(sn),
            "Evicts entries beyond max-count (newest first) and older than max-age-days; recent pre-restore entries stay protected. Empty fields use plugin defaults (50 / 30d / 7d).",
            Tone::Muted, cx,
        );
        // `grid gap-2 sm:grid-cols-2` — stacked approximation.
        ui.column().w_fill().gap(8.0).children(|ui| {
            ui.column().w_fill().gap(4.0).children(|ui| {
                label(ui, sn, "Repo scope (optional — empty = every repo known to state)", cx);
                let slot = st.borrow().gc.repo.clone();
                field_input(ui, cx, &slot, "path/inside/repo", "path/inside/repo");
            });
            ui.row().w_fill().gap(8.0).children(|ui| {
                ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                    label(ui, sn, "Max count", cx);
                    let slot = st.borrow().gc.max_count.clone();
                    field_input(ui, cx, &slot, "50", "50");
                });
                ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                    label(ui, sn, "Max age (days)", cx);
                    let slot = st.borrow().gc.max_age.clone();
                    field_input(ui, cx, &slot, "30", "30");
                });
            });
            ui.column().w_fill().gap(4.0).children(|ui| {
                label(ui, sn, "Pre-restore protect (days)", cx);
                let slot = st.borrow().gc.protect.clone();
                field_input(ui, cx, &slot, "7", "7");
            });
        });
        if !params_valid {
            note(
                ui, Some(sn),
                "policy values must be positive integers",
                Tone::Error, cx,
            );
        }
        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
            btn(
                ui, cx, st, Some(sn),
                match busy {
                    Some(GcPhase::Preview) => "Previewing…",
                    _ => "Preview (dry-run)",
                },
                "", BtnKind::Secondary, BtnSize::Xs,
                busy.is_some() || !params_valid, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| run_gc(g, true))),
            );
            btn(
                ui, cx, st, Some(sn),
                match busy {
                    Some(GcPhase::Run) => "Running…",
                    _ => "Run gc",
                },
                "", BtnKind::Destructive, BtnSize::Xs,
                busy.is_some() || !params_valid || !can_run, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| run_gc(g, false))),
            );
            if preview.is_none() && executed.is_none() {
                ptxt(
                    ui, sn,
                    "a dry-run preview is required before gc can run",
                    11.0, t.muted_foreground,
                );
            }
        });
        mutation_feedback(ui, Some(sn), error.as_deref(), None, cx);
        if let Some(result) = &preview {
            gc_report_view(ui, sn, result, cx);
        }
        if let Some(result) = &executed {
            gc_report_view(ui, sn, result, cx);
        }
    });
}

/* ----------------------------- prune section ---------------------------- */

/// `paramsKey` for prune — `JSON.stringify({repo: repoArg ?? null})`
/// always carries the `repo` key (null when unset).
fn prune_params_key(g: &CheckpointsFixtureState) -> (Option<String>, String) {
    let raw = g.prune.repo.borrow().trim().to_string();
    let repo = (!raw.is_empty()).then_some(raw);
    (repo.clone(), json!({ "repo": repo }).to_string())
}

/// `run(dryRun)` for prune.
fn run_prune(g: &mut CheckpointsFixtureState, dry_run: bool) {
    let (repo, key) = prune_params_key(g);
    let _ = repo;
    g.prune.busy = Some(if dry_run { GcPhase::Preview } else { GcPhase::Run });
    g.prune.error = None;
    let spec = g.io.get("prune").cloned();
    if let Some(spec) = spec.as_ref() {
        if spec.get("pending").and_then(Value::as_bool) == Some(true) {
            return;
        }
        if spec.get("error").map(Value::is_object).unwrap_or(false) {
            g.prune.error = Some(spec_error_text(spec.get("error").unwrap()));
            g.prune.busy = None;
            return;
        }
    }
    let res = run_call(spec.as_ref(), "prune", default_prune, checkpoint_prune_from_doc);
    match res {
        Res::Loading => {}
        Res::Failed(e) => {
            g.prune.error = Some(e);
            g.prune.busy = None;
        }
        Res::Ready(result) => {
            if dry_run {
                g.prune.preview = Some(result);
                g.prune.preview_params = Some(key);
            } else {
                g.prune.executed = Some(result);
                g.prune.preview = None;
                g.prune.preview_params = None;
            }
            g.prune.busy = None;
        }
    }
}

/// `PruneSection` — orphan-ref cleanup, same dry-run gate as gc.
fn prune_section(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<CheckpointsFixtureState>>,
    sn: &Sink,
) {
    let t = cx.tokens;
    let (_, key) = prune_params_key(&st.borrow());
    let busy = st.borrow().prune.busy;
    let can_run = st.borrow().prune.preview.is_some()
        && st.borrow().prune.preview_params.as_deref() == Some(key.as_str());
    let (error, preview, executed) = {
        let g = st.borrow();
        (g.prune.error.clone(), g.prune.preview.clone(), g.prune.executed.clone())
    };

    ui.column().w_fill().gap(8.0).children(|ui| {
        note(
            ui, Some(sn),
            "Deletes hidden checkpoint refs that no state entry references. Empty repo scope scans every repo known to state.",
            Tone::Muted, cx,
        );
        ui.column().w_fill().gap(4.0).children(|ui| {
            label(ui, sn, "Repo scope (optional)", cx);
            let slot = st.borrow().prune.repo.clone();
            field_input(ui, cx, &slot, "path/inside/repo", "path/inside/repo");
        });
        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
            btn(
                ui, cx, st, Some(sn),
                match busy {
                    Some(GcPhase::Preview) => "Previewing…",
                    _ => "Preview (dry-run)",
                },
                "", BtnKind::Secondary, BtnSize::Xs,
                busy.is_some(), None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| run_prune(g, true))),
            );
            btn(
                ui, cx, st, Some(sn),
                match busy {
                    Some(GcPhase::Run) => "Running…",
                    _ => "Run prune",
                },
                "", BtnKind::Destructive, BtnSize::Xs,
                busy.is_some() || !can_run, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| run_prune(g, false))),
            );
            if preview.is_none() && executed.is_none() {
                ptxt(
                    ui, sn,
                    "a dry-run preview is required before prune can run",
                    11.0, t.muted_foreground,
                );
            }
        });
        mutation_feedback(ui, Some(sn), error.as_deref(), None, cx);
        if let Some(result) = &preview {
            prune_report_view(ui, sn, result, cx);
        }
        if let Some(result) = &executed {
            prune_report_view(ui, sn, result, cx);
        }
    });
}

/* --------------------------- maintenance dialog ------------------------ */

/// `MaintenanceDialog` — gc/prune sections gated on capability.
fn maintenance_dialog(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<CheckpointsFixtureState>>) {
    let (open, can_gc, can_prune) = {
        let g = st.borrow();
        if !g.maintenance_open {
            // React unmounts the dialog on close — gc/prune state
            // resets with it (approximated by clearing while closed).
            drop(g);
            let mut g = st.borrow_mut();
            g.gc = GcState::default();
            g.prune = PruneState::default();
            return;
        }
        let lookup = g.cap.lookup();
        (
            true,
            supports_mutation(lookup, "gc") == Some(true),
            supports_mutation(lookup, "prune") == Some(true),
        )
    };
    let _ = open;
    let desc = vec![(
        "Bounded retention and orphan-ref cleanup from the rebuildup.checkpoints plugin. Every destructive run requires a fresh dry-run preview of the same parameters first."
            .to_string(),
        false,
    )];
    dialog_shell(ui, cx, 672.0, "Checkpoint maintenance", |ui, cx| {
        let sn = Sink::default();
        let sn = &sn;
        dialog_header(ui, cx, "Checkpoint maintenance", &desc, true);
        dialog_panel(ui, cx, |ui, cx| {
            ui.column().w_fill().gap(12.0).children(|ui| {
                if can_gc {
                    details_section(
                        ui, cx, true, "Retention GC", None,
                        |_, _| {},
                        |ui, sn, cx| gc_section(ui, cx, st, sn),
                    );
                }
                if can_prune {
                    details_section(
                        ui, cx, !can_gc, "Orphan ref prune", None,
                        |_, _| {},
                        |ui, sn, cx| prune_section(ui, cx, st, sn),
                    );
                }
                if !can_gc && !can_prune {
                    note(
                        ui, Some(sn),
                        &format!("{UNSUPPORTED_TEXT} (gc/prune)"),
                        Tone::Muted, cx,
                    );
                }
            });
        });
        dialog_footer(ui, cx, |ui, cx| {
            btn(
                ui, cx, st, None, "Close", "",
                BtnKind::Ghost, BtnSize::Sm, false, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                    g.maintenance_open = false;
                })),
            );
        });
    });
}

/* ----------------------------- delete dialog ---------------------------- */

/// Delete-confirm `Dialog` (`max-w-md`) — removes the state entry and,
/// when it still exists, the hidden ref; idempotent outcome reported.
fn delete_dialog(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<CheckpointsFixtureState>>) {
    let (entry, busy) = {
        let g = st.borrow();
        match &g.confirm_delete {
            Some(e) => (Some(e.clone()), g.delete_busy),
            None => (None, false),
        }
    };
    let Some(entry) = entry else { return };
    let mut desc: Vec<(String, bool)> = vec![
        ("Removes the checkpoint record".to_string(), false),
    ];
    if let Some(label) = entry.label.as_deref() {
        if !label.is_empty() {
            desc.push((format!(" \"{label}\""), false));
        }
    }
    desc.push((" and its hidden ref ".to_string(), false));
    desc.push((entry.ref_.clone(), true));
    desc.push((". The worktree itself is untouched.".to_string(), false));

    dialog_shell(ui, cx, 448.0, "Delete checkpoint?", |ui, cx| {
        dialog_header(ui, cx, "Delete checkpoint?", &desc, false);
        dialog_footer(ui, cx, |ui, cx| {
            btn(
                ui, cx, st, None, "Cancel", "",
                BtnKind::Ghost, BtnSize::Sm, false, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                    g.confirm_delete = None;
                })),
            );
            btn(
                ui, cx, st, None,
                if busy { "Deleting…" } else { "Delete" },
                "", BtnKind::Destructive, BtnSize::Sm,
                busy, None,
                Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                    let Some(entry) = g.confirm_delete.clone() else { return };
                    g.delete_busy = true;
                    g.delete_error = None;
                    g.delete_notice = None;
                    let spec = g.io.get("delete").cloned();
                    if let Some(spec) = spec.as_ref() {
                        if spec.get("pending").and_then(Value::as_bool) == Some(true) {
                            return; // busy stays
                        }
                        if let Some(err) = spec.get("error") {
                            if err.is_object() {
                                g.delete_error = Some(spec_error_text(err));
                                g.confirm_delete = None;
                                g.delete_busy = false;
                                return;
                            }
                        }
                    }
                    let res = run_call(
                        spec.as_ref(),
                        "delete",
                        || default_delete(&entry.id),
                        checkpoint_delete_from_doc,
                    );
                    match res {
                        Res::Loading => {}
                        Res::Failed(e) => {
                            g.delete_error = Some(e);
                            g.confirm_delete = None;
                            g.delete_busy = false;
                        }
                        Res::Ready(result) => {
                            // Idempotent outcome verbatim — warnings
                            // only annotate the ref-already-gone
                            // branch.
                            let warnings = if result.warnings.is_empty() {
                                String::new()
                            } else {
                                format!(" — {}", result.warnings.join("; "))
                            };
                            g.delete_notice = Some(
                                (if result.ref_existed {
                                    format!("deleted {}", result.id)
                                } else {
                                    format!("removed {} (ref already gone){warnings}", result.id)
                                }) + &describe_auto_captures(result.auto_captures.as_ref()),
                            );
                            g.confirm_delete = None;
                            g.selected_id = None;
                            g.refresh_key += 1;
                            g.delete_busy = false;
                        }
                    }
                })),
            );
        });
    });
}

/* ------------------------------- fixture -------------------------------- */

/// `CheckpointsSurfaceFixture` — prop-driven capability + canned
/// `io` bag; every section keeps its real gating and the fixture
/// state lives in `MountCx.checkpoints` so clicks mutate for real.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let st = cx
        .checkpoints
        .entry(cx.component_index)
        .or_insert_with(|| {
            Rc::new(RefCell::new(CheckpointsFixtureState::from_props(props)))
        })
        .clone();
    // `maintenanceOpen=false` unmounts the dialog — gc/prune section
    // state resets with it.
    {
        let g = st.borrow();
        if !g.maintenance_open {
            drop(g);
            let mut g = st.borrow_mut();
            g.gc = GcState::default();
            g.prune = PruneState::default();
        }
    }
    let t = cx.tokens;
    // No `h_fill`: the Web `flex h-full` root resolves its percentage
    // height to `auto` under the auto-height story host, so the
    // Maintenance footer flows right after the content (~y730), not
    // pinned to the 900px viewport bottom.
    ui.column()
        .w_fill()
        .min_h(0.0)
        .gap(16.0)
        .p(24.0)
        .children(|ui| {
            drop(
                ui.text(
                    "Worktree checkpoints from the rebuildup.checkpoints plugin — synthetic commits under hidden git refs. Capture never touches your index or staging area; restore previews changes first and always keeps a pre-restore checkpoint."
                        .to_string(),
                )
                .text_size(12.0)
                .text_color(t.muted_foreground),
            );

            // Capability tri-state.
            #[derive(Clone)]
            enum CapSnap {
                Probing,
                Unavailable,
                Ready(CheckpointsCapability),
            }
            let cap_snap = {
                let g = st.borrow();
                match &g.cap {
                    CapState::Probing => CapSnap::Probing,
                    CapState::Unavailable => CapSnap::Unavailable,
                    CapState::Ready(c) => CapSnap::Ready(c.clone()),
                }
            };
            match cap_snap {
                CapSnap::Unavailable => {
                    // `<Empty>` — icon + title + description.
                    ui.column()
                        .w_fill()
                        .py(24.0)
                        .items_center()
                        .gap(8.0)
                        .children(|ui| {
                            drop(
                                ui.text("Checkpoints plugin unavailable".to_string())
                                    .text_size(14.0)
                                    .font_semibold()
                                    .text_color(t.foreground)
                                    .text_align(cpui::Align::Center)
                                    .w_fill(),
                            );
                            drop(
                                ui.text(
                                    "Install or enable rebuildup.checkpoints on this host and reopen."
                                        .to_string(),
                                )
                                .text_size(12.0)
                                .text_color(t.muted_foreground)
                                .text_align(cpui::Align::Center)
                                .w_fill(),
                            );
                        });
                }
                CapSnap::Probing => {
                    let sn = Sink::default();
                    loading_rows_n(ui, &sn, "Checking plugin capabilities", 4, cx);
                }
                CapSnap::Ready(cap) => {
                    let lookup = Some(Some(&cap));
                    // `listSupported` gates the fetch (`loadList` only
                    // runs when `=== true`); the section forms
                    // re-check their own mutation gates.
                    let list_supported = supports(lookup, "list");
                    let can_delete = supports_mutation(lookup, "delete");
                    let can_restore = supports_mutation(lookup, "restore");
                    let can_restore_group = supports_mutation(lookup, "restore-group");
                    let can_plan = supports(lookup, "plan");

                    // `loadList` — resolved synchronously per frame;
                    // `None` = never fetched (unsupported) → the list
                    // area stays blank like `listResult === null`.
                    let list_res: Option<Res<CheckpointsListResult>> =
                        if list_supported == Some(true) {
                            let g = st.borrow();
                            let spec = effective_spec(g.io.get("list"), None);
                            Some(run_call(
                                spec.as_ref(),
                                "list",
                                || default_list(&g.entries),
                                checkpoints_list_from_doc,
                            ))
                        } else {
                            None
                        };
                    let list_loading = matches!(list_res, Some(Res::Loading));
                    let (list_entries, list_count, list_auto) = match &list_res {
                        Some(Res::Ready(l)) => (
                            l.checkpoints.clone(),
                            Some(l.count),
                            l.auto_captures.clone(),
                        ),
                        _ => (Vec::new(), None, None),
                    };
                    let selected_id = st.borrow().selected_id.clone();
                    let selected_entry = list_entries
                        .iter()
                        .find(|e| Some(&e.id) == selected_id.as_ref())
                        .cloned();
                    // `initialRestoreOpen` — seed the dialog once the
                    // selected entry resolves.
                    {
                        let mut g = st.borrow_mut();
                        if g.restore_open && g.restore_dialog.is_none() {
                            if let Some(entry) = &selected_entry {
                                g.restore_dialog = Some(RestoreDialogState {
                                    entry: entry.clone(),
                                    repo_override: field(),
                                    busy: false,
                                    result: None,
                                    failure: None,
                                });
                            }
                            g.restore_open = false;
                        }
                    }

                    // `grid @2xl:grid-cols-2` → fixed two-column row.
                    // `items_start`: GPUI rows center children on the
                    // cross axis by default; CSS grid top-aligns, so the
                    // shorter right column must not drift to the middle.
                    ui.row().w_fill().items_start().gap(16.0).children(|ui| {
                        ui.column().w_fill().min_w(0.0).gap(16.0).children(|ui| {
                            details_section(
                                ui, cx, true, "New checkpoint", None,
                                |_, _| {},
                                |ui, sn, cx| create_form(ui, cx, &st, sn),
                            );
                            details_section(
                                ui, cx, false, "Save group", None,
                                |_, _| {},
                                |ui, sn, cx| save_group_form(ui, cx, &st, sn),
                            );
                            // Checkpoints section — filters + list.
                            let list_res2 = list_res.clone();
                            details_section(
                                ui, cx, false, "Checkpoints", list_count,
                                |ui, cx| {
                                    // Refresh icon button.
                                    btn(
                                        ui, cx, &st, None, "", "Refresh checkpoints",
                                        BtnKind::Ghost, BtnSize::IconXs, list_loading,
                                        Some((IconName::Refresh, 16.0)),
                                        Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                                            g.apply_filters();
                                        })),
                                    );
                                },
                                |ui, sn, cx| {
                                    // Filters — repo w-full, then
                                    // group (w-36) + limit (w-24).
                                    let repo_slot = st.borrow().repo_draft.clone();
                                    if field_input(
                                        ui, cx, &repo_slot,
                                        "Filter by repo path (empty = all)",
                                        "Filter checkpoints by repo path",
                                    ) {
                                        let mut g = st.borrow_mut();
                                        let v = g.repo_draft.borrow().clone();
                                        g.repo_filter = v;
                                        g.refresh_key += 1;
                                    }
                                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                                        ui.column().w(144.0).children(|ui| {
                                            let group_slot = st.borrow().group_draft.clone();
                                            if field_input(
                                                ui, cx, &group_slot,
                                                "Filter by group id (empty = all)",
                                                "Filter checkpoints by group id",
                                            ) {
                                                let mut g = st.borrow_mut();
                                                let v = g.group_draft.borrow().clone();
                                                g.group_filter = v;
                                                g.refresh_key += 1;
                                            }
                                        });
                                        let limit = st.borrow().limit;
                                        let limit_label = limit.to_string();
                                        let options: Vec<(String, String)> = LIMIT_OPTIONS
                                            .iter()
                                            .map(|n| (n.to_string(), n.to_string()))
                                            .collect();
                                        let open = st.borrow().open_select == Some(SelectId::Limit);
                                        select_ctl(
                                            ui, cx, &st, Some(sn), SelectId::Limit,
                                            &limit_label, &limit_label, &options, Some(96.0), open,
                                        );
                                    });
                                    auto_note(ui, Some(sn), list_auto.as_ref(), cx);
                                    match &list_res2 {
                                        // Unsupported `list` — the
                                        // fetch never ran; the area
                                        // stays blank (`result === null`).
                                        None => {}
                                        Some(Res::Loading) => {
                                            loading_rows_n(ui, sn, "Loading checkpoints", 5, cx)
                                        }
                                        Some(Res::Failed(e)) => note(
                                            ui, Some(sn),
                                            &format!("checkpoints unavailable: {e}"),
                                            Tone::Error, cx,
                                        ),
                                        Some(Res::Ready(result)) => {
                                            if result.checkpoints.is_empty() {
                                                surface_empty(
                                                    ui, sn, "No checkpoints recorded",
                                                    None, 24.0, cx,
                                                );
                                            } else {
                                                checkpoint_list(
                                                    ui, cx, &st, sn, result,
                                                );
                                            }
                                        }
                                    }
                                },
                            );
                        });
                        ui.column().w_fill().min_w(0.0).gap(16.0).children(|ui| {
                            let detail_title = selected_entry
                                .as_ref()
                                .map(checkpoint_title)
                                .unwrap_or_else(|| "Checkpoint".to_string());
                            let selected_entry2 = selected_entry.clone();
                            let list_entries2 = list_entries.clone();
                            details_section(
                                ui, cx, true, &detail_title, None,
                                |_, _| {},
                                |ui, sn, cx| match &selected_entry2 {
                                    Some(entry) => checkpoint_detail(
                                        ui, cx, &st, sn, entry, &list_entries2,
                                        can_delete, can_plan, can_restore,
                                        can_restore_group,
                                    ),
                                    None => surface_empty(
                                        ui, sn,
                                        "Select a checkpoint to inspect it",
                                        None, 16.0, cx,
                                    ),
                                },
                            );
                            // `defaultA = selectedEntry?.id ?? null` —
                            // null when the selection isn't in the
                            // current list (not the raw selectedId).
                            let diff_default_a =
                                selected_entry.as_ref().map(|e| e.id.clone());
                            let list_entries3 = list_entries.clone();
                            details_section(
                                ui, cx, false, "Diff", None,
                                |_, _| {},
                                |ui, sn, cx| {
                                    diff_pane(
                                        ui, cx, &st, sn, &list_entries3,
                                        diff_default_a.as_deref(),
                                    )
                                },
                            );
                        });
                    });
                }
            }
            // `MutationFeedback` for the panel-level delete flow.
            let (delete_error, delete_notice) = {
                let g = st.borrow();
                (g.delete_error.clone(), g.delete_notice.clone())
            };
            mutation_feedback(
                ui, None, delete_error.as_deref(), delete_notice.as_deref(), cx,
            );
        });

    // Footer + dialogs live outside the scroll panel.
    let (footer_gc, footer_prune, cap_ready) = {
        let g = st.borrow();
        let ready = matches!(g.cap, CapState::Ready(_));
        let lookup = g.cap.lookup();
        (
            supports_mutation(lookup, "gc") == Some(true),
            supports_mutation(lookup, "prune") == Some(true),
            ready,
        )
    };
    if cap_ready && (footer_gc || footer_prune) {
        let t = cx.tokens;
        ui.column().w_fill().children(|ui| {
            ui.row().w_fill().h(1.0).bg(t.border);
            ui.row()
                .w_fill()
                .px(16.0)
                .py(8.0)
                .items_center()
                .children(|ui| {
                    btn(
                        ui, cx, &st, None, "Maintenance…", "",
                        BtnKind::Secondary, BtnSize::Sm, false, None,
                        Some(Rc::new(|g: &mut CheckpointsFixtureState| {
                            g.maintenance_open = true;
                        })),
                    );
                });
        });
    }

    maintenance_dialog(ui, cx, &st);
    restore_group_dialog(ui, cx, &st);
    delete_dialog(ui, cx, &st);
}


/* --------------------------- live mount (#1815) ------------------------ */
//
// `render_live` is the mounted `CheckpointsSurface` — the read path
// only (repo filter → list → show → diff). The fixture's mutation
// chrome (create/save forms, restore/delete dialogs, maintenance
// footer) never mounts: the emitted capability carries an empty
// `mutation_commands`, and this renderer has no mutation branches at
// all. State lives in `SurfaceDataHost.checkpoints_ui`; every
// interactive element emits the same `click:*` records the host's
// `checkpoints_action` routes (`Checkpoints select:`, `Checkpoints
// open:`, `Checkpoints pick:`, `Checkpoints compare`, `Refresh
// checkpoints`, `Back to checkpoints:checkpoints`).

/// Props slot → the fixture's synchronous `Res<T>`: `idle` = never
/// fetched (`None`), `loading`/`ready`/`error` map one-to-one. The
/// payload round-trips through the same serde shapes the host
/// serialized (`CpSlot` props).
fn live_slot<T>(v: Option<&Value>) -> Option<Res<T>>
where
    T: serde::de::DeserializeOwned,
{
    let slot = v?;
    match slot.get("state")?.as_str()? {
        "idle" => None,
        "loading" => Some(Res::Loading),
        "ready" => slot
            .get("result")
            .and_then(|r| serde_json::from_value(r.clone()).ok())
            .map(Res::Ready),
        "error" => Some(Res::Failed(
            slot.get("error")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        )),
        _ => None,
    }
}

/// Live `btn` — the fixture button's chrome minus the fixture-state
/// action: activation pushes `click:{event}` and the host routes it.
/// The event fires only on real activation (unlike the fixture's
/// per-render record), matching `button::render`'s contract.
#[allow(clippy::too_many_arguments)]
fn live_btn(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: Option<&Sink>,
    label: &str,
    acc: &str,
    kind: BtnKind,
    size: BtnSize,
    disabled: bool,
    icon: Option<(IconName, f32)>,
    event: &str,
) {
    let t = cx.tokens;
    let (h, px, font, gap) = match size {
        BtnSize::Xs => (24.0, 7.0, 12.0, 4.0),
        BtnSize::Sm => (28.0, 9.0, 14.0, 6.0),
        BtnSize::IconXs => (24.0, 0.0, 12.0, 0.0),
    };
    let clear = cpui::Color::hex(0x000000).alpha(0.0);
    let (bg, fg, border) = match kind {
        BtnKind::Secondary => (Some(t.secondary), t.secondary_foreground, clear),
        BtnKind::Ghost => (None, t.foreground, clear),
        BtnKind::Destructive => (Some(t.destructive), cpui::Color::hex(0xffffff), t.destructive),
    };
    if let Some(sn) = sn {
        push(sn, label);
    }
    let a11y = if acc.is_empty() { label } else { acc };
    ui.stack().disabled(disabled).children(|ui| {
        let mut row = ui
            .row()
            .h(h)
            .when(size == BtnSize::IconXs, |r| r.w(24.0))
            .rounded(RADIUS)
            .items_center()
            .justify_center()
            .gap(gap)
            .px(px);
        if let Some(bg) = bg {
            row = row.bg(bg);
        }
        row = row.border(1.0, border);
        row = row.hover(move |s| match kind {
            BtnKind::Ghost => s.bg(t.accent),
            BtnKind::Secondary => s.bg(t.secondary.alpha(0.9)),
            BtnKind::Destructive => s.bg(t.destructive.alpha(0.9)),
        });
        if disabled {
            row = row.opacity(0.64);
        }
        let (_, response) = row.children_with_response(|ui| {
            if let Some((name, sz)) = icon {
                paint_glyph(ui, cx, name, sz, fg);
            }
            if !label.is_empty() {
                tx(ui, None, label, font, fg, Tx { medium: true, ..Tx::default() });
            }
        });
        if !disabled && response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .rounded(RADIUS)
            .aria_role(Role::Button)
            .aria_label(a11y.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        let activated = !disabled
            && (canvas.clicked()
                || ui.key_pressed_on(&canvas, Key::Space)
                || ui.key_pressed_on(&canvas, Key::Enter));
        if activated {
            cx.events.push(format!("click:{event}"));
        }
    });
}

/// Live `select_ctl` — the fixture select's chrome and in-flow popup,
/// emitting `click:Checkpoints open:{which}` on the trigger and
/// `click:Checkpoints pick:{which}:{index}` per option (index into
/// the emitted option order — the host resolves it identically).
#[allow(clippy::too_many_arguments)]
fn live_select(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: Option<&Sink>,
    which: &str,
    sel: &str,
    display: &str,
    options: &[(String, String)],
    width: Option<f32>,
    open: bool,
) {
    let t = cx.tokens;
    ui.overlay(Place::At(0.0, 0.0))
        .children(|ui| hidden(ui, Role::TextInput, ""));
    if let Some(sn) = sn {
        push(sn, display);
    }
    let list_label: String = options.iter().map(|(_, l)| l.clone()).collect();
    overlay_surface(ui, Role::ComboBox, which, width.is_none(), false, |ui| {
        let mut row = ui
            .row()
            .min_h(24.0)
            .px(8.0)
            .py(4.0)
            .gap(6.0)
            .rounded(6.0)
            .border(1.0, t.input)
            .bg(t.background)
            .items_center()
            .justify_between();
        if let Some(w) = width {
            row = row.w(w);
        }
        let (_, response) = row.children_with_response(|ui| {
            ui.row().gap(6.0).items_center().min_w(0.0).children(|ui| {
                tx(ui, None, display, 11.0, t.foreground, Tx { nowrap: true, ..Tx::default() });
            });
            paint_glyph(ui, cx, IconName::ChevronDown, 14.0, t.muted_foreground);
        });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let activated = response.clicked();
        if activated {
            cx.events.push(format!("click:Checkpoints open:{which}"));
        }
    });
    if !open {
        return;
    }
    overlay_surface(ui, Role::ListBox, &list_label, true, false, |ui| {
        ui.column()
            .w_fill()
            .min_w(128.0)
            .rounded(6.0)
            .border(1.0, t.border)
            .bg(t.popover)
            .p(4.0)
            .children(|ui| {
                for (index, (opt_value, opt_label)) in options.iter().enumerate() {
                    let selected = opt_value.as_str() == sel;
                    let label = opt_label.clone();
                    overlay_surface(ui, Role::ListBoxOption, &label, true, false, |ui| {
                        ui.stack().w_fill().children(|ui| {
                            let row = ui
                                .row()
                                .w_fill()
                                .px(8.0)
                                .py(6.0)
                                .gap(6.0)
                                .rounded(4.0)
                                .items_center();
                            let (_, response) = row.children_with_response(|ui| {
                                if selected {
                                    paint_glyph(ui, cx, IconName::Check, 14.0, t.muted_foreground);
                                }
                                tx(
                                    ui,
                                    None,
                                    &label,
                                    14.0,
                                    t.foreground,
                                    Tx { nowrap: true, ..Tx::default() },
                                );
                            });
                            if response.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            let activated = response.clicked();
                            if activated {
                                cx.events
                                    .push(format!("click:Checkpoints pick:{which}:{index}"));
                            }
                            ui.canvas(Sizing::FILL, Sizing::FILL)
                                .aria_role(Role::ListBoxOption)
                                .aria_label(label.clone())
                                .paint(|_| {});
                        });
                    });
                }
            });
    });
}

/// Live `checkpoint_list` — same rows/meta/badges as the fixture;
/// activation emits `click:Checkpoints select:{id}` (the host
/// toggles: re-selecting the open row is the "back to list" path).
fn live_checkpoint_list(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: &Sink,
    result: &CheckpointsListResult,
    selected_id: Option<&str>,
) {
    let t = cx.tokens;
    ui.column().w_fill().max_h(288.0).gap(2.0).children(|ui| {
        for entry in &result.checkpoints {
            let selected = Some(entry.id.as_str()) == selected_id;
            let title = checkpoint_title(entry);
            let meta = format!(
                "{} · {}{}",
                repo_label(&entry.repo_root),
                format_time(Some(&entry.created_at)),
                entry
                    .branch
                    .as_deref()
                    .map(|b| format!(" · {b}"))
                    .unwrap_or_default()
            );
            let mut acc = title.clone();
            acc.push_str(&meta);
            if let Some(g) = &entry.group_id {
                acc.push_str(g);
            }
            if entry.kind != "manual" {
                acc.push_str(&kind_label(&entry.kind));
            }
            if !entry.submodules.is_empty() {
                acc.push_str("submodules");
            }
            ui.stack().w_fill().min_w(0.0).children(|ui| {
                let row = ui
                    .row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .gap(8.0)
                    .rounded(2.0)
                    .px(6.0)
                    .py(6.0)
                    .when(selected, |r| r.bg(t.accent));
                let (_, response) = row.children_with_response(|ui| {
                    ui.column().w_fill().min_w(0.0).children(|ui| {
                        tx(
                            ui, Some(sn), &title, 12.0, t.foreground,
                            Tx { medium: true, nowrap: true, ..Tx::default() },
                        );
                        tx(
                            ui, Some(sn), &meta, 11.0, t.muted_foreground,
                            Tx { mono: true, nowrap: true, ..Tx::default() },
                        );
                    });
                    if let Some(gid) = &entry.group_id {
                        tx(
                            ui, Some(sn), gid, 11.0, t.muted_foreground,
                            Tx { mono: true, nowrap: true, ..Tx::default() },
                        );
                    }
                    if entry.kind != "manual" {
                        kind_badge(ui, sn, &entry.kind, cx);
                    }
                    if !entry.submodules.is_empty() {
                        ptxt(ui, sn, "submodules", 11.0, t.muted_foreground);
                    }
                });
                if response.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                let activated = response.clicked();
                ui.canvas(Sizing::FILL, Sizing::FILL)
                    .aria_role(Role::Button)
                    .aria_label(acc.clone())
                    .paint(|_| {});
                if activated {
                    cx.events.push(format!("click:Checkpoints select:{}", entry.id));
                }
            });
        }
        if result.truncated {
            let text = format!(
                "showing {} of {} — raise the limit or narrow the repo filter",
                result.count, result.total
            );
            note(ui, Some(sn), &text, Tone::Muted, cx);
        }
    });
}

/// Live `checkpoint_detail` — the read half only: entry id, the `dl`
/// metadata block with the `ref` exists/missing badge, the `show`
/// slot's stat/files blocks, and the missing-ref warning. Mutation
/// buttons, plan preview and dialogs are fixture-only.
fn live_checkpoint_detail(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: &Sink,
    entry: &CheckpointEntry,
    show_res: &Option<Res<CheckpointShowResult>>,
) {
    let t = cx.tokens;
    let ref_missing = match show_res {
        Some(Res::Ready(s)) => s.ref_.as_ref().map(|r| !r.exists).unwrap_or(false),
        _ => false,
    };
    let show_auto = match show_res {
        Some(Res::Ready(s)) => s.auto_captures.clone(),
        _ => None,
    };

    ui.column().w_fill().min_w(0.0).gap(8.0).children(|ui| {
        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
            ui.row().w_fill().min_w(0.0).children(|ui| {
                tx(
                    ui, Some(sn), &entry.id, 11.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
        });

        ui.column().w_fill().gap(4.0).children(|ui| {
            dl_row(ui, sn, cx, "repo", |ui| {
                tx(
                    ui, Some(sn), &entry.repo_root, 12.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
            dl_row(ui, sn, cx, "ref", |ui| {
                ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                    tx(
                        ui, Some(sn), &entry.ref_, 12.0, t.foreground,
                        Tx { mono: true, nowrap: true, ..Tx::default() },
                    );
                    if let Some(Res::Ready(show)) = show_res {
                        if let Some(r) = &show.ref_ {
                            let (status, badge) = if r.exists {
                                ("ok", "exists")
                            } else {
                                ("warning", "ref missing")
                            };
                            status_badge(ui, sn, status, badge, cx);
                        }
                    }
                });
            });
            dl_row(ui, sn, cx, "commit", |ui| {
                tx(
                    ui, Some(sn), &entry.commit, 12.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
            dl_row(ui, sn, cx, "head", |ui| {
                let head = match &entry.branch {
                    Some(b) => format!("{} ({b})", entry.head_sha),
                    None => format!("{} (detached)", entry.head_sha),
                };
                tx(
                    ui, Some(sn), &head, 12.0, t.foreground,
                    Tx { mono: true, nowrap: true, ..Tx::default() },
                );
            });
            dl_row(ui, sn, cx, "created", |ui| {
                let when = format_time(Some(&entry.created_at));
                ptxt(ui, sn, &when, 12.0, t.foreground);
            });
            dl_row(ui, sn, cx, "kind", |ui| {
                kind_badge(ui, sn, &entry.kind, cx);
            });
            if let Some(gid) = &entry.group_id {
                let gid = gid.clone();
                dl_row(ui, sn, cx, "group", move |ui| {
                    tx(
                        ui, Some(sn), &gid, 12.0, t.foreground,
                        Tx { mono: true, nowrap: true, ..Tx::default() },
                    );
                });
            }
            if let Some(label) = &entry.label {
                let label = label.clone();
                dl_row(ui, sn, cx, "label", move |ui| {
                    ptxt(ui, sn, &label, 12.0, t.foreground);
                });
            }
        });

        auto_note(ui, Some(sn), show_auto.as_ref(), cx);

        if ref_missing {
            note(
                ui, Some(sn),
                "The hidden ref no longer exists — the state entry is still shown honestly; the checkpoint payload may be gone.",
                Tone::Warning, cx,
            );
        }

        match show_res {
            None | Some(Res::Loading) => loading_rows_n(ui, sn, "Loading checkpoint", 3, cx),
            Some(Res::Failed(e)) => {
                note(ui, Some(sn), &format!("checkpoint unavailable: {e}"), Tone::Error, cx)
            }
            Some(Res::Ready(show)) => {
                if let Some(summary) = &show.summary {
                    group_header(
                        ui, sn, "Stat",
                        if summary.truncated { Some("(truncated)") } else { None },
                        cx,
                    );
                    pre_block(ui, sn, &summary.output, cx);
                } else if let Some(e) = &show.summary_error {
                    note(ui, Some(sn), &format!("stat unavailable: {e}"), Tone::Error, cx);
                }
                if let Some(files) = &entry.files_summary {
                    group_header(
                        ui, sn, "Changed files",
                        if entry.files_summary_truncated {
                            Some("(truncated)")
                        } else {
                            None
                        },
                        cx,
                    );
                    pre_block(ui, sn, files, cx);
                }
                if !entry.submodules.is_empty() {
                    let text = format!(
                        "submodule gitlinks recorded (worktree contents not captured): {}",
                        entry.submodules.join(", ")
                    );
                    note(ui, Some(sn), &text, Tone::Muted, cx);
                }
            }
        }
    });
}

/// Live `diff_pane` — A/B selects (`HEAD` + listed checkpoints),
/// the Compare button and the bounded patch block. Side changes
/// clear the result host-side; `diff` unsupported renders the
/// fixture's unsupported note instead of the controls.
#[allow(clippy::too_many_arguments)]
fn live_diff_pane(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: &Sink,
    entries: &[CheckpointEntry],
    side_a: &str,
    side_b: &str,
    diff_res: &Option<Res<CheckpointDiffResult>>,
    open_a: bool,
    open_b: bool,
    diff_supported: Option<bool>,
) {
    let options: Vec<(String, String)> = std::iter::once(("HEAD".to_string(), "HEAD".to_string()))
        .chain(entries.iter().map(|e| (e.id.clone(), checkpoint_title(e))))
        .collect();
    let t = cx.tokens;

    ui.column().w_fill().gap(8.0).children(|ui| {
        if diff_supported == Some(false) {
            note(
                ui, Some(sn),
                &format!("{UNSUPPORTED_TEXT} (diff)"),
                Tone::Muted, cx,
            );
            return;
        }
        let loading = matches!(diff_res, Some(Res::Loading));
        ui.row().w_fill().items_end().gap(8.0).children(|ui| {
            ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                label(ui, sn, "A", cx);
                let display_a = options
                    .iter()
                    .find(|(v, _)| v == side_a)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| side_a.to_string());
                live_select(
                    ui, cx, Some(sn), "diffA", side_a, &display_a, &options, None, open_a,
                );
            });
            ptxt(ui, sn, "→", 12.0, t.muted_foreground);
            ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                label(ui, sn, "B", cx);
                let display_b = options
                    .iter()
                    .find(|(v, _)| v == side_b)
                    .map(|(_, l)| l.clone())
                    .unwrap_or_else(|| side_b.to_string());
                live_select(
                    ui, cx, Some(sn), "diffB", side_b, &display_b, &options, None, open_b,
                );
            });
            live_btn(
                ui, cx, Some(sn),
                if loading { "Comparing…" } else { "Compare" },
                "", BtnKind::Secondary, BtnSize::Xs,
                loading || side_a == side_b || (side_a == "HEAD" && side_b == "HEAD"),
                None, "Checkpoints compare",
            );
        });
        if side_a == side_b {
            note(ui, Some(sn), "pick two different sides", Tone::Muted, cx);
        }
        match diff_res {
            Some(Res::Failed(e)) => {
                note(ui, Some(sn), &format!("diff unavailable: {e}"), Tone::Error, cx)
            }
            Some(Res::Ready(result)) => {
                if result.truncated {
                    let text = format!(
                        "patch truncated at {} bytes — narrow the selection or raise --max-bytes via the CLI for the full diff",
                        result.bytes
                    );
                    note(ui, Some(sn), &text, Tone::Muted, cx);
                }
                let patch = if result.patch.is_empty() {
                    "(empty diff)"
                } else {
                    result.patch.as_str()
                };
                pre_block(ui, sn, patch, cx);
                auto_note(ui, Some(sn), result.auto_captures.as_ref(), cx);
            }
            _ => {}
        }
    });
}

/// The mounted Checkpoints surface — capability tri-state →
/// repo-filtered list → selected `show` detail → A/B diff. Read-only
/// by construction: no mutation sections, dialogs or footer exist on
/// this path.
pub fn render_live(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let sn = Sink::default();
    let cap = match props.get("cap") {
        // Absent key = the capability probe is still in flight.
        None => CapState::Probing,
        Some(Value::Null) => CapState::Unavailable,
        Some(v) => CapState::Ready(cap_from_fixture(v)),
    };
    let repo = props.get("repo").and_then(Value::as_str).map(str::to_string);
    let repos: Vec<String> = props
        .get("repos")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let selected_id = props.get("selected").and_then(Value::as_str).map(str::to_string);
    let list_res = live_slot::<CheckpointsListResult>(props.get("list"));
    let show_res = live_slot::<CheckpointShowResult>(props.get("show"));
    let diff_res = live_slot::<CheckpointDiffResult>(props.get("diff"));
    let diff_a = props
        .get("diffA")
        .and_then(Value::as_str)
        .unwrap_or("HEAD")
        .to_string();
    let diff_b = props
        .get("diffB")
        .and_then(Value::as_str)
        .unwrap_or("HEAD")
        .to_string();
    let open_select = props.get("openSelect").and_then(Value::as_str);

    ui.column()
        .w_fill()
        .min_h(0.0)
        .gap(16.0)
        .p(24.0)
        .children(|ui| {
            drop(
                ui.text(
                    "Worktree checkpoints from the rebuildup.checkpoints plugin — synthetic commits under hidden git refs."
                        .to_string(),
                )
                .text_size(12.0)
                .text_color(cx.tokens.muted_foreground),
            );

            match &cap {
                CapState::Unavailable => {
                    ui.column()
                        .w_fill()
                        .py(24.0)
                        .items_center()
                        .gap(8.0)
                        .children(|ui| {
                            drop(
                                ui.text("Checkpoints plugin unavailable".to_string())
                                    .text_size(14.0)
                                    .font_semibold()
                                    .text_color(cx.tokens.foreground)
                                    .text_align(cpui::Align::Center)
                                    .w_fill(),
                            );
                            drop(
                                ui.text(
                                    "Install or enable rebuildup.checkpoints on this host and reopen."
                                        .to_string(),
                                )
                                .text_size(12.0)
                                .text_color(cx.tokens.muted_foreground)
                                .text_align(cpui::Align::Center)
                                .w_fill(),
                            );
                        });
                }
                CapState::Probing => {
                    loading_rows_n(ui, &sn, "Checking plugin capabilities", 4, cx);
                }
                CapState::Ready(cap) => {
                    // `CapabilityLookup` — `Some(Some(cap))` for the
                    // ready branch.
                    let lookup = Some(Some(cap));
                    let diff_supported = supports(lookup, "diff");

                    let list_res2 = list_res.clone();
                    let list_entries: Vec<CheckpointEntry> = match &list_res {
                        Some(Res::Ready(l)) => l.checkpoints.clone(),
                        _ => Vec::new(),
                    };
                    let list_count = match &list_res {
                        Some(Res::Ready(l)) => Some(l.count),
                        _ => None,
                    };
                    let list_auto = match &list_res {
                        Some(Res::Ready(l)) => l.auto_captures.clone(),
                        _ => None,
                    };
                    let list_loading = matches!(list_res, Some(Res::Loading));
                    // `selectedEntry` — only a selection still present
                    // in the current list resolves (the host evicts
                    // vanished ids, this is the render-side guard).
                    let selected_entry = list_entries
                        .iter()
                        .find(|e| Some(e.id.as_str()) == selected_id.as_deref())
                        .cloned();
                    let detail_title = selected_entry
                        .as_ref()
                        .map(checkpoint_title)
                        .unwrap_or_else(|| "Checkpoint".to_string());
                    // `show` only renders for the selected entry — a
                    // stale slot for another id is ignored.
                    let entry_show = if selected_entry.is_some() {
                        show_res.clone()
                    } else {
                        None
                    };

                    ui.row().w_fill().items_start().gap(16.0).children(|ui| {
                        ui.column().w_fill().min_w(0.0).gap(16.0).children(|ui| {
                            details_section(
                                ui, cx, true, "Checkpoints", list_count,
                                |ui, cx| {
                                    live_btn(
                                        ui, cx, None, "", "Refresh checkpoints",
                                        BtnKind::Ghost, BtnSize::IconXs, list_loading,
                                        Some((IconName::Refresh, 16.0)),
                                        "Refresh checkpoints",
                                    );
                                },
                                |ui, sn, cx| {
                                    // Repo switcher — "All
                                    // repositories" + the roots seen
                                    // in list documents (`repos`
                                    // prop, already sorted).
                                    let repo_options: Vec<(String, String)> =
                                        std::iter::once((
                                            String::new(),
                                            "All repositories".to_string(),
                                        ))
                                        .chain(repos.iter().map(|r| {
                                            (r.clone(), repo_label(r))
                                        }))
                                        .collect();
                                    let repo_display = repo
                                        .as_deref()
                                        .map(repo_label)
                                        .unwrap_or_else(|| "All repositories".to_string());
                                    live_select(
                                        ui, cx, Some(sn), "repo",
                                        repo.as_deref().unwrap_or(""),
                                        &repo_display, &repo_options, None,
                                        open_select == Some("repo"),
                                    );
                                    auto_note(ui, Some(sn), list_auto.as_ref(), cx);
                                    match &list_res2 {
                                        None => {}
                                        Some(Res::Loading) => {
                                            loading_rows_n(ui, sn, "Loading checkpoints", 5, cx)
                                        }
                                        Some(Res::Failed(e)) => note(
                                            ui, Some(sn),
                                            &format!("checkpoints unavailable: {e}"),
                                            Tone::Error, cx,
                                        ),
                                        Some(Res::Ready(result)) => {
                                            if result.checkpoints.is_empty() {
                                                surface_empty(
                                                    ui, sn, "No checkpoints recorded",
                                                    None, 24.0, cx,
                                                );
                                            } else {
                                                live_checkpoint_list(
                                                    ui, cx, sn, result,
                                                    selected_id.as_deref(),
                                                );
                                            }
                                        }
                                    }
                                },
                            );
                        });
                        ui.column().w_fill().min_w(0.0).gap(16.0).children(|ui| {
                            let selected_entry2 = selected_entry.clone();
                            let entry_show2 = entry_show.clone();
                            details_section(
                                ui, cx, true, &detail_title, None,
                                |_, _| {},
                                |ui, sn, cx| match &selected_entry2 {
                                    Some(entry) => live_checkpoint_detail(
                                        ui, cx, sn, entry, &entry_show2,
                                    ),
                                    None => surface_empty(
                                        ui, sn,
                                        "Select a checkpoint to inspect it",
                                        None, 16.0, cx,
                                    ),
                                },
                            );
                            let list_entries2 = list_entries.clone();
                            details_section(
                                ui, cx, false, "Diff", None,
                                |_, _| {},
                                |ui, sn, cx| {
                                    // `defaultA = selectedEntry?.id
                                    // ?? null` — the host already
                                    // re-based `diffA` on selection;
                                    // render the props verbatim.
                                    live_diff_pane(
                                        ui, cx, sn, &list_entries2,
                                        &diff_a, &diff_b, &diff_res,
                                        open_select == Some("diffA"),
                                        open_select == Some("diffB"),
                                        diff_supported,
                                    );
                                },
                            );
                        });
                    });
                }
            }
        });
}
