//! View-model → shell-model mapping tests (issue #618).
//!
//! Pure `build_shell_model` coverage: sidebar rows, tab strip, canvas
//! frames, selection flags, and capability honesty — no gpui window
//! required.

use std::collections::HashMap;

use herdr_ui::model::{build_shell_model, ShellModelInput, status_tone, PaneTerminalState, StatusTone};
use protocol_codec::parse_session_snapshot;
use serde_json::json;

fn snapshot() -> serde_json::Value {
    json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {
                "workspace_id": "w1", "label": "ui-a", "number": 1,
                "agent_status": "working", "focused": true,
                "pane_count": 2, "tab_count": 2, "active_tab_id": "w1:t1",
                "worktree": null
            },
            {
                "workspace_id": "w2", "label": "", "number": 2,
                "agent_status": "idle", "focused": false,
                "pane_count": 1, "tab_count": 1, "active_tab_id": "w2:t1",
                "worktree": {"repo_name": "herdr-t3"}
            }
        ],
        "tabs": [
            {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
             "agent_status": "working", "focused": true, "pane_count": 2},
            {"tab_id": "w1:t2", "workspace_id": "w1", "label": "logs", "number": 2,
             "agent_status": "idle", "focused": false, "pane_count": 1},
            {"tab_id": "w2:t1", "workspace_id": "w2", "label": "", "number": 1,
             "agent_status": "idle", "focused": true, "pane_count": 1}
        ],
        "panes": [
            {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": "working", "focused": true, "revision": 1,
             "terminal_id": "term-1", "title": "editor"},
            {"pane_id": "w1:p2", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": "idle", "focused": false, "revision": 1,
             "terminal_id": "term-2"},
            {"pane_id": "w1:p3", "tab_id": "w1:t2", "workspace_id": "w1",
             "agent_status": "idle", "focused": false, "revision": 1},
            {"pane_id": "w2:p1", "tab_id": "w2:t1", "workspace_id": "w2",
             "agent_status": "idle", "focused": true, "revision": 1,
             "terminal_id": "term-3"}
        ],
        "agents": [],
        "layouts": [
            {
                "tab_id": "w1:t1", "workspace_id": "w1", "focused_pane_id": "w1:p1",
                "area": {"x": 0, "y": 0, "width": 100, "height": 50},
                "panes": [
                    {"pane_id": "w1:p1", "rect": {"x": 0, "y": 0, "width": 50, "height": 50}},
                    {"pane_id": "w1:p2", "rect": {"x": 50, "y": 0, "width": 50, "height": 50}}
                ],
                "splits": [], "zoomed": false
            }
        ]
    })
}

fn local_machine() -> protocol_codec::MachineInfo {
    serde_json::from_value(json!({
        "id": "local", "label": "Local", "kind": "local",
        "enabled": true, "status": "online"
    }))
    .unwrap()
}

type ModelFixture = (
    Vec<protocol_codec::MachineInfo>,
    HashMap<String, protocol_codec::SessionSnapshot>,
    HashMap<String, Vec<String>>,
    HashMap<String, String>,
    HashMap<String, HashMap<String, String>>,
);

fn fixture() -> ModelFixture {
    let snap = parse_session_snapshot(&snapshot()).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let mut caps = HashMap::new();
    caps.insert(
        "local".to_string(),
        vec![
            "terminal.shared_size_attach".to_string(),
            "terminal.input_grant".to_string(),
            "terminal.mode_negotiation".to_string(),
            "terminal.history_paging".to_string(),
            "terminal.per_client_scroll".to_string(),
        ],
    );
    (
        vec![local_machine()],
        snapshots,
        caps,
        HashMap::new(),
        HashMap::new(),
    )
}

