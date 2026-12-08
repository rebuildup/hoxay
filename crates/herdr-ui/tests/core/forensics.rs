//! Stall-forensics integration test (issue #715): the native port of
//! `src/lib/client/diagProbe.ts`. Mounts `AppView` over fixture data with an
//! explicit `persist_dir` (the hermetic opt-in), injects an artificial
//! UI-thread stall through the probe's manual clock, and verifies a
//! dump lands in `<persist_dir>/logs/diag.jsonl` — the
//! `<userData>/logs/herdr-t3.log` analogue.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gpui::TestAppContext;
use herdr_ui::app_view::{AppView, FixtureData};
use herdr_ui::forensics::{self, Forensics};
use protocol_codec::parse_session_snapshot;
use serde_json::{json, Value};

fn fixture(persist_dir: std::path::PathBuf) -> FixtureData {
    let snap_v = json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {"workspace_id": "w1", "label": "ui-a", "number": 1,
             "agent_status": "idle", "focused": true,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w1:t1",
             "worktree": null}
        ],
        "tabs": [
            {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
             "agent_status": "idle", "focused": true, "pane_count": 1}
        ],
        "panes": [
            {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": "idle", "focused": true, "revision": 1,
             "terminal_id": "term-1"}
        ],
        "agents": [],
        "layouts": []
    });
    let snap = parse_session_snapshot(&snap_v).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let mut machines = Vec::new();
    machines.push(
        serde_json::from_value(json!({
            "id": "local", "label": "Local", "kind": "local",
            "enabled": true, "status": "online"
        }))
        .unwrap(),
    );
    let mut caps = HashMap::new();
    caps.insert("local".to_string(), Vec::<String>::new());
    FixtureData {
        machines,
        snapshots,
        capabilities: caps,
        machine_errors: HashMap::new(),
        closed_panes: HashMap::new(),
        persist_dir: Some(persist_dir),
        plugin_requests: Vec::new(),
        rpc_requests: Vec::new(),
        client_frames: Vec::new(),
    }
}

fn tempdir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "herdr-ui-forensics-it-{}-{}",
        tag,
        std::process::id()
    ))
}

#[test]
fn injected_stall_produces_diag_dump() {
    let dir = tempdir("stall");
    let dump_path = dir.join("logs").join(forensics::DIAG_LOG_FILE);
    let mut cx = TestAppContext::single();
    let (view, mut vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture(dir.clone())));
    // A render pass feeds the frame probe.
    let _ = vcx.cx.refresh();
    vcx.run_until_parked();

    // Swap in a manual clock, then inject a 2 s UI-thread stall: the
    // heartbeat gap becomes lag evidence and a dump is appended.
    let now = Arc::new(AtomicU64::new(0));
    let clock_now = Arc::clone(&now);
    let probe: Arc<std::sync::Mutex<Forensics>> = view.read_with(&vcx.cx, |v, _| v.forensics());
    probe
        .lock()
        .unwrap()
        .set_clock(Box::new(move || clock_now.load(Ordering::Relaxed)));
    // First heartbeat at t=0 (gap 0 → no lag), then jump 2 s.
    probe.lock().unwrap().heartbeat();
    now.store(2_000, Ordering::Relaxed);
    probe.lock().unwrap().heartbeat();

    let text = std::fs::read_to_string(&dump_path)
        .expect("stall dump must be appended to logs/diag.jsonl");
    let dumps: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    assert_eq!(dumps.len(), 1, "expected exactly one stall dump");
    let dump = &dumps[0];
    assert_eq!(dump["reason"], json!("event_loop_stall"));
    assert!(dump["eventLoopLagMs"].as_u64().unwrap() >= forensics::STALL_LAG_MS);
    assert!(dump["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "event_loop_stall"));
    // Diagnostics-surface shape: pending ledgers + timestamps present.
    for key in [
        "pendingRpcs",
        "pendingRpcCount",
        "pendingFrames",
        "lastNavigate",
        "lastBridgeFrame",
        "bridgeFrameCounts",
        "lastSnapshotPush",
        "lastRpcResultAgeMs",
        "frame",
        "egressPending",
        "dumpsWritten",
        "events",
    ] {
        assert!(dump.get(key).is_some(), "dump missing key {key}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diagnostics_json_is_reachable_and_hermetic() {
    // No persist_dir → probe works but writes nowhere (fixture mounts
    // stay hermetic like the TS private-mode posture).
    let mut data = fixture(tempdir("unused"));
    data.persist_dir = None;
    let mut cx = TestAppContext::single();
    let (view, mut vcx) = cx.add_window_view(|window, cx| AppView::with_model(window, cx, data));
    let _ = vcx.cx.refresh();
    vcx.run_until_parked();

    let dump = view.read_with(&vcx.cx, |v, _| v.forensics_diagnostics_json());
    assert_eq!(dump["reason"], json!("manual"));
    assert_eq!(dump["pendingRpcCount"], json!(0));
    // Renders fed the frame probe.
    assert!(dump["frame"]["renders"].as_u64().unwrap() >= 1);
    // Manual dump with no path counts but writes nothing.
    let probe = view.read_with(&vcx.cx, |v, _| v.forensics());
    probe.lock().unwrap().write_dump("manual");
    assert_eq!(
        view.read_with(&vcx.cx, |v, _| v.forensics_diagnostics_json())["dumpsWritten"],
        json!(1)
    );
}
