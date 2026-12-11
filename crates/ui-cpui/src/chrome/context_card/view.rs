//! `WorkspaceContextCard`/`PaneContextCard` body — port of
//! `src/shell/PaneContextCard.tsx` (issue #390; CPUI leg for #1004,
//! re-acceptance #1015).
//!
//! The card is a floating surface over the workspace canvas: an inline
//! 280px card at the canvas's top-right while [`resolve_placement`]
//! fits, else a popover anchored to the header trigger's rect. Section
//! visibility = item toggle AND density rung AND actual content, so no
//! empty section steals the divider rule (the TS `show` flags).
//!
//! Staged data wiring (recorded diff): the workspace/agents/
//! automations/usage/actions sections read the snapshot and the
//! per-machine `SurfaceDataHost` stores that already refresh on bridge
//! snapshots — zero added plugin execs, matching the TS store-backed
//! slices. The git/scripts/checkpoints sections need the TTL-cached
//! `useSlice` fetch chains (`sliceCache.ts`); until those land the
//! sections stay hidden exactly like their canonical loading state.
//!
//! Recorded diffs:
//! - density resolves `full` always: the TS measures rendered content
//!   heights per density rung through a ResizeObserver, which needs
//!   engine reporting of unconstrained content height inside a scroll
//!   clip. Overflow instead scrolls inside the card.
//! - `rightInset` is always 0: the CPUI right panel is a docked column
//!   at every width, so the narrow-layout overlay sheet (issue #480)
//!   the inset clears does not exist in this leg.
//! - the "Choose what to show" footer renders unconditionally; the TS
//!   shows it only when every section collapsed empty (a `:empty`
//!   group selector no engine layout query can express).

use cpui::{Align, Color, CursorIcon, IconName, Key, Side, Ui};

use crate::automations::{
    automations_schedule_summary, AutomationsMachineStatus, AutomationsTask,
};
use crate::bridge_host::BridgeHost;
use crate::checkpoints::CheckpointEntry;
use crate::context_card_layout::{resolve_placement, CONTEXT_CARD_GAP, CONTEXT_CARD_WIDTH};
use crate::conversations::{ConversationsMachineStatus, ConversationsSession};
use crate::details_card_items as items;
use crate::git::GitStatusState;
use crate::project_scripts::{ProjectScript, ProjectSummary};
use crate::shell::PanelState;
use crate::usage::{UsageMachineStatus, UsageQuotaReport};
use protocol_codec::{AgentInfo, PaneInfo, WorkspaceInfo};
use state_projections::{
    agent_aux_state_labels, agent_display_name, agent_state_label, agent_work_target, pane_title,
    workspace_title,
};

/// `AGENT_PREVIEW_COUNT`/`SESSION_PREVIEW_COUNT`/`SCRIPT_PREVIEW_COUNT`
/// — section row caps before the show-more toggle.
const AGENT_PREVIEW_COUNT: usize = 6;
const SESSION_PREVIEW_COUNT: usize = 5;
const SCRIPT_PREVIEW_COUNT: usize = 6;

/// Plugin-slice payloads for the Version Control / Project scripts /
/// Checkpoints sections — cloned out of `SurfaceDataHost` once per
/// frame (the slices are small; `None` = the canonical `loading` or
/// `unavailable` kind, which renders no section).
struct CardPluginData {
    git_state: GitStatusState,
    /// `data.pr.data.pr` — the open PR view when the slice is ready.
    pr: Option<crate::git::GitPrView>,
    /// Resolved `data.project` (repo-root match) — drives the scripts
    /// heading action and the run mutation's `--repo` arg.
    project: Option<ProjectSummary>,
    repo_root: Option<String>,
    scripts: Option<Vec<ProjectScript>>,
    checkpoints: Option<Vec<CheckpointEntry>>,
}

/// Section visibility — item toggle AND density rung AND actual
/// content (canonical `show` flags; density resolves `full` always).
#[derive(Default)]
struct CardShows {
    workspace: bool,
    git: bool,
    scripts: bool,
    checkpoints: bool,
    automations: bool,
    agents: bool,
    usage: bool,
}

/// `agentStatusLabel` (`AgentStatusBadge.tsx`) — LABELS with the
/// `?? "Unknown"` fallback.
fn agent_status_label(status: Option<&str>) -> String {
    match status {
        Some("working") => "Working",
        Some("blocked") => "Blocked",
        Some("done") => "Done",
        Some("idle") => "Idle",
        _ => "Unknown",
    }
    .to_string()
}

/// `isKnownAgentStatus`.
fn is_known_agent_status(status: Option<&str>) -> bool {
    matches!(status, Some("working") | Some("blocked") | Some("done") | Some("idle"))
}

/// Inputs the canvas resolves for the card — the
/// `WorkspaceContextCard` props in `WorkspaceCanvas.tsx`.
pub struct ContextCardInput<'a> {
    pub machine: &'a str,
    pub machine_label: &'a str,
    /// `machines.length > 1`.
    pub show_machine: bool,
    pub pane: &'a PaneInfo,
    pub agent: Option<&'a AgentInfo>,
    pub workspace: Option<&'a WorkspaceInfo>,
    pub branch: Option<&'a str>,
    pub agents: &'a [AgentInfo],
    /// `${machine}\n${workspace_id}` — store scope and panel scope.
    pub scope: &'a str,
}

/// Row palette — `THREAD_DETAILS_PANEL_*` constants resolved against
/// the cpui theme: 13px control text, `foreground/80` labels, muted
/// icons, hover `foreground/[0.035]` light / `[0.08]` dark.
struct RowColors {
    label: Color,
    icon: Color,
    meta: Color,
    hover: Color,
    border: Color,
}

