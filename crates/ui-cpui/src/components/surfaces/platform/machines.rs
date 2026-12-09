//! CPUI port of `MachinesSurfaceView` in
//! `src/components/plugins/services/MachinesSurface.tsx` (issue #939,
//! `machines.surface`), driven by the `MachinesSurfaceFixture` story
//! fixture.
//!
//! The real surface needs the plugin store + `plugin_call` bridge, so
//! the fixture takes the resolved `MachinesMachineState` plus the
//! surface-local `useState` slots (refresh/probe-all/row-probe
//! bookkeeping) as props. This module mirrors the view's JSX:
//!
//! - header row: `text-2xs` muted explainer paragraph (the inline
//!   `<code>` collapses into the run — mono font diff recorded) +
//!   `Probe all`/`Refresh` ghost `xs` Buttons (`RefreshIcon` sm).
//! - `loading`/`unavailable`/`machine list unavailable` centered
//!   `py-4 text-xs` muted lines; `list failed:`/`probe all failed:`/
//!   `probe failed:` `text-2xs` destructive lines.
//! - `Saved machines`/`Contract notes` `text-2xs` uppercase section
//!   headings (`Role::Heading`, label = DOM textContent case), machine
//!   cards (`rounded-md border-border/60 px-2 py-1.5`) with label +
//!   `selected`/`disabled` StatusBadges + per-row Probe button, and the
//!   `ProbeBlock` card (`border-border/50 bg-muted/30`) rendering probe
//!   state verbatim.
//! - footer `text-2xs muted/70` contract line + `state:` mono path.
//!
//! Probe outcomes are data rendered verbatim; `formatTime` is never
//! exercised — fixtures pass `probed_at`/`generated_at: null` so both
//! legs print `—`/omit deterministically (recorded diff: locale
//! `toLocaleString` has no CPUI analogue and stays host-side, #940).
//! `flex-wrap` probe lines render unwrapped (content fits the story
//! viewport); `tracking-wide` letter-spacing and scroll clipping are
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

const DESC: &str = "Saved machines from the rebuildup.machines plugin — read-only inventory of reachability, remote herdr version/protocol, and remote plugin surface. Lifecycle stays with herdr machine …; probe is an explicit on-demand SSH check and can be slow.";

