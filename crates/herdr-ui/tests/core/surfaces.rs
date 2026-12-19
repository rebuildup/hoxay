//! Headless interaction tests for the settings surface + dialogs
//! (issue #657): `TestAppContext` dispatch against `AppView` over
//! fixture data — same pattern as `tests/palette.rs`.
//!
//! Coverage: palette "Open settings" row, section nav, toggle/stepper
//! controls mutating the settings store, confirm-close-workspace and
//! rename dialogs (open → confirm/cancel), and the deferred
//! `refocusPane` arm after palette actions.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use herdr_ui::dialogs::RenameKind;
use herdr_ui::settings::SettingsSection;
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

#[test]
fn palette_settings_row_opens_modal() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.palette_row_ids().contains(&"settings".to_string()));
    });
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(v.settings_open());
        assert!(!v.palette_open());
        assert_eq!(v.settings_section(), SettingsSection::General);
    });
    assert!(vcx.debug_bounds(sel("settings.dialog")).is_some());
    assert!(vcx.debug_bounds(sel("settings.nav")).is_some());
    assert!(vcx.debug_bounds(sel("settings.row.setting-confirm-close")).is_some());
}

#[test]
fn settings_section_nav_and_toggle() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Open via the palette row.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);

    // General → Terminal section nav.
    click_selector(vcx, "settings.nav.terminal");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.settings_section(), SettingsSection::Terminal);
        assert_eq!(v.settings().terminal.font_size, 13.0);
    });
    assert!(vcx.debug_bounds(sel("settings.row.setting-font-size")).is_some());

    // Font-size stepper: + once → 13.5 (0.5 step).
    click_selector(vcx, "settings.font-size.plus");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.settings().terminal.font_size, 13.5);
    });

    // Copy-on-select toggle flips the strict-boolean setting.
    click_selector(vcx, "settings.toggle.settings.copy-on-select");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.settings().terminal.copy_on_select);
    });

    // Escape closes the modal.
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.settings_open()));
}

#[test]
fn confirm_close_workspace_dialog_flow() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // Setting OFF → workspace.close issues directly, no dialog.
    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            v.request_workspace_close(
                "local".into(),
                "w1".into(),
                "ui-a".into(),
                1,
                window,
                cx,
            );
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));

    // Turn the setting on through the real settings UI, then request
    // close again → confirm dialog appears.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);
    click_selector(vcx, "settings.toggle.settings.confirm-close");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.settings().general.confirm_close_workspace);
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);

    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            v.request_workspace_close(
                "local".into(),
                "w1".into(),
                "ui-a".into(),
                2,
                window,
                cx,
            );
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("confirm"));
    });
    assert!(vcx.debug_bounds(sel("dialog.confirm")).is_some());
    assert!(vcx.debug_bounds(sel("dialog.confirm.close")).is_some());

    // Cancel closes without side effects.
    click_selector(vcx, "dialog.confirm.cancel");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));

    // Reopen and confirm via Enter — dialog closes either way (fixture
    // has no bridge, so the rpc is an honest no-op).
    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            v.request_workspace_close(
                "local".into(),
                "w1".into(),
                "ui-a".into(),
                2,
                window,
                cx,
            );
        });
    });
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

/// Issue #753: settings search — `/` (or a click) activates the nav
/// search field, typing filters the section nav and lists
/// `SETTING_SEARCH` row results, a result click jumps to its section,
/// the clear button restores the nav, and Escape clears-then-closes.
#[test]
fn settings_search_filters_and_jumps() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);

    // All seven sections + the search field render before any query.
    for label in [
        "general",
        "appearance",
        "connections",
        "terminal",
        "diagnostics",
        "integrations",
        "about",
    ] {
        assert!(
            vcx.debug_bounds(sel(&format!("settings.nav.{label}")))
                .is_some(),
            "missing settings.nav.{label}"
        );
    }
    assert!(vcx.debug_bounds(sel("settings.search")).is_some());

    // `/` activates the field; typing extends the query.
    vcx.simulate_keystrokes("/");
    redraw(vcx);
    vcx.simulate_input("font");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.settings_query(), "font");
        // "font" matches no section label → the nav sections hide;
        // the SETTING_SEARCH rows for Font/Font size surface instead.
        // (`debug_bounds` accumulates across frames in gpui 0.2.2, so
        // filtered-out rows can't be asserted absent — the view-state
        // accessors carry that half of the contract.)
        assert!(v.settings_nav_sections().is_empty());
        assert_eq!(
            v.settings_search_anchors(),
            vec!["setting-font", "setting-font-size"]
        );
    });
    // First-paint bounds still prove the result rows rendered: these
    // selectors never existed before this query.
    assert!(vcx
        .debug_bounds(sel("settings.search.result.setting-font"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("settings.search.result.setting-font-size"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("settings.search.result.setting-scrollback"))
        .is_none());

    // A result click jumps to its section; the query persists (the
    // TS modal keeps `query` across `navigate`).
    click_selector(vcx, "settings.search.result.setting-font-size");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.settings_section(), SettingsSection::Terminal);
        assert_eq!(v.settings_query(), "font");
    });
    assert!(vcx
        .debug_bounds(sel("settings.row.setting-font-size"))
        .is_some());

    // The clear button empties the query and restores the full nav.
    click_selector(vcx, "settings.search.clear");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.settings_query(), "");
        assert_eq!(v.settings_nav_sections(), SettingsSection::ALL.to_vec());
        assert!(v.settings_search_anchors().is_empty());
    });

    // Escape while the search owns keys clears + releases the field;
    // the next Escape closes the modal.
    vcx.simulate_keystrokes("/");
    vcx.simulate_input("abc");
    redraw(vcx);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.settings_open());
        assert_eq!(v.settings_query(), "");
    });
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert!(!v.settings_open()));
}

