//! CPUI fixture-driven port of `src/components/plugins/agents/HandoffsSurface.tsx`
//! (issue #939, program #908 — `handoffs.surface`).
//!
//! The Web surface splits into `HandoffsSurface` (container: capability
//! probe, store subscription, lazy `list --status`/`status`/`resume-info`
//! fetches) and the pure `HandoffsSurfaceView` + `HandoffsSurfaceFixture`
//! story entry point. This module ports the view: header copy + Refresh
//! button, status/capability notes, the status-filter `Select`, record
//! rows (`HandoffRow`), the selected-record detail
//! (`HandoffDetailView` → Source/Target intent/Lineage/Checks/Payload/
//! Execution sections), the resume-info disclosure (`ResumeInfoView`),
//! and the mutation confirmation dialog (`HandoffMutationDialog`) behind
//! `HandoffActionsView` buttons.
//!
//! Fixture props are the view's own prop envelope in camelCase; nested
//! domain objects keep the TS field names (snake_case) — the same
//! convention as `conversations_surface`/`automations_surface`.
//!
//! Recorded approximations:
//! - `toLocaleString` has no CPUI analogue → ISO-slice `YYYY-MM-DD HH:MM`
//!   fallback (fixtures keep timestamps null → `—`).
//! - `uppercase` section headings paint the CSS-uppercased form while
//!   the DOM label stays untransformed (`Role::Heading` surface).
//! - `tracking-wide` letter-spacing has no text-run API.
//! - Hover states (`hover:bg-accent/40`) and `animate-spin` are not
//!   expressible; the refresh glyph stays static.
//! - The mutation dialog's internal form state is seeded to the React
//!   `useState` defaults (`targetMode=auto`, `strategy=inherit`, all
//!   text inputs empty, switches off); fields render as closed
//!   `Select`/`Input`/`Switch` component nodes.
//! - `Badge`/`StatusBadge` `title` tooltips have no hover surface —
//!   passed through as props, not painted.

use cpui::accesskit::Role;
use cpui::{IconName, Key, Rect, Sizing, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::overlay::{surface, type_line_height};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const SURFACE_TSX: &str = "src/components/plugins/agents/HandoffsSurface.tsx";
const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BADGE_GENERIC: &str = "src/components/ui/feedback/badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_DIALOG: &str = "src/components/ui/overlays/dialog.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const UI_SWITCH: &str = "src/components/ui/actions/switch.tsx";

const DESC: &str = "Handoff and delegation records from the rebuildup.handoff plugin — payload references bound to a source pane/agent generation with a status lifecycle, execution targets, and lineage. execute/delegate/merge-back are offered per host capability behind a confirmation dialog; create stays agent-side (CLI/MCP).";

const UNAVAILABLE_LABELS: [(&str, &str); 5] = [
    ("not_installed", "handoff plugin not installed"),
    ("disabled", "handoff plugin disabled"),
    ("incompatible", "handoff contract incompatible"),
    ("unreachable", "handoff host unreachable"),
    ("error", "handoffs unavailable"),
];

const LINEAGE_KINDS: [&str; 5] = [
    "fork",
    "provider_handoff",
    "merge_back",
    "subagent_spawn",
    "subagent_result",
];

const MUTATION_TITLES: [(&str, &str); 3] = [
    ("execute", "Execute handoff?"),
    ("delegate", "Delegate from handoff?"),
    ("merge-back", "Merge result back?"),
];

const MUTATION_CONFIRM: [(&str, &str); 3] = [
    ("execute", "Execute"),
    ("delegate", "Delegate"),
    ("merge-back", "Merge back"),
];

const MUTATION_DESCRIPTIONS: [(&str, &str); 3] = [
    (
        "execute",
        "Runs the handoff end-to-end: staleness gate → strategy decision → target surface (optionally a remote saved machine) → agent.start → payload prompt → delivered. The record must be pending/ready with an ok transfer check; the plugin refuses stale sources before any mutation.",
    ),
    (
        "delegate",
        "Creates a child handoff record (subagent_spawn) bound to this record's pane, then runs the normal execute pipeline as a new agent — unless 'record only' is set. Same-session only in v1; --remote is never sent.",
    ),
    (
        "merge-back",
        "Creates a result record (subagent_result/merge_back) reporting on this child and delivers it via agent.prompt to the delegating agent's EXISTING pane — agent.start is never called on a pane that already runs an agent — unless 'record only' is set.",
    ),
];

/* ------------------------------- props -------------------------------- */

/// `HandoffsSurfaceFixture` prop envelope (camelCase) — every data
/// slot is prop-driven; `selectedId`, `statusFilter`, `mutationAction`
/// and `resume.open` arrive pre-seeded.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    machine: Option<String>,
    state: StateProps,
    /// `undefined` (probing) and `null` (unavailable) both deserialize
    /// to `None` — the view treats them identically.
    cap: Option<CapProps>,
    refreshing: bool,
    status_filter: Option<String>,
    filtered: Option<FilteredProps>,
    selected_id: Option<String>,
    detail: Option<DetailProps>,
    resume: ResumeProps,
    mutation_action: Option<String>,
}

/// `HandoffCapability` — fixture normalizes `commands`/
/// `mutationCommands` iterables to `Set`; serde keeps them arrays.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct CapProps {
    contract: String,
    version: String,
    commands: Vec<String>,
    mutation_commands: Vec<String>,
    has_mutation_commands: bool,
    execution: Option<String>,
}

/// `HandoffMachineState` — `listError` is camelCase in the TS model.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct StateProps {
    status: MachineStatusProps,
    list: Option<ListReportProps>,
    list_error: Option<String>,
}

/// `HandoffMachineStatus` — `detail` is optional on `unavailable`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum MachineStatusProps {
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

/// `HandoffFilteredSlot` — lazy `list --status` refetch.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct FilteredProps {
    report: Option<ListReportProps>,
    loading: bool,
    error: Option<String>,
}

/// `HandoffDetailSlot`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct DetailProps {
    loading: bool,
    error: Option<String>,
    report: Option<StatusReportProps>,
}

/// `HandoffResumeSlot` — `open` is the disclosure flag.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ResumeProps {
    open: bool,
    loading: bool,
    error: Option<String>,
    report: Option<ResumeReportProps>,
}

