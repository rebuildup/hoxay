//! Dialog view-models — the `ui.dialogs` surface of
//! `docs/migration/contracts/ui-shell.md`.
//!
//! TS sources: `src/components/dialogs/RenameDialog.tsx`, the inline
//! confirm-close flow in `src/shell/chrome/WorkspaceSidebar.tsx` (issue #657),
//! and the remaining dialog suite ported for issue #667:
//! `src/components/dialogs/MachineDialog.tsx`, `PaneDetailsDialog.tsx`,
//! `PaneMessageDialog.tsx`, `PaneCopyDialog.tsx` (+ `src/lib/
//! reportCopy.ts`, `src/lib/pane/diagnostics.ts`),
//! `src/components/plugins/code/WorktreesSurface.tsx` (the #333 docked surface,
//! rendered here as a modal — the right panel currently hosts plugin
//! surfaces only)
//! and the `src/components/plugins/code/GitSurface.tsx` + `src/shell/plugins/code/git.ts`
//! source-control workflow (changes/commit sections — the history/
//! compare/sync/PR sections are a documented remainder).
//!
//! These structs are the *model* half: field state, submit planning
//! and doc projections. All bridge I/O (RPC correlation, plugin_call
//! frames, clipboard writes) lives in `app_view.rs`.

use serde_json::Value;

use crate::artifacts::ArtifactsDialog;
use crate::automations::AutomationsDialog;
use crate::conversations::ConversationsDialog;
use crate::handoffs::HandoffDialog;
use crate::machines::MachinesDialog;
use crate::mcp::McpDialog;
use crate::checkpoints::CheckpointsDialog;
use crate::controls::{self, ControlsDialog};
use crate::project_scripts::ProjectScriptsDialog;
use crate::projects::ProjectsDialog;
use crate::secrets::SecretsDialog;
use crate::textgen::TextgenDialog;
use crate::usage::UsageDialog;
use crate::report_copy::{self, ReportCandidate, ScrollbackInput, TranscriptEvent, TranscriptSession};
use crate::git::{
    self, GitCapability, GitCompareResult, GitDiffResult, GitFilesResult, GitLogCommit,
    GitPrListResult, GitPrStatusResult, GitPrViewResult, GitRemoteResult, GitStatusState,
};
use protocol_codec::{PaneInfo, PaneProcessInfo, WorktreeListEntry};

/// `RenameTarget` in `src/components/dialogs/RenameDialog.tsx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameTarget {
    pub kind: RenameKind,
    /// workspace_id / tab_id / pane_id depending on `kind`.
    pub id: String,
    /// Current display label — seeds the input value.
    pub label: String,
}

/// `RenameTarget["kind"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameKind {
    Workspace,
    Tab,
    Pane,
}

impl RenameKind {
    /// `METHOD` record — the herdr RPC each kind issues.
    pub fn rpc_method(self) -> &'static str {
        match self {
            RenameKind::Workspace => "workspace.rename",
            RenameKind::Tab => "tab.rename",
            RenameKind::Pane => "pane.rename",
        }
    }

    /// `PARAM_KEY` record — the params object key carrying the id.
    pub fn param_key(self) -> &'static str {
        match self {
            RenameKind::Workspace => "workspace_id",
            RenameKind::Tab => "tab_id",
            RenameKind::Pane => "pane_id",
        }
    }

    /// `target?.kind` as printed in the dialog title
    /// (`Rename {kind}`).
    pub fn noun(self) -> &'static str {
        match self {
            RenameKind::Workspace => "workspace",
            RenameKind::Tab => "tab",
            RenameKind::Pane => "pane",
        }
    }
}

/// The rename dialog's submit payload — `submit()` in RenameDialog.tsx:
/// trimmed label; empty closes without an RPC.
pub fn rename_submit(target: &RenameTarget, value: &str) -> Option<(String, serde_json::Value)> {
    let label = value.trim();
    if label.is_empty() {
        return None;
    }
    Some((
        target.kind.rpc_method().to_string(),
        serde_json::json!({ target.kind.param_key(): target.id, "label": label }),
    ))
}

/* ---------------------------- machine dialog --------------------------- */

/// `MachineDialogState["mode"]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachineDialogMode {
    Add,
    Rename,
    Remove,
}

impl MachineDialogMode {
    /// `titles` record.
    pub fn title(self) -> &'static str {
        match self {
            MachineDialogMode::Add => "Add machine",
            MachineDialogMode::Rename => "Rename machine",
            MachineDialogMode::Remove => "Remove machine",
        }
    }

    /// `descriptions` record.
    pub fn description(self) -> &'static str {
        match self {
            MachineDialogMode::Add => {
                "Save an SSH endpoint in herdr's machine registry. herdr machine add may ask for approval in your terminal."
            }
            MachineDialogMode::Rename => "The label shown in the sidebar and settings.",
            MachineDialogMode::Remove => {
                "Removes the saved SSH endpoint from herdr's registry. Running sessions are disconnected; panes on that machine are not killed."
            }
        }
    }

    /// Footer button label (`busy` handled by the view).
    pub fn submit_label(self) -> &'static str {
        match self {
            MachineDialogMode::Add => "Add machine",
            MachineDialogMode::Rename => "Rename",
            MachineDialogMode::Remove => "Remove",
        }
    }
}

/// `MachineDialog` state — `machine_*` frames correlate through the
/// same `rpc_result` channel (`machineCommand` in api.ts).
#[derive(Debug, Clone, PartialEq)]
pub struct MachineDialog {
    pub mode: MachineDialogMode,
    /// Registry id for rename/remove; empty for add.
    pub machine_id: String,
    /// `machine.label` — seeds the rename input, quoted in remove copy.
    pub machine_label: String,
    /// `machine.target` — optional suffix in the remove description.
    pub machine_target: Option<String>,
    pub label: String,
    pub target: String,
    pub session: String,
    pub busy: bool,
    pub error: Option<String>,
    /// The in-flight `machine_*` frame's correlation id (`None` idle).
    pub request_id: Option<String>,
}

