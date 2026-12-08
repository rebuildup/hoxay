//! CPUI fixture-driven port of `src/components/plugins/agents/ControlsSurface.tsx`
//! (issue #939, program #908 — `controls.surface`).
//!
//! The Web surface splits into `ControlsSurface` (container:
//! `useControlsState` store subscription, `controlsCapability` probe,
//! agent/pane snapshot reads, dialog dispatch, `wait`-now action) and
//! the pure `ControlsSurfaceView` + `ControlsSurfaceFixture` story
//! entry point. This module ports the view: intro + Refresh header
//! action, loading/unavailable states, the capability line, the
//! Agents picker (`AgentRowView`), the gated Operations section,
//! the Launch section, the structured-dialogs note, the outcome card
//! (`ControlsResultView`), and the four dialogs (`CommandDialogView`,
//! `InterruptDialogView`, `WaitDialogView`, `StartDialogView`) behind
//! capability gating.
//!
//! Fixture props are the view's own prop envelope in camelCase; nested
//! domain objects keep the TS field names — `ControlsIdentity`/
//! `ControlsLaunchInfo`/`AgentInfo`/`PaneInfo` stay snake_case while
//! `ControlsOperationResult`/`ControlsProvider*` stay camelCase, the
//! same convention as `handoffs_surface`/`artifacts_surface`.
//!
//! Recorded approximations:
//! - `cap` arrives as `Option<CapFixture>`: probing (`undefined`) and
//!   probe-failed (`null`) both deserialize to `None`, so the
//!   "capability probe unavailable" note renders for both — the
//!   `=== true` gates hide operations either way.
//! - `cap.dialogs` (`Record<string,string>`) iterates in sorted key
//!   order — `serde_json::Map` without `preserve_order` is a BTreeMap;
//!   fixtures order their entries alphabetically to match.
//! - `max-w-md` (448px) vs `max-w-lg` (512px) dialog widths are honored
//!   via the `DialogContent` className in `dialog.rs`.
//! - `max-h-80 overflow-y-auto` on the start form caps at 320px and
//!   clips — scroll position/scrollbar chrome are unported.
//! - `uppercase`/`tracking-wide` section headings paint the
//!   CSS-uppercased form; letter-spacing has no text-run API.
//! - Hover states, `animate-pulse`/`animate-spin`, switch toggles,
//!   select popups and dialog open/close transitions are not
//!   expressible; controls render their fixture-seeded state.
//! - `flex-wrap` rows approximate as single rows (fixture viewport is
//!   wide enough that wrapping never triggers).

use cpui::accesskit::Role;
use cpui::{IconName, Key, Rect, Sizing, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::overlay::{surface, type_line_height};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const SURFACE_TSX: &str = "src/components/plugins/agents/ControlsSurface.tsx";
const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_DIALOG: &str = "src/components/ui/overlays/dialog.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const UI_SWITCH: &str = "src/components/ui/actions/switch.tsx";

const DESC: &str = "Agent control operations from the rebuildup.controls plugin — provider slash commands, PTY-level interrupt, status wait, and agent launch with per-provider options. Only capabilities herdr does not already provide are offered; send/rename/read stay on the bridge RPCs.";

const UNAVAILABLE_LABELS: [(&str, &str); 5] = [
    ("not_installed", "controls plugin not installed"),
    ("disabled", "controls plugin disabled"),
    ("incompatible", "controls contract incompatible"),
    ("unreachable", "controls host unreachable"),
    ("error", "controls unavailable"),
];

// `AGENT_STATUSES` only feeds the closed wait-until `SelectContent`
// items — never rendered by the fixture legs (the trigger shows the
// mapped label via `wait_until_label`/`start_wait_until_label`).

/// `CONTROLS_MUTATION_COMMANDS` — the local allowlist.
const MUTATION_ALLOWLIST: [&str; 3] = ["command", "interrupt", "start"];

/* ------------------------------- props -------------------------------- */

/// `ControlsSurfaceFixture` prop envelope (camelCase) — every data
/// slot is prop-driven; dialog presence = open (the fixture's local
/// toggles are React state — not reproducible in the evidence legs,
/// so stories pin the state they need).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    status: StatusProps,
    /// `undefined` (probing) and `null` (unavailable) both deserialize
    /// to `None` — recorded approximation noted in the module header.
    cap: Option<CapFixture>,
    refreshing: bool,
    agents: Vec<AgentProps>,
    panes: Vec<PaneProps>,
    selected_pane_id: Option<String>,
    outcome: Option<OutcomeProps>,
    busy_action: bool,
    command_dialog: Option<CommandDialogFixtureProps>,
    interrupt_dialog: Option<InterruptDialogFixtureProps>,
    wait_dialog: Option<WaitDialogFixtureProps>,
    start_dialog: Option<StartDialogFixtureProps>,
}

/// `ControlsMachineStatus` — `detail` is optional on `unavailable`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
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

/// `ControlsCapabilityFixture` — `commands`/`mutationCommands` are
/// arrays in the manifest (the domain `Set`s cannot cross JSON).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct CapFixture {
    #[allow(dead_code)]
    contract_ok: bool,
    contract: String,
    version: String,
    commands: Vec<String>,
    mutation_commands: Vec<String>,
    providers: Vec<ProviderProps>,
    /// `Record<string,string>` — iterates sorted (BTreeMap).
    dialogs: serde_json::Map<String, Value>,
    upstream_gaps: Vec<String>,
    #[allow(dead_code)]
    notes: Vec<String>,
}

/// `ControlsProvider` — camelCase TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct ProviderProps {
    id: String,
    launch: Option<ProviderLaunchProps>,
    commands: Vec<String>,
    #[allow(dead_code)]
    commands_fragile: bool,
    #[allow(dead_code)]
    commands_verified: bool,
    #[allow(dead_code)]
    commands_note: Option<String>,
}

/// `ControlsProviderLaunch` — camelCase TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct ProviderLaunchProps {
    model: bool,
    reasoning: bool,
    permission_modes: Vec<String>,
    resume_supported: bool,
    resume_detail: Option<String>,
}

/// `AgentInfo` subset the view reads — snake_case TS fields; unknown
/// keys are ignored by serde.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct AgentProps {
    pane_id: String,
    agent: Option<String>,
    agent_status: String,
    state_change_seq: Option<f64>,
    agent_session: Option<SessionRefProps>,
    launch_pending: Option<bool>,
    interactive_ready: Option<bool>,
    display_agent: Option<String>,
    name: Option<String>,
    title: Option<String>,
}

/// `agent_session` fingerprint — only `.value` is read.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct SessionRefProps {
    #[allow(dead_code)]
    agent: Option<String>,
    #[allow(dead_code)]
    kind: Option<String>,
    value: Option<String>,
}

/// `PaneInfo` subset the view reads (start-dialog pane select).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct PaneProps {
    pane_id: String,
    agent: Option<String>,
    terminal_title_stripped: Option<String>,
    terminal_title: Option<String>,
    title: Option<String>,
    label: Option<String>,
}

