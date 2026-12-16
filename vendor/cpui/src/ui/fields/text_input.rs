//! Single-line and multiline text inputs with selection, clipboard, caret placement and IME.

use std::fmt::Display;
use std::ops::Range;

use cpui_render::{Color, Font};

use super::{Element, IconName, Kind, Response, Size, Ui, Widget};
use crate::context::ImeTarget;
use crate::edit::{self, Cursor};
use crate::element::{CaretStyle, Content};
use crate::input::CursorIcon;
use crate::input::KeySet;
use crate::style::{Sizing, Style};

#[path = "../text_input_editor.rs"]
mod editor;

use editor::{Editor, Layout};

/// A text input, declared with [`Ui::text_input`].
///
/// # Examples
///
/// ```
/// # let mut notes = String::new();
/// # cpui::doctest::show(move |ui| {
/// ui.text_input(&mut notes).placeholder("Notes").multiline(4).w(320);
/// # });
/// ```
#[derive(Debug)]
pub struct TextInput<'v> {
    value: &'v mut String,
    placeholder: Range<u32>,
    width: Sizing,
    rows: Option<u32>,
    /// A floor on the framed height, applied as `min_height` so it wins
    /// over the rows-derived fixed height (hoxay #1024 patch).
    min_h: Option<f32>,
    autofocus: bool,
    /// No frame or padding: the editable part of a combobox, which draws the frame.
    bare: bool,
    /// No frame or padding, but still a plain text field (hoxay #1015 patch).
    unstyled: bool,
    password: bool,
    revealable: bool,
    read_only: bool,
    max_length: Option<usize>,
    icon: Option<IconName>,
    icon_end: Option<IconName>,
    clearable: bool,
    clear_size: Option<(f32, f32)>,
    text_font: Option<Font>,
    text_colors: Option<(Color, Color)>,
    caret_style: Option<CaretStyle>,
    /// Escape clears the text and keeps focus instead of blurring
    /// (hoxay #1015 patch — canonical search `onSearchKeyDown`).
    escape_clears: bool,
    size: Size,
}

impl<'a> Ui<'a> {
    /// A text area editing `value`: three rows of wrapping text, in which Enter starts a new
    /// line. The same as [`text_input`](Self::text_input) with
    /// [`multiline(3)`](Element::multiline); call `multiline` for another number of rows.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut notes = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.textarea(&mut notes).placeholder("Notes");
    /// ui.textarea(&mut notes).multiline(6);
    /// # });
    /// ```
    pub fn textarea<'u>(&'u mut self, value: &'u mut String) -> Element<'u, 'a, TextInput<'u>> {
        self.text_input(value).multiline(3)
    }

    /// A text input editing `value`.
    ///
    /// It fills the width by default and takes focus on click, then typing, IME input and editing
    /// keys. Enter in a single line sets [`submitted`](Element::submitted).
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut query = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// if ui.text_input(&mut query).placeholder("Search").submitted() {
    ///     // Start searching after Enter.
    /// }
    /// # });
    /// ```
    pub fn text_input<'u>(&'u mut self, value: &'u mut String) -> Element<'u, 'a, TextInput<'u>> {
        let input = TextInput {
            value,
            placeholder: 0..0,
            width: Sizing::FILL,
            rows: None,
            min_h: None,
            autofocus: false,
            bare: false,
            unstyled: false,
            password: false,
            revealable: false,
            read_only: false,
            max_length: None,
            icon: None,
            icon_end: None,
            clearable: false,
            clear_size: None,
            text_font: None,
            text_colors: None,
            caret_style: None,
            escape_clears: false,
            size: Size::Medium,
        };
        Element::new(self, input)
    }
}

