//! CPUI port of `McpSurfaceView` in
//! `src/components/plugins/services/McpSurface.tsx` (issue #939, `mcp.surface`),
//! driven by the `McpSurfaceFixture` story fixture.
//!
//! The real surface needs the mcp plugin store + `plugin_call`
//! bridge, so the fixture takes the resolved `McpMachineState` plus
//! the surface-local `refreshing` flag as props. This module mirrors
//! the view's JSX:
//!
//! - header row: `text-2xs` muted explainer paragraph (inline `<code>`
//!   runs collapse into the run — mono font diff recorded) + Refresh
//!   ghost `xs` Button (`RefreshIcon` sm, `aria-label="Refresh mcp"`).
//! - `loading`/`unavailable` centered `py-4 text-xs` muted lines;
//!   `capability failed:` `text-2xs` destructive line.
//! - ready/capability block (`mt-3 flex-col gap-4`): Session target /
//!   Access levels / Tool table / Sibling plugin availability /
//!   Diagnostics sections — `text-2xs` uppercase h3 headings
//!   (`Role::Heading`, label = DOM textContent case), `rounded-md
//!   border-border/60 px-2 py-1.5` cards, StatusBadges via the
//!   `accessStatus`/`toolStatus` verbatim mappings.
//! - footer `text-2xs muted/70` contract line; the
//!   "capability document unavailable on this host" fallback.
//!
//! `flex-wrap` rows render unwrapped (content fits the story
//! viewport); `tracking-wide` letter-spacing and the StatusBadge
//! `title` tooltips have no text-run/hover API — recorded pixel diffs,
//! #940 application scope.

use std::collections::HashMap;

use cpui::accesskit::Role;
use cpui::{Sizing, Ui};
use serde::Deserialize;
use serde_json::{json, Value};

use super::overlay::{surface, text as txt, text_block, text_center};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";

const DESC: &str = "MCP diagnostics from the rebuildup.mcp plugin — the local stdio MCP server that exposes herdr sessions and sibling plugin contracts to outside MCP clients. Read-only: serve is never spawned and MCP tools are never invoked here; access levels are negotiated per client at serve time.";

