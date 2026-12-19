//! CPUI port of `src/components/ui/overlays/menu.tsx` and
//! `src/components/ui/overlays/context-menu.tsx` (issue #931).
//!
//! Spec source (sm: values at the 1440px story viewport):
//! `MenuPopup`/`ContextMenuContent` = `dropdown-glass rounded-lg`
//! panel, inner `p-1`, `min-w-40` (160px); items = `min-h-7 px-2 py-1
//! gap-2 rounded-sm text-sm`, highlighted → `bg-accent
//! text-accent-foreground`, disabled → `opacity-64`, destructive →
//! `text-destructive`; `MenuGroupLabel` `px-2 py-1.5 text-xs
//! text-muted-foreground`; `MenuSeparator` `mx-2 my-1 h-px bg-border`;
//! `MenuShortcut` `ms-auto text-xs tracking-widest
//! text-secondary-label`; `MenuItemDetail` `ms-auto text-secondary-
//! label tabular-nums`; `MenuSubTrigger` adds a trailing chevron.
//!
//! Highlight/keyboard navigation, portal positioning, sub-menu open
//! state and item activation are not wired — recorded diffs.
//! `dropdown-glass` approximates to `--popover` @83.6% alpha +
//! `--contrast-foreground` 10% border (backdrop blur unported), and
//! per-child text color (destructive/accent) cannot be propagated to
//! already-rendered children — recorded diffs.

use cpui::accesskit::Role;
use cpui::{Key, Place, Rect, Response, Sizing, Style, Ui};
use crate::lucide::Icon;
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::Tokens;

pub use super::dialog::render_passthrough;
use super::overlay::{child_text, context_menu_point, glass_surface, label_of, prop_bool, prop_str, surface};

pub use render_passthrough as render_root;
pub use render_passthrough as render_trigger;
pub use render_passthrough as render_sub;
pub use render_passthrough as render_search_input;
pub use render_passthrough as render_context_root;
pub use render_passthrough as render_context_sub;

/// Pen material for the four context menus and the agent hover card.
pub(crate) fn floating_glass_style(tokens: Tokens) -> Style {
    glass_surface(tokens, 8.0)
        .backdrop_blur(16.0)
        .shadow(24.0, 8.0, tokens.overlay_shadow)
}

/// Glass panel shared by the Pen device, workspace, tab and pane context-menu masters.
pub(crate) fn context_menu_style(tokens: Tokens) -> Style {
    // The inner stroke contributes 1 px to the 4 px content inset.
    floating_glass_style(tokens).avoid_shadow_clip().w(216.0).p(3.0)
}

pub(crate) fn context_menu_separator(ui: &mut Ui<'_>, tokens: Tokens) {
    ui.column().w_fill().py(4.0).children(|ui| {
        ui.column().w_fill().h(1.0).bg(tokens.overlay_border);
    });
}

pub(crate) fn context_menu_place(ui: &Ui<'_>, trigger: &Response) -> Option<Place> {
    if trigger.secondary_clicked() {
        return context_menu_point(ui).map(|(x, y)| Place::At(x, y));
    }
    let keyboard = ui.key_pressed_on(trigger, Key::ContextMenu)
        || (ui.input().shift && ui.key_pressed_on(trigger, Key::F10));
    keyboard.then(|| Place::Below(trigger.rect()))
}

