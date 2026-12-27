//! Shell operation proofs (issue #1015 L1b re-acceptance): real
//! input-path gestures on the production `ShellView` — `Offscreen` +
//! `Context::inject_input`, the same per-frame `Input` aggregation the
//! winit adapter produces — covering the contracts the static
//! shell-matrix cannot reach:
//!
//! - right-panel dock open → hide → reopen, "+" add-menu open/dismiss
//! - panel edge-drag resize with canonical clamps
//! - sidebar control toggle + resize-rail drag
//! - window resize → narrow `Sheet` overlay transition and back
//!
//! Assertions read two independent truths: the persisted
//! `RightPanelStore`/`ShellView` state and the painted offscreen
//! snapshot (the panel's 1px `border-l` column is the width landmark;
//! the narrow scrim dims the canvas underneath).
//!
//! The bridge is `BridgeHost::isolated_for_test` — no session, no
//! connect factory — with a hand-built `SessionSnapshot` so the
//! workspace/tab/pane chrome and the pane aria canvas (the context
//! menu's hit target) render exactly as in the product window.

use cpui::{App, Context, Frame, Offscreen, Rect, Ui};
use protocol_codec::{
    AgentInfo, MachineInfo, PaneInfo, PaneLayoutPane, PaneLayoutRect, PaneLayoutSnapshot,
    SessionSnapshot, TabInfo, WorkspaceInfo,
};
use ui_cpui::bridge_host::BridgeHost;
use ui_cpui::router::Router;
use ui_cpui::shell::ShellView;
use ui_cpui::story_app::cpui_theme;
use ui_cpui::terminal_host::TerminalHost;
use ui_cpui::window_state::PRODUCT_TOPBAR_HEIGHT;

mod panel_coverage {
    //! #1767: inventory and product verdict are separate. Run the strict probe
    //! explicitly with an isolated socket and no herdr on PATH: the isolated
    //! hub still does plugin discovery, but does not deliver replies to the UI.
    use super::*;
    use cpui::accesskit::Role;
    use serde_json::Value;
    use std::time::{Duration, Instant};
    use ui_cpui::right_panel::RightPanelSurface;

    // Independent of product titles, action order, factories and persisted IDs.
    const CASES: &[(&str, &str)] = &[
        ("git", "Source Control"),
        ("agent-details", "Agent details"),
        ("projects", "Projects"),
        ("scripts", "Project Scripts"),
        ("checkpoints", "Checkpoints"),
        ("worktrees", "Worktrees"),
        ("automations", "Automations"),
        ("conversations", "Conversations"),
        ("usage", "Usage"),
        ("artifacts", "Artifacts"),
        ("handoffs", "Handoffs"),
        ("sessions", "Sessions"),
        ("controls", "Controls"),
        ("textgen", "Text Generation"),
        ("secrets", "Secrets"),
        ("machines", "Machines"),
        ("mcp", "MCP"),
    ];

    fn inventory(mut actual: Vec<&str>, mut expected: Vec<&str>) {
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(
            actual, expected,
            "unclassified, missing or duplicate registration"
        );
    }

