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
//! `TerminalInbound::Data` handler (`feed_pane_data`). The pixel
//! regression uses the offscreen framebuffer and copy sink; other
//! scenarios use the live leg's `MountProbe` diagnostics:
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
    /// Layout-focused pane hint passed to `TerminalHost::frame` —
    /// `(machine, pane_id)`, `None` simulates no layout focus.
    focus: Option<(String, String)>,
    /// Index into the tab list of the last clicked tab (-1 = none) —
    /// batched press/release must activate the widget under the press
    /// position, not wherever the frame's pointer ended (issue #1181).
    tab_last: Cell<i64>,
    /// Painted pane-cell size — parameterizable so split/resize
    /// geometries (issue #1763b) can be exercised offscreen.
    pane_w: f32,
    pane_h: f32,
}

impl PaneRig {
    fn new(pane_w: f32, pane_h: f32) -> Self {
        PaneRig {
            host: TerminalHost::new(cpui::FontSet::default()),
            bridge: BridgeHost::isolated_for_test(),
            shown: vec![PANE_A.to_string(), PANE_B.to_string()],
            tab_clicks: Cell::new(0),
            focus: None,
            tab_last: Cell::new(-1),
            pane_w,
            pane_h,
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
        let focus = self.focus.clone();
        let tab_last = &self.tab_last;
        let pane_w = self.pane_w;
        let pane_h = self.pane_h;
        // Tab strip — a real widget hit target above the panes.
        ui.row().h(TAB_H).px(8.0).gap(8.0).children(|ui| {
            for (idx, name) in ["Tab A", "Tab B"].into_iter().enumerate() {
                if ui.button(name).clicked() {
                    tab_clicks.set(tab_clicks.get() + 1);
                    tab_last.set(idx as i64);
                }
            }
        });
        // Pane cells — fixed-width slots in a row so hiding a pane
        // never shifts its sibling's layout rect (a real tab switch
        // keeps sibling geometry stable).
        ui.row().children(|ui| {
            for key in [PANE_A.to_string(), PANE_B.to_string()] {
                ui.container(cpui::Style::default().w(pane_w).h(pane_h))
                    .children(|ui| {
                    if shown.contains(&key) {
                        ui.stack().w_fill().h_fill().children(|ui| {
                            ui.column().w_fill().h_fill().children(|ui| {
                                host.mount_element(ui, &key);
                            });
                            ui.canvas(pane_w, pane_h)
                                .aria_role(Role::Button)
                                .aria_label(format!("pane {key}"))
                                .paint(|_| {});
                        });
                    }
                });
            }
        });
        host.frame(ui, bridge, Vec::new(), focus);
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        self.host.paint(tag, frame, rect);
    }
}

struct Rig {
    ctx: Context,
    off: Offscreen,
    app: PaneRig,
    /// `Offscreen` scale factor — framebuffer pixels are `logical *
    /// scale`, while `Input.pointer` and mount rects stay logical.
    scale: f32,
}

#[test]
fn focused_button_owns_ime_input_instead_of_terminal() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.focus(PANE_A);
    rig.frame(Some(&|i| i.preedit.push_str("terminal")));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text.as_deref(), Some("terminal"),
        "positive control: the focused terminal receives composition");
    rig.app.host.suppress_input = true;
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text.as_deref(), Some("terminal"),
        "transient shortcut suppression does not cancel composition");
    rig.app.host.suppress_input = false;
    let button = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
        (node.role() == Role::Button && node.label() == Some("Tab A"))
            .then(|| node.bounds()).flatten()
    }).expect("Tab A button");
    let point = ((button.x0 + button.x1) as f32 / 2.0, (button.y0 + button.y1) as f32 / 2.0);
    rig.frame(Some(&|i| { i.pointer = Some(point); i.pressed = true; i.down = true; }));
    rig.frame(Some(&|i| { i.pointer = Some(point); i.released = true; i.down = false; }));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text, None,
        "moving to a control cancels the terminal's active composition");
    rig.frame(Some(&|i| i.preedit.clear()));
    rig.frame(Some(&|i| { i.keys.push(cpui::Key::Enter); i.preedit.push_str("button"); }));
    rig.pump(2);
    assert_eq!(rig.app.tab_clicks.get(), 2, "pointer and Enter activate the button");
    assert_ne!(rig.probe(PANE_A).ime_text.as_deref(), Some("button"),
        "composition owned by a button must not reach the terminal");
    rig.frame(Some(&|i| i.preedit.clear()));
    rig.focus(PANE_A);
    rig.pump(2);
    rig.frame(Some(&|i| i.preedit.push_str("returned")));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text.as_deref(), Some("returned"),
        "clicking the terminal restores its input");
}

#[test]
fn switching_panes_cancels_the_previous_ime_without_committing() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    rig.focus(PANE_A);
    rig.frame(Some(&|i| i.preedit.push_str("old composition")));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text.as_deref(), Some("old composition"));
    assert!(rig.probe(PANE_A).ime_anchor.is_some());

    rig.app.focus = Some(("local".into(), "p2".into()));
    rig.frame(Some(&|i| i.preedit.clear()));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text, None);
    assert_eq!(rig.probe(PANE_A).ime_anchor, None);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, 0);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, 0);

    rig.frame(Some(&|i| i.text.push_str("fresh")));
    rig.pump(3);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, 0);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, b"fresh".len());
}

#[test]
fn hiding_the_focused_pane_cancels_ime_and_blocks_stale_focus_input() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    rig.focus(PANE_A);
    rig.frame(Some(&|i| i.preedit.push_str("old composition")));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text.as_deref(), Some("old composition"));
    assert!(rig.probe(PANE_A).ime_anchor.is_some());

    rig.app.shown = vec![PANE_B.into()];
    rig.frame(Some(&|i| i.preedit.clear()));
    rig.frame(Some(&|i| i.text.push_str("hidden")));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).ime_text, None);
    assert_eq!(rig.probe(PANE_A).ime_anchor, None);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, 0);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, 0);

    rig.app.shown = vec![PANE_A.into(), PANE_B.into()];
    rig.pump(2);
    rig.frame(Some(&|i| i.text.push_str("fresh")));
    rig.pump(3);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, b"fresh".len());
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, 0);
}

/// Issue #1638: the marked-text mirror is painted by the host outside
/// the scene's dirty-row tracking, so the #1236 banded-damage
/// declarations cannot see it. While a composition overlay is latched
/// the mount must declare whole-element damage (no bands), and every
/// preedit text change must bump the content revision — otherwise the
/// paint-entry hash stays identical, the renderer declares zero damage
/// and skips the frame: marked text frozen or never presented.
#[test]
fn ime_preedit_changes_invalidate_whole_element_damage() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.focus(PANE_A);
    // Dirty the grid so the banded-damage predictor has rows to
    // declare — the state every real session reaches after output.
    rig.app
        .host
        .feed_pane_data(PANE_A, b"banded damage line one\r\nbanded damage line two\r\n")
        .expect("feed");
    rig.pump(3);
    assert!(
        rig.probe(PANE_A).damage_bands > 0,
        "precondition: banded damage active before composition"
    );

    // Composition start: preedit appears, the engine latches
    // ImeAnchor/ImeView and the host mirrors the marked text.
    rig.frame(Some(&|i| i.preedit.push('あ')));
    rig.pump(4);
    let mid = rig.probe(PANE_A);
    assert_eq!(mid.ime_text.as_deref(), Some("あ"));
    assert!(mid.ime_anchor.is_some());
    assert_eq!(
        mid.damage_bands, 0,
        "composition overlay must declare whole-element damage, got {} bands",
        mid.damage_bands
    );
    assert_eq!(mid.damage_pending_rows, 0);

    // Steady-state preedit update: the mirror text changes, so the
    // mount's content revision must move — a stable revision means the
    // frame's paint hash cannot see the new marked text.
    let rev_before = mid.paint_rev;
    rig.frame(Some(&|i| i.preedit.push('い')));
    rig.pump(3);
    let updated = rig.probe(PANE_A);
    assert_eq!(updated.ime_text.as_deref(), Some("あい"));
    assert!(
        updated.paint_rev > rev_before,
        "preedit update must invalidate the mount (rev {rev_before} -> {})",
        updated.paint_rev
    );
    assert_eq!(updated.damage_bands, 0);

    // Cancel: preedit clears with no commit — the overlay latches off
    // and banded damage resumes from the retained predictor.
    rig.frame(Some(&|i| i.preedit.clear()));
    rig.pump(4);
    let after = rig.probe(PANE_A);
    assert_eq!(after.ime_text, None);
    assert!(
        after.damage_bands > 0,
        "banded damage must resume after the composition ends"
    );
}

/// Issue #1644: `composition_start` latches the IME anchor once, but
/// output moving the caret mid-composition must re-anchor the OS
/// candidate window (`CustomOptions::ime_caret`) and the preedit
/// mirror — the core re-derives the geometry every tick and the host
/// latch follows.
#[test]
fn ime_anchor_tracks_caret_motion_mid_composition() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.focus(PANE_A);
    seed_text(&mut rig, PANE_A);
    rig.frame(Some(&|i| i.preedit.push('あ')));
    rig.pump(4);
    let mid = rig.probe(PANE_A);
    assert_eq!(mid.ime_text.as_deref(), Some("あ"));
    let anchor_before = mid.ime_anchor.expect("composition latches an anchor");

    // Pane output moves the caret down a row while the composition is
    // still active — the latched anchor must follow within a few
    // frames, not wait for composition_end.
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\r\nline after composition start\r\n")
        .expect("feed");
    rig.pump(5);
    let after = rig.probe(PANE_A);
    let anchor_after = after
        .ime_anchor
        .expect("anchor stays latched through the composition");
    assert!(
        (anchor_after.y - anchor_before.y).abs() > 0.5,
        "IME anchor must track the moved caret: {anchor_before:?} -> {anchor_after:?}"
    );
    assert_eq!(
        after.ime_text.as_deref(),
        Some("あ"),
        "geometry re-emission must not wipe the mirrored marked text"
    );
}

