//! Tests of fades, captures and checkerboards.

use crate::{Capture, Color, Font, Rect, Renderer};

fn renderer(width: f32, height: f32) -> Renderer {
    Renderer::offscreen(width, height, 1.0, Color::hex(0x000000)).expect("a font is installed")
}

/// A translucent checkerboard draws only the squares inside the clip, colored by their place in
/// the whole rectangle.
#[test]
fn translucent_checkers_draw_only_the_visible_cells() {
    let (first, second) = (Color::hex(0xff0000), Color::hex(0x0000ff));
    let draw = |rect: Rect| {
        let mut renderer = renderer(8.0, 8.0);
        renderer.draw(|frame| {
            let clip = Rect::new(2.0, 2.0, 4.0, 4.0);
            frame.with_opacity(0.5, |frame| frame.checker(rect, 2.0, (first, second), clip));
        });
        renderer.snapshot().unwrap().pixels.clone()
    };
    // Two squares above and left of the clip: (2, 2) is in row 2, column 2, so `first`.
    let pixels = draw(Rect::new(-2.0, -2.0, 12.0, 12.0));
    let at = |x: usize, y: usize| pixels[y * 8 + x] & 0xff_ffff;
    // `second` covers the rectangle and `first` goes on top, so only `first` squares are red.
    let (red, blue) = (at(2, 2), at(4, 2));
    assert!(red >> 16 > 0, "{red:06x}");
    assert!(blue & 0xff > 0 && blue >> 16 == 0, "{blue:06x}");
    assert_eq!((at(4, 4), at(2, 4)), (red, blue));
    assert_eq!((at(1, 2), at(6, 2), at(2, 6)), (0, 0, 0));
    // A rectangle of about a hundred million squares draws the same, at once.
    let huge = Rect::new(-20_002.0, -20_002.0, 40_012.0, 40_012.0);
    assert_eq!(draw(huge), pixels);
}