    #[test]
    fn palette_inventory() {
        inventory(
            RightPanelSurface::openable_kinds().to_vec(),
            CASES
                .iter()
                .map(|c| c.0)
                .filter(|k| !matches!(*k, "git" | "agent-details"))
                .collect(),
        );
        for &kind in RightPanelSurface::openable_kinds() {
            assert_eq!(RightPanelSurface::for_kind(kind).unwrap().kind(), kind);
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Body {
        Unknown,
        Explanation,
        Snapshot,
        Loading,
        AbsentPlugin,
        Empty,
        Data,
        Failure,
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Readback {
        Unverified,
        Disconnected,
        Failed,
        AbsentPlugin,
        Empty,
        Operated,
    }

    // Discovery is not a data read, and a missing CLI is not an absent plugin.
    fn discovery(kind: &str, reply: &Value) -> Readback {
        if reply["type"] != "rpc_result" || reply["machine"] != "local" {
            return Readback::Unverified;
        }
        if reply["ok"] == false {
            return if reply["error"]["code"] == "machine_unavailable" {
                Readback::Disconnected
            } else {
                Readback::Failed
            };
        }
        if reply["ok"] == true && matches!(kind, "sessions" | "machines") {
            if let Some(entries) = reply["result"]["plugins"].as_array() {
                let target = format!("rebuildup.{kind}");
                if entries.iter().all(|e| {
                    e["plugin_id"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty() && id != target)
                }) {
                    return Readback::AbsentPlugin;
                }
            }
        }
        Readback::Unverified
    }

    // A controlled refresh must reveal a new, known row in both the reply and
    // the panel. No such row is planted in the product or the isolated bridge.
    const ROW: &str = "panel-probe-1767";

    fn refresh_result(kind: &str, reply: &Value) -> Readback {
        let (prefix, contract, id) = match kind {
            "sessions" => (
                "surf-sessions-list-",
                "herdr-plugins.session/v1",
                "/sessions/0/id",
            ),
            "machines" => (
                "surf-machines-list2-",
                "herdr-plugins.machines/v1",
                "/machines/0/machine/id",
            ),
            _ => return Readback::Unverified,
        };
        if reply["type"] != "rpc_result"
            || reply["machine"] != "local"
            || !reply["id"].as_str().is_some_and(|v| v.starts_with(prefix))
        {
            return Readback::Unverified;
        }
        if reply["ok"] == false {
            return Readback::Failed;
        }
        let doc = &reply["result"];
        if reply["ok"] != true || doc["contract"] != contract {
            return Readback::Unverified;
        }
        match (doc["total"].as_u64(), doc[kind].as_array().map(Vec::len)) {
            (Some(0), Some(0)) => Readback::Empty,
            (Some(1), Some(1)) if doc.pointer(id).and_then(Value::as_str) == Some(ROW) => {
                Readback::Operated
            }
            _ => Readback::Failed,
        }
    }

    fn reconcile(body: Body, evidence: Readback) -> Readback {
        match (body, evidence) {
            (Body::Data, Readback::Operated) => Readback::Operated,
            (Body::Empty, Readback::Empty) => Readback::Empty,
            (Body::AbsentPlugin, Readback::AbsentPlugin) => Readback::AbsentPlugin,
            (_, Readback::Disconnected) => Readback::Disconnected,
            (Body::Unknown | Body::Failure, _) | (_, Readback::Failed) => Readback::Failed,
            _ => Readback::Unverified,
        }
    }

    fn body(kind: &str, text: &[String]) -> Body {
        let has = |s: &str| text.iter().any(|t| t == s);
        if has(&format!(
            "{kind} surface — plugin data wiring lands with the remaining #1006 slices."
        )) {
            return Body::Explanation;
        }
        match kind {
            "agent-details" if has("Pane details") && has("p1") && has("shell") => Body::Snapshot,
            "machines" | "sessions" if has(&format!("loading {kind}…")) => Body::Loading,
            "machines" | "sessions" if has(&format!("{kind} plugin not installed")) => {
                Body::AbsentPlugin
            }
            "machines" | "sessions" if has(&format!("{kind} unavailable")) => Body::Failure,
            "machines" if has("no saved machines — add them with herdr machine add …") => {
                Body::Empty
            }
            "sessions" if has("no logical sessions recorded on this host") => Body::Empty,
            "machines" | "sessions" if has(ROW) => Body::Data,
            _ => Body::Unknown,
        }
    }

    fn click(rig: &mut ShellRig, role: Role, label: &str) {
        let rect = rig
            .ctx
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, n)| {
                (n.role() == role && n.label() == Some(label))
                    .then(|| n.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("missing {role:?}: {label}"));
        rig.click(
            ((rect.x0 + rect.x1) / 2.) as f32,
            ((rect.y0 + rect.y1) / 2.) as f32,
        );
    }

    fn body_text(rig: &ShellRig) -> Vec<String> {
        let edge = f64::from(rig.panel_splitter_x().expect("docked panel"));
        rig.ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| {
                let r = n.bounds()?;
                (n.role() == Role::Label
                    && r.x0 > edge
                    && r.y0 >= 52.
                    && r.x0 < f64::from(WIN_W)
                    && r.y0 < f64::from(WIN_H)
                    && r.x1 > r.x0
                    && r.y1 > r.y0)
                    .then(|| n.value().map(str::to_owned))
                    .flatten()
            })
            .collect()
    }

    fn observe(rig: &ShellRig, kind: &str) -> Readback {
        let prefix = match kind {
            "agent-details" => "surf-ad-",
            "machines" => "surf-machines-list-",
            "sessions" => "surf-sessions-list-",
            _ => return Readback::Unverified,
        };
        let start = Instant::now();
        loop {
            if let Some(frame) = rig
                .app
                .bridge
                .wire_log()
                .unwrap()
                .iter()
                .find(|f| f["id"].as_str().is_some_and(|id| id.starts_with(prefix)))
            {
                return discovery(kind, frame);
            }
            if start.elapsed() > Duration::from_millis(500) {
                return Readback::Unverified;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "strict #1084 product probe; isolated HERDR_SOCKET and no herdr executable required"]
    fn right_panel_product() {
        assert!(std::env::var_os("HERDR_SOCKET").is_some_and(|p| !p.is_empty()));
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap()) {
            assert!(!dir
                .join(format!("herdr{}", std::env::consts::EXE_SUFFIX))
                .exists());
        }
        palette_inventory();
        eprintln!(
            "offscreen synthetic snapshot {} {}",
            std::env::consts::OS,
            ui_cpui::identity::current()["commit"]
        );
        let mut gaps = vec![];
        for &(kind, label) in CASES {
            let start = Instant::now();
            let mut rig = ShellRig::new();
            rig.pump(8);
            click(&mut rig, Role::Button, "Toggle right panel");
            rig.click_panel_button("Add surface");
            let tree = rig.ctx.accessibility();
            assert!(tree
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Menu && n.label() == Some("Add surface")));
            inventory(
                tree.nodes
                    .iter()
                    .filter(|(_, n)| n.role() == Role::MenuItem)
                    .map(|(_, n)| n.label().unwrap())
                    .collect(),
                CASES.iter().map(|c| c.1).chain(["Settings…"]).collect(),
            );
            click(&mut rig, Role::MenuItem, label);
            let state = scope_state(&rig);
            let expected_id = match kind {
                "git" | "agent-details" => format!("{kind}:p1"),
                _ => kind.to_owned(),
            };
            assert_eq!(
                state.active_surface_id.as_deref(),
                Some(expected_id.as_str()),
                "{label}"
            );
            assert!(!rig
                .ctx
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Menu));
            let text = body_text(&rig);
            let mut display = body(kind, &text);
            let mut wire = observe(&rig, kind);
            eprintln!("frame={} t={:?} Add surface → {label} expected=Operated display={display:?} mount_wire={wire:?}", rig.frame_number, start.elapsed());
            if display == Body::Unknown {
                eprintln!("unclassified body: {} text nodes", text.len());
            }
            if matches!(kind, "sessions" | "machines") {
                let refresh = format!("Refresh {kind}");
                let enabled = rig
                    .ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .find(|(_, n)| n.role() == Role::Button && n.label() == Some(refresh.as_str()))
                    .map(|(_, n)| !n.is_disabled());
                eprintln!("{refresh}: enabled={enabled:?}");
                if enabled == Some(true) {
                    let offset = rig.app.bridge.wire_log().unwrap().len();
                    click(&mut rig, Role::Button, &refresh);
                    wire = rig.app.bridge.wire_log().unwrap()[offset..]
                        .iter()
                        .map(|r| refresh_result(kind, r))
                        .find(|r| *r != Readback::Unverified)
                        .unwrap_or(Readback::Unverified);
                    display = body(kind, &body_text(&rig));
                    if text.iter().any(|s| s == ROW) {
                        wire = Readback::Unverified;
                    }
                    eprintln!(
                        "frame={} t={:?} {refresh} display={display:?} refresh_wire={wire:?}",
                        rig.frame_number,
                        start.elapsed()
                    );
                }
            }
            let verdict = reconcile(display, wire);
            if verdict != Readback::Operated {
                gaps.push((kind, verdict));
            }
        }
        assert!(gaps.is_empty(), "no verified operation/readback: {gaps:?}");
    }

    #[test]
    #[should_panic(expected = "unclassified")]
    fn unregistered_menu_item_is_detected() {
        inventory(vec!["Machines", "New"], vec!["Machines"]);
    }

    #[test]
    fn negative_controls() {
        use serde_json::json;
        let reply = |plugins: Value| json!({"type":"rpc_result","machine":"local","ok":true,"result":{"plugins":plugins}});
        assert_eq!(
            discovery("machines", &reply(json!([]))),
            Readback::AbsentPlugin
        );
        assert_eq!(
            discovery("machines", &reply(json!([{}]))),
            Readback::Unverified
        );
        assert_eq!(
            discovery(
                "machines",
                &reply(json!([{"plugin_id":"rebuildup.machines"}]))
            ),
            Readback::Unverified
        );
        assert_eq!(body("git", &["Source Control".into()]), Body::Unknown);
        let mut list = json!({"type":"rpc_result","machine":"local","ok":true,"id":"surf-sessions-list-9",
            "result":{"contract":"herdr-plugins.session/v1","sessions":[],"total":0}});
        assert_eq!(refresh_result("sessions", &list), Readback::Empty);
        list["result"]["total"] = json!(1);
        assert_eq!(refresh_result("sessions", &list), Readback::Failed);
        list["result"]["sessions"] = json!([{"id":"wrong"}]);
        assert_eq!(refresh_result("sessions", &list), Readback::Failed);
        list["result"]["sessions"] = json!([{"id":"panel-probe-1767"}]);
        assert_eq!(refresh_result("sessions", &list), Readback::Operated);
        list["machine"] = json!("other");
        assert_eq!(refresh_result("sessions", &list), Readback::Unverified);
        assert_eq!(reconcile(Body::Empty, Readback::Empty), Readback::Empty);
        assert_eq!(
            reconcile(Body::Empty, Readback::Unverified),
            Readback::Unverified
        );
        assert_eq!(
            reconcile(Body::Data, Readback::Operated),
            Readback::Operated
        );
        assert_ne!(reconcile(Body::Data, Readback::Failed), Readback::Operated);
        for display in [
            Body::Unknown,
            Body::Explanation,
            Body::Loading,
            Body::Snapshot,
            Body::AbsentPlugin,
            Body::Empty,
            Body::Failure,
        ] {
            assert_ne!(reconcile(display, Readback::Operated), Readback::Operated);
        }
    }
}

const WIN_W: f32 = 1200.0;
const WIN_H: f32 = 800.0;
const SCALE: f32 = 1.0;

/// `scope_key("local", "w1")` — the focused workspace's panel scope.
const SCOPE: &str = "local\nw1";

fn num(v: f64) -> serde_json::Number {
    serde_json::Number::from_f64(v).expect("finite")
}

/* ------------------------------ fixture ------------------------------ */

/// One workspace / one tab / one pane / one full-frame layout — the
/// smallest snapshot that renders the real sidebar row, header tab
/// strip, canvas pane (with its aria hit target) and panel scope.
fn seed_snapshot(bridge: &mut BridgeHost) {
    let snapshot = SessionSnapshot {
        focused_workspace_id: Some("w1".into()),
        focused_tab_id: Some("t1".into()),
        focused_pane_id: Some("p1".into()),
        workspaces: Some(vec![WorkspaceInfo {
            workspace_id: Some("w1".into()),
            active_tab_id: Some("t1".into()),
            focused: Some(true),
            label: Some("ui-a".into()),
            ..Default::default()
        }]),
        tabs: Some(vec![TabInfo {
            tab_id: Some("t1".into()),
            workspace_id: Some("w1".into()),
            focused: Some(true),
            label: Some("1".into()),
            ..Default::default()
        }]),
        panes: Some(vec![PaneInfo {
            pane_id: Some("p1".into()),
            tab_id: Some("t1".into()),
            focused: Some(true),
            label: Some("shell".into()),
            ..Default::default()
        }]),
        layouts: Some(vec![PaneLayoutSnapshot {
            workspace_id: Some("w1".into()),
            tab_id: Some("t1".into()),
            focused_pane_id: Some("p1".into()),
            panes: Some(vec![PaneLayoutPane {
                pane_id: Some("p1".into()),
                focused: Some(true),
                rect: Some(PaneLayoutRect {
                    x: Some(num(0.0)),
                    y: Some(num(0.0)),
                    width: Some(num(1.0)),
                    height: Some(num(1.0)),
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            ..Default::default()
        }]),
        ..Default::default()
    };
    bridge
        .snapshots
        .insert(ui_cpui::bridge_host::LOCAL_MACHINE.to_string(), snapshot);
}

/* -------------------------------- rig --------------------------------- */

struct ShellApp {
    shell: ShellView,
    bridge: BridgeHost,
    router: Router,
    terminals: TerminalHost,
}

struct ShellRig {
    frame_number: usize,
    ctx: Context,
    off: Offscreen,
    app: ShellApp,
}

impl ShellRig {
    fn new() -> Self {
        Self::with_fonts(SCALE, cpui::FontSet::default())
    }

    fn with_fonts(scale: f32, fonts: cpui::FontSet) -> Self {
        let off = Offscreen::with_fonts(WIN_W, WIN_H, scale, &fonts).expect("offscreen");
        let mut bridge = BridgeHost::isolated_for_test();
        seed_snapshot(&mut bridge);
        ShellRig {
            frame_number: 0,
            ctx: Context::new({
                let mut theme = cpui_theme(true);
                theme.motion = 0.0;
                theme
            }),
            off,
            app: ShellApp {
                shell: ShellView::new_for_test(),
                bridge,
                router: Router::new_default(),
                terminals: TerminalHost::new(fonts),
            },
        }
    }

    /// One driven frame: optional injected input, then `ctx.frame`.
    fn frame(&mut self, inject: Option<&dyn Fn(&mut cpui::Input)>) {
        if let Some(f) = inject {
            self.ctx.inject_input(|input| f(input));
        }
        self.ctx.frame(&mut self.off, &mut self.app);
        self.frame_number += 1;
    }

    fn pump(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(None);
        }
    }

    fn click(&mut self, x: f32, y: f32) {
        self.frame(Some(&move |i| {
            i.pointer = Some((x, y));
            i.pressed = true;
            i.down = true;
        }));
        self.frame(Some(&move |i| {
            i.pointer = Some((x, y));
            i.released = true;
            i.down = false;
        }));
        self.pump(2);
    }

    /// Press at `from`, drag through `steps` intermediate points, release
    /// at `to` — one edge per frame like the winit adapter batches them.
    fn drag(&mut self, from: (f32, f32), to: (f32, f32), steps: usize) {
        let (fx, fy) = from;
        self.frame(Some(&move |i| {
            i.pointer = Some((fx, fy));
            i.pressed = true;
            i.down = true;
        }));
        for k in 1..=steps {
            let x = fx + (to.0 - fx) * (k as f32 / steps as f32);
            let y = fy + (to.1 - fy) * (k as f32 / steps as f32);
            self.frame(Some(&move |i| {
                i.pointer = Some((x, y));
                i.down = true;
            }));
        }
        let (tx, ty) = to;
        self.frame(Some(&move |i| {
            i.pointer = Some((tx, ty));
            i.released = true;
            i.down = false;
        }));
        self.pump(2);
    }

    /* ------------------------- pixel probes -------------------------- */

    /// Device-pixel snapshot as `(width, height, &[u32])` — 0xAARRGGBB.
    fn pixels(&self) -> (u32, u32, &[u32]) {
        let snap = self.off.snapshot();
        (snap.width, snap.height, &snap.pixels)
    }

    /// `(r,g,b)` at logical `(x, y)` — SCALE is 1 so device == logical.
    fn rgb(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let (w, _h, px) = self.pixels();
        let v = px[y * w as usize + x];
        (
            ((v >> 16) & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
        )
    }

    /// The splitter bounds give a reliable drag target across themes
    /// and pane surfaces, which can paint colors near the divider tone.
    fn panel_splitter_x(&self) -> Option<f32> {
        self.ctx.accessibility().nodes.iter().find_map(|(_, node)| {
            (node.label() == Some("Resize right panel"))
                .then(|| node.bounds())
                .flatten()
                .map(|rect| rect.x0 as f32)
        })
    }

    fn button(&self, label: &str) -> cpui::accesskit::Rect {
        self.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == cpui::accesskit::Role::Button && node.label() == Some(label))
                .then(|| node.bounds()).flatten()
        }).unwrap_or_else(|| panic!("missing button: {label}"))
    }

    fn click_panel_button(&mut self, label: &str) {
        let add = self.button("Add surface");
        let hide = self.button("Hide panel");
        assert!(add.x1 <= hide.x0 && hide.x1 <= f64::from(WIN_W));
        for bounds in [add, hide] {
            assert_eq!((bounds.x1 - bounds.x0, bounds.y1 - bounds.y0), (24.0, 24.0));
            assert!(bounds.y0 >= 0.0 && bounds.y1 <= 52.0);
        }
        if cfg!(windows) {
            let min = self.button("Minimize");
            let max = self.button("Maximize");
            let close = self.button("Close");
            assert!(hide.x1 <= min.x0 && min.x1 <= max.x0 && max.x1 <= close.x0);
            assert!(close.x1 <= f64::from(WIN_W));
        }
        let target = self.button(label);
        self.click(((target.x0 + target.x1) / 2.0) as f32, ((target.y0 + target.y1) / 2.0) as f32);
    }

}

/// `App` adapter: `ShellView::ui` needs `&mut` on four fields at
/// once, so the test groups them in one view struct.
impl App for ShellApp {
    /// `ui.custom` paint dispatch — mirrors `ProductApp::paint` so
    /// sheet scrims and grain composite exactly like the product
    /// (without it the `SCRIM_TAG` layer is silently skipped).
    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == ui_cpui::grain::SIDEBAR_TAG || tag == ui_cpui::grain::CONTENT_TAG {
            ui_cpui::grain::paint(frame, rect, &[]);
        } else if tag == ui_cpui::components::sheet::SCRIM_TAG {
            let color = cpui::Color::hex(0x000000).alpha(0.60);
            ui_cpui::components::sheet::paint_scrim(frame, rect, color);
        } else {
            self.terminals.paint(tag, frame, rect);
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.shell
            .ui(ui, &mut self.bridge, &mut self.router, &mut self.terminals);
    }
}

/// `HERDR_T3_CONFIG_DIR` → fresh temp dir so `LocalStorage` /
/// `RightPanelStore` persistence never touches the user's profile.
/// Set once per test binary; every rig shares the dir but each test
/// fn gets a fresh `mkdtemp` via [`fresh_rig`].
fn scope_state(rig: &ShellRig) -> ui_cpui::right_panel::PanelScopeState {
    rig.app.shell.panel.store.get(SCOPE)
}

fn panel_is_open(rig: &ShellRig) -> bool {
    scope_state(rig).is_open
}

/// Persisted `LocalStorage` value as f64 — the shell's settle-time
/// commit point for panel/sidebar widths (and the ⌘B open flag).
fn stored_f64(rig: &ShellRig, key: &str) -> Option<f64> {
    rig.app.shell.panel.store.storage().get_json(key)?.as_f64()
}

fn stored_bool(rig: &ShellRig, key: &str) -> Option<bool> {
    rig.app.shell.panel.store.storage().get_json(key)?.as_bool()
}

/// Find the painted dock divider near the measured splitter, not the splitter
/// hit target itself. Use the same search after hiding, when AX is unavailable.
fn painted_panel_divider(rig: &ShellRig, splitter_x: usize) -> Option<usize> {
    (splitter_x.saturating_sub(8).max(1)..=(splitter_x + 8).min(WIN_W as usize - 2))
        .find(|&x| {
            let divider = rig.rgb(x, 2);
            (2..=70).all(|y| {
                rig.rgb(x, y) == divider
                    && rig.rgb(x - 1, y) != divider
                    && rig.rgb(x + 1, y) != divider
            })
        })
}

fn assert_panel_header_has_no_bottom_rule(rig: &ShellRig) {
    let edge = WIN_W as usize - 1;
    assert_eq!(rig.rgb(edge, 52), rig.rgb(edge, 51));
    assert_eq!(rig.rgb(edge, 52), rig.rgb(edge, 53));
}

/* ------------------------------ scenarios ---------------------------- */

/// Dock open via the production `open_surface` drain (the same
/// hand-off the palette action and ⋯ menu items take), then "Hide
/// panel" click closes, then reopen — all through real frames.
#[test]
fn panel_dock_open_hide_reopen() {
    let mut rig = ShellRig::new();
    rig.pump(8);

    // Open: record the pending surface exactly like a menu/palette
    // item does; the shell drains it into the scope store.
    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines {
            id: "machines".into(),
        });
    rig.pump(4);
    let st = scope_state(&rig);
    assert!(st.is_open, "panel did not open after surface drain");
    assert!(
        st.surfaces.iter().any(|s| s.kind() == "machines"),
        "machines surface missing: {:?}",
        st.surfaces.iter().map(|s| s.kind()).collect::<Vec<_>>()
    );

    let splitter_x = rig.panel_splitter_x().expect("panel splitter missing").round() as usize;
    let divider = painted_panel_divider(&rig, splitter_x).expect("panel divider missing");
    assert!(
        (630..=690).contains(&divider),
        "panel divider at x={divider}, expected ~660"
    );
    assert_panel_header_has_no_bottom_rule(&rig);

    rig.click_panel_button("Hide panel");
    assert!(!panel_is_open(&rig), "Hide panel click did not close");
    assert!(
        painted_panel_divider(&rig, splitter_x).is_none(),
        "panel divider survived close"
    );

    // Reopen from workspace chrome without discarding the docked surface.
    let tree = rig.ctx.accessibility();
    let button = tree.nodes.iter().find_map(|(_, node)| {
        (node.label() == Some("Toggle right panel"))
            .then(|| node.bounds())
            .flatten()
    }).expect("right panel toggle");
    rig.click(((button.x0 + button.x1) / 2.0) as f32, ((button.y0 + button.y1) / 2.0) as f32);
    assert!(panel_is_open(&rig), "panel did not reopen");
    assert_eq!(scope_state(&rig).surfaces.len(), 1);
    assert_eq!(painted_panel_divider(&rig, splitter_x), Some(divider));
    assert_panel_header_has_no_bottom_rule(&rig);
}

/// "+" add-menu opens on click and light-dismisses on an outside
/// press — detected by the painted popup region, not internal state.
#[test]
fn panel_add_menu_open_and_dismiss() {
    let mut rig = ShellRig::new();
    rig.pump(8);
    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines {
            id: "machines".into(),
        });
    rig.pump(4);
    assert!(panel_is_open(&rig));

    let launcher = rig.button("Add surface");
    let before_pixels = rig.off.snapshot().pixels.clone();
    rig.click_panel_button("Add surface");
    let menu = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
        (node.role() == cpui::accesskit::Role::Menu && node.label() == Some("Add surface"))
            .then(|| node.bounds()).flatten()
    }).expect("real add-surface menu bounds");
    assert_eq!(menu.x1 - menu.x0, 180.0, "Pen akjEC has a 180 px popup");
    assert_eq!(menu.x0, launcher.x0, "the popup starts at the launcher");
    assert_eq!(menu.y0, launcher.y1 + 6.0, "the popup sits below the launcher");
    let (w, h, pixels) = rig.pixels();
    assert!(menu.x0 >= 0.0 && menu.x1 <= f64::from(w));
    assert!(menu.y0 >= 0.0 && menu.y1 <= f64::from(h));
    let probe = |pixels: &[u32]| -> usize {
        let xs = menu.x0.ceil() as usize..menu.x1.ceil() as usize;
        let ys = menu.y0.ceil() as usize..menu.y1.min(menu.y0 + 240.0).ceil() as usize;
        ys.map(|y| {
            let row = y * w as usize;
            pixels[row + xs.start..row + xs.end].iter().filter(|&&pixel| {
                let [_, r, g, b] = pixel.to_be_bytes();
                u32::from(r) + u32::from(g) + u32::from(b) > 240
            }).count()
        }).sum()
    };
    let before = probe(&before_pixels);
    let during = probe(pixels);
    assert!(
        during > before + 200,
        "add-surface menu did not paint (lit {before} -> {during})"
    );
    let x = menu.x0.round() as usize;
    let y = (menu.y0 + 18.0).round() as usize;
    let stroke = ui_cpui::tokens::tokens(true).overlay_border;
    for (edge, background) in [(x - 1, x - 3), (x, x + 3)] {
        let under = f32::from(rig.rgb(background, y).0);
        let expected = under + (stroke.r * 255.0 - under) * stroke.a / 2.0;
        let actual = f32::from(rig.rgb(edge, y).0);
        assert!((actual - expected).abs() <= 3.0,
            "add-surface stroke at ({edge}, {y}), menu {menu:?}: expected {expected}, got {actual}");
    }
    if let Some(dir) = std::env::var_os("HOXAY_PALETTE_EVIDENCE_DIR") {
        let snapshot = rig.off.snapshot();
        let left = x.saturating_sub(36) as u32;
        let top = (menu.y0.round() as u32).saturating_sub(20);
        let right = (menu.x1.ceil() as u32 + 36).min(snapshot.width);
        let bottom = (menu.y1.ceil() as u32 + 46).min(snapshot.height);
        let image = image::RgbaImage::from_fn(right - left, bottom - top, |dx, dy| {
            let [a, r, g, b] = snapshot.pixels[((top + dy) * snapshot.width + left + dx) as usize].to_be_bytes();
            image::Rgba([r, g, b, a])
        });
        image.save(std::path::Path::new(&dir).join("dark-1x-add-surface.png"))
            .expect("save add-surface capture");
    }
    // Outside press on the canvas dismisses (canonical light-dismiss).
    rig.click(500.0, 400.0);
    let after = probe(rig.pixels().2);
    assert!(
        after < during,
        "outside press did not dismiss the menu (lit {during} -> {after})"
    );
    assert!(panel_is_open(&rig), "dismiss closed the panel itself");

    rig.click_panel_button("Add surface");
    let worktrees = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
        (node.role() == cpui::accesskit::Role::MenuItem && node.label() == Some("Worktrees"))
            .then(|| node.bounds()).flatten()
    }).expect("Worktrees item");
    rig.click(((worktrees.x0 + worktrees.x1) / 2.0) as f32,
        ((worktrees.y0 + worktrees.y1) / 2.0) as f32);
    assert_eq!(scope_state(&rig).surfaces.iter().filter(|surface| surface.kind() == "worktrees").count(), 1);
    assert!(!rig.ctx.accessibility().nodes.iter().any(|(_, node)| node.role() == cpui::accesskit::Role::Menu));

    rig.click_panel_button("Add surface");
    rig.frame(Some(&|input| {
        input.pointer = None;
        input.keys.push(cpui::Key::Up);
    }));
    let tree = rig.ctx.accessibility();
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus && node.role() == cpui::accesskit::Role::MenuItem
            && node.label() == Some("Settings…")
    }), "Up from the trigger reaches the Pen Settings action");
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Escape)));
    rig.pump(2);
    let tree = rig.ctx.accessibility();
    assert!(!tree.nodes.iter().any(|(_, node)| node.role() == cpui::accesskit::Role::Menu));
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus && node.role() == cpui::accesskit::Role::Button
            && node.label() == Some("Add surface")
    }), "Escape restores focus to the launcher");
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Enter)));
    rig.pump(2);
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Up)));
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Enter)));
    rig.pump(2);
    assert!(matches!(rig.app.router.route(), ui_cpui::router::ShellRoute::Settings { section: None }));
}

