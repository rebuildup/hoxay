//! CPUI port of the command-palette story fixture (issue #939,
//! capability `ui.command-palette`).
//!
//! `CommandMenuFixture` (`src/shell/overlays/CommandMenu.tsx`) renders the real
//! palette chrome — `CommandDialogPopup` + `CommandInput` +
//! `GROUP_ORDER`-agnostic prop-driven `CommandGroup`/`CommandItem`
//! rows + conditional footer Kbd hints — bypassing bridge state,
//! query filtering (`label`/`keywords` includes-match) and action
//! dispatch. The port synthesizes the same element tree and delegates
//! to the shared `command`/`menu`/`kbd` renders, mirroring
//! `goto_picker.rs`.
//!
//! Fixture-internal nodes:
//!
//! - `PaletteItemBody` — lucide icon + `flex-1 truncate` label +
//!   optional drill-in `ChevronRight` (`size-3.5 muted/60`) +
//!   `CommandShortcut` hint. `children` are text nodes replicating
//!   the Web `textContent` order (label, shortcut) so the parent
//!   option's accessible label matches; rendering reads `props`.
//! - `PaletteGlyph`/`PaletteFooterHint` — alias the goto-picker
//!   glyph/hint renders (same lucide-class approximation bucket).
//!
//! Recorded approximations: lucide→`IconName` glyph mapping
//! (e.g. `Columns2`→`Compare`, `Gauge`→`Zap`, `Bot`→`Cpu`,
//! `Plug`→`Usb`), footer `gap-x-3`→8px rung, footer Kbd
//! color/font overrides→default Kbd metrics, label truncation not
//! expressible, `ms-auto` shortcut→right-aligned cluster.

use cpui::accesskit::Role;
use cpui::{IconName, Place, Rect, Ui};
use serde_json::{json, Value};

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

use super::overlay::{self, hidden, prop_str, surface};
use super::{command, goto_picker};

const COMMAND: &str = "src/components/ui/overlays/command.tsx";
const KBD: &str = "src/components/ui/fields/kbd.tsx";
const MENU: &str = "src/shell/overlays/CommandMenu.tsx";

const SEARCH_PLACEHOLDER: &str = "Type a command or search workspaces…";
const PLACEHOLDER: &str = SEARCH_PLACEHOLDER;

fn comp(name_path: &str, name: &str, props: Option<Value>, children: Vec<Node>) -> Node {
    Node::Component {
        component: format!("{name_path}#{name}"),
        props,
        children,
    }
}

fn text(s: &str) -> Node {
    Node::Text {
        text: s.to_string(),
    }
}

/// lucide fixture icon key → `IconName` approximation.
fn icon_name(key: &str) -> IconName {
    match key {
        "square-pen" => IconName::Edit,
        "panel-left" => IconName::Sidebar,
        "settings" => IconName::Settings,
        "square-terminal" => IconName::Terminal,
        "folder-git" => IconName::FileGit,
        "folder-kanban" => IconName::Table,
        "square-play" => IconName::PlaySquare,
        "history" => IconName::History,
        "git-branch" => IconName::GitBranch,
        "calendar-clock" => IconName::Calendar,
        "messages-square" => IconName::MessageSquare,
        "gauge" => IconName::Zap,
        "package" => IconName::Package,
        "arrow-left-right" => IconName::ArrowLeftRight,
        "bot" => IconName::Cpu,
        "sparkles" => IconName::Sparkle,
        "key-round" => IconName::Key,
        "server" => IconName::Server,
        "plug" => IconName::Usb,
        "square-plus" => IconName::PlusCircle,
        "columns2" => IconName::Compare,
        "maximize-2" => IconName::WindowMaximize,
        "chevron-left" => IconName::ChevronLeft,
        "chevron-right" => IconName::ChevronRight,
        "chevron-up" => IconName::ChevronUp,
        "chevron-down" => IconName::ChevronDown,
        "arrow-left" => IconName::ArrowLeft,
        "arrow-right" => IconName::ArrowRight,
        "arrow-up" => IconName::ArrowUp,
        "arrow-down" => IconName::ArrowDown,
        "monitor" => IconName::Monitor,
        "moon" => IconName::Moon,
        "sun" => IconName::Sun,
        _ => IconName::Sparkle,
    }
}

