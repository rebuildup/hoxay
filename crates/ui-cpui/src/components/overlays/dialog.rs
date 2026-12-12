//! CPUI port of `src/components/ui/overlays/dialog.tsx` + `dialog-styles.ts`
//! (issue #931).
//!
//! Spec source: `DIALOG_POPUP_CLASS` = `dialog-glass rounded-2xl
//! border`, `max-w-lg` (512px) centered in the viewport;
//! `DialogBackdrop` = `dialog-backdrop` (`background` 60%/64% +
//! `blur(4px)`). `DialogHeader` `flex-col gap-2 p-6`; `DialogFooter`
//! `border-t bg-muted/72 py-4` + `sm:flex-row justify-end gap-2 px-6`
//! (1440px story viewport → row); `DialogTitle`
//! `font-semibold text-xl leading-snug`; `DialogDescription`
//! `text-muted-foreground text-sm`; `DialogPanel` `p-6 space-y-4`.
//!
//! CPUI 0.1.2 has no absolute/fixed positioning or backdrop blur, so
//! the popup renders as a stack overlay inside the story canvas
//! (edge-to-edge of the padded mount, not the raw viewport) and the
//! glass utilities approximate to alpha-composited `--background`
//! (blur/saturation have no cpui equivalent) — the residual blur diff
//! is recorded as an open diff in `docs/migration/cpui/components.md`.
//! Focus trap, escape/scroll-lock and dismiss-on-close are interactive
//! behavior not wired in the static mount.

use cpui::accesskit::Role;
use cpui::{IconName, Place, Rect, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

use super::button;
use super::overlay::{child_text, label_of, prop_str, surface};

/// `Dialog` / `DialogPortal` / `DialogViewport` / `DialogTrigger` /
/// `DialogClose` are context/behavior wrappers on the Web leg; the
/// static mount renders their children. Backdrop + viewport + popup
/// composition lives inside `DialogPopup`, mirroring the Web
/// component which portals all three itself.
pub fn render_passthrough(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    for child in children {
        render_node(ui, child, cx, false);
    }
}

/// Recursively flag `DialogPanel`/`DialogHeader`/bare-`DialogFooter`
/// descendants for the `:has()` padding approximations.
fn scan_dialog_parts(nodes: &[Node], cx: &mut MountCx) {
    for node in nodes {
        match node {
            Node::Component {
                component,
                props,
                children,
            } => {
                if component.ends_with("DialogPanel") {
                    cx.dialog_has_panel = true;
                } else if component.ends_with("DialogHeader") {
                    cx.dialog_has_header = true;
                } else if component.ends_with("DialogFooter")
                    && props
                        .as_ref()
                        .and_then(|p| p.get("variant"))
                        .and_then(Value::as_str)
                        == Some("bare")
                {
                    cx.dialog_footer_bare = true;
                }
                scan_dialog_parts(children, cx);
            }
            Node::Layout { children, .. } => scan_dialog_parts(children, cx),
            Node::Text { .. } => {}
        }
    }
}

/// `DialogPopup` — backdrop + centered `max-w-lg` glass panel with
/// children and the ghost-icon close button (`end-2 top-2`, X glyph).
pub fn render_popup(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let close = props
        .get("showCloseButton")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let _ = prop_str(props, "variant"); // "media" variant is a recorded diff
    // `className` max-w-* overrides the default `max-w-lg` (512px);
    // Tailwind spacing scale: md 448 / lg 512 / xl 576 / 2xl 672 /
    // 3xl 768 / 4xl 896 / 5xl 1024.
    let width = prop_str(props, "className")
        .and_then(|c| {
            c.split_whitespace().find_map(|tok| {
                tok.strip_prefix("max-w-").and_then(|k| match k {
                    "md" => Some(448.0),
                    "lg" => Some(512.0),
                    "xl" => Some(576.0),
                    "2xl" => Some(672.0),
                    "3xl" => Some(768.0),
                    "4xl" => Some(896.0),
                    "5xl" => Some(1024.0),
                    _ => None,
                })
            })
        })
        .unwrap_or(512.0);
    let dialog_label = child_text(children, &["DialogTitle", "SheetTitle", "PopoverTitle"])
        .unwrap_or_else(|| label_of(children));

    // Web `in-[popup:has(...)]` rules: header bottom padding shrinks
    // when a panel sibling exists; panel top/bottom padding shrinks
    // when header/footer siblings exist. Scan the popup's subtree once
    // per pass and restore on exit (dialogs do not nest here).
    let (old_panel, old_header, old_bare, old_popup, old_hidden) = (
        cx.dialog_has_panel,
        cx.dialog_has_header,
        cx.dialog_footer_bare,
        cx.in_dialog_popup,
        cx.popup_hidden_count,
    );
    scan_dialog_parts(children, cx);
    cx.in_dialog_popup = true;
    cx.popup_hidden_count = 0;

    // `fixed inset-0` equivalent: a Fill overlay covers the window
    // (the Web portal escapes the padded story root the same way).
    ui.overlay(Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            // `dialog-backdrop`: background at 60% (dark 64%), blur diff.
            let alpha = if cx.dark { 0.64 } else { 0.60 };
            ui.column().w_fill().h_fill().bg(t.background.alpha(alpha));
            // Viewport: `grid-rows-[1fr_auto_1fr] justify-items-center
            // p-4` → the popup row is vertically centered.
            ui.column()
                .w_fill()
                .h_fill()
                .items_center()
                .justify_center()
                .p(16.0)
                .children(|ui| {
                    surface(ui, Role::Dialog, &dialog_label, false, false, |ui| {
                        ui.column()
                            .w(width)
                            .max_w(width)
                            .rounded(16.0)
                            .border(1.0, t.border)
                            // `dialog-glass`: `color-mix(--background
                            // 80%, transparent)` over the dimmed backdrop
                            // (backdrop-filter blur has no cpui
                            // equivalent; the alpha composite is the
                            // dominant term — opaque `--popover` reads
                            // ~#111 where Web composites to ~black).
                            .bg(t.background.alpha(0.8))
                            // `dialog-glass` box-shadow: light
                            // `0 24px 64px -24px black/65%`, dark
                            // `0 24px 72px -20px black/90%` (the dark
                            // inset top highlight has no cpui equivalent).
                            .shadow_spread(
                                if cx.dark { 72.0 } else { 64.0 },
                                24.0,
                                if cx.dark { -20.0 } else { -24.0 },
                                cpui::Color::hex(0x000000).alpha(if cx.dark { 0.9 } else { 0.65 }),
                            )
                            .children(|ui| {
                                ui.stack().w_fill().children(|ui| {
                                    ui.column().w_fill().children(|ui| {
                                        for child in children {
                                            render_node(ui, child, cx, false);
                                        }
                                    });
                                    // Hidden form controls inside the popup
                                    // anchor at its content origin on the Web
                                    // (`position:absolute` vs `relative`
                                    // popup); a 1x1 stack child lands there
                                    // without affecting layout.
                                    for _ in 0..cx.popup_hidden_count {
                                        ui.canvas(1.0, 1.0)
                                            .aria_role(Role::TextInput)
                                            .aria_label("")
                                            .paint(|_| {});
                                    }
                                    if close {
                                        // `absolute end-2 top-2` approximated by
                                        // a top row overlay (no absolute layout).
                                        ui.row().w_fill().justify_end().children(|ui| {
                                            ui.column().pr(8.0).pt(8.0).children(|ui| {
                                                close_glyph(ui, cx);
                                            });
                                        });
                                    }
                                });
                            });
                    });
                });
        });
    });
    cx.dialog_has_panel = old_panel;
    cx.dialog_has_header = old_header;
    cx.dialog_footer_bare = old_bare;
    cx.in_dialog_popup = old_popup;
    cx.popup_hidden_count = old_hidden;
}