fn row_colors(ui: &Ui<'_>, dark: bool) -> RowColors {
    let t = ui.theme();
    let fg = t.foreground;
    RowColors {
        label: fg.alpha(0.8),
        icon: t.muted_foreground,
        meta: t.muted_foreground,
        hover: fg.alpha(if dark { 0.08 } else { 0.035 }),
        border: t.border.alpha(0.65),
    }
}

/// `InfoRow` — icon + content row; `icon: None` is the TS
/// `icon={null}` variant (no icon column).
fn info_row(ui: &mut Ui<'_>, colors: &RowColors, icon_name: Option<IconName>, text: &str, medium: bool) {
    ui.row()
        .h(32.0)
        .w_fill()
        .items_center()
        .gap(10.0)
        .px(10.0)
        .children(|ui| {
            if let Some(name) = icon_name {
                crate::shell::icon_name(ui, name, 16.0, colors.icon);
            }
            let el = ui
                .text(text.to_string())
                .text_size(13.0)
                .text_color(colors.label)
                .truncate();
            if medium {
                el.font_medium();
            }
        });
}

/// `ActionRow`/`LinkRow` — full-width clickable panel row
/// (`h-8 rounded-lg px-2.5 gap-2.5`, hover surface). Returns clicked.
fn action_row(
    ui: &mut Ui<'_>,
    colors: &RowColors,
    icon_name: IconName,
    label: &str,
    disabled: bool,
) -> bool {
    let row = ui
        .row()
        .h(32.0)
        .w_fill()
        .items_center()
        .gap(10.0)
        .px(10.0)
        .rounded(8.0)
        .when(!disabled, |r| r.hover(|s| s.bg(colors.hover)))
        .when(disabled, |r| r.opacity(0.64));
    let (_, resp) = row.children_with_response(|ui| {
        crate::shell::icon_name(ui, icon_name, 16.0, colors.icon);
        ui.text(label.to_string())
            .text_size(13.0)
            .font_medium()
            .text_color(colors.label)
            .truncate();
    });
    if !disabled && resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    !disabled && resp.clicked()
}

/// `IconAction` — small icon-only panel action.
fn icon_action(ui: &mut Ui<'_>, colors: &RowColors, icon_name: IconName, disabled: bool) -> bool {
    let row = ui
        .row()
        .w(24.0)
        .h(24.0)
        .items_center()
        .justify_center()
        .rounded(6.0)
        .when(!disabled, |r| r.hover(|s| s.bg(colors.hover)))
        .when(disabled, |r| r.opacity(0.64));
    let (_, resp) = row.children_with_response(|ui| {
        crate::shell::icon_name(ui, icon_name, 14.0, colors.icon);
    });
    if !disabled && resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    !disabled && resp.clicked()
}

