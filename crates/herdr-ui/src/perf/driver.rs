//! Env-gated perf workload driver (issue #796) — produces the
//! `storm`/`switch`/`terminal_io`/`hidden` legs of the
//! `herdr-t3/perf-gpui` report by driving the *real* product paths:
//! `select_workspace`, `bridge_rpc` (`workspace.create`, `pane.split`,
//! `pane.send_text`, `pane.send_keys`, `pane.scroll`, `pane.zoom`) and
//! the forensics leg windows the emitter segments on.
//!
//! # Activation
//!
//! `HOXAY_PERF_SCENARIO` unset/empty → no driver (zero cost). `all` or
//! a comma-separated subset of `storm,switch,terminal_io,hidden`
//! enables those scenarios. The driver only runs on `DataSource::Live`
//! — fixture mounts have no herdr to drive.
//!
//! # Honesty rules
//!
//! - Every leg window is bracketed in `Forensics`
//!   (`begin_leg_window`/`end_leg_window`); counters are snapshotted
//!   at both window edges so deltas never absorb traffic outside the
//!   window.
//! - Producer commands are POSIX-shell one-liners sent through
//!   `pane.send_text` + `pane.send_keys enter` — the same path a user
//!   typing into the pane takes. They are self-terminating bounded
//!   loops, so no `ctrl+c` cleanup is needed and a killed app leaves
//!   no runaway process beyond the loop's own bound.
//! - Windows panes run PowerShell, not POSIX sh — output-producing
//!   scenarios (`storm`, the `hidden` producer, `terminal_io` output)
//!   are skipped there rather than emitting a fake-empty leg; `switch`
//!   and the attach/scroll/detach structure of `terminal_io` still run.
//! - Driver RPCs land in `rpc_counts` under their own method names —
//!   analysis can separate driver traffic from user traffic.
//!
//! # Scenario shapes (parity targets)
//!
//! - `switch` — workspace-selection cycles through the real
//!   `select_workspace` path; `switch_latency` = issue → first
//!   `render()` (the `note_switch_begin` → `note_render` probe).
//! - `hidden` — a self-running producer in a non-visible workspace;
//!   the window measures delivery bytes while it streams unseen
//!   (the #572 demand-driven-delivery gate).
//! - `storm` — scrollback preload + bounded ANSI storm in the visible
//!   pane + `pane.scroll` traversal (the frame-bench storm/scroll
//!   analogue; the Electron bench's in-pane bun looper is replaced by
//!   an equivalent POSIX-sh bounded loop because the driver cannot
//!   stage files inside the pane).
//! - `terminal_io` — `pane.split` attach batch, bounded output,
//!   `pane.scroll`/`pane.zoom` probes, then a workspace switch that
//!   detaches the batch.

use std::time::Duration;

use gpui::Context;
use serde_json::json;

use crate::app_view::AppView;
use crate::forensics::PerfLeg;

/// Environment variable selecting the workload(s) to run.
pub const PERF_SCENARIO_ENV: &str = "HOXAY_PERF_SCENARIO";

const TICK: Duration = Duration::from_millis(100);
/// Hard cap so a wedged bridge cannot pin the driver forever.
const GLOBAL_DEADLINE_MS: u64 = 10 * 60 * 1000;

/* ------------------------- scenario selection ------------------------ */

/// Which legs the driver will attempt this run.
#[derive(Debug, Clone, Copy, Default)]
pub struct PerfScenario {
    pub storm: bool,
    pub switch: bool,
    pub terminal_io: bool,
    pub hidden: bool,
    /// POSIX-sh producer commands are available (not Windows).
    posix: bool,
}