const UNAVAILABLE_LABELS: &[(&str, &str)] = &[
    ("not_installed", "mcp plugin not installed"),
    ("disabled", "mcp plugin disabled"),
    ("incompatible", "mcp contract incompatible"),
    ("unreachable", "mcp host unreachable"),
    ("error", "mcp unavailable"),
];

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    state: StateProps,
    refreshing: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StateProps {
    status: StatusProps,
    capability: Option<CapabilityProps>,
    capability_error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum StatusProps {
    #[default]
    Loading,
    Ready {
        #[allow(dead_code)]
        contract: String,
        #[allow(dead_code)]
        version: String,
    },
    Unavailable {
        reason: String,
        detail: Option<String>,
    },
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CapabilityProps {
    contract: Option<String>,
    contract_status: Option<String>,
    version: Option<String>,
    plugin: Option<String>,
    socket: Option<String>,
    session_resolution: Option<SessionResolutionProps>,
    session: Option<SessionProbeProps>,
    access_levels: Option<AccessLevelsProps>,
    negotiated_access_level: Option<String>,
    tools: Vec<ToolProps>,
    plugins: Vec<PluginAvailProps>,
    error_codes: Vec<String>,
    upstream_gaps: Vec<String>,
    surfaces: HashMap<String, String>,
    remote: Option<RemoteProps>,
    state_note: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SessionResolutionProps {
    resolved_via: Option<String>,
    session_name: Option<String>,
    rule: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SessionProbeProps {
    reachable: bool,
    session_name: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AccessLevelsProps {
    levels: Vec<String>,
    default_level: Option<String>,
    semantics: Option<String>,
    t3_mapping: HashMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ToolProps {
    name: String,
    access: Option<String>,
    read_only: bool,
    status: Option<String>,
    backs_onto: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PluginAvailProps {
    plugin: String,
    contract: Option<String>,
    available: bool,
    resolved_via: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RemoteProps {
    status: Option<String>,
    tracking: Option<String>,
    note: Option<String>,
}

/* ------------------------------ small helpers ------------------------- */

fn text_node(s: &str) -> Node {
    Node::Text {
        text: s.to_string(),
    }
}

fn component(path: &str, name: &str, props: Value, children: Vec<Node>) -> Node {
    Node::Component {
        component: format!("{path}#{name}"),
        props: Some(props),
        children,
    }
}

fn badge_node(status: &str, label: &str) -> Node {
    component(
        UI_BADGE,
        "StatusBadge",
        json!({ "status": status, "size": "sm" }),
        vec![text_node(label)],
    )
}

/// Styled text run — size/color/medium/mono/truncate knobs the plain
/// `overlay::text` helper doesn't expose.
fn styled_text(
    ui: &mut Ui<'_>,
    s: &str,
    size: f32,
    color: cpui::Color,
    medium: bool,
    mono: bool,
    truncate: bool,
) {
    let mut el = ui.text(s.to_string()).text_size(size).text_color(color);
    if medium {
        el = el.font_medium();
    }
    if mono {
        el = el.mono();
    }
    if truncate {
        el = el.truncate();
    }
    drop(el);
}

/// `accessStatus` — verbatim access-level → StatusBadge status.
fn access_status(access: Option<&str>) -> &'static str {
    match access {
        Some("read-only") => "ok",
        Some("supervised") => "warning",
        Some("full") => "error",
        _ => "neutral",
    }
}

/// `toolStatus` — verbatim tool/surface status → StatusBadge status.
fn tool_status(status: Option<&str>) -> &'static str {
    match status {
        Some("implemented") | Some("stable") => "ok",
        Some("not_implemented") => "warning",
        None => "neutral",
        _ => "info",
    }
}

/// Centered `py-4 text-center text-xs text-muted-foreground` status line.
fn centered_status(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().py(16.0).items_center().children(|ui| {
        text_center(ui, s, 12.0, t.muted_foreground);
    });
}

/// `text-2xs` destructive error line (`capability failed:`).
fn error_line(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    text_block(ui, s, 11.0, cx.tokens.destructive);
}

/// Section heading — `text-2xs font-medium uppercase tracking-wide
/// text-muted-foreground` h3. `heading_label` is the DOM textContent
/// (untransformed); the painted text is the CSS-uppercased form.
fn section_heading(ui: &mut Ui<'_>, heading_label: &str, painted: &str, cx: &MountCx) {
    let t = cx.tokens;
    surface(ui, Role::Heading, heading_label, true, false, |ui| {
        // font-medium approximated by the heading face;
        // tracking-wide letter-spacing has no text-run API — recorded
        // pixel diff.
        txt(ui, painted, 11.0, t.muted_foreground);
    });
}

/* ------------------------------ session section ----------------------- */

fn render_session_section(ui: &mut Ui<'_>, cap: &CapabilityProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Session target", "SESSION TARGET", cx);
        // `flex min-w-0 flex-col gap-0.5 rounded-md border
        // border-border/60 px-2 py-1.5`.
        ui.column()
            .w_fill()
            .min_w(0.0)
            .gap(2.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .children(|ui| {
                // `flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1
                // text-2xs text-muted-foreground`.
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .gap(12.0)
                    .children(|ui| {
                        if let Some(res) = &cap.session_resolution {
                            if let Some(via) = &res.resolved_via {
                                // `resolved via <mono>{via}</mono>`.
                                ui.row().items_center().gap(0.0).children(|ui| {
                                    txt(ui, "resolved via ", 11.0, t.muted_foreground);
                                    styled_text(
                                        ui,
                                        via,
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        true,
                                        false,
                                    );
                                });
                            }
                            if let Some(name) = &res.session_name {
                                txt(ui, &format!("session {name}"), 11.0, t.muted_foreground);
                            }
                        }
                        if let Some(socket) = &cap.socket {
                            styled_text(
                                ui,
                                socket,
                                11.0,
                                t.muted_foreground,
                                false,
                                true,
                                true,
                            );
                        }
                        if let Some(session) = &cap.session {
                            render_node(
                                ui,
                                &badge_node(
                                    if session.reachable { "ok" } else { "error" },
                                    if session.reachable {
                                        "reachable"
                                    } else {
                                        "unreachable"
                                    },
                                ),
                                cx,
                                false,
                            );
                            if let Some(name) = &session.session_name {
                                txt(
                                    ui,
                                    &format!("live session {name}"),
                                    11.0,
                                    t.muted_foreground,
                                );
                            }
                        }
                    });
                if let Some(session) = &cap.session {
                    if let Some(err) = &session.error {
                        txt(ui, err, 11.0, t.muted_foreground.alpha(0.7));
                    }
                }
                if let Some(res) = &cap.session_resolution {
                    if let Some(rule) = &res.rule {
                        txt(ui, rule, 11.0, t.muted_foreground.alpha(0.7));
                    }
                }
                // `negotiated for this probe: <badge> — each MCP
                // client negotiates its own level via `--access-level`
                // at serve time`.
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .gap(4.0)
                    .children(|ui| {
                        txt(
                            ui,
                            "negotiated for this probe: ",
                            11.0,
                            t.muted_foreground.alpha(0.7),
                        );
                        let level = cap.negotiated_access_level.clone().unwrap_or_else(|| "read-only".into());
                        render_node(
                            ui,
                            &badge_node(access_status(cap.negotiated_access_level.as_deref()), &level),
                            cx,
                            false,
                        );
                        txt(
                            ui,
                            " — each MCP client negotiates its own level via --access-level at serve time",
                            11.0,
                            t.muted_foreground.alpha(0.7),
                        );
                    });
            });
    });
}

/* ----------------------------- access levels -------------------------- */

fn render_access_section(ui: &mut Ui<'_>, cap: &CapabilityProps, cx: &mut MountCx) {
    let Some(access) = &cap.access_levels else {
        return;
    };
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Access levels", "ACCESS LEVELS", cx);
        // `flex min-w-0 flex-col gap-1 rounded-md border
        // border-border/60 px-2 py-1.5`.
        ui.column()
            .w_fill()
            .min_w(0.0)
            .gap(4.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .children(|ui| {
                // `flex min-w-0 flex-wrap items-center gap-1.5`.
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .gap(6.0)
                    .children(|ui| {
                        for level in &access.levels {
                            let label = if Some(level) == access.default_level.as_ref() {
                                format!("{level} (default)")
                            } else {
                                level.clone()
                            };
                            txt(ui, &label, 11.0, t.muted_foreground);
                        }
                    });
                if let Some(sem) = &access.semantics {
                    txt(ui, sem, 11.0, t.muted_foreground);
                }
                if !access.t3_mapping.is_empty() {
                    // `flex min-w-0 flex-wrap items-center gap-x-3
                    // gap-y-0.5 text-2xs text-muted-foreground`.
                    let mut entries: Vec<(&String, &String)> = access.t3_mapping.iter().collect();
                    entries.sort_by(|a, b| a.0.cmp(b.0));
                    ui.row()
                        .w_fill()
                        .min_w(0.0)
                        .items_center()
                        .gap(12.0)
                        .children(|ui| {
                            txt(ui, "t3 mapping:", 11.0, t.muted_foreground);
                            for (level, mode) in entries {
                                txt(ui, &format!("{level} → {mode}"), 11.0, t.muted_foreground);
                            }
                        });
                }
            });
    });
}

/* ------------------------------- tool table --------------------------- */

fn render_tool_row(ui: &mut Ui<'_>, tool: &ToolProps, cx: &mut MountCx) {
    let t = cx.tokens;
    // `rounded-md border border-border/60 px-2 py-1.5`
    // `flex min-w-0 flex-col gap-0.5`.
    ui.column()
        .w_fill()
        .min_w(0.0)
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            // `flex min-w-0 items-center gap-2` — name `flex-1
            // truncate` + badges.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .children(|ui| {
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(ui, &tool.name, 11.0, t.foreground, false, true, true);
                    });
                    render_node(
                        ui,
                        &badge_node(
                            access_status(tool.access.as_deref()),
                            tool.access.as_deref().unwrap_or("?"),
                        ),
                        cx,
                        false,
                    );
                    // Skip the extra badge when the access badge already
                    // reads "read-only" (issue #480).
                    if tool.read_only && tool.access.as_deref() != Some("read-only") {
                        render_node(ui, &badge_node("neutral", "read-only"), cx, false);
                    }
                    render_node(
                        ui,
                        &badge_node(
                            tool_status(tool.status.as_deref()),
                            tool.status.as_deref().unwrap_or("unknown"),
                        ),
                        cx,
                        false,
                    );
                });
            if let Some(onto) = &tool.backs_onto {
                // `truncate font-mono text-2xs text-muted-foreground/70`.
                styled_text(
                    ui,
                    &format!("→ {onto}"),
                    11.0,
                    t.muted_foreground.alpha(0.7),
                    false,
                    true,
                    true,
                );
            }
        });
}

