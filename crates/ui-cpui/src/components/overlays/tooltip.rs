//! CPUI port of `src/components/ui/overlays/tooltip.tsx` (issue #931).
//!
//! Spec source: `TooltipPopup` = `rounded-md` + variant surfaces:
//! `default` = `border bg-popover shadow-md/5`, `glass` =
//! `dropdown-glass` (popover @83.6% alpha + fg 10% border; blur unported),
//! `code` = `font-mono text-[11px] text-left max-w-120`; inner
//! viewport `px-2 py-1`, popup text `text-xs` (12px), `max-w-80`
//! (320px) wrap. `side`/`align`/`sideOffset` positioning, the provider
//! delay/hover tracker and scroll-dismiss are not wired — the popup
//! renders in-flow; recorded as an open diff.

use cpui::{Place, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

pub use super::dialog::render_passthrough;
use super::overlay::{label_of, prop_str};

pub use render_passthrough as render_root;
pub use render_passthrough as render_trigger;
pub use render_passthrough as render_dismiss_area;

/// `TooltipPopup` — small popover surface with the children as its
/// label text (viewport `px-2 py-1`, `text-xs`).
pub fn render_popup(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let variant = prop_str(props, "variant").unwrap_or("default");
    let code = variant == "code";
    let label = label_of(children);

    ui.overlay(Place::At(0.0, 0.0)).children(|ui| {
        ui.column()
            .max_w(if code { 480.0 } else { 320.0 })
            .rounded(6.0)
            .border(1.0, t.dropdown_glass_border)
            .bg(t.dropdown_glass)
            .children(|ui| {
                ui.column().px(8.0).py(4.0).children(|ui| {
                    let (size, lh) = if code { (11.0, 17.875) } else { (12.0, 16.5) };
                    let mut text = ui
                        .text(label.clone())
                        .text_size(size)
                        .line_height(lh)
                        .text_color(t.foreground);
                    if code {
                        text = text.mono();
                    }
                    drop(text);
                    for child in children {
                        if !matches!(child, Node::Text { .. }) {
                            render_node(ui, child, cx, false);
                        }
                    }
                });
            });
    });
}