/// What `submit()` decided — the TS closure's three outcomes.
#[derive(Debug, Clone, PartialEq)]
pub enum MachineAction {
    /// Stay open with this error text (add validation).
    Reject(&'static str),
    /// Close without a frame (rename no-op: empty or unchanged).
    Close,
    /// Send this client frame; the view marks `busy` and awaits the
    /// correlated `rpc_result`.
    Send(Value),
}

/// `submit()` in MachineDialog.tsx. `frame_id` is the caller-chosen
/// correlation id embedded in the emitted frame.
pub fn machine_submit(d: &MachineDialog, frame_id: &str) -> MachineAction {
    match d.mode {
        MachineDialogMode::Add => {
            let label = d.label.trim();
            let target = d.target.trim();
            if label.is_empty() || target.is_empty() {
                return MachineAction::Reject("Label and target are required.");
            }
            let mut frame = serde_json::json!({
                "type": "machine_add",
                "id": frame_id,
                "label": label,
                "target": target,
            });
            let session = d.session.trim();
            if !session.is_empty() {
                frame["session"] = Value::String(session.to_string());
            }
            MachineAction::Send(frame)
        }
        MachineDialogMode::Rename => {
            let trimmed = d.label.trim();
            if trimmed.is_empty() || trimmed == d.machine_label {
                return MachineAction::Close;
            }
            MachineAction::Send(serde_json::json!({
                "type": "machine_update",
                "id": frame_id,
                "machine": d.machine_id,
                "label": trimmed,
            }))
        }
        MachineDialogMode::Remove => MachineAction::Send(serde_json::json!({
            "type": "machine_remove",
            "id": frame_id,
            "machine": d.machine_id,
        })),
    }
}

/* --------------------------- pane message ------------------------------ */

/// `PaneMessageDialog` state.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneMessageDialog {
    pub machine: String,
    pub pane_id: String,
    /// `Boolean(pane?.agent)` — selects `agent.prompt` vs send_text+keys.
    pub is_agent: bool,
    /// `pane.agent` — quoted in the description for agent panes.
    pub agent: Option<String>,
    pub text: String,
    pub sending: bool,
    /// Submit failure text (`error.message` of the failed stage).
    pub error: Option<String>,
    /// Outstanding RPC stage for the non-agent two-call sequence
    /// (`pane.send_text` → `pane.send_keys`), mirroring the TS awaits.
    pub pending_stage: Option<MessageStage>,
}

/// The non-agent submit is two sequential RPCs; agent is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageStage {
    /// `pane.send_text` issued, awaiting result.
    SendText,
    /// `pane.send_text` ok, `pane.send_keys` issued.
    SendKeys,
}

/// `submit()`'s RPC plan — `None` for the trimmed-empty no-op. The view
/// issues the calls in order (send_text result gates send_keys, like
/// the TS `await` chain).
pub fn pane_message_plan(
    pane_id: &str,
    is_agent: bool,
    text: &str,
) -> Option<Vec<(String, Value)>> {
    let value = text.trim();
    if value.is_empty() {
        return None;
    }
    if is_agent {
        return Some(vec![(
            "agent.prompt".to_string(),
            serde_json::json!({ "target": pane_id, "text": value }),
        )]);
    }
    Some(vec![
        (
            "pane.send_text".to_string(),
            serde_json::json!({ "pane_id": pane_id, "text": value }),
        ),
        (
            "pane.send_keys".to_string(),
            serde_json::json!({ "pane_id": pane_id, "keys": ["enter"] }),
        ),
    ])
}

/* ---------------------------- pane details ----------------------------- */

/// `usePaneDiagnostics` result fields — each fetch fails independently
/// so older herdr versions degrade field by field (issue #390/#113).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaneDetailsDialog {
    pub machine: String,
    pub pane_id: String,
    pub is_agent: bool,
    /// The source `PaneInfo` — the identity fields section renders
    /// verbatim (workspace/tab/pane/terminal/title/label/agent/cwd/…).
    pub info: PaneInfo,
    /// `res.process_info` — rendered field-by-field like the TS
    /// `PaneProcessInfo` rows.
    pub process_info: Option<PaneProcessInfo>,
    /// `pane.process_info` failure text (`error.message`).
    pub process_error: Option<String>,
    /// `res.explain` object — filtered to scalar entries at render.
    pub explain: Option<Value>,
    /// `res.read.text` — recent agent output (`agent.read`, 30 lines).
    pub recent_output: Option<String>,
    pub output_truncated: bool,
}

/* ----------------------------- pane copy ------------------------------- */

/// Copy-report dialog copy state (`"idle" | "copied" | "error"`).
#[derive(Debug, Clone, PartialEq)]
pub enum CopyState {
    Idle,
    Copied,
    Error(String),
}

/// The bounded transcript paging continuation (`readTranscript` in
/// PaneCopyDialog.tsx): up to `TRANSCRIPT_MAX_PAGES` pages of
/// `TRANSCRIPT_PAGE_LIMIT` events.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptLoad {
    pub events: Vec<TranscriptEvent>,
    /// Last non-null session seen across pages.
    pub session: Option<TranscriptSession>,
    pub cursor: Option<String>,
    pub pages: u32,
    /// Terminal state reached (candidates built or a note recorded).
    pub finished: bool,
}