impl PerfScenario {
    /// `HOXAY_PERF_SCENARIO`: `all` or a comma-separated subset of the
    /// `PerfLeg` tokens. Unknown tokens are ignored; an empty result
    /// disables the driver.
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var(PERF_SCENARIO_ENV).ok()?;
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let mut s = Self {
            posix: !cfg!(windows),
            ..Self::default()
        };
        if raw.eq_ignore_ascii_case("all") {
            s.storm = true;
            s.switch = true;
            s.terminal_io = true;
            s.hidden = true;
        } else {
            for token in raw.split(',') {
                match PerfLeg::parse(token) {
                    Some(PerfLeg::Storm) => s.storm = true,
                    Some(PerfLeg::Switch) => s.switch = true,
                    Some(PerfLeg::TerminalIo) => s.terminal_io = true,
                    Some(PerfLeg::Hidden) => s.hidden = true,
                    None => {}
                }
            }
        }
        (s.storm || s.switch || s.terminal_io || s.hidden).then_some(s)
    }

    /// Output-producing scenarios need POSIX pane shells.
    fn producers(&self) -> bool {
        self.posix
    }
}

/// `workload.scenario` label for the report — the raw env value, or
/// `"unattended"` when no driver is configured.
pub fn scenario_label() -> String {
    std::env::var(PERF_SCENARIO_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "unattended".to_string())
}

/* ----------------------------- driver state --------------------------- */

#[derive(Debug)]
enum Phase {
    /// Wait for the first snapshot to populate the workspace pool.
    WaitSnapshot,
    /// Create a second workspace when the session has only one and a
    /// scenario needs two.
    EnsureWorkspaces { attempts: u32 },
    /// Workspace-switch cycles inside an open `switch` leg window.
    Switch { cycle: usize },
    /// Settle delay after the last switch before closing the window.
    SwitchSettle,
    /// Select the producer workspace; wait for its panes to appear.
    HiddenSelect,
    /// Producer command sent; brief shell settle, then hide.
    HiddenProduce,
    /// Hidden leg window running (visible workspace selected).
    HiddenRun,
    /// Hidden window draining before it closes.
    HiddenDrain,
    /// Select the storm workspace; wait for its panes to appear.
    StormSelect,
    /// Scrollback preload sent; waiting for history to land.
    StormPreload,
    /// Storm leg window running (storm command + scroll probes).
    StormRun,
    /// Terminal I/O: split batch issued, waiting for attaches.
    TioSplit,
    /// Terminal I/O leg window running (output + scroll/zoom probes).
    TioRun,
    /// Switch away to detach the batch, then close the window.
    TioDetach,
    Done,
}

/// Driver bookkeeping — workspace pool, remembered pane targets and
/// per-phase deadlines (forensics uptime ms).
#[derive(Debug, Default)]
struct DriverState {
    /// `(machine, workspace_id)` pool, in sidebar order.
    workspaces: Vec<(String, String)>,
    /// `(machine, workspace_id, pane_id)` remembered across phases.
    pane: Option<(String, String, String)>,
    /// Whether the terminal_io split batch was already issued.
    tio_started: bool,
    /// Deadline for the current wait/probe phase.
    wait_until: u64,
    /// Next allowed `workspace.create` issue (spaced retries).
    create_at: u64,
    /// Deadline for the whole run.
    global_deadline: u64,
    /// Scroll-probe alternation state.
    scroll_at: u64,
    scroll_up: bool,
    /// Whether the terminal_io zoom probe already fired.
    zoomed: bool,
}

/// The driver — owned by the spawned tick task, not the view.
pub struct PerfDriver {
    scenario: PerfScenario,
    phase: Phase,
    state: DriverState,
    started: bool,
}

impl PerfDriver {
    pub fn new(scenario: PerfScenario) -> Self {
        Self {
            scenario,
            phase: Phase::WaitSnapshot,
            state: DriverState::default(),
            started: false,
        }
    }

