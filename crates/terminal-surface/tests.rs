//! Integration tests for terminal-surface — the DOM-free state machine over
//! a real libghostty-vt session. Mirrors the behaviours the TS `surfaceCore`
//! guarantees and the `terminal/surface*` differential scenarios assert.

use terminal_core::{GhosttySession, SessionOptions};
use terminal_surface::{
    HostScrollInfo, MeasureInput, PointerInput, SurfaceColors, SurfaceCore, SurfaceEffect,
    SurfaceParams, SurfaceRect, WheelInput,
};

fn colors() -> SurfaceColors {
    SurfaceColors {
        foreground: "#eeeeee".into(),
        background: "#101010".into(),
        cursor: "#ffcc00".into(),
        cursor_text: None,
        ansi: vec!["#000000".into(); 16],
    }
}

fn core(read_only: bool, on_mouse: bool, on_wheel: bool) -> SurfaceCore {
    core_platform(read_only, on_mouse, on_wheel, false)
}

fn core_platform(
    read_only: bool,
    on_mouse: bool,
    on_wheel: bool,
    is_mac: bool,
) -> SurfaceCore {
    SurfaceCore::<GhosttySession>::with_session(
        SessionOptions {
            cols: 20,
            rows: 6,
            scrollback_lines: Some(50),
            ..Default::default()
        },
        SurfaceParams {
            colors: colors(),
            font_family: "monospace".into(),
            font_size: 10.0,
            line_height: None,
            read_only,
            has_on_mouse: on_mouse,
            has_on_wheel: on_wheel,
            is_mac,
            keybinds_leg: "electron",
            keybinds: keybinds::default_registry(),
        },
    )
    .unwrap()
}

fn core_scrollback0() -> SurfaceCore {
    SurfaceCore::<GhosttySession>::with_session(
        SessionOptions {
            cols: 20,
            rows: 6,
            scrollback_lines: Some(0),
            ..Default::default()
        },
        SurfaceParams {
            colors: colors(),
            font_family: "monospace".into(),
            font_size: 10.0,
            line_height: None,
            read_only: false,
            has_on_mouse: false,
            has_on_wheel: false,
            is_mac: false,
            keybinds_leg: "electron",
            keybinds: keybinds::default_registry(),
        },
    )
    .unwrap()
}

fn measure(c: &mut SurfaceCore) {
    c.measure(MeasureInput {
        host_width: 200.0,
        host_height: 120.0,
        advance: 10.0,
        probe_line_height: 20.0,
        dpr: 1.0,
    });
}

fn pointer(button: i64, x: f64, y: f64, at: f64) -> PointerInput {
    PointerInput {
        button,
        shift_key: false,
        ctrl_key: false,
        alt_key: false,
        client_x: x,
        client_y: y,
        at,
    }
}

fn rect() -> SurfaceRect {
    SurfaceRect {
        left: 0.0,
        top: 0.0,
    }
}

fn has_input(effects: &[SurfaceEffect]) -> bool {
    effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Input { .. }))
}

#[test]
fn write_schedules_a_frame() {
    let mut c = core(false, true, true);
    let r = c.write(b"hello");
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Schedule)));
    assert!(!has_input(&r.effects));
}

#[test]
fn measure_emits_metrics_and_resize_once() {
    let mut c = core(false, true, true);
    let r = c.measure(MeasureInput {
        host_width: 200.0,
        host_height: 120.0,
        advance: 10.0,
        probe_line_height: 20.0,
        dpr: 2.0,
    });
    assert!(r.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::RenderSetMetrics { metrics } if metrics.cols == 20 && metrics.rows == 6 && metrics.dpr == 2.0
    )));
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Resize { cols: 20, rows: 6 })));
    // identical probe is a no-op
    let again = c.measure(MeasureInput {
        host_width: 200.0,
        host_height: 120.0,
        advance: 10.0,
        probe_line_height: 20.0,
        dpr: 2.0,
    });
    assert!(again.effects.is_empty());
}

#[test]
fn scroll_clamps_to_scrollback_and_bottom() {
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.scroll_to(999);
    let rows = r
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::Scroll { rows } => Some(*rows),
            _ => None,
        })
        .expect("scroll effect");
    assert!(rows > 0 && rows <= 50);
    // scrolling past the top clamps, scrolling back down reaches 0
    let back = c.scroll_to_bottom();
    assert!(back
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Scroll { rows: 0 })));
}

#[test]
fn mouse_mode_drag_reports_press_motion_release_in_order() {
    let mut c = core(false, true, true);
    c.write(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    measure(&mut c);
    c.pointer_down(&pointer(0, 5.0, 25.0, 1000.0), rect());
    c.pointer_move(&pointer(0, 15.0, 45.0, 1050.0), rect());
    let up = c.pointer_up(&pointer(0, 15.0, 45.0, 1100.0), rect());
    let kinds: Vec<&str> = up
        .effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::MouseReport { action, .. } => Some(*action),
            _ => None,
        })
        .collect();
    // queued motion is flushed before the release reaches the pane
    assert_eq!(kinds, ["motion", "release"]);
}

#[test]
fn mouse_press_report_carries_attach_cell_and_modifiers() {
    // issue #706: the structured AttachMouse report is the wire form the
    // host turns into `terminal_mouse` — it must carry the pane-grid
    // cell (attach viewport coords), the button name and the modifier
    // bits, not engine-encoded bytes.
    let mut c = core(false, true, true);
    c.write(b"\x1b[?1000h\x1b[?1006h");
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let mut p = pointer(0, 25.0, 45.0, 1000.0);
    p.ctrl_key = true;
    let down = c.pointer_down(&p, rect());
    let report = down
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::MouseReport {
                action,
                button,
                column,
                row,
                modifiers,
            } => Some((*action, *button, *column, *row, *modifiers)),
            _ => None,
        })
        .expect("structured press report");
    assert_eq!(report.0, "press");
    assert_eq!(report.1, Some("left"));
    // cell coords are the clamped attach cell inside the 20x6 grid
    assert!(report.2 >= 0.0 && report.2 < 20.0);
    assert!(report.3 >= 0.0 && report.3 < 6.0);
    assert_eq!(report.4, 4); // ctrl
                             // the structured path never double-sends engine-encoded bytes
    assert!(!has_input(&down.effects));
}

#[test]
fn hover_moved_report_is_buttonless_for_structured_hosts() {
    // issue #706: buttonless "moved" reports only exist as structured
    // reports — with `has_on_mouse` the host forwards them unconditionally
    // (the server drops them unless the pane enabled any-motion
    // reporting); without the flag they are silently dropped.
    let mut c = core(false, true, true);
    c.write(b"\x1b[?1003h\x1b[?1006h");
    measure(&mut c);
    c.pointer_move(&pointer(-1, 30.0, 45.0, 1000.0), rect());
    let tick = c.tick();
    let report = tick
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::MouseReport {
                action,
                button,
                modifiers,
                ..
            } => Some((*action, *button, *modifiers)),
            _ => None,
        })
        .expect("structured moved report");
    assert_eq!(report.0, "moved");
    assert_eq!(report.1, None);
    assert_eq!(report.2, 0);
    assert!(!has_input(&tick.effects));
}

#[test]
fn mouse_reports_fall_back_to_engine_bytes_without_on_mouse() {
    // Non-attach surfaces (ui-test-host, local terminals) keep the
    // engine-encoded path: press/motion/release become `Input` bytes and
    // buttonless "moved" reports are dropped, exactly like the TS core
    // with no `onMouse` callback.
    let mut c = core(false, false, true);
    c.write(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    measure(&mut c);
    c.pointer_down(&pointer(0, 5.0, 25.0, 1000.0), rect());
    c.pointer_move(&pointer(0, 15.0, 45.0, 1050.0), rect());
    let up = c.pointer_up(&pointer(0, 15.0, 45.0, 1100.0), rect());
    assert!(!up
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::MouseReport { .. })));
    // press + motion + release were engine-encoded onto the attach stream
    assert!(has_input(&up.effects));
    // a buttonless hover move emits nothing at all
    c.pointer_move(&pointer(-1, 30.0, 45.0, 1200.0), rect());
    let tick = c.tick();
    assert!(!tick.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::MouseReport { .. } | SurfaceEffect::Input { .. }
    )));
}

#[test]
fn shift_drag_selects_and_reports_text() {
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    c.write(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    measure(&mut c);
    let mut p = pointer(0, 2.0, 25.0, 2000.0);
    p.shift_key = true;
    c.pointer_down(&p, rect());
    p.client_x = 10.0;
    p.client_y = 65.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    let up = c.pointer_up(&p, rect());
    let text = up
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::SelectionChange { text } => text.clone(),
            _ => None,
        })
        .expect("selection_change");
    assert_eq!(text, "l5\nl6\nl7");
}

// ---- attach `MouseCapture` arbitration (issue #1635) ----------------------
//
// The TerminalAnsi attach stream carries no mode state, so the pane's
// mouse capture arrives as a host push (`set_mouse_capture`, fed from the
// `terminal_mouse_capture` bridge frame). `session.modes()` stays `none`
// on this path — these tests pin the §5.2/§5.4 selection-vs-report
// boundary on the flag alone, mirroring the engine-mode tests above.

fn mouse_report_actions(effects: &[SurfaceEffect]) -> Vec<&'static str> {
    effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::MouseReport { action, .. } => Some(*action),
            _ => None,
        })
        .collect()
}

fn selection_commits(effects: &[SurfaceEffect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, SurfaceEffect::SelectionCommit { .. }))
        .count()
}

#[test]
fn attach_capture_on_owns_drag_and_never_selects() {
    // `MouseCapture{enabled:true}` — the TUI owns the gesture: press,
    // motion and release go out as structured reports and no local
    // selection or commit is created (herdr TUI parity).
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    let _ = c.set_mouse_capture(Some(true));
    measure(&mut c);

    let down = c.pointer_down(&pointer(0, 2.0, 25.0, 2000.0), rect());
    assert_eq!(mouse_report_actions(&down.effects), ["press"]);
    assert!(!down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { .. })));

    c.pointer_move(&pointer(0, 10.0, 65.0, 2050.0), rect());
    let up = c.pointer_up(&pointer(0, 10.0, 65.0, 2100.0), rect());
    assert_eq!(mouse_report_actions(&up.effects), ["motion", "release"]);
    assert_eq!(selection_commits(&up.effects), 0);
    assert!(c.selection_range().is_none());
}

#[test]
fn attach_capture_off_keeps_drag_local_and_silent() {
    // `MouseCapture{enabled:false}` — the pane is not reporting: the drag
    // is a pure local selection. No structured report may leak to the
    // pane (the server would drop it, but the contract keeps the client
    // quiet too).
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    let _ = c.set_mouse_capture(Some(false));
    measure(&mut c);

    let down = c.pointer_down(&pointer(0, 2.0, 25.0, 2000.0), rect());
    assert!(mouse_report_actions(&down.effects).is_empty());
    c.pointer_move(&pointer(0, 10.0, 65.0, 2050.0), rect());
    let tick = c.tick();
    assert!(mouse_report_actions(&tick.effects).is_empty());
    let up = c.pointer_up(&pointer(0, 10.0, 65.0, 2100.0), rect());
    assert!(mouse_report_actions(&up.effects).is_empty());
    assert_eq!(selection_commits(&up.effects), 1);
}

