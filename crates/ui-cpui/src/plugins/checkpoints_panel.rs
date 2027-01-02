//! The mounted Checkpoints panel (#1815) — the read surface only:
//! TTL `capability` probe, repo-scoped `list`, lazy `show` for the
//! selected entry and the A/B `diff` compare. Mutations
//! (`create`/`save`/`delete`/`restore*`/`gc`/`prune`) stay
//! fixture-only — the emitted capability carries an empty
//! `mutation_commands` so the mutation chrome never renders live.
//!
//! Mirrors `web/src/components/plugins/agents/CheckpointsSurface.tsx`
//! on top of the `checkpoints.rs` state layer ported in
//! `plugins/activity/checkpoints.rs`. The TS surface keeps its
//! `useState` slots in the component; here they live on
//! [`CheckpointsPanel`] keyed by right-panel scope, exactly like
//! `sessions_ui`.
//!
//! Repo switching: the plugin has no "list repos" command, so the
//! selector's options are the distinct `repo_root`s accumulated from
//! successful `list` documents (the unscoped first read discovers
//! them). Picking one re-issues `list --repo <root>`; "All
//! repositories" clears the filter. A vanished selected id (the
//! checkpoint left the current list — deleted, gc'd, or filtered
//! out) evicts `selected`/`show`/`diff` so no stale payload survives.

use std::collections::BTreeSet;

use serde::Serialize;
use serde_json::{json, Value};

use super::{
    rpc_error_parts, BridgeHost, PendingCall, PluginCallSpec, RpcResultFrame, SurfaceDataHost,
};
use crate::checkpoints::{
    bad_output as checkpoints_bad_output, checkpoint_diff_args, checkpoint_diff_from_doc,
    checkpoint_show_args, checkpoint_show_from_doc, checkpoints_capability_from_doc,
    checkpoints_error_text, checkpoints_list_args, checkpoints_list_from_doc,
    classify_checkpoints_error, CheckpointDiffResult, CheckpointDiffSide, CheckpointShowResult,
    CheckpointsListOpts, CheckpointsListResult, CHECKPOINTS_PLUGIN_ID,
};

/// `CheckpointsSurfaceView` default `limit` (`useState(100)`).
const CHECKPOINTS_LIST_LIMIT: i64 = 100;

/// Which in-flow select popup is open — the fixture's `SelectId`
/// reduced to the three live selects (repo filter, diff side A/B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CheckpointsOpenSelect {
    Repo,
    DiffA,
    DiffB,
}

/// `Res<T>`-style slot: `None` = never fetched, `Loading` = a call is
/// in flight (or its pending frame was dropped), `Ready`/`Failed`
/// are terminal until the next explicit read.
#[derive(Debug, Clone)]
pub(super) enum CpSlot<T> {
    Loading,
    Ready(T),
    Failed(String),
}

/// `CheckpointsSurfaceView`'s surface-local `useState` slots plus the
/// async read slots the fixture resolves synchronously — one per
/// right-panel scope.
#[derive(Debug)]
pub(super) struct CheckpointsPanel {
    /// Applied `--repo` filter; `None` = every repo (`repoFilter=""`).
    pub repo: Option<String>,
    /// Repo roots seen in list documents — the switcher's options,
    /// sorted for a stable order (`BTreeSet`).
    pub repos: BTreeSet<String>,
    /// `listResult` slot for the CURRENT `repo` — a repo switch or
    /// refresh resets it, so the slot can never show another
    /// filter's rows.
    pub list: Option<CpSlot<CheckpointsListResult>>,
    /// Monotonic list generation — late replies for a superseded
    /// filter/read are dropped (the TS `cancelled` flag).
    pub list_rev: u64,
    /// `selectedId` — the checkpoint whose `show` detail is open.
    pub selected: Option<String>,
    /// `CheckpointDetail`'s `show` fetch slot.
    pub show: Option<CpSlot<CheckpointShowResult>>,
    /// `DiffPane` `sideA`/`sideB` (`defaultA` = selected id, `HEAD`).
    pub diff_a: String,
    pub diff_b: String,
    /// `DiffPane`'s last `compare()` result.
    pub diff: Option<CpSlot<CheckpointDiffResult>>,
    pub diff_rev: u64,
    /// Open select popup (repo / diff A / diff B).
    pub open_select: Option<CheckpointsOpenSelect>,
}

impl Default for CheckpointsPanel {
    fn default() -> Self {
        Self {
            repo: None,
            repos: BTreeSet::new(),
            list: None,
            list_rev: 0,
            selected: None,
            show: None,
            diff_a: "HEAD".to_string(),
            diff_b: "HEAD".to_string(),
            diff: None,
            diff_rev: 0,
            open_select: None,
        }
    }
}

impl CheckpointsPanel {
    /// `refreshAll`/`onSelect(null)` — clears the selection, its
    /// `show` slot and the diff result; the list itself is the
    /// caller's choice (refresh re-reads, back keeps it).
    fn reset_detail(&mut self) {
        self.selected = None;
        self.show = None;
        self.diff = None;
        self.diff_a = "HEAD".to_string();
        self.diff_b = "HEAD".to_string();
    }
}

/* ------------------------------ pure helpers -------------------------- */

