//! Narrow-viewport sidebar sheet tests (issue #864): below
//! `SIDEBAR_MOBILE_MAX_WIDTH` (767px, the TS `max-width: 767px`
//! `SIDEBAR_MOBILE_QUERY`) the docked sidebar leaves the layout and the
//! `openMobile` sheet overlay takes over — `ui/sheet.tsx`
//! `SheetPopup side="left"` parity.
//!
//! Disappearance is asserted through the `*_for_test` state hooks:
//! `debug_bounds` entries linger after an element unmounts.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::json;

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

fn click(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let bounds = vcx
        .debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    let center = bounds.center();
    vcx.simulate_click(Point { x: center.x, y: center.y }, Modifiers::none());
    vcx.run_until_parked();
    redraw(vcx);
}

#[test]
fn narrow_viewport_moves_sidebar_into_sheet() {
    let mut cx = TestAppContext::single();
    let (view, mut vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(&mut vcx);

    // Desktop default: docked sidebar + resize rail, no sheet.
    view.read_with(&vcx.cx, |v, _| assert!(v.sidebar_docked_for_test()));
    assert!(vcx.debug_bounds(sel("sidebar.sheet")).is_none());

    // 680px — under the 767px `SIDEBAR_MOBILE_QUERY`.
    vcx.simulate_resize(gpui::size(gpui::px(680.0), gpui::px(800.0)));
    redraw(&mut vcx);

    // The docked column and its resize rail leave the layout; the
    // sheet stays closed until toggled (`openMobile` defaults false).
    // The canvas still mounts full-width underneath.
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.sidebar_docked_for_test());
        assert!(!v.sidebar_open_mobile_for_test());
        assert!(v.sidebar_open_for_test());
    });
    assert!(vcx.debug_bounds(sel("shell.canvas")).is_some());
    assert!(vcx.debug_bounds(sel("nav.sidebar-toggle")).is_some());

    // Topbar toggle opens the sheet — backdrop + panel + close button.
    click(&mut vcx, "nav.sidebar-toggle");
    view.read_with(&vcx.cx, |v, _| assert!(v.sidebar_open_mobile_for_test()));
    assert!(vcx.debug_bounds(sel("sidebar.sheet")).is_some());
    assert!(vcx.debug_bounds(sel("sidebar.sheet.backdrop")).is_some());
    assert!(vcx.debug_bounds(sel("sidebar.sheet.close")).is_some());
    // Sheet content reuses the sidebar body.
    assert!(vcx.debug_bounds(sel("workspace.item.local:w1")).is_some());

    // Backdrop press closes (`SheetBackdrop` click → onOpenChange).
    // Press well right of the 288px sheet panel — the topbar toggle is
    // unreachable while the modal sheet covers it, matching the TS
    // dialog semantics.
    let backdrop = vcx
        .debug_bounds(sel("sidebar.sheet.backdrop"))
        .expect("backdrop bounds");
    vcx.simulate_click(
        Point {
            x: backdrop.origin.x + backdrop.size.width - gpui::px(40.0),
            y: backdrop.origin.y + gpui::px(400.0),
        },
        Modifiers::none(),
    );
    vcx.run_until_parked();
    redraw(&mut vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.sidebar_open_mobile_for_test()));

    // Reopen and close via the sheet's own X (`SheetPrimitive.Close`).
    click(&mut vcx, "nav.sidebar-toggle");
    view.read_with(&vcx.cx, |v, _| assert!(v.sidebar_open_mobile_for_test()));
    click(&mut vcx, "sidebar.sheet.close");
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.sidebar_open_mobile_for_test());
        // Mobile toggles never moved the persisted desktop flag.
        assert!(v.sidebar_open_for_test());
    });

    // Widening back restores the dock — `openMobile` is independent
    // state, so the desktop `open` flag still governs the layout.
    vcx.simulate_resize(gpui::size(gpui::px(1024.0), gpui::px(800.0)));
    redraw(&mut vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.sidebar_docked_for_test());
        assert!(!v.sidebar_open_mobile_for_test());
    });
}