/// `PaneCopyDialog` state — candidates load once on open; scrollback
/// candidates rebuild live when the user edits the patterns.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneCopyDialog {
    pub machine: String,
    pub pane_id: String,
    /// `pane?.agent != null && !== ""` — gates the agent.read fallback.
    pub is_agent: bool,
    /// Transcript + agent.read candidates computed at load (scrollback
    /// candidates are rebuilt live — see `scroll_candidates`).
    pub candidates: Vec<ReportCandidate>,
    /// Live-engine scrollback texts for pattern rebuilds; `None` fields
    /// when the surface is unmounted/unreadable.
    pub scrollback: ScrollbackInput,
    /// Per-source failure/skip reasons, rendered verbatim.
    pub notes: Vec<String>,
    /// Initial load still in flight (transcript paging or agent.read).
    pub pending: bool,
    /// Transcript paging continuation — `Some` while pages remain.
    pub transcript: Option<TranscriptLoad>,
    pub selected_id: Option<String>,
    /// "clean copy" toggle — `stripDisplayNoise` on/off.
    pub clean: bool,
    pub copy_state: CopyState,
    /// Custom range patterns — seeded from terminal settings and
    /// persisted on every edit (`persistPatterns`).
    pub start_pattern: String,
    pub end_pattern: String,
}

impl PaneCopyDialog {
    /// The `useMemo` merge: load-time transcript/agent_read candidates
    /// plus freshly built scrollback candidates for the current
    /// pattern fields.
    pub fn all_candidates(&self) -> (Vec<ReportCandidate>, report_copy::PatternStatus) {
        let scroll = report_copy::build_scrollback_candidates(
            &self.scrollback,
            (&self.start_pattern, &self.end_pattern),
        );
        let mut out: Vec<ReportCandidate> = self
            .candidates
            .iter()
            .filter(|c| {
                c.source == report_copy::CandidateSource::Transcript
                    || c.source == report_copy::CandidateSource::AgentRead
            })
            .cloned()
            .collect();
        out.extend(scroll.candidates);
        (out, scroll.pattern_status)
    }

    /// `selected` — the picked candidate, falling back to the first
    /// (TS `candidates.find(...) ?? candidates[0] ?? null`).
    pub fn selected<'a>(&'a self, candidates: &'a [ReportCandidate]) -> Option<&'a ReportCandidate> {
        candidates
            .iter()
            .find(|c| Some(c.id.as_str()) == self.selected_id.as_deref())
            .or_else(|| candidates.first())
    }

    /// `displayText` — clean copy strips frame rows; raw is verbatim.
    pub fn display_text(&self, candidate: &ReportCandidate) -> String {
        if self.clean {
            report_copy::strip_display_noise(&candidate.text)
        } else {
            candidate.text.clone()
        }
    }
}

/* ---------------------------- worktrees -------------------------------- */

/// `listState` phases — the TS keyed-by-request loading/error/ready.
#[derive(Debug, Clone, PartialEq)]
pub enum WorktreesPhase {
    /// First `worktree.list` in flight.
    Loading,
    /// List resolved — `entries`/`source` populated.
    Ready,
    /// `worktree.list` failed — `list_error` carries the message.
    Failed,
}

/// The remove confirm (`confirmRemove` + `forceRemove`) — a real
/// modal inside the surface in TS; nested state here.
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeRemoveConfirm {
    pub entry: WorktreeListEntry,
    pub force: bool,
}

/// `WorktreesSurface` as a dialog — same `worktree.list`/`open`/
/// `create`/`remove` RPCs and the same gating (`removable` requires
/// `open_workspace_id` + `is_linked_worktree`).
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreesDialog {
    pub machine: String,
    /// The workspace the dialog was opened for — fallback
    /// `source_workspace_id` when the list result names none.
    pub workspace_id: Option<String>,
    /// `listParams` — `{"workspace_id": …}` or `{"cwd": …}`, resolved
    /// at open exactly like the TS `useMemo`; `None` = "not a git
    /// repository" empty state.
    pub list_params: Option<Value>,
    pub phase: WorktreesPhase,
    pub entries: Vec<WorktreeListEntry>,
    /// `result.source.source_workspace_id ?? workspace.workspace_id`.
    pub source_workspace_id: Option<String>,
    /// `result.source.repo_name ?? workspace.worktree.repo_name`.
    pub repo_name: Option<String>,
    /// `listError` — the list fetch failure.
    pub list_error: Option<String>,
    /// `error` — the last mutation failure.
    pub error: Option<String>,
    /// `busy` — the in-flight action key (`open:<path>`, `create`,
    /// `remove:<path>`), `None` when idle.
    pub busy: Option<String>,
    pub confirm_remove: Option<WorktreeRemoveConfirm>,
    /// Create form fields.
    pub branch: String,
    pub base: String,
    pub label: String,
    /// In-flight `worktree.list` rpc id (reloads reuse it).
    pub list_request_id: Option<String>,
}

