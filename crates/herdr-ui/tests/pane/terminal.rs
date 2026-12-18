//! Pane-terminal mount/lifecycle tests (issue #641): `AppView` over
//! fixture data under `TestAppContext` — a real `TerminalView` entity
//! per attach-pending canvas pane, `subscribe_terminal` on mount,
//! `unsubscribe_terminal` + dispose on detach, and the diagnostic
//! frame ledger proving the exact client frames.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::{json, Value};
use ui_kit::tokens;

fn sel(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

fn pane_json(pane_id: &str, tab: &str, ws: &str, terminal_id: Option<&str>) -> Value {
    let mut p = json!({
        "pane_id": pane_id, "tab_id": tab, "workspace_id": ws,
        "agent_status": "idle", "focused": true, "revision": 1,
    });
    if let Some(t) = terminal_id {
        p["terminal_id"] = json!(t);
    }
    p
}

fn fixture() -> FixtureData {
    fixture_with_panes(vec![
        pane_json("w1:p1", "w1:t1", "w1", Some("term-1")),
        pane_json("w2:p1", "w2:t1", "w2", Some("term-2")),
    ])
}

fn fixture_with_panes(panes: Vec<Value>) -> FixtureData {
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
        "panes": panes,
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

fn frame_types(frames: &[Value]) -> Vec<String> {
    frames
        .iter()
        .filter_map(|f| f.get("type").and_then(Value::as_str).map(str::to_string))
        .collect()
}

#[test]
fn attach_pending_pane_mounts_terminal_and_subscribes() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        // w1 is the selected workspace: exactly its one pane mounts.
        assert_eq!(v.terminal_count(), 1);
        let frames = v.terminal_frames("local", "w1:p1");
        let types = frame_types(&frames);
        assert!(
            types.iter().any(|t| t == "subscribe_terminal"),
            "expected subscribe_terminal, got {types:?}"
        );
        let sub = frames
            .iter()
            .find(|f| f.get("type").and_then(Value::as_str) == Some("subscribe_terminal"))
            .unwrap();
        assert_eq!(sub.get("paneId").and_then(Value::as_str), Some("w1:p1"));
        // Fixture links behave writable — the subscribe asks for the
        // writable attach directly.
        assert_eq!(sub.get("writable").and_then(Value::as_bool), Some(true));
        assert!(v.terminal_surface_state("local", "w1:p1").is_some());
    });

    // The real surface is selector-addressable inside the pane frame.
    assert!(vcx.debug_bounds(sel("terminal.surface.w1:p1")).is_some());
}

#[test]
fn no_terminal_pane_keeps_placeholder() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = cx.add_window_view(|window, cx| {
        AppView::with_model(
            window,
            cx,
            fixture_with_panes(vec![pane_json("w1:p1", "w1:t1", "w1", None)]),
        )
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.terminal_count(), 0);
        assert!(v.terminal_frames("local", "w1:p1").is_empty());
    });
    // The placeholder caption still renders for the pane.
    assert!(vcx.debug_bounds(sel("canvas.pane.w1:p1")).is_some());
    assert!(vcx.debug_bounds(sel("terminal.surface.w1:p1")).is_none());
}

#[test]
fn closed_pane_does_not_mount() {
    let mut cx = TestAppContext::single();
    let mut data = fixture();
    data.closed_panes
        .entry("local".to_string())
        .or_default()
        .insert("w1:p1".to_string(), "pane exited".to_string());
    let (view, vcx) = cx.add_window_view(|window, cx| AppView::with_model(window, cx, data));
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.terminal_count(), 0);
    });
}

#[test]
fn workspace_switch_detaches_and_remounts() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    // Switch to w2 — w1's terminal detaches, w2's mounts.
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
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.terminal_count(), 1);
        let w1 = v.terminal_frames("local", "w1:p1");
        // The detached pane's ledger ends with unsubscribe_terminal.
        assert_eq!(
            w1.last()
                .and_then(|f| f.get("type"))
                .and_then(Value::as_str),
            Some("unsubscribe_terminal")
        );
        // w2's pane mounted fresh with its own subscribe.
        let w2 = v.terminal_frames("local", "w2:p1");
        assert!(frame_types(&w2).iter().any(|t| t == "subscribe_terminal"));
    });
}

#[test]
fn terminal_input_reaches_frame_ledger() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    // Paste through the real surface → engine-encoded bytes →
    // `on_input` → egress → `terminal_input` frame (fixture link is
    // writable, so no promotion buffering).
    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface().borrow_mut().paste("hi").expect("paste");
    });
    // The view pumps surface host-output on its next render — notify
    // the entity so `on_input` fires through the real dispatch path.
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        let input = frames
            .iter()
            .find(|f| f.get("type").and_then(Value::as_str) == Some("terminal_input"))
            .expect("terminal_input frame");
        assert_eq!(input.get("paneId").and_then(Value::as_str), Some("w1:p1"));
        // "hi" base64 — proves bytes flowed end-to-end, not a stub.
        assert_eq!(
            input.get("data").and_then(Value::as_str),
            Some(herdr_bridge::base64_encode(b"hi").as_str())
        );
    });
}

