//! CPUI port of `AutomationsSurfaceView` in
//! `src/components/plugins/agents/AutomationsSurface.tsx` (issue #939,
//! `automations.surface`), driven by the `AutomationsSurfaceFixture`
//! story fixture.
//!
//! The real surface needs the automations store + `plugin_call`
//! bridge, so the fixture takes the resolved `AutomationsMachineState`,
//! the standalone capability probe (`cap`: absent/`null` → no mutation
//! UI — the Web `undefined`/`null` legs render identically), expansion
//! state, per-task run-history slots and the pending-mutation dialog
//! as props. This module mirrors the view's JSX:
//!
//! - `DialogPanel` (`space-y-4 p-6`) → padded column, 24px padding /
//!   16px gaps; `SurfacePanelHeader` via the shared `surfaceLayout`
//!   port with the reconcile (`HistoryIcon`, `icon-xs` ghost,
//!   `aria-label="Reconcile missed runs"`) and refresh (`RefreshIcon`,
//!   `aria-label="Refresh automations"`) actions.
//! - loading: `SurfaceLoadingRows "Loading automations…"`;
//!   unavailable: `SurfaceNote` with the reason label + detail +
//!   "(showing last known tasks)" suffix; ready+empty:
//!   `SurfaceEmpty "No scheduled tasks"`.
//! - task rows: `rounded-md border-border/60` card — disclosure
//!   `<button>` (`aria-expanded`, chevron `size-3` rotated -90° when
//!   collapsed → `ChevronRight` approximation, `CalendarClockIcon`
//!   `size-3.5` → `IconName::Calendar`), name `text-sm font-medium` +
//!   `automationsScheduleSummary` `text-2xs`, destination/`next`/`N
//!   runs` `text-2xs` muted line, missed/enabled/driver StatusBadges,
//!   `driver: {detail}` note, `TaskActionsView` ghost-muted xs
//!   Buttons, expanded `TaskRunsView`.
//! - pending mutation → `Dialog`/`DialogContent`/`Header`/`Title`/
//!   `Description`/`Footer` via the shared `ui.dialog` port (only
//!   emitted while open — the Web `open={false}` leg renders
//!   nothing).
//!
//! `formatTime` fixtures keep every timestamp null → `—` (the Web
//! `toLocaleString` has no CPUI analogue; the ISO-slice fallback is a
//! recorded diff, #940). `flex-wrap`, tooltips (`driver:` hover,
//! reconcile `title`), `tracking-wide`, `animate-pulse`/`animate-spin`
//! and the mutation/store/`plugin_call` wiring are #940 application
//! scope. lucide svgs map to `IconName` approximations
//! (`CalendarClock`→`Calendar`, `Trash2`→`Trash`).

use std::collections::{HashMap, HashSet};

use cpui::accesskit::Role;
use cpui::{IconName, Key, Rect, Sizing, Ui};
use serde::Deserialize;
use serde_json::{json, Value};

use super::overlay::type_line_height;
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";
const UI_DIALOG: &str = "src/components/ui/overlays/dialog.tsx";
const LAYOUT: &str = "src/components/plugins/surfaceLayout.tsx";
const SURFACE_TSX: &str = "src/components/plugins/agents/AutomationsSurface.tsx";

const DESC: &str = "Scheduled and event-triggered agent tasks from the rebuildup.automations plugin. Lifecycle actions go through plugin_call; drivers (OS scheduler/watch) run on the host.";

const UNAVAILABLE_LABELS: &[(&str, &str)] = &[
    ("not_installed", "automations plugin not installed"),
    ("disabled", "automations plugin disabled"),
    ("incompatible", "automations contract incompatible"),
    ("unreachable", "automations host unreachable"),
    ("error", "automations unavailable"),
];

/// `AUTOMATIONS_MUTATION_COMMANDS` — the v1 capability document has
/// no `mutation_commands` field, so gating is this allowlist ∩ the
/// advertised flat `commands` list (issue #362).
const MUTATION_COMMANDS: &[&str] = &["set-enabled", "run-now", "delete", "reconcile"];

const WEEKDAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    state: StateProps,
    /// `cap`: absent or `null` both deserialize to `None` — the Web
    /// `undefined`/`null` legs render identically (no mutation UI).
    cap: Option<CapProps>,
    refreshing: bool,
    reconcile_busy: bool,
    expanded_tasks: Vec<String>,
    runs_by_task: HashMap<String, RunsViewProps>,
    pending: Option<PendingProps>,
    busy_task_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CapProps {
    commands: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StateProps {
    status: StatusProps,
    tasks: Vec<TaskProps>,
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
#[serde(default)]
struct TaskProps {
    task_id: String,
    name: String,
    schedule: ScheduleProps,
    enabled: bool,
    destination: DestProps,
    next_run_at: Option<String>,
    run_count: u64,
    missed_total: u64,
    missed_truncated: bool,
    driver: DriverProps,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ScheduleProps {
    #[serde(rename = "type")]
    kind: String,
    every_ms: Option<f64>,
    time_of_day: Option<String>,
    weekdays: Option<Vec<u64>>,
    time_zone: Option<String>,
    run_at: Option<String>,
    on: Option<String>,
    filter: Option<HashMap<String, Value>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DestProps {
    kind: String,
    pane_id: Option<String>,
    agent: Option<String>,
    surface: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct DriverProps {
    state: String,
    detail: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum RunsViewProps {
    /// `undefined`/unknown status reads as loading — the Web
    /// `runs === undefined || status === "loading"` slot.
    #[default]
    Loading,
    Ready {
        runs: Vec<RunProps>,
    },
    Error {
        error: String,
    },
    /// Unknown status reads as loading — the Web `undefined` slot.
    #[serde(other)]
    Other,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RunProps {
    trigger: String,
    scheduled_for: Option<String>,
    status: String,
    derived: bool,
    created_at: Option<String>,
    finished_at: Option<String>,
    result_summary: Option<String>,
    agent_status: Option<String>,
    error_code: Option<String>,
    error_message: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PendingProps {
    task_id: String,
    kind: String,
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

/// `AutomationsGlyph` — lucide-class icon for fixture internals.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "AutomationsGlyph",
        json!({ "icon": icon, "size": size }),
        vec![],
    )
}

/// Styled text run — size/color/medium/truncate knobs. Always
/// single-line (`truncate` is cpui's only nowrap); wrapped in its
/// Tailwind line box since cpui font metrics under-size the rungs.
fn styled_text(
    ui: &mut Ui<'_>,
    s: &str,
    size: f32,
    color: cpui::Color,
    medium: bool,
    mono: bool,
    truncate: bool,
) {
    ui.column()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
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
        });
}

/// `formatEveryMs` — largest even unit suffix, else verbatim ms.
fn format_every_ms(ms: f64) -> String {
    const UNITS: [(f64, &str); 4] = [
        (86_400_000.0, "d"),
        (3_600_000.0, "h"),
        (60_000.0, "m"),
        (1_000.0, "s"),
    ];
    for (size, suffix) in UNITS {
        if ms >= size && ms % size == 0.0 {
            return format!("{}{suffix}", ms / size);
        }
    }
    // `${ms}ms` — trim a trailing `.0` like JS number formatting.
    if ms.fract() == 0.0 {
        format!("{}ms", ms as i64)
    } else {
        format!("{ms}ms")
    }
}

/// `automationsScheduleSummary` — one-line schedule summary; unknown
/// types render their verbatim `type`.
fn schedule_summary(s: &ScheduleProps) -> String {
    match s.kind.as_str() {
        "interval" => match s.every_ms {
            None => "interval (invalid)".to_string(),
            Some(ms) => format!("every {}", format_every_ms(ms)),
        },
        "fixed_time" => {
            let time = s.time_of_day.as_deref().unwrap_or("?");
            let days = match &s.weekdays {
                None => "daily".to_string(),
                Some(ws) => ws
                    .iter()
                    .map(|d| {
                        WEEKDAY_NAMES
                            .get(*d as usize)
                            .map(|n| (*n).to_string())
                            .unwrap_or_else(|| d.to_string())
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            };
            let zone = s
                .time_zone
                .as_ref()
                .map(|z| format!(" ({z})"))
                .unwrap_or_default();
            format!("{days} at {time}{zone}")
        }
        "once" => match &s.run_at {
            None => "once (invalid)".to_string(),
            Some(at) => format!("once at {at}"),
        },
        "event" => {
            let on = s.on.as_deref().unwrap_or("unknown event");
            let filters = match &s.filter {
                None => String::new(),
                Some(f) => {
                    let mut entries: Vec<(&String, &Value)> = f.iter().collect();
                    entries.sort_by(|a, b| a.0.cmp(b.0));
                    let body = entries
                        .iter()
                        .map(|(k, v)| {
                            let v = match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            format!("{k}={v}")
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    if body.is_empty() {
                        String::new()
                    } else {
                        format!(" {body}")
                    }
                }
            };
            format!("on {on}{filters}")
        }
        "webhook" => "webhook (unsupported in v1)".to_string(),
        other => other.to_string(),
    }
}

/// Web `formatTime` — `null` → `—`; otherwise `toLocaleString`, which
/// has no CPUI analogue. Fixtures keep timestamps null; the ISO-slice
/// fallback (`YYYY-MM-DD HH:MM`) is the recorded approximation.
fn format_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };
    let b = iso.as_bytes();
    if b.len() >= 16
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
    {
        return format!("{} {}", &iso[..10], &iso[11..16]);
    }
    iso.to_string()
}

/// `driverStatus` → StatusBadge status (verbatim).
fn driver_status(state: &str) -> &'static str {
    match state {
        "os-scheduler" | "watch" => "ok",
        "install_failed" => "error",
        "stale" => "warning",
        _ => "neutral",
    }
}

/// `runStatus` → StatusBadge status (verbatim).
fn run_status(status: &str) -> &'static str {
    match status {
        "success" => "ok",
        "failed" => "error",
        "missed" | "skipped" => "warning",
        "running" | "scheduled" => "info",
        _ => "neutral",
    }
}

/// `destinationSummary` — pane/launch/other destination text.
fn destination_summary(t: &TaskProps) -> String {
    match t.destination.kind.as_str() {
        "pane" => t
            .destination
            .pane_id
            .as_ref()
            .map(|p| format!("pane {p}"))
            .unwrap_or_else(|| "pane (unknown)".to_string()),
        "launch" => {
            let agent = t.destination.agent.as_deref().unwrap_or("agent");
            let surface = t.destination.surface.as_deref().unwrap_or("surface");
            let parts: Vec<&str> = [agent, surface]
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect();
            if parts.is_empty() {
                "launch".to_string()
            } else {
                parts.join(" → ")
            }
        }
        other => other.to_string(),
    }
}

/// `automationsSupportsMutation` — allowlist ∩ advertised commands;
/// `None` cap (probing/unavailable) → false.
fn supports_mutation(cap: Option<&CapProps>, command: &str) -> bool {
    let Some(cap) = cap else {
        return false;
    };
    MUTATION_COMMANDS.contains(&command) && cap.commands.iter().any(|c| c == command)
}

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("automations unavailable")
}

/* --------------------------- layout node builders --------------------- */

fn layout_node(name: &str, props: Value, children: Vec<Node>) -> Node {
    component(LAYOUT, name, props, children)
}

fn note_node(tone: Option<&str>, text: &str) -> Node {
    let mut props = json!({});
    if let Some(tone) = tone {
        props["tone"] = json!(tone);
    }
    layout_node("SurfaceNote", props, vec![text_node(text)])
}

/* ------------------------------- run row ------------------------------- */

fn run_row(ui: &mut Ui<'_>, run: &RunProps, cx: &mut MountCx) {
    let t = cx.tokens;
    // `flex min-w-0 items-center gap-2 rounded-sm px-1.5 py-1 text-xs`.
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .px(6.0)
        .py(4.0)
        .rounded(2.0)
        .children(|ui| {
            render_node(
                ui,
                &badge_node(run_status(&run.status), &run.status),
                cx,
                false,
            );
            if run.derived {
                render_node(ui, &badge_node("neutral", "derived"), cx, false);
            }
            // `shrink-0` trigger.
            styled_text(
                ui,
                &run.trigger,
                12.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
            // `min-w-0 flex-1 truncate` time span.
            let mut time = if run.scheduled_for.is_some() {
                format!("for {}", format_time(run.scheduled_for.as_deref()))
            } else {
                format_time(run.created_at.as_deref())
            };
            if run.finished_at.is_some() {
                time.push_str(&format!(" → {}", format_time(run.finished_at.as_deref())));
            }
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                styled_text(ui, &time, 12.0, t.muted_foreground, false, false, true);
            });
            if let Some(agent) = &run.agent_status {
                // `shrink-0`.
                styled_text(
                    ui,
                    &format!("agent: {agent}"),
                    12.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
            }
            if let Some(code) = &run.error_code {
                // `min-w-0 truncate text-destructive`.
                let mut err = code.clone();
                if let Some(msg) = &run.error_message {
                    err.push_str(&format!(" — {msg}"));
                }
                styled_text(ui, &err, 12.0, t.destructive, false, false, true);
            }
            if let Some(summary) = &run.result_summary {
                // `min-w-0 flex-1 truncate muted/70`.
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(
                        ui,
                        summary,
                        12.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        true,
                    );
                });
            }
        });
}

/// `TaskRunsView` — resolved run-history slot; `None` reads as
/// loading (the Web `undefined` slot).
fn task_runs(ui: &mut Ui<'_>, runs: Option<&RunsViewProps>, cx: &mut MountCx) {
    match runs {
        None | Some(RunsViewProps::Loading) | Some(RunsViewProps::Other) => {
            render_node(
                ui,
                &layout_node(
                    "SurfaceLoadingRows",
                    json!({ "label": "Loading runs…", "rows": 3 }),
                    vec![],
                ),
                cx,
                false,
            );
        }
        Some(RunsViewProps::Error { error }) => {
            render_node(
                ui,
                &note_node(Some("error"), &format!("runs unavailable: {error}")),
                cx,
                false,
            );
        }
        Some(RunsViewProps::Ready { runs }) => {
            if runs.is_empty() {
                render_node(ui, &note_node(None, "no runs recorded"), cx, false);
            } else {
                // `flex flex-col gap-0.5 pb-1`.
                ui.column().w_fill().gap(2.0).pb(4.0).children(|ui| {
                    for run in runs {
                        run_row(ui, run, cx);
                    }
                });
            }
        }
    }
}

/* ------------------------- task mutations ------------------------------ */

/// The open confirm copy for `pendingKind` — `PENDING_COPY` verbatim.
fn pending_copy(kind: &str, task: &TaskProps) -> Option<(String, String, String, bool)> {
    Some(match kind {
        "disable" => (
            "Disable task?".to_string(),
            format!(
                "\"{}\" stops firing. Owed missed occurrences are materialized as missed runs before the enabled window closes — they will not silently forgive.",
                task.name
            ),
            "Disable".to_string(),
            false,
        ),
        "run-now" => (
            "Run task now?".to_string(),
            format!(
                "Creates a manual run of \"{}\" and delivers its prompt to {} immediately, outside the schedule.",
                task.name,
                destination_summary(task)
            ),
            "Run now".to_string(),
            false,
        ),
        "delete" => (
            "Delete task?".to_string(),
            format!(
                "\"{}\" and all of its run records are removed permanently. This cannot be undone.",
                task.name
            ),
            "Delete".to_string(),
            true,
        ),
        _ => return None,
    })
}

/// `Dialog open` subtree — emitted only while a confirm is open (the
/// Web `open={false}` leg renders nothing).
fn pending_dialog_node(task: &TaskProps, kind: &str, busy: bool) -> Option<Node> {
    let (title, desc, confirm, destructive) = pending_copy(kind, task)?;
    let confirm_label = if busy { "Working…" } else { confirm.as_str() };
    Some(component(
        UI_DIALOG,
        "Dialog",
        json!({ "open": true }),
        vec![component(
            UI_DIALOG,
            "DialogContent",
            json!({ "className": "max-w-md" }),
            vec![
                component(
                    UI_DIALOG,
                    "DialogHeader",
                    json!({}),
                    vec![
                        component(UI_DIALOG, "DialogTitle", json!({}), vec![text_node(&title)]),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(&desc)],
                        ),
                    ],
                ),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    vec![
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": busy }),
                            vec![text_node("Cancel")],
                        ),
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "sm",
                                "variant": if destructive { "destructive" } else { "default" },
                                "disabled": busy,
                            }),
                            vec![text_node(confirm_label)],
                        ),
                    ],
                ),
            ],
        )],
    ))
}

