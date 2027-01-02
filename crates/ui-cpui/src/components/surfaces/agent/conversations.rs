//! CPUI port of `ConversationsSurfaceView` in
//! `src/components/plugins/agents/ConversationsSurface.tsx` (issue #939,
//! `conversations.surface`), driven by the `ConversationsSurfaceFixture`
//! story fixture.
//!
//! The real surface needs the conversations store + `plugin_call`
//! bridge, so the fixture takes the resolved `ConversationsMachineState`,
//! the capability probe (`cap`), the search panel state, session/event
//! expansion sets and the lazy history/show slots as props. This module
//! mirrors the view's JSX:
//!
//! - `DialogPanel` (`space-y-4 p-6`) → padded column, 24px padding /
//!   16px gaps; `SurfacePanelHeader` via the shared `surfaceLayout`
//!   port with the index (`DatabaseIcon`, `icon-xs` ghost,
//!   `aria-label="Index now"`, gated on `index`/`refresh` allowlist ∩
//!   `mutationCommands` ∩ `commands`) and refresh (`RefreshIcon`,
//!   `aria-label="Refresh conversations"`) actions.
//! - `SearchPanel`: `border-b` strip — `ui.input` `size="sm"`
//!   `type="search"` + submit `Button` (`secondary` while loading or
//!   the query is blank, `default` otherwise), `search failed:` note,
//!   result rows, `Load more` ghost-xs and the `restarted sessions`
//!   note.
//! - loading: `SurfaceLoadingRows "Loading conversations…"`;
//!   unavailable: `SurfaceNote` reason label + detail +
//!   "(showing last known sessions)"; ready+empty:
//!   `SurfaceEmpty "No indexed sessions"`.
//! - session rows: `rounded-md border-border/60` card — disclosure
//!   `<button>` (`aria-expanded`, chevron `size-3` rotated -90° when
//!   collapsed → `ChevronRight` approximation, `MessagesSquareIcon`
//!   `size-3.5` → `IconName::MessageSquare`), provider `text-2xs` +
//!   `session_id` `text-sm font-medium`, cwd/`N events`/`last …`/pane
//!   `text-2xs` muted line, stale/status/transcript StatusBadges.
//! - expanded → `SessionHistoryView`: loading rows / `history failed:`
//!   / `no event log on disk` / `no events` / event rows (type,
//!   `t<turn>`, sidechain/error badges, time, summary, model) with
//!   `show`-gated disclosure rows expanding into `ShowDetailView`
//!   (`Resolving …`, `show failed:`, `show <ref> → <kind> · N matches
//!   across M sessions` verbatim), `load failed:` note, `Load more`
//!   row + `N events loaded`, `page notes:` malformed/duplicates line.
//!
//! `formatTime` fixtures keep timestamps null → `—` (the Web
//! `toLocaleString` has no CPUI analogue; the ISO-slice fallback is a
//! recorded diff, #940). `flex-wrap`, tooltips (stale `title`, index
//! `title`), `animate-pulse`/`animate-spin`, `tracking-wide`, the
//! search `type="search"` webkit pseudo-styles and all
//! store/fetch/`plugin_call` wiring are #940 application scope. lucide
//! svgs map to `IconName` approximations (`MessagesSquare`→
//! `MessageSquare`, `Database`→`Server`, `Search`→`Search`,
//! `ChevronDown`→`ChevronDown`/`ChevronRight`).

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
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";
const LAYOUT: &str = "src/components/plugins/surfaceLayout.tsx";
const SURFACE_TSX: &str = "src/components/plugins/agents/ConversationsSurface.tsx";

const DESC: &str = "Indexed provider transcripts (claude/codex/opencode) from the rebuildup.conversations plugin. Reads go through plugin_call; Index now rescans transcripts on the host and can take a while — it writes only plugin state.";

const UNAVAILABLE_LABELS: &[(&str, &str)] = &[
    ("not_installed", "conversations plugin not installed"),
    ("disabled", "conversations plugin disabled"),
    ("incompatible", "conversations contract incompatible"),
    ("unreachable", "conversations host unreachable"),
    ("error", "conversations unavailable"),
];