#[test]
fn short_add_surface_menu_reveals_keyboard_selection() {
    let fonts = ui_cpui::tokens::product_fonts();
    let mut rig = ShellRig::with_fonts(SCALE, fonts.clone());
    rig.off = Offscreen::with_fonts(WIN_W, 360.0, SCALE, &fonts).unwrap();
    let snapshot = rig.app.bridge.snapshots.get_mut(ui_cpui::bridge_host::LOCAL_MACHINE).unwrap();
    snapshot.focused_pane_id = None;
    snapshot.panes = Some(Vec::new());
    snapshot.layouts = Some(Vec::new());
    rig.pump(8);
    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines { id: "machines".into() });
    rig.pump(4);
    let splitter_x = rig.panel_splitter_x().expect("panel splitter missing").round() as usize;
    let divider = painted_panel_divider(&rig, splitter_x).expect("panel divider missing");
    assert_panel_header_has_no_bottom_rule(&rig);
    rig.click_panel_button("Hide panel");
    assert!(!panel_is_open(&rig));
    assert!(painted_panel_divider(&rig, splitter_x).is_none());
    let toggle = rig.button("Toggle right panel");
    rig.click(((toggle.x0 + toggle.x1) / 2.0) as f32, ((toggle.y0 + toggle.y1) / 2.0) as f32);
    assert!(panel_is_open(&rig));
    assert_eq!(painted_panel_divider(&rig, splitter_x), Some(divider));
    assert_panel_header_has_no_bottom_rule(&rig);
    rig.click_panel_button("Add surface");
    let tree = rig.ctx.accessibility();
    let menu = tree.nodes.iter().find_map(|(_, node)| {
        (node.role() == cpui::accesskit::Role::Menu && node.label() == Some("Add surface"))
            .then(|| node.bounds()).flatten()
    }).expect("add-surface menu fits the short window");
    assert!(menu.y0 >= 0.0 && menu.y1 <= 360.0);
    for label in ["Source Control", "Agent details"] {
        assert!(tree.nodes.iter().any(|(_, node)| {
            node.role() == cpui::accesskit::Role::MenuItem && node.label() == Some(label)
                && node.is_disabled()
        }), "{label} is disabled without a pane");
    }
    rig.frame(Some(&|input| {
        input.pointer = None;
        input.keys.push(cpui::Key::Down);
    }));
    let tree = rig.ctx.accessibility();
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus && node.label() == Some("Worktrees")
    }), "keyboard selection skips the disabled pane actions");
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Up)));
    rig.pump(3);
    let tree = rig.ctx.accessibility();
    let settings = tree.nodes.iter().find_map(|(id, node)| {
        (*id == tree.focus && node.label() == Some("Settings…")).then(|| node.bounds()).flatten()
    }).expect("Settings is focused");
    assert!(settings.y0 >= menu.y0 && settings.y1 <= menu.y1, "selection scrolls into view");
    let mut light = cpui_theme(false);
    light.motion = 0.0;
    rig.ctx.set_theme(light);
    rig.pump(2);
    let tree = rig.ctx.accessibility();
    assert!(tree.nodes.iter().any(|(id, node)| {
        *id == tree.focus && node.label() == Some("Settings…")
    }), "an open menu retains its selection across appearance changes");
    let (r, g, b) = rig.rgb((settings.x1 - 20.0) as usize, ((settings.y0 + settings.y1) / 2.0) as usize);
    assert!(r > 230 && g > 230 && b > 230, "the selected row uses the light material");
    if let Some(dir) = std::env::var_os("HOXAY_PALETTE_EVIDENCE_DIR") {
        let frame = rig.off.snapshot();
        let x0 = (menu.x0 as u32).saturating_sub(36);
        let x1 = (menu.x1.ceil() as u32 + 36).min(frame.width);
        image::RgbaImage::from_fn(x1 - x0, frame.height, |x, y| {
            let [a, r, g, b] = frame.pixels[(y * frame.width + x0 + x) as usize].to_be_bytes();
            image::Rgba([r, g, b, a])
        }).save(std::path::Path::new(&dir).join("light-1x-short-add-surface.png"))
            .expect("save short light Add Surface");
    }
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Enter)));
    rig.pump(2);
    assert!(matches!(rig.app.router.route(), ui_cpui::router::ShellRoute::Settings { section: None }));
}

