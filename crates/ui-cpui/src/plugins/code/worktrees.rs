//! CPUI port of `src/shell/git/worktrees.ts` (issue #109 workspace → git
//! branch resolution; issue #954 consumes the index for attention
//! notice context lines, and the header/goto/command surfaces will
//! read it as they port).
//!
//! `worktree.list` results are cached per machine+repo with a 60s TTL;
//! `sync` scans the latest snapshots once per call (the AppShell
//! effect parity — cheap no-op when everything is cached or in
//! flight), issues `wt-`-prefixed `rpc_with_id` calls, and
//! `handle_results` merges replies into the repo caches before
//! rebuilding the `"{machine}\n{workspace_id}"` → branch index.
//!
//! Failures are silent by design (TS `.catch(() => {})`): non-git
//! cwds and unreachable machines simply leave the branch unresolved.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use protocol_codec::{SessionSnapshot, WorktreeListEntry};
use serde_json::json;

use crate::bridge_host::{BridgeHost, RpcResultFrame, WT_ID_PREFIX};

/// `CACHE_TTL_MS` in worktrees.ts.
const CACHE_TTL: Duration = Duration::from_secs(60);

/// One cached `worktree.list` result — `RepoCache` in worktrees.ts
/// (the TS `repoKey` field is redundant with the map key here).
struct RepoCache {
    entries: Vec<WorktreeListEntry>,
    fetched_at: Instant,
}

/// Slim per-workspace snapshot projection kept for index rebuilds —
/// the TS module retains whole snapshots; only these fields feed
/// `resolveWorkspaceBranch`/`workspaceCwd`.
struct WorkspaceBranchInput {
    workspace_id: String,
    checkout_path: Option<String>,
    cwd: Option<String>,
}

/// In-flight `worktree.list` call — request id → fetch context.
struct PendingFetch {
    machine: String,
    request_key: String,
}

/// The branch index + fetch machinery — module state in worktrees.ts
/// becomes an owned struct the shell drives once per frame.
#[derive(Default)]
pub struct WorktreeIndex {
    /// machine → repo_key → cache (`repos` in worktrees.ts).
    repos: HashMap<String, HashMap<String, RepoCache>>,
    /// `"{machine}\n{requestKey}"` in-flight dedupe (`inflight`).
    inflight: HashSet<String>,
    /// `wt-` request id → fetch context.
    pending: HashMap<String, PendingFetch>,
    /// machine → workspace branch inputs from the latest sync.
    inputs: HashMap<String, Vec<WorkspaceBranchInput>>,
    /// `bridge.snapshot_seq()` at the last `sync` — the TS caller is a
    /// `useEffect` on `bridge.snapshots`, so sync must be a no-op
    /// between snapshot deliveries. Without this gate a *failing*
    /// `worktree.list` (non-git cwd, unreachable machine) is retried
    /// every frame forever — observed as a ~100/s RPC flood on
    /// device-lab-win (issue #1047 forensics).
    last_sync_seq: Option<u64>,
    /// `"{machine}\n{workspace_id}"` → branch (`branchIndex`).
    branch_index: HashMap<String, String>,
    next_id: u64,
}

