//! CPUI fixture-driven port of `src/components/plugins/services/SessionsSurface.tsx`
//! (issue #939, program #908 — `sessions.surface`; plugin contract
//! `herdr-plugins.session/v1`, issues #981 reads + #990 mutations).
//!
//! The Web surface splits into `SessionsSurface` (container: store
//! subscription, refresh, expand toggle) and the pure
//! `SessionsSurfaceView` + `SessionsSurfaceFixture` story entry point.
//! This module ports the view: header explainer + Refresh ghost `xs`
//! Button, loading/unavailable centered lines, the `listError` box,
//! empty/truncated copy, `SessionRow` composite buttons (StatusBadge +
//! shortId + origin/parent + `Nb/Me · runtime` + time), the lazy
//! `DetailSection` (objective/parent/bindings/executions/external
//! refs + gated Fork/Close buttons) and the fork/close confirm
//! dialogs.
//!
//! Fixture props are the view's own prop envelope in camelCase; the
//! store's lazy `show` cache is exposed as an optional `details` map
//! (keyed by session id) and the bridge snapshot as an optional
//! `snapshot` prop so expanded rows render the same read-only/jump
//! split the Web leg gets from `useSessionDetail`/`useBridgeState`.
//! `onRefresh`/`onToggle` are noop in the fixture on both legs.
//!
//! Recorded approximations:
//! - `toLocaleString` has no CPUI analogue → ISO-slice `YYYY-MM-DD
//!   HH:MM` fallback (same as the sibling surfaces).
//! - `hover:bg-accent/40` row hover, `uppercase`/`tracking-wide`
//!   heading cosmetics and `animate-spin` on the refresh glyph are
//!   not expressible in the static mount.
//! - `flex-wrap` binding/execution rows render unwrapped; content
//!   fits the story viewport.

use std::collections::{HashMap, HashSet};

use cpui::accesskit::Role;
use cpui::{Key, Sizing, Ui};
use serde::Deserialize;
use serde_json::{json, Value};

use super::overlay::{surface, text as txt, text_block, text_center};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::sessions::{
    self, resolve_session_binding_target, sessions_supports_mutation, SessionStage, SessionsDialog,
    FORK_RELATIONSHIPS, SESSIONS_PLUGIN_ID,
};
use protocol_codec::SessionSnapshot;

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_DIALOG: &str = "src/components/ui/overlays/dialog.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";

pub(crate) const SESSION_DIALOG: &str = "sessions-mutation";

const DESC: &str = "Logical sessions from the rebuildup.sessions plugin — a harness/provider/execution-independent ledger. Reads plus allowlisted close/fork mutations; bindings link native sessions, executions record where the logical session ran.";

