//! CPUI ports of shell chrome rows — issue #939 slice 1.
//!
//! Spec sources (Electron canonical):
//! - `src/shell/part02/WorkspaceRow.tsx` `WorkspaceRow` — two-line sidebar row:
//!   identity glyph sm + title (`text-sm sidebar-foreground/90`) + meta
//!   (`text-2xs sidebar-muted-foreground`: branch · `Nt · Np` · machine).
//! - `src/shell/part01/AgentRow.tsx` `AgentRow` — two-line agent row: identity
//!   glyph md + context line (`text-2xs`) + work-target line
//!   (`text-sm` title + `text-xs secondary-label` meta/aux).
//!
//! All three are prop-driven; context menus, drag-reorder, hover
//! reveals, tooltips and RPC callbacks are interaction-layer concerns
//! the static manifest cannot express — recorded diffs. Helper ports
//! (`workspaceTitle`, `agentDisplayName`, `agentWorkTarget`,
//! `agentAuxStateLabels`, `agentStateLabel`, `shortPaneId`,
//! `isAgentKindName`) mirror `src/lib/part05/workspace.ts`,
//! `src/shell/part03/agents.ts` and `src/components/part04/agentKind.ts`; the kind
//! table is the same `shared/agent-icons.json` the icon port consumes.

use cpui::accesskit::Role;
use cpui::{Rect, Sizing, Ui};
use crate::lucide::Icon;
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::MountCx;
use crate::tokens::RADIUS;

use super::agent_status;
use super::overlay::{prop_bool, prop_str, text, text_lh};

// ------------------------------------------------------------------
// JSON prop accessors (manifest props are plain serde_json values).
// ------------------------------------------------------------------

fn jget<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key)
}