/* --------------------------- outcome (result card) -------------------- */

/// `LastOutcome` — `{kind:"ok",result}` | `{kind:"error",text}`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum OutcomeProps {
    Ok { result: Box<OperationResultProps> },
    Error { text: String },
}

/// `ControlsOperationResult` — camelCase TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct OperationResultProps {
    command: String,
    identity: Option<IdentityProps>,
    waited: bool,
    keys: Option<Vec<String>>,
    pty_level: bool,
    command_name: Option<String>,
    text: Option<String>,
    provider: Option<OperationProviderProps>,
    fragile: bool,
    launch: Option<LaunchInfoProps>,
}

/// `ControlsIdentity` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct IdentityProps {
    #[allow(dead_code)]
    host: Option<String>,
    #[allow(dead_code)]
    herdr_session: Option<String>,
    #[allow(dead_code)]
    workspace_id: Option<String>,
    #[allow(dead_code)]
    tab_id: Option<String>,
    pane_id: Option<String>,
    agent: Option<String>,
    agent_session: Option<SessionRefProps>,
    state_change_seq: Option<f64>,
    agent_status: Option<String>,
    #[allow(dead_code)]
    interactive_ready: Option<bool>,
    #[allow(dead_code)]
    launch_pending: Option<bool>,
}

/// `ControlsOperationResult.provider` — camelCase TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct OperationProviderProps {
    #[allow(dead_code)]
    kind: Option<String>,
    known_command: Option<bool>,
    note: Option<String>,
}

/// `ControlsLaunchInfo` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct LaunchInfoProps {
    kind: Option<String>,
    requested_kind: Option<String>,
    name: Option<String>,
    pane_id: Option<String>,
    #[allow(dead_code)]
    args: Vec<String>,
    argv: Vec<String>,
    #[allow(dead_code)]
    applied: serde_json::Map<String, Value>,
    #[allow(dead_code)]
    resume_source: Option<Value>,
}

/* ------------------------------ dialog fixtures ----------------------- */

/// `CommandDialogFixture` — camelCase fixture envelope.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct CommandDialogFixtureProps {
    command: String,
    args_text: String,
    wait: bool,
    /// `?? "__default__"` in the Web fixture — `Option` keeps `""`
    /// distinct from absent.
    until: Option<String>,
    timeout: String,
    busy: bool,
    error: Option<String>,
}

/// `InterruptDialogFixture`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct InterruptDialogFixtureProps {
    keys_text: String,
    busy: bool,
    error: Option<String>,
}

/// `WaitDialogFixture`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct WaitDialogFixtureProps {
    until: Option<String>,
    timeout: String,
    busy: bool,
    error: Option<String>,
}

/// `StartDialogFixture`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct StartDialogFixtureProps {
    pane_id: String,
    kind: String,
    custom_kind: String,
    name: String,
    model: String,
    reasoning: String,
    permission_mode: String,
    resume_value: String,
    resume_from: String,
    timeout_ms: String,
    wait: bool,
    until: Option<String>,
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

/// `ControlsGlyph`-style painted lucide glyph for fixture internals.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "ControlsGlyph",
        json!({ "icon": icon, "size": size }),
        vec![],
    )
}

/// Styled text run — size/color/medium/mono/truncate knobs. Always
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

/// Painted lucide-class glyph inside hand-rendered rows — bumps
/// `assets_icon` like the registered glyph components (issue #939
/// asset axis).
fn paint_glyph(ui: &mut Ui<'_>, cx: &mut MountCx, name: IconName, size: f32, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    // `[&_svg]:-mx-0.5` inside `ui.button` — same canvas
    // shrink as refresh_icon et al.
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(
            name,
            Rect::new(1.0 + idx, 1.0, size - 2.0, size - 2.0),
            color,
        );
    });
}

/* ------------------------------ domain helpers ------------------------ */

/// `controlsAgentLabel` — `display_agent ?? name ?? agent ?? title ??
/// pane_id` precedence (mirrors agents.ts `agentDisplayName`).
fn agent_label(agent: &AgentProps) -> String {
    agent
        .display_agent
        .clone()
        .or_else(|| agent.name.clone())
        .or_else(|| agent.agent.clone())
        .or_else(|| agent.title.clone())
        .unwrap_or_else(|| agent.pane_id.clone())
}

/// `agentStatus` → `StatusBadgeStatus` (verbatim).
fn agent_status(status: &str) -> &'static str {
    match status {
        "working" => "info",
        "blocked" => "warning",
        "done" => "ok",
        "idle" => "neutral",
        _ => "neutral",
    }
}

/// `paneLabel` — start-dialog pane select ITEM label precedence; only
/// feeds the closed `SelectContent` (the trigger shows the raw value),
/// so it is never reached by the fixture legs.
#[allow(dead_code)]
fn pane_label(pane: &PaneProps) -> String {
    pane.terminal_title_stripped
        .clone()
        .or_else(|| pane.terminal_title.clone())
        .or_else(|| pane.title.clone())
        .or_else(|| pane.label.clone())
        .unwrap_or_else(|| pane.pane_id.clone())
}

/// `controlsSlashCommandValid` — the contract regex applied to the
/// slash-normalized command.
fn slash_command_valid(command: &str) -> bool {
    let name = if command.starts_with('/') {
        command.to_string()
    } else {
        format!("/{command}")
    };
    let b = name.as_bytes();
    if b.len() < 2 || b[0] != b'/' || !b[1].is_ascii_alphabetic() {
        return false;
    }
    b[2..]
        .iter()
        .all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
}

/// `controlsSupports` — `None` cap = probing → `false` under the Web
/// `=== true` gate.
fn supports(cap: Option<&CapFixture>, command: &str) -> bool {
    let Some(cap) = cap else {
        return false;
    };
    cap.commands.iter().any(|c| c == command)
}

/// `controlsSupportsMutation` — local allowlist ∩ advertised
/// `mutation_commands` ∩ flat `commands`.
fn supports_mutation(cap: Option<&CapFixture>, command: &str) -> bool {
    let Some(cap) = cap else {
        return false;
    };
    !(!MUTATION_ALLOWLIST.contains(&command)
        || !cap.commands.iter().any(|c| c == command) || !cap.mutation_commands.iter().any(|c| c == command))
}

/// `controlsProvider` — capability-table lookup by kind; `None` for
/// empty/absent kinds (never fabricated).
fn provider_for<'a>(cap: Option<&'a CapFixture>, kind: &str) -> Option<&'a ProviderProps> {
    if kind.is_empty() {
        return None;
    }
    cap?.providers.iter().find(|p| p.id == kind)
}

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("controls unavailable")
}

/* --------------------------- section heads ---------------------------- */

/// `text-2xs font-medium uppercase tracking-wide text-muted-foreground`
/// h3 — painted uppercase, DOM label untransformed. `fill` mirrors the
/// Web box: block-flow headings stretch (`true`).
fn section_heading(ui: &mut Ui<'_>, label: &str, cx: &MountCx) {
    let t = cx.tokens;
    let painted = label.to_uppercase();
    surface(ui, Role::Heading, label, true, false, |ui| {
        styled_text(ui, &painted, 11.0, t.muted_foreground, true, false, false);
    });
}

