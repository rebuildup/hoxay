//! Workspace → Git branch resolution (issue #657) — port of
//! `src/shell/part08/worktrees.ts` (issue #109, spec
//! `docs/design/part01/info-architecture.md` §3).
//!
//! herdr's session snapshot carries `WorkspaceInfo.worktree` (repo
//! identity + checkout path) but no branch; branches live behind the
//! `worktree.list` RPC, which returns every known worktree of a repo
//! with `branch` and `open_workspace_id`.
//!
//! This module keeps a per-machine cache of `worktree.list` results
//! (60 s TTL, in-flight deduped), resolves each workspace's branch,
//! and exposes the `${machine}\n${workspace_id}` → branch index that
//! `state-projections` already consumes for workspace titles, sidebar
//! rows, palette keywords and go-to rows.
//!
//! RPC plumbing: the TS module calls `callRpc` and correlates on the
//! request id; here [`WorktreeIndex::sync`] hands each request to an
//! `issue` callback (the view routes it through `BridgeHost`) and
//! [`WorktreeIndex::handle_result`] consumes the matching `rpc_result`
//! frame. Failures are ignored exactly like the TS `.catch(()` —
//! `worktree.list` fails for non-git cwds and unreachable machines;
//! absence of a branch is a normal state, not an error surface.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use protocol_codec::{SessionSnapshot, WorktreeListEntry, WorktreeListResult, WorkspaceInfo};
use serde_json::Value;

/// `CACHE_TTL_MS` — repo caches refresh after 60 s.
const CACHE_TTL: Duration = Duration::from_secs(60);

/// One cached `worktree.list` response.
#[derive(Debug, Clone)]
struct RepoCache {
    entries: Vec<WorktreeListEntry>,
    fetched_at: Instant,
}

/// An issued-but-unanswered `worktree.list` request.
#[derive(Debug, Clone)]
struct PendingRequest {
    machine: String,
    /// The cache slot this request fills (`repo_key` or `cwd:<path>`).
    request_key: String,
}


/// `cwd` is already covered when some cached worktree entry's path
/// equals it or is a path-prefix of it — the TS `coveredByCache` check
/// that avoids re-fetching a repo the cwd request would resolve into.
fn cwd_request(
    cache: &HashMap<String, RepoCache>,
    cwd: &str,
) -> Option<(String, Value)> {
    let covered = cache.values().any(|c| {
        c.entries.iter().any(|e| {
            e.path.as_deref().is_some_and(|path| {
                let p = normalize_path(path);
                let t = normalize_path(cwd);
                t == p || t.starts_with(&format!("{p}/")) || t.starts_with(&format!("{p}\\"))
            })
        })
    });
    if covered {
        return None;
    }
    Some((
        format!("cwd:{cwd}"),
        serde_json::json!({ "cwd": cwd }),
    ))
}

/// machine id → repo_key → cached `worktree.list` result.
type RepoCaches = HashMap<String, HashMap<String, RepoCache>>;

/// `${machine}\n${workspace_id}` → branch name — the index key format
/// `state_projections` uses everywhere.
pub type BranchIndex = HashMap<String, String>;

fn index_key(machine: &str, workspace_id: &str) -> String {
    format!("{machine}\n{workspace_id}")
}

/// TS `normalizePath` — strip trailing slashes for prefix compares.
fn normalize_path(path: &str) -> String {
    path.trim_end_matches(['/', '\\']).to_string()
}

/// `resolveWorkspaceBranch` — order: herdr's `open_workspace_id`
/// link, then exact checkout-path match (worktree-backed workspaces),
/// then longest-prefix cwd match (plain git workspaces whose panes
/// sit inside a worktree checkout).
pub fn resolve_workspace_branch(
    ws: &WorkspaceInfo,
    entries: &[WorktreeListEntry],
    cwd: Option<&str>,
) -> Option<String> {
    let ws_id = ws.workspace_id.as_deref()?;
    if let Some(open) = entries
        .iter()
        .find(|e| e.open_workspace_id.as_deref() == Some(ws_id))
    {
        if let Some(branch) = open.branch.as_deref().filter(|b| !b.is_empty()) {
            return Some(branch.to_string());
        }
    }

    if let Some(checkout) = ws
        .worktree
        .as_ref()
        .and_then(|w| w.checkout_path.as_deref())
    {
        let target = normalize_path(checkout);
        if let Some(exact) = entries.iter().find(|e| {
            e.path
                .as_deref()
                .map(normalize_path)
                .is_some_and(|p| p == target)
        }) {
            if let Some(branch) = exact.branch.as_deref().filter(|b| !b.is_empty()) {
                return Some(branch.to_string());
            }
        }
    }

    if let Some(cwd) = cwd {
        let target = normalize_path(cwd);
        let mut best: Option<&WorktreeListEntry> = None;
        for e in entries {
            let Some(branch) = e.branch.as_deref().filter(|b| !b.is_empty()) else {
                continue;
            };
            let _ = branch;
            let Some(path) = e.path.as_deref() else {
                continue;
            };
            let p = normalize_path(path);
            let inside = target == p
                || target.starts_with(&format!("{p}/"))
                || target.starts_with(&format!("{p}\\"));
            if inside {
                let replace = match best {
                    None => true,
                    Some(b) => {
                        p.len() > normalize_path(b.path.as_deref().unwrap_or("")).len()
                    }
                };
                if replace {
                    best = Some(e);
                }
            }
        }
        if let Some(b) = best {
            if let Some(branch) = b.branch.clone().filter(|x| !x.is_empty()) {
                return Some(branch);
            }
        }
    }
    None
}

