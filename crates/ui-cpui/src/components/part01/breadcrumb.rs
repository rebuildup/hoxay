//! CPUI port of `src/components/part03/WorkspaceBreadcrumb.tsx` (issue #937).
//!
//! Spec source: `nav[aria-label]` > `ol.list-none` (`role=list`) >
//! `li` items (`role=listitem`, `aria-current="page"` on the current
//! item) + `li[aria-hidden]` separators rendering "/" in
//! `text-icon-muted`. Items are `text-sm font-medium`; the current
//! item is `text-foreground`, siblings `text-muted-foreground` —
//! carried to descendant text via `MountCx.breadcrumb_current`
//! (CSS-inheritance stand-in).
//!
//! `WorkspaceBreadcrumbText` truncates (`min-w-0 truncate`) — CPUI
//! has no text truncation, recorded diff.

use cpui::accesskit::Role;
use cpui::Ui;
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

use super::overlay::{label_of, prop_bool, prop_str, surface, text};

/// `text_content` plus prop-carried strings — `MiddleTruncate` keeps
/// its value in `props.value`, which the generic walker cannot see.
fn content_of(children: &[Node]) -> String {
    children
        .iter()
        .map(|n| match n {
            Node::Component {
                component,
                props,
                children,
            } => {
                if component.ends_with("#MiddleTruncate") {
                    props
                        .as_ref()
                        .and_then(|p| p.get("value"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string()
                } else {
                    content_of(children)
                }
            }
            _ => n.text_content(),
        })
        .collect()
}

/// `WorkspaceBreadcrumb` — `<nav aria-label>` landmark wrapping the
/// `ol` (`role=list`, `gap-2 sm:gap-3` → 12px at the 1440px story
/// viewport).
pub fn render(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let aria = prop_str(props, "ariaLabel").unwrap_or("").to_string();
    // The Web `ol`'s accessible name is its textContent — items and
    // "/" separators concatenated with no separator whitespace.
    let list_label: String = children
        .iter()
        .map(|c| match c {
            Node::Component {
                component,
                children,
                ..
            } if component.ends_with("#WorkspaceBreadcrumbSeparator") => {
                if children.is_empty() {
                    "/".to_string()
                } else {
                    content_of(children)
                }
            }
            Node::Component { children, .. } => content_of(children),
            _ => c.text_content(),
        })
        .collect();
    surface(ui, Role::Navigation, &aria, true, false, |ui| {
        // `<ol>` → `role=list`; the Web observer labels it with the
        // list's textContent.
        surface(ui, Role::List, &list_label, true, false, |ui| {
            ui.row()
                .w_fill()
                .min_w(0.0)
                .gap(12.0)
                .items_center()
                .children(|ui| {
                    for child in children {
                        render_node(ui, child, cx, false);
                    }
                });
        });
    });
}

/// `WorkspaceBreadcrumbItem` — `li` (`role=listitem`); `current` sets
/// `aria-current="page"` on Web and switches the item text to
/// `text-foreground` (siblings stay `text-muted-foreground`).
pub fn render_item(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let current = prop_bool(props, "current");
    let label = content_of(children);
    let prev = cx.breadcrumb_current.replace(current);
    surface(ui, Role::ListItem, &label, false, false, |ui| {
        ui.row().min_w(0.0).items_center().children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
    cx.breadcrumb_current = prev;
}

/// `WorkspaceBreadcrumbText` — `span` truncate, `text-sm
/// font-medium`; color follows the enclosing item's `current` flag
/// (`text-foreground` vs `text-muted-foreground`).
pub fn render_text(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = content_of(children);
    let color = if cx.breadcrumb_current.unwrap_or(false) {
        cx.tokens.foreground
    } else {
        cx.tokens.muted_foreground
    };
    // `supports-[text-box:trim-both_cap_alphabetic]:py-1.5` — Chrome
    // trims the line box to cap+alphabetic (~10px at text-sm) then adds
    // 12px vertical padding → ~21.9px row. CPUI has neither trim nor
    // the box, so padding the full 20px line box by ~1px lands within
    // tolerance of the trimmed height (recorded diff).
    ui.row().min_w(0.0).py(1.0).children(|ui| {
        text(ui, &label, 14.0, color);
    });
}

/// `WorkspaceBreadcrumbSeparator` — `li` rendering "/" in
/// `text-icon-muted`. Web marks it `aria-hidden` but the observer
/// still pairs its implicit `listitem` role with the "/" text, so
/// the surface carries that label to keep the node multiset equal.
pub fn render_separator(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let sep = if children.is_empty() {
        "/".to_string()
    } else {
        label_of(children)
    };
    surface(ui, Role::ListItem, &sep, false, false, |ui| {
        ui.row().items_center().children(|ui| {
            text(ui, &sep, 14.0, cx.tokens.icon_muted);
        });
    });
}
