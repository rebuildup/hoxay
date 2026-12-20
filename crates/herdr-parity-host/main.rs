//! herdr-parity-host — JSON-lines observation/act surface over the REAL
//! product view (issue #705).
//!
//! This is NOT the conformance mock (`ui-test-host` renders its own
//! fixture view) and NOT a second protocol: it mounts
//! [`herdr_ui::app_view::AppView::live`] — the same `BridgeHost` →
//! `SessionHub` → `AttachManager` → `TerminalView` path the shipping
//! binary uses — inside a `TestAppContext`, then answers the
//! tui-parity corpus' client-agnostic verbs on stdin/stdout:
//!
//!   {"id":N,"cmd":"enumerate","kind":"workspace"|"pane"|"agent"}
//!   {"id":N,"cmd":"act","action":"select","target":"workspace.item","params":{"id":"…","machine":"…"}}
//!   {"id":N,"cmd":"act","action":"select","target":"terminal.pane","params":{"id":"…"}}
//!   {"id":N,"cmd":"act","action":"input.text","target":"terminal.pane","params":{"text":"…"}}
//!   {"id":N,"cmd":"act","action":"input.ime","target":"terminal.pane","params":{"text":"…"}}
//!   {"id":N,"cmd":"act","action":"input.key","target":"terminal.pane","params":{"key":"Enter"}}
//!   {"id":N,"cmd":"act","action":"scroll","target":"terminal.pane","params":{"id":"…","rows":10}}
//!   {"id":N,"cmd":"observe","assert":"state.workspaces"|"state.visible_text"|"state.agents"}
//!   {"id":N,"cmd":"observe","assert":"terminal.text","params":{"id":"…"}}
//!   {"id":N,"cmd":"setup","fixture":"live-herdr"}   (no-op: always live)
//!   {"id":N,"cmd":"shutdown"}
//!
//! Reply framing matches `quality/terminal-parity/lib/drivers/native.ts` and
//! `harness/ui/adapters/gpui.ts`:
//!   {"id":N,"ok":true,"value":…} | {"id":N,"ok":false,"error":"…"}
//!
//! A verb the product has no affordance for answers `ok:false` — the
//! corpus treats that as "this client cannot do it" and degrades the
//! check instead of failing the run (docs/design/parity/native-plan.md).
//!
//! Isolation is the caller's job (same contract as the other legs):
//! `HERDR_SOCKET`, `XDG_STATE_HOME`, `HERDR_T3_CONFIG_DIR` and
//! `HERDR_T3_PROFILE` must point at the isolated session before spawn.

use gpui::{
    Modifiers, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase,
    VisualTestContext, Window,
};
use herdr_ui::app_view::AppView;
use serde_json::{json, Map, Value};
use std::io::{self, BufRead, Write};

/* ------------------------------ protocol ------------------------------ */

fn reply(id: u64, ok: bool, value: Value, error: Option<String>) -> String {
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("ok".into(), json!(ok));
    if ok {
        m.insert("value".into(), value);
    } else {
        m.insert(
            "error".into(),
            json!(error.unwrap_or_else(|| "error".into())),
        );
    }
    Value::Object(m).to_string()
}

/// One bridge poll + repaint — the parity host has no window paint
/// cadence of its own, so every command first lets the product drain
/// its bridge exactly like `spawn_poll` would, then runs a frame so
/// `sync_terminals` mounts/detaches surfaces before observation.
fn pump(vcx: &mut VisualTestContext, view: &gpui::Entity<AppView>) {
    vcx.cx.update(|app| {
        view.update(app, |v, cx| v.poll_once(cx));
    });
    let _ = vcx.cx.refresh();
    vcx.run_until_parked();
}

fn sel(name: &str) -> &'static str {
    // debug_bounds keys are 'static; the selector set is small and
    // pane-id bounded, so leaking is acceptable (same posture as
    // ui-test-host).
    Box::leak(name.to_string().into_boxed_str())
}

