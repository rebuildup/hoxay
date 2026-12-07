//! CPUI port of `src/components/ui/part03/select.tsx` (issue #931).
//!
//! Spec source: `SelectTrigger` = `flex items-center justify-between
//! gap-1.5 rounded-md border border-input bg-background px-2 py-1
//! text-2xs`, trailing `ChevronDown` `size-3.5` muted;
//! `SelectContent` = `min-w-32 rounded-md border bg-popover p-1
//! shadow-md`; `SelectItem` = `flex items-center gap-1.5 rounded-sm
//! px-2 py-1.5 text-sm` + `Check` indicator when selected.
//! Open state, positioning and item activation are recorded diffs;
//! `selected` maps to the manifest `selected` prop.

use cpui::accesskit::Role;
use cpui::{IconName, Place, Rect, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

pub use super::dialog::render_passthrough;
use super::overlay::{hidden, label_of, prop_bool, surface, surface_fit};

/// `Select` root — Base UI renders a visually-hidden form input.
/// Inside a dialog popup the Web node is `position:absolute` against
/// the `relative` popup → popup content origin; the popup emits it as
/// a stack child (`popup_hidden_count`, same as `switch.rs`).
/// Elsewhere it parks at the window origin like the Web `sr-only`
/// fallback.
pub fn render_root(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    if cx.in_dialog_popup {
        cx.popup_hidden_count += 1;
    } else {
        ui.overlay(Place::Exact(0.0, 0.0))
            .children(|ui| hidden(ui, Role::TextInput, ""));
    }
    for child in children {
        render_node(ui, child, cx, false);
    }
}

/// Tailwind width utilities on `SelectTrigger` (`w-44`, `w-40`,
/// `min-w-40 flex-1`) — story surfaces size triggers explicitly; the
/// base trigger is auto-width like the Web `inline-flex`.
/// Returns `(fixed_px, fill, min_w_px)`.
fn trigger_sizing(props: &Value) -> (Option<f32>, bool, Option<f32>) {
    let class = props
        .get("className")
        .or_else(|| props.get("class_name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let mut min_w = None;
    let mut w = None;
    let mut fill = false;
    for tok in class.split_whitespace() {
        if tok == "flex-1" {
            fill = true;
        } else if let Some(rest) = tok.strip_prefix("min-w-") {
            if let Ok(n) = rest.parse::<f32>() {
                min_w = Some(n * 4.0);
            }
        } else if let Some(rest) = tok.strip_prefix("w-") {
            if let Ok(n) = rest.parse::<f32>() {
                w = Some(n * 4.0);
            }
        }
    }
    (w, fill, min_w)
}

/// `SelectTrigger` — bordered row with value text + chevron glyph;
/// `role="combobox"` labelled by the value text (auto width like the
/// Web `inline-flex` trigger).
pub fn render_trigger(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let disabled = prop_bool(props, "disabled");
    // Web leg: `aria-label`/`ariaLabel` wins the accessible name over
    // the value text (same precedence as `ui.input`/`ui.button`).
    let label = props
        .get("ariaLabel")
        .or_else(|| props.get("aria-label"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| label_of(children));

    // `className="w-32"`-style fixed widths arrive as a `width` prop
    // (manifest props carry no class parsing); `className` itself is
    // also honored for `w-*`/`min-w-*`/`flex-1` utilities.
    let (cw, cfill, cmin_w) = trigger_sizing(props);
    let width = props
        .get("width")
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .or(cw);
    let min_w = cmin_w;

    // `fill` mirrors `className="w-full"` triggers — the stack must
    // stretch or the inner `w_fill` row collapses to content width.
    // Otherwise the trigger shrink-wraps like the Web `inline-flex`
    // button even inside stretch-aligned columns (`surface_fit`).
    let fill = prop_bool(props, "fill") || cfill;
    surface_fit(ui, Role::ComboBox, &label, fill, false, |ui| {
        let mut row = ui
            .row()
            .min_h(24.0)
            .px(8.0)
            .py(4.0)
            .gap(6.0)
            .rounded(6.0)
            .border(1.0, t.input)
            .bg(t.background)
            .items_center()
            .justify_between();
        if let Some(w) = width {
            row = row.w(w);
        }
        if let Some(mw) = min_w {
            row = row.min_w(mw);
        }
        // `className="w-full"` triggers (mutation-form selects) fill
        // their grid cell — manifest props carry `fill: true`.
        if fill {
            row = row.w_fill();
        }
        if disabled {
            row = row.opacity(0.5);
        }
        row.children(|ui| {
            ui.row().gap(6.0).items_center().children(|ui| {
                for child in children {
                    if !matches!(child, Node::Text { .. }) {
                        render_node(ui, child, cx, false);
                    }
                }
            });
            chevron_down(ui, cx);
        });
    });
}

fn chevron_down(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(14.0, 14.0).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(
            IconName::ChevronDown,
            Rect::new(1.0, 1.0, 12.0, 12.0),
            color,
        );
    });
}

/// `SelectValue` — truncating value text. The trigger's `text-2xs`
/// class inherits here: 11px glyphs in a 16px line box.
pub fn render_value(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    for child in children {
        match child {
            Node::Text { text } => {
                ui.column()
                    .min_h(super::overlay::type_line_height(11.0))
                    .justify_center()
                    .children(|ui| {
                        drop(
                            ui.text(text.clone())
                                .text_size(11.0)
                                .text_color(cx.tokens.foreground)
                                .truncate(),
                        );
                    });
            }
            _ => render_node(ui, child, cx, false),
        }
    }
}

/// `SelectContent` — `role="listbox"` popup; the unanchored Web
/// fallback parks the positioner at (5,15) for this story layout.
pub fn render_content(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let list_label = label_of(children);
    ui.overlay(Place::At(5.0, 15.0)).children(|ui| {
        surface(ui, Role::ListBox, &list_label, false, false, |ui| {
            ui.column()
                .min_w(128.0)
                .rounded(6.0)
                .border(1.0, t.border)
                .bg(t.popover)
                .children(|ui| {
                    ui.column().p(4.0).w_fill().children(|ui| {
                        for child in children {
                            render_node(ui, child, cx, false);
                        }
                    });
                });
        });
    });
}

/// `SelectItem` — `role="option"` row + `Check` indicator when
/// `selected`.
pub fn render_item(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let _t = cx.tokens;
    let selected = prop_bool(props, "selected");
    let disabled = prop_bool(props, "disabled");
    let label = label_of(children);

    surface(ui, Role::ListBoxOption, &label, true, false, |ui| {
        let mut row = ui
            .row()
            .w_fill()
            .px(8.0)
            .py(6.0)
            .gap(6.0)
            .rounded(4.0)
            // Web item text is `text-sm` (14px) — bare children must
            // not inherit the 16px root line box.
            .text_size(14.0)
            .items_center();
        if disabled {
            row = row.opacity(0.64);
        }
        row.children(|ui| {
            if selected {
                check_icon(ui, cx);
            }
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

fn check_icon(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(14.0, 14.0).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(IconName::Check, Rect::new(1.0, 1.0, 12.0, 12.0), color);
    });
}