#[test]
fn attach_capture_unknown_overlaps_until_the_push_arrives() {
    // §5.4: before the first `MouseCapture` frame (old herdr, non-attach
    // host) the surface forwards every event AND keeps the local
    // selection — the server drops reports the pane did not ask for.
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    // no engine mouse modes, no set_mouse_capture — capture unknown
    measure(&mut c);

    let down = c.pointer_down(&pointer(0, 2.0, 25.0, 2000.0), rect());
    assert_eq!(mouse_report_actions(&down.effects), ["press"]);
    assert!(down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { .. })));

    c.pointer_move(&pointer(0, 10.0, 65.0, 2050.0), rect());
    let tick = c.tick();
    assert!(mouse_report_actions(&tick.effects).contains(&"motion"));
    let up = c.pointer_up(&pointer(0, 10.0, 65.0, 2100.0), rect());
    assert!(mouse_report_actions(&up.effects).contains(&"release"));
    assert_eq!(selection_commits(&up.effects), 1);
}

#[test]
fn attach_shift_drag_selects_despite_capture_on() {
    // Shift+drag is the explicit host-selection override: it wins over
    // `MouseCapture{enabled:true}` (xterm/Ghostty baseline) and emits no
    // mouse reports at all.
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    let _ = c.set_mouse_capture(Some(true));
    measure(&mut c);

    let mut p = pointer(0, 2.0, 25.0, 2000.0);
    p.shift_key = true;
    let down = c.pointer_down(&p, rect());
    assert!(mouse_report_actions(&down.effects).is_empty());
    p.client_x = 10.0;
    p.client_y = 65.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    let tick = c.tick();
    assert!(mouse_report_actions(&tick.effects).is_empty());
    p.at = 2100.0;
    let up = c.pointer_up(&p, rect());
    assert!(mouse_report_actions(&up.effects).is_empty());
    assert_eq!(selection_commits(&up.effects), 1);
}

#[test]
fn reverse_drag_keeps_the_gesture_anchor() {
    // issue #427: dragging upward must keep the pointer-down cell as the
    // anchor across several moves — the normalized selection start is the
    // moving end, not the anchor.
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    c.write(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    measure(&mut c);
    let mut p = pointer(0, 10.0, 65.0, 2000.0);
    p.shift_key = true;
    c.pointer_down(&p, rect());
    p.client_x = 10.0;
    p.client_y = 25.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.client_x = 2.0;
    p.client_y = 5.0;
    p.at = 2100.0;
    c.pointer_move(&p, rect());
    p.at = 2150.0;
    let up = c.pointer_up(&p, rect());
    let text = up
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::SelectionChange { text } => text.clone(),
            _ => None,
        })
        .expect("selection_change");
    // anchor row 7 -> end row 4: the whole span survives the upward drag
    assert_eq!(text, "l4\nl5\nl6\nl7");
}

#[test]
fn selection_commit_follows_the_commit_paths_only() {
    // issue #440: `selection_commit` is the user-commit signal — emitted
    // once per pointer-up with a non-empty selection, right after
    // `selection_change`, and never for moves, ticks, cancels or clears.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.pointer_down(&pointer(0, 25.0, 105.0, 2000.0), rect());
    let moved = c.pointer_move(&pointer(0, 10.0, 45.0, 2050.0), rect());
    assert!(!moved
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionCommit { .. })));
    assert!(!c
        .tick()
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionCommit { .. })));
    let up = c.pointer_up(&pointer(0, 10.0, 45.0, 2100.0), rect());
    let commits: Vec<&str> = up
        .effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::SelectionCommit { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(commits.len(), 1);
    let notified = up
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::SelectionChange { text } => text.clone(),
            _ => None,
        })
        .expect("selection_change");
    assert_eq!(commits[0], notified.as_str());

    // a plain click commits nothing
    c.pointer_down(&pointer(0, 4.0, 45.0, 3000.0), rect());
    let click = c.pointer_up(&pointer(0, 4.0, 45.0, 3050.0), rect());
    assert!(!click
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionCommit { .. })));
    // clearSelection notifies but never commits
    c.pointer_down(&pointer(0, 25.0, 105.0, 3100.0), rect());
    c.pointer_move(&pointer(0, 10.0, 65.0, 3150.0), rect());
    c.pointer_up(&pointer(0, 10.0, 65.0, 3200.0), rect());
    assert!(c.selection_range().is_some());
    let cleared = c.clear_selection();
    assert!(cleared
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionChange { text: None })));
    assert!(!cleared
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionCommit { .. })));
}

fn fx_kinds(effects: &[SurfaceEffect]) -> Vec<&'static str> {
    effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::RenderSelectionFx { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect()
}

#[test]
fn selection_fx_enter_commit_clear_cancel() {
    // issue #441: transient selection-overlay responses — `enter` once per
    // freshly painted drag range, `commit` per committed selection,
    // `clear` carrying the just-cleared range, `cancel` when stored
    // coordinates lose their identity.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);

    // enter: first non-empty move only; later moves track geometry silently
    c.pointer_down(&pointer(0, 25.0, 45.0, 2000.0), rect());
    let first = c.pointer_move(&pointer(0, 30.0, 45.0, 2050.0), rect());
    assert_eq!(fx_kinds(&first.effects), vec!["enter"]);
    let second = c.pointer_move(&pointer(0, 50.0, 65.0, 2100.0), rect());
    assert!(fx_kinds(&second.effects).is_empty());
    // commit: once on release, after selection_commit
    let up = c.pointer_up(&pointer(0, 50.0, 65.0, 2150.0), rect());
    assert_eq!(fx_kinds(&up.effects), vec!["commit"]);
    let commit_at = up
        .effects
        .iter()
        .position(|e| matches!(e, SurfaceEffect::SelectionCommit { .. }))
        .expect("selection_commit");
    let fx_at = up
        .effects
        .iter()
        .position(|e| matches!(e, SurfaceEffect::RenderSelectionFx { .. }))
        .expect("render_selection_fx");
    assert!(fx_at > commit_at);

    // clearSelection: the fade-out carries the just-cleared range
    let cleared = c.clear_selection();
    assert_eq!(fx_kinds(&cleared.effects), vec!["clear"]);
    let range = cleared
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::RenderSelectionFx {
                kind: "clear",
                range,
            } => Some(range.clone()),
            _ => None,
        })
        .expect("clear range");
    assert!(range.is_some());
    assert!(c.selection_range().is_none());

    // a fresh pointerDown over a still-painted selection fades the old one
    c.pointer_down(&pointer(0, 10.0, 65.0, 3000.0), rect());
    c.pointer_move(&pointer(0, 30.0, 105.0, 3050.0), rect());
    c.pointer_up(&pointer(0, 30.0, 105.0, 3100.0), rect());
    let down = c.pointer_down(&pointer(0, 4.0, 85.0, 3200.0), rect());
    assert_eq!(fx_kinds(&down.effects), vec!["clear"]);

    // coordinate invalidation cancels any playing response
    c.host_scroll_changed(host_scroll(0, 0, 6));
    let invalidated = c.host_scroll_changed(host_scroll(0, 0, 99));
    assert_eq!(fx_kinds(&invalidated.effects), vec!["cancel"]);
}

fn host_scroll(offset: i64, max: i64, rows: i64) -> HostScrollInfo {
    HostScrollInfo {
        offset_from_bottom: offset,
        max_offset_from_bottom: max,
        viewport_rows: rows,
    }
}

#[test]
fn host_scroll_emits_viewport_shift_and_preserves_selection_text() {
    // issue #436/#1636: the host viewport moved server-side; the
    // projection shift is emitted while selection coordinates live in
    // logical kept-row space, so the copied text still names the same
    // content after the scroll and after pinned appends.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let mut p = pointer(0, 10.0, 65.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_y = 25.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    let up = c.pointer_up(&p, rect());
    let before = up
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::SelectionChange { text } => text.clone(),
            _ => None,
        })
        .expect("selection_change");
    assert!(!before.is_empty());

    // offset 2 of max 4 -> logical top = 2, shift = offset - max = -2
    let shifted = c.host_scroll_changed(host_scroll(2, 4, 6));
    assert!(shifted
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetViewportShift { shift: -2 })));
    // appends while pinned at an offset keep the same displayed content:
    // max grew 4 -> 7 and offset 2 -> 5, so the shift must not move
    let appended = c.host_scroll_changed(host_scroll(5, 7, 6));
    assert!(!appended
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetViewportShift { .. })));
    let text = c.get_selection_text();
    assert_eq!(text.value.as_str(), Some(before.as_str()));
}

#[test]
fn host_scroll_invalidates_selection_on_resize_or_prune() {
    // issue #436: a viewport-row change (reflow) or a shrinking max
    // (history pruned) makes stored coordinates untrustworthy — the
    // selection is dropped explicitly, not left highlighting wrong rows.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.host_scroll_changed(host_scroll(5, 4, 6));
    let mut p = pointer(0, 10.0, 65.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_y = 25.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert!(c.selection_range().is_some());

    let resized = c.host_scroll_changed(host_scroll(5, 4, 7));
    assert!(c.selection_range().is_none());
    assert!(resized
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { range: None })));
    assert!(resized
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionChange { text: None })));

    // re-select, then prune the history (max shrinks) -> invalidate again
    let mut p = pointer(0, 10.0, 65.0, 3000.0);
    c.pointer_down(&p, rect());
    p.client_y = 45.0;
    p.at = 3050.0;
    c.pointer_move(&p, rect());
    p.at = 3100.0;
    c.pointer_up(&p, rect());
    assert!(c.selection_range().is_some());
    let pruned = c.host_scroll_changed(host_scroll(3, 2, 7));
    assert!(c.selection_range().is_none());
    assert!(pruned
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionChange { text: None })));
}

#[test]
fn edge_auto_scroll_emits_scroll_request_until_pointer_returns() {
    // issue #433: a select drag parked on the bottom edge asks the host to
    // scroll via scroll_request each frame; overshoot scales the speed and
    // moving back inside disarms it.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.pointer_down(&pointer(0, 10.0, 25.0, 1000.0), rect());
    let parked = pointer(0, 10.0, 119.0, 1050.0);
    c.pointer_move(&parked, rect());
    let tick = c.tick();
    let req = tick
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::ScrollRequest { direction, lines } => Some((*direction, *lines)),
            _ => None,
        })
        .expect("scroll_request while parked at the edge");
    assert_eq!(req, ("down", 1));

    // pushed past the edge the speed scales with overshoot
    c.pointer_move(&pointer(0, 10.0, 145.0, 1100.0), rect());
    let tick = c.tick();
    let req = tick
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::ScrollRequest { direction, lines } => Some((*direction, *lines)),
            _ => None,
        })
        .expect("scroll_request with overshoot");
    assert_eq!(req, ("down", 2));

    // back inside the grid: no request, and the drag end tracks content
    c.pointer_move(&pointer(0, 10.0, 60.0, 1150.0), rect());
    let tick = c.tick();
    assert!(!tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollRequest { .. })));

    // pointerup ends the gesture: later ticks stay quiet
    c.pointer_up(&pointer(0, 10.0, 60.0, 1200.0), rect());
    assert!(!c
        .tick()
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollRequest { .. })));
}

