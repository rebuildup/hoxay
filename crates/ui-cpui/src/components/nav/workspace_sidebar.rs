//! CPUI port of the `SidebarFixture` surface — `src/shell/
//! WorkspaceSidebar.tsx` + `SidebarChrome.tsx` + `WorkspaceRow.tsx` +
//! `AgentRow.tsx` + `MachineFolderHeader` (issue #939, `ui.sidebar`).
//!
//! Spec source: the fixture's prop-driven render — real
//! `collectAgentEntries`/`partitionAgents`/`shelfRows` projections
//! (state-projections), T3 sidebar metrics (`--sidebar-content-inset`
//! 8px, `--sidebar-row-content-inset` 10px, `--control-radius` 8px,
//! topbar 52px, titlebar-content-left 52px), and the observed Web-leg
//! geometry: workspace rows 43.25px, agent rows 45.75px, shelf headers
//! 32px, footer 45px, agent dock capped at 45% of sidebar height with
//! CSS flex-shrink distributed proportional to each shelf's natural
//! height (verified against the `agents` case evidence).
//!
//! Not ported (recorded diffs, #940 application scope): bridge/router
//! wiring, real `SidebarInput` editing, context menus, `AgentHoverCard`
//! tooltips, drag-reorder, machine pill, attention utility item (the
//! fixture's chrome reads the *real* bridge state, which is empty in
//! the harness — the Web leg never renders it either), hover-reveal
//! styling (the `opacity-0` "+" button renders statically, matching
//! the Web DOM), `surface-grain` texture, scroll clipping, selected/
//! hover row fills (no interactive state in the static mount), text
//! truncation/max-widths, and the sidebar's 1px right border (content
//! width approximates to 244px vs the Web 243px — inside tolerance).

use std::collections::{HashMap, HashSet};

use cpui::accesskit::Role;
use cpui::{IconName, Rect, Sizing, Ui};
use protocol_codec::{MachineInfo, SessionSnapshot, WorkspaceInfo};
use serde_json::{json, Map, Value};
use state_projections::{
    agent_aux_state_labels, agent_display_name, agent_organize_key, agent_row_signature,
    agent_shelf_default_expanded, agent_shelf_entry_key, agent_shelf_initial_limit,
    agent_shelf_page, agent_shelf_uncapped, agent_state_label, agent_work_target,
    collect_agent_entries, machine_stale, partition_agents, shelf_rows, short_pane_id,
    workspace_title, AgentListEntry, AgentSection, AgentSections, AGENT_SECTIONS,
};

use super::agent_status::{self, is_agent_kind_name};
use super::overlay::{prop_f32, prop_str, surface};
use crate::manifest::Node;
use crate::mount::MountCx;

/* ------------------------------ metrics ------------------------------- */

const CONTENT_INSET: f32 = 8.0; // --sidebar-content-inset
const ROW_INSET: f32 = 10.0; // --sidebar-row-content-inset
const CONTROL_GAP: f32 = 8.0; // gap-2 / --sidebar-control-gap
const ROW_GAP: f32 = 10.0; // gap-2.5
const CONTROL_RADIUS: f32 = 8.0; // --control-radius
const TOPBAR_H: f32 = 52.0; // --workspace-topbar-height (non-WCO)
const TITLEBAR_CONTENT_LEFT: f32 = 52.0; // controls-left 12 + 28 + 12
const WORKSPACE_ROW_H: f32 = 43.25;
const AGENT_ROW_H: f32 = 45.75;
const SHELF_HEADER_H: f32 = 32.0;
const FOOTER_H: f32 = 45.0; // border 1 + pt 4 + button 32 + pb 8
const DOCK_MAX_FRAC: f32 = 0.45; // max-h-[45%]

/* ------------------------------- fixture ------------------------------ */

struct Fixture {
    machines: Vec<MachineInfo>,
    snapshots: HashMap<String, SessionSnapshot>,
    connection: String,
    query: String,
    collapsed: HashSet<String>,
    active_workspace_id: Option<String>,
    active_machine_id: Option<String>,
    route_pane_id: Option<String>,
    shelves: HashMap<String, bool>,
    organize: Map<String, Value>,
    width: f32,
    is_electron: bool,
}

fn str_list(props: &Value, key: &str) -> Vec<String> {
    props
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_fixture(props: &Value) -> Fixture {
    let machines: Vec<MachineInfo> = props
        .get("machines")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let snapshots: HashMap<String, SessionSnapshot> = props
        .get("snapshots")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| {
                    serde_json::from_value(v.clone())
                        .ok()
                        .map(|s| (k.clone(), s))
                })
                .collect()
        })
        .unwrap_or_default();
    let shelves: HashMap<String, bool> = props
        .get("shelves")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_bool().map(|b| (k.clone(), b)))
                .collect()
        })
        .unwrap_or_default();
    Fixture {
        machines,
        snapshots,
        connection: prop_str(props, "connection").unwrap_or("open").to_string(),
        query: prop_str(props, "query").unwrap_or("").to_string(),
        collapsed: str_list(props, "collapsedMachines").into_iter().collect(),
        active_workspace_id: prop_str(props, "activeWorkspaceId").map(str::to_string),
        active_machine_id: prop_str(props, "activeMachineId").map(str::to_string),
        route_pane_id: prop_str(props, "routePaneId").map(str::to_string),
        shelves,
        organize: props
            .get("organize")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default(),
        width: prop_f32(props, "width").unwrap_or(260.0),
        is_electron: props
            .get("isElectron")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    }
}

fn machine_id(m: &MachineInfo) -> &str {
    m.id.as_deref().unwrap_or("")
}

fn machine_label(m: &MachineInfo) -> String {
    m.label.clone().unwrap_or_default()
}

