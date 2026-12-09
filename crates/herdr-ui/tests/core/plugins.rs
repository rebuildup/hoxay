//! Headless interaction tests for the plugin right-panel surface
//! (issue #668): `TestAppContext` dispatch against `AppView` over
//! fixture data — same pattern as `tests/surfaces.rs`.
//!
//! Coverage: the palette `panel-plugins` row opens the docked panel
//! and issues a `plugin_list` probe; `rpc_result` frames feed probe /
//! capability / call state through `inject_plugin_result`; verdicts
//! (disabled, platform, herdr-version skew) stay honest; failed
//! probes surface the bridge error verbatim with retry; command
//! invocation issues `plugin_call` frames and renders results.

use std::collections::HashMap;

use gpui::{Modifiers, Point, TestAppContext};
use herdr_ui::app_view::{AppView, FixtureData};
use herdr_ui::plugins::PluginVerdict;
use protocol_codec::parse_session_snapshot;
use serde_json::{json, Value};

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

/// T3 `rightPanel.toggle` default (`mod+alt+b`): `cmd` is the macOS
/// platform modifier, `ctrl` the `mod` elsewhere.
fn right_panel_chord() -> &'static str {
    if cfg!(target_os = "macos") {
        "alt-cmd-b"
    } else {
        "alt-ctrl-b"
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
    let machines = vec![serde_json::from_value(json!({
        "id": "local", "label": "Local", "kind": "local",
        "enabled": true, "status": "online", "version": "0.9.0"
    }))
    .unwrap()];
    let mut caps = HashMap::new();
    caps.insert("local".to_string(), Vec::<String>::new());
    FixtureData {
        machines,
        snapshots,
        capabilities: caps,
        machine_errors: HashMap::new(),
        closed_panes: HashMap::new(),
        plugin_requests: Vec::new(),
        rpc_requests: Vec::new(),
        client_frames: Vec::new(),
        persist_dir: None,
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

/// Panel-scoped probe frames — `plugin_requests` records every
/// plugin-bound frame, including the app-wide inbox/dialog `dlg-`
/// traffic (#808); the plugins panel's own requests carry `plg-` ids.
fn panel_requests(
    view: &gpui::Entity<AppView>,
    vcx: &gpui::VisualTestContext,
) -> Vec<serde_json::Value> {
    view.read_with(&vcx.cx, |v, _| {
        v.plugin_requests()
            .into_iter()
            .filter(|f| {
                f.get("id")
                    .and_then(Value::as_str)
                    .map(|s| s.starts_with("plg-"))
                    .unwrap_or(false)
            })
            .collect()
    })
}

/// Id of the most recently issued *panel* request frame.
fn last_request_id(view: &gpui::Entity<AppView>, vcx: &gpui::VisualTestContext) -> String {
    panel_requests(view, vcx)
        .last()
        .and_then(|f| f.get("id").and_then(Value::as_str).map(str::to_string))
        .expect("expected a plugin request frame")
}

fn plugin_list_result() -> Value {
    json!({
        "plugins": [
            {"plugin_id": "rebuildup.git", "name": "Git", "version": "0.2.0",
             "enabled": true, "plugin_root": "/plugins/git",
             "description": "git status + diffs",
             "platforms": ["macos", "linux", "windows"]},
            {"plugin_id": "rebuildup.old", "name": "Old", "version": "0.1.0",
             "enabled": true, "plugin_root": "/plugins/old",
             "min_herdr_version": "0.10.0"},
            {"plugin_id": "rebuildup.off", "name": "Off", "version": "1.0.0",
             "enabled": false, "plugin_root": "/plugins/off"}
        ]
    })
}

#[test]
fn palette_plugins_row_opens_panel_and_probes() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.palette_row_ids().contains(&"panel-plugins".to_string()));
    });
    click_selector(vcx, "palette.action.panel-plugins");
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(v.plugin_panel_open());
        assert!(!v.palette_open());
        assert_eq!(v.plugin_probe_kind("local"), "loading");
        let requests = panel_requests(&view, vcx);
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].get("type").and_then(Value::as_str),
            Some("plugin_list")
        );
        assert_eq!(
            requests[0].get("machine").and_then(Value::as_str),
            Some("local")
        );
        assert!(requests[0]
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .starts_with("plg-"));
    });
    assert!(vcx.debug_bounds(sel("plugins.panel")).is_some());
    assert!(vcx.debug_bounds(sel("plugins.body")).is_some());
}