impl Rig {
    fn new() -> Self {
        Self::with_layout(PANE_W, PANE_H, 1.0)
    }

    /// A rig whose `Offscreen` renders at `scale` — display-scale
    /// coverage (issue #1763b): snapshot pixels are device pixels,
    /// pointer input stays logical.
    fn with_scale(scale: f32) -> Self {
        Self::with_layout(PANE_W, PANE_H, scale)
    }

    /// A rig with non-default pane-cell geometry — split/resize
    /// coverage (issue #1763b).
    fn with_pane(pane_w: f32, pane_h: f32) -> Self {
        Self::with_layout(pane_w, pane_h, 1.0)
    }

    fn with_layout(pane_w: f32, pane_h: f32, scale: f32) -> Self {
        let fonts = cpui::FontSet::default();
        let off = Offscreen::with_fonts(WIN_W, WIN_H, scale, &fonts).expect("offscreen");
        Rig {
            ctx: Context::new({
                let mut theme = cpui_theme(true);
                theme.motion = 0.0;
                theme
            }),
            off,
            app: PaneRig::new(pane_w, pane_h),
            scale,
        }
    }

    /// Convert a framebuffer (device-pixel) point into the logical
    /// window coordinates `Input.pointer` expects.
    fn pointer_at_dev(&self, dev: (f32, f32)) -> (f32, f32) {
        (dev.0 / self.scale, dev.1 / self.scale)
    }

    /// One driven frame: optional injected input, then `ctx.frame`.
    fn frame(&mut self, inject: Option<&dyn Fn(&mut cpui::Input)>) {
        if let Some(f) = inject {
            self.ctx.inject_input(|input| f(input));
        }
        self.ctx.frame(&mut self.off, &mut self.app);
    }

    /// Click cell (0,0) of `pane_key` to claim host-side focus — the
    /// product's click-to-focus route.
    fn focus(&mut self, pane_key: &str) {
        let (x, y) = self.cell_point(pane_key, 0, 0);
        self.frame(Some(&|i| {
            i.pointer = Some((x, y));
            i.pressed = true;
            i.down = true;
        }));
        self.frame(Some(&|i| {
            i.pointer = Some((x, y));
            i.released = true;
            i.down = false;
        }));
        assert!(self.probe(pane_key).focused);
    }

    /// One `Shortcut::command(key)` frame + settle pumps.
    fn shortcut(&mut self, key: char) {
        self.frame(Some(&|i| i.shortcuts.push(cpui::Shortcut::command(key))));
        self.pump(3);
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

/// #1763: the two halves of a wide glyph represent a single character.
/// Locate its painted background, not the host's idea of its position.
#[test]
fn rendered_wide_drag_copies_on_release() {
    check_rendered_wide_drag(false);
}

#[test]
fn rendered_wide_drag_reverse_copies_on_shortcut() {
    check_rendered_wide_drag(true);
}

fn check_rendered_wide_drag(reverse: bool) {
    let mut rig = Rig::new();
    rig.pump(4);
    rig.app.host.set_copy_on_select(!reverse);
    rig.app.host.feed_pane_data(
        PANE_B,
        "\x1b[?25l\x1b[8;17H|\x1b[48;2;255;0;255m界\x1b[0ma\x1b[48;2;0;255;255m文\x1b[0m|".as_bytes(),
    ).unwrap();
    rig.pump(4);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let marker = |rgb| marker_extent(&before, w, rgb);
    let (l, r, y) = marker(0xff00ff);
    let (b, end, by) = marker(0x00ffff);
    assert_eq!(y, by);
    assert!(l < r && r < b && b < end);
    // Press/release inside the inner halves, not on cell boundaries.
    let tail = ((l + 3 * r) as f32 / 4.0, y as f32);
    let head = ((3 * b + end) as f32 / 4.0, by as f32);
    let (start_point, end_point) = if reverse { (head, tail) } else { (tail, head) };
    rig.frame(Some(&|i| {
        i.pointer = Some(start_point);
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&|i| {
        i.pointer = Some(end_point);
        i.down = true;
    }));
    rig.ctx.inject_input(|i| {
        i.pointer = Some(end_point);
        i.down = false;
        i.released = true;
    });
    let mut copied = rig.ctx.frame(&mut rig.off, &mut rig.app).clipboard;
    if reverse {
        assert_eq!(copied, None, "auto-copy disabled");
        let apple = cfg!(target_os = "macos");
        rig.ctx.inject_input(|i| {
            i.shortcuts.push(cpui::Shortcut {
                key: cpui::KeyCode::Char('c'),
                mods: cpui::Mods {
                    cmd: apple,
                    ctrl: !apple,
                    shift: !apple,
                    ..Default::default()
                },
            });
        });
        copied = rig.ctx.frame(&mut rig.off, &mut rig.app).clipboard;
    }
    let after = rig.off.snapshot();
    let changed = |x: usize| before[y * w + x] != after.pixels[y * w + x];
    let painted = [
        l - 3, (3 * l + r) / 4, (l + 3 * r) / 4, (r + b) / 2,
        (3 * b + end) / 4, (b + 3 * end) / 4, end + 3,
    ].map(changed);
    eprintln!("drag {start_point:?} -> {end_point:?}, markers {l}..{r}, {b}..{end}, wash {painted:?}, copied {copied:?}");
    assert_eq!(copied.as_deref(), Some("界a文"));
    assert_eq!(painted, [false, true, true, true, true, true, false]);
}

/* -------- #1763 residual matrix: rendered-pixel edge/reverse drags -------- */
//
// The cases below extend `rendered_wide_drag_*` across the rest of the
// #1763 matrix that is deterministic offscreen: wide glyphs anchored on
// each of the four grid edges, bottom-to-top (reverse) drags, rows
// mixing narrow and wide cells, and wide glyphs flush against the
// selection boundary. Every drag endpoint is derived from the painted
// framebuffer (a uniquely coloured cell background), and every expected
// clipboard string is built from the bytes this test fed — never from
// the product's own cell/selection reporting (issue #1767 contract).
//
// Deliberately excluded as non-deterministic or non-offscreen:
//   - drag during scroll: edge auto-scroll is clock-driven
//     (`tick_drag_selection(now_ms)` accumulates real frame deltas), so
//     a parked-past-the-edge drag does not produce a reproducible
//     viewport here;
//   - split/resize and display scale: the rig's pane geometry and the
//     `Offscreen` scale are fixed constants — covering them needs the
//     live/native legs;
//   - native real input and the v0.10.6 comparison: manual evidence on
//     the issue, not unit-test material.

/// Painted extent of a solid cell-background colour in the
/// framebuffer — `(left, right_exclusive, mid_y)` in window pixels.
/// Returns the same triple the inline `marker` closure in
/// `check_rendered_wide_drag` used to compute.
fn marker_extent(pixels: &[u32], width: usize, rgb: u32) -> (usize, usize, usize) {
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for (i, pixel) in pixels.iter().enumerate() {
        if pixel & 0xffffff == rgb {
            xs.push(i % width);
            ys.push(i / width);
        }
    }
    let l = *xs.iter().min().expect("marker colour not painted");
    let r = *xs.iter().max().unwrap() + 1;
    let y = (ys.iter().min().unwrap() + ys.iter().max().unwrap()) / 2;
    (l, r, y)
}

/// The `f`-fraction point inside a marker's painted x-extent, at the
/// marker's mid-height — `0.25`/`0.75` land in the left/right half of a
/// wide glyph, `0.5` centres a narrow cell.
fn mark_point(l: usize, r: usize, y: usize, f: f32) -> (f32, f32) {
    (l as f32 + (r - l) as f32 * f, y as f32)
}

/// Pixel `(x, y)` differs between the before/after snapshots.
fn px_changed(before: &[u32], after: &[u32], w: usize, x: usize, y: usize) -> bool {
    before[y * w + x] != after[y * w + x]
}

/// One select drag: press at `start`, drag to `end`, release. Returns
/// the clipboard payload the release committed (`None` when
/// copy-on-select is off or nothing was selected).
fn drag_commit(rig: &mut Rig, start: (f32, f32), end: (f32, f32)) -> Option<String> {
    rig.frame(Some(&|i| {
        i.pointer = Some(start);
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&|i| {
        i.pointer = Some(end);
        i.down = true;
    }));
    rig.ctx.inject_input(|i| {
        i.pointer = Some(end);
        i.released = true;
        i.down = false;
    });
    rig.ctx.frame(&mut rig.off, &mut rig.app).clipboard
}

/// Feed `segments` onto grid `row` (1-based) starting at column 1.
/// A segment with `Some(rgb)` (`0xRRGGBB`) paints that background
/// across its whole cell span so the framebuffer reports the segment's
/// painted extent; `None` leaves the theme background (used for
/// unmarked filler whose text still counts toward copied content).
fn feed_marked_row(rig: &mut Rig, pane_key: &str, row: u32, segments: &[(&str, Option<u32>)]) {
    let mut data = format!("\x1b[?25l\x1b[{row};1H").into_bytes();
    for (text, rgb) in segments {
        match rgb {
            Some(rgb) => data.extend_from_slice(
                format!(
                    "\x1b[48;2;{};{};{}m{text}\x1b[0m",
                    (rgb >> 16) & 0xff,
                    (rgb >> 8) & 0xff,
                    rgb & 0xff
                )
                .as_bytes(),
            ),
            None => data.extend_from_slice(text.as_bytes()),
        }
    }
    rig.app
        .host
        .feed_pane_data(pane_key, &data)
        .expect("feed marked row");
    rig.pump(4);
}

/// #1763 matrix — top edge: the drag anchors inside the left half of a
/// wide glyph on the first grid row and runs down two rows. The glyph
/// must copy and wash whole even though the anchor lands on its head
/// cell at the viewport's top boundary.
#[test]
fn rendered_wide_drag_top_edge_copies_full_glyph() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    rig.app.host.set_copy_on_select(true);
    feed_marked_row(&mut rig, PANE_B, 1, &[
        ("界", Some(0xff00ff)),
        ("b", Some(0xff8000)),
    ]);
    feed_marked_row(&mut rig, PANE_B, 2, &[
        ("c", Some(0x00ff00)),
        ("d", Some(0x0000ff)),
        ("e", Some(0xffff00)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (dl, dr, dy) = marker_extent(&before, w, 0x0000ff);
    // Anchor inside 界's left half (head side); end inside 'd' — 'e' on
    // the same row stays outside the selection as the negative control.
    let start = mark_point(l, r, y, 0.25);
    let end = mark_point(dl, dr, dy, 0.6);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    let lines: Vec<&str> = copied.lines().collect();
    eprintln!("top-edge drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(lines, ["界b", "cd"], "top-edge wide-glyph drag copied wrong span");
    // Both halves of 界 washed; the unselected 'e' cell untouched.
    let (el, er2, ey3) = marker_extent(&before, w, 0xffff00);
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.25).0 as usize, y));
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.75).0 as usize, y));
    assert!(!px_changed(&before, &after.pixels, w, (el + er2) / 2, ey3));
}

/// #1763 matrix — bottom edge + bottom-to-top reverse drag: the press
/// anchors inside the right half (tail side) of a wide glyph on the
/// last grid row and the drag runs upward. The glyph must copy and
/// wash whole; the narrow cell after it stays outside.
#[test]
fn rendered_wide_drag_bottom_edge_reverse_copies() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    let rows = rig.probe(PANE_B).metrics.expect("metrics").rows;
    rig.app.host.set_copy_on_select(true);
    feed_marked_row(&mut rig, PANE_B, rows - 1, &[
        ("p", Some(0x00ff00)),
        ("q", Some(0x0000ff)),
        ("s", Some(0xffff00)),
    ]);
    feed_marked_row(&mut rig, PANE_B, rows, &[
        ("界", Some(0xff00ff)),
        ("z", Some(0xff8000)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (pl, pr, py) = marker_extent(&before, w, 0x00ff00);
    // Anchor on 界's tail half; drag up into 'p' on the row above.
    let start = mark_point(l, r, y, 0.75);
    let end = mark_point(pl, pr, py, 0.5);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    eprintln!("bottom-edge reverse drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(
        copied.lines().collect::<Vec<_>>(),
        ["pqs", "界"],
        "bottom-edge reverse wide-glyph drag copied wrong span"
    );
    // Both halves of 界 washed; 'z' (after the glyph) untouched.
    let (zl, zr, zy) = marker_extent(&before, w, 0xff8000);
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.25).0 as usize, y));
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.75).0 as usize, y));
    assert!(!px_changed(&before, &after.pixels, w, (zl + zr) / 2, zy));
}