/* ---------------- issue #638: wheel → AttachScroll ------------------ */

#[test]
fn wheel_scroll_sends_terminal_scroll_frame() {
    // The attach-path wheel contract (TS `onWheel` → `terminalScroll`):
    // a wheel gesture on a writable pane emits a `terminal_scroll` client
    // frame — it must never fall through to the engine's local scroll,
    // which is what left `offset_from_bottom` frozen (#638).
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .wheel(
                &terminal_surface::WheelInput {
                    delta_x: 0.0,
                    delta_y: -120.0,
                    pixel_delta: false,
                    shift_key: false,
                    ctrl_key: false,
                    alt_key: false,
                    client_x: 10.0,
                    client_y: 10.0,
                },
                terminal_surface::SurfaceRect {
                    left: 0.0,
                    top: 0.0,
                },
            )
            .expect("wheel");
    });
    // The view pumps surface host-output on its next render. Issue
    // #213: the wheel report is frame-coalesced — `wheel` only
    // accumulates, the next painted frame's `tick` emits the single
    // `Wheel` effect, and the frame after that pumps it to `on_wheel`
    // → `terminal_scroll` (the TS `wheelAccum` + rAF flush). The
    // `ScheduleFrame` the gesture queued notifies the entity for that
    // follow-up frame — replicate it like the draw loop would.
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    vcx.run_until_parked();
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        let scroll = frames
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(Value::as_str) == Some("terminal_scroll"))
            .expect("terminal_scroll frame");
        assert_eq!(scroll.get("paneId").and_then(Value::as_str), Some("w1:p1"));
        assert_eq!(
            scroll.get("direction").and_then(Value::as_str),
            Some("up")
        );
        assert_eq!(scroll.get("lines").and_then(Value::as_u64), Some(3));
    });
}

/* ---------------- issue #706: mouse → AttachMouse ------------------ */

#[test]
fn mouse_press_sends_terminal_mouse_frame() {
    // The attach-path mouse contract (TS `onMouse` → `terminalMouse`):
    // a pointer press on a mounted pane emits a structured
    // `terminal_mouse` client frame. With `has_on_mouse` unset the core
    // fell back to engine-encoded `Input` bytes — and dropped
    // buttonless "moved" reports outright — so mouse-reporting programs
    // never saw reports on the GPUI path (#706). The pane's capture
    // state is unknown in the fixture, so the report forwards in
    // parallel with local selection exactly like the TS surface; the
    // server gates it on the pane's mouse mode.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .pointer_down(
                &terminal_surface::PointerInput {
                    button: 0,
                    shift_key: false,
                    ctrl_key: false,
                    alt_key: false,
                    client_x: 25.0,
                    client_y: 45.0,
                    at: 1000.0,
                },
                terminal_surface::SurfaceRect {
                    left: 0.0,
                    top: 0.0,
                },
            )
            .expect("pointer_down");
    });
    // The view pumps surface host-output on its next render — the
    // `MouseReport` host action reaches `on_mouse_report` →
    // `egress.mouse` → `terminal_mouse`.
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        let mouse = frames
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(Value::as_str) == Some("terminal_mouse"))
            .expect("terminal_mouse frame");
        assert_eq!(mouse.get("paneId").and_then(Value::as_str), Some("w1:p1"));
        assert_eq!(mouse.get("action").and_then(Value::as_str), Some("press"));
        assert_eq!(mouse.get("button").and_then(Value::as_str), Some("left"));
        // v22 codec requires integer cell coordinates.
        assert!(mouse.get("column").and_then(Value::as_i64).is_some());
        assert!(mouse.get("row").and_then(Value::as_i64).is_some());
        assert_eq!(mouse.get("modifiers").and_then(Value::as_u64), Some(0));
    });
}

/* ---------------- issue #644: colors, theme re-push, revival --------- */

#[test]
fn mounted_terminal_gets_full_ansi_ramp() {
    // The surface colors carry the 16-slot ANSI ramp
    // (`FALLBACK_ANSI`/`FALLBACK_ANSI_LIGHT` ported into
    // `Palette::terminal_ansi`) — not the old 16×`#000000` stub.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        let colors = v
            .terminal_colors("local", "w1:p1")
            .expect("mounted terminal colors");
        assert_eq!(colors.ansi.len(), 16);
        assert!(
            colors.ansi.iter().all(|c| c.starts_with('#')),
            "ansi slots are hex colors: {:?}",
            colors.ansi
        );
        // Slot 1 (red) is `#cc0000` in both the dark and light ramps.
        assert_eq!(colors.ansi[1], "#cc0000");
        assert_ne!(colors.ansi[0], "#000000");
        assert!(colors.foreground.starts_with('#'));
        assert!(colors.background.starts_with('#'));
        assert!(colors.cursor.starts_with('#'));
    });
}