/// `CONVERSATIONS_MUTATION_COMMANDS` — the v1 allowlist (`index` is
/// what the surface sends; `refresh` is its alias).
const MUTATION_COMMANDS: &[&str] = &["index", "refresh"];

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    state: StateProps,
    /// `cap`: absent or `null` both deserialize to `None` — the Web
    /// `undefined`/`null` legs render identically (no index button,
    /// static event rows).
    cap: Option<CapProps>,
    refreshing: bool,
    index_busy: bool,
    search: SearchProps,
    expanded_sessions: Vec<String>,
    history_by_session: HashMap<String, HistoryViewProps>,
    expanded_events: Vec<String>,
    show_by_event: HashMap<String, ShowViewProps>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CapProps {
    commands: Vec<String>,
    mutation_commands: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StateProps {
    status: StatusProps,
    sessions: Vec<SessionProps>,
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
struct SessionProps {
    key: String,
    provider: String,
    session_id: String,
    cwd: Option<String>,
    /// `ok | missing | error` upstream; kept as an open string.
    status: String,
    error: Option<String>,
    stale: bool,
    stale_reason: Option<String>,
    event_count: Option<u64>,
    last_event_at: Option<String>,
    transcript_present: Option<bool>,
    identity: Option<PaneBindingProps>,
    live: Option<PaneBindingProps>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PaneBindingProps {
    pane_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct EventProps {
    event_id: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    turn_index: Option<i64>,
    model: Option<String>,
    text: Option<String>,
    text_truncated: bool,
    tool_use_id: Option<String>,
    tool_name: Option<String>,
    is_error: Option<bool>,
    subtype: Option<String>,
    sidechain: bool,
}

/// `ConversationsHistoryView` — resolved slot; unknown/absent status
/// reads as loading (the Web `undefined` slot).
#[derive(Debug, Default, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum HistoryViewProps {
    #[default]
    Loading,
    Failed {
        error: String,
    },
    #[serde(rename_all = "camelCase")]
    Ready {
        events: Vec<EventProps>,
        events_present: Option<bool>,
        has_more: bool,
        next_cursor: Option<String>,
        loading_more: bool,
        malformed_lines: u64,
        duplicates_skipped: u64,
        load_error: Option<String>,
    },
    /// Unknown status reads as loading — the Web `undefined` slot.
    #[serde(other)]
    Other,
}

/// `ConversationsShowView` — resolved `show` slot.
#[derive(Debug, Default, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum ShowViewProps {
    #[default]
    Loading,
    Failed {
        error: String,
    },
    #[serde(rename_all = "camelCase")]
    Ready {
        page: ShowPageProps,
    },
    /// Unknown status reads as loading — the Web `undefined` slot.
    #[serde(other)]
    Other,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ShowPageProps {
    #[serde(rename = "ref")]
    page_ref: Option<String>,
    resolved_kind: Option<String>,
    #[serde(rename = "selector_note")]
    selector_note: Option<String>,
    results: Vec<ShowMatchProps>,
    matched: Option<u64>,
    truncated: bool,
    /// Only `sessions.length` is rendered — kept as opaque values.
    sessions: Vec<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ShowMatchProps {
    session_key: String,
    matched_fields: Vec<String>,
    event: Option<EventProps>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SearchProps {
    query: String,
    loading: bool,
    loading_more: bool,
    error: Option<String>,
    searched: Option<String>,
    results: Vec<SearchResultProps>,
    has_more: bool,
    next_cursor: Option<String>,
    restarted_sessions: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SearchResultProps {
    session_key: String,
    event_id: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    matched_fields: Vec<String>,
    event: Option<EventProps>,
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

/// `ConversationsGlyph` — lucide-class icon for fixture internals.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "ConversationsGlyph",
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

/// `eventSummary` — text (truncated-aware) → tool → system subtype →
/// turn boundary → verbatim type.
fn event_summary(event: &EventProps) -> String {
    if let Some(text) = event.text.as_deref().filter(|t| !t.is_empty()) {
        return if event.text_truncated {
            format!("{text}…")
        } else {
            text.to_string()
        };
    }
    if let Some(tool) = event.tool_name.as_deref() {
        return match event.tool_use_id.as_deref() {
            Some(id) => format!("tool: {tool} ({id})"),
            None => format!("tool: {tool}"),
        };
    }
    if let Some(subtype) = event.subtype.as_deref() {
        return format!("system: {subtype}");
    }
    if event.kind == "turn" {
        return "turn boundary".to_string();
    }
    event.kind.clone()
}

/// `conversationsShowRef` — `tool:<id>` for tool events,
/// `turn:<n>` for turn boundaries, bare `event_id` otherwise.
fn show_ref(event: &EventProps) -> Option<String> {
    if let Some(id) = event.tool_use_id.as_deref().filter(|s| !s.is_empty()) {
        return Some(format!("tool:{id}"));
    }
    if event.kind == "turn" {
        if let Some(n) = event.turn_index {
            return Some(format!("turn:{n}"));
        }
    }
    event
        .event_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `conversationsEventKey` — `sessionKey:<event_id|index>`.
fn event_key(session_key: &str, event: &EventProps, index: usize) -> String {
    match event.event_id.as_deref() {
        Some(id) => format!("{session_key}:{id}"),
        None => format!("{session_key}:{index}"),
    }
}

/// `sessionStatus` → StatusBadge status (verbatim).
fn session_status(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "missing" => "warning",
        "error" => "error",
        _ => "neutral",
    }
}

/// `conversationsSupportsMutation` — local allowlist ∩ advertised
/// `mutation_commands` ∩ flat `commands`; `None` cap → false.
fn supports_mutation(cap: Option<&CapProps>, command: &str) -> bool {
    let Some(cap) = cap else {
        return false;
    };
    MUTATION_COMMANDS.contains(&command)
        && cap.mutation_commands.iter().any(|c| c == command)
        && cap.commands.iter().any(|c| c == command)
}

/// `conversationsSupports` — flat `commands` membership; `None` cap
/// (probing) → false.
fn supports(cap: Option<&CapProps>, command: &str) -> bool {
    cap.map(|c| c.commands.iter().any(|k| k == command))
        .unwrap_or(false)
}

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("conversations unavailable")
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

fn loading_rows_node(label: &str, rows: Option<u64>, pad: Option<(f64, f64, f64)>) -> Node {
    let mut props = json!({ "label": label });
    if let Some(rows) = rows {
        props["rows"] = json!(rows);
    }
    // `className` padding the Web call site applies (`px-2 py-1`,
    // `px-2 py-1 pl-6`) — passed as px/py/pl px values.
    if let Some((px, py, pl)) = pad {
        props["px"] = json!(px);
        props["py"] = json!(py);
        props["pl"] = json!(pl);
    }
    layout_node("SurfaceLoadingRows", props, vec![])
}

/* ------------------------------ semantic row -------------------------- */

/// Semantic button surface for disclosure rows — full-size canvas
/// carries `Role::Button` + the DOM `textContent` label and records
/// `click:{label}` (evidence-only; the fixture toggle is a noop here).
/// `live_id` carries the product routing id — live clicks emit
/// `click:{live_id}` instead of the composite label.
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
                Some(id) => cx.events.push(format!("click:{id}")),
                None => cx.events.push(format!("click:{label}")),
            }
        }
    });
}

/* ------------------------------- event row ---------------------------- */

/// DOM `textContent` of an event row (no inserted spaces) — feeds the
/// disclosure button's aria label.
fn event_row_label(event: &EventProps) -> String {
    let mut label = event.kind.clone();
    if let Some(turn) = event.turn_index {
        label.push_str(&format!("t{turn}"));
    }
    if event.sidechain {
        label.push_str("sidechain");
    }
    if event.is_error == Some(true) {
        label.push_str("error");
    }
    label.push_str(&format_time(event.timestamp.as_deref()));
    label.push_str(&event_summary(event));
    if let Some(model) = &event.model {
        label.push_str(model);
    }
    label
}

/// One event row — `flex min-w-0 items-center gap-2 rounded-sm
/// px-1.5 py-1 text-xs`. `interactive` = the Web `onToggle` leg
/// (disclosure `<button>` with chevron); otherwise a plain div.
fn event_row_body(
    ui: &mut Ui<'_>,
    event: &EventProps,
    interactive: bool,
    expanded: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .px(6.0)
        .py(4.0)
        .rounded(2.0)
        .children(|ui| {
            if interactive {
                // ChevronDown `size-3` + `-rotate-90` when
                // collapsed → ChevronRight approximation.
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
            }
            styled_text(
                ui,
                &event.kind,
                11.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
            if let Some(turn) = event.turn_index {
                styled_text(
                    ui,
                    &format!("t{turn}"),
                    12.0,
                    t.muted_foreground.alpha(0.7),
                    false,
                    false,
                    false,
                );
            }
            if event.sidechain {
                render_node(ui, &badge_node("neutral", "sidechain"), cx, false);
            }
            if event.is_error == Some(true) {
                render_node(ui, &badge_node("error", "error"), cx, false);
            }
            styled_text(
                ui,
                &format_time(event.timestamp.as_deref()),
                12.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                styled_text(
                    ui,
                    &event_summary(event),
                    12.0,
                    t.muted_foreground,
                    false,
                    false,
                    true,
                );
            });
            if let Some(model) = &event.model {
                styled_text(
                    ui,
                    model,
                    12.0,
                    t.muted_foreground.alpha(0.7),
                    false,
                    false,
                    false,
                );
            }
        });
}

fn event_row(
    ui: &mut Ui<'_>,
    event: &EventProps,
    interactive: bool,
    expanded: bool,
    label: &str,
    live_id: Option<&str>,
    cx: &mut MountCx,
) {
    if interactive {
        // `flex w-full min-w-0 items-center gap-2 rounded-sm
        // px-1.5 py-1 text-left text-xs` — disclosure button.
        row_button(ui, cx, label, live_id, |ui, cx| {
            event_row_body(ui, event, true, expanded, cx);
        });
    } else {
        event_row_body(ui, event, false, false, cx);
    }
}

/* ------------------------------ show detail ---------------------------- */

/// `ShowDetailView` — resolved `show` slot for one expanded event row
/// (issue #457). `None`/loading → resolving rows; `failed` → error
/// note; `ready` → the plugin page verbatim.
fn show_detail(ui: &mut Ui<'_>, slot: Option<&ShowViewProps>, show_ref: &str, cx: &mut MountCx) {
    match slot {
        None | Some(ShowViewProps::Loading) | Some(ShowViewProps::Other) => {
            render_node(
                ui,
                &loading_rows_node(
                    &format!("Resolving {show_ref}…"),
                    Some(2),
                    Some((8.0, 4.0, 24.0)),
                ),
                cx,
                false,
            );
        }
        Some(ShowViewProps::Failed { error }) => {
            render_node(
                ui,
                &note_node(Some("error"), &format!("show failed: {error}")),
                cx,
                false,
            );
        }
        Some(ShowViewProps::Ready { page }) => {
            let t = cx.tokens;
            let matched = page.matched.unwrap_or(page.results.len() as u64);
            // `flex flex-col gap-0.5 pb-1 pl-4`.
            ui.column()
                .w_fill()
                .gap(2.0)
                .pb(4.0)
                .pl(16.0)
                .children(|ui| {
                    let mut line = format!(
                        "show {} → {} · {matched} match{} across {} session{}",
                        page.page_ref.as_deref().unwrap_or(show_ref),
                        page.resolved_kind.as_deref().unwrap_or("?"),
                        if matched == 1 { "" } else { "es" },
                        page.sessions.len(),
                        if page.sessions.len() == 1 { "" } else { "s" },
                    );
                    if page.truncated {
                        line.push_str(" · truncated at the 200-result cap — narrow the session");
                    }
                    if let Some(note) = &page.selector_note {
                        line.push_str(&format!(" · {note}"));
                    }
                    render_node(ui, &note_node(None, &line), cx, false);
                    if page.results.is_empty() {
                        render_node(ui, &note_node(None, "no matches"), cx, false);
                    } else {
                        for item in &page.results {
                            // `flex flex-col` per match.
                            ui.column().w_fill().children(|ui| {
                                // `flex min-w-0 items-center gap-2
                                // px-1.5 text-xs`.
                                ui.row()
                                    .w_fill()
                                    .min_w(0.0)
                                    .items_center()
                                    .gap(8.0)
                                    .px(6.0)
                                    .children(|ui| {
                                        styled_text(
                                            ui,
                                            &item.session_key,
                                            12.0,
                                            t.muted_foreground,
                                            false,
                                            true,
                                            true,
                                        );
                                        for field in &item.matched_fields {
                                            styled_text(
                                                ui,
                                                field,
                                                11.0,
                                                t.muted_foreground,
                                                false,
                                                false,
                                                false,
                                            );
                                        }
                                    });
                                match &item.event {
                                    Some(event) => event_row(ui, event, false, false, "", None, cx),
                                    None => {
                                        render_node(
                                            ui,
                                            &note_node(None, "unparseable event"),
                                            cx,
                                            false,
                                        );
                                    }
                                }
                            });
                        }
                    }
                });
        }
    }
}

/* ---------------------------- session history -------------------------- */

/// `SessionHistoryView` — resolved history slot for one expanded
/// session. `None`/loading → loading rows; `failed` → first-page
/// error note; `ready` → events + paging meta verbatim.
#[allow(clippy::too_many_arguments)]
fn session_history(
    ui: &mut Ui<'_>,
    session: &SessionProps,
    slot: Option<&HistoryViewProps>,
    show_enabled: bool,
    expanded_events: &HashSet<String>,
    show_by_event: &HashMap<String, ShowViewProps>,
    live: bool,
    cx: &mut MountCx,
) {
    match slot {
        None | Some(HistoryViewProps::Loading) | Some(HistoryViewProps::Other) => {
            render_node(
                ui,
                &loading_rows_node("Loading history…", Some(3), Some((8.0, 4.0, 8.0))),
                cx,
                false,
            );
        }
        Some(HistoryViewProps::Failed { error }) => {
            render_node(
                ui,
                &note_node(Some("error"), &format!("history failed: {error}")),
                cx,
                false,
            );
        }
        Some(HistoryViewProps::Ready {
            events,
            events_present,
            has_more,
            next_cursor,
            loading_more,
            malformed_lines,
            duplicates_skipped,
            load_error,
        }) => {
            let t = cx.tokens;
            // `flex flex-col gap-0.5 pb-1`.
            ui.column()
                .w_fill()
                .gap(2.0)
                .pb(4.0)
                .children(|ui| {
                    if *events_present == Some(false) {
                        let mut line = "no event log on disk".to_string();
                        if session.status != "ok" {
                            line.push_str(&format!(" (status: {}", session.status));
                            if let Some(err) = &session.error {
                                line.push_str(&format!(" — {err}"));
                            }
                            line.push(')');
                        }
                        render_node(ui, &note_node(None, &line), cx, false);
                    } else if events.is_empty() {
                        render_node(ui, &note_node(None, "no events"), cx, false);
                    } else {
                        for (index, event) in events.iter().enumerate() {
                            let key = event_key(&session.key, event, index);
                            // `show` is a read command — gated on the
                            // advertised commands list only (issue
                            // #457); probing/older builds keep rows
                            // static.
                            let reference = if show_enabled {
                                show_ref(event)
                            } else {
                                None
                            };
                            let open = expanded_events.contains(&key);
                            // Live disclosure id — `session\u{1f}event`
                            // pair the shell splits back apart.
                            let live_event_id = live.then(|| {
                                format!("Conversations event\u{1f}{session_key}\u{1f}{key}", session_key = session.key)
                            });
                            // `flex flex-col` wrapper per event.
                            ui.column().w_fill().children(|ui| {
                                event_row(
                                    ui,
                                    event,
                                    reference.is_some(),
                                    open,
                                    &event_row_label(event),
                                    live_event_id.as_deref(),
                                    cx,
                                );
                                if open {
                                    if let Some(reference) = &reference {
                                        show_detail(
                                            ui,
                                            show_by_event.get(&key),
                                            reference,
                                            cx,
                                        );
                                    }
                                }
                            });
                        }
                    }
                    if let Some(err) = load_error {
                        render_node(
                            ui,
                            &note_node(Some("error"), &format!("load failed: {err}")),
                            cx,
                            false,
                        );
                    }
                    if *has_more && next_cursor.is_some() {
                        // `flex items-center gap-2 px-2 py-1`.
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(8.0)
                            .px(8.0)
                            .py(4.0)
                            .children(|ui| {
                                let mut more = json!({
                                    "size": "xs",
                                    "variant": "ghost",
                                    "disabled": *loading_more,
                                });
                                if live {
                                    more["eventId"] =
                                        json!(format!("history\u{1f}{}", session.key));
                                }
                                render_node(
                                    ui,
                                    &component(
                                        UI_BUTTON,
                                        "Button",
                                        more,
                                        vec![text_node(if *loading_more {
                                            "Loading…"
                                        } else {
                                            "Load more"
                                        })],
                                    ),
                                    cx,
                                    false,
                                );
                                styled_text(
                                    ui,
                                    &format!(
                                        "{} event{} loaded",
                                        events.len(),
                                        if events.len() == 1 { "" } else { "s" }
                                    ),
                                    11.0,
                                    t.muted_foreground.alpha(0.7),
                                    false,
                                    false,
                                    false,
                                );
                            });
                    }
                    if *malformed_lines > 0 || *duplicates_skipped > 0 {
                        render_node(
                            ui,
                            &note_node(
                                None,
                                &format!(
                                    "page notes: {malformed_lines} malformed line{} skipped, {duplicates_skipped} duplicate{} dropped",
                                    if *malformed_lines == 1 { "" } else { "s" },
                                    if *duplicates_skipped == 1 { "" } else { "s" },
                                ),
                            ),
                            cx,
                            false,
                        );
                    }
                });
        }
    }
}

/* ------------------------------ session row ---------------------------- */

/// DOM `textContent` of the session disclosure button (no inserted
/// spaces) — feeds the aria label / `click:` event.
fn session_row_label(session: &SessionProps) -> String {
    let mut label = format!("{}{}", session.provider, session.session_id);
    label.push_str(session.cwd.as_deref().unwrap_or("unknown cwd"));
    label.push_str(&format!(
        "{} event{}",
        session
            .event_count
            .map(|n| n.to_string())
            .unwrap_or_else(|| "?".into()),
        if session.event_count == Some(1) {
            ""
        } else {
            "s"
        }
    ));
    label.push_str(&format!(
        "last {}",
        format_time(session.last_event_at.as_deref())
    ));
    let pane_id = session
        .identity
        .as_ref()
        .and_then(|i| i.pane_id.as_deref())
        .or_else(|| session.live.as_ref().and_then(|l| l.pane_id.as_deref()));
    if let Some(pane) = pane_id {
        label.push_str(pane);
    }
    if session.stale {
        label.push_str("stale");
        if let Some(reason) = &session.stale_reason {
            label.push_str(&format!(": {reason}"));
        }
    }
    if session.status != "ok" {
        label.push_str(&session.status);
        if let Some(err) = &session.error {
            label.push_str(&format!(": {err}"));
        }
    }
    if session.transcript_present == Some(false) {
        label.push_str("transcript missing");
    }
    label
}

/// `SessionRowView` — `rounded-md border border-border/60` card with
/// the disclosure button + expanded `SessionHistoryView`.
#[allow(clippy::too_many_arguments)]
fn session_row(
    ui: &mut Ui<'_>,
    session: &SessionProps,
    expanded: bool,
    show_enabled: bool,
    history: Option<&HistoryViewProps>,
    expanded_events: &HashSet<String>,
    show_by_event: &HashMap<String, ShowViewProps>,
    live: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let pane_id = session
        .identity
        .as_ref()
        .and_then(|i| i.pane_id.as_deref())
        .or_else(|| session.live.as_ref().and_then(|l| l.pane_id.as_deref()));
    let events_label = format!(
        "{} event{}",
        session
            .event_count
            .map(|n| n.to_string())
            .unwrap_or_else(|| "?".into()),
        if session.event_count == Some(1) {
            ""
        } else {
            "s"
        }
    );

    // `rounded-md border border-border/60`.
    ui.column()
        .w_fill()
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            // Disclosure `<button>` — `flex w-full min-w-0
            // items-center gap-2 rounded-md px-2 py-1.5 text-left
            // text-xs`.
            // Live disclosure id — `click:Conversations session:{key}`.
            row_button(
                ui,
                cx,
                &session_row_label(session),
                live.then(|| format!("Conversations session:{}", session.key)).as_deref(),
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
                        // collapsed → ChevronRight approximation.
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
                        // MessagesSquareIcon `size-3.5` → MessageSquare.
                        paint_glyph(ui, cx, IconName::MessageSquare, 14.0, t.muted_foreground);
                        // `min-w-0 flex-1` provider/id + meta block.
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
                                        &session.provider,
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        false,
                                        true,
                                    );
                                    styled_text(
                                        ui,
                                        &session.session_id,
                                        14.0,
                                        t.foreground,
                                        true,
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
                                        session.cwd.as_deref().unwrap_or("unknown cwd"),
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        true,
                                    );
                                    styled_text(
                                        ui,
                                        &events_label,
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        false,
                                    );
                                    styled_text(
                                        ui,
                                        &format!(
                                            "last {}",
                                            format_time(session.last_event_at.as_deref())
                                        ),
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        false,
                                    );
                                    if let Some(pane) = pane_id {
                                        styled_text(
                                            ui,
                                            pane,
                                            11.0,
                                            t.muted_foreground.alpha(0.7),
                                            false,
                                            false,
                                            false,
                                        );
                                    }
                                });
                        });
                        if session.stale {
                            let label = match &session.stale_reason {
                                Some(reason) => format!("stale: {reason}"),
                                None => "stale".to_string(),
                            };
                            render_node(ui, &badge_node("warning", &label), cx, false);
                        }
                        if session.status != "ok" {
                            let label = match &session.error {
                                Some(err) => format!("{}: {err}", session.status),
                                None => session.status.clone(),
                            };
                            render_node(
                                ui,
                                &badge_node(session_status(&session.status), &label),
                                cx,
                                false,
                            );
                        }
                        if session.transcript_present == Some(false) {
                            render_node(
                                ui,
                                &badge_node("neutral", "transcript missing"),
                                cx,
                                false,
                            );
                        }
                    });
            });

            if expanded {
                session_history(
                    ui,
                    session,
                    history,
                    show_enabled,
                    expanded_events,
                    show_by_event,
                    live,
                    cx,
                );
            }
        });
}