    /// Advance one tick. All product interaction goes through the
    /// view's `driver_*` accessors — the real select/RPC paths.
    pub fn tick(&mut self, view: &mut AppView, cx: &mut Context<AppView>) {
        if !view.driver_is_live() {
            self.phase = Phase::Done;
            return;
        }
        let now = now_ms(view);
        if !self.started {
            self.started = true;
            self.state.global_deadline = now + GLOBAL_DEADLINE_MS;
            self.state.wait_until = now + 60_000; // first-snapshot budget
        }
        if now >= self.state.global_deadline {
            close_open_leg(view);
            self.phase = Phase::Done;
            return;
        }
        let phase = std::mem::replace(&mut self.phase, Phase::Done);
        match phase {
            Phase::WaitSnapshot => self.phase_wait_snapshot(view, now),
            Phase::EnsureWorkspaces { attempts } => {
                self.phase_ensure_workspaces(view, now, attempts)
            }
            Phase::Switch { cycle } => self.phase_switch(view, cx, now, cycle),
            Phase::SwitchSettle => {
                if now >= self.state.wait_until {
                    self.after_switch(view);
                } else {
                    self.phase = Phase::SwitchSettle;
                }
            }
            Phase::HiddenSelect => self.phase_hidden_select(view, cx, now),
            Phase::HiddenProduce => self.phase_hidden_produce(view, cx, now),
            Phase::HiddenRun => self.phase_hidden_run(view, cx, now),
            Phase::HiddenDrain => self.phase_hidden_drain(view, now),
            Phase::StormSelect => self.phase_storm_select(view, cx, now),
            Phase::StormPreload => self.phase_storm_preload(view, cx, now),
            Phase::StormRun => self.phase_storm_run(view, cx, now),
            Phase::TioSplit => self.phase_tio_split(view, cx, now),
            Phase::TioRun => self.phase_tio_run(view, cx, now),
            Phase::TioDetach => self.phase_tio_detach(view, now),
            Phase::Done => {}
        }
    }

    /* --------------------------- shared helpers ------------------------ */

    /// `(machine, ws_id)` of workspace index `i`, refreshed from the
    /// live pool (indices stay stable — the driver never reorders).
    fn ws(&self, i: usize) -> Option<(String, String)> {
        self.state.workspaces.get(i).cloned()
    }

    /// First pane in `(machine, ws)` — prefer one with a terminal,
    /// fall back to any pane (send_text still reaches its shell).
    fn first_pane(&self, view: &AppView, machine: &str, ws: &str) -> Option<String> {
        let panes = view.driver_panes(machine, ws);
        panes
            .iter()
            .find(|(_, has_terminal)| *has_terminal)
            .or_else(|| panes.first())
            .map(|(id, _)| id.clone())
    }

    /* ------------------------------ phases ---------------------------- */

    fn phase_wait_snapshot(&mut self, view: &mut AppView, now: u64) {
        let ws = view.driver_workspaces();
        if ws.is_empty() {
            if now >= self.state.wait_until {
                self.phase = Phase::Done; // no snapshot in 60 s — give up
            } else {
                self.phase = Phase::WaitSnapshot;
            }
            return;
        }
        self.state.workspaces = ws;
        let needs_two = (self.scenario.switch || self.scenario.hidden)
            && self.state.workspaces.len() < 2;
        if needs_two {
            self.state.wait_until = now + 20_000;
            self.phase = Phase::EnsureWorkspaces { attempts: 0 };
        } else {
            self.enter_scenarios(view);
        }
    }

    fn phase_ensure_workspaces(&mut self, view: &mut AppView, now: u64, attempts: u32) {
        let ws = view.driver_workspaces();
        if ws.len() >= 2 {
            self.state.workspaces = ws;
            self.enter_scenarios(view);
            return;
        }
        if attempts >= 2 || now >= self.state.wait_until {
            self.state.workspaces = ws;
            self.enter_scenarios(view);
            return;
        }
        // Issue creates spaced 8 s apart (max 2) — the new workspace
        // arrives via snapshot push, not the RPC reply.
        if attempts == 0 || now >= self.state.create_at {
            if let Some((machine, _)) = self.ws(0) {
                view.driver_rpc(&machine, "workspace.create", json!({ "focus": false }));
            }
            self.state.create_at = now + 8_000;
            self.phase = Phase::EnsureWorkspaces { attempts: attempts + 1 };
        } else {
            self.phase = Phase::EnsureWorkspaces { attempts };
        }
    }

