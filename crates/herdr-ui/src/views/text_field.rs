//! Single-line text field entity — the GPUI leg's real editor for
//! overlay filter queries (issue #1287: the help overlay's search
//! field; palette/goto can adopt the same field later).
//!
//! Editing, IME composition (`replace_and_mark_text_in_range`),
//! selection, clipboard and the caret/viewport contract all come from
//! `EntityInputHandler` + `Window::handle_input` — the same path the
//! platform IME and `insertText` take — never from ad-hoc `key_char`
//! pushes. Printable keys are deliberately NOT handled in `on_key_down`:
//! after the key event propagates, `Window::dispatch_keystroke` hands
//! `key_char` to the registered input handler, which is what keeps
//! typing, paste-via-IME and composition on one production path.
//!
//! Adapted from gpui's `examples/input.rs` (BSD-style example code in
//! the gpui crate) with single-line viewport scrolling added.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    div, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, point, px, relative,
};
use unicode_segmentation::UnicodeSegmentation;

/// Editing keys the field owns. Everything else (printable chars,
/// Escape, arrows the overlay navigates with, Enter) keeps bubbling to
/// the enclosing overlay's `on_key_down`.
const FIELD_CONTEXT: &str = "TextField";

/// One single-line editable field. Content is stored as UTF-8 bytes;
/// all `EntityInputHandler` ranges cross the FFI boundary in UTF-16
/// units exactly like gpui's own example.
pub struct TextField {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// Horizontal scroll offset keeping the caret inside the field's
    /// viewport (single-line fields clip horizontally).
    scroll_x: Pixels,
    is_selecting: bool,
}

impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            scroll_x: px(0.0),
            is_selecting: false,
        }
    }

    /// The field's focus handle — the owning overlay focuses it on
    /// open and hands focus back through `refocus_top` on close.
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Current field text — the overlay's filter query.
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Replace the whole content and collapse the caret to the end —
    /// the "fresh query on every open" seed (issue #417 rule).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.content = "".into();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.scroll_x = px(0.0);
        self.is_selecting = false;
        cx.notify();
    }

    /// Caret offset honouring selection direction.
    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = offset.min(self.content.len());
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = offset.min(self.content.len());
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify();
    }

    /// Delete the selection, or the grapheme before/after the caret.
    fn delete(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            self.replace_text_in_range(None, "", window, cx);
            cx.stop_propagation();
            return;
        }
        let offset = self.cursor_offset();
        let (start, end) = if forward {
            (offset, self.next_boundary(offset))
        } else {
            (self.previous_boundary(offset), offset)
        };
        if start == end {
            cx.stop_propagation();
            return;
        }
        self.replace_text_in_range(Some(self.range_to_utf16(&(start..end))), "", window, cx);
        cx.stop_propagation();
    }

    /// Caret/selection motion for `left`/`right`/`home`/`end`.
    /// `up`/`down` are intentionally absent — the help overlay uses
    /// them for row navigation and they must keep bubbling.
    fn move_caret(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        let offset = self.cursor_offset();
        let target = match key {
            "left" => {
                if self.selected_range.is_empty() || shift {
                    self.previous_boundary(offset)
                } else {
                    self.selected_range.start
                }
            }
            "right" => {
                if self.selected_range.is_empty() || shift {
                    self.next_boundary(offset)
                } else {
                    self.selected_range.end
                }
            }
            "home" => 0,
            "end" => self.content.len(),
            _ => return,
        };
        match shift {
            true => self.select_to(target, cx),
            false => self.move_to(target, cx),
        }
        cx.stop_propagation();
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        line.closest_index_for_x(position.x - bounds.left() + self.scroll_x)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.is_selecting = true;
        let index = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.select_to(index, cx);
        } else {
            self.move_to(index, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            let index = self.index_for_mouse_position(event.position);
            self.select_to(index, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = &ks.modifiers;
        // Clipboard/selection chords — platform modifier covers cmd on
        // macOS and ctrl on Windows/Linux.
        if (mods.platform || mods.control) && !mods.alt && !mods.function {
            match ks.key.as_str() {
                "a" if ks.key_char.is_none() => {
                    self.selected_range = 0..self.content.len();
                    self.selection_reversed = false;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "c" if ks.key_char.is_none() && !self.selected_range.is_empty() => {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.content[self.selected_range.clone()].to_string(),
                    ));
                    cx.stop_propagation();
                    return;
                }
                "x" if ks.key_char.is_none() && !self.selected_range.is_empty() => {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.content[self.selected_range.clone()].to_string(),
                    ));
                    self.replace_text_in_range(None, "", window, cx);
                    return;
                }
                "v" if ks.key_char.is_none() => {
                    if let Some(text) =
                        cx.read_from_clipboard().and_then(|item| item.text())
                    {
                        // Single-line field: newline-bearing clipboard
                        // text collapses like gpui's example.
                        self.replace_text_in_range(
                            None,
                            &text.replace(['\r', '\n'], " "),
                            window,
                            cx,
                        );
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        // Modified keys that are not editing chords belong to the
        // overlay (help/palette chords, etc.) — never swallow them.
        if mods.platform || mods.control || mods.alt || mods.function {
            return;
        }
        match ks.key.as_str() {
            "backspace" => self.delete(false, window, cx),
            "delete" => self.delete(true, window, cx),
            "left" | "right" | "home" | "end" => {
                self.move_caret(&ks.key, mods.shift, cx)
            }
            _ => {}
        }
    }

    /* ------------------------- text geometry ------------------------- */

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn grapheme_boundary_before(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn grapheme_boundary_after(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.grapheme_boundary_before(offset)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.grapheme_boundary_after(offset)
    }
}

/* ------------------------- EntityInputHandler ------------------------ */

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    /// The production commit path — `insertText`, IME commit, paste
    /// through the platform input handler all land here. Single-line
    /// contract: control characters that would break the line
    /// (`\n` from Enter's simulated `key_char`, `\t` from Tab, `\r`)
    /// collapse to a space exactly like the paste path.
    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let new_text = new_text.replace(['\r', '\n', '\t'], " ");
        self.content = (self.content[0..range.start].to_owned()
            + &new_text
            + &self.content[range.end..])
        .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    /// IME composition update — `new_text` is inserted and stays
    /// marked until `replace_text_in_range` commits it.
    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        self.content = (self.content[0..range.start].to_owned()
            + new_text
            + &self.content[range.end..])
        .into();
        if new_text.is_empty() {
            self.marked_range = None;
        } else {
            self.marked_range = Some(range.start..range.start + new_text.len());
        }
        self.selected_range = new_selected_range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .map(|new_range| {
                range.start + new_range.start..range.start + new_range.end
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let last_layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                bounds.left() + last_layout.x_for_index(range.start) - self.scroll_x,
                bounds.top(),
            ),
            point(
                bounds.left() + last_layout.x_for_index(range.end) - self.scroll_x,
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds?;
        // `localize` yields the point relative to the field's origin;
        // add back the horizontal scroll so the x lands in text space.
        let local = bounds.localize(&point)?;
        let utf8_index = self
            .last_layout
            .as_ref()?
            .closest_index_for_x(local.x + self.scroll_x);
        Some(self.offset_to_utf16(
            utf8_index.min(self.content.len()),
        ))
    }
}

/* ------------------------------ painting ------------------------------ */

struct FieldElement {
    input: Entity<TextField>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl IntoElement for FieldElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for FieldElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let marked_range = input.marked_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();
        let scroll_x = input.scroll_x;

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), style.color.opacity(0.5))
        } else {
            (content, style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(marked_range) = marked_range.as_ref() {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end - marked_range.start,
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked_range.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let display_len = display_text.len();
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        // Viewport: keep the caret inside the field's width. The
        // scroll offset persists on the entity so paint, mouse hit
        // testing and IME bounds all agree.
        let caret_x = line.x_for_index(cursor.min(display_len));
        let mut next_scroll = scroll_x;
        if caret_x - next_scroll > bounds.size.width - px(8.0) {
            next_scroll = caret_x - (bounds.size.width - px(8.0));
        }
        if caret_x - next_scroll < px(0.0) {
            // `x_for_index` is never negative — scrolling back to the
            // caret's own offset is always in range.
            next_scroll = caret_x;
        }
        if next_scroll != scroll_x {
            self.input.update(cx, |input, _| {
                input.scroll_x = next_scroll;
            });
        }
        let scroll_x = next_scroll;

        let cursor_pos = caret_x - scroll_x;
        let (selection, cursor) = if selected_range.is_empty() {
            (
                None,
                Some(gpui::fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top()),
                        gpui::size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    gpui::blue(),
                )),
            )
        } else {
            (
                Some(gpui::fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start) - scroll_x,
                            bounds.top(),
                        ),
                        point(
                            bounds.left()
                                + line.x_for_index(selected_range.end)
                                - scroll_x,
                            bounds.bottom(),
                        ),
                    ),
                    gpui::rgba(0x3311ff30),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (focus_handle, scroll_x) = {
            let input = self.input.read(cx);
            (input.focus_handle.clone(), input.scroll_x)
        };
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(
                bounds,
                self.input.clone(),
            ),
            cx,
        );
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection)
        }
        let line = prepaint.line.take().unwrap();
        line.paint(
            point(bounds.left() - scroll_x, bounds.top()),
            window.line_height(),
            window,
            cx,
        )
        .unwrap();

        if focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("text-field")
            .w_full()
            .key_context(FIELD_CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .overflow_hidden()
            .on_key_down(cx.listener(|view, event, window, cx| {
                view.on_key_down(event, window, cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(TextField::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(TextField::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(TextField::on_mouse_up))
            .on_mouse_move(cx.listener(TextField::on_mouse_move))
            .child(FieldElement {
                input: cx.entity(),
            })
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
