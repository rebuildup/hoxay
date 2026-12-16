//! `PaintOp` → `cpui::Frame` — the CPUI consumption half of the
//! `terminal-render@1` contract (issue #938). Mirrors
//! `crates/terminal-view/src/painter.rs` (the GPUI painter): same op
//! order, same baseline convention, same skip-on-unparseable semantics.
//!
//! Used from `ui.custom(..).paint(|frame| ..)` — the canvas `Painter`
//! lacks stroke/pixels, so the terminal takes the `Frame` path.

use cpui::{FontKind, Frame, Rect as CpRect};
use terminal_render::{ImageRef, PaintOp, Rect};

use super::style::{parse_color, parse_font_spec};

/// Resolves a `DrawImage` op to raw RGBA pixels. Implementations own
/// the decode/cache (kitty placement tables, background-image decode);
/// the painter only blits what it returns. `None` → op skipped.
///
/// `src` is the op's crop in *image pixels*; `alpha` its opacity —
/// implementations bake both into the returned straight-alpha RGBA
/// (cpui's `pixels_scaled` blends the alpha channel itself, unlike the
/// GPUI `paint_image` path which needs premultiplied RGB).
pub trait ImageSource {
    /// `(width, height, rgba)` of the cropped, alpha-applied image.
    fn rgba(
        &mut self,
        image: &ImageRef,
        src: Option<&Rect>,
        alpha: f64,
    ) -> Option<(u32, u32, Vec<u8>)>;

    /// Install host-decoded `background-image` pixels — the GPUI leg's
    /// `GpuiImageResolver::set_background`. Default: unsupported.
    fn set_background(&mut self, _width: u32, _height: u32, _rgba: Vec<u8>) {}

    /// Drop installed background pixels — `clear_background`.
    fn clear_background(&mut self) {}
}

/// What one `paint_ops` pass skipped — recorded so missing coverage is
/// visible instead of silently absent (AGENTS.md: no silent pass).
#[derive(Debug, Default, Clone, Copy)]
pub struct PaintStats {
    /// `draw_image` ops skipped for lack of an [`ImageSource`].
    pub images_skipped: u32,
}

fn shifted(r: &Rect, base: (f32, f32)) -> CpRect {
    CpRect::new(
        r.x as f32 + base.0,
        r.y as f32 + base.1,
        r.w as f32,
        r.h as f32,
    )
}

/// Draw `ops` (scene coordinates) onto `frame` with the scene origin at
/// `base`. `font_kind` selects the registered font stack the scene's
/// `fill_text` font strings resolve to (terminal family, not UI font).
/// `cell_h` is the scene's cell height in px — used to clamp nothing
/// today but kept for parity with the GPUI painter's signature and the
/// upcoming selection/underline passes.
///
/// `Clear` ops are no-ops: every CPUI frame repaints the whole custom
/// area, so the canvas is already "clear" (same reasoning as the GPUI
/// painter).
pub fn paint_ops<I: ImageSource + ?Sized>(
    frame: &mut Frame<'_>,
    ops: &[PaintOp],
    base: (f32, f32),
    cell_h: f64,
    font_kind: FontKind,
    images: Option<&mut I>,
) -> PaintStats {
    // The renderer clips drawing to the declared damage anyway; using
    // it as the op clip skips shaping for ops that cannot show
    // (issue #1236 — text shaping is the dominant repaint cost).
    let clip = frame
        .damage()
        .map_or_else(|| frame.bounds(), |d| frame.bounds().intersect(d));
    let mut stats = PaintStats::default();
    let mut images = images;
    for op in ops {
        if !op_may_paint(op, base, clip, cell_h) {
            continue;
        }
        paint_op(frame, op, base, font_kind, clip, &mut images, &mut stats);
    }
    stats
}

