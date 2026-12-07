//! CPUI ports of `src/components/ui/part02/kbd.tsx` `Kbd`/`KbdGroup`
//! (issue #935).
//!
//! Spec source: `kbd.tsx` — `pointer-events-none inline-flex h-5
//! min-w-5 select-none items-center justify-center gap-1 rounded px-1
//! font-medium font-sans text-muted-foreground text-xs` (20px box,
//! 4px radius, 12px font, 4px inline padding). `variant="default"`
//! fills `bg-foreground/[0.07]`; `"outline"` draws
//! `border border-b-2 border-foreground/15 px-1.5` — cpui borders are
//! uniform, so the 2px bottom edge is approximated as 1px (ledgered
//! diff).
//!
//! `KbdGroup` is itself a `<kbd>` element (`inline-flex gap-1`) that
//! groups sibling `Kbd`s; the port renders a plain gap row.
//!
//! Both are non-semantic elements on the Web leg — no role overlay.

use cpui::Ui;
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

fn render_kbd(ui: &mut Ui<'_>, variant: &str, children: &[Node], cx: &mut MountCx) {
    let outline = variant == "outline";
    let border = cx.tokens.foreground.alpha(0.15);
    let mut row = ui
        .row()
        .h(20.0)
        .min_w(20.0)
        .px(if outline { 6.0 } else { 4.0 })
        .gap(4.0)
        .rounded(4.0)
        .items_center()
        .justify_center()
        .text_size(12.0)
        .text_color(cx.tokens.muted_foreground);
    if outline {
        row = row.border(1.0, border);
    } else {
        row = row.bg(cx.tokens.foreground.alpha(0.07));
    }
    let all_text = children.iter().all(|c| matches!(c, Node::Text { .. }));
    row.children(|ui| {
        if all_text {
            let label: String = children.iter().map(Node::text_content).collect();
            ui.text(label).font_medium();
        } else {
            for child in children {
                render_node(ui, child, cx, false);
            }
        }
    });
}

pub fn render(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let variant = props
        .get("variant")
        .and_then(Value::as_str)
        .unwrap_or("default");
    render_kbd(ui, variant, children, cx);
}

/// `KbdGroup` — `inline-flex items-center gap-1` on a `<kbd>` element.
pub fn render_group(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    ui.row().gap(4.0).items_center().children(|ui| {
        for child in children {
            render_node(ui, child, cx, false);
        }
    });
}