#[test]
fn sidebar_lists_workspaces_in_herdr_order() {
    let (machines, snapshots, caps, errors, closed) = fixture();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    assert_eq!(model.sidebar.len(), 1);
    let group = &model.sidebar[0];
    assert_eq!(group.machine.id, "local");
    assert!(group.machine.has_snapshot);
    assert_eq!(group.workspaces.len(), 2);
    assert_eq!(group.workspaces[0].workspace_id, "w1");
    assert_eq!(group.workspaces[0].title, "ui-a");
    assert_eq!(group.workspaces[0].agent_status.as_deref(), Some("working"));
    // w2 has no label; workspace_title falls back to repo_name.
    assert_eq!(group.workspaces[1].title, "herdr-t3");
    assert!(model.connected);
}

#[test]
fn content_uses_derive_workspace_defaults() {
    let (machines, snapshots, caps, errors, closed) = fixture();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    let content = model.content.expect("content for selected machine");
    assert_eq!(content.workspace_id.as_deref(), Some("w1"));
    assert_eq!(content.title, "ui-a");
    // Active tab is w1:t1 (workspace.active_tab_id); its two panes show.
    assert_eq!(content.tabs.len(), 2);
    assert_eq!(content.active_tab_id.as_deref(), Some("w1:t1"));
    assert!(content.tabs[0].selected);
    assert!(!content.tabs[1].selected);
    assert_eq!(content.canvas.len(), 2);
    // Layout rects normalize to area fractions: p1 left half, p2 right.
    let p1 = &content.canvas[0];
    let p2 = &content.canvas[1];
    assert_eq!(p1.pane_id, "w1:p1");
    assert!(p1.focused);
    assert_eq!(p1.frame, (0.0, 0.0, 0.5, 1.0));
    assert_eq!(p2.frame, (0.5, 0.0, 0.5, 1.0));
    assert_eq!(p1.terminal_state, PaneTerminalState::AttachPending);
}

#[test]
fn workspace_override_selects_other_workspace() {
    let (machines, snapshots, caps, errors, closed) = fixture();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: Some("w2"),
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    let content = model.content.unwrap();
    assert_eq!(content.workspace_id.as_deref(), Some("w2"));
    assert_eq!(content.title, "herdr-t3");
    assert_eq!(content.canvas.len(), 1);
    // Sidebar marks w2 selected.
    let group = &model.sidebar[0];
    assert!(!group.workspaces[0].selected);
    assert!(group.workspaces[1].selected);
}

