//! Workspace-row git badges (Pen KGigE ahead/behind/diff items) — the
//! `worktree.list` RPC carries branch names only, so the counts come
//! from the `rebuildup.git` plugin's `status` contract (ADR-0011),
//! resolved once per workspace through a representative pane.
//!
//! `sync` runs once per frame beside `WorktreeIndex::sync`: every
//! workspace with a pane cwd gets a TTL-gated, in-flight-deduped
//! `plugin_call git status <pane>` under a `wsg-` request id, and
//! `handle_results` merges replies into `"{machine}\n{workspace_id}"`
//! → [`GitBadges`]. Failures are silent — a non-git workspace simply
//! renders no badges, same as an unresolved branch.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use protocol_codec::SessionSnapshot;

use crate::bridge_host::{BridgeHost, PluginCallSpec, RpcResultFrame};
use crate::git::{git_status_from_doc, GitStatusReport, GIT_PLUGIN_ID};

/// `wsg-` request-id prefix — claimed out of the rpc_result
/// passthrough in `shell.rs` and exempt from machine-error marking
/// in `host/bridge.rs` (non-git cwds fail by design).
pub const WSG_ID_PREFIX: &str = "wsg-";

/// Refresh cadence — matches the worktree index's 60s repo cache;
/// badge staleness is cosmetic next to pane/agent churn.
const BADGE_TTL: Duration = Duration::from_secs(60);

/// The three Pen "Git Items" counters. `None` fields stay hidden —
/// Pen disables zero-count items (`enabled:false` descendants).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitBadges {
    pub ahead: u64,
    pub behind: u64,
    /// staged + unstaged + untracked + conflicted — the file-diff
    /// item's "changed files" count.
    pub dirty: u64,
}

impl GitBadges {
    /// `true` when every counter is zero — the row renders the branch
    /// item alone, exactly like a Pen row with all badge items off.
    pub fn is_empty(&self) -> bool {
        self.ahead == 0 && self.behind == 0 && self.dirty == 0
    }
}

/// In-flight `git status` call — request id → fetch context.
struct PendingBadge {
    machine: String,
    workspace_id: String,
}

/// Per-workspace badge cache + fetch machinery — owned by the shell
/// beside `WorktreeIndex`.
#[derive(Default)]
pub struct WorkspaceGitIndex {
    /// `"{machine}\n{workspace_id}"` → last good badges.
    badges: HashMap<String, (GitBadges, Instant)>,
    /// `"{machine}\n{workspace_id}"` → last failed fetch. Issue #1603:
    /// without this, a workspace whose git plugin errors
    /// (`plugin_not_installed`, unreachable machine, non-git cwd)
    /// re-issued `git status` on *every frame* — ~200k plugin ops in a
    /// 90 s soak. Failures now hold the same [`BADGE_TTL`] cadence as
    /// successes; last good badges still survive underneath.
    failed_at: HashMap<String, Instant>,
    /// `"{machine}\n{workspace_id}"` in-flight dedupe.
    inflight: HashSet<String>,
    /// `wsg-` request id → fetch context.
    pending: HashMap<String, PendingBadge>,
    /// workspace_id → representative pane_id per machine, refreshed
    /// by `sync` (first pane with a cwd, snapshot order).
    reps: HashMap<String, HashMap<String, String>>,
    next_id: u64,
}