#[test]
fn palette_change_repushes_surface_colors() {
    // The TS `applyTheme` path: a palette change pushes `set_colors`
    // into every mounted surface without remounting (scrollback and
    // attach state survive).
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    // Sentinel palette — proves the push happened regardless of which
    // appearance the headless window reports.
    let mut p = tokens::dark();
    p.terminal_foreground = gpui::rgb(0x123456).into();
    p.terminal_background = gpui::rgb(0x654321).into();
    p.terminal_ansi[1] = gpui::rgb(0xabcdef).into();
    view.update(&mut vcx.cx, |v, _| {
        v.sync_terminal_colors(&p);
        // Assert inside the same update — a render pass re-pushes the
        // *real* window palette, which is the behaviour under test.
        let colors = v
            .terminal_colors("local", "w1:p1")
            .expect("mounted terminal colors");
        assert_eq!(colors.foreground, "#123456");
        assert_eq!(colors.background, "#654321");
        assert_eq!(colors.ansi[1], "#abcdef");
        // Untouched slots keep the palette ramp.
        assert_eq!(colors.ansi[2], "#4e9a06");
    });

    view.read_with(&vcx.cx, |v, _| {
        // Still mounted — a theme push never remounts.
        assert_eq!(v.terminal_count(), 1);
        assert!(v
            .terminal_surface_state("local", "w1:p1")
            .is_some_and(|(_, _, dead, disposed)| !dead && !disposed));
    });

    // The render pass itself re-pushes the *real* window palette —
    // this is the same pass that carries an OS appearance flip into
    // `set_colors` (issue #644), so the sentinel is replaced.
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        let colors = v
            .terminal_colors("local", "w1:p1")
            .expect("mounted terminal colors");
        assert_ne!(colors.foreground, "#123456");
        assert!(colors.ansi.iter().any(|c| c != "#abcdef"));
    });
}

#[test]
fn attached_client_close_offers_takeover_and_resubscribes() {
    // TS parity: an `attached client` close shows "Take over terminal";
    // clicking it clears the closed mark and the remount's
    // `subscribe_terminal` carries `takeover: true`.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.update(&mut vcx.cx, |v, cx| {
        v.inject_terminal_closed("local", "w1:p1", "attached client");
        cx.notify();
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.terminal_count(), 0);
        // The detach ledger ends with unsubscribe_terminal.
        let frames = v.terminal_frames("local", "w1:p1");
        assert_eq!(
            frames.last().and_then(|f| f.get("type")).and_then(Value::as_str),
            Some("unsubscribe_terminal")
        );
    });
    // The takeover affordance renders only for `attached client`.
    let bounds = vcx
        .debug_bounds(sel("pane.takeover.w1:p1"))
        .expect("takeover button");
    let center = bounds.center();
    vcx.simulate_click(
        Point {
            x: center.x,
            y: center.y,
        },
        Modifiers::none(),
    );
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.terminal_count(), 1);
        let frames = v.terminal_frames("local", "w1:p1");
        let types = frame_types(&frames);
        let sub = frames
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(Value::as_str) == Some("subscribe_terminal"))
            .expect("resubscribe after takeover");
        assert_eq!(sub.get("takeover").and_then(Value::as_bool), Some(true));
        assert!(types.iter().any(|t| t == "subscribe_terminal"));
    });
}

/* ---------------- issue #686: awaiting-input badge ------------------ */

#[test]
fn awaiting_input_badge_and_send_enter() {
    // The GPUI port of the #651 affordance: a hit-enter prompt on the
    // live screen's bottom rows shows the badge, and Send Enter emits
    // a real Enter keystroke through the egress-gated input path.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    // CUP clamps to the bottom-right, so the prompt lands on the last
    // screen row regardless of the measured grid size.
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .write(b"\x1b[2J\x1b[999;1HPress ENTER or type command to continue")
            .expect("attach write");
    });
    entity.read_with(&vcx.cx, |tv, _| {
        assert_eq!(
            tv.surface().borrow().awaiting_prompt(),
            Some("Press ENTER or type command to continue")
        );
    });
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    redraw(vcx);

    assert!(vcx.debug_bounds(sel("terminal.awaiting-input")).is_some());
    let enter_bounds = vcx
        .debug_bounds(sel("terminal.awaiting-enter"))
        .expect("Send Enter button");
    let center = enter_bounds.center();
    vcx.simulate_click(
        Point {
            x: center.x,
            y: center.y,
        },
        Modifiers::none(),
    );
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        let input = frames
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(Value::as_str) == Some("terminal_input"))
            .expect("terminal_input frame for Send Enter");
        let data = input
            .get("data")
            .and_then(Value::as_str)
            .and_then(herdr_bridge::base64_decode)
            .expect("base64 input bytes");
        // A real Enter keystroke — \r in the default keyboard mode.
        assert_eq!(data, b"\r".to_vec());
    });
}

