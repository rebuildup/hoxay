//! CPUI port of `src/components/ui/actions/button.tsx` `Button` (issue #913).
//!
//! Spec source: `buttonVariants` cva — base `relative inline-flex
//! items-center justify-center gap-2 whitespace-nowrap rounded-[8px]
//! border font-medium`, `--control-radius` 8px, `disabled:opacity-64`.
//! Heights are the `sm:` (≥640px) values since story viewports are
//! 1440px: xs=h-6/px-2/text-xs, sm=h-7/px-2.5, default=h-8/px-3,
//! lg=h-9/px-3.5, xl=h-10/px-4 (px minus the 1px optical correction
//! baked into the cva `calc(--spacing(n)-1px)`).
//!
//! Structure: a styled row (background/border/hover/active look) plus a
//! full-size canvas overlay carrying `Role::Button` + label so the
//! a11y tree matches the Web leg. The canvas is topmost and owns
//! pointer/keyboard activation; the row owns the visuals. Known diffs
//! vs Web are recorded in `docs/migration/cpui/components.md`.

use cpui::accesskit::Role;
use cpui::{CursorIcon, Key, Sizing, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::{Tokens, RADIUS};

#[derive(Clone, Copy)]
struct ButtonLook {
    bg: Option<cpui::Color>,
    border: Option<cpui::Color>,
    fg: cpui::Color,
    hover_bg: Option<cpui::Color>,
    active_bg: Option<cpui::Color>,
}

#[derive(Clone, Copy)]
struct SizeSpec {
    h: f32,
    /// Square width for `icon-*` sizes (`size-N`); `None` → `px` padding.
    w: Option<f32>,
    px: f32,
    font: f32,
    gap: f32,
}

fn size_spec(size: &str) -> SizeSpec {
    match size {
        // icon-micro → `size-5` = 20px square.
        "icon-micro" => SizeSpec {
            h: 20.0,
            w: Some(20.0),
            px: 0.0,
            font: 12.0,
            gap: 0.0,
        },
        // icon-tiny → `size-4` = 16px square.
        "icon-tiny" => SizeSpec {
            h: 16.0,
            w: Some(16.0),
            px: 0.0,
            font: 12.0,
            gap: 0.0,
        },
        // icon-sm → `size-8 sm:size-7` = 28px square at ≥sm.
        "icon-sm" => SizeSpec {
            h: 28.0,
            w: Some(28.0),
            px: 0.0,
            font: 14.0,
            gap: 0.0,
        },
        // icon-xs → `size-7 sm:size-6` = 24px square at ≥sm.
        "icon-xs" => SizeSpec {
            h: 24.0,
            w: Some(24.0),
            px: 0.0,
            font: 12.0,
            gap: 0.0,
        },
        "xs" => SizeSpec {
            h: 24.0,
            w: None,
            px: 7.0,
            font: 12.0,
            gap: 4.0,
        },
        "sm" => SizeSpec {
            h: 28.0,
            w: None,
            px: 9.0,
            font: 14.0,
            gap: 6.0,
        },
        "lg" => SizeSpec {
            h: 36.0,
            w: None,
            px: 13.0,
            font: 14.0,
            gap: 8.0,
        },
        "xl" => SizeSpec {
            h: 40.0,
            w: None,
            px: 15.0,
            font: 16.0,
            gap: 8.0,
        },
        // "default" and unmapped sizes (*-pill, multiline, micro,
        // compact) fall back to the default rung; diffs are ledgered.
        _ => SizeSpec {
            h: 32.0,
            w: None,
            px: 11.0,
            font: 14.0,
            gap: 8.0,
        },
    }
}

fn variant_look(variant: &str, t: &Tokens, dark: bool) -> ButtonLook {
    use cpui::Color;
    let transparent = None;
    // `buttonVariants` base carries `border` on EVERY variant —
    // `border-transparent` for secondary/ghost/link still occupies
    // 1px per side in the border-box, so the layout border is always
    // present even when nothing is painted.
    let clear = Some(Color::hex(0x000000).alpha(0.0));
    match variant {
        "secondary" => ButtonLook {
            bg: Some(t.secondary),
            border: clear,
            fg: t.secondary_foreground,
            hover_bg: Some(t.secondary.alpha(0.9)),
            active_bg: Some(t.secondary.alpha(0.8)),
        },
        "outline" => {
            // dark: bg-input/32, hover bg-input/64; light: bg-popover,
            // hover bg-accent/50 (buttonVariants outline classes).
            let (bg, hover) = if dark {
                (Some(t.input.alpha(0.32)), Some(t.input.alpha(0.64)))
            } else {
                (Some(t.popover), Some(t.accent.alpha(0.5)))
            };
            ButtonLook {
                bg,
                border: Some(t.input),
                fg: t.foreground,
                hover_bg: hover,
                active_bg: None,
            }
        }
        // ghost-muted / ghost-destructive share the ghost chrome
        // (transparent, accent hover); the muted fg and the hover
        // fg→foreground/destructive swap are approximated — recorded
        // pixel diff (issue #939).
        "ghost" | "ghost-muted" | "ghost-destructive" => ButtonLook {
            bg: transparent,
            border: clear,
            fg: if variant == "ghost" {
                t.foreground
            } else {
                t.muted_foreground
            },
            hover_bg: Some(t.accent),
            active_bg: Some(t.accent),
        },
        "destructive" => ButtonLook {
            bg: Some(t.destructive),
            border: Some(t.destructive),
            fg: Color::hex(0xffffff),
            hover_bg: Some(t.destructive.alpha(0.9)),
            active_bg: None,
        },
        "link" => ButtonLook {
            bg: transparent,
            border: clear,
            fg: t.primary,
            hover_bg: None,
            active_bg: None,
        },
        // "default" and unmapped variants.
        _ => ButtonLook {
            bg: Some(t.primary),
            border: Some(t.primary),
            fg: t.primary_foreground,
            hover_bg: Some(t.primary.alpha(0.9)),
            active_bg: None,
        },
    }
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
    let disabled = props
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let label: String = children.iter().map(Node::text_content).collect();
    // ARIA naming: `aria-label`/`ariaLabel` wins over content-derived
    // text (the Web Button spreads props onto the element).
    let a11y_label = props
        .get("aria-label")
        .or_else(|| props.get("ariaLabel"))
        .and_then(Value::as_str)
        .unwrap_or(&label)
        .to_string();
    let look = variant_look(variant, &cx.tokens, cx.dark);
    let spec = size_spec(size);

    ui.stack().disabled(disabled).children(|ui| {
        let mut row = ui
            .row()
            .h(spec.h)
            .px(spec.px)
            .gap(spec.gap)
            // Bare text/icon children inherit the rung's font size;
            // the all-text branch overrides per element anyway.
            .text_size(spec.font)
            .rounded(RADIUS)
            .items_center()
            .justify_center();
        if let Some(w) = spec.w {
            row = row.w(w);
        }
        if let Some(bg) = look.bg {
            row = row.bg(bg);
        }
        if let Some(border) = look.border {
            row = row.border(1.0, border);
        }
        row = row.hover(move |s| match look.hover_bg {
            Some(c) => s.bg(c),
            None => s,
        });
        row = row.active(move |s| match look.active_bg {
            Some(c) => s.bg(c),
            None => s,
        });
        if disabled {
            row = row.opacity(0.64);
        }
        // `buttonVariants` `[&_svg]:-mx-0.5` — descendant icons lose
        // 2px of layout margin on each side (cpui has no negative
        // margins; icon painters read `MountCx::in_button_icon`).
        let prev_in_button_icon = cx.in_button_icon;
        cx.in_button_icon = true;
        let (_, response) = row.children_with_response(|ui| {
            if children.iter().all(|c| matches!(c, Node::Text { .. })) {
                ui.text(label.clone())
                    .text_size(spec.font)
                    .text_color(look.fg)
                    .font_medium();
            } else {
                for child in children {
                    match child {
                        // `font-medium` is on the button element, so
                        // mixed icon+label content keeps it too.
                        Node::Text { text } => {
                            drop(
                                ui.text(text.clone())
                                    .text_size(spec.font)
                                    .text_color(look.fg)
                                    .font_medium(),
                            );
                        }
                        _ => render_node(ui, child, cx, false),
                    }
                }
            }
        });
        cx.in_button_icon = prev_in_button_icon;
        if !disabled && response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }

        // Semantic + interaction surface: full-size canvas on top.
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .rounded(RADIUS)
            .aria_role(Role::Button)
            .aria_label(a11y_label.clone())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        let activated = !disabled
            && (canvas.clicked()
                || ui.key_pressed_on(&canvas, Key::Space)
                || ui.key_pressed_on(&canvas, Key::Enter));
        if activated {
            // `eventId` lets product hosts correlate a click to a
            // specific row without changing the accessible name —
            // `click:{label}:{eventId}` (issue #1006 surface actions).
            match props.get("eventId").and_then(Value::as_str) {
                Some(id) if !id.is_empty() => {
                    cx.events.push(format!("click:{a11y_label}:{id}"));
                }
                _ => cx.events.push(format!("click:{a11y_label}")),
            }
        }
    });
}
