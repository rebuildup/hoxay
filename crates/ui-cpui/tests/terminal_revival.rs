//! Live terminal-revival leg (issue #1215): drives the real
//! `machine_idle` → `terminal_closed` → summary-upgrade → resubscribe
//! cycle against an **isolated** herdr session's real PTY and asserts
//! the mount's dead badge revives with the bridge's `closed_panes`
//! mark — the contract the GPUI/Electron leg already keeps.
//!
//! Sequence (all through the product's real paths):
//!
//! 1. Seed one workspace + pane (`herdr workspace create`) and route
//!    the shell at it — `declare_machine` sends `machine_select
//!    ("local")`, the attach subscribes, `terminal_data` flows.
//! 2. Navigate to a workspace route on a **nonexistent** machine —
//!    `declare_machine` sends `machine_select("ghost")`, the hub drops
//!    every session to `SnapshotDetail::Summary`, and `apply_detail`
//!    closes the live slot with `machine_idle` (issue #585 contract).
//!    The mount must show the dead badge while the mark stands.
//! 3. Navigate back to the local workspace — `machine_select
//!    ("local")` upgrades the session to full detail, the snapshot's
//!    detail-upgrade clears `closed_panes`, the badge revives, and the
//!    attach resubscribes onto the same live PTY.
//!
//! ## Gating — never touches the maintainer's live session
//!
//! Same convention as `terminal_live.rs`: only runs when
//! `HERDR_UI_LIVE_SESSION` names an isolated herdr session already
//! running (`herdr --session <name> server`) with the
//! `.hoxay-live-fixture` marker; ambient `HERDR_SOCKET*` must not
//! point elsewhere.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use cpui::{Context, Offscreen};
use serde_json::Value;
use ui_cpui::product_app::ProductApp;
use ui_cpui::story_app::cpui_theme;
use ui_cpui::terminal_host::MountProbe;

/* ------------------------------ env gate ------------------------------ */

struct LiveEnv {
    session: String,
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
    let adm = match herdr_bridge::live_guard::admit_live_session("HERDR_UI_LIVE_SESSION") {
        Ok(Some(a)) => a,
        Ok(None) => return None,
        Err(e) => panic!("terminal_revival: live-session admission refused: {e}"),
    };
    let base = std::env::temp_dir().join(format!("ui-cpui-revival-{}", std::process::id()));
    let state_home = base.join("state");
    let config_dir = base.join("config");
    std::fs::create_dir_all(&state_home).ok()?;
    std::fs::create_dir_all(&config_dir).ok()?;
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

/* ------------------------------ rig ----------------------------------- */

const SCALE: f32 = 2.0;
const WIN_W: f32 = 1000.0;
const WIN_H: f32 = 700.0;
const FRAME_GAP: Duration = Duration::from_millis(25);

struct Rig {
    ctx: Context,
    off: Offscreen,
    app: ProductApp,
    frames: u64,
}

impl Rig {
    fn new() -> Self {
        let mut fonts = cpui::FontSet::default();
        fonts.mono = vec![cpui::FontSpec::Name("Menlo".into())];
        let off = Offscreen::with_fonts(WIN_W, WIN_H, SCALE, &fonts).expect("offscreen");
        Rig {
            ctx: Context::new({
                let mut theme = cpui_theme(true);
                theme.motion = 0.0;
                theme
            }),
            off,
            app: ProductApp::new(),
            frames: 0,
        }
    }

    fn frame(&mut self) {
        self.ctx.frame(&mut self.off, &mut self.app);
        self.frames += 1;
        std::thread::sleep(FRAME_GAP);
    }

    fn pump(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    fn pump_until(
        &mut self,
        secs: u64,
        what: &str,
        mut pred: impl FnMut(&mut Self) -> bool,
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if pred(self) {
                return true;
            }
            if Instant::now() >= deadline {
                eprintln!(
                    "terminal_revival: timed out waiting for {what} after {} frames",
                    self.frames
                );
                return false;
            }
            self.frame();
        }
    }

    fn probe(&mut self, pane_key: &str) -> Option<MountProbe> {
        self.app.terminals_mut().probe(pane_key)
    }

    fn mounted_keys(&mut self) -> Vec<String> {
        self.app.terminals_mut().mounted_pane_keys()
    }

    fn is_dead(&mut self, pane_key: &str) -> bool {
        self.app.terminals_mut().is_dead(pane_key)
    }

    fn dead_reason(&mut self, pane_key: &str) -> Option<String> {
        self.app.terminals_mut().dead_reason(pane_key)
    }

