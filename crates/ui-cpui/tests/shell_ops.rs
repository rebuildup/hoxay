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
    AgentInfo, PaneInfo, PaneLayoutPane, PaneLayoutRect, PaneLayoutSnapshot, SessionSnapshot, TabInfo,
    WorkspaceInfo,
};
use ui_cpui::bridge_host::BridgeHost;
use ui_cpui::router::Router;
use ui_cpui::shell::ShellView;
use ui_cpui::story_app::cpui_theme;
use ui_cpui::terminal_host::TerminalHost;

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
    ctx: Context,
    off: Offscreen,
    app: ShellApp,
}

impl ShellRig {
    fn new() -> Self {
        let fonts = cpui::FontSet::default();
        let off = Offscreen::with_fonts(WIN_W, WIN_H, SCALE, &fonts).expect("offscreen");
        let mut bridge = BridgeHost::isolated_for_test();
        seed_snapshot(&mut bridge);
        ShellRig {
            ctx: Context::new(cpui_theme(true)),
            off,
            app: ShellApp {
                shell: ShellView::new_for_test(),
                bridge,
                router: Router::new_default(),
                terminals: TerminalHost::new(cpui::FontSet::default()),
            },
        }
    }

    /// One driven frame: optional injected input, then `ctx.frame`.
    fn frame(&mut self, inject: Option<&dyn Fn(&mut cpui::Input)>) {
        if let Some(f) = inject {
            self.ctx.inject_input(|input| f(input));
        }
        self.ctx.frame(&mut self.off, &mut self.app);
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

/// Panel-open pixel landmark: the tab bar's bottom rule
/// The docked tab bar's bottom rule spans `[panel_left, win_w)`
/// on the first row below the header. Returns the lit run's left edge.
fn panel_separator_left(rig: &ShellRig) -> Option<usize> {
    (400..(WIN_W as usize)).find(|x| {
        let (r, g, b) = rig.rgb(*x, ui_cpui::window_state::PRODUCT_TOPBAR_HEIGHT as usize);
        r as u32 + g as u32 + b as u32 > 8
    })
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

    // Painted chrome: the tab-bar separator must span from the panel's
    // left edge to the window edge (default width 540 → ~x660).
    let sep = panel_separator_left(&rig).expect("panel separator missing");
    assert!(
        (630..=690).contains(&sep),
        "panel separator starts at x={sep}, expected ~660"
    );

    let hide = rig
        .ctx
        .accessibility()
        .nodes
        .into_iter()
        .find_map(|(_, node)| (node.label() == Some("Hide panel")).then(|| node.bounds()).flatten())
        .expect("docked hide button");
    rig.click(((hide.x0 + hide.x1) / 2.0) as f32, hide.y0 as f32 + 2.0);
    assert!(!panel_is_open(&rig), "Hide panel click did not close");
    assert!(
        panel_separator_left(&rig).is_none(),
        "panel separator survived close"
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
    assert!(panel_separator_left(&rig).is_some());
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

    // Region under the "+" button (popup opens downward from the
    // 52px tab bar): sample a patch right of the button where menu
    // rows paint text/icons.
    let probe = |rig: &ShellRig| -> u64 {
        let mut lit = 0u64;
        for y in 60..300usize {
            for x in (WIN_W as usize - 320)..(WIN_W as usize - 40) {
                let (r, g, b) = rig.rgb(x, y);
                if r as u32 + g as u32 + b as u32 > 240 {
                    lit += 1;
                }
            }
        }
        lit
    };
    let before = probe(&rig);

    // The Windows caption cluster moves the trigger left. Click its
    // top padding from the actual bounds to avoid the icon's draw area.
    let add = rig
        .ctx
        .accessibility()
        .nodes
        .into_iter()
        .find_map(|(_, node)| (node.label() == Some("Add surface")).then(|| node.bounds()).flatten())
        .expect("docked Add surface button");
    rig.click(((add.x0 + add.x1) / 2.0) as f32, add.y0 as f32 + 2.0);
    let during = probe(&rig);
    assert!(
        during > before + 200,
        "add-surface menu did not paint (lit {before} -> {during})"
    );

    // Outside press on the canvas dismisses (canonical light-dismiss).
    rig.click(500.0, 400.0);
    let after = probe(&rig);
    assert!(
        after < during,
        "outside press did not dismiss the menu (lit {during} -> {after})"
    );
    assert!(panel_is_open(&rig), "dismiss closed the panel itself");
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

/// The sidebar trigger is keyboard/AX-visible and clickable in both layouts,
/// and its rail resizes the persisted width.
#[test]
fn sidebar_toggle_and_rail_resize() {
    let mut rig = ShellRig::new();
    rig.pump(8);

    let bounds = |rig: &ShellRig| {
        rig.ctx
            .accessibility()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some("Toggle sidebar"))
                    .then(|| node.bounds())
                    .flatten()
            })
            .expect("visible sidebar trigger")
    };
    let toggle = |rig: &mut ShellRig| {
        let rect = bounds(rig);
        rig.click(
            ((rect.x0 + rect.x1) / 2.0) as f32,
            ((rect.y0 + rect.y1) / 2.0) as f32,
        );
        rig.frame(Some(&|input| input.pointer = Some((450.0, 200.0))));
        rig.pump(4);
    };
    let control_patch = |rig: &ShellRig| -> u64 {
        let rect = bounds(rig);
        let mut n = 0u64;
        for y in (rect.y0 as usize)..(rect.y1 as usize) {
            for x in (rect.x0 as usize)..(rect.x1 as usize) {
                let c = rig.rgb(x, y);
                if c.0 as u32 + c.1 as u32 + c.2 as u32 > 60 {
                    n += 1;
                }
            }
        }
        n
    };
    let open_patch = control_patch(&rig);

    toggle(&mut rig);
    assert_eq!(stored_bool(&rig, "herdr-t3:sidebar-open"), Some(false));
    let closed_patch = control_patch(&rig);
    assert_ne!(
        open_patch, closed_patch,
        "sidebar toggle did not repaint the control glyph"
    );

    toggle(&mut rig);
    assert_eq!(stored_bool(&rig, "herdr-t3:sidebar-open"), Some(true));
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
    rig.pump(6);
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
    rig.pump(6);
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

    // Press inside the decorative agent mark, where the shelf header still owns the click.
    rig.click(heading.x1 as f32 - 29.0, (heading.y0 + heading.y1) as f32 / 2.0);
    assert!(!rig.ctx.accessibility().nodes.iter().any(|(_, node)| {
        node.label().is_some_and(|label| label.starts_with("blocked-agent"))
    }));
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
fn sidebar_search_keeps_focus_through_filtering_and_escape_clear() {
    let mut rig = ShellRig::new();
    let evidence_dir = std::env::var_os("HOXAY_CPUI_SIDEBAR_SEARCH_EVIDENCE_DIR");
    let capture = |rig: &ShellRig, name: &str| {
        if let Some(dir) = &evidence_dir {
            let (w, h, pixels) = rig.pixels();
            let rgb: Vec<_> = pixels.iter().flat_map(|px| {
                [(px >> 16) as u8, (px >> 8) as u8, *px as u8]
            }).collect();
            image::save_buffer(std::path::Path::new(dir).join(name), &rgb, w, h, image::ColorType::Rgb8)
                .expect("write sidebar search evidence PNG");
        }
    };
    let has_workspace = |tree: &cpui::accesskit::TreeUpdate| {
        tree.nodes.iter().any(|(_, node)| {
            node.role() == cpui::accesskit::Role::ListItem
                && node.label().is_some_and(|label| label.starts_with("ui-a — "))
        })
    };
    rig.pump(4);
    assert!(has_workspace(&rig.ctx.accessibility()));
    capture(&rig, "dark-empty.png");
    let search = rig.ctx.accessibility().nodes.iter().find_map(|(id, node)| {
        (node.role() == cpui::accesskit::Role::TextInput && node.placeholder() == Some("Search"))
            .then_some(*id)
    }).expect("sidebar search field");
    assert!(rig.app.shell.request_sidebar_search_focus());
    rig.pump(2);
    assert_eq!(rig.ctx.accessibility().focus, search);

    rig.frame(Some(&|input| input.text = "unmatched".into()));
    rig.pump(2);
    let filtered = rig.ctx.accessibility();
    assert!(!has_workspace(&filtered));
    assert!(filtered.nodes.iter().any(|(id, node)| *id == search && node.value() == Some("unmatched")));
    capture(&rig, "dark-focused.png");

    rig.frame(Some(&|input| input.keys.push(cpui::Key::Escape)));
    rig.pump(2);
    let cleared = rig.ctx.accessibility();
    assert_eq!(cleared.focus, search);
    assert!(cleared.nodes.iter().any(|(id, node)| *id == search && node.placeholder() == Some("Search")));
    assert!(has_workspace(&cleared));

    rig.app.shell.toggle_sidebar();
    assert!(!rig.app.shell.request_sidebar_search_focus());

    let mut light = ShellRig::new();
    light.ctx.set_theme(cpui_theme(false));
    light.pump(4);
    capture(&light, "light-empty.png");
}

#[cfg(target_os = "macos")]
#[test]
fn fullscreen_sidebar_header_reveals_at_the_top_and_restores_after_exit() {
    let mut rig = ShellRig::new();
    let has_trigger = |rig: &ShellRig| {
        rig.ctx
            .accessibility()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Toggle sidebar"))
    };
    rig.pump(4);
    assert!(has_trigger(&rig));
    rig.ctx.set_window_fullscreen(true);
    rig.pump(3);
    assert!(!has_trigger(&rig));

    rig.frame(Some(&|input| input.pointer = Some((20.0, 30.0))));
    rig.pump(2);
    assert!(has_trigger(&rig));

    rig.frame(Some(&|input| input.pointer = Some((20.0, 60.0))));
    rig.pump(2);
    assert!(!has_trigger(&rig));

    rig.ctx.set_window_fullscreen(false);
    rig.pump(3);
    assert!(has_trigger(&rig));
}

#[cfg(windows)]
#[test]
fn caption_follows_the_rightmost_top_row_and_reveals_in_fullscreen() {
    let mut rig = ShellRig::new();
    let caption = |rig: &ShellRig| {
        let controls: Vec<_> = rig
            .ctx
            .accessibility()
            .nodes
            .into_iter()
            .filter_map(|(_, node)| (node.label() == Some("Close")).then(|| node.bounds()).flatten())
            .collect();
        assert!(controls.len() <= 1, "duplicate caption controls");
        controls.into_iter().next()
    };
    rig.pump(4);
    let windowed = caption(&rig).expect("workspace caption");
    assert_eq!(windowed.x1, WIN_W as f64);

    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines { id: "machines".into() });
    rig.pump(4);
    assert!(panel_is_open(&rig));
    assert_eq!(caption(&rig).expect("docked caption"), windowed);

    rig.ctx.set_window_fullscreen(true);
    rig.pump(3);
    assert!(caption(&rig).is_none());

    rig.frame(Some(&|input| input.pointer = Some((WIN_W - 30.0, 2.0))));
    rig.pump(3);
    assert_eq!(caption(&rig).expect("fullscreen hover caption"), windowed);
    rig.frame(Some(&|input| input.pointer = Some((WIN_W - 30.0, 60.0))));
    rig.pump(3);
    assert!(caption(&rig).is_none());
}

#[cfg(windows)]
#[test]
fn settings_keeps_one_caption_cluster_through_docking_and_fullscreen() {
    let mut rig = ShellRig::new();
    let caption = |rig: &ShellRig| {
        let controls: Vec<_> = rig
            .ctx
            .accessibility()
            .nodes
            .into_iter()
            .filter_map(|(_, node)| (node.label() == Some("Close")).then(|| node.bounds()).flatten())
            .collect();
        assert!(controls.len() <= 1, "duplicate caption controls");
        controls.into_iter().next()
    };
    rig.pump(4);
    let windowed = caption(&rig).expect("workspace caption");
    rig.app.router.navigate("/settings");
    rig.pump(4);
    assert_eq!(caption(&rig), Some(windowed), "settings loses the only caption");

    let close_center = (
        ((windowed.x0 + windowed.x1) / 2.0) as f32,
        ((windowed.y0 + windowed.y1) / 2.0) as f32,
    );
    rig.frame(Some(&|input| {
        input.pointer = Some(close_center);
        input.pressed = true;
        input.down = true;
    }));
    rig.ctx.inject_input(|input| {
        input.pointer = Some(close_center);
        input.released = true;
        input.down = false;
    });
    let closed = rig.ctx.frame(&mut rig.off, &mut rig.app);
    assert!(closed.request_close_window, "caption close must go through the app");
    assert!(!closed.close_window, "caption close must not bypass the app");
    rig.frame(Some(&|input| input.pointer = None));

    rig.ctx.set_window_fullscreen(true);
    rig.pump(3);
    assert!(caption(&rig).is_none());
    rig.frame(Some(&|input| input.pointer = Some((WIN_W - 24.0, 3.0))));
    rig.pump(3);
    assert_eq!(caption(&rig), Some(windowed), "fullscreen hover must reveal the caption");
    rig.frame(Some(&|input| input.pointer = Some((WIN_W - 24.0, 60.0))));
    rig.pump(3);
    assert!(caption(&rig).is_none());

    rig.ctx.set_window_fullscreen(false);
    rig.pump(3);
    assert_eq!(caption(&rig), Some(windowed));
    *rig.app.bridge.open_surface.borrow_mut() =
        Some(ui_cpui::right_panel::RightPanelSurface::Machines { id: "machines".into() });
    rig.pump(4);
    assert!(panel_is_open(&rig));
    assert_eq!(caption(&rig), Some(windowed), "the dock owns the caption");
}

#[test]
fn pointer_region_redraws_only_when_hover_crosses_its_boundary() {
    #[derive(Default)]
    struct Region {
        hovered: bool,
    }
    impl App for Region {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.hovered = ui.pointer_in_region(Rect::new(0.0, 0.0, 160.0, 52.0));
        }
    }

    let mut ctx = Context::new(cpui_theme(true));
    let mut off = Offscreen::with_fonts(200.0, 100.0, 1.0, &cpui::FontSet::default()).unwrap();
    let mut app = Region::default();
    ctx.frame(&mut off, &mut app);
    assert!(!app.hovered);

    ctx.inject_input(|input| input.pointer = Some((20.0, 51.0)));
    assert!(ctx.hover_changed());
    ctx.frame(&mut off, &mut app);
    assert!(app.hovered);

    ctx.inject_input(|input| input.pointer = Some((40.0, 40.0)));
    assert!(!ctx.hover_changed());

    ctx.inject_input(|input| input.pointer = None);
    assert!(ctx.hover_changed());
    ctx.frame(&mut off, &mut app);
    assert!(!app.hovered);
    assert!(!ctx.hover_changed());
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
    assert!(bounds(&rig, "Pane actions").is_none());

    rig.frame(Some(&|input| {
        input.pointer = Some((pane.x0 as f32 + 16.0, pane.y0 as f32 - 14.0));
    }));
    rig.pump(4);
    let trigger = bounds(&rig, "Pane actions").expect("focused title hover shows pane actions");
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
