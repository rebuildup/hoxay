//! Live pane-ops leg (issue #684): mounts `AppView::live` — the real
//! product host — against an **isolated** herdr session and drives the
//! canonical `OP_STEPS` sequence from
//! `quality/terminal-parity/lib/drivers/paneops.ts` through the product's real
//! surfaces (palette rows + the shared rename dialog). After every
//! step the server-side postcondition is checked through
//! `herdr api snapshot`, exactly like the corpus leg does — the client
//! is judged by what the server reports, never by its own rendering
//! (AGENTS.md §3).
//!
//! This is the native half of the #684 triage: if the same op sequence
//! moves the server state on the GPUI client, the Electron leg's
//! `focus-left`/`unzoom` failures are a harness-side flake on a client
//! being retired, not a pane-op defect in the product.
//!
//! ## Gating — never touches the maintainer's live session
//!
//! The test only runs when `HERDR_UI_LIVE_SESSION` names an isolated
//! herdr session (the same convention as `tui.sh`/`packaged.sh`).
//! Without it the test returns immediately. The session must already
//! be running (`herdr --session <name> server`); the test creates its
//! own workspace via the herdr CLI *before* the client attaches —
//! the same rule `seedFixture` follows.
//!
//! Suggested driver (from the repo root, with the session already up):
//!
//! ```sh
//! herdr --session ht3ops684 server &
//! HERDR_UI_LIVE_SESSION=ht3ops684 cargo test -p herdr-ui --test pane_ops_live
//! ```

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use gpui::{AppContext, Modifiers, Point, TestAppContext};
use herdr_ui::app_view::AppView;
use serde_json::Value;

/* ------------------------------ env gate ------------------------------ */

struct LiveEnv {
    session: String,
    /// Temp dirs keeping bridge machine registry + UI persistence away
    /// from the developer's real config (endpoints.json probing and
    /// ui-state.json writes must not leak into the live profile).
    _state_home: PathBuf,
    _config_dir: PathBuf,
    _base: PathBuf,
}

impl Drop for LiveEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self._base);
    }
}

fn live_env() -> Option<LiveEnv> {
    // Fail-closed admission (#1194): unset env → NOT_RUN skip; set but
    // refused → panic, never a silent skip.
    let adm = match herdr_bridge::live_guard::admit_live_session("HERDR_UI_LIVE_SESSION") {
        Ok(Some(a)) => a,
        Ok(None) => return None,
        Err(e) => panic!("pane_ops_live: live-session admission refused: {e}"),
    };
    let base = std::env::temp_dir().join(format!("herdr-ui-live-{}", std::process::id()));
    let state_home = base.join("state");
    let config_dir = base.join("config");
    std::fs::create_dir_all(&state_home).ok()?;
    std::fs::create_dir_all(&config_dir).ok()?;
    // SAFETY-FREE in edition 2021; the test binary is single-threaded
    // for our purposes (one #[test] per file) and these vars are read
    // lazily by the bridge/persist paths at mount time.
    adm.pin_env();
    std::env::set_var("XDG_STATE_HOME", &state_home);
    std::env::set_var("HERDR_T3_CONFIG_DIR", &config_dir);
    Some(LiveEnv {
        session: adm.session,
        _state_home: state_home,
        _config_dir: config_dir,
        _base: base,
    })
}

/* --------------------------- herdr CLI -------------------------------- */

fn herdr_json(env: &LiveEnv, args: &[&str]) -> Value {
    let out = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(args)
        .output()
        .expect("herdr CLI spawn failed");
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find('{').expect("herdr: no JSON in output");
    serde_json::from_str(&text[start..]).expect("herdr: JSON parse failed")
}

/// `herdr api snapshot` — the same server-side truth the corpus polls.
fn snapshot(env: &LiveEnv) -> Value {
    herdr_json(env, &["api", "snapshot"])
        .pointer("/result/snapshot")
        .cloned()
        .expect("snapshot missing /result/snapshot")
}

/* ------------------------- snapshot helpers --------------------------- */

fn ws_panes(snap: &Value, ws_id: &str) -> usize {
    snap.pointer("/panes")
        .and_then(Value::as_array)
        .map(|panes| {
            panes
                .iter()
                .filter(|p| p.get("workspace_id").and_then(Value::as_str) == Some(ws_id))
                .count()
        })
        .unwrap_or(0)
}