#[test]
fn awaiting_input_badge_clears_on_redraw() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .write(b"\x1b[2J\x1b[999;1H--More--")
            .expect("attach write");
    });
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    redraw(vcx);
    assert!(vcx.debug_bounds(sel("terminal.awaiting-input")).is_some());

    // The app redraws after the keypress — the prompt row is replaced
    // and the badge clears, exactly like the TS host.
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .write(b"\x1b[2J\x1b[999;1Hordinary output")
            .expect("attach write");
    });
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    redraw(vcx);
    entity.read_with(&vcx.cx, |tv, _| {
        assert_eq!(tv.surface().borrow().awaiting_prompt(), None);
    });
    // `debug_bounds` cannot prove the badge is gone: gpui's test-support
    // map keeps a selector's last-painted bounds across frames (entries
    // are overwritten, never removed). The cleared `awaiting_prompt`
    // above is the state the render reads each frame, and the
    // engine-level clear is covered by `awaiting_input`'s own tests.
}

/// Issue #688: memory-budget registration is symmetric — mounting a
/// pane terminal registers its session probe/shedders, and detaching
/// unregisters them so dead panes stop counting against the aggregate
/// budget. `budget.sessions` is the probe count in
/// `diagnostics_json`; skipped on platforms where `MemoryHost::
/// for_platform` cannot read RAM (Windows today).
#[test]
fn detach_unregisters_memory_probes() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let sessions = |v: &AppView| -> Option<u64> {
        v.memory_diagnostics_json()
            .and_then(|j| j.pointer("/budget/sessions")?.as_u64())
    };

    let Some(mounted) = view.read_with(&vcx.cx, |v, _| sessions(v)) else {
        // No platform memory probe on this host — nothing to assert.
        return;
    };
    assert_eq!(mounted, 1, "one mounted pane = one session probe");

    // Close the pane — the terminal detaches and its registrations
    // must go with it.
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_terminal_closed("local", "w1:p1", "pane exited");
        cx.notify();
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.terminal_count(), 0);
        assert_eq!(
            sessions(v),
            Some(0),
            "detached pane's memory probe must be unregistered"
        );
    });
}

#[test]
fn non_attached_client_close_has_no_takeover_but_revives_on_remount() {
    // A `pane exited` close gets no takeover button; the closed mark
    // still clears when the pane leaves the canvas (TS `closedReason`
    // dies with the unmounted component), so returning to the
    // workspace mounts fresh and resubscribes.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.update(&mut vcx.cx, |v, cx| {
        v.inject_terminal_closed("local", "w1:p1", "pane exited");
        cx.notify();
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| assert_eq!(v.terminal_count(), 0));
    assert!(vcx.debug_bounds(sel("pane.takeover.w1:p1")).is_none());

    // Switch to w2 — w1:p1 leaves the canvas entirely.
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
    redraw(vcx);

    // Back to w1 — the closed mark was pruned on unmount, so the pane
    // remounts and resubscribes like a fresh TS mount.
    let bounds = vcx
        .debug_bounds(sel("workspace.item.local:w1"))
        .expect("w1 row bounds");
    let center = bounds.center();
    vcx.simulate_click(
        Point {
            x: center.x,
            y: center.y,
        },
        Modifiers::none(),
    );
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.terminal_count(), 1);
        let frames = v.terminal_frames("local", "w1:p1");
        assert!(
            frame_types(&frames).iter().any(|t| t == "subscribe_terminal"),
            "expected resubscribe after remount, got {frames:?}"
        );
    });
}

/// Issue #713: `MemoryHostEvent`s are consumed — `BudgetExceeded`
/// latches the degraded status, `SurfaceReloadDue` records an explicit
/// deferred marker, `Recovered` clears. Previously `host.tick()`'s
/// events were computed and discarded.
#[test]
fn memory_host_events_drive_degraded_status() {
    use terminal_render::memory_budget::MemoryLevel;
    use terminal_render::memory_host::MemoryHostEvent;

    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.update(&mut vcx.cx, |v, _| {
        assert!(!v.memory_degraded());
        assert_eq!(v.memory_reload_deferred(), 0);

        v.on_memory_host_event(MemoryHostEvent::LevelChanged {
            from: MemoryLevel::Ok,
            to: MemoryLevel::Warn,
        });
        // A non-breach level change logs but does not degrade.
        assert!(!v.memory_degraded());

        v.on_memory_host_event(MemoryHostEvent::BudgetExceeded {
            total_mb: 9_000,
            hard_cap_mb: 8_192,
        });
        assert!(v.memory_degraded(), "budget breach must degrade");

        v.on_memory_host_event(MemoryHostEvent::SurfaceReloadDue {
            total_mb: 9_000,
            hard_cap_mb: 8_192,
        });
        assert_eq!(
            v.memory_reload_deferred(),
            1,
            "reload-due is recorded as an explicit deferred marker"
        );

        v.on_memory_host_event(MemoryHostEvent::Recovered);
        assert!(!v.memory_degraded(), "recovery clears the latch");
    });
}

