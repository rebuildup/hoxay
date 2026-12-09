//! CPUI port of the goto-picker story fixture (issue #939,
//! capability `ui.goto-picker`).
//!
//! `GotoDialogFixture` (`src/shell/overlays/GotoDialog.tsx`) renders the real
//! goto-picker chrome — `CommandDialogPopup` + `CommandInput` +
//! workspace-grouped `CommandItem` rows + `CommandFooter` Kbd hints —
//! from prop-driven groups. The port synthesizes the same element
//! tree the Web fixture emits and delegates to the shared
//! `command`/`menu`/`kbd`/`agent_status` renders, so primitive metrics
//! stay identical by construction.
//!
//! Two fixture-internal node kinds carry what plain DOM cannot
//! express as manifest nodes:
//!
//! - `GotoRowBody` — the `CommandItem` body (`rowIcon` + two-line
//!   label/meta/detail column). Its `children` are text-only nodes
//!   replicating the Web `textContent` order (label, meta, detail)
//!   so the parent option's accessible label matches; the render
//!   itself reads the structured row from `props`.
//! - `GotoGlyph` — a lucide-class glyph (`Monitor`, `Columns2`→
//!   `Compare`, `ArrowUp`, `ArrowDown`) for row icons and the footer
//!   Kbd arrows; CPUI has no lucide svg pipeline, glyphs paint via
//!   `IconName` (approximations ledgered).
//!
//! Recorded approximations: `Columns2`→`Compare`, the footer
//! `flex-wrap gap-x-3` row→`gap-8`, footer Kbd color overrides
//! (foreground-on-8%)→default Kbd metrics, `text-2xs` meta/detail→
//! 11px text without truncation, group `mt-1.5`→6px spacer, and the
//! "No matches." paragraph styling is approximated inside the
//! listbox surface.

use cpui::{IconName, Rect, Ui};
use serde_json::{json, Value};

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

use super::agent_status;
use super::overlay::{self, prop_f32, prop_str};

const COMMAND: &str = "src/components/ui/overlays/command.tsx";
const KBD: &str = "src/components/ui/fields/kbd.tsx";
const GOTO: &str = "src/shell/overlays/GotoDialog.tsx";

const SEARCH_PLACEHOLDER: &str = "Go to workspace, tab or pane — status: blocked/working/idle/done";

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

/// `detail` line per the fixture: `{detail}{" · current"}` or bare
/// `current`, empty when neither applies.
fn detail_line(row: &Value) -> String {
    let detail = row.get("detail").and_then(Value::as_str).unwrap_or("");
    let current = row.get("current").and_then(Value::as_bool).unwrap_or(false);
    if !detail.is_empty() {
        format!("{detail}{}", if current { " · current" } else { "" })
    } else if current {
        "current".to_string()
    } else {
        String::new()
    }
}

/// `CommandItem` node: option role + label comes from the body
/// node's text children (label/meta/detail concat, matching the Web
/// `textContent`).
fn item_node(row: &Value) -> Node {
    let label = row.get("label").and_then(Value::as_str).unwrap_or("");
    let meta = row.get("meta").and_then(Value::as_str).unwrap_or("");
    let detail = detail_line(row);
    comp(
        COMMAND,
        "CommandItem",
        Some(json!({ "value": row.get("id").and_then(Value::as_str).unwrap_or("") })),
        vec![comp(
            GOTO,
            "GotoRowBody",
            Some(row.clone()),
            vec![text(label), text(meta), text(&detail)],
        )],
    )
}

fn kbd_text(label: &str) -> Node {
    comp(KBD, "Kbd", None, vec![text(label)])
}

fn kbd_glyph(icon: &str) -> Node {
    comp(
        GOTO,
        "GotoGlyph",
        Some(json!({ "icon": icon, "size": 12.0 })),
        vec![],
    )
}

/// `<KbdGroup>` = kbd row (`gap-1`) of Kbd elements + trailing label
/// span. The label span renders muted/medium via `GotoFooterHint`
/// (the Web span inherits the footer's `font-medium text-sm
/// text-muted-foreground`).
fn kbd_group(kbds: Vec<Node>, label: &str) -> Node {
    let mut children = kbds;
    children.push(comp(
        GOTO,
        "GotoFooterHint",
        Some(json!({ "text": label })),
        vec![],
    ));
    comp(KBD, "KbdGroup", None, children)
}

fn footer_node() -> Node {
    // Web: `<CommandFooter>` > div.flex(min-w-0 flex-wrap items-center
    // gap-x-3 gap-y-1.5) > three KbdGroups. The wrapper is a plain
    // div — modeled as one row node (wrap not expressible).
    comp(
        COMMAND,
        "CommandFooter",
        None,
        vec![Node::Layout {
            layout: "row".to_string(),
            gap: Some("sm".to_string()), // gap-x-3=12px → closest rung
            align: None,
            children: vec![
                kbd_group(
                    vec![kbd_glyph("arrow-up"), kbd_glyph("arrow-down")],
                    "Navigate",
                ),
                kbd_group(vec![kbd_text("Enter")], "Jump"),
                kbd_group(vec![kbd_text("Esc")], "Close"),
            ],
        }],
    )
}