/// `errorText` — classified reason + detail verbatim, the same
/// one-line text `checkpointsErrorText` produces for a rejected call.
fn checkpoints_frame_error_text(frame: &RpcResultFrame) -> String {
    let (code, detail) = rpc_error_parts(frame);
    let fields = frame.error.as_ref().and_then(|e| e.get("fields"));
    checkpoints_error_text(&classify_checkpoints_error(&code, &detail, fields))
}

/// `badOutput(command)` surfaced as a fetch failure — the doc parsed
/// but failed the contract/shape gate.
fn checkpoints_bad_output_text(command: &str) -> String {
    checkpoints_bad_output(command)
}

fn cp_slot_prop<T: Serialize>(slot: &Option<CpSlot<T>>) -> Value {
    match slot {
        None => json!({ "state": "idle" }),
        Some(CpSlot::Loading) => json!({ "state": "loading" }),
        Some(CpSlot::Ready(v)) => json!({ "state": "ready", "result": v }),
        Some(CpSlot::Failed(e)) => json!({ "state": "error", "error": e }),
    }
}

/// `checkpointDiffSideFromDoc` echo check — "the diff matches the
/// known request": a `HEAD` side must come back `kind:"head"`, a
/// checkpoint side `kind:"checkpoint"` with the same id. A mismatch
/// is a malformed document, never a rendered patch.
fn diff_side_matches(side: &CheckpointDiffSide, want: &str) -> bool {
    if want == "HEAD" {
        side.kind == "head" && side.id.is_none()
    } else {
        side.kind == "checkpoint" && side.id.as_deref() == Some(want)
    }
}

fn diff_doc_matches(result: &CheckpointDiffResult, a: &str, b: &str) -> bool {
    diff_side_matches(&result.a, a) && diff_side_matches(&result.b, b)
}

/* ------------------------------ host impl ----------------------------- */