/// Whether `op` can produce pixels inside `clip` — conservative: only
/// rejects ops provably outside it, so a false positive merely costs
/// the shaping the clip would have discarded.
fn op_may_paint(op: &PaintOp, base: (f32, f32), clip: CpRect, cell_h: f64) -> bool {
    let ch = cell_h as f32;
    let hits = |r: CpRect| {
        let i = r.intersect(clip);
        i.w > 0.0 && i.h > 0.0
    };
    match op {
        PaintOp::Clear { .. } => true,
        PaintOp::FillRect { rect, .. } => hits(shifted(rect, base)),
        PaintOp::StrokeRect {
            rect,
            line_width,
            ..
        } => {
            let pad = (*line_width as f32) / 2.0 + 1.0;
            let r = shifted(rect, base);
            hits(CpRect::new(r.x - pad, r.y - pad, r.w + 2.0 * pad, r.h + 2.0 * pad))
        }
        PaintOp::FillText { y, .. } => {
            // `y` is the baseline; glyph ink can reach about a cell
            // above and below it — reject only when the whole band is
            // outside the clip.
            let by = base.1 + *y as f32;
            by + ch >= clip.y && by - ch <= clip.y + clip.h
        }
        PaintOp::DrawImage { dst, clip: op_clip, .. } => {
            let c = match op_clip {
                Some(r) => shifted(r, base).intersect(clip),
                None => clip,
            };
            hits(shifted(dst, base)) && c.w > 0.0 && c.h > 0.0
        }
    }
}

/// Paint a whole [`terminal_render::SceneFrame`] — `text` ops then
/// `overlay` ops, the compositing order every runtime uses. `images`
/// is reborrowed across both passes.
pub fn paint_frame<I: ImageSource + ?Sized>(
    frame: &mut Frame<'_>,
    scene: &terminal_render::SceneFrame,
    base: (f32, f32),
    cell_h: f64,
    font_kind: FontKind,
    mut images: Option<&mut I>,
) -> PaintStats {
    let mut stats = paint_ops(
        frame,
        &scene.text,
        base,
        cell_h,
        font_kind,
        images.as_deref_mut(),
    );
    let overlay = paint_ops(frame, &scene.overlay, base, cell_h, font_kind, images);
    stats.images_skipped += overlay.images_skipped;
    stats
}

#[allow(clippy::too_many_arguments)]
fn paint_op<I: ImageSource + ?Sized>(
    frame: &mut Frame<'_>,
    op: &PaintOp,
    base: (f32, f32),
    font_kind: FontKind,
    clip: CpRect,
    images: &mut Option<&mut I>,
    stats: &mut PaintStats,
) {
    match op {
        PaintOp::Clear { .. } => {}
        PaintOp::FillRect { rect, color, alpha } => {
            let Some(mut c) = parse_color(color) else {
                return;
            };
            c.a *= (*alpha).clamp(0.0, 1.0) as f32;
            if c.a <= 0.0 {
                return;
            }
            frame.rect(shifted(rect, base), c);
        }
        PaintOp::StrokeRect {
            rect,
            color,
            line_width,
        } => {
            let Some(c) = parse_color(color) else {
                return;
            };
            let w = (*line_width).max(0.0) as f32;
            if w <= 0.0 {
                return;
            }
            let r = shifted(rect, base);
            let shapes = cpui::Stroke::rounded_rect(r, 0.0);
            frame.stroke(&shapes, w, c, clip);
        }
        PaintOp::FillText {
            x,
            y,
            text,
            font,
            color,
            alpha,
        } => {
            if text.is_empty() {
                return;
            }
            let Some(parsed) = parse_font_spec(font, font_kind) else {
                return;
            };
            let Some(mut c) = parse_color(color) else {
                return;
            };
            c.a *= (*alpha).clamp(0.0, 1.0) as f32;
            if c.a <= 0.0 {
                return;
            }
            // `y` is already a baseline in scene px — `frame.text`
            // takes the baseline directly, no line-box inversion
            // needed (the GPUI painter converts because
            // ShapedLine::paint wants a line box top).
            frame.text(
                parsed.font,
                (*x as f32 + base.0, *y as f32 + base.1),
                text.as_str(),
                c,
                clip,
            );
        }
        PaintOp::DrawImage {
            image,
            src: op_src,
            dst,
            alpha,
            repeat,
            clip: op_clip,
        } => {
            let Some(source) = images.as_deref_mut() else {
                stats.images_skipped += 1;
                return;
            };
            let Some((w, h, rgba)) = source.rgba(image, op_src.as_ref(), *alpha) else {
                return;
            };
            if *repeat == Some(true) {
                paint_tiled_image(frame, dst, op_clip.as_ref(), base, clip, w, h, &rgba);
                return;
            }
            let area = shifted(dst, base);
            let img_clip = match op_clip {
                Some(r) => shifted(r, base).intersect(clip),
                None => clip,
            };
            frame.pixels_scaled(area, w, h, &rgba, img_clip);
        }
    }
}