/// Small muted paragraph — `text-2xs text-muted-foreground[/70]`.
fn muted_line(ui: &mut Ui<'_>, s: &str, alpha: f32, cx: &MountCx) {
    let t = cx.tokens;
    styled_text(
        ui,
        s,
        11.0,
        t.muted_foreground.alpha(alpha),
        false,
        false,
        false,
    );
}

/// `py-4 text-center text-xs text-muted-foreground` status line.
fn centered_status(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().items_center().py(16.0).children(|ui| {
        styled_text(ui, s, 12.0, t.muted_foreground, false, false, false);
    });
}

/// Semantic button surface for composite rows — full-size canvas
/// carries `Role::Button` + the DOM `textContent` label and records
/// `click:{label}` (evidence-only; the fixture toggle is a noop).
/// Mirrors `handoffs_surface::row_button`.
fn row_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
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
            cx.events.push(format!("click:{label}"));
        }
    });
}

/// Inline `<button>` chip — same stack+canvas pattern as
/// `handoffs_surface::inline_button`; used for the provider command
/// chips (`rounded-sm border … font-mono`).
fn inline_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.stack().children(|ui| {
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
            cx.events.push(format!("click:{label}"));
        }
    });
}

/* ------------------------------ agent row ----------------------------- */

/// DOM `textContent` of an `AgentRowView` button (no inserted spaces) —
/// feeds the row button's aria label.
fn agent_row_label(agent: &AgentProps) -> String {
    let mut label = agent_label(agent);
    if let Some(kind) = agent.agent.as_deref().filter(|a| !a.is_empty()) {
        label.push_str(kind);
    }
    label.push_str(&agent.agent_status);
    if agent.launch_pending == Some(true) {
        label.push_str("launch pending");
    }
    label.push_str(&agent.pane_id);
    if let Some(seq) = agent.state_change_seq {
        label.push_str(&format!("seq {seq}"));
    }
    if let Some(value) = agent
        .agent_session
        .as_ref()
        .and_then(|s| s.value.as_deref())
    {
        label.push_str(&format!("session {value}"));
    }
    if agent.interactive_ready == Some(false) {
        label.push_str("not interactive-ready");
    }
    label
}

/// `AgentRowView` — bordered selection row (`flex w-full min-w-0
/// flex-col gap-1 rounded-md border px-2 py-1.5`); selected paints
/// `border-primary/50 bg-accent/30`.
fn agent_row(ui: &mut Ui<'_>, agent: &AgentProps, selected: bool, cx: &mut MountCx) {
    let t = cx.tokens;
    let label = agent_row_label(agent);
    row_button(ui, cx, &label, |ui, cx| {
        let mut card = ui
            .column()
            .w_fill()
            .min_w(0.0)
            .gap(4.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(
                1.0,
                if selected {
                    t.primary.alpha(0.5)
                } else {
                    t.border.alpha(0.6)
                },
            );
        if selected {
            card = card.bg(t.accent.alpha(0.3));
        }
        card.children(|ui| {
            // `flex min-w-0 items-center gap-2`.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .children(|ui| {
                    paint_glyph(ui, cx, IconName::Cpu, 14.0, t.muted_foreground);
                    // `min-w-0 flex-1 truncate text-2xs font-medium`.
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(
                            ui,
                            &agent_label(agent),
                            11.0,
                            t.foreground,
                            true,
                            false,
                            true,
                        );
                    });
                    if let Some(kind) = agent.agent.as_deref().filter(|a| !a.is_empty()) {
                        styled_text(ui, kind, 11.0, t.muted_foreground, false, false, false);
                    }
                    render_node(
                        ui,
                        &badge_node(agent_status(&agent.agent_status), &agent.agent_status),
                        cx,
                        false,
                    );
                    if agent.launch_pending == Some(true) {
                        render_node(ui, &badge_node("info", "launch pending"), cx, false);
                    }
                });
            // `flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5
            // text-2xs text-muted-foreground` — approximated as one row.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(12.0)
                .children(|ui| {
                    styled_text(
                        ui,
                        &agent.pane_id,
                        11.0,
                        t.muted_foreground,
                        false,
                        true,
                        false,
                    );
                    if let Some(seq) = agent.state_change_seq {
                        styled_text(
                            ui,
                            &format!("seq {seq}"),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    }
                    if let Some(value) = agent
                        .agent_session
                        .as_ref()
                        .and_then(|s| s.value.as_deref())
                    {
                        styled_text(
                            ui,
                            &format!("session {value}"),
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            false,
                        );
                    }
                    if agent.interactive_ready == Some(false) {
                        styled_text(
                            ui,
                            "not interactive-ready",
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    }
                });
        });
    });
}

/* ------------------------------ result view --------------------------- */

/// `ControlsResultView` — the bordered outcome card (`flex flex-col
/// gap-1 rounded-md border border-border/60 px-2 py-1.5`).
fn result_view(ui: &mut Ui<'_>, outcome: &OutcomeProps, cx: &mut MountCx) {
    let t = cx.tokens;
    match outcome {
        OutcomeProps::Error { text } => {
            styled_text(
                ui,
                &format!("operation failed: {text}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        OutcomeProps::Ok { result: r } => {
            ui.column()
                .w_fill()
                .min_w(0.0)
                .gap(4.0)
                .px(8.0)
                .py(6.0)
                .rounded(6.0)
                .border(1.0, t.border.alpha(0.6))
                .children(|ui| {
                    // `flex min-w-0 flex-wrap items-center gap-2`.
                    ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                        styled_text(
                            ui,
                            &r.command,
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            false,
                        );
                        if r.waited {
                            render_node(ui, &badge_node("info", "waited"), cx, false);
                        }
                        if r.pty_level {
                            render_node(ui, &badge_node("warning", "pty_level"), cx, false);
                        }
                        if r.fragile {
                            render_node(ui, &badge_node("warning", "fragile"), cx, false);
                        }
                        if let Some(name) = &r.command_name {
                            styled_text(ui, name, 11.0, t.foreground, false, true, false);
                        }
                        match r.provider.as_ref().and_then(|p| p.known_command) {
                            Some(true) => {
                                render_node(ui, &badge_node("neutral", "known command"), cx, false);
                            }
                            Some(false) => {
                                render_node(ui, &badge_node("info", "unlisted command"), cx, false);
                            }
                            None => {}
                        }
                        if let Some(status) = r
                            .identity
                            .as_ref()
                            .and_then(|i| i.agent_status.as_deref())
                        {
                            render_node(
                                ui,
                                &badge_node(agent_status(status), status),
                                cx,
                                false,
                            );
                        }
                    });
                    if let Some(text) = &r.text {
                        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                            styled_text(
                                ui,
                                &format!("submitted: {text}"),
                                11.0,
                                t.muted_foreground,
                                false,
                                true,
                                true,
                            );
                        });
                    }
                    if let Some(keys) = &r.keys {
                        styled_text(
                            ui,
                            &format!(
                                "keys: {} (PTY-level injection — effect depends on provider keybindings)",
                                keys.join(", ")
                            ),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    }
                    if let Some(note) = r.provider.as_ref().and_then(|p| p.note.as_deref()) {
                        styled_text(
                            ui,
                            note,
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            false,
                        );
                    }
                    if let Some(launch) = &r.launch {
                        ui.column().w_fill().gap(2.0).children(|ui| {
                            let mut line = format!("launch {}", launch.kind.as_deref().unwrap_or("?"));
                            if let (Some(requested), Some(kind)) = (
                                launch.requested_kind.as_deref(),
                                launch.kind.as_deref(),
                            ) {
                                if requested != kind {
                                    line.push_str(&format!(" (requested {requested})"));
                                }
                            }
                            if let Some(name) = &launch.name {
                                line.push_str(&format!(" · name {name}"));
                            }
                            if let Some(pane_id) = &launch.pane_id {
                                line.push_str(&format!(" · {pane_id}"));
                            }
                            styled_text(ui, &line, 11.0, t.muted_foreground, false, false, false);
                            if !launch.argv.is_empty() {
                                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                    styled_text(
                                        ui,
                                        &format!("argv: {}", launch.argv.join(" ")),
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        true,
                                        true,
                                    );
                                });
                            }
                        });
                    }
                    if let Some(identity) = &r.identity {
                        let mut line = format!("identity pane {}", identity.pane_id.as_deref().unwrap_or("?"));
                        if let Some(agent) = &identity.agent {
                            line.push_str(&format!(" · agent {agent}"));
                        }
                        if let Some(seq) = identity.state_change_seq {
                            line.push_str(&format!(" · seq {seq}"));
                        }
                        if let Some(value) = identity
                            .agent_session
                            .as_ref()
                            .and_then(|s| s.value.as_deref())
                        {
                            line.push_str(&format!(" · session {value}"));
                        }
                        styled_text(
                            ui,
                            &line,
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            false,
                        );
                    }
                });
        }
    }
}

