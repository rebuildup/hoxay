//! CPUI port of the `WorkspaceCanvas` session branches and pane grid
//! (issue #939, `ui.panegrid`), driven by the `PaneGridFixture` story
//! fixture in `src/shell/part02/WorkspaceCanvas.tsx`.
//!
//! The real component needs the bridge, so the fixture takes the
//! *resolved* session kind plus pane/layout props and renders the same
//! JSX the live branches produce. This module mirrors that:
//!
//! - `connecting`/`loading`/`no-panes` → centered `role="status"`
//!   muted text (`text-sm text-muted-foreground`).
//! - `stale`/`down`/`disabled`/`error`/`no-workspaces` → the compact
//!   `Empty` presentation with its action `Button` (real Empty/Button
//!   component nodes, synthesized here exactly as the fixture's JSX
//!   nests them).
//! - `live` → the pane grid: `p-2` canvas, frames as fractions of the
//!   layout area via the shared `state_projections::pane_canvas_view`,
//!   hairline emphasis (`border-0` / `border-foreground/15|30` /
//!   `border-border/40`), terminal interior filled with the terminal
//!   background (`--terminal-background` = `--background`).
//!
//! cpui has no absolute positioning, so the live grid is one
//! `ui.canvas` painted from the same normalized fractions — pixel
//! parity, not layout parity (recorded diff: pane frames emit no
//! per-pane semantic nodes on either leg, and drag-swap / context
//! menus / details-message-copy dialogs / WorkspaceContextCard /
//! operator-role promotion are application scope, #940).

use cpui::accesskit::Role;
use cpui::{IconName, Rect, Sizing, Ui};
use serde_json::{json, Value};

use protocol_codec::{PaneInfo, PaneLayoutSnapshot};
use state_projections::{pane_canvas_view, WorkspaceView};

use super::overlay::{prop_f32, prop_str};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

fn component(path: &str, name: &str, props: Value, children: Vec<Node>) -> Node {
    Node::Component {
        component: format!("{path}#{name}"),
        props: Some(props),
        children,
    }
}

fn text_node(text: &str) -> Node {
    Node::Text {
        text: text.to_string(),
    }
}

/// `Empty size="compact" className="min-h-0"` wrapper around
/// header/content slots — the same classes WorkspaceCanvas passes.
fn empty_node(children: Vec<Node>) -> Node {
    component(
        "src/components/ui/part02/empty.tsx",
        "Empty",
        json!({ "size": "compact", "className": "min-h-0" }),
        children,
    )
}

fn button_node(label: &str, icon: Option<&str>, variant: Option<&str>) -> Node {
    let mut props = json!({ "size": "sm" });
    if let Some(v) = variant {
        props["variant"] = json!(v);
    }
    let mut children = Vec::new();
    if let Some(icon) = icon {
        children.push(component(
            "src/shell/part02/WorkspaceCanvas.tsx",
            "PaneGridActionGlyph",
            json!({ "icon": icon, "size": 16.0 }),
            vec![],
        ));
    }
    children.push(text_node(label));
    component("src/components/ui/part01/button.tsx", "Button", props, children)
}

/// One session-state `Empty` branch: title + description + optional
/// action button — the same nesting the fixture's JSX produces.
fn empty_state_node(
    title: &str,
    desc: &str,
    button: Option<(&str, Option<&str>, Option<&str>)>,
) -> Node {
    let header_children = vec![
        component(
            "src/components/ui/part02/empty.tsx",
            "EmptyTitle",
            Value::Null,
            vec![text_node(title)],
        ),
        component(
            "src/components/ui/part02/empty.tsx",
            "EmptyDescription",
            Value::Null,
            vec![text_node(desc)],
        ),
    ];
    let header = component(
        "src/components/ui/part02/empty.tsx",
        "EmptyHeader",
        Value::Null,
        header_children,
    );
    let mut children = vec![header];
    if let Some((label, icon, variant)) = button {
        children.push(component(
            "src/components/ui/part02/empty.tsx",
            "EmptyContent",
            Value::Null,
            vec![button_node(label, icon, variant)],
        ));
    }
    empty_node(children)
}

