//! CPUI port of `src/components/ui/overlays/popover.tsx` (issue #931).
//!
//! Spec source: `PopoverPopup` = `dropdown-glass relative flex
//! rounded-lg` + viewport padding (`default` py-4 px-4,
//! `compact` py-2 px-3, `none` 0) and width (`sm` 256 / `md` 320 /
//! `lg` 384 / `auto` fit). `PopoverTitle` = `font-semibold text-sm
//! leading-none`. Positioning (`side`/`align`/`sideOffset`/
//! `collisionAvoidance`), anchoring and the scale/fade transition are
//! not expressible in the static mount — the popup renders in-flow —
//! recorded as an open diff.

use cpui::accesskit::Role;
use cpui::{Place, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

pub use super::dialog::render_passthrough;
use super::overlay::{child_text, label_of, prop_str, surface};

pub use render_passthrough as render_root;
pub use render_passthrough as render_trigger;
pub use render_passthrough as render_close;

/// `PopoverPopup` — `dropdown-glass` panel approximation
/// (`--popover` @83.6% alpha + `--contrast-foreground` 10% border,
/// `rounded-lg`; backdrop blur unported), viewport padding and width
/// props honored; positioning props recorded as a diff.
pub fn render_popup(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let padding = prop_str(props, "padding").unwrap_or("default");
    let width = prop_str(props, "width").unwrap_or("auto");
    let (py, px) = match padding {
        "compact" => (8.0, 12.0),
        "none" => (0.0, 0.0),
        _ => (16.0, 16.0),
    };
    let w = match width {
        "sm" => Some(256.0),
        "md" => Some(320.0),
        "lg" => Some(384.0),
        _ => None,
    };
    // Base UI `Popover.Popup` exposes `role="dialog"` labelled by the
    // title; unanchored stories park the portal at the window origin.
    let dialog_label =
        child_text(children, &["PopoverTitle"]).unwrap_or_else(|| label_of(children));

    ui.overlay(Place::At(0.0, 0.0)).children(|ui| {
        surface(ui, Role::Dialog, &dialog_label, false, false, |ui| {
            let panel = ui.column().rounded(8.0).border(1.0, t.dropdown_glass_border).bg(t.dropdown_glass);
            let panel = match w {
                Some(w) => panel.w(w),
                None => panel,
            };
            panel.children(|ui| {
                ui.column().px(px).py(py).w_fill().children(|ui| {
                    for child in children {
                        render_node(ui, child, cx, false);
                    }
                });
            });
        });
    });
}

/// `PopoverTitle` — `font-semibold text-sm leading-none`, heading role.
pub fn render_title(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    let color = cx.tokens.foreground;
    surface(ui, Role::Heading, &label, true, false, |ui| {
        ui.column().w_fill().children(|ui| {
            drop(
                ui.text(label.clone())
                    .text_size(14.0)
                    .line_height(14.0)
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