impl Element<'_, '_, TextInput<'_>> {
    /// Text shown while empty.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut email = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut email).placeholder("name@example.com");
    /// # });
    /// ```
    pub fn placeholder(mut self, text: impl Display) -> Self {
        let range = self.ui.push_text(text);
        self.spec().placeholder = range;
        self
    }

    /// The width; a plain length is a fixed width.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut code = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut code).placeholder("Code").w(120);
    /// # });
    /// ```
    pub fn w(self, width: impl Into<Sizing>) -> Self {
        let width = width.into();
        self.with(|i| i.width = width)
    }

    /// Takes the remaining width (the default).
    ///
    /// # Examples
    ///
    /// ```
    /// # cpui::doctest::show(move |ui| {
    /// ui.row().w_fill().gap(8).children(|ui| {
    ///     ui.text("Name");
    ///     ui.text_input(&mut String::new()).w_fill();
    /// });
    /// # });
    /// ```
    pub fn w_fill(self) -> Self {
        self.w(Sizing::FILL)
    }

    /// The theme's small control height and note font size.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut filter = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut filter).placeholder("Filter").small();
    /// # });
    /// ```
    pub fn small(self) -> Self {
        self.with(|i| i.size = Size::Small)
    }

    /// The theme's large control height.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut query = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut query).placeholder("Search everything").large();
    /// # });
    /// ```
    pub fn large(self) -> Self {
        self.with(|i| i.size = Size::Large)
    }

    /// The size of the widget this input belongs to.
    pub(crate) fn control_size(self, size: Size) -> Self {
        self.with(|i| i.size = size)
    }

    /// Shows `rows` rows of wrapping text; Enter inserts a line break.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut body = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut body).placeholder("Message").multiline(5);
    /// # });
    /// ```
    pub fn multiline(self, rows: u32) -> Self {
        self.with(|i| i.rows = Some(rows.max(1)))
    }

    /// A floor on the framed height in pixels; wins over the
    /// rows-derived height, matching CSS `min-height` on a textarea.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut notes = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.textarea(&mut notes).min_h(64.0);
    /// # });
    /// ```
    pub fn min_h(self, px: f32) -> Self {
        self.with(|i| i.min_h = Some(px))
    }

    /// Takes the focus when first shown.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut name = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut name).autofocus();
    /// # });
    /// ```
    pub fn autofocus(self) -> Self {
        self.with(|i| i.autofocus = true)
    }

    /// The placeholder, as text already in the frame's strings.
    pub(super) fn placeholder_range(mut self, text: Range<u32>) -> Self {
        self.spec().placeholder = text;
        self
    }

    /// Drops the frame and the padding, for a widget that draws them around the input, and
    /// describes the input as a combobox.
    pub(super) fn bare(self) -> Self {
        self.with(|i| i.bare = true)
    }

    /// Drops the frame and the padding while keeping the plain
    /// text-input role — the `unstyled` SidebarInput analogue (hoxay
    /// #1015 patch).
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut query = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut query).placeholder("Search").unstyled();
    /// # });
    /// ```
    pub fn unstyled(self) -> Self {
        self.with(|i| i.unstyled = true)
    }

    /// Draws every character as a dot.
    ///
    /// Copy and cut are blocked, assistive technology gets dots, and it is always single-line.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut secret = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut secret).placeholder("Password").password();
    /// # });
    /// ```
    pub fn password(self) -> Self {
        self.with(|i| i.password = true)
    }

    /// Adds a button to a [password](Self::password) input that shows what was typed, and
    /// hides it again. The input starts hidden. Ignored without `password`.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut secret = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut secret).password().revealable();
    /// # });
    /// ```
    pub fn revealable(self) -> Self {
        self.with(|i| i.revealable = true)
    }

    /// Makes the text read-only.
    ///
    /// The input still takes the focus, and its text can be selected and copied.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut token = String::from("a1b2-c3d4");
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut token).read_only();
    /// # });
    /// ```
    pub fn read_only(self) -> Self {
        self.with(|i| i.read_only = true)
    }

    /// Limits typing and pasting to `length` characters.
    ///
    /// Longer existing text is left as it is.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut code = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut code).placeholder("6-digit code").max_length(6);
    /// # });
    /// ```
    pub fn max_length(self, length: usize) -> Self {
        self.with(|i| i.max_length = Some(length))
    }

    /// An icon before the text. A multiline input ignores it.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::IconName;
    /// # let mut query = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut query).placeholder("Search").icon(IconName::Search);
    /// # });
    /// ```
    pub fn icon(self, icon: IconName) -> Self {
        self.with(|i| i.icon = Some(icon))
    }

    /// An icon after the text. A multiline input ignores it.
    ///
    /// # Examples
    ///
    /// ```
    /// # use cpui::IconName;
    /// # let mut path = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut path).icon_end(IconName::Folder);
    /// # });
    /// ```
    pub fn icon_end(self, icon: IconName) -> Self {
        self.with(|i| i.icon_end = Some(icon))
    }

    /// Shows a clear button at the end while there is text.
    ///
    /// Clearing reports [`changed`](Element::changed), keeping focus. Ignored if multiline.
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut query = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut query).placeholder("Filter").clearable();
    /// # });
    /// ```
    pub fn clearable(self) -> Self {
        self.with(|i| i.clearable = true)
    }

    /// Uses a fixed square hit target and glyph size for the clear button.
    pub fn clear_button_size(self, target: f32, glyph: f32) -> Self {
        self.with(|i| {
            i.clearable = true;
            i.clear_size = Some((target, glyph));
        })
    }

    /// Sets the font, value color and placeholder color of the editable text.
    pub fn text_style(self, font: Font, foreground: Color, placeholder: Color) -> Self {
        self.with(|i| {
            i.text_font = Some(font);
            i.text_colors = Some((foreground, placeholder));
        })
    }

    /// Sets the caret color, height and gap after the caret before a focused placeholder.
    pub fn caret_style(self, color: Color, height: f32, placeholder_gap: f32) -> Self {
        self.with(|input| {
            input.caret_style = Some(CaretStyle {
                color,
                height: height.max(1.0),
                placeholder_gap: placeholder_gap.max(0.0),
            });
        })
    }

    /// Escape clears the text and keeps focus instead of blurring
    /// (hoxay #1015 patch — canonical search `onSearchKeyDown` Escape →
    /// `setQuery("")` leaves the input focused).
    ///
    /// # Examples
    ///
    /// ```
    /// # let mut query = String::new();
    /// # cpui::doctest::show(move |ui| {
    /// ui.text_input(&mut query).placeholder("Search").escape_clears();
    /// # });
    /// ```
    pub fn escape_clears(self) -> Self {
        self.with(|i| i.escape_clears = true)
    }
}