/// Centered `role="status"` muted line (`flex min-h-0 flex-1 items-center
/// justify-center text-sm text-muted-foreground`).
fn status_text(ui: &mut Ui<'_>, text: &str, cx: &mut MountCx) {
    let color = cx.tokens.muted_foreground;
    let label = text.to_string();
    // `flex items-center justify-center` row inside a full-width stack:
    // the status node must span the row (Web bounds = full width), so
    // the semantic canvas overlays the stack, not a shrink-wrapped row.
    ui.stack().w_fill().children(|ui| {
        ui.column()
            .w_fill()
            .h(20.0)
            .items_center()
            .justify_center()
            .children(|ui| {
                drop(ui.text(label.clone()).text_size(14.0).text_color(color));
            });
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Status)
            .aria_label(label)
            .paint(|_| {});
    });
}

fn render_status(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let session = prop_str(props, "session").unwrap_or("live");
    let label = prop_str(props, "machineLabel")
        .map(str::to_string)
        .or_else(|| prop_str(props, "machine").map(str::to_string))
        .unwrap_or_else(|| "local".to_string());
    match session {
        "connecting" => status_text(ui, &format!("Connecting to {label}…"), cx),
        "loading" => status_text(ui, "Loading session…", cx),
        "no-panes" => status_text(ui, "No panes in this tab.", cx),
        "stale" | "down" => {
            let status = prop_str(props, "status").unwrap_or("offline");
            let machine_status = status.replace('_', " ");
            let title = format!("{label} is {machine_status}");
            let desc = prop_str(props, "detail")
                .unwrap_or("Reconnect to view live panes.")
                .to_string();
            let node = empty_state_node(
                &title,
                &desc,
                Some(("Reconnect", Some("refresh-cw"), Some("outline"))),
            );
            render_node(ui, &node, cx, false);
        }
        "disabled" => {
            let title = format!("{label} is disabled");
            let desc = "Enable this machine in Settings → Connections to view its panes.";
            let node = empty_state_node(
                &title,
                desc,
                Some(("Open Connections", None, Some("outline"))),
            );
            render_node(ui, &node, cx, false);
        }
        "error" => {
            let title = format!("Could not reach {label}");
            let desc = prop_str(props, "message").unwrap_or("").to_string();
            let node = empty_state_node(
                &title,
                &desc,
                Some(("Retry", Some("refresh-cw"), Some("outline"))),
            );
            render_node(ui, &node, cx, false);
        }
        "no-workspaces" => {
            let node = empty_state_node(
                "No workspaces",
                &format!("{label} has no workspaces in this herdr session."),
                Some(("New workspace", Some("plus"), None)),
            );
            render_node(ui, &node, cx, false);
        }
        _ => {}
    }
}