/* --------------------------------- keys -------------------------------- */

/// Corpus key names → gpui keystroke names. Anything else that is a
/// single character goes through as typed text (`simulate_keystrokes`
/// handles both).
fn keystroke_for(key: &str) -> String {
    match key {
        "Enter" | "enter" | "Return" | "return" => "enter".to_string(),
        "Escape" | "escape" | "Esc" | "esc" => "escape".to_string(),
        "Tab" | "tab" => "tab".to_string(),
        "Backspace" | "backspace" => "backspace".to_string(),
        "Delete" | "delete" => "delete".to_string(),
        "ArrowUp" | "Up" | "up" => "up".to_string(),
        "ArrowDown" | "Down" | "down" => "down".to_string(),
        "ArrowLeft" | "Left" | "left" => "left".to_string(),
        "ArrowRight" | "Right" | "right" => "right".to_string(),
        "Home" | "home" => "home".to_string(),
        "End" | "end" => "end".to_string(),
        "PageUp" | "pageup" => "pageup".to_string(),
        "PageDown" | "pagedown" => "pagedown".to_string(),
        "Space" | "space" => "space".to_string(),
        other => other.to_string(),
    }
}

/* --------------------------------- act --------------------------------- */

fn act(
    vcx: &mut VisualTestContext,
    view: &gpui::Entity<AppView>,
    action: &str,
    target: Option<&str>,
    params: &Value,
) -> Result<(), String> {
    pump(vcx, view);
    match (action, target) {
        ("select", Some("workspace.item")) => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or("");
            if id.is_empty() {
                // The TUI-shaped call passes a label; the product keys
                // rows by id, so a label-only select has no affordance.
                return Err("workspace.item select needs params.id".into());
            }
            let machine = params
                .get("machine")
                .and_then(Value::as_str)
                .map(str::to_string);
            vcx.cx.update(|app| {
                view.update(app, |v, cx| {
                    v.parity_select_workspace(machine, id, cx);
                });
            });
            pump(vcx, view);
            Ok(())
        }
        ("select", Some("terminal.pane")) => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or("");
            if id.is_empty() {
                return Err("terminal.pane select needs params.id".into());
            }
            let focused = vcx.update(|window: &mut Window, app| {
                view.update(app, |v, cx| v.parity_focus_pane(id, window, cx))
            });
            if !focused {
                return Err(format!("no mounted terminal for pane {id}"));
            }
            pump(vcx, view);
            Ok(())
        }
        ("input.text", Some("terminal.pane")) => {
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                return Ok(());
            }
            // Optional pane pin — the corpus knows which pane it
            // focused; without it delivery targets the focused surface.
            let pane_id = params.get("id").and_then(Value::as_str);
            pump(vcx, view);
            // Real insertText path first — one call delivers the whole
            // string (newline-bearing text takes the mode-aware paste
            // channel, issue #434). `simulate_input` would dispatch one
            // keystroke per char and never finish an large paste inside
            // the watchdog budget.
            let delivered = vcx.update(|window: &mut Window, app| {
                view.update(app, |v, cx| {
                    v.parity_insert_text(pane_id, text, window, cx)
                })
            });
            if !delivered {
                if let Some(id) = pane_id {
                    return Err(format!("no mounted terminal surface for pane {id}"));
                }
                // No terminal surface has keyboard focus — the text may
                // target a picker/settings input, so keep the generic
                // keystroke simulation for that case.
                vcx.simulate_input(text);
            }
            pump(vcx, view);
            Ok(())
        }
        ("input.ime", Some("terminal.pane")) => {
            let text = params.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                return Ok(());
            }
            pump(vcx, view);
            // IME composition commit — the only path CJK text takes in
            // the real product (bare insertText of CJK is held for
            // composition and dropped).
            let pane_id = params.get("id").and_then(Value::as_str);
            let delivered = vcx.update(|window: &mut Window, app| {
                view.update(app, |v, cx| v.parity_ime_text(pane_id, text, window, cx))
            });
            if !delivered {
                return Err(match pane_id {
                    Some(id) => format!("no mounted terminal surface for pane {id}"),
                    None => "no mounted terminal surface has keyboard focus".into(),
                });
            }
            pump(vcx, view);
            Ok(())
        }
        ("input.key", Some("terminal.pane")) => {
            let key = params.get("key").and_then(Value::as_str).unwrap_or("");
            if key.is_empty() {
                return Err("input.key needs params.key".into());
            }
            pump(vcx, view);
            vcx.simulate_keystrokes(&keystroke_for(key));
            pump(vcx, view);
            Ok(())
        }
        ("scroll", Some("terminal.pane")) => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or("");
            let rows = params.get("rows").and_then(Value::as_i64).unwrap_or(0);
            if id.is_empty() || rows == 0 {
                return Err("scroll needs params.id and params.rows".into());
            }
            // rows > 0 scrolls up into history (wheel-up), rows < 0
            // scrolls down — the same sign convention the corpus'
            // `wheelUp*` helpers use.
            let selector = format!("terminal.surface.{id}");
            pump(vcx, view);
            let bounds = vcx
                .debug_bounds(sel(&selector))
                .ok_or_else(|| format!("no bounds for {selector}"))?;
            let center = bounds.center();
            // Wheel deltas are in *lines* (the view converts to the
            // core's pixel math), and one event can carry many lines —
            // a handful of large flicks beats eighty tiny ones, which
            // also keeps each `pane.scroll_changed` round-trip cheap.
            // Still batched with real-time pauses: each event's scroll
            // target is computed from the last offset the bridge
            // delivered, so back-to-back events would aim at the same
            // stale offset.
            let events = 8usize;
            let total = rows.unsigned_abs() as f32;
            let per_event = (total / events as f32).max(1.0);
            // rows > 0 scrolls up (negative wheel delta), rows < 0 down.
            let dir = if rows < 0 { 1.0 } else { -1.0 };
            for i in 0..events {
                let chunk = dir * per_event.min(total - i as f32 * per_event);
                vcx.simulate_event(ScrollWheelEvent {
                    position: center,
                    delta: ScrollDelta::Lines(Point { x: 0.0, y: chunk }),
                    modifiers: Modifiers::none(),
                    touch_phase: TouchPhase::Moved,
                });
                pump(vcx, view);
                if i + 1 < events {
                    // The `pane.scroll_changed` report must land before
                    // the next event or it recomputes a stale target —
                    // 800 ms covers a loaded host's bridge round-trip.
                    std::thread::sleep(std::time::Duration::from_millis(800));
                }
            }
            pump(vcx, view);
            Ok(())
        }
        ("expand", Some("agent.shelf")) => {
            // The GPUI shell lists agents on always-expanded sidebar
            // shelves (issue #729) — there is no collapse affordance to
            // drive, so every name is already in the visible text.
            // Honest "no such affordance", not a fake success.
            Err("no such affordance: the native agent shelves are not collapsible".into())
        }
        _ => Err(format!("unsupported act {action} {target:?}")),
    }
}

