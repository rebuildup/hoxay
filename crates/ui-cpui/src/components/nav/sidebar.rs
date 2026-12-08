//! CPUI port of `src/components/ui/layout/sidebar.tsx` + `sidebarState.ts`
//! (issue #935) — the static-layout subset.
//!
//! Spec source: `SidebarProvider` = `flex min-h-svh w-full` wrapper +
//! open-state context (`defaultOpen`, desktop `open`); `Sidebar` =
//! `w-(--sidebar-width)`=256px `bg-sidebar` column (collapsible="none"
//! path; offcanvas/icon expanded collapse to the same box, collapsed
//! → 0/64px); `SidebarHeader/Footer/Content/Group/Menu/MenuItem` =
//! flex columns with `--sidebar-content-inset`=8px padding;
//! `SidebarMenuButton` = `h-8 gap-2 px-2.5 py-1.5 rounded-lg
//! text-sm font-medium text-sidebar-muted-foreground/80`, active →
//! `bg-sidebar-row-selected` + foreground; `SidebarMenuSub` =
//! `mx-3.5 border-l px-2.5 py-0.5` (hairline approximated by a 1px
//! div, margins by padding — no margin API); `SidebarInset` =
//! `flex-1 bg-background` main region.
//!
//! Not ported (recorded diffs): `SidebarRail` drag-resize,
//! `SidebarTrigger`, mobile `Sheet` path (`isMobile` always false in
//! the static mount), `surface-grain` texture, tooltip-on-collapsed,
//! localStorage persistence, and `resolveSidebarState`'s mobile
//! branch — `MountCx.sidebar_open` carries `defaultOpen`.

use cpui::accesskit::Role;
use cpui::{Sizing, Ui};
use serde_json::Value;

use super::overlay::{label_of, prop_bool, prop_str, surface};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const SIDEBAR_WIDTH: f32 = 256.0; // --sidebar-width: 16rem
const SIDEBAR_WIDTH_ICON: f32 = 64.0; // --sidebar-width-icon 3rem + spacing(4)

fn passthrough(ui: &mut Ui<'_>, children: &[Node], cx: &mut MountCx) {
    for child in children {
        render_node(ui, child, cx, false);
    }
}

/// `SidebarProvider` — row wrapper carrying open state.
pub fn render_sidebar_provider(
    ui: &mut Ui<'_>,
    props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let open = if props.get("defaultOpen").is_some() {
        prop_bool(props, "defaultOpen")
    } else {
        true
    };
    let prev = cx.sidebar_open.replace(open);
    ui.row()
        .w_fill()
        .min_h(900.0)
        .children(|ui| passthrough(ui, children, cx));
    cx.sidebar_open = prev;
}

/// `Sidebar` — `w-64` sidebar surface column.
pub fn render_sidebar(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let collapsible = prop_str(props, "collapsible").unwrap_or("offcanvas");
    let variant = prop_str(props, "variant").unwrap_or("sidebar");
    let open = cx.sidebar_open.unwrap_or(true);
    let (w, visible) = match collapsible {
        "none" => (SIDEBAR_WIDTH, true),
        "icon" if !open => (SIDEBAR_WIDTH_ICON, true),
        "offcanvas" | "icon" if !open => (0.0, false),
        _ => (SIDEBAR_WIDTH, true),
    };
    if !visible {
        return;
    }
    let mut el = ui
        .column()
        .w(w)
        .h_fill()
        .bg(t.sidebar)
        .text_color(t.sidebar_foreground);
    if variant == "floating" {
        el = el.rounded(8.0).border(1.0, t.sidebar_border);
    }
    el.children(|ui| passthrough(ui, children, cx));
}

/// `SidebarHeader` — `flex flex-col gap-2 p-2`.
pub fn render_sidebar_header(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    ui.column()
        .w_fill()
        .gap(8.0)
        .p(8.0)
        .children(|ui| passthrough(ui, children, cx));
}

/// `SidebarFooter` — `px-2 py-1` column; `variant="separated"` adds a
/// hairline above (approximated by a top 1px div).
pub fn render_sidebar_footer(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let separated = prop_str(props, "variant") == Some("separated");
    ui.column()
        .w_fill()
        .gap(8.0)
        .pt(4.0)
        .pb(8.0)
        .px(8.0)
        .children(|ui| {
            if separated {
                ui.column().w_fill().h(1.0).bg(t.sidebar_border);
            }
            passthrough(ui, children, cx);
        });
}

/// `SidebarContent` — `ScrollArea hideScrollbars` viewport; the scroll
/// chrome is interaction-gated, so this is the content column.
pub fn render_sidebar_content(
    ui: &mut Ui<'_>,
    _props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    ui.column()
        .w_fill()
        .min_w(0.0)
        .children(|ui| passthrough(ui, children, cx));
}

/// `SidebarGroup` — `p-2` content-inset column.
pub fn render_sidebar_group(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    ui.column()
        .w_fill()
        .min_w(0.0)
        .p(8.0)
        .children(|ui| passthrough(ui, children, cx));
}