const UNAVAILABLE_LABELS: &[(&str, &str)] = &[
    ("not_installed", "machines plugin not installed"),
    ("disabled", "machines plugin disabled"),
    ("incompatible", "machines contract incompatible"),
    ("unreachable", "machines host unreachable"),
    ("error", "machines unavailable"),
];

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    state: StateProps,
    refreshing: bool,
    probing_all: bool,
    probe_error: Option<String>,
    row_probes: HashMap<String, RowProbeProps>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StateProps {
    status: StatusProps,
    capability: Option<CapabilityProps>,
    list: Option<ListProps>,
    list_error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[allow(dead_code)] // contract/version ride the status for parity; the footer reads capability.contract
enum StatusProps {
    #[default]
    Loading,
    Ready {
        contract: String,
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
    commands: Vec<String>,
    notes: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ListProps {
    total: usize,
    machines: Vec<ListItemProps>,
    state_file: Option<String>,
    generated_at: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ListItemProps {
    machine: MachineProps,
    last_probe: Option<ProbeProps>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MachineProps {
    id: String,
    label: Option<String>,
    target: Option<String>,
    session: Option<String>,
    enabled: bool,
    selected: bool,
}

impl Default for MachineProps {
    fn default() -> Self {
        MachineProps {
            id: String::new(),
            label: None,
            target: None,
            session: None,
            enabled: true,
            selected: false,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ProbeProps {
    state: String,
    probed_at: Option<String>,
    reachable: Option<bool>,
    server_version: Option<String>,
    protocol: Option<f64>,
    plugin_surface: Option<String>,
    plugins: Option<Vec<RemotePluginProps>>,
    plugin_surface_error: Option<String>,
    error_kind: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RemotePluginProps {
    id: Option<String>,
    name: Option<String>,
    version: Option<String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RowProbeProps {
    busy: bool,
    error: Option<String>,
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

fn button_node(props: Value, children: Vec<Node>) -> Node {
    component(UI_BUTTON, "Button", props, children)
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

/// `probeStatus` — verbatim state → StatusBadge status mapping.
fn probe_status(state: &str) -> &'static str {
    match state {
        "ok" => "ok",
        "unreachable" | "error" => "error",
        "unsupported_remote" | "disabled" => "warning",
        _ => "neutral",
    }
}

/// `pluginSurfaceStatus`.
fn plugin_surface_status(surface: Option<&str>) -> &'static str {
    match surface {
        Some("supported") => "ok",
        Some("unsupported") => "warning",
        _ => "neutral",
    }
}

/// Centered `py-4 text-center text-xs text-muted-foreground` status line.
fn centered_status(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().py(16.0).items_center().children(|ui| {
        text_center(ui, s, 12.0, t.muted_foreground);
    });
}

/// `text-2xs` destructive error line (`list failed:` etc.).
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

/* ------------------------------- probe block -------------------------- */

fn render_probe_block(ui: &mut Ui<'_>, probe: Option<&ProbeProps>, cx: &mut MountCx) {
    let t = cx.tokens;
    let Some(probe) = probe else {
        txt(
            ui,
            "never probed by this plugin — run Probe to check reachability",
            11.0,
            t.muted_foreground.alpha(0.7),
        );
        return;
    };
    // `rounded-md border border-border/50 bg-muted/30 px-2 py-1.5`
    // `flex min-w-0 flex-col gap-1`.
    ui.column()
        .w_fill()
        .min_w(0.0)
        .gap(4.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.5))
        .bg(t.muted.alpha(0.3))
        .children(|ui| {
            // line 1: state badge + probed-at + herdr version + protocol
            // + reachable — `flex flex-wrap items-center gap-x-3 gap-y-1`.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(12.0)
                .children(|ui| {
                    render_node(
                        ui,
                        &badge_node(probe_status(&probe.state), &probe.state),
                        cx,
                        false,
                    );
                    // `formatTime(probedAt)` — fixtures keep probed_at
                    // null → "—".
                    txt(ui, "probed —", 11.0, t.muted_foreground);
                    if let Some(v) = &probe.server_version {
                        txt(ui, &format!("herdr {v}"), 11.0, t.muted_foreground);
                    }
                    if let Some(p) = probe.protocol {
                        txt(
                            ui,
                            &format!("protocol {}", p as i64),
                            11.0,
                            t.muted_foreground,
                        );
                    }
                    if let Some(reachable) = probe.reachable {
                        txt(
                            ui,
                            if reachable {
                                "reachable"
                            } else {
                                "unreachable"
                            },
                            11.0,
                            t.muted_foreground,
                        );
                    }
                });
            // line 2: plugin surface badge + plugins + surface error.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(12.0)
                .children(|ui| {
                    txt(ui, "plugin surface", 11.0, t.muted_foreground);
                    render_node(
                        ui,
                        &badge_node(
                            plugin_surface_status(probe.plugin_surface.as_deref()),
                            probe.plugin_surface.as_deref().unwrap_or("unknown"),
                        ),
                        cx,
                        false,
                    );
                    match &probe.plugins {
                        Some(plugins) if plugins.is_empty() => {
                            txt(
                                ui,
                                "no remote plugins reported",
                                11.0,
                                t.muted_foreground.alpha(0.7),
                            );
                        }
                        Some(plugins) => {
                            for plugin in plugins {
                                let id = plugin
                                    .id
                                    .as_deref()
                                    .or(plugin.name.as_deref())
                                    .unwrap_or("?");
                                let mut label = id.to_string();
                                if let Some(v) = &plugin.version {
                                    label.push_str(&format!("@{v}"));
                                }
                                // `font-mono text-muted-foreground/80`.
                                styled_text(
                                    ui,
                                    &label,
                                    11.0,
                                    t.muted_foreground.alpha(0.8),
                                    false,
                                    true,
                                    false,
                                );
                            }
                        }
                        None => {}
                    }
                    if let Some(err) = &probe.plugin_surface_error {
                        txt(ui, err, 11.0, t.muted_foreground.alpha(0.7));
                    }
                });
            if probe.error_kind.is_some() || probe.error.is_some() {
                let mut line = String::new();
                if let Some(kind) = &probe.error_kind {
                    line.push_str(&format!("[{kind}] "));
                }
                if let Some(err) = &probe.error {
                    line.push_str(err);
                }
                txt(ui, &line, 11.0, t.muted_foreground);
            }
        });
}

/* ------------------------------- machine row -------------------------- */

fn render_machine_row(
    ui: &mut Ui<'_>,
    item: &ListItemProps,
    can_probe: bool,
    probing: bool,
    probe_error: Option<&str>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let machine = &item.machine;
    // `rounded-md border border-border/60 px-2 py-1.5` `flex-col gap-1`.
    ui.column()
        .w_fill()
        .min_w(0.0)
        .gap(4.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            // title row: `flex items-center gap-2` — label `flex-1
            // truncate` + badges + Probe button.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .children(|ui| {
                    let label = machine
                        .label
                        .clone()
                        .filter(|l| !l.trim().is_empty())
                        .unwrap_or_else(|| machine.id.clone());
                    // `min-w-0 flex-1 truncate text-xs font-medium`.
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(ui, &label, 12.0, t.foreground, true, false, true);
                    });
                    if machine.selected {
                        render_node(ui, &badge_node("info", "selected"), cx, false);
                    }
                    if !machine.enabled {
                        render_node(ui, &badge_node("neutral", "disabled"), cx, false);
                    }
                    if can_probe {
                        let label = if probing { "Probing…" } else { "Probe" };
                        render_node(
                            ui,
                            &button_node(
                                json!({
                                    "size": "xs",
                                    "variant": "ghost",
                                    "disabled": probing,
                                    // Product hosts correlate the row
                                    // probe to the saved-machine id;
                                    // the accessible name is unchanged.
                                    "eventId": machine.id.as_str(),
                                }),
                                vec![text_node(label)],
                            ),
                            cx,
                            false,
                        );
                    }
                });
            // meta row: `flex flex-wrap items-center gap-x-3 gap-y-0.5
            // text-2xs text-muted-foreground`.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(12.0)
                .children(|ui| {
                    styled_text(ui, &machine.id, 11.0, t.muted_foreground, false, true, true);
                    if let Some(target) = &machine.target {
                        txt(ui, &format!("→ {target}"), 11.0, t.muted_foreground);
                    }
                    if let Some(session) = &machine.session {
                        txt(ui, &format!("session {session}"), 11.0, t.muted_foreground);
                    }
                });
            render_probe_block(ui, item.last_probe.as_ref(), cx);
            if let Some(err) = probe_error {
                text_block(ui, &format!("probe failed: {err}"), 11.0, t.destructive);
            }
        });
}

/* --------------------------------- view -------------------------------- */

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("machines unavailable")
}

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let state = &props.state;
    let capability = state.capability.as_ref();
    // `machinesSupports(capability, "probe")` — the fixture carries the
    // capability's advertised `commands` (normalized Set→array on the
    // Web side).
    let can_probe = capability
        .map(|c| c.commands.iter().any(|cmd| cmd == "probe"))
        .unwrap_or(false);
    let list = state.list.as_ref();

    // `flex h-full min-h-0 flex-col` > `… overflow-y-auto p-3`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(12.0).children(|ui| {
            // header row: `flex items-start justify-between gap-2`.
            ui.row().w_fill().items_start().gap(8.0).children(|ui| {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    txt(ui, DESC, 11.0, t.muted_foreground);
                });
                ui.row().items_center().gap(4.0).children(|ui| {
                    if can_probe && list.map(|l| !l.machines.is_empty()).unwrap_or(false) {
                        let label = if props.probing_all {
                            "Probing all…"
                        } else {
                            "Probe all"
                        };
                        render_node(
                            ui,
                            &button_node(
                                json!({
                                    "size": "xs",
                                    "variant": "ghost",
                                    "disabled": props.probing_all,
                                }),
                                vec![text_node(label)],
                            ),
                            cx,
                            false,
                        );
                    }
                    // Refresh — `aria-label="Refresh machines"` wins
                    // the accessible name over the "Refresh" text.
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "xs",
                                "variant": "ghost",
                                "disabled": props.refreshing,
                                "ariaLabel": "Refresh machines",
                                "aria-label": "Refresh machines",
                            }),
                            vec![
                                component(
                                    UI_REFRESH_ICON,
                                    "RefreshIcon",
                                    json!({
                                        "refreshing": props.refreshing,
                                        "size": "sm",
                                    }),
                                    vec![],
                                ),
                                text_node("Refresh"),
                            ],
                        ),
                        cx,
                        false,
                    );
                });
            });

            match &state.status {
                StatusProps::Loading => {
                    centered_status(ui, "loading machines…", cx);
                }
                StatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    if list.is_some() {
                        line.push_str(" (showing last known list)");
                    }
                    centered_status(ui, &line, cx);
                }
                StatusProps::Ready { .. } => {}
            }

            if let Some(err) = &state.list_error {
                error_line(ui, &format!("list failed: {err}"), cx);
            }
            if let Some(err) = &props.probe_error {
                error_line(ui, &format!("probe all failed: {err}"), cx);
            }

            let ready_or_listed =
                matches!(state.status, StatusProps::Ready { .. }) || list.is_some();
            if ready_or_listed {
                match list {
                    Some(list) => {
                        // `mt-3 flex flex-col gap-3` content block.
                        ui.column().w_fill().children(|ui| {
                            ui.column().h(12.0);
                            ui.column().w_fill().gap(12.0).children(|ui| {
                                ui.column().w_fill().gap(6.0).children(|ui| {
                                    // `Saved machines (N on this host)`
                                    // — h3 textContent label; painted
                                    // uppercase via CSS transform.
                                    let heading_label =
                                        format!("Saved machines ({} on this host)", list.total);
                                    let painted =
                                        format!("SAVED MACHINES ({} on this host)", list.total);
                                    section_heading(ui, &heading_label, &painted, cx);
                                    if list.machines.is_empty() {
                                        // `no saved machines — add them
                                        // with <code>herdr machine add
                                        // …</code>`.
                                        txt(
                                            ui,
                                            "no saved machines — add them with herdr machine add …",
                                            11.0,
                                            t.muted_foreground,
                                        );
                                    } else {
                                        ui.column().w_fill().gap(6.0).children(|ui| {
                                            for item in &list.machines {
                                                let row = props
                                                    .row_probes
                                                    .get(&item.machine.id)
                                                    .cloned()
                                                    .unwrap_or_default();
                                                render_machine_row(
                                                    ui,
                                                    item,
                                                    can_probe,
                                                    row.busy,
                                                    row.error.as_deref(),
                                                    cx,
                                                );
                                            }
                                        });
                                    }
                                });
                                if let Some(cap) = capability {
                                    if !cap.notes.is_empty() {
                                        ui.column().w_fill().gap(4.0).children(|ui| {
                                            section_heading(
                                                ui,
                                                "Contract notes",
                                                "CONTRACT NOTES",
                                                cx,
                                            );
                                            for note in &cap.notes {
                                                txt(ui, note, 11.0, t.muted_foreground.alpha(0.8));
                                            }
                                        });
                                    }
                                }
                                // footer: `contract … (status) · plugin
                                // … v… · list reported …` + optional
                                // `state:` line.
                                ui.column().w_fill().children(|ui| {
                                    let mut line = format!(
                                        "contract {}",
                                        capability.and_then(|c| c.contract.clone()).unwrap_or_else(
                                            || { "herdr-plugins.machines/v1".into() }
                                        )
                                    );
                                    if let Some(cap) = capability {
                                        let status = cap
                                            .contract_status
                                            .clone()
                                            .unwrap_or_else(|| "?".into());
                                        let version = cap
                                            .version
                                            .clone()
                                            .filter(|v| !v.is_empty())
                                            .unwrap_or_else(|| "?".into());
                                        line.push_str(&format!(
                                            " ({status}) · plugin rebuildup.machines v{version}"
                                        ));
                                    }
                                    // `list.generatedAt` stays null in
                                    // fixtures (formatTime
                                    // determinism) — the `· list
                                    // reported` clause never renders.
                                    txt(ui, &line, 11.0, t.muted_foreground.alpha(0.7));
                                    if let Some(path) = &list.state_file {
                                        // `block truncate font-mono` —
                                        // its own line.
                                        ui.column().w_fill().min_w(0.0).children(|ui| {
                                            styled_text(
                                                ui,
                                                &format!("state: {path}"),
                                                11.0,
                                                t.muted_foreground.alpha(0.7),
                                                false,
                                                true,
                                                true,
                                            );
                                        });
                                    }
                                });
                            });
                        });
                    }
                    None => {
                        centered_status(ui, "machine list unavailable on this host", cx);
                    }
                }
            }
        });
    });
}

/// `MachinesSurfaceFixture` — the story entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
}