/* --------------------------- domain structs --------------------------- */

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct AgentSessionRefProps {
    agent: Option<String>,
    kind: Option<String>,
    value: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct TransferProps {
    host: Option<String>,
    herdr_session: Option<String>,
    session_key: Option<String>,
    workspace_id: Option<String>,
    tab_id: Option<String>,
    pane_id: Option<String>,
    cwd: Option<String>,
    provider_kind: Option<String>,
    agent_session: Option<AgentSessionRefProps>,
    state_change_seq: Option<i64>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RelationshipProps {
    kind: String,
    parent_id: String,
    note: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct TargetSpecProps {
    pane_id: Option<String>,
    workspace_id: Option<String>,
    provider_hint: Option<String>,
    note: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct PayloadRefProps {
    kind: String,
    plugin: Option<String>,
    session_key: Option<String>,
    id: Option<String>,
    target: Option<String>,
    value: Option<String>,
    label: Option<String>,
    event_refs: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct PayloadExcerptProps {
    text: String,
    truncated: bool,
    source: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct PayloadProps {
    refs: Vec<PayloadRefProps>,
    excerpt: Option<PayloadExcerptProps>,
    requirements: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecTargetProps {
    pane_id: Option<String>,
    workspace_id: Option<String>,
    tab_id: Option<String>,
    created: bool,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecAgentProps {
    name: Option<String>,
    kind: Option<String>,
    pane_id: Option<String>,
    agent_session: Option<AgentSessionRefProps>,
    state_change_seq: Option<i64>,
    agent_status: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecErrorProps {
    step: Option<String>,
    message: Option<String>,
    at: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecObservationProps {
    agent_status: Option<String>,
    pane_present: Option<bool>,
    checked_at: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecRemoteProps {
    machine_id: Option<String>,
    label: Option<String>,
    target: Option<String>,
    session: Option<String>,
    enabled: bool,
    probed_at: Option<String>,
    server_version: Option<String>,
    protocol: Option<i64>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecWorktreeProps {
    path: Option<String>,
    branch: Option<String>,
    is_linked_worktree: bool,
    workspace_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecPromptProps {
    delivered_at: Option<String>,
    chars: Option<i64>,
    waited: bool,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExecutionProps {
    decided_at: Option<String>,
    strategy_used: Option<String>,
    provider_kind: Option<String>,
    decision: Option<String>,
    resume_args: Option<Vec<String>>,
    target: Option<ExecTargetProps>,
    agent: Option<ExecAgentProps>,
    prompt: Option<ExecPromptProps>,
    error: Option<ExecErrorProps>,
    cleaned_up: bool,
    observed: Option<ExecObservationProps>,
    remote: Option<ExecRemoteProps>,
    worktree: Option<ExecWorktreeProps>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RecordProps {
    id: String,
    status: String,
    strategy: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    transfer: Option<TransferProps>,
    target: Option<TargetSpecProps>,
    relationship: Option<RelationshipProps>,
    payload: PayloadProps,
    execution: Option<ExecutionProps>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct CheckProps {
    state: String,
    reason: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct TargetCheckProps {
    state: String,
    reason: Option<String>,
    agent_status: Option<String>,
    pane_present: Option<bool>,
    agent_session: Option<AgentSessionRefProps>,
    state_change_seq: Option<i64>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RemoteCheckProps {
    state: String,
    reason: Option<String>,
    machine_id: Option<String>,
    label: Option<String>,
    target: Option<String>,
    session: Option<String>,
    server_version: Option<String>,
    protocol: Option<i64>,
    note: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ListItemProps {
    id: String,
    status: String,
    strategy: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    relationship: Option<RelationshipProps>,
    child_count: i64,
    transfer: Option<TransferProps>,
    target: Option<TargetSpecProps>,
    target_pane_id: Option<String>,
    ref_count: i64,
    has_excerpt: bool,
    transfer_check: CheckProps,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ListReportProps {
    total: i64,
    count: i64,
    truncated: bool,
    items: Vec<ListItemProps>,
    state_file: Option<String>,
    generated_at: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RefResolutionProps {
    #[serde(rename = "ref")]
    payload_ref: PayloadRefProps,
    state: String,
    detail: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct LineageChildProps {
    id: String,
    status: Option<String>,
    kind: Option<String>,
    created_at: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct LineageParentProps {
    id: String,
    status: Option<String>,
    missing: bool,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct LineageProps {
    relationship: Option<RelationshipProps>,
    parent: Option<LineageParentProps>,
    parent_missing: bool,
    children: Vec<LineageChildProps>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct StatusReportProps {
    handoff: RecordProps,
    lineage: Option<LineageProps>,
    transfer_check: CheckProps,
    target_check: Option<TargetCheckProps>,
    remote_check: Option<RemoteCheckProps>,
    payload_resolution: Option<Vec<RefResolutionProps>>,
    missing_refs: Option<i64>,
    state_file: Option<String>,
    generated_at: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ResumeProviderProps {
    kind: String,
    native_resume: String,
    session_id_source: Option<String>,
    resume_args_template: Option<Vec<String>>,
    model_flag: Option<String>,
    notes: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ResumeReportProps {
    providers: Vec<ResumeProviderProps>,
    notes: Vec<String>,
    generated_at: Option<String>,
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

/// `Badge variant="outline" size="sm"` — the lineage-kind chip.
fn outline_badge_node(label: &str, title: Option<&str>) -> Node {
    let mut props = json!({ "variant": "outline", "size": "sm" });
    if let Some(title) = title {
        props["title"] = json!(title);
    }
    component(UI_BADGE_GENERIC, "Badge", props, vec![text_node(label)])
}

/// `HandoffsGlyph`-style painted lucide glyph for fixture internals.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "HandoffsGlyph",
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
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(name, Rect::new(idx, 0.0, size, size), color);
    });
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

/* --------------------------- layout node builders --------------------- */

/* ------------------------------ semantic row -------------------------- */

/// Semantic button surface for disclosure/composite rows — full-size
/// canvas carries `Role::Button` + the DOM `textContent` label and
/// records `click:{label}` (evidence-only; the fixture toggle is a
/// noop here). Mirrors `conversations_surface::row_button`.
fn row_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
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
            cx.events.push(format!("click:{label}"));
        }
    });
}

/// Fit-width variant of [`row_button`] for inline text links (the
/// lineage parent id `<button class="font-mono text-primary">`).
fn inline_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.stack().children(|ui| {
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
            cx.events.push(format!("click:{label}"));
        }
    });
}

/* ------------------------------ domain helpers ------------------------ */

/// `handoffStatus` → StatusBadge status (verbatim).
fn handoff_status(status: &str) -> &'static str {
    match status {
        "pending" => "neutral",
        "ready" => "info",
        "delivered" => "warning",
        "done" => "ok",
        "failed" => "error",
        _ => "neutral",
    }
}

/// `checkStatus` → StatusBadge status (verbatim).
fn check_status(state: &str) -> &'static str {
    match state {
        "ok" | "resolved" => "ok",
        "stale" | "missing_ref" => "warning",
        "unchecked" | "external" => "neutral",
        "error" => "error",
        _ => "neutral",
    }
}

/// `resumeStatus` → StatusBadge status (verbatim).
fn resume_status(status: &str) -> &'static str {
    match status {
        "supported" => "ok",
        "unsupported" => "neutral",
        "unknown" => "warning",
        _ => "neutral",
    }
}

fn is_lineage_kind(kind: &str) -> bool {
    LINEAGE_KINDS.contains(&kind)
}

/// `refSummary` — normalized payload-ref one-liner.
fn ref_summary(payload_ref: &PayloadRefProps) -> String {
    match payload_ref.kind.as_str() {
        "conversation_session" => payload_ref
            .session_key
            .clone()
            .unwrap_or_else(|| "conversation session".to_string()),
        "checkpoint" => format!("checkpoint {}", payload_ref.id.as_deref().unwrap_or("?")),
        "handoff_record" => format!("handoff {}", payload_ref.id.as_deref().unwrap_or("?")),
        "external" => format!(
            "{}: {}",
            payload_ref.target.as_deref().unwrap_or("external"),
            payload_ref.value.as_deref().unwrap_or("?")
        ),
        kind => match &payload_ref.plugin {
            Some(plugin) => format!("{kind} ({plugin})"),
            None => kind.to_string(),
        },
    }
}

/// `itemTargetLabel` — executed pane > hinted pane > workspace > hint.
fn item_target_label(item: &ListItemProps) -> Option<String> {
    if let Some(pane) = &item.target_pane_id {
        return Some(pane.clone());
    }
    if let Some(target) = &item.target {
        if let Some(pane) = &target.pane_id {
            return Some(pane.clone());
        }
        if let Some(ws) = &target.workspace_id {
            return Some(ws.clone());
        }
        if let Some(hint) = &target.provider_hint {
            return Some(format!("hint:{hint}"));
        }
    }
    None
}

/// `handoffsSupportsMutation` — local allowlist ∩ advertised
/// `mutation_commands` (when the document carried the field) ∩ flat
/// `commands`. `cap: None` covers both `undefined` (probing) and
/// `null` (unavailable) → `false` (the Web `=== true` gate).
fn supports_mutation(cap: Option<&CapProps>, command: &str) -> bool {
    const ALLOWLIST: [&str; 3] = ["execute", "delegate", "merge-back"];
    let Some(cap) = cap else {
        return false;
    };
    if !ALLOWLIST.contains(&command) || !cap.commands.iter().any(|c| c == command) {
        return false;
    }
    if cap.has_mutation_commands {
        return cap.mutation_commands.iter().any(|c| c == command);
    }
    true
}

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("handoffs unavailable")
}

fn mutation_lookup(action: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let title = MUTATION_TITLES
        .iter()
        .find(|(k, _)| *k == action)
        .map(|(_, v)| *v)?;
    let confirm = MUTATION_CONFIRM
        .iter()
        .find(|(k, _)| *k == action)
        .map(|(_, v)| *v)?;
    let desc = MUTATION_DESCRIPTIONS
        .iter()
        .find(|(k, _)| *k == action)
        .map(|(_, v)| *v)?;
    Some((title, confirm, desc))
}

/* ------------------------------ section heads ------------------------- */

/// `text-2xs font-medium uppercase tracking-wide text-muted-foreground`
/// h3/h4 — painted uppercase, DOM label untransformed. `fill` mirrors
/// the Web box: block-flow headings stretch (`true`); flex-row
/// `justify-between` headings shrink-to-fit (`false`).
fn section_heading_fill(ui: &mut Ui<'_>, label: &str, fill: bool, cx: &MountCx) {
    let t = cx.tokens;
    let painted = label.to_uppercase();
    surface(ui, Role::Heading, label, fill, false, |ui| {
        styled_text(ui, &painted, 11.0, t.muted_foreground, true, false, false);
    });
}

fn section_heading(ui: &mut Ui<'_>, label: &str, cx: &MountCx) {
    section_heading_fill(ui, label, true, cx);
}

/// Row-embedded heading (`Records`, `Provider resume capability`) —
/// Web flex item shrink-to-fit.
fn section_heading_fit(ui: &mut Ui<'_>, label: &str, cx: &MountCx) {
    section_heading_fill(ui, label, false, cx);
}

/// Small muted paragraph — `text-2xs text-muted-foreground`.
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

/* ------------------------------ check badges -------------------------- */

/// `TransferCheckBadge` — `ok` renders nothing; otherwise a StatusBadge
/// `{state}: {reason}` with the reason as `title`.
fn transfer_check_badge(check: &CheckProps) -> Option<Node> {
    if check.state == "ok" {
        return None;
    }
    let mut label = check.state.clone();
    if let Some(reason) = &check.reason {
        label.push_str(&format!(": {reason}"));
    }
    Some(component(
        UI_BADGE,
        "StatusBadge",
        json!({
            "status": check_status(&check.state),
            "size": "sm",
            "title": check.reason,
        }),
        vec![text_node(&label)],
    ))
}

/* ------------------------------- handoff row -------------------------- */

/// DOM `textContent` of a `HandoffRow` button (no inserted spaces) —
/// feeds the disclosure button's aria label.
fn handoff_row_label(item: &ListItemProps) -> String {
    let mut label = item.id.clone();
    label.push_str(&item.status);
    if let Some(strategy) = &item.strategy {
        label.push_str(strategy);
    }
    if let Some(rel) = &item.relationship {
        label.push_str(if is_lineage_kind(&rel.kind) {
            &rel.kind
        } else {
            ""
        });
        if !is_lineage_kind(&rel.kind) {
            label.push_str(&format!("lineage:{}", rel.kind));
        }
    }
    if item.child_count > 0 {
        label.push_str(&format!(
            "{} child{}",
            item.child_count,
            if item.child_count == 1 { "" } else { "ren" }
        ));
    }
    if item.transfer_check.state != "ok" {
        label.push_str(&item.transfer_check.state);
        if let Some(reason) = &item.transfer_check.reason {
            label.push_str(&format!(": {reason}"));
        }
    }
    label.push_str(&format!(
        "created {}",
        format_time(item.created_at.as_deref())
    ));
    if let Some(pane) = item.transfer.as_ref().and_then(|t| t.pane_id.as_deref()) {
        label.push_str(&format!("src {pane}"));
    }
    if let Some(target) = item_target_label(item) {
        label.push_str(&format!("→ {target}"));
    }
    label.push_str(&format!(
        "{} ref{}{}",
        item.ref_count,
        if item.ref_count == 1 { "" } else { "s" },
        if item.has_excerpt { " + excerpt" } else { "" }
    ));
    if item.updated_at.is_some() && item.updated_at != item.created_at {
        label.push_str(&format!(
            "updated {}",
            format_time(item.updated_at.as_deref())
        ));
    }
    label
}

/// `HandoffRow` — `flex w-full min-w-0 flex-col gap-1 rounded-md
/// border px-2 py-1.5 text-left`; selected → `border-primary/50
/// bg-accent/30`, else `border-border/60`.
fn handoff_row(ui: &mut Ui<'_>, item: &ListItemProps, selected: bool, cx: &mut MountCx) {
    let t = cx.tokens;
    let label = handoff_row_label(item);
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
                    // `min-w-0 flex-1 truncate font-mono text-2xs`.
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(ui, &item.id, 11.0, t.foreground, false, true, true);
                    });
                    render_node(
                        ui,
                        &badge_node(handoff_status(&item.status), &item.status),
                        cx,
                        false,
                    );
                    if let Some(strategy) = &item.strategy {
                        styled_text(ui, strategy, 11.0, t.muted_foreground, false, false, false);
                    }
                    if let Some(rel) = &item.relationship {
                        let chip = if is_lineage_kind(&rel.kind) {
                            rel.kind.clone()
                        } else {
                            format!("lineage:{}", rel.kind)
                        };
                        render_node(
                            ui,
                            &outline_badge_node(&chip, Some(&format!("parent: {}", rel.parent_id))),
                            cx,
                            false,
                        );
                    }
                    if item.child_count > 0 {
                        styled_text(
                            ui,
                            &format!(
                                "{} child{}",
                                item.child_count,
                                if item.child_count == 1 { "" } else { "ren" }
                            ),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    }
                    if let Some(node) = transfer_check_badge(&item.transfer_check) {
                        render_node(ui, &node, cx, false);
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
                        &format!("created {}", format_time(item.created_at.as_deref())),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                    if let Some(pane) = item.transfer.as_ref().and_then(|tr| tr.pane_id.as_deref())
                    {
                        styled_text(
                            ui,
                            &format!("src {pane}"),
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            false,
                        );
                    }
                    if let Some(target) = item_target_label(item) {
                        styled_text(
                            ui,
                            &format!("→ {target}"),
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            false,
                        );
                    }
                    styled_text(
                        ui,
                        &format!(
                            "{} ref{}{}",
                            item.ref_count,
                            if item.ref_count == 1 { "" } else { "s" },
                            if item.has_excerpt { " + excerpt" } else { "" }
                        ),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                    if item.updated_at.is_some() && item.updated_at != item.created_at {
                        styled_text(
                            ui,
                            &format!("updated {}", format_time(item.updated_at.as_deref())),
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

/* ------------------------------ status detail -------------------------- */

/// `CheckLine` — `w-20` muted label + state badge + truncated reason.
fn check_line(ui: &mut Ui<'_>, label: &str, check: &CheckProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .children(|ui| {
            ui.column().w(80.0).children(|ui| {
                styled_text(
                    ui,
                    label,
                    11.0,
                    t.muted_foreground.alpha(0.7),
                    false,
                    false,
                    false,
                );
            });
            render_node(
                ui,
                &badge_node(check_status(&check.state), &check.state),
                cx,
                false,
            );
            if let Some(reason) = &check.reason {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, reason, 11.0, t.muted_foreground, false, false, true);
                });
            }
        });
}

/// `TargetCheckDetail` — `CheckLine` + `pl-20` detail row.
fn target_check_detail(ui: &mut Ui<'_>, check: &TargetCheckProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(2.0).children(|ui| {
        check_line(
            ui,
            "target",
            &CheckProps {
                state: check.state.clone(),
                reason: check.reason.clone(),
            },
            cx,
        );
        ui.row()
            .w_fill()
            .flex_wrap()
            .gap_x(12.0)
            .gap_y(2.0)
            .pl(80.0)
            .children(|ui| {
                if let Some(present) = check.pane_present {
                    styled_text(
                        ui,
                        &format!("pane {}", if present { "present" } else { "missing" }),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                }
                if let Some(status) = &check.agent_status {
                    styled_text(
                        ui,
                        &format!("agent: {status}"),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                }
                if let Some(seq) = check.state_change_seq {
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
                if let Some(value) = check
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
            });
    });
}

/// `RefResolutionRow` — badge + mono summary + muted detail.
fn ref_resolution_row(ui: &mut Ui<'_>, resolution: &RefResolutionProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_start()
        .gap(8.0)
        .px(6.0)
        .py(4.0)
        .children(|ui| {
            render_node(
                ui,
                &badge_node(check_status(&resolution.state), &resolution.state),
                cx,
                false,
            );
            ui.column()
                .w(Sizing::FILL)
                .min_w(0.0)
                .gap(2.0)
                .children(|ui| {
                    styled_text(
                        ui,
                        &ref_summary(&resolution.payload_ref),
                        11.0,
                        t.foreground,
                        false,
                        true,
                        true,
                    );
                    if let Some(detail) = &resolution.detail {
                        styled_text(ui, detail, 11.0, t.muted_foreground, false, false, true);
                    }
                });
        });
}

/// `PayloadSection` — heading + ref rows (resolved or raw) + excerpt +
/// requirements.
fn payload_section(
    ui: &mut Ui<'_>,
    record: &RecordProps,
    report: &StatusReportProps,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.column().w_fill().gap(4.0).children(|ui| {
        section_heading(ui, "Payload", cx);
        if record.payload.refs.is_empty() && record.payload.excerpt.is_none() {
            muted_line(ui, "no payload refs or excerpt", 1.0, cx);
        }
        if !record.payload.refs.is_empty() {
            ui.column()
                .w_fill()
                .children(|ui| match &report.payload_resolution {
                    Some(resolutions) => {
                        for resolution in resolutions {
                            ref_resolution_row(ui, resolution, cx);
                        }
                    }
                    None => {
                        for payload_ref in &record.payload.refs {
                            ui.row()
                                .w_fill()
                                .min_w(0.0)
                                .items_center()
                                .gap(8.0)
                                .px(6.0)
                                .py(4.0)
                                .children(|ui| {
                                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                        styled_text(
                                            ui,
                                            &ref_summary(payload_ref),
                                            11.0,
                                            t.foreground,
                                            false,
                                            true,
                                            true,
                                        );
                                    });
                                });
                        }
                    }
                });
        }
        if report.payload_resolution.is_none() {
            muted_line(ui, "ref resolution not requested for this read", 0.7, cx);
        }
        if let Some(missing) = report.missing_refs {
            if missing > 0 {
                styled_text(
                    ui,
                    &format!(
                        "{missing} missing ref{} — owner plugin confirmed absence (never an error)",
                        if missing == 1 { "" } else { "s" }
                    ),
                    11.0,
                    t.warning,
                    false,
                    false,
                    false,
                );
            }
        }
        if let Some(excerpt) = &record.payload.excerpt {
            ui.column()
                .w_fill()
                .gap(2.0)
                .rounded(6.0)
                .border(1.0, t.border.alpha(0.6))
                .px(8.0)
                .py(6.0)
                .children(|ui| {
                    styled_text(ui, &excerpt.text, 11.0, t.foreground, false, false, false);
                    styled_text(
                        ui,
                        &format!(
                            "excerpt{}{}",
                            if excerpt.truncated {
                                " (truncated)"
                            } else {
                                ""
                            },
                            excerpt
                                .source
                                .as_deref()
                                .map(|s| format!(" · source: {s}"))
                                .unwrap_or_default()
                        ),
                        11.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        false,
                    );
                });
        }
        if !record.payload.requirements.is_empty() {
            ui.column().w_fill().gap(2.0).children(|ui| {
                muted_line(ui, "requirements", 0.7, cx);
                for req in &record.payload.requirements {
                    styled_text(
                        ui,
                        &format!("• {req}"),
                        11.0,
                        t.foreground,
                        false,
                        false,
                        false,
                    );
                }
            });
        }
    });
}

/// `ExecutionSection` — `never executed` or the execution record
/// blocks verbatim.
fn execution_section(ui: &mut Ui<'_>, record: &RecordProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(4.0).children(|ui| {
        section_heading(ui, "Execution", cx);
        let Some(exec) = &record.execution else {
            muted_line(ui, "never executed", 1.0, cx);
            return;
        };
        // `flex flex-wrap items-center gap-x-3 gap-y-0.5` — one row.
        ui.row()
            .w_fill()
            .min_w(0.0)
            .items_center()
            .gap(12.0)
            .children(|ui| {
                let mut strategy =
                    format!("strategy {}", exec.strategy_used.as_deref().unwrap_or("—"));
                // The record-strategy parenthetical renders in a nested
                // muted/70 span — approximated inline.
                if let Some(record_strategy) = &record.strategy {
                    if Some(record_strategy) != exec.strategy_used.as_ref() {
                        strategy.push_str(&format!(" (record: {record_strategy})"));
                    }
                }
                styled_text(ui, &strategy, 11.0, t.muted_foreground, false, false, false);
                if let Some(provider) = &exec.provider_kind {
                    styled_text(
                        ui,
                        &format!("provider {provider}"),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                }
                if let Some(decided) = &exec.decided_at {
                    styled_text(
                        ui,
                        &format!("decided {}", format_time(Some(decided))),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                }
            });
        if let Some(decision) = &exec.decision {
            muted_line(ui, decision, 1.0, cx);
        }
        if let Some(target) = &exec.target {
            styled_text(
                ui,
                &format!(
                    "target {}{}{}",
                    target.pane_id.as_deref().unwrap_or("?"),
                    target
                        .workspace_id
                        .as_deref()
                        .map(|w| format!(" ws {w}"))
                        .unwrap_or_default(),
                    if target.created {
                        " (created)"
                    } else {
                        " (reused)"
                    }
                ),
                11.0,
                t.muted_foreground,
                false,
                true,
                false,
            );
        }
        if let Some(agent) = &exec.agent {
            let mut line = format!(
                "agent {} ({})",
                agent.name.as_deref().unwrap_or("?"),
                agent.kind.as_deref().unwrap_or("?")
            );
            if let Some(status) = &agent.agent_status {
                line.push_str(&format!(" · {status}"));
            }
            if let Some(pane) = &agent.pane_id {
                line.push_str(&format!(" · {pane}"));
            }
            styled_text(ui, &line, 11.0, t.muted_foreground, false, false, false);
        }
        if let Some(prompt) = &exec.prompt {
            styled_text(
                ui,
                &format!(
                    "prompt {}{}{}",
                    prompt
                        .chars
                        .map(|c| format!("{c} chars"))
                        .unwrap_or_else(|| "delivered".to_string()),
                    prompt
                        .delivered_at
                        .as_deref()
                        .map(|d| format!(" at {}", format_time(Some(d))))
                        .unwrap_or_default(),
                    if prompt.waited { " · waited" } else { "" }
                ),
                11.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
        }
        if let Some(error) = &exec.error {
            styled_text(
                ui,
                &format!(
                    "failed at {}: {}{}",
                    error.step.as_deref().unwrap_or("?"),
                    error.message.as_deref().unwrap_or("unknown error"),
                    error
                        .at
                        .as_deref()
                        .map(|a| format!(" ({})", format_time(Some(a))))
                        .unwrap_or_default()
                ),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let Some(observed) = &exec.observed {
            styled_text(
                ui,
                &format!(
                    "observed agent_status {}{}{}",
                    observed.agent_status.as_deref().unwrap_or("—"),
                    observed
                        .pane_present
                        .map(|p| format!(" · pane {}", if p { "present" } else { "missing" }))
                        .unwrap_or_default(),
                    observed
                        .checked_at
                        .as_deref()
                        .map(|c| format!(" · {}", format_time(Some(c))))
                        .unwrap_or_default()
                ),
                11.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
        }
        if let Some(remote) = &exec.remote {
            styled_text(
                ui,
                &format!(
                    "remote {}{}{}{}",
                    remote
                        .label
                        .as_deref()
                        .or(remote.machine_id.as_deref())
                        .unwrap_or("?"),
                    remote
                        .target
                        .as_deref()
                        .map(|t2| format!(" ({t2})"))
                        .unwrap_or_default(),
                    remote
                        .session
                        .as_deref()
                        .map(|s| format!(" · session {s}"))
                        .unwrap_or_default(),
                    if !remote.enabled { " · disabled" } else { "" }
                ),
                11.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
        }
        if let Some(worktree) = &exec.worktree {
            styled_text(
                ui,
                &format!(
                    "worktree {}{}",
                    worktree.path.as_deref().unwrap_or("?"),
                    worktree
                        .branch
                        .as_deref()
                        .map(|b| format!(" @ {b}"))
                        .unwrap_or_default()
                ),
                11.0,
                t.muted_foreground,
                false,
                true,
                false,
            );
        }
        if exec.cleaned_up {
            muted_line(ui, "failure cleanup closed the created pane", 1.0, cx);
        }
    });
}

/* --------------------------- record mutations -------------------------- */

/// `mutationIdentityLines` — compact target-identity lines for the
/// confirmation dialog.
fn mutation_identity_lines(record: &RecordProps) -> Vec<String> {
    let mut lines = vec![format!("record {} ({})", record.id, record.status)];
    if let Some(transfer) = &record.transfer {
        let mut parts: Vec<String> = Vec::new();
        if let Some(pane) = &transfer.pane_id {
            parts.push(format!("pane {pane}"));
        }
        if let Some(ws) = &transfer.workspace_id {
            parts.push(format!("ws {ws}"));
        }
        if let Some(host) = &transfer.host {
            parts.push(format!("host {host}"));
        }
        if let Some(session) = &transfer.herdr_session {
            parts.push(format!("session {session}"));
        }
        if !parts.is_empty() {
            lines.push(format!("source: {}", parts.join(" · ")));
        }
        if let Some(provider) = &transfer.provider_kind {
            lines.push(format!("provider {provider}"));
        }
        if let Some(cwd) = &transfer.cwd {
            lines.push(format!("cwd {cwd}"));
        }
        if let Some(value) = transfer
            .agent_session
            .as_ref()
            .and_then(|s| s.value.as_deref())
        {
            lines.push(format!("agent_session {value}"));
        }
    }
    if let Some(rel) = &record.relationship {
        lines.push(format!("lineage {} → parent {}", rel.kind, rel.parent_id));
    }
    lines
}

/// Closed `Select` for the mutation form — `SelectTrigger` is `w-full`
/// inside a half-width grid cell; the fixture viewport is fixed so the
/// cell width is deterministic (~half of the `max-w-lg` dialog panel).
fn form_select(value_label: &str) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": value_label }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            // `className="w-full"` → fill the grid cell. The Web
            // `SelectTrigger` wrapper drops `aria-label`, so the
            // accessible name falls back to the raw value.
            json!({ "fill": true }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(value_label)],
            )],
        )],
    )
}

/// `Input size="sm"` (mono optional) with empty value + placeholder —
/// the dialog's `useState("")` defaults.
fn form_input(placeholder: &str, mono: bool) -> Node {
    let mut props = json!({ "size": "sm", "placeholder": placeholder, "value": "" });
    if mono {
        props["font"] = json!("mono");
    }
    component(UI_INPUT, "Input", props, vec![])
}

/// `<label class="flex flex-col gap-1 text-2xs text-muted-foreground">`
/// cell — label text + control.
fn form_field(ui: &mut Ui<'_>, label: &str, control: &Node, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
        styled_text(ui, label, 11.0, t.muted_foreground, false, false, false);
        render_node(ui, control, cx, false);
    });
}

/// `HandoffMutationDialog` — the `Dialog open` node tree. The body is
/// a registered `MutationDialogBody` component so the shared
/// `ui.dialog` chrome (backdrop + centered `max-w-lg` panel + header/
/// footer) renders exactly like the Web leg; the form fields inside
/// are the React `useState` defaults (`targetMode="auto"`,
/// `strategy="inherit"`, empty inputs, switches off, no result block).
fn mutation_dialog_node(
    action: &str,
    record: &RecordProps,
    transfer_check: &CheckProps,
    cap: Option<&CapProps>,
) -> Option<Node> {
    let (title, confirm, desc) = mutation_lookup(action)?;
    let body_props = json!({
        "action": action,
        "record": record,
        "transferCheck": transfer_check,
        "cap": cap,
    });
    Some(component(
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
                        component(UI_DIALOG, "DialogTitle", json!({}), vec![text_node(title)]),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(desc)],
                        ),
                    ],
                ),
                component(
                    UI_DIALOG,
                    "DialogPanel",
                    json!({}),
                    vec![component(
                        SURFACE_TSX,
                        "MutationDialogBody",
                        body_props,
                        vec![],
                    )],
                ),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    vec![
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": false }),
                            vec![text_node("Cancel")],
                        ),
                        component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "disabled": false }),
                            vec![text_node(confirm)],
                        ),
                    ],
                ),
            ],
        )],
    ))
}