/// #1763 matrix — left edge: the drag anchors inside the left half of a
/// wide glyph in column 0 and runs right across narrow cells. The
/// glyph must copy and wash whole; the narrow cell past the drag end
/// stays outside.
#[test]
fn rendered_wide_drag_left_edge_copies_full_glyph() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    rig.app.host.set_copy_on_select(true);
    feed_marked_row(&mut rig, PANE_B, 5, &[
        ("界", Some(0xff00ff)),
        ("m", Some(0x00ff00)),
        ("n", Some(0x0000ff)),
        ("o", Some(0xffff00)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (nl, nr, ny) = marker_extent(&before, w, 0x0000ff);
    // Anchor inside 界's left half; end inside 'n' — 'o' stays outside.
    let start = mark_point(l, r, y, 0.25);
    let end = mark_point(nl, nr, ny, 0.5);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    eprintln!("left-edge drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(copied.as_str(), "界mn", "left-edge wide-glyph drag copied wrong span");
    let (ol, or, oy) = marker_extent(&before, w, 0xffff00);
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.25).0 as usize, y));
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.75).0 as usize, y));
    assert!(!px_changed(&before, &after.pixels, w, (ol + or) / 2, oy));
}

/// #1763 matrix — right edge + right-to-left reverse drag: the press
/// anchors inside the right half of a wide glyph whose head sits on the
/// grid's last-but-one column, and the drag runs left across a long run
/// of narrow filler cells. The glyph must copy and wash whole even
/// though the anchor lands on its tail cell at the right boundary.
#[test]
fn rendered_wide_drag_right_edge_reverse_copies() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    let cols = rig.probe(PANE_B).metrics.expect("metrics").cols as usize;
    assert!(cols > 8, "grid too narrow for the right-edge layout: {cols}");
    rig.app.host.set_copy_on_select(true);
    // 界 occupies the last two columns; 'b'/'d' mark cells 1 and 3 so
    // the drag endpoints and the excluded left neighbour are painted.
    let filler = "a".repeat(cols - 6);
    feed_marked_row(&mut rig, PANE_B, 5, &[
        ("a", None),
        ("b", Some(0x0000ff)),
        ("a", None),
        ("d", Some(0x00ff00)),
        (filler.as_str(), None),
        ("界", Some(0xff00ff)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (dl, dr, dy) = marker_extent(&before, w, 0x00ff00);
    // Anchor on 界's tail half at the right edge; drag left into 'd'.
    let start = mark_point(l, r, y, 0.75);
    let end = mark_point(dl, dr, dy, 0.5);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    let expected = format!("d{}界", "a".repeat(cols - 6));
    eprintln!("right-edge reverse drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(copied.as_str(), expected.as_str(), "right-edge wide-glyph drag copied wrong span");
    // Both halves of 界 washed; 'b' (left of the drag end) untouched.
    let (bl, br, by) = marker_extent(&before, w, 0x0000ff);
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.25).0 as usize, y));
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.75).0 as usize, y));
    assert!(!px_changed(&before, &after.pixels, w, (bl + br) / 2, by));
}

/// #1763 matrix — mixed narrow/wide row: a drag from inside 界's left
/// half across ASCII cells and a second wide glyph (文) to an ASCII
/// endpoint must copy exactly the touched span — 界 whole, the narrow
/// cells between, 文 whole — while the narrow cells outside the drag
/// stay unselected.
#[test]
fn rendered_mixed_ascii_wide_drag_copies_exact_span() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    rig.app.host.set_copy_on_select(true);
    // cols: a=0, 界=1-2, b=3, 文=4-5, c=6, d=7
    feed_marked_row(&mut rig, PANE_B, 4, &[
        ("a", Some(0xff0000)),
        ("界", Some(0xff00ff)),
        ("b", Some(0x00ff00)),
        ("文", Some(0x00ffff)),
        ("c", Some(0xffff00)),
        ("d", Some(0xff8000)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (wl, wr, wy) = marker_extent(&before, w, 0x00ffff);
    let (cl, cr, cy) = marker_extent(&before, w, 0xffff00);
    // 界's left half → inside 'c': covers 界,b,文,c → "界b文c".
    let start = mark_point(l, r, y, 0.25);
    let end = mark_point(cl, cr, cy, 0.5);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    eprintln!("mixed drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(copied.as_str(), "界b文c", "mixed ASCII/wide drag copied wrong span");
    // 'a' and 'd' — the narrow cells flush against both selection
    // boundaries — stay unwashed; every touched cell changes.
    let (al, ar, ay) = marker_extent(&before, w, 0xff0000);
    let (dl, dr, dy) = marker_extent(&before, w, 0xff8000);
    for (l, r, yy) in [(l, r, y), (wl, wr, wy)] {
        assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, yy, 0.25).0 as usize, yy));
        assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, yy, 0.75).0 as usize, yy));
    }
    assert!(!px_changed(&before, &after.pixels, w, (al + ar) / 2, ay));
    assert!(!px_changed(&before, &after.pixels, w, (dl + dr) / 2, dy));
}

