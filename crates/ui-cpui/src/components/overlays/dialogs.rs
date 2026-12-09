//! CPUI ports of the product dialogs under `src/components/`
//! (issue #937): `RenameDialog`, `MachineDialog`,
//! `PaneDetailsDialog`, `PaneMessageDialog`, `PaneCopyDialog`.
//!
//! These are app-coupled components (rpc calls, effects, fetched
//! sections). The static mount reproduces the prop-driven render —
//! the same tree the Web leg paints before effects/fetches resolve.
//! RPC actions, focus management, candidate loading, fetched
//! sections and clipboard are not wired — recorded diffs. The
//! dialog frame delegates to the `ui/dialog` + `ui/input` +
//! `ui/button` ports by fabricating the equivalent manifest `Node`
//! tree; body copy uses layout/text nodes (muted/mono styling is a
//! recorded diff — manifest nodes carry no style props).

use cpui::{Sizing, Ui};
use serde_json::{json, Value};

use super::{input, switch};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const DIALOG: &str = "src/components/ui/overlays/dialog.tsx";
const INPUT: &str = "src/components/ui/fields/input.tsx";
const BUTTON: &str = "src/components/ui/actions/button.tsx";
const DETAILS: &str = "src/components/dialogs/PaneDetailsDialog.tsx";
const SURFACE: &str = "src/components/plugins/surfaceLayout.tsx";

fn comp(path: &str, name: &str, props: Option<Value>, children: Vec<Node>) -> Node {
    Node::Component {
        component: format!("{path}#{name}"),
        props,
        children,
    }
}

fn txt(s: &str) -> Node {
    Node::Text {
        text: s.to_string(),
    }
}

fn jprops(p: &[(&str, Value)]) -> Option<Value> {
    Some(Value::Object(
        p.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
    ))
}

fn str_prop<'a>(props: &'a Value, key: &str) -> Option<&'a str> {
    props.get(key).and_then(Value::as_str)
}

fn obj_prop<'a>(props: &'a Value, key: &str) -> Option<&'a Value> {
    props.get(key).filter(|v| v.is_object())
}

fn layout(kind: &str, gap: &str, children: Vec<Node>) -> Node {
    Node::Layout {
        layout: kind.to_string(),
        gap: Some(gap.to_string()),
        align: None,
        children,
    }
}

/// Shared scaffold: `DialogContent` > Header(Title+Description) +
/// Panel(body) + Footer(buttons) — the shape all five dialogs use.
fn render_frame(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    title: &str,
    desc: &str,
    body: Vec<Node>,
    footer: Vec<Node>,
) {
    render_frame_class(ui, cx, title, desc, body, footer, None)
}

fn render_frame_class(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    title: &str,
    desc: &str,
    body: Vec<Node>,
    footer: Vec<Node>,
    content_class: Option<&str>,
) {
    let content_props = content_class.and_then(|c| jprops(&[("className", json!(c))]));
    let content = comp(
        DIALOG,
        "DialogContent",
        content_props,
        vec![
            comp(
                DIALOG,
                "DialogHeader",
                None,
                vec![
                    comp(DIALOG, "DialogTitle", None, vec![txt(title)]),
                    comp(DIALOG, "DialogDescription", None, vec![txt(desc)]),
                ],
            ),
            comp(DIALOG, "DialogPanel", None, body),
            comp(DIALOG, "DialogFooter", None, footer),
        ],
    );
    render_node(ui, &content, cx, false);
}

fn ghost_button(label: &str) -> Node {
    comp(
        BUTTON,
        "Button",
        jprops(&[("size", json!("sm")), ("variant", json!("ghost"))]),
        vec![txt(label)],
    )
}

fn action_button(label: &str, variant: Option<&str>) -> Node {
    let mut p = vec![("size", json!("sm"))];
    if let Some(v) = variant {
        p.push(("variant", json!(v)));
    }
    comp(BUTTON, "Button", jprops(&p), vec![txt(label)])
}

fn input_node(value: &str, placeholder: Option<&str>) -> Node {
    input_node_aria(value, placeholder, None)
}

fn input_node_aria(value: &str, placeholder: Option<&str>, aria: Option<&str>) -> Node {
    let mut p = vec![("value", json!(value))];
    if let Some(ph) = placeholder {
        p.push(("placeholder", json!(ph)));
    }
    if let Some(a) = aria {
        p.push(("ariaLabel", json!(a)));
    }
    comp(INPUT, "Input", jprops(&p), vec![])
}