fn ws_id(ws: &WorkspaceInfo) -> &str {
    ws.workspace_id.as_deref().unwrap_or("")
}

/// JS `Number` → string (`1` not `1.0`).
fn js_num(n: &serde_json::Number) -> String {
    n.as_f64()
        .map(|v| {
            if v.fract() == 0.0 && v.abs() < 1e15 {
                format!("{}", v as i64)
            } else {
                format!("{v}")
            }
        })
        .unwrap_or_default()
}

fn opt_count(n: &Option<serde_json::Number>) -> String {
    n.as_ref().map(js_num).unwrap_or_else(|| "0".into())
}

/* ------------------------------ derived model ------------------------- */

struct Model<'a> {
    /// `(machine, workspaces)` pairs in machine order; stale machines
    /// keep their held snapshot's rows (view.ts semantics — last-known,
    /// non-live data stays visible while the machine is offline).
    workspaces_by_machine: Vec<(&'a MachineInfo, Vec<&'a WorkspaceInfo>)>,
    /// Flat `(machine, workspace)` rows after the search filter.
    filtered: Vec<(&'a MachineInfo, &'a WorkspaceInfo)>,
    grouped: bool,
    searching: bool,
    total_workspaces: usize,
    snapshots_pending: bool,
    agent_sections: AgentSections<'a>,
    /// `agentRowSignature` → occurrence count (pane-id disambiguation).
    signature_counts: HashMap<String, usize>,
    /// `agentShelfEntryKey` of the route-selected agent row.
    route_agent_key: Option<String>,
}

fn section_list<'a, 'b>(
    sections: &'b AgentSections<'a>,
    section: AgentSection,
) -> &'b [AgentListEntry<'a>] {
    match section {
        AgentSection::Attention => &sections.attention,
        AgentSection::Done => &sections.done,
        AgentSection::Working => &sections.working,
        AgentSection::Idle => &sections.idle,
        AgentSection::Snoozed => &sections.snoozed,
        AgentSection::Settled => &sections.settled,
    }
}

fn section_label(section: AgentSection) -> &'static str {
    match section {
        AgentSection::Attention => "Attention",
        AgentSection::Done => "Done",
        AgentSection::Working => "Working",
        AgentSection::Idle => "Idle",
        AgentSection::Snoozed => "Snoozed",
        AgentSection::Settled => "Settled",
    }
}

fn shelf_kind(section: AgentSection) -> Option<&'static str> {
    match section {
        AgentSection::Settled => Some("settled"),
        AgentSection::Snoozed => Some("snoozed"),
        _ => None,
    }
}

fn derive_model<'a>(f: &'a Fixture) -> Model<'a> {
    let stale_ids: HashSet<String> = f
        .machines
        .iter()
        .filter(|m| machine_stale(m.status.as_deref()))
        .map(|m| machine_id(m).to_string())
        .collect();
    let workspaces_by_machine: Vec<(&MachineInfo, Vec<&WorkspaceInfo>)> = f
        .machines
        .iter()
        .map(|m| {
            // Disabled machines are configuration-off, not offline —
            // no rows (matches chrome/sidebar.rs).
            let ws = if m.enabled == Some(false) {
                Vec::new()
            } else {
                f.snapshots
                    .get(machine_id(m))
                    .and_then(|s| s.workspaces.as_deref())
                    .unwrap_or(&[])
                    .iter()
                    .collect()
            };
            (m, ws)
        })
        .collect();

    let searching = !f.query.trim().is_empty();
    let q = f.query.trim().to_lowercase();
    let mut filtered = Vec::new();
    for (m, wss) in &workspaces_by_machine {
        for ws in wss {
            let title = workspace_title(ws, None).to_lowercase();
            let id = ws_id(ws).to_lowercase();
            if q.is_empty() || title.contains(&q) || id.contains(&q) {
                filtered.push((*m, *ws));
            }
        }
    }
    let grouped = !searching && f.machines.len() > 1;
    let total_workspaces: usize = workspaces_by_machine.iter().map(|(_, w)| w.len()).sum();
    // `awaitingFirstSnapshots` — any live machine without a first
    // snapshot suppresses the empty state (view.ts).
    let snapshots_pending = f
        .machines
        .iter()
        .any(|m| !machine_stale(m.status.as_deref()) && !f.snapshots.contains_key(machine_id(m)));

    let empty_branches = HashMap::new();
    let entries = collect_agent_entries(&f.machines, &f.snapshots, &stale_ids, &empty_branches);
    // `routeAgentKey` — resolved against the pre-partition entries,
    // exactly like the fixture.
    let route_agent_key = if f.route_pane_id.is_some() && f.active_machine_id.is_some() {
        entries
            .iter()
            .find(|e| {
                e.machine.id.as_deref() == f.active_machine_id.as_deref()
                    && e.agent.pane_id.as_deref() == f.route_pane_id.as_deref()
            })
            .map(agent_shelf_entry_key)
    } else {
        None
    };
    let unresolved: HashSet<String> = f
        .machines
        .iter()
        .filter(|m| machine_stale(m.status.as_deref()) || !f.snapshots.contains_key(machine_id(m)))
        .map(|m| machine_id(m).to_string())
        .collect();
    let unresolved_opt = if f.machines.is_empty() {
        None
    } else {
        Some(unresolved)
    };
    let partition =
        partition_agents(entries, &f.organize, unresolved_opt.as_ref()).unwrap_or_else(|_| {
            state_projections::AgentPartition {
                sections: AgentSections::default(),
                organize: Map::new(),
            }
        });
    let mut signature_counts: HashMap<String, usize> = HashMap::new();
    for sec in AGENT_SECTIONS {
        for e in section_list(&partition.sections, sec) {
            *signature_counts.entry(agent_row_signature(e)).or_default() += 1;
        }
    }

    Model {
        workspaces_by_machine,
        filtered,
        grouped,
        searching,
        total_workspaces,
        snapshots_pending,
        agent_sections: partition.sections,
        signature_counts,
        route_agent_key,
    }
}