fn render_tools_section(ui: &mut Ui<'_>, cap: &CapabilityProps, cx: &mut MountCx) {
    ui.column().w_fill().gap(6.0).children(|ui| {
        // h3 textContent: `Tool table (N tools — served inside
        // `mcp serve`, never invoked here)`; painted: `TOOL TABLE `
        // (uppercase) + `(N tools — …)` (`normal-case` span,
        // muted-foreground/70).
        let label = format!(
            "Tool table ({} tools — served inside `mcp serve`, never invoked here)",
            cap.tools.len()
        );
        let t = cx.tokens;
        surface(ui, Role::Heading, &label, true, false, |ui| {
            txt(ui, "TOOL TABLE ", 11.0, t.muted_foreground);
            txt(
                ui,
                &format!(
                    "({} tools — served inside `mcp serve`, never invoked here)",
                    cap.tools.len()
                ),
                11.0,
                t.muted_foreground.alpha(0.7),
            );
        });
        if cap.tools.is_empty() {
            txt(ui, "no tools advertised", 11.0, t.muted_foreground);
        } else {
            // `flex flex-col gap-1` — no inner scroll (issue #480).
            ui.column().w_fill().gap(4.0).children(|ui| {
                for tool in &cap.tools {
                    render_tool_row(ui, tool, cx);
                }
            });
        }
    });
}