#[test]
fn rename_dialog_submit_and_cancel() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            v.open_rename(
                RenameKind::Workspace,
                "w1".into(),
                "ui-a".into(),
                "local".into(),
                window,
                cx,
            );
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.dialog_kind(), Some("rename"));
    });
    assert!(vcx.debug_bounds(sel("dialog.rename.input")).is_some());

    // Type a new name and submit with Enter.
    vcx.simulate_input("renamed");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));

    // Reopen and cancel via Escape.
    vcx.update(|window, app| {
        view.update(app, |v, cx| {
            v.open_rename(
                RenameKind::Tab,
                "w1:t1".into(),
                "Tab 1".into(),
                "local".into(),
                window,
                cx,
            );
        });
    });
    redraw(vcx);
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| assert_eq!(v.dialog_kind(), None));
}

#[test]
fn palette_refocus_pane_rows_arm_deferred_focus() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // "toggle-zoom" is a refocusPane row — running it arms the
    // deferred focus; the render pass then focuses the mounted
    // terminal of the focused pane and clears the flag.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("zoom");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.palette_open());
        // Either already resolved (terminal mounted) or still armed —
        // both are honest; assert it does not stay armed forever once
        // the focused pane's terminal exists.
        let _ = v.pending_refocus();
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.pending_refocus(), "deferred refocus should resolve");
    });
}

/// Issue #741: `sync_terminal_settings` compares resolved inputs
/// field-wise per surface — renders with unchanged settings must not
/// re-push `set_font`/`set_scrollback` to the engine; a real settings
/// change re-applies exactly once per mounted terminal.
#[test]
fn terminal_settings_sync_skips_unchanged_renders() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    let terms = view.read_with(&vcx.cx, |v, _| v.terminal_count());
    assert!(terms >= 1, "fixture mounts at least one terminal");
    let pushes = |vcx: &mut gpui::VisualTestContext| {
        view.read_with(&vcx.cx, |v, _| v.terminal_settings_pushes())
    };
    let mounted = pushes(vcx);
    assert!(
        mounted >= terms as u64,
        "mount applies settings once per terminal"
    );

    // Steady-state renders: zero engine pushes.
    for _ in 0..3 {
        view.update(&mut vcx.cx, |_, cx| cx.notify());
        redraw(vcx);
    }
    assert_eq!(
        pushes(vcx),
        mounted,
        "unchanged settings must not re-push to surfaces"
    );

    // A real settings change re-applies once per mounted terminal.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);
    click_selector(vcx, "settings.nav.terminal");
    redraw(vcx);
    click_selector(vcx, "settings.font-size.plus");
    redraw(vcx);

    let after = pushes(vcx);
    assert_eq!(
        after - mounted,
        terms as u64,
        "one settings change pushes once per mounted terminal"
    );
}

