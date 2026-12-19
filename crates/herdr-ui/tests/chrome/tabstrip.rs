//! Tab-strip + workspace-row chrome affordances (issue #745, updated
//! for #859): the hover-revealed per-tab close ×, the trailing "+"
//! new-tab button and workspace close via the context menu — the GPUI
//! counterparts of the TS `TabStrip.tsx` close button /
//! `HeaderIconButton` and the `WorkspaceRow.tsx` context-menu close
//! item (the persistent workspace-row × was removed for parity).
//!
//! Fixture mounts record every `bridge_rpc` in
//! `FixtureData::rpc_requests`, so the tests assert the exact wire
//! params (`tab.close`, `tab.create`, `workspace.close`) without a
//! live bridge.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::{json, Value};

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

/// `fixture()` with w2's workspace-level agent_status "blocked" —
/// feeds the footer attention aggregate (issue #859).
fn fixture_blocked() -> FixtureData {
    let mut f = fixture();
    // The parsed snapshot is immutable; rebuild through the same JSON
    // path with the status flipped instead of mutating internals.
    let snap_v = json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {"workspace_id": "w1", "label": "ui-a", "number": 1,
             "agent_status": "working", "focused": true,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w1:t1",
             "worktree": null},
            {"workspace_id": "w2", "label": "ui-b", "number": 2,
             "agent_status": "blocked", "focused": false,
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
    f.snapshots.insert("local".to_string(), snap);
    f
}

fn redraw(vcx: &mut gpui::VisualTestContext) {
    let _ = vcx.cx.refresh();
    vcx.run_until_parked();
}

fn mount(cx: &mut TestAppContext) -> (gpui::Entity<AppView>, &mut gpui::VisualTestContext) {
    cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()))
}

fn click_selector(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let bounds = vcx
        .debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    let center = bounds.center();
    vcx.simulate_click(
        Point {
            x: center.x,
            y: center.y,
        },
        Modifiers::none(),
    );
    vcx.run_until_parked();
}

/// The DOM `contextmenu` analogue — right mouse-down at the element's
/// center (same helper as tests/context_menu.rs).
fn right_click_selector(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let bounds = vcx
        .debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    let center = bounds.center();
    vcx.simulate_mouse_down(
        Point {
            x: center.x,
            y: center.y,
        },
        gpui::MouseButton::Right,
        Modifiers::none(),
    );
    vcx.run_until_parked();
}

fn rpc_requests(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> Vec<Value> {
    view.read_with(&vcx.cx, |v, _| v.rpc_requests())
}

#[test]
fn tab_close_button_issues_tab_close() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // The shown workspace's tab strip carries one pill (`w1:t1`); the
    // other workspace's tab must not leak a close affordance.
    assert!(vcx.debug_bounds(sel("tab.close.w1:t1")).is_some());
    assert!(vcx.debug_bounds(sel("tab.close.w2:t1")).is_none());

    click_selector(vcx, "tab.close.w1:t1");
    redraw(vcx);

    let requests = rpc_requests(&view, vcx);
    assert!(
        requests.iter().any(|f| {
            f.get("method").and_then(Value::as_str) == Some("tab.close")
                && f.pointer("/params/tab_id").and_then(Value::as_str) == Some("w1:t1")
                && f.get("machine").and_then(Value::as_str) == Some("local")
        }),
        "expected a tab.close rpc for w1:t1, got {requests:?}"
    );
    // Exactly one request — the pill's focus click must not double-fire.
    assert_eq!(requests.len(), 1);
}

#[test]
fn tab_new_button_issues_tab_create() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    assert!(vcx.debug_bounds(sel("tab.new")).is_some());
    click_selector(vcx, "tab.new");
    redraw(vcx);

    let requests = rpc_requests(&view, vcx);
    assert!(
        requests.iter().any(|f| {
            f.get("method").and_then(Value::as_str) == Some("tab.create")
                && f.pointer("/params/workspace_id").and_then(Value::as_str) == Some("w1")
                && f.pointer("/params/focus").and_then(Value::as_bool) == Some(true)
        }),
        "expected a tab.create rpc for w1, got {requests:?}"
    );
}

#[test]
fn workspace_close_via_context_menu_issues_workspace_close() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Issue #859 removed the persistent × — close lives on the
    // workspace context menu like `WorkspaceRow.tsx`. "Confirm before
    // closing workspace" defaults off → Close routes straight to
    // `workspace.close` (the confirm-dialog path is covered by
    // `confirm_close_workspace_dialog_flow` in surfaces.rs).
    right_click_selector(vcx, "workspace.item.local:w2");
    click_selector(vcx, "contextmenu.item.ws.close");
    redraw(vcx);

    let requests = rpc_requests(&view, vcx);
    assert!(
        requests.iter().any(|f| {
            f.get("method").and_then(Value::as_str) == Some("workspace.close")
                && f.pointer("/params/workspace_id").and_then(Value::as_str) == Some("w2")
        }),
        "expected a workspace.close rpc for w2, got {requests:?}"
    );
    // The row's select_workspace click must not have fired either —
    // selection is local state, so assert the rpc count stayed at one.
    assert_eq!(requests.len(), 1);
}

#[test]
fn footer_attention_jumps_to_blocked_workspace() {
    // Issue #859: `SidebarChromeFooter`'s AttentionUtilityItem — the
    // blocked-workspace aggregate jumps to the first blocked row.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture_blocked()));
    redraw(vcx);

    assert!(vcx.debug_bounds(sel("sidebar.footer.attention")).is_some());
    assert!(vcx.debug_bounds(sel("nav.settings")).is_some());

    click_selector(vcx, "sidebar.footer.attention");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.shell_model()
                .content
                .as_ref()
                .unwrap()
                .workspace_id
                .as_deref(),
            Some("w2")
        );
    });
}

#[test]
fn footer_settings_opens_settings_modal() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // No blocked workspaces in the base fixture → attention hidden,
    // settings shortcut still present (`data-ui-nav="settings"`).
    assert!(vcx.debug_bounds(sel("sidebar.footer.attention")).is_none());
    click_selector(vcx, "nav.settings");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| assert!(v.settings_open()));
}

/* ---------------- issue #435: focus handoff ------------------------ */

#[test]
fn tab_click_hands_window_focus_to_pane_terminal() {
    // Issue #435: the TS tab pill pairs `tab.focus` with
    // `requestFocusHandoff`; the GPUI pill arms the deferred pass and
    // the render resolves it onto the herdr-focused pane's terminal.
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            assert!(!v.terminal_focused(window, cx));
        });
    });

    // Re-clicking the already-selected tab still hands focus back —
    // `tab.focus` is a no-op and pushes no snapshot, so the handoff
    // resolves against the current one.
    click_selector(vcx, "tab.item.w1:t1");
    redraw(vcx);

    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            assert!(
                v.terminal_focused(window, cx),
                "tab click must move window focus to the pane terminal"
            );
            assert!(!v.pending_refocus(), "handoff should resolve");
        });
    });
}

#[test]
fn workspace_row_click_hands_window_focus_to_pane_terminal() {
    // Same handoff for the sidebar workspace row (TS
    // `WorkspaceRow` `requestFocusHandoff` + `selectWorkspace`).
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    click_selector(vcx, "workspace.item.local:w1");
    redraw(vcx);

    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            assert!(
                v.terminal_focused(window, cx),
                "workspace click must move window focus to the pane terminal"
            );
            assert!(!v.pending_refocus(), "handoff should resolve");
        });
    });
}
