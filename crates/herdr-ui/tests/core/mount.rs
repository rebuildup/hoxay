//! Headless mount test (issue #618): `AppView` over fixture data under
//! `TestAppContext` — the same pattern `ui-test-host` uses — proving
//! the shell mounts and selector-addressable regions exist.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::json;
use state_projections::AgentSection;

fn sel(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

fn fixture() -> FixtureData {
    let snap_v = json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {"workspace_id": "w1", "label": "ui-a", "number": 1,
             "agent_status": "working", "focused": true,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w1:t1",
             "worktree": null},
            {"workspace_id": "w2", "label": "ui-b", "number": 2,
             "agent_status": "idle", "focused": false,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w2:t1",
             "worktree": null}
        ],
        "tabs": [
            {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
             "agent_status": "working", "focused": true, "pane_count": 1},
            {"tab_id": "w2:t1", "workspace_id": "w2", "label": "", "number": 1,
             "agent_status": "idle", "focused": true, "pane_count": 1}
        ],
        "panes": [
            {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": "working", "focused": true, "revision": 1,
             "terminal_id": "term-1", "title": "editor"},
            {"pane_id": "w2:p1", "tab_id": "w2:t1", "workspace_id": "w2",
             "agent_status": "idle", "focused": true, "revision": 1,
             "terminal_id": "term-2"}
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
        persist_dir: None,
        plugin_requests: Vec::new(),
        rpc_requests: Vec::new(),
        client_frames: Vec::new(),
    }
}

fn redraw(vcx: &mut gpui::VisualTestContext) {
    let _ = vcx.cx.refresh();
    vcx.run_until_parked();
}

#[test]
fn shell_mounts_with_fixture_snapshot() {
    let mut cx = TestAppContext::single();
    let (_view, mut vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(&mut vcx);

    // Shell chrome + derived rows are selector-addressable.
    for selector in [
        "nav.sidebar-toggle",
        "shell.sidebar.list",
        "shell.tabstrip",
        "shell.canvas",
        "workspace.item.local:w1",
        "workspace.item.local:w2",
        "tab.item.w1:t1",
        "canvas.pane.w1:p1",
    ] {
        assert!(
            vcx.debug_bounds(sel(selector)).is_some(),
            "missing debug bounds for {selector}"
        );
    }
}

#[test]
fn workspace_click_reselects_content() {
    let mut cx = TestAppContext::single();
    let (view, mut vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(&mut vcx);

    // Initially the herdr-focused workspace w1 is shown.
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.shell_model()
                .content
                .as_ref()
                .unwrap()
                .workspace_id
                .as_deref(),
            Some("w1")
        );
    });

    // Click the w2 sidebar row through the real dispatch path.
    let bounds = vcx
        .debug_bounds(sel("workspace.item.local:w2"))
        .expect("w2 row bounds");
    let center = bounds.center();
    vcx.simulate_click(
        Point {
            x: center.x,
            y: center.y,
        },
        Modifiers::none(),
    );
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let model = v.shell_model();
        assert_eq!(
            model.content.as_ref().unwrap().workspace_id.as_deref(),
            Some("w2")
        );
        assert_eq!(model.selected_workspace.as_deref(), Some("w2"));
        let group = &model.sidebar[0];
        assert!(group.workspaces[1].selected);
        assert!(!group.workspaces[0].selected);
    });
}

#[test]
fn empty_fixture_shows_waiting_state() {
    let mut cx = TestAppContext::single();
    let (_view, mut vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, FixtureData::default()));
    redraw(&mut vcx);
    // No snapshot → no workspace rows, but chrome still mounts.
    assert!(vcx.debug_bounds(sel("shell.canvas")).is_some());
    assert!(vcx.debug_bounds(sel("nav.sidebar-toggle")).is_some());
}

#[test]
fn agent_names_render_in_sidebar_and_visible_text() {
    // Issue #729: the Agents shelves must put agent names into the
    // rendered surface — `parity_visible_text` is the corpus'
    // `state.visible_text` contract the `agents.visibility` task
    // checks.
    let mut data = fixture();
    data.snapshots.get_mut("local").unwrap().agents = Some(vec![
        serde_json::from_value(json!({
            "pane_id": "w1:p1", "workspace_id": "w1", "tab_id": "w1:t1",
            "name": "gamma-mount", "agent": "codex",
            "agent_status": "working", "state_change_seq": 3,
            // Issue #418: non-Attention shelves default collapsed and
            // keep only the route-selected (`focused`) row — the
            // fixture marks this agent focused so the row renders.
            "focused": true
        }))
        .unwrap(),
    ]);
    let mut cx = TestAppContext::single();
    let (view, mut vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, data));
    redraw(&mut vcx);

    // The row is selector-addressable like the other sidebar rows.
    assert!(vcx.debug_bounds(sel("agent.item.local:w1:p1")).is_some());

    let text = view.read_with(&vcx.cx, |v, app| v.parity_visible_text(app));
    assert!(text.contains("gamma-mount"), "visible text: {text}");
    assert!(text.contains("Working"), "visible text: {text}");
    assert!(text.contains("working"), "visible text: {text}");
}