/* ------------------------------ form fields --------------------------- */

/// `Field` — `flex flex-col gap-1`: `Label` (`text-2xs font-medium
/// text-muted-foreground`) + control + optional hint
/// (`text-2xs text-muted-foreground/70`).
fn field_wrap(
    ui: &mut Ui<'_>,
    label: &str,
    hint: Option<&str>,
    cx: &mut MountCx,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    let t = cx.tokens;
    ui.column().w_fill().gap(4.0).children(|ui| {
        styled_text(ui, label, 11.0, t.muted_foreground, true, false, false);
        build(ui, cx);
        if let Some(hint) = hint {
            styled_text(
                ui,
                hint,
                11.0,
                t.muted_foreground.alpha(0.7),
                false,
                false,
                false,
            );
        }
    });
}

/// `Input size="sm"` node.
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

/// Closed `Select` — `SelectTrigger` + `SelectValue` display label.
/// `width` mirrors the Tailwind class (`w-56` → 224px, `w-full` → fill).
fn select_node(value: &str, display: &str, width: Option<f32>) -> Node {
    let trigger_props = match width {
        Some(w) => json!({ "width": w }),
        None => json!({ "fill": true }),
    };
    component(
        UI_SELECT,
        "Select",
        json!({ "value": value }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            trigger_props,
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(display)],
            )],
        )],
    )
}

/* --------------------------- command dialog --------------------------- */

/// Props for the registered `CommandDialogBody` component — the
/// `flex flex-col gap-2` form body between header and footer.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CommandDialogBodyProps {
    agent: AgentProps,
    provider: Option<ProviderProps>,
    command: String,
    args_text: String,
    wait: bool,
    until: String,
    timeout: String,
    busy: bool,
    error: Option<String>,
}

/// `CommandDialogBody` render entry.
pub fn render_command_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: CommandDialogBodyProps = serde_json::from_value(props.clone()).unwrap_or_default();
    command_dialog_body(ui, &parsed, cx);
}

fn command_dialog_body(ui: &mut Ui<'_>, props: &CommandDialogBodyProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let valid = slash_command_valid(&props.command);
    let known = props.provider.as_ref().and_then(|provider| {
        if props.command.is_empty() {
            return None;
        }
        let stripped = props.command.trim_start_matches('/');
        provider
            .commands
            .iter()
            .find(|c| c.as_str() == stripped || c.as_str() == props.command)
            .cloned()
    });
    let provider_hint = props
        .provider
        .as_ref()
        .map(|p| format!("provider: {} (advisory table)", p.id));

    ui.column().w_fill().gap(8.0).children(|ui| {
        field_wrap(ui, "Command", provider_hint.as_deref(), cx, |ui, cx| {
            render_node(
                ui,
                &input_node(&props.command, "/model", "Slash command"),
                cx,
                false,
            );
        });
        if !props.command.is_empty() && !valid {
            styled_text(
                ui,
                "must look like /name (letters, digits, _ and -)",
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let Some(provider) = &props.provider {
            if !provider.commands.is_empty() {
                // `flex flex-wrap gap-1` chip buttons —
                // `rounded-sm border border-border/60 px-1.5 py-0.5
                // font-mono text-2xs text-muted-foreground`.
                ui.row().w_fill().flex_wrap().items_center().gap(4.0).children(|ui| {
                    for c in provider.commands.iter().take(12) {
                        let chip = format!("/{c}");
                        inline_button(ui, cx, &chip, |ui, _cx| {
                            ui.column()
                                .px(6.0)
                                .py(2.0)
                                .rounded(4.0)
                                .border(1.0, t.border.alpha(0.6))
                                .children(|ui| {
                                    styled_text(
                                        ui,
                                        &chip,
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        true,
                                        false,
                                    );
                                });
                        });
                    }
                    if provider.commands.len() > 12 {
                        styled_text(
                            ui,
                            &format!("+{} more", provider.commands.len() - 12),
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            false,
                        );
                    }
                });
            }
        }
        if known.is_some() {
            muted_line(ui, "known_command: true (advisory, unverified)", 1.0, cx);
        } else if !props.command.is_empty() && valid && props.provider.is_some() {
            muted_line(
                ui,
                "not in the advisory table — still forwarded (known_command is a hint, never a gate)",
                1.0,
                cx,
            );
        }
        field_wrap(
            ui,
            "Arguments",
            Some("joined with spaces upstream; no quoting layer"),
            cx,
            |ui, cx| {
                render_node(
                    ui,
                    &input_node(&props.args_text, "optional args", "Command arguments"),
                    cx,
                    false,
                );
            },
        );
        // `flex items-center gap-2` switch row.
        ui.row().items_center().gap(8.0).children(|ui| {
            render_node(
                ui,
                &component(
                    UI_SWITCH,
                    "Switch",
                    json!({
                        "size": "sm",
                        "checked": props.wait,
                        "aria-label": "Wait for status after submit",
                    }),
                    vec![],
                ),
                cx,
                false,
            );
            styled_text(
                ui,
                "wait for a status transition after submit",
                11.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
        });
        if props.wait {
            ui.column().w_fill().gap(4.0).children(|ui| {
                field_wrap(ui, "Wait until", None, cx, |ui, cx| {
                    // Web `SelectValue` renders the raw value (items
                    // unmounted while closed; `aria-label` dropped by
                    // `SelectTrigger` — same as handoffs_surface).
                    render_node(
                        ui,
                        &select_node(&props.until, &props.until, Some(224.0)),
                        cx,
                        false,
                    );
                });
                field_wrap(ui, "Timeout (ms)", None, cx, |ui, cx| {
                    render_node(
                        ui,
                        &input_node(&props.timeout, "optional", "Wait timeout ms"),
                        cx,
                        false,
                    );
                });
            });
        }
        if let Some(error) = &props.error {
            styled_text(
                ui,
                &format!("command failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
    });
}

/// `CommandDialogView` — `Dialog open` node tree; the body is a
/// registered `CommandDialogBody` component.
fn command_dialog_node(
    agent: &AgentProps,
    provider: Option<&ProviderProps>,
    dialog: &CommandDialogFixtureProps,
) -> Node {
    let valid = slash_command_valid(&dialog.command);
    let body_props = json!({
        "agent": agent,
        "provider": provider,
        "command": dialog.command,
        "argsText": dialog.args_text,
        "wait": dialog.wait,
        "until": dialog.until.as_deref().unwrap_or("__default__"),
        "timeout": dialog.timeout,
        "busy": dialog.busy,
        "error": dialog.error,
    });
    component(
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
                        component(
                            UI_DIALOG,
                            "DialogTitle",
                            json!({}),
                            vec![text_node("Send slash command")],
                        ),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(&format!(
                                "Provider slash-command passthrough to {} ({}) via the controls plugin — submitted as prompt text, so interpretation is provider-TUI dependent (fragile by contract). Generation guards are applied automatically.",
                                agent_label(agent),
                                agent.pane_id
                            ))],
                        ),
                    ],
                ),
                component(SURFACE_TSX, "CommandDialogBody", body_props, vec![]),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    vec![
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": dialog.busy }),
                            vec![text_node("Cancel")],
                        ),
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "sm",
                                "disabled": dialog.busy || !valid || dialog.command.trim().is_empty(),
                            }),
                            vec![text_node(if dialog.busy { "Sending…" } else { "Send command" })],
                        ),
                    ],
                ),
            ],
        )],
    )
}