#[test]
fn plugin_list_result_renders_entries_and_verdicts() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.open_plugins(cx));
    });
    redraw(vcx);
    let id = last_request_id(&view, vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(&id, true, Some(plugin_list_result()), None);
        });
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.plugin_probe_kind("local"), "ready");
        let entries = v.plugin_entries("local");
        assert_eq!(entries.len(), 3);
        // Enabled + no skew + host platform declared → usable.
        assert_eq!(
            v.plugin_verdict("local", "rebuildup.git"),
            Some(PluginVerdict::Usable)
        );
        // min_herdr_version 0.10.0 > host 0.9.0 → definitive skew.
        match v.plugin_verdict("local", "rebuildup.old") {
            Some(PluginVerdict::Incompatible { detail }) => {
                assert!(detail.contains("0.10.0"), "skew detail: {detail}");
            }
            other => panic!("expected Incompatible, got {other:?}"),
        }
        // enabled:false → disabled regardless of anything else.
        assert_eq!(
            v.plugin_verdict("local", "rebuildup.off"),
            Some(PluginVerdict::Disabled)
        );
    });

    // The rendered cards carry the honest badges/details.
    assert!(vcx
        .debug_bounds(sel("plugins.plugin.rebuildup.git"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("plugins.plugin.rebuildup.old"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("plugins.badge.rebuildup.old.skew"))
        .is_some());
    assert!(vcx
        .debug_bounds(sel("plugins.badge.rebuildup.off.disabled"))
        .is_some());
}

#[test]
fn expand_issues_capability_and_run_issues_call() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.open_plugins(cx));
    });
    redraw(vcx);
    let list_id = last_request_id(&view, vcx);
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(&list_id, true, Some(plugin_list_result()), None);
        });
    });
    redraw(vcx);

    // Expand the usable plugin → capability meta-command fetch.
    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.toggle_plugin_expand("rebuildup.git".to_string(), cx);
        });
    });
    redraw(vcx);
    let cap_id = last_request_id(&view, vcx);
    view.read_with(&vcx.cx, |v, _| {
        let requests = v.plugin_requests();
        let frame = requests.last().unwrap();
        assert_eq!(
            frame.get("type").and_then(Value::as_str),
            Some("plugin_call")
        );
        assert_eq!(
            frame.get("plugin").and_then(Value::as_str),
            Some("rebuildup.git")
        );
        assert_eq!(
            frame.get("command").and_then(Value::as_str),
            Some("capability")
        );
        assert_eq!(
            v.plugin_capability_kind("local", "rebuildup.git"),
            "loading"
        );
    });

    // Capability document → commands render; Run issues plugin_call.
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(
                &cap_id,
                true,
                Some(json!({
                    "contract": "git-status-v1",
                    "commands": ["status", "diff"]
                })),
                None,
            );
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.plugin_capability_kind("local", "rebuildup.git"), "ready");
        assert_eq!(
            v.plugin_commands("local", "rebuildup.git"),
            vec!["status".to_string(), "diff".to_string()]
        );
    });

    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.run_plugin_command(
                "rebuildup.git".to_string(),
                "status".to_string(),
                Vec::new(),
                cx,
            );
        });
    });
    redraw(vcx);
    let call_id = last_request_id(&view, vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.plugin_call_kind("local", "rebuildup.git", "status"),
            "running"
        );
        let frame = v.plugin_requests().last().unwrap().clone();
        assert_eq!(frame.get("command").and_then(Value::as_str), Some("status"));
    });

    // Contract ok:false document → rendered as a failure line.
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(
                &call_id,
                true,
                Some(json!({
                    "ok": false,
                    "error": {"kind": "usage", "message": "status needs a path"}
                })),
                None,
            );
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.plugin_call_kind("local", "rebuildup.git", "status"),
            "finished"
        );
        let text = v
            .plugin_call_text("local", "rebuildup.git", "status")
            .unwrap_or_default();
        assert!(text.contains("usage"), "call text: {text}");
        assert!(text.contains("status needs a path"), "call text: {text}");
    });
    assert!(vcx
        .debug_bounds(sel("plugins.result.rebuildup.git.status"))
        .is_some());
}

