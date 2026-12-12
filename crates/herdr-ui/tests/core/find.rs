//! In-pane find bar tests (issue #750): the `PaneTerminal.tsx`
//! search overlay ported to the GPUI shell — Cmd+F (macOS) /
//! Ctrl+Shift+F chord opens a per-pane bar over the focused terminal,
//! the query re-runs the engine search (screen + scrollback) on every
//! edit, Enter/Shift+Enter and the ↑/↓ buttons step matches, Esc/×
//! closes and clears highlights.
//!
//! Real `TestAppContext` keystroke/click dispatch against `AppView`
//! over fixture data — the same pattern `tests/pane_terminal.rs` uses.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::{json, Value};

fn sel(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

/// The platform-primary find chord — both predicate halves work on
/// every OS (`shortcuts::find_chord` is platform-agnostic like the TS
/// DOM check), so the hint chord is enough to drive the tests.
fn find_chord() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-f"
    } else {
        "ctrl-shift-f"
    }
}

fn pane_json(pane_id: &str, tab: &str, ws: &str, focused: bool) -> Value {
    json!({
        "pane_id": pane_id, "tab_id": tab, "workspace_id": ws,
        "agent_status": "idle", "focused": focused, "revision": 1,
        "terminal_id": format!("term-{pane_id}"),
    })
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
            pane_json("w1:p1", "w1:t1", "w1", true),
            pane_json("w2:p1", "w2:t1", "w2", true),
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

/// Click the centre of a debug-selector'd element — the real dispatch
/// path (hit-test → mouse handlers → window focus).
fn click_center(vcx: &mut gpui::VisualTestContext, selector: &str) {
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

/// Write scrollback+screen content into the mounted surface and focus
/// its terminal — the state a live attach would leave behind.
fn seed_and_focus_terminal(
    view: &gpui::Entity<AppView>,
    vcx: &mut gpui::VisualTestContext,
    pane_id: &str,
    text: &str,
) {
    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", pane_id).expect("mounted terminal")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .write(text.as_bytes())
            .expect("surface write");
    });
    click_center(vcx, &format!("terminal.surface.{pane_id}"));
    redraw(vcx);
}

#[test]
fn find_chord_opens_bar_searches_and_closes() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    seed_and_focus_terminal(&view, vcx, "w1:p1", "foo bar foo\nbaz quux\n");

    // The chord opens the bar bound to the focused pane's terminal.
    vcx.simulate_keystrokes(find_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.find_open());
        assert_eq!(
            v.find_state(),
            Some(("local:w1:p1".to_string(), String::new(), 0))
        );
    });
    assert!(vcx.debug_bounds(sel("find.bar")).is_some());
    assert!(vcx.debug_bounds(sel("find.input")).is_some());
    vcx.update(|window, app| {
        let v = view.read(app);
        assert_eq!(v.focused_overlay(window), "find");
    });

    // Typing re-runs the engine search per edit — "foo" matches twice.
    vcx.simulate_input("foo");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        let (_, query, matches) = v.find_state().expect("find open");
        assert_eq!(query, "foo");
        assert_eq!(matches, 2);
    });

    // Enter selects a match; the surface reports a live selection.
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        assert!(tv.surface().borrow().selection_range().is_some());
    });

    // Shift+Enter steps the other direction; the bar stays open.
    vcx.simulate_keystrokes("shift-enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(v.find_open()));

    // The chord while the bar is focused re-asserts open (TS
    // `setSearchOpen(true)` no-op) — query and matches survive.
    vcx.simulate_keystrokes(find_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        let (_, query, matches) = v.find_state().expect("find open");
        assert_eq!(query, "foo");
        assert_eq!(matches, 2);
    });

    // Escape closes: `closeFind` ran `search("")` (the TS
    // `closeSearch`) — highlights cleared; the match *selection*
    // intentionally persists, exactly like the TS surface.
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.find_open()));
    vcx.update(|window, app| {
        let v = view.read(app);
        // Terminal focus is not an overlay handle — "other".
        assert_eq!(v.focused_overlay(window), "other");
    });
}

#[test]
fn find_chord_ignored_without_terminal_focus() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Root/shell focus (no pane terminal focused) — the TS listener
    // lives on the pane host, so the chord must not open anything.
    vcx.simulate_keystrokes(find_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.find_open()));
    assert!(vcx.debug_bounds(sel("find.bar")).is_none());
}

#[test]
fn find_bar_closes_when_pane_detaches() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    seed_and_focus_terminal(&view, vcx, "w1:p1", "needle here\n");
    vcx.simulate_keystrokes(find_chord());
    vcx.simulate_input("needle");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.find_open());
        assert_eq!(v.find_state().map(|s| s.2), Some(1));
    });

    // Workspace switch detaches w1's terminal — the bar dies with it
    // (the TS search UI unmounts with `PaneTerminal`).
    click_center(vcx, "workspace.item.local:w2");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.find_open()));
}

#[test]
fn find_bar_backspace_and_empty_query() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    seed_and_focus_terminal(&view, vcx, "w1:p1", "alpha beta\n");
    vcx.simulate_keystrokes(find_chord());
    redraw(vcx);

    vcx.simulate_input("alpha");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.find_state().map(|s| s.2), Some(1));
    });

    // Backspace edits the query like the palette field — "alph" still
    // matches once, then clearing the query reports zero matches.
    vcx.simulate_keystrokes("backspace");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        let (_, query, matches) = v.find_state().expect("find open");
        assert_eq!(query, "alph");
        assert_eq!(matches, 1);
    });
    for _ in 0..4 {
        vcx.simulate_keystrokes("backspace");
    }
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        let (_, query, matches) = v.find_state().expect("find open");
        assert!(query.is_empty());
        assert_eq!(matches, 0);
    });
}
