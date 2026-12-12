//! [`TextMetrics`] over `cpui_render::FontSystem` — the scene's advance
//! check and font box, measured with the same font resolution the
//! painter uses so `fill_text` batching decisions match what CPUI will
//! actually draw (issue #938).
//!
//! cpui keeps its per-window `FontSystem` inside the renderer, out of
//! reach outside paint closures. [`FontSystem::new`] builds a
//! standalone one from the same [`FontSet`] the app registers via
//! `Options::fonts`, so measurements agree with what paint resolves —
//! provided the caller passes that same set here.

use cpui::{Font, FontKind, FontSet};
use cpui_render::FontSystem;
use terminal_render::TextMetrics;

use super::style::parse_font_spec;

/// Text measurement backed by a standalone [`FontSystem`].
pub struct CpuiTextMetrics {
    fonts: FontSystem,
    /// The `FontKind` of the terminal font stack — every scene font
    /// spec resolves against it. Family names in the spec are advisory;
    /// the registered stack is the authority.
    kind: FontKind,
}

impl CpuiTextMetrics {
    /// `font_set` must be the set the app hands to `Options::fonts`;
    /// `kind` is the `FontKind` that `FontSet::add` returned for the
    /// terminal font (or [`FontKind::Mono`] for the platform mono
    /// stack).
    pub fn new(font_set: &FontSet, kind: FontKind) -> Result<Self, cpui_render::Error> {
        Ok(Self {
            fonts: FontSystem::new(font_set)?,
            kind,
        })
    }

    /// The font's recommended line height at `font_size` — the OS/2
    /// typographic line box, matching what a DOM `line-height: normal`
    /// probe reports on the canonical leg (#1015).
    pub fn line_height(&self, font_size: f64) -> f64 {
        f64::from(
            self.fonts
                .metrics(Font::new(self.kind, font_size as f32))
                .line_height,
        )
    }
}

impl TextMetrics for CpuiTextMetrics {
    /// Advance width of `text` under `font` — `-1.0` on an unparseable
    /// spec or a newline, matching the TS "cannot measure" sentinel.
    fn measure(&self, text: &str, font: &str) -> f64 {
        if text.contains('\n') {
            return -1.0;
        }
        let Some(parsed) = parse_font_spec(font, self.kind) else {
            return -1.0;
        };
        f64::from(self.fonts.measure(parsed.font, text))
    }

    /// (ascent, descent) of the terminal font at `font_size` — the ink
    /// box of "Mg", matching the canonical canvas
    /// `measureText("Mg").actualBoundingBox*` probe the scene centers
    /// its line box on (#1015). `font_family` is unused: CPUI families
    /// live in `FontSet` stacks, selected by `kind`, not by name.
    fn font_box(&self, font_size: f64, _font_family: &str) -> (f64, f64) {
        let font = Font::new(self.kind, font_size as f32);
        let (a, d) = self.fonts.ink_box(font, "Mg");
        if a > 0.0 || d > 0.0 {
            return (f64::from(a), f64::from(d));
        }
        let m = self.fonts.metrics(font);
        (f64::from(m.ascent), f64::from(m.descent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> CpuiTextMetrics {
        CpuiTextMetrics::new(&FontSet::default(), FontKind::Mono).expect("font system")
    }

    #[test]
    fn measure_returns_positive_advance() {
        let m = metrics();
        // The mono stack gives every glyph the same advance, so width
        // scales with length — the property the scene's batching check
        // relies on.
        let one = m.measure("i", "12px Menlo");
        let four = m.measure("iiii", "12px Menlo");
        assert!(one > 0.0, "measure returned {one}");
        assert!(
            (four - 4.0 * one).abs() < 0.5,
            "4 chars should be ~4x one: {four} vs {one}"
        );
    }

    #[test]
    fn measure_sentinel_cases() {
        let m = metrics();
        // No `NNpx` token → unparseable spec.
        assert_eq!(m.measure("x", "bold Menlo"), -1.0);
        // Newlines cannot be measured as one line.
        assert_eq!(m.measure("a\nb", "12px Menlo"), -1.0);
    }

    #[test]
    fn font_box_is_positive() {
        let m = metrics();
        let (ascent, descent) = m.font_box(14.0, "Menlo");
        assert!(
            ascent > 0.0 && descent > 0.0,
            "box was ({ascent}, {descent})"
        );
    }
}
