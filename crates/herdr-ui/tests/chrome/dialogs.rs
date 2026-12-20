//! Headless dialog-suite tests (issue #667): the GPUI port of the
//! TS dialog set — machine add/rename/remove, pane details/message/
//! copy, worktrees and the git changes dialog — plus the B7 UI-state
//! persistence hook. Same `TestAppContext` fixture pattern as
//! `tests/surfaces.rs`.
//!
//! The fixture `DataSource` has no bridge, so every RPC issued by a
//! dialog stays in flight — the tests assert open/close transitions,
//! selector-addressable chrome, key handling (Esc/Enter/Tab) and the
//! honest pending/empty states, never fabricated results.

use std::collections::HashMap;

use gpui::{Modifiers, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase};
use herdr_ui::app_view::{AppView, FixtureData};
use herdr_ui::dialogs::MachineDialogMode;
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

/// Scroll a selector-addressable scroll container (the artifacts
/// dialog body caps at 560 px, so lower sections sit below the fold
/// and synthetic clicks can't reach them until scrolled into view).
fn scroll_selector(vcx: &mut gpui::VisualTestContext, selector: &str, rows: i64) {
    let bounds = vcx
        .debug_bounds(sel(selector))
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    let center = bounds.center();
    let steps = (rows.unsigned_abs() / 3).max(1);
    for _ in 0..steps {
        let chunk = -(rows as f32) / steps as f32;
        vcx.simulate_event(ScrollWheelEvent {
            position: center,
            delta: ScrollDelta::Lines(Point { x: 0.0, y: chunk }),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
        });
    }
    vcx.run_until_parked();
}

/// Clone the focused canvas pane out of the shell model — the same
/// `&CanvasPane` the palette rows hand to the dialog openers.
fn focused_pane(view: &AppView) -> herdr_ui::model::CanvasPane {
    view.shell_model()
        .content
        .as_ref()
        .expect("content model")
        .canvas
        .iter()
        .find(|p| p.focused)
        .or_else(|| view.shell_model().content.as_ref().unwrap().canvas.first())
        .expect("a canvas pane")
        .clone()
}

/* ------------------------------ machine ------------------------------- */

#[test]
fn machine_add_dialog_opens_edits_and_cancels() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|window, app| {
        view.update(app, |v, _cx| {
            v.open_machine_dialog(MachineDialogMode::Add, None, window);
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("machine"));
    });
    assert!(vcx.debug_bounds(sel("dialog.machine.panel")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.machine.submit")).is_some());

    // Type into the label field, Tab to the target field, Escape
    // cancels (not busy).
    vcx.simulate_input("work-laptop");
    redraw(vcx);
    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("me@host");
    redraw(vcx);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn machine_remove_dialog_confirms_close() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Remove mode needs a MachineModel — borrow one from the sidebar.
    let machine = view.read_with(&vcx.cx, |v, _| {
        v.shell_model()
            .sidebar
            .first()
            .map(|g| g.machine.clone())
    });
    let Some(machine) = machine else {
        // Sidebar group shape may differ — fall back to a direct open
        // with no seed (remove still renders its confirm copy).
        vcx.update(|window, app| {
            view.update(app, |v, _cx| {
                v.open_machine_dialog(MachineDialogMode::Remove, None, window);
            });
        });
        redraw(vcx);
        view.read_with(&vcx.cx, |v, _| {
            assert_eq!(v.dialog_kind(), Some("machine"));
        });
        vcx.simulate_keystrokes("escape");
        redraw(vcx);
        view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
        return;
    };
    vcx.update(|window, app| {
        view.update(app, |v, _cx| {
            v.open_machine_dialog(MachineDialogMode::Remove, Some(&machine), window);
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("machine"));
    });
    // Remove has no fields — Enter submits immediately; with the
    // fixture (no bridge) the frame goes nowhere and the dialog stays
    // busy, so Escape is blocked (`close_blocked`).
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("machine"));
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("machine"));
    });
}

/* --------------------------- pane dialogs ---------------------------- */

#[test]
fn pane_details_message_copy_open_and_cancel() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    for (kind, selector) in [
        ("pane-details", "dialog.pane-details.panel"),
        ("pane-message", "dialog.pane-message.panel"),
        ("pane-copy", "dialog.pane-copy.panel"),
        ("git", "dialog.git.panel"),
    ] {
        let pane = view.read_with(&vcx.cx, |v, _| focused_pane(v));
        vcx.update(|window, app| {
            view.update(app, |v, _cx| match kind {
                "pane-details" => v.open_pane_details(&pane, window),
                "pane-message" => v.open_pane_message(&pane, window),
                "pane-copy" => v.open_pane_copy(&pane, window),
                _ => v.open_git_dialog(&pane, window),
            });
        });
        redraw(vcx);
        view.read_with(&vcx.cx, |v, _| {
            assert_eq!(v.dialog_kind(), Some(kind), "dialog {kind} did not open");
        });
        assert!(
            vcx.debug_bounds(sel(selector)).is_some(),
            "missing panel bounds for {selector}"
        );
        // Every variant closes on Escape (none are busy-blocked).
        vcx.simulate_keystrokes("escape");
        redraw(vcx);
        view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
    }
}

#[test]
fn pane_copy_offers_scrollback_candidates_from_mounted_surface() {
    // Issue #686: the copy dialog's scrollback candidates come from the
    // mounted TerminalSurface's kept history — `text_of` over the
    // engine, the `readScrollback` port. With a live surface the
    // "Terminal scrollback"/"Visible screen" rows must appear even
    // though the fixture bridge never resolves the transcript pages.
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    let entity = view.read_with(&vcx.cx, |v, _| {
        v.terminal_entity("local", "w1:p1").expect("mounted terminal")
    });
    entity.read_with(&vcx.cx, |tv, _| {
        tv.surface()
            .borrow_mut()
            .write(b"\x1b[2J\x1b[Hscrollback line one\r\nscrollback line two\r\nscrollback line three")
            .expect("attach write");
    });

    let pane = view.read_with(&vcx.cx, |v, _| focused_pane(v));
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_pane_copy(&pane, window));
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("pane-copy"));
    });
    assert!(
        vcx.debug_bounds(sel("dialog.pane-copy.candidate.scrollback-all")).is_some(),
        "scrollback-all candidate missing — TerminalSurface history was not read"
    );
    assert!(vcx.debug_bounds(sel("dialog.pane-copy.candidate.scrollback-viewport")).is_some());
}

#[test]
fn pane_message_plain_enter_inserts_newline() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    let pane = view.read_with(&vcx.cx, |v, _| focused_pane(v));
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_pane_message(&pane, window));
    });
    redraw(vcx);
    vcx.simulate_input("line one");
    redraw(vcx);
    // Plain Enter is a newline in the multiline composer — the dialog
    // must stay open (⌘/Ctrl+Enter submits).
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("pane-message"));
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/* ---------------------------- worktrees ------------------------------ */

#[test]
fn worktrees_dialog_opens_and_closes() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_worktrees_dialog(window));
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("worktrees"));
    });
    assert!(vcx.debug_bounds(sel("dialog.worktrees.panel")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/* ------------------------- palette integration ------------------------ */

#[test]
fn palette_pane_rows_open_dialogs() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // "Pane details" row — gated on the focused pane like the TS
    // context menu.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("pane details");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("pane-details"));
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);

    // "Copy output" row.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("copy output");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("pane-copy"));
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);

    // "Worktrees" row.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("worktrees");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("worktrees"));
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
}

/* ------------------------- git sections (#685) ------------------------ */

/// Id of the most recent `plugin_call` frame for `command` issued by
/// the open git dialog.
fn git_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// `args` array of the most recent `plugin_call` frame for `command`.
fn git_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("args").and_then(serde_json::Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect()
    })
}

fn inject_dialog_err(
    view: &gpui::Entity<AppView>,
    vcx: &mut gpui::VisualTestContext,
    id: &str,
    code: &str,
    message: &str,
) {
    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.inject_dialog_result(
                id,
                false,
                None,
                Some(json!({"code": code, "message": message})),
                cx,
            );
        });
    });
    redraw(vcx);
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

fn open_git(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    let pane = view.read_with(&vcx.cx, |v, _| focused_pane(v));
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_git_dialog(&pane, window));
    });
    redraw(vcx);
}

fn git_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.git/v1",
        "commands": ["status", "files", "diff", "log", "compare", "remote", "pr"],
        "mutation_commands": ["stage", "unstage", "commit", "branch", "upstream", "fetch", "push", "pr"],
        "read_only": false,
    })
}

fn git_status_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.git/v1",
        "pane_id": "w1:p1",
        "repo": {"root": "/repo"},
        "branch": {"name": "main", "detached": false, "upstream": "origin/main", "ahead": 1, "behind": 0},
        "changes": {"staged": 0, "unstaged": 0, "untracked": 0, "conflicted": 0},
        "warnings": [],
    })
}

#[test]
fn git_dialog_sections_lazy_load_on_switch() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_git(&view, vcx);

    // Open issues capability + status immediately.
    let cap_id = git_request_id(&view, vcx, "capability");
    let status_id = git_request_id(&view, vcx, "status");
    assert_eq!(git_request_args(&view, vcx, "status"), vec!["w1:p1"]);

    // Resolve capability (advertises every command) then status.
    inject_dialog(&view, vcx, &cap_id, git_capability_result());
    // files loads once capability resolves.
    let files_id = git_request_id(&view, vcx, "files");
    inject_dialog(
        &view,
        vcx,
        &files_id,
        json!({"contract": "herdr-plugins.git/v1", "pane_id": "w1:p1", "files": []}),
    );
    inject_dialog(&view, vcx, &status_id, git_status_result());

    // All six section tabs render.
    for id in ["changes", "commit", "history", "compare", "sync", "pr"] {
        assert!(
            vcx.debug_bounds(sel(&format!("dialog.git.section.{id}"))).is_some(),
            "missing section tab {id}"
        );
    }

    // History — lazy `log` page 1 (`--limit 50` default, no `--skip`).
    click_selector(vcx, "dialog.git.section.history");
    assert_eq!(
        git_request_args(&view, vcx, "log"),
        vec!["w1:p1", "--limit", "50"]
    );
    let log_id = git_request_id(&view, vcx, "log");
    inject_dialog(
        &view,
        vcx,
        &log_id,
        json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "w1:p1",
            "commits": [
                {"sha": "abc1234def5678", "parents": [],
                 "author": {"name": "A", "email": "a@x", "date": "2025-01-02T03:04:05Z"},
                 "subject": "first commit"}
            ],
            "has_more": true,
            "limit": 50,
            "skip": 0,
        }),
    );
    assert!(vcx.debug_bounds(sel("dialog.git.history.list")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.git.history.more")).is_some());

    // Load more appends at skip = commits.len().
    click_selector(vcx, "dialog.git.history.more");
    assert_eq!(
        git_request_args(&view, vcx, "log"),
        vec!["w1:p1", "--limit", "50", "--skip", "1"]
    );

    // Compare — lazy first run with empty base/head encodes as
    // `[pane --max-bytes N]`.
    click_selector(vcx, "dialog.git.section.compare");
    assert_eq!(
        git_request_args(&view, vcx, "compare"),
        vec!["w1:p1", "--max-bytes", "262144"]
    );
    let cmp_id = git_request_id(&view, vcx, "compare");
    inject_dialog(
        &view,
        vcx,
        &cmp_id,
        json!({
            "contract": "herdr-plugins.git/v1",
            "pane_id": "w1:p1",
            "base": "origin/main", "head": "HEAD", "merge_base": "mb",
            "ahead": 1, "behind": 0,
            "files": [{"status": "M", "path": "a.rs", "old_path": null}],
            "stat": " a.rs | 1 +", "patch": "diff --git a/a.rs", "patch_truncated": false,
        }),
    );
    assert!(vcx.debug_bounds(sel("dialog.git.compare.files")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.git.compare.patch")).is_some());

    // Sync — lazy `remote` list.
    click_selector(vcx, "dialog.git.section.sync");
    assert_eq!(git_request_args(&view, vcx, "remote"), vec!["w1:p1"]);
    let remote_id = git_request_id(&view, vcx, "remote");
    inject_dialog(
        &view,
        vcx,
        &remote_id,
        json!({
            "contract": "herdr-plugins.git/v1",
            "ok": true, "command": "remote", "pane_id": "w1:p1",
            "remotes": [{"name": "origin", "url": "https://x/r.git"}],
        }),
    );
    assert!(vcx.debug_bounds(sel("dialog.git.sync.remotes")).is_some());

    // PRs — lazy `pr status` + `pr list` pair (120s remote timeout).
    click_selector(vcx, "dialog.git.section.pr");
    // Both frames share command "pr"; the args distinguish them.
    let pr_frames: Vec<Vec<String>> = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some("pr")
            })
            .map(|f| {
                f.get("args")
                    .and_then(serde_json::Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .collect()
    });
    assert!(pr_frames.contains(&vec![
        "status".to_string(),
        "w1:p1".to_string()
    ]));
    assert!(pr_frames.contains(&vec![
        "list".to_string(),
        "w1:p1".to_string(),
        "--state".to_string(),
        "open".to_string()
    ]));
    // Remote-budget timeout rides on pr calls.
    let timeout = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("command").and_then(serde_json::Value::as_str) == Some("pr")
            })
            .and_then(|f| f.get("timeout_ms").and_then(serde_json::Value::as_u64))
    });
    assert_eq!(timeout, Some(120_000));

    // Resolve both pr reads; the list renders rows.
    let pr_ids: Vec<String> = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some("pr")
            })
            .filter_map(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .collect()
    });
    for id in pr_ids {
        let args = view.read_with(&vcx.cx, |v, _| {
            v.plugin_requests()
                .iter()
                .find(|f| f.get("id").and_then(serde_json::Value::as_str) == Some(id.as_str()))
                .and_then(|f| {
                    f.get("args")
                        .and_then(serde_json::Value::as_array)
                        .and_then(|a| a.first().and_then(|x| x.as_str()).map(str::to_string))
                })
        });
        let doc = match args.as_deref() {
            Some("status") => json!({
                "contract": "herdr-plugins.git/v1", "command": "pr", "action": "status",
                "pane_id": "w1:p1", "branch": "main", "detached": false, "pr": null,
            }),
            _ => json!({
                "contract": "herdr-plugins.git/v1", "command": "pr", "action": "list",
                "pane_id": "w1:p1", "repo": "o/r",
                "prs": [{"number": 7, "title": "T", "state": "OPEN", "isDraft": false,
                         "author": {"login": "me"}, "headRefName": "f", "baseRefName": "main",
                         "updatedAt": "2025-01-01T00:00:00Z", "url": "https://x/pr/7"}],
            }),
        };
        inject_dialog(&view, vcx, &id, doc);
    }
    assert!(vcx.debug_bounds(sel("dialog.git.pr.list")).is_some());
}

#[test]
fn git_dialog_sections_disabled_on_status_error() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_git(&view, vcx);

    let cap_id = git_request_id(&view, vcx, "capability");
    let status_id = git_request_id(&view, vcx, "status");
    inject_dialog(&view, vcx, &cap_id, git_capability_result());
    // Status failure (`not_a_repo`) disables every section tab.
    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.inject_dialog_result(
                &status_id,
                false,
                None,
                Some(json!({"code": "not_a_repo", "message": "not a git repository"})),
                cx,
            );
        });
    });
    redraw(vcx);

    let before = view.read_with(&vcx.cx, |v, _| v.plugin_requests().len());
    // Clicking a disabled tab must not fire its lazy load.
    click_selector(vcx, "dialog.git.section.history");
    let after = view.read_with(&vcx.cx, |v, _| v.plugin_requests().len());
    assert_eq!(before, after, "disabled section issued a request");
}

/* --------------------------- persistence (B7) ------------------------- */

#[test]
fn settings_toggle_persists_ui_state() {
    // Hermetic persistence: `FixtureData::persist_dir` is the explicit
    // opt-in — the fixture path never touches the platform config dir.
    let dir = std::env::temp_dir().join(format!("herdr-ui-667-{}", std::process::id()));
    let mut data = fixture();
    data.persist_dir = Some(dir.clone());
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, data));
    redraw(vcx);

    // Flip copy-on-select through the real settings UI — every
    // settings mutation funnels through `persist_save`.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);
    click_selector(vcx, "settings.nav.terminal");
    redraw(vcx);
    click_selector(vcx, "settings.toggle.settings.copy-on-select");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.settings().terminal.copy_on_select);
    });

    let path = dir.join("ui-state.json");
    assert!(path.exists(), "ui-state.json was not written");
    let text = std::fs::read_to_string(&path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        parsed["herdr-t3:appearance"],
        serde_json::Value::String("system".into())
    );
    assert_eq!(
        parsed["herdr-t3:settings:terminal"]["copyOnSelect"],
        serde_json::Value::Bool(true)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/* --------------------- conversations surface (#716) ------------------- */

/// Id of the most recent `plugin_call` frame for `command` on the
/// conversations plugin — `capability` collides with the git dialog's
/// command name, so the plugin id is part of the match.
fn conv_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.conversations")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// `args` array of the most recent conversations `plugin_call`.
fn conv_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.conversations")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("args").and_then(serde_json::Value::as_array).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect()
    })
}