/* ------------------------------ glyphs --------------------------------- */

/// Lucide-class glyph painted into a fixed canvas — the same
/// fault-suppression + asset-count convention as `goto_picker::
/// render_glyph`.
fn glyph(ui: &mut Ui<'_>, cx: &mut MountCx, icon: IconName, size: f32, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(icon, Rect::new(idx, 0.0, size, size), color);
    });
}

/// `AgentIdentityIcon` status marker text — the literal "!"/"?" the
/// Web component renders inside its marker disc/badge, which
/// `textContent` (and therefore every ancestor's accessible name)
/// picks up. `done` renders a check icon (no text); `idle`/`working`
/// render nothing.
fn status_marker(status: Option<&str>) -> &'static str {
    match status.unwrap_or("idle") {
        "blocked" => "!",
        "done" | "idle" | "working" => "",
        _ => "?",
    }
}

/* ---------------------------- chrome header ---------------------------- */

/// `SidebarChromeHeader` — drag-region topbar: brand wordmark button +
/// Electron history back/forward. The machine pill needs route state
/// the fixture never sets; the attention utility reads the real bridge
/// (empty in the harness) — neither renders on the Web leg either.
fn chrome_header(ui: &mut Ui<'_>, cx: &mut MountCx, f: &Fixture) {
    let fg = cx.tokens.sidebar_foreground;
    let muted = cx.tokens.sidebar_muted_foreground;
    // `SidebarTrigger` inside the `md:hidden` wrapper — display:none at
    // the harness viewport, so the Web observer sees no node, but its
    // lucide glyph still lands in `svg.lucide` (asset parity count).
    cx.assets_icon += 1;
    ui.row()
        .w_fill()
        .h(TOPBAR_H)
        .pl(TITLEBAR_CONTENT_LEFT)
        .items_center()
        .children(|ui| {
            // `SidebarBrand` — aria-label "hoxay home".
            surface(ui, Role::Button, "hoxay home", false, false, |ui| {
                ui.row().h(28.0).items_center().children(|ui| {
                    drop(
                        ui.text("hoxay".to_string())
                            .text_size(14.0)
                            .font_semibold()
                            .text_color(fg),
                    );
                });
            });
            if f.is_electron {
                ui.row().items_center().children(|ui| {
                    history_button(ui, cx, true, muted);
                    history_button(ui, cx, false, muted);
                });
            }
        });
}

fn history_button(ui: &mut Ui<'_>, cx: &mut MountCx, back: bool, color: cpui::Color) {
    let (label, icon) = if back {
        ("Go back", IconName::ArrowLeft)
    } else {
        ("Go forward", IconName::ArrowRight)
    };
    // `canNavigateHistory` reads the real router — false in the
    // harness, so the Web buttons render `disabled`.
    surface(ui, Role::Button, label, false, false, |ui| {
        ui.row()
            .w(28.0)
            .h(28.0)
            .items_center()
            .justify_center()
            .children(|ui| {
                glyph(ui, cx, icon, 14.0, color);
            });
    });
}

/* ------------------------------ search row ----------------------------- */

/// The `fixedHeader` block: search `SidebarGroup` + hairline.
fn search_block(ui: &mut Ui<'_>, cx: &mut MountCx, f: &Fixture) {
    let t = cx.tokens;
    let searching = !f.query.trim().is_empty();
    ui.column().w_fill().p(CONTENT_INSET).children(|ui| {
        ui.row()
            .w_fill()
            .h(32.0)
            .items_center()
            .gap(4.0)
            .children(|ui| {
                // Search field container: `h-8 gap-2 rounded-md px-2
                // py-1.5` — flex-1.
                ui.row()
                    .w_fill()
                    .h(32.0)
                    .items_center()
                    .gap(CONTROL_GAP)
                    .px(8.0)
                    .py(6.0)
                    .rounded(CONTROL_RADIUS)
                    .children(|ui| {
                        glyph(ui, cx, IconName::Search, 16.0, t.sidebar_muted_foreground);
                        // `SidebarInput` — `aria-label` wins over the
                        // `Search` placeholder; `value=query` renders
                        // as text while searching.
                        surface(
                            ui,
                            Role::TextInput,
                            "Search workspaces",
                            true,
                            false,
                            |ui| {
                                ui.row().w_fill().h(21.0).items_center().children(|ui| {
                                    if searching {
                                        drop(
                                            ui.text(f.query.clone())
                                                .text_size(14.0)
                                                .text_color(t.sidebar_foreground),
                                        );
                                    } else {
                                        drop(
                                            ui.text("Search".to_string())
                                                .text_size(14.0)
                                                .text_color(t.sidebar_muted_foreground),
                                        );
                                    }
                                });
                            },
                        );
                        if searching {
                            // Clear button — `icon-micro` 20px, X 12px.
                            surface(
                                ui,
                                Role::Button,
                                "Clear workspace search",
                                false,
                                false,
                                |ui| {
                                    ui.row()
                                        .w(20.0)
                                        .h(20.0)
                                        .items_center()
                                        .justify_center()
                                        .children(|ui| {
                                            glyph(
                                                ui,
                                                cx,
                                                IconName::Close,
                                                12.0,
                                                t.sidebar_muted_foreground,
                                            );
                                        });
                                },
                            );
                        }
                    });
                // `SidebarHeaderIconButton` — size-7 (28px) icon button.
                surface(ui, Role::Button, "New workspace", false, false, |ui| {
                    ui.row()
                        .w(28.0)
                        .h(28.0)
                        .items_center()
                        .justify_center()
                        .children(|ui| {
                            glyph(ui, cx, IconName::Edit, 16.0, t.sidebar_muted_foreground);
                        });
                });
            });
    });
    // `h-px bg-sidebar-border/60` hairline under the fixed header.
    ui.column().w_fill().h(1.0).bg(t.sidebar_border.alpha(0.6));
}