#[test]
fn fading_toward_a_backdrop_keeps_overlaps_opaque() {
    let mut renderer = renderer(4.0, 1.0);
    renderer.draw(|frame| {
        frame.with_fade(Color::hex(0xffffff), 0.5, |frame| {
            frame.rect(Rect::new(0.0, 0.0, 2.0, 1.0), Color::hex(0x000000));
            frame.rect(Rect::new(1.0, 0.0, 2.0, 1.0), Color::hex(0x000000));
        });
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    // Halfway from white to black, overlap included; outside stays black.
    let grey = pixels[0] & 0xff;
    assert!(grey.abs_diff(128) <= 1, "{grey}");
    assert_eq!(pixels[..3], [pixels[0]; 3]);
    assert_eq!(pixels[3] & 0xff_ffff, 0);
}

#[test]
fn captures_restore_where_they_were_taken() {
    let mut renderer = renderer(6.0, 2.0);
    renderer.draw(|frame| {
        let card = Rect::new(1.0, 0.0, 2.0, 2.0);
        frame.rect(card, Color::hex(0x2040ff));
        let mut saved = Capture::default();
        frame.capture_into(card, &mut saved);
        assert!(saved.covers(card, 1.0));
        frame.rect(frame.bounds(), Color::hex(0x000000));
        frame.restore(&saved, Color::hex(0x000000).alpha(0.0));
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    let row: Vec<u32> = pixels[..6].iter().map(|p| p & 0xff_ffff).collect();
    assert_eq!(row, [0, 0x2040ff, 0x2040ff, 0, 0, 0]);
}

/// `backdrop_blur` softens a hard edge inside its rect and leaves the
/// rest of the frame alone.
#[test]
fn backdrop_blur_softens_only_its_rect() {
    let mut renderer = renderer(9.0, 3.0);
    renderer.draw(|frame| {
        frame.rect(Rect::new(0.0, 0.0, 9.0, 3.0), Color::hex(0xffffff));
        frame.rect(Rect::new(0.0, 0.0, 4.0, 3.0), Color::hex(0xff0000));
        frame.rect(Rect::new(5.0, 0.0, 4.0, 3.0), Color::hex(0x0000ff));
        frame.backdrop_blur(Rect::new(2.0, 0.0, 5.0, 3.0), 2.0);
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    let at = |x: usize| pixels[1 * 9 + x] & 0xff_ffff;
    // The red|blue boundary at x=4/5 sits inside the blurred rect:
    // both sides pick up the other color.
    let edge = at(4);
    assert!(
        edge & 0xff > 0 && edge >> 16 > 0 && edge >> 16 < 0xff,
        "{edge:06x}"
    );
    // Outside the rect the colors stay pure.
    assert_eq!(at(1), 0xff0000);
    assert_eq!(at(7), 0x0000ff);
}

/// Above `FULL_RES_PIXELS` the blur runs on a downsampled image; it
/// must still soften the edge and leave distant pixels untouched.
#[test]
fn backdrop_blur_large_area_still_softens() {
    // 1100×1000 device pixels; the blurred read region exceeds the
    // full-resolution budget, forcing the downsampled path.
    let mut renderer = renderer(1100.0, 1000.0);
    renderer.draw(|frame| {
        frame.rect(Rect::new(0.0, 0.0, 1100.0, 1000.0), Color::hex(0xff0000));
        frame.rect(Rect::new(600.0, 0.0, 500.0, 1000.0), Color::hex(0x0000ff));
        frame.backdrop_blur(Rect::new(0.0, 0.0, 1050.0, 1000.0), 8.0);
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    let at = |x: usize| pixels[500 * 1100 + x] & 0xff_ffff;
    // The boundary at x=600 sits inside the blurred rect.
    let edge = at(600);
    assert!(
        edge & 0xff > 0 && edge >> 16 > 0 && edge >> 16 < 0xff,
        "{edge:06x}"
    );
    // Uniform areas survive the round trip exactly, and the strip
    // outside the blurred rect is never touched.
    assert_eq!(at(100), 0xff0000);
    assert_eq!(at(1085), 0x0000ff);
}

#[test]
fn backdrop_blur_reads_the_full_kernel_near_the_canvas_origin() {
    let mut renderer = renderer(128.0, 60.0);
    renderer.draw(|frame| {
        frame.rect(Rect::new(68.0, 0.0, 12.0, 60.0), Color::hex(0xff0000));
        frame.rounded_backdrop_blur(Rect::new(8.0, 4.0, 47.0, 52.0), 8.0, 16.0);
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    assert!(pixels[30 * 128 + 54] & 0x00ff_0000 > 0);
    assert_eq!(pixels[30 * 128 + 55] & 0x00ff_ffff, 0);
}

/// Paints the red|blue backdrop and the scrim sequence shared by the
/// damage-equivalence tests: blur inside `scrim`, then the 60% tint.
fn scrim_frame(frame: &mut crate::Frame<'_>, scrim: Rect) {
    frame.rect(Rect::new(0.0, 0.0, 9.0, 3.0), Color::hex(0xff0000));
    frame.rect(Rect::new(5.0, 0.0, 4.0, 3.0), Color::hex(0x0000ff));
    // Column x=4 stays the unpainted black gap between the halves.
    frame.backdrop_blur(scrim, 2.0);
    frame.rect(scrim, Color::hex(0x000000).alpha(0.6));
}

fn backdrop(frame: &mut crate::Frame<'_>) {
    frame.rect(Rect::new(0.0, 0.0, 9.0, 3.0), Color::hex(0xff0000));
    frame.rect(Rect::new(5.0, 0.0, 4.0, 3.0), Color::hex(0x0000ff));
}

/// A blur written under declared damage matches a full redraw: the
/// kernel reads the backdrop through the damage boundary, and only
/// the damaged rows are rewritten.
#[test]
fn backdrop_blur_matches_full_redraw_under_damage() {
    let scrim = Rect::new(2.0, 0.0, 5.0, 3.0);

    // Control: backdrop on frame 1, scrim on a full frame 2.
    let mut full = renderer(9.0, 3.0);
    full.draw(backdrop);
    full.draw(|frame| scrim_frame(frame, scrim));
    let expected = full.snapshot().unwrap().pixels.clone();

    // Same frames, but frame 2 repaints only the scrim's damage.
    let mut partial = renderer(9.0, 3.0);
    partial.draw(backdrop);
    partial.damage_next_frame(scrim);
    partial.draw(|frame| scrim_frame(frame, scrim));
    let got = &partial.snapshot().unwrap().pixels;

    assert_eq!(*got, expected);
}

/// The blur scales with the display: at 2× a 4px logical radius is an
/// 8px device-pixel sigma, softening across device pixels.
#[test]
fn backdrop_blur_scales_with_dpr() {
    let mut renderer =
        Renderer::offscreen(9.0, 3.0, 2.0, Color::hex(0x000000)).expect("a font is installed");
    renderer.draw(|frame| {
        frame.rect(frame.bounds(), Color::hex(0xff0000));
        frame.rect(Rect::new(5.0, 0.0, 4.0, 3.0), Color::hex(0x0000ff));
        frame.backdrop_blur(Rect::new(4.0, 0.0, 5.0, 3.0), 4.0);
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    // 18×6 device px; the red|blue edge sits at device x=10, inside
    // the blurred rect (device x=8..18). One pixel left of the edge
    // already picks up blue; far outside stays pure red.
    let at = |x: usize| pixels[3 * 18 + x] & 0xff_ffff;
    let edge = at(9);
    assert!(edge & 0xff > 0 && edge >> 16 > 0, "{edge:06x}");
    assert_eq!(at(2), 0xff0000);
}

/// Text painted beneath the scrim is part of the backdrop: the blur
/// softens glyph edges instead of skipping them.
#[test]
fn backdrop_blur_covers_glyphs() {
    let mut renderer = renderer(9.0, 12.0);
    renderer.draw(|frame| {
        frame.rect(frame.bounds(), Color::hex(0xffffff));
        frame.text(
            Font::ui(14.0),
            (1.0, 11.0),
            "H",
            Color::hex(0x000000),
            frame.bounds(),
        );
        frame.backdrop_blur(frame.bounds(), 2.0);
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    // No pure-black glyph pixel survives inside the blurred frame.
    assert!(pixels.iter().all(|p| p & 0xff_ffff != 0));
}

/// Elements painted after the scrim keep their exact color: the blur
/// runs before they exist, so the sheet panel is never blurred.
#[test]
fn backdrop_blur_does_not_reach_later_elements() {
    let mut renderer = renderer(9.0, 3.0);
    renderer.draw(|frame| {
        scrim_frame(frame, Rect::new(0.0, 0.0, 9.0, 3.0));
        frame.rect(Rect::new(6.0, 0.0, 3.0, 3.0), Color::hex(0x00ff00));
    });
    let pixels = &renderer.snapshot().unwrap().pixels;
    assert_eq!(pixels[1 * 9 + 7] & 0xff_ffff, 0x00ff00);
}

/// Closing the scrim repaints its area without the blur: no blurred
/// or tinted pixels accumulate into the next frame.
#[test]
fn backdrop_blur_leaves_no_residue_after_close() {
    let scrim = Rect::new(2.0, 0.0, 5.0, 3.0);
    let mut closed = renderer(9.0, 3.0);
    closed.draw(backdrop);
    closed.draw(|frame| scrim_frame(frame, scrim));
    // Scrim closes: the same backdrop repaints under declared damage.
    closed.damage_next_frame(scrim);
    closed.draw(backdrop);

    let mut control = renderer(9.0, 3.0);
    control.draw(backdrop);
    control.draw(backdrop);
    assert_eq!(
        closed.snapshot().unwrap().pixels,
        control.snapshot().unwrap().pixels
    );
}