fn jstr<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn jbool(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn jnum(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

// ------------------------------------------------------------------
// Derived-view helpers (ports of workspace.ts / agents.ts /
// agentKind.ts — pure functions over protocol JSON).
// ------------------------------------------------------------------

/// `workspaceTitle` — label wins unless it merely repeats the repo
/// name; then branch, repo, label, workspace_id in that order.
fn workspace_title(ws: &Value, branch: Option<&str>) -> String {
    let label = jstr(ws, "label").unwrap_or("").trim();
    let repo = jget(ws, "worktree")
        .and_then(|w| jstr(w, "repo_name"))
        .unwrap_or("")
        .trim();
    if !label.is_empty() && label != repo {
        return label.to_string();
    }
    if let Some(b) = branch.map(str::trim).filter(|b| !b.is_empty()) {
        return b.to_string();
    }
    if !repo.is_empty() {
        return repo.to_string();
    }
    if !label.is_empty() {
        return label.to_string();
    }
    jstr(ws, "workspace_id").unwrap_or("").to_string()
}

const KNOWN_STATUSES: [&str; 5] = ["working", "blocked", "done", "idle", "unknown"];

fn known_status(status: &str) -> bool {
    KNOWN_STATUSES.contains(&status)
}

/// `agentDisplayName` — display_agent > name > agent > title > "agent".
fn agent_display_name(agent: &Value) -> String {
    for key in ["display_agent", "name", "agent", "title"] {
        if let Some(v) = jstr(agent, key) {
            if !v.is_empty() {
                return v.to_string();
            }
        }
    }
    "agent".to_string()
}

/// `agentWorkTarget` — live pane title fields first (agent records can
/// lag), then the agent record's own title fields.
fn agent_work_target(agent: &Value, pane: Option<&Value>) -> Option<String> {
    for source in [pane, Some(agent)].into_iter().flatten() {
        for key in ["terminal_title_stripped", "terminal_title", "title"] {
            if let Some(v) = jstr(source, key) {
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

/// `agentAuxStateLabels` — `state_labels` entries keyed by something
/// other than a known status, deduped, capped at 2.
fn agent_aux_state_labels(agent: &Value) -> Vec<String> {
    let Some(labels) = jget(agent, "state_labels").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, value) in labels {
        if known_status(key) {
            continue;
        }
        let Some(v) = value.as_str() else { continue };
        if v.trim().is_empty() || out.iter().any(|s| s == v) {
            continue;
        }
        out.push(v.to_string());
        if out.len() >= 2 {
            break;
        }
    }
    out
}

/// `agentStateLabel` — `state_labels[current status]` when non-empty,
/// else the status name with unknown → "idle".
fn agent_state_label(agent: &Value) -> String {
    let status = jstr(agent, "agent_status").unwrap_or("unknown");
    let key = if known_status(status) {
        status
    } else {
        "unknown"
    };
    if let Some(custom) = jget(agent, "state_labels")
        .and_then(|l| jstr(l, key))
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        return custom.to_string();
    }
    match status {
        "blocked" | "done" | "working" => status.to_string(),
        _ => "idle".to_string(),
    }
}

/// `shortPaneId` — `w1:p4` → `p4`, bare ids pass through.
fn short_pane_id(pane_id: &str) -> String {
    match pane_id.rfind(':') {
        Some(i) => pane_id[i + 1..].to_string(),
        None => pane_id.to_string(),
    }
}

/// Marker text the Web `AgentIdentityIcon` contributes to its parent's
/// textContent/accName: blocked → "!", done/idle/working → "",
/// anything else (incl. `unknown`) → "?" (agentIdentityIcon.tsx
/// `StatusMarker`).
fn marker_text(status: &str) -> &'static str {
    match status {
        "blocked" => "!",
        "done" | "idle" | "working" => "",
        _ => "?",
    }
}

/// `isAgentKindName` — whether `name` is just another spelling of the
/// agent kind (separator/case-insensitive via the shared alias table).
fn is_agent_kind_name(name: &str, kind: Option<&str>) -> bool {
    let Some(kind) = kind else { return false };
    let nk = agent_status::normalize_kind(kind);
    !nk.is_empty() && agent_status::normalize_kind(name) == nk
}

// ------------------------------------------------------------------
// Shared row atoms.
// ------------------------------------------------------------------

// ------------------------------------------------------------------
// WorkspaceRow
// ------------------------------------------------------------------

/// `WorkspaceRow` — two-line workspace row. `inFolder` shifts the
/// leading padding to `ps-7`; branch is `useWorkspaceBranch` (empty in
/// the static mount → branch line omitted unless the manifest cannot
/// supply it — recorded diff: the hook reads a module store the
/// manifest cannot seed, so `branch` is always absent here).
pub fn render_workspace_row(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let machine = jget(props, "machine").cloned().unwrap_or(Value::Null);
    let ws = jget(props, "workspace").cloned().unwrap_or(Value::Null);
    let is_active = prop_bool(props, "isActive");
    let in_folder = prop_bool(props, "inFolder");

    let machine_label = if in_folder {
        None
    } else {
        jstr(&machine, "label")
    };
    // `useWorkspaceBranch` — module store, empty under the static
    // mount; no manifest channel for it (recorded diff).
    let branch: Option<&str> = None;
    let title = workspace_title(&ws, branch);
    let status = jstr(&ws, "agent_status").unwrap_or("unknown");
    let tab_count = jnum(&ws, "tab_count").unwrap_or(0.0) as i64;
    let pane_count = jnum(&ws, "pane_count").unwrap_or(0.0) as i64;

    // `button flex w-full items-center gap-2.5 rounded-8 py-1.5
    // ps/px-(--sidebar-row-content-inset)` — active adds
    // `bg-sidebar-row-active font-medium text-sidebar-foreground`
    // (+ light-only inset ring, unmodeled per-theme → border only in
    // dark would be wrong; ring is light-theme-only so skipped).
    // accName = textContent: marker text + title + branch + counts +
    // machine label, concatenated without separators.
    let mut aria_label = String::from(marker_text(status));
    aria_label.push_str(&title);
    if let Some(b) = branch {
        if b != title {
            aria_label.push_str(b);
        }
    }
    aria_label.push_str(&format!("{tab_count}t · {pane_count}p"));
    if let Some(ml) = machine_label {
        aria_label.push_str(ml);
    }
    super::overlay::surface(ui, Role::Button, &aria_label, true, false, |ui| {
        let mut row = ui
            .row()
            .w_fill()
            .items_center()
            .gap(10.0)
            .rounded(RADIUS)
            .py(6.0);
        row = if in_folder {
            row.pl(28.0).pr(10.0)
        } else {
            row.px(10.0)
        };
        if is_active {
            row = row.bg(cx.tokens.sidebar_row_selected);
        }
        row.children(|ui| {
            agent_status::render_identity(
                ui,
                &serde_json::json!({
                    "agent": Value::Null,
                    "status": status,
                    "size": "sm",
                }),
                &[],
                cx,
            );
            ui.column().min_w(0.0).w(Sizing::FILL).children(|ui| {
                // Line 1: `text-sm sidebar-foreground/90 leading-tight truncate`.
                let title_fg = cx.tokens.sidebar_foreground.alpha(0.9);
                ui.row()
                    .min_w(0.0)
                    .max_w(f32::INFINITY)
                    .overflow_hidden()
                    .items_center()
                    .children(|ui| {
                        // `leading-tight` → 17.5px line box at text-sm.
                        text_lh(ui, &title, 14.0, title_fg, 17.5);
                    });
                // Line 2: `text-2xs sidebar-muted-foreground` — branch,
                // `Nt · Np` tabular, machine label.
                let meta = cx.tokens.sidebar_muted_foreground;
                ui.row().min_w(0.0).items_center().gap(8.0).children(|ui| {
                    if let Some(b) = branch {
                        ui.row()
                            .min_w(0.0)
                            .overflow_hidden()
                            .children(|ui| text_lh(ui, b, 11.0, meta, 13.75));
                    }
                    // `leading-tight` → 13.75px line box at text-2xs.
                    text_lh(
                        ui,
                        &format!("{tab_count}t · {pane_count}p"),
                        11.0,
                        meta,
                        13.75,
                    );
                    if let Some(ml) = machine_label {
                        ui.row()
                            .min_w(0.0)
                            .overflow_hidden()
                            .children(|ui| text_lh(ui, ml, 11.0, meta, 13.75));
                    }
                });
            });
        });
    });
}

// ------------------------------------------------------------------
// AgentRow
// ------------------------------------------------------------------

/// `AgentRow` — two-line agent row driven by an `AgentListEntry`
/// prop (`{machine, agent, workspace?, pane?, workspaceTitle,
/// tabLabel}`). `shelf`/`snoozedUntil`/`showPaneId`/`multiMachine`/
/// `inboxReady` props are honored; organize callbacks, hover card,
/// tooltip and context menu are interaction-layer (recorded diffs).
/// The row's accName is the Web textContent concatenation, `sr-only`
/// state label included; `formatSnoozeUntil`'s `toLocaleString` output
/// is locale-bound and unported — manifests omit `snoozedUntil`
/// (recorded diff).
pub fn render_agent_row(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let entry = jget(props, "entry").cloned().unwrap_or(Value::Null);
    let machine = jget(&entry, "machine").cloned().unwrap_or(Value::Null);
    let agent = jget(&entry, "agent").cloned().unwrap_or(Value::Null);
    // `pane` is a top-level prop (the live pane record), not entry.pane.
    let pane = jget(props, "pane").filter(|p| !p.is_null()).cloned();
    let multi_machine = prop_bool(props, "multiMachine");
    let show_pane_id = prop_bool(props, "showPaneId");
    let shelf = prop_str(props, "shelf");
    let snoozed_until = prop_str(props, "snoozedUntil");

    let workspace_title = jstr(&entry, "workspaceTitle").unwrap_or("");
    let tab_label = jstr(&entry, "tabLabel");
    let agent_status_str = jstr(&agent, "agent_status").unwrap_or("unknown");
    let focused = jbool(&agent, "focused");

    let display_name = agent_display_name(&agent);
    let work_target = agent_work_target(&agent, pane.as_ref());
    let aux_labels = agent_aux_state_labels(&agent);
    let row_title = work_target.clone().unwrap_or_else(|| display_name.clone());
    let name_is_kind = is_agent_kind_name(&display_name, jstr(&agent, "agent"));

    let mut meta_parts: Vec<String> = Vec::new();
    if work_target.is_some()
        && work_target.as_deref() != Some(display_name.as_str())
        && !name_is_kind
    {
        meta_parts.push(display_name.clone());
    }
    if show_pane_id {
        if let Some(pid) = jstr(&agent, "pane_id") {
            meta_parts.push(short_pane_id(pid));
        }
    }
    if shelf == Some("snoozed") {
        if let Some(until) = snoozed_until {
            // `formatSnoozeUntil` — locale string; CPUI has no locale
            // formatter parity, emit the raw ISO trimmed to date part
            // is worse — record approximation: pass through ISO.
            meta_parts.push(format!("until {until}"));
        }
    }

    let mut context_parts: Vec<&str> = Vec::new();
    if !workspace_title.is_empty() {
        context_parts.push(workspace_title);
    }
    if let Some(tl) = tab_label {
        if !tl.is_empty() {
            context_parts.push(tl);
        }
    }
    if multi_machine {
        if let Some(ml) = jstr(&machine, "label") {
            context_parts.push(ml);
        }
    }
    let context_line = context_parts.join(" · ");
    let state_label = agent_state_label(&agent);

    // `button group/agent flex w-full items-center gap-2 rounded-8
    // px-10 py-1.5` — focused → active fill + medium + foreground;
    // unfocused rows keep the muted hover fill (unmounted statically).
    // accName = textContent: marker text + context + title + meta +
    // aux + the sr-only state label, concatenated without separators.
    let mut aria_label = String::from(marker_text(agent_status_str));
    aria_label.push_str(&context_line);
    aria_label.push_str(&row_title);
    aria_label.push_str(&meta_parts.join(" · "));
    aria_label.push_str(&aux_labels.join(" · "));
    aria_label.push_str(&state_label);
    super::overlay::surface(ui, Role::Button, &aria_label, true, false, |ui| {
        let mut row = ui
            .row()
            .w_fill()
            .items_center()
            .gap(8.0)
            .rounded(RADIUS)
            .px(10.0)
            .py(6.0);
        if focused {
            row = row.bg(cx.tokens.sidebar_row_selected);
        }
        row.children(|ui| {
            agent_status::render_identity(
                ui,
                &serde_json::json!({
                    "agent": jstr(&agent, "agent"),
                    "status": agent_status_str,
                    "size": "md",
                }),
                &[],
                cx,
            );
            ui.column().min_w(0.0).w(Sizing::FILL).children(|ui| {
                // Line 1: `text-2xs sidebar-muted-foreground leading-tight`
                // — 11px/13.75px line box (probe-verified).
                let muted = cx.tokens.sidebar_muted_foreground;
                ui.row()
                    .h(13.75)
                    .min_w(0.0)
                    .overflow_hidden()
                    .items_center()
                    .children(|ui| {
                        text_lh(ui, &context_line, 11.0, muted, 13.75);
                    });
                // Line 2: `leading-tight` flex — children keep their own
                // line boxes (text-sm 14px/20px, text-xs 12px/16px), so the
                // row is 20px (probe-verified).
                let fg = cx.tokens.sidebar_foreground.alpha(0.9);
                let secondary = cx.tokens.muted_foreground;
                ui.row()
                    .h(20.0)
                    .min_w(0.0)
                    .items_center()
                    .gap(8.0)
                    .children(|ui| {
                        ui.row()
                            .min_w(0.0)
                            .w(Sizing::FILL)
                            .max_w(f32::INFINITY)
                            .overflow_hidden()
                            .children(|ui| {
                                text(ui, &row_title, 14.0, fg);
                            });
                        if !meta_parts.is_empty() {
                            ui.row().max_w(160.0).overflow_hidden().children(|ui| {
                                text(ui, &meta_parts.join(" · "), 12.0, secondary);
                            });
                        }
                        if !aux_labels.is_empty() {
                            ui.row().max_w(128.0).overflow_hidden().children(|ui| {
                                text(ui, &aux_labels.join(" · "), 12.0, secondary);
                            });
                        }
                    });
            });
        });
    });
}

// ------------------------------------------------------------------
// AgentHoverCard
// ------------------------------------------------------------------

/// `DetailRow` — 12px icon cell (lucide `size-3` or the sm identity
/// glyph, which overflows the cell exactly like the Web span) + a
/// truncated `text-xs text-foreground/75` label.
fn detail_row(
    ui: &mut Ui<'_>,
    build_icon: impl FnOnce(&mut Ui<'_>, &mut MountCx),
    label: &str,
    cx: &mut MountCx,
) {
    ui.row().min_w(0.0).items_center().gap(8.0).children(|ui| {
        ui.row()
            .size(12.0, 12.0)
            .items_center()
            .justify_center()
            .children(|ui| build_icon(ui, cx));
        ui.row().min_w(0.0).overflow_hidden().children(|ui| {
            text(ui, label, 12.0, cx.tokens.foreground.alpha(0.75));
        });
    });
}

/// Small lucide glyph cell — `[&>svg]:size-3` (12px) inside the
/// `size-3` detail-row slot; counts as one `svg.lucide` asset.
fn detail_glyph(ui: &mut Ui<'_>, icon: Icon, cx: &mut MountCx) {
    cx.assets_icon += 1;
    let color = cx.tokens.muted_foreground;
    ui.canvas(12.0, 12.0).paint(move |p| {
        let (data, width) = icon.strokes();
        p.icon_strokes(data, width, Rect::new(1.0, 1.0, 10.0, 10.0), color);
    });
}

/// `AgentHoverCard` — prop-driven glass-card content (entry +
/// multiMachine + pane). The glass surface/border treatment is a
/// recorded approximation (solid popover fill, no backdrop-filter —
/// same class of diff as the overlay primitives); Tooltip/ContextMenu
/// wrapping stays interaction-layer.
pub fn render_agent_hover_card(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let entry = jget(props, "entry").cloned().unwrap_or(Value::Null);
    let machine = jget(&entry, "machine").cloned().unwrap_or(Value::Null);
    let agent = jget(&entry, "agent").cloned().unwrap_or(Value::Null);
    let pane = jget(props, "pane").filter(|p| !p.is_null()).cloned();
    let multi_machine = prop_bool(props, "multiMachine");

    let display_name = agent_display_name(&agent);
    let state_label = agent_state_label(&agent);
    let aux_labels = agent_aux_state_labels(&agent);
    let work_target =
        agent_work_target(&agent, pane.as_ref()).unwrap_or_else(|| display_name.clone());
    // Strip a leading "<kind>:" echo the agent CLIs prefix titles with.
    let kind_prefix = jstr(&agent, "agent").map(|k| format!("{}:", k.to_lowercase()));
    let stripped = kind_prefix
        .as_deref()
        .filter(|p| work_target.to_lowercase().starts_with(p))
        .map(|p| work_target[p.len()..].trim_start().to_string())
        .unwrap_or_default();
    let title = if stripped.is_empty() {
        work_target
    } else {
        stripped
    };

    let mut location_parts: Vec<&str> = Vec::new();
    if let Some(wt) = jstr(&entry, "workspaceTitle") {
        if !wt.is_empty() {
            location_parts.push(wt);
        }
    }
    if let Some(tl) = jstr(&entry, "tabLabel") {
        if !tl.is_empty() {
            location_parts.push(tl);
        }
    }
    if multi_machine {
        if let Some(ml) = jstr(&machine, "label") {
            location_parts.push(ml);
        }
    }
    let location = location_parts.join(" · ");
    let directory = ["foreground_cwd", "cwd"].iter().find_map(|k| {
        jstr(&agent, k)
            .or_else(|| pane.as_ref().and_then(|p| jstr(p, k)))
            .filter(|v| !v.is_empty())
    });
    let mut agent_parts = vec![display_name.clone()];
    if let Some(kind) = jstr(&agent, "agent") {
        if !is_agent_kind_name(&display_name, Some(kind)) {
            agent_parts.push(kind.to_string());
        }
    }
    let agent_label = agent_parts.join(" · ");
    let status_row = if aux_labels.is_empty() {
        state_label.clone()
    } else {
        format!("{state_label} · {}", aux_labels.join(" · "))
    };

    // `flex min-w-0 max-w-80 flex-col gap-2 px-1 py-2`.
    ui.column()
        .max_w(320.0)
        .px(4.0)
        .py(8.0)
        .gap(8.0)
        .children(|ui| {
            // Title `text-xs font-medium leading-tight` → 12px/15px.
            ui.row()
                .h(15.0)
                .min_w(0.0)
                .overflow_hidden()
                .items_center()
                .children(|ui| {
                    drop(
                        ui.text(title.clone())
                            .text_size(12.0)
                            .line_height(15.0)
                            .text_color(cx.tokens.foreground)
                            .font_weight(cpui::FontWeight::MEDIUM),
                    );
                });
            // `grid gap-1.5 pl-0.5 text-xs` — text-xs line box 16px.
            ui.column().gap(6.0).pl(2.0).children(|ui| {
                let agent_kind = jstr(&agent, "agent").unwrap_or("").to_string();
                let agent_status_str = jstr(&agent, "agent_status")
                    .unwrap_or("unknown")
                    .to_string();
                detail_row(
                    ui,
                    |ui, cx| {
                        agent_status::render_identity(
                            ui,
                            &serde_json::json!({
                                "agent": agent_kind,
                                "status": agent_status_str,
                                "size": "sm",
                            }),
                            &[],
                            cx,
                        );
                    },
                    &status_row,
                    cx,
                );
                detail_row(
                    ui,
                    |ui, cx| {
                        agent_status::render_provider_icon(
                            ui,
                            &serde_json::json!({
                                "agent": agent_kind,
                                "className": "size-3",
                            }),
                            &[],
                            cx,
                        );
                    },
                    &agent_label,
                    cx,
                );
                if !location.is_empty() {
                    detail_row(
                        ui,
                        |ui, cx| detail_glyph(ui, Icon::MapPin, cx),
                        &location,
                        cx,
                    );
                }
                if let Some(dir) = directory {
                    detail_row(
                        ui,
                        |ui, cx| detail_glyph(ui, Icon::FolderOpen, cx),
                        dir,
                        cx,
                    );
                }
                let pane_id = jstr(&agent, "pane_id").unwrap_or("").to_string();
                detail_row(
                    ui,
                    |ui, cx| detail_glyph(ui, Icon::SquareTerminal, cx),
                    &pane_id,
                    cx,
                );
            });
        });
}