    /// Run the enabled scenarios in order: switch → hidden → storm →
    /// terminal_io. Two-workspace scenarios are skipped when the pool
    /// stayed at one.
    fn enter_scenarios(&mut self, view: &mut AppView) {
        if self.scenario.switch && self.state.workspaces.len() >= 2 {
            self.begin_switch(view);
        } else {
            self.after_switch(view);
        }
    }

    fn begin_switch(&mut self, view: &mut AppView) {
        view.driver_forensics()
            .lock()
            .unwrap()
            .begin_leg_window(PerfLeg::Switch);
        self.state.wait_until = 0;
        self.phase = Phase::Switch { cycle: 0 };
    }

    /// One switch per ~450 ms inside the open window.
    fn phase_switch(&mut self, view: &mut AppView, cx: &mut Context<AppView>, now: u64, cycle: usize) {
        const CYCLES: usize = 6;
        const GAP_MS: u64 = 450;
        if cycle > 0 && now < self.state.wait_until {
            self.phase = Phase::Switch { cycle };
            return;
        }
        if cycle >= CYCLES {
            // Keep the window open through a final settle so the last
            // switch's render lands inside it.
            self.state.wait_until = now + 600;
            self.phase = Phase::SwitchSettle;
            return;
        }
        if let Some((machine, ws)) = self.ws(cycle % 2) {
            view.driver_forensics().lock().unwrap().note_switch_begin();
            view.driver_select_workspace(&machine, &ws, cx);
        }
        self.state.wait_until = now + GAP_MS;
        self.phase = Phase::Switch { cycle: cycle + 1 };
    }

    /// Switch leg closed — continue to hidden (needs two workspaces +
    /// POSIX producers), then storm, then terminal_io.
    fn after_switch(&mut self, view: &mut AppView) {
        view.driver_forensics()
            .lock()
            .unwrap()
            .end_leg_window(PerfLeg::Switch);
        if self.scenario.hidden
            && self.state.workspaces.len() >= 2
            && self.scenario.producers()
        {
            self.phase = Phase::HiddenSelect;
            self.state.wait_until = 0;
        } else {
            self.storm_or_tio(view);
        }
    }

    fn storm_or_tio(&mut self, _view: &mut AppView) {
        if self.scenario.storm && self.scenario.producers() {
            self.phase = Phase::StormSelect;
        } else {
            self.phase = Phase::TioSplit;
        }
        // Fresh pane target + probe sentinels for whichever run phase
        // comes next.
        self.state.pane = None;
        self.state.tio_started = false;
        self.state.scroll_at = 0;
        self.state.scroll_up = true;
        self.state.zoomed = false;
        self.state.wait_until = 0;
    }

    /* ------------------------------ hidden ----------------------------- */

    /// Select workspaces[1] (the future-hidden side); panes resolve
    /// in `HiddenProduce`.
    fn phase_hidden_select(&mut self, view: &mut AppView, cx: &mut Context<AppView>, now: u64) {
        let Some((machine, ws)) = self.ws(1) else {
            self.storm_or_tio(view);
            return;
        };
        self.state.pane = None;
        view.driver_select_workspace(&machine, &ws, cx);
        self.state.wait_until = now + 10_000;
        self.phase = Phase::HiddenProduce;
    }

    /// Wait for the producer workspace's panes, then submit the
    /// bounded producer command.
    fn phase_hidden_produce(&mut self, view: &mut AppView, _cx: &mut Context<AppView>, now: u64) {
        let Some((machine, ws)) = self.ws(1) else {
            self.storm_or_tio(view);
            return;
        };
        if self.state.pane.is_none() {
            match self.first_pane(view, &machine, &ws) {
                Some(pane_id) => {
                    self.state.pane = Some((machine.clone(), ws.clone(), pane_id));
                }
                None => {
                    if now >= self.state.wait_until {
                        // No pane materialized — skip hidden honestly.
                        self.state.pane = None;
                        self.storm_or_tio(view);
                        return;
                    }
                    self.phase = Phase::HiddenProduce;
                    return;
                }
            }
        }
        if let Some((m, _, pane_id)) = self.state.pane.clone() {
            send_command(view, &m, &pane_id, HIDDEN_PRODUCER_CMD);
        }
        self.state.wait_until = now + 800; // shell settle before hiding
        self.phase = Phase::HiddenRun;
    }