#[test]
fn working_shelf_disclosure_and_toggle() {
    // Issue #418: the Working shelf defaults collapsed (route row
    // only), expands to its 4-row initial window, and pages by 4 via
    // "Show N more" — the toggle header is a separate element from
    // the row scroll container.
    let mut data = fixture();
    let agents: Vec<serde_json::Value> = (1..=6)
        .map(|i| {
            json!({
                "pane_id": format!("w1:p{i}"), "workspace_id": "w1", "tab_id": "w1:t1",
                "name": format!("worker-{i}"), "agent": "codex",
                "agent_status": "working", "state_change_seq": i
            })
        })
        .collect();
    data.snapshots.get_mut("local").unwrap().agents = Some(
        agents
            .into_iter()
            .map(|a| serde_json::from_value(a).unwrap())
            .collect(),
    );
    let mut cx = TestAppContext::single();
    let (view, mut vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, data));
    // Give the dock enough height for all six rows to paint; the
    // default test window clips the last disclosure page inside the
    // shelf's own scroll container.
    vcx.simulate_resize(gpui::size(gpui::px(1024.0), gpui::px(1600.0)));
    redraw(&mut vcx);

    // Collapsed: no unfocused working rows render, but the shelf
    // header with its count does.
    assert!(vcx
        .debug_bounds(sel("agents.shelf.toggle.working"))
        .is_some());
    assert!(vcx.debug_bounds(sel("agent.item.local:w1:p1")).is_none());
    view.read_with(&vcx.cx, |v, _| {
        let (expanded, limit, hidden, rows) = v
            .agent_shelf_state(AgentSection::Working)
            .expect("working shelf");
        assert!(!expanded);
        assert_eq!(limit, Some(4));
        assert_eq!(hidden, 0);
        assert!(rows.is_empty());
    });

    // Expand → initial window of 4 + "Show 2 more".
    let bounds = vcx
        .debug_bounds(sel("agents.shelf.toggle.working"))
        .expect("working toggle bounds");
    let center = bounds.center();
    vcx.simulate_click(Point { x: center.x, y: center.y }, Modifiers::none());
    vcx.run_until_parked();
    redraw(&mut vcx);

    view.read_with(&vcx.cx, |v, _| {
        let (expanded, limit, hidden, rows) = v
            .agent_shelf_state(AgentSection::Working)
            .expect("working shelf");
        assert!(expanded);
        assert_eq!(limit, Some(4));
        assert_eq!(hidden, 2);
        assert_eq!(
            rows,
            vec!["w1:p6", "w1:p5", "w1:p4", "w1:p3"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        );
    });

    // `compare_agents` orders higher `state_change_seq` first, so the
    // initial four-row window is p6..p3 and p2/p1 stay behind
    // "Show 2 more".
    for i in 3..=6 {
        assert!(
            vcx.debug_bounds(sel(&format!("agent.item.local:w1:p{i}")))
                .is_some(),
            "row {i} visible in initial window"
        );
    }
    assert!(vcx.debug_bounds(sel("agent.item.local:w1:p2")).is_none());
    assert!(vcx.debug_bounds(sel("agent.item.local:w1:p1")).is_none());
    assert!(vcx
        .debug_bounds(sel("agents.shelf.more.working"))
        .is_some());

    // Show more → all 6 reachable.
    let bounds = vcx
        .debug_bounds(sel("agents.shelf.more.working"))
        .expect("show-more bounds");
    let center = bounds.center();
    vcx.simulate_click(Point { x: center.x, y: center.y }, Modifiers::none());
    vcx.run_until_parked();
    redraw(&mut vcx);

    view.read_with(&vcx.cx, |v, _| {
        let (expanded, limit, hidden, rows) = v
            .agent_shelf_state(AgentSection::Working)
            .expect("working shelf");
        assert!(expanded);
        assert_eq!(limit, Some(8));
        assert_eq!(hidden, 0);
        assert_eq!(rows.len(), 6);
    });
    for i in 1..=6 {
        assert!(
            vcx.debug_bounds(sel(&format!("agent.item.local:w1:p{i}")))
                .is_some(),
            "row {i} visible after disclosure"
        );
    }
}