impl SurfaceDataHost {
    /// `CheckpointsSurface` mount path — the `checkpointsCapability`
    /// TTL probe plus the gated `list`/`show` reads. The TS effect
    /// chain is `capability → (supports list) → fetchCheckpointsList`
    /// with `CheckpointDetail`'s lazy `show`; there is no `plugin_list`
    /// gate (the probe's catch-all caches `null`).
    pub fn ensure_checkpoints(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        now_ms: u64,
    ) {
        // `capabilityCache`/`capabilityInflight` — probe once per TTL
        // window; ANY failure caches `None` (unavailable).
        if self
            .checkpoints_store
            .cached_capability(machine, now_ms)
            .is_none()
            && self.checkpoints_store.begin_capability_probe(machine)
        {
            let id = self.call_id("cp-cap");
            self.pending.insert(
                id.clone(),
                PendingCall::CheckpointsCapability {
                    machine: machine.to_string(),
                },
            );
            if bridge
                .plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: CHECKPOINTS_PLUGIN_ID.to_string(),
                        command: "capability".to_string(),
                        args: Vec::new(),
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                )
                .is_err()
            {
                // A codec refusal never queues an rpc_result — settle
                // the probe as a cached failure like the TS catch-all.
                self.pending.remove(&id);
                self.checkpoints_store
                    .cache_capability(machine, None, self.frame_now_ms);
                self.checkpoints_store.end_capability_probe(machine);
            }
        }
        // `supports(cap, "list") === true` gate — probing/unavailable/
        // unsupported all leave the list slot untouched.
        let Some(Some(cap)) = self.checkpoints_store.cached_capability(machine, now_ms) else {
            return;
        };
        if !cap.commands.contains("list") {
            return;
        }
        let (need, repo) = {
            let panel = self.checkpoints_ui.entry(scope.to_string()).or_default();
            let need = match &panel.list {
                // Never fetched for the current filter.
                None => true,
                // A dropped pending frame leaves `Loading` with no
                // in-flight call — re-issue instead of hanging.
                Some(CpSlot::Loading) => !self.pending.values().any(|call| {
                    matches!(
                        call,
                        PendingCall::CheckpointsList { scope: s, .. } if s == scope
                    )
                }),
                _ => false,
            };
            (need, panel.repo.clone())
        };
        if need {
            self.issue_checkpoints_list(bridge, machine, scope, repo);
        }
        // Lazy `show` for the selected entry — `CheckpointDetail`'s
        // mount effect; re-issued when a dropped pending leaves
        // `Loading` with nothing in flight.
        let (need_show, selected) = {
            let Some(panel) = self.checkpoints_ui.get(scope) else {
                return;
            };
            let need = match (&panel.selected, &panel.show) {
                (Some(_), None) => true,
                (Some(_), Some(CpSlot::Loading)) => !self.pending.values().any(|call| {
                    matches!(
                        call,
                        PendingCall::CheckpointsShow { scope: s, .. } if s == scope
                    )
                }),
                _ => false,
            };
            (need, panel.selected.clone())
        };
        if need_show {
            if let Some(id) = selected {
                self.issue_checkpoints_show(bridge, machine, scope, &id);
            }
        }
    }

    /// `fetchCheckpointsList` — `list [--repo PATH] [--limit 100]`.
    fn issue_checkpoints_list(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        repo: Option<String>,
    ) {
        let revision = {
            let panel = self.checkpoints_ui.entry(scope.to_string()).or_default();
            panel.list_rev += 1;
            panel.list = Some(CpSlot::Loading);
            panel.list_rev
        };
        let id = self.call_id("cp-list");
        self.pending.insert(
            id.clone(),
            PendingCall::CheckpointsList {
                machine: machine.to_string(),
                scope: scope.to_string(),
                repo: repo.clone(),
                revision,
            },
        );
        let result = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: CHECKPOINTS_PLUGIN_ID.to_string(),
                command: "list".to_string(),
                args: checkpoints_list_args(&CheckpointsListOpts {
                    repo,
                    group: None,
                    limit: Some(CHECKPOINTS_LIST_LIMIT),
                }),
                stdin: None,
                timeout_ms: None,
            },
            &id,
        );
        if let Err(message) = result {
            self.pending.remove(&id);
            if let Some(panel) = self.checkpoints_ui.get_mut(scope) {
                if panel.list_rev == revision {
                    panel.list = Some(CpSlot::Failed(message));
                }
            }
        }
    }

    /// `fetchCheckpointShow` — `show <id>`.
    fn issue_checkpoints_show(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        id: &str,
    ) {
        {
            let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
                return;
            };
            if panel.selected.as_deref() != Some(id) {
                return;
            }
            panel.show = Some(CpSlot::Loading);
        }
        let call_id = self.call_id("cp-show");
        self.pending.insert(
            call_id.clone(),
            PendingCall::CheckpointsShow {
                machine: machine.to_string(),
                scope: scope.to_string(),
                id: id.to_string(),
            },
        );
        let result = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: CHECKPOINTS_PLUGIN_ID.to_string(),
                command: "show".to_string(),
                args: checkpoint_show_args(id, None),
                stdin: None,
                timeout_ms: None,
            },
            &call_id,
        );
        if let Err(message) = result {
            self.pending.remove(&call_id);
            if let Some(panel) = self.checkpoints_ui.get_mut(scope) {
                if panel.selected.as_deref() == Some(id) {
                    panel.show = Some(CpSlot::Failed(message));
                }
            }
        }
    }

    /// `fetchCheckpointDiff` — `diff <a> <b>`; the caller already
    /// gated `a != b` and the `diff` capability (the disabled Compare
    /// button upstream).
    fn issue_checkpoints_diff(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        a: &str,
        b: &str,
    ) {
        let revision = {
            let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
                return;
            };
            if panel.diff_a != a || panel.diff_b != b {
                return;
            }
            panel.diff_rev += 1;
            panel.diff = Some(CpSlot::Loading);
            panel.diff_rev
        };
        let id = self.call_id("cp-diff");
        self.pending.insert(
            id.clone(),
            PendingCall::CheckpointsDiff {
                machine: machine.to_string(),
                scope: scope.to_string(),
                a: a.to_string(),
                b: b.to_string(),
                revision,
            },
        );
        let result = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: CHECKPOINTS_PLUGIN_ID.to_string(),
                command: "diff".to_string(),
                args: checkpoint_diff_args(a, b, None),
                stdin: None,
                timeout_ms: None,
            },
            &id,
        );
        if let Err(message) = result {
            self.pending.remove(&id);
            if let Some(panel) = self.checkpoints_ui.get_mut(scope) {
                if panel.diff_rev == revision && panel.diff_a == a && panel.diff_b == b {
                    panel.diff = Some(CpSlot::Failed(message));
                }
            }
        }
    }

    /// Surface click/input events — the shell drains `click:*`
    /// records and routes the `checkpoints` kind here.
    pub fn checkpoints_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        event: &str,
        now_ms: u64,
    ) {
        match event {
            // The list-section refresh button — `refreshAll`: clears
            // the selection like the TS and re-reads the current
            // repo filter (the plugin cache is invalidated first, the
            // `git_action` Refresh precedent).
            "click:Refresh checkpoints" => {
                bridge.hub().plugins().invalidate(machine);
                if let Some(panel) = self.checkpoints_ui.get_mut(scope) {
                    panel.reset_detail();
                    panel.list = None;
                }
            }
            // Detail view's way back to the list (`一覧復帰`).
            "click:Back to checkpoints:checkpoints" => {
                if let Some(panel) = self.checkpoints_ui.get_mut(scope) {
                    panel.reset_detail();
                }
            }
            e if e.starts_with("click:Checkpoints select:") => {
                let id = &e["click:Checkpoints select:".len()..];
                if id.is_empty() {
                    return;
                }
                // The row must still be in the current list — a stale
                // row can never open a detail the list no longer owns.
                let known = self
                    .checkpoints_ui
                    .get(scope)
                    .and_then(|p| p.list.as_ref())
                    .and_then(|slot| match slot {
                        CpSlot::Ready(list) => Some(list),
                        _ => None,
                    })
                    .is_some_and(|list| list.checkpoints.iter().any(|c| c.id == id));
                if !known {
                    return;
                }
                {
                    let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
                        return;
                    };
                    // Re-selecting the open row is the surface's
                    // "back to list" path — the fixture toggles
                    // `selected_id` the same way.
                    if panel.selected.as_deref() == Some(id) {
                        panel.reset_detail();
                        return;
                    }
                    panel.selected = Some(id.to_string());
                    panel.show = Some(CpSlot::Loading);
                    // `DiffPane` `useEffect([defaultA])` — the new
                    // selection re-bases side A and clears the result.
                    panel.diff_a = id.to_string();
                    panel.diff_b = "HEAD".to_string();
                    panel.diff = None;
                    panel.open_select = None;
                }
                self.issue_checkpoints_show(bridge, machine, scope, id);
            }
            e if e.starts_with("click:Checkpoints open:") => {
                let which = &e["click:Checkpoints open:".len()..];
                let next = match which {
                    "repo" => Some(CheckpointsOpenSelect::Repo),
                    "diffA" => Some(CheckpointsOpenSelect::DiffA),
                    "diffB" => Some(CheckpointsOpenSelect::DiffB),
                    _ => None,
                };
                let Some(next) = next else { return };
                if let Some(panel) = self.checkpoints_ui.get_mut(scope) {
                    panel.open_select = if panel.open_select == Some(next) {
                        None
                    } else {
                        Some(next)
                    };
                }
            }
            e if e.starts_with("click:Checkpoints pick:") => {
                self.checkpoints_pick(
                    bridge,
                    machine,
                    scope,
                    &e["click:Checkpoints pick:".len()..],
                );
            }
            "click:Checkpoints compare" => {
                // `disabled={loading || sideA === sideB}` plus the
                // `supports(cap, "diff")` gate — an unsupported or
                // probing capability never issues the call.
                let supported = self
                    .checkpoints_store
                    .cached_capability(machine, now_ms)
                    .flatten()
                    .is_some_and(|cap| cap.commands.contains("diff"));
                if !supported {
                    return;
                }
                let (a, b) = {
                    let Some(panel) = self.checkpoints_ui.get(scope) else {
                        return;
                    };
                    (panel.diff_a.clone(), panel.diff_b.clone())
                };
                // `HEAD..HEAD` fails upstream (`usage`) — never sent.
                if a == b || (a == "HEAD" && b == "HEAD") {
                    return;
                }
                self.issue_checkpoints_diff(bridge, machine, scope, &a, &b);
            }
            _ => {}
        }
    }

    /// `SelectItem` activation — `pick:{which}:{index}` resolves
    /// against the same ordering the renderer emitted (repo: "All
    /// repositories" + sorted roots; diff sides: `HEAD` + list order).
    fn checkpoints_pick(&mut self, bridge: &BridgeHost, machine: &str, scope: &str, rest: &str) {
        let Some((which, index)) = rest.split_once(':') else {
            return;
        };
        let Ok(index) = index.parse::<usize>() else {
            return;
        };
        match which {
            "repo" => {
                // `Some(repo)` = a valid pick; the inner `Option` is
                // the applied `--repo` filter (`None` = all repos).
                let picked = {
                    let Some(panel) = self.checkpoints_ui.get(scope) else {
                        return;
                    };
                    if index == 0 {
                        Some(None)
                    } else {
                        panel.repos.iter().nth(index - 1).cloned().map(Some)
                    }
                };
                let Some(repo) = picked else { return };
                {
                    let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
                        return;
                    };
                    panel.open_select = None;
                    if panel.repo == repo {
                        return;
                    }
                    panel.repo = repo.clone();
                    panel.reset_detail();
                    panel.list = None;
                }
                // `loadList` — the filter change re-reads immediately
                // rather than waiting for the next ensure tick.
                self.issue_checkpoints_list(bridge, machine, scope, repo);
            }
            "diffA" | "diffB" => {
                // Options: `HEAD` + the current list's entries, in
                // list order — identical to the renderer's build.
                let picked = {
                    let Some(panel) = self.checkpoints_ui.get(scope) else {
                        return;
                    };
                    let entries = match &panel.list {
                        Some(CpSlot::Ready(list)) => &list.checkpoints,
                        _ => return,
                    };
                    if index == 0 {
                        Some("HEAD".to_string())
                    } else {
                        entries.get(index - 1).map(|e| e.id.clone())
                    }
                };
                let Some(picked) = picked else { return };
                {
                    let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
                        return;
                    };
                    panel.open_select = None;
                    let slot = if which == "diffA" {
                        &mut panel.diff_a
                    } else {
                        &mut panel.diff_b
                    };
                    if *slot == picked {
                        return;
                    }
                    *slot = picked;
                    // A stale patch must never sit under new side
                    // labels — the next Compare re-reads.
                    panel.diff = None;
                }
            }
            _ => {}
        }
    }

    /* ------------------------- rpc_result handlers ------------------- */

    /// `checkpointsCapability` probe — caches the verdict under the
    /// store TTL (ok 30 s / failure 10 s); ANY failure (boundary,
    /// foreign contract, malformed doc, send refusal) caches `None`.
    pub(super) fn checkpoints_capability_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let cap = if frame.ok {
            frame
                .result
                .as_ref()
                .and_then(checkpoints_capability_from_doc)
        } else {
            None
        };
        self.checkpoints_store
            .cache_capability(machine, cap, self.frame_now_ms);
        self.checkpoints_store.end_capability_probe(machine);
    }

    /// `list` result — applies only while the issued revision and
    /// repo filter are still current (the TS `cancelled` guard). A
    /// refreshed list that no longer contains `selected` evicts the
    /// whole detail chain — a vanished ref's old payload never
    /// survives.
    pub(super) fn checkpoints_list_result(
        &mut self,
        scope: &str,
        repo: &Option<String>,
        revision: u64,
        frame: &RpcResultFrame,
    ) {
        let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
            return;
        };
        if panel.list_rev != revision || panel.repo.as_deref() != repo.as_deref() {
            return;
        }
        panel.list = Some(if !frame.ok {
            CpSlot::Failed(checkpoints_frame_error_text(frame))
        } else {
            match frame.result.as_ref().and_then(checkpoints_list_from_doc) {
                Some(list) => {
                    for entry in &list.checkpoints {
                        panel.repos.insert(entry.repo_root.clone());
                    }
                    let gone = panel
                        .selected
                        .as_ref()
                        .is_some_and(|sel| !list.checkpoints.iter().any(|e| &e.id == sel));
                    if gone {
                        panel.reset_detail();
                    }
                    CpSlot::Ready(list)
                }
                None => CpSlot::Failed(checkpoints_bad_output_text("list")),
            }
        });
    }

    /// `show` result — applies only while `selected` still names the
    /// requested id; the echoed `checkpoint.id` must match too
    /// (`badOutput("show")` on a mismatched document).
    pub(super) fn checkpoints_show_result(
        &mut self,
        scope: &str,
        id: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
            return;
        };
        if panel.selected.as_deref() != Some(id) {
            return;
        }
        panel.show = Some(if !frame.ok {
            CpSlot::Failed(checkpoints_frame_error_text(frame))
        } else {
            match frame.result.as_ref().and_then(checkpoint_show_from_doc) {
                Some(show) if show.checkpoint.id == id => CpSlot::Ready(show),
                _ => CpSlot::Failed(checkpoints_bad_output_text("show")),
            }
        });
    }

    /// `diff` result — applies only while the requested sides are
    /// still current; the echoed `a`/`b` must describe the request
    /// (`badOutput("diff")` on a mismatched document).
    pub(super) fn checkpoints_diff_result(
        &mut self,
        scope: &str,
        a: &str,
        b: &str,
        revision: u64,
        frame: &RpcResultFrame,
    ) {
        let Some(panel) = self.checkpoints_ui.get_mut(scope) else {
            return;
        };
        if panel.diff_rev != revision || panel.diff_a != a || panel.diff_b != b {
            return;
        }
        panel.diff = Some(if !frame.ok {
            CpSlot::Failed(checkpoints_frame_error_text(frame))
        } else {
            match frame.result.as_ref().and_then(checkpoint_diff_from_doc) {
                Some(diff) if diff_doc_matches(&diff, a, b) => CpSlot::Ready(diff),
                _ => CpSlot::Failed(checkpoints_bad_output_text("diff")),
            }
        });
    }

    /* --------------------------- lifecycle ---------------------------- */

    /// Prune — drop state for machines that left the host list or
    /// went offline/disabled (the sessions/automations `*_sync_machines`
    /// precedent). Run once per frame beside `automations_sync_machines`.
    pub fn checkpoints_sync_machines(&mut self, bridge: &BridgeHost) {
        let mut keep = std::collections::HashSet::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            if m.enabled == Some(false)
                || matches!(m.status.as_deref(), Some("offline") | Some("disabled"))
            {
                continue;
            }
            keep.insert(id);
        }
        self.checkpoints_store.prune(&keep);
        self.checkpoints_ui.retain(|scope, _| {
            scope
                .split('\n')
                .next()
                .map(|m| keep.contains(m))
                .unwrap_or(false)
        });
        self.pending
            .retain(|_, call| call.checkpoints_machine().is_none_or(|m| keep.contains(m)));
    }

    /* ------------------------------ props ------------------------------ */

    /// `CheckpointsSurfaceView` props — everything `render_live`
    /// needs, built fresh each frame from the panel state. `cap`
    /// absent = probing, `null` = unavailable (the TS tri-state);
    /// `mutationCommands` is always empty — this unit is read-only.
    pub fn checkpoints_props(&self, machine: &str, scope: &str) -> Value {
        let panel = self.checkpoints_ui.get(scope);
        let mut props = json!({
            "repo": panel.and_then(|p| p.repo.clone()),
            "repos": panel
                .map(|p| p.repos.iter().cloned().collect::<Vec<_>>())
                .unwrap_or_default(),
            "list": cp_slot_prop(&panel.and_then(|p| p.list.clone())),
            "selected": panel.and_then(|p| p.selected.clone()),
            "show": cp_slot_prop(&panel.and_then(|p| p.show.clone())),
            "diffA": panel.map(|p| p.diff_a.clone()).unwrap_or_else(|| "HEAD".to_string()),
            "diffB": panel.map(|p| p.diff_b.clone()).unwrap_or_else(|| "HEAD".to_string()),
            "diff": cp_slot_prop(&panel.and_then(|p| p.diff.clone())),
            "openSelect": panel.and_then(|p| p.open_select).map(|o| match o {
                CheckpointsOpenSelect::Repo => "repo",
                CheckpointsOpenSelect::DiffA => "diffA",
                CheckpointsOpenSelect::DiffB => "diffB",
            }),
        });
        match self
            .checkpoints_store
            .cached_capability(machine, self.frame_now_ms)
        {
            // Absent key = still probing (the ensure pump owns the
            // probe); `null` = the cached failure verdict.
            None => {}
            Some(None) => {
                props["cap"] = Value::Null;
            }
            Some(Some(cap)) => {
                let mut commands: Vec<String> = cap.commands.iter().cloned().collect();
                commands.sort();
                props["cap"] = json!({
                    "contract": cap.contract,
                    "commands": commands,
                    // Read-only unit (#1815): mutation chrome stays
                    // hidden even when the host advertises it —
                    // create/save/delete/restore*/gc/prune are outside
                    // this ticket's accepted operations.
                    "mutationCommands": Vec::<String>::new(),
                    "readOnly": true,
                });
            }
        }
        props
    }
}

