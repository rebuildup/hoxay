//! CPUI port of `src/components/ui/overlays/command.tsx` (issue #931).
//!
//! `CommandDialogPopup` reuses the dialog glass panel metrics at
//! `max-w-xl` (576px) / `max-h-105` (420px) — backdrop approximation
//! and positioning are the same recorded diffs as `dialog.rs`.
//! `Command`/`CommandPanel`/`CommandGroup`/`CommandCollection`/
//! `CommandListVirtualized`/`CommandList` are structural wrappers;
//! `CommandItem` shares the menu item metrics; `CommandInput` is a
//! chromeless search row (`Search` glyph + input surface);
//! `CommandFooter` = `border-t bg-foreground/[0.025] px py-2.5`
//! justify-between row. Filtering, keyboard navigation and dialog
//! open state are recorded diffs.

use cpui::accesskit::Role;
use cpui::{IconName, Place, Rect, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

pub use super::dialog::render_passthrough;
use super::menu;
use super::overlay::{hidden, label_of, surface};

pub use super::menu::render_group;
pub use render_passthrough as render_root;
pub use render_passthrough as render_dialog_trigger;
pub use render_passthrough as render_dialog_backdrop;
pub use render_passthrough as render_dialog_viewport;
pub use render_passthrough as render_panel;
pub use render_passthrough as render_collection;
pub use render_passthrough as render_list_virtualized;

/// `CommandDialogPopup` — `max-w-xl` glass panel near the top-center
/// like the cmdk dialog (the Web positioner lands ~90px down); no
/// close button, `max-h-105` cap is a recorded minor diff. Carries
/// `role="dialog"` + the hidden form-input surrogate.
pub fn render_dialog_popup(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    // `aria-label` wins over content-derived text (ARIA naming).
    let dialog_label = props
        .get("ariaLabel")
        .or_else(|| props.get("aria-label"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| label_of(children));
    ui.overlay(Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            let alpha = if cx.dark { 0.64 } else { 0.60 };
            ui.column().w_fill().h_fill().bg(t.background.alpha(alpha));
            ui.column()
                .w_fill()
                .h_fill()
                .items_center()
                .pt(90.0)
                .children(|ui| {
                    surface(ui, Role::Dialog, &dialog_label, false, false, |ui| {
                        ui.column()
                            .w(576.0)
                            .max_h(420.0)
                            .rounded(16.0)
                            .border(1.0, t.border)
                            .bg(t.popover)
                            .children(|ui| {
                                ui.stack().w_fill().children(|ui| {
                                    ui.column().w_fill().children(|ui| {
                                        for child in children {
                                            render_node(ui, child, cx, false);
                                        }
                                    });
                                    hidden(ui, Role::TextInput, "");
                                });
                            });
                    });
                });
        });
    });
}

/// `CommandInput` — `role="combobox"` search row (`Search` glyph +
/// placeholder text) inside the `px-3 py-1.5` wrapper.
pub fn render_input(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let placeholder = props
        .get("placeholder")
        .and_then(Value::as_str)
        .unwrap_or("");
    ui.column().w_fill().px(12.0).py(6.0).children(|ui| {
        surface(ui, Role::ComboBox, placeholder, true, false, |ui| {
            ui.row()
                .w_fill()
                .h(34.0)
                .gap(8.0)
                .items_center()
                .children(|ui| {
                    search_icon(ui, cx);
                    if !placeholder.is_empty() {
                        super::overlay::text(ui, placeholder, 14.0, t.muted_foreground);
                    }
                });
        });
    });
}

fn search_icon(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(16.0, 16.0).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(IconName::Search, Rect::new(1.0, 1.0, 14.0, 14.0), color);
    });
}

/// `CommandList` — `role="listbox"` column, `not-empty:p-2` → 8.
pub fn render_list(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let list_label = label_of(children);
    surface(ui, Role::ListBox, &list_label, true, false, |ui| {
        ui.column().w_fill().p(8.0).children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `CommandListHeading` — group-label metrics.
pub fn render_list_heading(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    menu::render_group_label(ui, &Value::Null, children, cx);
}

/// `CommandGroupLabel` — group-label metrics.
pub fn render_group_label(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    menu::render_group_label(ui, &Value::Null, children, cx);
}

/// `CommandItem` — `role="option"` row, `py-1.5` block padding.
pub fn render_item(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    menu::render_option(ui, props, children, cx, 6.0);
}

/// `CommandShortcut` — `ms-auto text-xs tracking-widest
/// text-secondary-label`.
pub fn render_shortcut(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    menu::render_shortcut(ui, &Value::Null, children, cx);
}

/// `CommandFooter` — `border-t bg-foreground/[0.025] px py-2.5`
/// justify-between row, `text-sm text-muted-foreground`.
pub fn render_footer(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().children(|ui| {
        ui.column().w_fill().h(1.0).bg(t.border);
        ui.row()
            .w_fill()
            .bg(t.foreground.alpha(0.025))
            .px(16.0)
            .py(10.0)
            .justify_between()
            .gap(8.0)
            .children(|ui| {
                for child in children {
                    render_node(ui, child, cx, false);
                }
            });
    });
}

/// `CommandFooterAction` — `role="button"` text action
/// (`h-auto px-2 py-1 text-xs`).
pub fn render_footer_action(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    let color = cx.tokens.muted_foreground;
    surface(ui, Role::Button, &label, false, false, |ui| {
        ui.row().px(8.0).py(4.0).children(|ui| {
            super::overlay::text(ui, &label, 12.0, color);
        });
    });
}