impl WorktreeIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// `syncWorktreeBranches` — store the snapshot projection, fetch
    /// `worktree.list` for every workspace whose repo is not freshly
    /// cached, then rebuild the index. The TS effect only re-runs when
    /// `bridge.snapshots` changes; gate on `snapshot_seq` for the same
    /// semantics (see `last_sync_seq`).
    pub fn sync(&mut self, bridge: &BridgeHost, snapshots: &HashMap<String, SessionSnapshot>) {
        let seq = bridge.snapshot_seq();
        if self.last_sync_seq == Some(seq) {
            return;
        }
        self.last_sync_seq = Some(seq);
        let now = Instant::now();
        for (machine, snapshot) in snapshots {
            let workspaces = snapshot.workspaces.as_deref().unwrap_or(&[]);
            let mut inputs = Vec::with_capacity(workspaces.len());
            for ws in workspaces {
                let Some(ws_id) = ws.workspace_id.clone() else {
                    continue;
                };
                inputs.push(WorkspaceBranchInput {
                    workspace_id: ws_id.clone(),
                    checkout_path: ws
                        .worktree
                        .as_ref()
                        .and_then(|w| w.checkout_path.clone()),
                    cwd: workspace_cwd(&ws_id, snapshot.panes.as_deref().unwrap_or(&[])),
                });
            }
            self.inputs.insert(machine.clone(), inputs);
        }

        for (machine, snapshot) in snapshots {
            // A held snapshot outlives its session: routing a
            // `worktree.list` for a disconnected machine would make the
            // hub's demand-connect resurrect it — Disconnect must stick
            // (issue #1404). The next live snapshot bumps `snapshot_seq`
            // and this sync retries.
            if !bridge.has_session(machine) {
                continue;
            }
            let workspaces = snapshot.workspaces.as_deref().unwrap_or(&[]);
            // Collect this machine's fetches first — `self.fetch` needs
            // `&mut self`, so the `repos` borrow cannot stay live.
            let mut to_fetch: Vec<(String, serde_json::Value)> = Vec::new();
            {
                let cache = self.repos.entry(machine.clone()).or_default();
                let mut seen_requests: HashSet<String> = HashSet::new();
                for ws in workspaces {
                    let Some(ws_id) = ws.workspace_id.as_deref() else {
                        continue;
                    };
                    let (request_key, params) = if ws.worktree.is_some() {
                        let Some(repo_key) = ws
                            .worktree
                            .as_ref()
                            .and_then(|w| w.repo_key.clone())
                        else {
                            continue;
                        };
                        if cache.get(&repo_key).is_some_and(|c| {
                            now.duration_since(c.fetched_at) < CACHE_TTL
                        }) {
                            continue;
                        }
                        (repo_key, json!({ "workspace_id": ws_id }))
                    } else {
                        let cwd =
                            workspace_cwd(ws_id, snapshot.panes.as_deref().unwrap_or(&[]));
                        let Some(cwd) = cwd else { continue };
                        let request_key = format!("cwd:{cwd}");
                        // A cwd request may resolve into an
                        // already-cached repo; skip when a cached entry
                        // path-prefix matches.
                        let covered = cache.values().any(|c| {
                            c.entries.iter().any(|e| {
                                let Some(p) = e.path.as_deref() else {
                                    return false;
                                };
                                path_covers(p, &cwd)
                            })
                        });
                        if covered {
                            continue;
                        }
                        (request_key, json!({ "cwd": cwd }))
                    };
                    if !seen_requests.insert(request_key.clone()) {
                        continue;
                    }
                    to_fetch.push((request_key, params));
                }
            }
            for (request_key, params) in to_fetch {
                self.fetch(bridge, machine, &request_key, params);
            }
        }
        self.rebuild_index();
    }

    /// `fetchRepo` — dedupe on `"{machine}\n{requestKey}"`, issue the
    /// `worktree.list` rpc under a `wt-` id and remember the context.
    fn fetch(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        request_key: &str,
        params: serde_json::Value,
    ) {
        let inflight_key = format!("{machine}\n{request_key}");
        if self.inflight.contains(&inflight_key) {
            return;
        }
        self.next_id += 1;
        let id = format!("{WT_ID_PREFIX}{}", self.next_id);
        if bridge
            .rpc_with_id(machine, "worktree.list", params, &id)
            .is_err()
        {
            return;
        }
        self.inflight.insert(inflight_key);
        self.pending.insert(
            id,
            PendingFetch {
                machine: machine.to_string(),
                request_key: request_key.to_string(),
            },
        );
    }

    /// `fetchRepo`'s `.then` — merge a successful result into the
    /// machine's repo cache (replacing any entry with the same
    /// `repo_key`, like the TS cache sweep) and rebuild the index.
    /// Failures only clear the in-flight marks (`.catch(() => {})`).
    pub fn handle_results(&mut self, frames: &[RpcResultFrame]) {
        let mut changed = false;
        for frame in frames {
            let Some(pending) = self.pending.remove(&frame.id) else {
                continue;
            };
            self.inflight
                .remove(&format!("{}\n{}", pending.machine, pending.request_key));
            if !frame.ok {
                continue;
            }
            let Some(result) = frame.result.as_ref() else {
                continue;
            };
            let Ok(parsed) = serde_json::from_value::<
                protocol_codec::WorktreeListResult,
            >(result.clone())
            else {
                continue;
            };
            let Some(source) = parsed.source else {
                continue;
            };
            let Some(repo_key) = source.repo_key else {
                continue;
            };
            let cache = self.repos.entry(pending.machine.clone()).or_default();
            cache.retain(|key, _| key != &repo_key);
            cache.insert(
                repo_key.clone(),
                RepoCache {
                    entries: parsed.worktrees.unwrap_or_default(),
                    fetched_at: Instant::now(),
                },
            );
            changed = true;
        }
        if changed {
            self.rebuild_index();
        }
    }

    /// `rebuildIndex` — resolve every cached workspace's branch and
    /// swap the index when it changed.
    fn rebuild_index(&mut self) {
        let mut next = HashMap::new();
        for (machine, inputs) in &self.inputs {
            let Some(cache) = self.repos.get(machine) else {
                continue;
            };
            for input in inputs {
                if let Some(branch) = resolve_from_caches(input, cache) {
                    next.insert(index_key(machine, &input.workspace_id), branch);
                }
            }
        }
        if next != self.branch_index {
            self.branch_index = next;
        }
    }

    /// `workspaceBranch(machine, workspaceId)` — the non-hook read the
    /// attention notices use; `None` while unresolved.
    pub fn branch(&self, machine: &str, workspace_id: &str) -> Option<&str> {
        self.branch_index
            .get(&index_key(machine, workspace_id))
            .map(String::as_str)
    }

    /// The whole index for surfaces that render branch maps (goto,
    /// command menu) — key `"{machine}\n{workspace_id}"`.
    pub fn index(&self) -> &HashMap<String, String> {
        &self.branch_index
    }
}