/// Issue #1284: the Integrations settings section issues
/// `integration.list` on entry, renders per-target state rows, and a
/// row install sends `integration.install` whose `details.messages`
/// land in the Results group (newest-first, cap 6).
#[test]
fn settings_integrations_section_lists_and_mutates() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);
    click_selector(vcx, "settings.nav.integrations");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.settings_section(), SettingsSection::Integrations);
    });

    // Section entry fetched `integration.list` on the local machine.
    let list_id = view.read_with(&vcx.cx, |v, _| {
        v.rpc_requests()
            .iter()
            .find(|r| r["method"] == "integration.list")
            .and_then(|r| r["id"].as_str().map(str::to_string))
            .expect("integration.list request")
    });
    view.read_with(&vcx.cx, |v, _| {
        let req = v
            .rpc_requests()
            .into_iter()
            .find(|r| r["method"] == "integration.list")
            .unwrap();
        assert_eq!(req["machine"], "local");
        assert_eq!(req["type"], "rpc");
    });

    // One installed, one installable, one unavailable target.
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_integration_result(
            &list_id,
            true,
            Some(json!({
                "integrations": [
                    {"target": "claude", "label": "Claude Code", "command": "claude",
                     "available": true, "state": "current"},
                    {"target": "pi", "label": "Pi", "command": "pi",
                     "available": true, "state": "not_installed"},
                    {"target": "grok", "label": "Grok", "command": "grok",
                     "available": false, "state": "not_installed"}
                ]
            })),
            None,
            cx,
        );
    });
    redraw(vcx);
    // `current` rows expose Uninstall; installable rows expose Install;
    // unavailable rows expose no action.
    assert!(vcx
        .debug_bounds(sel("settings.integration.claude.uninstall"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("settings.integration.pi.install"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("settings.row.setting-integration-grok"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("settings.integration.grok.install"))
        .is_none());

    // Row install → `integration.install` with the target param; the
    // result's `details.messages` render newest-first in Results.
    click_selector(vcx, "settings.integration.pi.install");
    redraw(vcx);
    let install_id = view.read_with(&vcx.cx, |v, _| {
        let req = v
            .rpc_requests()
            .into_iter()
            .rfind(|r| r["method"] == "integration.install")
            .expect("integration.install request");
        assert_eq!(req["params"]["target"], "pi");
        req["id"].as_str().unwrap().to_string()
    });
    view.update(&mut vcx.cx, |v, cx| {
        v.inject_integration_result(
            &install_id,
            true,
            Some(json!({
                "target": "pi",
                "details": {"messages": ["installed pi integration"]}
            })),
            None,
            cx,
        );
    });
    redraw(vcx);
    // Success refetches the list.
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.rpc_requests()
                .iter()
                .filter(|r| r["method"] == "integration.list")
                .count(),
            2
        );
    });
}

/// Issue #1281: Diagnostics ▸ "Reload herdr config" fires
/// `server.reload_config` through the `cfg-N` correlation and renders
/// the `ConfigReload` report (status + diagnostics) under the row.
#[test]
fn settings_diagnostics_config_reload() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.settings");
    redraw(vcx);
    click_selector(vcx, "settings.nav.diagnostics");
    redraw(vcx);

    assert!(vcx
        .debug_bounds(sel("settings.row.setting-config-reload"))
        .is_some());
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.config_reload_state(), (false, None, vec![], None));
    });

    // Click Reload — fixture mounts have no bridge, so the frame is a
    // no-op but the pending correlation + loading state still arm.
    click_selector(vcx, "settings.config-reload.button");
    redraw(vcx);
    let pending = view.read_with(&vcx.cx, |v, _| {
        assert!(v.config_reload_state().0, "reload must be in-flight");
        v.config_reload_pending_id().expect("cfg- id armed")
    });
    assert!(pending.starts_with("cfg-"));

    // Inject the herdr `ResponseResult::ConfigReload` payload.
    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.inject_config_reload_result(
                &pending,
                true,
                Some(json!({
                    "type": "config_reload",
                    "status": "partial",
                    "diagnostics": ["sound: unknown key ignored", "theme: applied"],
                })),
                None,
                cx,
            );
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        let (loading, status, diagnostics, error) = v.config_reload_state();
        assert!(!loading);
        assert_eq!(status.as_deref(), Some("partial"));
        assert_eq!(
            diagnostics,
            vec![
                "sound: unknown key ignored".to_string(),
                "theme: applied".to_string()
            ]
        );
        assert_eq!(error, None);
    });
    assert!(vcx
        .debug_bounds(sel("settings.config-reload.diagnostics"))
        .is_some());

    // A transport-level failure surfaces as the error line, not a
    // status badge.
    click_selector(vcx, "settings.config-reload.button");
    redraw(vcx);
    let pending2 = view.read_with(&vcx.cx, |v, _| {
        v.config_reload_pending_id().expect("cfg- id re-armed")
    });
    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.inject_config_reload_result(
                &pending2,
                false,
                None,
                Some(json!({"code": "rpc_error", "message": "server unreachable"})),
                cx,
            );
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        let (loading, status, _, error) = v.config_reload_state();
        assert!(!loading);
        assert_eq!(status, None);
        assert_eq!(error.as_deref(), Some("server unreachable"));
    });
}