/// `TaskActionsView` — `flex flex-col gap-1 px-2 pb-1.5`; renders
/// nothing while `cap` is unresolved or advertises no mutation.
fn task_actions(
    ui: &mut Ui<'_>,
    task: &TaskProps,
    cap: Option<&CapProps>,
    pending_kind: Option<&str>,
    busy: bool,
    cx: &mut MountCx,
) {
    let can_set = supports_mutation(cap, "set-enabled");
    let can_run = supports_mutation(cap, "run-now");
    let can_del = supports_mutation(cap, "delete");
    if cap.is_none() || (!can_set && !can_run && !can_del) {
        return;
    }
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(4.0)
        .px(8.0)
        .pb(6.0)
        .children(|ui| {
            // `flex items-center gap-1`.
            ui.row().items_center().gap(4.0).children(|ui| {
                if can_set {
                    let (icon, label) = if task.enabled {
                        ("power", "Disable")
                    } else {
                        ("power", "Enable")
                    };
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "xs",
                                "variant": "ghost-muted",
                                "disabled": busy,
                            }),
                            vec![glyph_node(icon, 14.0), text_node(label)],
                        ),
                        cx,
                        false,
                    );
                }
                if can_run {
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "xs",
                                "variant": "ghost-muted",
                                "disabled": busy,
                            }),
                            vec![glyph_node("play", 14.0), text_node("Run now")],
                        ),
                        cx,
                        false,
                    );
                }
                if can_del {
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "xs",
                                "variant": "ghost-destructive",
                                "disabled": busy,
                            }),
                            vec![glyph_node("trash-2", 14.0), text_node("Delete")],
                        ),
                        cx,
                        false,
                    );
                }
                if busy {
                    styled_text(
                        ui,
                        "working…",
                        12.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                }
            });
            if let Some(kind) = pending_kind {
                if let Some(node) = pending_dialog_node(task, kind, busy) {
                    render_node(ui, &node, cx, false);
                }
            }
        });
}