/// Issue #713: mounted pane sessions carry the scrollback cap PAIR at
/// construction — the settings line cap AND the paired
/// `SCROLLBACK_MAX_BYTES`, matching the TS `PaneTerminal`/`engine.ts`
/// contract (previously `SessionOptions::default()` left both on the
/// engine default until the first settings sync, and the live
/// `set_scrollback` never set the byte cap at all).
#[test]
fn mounted_terminal_has_scrollback_cap_pair() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        let (lines, bytes) = v
            .terminal_scrollback("local", "w1:p1")
            .expect("w1:p1 mounted");
        // Default terminal settings: scrollbackLines 10_000.
        assert_eq!(lines, Some(10_000));
        assert_eq!(
            bytes,
            Some(terminal_core::session::SCROLLBACK_BYTES),
            "the byte cap must be applied with the line cap"
        );
    });
}

/// Issue #741: the canvas prepaint caches the two font probes
/// (`measure_advance`/`measure_line_height` — each a `shape_line`
/// through the window text system). Painted frames with unchanged
/// (family, size, dpr) must not re-shape; a real font change re-probes
/// exactly once.
#[test]
fn font_probe_is_cached_across_painted_frames() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1")
            .expect("w1:p1 terminal mounted")
    });
    // `cx.refresh()` alone does not always schedule a test-window draw;
    // notify the view like a real bridge push would, then redraw.
    let paint = |vcx: &mut gpui::VisualTestContext, view: &gpui::Entity<AppView>| {
        view.update(&mut vcx.cx, |_, cx| cx.notify());
        redraw(vcx);
    };

    let first = entity.read_with(&vcx.cx, |v, _| v.font_probe_recomputes());
    assert!(first >= 1, "first paint runs the font probe once");

    // More painted frames, same inputs — no re-shaping.
    for _ in 0..3 {
        paint(vcx, &view);
    }
    let steady = entity.read_with(&vcx.cx, |v, _| v.font_probe_recomputes());
    assert_eq!(
        steady, first,
        "unchanged (family, size, dpr) must reuse the cached probe"
    );

    // A real font change invalidates the cache — exactly one re-probe
    // on the next painted frame.
    entity.read_with(&vcx.cx, |v, _| {
        v.surface()
            .borrow_mut()
            .set_font(Some("menlo".to_string()), Some(20.0), None)
            .expect("set_font");
    });
    paint(vcx, &view);
    let changed = entity.read_with(&vcx.cx, |v, _| v.font_probe_recomputes());
    assert_eq!(changed, first + 1, "font change re-probes once");

    paint(vcx, &view);
    let after = entity.read_with(&vcx.cx, |v, _| v.font_probe_recomputes());
    assert_eq!(after, changed, "the new probe is cached too");
}

/* ---------------- issue #751: pane links ---------------------------- */

fn rpc_method<'a>(frames: &'a [Value], method: &str) -> Option<&'a Value> {
    frames
        .iter()
        .find(|f| f.get("method").and_then(Value::as_str) == Some(method))
}

#[test]
fn link_probe_debounces_into_resolve_rpc() {
    // TS `onLinkPointerMove`: the hover cell is debounced 120 ms, then
    // `pane.link.resolve` goes out with `{pane_id, col, viewport_row}`.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.update(&mut vcx.cx, |v, _| {
        v.inject_link_probe("local", "w1:p1", Some((4, 2)));
        // Sync in the same update: elapsed since inject is microseconds,
        // far inside the 120 ms debounce — no wall-clock sleep, so host
        // load cannot age the probe past the window mid-assert (#1086).
        assert!(!v.sync_terminal_links());
    });
    view.read_with(&vcx.cx, |v, _| {
        assert!(rpc_method(&v.terminal_frames("local", "w1:p1"), "pane.link.resolve").is_none());
    });

    // Age the probe past the debounce deterministically, then the next
    // sync fires the resolve — no fixed sleep to race under load.
    view.update(&mut vcx.cx, |v, _| {
        v.backdate_link_probe("local", "w1:p1");
        let _ = v.sync_terminal_links();
    });
    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        let rpc = rpc_method(&frames, "pane.link.resolve").expect("resolve rpc");
        assert_eq!(rpc.get("type").and_then(Value::as_str), Some("rpc"));
        let id = rpc.get("id").and_then(Value::as_str).unwrap();
        assert!(id.starts_with("lnk-res-"), "id {id}");
        let params = rpc.get("params").unwrap();
        assert_eq!(params.get("pane_id").and_then(Value::as_str), Some("w1:p1"));
        assert_eq!(params.get("col").and_then(Value::as_i64), Some(4));
        assert_eq!(params.get("viewport_row").and_then(Value::as_i64), Some(2));
    });

    // A repeat probe on the same cell must not re-resolve (the TS
    // `link.cell` early-return + `sent` latch).
    view.update(&mut vcx.cx, |v, _| {
        v.inject_link_probe("local", "w1:p1", Some((4, 2)));
        let _ = v.sync_terminal_links();
    });
    view.read_with(&vcx.cx, |v, _| {
        let resolves = v
            .terminal_frames("local", "w1:p1")
            .iter()
            .filter(|f| f.get("method").and_then(Value::as_str) == Some("pane.link.resolve"))
            .count();
        assert_eq!(resolves, 1);
    });
}