impl WorktreesDialog {
    /// `entryTitle` — label → branch → path.
    pub fn entry_title(entry: &WorktreeListEntry) -> String {
        entry
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                entry
                    .branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| entry.path.clone())
            .unwrap_or_default()
    }

    /// `removable` — Remove only for `open_workspace_id` +
    /// `is_linked_worktree` entries.
    pub fn removable(entry: &WorktreeListEntry) -> bool {
        entry.open_workspace_id.is_some() && entry.is_linked_worktree == Some(true)
    }

    /// `openEntry` params — `worktree.open` `{workspace_id: source,
    /// path, focus: true}`; `None` without a source workspace.
    pub fn open_params(&self, entry: &WorktreeListEntry) -> Option<Value> {
        let source = self.source_workspace_id.as_deref()?;
        Some(serde_json::json!({
            "workspace_id": source,
            "path": entry.path,
            "focus": true,
        }))
    }

    /// `createWorktree` params — optional branch/base/label, `focus`.
    pub fn create_params(&self) -> Option<Value> {
        let source = self.source_workspace_id.as_deref()?;
        let mut params = serde_json::json!({ "workspace_id": source, "focus": true });
        let obj = params.as_object_mut()?;
        for (key, value) in [
            ("branch", self.branch.trim()),
            ("base", self.base.trim()),
            ("label", self.label.trim()),
        ] {
            if !value.is_empty() {
                obj.insert(key.to_string(), Value::String(value.to_string()));
            }
        }
        Some(params)
    }

    /// `removeEntry` params — `worktree.remove` is workspace-scoped:
    /// the entry's `open_workspace_id` + the force toggle.
    pub fn remove_params(&self, confirm: &WorktreeRemoveConfirm) -> Option<Value> {
        let workspace_id = confirm.entry.open_workspace_id.as_deref()?;
        Some(serde_json::json!({
            "workspace_id": workspace_id,
            "force": confirm.force,
        }))
    }

    /// `createDisabled` — the form can only fail when the repo is
    /// unresolvable or the list failed; mutations keep `result`
    /// non-null so they do not trip this (issue #417).
    pub fn create_disabled(&self) -> bool {
        self.busy.is_some()
            || self.source_workspace_id.is_none()
            || self.list_params.is_none()
            || (self.phase == WorktreesPhase::Failed
                && self.entries.is_empty()
                && (self.list_error.is_some() || self.error.is_some()))
    }
}

/* ------------------------------- git ----------------------------------- */

/// Capability probe state — TS `cap`: `undefined` probing, `null`
/// failed, object ready.
#[derive(Debug, Clone, PartialEq)]
pub enum GitCapState {
    Probing,
    Failed,
    Ready(GitCapability),
}

/// `files` section async state.
#[derive(Debug, Clone, PartialEq)]
pub enum GitFilesState {
    Idle,
    Loading,
    Ready(GitFilesResult),
    Error(String),
}

/// `diff` body async state (per selection + scope).
#[derive(Debug, Clone, PartialEq)]
pub enum GitDiffState {
    Idle,
    Loading,
    Ready(GitDiffResult),
    Error(String),
}

/// Shared mutation feedback (`useGitMutation`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitMutationFeedback {
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

/* ------------------------- #685: remaining sections ------------------- */

/// `Section` ids — the TS `SECTIONS` order (changes/commit/history/
/// compare/sync/pr).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSection {
    Changes,
    Commit,
    History,
    Compare,
    Sync,
    Prs,
}

impl GitSection {
    pub const ALL: [GitSection; 6] = [
        GitSection::Changes,
        GitSection::Commit,
        GitSection::History,
        GitSection::Compare,
        GitSection::Sync,
        GitSection::Prs,
    ];

    /// `SECTIONS[].label`.
    pub fn label(self) -> &'static str {
        match self {
            GitSection::Changes => "Changes",
            GitSection::Commit => "Commit",
            GitSection::History => "History",
            GitSection::Compare => "Compare",
            GitSection::Sync => "Sync",
            GitSection::Prs => "PRs",
        }
    }

    /// `SECTIONS[].id` — stable selector fragment.
    pub fn id(self) -> &'static str {
        match self {
            GitSection::Changes => "changes",
            GitSection::Commit => "commit",
            GitSection::History => "history",
            GitSection::Compare => "compare",
            GitSection::Sync => "sync",
            GitSection::Prs => "pr",
        }
    }
}

/// `HistorySection` state — first page + `Load more` continuation.
/// `loaded` marks the first fetch settled (success or error) so a
/// section re-entry does not refire; `loading`/`loading_more` are the
/// two in-flight flags the TS keeps separately.
#[derive(Debug, Clone, PartialEq)]
pub struct GitHistorySection {
    /// `limit` select value — one of `git::LOG_LIMITS`.
    pub limit: u32,
    pub commits: Vec<GitLogCommit>,
    pub has_more: bool,
    pub loaded: bool,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
}

impl Default for GitHistorySection {
    fn default() -> Self {
        Self {
            limit: 50,
            commits: Vec::new(),
            has_more: false,
            loaded: false,
            loading: false,
            loading_more: false,
            error: None,
        }
    }
}

/// `compare` fetch phases.
#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub enum GitCompareState {
    #[default]
    Idle,
    Loading,
    Ready(Box<GitCompareResult>),
    Error(String),
}


/// `CompareSection` state — `ran` mirrors the TS lazy first-run gate
/// (compare fires once when the section first opens, then only via
/// the Compare button or a refresh while `ran`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitCompareSection {
    pub base: String,
    pub head: String,
    pub ran: bool,
    pub state: GitCompareState,
}

/// `remote` list phases (`RemoteSyncBlock`).
#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub enum GitRemoteState {
    #[default]
    Idle,
    Loading,
    Ready(GitRemoteResult),
    Error(String),
}


/// `SyncSection` — the three `SurfaceDetailsSection` blocks with their
/// own `useGitMutation` feedback each (create/switch/upstream/fetch/
/// push), plus the lazy `remote` list.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitSyncSection {
    // Branch block.
    pub create_name: String,
    pub switch_after_create: bool,
    pub switch_name: String,
    pub create_mut: GitMutationFeedback,
    pub switch_mut: GitMutationFeedback,
    // Upstream block.
    pub upstream_ref: String,
    pub upstream_mut: GitMutationFeedback,
    // Remotes block.
    /// `loaded` doubles as "auto-load attempted" like the TS flag.
    pub remotes_loaded: bool,
    pub remotes: GitRemoteState,
    pub fetch_remote: String,
    pub prune: bool,
    pub push_remote: String,
    pub refspec: String,
    pub set_upstream: bool,
    pub force_with_lease: bool,
    pub fetch_mut: GitMutationFeedback,
    pub push_mut: GitMutationFeedback,
}

