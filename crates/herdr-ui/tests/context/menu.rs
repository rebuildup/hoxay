//! Headless interaction tests for the right-click context menus
//! (issue #748): real `TestAppContext` mouse-down/click dispatch
//! against `AppView` over fixture data — `simulate_mouse_down` with
//! `MouseButton::Right` is the DOM `contextmenu` analogue, and menu
//! rows are clicked like palette rows. Mutating dispatch is asserted
//! through `AppView::rpc_requests` / `AppView::client_frames` — the
//! fixture recording contract from issue #745.

use std::collections::HashMap;

use gpui::{Modifiers, MouseButton, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::json;

fn sel(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

/// Two machines so the sidebar renders group headers (`multi_machine`);
/// `box` is an offline ssh endpoint — its menu leads with Connect.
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
             "agent_status": "working", "focused": true, "pane_count": 1},
            {"tab_id": "w1:t2", "workspace_id": "w1", "label": "", "number": 2,
             "agent_status": null, "focused": false, "pane_count": 1},
            {"tab_id": "w2:t1", "workspace_id": "w2", "label": "", "number": 1,
             "agent_status": "idle", "focused": true, "pane_count": 1}
        ],
        "panes": [
            {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": "working", "focused": true, "revision": 1,
             "terminal_id": "term-1", "title": "editor"},
            {"pane_id": "w1:p2", "tab_id": "w1:t2", "workspace_id": "w1",
             "agent_status": null, "focused": false, "revision": 1,
             "terminal_id": "term-3"},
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
    let machines = vec![
        serde_json::from_value(json!({
            "id": "local", "label": "Local", "kind": "local",
            "enabled": true, "status": "online"
        }))
        .unwrap(),
        serde_json::from_value(json!({
            "id": "box", "label": "Box", "kind": "ssh",
            "enabled": true, "status": "offline"
        }))
        .unwrap(),
    ];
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

fn mount(cx: &mut TestAppContext) -> (gpui::Entity<AppView>, &mut gpui::VisualTestContext) {
    cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()))
}

fn center_of(vcx: &mut gpui::VisualTestContext, selector: &str) -> Point<gpui::Pixels> {
    vcx.debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"))
        .center()
}

/// The DOM `contextmenu` analogue — right mouse-down at the element's
/// center.
fn right_click_selector(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let pos = center_of(vcx, selector);
    vcx.simulate_mouse_down(pos, MouseButton::Right, Modifiers::none());
    redraw(vcx);
}

fn click_selector(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let pos = center_of(vcx, selector);
    vcx.simulate_click(pos, Modifiers::none());
    redraw(vcx);
}

#[test]
fn workspace_row_menu_opens_and_rename_dispatches() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    right_click_selector(vcx, "workspace.item.local:w2");

    view.read_with(&vcx.cx, |v, _| {
        assert!(v.context_menu_open());
        // `WorkspaceRow.tsx` order: Focus / Rename… / New workspace
        // here / Copy workspace ID / separator / Close.
        assert_eq!(
            v.context_menu_item_ids(),
            vec![
                "ws.focus",
                "ws.rename",
                "ws.new-workspace",
                "ws.copy-id",
                "",
                "ws.close"
            ]
        );
    });
    assert!(vcx.debug_bounds(sel("contextmenu.panel")).is_some());
    assert!(vcx.debug_bounds(sel("contextmenu.item.ws.close")).is_some());

    // "Rename…" opens the shared rename dialog for the workspace.
    click_selector(vcx, "contextmenu.item.ws.rename");
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.context_menu_open());
        assert_eq!(v.dialog_kind(), Some("rename"));
    });
}

#[test]
fn workspace_focus_item_selects_workspace() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Content starts on the herdr-focused workspace w1.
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

    right_click_selector(vcx, "workspace.item.local:w2");
    click_selector(vcx, "contextmenu.item.ws.focus");

    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.context_menu_open());
        assert_eq!(
            v.shell_model()
                .content
                .as_ref()
                .unwrap()
                .workspace_id
                .as_deref(),
            Some("w2")
        );
        assert_eq!(v.shell_model().selected_workspace.as_deref(), Some("w2"));
    });
}