fn ws_tabs(snap: &Value, ws_id: &str) -> Vec<Value> {
    snap.pointer("/tabs")
        .and_then(Value::as_array)
        .map(|tabs| {
            tabs
                .iter()
                .filter(|t| t.get("workspace_id").and_then(Value::as_str) == Some(ws_id))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// The tab the workspace shows: the focused one, else the first —
/// mirrors `activeLayout` in paneops.ts.
fn active_tab_id(snap: &Value, ws_id: &str) -> Option<String> {
    let tabs = ws_tabs(snap, ws_id);
    tabs.iter()
        .find(|t| t.get("focused").and_then(Value::as_bool) == Some(true))
        .or_else(|| tabs.first())?
        .get("tab_id")?
        .as_str()
        .map(str::to_string)
}

fn active_layout<'a>(snap: &'a Value, ws_id: &str) -> Option<&'a Value> {
    let tab_id = active_tab_id(snap, ws_id)?;
    snap.pointer("/layouts")
        .and_then(Value::as_array)?
        .iter()
        .find(|l| l.get("tab_id").and_then(Value::as_str) == Some(tab_id.as_str()))
}

/// The focused pane of the workspace's active tab, via its layout —
/// mirrors `focusedPaneOf`/`activeLayout` in paneops.ts.
fn focused_pane(snap: &Value, ws_id: &str) -> Option<String> {
    active_layout(snap, ws_id)?
        .get("focused_pane_id")?
        .as_str()
        .map(str::to_string)
}

fn layout_zoomed(snap: &Value, ws_id: &str) -> Option<bool> {
    active_layout(snap, ws_id)?
        .get("zoomed")
        .and_then(Value::as_bool)
}

fn pane_labeled(snap: &Value, label: &str) -> bool {
    snap.pointer("/panes")
        .and_then(Value::as_array)
        .map(|panes| {
            panes.iter().any(|p| p.get("label").and_then(Value::as_str) == Some(label))
        })
        .unwrap_or(false)
}

fn tab_labeled_focused(snap: &Value, ws_id: &str, label: &str) -> bool {
    ws_tabs(snap, ws_id).iter().any(|t| {
        t.get("focused").and_then(Value::as_bool) == Some(true)
            && t.get("label").and_then(Value::as_str) == Some(label)
    })
}

/* --------------------------- test driver ------------------------------ */

/// Advance the (virtual) gpui clock so `AppView`'s 50 ms bridge-poll
/// timer fires, then let real executor work drain. The bridge threads
/// are real OS threads — the channel delivers regardless of the clock.
fn pump(vcx: &mut gpui::VisualTestContext, step_ms: u64) {
    vcx.cx.executor().advance_clock(Duration::from_millis(step_ms));
    vcx.run_until_parked();
    std::thread::sleep(Duration::from_millis(30));
}

fn redraw(vcx: &mut gpui::VisualTestContext) {
    let _ = vcx.cx.refresh();
    vcx.run_until_parked();
}

fn palette_chord() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    }
}

/// Open the palette, type `query`, wait until `row_id` is actually
/// listed (the workspace-scoped rows only exist once the content model
/// has caught up with the snapshot — pressing Enter earlier would
/// silently no-op), then press Enter.
fn run_palette(
    vcx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<AppView>,
    query: &str,
    row_id: &str,
) {
    vcx.simulate_keystrokes(palette_chord());
    redraw(vcx);
    vcx.simulate_input(query);
    redraw(vcx);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        pump(vcx, 100);
        // Enter activates palette_index 0 — the FIRST filtered row —
        // so the target must lead the list, not merely appear in it.
        let listed = view.read_with(&vcx.cx, |v, _| {
            v.palette_row_ids().first().map(String::as_str) == Some(row_id)
        });
        if listed {
            break;
        }
        if Instant::now() >= deadline {
            let (live_query, ids, dialog, shell) = view.read_with(&vcx.cx, |v, _| {
                (
                    v.palette_query().to_string(),
                    v.palette_row_ids(),
                    v.dialog_kind().map(str::to_string),
                    v.shell_model().clone(),
                )
            });
            let content_dbg = shell.content.as_ref().map(|c| {
                format!(
                    "ws={:?} tab={:?} zoomed={} panes={}",
                    c.workspace_id,
                    c.active_tab_id,
                    c.zoomed,
                    c.canvas.len()
                )
            });
            let zoomed = view.read_with(&vcx.cx, |v, _| v.debug_snapshot_zoomed());
            let focus_dbg = vcx
                .cx
                .windows()
                .first()
                .map(|h| {
                    vcx.update_window(*h, |_, window, cx| {
                        view.read_with(cx, |v, _| {
                            let focused = window
                                .focused(cx)
                                .map(|f| format!("{f:?}"))
                                .unwrap_or_else(|| "none".to_string());
                            let terms = v
                                .debug_terminal_focus_handles(cx)
                                .iter()
                                .map(|(k, f)| format!("{k}={f}"))
                                .collect::<Vec<_>>()
                                .join(",");
                            format!(
                                "overlay={} term_focus={} pending_refocus={} focused={focused} terms=[{terms}]",
                                v.focused_overlay(window),
                                v.terminal_focused(window, cx),
                                v.pending_refocus()
                            )
                        })
                    })
                    .unwrap_or_else(|e| format!("err:{e}"))
                })
                .unwrap_or_else(|| "no-window".to_string());
            panic!(
                "palette row {row_id} never appeared for query {query:?} \
                 (live_query={live_query:?} filtered={ids:?} dialog={dialog:?} \
                 content={content_dbg:?} connected={} errors={:?} pending={:?} \
                 snap_zoomed={zoomed:?} palette_open={} focus={focus_dbg})",
                shell.connected,
                shell.errors,
                shell.pending_machines,
                view.read_with(&vcx.cx, |v, _| v.palette_open())
            );
        }
    }
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    pump(vcx, 120);
}