/* -------------------------------- observe ------------------------------- */

fn observe(
    vcx: &mut VisualTestContext,
    view: &gpui::Entity<AppView>,
    assert: &str,
    params: &Value,
) -> Result<Value, String> {
    pump(vcx, view);
    match assert {
        "state.workspaces" => Ok(view.read_with(&vcx.cx, |v, _| v.parity_workspaces())),
        "state.visible_text" => Ok(json!(view.read_with(&vcx.cx, |v, app| {
            v.parity_visible_text(app)
        }))),
        "state.agents" => Ok(view.read_with(&vcx.cx, |v, _| v.parity_agents())),
        "state.debug" => Ok(view.read_with(&vcx.cx, |v, app| v.parity_debug(app))),
        "state.focus" => Ok(vcx.update(|window, app| {
            view.read_with(app, |v, _| v.parity_focus_state(window, app))
        })),
        "terminal.text" => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or("");
            if id.is_empty() {
                return Err("terminal.text needs params.id".into());
            }
            let text = view.read_with(&vcx.cx, |v, app| v.parity_terminal_text(id, app));
            text.map(|t| json!(t))
                .ok_or_else(|| format!("no mounted terminal for pane {id}"))
        }
        "terminal.grid" => {
            let id = params.get("id").and_then(Value::as_str).unwrap_or("");
            if id.is_empty() {
                return Err("terminal.grid needs params.id".into());
            }
            let grid = view.read_with(&vcx.cx, |v, app| v.parity_terminal_grid(id, app));
            grid.ok_or_else(|| format!("no mounted terminal for pane {id}"))
        }
        _ => Err(format!("unknown assert {assert}")),
    }
}

