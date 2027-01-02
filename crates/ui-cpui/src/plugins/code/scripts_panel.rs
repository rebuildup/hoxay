//! Read-only Project Scripts panel state (issue #1814) — the
//! `ProjectScriptsSurface` container's fetch/selection chain ported
//! onto `SurfaceDataHost`, consuming `rebuildup.projects`
//! (`herdr-plugins.projects/v1`) through `plugin_call` only.
//!
//! Semantics ported one-to-one from
//! `src/components/plugins/code/ProjectScriptsSurface.tsx` +
//! `src/shell/plugins/code/projectScripts.ts`:
//!
//! - `plugin_call` carries only the TOP-LEVEL command word
//!   (`capability`, `list`, `scripts`); subcommands travel as argv
//!   (`scripts list <target>` → command `"scripts"`, args
//!   `["list", target]`). `capability.commands` advertises top-level
//!   words; reads are issued only for advertised commands.
//! - Capability probe: `undefined` → probing, `null`/rpc failure →
//!   unavailable, object → ready. No `plugin_list` gate — the
//!   canonical surface goes straight to `capability` and collapses
//!   every boundary failure into the unavailable state.
//! - Repo → scripts → runs → logs: `list` (project picker, non-archived)
//!   → auto-select first project (explicit pick wins while still
//!   listed) → `scripts list <project> [--repo ROOT]` (`--repo` only
//!   for multi-repo projects, never auto-picked) → `scripts results`
//!   (machine-wide run records, newest-first) → `scripts logs
//!   <run-id>` lazily for the selected run.
//! - Honest-state rules (ADR-0014/0015/0019): run records render
//!   verbatim — `running` does not assert liveness and is never
//!   upgraded; `stopping`/`stop_unconfirmed` stay warning states;
//!   `results`/`logs` may still promote them plugin-side. This panel
//!   issues NO `scripts run`/`scripts stop` calls — read-back only.
//!
//! Like `projects_panel` this module is pure state: document parsing
//! lives in `crate::project_scripts`, frame issuance and
//! `rpc_result` correlation live in `SurfaceDataHost`.

use serde_json::{json, Value};

use super::{rpc_error_parts, PendingCall, SurfaceDataHost};
use crate::bridge_host::{BridgeHost, PluginCallSpec, RpcResultFrame};
use crate::project_scripts::{
    classify_project_scripts_error, project_scripts_list_args, project_scripts_list_from_doc,
    project_scripts_logs_args, project_scripts_results_args, projects_capability_from_doc,
    projects_list_args, projects_list_from_doc, script_logs_from_doc, script_results_from_doc,
    ProjectScript, ProjectScriptsListResult, ProjectSummary, ProjectsCapability, ProjectsError,
    ProjectsListResult, ScriptLogsResult, ScriptRun, PROJECTS_PLUGIN_ID,
};
use crate::projects::unavailable_label;

/* ------------------------------- reads -------------------------------- */

/// One step of the read chain. The canonical scripts surface probes
/// `capability` directly — there is no `plugin_list` gate (unlike
/// the registry panel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// `capability` — the tri-state probe (`undefined`/`null`/doc).
    Capability,
    /// `list` — the project picker (`list`, non-archived).
    Projects,
    /// `scripts list <project> [--repo ROOT]` — script definitions
    /// for the selected project+repo.
    Scripts,
    /// `scripts results` — machine-wide run records.
    Results,
    /// `scripts logs <run-id>` — bounded log tail for one run.
    Logs,
}

/// Identity a read was issued for — stale replies are dropped when
/// the panel's selection moved on (project/repo/run). Refresh
/// supersession rides on pending-call cancellation: a superseded
/// read has no `PendingCall` left to claim its `rpc_result`.
#[derive(Debug)]
pub(super) struct Request {
    pub(super) machine: String,
    read: Read,
    /// `Scripts` reads: the project id + effective `--repo` argv.
    project: Option<String>,
    repo: Option<String>,
    /// `Logs` reads: the run id.
    run: Option<String>,
}

/* ------------------------------- slots -------------------------------- */

/// One fetch slot — `{result, loading, error}` like the TS
/// `ProjectsSlot`/`ScriptsSlot`/`RunsSlot`/`RunLogsSlot`.
#[derive(Debug, Default)]
pub(crate) struct Slot<T> {
    pub result: Option<T>,
    pub loading: bool,
    pub error: Option<String>,
}

/// `cap` tri-state — probing (`undefined`), unavailable (`null`),
/// ready (object).
#[derive(Debug, Clone, Default)]
pub(crate) enum Cap {
    #[default]
    Probing,
    Unavailable,
    Ready(ProjectsCapability),
}