/// #1620 — inside `dialog_content` floats, `w_fill`/`h_fill` never see
/// the modal's definite box, so the settings body collapsed to the nav
/// rail's natural height and the section scroll painted nothing. The
/// body is now wrapped in the modal's exact size; this asserts the
/// section page actually paints below its header.
#[test]
fn settings_modal_section_content_fills_the_dialog() {
    let mut rig = ShellRig::with_fonts(SCALE, ui_cpui::tokens::product_fonts());
    rig.pump(8);
    rig.app.router.navigate("#/settings");
    rig.pump(30);
    assert!(matches!(rig.app.router.route(), ui_cpui::router::ShellRoute::Settings { .. }));
    // Modal: w=min(1152, WIN_W-8)=1152 → x 24..1176; nav rail 240 +
    // 1px rule → section page x ~265..1175, header 48px. The General
    // section's controls/labels must paint through the scroll region
    // well below the header.
    let mut lit = 0usize;
    for y in (140..760).step_by(4) {
        for x in (300..1150).step_by(4) {
            let (r, g, b) = rig.rgb(x, y);
            if r.max(g).max(b) > 100 {
                lit += 1;
            }
        }
    }
    assert!(lit > 200, "settings section content did not paint (lit {lit})");
}

#[test]
fn closing_panel_removes_its_add_surface_menu() {
    let mut rig = ShellRig::new();
    rig.pump(8);
    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines { id: "machines".into() });
    rig.pump(4);
    rig.click_panel_button("Add surface");
    assert!(rig.ctx.accessibility().nodes.iter().any(|(_, node)| {
        node.role() == cpui::accesskit::Role::Menu && node.label() == Some("Add surface")
    }));
    rig.app.shell.panel.store.set_panel_open(SCOPE, false);
    rig.pump(3);
    assert!(!rig.ctx.accessibility().nodes.iter().any(|(_, node)| {
        node.role() == cpui::accesskit::Role::Menu && node.label() == Some("Add surface")
    }), "closing the owning panel removes its popup");
}

/// Panel edge drag resizes within the canonical clamps; the
/// persisted width (`herdr-t3:right-panel-width`, written on pointer
/// release) is the contract value — `min(0.7*win, row-360)` floored,
/// ≥ 360. The painted border column tracks the layout width.
#[test]
fn panel_resize_drag_clamps() {
    let mut rig = ShellRig::new();
    rig.pump(8);
    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines {
            id: "machines".into(),
        });
    rig.pump(4);

    let edge0 = rig.panel_splitter_x().expect("border");
    let stored = |rig: &ShellRig| {
        stored_f64(rig, "herdr-t3:right-panel-width").expect("width not persisted")
    };

    // max_w = min(floor(0.7*1200)=840, floor(944-360)=584) = 584.
    // Drag far left → clamp. NOTE: at the cap the canvas column's
    // min-content (~370px) exceeds the 360px sibling reserve, so the
    // painted panel overflows the window's right edge by ~10px — a
    // recorded #1015 residual; the stored contract width still clamps.
    rig.drag((edge0 + 2.0, 400.0), (500.0, 400.0), 8);
    let w_max = stored(&rig);
    assert!(
        (w_max - 584.0).abs() <= 1.0,
        "max clamp width {w_max}, expected ~584"
    );
    let edge_max = rig
        .panel_splitter_x()
        .expect("border after max drag");
    assert!(edge_max < edge0, "panel did not grow on max drag");

    // Drag far right → min clamp 360.
    rig.drag((edge_max + 2.0, 400.0), (1150.0, 400.0), 10);
    let w_min = stored(&rig);
    assert!(
        (w_min - 360.0).abs() <= 1.0,
        "min clamp width {w_min}, expected ~360"
    );
    let edge_min = rig
        .panel_splitter_x()
        .expect("border after min drag");
    assert!(edge_min > edge_max, "panel did not shrink on min drag");

    // Partial drag lands between clamps: from min, drag left 100px
    // → width ~460.
    rig.drag(
        (edge_min + 2.0, 400.0),
        (edge_min - 98.0, 400.0),
        6,
    );
    let w_mid = stored(&rig);
    assert!(
        (w_mid - 460.0).abs() <= 3.0,
        "mid drag width {w_mid}, expected ~460"
    );
}