/// Pen NVin4 action row with native menu focus and activation.
pub(crate) fn context_action(
    ui: &mut Ui<'_>,
    tokens: Tokens,
    label: &str,
    glyph: Icon,
    enabled: bool,
    destructive: bool,
) -> (Response, bool) {
    let highlight = if ui.theme().is_dark() {
        cpui::Color::hex(0xffffff).alpha(10.0 / 255.0)
    } else {
        tokens.accent
    };
    let (response, highlighted) = ui.menu_item_content(
        label,
        enabled,
        |highlighted| {
            Style::row()
                .w_fill()
                .min_h(28.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .rounded(4.0)
                .opacity(if enabled { 1.0 } else { 0.64 })
                .bg(if highlighted { highlight } else { tokens.bg_clear })
        },
        |ui, _| {
            let (ink, icon_ink) = if destructive {
                (tokens.error_foreground, tokens.error_foreground)
            } else {
                (tokens.foreground, tokens.muted_foreground)
            };
            let (data, width) = glyph.strokes();
            ui.stroke_icon(data, width, 16.0, icon_ink);
            ui.text(label).text_size(14.0).text_color(ink);
        },
    );
    if enabled && response.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    (response, highlighted)
}

/// Shared popup surface for `MenuPopup`, `MenuSubPopup` and the
/// context-menu contents: `dropdown-glass rounded-lg` + `p-1` inner,
/// `min-w-40` unless `width="content"`. `Menu.Popup` exposes
/// `role="menu"` labelled by its concatenated item text; `at` parks
/// the portal where the unanchored Web fallback lands.
fn popup(
    ui: &mut Ui<'_>,
    props: &Value,
    children: &[Node],
    cx: &mut MountCx,
    at: Option<(f32, f32)>,
) {
    let t = cx.tokens;
    let content_width = prop_str(props, "width") == Some("content");
    let menu_label = label_of(children);
    let mut build = |ui: &mut Ui<'_>| {
        surface(ui, Role::Menu, &menu_label, false, false, |ui| {
            let mut panel = ui.column().rounded(8.0).border(1.0, t.dropdown_glass_border).bg(t.dropdown_glass);
            panel = if content_width {
                panel
            } else {
                panel.min_w(160.0)
            };
            panel.children(|ui| {
                ui.column().p(4.0).w_fill().children(|ui| {
                    for child in children {
                        render_node(ui, child, cx, false);
                    }
                });
            });
        });
    };
    match at {
        Some((x, y)) => ui.overlay(Place::At(x, y)).children(|ui| build(ui)),
        None => build(ui),
    }
}

/// `MenuPopup` — unanchored Web fallback parks the portal at (0,0).
pub fn render_popup(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    popup(ui, props, children, cx, Some((0.0, 0.0)));
}
/// `MenuSubPopup` — in-flow approximation (no story anchors it yet).
pub fn render_sub_popup(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    popup(ui, props, children, cx, None);
}
/// `ContextMenuContent` — positioner `sideOffset` parks it at (5,5).
pub fn render_context_content(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    popup(ui, props, children, cx, Some((5.0, 5.0)));
}
pub use render_context_content as render_context_sub_popup;

/// `MenuItem` / `ContextMenuItem` / `MenuSubTrigger` row metrics;
/// `inset` adds start padding, `disabled` dims.
fn item(
    ui: &mut Ui<'_>,
    props: &Value,
    children: &[Node],
    cx: &mut MountCx,
    trailing_chevron: bool,
    role: Role,
    py: f32,
) {
    let disabled = prop_bool(props, "disabled");
    let inset = prop_bool(props, "inset");
    let label = label_of(children);

    surface(ui, role, &label, true, false, |ui| {
        let mut row = ui
            .row()
            .min_h(28.0)
            .w_fill()
            .px(8.0)
            .py(py)
            .gap(8.0)
            .rounded(4.0)
            // Web items are `text-base sm:text-sm` → 14px at the story
            // viewport; bare children must not inherit the 16px root.
            .text_size(14.0)
            .items_center();
        if inset {
            row = row.pl(32.0);
        }
        if disabled {
            row = row.opacity(0.64);
        }
        let _ = prop_bool(props, "destructive"); // color propagation is a recorded diff
        row.children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
            if trailing_chevron {
                chevron(ui, cx);
            }
        });
    });
}

pub fn render_item(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    item(ui, props, children, cx, false, Role::MenuItem, 4.0);
}