/* --------------------------- interrupt dialog ------------------------- */

/// Props for the registered `InterruptDialogBody` component.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct InterruptDialogBodyProps {
    agent: AgentProps,
    keys_text: String,
    busy: bool,
    error: Option<String>,
}

/// `InterruptDialogBody` render entry.
pub fn render_interrupt_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: InterruptDialogBodyProps =
        serde_json::from_value(props.clone()).unwrap_or_default();
    interrupt_dialog_body(ui, &parsed, cx);
}

fn interrupt_dialog_body(ui: &mut Ui<'_>, props: &InterruptDialogBodyProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(8.0).children(|ui| {
        field_wrap(
            ui,
            "Keys",
            Some("space or comma separated, e.g. esc or ctrl+c"),
            cx,
            |ui, cx| {
                render_node(
                    ui,
                    &input_node(&props.keys_text, "esc", "Interrupt keys"),
                    cx,
                    false,
                );
            },
        );
        if let Some(error) = &props.error {
            styled_text(
                ui,
                &format!("interrupt failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
    });
}

/// `InterruptDialogView` — `Dialog open` node tree.
fn interrupt_dialog_node(agent: &AgentProps, dialog: &InterruptDialogFixtureProps) -> Node {
    let body_props = json!({
        "agent": agent,
        "keysText": dialog.keys_text,
        "busy": dialog.busy,
        "error": dialog.error,
    });
    component(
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
                        component(
                            UI_DIALOG,
                            "DialogTitle",
                            json!({}),
                            vec![text_node("Interrupt agent")],
                        ),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(&format!(
                                "PTY-level key injection into {} ({}) — NOT a structured interrupt; the effect depends on the provider's keybindings. Empty keys send the plugin default (esc). Generation guards are applied automatically.",
                                agent_label(agent),
                                agent.pane_id
                            ))],
                        ),
                    ],
                ),
                component(SURFACE_TSX, "InterruptDialogBody", body_props, vec![]),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    vec![
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": dialog.busy }),
                            vec![text_node("Cancel")],
                        ),
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "destructive", "disabled": dialog.busy }),
                            vec![text_node(if dialog.busy { "Sending keys…" } else { "Send keys" })],
                        ),
                    ],
                ),
            ],
        )],
    )
}

/* ------------------------------- wait dialog -------------------------- */

/// Props for the registered `WaitDialogBody` component.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct WaitDialogBodyProps {
    agent: AgentProps,
    until: String,
    timeout: String,
    busy: bool,
    error: Option<String>,
}

/// `WaitDialogBody` render entry.
pub fn render_wait_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: WaitDialogBodyProps = serde_json::from_value(props.clone()).unwrap_or_default();
    wait_dialog_body(ui, &parsed, cx);
}

fn wait_dialog_body(ui: &mut Ui<'_>, props: &WaitDialogBodyProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(8.0).children(|ui| {
        field_wrap(ui, "Wait until", None, cx, |ui, cx| {
            render_node(
                ui,
                &select_node(&props.until, &props.until, Some(224.0)),
                cx,
                false,
            );
        });
        field_wrap(ui, "Timeout (ms)", None, cx, |ui, cx| {
            render_node(
                ui,
                &input_node(&props.timeout, "optional", "Wait timeout ms"),
                cx,
                false,
            );
        });
        if let Some(error) = &props.error {
            styled_text(
                ui,
                &format!("wait failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
    });
}

/// `WaitDialogView` — `Dialog open` node tree.
fn wait_dialog_node(agent: &AgentProps, dialog: &WaitDialogFixtureProps) -> Node {
    let body_props = json!({
        "agent": agent,
        "until": dialog.until.as_deref().unwrap_or("__default__"),
        "timeout": dialog.timeout,
        "busy": dialog.busy,
        "error": dialog.error,
    });
    component(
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
                        component(
                            UI_DIALOG,
                            "DialogTitle",
                            json!({}),
                            vec![text_node("Wait for agent status")],
                        ),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(&format!(
                                "Observe {} ({}) until the status matches — non-mutating read through the controls plugin.",
                                agent_label(agent),
                                agent.pane_id
                            ))],
                        ),
                    ],
                ),
                component(SURFACE_TSX, "WaitDialogBody", body_props, vec![]),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    vec![
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": dialog.busy }),
                            vec![text_node("Cancel")],
                        ),
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "disabled": dialog.busy }),
                            vec![text_node(if dialog.busy { "Waiting…" } else { "Wait" })],
                        ),
                    ],
                ),
            ],
        )],
    )
}

