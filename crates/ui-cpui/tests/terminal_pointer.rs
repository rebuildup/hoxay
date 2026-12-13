//! Pointer-input regression rig (issue #1181 reopen): mounts real
//! `TerminalHost` surfaces on `Offscreen` + `Context` against an
//! **isolated** `BridgeHost` (no session, no connect factory) and
//! drives the production input path — `Context::inject_input` →
//! widget hit-test → `TerminalHost::frame` → `feed_pointer` →
//! `SurfaceCore` — with the same per-frame `Input` aggregation the
//! winit adapter produces.
//!
//! Unlike `terminal_live.rs` (which needs a live herdr session), this
//! rig needs nothing external: mounts are created through the real
//! `ensure` path, cell content is fed through the real
//! `TerminalInbound::Data` handler (`feed_pane_data`), and every
//! assertion reads `MountProbe` — the same diagnostics the live leg
//! uses. The sequences below reproduce the reported failure modes:
//! a release outside the window, a right-click's capture latch, a
//! release-then-press coalesced into one frame, and a tab switch
//! mid-gesture.

use std::cell::Cell;

use cpui::{accesskit::Role, App, Context, Frame, Offscreen, Rect, Ui};
use ui_cpui::bridge_host::BridgeHost;
use ui_cpui::story_app::cpui_theme;
use ui_cpui::terminal_host::{MountProbe, TerminalHost};

const WIN_W: f32 = 800.0;
const WIN_H: f32 = 600.0;
const TAB_H: f32 = 40.0;
const PANE_W: f32 = 400.0;
const PANE_H: f32 = WIN_H - TAB_H;

const PANE_A: &str = "local\u{1f}p1";
const PANE_B: &str = "local\u{1f}p2";

/// Two side-by-side pane cells plus a tab strip, mirroring the shell's
/// `pane_frame` composition: `mount_element` (the `ui.custom` paint
/// surface) with the ARIA canvas declared last so it is the topmost
/// hit target — the exact ownership split issue #1181 fixed.
struct PaneRig {
    host: TerminalHost,
    bridge: BridgeHost,
    /// Pane keys rendered this frame — the rig's "visible set". A key
    /// absent here simulates a tab/workspace switch hiding the mount.
    shown: Vec<String>,
    /// Tab-strip click counter — widget-level clicks must keep working
    /// while terminal pointer state is in flight.
    tab_clicks: Cell<u32>,
}

impl PaneRig {
    fn new() -> Self {
        PaneRig {
            host: TerminalHost::new(cpui::FontSet::default()),
            bridge: BridgeHost::isolated_for_test(),
            shown: vec![PANE_A.to_string(), PANE_B.to_string()],
            tab_clicks: Cell::new(0),
        }
    }
}

impl App for PaneRig {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        // Ensure mounts for everything the visible set can show —
        // `ensure` is idempotent, and a mount survives hiding like the
        // product's per-pane-key registry.
        for pane_id in ["p1", "p2"] {
            self.host.ensure(&self.bridge, "local", pane_id);
        }
        let host = &mut self.host;
        let bridge = &mut self.bridge;
        let shown = self.shown.clone();
        let tab_clicks = &self.tab_clicks;
        // Tab strip — a real widget hit target above the panes.
        ui.row().h(TAB_H).px(8.0).gap(8.0).children(|ui| {
            for name in ["Tab A", "Tab B"] {
                if ui.button(name).clicked() {
                    tab_clicks.set(tab_clicks.get() + 1);
                }
            }
        });
        // Pane cells — fixed-width slots in a row so hiding a pane
        // never shifts its sibling's layout rect (a real tab switch
        // keeps sibling geometry stable).
        ui.row().children(|ui| {
            for key in [PANE_A.to_string(), PANE_B.to_string()] {
                ui.container(cpui::Style::default().w(PANE_W).h(PANE_H))
                    .children(|ui| {
                    if shown.contains(&key) {
                        ui.stack().w_fill().h_fill().children(|ui| {
                            ui.column().w_fill().h_fill().children(|ui| {
                                host.mount_element(ui, &key);
                            });
                            ui.canvas(PANE_W, PANE_H)
                                .aria_role(Role::Button)
                                .aria_label(format!("pane {key}"))
                                .paint(|_| {});
                        });
                    }
                });
            }
        });
        host.frame(ui, bridge, Vec::new());
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        self.host.paint(tag, frame, rect);
    }
}