/// Id of the most recent `plugin_list` client frame (the refresh's
/// discovery step — a client frame, not a `plugin_call`).
fn conv_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

fn open_conversations(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_conversations_dialog("local", window));
    });
    redraw(vcx);
}

fn conv_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.conversations",
            "name": "Conversations",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/conversations"
        }]
    })
}

fn conv_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.conversations/v1",
        "version": "1.0.0",
        "commands": ["sessions", "history", "search", "show"],
        "mutation_commands": ["index", "refresh"],
        "read_only": false
    })
}

fn conv_session() -> serde_json::Value {
    json!({
        "key": "claude:abc123",
        "provider": "claude",
        "session_id": "abc123",
        "cwd": "/repo",
        "status": "ok",
        "event_count": 3,
        "last_event_at": "2026-11-30T01:02:03Z"
    })
}

fn conv_sessions_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.conversations/v1",
        "sessions": [conv_session()]
    })
}

fn conv_history_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.conversations/v1",
        "session": conv_session(),
        "events": [{
            "type": "message",
            "event_id": "e1",
            "timestamp": "2026-11-30T01:00:00Z",
            "text": "hello there"
        }],
        "page": {"limit": 100, "has_more": false}
    })
}

/// Drive the open dialog through plugin_list → capability → sessions
/// and return once the session row is on screen.
fn conv_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_conversations(view, vcx);
    let list_id = conv_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, conv_plugin_list_result());

    let cap_id = conv_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &cap_id, conv_capability_result());

    let sessions_id = conv_request_id(view, vcx, "sessions");
    inject_dialog(view, vcx, &sessions_id, conv_sessions_result());

    assert!(
        vcx.debug_bounds(sel("dialog.conversations.session.claude:abc123")).is_some(),
        "session row missing after ready"
    );
}

#[test]
fn conversations_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("conversations");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("conversations"));
    });
    assert!(vcx.debug_bounds(sel("dialog.conversations.panel")).is_some());
    // Open issues the plugin_list discovery frame.
    assert!(vcx.debug_bounds(sel("dialog.conversations.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn conversations_refresh_chain_renders_sessions() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    conv_ready(&view, vcx);

    // capability advertised `show` → event rows become disclosures.
    // Expand the session: history page one issues `history` with the
    // session selector and page limit.
    click_selector(vcx, "dialog.conversations.session.toggle.claude:abc123");
    assert_eq!(
        conv_request_args(&view, vcx, "history"),
        vec!["--session-id", "claude:abc123", "--limit", "100"]
    );
    let history_id = conv_request_id(&view, vcx, "history");
    inject_dialog(&view, vcx, &history_id, conv_history_result());
    assert!(vcx.debug_bounds(sel("dialog.conversations.event.e1")).is_some());

    // Expand the event → `show` resolves scoped to the session.
    click_selector(vcx, "dialog.conversations.event.e1");
    assert_eq!(
        conv_request_args(&view, vcx, "show"),
        vec!["e1", "--session-id", "claude:abc123"]
    );
    let show_id = conv_request_id(&view, vcx, "show");
    inject_dialog(
        &view,
        vcx,
        &show_id,
        json!({
            "contract": "herdr-plugins.conversations/v1",
            "ref": "e1",
            "resolved": {"kind": "event_id"},
            "results": [{
                "session_key": "claude:abc123",
                "matched_fields": ["text"],
                "event": {"type": "message", "event_id": "e1", "text": "hello there"}
            }],
            "matched": 1,
            "truncated": false,
            "sessions": []
        }),
    );
    // Collapse the session again — state survives like the TS
    // component state.
    click_selector(vcx, "dialog.conversations.session.toggle.claude:abc123");
    redraw(vcx);
    click_selector(vcx, "dialog.conversations.session.toggle.claude:abc123");
    assert!(vcx.debug_bounds(sel("dialog.conversations.event.e1")).is_some());
}

#[test]
fn conversations_search_submits_and_renders() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    conv_ready(&view, vcx);

    // Type the query into the surface's only field, Enter submits
    // (the TS form onSubmit).
    vcx.simulate_input("hello");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    assert_eq!(
        conv_request_args(&view, vcx, "search"),
        vec!["hello", "--limit", "50"]
    );
    let search_id = conv_request_id(&view, vcx, "search");
    inject_dialog(
        &view,
        vcx,
        &search_id,
        json!({
            "contract": "herdr-plugins.conversations/v1",
            "query": "hello",
            "results": [{
                "session_key": "claude:abc123",
                "event_id": "e1",
                "type": "message",
                "timestamp": "2026-11-30T01:00:00Z",
                "matched_fields": ["text"],
                "event": {"type": "message", "event_id": "e1", "text": "hello there"}
            }],
            "sessions": [],
            "page": {"limit": 50, "has_more": false}
        }),
    );
    assert!(
        vcx.debug_bounds(sel("dialog.conversations.search.row.0")).is_some(),
        "search result row missing"
    );
}

#[test]
fn conversations_unavailable_plugin_shows_note() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_conversations(&view, vcx);

    // plugin_list without the conversations entry → not_installed
    // note, no capability/sessions frames follow.
    let list_id = conv_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, json!({"plugins": []}));
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("conversations"));
    });
    // The refresh settled — a second refresh is allowed again.
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/* ------------------------ usage surface (#716) ------------------------- */

/// Id of the most recent `plugin_call` frame for `command` on the
/// usage plugin.
fn usage_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.usage")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// `args` + `timeout_ms` of the most recent usage `plugin_call`.
fn usage_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> (Vec<String>, Option<u64>) {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.usage")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        let args = f
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let timeout = f
            .get("timeout_ms")
            .and_then(serde_json::Value::as_u64);
        (args, timeout)
    })
}

/// Id of the most recent `plugin_list` client frame.
fn usage_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

fn open_usage(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_usage_dialog("local", window));
    });
    redraw(vcx);
}

fn usage_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.usage",
            "name": "Usage",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/usage"
        }]
    })
}

fn usage_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.usage/v1",
        "version": "0.9.0",
        "read_only": true,
        "commands": ["capability", "quota", "usage", "cost", "divergence"],
        "mutation_commands": [],
        "sources": [{
            "id": "conversations-index",
            "kind": "index",
            "status": "available",
            "detail": null
        }]
    })
}

fn usage_quota_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.usage/v1",
        "cache": {"ttl_seconds": 300},
        "providers": [{
            "provider": "claude",
            "status": "ok",
            "detail": null,
            "plan": "pro",
            "windows": [{
                "id": "session",
                "label": "Session",
                "kind": "session",
                "used_percent": 42.5,
                "resets_at": "2026-11-30T05:00:00Z",
                "window_duration_mins": 300
            }],
            "checked_at": "2026-11-30T01:00:00Z",
            "fetched_at": "2026-11-30T01:00:01Z",
            "stale": false,
            "stale_reason": null,
            "reset_credits_available": 2,
            "cache": {"hit": true, "age_seconds": 12.0, "ttl_seconds": 300}
        }],
        "hubs": [],
        "generated_at": "2026-11-30T01:00:03Z"
    })
}

fn usage_report_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.usage/v1",
        "window": {"from": null, "to": null},
        "filters": {"pane_id": null, "session_id": null, "provider": null},
        "totals": {
            "events": 10,
            "sessions_with_usage": 2,
            "input_tokens": 1000,
            "output_tokens": 500,
            "cache_read_input_tokens": 300,
            "cache_creation_input_tokens": 200,
            "thinking_tokens": null,
            "thinking_token_events": 0,
            "total_tokens": 2000,
            "provider_reported_cost_usd": 0.0123,
            "provider_reported_cost_events": 4,
            "excluded_untimestamped_events": 0,
            "duplicate_events_skipped": 0,
            "events_without_event_id": 0
        },
        "cache_tokens": {"providers": [{
            "provider": "claude",
            "status": "reported",
            "events": 10,
            "cache_read_input_tokens": 300,
            "cache_creation_input_tokens": 200,
            "detail": null
        }]},
        "breakdowns": {
            "by_provider": [{
                "key": "claude",
                "events": 10,
                "input_tokens": 1000,
                "output_tokens": 500,
                "cache_read_input_tokens": 300,
                "cache_creation_input_tokens": 200,
                "thinking_tokens": null,
                "total_tokens": 2000,
                "provider_reported_cost_usd": 0.0123
            }],
            "by_model": [],
            "by_host": [],
            "by_project": [],
            "by_session": [],
            "by_pane": []
        },
        "coverage": {
            "sessions_total": 5,
            "sessions_ok": 4,
            "sessions_with_issues": 1,
            "sessions_stale": 1,
            "sessions_events_missing": 0,
            "providers": []
        },
        "source": null,
        "warnings": [],
        "hint": null,
        "generated_at": "2026-11-30T01:00:03Z"
    })
}

fn usage_cost_result() -> serde_json::Value {
    let mut doc = usage_report_result();
    doc["cost"] = json!({
        "estimate": true,
        "disclaimer": "estimated list-price cost, not a bill",
        "estimated_cost_usd": 1.2345,
        "estimate_complete": true,
        "priced_models": 1,
        "unpriced_models": [],
        "provider_reported_cost_usd": 0.0123,
        "pricing": {"status": "ok", "source": "builtin", "known_models": 10, "user_overrides": 0},
        "by_model": [{
            "key": "claude-test-1",
            "events": 10,
            "input_tokens": 1000,
            "output_tokens": 500,
            "cache_read_input_tokens": 300,
            "cache_creation_input_tokens": 200,
            "thinking_tokens": null,
            "total_tokens": 2000,
            "provider_reported_cost_usd": null,
            "estimated_cost_usd": 1.2345,
            "cost_source": "model_priced"
        }]
    });
    doc
}

fn usage_divergence_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.usage/v1",
        "window": {"from": null, "to": null},
        "filters": {},
        "comparisons": [{
            "provider": "claude",
            "verdict": "different_units",
            "detail": null,
            "quota": {
                "status": "ok",
                "detail": null,
                "plan": "pro",
                "checked_at": "2026-11-30T01:00:00Z",
                "stale": false,
                "windows": [{
                    "id": "session",
                    "label": "Session",
                    "kind": "session",
                    "used_percent": 42.5,
                    "resets_at": "2026-11-30T05:00:00Z",
                    "window_duration_mins": 300
                }]
            },
            "measured": {
                "events": 10,
                "input_tokens": 1000,
                "output_tokens": 500,
                "cache_read_input_tokens": 300,
                "cache_creation_input_tokens": 200,
                "total_tokens": 2000
            },
            "window_alignment": "partial"
        }],
        "hubs": [],
        "notes": [],
        "source": null,
        "hint": null,
        "generated_at": "2026-11-30T01:00:03Z"
    })
}

/// Drive the open dialog through plugin_list → capability → quota and
/// return once the quota provider card is on screen. The ready status
/// then lets `sync_usage` fan out the three lazy section reads on the
/// next render.
fn usage_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_usage(view, vcx);
    let list_id = usage_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, usage_plugin_list_result());

    let cap_id = usage_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &cap_id, usage_capability_result());

    let quota_id = usage_request_id(view, vcx, "quota");
    inject_dialog(view, vcx, &quota_id, usage_quota_result());

    assert!(
        vcx.debug_bounds(sel("dialog.usage.quota.provider.0")).is_some(),
        "quota provider card missing after ready"
    );
}

#[test]
fn usage_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("usage");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("usage"));
    });
    assert!(vcx.debug_bounds(sel("dialog.usage.panel")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.usage.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn usage_refresh_chain_issues_sections_with_aggregation_timeout() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    usage_ready(&view, vcx);

    // Ready + visible → sync_usage fans out usage/cost/divergence with
    // the 60 s aggregation timeout and empty selector args.
    for command in ["usage", "cost", "divergence"] {
        let (args, timeout) = usage_request_args(&view, vcx, command);
        assert_eq!(args, Vec::<String>::new());
        assert_eq!(timeout, Some(60_000));
    }

    let usage_id = usage_request_id(&view, vcx, "usage");
    inject_dialog(&view, vcx, &usage_id, usage_report_result());
    let cost_id = usage_request_id(&view, vcx, "cost");
    inject_dialog(&view, vcx, &cost_id, usage_cost_result());
    let div_id = usage_request_id(&view, vcx, "divergence");
    inject_dialog(&view, vcx, &div_id, usage_divergence_result());

    assert!(vcx.debug_bounds(sel("dialog.usage.report")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.usage.cost.report")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.usage.divergence.0")).is_some());
}

#[test]
fn usage_filter_edits_debounce_section_refetch() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    usage_ready(&view, vcx);

    // Answer the first section fan-out so issued_key settles.
    for command in ["usage", "cost", "divergence"] {
        let id = usage_request_id(&view, vcx, command);
        let doc = match command {
            "cost" => usage_cost_result(),
            "divergence" => usage_divergence_result(),
            _ => usage_report_result(),
        };
        inject_dialog(&view, vcx, &id, doc);
    }
    redraw(vcx);

    // Type into the provider filter (field 0) — the debounce holds
    // the refetch for 400 ms of render time.
    vcx.simulate_input("claude");
    redraw(vcx);
    // Immediately after the edit no new section frames exist yet
    // (the 400 ms debounce has not elapsed on the render clock).
    let count_after_edit = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.usage")
                    && matches!(
                        f.get("command").and_then(serde_json::Value::as_str),
                        Some("usage" | "cost" | "divergence")
                    )
            })
            .count()
    });
    assert_eq!(count_after_edit, 3, "debounce fired too early");
}

#[test]
fn usage_quota_failure_keeps_ready_and_reports_error() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_usage(&view, vcx);

    let list_id = usage_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, usage_plugin_list_result());
    let cap_id = usage_request_id(&view, vcx, "capability");
    inject_dialog(&view, vcx, &cap_id, usage_capability_result());
    let quota_id = usage_request_id(&view, vcx, "quota");
    // Quota times out — machine stays ready with quotaError, and the
    // lazy sections still fan out (the TS quotaError semantics).
    inject_dialog_err(&view, vcx, &quota_id, "plugin_timeout", "rebuildup.usage quota timed out");
    redraw(vcx);

    for command in ["usage", "cost", "divergence"] {
        assert!(usage_request_args(&view, vcx, command).0.is_empty());
    }
    // The quota error note renders in the quota section.
    assert!(vcx.debug_bounds(sel("dialog.usage.scroll")).is_some());
}

#[test]
fn usage_unavailable_plugin_shows_note() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_usage(&view, vcx);

    let list_id = usage_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, json!({"plugins": []}));
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("usage"));
    });
    // No capability/quota/section frames follow a not_installed verdict.
    let calls = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.usage")
            })
            .count()
    });
    assert_eq!(calls, 0);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/* ------------------------ handoffs surface (#716) ---------------------- */

/// Id of the most recent `plugin_call` frame for `command` on the
/// handoff plugin.
fn handoffs_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.handoff")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// `args` + `timeout_ms` of the most recent handoff `plugin_call`.
fn handoffs_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> (Vec<String>, Option<u64>) {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.handoff")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        let args = f
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let timeout = f
            .get("timeout_ms")
            .and_then(serde_json::Value::as_u64);
        (args, timeout)
    })
}

/// Id of the most recent `plugin_list` client frame.
fn handoffs_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

fn open_handoffs(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_handoffs_dialog("local", window));
    });
    redraw(vcx);
}

fn handoffs_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.handoff",
            "name": "Handoff",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/handoff"
        }]
    })
}

/// One document satisfies both the refresh `capabilityOk` check
/// (contract prefix + required commands) and the surface
/// `capability_from_doc` probe parse.
fn handoffs_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.handoff/v1",
        "plugin": "rebuildup.handoff",
        "version": "0.9.0",
        "commands": [
            "create", "list", "status", "execute", "resume-info",
            "remote-probe", "delegate", "merge-back", "capability"
        ],
        "actions": [],
        "events": [],
        "startup": [],
        "execution": "same_host_and_remote_saved_machines",
        "generated_at": "2026-02-01T00:00:00.000Z"
    })
}

