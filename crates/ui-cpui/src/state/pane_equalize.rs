//! `equalize_splits` synthesis (issue #1264) — the CPUI counterpart of
//! the Electron `equalizePaneLayout` (`src/lib/model/paneLayout.ts`)
//! and the GPUI `eqz-` flow in `herdr-ui/app_view.rs`.
//!
//! herdr has no dedicated equalize RPC: a correlated `layout.export`
//! returns the tab's `LayoutNode` tree, then every split whose ratio
//! differs from its equal leaf share gets one `layout.set_split_ratio`
//! call. The tree walk itself lives in `state_projections::pane_layout`
//! (shared with the GPUI leg).
//!
//! Requests correlate on `eqz-` ids routed through the shell's
//! rpc_result passthrough — `SurfaceDataHost::poll` passes unclaimed
//! frames through and `ShellView::ui` partitions them by prefix, the
//! same pattern `cpc-` (pane copy) and `wt-` (worktree index) use.

use std::collections::HashMap;

use serde_json::json;

use crate::bridge_host::{BridgeHost, RpcResultFrame};

/// `eqz-` request-id prefix — equalize frames the surface-data pump
/// does not claim pass through to [`PaneEqualize::handle_frame`].
pub const EQZ_ID_PREFIX: &str = "eqz-";

/// In-flight equalize requests: request id → `(machine, pane_id)`.
/// The pane id doubles as the `layout.*` target — herdr resolves it
/// to the owning tab, so any pane of the tab works.
#[derive(Default)]
pub struct PaneEqualize {
    pending: HashMap<String, (String, String)>,
    next_id: u64,
}

impl PaneEqualize {
    /// Send the correlated `layout.export` for the focused pane's tab.
    /// The `layout.set_split_ratio` fan-out happens in
    /// [`Self::handle_frame`] once the tree lands.
    pub fn start(&mut self, bridge: &BridgeHost, machine: &str, pane_id: &str) {
        self.next_id += 1;
        let id = format!("{EQZ_ID_PREFIX}{}", self.next_id);
        self.pending
            .insert(id.clone(), (machine.to_string(), pane_id.to_string()));
        let _ = bridge.rpc_with_id(machine, "layout.export", json!({ "pane_id": pane_id }), &id);
    }

    /// Route one passthrough `eqz-` frame — the `layout.export` result
    /// walks the tree and fans out `layout.set_split_ratio` per
    /// unbalanced split. Failures are a designed no-op (the Electron
    /// leg surfaces an error notice; the palette row simply does
    /// nothing, matching the GPUI leg).
    pub fn handle_frame(&mut self, frame: &RpcResultFrame, bridge: &BridgeHost) {
        let Some((machine, pane_id)) = self.pending.remove(&frame.id) else {
            return;
        };
        for params in equalize_calls(frame, &pane_id) {
            let _ = bridge.rpc(&machine, "layout.set_split_ratio", params);
        }
    }
}

/// The `layout.set_split_ratio` params an `eqz-` `layout.export`
/// result implies — `[]` on failure/missing tree (the designed
/// no-op). Pure so tests assert the fan-out without a live bridge.
fn equalize_calls(frame: &RpcResultFrame, pane_id: &str) -> Vec<serde_json::Value> {
    if !frame.ok {
        return Vec::new();
    }
    let Some(payload) = frame.result.as_ref() else {
        return Vec::new();
    };
    state_projections::pane_layout::equalize_targets(payload)
        .into_iter()
        .map(|target| {
            json!({
                "pane_id": pane_id,
                "path": target.path,
                "ratio": target.ratio,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn frame(id: &str, ok: bool, result: Option<Value>) -> RpcResultFrame {
        RpcResultFrame {
            id: id.to_string(),
            machine: "local".to_string(),
            ok,
            result,
            error: None,
        }
    }

    #[test]
    fn pending_consumed_and_unknown_ids_ignored() {
        let bridge = BridgeHost::isolated_for_test();
        let mut eqz = PaneEqualize::default();
        eqz.pending
            .insert("eqz-1".into(), ("local".into(), "p1".into()));
        // Failure result consumes the pending entry and sends nothing.
        eqz.handle_frame(&frame("eqz-1", false, None), &bridge);
        assert!(eqz.pending.is_empty());
        // Unknown id is ignored.
        eqz.handle_frame(&frame("eqz-9", true, None), &bridge);
    }

    #[test]
    fn export_result_fans_out_split_ratio_calls() {
        // 1 leaf vs 2 leaves -> one set_split_ratio at ratio 1/3 on
        // the root path.
        let payload = json!({
            "type": "layout_export",
            "layout": {
                "root": {
                    "type": "split", "direction": "horizontal", "ratio": 0.5,
                    "first": { "type": "pane" },
                    "second": {
                        "type": "split", "direction": "vertical", "ratio": 0.5,
                        "first": { "type": "pane" },
                        "second": { "type": "pane" },
                    },
                },
            },
        });
        let calls = equalize_calls(&frame("eqz-1", true, Some(payload)), "p1");
        assert_eq!(
            calls,
            vec![json!({
                "pane_id": "p1",
                "path": [],
                "ratio": 1.0 / 3.0,
            })]
        );
        // Failure and missing-payload frames plan nothing.
        assert!(equalize_calls(&frame("eqz-1", false, None), "p1").is_empty());
        assert!(equalize_calls(&frame("eqz-1", true, None), "p1").is_empty());
    }
}
