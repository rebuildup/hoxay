//! CPUI port of `src/components/ui/feedback/empty.tsx` (issue #935).
//!
//! Spec source: `Empty` = centered column `min-h-* gap-* p-*`
//! (compact `min-h-64 gap-4 p-6 md:p-10`, default `gap-6 p-6 md:p-12`,
//! hero `gap-6 p-6 md:p-12` + `text-3xl` title at sm); `EmptyHeader`
//! = `max-w-sm` centered column; `EmptyMedia` icon variant = 36px
//! bordered `bg-card` tile — the two rotated backplates need a
//! transform CPUI lacks, so only the front tile renders (recorded
//! diff); `EmptyTitle` = `font-semibold text-xl` (compact
//! `text-[1.0625rem] leading-6`, hero `text-3xl`); `EmptyDescription`
//! = `text-sm text-muted-foreground` (compact `text-[0.8125rem]
//! leading-[1.125rem]`) with `mt-1` after the title; `EmptyContent` =
//! `max-w-sm gap-4` column. No ARIA roles. Title/description metrics
//! come from `MountCx.empty_size` — the static mount's stand-in for
//! the parent's size prop (React has no context here either; the web
//! component reads it via descendant selectors).

use cpui::Ui;
use serde_json::Value;

use super::overlay::prop_str;
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

/// (min_h, gap, padding) — md: padding applies (≥768px viewport).
fn size_metrics(size: &str) -> (f32, f32, f32) {
    match size {
        "compact" => (256.0, 16.0, 40.0),
        "hero" => (0.0, 24.0, 48.0),
        _ => (0.0, 24.0, 48.0),
    }
}

/// (font_size, line_height) for `EmptyTitle`.
fn title_metrics(size: &str) -> (f32, f32) {
    match size {
        "compact" => (17.0, 24.0),
        "hero" => (30.0, 36.0),
        _ => (20.0, 28.0),
    }
}

/// (font_size, line_height) for `EmptyDescription`.
fn desc_metrics(size: &str) -> (f32, f32) {
    if size == "compact" {
        (13.0, 18.0)
    } else {
        (14.0, 20.0)
    }
}

/// `Empty` — centered empty-state container.
pub fn render_empty(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let size = prop_str(props, "size").unwrap_or("default").to_string();
    let (mut min_h, gap, pad) = size_metrics(&size);
    // `className="min-h-0"` overrides the size rung's min-height — the
    // WorkspaceCanvas session states pack at content height.
    if props
        .get("className")
        .and_then(Value::as_str)
        .is_some_and(|c| c.split_whitespace().any(|t| t == "min-h-0"))
    {
        min_h = 0.0;
    }
    let prev = cx.empty_size.replace(size);
    let mut el = ui
        .column()
        .w_fill()
        .items_center()
        .justify_center()
        .gap(gap)
        .p(pad);
    if min_h > 0.0 {
        el = el.min_h(min_h);
    }
    el.children(|ui| {
        for child in children {
            render_node(ui, child, cx, false);
        }
    });
    cx.empty_size = prev;
}

/// `EmptyHeader` — `max-w-sm` centered column.
pub fn render_empty_header(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    ui.column()
        .max_w(384.0)
        .w_fill()
        .items_center()
        .children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
}

/// `EmptyMedia` — icon tile; `variant="icon"` adds the decorative
/// backplates (rotation approximated by offset tiles).
pub fn render_empty_media(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let icon = prop_str(props, "variant").unwrap_or("default") == "icon";
    // `mb-6` on the media wrapper — approximated by bottom padding on
    // the tile row (no margin API).
    ui.column().pb(24.0).items_center().children(|ui| {
        // The icon variant's two rotated backplates need a transform
        // CPUI lacks — recorded as an open diff; only the front tile
        // renders.
        let _ = icon;
        ui.row()
            .size(36.0, 36.0)
            .rounded(6.0)
            .border(1.0, t.border)
            .bg(t.card)
            .items_center()
            .justify_center()
            .children(|ui| {
                for child in children {
                    render_node(ui, child, cx, false);
                }
            });
    });
}

/// `EmptyTitle` — `font-semibold` heading text in its CSS line box.
pub fn render_empty_title(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label: String = children.iter().map(Node::text_content).collect();
    let size = cx
        .empty_size
        .clone()
        .unwrap_or_else(|| "default".to_string());
    let (font, line) = title_metrics(&size);
    ui.column()
        .w_fill()
        .min_h(line)
        .max_w(384.0)
        .items_center()
        .justify_center()
        .children(|ui| {
            drop(
                ui.text(label)
                    .text_size(font)
                    .line_height(line)
                    .font_semibold()
                    .text_color(cx.tokens.foreground)
                    .text_align(cpui::Align::Center)
                    .w_fill(),
            );
            for child in children {
                if !matches!(child, Node::Text { .. }) {
                    render_node(ui, child, cx, false);
                }
            }
        });
}

/// `EmptyDescription` — `text-muted-foreground` in its CSS line box,
/// `mt-1` (4px) after the title.
pub fn render_empty_description(
    ui: &mut Ui<'_>,
    _props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let label: String = children.iter().map(Node::text_content).collect();
    let size = cx
        .empty_size
        .clone()
        .unwrap_or_else(|| "default".to_string());
    let (font, line) = desc_metrics(&size);
    ui.column().pt(4.0).children(|ui| {
        ui.column()
            .w_fill()
            .min_h(line)
            .max_w(384.0)
            .items_center()
            .justify_center()
            .children(|ui| {
                drop(
                    ui.text(label)
                        .text_size(font)
                        .line_height(line)
                        .text_color(cx.tokens.muted_foreground)
                        .text_align(cpui::Align::Center)
                        .w_fill(),
                );
                for child in children {
                    if !matches!(child, Node::Text { .. }) {
                        render_node(ui, child, cx, false);
                    }
                }
            });
    });
}

/// `EmptyContent` — `max-w-sm gap-4` action column.
pub fn render_empty_content(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    ui.column()
        .w_fill()
        .max_w(384.0)
        .items_center()
        .gap(16.0)
        .children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
}

/// Passthrough for `EmptyTitle`/`EmptyDescription`/`EmptyContent`
/// when they appear without dedicated styling needs.
pub fn render_passthrough(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    for child in children {
        render_node(ui, child, cx, false);
    }
}
