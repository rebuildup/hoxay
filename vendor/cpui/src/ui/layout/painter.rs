//! The painter of [`Ui::canvas`](crate::Ui::canvas) and [`Ui::custom`](crate::Ui::custom) options.

use std::fmt::{Display, Write as _};

use cpui_render::{Color, Font, Rect, Renderer};

use super::{IconName, Ime, Response};
use crate::element::Cmd;
use crate::input::Input;
use crate::theme::Theme;

/// Options for [`Ui::custom`](crate::Ui::custom).
///
/// # Examples
///
/// ```
/// # use cpui::CustomOptions;
/// # let version = 1;
/// # cpui::doctest::show(move |ui| {
/// ui.custom(0, 200, 120, CustomOptions::new().opaque().revision(version));
/// # });
/// ```
// `Eq` is dropped for the hoxay `ime_caret` patch: `Rect` holds `f32`
// and cannot be `Eq` (PATCH.md seventeenth addition).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomOptions {
    /// Whether painting fills the whole area opaquely, so the background fill is skipped.
    pub opaque: bool,
    /// The content revision; redraw is skipped while unchanged. `None` redraws every frame.
    pub revision: Option<u64>,
    /// Whether the element is the window's input-method target while it
    /// is the last `.ime()` element painted this frame (hoxay patch —
    /// see PATCH.md). Committed text and preedit arrive through
    /// `Input::text`/`Input::preedit` like any other element.
    pub ime: bool,
    /// Caret rect for the input-method candidate window, relative to
    /// the element's content box (hoxay patch — see PATCH.md). Only
    /// consulted when `ime` is set and this element wins the frame's
    /// IME target; `None` anchors at the element's full bounds.
    pub ime_caret: Option<Rect>,
    /// Sub-rectangles (relative to the element's top-left corner) that
    /// repaint when the content changes, instead of the whole element
    /// (hoxay patch — see PATCH.md). Empty means the whole element.
    pub damage: Vec<Rect>,
}

impl CustomOptions {
    /// Not opaque, redrawn every frame.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::CustomOptions;
    /// # cpui::doctest::show(move |ui| {
    /// ui.custom(0, 200, 100, CustomOptions::new());
    /// # });
    /// ```
    pub fn new() -> CustomOptions {
        CustomOptions::default()
    }

    /// Declares that painting fills the whole area opaquely.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::CustomOptions;
    /// # cpui::doctest::show(move |ui| {
    /// // The painted area is fully opaque, which saves a background fill.
    /// ui.custom(0, 200, 100, CustomOptions::new().opaque());
    /// # });
    /// ```
    pub fn opaque(mut self) -> CustomOptions {
        self.opaque = true;
        self
    }

    /// The content's revision.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::CustomOptions;
    /// # let data_version = 7;
    /// # cpui::doctest::show(move |ui| {
    /// // Not redrawn while the data stays the same.
    /// ui.custom(0, 200, 100, CustomOptions::new().revision(data_version));
    /// # });
    /// ```
    pub fn revision(mut self, revision: u64) -> CustomOptions {
        self.revision = Some(revision);
        self
    }

    /// Marks the element as the input-method target (hoxay patch): while
    /// it is the last `.ime()` element of the frame, composition events
    /// are delivered and the candidate window anchors at the element's
    /// bounds (last frame's rect — one frame of lag, same as canvas).
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::CustomOptions;
    /// # cpui::doctest::show(move |ui| {
    /// ui.custom(0, 200, 100, CustomOptions::new().ime());
    /// # });
    /// ```
    pub fn ime(mut self) -> CustomOptions {
        self.ime = true;
        self
    }

    /// Overrides the input-method candidate window's caret rect
    /// (hoxay patch): `rect` is relative to the element's content box,
    /// the same space [`crate::Painter::ime_caret`] uses for canvases.
    /// Ignored unless [`ime`](Self::ime) is also set. Without it the
    /// candidate window anchors at the element's full bounds.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::{CustomOptions, Rect};
    /// # cpui::doctest::show(move |ui| {
    /// // Candidates open at the cell-grid caret, not the element edge.
    /// ui.custom(0, 200, 100, CustomOptions::new().ime().ime_caret(Rect::new(48.0, 28.0, 7.2, 14.4)));
    /// # });
    /// ```
    pub fn ime_caret(mut self, rect: Rect) -> CustomOptions {
        self.ime_caret = Some(rect);
        self
    }

    /// Limits the repaint to `rects` when the content changes (hoxay
    /// patch): each rect is relative to the element's top-left corner.
    /// Areas outside them keep the previous frame's pixels, so every
    /// pixel the new content can change must be covered — declare the
    /// full element when in doubt. Without this the whole element
    /// repaints on every change.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::{CustomOptions, Rect};
    /// # cpui::doctest::show(move |ui| {
    /// // A terminal repainting only its bottom rows.
    /// let band = Rect::new(0.0, 180.0, 800.0, 20.0);
    /// ui.custom(0, 800, 200, CustomOptions::new().damage_rects(vec![band]));
    /// # });
    /// ```
    pub fn damage_rects(mut self, rects: Vec<Rect>) -> CustomOptions {
        self.damage = rects;
        self
    }
}