/// `pr` read phases — one per surface block (status/list/view).
#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub enum GitPrStatusState {
    #[default]
    Idle,
    Loading,
    Ready(Box<GitPrStatusResult>),
    Error(String),
}


#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub enum GitPrListState {
    #[default]
    Idle,
    Loading,
    Ready(GitPrListResult),
    Error(String),
}


#[derive(Debug, Clone, PartialEq)]
#[derive(Default)]
pub enum GitPrViewState {
    #[default]
    Idle,
    Loading,
    Ready(Box<GitPrViewResult>),
    Error(String),
}


/// `PrListState` — index into `git::PR_LIST_STATES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(Default)]
pub enum GitPrListFilter {
    #[default]
    Open,
    Closed,
    Merged,
    All,
}

impl GitPrListFilter {
    pub const ALL: [GitPrListFilter; 4] = [
        GitPrListFilter::Open,
        GitPrListFilter::Closed,
        GitPrListFilter::Merged,
        GitPrListFilter::All,
    ];

    /// `PR_LIST_STATES` value passed as `--state`.
    pub fn as_str(self) -> &'static str {
        match self {
            GitPrListFilter::Open => "open",
            GitPrListFilter::Closed => "closed",
            GitPrListFilter::Merged => "merged",
            GitPrListFilter::All => "all",
        }
    }

    /// The label the segmented control shows.
    pub fn label(self) -> &'static str {
        self.as_str()
    }
}


/// `ForgeSection` state — branch status, PR list (+filters), selected
/// view and the collapsible create form, each with its own feedback.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitPrSection {
    /// `--repo owner/name` override applied to every `pr` call.
    pub repo: String,
    pub status_loaded: bool,
    pub status: GitPrStatusState,
    pub list_filter: GitPrListFilter,
    /// `head` filter text — applied on Reload/Enter like the TS ref.
    pub head_filter: String,
    pub list_loaded: bool,
    pub list: GitPrListState,
    /// Selected PR number (`selected` in TS).
    pub selected: Option<f64>,
    /// Detail for `selected` — rendered only when the numbers match.
    pub view: GitPrViewState,
    /// Create form (`showCreate` + fields).
    pub show_create: bool,
    pub create_title: String,
    pub create_body: String,
    pub create_base: String,
    pub create_head: String,
    pub create_draft: bool,
    pub create_mut: GitMutationFeedback,
}

/// `GitSurface` as a dialog — all six `SECTIONS` behind a switcher.
/// The changes+commit workflow keeps its original fields; the
/// remaining sections each carry the state their TS counterpart
/// holds in component state.
#[derive(Debug, Clone, PartialEq)]
pub struct GitDialog {
    pub machine: String,
    pub pane_id: String,
    pub cap: GitCapState,
    pub status: GitStatusState,
    pub files: GitFilesState,
    /// Selected file path (`FileSelection`) — drives the diff fetch.
    pub selected_path: Option<String>,
    /// Diff scope toggle — `staged` flag for the diff fetch.
    pub diff_staged: bool,
    pub diff: GitDiffState,
    /// Active `SECTIONS` entry.
    pub section: GitSection,
    /// Commit form.
    pub message: String,
    pub allow_empty: bool,
    /// Shared busy/error/notice for stage/unstage/commit mutations.
    pub mutation: GitMutationFeedback,
    /// Manual refresh counter — bumped to refetch status/files and
    /// the active section's data (`refreshKey` in TS).
    pub refresh_key: u32,
    pub history: GitHistorySection,
    pub compare: GitCompareSection,
    pub sync: GitSyncSection,
    pub pr: GitPrSection,
}

impl GitDialog {
    /// `supports`/`supportsMutation` against the probed capability —
    /// `None` while probing (cap undefined), `Some(false)` on probe
    /// failure or unadvertised command.
    pub fn supports(&self, command: &str) -> Option<bool> {
        match &self.cap {
            GitCapState::Probing => None,
            GitCapState::Failed => Some(false),
            GitCapState::Ready(cap) => git::supports(Some(cap), command),
        }
    }

    pub fn supports_mutation(&self, command: &str) -> Option<bool> {
        match &self.cap {
            GitCapState::Probing => None,
            GitCapState::Failed => Some(false),
            GitCapState::Ready(cap) => git::supports_mutation(Some(cap), command),
        }
    }

    /// `canSubmit` — `-m` is required; `--allow-empty` never
    /// substitutes for a message.
    pub fn can_commit(&self) -> bool {
        !self.mutation.busy && !self.message.trim().is_empty()
    }

    /// `sectionsDisabled` — status failure disables every section
    /// (issue #417/#480).
    pub fn sections_disabled(&self) -> bool {
        matches!(
            self.status,
            GitStatusState::Unavailable { .. } | GitStatusState::RepoError { .. }
        )
    }

    /// `currentBranch`/`currentUpstream` for the sync + forge
    /// sections — `None` unless status is ready.
    pub fn current_branch(&self) -> Option<&str> {
        match &self.status {
            GitStatusState::Ready(s) => Some(s.branch.name.as_str()),
            _ => None,
        }
    }

    pub fn current_upstream(&self) -> Option<&str> {
        match &self.status {
            GitStatusState::Ready(s) => s.branch.upstream.as_deref(),
            _ => None,
        }
    }

    /// `canSubmit` for `pr create` — title required, mutation idle.
    pub fn can_create_pr(&self) -> bool {
        !self.pr.create_mut.busy && !self.pr.create_title.trim().is_empty()
    }
}

/* --------------------------- shared dialog ----------------------------- */

