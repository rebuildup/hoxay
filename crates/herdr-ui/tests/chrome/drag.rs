//! Headless drag & drop tests (issue #749): real `TestAppContext`
//! mouse down/move/up dispatch against `AppView` over fixture data —
//! the same pattern as `tests/context_menu.rs`. Drags ride gpui's
//! `on_drag`/`on_drop` machinery; mutating dispatch is asserted
//! through `AppView::rpc_requests` (the fixture recording contract).

use std::collections::HashMap;

use gpui::{Modifiers, MouseButton, Point, Pixels, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::json;

fn sel(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

/// One machine, two workspaces, two tabs in the focused workspace and
/// two panes in its active tab — enough surface for every drag kind:
/// tab reorder (`tab.move`), workspace reorder (`workspace.move`),
/// pane swap (`pane.swap`) and the sidebar rail resize.
fn fixture() -> FixtureData {
    let snap_v = json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {"workspace_id": "w1", "label": "ui-a", "number": 1,
             "agent_status": "working", "focused": true,
             "pane_count": 2, "tab_count": 2, "active_tab_id": "w1:t1",
             "worktree": null},
            {"workspace_id": "w2", "label": "ui-b", "number": 2,
             "agent_status": "idle", "focused": false,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w2:t1",
             "worktree": null}
        ],
        "tabs": [
            {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
             "agent_status": "working", "focused": true, "pane_count": 2},
            {"tab_id": "w1:t2", "workspace_id": "w1", "label": "", "number": 2,
             "agent_status": null, "focused": false, "pane_count": 1},
            {"tab_id": "w2:t1", "workspace_id": "w2", "label": "", "number": 1,
             "agent_status": "idle", "focused": true, "pane_count": 1}
        ],
        "panes": [
            {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": "working", "focused": true, "revision": 1,
             "terminal_id": "term-1", "title": "editor"},
            {"pane_id": "w1:p2", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": null, "focused": false, "revision": 1,
             "terminal_id": "term-2", "title": "shell"},
            {"pane_id": "w1:p3", "tab_id": "w1:t2", "workspace_id": "w1",
             "agent_status": null, "focused": false, "revision": 1,
             "terminal_id": "term-3"},
            {"pane_id": "w2:p1", "tab_id": "w2:t1", "workspace_id": "w2",
             "agent_status": "idle", "focused": true, "revision": 1,
             "terminal_id": "term-4"}
        ],
        "agents": [],
        "layouts": []
    });
    let snap = parse_session_snapshot(&snap_v).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let machines = vec![serde_json::from_value(json!({
        "id": "local", "label": "Local", "kind": "local",
        "enabled": true, "status": "online"
    }))
    .unwrap()];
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

/// Worktree-block fixture (issue #1283): w1+w2 share `repo_key` and
/// form a reorderable block; w3/w4 are plain workspaces.
fn fixture_block() -> FixtureData {
    let snap_v = json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {"workspace_id": "w1", "label": "ui-a", "number": 1,
             "agent_status": "working", "focused": true,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w1:t1",
             "worktree": {"checkout_path": "/wt/a", "is_linked_worktree": false,
                          "repo_key": "repo-k", "repo_name": "k", "repo_root": "/repo/k"}},
            {"workspace_id": "w2", "label": "ui-b", "number": 2,
             "agent_status": "idle", "focused": false,
             "pane_count": 0, "tab_count": 0, "active_tab_id": "",
             "worktree": {"checkout_path": "/wt/b", "is_linked_worktree": false,
                          "repo_key": "repo-k", "repo_name": "k", "repo_root": "/repo/k"}},
            {"workspace_id": "w3", "label": "ui-c", "number": 3,
             "agent_status": "idle", "focused": false,
             "pane_count": 0, "tab_count": 0, "active_tab_id": "",
             "worktree": null},
            {"workspace_id": "w4", "label": "ui-d", "number": 4,
             "agent_status": "idle", "focused": false,
             "pane_count": 0, "tab_count": 0, "active_tab_id": "",
             "worktree": null}
        ],
        "tabs": [
            {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
             "agent_status": "working", "focused": true, "pane_count": 1}
        ],
        "panes": [
            {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": "working", "focused": true, "revision": 1,
             "terminal_id": "term-1", "title": "editor"}
        ],
        "agents": [],
        "layouts": []
    });
    let snap = parse_session_snapshot(&snap_v).unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert("local".to_string(), snap);
    let machines = vec![serde_json::from_value(json!({
        "id": "local", "label": "Local", "kind": "local",
        "enabled": true, "status": "online"
    }))
    .unwrap()];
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