/* ------------------------------- start dialog ------------------------- */

/// Props for the registered `StartDialogBody` component.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StartDialogBodyProps {
    cap: CapFixture,
    panes: Vec<PaneProps>,
    agents: Vec<AgentProps>,
    pane_id: String,
    kind: String,
    custom_kind: String,
    name: String,
    model: String,
    reasoning: String,
    permission_mode: String,
    resume_value: String,
    resume_from: String,
    timeout_ms: String,
    wait: bool,
    until: String,
    busy: bool,
    error: Option<String>,
}

/// `StartDialogBody` render entry.
pub fn render_start_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: StartDialogBodyProps = serde_json::from_value(props.clone()).unwrap_or_default();
    start_dialog_body(ui, &parsed, cx);
}

/// `agentKind` resolution shared by the start body/footer —
/// `kind === "__custom__" ? customKind.trim() : kind`.
fn start_agent_kind(kind: &str, custom_kind: &str) -> String {
    if kind == "__custom__" {
        custom_kind.trim().to_string()
    } else {
        kind.to_string()
    }
}

fn start_dialog_body(ui: &mut Ui<'_>, props: &StartDialogBodyProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let provider_ids: Vec<&str> = props.cap.providers.iter().map(|p| p.id.as_str()).collect();
    let agent_kind = start_agent_kind(&props.kind, &props.custom_kind);
    let provider = provider_for(Some(&props.cap), &agent_kind);
    let launch = provider.and_then(|p| p.launch.as_ref());
    let both_resume = !props.resume_value.trim().is_empty() && !props.resume_from.is_empty();

    // `flex max-h-80 flex-col gap-2 overflow-y-auto pr-1` — capped at
    // 320px and clipped like the Web scroll viewport's initial view.
    ui.column()
        .w_fill()
        .max_h(320.0)
        .overflow_hidden()
        .pr(4.0)
        .gap(8.0)
        .children(|ui| {
        // Pane field — `Select` with the `__none__` sentinel.
        field_wrap(
            ui,
            "Pane",
            Some("must sit at its interactive shell prompt; herdr rejects busy panes"),
            cx,
            |ui, cx| {
                // Web `SelectValue` renders the raw sentinel/value.
                let value = if props.pane_id.is_empty() {
                    "__none__".to_string()
                } else {
                    props.pane_id.clone()
                };
                render_node(ui, &select_node(&value, &value, None), cx, false);
            },
        );
        if props.panes.is_empty() {
            muted_line(ui, "no panes in the snapshot", 1.0, cx);
        }
        // `flex gap-2` — Agent kind + conditional Custom kind.
        ui.row().w_fill().gap(8.0).children(|ui| {
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                field_wrap(ui, "Agent kind", None, cx, |ui, cx| {
                    if !provider_ids.is_empty() {
                        render_node(
                            ui,
                            &select_node(&props.kind, &props.kind, None),
                            cx,
                            false,
                        );
                    } else {
                        render_node(
                            ui,
                            &input_node(&props.custom_kind, "claude", "Agent kind"),
                            cx,
                            false,
                        );
                    }
                });
            });
            if !provider_ids.is_empty() && props.kind == "__custom__" {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    field_wrap(ui, "Custom kind", None, cx, |ui, cx| {
                        render_node(
                            ui,
                            &input_node(
                                &props.custom_kind,
                                "provider kind or alias",
                                "Custom agent kind",
                            ),
                            cx,
                            false,
                        );
                    });
                });
            }
        });
        field_wrap(
            ui,
            "Name",
            Some("optional; herdr rules [a-z][a-z0-9_-]{0,31}, default <kind>-<suffix>"),
            cx,
            |ui, cx| {
                render_node(
                    ui,
                    &input_node(&props.name, "optional", "Agent name"),
                    cx,
                    false,
                );
            },
        );
        // Launch-options block — verbatim contract verdicts.
        if let Some(launch) = launch {
            if launch.model
                || launch.reasoning
                || !launch.permission_modes.is_empty()
                || launch.resume_supported
            {
                ui.column()
                    .w_fill()
                    .gap(4.0)
                    .px(8.0)
                    .py(6.0)
                    .rounded(6.0)
                    .border(1.0, t.border.alpha(0.6))
                    .children(|ui| {
                        styled_text(
                            ui,
                            &format!(
                                "Launch options — {}",
                                provider.map(|p| p.id.as_str()).unwrap_or("provider")
                            ),
                            11.0,
                            t.muted_foreground,
                            true,
                            false,
                            false,
                        );
                        if launch.model {
                            field_wrap(ui, "Model", None, cx, |ui, cx| {
                                render_node(
                                    ui,
                                    &input_node(&props.model, "optional", "Model"),
                                    cx,
                                    false,
                                );
                            });
                        }
                        if launch.reasoning {
                            field_wrap(ui, "Reasoning", None, cx, |ui, cx| {
                                render_node(
                                    ui,
                                    &input_node(&props.reasoning, "optional", "Reasoning level"),
                                    cx,
                                    false,
                                );
                            });
                        }
                        if !launch.permission_modes.is_empty() {
                            field_wrap(ui, "Permission mode", None, cx, |ui, cx| {
                                let value = if props.permission_mode.is_empty() {
                                    "__default__".to_string()
                                } else {
                                    props.permission_mode.clone()
                                };
                                render_node(
                                    ui,
                                    &select_node(&value, &value, None),
                                    cx,
                                    false,
                                );
                            });
                        }
                        if launch.resume_supported {
                            muted_line(
                                ui,
                                &format!(
                                    "resume supported: {}",
                                    launch.resume_detail.as_deref().unwrap_or("yes")
                                ),
                                0.7,
                                cx,
                            );
                        }
                    });
            } else {
                muted_line(
                    ui,
                    &format!(
                        "no verified launch options for {} — model/reasoning/permission-mode/resume are unsupported upstream",
                        provider.map(|p| p.id.as_str()).unwrap_or("this provider")
                    ),
                    0.7,
                    cx,
                );
            }
        } else if !props.kind.is_empty() || !props.custom_kind.trim().is_empty() {
            muted_line(
                ui,
                "provider not in the capability table — launch options stay unsupported (never defaulted)",
                0.7,
                cx,
            );
        }
        // Resume block — hidden only when launch exists and resume is
        // unsupported.
        if !(launch.is_some() && launch.map(|l| !l.resume_supported).unwrap_or(false)) {
            ui.column()
                .w_fill()
                .gap(8.0)
                .px(8.0)
                .py(6.0)
                .rounded(6.0)
                .border(1.0, t.border.alpha(0.6))
                .children(|ui| {
                    styled_text(
                        ui,
                        "Resume (optional)",
                        11.0,
                        t.muted_foreground,
                        true,
                        false,
                        false,
                    );
                    field_wrap(
                        ui,
                        "Resume session value",
                        Some("literal provider session id/path"),
                        cx,
                        |ui, cx| {
                            render_node(
                                ui,
                                &input_node(
                                    &props.resume_value,
                                    "optional",
                                    "Resume session value",
                                ),
                                cx,
                                false,
                            );
                        },
                    );
                    field_wrap(
                        ui,
                        "Or resume from agent",
                        Some("reuses the target's reported agent_session"),
                        cx,
                        |ui, cx| {
                            let value = if props.resume_from.is_empty() {
                                "__none__".to_string()
                            } else {
                                props.resume_from.clone()
                            };
                            render_node(
                                ui,
                                &select_node(&value, &value, None),
                                cx,
                                false,
                            );
                        },
                    );
                    if both_resume {
                        styled_text(
                            ui,
                            "pick at most one of resume value or resume-from target",
                            11.0,
                            t.destructive,
                            false,
                            false,
                            false,
                        );
                    }
                });
        }
        // `flex items-center gap-2` wait switch row.
        ui.row().items_center().gap(8.0).children(|ui| {
            render_node(
                ui,
                &component(
                    UI_SWITCH,
                    "Switch",
                    json!({
                        "size": "sm",
                        "checked": props.wait,
                        "aria-label": "Wait for agent after launch",
                    }),
                    vec![],
                ),
                cx,
                false,
            );
            styled_text(
                ui,
                "wait for the agent to reach a status after launch",
                11.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
        });
        if props.wait {
            field_wrap(ui, "Wait until", None, cx, |ui, cx| {
                render_node(
                    ui,
                    &select_node(&props.until, &props.until, Some(224.0)),
                    cx,
                    false,
                );
            });
        }
        field_wrap(
            ui,
            "Launch timeout (ms)",
            Some("agent.start readiness wait, (3000, 300000]"),
            cx,
            |ui, cx| {
                render_node(
                    ui,
                    &input_node(
                        &props.timeout_ms,
                        "optional (upstream default 30000)",
                        "Launch timeout ms",
                    ),
                    cx,
                    false,
                );
            },
        );
        if let Some(error) = &props.error {
            styled_text(
                ui,
                &format!("start failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
    });
}

/// `StartDialogView` — `Dialog open` node tree (`max-w-lg`).
fn start_dialog_node(
    cap: &CapFixture,
    panes: &[PaneProps],
    agents: &[AgentProps],
    dialog: &StartDialogFixtureProps,
) -> Node {
    let agent_kind = start_agent_kind(&dialog.kind, &dialog.custom_kind);
    let can_submit = !dialog.pane_id.is_empty()
        && !agent_kind.is_empty()
        && !(dialog.resume_value.trim() != "" && !dialog.resume_from.is_empty());
    let body_props = json!({
        "cap": cap,
        "panes": panes,
        "agents": agents,
        "paneId": dialog.pane_id,
        "kind": dialog.kind,
        "customKind": dialog.custom_kind,
        "name": dialog.name,
        "model": dialog.model,
        "reasoning": dialog.reasoning,
        "permissionMode": dialog.permission_mode,
        "resumeValue": dialog.resume_value,
        "resumeFrom": dialog.resume_from,
        "timeoutMs": dialog.timeout_ms,
        "wait": dialog.wait,
        "until": dialog.until.as_deref().unwrap_or("__default__"),
        "busy": dialog.busy,
        "error": dialog.error,
    });
    component(
        UI_DIALOG,
        "Dialog",
        json!({ "open": true }),
        vec![component(
            UI_DIALOG,
            "DialogContent",
            json!({ "className": "max-w-lg" }),
            vec![
                component(
                    UI_DIALOG,
                    "DialogHeader",
                    json!({}),
                    vec![
                        component(
                            UI_DIALOG,
                            "DialogTitle",
                            json!({}),
                            vec![text_node("Start agent")],
                        ),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(
                                "Launch a detected agent kind in an existing shell pane through the controls plugin. Launch options map to provider CLI args via the contract's per-provider table; unsupported options are hidden, never defaulted. Raw --arg passthrough is not exposed here.",
                            )],
                        ),
                    ],
                ),
                component(SURFACE_TSX, "StartDialogBody", body_props, vec![]),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    vec![
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": dialog.busy }),
                            vec![text_node("Cancel")],
                        ),
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "disabled": dialog.busy || !can_submit }),
                            vec![text_node(if dialog.busy { "Launching…" } else { "Start agent" })],
                        ),
                    ],
                ),
            ],
        )],
    )
}

