//! Env-gated JSON-lines conformance transport for the REAL product
//! window (issue #809 leg of program #801; the product-host half of
//! `docs/design/parity/native-plan.md` §4).
//!
//! `HOXAY_UI_RPC` (any non-empty value) enables a stdin command
//! channel on the live `herdr-ui` window:
//!
//!   request  {"id":N,"cmd":"observe"|"act","assert":…,"action":…,"target":…,"params":{…}}
//!   reply    {"id":N,"ok":true,"value":…} | {"id":N,"ok":false,"error":"…"}
//!
//! — the same contract `harness/ui` adapters and
//! `quality/terminal-parity/lib/drivers/native.ts` already speak, so capture
//! scripts can drive arbitrary states and screencapture each one.
//!
//! GPUI is single-threaded: a std thread drains stdin into an mpsc
//! channel and a foreground task polls it, dispatching every request
//! through `WindowHandle::update` — the verbs run on the UI thread
//! with real `&mut Window`/`Context<AppView>` access, the same code
//! path user input takes. Unset env → no thread, no polling, zero
//! cost.

use std::io::{self, BufRead, Write};
use std::sync::mpsc::{channel, TryRecvError};
use std::time::Duration;

use gpui::WindowHandle;
use serde_json::Value;

use crate::app_view::AppView;

/// Environment variable enabling the transport (`1` in capture runs).
pub const UI_RPC_ENV: &str = "HOXAY_UI_RPC";

/// Channel poll cadence — commands are operator-driven, so latency
/// below one frame is irrelevant; 25 ms keeps idle cost nil.
const POLL: Duration = Duration::from_millis(25);

/// Wire the transport to the main window. Called once from `run()`
/// after `open_window` succeeds; returns immediately (no-op) unless
/// [`UI_RPC_ENV`] is set.
pub fn start(window: WindowHandle<AppView>, cx: &mut gpui::App) {
    if std::env::var_os(UI_RPC_ENV).is_none() {
        return;
    }
    let (tx, rx) = channel::<String>();
    let _ = std::thread::Builder::new()
        .name("ui-rpc-stdin".to_string())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    let async_cx = cx.to_async();
    async_cx
        .spawn(async move |cx| {
            loop {
                match rx.try_recv() {
                    Ok(line) => {
                        let line = line.trim();
                        if line.is_empty() {
                            continue;
                        }
                        let (reply, quit) = dispatch(&window, cx, line);
                        let mut out = io::stdout().lock();
                        let _ = writeln!(out, "{reply}");
                        let _ = out.flush();
                        if quit {
                            // The reply is already on the wire; quit
                            // after it so the capture script sees ok.
                            let _ = cx.update(|app| app.quit());
                            return;
                        }
                    }
                    Err(TryRecvError::Empty) => {
                        cx.background_executor().timer(POLL).await;
                    }
                    Err(TryRecvError::Disconnected) => return,
                }
            }
        })
        .detach();
}

/// Parse one request line, run it through the window, serialize the
/// reply. Every failure is data (`ok:false`), never a panic — a bad
/// command must not kill the product under capture.
fn dispatch(
    window: &WindowHandle<AppView>,
    cx: &mut gpui::AsyncApp,
    line: &str,
) -> (String, bool) {
    let parsed = serde_json::from_str::<Value>(line);
    let id = parsed
        .as_ref()
        .ok()
        .and_then(|v| v.get("id").and_then(Value::as_u64))
        .unwrap_or(0);
    let quit = parsed
        .as_ref()
        .ok()
        .and_then(|v| v.get("cmd").and_then(Value::as_str))
        == Some("shutdown");
    let result = (|| -> Result<Value, String> {
        let req = parsed.map_err(|e| format!("bad json: {e}"))?;
        if quit {
            return Ok(serde_json::json!({"shutdown": true}));
        }
        match window.update(cx, |view, win, vcx| view.ui_rpc_handle(win, vcx, &req)) {
            Ok(inner) => inner,
            Err(e) => Err(e.to_string()),
        }
    })();
    let reply = match result {
        Ok(value) => serde_json::json!({"id": id, "ok": true, "value": value}).to_string(),
        Err(e) => serde_json::json!({"id": id, "ok": false, "error": e}).to_string(),
    };
    (reply, quit)
}