impl Cap {
    fn ready(&self) -> Option<&ProjectsCapability> {
        match self {
            Self::Ready(c) => Some(c),
            _ => None,
        }
    }
}

/* ------------------------------ panel state ---------------------------- */

/// `(project_id, effective --repo)` the scripts slot belongs to —
/// distinguishes same-name scripts across repos/projects.
#[derive(Debug, Clone, PartialEq)]
struct ScriptsKey {
    project: String,
    repo: Option<String>,
}

/// `ProjectScriptsSurface` state — the container's `useState` slots
/// plus the fetch bookkeeping (`refreshKey` is covered by pending-
/// call cancellation + per-read identity guards).
#[derive(Debug, Default)]
pub(crate) struct Panel {
    pub machine: String,
    offline: bool,
    cap: Cap,
    projects: Slot<ProjectsListResult>,
    scripts: Slot<ProjectScriptsListResult>,
    runs: Slot<Vec<ScriptRun>>,
    logs: Slot<ScriptLogsResult>,
    /// `selectedProjectId` — `None` until the list resolves (auto =
    /// first project) or when nothing is selectable.
    selected_project: Option<String>,
    /// `repoRoot` — defaults to `repos[0].root` on project change;
    /// sent as `--repo` only for multi-repo projects.
    repo_root: Option<String>,
    /// `selectedRunId` — toggled off by re-click; reset on project
    /// change (the canonical project-change effect).
    selected_run: Option<String>,
    /// The `(project, repo)` the scripts slot/pending read belongs
    /// to — `None` while no scripts read is owed.
    scripts_for: Option<ScriptsKey>,
    /// The run id the logs slot/pending read belongs to.
    logs_for: Option<String>,
}

impl Panel {
    /// The registry `ProjectSummary` behind `selected_project`.
    fn selected(&self) -> Option<&ProjectSummary> {
        let id = self.selected_project.as_deref()?;
        self.projects
            .result
            .as_ref()?
            .projects
            .iter()
            .find(|p| p.id == id)
    }

    /// `effectiveRepo` — `repoRoot` only for multi-repo projects;
    /// single/zero-repo projects omit `--repo` entirely.
    fn effective_repo(&self) -> Option<String> {
        let project = self.selected()?;
        if project.repos.len() > 1 {
            self.repo_root
                .clone()
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
        } else {
            None
        }
    }

    /// The key a `scripts list` read must match to be current.
    fn scripts_key(&self) -> Option<ScriptsKey> {
        let project = self.selected()?;
        Some(ScriptsKey {
            project: project.id.clone(),
            repo: self.effective_repo(),
        })
    }

    /// The run record `selected_run` resolves to inside the latest
    /// `scripts results` read (canonical `selectedRun` memo).
    fn selected_run_record(&self) -> Option<&ScriptRun> {
        let id = self.selected_run.as_deref()?;
        self.runs.result.as_ref()?.iter().find(|r| r.run_id == id)
    }

    /// `plugin_call` argv for one read — the TOP-LEVEL command word
    /// stays in `command`; every subcommand is argv (`scripts list`,
    /// `scripts results`, `scripts logs`, `list`, `capability`).
    fn call(&self, read: Read) -> Result<PluginCallSpec, String> {
        let (command, args) = match read {
            Read::Capability => ("capability", vec![]),
            Read::Projects => ("list", projects_list_args(false)),
            Read::Scripts => {
                let key = self
                    .scripts_key()
                    .ok_or_else(|| "no project selected".to_string())?;
                (
                    "scripts",
                    project_scripts_list_args(&key.project, key.repo.as_deref()),
                )
            }
            Read::Results => ("scripts", project_scripts_results_args(None)),
            Read::Logs => {
                let run = self
                    .logs_for
                    .clone()
                    .ok_or_else(|| "no run selected".to_string())?;
                ("scripts", project_scripts_logs_args(&run))
            }
        };
        Ok(PluginCallSpec {
            plugin: PROJECTS_PLUGIN_ID.into(),
            command: command.into(),
            args,
            stdin: None,
            timeout_ms: None,
        })
    }

    /// Slot a failed read lands in — mirrors the TS `catch` arms:
    /// every slot's `result` is nulled and `error` set;
    /// `Capability` failure flips the tri-state to `null`
    /// (unavailable), never an inline error.
    fn fail(&mut self, read: Read, message: String) {
        match read {
            Read::Capability => self.cap = Cap::Unavailable,
            Read::Projects => {
                self.projects = Slot {
                    result: None,
                    loading: false,
                    error: Some(message),
                };
            }
            Read::Scripts => {
                self.scripts = Slot {
                    result: None,
                    loading: false,
                    error: Some(message),
                };
            }
            Read::Results => {
                self.runs = Slot {
                    result: None,
                    loading: false,
                    error: Some(message),
                };
            }
            Read::Logs => {
                self.logs = Slot {
                    result: None,
                    loading: false,
                    error: Some(message),
                };
            }
        }
    }
}