#[test]
fn link_resolve_result_installs_regions_and_leave_clears() {
    // `pane.link.resolve` result → surface regions → pointer cursor +
    // press suppression; probe `None` (pointer leave) clears them —
    // the TS `setLinkHover`/`clearLinkHover` pair.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.update(&mut vcx.cx, |v, _| {
        v.inject_link_probe("local", "w1:p1", Some((4, 2)));
    });
    std::thread::sleep(std::time::Duration::from_millis(150));
    view.update(&mut vcx.cx, |v, _| {
        let _ = v.sync_terminal_links();
    });
    let id = view.read_with(&vcx.cx, |v, _| {
        rpc_method(&v.terminal_frames("local", "w1:p1"), "pane.link.resolve")
            .and_then(|f| f.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let id = id.expect("resolve request id");

    view.update(&mut vcx.cx, |v, cx| {
        v.inject_link_result(
            &id,
            true,
            Some(json!({
                "regions": [{"row": 1, "start_col": 0, "end_col": 9}]
            })),
            cx,
        );
    });
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.terminal_link_hover_active("local", "w1:p1"));
    });

    // Pointer leave → probe None → next sync clears the regions.
    view.update(&mut vcx.cx, |v, _| {
        v.inject_link_probe("local", "w1:p1", None);
        let _ = v.sync_terminal_links();
    });
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.terminal_link_hover_active("local", "w1:p1"));
    });

    // An empty `regions` result also clears (resolve found no link).
    view.update(&mut vcx.cx, |v, _| {
        v.inject_link_probe("local", "w1:p1", Some((7, 3)));
    });
    std::thread::sleep(std::time::Duration::from_millis(150));
    view.update(&mut vcx.cx, |v, _| {
        let _ = v.sync_terminal_links();
    });
    let id2 = view.read_with(&vcx.cx, |v, _| {
        v.terminal_frames("local", "w1:p1")
            .iter()
            .filter(|f| f.get("method").and_then(Value::as_str) == Some("pane.link.resolve"))
            .filter_map(|f| f.get("id").and_then(Value::as_str).map(str::to_string))
            .next_back()
    });
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_link_result(&id2.unwrap(), true, Some(json!({"regions": []})), cx);
    });
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.terminal_link_hover_active("local", "w1:p1"));
    });
}

#[test]
fn stale_resolve_result_is_dropped() {
    // The TS `link.token` guard: a resolve answer that lands after the
    // pointer moved to another cell must not install regions.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    view.update(&mut vcx.cx, |v, _| {
        v.inject_link_probe("local", "w1:p1", Some((4, 2)));
    });
    std::thread::sleep(std::time::Duration::from_millis(150));
    view.update(&mut vcx.cx, |v, _| {
        let _ = v.sync_terminal_links();
    });
    let id = view.read_with(&vcx.cx, |v, _| {
        rpc_method(&v.terminal_frames("local", "w1:p1"), "pane.link.resolve")
            .and_then(|f| f.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    // Pointer moved on before the answer arrived.
    view.update(&mut vcx.cx, |v, _| {
        v.inject_link_probe("local", "w1:p1", Some((8, 4)));
    });
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_link_result(
            &id.unwrap(),
            true,
            Some(json!({"regions": [{"row": 1, "start_col": 0, "end_col": 9}]})),
            cx,
        );
    });
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.terminal_link_hover_active("local", "w1:p1"));
    });
}