struct Rig {
    ctx: Context,
    off: Offscreen,
    app: PaneRig,
}

impl Rig {
    fn new() -> Self {
        Self::with_target(1.0, 1)
    }

    fn with_target(scale: f32, buffers: usize) -> Self {
        let fonts = cpui::FontSet::default();
        let off = Offscreen::with_fonts(WIN_W, WIN_H, scale, &fonts)
            .expect("offscreen")
            .with_buffers(buffers);
        Rig {
            ctx: Context::new(cpui_theme(true)),
            off,
            app: PaneRig::new(),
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

    fn probe(&mut self, pane_key: &str) -> MountProbe {
        self.app
            .host
            .probe(pane_key)
            .unwrap_or_else(|| panic!("no mount for {pane_key}"))
    }

    /// Pump until the mount's cell grid is measured (paint →
    /// `measure_host`), or fail — pointer cell math needs metrics.
    fn pump_metrics(&mut self, pane_key: &str) {
        for _ in 0..60 {
            self.frame(None);
            if self.probe(pane_key).metrics.is_some() {
                return;
            }
        }
        panic!("mount {pane_key} never measured a cell grid");
    }

    /// Window-space center of cell `(col, row)` on `pane_key`'s
    /// painted surface rect.
    fn cell_point(&mut self, pane_key: &str, col: i64, row: i64) -> (f32, f32) {
        let p = self.probe(pane_key);
        let rect = p.rect.expect("mount has a painted rect");
        let m = p.metrics.expect("mount has metrics");
        (
            rect.x + (col as f32 + 0.5) * m.cell_w as f32,
            rect.y + (row as f32 + 0.5) * m.cell_h as f32,
        )
    }

}

/// Feed a few rows of real text into a mount through the attach
/// data path so selections have content to commit.
fn seed_text(rig: &mut Rig, pane_key: &str) {
    let mut data = b"\x1b[H".to_vec();
    for row in 0..8 {
        data.extend_from_slice(format!("line {row} alpha beta gamma\r\n").as_bytes());
    }
    rig.app
        .host
        .feed_pane_data(pane_key, &data)
        .expect("feed pane data");
    rig.pump(2);
}

/* ------------------------------ scenarios ----------------------------- */

/// Contract 1+2: click, drag-select, release commits once, hover after
/// release does not move the selection, next click starts clean.
#[test]
fn click_drag_release_commit_then_hover_is_inert() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);

    let (x1, y1) = rig.cell_point(PANE_A, 0, 1);
    let (x2, y2) = rig.cell_point(PANE_A, 10, 3);
    let (x3, y3) = rig.cell_point(PANE_A, 15, 6);

    // Click at (0,1): press frame.
    let (px, py) = (x1, y1);
    rig.frame(Some(&move |i| {
        i.pointer = Some((px, py));
        i.pressed = true;
        i.down = true;
    }));
    // Release frame — a plain click, no drag.
    rig.frame(Some(&move |i| {
        i.pointer = Some((px, py));
        i.released = true;
        i.down = false;
    }));
    let p = rig.probe(PANE_A);
    assert!(!p.drag_active, "click left a drag in flight");
    assert!(!p.capture, "click left capture latched");

    // Drag (0,1) → (10,3): press, moves, release.
    rig.frame(Some(&move |i| {
        i.pointer = Some((x1, y1));
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.released = true;
        i.down = false;
    }));
    let p = rig.probe(PANE_A);
    assert!(!p.drag_active, "release did not end the drag");
    assert!(!p.capture, "release did not release capture");
    let sel = p.selection.expect("drag committed a selection");
    let sel_text = p.selection_text.clone().unwrap_or_default();
    assert!(!sel_text.is_empty(), "committed selection has no text");