/* ------------------------------ task row ------------------------------- */

/// Semantic button surface for the disclosure row — full-size canvas
/// carries `Role::Button` + the DOM `textContent` label and records
/// `click:{label}` (evidence-only; the fixture toggle is a noop here).
/// `live_id` carries the product routing id — live clicks emit
/// `click:Automations task:{id}` instead of the composite label.
fn row_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    live_id: Option<&str>,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.stack().w_fill().children(|ui| {
        let prev_icon = cx.in_button_icon;
        cx.in_button_icon = true;
        build(ui, cx);
        cx.in_button_icon = prev_icon;
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(label.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        if canvas.clicked()
            || ui.key_pressed_on(&canvas, Key::Space)
            || ui.key_pressed_on(&canvas, Key::Enter)
        {
            match live_id {
                Some(id) => cx.events.push(format!("click:Automations task:{id}")),
                None => cx.events.push(format!("click:{label}")),
            }
        }
    });
}

/// Painted lucide-class glyph inside hand-rendered rows — bumps
/// `assets_icon` like the registered glyph components (issue #939
/// asset axis).
fn paint_glyph(ui: &mut Ui<'_>, cx: &mut MountCx, name: IconName, size: f32, color: cpui::Color) {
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

/// Per-row mutation context — capability probe, the open confirm
/// (when it targets this task) and the busy flag.
struct RowCtx<'a> {
    cap: Option<&'a CapProps>,
    pending: Option<&'a PendingProps>,
    busy: bool,
}