impl WorkspaceGitIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Per-frame pump — resolve each workspace's representative pane
    /// and issue TTL-gated status calls. Cheap no-op when everything
    /// is cached or in flight.
    pub fn sync(&mut self, bridge: &BridgeHost, snapshots: &HashMap<String, SessionSnapshot>) {
        let now = Instant::now();
        for (machine, snapshot) in snapshots {
            let panes = snapshot.panes.as_deref().unwrap_or(&[]);
            let mut reps = HashMap::new();
            for ws in snapshot.workspaces.as_deref().unwrap_or(&[]) {
                let Some(ws_id) = ws.workspace_id.as_deref() else {
                    continue;
                };
                // First pane carrying a cwd represents the workspace's
                // repo — multi-repo workspaces resolve to the first,
                // matching the single-branch row Pen renders.
                let rep = panes
                    .iter()
                    .find(|p| {
                        p.workspace_id.as_deref() == Some(ws_id)
                            && (p.cwd.is_some() || p.foreground_cwd.is_some())
                    })
                    .and_then(|p| p.pane_id.clone());
                if let Some(pane_id) = rep {
                    reps.insert(ws_id.to_string(), pane_id);
                }
            }
            self.reps.insert(machine.clone(), reps);
        }
        // Prune reps/badges/failures for machines no longer snapshotted.
        self.reps.retain(|m, _| snapshots.contains_key(m));
        self.badges.retain(|k, _| {
            let machine = k.split('\n').next().unwrap_or("");
            snapshots.contains_key(machine)
        });
        self.failed_at.retain(|k, _| {
            let machine = k.split('\n').next().unwrap_or("");
            snapshots.contains_key(machine)
        });

        for (machine, reps) in &self.reps {
            for (ws_id, pane_id) in reps {
                let key = index_key(machine, ws_id);
                if self.inflight.contains(&key) {
                    continue;
                }
                if self
                    .badges
                    .get(&key)
                    .is_some_and(|(_, at)| now.duration_since(*at) < BADGE_TTL)
                {
                    continue;
                }
                if self
                    .failed_at
                    .get(&key)
                    .is_some_and(|at| now.duration_since(*at) < BADGE_TTL)
                {
                    continue;
                }
                self.next_id += 1;
                let id = format!("{WSG_ID_PREFIX}{}", self.next_id);
                if bridge
                    .plugin_call(
                        machine,
                        PluginCallSpec {
                            plugin: GIT_PLUGIN_ID.to_string(),
                            command: "status".to_string(),
                            args: vec![pane_id.clone()],
                            stdin: None,
                            timeout_ms: None,
                        },
                        &id,
                    )
                    .is_err()
                {
                    continue;
                }
                self.inflight.insert(key.clone());
                self.pending.insert(
                    id,
                    PendingBadge {
                        machine: machine.clone(),
                        workspace_id: ws_id.clone(),
                    },
                );
            }
        }
    }

    /// `wt-`-style result merge — parse the plugin's status document
    /// into badges for the pending workspace. Failures only clear the
    /// in-flight marks (last good badges survive, like `GitStore`).
    pub fn handle_results(&mut self, frames: &[RpcResultFrame]) {
        for frame in frames {
            let Some(pending) = self.pending.remove(&frame.id) else {
                continue;
            };
            let key = index_key(&pending.machine, &pending.workspace_id);
            self.inflight.remove(&key);
            if !frame.ok {
                self.failed_at.insert(key, Instant::now());
                continue;
            }
            let Some(doc) = frame.result.as_ref() else {
                self.failed_at.insert(key, Instant::now());
                continue;
            };
            if let Some(report) = git_status_from_doc(doc) {
                self.failed_at.remove(&key);
                self.badges
                    .insert(key, (badges_from_report(&report), Instant::now()));
            } else {
                self.failed_at.insert(key, Instant::now());
            }
        }
    }

    /// The row's badge triple — `None` while unresolved/loading so the
    /// row renders branch-only (no layout shift on late data).
    pub fn badges(&self, machine: &str, workspace_id: &str) -> Option<GitBadges> {
        self.badges
            .get(&index_key(machine, workspace_id))
            .map(|(b, _)| *b)
    }
}

/// `"{machine}\n{workspace_id}"` — same index-key shape as
/// `WorktreeIndex`.
fn index_key(machine: &str, workspace_id: &str) -> String {
    format!("{machine}\n{workspace_id}")
}

/// `GitStatusReport` → row badges. Missing counts read as zero;
/// a status without branch info still contributes its dirty count.
fn badges_from_report(report: &GitStatusReport) -> GitBadges {
    let num = |v: f64| v.max(0.0) as u64;
    GitBadges {
        ahead: report.branch.ahead.map(num).unwrap_or(0),
        behind: report.branch.behind.map(num).unwrap_or(0),
        dirty: num(report.changes.staged)
            + num(report.changes.unstaged)
            + num(report.changes.untracked)
            + num(report.changes.conflicted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn status_doc() -> Value {
        json!({
            "pane_id": "w1:p1",
            "repo": {"root": "/repo"},
            "branch": {"name": "main", "upstream": "origin/main", "ahead": 1, "behind": 3},
            "changes": {"staged": 1, "unstaged": 2, "untracked": 4, "conflicted": 0}
        })
    }

    #[test]
    fn report_maps_to_badges() {
        let report = git_status_from_doc(&status_doc()).unwrap();
        let b = badges_from_report(&report);
        assert_eq!(b.ahead, 1);
        assert_eq!(b.behind, 3);
        assert_eq!(b.dirty, 7);
        assert!(!b.is_empty());
    }

    #[test]
    fn zero_report_is_empty() {
        let doc = json!({
            "pane_id": "w1:p1",
            "repo": {"root": "/repo"},
            "branch": {"name": "main"},
            "changes": {}
        });
        let report = git_status_from_doc(&doc).unwrap();
        assert!(badges_from_report(&report).is_empty());
    }
}