fn scroll_requests(tick: &terminal_surface::CoreResult) -> Vec<(&'static str, u32)> {
    tick.effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::ScrollRequest { direction, lines } => Some((*direction, *lines)),
            _ => None,
        })
        .collect()
}

#[test]
fn edge_auto_scroll_is_frame_rate_independent() {
    // issue #1603: `tick_at` converts the per-tick edge rate into real
    // elapsed time — a 120 Hz display must scroll at the same lines/sec
    // as 60 Hz, not twice as fast.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.pointer_down(&pointer(0, 10.0, 25.0, 1000.0), rect());
    c.pointer_move(&pointer(0, 10.0, 119.0, 1050.0), rect());

    // untimed ticks: one rate step per tick (the historical cadence)
    let untimed: usize = (0..10).map(|_| scroll_requests(&c.tick()).len()).sum();
    assert_eq!(untimed, 10, "untimed tick keeps one step per tick");

    // timed ticks at ~120 Hz (8.33 ms): the same total rate spread over
    // twice as many ticks — about half emit per tick
    let mut now = 2000.0;
    let mut timed = 0usize;
    for _ in 0..10 {
        now += 1000.0 / 120.0;
        timed += scroll_requests(&c.tick_at(now)).len();
    }
    assert!(
        timed <= untimed && timed >= untimed / 2 - 1,
        "120 Hz timed ticks must not exceed the 60 Hz rate: {timed} vs {untimed}"
    );

    // parked pointer keeps scrolling — no new pointer_move needed
    now += 1000.0 / 120.0;
    assert!(!scroll_requests(&c.tick_at(now)).is_empty()
        || !scroll_requests(&c.tick_at(now + 50.0)).is_empty());
}

#[test]
fn edge_auto_scroll_stops_on_reentry_and_release_with_clock() {
    // issue #1603: the timed path stops exactly like the untimed one —
    // pointer back inside the grid, then mouse_up.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.pointer_down(&pointer(0, 10.0, 25.0, 1000.0), rect());
    c.pointer_move(&pointer(0, 10.0, 119.0, 1050.0), rect());
    assert!(!scroll_requests(&c.tick_at(1100.0)).is_empty());

    // back inside: edge disarms on the next pointer_move
    c.pointer_move(&pointer(0, 10.0, 60.0, 1150.0), rect());
    assert!(scroll_requests(&c.tick_at(1200.0)).is_empty());

    // re-arm, then release: gesture over, ticks stay quiet
    c.pointer_move(&pointer(0, 10.0, 119.0, 1250.0), rect());
    assert!(!scroll_requests(&c.tick_at(1300.0)).is_empty());
    c.pointer_up(&pointer(0, 10.0, 119.0, 1350.0), rect());
    assert!(scroll_requests(&c.tick_at(1400.0)).is_empty());
    assert!(scroll_requests(&c.tick_at(1500.0)).is_empty());
}

#[test]
fn edge_auto_scroll_requests_absolute_viewport_when_host_reports() {
    // issue #1636: once the host reports its viewport, edge auto-scroll
    // must request an absolute `pane.scroll` target — the same
    // `scroll_viewport_request` the keyboard scroll chords emit. A
    // relative `scroll_request` would fall back to a local engine
    // scroll that desyncs engine `viewport_top` from the projected
    // `viewport_top - shift`, painting selection on unrelated rows.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.host_scroll_changed(host_scroll(4, 10, 6));
    c.pointer_down(&pointer(0, 10.0, 25.0, 1000.0), rect());
    c.pointer_move(&pointer(0, 10.0, 119.0, 1050.0), rect());

    // offset 4, one line toward the bottom -> target 3; the host has not
    // reported the move yet, so the next tick repeats the same target
    let tick = c.tick_at(1100.0);
    let reqs: Vec<i64> = tick
        .effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::ScrollViewportRequest { rows } => Some(*rows),
            _ => None,
        })
        .collect();
    assert_eq!(reqs, vec![3]);
    assert!(!tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollRequest { .. })));

    let tick = c.tick_at(1116.7);
    assert!(tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollViewportRequest { rows: 3 })));
    assert!(!tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollRequest { .. })));

    // direction flip: one line up from offset 4 -> target 5
    c.pointer_move(&pointer(0, 10.0, 5.0, 1250.0), rect());
    let tick = c.tick_at(1300.0);
    assert!(tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollViewportRequest { rows: 5 })));
    assert!(!tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollRequest { .. })));

    // the target clamps at the reported max offset
    c.host_scroll_changed(host_scroll(10, 10, 6));
    let tick = c.tick_at(1350.0);
    assert!(!tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollViewportRequest { .. })));
}

#[test]
fn wheel_pixel_delta_accumulates_sub_line_remainder() {
    // issue #1603: pixel-precise deltas (trackpad) accumulate against
    // the cell height — 8 px events at a 20 px cell scroll one line
    // every third event instead of one line each (the "scroll too
    // fast" report).
    let mut c = core(false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);

    let wheel_lines = |t: &terminal_surface::CoreResult| -> i64 {
        t.effects
            .iter()
            .find_map(|e| match e {
                SurfaceEffect::Wheel { lines, .. } => Some(*lines as i64),
                _ => None,
            })
            .unwrap_or(0)
    };

    // two sub-line events: remainder 16 px < 20 px cell — no report
    c.wheel(&wheel_px(8.0), rect());
    c.tick();
    c.wheel(&wheel_px(8.0), rect());
    assert_eq!(wheel_lines(&c.tick()), 0);

    // third crosses the cell height: exactly one line, 4 px carried
    c.wheel(&wheel_px(8.0), rect());
    assert_eq!(wheel_lines(&c.tick()), 1);

    // the carried remainder keeps the long-run rate exact:
    // +8 → 12, +8 → 20 → one more line
    c.wheel(&wheel_px(8.0), rect());
    assert_eq!(wheel_lines(&c.tick()), 0);
    c.wheel(&wheel_px(8.0), rect());
    assert_eq!(wheel_lines(&c.tick()), 1);
}

#[test]
fn wheel_pixel_delta_reversal_resets_remainder() {
    // issue #1603: a direction flip discards the accumulated remainder
    // so the reversal responds on the first event, not after the old
    // remainder drains.
    let mut c = core(false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);

    let wheel_fx = |t: &terminal_surface::CoreResult| -> (bool, u32) {
        t.effects
            .iter()
            .find_map(|e| match e {
                SurfaceEffect::Wheel { direction, lines, .. } => {
                    Some((*direction == "down", *lines))
                }
                _ => None,
            })
            .unwrap_or((false, 0))
    };

    // +12 px remainder, then a -25 px reversal: without the reset the
    // net -13 px would stay sub-line; with it, -25 px scrolls one
    // line up immediately.
    c.wheel(&wheel_px(12.0), rect());
    c.tick();
    c.wheel(&wheel_px(-25.0), rect());
    let (down, lines) = wheel_fx(&c.tick());
    assert!(!down && lines == 1, "reversal must scroll up one line");
}

#[test]
fn wheel_line_delta_keeps_discrete_quantization() {
    // issue #1603: LineDelta stays line-quantized — small pixel
    // magnitudes still mean whole lines (a wheel notch never waits
    // for an accumulator).
    let mut c = core(false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.wheel(&wheel(-5.0), rect());
    let lines = c
        .tick()
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::Wheel { lines, .. } => Some(*lines),
            _ => None,
        })
        .expect("line delta reports immediately");
    assert_eq!(lines, 1);
}

fn wheel(dy: f64) -> WheelInput {
    WheelInput {
        delta_x: 0.0,
        delta_y: dy,
        pixel_delta: false,
        shift_key: false,
        ctrl_key: false,
        alt_key: false,
        client_x: 10.0,
        client_y: 10.0,
    }
}

/// Pixel-precise wheel delta (trackpad / `PixelDelta`) — issue #1603.
fn wheel_px(dy: f64) -> WheelInput {
    WheelInput {
        pixel_delta: true,
        ..wheel(dy)
    }
}

#[test]
fn wheel_with_on_wheel_reports_to_host_instead_of_local_scroll() {
    // issue #638: an attach-bound surface must hand wheel gestures to the
    // host (`SurfaceEffect::Wheel` → AttachScroll / `pane.scroll`) — the
    // TS `onWheel` contract — never scroll the engine's local viewport.
    // issue #213: the report is coalesced to one per frame — `wheel`
    // accumulates and `tick` emits the single `Wheel` effect.
    let mut c = core(false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.wheel(&wheel(-120.0), rect());
    // the gesture itself only schedules a frame — no immediate report
    assert!(!r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Wheel { .. })));
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Schedule)));
    let t = c.tick();
    let report = t
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::Wheel {
                direction,
                lines,
                modifiers,
                ..
            } => Some((*direction, *lines, *modifiers)),
            _ => None,
        })
        .expect("wheel host report");
    assert_eq!(report.0, "up");
    assert_eq!(report.1, 3); // 120px / 40px-per-line
                             // the local engine viewport must not have moved
    assert!(!t
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Scroll { .. })));
}

#[test]
fn wheel_events_coalesce_to_one_report_with_net_lines() {
    // issue #213: inertial scrolling emits many wheel events per frame —
    // they must collapse into a single host report carrying the net line
    // count (the TS `wheelAccum` + rAF flush), not one frame each.
    let mut c = core(false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    for _ in 0..5 {
        c.wheel(&wheel(-120.0), rect());
        c.wheel(&wheel(-40.0), rect());
    }
    // opposite-direction deltas in the same frame subtract
    c.wheel(&wheel(80.0), rect());
    let t = c.tick();
    let reports: Vec<(String, u32)> = t
        .effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::Wheel {
                direction, lines, ..
            } => Some((direction.to_string(), *lines)),
            _ => None,
        })
        .collect();
    // 5 * (3 + 1) - 2 = 18 lines up, exactly one report
    assert_eq!(reports, vec![("up".to_string(), 18)]);
    // the accumulator is spent — the next frame reports nothing
    let t2 = c.tick();
    assert!(!t2
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Wheel { .. })));
}

#[test]
fn wheel_deltas_that_cancel_emit_no_report() {
    // issue #213: a frame whose wheel deltas net to zero scrolls
    // nowhere — no host report (the TS `pending.lines === 0` early
    // return).
    let mut c = core(false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.wheel(&wheel(-120.0), rect());
    c.wheel(&wheel(120.0), rect());
    let t = c.tick();
    assert!(!t
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Wheel { .. })));
}

#[test]
fn wheel_without_on_wheel_scrolls_local_history() {
    // The fallback for non-attach surfaces (ui-test-host, local
    // terminals): wheel scrolls the engine's kept history.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.wheel(&wheel(-120.0), rect());
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Scroll { .. })));
    assert!(!r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Wheel { .. })));
}