/// `RenameDialog` — title/desc interpolate `target.kind`; the input
/// seeds from `target.label`.
pub fn render_rename(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let Some(target) = obj_prop(props, "target") else {
        return;
    };
    let kind = str_prop(target, "kind").unwrap_or_default();
    let label = str_prop(target, "label").unwrap_or_default();
    render_frame(
        ui,
        cx,
        &format!("Rename {kind}"),
        &format!("Shown in the {kind} list and tab strip."),
        vec![input_node(label, None)],
        vec![ghost_button("Cancel"), action_button("Rename", None)],
    );
}

/// `MachineDialog` — `state.mode` selects add (3 inputs) / rename
/// (1 input seeded from `state.machine.label`) / remove (confirm
/// text); `state.machine` carries label/target for non-add modes.
pub fn render_machine(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let Some(state) = obj_prop(props, "state") else {
        return;
    };
    let mode = str_prop(state, "mode").unwrap_or_default();
    let machine = obj_prop(state, "machine");
    let (title, desc, action, destructive) = match mode {
        "add" => (
            "Add machine",
            "Save an SSH endpoint in herdr's machine registry. herdr machine add may ask for approval in your terminal.",
            "Add machine",
            false,
        ),
        "rename" => ("Rename machine", "The label shown in the sidebar and settings.", "Rename", false),
        "remove" => (
            "Remove machine",
            "Removes the saved SSH endpoint from herdr's registry. Running sessions are disconnected; panes on that machine are not killed.",
            "Remove",
            true,
        ),
        _ => return,
    };
    let body: Vec<Node> = match mode {
        "add" => vec![
            input_node_aria("", Some("Label (e.g. Workstation)"), Some("Machine label")),
            input_node_aria(
                "",
                Some("Target (user@host or ssh alias)"),
                Some("SSH target"),
            ),
            input_node_aria(
                "",
                Some("Remote session (optional)"),
                Some("Remote herdr session"),
            ),
        ],
        "rename" => {
            let label = machine.and_then(|m| str_prop(m, "label")).unwrap_or("");
            vec![input_node(label, None)]
        }
        _ => {
            let label = machine.and_then(|m| str_prop(m, "label")).unwrap_or("");
            let target = machine.and_then(|m| str_prop(m, "target")).unwrap_or("");
            let suffix = if target.is_empty() {
                String::new()
            } else {
                format!(" ({target})")
            };
            vec![layout(
                "column",
                "sm",
                vec![txt(&format!("Remove {label}{suffix}?"))],
            )]
        }
    };
    render_frame(
        ui,
        cx,
        title,
        desc,
        vec![layout("column", "md", body)],
        vec![
            ghost_button("Cancel"),
            action_button(
                action,
                if destructive {
                    Some("destructive")
                } else {
                    None
                },
            ),
        ],
    );
}

/// `PaneMessageDialog` — agent panes get "Prompt agent" + prompt
/// copy; plain panes get "Send text". The Web `<Textarea rows={4}
/// className="w-full resize-none">` maps to the textarea port.
pub fn render_message(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let Some(pane) = obj_prop(props, "pane") else {
        return;
    };
    let agent = str_prop(pane, "agent").unwrap_or("");
    let is_agent = !agent.is_empty();
    let pane_id = str_prop(pane, "pane_id").unwrap_or_default();
    let (title, desc, placeholder, action) = if is_agent {
        (
            "Prompt agent".to_string(),
            format!("Submitted through agent.prompt to {agent} in {pane_id}."),
            "Prompt for the agent…".to_string(),
            "Send prompt".to_string(),
        )
    } else {
        (
            "Send text".to_string(),
            format!("Typed into {pane_id} through pane.send_text + enter."),
            "Text to type into the pane…".to_string(),
            "Send".to_string(),
        )
    };
    render_frame(
        ui,
        cx,
        &title,
        &desc,
        vec![comp(
            INPUT,
            "Textarea",
            jprops(&[
                ("value", json!("")),
                ("placeholder", json!(placeholder)),
                ("rows", json!(4)),
                ("ariaLabel", json!(placeholder)),
            ]),
            vec![],
        )],
        vec![ghost_button("Cancel"), action_button(&action, None)],
    );
}