/* --------------------------- plugin availability ---------------------- */

fn render_plugins_section(ui: &mut Ui<'_>, cap: &CapabilityProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(
            ui,
            "Sibling plugin availability",
            "SIBLING PLUGIN AVAILABILITY",
            cx,
        );
        if cap.plugins.is_empty() {
            txt(
                ui,
                "the plugin reports no sibling contracts",
                11.0,
                t.muted_foreground,
            );
        } else {
            ui.column().w_fill().gap(4.0).children(|ui| {
                for entry in &cap.plugins {
                    // `rounded-md border border-border/60 px-2 py-1.5`
                    // `flex min-w-0 flex-col gap-0.5`.
                    ui.column()
                        .w_fill()
                        .min_w(0.0)
                        .gap(2.0)
                        .px(8.0)
                        .py(6.0)
                        .rounded(6.0)
                        .border(1.0, t.border.alpha(0.6))
                        .children(|ui| {
                            // `flex min-w-0 items-center gap-2`.
                            ui.row()
                                .w_fill()
                                .min_w(0.0)
                                .items_center()
                                .gap(8.0)
                                .children(|ui| {
                                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                        styled_text(
                                            ui,
                                            &entry.plugin,
                                            11.0,
                                            t.foreground,
                                            false,
                                            true,
                                            true,
                                        );
                                    });
                                    render_node(
                                        ui,
                                        &badge_node(
                                            if entry.available { "ok" } else { "warning" },
                                            if entry.available {
                                                "available"
                                            } else {
                                                "unavailable"
                                            },
                                        ),
                                        cx,
                                        false,
                                    );
                                    if let Some(via) = &entry.resolved_via {
                                        txt(
                                            ui,
                                            &format!("via {via}"),
                                            11.0,
                                            t.muted_foreground.alpha(0.7),
                                        );
                                    }
                                });
                            // `flex min-w-0 flex-wrap items-center
                            // gap-x-3 gap-y-0.5 text-2xs
                            // text-muted-foreground`.
                            ui.row()
                                .w_fill()
                                .min_w(0.0)
                                .items_center()
                                .gap(12.0)
                                .children(|ui| {
                                    if let Some(contract) = &entry.contract {
                                        styled_text(
                                            ui,
                                            contract,
                                            11.0,
                                            t.muted_foreground,
                                            false,
                                            true,
                                            true,
                                        );
                                    }
                                    if let Some(err) = &entry.error {
                                        txt(ui, err, 11.0, t.muted_foreground.alpha(0.7));
                                    }
                                });
                        });
                }
            });
        }
    });
}