#[test]
fn wheel_under_mouse_reporting_encodes_button_reports() {
    // A program that enabled mouse reporting owns the wheel: the gesture
    // is encoded as wheel-button press/release input bytes for the pty,
    // never a scroll and never a host scroll report (issue #638
    // contract — same as the TS surface).
    let mut c = core(false, false, true);
    c.write(b"\x1b[?1000h\x1b[?1006h");
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.wheel(&wheel(-120.0), rect());
    assert!(!r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Wheel { .. })));
    assert!(!r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::Scroll { .. })));
    // press + release for the wheel button reach the attach stream
    let inputs = r
        .effects
        .iter()
        .filter(|e| matches!(e, SurfaceEffect::Input { .. }))
        .count();
    assert_eq!(inputs, 2, "wheel press + release input reports");
}

#[test]
fn read_only_suppresses_input_but_not_selection() {
    let mut c = core(true, false, false);
    measure(&mut c);
    let down = c.key_down(&terminal_surface::KeyInput {
        code: "KeyC".into(),
        key: "c".into(),
        key_code: 67,
        repeat: false,
        shift_key: false,
        ctrl_key: true,
        alt_key: false,
        meta_key: false,
        is_composing: false,
    });
    assert!(!has_input(&down.effects));
    // selection is a local view concern — still allowed
    c.pointer_down(&pointer(0, 5.0, 25.0, 1.0), rect());
    let up = c.pointer_up(&pointer(0, 15.0, 25.0, 2.0), rect());
    assert!(up
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionChange { .. })));
}

#[test]
fn composition_commit_sends_utf8_and_hides_view() {
    let mut c = core(false, false, false);
    measure(&mut c);
    c.composition_start();
    assert!(c.composition_active());
    let end = c.composition_end("に");
    assert!(!c.composition_active());
    let kinds: Vec<&str> = end
        .effects
        .iter()
        .map(|e| match e {
            SurfaceEffect::ImeViewHide => "hide",
            SurfaceEffect::ImeAnchor { .. } => "anchor",
            SurfaceEffect::Input { .. } => "input",
            SurfaceEffect::ImeView { .. } => "view",
            _ => "other",
        })
        .collect();
    // hide + clear anchor precede the committed bytes
    let input_at = kinds.iter().position(|k| *k == "input").unwrap();
    assert!(kinds[..input_at].contains(&"hide"));
    assert!(end.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::Input { hex } if hex == "e381ab"
    )));
}

/// Latest `ImeAnchor` rect and `ImeView` origins in an effect list —
/// the geometry the host latches for the candidate window and the
/// preedit mirror (issue #1644).
fn ime_geometry(effects: &[SurfaceEffect]) -> (Option<terminal_surface::RectJson>, Vec<(f64, f64)>) {
    let mut anchor = None;
    let mut views = Vec::new();
    for e in effects {
        match e {
            SurfaceEffect::ImeAnchor { rect } => anchor = rect.clone(),
            SurfaceEffect::ImeView { left, top, .. } => views.push((*left, *top)),
            _ => {}
        }
    }
    (anchor, views)
}

#[test]
fn composition_geometry_stays_quiet_while_caret_is_still() {
    // issue #1644: the per-tick refresh re-derives the anchor but must
    // not re-emit while the caret cell and metrics are unchanged.
    let mut c = core(false, false, false);
    measure(&mut c);
    c.tick();
    c.composition_start();
    for _ in 0..3 {
        let t = c.tick();
        assert!(
            !t.effects.iter().any(|e| matches!(
                e,
                SurfaceEffect::ImeAnchor { .. }
                    | SurfaceEffect::ImeView { .. }
                    | SurfaceEffect::ImeViewHide
            )),
            "unchanged composition geometry must not re-emit: {:?}",
            t.effects
        );
    }
}

#[test]
fn composition_anchor_follows_caret_motion_while_composing() {
    // issue #1644: output moving the caret mid-composition re-anchors
    // the candidate window and preedit mirror. `cursor_state` reads
    // the last rendered frame, so allow a couple of ticks for the
    // moved cursor to reach the refresh.
    let mut c = core(false, false, false);
    measure(&mut c);
    c.write(b"first\r\nsecond");
    // Render once so `cursor_state` reports the real caret cell —
    // the scene's collect/frame effects do this in production.
    c.with_engine(|s| {
        let _ = s.frame(false, |_, _| {});
    });
    c.tick();
    let start = c.composition_start();
    let (start_anchor, start_views) = ime_geometry(&start.effects);
    assert!(start_anchor.is_some(), "composition_start emits an anchor");
    assert!(!start_views.is_empty(), "composition_start emits a view");
    // Move the caret down one row, then advance the engine's render
    // state the way the scene's `RenderCollect`/`RenderFrame` effects
    // do (`cursor_state` reads the last rendered frame).
    c.write(b"\r\nthird");
    c.with_engine(|s| {
        let _ = s.frame(false, |_, _| {});
    });
    let moved = c.tick();
    let (anchor, views) = ime_geometry(&moved.effects);
    let anchor = anchor.expect("caret motion re-emits ImeAnchor");
    assert_ne!(
        Some(anchor),
        start_anchor,
        "anchor rect must move with the caret"
    );
    assert!(
        views.iter().any(|(left, top)| {
            start_views
                .iter()
                .all(|(sl, st)| (*left, *top) != (*sl, *st))
        }),
        "ImeView origin must move with the caret"
    );
    // and the composition still ends cleanly afterwards
    let end = c.composition_end("x");
    assert!(end
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ImeViewHide)));
}

#[test]
fn composition_anchor_follows_cell_metrics_on_resize() {
    // issue #1644: a font-size/metrics change mid-composition changes
    // cell_w/cell_h — the latched rect must be re-derived even when the
    // caret cell itself does not move.
    let mut c = core(false, false, false);
    measure(&mut c);
    c.tick();
    let start = c.composition_start();
    let (start_anchor, _) = ime_geometry(&start.effects);
    assert!(start_anchor.is_some());
    // double the cell metrics (font-size chord equivalent)
    c.measure(MeasureInput {
        host_width: 400.0,
        host_height: 240.0,
        advance: 20.0,
        probe_line_height: 40.0,
        dpr: 1.0,
    });
    let mut anchor = None;
    let mut views = Vec::new();
    for _ in 0..4 {
        let t = c.tick();
        let (a, v) = ime_geometry(&t.effects);
        if a.is_some() {
            anchor = a;
        }
        views.extend(v);
        if anchor.is_some() {
            break;
        }
    }
    let anchor = anchor.expect("metrics change re-emits ImeAnchor");
    assert_ne!(
        Some(anchor),
        start_anchor,
        "anchor rect must reflect the new cell metrics"
    );
    assert!(!views.is_empty(), "ImeView re-emits with new metrics");
}

#[test]
fn disposed_core_is_inert() {
    let mut c = core(false, false, false);
    c.dispose();
    assert!(c.is_disposed());
    assert!(c.tick().effects.is_empty());
    assert!(c.scroll_to_bottom().effects.is_empty());
}

#[test]
fn commit_settles_after_release_during_scroll_flush() {
    // issue #639: releasing a select drag while `pane.scroll` flushes are in
    // flight defers the commit until the viewport version goes quiet; the
    // committed text tracks the final selection range, not the stale
    // pre-flush one that dropped the bottom rows.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    // drag onto the top edge so tick() emits an absolute
    // scroll_viewport_request (issue #1636: with a host viewport the
    // edge auto-scroll never falls back to a relative scroll_request)
    c.pointer_down(&pointer(0, 2.0, 105.0, 2000.0), rect());
    c.pointer_move(&pointer(0, 10.0, 5.0, 2050.0), rect());
    let tick = c.tick();
    assert!(tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollViewportRequest { rows: 1 })));
    assert!(!tick
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::ScrollRequest { .. })));
    let stale = c.get_selection_text();

    // release mid-flush: no synchronous commit
    let up = c.pointer_up(&pointer(0, 10.0, 5.0, 2100.0), rect());
    assert!(!up
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionCommit { .. })));
    assert!(!up
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionChange { .. })));

    // the in-flight scroll lands mid-settle: still no commit — and the
    // matching viewport frame must arrive before the engine row space
    // the new metrics describe is readable (issue #1636)
    c.host_scroll_changed(host_scroll(1, 4, 6));
    c.write(b"");
    let mid = c.tick();
    assert!(!mid
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionCommit { .. })));

    // quiet ticks land the commit exactly once, with the final text
    let mut committed = None;
    for _ in 0..20 {
        let t = c.tick();
        if let Some(SurfaceEffect::SelectionCommit { text }) = t
            .effects
            .iter()
            .find(|e| matches!(e, SurfaceEffect::SelectionCommit { .. }))
        {
            committed = Some(text.clone());
            break;
        }
    }
    let committed = committed.expect("deferred selection_commit");
    let final_text = c.get_selection_text();
    assert_eq!(
        committed,
        final_text
            .value
            .as_str()
            .expect("selection text")
            .to_string()
    );
    assert_ne!(
        committed,
        stale.value.as_str().expect("stale text").to_string()
    );
}

#[test]
fn focus_report_follows_mode_1004() {
    let mut c = core(false, false, false);
    c.write(b"\x1b[?1004h");
    let on = c.report_focus(true);
    assert!(on.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::Input { hex } if hex == "1b5b49"
    )));
    let off = c.report_focus(false);
    assert!(off.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::Input { hex } if hex == "1b5b4f"
    )));
}

/* ---------------- issue #751: pane links ---------------------------- */

use terminal_surface::LinkRegion;

#[test]
fn link_regions_install_and_clear_hover() {
    let mut c = core(false, true, true);
    measure(&mut c);
    assert!(!c.link_hover_active());
    c.set_link_regions(vec![LinkRegion {
        row: 1,
        start_col: 2,
        end_col: 5,
    }]);
    assert!(c.link_hover_active());
    c.set_link_regions(Vec::new());
    assert!(!c.link_hover_active());
}

#[test]
fn link_press_suppresses_gesture_and_release_activates() {
    // The TS `onLinkPointerDown`/`onLinkPointerUp` pair: a primary
    // press inside a resolved region emits LinkPress (focus + capture)
    // and starts NO drag/selection/mouse report; release on the same
    // viewport cell emits LinkActivate.
    let mut c = core(false, true, true);
    c.write(b"\x1b[?1000h\x1b[?1006h"); // mouse reporting on
    measure(&mut c);
    c.set_link_regions(vec![LinkRegion {
        row: 1,
        start_col: 2,
        end_col: 5,
    }]);

    // cell (3,1) → client (35,30)
    let down = c.pointer_down(&pointer(0, 35.0, 30.0, 1000.0), rect());
    assert!(down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkPress { col: 3, row: 1 })));
    assert!(!down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { .. })));
    assert!(!down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::MouseReport { .. })));
    assert!(c.link_gesture_pending());

    // motion mid-gesture is swallowed — no hover/drag output
    let mv = c.pointer_move(&pointer(0, 45.0, 30.0, 1050.0), rect());
    assert!(!mv
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::MouseReport { .. })));

    // release on a different cell ends the gesture without activating
    let up_far = c.pointer_up(&pointer(0, 75.0, 30.0, 1100.0), rect());
    assert!(!up_far
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkActivate { .. })));
    assert!(!c.link_gesture_pending());

    // press + release on the same cell activates
    let down2 = c.pointer_down(&pointer(0, 35.0, 30.0, 2000.0), rect());
    assert!(down2
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkPress { col: 3, row: 1 })));
    let up = c.pointer_up(&pointer(0, 35.0, 30.0, 2100.0), rect());
    assert!(up
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkActivate { col: 3, row: 1 })));
    assert!(!c.link_gesture_pending());
}