const UNAVAILABLE_LABELS: &[(&str, &str)] = &[
    ("not_installed", "sessions plugin not installed"),
    ("disabled", "sessions plugin disabled"),
    ("incompatible", "sessions contract incompatible"),
    ("unreachable", "sessions host unreachable"),
    ("error", "sessions unavailable"),
];

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    machine: String,
    state: StateProps,
    expanded_id: Option<String>,
    refreshing: bool,
    /// Lazy `show` cache projection keyed by session id — the fixture
    /// equivalent of `useSessionDetail`; absent = `idle`.
    details: HashMap<String, DetailEntryProps>,
    /// Bridge `SessionSnapshot` for `herdr.agent_session:` binding
    /// resolution (agents first, panes fallback).
    snapshot: Option<Value>,
    /// Pinned open mutation dialog (fork/close) inside the expanded
    /// detail — the Web leg reaches it via row buttons.
    dialog: Option<DialogProps>,
    /// Live editor, independent of row visibility during refresh.
    editor: Option<SessionsDialog>,
    confirmed: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StateProps {
    status: StatusProps,
    sessions: Vec<SummaryProps>,
    total: Option<f64>,
    list_error: Option<ErrorProps>,
    /// `SessionsMachineState.capability` — last successful probe;
    /// gates the fork/close buttons.
    capability: Option<CapabilityProps>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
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
struct ErrorProps {
    summary: String,
    detail: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CapabilityProps {
    commands: Vec<String>,
    mutation_commands: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SummaryProps {
    id: String,
    status: String,
    revision: f64,
    origin: String,
    parent: Option<String>,
    created_at: String,
    updated_at: String,
    bindings: f64,
    executions: f64,
    last_runtime: Option<String>,
}

/// `SessionDetailState` union — `useSessionDetail`'s return shape.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum DetailEntryProps {
    Idle,
    Loading,
    Ready { session: Box<DetailProps> },
    Error { summary: String, detail: Option<String> },
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct DetailProps {
    id: String,
    status: String,
    revision: f64,
    origin: String,
    objective: ObjectiveProps,
    parent: Option<ParentProps>,
    bindings: Vec<BindingProps>,
    executions: Vec<ExecutionProps>,
    external_refs: Vec<ExternalRefProps>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ObjectiveProps {
    refs: Vec<String>,
    note: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ParentProps {
    session_id: String,
    relationship: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct BindingProps {
    binding_id: String,
    kind: String,
    session_namespace: String,
    session_ref: String,
    run_ref: Option<String>,
    cwd: Option<String>,
    first_seen_at: String,
    last_seen_at: String,
    status: String,
    source: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ExecutionProps {
    seq: f64,
    observed_at: String,
    runtime: String,
    host: Option<String>,
    surface: SurfaceProps,
    route: Option<String>,
    cwd: Option<String>,
    generation: Option<GenerationProps>,
    external: Vec<ExternalRefProps>,
    intent: Option<String>,
    note: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SurfaceProps {
    kind: String,
    refs: HashMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GenerationProps {
    agent_session: Option<String>,
    seq: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ExternalRefProps {
    kind: String,
    value: String,
}

/// Pinned open dialog — `dialog === "fork" | "close"` on the Web leg.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum DialogProps {
    Fork {
        relationship: String,
        note: String,
        busy: bool,
        error: Option<String>,
        conflict: bool,
    },
    Close {
        note: String,
        busy: bool,
        error: Option<String>,
        conflict: bool,
    },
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

/// `shortId` — `id.length > 14 ? id.slice(0,12) + "…" : id`.
fn short_id(id: &str) -> String {
    if id.chars().count() > 14 {
        let head: String = id.chars().take(12).collect();
        format!("{head}…")
    } else {
        id.to_string()
    }
}

/// `formatTime` — `""` → `—`; otherwise `toLocaleString`, approximated
/// as the ISO `YYYY-MM-DD HH:MM` slice like the sibling surfaces.
fn format_time(iso: &str) -> String {
    if iso.is_empty() {
        return "—".to_string();
    }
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

/// `sessionStatusBadge` — verbatim status → StatusBadge status.
fn session_status_badge(status: &str) -> &'static str {
    match status {
        "active" => "info",
        "closed" => "neutral",
        "transferred" | "forked" => "warning",
        _ => {
            if status.is_empty() {
                "neutral"
            } else {
                "warning"
            }
        }
    }
}

/// Centered `py-4 text-center text-xs text-muted-foreground` status line.
fn centered_status(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().py(16.0).items_center().children(|ui| {
        text_center(ui, s, 12.0, t.muted_foreground);
    });
}

/// `text-2xs` (`11px`) muted run.
fn muted(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    txt(ui, s, 11.0, cx.tokens.muted_foreground);
}

/// `text-2xs text-muted-foreground/70` run.
fn muted70(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    txt(ui, s, 11.0, cx.tokens.muted_foreground.alpha(0.7));
}

/// `text-2xs text-muted-foreground/60` run.
fn muted60(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    txt(ui, s, 11.0, cx.tokens.muted_foreground.alpha(0.6));
}

/// `text-2xs text-destructive` error line.
fn error_line(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    text_block(ui, s, 11.0, cx.tokens.destructive);
}

/// Uppercase section heading (`bindings`/`executions`/`external refs`)
/// — `text-2xs font-medium uppercase tracking-wide
/// text-muted-foreground`; `heading_label` is the DOM textContent.
fn section_heading(ui: &mut Ui<'_>, heading_label: &str, painted: &str, cx: &MountCx) {
    let t = cx.tokens;
    surface(ui, Role::Heading, heading_label, true, false, |ui| {
        styled_text(ui, painted, 11.0, t.muted_foreground, true, false, false);
    });
}

/* ------------------------- semantic row/button ------------------------ */

/// Semantic button surface for the composite `SessionRow` toggle and
/// inline `Open pane` jumps — canvas carries `Role::Button` + the DOM
/// `textContent` label; clicks push `click:{label}` or
/// `click:{label}:{eventId}` when the row carries an id (fixture
/// handlers are noops on both legs).
fn row_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    event_id: Option<&str>,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.stack().w_fill().children(|ui| {
        build(ui, cx);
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
            // `click:{label}:{eventId}` — the Button `eventId`
            // convention; the session row carries its id so the host
            // can route the toggle without parsing the a11y name.
            match event_id {
                Some(id) if !id.is_empty() => {
                    cx.events.push(format!("click:{label}:{id}"));
                }
                _ => cx.events.push(format!("click:{label}")),
            }
        }
    });
}

/// Ghost `xs` Button node — shared by Refresh/Fork/Close/Open pane.
fn ghost_xs_button(label: &str, disabled: bool, aria_label: Option<&str>) -> Node {
    let mut props = json!({ "size": "xs", "variant": "ghost", "disabled": disabled });
    if let Some(aria) = aria_label {
        props["aria-label"] = json!(aria);
        props["ariaLabel"] = json!(aria);
    }
    component(UI_BUTTON, "Button", props, vec![text_node(label)])
}

/* ------------------------------ detail rows --------------------------- */

/// `BindingRow` — status badge + kind + `namespace :: ref` + cwd +
/// jump affordance.
fn render_binding_row(
    ui: &mut Ui<'_>,
    machine: &str,
    binding: &BindingProps,
    snapshot: Option<&SessionSnapshot>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    // `flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 rounded
    // border border-border/50 px-2 py-1 text-2xs`.
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .px(8.0)
        .py(4.0)
        .rounded(4.0)
        .border(1.0, t.border.alpha(0.5))
        .children(|ui| {
            render_node(
                ui,
                &badge_node(
                    if binding.status == "active" { "ok" } else { "neutral" },
                    &binding.status,
                ),
                cx,
                false,
            );
            styled_text(ui, &binding.kind, 11.0, t.foreground, true, false, false);
            styled_text(
                ui,
                &format!("{} :: {}", binding.session_namespace, binding.session_ref),
                11.0,
                t.muted_foreground,
                false,
                true,
                true,
            );
            if let Some(cwd) = &binding.cwd {
                styled_text(ui, cwd, 11.0, t.muted_foreground.alpha(0.7), false, true, true);
            }
            // `herdr.agent_session:` bindings resolve against the live
            // snapshot; anything unresolvable renders read-only.
            let model = sessions::SessionNativeBinding {
                binding_id: binding.binding_id.clone(),
                kind: binding.kind.clone(),
                session_namespace: binding.session_namespace.clone(),
                session_ref: binding.session_ref.clone(),
                run_ref: binding.run_ref.clone(),
                cwd: binding.cwd.clone(),
                first_seen_at: binding.first_seen_at.clone(),
                last_seen_at: binding.last_seen_at.clone(),
                status: binding.status.clone(),
                source: binding.source.clone(),
            };
            if sessions::herdr_agent_session_from_binding(&model).is_some() {
                let target =
                    resolve_session_binding_target(machine, &model, snapshot);
                if target.is_some() {
                    // `Open pane` ghost xs Button — jump dispatch is
                    // host wiring (#940); the fixture records the
                    // semantic button only.
                    ui.stack().children(|ui| {
                        render_node(
                            ui,
                            &ghost_xs_button("Open pane", false, None),
                            cx,
                            false,
                        );
                        let canvas = ui
                            .canvas(Sizing::FILL, Sizing::FILL)
                            .aria_role(Role::Button)
                            .aria_label("Open pane".to_string())
                            .keys(&[Key::Space, Key::Enter])
                            .paint(|_| {});
                        if canvas.clicked()
                            || ui.key_pressed_on(&canvas, Key::Space)
                            || ui.key_pressed_on(&canvas, Key::Enter)
                        {
                            // `click:Open pane:{bindingId}` — the host
                            // resolves the native binding to its pane.
                            cx.events.push(format!(
                                "click:Open pane:{}",
                                binding.binding_id
                            ));
                        }
                    });
                } else {
                    muted70(ui, "native session not found", cx);
                }
            }
        });
}

/// One execution row — `#seq runtime host? surface.kind route?
/// intent? time`.
fn render_execution_row(ui: &mut Ui<'_>, execution: &ExecutionProps, cx: &MountCx) {
    let t = cx.tokens;
    // `flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5
    // text-2xs text-muted-foreground`.
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .children(|ui| {
            styled_text(
                ui,
                &format!("#{}", execution.seq),
                11.0,
                t.muted_foreground,
                false,
                true,
                false,
            );
            txt(ui, &execution.runtime, 11.0, t.muted_foreground);
            if let Some(host) = &execution.host {
                txt(ui, host, 11.0, t.muted_foreground);
            }
            txt(ui, &execution.surface.kind, 11.0, t.muted_foreground);
            if let Some(route) = &execution.route {
                styled_text(ui, route, 11.0, t.muted_foreground, false, true, false);
            }
            if let Some(intent) = &execution.intent {
                txt(ui, &format!("intent: {intent}"), 11.0, t.muted_foreground);
            }
            txt(
                ui,
                &format_time(&execution.observed_at),
                11.0,
                t.muted_foreground.alpha(0.6),
            );
        });
}

/* ---------------------------- mutation dialogs ------------------------ */

/// `Label` (`text-2xs font-medium text-muted-foreground`) — not a
/// registered component; painted as a styled run.
fn field_label(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    styled_text(ui, s, 11.0, cx.tokens.muted_foreground, true, false, false);
}

fn dialog_header(title: &str, description: &str) -> Node {
    component(
        UI_DIALOG,
        "DialogHeader",
        json!({}),
        vec![
            component(UI_DIALOG, "DialogTitle", json!({}), vec![text_node(title)]),
            component(
                UI_DIALOG,
                "DialogDescription",
                json!({}),
                vec![text_node(description)],
            ),
        ],
    )
}

/// Product modal. CPUI owns keyboard traversal, scrim/Escape dismissal
/// and focus restoration. The dialog's values always come from the
/// scoped draft, never from a recycled row or fixture input slot.
fn render_editor(ui: &mut Ui<'_>, draft: &SessionsDialog, cx: &mut MountCx) {
    let t = cx.tokens;
    let (width, height) = ui.window_size();
    let width = (width - 32.0).clamp(1.0, 448.0);
    let fork = draft.relationship.is_some();
    let title = if fork {
        "Fork session"
    } else {
        "Close session"
    };
    let description = if fork {
        "Create a child without changing the parent or copying its bindings."
    } else {
        "Closed sessions remain readable but accept no new bindings, observations or transfers."
    };
    let busy = draft.pending.is_some();
    let (cancel, action) = match draft.stage {
        SessionStage::Edit | SessionStage::Review => ("Cancel", Some(title)),
        SessionStage::Reload => ("Cancel", Some("Reload")),
        SessionStage::Verify(_) => ("Dismiss", Some("Check again")),
        SessionStage::Unverified | SessionStage::Closed => ("Dismiss", None),
    };
    if !ui.is_dialog_open(SESSION_DIALOG) {
        ui.open_dialog(SESSION_DIALOG);
    }
    let style = cpui::Style::column()
        .w(width)
        .rounded(16.0)
        .border(1.0, t.border)
        .bg(t.background);
    let start = cx.events.len();
    let shown = ui.dialog_content(
        SESSION_DIALOG,
        title,
        cpui::Place::Center,
        style,
        t.background.alpha(if cx.dark { 0.64 } else { 0.6 }),
        |ui| {
            ui.scroll()
                .w_fill()
                .max_h((height - 100.0).max(1.0))
                .children(|ui| {
                    render_node(ui, &dialog_header(title, description), cx, false);
                    ui.column()
                        .w_fill()
                        .px(24.0)
                        .pb(16.0)
                        .gap(8.0)
                        .children(|ui| editor_fields(ui, draft, cx));
                });
            let button = |label: &str, variant: &str| {
                // A queued click from the old revision must not count
                // as confirmation after the conflict read completes.
                let revision = (label == title && draft.stage == SessionStage::Review)
                    .then(|| draft.revision.to_string());
                component(
                    UI_BUTTON,
                    "Button",
                    json!({
                        "size": "sm", "variant": variant, "disabled": busy,
                        "eventId": revision,
                    }),
                    vec![text_node(label)],
                )
            };
            let mut buttons = vec![button(cancel, "ghost")];
            if let Some(label) = action {
                let variant = if label == "Close session" {
                    "destructive"
                } else {
                    "default"
                };
                buttons.push(button(label, variant));
            }
            if width < 272.0 {
                ui.column().w_fill().p(12.0).gap(4.0).children(|ui| {
                    for node in &buttons {
                        render_node(ui, node, cx, false);
                    }
                });
            } else {
                let footer = component(UI_DIALOG, "DialogFooter", json!({}), buttons);
                render_node(ui, &footer, cx, false);
            }
        },
    );
    if shown.is_none() {
        if busy {
            ui.open_dialog(SESSION_DIALOG);
        } else {
            cx.events.push("click:Cancel".into());
        }
    } else if cx.events[start..]
        .iter()
        .any(|e| matches!(e.as_str(), "click:Cancel" | "click:Dismiss"))
    {
        ui.close_dialog(SESSION_DIALOG);
    }
}

fn editor_fields(ui: &mut Ui<'_>, draft: &SessionsDialog, cx: &mut MountCx) {
    let target = format!("{} · rev {}", draft.session_id, draft.revision);
    text_block(ui, &target, 12.0, cx.tokens.foreground);
    let disabled = !draft.editable();
    if let Some(relationship) = &draft.relationship {
        field_label(ui, "Relationship", cx);
        // The story SelectTrigger is paint-only. Use the native select
        // for its keyboard-accessible list and arrow-key selection.
        let mut theme = ui.theme();
        theme.control_height_sm = 26.0;
        theme.font_size_sm = 11.0;
        theme.radius = 6.0;
        theme.border = cx.tokens.input;
        theme.surface = cx.tokens.background;
        let options = FORK_RELATIONSHIPS.map(|r| (r, r));
        let mut selected = relationship.as_str();
        ui.column().w_fill().max_w(176.0).children(|ui| {
            ui.with_theme(theme, |ui| {
                ui.select(&mut selected, &options)
                    .w_fill()
                    .small()
                    .aria_label("Fork relationship")
                    .disabled(disabled)
                    .response();
            });
        });
        if !disabled && selected != relationship.as_str() {
            cx.events
                .push(format!("click:sessions:relationship:{selected}"));
        }
    }
    field_label(ui, "Note (optional)", cx);
    let (label, placeholder) = if draft.relationship.is_some() {
        ("Fork note", "why this fork exists")
    } else {
        ("Close note", "why it is closing")
    };
    let mut note = draft.note.clone();
    crate::components::input::controlled_sm(
        ui,
        &cx.tokens,
        &mut note,
        label,
        placeholder,
        disabled,
    );
    if !disabled && note != draft.note {
        cx.events.push(format!("click:sessions:note:{note}"));
    }
    let busy = draft.pending.is_some();
    let status = match draft.stage {
        SessionStage::Edit | SessionStage::Review if busy => "Submitting…",
        SessionStage::Review => "Session changed. Review the new revision and confirm again.",
        SessionStage::Reload if busy => "Session changed. Reloading…",
        SessionStage::Reload => "Reload the session before confirming again.",
        SessionStage::Closed => "This session is already closed.",
        SessionStage::Verify(_) if busy => "Checking the updated record…",
        _ => "",
    };
    if !status.is_empty() {
        text_block(ui, status, 12.0, cx.tokens.muted_foreground);
    }
    if let Some(error) = &draft.error {
        error_line(ui, error, cx);
    }
}

/// Closed `Select` — `SelectTrigger` + `SelectValue` (the Web leg
/// drops `aria-label` and renders the raw value).
fn select_node(value: &str, width: f32) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": value }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            json!({ "width": width }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(value)],
            )],
        )],
    )
}

/// `Input size="sm"` — Tailwind width classes have no manifest
/// channel; callers wrap the node in a sized column.
fn input_node(value: &str, placeholder: &str, aria_label: &str) -> Node {
    component(
        UI_INPUT,
        "Input",
        json!({
            "size": "sm",
            "value": value,
            "placeholder": placeholder,
            "aria-label": aria_label,
        }),
        vec![],
    )
}

/// Props for the registered `SessionDialogBody` component — the fork
/// and close dialogs share one body renderer (`kind` discriminates).
/// `busy` rides the payload for parity with the Web fixture; the body
/// itself doesn't read it (the footer disables on it).
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum SessionDialogBodyProps {
    Fork {
        relationship: String,
        note: String,
        busy: bool,
        error: Option<String>,
        conflict: bool,
    },
    Close {
        note: String,
        busy: bool,
        error: Option<String>,
        conflict: bool,
    },
}

/// `SessionDialogBody` render entry — registered in `components/mod.rs`
/// so the dialog `Node` tree can mount the imperative field stack.
pub fn render_session_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: SessionDialogBodyProps =
        serde_json::from_value(props.clone()).unwrap_or(SessionDialogBodyProps::Close {
            note: String::new(),
            busy: false,
            error: None,
            conflict: false,
        });
    session_dialog_body(ui, &parsed, cx);
}

/// Dialog body — `flex flex-col gap-2` field stack: relationship
/// select (fork only), note input, conflict notice, verbatim error.
fn session_dialog_body(ui: &mut Ui<'_>, dialog: &SessionDialogBodyProps, cx: &mut MountCx) {
    let (is_close, relationship, note, error, conflict) = match dialog {
        SessionDialogBodyProps::Fork {
            relationship,
            note,
            error,
            conflict,
            ..
        } => (
            false,
            relationship.as_str(),
            note.as_str(),
            error.as_deref(),
            *conflict,
        ),
        SessionDialogBodyProps::Close {
            note,
            error,
            conflict,
            ..
        } => (true, "", note.as_str(), error.as_deref(), *conflict),
    };
    let verb = if is_close { "close" } else { "fork" };
    ui.column().w_fill().gap(8.0).children(|ui| {
        if !is_close {
            // Relationship — `flex flex-col gap-1` + Label + `Select`
            // `w-44` trigger `aria-label="Fork relationship"`.
            ui.column().w_fill().gap(4.0).children(|ui| {
                field_label(ui, "Relationship", cx);
                ui.row().children(|ui| {
                    render_node(
                        ui,
                        &select_node(
                            if relationship.is_empty() {
                                FORK_RELATIONSHIPS[0]
                            } else {
                                relationship
                            },
                            176.0,
                        ),
                        cx,
                        false,
                    );
                });
            });
        }
        // Note — `flex flex-col gap-1` + Label + `Input size="sm"`.
        ui.column().w_fill().gap(4.0).children(|ui| {
            field_label(ui, "Note (optional)", cx);
            let placeholder = if is_close {
                "why it is closing"
            } else {
                "why this fork exists"
            };
            let aria = if is_close { "Close note" } else { "Fork note" };
            render_node(ui, &input_node(note, placeholder, aria), cx, false);
        });
        if conflict {
            muted(ui, "session changed — reloaded; review and retry", cx);
        }
        if let Some(err) = error {
            error_line(ui, &format!("{verb} failed: {err}"), cx);
        }
    });
}

/// `useSessionMutation` dialog shell — `Dialog open` > `DialogContent
/// max-w-md` > Header + `SessionDialogBody` + Footer; presence = open.
fn render_mutation_dialog(
    ui: &mut Ui<'_>,
    detail: &DetailProps,
    dialog: &DialogProps,
    cx: &mut MountCx,
) {
    let (title, description, is_close, busy, busy_label, submit_label) = match dialog {
        DialogProps::Fork {
            busy, ..
        } => (
            "Fork session".to_string(),
            format!(
                "Mint a child logical session linked to {}. The parent is not mutated and the child inherits no bindings — native sessions are bound separately.",
                short_id(&detail.id)
            ),
            false,
            *busy,
            "Forking…".to_string(),
            "Fork session".to_string(),
        ),
        DialogProps::Close {
            busy, ..
        } => (
            "Close session".to_string(),
            format!(
                "Mark {} closed (rev {}). Closed sessions accept no new bindings, observations, or transfers — reads keep working and the record archives under retention.",
                short_id(&detail.id),
                detail.revision
            ),
            true,
            *busy,
            "Closing…".to_string(),
            "Close session".to_string(),
        ),
    };
    let body_props = match dialog {
        DialogProps::Fork {
            relationship,
            note,
            busy,
            error,
            conflict,
        } => json!({
            "kind": "fork",
            "relationship": relationship,
            "note": note,
            "busy": busy,
            "error": error,
            "conflict": conflict,
        }),
        DialogProps::Close {
            note,
            busy,
            error,
            conflict,
        } => json!({
            "kind": "close",
            "note": note,
            "busy": busy,
            "error": error,
            "conflict": conflict,
        }),
    };

    render_node(
        ui,
        &component(
            UI_DIALOG,
            "Dialog",
            json!({ "open": true }),
            vec![component(
                UI_DIALOG,
                "DialogContent",
                json!({ "className": "max-w-md" }),
                vec![
                    dialog_header(&title, &description),
                    // The Web body is a raw `flex flex-col gap-2` div —
                    // no DialogPanel padding on this surface.
                    component(
                        "src/components/plugins/services/SessionsSurface.tsx",
                        "SessionDialogBody",
                        body_props,
                        vec![],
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
                                    "variant": if is_close { "destructive" } else { "default" },
                                    "disabled": busy,
                                }),
                                vec![text_node(
                                    if busy {
                                        busy_label.as_str()
                                    } else {
                                        submit_label.as_str()
                                    },
                                )],
                            ),
                        ],
                    ),
                ],
            )],
        ),
        cx,
        false,
    );
}