/// The modal dialog the shell currently shows — the GPUI counterpart
/// of the mounted `*Dialog` components. Exactly one at a time; it
/// renders above every other overlay.
#[derive(Debug, Clone, PartialEq)]
pub enum DialogState {
    /// Inline confirm from `WorkspaceSidebar.requestClose` — "Close
    /// workspace?" before `workspace.close` when the General setting
    /// is on and the workspace still has panes.
    ConfirmCloseWorkspace {
        machine: String,
        workspace_id: String,
        /// `workspaceTitle(...)` at request time — the confirm copy
        /// quotes it ("<title>" still has N panes…).
        title: String,
        pane_count: usize,
    },
    /// `RenameDialog` — `value` is the live input text (seeded with
    /// `target.label`, trimmed on submit).
    Rename {
        machine: String,
        target: RenameTarget,
        value: String,
    },
    /// `MachineDialog` — add/rename/remove via `machine_*` frames.
    Machine(Box<MachineDialog>),
    /// `PaneDetailsDialog` — read-only diagnostics.
    PaneDetails(Box<PaneDetailsDialog>),
    /// `PaneMessageDialog` — agent.prompt or send_text+enter.
    PaneMessage(Box<PaneMessageDialog>),
    /// `PaneCopyDialog` — structured copy candidates.
    PaneCopy(Box<PaneCopyDialog>),
    /// `WorktreesSurface` as a modal (the right panel currently hosts
    /// plugin surfaces only).
    Worktrees(Box<WorktreesDialog>),
    /// `GitSurface` as a modal — all six sections (issue #685).
    Git(Box<GitDialog>),
    /// `ConversationsSurface` as a modal (issue #716) — the
    /// `rebuildup.conversations` plugin surface; session/status truth
    /// lives in the view's `ConversationsStore`.
    Conversations(Box<ConversationsDialog>),
    /// `UsageSurface` as a modal (issue #716) — the
    /// `rebuildup.usage` plugin surface; machine status/quota truth
    /// lives in the view's `UsageStore`.
    Usage(Box<UsageDialog>),
    /// `HandoffsSurface` as a modal (issue #716) — the
    /// `rebuildup.handoff` plugin surface; machine status/list truth
    /// lives in the view's `HandoffStore`.
    Handoffs(Box<HandoffDialog>),
    /// `ArtifactsSurface` as a modal (issue #716) — the
    /// `rebuildup.artifacts` plugin surface; machine status/report
    /// truth lives in the view's `ArtifactsStore`.
    Artifacts(Box<ArtifactsDialog>),
    /// `TextGenSurface` as a modal (issue #716) — the
    /// `rebuildup.textgen` plugin surface; machine
    /// status/report truth lives in the view's `TextgenStore`.
    Textgen(Box<TextgenDialog>),
    /// `McpSurface` as a modal (issue #716) — the
    /// `rebuildup.mcp` diagnostics plugin surface; machine
    /// status/capability truth lives in the view's `McpStore`.
    Mcp(Box<McpDialog>),
    /// `AutomationsSurface` as a modal (issue #716) — the
    /// `rebuildup.automations` plugin surface; machine
    /// status/task truth lives in the view's `AutomationsStore`.
    Automations(Box<AutomationsDialog>),
    /// `SecretsSurface` as a modal (issue #716) — the
    /// `rebuildup.secrets` plugin surface; machine
    /// status/capability truth lives in the view's `SecretsStore`.
    Secrets(Box<SecretsDialog>),
    /// `ControlsSurface` as a modal (issue #716) — the
    /// status/capability truth lives in the view's `ControlsStore`.
    Controls(Box<ControlsDialog>),
    /// `CheckpointsSurface` as a modal (issue #716) — the
    /// `rebuildup.checkpoints` plugin surface; the capability probe
    /// cache lives in the view's `CheckpointsStore`.
    Checkpoints(Box<CheckpointsDialog>),
    /// `ProjectsSurface` as a modal (issue #716) — the
    /// `rebuildup.projects` registry surface; the capability probe
    /// cache lives in the view's `ProjectsStore` (shared with the
    /// scripts surface — same plugin/contract).
    Projects(Box<ProjectsDialog>),
    /// `ProjectScriptsSurface` as a modal (issue #716) — the
    /// `rebuildup.projects` `scripts *` surface; same shared
    /// `ProjectsStore` probe cache.
    ProjectScripts(Box<ProjectScriptsDialog>),
    /// `MachinesSurface` as a modal (issue #716) — the
    /// `rebuildup.machines` saved-machine inventory surface;
    /// per-machine state/capability live in the view's
    /// `MachinesStore`, live probe bookkeeping in this dialog.
    Machines(Box<MachinesDialog>),
}

