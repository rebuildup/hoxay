//! CPUI port of `src/components/ui/actions/toggle.tsx` + `toggle-group.tsx`
//! (issue #935).
//!
//! Spec source: `toggleVariants` cva — variants
//! `default/pill/ghost/outline/segmented` × sizes
//! `compact/default/lg/segmented/sm/xs`; `data-pressed` fills
//! `bg-input/64` (default), `bg-accent` (ghost), `bg-background`
//! (segmented) and `text-accent-foreground`/`text-foreground`.
//! `sm:` breakpoint metrics apply at the 1440px viewport. `ToggleGroup`
//! supplies variant/size context — approximated by a `MountCx` slot
//! since the static mount has no React context. `role="button"`.

use cpui::accesskit::Role;
use cpui::Ui;
use serde_json::Value;

use super::overlay::{label_of, prop_bool, prop_str, surface};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

/// Variant/size resolution: explicit prop wins, then `ToggleGroup`
/// context (React context stand-in via `MountCx.toggle_group`), then
/// the cva defaults.
fn resolve(props: &Value, cx: &MountCx) -> (String, String) {
    let group = cx.toggle_group.clone();
    let variant = prop_str(props, "variant")
        .map(str::to_string)
        .or_else(|| group.as_ref().map(|g| g.0.clone()))
        .unwrap_or_else(|| "default".to_string());
    let size = prop_str(props, "size")
        .map(str::to_string)
        .or_else(|| group.as_ref().map(|g| g.1.clone()))
        .unwrap_or_else(|| "default".to_string());
    (variant, size)
}

/// Resolved (h, min_w, px, font, rounded) at sm: metrics.
fn size_metrics(size: &str) -> (f32, f32, f32, f32, f32) {
    match size {
        // `text-xs` on compact/segmented loses the cascade to the base
        // `sm:text-sm` at the 1440px story viewport — Web renders 14px.
        "compact" => (28.0, 28.0, 3.0, 14.0, 6.0),
        "lg" => (36.0, 36.0, 9.0, 14.0, 8.0),
        "segmented" => (24.0, 0.0, 10.0, 14.0, 6.0),
        "sm" => (28.0, 28.0, 5.0, 14.0, 8.0),
        "xs" => (24.0, 24.0, 3.0, 14.0, 6.0),
        _ => (32.0, 32.0, 7.0, 14.0, 8.0),
    }
}

fn paint(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    variant: &str,
    size: &str,
    pressed: bool,
    label: &str,
    children: &[Node],
) {
    let t = cx.tokens;
    let (h, min_w, px, font, rounded) = size_metrics(size);
    let mut el = ui
        .row()
        .h(h)
        .items_center()
        .justify_center()
        .gap(8.0)
        .px(px)
        .rounded(rounded);
    if min_w > 0.0 {
        el = el.min_w(min_w);
    }
    match variant {
        "pill" => {
            el = el.rounded_full().px(12.0);
            el = if pressed {
                el.bg(t.input.alpha(0.64)).text_color(t.foreground)
            } else {
                el.text_color(t.muted_foreground)
            };
        }
        "ghost" => {
            el = if pressed { el.bg(t.accent) } else { el };
        }
        "outline" => {
            el = el.border(1.0, t.border).bg(t.background);
            if pressed {
                el = el.bg(t.input);
            }
        }
        "segmented" => {
            if pressed {
                el = el.bg(t.background).text_color(t.foreground);
            } else {
                el = el.text_color(t.muted_foreground);
            }
        }
        _ => {
            if pressed {
                el = el.bg(t.input.alpha(0.64));
            }
        }
    }
    el.children(|ui| {
        for child in children {
            match child {
                Node::Text { text } => {
                    drop(
                        ui.text(text.clone())
                            .text_size(font)
                            .text_color(t.foreground),
                    );
                }
                _ => render_node(ui, child, cx, false),
            }
        }
        if label.is_empty() {
            drop(ui.text(" ".to_string()).text_size(font));
        }
    });
}

/// `Toggle` — single pressed-state button.
pub fn render_toggle(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let (variant, size) = resolve(props, cx);
    let variant = variant.as_str();
    let size = size.as_str();
    let pressed = prop_bool(props, "pressed");
    let disabled = prop_bool(props, "disabled");
    let label = label_of(children);
    surface(ui, Role::Button, &label, false, false, |ui| {
        if disabled {
            // Disabled opacity applies to the whole control.
            ui.column().opacity(0.64).children(|ui| {
                paint(ui, cx, variant, size, pressed, &label, children);
            });
        } else {
            paint(ui, cx, variant, size, pressed, &label, children);
        }
    });
}

/// `ToggleGroup` — variant/size context + segmented container chrome.
pub fn render_toggle_group(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let variant = prop_str(props, "variant").unwrap_or("segmented");
    let orientation = prop_str(props, "orientation").unwrap_or("horizontal");
    let size = prop_str(props, "size")
        .map(str::to_string)
        .unwrap_or_else(|| {
            if variant == "segmented" {
                "segmented".to_string()
            } else {
                "default".to_string()
            }
        });
    let prev = cx.toggle_group.replace((variant.to_string(), size));
    // Base UI ToggleGroup renders `role="group"` labelled by the
    // concatenated item text — no aria-label on the Web side.
    let group_label = label_of(children);
    surface(ui, Role::Group, &group_label, false, false, |ui| {
        let mut el = if orientation == "vertical" {
            ui.column().gap(2.0)
        } else {
            ui.row().gap(2.0)
        };
        if variant == "segmented" {
            el = el.rounded(8.0).bg(t.input.alpha(0.4)).p(2.0);
        }
        el.children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
    cx.toggle_group = prev;
}

/// `ToggleGroupItem` — resolves variant/size from group context.
pub fn render_toggle_group_item(
    ui: &mut Ui<'_>,
    props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let mut merged = props.clone();
    if let Some((v, s)) = &cx.toggle_group {
        if let Some(o) = merged.as_object_mut() {
            o.entry("variant".to_string())
                .or_insert_with(|| Value::String(v.clone()));
            o.entry("size".to_string())
                .or_insert_with(|| Value::String(s.clone()));
        }
    }
    render_toggle(ui, &merged, children, cx);
}