#[test]
fn link_press_outside_region_selects_normally() {
    // A press outside every region keeps the ordinary selection/mouse
    // path — links only intercept presses they cover.
    let mut c = core(false, true, true);
    measure(&mut c);
    c.set_link_regions(vec![LinkRegion {
        row: 1,
        start_col: 2,
        end_col: 5,
    }]);
    // cell (10,3) → client (105,70): outside the region
    let down = c.pointer_down(&pointer(0, 105.0, 70.0, 1000.0), rect());
    assert!(!down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkPress { .. })));
    assert!(down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { .. })));
    assert!(!c.link_gesture_pending());
}

#[test]
fn cursor_blink_arms_toggles_and_disarms() {
    let mut c = core(false, true, true);
    measure(&mut c);
    // att610 cursor-blink mode (?12) — the DOM `blink_arm` contract.
    c.write(b"\x1b[5 qhello");
    c.with_engine(|s| {
        let _ = s.frame_all(false, |_, _| {});
    });
    let t = c.tick();
    assert!(
        t.effects
            .iter()
            .any(|e| matches!(e, SurfaceEffect::BlinkArm { .. })),
        "blinking cursor did not arm the blink timer: {:?}",
        t.effects
    );
    let visible = |effects: &[SurfaceEffect]| {
        effects.iter().find_map(|e| match e {
            SurfaceEffect::RenderSetCursorVisible { visible } => Some(*visible),
            _ => None,
        })
    };
    assert_eq!(visible(&t.effects), Some(true), "blink phase starts lit");

    // Host timeout → phase flips → next tick hides the cursor and
    // re-arms while the mode stays on.
    c.blink_toggle();
    let t2 = c.tick();
    assert_eq!(visible(&t2.effects), Some(false));
    assert!(t2
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::BlinkArm { .. })));

    // Mode off → disarm and the phase resets to visible.
    c.write(b"\x1b[0 q");
    c.with_engine(|s| {
        let _ = s.frame_all(false, |_, _| {});
    });
    let t3 = c.tick();
    assert!(t3
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::BlinkDisarm)));
    assert_eq!(visible(&t3.effects), Some(true));
}

#[test]
fn hyperlink_uri_query_and_press_without_regions() {
    // OSC 8 cells carry no `pane.link.resolve` regions by design —
    // the local engine's hyperlink refs stand in for `in_link_region`
    // (issue #1374). Activation still flows through `LinkActivate` →
    // `pane.link.activate`.
    let mut c = core(false, true, true);
    c.write(b"\x1b]8;;https://example.com\x1b\\LINK\x1b]8;;\x1b\\ tail");
    measure(&mut c);

    // the query reports the URI at link cells, null on plain text
    let r = c.hyperlink_uri_at_viewport(0, 0);
    assert_eq!(r.value.as_str(), Some("https://example.com"));
    assert!(c.hyperlink_uri_at_viewport(5, 0).value.is_null());

    // the host-installed hover flag joins `link_hover_active`
    assert!(!c.link_hover_active());
    assert_eq!(c.set_link_hover_local(true).value.as_bool(), Some(true));
    assert!(c.link_hover_active());
    assert_eq!(c.set_link_hover_local(false).value.as_bool(), Some(true));
    assert!(!c.link_hover_active());
    assert_eq!(c.set_link_hover_local(false).value.as_bool(), Some(false));

    // press on the hyperlink cell suppresses the selection gesture and
    // release on the same cell activates — no regions installed.
    let down = c.pointer_down(&pointer(0, 5.0, 10.0, 1000.0), rect());
    assert!(down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkPress { col: 0, row: 0 })));
    assert!(!down
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { .. })));
    assert!(c.link_gesture_pending());
    let up = c.pointer_up(&pointer(0, 5.0, 10.0, 1100.0), rect());
    assert!(up
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkActivate { col: 0, row: 0 })));

    // a press on the plain tail selects normally
    let down2 = c.pointer_down(&pointer(0, 65.0, 10.0, 2000.0), rect());
    assert!(!down2
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::LinkPress { .. })));
    assert!(down2
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { .. })));
}

// ---- scrollback copy mode (issue #1265) -------------------------------------

use terminal_surface::scrollback_mode::CopyKey;

#[test]
fn scrollback_copy_mode_roundtrip_through_core() {
    let mut c = core(false, true, true);
    measure(&mut c);
    for i in 0..40 {
        c.write(format!("row {i:02}\r\n").as_bytes());
    }
    assert!(!c.scrollback_active());

    // entry emits the mode effect and activates
    let r = c.enter_scrollback_mode();
    assert!(r.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::ScrollbackMode { active: true }
    )));
    assert!(c.scrollback_active());
    let snap = c.scrollback_snapshot().expect("active snapshot");
    assert!(snap.viewport_top <= snap.cursor_row);

    // motion produces scroll/invalidate effects, snapshot tracks the cursor
    let before = c.scrollback_snapshot().unwrap().cursor_row;
    let r = c.scrollback_key(&CopyKey::Char('k'));
    assert!(!r.effects.is_empty());
    let after = c.scrollback_snapshot().unwrap().cursor_row;
    assert!(after < before, "cursor {before} -> {after}");

    // /row 07 Enter — unique logical-line match; y yanks it and exits
    c.scrollback_key(&CopyKey::Char('/'));
    for ch in "row 07".chars() {
        c.scrollback_key(&CopyKey::Char(ch));
    }
    c.scrollback_key(&CopyKey::Named("Enter"));
    let snap = c.scrollback_snapshot().unwrap();
    assert!(snap.bar.is_some(), "search status bar expected");
    assert!(!snap.matches.is_empty(), "search matches expected");

    let mut yanked = None;
    for e in c.scrollback_key(&CopyKey::Char('y')).effects {
        if let SurfaceEffect::ScrollbackYank { text } = e {
            yanked = Some(text);
        }
    }
    let text = yanked.expect("yank effect");
    assert!(text.contains("row 07"), "yank text was {text:?}");
    assert!(!c.scrollback_active());
    assert!(c.scrollback_snapshot().is_none());
}

#[test]
fn scrollback_frame_reconciles_non_key_updates() {
    let mut c = core(false, true, true);
    measure(&mut c);
    for i in 0..40 {
        c.write(format!("stable {i:02}\r\n").as_bytes());
    }
    c.enter_scrollback_mode();
    // a selection anchored in scrollback survives growth (tracked pins
    // remap deterministically) but drops when its row is discarded
    for _ in 0..6 {
        c.scrollback_key(&CopyKey::Char('k'));
    }
    c.scrollback_key(&CopyKey::Char('v'));
    assert!(c.scrollback_snapshot().unwrap().selection.is_some());
    for _ in 0..30 {
        c.write(b"growth row\r\n");
    }
    let _ = c.scrollback_frame();
    assert!(c.scrollback_snapshot().unwrap().selection.is_some());
    // ED 3 discards the scrollback pages the anchor points into
    c.write(b"\x1b[3J");
    let _ = c.scrollback_frame();
    assert!(c.scrollback_snapshot().unwrap().selection.is_none());
}

#[test]
fn scrollback_entry_clears_live_selection() {
    // herdr enter_copy_mode drops any live text selection — the copy
    // selection is the only selection while the mode is active.
    let mut c = core(false, true, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    c.write(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    for i in 0..40 {
        c.write(format!("row {i:02}\r\n").as_bytes());
    }
    measure(&mut c);
    let mut p = pointer(0, 2.0, 25.0, 2000.0);
    p.shift_key = true;
    c.pointer_down(&p, rect());
    p.client_x = 10.0;
    p.client_y = 65.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert!(c.selection_range().is_some(), "precondition: live selection");

    let r = c.enter_scrollback_mode();
    assert!(c.scrollback_active());
    assert!(c.selection_range().is_none(), "entry must drop the selection");
    assert!(r.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::RenderSetSelection { range: None }
    )));
}

/* ---------------- issue #1255: keyboard scroll / selection chords ------- */

fn key(code: &str, key: &str, shift: bool, ctrl: bool, meta: bool) -> terminal_surface::KeyInput {
    // DOM `keyCode` values the encoder may consult on the fall-through path
    let key_code = match code {
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "KeyA" => 65,
        "KeyJ" => 74,
        _ => 0,
    };
    terminal_surface::KeyInput {
        code: code.into(),
        key: key.into(),
        key_code,
        repeat: false,
        shift_key: shift,
        ctrl_key: ctrl,
        alt_key: false,
        meta_key: meta,
        is_composing: false,
    }
}

fn viewport_rows(effects: &[SurfaceEffect]) -> Vec<i64> {
    effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::ScrollViewportRequest { rows } => Some(*rows),
            _ => None,
        })
        .collect()
}

fn prevent_default(effects: &[SurfaceEffect]) -> bool {
    effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::PreventDefault))
}

#[test]
fn non_mac_shift_page_chords_request_viewport_scroll() {
    // Ghostty's non-mac table: Shift+Page/Home/End scroll the viewport —
    // the request goes to the host's authoritative viewport, and the
    // next press only differs after the host reports the move back.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let up = c.key_down(&key("PageUp", "PageUp", true, false, false));
    assert!(prevent_default(&up.effects));
    // one viewport (6 rows) clamped to the 4 kept scrollback rows
    assert_eq!(viewport_rows(&up.effects), vec![4]);
    // the host moves the viewport and reports back; PageDown now targets 0
    c.host_scroll_changed(host_scroll(4, 4, 6));
    let down = c.key_down(&key("PageDown", "PageDown", true, false, false));
    assert_eq!(viewport_rows(&down.effects), vec![0]);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    // Home/End jump to the extremes — each needs the host's report of
    // the previous request before the next chord sees a new offset
    let home = c.key_down(&key("Home", "Home", true, false, false));
    assert_eq!(viewport_rows(&home.effects), vec![4]);
    c.host_scroll_changed(host_scroll(4, 4, 6));
    let end = c.key_down(&key("End", "End", true, false, false));
    assert_eq!(viewport_rows(&end.effects), vec![0]);
}

#[test]
fn ctrl_shift_a_selects_all_on_non_mac() {
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.key_down(&key("KeyA", "a", true, true, false));
    assert!(prevent_default(&r.effects));
    let text = r
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::SelectionChange { text } => text.clone(),
            _ => None,
        })
        .expect("selection_change");
    assert_eq!(text, "l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9");
}

