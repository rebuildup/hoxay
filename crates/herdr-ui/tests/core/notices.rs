//! Notice/toast + BEL indicator tests (issue #752): the GPUI port of
//! `src/shell/notifications/notices.ts` + `attention.ts` + the `PaneTerminal.tsx`
//! `onBell` dot — headless `TestAppContext` mounts over fixture data,
//! same pattern as `tests/surfaces.rs`.
//!
//! Coverage: snapshot-diff attention notices (baseline, transition,
//! dedupe, dismiss, Open action), the notification-position setting
//! driving the toast stack corner, and the 900 ms pane bell dot.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use herdr_ui::notices::NoticeKind;
use protocol_codec::parse_session_snapshot;
use serde_json::json;

fn sel(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

fn palette_chord() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    }
}

/// Snapshot JSON with one agent on `w1:p1` — `status`/`seq` drive the
/// attention diff; everything else mirrors the surfaces fixture so the
/// shell model stays identical.
fn snapshot_with_agent(status: &str, seq: u64) -> serde_json::Value {
    json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {"workspace_id": "w1", "label": "ui-a", "number": 1,
             "agent_status": status, "focused": true,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w1:t1",
             "worktree": null},
            {"workspace_id": "w2", "label": "ui-b", "number": 2,
             "agent_status": "idle", "focused": false,
             "pane_count": 1, "tab_count": 1, "active_tab_id": "w2:t1",
             "worktree": null}
        ],
        "tabs": [
            {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
             "agent_status": status, "focused": true, "pane_count": 1},
            {"tab_id": "w2:t1", "workspace_id": "w2", "label": "", "number": 1,
             "agent_status": "idle", "focused": true, "pane_count": 1}
        ],
        "panes": [
            {"pane_id": "w1:p1", "tab_id": "w1:t1", "workspace_id": "w1",
             "agent_status": status, "focused": true, "revision": seq,
             "terminal_id": "term-1", "title": "editor"},
            {"pane_id": "w2:p1", "tab_id": "w2:t1", "workspace_id": "w2",
             "agent_status": "idle", "focused": true, "revision": 1,
             "terminal_id": "term-2"}
        ],
        "agents": [{
            "agent": "claude",
            "agent_status": status,
            "name": "build-bot",
            "pane_id": "w1:p1",
            "revision": seq,
            "state_change_seq": seq,
            "tab_id": "w1:t1",
            "terminal_id": "term-1",
            "workspace_id": "w1"
        }],
        "layouts": []
    })
}

fn fixture(status: &str, seq: u64) -> FixtureData {
    let snap = parse_session_snapshot(&snapshot_with_agent(status, seq)).unwrap();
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

fn mount_with<'a>(
    cx: &'a mut TestAppContext,
    status: &str,
    seq: u64,
) -> (gpui::Entity<AppView>, &'a mut gpui::VisualTestContext) {
    cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture(status, seq)))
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

/// Inject the next snapshot the way a live bridge push would land.
fn inject(
    view: &gpui::Entity<AppView>,
    vcx: &mut gpui::VisualTestContext,
    status: &str,
    seq: u64,
) {
    let snap = parse_session_snapshot(&snapshot_with_agent(status, seq)).unwrap();
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_snapshot("local", snap, cx);
    });
    redraw(vcx);
}

#[test]
fn attention_baseline_snapshot_never_notifies() {
    // An agent already `blocked` in the first snapshot is baseline
    // state — the TS first-snapshot-per-machine rule.
    let mut cx = TestAppContext::single();
    let (view, mut vcx) = mount_with(&mut cx, "blocked", 1);
    redraw(&mut vcx);
    view.read_with(&vcx.cx, |v, _| assert!(v.notices().is_empty()));
    assert!(vcx.debug_bounds(sel("notice.item.1")).is_none());
}

#[test]
fn attention_transition_pushes_notice_once() {
    let mut cx = TestAppContext::single();
    let (view, mut vcx) = mount_with(&mut cx, "working", 1);
    redraw(&mut vcx);

    inject(&view, &mut vcx, "blocked", 2);
    view.read_with(&vcx.cx, |v, _| {
        let notices = v.notices();
        assert_eq!(notices.len(), 1);
        let n = &notices[0];
        assert_eq!(n.kind, NoticeKind::Attention);
        assert_eq!(n.status.as_deref(), Some("blocked"));
        assert_eq!(n.title, "Agent needs input");
        assert_eq!(n.action.as_ref().unwrap().pane_id.as_deref(), Some("w1:p1"));
    });
    assert!(vcx.debug_bounds(sel("notice.item.1")).is_some());
    assert!(vcx.debug_bounds(sel("notice.open.1")).is_some());

    // A redundant re-push of the same snapshot state must not refire
    // (dedupe on machine+pane+status+seq).
    inject(&view, &mut vcx, "blocked", 2);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.notices().len(), 1));

    // done after blocked is a fresh transition with its own title.
    inject(&view, &mut vcx, "done", 3);
    view.read_with(&vcx.cx, |v, _| {
        let notices = v.notices();
        assert_eq!(notices.len(), 2);
        assert_eq!(notices[1].title, "Agent finished");
    });
}