/* ------------------------------ diagnostics --------------------------- */

fn render_diagnostics_section(ui: &mut Ui<'_>, cap: &CapabilityProps, cx: &mut MountCx) {
    let has_gaps = !cap.upstream_gaps.is_empty();
    let has_errors = !cap.error_codes.is_empty();
    let has_surfaces = !cap.surfaces.is_empty();
    if !has_gaps && !has_errors && !has_surfaces && cap.remote.is_none() && cap.state_note.is_none()
    {
        return;
    }
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Diagnostics", "DIAGNOSTICS", cx);
        // `flex min-w-0 flex-col gap-1 rounded-md border
        // border-border/60 px-2 py-1.5 text-2xs
        // text-muted-foreground`.
        ui.column()
            .w_fill()
            .min_w(0.0)
            .gap(4.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .children(|ui| {
                if has_surfaces {
                    // `flex min-w-0 flex-wrap items-center gap-x-3
                    // gap-y-1` — `surfaces:` + `{name}: {status}`
                    // badges in `Object.entries` insertion order.
                    let mut entries: Vec<(&String, &String)> = cap.surfaces.iter().collect();
                    entries.sort_by(|a, b| a.0.cmp(b.0));
                    ui.row()
                        .w_fill()
                        .min_w(0.0)
                        .items_center()
                        .gap(12.0)
                        .children(|ui| {
                            txt(ui, "surfaces:", 11.0, t.muted_foreground);
                            for (name, status) in entries {
                                render_node(
                                    ui,
                                    &badge_node(
                                        tool_status(Some(status)),
                                        &format!("{name}: {status}"),
                                    ),
                                    cx,
                                    false,
                                );
                            }
                        });
                }
                if let Some(remote) = &cap.remote {
                    let mut line = format!(
                        "remote: {}",
                        remote.status.clone().unwrap_or_else(|| "excluded".into())
                    );
                    if let Some(tracking) = &remote.tracking {
                        line.push_str(&format!(" (tracking {tracking})"));
                    }
                    if let Some(note) = &remote.note {
                        line.push_str(&format!(" — {note}"));
                    }
                    txt(ui, &line, 11.0, t.muted_foreground);
                }
                if let Some(note) = &cap.state_note {
                    txt(ui, note, 11.0, t.muted_foreground);
                }
                if has_gaps {
                    // `flex min-w-0 flex-col gap-0.5`.
                    ui.column().w_fill().min_w(0.0).gap(2.0).children(|ui| {
                        txt(ui, "upstream gaps:", 11.0, t.muted_foreground);
                        for gap in &cap.upstream_gaps {
                            txt(ui, gap, 11.0, t.muted_foreground.alpha(0.8));
                        }
                    });
                }
                if has_errors {
                    txt(
                        ui,
                        &format!("error codes: {}", cap.error_codes.join(", ")),
                        11.0,
                        t.muted_foreground,
                    );
                }
            });
    });
}