fn task_row(
    ui: &mut Ui<'_>,
    task: &TaskProps,
    expanded: bool,
    runs: Option<&RunsViewProps>,
    ctx: &RowCtx<'_>,
    live: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let schedule = schedule_summary(&task.schedule);
    let destination = destination_summary(task);
    // `next_run_at !== null ? formatTime(...) : "—"` — format_time
    // already maps `None` → `—`.
    let next = format_time(task.next_run_at.as_deref());
    let runs_label = format!(
        "{} run{}",
        task.run_count,
        if task.run_count == 1 { "" } else { "s" }
    );

    // DOM `textContent` of the disclosure button (no inserted spaces).
    let mut button_label = format!(
        "{}{}{}next {}{}",
        task.name, schedule, destination, next, runs_label
    );
    if task.missed_total > 0 {
        button_label.push_str(&format!(
            "{} missed{}",
            task.missed_total,
            if task.missed_truncated { "+" } else { "" }
        ));
    }
    button_label.push_str(if task.enabled { "enabled" } else { "disabled" });
    button_label.push_str(&task.driver.state);

    // `rounded-md border border-border/60`.
    ui.column()
        .w_fill()
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            // Disclosure `<button>` — `flex w-full min-w-0
            // items-center gap-2 rounded-md px-2 py-1.5 text-left
            // text-xs`.
            row_button(
                ui,
                cx,
                &button_label,
                live.then_some(task.task_id.as_str()),
                |ui, cx| {
                let t = cx.tokens;
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .gap(8.0)
                    .px(8.0)
                    .py(6.0)
                    .rounded(6.0)
                    .children(|ui| {
                        // ChevronDown `size-3` + `-rotate-90` when
                        // collapsed → ChevronRight approximation
                        // (aria-hidden; rotation has no icon API).
                        paint_glyph(
                            ui,
                            cx,
                            if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            },
                            12.0,
                            t.muted_foreground,
                        );
                        // CalendarClockIcon `size-3.5` → Calendar.
                        paint_glyph(ui, cx, IconName::Calendar, 14.0, t.muted_foreground);
                        // `min-w-0 flex-1` name/schedule + meta block.
                        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                            // `flex min-w-0 items-baseline gap-2`.
                            ui.row()
                                .w_fill()
                                .min_w(0.0)
                                .items_baseline()
                                .gap(8.0)
                                .children(|ui| {
                                    styled_text(
                                        ui,
                                        &task.name,
                                        14.0,
                                        t.foreground,
                                        true,
                                        false,
                                        true,
                                    );
                                    styled_text(
                                        ui,
                                        &schedule,
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        false,
                                        true,
                                    );
                                });
                            // `flex min-w-0 items-center gap-2
                            // text-2xs muted/70`.
                            ui.row()
                                .w_fill()
                                .min_w(0.0)
                                .items_center()
                                .gap(8.0)
                                .children(|ui| {
                                    styled_text(
                                        ui,
                                        &destination,
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        true,
                                    );
                                    styled_text(
                                        ui,
                                        &format!("next {next}"),
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        false,
                                    );
                                    styled_text(
                                        ui,
                                        &runs_label,
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        false,
                                    );
                                });
                        });
                        if task.missed_total > 0 {
                            render_node(
                                ui,
                                &badge_node(
                                    "warning",
                                    &format!(
                                        "{} missed{}",
                                        task.missed_total,
                                        if task.missed_truncated { "+" } else { "" }
                                    ),
                                ),
                                cx,
                                false,
                            );
                        }
                        render_node(
                            ui,
                            &badge_node(
                                if task.enabled { "ok" } else { "neutral" },
                                if task.enabled { "enabled" } else { "disabled" },
                            ),
                            cx,
                            false,
                        );
                        render_node(
                            ui,
                            &badge_node(driver_status(&task.driver.state), &task.driver.state),
                            cx,
                            false,
                        );
                    });
            });

            // `driver: {detail}` note — Tooltip trigger text; the
            // hover popup is interaction scope (#940).
            if let Some(detail) = task.driver.detail.as_deref().filter(|d| !d.is_empty()) {
                ui.column().w_fill().px(32.0).pb(4.0).children(|ui| {
                    styled_text(
                        ui,
                        &format!("driver: {detail}"),
                        11.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        true,
                    );
                });
            }

            let pending_kind = ctx
                .pending
                .filter(|p| p.task_id == task.task_id)
                .map(|p| p.kind.as_str());
            task_actions(ui, task, ctx.cap, pending_kind, ctx.busy, cx);

            if expanded {
                task_runs(ui, runs, cx);
            }
        });
}