    /// Switch back to workspaces[0] and open the hidden window — the
    /// producer keeps streaming server-side while unseen.
    fn phase_hidden_run(&mut self, view: &mut AppView, cx: &mut Context<AppView>, now: u64) {
        if now < self.state.wait_until {
            self.phase = Phase::HiddenRun;
            return;
        }
        if let Some((machine, ws)) = self.ws(0) {
            view.driver_select_workspace(&machine, &ws, cx);
            view.driver_forensics()
                .lock()
                .unwrap()
                .begin_leg_window(PerfLeg::Hidden);
        }
        self.state.wait_until = now + 8_000;
        self.phase = Phase::HiddenDrain;
    }

    /// Wait out the hidden window, then close it and continue.
    fn phase_hidden_drain(&mut self, view: &mut AppView, now: u64) {
        if now < self.state.wait_until {
            self.phase = Phase::HiddenDrain;
            return;
        }
        view.driver_forensics()
            .lock()
            .unwrap()
            .end_leg_window(PerfLeg::Hidden);
        self.storm_or_tio(view);
    }

    /* ------------------------------ storm ------------------------------ */

    /// Select workspaces[0] unconditionally — earlier phases leave
    /// arbitrary selections; panes resolve in `StormPreload`.
    fn phase_storm_select(&mut self, view: &mut AppView, cx: &mut Context<AppView>, now: u64) {
        let Some((machine, ws)) = self.ws(0) else {
            self.phase = Phase::TioSplit;
            return;
        };
        view.driver_select_workspace(&machine, &ws, cx);
        self.state.wait_until = now + 10_000;
        self.phase = Phase::StormPreload;
    }

    /// Wait for a pane, send the scrollback preload, then open the
    /// storm window.
    fn phase_storm_preload(&mut self, view: &mut AppView, _cx: &mut Context<AppView>, now: u64) {
        let Some((machine, ws)) = self.ws(0) else {
            self.phase = Phase::TioSplit;
            return;
        };
        if self.state.pane.is_none() {
            match self.first_pane(view, &machine, &ws) {
                Some(pane_id) => {
                    self.state.pane = Some((machine.clone(), ws.clone(), pane_id));
                }
                None => {
                    if now >= self.state.wait_until {
                        self.state.pane = None;
                        self.phase = Phase::TioSplit;
                        return;
                    }
                    self.phase = Phase::StormPreload;
                    return;
                }
            }
        }
        if let Some((m, _, pane_id)) = &self.state.pane {
            send_command(view, m, pane_id, PRELOAD_CMD);
        }
        self.state.wait_until = now + 1_500; // history lands
        self.phase = Phase::StormRun;
    }

    /// Storm window: bounded ANSI loop + `pane.scroll` traversal.
    fn phase_storm_run(&mut self, view: &mut AppView, _cx: &mut Context<AppView>, now: u64) {
        // First tick of the window: submit the storm command and open
        // the leg. wait_until doubles as the window deadline.
        if self.state.scroll_at == 0 {
            if let Some((m, _, pane_id)) = &self.state.pane {
                send_command(view, m, pane_id, STORM_CMD);
            }
            view.driver_forensics()
                .lock()
                .unwrap()
                .begin_leg_window(PerfLeg::Storm);
            self.state.scroll_at = now;
            self.state.scroll_up = true;
            self.state.wait_until = now + 8_500; // ~7 s loop + drain
        }
        // Scroll traversal every ~300 ms — alternating offsets through
        // the real `pane.scroll` RPC (the observe-mode scroll path).
        if now >= self.state.scroll_at + 300 {
            self.state.scroll_at = now;
            self.state.scroll_up = !self.state.scroll_up;
            if let Some((m, _, pane_id)) = &self.state.pane {
                view.driver_rpc(
                    m,
                    "pane.scroll",
                    json!({
                        "pane_id": pane_id,
                        "offset_from_bottom": if self.state.scroll_up { 0 } else { 240 },
                    }),
                );
            }
        }
        if now >= self.state.wait_until {
            view.driver_forensics()
                .lock()
                .unwrap()
                .end_leg_window(PerfLeg::Storm);
            // Reset the run sentinels for the terminal_io phase.
            self.state.pane = None;
            self.state.tio_started = false;
            self.state.scroll_at = 0;
            self.state.zoomed = false;
            self.state.wait_until = 0;
            self.phase = Phase::TioSplit;
        } else {
            self.phase = Phase::StormRun;
        }
    }