/* ---------------------------- session detail -------------------------- */

/// `SessionDetailView` — objective/parent/bindings/executions/external
/// refs, gated Fork/Close buttons, rev footer and the dialogs.
fn render_detail_view(
    ui: &mut Ui<'_>,
    machine: &str,
    detail: &DetailProps,
    capability: Option<&CapabilityProps>,
    snapshot: Option<&SessionSnapshot>,
    dialog: Option<&DialogProps>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let closed = detail.status == "closed";
    // `sessionsSupportsMutation(machineState.capability, …)` — the
    // fixture capability carries commands + mutation_commands.
    let cap_model = capability.map(|c| sessions::SessionsCapability {
        contract_ok: true,
        contract: String::new(),
        version: String::new(),
        commands: c.commands.iter().cloned().collect::<HashSet<_>>(),
        mutation_commands: c
            .mutation_commands
            .iter()
            .cloned()
            .collect::<HashSet<_>>(),
    });
    let lookup = cap_model.as_ref().map(Some);
    let can_fork = !closed && sessions_supports_mutation(lookup, "fork") == Some(true);
    let can_close = !closed && sessions_supports_mutation(lookup, "close") == Some(true);

    // `flex min-w-0 flex-col gap-2 border-t border-border/50 px-2
    // py-2` — cpui 0.1.2 has no per-side border; the top rule renders
    // as a 1px divider line above the padded content (recorded diff).
    ui.column()
        .w_fill()
        .min_w(0.0)
        .gap(8.0)
        .px(8.0)
        .py(8.0)
        .children(|ui| {
            ui.column().w_fill().h(1.0).bg(t.border.alpha(0.5));
            if detail.objective.note.is_some() || !detail.objective.refs.is_empty() {
                // `flex min-w-0 flex-col gap-0.5 text-2xs`.
                ui.column().w_fill().min_w(0.0).gap(2.0).children(|ui| {
                    if let Some(note) = &detail.objective.note {
                        muted(ui, note, cx);
                    }
                    if !detail.objective.refs.is_empty() {
                        styled_text(
                            ui,
                            &format!("refs: {}", detail.objective.refs.join(", ")),
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            true,
                            true,
                        );
                    }
                });
            }
            if let Some(parent) = &detail.parent {
                muted(
                    ui,
                    &format!(
                        "parent {} ({})",
                        short_id(&parent.session_id),
                        parent.relationship
                    ),
                    cx,
                );
            }
            if !detail.bindings.is_empty() {
                // `flex min-w-0 flex-col gap-1` + uppercase heading.
                ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                    section_heading(ui, "bindings", "BINDINGS", cx);
                    for binding in &detail.bindings {
                        render_binding_row(ui, machine, binding, snapshot, cx);
                    }
                });
            }
            if !detail.executions.is_empty() {
                ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                    section_heading(ui, "executions", "EXECUTIONS", cx);
                    for execution in &detail.executions {
                        render_execution_row(ui, execution, cx);
                    }
                });
            }
            if !detail.external_refs.is_empty() {
                ui.column().w_fill().min_w(0.0).gap(2.0).children(|ui| {
                    section_heading(ui, "external refs", "EXTERNAL REFS", cx);
                    for reference in &detail.external_refs {
                        styled_text(
                            ui,
                            &format!("{}={}", reference.kind, reference.value),
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            true,
                        );
                    }
                });
            }
            if can_fork || can_close {
                // `flex items-center gap-1.5` — ghost xs Fork/Close.
                ui.row().items_center().gap(6.0).children(|ui| {
                    if can_fork {
                        render_node(ui, &ghost_xs_button("Fork", false, None), cx, false);
                    }
                    if can_close {
                        render_node(ui, &ghost_xs_button("Close", false, None), cx, false);
                    }
                });
            }
            muted60(
                ui,
                &format!(
                    "rev {} · origin {} · updated {}",
                    detail.revision,
                    detail.origin,
                    format_time(&detail.updated_at)
                ),
                cx,
            );
        });

    // `ForkSessionDialog` / `CloseSessionDialog` — `Dialog open={
    // dialog === "fork"|"close"}`; presence = open.
    if let Some(d) = dialog {
        render_mutation_dialog(ui, detail, d, cx);
    }
}