/// #1763 matrix — wide glyph flush against the selection boundary on
/// both sides: three drags over `x 界 y` prove the glyph copies whole
/// whether the gesture touches its head half, its tail half, or spans
/// the whole row, while the outer narrow cells drop out exactly at the
/// boundary.
#[test]
fn rendered_wide_drag_adjacent_ascii_boundaries() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    rig.app.host.set_copy_on_select(true);
    // cols: x=0, 界=1-2, y=3
    feed_marked_row(&mut rig, PANE_B, 6, &[
        ("x", Some(0xff0000)),
        ("界", Some(0xff00ff)),
        ("y", Some(0x00ff00)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (xl, xr, xy) = marker_extent(&before, w, 0xff0000);
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (yl, yr, yy) = marker_extent(&before, w, 0x00ff00);

    // Drag A — reverse into the glyph's head half: covered span is
    // x + 界 → "x界".
    let copied = drag_commit(
        &mut rig,
        mark_point(l, r, y, 0.25),
        mark_point(xl, xr, xy, 0.5),
    )
    .expect("copy-on-select A");
    eprintln!("boundary drag A copied {copied:?}");
    assert_eq!(copied.as_str(), "x界", "head-side boundary drag copied wrong span");

    // Drag B — forward out of the glyph's tail half: covered span is
    // 界 + y → "界y"; 'x' stays outside.
    let copied = drag_commit(
        &mut rig,
        mark_point(l, r, y, 0.75),
        mark_point(yl, yr, yy, 0.5),
    )
    .expect("copy-on-select B");
    eprintln!("boundary drag B copied {copied:?}");
    assert_eq!(copied.as_str(), "界y", "tail-side boundary drag copied wrong span");

    // Drag C — full span across the row: "x界y".
    let copied = drag_commit(
        &mut rig,
        mark_point(xl, xr, xy, 0.5),
        mark_point(yl, yr, yy, 0.5),
    )
    .expect("copy-on-select C");
    eprintln!("boundary drag C copied {copied:?}");
    assert_eq!(copied.as_str(), "x界y", "full-span boundary drag copied wrong span");

    // After drag C every marked cell is washed; snapshot deltas are
    // taken against the pre-drag frame so all three cells changed.
    let after = rig.off.snapshot();
    for (l, r, yy) in [(xl, xr, xy), (l, r, y), (yl, yr, yy)] {
        assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, yy, 0.5).0 as usize, yy));
    }
    // Both halves of 界 changed too — the wash covers the whole glyph.
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.25).0 as usize, y));
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.75).0 as usize, y));
}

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

/// Committed selection is view-side state: the DOM/GPUI legs destroy
/// it on detach (component unmount / surface.dispose), so a mount that
/// leaves the visible set must not carry the highlight back on re-show.
#[test]
fn tab_switch_drops_committed_selection() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);

    let (x1, y1) = rig.cell_point(PANE_A, 0, 1);
    let (x2, y2) = rig.cell_point(PANE_A, 12, 4);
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
    assert!(
        rig.probe(PANE_A).selection.is_some(),
        "drag did not commit a selection"
    );

    // Hide A while B stays visible — the committed selection is view
    // state and must not survive the detach.
    rig.app.shown = vec![PANE_B.to_string()];
    rig.frame(None);
    assert!(
        rig.probe(PANE_A).selection.is_none(),
        "hidden mount kept its committed selection"
    );

    // Re-showing must not resurrect the highlight.
    rig.app.shown = vec![PANE_A.to_string(), PANE_B.to_string()];
    rig.pump(2);
    assert!(rig.probe(PANE_A).selection.is_none());
}

/// Issue #1236: scene dirty rows flow into `damage_pending`, become
/// declared band rects at `mount_element`, and drain once the paint
/// they fed has run — while an unchanged frame keeps the bands stable
/// so damage tracking still skips the mount (#1180).
#[test]
fn damage_bands_track_dirty_rows_across_frames() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump(4);
    assert_eq!(
        rig.probe(PANE_A).damage_pending_rows,
        0,
        "pending rows did not drain after settling"
    );

    // New output on a far row: bands declared this pass were computed
    // from the *previous* render's dirty rows, so a row outside that
    // prediction stays pending for the next pass.
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[30;1Hfirst\r\n")
        .expect("feed pane data");
    rig.frame(None);
    rig.frame(None);
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[10;1Hsecond\r\n")
        .expect("feed pane data");
    rig.frame(None);
    let pending = rig.probe(PANE_A).damage_pending_rows;
    assert!(pending > 0, "surprise dirty rows never became pending");

    // Next pass: `mount_element` declares bands for exactly the
    // pending rows; `frame` then drains them.
    rig.frame(None);
    let p = rig.probe(PANE_A);
    assert_eq!(p.damage_pending_rows, 0, "declared rows stayed pending");
    assert!(p.damage_bands > 0, "no band rects were declared");

    // Settled: pending stays empty and the declared bands are stable,
    // so the paint-entry hash keeps skipping unchanged frames.
    rig.pump(3);
    let p = rig.probe(PANE_A);
    assert_eq!(p.damage_pending_rows, 0);
    assert!(p.damage_bands > 0);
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

/// Issue #1248: awaiting-input badge plumbing — attach data carrying a
/// bottom-row input-wait prompt surfaces through
/// `TerminalHost::awaiting_prompt`, and the next redraw clears it.
#[test]
fn awaiting_prompt_flows_through_host() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);

    // Scroll a pager prompt onto the live screen's bottom row.
    let mut data = b"\x1b[H".to_vec();
    for _ in 0..80 {
        data.extend_from_slice(b"\r\n");
    }
    data.extend_from_slice(b"--More--");
    rig.app
        .host
        .feed_pane_data(PANE_A, &data)
        .expect("feed pane data");
    rig.pump(2);
    assert_eq!(
        rig.app.host.awaiting_prompt(PANE_A).as_deref(),
        Some("--More--")
    );
    // The sibling mount stays quiet — prompts are per-pane.
    assert_eq!(rig.app.host.awaiting_prompt(PANE_B), None);

    // The app redraws after the keypress — the badge clears.
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[2J\x1b[Hnvim.txt  1,1  All")
        .expect("feed redraw");
    rig.pump(2);
    assert_eq!(rig.app.host.awaiting_prompt(PANE_A), None);
}

/// Issue #1240: a blinking cursor (DECSCUSR 5) arms
/// `blink_deadline_ms` through the real attach stream; once the arm
/// expires the host flips the phase and the core re-arms — the idle
/// `request_repaint_after` wake keeps the cycle alive. A steady style
/// (DECSCUSR 0) disarms and clears the deadline.
#[test]
fn cursor_blink_arms_fires_and_disarms() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump(2);

    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[5 qhello")
        .expect("feed pane data");
    // cursor_state reads the last frame's render state — one pass
    // renders the new style, the next tick reports BlinkArm.
    rig.pump(3);
    let armed = rig.probe(PANE_A).blink_deadline_ms;
    assert!(armed.is_some(), "BlinkArm never reached the host deadline");

    // Wait out the 530 ms arm: the deadline firing flips the phase
    // and the core re-arms, so the deadline stays populated.
    std::thread::sleep(std::time::Duration::from_millis(600));
    rig.frame(None);
    rig.frame(None);
    assert!(
        rig.probe(PANE_A).blink_deadline_ms.is_some(),
        "blink cycle did not re-arm after the phase flip"
    );

    // Steady block cursor → BlinkDisarm → deadline clears for good.
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[0 q")
        .expect("feed pane data");
    rig.pump(3);
    assert_eq!(rig.probe(PANE_A).blink_deadline_ms, None);
}

/* --------------------- keyboard focus routing (#1225) ------------------ */

/// The layout-focus hint alone must route keys — no click required.
/// Fresh launch / workspace open leaves `focused` unset today, so
/// every keystroke drops until the user clicks a pane.
#[test]
fn layout_focus_hint_routes_keys_without_click() {
    let mut rig = Rig::new();
    rig.app.focus = Some(("local".to_string(), "p1".to_string()));
    rig.pump(3);
    assert_eq!(rig.app.host.focused(), Some(PANE_A));
    assert!(rig.probe(PANE_A).focused);
    assert!(!rig.probe(PANE_B).focused);

    // A layout focus move (tab/workspace switch, pane open) retargets
    // without any pointer activity.
    rig.app.focus = Some(("local".to_string(), "p2".to_string()));
    rig.pump(2);
    assert_eq!(rig.app.host.focused(), Some(PANE_B));
    assert!(rig.probe(PANE_B).focused);
    assert!(!rig.probe(PANE_A).focused);
}

/// `activate` (click / context-menu Focus) stays authoritative while
/// the layout hint is unchanged — the click→`pane.focus` snapshot
/// round-trip must not drop the user's first keystroke.
#[test]
fn explicit_activate_survives_until_layout_confirms() {
    let mut rig = Rig::new();
    rig.app.focus = Some(("local".to_string(), "p1".to_string()));
    rig.pump(2);
    assert_eq!(rig.app.host.focused(), Some(PANE_A));

    // Click pane B while the snapshot still reports p1 focused.
    rig.app
        .host
        .activate(&rig.app.bridge, "local", "p2");
    rig.pump(3);
    assert_eq!(
        rig.app.host.focused(),
        Some(PANE_B),
        "explicit activate was overridden by a stale layout hint"
    );

    // The snapshot catches up — same key, still consistent.
    rig.app.focus = Some(("local".to_string(), "p2".to_string()));
    rig.pump(2);
    assert_eq!(rig.app.host.focused(), Some(PANE_B));
}

/// Losing layout focus (settings route, no focused pane) releases the
/// keyboard target instead of leaving it on a stale mount.
#[test]
fn cleared_layout_focus_releases_keyboard() {
    let mut rig = Rig::new();
    rig.app.focus = Some(("local".to_string(), "p1".to_string()));
    rig.pump(2);
    assert_eq!(rig.app.host.focused(), Some(PANE_A));

    rig.app.focus = None;
    rig.pump(2);
    assert_eq!(rig.app.host.focused(), None);
    assert!(!rig.probe(PANE_A).focused);
}

/// Issue #1215 regression: a wire `terminal_closed` (`machine_idle`
/// on a summary downgrade) marks the mount dead only while the
/// bridge's `closed_panes` mark stands. The #644 revival triggers —
/// here `clear_closed`, the view-side half of ready/detail-upgrade/
/// offline→online — must revive the badge, or the pane stays bricked
/// (`terminal closed: machine_idle`) even though the attach
/// resubscribes and the PTY is alive. Before the fix `dead` was
/// sticky: `feed_closed` set it once and nothing ever cleared it.
#[test]
fn machine_idle_close_revives_when_closed_mark_clears() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);

    // The pair a real `terminal_closed` frame produces: the bridge's
    // closed mark plus the queued inbound close.
    rig.app.bridge.mark_closed("local", "p1", "machine_idle");
    rig.app
        .host
        .feed_pane_closed(PANE_A, Some("machine_idle".into()))
        .expect("feed pane closed");
    rig.pump(2);
    assert_eq!(
        rig.app.host.dead_reason(PANE_A).as_deref(),
        Some("machine_idle"),
        "wire close must surface the dead badge while the mark stands"
    );

    // A second close reason overwrites like the wire would.
    rig.app
        .host
        .feed_pane_closed(PANE_A, Some("attached client".into()))
        .expect("feed pane closed");
    rig.pump(1);
    assert_eq!(
        rig.app.host.dead_reason(PANE_A).as_deref(),
        Some("attached client")
    );

    // Revival trigger clears the bridge mark → the next host frame
    // reconciles the mount dead state and the badge lifts.
    rig.app.bridge.clear_closed("local", "p1");
    rig.pump(2);
    assert!(
        !rig.app.host.is_dead(PANE_A),
        "dead badge survived the closed_panes revival clear"
    );
    assert!(rig.app.host.dead_reason(PANE_A).is_none());
}

/// Companion negative: while the closed mark still stands the badge
/// must NOT lift — a merely resubscribed attach does not resurrect a
/// pane the bridge still reports closed.
#[test]
fn dead_badge_holds_while_closed_mark_stands() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);

    rig.app.bridge.mark_closed("local", "p1", "machine_idle");
    rig.app
        .host
        .feed_pane_closed(PANE_A, Some("machine_idle".into()))
        .expect("feed pane closed");
    // Several frames of resubscribe attempts — the mark keeps the
    // badge up (the server re-closes a genuinely dead pane the same
    // way, so this matches the TS `closedPanes` contract).
    rig.pump(4);
    assert_eq!(
        rig.app.host.dead_reason(PANE_A).as_deref(),
        Some("machine_idle")
    );
}