fn mount_with(
    cx: &mut TestAppContext,
    data: FixtureData,
) -> (gpui::Entity<AppView>, &mut gpui::VisualTestContext) {
    cx.add_window_view(|window, cx| AppView::with_model(window, cx, data))
}

fn mount(cx: &mut TestAppContext) -> (gpui::Entity<AppView>, &mut gpui::VisualTestContext) {
    mount_with(cx, fixture())
}

fn bounds_of(vcx: &mut gpui::VisualTestContext, selector: &str) -> gpui::Bounds<Pixels> {
    vcx.debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"))
}

fn center_of(vcx: &mut gpui::VisualTestContext, selector: &str) -> Point<Pixels> {
    bounds_of(vcx, selector).center()
}

/// A point inside `bounds` at the given horizontal/vertical fraction —
/// the TS drag side halves (`rect.left + width/2`, `rect.top +
/// height/2`).
fn fraction_point(
    bounds: gpui::Bounds<Pixels>,
    fx: f32,
    fy: f32,
) -> Point<Pixels> {
    Point {
        x: gpui::px(f32::from(bounds.origin.x) + f32::from(bounds.size.width) * fx),
        y: gpui::px(f32::from(bounds.origin.y) + f32::from(bounds.size.height) * fy),
    }
}

fn midpoint(a: Point<Pixels>, b: Point<Pixels>) -> Point<Pixels> {
    Point {
        x: gpui::px((f32::from(a.x) + f32::from(b.x)) / 2.0),
        y: gpui::px((f32::from(a.y) + f32::from(b.y)) / 2.0),
    }
}

/// Full drag gesture: press at `from`, travel past gpui's ~2px drag
/// threshold, hover-track through `moves`, release at `to`.
///
/// `moves` must contain at least two points: the first move crosses
/// the threshold and *starts* the drag (`cx.active_drag` is only set
/// partway through that event's dispatch, so `on_drag_move` capture
/// listeners cannot observe it); later moves are what register
/// `on_drag_move` hover state / resize deltas.
fn drag_between(
    vcx: &mut gpui::VisualTestContext,
    from: Point<Pixels>,
    moves: &[Point<Pixels>],
    to: Point<Pixels>,
) {
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    redraw(vcx);
    // First move past the threshold starts the drag (ghost mounts).
    vcx.simulate_mouse_move(moves[0], MouseButton::Left, Modifiers::none());
    redraw(vcx);
    for point in &moves[1..] {
        vcx.simulate_mouse_move(*point, MouseButton::Left, Modifiers::none());
        redraw(vcx);
    }
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    redraw(vcx);
}

#[test]
fn tab_pill_drag_reorders_via_tab_move() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    let t1 = bounds_of(vcx, "tab.item.w1:t1");
    let t2 = bounds_of(vcx, "tab.item.w1:t2");
    // Drag t1 onto the RIGHT half of t2 → `insert_index` 2 (pre-removal
    // point after t2), the `TabStrip.tsx` drop math.
    let from = t1.center();
    let to = fraction_point(t2, 0.8, 0.5);
    drag_between(vcx, from, &[midpoint(from, to), to], to);

    let requests = view.read_with(&vcx.cx, |v, _| v.rpc_requests());
    assert!(
        requests.iter().any(|r| r["method"] == "tab.move"
            && r["params"]["tab_id"] == "w1:t1"
            && r["params"]["insert_index"] == 2),
        "expected tab.move insert_index=2, got {requests:?}"
    );
}

#[test]
fn tab_pill_adjacent_drop_is_a_noop() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    let t1 = bounds_of(vcx, "tab.item.w1:t1");
    let t2 = bounds_of(vcx, "tab.item.w1:t2");
    // Drag t1 onto the LEFT half of t2 → insert_index 1 == from+1 →
    // adjacent no-op, no RPC (reorder.ts `moveInsertIndex` → null).
    let from = t1.center();
    let to = fraction_point(t2, 0.2, 0.5);
    drag_between(vcx, from, &[midpoint(from, to), to], to);

    let requests = view.read_with(&vcx.cx, |v, _| v.rpc_requests());
    assert!(
        !requests.iter().any(|r| r["method"] == "tab.move"),
        "adjacent drop must not fire tab.move, got {requests:?}"
    );
}