/// Props for the registered `MutationDialogBody` component — the
/// dialog's domain inputs serialized back to JSON (camelCase envelope,
/// snake_case domain fields).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MutationDialogBodyProps {
    action: String,
    record: RecordProps,
    transfer_check: CheckProps,
    cap: Option<CapProps>,
}

/// `MutationDialogBody` render entry — `DialogPanel` child rendering
/// the `flex flex-col gap-3` form body.
pub fn render_mutation_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: MutationDialogBodyProps = serde_json::from_value(props.clone()).unwrap_or_default();
    mutation_dialog_body(
        ui,
        &parsed.action,
        &parsed.record,
        &parsed.transfer_check,
        parsed.cap.as_ref(),
        cx,
    );
}

/// DialogPanel body — `flex flex-col gap-3`: identity box, execute
/// flags grid, remote/strategy/task/link/wait fields, switches, and
/// the stale-source warning. `error`/`result` stay null at defaults.
fn mutation_dialog_body(
    ui: &mut Ui<'_>,
    action: &str,
    record: &RecordProps,
    transfer_check: &CheckProps,
    cap: Option<&CapProps>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let is_execute = action == "execute";
    let is_delegate = action == "delegate";
    let shows_execute_flags = is_execute || is_delegate;
    let remote_supported = is_execute
        && cap
            .and_then(|c| c.execution.as_deref())
            .map(|e| e.contains("remote"))
            .unwrap_or(false);

    // `flex flex-col gap-3` (12px).
    ui.column().w_fill().gap(12.0).children(|ui| {
        // Identity box — `rounded-md border border-border/60 px-2
        // py-1.5` + `flex flex-col gap-0.5` lines. `remoteTarget` is
        // "" and `targetMode` is "auto" at defaults → no extra lines.
        ui.column()
            .w_fill()
            .gap(2.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .px(8.0)
            .py(6.0)
            .children(|ui| {
                for line in mutation_identity_lines(record) {
                    styled_text(ui, &line, 11.0, t.muted_foreground, false, false, false);
                }
            });

        if shows_execute_flags {
            // `grid grid-cols-1 gap-2 sm:grid-cols-2` — auto mode:
            // Target surface, Provider hint, Model, Wait ms (the
            // pane/workspace/worktree inputs stay hidden).
            ui.grid_cols(2).w_fill().gap(8.0).children(|ui| {
                form_field(
                    ui,
                    "Target surface",
                    &form_select("auto"),
                    cx,
                );
                form_field(
                    ui,
                    "Provider hint (optional)",
                    &form_input(
                        &record
                            .target
                            .as_ref()
                            .and_then(|tg| tg.provider_hint.clone())
                            .unwrap_or_else(|| "e.g. claude".to_string()),
                        false,
                    ),
                    cx,
                );
                form_field(
                    ui,
                    "Model (optional)",
                    &form_input("provider model flag value", false),
                    cx,
                );
                form_field(
                    ui,
                    "Wait for agent ms (optional)",
                    &form_input("e.g. 30000", true),
                    cx,
                );
            });
        }

        if is_execute && remote_supported {
            // Remote machine — full-width field.
            ui.column().w_fill().gap(4.0).children(|ui| {
                styled_text(
                    ui,
                    "Remote machine (optional — saved herdr machine label or id on this host)",
                    11.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
                render_node(ui, &form_input("e.g. lab-box", true), cx, false);
            });
        }

        if is_delegate {
            // Strategy grid — single cell.
            ui.grid_cols(2).w_fill().gap(8.0).children(|ui| {
                form_field(
                    ui,
                    "Strategy",
                    &form_select("inherit"),
                    cx,
                );
            });
        }

        if is_delegate || action == "merge-back" {
            ui.column().w_fill().gap(4.0).children(|ui| {
                styled_text(
                    ui,
                    if is_delegate {
                        "Task / note for the child (optional)"
                    } else {
                        "Result summary for the parent (optional)"
                    },
                    11.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
                render_node(
                    ui,
                    &form_input(
                        if is_delegate {
                            "bounded task description — becomes the payload excerpt"
                        } else {
                            "what the child accomplished — delivered to the delegating agent"
                        },
                        false,
                    ),
                    cx,
                    false,
                );
            });
            ui.column().w_fill().gap(4.0).children(|ui| {
                styled_text(ui, "Link note (optional)", 11.0, t.muted_foreground, false, false, false);
                render_node(ui, &form_input("annotates the lineage link", false), cx, false);
            });
        }

        if action == "merge-back" {
            ui.column().w_fill().gap(4.0).children(|ui| {
                styled_text(ui, "Wait for agent ms (optional)", 11.0, t.muted_foreground, false, false, false);
                render_node(ui, &form_input("e.g. 30000", true), cx, false);
            });
        }

        // `flex flex-col gap-2` of switch rows.
        ui.column().w_fill().gap(8.0).children(|ui| {
            if shows_execute_flags {
                ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                    render_node(
                        ui,
                        &component(
                            UI_SWITCH,
                            "Switch",
                            json!({
                                "size": "sm",
                                "checked": false,
                                "aria-label": "Clean up created surface on failure",
                            }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                    styled_text(
                        ui,
                        "Clean up the created surface on failure — only panes the plugin created are closed; reused panes are never closed",
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                });
            }
            if !is_execute {
                ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                    render_node(
                        ui,
                        &component(
                            UI_SWITCH,
                            "Switch",
                            json!({
                                "size": "sm",
                                "checked": false,
                                "aria-label": "Record intent only",
                            }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                    styled_text(
                        ui,
                        "Record intent only — skip the execute/delivery pipeline",
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                });
            }
        });

        // `transferCheck.state !== "ok"` warning — waitMs "" keeps
        // waitValid; formValid → confirm enabled, no error/result.
        if shows_execute_flags && transfer_check.state != "ok" {
            let mut line = format!("source check: {}", transfer_check.state);
            if let Some(reason) = &transfer_check.reason {
                line.push_str(&format!(" ({reason})"));
            }
            line.push_str(" — the plugin will refuse until the source pane/agent generation matches");
            styled_text(ui, &line, 11.0, t.warning, false, false, false);
        }
    });
}

/// `HandoffActionsView` — `flex flex-col gap-1` of capability-gated
/// secondary buttons + the lifted mutation dialog.
fn handoff_actions(
    ui: &mut Ui<'_>,
    record: &RecordProps,
    transfer_check: &CheckProps,
    cap: Option<&CapProps>,
    action: Option<&str>,
    cx: &mut MountCx,
) {
    let can_execute = supports_mutation(cap, "execute")
        && (record.status == "pending" || record.status == "ready");
    let can_delegate = supports_mutation(cap, "delegate");
    let can_merge_back = supports_mutation(cap, "merge-back") && record.relationship.is_some();

    if !can_execute && !can_delegate && !can_merge_back && action.is_none() {
        return;
    }

    ui.column().w_fill().gap(4.0).children(|ui| {
        // `flex flex-wrap items-center gap-1`.
        ui.row()
            .w_fill()
            .flex_wrap()
            .items_center()
            .gap(4.0)
            .children(|ui| {
                if can_execute {
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "xs", "variant": "secondary" }),
                            vec![glyph_node("play", 14.0), text_node("Execute")],
                        ),
                        cx,
                        false,
                    );
                }
                if can_delegate {
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "xs", "variant": "secondary" }),
                            vec![glyph_node("git-fork", 14.0), text_node("Delegate")],
                        ),
                        cx,
                        false,
                    );
                }
                if can_merge_back {
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "xs", "variant": "secondary" }),
                            vec![glyph_node("merge", 14.0), text_node("Merge back")],
                        ),
                        cx,
                        false,
                    );
                }
            });
        if let Some(action) = action {
            if let Some(node) = mutation_dialog_node(action, record, transfer_check, cap) {
                render_node(ui, &node, cx, false);
            }
        }
    });
}