#[test]
fn tab_menu_edges_and_move_dispatch() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // w1 has two tabs; t1 is first+selected, t2 is last.
    right_click_selector(vcx, "tab.item.w1:t1");
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.context_menu_item_ids(),
            vec![
                "tab.focus",
                "tab.rename",
                "tab.move-left",
                "tab.move-right",
                "",
                "tab.close"
            ]
        );
    });

    // First tab: Focus tab + Move left disabled (TS guards), Move
    // right enabled with the pre-removal insert_index (index+2 = 2).
    // Disabled rows still render — assert via item model: the ids list
    // doesn't carry flags, so exercise the enabled one.
    click_selector(vcx, "contextmenu.item.tab.move-right");
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.context_menu_open());
        let frames = v.rpc_requests();
        assert!(
            frames.iter().any(|f| f["method"] == "tab.move"
                && f["params"]["tab_id"] == "w1:t1"
                && f["params"]["insert_index"] == 2),
            "expected tab.move rpc, got {frames:?}"
        );
    });

    // Last tab: Move right disabled — but "Close tab" still dispatches.
    right_click_selector(vcx, "tab.item.w1:t2");
    click_selector(vcx, "contextmenu.item.tab.close");
    view.read_with(&vcx.cx, |v, _| {
        let frames = v.rpc_requests();
        assert!(
            frames.iter().any(|f| f["method"] == "tab.close"
                && f["params"]["tab_id"] == "w1:t2"),
            "expected tab.close rpc, got {frames:?}"
        );
    });
}

#[test]
fn tab_menu_disabled_row_is_inert() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // "Focus tab" is disabled on the selected tab (TS `disabled={selected}`).
    // The ui-kit row suppresses activation: the menu stays open and no
    // `tab.focus` frame is recorded.
    right_click_selector(vcx, "tab.item.w1:t1");
    click_selector(vcx, "contextmenu.item.tab.focus");
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.context_menu_open(), "disabled row must not activate");
        assert!(
            !v.rpc_requests()
                .iter()
                .any(|f| f["method"] == "tab.focus"),
            "disabled Focus tab must not dispatch"
        );
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
}

#[test]
fn machine_menu_connect_and_new_workspace() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Offline ssh machine: Connect + New workspace here (local would
    // offer only the latter — it cannot disconnect).
    right_click_selector(vcx, "machine.item.box");
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.context_menu_item_ids(),
            vec!["machine.connect", "machine.new-workspace"]
        );
    });
    click_selector(vcx, "contextmenu.item.machine.connect");
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.context_menu_open());
        let frames = v.client_frames();
        assert!(
            frames.iter().any(|f| f["type"] == "machine_connect" && f["machine"] == "box"),
            "expected machine_connect frame, got {frames:?}"
        );
    });

    // Local machine header: no connect/disconnect item.
    right_click_selector(vcx, "machine.item.local");
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.context_menu_item_ids(), vec!["machine.new-workspace"]);
    });
    click_selector(vcx, "contextmenu.item.machine.new-workspace");
    view.read_with(&vcx.cx, |v, _| {
        let frames = v.rpc_requests();
        assert!(
            frames.iter().any(|f| f["method"] == "workspace.create"
                && f["machine"] == "local"
                && f["params"]["focus"] == true),
            "expected workspace.create rpc, got {frames:?}"
        );
    });
}

#[test]
fn menu_closes_on_escape_and_outside_press() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    right_click_selector(vcx, "workspace.item.local:w1");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(v.context_menu_open()));

    // Escape closes (menu owns focus — its key handler runs).
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.context_menu_open()));

    // Outside press closes: right-click again, then left-click the
    // canvas center (outside the panel bounds).
    right_click_selector(vcx, "workspace.item.local:w1");
    view.read_with(&vcx.cx, |v, _| assert!(v.context_menu_open()));
    let canvas = center_of(vcx, "shell.canvas");
    vcx.simulate_click(canvas, Modifiers::none());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.context_menu_open()));
}