#[test]
fn terminal_font_shortcuts_remeasure_resize_and_reset_without_pty_input() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);
    rig.focus(PANE_A);
    let baseline = rig.probe(PANE_A);
    let initial = baseline.metrics.unwrap();
    let wire_start = baseline.outbox.len();

    rig.shortcut('=');
    let larger = rig.probe(PANE_A);
    let metrics = larger.metrics.unwrap();
    assert!(metrics.cell_w > initial.cell_w);
    assert!(metrics.cell_h > initial.cell_h);
    assert!(metrics.cols < initial.cols);
    assert!(metrics.rows < initial.rows);
    assert_eq!(larger.rect, baseline.rect);
    let content = |text: &str| {
        text.lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert!(!content(&baseline.visible_text).is_empty());
    assert_eq!(
        content(&larger.visible_text),
        content(&baseline.visible_text)
    );
    let frames = &larger.outbox[wire_start..];
    assert!(frames.iter().any(|f| f["type"] == "terminal_resize"));
    assert!(!frames.iter().any(|f| f["type"] == "terminal_input"));
    assert_eq!(rig.probe(PANE_B).metrics.unwrap().cell_w, initial.cell_w);

    rig.shortcut('-');
    let smaller = rig.probe(PANE_A).metrics.unwrap();
    assert_eq!(smaller.cell_w, initial.cell_w);
    assert_eq!(smaller.cell_h, initial.cell_h);
    rig.shortcut('+');
    assert!(rig.probe(PANE_A).metrics.unwrap().cell_w > initial.cell_w);
    rig.shortcut('0');
    let reset = rig.probe(PANE_A).metrics.unwrap();
    assert_eq!(reset.cell_w, initial.cell_w);
    assert_eq!(reset.cell_h, initial.cell_h);
    assert_eq!((reset.cols, reset.rows), (initial.cols, initial.rows));
}

#[test]
fn terminal_font_adjustment_is_pane_local_and_survives_hiding() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    rig.focus(PANE_A);
    rig.shortcut('=');
    let a_size = rig.probe(PANE_A).metrics.unwrap().cell_w;
    rig.app.shown = vec![PANE_B.into()];
    rig.pump(2);
    rig.focus(PANE_B);
    let b_size = rig.probe(PANE_B).metrics.unwrap().cell_w;
    assert!(b_size < a_size);
    rig.shortcut('=');
    rig.app.shown = vec![PANE_A.into(), PANE_B.into()];
    rig.pump(3);
    rig.focus(PANE_A);
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, a_size);
    rig.shortcut('0');
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, b_size);
    assert_eq!(rig.probe(PANE_B).metrics.unwrap().cell_w, a_size);
}

#[test]
fn terminal_font_shortcuts_do_not_run_through_overlays_or_ime() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.focus(PANE_A);
    let initial = rig.probe(PANE_A).metrics.unwrap().cell_w;
    rig.app.host.overlay_open = true;
    rig.shortcut('=');
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, initial);
    rig.app.host.overlay_open = false;
    rig.app.host.suppress_input = true;
    rig.shortcut('=');
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, initial);
    rig.app.host.suppress_input = false;
    rig.frame(Some(&|i| {
        i.preedit = "composition".into();
        i.shortcuts.push(cpui::Shortcut::command('='));
    }));
    rig.pump(3);
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, initial);
}

#[test]
fn repeated_font_shortcuts_saturate_and_reset() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.focus(PANE_A);
    let initial = rig.probe(PANE_A).metrics.unwrap().cell_w;
    rig.frame(Some(&|i| {
        i.shortcuts
            .extend((0..300).map(|_| cpui::Shortcut::command('=')));
    }));
    rig.pump(3);
    let maximum = rig.probe(PANE_A).metrics.unwrap().cell_w;
    assert!(maximum > initial);
    rig.shortcut('=');
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, maximum);
    rig.frame(Some(&|i| {
        i.shortcuts
            .extend((0..300).map(|_| cpui::Shortcut::command('-')));
    }));
    rig.pump(3);
    let minimum = rig.probe(PANE_A).metrics.unwrap().cell_w;
    assert!(minimum > 0.0 && minimum < initial);
    rig.shortcut('-');
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, minimum);
    rig.shortcut('0');
    assert_eq!(rig.probe(PANE_A).metrics.unwrap().cell_w, initial);
}

/// Issue #1243: the find bar's host lifecycle — open seeds the saved
/// needle and runs the engine search, a needle edit re-queries and
/// refreshes the counter on the next frame, close clears the engine
/// highlights while keeping the query for the next open, and step
/// walks matches without disturbing the count.
#[test]
fn find_bar_open_edit_step_close_reopen() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    seed_text(&mut rig, PANE_A);

    // Fresh open: empty needle, zero matches, engine query live.
    rig.app.host.open_find(PANE_A);
    assert!(rig.app.host.find_open(PANE_A));
    assert_eq!(rig.app.host.find_matches(PANE_A), 0);

    // Edit through the same Rc cell the bar's `ui.text_input` writes;
    // the next `host.frame` diffs it against `applied` and re-searches.
    {
        let needle = rig.app.host.find_needle(PANE_A).expect("needle cell");
        *needle.borrow_mut() = "alpha".to_string();
    }
    rig.pump(2);
    let matches = rig.app.host.find_matches(PANE_A);
    assert!(matches > 0, "expected matches for 'alpha', got {matches}");

    // Enter/Shift+Enter and the ↑/↓ buttons — stepping must not error
    // or change the reported count.
    rig.app.host.find_step(PANE_A, "newer");
    rig.app.host.find_step(PANE_A, "older");
    rig.pump(1);
    assert_eq!(rig.app.host.find_matches(PANE_A), matches);

    // Close clears the engine highlights; the needle survives like
    // the Electron `searchNeedle` state.
    rig.app.host.close_find(PANE_A);
    assert!(!rig.app.host.find_open(PANE_A));
    rig.pump(1);
    assert!(
        rig.app.host.find_needle(PANE_A).is_none(),
        "closed bar still exposes its needle cell"
    );

    // Reopen restores the needle AND re-runs the search, so the
    // counter and highlights are live without waiting for an edit.
    rig.app.host.open_find(PANE_A);
    assert!(rig.app.host.find_open(PANE_A));
    assert_eq!(
        rig.app
            .host
            .find_needle(PANE_A)
            .expect("needle cell")
            .borrow()
            .as_str(),
        "alpha"
    );
    rig.pump(1);
    assert_eq!(rig.app.host.find_matches(PANE_A), matches);
}