/// `workspaceCwd` — first usable cwd for a workspace: any pane's cwd,
/// preferring `foreground_cwd` over `cwd` per pane, in snapshot order.
pub fn workspace_cwd<'a>(
    snapshot: &'a SessionSnapshot,
    ws: &WorkspaceInfo,
) -> Option<&'a str> {
    let ws_id = ws.workspace_id.as_deref()?;
    snapshot
        .panes
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|p| p.workspace_id.as_deref() == Some(ws_id))
        .find_map(|p| {
            p.foreground_cwd
                .as_deref()
                .filter(|c| !c.is_empty())
                .or_else(|| p.cwd.as_deref().filter(|c| !c.is_empty()))
        })
}

/// The per-machine `worktree.list` cache + branch index — the Rust
/// counterpart of the module-level `repos`/`inflight`/`branchIndex`
/// state in `src/shell/part08/worktrees.ts`.
#[derive(Debug, Default)]
pub struct WorktreeIndex {
    repos: RepoCaches,
    inflight: HashSet<String>,
    /// rpc request id → pending request (correlation for
    /// `handle_result`).
    pending: HashMap<String, PendingRequest>,
    /// Last snapshots seen by [`Self::sync`] — the index rebuilds
    /// from these whenever caches change.
    last_snapshots: HashMap<String, SessionSnapshot>,
    branch_index: BranchIndex,
    next_id: u64,
}