/// `AutocompleteItem` / `CommandItem` — `role="option"` row; `py` is
/// the block padding (autocomplete shares menu metrics at 4,
/// command items use `py-1.5` → 6).
pub fn render_option(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx, py: f32) {
    item(ui, props, children, cx, false, Role::ListBoxOption, py);
}
pub use render_item as render_context_item;

/// `MenuSubTrigger` / `ContextMenuSubTrigger` — item row + trailing
/// `ChevronRight` glyph.
pub fn render_sub_trigger(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    item(ui, props, children, cx, true, Role::MenuItem, 4.0);
}
pub use render_sub_trigger as render_context_sub_trigger;

fn chevron(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(16.0, 16.0).paint(move |p| {
        if suppressed {
            return;
        }
        let (data, width) = Icon::ChevronRight.strokes();
        p.icon_strokes(data, width, Rect::new(2.0, 2.0, 14.0, 14.0), color);
    });
}

/// `MenuItemLabel` — truncating span; renders children.
pub fn render_item_label(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    for child in children {
        render_node(ui, child, cx, false);
    }
}

/// `MenuGroupLabel` — `px-2 py-1.5 text-xs text-muted-foreground`.
pub fn render_group_label(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    let color = cx.tokens.muted_foreground;
    ui.column().w_fill().px(8.0).py(6.0).children(|ui| {
        super::overlay::text(ui, &label, 12.0, color);
    });
}