/* ---------------- agent row menu + inbox organize (issue #808) -------- */

/// The two-machine fixture plus one focused working agent on `local` —
/// collapsed shelves keep only the route-selected row, so `focused`
/// keeps `w1:p1` rendered.
fn fixture_with_agent() -> FixtureData {
    let mut data = fixture();
    data.snapshots.get_mut("local").unwrap().agents = Some(vec![
        serde_json::from_value(json!({
            "pane_id": "w1:p1", "workspace_id": "w1", "tab_id": "w1:t1",
            "name": "gamma-agent", "agent": "claude",
            "agent_status": "working", "state_change_seq": 3,
            "focused": true
        }))
        .unwrap(),
    ]);
    data
}

fn mount_data(
    cx: &mut TestAppContext,
    data: FixtureData,
) -> (gpui::Entity<AppView>, &mut gpui::VisualTestContext) {
    cx.add_window_view(|window, cx| AppView::with_model(window, cx, data))
}

/// Ids of recorded plugin frames matching `pred` — the fixture records
/// every `plugin_list`/`plugin_call` the view issues.
fn plugin_frame_ids(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    pred: impl Fn(&serde_json::Value) -> bool,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| pred(f))
            .filter_map(|f| f.get("id").and_then(|i| i.as_str()).map(str::to_string))
            .collect()
    })
}

fn inject_dialog(
    view: &gpui::Entity<AppView>,
    vcx: &mut gpui::VisualTestContext,
    id: &str,
    result: serde_json::Value,
) {
    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.inject_dialog_result(id, true, Some(result), None, cx);
        });
    });
    redraw(vcx);
}

/// Answer every pending `plugin_list` discovery frame with a list
/// carrying only the inbox plugin — other surfaces find their plugin
/// absent and stop at the boundary, leaving the inbox chain as the
/// only live caller.
fn respond_plugin_lists(
    view: &gpui::Entity<AppView>,
    vcx: &mut gpui::VisualTestContext,
) {
    let ids = plugin_frame_ids(view, vcx, |f| f["type"] == "plugin_list");
    for id in ids {
        inject_dialog(
            view,
            vcx,
            &id,
            json!({"plugins": [{
                "plugin_id": "rebuildup.inbox", "name": "Inbox",
                "version": "1.0.0", "enabled": true,
                "plugin_root": "/plugins/inbox"
            }]}),
        );
    }
}

/// Drive the inbox refresh chain to `ready` — `plugin_list` →
/// `capability` → `list` — answering each correlated frame. `items`
/// is the `list` payload's organize projection.
fn drive_inbox_ready(
    view: &gpui::Entity<AppView>,
    vcx: &mut gpui::VisualTestContext,
    items: serde_json::Value,
) {
    respond_plugin_lists(view, vcx);
    let ids = plugin_frame_ids(view, vcx, |f| f["command"] == "capability");
    for id in ids {
        inject_dialog(
            view,
            vcx,
            &id,
            json!({
                "contract": "herdr-plugins.inbox/1",
                "version": "1.0.0",
                "commands": ["list", "settle", "snooze", "restore"]
            }),
        );
    }
    let ids = plugin_frame_ids(view, vcx, |f| f["command"] == "list");
    for id in ids {
        inject_dialog(view, vcx, &id, json!({"items": items}));
    }
}

#[test]
fn agent_row_menu_shows_unavailable_gate_before_refresh() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);

    right_click_selector(vcx, "agent.item.local:w1:p1");
    view.read_with(&vcx.cx, |v, _| {
        let ids = v.context_menu_item_ids();
        assert!(ids.contains(&"agent.focus".to_string()), "{ids:?}");
        assert!(ids.contains(&"agent.details".to_string()), "{ids:?}");
        assert!(ids.contains(&"agent.copy_pane_id".to_string()), "{ids:?}");
        // Inbox still loading → the disabled reason row, never silent.
        assert!(ids.contains(&"agent.organize.unavailable".to_string()), "{ids:?}");
        assert!(!ids.iter().any(|i| i.starts_with("agent.organize.settle")), "{ids:?}");
    });
}