#[test]
fn args_field_runs_command_with_argv() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.open_plugins(cx));
    });
    redraw(vcx);
    let list_id = last_request_id(&view, vcx);
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(&list_id, true, Some(plugin_list_result()), None);
        });
    });
    redraw(vcx);
    vcx.update(|_window, app| {
        view.update(app, |v, cx| {
            v.toggle_plugin_expand("rebuildup.git".to_string(), cx);
        });
    });
    redraw(vcx);
    let cap_id = last_request_id(&view, vcx);
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(
                &cap_id,
                true,
                Some(json!({
                    "contract": "git-status-v1",
                    "commands": ["status"]
                })),
                None,
            );
        });
    });
    redraw(vcx);

    // Every command row carries an args field (issue #716).
    assert!(vcx
        .debug_bounds(sel("plugins.args.rebuildup.git.status"))
        .is_some());

    // Click the field → it owns keystrokes; typing + Enter issues a
    // plugin_call whose `args` array carries the parsed argv.
    click_selector(vcx, "plugins.args.rebuildup.git.status");
    redraw(vcx);
    vcx.simulate_input("src/main.rs");
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);

    let call_id = last_request_id(&view, vcx);
    view.read_with(&vcx.cx, |v, _| {
        let frame = v.plugin_requests().last().unwrap().clone();
        assert_eq!(
            frame.get("type").and_then(Value::as_str),
            Some("plugin_call")
        );
        assert_eq!(
            frame.get("command").and_then(Value::as_str),
            Some("status")
        );
        assert_eq!(
            frame.get("args").and_then(Value::as_array).map(Vec::len),
            Some(1),
            "args frame: {frame}"
        );
        assert_eq!(
            frame["args"][0].as_str(),
            Some("src/main.rs")
        );
        assert_eq!(
            v.plugin_call_kind("local", "rebuildup.git", "status"),
            "running"
        );
    });

    // Settle → finished; the draft survives for re-runs.
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(&call_id, true, Some(json!({"ok": true})), None);
        });
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.plugin_call_kind("local", "rebuildup.git", "status"),
            "finished"
        );
    });
}

#[test]
fn plugin_probe_failure_surfaces_error_and_retry() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.open_plugins(cx));
    });
    redraw(vcx);
    let id = last_request_id(&view, vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(
                &id,
                false,
                None,
                Some(
                    json!({"code": "plugin_exec_failed", "message": "herdr plugin list exited 1"}),
                ),
            );
        });
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.plugin_probe_kind("local"), "failed");
        assert_eq!(v.plugin_entries("local").len(), 0);
        // No auto-retry: still exactly one *panel* request after the
        // failure (inbox/dialog `dlg-` frames are not panel probes).
        assert_eq!(panel_requests(&view, vcx).len(), 1);
    });
    assert!(vcx.debug_bounds(sel("plugins.probe-error")).is_some());

    // Refresh re-issues the probe.
    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.refresh_plugins(cx));
    });
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(panel_requests(&view, vcx).len(), 2);
        assert_eq!(v.plugin_probe_kind("local"), "loading");
    });
}

#[test]
fn panel_close_and_reopen_keeps_probe_state() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.open_plugins(cx));
    });
    redraw(vcx);
    let id = last_request_id(&view, vcx);
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(&id, true, Some(plugin_list_result()), None);
        });
    });
    redraw(vcx);

    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.close_plugins(cx));
    });
    redraw(vcx);
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.plugin_panel_open());
        // Probe state is retained — reopening does not re-probe.
        assert_eq!(v.plugin_probe_kind("local"), "ready");
        assert_eq!(v.plugin_entries("local").len(), 3);
        assert_eq!(panel_requests(&view, vcx).len(), 1);
    });
}

/* ------------------- remote platform verdict (issue #687) ------------ */

/// Fixture with two saved SSH machines: `box` reports `os: "linux"`
/// (herdr ssh-metadata), `mystery` reports no os at all.
fn fixture_remote() -> FixtureData {
    let mut data = fixture();
    data.machines.push(
        serde_json::from_value(json!({
            "id": "box", "label": "Box", "kind": "ssh",
            "enabled": true, "status": "online", "version": "0.9.0",
            "os": "linux"
        }))
        .unwrap(),
    );
    data.machines.push(
        serde_json::from_value(json!({
            "id": "mystery", "label": "Mystery", "kind": "ssh",
            "enabled": true, "status": "online", "version": "0.9.0"
        }))
        .unwrap(),
    );
    data
}

fn remote_plugin_list() -> Value {
    json!({
        "plugins": [
            {"plugin_id": "rebuildup.macos-only", "name": "MacOnly",
             "version": "1.0.0", "enabled": true,
             "plugin_root": "/plugins/mac",
             "platforms": ["macos"]},
            {"plugin_id": "rebuildup.universal", "name": "Universal",
             "version": "1.0.0", "enabled": true,
             "plugin_root": "/plugins/all",
             "platforms": ["linux", "macos", "windows"]}
        ]
    })
}