/* --------------------------------- view -------------------------------- */

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("mcp unavailable")
}

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let state = &props.state;
    let capability = state.capability.as_ref();

    // `flex h-full min-h-0 flex-col` > `… overflow-y-auto p-3`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(12.0).children(|ui| {
            // header row: `flex items-start justify-between gap-2`.
            ui.row().w_fill().items_start().gap(8.0).children(|ui| {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    txt(ui, DESC, 11.0, t.muted_foreground);
                });
                // Refresh — `aria-label="Refresh mcp"` wins the
                // accessible name over the "Refresh" text; disabled
                // state matches `disabled={refreshing}`.
                render_node(
                    ui,
                    &component(
                        UI_BUTTON,
                        "Button",
                        json!({
                            "size": "xs",
                            "variant": "ghost",
                            "disabled": props.refreshing,
                            "ariaLabel": "Refresh mcp",
                            "aria-label": "Refresh mcp",
                        }),
                        vec![
                            component(
                                UI_REFRESH_ICON,
                                "RefreshIcon",
                                json!({ "refreshing": props.refreshing, "size": "sm" }),
                                vec![],
                            ),
                            text_node("Refresh"),
                        ],
                    ),
                    cx,
                    false,
                );
            });

            match &state.status {
                StatusProps::Loading => {
                    centered_status(ui, "loading mcp…", cx);
                }
                StatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    if capability.is_some() {
                        line.push_str(" (showing last known capability)");
                    }
                    centered_status(ui, &line, cx);
                }
                StatusProps::Ready { .. } => {}
            }

            if let Some(err) = &state.capability_error {
                error_line(ui, &format!("capability failed: {err}"), cx);
            }

            // `state.status.kind === "ready" || capability !== null`
            // → capability !== null ? sections : fallback.
            let show_block =
                matches!(state.status, StatusProps::Ready { .. }) || capability.is_some();
            if show_block {
                if let Some(cap) = capability {
                    // `mt-3 flex flex-col gap-4`.
                    ui.column().w_fill().children(|ui| {
                        ui.column().h(12.0);
                        ui.column().w_fill().gap(16.0).children(|ui| {
                            render_session_section(ui, cap, cx);
                            render_access_section(ui, cap, cx);
                            render_tools_section(ui, cap, cx);
                            render_plugins_section(ui, cap, cx);
                            render_diagnostics_section(ui, cap, cx);
                            // footer: `contract {contract}
                            // ({contractStatus}) · plugin {plugin ??
                            // "rebuildup.mcp"} v{version || "?"}`.
                            let mut line = format!(
                                "contract {}",
                                cap.contract
                                    .clone()
                                    .unwrap_or_else(|| "herdr-plugins.mcp/v1".into())
                            );
                            if let Some(status) = &cap.contract_status {
                                line.push_str(&format!(" ({status})"));
                            }
                            let plugin =
                                cap.plugin.clone().unwrap_or_else(|| "rebuildup.mcp".into());
                            let version = cap
                                .version
                                .clone()
                                .filter(|v| !v.is_empty())
                                .unwrap_or_else(|| "?".into());
                            line.push_str(&format!(" · plugin {plugin} v{version}"));
                            txt(ui, &line, 11.0, t.muted_foreground.alpha(0.7));
                        });
                    });
                } else {
                    centered_status(ui, "capability document unavailable on this host", cx);
                }
            }
        });
    });
}

/// `McpSurfaceFixture` — the story entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
}

/// `McpSurface` live leg (#1821) — identical view; the Refresh
/// button's `click:Refresh mcp` drains to
/// `SurfaceDataHost::mcp_action`.
pub fn render_live(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    render_fixture(ui, props, &[], cx);
}
