//! Transient notice store + attention diffing (issue #752) — the Rust
//! port of `src/shell/notifications/notices.ts` and `src/shell/notifications/attention.ts`.
//!
//! herdr's TUI raises toasts for agent state changes; the JSON API has
//! no notification list, so hoxay derives them from snapshot diffs —
//! an agent entering `blocked` or `done` with a new `state_change_seq`
//! is an attention event. Dedupe is keyed on (machine, pane,
//! status, seq) so reconnects and unrelated snapshot pushes never
//! re-fire; the first snapshot per machine is a baseline.
//!
//! The store keeps the TS contract: `MAX_NOTICES` cap (oldest dropped
//! first), 10 s auto-dismiss counted from push, `dismiss` by id.
//! Presentation — stacking, position (Settings → Notifications), the
//! "Open" action that jumps to the agent's workspace/pane — lives in
//! `app_view.rs`; this module is pure data + diffing, gpui-free so it
//! unit-tests without a window.
//!
//! Differences from the TS port, documented honestly:
//!
//! - The TS toast manager pauses the visible-time budget while the
//!   window is hidden/unfocused or the toast is hovered
//!   (`ToastVisibleAutoDismiss`). The GPUI port runs a plain wall-clock
//!   budget drained on the bridge-poll cadence — no hover/focus pause
//!   yet (a remainder, not silently faked).
//! - Notice actions carry the focus target (machine/workspace/pane)
//!   instead of a closure; `AppView` resolves it through the same
//!   `focus_agent_row` path the Agents shelf rows take.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::{agent_display_name, agent_work_target, workspace_title};
use protocol_codec::{AgentInfo, PaneInfo, SessionSnapshot, WorkspaceInfo};

/// `MAX_NOTICES` in notices.ts — oldest drops first.
pub const MAX_NOTICES: usize = 5;
/// `VISIBLE_MS` — auto-dismiss budget counted from push.
pub const VISIBLE_MS: u64 = 10_000;

/* ------------------------------ notice types --------------------------- */

/// `NoticeKind` — selects the toast accent/icon in the TS primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// Agent blocked/done transitions — interrupt priority in TS.
    Attention,
    Info,
    Error,
}

/// Where an attention notice's action lands — the
/// `AttentionSink::focusAgent(machine, workspaceId, paneId)` triple.
/// `workspace_id`/`pane_id` stay optional exactly like the TS records
/// (an agent without a pane cannot be focused; the view then renders
/// no action button rather than a dead one).
#[derive(Debug, Clone, PartialEq)]
pub struct NoticeAction {
    pub label: String,
    pub machine: String,
    pub workspace_id: Option<String>,
    pub pane_id: Option<String>,
}

/// A pushed notice before the store assigns id/timestamp — the
/// `Omit<Notice, "id" | "createdAt">` parameter of `pushNotice`.
#[derive(Debug, Clone, PartialEq)]
pub struct NoticeDraft {
    pub kind: NoticeKind,
    /// Agent status behind an attention notice ("blocked"/"done").
    pub status: Option<String>,
    /// Provider kind for the attention glyph, when known.
    pub agent: Option<String>,
    /// Concise state description, e.g. "Agent needs input".
    pub title: String,
    /// Secondary line: agent identity and/or work title.
    pub body: Option<String>,
    /// Muted location metadata ("workspace · machine · branch").
    pub context: Option<String>,
    pub action: Option<NoticeAction>,
}

/// A stored notice — `Notice` in notices.ts.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub id: u64,
    pub kind: NoticeKind,
    pub status: Option<String>,
    pub agent: Option<String>,
    pub title: String,
    pub body: Option<String>,
    pub context: Option<String>,
    pub action: Option<NoticeAction>,
    /// Push time — the auto-dismiss budget counts from here.
    pub created_at: Instant,
}

/* ------------------------------- store --------------------------------- */