/// `Field` (`PaneDetailsDialog.tsx`) — `flex min-w-0 gap-3 text-xs`:
/// `w-44 shrink-0 truncate text-muted-foreground` label +
/// `min-w-0 flex-1 truncate font-mono` value.
pub fn render_field(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let label = str_prop(props, "label").unwrap_or("");
    let value = str_prop(props, "value").unwrap_or("");
    let (muted, fg) = (cx.tokens.muted_foreground, cx.tokens.foreground);
    ui.row()
        .w_fill()
        .min_w(0.0)
        .gap(12.0)
        .items_center()
        .children(|ui| {
            ui.row()
                .w(176.0)
                .min_w(0.0)
                .overflow_hidden()
                .children(|ui| {
                    drop(
                        ui.text(label.to_string())
                            .text_size(12.0)
                            .text_color(muted)
                            .truncate(),
                    );
                });
            ui.row()
                .w(Sizing::FILL)
                .min_w(0.0)
                .overflow_hidden()
                .children(|ui| {
                    drop(
                        ui.text(value.to_string())
                            .text_size(12.0)
                            .text_color(fg)
                            .mono()
                            .truncate(),
                    );
                });
        });
}

/// `DetailsSection` — the Web `<section className="flex flex-col
/// gap-1">` wrapper with an optional `text-2xs font-medium uppercase
/// tracking-wide text-muted-foreground` heading (tracking is a
/// recorded diff).
pub fn render_details_section(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    let heading = str_prop(props, "heading");
    ui.column().w_fill().gap(4.0).children(|ui| {
        if let Some(h) = heading {
            if !h.is_empty() {
                drop(
                    ui.text(h.to_string())
                        .text_size(11.0)
                        .font_medium()
                        .text_color(cx.tokens.muted_foreground),
                );
            }
        }
        for child in children {
            render_node(ui, child, cx, false);
        }
    });
}

/// `PaneDetailsDialog` — `pane` prop drives the diagnostic field
/// rows. The Process / Agent state sections render the harness
/// fallback the Web leg shows without a bridge: "process info
/// unavailable: bridge not connected" and (for agent panes)
/// "no explanation available".
pub fn render_details(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let Some(pane) = obj_prop(props, "pane") else {
        return;
    };
    let get = |k: &str| str_prop(pane, k).unwrap_or("");
    let status = get("agent_status");
    let title = if matches!(status, "working" | "blocked" | "done" | "idle") {
        format!(
            "{} pane details",
            match status {
                "working" => "Working",
                "blocked" => "Blocked",
                "done" => "Done",
                _ => "Idle",
            }
        )
    } else {
        "Pane details".to_string()
    };
    let desc = format!(
        "Internal identifiers and diagnostics for {}.",
        get("pane_id")
    );

    let mut fields: Vec<(String, String)> = vec![
        ("workspace".into(), get("workspace_id").into()),
        ("tab".into(), get("tab_id").into()),
        ("pane".into(), get("pane_id").into()),
        ("terminal".into(), get("terminal_id").into()),
        ("title".into(), {
            let t = get("terminal_title_stripped");
            if !t.is_empty() {
                t.into()
            } else {
                let t2 = get("terminal_title");
                if !t2.is_empty() {
                    t2.into()
                } else {
                    get("title").into()
                }
            }
        }),
        ("label".into(), get("label").into()),
        ("agent".into(), get("agent").into()),
        ("cwd".into(), get("cwd").into()),
        ("foreground cwd".into(), get("foreground_cwd").into()),
    ];
    if let Some(sess) = obj_prop(pane, "agent_session") {
        let a = str_prop(sess, "agent").unwrap_or("");
        let v = str_prop(sess, "value").unwrap_or("");
        if !a.is_empty() || !v.is_empty() {
            fields.push(("agent session".into(), format!("{a} {v}")));
        }
    }
    if let Some(scroll) = obj_prop(pane, "scroll") {
        if let Some(off) = scroll.get("offset_from_bottom").and_then(Value::as_i64) {
            fields.push(("scroll".into(), format!("{off} rows above bottom")));
        }
    }
    // Web structure: three `<section class="flex flex-col gap-1">`
    // blocks as `DialogPanel` children (`space-y-4` separates them);
    // the fields section has no heading, Process/Agent state carry a
    // `text-2xs uppercase` heading + a `text-xs` muted fallback note.
    let field_nodes: Vec<Node> = fields
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(label, value)| {
            comp(
                DETAILS,
                "Field",
                jprops(&[("label", json!(label)), ("value", json!(value))]),
                vec![],
            )
        })
        .collect();
    let note = |text: &str| comp(SURFACE, "SurfaceNote", None, vec![txt(text)]);
    let mut sections = vec![comp(DETAILS, "DetailsSection", None, field_nodes)];
    sections.push(comp(
        DETAILS,
        "DetailsSection",
        jprops(&[("heading", json!("PROCESS"))]),
        vec![note("process info unavailable: bridge not connected")],
    ));
    if !get("agent").is_empty() {
        sections.push(comp(
            DETAILS,
            "DetailsSection",
            jprops(&[("heading", json!("AGENT STATE"))]),
            vec![note("no explanation available")],
        ));
    }
    render_frame(ui, cx, &title, &desc, sections, vec![ghost_button("Close")]);
}

