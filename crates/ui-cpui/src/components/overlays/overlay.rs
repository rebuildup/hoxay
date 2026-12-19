//! Shared helpers for the overlay primitives ported in issue #931
//! (dialog/popover/tooltip/sheet/menu/select/context-menu/command/
//! autocomplete). The Web sources use `dropdown-glass` /
//! `dialog-glass` utilities built on `backdrop-filter`. Pen shell overlays
//! share the glass fill and border below and apply their own effects.

use cpui::accesskit::Role;
use cpui::{Container, Style, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::MountCx;
use crate::tokens::Tokens;

/// Pen glass fill and border shared by shell overlays. Each master adds its own effects.
pub(crate) fn glass_surface(tokens: Tokens, radius: f32) -> Style {
    glass_fill(tokens, radius).border(1.0, tokens.overlay_border)
}

/// Glass whose Pen stroke is centered rather than inset.
pub(crate) fn centered_glass_surface(tokens: Tokens, radius: f32) -> Style {
    glass_fill(tokens, radius).centered_stroke(1.0, tokens.overlay_border)
}

fn glass_fill(tokens: Tokens, radius: f32) -> Style {
    Style::column()
        .rounded(radius)
        .bg(tokens.dropdown_glass)
}

/// Tailwind CSS line box (px) for the type ramp. CPUI derives text
/// height from font metrics (~1.2em), which under-sizes every Tailwind
/// rung (`text-sm` 14/20, `text-xs` 12/16, `text-2xs` 11/16 …); the
/// Web leg's geometry uses the CSS line box, so text helpers wrap
/// runs in `min_h(line_height)` to match.
pub fn type_line_height(size: f32) -> f32 {
    match size as i32 {
        7 => 7.0,   // text-5xs
        8 => 8.0,   // text-4xs
        10 => 14.0, // text-3xs
        11 => 16.0, // text-2xs
        12 => 16.0, // text-xs
        14 => 20.0, // text-sm
        16 => 24.0, // text-base
        18 => 28.0, // text-lg
        20 => 28.0, // text-xl
        24 => 32.0, // text-2xl
        _ => size * 1.2,
    }
}

/// Plain text child inside a `children` closure (the element must be
/// dropped to register, matching `mount.rs` / `alert.rs`). Wrapped in
/// its Tailwind line box — see [`type_line_height`].
pub fn text(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color) {
    // `justify_center` approximates CSS half-leading: single-line
    // runs center in the line box; taller (wrapped) content fills it.
    ui.column()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
            drop(ui.text(s.to_string()).text_size(size).text_color(color));
        });
}

/// [`text`] at `font-medium` — Web `font-medium` runs (Toggle base
/// class, section titles) where the weight changes measured width.
pub fn text_medium(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color) {
    ui.column()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
            drop(
                ui.text(s.to_string())
                    .text_size(size)
                    .font_medium()
                    .text_color(color),
            );
        });
}

/// [`text`] variant for Web `truncate`/`whitespace-nowrap` runs: cpui
/// has no nowrap-without-ellipsis text, and wrapping costs a
/// per-frame `wrap::measure` pass — single-line is both faithful and
/// cheaper (issue #939 perf axis).
pub fn text_nowrap(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color) {
    ui.column()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
            drop(
                ui.text(s.to_string())
                    .text_size(size)
                    .text_color(color)
                    .truncate(),
            );
        });
}

/// [`text`] variant for Web `text-center` block text (`py-4
/// text-center` surface status lines): the run must claim the full
/// container width or `Sizing::Fit` shrink-wraps to the longest line
/// and `Align::Start` keeps every wrapped line left-aligned — long
/// detail strings (plugin exec errors) then overflow the panel
/// instead of wrapping centered like the Web `<p>`.
pub fn text_center(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color) {
    ui.column()
        .w_fill()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
            drop(
                ui.text(s.to_string())
                    .text_size(size)
                    .text_color(color)
                    .text_align(cpui::Align::Center)
                    .w_fill(),
            );
        });
}