/// The SidebarControl toggles the sidebar column; the rail drag resizes it. The
/// persisted `herdr-t3:sidebar-open` flag and the trigger's live
/// disclosure state track the rendered sidebar.
#[test]
fn sidebar_toggle_and_rail_resize() {
    let mut rig = ShellRig::new();
    rig.pump(8);

    let trigger = |rig: &ShellRig| {
        let tree = rig.ctx.accessibility();
        let mut controls = tree.nodes.into_iter().filter(|(_, node)| node.label() == Some("Toggle sidebar"));
        let (_, node) = controls.next().expect("sidebar trigger");
        assert!(controls.next().is_none(), "only the visible trigger can receive input");
        node
    };
    let toggle = |rig: &mut ShellRig| {
        let bounds = trigger(rig).bounds().expect("sidebar trigger bounds");
        rig.click(((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);
        rig.frame(Some(&|input| input.pointer = Some((450.0, 200.0))));
        rig.pump(4);
    };
    let control_patch = |rig: &ShellRig| {
        let bounds = trigger(rig).bounds().expect("sidebar trigger bounds");
        let mut pixels = Vec::new();
        for y in (bounds.y0 as usize + 5)..(bounds.y1 as usize - 5) {
            for x in (bounds.x0 as usize + 5)..(bounds.x1 as usize - 5) {
                pixels.push(rig.rgb(x, y));
            }
        }
        pixels
    };
    let open_patch = control_patch(&rig);
    assert_eq!(trigger(&rig).is_expanded(), Some(true));

    toggle(&mut rig);
    assert_eq!(stored_bool(&rig, "herdr-t3:sidebar-open"), Some(false));
    assert_eq!(trigger(&rig).is_expanded(), Some(false));

    toggle(&mut rig);
    assert_eq!(stored_bool(&rig, "herdr-t3:sidebar-open"), Some(true));
    assert_eq!(trigger(&rig).is_expanded(), Some(true));
    assert_eq!(
        control_patch(&rig),
        open_patch,
        "sidebar reopen did not restore the control glyph"
    );

    // Rail drag: the 16px strip centered on the sidebar's right edge
    // (~x248..264); drag +60 → width ~316, persisted on release.
    rig.drag((256.0, 400.0), (316.0, 400.0), 6);
    let w = stored_f64(&rig, "herdr-t3:sidebar-width").expect("width not persisted");
    assert!(
        (w - 316.0).abs() <= 4.0,
        "rail drag width {w}, expected ~316"
    );
}

/// Functional contract (kFTd7 / #1474): a machine in a hard-down status
/// keeps its held snapshot's workspace rows — rendered as last-known,
/// non-live data — instead of disappearing. Existence, connectivity
/// state and routability must survive offline; the row keeps its
/// last-known status text (Pen `enabled:false` variant) while staying
/// clickable so the stale canvas + Reconnect stays reachable.
#[test]
fn stale_machine_keeps_held_workspace_rows() {
    let mut rig = ShellRig::new();
    rig.app.bridge.machines.push(MachineInfo {
        id: Some("lab".into()),
        label: Some("Lab".into()),
        kind: Some("ssh".into()),
        enabled: Some(true),
        status: Some("offline".into()),
        ..Default::default()
    });
    rig.app.bridge.snapshots.insert(
        "lab".into(),
        SessionSnapshot {
            workspaces: Some(vec![WorkspaceInfo {
                workspace_id: Some("w-lab".into()),
                label: Some("lab-ws".into()),
                ..Default::default()
            }]),
            ..Default::default()
        },
    );
    // A disabled machine is configuration-off, not offline: even with a
    // held snapshot it renders no workspace rows.
    rig.app.bridge.machines.push(MachineInfo {
        id: Some("wsld".into()),
        label: Some("Wsld".into()),
        kind: Some("ssh".into()),
        enabled: Some(false),
        status: Some("disabled".into()),
        ..Default::default()
    });
    rig.app.bridge.snapshots.insert(
        "wsld".into(),
        SessionSnapshot {
            workspaces: Some(vec![WorkspaceInfo {
                workspace_id: Some("w-gone".into()),
                label: Some("gone-ws".into()),
                ..Default::default()
            }]),
            ..Default::default()
        },
    );
    rig.pump(8);

    let tree = rig.ctx.accessibility();
    let labels: Vec<String> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect();
    assert!(
        labels.iter().any(|l| l.contains("lab-ws") && l.contains("Idle")),
        "stale machine's held workspace row missing or lost its last-known status: {labels:?}"
    );
    assert!(
        labels.iter().any(|l| l.contains("ui-a") && l.contains("Idle")),
        "live local workspace row regressed: {labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l.contains("gone-ws")),
        "disabled machine must not render workspace rows: {labels:?}"
    );
}

#[test]
fn windowed_sidebar_header_groups_the_capsule_and_controls() {
    use cpui::accesskit::Role;

    for dark in [true, false] {
        for scale in [1.0, 2.0] {
            let mut rig = ShellRig::with_fonts(scale, ui_cpui::tokens::product_fonts());
            rig.ctx.set_theme(cpui_theme(dark));
            rig.pump(3);
            let tree = rig.ctx.accessibility();
            let bounds = |label| tree.nodes.iter().find_map(|(_, node)| {
                (node.role() == Role::Button && node.label() == Some(label)).then(|| node.bounds()).flatten()
            }).expect("visible header control");
            let brand = bounds("hoxay home");
            let toggle = bounds("Toggle sidebar");
            let back = bounds("Navigate back");
            let forward = bounds("Navigate forward");
            let wordmark_x = if cfg!(target_os = "macos") { 78.0 } else { 20.0 };
            assert!((brand.x0 - wordmark_x).abs() <= 1.0, "wordmark inset: {brand:?}");
            assert!(((toggle.x0 - brand.x1) - 18.0).abs() <= 1.0, "capsule padding plus header gap: {brand:?}, {toggle:?}");
            assert!(((back.x0 - toggle.x1) - 6.0).abs() <= 1.0, "history gap: {toggle:?}, {back:?}");
            assert!(((forward.x0 - back.x1) - 6.0).abs() <= 1.0, "history gap: {back:?}, {forward:?}");
            assert_eq!(toggle.x1 - toggle.x0, if cfg!(windows) { 24.0 } else { 28.0 });
            let capsule_center = ((8.0 + brand.x1 + 12.0) / 2.0) as usize;
            let sample = |x, y| rig.rgb((x as f32 * scale) as usize, (y as f32 * scale) as usize);
            let center_y = (PRODUCT_TOPBAR_HEIGHT / 2.0) as usize;
            assert_ne!(sample(capsule_center, center_y - 11), sample(capsule_center, center_y + 11), "raised gradient");
            if let Some(dir) = std::env::var_os("HOXAY_HEADER_EVIDENCE_DIR") {
                let (w, _, pixels) = rig.pixels();
                let image = image::RgbaImage::from_fn((256.0 * scale) as u32, (PRODUCT_TOPBAR_HEIGHT * scale) as u32, |x, y| {
                    let [a, r, g, b] = pixels[(y * w + x) as usize].to_be_bytes();
                    image::Rgba([r, g, b, a])
                });
                let mode = if dark { "dark" } else { "light" };
                image.save(std::path::Path::new(&dir).join(format!("{mode}-{scale}x.png")))
                    .expect("write header crop");
            }
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn fullscreen_sidebar_header_reveals_in_place_and_restores_after_exit() {
    for dark in [true, false] {
        for scale in [1.0, 2.0] {
            let mut rig = ShellRig::with_fonts(scale, ui_cpui::tokens::product_fonts());
            let mut theme = cpui_theme(dark);
            theme.motion = 0.0;
            rig.ctx.set_theme(theme);
            rig.app.router.navigate("#/w/w1");
            rig.pump(4);
            let control = |rig: &ShellRig, label: &str| {
                rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
                    (node.label() == Some(label)).then(|| node.bounds()).flatten()
                })
            };
            let search_top = |rig: &ShellRig| {
                rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
                    (node.placeholder() == Some("Search")).then(|| node.bounds()).flatten()
                }).expect("search field remains reachable").y0
            };
            let save = |rig: &ShellRig, state: &str| {
                if let Some(dir) = std::env::var_os("HOXAY_FULLSCREEN_EVIDENCE_DIR") {
                    let (w, _, pixels) = rig.pixels();
                    let crop = image::RgbaImage::from_fn((256.0 * scale) as u32, (112.0 * scale) as u32, |x, y| {
                        let [a, r, g, b] = pixels[(y * w + x) as usize].to_be_bytes();
                        image::Rgba([r, g, b, a])
                    });
                    let mode = if dark { "dark" } else { "light" };
                    crop.save(std::path::Path::new(&dir).join(format!("{mode}-{scale}x-{state}.png")))
                        .expect("write fullscreen crop");
                }
            };
            let windowed_top = search_top(&rig);
            assert!(control(&rig, "Toggle sidebar").is_some());
            save(&rig, "windowed");
            rig.ctx.set_window_fullscreen(true);
            rig.pump(3);
            assert!(control(&rig, "Toggle sidebar").is_none());
            assert_eq!(windowed_top - search_top(&rig), f64::from(PRODUCT_TOPBAR_HEIGHT));
            save(&rig, "hidden");

            if cfg!(windows) {
                rig.frame(Some(&|input| input.pointer = Some((WIN_W - 20.0, 20.0))));
                rig.pump(2);
                assert!(control(&rig, "Close").is_none(), "enter through the sidebar");
            }
            rig.frame(Some(&|input| input.pointer = Some((20.0, 24.0))));
            rig.pump(2);
            assert!(control(&rig, "Toggle sidebar").is_some());
            assert_eq!(search_top(&rig), windowed_top);
            save(&rig, "hover");
            let forward_disabled = |rig: &ShellRig| {
                rig.ctx.accessibility().nodes.into_iter()
                    .find(|(_, node)| node.label() == Some("Navigate forward"))
                    .expect("forward history control").1.is_disabled()
            };
            assert!(forward_disabled(&rig));
            let forward = control(&rig, "Navigate forward").expect("disabled history control");
            let sample_forward = |rig: &ShellRig| {
                let x = ((forward.x0 + forward.x1) / 2.0) as f32;
                let y = forward.y0 as f32 + 0.5;
                rig.rgb((x * scale) as usize, (y * scale) as usize).0
            };
            let disabled_fill = sample_forward(&rig);
            let back = control(&rig, "Navigate back").expect("enabled history control");
            rig.click(((back.x0 + back.x1) / 2.0) as f32, ((back.y0 + back.y1) / 2.0) as f32);
            assert_eq!(rig.app.router.current_hash(), "#/");
            assert!(!forward_disabled(&rig));
            assert_ne!(sample_forward(&rig), disabled_fill, "forward capsule opacity after navigating back");
            save(&rig, "after-back");
            if cfg!(windows) {
                rig.frame(Some(&|input| input.pointer = Some((WIN_W - 20.0, 20.0))));
                rig.pump(2);
                let close = control(&rig, "Close").expect("caption remains reachable across the top row");
                assert_eq!(close.x1, f64::from(WIN_W));
                assert_eq!((close.x1 - close.x0, close.y1 - close.y0), (46.0, 32.0));
                assert!(control(&rig, "Restore").is_some());
            }
            rig.frame(Some(&|input| input.pointer = Some((20.0, PRODUCT_TOPBAR_HEIGHT + 8.0))));
            rig.pump(2);
            assert!(control(&rig, "Toggle sidebar").is_none());
            assert_eq!(windowed_top - search_top(&rig), f64::from(PRODUCT_TOPBAR_HEIGHT));
            rig.ctx.set_window_fullscreen(false);
            rig.pump(3);
            assert!(control(&rig, "Toggle sidebar").is_some());
            assert_eq!(search_top(&rig), windowed_top);
        }
    }
}

#[test]
fn hover_region_redraws_when_crossed_without_an_interactive_widget() {
    #[derive(Default)]
    struct Region(bool);
    impl App for Region {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0 = ui.pointer_in_region(Rect::new(0.0, 0.0, 160.0, PRODUCT_TOPBAR_HEIGHT));
        }
    }
    let mut ctx = Context::new(cpui_theme(true));
    let mut off = Offscreen::with_fonts(200.0, 100.0, 1.0, &cpui::FontSet::default()).unwrap();
    let mut app = Region::default();
    ctx.frame(&mut off, &mut app);
    assert!(!app.0);
    ctx.inject_input(|input| input.pointer = Some((20.0, 24.0)));
    assert!(ctx.hover_changed());
    ctx.frame(&mut off, &mut app);
    assert!(app.0);
    ctx.inject_input(|input| input.pointer = Some((40.0, 30.0)));
    assert!(!ctx.hover_changed());
    ctx.inject_input(|input| input.pointer = None);
    assert!(ctx.hover_changed());
    ctx.frame(&mut off, &mut app);
    assert!(!app.0);
}