    // Hover elsewhere — the committed selection must not move.
    rig.frame(Some(&move |i| {
        i.pointer = Some((x3, y3));
    }));
    let p = rig.probe(PANE_A);
    assert_eq!(
        p.selection, Some(sel),
        "hover after release moved the committed selection"
    );
}

/// Contract 3: a release that lands while `input.pointer` is `None`
/// (cursor outside the window) must still reach `pointer_up` — DOM
/// pointer capture delivers it to the gesture owner. Pre-fix the edge
/// was dropped and the drag stayed live, following the cursor forever.
#[test]
fn release_outside_window_still_ends_drag() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);

    let (x1, y1) = rig.cell_point(PANE_A, 0, 1);
    let (x2, y2) = rig.cell_point(PANE_A, 12, 4);
    let (x3, y3) = rig.cell_point(PANE_A, 20, 7);

    rig.frame(Some(&move |i| {
        i.pointer = Some((x1, y1));
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.down = true;
    }));
    assert!(rig.probe(PANE_A).drag_active, "drag did not start");

    // Release with the cursor outside the window — `pointer: None`.
    rig.frame(Some(&move |i| {
        i.pointer = None;
        i.released = true;
        i.down = false;
    }));
    let p = rig.probe(PANE_A);
    assert!(
        !p.drag_active,
        "release outside the window left the drag in flight"
    );
    assert!(!p.capture, "capture outlived the outside release");
    assert!(
        p.selection.is_some(),
        "outside release lost the committed selection"
    );

    // Re-enter and hover — the dead gesture must not resume tracking.
    rig.frame(Some(&move |i| {
        i.pointer = Some((x3, y3));
    }));
    let p = rig.probe(PANE_A);
    assert!(
        !p.drag_active,
        "hover resurrected the released drag"
    );
}

/// Contract 3: a right-button gesture must not leave the host capture
/// latch set — pre-fix `m.capture` only cleared on the *primary*
/// release, so every right-click pinned pointer delivery to that one
/// mount until the next left release, starving every other surface.
#[test]
fn right_click_does_not_wedge_pointer_capture() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);

    let (ax, ay) = rig.cell_point(PANE_A, 4, 2);
    let (bx, by) = rig.cell_point(PANE_B, 4, 2);

    // Right press, then right release — two frames like a real click.
    rig.frame(Some(&move |i| {
        i.pointer = Some((ax, ay));
        i.secondary = true;
        i.secondary_down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((ax, ay));
        i.secondary_released = true;
        i.secondary_down = false;
    }));
    let p = rig.probe(PANE_A);
    assert!(!p.drag_active, "right-click left a drag in flight");
    assert!(
        !p.capture,
        "right-button release did not clear the capture latch"
    );

    // A left press on the *other* pane must reach it — with the latch
    // stuck, the captured mount was the exclusive pointer recipient.
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.pressed = true;
        i.down = true;
    }));
    let pb = rig.probe(PANE_B);
    assert!(
        pb.drag_active,
        "left press on pane B never arrived — capture was still latched on A"
    );
    assert!(pb.focused, "pane B did not take focus on press");

    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.released = true;
        i.down = false;
    }));
    assert!(!rig.probe(PANE_B).drag_active);
    assert!(!rig.probe(PANE_B).capture);
}

/// Contract 3: `pressed`+`released`+`down` in one frame means the
/// release preceded the press (the button is still held) — the same
/// `release_first` rule `Context::begin` applies to widget clicks.
/// Pre-fix `feed_pointer` always delivered downs before ups, so the
/// first gesture's `pointer_up` — and its commit — was swallowed.
#[test]
fn release_then_press_same_frame_keeps_order() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);

    let (x1, y1) = rig.cell_point(PANE_A, 0, 1);
    let (x2, y2) = rig.cell_point(PANE_A, 8, 2);

    // Start a drag and hold it.
    rig.frame(Some(&move |i| {
        i.pointer = Some((x1, y1));
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.down = true;
    }));
    assert!(rig.probe(PANE_A).drag_active);

    // One frame carrying release-then-press: the old drag's up must
    // land before the new down, so its selection commits instead of
    // being silently replaced.
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.released = true;
        i.pressed = true;
        i.down = true;
    }));
    let p = rig.probe(PANE_A);
    assert!(
        p.drag_active,
        "the new press did not leave a live drag"
    );
    assert!(
        p.selection.is_some(),
        "release-then-press lost the first gesture's selection"
    );

    // Clean up: release the new drag.
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.released = true;
        i.down = false;
    }));
    assert!(!rig.probe(PANE_A).drag_active);
}