/// `live` — the pane grid. `width`/`height` are the inner canvas box in
/// px (the Web fixture's `p-2` padding is mirrored by `.p(8.0)`).
fn render_live(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let width = prop_f32(props, "width").unwrap_or(720.0);
    let height = prop_f32(props, "height").unwrap_or(420.0);

    let panes: Vec<PaneInfo> = props
        .get("panes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| serde_json::from_value(p.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let layout: Option<PaneLayoutSnapshot> = props
        .get("layout")
        .filter(|l| !l.is_null())
        .and_then(|l| serde_json::from_value(l.clone()).ok());

    let focused_pane_id = prop_str(props, "focusedPaneId")
        .map(str::to_string)
        .or_else(|| layout.as_ref().and_then(|l| l.focused_pane_id.clone()));
    let focused_pane = focused_pane_id
        .as_deref()
        .and_then(|id| panes.iter().find(|p| p.pane_id.as_deref() == Some(id)));

    // Mirror the fixture's WorkspaceView assembly: only the fields
    // `pane_canvas_view` reads are populated.
    let tab_panes: Vec<&PaneInfo> = panes.iter().collect();
    let view = WorkspaceView {
        workspace: None,
        tabs: Vec::new(),
        active_tab: None,
        tab_panes,
        layout: layout.as_ref(),
        focused_pane,
    };
    let canvas = pane_canvas_view(&view);

    // Pre-compute px rects + emphasis colors. cpui has no absolute
    // positioning, but a `stack` child accepts `self_start` +
    // `justify_self_start` + `offset(x, y)`, which places a fixed-size
    // cell at an arbitrary point — the fraction-frame equivalent of the
    // Web leg's `absolute` + percentage insets.
    struct Frame {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        border: Option<cpui::Color>,
        title: String,
    }
    let t = cx.tokens;
    let frames: Vec<Frame> = canvas
        .panes
        .iter()
        .filter_map(|pv| {
            let f = pv.frame?;
            let border = match pv.emphasis {
                state_projections::PaneFrameEmphasis::None => None,
                state_projections::PaneFrameEmphasis::Focused => Some(if cx.dark {
                    t.foreground.alpha(0.30)
                } else {
                    t.foreground.alpha(0.15)
                }),
                state_projections::PaneFrameEmphasis::Unfocused => Some(t.border.alpha(0.40)),
            };
            Some(Frame {
                x: (f.x * width as f64) as f32,
                y: (f.y * height as f64) as f32,
                w: (f.width * width as f64) as f32,
                h: (f.height * height as f64) as f32,
                border,
                title: pv.title.clone(),
            })
        })
        .collect();

    ui.column().p(8.0).children(|ui| {
        ui.stack().w(width).h(height).children(|ui| {
            for f in frames {
                let border = f.border;
                let bg = t.background;
                let aria = format!("terminal {}", f.title);
                ui.stack()
                    .w(f.w)
                    .h(f.h)
                    .self_start()
                    .justify_self_start()
                    .offset(f.x, f.y)
                    .children(|ui| {
                        // Terminal interior: `--terminal-background`
                        // resolves to `--background` in the default
                        // theme; the hairline is the pane-frame border.
                        ui.canvas(Sizing::FILL, Sizing::FILL).paint(move |p| {
                            let size = p.size();
                            p.rect(Rect::new(0.0, 0.0, size.0, size.1), bg);
                            if let Some(color) = border {
                                let (w, h) = size;
                                p.line((0.5, 0.5), (w - 0.5, 0.5), 1.0, color);
                                p.line((w - 0.5, 0.5), (w - 0.5, h - 0.5), 1.0, color);
                                p.line((w - 0.5, h - 0.5), (0.5, h - 0.5), 1.0, color);
                                p.line((0.5, h - 0.5), (0.5, 0.5), 1.0, color);
                            }
                        });
                        // The Web leg's `ghostty-input` textarea:
                        // `role=textbox` labelled `terminal <title>`.
                        ui.canvas(Sizing::FILL, Sizing::FILL)
                            .aria_role(Role::TextInput)
                            .aria_label(aria)
                            .paint(|_| {});
                    });
            }
        });
    });
}

/// `PaneGridFixture` — the story-fixture entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let session = prop_str(props, "session").unwrap_or("live");
    match session {
        "live" => render_live(ui, props, cx),
        _ => render_status(ui, props, cx),
    }
}

/// `PaneGridActionGlyph` — lucide-class glyph inside the Empty-state
/// action buttons (`RefreshCw`, `Plus`, `Settings` approximations).
pub fn render_action_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match prop_str(props, "icon").unwrap_or("") {
        "refresh-cw" => IconName::Refresh,
        "plus" => IconName::Plus,
        "settings" => IconName::Settings,
        _ => IconName::Sparkle,
    };
    let size = prop_f32(props, "size").unwrap_or(16.0);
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