#[test]
fn mac_super_chords_scroll_and_select() {
    // Ghostty's mac table: super (Cmd) + Page/Home/End scroll,
    // super+j scrolls to the selection, super+a selects all.
    let mut c = core_platform(false, false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let page = c.key_down(&key("PageUp", "PageUp", false, false, true));
    assert!(prevent_default(&page.effects));
    assert_eq!(viewport_rows(&page.effects), vec![4]);
    let home = c.key_down(&key("Home", "Home", false, false, true));
    assert_eq!(viewport_rows(&home.effects), vec![4]);
    // super+a selects everything; super+j then scrolls to the selection
    c.key_down(&key("KeyA", "a", false, false, true));
    let j = c.key_down(&key("KeyJ", "j", false, false, true));
    assert!(prevent_default(&j.effects));
    // unbound super chords stay platform shortcuts — nothing reaches
    // the pane and nothing is consumed as a pane op
    let unbound = c.key_down(&key("KeyJ", "j", true, false, true));
    assert!(unbound.effects.is_empty());
}

#[test]
fn shift_arrows_adjust_selection_head() {
    // `adjust_selection` moves the selection's *head*; the anchor stays.
    // With select-all the head sits at the last cell, so Shift+Left
    // pulls the moving end one column back.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    c.select_all();
    let adj = c.key_down(&key("ArrowLeft", "ArrowLeft", true, false, false));
    assert!(prevent_default(&adj.effects));
    // the head moved one cell left; the anchor stayed at the origin
    let range = adj
        .effects
        .iter()
        .find_map(|e| match e {
            SurfaceEffect::RenderSetSelection { range } => range.clone(),
            _ => None,
        })
        .expect("adjusted render_set_selection");
    assert_eq!(range.end.x, 18);
    assert_eq!(range.end.y, 9);
    assert_eq!(range.start.x, 0);
    assert_eq!(range.start.y, 0);
}

#[test]
fn selection_gated_chords_fall_through_without_selection() {
    // Ghostty `performable`: shift+arrow with no selection encodes to
    // the pane like any other key — the encoder's own PreventDefault +
    // Input bytes, never a chord-consumed empty result.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.key_down(&key("ArrowLeft", "ArrowLeft", true, false, false));
    assert!(has_input(&r.effects), "shift+arrow must reach the pane");
    // scroll_to_selection likewise: super+j with no selection is a
    // platform shortcut, not a pane op — it produces no effects at all
    // on mac (the meta early-return), matching Ghostty's `return false`
    let mut mac = core_platform(false, false, false, true);
    let j = mac.key_down(&key("KeyJ", "j", false, false, true));
    assert!(j.effects.is_empty());
}

#[test]
fn read_only_gates_scroll_chords_but_not_selection() {
    // Scroll chords respect read_only like the wheel path; selection is
    // view state and still runs.
    let mut c = core(true, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let scroll = c.key_down(&key("PageUp", "PageUp", true, false, false));
    assert!(viewport_rows(&scroll.effects).is_empty());
    let all = c.select_all();
    assert!(all
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionChange { text: Some(_) })));
}

/* ------------- issue #1360: chords resolve through the effective registry - */

fn patched_registry(patch: &str) -> keybinds::RegistryFile {
    let (ops, warnings) = keybinds::parse_overrides(patch);
    assert!(warnings.is_empty(), "{warnings:?}");
    let (merged, warnings) = keybinds::merge_overrides(&keybinds::default_registry(), &ops);
    assert!(warnings.is_empty(), "{warnings:?}");
    merged
}

fn core_with_registry(registry: keybinds::RegistryFile) -> SurfaceCore {
    SurfaceCore::<GhosttySession>::with_session(
        SessionOptions {
            cols: 20,
            rows: 6,
            scrollback_lines: Some(50),
            ..Default::default()
        },
        SurfaceParams {
            colors: colors(),
            font_family: "monospace".into(),
            font_size: 10.0,
            line_height: None,
            read_only: false,
            has_on_mouse: false,
            has_on_wheel: false,
            is_mac: false,
            keybinds_leg: "electron",
            keybinds: registry,
        },
    )
    .unwrap()
}

fn input_hexes(effects: &[SurfaceEffect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::Input { hex } => Some(hex.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn send_text_binding_delivers_bytes_through_the_input_path() {
    // `terminal.send_text` is the registry's text-delivery action: the
    // payload goes through the same emit path as encoded keys — once,
    // gated by read_only like every other input.
    let registry = patched_registry(
        r#"{"version":1,"bindings":[
            {"action":"terminal.send_text","op":"bind",
             "trigger":{"key":"F13"},"send":{"text":"\u001b[200~"}}
        ]}"#,
    );
    let mut c = core_with_registry(registry);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.key_down(&key("F13", "F13", false, false, false));
    assert!(prevent_default(&r.effects));
    // ESC[200~ — bracketed-paste start, delivered exactly once
    assert_eq!(input_hexes(&r.effects), vec!["1b5b3230307e".to_string()]);
}

#[test]
fn user_bind_rechords_and_unbind_releases_terminal_actions() {
    let registry = patched_registry(
        r#"{"version":1,"bindings":[
            {"action":"terminal.scroll_page_up","op":"bind",
             "trigger":{"key":"F14","mods":{"shift":true}}},
            {"action":"terminal.scroll_page_up","op":"unbind",
             "trigger":{"key":"PageUp","os":"other",
                        "mods":{"meta":false,"ctrl":false,"alt":false,"shift":true}}}
        ]}"#,
    );
    let mut c = core_with_registry(registry);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    // the remapped chord scrolls a page
    let remapped = c.key_down(&key("F14", "F14", true, false, false));
    assert!(prevent_default(&remapped.effects));
    assert_eq!(viewport_rows(&remapped.effects), vec![4]);
    // the released chord falls through to the encoder — input bytes,
    // never a viewport request
    let released = c.key_down(&key("PageUp", "PageUp", true, false, false));
    assert!(viewport_rows(&released.effects).is_empty());
    assert!(has_input(&released.effects));
}

/* ---------------- issue #1275: paste_from_selection ---------------- */

#[test]
fn paste_selection_chord_emits_selection_paste() {
    // macOS super+shift+v and non-mac shift+Insert resolve through the
    // registry to a host-side selection-clipboard request — the core
    // carries no text and never falls through to the encoder.
    let mut mac = core_platform(false, false, false, true);
    mac.write(b"l0\r\nl1\r\nl2");
    measure(&mut mac);
    let r = mac.key_down(&key("KeyV", "v", true, false, true));
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionPaste)));
    assert!(prevent_default(&r.effects));
    assert!(input_hexes(&r.effects).is_empty());

    let mut other = core(false, false, false);
    other.write(b"l0\r\nl1\r\nl2");
    measure(&mut other);
    let r = other.key_down(&key("Insert", "Insert", true, false, false));
    assert!(r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionPaste)));
    assert!(prevent_default(&r.effects));
}

#[test]
fn paste_selection_respects_read_only() {
    // read_only gates the pane write like every other pane op — the
    // selection_paste request never reaches the host.
    let mut c = core_platform(true, false, false, true);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    let r = c.key_down(&key("KeyV", "v", true, false, true));
    assert!(!r
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::SelectionPaste)));
}

fn selection_pastes(effects: &[SurfaceEffect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, SurfaceEffect::SelectionPaste))
        .count()
}

#[test]
fn middle_click_requests_a_selection_paste() {
    // Ghostty's `middle_click_action` primary-paste side effect: every
    // middle press on the grid requests the selection paste, gated by
    // `read_only` like other pane-writing gestures.
    let mut c = core_platform(false, false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.pointer_down(&pointer(1, 10.0, 25.0, 1000.0), rect());
    assert_eq!(selection_pastes(&r.effects), 1);
    assert!(input_hexes(&r.effects).is_empty());

    let mut ro = core_platform(true, false, false, true);
    ro.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut ro);
    let gated = ro.pointer_down(&pointer(1, 10.0, 25.0, 1000.0), rect());
    assert_eq!(selection_pastes(&gated.effects), 0);
}


/* ------------- issue #1276: write_*_file emit=copy ------------- */

fn write_file_texts(effects: &[SurfaceEffect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::WriteFile { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn write_screen_file_chord_dumps_the_screen() {
    // Ghostty `super+ctrl+shift+j` → `write_screen_file(copy,plain)`:
    // the visible screen's canonical text reaches the host as a
    // `WriteFile` effect — an explicit copy, never pane input.
    let mut c = core_platform(false, false, false, true);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    let r = c.key_down(&key("KeyJ", "j", true, true, true));
    assert!(prevent_default(&r.effects));
    let texts = write_file_texts(&r.effects);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("l0"));
    assert!(texts[0].contains("l2"));
    assert!(input_hexes(&r.effects).is_empty());
}

#[test]
fn write_screen_file_dumps_only_the_screen_not_the_scrollback() {
    // 10 rows on a 6-row screen: l0..l3 scroll back, l4..l9 stay visible.
    // The screen dump must exclude the kept scrollback rows.
    let mut c = core_platform(false, false, false, true);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.key_down(&key("KeyJ", "j", true, true, true));
    let texts = write_file_texts(&r.effects);
    assert_eq!(texts.len(), 1);
    assert!(!texts[0].contains("l0"));
    assert!(texts[0].contains("l9"));
}

#[test]
fn write_scrollback_file_dumps_only_the_scrollback() {
    // No default binding in Ghostty — reachable through a user keybind
    // override like every unbound `write_*_file` action.
    let registry = patched_registry(
        r#"{"version":1,"bindings":[
            {"action":"terminal.write_scrollback_file","op":"bind",
             "trigger":{"key":"F13"}}
        ]}"#,
    );
    let mut c = core_with_registry(registry);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let r = c.key_down(&key("F13", "F13", false, false, false));
    assert!(prevent_default(&r.effects));
    let texts = write_file_texts(&r.effects);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("l0"));
    assert!(texts[0].contains("l3"));
    assert!(!texts[0].contains("l9"));
    assert!(input_hexes(&r.effects).is_empty());
}

#[test]
fn write_selection_file_dumps_the_selection() {
    let registry = patched_registry(
        r#"{"version":1,"bindings":[
            {"action":"terminal.write_selection_file","op":"bind",
             "trigger":{"key":"F13"}}
        ]}"#,
    );
    let mut c = core_with_registry(registry);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    // select_all (non-macOS Ctrl+Shift+A — `core_with_registry` is
    // `is_mac: false`) then dump the selection
    let sel = c.key_down(&key("KeyA", "a", true, true, false));
    assert!(prevent_default(&sel.effects));
    let r = c.key_down(&key("F13", "F13", false, false, false));
    assert!(prevent_default(&r.effects));
    let texts = write_file_texts(&r.effects);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("l0"));
    assert!(texts[0].contains("l2"));
}

#[test]
fn write_selection_file_without_a_selection_emits_nothing() {
    // Ghostty's UNAVAILABLE read: the chord stays consumed but no dump
    // reaches the host.
    let registry = patched_registry(
        r#"{"version":1,"bindings":[
            {"action":"terminal.write_selection_file","op":"bind",
             "trigger":{"key":"F13"}}
        ]}"#,
    );
    let mut c = core_with_registry(registry);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    let r = c.key_down(&key("F13", "F13", false, false, false));
    assert!(prevent_default(&r.effects));
    assert!(write_file_texts(&r.effects).is_empty());
}

#[test]
fn write_file_dump_is_not_gated_by_read_only() {
    // The dump is view state like pointer selection — read_only panes
    // still copy their screen.
    let mut c = core_platform(true, false, false, true);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    let r = c.key_down(&key("KeyJ", "j", true, true, true));
    assert_eq!(write_file_texts(&r.effects).len(), 1);
}

/* ------------- issue #1414: search_selection / navigate_search / end_search ------------- */