/* --------------------------- workspace rows ---------------------------- */

/// `WorkspaceRow` button label — `textContent`: identity marker +
/// title + `{tc}t · {pc}p` + machine label (flat rows only).
fn workspace_row_label(ws: &WorkspaceInfo, machine: &MachineInfo, in_folder: bool) -> String {
    let mut label = String::from(status_marker(ws.agent_status.as_deref()));
    label.push_str(&workspace_title(ws, None));
    label.push_str(&format!(
        "{}t · {}p",
        opt_count(&ws.tab_count),
        opt_count(&ws.pane_count)
    ));
    if !in_folder {
        label.push_str(&machine_label(machine));
    }
    label
}

/// `WorkspaceRow` — `li` > button: `AgentIdentityIcon sm` + two-line
/// title/meta. Context menu and drag-reorder are #940 scope; the
/// selected fill approximates `bg-sidebar-row-active`.
fn workspace_row(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    machine: &MachineInfo,
    ws: &WorkspaceInfo,
    in_folder: bool,
    is_active: bool,
) {
    let t = cx.tokens;
    let title = workspace_title(ws, None);
    let counts = format!(
        "{}t · {}p",
        opt_count(&ws.tab_count),
        opt_count(&ws.pane_count)
    );
    let machine_text = (!in_folder).then(|| machine_label(machine));
    let label = workspace_row_label(ws, machine, in_folder);
    // Stale machines render last-known rows dimmed (non-live data).
    let stale = machine_stale(machine.status.as_deref());
    let fg = if stale {
        t.sidebar_muted_foreground
    } else {
        t.sidebar_foreground
    };
    let muted = t.sidebar_muted_foreground;

    surface(ui, Role::ListItem, &label, true, false, |ui| {
        surface(ui, Role::Button, &label, true, false, |ui| {
            let mut row = ui
                .row()
                .w_fill()
                .h(WORKSPACE_ROW_H)
                .items_center()
                .gap(ROW_GAP)
                .py(6.0)
                .pl(if in_folder { 28.0 } else { ROW_INSET })
                .pr(ROW_INSET)
                .rounded(CONTROL_RADIUS);
            if is_active {
                row = row.bg(t.sidebar_row_selected);
            }
            row.children(|ui| {
                // `AgentIdentityIcon agent={null} size="sm"`.
                agent_status::render_identity(
                    ui,
                    &json!({
                        "agent": "",
                        "status": ws.agent_status.clone().unwrap_or_else(|| "idle".into()),
                        "size": "sm",
                    }),
                    &[],
                    cx,
                );
                ui.column().w_fill().min_w(0.0).children(|ui| {
                    drop(
                        ui.text(title.clone())
                            .text_size(14.0)
                            .text_color(fg.alpha(0.9)),
                    );
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        drop(ui.text(counts.clone()).text_size(11.0).text_color(muted));
                        if let Some(ml) = &machine_text {
                            drop(ui.text(ml.clone()).text_size(11.0).text_color(muted));
                        }
                    });
                });
            });
        });
    });
}

/* --------------------------- machine folder ---------------------------- */

/// `MachineFolderHeader` — `li.mt-2 first:mt-0` disclosure row with a
/// hover "+" affordance (rendered statically like the Web DOM).
fn machine_folder(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    machine: &MachineInfo,
    count: usize,
    collapsed: bool,
) {
    let t = cx.tokens;
    let offline = !matches!(
        machine.status.as_deref(),
        Some("online") | Some("connecting")
    );
    let name = machine_label(machine);
    let mut label = name.clone();
    if collapsed {
        label.push_str(&count.to_string());
    }
    let icon_color = t.sidebar_muted_foreground;
    let name_color = if offline {
        t.sidebar_muted_foreground
    } else {
        t.sidebar_foreground.alpha(0.9)
    };

    surface(ui, Role::ListItem, &label, true, false, |ui| {
        ui.stack().w_fill().h(SHELF_HEADER_H).children(|ui| {
            // Disclosure button.
            surface(ui, Role::Button, &label, true, false, |ui| {
                ui.row()
                    .w_fill()
                    .h(SHELF_HEADER_H)
                    .items_center()
                    .gap(ROW_GAP)
                    .pl(ROW_INSET)
                    .pr(ROW_INSET)
                    .rounded(CONTROL_RADIUS)
                    .children(|ui| {
                        glyph(
                            ui,
                            cx,
                            if offline {
                                IconName::Usb
                            } else {
                                IconName::Monitor
                            },
                            16.0,
                            icon_color,
                        );
                        drop(
                            ui.text(name.clone())
                                .text_size(14.0)
                                .font_medium()
                                .text_color(name_color),
                        );
                        // Push count + chevron to the row-content rail.
                        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                            if collapsed {
                                drop(
                                    ui.text(count.to_string())
                                        .text_size(12.0)
                                        .text_color(t.sidebar_muted_foreground),
                                );
                            }
                            if collapsed || count > 0 {
                                glyph(
                                    ui,
                                    cx,
                                    if collapsed {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    },
                                    12.0,
                                    icon_color,
                                );
                            }
                        });
                    });
            });
            // `absolute inset-y-0 right-6` hover "+" — 24px icon-xs.
            ui.row()
                .self_center()
                .justify_self_end()
                .offset(-24.0, 0.0)
                .children(|ui| {
                    surface(
                        ui,
                        Role::Button,
                        &format!("New workspace on {}", name),
                        false,
                        false,
                        |ui| {
                            ui.row()
                                .w(24.0)
                                .h(24.0)
                                .items_center()
                                .justify_center()
                                .children(|ui| {
                                    glyph(ui, cx, IconName::Plus, 14.0, t.sidebar_muted_foreground);
                                });
                        },
                    );
                });
        });
    });
}