    /* ---------------------------- terminal I/O ------------------------- */

    /// Issue the split batch once, then move to the run window.
    /// Retries pane resolution until the 10 s deadline — a workspace
    /// with no pane at all skips terminal_io honestly.
    fn phase_tio_split(&mut self, view: &mut AppView, cx: &mut Context<AppView>, now: u64) {
        let Some((machine, ws)) = self.ws(0) else {
            self.phase = Phase::Done;
            return;
        };
        if self.state.tio_started {
            self.phase = Phase::TioRun;
            return;
        }
        if self.state.wait_until == 0 {
            self.state.wait_until = now + 10_000;
        }
        let target = self.first_pane(view, &machine, &ws);
        let Some(target) = target else {
            if now >= self.state.wait_until {
                self.phase = Phase::Done; // no pane — nothing to attach
            } else {
                self.phase = Phase::TioSplit;
            }
            return;
        };
        view.driver_select_workspace(&machine, &ws, cx);
        for direction in ["right", "down"] {
            view.driver_rpc(
                &machine,
                "pane.split",
                json!({
                    "direction": direction,
                    "target_pane_id": target,
                    "focus": false,
                }),
            );
        }
        self.state.tio_started = true;
        // `scroll_at == 0` is the TioRun window-open sentinel.
        self.state.scroll_at = 0;
        self.phase = Phase::TioRun;
    }

    /// Terminal-I/O window: bounded output on the target pane, scroll
    /// probes across the batch, one zoom toggle, then detach via
    /// workspace switch.
    fn phase_tio_run(&mut self, view: &mut AppView, cx: &mut Context<AppView>, now: u64) {
        if self.state.scroll_at == 0 {
            // Window opens now; wait_until = deadline. Resolve the
            // output target live — `state.pane` was cleared for the
            // split batch and may point at another workspace.
            view.driver_forensics()
                .lock()
                .unwrap()
                .begin_leg_window(PerfLeg::TerminalIo);
            self.state.scroll_at = now;
            self.state.wait_until = now + 5_000;
            if let Some((machine, ws)) = self.ws(0) {
                if let Some(pane_id) = self.first_pane(view, &machine, &ws) {
                    self.state.pane = Some((machine.clone(), ws, pane_id.clone()));
                    if self.scenario.producers() {
                        send_command(view, &machine, &pane_id, TIO_OUTPUT_CMD);
                    }
                }
            }
        }
        // Scroll probes across every pane we know in ws[0].
        if now >= self.state.scroll_at + 400 {
            self.state.scroll_at = now;
            self.state.scroll_up = !self.state.scroll_up;
            let offset = if self.state.scroll_up { 0 } else { 200 };
            if let Some((machine, ws)) = self.ws(0) {
                for (pane_id, _) in view.driver_panes(&machine, &ws) {
                    view.driver_rpc(
                        &machine,
                        "pane.scroll",
                        json!({ "pane_id": pane_id, "offset_from_bottom": offset }),
                    );
                }
            }
        }
        // One zoom toggle mid-window (layout probe).
        if !self.state.zoomed && now >= self.state.wait_until.saturating_sub(2_000) {
            self.state.zoomed = true;
            let pane_id = self
                .state
                .pane
                .as_ref()
                .map(|(_, _, p)| p.clone())
                .or_else(|| {
                    self.ws(0).and_then(|(m, w)| {
                        view.driver_panes(&m, &w).into_iter().next().map(|(p, _)| p)
                    })
                });
            if let (Some(pane_id), Some((machine, _))) = (pane_id, self.ws(0)) {
                view.driver_rpc(&machine, "pane.zoom", json!({ "pane_id": pane_id }));
            }
        }
        if now >= self.state.wait_until {
            // Detach the batch: switch to the second workspace (or the
            // first when only one exists — a no-op select still
            // exercises the path), wait for unsubscribes, close.
            let target = if self.state.workspaces.len() >= 2 { 1 } else { 0 };
            if let Some((machine, ws)) = self.ws(target) {
                view.driver_select_workspace(&machine, &ws, cx);
            }
            self.state.wait_until = now + 1_200;
            self.phase = Phase::TioDetach;
        } else {
            self.phase = Phase::TioRun;
        }
    }