/// Ghost icon close button: 32px hit area with the `Close` icon glyph
/// at `muted-foreground` (ghost hover is a recorded interaction diff).
fn close_glyph(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(32.0, 32.0)
        .rounded(6.0)
        .aria_role(Role::Button)
        .aria_label("Close".to_string())
        .paint(move |p| {
            if suppressed {
                return;
            }
            p.icon(IconName::Close, Rect::new(8.0, 8.0, 24.0, 24.0), color);
        });
}

/// `DialogHeader` — `flex-col gap-2 p-6`.
pub fn render_header(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    // `p-6` + `:has(dialog-panel)` → `pb-3`.
    let pb = if cx.dialog_has_panel { 12.0 } else { 24.0 };
    ui.column()
        .w_fill()
        .gap(8.0)
        .pt(24.0)
        .pr(24.0)
        .pb(pb)
        .pl(24.0)
        .children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
}

/// `DialogFooter` — `border-t bg-muted/72 py-4 px-6` + row
/// `justify-end gap-2` at ≥sm (story viewport is 1440px).
pub fn render_footer(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let bare = prop_str(props, "variant") == Some("bare");
    let t = cx.tokens;
    ui.column().w_fill().children(|ui| {
        if !bare {
            ui.column().w_fill().h(1.0).bg(t.border);
        }
        let row = ui.row().w_fill().px(24.0).py(16.0).justify_end().gap(8.0);
        let row = if bare {
            row
        } else {
            row.bg(t.muted.alpha(0.72))
        };
        row.children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `DialogTitle` — `font-semibold text-xl leading-snug` (20px/600).
pub fn render_title(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    let color = cx.tokens.foreground;
    surface(ui, Role::Heading, &label, true, false, |ui| {
        ui.column().w_fill().children(|ui| {
            drop(
                ui.text(label.clone())
                    .text_size(20.0)
                    .line_height(27.5)
                    .font_semibold()
                    .text_color(color),
            );
            for child in children {
                if !matches!(child, Node::Text { .. }) {
                    render_node(ui, child, cx, false);
                }
            }
        });
    });
}

/// `DialogDescription` — `text-muted-foreground text-sm`.
pub fn render_description(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    let color = cx.tokens.muted_foreground;
    ui.column().w_fill().children(|ui| {
        super::overlay::text(ui, &label, 14.0, color);
        for child in children {
            if !matches!(child, Node::Text { .. }) {
                render_node(ui, child, cx, false);
            }
        }
    });
}

/// `DialogPanel` — scroll-area body `p-6 space-y-4` → column gap-16
/// padded 24.
pub fn render_panel(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    // `p-6` + `:has(dialog-header)` → `pt-1`; footer without
    // `border-t` (`bare`) → `pb-1`.
    let (pt, pb) = (
        if cx.dialog_has_header { 4.0 } else { 24.0 },
        if cx.dialog_footer_bare { 4.0 } else { 24.0 },
    );
    ui.column()
        .w_fill()
        .gap(16.0)
        .pt(pt)
        .pr(24.0)
        .pb(pb)
        .pl(24.0)
        .children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
}

/// `DialogAction` — `Button` alias (same render).
pub fn render_action(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    button::render(ui, props, children, cx);
}

pub use render_passthrough as render_trigger;
pub use render_passthrough as render_close;
pub use render_passthrough as render_viewport;
pub use render_passthrough as render_root;