/* --------------------------------- main --------------------------------- */

fn main() {
    let mut cx = TestAppContext::single();
    let (view, vcx) = cx.add_window_view(AppView::live);
    pump(vcx, &view);

    let stdin = io::stdin();
    let mut out = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                writeln!(
                    out,
                    "{}",
                    reply(0, false, Value::Null, Some(format!("bad json: {e}")))
                )
                .ok();
                out.flush().ok();
                continue;
            }
        };
        let id = req.get("id").and_then(Value::as_u64).unwrap_or(0);
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or("");
        let result = match cmd {
            "enumerate" => {
                pump(vcx, &view);
                let kind = req.get("kind").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "workspace" => Ok(json!(view.read_with(&vcx.cx, |v, _| {
                        v.parity_workspaces()
                            .as_array()
                            .map(|rows| {
                                rows.iter()
                                    .filter_map(|r| {
                                        r.get("workspace_id").and_then(Value::as_str).map(str::to_string)
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    }))),
                    "pane" => Ok(json!(view.read_with(&vcx.cx, |v, _| v.parity_pane_ids()))),
                    "agent" => Ok(json!(view.read_with(&vcx.cx, |v, _| {
                        v.parity_agents()
                            .as_array()
                            .map(|rows| {
                                rows.iter()
                                    .filter_map(|r| r.get("id").and_then(Value::as_str).map(str::to_string))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    }))),
                    _ => Err(format!("unknown kind {kind}")),
                }
            }
            "act" => {
                let action = req.get("action").and_then(Value::as_str).unwrap_or("");
                let target = req.get("target").and_then(Value::as_str);
                let params = req.get("params").cloned().unwrap_or(json!({}));
                act(vcx, &view, action, target, &params).map(|_| Value::Null)
            }
            "observe" => {
                let assert = req.get("assert").and_then(Value::as_str).unwrap_or("");
                let params = req.get("params").cloned().unwrap_or(json!({}));
                observe(vcx, &view, assert, &params)
            }
            // The view is always live (`AppView::live`); there is no
            // fixture mode to switch into — acknowledge so callers can
            // share the same setup flow across legs.
            "setup" => Ok(Value::Null),
            "shutdown" => Ok(json!({"bye": true})),
            _ => Err(format!("unknown cmd {cmd}")),
        };
        match result {
            Ok(value) => {
                writeln!(out, "{}", reply(id, true, value, None)).ok();
            }
            Err(e) => {
                writeln!(out, "{}", reply(id, false, Value::Null, Some(e))).ok();
            }
        }
        out.flush().ok();
        if cmd == "shutdown" {
            break;
        }
    }
    // Same quit discipline as ui-test-host: quit through the outer
    // TestAppContext — add_window_view leaks the VisualTestContext and
    // its on_quit frees it, so vcx.cx.quit() would use freed memory.
    cx.quit();
}