#[test]
fn remote_machine_platform_verdict_uses_reported_os() {
    let mut cx = TestAppContext::single();
    let (view, vcx) =
        cx.add_window_view(|window, cx| AppView::with_model(window, cx, fixture_remote()));
    redraw(vcx);

    // Select the `box` machine through the palette Machine row —
    // `plugin_machine()` then targets `box`. Filter+Enter (the
    // Machines group sits below the fold for clicks).
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("box");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.palette_row_ids().contains(&"mc-box".to_string()));
    });
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        // The machine selection landed (no snapshot → pending machine).
        assert_eq!(v.shell_model().selected_machine, "box");
    });

    vcx.update(|_window, app| {
        view.update(app, |v, cx| v.open_plugins(cx));
    });
    redraw(vcx);
    let id = last_request_id(&view, vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.plugin_requests().last().unwrap().get("machine").and_then(Value::as_str),
            Some("box")
        );
    });
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(&id, true, Some(remote_plugin_list()), None);
        });
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.plugin_probe_kind("box"), "ready");
        // box reports os=linux: a macos-only plugin is honestly
        // unsupported; a universal one stays usable.
        match v.plugin_verdict("box", "rebuildup.macos-only") {
            Some(PluginVerdict::UnsupportedPlatform { detail }) => {
                assert!(detail.contains("linux"), "verdict detail: {detail}");
            }
            other => panic!("expected UnsupportedPlatform, got {other:?}"),
        }
        assert_eq!(
            v.plugin_verdict("box", "rebuildup.universal"),
            Some(PluginVerdict::Usable)
        );
    });

    // `mystery` reports no os → the platform verdict stays undecided
    // even though the plugin declares platforms. The panel re-probes
    // the newly shown machine on the next render (`sync_plugins`).
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input("mystery");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.palette_row_ids().contains(&"mc-mystery".to_string()));
    });
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    redraw(vcx);
    let id = last_request_id(&view, vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(
            v.plugin_requests().last().unwrap().get("machine").and_then(Value::as_str),
            Some("mystery")
        );
    });
    vcx.update(|_window, app| {
        view.update(app, |v, _cx| {
            v.inject_plugin_result(&id, true, Some(remote_plugin_list()), None);
        });
    });
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert_eq!(v.plugin_probe_kind("mystery"), "ready");
        assert_eq!(
            v.plugin_verdict("mystery", "rebuildup.macos-only"),
            Some(PluginVerdict::Usable),
            "unknown remote os must not fabricate an unsupported verdict"
        );
    });
}

/* ---------------- issue #636: rightPanel.toggle ---------------------- */

#[test]
fn right_panel_chord_toggles_plugins_panel() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.plugin_panel_open());
    });
    assert!(vcx.debug_bounds(sel("plugins.panel")).is_none());

    // mod+alt+b opens the docked panel and probes like the topbar
    // toggle / `panel-plugins` palette row do.
    vcx.simulate_keystrokes(right_panel_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.plugin_panel_open());
        assert_eq!(v.plugin_probe_kind("local"), "loading");
    });
    assert!(vcx.debug_bounds(sel("plugins.panel")).is_some());

    // Same chord hides it again — T3's `isOpen` flip, state kept.
    // (`debug_bounds` accumulates across frames, so absence is only
    // asserted through `plugin_panel_open()` here.)
    vcx.simulate_keystrokes(right_panel_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.plugin_panel_open());
    });
}

#[test]
fn bare_mod_b_does_not_toggle_plugins_panel() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    // ⌘B is the sidebar chord; on macOS it must not also flip the
    // right panel (the specs pin alt/shift so the chords are
    // mutually exclusive).
    let sidebar_chord = if cfg!(target_os = "macos") {
        "cmd-b"
    } else {
        "ctrl-b"
    };
    vcx.simulate_keystrokes(sidebar_chord);
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.plugin_panel_open());
    });
}

#[test]
fn palette_toggle_plugins_panel_row_flips_visibility() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = mount(&mut cx);
    redraw(vcx);

    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v
            .palette_row_ids()
            .contains(&"toggle-plugins-panel".to_string()));
    });
    click_selector(vcx, "palette.action.toggle-plugins-panel");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(v.plugin_panel_open());
        assert!(!v.palette_open());
    });

    // Running the row again hides the panel — toggle, not open-only.
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    click_selector(vcx, "palette.action.toggle-plugins-panel");
    redraw(vcx);
    view.read_with(&vcx.cx, |v, _| {
        assert!(!v.plugin_panel_open());
    });
}
