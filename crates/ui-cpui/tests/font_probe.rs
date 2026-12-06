#[cfg(target_os = "macos")]
use cpui_render::{Font, FontSet, FontSystem};

/// #1015 parity: the canonical `--font-mono` stack resolves to Menlo on
/// macOS Chromium ("SF Mono" never matches ".SF NS Mono"), so the vendored
/// mono candidates must lead with Menlo — advance 1233/2048 em = 7.8267px
/// at 13px, hhea box 15.133px. Guards against regressing to SF Mono
/// (8.036px advance), which diverges in glyph shape, cell width and the
/// cols/rows/winsize the terminal reports to herdr.
#[cfg(target_os = "macos")]
#[test]
fn mono_stack_resolves_menlo_like_canonical() {
    let fs = FontSystem::new(&FontSet::default()).expect("font system");
    let m = fs.metrics(Font::mono(13.0));
    assert!(
        (m.cell - 7.8267).abs() < 0.01,
        "mono advance must be Menlo's 7.8267px at 13px, got {}",
        m.cell
    );
    let box_h = m.ascent + m.descent;
    assert!(
        (box_h - 15.133).abs() < 0.01,
        "mono line box must be Menlo's 15.133px at 13px, got {box_h}"
    );
    // Menlo does not set USE_TYPO_METRICS, so `line_height` is the hhea
    // line box (1901+483+0)/2048 em = 15.1328px; the floored DOM probe
    // contract reports 15px (#1015).
    assert!(
        (m.line_height - 15.1328).abs() < 0.01,
        "mono line_height must be Menlo's 15.1328px at 13px, got {}",
        m.line_height
    );
}

/// `opsz` optical-size tracking contract: CoreText pins `opsz` to the render
/// size, so per-em advance must tighten as text grows past the `opsz` default.
/// Without it swash leaves `opsz` at the font default and per-em width is
/// size-independent (the pre-patch behavior this guards against).
///
/// macOS-only: the assertion needs a default UI font with an `opsz` axis
/// (SF Pro). Linux runners resolve a static default (e.g. DejaVu), where
/// per-em width is size-independent even with the patch applied.
#[cfg(target_os = "macos")]
#[test]
fn opsz_tracking_tightens_with_size() {
    let fs = FontSystem::new(&FontSet::default()).expect("font system");
    let small = fs.measure(Font::ui(12.0), "Generate") / 12.0;
    let large = fs.measure(Font::ui(24.0), "Generate") / 24.0;
    assert!(
        large < small,
        "per-em width must shrink with size (opsz): {small} vs {large}"
    );
}