/// The painter of [`Ui::canvas`](crate::Ui::canvas).
///
/// Commands are drawn after layout, in logical pixels from the canvas's top left.
///
/// # Examples
///
/// ```
/// # use cpui::{Font, Rect};
/// # cpui::doctest::show(move |ui| {
/// ui.canvas(160, 80).paint(|p| {
///     let (w, h) = p.size();
///     let (accent, text) = (p.theme().accent, p.theme().foreground);
///     p.rounded(Rect::new(0.0, 0.0, w, h), 6.0, accent.alpha(0.15));
///     p.line((8.0, h - 8.0), (w - 8.0, 8.0), 2.0, accent);
///     p.circle((w / 2.0, h / 2.0), 10.0, 1.5, text);
///     p.text(Font::ui(12.0), (8.0, 8.0), "Trend", text);
/// });
/// # });
/// ```
pub struct Painter<'p> {
    pub(super) cmds: &'p mut Vec<Cmd>,
    pub(super) strings: &'p mut String,
    pub(super) renderer: &'p Renderer,
    pub(super) theme: &'p Theme,
    pub(super) size: (f32, f32),
    pub(super) response: Response,
    pub(super) opaque: bool,
    /// The input, while the canvas takes text and has focus.
    pub(super) ime: Option<&'p Input>,
    pub(super) caret: Option<Rect>,
}