/// `HandoffDetailView` — loading/error/report branches + the record
/// card sections.
fn handoff_detail(
    ui: &mut Ui<'_>,
    handoff_id: &str,
    detail: Option<&DetailProps>,
    cap: Option<&CapProps>,
    mutation_action: Option<&str>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let loading = detail.map(|d| d.loading).unwrap_or(true);
    let error = detail.and_then(|d| d.error.as_deref());
    let report = detail.and_then(|d| d.report.as_ref());

    if loading && report.is_none() {
        styled_text(
            ui,
            &format!("loading status for {handoff_id}… (resolves payload refs via owner plugins)"),
            11.0,
            t.muted_foreground,
            false,
            false,
            false,
        );
        return;
    }
    if let Some(error) = error {
        styled_text(
            ui,
            &format!("status failed: {error}"),
            11.0,
            t.destructive,
            false,
            false,
            false,
        );
        return;
    }
    let Some(report) = report else {
        return;
    };
    let record = &report.handoff;
    let transfer = record.transfer.as_ref();

    // `flex flex-col gap-3 rounded-md border border-border/60 px-2
    // py-1.5`.
    ui.column()
        .w_fill()
        .gap(12.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .px(8.0)
        .py(6.0)
        .children(|ui| {
            // Header row — id + status + strategy.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .children(|ui| {
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(ui, &record.id, 11.0, t.foreground, false, true, true);
                    });
                    render_node(
                        ui,
                        &badge_node(handoff_status(&record.status), &record.status),
                        cx,
                        false,
                    );
                    if let Some(strategy) = &record.strategy {
                        styled_text(ui, strategy, 11.0, t.muted_foreground, false, false, false);
                    }
                });
            // `flex flex-wrap gap-x-3 gap-y-0.5` — one row.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(12.0)
                .children(|ui| {
                    styled_text(
                        ui,
                        &format!("created {}", format_time(record.created_at.as_deref())),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                    styled_text(
                        ui,
                        &format!("updated {}", format_time(record.updated_at.as_deref())),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                });

            handoff_actions(ui, record, &report.transfer_check, cap, mutation_action, cx);

            if let Some(transfer) = transfer {
                ui.column().w_fill().gap(2.0).children(|ui| {
                    section_heading(ui, "Source", cx);
                    // `flex flex-wrap gap-x-3 gap-y-0.5` — one row.
                    ui.row()
                        .w_fill()
                        .min_w(0.0)
                        .items_center()
                        .gap(12.0)
                        .children(|ui| {
                            if let Some(pane) = &transfer.pane_id {
                                styled_text(
                                    ui,
                                    &format!("pane {pane}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    true,
                                    false,
                                );
                            }
                            if let Some(ws) = &transfer.workspace_id {
                                styled_text(
                                    ui,
                                    &format!("ws {ws}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    true,
                                    false,
                                );
                            }
                            if let Some(host) = &transfer.host {
                                styled_text(
                                    ui,
                                    &format!("host {host}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    false,
                                    false,
                                );
                            }
                            if let Some(session) = &transfer.herdr_session {
                                styled_text(
                                    ui,
                                    &format!("session {session}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    false,
                                    false,
                                );
                            }
                            if let Some(provider) = &transfer.provider_kind {
                                styled_text(
                                    ui,
                                    &format!("provider {provider}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    false,
                                    false,
                                );
                            }
                            if let Some(cwd) = &transfer.cwd {
                                styled_text(ui, cwd, 11.0, t.muted_foreground, false, true, false);
                            }
                        });
                    if let Some(value) = transfer
                        .agent_session
                        .as_ref()
                        .and_then(|s| s.value.as_deref())
                    {
                        styled_text(
                            ui,
                            &format!(
                                "agent_session {value}{}",
                                transfer
                                    .state_change_seq
                                    .map(|seq| format!(" · seq {seq}"))
                                    .unwrap_or_default()
                            ),
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            false,
                        );
                    }
                });
            }

            if let Some(target) = &record.target {
                ui.column().w_fill().gap(2.0).children(|ui| {
                    section_heading(ui, "Target intent", cx);
                    ui.row()
                        .w_fill()
                        .min_w(0.0)
                        .items_center()
                        .gap(12.0)
                        .children(|ui| {
                            if let Some(pane) = &target.pane_id {
                                styled_text(
                                    ui,
                                    &format!("pane {pane}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    true,
                                    false,
                                );
                            }
                            if let Some(ws) = &target.workspace_id {
                                styled_text(
                                    ui,
                                    &format!("ws {ws}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    true,
                                    false,
                                );
                            }
                            if let Some(hint) = &target.provider_hint {
                                styled_text(
                                    ui,
                                    &format!("hint {hint}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    false,
                                    false,
                                );
                            }
                            if let Some(note) = &target.note {
                                styled_text(
                                    ui,
                                    note,
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    false,
                                    false,
                                );
                            }
                        });
                });
            }

            if let Some(rel) = &record.relationship {
                ui.column().w_fill().gap(2.0).children(|ui| {
                    section_heading(ui, "Lineage", cx);
                    // `{kind} · parent <button class="font-mono
                    // text-primary">{parent_id}</button>{` — ${note}`}`
                    // — inline link inside the muted paragraph.
                    ui.row()
                        .w_fill()
                        .min_w(0.0)
                        .items_center()
                        .gap(0.0)
                        .children(|ui| {
                            styled_text(
                                ui,
                                &format!("{} · parent ", rel.kind),
                                11.0,
                                t.muted_foreground,
                                false,
                                false,
                                false,
                            );
                            inline_button(ui, cx, &rel.parent_id, |ui, _cx| {
                                styled_text(
                                    ui,
                                    &rel.parent_id,
                                    11.0,
                                    t.primary,
                                    false,
                                    true,
                                    false,
                                );
                            });
                            if let Some(note) = &rel.note {
                                styled_text(
                                    ui,
                                    &format!(" — {note}"),
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    false,
                                    false,
                                );
                            }
                        });
                    if let Some(lineage) = &report.lineage {
                        if !lineage.children.is_empty() {
                            ui.column().w_fill().pl(8.0).gap(2.0).children(|ui| {
                                for child in &lineage.children {
                                    let child_label = format!(
                                        "{}{}{}",
                                        child.id,
                                        child
                                            .kind
                                            .as_deref()
                                            .map(|k| k.to_string())
                                            .unwrap_or_default(),
                                        child
                                            .status
                                            .as_deref()
                                            .map(|s| s.to_string())
                                            .unwrap_or_default()
                                    );
                                    row_button(ui, cx, &child_label, |ui, cx| {
                                        ui.row()
                                            .w_fill()
                                            .min_w(0.0)
                                            .items_center()
                                            .gap(8.0)
                                            .children(|ui| {
                                                ui.column().w(Sizing::FILL).min_w(0.0).children(
                                                    |ui| {
                                                        styled_text(
                                                            ui,
                                                            &child.id,
                                                            11.0,
                                                            t.foreground,
                                                            false,
                                                            true,
                                                            true,
                                                        );
                                                    },
                                                );
                                                if let Some(kind) = &child.kind {
                                                    styled_text(
                                                        ui,
                                                        kind,
                                                        11.0,
                                                        t.muted_foreground.alpha(0.7),
                                                        false,
                                                        false,
                                                        false,
                                                    );
                                                }
                                                if let Some(status) = &child.status {
                                                    render_node(
                                                        ui,
                                                        &badge_node(handoff_status(status), status),
                                                        cx,
                                                        false,
                                                    );
                                                }
                                            });
                                    });
                                }
                            });
                        }
                        if lineage.parent_missing {
                            styled_text(
                                ui,
                                "linked parent record is missing",
                                11.0,
                                t.warning,
                                false,
                                false,
                                false,
                            );
                        }
                    }
                });
            }

            ui.column().w_fill().gap(2.0).children(|ui| {
                section_heading(ui, "Checks", cx);
                check_line(ui, "transfer", &report.transfer_check, cx);
                if let Some(target_check) = &report.target_check {
                    target_check_detail(ui, target_check, cx);
                }
                if let Some(remote_check) = &report.remote_check {
                    ui.row()
                        .w_fill()
                        .min_w(0.0)
                        .items_center()
                        .gap(8.0)
                        .children(|ui| {
                            ui.column().w(80.0).children(|ui| {
                                styled_text(
                                    ui,
                                    "remote",
                                    11.0,
                                    t.muted_foreground.alpha(0.7),
                                    false,
                                    false,
                                    false,
                                );
                            });
                            render_node(
                                ui,
                                &badge_node(check_status(&remote_check.state), &remote_check.state),
                                cx,
                                false,
                            );
                            // `[label ?? machine_id, target, session X,
                            // reason, note].filter(nonempty).join(" · ")`.
                            let mut parts: Vec<String> = Vec::new();
                            if let Some(first) = remote_check
                                .label
                                .as_deref()
                                .or(remote_check.machine_id.as_deref())
                            {
                                parts.push(first.to_string());
                            }
                            if let Some(target) = &remote_check.target {
                                if !target.is_empty() {
                                    parts.push(target.clone());
                                }
                            }
                            if let Some(session) = &remote_check.session {
                                parts.push(format!("session {session}"));
                            }
                            if let Some(reason) = &remote_check.reason {
                                if !reason.is_empty() {
                                    parts.push(reason.clone());
                                }
                            }
                            if let Some(note) = &remote_check.note {
                                if !note.is_empty() {
                                    parts.push(note.clone());
                                }
                            }
                            let line = parts.join(" · ");
                            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                styled_text(
                                    ui,
                                    &line,
                                    11.0,
                                    t.muted_foreground,
                                    false,
                                    false,
                                    true,
                                );
                            });
                        });
                }
            });

            payload_section(ui, record, report, cx);
            execution_section(ui, record, cx);

            styled_text(
                ui,
                &format!(
                    "status fetched {}{} · read with --no-reconcile (no state writes)",
                    format_time(report.generated_at.as_deref()),
                    report
                        .state_file
                        .as_deref()
                        .map(|f| format!(" · {f}"))
                        .unwrap_or_default()
                ),
                11.0,
                t.muted_foreground.alpha(0.7),
                false,
                false,
                false,
            );
        });
}

/* ------------------------------ resume-info ---------------------------- */

/// `ResumeInfoView` — `flex flex-col gap-1.5` section with the
/// Load/Hide toggle and the provider table when open.
fn resume_info(ui: &mut Ui<'_>, resume: &ResumeProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        // `flex items-center justify-between gap-2`.
        ui.row().w_fill().items_center().justify_between().gap(8.0).children(|ui| {
            section_heading_fit(ui, "Provider resume capability", cx);
            render_node(
                ui,
                &component(
                    UI_BUTTON,
                    "Button",
                    json!({
                        "size": "xs",
                        "variant": "ghost",
                        "disabled": resume.loading,
                        "aria-label": if resume.open { "Hide resume info" } else { "Show resume info" },
                    }),
                    vec![
                        glyph_node("refresh-cw", 14.0),
                        text_node(if resume.open { "Hide" } else { "Load" }),
                    ],
                ),
                cx,
                false,
            );
        });
        if !resume.open {
            return;
        }
        if resume.loading && resume.report.is_none() {
            muted_line(ui, "loading resume info…", 1.0, cx);
            return;
        }
        if let Some(error) = &resume.error {
            styled_text(
                ui,
                &format!("resume-info failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
            return;
        }
        let Some(report) = &resume.report else {
            return;
        };
        if report.providers.is_empty() {
            muted_line(ui, "no providers in the resume table", 1.0, cx);
        } else {
            ui.column().w_fill().gap(4.0).children(|ui| {
                for provider in &report.providers {
                    // `rounded-md border border-border/60 px-2 py-1.5`
                    // `flex flex-col gap-0.5`.
                    ui.column()
                        .w_fill()
                        .gap(2.0)
                        .rounded(6.0)
                        .border(1.0, t.border.alpha(0.6))
                        .px(8.0)
                        .py(6.0)
                        .children(|ui| {
                            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                                styled_text(ui, &provider.kind, 11.0, t.muted_foreground, false, false, false);
                                render_node(
                                    ui,
                                    &badge_node(resume_status(&provider.native_resume), &provider.native_resume),
                                    cx,
                                    false,
                                );
                                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                    if let Some(source) = &provider.session_id_source {
                                        styled_text(
                                            ui,
                                            &format!("id: {source}"),
                                            11.0,
                                            t.muted_foreground,
                                            false,
                                            false,
                                            true,
                                        );
                                    }
                                });
                            });
                            // `flex flex-wrap gap-x-3 gap-y-0.5` — one row.
                            ui.row().w_fill().min_w(0.0).items_center().gap(12.0).children(|ui| {
                                if let Some(template) = &provider.resume_args_template {
                                    styled_text(
                                        ui,
                                        &format!("resume {}", template.join(" ")),
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        true,
                                        false,
                                    );
                                }
                                if let Some(flag) = &provider.model_flag {
                                    styled_text(
                                        ui,
                                        &format!("model flag {flag}"),
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        false,
                                        false,
                                    );
                                }
                            });
                            if let Some(notes) = &provider.notes {
                                styled_text(ui, notes, 11.0, t.muted_foreground.alpha(0.7), false, false, false);
                            }
                        });
                }
            });
        }
        if !report.notes.is_empty() {
            ui.column().w_fill().gap(2.0).children(|ui| {
                for note in &report.notes {
                    styled_text(ui, note, 11.0, t.muted_foreground.alpha(0.7), false, false, false);
                }
            });
        }
        muted_line(
            ui,
            "native_resume=supported means the provider CLI documents session resume; unknown/unsupported fall back to portable_context — resume is never guessed",
            0.7,
            cx,
        );
    });
}

/* --------------------------------- view -------------------------------- */

/// `HandoffsSurfaceView` — `flex h-full min-h-0 flex-col` >
/// `DialogPanel` > padded content column (`p-6 space-y-4` equivalent:
/// header row, notes, records section, detail section, resume-info).
fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let state = &props.state;
    let status_filter = props.status_filter.as_deref().unwrap_or("all");
    let filtering = status_filter != "all";

    // `list = filtered?.report ?? state.list`.
    let list = props
        .filtered
        .as_ref()
        .and_then(|f| f.report.as_ref())
        .or(state.list.as_ref());
    let list_loading = props.filtered.as_ref().map(|f| f.loading).unwrap_or(false);
    let list_error = props
        .filtered
        .as_ref()
        .and_then(|f| f.error.as_deref())
        .or(state.list_error.as_deref());

    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(24.0).gap(16.0).children(|ui| {
            // Header row — `flex items-start justify-between gap-2`:
            // description paragraph + Refresh ghost-xs button.
            ui.row().w_fill().items_start().justify_between().gap(8.0).children(|ui| {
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
                            "aria-label": "Refresh handoffs",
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

            // `<p className="py-4 text-center text-xs
            // text-muted-foreground">` — 16px vertical padding, centered.
            let status_line = |ui: &mut Ui<'_>, s: &str| {
                ui.column()
                    .w_fill()
                    .py(16.0)
                    .items_center()
                    .children(|ui| {
                        styled_text(
                            ui,
                            s,
                            12.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    });
            };
            match &state.status {
                MachineStatusProps::Loading => {
                    status_line(ui, "loading handoffs…");
                }
                MachineStatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    if state.list.is_some() {
                        line.push_str(" (showing last known records)");
                    }
                    status_line(ui, &line);
                }
                _ => {}
            }

            if let Some(cap) = &props.cap {
                styled_text(
                    ui,
                    &format!(
                        "contract {} v{}{}",
                        cap.contract,
                        cap.version,
                        cap.execution
                            .as_deref()
                            .map(|e| format!(" · execution: {e}"))
                            .unwrap_or_default()
                    ),
                    11.0,
                    t.muted_foreground.alpha(0.7),
                    false,
                    false,
                    false,
                );
            }

            if matches!(state.status, MachineStatusProps::Ready { .. }) || state.list.is_some() {
                // `flex flex-col gap-4`.
                ui.column().w_fill().gap(16.0).children(|ui| {
                    // Records section — `flex flex-col gap-1.5`.
                    ui.column().w_fill().gap(6.0).children(|ui| {
                        // `flex items-center justify-between gap-2`:
                        // Records heading + status-filter Select.
                        ui.row().w_fill().items_center().justify_between().gap(8.0).children(|ui| {
                            section_heading_fit(ui, "Records", cx);
                            // Web `SelectValue` renders the raw value
                            // (`all`/`ready`/…); `SelectTrigger`
                            // drops `aria-label`, so the accessible
                            // name falls back to that same value.
                            render_node(
                                ui,
                                &component(
                                    UI_SELECT,
                                    "Select",
                                    json!({ "value": status_filter }),
                                    vec![component(
                                        UI_SELECT,
                                        "SelectTrigger",
                                        json!({ "width": 128.0 }),
                                        vec![component(
                                            UI_SELECT,
                                            "SelectValue",
                                            json!({}),
                                            vec![text_node(status_filter)],
                                        )],
                                    )],
                                ),
                                cx,
                                false,
                            );
                        });

                        if let Some(error) = list_error {
                            styled_text(
                                ui,
                                &format!("list failed: {error}"),
                                11.0,
                                t.destructive,
                                false,
                                false,
                                false,
                            );
                        }
                        if list_loading {
                            muted_line(ui, "loading records…", 1.0, cx);
                        }

                        if let Some(list) = list {
                            if !list_loading {
                                if list.truncated {
                                    styled_text(
                                        ui,
                                        &format!(
                                            "registry truncated — showing {} of {} records",
                                            list.count, list.total
                                        ),
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        false,
                                        false,
                                    );
                                }
                                if list.items.is_empty() {
                                    styled_text(
                                        ui,
                                        &if filtering {
                                            format!("no {status_filter} handoff records")
                                        } else {
                                            "no handoff records — agents create them via the rebuildup.handoff CLI or MCP tools".to_string()
                                        },
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        false,
                                        false,
                                    );
                                } else {
                                    // `flex flex-col gap-1`.
                                    ui.column().w_fill().gap(4.0).children(|ui| {
                                        for item in &list.items {
                                            handoff_row(
                                                ui,
                                                item,
                                                props.selected_id.as_deref() == Some(item.id.as_str()),
                                                cx,
                                            );
                                        }
                                    });
                                }
                                styled_text(
                                    ui,
                                    &format!(
                                        "{} record{} total{}",
                                        list.total,
                                        if list.total == 1 { "" } else { "s" },
                                        list.generated_at
                                            .as_deref()
                                            .map(|g| format!(" · listed {}", format_time(Some(g))))
                                            .unwrap_or_default()
                                    ),
                                    11.0,
                                    t.muted_foreground.alpha(0.7),
                                    false,
                                    false,
                                    false,
                                );
                            }
                        }
                    });

                    // Record detail section — only when a record is
                    // selected AND status is ready.
                    if props.selected_id.is_some()
                        && matches!(state.status, MachineStatusProps::Ready { .. })
                    {
                        ui.column().w_fill().gap(6.0).children(|ui| {
                            section_heading(ui, "Record detail", cx);
                            handoff_detail(
                                ui,
                                props.selected_id.as_deref().unwrap_or(""),
                                props.detail.as_ref(),
                                props.cap.as_ref(),
                                props.mutation_action.as_deref(),
                                cx,
                            );
                        });
                    }

                    // Resume-info — only when status is ready.
                    if matches!(state.status, MachineStatusProps::Ready { .. }) {
                        resume_info(ui, &props.resume, cx);
                    }
                });
            }
        });
    });
}

/* ------------------------------ fixture -------------------------------- */

/// `HandoffsSurfaceFixture` — the story entry point. Every data slot
/// is prop-driven; selection/filter/dialog state arrives pre-seeded
/// (the fixture's local toggles are React state — not reproducible in
/// the evidence legs, so stories pin the state they need).
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
}

/// `HandoffsGlyph` — lucide-class icon for fixture internals.
/// Approximations: `play`→`Play`, `git-fork`→`GitBranch`,
/// `merge`→`GitBranch`, `refresh-cw`→`Refresh`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "play" => IconName::Play,
        "git-fork" | "merge" => IconName::GitBranch,
        "refresh-cw" => IconName::Refresh,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