#[test]
fn link_gesture_sends_focus_and_activate() {
    // End-to-end gesture on the real surface: regions installed →
    // press emits `LinkPress` → `pane.focus` rpc + operator intent;
    // release on the same cell emits `LinkActivate` →
    // `pane.link.activate` rpc; the result's `url` queues for
    // `open_url` (drained by `take_link_urls`, the `cx`-owning caller).
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    // Region over viewport row 1, cols 0-9.
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .set_link_regions(vec![terminal_surface::LinkRegion {
                row: 1,
                start_col: 0,
                end_col: 9,
            }])
            .expect("set_link_regions");
    });
    let (cw, ch) = entity.read_with(&vcx.cx, |tv, _| {
        let s = tv.surface();
        let s = s.borrow();
        let m = s.metrics().expect("surface measured");
        (m.cell_w, m.cell_h)
    });
    // Cell (2,1) in client coords.
    let (x, y) = (2.0 * cw + 1.0, ch + 1.0);

    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .pointer_down(
                &terminal_surface::PointerInput {
                    button: 0,
                    shift_key: false,
                    ctrl_key: false,
                    alt_key: false,
                    client_x: x,
                    client_y: y,
                    at: 1000.0,
                },
                terminal_surface::SurfaceRect {
                    left: 0.0,
                    top: 0.0,
                },
            )
            .expect("pointer_down");
    });
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        assert!(
            rpc_method(&frames, "pane.focus").is_some(),
            "link press must focus the pane (TS pane.focus rpc)"
        );
        assert!(rpc_method(&frames, "pane.link.activate").is_none());
    });

    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .pointer_up(
                &terminal_surface::PointerInput {
                    button: 0,
                    shift_key: false,
                    ctrl_key: false,
                    alt_key: false,
                    client_x: x,
                    client_y: y,
                    at: 1100.0,
                },
                terminal_surface::SurfaceRect {
                    left: 0.0,
                    top: 0.0,
                },
            )
            .expect("pointer_up");
    });
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    vcx.run_until_parked();

    let act_id = view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        let rpc = rpc_method(&frames, "pane.link.activate").expect("activate rpc");
        assert!(rpc
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("lnk-act-")));
        let params = rpc.get("params").unwrap();
        assert_eq!(params.get("pane_id").and_then(Value::as_str), Some("w1:p1"));
        assert_eq!(params.get("col").and_then(Value::as_i64), Some(2));
        assert_eq!(params.get("viewport_row").and_then(Value::as_i64), Some(1));
        rpc.get("id").and_then(Value::as_str).map(str::to_string)
    });

    // The activate result's `url` queues for the OS browser open.
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_link_result(
            &act_id.unwrap(),
            true,
            Some(json!({"url": "https://example.com/x", "handled": true})),
            cx,
        );
    });
    view.update(&mut vcx.cx, |v, _| {
        assert_eq!(v.take_link_urls(), vec!["https://example.com/x".to_string()]);
    });

    // Non-http(s) activate URLs never reach `open_url` — herdr
    // `safe_web_url` parity for raw OSC 8 URIs (issue #1374).
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_link_result(
            "lnk-act-unsafe",
            true,
            Some(json!({"url": "javascript:alert(1)", "handled": false})),
            cx,
        );
    });
    view.update(&mut vcx.cx, |v, _| {
        assert!(v.take_link_urls().is_empty());
    });
}

/* ---------------- issue #434: paste channel ------------------------ */

#[test]
fn multiline_insert_text_routes_pane_send_input() {
    // Newline-bearing `insertText` is a clipboard paste: it must reach
    // the pane through `pane.send_input` (herdr wraps bracketed paste
    // iff the pane enabled mode 2004 — the attach stream carries no
    // DECSET state for the engine to encode from), never as raw
    // `terminal_input` bytes that would execute line-by-line.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    vcx.update(|window, cx| {
        entity.update(cx, |tv, cx| {
            use gpui::EntityInputHandler;
            tv.replace_text_in_range(None, "one\u{1b}[201~\ntwo", window, cx);
        });
    });
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        let rpc = rpc_method(&frames, "pane.send_input")
            .expect("multi-line paste must emit pane.send_input");
        let params = rpc.get("params").expect("rpc params");
        assert_eq!(params.get("pane_id").and_then(Value::as_str), Some("w1:p1"));
        // ESC is blanked (TS `sanitizePasteText`) so clipboard text
        // cannot terminate the server-side bracket early.
        assert_eq!(
            params.get("text").and_then(Value::as_str),
            Some("one [201~\ntwo")
        );
        assert_eq!(
            params.get("keys").and_then(Value::as_array).map(Vec::len),
            Some(0)
        );
        // The paste must not also leak onto the attach input stream.
        assert!(
            !frames.iter().any(|f| {
                f.get("type").and_then(Value::as_str) == Some("terminal_input")
                    && f.get("data")
                        .and_then(Value::as_str)
                        .is_some_and(|d| d.contains(&herdr_bridge::base64_encode(b"one")))
            }),
            "paste bytes must not reach terminal_input"
        );
    });
}

#[test]
fn single_line_insert_text_stays_on_input_path() {
    // Non-paste insertText (IME-less single-line text) keeps the
    // engine-encoded attach path — only newline-bearing text is a paste.
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture()));
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    vcx.update(|window, cx| {
        entity.update(cx, |tv, cx| {
            use gpui::EntityInputHandler;
            tv.replace_text_in_range(None, "abc", window, cx);
        });
    });
    entity.update(&mut vcx.cx, |_, cx| cx.notify());
    vcx.run_until_parked();

    view.read_with(&vcx.cx, |v, _| {
        let frames = v.terminal_frames("local", "w1:p1");
        assert!(
            rpc_method(&frames, "pane.send_input").is_none(),
            "single-line text is not a paste"
        );
        assert!(frames.iter().any(|f| {
            f.get("type").and_then(Value::as_str) == Some("terminal_input")
                && f.get("data")
                    .and_then(Value::as_str)
                    .is_some_and(|d| d == herdr_bridge::base64_encode(b"abc"))
        }));
    });
}

