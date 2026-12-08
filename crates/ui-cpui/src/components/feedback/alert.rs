//! CPUI port of `src/components/ui/feedback/alert.tsx` (issue #913).
//!
//! Spec source: `alertVariants` cva — `relative rounded-xl border
//! px-3.5 py-3 text-card-foreground text-sm`, inner `flex gap-2
//! items-center`, content `flex min-w-0 flex-1 flex-col gap-0.5`,
//! `AlertTitle` font-medium, `AlertDescription`
//! `text-muted-foreground`, `AlertAction` `flex gap-1`.
//!
//! The T3 component splits children by slot (title/description/action/
//! icon); the manifest expresses the same slots as component refs, so
//! [`render_alert`] classifies children by ref before mounting. A
//! full-size canvas overlay carries `Role::Alert` for the a11y tree.

use cpui::accesskit::Role;
use cpui::{Sizing, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::{Tokens, RADIUS_XL};

const SLOT_REFS: [(&str, &str); 3] = [
    ("src/components/ui/feedback/alert.tsx#AlertTitle", "title"),
    ("src/components/ui/feedback/alert.tsx#AlertDescription", "desc"),
    ("src/components/ui/feedback/alert.tsx#AlertAction", "action"),
];

fn slot_of(node: &Node) -> Option<&'static str> {
    let r = node.component_ref()?;
    SLOT_REFS.iter().find(|(k, _)| *k == r).map(|(_, v)| *v)
}

#[derive(Clone, Copy)]
struct AlertLook {
    bg: Option<cpui::Color>,
    border: cpui::Color,
    fg: cpui::Color,
    desc_fg: cpui::Color,
}

fn variant_look(variant: &str, t: &Tokens, dark: bool) -> AlertLook {
    use cpui::Color;
    let alpha = |c: Color, a: f32| c.alpha(a);
    match variant {
        "info" => AlertLook {
            bg: Some(alpha(t.info, 0.04)),
            border: alpha(t.info, 0.32),
            fg: t.foreground,
            desc_fg: t.muted_foreground,
        },
        "success" => AlertLook {
            bg: Some(alpha(t.success, 0.04)),
            border: alpha(t.success, 0.32),
            fg: t.foreground,
            desc_fg: t.muted_foreground,
        },
        "warning" => AlertLook {
            bg: Some(t.warning_surface),
            border: alpha(t.warning, 0.32),
            fg: t.warning_foreground,
            desc_fg: alpha(t.warning_foreground, 0.8),
        },
        "error" => AlertLook {
            bg: Some(t.destructive_surface),
            border: alpha(t.destructive, 0.32),
            fg: t.destructive_foreground,
            desc_fg: alpha(t.destructive_foreground, 0.8),
        },
        // "default" (and "sidebar"/"glass" unmapped): transparent bg,
        // dark:bg-input/32, muted description.
        _ => AlertLook {
            bg: if dark {
                Some(t.input.alpha(0.32))
            } else {
                None
            },
            border: t.border,
            fg: t.foreground,
            desc_fg: t.muted_foreground,
        },
    }
}

pub fn render_alert(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let variant = props
        .get("variant")
        .and_then(Value::as_str)
        .unwrap_or("default");
    let look = variant_look(variant, &cx.tokens, cx.dark);

    let mut title = String::new();
    let mut desc = String::new();
    let mut action: Vec<&Node> = Vec::new();
    let mut icon: Vec<&Node> = Vec::new();
    let mut loose_text = String::new();
    for child in children {
        match slot_of(child) {
            Some("title") => title.push_str(&child.text_content()),
            Some("desc") => desc.push_str(&child.text_content()),
            Some("action") => {
                if let Node::Component { children, .. } = child {
                    action.extend(children.iter());
                }
            }
            Some(_) => {}
            None => match child {
                Node::Component { .. } => icon.push(child),
                _ => loose_text.push_str(&child.text_content()),
            },
        }
    }

    // Web root is a block-level div: it fills stretch-aligned parents
    // and shrink-wraps under `items-start` — `Sizing::Fit` plus the
    // column cross-Stretch default reproduces both.
    ui.stack().children(|ui| {
        let mut box_ = ui
            .column()
            .w_fill()
            .rounded(RADIUS_XL)
            .border(1.0, look.border)
            .px(14.0)
            .py(12.0)
            .text_color(look.fg);
        if let Some(bg) = look.bg {
            box_ = box_.bg(bg);
        }
        box_.children(|ui| {
            ui.row().w_fill().gap(8.0).items_center().children(|ui| {
                if !icon.is_empty() {
                    ui.row()
                        .size(16.0, 16.0)
                        .items_center()
                        .justify_center()
                        .children(|ui| {
                            for node in &icon {
                                render_node(ui, node, cx, false);
                            }
                        });
                }
                ui.column().w_fill().gap(2.0).children(|ui| {
                    // Tailwind line boxes — cpui font metrics under-size
                    // the text-sm rung (see overlay::type_line_height).
                    let lh = super::overlay::type_line_height(14.0);
                    if !title.is_empty() {
                        ui.column().min_h(lh).justify_center().children(|ui| {
                            ui.text(title.clone()).text_size(14.0).font_medium();
                        });
                    }
                    if !desc.is_empty() {
                        ui.column().min_h(lh).justify_center().children(|ui| {
                            ui.text(desc.clone())
                                .text_size(14.0)
                                .text_color(look.desc_fg);
                        });
                    }
                    if !loose_text.is_empty() {
                        ui.column().min_h(lh).justify_center().children(|ui| {
                            ui.text(loose_text.clone()).text_size(14.0);
                        });
                    }
                });
                if !action.is_empty() {
                    ui.row().gap(4.0).items_center().children(|ui| {
                        for node in &action {
                            render_node(ui, node, cx, false);
                        }
                    });
                }
            });
        });
        // Accessible name from contents, mirroring the Web runner's
        // labelOf(textContent) so Structure/Geometry compare equal
        // (issue #914).
        let acc_name = children.iter().map(Node::text_content).collect::<String>();
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Alert)
            .aria_label(acc_name)
            .paint(|_| {});
    });
}

/// `AlertTitle`/`AlertDescription`/`AlertAction` rendered outside an
/// `Alert` parent: pass children through (they carry no own chrome).
pub fn render_slot(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    for child in children {
        render_node(ui, child, cx, false);
    }
}