#[test]
fn workspace_row_drag_reorders_via_workspace_move() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    let w1 = bounds_of(vcx, "workspace.item.local:w1");
    let w2 = bounds_of(vcx, "workspace.item.local:w2");
    // Drag w1 onto the BOTTOM half of w2 → insert_index 2 (append),
    // the `WorkspaceSidebar.tsx` drop math within one machine.
    let from = w1.center();
    let to = fraction_point(w2, 0.5, 0.8);
    drag_between(vcx, from, &[midpoint(from, to), to], to);

    let requests = view.read_with(&vcx.cx, |v, _| v.rpc_requests());
    assert!(
        requests.iter().any(|r| r["method"] == "workspace.move"
            && r["params"]["workspace_id"] == "w1"
            && r["params"]["insert_index"] == 2
            && r["machine"] == "local"),
        "expected workspace.move insert_index=2, got {requests:?}"
    );
}

#[test]
fn workspace_row_drag_moves_worktree_block_via_move_block() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_with(&mut cx, fixture_block());
    redraw(vcx);

    let w1 = bounds_of(vcx, "workspace.item.local:w1");
    let w4 = bounds_of(vcx, "workspace.item.local:w4");
    // Drag w1 onto the TOP half of w4 → the whole repo-k block
    // {w1, w2} lands before w4 (`workspace.move_block`), the
    // `WorkspaceSidebar.tsx` / herdr `mouse.rs` block-drag port
    // (issue #1283).
    let from = w1.center();
    let to = fraction_point(w4, 0.5, 0.2);
    drag_between(vcx, from, &[midpoint(from, to), to], to);

    let requests = view.read_with(&vcx.cx, |v, _| v.rpc_requests());
    assert!(
        requests.iter().any(|r| r["method"] == "workspace.move_block"
            && r["params"]["workspace_ids"] == json!(["w1", "w2"])
            && r["params"]["before_workspace_id"] == "w4"
            && r["machine"] == "local"),
        "expected workspace.move_block [w1,w2] before w4, got {requests:?}"
    );
    assert!(
        !requests.iter().any(|r| r["method"] == "workspace.move"),
        "block drag must not fall back to workspace.move, got {requests:?}"
    );
}

#[test]
fn pane_chrome_drag_swaps_via_pane_swap() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // The drag source is the whole pane frame (issue #887 — the
    // chrome strip is gone, matching the TS `draggable` frame); the
    // drop target is the whole pane body too. Dragging from the
    // frame center exercises the terminal-covered path.
    let p1 = center_of(vcx, "canvas.pane.w1:p1");
    let p2 = center_of(vcx, "canvas.pane.w1:p2");
    drag_between(vcx, p1, &[midpoint(p1, p2), p2], p2);

    let requests = view.read_with(&vcx.cx, |v, _| v.rpc_requests());
    assert!(
        requests.iter().any(|r| r["method"] == "pane.swap"
            && r["params"]["source_pane_id"] == "w1:p1"
            && r["params"]["target_pane_id"] == "w1:p2"),
        "expected pane.swap p1→p2, got {requests:?}"
    );
}

#[test]
fn sidebar_rail_drag_resizes_width() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    let before = view.read_with(&vcx.cx, |v, _| v.sidebar_width());
    assert_eq!(before, 256.0);

    let rail = bounds_of(vcx, "shell.sidebar-rail");
    let from = rail.center();
    // The drag anchors (`start_x`) at the FIRST move's position — the
    // threshold-crossing move — so the width delta is measured from
    // `mid`, not `from`: 256 + (to.x - mid.x) = 256 + 30 = 286.
    let mid = Point {
        x: from.x + gpui::px(10.0),
        y: from.y,
    };
    let to = Point {
        x: from.x + gpui::px(40.0),
        y: from.y,
    };
    drag_between(vcx, from, &[mid, to], to);

    let after = view.read_with(&vcx.cx, |v, _| v.sidebar_width());
    assert!(
        (after - 286.0).abs() < 0.5,
        "rail drag +30px past the anchor should yield ~286, got {after}"
    );
}