/* ------------------------------ agent rows ----------------------------- */

/// `snoozedUntil` for a row — the organize record's `until` field.
fn snoozed_until<'a>(
    entry: &AgentListEntry<'_>,
    organize: &'a Map<String, Value>,
) -> Option<&'a str> {
    let key = agent_organize_key(
        entry.machine.id.as_deref().unwrap_or(""),
        entry.agent.pane_id.as_deref().unwrap_or(""),
    );
    organize.get(&key)?.get("until")?.as_str()
}

/// `AgentRow` button label — `textContent`: identity marker + context
/// line + work target + meta (` · `-joined inside one span) + aux
/// labels + the sr-only state label.
fn agent_row_label(
    entry: &AgentListEntry<'_>,
    multi_machine: bool,
    show_pane_id: bool,
    shelf: Option<&str>,
    until: Option<&str>,
) -> String {
    let agent = entry.agent;
    let state_label = agent_state_label(agent);
    let display_name = agent_display_name(agent);
    let work_target = agent_work_target(agent, entry.pane);
    let row_title = work_target.clone().unwrap_or_else(|| display_name.clone());
    let name_is_kind = is_agent_kind_name(&display_name, agent.agent.as_deref());

    let mut meta_parts: Vec<String> = Vec::new();
    if work_target.is_some()
        && work_target.as_deref() != Some(display_name.as_str())
        && !name_is_kind
    {
        meta_parts.push(display_name);
    }
    if show_pane_id {
        if let Some(pid) = agent.pane_id.as_deref() {
            meta_parts.push(short_pane_id(pid));
        }
    }
    if shelf == Some("snoozed") {
        if let Some(until) = until {
            // `formatSnoozeUntil` locale string — approximated by the
            // raw ISO value (no snoozed-shelf case exercises it).
            meta_parts.push(format!("until {until}"));
        }
    }
    let meta = meta_parts.join(" · ");
    let aux = agent_aux_state_labels(agent).join(" · ");

    let mut context_parts: Vec<String> = Vec::new();
    if let Some(title) = &entry.workspace_title {
        context_parts.push(title.clone());
    }
    if let Some(tab) = entry.tab_label {
        context_parts.push(tab.to_string());
    }
    if multi_machine {
        context_parts.push(machine_label(entry.machine));
    }
    let context = context_parts.join(" · ");

    let mut label = String::from(status_marker(agent.agent_status.as_deref()));
    label.push_str(&context);
    label.push_str(&row_title);
    label.push_str(&meta);
    label.push_str(&aux);
    label.push_str(&state_label);
    label
}

/// `AgentRow` — `li` > button: `AgentIdentityIcon md` + two-line
/// context/work-target/meta. Hover card, tooltip and context menu are
/// recorded diffs (#940/harness scope).
fn agent_row(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    entry: &AgentListEntry<'_>,
    multi_machine: bool,
    show_pane_id: bool,
    shelf: Option<&str>,
    organize: &Map<String, Value>,
) {
    let t = cx.tokens;
    let agent = entry.agent;
    let until = snoozed_until(entry, organize);
    let label = agent_row_label(entry, multi_machine, show_pane_id, shelf, until);

    // Recompute the visible pieces (the label helper owns the ARIA
    // string; the paint path needs the parts separately).
    let display_name = agent_display_name(agent);
    let work_target = agent_work_target(agent, entry.pane);
    let row_title = work_target.clone().unwrap_or_else(|| display_name.clone());
    let name_is_kind = is_agent_kind_name(&display_name, agent.agent.as_deref());
    let mut meta_parts: Vec<String> = Vec::new();
    if work_target.is_some()
        && work_target.as_deref() != Some(display_name.as_str())
        && !name_is_kind
    {
        meta_parts.push(display_name);
    }
    if show_pane_id {
        if let Some(pid) = agent.pane_id.as_deref() {
            meta_parts.push(short_pane_id(pid));
        }
    }
    if shelf == Some("snoozed") {
        if let Some(until) = until {
            meta_parts.push(format!("until {until}"));
        }
    }
    let meta_text = meta_parts.join(" · ");
    let aux_text = agent_aux_state_labels(agent).join(" · ");
    let mut context_parts: Vec<String> = Vec::new();
    if let Some(title) = &entry.workspace_title {
        context_parts.push(title.clone());
    }
    if let Some(tab) = entry.tab_label {
        context_parts.push(tab.to_string());
    }
    if multi_machine {
        context_parts.push(machine_label(entry.machine));
    }
    let context_text = context_parts.join(" · ");
    let focused = agent.focused.unwrap_or(false);

    let fg = t.sidebar_foreground;
    let muted = t.sidebar_muted_foreground;
    let meta_color = t.muted_foreground; // --secondary-label ≈ muted-foreground

    surface(ui, Role::ListItem, &label, true, false, |ui| {
        surface(ui, Role::Button, &label, true, false, |ui| {
            let mut row = ui
                .row()
                .w_fill()
                .h(AGENT_ROW_H)
                .items_center()
                .gap(CONTROL_GAP)
                .px(ROW_INSET)
                .py(6.0)
                .rounded(CONTROL_RADIUS);
            if focused {
                row = row.bg(t.sidebar_row_selected);
            }
            row.children(|ui| {
                agent_status::render_identity(
                    ui,
                    &json!({
                        "agent": agent.agent.clone().unwrap_or_default(),
                        "status": agent.agent_status.clone().unwrap_or_else(|| "idle".into()),
                    }),
                    &[],
                    cx,
                );
                ui.column().w_fill().min_w(0.0).children(|ui| {
                    drop(
                        ui.text(context_text.clone())
                            .text_size(11.0)
                            .text_color(muted),
                    );
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        drop(
                            ui.text(row_title.clone())
                                .text_size(14.0)
                                .text_color(fg.alpha(0.9)),
                        );
                        if !meta_text.is_empty() {
                            drop(
                                ui.text(meta_text.clone())
                                    .text_size(12.0)
                                    .text_color(meta_color),
                            );
                        }
                        if !aux_text.is_empty() {
                            drop(
                                ui.text(aux_text.clone())
                                    .text_size(12.0)
                                    .text_color(meta_color),
                            );
                        }
                    });
                });
            });
        });
    });
}