/// `CommandItem` node — option label = body text concat (label +
/// shortcut, matching Web `textContent`; drill-in chevron is svg).
fn item_node(item: &Value) -> Node {
    let label = item.get("label").and_then(Value::as_str).unwrap_or("");
    let shortcut = item.get("shortcut").and_then(Value::as_str).unwrap_or("");
    comp(
        COMMAND,
        "CommandItem",
        Some(json!({ "value": item.get("id").and_then(Value::as_str).unwrap_or("") })),
        vec![comp(
            MENU,
            "PaletteItemBody",
            Some(item.clone()),
            vec![text(label), text(shortcut)],
        )],
    )
}

fn kbd_text(label: &str) -> Node {
    comp(
        KBD,
        "Kbd",
        Some(json!({ "variant": "outline" })),
        vec![text(label)],
    )
}

fn kbd_glyph(icon: &str) -> Node {
    comp(
        MENU,
        "PaletteGlyph",
        Some(json!({ "icon": icon, "size": 12.0 })),
        vec![],
    )
}

fn footer_hint(label: &str) -> Node {
    comp(
        MENU,
        "PaletteFooterHint",
        Some(json!({ "text": label })),
        vec![],
    )
}

fn kbd_group(kbds: Vec<Node>, label: &str) -> Node {
    let mut children = kbds;
    children.push(footer_hint(label));
    comp(KBD, "KbdGroup", None, children)
}

/// `CommandFooter` — selection hints (Navigate/Select) render only
/// when the result list is non-empty; Esc Close always shows.
fn footer_node(has_groups: bool) -> Node {
    let mut groups = Vec::new();
    if has_groups {
        groups.push(kbd_group(
            vec![kbd_glyph("arrow-up"), kbd_glyph("arrow-down")],
            "Navigate",
        ));
        groups.push(kbd_group(vec![kbd_text("Enter")], "Select"));
    }
    groups.push(kbd_group(vec![kbd_text("Esc")], "Close"));
    comp(
        COMMAND,
        "CommandFooter",
        None,
        vec![Node::Layout {
            layout: "row".to_string(),
            gap: Some("sm".to_string()), // gap-x-3=12px → closest rung
            align: None,
            children: groups,
        }],
    )
}

fn group_node(group: &Value) -> Node {
    let name = group.get("name").and_then(Value::as_str).unwrap_or("");
    let mut children = vec![comp(COMMAND, "CommandGroupLabel", None, vec![text(name)])];
    if let Some(items) = group.get("items").and_then(Value::as_array) {
        children.extend(items.iter().map(item_node));
    }
    comp(COMMAND, "CommandGroup", None, children)
}

/// `CommandList` body — `role="listbox"` column `p-2`, groups
/// separated by the `[[role=group]+&]:mt-1.5` 6px gap, and the
/// `No results found.` paragraph when the filter is empty.
fn render_list_body(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let t = cx.tokens;
    let groups: Vec<Value> = props
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let list_children: Vec<Node> = if groups.is_empty() {
        vec![text("No results found.")]
    } else {
        groups.iter().map(group_node).collect()
    };
    let list_label = overlay::label_of(&list_children);
    overlay::surface(
        ui,
        cpui::accesskit::Role::ListBox,
        &list_label,
        true,
        false,
        |ui| {
            ui.column().w_fill().p(8.0).children(|ui| {
                if groups.is_empty() {
                    ui.column()
                        .w_fill()
                        .px(12.0)
                        .py(24.0)
                        .items_center()
                        .children(|ui| {
                            overlay::text(ui, "No results found.", 12.0, t.muted_foreground);
                        });
                    return;
                }
                for (i, group) in groups.iter().enumerate() {
                    if i > 0 {
                        ui.column().h(6.0); // `[[role=group]+&]:mt-1.5`
                    }
                    render_node(ui, &group_node(group), cx, false);
                }
            });
        },
    );
}

/// `CommandMenuFixture` — popup + input + list + footer composed
/// from props, mirroring the Web fixture's element tree.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let popup = comp(
        COMMAND,
        "CommandDialogPopup",
        Some(json!({ "ariaLabel": "Command palette" })),
        vec![comp(MENU, "PaletteBody", Some(props.clone()), vec![])],
    );
    render_node(ui, &popup, cx, true);
}

/// Body inside `CommandDialogPopup`: `CommandInput` + listbox +
/// `CommandFooter` (the `Command`/`CommandPanel`/`div.relative`
/// wrappers are structural-only on the Web leg).
pub fn render_body(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let has_groups = props
        .get("groups")
        .and_then(Value::as_array)
        .map(|g| !g.is_empty())
        .unwrap_or(false);
    ui.column().w_fill().children(|ui| {
        render_node(
            ui,
            &comp(
                COMMAND,
                "CommandInput",
                Some(json!({ "placeholder": SEARCH_PLACEHOLDER })),
                vec![],
            ),
            cx,
            false,
        );
        render_list_body(ui, props, cx);
        render_node(ui, &footer_node(has_groups), cx, false);
    });
}