/// Issue #1016: DECSET 1004 focus reporting — the click-to-focus
/// model's equivalent of the Electron `.ghostty-input` focus/blur
/// listeners. The surface emits CSI I / CSI O (3 bytes each) only on
/// keyboard-ownership transitions, and only while the pane's program
/// enabled mode 1004. The isolated bridge never grants the writable
/// role, so reports queue on the observe-role egress — the probe's
/// `egress_pending_bytes` is the pre-promotion evidence.
#[test]
fn focus_reporting_follows_keyboard_ownership() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    // Pane A's program enables focus reporting; B stays in the
    // mode-1004-off default.
    rig.app
        .host
        .feed_pane_data(PANE_A, b"\x1b[?1004h")
        .expect("feed pane data");
    rig.pump(2);
    let base_a = rig.probe(PANE_A).egress_pending_bytes;
    let base_b = rig.probe(PANE_B).egress_pending_bytes;

    // Nothing owns the keyboard yet — steady frames emit nothing.
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, base_a);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, base_b);

    // Click-focus A → one focus-in report (CSI I, 3 bytes) queued.
    rig.focus(PANE_A);
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, base_a + 3);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, base_b);

    // Steady state — no repeated reports.
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, base_a + 3);

    // Focus moves to B → A reports blur (CSI O); B's surface never
    // enabled 1004 so nothing queues on it.
    rig.focus(PANE_B);
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, base_a + 6);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, base_b);

    // An overlay owns the keyboard → blur; release → focus-in. B has
    // 1004 off so its queue never moves.
    rig.app.host.overlay_open = true;
    rig.pump(2);
    rig.app.host.overlay_open = false;
    rig.pump(2);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, base_b);

    // Same overlay cycle on the 1004 mount: +3 blur, +3 focus-in.
    rig.focus(PANE_A);
    rig.pump(2);
    let focused_a = rig.probe(PANE_A).egress_pending_bytes;
    rig.app.host.overlay_open = true;
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 3);
    rig.app.host.overlay_open = false;
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 6);

    let button = rig.ctx.accessibility().nodes.into_iter().find_map(|(_, node)| {
        (node.role() == Role::Button && node.label() == Some("Tab A"))
            .then(|| node.bounds()).flatten()
    }).expect("Tab A button");
    let point = ((button.x0 + button.x1) as f32 / 2.0, (button.y0 + button.y1) as f32 / 2.0);
    rig.frame(Some(&|i| { i.pointer = Some(point); i.pressed = true; i.down = true; }));
    rig.frame(Some(&|i| { i.pointer = Some(point); i.released = true; i.down = false; }));
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 9,
        "a focused control sends the terminal its focus-out report");
    rig.focus(PANE_A);
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 12,
        "returning to the terminal sends focus-in");
    rig.app.host.suppress_input = true;
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 12,
        "a transient app chord does not report focus loss");
    rig.app.host.suppress_input = false;
    rig.app.host.modal_owns_input = true;
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 15,
        "a modal reports focus-out");
    rig.app.host.modal_owns_input = false;
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 18,
        "closing a modal reports focus-in");

    // A focused text widget (find bar input) owns the keyboard the
    // same way — the app latches `Ui::focused_text` into
    // `set_focused_text` during input handling because the live
    // `editables` registry is not yet repopulated mid-render.
    rig.app.host.set_focused_text(true);
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 21);
    rig.app.host.set_focused_text(false);
    rig.pump(2);
    assert_eq!(rig.probe(PANE_A).egress_pending_bytes, focused_a + 24);
    assert_eq!(rig.probe(PANE_B).egress_pending_bytes, base_b);
    // NB: this rig mounts bare `TerminalHost`s — it does not render
    // the shell's find bar, so the real `text_input(autofocus)` →
    // `Ui::focused_text` → latch path is only exercised by the live
    // leg (`focus_reporting.decset_1004`).
}

// Kitty APC → DrawImage → painted pixels (issue #1419): a 32x24
// solid-red direct-medium transmission must land inside the mount
// rect. Runs the whole engine→scene→painter path without a live
// session — the live leg's `kitty.draw_image` check covers the same
// contract end to end.
#[test]
fn kitty_apc_paints_pixels() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    // 32x24 RGB red, f=24, base64 payload, a=T transmit+display.
    let raw: Vec<u8> = [255u8, 0, 0].repeat(32 * 24);
    let b64 = herdr_bridge::base64_encode(&raw);
    let mut apc = b"\x1b_Ga=T,t=d,f=24,s=32,v=24;".to_vec();
    apc.extend_from_slice(b64.as_bytes());
    apc.extend_from_slice(b"\x1b\\");
    rig.app.host.feed_pane_data(PANE_A, &apc).expect("feed apc");
    for _ in 0..10 {
        rig.frame(None);
    }
    let probe = rig.probe(PANE_A);
    let rect = probe.rect.expect("rect");
    let snap = rig.off.snapshot();
    let (x0, y0) = ((rect.x) as u32, (rect.y) as u32);
    let (x1, y1) = ((rect.x + rect.w) as u32, (rect.y + rect.h) as u32);
    let sw = snap.width as usize;
    let mut red = 0u64;
    for y in y0..y1.min(snap.height) {
        for x in x0..x1.min(snap.width) {
            let px = snap.pixels[y as usize * sw + x as usize];
            let (r, g, b) = ((px >> 16) & 0xff, (px >> 8) & 0xff, px & 0xff);
            if r > 200 && g < 60 && b < 60 {
                red += 1;
            }
        }
    }
    assert!(red > 500, "expected kitty image pixels, got {red}");
}

/* --------------------- batched-edge positions (#1181) ------------------ */

/// The production failure mode the reopen report describes: the winit
/// adapter batches several OS events into one frame, so a gesture's
/// press, intermediate moves and release can all land in a single
/// `Input`. `pointer` then holds only the *latest* position — without
/// `pointer_edges` the down edge anchors wherever the cursor had
/// already drifted, and the committed selection starts at the wrong
/// cell ("press→held motion→release→commit が成立していない").
#[test]
fn batched_gesture_keeps_edge_positions() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);

    let (ax, ay) = rig.cell_point(PANE_A, 0, 1);
    let (bx, by) = rig.cell_point(PANE_A, 10, 3);
    let (cx, cy) = rig.cell_point(PANE_A, 20, 5);

    // Frame 1 — press at A while the cursor has already drifted to B
    // in the same batch: `pointer` is B, the edge records A.
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.pressed = true;
        i.down = true;
        i.pointer_edges.push(cpui::PointerEdge {
            button: cpui::PointerButton::Primary,
            down: true,
            pos: Some((ax, ay)),
        });
    }));
    assert!(rig.probe(PANE_A).drag_active, "batched press did not start a drag");

    // The coalesced motion continues the drag at B.
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.down = true;
    }));

    // Frame 2 — release at C; the edge records C.
    rig.frame(Some(&move |i| {
        i.pointer = Some((cx, cy));
        i.released = true;
        i.down = false;
        i.pointer_edges.push(cpui::PointerEdge {
            button: cpui::PointerButton::Primary,
            down: false,
            pos: Some((cx, cy)),
        });
    }));
    let p = rig.probe(PANE_A);
    assert!(!p.drag_active, "batched release left the drag in flight");
    let sel = p.selection.expect("batched drag committed no selection");
    // Anchor must be the press cell (0,1) — pre-fix the down edge was
    // delivered at the drifted position (10,3).
    assert!(
        sel.start.x <= 1 && sel.start.y == 1,
        "selection anchored at {:?}, expected the press cell ~(0,1)",
        sel.start
    );
    assert!(
        sel.end.x >= 19,
        "selection ended at {:?}, expected near the release cell (20,5)",
        sel.end
    );
}

/// Same batching at the widget layer: press lands on "Tab A" while
/// the frame's pointer already sits on "Tab B". The click must
/// activate the press-position widget — pre-fix `active`/`clicked`
/// both resolved at the latest pointer, so the wrong tab fired (or
/// the press was swallowed when press and release straddled widgets).
#[test]
fn batched_press_release_clicks_press_position_widget() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);

    // Tab strip centers (y < TAB_H): "Tab A" ≈ x30, "Tab B" ≈ x95.
    let (ax, ay) = (30.0_f32, TAB_H / 2.0);
    let (bx, by) = (95.0_f32, TAB_H / 2.0);

    // Press on A, pointer already at B — one batched frame.
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.pressed = true;
        i.down = true;
        i.pointer_edges.push(cpui::PointerEdge {
            button: cpui::PointerButton::Primary,
            down: true,
            pos: Some((ax, ay)),
        });
    }));
    // Release back on A — pointer still reports B.
    rig.frame(Some(&move |i| {
        i.pointer = Some((bx, by));
        i.released = true;
        i.down = false;
        i.pointer_edges.push(cpui::PointerEdge {
            button: cpui::PointerButton::Primary,
            down: false,
            pos: Some((ax, ay)),
        });
    }));
    assert_eq!(
        rig.app.tab_last.get(),
        0,
        "batched click activated tab {} instead of the press-position tab 0",
        rig.app.tab_last.get()
    );
}

/// The extreme batch: press, drag and release all inside ONE frame —
/// `pointer` is the release position, `down` already false. Both
/// edges replay at their recorded positions so the selection still
/// spans press→release instead of collapsing to a point.
#[test]
fn single_frame_gesture_keeps_both_edge_positions() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    rig.pump_metrics(PANE_B);
    seed_text(&mut rig, PANE_A);

    let (ax, ay) = rig.cell_point(PANE_A, 0, 1);
    let (cx, cy) = rig.cell_point(PANE_A, 20, 5);

    rig.frame(Some(&move |i| {
        i.pointer = Some((cx, cy));
        i.pressed = true;
        i.released = true;
        i.down = false;
        i.pointer_edges.push(cpui::PointerEdge {
            button: cpui::PointerButton::Primary,
            down: true,
            pos: Some((ax, ay)),
        });
        i.pointer_edges.push(cpui::PointerEdge {
            button: cpui::PointerButton::Primary,
            down: false,
            pos: Some((cx, cy)),
        });
    }));
    let p = rig.probe(PANE_A);
    assert!(!p.drag_active, "single-frame gesture left a drag in flight");
    let sel = p.selection.expect("single-frame gesture committed no selection");
    assert!(
        sel.start.x <= 1 && sel.start.y == 1,
        "selection anchored at {:?}, expected the press cell ~(0,1)",
        sel.start
    );
    assert!(
        sel.end.x >= 19,
        "selection ended at {:?}, expected near the release cell (20,5)",
        sel.end
    );
}