/// Window resize across `NARROW_PANEL_QUERY` (980px): docked panel →
/// scrim + right-edge `Sheet`; growing back restores the dock.
#[test]
fn window_resize_narrow_sheet_transition() {
    let mut rig = ShellRig::new();
    rig.pump(8);
    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines {
            id: "machines".into(),
        });
    rig.pump(4);
    assert!(panel_is_open(&rig));
    let edge0 = rig.panel_splitter_x().expect("docked border");

    // Scrim probe: the brightest lit pixel in the canvas region — the
    // `bg-background/60` scrim must dim whatever is underneath (the
    // docked canvas is mostly #000, so a fixed probe point can be
    // legitimately unchanged).
    // Probe the workspace header strip — lit text/buttons the
    // full-window scrim must dim (the canvas itself is #000 in this
    // fixture, so a canvas probe can legitimately stay black).
    let brightest = |rig: &ShellRig| -> ((usize, usize), (u8, u8, u8), u32) {
        let mut best = ((0usize, 0usize), (0u8, 0u8, 0u8), 0u32);
        for y in (8..48).step_by(2) {
            for x in (300..500).step_by(2) {
                let c = rig.rgb(x, y);
                let sum = c.0 as u32 + c.1 as u32 + c.2 as u32;
                if sum > best.2 {
                    best = ((x, y), c, sum);
                }
            }
        }
        best
    };
    let (_probe_pos, _probe_rgb, probe_sum) = brightest(&rig);
    assert!(probe_sum > 100, "no lit header pixel to probe");

    // Shrink below 980 → narrow sheet.
    rig.off = Offscreen::with_fonts(900.0, WIN_H, SCALE, &cpui::FontSet::default())
        .expect("offscreen resize");
    rig.pump(30);
    // Header relayouts at 900px so the brightest pixel moves — the
    // scrim contract is that the brightest lit pixel dims overall.
    let (_pos2, _rgb2, sum2) = brightest(&rig);
    assert!(
        sum2 * 10 < probe_sum * 7,
        "narrow scrim did not dim the header ({probe_sum} -> {sum2})"
    );
    // Sheet paints `bg-popover` at the right edge — brighter than the
    // #000 docked background. At 900px the sheet is ~378px wide.
    let sheet_px = rig.rgb(880, 400);
    assert!(
        sheet_px.0 + sheet_px.1 + sheet_px.2 > 25,
        "sheet surface not painted at right edge: {sheet_px:?}"
    );
    // Store state is untouched by the mode switch (canonical keeps
    // `isOpen` + surfaces; only the chrome changes).
    assert!(panel_is_open(&rig), "narrow mode closed the panel store");

    // Grow back → docked border returns at ~540 width (900→1200 regrow
    // restores the stored width per `clampedWidth` parity).
    rig.off = Offscreen::with_fonts(WIN_W, WIN_H, SCALE, &cpui::FontSet::default())
        .expect("offscreen regrow");
    rig.pump(30);
    let edge1 = rig
        .panel_splitter_x()
        .expect("docked border after regrow");
    assert_eq!(
        edge0, edge1,
        "panel edge did not restore after regrow ({edge0} -> {edge1})"
    );
    let (_, _, sum3) = brightest(&rig);
    assert!(
        (sum3 as i64 - probe_sum as i64).abs() <= 30,
        "header did not restore after regrow ({probe_sum} -> {sum3})"
    );
}

/// The collapsed shelves reserve header space only. Attention's agent row
/// must fit between its header and the next row, even with several shelves.
#[test]
fn attention_row_stays_above_the_next_shelf() {
    let mut rig = ShellRig::new();
    let snapshot = rig.app.bridge.snapshots.get_mut("local").expect("fixture");
    snapshot.agents = Some(
        ["blocked", "done", "working", "idle"]
            .into_iter()
            .enumerate()
            .map(|(i, status)| AgentInfo {
                agent: Some("claude".into()),
                name: Some(format!("{status}-agent")),
                pane_id: Some(format!("agent-pane-{i}")),
                workspace_id: Some("w1".into()),
                tab_id: Some("t1".into()),
                agent_status: Some(status.into()),
                ..Default::default()
            })
            .collect(),
    );
    rig.pump(8);
    let tree = rig.ctx.accessibility();
    let bounds = |prefix: &str| {
        tree.nodes
            .iter()
            .find_map(|(_, node)| {
                node.label()
                    .filter(|label| label.starts_with(prefix))
                    .and_then(|_| node.bounds())
            })
            .unwrap_or_else(|| panic!("missing layout bounds for {prefix}"))
    };
    let heading = bounds("Attention, 1");
    let blocked = bounds("blocked-agent");
    let done = bounds("Done, 1");
    assert_eq!(blocked.y1 - blocked.y0, 28.0);
    assert!(
        blocked.y0 >= heading.y1 && blocked.y1 <= done.y0,
        "blocked row must fit before the next header: {blocked:?}, {done:?}"
    );
    let idle = bounds("Idle, 1");
    let sample_x = heading.x0 as usize + 2;
    let top = rig.rgb(sample_x, heading.y0 as usize + 1);
    let bottom = rig.rgb(sample_x, idle.y1 as usize + 3);
    assert!(heading.x0 >= 16.0);
    assert!(top.0 > bottom.0, "dock gradient: top {top:?}, bottom {bottom:?}");

    // The header owns its full hit target even when the summary is hidden.
    rig.click(heading.x1 as f32 - 29.0, (heading.y0 + heading.y1) as f32 / 2.0);
    // The collapse animates over `theme.motion` (~0.12s, issue #1549):
    // rows keep rendering — at a shrinking height — until the eased
    // `open` fraction settles at 0. Drive virtual frame time so the
    // transition completes inside the pump instead of waiting on real
    // elapsed time.
    let now = std::cell::Cell::new(std::time::Instant::now());
    for _ in 0..15 {
        now.set(now.get() + std::time::Duration::from_millis(16));
        rig.ctx.inject_input(|input| input.time = Some(now.get()));
        rig.frame(None);
    }
    assert!(!rig.ctx.accessibility().nodes.iter().any(|(_, node)| {
        node.label().is_some_and(|label| label.starts_with("blocked-agent"))
    }));
}

#[test]
fn shelf_header_is_keyboard_operable() {
    let mut rig = ShellRig::new();
    rig.app.bridge.snapshots.get_mut("local").unwrap().agents = Some(vec![AgentInfo {
        agent: Some("claude".into()),
        name: Some("blocked-agent".into()),
        pane_id: Some("agent-pane".into()),
        workspace_id: Some("w1".into()),
        tab_id: Some("t1".into()),
        agent_status: Some("blocked".into()),
        ..Default::default()
    }]);
    rig.pump(8);
    let focused_header = |rig: &ShellRig| {
        let tree = rig.ctx.accessibility();
        tree.nodes.iter().any(|(id, node)| {
            *id == tree.focus && node.label() == Some("Attention, 1")
        })
    };
    for _ in 0..80 {
        if focused_header(&rig) { break; }
        rig.frame(Some(&|input| input.keys.push(cpui::Key::Tab)));
    }
    assert!(focused_header(&rig), "Tab must reach the shelf header");
    let expanded = |rig: &ShellRig| rig.ctx.accessibility().nodes.iter().find_map(|(_, node)| {
        (node.label() == Some("Attention, 1")).then(|| node.is_expanded()).flatten()
    });
    assert_eq!(expanded(&rig), Some(true));
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Enter)));
    rig.pump(2);
    assert_eq!(expanded(&rig), Some(false), "Enter collapses the shelf");
    assert!(focused_header(&rig), "collapse retains keyboard focus");
    rig.frame(Some(&|input| input.keys.push(cpui::Key::Space)));
    rig.pump(2);
    assert_eq!(expanded(&rig), Some(true), "Space expands the shelf");
    assert!(focused_header(&rig), "expansion retains keyboard focus");
}