fn offline(bridge: &BridgeHost, machine: &str) -> bool {
    !bridge.machines.iter().any(|m| {
        m.id.as_deref() == Some(machine)
            && m.enabled != Some(false)
            && !matches!(m.status.as_deref(), Some("offline" | "disabled"))
    })
}

/* --------------------------- error text (TS port) --------------------- */

/// `PLUGIN_ERROR_LABELS` — the surface's plugin-kind → label table.
fn plugin_error_label(code: &str) -> String {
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
        "shell_unknown" => "detected shell is not supported (fish/nu/…) — pick a shell explicitly",
        "not_a_shell" => "pane is not running a supported shell — pick a shell explicitly",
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
/// projects call. `unavailable` renders the bare label (the TS drops
/// the detail there); plugin kinds keep `"{label}[ — detail]"`.
fn scripts_error_text(error: &ProjectsError) -> String {
    match error {
        ProjectsError::Unavailable { reason, .. } => unavailable_label(*reason).to_string(),
        ProjectsError::Plugin { code, detail, .. } => {
            let mut base = plugin_error_label(code);
            if !detail.is_empty() {
                base.push_str(&format!(" — {detail}"));
            }
            base
        }
    }
}

/// Frame failure → slot error text. Boundary codes classify to
/// `unavailable` reasons; known plugin kinds keep their code;
/// `plugin_bad_output` (parse miss) keeps the TS `badOutput` text.
fn frame_error(frame: &RpcResultFrame, bad_output: &str) -> String {
    let (code, detail) = rpc_error_parts(frame);
    if code == "plugin_bad_output" {
        return bad_output.to_string();
    }
    let fields = frame.error.as_ref().and_then(|e| e.get("fields")).cloned();
    scripts_error_text(&classify_project_scripts_error(
        &code,
        &detail,
        fields.as_ref(),
    ))
}

const BAD_PROJECTS: &str = "projects plugin returned an unrecognized list document";
const BAD_SCRIPTS: &str = "projects plugin returned an unrecognized scripts list document";
const BAD_RESULTS: &str = "projects plugin returned an unrecognized scripts results document";
const BAD_LOGS: &str = "projects plugin returned an unrecognized scripts logs document";

/* ------------------------------ host impl ------------------------------ */

impl SurfaceDataHost {
    /// Keep only the mounted machine's panel — remounts (including
    /// A → B → A) never resurrect stale selection or in-flight reads.
    pub(crate) fn sync_scripts(&mut self, bridge: &BridgeHost, machine: &str, mounted: bool) {
        if self.scripts_panel.as_ref().is_some_and(|state| {
            !mounted || state.machine != machine || state.offline != offline(bridge, machine)
        }) {
            self.scripts_panel = None;
            self.cancel_scripts_reads();
        }
    }

    fn cancel_scripts_reads(&mut self) {
        self.pending
            .retain(|_, p| !matches!(p, PendingCall::Scripts(_)));
    }

    /// Drop in-flight reads of the given kinds for this machine —
    /// selection changes and refreshes supersede them.
    fn cancel_scripts_kinds(&mut self, machine: &str, kinds: &[Read]) {
        self.pending.retain(|_, p| match p {
            PendingCall::Scripts(request) => {
                !(request.machine == machine && kinds.contains(&request.read))
            }
            _ => true,
        });
    }

    fn scripts_pending(&self, machine: &str, read: Read) -> bool {
        self.pending.iter().any(|(_, p)| {
            matches!(p, PendingCall::Scripts(request)
                if request.machine == machine && request.read == read)
        })
    }

    /// Mount ensure — creates the panel and probes `capability`
    /// once; subsequent frames only fill owed reads.
    pub(crate) fn ensure_scripts(&mut self, bridge: &BridgeHost, machine: &str) {
        self.sync_scripts(bridge, machine, true);
        if self.scripts_panel.is_none() {
            let offline = offline(bridge, machine);
            self.scripts_panel = Some(Panel {
                machine: machine.to_string(),
                offline,
                cap: if offline {
                    Cap::Unavailable
                } else {
                    Cap::Probing
                },
                ..Default::default()
            });
        }
        self.scripts_drive(bridge);
    }

    /// Issue every read the current state owes and no read already
    /// in flight — the per-frame pump behind `ensure_scripts`.
    fn scripts_drive(&mut self, bridge: &BridgeHost) {
        let Some(machine) = self.scripts_panel.as_ref().map(|s| s.machine.clone()) else {
            return;
        };
        let (probing, offline_now, cap) = {
            let state = self.scripts_panel.as_ref().unwrap();
            (
                matches!(state.cap, Cap::Probing),
                state.offline,
                state.cap.ready().cloned(),
            )
        };
        if probing {
            if !offline_now && !self.scripts_pending(&machine, Read::Capability) {
                self.scripts_issue(bridge, Read::Capability);
            }
            return;
        }
        // `cap === null` → unavailable: no reads are owed.
        let Some(cap) = cap else {
            return;
        };
        // The canonical effects are independent: `loadProjects` on
        // `list`, `loadRuns`+scripts/logs lazily on `scripts`.
        if cap.commands.contains("list") {
            self.scripts_ensure_read(bridge, Read::Projects);
        }
        if cap.commands.contains("scripts") {
            self.scripts_ensure_read(bridge, Read::Results);
            self.scripts_ensure_read(bridge, Read::Scripts);
            self.scripts_ensure_read(bridge, Read::Logs);
        }
        // `selectedProject === null` — the canonical scripts effect
        // clears result/error/loading whenever no project resolves
        // (empty registry, failed `list`, deselect).
        if let Some(state) = self.scripts_panel.as_mut() {
            if state.scripts_key().is_none() {
                state.scripts = Slot::default();
                state.scripts_for = None;
            }
            // The selected run no longer resolves (deselect, vanished
            // record) → canonical `detailRunId === null` clears logs.
            if state.logs_for.is_some() && state.selected_run_record().is_none() {
                state.logs = Slot::default();
                state.logs_for = None;
            }
        }
    }

    /// Issue `read` unless its slot is settled, loading, or a matching
    /// request is already pending.
    fn scripts_ensure_read(&mut self, bridge: &BridgeHost, read: Read) {
        let machine = match self.scripts_panel.as_ref() {
            Some(s) => s.machine.clone(),
            None => return,
        };
        if self.scripts_pending(&machine, read) {
            return;
        }
        let owed = {
            let Some(state) = self.scripts_panel.as_ref().filter(|s| s.machine == machine) else {
                return;
            };
            match read {
                Read::Projects => {
                    state.projects.result.is_none()
                        && state.projects.error.is_none()
                        && !state.projects.loading
                }
                Read::Results => {
                    state.runs.result.is_none() && state.runs.error.is_none() && !state.runs.loading
                }
                Read::Scripts => match (state.scripts_key(), state.scripts_for.clone()) {
                    // Owed while a project is selected and the slot
                    // does not already belong to this (project, repo).
                    (Some(key), Some(for_key)) => key != for_key,
                    (Some(_), None) => true,
                    (None, _) => false,
                },
                Read::Logs => match state.selected_run_record() {
                    Some(run) => state.logs_for.as_deref() != Some(run.run_id.as_str()),
                    None => false,
                },
                Read::Capability => false,
            }
        };
        if owed {
            self.scripts_issue(bridge, read);
        }
    }

    /// Stamp the slot loading and send the `plugin_call`.
    fn scripts_issue(&mut self, bridge: &BridgeHost, read: Read) {
        let Some(state) = self.scripts_panel.as_mut() else {
            return;
        };
        // Bind slot ownership BEFORE issuing so the pending request
        // and the slot can never disagree.
        match read {
            Read::Scripts => state.scripts_for = state.scripts_key(),
            Read::Logs => {
                state.logs_for = state.selected_run_record().map(|r| r.run_id.clone());
            }
            _ => {}
        }
        match read {
            Read::Projects => {
                state.projects.loading = true;
                state.projects.error = None;
            }
            Read::Scripts => {
                state.scripts = Slot::default();
                state.scripts.loading = true;
            }
            Read::Results => {
                state.runs.loading = true;
                state.runs.error = None;
            }
            Read::Logs => {
                state.logs = Slot::default();
                state.logs.loading = true;
            }
            Read::Capability => {}
        }
        let machine = state.machine.clone();
        let (project, repo, run) = match read {
            Read::Scripts => {
                let key = state.scripts_key();
                (
                    key.as_ref().map(|k| k.project.clone()),
                    key.as_ref().and_then(|k| k.repo.clone()),
                    None,
                )
            }
            Read::Logs => (None, None, state.logs_for.clone()),
            _ => (None, None, None),
        };
        let spec = match state.call(read) {
            Ok(spec) => spec,
            Err(message) => {
                state.fail(read, message);
                return;
            }
        };
        let id = self.call_id("scripts");
        if let Err(error) = bridge.plugin_call(&machine, spec, &id) {
            if let Some(state) = self.scripts_panel.as_mut().filter(|s| s.machine == machine) {
                state.fail(read, error);
            }
            return;
        }
        self.pending.insert(
            id,
            PendingCall::Scripts(Request {
                machine,
                read,
                project,
                repo,
                run,
            }),
        );
    }

    /// `click:*` routing for the active scripts surface. Only read
    /// paths exist — there is deliberately no run/stop branch.
    pub(crate) fn scripts_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str) {
        enum Intent {
            RefreshProjects,
            RefreshRuns,
            SelectProject(String),
            SelectRepo(String),
            ToggleRun(String),
        }
        let intent = if event.starts_with("click:Refresh projects") {
            Intent::RefreshProjects
        } else if event.starts_with("click:Refresh runs") {
            Intent::RefreshRuns
        } else if let Some(id) = event.strip_prefix("click:Scripts project:") {
            Intent::SelectProject(id.to_string())
        } else if let Some(root) = event.strip_prefix("click:Scripts repo:") {
            Intent::SelectRepo(root.to_string())
        } else if let Some(id) = event.strip_prefix("click:Scripts run:") {
            Intent::ToggleRun(id.to_string())
        } else {
            return;
        };
        match intent {
            Intent::RefreshProjects => self.scripts_refresh(bridge, machine, true),
            Intent::RefreshRuns => self.scripts_refresh(bridge, machine, false),
            Intent::SelectProject(id) => {
                let valid = self
                    .scripts_panel
                    .as_ref()
                    .filter(|s| s.machine == machine)
                    .and_then(|s| s.projects.result.as_ref())
                    .is_some_and(|list| list.projects.iter().any(|p| p.id == id));
                if valid {
                    self.scripts_select_project(bridge, machine, id);
                }
            }
            Intent::SelectRepo(root) => {
                let valid = self
                    .scripts_panel
                    .as_ref()
                    .filter(|s| s.machine == machine)
                    .and_then(|s| s.selected())
                    .is_some_and(|p| p.repos.iter().any(|r| r.root == root));
                if valid {
                    self.scripts_select_repo(bridge, machine, root);
                }
            }
            Intent::ToggleRun(id) => {
                // Only runs present in the latest results are
                // selectable — same guard as the canonical memo.
                let known = self
                    .scripts_panel
                    .as_ref()
                    .filter(|s| s.machine == machine)
                    .and_then(|s| s.runs.result.as_ref())
                    .is_some_and(|runs| runs.iter().any(|r| r.run_id == id));
                if !known {
                    return;
                }
                if let Some(state) = self.scripts_panel.as_mut().filter(|s| s.machine == machine) {
                    state.selected_run = if state.selected_run.as_deref() == Some(id.as_str()) {
                        None
                    } else {
                        Some(id)
                    };
                }
                self.scripts_drive(bridge);
            }
        }
    }

    /// Project pick — the canonical project-change effect: repo
    /// resets to the first member root, run selection and the
    /// scripts/logs slots clear, then the scripts read re-issues.
    fn scripts_select_project(&mut self, bridge: &BridgeHost, machine: &str, id: String) {
        let Some(state) = self.scripts_panel.as_mut().filter(|s| s.machine == machine) else {
            return;
        };
        if state.selected_project.as_deref() == Some(id.as_str()) {
            return;
        }
        state.selected_project = Some(id);
        state.repo_root = state
            .selected()
            .and_then(|p| p.repos.first())
            .map(|r| r.root.clone());
        state.selected_run = None;
        state.scripts = Slot::default();
        state.scripts_for = None;
        state.logs = Slot::default();
        state.logs_for = None;
        self.cancel_scripts_kinds(machine, &[Read::Scripts, Read::Logs]);
        self.scripts_drive(bridge);
    }

    /// Repo pick — multi-repo `scripts list` target changes; the
    /// scripts slot resets and re-reads under the new `--repo`.
    fn scripts_select_repo(&mut self, bridge: &BridgeHost, machine: &str, root: String) {
        let Some(state) = self.scripts_panel.as_mut().filter(|s| s.machine == machine) else {
            return;
        };
        if state.repo_root.as_deref() == Some(root.as_str()) {
            return;
        }
        state.repo_root = Some(root);
        state.scripts = Slot::default();
        state.scripts_for = None;
        self.cancel_scripts_kinds(machine, &[Read::Scripts]);
        self.scripts_drive(bridge);
    }

    /// `refreshAll` (`click:Refresh projects`) / `loadRuns`
    /// (`click:Refresh runs`). `all` mirrors the canonical
    /// `refreshKey` bump: projects + runs + scripts re-read; runs-only
    /// leaves projects/scripts untouched and — like the TS effect —
    /// never invalidates an in-flight logs read. Slots keep their
    /// last result while `loading` (the TS keeps `projectsResult`/
    /// `runs`; the scripts effect clears like the keyed remount).
    fn scripts_refresh(&mut self, bridge: &BridgeHost, machine: &str, all: bool) {
        let Some(state) = self
            .scripts_panel
            .as_mut()
            .filter(|s| s.machine == machine && !s.offline)
        else {
            return;
        };
        let cap = state.cap.ready().cloned();
        let supports = |command: &str| cap.as_ref().is_some_and(|c| c.commands.contains(command));
        let mut kinds = vec![Read::Results];
        if all {
            kinds.push(Read::Projects);
            kinds.push(Read::Scripts);
        }
        self.cancel_scripts_kinds(machine, &kinds);
        if all {
            // The canonical refreshKey effect clears the scripts
            // slot before refetching; projects/runs keep their last
            // result under `loading`.
            if supports("scripts") {
                if let Some(state) = self.scripts_panel.as_mut().filter(|s| s.machine == machine) {
                    state.scripts = Slot::default();
                    state.scripts_for = None;
                }
            }
        }
        // Issue directly — `scripts_ensure_read` would see the kept
        // results as settled and never re-fire.
        if all && supports("list") {
            self.scripts_issue(bridge, Read::Projects);
        }
        if supports("scripts") {
            self.scripts_issue(bridge, Read::Results);
            if all {
                // Scripts re-reads only while a project is selected.
                let owed = self
                    .scripts_panel
                    .as_ref()
                    .filter(|s| s.machine == machine)
                    .is_some_and(|s| s.scripts_key().is_some());
                if owed {
                    self.scripts_issue(bridge, Read::Scripts);
                }
            }
        }
    }

    /// `rpc_result` for a `PendingCall::Scripts` — replies for a
    /// moved selection are dropped before any slot mutates.
    pub(super) fn scripts_result(
        &mut self,
        bridge: &BridgeHost,
        request: Request,
        frame: &RpcResultFrame,
    ) {
        let mut drive = false;
        // Superseded reads were cancelled — their `rpc_result` has
        // no pending entry and never reaches this handler. The
        // per-read identity guards below cover selection moves that
        // do not cancel (none today; kept for parity with the TS
        // `cancelled` flags).
        {
            let Some(state) = self
                .scripts_panel
                .as_mut()
                .filter(|s| s.machine == request.machine)
            else {
                return;
            };
            // Per-read identity guards — a scripts/logs reply for a
            // superseded selection must not land.
            match request.read {
                Read::Scripts => {
                    let key = ScriptsKey {
                        project: request.project.clone().unwrap_or_default(),
                        repo: request.repo.clone(),
                    };
                    if state.scripts_key().as_ref() != Some(&key) {
                        return;
                    }
                }
                Read::Logs => {
                    let run = request.run.clone().unwrap_or_default();
                    if state.logs_for.as_deref() != Some(run.as_str())
                        || state.selected_run_record().map(|r| r.run_id.as_str())
                            != Some(run.as_str())
                    {
                        return;
                    }
                }
                _ => {}
            }
            if !frame.ok {
                let bad = match request.read {
                    Read::Projects => BAD_PROJECTS,
                    Read::Scripts => BAD_SCRIPTS,
                    Read::Results => BAD_RESULTS,
                    Read::Logs => BAD_LOGS,
                    Read::Capability => BAD_PROJECTS,
                };
                state.fail(request.read, frame_error(frame, bad));
                return;
            }
            let doc = frame.result.as_ref().unwrap_or(&Value::Null);
            match request.read {
                Read::Capability => {
                    state.cap = projects_capability_from_doc(doc)
                        .map(Cap::Ready)
                        .unwrap_or(Cap::Unavailable);
                    drive = true;
                }
                Read::Projects => {
                    state.projects.loading = false;
                    match projects_list_from_doc(doc) {
                        Some(list) => {
                            state.projects.error = None;
                            state.projects.result = Some(list);
                            // `setSelectedProjectId(prev => prev valid
                            // ? prev : first)` — explicit picks
                            // survive a refresh while still listed.
                            let keep = state.selected_project.as_deref().is_some_and(|id| {
                                state
                                    .projects
                                    .result
                                    .as_ref()
                                    .is_some_and(|l| l.projects.iter().any(|p| p.id == id))
                            });
                            if !keep {
                                state.selected_project = state
                                    .projects
                                    .result
                                    .as_ref()
                                    .and_then(|l| l.projects.first())
                                    .map(|p| p.id.clone());
                                // First selection runs the canonical
                                // project-change reset.
                                state.repo_root = state
                                    .selected()
                                    .and_then(|p| p.repos.first())
                                    .map(|r| r.root.clone());
                                state.selected_run = None;
                                state.scripts = Slot::default();
                                state.scripts_for = None;
                                state.logs = Slot::default();
                                state.logs_for = None;
                            }
                        }
                        None => {
                            state.projects.result = None;
                            state.projects.error = Some(BAD_PROJECTS.to_string());
                        }
                    }
                }
                Read::Scripts => {
                    state.scripts.loading = false;
                    match project_scripts_list_from_doc(doc) {
                        Some(result) => {
                            // A document answering a different project
                            // must never swap this slot — same-name
                            // scripts across repos/projects stay keyed.
                            let foreign = result.project_id.as_deref().is_some_and(|id| {
                                state
                                    .scripts_key()
                                    .as_ref()
                                    .is_some_and(|k| k.project != id)
                            });
                            if foreign {
                                state.scripts.result = None;
                                state.scripts.error = Some(BAD_SCRIPTS.to_string());
                            } else {
                                state.scripts.error = None;
                                state.scripts.result = Some(result);
                            }
                        }
                        None => {
                            state.scripts.result = None;
                            state.scripts.error = Some(BAD_SCRIPTS.to_string());
                        }
                    }
                }
                Read::Results => {
                    state.runs.loading = false;
                    match script_results_from_doc(doc) {
                        Some(result) => {
                            state.runs.error = None;
                            state.runs.result = Some(result.runs);
                            // The selected run vanished from the
                            // newest records — canonical
                            // `selectedRun` → null clears the logs
                            // slot (`detailRunId` → null).
                            if state.selected_run_record().is_none() {
                                state.logs = Slot::default();
                                state.logs_for = None;
                            }
                        }
                        None => {
                            state.runs.result = None;
                            state.runs.error = Some(BAD_RESULTS.to_string());
                        }
                    }
                }
                Read::Logs => {
                    state.logs.loading = false;
                    match script_logs_from_doc(doc) {
                        Some(result) => {
                            // `logs <run-id>` must answer for the
                            // asked id — a foreign run_id is bad
                            // output, never a swapped detail.
                            if result.run_id == request.run.clone().unwrap_or_default() {
                                state.logs.error = None;
                                state.logs.result = Some(result);
                            } else {
                                state.logs.result = None;
                                state.logs.error = Some(BAD_LOGS.to_string());
                            }
                        }
                        None => {
                            state.logs.result = None;
                            state.logs.error = Some(BAD_LOGS.to_string());
                        }
                    }
                }
            }
        }
        if drive {
            self.scripts_drive(bridge);
        }
    }

    /* --------------------------- props builder ------------------------ */

    /// `scripts_surface_props` — the `ProjectScriptsSurfaceFixture`
    /// envelope in live data. Absent `cap` = probing, `null` =
    /// unavailable, object = ready (the view's tri-state).
    pub fn scripts_props(&self, machine: &str) -> Option<Value> {
        let state = self
            .scripts_panel
            .as_ref()
            .filter(|s| s.machine == machine)?;
        Some(state.props())
    }
}