/// [`text`] variant constrained to the container width for Web block
/// text that wraps (`<p>` error/detail lines): `Sizing::Fit` text
/// shrink-wraps and can push unbroken runs past the panel edge.
pub fn text_block(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color) {
    ui.column()
        .w_fill()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
            drop(
                ui.text(s.to_string())
                    .text_size(size)
                    .text_color(color)
                    .w_fill(),
            );
        });
}

/// [`text`] with an explicit CSS `line-height` in px, for Web sources
/// that override the `text-*` default with `leading-*`.
pub fn text_lh(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color, lh: f32) {
    drop(
        ui.text(s.to_string())
            .text_size(size)
            .line_height(lh)
            .text_color(color),
    );
}

/// Concatenate all descendant text of a node list (labels).
pub fn label_of(children: &[Node]) -> String {
    children.iter().map(Node::text_content).collect()
}

/// `props` string accessor.
pub fn prop_str<'a>(props: &'a Value, key: &str) -> Option<&'a str> {
    props.get(key).and_then(Value::as_str)
}

/// `props` bool accessor.
pub fn prop_bool(props: &Value, key: &str) -> bool {
    props.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// `props` number→f32 accessor.
pub fn prop_f32(props: &Value, key: &str) -> Option<f32> {
    props.get(key).and_then(Value::as_f64).map(|v| v as f32)
}

/// Stack wrapper carrying an AccessKit semantic node on the stack
/// itself (hoxay #1162: container aria describes the element's own
/// `Id`, so assistive actions land on the same node app code can
/// answer). `build` renders the visible content. `fill_w`/`fill_h`
/// stretch the stack to the parent's width/height for
/// `w-full`/`h-full` content. For roles that advertise `Click`
/// (Button, MenuItem, ListBoxOption, …) the *interactive element
/// inside* must carry the aria instead — a press on this stack's node
/// reaches no handler.
pub fn surface(
    ui: &mut Ui<'_>,
    role: Role,
    label: &str,
    fill_w: bool,
    fill_h: bool,
    build: impl FnOnce(&mut Ui<'_>),
) {
    let stack = ui.stack();
    let stack = if fill_w { stack.w_fill() } else { stack };
    let stack = if fill_h { stack.h_fill() } else { stack };
    stack
        .aria_role(role)
        .aria_label(label.to_string())
        .children(|ui| build(ui));
}

/// `surface` variant that also sets `aria_value` — the control's text
/// content, distinct from its accessible name (issue #1258: a tile
/// paints a short visible label inside a descriptively-named button;
/// the Web leg's `innerText` sees it while the button's AX descendants
/// are name-suppressed, so the value channel carries the content).
pub fn surface_value(
    ui: &mut Ui<'_>,
    role: Role,
    label: &str,
    value: &str,
    fill_w: bool,
    fill_h: bool,
    build: impl FnOnce(&mut Ui<'_>),
) {
    let stack = ui.stack();
    let stack = if fill_w { stack.w_fill() } else { stack };
    let stack = if fill_h { stack.h_fill() } else { stack };
    stack
        .aria_role(role)
        .aria_label(label.to_string())
        .aria_value(value.to_string())
        .children(|ui| build(ui));
}

/// `surface` variant for components whose Web root shrink-wraps even
/// inside stretch-aligned columns (inline-level / `fit-content` roots
/// like `inline-flex` triggers). `align_self: start` opts out of the
/// column cross-Stretch default; explicit `w_fill`/`h_fill` children
/// still fill via the Grow arms.
pub fn surface_fit(
    ui: &mut Ui<'_>,
    role: Role,
    label: &str,
    fill_w: bool,
    fill_h: bool,
    build: impl FnOnce(&mut Ui<'_>),
) {
    let stack = ui.stack().self_start();
    let stack = if fill_w { stack.w_fill() } else { stack };
    let stack = if fill_h { stack.h_fill() } else { stack };
    stack
        .aria_role(role)
        .aria_label(label.to_string())
        .children(|ui| build(ui));
}

/// Lucide-style icon canvas metrics. Inside `ui.button` the Web
/// `buttonVariants` `[&_svg]:-mx-0.5` rule shrinks every descendant
/// icon's layout footprint by 2px on each side while the glyph still
/// paints `size` centered on it — cpui has no negative margins, so the
/// canvas claims `size - 4` and the icon rect shifts `dx = -2`.
/// Returns `(canvas_w, canvas_h, icon_dx)`; apply `dx` to the icon
/// rect's x only.
pub fn icon_canvas_metrics(cx: &MountCx, size: f32) -> (f32, f32, f32) {
    if cx.in_button_icon {
        (size - 4.0, size, -2.0)
    } else {
        (size, size, 0.0)
    }
}

/// 1×1 visually-hidden control surrogate — Base UI renders hidden
/// inputs and internal dismiss buttons that the Web observer sees as
/// 1×1 semantic nodes.
pub fn hidden(ui: &mut Ui<'_>, role: Role, label: &str) {
    ui.canvas(1.0, 1.0)
        .aria_role(role)
        .aria_label(label.to_string())
        .paint(|_| {});
}

/// `ui.row()` pre-annotated with an ARIA node on the row's own element
/// (hoxay #1162): `children_with_response` reports `clicked` for this
/// `Id`, so an assistive press is the same event a pointer click
/// produces — unlike [`surface`], whose stack node owns no handler.
/// Use for roles that advertise `Click` (Button, MenuItem,
/// ListBoxOption, …); pair with [`surface`] for non-actionable
/// ancestors like `ListItem`.
pub fn aria_row<'u, 'a>(ui: &'u mut Ui<'a>, role: Role, label: &str) -> Container<'u, 'a> {
    ui.row().aria_role(role).aria_label(label)
}

/// Context-menu press point (issue #1217): canonical `ContextMenuTrigger`
/// opens at the pointer's press position (Base UI `contextmenu`
/// coordinates), not the trigger rect or the frame's latest pointer.
/// The secondary-button press edge recorded by the winit adapter
/// (`Input::pointer_edges`, #1181) is authoritative; the aggregate
/// `input.pointer` is the fallback for synthetic input and
/// cursor-outside presses. `None` keeps the menu closed, matching the
/// pre-#1217 no-pointer behavior.
pub fn context_menu_point(ui: &Ui<'_>) -> Option<(f32, f32)> {
    ui.input()
        .pointer_edges
        .iter()
        .rev()
        .find(|e| e.button == cpui::PointerButton::Secondary && e.down)
        .and_then(|e| e.pos)
        .or_else(|| ui.input().pointer)
}

/// Vertical room a float placed by [`cpui::Place::Anchored`] can use — the
/// larger of the below/above gaps, so the auto-flip resolution always
/// measures the cap against the side it actually lands on (issue
/// #1217, canonical `max-h-(--available-height)`).
pub fn anchored_avail_h(ui: &Ui<'_>, anchor: cpui::Rect, gap: f32) -> f32 {
    let (_, win_h) = ui.window_size();
    let below = win_h - cpui::FLOAT_GAP - (anchor.y + anchor.h + gap);
    let above = anchor.y - gap - cpui::FLOAT_GAP;
    below.max(above).max(0.0)
}

/// Canonical menu width cap — `max-w-[calc(100vw-2rem)]` on
/// `ContextMenuContent`/`DropdownMenuContent` (issue #1217).
pub fn menu_max_w(ui: &Ui<'_>) -> f32 {
    (ui.window_size().0 - 32.0).max(0.0)
}

/// Text content of the first descendant component whose export name
/// is in `exports` — the ARIA-labelledby target (e.g. `DialogTitle`).
pub fn child_text(children: &[Node], exports: &[&str]) -> Option<String> {
    for node in children {
        match node {
            Node::Component {
                component,
                children,
                ..
            } => {
                if let Some(name) = component.rsplit('#').next() {
                    if exports.contains(&name) {
                        return Some(children.iter().map(Node::text_content).collect());
                    }
                }
                if let Some(t) = child_text(children, exports) {
                    return Some(t);
                }
            }
            Node::Layout { children, .. } => {
                if let Some(t) = child_text(children, exports) {
                    return Some(t);
                }
            }
            Node::Text { .. } => {}
        }
    }
    None
}