impl DialogState {
    /// Stable id fragment for selectors (`dialog.confirm`,
    /// `dialog.rename`, …).
    pub fn kind_id(&self) -> &'static str {
        match self {
            DialogState::ConfirmCloseWorkspace { .. } => "confirm",
            DialogState::Rename { .. } => "rename",
            DialogState::Machine(_) => "machine",
            DialogState::PaneDetails(_) => "pane-details",
            DialogState::PaneMessage(_) => "pane-message",
            DialogState::PaneCopy(_) => "pane-copy",
            DialogState::Worktrees(_) => "worktrees",
            DialogState::Git(_) => "git",
            DialogState::Conversations(_) => "conversations",
            DialogState::Usage(_) => "usage",
            DialogState::Handoffs(_) => "handoffs",
            DialogState::Artifacts(_) => "artifacts",
            DialogState::Textgen(_) => "textgen",
            DialogState::Mcp(_) => "mcp",
            DialogState::Automations(_) => "automations",
            DialogState::Secrets(_) => "secrets",
            DialogState::Controls(_) => "controls",
            DialogState::Checkpoints(_) => "checkpoints",
            DialogState::Projects(_) => "projects",
            DialogState::ProjectScripts(_) => "project-scripts",
            DialogState::Machines(_) => "machines",
        }
    }

    /// Whether Esc/backdrop-close is currently blocked — the TS
    /// `onOpenChange={(open) => !open && !busy && onClose()}` guard on
    /// MachineDialog.
    pub fn close_blocked(&self) -> bool {
        match self {
            DialogState::Machine(d) => d.busy,
            // A busy controls operation form refuses close (the TS
            // `onOpenChange` guard on the operation `Dialog`).
            DialogState::Controls(d) => {
                d.busy_action
                    || match d.dialog {
                        Some(controls::ControlsDialogKind::Command) => {
                            d.command_form.run.busy
                        }
                        Some(controls::ControlsDialogKind::Interrupt) => {
                            d.interrupt_form.run.busy
                        }
                        Some(controls::ControlsDialogKind::Wait) => {
                            d.wait_form.run.busy
                        }
                        Some(controls::ControlsDialogKind::Start) => {
                            d.start_form.run.busy
                        }
                        None => false,
                    }
            }
            // Any in-flight checkpoints mutation refuses close.
            DialogState::Checkpoints(d) => d.busy(),
            // Any in-flight projects mutation refuses close.
            DialogState::Projects(d) => d.busy(),
            DialogState::ProjectScripts(d) => d.busy(),
            _ => false,
        }
    }

    /// The machine a pane-scoped dialog targets (`None` for
    /// machine/worktree dialogs which carry their own semantics).
    pub fn pane_scope(&self) -> Option<(&str, &str)> {
        match self {
            DialogState::PaneDetails(d) => Some((&d.machine, &d.pane_id)),
            DialogState::PaneMessage(d) => Some((&d.machine, &d.pane_id)),
            DialogState::PaneCopy(d) => Some((&d.machine, &d.pane_id)),
            DialogState::Git(d) => Some((&d.machine, &d.pane_id)),
            _ => None,
        }
    }
}

/// `requestClose` decision in WorkspaceSidebar.tsx (issue #85):
/// workspaces that still have panes ask first *only* when the
/// setting is on; empty workspaces (and the setting-off case) close
/// directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    /// Issue `workspace.close` immediately.
    Direct,
    /// Open the confirm dialog; close only on confirm.
    Ask,
}