/* ------------------------------ agent dock ----------------------------- */

/// One shelf block: header + visible rows + "Show N more". Heights are
/// pre-computed by [`dock_layout`] so the dock never exceeds the 45%
/// cap.
struct ShelfLayout<'a> {
    section: AgentSection,
    expanded: bool,
    /// `(entry, show_pane_id)` pairs actually rendered.
    rows: Vec<(&'a AgentListEntry<'a>, bool)>,
    hidden: usize,
    /// Final pixel height of the shelf block (header + list).
    height: f32,
    /// Final pixel height of the row list (0 when collapsed/empty).
    list_h: f32,
}

/// CSS flex-shrink replication for the dock: shelves shrink
/// proportionally to their natural height when the dock exceeds
/// `max-h-[45%]` of the sidebar. Single proportional pass with an
/// iterative clamp at 0 for degenerate cases (verified against the
/// `agents` evidence: 428.75 natural → 392 available, deficit 36.75
/// distributed by basis reproduces every observed shelf height).
fn dock_layout<'a>(
    f: &Fixture,
    sections: &'a AgentSections<'a>,
    signature_counts: &HashMap<String, usize>,
    route_agent_key: Option<&str>,
    sidebar_h: f32,
) -> Vec<ShelfLayout<'a>> {
    let mut shelves: Vec<ShelfLayout<'a>> = Vec::new();
    for section in AGENT_SECTIONS {
        let list = section_list(sections, section);
        if list.is_empty() {
            continue;
        }
        let expanded = f
            .shelves
            .get(section.as_str())
            .copied()
            .unwrap_or_else(|| agent_shelf_default_expanded(section));
        let capped = !agent_shelf_uncapped(section);
        let limit = capped.then(|| agent_shelf_initial_limit(section));
        let (visible, hidden) = shelf_rows(list, expanded, limit, route_agent_key);
        let rows: Vec<(&AgentListEntry, bool)> = visible
            .iter()
            .map(|e| {
                let sig = agent_row_signature(e);
                (*e, signature_counts.get(&sig).copied().unwrap_or(0) > 1)
            })
            .collect();
        // Natural list height: rows + optional "Show N more" li +
        // gap-px between items.
        let mut list_h = 0.0f32;
        if !rows.is_empty() {
            let items = rows.len() + usize::from(expanded && hidden > 0);
            list_h = rows.len() as f32 * AGENT_ROW_H
                + if expanded && hidden > 0 { 36.0 } else { 0.0 }
                + items.saturating_sub(1) as f32;
        }
        shelves.push(ShelfLayout {
            section,
            expanded,
            rows,
            hidden,
            height: SHELF_HEADER_H + list_h,
            list_h,
        });
    }

    // Dock box: border 1 + pt 4 + shelves + pb 8, capped at 45%.
    let cap = sidebar_h * DOCK_MAX_FRAC;
    let natural: f32 = 13.0 + shelves.iter().map(|s| s.height).sum::<f32>();
    if natural > cap {
        let avail = cap - 13.0;
        let mut remaining = shelves.iter().map(|s| s.height).sum::<f32>() - avail;
        let mut active: Vec<bool> = shelves.iter().map(|s| s.height > 0.0).collect();
        while remaining > 0.0 {
            let active_total: f32 = shelves
                .iter()
                .zip(&active)
                .filter(|(_, a)| **a)
                .map(|(s, _)| s.height)
                .sum();
            if active_total <= 0.0 {
                break;
            }
            let mut absorbed = 0.0f32;
            for (i, s) in shelves.iter_mut().enumerate() {
                if !active[i] {
                    continue;
                }
                let cut = remaining * s.height / active_total;
                let new_h = (s.height - cut).max(0.0);
                absorbed += s.height - new_h;
                s.height = new_h;
                s.list_h = (new_h - SHELF_HEADER_H).max(0.0);
                if new_h <= 0.0 {
                    active[i] = false;
                }
            }
            remaining -= absorbed;
            if absorbed <= 0.0 {
                break;
            }
        }
    }
    shelves
}

/// The bottom agent dock — `hidden md:flex` at the harness viewport,
/// so it renders whenever agent entries exist outside search.
fn agent_dock(ui: &mut Ui<'_>, cx: &mut MountCx, f: &Fixture, model: &Model<'_>, sidebar_h: f32) {
    if model.searching {
        return;
    }
    let has_entries = AGENT_SECTIONS
        .iter()
        .any(|s| !section_list(&model.agent_sections, *s).is_empty());
    if !has_entries {
        return;
    }
    let shelves = dock_layout(
        f,
        &model.agent_sections,
        &model.signature_counts,
        model.route_agent_key.as_deref(),
        sidebar_h,
    );
    if shelves.is_empty() {
        return;
    }
    let dock_h: f32 = 13.0 + shelves.iter().map(|s| s.height).sum::<f32>();
    let border = cx.tokens.sidebar_border;
    ui.column().w_fill().h(dock_h).children(|ui| {
        // `border-t` hairline.
        ui.column().w_fill().h(1.0).bg(border);
        ui.column()
            .w_fill()
            .h(dock_h - 1.0)
            .pt(4.0)
            .pb(8.0)
            .px(CONTENT_INSET)
            .children(|ui| {
                for shelf in &shelves {
                    shelf_block(ui, cx, f, model, shelf);
                }
            });
    });
}