/* ----------------------------- issue #1652 ---------------------------- */

/// Issue #1652: with the host scrolled (`pane.scroll_changed` →
/// `offset_from_bottom` ≫ 0) and the engine holding no scrollback —
/// herdr's attach stream delivers viewport snapshots, not
/// scrollback-building bytes — drag-selection must still map pointer
/// rows onto the displayed engine rows instead of collapsing every
/// row onto kept-row 0.
#[test]
fn select_while_host_scrolled_without_engine_scrollback() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_A);
    let rows = rig.probe(PANE_A).metrics.unwrap().rows;

    // Viewport-snapshot bytes: absolute row writes, nothing scrolls
    // off — `scrollback` stays 0 and `viewport_top` stays 0, exactly
    // like the live attach stream.
    let mut data = b"\x1b[2J\x1b[H".to_vec();
    for row in 0..rows {
        data.extend_from_slice(format!("\x1b[{};1Hsnap-{row:02}\r", row + 1).as_bytes());
    }
    rig.app
        .host
        .feed_pane_data(PANE_A, &data)
        .expect("feed pane data");
    rig.pump(2);

    // Arm the host scroll: 40 rows above the bottom.
    rig.app
        .bridge
        .note_pane_scroll_for_test("local", "p1", 40, 74, rows);
    rig.pump(3);

    let (x1, y1) = rig.cell_point(PANE_A, 1, 1);
    let (x2, y2) = rig.cell_point(PANE_A, 12, 3);

    rig.frame(Some(&move |i| {
        i.pointer = Some((x1, y1));
        i.pressed = true;
        i.down = true;
    }));
    rig.pump(1);
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.down = true;
    }));
    rig.pump(1);
    rig.frame(Some(&move |i| {
        i.pointer = Some((x2, y2));
        i.released = true;
        i.down = false;
    }));
    rig.pump(3);

    let p = rig.probe(PANE_A);
    let sel = p.selection.expect("scrolled drag committed no selection");
    let text = p.selection_text.clone().unwrap_or_default();
    assert!(
        text.contains("snap-02"),
        "selection must reach the dragged-to rows, got sel={sel:?} text={text:?}"
    );
}

/* -------- #1763b residual matrix: ASCII baseline, scroll, geometry -------- */
//
// The #1773/#1778 rendered-pixel cases cover wide glyphs on a fixed
// 1.0-scale, full-size, scrollback-free rig. The #1763 audit leftover
// asks whether the *ordinary ASCII* drag has its own coordinate
// mismatch (the wide-glyph fix alone cannot explain a normal-drag
// report), and whether the same rendered-pixel → pointer → wash →
// clipboard chain holds under scroll, resize/split geometry and
// non-1.0 display scale. Every expectation below is derived from the
// bytes this test fed and the painted framebuffer — never from the
// product's own cell/selection reporting (issue #1767 contract).
//
// Deliberately excluded (need real OS input or native legs — do not
// fake coverage here):
//   - OS-level drag autoclass/scroll: edge auto-scroll is clock-driven
//     (`tick_drag_selection(now_ms)` accumulates real frame deltas);
//   - native window scale factors / split drag handles: the offscreen
//     rig can vary `Offscreen` scale and pane geometry, but real
//     per-monitor DPI and OS drag gestures need the live/native legs;
//   - the v0.10.6 comparison build: a second full dependency build did
//     not fit the disk budget for this ticket (see PR body).

/// #1763b — ASCII baseline, forward single-row drag. If plain ASCII
/// selection shows its own offset the wide-glyph fix was never the
/// whole story; this is the separated comparison the audit requires.
/// Endpoints come from painted cell backgrounds; expectations from the
/// fed bytes; the wash is verified per-cell against the framebuffer.
#[test]
fn rendered_ascii_drag_copies_exact_cells() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    rig.app.host.set_copy_on_select(true);
    // cols: a=0 b=1 c=2 d=3 e=4 f=5 g=6 — one marked cell each.
    feed_marked_row(&mut rig, PANE_B, 4, &[
        ("a", Some(0xff0000)),
        ("b", Some(0xff4000)),
        ("c", Some(0xff8000)),
        ("d", Some(0xffc000)),
        ("e", Some(0xffff00)),
        ("f", Some(0x80ff00)),
        ("g", Some(0x00ff00)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    // Cell centres — ASCII has no head/tail halves, so 0.5 anchors
    // mid-cell exactly like a real click between glyph pixels.
    let (bl, br, by) = marker_extent(&before, w, 0xff4000);
    let (el, er, ey) = marker_extent(&before, w, 0xffff00);
    let start = mark_point(bl, br, by, 0.5);
    let end = mark_point(el, er, ey, 0.5);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    eprintln!("ascii drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(copied.as_str(), "bcde", "ASCII drag copied wrong span");
    // The wash must cover exactly b..e: every selected cell changed,
    // every flush neighbour stayed untouched — an independent
    // paint-vs-copy comparison (washed cell count == copied chars).
    for rgb in [0xff4000u32, 0xff8000, 0xffc000, 0xffff00] {
        let (l, r, y) = marker_extent(&before, w, rgb);
        assert!(
            px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.5).0 as usize, y),
            "selected cell {rgb:#x} was not washed"
        );
    }
    for rgb in [0xff0000u32, 0x80ff00, 0x00ff00] {
        let (l, r, y) = marker_extent(&before, w, rgb);
        assert!(
            !px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.5).0 as usize, y),
            "unselected cell {rgb:#x} was washed"
        );
    }
    // The direct selection-text read (engine path) must agree with
    // the copy-path clipboard payload.
    assert_eq!(
        rig.probe(PANE_B).selection_text.as_deref(),
        Some("bcde"),
        "selection text read disagrees with the copied payload"
    );
}

/// #1763b — ASCII baseline, reverse bottom-to-top drag across two
/// rows. Multi-line copy order and per-row wash are checked against
/// the fed bytes.
#[test]
fn rendered_ascii_drag_reverse_multiline() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    rig.app.host.set_copy_on_select(true);
    // row 4: a b c d ; row 5: e f g h — distinct marked cells.
    feed_marked_row(&mut rig, PANE_B, 4, &[
        ("a", Some(0xff0000)),
        ("b", Some(0xff4000)),
        ("c", Some(0xff8000)),
        ("d", Some(0xffc000)),
    ]);
    feed_marked_row(&mut rig, PANE_B, 5, &[
        ("e", Some(0xffff00)),
        ("f", Some(0x80ff00)),
        ("g", Some(0x40ff00)),
        ("h", Some(0x00ff00)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    // Anchor inside row5 'h' (bottom row), drag up-left into row4 'b'.
    let (hl, hr, hy) = marker_extent(&before, w, 0x00ff00);
    let (bl, br, by) = marker_extent(&before, w, 0xff4000);
    let start = mark_point(hl, hr, hy, 0.5);
    let end = mark_point(bl, br, by, 0.5);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    eprintln!("ascii reverse drag {start:?} -> {end:?} copied {copied:?}");
    // Covers row4 cols 1..3 ("bcd") and row5 cols 0..3 ("efgh").
    assert_eq!(copied, "bcd\nefgh", "reverse multi-row ASCII drag copied wrong span");
    // Boundary cells stay unwashed on both rows.
    let (al, ar, ay) = marker_extent(&before, w, 0xff0000);
    assert!(!px_changed(&before, &after.pixels, w, mark_point(al, ar, ay, 0.5).0 as usize, ay));
    for rgb in [0xff4000u32, 0xff8000, 0xffc000, 0xffff00, 0x80ff00, 0x40ff00, 0x00ff00] {
        let (l, r, y) = marker_extent(&before, w, rgb);
        assert!(
            px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.5).0 as usize, y),
            "selected cell {rgb:#x} was not washed"
        );
    }
}

/// #1763b — scroll coverage the earlier matrix lacked: real engine
/// scrollback (`viewport_top > 0`) plus a wide glyph whose selection
/// bounds must be resolved through the viewport offset, not assumed
/// zero. Endpoints still come from painted markers.
#[test]
fn rendered_wide_drag_with_scrollback() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    let rows = rig.probe(PANE_B).metrics.expect("metrics").rows;
    rig.app.host.set_copy_on_select(true);
    // Overflow the screen so the engine keeps scrollback and
    // `viewport_top` is nonzero — the state every scrolled session is
    // actually in (issue #436/#1652 geometry).
    let mut data = b"\x1b[H".to_vec();
    for i in 0..(rows + 12) {
        data.extend_from_slice(format!("scroll filler {i:02}\r\n").as_bytes());
    }
    rig.app
        .host
        .feed_pane_data(PANE_B, &data)
        .expect("feed scrollback");
    rig.pump(4);
    // cols: a=0, 界=1-2, b=3, c=4 on screen row 3.
    feed_marked_row(&mut rig, PANE_B, 3, &[
        ("a", None),
        ("界", Some(0xff00ff)),
        ("b", Some(0x00ff00)),
        ("c", Some(0x0000ff)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (cl, cr, cy) = marker_extent(&before, w, 0x0000ff);
    let start = mark_point(l, r, y, 0.25);
    let end = mark_point(cl, cr, cy, 0.5);
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select");
    let after = rig.off.snapshot();
    eprintln!("scrolled wide drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(
        copied.as_str(),
        "界bc",
        "wide-glyph drag with scrollback copied wrong span"
    );
    // Both halves of 界 washed through the nonzero viewport offset;
    // 'a' before the glyph and the unselected tail stay clean.
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.25).0 as usize, y));
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.75).0 as usize, y));
    let (bl, br, by) = marker_extent(&before, w, 0x00ff00);
    assert!(px_changed(&before, &after.pixels, w, mark_point(bl, br, by, 0.5).0 as usize, by));
}