/// `PaneCopyDialog` body — the deterministic no-bridge state: two
/// `text-2xs` muted transcript notes in a `gap-0.5` column, then the
/// custom-range section (`flex flex-col gap-2`) with a
/// `justify-between` header row (`text-xs` label, `text-2xs`
/// "clean copy" + `size="sm"` Switch) and a `grid grid-cols-2
/// gap-2` of `size="sm"` Inputs. Rendered directly so the grid gets
/// real two-column widths and sm heights — manifest `layout` nodes
/// cannot express `grid-cols-2`.
pub fn render_copy_body(ui: &mut Ui<'_>, _props: &Value, _children: &[Node], cx: &mut MountCx) {
    let muted = cx.tokens.muted_foreground;
    let note_color = muted.alpha(0.8);
    ui.column().w_fill().gap(16.0).children(|ui| {
        ui.column().w_fill().gap(2.0).children(|ui| {
            for line in [
                "terminal surface not mounted",
                "transcript unavailable: bridge not connected",
            ] {
                drop(
                    ui.text(line.to_string())
                        .text_size(11.0)
                        .text_color(note_color),
                );
            }
        });
        ui.column().w_fill().gap(8.0).children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .justify_between()
                .gap(12.0)
                .children(|ui| {
                    drop(
                        ui.text(
                            "Custom range patterns (regex, matched against kept scrollback)"
                                .to_string(),
                        )
                        .text_size(12.0)
                        .text_color(muted),
                    );
                    ui.row().items_center().gap(8.0).children(|ui| {
                        drop(
                            ui.text("clean copy".to_string())
                                .text_size(11.0)
                                .text_color(muted),
                        );
                        // Web `clean` state initializes `true`.
                        switch::render_switch(
                            ui,
                            &json!({
                                "size": "sm",
                                "ariaLabel": "Strip display chrome",
                                "checked": true,
                            }),
                            &[],
                            cx,
                        );
                    });
                });
            ui.row().w_fill().gap(8.0).children(|ui| {
                for (placeholder, aria) in [
                    ("start pattern, e.g. ^## Report", "Copy range start pattern"),
                    (r"end pattern, e.g. ^Done\.", "Copy range end pattern"),
                ] {
                    input::render(
                        ui,
                        &json!({
                            "size": "sm",
                            "value": "",
                            "placeholder": placeholder,
                            "ariaLabel": aria,
                        }),
                        &[],
                        cx,
                    );
                }
            });
        });
    });
}

/// `PaneCopyDialog` — frame + the static custom-range section.
/// Candidate rows/preview need fetched scrollback; the Web leg's
/// deterministic no-bridge state shows the transcript-unavailable
/// notes instead of "loading candidates…" — mirrored here.
pub fn render_copy(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let pane_id = obj_prop(props, "pane")
        .and_then(|p| str_prop(p, "pane_id"))
        .unwrap_or("");
    let body = vec![comp(
        "src/components/dialogs/PaneDuplicateDialog.tsx",
        "CopyDialogBody",
        None,
        vec![],
    )];
    render_frame_class(
        ui,
        cx,
        "Copy pane output",
        &format!(
            "Pick a range candidate for {pane_id} — the preview is exactly what gets copied. Estimates mark boundaries inferred from display text."
        ),
        body,
        vec![ghost_button("Close"), action_button("Copy", None)],
        Some("max-w-2xl"),
    );
}
