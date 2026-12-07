//! CPUI port of `src/components/ui/part01/collapsible_section_header.tsx`
//! (issue #935).
//!
//! Spec source: `button` `flex h-8 w-full items-center gap-2 px-2
//! text-xs font-medium` + tone label colors; `ChevronDown` 12px that
//! `-rotate-90`s when collapsed — approximated by swapping to the
//! `ChevronRight` glyph (same visual, no rotation API); trailing
//! `h-px flex-1` rule in the tone line color (hidden when an
//! `accessory` is present); `leading` moves the chevron before the
//! label. `role="button"`, `aria-expanded`.
//!
//! Sidebar tone tokens (`--sidebar-*`) have no CPUI counterpart —
//! `muted_foreground`/`border` stand in (recorded diff).

use cpui::accesskit::Role;
use cpui::{IconName, Rect, Ui};
use serde_json::Value;

use super::overlay::{label_of, prop_bool, prop_str, surface, text};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

fn chevron(ui: &mut Ui<'_>, cx: &mut MountCx, expanded: bool, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    let icon = if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    ui.canvas(12.0, 12.0).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(icon, Rect::new(0.0, 0.0, 12.0, 12.0), color);
    });
}

/// `CollapsibleSectionHeader` — disclosure row with rule + accessory.
pub fn render_collapsible_header(
    ui: &mut Ui<'_>,
    props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let expanded = prop_bool(props, "expanded");
    let tone = prop_str(props, "tone").unwrap_or("muted");
    let leading = prop_str(props, "chevron").unwrap_or("trailing") == "leading";
    let has_accessory = children.iter().any(|n| {
        matches!(n, Node::Component { component, .. } if component.contains("#CollapsibleSectionHeaderAccessory") || component.contains("Accessory"))
    });
    let (label_color, line_color) = match tone {
        "emphasized" => (t.foreground.alpha(0.8), t.foreground.alpha(0.25)),
        "accent" => (t.primary, t.primary.alpha(0.5)),
        "warning" => (t.warning_foreground, t.warning_foreground.alpha(0.25)),
        _ => (t.muted_foreground, t.border),
    };
    let label = label_of(children);
    surface(ui, Role::Button, &label, true, false, |ui| {
        ui.row()
            .w_fill()
            .h(32.0)
            .px(8.0)
            .gap(8.0)
            .rounded(6.0)
            .items_center()
            .text_color(label_color)
            .children(|ui| {
                if leading {
                    chevron(ui, cx, expanded, label_color);
                }
                text(ui, &label, 12.0, label_color);
                // `flex-1` rule; Web marks it `invisible` (space kept,
                // paint dropped) when an accessory is present.
                let rule = ui.column().w_fill().h(1.0);
                if has_accessory {
                    drop(rule);
                } else {
                    drop(rule.bg(line_color));
                }
                for child in children {
                    if !matches!(child, Node::Text { .. }) {
                        render_node(ui, child, cx, false);
                    }
                }
                if !leading {
                    chevron(ui, cx, expanded, label_color);
                }
            });
    });
}