/// `"{machine}\n{workspace_id}"` index key (`indexKey`).
fn index_key(machine: &str, workspace_id: &str) -> String {
    format!("{machine}\n{workspace_id}")
}

/// `normalizePath` — trim trailing `/` and `\`.
fn normalize_path(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
}

/// `path === target || target.startsWith(path + sep)` — the cwd
/// coverage/prefix checks share this (TS inlines it twice).
fn path_covers(entry_path: &str, target: &str) -> bool {
    let p = normalize_path(entry_path);
    let t = normalize_path(target);
    t == p || t.starts_with(&format!("{p}/")) || t.starts_with(&format!("{p}\\"))
}

/// `workspaceCwd` — first usable cwd for a workspace: any pane's cwd,
/// preferring `foreground_cwd` (TS: `p.foreground_cwd ?? p.cwd` on the
/// first matching pane in snapshot order).
fn workspace_cwd(
    workspace_id: &str,
    panes: &[protocol_codec::PaneInfo],
) -> Option<String> {
    for p in panes {
        if p.workspace_id.as_deref() != Some(workspace_id) {
            continue;
        }
        if let Some(cwd) = p.foreground_cwd.as_deref().or(p.cwd.as_deref()) {
            return Some(cwd.to_string());
        }
    }
    None
}

/// `resolveWorkspaceBranchFromCaches` — scope to the cache whose
/// entries contain the workspace's own checkout or open_workspace_id
/// first, then fall back to all entries.
fn resolve_from_caches(
    input: &WorkspaceBranchInput,
    cache: &HashMap<String, RepoCache>,
) -> Option<String> {
    let checkout = input
        .checkout_path
        .as_deref()
        .map(normalize_path);
    let scoped: Vec<&RepoCache> = cache
        .values()
        .filter(|c| {
            c.entries.iter().any(|e| {
                e.open_workspace_id.as_deref() == Some(input.workspace_id.as_str())
                    || (checkout.is_some()
                        && e.path
                            .as_deref()
                            .map(normalize_path)
                            == checkout)
            })
        })
        .collect();
    let entries: Vec<&WorktreeListEntry> = if !scoped.is_empty() {
        scoped.iter().flat_map(|c| c.entries.iter()).collect()
    } else {
        cache.values().flat_map(|c| c.entries.iter()).collect()
    };
    resolve_workspace_branch(input, &entries)
}