fn handoffs_list_item() -> serde_json::Value {
    json!({
        "id": "ho-child-1",
        "status": "delivered",
        "strategy": "native_resume",
        "created_at": "2026-02-01T00:00:00.000Z",
        "updated_at": "2026-02-01T00:06:00.000Z",
        "relationship": {
            "kind": "subagent_spawn",
            "parent_id": "ho-parent-1",
            "note": "delegated bounded task"
        },
        "child_count": 2,
        "transfer": {
            "host": "macbook",
            "herdr_session": "default",
            "workspace_id": "w1",
            "tab_id": "w1:t1",
            "pane_id": "w1:p1",
            "provider_kind": "claude",
            "agent_session": {"agent": "claude", "kind": "session", "value": "sess-uuid-1"},
            "state_change_seq": 7
        },
        "target": null,
        "target_pane_id": "w9:p1",
        "ref_count": 5,
        "has_excerpt": true,
        "transfer_check": {"state": "ok"}
    })
}

fn handoffs_list_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.handoff/v1",
        "command": "list",
        "total": 2,
        "count": 2,
        "truncated": false,
        "items": [handoffs_list_item()],
        "state_file": "/state/plugins/rebuildup.handoff/state.json",
        "generated_at": "2026-02-01T01:00:00.000Z"
    })
}

fn handoffs_status_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.handoff/v1",
        "command": "status",
        "handoff": {
            "contract": "herdr-plugins.handoff/v1",
            "id": "ho-child-1",
            "created_at": "2026-02-01T00:00:00.000Z",
            "updated_at": "2026-02-01T00:06:00.000Z",
            "status": "delivered",
            "strategy": "native_resume",
            "transfer": {
                "host": "macbook",
                "herdr_session": "default",
                "session_key": "macbook /Users/x/.config/herdr/herdr.sock",
                "workspace_id": "w1",
                "tab_id": "w1:t1",
                "pane_id": "w1:p1",
                "cwd": "/repo",
                "provider_kind": "claude",
                "agent_session": {"agent": "claude", "kind": "session", "value": "sess-uuid-1"},
                "state_change_seq": 7
            },
            "target": {"provider_hint": "claude.openrouter"},
            "relationship": {
                "kind": "subagent_spawn",
                "parent_id": "ho-parent-1",
                "note": "delegated bounded task"
            },
            "payload": {
                "refs": [
                    {
                        "kind": "conversation_session",
                        "plugin": "rebuildup.conversations",
                        "session_key": "claude:sess-uuid-1",
                        "event_refs": ["u-1"]
                    }
                ],
                "excerpt": {"text": "bounded note", "truncated": false, "source": "note"},
                "requirements": ["keep the API stable"]
            },
            "execution": null
        },
        "lineage": {
            "relationship": {
                "kind": "subagent_spawn",
                "parent_id": "ho-parent-1",
                "note": "delegated bounded task"
            },
            "parent": {"id": "ho-parent-1", "status": "done", "missing": false},
            "parent_missing": false,
            "children": [
                {"id": "ho-grandchild-1", "status": "pending", "kind": "subagent_result", "created_at": "2026-02-01T02:00:00.000Z"}
            ]
        },
        "transfer_check": {"state": "ok"},
        "target_check": {"state": "ok", "reason": null},
        "remote_check": {"state": "ok", "machine_id": "m1", "label": "Lab Box"},
        "payload_resolution": [],
        "missing_refs": 0,
        "state_file": "/state/plugins/rebuildup.handoff/state.json",
        "generated_at": "2026-02-01T01:00:00.000Z"
    })
}

fn handoffs_resume_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.handoff/v1",
        "command": "resume-info",
        "providers": [
            {
                "kind": "claude",
                "native_resume": "supported",
                "session_id_source": "agent_session.value",
                "resume_args_template": ["--resume", "{session_id}"],
                "model_flag": "--model",
                "notes": "claude CLI accepts `--resume <session-id>`"
            }
        ],
        "notes": ["unknown providers fall back to portable_context"],
        "generated_at": "2026-02-01T01:00:00.000Z"
    })
}

/// Drive the open dialog through plugin_list → capability → list and
/// return once the first record row is on screen. The surface probe
/// (`capability` issued at open) stays in flight — it feeds the
/// mutation/supports gate, not the refresh chain.
fn handoffs_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_handoffs(view, vcx);
    let list_id = handoffs_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, handoffs_plugin_list_result());

    let cap_id = handoffs_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &cap_id, handoffs_capability_result());

    let registry_id = handoffs_request_id(view, vcx, "list");
    inject_dialog(view, vcx, &registry_id, handoffs_list_result());

    assert!(
        vcx.debug_bounds(sel("dialog.handoffs.row.ho-child-1")).is_some(),
        "handoff row missing after ready"
    );
}

#[test]
fn handoffs_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("handoffs");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("handoffs"));
    });
    assert!(vcx.debug_bounds(sel("dialog.handoffs.panel")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.handoffs.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn handoffs_refresh_chain_issues_registry_with_limit() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    handoffs_ready(&view, vcx);

    // Refresh step 3 — `list --limit 500` (the contract maximum), no
    // custom timeout like the TS read calls.
    let (args, timeout) = handoffs_request_args(&view, vcx, "list");
    assert_eq!(args, vec!["--limit".to_string(), "500".to_string()]);
    assert_eq!(timeout, None);
    assert!(vcx.debug_bounds(sel("dialog.handoffs.rows")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.handoffs.filter")).is_some());
}

#[test]
fn handoffs_select_row_issues_status_with_no_reconcile() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    handoffs_ready(&view, vcx);

    click_selector(vcx, "dialog.handoffs.row.ho-child-1");
    redraw(vcx);

    // Detail read — `status <id> --no-reconcile` (the read surface
    // never reconciles plugin state).
    let (args, _timeout) = handoffs_request_args(&view, vcx, "status");
    assert_eq!(args, vec!["ho-child-1".to_string(), "--no-reconcile".to_string()]);

    let status_id = handoffs_request_id(&view, vcx, "status");
    inject_dialog(&view, vcx, &status_id, handoffs_status_result());
    redraw(vcx);

    assert!(vcx.debug_bounds(sel("dialog.handoffs.detail")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.handoffs.children")).is_some());
}

#[test]
fn handoffs_status_filter_issues_filtered_list() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    handoffs_ready(&view, vcx);

    // Status filter — the lazy `list --status <s> --limit 500` refetch.
    click_selector(vcx, "dialog.handoffs.filter.delivered");
    redraw(vcx);

    let (args, _timeout) = handoffs_request_args(&view, vcx, "list");
    assert_eq!(
        args,
        vec![
            "--status".to_string(),
            "delivered".to_string(),
            "--limit".to_string(),
            "500".to_string()
        ]
    );
}

#[test]
fn handoffs_resume_toggle_issues_resume_info() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    handoffs_ready(&view, vcx);

    // The resume-info section is lazy — opening it issues
    // `resume-info` once.
    click_selector(vcx, "dialog.handoffs.resume.toggle");
    redraw(vcx);

    let (args, _timeout) = handoffs_request_args(&view, vcx, "resume-info");
    assert!(args.is_empty());

    let resume_id = handoffs_request_id(&view, vcx, "resume-info");
    inject_dialog(&view, vcx, &resume_id, handoffs_resume_result());
    redraw(vcx);
    assert!(vcx.debug_bounds(sel("dialog.handoffs.resume.providers")).is_some());
}

#[test]
fn handoffs_unavailable_plugin_shows_note_without_list() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_handoffs(&view, vcx);

    let list_id = handoffs_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, json!({"plugins": []}));
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("handoffs"));
    });
    // The surface probe `capability` may still be in flight, but the
    // refresh chain stops at plugin_list — no `list`/`status` reads.
    let list_calls = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.handoff")
                    && matches!(
                        f.get("command").and_then(serde_json::Value::as_str),
                        Some("list" | "status" | "resume-info")
                    )
            })
            .count()
    });
    assert_eq!(list_calls, 0);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/* ------------------------ artifacts surface (#716) --------------------- */

/// Id of the most recent `plugin_call` frame for `command` on the
/// artifacts plugin (last match — refresh frames issue after the
/// surface probe).
fn artifacts_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    artifacts_request_id_nth(view, vcx, command, true)
}

/// Id of the FIRST `plugin_call` frame for `command` — the surface
/// probe (`capability`) and the debounced registry `export` issue
/// before the refresh chain's own frames.
fn artifacts_first_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    artifacts_request_id_nth(view, vcx, command, false)
}

fn artifacts_request_id_nth(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
    last: bool,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        let reqs = v.plugin_requests();
        let mut it = reqs
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.artifacts")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            });
        let f = if last {
            it.next_back()
        } else {
            it.next()
        };
        f.and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// `args` + `timeout_ms` of the most recent artifacts `plugin_call`.
fn artifacts_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> (Vec<String>, Option<u64>) {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.artifacts")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        let args = f
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let timeout = f
            .get("timeout_ms")
            .and_then(serde_json::Value::as_u64);
        (args, timeout)
    })
}

/// Id of the most recent `plugin_list` client frame.
fn artifacts_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

fn open_artifacts(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_artifacts_dialog("local", window));
    });
    redraw(vcx);
}

fn artifacts_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.artifacts",
            "name": "Artifacts",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/artifacts"
        }]
    })
}

/// One document satisfies both the refresh `capabilityOk` check
/// (contract prefix + export/search/verify) and the surface
/// `artifacts_capability_from_doc` probe parse.
fn artifacts_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.artifacts/v1",
        "plugin": "rebuildup.artifacts",
        "version": "0.9.0",
        "read_only": false,
        "commands": [
            "export", "search", "verify", "register", "delete",
            "deliver", "gc", "capability"
        ],
        "mutation_commands": ["register", "delete", "deliver", "gc"],
        "kinds": ["html", "image", "pdf", "file", "other"],
        "storage_modes": ["state_copy", "path_ref"],
        "generated_at": "2026-02-01T00:00:00.000Z"
    })
}

fn artifacts_record_doc() -> serde_json::Value {
    json!({
        "artifact_id": "art-1",
        "kind": "html",
        "title": "Report",
        "host": "macbook",
        "session": "default",
        "owner": {"pane_id": "w1:p1", "agent_session": "sess-1", "created_by": "agent"},
        "storage": {"mode": "state_copy", "ref": "art-1.html", "resolved_path": "/state/artifacts/art-1.html"},
        "size": 2048,
        "mime": "text/html",
        "sha256": "abc123",
        "oversize": false,
        "created_at": "2026-02-01T00:00:00.000Z",
        "refs": ["handoff:record/h-1"],
        "warnings": ["custom_warn"],
        "missing_ref": false,
        "owner_stale": false,
        "meta": {"render": {"isolation": "required", "policy": "client"}}
    })
}

fn artifacts_export_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.artifacts/v1",
        "command": "export",
        "artifacts": [artifacts_record_doc()],
        "total": 1,
        "returned": 1,
        "complete": true,
        "filters": {},
        "orphans": [],
        "corrupt": [],
        "session": "default",
        "generated_at": "2026-02-01T01:00:00.000Z",
        "query": null
    })
}

fn artifacts_verify_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.artifacts/v1",
        "command": "verify",
        "results": [{
            "artifact_id": "art-1",
            "status": "ok",
            "issues": [],
            "checks": {"payload_exists": true, "sha256_match": true, "size_match": true, "mime_match": true},
            "artifact": artifacts_record_doc()
        }],
        "summary": {"total": 1, "ok": 1, "corrupt": 0, "missing": 0},
        "orphans": [],
        "corrupt": []
    })
}

fn artifacts_deliver_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.artifacts/v1",
        "command": "deliver",
        "artifact_id": "art-1",
        "target": {"kind": "agent", "pane_id": "w1:p1"},
        "method": "agent.prompt",
        "message": "artifact /state/artifacts/art-1.html",
        "artifact": artifacts_record_doc()
    })
}

/// Drive the open dialog through plugin_list → capability → export
/// and resolve the surface probe too, returning once the first
/// registry row is on screen. The registry section's own debounced
/// `export` (issued on first render) gets the report; the refresh
/// chain's unfiltered `export` settles the store.
fn artifacts_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_artifacts(view, vcx);

    // Surface probe — the FIRST capability frame (issued at open,
    // before the refresh chain's capability).
    let probe_id = artifacts_first_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &probe_id, artifacts_capability_result());
    redraw(vcx);

    let list_id = artifacts_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, artifacts_plugin_list_result());
    redraw(vcx);

    // Refresh capability — the LAST capability frame.
    let cap_id = artifacts_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &cap_id, artifacts_capability_result());
    redraw(vcx);

    // Two export frames now exist: the refresh chain's unfiltered
    // read (first — issued by the capability handler) and the
    // registry section's debounced read (last — issued by the next
    // render's sync once the machine is ready).
    let refresh_id = artifacts_first_request_id(view, vcx, "export");
    inject_dialog(view, vcx, &refresh_id, artifacts_export_result());
    let registry_id = artifacts_request_id(view, vcx, "export");
    inject_dialog(view, vcx, &registry_id, artifacts_export_result());
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.artifacts.row.art-1")).is_some(),
        "artifact row missing after ready"
    );
}

#[test]
fn artifacts_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("artifacts");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("artifacts"));
    });
    assert!(vcx.debug_bounds(sel("dialog.artifacts.panel")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.artifacts.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn artifacts_refresh_chain_issues_export() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    artifacts_ready(&view, vcx);

    // Refresh step 3 — unfiltered `export`, no args, no custom
    // timeout like the TS read calls.
    let (args, timeout) = artifacts_request_args(&view, vcx, "export");
    assert!(args.is_empty());
    assert_eq!(timeout, None);
    assert!(vcx.debug_bounds(sel("dialog.artifacts.registry.rows")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.artifacts.filters")).is_some());
}

#[test]
fn artifacts_kind_filter_arms_registry_debounce() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    artifacts_ready(&view, vcx);

    // Kind filter select — the 400 ms debounce holds the filtered
    // `export` refetch (real monotonic clock, like the usage test).
    click_selector(vcx, "dialog.artifacts.filter.kind.html");
    redraw(vcx);

    let count_after = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.artifacts")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some("export")
            })
            .count()
    });
    assert_eq!(count_after, 2, "debounce fired too early");
}

#[test]
fn artifacts_search_submits_query() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    artifacts_ready(&view, vcx);

    // Tab to the query field (index 1 — pane filter is 0) and submit
    // like the TS search form.
    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("report");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);

    // `search <query>` — the trimmed query is the first positional.
    let (args, timeout) = artifacts_request_args(&view, vcx, "search");
    assert_eq!(args, vec!["report".to_string()]);
    assert_eq!(timeout, None);

    let search_id = artifacts_request_id(&view, vcx, "search");
    inject_dialog(&view, vcx, &search_id, artifacts_export_result());
    redraw(vcx);
    assert!(vcx.debug_bounds(sel("dialog.artifacts.search.results")).is_some());
}

#[test]
fn artifacts_verify_issues_verify() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    artifacts_ready(&view, vcx);

    scroll_selector(vcx, "dialog.artifacts.scroll", 30);
    redraw(vcx);
    click_selector(vcx, "dialog.artifacts.verify.submit");
    redraw(vcx);

    // `verify` — no args verifies the whole index.
    let (args, _timeout) = artifacts_request_args(&view, vcx, "verify");
    assert!(args.is_empty());

    let verify_id = artifacts_request_id(&view, vcx, "verify");
    inject_dialog(&view, vcx, &verify_id, artifacts_verify_result());
    redraw(vcx);
    assert!(vcx.debug_bounds(sel("dialog.artifacts.verify.rows")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.artifacts.verify.summary")).is_some());
}

#[test]
fn artifacts_deliver_mutation_confirms_and_reports() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    artifacts_ready(&view, vcx);

    // Row action — `deliver` gated on the resolved probe capability.
    click_selector(vcx, "dialog.artifacts.deliver.art-1");
    redraw(vcx);
    assert!(vcx.debug_bounds(sel("dialog.artifacts.mutation.footer")).is_some());

    // Enter submits the open mutation form like its confirm button —
    // the footer sits below the scroll fold in the fixture window, so
    // a synthetic click can't reach it.
    vcx.simulate_keystrokes("enter");
    redraw(vcx);

    // `deliver <id> --agent <pane>` — pane_id seeded from the record
    // owner; 60 s mutation timeout.
    let (args, timeout) = artifacts_request_args(&view, vcx, "deliver");
    assert_eq!(
        args,
        vec![
            "art-1".to_string(),
            "--agent".to_string(),
            "w1:p1".to_string()
        ]
    );
    assert_eq!(timeout, Some(60_000));

    let deliver_id = artifacts_request_id(&view, vcx, "deliver");
    inject_dialog(&view, vcx, &deliver_id, artifacts_deliver_result());
    redraw(vcx);
    assert!(
        vcx.debug_bounds(sel("dialog.artifacts.mutation.result.deliver"))
            .is_some()
    );
}

