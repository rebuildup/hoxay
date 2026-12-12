//! CPUI port of `src/components/ui/overlays/sheet.tsx` (issue #931).
//!
//! Spec source: `SheetPopup` = `bg-popover` panel docked per `side`
//! (`right`/`left` `w-[calc(100%-3rem)] max-w-md border-s/e`,
//! `top`/`bottom` full-width strips `border-b/t`), `variant="inset"`
//! = floating `sm:rounded-2xl sm:border` panel; backdrop =
//! `bg-background/60 backdrop-blur-xs` (the scrim paints through
//! [`paint_scrim`] on [`SCRIM_TAG`]).
//! `SheetHeader`/`SheetTitle`/`SheetDescription` share the dialog
//! metrics. CPUI 0.1.2 has no absolute positioning, margins or
//! per-side borders, so docking uses flex rows/columns, the edge rule
//! is a 1px hairline div and `inset` margins become wrapper padding —
//! all recorded as open diffs. Transitions and drag are recorded
//! interaction diffs.

use cpui::accesskit::Role;
use cpui::{CustomOptions, Frame, IconName, Place, Rect, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::Tokens;

use super::overlay::{child_text, label_of, prop_str, surface};

// Header/Title/Description share the dialog metrics — re-export the
// dialog ports directly.
pub use super::dialog::render_description;
pub use super::dialog::render_header;
pub use super::dialog::render_passthrough;
pub use super::dialog::render_title;

/// `ui.custom` paint tag for the `SheetBackdrop` scrim. Terminal
/// mounts count up from 1 and the grain layers own `u32::MAX`/`MAX-1`,
/// so foundation overlays take the next slot down.
pub const SCRIM_TAG: u32 = u32::MAX - 2;

/// `backdrop-blur-xs` — Tailwind's smallest blur step, a 4px gaussian.
const SCRIM_BLUR: f32 = 4.0;

/// Paints `SheetBackdrop`: `backdrop-filter: blur(4px)` over what is
/// beneath, then `bg-background/60` (`color`) on top. Runs from
/// `App::paint` on [`SCRIM_TAG`], in element order, so the blur sees
/// the already-painted backdrop and not the sheet panel.
pub fn paint_scrim(frame: &mut Frame<'_>, rect: Rect, color: cpui::Color) {
    frame.backdrop_blur(rect, SCRIM_BLUR);
    frame.rect(rect, color);
}

/// `SheetPopup` — backdrop + edge-docked `bg-popover` panel.
pub fn render_popup(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let side = prop_str(props, "side").unwrap_or("right");
    let inset = prop_str(props, "variant") == Some("inset");
    let show_close = props
        .get("showCloseButton")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    // `fixed inset-0` viewport equivalent: Fill overlay covers the
    // window like the Web portal does.
    ui.overlay(Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            ui.custom(
                SCRIM_TAG,
                cpui::Sizing::FILL,
                cpui::Sizing::FILL,
                CustomOptions::new().revision(0),
            );
            match side {
                "left" => ui.row().w_fill().h_fill().children(|ui| {
                    hairline_v(ui, &t);
                    panel(ui, cx, children, &t, "left", inset, show_close);
                    ui.column().w_fill().h_fill();
                }),
                "top" => ui.column().w_fill().h_fill().children(|ui| {
                    hairline_h(ui, &t);
                    panel(ui, cx, children, &t, "top", inset, show_close);
                    ui.column().w_fill().h_fill();
                }),
                "bottom" => ui.column().w_fill().h_fill().children(|ui| {
                    ui.column().w_fill().h_fill();
                    hairline_h(ui, &t);
                    panel(ui, cx, children, &t, "bottom", inset, show_close);
                }),
                _ => ui.row().w_fill().h_fill().children(|ui| {
                    ui.column().w_fill().h_fill();
                    hairline_v(ui, &t);
                    panel(ui, cx, children, &t, "right", inset, show_close);
                }),
            };
        });
    });
}

fn hairline_v(ui: &mut Ui<'_>, t: &Tokens) {
    ui.column().w(1.0).h_fill().bg(t.border);
}
fn hairline_h(ui: &mut Ui<'_>, t: &Tokens) {
    ui.column().w_fill().h(1.0).bg(t.border);
}

/// The docked panel surface. left/right width = `max-w-md` (448px);
/// top/bottom = full width, height = content.
fn panel(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    children: &[Node],
    t: &Tokens,
    side: &str,
    inset: bool,
    show_close: bool,
) {
    let vertical = side == "left" || side == "right";
    // `Sheet.Popup` exposes `role="dialog"` labelled by the title.
    let dialog_label =
        child_text(children, &["SheetTitle", "DialogTitle"]).unwrap_or_else(|| label_of(children));

    if inset {
        // `sm:rounded-2xl sm:border` floating panel; margins become
        // wrapper padding (recorded diff).
        ui.column().p(24.0).children(|ui| {
            surface(ui, Role::Dialog, &dialog_label, false, false, |ui| {
                let mut d = ui
                    .column()
                    .rounded(16.0)
                    .border(1.0, t.border)
                    .bg(t.popover);
                d = if vertical {
                    d.w(400.0).h(600.0)
                } else {
                    d.w_fill().h(240.0)
                };
                d.children(|ui| panel_inner(ui, cx, children, t, vertical, show_close));
            });
        });
        return;
    }

    let (fw, fh) = if vertical {
        (false, true)
    } else {
        (true, false)
    };
    surface(ui, Role::Dialog, &dialog_label, fw, fh, |ui| {
        let mut d = ui.column().bg(t.popover);
        d = if vertical {
            d.w(448.0).h_fill()
        } else {
            d.w_fill()
        };
        d.children(|ui| panel_inner(ui, cx, children, t, vertical, show_close));
    });
}

/// Content column + top-right close overlay (approximates
/// `absolute end-2 top-2`; no absolute layout in cpui 0.1.2).
fn panel_inner(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    children: &[Node],
    _t: &Tokens,
    _vertical: bool,
    show_close: bool,
) {
    ui.stack().w_fill().children(|ui| {
        ui.column().w_fill().children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
        if show_close {
            ui.row().w_fill().justify_end().children(|ui| {
                ui.column().pr(8.0).pt(8.0).children(|ui| {
                    close_glyph(ui, cx);
                });
            });
        }
    });
}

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