/// `repeat` `DrawImage` — CSS `background-repeat`: the fitted image
/// (dst-sized) tiles across the op's clip rect, anchored at dst's
/// origin. Port of the GPUI painter's tile loop; the scene emits
/// `repeat` only for tiled `background-image`, always with a clip.
#[allow(clippy::too_many_arguments)]
fn paint_tiled_image(
    frame: &mut Frame<'_>,
    dst: &Rect,
    op_clip: Option<&Rect>,
    base: (f32, f32),
    frame_clip: CpRect,
    width: u32,
    height: u32,
    rgba: &[u8],
) {
    let Some(clip_scene) = op_clip else {
        return;
    };
    let cover = shifted(clip_scene, base).intersect(frame_clip);
    let tile = shifted(dst, base);
    let (tile_w, tile_h) = (tile.w.max(1.0), tile.h.max(1.0));
    let (x1, y1) = (cover.right(), cover.bottom());
    let mut ty = tile.y;
    while ty < y1 {
        let mut tx = tile.x;
        while tx < x1 {
            // cheap reject before the masked paint
            if tx + tile_w > cover.x && ty + tile_h > cover.y {
                frame.pixels_scaled(
                    CpRect::new(tx, ty, tile_w, tile_h),
                    width,
                    height,
                    rgba,
                    cover,
                );
            }
            tx += tile_w;
        }
        ty += tile_h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_rect_and_shifted_map_scene_coords() {
        let r = Rect {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        };
        let a = CpRect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32);
        assert_eq!((a.x, a.y, a.w, a.h), (1.0, 2.0, 3.0, 4.0));
        let b = shifted(&r, (10.0, 20.0));
        assert_eq!((b.x, b.y), (11.0, 22.0));
    }

    #[test]
    fn image_ref_variants_serialize() {
        // Guard the contract shape the painter matches on.
        let k = ImageRef::Kitty {
            id: 1,
            generation: 2,
        };
        assert!(serde_json::to_string(&k).unwrap().contains("kitty"));
    }

    #[test]
    fn op_may_paint_culls_ops_outside_damage() {
        // One 800x50 band at y=100 — ops wholly outside it skip.
        let clip = CpRect::new(0.0, 100.0, 800.0, 50.0);
        let base = (10.0, 20.0);
        let cell_h = 16.0;

        // fill_rect intersecting the band paints; one far above does not
        let hit = PaintOp::FillRect {
            rect: Rect { x: 0.0, y: 85.0, w: 100.0, h: 16.0 }, // y 105..121 abs
            color: "#fff".into(),
            alpha: 1.0,
        };
        let miss = PaintOp::FillRect {
            rect: Rect { x: 0.0, y: 0.0, w: 100.0, h: 16.0 }, // y 20..36 abs
            color: "#fff".into(),
            alpha: 1.0,
        };
        assert!(op_may_paint(&hit, base, clip, cell_h));
        assert!(!op_may_paint(&miss, base, clip, cell_h));

        // fill_text baseline inside the band paints; one cell above the
        // band's top edge still reaches into it (glyph ink), one far
        // below does not
        let text_hit = PaintOp::FillText {
            x: 0.0,
            y: 90.0, // baseline abs y=110
            text: "a".into(),
            font: "f".into(),
            color: "#fff".into(),
            alpha: 1.0,
        };
        let text_edge = PaintOp::FillText {
            x: 0.0,
            y: 78.0, // baseline abs y=98 — ink reaches to ~114
            text: "a".into(),
            font: "f".into(),
            color: "#fff".into(),
            alpha: 1.0,
        };
        let text_miss = PaintOp::FillText {
            x: 0.0,
            y: 200.0, // baseline abs y=220
            text: "a".into(),
            font: "f".into(),
            color: "#fff".into(),
            alpha: 1.0,
        };
        assert!(op_may_paint(&text_hit, base, clip, cell_h));
        assert!(op_may_paint(&text_edge, base, clip, cell_h));
        assert!(!op_may_paint(&text_miss, base, clip, cell_h));

        // clear is cheap and order-significant — never culled
        let clear = PaintOp::Clear { rect: Rect { x: 0.0, y: 0.0, w: 10.0, h: 10.0 } };
        assert!(op_may_paint(&clear, base, clip, cell_h));
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use cpui::{App, Context, CustomOptions, Offscreen, Sizing, Ui};
    use terminal_render::Rect as SceneRect;

    /// Minimal app that paints a fixed op list through `paint_ops` —
    /// the Offscreen smoke render for the interpreter (issue #938).
    struct SmokeApp {
        ops: Vec<PaintOp>,
        images: Option<Box<dyn ImageSource>>,
    }

    impl App for SmokeApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.custom(0, Sizing::FILL, Sizing::FILL, CustomOptions::new());
        }

        fn paint(&mut self, _tag: u32, frame: &mut Frame<'_>, _rect: cpui::Rect) {
            paint_ops::<dyn ImageSource>(
                frame,
                &self.ops,
                (0.0, 0.0),
                16.0,
                FontKind::Mono,
                self.images.as_deref_mut(),
            );
        }
    }

    #[test]
    fn fill_rect_and_text_reach_the_frame() {
        let ops = vec![
            PaintOp::FillRect {
                rect: SceneRect {
                    x: 0.0,
                    y: 0.0,
                    w: 200.0,
                    h: 100.0,
                },
                color: "#102030".into(),
                alpha: 1.0,
            },
            PaintOp::FillRect {
                rect: SceneRect {
                    x: 10.0,
                    y: 10.0,
                    w: 40.0,
                    h: 16.0,
                },
                color: "#ff0000".into(),
                alpha: 1.0,
            },
            PaintOp::FillText {
                x: 4.0,
                y: 14.0,
                text: "hi".into(),
                font: "12px Menlo".into(),
                color: "#ffffff".into(),
                alpha: 1.0,
            },
        ];
        let mut app = SmokeApp { ops, images: None };
        let mut ctx = Context::new(crate::story_app::cpui_theme(true));
        let mut off = Offscreen::new(200.0, 100.0, 1.0).expect("offscreen");
        ctx.frame(&mut off, &mut app);
        let snap = off.snapshot();
        // The accent rect must paint its exact colour at its centre.
        let px = |x: u32, y: u32| -> u32 { snap.pixels[(y * snap.width + x) as usize] };
        // Snapshot pixels are 0xAARRGGBB.
        let got = px(20, 18);
        let (r, g, b) = ((got >> 16) & 0xff, (got >> 8) & 0xff, got & 0xff);
        assert!(r > 200 && g < 60 && b < 60, "accent pixel was {got:#x}");
        // Background pixel at a corner away from the accent rect.
        let bg = px(190, 90);
        // Background #102030: B=0x30 dominant over R=0x10.
        assert!(bg & 0xff > ((bg >> 16) & 0xff), "bg pixel was {bg:#x}");
        assert_ne!(bg, got, "background did not paint distinctly");
    }

    /// `ui.custom` element that repaints a solid colour, optionally
    /// declaring element-local `damage_rects` (issue #1236).
    struct DamageApp {
        rev: u64,
        color: u32,
        damage: Vec<cpui::Rect>,
    }

    impl App for DamageApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.custom(
                0,
                Sizing::FILL,
                Sizing::FILL,
                CustomOptions::new()
                    .opaque()
                    .revision(self.rev)
                    .damage_rects(self.damage.clone()),
            );
        }

        fn paint(&mut self, _tag: u32, frame: &mut Frame<'_>, rect: cpui::Rect) {
            frame.rect(rect, cpui::Color::hex(self.color));
        }
    }

    /// 4×4 solid-red image for the `DrawImage` ops below.
    struct SolidImage;

    impl ImageSource for SolidImage {
        fn rgba(
            &mut self,
            _image: &ImageRef,
            _src: Option<&Rect>,
            _alpha: f64,
        ) -> Option<(u32, u32, Vec<u8>)> {
            Some((4, 4, [255, 0, 0, 255].repeat(16)))
        }
    }

    #[test]
    fn declared_damage_repaints_only_its_bands() {
        let mut app = DamageApp {
            rev: 1,
            color: 0x102030,
            damage: Vec::new(),
        };
        let mut ctx = Context::new(crate::story_app::cpui_theme(true));
        let mut off = Offscreen::new(200.0, 100.0, 1.0).expect("offscreen");
        ctx.frame(&mut off, &mut app);

        // Revision bump + top-half band: only that band repaints.
        app.rev = 2;
        app.color = 0xff0000;
        app.damage = vec![cpui::Rect::new(0.0, 0.0, 200.0, 50.0)];
        ctx.frame(&mut off, &mut app);
        let snap = off.snapshot();
        let px = |x: u32, y: u32| snap.pixels[(y * snap.width + x) as usize];
        // Snapshot pixels are 0xAARRGGBB.
        let top = px(100, 25);
        assert_eq!(top & 0x00ff_ffff, 0x00ff0000, "damaged band was {top:#x}");
        let bottom = px(100, 75);
        assert_eq!(
            bottom & 0x00ff_ffff,
            0x00102030,
            "undamaged band lost retained pixels: {bottom:#x}"
        );
    }

    #[test]
    fn stable_revision_skips_repaint() {
        // `revision` unchanged → the paint callback does not run at
        // all; pixels simply persist.
        let mut app = DamageApp {
            rev: 7,
            color: 0x336699,
            damage: Vec::new(),
        };
        let mut ctx = Context::new(crate::story_app::cpui_theme(true));
        let mut off = Offscreen::new(100.0, 50.0, 1.0).expect("offscreen");
        ctx.frame(&mut off, &mut app);
        ctx.frame(&mut off, &mut app);
        let snap = off.snapshot();
        let px = snap.pixels[(25 * snap.width + 50) as usize];
        assert_eq!(px & 0x00ff_ffff, 0x00336699, "pixel was {px:#x}");
    }

    #[test]
    fn repeat_image_tiles_across_clip() {
        let tile = SceneRect {
            x: 0.0,
            y: 0.0,
            w: 20.0,
            h: 20.0,
        };
        let clip = Some(SceneRect {
            x: 0.0,
            y: 0.0,
            w: 45.0,
            h: 45.0,
        });
        let ops = vec![
            PaintOp::FillRect {
                rect: SceneRect {
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 60.0,
                },
                color: "#102030".into(),
                alpha: 1.0,
            },
            PaintOp::DrawImage {
                image: ImageRef::Kitty {
                    id: 1,
                    generation: 0,
                },
                src: None,
                dst: tile,
                alpha: 1.0,
                repeat: Some(true),
                clip,
            },
        ];
        let mut app = SmokeApp {
            ops,
            images: Some(Box::new(SolidImage)),
        };
        let mut ctx = Context::new(crate::story_app::cpui_theme(true));
        let mut off = Offscreen::new(100.0, 60.0, 1.0).expect("offscreen");
        ctx.frame(&mut off, &mut app);
        let snap = off.snapshot();
        let px = |x: u32, y: u32| -> u32 { snap.pixels[(y * snap.width + x) as usize] };
        let red = |got: u32| (got >> 16) & 0xff > 200 && (got & 0xff) < 60;
        // Tiled across the clip: second column/row of tiles still paint.
        assert!(red(px(25, 5)), "tile col 2 was {:#x}", px(25, 5));
        assert!(red(px(5, 25)), "tile row 2 was {:#x}", px(5, 25));
        assert!(red(px(25, 25)), "tile interior was {:#x}", px(25, 25));
        // Outside the op clip stays background.
        assert!(!red(px(50, 5)), "outside clip painted");
        assert!(!red(px(5, 50)), "outside clip painted");
    }
}