fn shelf_block(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    f: &Fixture,
    model: &Model<'_>,
    shelf: &ShelfLayout<'_>,
) {
    let section = shelf.section;
    let list = section_list(&model.agent_sections, section);
    let count = list.len();
    let header_label = format!("{}{}", section_label(section), count);
    let warning = section == AgentSection::Attention;
    let multi_machine = f.machines.len() > 1;
    let kind = shelf_kind(section);

    // `CollapsibleSectionHeader chevron="leading" tone=…` — h-8 row,
    // chevron + label + invisible rule + trailing count.
    surface(ui, Role::Button, &header_label, true, false, |ui| {
        ui.row()
            .w_fill()
            .h(SHELF_HEADER_H)
            .items_center()
            .gap(CONTROL_GAP)
            .pl(CONTENT_INSET)
            .pr(ROW_INSET)
            .rounded(6.0)
            .children(|ui| {
                let tone_color = if warning {
                    cx.tokens.warning_foreground
                } else {
                    cx.tokens.muted_foreground
                };
                glyph(
                    ui,
                    cx,
                    if shelf.expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    },
                    12.0,
                    tone_color,
                );
                drop(
                    ui.text(section_label(section).to_string())
                        .text_size(12.0)
                        .font_medium()
                        .text_color(tone_color),
                );
                // `flex-1` rule — invisible when the accessory count is
                // present, so it collapses to zero width here.
                ui.row().w_fill().h(1.0);
                drop(
                    ui.text(count.to_string())
                        .text_size(12.0)
                        .text_color(cx.tokens.muted_foreground),
                );
            });
    });

    // `ul.flex.min-h-0.flex-col.gap-px.overflow-y-auto` — only when at
    // least one row survives the shelf window.
    if shelf.list_h <= 0.0 || shelf.rows.is_empty() {
        return;
    }
    let list_label: String = shelf
        .rows
        .iter()
        .map(|(e, show_pane)| {
            agent_row_label(
                e,
                multi_machine,
                *show_pane,
                kind,
                snoozed_until(e, &f.organize),
            )
        })
        .collect();
    let show_more_label = if shelf.expanded && shelf.hidden > 0 {
        let remaining = shelf.hidden.min(agent_shelf_page(section));
        Some(format!("Show {remaining} more"))
    } else {
        None
    };
    let list_label = list_label + show_more_label.as_deref().unwrap_or("");
    surface(ui, Role::List, &list_label, true, false, |ui| {
        ui.column()
            .w_fill()
            .h(shelf.list_h)
            .gap(1.0)
            .overflow_hidden()
            .children(|ui| {
                for (entry, show_pane_id) in &shelf.rows {
                    agent_row(
                        ui,
                        cx,
                        entry,
                        multi_machine,
                        *show_pane_id,
                        kind,
                        &f.organize,
                    );
                }
                if let Some(sm_label) = &show_more_label {
                    let remaining: u32 = sm_label
                        .strip_prefix("Show ")
                        .and_then(|s| s.strip_suffix(" more"))
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0);
                    surface(ui, Role::ListItem, sm_label, true, false, |ui| {
                        ui.column().w_fill().h(36.0).children(|ui| {
                            super::show_more::render_show_more(
                                ui,
                                &json!({"remaining": remaining, "className": "h-9"}),
                                &[],
                                cx,
                            );
                        });
                    });
                }
            });
    });
}

/* ------------------------------ content list -------------------------- */

/// The scroll content `SidebarGroup` — connection note, empty states,
/// and the workspace `ul`.
fn content_group(ui: &mut Ui<'_>, cx: &mut MountCx, f: &Fixture, model: &Model<'_>) {
    let t = cx.tokens;
    // `SidebarGroup` p-(--sidebar-content-inset) with the
    // `[data-sidebar=group]:first-child]:pt-0` override — the fixed
    // header already ends in a hairline, so the list starts flush.
    ui.column()
        .w_fill()
        .h_fill()
        .px(CONTENT_INSET)
        .pb(CONTENT_INSET)
        .children(|ui| {
            if f.connection != "open" {
                let note = if f.connection == "connecting" {
                    "Connecting to herdr…"
                } else {
                    "Bridge disconnected — retrying…"
                };
                // `px-2 py-2 text-center text-2xs` — approximated in-flow.
                ui.column()
                    .w_fill()
                    .px(8.0)
                    .py(8.0)
                    .items_center()
                    .children(|ui| {
                        drop(
                            ui.text(note.to_string())
                                .text_size(11.0)
                                .text_color(t.sidebar_muted_foreground),
                        );
                    });
            }
            if model.searching && model.filtered.is_empty() {
                ui.column()
                    .w_fill()
                    .px(8.0)
                    .py(24.0)
                    .items_center()
                    .children(|ui| {
                        drop(
                            ui.text("No workspaces found".to_string())
                                .text_size(12.0)
                                .text_color(t.sidebar_muted_foreground),
                        );
                    });
            }
            if !model.searching
                && model.total_workspaces == 0
                && f.connection == "open"
                && !model.snapshots_pending
            {
                ui.column()
                    .w_fill()
                    .items_center()
                    .gap(8.0)
                    .py(24.0)
                    .children(|ui| {
                        drop(
                            ui.text("No workspaces yet".to_string())
                                .text_size(12.0)
                                .text_color(t.muted_foreground.alpha(0.7)),
                        );
                        // Empty-state CTA — `border px-2.5 py-1 text-2xs`.
                        surface(ui, Role::Button, "New workspace", false, false, |ui| {
                            ui.row()
                                .h(26.0)
                                .items_center()
                                .gap(6.0)
                                .px(10.0)
                                .rounded(6.0)
                                .border(1.0, t.sidebar_border)
                                .children(|ui| {
                                    glyph(ui, cx, IconName::Plus, 12.0, t.sidebar_muted_foreground);
                                    drop(
                                        ui.text("New workspace".to_string())
                                            .text_size(11.0)
                                            .font_medium()
                                            .text_color(t.sidebar_muted_foreground),
                                    );
                                });
                        });
                    });
            }
            workspace_list(ui, cx, f, model);
        });
}