fn search_selection_texts(effects: &[SurfaceEffect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            SurfaceEffect::SearchSelection { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn end_search_count(effects: &[SurfaceEffect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, SurfaceEffect::EndSearch))
        .count()
}

#[test]
fn search_selection_chord_emits_the_selection_text() {
    // Ghostty `super+e` → `search_selection` (Surface.zig:5070): the
    // selection's canonical text reaches the host as a
    // `SearchSelection` effect — the find bar's `start_search{needle}`.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    // select_all (non-macOS Ctrl+Shift+A — `core` is `is_mac: false`)
    let sel = c.key_down(&key("KeyA", "a", true, true, false));
    assert!(prevent_default(&sel.effects));
    let r = c.key_down(&key("KeyE", "e", false, false, true));
    assert!(prevent_default(&r.effects));
    let texts = search_selection_texts(&r.effects);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("l0"));
    assert!(texts[0].contains("l2"));
    assert!(input_hexes(&r.effects).is_empty());
}

#[test]
fn search_selection_without_a_selection_falls_through() {
    // Ghostty `selectionString(...) orelse return false` — no selection
    // means the chord does not consume the key.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    let r = c.key_down(&key("KeyE", "e", false, false, true));
    assert!(search_selection_texts(&r.effects).is_empty());
    assert!(!prevent_default(&r.effects));
}

#[test]
fn navigate_search_steps_only_while_a_search_is_active() {
    // Ghostty `navigate_search` (Surface.zig:5148): `self.search ==
    // null` → `return false` fall-through; active → step the match.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    measure(&mut c);
    let idle = c.key_down(&key("KeyG", "g", false, false, true));
    assert!(!prevent_default(&idle.effects));

    c.search("l5");
    let next = c.key_down(&key("KeyG", "g", false, false, true));
    assert!(prevent_default(&next.effects));
    assert!(next
        .effects
        .iter()
        .any(|e| matches!(e, SurfaceEffect::RenderSetSelection { .. })));
    let prev = c.key_down(&key("KeyG", "G", true, false, true));
    assert!(prevent_default(&prev.effects));

    // `search("")` stops the search — the gate disarms like Ghostty
    c.search("");
    let after = c.key_down(&key("KeyG", "g", false, false, true));
    assert!(!prevent_default(&after.effects));
}

#[test]
fn end_search_emits_only_while_a_search_is_active() {
    // Ghostty `end_search` (Surface.zig:5083): `performed` is
    // `self.search != null` — inactive searches fall through.
    let mut c = core(false, false, false);
    c.write(b"l0\r\nl1\r\nl2");
    measure(&mut c);
    let idle = c.key_down(&key("KeyF", "F", true, false, true));
    assert_eq!(end_search_count(&idle.effects), 0);
    assert!(!prevent_default(&idle.effects));

    c.search("l1");
    let r = c.key_down(&key("KeyF", "F", true, false, true));
    assert_eq!(end_search_count(&r.effects), 1);
    assert!(prevent_default(&r.effects));

    // consumed once — the search is gone, the next press falls through
    let again = c.key_down(&key("KeyF", "F", true, false, true));
    assert_eq!(end_search_count(&again.effects), 0);
    assert!(!prevent_default(&again.effects));
}

#[test]
fn keyboard_protocol_sets_kitty_flags_and_modify_other_keys() {
    // herdr `DirectTerminalKeyboardProtocol` (issue #1429): the rendered
    // attach stream cannot carry kitty keyboard / modifyOtherKeys state,
    // so the host pushes it and the core replays the equivalent mode
    // sequences into the engine.
    let mut c = core(false, false, false);
    c.set_keyboard_protocol(15, 2);
    c.with_engine(|s| {
        assert_eq!(s.modes().unwrap().kitty_flags, 15);
    });

    // flags above the u5 the CSI = sequence can carry are masked off
    c.set_keyboard_protocol(u16::MAX, 0);
    c.with_engine(|s| {
        assert_eq!(s.modes().unwrap().kitty_flags, 0x1f);
    });

    // flags=0 restores legacy encoding — ctrl+i rewrites to 0x09 again
    c.set_keyboard_protocol(0, 0);
    c.with_engine(|s| {
        assert_eq!(s.modes().unwrap().kitty_flags, 0);
        let bytes = s
            .encode_key(&terminal_core::EngineKey {
                key: "I".into(),
                mods: Some(terminal_core::EngineMods {
                    ctrl: true,
                    ..Default::default()
                }),
                text: Some("\t".into()),
                unshifted: Some("i".into()),
                action: Some(terminal_core::KeyAction::Press),
            })
            .unwrap();
        assert_eq!(bytes, b"\t");
    });

    // nonzero flags keep the encoder's CSI-u form (no legacy rewrite)
    c.set_keyboard_protocol(1, 0);
    c.with_engine(|s| {
        let bytes = s
            .encode_key(&terminal_core::EngineKey {
                key: "I".into(),
                mods: Some(terminal_core::EngineMods {
                    ctrl: true,
                    ..Default::default()
                }),
                text: Some("\t".into()),
                unshifted: Some("i".into()),
                action: Some(terminal_core::KeyAction::Press),
            })
            .unwrap();
        assert_eq!(bytes, b"\x1b[105;5u");
    });
}

#[test]
fn select_while_host_scrolled_with_empty_engine_scrollback() {
    // issue #1652: herdr's attach stream delivers viewport snapshots, so
    // the engine keeps `scrollback = 0` / `viewport_top = 0` while the
    // host viewport sits `offset_from_bottom` rows up. Pointer→cell
    // mapping must treat the displayed rows as engine rows 0.. — the old
    // `viewport_top - shift` projection went negative and every row
    // clamped to kept-row 0, collapsing drag selections.
    let mut c = core(false, false, false);
    // Fill the 6-row grid exactly — nothing scrolls off, so the engine
    // holds no scrollback, matching the attach-snapshot stream.
    c.write(b"r0\r\nr1\r\nr2\r\nr3\r\nr4\r\nr5");
    measure(&mut c);
    c.host_scroll_changed(host_scroll(40, 74, 6));

    // Drag from row 1 (client_y 30) to row 4 (client_y 90).
    let mut p = pointer(0, 5.0, 30.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_y = 90.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());

    let range = c.selection_range().expect("drag selection");
    // selection coordinates are logical kept rows: the displayed window
    // starts at logical row max - offset = 74 - 40 = 34, so viewport
    // rows 1 and 4 are logical rows 35 and 38 (issue #1636)
    assert_eq!(range.start.y, 35);
    assert_eq!(range.end.y, 38);
    let text = c.get_selection_text();
    let text = text.value.as_str().expect("selection text");
    assert!(text.contains("r1"), "selection text: {text:?}");
    assert!(text.contains("r3"), "selection text: {text:?}");
}

#[test]
fn selection_text_survives_host_scroll_on_snapshot_stream() {
    // issue #1636: the attach stream delivers viewport snapshots only
    // (engine scrollback = 0); selection coordinates live in logical
    // kept-row space, so copy text survives host-driven scrolls —
    // mirror of the TS `selection survives host scroll` case.
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data);
    };
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    // quiet frames let the surface accumulate content anchors — scroll
    // reports are only binding-verified once probes exist (issue #1636
    // audit: write counts never prove identity)
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);

    // select l5..l7 (viewport rows 1..3, full width)
    let mut p = pointer(0, 5.0, 30.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_x = 195.0;
    p.client_y = 70.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    let before = c.get_selection_text();
    assert_eq!(before.value.as_str(), Some("l5\nl6\nl7"));

    // scroll to the top: l6/l7 leave the engine viewport entirely —
    // report first, then the matching frame verifies the candidate
    c.host_scroll_changed(host_scroll(4, 4, 6));
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));

    // and back down — same text, never engine-row leftovers
    c.host_scroll_changed(host_scroll(0, 4, 6));
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));
}

#[test]
fn frame_first_scroll_binds_on_content_verified_report() {
    // issue #1636 audit: `pane.scroll_changed` is a poll on a different
    // connection than the attach stream and the post-scroll frame
    // usually lands *first* — the report must not move the
    // display/pointer/copy binding until engine content proves the
    // candidate window; with anchors accumulated it binds on arrival.
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data);
    };
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);

    // frame first, report second — the dominant ordering
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    c.host_scroll_changed(host_scroll(4, 4, 6));

    c.select_all();
    assert_eq!(
        c.get_selection_text().value.as_str(),
        Some("l0\nl1\nl2\nl3\nl4\nl5")
    );
}

#[test]
fn unverified_scroll_suppresses_selection_text() {
    // issue #1636 audit: report-first keeps overlays while the
    // confirmed window still verifies; a frame matching neither
    // window suppresses reads until the bounded fallback adopts the
    // report, and the real post-scroll frame then restores them
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data);
    };
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);

    let mut p = pointer(0, 5.0, 30.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_x = 195.0;
    p.client_y = 70.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));

    // report first: content still sits on the confirmed window, so the
    // kept selection keeps answering correctly while the matching
    // frame is in flight — never a wrong-window text
    c.host_scroll_changed(host_scroll(4, 4, 6));
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));

    // an intermediate frame contradicts both the pending candidate and
    // the confirmed window — overlays suppress rather than answer from
    // unverified rows
    snap(&mut c, &["l90", "l91", "l92", "l93", "l94", "l95"]);
    assert_eq!(c.get_selection_text().value.as_str(), Some(""));

    // verification cannot converge, so the bounded fallback adopts the
    // report — an adopted-unverified window stays suppressed until
    // content proves it
    snap(&mut c, &["l90", "l91", "l92", "l93", "l94", "l95"]);
    assert_eq!(c.get_selection_text().value.as_str(), Some(""));

    // the real post-scroll frame verifies the adopted window and the
    // kept selection resolves again
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));
}

#[test]
fn selection_text_survives_frame_arriving_before_report() {
    // issue #1636 audit: the write between the frame and the late report
    // carries new content under old metrics — cache maintenance must not
    // read engine rows in that window (mirror of the TS case).
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data);
    };
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);

    // select l5..l7 (viewport rows 1..3)
    let mut p = pointer(0, 5.0, 30.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_x = 195.0;
    p.client_y = 70.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));

    // frame first: the new viewport lands while the report is still in
    // flight — screen-row anchors cannot contradict, so overlays stay
    // and the report binds on arrival
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    c.host_scroll_changed(host_scroll(4, 4, 6));
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));
}

#[test]
fn scrollback_row_shift_under_unchanged_metrics_drops_selection() {
    // issue #1636 audit: an append+prune at the scrollback cap leaves
    // `max` unchanged and emits no scroll report, yet every kept row
    // shifted — scrollback rows are immutable by contract, so a cached
    // row whose re-read differs proves the identity break and the
    // selection is dropped rather than silently retargeted.
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data)
    };
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(4, 4, 6));

    // select logical rows 0-1 — scrollback rows (`y < max` = 4)
    let mut p = pointer(0, 5.0, 5.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_x = 195.0;
    p.client_y = 25.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l0\nl1"));

    // three quiet frames under identical metrics let maintenance prove
    // the shift twice: engine row 0 now reads l1 where l0 was cached,
    // and one mismatch can still be pre-scroll content — the break is
    // trusted only when it persists across two settled revalidations.
    // The drift first suppresses overlays; strikes may only count once
    // the scroll-report poll window has passed (SCROLL_STRIKE_MIN_TICKS)
    // so in-flight scroll frames cannot fake an identity break.
    snap(&mut c, &["l1", "l2", "l3", "l4", "l5", "l6"]);
    snap(&mut c, &["l1", "l2", "l3", "l4", "l5", "l6"]);
    for _ in 0..16 {
        c.tick();
    }
    snap(&mut c, &["l1", "l2", "l3", "l4", "l5", "l6"]);
    let fx = snap(&mut c, &["l1", "l2", "l3", "l4", "l5", "l6"]);
    assert!(c.selection_range().is_none());
    assert!(fx.effects.iter().any(|e| matches!(
        e,
        SurfaceEffect::SelectionChange { text: None }
    )));
    assert_eq!(c.get_selection_text().value.as_str(), Some(""));
}