/* ------------------------------ props JSON ---------------------------- */

fn jstr(v: Option<&str>) -> Value {
    v.map_or(Value::Null, |s| json!(s))
}

fn jnum(v: Option<f64>) -> Value {
    v.map_or(Value::Null, |n| json!(n))
}

fn repo_ref_json(repo: &crate::project_scripts::ProjectRepoRef) -> Value {
    json!({"root": repo.root, "remote": jstr(repo.remote.as_deref())})
}

fn project_json(p: &ProjectSummary) -> Value {
    json!({
        "id": p.id,
        "title": p.title,
        "repos": p.repos.iter().map(repo_ref_json).collect::<Vec<_>>(),
        "pinned": p.pinned,
        "archived": p.archived,
    })
}

fn projects_list_json(list: &ProjectsListResult) -> Value {
    json!({
        "projects": list.projects.iter().map(project_json).collect::<Vec<_>>(),
        "generated_at": jstr(list.generated_at.as_deref()),
    })
}

fn script_json(s: &ProjectScript) -> Value {
    // `ProjectScript` keeps camelCase TS fields (`runOnWorktreeCreate`,
    // `async`, `previewUrl`, `autoOpenPreview`).
    json!({
        "id": s.id,
        "name": s.name,
        "command": s.command,
        "icon": jstr(s.icon.as_deref()),
        "runOnWorktreeCreate": s.run_on_worktree_create,
        "runOnSettle": s.run_on_settle,
        "stopOnSettle": s.stop_on_settle,
        "asyncRun": s.async_run,
        "previewUrl": jstr(s.preview_url.as_deref()),
        "autoOpenPreview": s.auto_open_preview,
        "source": s.source,
    })
}

