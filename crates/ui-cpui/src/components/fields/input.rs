//! CPUI port of `src/components/ui/fields/input.tsx` `Input` (issues #931, #952).
//!
//! Spec source: the control span — `relative inline-flex w-full
//! rounded-lg border border-input bg-background shadow-xs/5`, inner
//! input `h-7.5 px-[calc(--spacing(3)-1px)] leading-7.5 sm:text-sm`
//! (1440px story viewport is ≥640px so the `sm:` values apply),
//! `disabled:opacity-64`, `placeholder:text-placeholder`,
//! `focus-visible:ring-[3px] ring-ring/24 ring-inset`.
//! Sizes (sm: values): compact h-7/px-9/text-xs, sm h-6.5/px-9,
//! default h-7.5/px-11, lg h-8.5/px-11; `font="mono"` → font-mono
//! tabular-nums.
//!
//! `Input` mounts cpui's real `ui.text_input` widget (#952): editing,
//! IME composition, selection, clipboard and the focus ring come from
//! the framework. The four T3 size rungs map onto the widget's three
//! `Size` slots by pinning all three `control_height_*` theme fields to
//! the rung height inside a per-instance theme clone — no global theme
//! change, so other components' evidence is unaffected. Editing state
//! lives in `MountCx.inputs` (keyed by `component_index`), the static
//! mount's stand-in for React state.
//!
//! `render_as` (the `AutocompleteInput` combobox path) keeps the
//! static styled-container + `role` surrogate: the combobox role is
//! not expressible through `ui.text_input`, which hardcodes
//! `Role::TextInput`.

use std::cell::RefCell;
use std::rc::Rc;