/// The pane the app's canvas marks focused — the value the palette's
/// pane-scoped rows (and the ⌘+Arrow chord) act on. Waits until it
/// agrees with the server's focused pane before a focus-direction op,
/// mirroring the corpus leg's settle check.
fn wait_focus_sync(
    env: &LiveEnv,
    vcx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<AppView>,
    ws_id: &str,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        pump(vcx, 100);
        let server = focused_pane(&snapshot(env), ws_id);
        let app = view.read_with(&vcx.cx, |v, _| {
            v.shell_model()
                .content
                .as_ref()
                .and_then(|c| c.canvas.iter().find(|p| p.focused))
                .map(|p| p.pane_id.clone())
        });
        if app.is_some() && app == server {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "app focused pane never synced with server (app={app:?} server={server:?})"
        );
    }
}

fn click_selector(vcx: &mut gpui::VisualTestContext, selector: &str) {
    let sel: &'static str = Box::leak(selector.to_string().into_boxed_str());
    let bounds = vcx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("missing debug bounds for {selector}"));
    let center = bounds.center();
    vcx.simulate_click(Point { x: center.x, y: center.y }, Modifiers::none());
    vcx.run_until_parked();
}

/// Poll a server-side postcondition, pumping the view between checks —
/// the same "server is the truth" rule as the corpus `expectSnap`.
fn expect(
    env: &LiveEnv,
    vcx: &mut gpui::VisualTestContext,
    what: &str,
    pred: impl Fn(&Value) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        pump(vcx, 100);
        let snap = snapshot(env);
        if pred(&snap) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "postcondition not met within 20s: {what}"
        );
    }
}

/// Rename flow: palette row opens the shared rename dialog; the field
/// is seeded with the current label, so clear it (extra backspaces on
/// an empty field are no-ops) before typing the new one.
fn rename_via_palette(
    vcx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<AppView>,
    query: &str,
    row_id: &str,
    label: &str,
) {
    run_palette(vcx, view, query, row_id);
    // Dialog open?
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        pump(vcx, 100);
        let open = view.read_with(&vcx.cx, |v, _| v.dialog_kind() == Some("rename"));
        if open {
            break;
        }
        assert!(Instant::now() < deadline, "rename dialog never opened for {query}");
    }
    type_rename(vcx, label);
}

/// Tab rename rides the inline tab-strip field (`tab_rename`), not the
/// shared rename dialog — same seed/clear/type contract, different
/// open signal.
fn rename_tab_via_palette(
    vcx: &mut gpui::VisualTestContext,
    view: &gpui::Entity<AppView>,
    query: &str,
    row_id: &str,
    label: &str,
) {
    run_palette(vcx, view, query, row_id);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        pump(vcx, 100);
        let open = view.read_with(&vcx.cx, |v, _| v.tab_rename_draft().is_some());
        if open {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "tab rename field never opened for {query}"
        );
    }
    type_rename(vcx, label);
}

/// Shared editing tail: 64 backspaces cover any realistic seed, then
/// the new label and Enter commit.
fn type_rename(vcx: &mut gpui::VisualTestContext, label: &str) {
    let clears = "backspace ".repeat(64);
    vcx.simulate_keystrokes(clears.trim_end());
    redraw(vcx);
    vcx.simulate_input(label);
    redraw(vcx);
    vcx.simulate_keystrokes("enter");
    redraw(vcx);
    pump(vcx, 120);
}

/* -------------------------------- test --------------------------------- */