fn group_node(group: &Value) -> Node {
    let label = group.get("label").and_then(Value::as_str).unwrap_or("");
    let mut children = vec![comp(COMMAND, "CommandGroupLabel", None, vec![text(label)])];
    if let Some(rows) = group.get("rows").and_then(Value::as_array) {
        children.extend(rows.iter().map(item_node));
    }
    comp(COMMAND, "CommandGroup", None, children)
}

/// `CommandList` body: `role="listbox"` column `p-2`, groups
/// separated by the `[[role=group]+&]:mt-1.5` 6px gap, and the
/// `No matches.` paragraph (`px-3 py-6 text-center text-xs
/// text-muted-foreground`) when empty.
fn render_list_body(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let t = cx.tokens;
    let groups: Vec<Value> = props
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let list_children: Vec<Node> = if groups.is_empty() {
        vec![text("No matches.")]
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
                            overlay::text(ui, "No matches.", 12.0, t.muted_foreground);
                        });
                    return;
                }
                for (i, group) in groups.iter().enumerate() {
                    // `[[role=group]+&]:mt-1.5` — 6px before subsequent groups.
                    if i > 0 {
                        ui.column().h(6.0);
                    }
                    render_node(ui, &group_node(group), cx, false);
                }
            });
        },
    );
}

/// `GotoDialogFixture` — popup + input + list + footer composed from
/// props, mirroring the Web fixture's element tree.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let popup = comp(
        COMMAND,
        "CommandDialogPopup",
        Some(json!({ "ariaLabel": "Go to" })),
        vec![comp(GOTO, "GotoBody", Some(props.clone()), vec![])],
    );
    render_node(ui, &popup, cx, true);
}

/// Body inside `CommandDialogPopup`: `CommandInput` + listbox +
/// `CommandFooter` (the `Command`/`CommandPanel`/`div.relative`
/// wrappers are structural-only on the Web leg).
pub fn render_body(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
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
        render_node(ui, &footer_node(), cx, false);
    });
}

/// `GotoRowBody` — `rowIcon` + two-line label/meta/detail column.
/// `props` is the fixture row; `children` are text nodes kept only
/// for the parent option's accessible label.
pub fn render_row_body(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let t = cx.tokens;
    let kind = prop_str(props, "kind").unwrap_or("");
    let label = prop_str(props, "label").unwrap_or("");
    let meta = prop_str(props, "meta");
    let detail = detail_line(props);
    let has_detail = !detail.is_empty();

    // `ms-8` (pane) / `ms-4` (tab) on the icon wrapper — modeled as a
    // fixed-width cell with the 16px glyph right-aligned at the
    // margin offset (no margin primitive; approximation ledgered).
    let offset = match kind {
        "tab" => 16.0,
        "pane" => 32.0,
        _ => 0.0,
    };
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(cx.component_index);

    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
        ui.row()
            .w(offset + 16.0)
            .h(16.0)
            .justify_end()
            .items_center()
            .children(|ui| {
                if kind == "pane" {
                    // `AgentIdentityIcon agent status size="sm"`.
                    let identity = json!({
                        "agent": prop_str(props, "agentKind").unwrap_or(""),
                        "status": prop_str(props, "status").unwrap_or("unknown"),
                        "size": "sm",
                    });
                    agent_status::render_identity(ui, &identity, &[], cx);
                } else {
                    let name = if kind == "workspace" {
                        IconName::Monitor
                    } else {
                        IconName::Compare // Columns2 approximation
                    };
                    cx.assets_icon += 1;
                    let color = t.muted_foreground;
                    ui.canvas(16.0, 16.0).paint(move |p| {
                        if !suppressed {
                            p.icon(name, Rect::new(1.0, 1.0, 14.0, 14.0), color);
                        }
                    });
                }
            });
        // `flex min-w-0 flex-1 flex-col` text column. Two lines:
        // baseline label+meta (`gap-2`, meta `max-w-40 text-2xs
        // muted`) then detail (`text-2xs muted/70`).
        ui.column()
            .w_fill()
            .min_w(0.0)
            .min_h(if has_detail { 36.0 } else { 20.0 })
            .children(|ui| {
                ui.row().w_fill().items_baseline().gap(8.0).children(|ui| {
                    overlay::text(ui, label, 14.0, t.foreground);
                    if let Some(meta) = meta {
                        overlay::text(ui, meta, 11.0, t.muted_foreground);
                    }
                });
                if has_detail {
                    overlay::text(ui, &detail, 11.0, t.muted_foreground.alpha(0.7));
                }
            });
    });
}

/// `GotoGlyph` — lucide-class icon for the footer Kbd arrows.
/// `props.icon`: `arrow-up` | `arrow-down` | `monitor` | `columns2`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match prop_str(props, "icon").unwrap_or("") {
        "arrow-up" => IconName::ArrowUp,
        "arrow-down" => IconName::ArrowDown,
        "monitor" => IconName::Monitor,
        _ => IconName::Sparkle,
    };
    let size = prop_f32(props, "size").unwrap_or(12.0);
    let color = cx.tokens.foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(name, Rect::new(idx, 0.0, size, size), color);
    });
}

/// `GotoFooterHint` — the `<span>` label inside a `KbdGroup`
/// (`font-medium text-sm text-muted-foreground` via the footer).
pub fn render_footer_hint(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let label = prop_str(props, "text").unwrap_or("");
    drop(
        ui.text(label.to_string())
            .text_size(14.0)
            .text_color(cx.tokens.muted_foreground)
            .font_medium(),
    );
}