#[test]
fn transient_scrollback_reread_keeps_selection() {
    // issue #1636 audit: content that briefly disagrees with the
    // confirmed binding suppresses overlays rather than answering from
    // unverified rows; once the true rows repaint and the anchors
    // re-capture, the kept selection resolves again — it is never
    // dropped by a transient re-read.
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data)
    };
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(4, 4, 6));
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);

    let mut p = pointer(0, 5.0, 5.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_x = 195.0;
    p.client_y = 25.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l0\nl1"));

    // shifted content contradicts the scrollback anchors — overlays
    // suppress; the selection itself is kept, never dropped
    snap(&mut c, &["l1", "l2", "l3", "l4", "l5", "l6"]);
    snap(&mut c, &["l1", "l2", "l3", "l4", "l5", "l6"]);
    assert!(c.selection_range().is_some());
    // the true rows repaint — content matches the confirmed anchors
    // again, so overlays restore on the very next frame
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    assert!(c.selection_range().is_some());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l0\nl1"));
}

#[test]
fn new_drag_replaces_suppressed_screen_selection() {
    for ticks in [0, 80] {
        for output in [false, true] {
            let mut c = core_scrollback0();
            c.write(b"A\r\nA\r\nA\r\nTARGET\r\nOTHER\r\nZ");
            measure(&mut c);
            c.host_scroll_changed(host_scroll(0, 4, 6));
            let select = |c: &mut SurfaceCore, y| {
                let mut p = pointer(0, 5.0, y, 2000.0 + y * 100.0);
                c.pointer_down(&p, rect());
                p.client_x = 195.0;
                p.at += 50.0;
                c.pointer_move(&p, rect());
                c.pointer_up(&p, rect());
            };
            select(&mut c, 70.0);
            assert_eq!(c.get_selection_text().value, "TARGET");
            c.write(b"\x1b[4;1HCHANGE");
            for _ in 0..ticks {
                c.tick();
            }
            if output {
                c.write(b"\x1b[6;1HOUTPUT");
            }
            assert_eq!(c.get_selection_text().value, "");
            c.write(b"\x1b[?1000h");
            c.pointer_down(&pointer(0, 5.0, 90.0, 9000.0), rect());
            assert!(c.scroll_suppressed());
            c.write(b"\x1b[?1000l");
            select(&mut c, 90.0);
            assert_eq!(c.get_selection_text().value, "OTHER");
            assert_eq!(c.selection_range().unwrap().start.y, 8);
        }
    }
}

#[test]
fn pending_same_top_reports_do_not_shift_the_renderer() {
    for (offset, max) in [(1, 4), (2, 5)] {
        let mut c = core_scrollback0();
        c.write(b"one\r\ntwo\r\nthree\r\nTARGET\r\nOTHER\r\nZ");
        measure(&mut c);
        c.host_scroll_changed(host_scroll(0, 4, 6));
        let mut p = pointer(0, 5.0, 70.0, 2000.0);
        c.pointer_down(&p, rect());
        p.client_x = 195.0;
        p.at += 50.0;
        c.pointer_move(&p, rect());
        c.pointer_up(&p, rect());
        assert_eq!(c.get_selection_text().value, "TARGET");
        for (o, m) in [(1, 4), (offset, max)] {
            let report = c.host_scroll_changed(host_scroll(o, m, 6));
            assert!(!report.effects.iter().any(|e| matches!(e, SurfaceEffect::RenderSetViewportShift { .. })));
            assert_eq!(c.get_selection_text().value, "TARGET");
        }
        let frame = c.write(b"\x1b[2J\x1b[HOLD\r\none\r\ntwo\r\nthree\r\nTARGET\r\nOUTPUT");
        assert!(frame.effects.iter().any(|e| matches!(e, SurfaceEffect::RenderSetViewportShift { shift: -3 })));
        assert_eq!(c.get_selection_text().value, "TARGET");
    }
}

#[test]
fn repeated_rows_do_not_move_the_selected_slice_without_evidence() {
    for first in [true, false] {
        let mut c = core_scrollback0();
        let old = b"\x1b[2J\x1b[HA\r\nA\r\nA\r\nTARGET\r\nOTHER\r\nZ";
        let next = b"\x1b[2J\x1b[HOLD\r\nA\r\nA\r\nA\r\nTARGET\r\nOUTPUT";
        c.write(old);
        measure(&mut c);
        c.host_scroll_changed(host_scroll(0, 4, 6));
        let select = |c: &mut SurfaceCore, y| {
            let mut p = pointer(0, 5.0, y, 2000.0 + y * 100.0);
            c.pointer_down(&p, rect());
            p.client_x = 195.0;
            p.at += 50.0;
            c.pointer_move(&p, rect());
            c.pointer_up(&p, rect());
            assert_eq!(c.selection_range().unwrap().start.y, 7);
            assert_eq!(c.get_selection_text().value, "TARGET");
        };
        select(&mut c, 70.0);
        if first {
            c.write(next);
            assert_eq!(c.get_selection_text().value, "");
        }
        for (offset, max) in [(1, 4), (1, 4), (2, 5)] {
            c.host_scroll_changed(host_scroll(offset, max, 6));
            select(&mut c, if first { 90.0 } else { 70.0 });
        }
        if !first {
            c.write(next);
        }
        assert_eq!(c.get_selection_text().value, "TARGET");
        select(&mut c, 90.0);
    }
}

#[test]
fn interleaved_reports_and_snapshots_stay_consistent() {
    // issue #1636 audit: alternate both transport orderings — report
    // first vs frame first — with a matching snapshot each step. The
    // display/pointer/copy binding (`frame_scroll`) may only move when
    // engine content verifies the reported window; probes accumulated
    // during quiet frames are what make each step provable.
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data);
    };
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    // quiet frames accumulate the content anchors verification needs
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);

    for (offset, report_first) in [(1i64, true), (3, false), (0, true), (4, false), (2, true)] {
        let top = 4 - offset;
        let rows: Vec<String> = (top..top + 6).map(|n| format!("l{n}")).collect();
        let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
        let scroll = |c: &mut SurfaceCore| {
            c.host_scroll_changed(host_scroll(offset, 4, 6));
        };
        if report_first {
            scroll(&mut c);
            snap(&mut c, &refs);
        } else {
            snap(&mut c, &refs);
            scroll(&mut c);
        }
        // let the binding settle: a verified bind needs the matching
        // frame, an unverified one the bounded fallback
        snap(&mut c, &refs);
        snap(&mut c, &refs);
    }

    // final viewport: offset 2 -> logical top 2 -> displayed l2..l7
    c.select_all();
    assert_eq!(
        c.get_selection_text().value.as_str(),
        Some("l2\nl3\nl4\nl5\nl6\nl7")
    );
}

#[test]
fn suppression_timeout_never_restores_unverified_selection() {
    // issue #1636 audit (RC.5): a frame-first scroll leaves the binding
    // suppressed; when the report and further frames never arrive, the
    // suppression deadline must NOT restore overlays — tick count is
    // not row-identity evidence. The kept selection stays suppressed
    // (never painted/copied from the wrong rows) until the delayed
    // report verifies and restores it verbatim.
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data)
    };
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);

    let mut p = pointer(0, 5.0, 30.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_x = 195.0;
    p.client_y = 70.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));

    // frame first, report never arrives: drift suppresses immediately
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    assert_eq!(c.get_selection_text().value.as_str(), Some(""));
    assert!(c.scroll_suppressed());

    // cross the suppression deadline with no report and no writes:
    // the selection is still live, so nothing may be restored — no
    // wash range, no selection text, no copy bytes
    let mut restored = false;
    for _ in 0..80 {
        let t = c.tick();
        restored |= t.effects.iter().any(|e| {
            matches!(e, SurfaceEffect::RenderSetSelection { range: Some(_) })
                || matches!(e, SurfaceEffect::SelectionChange { text: Some(_) })
        });
    }
    assert!(!restored, "suppression timeout restored unverified overlays");
    assert!(c.scroll_suppressed());
    assert!(c.selection_range().is_some());
    assert_eq!(c.get_selection_text().value.as_str(), Some(""));

    // the delayed report arrives: content already sits on its window,
    // so the verified bind restores the original selection verbatim
    c.host_scroll_changed(host_scroll(4, 4, 6));
    assert!(!c.scroll_suppressed());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));
}

#[test]
fn pending_and_suppression_timeouts_keep_selection_suppressed() {
    // issue #1636 audit (RC.5): the reverse ordering — report first,
    // matching frame never arrives. The pending deadline adopts the
    // reported metrics *suppressed*; crossing the suppression deadline
    // afterwards must still not restore the selection, and the late
    // frame then verifies and restores it.
    let mut c = core_scrollback0();
    let snap = |c: &mut SurfaceCore, rows: &[&str]| {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        c.write(&data)
    };
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    measure(&mut c);
    c.host_scroll_changed(host_scroll(0, 4, 6));
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);
    snap(&mut c, &["l4", "l5", "l6", "l7", "l8", "l9"]);

    let mut p = pointer(0, 5.0, 30.0, 2000.0);
    c.pointer_down(&p, rect());
    p.client_x = 195.0;
    p.client_y = 70.0;
    p.at = 2050.0;
    c.pointer_move(&p, rect());
    p.at = 2100.0;
    c.pointer_up(&p, rect());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));

    // report first: content still verifies the confirmed window, so
    // the selection keeps answering while the candidate is pending
    c.host_scroll_changed(host_scroll(4, 4, 6));
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));

    // the frame never arrives: the pending deadline adopts the report
    // suppressed, and the suppression deadline after it must not
    // restore the selection either
    let mut restored = false;
    for _ in 0..170 {
        let t = c.tick();
        restored |= t.effects.iter().any(|e| {
            matches!(e, SurfaceEffect::RenderSetSelection { range: Some(_) })
                || matches!(e, SurfaceEffect::SelectionChange { text: Some(_) })
        });
    }
    assert!(c.scroll_suppressed());
    assert!(c.selection_range().is_some());
    assert_eq!(c.get_selection_text().value.as_str(), Some(""));
    assert!(!restored, "timeout path restored unverified overlays");

    // the delayed frame lands: it verifies the adopted window and the
    // kept selection resolves again
    snap(&mut c, &["l0", "l1", "l2", "l3", "l4", "l5"]);
    assert!(!c.scroll_suppressed());
    assert_eq!(c.get_selection_text().value.as_str(), Some("l5\nl6\nl7"));
}