/// The semantic notice list — `notices`/`seq` in notices.ts. The
/// presentation layer (toasts) is separate; this is what tests and
/// non-UI callers read.
#[derive(Debug, Default)]
pub struct NoticeStore {
    notices: Vec<Notice>,
    seq: u64,
}

impl NoticeStore {
    /// `pushNotice` — assign id + timestamp, cap at [`MAX_NOTICES`]
    /// (oldest dropped first, like `slice(-MAX_NOTICES)`).
    pub fn push(&mut self, draft: NoticeDraft) -> u64 {
        self.push_at(draft, Instant::now())
    }

    /// `pushNotice` with an explicit timestamp — tests drive expiry
    /// deterministically.
    pub fn push_at(&mut self, draft: NoticeDraft, created_at: Instant) -> u64 {
        self.seq += 1;
        let id = self.seq;
        self.notices.push(Notice {
            id,
            kind: draft.kind,
            status: draft.status,
            agent: draft.agent,
            title: draft.title,
            body: draft.body,
            context: draft.context,
            action: draft.action,
            created_at,
        });
        let overflow = self.notices.len().saturating_sub(MAX_NOTICES);
        if overflow > 0 {
            self.notices.drain(..overflow);
        }
        id
    }

    /// `dismissNotice` — remove by id; `false` when unknown.
    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.notices.len();
        self.notices.retain(|n| n.id != id);
        self.notices.len() != before
    }

    /// Auto-dismiss sweep — removes notices whose visible budget
    /// elapsed. Returns how many were removed (the caller repaints).
    pub fn expire(&mut self, now: Instant) -> usize {
        self.expire_exempt(now, None)
    }

    /// `expire` with one exempt id — the `ToastVisibleAutoDismiss`
    /// hover pause: a hovered toast's visible-time budget stops
    /// draining, so the sweep skips it regardless of age.
    pub fn expire_exempt(&mut self, now: Instant, exempt: Option<u64>) -> usize {
        let before = self.notices.len();
        self.notices.retain(|n| {
            Some(n.id) == exempt
                || now.saturating_duration_since(n.created_at) < Duration::from_millis(VISIBLE_MS)
        });
        before - self.notices.len()
    }

    /// `getNotices` — oldest first, like the TS array order.
    pub fn notices(&self) -> &[Notice] {
        &self.notices
    }

    pub fn is_empty(&self) -> bool {
        self.notices.is_empty()
    }
}

/* --------------------------- attention diffing ------------------------- */

/// Dedupe signature — `${agent_status}:${state_change_seq ?? revision}`
/// in attention.ts (`undefined` fields stringify as "undefined").
fn agent_signature(agent: &AgentInfo) -> String {
    let status = agent.agent_status.as_deref().unwrap_or("undefined");
    let seq = agent
        .state_change_seq
        .as_ref()
        .or(agent.revision.as_ref())
        .map(|n| n.to_string())
        .unwrap_or_else(|| "undefined".to_string());
    format!("{status}:{seq}")
}

/// `joinParts` — non-empty, trimmed, de-duplicated parts joined " · ".
fn join_parts(parts: &[Option<String>]) -> Option<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for part in parts {
        let Some(value) = part.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if seen.insert(value.to_string()) {
            out.push(value.to_string());
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out.join(" · "))
    }
}

/// Per-machine diff state — `seen`/`baselined` maps in attention.ts,
/// plus the previous snapshot's agents so `transitioned` compares
/// like-for-like without retaining whole snapshots.
#[derive(Debug, Default)]
struct MachineAttention {
    baselined: bool,
    /// pane key → last observed agent record.
    prev_agents: HashMap<String, AgentInfo>,
    /// pane key → last notified signature.
    seen: HashMap<String, String>,
}

