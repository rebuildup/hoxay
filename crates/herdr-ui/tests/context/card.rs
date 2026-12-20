//! Headless tests for the pinned pane context card (issue #808) —
//! the `PaneContextCard.tsx` port: per-scope open state, the
//! plugin-backed slice fetches (`useContextCardData`'s gate chain),
//! section rendering, density/placement and the items-visibility
//! checklist. Same `TestAppContext` fixture pattern as
//! `tests/dialogs.rs`; fixture mounts record `plugin_call` frames in
//! `plugin_requests` and answers via `inject_dialog_result`.

use std::collections::HashMap;

use gpui::{Modifiers, MouseButton, Point, TestAppContext};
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

fn right_click_selector(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let bounds = vcx
        .debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    vcx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
}

fn open_card(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    click_selector(vcx, "topbar.context-card");
    redraw(vcx);
    let _ = view;
}

/// The `plugin_call` frame ids issued so far for one plugin+command —
/// the card's slices all ride `dialog_plugin_call`, so they land in
/// `plugin_requests` like every other dialog surface.
fn call_ids(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext, plugin: &str, command: &str) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(Value::as_str) == Some(plugin)
                    && f.get("command").and_then(Value::as_str) == Some(command)
            })
            .filter_map(|f| f.get("id").and_then(Value::as_str).map(str::to_string))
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

fn git_status_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.git/v1",
        "pane_id": "w1:p1",
        "repo": {"root": "/repo", "git_dir": "/repo/.git", "git_common_dir": "/repo/.git", "bare": false},
        "branch": {"name": "main", "detached": false, "upstream": "origin/main", "ahead": 1, "behind": 0},
        "changes": {"staged": 0, "unstaged": 2, "untracked": 1, "conflicted": 0},
        "warnings": [],
    })
}

#[test]
fn card_hidden_until_topbar_toggle() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    assert!(vcx.debug_bounds(sel("shell.context-card")).is_none());
    open_card(&view, vcx);
    assert!(vcx.debug_bounds(sel("shell.context-card")).is_some());
    // Workspace + Actions always render for a live focused pane.
    assert!(vcx.debug_bounds(sel("cc.section.workspace")).is_some());
    assert!(vcx.debug_bounds(sel("cc.section.actions")).is_some());
    assert!(vcx.debug_bounds(sel("cc.act.details")).is_some());
    assert!(vcx.debug_bounds(sel("cc.act.copy-pane")).is_some());

    // Toggle again closes — `debug_bounds` keeps stale entries after
    // unmount, so the close assertion reads the persisted flag.
    click_selector(vcx, "topbar.context-card");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.context_card_open_for_test()));
}

#[test]
fn card_escape_closes_current_scope() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_card(&view, vcx);
    assert!(vcx.debug_bounds(sel("shell.context-card")).is_some());

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.context_card_open_for_test()));
}

#[test]
fn card_open_issues_slice_fetches() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    // Baseline: no card fetches before the card opens.
    assert!(call_ids(&view, vcx, "rebuildup.git", "status").is_empty());

    open_card(&view, vcx);
    // `useGitStatus` + the pr slice ride the card's own TTL cache.
    assert_eq!(call_ids(&view, vcx, "rebuildup.git", "status").len(), 1);
    assert_eq!(call_ids(&view, vcx, "rebuildup.git", "pr").len(), 1);
    // Store-backed refreshes kick the same chains the dialogs use.
    assert!(!call_ids(&view, vcx, "rebuildup.projects", "list").is_empty()
        || !call_ids(&view, vcx, "rebuildup.conversations", "list").is_empty()
        || !call_ids(&view, vcx, "rebuildup.usage", "quota").is_empty()
        || !call_ids(&view, vcx, "rebuildup.automations", "list").is_empty());
}

#[test]
fn card_git_status_result_renders_version_control() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_card(&view, vcx);
    // Git is still loading → no section yet.
    assert!(vcx.debug_bounds(sel("cc.section.version-control")).is_none());

    let status_ids = call_ids(&view, vcx, "rebuildup.git", "status");
    inject_dialog(&view, vcx, &status_ids[0], git_status_result());
    redraw(vcx);

    assert!(vcx.debug_bounds(sel("cc.section.version-control")).is_some());
    assert!(vcx.debug_bounds(sel("cc.git.open")).is_some());
    // repo_root now resolves → the checkpoints slice fetch fires.
    assert!(!call_ids(&view, vcx, "rebuildup.checkpoints", "list").is_empty());
}

#[test]
fn card_items_checklist_hides_and_restores_workspace() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_card(&view, vcx);
    assert!(vcx.debug_bounds(sel("cc.section.workspace")).is_some());

    // Right-click opens the items checklist (the TS context-menu path).
    right_click_selector(vcx, "shell.context-card");
    assert!(vcx.debug_bounds(sel("cc.item.workspace")).is_some());
    assert!(vcx.debug_bounds(sel("cc.item.usage")).is_some());

    click_selector(vcx, "cc.item.workspace");
    redraw(vcx);
    // The section unmounts — stale `debug_bounds` can't prove it, so
    // assert the resolved visibility flag flipped instead.
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.context_card_item_visible_for_test("workspace"));
        assert!(v.context_card_item_visible_for_test("git"));
    });
    // Actions still render — the card is never empty.
    assert!(vcx.debug_bounds(sel("cc.section.actions")).is_some());

    // Re-enable through the same checklist — it stays open after the
    // first toggle, so no second right-click.
    click_selector(vcx, "cc.item.workspace");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.context_card_item_visible_for_test("workspace"));
    });
}