/// Issue #1265: scrollback copy mode is single-owner across mounted
/// panes — herdr `enter_copy_mode` exits the previous pane's mode
/// (restoring its entry offset) before the new one enters. Driven
/// through the real `pane.scrollback_mode` registry chord and the
/// shared `ScrollbackOwner` cell every `TerminalView` receives.
#[test]
fn scrollback_mode_single_owner_handoff() {
    // Two panes in the same tab mount side-by-side (equal-stack
    // fallback frames) — both `TerminalView`s share one owner cell.
    let mut panes = vec![
        pane_json("w1:p1", "w1:t1", "w1", Some("term-1")),
        pane_json("w1:p2", "w1:t1", "w1", Some("term-2")),
    ];
    panes[1]["focused"] = json!(false);
    let snap_v = json!({
        "version": "22", "protocol": 22,
        "focused_workspace_id": "w1", "focused_tab_id": "w1:t1", "focused_pane_id": "w1:p1",
        "workspaces": [
            {"workspace_id": "w1", "label": "ui-a", "number": 1,
             "agent_status": "working", "focused": true,
             "pane_count": 2, "tab_count": 1, "active_tab_id": "w1:t1",
             "worktree": null}
        ],
        "tabs": [
            {"tab_id": "w1:t1", "workspace_id": "w1", "label": "", "number": 1,
             "agent_status": "working", "focused": true, "pane_count": 2}
        ],
        "panes": panes,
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
    let fixture = FixtureData {
        machines,
        snapshots,
        capabilities: caps,
        machine_errors: HashMap::new(),
        closed_panes: HashMap::new(),
        persist_dir: None,
        plugin_requests: Vec::new(),
        rpc_requests: Vec::new(),
        client_frames: Vec::new(),
    };

    let mut cx = TestAppContext::single();
    let (view, vcx) = cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture));
    redraw(vcx);

    fn scrollback_active(
        view: &gpui::Entity<AppView>,
        vcx: &gpui::VisualTestContext,
        pane: &str,
    ) -> bool {
        view.read_with(&vcx.cx, |v, _| {
            v.terminal_entity("local", pane)
                .expect("mounted terminal")
                .read_with(&vcx.cx, |tv, _| tv.surface().borrow().scrollback_active())
        })
    }
    fn seed_and_focus(
        view: &gpui::Entity<AppView>,
        vcx: &mut gpui::VisualTestContext,
        pane: &str,
    ) {
        let entity = view.read_with(&vcx.cx, |v, _| {
            v.terminal_entity("local", pane).expect("mounted terminal")
        });
        entity.read_with(&vcx.cx, |tv, _| {
            let mut text = String::new();
            for i in 0..60 {
                text.push_str(&format!("scrollback line {i:02}\r\n"));
            }
            tv.surface().borrow_mut().write(text.as_bytes()).expect("attach write");
        });
        let bounds = vcx
            .debug_bounds(Box::leak(format!("terminal.surface.{pane}").into_boxed_str()))
            .expect("terminal surface bounds");
        let center = bounds.center();
        vcx.simulate_click(
            Point { x: center.x, y: center.y },
            Modifiers::none(),
        );
        vcx.run_until_parked();
        // Fixture snapshots never answer `pane.focus`, so the deferred
        // refocus pass cannot move keyboard focus — focus the mounted
        // view's handle directly, the same target
        // `maybe_refocus_pane_terminal` resolves to.
        let handle = entity.read_with(&vcx.cx, |tv, _| tv.focus_handle());
        vcx.update(|window, _| window.focus(&handle));
        vcx.run_until_parked();
    }
    let entry_chord = if cfg!(target_os = "macos") {
        "cmd-shift-b"
    } else {
        "ctrl-shift-b"
    };

    // Enter on p1 — its mode activates.
    seed_and_focus(&view, vcx, "w1:p1");
    vcx.simulate_keystrokes(entry_chord);
    redraw(vcx);
    assert!(scrollback_active(&view, vcx, "w1:p1"), "p1 copy mode active after entry chord");
    assert!(!scrollback_active(&view, vcx, "w1:p2"));

    // Enter on p2 — the single-owner handoff exits p1's mode first.
    seed_and_focus(&view, vcx, "w1:p2");
    vcx.simulate_keystrokes(entry_chord);
    redraw(vcx);
    assert!(scrollback_active(&view, vcx, "w1:p2"), "p2 copy mode active after entry chord");
    assert!(
        !scrollback_active(&view, vcx, "w1:p1"),
        "p1 copy mode exited by the single-owner handoff"
    );

    // 'q' exits without yank — both panes back to normal.
    vcx.simulate_keystrokes("q");
    redraw(vcx);
    assert!(!scrollback_active(&view, vcx, "w1:p2"));
    assert!(!scrollback_active(&view, vcx, "w1:p1"));
}
