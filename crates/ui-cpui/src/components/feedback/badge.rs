//! CPUI ports of `src/components/ui/feedback/badge.tsx` and
//! `src/components/ui/feedback/status-badge.tsx` (issue #935).
//!
//! Spec source: `badgeVariants` cva — `relative inline-flex shrink-0
//! items-center justify-center gap-1 whitespace-nowrap rounded-sm
//! border border-transparent font-medium`, 1px border always present
//! (transparent except `outline`). Heights/fonts are the `sm:` (≥640px)
//! values since story viewports are 1440px:
//!
//! - `control`: h-6/min-w-6, px 7 (`spacing(2)-1px`), text-xs, radius 8
//! - `default`: h-4.5/min-w-4.5 (18px), px 3, text-xs, radius-sm 4
//! - `lg`: h-5.5/min-w-5.5 (22px), px 5, text-sm, radius-sm 4
//! - `sm`: h-4/min-w-4 (16px), px 3, text-[.625rem] (10px), radius 4
//!
//! Variant fills: `default` primary, `secondary` secondary,
//! `destructive` destructive + white fg, `outline` bordered
//! background, `error|info|success|warning` tinted bg (8% light /
//! 16% dark) with `-foreground` text. `label` references `--label`,
//! which does not exist in `src/index.css` — its color-mix resolves
//! invalid on the Web leg too; the port falls back to plain
//! foreground and the diff is ledgered.
//!
//! `StatusBadge` maps `status` → Badge variant (`ok→success`,
//! `info→info`, `warning→warning`, `error→error`, `neutral→outline`).
//!
//! Badge is a non-semantic `<span>` on the Web leg — no role overlay;
//! the styled row carries the look, `ui.text`/children carry the
//! content.

use cpui::{Color, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::{Tokens, RADIUS};

/// `border-transparent` — a real 1px border that paints nothing.
const TRANSPARENT: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

#[derive(Clone, Copy)]
struct BadgeLook {
    bg: Option<Color>,
    border: Color,
    fg: Color,
}

#[derive(Clone, Copy)]
struct SizeSpec {
    h: f32,
    min_w: f32,
    px: f32,
    font: f32,
    radius: f32,
}

fn size_spec(size: &str) -> SizeSpec {
    match size {
        "control" => SizeSpec {
            h: 24.0,
            min_w: 24.0,
            px: 7.0,
            font: 12.0,
            radius: RADIUS,
        },
        "lg" => SizeSpec {
            h: 22.0,
            min_w: 22.0,
            px: 5.0,
            font: 14.0,
            radius: 4.0,
        },
        "sm" => SizeSpec {
            h: 16.0,
            min_w: 16.0,
            px: 3.0,
            font: 10.0,
            radius: 4.0,
        },
        // "default" and unmapped sizes.
        _ => SizeSpec {
            h: 18.0,
            min_w: 18.0,
            px: 3.0,
            font: 12.0,
            radius: 4.0,
        },
    }
}

fn variant_look(variant: &str, t: &Tokens, dark: bool) -> BadgeLook {
    let tint = |c: Color| c.alpha(if dark { 0.16 } else { 0.08 });
    match variant {
        "destructive" => BadgeLook {
            bg: Some(t.destructive),
            border: t.destructive,
            fg: Color::hex(0xffffff),
        },
        "error" => BadgeLook {
            bg: Some(tint(t.destructive)),
            border: TRANSPARENT,
            fg: t.destructive_foreground,
        },
        "info" => BadgeLook {
            bg: Some(tint(t.info)),
            border: TRANSPARENT,
            fg: t.info_foreground,
        },
        "outline" => BadgeLook {
            bg: if dark {
                Some(t.input.alpha(0.32))
            } else {
                Some(t.background)
            },
            border: t.input,
            fg: t.foreground,
        },
        "secondary" => BadgeLook {
            bg: Some(t.secondary),
            border: TRANSPARENT,
            fg: t.secondary_foreground,
        },
        "success" => BadgeLook {
            bg: Some(tint(t.success)),
            border: TRANSPARENT,
            fg: t.success_foreground,
        },
        "warning" => BadgeLook {
            bg: Some(tint(t.warning)),
            border: TRANSPARENT,
            fg: t.warning_foreground,
        },
        // "label" references --label, which is undefined in
        // index.css — the Web color-mix is invalid and the badge
        // renders unstyled. Mirror that: no fill, foreground text.
        "label" => BadgeLook {
            bg: None,
            border: TRANSPARENT,
            fg: t.foreground,
        },
        // "default" and unmapped variants.
        _ => BadgeLook {
            bg: Some(t.primary),
            border: t.primary,
            fg: t.primary_foreground,
        },
    }
}

fn status_variant(status: &str) -> &'static str {
    match status {
        "ok" => "success",
        "info" => "info",
        "warning" => "warning",
        "error" => "error",
        _ => "outline",
    }
}

fn render_badge(ui: &mut Ui<'_>, variant: &str, size: &str, children: &[Node], cx: &mut MountCx) {
    let look = variant_look(variant, &cx.tokens, cx.dark);
    let spec = size_spec(size);
    let all_text = children.iter().all(|c| matches!(c, Node::Text { .. }));

    let mut row = ui
        .row()
        .h(spec.h)
        .min_w(spec.min_w)
        .px(spec.px)
        .gap(4.0)
        .rounded(spec.radius)
        .border(1.0, look.border)
        .items_center()
        .justify_center()
        .text_size(spec.font)
        .text_color(look.fg);
    if let Some(bg) = look.bg {
        row = row.bg(bg);
    }
    row.children(|ui| {
        if all_text {
            let label: String = children.iter().map(Node::text_content).collect();
            let mut t = ui.text(label).font_medium();
            if size == "sm" {
                // `leading-none`: the line box is 1em.
                t = t.line_height(spec.font);
            }
            drop(t);
        } else {
            for child in children {
                render_node(ui, child, cx, false);
            }
        }
    });
}

pub fn render(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let variant = props
        .get("variant")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let size = props
        .get("size")
        .and_then(Value::as_str)
        .unwrap_or("default");
    render_badge(ui, variant, size, children, cx);
}

pub fn render_status(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let status = props
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("neutral");
    let size = props
        .get("size")
        .and_then(Value::as_str)
        .unwrap_or("default");
    render_badge(ui, status_variant(status), size, children, cx);
}