/// `SidebarMenu` — `flex-col gap-1` list (`role="list"` labelled by
/// concatenated descendant text, like the Web `ul`).
pub fn render_sidebar_menu(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    let label = label_of(children);
    surface(ui, Role::List, &label, true, false, |ui| {
        ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `SidebarMenuItem` — `li` (`role="listitem"`).
pub fn render_sidebar_menu_item(
    ui: &mut Ui<'_>,
    _props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let label = label_of(children);
    surface(ui, Role::ListItem, &label, true, false, |ui| {
        // `<li>` is block-level: a menu button and an optional
        // `SidebarMenuSub` stack vertically, not overlay.
        ui.column().w_fill().children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
    });
}

/// `SidebarMenuSubItem` — `li` (`role="listitem"`).
pub fn render_sidebar_menu_sub_item(
    ui: &mut Ui<'_>,
    _props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    render_sidebar_menu_item(ui, &Value::Null, children, cx);
}

/// `SidebarMenuButton` — `h-8 rounded-lg px-2.5 py-1.5 gap-2 text-sm
/// font-medium` row; `isActive` selects the row-selected surface.
pub fn render_sidebar_menu_button(
    ui: &mut Ui<'_>,
    props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let is_active = prop_bool(props, "isActive");
    let size = prop_str(props, "size").unwrap_or("default");
    let variant = prop_str(props, "variant").unwrap_or("default");
    let label = label_of(children);
    let (h, font) = match size {
        "sm" => (28.0, 12.0),
        "lg" => (48.0, 14.0),
        "icon" => (32.0, 14.0),
        _ => (32.0, 14.0),
    };
    surface(ui, Role::Button, &label, true, false, |ui| {
        let mut el = ui.row().w_fill().h(h).items_center().gap(8.0).rounded(8.0);
        if size == "icon" {
            el = el.justify_center().p(0.0);
        } else {
            el = el.px(10.0).py(6.0);
        }
        if is_active {
            el = el.bg(t.sidebar_row_selected);
        }
        if variant == "outline" {
            el = el
                .border(1.0, t.sidebar_border)
                .bg(t.sidebar_control_surface);
        }
        el = el.text_color(if is_active {
            t.sidebar_foreground
        } else {
            t.sidebar_muted_foreground
        });
        el.children(|ui| {
            for child in children {
                match child {
                    Node::Text { text } => {
                        drop(ui.text(text.clone()).text_size(font));
                    }
                    _ => render_node(ui, child, cx, false),
                }
            }
        });
    });
}

/// `SidebarMenuSub` — `mx-3.5 border-l px-2.5 py-0.5` nested list
/// (`role="list"`); margins → padding approximation, hairline via 1px
/// div.
pub fn render_sidebar_menu_sub(
    ui: &mut Ui<'_>,
    _props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let label = label_of(children);
    // `mx-3.5` (14px) + `translate-x-px` (+1px visual shift included in
    // getBoundingClientRect) → effective 15px left / 13px right inset.
    ui.column().w_fill().pl(15.0).pr(13.0).children(|ui| {
        surface(ui, Role::List, &label, true, false, |ui| {
            ui.row().w_fill().children(|ui| {
                ui.column().w(1.0).h_fill().bg(t.sidebar_border);
                ui.column()
                    .w_fill()
                    .pl(10.0)
                    .pr(10.0)
                    .py(2.0)
                    .gap(4.0)
                    .children(|ui| {
                        for child in children {
                            render_node(ui, child, cx, false);
                        }
                    });
            });
        });
    });
}

/// `SidebarMenuSubButton` — `h-7 px-2 gap-2 rounded-lg text-sm`
/// link-style row.
pub fn render_sidebar_menu_sub_button(
    ui: &mut Ui<'_>,
    props: &Value,
    children: &[Node],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let is_active = prop_bool(props, "isActive");
    let size = prop_str(props, "size").unwrap_or("md");
    let label = label_of(children);
    let font = if size == "sm" { 12.0 } else { 14.0 };
    surface(ui, Role::Link, &label, true, false, |ui| {
        let mut el = ui
            .row()
            .w_fill()
            .h(28.0)
            .items_center()
            .gap(8.0)
            .px(8.0)
            .rounded(8.0)
            .text_color(t.sidebar_foreground);
        if is_active {
            el = el.bg(t.sidebar_row_selected);
        }
        el.children(|ui| {
            for child in children {
                match child {
                    Node::Text { text } => {
                        drop(ui.text(text.clone()).text_size(font));
                    }
                    _ => render_node(ui, child, cx, false),
                }
            }
        });
    });
}

/// `SidebarInset` — `flex-1 bg-background` main region.
pub fn render_sidebar_inset(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    ui.column()
        .w(Sizing::FILL)
        .h_fill()
        .bg(cx.tokens.background)
        .children(|ui| passthrough(ui, children, cx));
}

/// `SidebarInput` — `Input unstyled`: `h-auto p-0 text-sm` row sized
/// to the `text-sm` line box; accessible name from `placeholder`.
pub fn render_sidebar_input(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let placeholder = prop_str(props, "placeholder").unwrap_or("").to_string();
    // Web leg: an explicit `aria-label` wins the accessible name over
    // the placeholder-derived label.
    let label = prop_str(props, "aria-label")
        .or_else(|| prop_str(props, "ariaLabel"))
        .unwrap_or(placeholder.as_str())
        .to_string();
    surface(ui, Role::TextInput, &label, true, false, |ui| {
        ui.row()
            .w_fill()
            .h(21.0)
            .items_center()
            .text_color(t.sidebar_foreground)
            .children(|ui| {
                drop(
                    ui.text(placeholder)
                        .text_size(14.0)
                        .text_color(t.sidebar_muted_foreground),
                );
            });
    });
}