impl PendingCall {
    /// Machine a checkpoints call belongs to — the foreign-result
    /// guard and the offline prune both key on it.
    pub(super) fn checkpoints_machine(&self) -> Option<&str> {
        match self {
            Self::CheckpointsCapability { machine }
            | Self::CheckpointsList { machine, .. }
            | Self::CheckpointsShow { machine, .. }
            | Self::CheckpointsDiff { machine, .. } => Some(machine),
            _ => None,
        }
    }
}

/* ------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_host::LOCAL_MACHINE;
    use crate::checkpoints::CheckpointsUnavailableReason;
    use protocol_codec::ClientFrame;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Recorded client frames + fixture replies through the normal
    /// server-frame queue — the `usage_panel` test rig shape.
    struct Rig {
        bridge: BridgeHost,
        sent: Rc<RefCell<Vec<ClientFrame>>>,
        data: SurfaceDataHost,
        now: u64,
    }

    const SCOPE: &str = "local\nw1";

    impl Rig {
        fn new() -> Self {
            let mut bridge = BridgeHost::isolated_for_test();
            let sent = bridge.record_client_frames();
            assert_eq!(bridge.machines.len(), 1);
            assert_eq!(bridge.machines[0].id.as_deref(), Some(LOCAL_MACHINE));
            bridge.machines[0].status = Some("online".into());
            let data = SurfaceDataHost::new();
            Self {
                bridge,
                sent,
                data,
                now: 0,
            }
        }

        /// Next recorded `plugin_call` frame for `command` on the
        /// checkpoints plugin — removed so later takes see fresh sends.
        fn take(&mut self, command: &str) -> Value {
            let mut frames = self.sent.borrow_mut();
            let index = frames
                .iter()
                .position(|frame| match frame {
                    ClientFrame::PluginCall {
                        machine,
                        plugin,
                        command: c,
                        ..
                    } => {
                        machine.as_deref() == Some(LOCAL_MACHINE)
                            && plugin == CHECKPOINTS_PLUGIN_ID
                            && c == command
                    }
                    _ => false,
                })
                .unwrap_or_else(|| panic!("missing checkpoints {command}: {frames:?}"));
            serde_json::to_value(frames.remove(index)).unwrap()
        }

        fn sent_command(&self, command: &str) -> bool {
            self.sent
                .borrow()
                .iter()
                .any(|f| matches!(f, ClientFrame::PluginCall { command: c, .. } if c == command))
        }

        fn reply(&mut self, request: &Value, result: Value) {
            self.bridge.inject_server_frame_for_test(json!({
                "type":"rpc_result", "machine":request["machine"], "id":request["id"],
                "ok":result.get("error").is_none(), "error":result.get("error"), "result":result,
            }));
            self.data.poll(&mut self.bridge, &mut Vec::new(), self.now);
        }

        fn reply_error(&mut self, request: &Value, code: &str, detail: &str) {
            self.bridge.inject_server_frame_for_test(json!({
                "type":"rpc_result", "machine":request["machine"], "id":request["id"],
                "ok":false, "error":{"code":code,"message":detail},
            }));
            self.data.poll(&mut self.bridge, &mut Vec::new(), self.now);
        }

        fn ensure(&mut self) {
            self.data
                .ensure_checkpoints(&self.bridge, LOCAL_MACHINE, SCOPE, self.now);
        }

        fn action(&mut self, event: &str) {
            self.data
                .checkpoints_action(&self.bridge, LOCAL_MACHINE, SCOPE, event, self.now);
        }

        fn props(&self) -> Value {
            self.data.checkpoints_props(LOCAL_MACHINE, SCOPE)
        }

        /// capability → list for the unscoped surface; returns the
        /// recorded `list` request awaiting its reply.
        fn ready(&mut self) -> Value {
            self.ensure();
            let cap = self.take("capability");
            self.reply(
                &cap,
                json!({
                    "contract":"herdr-plugins.checkpoints/v1",
                    "commands":["list","show","diff","plan"],
                    "mutation_commands":["create","delete","restore","gc"],
                    "read_only":false
                }),
            );
            self.ensure();
            self.take("list")
        }
    }

    fn entry_json(id: &str, repo: &str) -> Value {
        json!({
            "id": id,
            "repo_root": repo,
            "repo_key": "k",
            "ref": format!("refs/hoxay/checkpoints/{id}"),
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

    fn list_doc(entries: Vec<Value>) -> Value {
        json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "list",
            "repo_root": null,
            "count": entries.len(),
            "total": entries.len(),
            "truncated": false,
            "checkpoints": entries,
            "generated_at": "2026-01-01T00:00:01Z"
        })
    }

    fn show_doc(id: &str, repo: &str, ref_exists: bool) -> Value {
        json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "show",
            "checkpoint": entry_json(id, repo),
            "repo_root": repo,
            "ref": {"name": format!("refs/hoxay/checkpoints/{id}"), "exists": ref_exists, "oid": "deadbeef"},
            "summary": {"output": " src/a.rs | 2 +-", "truncated": false, "bytes": 18},
            "summary_error": null,
            "generated_at": "2026-01-01T00:00:02Z"
        })
    }

    fn diff_doc(a: &str, b: &str, patch: &str) -> Value {
        let side = |v: &str| {
            if v == "HEAD" {
                json!({"kind":"head","id":null,"rev":"HEAD","commit":null})
            } else {
                json!({"kind":"checkpoint","id":v,"rev":format!("refs/hoxay/checkpoints/{v}"),"commit":"deadbeef"})
            }
        };
        json!({
            "contract": "herdr-plugins.checkpoints/v1",
            "command": "diff",
            "repo_root": "/repo-a",
            "a": side(a),
            "b": side(b),
            "patch": patch,
            "truncated": false,
            "bytes": patch.len(),
            "generated_at": "2026-01-01T00:00:03Z"
        })
    }

    #[test]
    fn repo_switch_list_show_diff_and_back() {
        let mut rig = Rig::new();
        let list = rig.ready();
        // Unscoped list carries both repos' checkpoints.
        assert!(list["args"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a != "--repo"));
        rig.reply(
            &list,
            list_doc(vec![
                entry_json("cp-1", "/repo-a"),
                entry_json("cp-2", "/repo-b"),
            ]),
        );
        let props = rig.props();
        assert_eq!(props["list"]["state"], "ready");
        assert_eq!(
            props["list"]["result"]["checkpoints"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(props["repos"], json!(["/repo-a", "/repo-b"]));
        // Read-only capability: mutation commands never surface.
        assert_eq!(props["cap"]["mutationCommands"], json!([]));

        // Repo switch → `list --repo /repo-b`.
        rig.action("click:Checkpoints open:repo");
        assert_eq!(rig.props()["openSelect"], "repo");
        rig.action("click:Checkpoints pick:repo:2");
        let scoped = rig.take("list");
        let args = scoped["args"].as_array().unwrap();
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--repo" && w[1] == "/repo-b"),
            "{args:?}"
        );
        rig.reply(&scoped, list_doc(vec![entry_json("cp-2", "/repo-b")]));
        assert_eq!(rig.props()["repo"], "/repo-b");
        assert_eq!(
            rig.props()["list"]["result"]["checkpoints"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // Select → `show cp-2` → ref.exists + summary readback.
        rig.action("click:Checkpoints select:cp-2");
        let show = rig.take("show");
        assert_eq!(show["args"], json!(["cp-2"]));
        rig.reply(&show, show_doc("cp-2", "/repo-b", true));
        let props = rig.props();
        assert_eq!(props["selected"], "cp-2");
        assert_eq!(props["show"]["state"], "ready");
        assert_eq!(props["show"]["result"]["ref_"]["exists"], true);
        assert_eq!(props["diffA"], "cp-2");
        assert_eq!(props["diffB"], "HEAD");

        // Compare → `diff cp-2 HEAD` → patch matches the request echo.
        rig.action("click:Checkpoints compare");
        let diff = rig.take("diff");
        assert_eq!(diff["args"], json!(["cp-2", "HEAD"]));
        rig.reply(&diff, diff_doc("cp-2", "HEAD", "@@ -1 +1 @@\n-old\n+new\n"));
        let props = rig.props();
        assert_eq!(props["diff"]["state"], "ready");
        assert!(props["diff"]["result"]["patch"]
            .as_str()
            .unwrap()
            .contains("+new"));

        // Back to the list — detail slots cleared, list intact.
        rig.action("click:Back to checkpoints:checkpoints");
        let props = rig.props();
        assert!(props["selected"].is_null());
        assert_eq!(props["show"]["state"], "idle");
        assert_eq!(props["diff"]["state"], "idle");
        assert_eq!(props["list"]["state"], "ready");
    }

    #[test]
    fn ref_missing_empty_diff_unsupported_and_fetch_failure_are_distinct() {
        let mut rig = Rig::new();
        let list = rig.ready();
        rig.reply(&list, list_doc(vec![entry_json("cp-1", "/repo-a")]));

        // ref.exists=false stays visible — honest missing-ref state.
        rig.action("click:Checkpoints select:cp-1");
        let show = rig.take("show");
        rig.reply(&show, show_doc("cp-1", "/repo-a", false));
        assert_eq!(rig.props()["show"]["result"]["ref_"]["exists"], false);

        // Empty diff is a ready result with an empty patch — distinct
        // from loading/failure.
        rig.action("click:Checkpoints compare");
        let diff = rig.take("diff");
        rig.reply(&diff, diff_doc("cp-1", "HEAD", ""));
        let props = rig.props();
        assert_eq!(props["diff"]["state"], "ready");
        assert_eq!(props["diff"]["result"]["patch"], "");

        // Fetch failure — a plugin error lands as classified text.
        rig.action("click:Checkpoints compare");
        let diff = rig.take("diff");
        rig.reply_error(&diff, "unknown_checkpoint", "cp-1 is gone");
        let props = rig.props();
        assert_eq!(props["diff"]["state"], "error");
        assert!(props["diff"]["error"]
            .as_str()
            .unwrap()
            .contains("unknown checkpoint"));

        // Unsupported — a capability without `diff` never issues the
        // call; the surface gates instead.
        let mut rig2 = Rig::new();
        rig2.ensure();
        let cap = rig2.take("capability");
        rig2.reply(
            &cap,
            json!({
                "contract":"herdr-plugins.checkpoints/v1",
                "commands":["list"],
                "mutation_commands":[],
                "read_only":true
            }),
        );
        rig2.ensure();
        let list = rig2.take("list");
        rig2.reply(&list, list_doc(vec![entry_json("cp-1", "/repo-a")]));
        rig2.action("click:Checkpoints select:cp-1");
        let show = rig2.take("show");
        rig2.reply(&show, show_doc("cp-1", "/repo-a", true));
        // `diff` unsupported → Compare is a no-op, no frame is sent.
        rig2.action("click:Checkpoints compare");
        rig2.ensure();
        assert!(!rig2.sent_command("diff"));
        assert_eq!(rig2.props()["diff"]["state"], "idle");
    }

    #[test]
    fn vanished_selection_and_mismatched_docs_never_render_stale() {
        let mut rig = Rig::new();
        let list = rig.ready();
        rig.reply(
            &list,
            list_doc(vec![
                entry_json("cp-1", "/repo-a"),
                entry_json("cp-2", "/repo-a"),
            ]),
        );
        rig.action("click:Checkpoints select:cp-1");
        let show = rig.take("show");
        rig.reply(&show, show_doc("cp-1", "/repo-a", true));
        assert_eq!(rig.props()["selected"], "cp-1");

        // A `show` doc echoing a different id is bad output, not data.
        rig.action("click:Checkpoints select:cp-2");
        let show = rig.take("show");
        rig.reply(&show, show_doc("cp-1", "/repo-a", true));
        let props = rig.props();
        assert_eq!(props["show"]["state"], "error");
        assert!(props["show"]["error"]
            .as_str()
            .unwrap()
            .contains("unrecognized"));

        // List refresh dropping cp-2 evicts selection + show + diff —
        // the vanished ref's payload cannot linger.
        rig.action("click:Refresh checkpoints");
        rig.ensure();
        let list = rig.take("list");
        rig.reply(&list, list_doc(vec![entry_json("cp-1", "/repo-a")]));
        let props = rig.props();
        assert!(props["selected"].is_null());
        assert_eq!(props["show"]["state"], "idle");
        assert_eq!(props["diff"]["state"], "idle");
        assert_eq!(
            props["list"]["result"]["checkpoints"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // A diff doc whose echoed sides don't match the request is
        // rejected the same way.
        rig.action("click:Checkpoints select:cp-1");
        let show = rig.take("show");
        rig.reply(&show, show_doc("cp-1", "/repo-a", true));
        rig.action("click:Checkpoints compare");
        let diff = rig.take("diff");
        // cp-1 → HEAD requested; reply claims cp-2 → HEAD.
        rig.reply(&diff, diff_doc("cp-2", "HEAD", "@@ bogus"));
        let props = rig.props();
        assert_eq!(props["diff"]["state"], "error");
        assert!(props["diff"]["error"]
            .as_str()
            .unwrap()
            .contains("unrecognized"));
    }

    #[test]
    fn capability_failure_and_list_failure_stay_distinct() {
        let mut rig = Rig::new();
        rig.ensure();
        let cap = rig.take("capability");
        // Boundary failure → cached `null` → unavailable tri-state.
        rig.reply_error(&cap, "plugin_not_installed", "missing");
        let props = rig.props();
        // `cap` key present and null — the unavailable verdict, not
        // the absent probing key.
        assert_eq!(props.get("cap"), Some(&Value::Null));
        assert_eq!(props["list"]["state"], "idle");
        // No list call was ever issued for an unavailable plugin.
        assert!(!rig.sent_command("list"));

        // Plugin present but `list` fetch fails → classified error.
        let mut rig2 = Rig::new();
        rig2.ensure();
        let cap = rig2.take("capability");
        rig2.reply(
            &cap,
            json!({
                "contract":"herdr-plugins.checkpoints/v1",
                "commands":["list","show","diff"],
                "mutation_commands":[],
                "read_only":true
            }),
        );
        rig2.ensure();
        let list = rig2.take("list");
        rig2.reply_error(&list, "not_a_repo", "no git repository");
        let props = rig2.props();
        assert_eq!(props["list"]["state"], "error");
        assert!(props["list"]["error"]
            .as_str()
            .unwrap()
            .contains("not a git repository"));
        let _ = CheckpointsUnavailableReason::NotInstalled;
    }
}