pub fn close_decision(confirm_enabled: bool, pane_count: usize) -> CloseDecision {
    if confirm_enabled && pane_count > 0 {
        CloseDecision::Ask
    } else {
        CloseDecision::Direct
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_maps_kind_to_rpc_and_param() {
        let cases = [
            (RenameKind::Workspace, "workspace.rename", "workspace_id"),
            (RenameKind::Tab, "tab.rename", "tab_id"),
            (RenameKind::Pane, "pane.rename", "pane_id"),
        ];
        for (kind, method, param) in cases {
            assert_eq!(kind.rpc_method(), method);
            assert_eq!(kind.param_key(), param);
            let target = RenameTarget {
                kind,
                id: "id-1".into(),
                label: "old".into(),
            };
            let (m, params) = rename_submit(&target, "  new name  ").unwrap();
            assert_eq!(m, method);
            assert_eq!(params[param], serde_json::json!("id-1"));
            assert_eq!(params["label"], serde_json::json!("new name"));
        }
    }

    #[test]
    fn rename_empty_label_closes_without_rpc() {
        let target = RenameTarget {
            kind: RenameKind::Tab,
            id: "t".into(),
            label: "x".into(),
        };
        assert!(rename_submit(&target, "   ").is_none());
    }

    #[test]
    fn close_decision_setting_and_panes() {
        assert_eq!(close_decision(true, 3), CloseDecision::Ask);
        assert_eq!(close_decision(true, 0), CloseDecision::Direct);
        assert_eq!(close_decision(false, 3), CloseDecision::Direct);
    }

    /* ------------------------- machine dialog ------------------------ */

    fn machine_dialog(mode: MachineDialogMode) -> MachineDialog {
        MachineDialog {
            mode,
            machine_id: "m1".into(),
            machine_label: "Old".into(),
            machine_target: Some("u@h".into()),
            label: String::new(),
            target: String::new(),
            session: String::new(),
            busy: false,
            error: None,
            request_id: None,
        }
    }

    #[test]
    fn machine_add_requires_label_and_target() {
        let d = machine_dialog(MachineDialogMode::Add);
        assert_eq!(
            machine_submit(&d, "id1"),
            MachineAction::Reject("Label and target are required.")
        );
        let mut d2 = d.clone();
        d2.label = "  Work ".into();
        d2.target = "u@h".into();
        d2.session = "  sess  ".into();
        match machine_submit(&d2, "id1") {
            MachineAction::Send(f) => {
                assert_eq!(f["type"], "machine_add");
                assert_eq!(f["id"], "id1");
                assert_eq!(f["label"], "Work");
                assert_eq!(f["target"], "u@h");
                assert_eq!(f["session"], "sess");
            }
            other => panic!("expected send, got {other:?}"),
        }
        // Empty session is omitted entirely.
        let mut d3 = d2.clone();
        d3.session = "  ".into();
        match machine_submit(&d3, "id1") {
            MachineAction::Send(f) => assert!(f.get("session").is_none()),
            _ => panic!("expected send"),
        }
    }

    #[test]
    fn machine_rename_noop_and_update() {
        let mut d = machine_dialog(MachineDialogMode::Rename);
        d.label = "  Old  ".into();
        assert_eq!(machine_submit(&d, "i"), MachineAction::Close);
        d.label = "   ".into();
        assert_eq!(machine_submit(&d, "i"), MachineAction::Close);
        d.label = "New".into();
        match machine_submit(&d, "i") {
            MachineAction::Send(f) => {
                assert_eq!(f["type"], "machine_update");
                assert_eq!(f["machine"], "m1");
                assert_eq!(f["label"], "New");
            }
            _ => panic!("expected send"),
        }
    }

    #[test]
    fn machine_remove_frame() {
        let d = machine_dialog(MachineDialogMode::Remove);
        match machine_submit(&d, "i") {
            MachineAction::Send(f) => {
                assert_eq!(f["type"], "machine_remove");
                assert_eq!(f["machine"], "m1");
            }
            _ => panic!("expected send"),
        }
    }

    /* ------------------------- pane message -------------------------- */

    #[test]
    fn message_plan_agent_vs_shell() {
        assert!(pane_message_plan("p1", true, "   ").is_none());
        let agent = pane_message_plan("p1", true, "  go  ").unwrap();
        assert_eq!(agent.len(), 1);
        assert_eq!(agent[0].0, "agent.prompt");
        assert_eq!(agent[0].1["target"], "p1");
        assert_eq!(agent[0].1["text"], "go");
        let shell = pane_message_plan("p1", false, "ls").unwrap();
        assert_eq!(shell.len(), 2);
        assert_eq!(shell[0].0, "pane.send_text");
        assert_eq!(shell[1].0, "pane.send_keys");
        assert_eq!(shell[1].1["keys"], serde_json::json!(["enter"]));
    }

    /* ---------------------------- worktrees --------------------------- */

    fn wt_entry(path: &str, open_ws: Option<&str>, linked: bool) -> WorktreeListEntry {
        WorktreeListEntry {
            path: Some(path.into()),
            branch: Some("b".into()),
            open_workspace_id: open_ws.map(str::to_string),
            is_linked_worktree: Some(linked),
            ..Default::default()
        }
    }

    #[test]
    fn worktree_dialog_params() {
        let mut d = WorktreesDialog {
            machine: "local".into(),
            workspace_id: Some("w1".into()),
            list_params: Some(serde_json::json!({"workspace_id": "w1"})),
            phase: WorktreesPhase::Ready,
            entries: vec![],
            source_workspace_id: Some("w1".into()),
            repo_name: None,
            list_error: None,
            error: None,
            busy: None,
            confirm_remove: None,
            branch: String::new(),
            base: String::new(),
            label: String::new(),
            list_request_id: None,
        };
        let e = wt_entry("/repo/wt", Some("w2"), true);
        assert!(WorktreesDialog::removable(&e));
        assert_eq!(
            d.open_params(&e).unwrap(),
            serde_json::json!({"workspace_id": "w1", "path": "/repo/wt", "focus": true})
        );
        // Create includes only non-empty optionals.
        d.branch = " feat ".into();
        d.base = "".into();
        assert_eq!(
            d.create_params().unwrap(),
            serde_json::json!({"workspace_id": "w1", "branch": "feat", "focus": true})
        );
        // Remove targets the entry's open workspace + force.
        let confirm = WorktreeRemoveConfirm {
            entry: e.clone(),
            force: true,
        };
        assert_eq!(
            d.remove_params(&confirm).unwrap(),
            serde_json::json!({"workspace_id": "w2", "force": true})
        );
        // Not removable without open_workspace_id or linked flag.
        assert!(!WorktreesDialog::removable(&wt_entry("/x", None, true)));
        assert!(!WorktreesDialog::removable(&wt_entry("/x", Some("w"), false)));
        // Entry title falls back label → branch → path.
        assert_eq!(WorktreesDialog::entry_title(&e), "b");
        let mut labeled = e.clone();
        labeled.label = Some("My wt".into());
        assert_eq!(WorktreesDialog::entry_title(&labeled), "My wt");
    }

    /* ------------------------------- git -------------------------------- */

    #[test]
    fn git_dialog_gating() {
        let cap = GitCapability {
            contract_ok: true,
            contract: "herdr-plugins.git/v1".into(),
            commands: ["status", "files", "diff"].iter().map(|s| s.to_string()).collect(),
            mutation_commands: ["stage", "commit"].iter().map(|s| s.to_string()).collect(),
            read_only: false,
        };
        let mut d = GitDialog {
            machine: "local".into(),
            pane_id: "p1".into(),
            cap: GitCapState::Ready(cap),
            status: GitStatusState::Loading,
            files: GitFilesState::Idle,
            selected_path: None,
            diff_staged: false,
            diff: GitDiffState::Idle,
            section: GitSection::Changes,
            message: String::new(),
            allow_empty: false,
            mutation: GitMutationFeedback::default(),
            refresh_key: 0,
            history: GitHistorySection::default(),
            compare: GitCompareSection::default(),
            sync: GitSyncSection::default(),
            pr: GitPrSection::default(),
        };
        assert_eq!(d.supports("files"), Some(true));
        assert_eq!(d.supports("log"), Some(false));
        assert_eq!(d.supports_mutation("commit"), Some(true));
        assert!(!d.can_commit());
        d.message = "   ".into();
        assert!(!d.can_commit());
        d.message = "msg".into();
        assert!(d.can_commit());
        d.cap = GitCapState::Probing;
        assert_eq!(d.supports("files"), None);
        d.cap = GitCapState::Failed;
        assert_eq!(d.supports("files"), Some(false));
    }

    #[test]
    fn dialog_kind_ids() {
        let d = DialogState::Machine(Box::new(machine_dialog(MachineDialogMode::Add)));
        assert_eq!(d.kind_id(), "machine");
        assert!(!d.close_blocked());
        let mut busy = machine_dialog(MachineDialogMode::Add);
        busy.busy = true;
        assert!(DialogState::Machine(Box::new(busy)).close_blocked());
    }
}