#[test]
fn shelf_disclosure_draws_summary_only_when_collapsed() {
    let evidence_dir = std::env::var_os("HOXAY_CPUI_SHELF_EVIDENCE_DIR");
    for dark in [true, false] {
        let mut rig = ShellRig::new();
        rig.ctx.set_theme(cpui_theme(dark));
        let snapshot = rig.app.bridge.snapshots.get_mut("local").expect("fixture");
        snapshot.agents = Some(
            [("claude", "blocked"), ("codex", "working"), ("claude", "working")]
                .into_iter()
                .enumerate()
                .map(|(i, (kind, status))| AgentInfo {
                    agent: Some(kind.into()),
                    name: Some(format!("{status}-agent-{i}")),
                    pane_id: Some(format!("agent-pane-{i}")),
                    workspace_id: Some("w1".into()),
                    tab_id: Some("t1".into()),
                    agent_status: Some(status.into()),
                    ..Default::default()
                })
                .collect(),
        );
        rig.pump(8);

        for (label, states) in [
            ("Attention, 1", [false, true, false]),
            ("Working, 2", [true, false, true]),
        ] {
            for (step, collapsed) in states.into_iter().enumerate() {
                let tree = rig.ctx.accessibility();
                let header = tree.nodes.iter().find_map(|(_, node)| {
                    (node.label() == Some(label)).then_some(node)
                }).expect("shelf header with accessible agent count");
                let bounds = header.bounds().expect("shelf header bounds");
                assert_eq!(bounds.y1 - bounds.y0, 32.0);
                let right = bounds.x1 as usize;
                let top = bounds.y0 as usize;
                for (name, start, end) in [("marks", 62, 21), ("count", 17, 8)] {
                    let painted = (top + 7..top + 25).any(|y| {
                        let background = rig.rgb(right - 75, y);
                        (right - start..right - end).any(|x| rig.rgb(x, y) != background)
                    });
                    assert_eq!(
                        painted, collapsed,
                        "{label}, dark={dark}, collapsed={collapsed}: unexpected {name} visibility"
                    );
                }
                if let Some(dir) = &evidence_dir {
                    let left = bounds.x0 as usize;
                    let mut crop = image::RgbImage::new((right - left) as u32, 32);
                    for (x, y, pixel) in crop.enumerate_pixels_mut() {
                        let (r, g, b) = rig.rgb(left + x as usize, top + y as usize);
                        *pixel = image::Rgb([r, g, b]);
                    }
                    let section = label.split(',').next().unwrap();
                    let theme = if dark { "dark" } else { "light" };
                    crop.save(std::path::Path::new(dir).join(format!("{theme}-{section}-{step}.png")))
                        .expect("write shelf crop");
                }
                assert_eq!(header.is_expanded(), Some(!collapsed));
                if step + 1 < states.len() {
                    rig.click(right as f32 - 29.0, top as f32 + 16.0);
                }
            }
        }
    }
}

#[test]
fn searching_hides_agents_dock_and_restores_it_on_clear() {
    for (dark, scale) in [(true, 1.0), (true, 2.0), (false, 1.0), (false, 2.0)] {
        let mut rig = ShellRig::with_fonts(scale, ui_cpui::tokens::product_fonts());
        rig.ctx.set_theme(cpui_theme(dark));
        rig.app.bridge.snapshots.get_mut("local").unwrap().agents = Some(vec![AgentInfo {
            agent: Some("claude".into()), name: Some("blocked-agent".into()),
            pane_id: Some("agent-pane".into()), workspace_id: Some("w1".into()),
            tab_id: Some("t1".into()), agent_status: Some("blocked".into()),
            ..Default::default()
        }]);
        rig.pump(30);
        let shelf = |rig: &ShellRig| rig.ctx.accessibility().nodes.iter()
            .any(|(_, node)| node.label() == Some("Attention, 1"));
        assert!(shelf(&rig), "the fixture starts with a visible agent shelf");
        let header = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.label() == Some("Attention, 1")).then(|| node.bounds()).flatten()
        }).expect("shelf header bounds");
        if dark {
            rig.click((header.x0 + 20.0) as f32, ((header.y0 + header.y1) / 2.0) as f32);
        }
        let expanded = |rig: &ShellRig| rig.ctx.accessibility().nodes.iter().find_map(|(_, node)| {
            (node.label() == Some("Attention, 1")).then(|| node.is_expanded()).flatten()
        });
        let initial_expanded = expanded(&rig);
        assert_eq!(initial_expanded, Some(!dark));
        let header = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.label() == Some("Attention, 1")).then(|| node.bounds()).flatten()
        }).expect("settled shelf header bounds");
        let before = rig.off.snapshot().pixels.to_vec();
        let save = |rig: &ShellRig, state: &str| {
            if let Some(dir) = std::env::var_os("HOXAY_SEARCH_DOCK_EVIDENCE_DIR") {
                let snapshot = rig.off.snapshot();
                let image = image::RgbaImage::from_fn(snapshot.width, snapshot.height, |x, y| {
                    let [a, r, g, b] = snapshot.pixels[(y * snapshot.width + x) as usize].to_be_bytes();
                    image::Rgba([r, g, b, a])
                });
                image.save(std::path::Path::new(&dir).join(format!("{}-{}x-{state}.png", if dark { "dark" } else { "light" }, scale as u8)))
                    .expect("save search and dock evidence");
            }
        };
        save(&rig, "before");
        let search = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
            (node.role() == cpui::accesskit::Role::TextInput && node.placeholder() == Some("Search"))
                .then(|| node.bounds()).flatten()
        }).expect("sidebar search");
        rig.click((search.x0 + 12.0) as f32, ((search.y0 + search.y1) / 2.0) as f32);
        rig.frame(Some(&|input| input.text.push_str("ui-a")));
        rig.pump(3);
        assert!(rig.ctx.accessibility().nodes.iter().any(|(_, node)| {
            node.role() == cpui::accesskit::Role::TextInput && node.value() == Some("ui-a")
        }), "the query must reach the real search input");
        assert!(!shelf(&rig), "search must hide the entire agent dock");
        let snapshot = rig.off.snapshot();
        let mut changed = 0;
        for y in (header.y0 * f64::from(scale)) as usize..(header.y1 * f64::from(scale)) as usize {
            for x in (header.x0 * f64::from(scale)) as usize..(header.x1 * f64::from(scale)) as usize {
                let index = y * snapshot.width as usize + x;
                changed += usize::from(before[index] != snapshot.pixels[index]);
            }
        }
        assert!(changed > (1000.0 * scale * scale) as usize,
            "the old dock area must actually repaint (scale {scale}, changed {changed} pixels)");
        save(&rig, "search");
        assert!(!rig.ctx.accessibility().nodes.iter().any(|(_, node)| {
            node.label().is_some_and(|label| label.starts_with("blocked-agent"))
        }), "hidden dock rows must not remain accessible");
        rig.frame(Some(&|input| input.keys.push(cpui::Key::Escape)));
        rig.pump(3);
        assert!(shelf(&rig), "clearing search restores the dock");
        assert_eq!(expanded(&rig), initial_expanded, "clearing search preserves disclosure state");
        save(&rig, "restored");
        rig.frame(Some(&|input| input.text.push_str("   ")));
        rig.pump(2);
        assert!(shelf(&rig), "a whitespace-only query does not hide the dock");
        rig.frame(Some(&|input| input.keys.push(cpui::Key::Escape)));
        rig.frame(Some(&|input| input.text.push_str("no-such-workspace")));
        rig.pump(2);
        assert!(!shelf(&rig), "a query with no matches still hides the dock");
        rig.frame(Some(&|input| input.keys.push(cpui::Key::Escape)));
        rig.pump(2);
        assert_eq!(expanded(&rig), initial_expanded, "no-match search preserves disclosure state");
    }
}

#[test]
fn light_sidebar_keeps_its_surface_color() {
    let mut rig = ShellRig::new();
    rig.ctx.set_theme(cpui_theme(false));
    rig.pump(8);
    let color = rig.rgb(40, 400);
    assert_eq!(color, (250, 250, 250), "light sidebar surface");
}

#[test]
fn search_focus_adds_a_halo_outside_the_field_until_focus_leaves() {
    use cpui::accesskit::Role;

    for dark in [true, false] {
        for scale in [1.0, 2.0] {
            let mut rig = ShellRig::with_fonts(scale, ui_cpui::tokens::product_fonts());
            let mut theme = cpui_theme(dark);
            theme.motion = 0.0;
            rig.ctx.set_theme(theme);
            rig.pump(3);
            let (id, search) = rig.ctx.accessibility().nodes.into_iter()
                .find(|(_, node)| node.role() == Role::TextInput && node.placeholder() == Some("Search"))
                .expect("sidebar search input");
            let bounds = search.bounds().expect("search input bounds");
            let (x, y) = (bounds.x0 as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32);
            let center = ((bounds.x0 + bounds.x1) / 2.0) as f32;
            let top = PRODUCT_TOPBAR_HEIGHT + 8.0;
            let luma = |rig: &ShellRig, distance: f32| {
                let (r, g, b) = rig.rgb((center * scale) as usize, ((top - distance) * scale) as usize);
                i16::from(r) + i16::from(g) + i16::from(b)
            };
            let save = |rig: &ShellRig, state: &str| {
                if let Some(dir) = std::env::var_os("HOXAY_SEARCH_EVIDENCE_DIR") {
                    let (w, _, pixels) = rig.pixels();
                    let crop = image::RgbaImage::from_fn((256.0 * scale) as u32, (48.0 * scale) as u32, |x, y| {
                        let argb = pixels[((y + (PRODUCT_TOPBAR_HEIGHT * scale) as u32) * w + x) as usize];
                        let [a, r, g, b] = argb.to_be_bytes();
                        image::Rgba([r, g, b, a])
                    });
                    let mode = if dark { "dark" } else { "light" };
                    crop.save(std::path::Path::new(&dir).join(format!("{mode}-{scale}x-{state}.png")))
                        .expect("write search crop");
                }
            };
            let rest = luma(&rig, 3.0);
            let far = luma(&rig, 7.0);
            save(&rig, "rest");
            // At the left edge of the keycap's flat horizontal span the
            // slash glyph leaves the 1 px top and two bottom pixels clear.
            let cap_red = |rig: &ShellRig, y: f32| {
                let (r, _, _) = rig.rgb((192.0 * scale) as usize, ((top + y) * scale) as usize);
                i16::from(r)
            };
            for (edge, fill) in [(7.5, 8.5), (23.5, 22.5), (24.5, 22.5)] {
                let delta = cap_red(&rig, edge) - cap_red(&rig, fill);
                assert!(if dark { delta > 10 } else { delta < -10 }, "keycap edge at {edge}, dark={dark}, scale={scale}: {delta}");
            }
            rig.click(x + 10.0, y);
            assert_eq!(rig.ctx.accessibility().focus, id);
            let diff = luma(&rig, 3.0) - rest;
            save(&rig, "focus");
            assert!((cap_red(&rig, 7.5) - cap_red(&rig, 8.5)).abs() <= 4, "focus hides the empty keycap");
            assert!(if dark { diff >= 3 } else { diff <= -3 }, "halo for dark={dark} scale={scale}: {diff}");
            assert_eq!(luma(&rig, 7.0), far, "halo must remain local");
            let (r, _, b) = rig.rgb((center * scale) as usize, ((bounds.y0 as f32 - 3.0) * scale) as usize);
            assert!(b.abs_diff(r) <= 8, "only the surrounding search field draws a focus frame");
            rig.off.invalidate();
            rig.frame(None);
            assert_eq!(luma(&rig, 3.0) - rest, diff, "partial redraw must match full redraw");

            rig.frame(Some(&|input| input.text.push_str("fixture")));
            let input_value = |rig: &ShellRig| rig.ctx.accessibility().nodes.into_iter()
                .find(|(node_id, _)| *node_id == id).and_then(|(_, node)| node.value().map(str::to_owned));
            assert_eq!(input_value(&rig).as_deref(), Some("fixture"));
            save(&rig, "focus-filled");
            rig.click(WIN_W / 2.0, WIN_H / 2.0);
            assert_ne!(rig.ctx.accessibility().focus, id);
            assert_eq!(input_value(&rig).as_deref(), Some("fixture"));
            save(&rig, "filled");
            rig.click(x + 10.0, y);
            let button = rig.ctx.accessibility().nodes.into_iter()
                .find_map(|(_, node)| (node.role() == Role::Button && node.label() == Some("Clear")).then(|| node.bounds()).flatten())
                .expect("clear button bounds");
            assert_eq!((button.x1 - button.x0, button.y1 - button.y0), (20.0, 20.0));
            rig.click(((button.x0 + button.x1) / 2.0) as f32, ((button.y0 + button.y1) / 2.0) as f32);
            assert_eq!(input_value(&rig).as_deref(), Some(""));
            assert_eq!(rig.ctx.accessibility().focus, id, "clicking Clear retains focus");
            rig.frame(Some(&|input| input.text.push_str("fixture")));
            rig.frame(Some(&|input| input.keys.push(cpui::Key::Escape)));
            rig.pump(2);
            assert_eq!(input_value(&rig).as_deref(), Some(""));
            assert_eq!(rig.ctx.accessibility().focus, id, "Escape clears the query and retains focus");
            assert_eq!(luma(&rig, 3.0) - rest, diff);
            rig.click(WIN_W / 2.0, WIN_H / 2.0);
            assert_ne!(rig.ctx.accessibility().focus, id);
            assert_eq!(luma(&rig, 3.0), rest, "the old halo must be repainted on blur");
            save(&rig, "blur");
        }
    }
}