    /// `closed_panes` mark for `(machine, pane)` — the bridge-side
    /// truth the badge must mirror.
    fn closed_mark(&self, machine: &str, pane_id: &str) -> Option<String> {
        self.app
            .bridge()
            .and_then(|b| b.closed_panes.get(machine))
            .and_then(|p| p.get(pane_id).cloned())
    }
}

/* -------------------------------- test --------------------------------- */

#[test]
fn machine_idle_close_revives_on_reselect() {
    let Some(env) = live_env() else {
        eprintln!("terminal_revival: HERDR_UI_LIVE_SESSION unset — skipped");
        return;
    };

    // Seed BEFORE the client attaches (corpus rule): one workspace
    // with a single pane running a real PTY.
    let created = herdr_json(
        &env,
        &["workspace", "create", "--label", "l1215-revival", "--no-focus"],
    );
    let ws_id = created
        .pointer("/result/workspace/workspace_id")
        .and_then(Value::as_str)
        .expect("workspace.create returned no workspace_id")
        .to_string();
    let pane_id = created
        .pointer("/result/root_pane/pane_id")
        .and_then(Value::as_str)
        .expect("workspace.create returned no root_pane.pane_id")
        .to_string();
    eprintln!(
        "terminal_revival: session={} ws={ws_id} pane={pane_id}",
        env.session
    );

    let mut rig = Rig::new();
    let pane_key = format!("local\u{1f}{pane_id}");
    let local_route = ui_cpui::router::Router::workspace_hash("local", &ws_id);

    // ---- leg 1: attach + subscribe + live data ----------------------
    rig.app.router_mut().navigate(&local_route);
    let attached = rig.pump_until(60, "attach + subscribe", |rig| {
        rig.mounted_keys().contains(&pane_key)
            && rig
                .probe(&pane_key)
                .is_some_and(|p| p.subscribed && p.metrics.is_some())
    });
    assert!(attached, "pane never attached/subscribed on local");
    rig.pump_until(15, "first terminal text", |rig| {
        rig.probe(&pane_key)
            .is_some_and(|p| p.visible_text.chars().any(|c| !c.is_whitespace()))
    });
    let data_before = rig
        .probe(&pane_key)
        .map(|p| p.data_frames)
        .unwrap_or(0);
    assert!(data_before > 0, "no terminal_data before downgrade");

    // ---- leg 2: machine_select("ghost") → Summary → machine_idle ----
    // Send the frame directly — the same immediate `send_client_frame`
    // path `select_workspace` uses on a cross-machine click: the hub
    // processes it while the pane's attach slot is still live (route
    // unchanged, so `declare_machine` stays quiet and never overrides
    // the selection mid-leg).
    rig.app
        .bridge()
        .expect("bridge up")
        .send_client_frame(serde_json::json!({
            "type": "machine_select",
            "machine": "ghost",
        }))
        .expect("machine_select ghost");
    let closed = rig.pump_until(30, "machine_idle terminal_closed", |rig| {
        rig.closed_mark("local", &pane_id).is_some()
            && rig.is_dead(&pane_key)
    });
    assert!(
        closed,
        "machine_idle close never landed: closed_mark={:?} dead={:?}",
        rig.closed_mark("local", &pane_id),
        rig.dead_reason(&pane_key)
    );
    assert_eq!(
        rig.dead_reason(&pane_key).as_deref(),
        Some("machine_idle"),
        "dead badge must carry the wire reason"
    );

    // The badge must HOLD while the mark stands — a resubscribed
    // attach alone does not resurrect a closed pane (the #644
    // `closedPanes` contract).
    rig.pump(5);
    assert!(
        rig.is_dead(&pane_key),
        "dead badge lifted while closed_panes still marks the pane"
    );

    // ---- leg 3: machine_select("local") → Full → revive ------------
    rig.app
        .bridge()
        .expect("bridge up")
        .send_client_frame(serde_json::json!({
            "type": "machine_select",
            "machine": "local",
        }))
        .expect("machine_select local");
    let revived = rig.pump_until(45, "badge revive + resubscribe + data", |rig| {
        rig.closed_mark("local", &pane_id).is_none()
            && !rig.is_dead(&pane_key)
            && rig
                .probe(&pane_key)
                .is_some_and(|p| p.subscribed && p.data_frames > data_before)
    });
    let probe = rig.probe(&pane_key);
    assert!(
        revived,
        "pane never revived: closed_mark={:?} dead={:?} probe={:?}",
        rig.closed_mark("local", &pane_id),
        rig.dead_reason(&pane_key),
        probe.as_ref().map(json_probe)
    );

    // The revived attach must be the SAME pane's live PTY — prove it
    // with fresh inbound bytes, not just a subscribed flag.
    let data_after = probe.map(|p| p.data_frames).unwrap_or(0);
    assert!(
        data_after > data_before,
        "no new terminal_data after revival (before={data_before} after={data_after})"
    );

    eprintln!(
        "terminal_revival: PASS ws={ws_id} pane={pane_id} data {data_before} -> {data_after} frames={}",
        rig.frames
    );
}

fn json_probe(p: &MountProbe) -> Value {
    serde_json::json!({
        "subscribed": p.subscribed,
        "dead": p.dead,
        "dataFrames": p.data_frames,
        "hasRect": p.rect.is_some(),
        "metrics": p.metrics.map(|m| serde_json::json!({"cols": m.cols, "rows": m.rows})),
    })
}