#[test]
fn missing_layout_falls_back_to_equal_stack() {
    let mut snap_v = snapshot();
    snap_v["layouts"] = json!([]);
    let snap = parse_session_snapshot(&snap_v).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let mut caps = HashMap::new();
    caps.insert("local".to_string(), vec![]);
    let model = build_shell_model(ShellModelInput {
        machines: &[local_machine()],
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &HashMap::new(),
        closed_panes: &HashMap::new(),
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    let canvas = &model.content.unwrap().canvas;
    assert_eq!(canvas.len(), 2);
    // Vertical equal stack fallback.
    assert_eq!(canvas[0].frame, (0.0, 0.0, 1.0, 0.5));
    assert_eq!(canvas[1].frame, (0.0, 0.5, 1.0, 0.5));
}

#[test]
fn pane_without_terminal_id_is_unavailable_not_faked() {
    let mut snap_v = snapshot();
    // w1:t2's pane (w1:p3) has no terminal_id; make t2 the active tab.
    snap_v["workspaces"][0]["active_tab_id"] = json!("w1:t2");
    let snap = parse_session_snapshot(&snap_v).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let model = build_shell_model(ShellModelInput {
        machines: &[local_machine()],
        snapshots: &snapshots,
        capabilities: &HashMap::new(),
        machine_errors: &HashMap::new(),
        closed_panes: &HashMap::new(),
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    let canvas = &model.content.unwrap().canvas;
    assert_eq!(canvas.len(), 1);
    assert_eq!(canvas[0].pane_id, "w1:p3");
    assert_eq!(canvas[0].terminal_state, PaneTerminalState::NoTerminal);
}

#[test]
fn unadvertised_capabilities_are_surfaced() {
    let (machines, snapshots, _caps, errors, closed) = fixture();
    // Empty capability set = backend advertised nothing (C5.8).
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &HashMap::new(),
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    let unavailable = &model.content.unwrap().unavailable;
    assert_eq!(unavailable.len(), 5);
    assert!(unavailable.iter().any(|u| u.contains("per-client scroll")));
}

#[test]
fn advertised_capabilities_produce_empty_unavailable() {
    let (machines, snapshots, caps, errors, closed) = fixture();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    assert!(model.content.unwrap().unavailable.is_empty());
}

#[test]
fn machine_without_snapshot_is_pending_not_dropped() {
    let mut machines = vec![local_machine()];
    machines.push(
        serde_json::from_value(json!({
            "id": "remote", "label": "Remote", "kind": "ssh",
            "enabled": true, "status": "offline"
        }))
        .unwrap(),
    );
    let (_m, snapshots, caps, errors, closed) = fixture();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    assert_eq!(model.sidebar.len(), 2);
    assert_eq!(model.pending_machines, vec!["remote".to_string()]);
    let remote = &model.sidebar[1];
    assert!(!remote.machine.has_snapshot);
    assert!(remote.workspaces.is_empty());
    assert_eq!(remote.machine.tone, StatusTone::Error);
}

#[test]
fn closed_panes_are_marked() {
    let (machines, snapshots, caps, errors, _closed) = fixture();
    let mut closed: HashMap<String, HashMap<String, String>> = HashMap::new();
    closed.insert(
        "local".to_string(),
        HashMap::from([("w1:p1".to_string(), "attached client".to_string())]),
    );
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    let canvas = &model.content.unwrap().canvas;
    assert!(canvas[0].closed);
    assert_eq!(
        canvas[0].closed_reason.as_deref(),
        Some("attached client")
    );
    assert!(!canvas[1].closed);
    assert_eq!(canvas[1].closed_reason, None);
}

#[test]
fn status_tone_mapping() {
    assert_eq!(status_tone(Some("blocked")), StatusTone::Error);
    assert_eq!(status_tone(Some("working")), StatusTone::Info);
    assert_eq!(status_tone(Some("done")), StatusTone::Success);
    assert_eq!(status_tone(Some("online")), StatusTone::Success);
    assert_eq!(status_tone(Some("offline")), StatusTone::Error);
    assert_eq!(status_tone(Some("weird")), StatusTone::Neutral);
    assert_eq!(status_tone(None), StatusTone::Neutral);
}

#[test]
fn agents_populate_shelves_in_section_order() {
    // Issue #729: snapshot `agents[]` must surface as sidebar shelves —
    // names, resolved state labels, work targets — grouped by the
    // contractual AGENT_SECTIONS order (attention, done, working,
    // idle, snoozed, settled), sorted by herdr status priority.
    let mut snap_v = snapshot();
    snap_v["agents"] = json!([
        {
            "pane_id": "w1:p1", "workspace_id": "w1", "tab_id": "w1:t1",
            "name": "gamma-run", "agent": "codex",
            "agent_status": "working", "state_change_seq": 3,
            "terminal_title": "fix the flaky test"
        },
        {
            "pane_id": "w1:p2", "workspace_id": "w1", "tab_id": "w1:t1",
            "name": "alpha-run", "agent": "claude",
            "agent_status": "blocked", "state_change_seq": 9,
            "display_agent": "Alpha Display"
        },
        {
            "pane_id": "w2:p1", "workspace_id": "w2", "tab_id": "w2:t1",
            "name": "beta-run", "agent": "claude",
            "agent_status": "done", "state_change_seq": 7
        }
    ]);
    let snap = parse_session_snapshot(&snap_v).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let machines = vec![local_machine()];
    let caps = HashMap::new();
    let errors = HashMap::new();
    let closed = HashMap::new();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });

    // Non-empty shelves only, in AGENT_SECTIONS order: blocked lands
    // in Attention first, then Done, then Working. Idle/Snoozed/
    // Settled have no rows and do not render.
    let sections: Vec<&str> = model.agents.iter().map(|s| s.label).collect();
    assert_eq!(sections, ["Attention", "Done", "Working"]);

    let attention = &model.agents[0].rows[0];
    // display_agent leads the display name; the server-reported `name`
    // stays visible alongside it (issue #729).
    assert_eq!(attention.name, "Alpha Display");
    assert_eq!(attention.agent_name.as_deref(), Some("alpha-run"));
    assert_eq!(attention.state_label, "blocked");
    assert_eq!(attention.pane_id.as_deref(), Some("w1:p2"));
    assert_eq!(attention.workspace_id.as_deref(), Some("w1"));

    let done = &model.agents[1].rows[0];
    assert_eq!(done.name, "beta-run");
    assert_eq!(done.agent_name, None);
    assert_eq!(done.state_label, "done");

    let working = &model.agents[2].rows[0];
    assert_eq!(working.name, "gamma-run");
    assert_eq!(working.state_label, "working");
    // `agentWorkTarget` prefers the live pane title ("editor" on
    // w1:p1) over the agent record's own terminal_title.
    assert_eq!(working.work_target.as_deref(), Some("editor"));
}

#[test]
fn agents_empty_without_agent_records() {
    let (machines, snapshots, caps, errors, closed) = fixture();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    assert!(model.agents.is_empty());
}

/* -------------------- agents shelf disclosure (#418) ------------------ */

use herdr_ui::model::{
    agent_shelf_default_expanded, agent_shelf_initial_limit, agent_shelf_page,
    agent_shelf_uncapped, resolve_canvas_session, shelf_rows, AgentRow, CanvasSessionInput,
    CanvasSessionState,
};
use state_projections::AgentSection;

/// `n` agent rows in one section, built through `build_shell_model`
/// so the test exercises the real `collect_agent_entries` path.
/// `focused` marks the row at that index as the route-selected agent.
fn shelf_row_set(status: &str, n: usize, focused: Option<usize>) -> Vec<AgentRow> {
    let mut snap_v = snapshot();
    snap_v["agents"] = json!((0..n)
        .map(|i| {
            json!({
                "pane_id": format!("w1:p{}", i + 1),
                "workspace_id": "w1", "tab_id": "w1:t1",
                "name": format!("agent-{i}"), "agent": "claude",
                "agent_status": status, "state_change_seq": i as u64,
                "focused": focused == Some(i)
            })
        })
        .collect::<Vec<_>>());
    let snap = parse_session_snapshot(&snap_v).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let (machines, _, caps, errors, closed) = fixture();
    let model = build_shell_model(ShellModelInput {
        machines: &machines,
        snapshots: &snapshots,
        capabilities: &caps,
        machine_errors: &errors,
        closed_panes: &closed,
        selected_machine: "local",
        selected_workspace: None,
        branches: &HashMap::new(),
        organize: &HashMap::new(),
    });
    // All rows land in the section `agent_status` maps to; find the
    // shelf holding them.
    let shelf = model
        .agents
        .iter()
        .find(|s| !s.rows.is_empty())
        .expect("shelf with rows");
    shelf.rows.clone()
}

#[test]
fn shelf_disclosure_sizes_match_ts_contract() {
    // Issue #418: Working opens at 4 and pages by 4; other capped
    // shelves keep the T3 settled-tail 10/25; Attention is uncapped.
    assert_eq!(agent_shelf_initial_limit(AgentSection::Working), 4);
    assert_eq!(agent_shelf_page(AgentSection::Working), 4);
    assert_eq!(agent_shelf_initial_limit(AgentSection::Done), 10);
    assert_eq!(agent_shelf_page(AgentSection::Done), 25);
    assert!(agent_shelf_uncapped(AgentSection::Attention));
    assert!(!agent_shelf_uncapped(AgentSection::Working));
    assert!(agent_shelf_default_expanded(AgentSection::Attention));
    assert!(!agent_shelf_default_expanded(AgentSection::Working));
}

#[test]
fn shelf_rows_collapsed_keeps_only_route_row() {
    let rows = shelf_row_set("working", 6, Some(4));
    let (visible, hidden) = shelf_rows(&rows, false, Some(4));
    assert_eq!(visible.len(), 1);
    assert!(visible[0].focused);
    assert_eq!(hidden, 0);
    // No focused row → collapsed shelf renders nothing (header count
    // still reports membership).
    let rows = shelf_row_set("working", 3, None);
    let (visible, _) = shelf_rows(&rows, false, Some(4));
    assert!(visible.is_empty());
}

#[test]
fn shelf_rows_working_caps_at_four_then_pages() {
    let rows = shelf_row_set("working", 6, None);
    let (visible, hidden) = shelf_rows(&rows, true, Some(4));
    assert_eq!(visible.len(), 4);
    assert_eq!(hidden, 2);
    let (visible, hidden) = shelf_rows(&rows, true, Some(8));
    assert_eq!(visible.len(), 6);
    assert_eq!(hidden, 0);
}

#[test]
fn shelf_rows_appends_route_row_beyond_cap() {
    // Issue #418: the selected row survives inside the 4-row window —
    // appended like T3's route thread, never hidden behind disclosure.
    // `compare_agents` sorts `state_change_seq` descending, so the
    // focused agent-0 (seq 0) lands last — beyond the cap.
    let rows = shelf_row_set("working", 6, Some(0));
    let (visible, hidden) = shelf_rows(&rows, true, Some(4));
    assert_eq!(visible.len(), 5);
    assert!(visible.iter().any(|r| r.focused));
    assert_eq!(hidden, 1);
}

#[test]
fn shelf_rows_attention_is_uncapped() {
    let rows = shelf_row_set("blocked", 12, None);
    let (visible, hidden) = shelf_rows(&rows, true, None);
    assert_eq!(visible.len(), 12);
    assert_eq!(hidden, 0);
}

/* --------------------- canvas session state (#421) -------------------- */

fn canvas_input() -> CanvasSessionInput<'static> {
    CanvasSessionInput {
        snapshot_held: false,
        live: false,
        enabled: true,
        status: Some("online"),
        machine_error: None,
        pending: false,
    }
}

#[test]
fn canvas_session_live_requires_full_snapshot() {
    let mut input = canvas_input();
    input.snapshot_held = true;
    input.live = true;
    assert_eq!(resolve_canvas_session(&input), CanvasSessionState::Live);
    // Summary/probe snapshots are list data — never Live.
    input.live = false;
    input.pending = true;
    assert_eq!(
        resolve_canvas_session(&input),
        CanvasSessionState::Connecting
    );
}

#[test]
fn canvas_session_stale_vs_down_by_held_snapshot() {
    let mut input = canvas_input();
    input.status = Some("offline");
    input.snapshot_held = true;
    assert_eq!(resolve_canvas_session(&input), CanvasSessionState::Stale);
    input.snapshot_held = false;
    assert_eq!(resolve_canvas_session(&input), CanvasSessionState::Down);
    // Disabled beats stale even with a held snapshot.
    input.enabled = false;
    input.snapshot_held = true;
    assert_eq!(resolve_canvas_session(&input), CanvasSessionState::Disabled);
}

#[test]
fn canvas_session_error_beats_connecting_and_loading() {
    let mut input = canvas_input();
    input.machine_error = Some("boom");
    input.pending = true;
    assert_eq!(
        resolve_canvas_session(&input),
        CanvasSessionState::Error("boom".to_string())
    );
    input.machine_error = None;
    input.pending = true;
    assert_eq!(
        resolve_canvas_session(&input),
        CanvasSessionState::Connecting
    );
    input.pending = false;
    assert_eq!(resolve_canvas_session(&input), CanvasSessionState::Loading);
    input.status = Some("reconnecting");
    assert_eq!(
        resolve_canvas_session(&input),
        CanvasSessionState::Connecting
    );
}
