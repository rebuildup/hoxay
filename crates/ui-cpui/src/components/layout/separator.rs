//! CPUI port of `src/components/ui/layout/separator.tsx` `Separator`
//! (issue #935).
//!
//! Spec source: Base UI `Separator` — `shrink-0 bg-border`; horizontal
//! `h-px w-full`, vertical `w-px self-stretch`. ARIA `role="separator"`
//! with `aria-orientation`; cpui has no separator role, so a full-size
//! canvas overlay carries `Role::Splitter` and `role_name` maps it to
//! `"separator"` (the observed vocabulary is ARIA-style; a genuine
//! window splitter does not exist in this product).
//!
//! The stack gets explicit sizing because `FILL` children collapse
//! inside an auto-sized stack: horizontal is `w_fill × 1px`, vertical
//! `1px × h_fill` (the row's cross-axis stretch, matching `self-stretch`).
//!
//! Non-focusable, non-interactive — `aria-hidden` is not set on the Web
//! leg either (Base UI keeps the role for a11y trees).

use cpui::accesskit::Role;
use cpui::{Sizing, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::MountCx;

pub fn render(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let vertical = props.get("orientation").and_then(Value::as_str) == Some("vertical");
    let mut stack = ui.stack();
    stack = if vertical {
        stack.w(1.0).h(Sizing::FILL)
    } else {
        stack.w(Sizing::FILL).h(1.0)
    };
    stack.children(|ui| {
        ui.container(cpui::Style::default().w(Sizing::FILL).h(Sizing::FILL))
            .bg(cx.tokens.border)
            .children(|_| {});
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Splitter)
            .paint(|_| {});
    });
}