/* ------------------------------- search -------------------------------- */

/// `SearchResultRowView` — `flex min-w-0 items-center gap-2 rounded-sm
/// px-1.5 py-1 text-xs`.
fn search_result_row(ui: &mut Ui<'_>, result: &SearchResultProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .px(6.0)
        .py(4.0)
        .rounded(2.0)
        .children(|ui| {
            styled_text(
                ui,
                &result.session_key,
                12.0,
                t.muted_foreground,
                false,
                true,
                true,
            );
            if let Some(kind) = &result.kind {
                styled_text(ui, kind, 11.0, t.muted_foreground, false, false, false);
            }
            styled_text(
                ui,
                &format_time(result.timestamp.as_deref()),
                12.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                let summary = match &result.event {
                    Some(event) => event_summary(event),
                    None => result.event_id.clone().unwrap_or_else(|| "—".into()),
                };
                styled_text(ui, &summary, 12.0, t.muted_foreground, false, false, true);
            });
            for field in &result.matched_fields {
                styled_text(ui, field, 11.0, t.muted_foreground, false, false, false);
            }
        });
}

/// `SearchPanelView` — `flex flex-col gap-1 border-b border-border/60
/// px-2 py-2`.
fn search_panel(ui: &mut Ui<'_>, search: &SearchProps, live: bool, cx: &mut MountCx) {
    let t = cx.tokens;
    // The web `border-b` has no per-side border API — the panel column
    // carries px/py/gap and a 1px hairline div draws the bottom edge.
    ui.column().w_fill().children(|ui| {
        ui.column()
            .w_fill()
            .gap(4.0)
            .px(8.0)
            .py(8.0)
            .children(|ui| {
                // `<form className="flex items-center gap-1.5">` —
                // block-level on the Web leg (full width), `role=form`
                // labelled by its textContent ("Search").
                ui.stack().w_fill().children(|ui| {
                    ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                        if live {
                            // Live leg: the real controlled input —
                            // every edit emits `conversations:query:`
                            // so the shell can keep the draft in the
                            // dialog state (usage filter precedent).
                            let mut value = search.query.clone();
                            crate::components::input::render_controlled(
                                ui,
                                &json!({
                                    "size": "sm",
                                    "type": "search",
                                    "placeholder": "Search indexed transcripts…",
                                    "aria-label": "Search conversations",
                                }),
                                cx,
                                &mut value,
                            );
                            if value != search.query {
                                cx.events.push(format!("conversations:query:{value}"));
                            }
                        } else {
                            render_node(
                                ui,
                                &component(
                                    UI_INPUT,
                                    "Input",
                                    json!({
                                        "size": "sm",
                                        "type": "search",
                                        "value": search.query,
                                        "placeholder": "Search indexed transcripts…",
                                        "ariaLabel": "Search conversations",
                                        "aria-label": "Search conversations",
                                    }),
                                    vec![],
                                ),
                                cx,
                                false,
                            );
                        }
                        // Disabled submit drops to secondary (issue #480).
                        let blank = search.query.trim().is_empty();
                        let mut submit = json!({
                            "size": "sm",
                            "type": "submit",
                            "variant": if search.loading || blank {
                                "secondary"
                            } else {
                                "default"
                            },
                            "disabled": search.loading || blank,
                        });
                        if live {
                            submit["eventId"] = json!("submit");
                        }
                        render_node(
                            ui,
                            &component(
                                UI_BUTTON,
                                "Button",
                                submit,
                                vec![
                                    glyph_node("search", 16.0),
                                    text_node(if search.loading {
                                        "Searching…"
                                    } else {
                                        "Search"
                                    }),
                                ],
                            ),
                            cx,
                            false,
                        );
                    });
                    ui.canvas(Sizing::FILL, Sizing::FILL)
                        .aria_role(Role::Form)
                        .aria_label("Search".to_string())
                        .paint(|_| {});
                });
                if let Some(err) = &search.error {
                    render_node(
                        ui,
                        &note_node(Some("error"), &format!("search failed: {err}")),
                        cx,
                        false,
                    );
                }
                if let Some(searched) = &search.searched {
                    // `flex flex-col gap-0.5`.
                    ui.column().w_fill().gap(2.0).children(|ui| {
                        if search.results.is_empty() && !search.loading {
                            render_node(
                                ui,
                                &note_node(None, &format!("no matches for \"{searched}\"")),
                                cx,
                                false,
                            );
                        }
                        for result in &search.results {
                            search_result_row(ui, result, cx);
                        }
                        if search.has_more && search.next_cursor.is_some() {
                            // Web wraps the Button in a plain `<div>` —
                            // block-level, so the `inline-flex` button
                            // shrink-wraps instead of stretching across
                            // the `flex-col` parent's cross axis.
                            ui.column().items_start().children(|ui| {
                                let mut more = json!({
                                    "size": "xs",
                                    "variant": "ghost",
                                    "disabled": search.loading_more,
                                });
                                if live {
                                    more["eventId"] = json!("search");
                                }
                                render_node(
                                    ui,
                                    &component(
                                        UI_BUTTON,
                                        "Button",
                                        more,
                                        vec![text_node(if search.loading_more {
                                            "Loading…"
                                        } else {
                                            "Load more"
                                        })],
                                    ),
                                    cx,
                                    false,
                                );
                            });
                        }
                        if !search.restarted_sessions.is_empty() {
                            render_node(
                                ui,
                                &note_node(
                                    None,
                                    &format!(
                                        "restarted sessions (log rewritten): {}",
                                        search.restarted_sessions.join(", ")
                                    ),
                                ),
                                cx,
                                false,
                            );
                        }
                    });
                }
            });
        // `border-b border-border/60` hairline.
        ui.column().w_fill().h(1.0).bg(t.border.alpha(0.6));
    });
}