/// The snapshot-diff detector — `observeSnapshotAttention` plus the
/// module-level `seen`/`baselined`/`previous` state from App.tsx.
/// `observe` is called once per machine per model rebuild with that
/// machine's latest snapshot; it returns the notices the transition
/// produced (the caller pushes them into a [`NoticeStore`]).
#[derive(Debug, Default)]
pub struct AttentionTracker {
    machines: HashMap<String, MachineAttention>,
}

impl AttentionTracker {
    /// Compare `next` against the machine's previous snapshot and
    /// return attention notices for `blocked`/`done` transitions.
    /// The first snapshot per machine only records the baseline.
    ///
    /// `branch_index` is the worktree branch map (`"{machine}\n{ws}"`
    /// → branch, `WorktreeIndex::index`); `machine_label` is the
    /// registry label when the machine is known — both optional data
    /// the TS notice meta line uses, never fabricated.
    pub fn observe(
        &mut self,
        machine: &str,
        next: &SessionSnapshot,
        branch_index: &HashMap<String, String>,
        machine_label: Option<&str>,
    ) -> Vec<NoticeDraft> {
        let entry = self.machines.entry(machine.to_string()).or_default();
        let is_baseline = !entry.baselined;
        entry.baselined = true;

        let ws_by_id: HashMap<&str, &WorkspaceInfo> = next
            .workspaces
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter_map(|w| w.workspace_id.as_deref().map(|id| (id, w)))
            .collect();
        let pane_by_id: HashMap<&str, &PaneInfo> = next
            .panes
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter_map(|p| p.pane_id.as_deref().map(|id| (id, p)))
            .collect();

        let mut drafts = Vec::new();
        for agent in next.agents.as_deref().unwrap_or(&[]) {
            // TS keys the maps on the raw `pane_id` (undefined collapses
            // to one key); "" is the same collapse here.
            let key = agent.pane_id.clone().unwrap_or_default();
            let sig = agent_signature(agent);
            let before = entry.prev_agents.get(&key);
            let transitioned = before
                .map(|b| b.agent_status != agent.agent_status)
                .unwrap_or(false);
            let is_attention = matches!(
                agent.agent_status.as_deref(),
                Some("blocked") | Some("done")
            );
            let already_notified = entry.seen.get(&key).map(|s| s == &sig).unwrap_or(false);
            if !is_baseline && transitioned && is_attention && !already_notified {
                let ws = agent
                    .workspace_id
                    .as_deref()
                    .and_then(|id| ws_by_id.get(id).copied());
                let ws_id = ws.and_then(|w| w.workspace_id.as_deref());
                let branch = ws_id.and_then(|id| branch_index.get(&format!("{machine}\n{id}")));
                // `where`: workspace title, else the raw workspace id —
                // exactly the TS fallback.
                let where_part = ws
                    .map(|w| workspace_title(w, branch.map(String::as_str)))
                    .or_else(|| agent.workspace_id.clone());
                let agent_name = agent_display_name(agent);
                let work = agent_work_target(
                    agent,
                    agent
                        .pane_id
                        .as_deref()
                        .and_then(|pid| pane_by_id.get(pid).copied()),
                );
                let blocked = agent.agent_status.as_deref() == Some("blocked");
                let action = agent
                    .pane_id
                    .clone()
                    .filter(|p| !p.is_empty())
                    .map(|pane_id| NoticeAction {
                        label: "Open".to_string(),
                        machine: machine.to_string(),
                        workspace_id: agent.workspace_id.clone(),
                        pane_id: Some(pane_id),
                    });
                drafts.push(NoticeDraft {
                    kind: NoticeKind::Attention,
                    status: agent.agent_status.clone(),
                    agent: agent.agent.clone(),
                    title: if blocked {
                        "Agent needs input".to_string()
                    } else {
                        "Agent finished".to_string()
                    },
                    body: join_parts(&[Some(agent_name), work]),
                    context: join_parts(&[
                        where_part,
                        machine_label.map(str::to_string),
                        branch.cloned(),
                    ]),
                    action,
                });
            }
            entry.seen.insert(key.clone(), sig);
        }

        // Advance the previous-agent map to this snapshot.
        entry.prev_agents = next
            .agents
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|a| (a.pane_id.clone().unwrap_or_default(), a.clone()))
            .collect();
        drafts
    }
}