impl Widget for TextInput<'_> {
    fn show(self, ui: &mut Ui<'_>) -> Response {
        let TextInput {
            value,
            placeholder,
            width,
            rows,
            min_h,
            autofocus,
            bare,
            unstyled,
            password,
            revealable,
            read_only,
            max_length,
            icon,
            icon_end,
            clearable,
            clear_size,
            text_font,
            text_colors,
            caret_style,
            escape_clears,
            size: control,
        } = self;
        let rows = if password { None } else { rows };
        let id = ui.next_id(Kind::Input);
        let disabled = ui.disabled;
        if autofocus && !disabled && ui.ctx.full_rect_of(id).is_none() {
            ui.ctx.request_widget_focus(id);
        }
        let mut response = ui.respond(id);
        let theme = ui.ctx.theme;
        let font = text_font.unwrap_or_else(|| Font::ui(control.font(&theme)));
        let size = font.size;
        let metrics = ui.renderer.font_system().metrics(font);
        let line = theme.text_leading.and_then(|leading| leading(size))
            .unwrap_or((metrics.ascent + metrics.descent).ceil());
        let pad = (
            control.padding(&theme) * 10.0 / 14.0,
            ((control.height(&theme) - line) / 2.0).max(2.0),
        );
        let pad = if bare || unstyled { (0.0, 0.0) } else { pad };
        let multiline = rows.is_some();
        let clear_size = clear_size.filter(|_| !multiline);
        // Icons or a clear button move the border to the outer row and drop the side padding.
        let revealable = password && revealable;
        let grouped =
            !multiline && (icon.is_some() || icon_end.is_some() || clearable || revealable);
        let inset = if grouped { 0.0 } else { pad.0 };
        let (group, clear) = (id.with("group"), id.with("clear"));
        let clear_response = ui.respond(clear);
        let cleared = clearable && !read_only && clear_response.clicked;
        let focus_group = grouped && (cleared || ui.respond(group).clicked);
        let clear_hover = grouped && clear_response.hovered;
        // Shown as typed while its button is on; hidden again when the input goes away.
        let reveal = id.with("reveal");
        let frame = ui.ctx.frames;
        let mut revealed = revealable && ui.ctx.toggles.get(&reveal).is_some_and(|&(on, _)| on);
        let reveal_response = revealable.then(|| ui.respond(reveal));
        if reveal_response.is_some_and(|r| r.clicked) {
            revealed = !revealed;
        }
        if revealable {
            ui.ctx.toggles.insert(reveal, (revealed, frame));
        }
        let focus_group = focus_group || reveal_response.is_some_and(|r| r.clicked);
        let reveal_hover = reveal_response.is_some_and(|r| r.hovered);
        let last = response.last_rect;
        let view = (last.w - 2.0 * inset, last.h - 2.0 * pad.1);
        // A multiline input cannot wrap without a width; rebuild after layout.
        if multiline && last.w <= 0.0 {
            ui.ctx.relayout = true;
        }

        // The text and its caret, as the pointer, touch and keys change them this frame.
        let ctx = &mut *ui.ctx;
        let kept = ctx.carets.get(&id).map(|&(cursor, scroll, _)| (cursor, scroll));
        let mut scroll = kept.map_or((0.0, 0.0), |(_, scroll)| scroll);
        let (wrapped, lines) = match multiline {
            true => ctx.wraps.remove(&id).map(|(w, l, _)| (w, l)).unwrap_or_default(),
            false => (Default::default(), std::mem::take(&mut ctx.scratch_lines)),
        };
        let mut editor = Editor {
            id,
            value,
            // Placed below, once the text is this frame's.
            cursor: Cursor::at(0),
            lines,
            wrapped,
            layout: Layout {
                renderer: ui.renderer,
                font,
                advance: match multiline {
                    true => crate::wrap::line_advance(line, size),
                    false => line,
                },
                password: password && !revealed,
            },
            // Before the width is known, only paragraphs break: a pixel would put every
            // character on a line of its own.
            wrap: multiline.then_some(if last.w > 0.0 {
                view.0.max(1.0)
            } else {
                f32::INFINITY
            }),
            multiline,
            read_only,
            max_length,
            escape_clears,
        };
        let set_by_access = ctx.access_value.take_if(|(target, _)| *target == id);
        if let Some((_, text)) = set_by_access.filter(|_| !read_only) {
            response.changed |= editor.set(text);
        }
        if cleared && !editor.value.is_empty() {
            editor.value.clear();
            response.changed = true;
        }
        if focus_group && !disabled {
            (ctx.focus, ctx.focus_claimed) = (Some(id), true);
        }
        editor.cursor = match kept {
            Some((cursor, _)) => cursor.clamp(editor.value),
            None => Cursor::at(editor.value.len()),
        };
        editor.relayout();
        let to_text =
            |(x, y): (f32, f32)| (x - last.x - inset + scroll.0, y - last.y - pad.1 + scroll.1);
        if let Some(at) = ctx.input.pointer.map(to_text).filter(|_| !disabled) {
            editor.pointer(ctx, id, at);
        }
        if !disabled {
            ctx.editables.push(id);
        }
        if ctx.touch.long_press == Some(id)
            && let Some(at) = ctx.input.pointer.map(to_text)
        {
            editor.long_press(ctx, id, at);
        }
        let focused = ctx.focus == Some(id) && !disabled;
        if focused && ctx.touch.owner == Some(id) {
            response.changed |= editor.touch(ctx, to_text);
        }
        if focused {
            ctx.claim_keys(KeySet::EDITING);
        }
        if ctx.tabbed == Some(id) {
            ctx.tabbed = None;
            editor.cursor = Cursor::all(editor.value);
        }
        // Assistive technology set a selection range: character ordinals
        // into the value become the editor's anchor/caret bytes (#1204).
        if let Some((_, (anchor, focus))) =
            ctx.access_selection.take_if(|(target, _)| *target == id)
        {
            editor.cursor = Cursor::span(
                edit::char_byte(&editor.value, anchor),
                edit::char_byte(&editor.value, focus),
            );
        }
        if focused {
            editor.keys(ctx, &mut response);
        }

        let caret_point = editor.caret_point();
        scroll = editor.scroll_to(caret_point, scroll, view, line);
        let cursor = editor.cursor;
        ctx.carets.insert(id, (cursor, scroll, ctx.frames));
        // Report the selection's ends for touch handles, omitting an end scrolled out of view. A
        // long press on no text leaves only a caret, until typing or a key press.
        let typed = !ctx.input.text.is_empty() || !ctx.input.keys.is_empty();
        let collapsed = !cursor.has_selection();
        let keep =
            !collapsed || (!typed && (ctx.touch.long_press == Some(id) || ctx.touch.collapsed));
        if focused && ctx.touch.owner == Some(id) && keep {
            let origin = (last.x + inset - scroll.0, last.y + pad.1 - scroll.1);
            let range = cursor.selection();
            let ends = [range.start, range.end].map(|pos| {
                // The caret's handle stays with the caret, on the side it is drawn against.
                let (x, y) = match pos == cursor.caret {
                    true => editor.caret_point(),
                    false => editor.point(pos),
                };
                let (x, y) = (origin.0 + x, origin.1 + y);
                let inside = x >= last.x - 1.0
                    && x <= last.right() + 1.0
                    && y >= last.y - 1.0
                    && y + line <= last.bottom() + 1.0;
                inside.then_some((x, y, y + line))
            });
            ctx.touch.write(true, ends, collapsed);
        }

        // The frame: its border follows hover and focus, and icons sit in an outer row.
        if response.hovered || response.pressed {
            ui.ctx.cursor = CursorIcon::Text;
        }
        let hover = ui.ctx.animate(id, 0, if response.hovered { 1.0 } else { 0.0 });
        let ring = ui.ctx.animate(id, 1, if focused { 1.0 } else { 0.0 });
        let invalid = ui.invalid;
        let advance = editor.layout.advance;
        let height = line + advance * (rows.unwrap_or(1) - 1) as f32;
        let framed = |base: Style| {
            let frame_height = clear_size.map_or(height, |(target, _)| height.max(target));
            let base = base.w(width).h(frame_height + 2.0 * pad.1).px(pad.0);
            if unstyled {
                return base;
            }
            base.rounded(theme.radius)
                .bg(theme.surface)
                .field_frame(&theme, (hover, ring, ring), invalid)
                .dimmed(&theme, disabled)
        };
        let style = if bare || unstyled {
            Style::default().w(width).h(height)
        } else if grouped {
            Style::default().w(Sizing::FILL).h(height + 2.0 * pad.1).py(pad.1)
        } else {
            framed(Style::default()).py(pad.1)
        };
        let style = match (min_h, caret_style) {
            (min_h, Some(caret)) => style.min_h(min_h.unwrap_or(0.0).max(caret.height)),
            (Some(px), None) => style.min_h(px),
            (None, None) => style,
        };
        let colors = text_colors.unwrap_or((theme.foreground, theme.muted_foreground));
        let (element, text, placeholder_shown, caret) =
            editor.element(ui, placeholder, focused, caret_point, scroll, (colors.0, colors.1, caret_style));
        let filled = !editor.value.is_empty();
        let muted = colors.1;
        let glyph = size + 2.0;
        if grouped {
            let row = Style::row().gap(theme.spacing * 0.75);
            let row = if clear_size.is_some() { row.gap(8.0).items_center() } else { row };
            let outer = ui.open(framed(row), Content::Box);
            if !disabled {
                ui.ctx.widgets.push((group, outer));
            }
            if let Some(icon) = icon {
                ui.icon_leaf(icon, glyph, muted);
            }
        }
        let node = ui.leaf(style, (0.0, height), element);
        // Only an editable input asks for the IME and soft keyboard; read-only text is still
        // selected and copied through keys and touch.
        if focused && !read_only {
            ui.ctx.ime = Some(ImeTarget { id, node, caret });
        }
        // Sets the first baseline so the text aligns with labels in a row.
        ui.ctx.tree.set_baseline(node, crate::paint::baseline_in(&metrics, line));
        ui.interactive(id, node);
        if grouped {
            if clearable && !read_only && filled {
                let color = if clear_hover { colors.0 } else { muted };
                let button = if let Some((target, glyph)) = clear_size {
                    let button = ui.open(
                        Style::row().w(target).h(target).items_center().justify_center(),
                        Content::Box,
                    );
                    ui.icon_leaf(IconName::Close, glyph, color);
                    ui.ctx.tree.close();
                    button
                } else {
                    ui.icon_leaf(IconName::Close, glyph, color)
                };
                if !disabled {
                    ui.ctx.widgets.push((clear, button));
                    if clear_hover {
                        ui.ctx.cursor = CursorIcon::Pointer;
                    }
                }
                let label = ui.push_text(ui.ctx.locale().clear);
                let access = ui.describe(clear, button, accesskit::Role::Button);
                (access.label, access.disabled) = (label, disabled);
            }
            if revealable {
                let color = if reveal_hover {
                    theme.foreground
                } else {
                    muted
                };
                let icon = if revealed {
                    IconName::EyeOff
                } else {
                    IconName::Eye
                };
                let button = ui.icon_leaf(icon, glyph, color);
                if !disabled {
                    ui.ctx.widgets.push((reveal, button));
                    if reveal_hover {
                        ui.ctx.cursor = CursorIcon::Pointer;
                    }
                }
                let locale = ui.ctx.locale();
                let label = if revealed {
                    locale.hide_password
                } else {
                    locale.show_password
                };
                let label = ui.push_text(label);
                let access = ui.describe(reveal, button, accesskit::Role::Button);
                (access.label, access.disabled) = (label, disabled);
                access.toggled = Some(revealed);
            }
            if let Some(icon) = icon_end {
                ui.icon_leaf(icon, glyph, muted);
            }
            ui.ctx.tree.close();
        }
        let role = if bare {
            accesskit::Role::ComboBox
        } else if password {
            accesskit::Role::PasswordInput
        } else if multiline {
            accesskit::Role::MultilineTextInput
        } else {
            accesskit::Role::TextInput
        };
        let access = ui.describe(id, node, role);
        if placeholder_shown {
            access.placeholder = text;
        } else {
            access.value = text;
        }
        // The editor's selection as character ordinals — anchor is the
        // stable end, caret the focus end, matching accesskit's
        // TextSelection (#1204). Password inputs count masked dots,
        // which map 1:1 onto the value's characters.
        access.text_selection = Some((
            edit::char_ord(&editor.value, cursor.anchor),
            edit::char_ord(&editor.value, cursor.caret),
        ));
        (access.disabled, access.read_only) = (disabled, read_only);
        response
    }
}
