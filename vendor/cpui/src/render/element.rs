//! What a layout node draws, and recorded canvas commands.

use std::ops::Range;

use cpui_render::{Color, Font, Rect};

use crate::style::Align;
use crate::ui::Bitmap;
use crate::ui::IconName;

#[derive(Debug, Clone, Copy)]
pub(crate) struct CaretStyle {
    pub color: Color,
    pub height: f32,
    pub placeholder_gap: f32,
}

#[derive(Debug, Clone)]
pub(crate) enum Content {
    Box,
    Text {
        text: Range<u32>,
        font: Font,
        color: Color,
        /// Wraps to the container's width.
        wrap: bool,
        /// Wrapped lines in `Context::lines`. Without wrapping: empty, or the one truncated line.
        lines: Range<u32>,
        /// Truncated with a trailing ellipsis.
        ellipsis: bool,
        /// Horizontal alpha ramp as fractions of the natural line width.
        fade: Option<(f32, f32)>,
        align: Align,
        /// Selected bytes of `text`; empty without a selection.
        selection: Range<u32>,
        /// Effective line box height override; `None` = natural metrics.
        line_height: Option<f32>,
    },
    Input {
        text: Range<u32>,
        preedit: Range<u32>,
        /// IME caret bytes in the preedit text; non-empty marks the segment being converted.
        preedit_cursor: (u32, u32),
        caret: u32,
        /// Selected bytes of `text`; empty without a selection.
        selection: Range<u32>,
        /// Lines in `Context::input_lines`; one for a single-line input.
        lines: Range<u32>,
        /// Caret top left in the text area, in logical pixels, after scrolling.
        caret_at: (f32, f32),
        /// Left and up scroll, in logical pixels.
        scroll: (f32, f32),
        /// Baseline distance between lines, in logical pixels.
        advance: f32,
        focused: bool,
        font: Font,
        color: Color,
        caret_style: Option<CaretStyle>,
        placeholder_shown: bool,
    },
    /// `checked` is the fill progress, `mixed` the check-to-dash progress and `hover` the
    /// pointer's (0–1).
    Check {
        checked: f32,
        mixed: f32,
        hover: f32,
    },
    /// `on` is the selection progress and `hover` the pointer's (0–1).
    Radio {
        on: f32,
        hover: f32,
    },
    /// `on` is the progress, `hover` and `press` the pointer's (each 0–1).
    Switch {
        on: f32,
        hover: f32,
        press: f32,
    },
    /// Recorded by [`Ui::canvas`](crate::Ui::canvas) at `size`, taken from the previous frame.
    Drawing {
        cmds: Range<u32>,
        size: (f32, f32),
    },
    Image(Bitmap),
    Custom {
        key: u32,
        revision: Option<u64>,
        /// Element-local repaint sub-rects (hoxay patch); empty = whole
        /// element. See `CustomOptions::damage_rects`.
        damage: Vec<Rect>,
    },
}

/// A canvas command, in logical pixels from the canvas's top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cmd {
    Rect {
        rect: Rect,
        color: Color,
        radius: f32,
    },
    Line {
        from: (f32, f32),
        to: (f32, f32),
        width: f32,
        color: Color,
    },
    Circle {
        center: (f32, f32),
        radius: f32,
        width: f32,
        color: Color,
    },
    Arc {
        center: (f32, f32),
        radius: f32,
        angles: (f32, f32),
        width: f32,
        color: Color,
    },
    Text {
        at: (f32, f32),
        text: (u32, u32),
        font: Font,
        color: Color,
    },
    Icon {
        name: IconName,
        rect: Rect,
        color: Color,
    },
    /// A canonical stroke icon whose flattened segments live in `data`
    /// as `[x0, y0, x1, y1, …]` pairs in the icon's own grid units
    /// (canonical lucide icons use 24×24), `width` the stroke width in
    /// the same units. See `ui-cpui`'s `lucide` module (#1015).
    IconStrokes {
        data: &'static [f32],
        width: f32,
        rect: Rect,
        color: Color,
    },
}
