//! CPUI port of `src/components/ui/part01/autocomplete.tsx` (issue #931).
//!
//! Spec source: `AutocompletePopup` = `rounded-lg border bg-popover`
//! panel (`max-h` list, `min-w-(--anchor-width)`); `AutocompleteItem`
//! shares the menu item metrics (`min-h-7 px-2 py-1 gap-2 rounded-sm
//! text-sm`, selected/highlighted → accent fills); `GroupLabel` /
//! `ListHeading` = `px-2 py-1.5 font-medium text-xs
//! text-muted-foreground`; `AutocompleteList` = `p-1` scroll column;
//! `AutocompleteEmpty` = centered muted text; `AutocompleteInput`
//! delegates to the `Input` port (same control metrics); `Clear` =
//! ghost icon button with `Close` glyph. Filtering, keyboard
//! navigation and portal positioning are recorded diffs.

use cpui::accesskit::Role;
use cpui::{IconName, Place, Rect, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

pub use super::dialog::render_passthrough;
use super::input;
use super::menu;
use super::overlay::{hidden, label_of};

pub use render_passthrough as render_trigger;
pub use render_passthrough as render_collection;
pub use render_passthrough as render_list_virtualized;

/// `Autocomplete` root — Base UI renders a visually-hidden form input
/// plus internal "Dismiss" focus buttons; the static mount emits the
/// same 1×1 surrogates at the positions the unanchored Web fallback
/// lands.
pub fn render_root(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    // Same dialog-popup anchoring as `select.rs`/`switch.rs`: Base UI
    // hidden inputs inside a `relative` popup report at its content
    // origin on the Web.
    if cx.in_dialog_popup {
        cx.popup_hidden_count += 1;
    } else {
        ui.overlay(Place::Exact(0.0, 0.0))
            .children(|ui| hidden(ui, Role::TextInput, ""));
    }
    for child in children {
        // The Web root renders no wrapper element — block-level
        // children (the input column) fill the story width.
        render_node(ui, child, cx, true);
    }
}

/// `AutocompleteInput` — combobox-role control surface (the Web
/// composite wraps `Input` + addons/clear and exposes
/// `role="combobox"` labelled by the placeholder).
pub fn render_input(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    input::render_as(ui, props, children, cx, Role::ComboBox, true);
}

/// `AutocompletePopup` — `rounded-lg border bg-popover` panel parked
/// below the input where the unanchored Web fallback lands, with the
/// internal "Dismiss" button surrogate.
pub fn render_popup(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    // `--anchor-width` = the input's width; the static mount
    // approximates it with the story content width.
    let popup_w = cx.content_width - 2.0;
    ui.overlay(Place::At(25.0, 59.0)).children(|ui| {
        ui.stack().children(|ui| {
            ui.column()
                .w(popup_w)
                .rounded(8.0)
                .border(1.0, t.border)
                .bg(t.popover)
                .children(|ui| {
                    for child in children {
                        render_node(ui, child, cx, false);
                    }
                });
            hidden(ui, Role::Button, "Dismiss");
        });
    });
}

/// `AutocompleteItem` — `role="option"` menu item metrics.
pub fn render_item(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    menu::render_option(ui, props, children, cx, 4.0);
}

/// `AutocompleteGroup` — `role="group"` (shared menu group port).
pub fn render_group(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    menu::render_group(ui, props, children, cx);
}

/// `AutocompleteGroupLabel` / `AutocompleteListHeading` —
/// `px-2 py-1.5 font-medium text-xs text-muted-foreground`.
pub fn render_group_label(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    menu::render_group_label(ui, &Value::Null, children, cx);
}
pub use render_group_label as render_list_heading;

/// `AutocompleteEmpty` — centered muted label, `p-2`.
pub fn render_empty(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    let color = cx.tokens.muted_foreground;
    ui.column().w_fill().p(8.0).children(|ui| {
        super::overlay::text(ui, &label, 14.0, color);
    });
}

/// `AutocompleteList` — `role="listbox"` scroll column (`p-1`).
pub fn render_list(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let list_label = label_of(children);
    super::overlay::surface(ui, Role::ListBox, &list_label, true, false, |ui| {
        ui.column().w_fill().p(4.0).children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `AutocompleteClear` — ghost icon button, `Close` glyph, `end-0.5`
/// approximated inline.
pub fn render_clear(ui: &mut Ui<'_>, _props: &Value, _children: &[Node], cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.canvas(28.0, 28.0)
        .rounded(6.0)
        .aria_role(Role::Button)
        .aria_label("Clear".to_string())
        .paint(move |p| {
            if suppressed {
                return;
            }
            p.icon(IconName::Close, Rect::new(7.0, 7.0, 14.0, 14.0), color);
        });
}
