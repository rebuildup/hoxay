//! Local focus-intent overlay (issue #1637).
//!
//! Focus/selection feedback (`workspace.focus`, `tab.focus`,
//! `pane.focus`, `select_workspace`) is locally determinable: the user
//! clicked a known entity, so the shell can paint the intended focus
//! on the next frame instead of waiting for the herdr RPC + snapshot
//! round-trip. This module is the pure merge half of that contract —
//! `ui-cpui`'s `BridgeHost` records [`FocusIntent`]s, applies
//! [`apply_focus_intent`] over the latest remote [`SessionSnapshot`],
//! and reconciles through [`focus_matches`] (ack), [`FocusIntent::expired`]
//! (TTL) and correlated `rpc_result` failures.
//!
//! Merge rules (the authority contract, mirrored in
//! `docs/design/cpui/app-shell-layout.md` §7):
//!
//! - **Local intent wins while pending.** Every incoming snapshot is
//!   overlaid while an intent is unacknowledged, so a late or stale
//!   snapshot can never clobber newer local intent (reorder safety).
//! - **Remote truth is preserved.** The host stashes the pre-overlay
//!   snapshot and restores it verbatim on expiry/failure/session
//!   reset — the overlay never mutates authoritative state.
//! - **Ack = rpc ok + remote reports the intent's ids.** Snapshot
//!   fetches race (the bridge dedups pushes on wire JSON, not state
//!   age), so [`focus_matches`] id-equality alone can be satisfied by a
//!   causally-old report. The host therefore gates the ack on the
//!   correlated `rpc_result` ok (`FocusEntry::rpc_ok`) and evaluates
//!   [`focus_matches`] against the freshest *remote* report — the
//!   stash while overlaid, else the live snapshot. [`focus_matches`]
//!   itself compares only the fields the intent set; a partial intent
//!   acks on its own fields.
//! - **Latest intent wins.** Rapid repeats replace the pending intent;
//!   earlier RPCs still reach herdr in order (the hub serializes
//!   sends) — only the display follows the newest click.
//! - **Unresolvable intent = no patch.** Ids absent from the snapshot
//!   (closed pane, stale tab) leave remote truth untouched; the ack
//!   predicate can never match, so the TTL restores.

use protocol_codec::{PaneInfo, PaneLayoutSnapshot, SessionSnapshot, TabInfo, WorkspaceInfo};
use std::time::{Duration, Instant};

/// How long an unacknowledged focus intent may keep displaying before
/// the stashed remote snapshot is restored. Bounds fake-success when
/// the RPC or its confirming snapshot is lost; comfortably above a
/// slow SSH RTT plus snapshot refetch.
pub const FOCUS_INTENT_TTL: Duration = Duration::from_secs(10);

/// One pending local focus intent. Only the fields the user/action
/// named are `Some`; the rest resolve through the snapshot's own
/// container pointers (`active_tab_id`, `focused_pane_id`, pane/tab
/// back-references) at apply time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusIntent {
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub pane_id: Option<String>,
    /// Monotonic per-host generation — correlates `focus-intent-{gen}`
    /// rpc ids back to the issuing intent for failure expiry.
    pub generation: u64,
    /// Display deadline — [`FOCUS_INTENT_TTL`] after issue, or `now`
    /// when the correlated RPC already failed.
    pub deadline: Instant,
}

impl FocusIntent {
    /// `true` once the intent may no longer display — the host restores
    /// the stashed remote snapshot on the next reconcile pass.
    pub fn expired(&self, now: Instant) -> bool {
        now >= self.deadline
    }
}

/// Ack predicate — `true` when the *remote* snapshot already reports
/// every id the intent named. Compared before overlaying, so a
/// confirming snapshot clears the intent instead of being re-overlaid.
pub fn focus_matches(snapshot: &SessionSnapshot, intent: &FocusIntent) -> bool {
    intent
        .workspace_id
        .as_ref()
        .is_none_or(|w| snapshot.focused_workspace_id.as_deref() == Some(w.as_str()))
        && intent
            .tab_id
            .as_ref()
            .is_none_or(|t| snapshot.focused_tab_id.as_deref() == Some(t.as_str()))
        && intent
            .pane_id
            .as_ref()
            .is_none_or(|p| snapshot.focused_pane_id.as_deref() == Some(p.as_str()))
}