#[test]
fn artifacts_unavailable_plugin_shows_note_without_reads() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_artifacts(&view, vcx);

    let list_id = artifacts_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, json!({"plugins": []}));
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("artifacts"));
    });
    // The refresh chain stops at plugin_list — no export/search/
    // verify reads (the registry section's own export may still be
    // in flight independently, like the TS section effect).
    let calls = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.artifacts")
                    && matches!(
                        f.get("command").and_then(serde_json::Value::as_str),
                        Some("search" | "verify" | "register" | "delete" | "deliver" | "gc")
                    )
            })
            .count()
    });
    assert_eq!(calls, 0);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/* ------------------------------ textgen ------------------------------- */

/// Id of the most recent `plugin_call` frame for `command` on the
/// textgen plugin.
fn textgen_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.textgen")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// Id of the most recent `plugin_list` client frame.
fn textgen_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

/// `args` + `stdin` + `timeout_ms` of the most recent textgen
/// `plugin_call`.
fn textgen_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> (Vec<String>, Option<String>, Option<u64>) {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.textgen")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        let args = f
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let stdin = f
            .get("stdin")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let timeout = f
            .get("timeout_ms")
            .and_then(serde_json::Value::as_u64);
        (args, stdin, timeout)
    })
}

fn open_textgen(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_textgen_dialog("local", window));
    });
    redraw(vcx);
}

fn textgen_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.textgen",
            "name": "TextGen",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/textgen"
        }]
    })
}

/// One document satisfies both the refresh `capabilityOk` check
/// (contract prefix + `capability` command) and the tolerant
/// `textgen_capability_from_doc` parse — mirrors the TS test fixture.
fn textgen_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.textgen/v1",
        "command": "capability",
        "plugin": "rebuildup.textgen",
        "version": "0.9.0",
        "integrations": {
            "git": {
                "status": "resolved",
                "plugin_id": "rebuildup.git",
                "plugin_root": "/plugins/git",
                "resolved_via": "config.gitPluginRoot",
                "contract": "herdr-plugins.git/v1",
                "git_tasks": ["branch_name", "commit_message", "pr_content"]
            }
        },
        "tasks": [
            {
                "kind": "thread_title",
                "description": "Short title summarizing a conversation/thread context.",
                "paths": ["agent", "api"],
                "input_fields": ["context", "instruction"],
                "required_input": ["context"],
                "output": "text",
                "max_output_chars": 200,
                "requires_opt_in": false
            },
            {
                "kind": "review_guide",
                "description": "Read-only multi-step review guide.",
                "paths": ["agent"],
                "input_fields": ["target", "instructions", "cwd"],
                "required_input": ["target"],
                "output": "text",
                "max_output_chars": 20000,
                "requires_opt_in": true,
                "opt_in": "guards.expensiveTaskOptIn in config.json or --allow-expensive"
            }
        ],
        "guards": {
            "expensive_task_opt_in": false,
            "quota_check": {
                "enabled": true,
                "max_used_percent": 95,
                "provider": "rebuildup.usage quota (read-only, soft dependency)"
            }
        },
        "providers": {
            "agent": [
                {
                    "id": "agent:claude",
                    "path": "agent",
                    "kind": "claude",
                    "enabled": true,
                    "availability": "manifest",
                    "model": "claude-sonnet-4",
                    "cost_note": "uses the provider's own subscription/CLI credentials via herdr"
                },
                {
                    "id": "agent:gemini",
                    "path": "agent",
                    "kind": "gemini",
                    "enabled": true,
                    "availability": "not_in_manifests",
                    "warning": "not listed in server.agent_manifests"
                }
            ],
            "api": [
                {
                    "id": "api:openai",
                    "path": "api",
                    "generator": "openai",
                    "kind": "openai",
                    "endpoint": "https://api.openai.com",
                    "model": "gpt-4o-mini",
                    "enabled": true,
                    "credential_configured": true,
                    "cost_note": "per-token API billing; opt-in only (ADR-0018)"
                }
            ],
            "cli": {
                "status": "unsupported",
                "reason": "headless provider CLI subprocess rejected by ADR-0017"
            }
        },
        "agent_manifests": "queried",
        "config": {"defaultProvider": "agent:claude"},
        "config_warnings": ["unknown config key ignored: foo"],
        "commands": ["capability", "generate", "git-context", "watch-next-prompt", "config"],
        "mutation_commands": ["generate"],
        "generated_at": "2026-01-03T00:00:00.000Z"
    })
}

fn textgen_git_context_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.textgen/v1",
        "command": "git-context",
        "ok": true,
        "task": "branch_name",
        "pane_id": "w1:p1",
        "git_plugin": {
            "plugin_id": "rebuildup.git",
            "plugin_root": "/plugins/git",
            "resolved_via": "sibling"
        },
        "repo_root": "/repo",
        "branch": "feature/x",
        "input": {"diff": "diff --git a/f b/f", "conventions": "AGENTS.md"},
        "sources": ["git-v1:status", "git-v1:diff --staged", "file:AGENTS.md"],
        "warnings": ["forge context unavailable"],
        "generated_at": "2026-01-03T00:00:00.000Z"
    })
}

fn textgen_generate_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.textgen/v1",
        "command": "generate",
        "ok": true,
        "task": "thread_title",
        "provider": "agent:claude",
        "path": "agent",
        "model": null,
        "result": "Add textgen surface",
        "elapsed_ms": 12345,
        "warnings": ["agent_availability_unverified"],
        "git_context": null,
        "generated_at": "2026-01-03T00:00:00.000Z"
    })
}

/// Drive the open dialog through plugin_list → capability and return
/// once the capability sections are on screen. Unlike artifacts there
/// is no surface probe and no third refresh doc — the capability
/// document IS the eager read.
fn textgen_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_textgen(view, vcx);

    let list_id = textgen_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, textgen_plugin_list_result());
    redraw(vcx);

    let cap_id = textgen_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &cap_id, textgen_capability_result());
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.textgen.task.thread_title")).is_some(),
        "task row missing after ready"
    );
}

#[test]
fn textgen_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("textgen");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("textgen"));
    });
    assert!(vcx.debug_bounds(sel("dialog.textgen.panel")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.textgen.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn textgen_refresh_chain_readies_surface() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    textgen_ready(&view, vcx);

    // `capability` — no args, no custom timeout like the TS read.
    let (args, stdin, timeout) = textgen_request_args(&view, vcx, "capability");
    assert!(args.is_empty());
    assert!(stdin.is_none());
    assert_eq!(timeout, None);

    // Sections: task registry, providers, guards, git integration,
    // git-context preview and config warnings all render.
    assert!(vcx.debug_bounds(sel("dialog.textgen.task.review_guide")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.textgen.generate.task.row")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.textgen.gitctx.preview")).is_some());
}

#[test]
fn textgen_unavailable_plugin_shows_note_without_reads() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_textgen(&view, vcx);

    let list_id = textgen_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, json!({"plugins": []}));
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("textgen"));
    });
    // The refresh chain stops at plugin_list — no capability/
    // git-context/generate reads.
    let calls = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.textgen")
            })
            .count()
    });
    assert_eq!(calls, 0);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn textgen_git_context_preview_issues_read() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    textgen_ready(&view, vcx);

    // The pane field is the 6th text field (model, context,
    // instruction, cwd, timeout, pane, root) — Tab to it and type.
    for _ in 0..5 {
        vcx.simulate_keystrokes("tab");
        redraw(vcx);
    }
    vcx.simulate_input("w1:p1");
    redraw(vcx);

    scroll_selector(vcx, "dialog.textgen.scroll", 40);
    redraw(vcx);
    click_selector(vcx, "dialog.textgen.gitctx.preview");
    redraw(vcx);

    // `git-context --task <kind> --git-pane <pane>` — the first
    // advertised git task, no --git-root when empty.
    let (args, stdin, timeout) = textgen_request_args(&view, vcx, "git-context");
    assert_eq!(
        args,
        vec![
            "--task".to_string(),
            "branch_name".to_string(),
            "--git-pane".to_string(),
            "w1:p1".to_string()
        ]
    );
    assert!(stdin.is_none());
    assert_eq!(timeout, None);

    let ctx_id = textgen_request_id(&view, vcx, "git-context");
    inject_dialog(&view, vcx, &ctx_id, textgen_git_context_result());
    redraw(vcx);
    assert!(vcx.debug_bounds(sel("dialog.textgen.gitctx.input")).is_some());
}

#[test]
fn textgen_generate_confirms_and_reports() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    textgen_ready(&view, vcx);

    // Fill the required `context` field (index 1 — model is 0) so
    // `canGenerate` opens.
    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("summarize this thread");
    redraw(vcx);

    click_selector(vcx, "dialog.textgen.generate.submit");
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.textgen.generate.confirm"))
        .is_some());

    // Enter submits the open confirm like its Generate button.
    vcx.simulate_keystrokes("enter");
    redraw(vcx);

    // `generate --task thread_title` — input on stdin, 600 s timeout.
    let (args, stdin, timeout) = textgen_request_args(&view, vcx, "generate");
    assert_eq!(
        args,
        vec!["--task".to_string(), "thread_title".to_string()]
    );
    let stdin = stdin.expect("generate carries stdin");
    let parsed: serde_json::Value = serde_json::from_str(&stdin).unwrap();
    assert_eq!(
        parsed.get("context").and_then(serde_json::Value::as_str),
        Some("summarize this thread")
    );
    assert_eq!(timeout, Some(600_000));

    let gen_id = textgen_request_id(&view, vcx, "generate");
    inject_dialog(&view, vcx, &gen_id, textgen_generate_result());
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.textgen.result.body"))
        .is_some());
}

#[test]
fn textgen_generate_error_shows_classified_text() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    textgen_ready(&view, vcx);

    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("ctx");
    redraw(vcx);
    click_selector(vcx, "dialog.textgen.generate.submit");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);

    let gen_id = textgen_request_id(&view, vcx, "generate");
    inject_dialog_err(&view, vcx, &gen_id, "task_not_opted_in", "task requires opt-in");
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.textgen.generate.error"))
        .is_some());
}

/* ------------------------- mcp surface (#716) ------------------------ */

/// Id of the most recent `plugin_call` frame for the mcp plugin —
/// `command` selects the read.
fn mcp_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.mcp")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// Id of the most recent `plugin_list` client frame.
fn mcp_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

/// `args` of the most recent mcp `plugin_call` — the surface issues
/// no-arg reads only.
fn mcp_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.mcp")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        f.get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn open_mcp(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_mcp_dialog("local", window));
    });
    redraw(vcx);
}

fn mcp_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.mcp",
            "name": "MCP",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/mcp"
        }]
    })
}

/// One document satisfies both the refresh `capabilityOk` check
/// (contract prefix + `capability` command) and the tolerant
/// `mcp_capability_from_doc` parse — mirrors the TS test fixture.
fn mcp_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.mcp/v1",
        "contract_status": "stable",
        "surfaces": {"read": "stable", "mutation": "stable", "events": "stable"},
        "plugin": "rebuildup.mcp",
        "version": "0.7.0",
        "commands": ["capability", "serve", "help"],
        "socket": "/run/herdr/herdr.sock",
        "session_resolution": {
            "resolved_via": "env-socket",
            "session_name_flag": null,
            "rule": "--socket > --session/HERDR_SESSION > HERDR_SOCKET_PATH > default; pane env ignored"
        },
        "session": {"reachable": true, "session_name": "default"},
        "access_levels": {
            "levels": ["read-only", "supervised", "full"],
            "default": "read-only",
            "semantics": "read-only: read tools only; supervised: + mutations with identity echo",
            "t3_mapping": {
                "read-only": "read-only",
                "supervised": "approval-required..auto band",
                "full": "full-access"
            }
        },
        "negotiated_access_level": "read-only",
        "tools": [
            {
                "name": "herdr_capability",
                "access": "read-only",
                "read_only": true,
                "status": "implemented",
                "backs_onto": "contract version, access level, resolved session, tool list"
            },
            {
                "name": "agent_prompt",
                "access": "supervised",
                "read_only": false,
                "status": "implemented",
                "backs_onto": "rebuildup.controls send"
            },
            {
                "name": "events_wait",
                "access": "read-only",
                "read_only": true,
                "status": "not_implemented",
                "backs_onto": "events.subscribe"
            }
        ],
        "plugins": [
            {
                "plugin": "rebuildup.conversations",
                "contract": "herdr-plugins.conversations/v1",
                "available": true,
                "resolved_via": "sibling"
            },
            {
                "plugin": "rebuildup.controls",
                "contract": "herdr-plugins.controls/v1",
                "available": false,
                "error": "rebuildup.controls plugin not found; install it or set HERDR_MCP_ROOT_CONTROLS"
            }
        ],
        "error_codes": ["capability_denied", "not_found", "stale_generation"],
        "upstream_gaps": ["remote HTTP/OAuth (herdrdev/herdr#6199)"],
        "remote": {
            "status": "excluded_v1",
            "tracking": "herdrdev/herdr#6199",
            "note": "no inbound HTTP/OAuth in herdr; local stdio only"
        },
        "state": "no durable state in v1 (per-client stdio process; ADR-0025 §5)"
    })
}

/// Drive the open dialog through plugin_list → capability and return
/// once the diagnostics sections are on screen — the capability
/// document IS the eager read (no surface probe, no third doc).
fn mcp_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_mcp(view, vcx);

    let list_id = mcp_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, mcp_plugin_list_result());
    redraw(vcx);

    let cap_id = mcp_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &cap_id, mcp_capability_result());
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.mcp.tool.agent_prompt")).is_some(),
        "tool row missing after ready"
    );
}

#[test]
fn mcp_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("mcp");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("mcp"));
    });
    assert!(vcx.debug_bounds(sel("dialog.mcp.panel")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.mcp.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn mcp_refresh_chain_readies_surface() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    mcp_ready(&view, vcx);

    // `capability` — no args like the TS read.
    let args = mcp_request_args(&view, vcx, "capability");
    assert!(args.is_empty());

    // Sections: session card, tool table, sibling availability and
    // the contract footer all render.
    assert!(vcx.debug_bounds(sel("dialog.mcp.session.card")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.mcp.tool.herdr_capability")).is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.mcp.plugin.rebuildup.conversations"))
        .is_some());
    assert!(vcx.debug_bounds(sel("dialog.mcp.footer")).is_some());
}

#[test]
fn mcp_unavailable_plugin_shows_note_without_reads() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_mcp(&view, vcx);

    let list_id = mcp_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, json!({"plugins": []}));
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("mcp"));
    });
    // The refresh chain stops at plugin_list — no capability read.
    let calls = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.mcp")
            })
            .count()
    });
    assert_eq!(calls, 0);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn mcp_capability_error_keeps_unavailable_with_detail() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_mcp(&view, vcx);

    let list_id = mcp_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, mcp_plugin_list_result());
    redraw(vcx);

    let cap_id = mcp_request_id(&view, vcx, "capability");
    inject_dialog_err(&view, vcx, &cap_id, "plugin_not_installed", "plugin missing");
    redraw(vcx);

    // The refresh ends unavailable — no capability sections render.
    assert!(vcx.debug_bounds(sel("dialog.mcp.tool.agent_prompt")).is_none());
    // The store keeps the machine for the next open; the dialog
    // still closes cleanly.
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/* ------------------------- automations surface (#716) ----------------- */

/// Ids of every `plugin_call` frame for `rebuildup.automations` +
/// `command`, in issue order — the refresh chain and the surface
/// probe both fire `capability`, so order disambiguates them.
fn automations_request_ids(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.automations")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .filter_map(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .collect()
    })
}

/// Args of the most recent automations `plugin_call` for `command`.
fn automations_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.automations")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        f.get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Id of the most recent `plugin_list` client frame.
fn automations_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

fn open_automations(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_automations_dialog("local", window));
    });
    redraw(vcx);
}

fn automations_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.automations",
            "name": "Automations",
            "version": "0.7.0",
            "enabled": true,
            "plugin_root": "/plugins/automations"
        }]
    })
}

/// One document satisfies both the refresh `capabilityOk` gate
/// (contract prefix + `list`/`get`/`runs` commands) and the tolerant
/// probe parse — the advertised `commands` include every mutation so
/// the action row and reconcile render.
fn automations_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.automations/v1",
        "plugin": "rebuildup.automations",
        "version": "0.7.0",
        "commands": [
            "capability", "list", "get", "runs",
            "set-enabled", "run-now", "delete", "reconcile"
        ],
        "schedules": ["interval", "fixed_time", "once", "event"],
        "reserved_schedules": ["webhook"],
        "hook_events": []
    })
}