impl<'p> Painter<'p> {
    /// Returns the canvas size from last frame's layout, zero in the first frame.
    ///
    /// The canvas is redrawn when the size changes.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::{Rect, Sizing};
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(Sizing::FILL, 4).paint(|p| {
    ///     let (w, h) = p.size();
    ///     let accent = p.theme().accent;
    ///     p.rect(Rect::new(0.0, 0.0, w / 2.0, h), accent);
    /// });
    /// # });
    /// ```
    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    /// Returns the canvas's response this frame.
    ///
    /// # Examples
    ///
    /// ```
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(24, 24).paint(|p| {
    ///     let color = if p.response().hovered() {
    ///         p.theme().accent
    ///     } else {
    ///         p.theme().muted_foreground
    ///     };
    ///     p.circle((12.0, 12.0), 8.0, 2.0, color);
    /// });
    /// # });
    /// ```
    pub fn response(&self) -> Response {
        self.response
    }

    /// Returns the current theme.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::Rect;
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(120, 8).paint(|p| {
    ///     let track = p.theme().muted;
    ///     p.rounded(Rect::new(0.0, 0.0, 120.0, 8.0), 4.0, track);
    /// });
    /// # });
    /// ```
    pub fn theme(&self) -> &Theme {
        self.theme
    }

    /// Fills a rectangle.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::Rect;
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(100, 20).paint(|p| {
    ///     let accent = p.theme().accent;
    ///     p.rect(Rect::new(0.0, 8.0, 100.0, 4.0), accent);
    /// });
    /// # });
    /// ```
    pub fn rect(&mut self, rect: Rect, color: Color) {
        self.cmds.push(Cmd::Rect {
            rect,
            color,
            radius: 0.0,
        });
    }

    /// Fills a rounded rectangle.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::Rect;
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(60, 24).paint(|p| {
    ///     let accent = p.theme().accent;
    ///     p.rounded(Rect::new(0.0, 0.0, 60.0, 24.0), 12.0, accent);
    /// });
    /// # });
    /// ```
    pub fn rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        self.cmds.push(Cmd::Rect {
            rect,
            color,
            radius,
        });
    }

    /// Draws a line `width` wide with round ends.
    ///
    /// # Examples
    ///
    /// ```
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(100, 20).paint(|p| {
    ///     let border = p.theme().border_strong;
    ///     p.line((0.0, 10.0), (100.0, 10.0), 1.0, border);
    /// });
    /// # });
    /// ```
    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, color: Color) {
        self.cmds.push(Cmd::Line {
            from,
            to,
            width,
            color,
        });
    }

    /// Draws a circle outline `width` wide.
    ///
    /// # Examples
    ///
    /// ```
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(24, 24).paint(|p| {
    ///     let accent = p.theme().accent;
    ///     p.circle((12.0, 12.0), 9.0, 2.0, accent);
    /// });
    /// # });
    /// ```
    pub fn circle(&mut self, center: (f32, f32), radius: f32, width: f32, color: Color) {
        self.cmds.push(Cmd::Circle {
            center,
            radius,
            width,
            color,
        });
    }

    /// Strokes a circular arc clockwise from `angles.0` to `angles.1` in radians.
    pub fn arc(
        &mut self,
        center: (f32, f32),
        radius: f32,
        angles: (f32, f32),
        width: f32,
        color: Color,
    ) {
        self.cmds.push(Cmd::Arc { center, radius, angles, width, color });
    }

    /// Draws the icon `name` in a square at `rect` with the side `rect.w`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::{Font, IconName, Rect};
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(120, 32).paint(|p| {
    ///     let (accent, accent_foreground) = (p.theme().accent, p.theme().accent_foreground);
    ///     p.rounded(Rect::new(0.0, 0.0, 120.0, 32.0), 16.0, accent);
    ///     p.icon(IconName::Check, Rect::new(8.0, 8.0, 16.0, 16.0), accent_foreground);
    ///     p.text(Font::ui(14.0), (30.0, 8.0), "Done", accent_foreground);
    /// });
    /// # });
    /// ```
    pub fn icon(&mut self, name: IconName, rect: Rect, color: Color) {
        let rect = Rect::new(rect.x, rect.y, rect.w, rect.w);
        self.cmds.push(Cmd::Icon { name, rect, color });
    }

    /// Draws a canonical stroke icon: `data` is the flattened segment
    /// table (`[x0, y0, x1, y1, …]` in 24-grid units) and `width` the
    /// stroke width in the same units — see `ui-cpui`'s `lucide`
    /// module for the generated tables (#1015).
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::Rect;
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(24.0, 24.0).paint(|p| {
    ///     // segments: a single diagonal, 24-grid units
    ///     static DATA: &[f32] = &[4.0, 4.0, 20.0, 20.0];
    ///     p.icon_strokes(DATA, 2.0, Rect::new(0.0, 0.0, 24.0, 24.0), p.theme().foreground);
    /// });
    /// # });
    /// ```
    pub fn icon_strokes(&mut self, data: &'static [f32], width: f32, rect: Rect, color: Color) {
        let rect = Rect::new(rect.x, rect.y, rect.w, rect.w);
        self.cmds.push(Cmd::IconStrokes {
            data,
            width,
            rect,
            color,
        });
    }

    /// Draws one line of text in `font`, with its top left at `at`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::Font;
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(120, 24).paint(|p| {
    ///     let (text, muted) = (p.theme().foreground, p.theme().muted_foreground);
    ///     p.text(Font::ui(12.0).bold(), (0.0, 4.0), "Range", text);
    ///     p.text(Font::mono(12.0), (48.0, 4.0), "0 – 100", muted);
    /// });
    /// # });
    /// ```
    pub fn text(&mut self, font: Font, at: (f32, f32), text: impl Display, color: Color) {
        let start = self.strings.len() as u32;
        let _ = write!(self.strings, "{text}");
        self.cmds.push(Cmd::Text {
            at,
            text: (start, self.strings.len() as u32),
            font,
            color,
        });
    }

    /// Returns the width of `text` in `font`, in logical pixels.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::{Font, Sizing};
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(Sizing::FILL, 20).paint(|p| {
    ///     let font = Font::ui(14.0);
    ///     let width = p.measure(font, "Title");
    ///     let x = (p.size().0 - width) / 2.0;
    ///     let text = p.theme().foreground;
    ///     p.text(font, (x, 0.0), "Title", text);
    /// });
    /// # });
    /// ```
    pub fn measure(&self, font: Font, text: &str) -> f32 {
        self.renderer.font_system().measure(font, text)
    }

    /// The text the canvas receives, while it [takes text](super::Canvas::ime) and has focus. Use
    /// it to draw the input method's composition.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::{Font, Sizing};
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(Sizing::FILL, 20).ime().paint(|p| {
    ///     if let Some(ime) = p.ime() {
    ///         let color = p.theme().muted_foreground;
    ///         p.text(Font::ui(14.0), (0.0, 0.0), ime.preedit(), color);
    ///     }
    /// });
    /// # });
    /// ```
    pub fn ime(&self) -> Option<Ime<'p>> {
        self.ime.map(|input| Ime { input })
    }

    /// Tells the input method where the caret is, in canvas coordinates, for a canvas that
    /// [takes text](super::Canvas::ime): its candidate window opens next to `rect` without
    /// covering it. It draws nothing. Without it, candidates open at the canvas.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::{Font, Rect, Sizing};
    /// # let note = String::from("Hello");
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(Sizing::FILL, 20).ime().paint(|p| {
    ///     let x = p.measure(Font::ui(14.0), &note);
    ///     p.ime_caret(Rect::new(x, 0.0, 1.0, 20.0));
    /// });
    /// # });
    /// ```
    pub fn ime_caret(&mut self, rect: Rect) {
        self.caret = Some(rect);
    }

    /// Declares that the canvas is filled opaquely, so the background fill is skipped.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::Rect;
    /// # cpui::doctest::show(move |ui| {
    /// ui.canvas(100, 40).paint(|p| {
    ///     let (w, h) = p.size();
    ///     let surface = p.theme().surface;
    ///     p.rect(Rect::new(0.0, 0.0, w, h), surface);
    ///     p.opaque();
    /// });
    /// # });
    /// ```
    pub fn opaque(&mut self) {
        self.opaque = true;
    }
}