#[test]
fn faded_text_repaints_when_only_the_stops_change() {
    struct FadeApp {
        end: f32,
    }
    impl App for FadeApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.text("MMMMMMMMMMMM")
                .mono()
                .text_size(18.0)
                .text_color(cpui::Color::hex(0xffffff))
                .w(160.0)
                .fade_out(0.2, self.end);
        }
    }

    let mut theme = cpui_theme(true);
    theme.background = cpui::Color::hex(0x000000);
    let mut ctx = Context::new(theme);
    let mut off = Offscreen::with_fonts(180.0, 48.0, 1.0, &cpui::FontSet::default()).unwrap();
    let mut app = FadeApp { end: 0.4 };
    let count_ink = |off: &Offscreen, x0: usize, x1: usize| {
        off.snapshot()
            .pixels
            .as_chunks::<180>()
            .0
            .iter()
            .flat_map(|row| &row[x0..x1])
            .filter(|&&pixel| pixel & 0x00ff_ffff != 0)
            .count()
    };

    ctx.frame(&mut off, &mut app);
    assert!(count_ink(&off, 0, 24) > 0);
    assert_eq!(count_ink(&off, 75, 105), 0);
    app.end = 1.0;
    ctx.frame(&mut off, &mut app);
    assert!(count_ink(&off, 75, 105) > 0);
}

/// The three-pane Pen layout leaves logical gaps between all terminal bodies,
/// including the T junction where the vertical split meets the left pane.
#[test]
fn three_pane_chrome_reserves_gutters_and_keeps_focused_controls_reachable() {
    let mut rig = ShellRig::new();
    let snapshot = rig.app.bridge.snapshots.get_mut("local").expect("fixture");
    let layout = [
        ("p1", "left", 0.0, 0.0, 0.6, 1.0),
        ("p2", "top", 0.6, 0.0, 0.4, 0.5),
        ("p3", "bottom", 0.6, 0.5, 0.4, 0.5),
    ];
    snapshot.panes = Some(
        layout
            .iter()
            .map(|&(id, title, ..)| PaneInfo {
                pane_id: Some(id.into()),
                tab_id: Some("t1".into()),
                focused: Some(id == "p1"),
                label: Some(title.into()),
                ..Default::default()
            })
            .collect(),
    );
    snapshot.layouts.as_mut().expect("fixture")[0].panes = Some(
        layout
            .iter()
            .map(|&(id, _, x, y, width, height)| PaneLayoutPane {
                pane_id: Some(id.into()),
                focused: Some(id == "p1"),
                rect: Some(PaneLayoutRect {
                    x: Some(num(x)),
                    y: Some(num(y)),
                    width: Some(num(width)),
                    height: Some(num(height)),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .collect(),
    );
    rig.pump(8);
    let tree = rig.ctx.accessibility();
    let bounds = |label| {
        tree.nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label))
                    .then(|| node.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    let left = bounds("left pane");
    let top = bounds("top pane");
    let bottom = bounds("bottom pane");
    assert_eq!(left.y0, top.y0, "top bodies must align");
    assert_eq!(top.x0, bottom.x0, "right bodies must align");
    // 8px between cards plus each body's 10px inset and 1px frame border.
    assert!(
        (top.x0 - left.x1 - 30.0).abs() <= 1.0,
        "left: {left:?}, top: {top:?}"
    );
    assert!(
        bottom.y0 - top.y1 >= 8.0,
        "top: {top:?}, bottom: {bottom:?}"
    );
    let controls = bounds("Split pane right");
    assert!(
        controls.y1 <= left.y0,
        "title controls must stay outside the terminal hit region"
    );
    let x = left.x0 as f32 + 48.0;
    let body_y = left.y0 as f32 + 16.0;
    rig.frame(Some(&|input| {
        input.pointer = Some((x, body_y));
        input.pressed = true;
        input.down = true;
    }));
    assert!(rig.app.terminals.pane_drag.is_none(), "terminal selection must not arm a pane drag");
    rig.frame(Some(&|input| {
        input.pointer = Some((x, body_y));
        input.released = true;
        input.down = false;
    }));

    let title_y = left.y0 as f32 - 14.0;
    rig.frame(Some(&|input| {
        input.pointer = Some((x, title_y));
        input.pressed = true;
        input.down = true;
    }));
    let drag = rig.app.terminals.pane_drag.as_ref().expect("title must arm a pane drag");
    assert_eq!(drag.id, "p1");
    rig.frame(Some(&|input| {
        input.pointer = Some((top.x0 as f32 + 16.0, top.y0 as f32 + 16.0));
        input.down = true;
    }));
    let drag = rig.app.terminals.pane_drag.as_ref().expect("drag remains active across the gap");
    assert!(drag.active);
    assert_eq!(drag.drop.as_deref(), Some("p2"));

}

#[test]
fn tab_pill_reveals_its_close_control_only_on_hover() {
    let mut rig = ShellRig::new();
    rig.pump(8);
    let tab_bounds = |rig: &ShellRig| {
        rig.ctx
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some("1") && node.role() == cpui::accesskit::Role::ListItem)
                    .then(|| node.bounds())
                    .flatten()
            })
            .expect("tab pill bounds")
    };
    let close_visible = |rig: &ShellRig| {
        rig.ctx
            .accessibility()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Close 1"))
    };
    let idle = tab_bounds(&rig);
    assert!(!close_visible(&rig));

    rig.frame(Some(&|input| {
        input.pointer = Some((
            (idle.x0 + idle.x1) as f32 / 2.0,
            (idle.y0 + idle.y1) as f32 / 2.0,
        ));
    }));
    rig.pump(4);
    assert!(close_visible(&rig));
    let hovered = tab_bounds(&rig);
    assert!((hovered.x1 - idle.x1 - 20.0).abs() <= 1.0);

    rig.frame(Some(&|input| input.pointer = Some((550.0, 300.0))));
    rig.pump(4);
    assert!(!close_visible(&rig));
    assert_eq!(tab_bounds(&rig), idle);

    let snapshot = rig.app.bridge.snapshots.get_mut("local").expect("fixture");
    let tab = &mut snapshot.tabs.as_mut().expect("tabs")[0];
    tab.pane_count = Some(3.into());
    tab.agent_status = Some("working".into());
    rig.pump(4);
    let stacked = tab_bounds(&rig);
    assert!((stacked.x1 - idle.x1 - 8.0).abs() <= 1.0);
}

#[test]
fn focused_pane_overflow_opens_from_its_title_bar() {
    let mut rig = ShellRig::new();
    rig.pump(8);
    let bounds = |rig: &ShellRig, label| {
        rig.ctx.accessibility().nodes.iter().find_map(|(_, node)| {
            (node.label() == Some(label) && node.role() == cpui::accesskit::Role::Button)
                .then(|| node.bounds())
                .flatten()
        })
    };
    let pane = bounds(&rig, "shell pane").expect("focused terminal");
    // The focused pane mounts its ⋯ trigger without a hover — unfocused
    // panes keep none until hovered.
    let idle_trigger = bounds(&rig, "Pane actions").expect("focused pane mounts pane actions");
    assert!(idle_trigger.y1 <= pane.y0);

    rig.frame(Some(&|input| {
        input.pointer = Some((pane.x0 as f32 + 16.0, pane.y0 as f32 - 14.0));
    }));
    rig.pump(4);
    let trigger = bounds(&rig, "Pane actions").expect("title hover keeps pane actions");
    assert!(trigger.y1 <= pane.y0);
    rig.click(
        (trigger.x0 + trigger.x1) as f32 / 2.0,
        (trigger.y0 + trigger.y1) as f32 / 2.0,
    );
    let menu = rig
        .ctx
        .accessibility()
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.role() == cpui::accesskit::Role::Menu && node.label() == Some("Pane actions"))
                .then(|| node.bounds())
                .flatten()
        })
        .expect("click opened the pane menu");
    assert!(menu.y0 >= trigger.y1 && menu.y1 <= f64::from(WIN_H));
    let close_tab_bounds = |rig: &ShellRig| {
        rig.ctx.accessibility().nodes.iter().find_map(|(_, node)| {
            (node.role() == cpui::accesskit::Role::MenuItem && node.label() == Some("Close tab"))
                .then(|| node.bounds())
                .flatten()
        })
    };
    rig.frame(Some(&|input| {
        input.pointer = Some(((menu.x0 + menu.x1) as f32 / 2.0, menu.y0 as f32 + 12.0));
        input.scroll = 1000.0;
    }));
    rig.pump(4);
    let close_tab = close_tab_bounds(&rig).expect("last menu item has bounds");
    assert!(close_tab.y0 >= menu.y0 && close_tab.y1 <= menu.y1);
}
