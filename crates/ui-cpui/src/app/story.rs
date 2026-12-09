//! The `App` the story runner drives: renders one manifest case per
//! `Context`/`Offscreen` pair (issue #913).

use cpui::{App, Frame, Rect, Ui};

use crate::manifest::Node;
use crate::mount::{render_case, MountCx};
use crate::tokens::tokens;

pub struct StoryApp {
    pub root: Option<Node>,
    pub cx: MountCx,
}

impl StoryApp {
    pub fn new(
        root: Option<Node>,
        dark: bool,
        drop: Option<crate::manifest::RoleExpect>,
        content_width: f32,
    ) -> Self {
        let t = tokens(dark);
        let mut cx = MountCx::new(t, dark);
        cx.drop = drop;
        cx.content_width = content_width;
        StoryApp { root, cx }
    }
}

impl App for StoryApp {
    /// `ui.custom` paint dispatch — sheet scrims paint here so story
    /// captures composite the same `SheetBackdrop` as the product.
    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == crate::components::sheet::SCRIM_TAG {
            let color = self.cx.tokens.background.alpha(0.60);
            crate::components::sheet::paint_scrim(frame, rect, color);
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        render_case(ui, self.root.as_ref(), &mut self.cx);
    }
}

/// Tailwind `text-*` line box heights in px — `index.css`
/// `--text-*--line-height` plus the default scale — keyed by font size.
/// Sizes without a Tailwind pairing return `None`, which falls back to
/// the font's natural ascent + descent. Components whose Web source
/// overrides with `leading-*` set `Element::line_height` explicitly.
fn tailwind_leading(size: f32) -> Option<f32> {
    const TABLE: [(f32, f32); 12] = [
        (7.0, 7.0),   // text-5xs
        (8.0, 8.0),   // text-4xs
        (10.0, 14.0), // text-3xs
        (11.0, 16.0), // text-2xs
        (12.0, 16.0), // text-xs
        (14.0, 20.0), // text-sm
        (16.0, 24.0), // text-base
        (18.0, 28.0), // text-lg
        (20.0, 28.0), // text-xl
        (24.0, 32.0), // text-2xl
        (30.0, 36.0), // text-3xl
        (36.0, 40.0), // text-4xl
    ];
    TABLE
        .iter()
        .find(|(s, _)| (size - s).abs() < 0.01)
        .map(|(_, l)| *l)
}

/// cpui `Theme` derived from the same T3 tokens so framework widgets
/// (focus ring, default text metrics) stay consistent with the
/// component palette.
pub fn cpui_theme(dark: bool) -> cpui::Theme {
    let base = if dark {
        cpui::Theme::dark()
    } else {
        cpui::Theme::light()
    };
    let tok = tokens(dark);
    cpui::Theme {
        background: tok.background,
        foreground: tok.foreground,
        surface: tok.card,
        muted: tok.muted,
        muted_foreground: tok.muted_foreground,
        border: tok.border,
        border_strong: tok.input,
        accent: tok.primary,
        accent_hover: tok.primary.alpha(0.9),
        accent_active: tok.primary,
        accent_foreground: tok.primary_foreground,
        secondary: tok.secondary,
        secondary_foreground: tok.secondary_foreground,
        danger: tok.destructive,
        danger_hover: tok.destructive.alpha(0.9),
        danger_active: tok.destructive,
        danger_foreground: tok.primary_foreground,
        success: tok.success,
        success_foreground: tok.success_foreground,
        warning: tok.warning,
        warning_foreground: tok.warning_foreground,
        ring: tok.primary,
        // The web story root inherits Tailwind's base `font-size: 16px`
        // (body default) — bare manifest text and widget defaults must
        // match it, not cpui's macOS-native 13px type scale.
        font_size: 16.0,
        text_leading: Some(tailwind_leading),
        ..base
    }
}