/// `ul.relative.flex.flex-col.gap-px` — the workspace list.
fn workspace_list(ui: &mut Ui<'_>, cx: &mut MountCx, f: &Fixture, model: &Model<'_>) {
    let mut list_label = String::new();
    if model.grouped {
        for (m, wss) in &model.workspaces_by_machine {
            let collapsed = f.collapsed.contains(machine_id(m));
            list_label.push_str(&machine_label(m));
            if collapsed {
                list_label.push_str(&wss.len().to_string());
            }
            if !collapsed {
                for ws in wss {
                    list_label.push_str(&workspace_row_label(ws, m, true));
                }
            }
        }
    } else {
        for (m, ws) in &model.filtered {
            list_label.push_str(&workspace_row_label(ws, m, false));
        }
    }
    surface(ui, Role::List, &list_label, true, false, |ui| {
        ui.column().w_fill().gap(1.0).children(|ui| {
            if model.grouped {
                let mut first = true;
                for (m, wss) in &model.workspaces_by_machine {
                    let collapsed = f.collapsed.contains(machine_id(m));
                    if !first {
                        // `li.mt-2 first:mt-0` on folder headers.
                        ui.column().h(8.0);
                    }
                    first = false;
                    machine_folder(ui, cx, m, wss.len(), collapsed);
                    if !collapsed {
                        for ws in wss {
                            let is_active = ws_id(ws)
                                == f.active_workspace_id.as_deref().unwrap_or("")
                                && machine_id(m) == f.active_machine_id.as_deref().unwrap_or("");
                            workspace_row(ui, cx, m, ws, true, is_active);
                        }
                    }
                }
            } else {
                for (m, ws) in &model.filtered {
                    let is_active = ws_id(ws) == f.active_workspace_id.as_deref().unwrap_or("")
                        && machine_id(m) == f.active_machine_id.as_deref().unwrap_or("");
                    workspace_row(ui, cx, m, ws, false, is_active);
                }
            }
        });
    });
}

/* ------------------------------- footer -------------------------------- */

/// `SidebarChromeFooter` — separated footer: hairline + utility row.
/// The attention aggregate reads the real bridge (empty in the
/// harness) so only Settings renders — same as the Web leg.
fn chrome_footer(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let t = cx.tokens;
    let border = t.sidebar_border.alpha(0.6);
    ui.column().w_fill().h(FOOTER_H).children(|ui| {
        ui.column().w_fill().h(1.0).bg(border);
        ui.column()
            .w_fill()
            .h(FOOTER_H - 1.0)
            .pt(4.0)
            .pb(8.0)
            .px(CONTENT_INSET)
            .children(|ui| {
                // `SidebarMenu.flex-row.items-center.gap-1` → ul list.
                surface(ui, Role::List, "", true, false, |ui| {
                    ui.row().w_fill().items_center().gap(4.0).children(|ui| {
                        surface(ui, Role::ListItem, "", false, false, |ui| {
                            // `SidebarMenuButton size="icon"` — 32px.
                            surface(ui, Role::Button, "Settings", false, false, |ui| {
                                ui.row()
                                    .w(32.0)
                                    .h(32.0)
                                    .items_center()
                                    .justify_center()
                                    .rounded(CONTROL_RADIUS)
                                    .children(|ui| {
                                        glyph(
                                            ui,
                                            cx,
                                            IconName::Settings,
                                            16.0,
                                            t.sidebar_muted_foreground.alpha(0.8),
                                        );
                                    });
                            });
                        });
                    });
                });
            });
    });
}

/* -------------------------------- fixture ------------------------------ */

/// `SidebarFixture` — the whole sidebar surface.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let f = parse_fixture(props);
    let model = derive_model(&f);
    let sidebar_h = ui.window_size().1;
    let width = f.width;
    let bg = cx.tokens.sidebar;
    let fg = cx.tokens.sidebar_foreground;
    let border = cx.tokens.sidebar_border;
    // `position: fixed inset-y-0 w-(--sidebar-width)` — the aside is
    // viewport-anchored, so the nav node bounds are 260×viewport, not
    // the padded story-root box. The stack is sized explicitly because
    // a FILL canvas inside an auto-sized `surface()` stack stretches to
    // the story root's full width.
    ui.stack().w(width).h(sidebar_h).children(|ui| {
        ui.column()
            .w(width)
            .h(sidebar_h)
            .bg(bg)
            .text_color(fg)
            .children(|ui| {
                chrome_header(ui, cx, &f);
                search_block(ui, cx, &f);
                content_group(ui, cx, &f, &model);
                agent_dock(ui, cx, &f, &model, sidebar_h);
                chrome_footer(ui, cx);
            });
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Navigation)
            .aria_label("Workspaces".to_string())
            .paint(|_| {});
    });
    let _ = border;
}