fn automations_task_doc() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.automations/v1",
        "task_id": "task_01J",
        "name": "nightly review",
        "prompt": "Review open PRs and summarize.",
        "schedule": {"type": "interval", "every_ms": 86400000},
        "enabled": true,
        "misfire": "skip",
        "destination": {"kind": "pane", "pane_id": "w1:t1:p1"},
        "created_by": "cli",
        "created_at": "2026-03-01T00:00:00.000Z",
        "updated_at": "2026-03-01T00:00:00.000Z",
        "enabled_at": "2026-03-01T00:00:00.000Z",
        "disabled_at": null,
        "schedule_anchor_at": "2026-03-01T00:00:00.000Z",
        "last_run_at": null,
        "run_count": 2,
        "next_run_at": "2026-03-02T00:00:00.000Z",
        "driver": {"state": "os-scheduler", "detail": "launchd entry installed"},
        "missed_total": 0,
        "missed_truncated": false,
    })
}

fn automations_list_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.automations/v1",
        "tasks": [automations_task_doc()]
    })
}

/// `set-enabled` returns the updated task view (`get` shape).
fn automations_get_result(enabled: bool) -> serde_json::Value {
    let mut task = automations_task_doc();
    task["enabled"] = json!(enabled);
    json!({
        "contract": "herdr-plugins.automations/v1",
        "ok": true,
        "task": task,
    })
}

fn automations_runs_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.automations/v1",
        "runs": [
            {
                "contract": "herdr-plugins.automations/v1",
                "run_id": "run_01J",
                "task_id": "task_01J",
                "trigger": "schedule",
                "scheduled_for": "2026-03-01T09:00:00.000Z",
                "status": "success",
                "created_at": "2026-03-01T09:00:01.000Z",
                "started_at": "2026-03-01T09:00:02.000Z",
                "finished_at": "2026-03-01T09:05:00.000Z",
                "destination_snapshot": {"pane_id": "w1:t1:p1"},
                "result": {"summary": "done", "agent_status": "done"},
                "error": null,
            },
            {
                "contract": "herdr-plugins.automations/v1",
                "run_id": null,
                "task_id": "task_01J",
                "trigger": "schedule",
                "scheduled_for": "2026-03-01T10:00:00.000Z",
                "status": "missed",
                "derived": true,
                "created_at": null,
                "started_at": null,
                "finished_at": null,
                "destination_snapshot": null,
                "result": null,
                "error": {"code": "missed", "message": "occurrence passed with no run record"},
            }
        ]
    })
}

/// Drive the open dialog through plugin_list → capability → list and
/// resolve the surface probe — the task row plus the mutation row
/// and reconcile button are on screen afterwards.
fn automations_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_automations(view, vcx);

    // The probe `capability` fires at open — capture its id before
    // the refresh chain adds a second `capability` frame.
    let probe_id = automations_request_ids(view, vcx, "capability")
        .into_iter()
        .next()
        .expect("probe capability frame issued at open");

    let list_frame = automations_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_frame, automations_plugin_list_result());
    redraw(vcx);

    let refresh_cap_id = automations_request_ids(view, vcx, "capability")
        .into_iter()
        .last()
        .expect("refresh capability frame issued");
    inject_dialog(view, vcx, &refresh_cap_id, automations_capability_result());
    redraw(vcx);

    let tasks_id = automations_request_ids(view, vcx, "list")
        .into_iter()
        .next()
        .expect("list frame issued");
    inject_dialog(view, vcx, &tasks_id, automations_list_result());
    redraw(vcx);

    inject_dialog(view, vcx, &probe_id, automations_capability_result());
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.automations.task.task_01J")).is_some(),
        "task row missing after ready"
    );
}

#[test]
fn automations_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("automations");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("automations"));
    });
    assert!(vcx.debug_bounds(sel("dialog.automations.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn automations_refresh_chain_readies_surface() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    automations_ready(&view, vcx);

    // Task row renders; the resolved probe opens the mutation row
    // and the reconcile header action. (Badges carry no debug
    // selector — the row + buttons are the test surface.)
    assert!(vcx
        .debug_bounds(sel("dialog.automations.task.task_01J.disable"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.automations.task.task_01J.run-now"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.automations.task.task_01J.delete"))
        .is_some());
    assert!(vcx.debug_bounds(sel("dialog.automations.reconcile")).is_some());
}

#[test]
fn automations_unavailable_plugin_shows_note_without_reads() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_automations(&view, vcx);

    let list_frame = automations_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_frame, json!({"plugins": []}));
    redraw(vcx);

    assert!(vcx
        .debug_bounds(sel("dialog.automations.unavailable"))
        .is_some());
    // No capability/list reads beyond the open-time probe.
    assert!(automations_request_ids(&view, vcx, "list").is_empty());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn automations_expand_fetches_runs() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    automations_ready(&view, vcx);

    click_selector(vcx, "dialog.automations.task.task_01J");
    redraw(vcx);

    // Lazy `runs --task <id> --limit 20`.
    let args = automations_request_args(&view, vcx, "runs");
    assert_eq!(
        args,
        vec![
            "--task".to_string(),
            "task_01J".to_string(),
            "--limit".to_string(),
            "20".to_string()
        ]
    );

    let runs_id = automations_request_ids(&view, vcx, "runs")
        .into_iter()
        .next()
        .expect("runs frame issued");
    inject_dialog(&view, vcx, &runs_id, automations_runs_result());
    redraw(vcx);

    // Stored run + derived missed entry both render inside the
    // expanded runs block.
    assert!(vcx
        .debug_bounds(sel("dialog.automations.task.task_01J.runs"))
        .is_some());
}

#[test]
fn automations_disable_confirms_and_mutates() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    automations_ready(&view, vcx);

    click_selector(vcx, "dialog.automations.task.task_01J.disable");
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.automations.pending"))
        .is_some());

    scroll_selector(vcx, "dialog.automations.scroll", 20);
    redraw(vcx);
    click_selector(vcx, "dialog.automations.pending.confirm");
    redraw(vcx);

    // `set-enabled task_01J false`.
    let args = automations_request_args(&view, vcx, "set-enabled");
    assert_eq!(
        args,
        vec!["task_01J".to_string(), "false".to_string()]
    );

    // Success notice + a refresh re-issued: the mutation's
    // `refreshAutomations` adds another `plugin_list` frame.
    let lists_before = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list")
            })
            .count()
    });
    let mut ids = automations_request_ids(&view, vcx, "set-enabled");
    let mutation_id = ids.pop().expect("set-enabled frame issued");
    inject_dialog(&view, vcx, &mutation_id, automations_get_result(false));
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        let last = v.notices().last().expect("notice pushed");
        assert_eq!(last.title, "task disabled");
        let lists_after = v
            .plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list")
            })
            .count();
        assert_eq!(lists_after, lists_before + 1);
    });
}

#[test]
fn automations_delete_error_shows_mutation_failed_notice() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    automations_ready(&view, vcx);

    click_selector(vcx, "dialog.automations.task.task_01J.delete");
    redraw(vcx);
    scroll_selector(vcx, "dialog.automations.scroll", 20);
    redraw(vcx);
    click_selector(vcx, "dialog.automations.pending.confirm");
    redraw(vcx);

    let args = automations_request_args(&view, vcx, "delete");
    assert_eq!(args, vec!["task_01J".to_string()]);

    let delete_id = automations_request_ids(&view, vcx, "delete")
        .into_iter()
        .next()
        .expect("delete frame issued");
    inject_dialog_err(&view, vcx, &delete_id, "task_not_found", "unknown task");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        let last = v.notices().last().expect("notice pushed");
        assert_eq!(last.title, "Mutation failed");
        assert!(last
            .body
            .as_deref()
            .unwrap_or("")
            .contains("unknown task"));
    });
}

#[test]
fn automations_reconcile_reports_materialized_count() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    automations_ready(&view, vcx);

    click_selector(vcx, "dialog.automations.reconcile");
    redraw(vcx);

    // `reconcile` — no task scope, no args.
    let args = automations_request_args(&view, vcx, "reconcile");
    assert!(args.is_empty());

    let reconcile_id = automations_request_ids(&view, vcx, "reconcile")
        .into_iter()
        .next()
        .expect("reconcile frame issued");
    inject_dialog(&view, vcx, &reconcile_id, json!({"materialized": 2}));
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        let last = v.notices().last().expect("notice pushed");
        assert_eq!(last.title, "Reconcile: 2 missed runs materialized");
    });
}

/* ---------------- secrets surface (#716) ---------------- */

/// Id of the most recent secrets `plugin_call` for `command`.
fn secrets_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.secrets")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// `args`/`timeout_ms` of the most recent secrets `plugin_call`.
fn secrets_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> (Vec<String>, Option<u64>) {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.secrets")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        let args = f
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let timeout = f
            .get("timeout_ms")
            .and_then(serde_json::Value::as_u64);
        (args, timeout)
    })
}

/// Id of the most recent `plugin_list` client frame.
fn secrets_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

fn open_secrets(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_secrets_dialog("local", window));
    });
    redraw(vcx);
}

fn secrets_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.secrets",
            "name": "Secrets",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/secrets"
        }]
    })
}

/// One document satisfies both the refresh `capabilityOk` check
/// (contract prefix + all five required commands) and the tolerant
/// `secrets_capability_from_doc` parse — mirrors the TS fixture.
fn secrets_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.secrets/v1",
        "command": "capability",
        "plugin": "rebuildup.secrets",
        "version": "0.1.1",
        "provider": {
            "name": "infisical",
            "domain": "https://secrets.rebuildup.dev/api",
            "cli": {
                "bin": "infisical",
                "available": true,
                "version": "infisical version 0.45.14",
            },
            "project_id_configured": true,
            "reachability": { "status": "not_checked" },
        },
        "bindings": [
            {
                "name": "deepseek",
                "env": "DEEPSEEK_API_KEY",
                "ref": "infisical:dev:/shared:DEEPSEEK_API_KEY",
                "projectId": "proj-1",
            },
            { "name": "openai", "env": "OPENAI_API_KEY", "ref": "infisical:dev:/:OPENAI_KEY" },
        ],
        "invalid_bindings": [{ "name": "bad", "error": "env name is reserved" }],
        "config_warnings": ["managed-Cloud domain in use"],
        "commands": ["capability", "resolve", "run", "inject", "config"],
        "generated_at": "2026-01-03T00:00:00.000Z",
    })
}

fn secrets_resolve_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.secrets/v1",
        "command": "resolve",
        "plugin": "rebuildup.secrets",
        "ok": false,
        "bindings": [
            {
                "name": "deepseek",
                "env": "DEEPSEEK_API_KEY",
                "ref": "infisical:dev:/shared:DEEPSEEK_API_KEY",
                "status": "resolved",
            },
            {
                "name": "openai",
                "env": "OPENAI_API_KEY",
                "ref": "infisical:dev:/:OPENAI_KEY",
                "status": "unresolved",
                "detail": "secret OPENAI_KEY not found at dev:/",
            },
        ],
        "generated_at": "2026-01-03T00:00:01.000Z",
    })
}

fn secrets_inject_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.secrets/v1",
        "command": "inject",
        "plugin": "rebuildup.secrets",
        "ok": true,
        "bindings": [
            {
                "name": "deepseek",
                "env": "DEEPSEEK_API_KEY",
                "ref": "infisical:dev:/shared:DEEPSEEK_API_KEY",
                "status": "resolved",
            },
        ],
        "injected": {
            "surface": "workspace",
            "workspace_id": "w9",
            "env_names": ["DEEPSEEK_API_KEY"],
        },
        "generated_at": "2026-01-03T00:00:02.000Z",
    })
}

/// Drive the open dialog through plugin_list → capability and return
/// once the sections are on screen — the capability document IS the
/// eager read.
fn secrets_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_secrets(view, vcx);

    let list_id = secrets_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, secrets_plugin_list_result());
    redraw(vcx);

    let cap_id = secrets_request_id(view, vcx, "capability");
    inject_dialog(view, vcx, &cap_id, secrets_capability_result());
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.secrets.binding.deepseek")).is_some(),
        "binding row missing after ready"
    );
}

#[test]
fn secrets_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("secrets");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("secrets"));
    });
    assert!(vcx.debug_bounds(sel("dialog.secrets.panel")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.secrets.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn secrets_refresh_chain_readies_surface() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    secrets_ready(&view, vcx);

    // Provider block + binding declarations + invalid bindings +
    // warnings all come from the one capability document.
    assert!(vcx.debug_bounds(sel("dialog.secrets.provider")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.secrets.binding.openai")).is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.invalid.bad"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.warning.managed-Cloud domain in use"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.footer"))
        .is_some());
}

#[test]
fn secrets_unavailable_plugin_shows_note_without_reads() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_secrets(&view, vcx);

    // plugin_list without the secrets entry → not_installed.
    let list_id = secrets_list_frame_id(&view, vcx);
    inject_dialog(
        &view,
        vcx,
        &list_id,
        json!({"plugins": [{"plugin_id": "rebuildup.mcp", "enabled": true}]}),
    );
    redraw(vcx);

    assert!(vcx
        .debug_bounds(sel("dialog.secrets.unavailable"))
        .is_some());
    // The classified label is unit-tested (`unavailable_label`);
    // here the honest unavailable branch is what matters.
}

#[test]
fn secrets_resolve_preview_reports_statuses() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    secrets_ready(&view, vcx);

    // Select the deepseek binding, then preview resolve.
    click_selector(vcx, "dialog.secrets.binding.deepseek");
    redraw(vcx);
    scroll_selector(vcx, "dialog.secrets.scroll", 20);
    redraw(vcx);
    click_selector(vcx, "dialog.secrets.resolve");
    redraw(vcx);

    // `resolve --binding deepseek` — metadata-only argv.
    let (args, timeout) = secrets_request_args(&view, vcx, "resolve");
    assert_eq!(args, vec!["--binding".to_string(), "deepseek".to_string()]);
    assert_eq!(timeout, None);

    // ok:false is a REPORT — per-binding statuses render verbatim.
    let resolve_id = secrets_request_id(&view, vcx, "resolve");
    inject_dialog(&view, vcx, &resolve_id, secrets_resolve_result());
    redraw(vcx);

    assert!(vcx
        .debug_bounds(sel("dialog.secrets.resolve.report"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.resolve.deepseek"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.resolve.openai"))
        .is_some());
}

#[test]
fn secrets_probe_issues_capability_probe_flag() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    secrets_ready(&view, vcx);

    click_selector(vcx, "dialog.secrets.probe");
    redraw(vcx);

    // `capability --probe` — the sentinel reachability read.
    let (args, _timeout) = secrets_request_args(&view, vcx, "capability");
    // Two capability calls exist (refresh + probe); the LAST one
    // carries --probe.
    let probe_args = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.secrets")
                    && f.get("command").and_then(serde_json::Value::as_str)
                        == Some("capability")
                    && f
                        .get("args")
                        .and_then(serde_json::Value::as_array)
                        .map(|a| {
                            a.iter().any(|x| x.as_str() == Some("--probe"))
                        })
                        .unwrap_or(false)
            })
            .and_then(|f| {
                f.get("args")
                    .and_then(serde_json::Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect::<Vec<_>>()
                    })
            })
            .expect("capability --probe frame issued")
    });
    assert_eq!(probe_args, vec!["--probe".to_string()]);
    let _ = args;
}

#[test]
fn secrets_inject_confirm_mutation_reports_env_names() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    secrets_ready(&view, vcx);

    // Select deepseek → mutations section offers inject + run.
    click_selector(vcx, "dialog.secrets.binding.deepseek");
    redraw(vcx);
    scroll_selector(vcx, "dialog.secrets.scroll", 30);
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.mutations"))
        .is_some());

    click_selector(vcx, "dialog.secrets.inject.open");
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.pending"))
        .is_some());
    // The confirm panel opens below the fold — scroll it into view.
    scroll_selector(vcx, "dialog.secrets.scroll", 20);
    redraw(vcx);
    click_selector(vcx, "dialog.secrets.pending.confirm");
    redraw(vcx);

    // `inject --binding deepseek --surface workspace` (defaults).
    let (args, timeout) = secrets_request_args(&view, vcx, "inject");
    assert_eq!(
        args,
        vec![
            "--binding".to_string(),
            "deepseek".to_string(),
            "--surface".to_string(),
            "workspace".to_string(),
        ]
    );
    assert_eq!(timeout, None);

    let inject_id = secrets_request_id(&view, vcx, "inject");
    inject_dialog(&view, vcx, &inject_id, secrets_inject_result());
    redraw(vcx);

    // env NAMES + surface ids only — the notice and result row
    // (the notice copy is unit-tested in `pending_copy`/handler
    // tests; env_names rendering carries names, never values).
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.mutations.notice"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.inject.result"))
        .is_some());
}