#[test]
fn agent_row_menu_offers_organize_when_inbox_ready() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    drive_inbox_ready(&view, vcx, json!([]));

    right_click_selector(vcx, "agent.item.local:w1:p1");
    view.read_with(&vcx.cx, |v, _| {
        let ids = v.context_menu_item_ids();
        assert!(ids.contains(&"agent.organize.settle".to_string()), "{ids:?}");
        for preset in ["agent.organize.snooze.1h", "agent.organize.snooze.1d", "agent.organize.snooze.1w"] {
            assert!(ids.iter().any(|i| i == preset), "missing {preset} in {ids:?}");
        }
        // A natural-section row offers no Restore.
        assert!(!ids.iter().any(|i| i == "agent.organize.restore"), "{ids:?}");
    });
}

#[test]
fn settled_agent_moves_shelf_and_menu_offers_restore() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    drive_inbox_ready(
        &view,
        vcx,
        json!([{"pane_id": "w1:p1", "organize": {"kind": "settled"}}]),
    );
    redraw(vcx);

    // The organize overlay re-shelves the row — assert the resolved
    // model state (`debug_bounds` accumulates stale entries).
    view.read_with(&vcx.cx, |v, _| {
        let settled = v
            .agent_shelf_state(state_projections::AgentSection::Settled)
            .expect("expected a settled shelf");
        assert_eq!(settled.3, vec!["w1:p1".to_string()]);
        assert!(
            v.agent_shelf_state(state_projections::AgentSection::Working)
                .is_none(),
            "working shelf should be empty after the move"
        );
    });
    // The focused row stays visible inside the collapsed Settled
    // shelf, so the context-menu trigger still resolves.
    assert!(vcx.debug_bounds(sel("agent.item.local:w1:p1")).is_some());

    right_click_selector(vcx, "agent.item.local:w1:p1");
    view.read_with(&vcx.cx, |v, _| {
        let ids = v.context_menu_item_ids();
        assert!(ids.contains(&"agent.organize.restore".to_string()), "{ids:?}");
        assert!(ids.contains(&"agent.organize.settle".to_string()), "{ids:?}");
        // Settled rows cannot be re-snoozed (TS `shelf !== "settled"`).
        assert!(!ids.iter().any(|i| i.contains("snooze")), "{ids:?}");
    });
}

#[test]
fn organize_settle_issues_plugin_call_with_pane_arg() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    drive_inbox_ready(&view, vcx, json!([]));

    right_click_selector(vcx, "agent.item.local:w1:p1");
    click_selector(vcx, "contextmenu.item.agent.organize.settle");

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.plugin_requests();
        assert!(
            frames.iter().any(|f| f["type"] == "plugin_call"
                && f["plugin"] == "rebuildup.inbox"
                && f["command"] == "settle"
                && f["args"] == json!(["w1:p1"])),
            "expected settle plugin_call, got {frames:?}"
        );
    });
}

/* ------------------- pane menus (issue #863) --------------------------- */