#[test]
fn notice_dismiss_and_open_action() {
    let mut cx = TestAppContext::single();
    let (view, mut vcx) = mount_with(&mut cx, "working", 1);
    redraw(&mut vcx);
    inject(&view, &mut vcx, "blocked", 2);

    // Dismiss via the card's × control.
    click_selector(&mut vcx, "notice.dismiss.1");
    redraw(&mut vcx);
    view.read_with(&vcx.cx, |v, _| assert!(v.notices().is_empty()));

    // Re-fire through a real transition (blocked → working → blocked
    // with a new seq — same-status seq bumps never notify), then the
    // Open action: focuses the agent's pane path (`focus_agent_row`)
    // and dismisses the toast like the TS `actionProps.onClick`.
    inject(&view, &mut vcx, "working", 3);
    inject(&view, &mut vcx, "blocked", 4);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.notices().len(), 1));
    click_selector(&mut vcx, "notice.open.2");
    redraw(&mut vcx);
    view.read_with(&vcx.cx, |v, _| assert!(v.notices().is_empty()));
}

#[test]
fn notice_position_setting_moves_the_stack() {
    let mut cx = TestAppContext::single();
    let (view, mut vcx) = mount_with(&mut cx, "working", 1);
    redraw(&mut vcx);
    inject(&view, &mut vcx, "blocked", 2);

    // Default: top-right (NOTIFICATIONS_DEFAULTS).
    let top_right = vcx
        .debug_bounds(sel("notice.item.1"))
        .expect("notice bounds at default position");

    // Settings → General already hosts the position picker; flip to
    // bottom-left through the real settings UI.
    vcx.simulate_keystrokes(palette_chord());
    redraw(&mut vcx);
    click_selector(&mut vcx, "palette.action.settings");
    redraw(&mut vcx);
    // The position control is a Select (issue #862): open the popup,
    // then pick bottom-left.
    click_selector(&mut vcx, "settings.position.trigger");
    redraw(&mut vcx);
    click_selector(&mut vcx, "settings.position.item.bottom-left");
    redraw(&mut vcx);
    vcx.simulate_keystrokes("escape");
    redraw(&mut vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.settings().notifications.position,
            herdr_ui::settings::NotificationPosition::BottomLeft
        );
    });
    let bottom_left = vcx
        .debug_bounds(sel("notice.item.1"))
        .expect("notice bounds after position change");
    let (by, ty) = (
        f32::from(bottom_left.origin.y),
        f32::from(top_right.origin.y),
    );
    let (bx, tx) = (
        f32::from(bottom_left.origin.x),
        f32::from(top_right.origin.x),
    );
    assert!(
        by > ty,
        "bottom-left toast should sit lower: y {by} vs {ty}"
    );
    assert!(
        bx < tx,
        "bottom-left toast should sit further left: x {bx} vs {tx}"
    );
}

#[test]
fn bell_dot_lights_on_bel() {
    let mut cx = TestAppContext::single();
    let (view, mut vcx) = mount_with(&mut cx, "working", 1);
    redraw(&mut vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.pane_bell_active("local", "w1:p1"));
        assert!(!v.pane_bell_active("local", "w2:p1"));
    });

    // BEL through the real engine path: `\x07` in the attach stream
    // fires `on_bell` → counter → `PaneIo::bell_at` on the next
    // render's bell sync.
    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface().borrow_mut().write(b"\x07").expect("attach write");
    });
    // The BEL counter drains on the view's render pass — notify so
    // `sync_terminal_bells` runs (live hosts reach it via poll_bridge).
    view.update(&mut vcx.cx, |_, cx| cx.notify());
    redraw(&mut vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(v.pane_bell_active("local", "w1:p1"));
        // The bell is per-pane: the sibling stays dark.
        assert!(!v.pane_bell_active("local", "w2:p1"));
    });
    assert!(vcx.debug_bounds(sel("pane.bell")).is_some());
}