/// `render_detail_section` render inputs — the detail entry plus the
/// capability/snapshot/dialog projections carried as one unit.
struct DetailSectionArgs<'a> {
    entry: Option<&'a DetailEntryProps>,
    capability: Option<&'a CapabilityProps>,
    snapshot: Option<&'a SessionSnapshot>,
    dialog: Option<&'a DialogProps>,
}

/// `DetailSection` — `useSessionDetail` projection: idle/loading →
/// `loading session…`; error → `summary — detail`; ready → detail view.
fn render_detail_section(
    ui: &mut Ui<'_>,
    machine: &str,
    args: DetailSectionArgs<'_>,
    cx: &mut MountCx,
) {
    let DetailSectionArgs {
        entry,
        capability,
        snapshot,
        dialog,
    } = args;
    match entry {
        Some(DetailEntryProps::Ready { session }) => {
            render_detail_view(ui, machine, session, capability, snapshot, dialog, cx);
        }
        Some(DetailEntryProps::Error { summary, detail }) => {
            // `py-2 text-center text-2xs text-muted-foreground`.
            ui.column().w_fill().py(8.0).items_center().children(|ui| {
                let mut line = summary.clone();
                if let Some(d) = detail {
                    line.push_str(&format!(" — {d}"));
                }
                text_center(ui, &line, 11.0, cx.tokens.muted_foreground);
            });
        }
        // `idle`/`loading`/absent → loading line (the Web leg fires
        // `fetchSessionDetail` on idle; the fixture just renders).
        _ => {
            ui.column().w_fill().py(8.0).items_center().children(|ui| {
                text_center(ui, "loading session…", 11.0, cx.tokens.muted_foreground);
            });
        }
    }
}