/// Contract 3/4: hiding a mount mid-gesture (tab switch) cancels its
/// drag and capture — pre-fix the stale rect kept feeding it and a
/// latched capture starved the newly visible mount.
#[test]
fn tab_switch_cancels_in_flight_gesture() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);

    let (x1, y1) = rig.cell_point(PANE_A, 0, 1);
    let (x2, y2) = rig.cell_point(PANE_A, 12, 4);
    let (bx, by) = rig.cell_point(PANE_B, 4, 2);

    // Drag on A and hold.
    rig.frame(Some(&move |i| {
        i.pointer = Some((x1, y1));
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.down = true;
    }));
    assert!(rig.probe(PANE_A).drag_active);
    assert!(rig.probe(PANE_A).capture);

    // Switch the visible set to B only — A's mount leaves `seen`.
    rig.app.shown = vec![PANE_B.to_string()];
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.down = true;
    }));
    let pa = rig.probe(PANE_A);
    assert!(
        !pa.drag_active,
        "hidden mount kept its drag alive across the tab switch"
    );
    assert!(
        !pa.capture,
        "hidden mount kept pointer capture across the tab switch"
    );

    // B must receive pointer input normally now — press on B.
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.pressed = true;
        i.down = true;
    }));
    assert!(
        rig.probe(PANE_B).drag_active,
        "pane B starved while the hidden mount held capture"
    );
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.released = true;
        i.down = false;
    }));
}

#[test]
fn terminal_damage_bands_drain_when_the_renderer_paints() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump(4);

    for data in [b"\x1b[30;1Hfirst".as_slice(), b"\x1b[10;1Hsecond"] {
        rig.app.host.feed_pane_data(PANE_A, data).unwrap();
        rig.frame(None);
        let probe = rig.probe(PANE_A);
        assert_eq!(probe.damage_pending_rows, 0);
        assert!(probe.damage_bands > 0, "no band rects were declared");
    }

    rig.pump(3);
    assert_eq!(rig.probe(PANE_A).damage_pending_rows, 0);
}