/// #1763b — during-output coverage: programmatic output lands between
/// the drag's move and its release (deterministic — `feed_pane_data`
/// is synchronous, no clock involved). The scroll pushes the marked
/// row's content up and a rewrite plants known cells on the same
/// screen row; whatever libghostty-vt's selection does across that
/// scroll, the copy-path clipboard and the direct selection-text read
/// must agree, and the committed span must still cover the dragged
/// cells' current content.
#[test]
fn ascii_drag_survives_scrolling_output() {
    let mut rig = Rig::new();
    rig.pump_metrics(PANE_B);
    let rows = rig.probe(PANE_B).metrics.expect("metrics").rows;
    rig.app.host.set_copy_on_select(true);
    // Screen row 2 (1-based): A..H, one marked cell each.
    feed_marked_row(&mut rig, PANE_B, 2, &[
        ("A", Some(0xff0000)),
        ("B", Some(0xff4000)),
        ("C", Some(0xff8000)),
        ("D", Some(0xffc000)),
        ("E", Some(0xffff00)),
        ("F", Some(0x80ff00)),
        ("G", Some(0x40ff00)),
        ("H", Some(0x00ff00)),
    ]);
    let (sx, sy) = rig.cell_point(PANE_B, 0, 1);
    let (ex, ey) = rig.cell_point(PANE_B, 5, 1);
    rig.frame(Some(&move |i| {
        i.pointer = Some((sx, sy));
        i.pressed = true;
        i.down = true;
    }));
    rig.frame(Some(&move |i| {
        i.pointer = Some((ex, ey));
        i.down = true;
    }));
    // Mid-gesture output: scroll the screen up 3 rows (cursor to the
    // bottom margin, then newlines), then rewrite screen row 2 with
    // known content. Whatever the selection semantics, the result is
    // fully determined by these bytes.
    let mut data = format!("\x1b[{rows};1H").into_bytes();
    for _ in 0..3 {
        data.extend_from_slice(b"\r\n");
    }
    data.extend_from_slice(b"\x1b[2;1HZZZZZZZZZZ");
    rig.app
        .host
        .feed_pane_data(PANE_B, &data)
        .expect("feed scrolling output");
    rig.pump(3);
    rig.ctx.inject_input(|i| {
        i.pointer = Some((ex, ey));
        i.released = true;
        i.down = false;
    });
    let clipboard = rig.ctx.frame(&mut rig.off, &mut rig.app).clipboard;
    rig.pump(2);
    let p = rig.probe(PANE_B);
    let copied = p
        .selection_text
        .clone()
        .expect("scrolled drag committed no selection text");
    eprintln!("during-output drag clipboard {clipboard:?} selection_text {copied:?}");
    // libghostty-vt owns selection semantics: the anchor stays pinned
    // to its kept rows (the scrolled-up "ABCDEFGH" line, now above the
    // rewritten row) while the moving end tracks the pointer onto the
    // rewritten "ZZZZZZ" cells — the span covers the rows between.
    // Both independent read paths (copy-path clipboard and the direct
    // selection-text read) must agree on that engine-owned result.
    assert_eq!(clipboard.as_deref(), Some("ABCDEFGH\n\n\nZZZZZZ"));
    assert_eq!(copied, "ABCDEFGH\n\n\nZZZZZZ", "selection text read disagrees with clipboard");
}

/// #1763b — split/resize geometry: a narrow, short pane cell (a real
/// split layout) re-measures cols/rows; the same rendered-pixel →
/// pointer → wash → clipboard chain must hold there, including a wide
/// glyph on the bottom row.
#[test]
fn rendered_wide_drag_narrow_short_pane() {
    let mut rig = Rig::with_pane(240.0, 200.0);
    rig.pump_metrics(PANE_B);
    let m = rig.probe(PANE_B).metrics.expect("metrics");
    assert!(m.cols < 40, "pane did not narrow: {m:?}");
    rig.app.host.set_copy_on_select(true);
    let rows = m.rows;
    // Bottom row: x=0, 界=1-2, y=3, z=4.
    feed_marked_row(&mut rig, PANE_B, rows, &[
        ("x", Some(0xff0000)),
        ("界", Some(0xff00ff)),
        ("y", Some(0x00ff00)),
        ("z", Some(0x0000ff)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();
    let (l, r, y) = marker_extent(&before, w, 0xff00ff);
    let (zl, zr, zy) = marker_extent(&before, w, 0x0000ff);
    let start = mark_point(l, r, y, 0.25);
    let end = mark_point(zl, zr, zy, 0.5);
    // The bottom-row write can leave a viewport frame in flight, so
    // the release may take the #639 commit-settle path
    // (`COMMIT_SETTLE_QUIET_TICKS` = 12 quiet frames) and the
    // clipboard lands well after `pointer_up` — collect it over the
    // settle window instead of only the release frame.
    let mut copied = drag_commit(&mut rig, start, end);
    for _ in 0..20 {
        if copied.is_some() {
            break;
        }
        copied = rig.ctx.frame(&mut rig.off, &mut rig.app).clipboard;
    }
    let copied = copied.expect("copy-on-select");
    let after = rig.off.snapshot();
    eprintln!("narrow-pane drag {start:?} -> {end:?} copied {copied:?}");
    assert_eq!(copied.as_str(), "界yz", "narrow-pane wide drag copied wrong span");
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.25).0 as usize, y));
    assert!(px_changed(&before, &after.pixels, w, mark_point(l, r, y, 0.75).0 as usize, y));
    let (xl, xr, xy) = marker_extent(&before, w, 0xff0000);
    assert!(!px_changed(&before, &after.pixels, w, mark_point(xl, xr, xy, 0.5).0 as usize, xy));
}

/// #1763b — display scale: `Offscreen` at 2x rasterizes the same
/// logical layout into device pixels. Markers are located in device
/// pixels and converted back to logical pointer coordinates, so the
/// ASCII and wide-glyph chains are checked end-to-end at scale.
#[test]
fn rendered_ascii_and_wide_drag_at_scale_2() {
    let mut rig = Rig::with_scale(2.0);
    rig.pump_metrics(PANE_B);
    rig.app.host.set_copy_on_select(true);
    assert_eq!(rig.off.snapshot().width, (WIN_W * 2.0) as u32);
    // Row 3 ASCII "abcdef" (one marked cell each); row 4 "界ab".
    feed_marked_row(&mut rig, PANE_B, 3, &[
        ("a", Some(0xff0000)),
        ("b", Some(0xff4000)),
        ("c", Some(0xff8000)),
        ("d", Some(0xffc000)),
        ("e", Some(0xffff00)),
        ("f", Some(0x80ff00)),
    ]);
    feed_marked_row(&mut rig, PANE_B, 4, &[
        ("界", Some(0xff00ff)),
        ("g", Some(0x00ff00)),
        ("h", Some(0x0000ff)),
    ]);
    let w = rig.off.snapshot().width as usize;
    let before = rig.off.snapshot().pixels.to_vec();

    // ASCII leg: 'b'..'e' on row 3.
    let (bl, br, by) = marker_extent(&before, w, 0xff4000);
    let (el, er, ey) = marker_extent(&before, w, 0xffff00);
    let start = rig.pointer_at_dev(mark_point(bl, br, by, 0.5));
    let end = rig.pointer_at_dev(mark_point(el, er, ey, 0.5));
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select ascii@2x");
    eprintln!("ascii@2x drag copied {copied:?}");
    assert_eq!(copied.as_str(), "bcde", "ASCII drag at scale 2 copied wrong span");

    // Wide leg: inside 界's left half → 'h' on row 4.
    let (wl, wr, wy) = marker_extent(&before, w, 0xff00ff);
    let (hl, hr, hy) = marker_extent(&before, w, 0x0000ff);
    let start = rig.pointer_at_dev(mark_point(wl, wr, wy, 0.25));
    let end = rig.pointer_at_dev(mark_point(hl, hr, hy, 0.5));
    let copied = drag_commit(&mut rig, start, end).expect("copy-on-select wide@2x");
    let after = rig.off.snapshot();
    eprintln!("wide@2x drag copied {copied:?}");
    // 界(2 cells) + g + h → "界gh".
    assert_eq!(copied.as_str(), "界gh", "wide drag at scale 2 copied wrong span");
    // Both halves of 界 washed in device pixels.
    assert!(px_changed(&before, &after.pixels, w, mark_point(wl, wr, wy, 0.25).0 as usize, wy));
    assert!(px_changed(&before, &after.pixels, w, mark_point(wl, wr, wy, 0.75).0 as usize, wy));
}