/// `PaletteItemBody` — lucide icon + `flex-1` label + optional
/// drill-in chevron + `CommandShortcut` hint. `props` is the fixture
/// item; `children` are text nodes kept only for the parent option's
/// accessible label (label + shortcut concat).
pub fn render_item_body(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let label = prop_str(props, "label").unwrap_or("");
    let shortcut = prop_str(props, "shortcut").unwrap_or("");
    let drill_in = props
        .get("drillIn")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let icon_key = prop_str(props, "icon").unwrap_or("");
    let has_icon = !icon_key.is_empty();
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(cx.component_index);

    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
        if has_icon {
            let name = icon_name(icon_key);
            let color = t.muted_foreground;
            cx.assets_icon += 1;
            ui.canvas(16.0, 16.0).paint(move |p| {
                if !suppressed {
                    p.icon(name, Rect::new(1.0, 1.0, 14.0, 14.0), color);
                }
            });
        }
        // `min-w-0 flex-1 truncate` label — `w_fill` absorbs the row's
        // free space so the trailing cluster lands at the right edge.
        // `min-h-5` keeps the `text-sm` 20px line box so the option
        // row lands on the Web `py-1.5` + 20px = 32px height.
        ui.column().w_fill().min_w(0.0).min_h(20.0).children(|ui| {
            overlay::text(ui, label, 14.0, t.foreground);
        });
        if drill_in {
            // `ChevronRightIcon size-3.5 text-muted-foreground/60`.
            let color = t.muted_foreground.alpha(0.6);
            cx.assets_icon += 1;
            ui.canvas(14.0, 14.0).paint(move |p| {
                if !suppressed {
                    p.icon(
                        IconName::ChevronRight,
                        Rect::new(1.0, 1.0, 12.0, 12.0),
                        color,
                    );
                }
            });
        }
        if !shortcut.is_empty() {
            // `CommandShortcut` ≈ `render_shortcut`: `ms-auto
            // font-medium text-secondary-label text-xs tracking-widest`
            // (medium/tracking approximated away, ledgered).
            let color = t.muted_foreground;
            overlay::text(ui, shortcut, 12.0, color);
        }
    });
}

/// `PaletteGlyph` — delegates to the goto-picker glyph render
/// (lucide-class `IconName` approximation, `assets_icon` bucket).
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    goto_picker::render_glyph(ui, props, children, cx);
}

/// `PaletteFooterHint` — delegates to the goto-picker footer-hint
/// render (`font-medium text-sm text-muted-foreground`).
pub fn render_footer_hint(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    goto_picker::render_footer_hint(ui, props, children, cx);
}

// ---------------------------------------------------------------------------
// `CommandMenu` (empty-store slice) — the real palette with no seeded
// bridge/route/sidebar stores: only the static Actions + Appearance
// groups and the full footer hints render (issue #939).
// ---------------------------------------------------------------------------

struct PaletteItem {
    label: &'static str,
    /// Text appended to the option's content-derived label (the
    /// `CommandShortcut` kbd text).
    shortcut: Option<&'static str>,
    icon: IconName,
    /// `drillIn` — trailing `ChevronRight size-3.5`.
    drill_in: bool,
}

const ACTIONS: &[PaletteItem] = &[
    PaletteItem {
        label: "New workspace",
        shortcut: None,
        icon: IconName::PenTool,
        drill_in: false,
    },
    PaletteItem {
        label: "Toggle sidebar",
        // `isMacPlatform() ? "⌘B" : undefined` — the story runner is
        // macOS-only today; the Windows leg is a recorded diff.
        shortcut: Some("⌘B"),
        icon: IconName::Sidebar,
        drill_in: false,
    },
    PaletteItem {
        label: "Open settings",
        shortcut: None,
        icon: IconName::Settings,
        drill_in: false,
    },
    PaletteItem {
        label: "Go to workspace, tab or pane…",
        shortcut: None,
        icon: IconName::Terminal,
        drill_in: true,
    },
];