/// `resolveWorkspaceBranch` — order: herdr `open_workspace_id` link,
/// exact checkout-path match, longest-prefix cwd match.
fn resolve_workspace_branch(
    input: &WorkspaceBranchInput,
    entries: &[&WorktreeListEntry],
) -> Option<String> {
    if let Some(open) = entries.iter().find(|e| {
        e.open_workspace_id.as_deref() == Some(input.workspace_id.as_str())
    }) {
        if let Some(branch) = open.branch.as_deref() {
            return Some(branch.to_string());
        }
    }
    if let Some(checkout) = input.checkout_path.as_deref() {
        let target = normalize_path(checkout);
        if let Some(exact) = entries.iter().find(|e| {
            e.path.as_deref().map(normalize_path) == Some(target)
        }) {
            if let Some(branch) = exact.branch.as_deref() {
                return Some(branch.to_string());
            }
        }
    }
    if let Some(cwd) = input.cwd.as_deref() {
        let mut best: Option<&&WorktreeListEntry> = None;
        for e in entries {
            let Some(branch) = e.branch.as_deref() else {
                continue;
            };
            let _ = branch;
            let Some(p) = e.path.as_deref() else {
                continue;
            };
            if path_covers(p, cwd)
                && best.is_none_or(|b| {
                    normalize_path(b.path.as_deref().unwrap_or("")).len()
                        < normalize_path(p).len()
                })
            {
                best = Some(e);
            }
        }
        return best.and_then(|e| e.branch.clone());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, branch: &str) -> WorktreeListEntry {
        WorktreeListEntry {
            path: Some(path.into()),
            branch: Some(branch.into()),
            ..Default::default()
        }
    }

    fn input(ws: &str, checkout: Option<&str>, cwd: Option<&str>) -> WorkspaceBranchInput {
        WorkspaceBranchInput {
            workspace_id: ws.into(),
            checkout_path: checkout.map(str::to_string),
            cwd: cwd.map(str::to_string),
        }
    }

    #[test]
    fn open_workspace_link_wins() {
        let mut e = entry("/repo/wt-a", "feat/a");
        e.open_workspace_id = Some("w1".into());
        let entries = vec![&e];
        let i = input("w1", None, Some("/other/cwd"));
        assert_eq!(resolve_workspace_branch(&i, &entries).as_deref(), Some("feat/a"));
    }

    #[test]
    fn checkout_exact_beats_cwd_prefix() {
        let a = entry("/repo/wt-long", "long");
        let b = entry("/repo/wt", "short");
        let entries = vec![&a, &b];
        let i = input("w1", Some("/repo/wt-long/"), Some("/repo/wt-long/sub"));
        assert_eq!(resolve_workspace_branch(&i, &entries).as_deref(), Some("long"));
    }

    #[test]
    fn cwd_picks_longest_prefix() {
        let a = entry("/repo/wt", "short");
        let b = entry("/repo/wt-long", "long");
        let entries = vec![&a, &b];
        let i = input("w1", None, Some("/repo/wt-long/deep/x"));
        assert_eq!(resolve_workspace_branch(&i, &entries).as_deref(), Some("long"));
    }

    #[test]
    fn bare_repo_without_branch_resolves_none() {
        let mut e = entry("/repo", "");
        e.branch = None;
        let entries = vec![&e];
        let i = input("w1", None, Some("/repo/sub"));
        assert_eq!(resolve_workspace_branch(&i, &entries), None);
    }

    #[test]
    fn path_covers_normalizes_trailing_sep() {
        assert!(path_covers("/repo/wt/", "/repo/wt/sub"));
        assert!(path_covers("/repo/wt", "/repo/wt"));
        assert!(!path_covers("/repo/wt", "/repo/wt2"));
        assert!(path_covers("C:\\repo\\wt\\", "C:\\repo\\wt\\sub"));
    }
}