/* --------------------------------- view -------------------------------- */

fn header_node(props: &FixtureProps, live: bool) -> Node {
    let mut actions: Vec<Node> = Vec::new();
    // `canIndex` — allowlist ∩ mutation_commands ∩ commands.
    if supports_mutation(props.cap.as_ref(), "index") {
        let mut index = json!({
            "size": "icon-xs",
            "variant": "ghost",
            "disabled": props.index_busy,
            "title": "Rescan provider transcripts and rebuild the index (plugin state only)",
            "ariaLabel": "Index now",
            "aria-label": "Index now",
        });
        if live {
            index["eventId"] = json!("index");
        }
        actions.push(component(
            UI_BUTTON,
            "Button",
            index,
            vec![glyph_node("database", 14.0)],
        ));
    }
    let mut refresh = json!({
        "size": "icon-xs",
        "variant": "ghost",
        "disabled": props.refreshing,
        "ariaLabel": "Refresh conversations",
        "aria-label": "Refresh conversations",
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
        json!({ "title": "Conversations", "description": DESC }),
        actions,
    )
}

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, live: bool, cx: &mut MountCx) {
    let state = &props.state;
    let sessions_empty = state.sessions.is_empty();
    let expanded_sessions: HashSet<&str> =
        props.expanded_sessions.iter().map(String::as_str).collect();
    let expanded_events: HashSet<String> = props.expanded_events.iter().cloned().collect();
    let show_enabled = supports(props.cap.as_ref(), "show");

    // `flex h-full min-h-0 flex-col` > DialogPanel `space-y-4 p-6`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .p(24.0)
            .gap(16.0)
            .children(|ui| {
                render_node(ui, &header_node(props, live), cx, false);

                search_panel(ui, &props.search, live, cx);

                match &state.status {
                    StatusProps::Loading if sessions_empty => {
                        render_node(
                            ui,
                            &loading_rows_node("Loading conversations…", None, None),
                            cx,
                            false,
                        );
                    }
                    StatusProps::Unavailable { reason, detail } => {
                        let mut line = unavailable_label(reason).to_string();
                        if let Some(d) = detail {
                            line.push_str(&format!(" — {d}"));
                        }
                        if !sessions_empty {
                            line.push_str(" (showing last known sessions)");
                        }
                        render_node(ui, &note_node(None, &line), cx, false);
                    }
                    _ => {}
                }

                if matches!(state.status, StatusProps::Ready { .. }) && sessions_empty {
                    render_node(
                        ui,
                        &layout_node(
                            "SurfaceEmpty",
                            json!({
                                "title": "No indexed sessions",
                                "description": "Run Index now to scan provider transcripts.",
                            }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                }

                if !sessions_empty {
                    // `flex flex-col gap-1`.
                    ui.column().w_fill().gap(4.0).children(|ui| {
                        for session in &state.sessions {
                            session_row(
                                ui,
                                session,
                                expanded_sessions.contains(session.key.as_str()),
                                show_enabled,
                                props.history_by_session.get(&session.key),
                                &expanded_events,
                                &props.show_by_event,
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

/// `ConversationsSurfaceFixture` — the story entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, false, cx);
}

/// `render_live` — the real-data Conversations surface (issue #1816):
/// the same `FixtureProps` JSON shape fed from the live store/dialog
/// state. Live clicks emit structured `click:Conversations …` /
/// `click:{label}:{eventId}` events the shell routes to
/// `SurfaceDataHost::conversations_action`, and the search field is a
/// real controlled input emitting `conversations:query:{draft}`.
pub fn render_live(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, true, cx);
}

/// `ConversationsGlyph` — lucide-class icon for fixture internals
/// (button glyphs). `icon` is the lucide key; `size` px.
/// Approximations: `messages-square`→`MessageSquare`,
/// `database`→`Server`, `search`→`Search`, `chevron-down`→`ChevronDown`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "messages-square" => IconName::MessageSquare,
        "database" => IconName::Server,
        "search" => IconName::Search,
        "chevron-down" => IconName::ChevronDown,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