const APPEARANCE: &[PaletteItem] = &[
    PaletteItem {
        label: "Appearance: Dark",
        shortcut: None,
        icon: IconName::Moon,
        drill_in: false,
    },
    PaletteItem {
        label: "Appearance: Light",
        shortcut: None,
        icon: IconName::Sun,
        drill_in: false,
    },
    PaletteItem {
        label: "Appearance: System",
        shortcut: None,
        icon: IconName::Sun,
        drill_in: false,
    },
];

/// `CommandMenu` — renders only when `open`; emits the empty-store
/// palette (Actions + Appearance groups, no Workspaces/Machines).
/// The closed `<GotoDialog>` sibling renders nothing on both legs.
pub fn render(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let open = props.get("open").and_then(Value::as_bool).unwrap_or(false);
    if !open {
        return;
    }
    let t = cx.tokens;
    ui.overlay(Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            let alpha = if cx.dark { 0.64 } else { 0.60 };
            ui.column().w_fill().h_fill().bg(t.background.alpha(alpha));
            ui.column()
                .w_fill()
                .h_fill()
                .items_center()
                .pt(90.0)
                .children(|ui| {
                    surface(ui, Role::Dialog, "Command palette", false, false, |ui| {
                        ui.column()
                            .w(576.0)
                            .max_h(420.0)
                            .rounded(16.0)
                            .border(1.0, t.border)
                            .bg(t.popover)
                            .children(|ui| {
                                ui.stack().w_fill().children(|ui| {
                                    ui.column().w_fill().children(|ui| {
                                        let input_props =
                                            serde_json::json!({ "placeholder": PLACEHOLDER });
                                        command::render_input(ui, &input_props, &[], cx);
                                        list_body(ui, cx);
                                        footer(ui, cx);
                                    });
                                    hidden(ui, Role::TextInput, "");
                                });
                            });
                    });
                });
        });
    });
}

/// `CommandPanel > CommandList` — `role="listbox"` (`not-empty:p-2`)
/// holding the `Actions` and `Appearance` `CommandGroup`s. The
/// content-derived listbox label is the concatenated item text
/// (truncated at 120 chars like the Web `labelOf`).
fn list_body(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let list_label = listbox_label();
    surface(ui, Role::ListBox, &list_label, true, false, |ui| {
        ui.column().w_fill().p(8.0).children(|ui| {
            group(ui, cx, "Actions", ACTIONS);
            // `[[role=group]+&]:mt-1.5` — 6px gap between sibling
            // groups (outside the group surface, like CSS margin).
            ui.column().h(6.0);
            group(ui, cx, "Appearance", APPEARANCE);
        });
    });
}

fn listbox_label() -> String {
    // The listbox's textContent includes each `CommandGroupLabel`, so
    // group names interleave with their items (Web `labelOf` caps at
    // 120 chars).
    let mut s = String::new();
    for (name, items) in [("Actions", ACTIONS), ("Appearance", APPEARANCE)] {
        s.push_str(name);
        for item in items {
            s.push_str(item.label);
            if let Some(sc) = item.shortcut {
                s.push_str(sc);
            }
        }
    }
    s.chars().take(120).collect()
}

/// `CommandGroup` — `role="group"` labelled by `CommandGroupLabel`,
/// label row `px-2 py-1.5 text-xs text-muted-foreground`.
fn group(ui: &mut Ui<'_>, cx: &mut MountCx, name: &str, items: &[PaletteItem]) {
    surface(ui, Role::Group, name, true, false, |ui| {
        ui.column().w_fill().children(|ui| {
            ui.column().w_fill().px(8.0).py(6.0).children(|ui| {
                // GROUP_LABEL_CLASS_NAME — `font-medium text-xs
                // text-muted-foreground`; the 16px line box matches
                // Tailwind `text-xs` (12/16) → 28px label row.
                ui.row().h(16.0).items_center().children(|ui| {
                    drop(
                        ui.text(name.to_string())
                            .text_size(12.0)
                            .text_color(cx.tokens.muted_foreground)
                            .font_medium(),
                    );
                });
            });
            for item in items {
                palette_item(ui, cx, item);
            }
        });
    });
}