#[test]
fn pane_right_click_shows_workspacecanvas_menu() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    right_click_selector(vcx, "canvas.pane.w1:p1");
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.context_menu_open());
        // `WorkspaceCanvas.tsx` `ContextMenuContent` — the small
        // right-click set, NOT the ⋯ overflow list it used to show.
        assert_eq!(
            v.context_menu_item_ids(),
            vec![
                "pane.rc-focus",
                "pane.rc-split-right",
                "pane.rc-split-down",
                "",
                "pane.rc-zoom",
                "pane.rc-right-click",
                "pane.rc-details",
                "pane.rc-copy",
                "pane.rc-edit-scrollback",
                "",
                "pane.rc-clear",
                "pane.rc-close",
            ]
        );
    });

    // Split right dispatches `pane.split` with the TS payload.
    click_selector(vcx, "contextmenu.item.pane.rc-split-right");
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.context_menu_open());
        let frames = v.rpc_requests();
        assert!(
            frames.iter().any(|f| f["method"] == "pane.split"
                && f["params"]["direction"] == "right"
                && f["params"]["target_pane_id"] == "w1:p1"
                && f["params"]["focus"] == true),
            "expected pane.split rpc, got {frames:?}"
        );
    });

    // Copy output… opens the pane-copy dialog for the clicked pane.
    right_click_selector(vcx, "canvas.pane.w1:p1");
    click_selector(vcx, "contextmenu.item.pane.rc-copy");
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("pane-copy"));
    });

    // Clear pane dispatches `pane.clear` for the clicked pane (#1285).
    right_click_selector(vcx, "canvas.pane.w1:p1");
    click_selector(vcx, "contextmenu.item.pane.rc-clear");
    view.read_with(&vcx.cx, |v, _| {
        let frames = v.rpc_requests();
        assert!(
            frames.iter().any(|f| f["method"] == "pane.clear"
                && f["params"]["pane_id"] == "w1:p1"),
            "expected pane.clear rpc, got {frames:?}"
        );
    });

    // Edit scrollback focuses the clicked pane, then issues
    // `pane.edit_scrollback` (issue #1280 — the server only opens the
    // editor for the focused pane).
    right_click_selector(vcx, "canvas.pane.w1:p1");
    click_selector(vcx, "contextmenu.item.pane.rc-edit-scrollback");
    view.read_with(&vcx.cx, |v, _| {
        let frames = v.rpc_requests();
        let focus = frames
            .iter()
            .position(|f| f["method"] == "pane.focus"
                && f["params"]["pane_id"] == "w1:p1");
        let edit = frames
            .iter()
            .position(|f| f["method"] == "pane.edit_scrollback"
                && f["params"]["pane_id"] == "w1:p1");
        assert!(
            matches!((focus, edit), (Some(f), Some(e)) if f < e),
            "expected pane.focus before pane.edit_scrollback, got {frames:?}"
        );
    });

    // Right-click passthrough toggle (issue #1282): the item sends
    // `pane.input.set` with the absolute `right_click` target and the
    // client-tracked label flips on the next open.
    right_click_selector(vcx, "canvas.pane.w1:p1");
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.context_menu_item_labels()[5],
            "Send right-clicks to pane"
        );
    });
    click_selector(vcx, "contextmenu.item.pane.rc-right-click");
    view.read_with(&vcx.cx, |v, _| {
        let frames = v.rpc_requests();
        assert!(
            frames.iter().any(|f| f["method"] == "pane.input.set"
                && f["params"]["pane_id"] == "w1:p1"
                && f["params"]["right_click"] == "pane"),
            "expected pane.input.set right_click=pane, got {frames:?}"
        );
    });
    right_click_selector(vcx, "canvas.pane.w1:p1");
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.context_menu_item_labels()[5],
            "Use Herdr right-click menu"
        );
    });
    click_selector(vcx, "contextmenu.item.pane.rc-right-click");
    view.read_with(&vcx.cx, |v, _| {
        let frames = v.rpc_requests();
        assert!(
            frames.iter().any(|f| f["method"] == "pane.input.set"
                && f["params"]["pane_id"] == "w1:p1"
                && f["params"]["right_click"] == "herdr"),
            "expected pane.input.set right_click=herdr, got {frames:?}"
        );
    });
}

#[test]
fn topbar_ellipsis_still_shows_overflow_menu() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    click_selector(vcx, "topbar.pane-menu");
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.context_menu_open());
        let ids = v.context_menu_item_ids();
        // `WorkspaceHeader.tsx` `DropdownMenuContent` — pane ops, the
        // right-panel surface rows, and Close tab.
        for expected in [
            "pane.split-right",
            "pane.swap",
            "pane.focus-next",
            "pane.zoom",
            "pane.clear",
            "pane.details",
            "panel.git",
            "panel.mcp",
            "tab.close",
        ] {
            assert!(ids.iter().any(|i| i == expected), "missing {expected} in {ids:?}");
        }
        // The right-click-only rows must not leak into the ⋯ menu.
        assert!(!ids.iter().any(|i| i.starts_with("pane.rc-")), "{ids:?}");
    });
}