#[test]
fn live_pane_ops_reproduce_corpus_sequence() {
    let Some(env) = live_env() else {
        eprintln!("pane_ops_live: HERDR_UI_LIVE_SESSION unset — skipped");
        return;
    };

    // Seed BEFORE the client attaches (corpus rule): one workspace with
    // a single pane. The workspace id comes back from the server, never
    // a guess.
    let created = herdr_json(
        &env,
        &["workspace", "create", "--label", "ops-live", "--no-focus"],
    );
    let ws_id = created
        .pointer("/result/workspace/workspace_id")
        .and_then(Value::as_str)
        .expect("workspace.create returned no workspace_id")
        .to_string();

    let mut cx = TestAppContext::single();
    let (view, vcx) = cx.add_window_view(AppView::live);

    // Wait for the live bridge to deliver the first snapshot: the
    // sidebar row for our workspace must render (selector-addressable,
    // same vocabulary as tests/mount.rs).
    let selector = format!("workspace.item.local:{ws_id}");
    let ready = Instant::now() + Duration::from_secs(30);
    loop {
        pump(vcx, 100);
        if vcx.debug_bounds(Box::leak(selector.clone().into_boxed_str())).is_some() {
            break;
        }
        assert!(
            Instant::now() < ready,
            "live snapshot never rendered workspace {ws_id}"
        );
    }

    // focus-ui-a: select the workspace through its real sidebar row.
    click_selector(vcx, &selector);
    expect(&env, vcx, "focus-ui-a", |s| {
        s.get("focused_workspace_id").and_then(Value::as_str) == Some(ws_id.as_str())
    });

    // split-right → 2 panes, split-down → 3 panes.
    run_palette(vcx, &view, "split pane right", "split-right");
    expect(&env, vcx, "split-right", |s| ws_panes(s, &ws_id) == 2);
    run_palette(vcx, &view, "split pane down", "split-down");
    expect(&env, vcx, "split-down", |s| ws_panes(s, &ws_id) == 3);

    // focus-left: server focused pane must change.
    let before = focused_pane(&snapshot(&env), &ws_id);
    wait_focus_sync(&env, vcx, &view, &ws_id);
    run_palette(vcx, &view, "focus pane left", "pane-focus-left");
    expect(&env, vcx, "focus-left", |s| {
        focused_pane(s, &ws_id).is_some() && focused_pane(s, &ws_id) != before
    });

    // zoom → layout.zoomed, rename-pane → a pane carries the label.
    run_palette(vcx, &view, "zoom pane", "toggle-zoom");
    expect(&env, vcx, "zoom", |s| {
        layout_zoomed(s, &ws_id) == Some(true)
    });
    rename_via_palette(vcx, &view, "rename pane", "rename-pane", "parity-pane");
    expect(&env, vcx, "rename-pane", |s| pane_labeled(s, "parity-pane"));

    // unzoom → zoomed false; focus-right → focused pane changes again.
    run_palette(vcx, &view, "unzoom pane", "toggle-zoom");
    expect(&env, vcx, "unzoom", |s| {
        layout_zoomed(s, &ws_id) == Some(false)
    });
    let before = focused_pane(&snapshot(&env), &ws_id);
    wait_focus_sync(&env, vcx, &view, &ws_id);
    run_palette(vcx, &view, "focus pane right", "pane-focus-right");
    expect(&env, vcx, "focus-right", |s| {
        focused_pane(s, &ws_id).is_some() && focused_pane(s, &ws_id) != before
    });

    // close-pane → back to 2 panes.
    run_palette(vcx, &view, "close pane", "close-pane");
    expect(&env, vcx, "close-pane", |s| ws_panes(s, &ws_id) == 2);

    // new-tab → 2 tabs, rename-tab → focused tab labeled, close-tab → 1.
    run_palette(vcx, &view, "new tab", "new-tab");
    expect(&env, vcx, "new-tab", |s| {
        let tabs = ws_tabs(s, &ws_id);
        tabs.len() == 2 && tabs.iter().any(|t| t.get("focused").and_then(Value::as_bool) == Some(true))
    });
    rename_tab_via_palette(vcx, &view, "rename tab", "rename-tab", "parity-tab");
    expect(&env, vcx, "rename-tab", |s| {
        tab_labeled_focused(s, &ws_id, "parity-tab")
    });
    run_palette(vcx, &view, "close tab", "close-tab");
    expect(&env, vcx, "close-tab", |s| ws_tabs(s, &ws_id).len() == 1);

    // Cleanup: close the workspace we created so re-runs stay clean.
    let _ = Command::new("herdr")
        .arg("--session")
        .arg(&env.session)
        .args(["workspace", "close", &ws_id])
        .output();
}