/* ------------------------------ surface view -------------------------- */

/// `ControlsSurfaceView` — `flex h-full min-h-0 flex-col` >
/// `DialogPanel` > padded content: header row (intro + Refresh),
/// status lines, capability line, then the ready sections (Agents /
/// Operations / Launch / dialogs note / outcome) when `ready`.
fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let cap = props.cap.as_ref();
    let selected_agent = props
        .selected_pane_id
        .as_deref()
        .and_then(|id| props.agents.iter().find(|a| a.pane_id == id))
        .or_else(|| props.agents.first());
    let selected_provider = selected_agent
        .and_then(|a| a.agent.as_deref())
        .and_then(|kind| provider_for(cap, kind));

    let can_command = supports_mutation(cap, "command");
    let can_interrupt = supports_mutation(cap, "interrupt");
    let can_start = supports_mutation(cap, "start");
    let can_wait = supports(cap, "wait");
    let mutations_advertised = cap.is_some_and(|c| {
        MUTATION_ALLOWLIST
            .iter()
            .any(|m| c.mutation_commands.iter().any(|x| x == m))
    });

    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(24.0).gap(16.0).children(|ui| {
            // Header row — `flex items-start justify-between gap-2`.
            ui.row().w_fill().items_start().justify_between().gap(8.0).children(|ui| {
                // Flex item shrinks to the row remainder so the
                // paragraph wraps like the Web `<p>` (fit-width would
                // measure one line and never wrap).
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, DESC, 11.0, t.muted_foreground, false, false, false);
                });
                render_node(
                    ui,
                    &component(
                        UI_BUTTON,
                        "Button",
                        json!({
                            "size": "xs",
                            "variant": "ghost",
                            "disabled": props.refreshing,
                            "aria-label": "Refresh controls",
                        }),
                        vec![
                            glyph_node("refresh-cw", 14.0),
                            text_node("Refresh"),
                        ],
                    ),
                    cx,
                    false,
                );
            });

            match &props.status {
                StatusProps::Loading => {
                    centered_status(ui, "loading controls…", cx);
                }
                StatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    centered_status(ui, &line, cx);
                }
                _ => {}
            }

            if let Some(cap) = cap {
                let mut line = format!("contract {} v{}", cap.contract, cap.version);
                if !cap.mutation_commands.is_empty() {
                    line.push_str(&format!(
                        " · mutation_commands: {}",
                        cap.mutation_commands.join(", ")
                    ));
                }
                if !cap.providers.is_empty() {
                    line.push_str(&format!(" · {} providers", cap.providers.len()));
                }
                muted_line(ui, &line, 0.7, cx);
            }

            if matches!(props.status, StatusProps::Ready { .. }) {
                // `flex flex-col gap-4`.
                ui.column().w_fill().gap(16.0).children(|ui| {
                    if cap.is_none() {
                        muted_line(
                            ui,
                            "capability probe unavailable — operations stay gated off",
                            1.0,
                            cx,
                        );
                    }
                    if cap.is_some() && !mutations_advertised {
                        muted_line(
                            ui,
                            "this plugin build advertises no mutation commands — read-only wait remains available",
                            1.0,
                            cx,
                        );
                    }

                    // Agents section.
                    ui.column().w_fill().gap(6.0).children(|ui| {
                        section_heading(ui, "Agents", cx);
                        if props.agents.is_empty() {
                            muted_line(
                                ui,
                                "no agents in the snapshot — start one below or in a pane",
                                1.0,
                                cx,
                            );
                        } else {
                            ui.column().w_fill().gap(4.0).children(|ui| {
                                for agent in &props.agents {
                                    agent_row(
                                        ui,
                                        agent,
                                        selected_agent.map(|s| s.pane_id.as_str())
                                            == Some(agent.pane_id.as_str()),
                                        cx,
                                    );
                                }
                            });
                        }
                    });

                    // Operations section — gated per capability.
                    if let Some(agent) = selected_agent {
                        ui.column().w_fill().gap(6.0).children(|ui| {
                            section_heading(
                                ui,
                                &format!("Operations — {}", agent_label(agent)),
                                cx,
                            );
                            if agent.agent_status == "blocked" {
                                styled_text(
                                    ui,
                                    "agent is blocked — prompt-based commands are rejected upstream (requires_interactive_input); use interrupt or the pane itself for the open dialog",
                                    11.0,
                                    t.warning,
                                    false,
                                    false,
                                    false,
                                );
                            }
                            // `flex flex-wrap items-center gap-1`.
                            ui.row().w_fill().flex_wrap().items_center().gap(4.0).children(|ui| {
                                if can_command {
                                    render_node(
                                        ui,
                                        &component(
                                            UI_BUTTON,
                                            "Button",
                                            json!({ "size": "xs", "variant": "ghost-muted" }),
                                            vec![
                                                glyph_node("send", 14.0),
                                                text_node("Slash command…"),
                                            ],
                                        ),
                                        cx,
                                        false,
                                    );
                                }
                                if can_interrupt {
                                    render_node(
                                        ui,
                                        &component(
                                            UI_BUTTON,
                                            "Button",
                                            json!({ "size": "xs", "variant": "ghost-muted" }),
                                            vec![
                                                glyph_node("circle-stop", 14.0),
                                                text_node("Interrupt…"),
                                            ],
                                        ),
                                        cx,
                                        false,
                                    );
                                }
                                if can_wait {
                                    render_node(
                                        ui,
                                        &component(
                                            UI_BUTTON,
                                            "Button",
                                            json!({
                                                "size": "xs",
                                                "variant": "ghost-muted",
                                                "title": "agent.wait with upstream defaults (idle|done|blocked)",
                                            }),
                                            vec![
                                                glyph_node("hourglass", 14.0),
                                                text_node("Wait now"),
                                            ],
                                        ),
                                        cx,
                                        false,
                                    );
                                    render_node(
                                        ui,
                                        &component(
                                            UI_BUTTON,
                                            "Button",
                                            json!({ "size": "xs", "variant": "ghost-muted" }),
                                            vec![
                                                glyph_node("hourglass", 14.0),
                                                text_node("Wait…"),
                                            ],
                                        ),
                                        cx,
                                        false,
                                    );
                                }
                            });
                            if !can_command && !can_interrupt && !can_wait {
                                muted_line(
                                    ui,
                                    "no operations offered — capability gating closed every command for this host",
                                    1.0,
                                    cx,
                                );
                            }
                        });
                    }

                    // Launch section.
                    if can_start {
                        ui.column().w_fill().gap(6.0).children(|ui| {
                            section_heading(ui, "Launch", cx);
                            ui.row().children(|ui| {
                                render_node(
                                    ui,
                                    &component(
                                        UI_BUTTON,
                                        "Button",
                                        json!({ "size": "xs", "variant": "ghost-muted" }),
                                        vec![
                                            glyph_node("play", 14.0),
                                            text_node("Start agent…"),
                                        ],
                                    ),
                                    cx,
                                    false,
                                );
                            });
                            muted_line(
                                ui,
                                "agent.start in an existing shell pane with the contract's per-provider launch options (model / reasoning / permission-mode / resume)",
                                0.7,
                                cx,
                            );
                        });
                    }

                    // Structured-dialogs note.
                    if let Some(cap) = cap {
                        let entries: Vec<String> = cap
                            .dialogs
                            .iter()
                            .filter_map(|(name, status)| {
                                status.as_str().map(|s| format!("{name}={s}"))
                            })
                            .collect();
                        let mut line = format!(
                            "structured dialogs (approval/question/attachments/goals): {}",
                            if entries.is_empty() {
                                "not advertised".to_string()
                            } else {
                                entries.join(", ")
                            }
                        );
                        if !cap.upstream_gaps.is_empty() {
                            line.push_str(&format!(" · upstream gaps: {}", cap.upstream_gaps.len()));
                        }
                        muted_line(ui, &line, 0.7, cx);
                    }

                    if let Some(outcome) = &props.outcome {
                        result_view(ui, outcome, cx);
                    }
                });
            }

            // Dialogs — siblings of `DialogPanel` in the Web tree;
            // `ui.dialog` chrome overlays regardless of position.
            if let (Some(agent), Some(dialog)) = (selected_agent, &props.command_dialog) {
                render_node(
                    ui,
                    &command_dialog_node(agent, selected_provider, dialog),
                    cx,
                    false,
                );
            }
            if let Some(agent) = selected_agent {
                if let Some(dialog) = &props.interrupt_dialog {
                    render_node(ui, &interrupt_dialog_node(agent, dialog), cx, false);
                }
                if let Some(dialog) = &props.wait_dialog {
                    render_node(ui, &wait_dialog_node(agent, dialog), cx, false);
                }
            }
            if let (Some(cap), Some(dialog)) = (cap, &props.start_dialog) {
                render_node(
                    ui,
                    &start_dialog_node(cap, &props.panes, &props.agents, dialog),
                    cx,
                    false,
                );
            }
        });
    });
}

/* ------------------------------ fixture -------------------------------- */

/// `ControlsSurfaceFixture` — the story entry point. Every data slot
/// is prop-driven; dialog presence arrives pre-seeded (presence =
/// open, matching the Web fixture's `!= null` initial state).
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
}

/// `ControlsGlyph` — lucide-class icon for fixture internals.
/// Approximations: `bot`→`Cpu`, `send`→`Send`, `circle-stop`→`Power`,
/// `hourglass`→`Hourglass`, `play`→`Play`, `refresh-cw`→`Refresh`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "bot" => IconName::Cpu,
        "send" => IconName::Send,
        "circle-stop" => IconName::Power,
        "hourglass" => IconName::Hourglass,
        "play" => IconName::Play,
        "refresh-cw" => IconName::Refresh,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