/// `CommandItem` — `role="option"` row: 16px muted icon, truncating
/// label, optional `ChevronRight size-3.5` drill-in affordance and
/// `CommandShortcut` (`ms-auto text-xs` secondary-label kbd text).
fn palette_item(ui: &mut Ui<'_>, cx: &mut MountCx, item: &PaletteItem) {
    let t = cx.tokens;
    let mut label = item.label.to_string();
    if let Some(sc) = item.shortcut {
        label.push_str(sc);
    }
    surface(ui, Role::ListBoxOption, &label, true, false, |ui| {
        ui.row()
            .min_h(28.0)
            .w_fill()
            .px(8.0)
            .py(6.0)
            .gap(8.0)
            .rounded(4.0)
            .items_center()
            .children(|ui| {
                icon(ui, cx, item.icon, 16.0, t.muted_foreground);
                // `min-w-0 flex-1 truncate` label — w_fill pushes the
                // trailing affordances to the row end. The fixed 20px
                // line box matches Tailwind `text-sm` (14/20) so the
                // option lands on the Web's 32px row height.
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .h(20.0)
                    .items_center()
                    .children(|ui| {
                        overlay::text(ui, item.label, 14.0, t.foreground);
                    });
                if item.drill_in {
                    icon(
                        ui,
                        cx,
                        IconName::ChevronRight,
                        14.0,
                        t.muted_foreground.alpha(0.6),
                    );
                }
                if let Some(sc) = item.shortcut {
                    // CommandShortcut — `font-medium text-xs
                    // text-secondary-label` (≈ muted-foreground).
                    drop(
                        ui.text(sc.to_string())
                            .text_size(12.0)
                            .text_color(t.muted_foreground)
                            .font_medium(),
                    );
                }
            });
    });
}

/// `CommandFooter` — same chrome as `goto_dialog.rs`; kbds use
/// `variant="outline"` (border key cap) per CommandMenu's JSX.
fn footer(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().children(|ui| {
        ui.column().w_fill().h(1.0).bg(t.border);
        ui.row()
            .w_fill()
            .bg(t.foreground.alpha(0.025))
            .px(16.0)
            .py(10.0)
            .gap(8.0)
            .items_center()
            .children(|ui| {
                kbd_row(ui, |ui| {
                    arrow_kbd(ui, cx, IconName::ArrowUp);
                    arrow_kbd(ui, cx, IconName::ArrowDown);
                    group_label(ui, cx, "Navigate");
                });
                kbd_row(ui, |ui| {
                    text_kbd(ui, cx, "Enter");
                    group_label(ui, cx, "Select");
                });
                kbd_row(ui, |ui| {
                    text_kbd(ui, cx, "Esc");
                    group_label(ui, cx, "Close");
                });
            });
    });
}

/// `KbdGroup` — `inline-flex items-center gap-1`.
fn kbd_row(ui: &mut Ui<'_>, f: impl FnOnce(&mut Ui<'_>)) {
    ui.row().gap(4.0).items_center().children(f);
}

fn group_label(ui: &mut Ui<'_>, cx: &mut MountCx, s: &str) {
    overlay::text(ui, s, 14.0, cx.tokens.muted_foreground);
}

/// `<Kbd variant="outline">` chrome — `h-5 min-w-5 rounded border
/// border-b-2 border-foreground/15 px-1.5`, 12px medium muted content.
/// The Web bottom edge is 2px; CPUI borders are uniform so a 1px
/// border is the recorded approximation.
fn kbd_box(ui: &mut Ui<'_>, cx: &mut MountCx, f: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .h(20.0)
        .min_w(20.0)
        .px(6.0)
        .gap(4.0)
        .rounded(4.0)
        .items_center()
        .justify_center()
        .border(1.0, cx.tokens.foreground.alpha(0.15))
        .children(f);
}

fn arrow_kbd(ui: &mut Ui<'_>, cx: &mut MountCx, icon: IconName) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    kbd_box(ui, cx, |ui| {
        ui.canvas(12.0, 12.0).paint(move |p| {
            if suppressed {
                return;
            }
            p.icon(icon, Rect::new(0.0, 0.0, 12.0, 12.0), color);
        });
    });
}

fn text_kbd(ui: &mut Ui<'_>, cx: &mut MountCx, s: &str) {
    let color = cx.tokens.muted_foreground;
    kbd_box(ui, cx, |ui| {
        drop(
            ui.text(s.to_string())
                .text_size(12.0)
                .text_color(color)
                .font_medium(),
        );
    });
}

/// Lucide `size-N` icon on a `N×N` canvas, 1px inset like the other
/// ports' 16px glyphs.
fn icon(ui: &mut Ui<'_>, cx: &mut MountCx, name: IconName, size: f32, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    let inset = if size >= 16.0 { 1.0 } else { 0.0 };
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(
            name,
            Rect::new(inset + idx, inset, size - inset * 2.0, size - inset * 2.0),
            color,
        );
    });
}