#[test]
fn terminal_content_repaints_a_newly_dirty_row_in_the_same_frame() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[30;1Htext")
        .unwrap();
    rig.pump(5);
    assert!(rig.probe(PANE_A).damage_bands > 0);
    let (x, y) = rig.cell_point(PANE_A, 0, 2);
    let pixel = |rig: &Rig| {
        let snapshot = rig.off.snapshot();
        snapshot.pixels[y as usize * snapshot.width as usize + x as usize]
    };
    let before = pixel(&rig);

    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[3;1H\x1b[41m \x1b[0m")
        .unwrap();
    rig.frame(None);
    let incremental = pixel(&rig);
    rig.off.invalidate();
    rig.frame(None);
    let full = pixel(&rig);

    assert_ne!(full, before, "the full repaint must show the red cell");
    assert_eq!(
        incremental, full,
        "partial repaint left the new row unchanged"
    );
}

#[test]
fn terminal_bell_repaints_outside_the_recent_text_band() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[30;1Htext")
        .unwrap();
    rig.pump(5);
    assert!(rig.probe(PANE_A).damage_bands > 0);
    let rect = rig.probe(PANE_A).rect.expect("mounted pane");
    let x = rect.x as usize + 12;
    let y = rect.y as usize + 12;
    let dot = |rig: &Rig| {
        let snapshot = rig.off.snapshot();
        snapshot.pixels[y * snapshot.width as usize + x]
    };
    let before = dot(&rig);

    rig.app.host.feed_pane_data(PANE_A, b"\x07").unwrap();
    rig.pump(5);
    let incremental = dot(&rig);
    rig.off.invalidate();
    rig.frame(None);
    let full = dot(&rig);

    assert_ne!(full, before, "the full repaint must show the terminal bell");
    assert_eq!(incremental, full, "partial repaint left the bell unchanged");
}

#[test]
fn terminal_bands_match_full_repaint_with_rotating_buffers() {
    let steps = [
        (PANE_A, "\x1b[?25l\x1b[30;1H\x1b[3mÅŐg 日本語 👩🏽‍💻\x1b[0m"),
        (PANE_B, "\x1b[?25l\x1b[10;1H\x1b[44m paint \x1b[0m"),
        (PANE_A, "\x1b[3;1H\x1b[1;4mwhole row\x1b[0m"),
        (PANE_A, "\x1b[30;1H\x1b[2K"),
        (PANE_B, "\x1b[5;40H\x1b[3mƒÁ͑\x1b[0m"),
        (PANE_A, "\x1b[?25h\x1b[4 q\x1b[9;4H"),
        (PANE_A, "\x1b[2 q"),
    ];
    for scale in [1.0, 1.25, 2.0] {
        for buffers in [1, 3] {
            let mut partial = Rig::with_target(scale, buffers);
            let mut full = Rig::with_target(scale, 1);
            for rig in [&mut partial, &mut full] {
                for _ in 0..buffers + 3 {
                    rig.off.invalidate();
                    rig.frame(None);
                }
            }
            for (index, (pane, data)) in steps.iter().enumerate() {
                for rig in [&mut partial, &mut full] {
                    rig.app.host.feed_pane_data(pane, data.as_bytes()).unwrap();
                }
                partial.frame(None);
                full.off.invalidate();
                full.frame(None);
                let actual = &partial.off.snapshot().pixels;
                let expected = &full.off.snapshot().pixels;
                let mismatch = actual.iter().zip(expected).filter(|(a, b)| a != b).count();
                if mismatch > 0 {
                    let width = full.off.snapshot().width as usize;
                    let examples: Vec<_> = actual.iter().zip(expected).enumerate()
                        .filter(|(_, (a, b))| a != b).take(20)
                        .map(|(i, (a, b))| (i % width, i / width, *a, *b)).collect();
                    eprintln!("mismatched pixels {examples:?}; pane {:?}", partial.probe(pane).rect);
                }
                assert_eq!(mismatch, 0, "scale={scale} buffers={buffers} step={index}");
            }
        }
    }
}

/// Contract 4: widget-level clicks (the tab strip) keep working while
/// a terminal gesture is in flight — pointer capture is a terminal
/// routing concern, not a window grab.
#[test]
fn tab_click_works_during_terminal_drag() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);

    // Start a drag on A and hold the button.
    let (x1, y1) = rig.cell_point(PANE_A, 2, 2);
    let (x2, y2) = rig.cell_point(PANE_A, 14, 5);
    rig.frame(Some(&move |i| {
        i.pointer = Some((x1, y1));
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.down = true;
    }));
    assert!(rig.probe(PANE_A).drag_active);

    // A tab click cannot happen mid-drag physically (the button is
    // held), but a *release on the tab strip* must not be delivered
    // to the terminal as a selection commit at the strip's position —
    // the captured mount gets the release (DOM parity) and the tab
    // widget still sees its own click only if press+release pair.
    // Here: release over the tab strip — the drag commits, the strip
    // does not fire (press never happened there).
    rig.frame(Some(&move |i| {
        i.pointer = Some((60.0, TAB_H / 2.0));
        i.released = true;
        i.down = false;
    }));
    assert!(!rig.probe(PANE_A).drag_active, "drag survived release");
    assert_eq!(rig.app.tab_clicks.get(), 0, "phantom tab click fired");

    // Now a real tab click: press + release on "Tab B".
    rig.frame(Some(&move |i| {
        i.pointer = Some((60.0, TAB_H / 2.0));
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((60.0, TAB_H / 2.0));
        i.released = true;
        i.down = false;
    }));
    assert_eq!(
        rig.app.tab_clicks.get(),
        1,
        "tab strip click did not reach the widget"
    );
}