impl WorktreeIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// The current `${machine}\n${workspace_id}` → branch map.
    pub fn index(&self) -> &BranchIndex {
        &self.branch_index
    }

    /// `syncWorktreeBranches` — scan current snapshots and request
    /// `worktree.list` for every workspace whose repo is not freshly
    /// cached. `issue(machine, params, id)` sends the RPC; cheap no-op
    /// when everything is cached or in flight.
    pub fn sync(
        &mut self,
        snapshots: &HashMap<String, SessionSnapshot>,
        issue: &mut dyn FnMut(&str, Value, &str),
    ) {
        self.last_snapshots = snapshots.clone();
        let now = Instant::now();
        for (machine, snapshot) in snapshots {
            let cache = self.repos.entry(machine.clone()).or_default();
            let mut seen_requests: HashSet<String> = HashSet::new();
            for ws in snapshot.workspaces.as_deref().unwrap_or(&[]) {
                let Some(ws_id) = ws.workspace_id.clone() else {
                    continue;
                };
                let request = if let Some(wt) = &ws.worktree {
                    match wt.repo_key.clone().filter(|k| !k.is_empty()) {
                        Some(repo_key) => {
                            let cached = cache.get(&repo_key);
                            if cached.is_some_and(|c| {
                                now.duration_since(c.fetched_at) < CACHE_TTL
                            }) {
                                continue;
                            }
                            Some((
                                repo_key,
                                serde_json::json!({ "workspace_id": ws_id }),
                            ))
                        }
                        // Worktree info without a repo key can't key a
                        // repo cache — fall through to the cwd path.
                        None => workspace_cwd(snapshot, ws)
                            .filter(|c| !c.is_empty())
                            .and_then(|cwd| cwd_request(cache, cwd)),
                    }
                } else {
                    workspace_cwd(snapshot, ws)
                        .filter(|c| !c.is_empty())
                        .and_then(|cwd| cwd_request(cache, cwd))
                };
                let Some((request_key, params)) = request else {
                    continue;
                };
                if !seen_requests.insert(request_key.clone()) {
                    continue;
                }
                let inflight_key = format!("{machine}\n{request_key}");
                if self.inflight.contains(&inflight_key) {
                    continue;
                }
                self.next_id += 1;
                let id = format!("wt-{}", self.next_id);
                self.inflight.insert(inflight_key);
                self.pending.insert(
                    id.clone(),
                    PendingRequest {
                        machine: machine.clone(),
                        request_key,
                    },
                );
                issue(machine, params, &id);
            }
        }
        self.rebuild_index();
    }

    /// Feed one `rpc_result` frame. Returns `true` when the branch
    /// index changed (caller rebuilds the shell model). Unknown ids
    /// and failed results are ignored — the TS `.catch` parity.
    pub fn handle_result(&mut self, id: &str, result: &Value) -> bool {
        let Some(pending) = self.pending.remove(id) else {
            return false;
        };
        self.inflight
            .remove(&format!("{}\n{}", pending.machine, pending.request_key));
        let Ok(parsed) = serde_json::from_value::<WorktreeListResult>(result.clone()) else {
            return false;
        };
        // Merge into any cache keyed by the same repo (a cwd-based
        // request and a workspace_id-based request resolve to the same
        // source.repo_key) — the TS `fetchRepo` merge rule.
        let repo_key = parsed
            .source
            .as_ref()
            .and_then(|s| s.repo_key.clone())
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| pending.request_key.clone());
        let entries = parsed.worktrees.unwrap_or_default();
        let cache = self.repos.entry(pending.machine.clone()).or_default();
        cache.retain(|key, _| key != &repo_key);
        cache.insert(
            repo_key.clone(),
            RepoCache {
                entries,
                fetched_at: Instant::now(),
            },
        );
        self.rebuild_index();
        true
    }

    /// `rebuildIndex` — re-resolve every workspace of every cached
    /// machine against the current caches.
    fn rebuild_index(&mut self) {
        let mut next = BranchIndex::new();
        for (machine, snapshot) in &self.last_snapshots {
            let Some(cache) = self.repos.get(machine) else {
                continue;
            };
            for ws in snapshot.workspaces.as_deref().unwrap_or(&[]) {
                let Some(ws_id) = ws.workspace_id.clone() else {
                    continue;
                };
                if let Some(branch) =
                    self.resolve_from_caches(ws, snapshot, cache.values().collect())
                {
                    next.insert(index_key(machine, &ws_id), branch);
                }
            }
        }
        if next != self.branch_index {
            self.branch_index = next;
        }
    }

    /// `resolveWorkspaceBranchFromCaches` — scope to the cache whose
    /// entries contain the workspace's own checkout or
    /// `open_workspace_id` first (a merged multi-repo list can produce
    /// false prefix matches), then fall back to all entries.
    fn resolve_from_caches(
        &self,
        ws: &WorkspaceInfo,
        snapshot: &SessionSnapshot,
        caches: Vec<&RepoCache>,
    ) -> Option<String> {
        let checkout = ws
            .worktree
            .as_ref()
            .and_then(|w| w.checkout_path.as_deref())
            .map(normalize_path);
        let ws_id = ws.workspace_id.as_deref()?;
        let scoped: Vec<&RepoCache> = caches
            .iter()
            .copied()
            .filter(|c| {
                c.entries.iter().any(|e| {
                    e.open_workspace_id.as_deref() == Some(ws_id)
                        || checkout
                            .as_ref()
                            .is_some_and(|co| {
                                e.path
                                    .as_deref()
                                    .map(normalize_path)
                                    .is_some_and(|p| p == *co)
                            })
                })
            })
            .collect();
        let chosen: Vec<&RepoCache> = if scoped.is_empty() {
            caches
        } else {
            scoped
        };
        let entries: Vec<WorktreeListEntry> = chosen
            .iter()
            .flat_map(|c| c.entries.iter().cloned())
            .collect();
        resolve_workspace_branch(ws, &entries, workspace_cwd(snapshot, ws))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol_codec::{PaneInfo, SessionSnapshot, WorkspaceInfo, WorkspaceWorktreeInfo};
    use serde_json::json;

    fn ws(id: &str, worktree: Option<WorkspaceWorktreeInfo>) -> WorkspaceInfo {
        WorkspaceInfo {
            workspace_id: Some(id.to_string()),
            worktree,
            ..Default::default()
        }
    }

    fn entry(path: &str, branch: &str, open_ws: Option<&str>) -> WorktreeListEntry {
        WorktreeListEntry {
            path: Some(path.to_string()),
            branch: Some(branch.to_string()),
            open_workspace_id: open_ws.map(str::to_string),
            ..Default::default()
        }
    }

    fn snapshot_with(ws_list: Vec<WorkspaceInfo>, panes: Vec<PaneInfo>) -> SessionSnapshot {
        SessionSnapshot {
            workspaces: Some(ws_list),
            panes: Some(panes),
            ..Default::default()
        }
    }

    #[test]
    fn open_workspace_id_wins() {
        let w = ws("w1", None);
        let entries = vec![
            entry("/repo/a", "main", Some("w1")),
            entry("/repo/b", "other", None),
        ];
        assert_eq!(
            resolve_workspace_branch(&w, &entries, None).as_deref(),
            Some("main")
        );
    }

    #[test]
    fn checkout_path_exact_match() {
        let w = ws(
            "w1",
            Some(WorkspaceWorktreeInfo {
                checkout_path: Some("/repo/wt".into()),
                ..Default::default()
            }),
        );
        let entries = vec![entry("/repo/wt/", "feature", None)];
        assert_eq!(
            resolve_workspace_branch(&w, &entries, None).as_deref(),
            Some("feature")
        );
    }

    #[test]
    fn cwd_longest_prefix_wins() {
        let w = ws("w1", None);
        let entries = vec![
            entry("/repo", "main", None),
            entry("/repo/wt", "feature", None),
        ];
        assert_eq!(
            resolve_workspace_branch(&w, &entries, Some("/repo/wt/sub/dir")).as_deref(),
            Some("feature")
        );
        // Outside every worktree → none.
        assert!(
            resolve_workspace_branch(&w, &entries, Some("/elsewhere")).is_none()
        );
    }

    #[test]
    fn workspace_cwd_prefers_foreground() {
        let pane = |cwd: &str, fg: Option<&str>, ws_id: &str| PaneInfo {
            workspace_id: Some(ws_id.to_string()),
            cwd: Some(cwd.to_string()),
            foreground_cwd: fg.map(str::to_string),
            ..Default::default()
        };
        let w = ws("w1", None);
        let snap = snapshot_with(
            vec![w.clone()],
            vec![
                pane("/a", Some("/fg"), "w1"),
                pane("/b", None, "w1"),
            ],
        );
        assert_eq!(workspace_cwd(&snap, &w), Some("/fg"));
    }

    #[test]
    fn sync_issues_requests_and_index_resolves() {
        let w = ws(
            "w1",
            Some(WorkspaceWorktreeInfo {
                repo_key: Some("repo1".into()),
                checkout_path: Some("/repo/wt".into()),
                ..Default::default()
            }),
        );
        let mut snapshots = HashMap::new();
        snapshots.insert("local".to_string(), snapshot_with(vec![w], vec![]));

        let mut idx = WorktreeIndex::new();
        let mut issued: Vec<(String, Value, String)> = Vec::new();
        idx.sync(&snapshots, &mut |m, p, id| {
            issued.push((m.to_string(), p, id.to_string()));
        });
        assert_eq!(issued.len(), 1);
        assert_eq!(issued[0].0, "local");
        assert_eq!(issued[0].1, json!({ "workspace_id": "w1" }));
        let id = issued[0].2.clone();

        // Result fills the cache and resolves the branch.
        let result = json!({
            "source": { "repo_key": "repo1" },
            "worktrees": [
                { "path": "/repo/wt", "branch": "feature-x", "open_workspace_id": "w1" }
            ]
        });
        assert!(idx.handle_result(&id, &result));
        assert_eq!(
            idx.index().get("local\nw1").map(String::as_str),
            Some("feature-x")
        );

        // Fresh cache → no new request on the next sync.
        let mut issued2: Vec<(String, Value, String)> = Vec::new();
        idx.sync(&snapshots, &mut |m, p, id| {
            issued2.push((m.to_string(), p, id.to_string()));
        });
        assert!(issued2.is_empty());
    }

    #[test]
    fn cwd_fallback_request_for_plain_workspace() {
        let pane = PaneInfo {
            workspace_id: Some("w1".to_string()),
            cwd: Some("/repo/sub".to_string()),
            ..Default::default()
        };
        let mut snapshots = HashMap::new();
        snapshots.insert(
            "local".to_string(),
            snapshot_with(vec![ws("w1", None)], vec![pane]),
        );
        let mut idx = WorktreeIndex::new();
        let mut issued: Vec<(String, Value, String)> = Vec::new();
        idx.sync(&snapshots, &mut |m, p, id| {
            issued.push((m.to_string(), p, id.to_string()));
        });
        assert_eq!(issued.len(), 1);
        assert_eq!(issued[0].1, json!({ "cwd": "/repo/sub" }));

        // A result whose entries prefix-cover the cwd resolves branch.
        let id = issued[0].2.clone();
        let result = json!({
            "source": { "repo_key": "r" },
            "worktrees": [
                { "path": "/repo", "branch": "main", "open_workspace_id": null }
            ]
        });
        assert!(idx.handle_result(&id, &result));
        assert_eq!(
            idx.index().get("local\nw1").map(String::as_str),
            Some("main")
        );
    }

    #[test]
    fn unknown_result_id_is_ignored() {
        let mut idx = WorktreeIndex::new();
        assert!(!idx.handle_result("nope", &json!({})));
    }
}