use cpui::accesskit::Role;
use cpui::{CursorIcon, Sizing, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::MountCx;
use crate::tokens::{Tokens, RADIUS};

#[derive(Clone, Copy)]
struct SizeSpec {
    h: f32,
    px: f32,
    font: f32,
    radius: f32,
}

fn size_spec(size: &str) -> SizeSpec {
    match size {
        "compact" => SizeSpec {
            h: 28.0,
            px: 9.0,
            font: 12.0,
            radius: 6.0,
        },
        "sm" => SizeSpec {
            h: 26.0,
            px: 9.0,
            font: 14.0,
            radius: RADIUS,
        },
        "lg" => SizeSpec {
            h: 34.0,
            px: 11.0,
            font: 14.0,
            radius: RADIUS,
        },
        _ => SizeSpec {
            h: 30.0,
            px: 11.0,
            font: 14.0,
            radius: RADIUS,
        },
    }
}

fn placeholder_color(t: &Tokens) -> cpui::Color {
    t.placeholder
}

/// Theme clone scoped to one input: the widget reads control metrics,
/// colors and radius from `ui.ctx.theme` while its element mounts, so
/// pinning the T3 rung values here reproduces the spec without
/// touching the app-wide theme.
fn scoped_theme(ui: &Ui<'_>, t: &Tokens, spec: SizeSpec) -> cpui::Theme {
    let mut theme = ui.theme();
    // All three slots pinned to the rung height — `Size` picks one of
    // them but every choice yields `spec.h`.
    theme.control_height_sm = spec.h;
    theme.control_height = spec.h;
    theme.control_height_lg = spec.h;
    theme.font_size_sm = spec.font;
    theme.font_size = spec.font;
    // Medium padding = spacing * 1.75 * (10/14) = spacing * 1.25.
    theme.spacing = spec.px / 1.25;
    theme.radius = spec.radius;
    // Control span: `bg-background`, `border-input`.
    theme.surface = t.background;
    theme.border = t.input;
    theme.border_strong = t.input;
    // `placeholder:text-placeholder`; `has-disabled:opacity-64`.
    theme.muted_foreground = t.placeholder;
    theme.disabled_opacity = 0.64;
    theme
}

/// Next editing-state slot for a text widget: `(component_index,
/// ordinal)` so several inputs inside one component stay independent.
fn next_input_state(cx: &mut MountCx, props: &Value) -> Rc<RefCell<String>> {
    if cx.input_component != cx.component_index {
        cx.input_component = cx.component_index;
        cx.input_ordinal = 0;
    }
    cx.input_ordinal += 1;
    let key = (cx.component_index, cx.input_ordinal);
    cx.inputs
        .entry(key)
        .or_insert_with(|| {
            Rc::new(RefCell::new(
                props
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            ))
        })
        .clone()
}

pub fn render(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    render_inner(ui, props, cx, false);
}

/// `Input size="sm"` for a controlled field. The owner supplies the
/// draft instead of reusing a story's component-index editing slot.
pub(crate) fn controlled_sm(
    ui: &mut Ui<'_>,
    tokens: &Tokens,
    value: &mut String,
    label: &str,
    placeholder: &str,
    disabled: bool,
) -> cpui::Response {
    ui.with_theme(scoped_theme(ui, tokens, size_spec("sm")), |ui| {
        ui.text_input(value)
            .placeholder(placeholder)
            .aria_label(label)
            .disabled(disabled)
            .autofocus()
            .response()
    })
}

/// Web `<Textarea>` — same control, but the runner's `labelOf` reads
/// `textContent` (the element's value text) before `placeholder`, so
/// a non-empty value is the accessible name.
pub fn render_textarea(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    render_inner(ui, props, cx, true);
}

/// Web `<Textarea>` height model (`ui/input.tsx`): `py-1.5` (12px
/// vertical) + `text-sm` line-height 20px per `rows`, floored by
/// `min-h-20` (80px) — a caller `min-h-*` class replaces the floor
/// (tailwind-merge last-wins). `resize-y`/multiline editing remain
/// recorded diffs; only the box height is reproduced.
fn textarea_height(props: &Value) -> f32 {
    let mut min_h = 80.0f32;
    if let Some(class) = props.get("className").and_then(Value::as_str) {
        for tok in class.split_whitespace() {
            if let Some(v) = tok.strip_prefix("min-h-") {
                if let Ok(n) = v.parse::<f32>() {
                    min_h = n * 4.0;
                }
            }
        }
    }
    let rows_h = props
        .get("rows")
        .and_then(Value::as_u64)
        .map(|r| r as f32 * 20.0 + 14.0)
        .unwrap_or(0.0);
    min_h.max(rows_h)
}

fn render_inner(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx, textarea: bool) {
    let state = next_input_state(cx, props);
    render_value(ui, props, cx, textarea, &mut state.borrow_mut());
}

/// Product forms can own the value independently of the story's mount
/// ordinal. Selection, focus and composition still belong to the widget.
pub(crate) fn render_controlled(ui: &mut Ui<'_>, props: &Value, cx: &MountCx, value: &mut String) {
    render_value(ui, props, cx, false, value);
}

fn render_value(ui: &mut Ui<'_>, props: &Value, cx: &MountCx, textarea: bool, value: &mut String) {
    let size = props
        .get("size")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let disabled = props
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let read_only = props
        .get("readOnly")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_password = props.get("type").and_then(Value::as_str) == Some("password");
    let placeholder = props
        .get("placeholder")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let max_length = props
        .get("maxLength")
        .and_then(Value::as_u64)
        .map(|v| v as usize);

    let t = cx.tokens;
    let mut spec = size_spec(size);
    if textarea {
        spec.h = textarea_height(props);
    }

    // `Ui::with_theme`, not `set_theme`: the latter routes through
    // `Context::resolve_theme`, whose animated theme fade leaves
    // `ctx.theme` blended toward the app theme — the widget then paints
    // `theme.surface` (and every other scoped color) wrong on every
    // frame. `with_theme` swaps `ctx.theme` directly for the mount only
    // (vendor/cpui PATCH.md, first addition).
    ui.with_theme(scoped_theme(ui, &t, spec), |ui| {
        let el = ui.text_input(value).placeholder(placeholder.as_str());
        let el = el
            .when(disabled, |el| el.disabled(true))
            .when(read_only, |el| el.read_only())
            .when(is_password, |el| el.password())
            .when_some(max_length, |el, n| el.max_length(n));
        // Web leg: `aria-label` wins; `<input>` names fall back to
        // `placeholder` (empty `textContent`), `<textarea>` names fall
        // back to its `textContent` — the value, or `placeholder` when
        // empty.
        let fallback = if textarea {
            let v = props.get("value").and_then(Value::as_str).unwrap_or("");
            if v.is_empty() {
                placeholder.as_str()
            } else {
                v
            }
        } else {
            placeholder.as_str()
        };
        let acc_name = props
            .get("ariaLabel")
            .or_else(|| props.get("aria-label"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback);
        let el = if acc_name.is_empty() {
            el
        } else {
            el.aria_label(acc_name)
        };
        // Element mounts (and `Widget::show` reads the scoped theme)
        // on drop.
        drop(el);
    });
}

/// Shared control surface with an explicit AccessKit role — used by
/// `AutocompleteInput`, whose Web leg renders a combobox-role input
/// the `ui.text_input` widget cannot express. Static surrogate only:
/// no editing state (recorded diff, issue #952 scope is `ui.input`).
pub fn render_as(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
    role: Role,
    dismiss: bool,
) {
    let size = props
        .get("size")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let mono = props
        .get("font")
        .and_then(Value::as_str)
        .unwrap_or("default")
        == "mono";
    let disabled = props
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let value = props.get("value").and_then(Value::as_str).unwrap_or("");
    let placeholder = props
        .get("placeholder")
        .and_then(Value::as_str)
        .unwrap_or("");

    let t = &cx.tokens;
    let spec = size_spec(size);
    let shown = if value.is_empty() { placeholder } else { value };
    let shown_color = if value.is_empty() {
        placeholder_color(t)
    } else {
        t.foreground
    };
    // Web leg: `aria-label` wins over placeholder; values are not part
    // of the input's accessible name.
    let acc_name = props
        .get("ariaLabel")
        .or_else(|| props.get("aria-label"))
        .and_then(Value::as_str)
        .unwrap_or(placeholder);

    // The web control is `w-full`: in a column it fills the container
    // width; in a row each item shares space equally (flex-grow).
    ui.stack().w_fill().disabled(disabled).children(|ui| {
        let mut row = ui
            .row()
            .w_fill()
            .h(spec.h)
            .px(spec.px)
            .rounded(spec.radius)
            .border(1.0, t.input)
            .bg(t.background)
            .items_center();
        if disabled {
            row = row.opacity(0.64);
        }
        row.children(|ui| {
            if !shown.is_empty() {
                let mut text = ui.text(shown.to_string()).text_size(spec.font);
                text = text.text_color(shown_color);
                if mono {
                    text = text.mono();
                }
                drop(text);
            }
        });
        // Semantic surface: full-size canvas on top.
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(role)
            .aria_label(acc_name.to_string())
            .paint(|_| {});
        if dismiss {
            ui.canvas(1.0, 1.0)
                .aria_role(Role::Button)
                .aria_label("Dismiss".to_string())
                .paint(|_| {});
        }
        if !disabled {
            ui.set_cursor(CursorIcon::Text);
        }
    });
}