/* --------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agent(over: serde_json::Value) -> AgentInfo {
        let mut v = json!({
            "agent_status": "working",
            "pane_id": "p1",
            "revision": 1,
            "state_change_seq": 1,
            "tab_id": "t1",
            "terminal_id": "term1",
            "workspace_id": "w1",
        });
        if let (Some(dst), Some(src)) = (v.as_object_mut(), over.as_object()) {
            for (k, val) in src {
                dst.insert(k.clone(), val.clone());
            }
        }
        serde_json::from_value(v).unwrap()
    }

    fn snapshot(agents: Vec<AgentInfo>) -> SessionSnapshot {
        serde_json::from_value(json!({
            "agents": serde_json::to_value(&agents).unwrap(),
            "layouts": [],
            "panes": [],
            "protocol": 1,
            "tabs": [],
            "version": "test",
            "workspaces": [{
                "workspace_id": "w1", "label": "ws", "number": 1,
                "agent_status": "unknown", "focused": false,
                "pane_count": 1, "tab_count": 1, "active_tab_id": "t1",
            }],
        }))
        .unwrap()
    }

    #[test]
    fn store_caps_at_max_and_drops_oldest() {
        let mut store = NoticeStore::default();
        for i in 0..(MAX_NOTICES + 2) {
            store.push(NoticeDraft {
                kind: NoticeKind::Info,
                status: None,
                agent: None,
                title: format!("n{i}"),
                body: None,
                context: None,
                action: None,
            });
        }
        let notices = store.notices();
        assert_eq!(notices.len(), MAX_NOTICES);
        assert_eq!(notices[0].title, "n2");
        assert_eq!(
            notices.last().unwrap().title,
            format!("n{}", MAX_NOTICES + 1)
        );
    }

    #[test]
    fn store_dismiss_and_expire() {
        let mut store = NoticeStore::default();
        let t0 = Instant::now();
        let old = store.push_at(
            NoticeDraft {
                kind: NoticeKind::Info,
                status: None,
                agent: None,
                title: "old".into(),
                body: None,
                context: None,
                action: None,
            },
            t0,
        );
        let _fresh = store.push_at(
            NoticeDraft {
                kind: NoticeKind::Info,
                status: None,
                agent: None,
                title: "fresh".into(),
                body: None,
                context: None,
                action: None,
            },
            t0 + Duration::from_secs(9),
        );
        assert!(store.dismiss(old));
        assert!(!store.dismiss(old));
        // 10 s after `old`'s push but only 1 s after `fresh`'s.
        let removed = store.expire(t0 + Duration::from_secs(10));
        assert_eq!(removed, 0, "old was already dismissed; fresh is 1 s old");
        let removed = store.expire(t0 + Duration::from_secs(20));
        assert_eq!(removed, 1);
        assert!(store.is_empty());
    }

    #[test]
    fn attention_baseline_never_notifies() {
        let mut tracker = AttentionTracker::default();
        // First sight of the machine with an already-blocked agent —
        // baseline only, exactly like the TS first snapshot.
        let snap = snapshot(vec![agent(json!({"agent_status": "blocked"}))]);
        assert!(tracker
            .observe("m", &snap, &HashMap::new(), None)
            .is_empty());
        // Same snapshot again — still nothing.
        assert!(tracker
            .observe("m", &snap, &HashMap::new(), None)
            .is_empty());
    }

    #[test]
    fn attention_blocked_transition_notifies_once() {
        let mut tracker = AttentionTracker::default();
        let mut store = NoticeStore::default();
        let working = snapshot(vec![agent(json!({}))]);
        tracker.observe("m", &working, &HashMap::new(), Some("Local"));

        let blocked = snapshot(vec![agent(json!({
            "agent_status": "blocked",
            "state_change_seq": 2,
        }))]);
        let drafts = tracker.observe("m", &blocked, &HashMap::new(), Some("Local"));
        assert_eq!(drafts.len(), 1);
        let d = &drafts[0];
        assert_eq!(d.kind, NoticeKind::Attention);
        assert_eq!(d.status.as_deref(), Some("blocked"));
        assert_eq!(d.title, "Agent needs input");
        assert_eq!(d.action.as_ref().unwrap().pane_id.as_deref(), Some("p1"));
        for draft in drafts {
            store.push(draft);
        }

        // Identical re-push (reconnect/redundant snapshot) — dedupe on
        // (pane, status, seq) means no second notice.
        let again = tracker.observe("m", &blocked, &HashMap::new(), Some("Local"));
        assert!(again.is_empty());
        assert_eq!(store.notices().len(), 1);
    }

    #[test]
    fn attention_ignores_non_attention_and_same_status() {
        let mut tracker = AttentionTracker::default();
        tracker.observe(
            "m",
            &snapshot(vec![agent(json!({}))]),
            &HashMap::new(),
            None,
        );
        // working → idle: a transition, but not an attention status.
        let idle = snapshot(vec![agent(json!({
            "agent_status": "idle",
            "state_change_seq": 2,
        }))]);
        assert!(tracker
            .observe("m", &idle, &HashMap::new(), None)
            .is_empty());
        // Same status, new seq — no transition.
        let still_idle = snapshot(vec![agent(json!({
            "agent_status": "idle",
            "state_change_seq": 3,
        }))]);
        assert!(tracker
            .observe("m", &still_idle, &HashMap::new(), None)
            .is_empty());
    }

    #[test]
    fn attention_done_transition_and_refire_after_recovery() {
        let mut tracker = AttentionTracker::default();
        tracker.observe(
            "m",
            &snapshot(vec![agent(json!({}))]),
            &HashMap::new(),
            None,
        );
        let done = snapshot(vec![agent(json!({
            "agent_status": "done",
            "state_change_seq": 2,
        }))]);
        let drafts = tracker.observe("m", &done, &HashMap::new(), None);
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].title, "Agent finished");

        // done → working → done with a new seq: the second done is a
        // fresh transition and notifies again.
        let working = snapshot(vec![agent(json!({
            "agent_status": "working",
            "state_change_seq": 3,
        }))]);
        tracker.observe("m", &working, &HashMap::new(), None);
        let done2 = snapshot(vec![agent(json!({
            "agent_status": "done",
            "state_change_seq": 4,
        }))]);
        let drafts = tracker.observe("m", &done2, &HashMap::new(), None);
        assert_eq!(drafts.len(), 1);
    }

    #[test]
    fn attention_context_uses_workspace_and_branch() {
        let mut tracker = AttentionTracker::default();
        let mut branches = HashMap::new();
        branches.insert("m\nw1".to_string(), "feat/x".to_string());
        tracker.observe(
            "m",
            &snapshot(vec![agent(json!({}))]),
            &branches,
            Some("Local"),
        );
        let blocked = snapshot(vec![agent(json!({
            "agent_status": "blocked",
            "state_change_seq": 2,
            "name": "build-bot",
        }))]);
        let drafts = tracker.observe("m", &blocked, &branches, Some("Local"));
        assert_eq!(drafts.len(), 1);
        let d = &drafts[0];
        // context: workspace title · machine label · branch — deduped,
        // real values only.
        let ctx = d.context.clone().expect("context");
        assert!(ctx.contains("ws"), "workspace title in context: {ctx}");
        assert!(ctx.contains("Local"));
        assert!(ctx.contains("feat/x"));
        assert!(d.body.as_deref().unwrap_or("").contains("build-bot"));
    }
}