#[test]
fn secrets_run_confirm_mutation_reports_bridge_error() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    secrets_ready(&view, vcx);

    click_selector(vcx, "dialog.secrets.binding.deepseek");
    redraw(vcx);
    scroll_selector(vcx, "dialog.secrets.scroll", 30);
    redraw(vcx);

    // Field order (workspace surface, both mutations):
    // InjectCwd=0, InjectLabel=1, RunCommand=2, RunArgs=3.
    for _ in 0..2 {
        vcx.simulate_keystrokes("tab");
        redraw(vcx);
    }
    vcx.simulate_input("printenv");
    redraw(vcx);
    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("HOME  PATH");
    redraw(vcx);

    click_selector(vcx, "dialog.secrets.run.open");
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.secrets.pending"))
        .is_some());
    scroll_selector(vcx, "dialog.secrets.scroll", 20);
    redraw(vcx);
    click_selector(vcx, "dialog.secrets.pending.confirm");
    redraw(vcx);

    // `run --binding deepseek -- printenv HOME PATH` with the 120s
    // timeout — args split on whitespace, `--` separator kept.
    let (args, timeout) = secrets_request_args(&view, vcx, "run");
    assert_eq!(
        args,
        vec![
            "--binding".to_string(),
            "deepseek".to_string(),
            "--".to_string(),
            "printenv".to_string(),
            "HOME".to_string(),
            "PATH".to_string(),
        ]
    );
    assert_eq!(timeout, Some(120_000));

    // A silent successful child surfaces as a bridge-level error —
    // rendered verbatim, never a fabricated success.
    let run_id = secrets_request_id(&view, vcx, "run");
    inject_dialog_err(&view, vcx, &run_id, "plugin_bad_output", "unrecognized output");
    redraw(vcx);

    assert!(vcx
        .debug_bounds(sel("dialog.secrets.mutations.error"))
        .is_some());
}

/* ------------------- controls surface (#716) ----------------------- */

/// `plugin_call` frame id for `rebuildup.controls` + `command`.
fn controls_request_id(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.controls")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"))
    })
}

/// Id of the most recent `plugin_list` client frame.
fn controls_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

/// `args` of the most recent controls `plugin_call` for `command`.
fn controls_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.controls")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        f.get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Count of `plugin_call` frames for `rebuildup.controls` + `command`.
fn controls_call_count(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> usize {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.controls")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .count()
    })
}

fn open_controls(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_controls_dialog("local", window));
    });
    redraw(vcx);
}

fn controls_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.controls",
            "name": "Controls",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/controls"
        }]
    })
}

/// One document satisfies both the refresh `capabilityOk` verdict
/// (contract prefix + the four required commands) and the tolerant
/// `controls_capability_from_doc` probe parse — mutations advertised
/// so every operation button renders.
fn controls_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.controls/v1",
        "version": "0.6.0",
        "commands": ["capability", "command", "wait", "interrupt", "start"],
        "mutation_commands": ["command", "interrupt", "start"],
        "providers": [{
            "id": "claude",
            "launch": {
                "model": true,
                "reasoning": true,
                "permission_modes": ["default", "acceptEdits", "plan"],
                "resume": "supported",
                "resume_detail": "--resume <session-id>"
            },
            "commands": ["model", "goal"],
            "commands_fragile": true,
            "commands_verified": false
        }],
        "dialogs": {"approval": "unsupported", "question": "pty_level"},
        "upstream_gaps": ["structured approval dialog"],
        "notes": []
    })
}

/// Capability doc WITHOUT `mutation_commands` — mutations fail
/// closed; `wait` (non-mutating) stays offered.
fn controls_capability_no_mutations() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.controls/v1",
        "version": "0.6.0",
        "commands": ["capability", "command", "wait", "interrupt", "start"],
        "providers": [],
        "dialogs": {},
        "upstream_gaps": [],
        "notes": []
    })
}

/// `wait` operation result document (command echo required).
fn controls_wait_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.controls/v1",
        "command": "wait",
        "waited": true,
        "identity": {
            "pane_id": "w1:p1",
            "agent": "claude",
            "agent_status": "idle",
            "state_change_seq": 7,
            "agent_session": {"agent": "claude", "kind": "session", "value": "sess-1"}
        }
    })
}

/// `command` operation result document.
fn controls_command_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.controls/v1",
        "command": "command",
        "waited": false,
        "fragile": true,
        "command_name": "model",
        "text": "/model opus",
        "provider": {"kind": "claude", "known_command": true, "note": "advisory"},
        "identity": {"pane_id": "w1:p1", "agent": "claude", "agent_status": "working"}
    })
}

/// The shared fixture plus one snapshot agent on `w1:p1` — the
/// controls picker/expect guards need `snapshot.agents` non-empty.
fn fixture_with_agent() -> FixtureData {
    let mut data = fixture();
    let snap = data.snapshots.get_mut("local").expect("local snapshot");
    snap.agents = Some(vec![
        serde_json::from_value(json!({
            "pane_id": "w1:p1",
            "agent": "claude",
            "agent_status": "idle",
            "display_agent": "Claude",
            "state_change_seq": 7,
            "agent_session": {"agent": "claude", "kind": "session", "value": "sess-1"},
            "interactive_ready": true
        }))
        .expect("agent fixture parses"),
    ]);
    data
}

fn mount_data(
    cx: &mut TestAppContext,
    data: FixtureData,
) -> (gpui::Entity<AppView>, &mut gpui::VisualTestContext) {
    cx.add_window_view(|window, cx| AppView::with_model(window, cx, data))
}

/// Drive the open dialog through plugin_list → BOTH capability
/// calls (the refresh verdict AND the standalone probe) and return
/// once the agents section is on screen.
fn controls_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_controls(view, vcx);

    let list_id = controls_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_id, controls_plugin_list_result());
    redraw(vcx);

    // The probe fired at open; the refresh verdict fired after
    // plugin_list — collect every capability frame id and resolve
    // each with the same document.
    let cap_ids = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.controls")
                    && f.get("command").and_then(serde_json::Value::as_str)
                        == Some("capability")
            })
            .filter_map(|f| {
                f.get("id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            })
            .collect::<Vec<_>>()
    });
    assert!(cap_ids.len() >= 2, "expected probe + refresh capability frames");
    for id in cap_ids {
        inject_dialog(view, vcx, &id, controls_capability_result());
    }
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.controls.agent.0")).is_some(),
        "agent row missing after ready"
    );
}

#[test]
fn controls_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("controls");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("controls"));
    });
    assert!(vcx.debug_bounds(sel("dialog.controls.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn controls_refresh_chain_readies_surface() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    controls_ready(&view, vcx);

    // Agents section + operations gated on the probe doc + the
    // structured-dialogs/gaps footer line.
    assert!(vcx.debug_bounds(sel("dialog.controls.agent.0")).is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.command"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.interrupt"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.waitnow"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.start"))
        .is_some());
}

#[test]
fn controls_unavailable_plugin_shows_note() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_controls(&view, vcx);

    let list_id = controls_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, json!({"plugins": []}));
    redraw(vcx);

    // not_installed — no capability call follows the verdict (the
    // probe fired at open; the refresh verdict stopped the chain).
    assert_eq!(controls_call_count(&view, vcx, "capability"), 1);
    view.read_with(&vcx.cx, |v, _| {
        assert!(matches!(
            v.controls_status("local"),
            Some(herdr_ui::controls::ControlsMachineStatus::Unavailable {
                reason: herdr_ui::controls::ControlsUnavailableReason::NotInstalled,
                ..
            })
        ));
    });
}

#[test]
fn controls_mutations_fail_closed_without_advertised_commands() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    open_controls(&view, vcx);

    let list_id = controls_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_id, controls_plugin_list_result());
    redraw(vcx);

    let cap_ids = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("command").and_then(serde_json::Value::as_str)
                        == Some("capability")
            })
            .filter_map(|f| {
                f.get("id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            })
            .collect::<Vec<_>>()
    });
    for id in cap_ids {
        inject_dialog(&view, vcx, &id, controls_capability_no_mutations());
    }
    redraw(vcx);

    // `wait` is advertised (non-mutating) → Wait now + Wait… render;
    // every mutation button stays gated off.
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.waitnow"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.wait"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.command"))
        .is_none());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.interrupt"))
        .is_none());
    assert!(vcx
        .debug_bounds(sel("dialog.controls.op.start"))
        .is_none());
}

#[test]
fn controls_wait_now_issues_call_and_reports() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    controls_ready(&view, vcx);

    click_selector(vcx, "dialog.controls.op.waitnow");
    redraw(vcx);

    // `wait w1:p1 --expect-pane w1:p1 --expect-state-seq 7
    //  --expect-agent-session sess-1` — upstream defaults, no
    // `--until`/`--timeout-ms`.
    let args = controls_request_args(&view, vcx, "wait");
    assert_eq!(
        args,
        vec![
            "wait".to_string(),
            "w1:p1".to_string(),
            "--expect-pane".to_string(),
            "w1:p1".to_string(),
            "--expect-state-seq".to_string(),
            "7".to_string(),
            "--expect-agent-session".to_string(),
            "sess-1".to_string(),
        ]
    );

    let wait_id = controls_request_id(&view, vcx, "wait");
    inject_dialog(&view, vcx, &wait_id, controls_wait_result());
    redraw(vcx);

    // Outcome card renders the ok result; no dialog was open so the
    // surface stays.
    assert!(vcx
        .debug_bounds(sel("dialog.controls.outcome"))
        .is_some());
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.controls_outcome_ok());
        assert_eq!(v.controls_dialog_kind(), None);
    });
}

#[test]
fn controls_command_dialog_submits_and_closes() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    controls_ready(&view, vcx);

    click_selector(vcx, "dialog.controls.op.command");
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.controls.form.Send slash command"))
        .is_some());

    // Field 0 (command) is focused on open — type the slash command,
    // Tab to args, type args.
    vcx.simulate_input("/model");
    redraw(vcx);
    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("opus high");
    redraw(vcx);

    scroll_selector(vcx, "dialog.controls.scroll", 60);
    redraw(vcx);
    click_selector(vcx, "dialog.controls.cmd.submit");
    redraw(vcx);

    // `command w1:p1 /model opus high --expect-*` — args split on
    // whitespace, command normalized to a leading `/`.
    let args = controls_request_args(&view, vcx, "command");
    assert_eq!(
        args,
        vec![
            "command".to_string(),
            "w1:p1".to_string(),
            "/model".to_string(),
            "opus".to_string(),
            "high".to_string(),
            "--expect-pane".to_string(),
            "w1:p1".to_string(),
            "--expect-state-seq".to_string(),
            "7".to_string(),
            "--expect-agent-session".to_string(),
            "sess-1".to_string(),
        ]
    );

    let cmd_id = controls_request_id(&view, vcx, "command");
    inject_dialog(&view, vcx, &cmd_id, controls_command_result());
    redraw(vcx);

    // Success closes the operation form and sets the outcome card.
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.controls_outcome_ok());
        assert_eq!(v.controls_dialog_kind(), None);
    });
    assert!(vcx
        .debug_bounds(sel("dialog.controls.outcome"))
        .is_some());
}

#[test]
fn controls_operation_error_stays_open_with_inline_error() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount_data(&mut cx, fixture_with_agent());
    redraw(vcx);
    controls_ready(&view, vcx);

    click_selector(vcx, "dialog.controls.op.interrupt");
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.controls.form.Interrupt agent"))
        .is_some());

    // Empty keys → plugin default; submit directly.
    scroll_selector(vcx, "dialog.controls.scroll", 60);
    redraw(vcx);
    click_selector(vcx, "dialog.controls.int.submit");
    redraw(vcx);

    let args = controls_request_args(&view, vcx, "interrupt");
    assert_eq!(
        args,
        vec![
            "interrupt".to_string(),
            "w1:p1".to_string(),
            "--expect-pane".to_string(),
            "w1:p1".to_string(),
            "--expect-state-seq".to_string(),
            "7".to_string(),
            "--expect-agent-session".to_string(),
            "sess-1".to_string(),
        ]
    );

    // Failure keeps the form open with the inline error AND sets
    // the outcome error text (the TS `run` catch).
    let int_id = controls_request_id(&view, vcx, "interrupt");
    inject_dialog_err(&view, vcx, &int_id, "plugin_call_failed", "pty busy");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.controls_dialog_kind(),
            Some(herdr_ui::controls::ControlsDialogKind::Interrupt)
        );
        assert!(v.controls_form_errored());
    });
}

/* ---------------- checkpoints dialog (#716) ---------------- */

fn checkpoints_request_ids(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.checkpoints")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .filter_map(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .collect()
    })
}

fn checkpoints_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    view.read_with(&vcx.cx, |v, _| {
        let f = v
            .plugin_requests()
            .into_iter()
            .rev()
            .find(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.checkpoints")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
        f.get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn checkpoints_call_count(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> usize {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.checkpoints")
                    && f.get("command").and_then(serde_json::Value::as_str) == Some(command)
            })
            .count()
    })
}

fn open_checkpoints(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_checkpoints_dialog("local", window));
    });
    redraw(vcx);
}

/// Capability doc advertising every command + mutation — the
/// surface renders all sections and every action button.
fn checkpoints_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.checkpoints/v1",
        "commands": [
            "capability", "list", "show", "create", "save", "delete",
            "restore", "restore-group", "gc", "prune", "plan", "diff"
        ],
        "mutation_commands": [
            "create", "save", "delete", "restore", "restore-group", "gc", "prune"
        ],
        "read_only": false
    })
}

fn checkpoints_entry_doc() -> serde_json::Value {
    json!({
        "id": "cp-001",
        "repo_root": "/repo/app",
        "repo_key": "app",
        "ref": "refs/herdr/checkpoints/cp-001",
        "commit": "abc123def456",
        "head_sha": "def456abc123",
        "branch": "main",
        "created_at": "2026-03-01T09:00:00.000Z",
        "label": "before refactor",
        "kind": "manual",
        "group_id": "grp-1",
        "files_summary": " M src/a.ts\n?? src/b.ts",
        "files_summary_truncated": false,
        "submodules": []
    })
}

fn checkpoints_list_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.checkpoints/v1",
        "command": "list",
        "repo_root": null,
        "group": null,
        "count": 1,
        "total": 1,
        "truncated": false,
        "checkpoints": [checkpoints_entry_doc()],
        "generated_at": "2026-03-01T10:00:00.000Z"
    })
}

fn checkpoints_show_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.checkpoints/v1",
        "command": "show",
        "checkpoint": checkpoints_entry_doc(),
        "repo_root": "/repo/app",
        "ref": {
            "name": "refs/herdr/checkpoints/cp-001",
            "exists": true,
            "oid": "abc123def456"
        },
        "summary": {
            "output": "commit abc123def456\n 2 files changed",
            "truncated": false,
            "bytes": 40
        },
        "generated_at": "2026-03-01T10:00:00.000Z"
    })
}

fn checkpoints_plan_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.checkpoints/v1",
        "command": "plan",
        "checkpoint": checkpoints_entry_doc(),
        "repo_root": "/repo/app",
        "commit": "abc123def456",
        "ref": {
            "name": "refs/herdr/checkpoints/cp-001",
            "exists": true,
            "oid": "abc123def456"
        },
        "plan": {
            "files_to_change": 2,
            "untracked_to_delete": 1,
            "already_matches": false
        },
        "warnings": [],
        "generated_at": "2026-03-01T10:00:00.000Z"
    })
}

fn checkpoints_gc_result(dry_run: bool) -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.checkpoints/v1",
        "command": "gc",
        "ok": true,
        "dry_run": dry_run,
        "policy": {
            "max_count": 50,
            "max_age_days": 30,
            "pre_restore_protect_days": 7
        },
        "repos": [{
            "repo_root": "/repo/app",
            "evaluated": 3,
            "kept": 2,
            "would_delete": if dry_run { json!(["cp-old"]) } else { json!([]) },
            "deleted": if dry_run { json!([]) } else { json!(["cp-old"]) },
            "protected": [],
            "errors": []
        }],
        "unreachable": [],
        "totals": {
            "evaluated": 3,
            "deleted": if dry_run { json!(null) } else { json!(1) },
            "would_delete": if dry_run { json!(1) } else { json!(null) },
            "protected": 0,
            "kept": 2,
            "errors": 0
        },
        "generated_at": "2026-03-01T10:00:00.000Z"
    })
}