/* ------------------------------ session row --------------------------- */

/// `SessionRow` — composite toggle button + expanded `DetailSection`.
fn render_session_row(
    ui: &mut Ui<'_>,
    machine: &str,
    summary: &SummaryProps,
    expanded: bool,
    props: &FixtureProps,
    snapshot: Option<&SessionSnapshot>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    // `flex min-w-0 flex-col rounded-md border border-border/60`.
    ui.column()
        .w_fill()
        .min_w(0.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            // Inner `<button>` — `flex min-w-0 items-center gap-2 px-2
            // py-1.5 text-left hover:bg-accent/40` + `aria-expanded`.
            // Accessible name = raw textContent concatenation.
            let origin_line = match &summary.parent {
                Some(parent) => format!("{} · parent {}", summary.origin, short_id(parent)),
                None => summary.origin.clone(),
            };
            let counts_line = match &summary.last_runtime {
                Some(runtime) => format!("{}b/{}e · {}", summary.bindings, summary.executions, runtime),
                None => format!("{}b/{}e", summary.bindings, summary.executions),
            };
            let time_line = format_time(&summary.updated_at);
            let acc_label = format!(
                "{}{}{}{}{}",
                summary.status, short_id(&summary.id), origin_line, counts_line, time_line
            );
            row_button(ui, cx, &acc_label, Some(&summary.id), |ui, cx| {
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .gap(8.0)
                    .px(8.0)
                    .py(6.0)
                    .children(|ui| {
                        render_node(
                            ui,
                            &badge_node(
                                session_status_badge(&summary.status),
                                &summary.status,
                            ),
                            cx,
                            false,
                        );
                        styled_text(
                            ui,
                            &short_id(&summary.id),
                            11.0,
                            t.foreground,
                            false,
                            true,
                            false,
                        );
                        styled_text(
                            ui,
                            &origin_line,
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            true,
                        );
                        styled_text(
                            ui,
                            &counts_line,
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            false,
                        );
                        styled_text(
                            ui,
                            &time_line,
                            11.0,
                            t.muted_foreground.alpha(0.6),
                            false,
                            false,
                            false,
                        );
                    });
            });
            if expanded {
                let entry = props.details.get(&summary.id);
                // `dialog` only applies to the expanded row on the Web
                // leg; pin it to whichever row is expanded.
                let dialog = if props.expanded_id.as_deref() == Some(summary.id.as_str()) {
                    props.dialog.as_ref()
                } else {
                    None
                };
                render_detail_section(
                    ui,
                    machine,
                    DetailSectionArgs {
                        entry,
                        capability: props.state.capability.as_ref(),
                        snapshot,
                        dialog,
                    },
                    cx,
                );
            }
        });
}