fn scripts_list_json(r: &ProjectScriptsListResult) -> Value {
    json!({
        "project_id": jstr(r.project_id.as_deref()),
        "repo_root": jstr(r.repo_root.as_deref()),
        "scripts": r.scripts.iter().map(script_json).collect::<Vec<_>>(),
        "generated_at": jstr(r.generated_at.as_deref()),
    })
}

fn run_script_ref_json(s: &crate::project_scripts::ScriptRunScriptRef) -> Value {
    json!({
        "id": jstr(s.id.as_deref()),
        "name": jstr(s.name.as_deref()),
        "command": jstr(s.command.as_deref()),
        "source": jstr(s.source.as_deref()),
    })
}

fn run_repo_ref_json(r: &crate::project_scripts::ScriptRunRepoRef) -> Value {
    json!({
        "root": jstr(r.root.as_deref()),
        "remote": jstr(r.remote.as_deref()),
    })
}

fn run_json(r: &ScriptRun) -> Value {
    json!({
        "run_id": r.run_id,
        "project_id": jstr(r.project_id.as_deref()),
        "script": r.script.as_ref().map(run_script_ref_json),
        "repo": r.repo.as_ref().map(run_repo_ref_json),
        "pane_id": jstr(r.pane_id.as_deref()),
        "workspace_id": jstr(r.workspace_id.as_deref()),
        "tab_id": jstr(r.tab_id.as_deref()),
        "cwd": jstr(r.cwd.as_deref()),
        "command_line": jstr(r.command_line.as_deref()),
        "script_path": jstr(r.script_path.as_deref()),
        "started_at": jstr(r.started_at.as_deref()),
        "finished_at": jstr(r.finished_at.as_deref()),
        "exit_code": jnum(r.exit_code),
        "result": r.result,
        "host": jstr(r.host.as_deref()),
        "session_key": jstr(r.session_key.as_deref()),
        "stop_requested_at": jstr(r.stop_requested_at.as_deref()),
        "shell_family": jstr(r.shell_family.as_deref()),
        "shell_source": jstr(r.shell_source.as_deref()),
        "log_path": jstr(r.log_path.as_deref()),
        "error": jstr(r.error.as_deref()),
    })
}