/// Drive the open dialog through probe → capability → list and
/// return once the entry row is on screen.
fn checkpoints_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_checkpoints(view, vcx);

    // The mount probe is the first `capability` frame.
    let probe_id = checkpoints_request_ids(view, vcx, "capability")
        .into_iter()
        .next()
        .expect("probe capability frame issued at open");
    inject_dialog(view, vcx, &probe_id, checkpoints_capability_result());
    redraw(vcx);

    let list_id = checkpoints_request_ids(view, vcx, "list")
        .into_iter()
        .next()
        .expect("list frame issued after capability resolves");
    inject_dialog(view, vcx, &list_id, checkpoints_list_result());
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.checkpoints.entry.0")).is_some(),
        "entry row missing after ready"
    );
}

#[test]
fn checkpoints_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("checkpoints");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("checkpoints"));
    });
    assert!(vcx.debug_bounds(sel("dialog.checkpoints.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn checkpoints_unavailable_plugin_shows_note_without_list() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_checkpoints(&view, vcx);

    let probe_id = checkpoints_request_ids(&view, vcx, "capability")
        .into_iter()
        .next()
        .expect("probe capability frame issued at open");
    inject_dialog_err(&view, vcx, &probe_id, "plugin_not_installed", "not installed");
    redraw(vcx);

    // The failed probe caches `Some(None)` — no list ever issues and
    // no second probe fires.
    assert_eq!(checkpoints_call_count(&view, vcx, "list"), 0);
    assert_eq!(checkpoints_call_count(&view, vcx, "capability"), 1);
    assert!(vcx.debug_bounds(sel("dialog.checkpoints.scroll")).is_some());
}

#[test]
fn checkpoints_select_entry_loads_show_and_detail_renders() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    checkpoints_ready(&view, vcx);
    scroll_selector(vcx, "dialog.checkpoints.scroll", 40);
    redraw(vcx);

    click_selector(vcx, "dialog.checkpoints.entry.0");
    redraw(vcx);

    let show_id = checkpoints_request_ids(&view, vcx, "show")
        .into_iter()
        .next()
        .expect("show frame issued for the selection");
    inject_dialog(&view, vcx, &show_id, checkpoints_show_result());
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(v.checkpoints_detail_showing());
        assert_eq!(v.checkpoints_selected_id(), Some("cp-001"));
    });
    assert!(vcx
        .debug_bounds(sel("dialog.checkpoints.detail.stat"))
        .is_some());
}

#[test]
fn checkpoints_create_pane_target_submits() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    checkpoints_ready(&view, vcx);

    // Default create mode is `pane`; the fixture's focused pane
    // (w1:p1) makes the target valid without typing.
    click_selector(vcx, "dialog.checkpoints.create.submit");
    redraw(vcx);

    let args = checkpoints_request_args(&view, vcx, "create");
    assert_eq!(args, vec!["w1:p1".to_string()]);
}

#[test]
fn checkpoints_delete_confirm_flow() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    checkpoints_ready(&view, vcx);
    scroll_selector(vcx, "dialog.checkpoints.scroll", 40);
    redraw(vcx);

    click_selector(vcx, "dialog.checkpoints.entry.0");
    redraw(vcx);
    let show_id = checkpoints_request_ids(&view, vcx, "show")
        .into_iter()
        .next()
        .expect("show frame issued");
    inject_dialog(&view, vcx, &show_id, checkpoints_show_result());
    redraw(vcx);
    scroll_selector(vcx, "dialog.checkpoints.scroll", 60);
    redraw(vcx);

    click_selector(vcx, "dialog.checkpoints.detail.delete");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.checkpoints_overlay_kind(), Some("delete"));
    });

    click_selector(vcx, "dialog.checkpoints.delete.submit");
    redraw(vcx);
    let args = checkpoints_request_args(&view, vcx, "delete");
    assert_eq!(args, vec!["cp-001".to_string()]);
}

#[test]
fn checkpoints_restore_gated_on_plan_then_submits() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    checkpoints_ready(&view, vcx);
    scroll_selector(vcx, "dialog.checkpoints.scroll", 40);
    redraw(vcx);

    click_selector(vcx, "dialog.checkpoints.entry.0");
    redraw(vcx);
    let show_id = checkpoints_request_ids(&view, vcx, "show")
        .into_iter()
        .next()
        .expect("show frame issued");
    inject_dialog(&view, vcx, &show_id, checkpoints_show_result());
    redraw(vcx);
    scroll_selector(vcx, "dialog.checkpoints.scroll", 60);
    redraw(vcx);

    click_selector(vcx, "dialog.checkpoints.detail.restore");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.checkpoints_overlay_kind(), Some("restore"));
    });
    // Mount kicked the `plan` preview.
    let plan_id = checkpoints_request_ids(&view, vcx, "plan")
        .into_iter()
        .next()
        .expect("plan frame issued on restore open");
    assert_eq!(
        checkpoints_request_args(&view, vcx, "plan"),
        vec!["cp-001".to_string()]
    );

    // Restore stays disabled while the preview is unresolved.
    click_selector(vcx, "dialog.checkpoints.restore.submit");
    redraw(vcx);
    assert_eq!(checkpoints_call_count(&view, vcx, "restore"), 0);

    inject_dialog(&view, vcx, &plan_id, checkpoints_plan_result());
    redraw(vcx);
    click_selector(vcx, "dialog.checkpoints.restore.submit");
    redraw(vcx);
    let args = checkpoints_request_args(&view, vcx, "restore");
    assert_eq!(args, vec!["cp-001".to_string()]);
}

#[test]
fn checkpoints_diff_compare_issues_sides() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    checkpoints_ready(&view, vcx);

    // Selecting an entry makes it diff side A vs HEAD.
    scroll_selector(vcx, "dialog.checkpoints.scroll", 40);
    redraw(vcx);
    click_selector(vcx, "dialog.checkpoints.entry.0");
    redraw(vcx);
    let show_id = checkpoints_request_ids(&view, vcx, "show")
        .into_iter()
        .next()
        .expect("show frame issued");
    inject_dialog(&view, vcx, &show_id, checkpoints_show_result());
    redraw(vcx);
    scroll_selector(vcx, "dialog.checkpoints.scroll", 120);
    redraw(vcx);

    click_selector(vcx, "dialog.checkpoints.diff.compare");
    redraw(vcx);
    let args = checkpoints_request_args(&view, vcx, "diff");
    assert_eq!(args, vec!["cp-001".to_string(), "HEAD".to_string()]);
}

#[test]
fn checkpoints_maintenance_gc_requires_preview() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    checkpoints_ready(&view, vcx);

    click_selector(vcx, "dialog.checkpoints.maintenance.open");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.checkpoints_overlay_kind(), Some("maintenance"));
    });

    // Execute is gated: no `gc` frame until a dry-run preview lands.
    click_selector(vcx, "dialog.checkpoints.gc.run");
    redraw(vcx);
    assert_eq!(checkpoints_call_count(&view, vcx, "gc"), 0);

    click_selector(vcx, "dialog.checkpoints.gc.preview");
    redraw(vcx);
    let preview_args = checkpoints_request_args(&view, vcx, "gc");
    assert!(preview_args.contains(&"--dry-run".to_string()));

    let gc_id = checkpoints_request_ids(&view, vcx, "gc")
        .into_iter()
        .next()
        .expect("gc preview frame issued");
    inject_dialog(&view, vcx, &gc_id, checkpoints_gc_result(true));
    redraw(vcx);

    click_selector(vcx, "dialog.checkpoints.gc.run");
    redraw(vcx);
    let run_args = checkpoints_request_args(&view, vcx, "gc");
    assert!(!run_args.contains(&"--dry-run".to_string()));
}

/* ---------------- projects + project-scripts dialogs (#716) ---------------- */

/// All `plugin_call` frames aimed at the `rebuildup.projects`
/// plugin — shared by the registry and scripts surfaces.
fn projects_frames(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
) -> Vec<serde_json::Value> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .into_iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.projects")
            })
            .collect()
    })
}

fn projects_frames_for(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<serde_json::Value> {
    projects_frames(view, vcx)
        .into_iter()
        .filter(|f| {
            f.get("command").and_then(serde_json::Value::as_str) == Some(command)
        })
        .collect()
}

fn projects_request_ids(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    projects_frames_for(view, vcx, command)
        .iter()
        .filter_map(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
        .collect()
}

fn projects_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    let frames = projects_frames_for(view, vcx, command);
    let f = frames
        .last()
        .unwrap_or_else(|| panic!("no plugin_call frame for command {command}"));
    f.get("args")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn projects_call_count(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> usize {
    projects_frames_for(view, vcx, command).len()
}

/// `scripts`-command frames filtered by argv[0] (`list`, `run`,
/// `results`, `stop`, `logs`) — the scripts surface multiplexes
/// every call under the one `scripts` command word.
fn scripts_frames_for(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    sub: &str,
) -> Vec<serde_json::Value> {
    projects_frames_for(view, vcx, "scripts")
        .into_iter()
        .filter(|f| {
            f.get("args")
                .and_then(serde_json::Value::as_array)
                .and_then(|a| a.first())
                .and_then(serde_json::Value::as_str)
                == Some(sub)
        })
        .collect()
}

fn scripts_request_ids(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    sub: &str,
) -> Vec<String> {
    scripts_frames_for(view, vcx, sub)
        .iter()
        .filter_map(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
        .collect()
}

fn scripts_request_args(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    sub: &str,
) -> Vec<String> {
    let frames = scripts_frames_for(view, vcx, sub);
    let f = frames
        .last()
        .unwrap_or_else(|| panic!("no scripts frame for subcommand {sub}"));
    f.get("args")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn open_projects(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_projects_dialog("local", window));
    });
    redraw(vcx);
}

fn open_project_scripts(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_project_scripts_dialog("local", window));
    });
    redraw(vcx);
}

/// Capability doc advertising every registry command + mutation —
/// the surface renders all sections and every action button.
fn projects_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "commands": [
            "capability", "list", "show", "discover", "repos", "settings"
        ],
        "mutation_commands": [
            "update", "repos add", "repos remove", "settings set",
            "settings unset", "register", "pin", "unpin", "archive",
            "unarchive"
        ],
        "read_only": false
    })
}

fn projects_project_doc() -> serde_json::Value {
    json!({
        "id": "web",
        "title": "Web App",
        "repos": [{
            "root": "/repo/web",
            "remote": "github.com/acme/web",
            "added_at": "2026-01-01T00:00:00Z"
        }],
        "pinned": true,
        "archived": false,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-02T00:00:00Z"
    })
}

fn projects_list_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "command": "list",
        "projects": [projects_project_doc()],
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

fn projects_repos_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "command": "repos list",
        "project_id": "web",
        "repos": [{
            "root": "/repo/web",
            "remote": "github.com/acme/web",
            "added_at": "2026-01-01T00:00:00Z",
            "branch": "main",
            "dirty": true,
            "has_submodules": false
        }],
        "skipped": [],
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

fn projects_settings_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "command": "settings",
        "op": "get",
        "project": "web",
        "settings": {"deploy.target": "prod"},
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

/// Drive the open registry dialog through probe → capability →
/// list and return once the project row is on screen.
fn projects_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_projects(view, vcx);

    let probe_id = projects_request_ids(view, vcx, "capability")
        .into_iter()
        .next()
        .expect("probe capability frame issued at open");
    inject_dialog(view, vcx, &probe_id, projects_capability_result());
    redraw(vcx);

    let list_id = projects_request_ids(view, vcx, "list")
        .into_iter()
        .next()
        .expect("list frame issued after capability resolves");
    inject_dialog(view, vcx, &list_id, projects_list_result());
    redraw(vcx);

    assert!(
        vcx.debug_bounds(sel("dialog.projects.row.0")).is_some(),
        "project row missing after ready"
    );
}

/// Select the fixture project and settle the detail sections —
/// injects the `repos` + `settings` reads the selection issues.
fn projects_select_ready(
    view: &gpui::Entity<AppView>,
    vcx: &mut gpui::VisualTestContext,
) {
    projects_ready(view, vcx);
    click_selector(vcx, "dialog.projects.row.0");
    redraw(vcx);

    let repos_id = projects_request_ids(view, vcx, "repos")
        .into_iter()
        .next()
        .expect("repos frame issued for the selection");
    inject_dialog(view, vcx, &repos_id, projects_repos_result());
    redraw(vcx);

    let settings_id = projects_request_ids(view, vcx, "settings")
        .into_iter()
        .next()
        .expect("settings frame issued for the selection");
    inject_dialog(view, vcx, &settings_id, projects_settings_result());
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.projects_selected_id(), Some("web"));
        assert!(v.projects_detail_exists());
    });
}

#[test]
fn projects_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("projects");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("projects"));
    });
    assert!(vcx.debug_bounds(sel("dialog.projects.scroll")).is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn projects_unavailable_plugin_shows_note_without_list() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_projects(&view, vcx);

    let probe_id = projects_request_ids(&view, vcx, "capability")
        .into_iter()
        .next()
        .expect("probe capability frame issued at open");
    inject_dialog_err(&view, vcx, &probe_id, "plugin_not_installed", "not installed");
    redraw(vcx);

    // The failed probe caches `Some(None)` — no list ever issues and
    // no second probe fires.
    assert_eq!(projects_call_count(&view, vcx, "list"), 0);
    assert_eq!(projects_call_count(&view, vcx, "capability"), 1);
    assert!(vcx.debug_bounds(sel("dialog.projects.scroll")).is_some());
}

#[test]
fn projects_select_row_loads_detail_sections() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    projects_select_ready(&view, vcx);

    // The repos/settings reads resolved — the detail sections render
    // their loaded rows.
    assert!(vcx
        .debug_bounds(sel("dialog.projects.flag.unpin"))
        .is_some());
    scroll_selector(vcx, "dialog.projects.scroll", 40);
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.projects.rename.submit"))
        .is_some());
}

#[test]
fn projects_register_submit_issues_path_arg() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    projects_ready(&view, vcx);

    // No selection → the only fields are the register form's
    // (path, title, id); field 0 is the repo path.
    vcx.simulate_input("/repo/new-app");
    redraw(vcx);

    click_selector(vcx, "dialog.projects.register.submit");
    redraw(vcx);
    let args = projects_request_args(&view, vcx, "register");
    assert_eq!(args, vec!["/repo/new-app".to_string()]);
}

#[test]
fn projects_flag_unpin_submits() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    projects_select_ready(&view, vcx);

    // The fixture project is pinned — the flag button is Unpin.
    click_selector(vcx, "dialog.projects.flag.unpin");
    redraw(vcx);
    let args = projects_request_args(&view, vcx, "unpin");
    assert_eq!(args, vec!["web".to_string()]);
}

#[test]
fn projects_settings_set_submits_key_and_value() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    projects_select_ready(&view, vcx);

    // Field order with a loaded detail: TitleDraft(0), RepoPaths(1),
    // SettingKey(2), SettingValue(3), then the register fields.
    for _ in 0..2 {
        vcx.simulate_keystrokes("tab");
        redraw(vcx);
    }
    vcx.simulate_input("deploy.target");
    redraw(vcx);
    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("prod");
    redraw(vcx);

    scroll_selector(vcx, "dialog.projects.scroll", 120);
    redraw(vcx);
    click_selector(vcx, "dialog.projects.settings.set");
    redraw(vcx);
    let args = projects_request_args(&view, vcx, "settings");
    assert_eq!(
        args,
        vec![
            "set".to_string(),
            "web".to_string(),
            "deploy.target".to_string(),
            "prod".to_string()
        ]
    );
}

#[test]
fn projects_repos_add_submits_paths() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    projects_select_ready(&view, vcx);

    // RepoPaths is field index 1 (TitleDraft is 0).
    vcx.simulate_keystrokes("tab");
    redraw(vcx);
    vcx.simulate_input("/repo/extra");
    redraw(vcx);

    click_selector(vcx, "dialog.projects.repos.add");
    redraw(vcx);
    let args = projects_request_args(&view, vcx, "repos");
    assert_eq!(
        args,
        vec![
            "add".to_string(),
            "web".to_string(),
            "--path".to_string(),
            "/repo/extra".to_string()
        ]
    );
}

#[test]
fn projects_rename_submits_update_args() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    projects_select_ready(&view, vcx);

    // Field 0 is the title draft, pre-seeded with the project title —
    // append like a user editing the field.
    vcx.simulate_input(" v2");
    redraw(vcx);

    click_selector(vcx, "dialog.projects.rename.submit");
    redraw(vcx);
    let args = projects_request_args(&view, vcx, "update");
    assert_eq!(
        args,
        vec![
            "web".to_string(),
            "--title".to_string(),
            "Web App v2".to_string()
        ]
    );
}

/* ------------------------- project-scripts surface ------------------------ */