    fn phase_tio_detach(&mut self, view: &mut AppView, now: u64) {
        if now >= self.state.wait_until {
            view.driver_forensics()
                .lock()
                .unwrap()
                .end_leg_window(PerfLeg::TerminalIo);
            self.phase = Phase::Done;
        } else {
            self.phase = Phase::TioDetach;
        }
    }
}

/* --------------------------- producer commands ------------------------ */

/// Bounded ANSI storm — ~7 s of colored multi-line output at ~5 ms
/// per iteration (the seed-42 chunk-stream analogue; see module docs
/// for why it is a POSIX-sh loop, not the bench's bun looper).
const STORM_CMD: &str = "i=0;while [ $i -lt 1200 ];do printf '\\033[1;32mOK \\033[0m src/module-%d.ts %dms\\n\\033[33mWARN \\033[0m unused-%d\\n\\033[31mFAIL \\033[0m case-%d\\nplain scrollback line %d lorem ipsum\\n' $i $((i%997+3)) $i $i $i;i=$((i+1));sleep 0.005;done";

/// Scrollback preload so `pane.scroll` traversal has history.
const PRELOAD_CMD: &str = "seq 1 400 | sed 's/^/hist-/'";

/// Hidden-workspace producer — ~15 s of low-rate output, entirely
/// self-running once submitted.
const HIDDEN_PRODUCER_CMD: &str = "i=0;while [ $i -lt 2500 ];do printf 'hidden output %d \\033[31mX\\033[0m\\n' $i;i=$((i+1));sleep 0.006;done";

/// Terminal-I/O bounded output.
const TIO_OUTPUT_CMD: &str = "seq 1 3000";

/// `pane.send_text` + `pane.send_keys enter` — the same pair the
/// pane-message dialog issues for typed input.
fn send_command(view: &mut AppView, machine: &str, pane_id: &str, cmd: &str) {
    view.driver_rpc(
        machine,
        "pane.send_text",
        json!({ "pane_id": pane_id, "text": cmd }),
    );
    view.driver_rpc(
        machine,
        "pane.send_keys",
        json!({ "pane_id": pane_id, "keys": ["enter"] }),
    );
}

fn now_ms(view: &AppView) -> u64 {
    view.driver_forensics().lock().unwrap().now_ms()
}

/// Close a dangling leg window (global deadline / abort paths) so
/// partial evidence still reports.
fn close_open_leg(view: &AppView) {
    let mut f = view.driver_forensics().lock().unwrap();
    if let Some(open) = f.perf_snapshot().open_leg {
        f.end_leg_window(open.leg);
    }
}

/* ------------------------------ spawn --------------------------------- */

/// Spawn the 100 ms driver tick when `HOXAY_PERF_SCENARIO` selects a
/// workload. Called once at mount next to `spawn_forensics`.
pub fn spawn(cx: &mut Context<AppView>) {
    let Some(scenario) = PerfScenario::from_env() else {
        return;
    };
    let mut driver = PerfDriver::new(scenario);
    cx.spawn(
        async move |this: gpui::WeakEntity<AppView>, cx: &mut gpui::AsyncApp| loop {
            cx.background_executor().timer(TICK).await;
            let alive = this
                .update(cx, |view, cx| {
                    driver.tick(view, cx);
                    !matches!(driver.phase, Phase::Done)
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        },
    )
    .detach();
}