fn logs_json(r: &ScriptLogsResult) -> Value {
    json!({
        "run_id": r.run_id,
        "run": r.run.as_ref().map(run_json),
        "log_path": jstr(r.log_path.as_deref()),
        "log": jstr(r.log.as_deref()),
        "generated_at": jstr(r.generated_at.as_deref()),
    })
}

fn slot_json<T>(slot: &Slot<T>, f: impl Fn(&T) -> Value) -> Value {
    json!({
        "result": slot.result.as_ref().map(f),
        "loading": slot.loading,
        "error": jstr(slot.error.as_deref()),
    })
}

impl Panel {
    fn props(&self) -> Value {
        let mut props = json!({
            "projects": slot_json(&self.projects, projects_list_json),
            "repoRoot": jstr(self.repo_root.as_deref()),
            "shell": "auto",
            "scripts": {
                "result": self.scripts.result.as_ref().map(scripts_list_json),
                "loading": self.scripts.loading,
                "error": jstr(self.scripts.error.as_deref()),
                "busyName": Value::Null,
            },
            // `RunsSlot` keys the array `runs`, not `result`.
            "runs": {
                "runs": self.runs.result.as_ref().map(|runs| {
                    json!(runs.iter().map(run_json).collect::<Vec<_>>())
                }),
                "loading": self.runs.loading,
                "error": jstr(self.runs.error.as_deref()),
            },
            "selectedRunId": jstr(self.selected_run.as_deref()),
            "runLogs": slot_json(&self.logs, logs_json),
            "stopBusy": false,
        });
        // Tri-state needs presence-vs-null: emit `cap` only when it
        // is not probing.
        match &self.cap {
            Cap::Probing => {}
            Cap::Unavailable => props["cap"] = Value::Null,
            Cap::Ready(c) => {
                props["cap"] = json!({
                    "contractOk": c.contract_ok,
                    "contract": c.contract,
                    "commands": c.commands.iter().cloned().collect::<Vec<_>>(),
                    "mutationCommands": c.mutation_commands.iter().cloned().collect::<Vec<_>>(),
                    "readOnly": c.read_only,
                });
            }
        }
        props["selectedProjectId"] = jstr(self.selected_project.as_deref());
        props
    }
}

#[cfg(test)]
#[path = "scripts_panel_tests.rs"]
mod tests;
