//! Headless interaction tests for the help overlay's real text field
//! (issue #1287 residual): typing, IME composition, selection, copy
//! and paste all travel through the field entity's
//! `EntityInputHandler` — the same calls the platform input handler
//! and `insertText` make — never ad-hoc `key_char` pushes. The
//! key-leakage proof asserts overlay keystrokes never reach the
//! terminal egress ledger.

use std::collections::HashMap;

use gpui::{ClipboardItem, EntityInputHandler, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use protocol_codec::parse_session_snapshot;
use serde_json::{Value, json};

fn sel(name: &str) -> &'static str {
    Box::leak(name.to_string().into_boxed_str())
}

/// The help chord is `mod+/` on every platform (registry `app.help`).
fn help_chord() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-/"
    } else {
        "ctrl-/"
    }
}

/// The field accepts `platform` OR `control` for clipboard chords, so
/// one spelling works on every OS.
fn edit_chord(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("cmd-{key}")
    } else {
        format!("ctrl-{key}")
    }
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

fn open_help(vcx: &mut gpui::VisualTestContext) {
    vcx.simulate_keystrokes(help_chord());
    redraw(vcx);
}

fn terminal_input_count(v: &AppView, _cx: &gpui::App) -> usize {
    v.terminal_frames("local", "w1:p1")
        .iter()
        .filter(|f| f.get("type").and_then(Value::as_str) == Some("terminal_input"))
        .count()
}

#[test]
fn help_opens_with_chord_and_filters_via_real_input_path() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| assert!(!v.help_open()));
    assert!(vcx.debug_bounds(sel("help.dialog")).is_none());

    open_help(vcx);
    assert!(vcx.debug_bounds(sel("help.dialog")).is_some());
    assert!(vcx.debug_bounds(sel("help.input")).is_some());
    view.read_with(&vcx.cx, |v, cx| {
        assert!(v.help_open());
        assert!(v.help_query(cx).is_empty());
        assert!(!v.help_rows(cx).is_empty());
    });

    // `simulate_input` dispatches real keystrokes; each `key_char`
    // reaches the focused field's `EntityInputHandler` — the same
    // path `insertText` and the platform IME take.
    vcx.simulate_input("find");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| {
        assert_eq!(v.help_query(cx), "find");
        let rows = v.help_rows(cx);
        assert!(
            rows.iter().any(|r| r.id == "pane.find"),
            "filtered rows: {:?}",
            rows.iter().map(|r| &r.id).collect::<Vec<_>>()
        );
    });

    // Backspace edits through the field's own key handling.
    vcx.simulate_keystrokes("backspace");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| assert_eq!(v.help_query(cx), "fin"));

    // Escape closes; reopening resets the query (issue #417 rule).
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.help_open()));
    open_help(vcx);
    view.read_with(&vcx.cx, |v, cx| assert!(v.help_query(cx).is_empty()));
}

#[test]
fn help_field_marks_and_commits_ime_text() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_help(vcx);

    // `compositionupdate` — `replace_and_mark_text_in_range` inserts
    // the preedit and reports a marked UTF-16 range.
    vcx.update(|window, cx| {
        let field = view.read(cx).help_query_field();
        field.update(cx, |f, fcx| {
            f.replace_and_mark_text_in_range(None, "にほん", None, window, fcx);
            assert!(
                f.marked_text_range(window, fcx).is_some(),
                "marked range must be reported while composing"
            );
        });
    });
    view.read_with(&vcx.cx, |v, cx| {
        assert_eq!(v.help_query(cx), "にほん");
    });

    // `insertText` — the commit replaces the marked range with the
    // final text.
    vcx.update(|window, cx| {
        let field = view.read(cx).help_query_field();
        field.update(cx, |f, fcx| {
            f.replace_text_in_range(None, "日本", window, fcx);
            assert!(f.marked_text_range(window, fcx).is_none());
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| {
        assert_eq!(v.help_query(cx), "日本");
        // A CJK query matches nothing — the empty state is honest.
        assert!(v.help_rows(cx).is_empty());
    });
}

#[test]
fn help_field_selection_copy_and_paste_roundtrip() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_help(vcx);
    vcx.simulate_input("find");
    redraw(vcx);

    // ⌘A selects the whole field content.
    let chord = edit_chord("a");
    vcx.simulate_keystrokes(&chord);
    redraw(vcx);
    vcx.update(|window, cx| {
        let field = view.read(cx).help_query_field();
        field.update(cx, |f, fcx| {
            let sel = f
                .selected_text_range(false, window, fcx)
                .expect("selection range");
            assert_eq!(sel.range, 0..4, "utf16 selection over 'find'");
            assert!(!sel.reversed);
        });
    });

    // ⌘C writes the selection to the clipboard.
    let chord = edit_chord("c");
    vcx.simulate_keystrokes(&chord);
    vcx.run_until_parked();
    let item = vcx.cx.read_from_clipboard().expect("clipboard item");
    assert_eq!(item.text().as_deref(), Some("find"));

    // Select-all + Backspace clears; ⌘V pastes the clipboard text
    // through `replace_text_in_range`.
    let chord = edit_chord("a");
    vcx.simulate_keystrokes(&chord);
    vcx.simulate_keystrokes("backspace");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| assert!(v.help_query(cx).is_empty()));

    vcx.cx.write_to_clipboard(ClipboardItem::new_string("pane".to_string()));
    let chord = edit_chord("v");
    vcx.simulate_keystrokes(&chord);
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| assert_eq!(v.help_query(cx), "pane"));
}

#[test]
fn help_typing_never_reaches_terminal_egress() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Focus the pane terminal and prove the harness CAN deliver text
    // to it — the baseline that makes the overlay assertion meaningful.
    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted")
    });
    vcx.update(|window, _cx| {
        let fh = entity.read(_cx).focus_handle();
        window.focus(&fh);
    });
    vcx.simulate_input("x");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| {
        assert_eq!(
            terminal_input_count(v, cx),
            1,
            "baseline keystroke must reach the terminal"
        );
    });

    // Open the help overlay — focus moves to the search field — and
    // type. Every character must land in the query, never the pty.
    open_help(vcx);
    vcx.simulate_input("abc");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| {
        assert_eq!(v.help_query(cx), "abc");
        assert_eq!(
            terminal_input_count(v, cx),
            1,
            "overlay keystrokes leaked into the terminal"
        );
    });

    // Escape closes without leaking either.
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, cx| {
        assert!(!v.help_open());
        assert_eq!(terminal_input_count(v, cx), 1);
    });
}