/// Overlay `intent` onto `snapshot` in place — patches every field the
/// focus projections read (`focused_*` ids, per-entity `focused`
/// flags, `active_tab_id`, layout `focused_pane_id`/pane flags) so the
/// post-ack remote snapshot renders identically (no visual jump).
///
/// Only call while the intent is pending; on ack the raw snapshot is
/// stored instead. See the module docs for the merge contract.
pub fn apply_focus_intent(snapshot: &mut SessionSnapshot, intent: &FocusIntent) {
    // Resolve the effective (workspace, tab, pane) chain bottom-up:
    // explicit intent ids win; container pointers fill the gaps from
    // the snapshot's own state.
    let (eff_ws, eff_tab, eff_pane, tab_ws) = {
        let workspaces: &[WorkspaceInfo] = snapshot.workspaces.as_deref().unwrap_or(&[]);
        let tabs: &[TabInfo] = snapshot.tabs.as_deref().unwrap_or(&[]);
        let panes: &[PaneInfo] = snapshot.panes.as_deref().unwrap_or(&[]);
        let layouts: &[PaneLayoutSnapshot] = snapshot.layouts.as_deref().unwrap_or(&[]);

        let ws_of_tab = |tab_id: &str| -> Option<String> {
            tabs.iter()
                .find(|t| t.tab_id.as_deref() == Some(tab_id))
                .and_then(|t| t.workspace_id.clone())
        };
        let tab_of_pane = |pane_id: &str| -> Option<String> {
            panes
                .iter()
                .find(|p| p.pane_id.as_deref() == Some(pane_id))
                .and_then(|p| p.tab_id.clone())
        };
        let ws_of_pane = |pane_id: &str| -> Option<String> {
            panes
                .iter()
                .find(|p| p.pane_id.as_deref() == Some(pane_id))
                .and_then(|p| p.workspace_id.clone())
                .or_else(|| tab_of_pane(pane_id).and_then(|t| ws_of_tab(&t)))
        };

        let ws = intent
            .workspace_id
            .clone()
            .or_else(|| intent.tab_id.as_deref().and_then(&ws_of_tab))
            .or_else(|| intent.pane_id.as_deref().and_then(&ws_of_pane));
        let tab = intent
            .tab_id
            .clone()
            .or_else(|| intent.pane_id.as_deref().and_then(&tab_of_pane))
            .or_else(|| {
                ws.as_deref().and_then(|w| {
                    workspaces
                        .iter()
                        .find(|x| x.workspace_id.as_deref() == Some(w))
                        .and_then(|x| x.active_tab_id.clone())
                })
            });
        let pane = intent.pane_id.clone().or_else(|| {
            tab.as_deref().and_then(|t| {
                layouts
                    .iter()
                    .find(|l| l.tab_id.as_deref() == Some(t))
                    .and_then(|l| l.focused_pane_id.clone())
            })
        });
        let tab_ws = tab.as_deref().and_then(&ws_of_tab);
        (ws, tab, pane, tab_ws)
    };

    // Nothing resolvable → the intent names entities absent from this
    // snapshot (closed pane, stale id, summary detail): leave remote
    // truth untouched. `focus_matches` can never ack it, so the TTL
    // restores the stashed snapshot.
    let Some(ws) = eff_ws else {
        return;
    };

    snapshot.focused_workspace_id = Some(ws.clone());
    if let Some(list) = snapshot.workspaces.as_mut() {
        for w in list.iter_mut() {
            w.focused = Some(w.workspace_id.as_deref() == Some(ws.as_str()));
        }
        // The focused workspace's active tab follows the resolved tab
        // when it belongs to that workspace.
        if let Some(tab) = &eff_tab {
            let belongs = tab_ws.as_deref() == Some(ws.as_str()) || tab_ws.is_none();
            if belongs {
                if let Some(w) = list
                    .iter_mut()
                    .find(|w| w.workspace_id.as_deref() == Some(ws.as_str()))
                {
                    w.active_tab_id = Some(tab.clone());
                }
            }
        }
    }
    snapshot.focused_tab_id = eff_tab.clone();
    if let Some(list) = snapshot.tabs.as_mut() {
        for t in list.iter_mut() {
            t.focused = Some(t.tab_id.as_deref() == eff_tab.as_deref());
        }
    }
    snapshot.focused_pane_id = eff_pane.clone();
    if let Some(list) = snapshot.panes.as_mut() {
        for p in list.iter_mut() {
            p.focused = Some(p.pane_id.as_deref() == eff_pane.as_deref());
        }
    }
    // Only the resolved tab's layout carries the focused pane; other
    // layouts keep their per-tab `focused_pane_id` memory untouched.
    if let (Some(tab), Some(layouts)) = (&eff_tab, snapshot.layouts.as_mut()) {
        for l in layouts.iter_mut() {
            if l.tab_id.as_deref() == Some(tab.as_str()) {
                l.focused_pane_id = eff_pane.clone();
                if let Some(panes) = l.panes.as_mut() {
                    for lp in panes.iter_mut() {
                        lp.focused = Some(lp.pane_id.as_deref() == eff_pane.as_deref());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> SessionSnapshot {
        protocol_codec::parse_session_snapshot(&json!({
            "version": "22", "protocol": 22,
            "focused_workspace_id": "w1", "focused_tab_id": "w1:t1",
            "focused_pane_id": "w1:p1",
            "workspaces": [
                { "workspace_id": "w1", "label": "alpha", "active_tab_id": "w1:t1", "focused": true },
                { "workspace_id": "w2", "label": "beta",  "active_tab_id": "w2:t2", "focused": false }
            ],
            "tabs": [
                { "tab_id": "w1:t1", "workspace_id": "w1", "focused": true },
                { "tab_id": "w2:t1", "workspace_id": "w2", "focused": false },
                { "tab_id": "w2:t2", "workspace_id": "w2", "focused": false }
            ],
            "panes": [
                { "pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1", "focused": true },
                { "pane_id": "w1:p2", "tab_id": "w1:t1", "workspace_id": "w1", "focused": false },
                { "pane_id": "w2:p1", "tab_id": "w2:t2", "workspace_id": "w2", "focused": false }
            ],
            "layouts": [
                { "workspace_id": "w1", "tab_id": "w1:t1", "focused_pane_id": "w1:p1",
                  "panes": [
                      { "pane_id": "w1:p1", "focused": true },
                      { "pane_id": "w1:p2", "focused": false }
                  ]},
                { "workspace_id": "w2", "tab_id": "w2:t2", "focused_pane_id": "w2:p1",
                  "panes": [ { "pane_id": "w2:p1", "focused": true } ]}
            ],
            "agents": []
        }))
        .expect("fixture snapshot")
    }

    fn intent(
        workspace_id: Option<&str>,
        tab_id: Option<&str>,
        pane_id: Option<&str>,
    ) -> FocusIntent {
        FocusIntent {
            workspace_id: workspace_id.map(str::to_string),
            tab_id: tab_id.map(str::to_string),
            pane_id: pane_id.map(str::to_string),
            generation: 1,
            deadline: Instant::now() + FOCUS_INTENT_TTL,
        }
    }

    #[test]
    fn workspace_intent_resolves_active_tab_and_layout_pane() {
        let mut snap = snapshot();
        apply_focus_intent(&mut snap, &intent(Some("w2"), None, None));
        assert_eq!(snap.focused_workspace_id.as_deref(), Some("w2"));
        // w2's stored active_tab_id resolves the tab; its layout
        // resolves the pane — the whole chain paints next frame.
        assert_eq!(snap.focused_tab_id.as_deref(), Some("w2:t2"));
        assert_eq!(snap.focused_pane_id.as_deref(), Some("w2:p1"));
        let ws2 = snap
            .workspaces
            .as_ref()
            .unwrap()
            .iter()
            .find(|w| w.workspace_id.as_deref() == Some("w2"))
            .unwrap();
        assert_eq!(ws2.focused, Some(true));
        assert_eq!(ws2.active_tab_id.as_deref(), Some("w2:t2"));
        let ws1 = snap
            .workspaces
            .as_ref()
            .unwrap()
            .iter()
            .find(|w| w.workspace_id.as_deref() == Some("w1"))
            .unwrap();
        assert_eq!(ws1.focused, Some(false));
        // Only the resolved tab's layout is patched.
        let l2 = snap
            .layouts
            .as_ref()
            .unwrap()
            .iter()
            .find(|l| l.tab_id.as_deref() == Some("w2:t2"))
            .unwrap();
        assert_eq!(l2.focused_pane_id.as_deref(), Some("w2:p1"));
        // The overlaid snapshot now reports the intent's ids — the
        // same shape the confirming remote snapshot will carry.
        assert!(focus_matches(&snap, &intent(Some("w2"), None, None)));
    }

    #[test]
    fn pane_intent_resolves_owning_tab_and_workspace() {
        let mut snap = snapshot();
        apply_focus_intent(&mut snap, &intent(None, None, Some("w1:p2")));
        assert_eq!(snap.focused_pane_id.as_deref(), Some("w1:p2"));
        assert_eq!(snap.focused_tab_id.as_deref(), Some("w1:t1"));
        assert_eq!(snap.focused_workspace_id.as_deref(), Some("w1"));
        let pane = snap
            .panes
            .as_ref()
            .unwrap()
            .iter()
            .find(|p| p.pane_id.as_deref() == Some("w1:p2"))
            .unwrap();
        assert_eq!(pane.focused, Some(true));
        let layout = snap
            .layouts
            .as_ref()
            .unwrap()
            .iter()
            .find(|l| l.tab_id.as_deref() == Some("w1:t1"))
            .unwrap();
        assert_eq!(layout.focused_pane_id.as_deref(), Some("w1:p2"));
        // The other tab's layout keeps its own focused pane memory.
        let l2 = snap
            .layouts
            .as_ref()
            .unwrap()
            .iter()
            .find(|l| l.tab_id.as_deref() == Some("w2:t2"))
            .unwrap();
        assert_eq!(l2.focused_pane_id.as_deref(), Some("w2:p1"));
    }

    #[test]
    fn tab_intent_switches_workspace_when_tab_lives_elsewhere() {
        let mut snap = snapshot();
        apply_focus_intent(&mut snap, &intent(None, Some("w2:t1"), None));
        assert_eq!(snap.focused_workspace_id.as_deref(), Some("w2"));
        assert_eq!(snap.focused_tab_id.as_deref(), Some("w2:t1"));
        // w2:t1 has no layout → pane level resolves to None and the
        // stale remote pane id is cleared rather than left pointing
        // into the old workspace.
        assert_eq!(snap.focused_pane_id, None);
        let ws2 = snap
            .workspaces
            .as_ref()
            .unwrap()
            .iter()
            .find(|w| w.workspace_id.as_deref() == Some("w2"))
            .unwrap();
        assert_eq!(ws2.active_tab_id.as_deref(), Some("w2:t1"));
    }

    #[test]
    fn unresolvable_intent_leaves_remote_truth_untouched() {
        let mut snap = snapshot();
        let before = snap.clone();
        apply_focus_intent(&mut snap, &intent(None, None, Some("gone:p9")));
        assert_eq!(snap, before);
        assert!(!focus_matches(&snap, &intent(None, None, Some("gone:p9"))));
    }

    #[test]
    fn focus_matches_acks_only_named_fields() {
        let snap = snapshot();
        // Remote already reports w2 focused → workspace intent acks.
        let mut remote = snap.clone();
        remote.focused_workspace_id = Some("w2".into());
        assert!(focus_matches(&remote, &intent(Some("w2"), None, None)));
        // Partial intent: pane-only acks on focused_pane_id alone.
        let mut remote = snap.clone();
        remote.focused_pane_id = Some("w1:p2".into());
        assert!(focus_matches(&remote, &intent(None, None, Some("w1:p2"))));
        // Stale remote (still w1/p1) never acks a w2 intent.
        assert!(!focus_matches(&snap, &intent(Some("w2"), None, None)));
    }

    #[test]
    fn latest_intent_wins_on_reapply() {
        // Rapid repeat: intent B applied over intent A's overlay must
        // reflect B everywhere — the merge is a pure function of
        // (snapshot, intent), so re-applying on a fresh remote snapshot
        // converges identically.
        let remote = snapshot();
        let mut a = remote.clone();
        apply_focus_intent(&mut a, &intent(Some("w2"), None, None));
        let mut b = remote.clone();
        apply_focus_intent(&mut b, &intent(None, None, Some("w1:p2")));
        assert_eq!(b.focused_pane_id.as_deref(), Some("w1:p2"));
        assert_eq!(b.focused_workspace_id.as_deref(), Some("w1"));
        assert_ne!(a.focused_workspace_id, b.focused_workspace_id);
    }
}