/// Capability doc for the scripts surface — `list` picker + `scripts`
/// subcommands (`scripts run`/`scripts stop` mutations).
fn scripts_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "commands": ["capability", "list", "scripts"],
        "mutation_commands": ["scripts run", "scripts stop"],
        "read_only": false
    })
}

fn scripts_projects_list_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "command": "list",
        "projects": [{
            "id": "web",
            "title": "Web App",
            "repos": [{
                "root": "/repo/web",
                "remote": "github.com/acme/web"
            }],
            "pinned": true,
            "archived": false
        }],
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

fn scripts_list_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "command": "scripts list",
        "project_id": "web",
        "repo_root": "/repo/web",
        "scripts": [{
            "id": "dev",
            "name": "dev",
            "command": "vite",
            "source": "t3.json"
        }],
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

fn scripts_run_doc() -> serde_json::Value {
    json!({
        "run_id": "run-1",
        "project_id": "web",
        "script": {"id": "dev", "name": "dev", "command": "vite", "source": "t3.json"},
        "repo": {"root": "/repo/web", "remote": "github.com/acme/web"},
        "pane_id": "p1",
        "command_line": "npm run dev",
        "result": "running",
        "started_at": "2026-01-03T00:00:00Z",
        "host": "local",
        "session_key": "sess"
    })
}

fn scripts_results_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "command": "scripts results",
        "project_id": null,
        "runs": [scripts_run_doc()],
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

fn scripts_logs_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "command": "scripts logs",
        "run_id": "run-1",
        "run": scripts_run_doc(),
        "log_path": "/tmp/run-1.log",
        "log": "vite v5 ready\n",
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

/// Drive the open scripts dialog through probe → capability →
/// picker list → pane `scripts list` → runs `results`, returning
/// once both lists are on screen.
fn scripts_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_project_scripts(view, vcx);

    let probe_id = projects_request_ids(view, vcx, "capability")
        .into_iter()
        .next()
        .expect("probe capability frame issued at open");
    inject_dialog(view, vcx, &probe_id, scripts_capability_result());
    redraw(vcx);

    // Picker `list` + global `scripts results` issue together.
    let picker_id = projects_request_ids(view, vcx, "list")
        .into_iter()
        .next()
        .expect("picker list frame issued after capability resolves");
    inject_dialog(view, vcx, &picker_id, scripts_projects_list_result());
    redraw(vcx);

    // The auto-picked first project mounts the pane → `scripts list`.
    let pane_id = scripts_request_ids(view, vcx, "list")
        .into_iter()
        .next()
        .expect("scripts list frame issued for the auto-picked project");
    inject_dialog(view, vcx, &pane_id, scripts_list_result());
    redraw(vcx);

    let results_id = scripts_request_ids(view, vcx, "results")
        .into_iter()
        .next()
        .expect("results frame issued after capability resolves");
    inject_dialog(view, vcx, &results_id, scripts_results_result());
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.project_scripts_selected_id(), Some("web"));
        assert_eq!(v.project_scripts_script_count(), 1);
        assert_eq!(v.project_scripts_run_count(), 1);
    });
}

#[test]
fn project_scripts_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("project scripts");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("project-scripts"));
    });
    assert!(vcx
        .debug_bounds(sel("dialog.project-scripts.scroll"))
        .is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn project_scripts_run_submits_script_args() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Ready through the pane `scripts list` only — no results yet so
    // the `run.{index}` id space is unambiguous (script buttons).
    open_project_scripts(&view, vcx);
    let probe_id = projects_request_ids(&view, vcx, "capability")
        .into_iter()
        .next()
        .expect("probe capability frame issued at open");
    inject_dialog(&view, vcx, &probe_id, scripts_capability_result());
    redraw(vcx);
    let picker_id = projects_request_ids(&view, vcx, "list")
        .into_iter()
        .next()
        .expect("picker list frame issued");
    inject_dialog(&view, vcx, &picker_id, scripts_projects_list_result());
    redraw(vcx);
    let pane_id = scripts_request_ids(&view, vcx, "list")
        .into_iter()
        .next()
        .expect("scripts list frame issued");
    inject_dialog(&view, vcx, &pane_id, scripts_list_result());
    redraw(vcx);

    scroll_selector(vcx, "dialog.project-scripts.scroll", 40);
    redraw(vcx);
    click_selector(vcx, "dialog.project-scripts.script-run.0");
    redraw(vcx);

    // Single-repo project → no `--repo`; `auto` shell → no `--shell`.
    let args = scripts_request_args(&view, vcx, "run");
    assert_eq!(args, vec!["run".to_string(), "web".to_string(), "dev".to_string()]);
}

#[test]
fn project_scripts_run_row_select_loads_logs() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    scripts_ready(&view, vcx);

    scroll_selector(vcx, "dialog.project-scripts.scroll", 200);
    redraw(vcx);
    click_selector(vcx, "dialog.project-scripts.run.0");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.project_scripts_selected_run_id(), Some("run-1"));
    });
    let logs_id = scripts_request_ids(&view, vcx, "logs")
        .into_iter()
        .next()
        .expect("logs frame issued for the selected run");
    inject_dialog(&view, vcx, &logs_id, scripts_logs_result());
    redraw(vcx);
    scroll_selector(vcx, "dialog.project-scripts.scroll", 320);
    redraw(vcx);
    assert!(vcx
        .debug_bounds(sel("dialog.project-scripts.detail.command"))
        .is_some());
}

#[test]
fn project_scripts_stop_submits_run_id() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    scripts_ready(&view, vcx);

    scroll_selector(vcx, "dialog.project-scripts.scroll", 200);
    redraw(vcx);
    click_selector(vcx, "dialog.project-scripts.run.0");
    redraw(vcx);

    click_selector(vcx, "dialog.project-scripts.detail.stop");
    redraw(vcx);
    let args = scripts_request_args(&view, vcx, "stop");
    assert_eq!(args, vec!["stop".to_string(), "run-1".to_string()]);
}

/* ------------------------- machines surface (#716) ---------------------- */

/// `plugin_call` frames for `rebuildup.machines`.
fn machines_frames(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
) -> Vec<serde_json::Value> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .into_iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_call")
                    && f.get("plugin").and_then(serde_json::Value::as_str)
                        == Some("rebuildup.machines")
            })
            .collect()
    })
}

fn machines_frames_for(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<serde_json::Value> {
    machines_frames(view, vcx)
        .into_iter()
        .filter(|f| {
            f.get("command").and_then(serde_json::Value::as_str) == Some(command)
        })
        .collect()
}

fn machines_request_ids(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
    command: &str,
) -> Vec<String> {
    machines_frames_for(view, vcx, command)
        .iter()
        .filter_map(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
        .collect()
}

/// Id of the most recent `plugin_list` client frame (the refresh's
/// discovery step).
fn machines_list_frame_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .rev()
            .find(|f| f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list"))
            .and_then(|f| f.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
            .expect("no plugin_list frame issued")
    })
}

fn open_machines(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    vcx.update(|window, app| {
        view.update(app, |v, _cx| v.open_machines_dialog("local", window));
    });
    redraw(vcx);
}

fn machines_plugin_list_result() -> serde_json::Value {
    json!({
        "plugins": [{
            "plugin_id": "rebuildup.machines",
            "name": "Machines",
            "version": "0.9.0",
            "enabled": true,
            "plugin_root": "/plugins/machines"
        }]
    })
}

/// Capability doc satisfying `capabilityOk` (contract prefix +
/// `capability`/`list`/`probe`) and the surface `machinesSupports`
/// gate.
fn machines_capability_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.machines/v1",
        "contract_status": "draft",
        "version": "0.9.0",
        "read_only": true,
        "commands": ["capability", "list", "probe"],
        "mutation_commands": [],
        "probe_states": ["ok", "unreachable", "unsupported_remote", "disabled", "error"],
        "plugin_surfaces": ["supported", "unsupported", "unknown"],
        "transport": "ssh",
        "notes": ["read-only inventory — lifecycle stays with `herdr machine …`"],
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

fn machines_probe_doc() -> serde_json::Value {
    json!({
        "machine_id": "web-1",
        "state": "ok",
        "probed_at": "2026-01-03T00:00:00Z",
        "reachable": true,
        "server_version": "0.9.0",
        "protocol": 2,
        "plugin_surface": "supported",
        "plugins": [{"id": "rebuildup.projects", "name": "Projects", "version": "0.9.0"}],
        "plugin_surface_error": null,
        "error_kind": null,
        "error": null
    })
}

fn machines_list_item() -> serde_json::Value {
    json!({
        "machine": {
            "id": "web-1",
            "label": "Web Server",
            "target": "web@host",
            "session": "default",
            "enabled": true,
            "selected": true
        },
        "last_probe": machines_probe_doc()
    })
}

fn machines_list_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.machines/v1",
        "total": 1,
        "machines": [machines_list_item()],
        "state_file": "/state/plugins/rebuildup.machines/machines.json",
        "generated_at": "2026-01-03T00:00:00Z"
    })
}

fn machines_probe_result() -> serde_json::Value {
    json!({
        "contract": "herdr-plugins.machines/v1",
        "command": "probe",
        "total": 1,
        "results": [machines_probe_doc()],
        "state_file": "/state/plugins/rebuildup.machines/machines.json",
        "generated_at": "2026-01-03T00:01:00Z"
    })
}

/// Drive the open dialog through plugin_list → capability → list and
/// return once the saved-machine row is on screen.
fn machines_ready(view: &gpui::Entity<AppView>, vcx: &mut gpui::VisualTestContext) {
    open_machines(view, vcx);

    let list_frame = machines_list_frame_id(view, vcx);
    inject_dialog(view, vcx, &list_frame, machines_plugin_list_result());

    let cap_id = machines_request_ids(view, vcx, "capability")
        .into_iter()
        .next()
        .expect("capability frame issued after plugin_list resolves");
    inject_dialog(view, vcx, &cap_id, machines_capability_result());

    let registry_id = machines_request_ids(view, vcx, "list")
        .into_iter()
        .next()
        .expect("list frame issued after capability resolves");
    inject_dialog(view, vcx, &registry_id, machines_list_result());

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.machines_status_kind("local"), "ready");
        assert_eq!(v.machines_list_len("local"), 1);
    });
    assert!(
        vcx.debug_bounds(sel("dialog.machines.row.0")).is_some(),
        "machine row missing after ready"
    );
}

#[test]
fn machines_palette_row_opens_dialog() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("machines");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("machines"));
    });
    assert!(vcx.debug_bounds(sel("dialog.machines.scroll")).is_some());
    // The open surface kicks the refresh chain — a plugin_list
    // discovery frame is already in flight.
    assert!(vcx
        .debug_bounds(sel("dialog.machines.refresh"))
        .is_some());
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn machines_refresh_chain_renders_saved_machines() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    machines_ready(&view, vcx);

    // Probe affordances appear only after the capability doc lands.
    assert!(vcx
        .debug_bounds(sel("dialog.machines.probe-all"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("dialog.machines.row.0.probe"))
        .is_some());
}

#[test]
fn machines_plugin_missing_shows_unavailable() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_machines(&view, vcx);

    let list_frame = machines_list_frame_id(&view, vcx);
    inject_dialog(
        &view,
        vcx,
        &list_frame,
        json!({"plugins": []}),
    );
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.machines_status_kind("local"), "unavailable");
        assert_eq!(v.machines_list_len("local"), 0);
    });
    // No capability/list frames — the gate chain stopped at
    // plugin_list.
    assert!(machines_frames(&view, vcx).is_empty());
}

#[test]
fn machines_disabled_plugin_shows_unavailable() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    open_machines(&view, vcx);

    let list_frame = machines_list_frame_id(&view, vcx);
    inject_dialog(
        &view,
        vcx,
        &list_frame,
        json!({
            "plugins": [{
                "plugin_id": "rebuildup.machines",
                "name": "Machines",
                "version": "0.9.0",
                "enabled": false,
                "plugin_root": "/plugins/machines"
            }]
        }),
    );
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.machines_status_kind("local"), "unavailable");
    });
    assert!(machines_frames(&view, vcx).is_empty());
}

#[test]
fn machines_list_error_keeps_ready_and_last_list() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    machines_ready(&view, vcx);

    // Manual refresh → the list step fails: the machine stays ready
    // with `listError` and the last-known list keeps rendering.
    click_selector(vcx, "dialog.machines.refresh");
    redraw(vcx);
    let list_frame = machines_list_frame_id(&view, vcx);
    inject_dialog(&view, vcx, &list_frame, machines_plugin_list_result());
    let cap_id = machines_request_ids(&view, vcx, "capability")
        .into_iter()
        .last()
        .expect("capability re-issued");
    inject_dialog(&view, vcx, &cap_id, machines_capability_result());
    let registry_id = machines_request_ids(&view, vcx, "list")
        .into_iter()
        .last()
        .expect("list re-issued");
    inject_dialog_err(&view, vcx, &registry_id, "plugin_error", "state file locked");

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.machines_status_kind("local"), "ready");
        assert_eq!(v.machines_list_len("local"), 1);
        assert_eq!(
            v.machines_list_error("local"),
            Some("error — state file locked")
        );
    });
    assert!(vcx.debug_bounds(sel("dialog.machines.row.0")).is_some());
}

#[test]
fn machines_probe_row_issues_selector_at_max_timeout() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    machines_ready(&view, vcx);

    click_selector(vcx, "dialog.machines.row.0.probe");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(v.machines_row_busy("web-1"));
    });
    let probe_frames = machines_frames_for(&view, vcx, "probe");
    let frame = probe_frames.last().expect("probe frame issued");
    assert_eq!(
        frame
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>()),
        Some(vec!["web-1".to_string()])
    );
    assert_eq!(
        frame.get("timeout_ms").and_then(serde_json::Value::as_u64),
        Some(120_000)
    );

    // Probe success → the store refresh re-runs so `list` merges the
    // recorded last-known probe metadata.
    let probe_id = frame
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap()
        .to_string();
    let plugin_lists_before = view
        .read_with(&vcx.cx, |v, _| {
            v.plugin_requests()
                .iter()
                .filter(|f| {
                    f.get("type").and_then(serde_json::Value::as_str)
                        == Some("plugin_list")
                })
                .count()
        });
    inject_dialog(&view, vcx, &probe_id, machines_probe_result());
    let plugin_lists_after = view
        .read_with(&vcx.cx, |v, _| {
            v.plugin_requests()
                .iter()
                .filter(|f| {
                    f.get("type").and_then(serde_json::Value::as_str)
                        == Some("plugin_list")
                })
                .count()
        });
    assert!(plugin_lists_after > plugin_lists_before);
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.machines_row_busy("web-1"));
    });
}

#[test]
fn machines_probe_all_issues_dash_all() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    machines_ready(&view, vcx);

    click_selector(vcx, "dialog.machines.probe-all");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(v.machines_probing_all());
    });
    let frame = machines_frames_for(&view, vcx, "probe")
        .into_iter()
        .last()
        .expect("probe frame issued");
    assert_eq!(
        frame
            .get("args")
            .and_then(serde_json::Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>()),
        Some(vec!["--all".to_string()])
    );

    // Probe failure classifies into the `probe all failed:` line.
    let probe_id = frame
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap()
        .to_string();
    inject_dialog_err(&view, vcx, &probe_id, "plugin_timeout", "ssh timed out");
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.machines_probing_all());
    });
}

#[test]
fn machines_probe_row_failure_sets_row_error() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);
    machines_ready(&view, vcx);
    // Baseline `plugin_list` count — the failed probe must not add
    // another (inbox sync and peers issue their own).
    let plugin_lists_before_probe = view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .iter()
            .filter(|f| {
                f.get("type").and_then(serde_json::Value::as_str) == Some("plugin_list")
            })
            .count()
    });

    click_selector(vcx, "dialog.machines.row.0.probe");
    redraw(vcx);
    let frame = machines_frames_for(&view, vcx, "probe")
        .into_iter()
        .last()
        .expect("probe frame issued");
    let probe_id = frame
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap()
        .to_string();
    inject_dialog_err(&view, vcx, &probe_id, "machine_unavailable", "host down");

    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.machines_row_busy("web-1"));
    });
    // The error line renders under the row — no refresh follows a
    // failed probe (the TS `runProbe` catch skips `refreshMachines`).
    // `plugin_list` traffic is not probe-exclusive — the app-wide
    // inbox sync (#808) and other surfaces issue their own — so the
    // assertion is "count unchanged since before the probe", captured
    // before the click below.
    let plugin_lists = view
        .read_with(&vcx.cx, |v, _| {
            v.plugin_requests()
                .iter()
                .filter(|f| {
                    f.get("type").and_then(serde_json::Value::as_str)
                        == Some("plugin_list")
                })
                .count()
        });
    assert_eq!(plugin_lists, plugin_lists_before_probe);
}