/// `MenuGroup` — `role="group"` labelled by its `MenuGroupLabel`;
/// block-level full-width wrapper.
pub fn render_group(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = child_text(
        children,
        &[
            "MenuGroupLabel",
            "CommandGroupLabel",
            "AutocompleteGroupLabel",
        ],
    )
    .unwrap_or_else(|| label_of(children));
    surface(ui, Role::Group, &label, true, false, |ui| {
        ui.column().w_fill().children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `MenuRadioGroup` — `role="group"` labelled by concatenated item
/// text (the Web group has no aria-labelledby).
pub fn render_radio_group(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    surface(ui, Role::Group, &label, true, false, |ui| {
        ui.column().w_fill().children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `MenuSeparator` / `ContextMenuSeparator` — `mx-2 my-1 h-px
/// bg-border` (margins approximated with padding on the wrapper).
pub fn render_separator(ui: &mut Ui<'_>, _props: &Value, _children: &[Node], cx: &mut MountCx) {
    let color = cx.tokens.border;
    ui.column().w_fill().px(8.0).py(4.0).children(|ui| {
        // Same carrier as `separator.rs`: AccessKit has no separator
        // role, so a full-size canvas over the line emits
        // `Role::Splitter` → observed "separator".
        ui.stack().w_fill().h(1.0).children(|ui| {
            ui.container(cpui::Style::default().w(Sizing::FILL).h(Sizing::FILL))
                .bg(color)
                .children(|_| {});
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .aria_role(Role::Splitter)
                .paint(|_| {});
        });
    });
}
pub use render_separator as render_context_separator;

/// `MenuShortcut` — `ms-auto font-medium text-xs tracking-widest
/// text-secondary-label` (secondary-label ≈ muted-foreground).
pub fn render_shortcut(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    let color = cx.tokens.muted_foreground;
    ui.row().w_fill().justify_end().children(|ui| {
        super::overlay::text(ui, &label, 12.0, color);
    });
}
pub use render_shortcut as render_menu_shortcut_alias;

/// `MenuItemDetail` — `ms-auto text-secondary-label tabular-nums`.
pub fn render_item_detail(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    render_shortcut(ui, &Value::Null, children, cx);
}

/// `MenuCheckboxItem` — item row + trailing switch track
/// (`data-checked:bg-primary`, knob `bg-background`); the Web
/// primitive's `checked` prop maps to manifest `checked`.
pub fn render_checkbox_item(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let checked = prop_bool(props, "checked");
    let disabled = prop_bool(props, "disabled");
    let label = label_of(children);

    let is_switch = prop_str(props, "variant") == Some("switch");
    surface(ui, Role::MenuItemCheckBox, &label, true, false, |ui| {
        let mut row = ui
            .row()
            .min_h(28.0)
            .w_fill()
            .py(4.0)
            .pl(8.0)
            .gap(8.0)
            .rounded(4.0)
            .text_size(14.0)
            .items_center();
        row = if is_switch { row.pr(6.0) } else { row.pr(16.0) };
        if disabled {
            row = row.opacity(0.64);
        }
        row.children(|ui| {
            if is_switch {
                ui.row().gap(8.0).items_center().children(|ui| {
                    for child in children {
                        render_node(ui, child, cx, false);
                    }
                });
                // Switch track approximation: `h-3.5` track, 10px knob,
                // `p-px` → 22×14 track at sm: metrics.
                let track_bg = if checked { t.primary } else { t.input };
                let justify = if checked {
                    ui.row().justify_end()
                } else {
                    ui.row().justify_start()
                };
                justify
                    .w(22.0)
                    .h(14.0)
                    .rounded(999.0)
                    .bg(track_bg)
                    .p(2.0)
                    .children(|ui| {
                        ui.column().size(10.0, 10.0).rounded(999.0).bg(t.background);
                    });
            } else {
                // `grid-cols-[1rem_minmax(0,1fr)]` — fixed 16px indicator
                // column, check glyph only when checked.
                ui.row()
                    .w(16.0)
                    .h(16.0)
                    .items_center()
                    .justify_center()
                    .children(|ui| {
                        if checked {
                            check_indicator(ui, cx);
                        }
                    });
                ui.row().gap(8.0).items_center().children(|ui| {
                    for child in children {
                        render_node(ui, child, cx, false);
                    }
                });
            }
        });
    });
}

/// 16px `Check` glyph for `MenuCheckboxItemIndicator` — Base UI mounts
/// the svg only while checked; the grid column stays reserved either way.
fn check_indicator(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let color = cx.tokens.foreground;
    // Web renders this check as a hand-written <svg> (not a lucide
    // icon), so it lands in the `svg` asset bucket, not `icon`.
    cx.assets_svg += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(16.0, 16.0).paint(move |p| {
        if suppressed {
            return;
        }
        // Canonical checkbox indicator is a hand-written svg
        // (`M5.252 12.7 10.2 18.63 18.748 5.37`, strokeWidth 1.75) —
        // not a lucide glyph; segments on the same 24 grid.
        const CHECK: [f32; 8] = [5.252, 12.7, 10.2, 18.63, 10.2, 18.63, 18.748, 5.37];
        p.icon_strokes(&CHECK, 1.75, Rect::new(3.5, 3.5, 9.0, 9.0), color);
    });
}

/// `MenuRadioItem` — item row; `selected` applies the checked bg.
pub fn render_radio_item(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let selected = prop_bool(props, "selected") || prop_bool(props, "checked");
    let disabled = prop_bool(props, "disabled");
    let label = label_of(children);

    surface(ui, Role::MenuItemRadio, &label, true, false, |ui| {
        let mut row = ui
            .row()
            .min_h(28.0)
            .w_fill()
            .px(8.0)
            .py(4.0)
            .gap(8.0)
            .rounded(4.0)
            .text_size(14.0)
            .items_center();
        if selected {
            row = row.bg(t.foreground.alpha(0.08));
        }
        if disabled {
            row = row.opacity(0.64);
        }
        row.children(|ui| {
            // Web `MenuRadioItem` renders no inline indicator — the
            // check glyph is a separate `MenuRadioItemIndicator` child.
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `MenuRadioItemIndicator` — standalone check glyph (asset).
pub fn render_radio_indicator(
    ui: &mut Ui<'_>,
    _props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(14.0, 14.0).paint(move |p| {
        if suppressed {
            return;
        }
        let (data, width) = Icon::Check.strokes();
        p.icon_strokes(data, width, Rect::new(1.0, 1.0, 12.0, 12.0), color);
    });
}