/* --------------------------------- view -------------------------------- */

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("sessions unavailable")
}

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let state = &props.state;
    let snapshot: Option<SessionSnapshot> = props
        .snapshot
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let snapshot_ref = snapshot.as_ref();

    // `flex h-full min-h-0 flex-col` > `… overflow-y-auto p-3`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.scroll().w_fill().h_fill().p(12.0).children(|ui| {
            // header row: `flex items-start justify-between gap-2`.
            ui.row().w_fill().items_start().gap(8.0).children(|ui| {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    txt(ui, DESC, 11.0, t.muted_foreground);
                });
                // Refresh — `aria-label="Refresh sessions"` wins the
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
                            "aria-label": "Refresh sessions",
                            "ariaLabel": "Refresh sessions",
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

            if let Some(confirmed) = &props.confirmed {
                text_block(ui, confirmed, 12.0, t.foreground);
            }
            match &state.status {
                StatusProps::Loading => {
                    centered_status(ui, "loading sessions…", cx);
                }
                StatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    centered_status(ui, &line, cx);
                }
                StatusProps::Ready { .. } => {}
            }

            if let StatusProps::Ready { contract, version } = &state.status {
                // `flex min-w-0 flex-col gap-1.5` ready block.
                ui.column().w_fill().min_w(0.0).gap(6.0).children(|ui| {
                    if let Some(err) = &state.list_error {
                        // `rounded-md border border-border/60 px-2 py-1
                        // text-2xs text-muted-foreground`.
                        let t = cx.tokens;
                        ui.column()
                            .w_fill()
                            .min_w(0.0)
                            .px(8.0)
                            .py(4.0)
                            .rounded(6.0)
                            .border(1.0, t.border.alpha(0.6))
                            .children(|ui| {
                                let mut line = format!("refresh failed: {}", err.summary);
                                if let Some(d) = &err.detail {
                                    line.push_str(&format!(" — {d}"));
                                }
                                muted(ui, &line, cx);
                            });
                    }
                    if state.sessions.is_empty() {
                        let empty_line = if state.total == Some(0.0) || state.total.is_none() {
                            "no logical sessions recorded on this host".to_string()
                        } else {
                            // `{sessions.length} of {total} sessions
                            // shown` — total is f64; the Web prints
                            // the raw number.
                            format!(
                                "{} of {} sessions shown",
                                state.sessions.len(),
                                fmt_count(state.total)
                            )
                        };
                        centered_status(ui, &empty_line, cx);
                    } else {
                        if let Some(total) = state.total {
                            if total > state.sessions.len() as f64 {
                                muted(
                                    ui,
                                    &format!(
                                        "showing {} of {} sessions",
                                        state.sessions.len(),
                                        fmt_count(Some(total))
                                    ),
                                    cx,
                                );
                            }
                        }
                        for summary in &state.sessions {
                            render_session_row(
                                ui,
                                &props.machine,
                                summary,
                                props.expanded_id.as_deref() == Some(summary.id.as_str()),
                                props,
                                snapshot_ref,
                                cx,
                            );
                        }
                    }
                    // `mt-auto pt-2 text-2xs
                    // text-muted-foreground/60` contract footer.
                    ui.column().w_fill().pt(8.0).children(|ui| {
                        muted60(
                            ui,
                            &format!(
                                "contract {} · plugin {} v{}",
                                contract,
                                SESSIONS_PLUGIN_ID,
                                if version.is_empty() { "?" } else { version }
                            ),
                            cx,
                        );
                    });
                });
            }
        });
    });
}

/// `total` prints as a plain integer when integral (the Web renders
/// the JSON number verbatim — `2`, not `2.0`).
fn fmt_count(total: Option<f64>) -> String {
    match total {
        Some(v) if v.fract() == 0.0 => format!("{}", v as i64),
        Some(v) => v.to_string(),
        None => "0".to_string(),
    }
}

/// `SessionsSurfaceFixture` — the story entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
    if let Some(editor) = &parsed.editor {
        let key = (&editor.machine, &editor.session_id, editor.command());
        ui.key(key, |ui| render_editor(ui, editor, cx));
    } else if ui.is_dialog_open(SESSION_DIALOG) {
        ui.close_dialog(SESSION_DIALOG);
    }
}