/// `CardSection` — `px-2 pt-2 pb-2.5` with a `border-t
/// border-border/65` divider row when separated (cpui has no
/// one-sided border; a 1px hairline row renders the same line).
fn card_section(
    ui: &mut Ui<'_>,
    colors: &RowColors,
    title: &str,
    show_heading: bool,
    separated: bool,
    actions: impl FnOnce(&mut Ui<'_>),
    body: impl FnOnce(&mut Ui<'_>),
) {
    if separated {
        ui.column().w_fill().h(1.0).bg(colors.border);
    }
    ui.column().w_fill().px(8.0).pt(8.0).pb(10.0).children(|ui| {
        if show_heading {
            ui.row()
                .w_fill()
                .min_h(32.0)
                .items_center()
                .justify_between()
                .gap(8.0)
                .px(10.0)
                .children(|ui| {
                    ui.text(title.to_string())
                        .text_size(11.0)
                        .font_medium()
                        .text_color(colors.meta)
                        .truncate();
                    ui.row().gap(4.0).items_center().children(actions);
                });
        }
        ui.column().w_fill().children(body);
    });
}

/// `usageHasContent` — any non-null `used_percent` window anywhere.
fn usage_has_content(report: &UsageQuotaReport) -> bool {
    report
        .providers
        .iter()
        .flat_map(|p| p.windows.iter())
        .any(|w| w.used_percent.is_some())
        || report
            .hubs
            .iter()
            .flat_map(|h| h.accounts.iter())
            .flat_map(|a| a.windows.iter())
            .any(|w| w.used_percent.is_some())
}

/// `UsageRows` — one muted row per non-null percent window.
fn usage_rows(ui: &mut Ui<'_>, colors: &RowColors, report: &UsageQuotaReport) {
    for provider in &report.providers {
        for window in &provider.windows {
            let Some(pct) = window.used_percent else { continue };
            let label = match &window.label {
                Some(l) if !l.is_empty() => {
                    format!("{} · {} — {}% used", provider.provider, l, pct.round())
                }
                _ => format!("{} — {}% used", provider.provider, pct.round()),
            };
            info_row(ui, colors, None, &label, false);
        }
    }
    for hub in &report.hubs {
        for account in &hub.accounts {
            for window in &account.windows {
                let Some(pct) = window.used_percent else { continue };
                let mut label = account
                    .provider
                    .clone()
                    .or_else(|| hub.id.clone())
                    .unwrap_or_else(|| "hub".to_string());
                if let Some(acct) = &account.account {
                    if !acct.is_empty() {
                        label.push_str(&format!(" · {acct}"));
                    }
                }
                if let Some(l) = &window.label {
                    if !l.is_empty() {
                        label.push_str(&format!(" · {l}"));
                    }
                }
                label.push_str(&format!(" — {}% used", pct.round()));
                info_row(ui, colors, None, &label, false);
            }
        }
    }
}

/// `ShowMoreButton` row. Returns clicked.
fn show_more_row(ui: &mut Ui<'_>, colors: &RowColors, remaining: usize, expanded: bool) -> bool {
    let label = if expanded {
        "Show less".to_string()
    } else {
        format!("Show {remaining} more")
    };
    action_row(ui, colors, IconName::ChevronDown, &label, false)
}

/// `InfoRow` with `text-muted-foreground` content — `GitChangesRows`
/// and the git error rows use muted where plain `InfoRow` inherits
/// the panel text class.
fn info_row_meta(ui: &mut Ui<'_>, colors: &RowColors, icon_name: Option<IconName>, text: &str) {
    ui.row()
        .h(32.0)
        .w_fill()
        .items_center()
        .gap(10.0)
        .px(10.0)
        .children(|ui| {
            if let Some(name) = icon_name {
                crate::shell::icon_name(ui, name, 16.0, colors.icon);
            }
            ui.text(text.to_string())
                .text_size(13.0)
                .text_color(colors.meta)
                .truncate();
        });
}

/// `LinkRow` — the clickable panel row whose content is a primary
/// span plus an optional muted suffix (`#123` / `· time`). Same
/// metrics as `action_row` minus the medium weight. Returns clicked.
fn link_row(
    ui: &mut Ui<'_>,
    colors: &RowColors,
    icon_name: IconName,
    primary: &str,
    meta: Option<&str>,
) -> bool {
    let row = ui
        .row()
        .h(32.0)
        .w_fill()
        .items_center()
        .gap(10.0)
        .px(10.0)
        .rounded(8.0)
        .hover(|s| s.bg(colors.hover));
    let (_, resp) = row.children_with_response(|ui| {
        crate::shell::icon_name(ui, icon_name, 16.0, colors.icon);
        ui.row()
            .w_fill()
            .min_w(0.0)
            .items_center()
            .gap(4.0)
            .children(|ui| {
                ui.text(primary.to_string())
                    .text_size(13.0)
                    .text_color(colors.label)
                    .truncate();
                if let Some(meta) = meta {
                    ui.text(meta.to_string())
                        .text_size(13.0)
                        .text_color(colors.meta)
                        .truncate();
                }
            });
    });
    if resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    resp.clicked()
}

/// The card composition. `canvas_rect` is the canvas container's
/// window-absolute rect; `trigger_rect` the header trigger's (the
/// popover anchor).
#[allow(clippy::too_many_arguments)]
pub fn workspace_context_card(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    panel: &mut PanelState,
    input: &ContextCardInput<'_>,
    canvas_rect: cpui::Rect,
    trigger_rect: cpui::Rect,
    dark: bool,
    now_ms: u64,
    // Popover-mode light-dismiss — the TS Popover `onOpenChange(false)`
    // → `setContextCardOpen(scope, false)` path. The caller clears the
    // persisted open flag when set.
    close_requested: &std::cell::Cell<bool>,
) {
    let placement = resolve_placement(canvas_rect.w, canvas_rect.h, 0.0);
    let available_height = placement
        .map(|(_, _, _, h)| h)
        .unwrap_or((canvas_rect.h - CONTEXT_CARD_GAP * 2.0).max(0.0));

    let colors = row_colors(ui, dark);
    let machine = input.machine.to_string();

    // `relatedAgents` — same workspace, not the card's pane.
    let related: Vec<AgentInfo> = match input.workspace {
        Some(ws) => input
            .agents
            .iter()
            .filter(|a| {
                a.workspace_id.as_deref() == ws.workspace_id.as_deref()
                    && a.pane_id.as_deref() != input.pane.pane_id.as_deref()
            })
            .cloned()
            .collect(),
        None => Vec::new(),
    };
    let ws_id = input
        .workspace
        .and_then(|w| w.workspace_id.clone())
        .unwrap_or_default();
    let directory = input
        .agent
        .and_then(|a| a.foreground_cwd.clone().or_else(|| a.cwd.clone()))
        .or_else(|| input.pane.foreground_cwd.clone().or_else(|| input.pane.cwd.clone()));

    // Store-backed slices (`machineStatusSlice` mapping inline).
    let automations_state = panel.data.automations().state(&machine).cloned();
    let conversations_state = panel.data.conversations().state(&machine).cloned();
    let usage_state = panel.data.usage().state(&machine).cloned();

    let automations_ready = matches!(
        automations_state.as_ref().and_then(|s| s.status.as_ref()),
        Some(AutomationsMachineStatus::Ready { .. })
    );
    let automations: Vec<AutomationsTask> = if automations_ready {
        automations_state
            .as_ref()
            .map(|s| {
                s.tasks
                    .iter()
                    .filter(|t| {
                        t.destination.pane_id.as_deref() == input.pane.pane_id.as_deref()
                            || (!ws_id.is_empty()
                                && t.destination.surface.as_deref()
                                    == Some(format!("workspace {ws_id}").as_str()))
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let past_sessions: Vec<ConversationsSession> = if matches!(
        conversations_state.as_ref().and_then(|s| s.status.as_ref()),
        Some(ConversationsMachineStatus::Ready { .. })
    ) {
        let mut v: Vec<ConversationsSession> = conversations_state
            .as_ref()
            .map(|s| {
                s.sessions
                    .iter()
                    .filter(|s| {
                        (s.live.as_ref().and_then(|l| l.pane_id.as_deref())
                            == input.pane.pane_id.as_deref()
                            || (directory.is_some() && s.cwd.as_deref() == directory.as_deref()))
                            && s.live.as_ref().and_then(|l| l.pane_id.as_deref())
                                != input.pane.pane_id.as_deref()
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by(|a, b| {
            b.last_event_at
                .as_deref()
                .unwrap_or("")
                .cmp(a.last_event_at.as_deref().unwrap_or(""))
        });
        v.truncate(SESSION_PREVIEW_COUNT);
        v
    } else {
        Vec::new()
    };

    let usage_ready = matches!(
        usage_state.as_ref().and_then(|s| s.status.as_ref()),
        Some(UsageMachineStatus::Ready { .. })
    ) && usage_state
        .as_ref()
        .and_then(|s| s.quota.as_ref())
        .map(usage_has_content)
        .unwrap_or(false);

    // `visibility` — resolved per frame from the persisted diff store.
    let visibility = items::resolve_visibility(&crate::local_storage::LocalStorage::load());
    let vis = |id: &str| {
        visibility
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, v)| *v)
            .unwrap_or(true)
    };

    // `useContextCardData` — the plugin slices stay enabled only for
    // item-visible sections; git status is the repo-root source for
    // scripts/checkpoints so it runs while any of the three is on.
    let pane_id = input.pane.pane_id.clone().unwrap_or_default();
    if !pane_id.is_empty() {
        panel.data.ensure_context_card_data(
            bridge,
            &machine,
            &pane_id,
            (vis("git"), vis("scripts"), vis("checkpoints")),
            now_ms,
        );
    }
    let git_state = if pane_id.is_empty() {
        GitStatusState::Loading
    } else {
        panel.data.card_git_status(&machine, &pane_id)
    };
    let git_ready = !matches!(git_state, GitStatusState::Loading);
    let git_report = if pane_id.is_empty() {
        None
    } else {
        panel.data.card_git_report(&machine, &pane_id)
    };
    let repo_root = git_report
        .as_ref()
        .map(|r| r.repo.root.clone())
        .filter(|r| !r.is_empty());
    let pr = if vis("git") && !pane_id.is_empty() {
        panel
            .data
            .card_pr(&machine, &pane_id, now_ms)
            .and_then(|r| r.pr)
    } else {
        None
    };
    let project = repo_root.as_deref().and_then(|root| {
        panel.data.card_project(&machine, root, now_ms)
    });
    let scripts = match (&project, &repo_root) {
        (Some(p), Some(root)) => panel
            .data
            .card_scripts(&machine, &p.id, root, now_ms),
        _ => None,
    };
    let checkpoints = repo_root.as_deref().and_then(|root| {
        panel.data.card_checkpoints(&machine, root, now_ms)
    });
    let plugin = CardPluginData {
        git_state,
        pr,
        project,
        repo_root,
        scripts,
        checkpoints,
    };

    // density = full (recorded diff) — every `allowed` rung passes.
    let shows = CardShows {
        workspace: vis("workspace"),
        git: vis("git") && git_ready,
        scripts: vis("scripts")
            && plugin.project.is_some()
            && plugin.scripts.as_ref().is_some_and(|s| !s.is_empty()),
        checkpoints: vis("checkpoints")
            && plugin.checkpoints.as_ref().is_some_and(|c| !c.is_empty()),
        automations: vis("automations") && automations_ready && !automations.is_empty(),
        agents: vis("agents") && (!related.is_empty() || !past_sessions.is_empty()),
        usage: vis("usage") && usage_ready,
    };
    // `prior` — a content section renders before Agents/Usage/Actions.
    let prior = shows.workspace
        || shows.git
        || shows.scripts
        || shows.checkpoints
        || shows.automations
        || shows.agents
        || shows.usage;

    let menu_pos_key = format!("cc-items-menu:{}",input.scope);
    let expand_key = format!("cc-show-agents:{}", input.scope);
    // Keyed `ui.local` slots are parent-path-scoped, so every read and
    // write happens here at the card's top level; nested rows signal
    // through the cells and the writes apply after the card renders.
    let menu_pos: Option<(f32, f32)> = ui.local(&menu_pos_key, || None);
    let show_all_agents: bool = ui.local(&expand_key, || false);
    let menu_request: std::cell::Cell<Option<(f32, f32)>> = std::cell::Cell::new(None);
    let expand_toggle = std::cell::Cell::new(false);

    let card_bg = {
        // Colors hoist out of the overlay closures (they borrow `ui`).
        let t = ui.theme();
        (t.surface, t.border)
    };
    let card = |ui: &mut Ui<'_>| {
        let (_, card_resp) = ui
            .column()
            .w(CONTEXT_CARD_WIDTH)
            .max_h(available_height.max(160.0))
            .bg(card_bg.0)
            .rounded(16.0)
            .border(1.0, card_bg.1)
            .children_with_response(|ui| {
                // `ui.scroll` ignores content size only while its
                // max is infinite — give it the card's available
                // height so it hugs content up to the cap (canonical
                // `maxHeight` on the aside) instead of collapsing.
                ui.scroll()
                    .w_fill()
                    .max_h(available_height)
                    .children(|ui| {
                    ui.column().w_fill().children(|ui| {
                        card_body(
                            ui,
                            bridge,
                            panel,
                            input,
                            &colors,
                            &related,
                            &past_sessions,
                            &automations,
                            &usage_state,
                            &shows,
                            &plugin,
                            prior,
                            show_all_agents,
                            &expand_toggle,
                            &menu_request,
                            now_ms,
                        );
                    });
                });
            });
        // `onCardContextMenu` — right-clicking the card opens the same
        // items menu at the pointer.
        if card_resp.secondary_clicked() {
            if let Some((px, py)) = ui.pointer() {
                menu_request.set(Some((px, py)));
            }
        }
    };

    match placement {
        Some((right, top, width, _height)) => {
            // Inline aside — `absolute` at the canvas's top-right.
            let x = canvas_rect.x + canvas_rect.w - right - width;
            let y = canvas_rect.y + top;
            ui.overlay(cpui::Place::Exact(x, y)).children(card);
        }
        None => {
            // Popover anchored below the header trigger, end-aligned.
            // Outside-press closes it (the TS Popover
            // `onOpenChange(false)` path) — a fill layer under the card
            // catches the press.
            ui.overlay(cpui::Place::Fill).children(|ui| {
                let (_, dismiss) = ui.column().w_fill().h_fill().children_with_response(|_| {});
                if dismiss.clicked() {
                    close_requested.set(true);
                }
            });
            ui.overlay(cpui::Place::Anchored {
                anchor: trigger_rect,
                side: Side::Bottom,
                align: Align::End,
                gap: cpui::FLOAT_GAP,
            })
            .children(card);
        }
    }

    // Apply the row-signalled state writes at the same depth as the
    // reads above (parent-path-scoped slots).
    if expand_toggle.get() {
        ui.local_mut(&expand_key, || false, |v: &mut bool| *v = !*v);
    }
    if let Some(pos) = menu_request.get() {
        ui.local_mut(&menu_pos_key, || None, move |v: &mut Option<(f32, f32)>| {
            *v = Some(pos);
        });
    }

    // Items-visibility menu — opened from the footer row.
    if let Some((mx, my)) = menu_pos {
        if render_items_menu(ui, mx, my) {
            ui.local_mut(&menu_pos_key, || None, |v: &mut Option<(f32, f32)>| *v = None);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn card_body(
    ui: &mut Ui<'_>,
    bridge: &BridgeHost,
    panel: &mut PanelState,
    input: &ContextCardInput<'_>,
    colors: &RowColors,
    related: &[AgentInfo],
    past_sessions: &[ConversationsSession],
    automations: &[AutomationsTask],
    usage_state: &Option<crate::usage::UsageMachineState>,
    shows: &CardShows,
    plugin: &CardPluginData,
    prior: bool,
    show_all_agents: bool,
    expand_toggle: &std::cell::Cell<bool>,
    menu_request: &std::cell::Cell<Option<(f32, f32)>>,
    now_ms: u64,
) {
    let machine = input.machine.to_string();
    let scope = input.scope.to_string();
    let pane = input.pane;
    let agent = input.agent;
    let workspace = input.workspace;
    let branch = input.branch;

    let state_label = match agent {
        Some(a) => agent_state_label(a),
        None => agent_status_label(pane.agent_status.as_deref()),
    };
    let aux_labels = agent.map(agent_aux_state_labels).unwrap_or_default();
    let title = match agent {
        Some(a) => agent_work_target(a, Some(pane)).unwrap_or_else(|| agent_display_name(a)),
        None => pane_title(pane),
    };
    let ws_title = workspace.map(|ws| workspace_title(ws, branch));
    let directory = agent
        .and_then(|a| a.foreground_cwd.clone().or_else(|| a.cwd.clone()))
        .or_else(|| pane.foreground_cwd.clone().or_else(|| pane.cwd.clone()));

    /* ---- Workspace: identity rows only (heading-less first section) */
    if shows.workspace {
        card_section(ui, colors, "Workspace", false, false, |_| {}, |ui| {
            let known = pane.agent.is_some() && is_known_agent_status(pane.agent_status.as_deref());
            if agent.is_some() || known {
                let mut line = state_label.clone();
                if !aux_labels.is_empty() {
                    line.push_str(&format!(" · {}", aux_labels.join(" · ")));
                }
                info_row(ui, colors, Some(IconName::Circle), &line, false);
            }
            if let Some(a) = agent {
                let mut line = agent_display_name(a);
                if let Some(kind) = &a.agent {
                    if agent_display_name(a) != *kind {
                        line.push_str(&format!(" · {kind}"));
                    }
                }
                info_row(ui, colors, Some(IconName::Cpu), &line, false);
            }
            info_row(ui, colors, Some(IconName::Modules), &title, true);
            if let Some(dir) = &directory {
                info_row(ui, colors, Some(IconName::FolderOpen), dir, false);
            }
            if let Some(wst) = &ws_title {
                info_row(ui, colors, Some(IconName::Modules), wst, true);
            }
            if let Some(b) = branch {
                if ws_title.as_deref() != Some(b) {
                    info_row(ui, colors, Some(IconName::GitBranch), b, false);
                }
            }
            if input.show_machine {
                info_row(ui, colors, Some(IconName::Monitor), input.machine_label, false);
            }
            if let Some(ws) = workspace {
                let tabs = ws.tab_count.as_ref().and_then(|n| n.as_f64()).unwrap_or(0.0) as usize;
                let panes = ws.pane_count.as_ref().and_then(|n| n.as_f64()).unwrap_or(0.0) as usize;
                let line = format!(
                    "{} tab{} · {} pane{}",
                    tabs,
                    if tabs == 1 { "" } else { "s" },
                    panes,
                    if panes == 1 { "" } else { "s" },
                );
                info_row(ui, colors, None, &line, false);
            }
        });
    }

    /* ---- Version Control: branch, change counts, PR — summary rows
        with a link into the docked git surface. ---- */
    if shows.git {
        let open_git_surface = std::cell::Cell::new(false);
        card_section(
            ui,
            colors,
            "Version Control",
            true,
            shows.workspace,
            |ui| {
                // `FolderGit2Icon` → `FileGit` (icon-ledger approximation,
                // same glyph the Actions "Source Control" row uses).
                if icon_action(ui, colors, IconName::FileGit, false) {
                    open_git_surface.set(true);
                }
            },
            |ui| {
                match &plugin.git_state {
                    GitStatusState::Ready { status } => {
                        let branch = if status.branch.detached {
                            format!("{} (detached)", status.branch.name)
                        } else {
                            status.branch.name.clone()
                        };
                        info_row(ui, colors, Some(IconName::GitBranch), &branch, false);
                        // `GitChangesRows` — muted `n conflicted · n
                        // staged · n unstaged · n untracked` summary.
                        let c = &status.changes;
                        let mut parts: Vec<String> = Vec::new();
                        if c.conflicted > 0.0 {
                            parts.push(format!("{} conflicted", c.conflicted as i64));
                        }
                        if c.staged > 0.0 {
                            parts.push(format!("{} staged", c.staged as i64));
                        }
                        if c.unstaged > 0.0 {
                            parts.push(format!("{} unstaged", c.unstaged as i64));
                        }
                        if c.untracked > 0.0 {
                            parts.push(format!("{} untracked", c.untracked as i64));
                        }
                        let line = if parts.is_empty() {
                            "working tree clean".to_string()
                        } else {
                            parts.join(" · ")
                        };
                        info_row_meta(ui, colors, None, &line);
                        let ahead = status.branch.ahead.unwrap_or(0.0);
                        let behind = status.branch.behind.unwrap_or(0.0);
                        if status.branch.upstream.is_some() && (ahead > 0.0 || behind > 0.0) {
                            let mut line = String::new();
                            if ahead > 0.0 {
                                line.push_str(&format!("↑{} ", ahead as i64));
                            }
                            if behind > 0.0 {
                                line.push_str(&format!("↓{}", behind as i64));
                            }
                            info_row_meta(ui, colors, None, &line);
                        }
                    }
                    GitStatusState::RepoError { detail, .. } => {
                        info_row_meta(ui, colors, None, &format!("git error: {detail}"));
                    }
                    GitStatusState::Unavailable { detail, .. } => {
                        info_row_meta(
                            ui,
                            colors,
                            None,
                            &format!("git status unavailable: {detail}"),
                        );
                    }
                    GitStatusState::Loading => {}
                }
                if let Some(pr) = &plugin.pr {
                    // `GitPullRequestIcon` → `Compare` (icon-ledger
                    // approximation — no PR glyph in the cpui set).
                    let draft = if pr.is_draft { " (draft)" } else { "" };
                    let title = format!("#{} {}{}", pr.number as i64, pr.title, draft);
                    if link_row(ui, colors, IconName::Compare, &title, None) {
                        open_git_surface.set(true);
                    }
                }
            },
        );
        if open_git_surface.get() {
            if let Some(pid) = &pane.pane_id {
                panel
                    .store
                    .open_surface(&scope, crate::right_panel::RightPanelSurface::git(pid));
            }
        }
    }

    /* ---- Project scripts: run rows into the pane's project repo. ---- */
    if shows.scripts {
        let open_scripts_surface = std::cell::Cell::new(false);
        let scripts_key = format!("cc-show-scripts:{}", input.scope);
        let show_all_scripts: bool = ui.local(&scripts_key, || false);
        let scripts_expand = std::cell::Cell::new(false);
        let run_script = std::cell::Cell::new(None::<String>);
        let project_id = plugin.project.as_ref().map(|p| p.id.clone());
        let run_repo = if plugin.project.as_ref().is_some_and(|p| p.repos.len() > 1) {
            plugin.repo_root.clone()
        } else {
            None
        };
        let scripts: &[ProjectScript] = plugin.scripts.as_deref().unwrap_or(&[]);
        let visible: &[ProjectScript] = if show_all_scripts {
            scripts
        } else {
            &scripts[..scripts.len().min(SCRIPT_PREVIEW_COUNT)]
        };
        card_section(
            ui,
            colors,
            "Project scripts",
            true,
            shows.workspace || shows.git,
            |ui| {
                // `FileTerminalIcon` → `Terminal` (icon-ledger
                // approximation); canonical renders the action only
                // when `data.project` resolved.
                if plugin.project.is_some()
                    && icon_action(ui, colors, IconName::Terminal, false)
                {
                    open_scripts_surface.set(true);
                }
            },
            |ui| {
                for script in visible {
                    let run_name = script.name.clone();
                    ui.row()
                        .h(32.0)
                        .w_fill()
                        .items_center()
                        .gap(10.0)
                        .px(10.0)
                        .children(|ui| {
                            crate::shell::icon_name(ui, IconName::Play, 16.0, colors.icon);
                            ui.column().w_fill().children(|ui| {
                                ui.text(script.name.clone())
                                    .text_size(13.0)
                                    .text_color(colors.label)
                                    .truncate();
                                ui.text(script.command.clone())
                                    .text_size(11.0)
                                    .text_color(colors.meta)
                                    .truncate();
                            });
                            // `disabled={busyScript !== null}` — any
                            // in-flight run disables every row action.
                            let any_busy = project_id.as_deref().is_some_and(|pid| {
                                scripts.iter().any(|s| {
                                    panel
                                        .data
                                        .card_script_busy(&machine, pid, &s.name)
                                })
                            });
                            if icon_action(ui, colors, IconName::Play, any_busy) {
                                run_script.set(Some(run_name.clone()));
                            }
                        });
                }
                if scripts.len() > SCRIPT_PREVIEW_COUNT
                    && show_more_row(
                        ui,
                        colors,
                        scripts.len() - SCRIPT_PREVIEW_COUNT,
                        show_all_scripts,
                    )
                {
                    scripts_expand.set(true);
                }
            },
        );
        if let Some(surface) = crate::right_panel::RightPanelSurface::for_kind("scripts") {
            if open_scripts_surface.get() {
                panel.store.open_surface(&scope, surface);
            }
        }
        if let Some(name) = run_script.take() {
            if let Some(pid) = project_id.as_deref() {
                panel.data.card_script_run(
                    bridge,
                    &machine,
                    pid,
                    &name,
                    run_repo.clone(),
                );
            }
        }
        if scripts_expand.get() {
            ui.local_mut(&scripts_key, || false, |v: &mut bool| *v = !*v);
        }
    }

    /* ---- Checkpoints: recent entries; rows open the docked surface. ---- */
    if shows.checkpoints {
        let open_checkpoints_surface = std::cell::Cell::new(false);
        let checkpoints: &[CheckpointEntry] = plugin.checkpoints.as_deref().unwrap_or(&[]);
        card_section(
            ui,
            colors,
            "Checkpoints",
            true,
            shows.workspace || shows.git || shows.scripts,
            |ui| {
                if icon_action(ui, colors, IconName::History, false) {
                    open_checkpoints_surface.set(true);
                }
            },
            |ui| {
                for entry in checkpoints {
                    let label = entry.label.clone().unwrap_or_else(|| entry.kind.clone());
                    // `formatRowTime` — `checkpoints::format_time`
                    // renders the ISO row time; unparseable input
                    // passes through like the TS fallback.
                    let time = crate::checkpoints::format_time(Some(&entry.created_at));
                    let meta = format!(" · {time}");
                    if link_row(
                        ui,
                        colors,
                        IconName::History,
                        &label,
                        Some(meta.as_str()),
                    ) {
                        open_checkpoints_surface.set(true);
                    }
                }
            },
        );
        if open_checkpoints_surface.get() {
            panel.store.open_surface(
                &scope,
                crate::right_panel::RightPanelSurface::checkpoints(pane.pane_id.as_deref()),
            );
        }
    }

    /* ---- Automations: pane/workspace-bound tasks ---- */
    if shows.automations {
        let mut run_now: Option<String> = None;
        let mut toggle: Option<(String, bool)> = None;
        // Shared by the heading-action and row-edit closures — both
        // borrow it, so a Cell keeps the borrows disjoint.
        let open_automations = std::cell::Cell::new(false);
        card_section(
            ui,
            colors,
            "Automations",
            true,
            shows.workspace || shows.git || shows.scripts || shows.checkpoints,
            |ui| {
                if icon_action(ui, colors, IconName::CalendarCheck, false) {
                    open_automations.set(true);
                }
            },
            |ui| {
                for task in automations {
                    let detail = {
                        let mut d = automations_schedule_summary(&task.schedule);
                        if task.enabled {
                            if let Some(next) = &task.next_run_at {
                                d.push_str(&format!(
                                    " · next {}",
                                    crate::automations::format_time(Some(next))
                                ));
                            }
                        } else {
                            d.push_str(" · paused");
                        }
                        d
                    };
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(10.0)
                        .px(10.0)
                        .py(4.0)
                        .children(|ui| {
                            crate::shell::icon_name(ui, IconName::CalendarCheck, 16.0, colors.icon);
                            ui.column().w_fill().children(|ui| {
                                ui.text(task.name.clone())
                                    .text_size(13.0)
                                    .text_color(colors.label)
                                    .truncate();
                                ui.text(detail).text_size(11.0).text_color(colors.meta).truncate();
                            });
                            ui.row().gap(2.0).items_center().children(|ui| {
                                if task.schedule.kind != "webhook"
                                    && icon_action(ui, colors, IconName::Play, false)
                                {
                                    run_now = Some(task.task_id.clone());
                                }
                                if icon_action(ui, colors, IconName::Edit, false) {
                                    open_automations.set(true);
                                }
                                if switch(ui, task.enabled) {
                                    toggle = Some((task.task_id.clone(), !task.enabled));
                                }
                            });
                        });
                }
            },
        );
        if open_automations.get() {
            if let Some(surface) = crate::right_panel::RightPanelSurface::for_kind("automations") {
                panel.store.open_surface(&scope, surface);
            }
        }
        if let Some(task_id) = run_now {
            panel.data.automations_action(
                bridge,
                &machine,
                &format!("click:Run now:{task_id}"),
                now_ms,
            );
        }
        if let Some((task_id, enabled)) = toggle {
            let verb = if enabled { "Enable" } else { "Disable" };
            panel.data.automations_action(
                bridge,
                &machine,
                &format!("click:{verb}:{task_id}"),
                now_ms,
            );
        }
    }

    /* ---- Agents: related live agents + past sessions ---- */
    if shows.agents {
        let show_all = show_all_agents;
        let mut focus_pane: Option<String> = None;
        let mut open_conversations = false;
        card_section(ui, colors, "Agents", true, prior, |_| {}, |ui| {
            let rows: &[AgentInfo] = if show_all {
                related
            } else {
                &related[..related.len().min(AGENT_PREVIEW_COUNT)]
            };
            for a in rows {
                let label = format!(
                    "{} · {}",
                    agent_work_target(a, None).unwrap_or_else(|| agent_display_name(a)),
                    agent_state_label(a),
                );
                if action_row(ui, colors, IconName::Circle, &label, false) {
                    if let Some(pid) = &a.pane_id {
                        focus_pane = Some(pid.clone());
                    }
                }
            }
            if related.len() > AGENT_PREVIEW_COUNT
                && show_more_row(ui, colors, related.len() - AGENT_PREVIEW_COUNT, show_all)
            {
                expand_toggle.set(true);
            }
            for s in past_sessions {
                let label = format!(
                    "{} · {} · {}",
                    s.provider,
                    s.session_id,
                    crate::conversations::format_time(s.last_event_at.as_deref()),
                );
                if action_row(ui, colors, IconName::History, &label, false) {
                    open_conversations = true;
                }
            }
        });
        if let Some(pid) = focus_pane {
            let _ = bridge.rpc(&machine, "pane.focus", serde_json::json!({"pane_id": pid}));
        }
        if open_conversations {
            if let Some(surface) = crate::right_panel::RightPanelSurface::for_kind("conversations") {
                panel.store.open_surface(&scope, surface);
            }
        }
    }

    /* ---- Usage: provider quota windows ---- */
    if shows.usage {
        card_section(ui, colors, "Usage", true, prior, |_| {}, |ui| {
            if let Some(report) = usage_state.as_ref().and_then(|s| s.quota.as_ref()) {
                usage_rows(ui, colors, report);
            }
        });
    }

    /* ---- Actions: the card's direct operations ---- */
    let mut open_git = false;
    let mut open_checkpoints = false;
    let mut copy_pane = false;
    let mut copy_ws = false;
    let mut prompt = false;
    let mut details = false;
    card_section(ui, colors, "Actions", true, prior, |_| {}, |ui| {
        let is_agent = agent.is_some() || pane.agent.is_some();
        if is_agent && action_row(ui, colors, IconName::MessageSquare, "Prompt agent…", false) {
            prompt = true;
        }
        if action_row(ui, colors, IconName::Info, "Details…", false) {
            details = true;
        }
        if action_row(ui, colors, IconName::FileGit, "Source Control", false) {
            open_git = true;
        }
        if action_row(ui, colors, IconName::History, "Checkpoints", false) {
            open_checkpoints = true;
        }
        if action_row(ui, colors, IconName::Copy, "Copy pane ID", false) {
            copy_pane = true;
        }
        if workspace.is_some() && action_row(ui, colors, IconName::Copy, "Copy workspace ID", false) {
            copy_ws = true;
        }
    });
    if prompt {
        if let Some(pid) = &pane.pane_id {
            // `PaneMessageDialog` — the ⋯ menu's Prompt agent… path;
            // `(pane_id, is_agent, agent, machine)`.
            let agent_kind = pane.agent.clone().unwrap_or_default();
            *bridge.message.borrow_mut() =
                Some((pid.clone(), true, agent_kind, machine.clone()));
        }
    }
    if details {
        if let Some(pid) = &pane.pane_id {
            panel
                .store
                .open_surface(&scope, crate::right_panel::RightPanelSurface::agent_details(pid));
        }
    }
    if open_git {
        if let Some(pid) = &pane.pane_id {
            panel
                .store
                .open_surface(&scope, crate::right_panel::RightPanelSurface::git(pid));
        }
    }
    if open_checkpoints {
        panel.store.open_surface(
            &scope,
            crate::right_panel::RightPanelSurface::checkpoints(pane.pane_id.as_deref()),
        );
    }
    if copy_pane {
        if let Some(pid) = &pane.pane_id {
            ui.copy_text(pid);
        }
    }
    if copy_ws {
        if let Some(ws) = workspace {
            if let Some(id) = &ws.workspace_id {
                ui.copy_text(id);
            }
        }
    }

    /* ---- "Choose what to show" footer (T3 ThreadDetailsPanel) — opens
        the items menu at the pointer. Recorded diff: renders
        unconditionally; the TS shows it only when every section above
        collapsed empty. ---- */
    if action_row(ui, colors, IconName::Settings, "Choose what to show", false) {
        if let Some((px, py)) = ui.pointer() {
            menu_request.set(Some((px, py)));
        }
    }
}

/// `Switch` — the `components/ui/switch.tsx` track/thumb control,
/// hand-rolled here (the ported renderer is manifest-driven). Returns
/// clicked; the caller applies the inversion.
fn switch(ui: &mut Ui<'_>, checked: bool) -> bool {
    let t = ui.theme();
    // `data-checked:bg-primary` — the T3 primary token (theme.accent
    // is the engine mapping of the same hue).
    let primary = crate::tokens::tokens(t.is_dark()).primary;
    let mut track = ui
        .row()
        .w(30.0)
        .h(18.0)
        .p(2.0)
        .rounded_full()
        .items_center();
    track = if checked { track.bg(primary).justify_end() } else { track.bg(t.muted) };
    let (_, resp) = track.children_with_response(|ui| {
        ui.column().w(14.0).h(14.0).rounded_full().bg(t.background);
    });
    if resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    resp.clicked()
}

/// The items-visibility menu — checkbox rows per `DETAILS_CARD_ITEMS`,
/// persisted as diff-only overrides through [`items::set_item`].
/// Returns `true` when the menu should close (light-dismiss/Escape);
/// the caller applies the keyed-state write at its own depth.
fn render_items_menu(ui: &mut Ui<'_>, mx: f32, my: f32) -> bool {
    // Light-dismiss layer first (below the menu overlay).
    let mut dismiss_clicked = false;
    ui.overlay(cpui::Place::Fill).children(|ui| {
        let (_, dismiss) = ui.column().w_fill().h_fill().children_with_response(|_| {});
        if dismiss.clicked() {
            dismiss_clicked = true;
        }
    });
    if dismiss_clicked || ui.key_pressed(Key::Escape) {
        return true;
    }
    let dark = ui.theme().is_dark();
    let colors = row_colors(ui, dark);
    let mut writes: Vec<(String, bool)> = Vec::new();
    let (menu_bg, menu_border) = {
        let t = ui.theme();
        (t.surface, t.border)
    };
    ui.overlay(cpui::Place::At(mx, my)).children(|ui| {
        ui.column()
            .w(220.0)
            .bg(menu_bg)
            .rounded(10.0)
            .border(1.0, menu_border)
            .py(4.0)
            .children(|ui| {
                for (id, label, default) in items::DETAILS_CARD_ITEMS.iter() {
                    let visible = items::resolve_visibility(&crate::local_storage::LocalStorage::load())
                        .into_iter()
                        .find(|(i, _)| i == id)
                        .map(|(_, v)| v)
                        .unwrap_or(*default);
                    // `MenuCheckboxItem` — the check glyph occupies the
                    // icon slot only while checked.
                    if visible {
                        if action_row(ui, &colors, IconName::Check, label, false) {
                            writes.push((id.to_string(), false));
                        }
                    } else {
                        // Unchecked rows keep the label aligned with an
                        // empty icon-width spacer.
                        let (_, clicked) = ui
                            .row()
                            .h(32.0)
                            .w_fill()
                            .items_center()
                            .gap(10.0)
                            .px(10.0)
                            .rounded(8.0)
                            .hover(|st| st.bg(colors.hover))
                            .children_with_response(|ui| {
                                ui.column().w(16.0).h(16.0);
                                ui.text(label.to_string())
                                    .text_size(13.0)
                                    .font_medium()
                                    .text_color(colors.label);
                            });
                        if clicked.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if clicked.clicked() {
                            writes.push((id.to_string(), true));
                        }
                    }
                }
            });
    });
    if !writes.is_empty() {
        // One fresh whole-document load for the write batch — the
        // shell.rs settings pattern (`LocalStorage` rewrites the
        // whole document, so a stale instance would clobber keys).
        let mut storage = crate::local_storage::LocalStorage::load();
        for (id, visible) in writes {
            items::set_item(&mut storage, &id, visible);
        }
    }
    false
}