/* --------------------------------- view -------------------------------- */

fn header_node(props: &FixtureProps, cap: Option<&CapProps>, live: bool) -> Node {
    let mut actions: Vec<Node> = Vec::new();
    if supports_mutation(cap, "reconcile") {
        let mut reconcile = json!({
            "size": "icon-xs",
            "variant": "ghost",
            "disabled": props.reconcile_busy,
            "ariaLabel": "Reconcile missed runs",
            "aria-label": "Reconcile missed runs",
        });
        if live {
            reconcile["eventId"] = json!("reconcile");
        }
        actions.push(component(
            UI_BUTTON,
            "Button",
            reconcile,
            vec![glyph_node("history", 14.0)],
        ));
    }
    let mut refresh = json!({
        "size": "icon-xs",
        "variant": "ghost",
        "disabled": props.refreshing,
        "ariaLabel": "Refresh automations",
        "aria-label": "Refresh automations",
    });
    if live {
        refresh["eventId"] = json!("refresh");
    }
    actions.push(component(
        UI_BUTTON,
        "Button",
        refresh,
        vec![component(
            UI_REFRESH_ICON,
            "RefreshIcon",
            json!({ "refreshing": props.refreshing, "size": "sm" }),
            vec![],
        )],
    ));
    layout_node(
        "SurfacePanelHeader",
        json!({ "title": "Automations", "description": DESC }),
        actions,
    )
}

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx, live: bool) {
    let state = &props.state;
    let tasks_empty = state.tasks.is_empty();
    let expanded: HashSet<String> = props.expanded_tasks.iter().cloned().collect();

    // `flex h-full min-h-0 flex-col` > DialogPanel `space-y-4 p-6`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .p(24.0)
            .gap(16.0)
            .children(|ui| {
                render_node(ui, &header_node(props, props.cap.as_ref(), live), cx, false);

                match &state.status {
                    StatusProps::Loading if tasks_empty => {
                        render_node(
                            ui,
                            &layout_node(
                                "SurfaceLoadingRows",
                                json!({ "label": "Loading automations…" }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                    }
                    StatusProps::Unavailable { reason, detail } => {
                        let mut line = unavailable_label(reason).to_string();
                        if let Some(d) = detail {
                            line.push_str(&format!(" — {d}"));
                        }
                        if !tasks_empty {
                            line.push_str(" (showing last known tasks)");
                        }
                        render_node(ui, &note_node(None, &line), cx, false);
                    }
                    _ => {}
                }

                if matches!(state.status, StatusProps::Ready { .. }) && tasks_empty {
                    render_node(
                        ui,
                        &layout_node(
                            "SurfaceEmpty",
                            json!({ "title": "No scheduled tasks" }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                }

                if !tasks_empty {
                    // `flex flex-col gap-1`.
                    ui.column().w_fill().gap(4.0).children(|ui| {
                        for task in &state.tasks {
                            let is_expanded = expanded.contains(&task.task_id);
                            let row_ctx = RowCtx {
                                cap: props.cap.as_ref(),
                                pending: props.pending.as_ref(),
                                busy: props
                                    .busy_task_id
                                    .as_deref()
                                    .map(|b| b == task.task_id)
                                    .unwrap_or(false),
                            };
                            task_row(
                                ui,
                                task,
                                is_expanded,
                                props.runs_by_task.get(&task.task_id),
                                &row_ctx,
                                live,
                                cx,
                            );
                        }
                    });
                }
            });
    });
}

/* ------------------------------ fixture -------------------------------- */

/// `AutomationsSurfaceFixture` — the story entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx, false);
}

/// `render_live` — the real-data Automations surface (issue #1817):
/// the same `FixtureProps` JSON shape fed from the live store/dialog
/// state. The read-only unit passes `cap: null`, so mutation controls
/// never render; live clicks emit structured `click:Automations …`
/// events the shell routes to `SurfaceDataHost::automations_action`.
pub fn render_live(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx, true);
}

/// `AutomationsGlyph` — lucide-class icon for fixture internals
/// (button glyphs, header action icons). `icon` is the lucide key;
/// `size` px. Approximations: `calendar-clock`→`Calendar`,
/// `trash-2`→`Trash`, `chevron-down`→`ChevronDown`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "power" => IconName::Power,
        "play" => IconName::Play,
        "trash-2" => IconName::Trash,
        "history" => IconName::History,
        "chevron-down" => IconName::ChevronDown,
        "calendar-clock" => IconName::Calendar,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
