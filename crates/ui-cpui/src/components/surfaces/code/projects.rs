//! CPUI port of `src/components/plugins/code/ProjectsSurface.tsx`
//! (issue #939, program #908 — `projects.registry`).
//!
//! The Web surface splits into `ProjectsSurface` (container:
//! capability probe, list fetch, selection/refresh state) and the
//! pure `ProjectsSurfaceView` + section views
//! (`ProjectsDetailView`/`ProjectsDiscoverView`/`ProjectsRegisterView`)
//! + `ProjectsSurfaceFixture` story entry point. This module ports
//!   the view: intro paragraph, the Projects `SurfaceSection` (show
//!   archived switch + refresh action, list skeleton/unsupported/
//!   loading/error/empty/ready states, selectable project rows), the
//!   conditional detail section (identity + flag buttons, rename,
//!   repos list + add/remove, settings list + set/unset), the Discover
//!   section (capability gate, refresh action, repo rows + register
//!   buttons, skipped rows) and the Register section (3-field form,
//!   gated on `register` mutation).
//!
//! Fixture props are the view's own prop envelope in camelCase;
//! nested domain objects keep the TS field names — `Project`,
//! `ProjectReposResult`, `ProjectSettingsResult`,
//! `ProjectsDiscoverResult`, `ProjectsListResult` stay snake_case,
//! the same convention as `project_scripts_surface`.
//!
//! Recorded approximations:
//! - `cap` is read from the raw manifest value: absent → probing
//!   (`undefined`), `null` → unavailable, object → ready — the only
//!   place presence-vs-null is distinguishable.
//! - `SurfaceSection`'s `action` slot is not modeled by the
//!   manifest; sections with actions emit hand-rendered
//!   `SurfacePanelHeader`-equivalent rows (h2 `Role::Heading` +
//!   right-aligned action cluster) so switch/text styling survives.
//! - `SurfaceRow` composites that carry custom classNames (identity
//!   flag row, repo rows, settings rows, register grid) are
//!   hand-rendered with the same box metrics; divide-y hairlines
//!   are 1px rows.
//! - `folder-search` has no CPUI glyph — approximated as `Search`;
//!   `refresh-cw` → `Refresh`.
//! - `tabular-nums`, select/input popups, `truncate` ellipsis,
//!   textarea `rows` and scroll clips are unported, same classes as
//!   the artifacts/controls ports. `icon-sm` → 28px square.

use cpui::accesskit::Role;
use cpui::{IconName, Key, Rect, Sizing, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::overlay::{surface, type_line_height};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::projects::{
    Project as ProjectProps, ProjectRepoLive as ProjectRepoLiveProps,
    ProjectRepoSkipped as ProjectRepoSkippedProps,
};
use crate::tokens::{Tokens, RADIUS_XL};

mod live {
    //! Product composition: shared picker, section and detail primitives, but
    //! no discover/register sections and no mutation permissions.

    use super::*;
    use crate::surface_data::projects_panel::Registry;

    pub(crate) fn render_live(ui: &mut Ui<'_>, registry: &Registry, cx: &mut MountCx) {
        let t = cx.tokens;
        let retry = registry.error.is_some()
            || matches!(&registry.detail.show, Some(Err(_)))
            || matches!(&registry.detail.repos, Some(Err(_)))
            || matches!(&registry.detail.settings, Some(Err(_)));
        let refresh = if retry {
            "Retry projects"
        } else {
            "Refresh projects"
        };
        ui.key(("projects", &registry.machine), |ui| {
            ui.column()
                .w_fill()
                .h_fill()
                .p(16.0)
                .gap(8.0)
                .children(|ui| {
                    // Keep refresh reachable even for a long registry on a narrow sheet.
                    panel_header(
                        ui,
                        cx,
                        "Projects",
                        None,
                        Some(|ui: &mut Ui<'_>, cx: &mut MountCx| {
                            // Reconnect remounts automatically. There is no read
                            // to retry until the machine is reachable again.
                            if registry.offline {
                                return;
                            }
                            let button = if retry {
                                button_node(
                                    "sm",
                                    "secondary",
                                    false,
                                    Some(refresh),
                                    None,
                                    vec![text_node("Retry")],
                                )
                            } else {
                                button_node(
                                    "icon-sm",
                                    "ghost",
                                    false,
                                    Some(refresh),
                                    Some(refresh),
                                    vec![glyph_node("refresh-cw", 14.0)],
                                )
                            };
                            render_node(ui, &button, cx, false);
                        }),
                    );
                    styled_text(
                        ui,
                        &registry.machine,
                        12.0,
                        t.muted_foreground,
                        false,
                        false,
                        true,
                    );
                    if let Some(error) = &registry.error {
                        render_node(
                            ui,
                            &message_group_node("Projects unavailable", Some(error)),
                            cx,
                            false,
                        );
                        return;
                    }
                    let Some(list) = &registry.list else {
                        render_node(ui, &skeleton_rows_node(3), cx, false);
                        return;
                    };
                    // The ported switch is visual; the entire labelled row owns
                    // pointer/Space/Enter activation, including the switch itself.
                    row_button(ui, cx, "Show archived", "Show archived", |ui, cx| {
                        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                            render_node(
                                ui,
                                &component(
                                    UI_SWITCH,
                                    "Switch",
                                    json!({
                                        "checked": registry.archived, "aria-label": "Show archived"
                                    }),
                                    vec![],
                                ),
                                cx,
                                false,
                            );
                            styled_text(
                                ui,
                                "Show archived",
                                12.0,
                                t.muted_foreground,
                                false,
                                false,
                                false,
                            );
                        });
                    });
                    ui.scroll().w_fill().h_fill().children(|ui| {
                        ui.column().w_fill().gap(24.0).children(|ui| {
                            if list.projects.is_empty() {
                                render_node(
                                    ui,
                                    &message_group_node("No projects registered", None),
                                    cx,
                                    false,
                                );
                                return;
                            }
                            group_box(ui, t, 0.0, 0.0, |ui| {
                                for (i, project) in list.projects.iter().enumerate() {
                                    if i > 0 {
                                        hairline(ui, t);
                                    }
                                    ui.key(&project.id, |ui| {
                                        let selected =
                                            registry.selected_id.as_ref() == Some(&project.id);
                                        project_row(ui, project, selected, cx, true);
                                    });
                                }
                            });
                            if let Some(project) = registry.selected() {
                                render_detail(ui, registry, project, cx);
                            }
                        });
                    });
                });
        });
    }

    fn render_detail(ui: &mut Ui<'_>, registry: &Registry, listed: &ProjectProps, cx: &mut MountCx) {
        let project = match &registry.detail.show {
            Some(Ok(project)) => project,
            Some(Err(message)) => {
                render_node(
                    ui,
                    &message_group_node("Project unavailable", Some(message)),
                    cx,
                    false,
                );
                return;
            }
            None if registry.supports("show") => {
                render_node(ui, &skeleton_rows_node(2), cx, false);
                return;
            }
            None => listed,
        };
        let mut detail = DetailSlotProps::default();
        match &registry.detail.repos {
            None => detail.repos_loading = registry.supports("repos"),
            Some(Err(message)) => detail.repos_error = Some(message.clone()),
            Some(Ok(result)) => {
                detail.repos = Some(ProjectReposProps {
                    project_id: Some(result.project_id.clone()),
                    repos: result.repos.clone(),
                    skipped: result.skipped.clone(),
                    generated_at: result.generated_at.clone(),
                })
            }
        }
        match &registry.detail.settings {
            None => detail.settings_loading = registry.supports("settings"),
            Some(Err(message)) => detail.settings_error = Some(message.clone()),
            Some(Ok(result)) => {
                detail.settings = Some(ProjectSettingsProps {
                    settings: result.settings.as_ref().map(|entries| {
                        entries
                            .iter()
                            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                            .collect()
                    }),
                    ..Default::default()
                })
            }
        }
        let cap = CapState::Ready(CapFixture {
            commands: ["repos", "settings"]
                .into_iter()
                .filter(|s| registry.supports(s))
                .map(str::to_owned)
                .collect(),
            read_only: true,
            ..Default::default()
        });
        surface_section(
            ui,
            cx,
            &project.title,
            None,
            None::<fn(&mut Ui<'_>, &mut MountCx)>,
            |ui, cx| detail_view(ui, &cap, project, &detail, cx),
        );
    }
}
pub(crate) use live::render_live;

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_SWITCH: &str = "src/components/ui/actions/switch.tsx";
const LAYOUT: &str = "src/components/plugins/surfaceLayout.tsx";
const SURFACE_TSX: &str = "src/components/plugins/code/ProjectsSurface.tsx";

const DESC: &str = "Project registry on {machine} via the host's projects plugin — multi-repo grouping, pin/archive, settings overrides.";

const DISCOVER_DESC: &str =
    "Git repositories found in session panes that are not yet registered.";

const UNSUPPORTED_TEXT: &str = "Not supported by this plugin version";

/* ------------------------------- props -------------------------------- */

/// `ProjectsSurfaceFixture` prop envelope (camelCase). `cap` is
/// intentionally absent — it is read from the raw manifest value in
/// `render_fixture` because serde cannot distinguish absent from
/// explicit `null`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    machine: String,
    list: Option<ProjectsListProps>,
    list_error: Option<String>,
    list_loading: bool,
    show_archived: bool,
    selected_id: Option<String>,
    detail: Option<DetailSlotProps>,
    discover: Option<DiscoverSlotProps>,
    register: Option<RegisterSlotProps>,
}

/// `cap` envelope — `commands`/`mutationCommands` arrive as arrays
/// (the domain `Set`s cannot cross JSON).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct CapFixture {
    #[allow(dead_code)]
    contract_ok: bool,
    #[allow(dead_code)]
    contract: String,
    commands: Vec<String>,
    mutation_commands: Vec<String>,
    #[allow(dead_code)]
    read_only: bool,
}

/// `ProjectsCapability` tri-state — probing (`undefined`),
/// unavailable (`null`), ready (object).
#[derive(Debug)]
enum CapState {
    Probing,
    Unavailable,
    Ready(CapFixture),
}

/// `ProjectsDetailFixture` — the detail section's prop bundle.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct DetailSlotProps {
    project: Option<ProjectProps>,
    repos: Option<ProjectReposProps>,
    repos_error: Option<String>,
    repos_loading: bool,
    settings: Option<ProjectSettingsProps>,
    settings_error: Option<String>,
    settings_loading: bool,
    title_draft: Option<String>,
    repo_paths: Option<String>,
    setting_key: Option<String>,
    setting_value: Option<String>,
    busy: bool,
}

/// `ProjectsDiscoverFixture`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct DiscoverSlotProps {
    result: Option<DiscoverResultProps>,
    loading: bool,
    busy_root: Option<String>,
}

/// `ProjectsRegisterFixture`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct RegisterSlotProps {
    path: Option<String>,
    title: Option<String>,
    id: Option<String>,
    busy: bool,
}

/* --------------------------- domain objects --------------------------- */

/// `ProjectsListResult` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ProjectsListProps {
    projects: Vec<ProjectProps>,
    generated_at: Option<String>,
}

/// `ProjectReposResult` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ProjectReposProps {
    project_id: Option<String>,
    repos: Vec<ProjectRepoLiveProps>,
    skipped: Vec<ProjectRepoSkippedProps>,
    generated_at: Option<String>,
}

/// `ProjectSettingsResult` — `settings` is a string map; serde_json
/// preserves document order (the `preserve_order` feature is unified
/// workspace-wide via protocol-codec).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ProjectSettingsProps {
    op: String,
    project: String,
    key: Option<String>,
    value: Option<String>,
    settings: Option<serde_json::Map<String, Value>>,
    generated_at: Option<String>,
}

/// `DiscoveredRepo` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct DiscoverRepoProps {
    cwd: String,
    root: String,
    remote: Option<String>,
    registered_project_id: Option<String>,
}

/// `DiscoverSkipped` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct DiscoverSkippedProps {
    cwd: String,
    reason: String,
}

/// `ProjectsDiscoverResult` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct DiscoverResultProps {
    repos: Vec<DiscoverRepoProps>,
    skipped: Vec<DiscoverSkippedProps>,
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

fn layout_node(name: &str, props: Value, children: Vec<Node>) -> Node {
    component(LAYOUT, name, props, children)
}

fn badge_node(status: &str, label: &str) -> Node {
    component(
        UI_BADGE,
        "StatusBadge",
        json!({ "status": status, "size": "sm" }),
        vec![text_node(label)],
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

/// `ProjectsGlyph` node — lucide-class icon for fixture internals.
/// `folder-search` has no CPUI glyph → `Search`; `refresh-cw` →
/// `Refresh`.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "ProjectsGlyph",
        json!({ "icon": icon, "size": size }),
        vec![],
    )
}

/// Semantic button surface for composite picker rows — full-size
/// canvas carries `Role::Button` + the DOM `textContent` label and
/// records a stable action independently of the accessible label.
fn row_button(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    label: &str,
    action: &str,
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
        if canvas.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        if canvas.clicked()
            || ui.key_pressed_on(&canvas, Key::Space)
            || ui.key_pressed_on(&canvas, Key::Enter)
        {
            cx.events.push(format!("click:{action}"));
        }
    });
}

/* --------------------------- domain helpers --------------------------- */

/// `projectsSupports` — probing cap → `None`; unavailable cap →
/// `Some(false)`; ready cap checks the top-level `commands` set.
fn supports(cap: &CapState, command: &str) -> Option<bool> {
    match cap {
        CapState::Probing => None,
        CapState::Unavailable => Some(false),
        CapState::Ready(c) => Some(c.commands.iter().any(|x| x == command)),
    }
}

/// `projectsSupportsMutation` — same tri-state against
/// `mutation_commands` (entries may carry subcommands).
fn supports_mutation(cap: &CapState, command: &str) -> Option<bool> {
    match cap {
        CapState::Probing => None,
        CapState::Unavailable => Some(false),
        CapState::Ready(c) => Some(c.mutation_commands.iter().any(|x| x == command)),
    }
}

/* ------------------------------ surface bits -------------------------- */

/// `SurfaceGroup` box — `rounded-xl border border-border/60
/// bg-card/40`. Hand-rendered so composite button rows can be direct
/// children; `pad`/`gap` cover custom paddings.
fn group_box(ui: &mut Ui<'_>, t: Tokens, pad: f32, gap: f32, build: impl FnOnce(&mut Ui<'_>)) {
    ui.column()
        .w_fill()
        .rounded(RADIUS_XL)
        .border(1.0, t.border.alpha(0.6))
        .bg(t.card.alpha(0.4))
        .when(pad > 0.0, |el| el.p(pad))
        .when(gap > 0.0, |el| el.gap(gap))
        .children(build);
}

/// Divide-y hairline between hand-rendered group rows
/// (`divide-border/50`).
fn hairline(ui: &mut Ui<'_>, t: Tokens) {
    ui.row()
        .w_fill()
        .h(1.0)
        .bg(t.border.alpha(0.5))
        .children(|_| {});
}

/// `SurfacePanelHeader` — `flex min-w-0 items-start justify-between
/// gap-2` row: title column (`flex-col gap-0.5`, h2 `text-sm
/// font-medium` + optional `text-xs` muted description) + optional
/// right-aligned action cluster (`flex items-center gap-1`).
fn panel_header(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    title: &str,
    description: Option<&str>,
    actions: Option<impl FnOnce(&mut Ui<'_>, &mut MountCx)>,
) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .items_start()
        .justify_between()
        .gap(8.0)
        .children(|ui| {
            // `flex min-w-0 flex-col gap-0.5` title column.
            ui.column().gap(2.0).children(|ui| {
                surface(ui, Role::Heading, title, true, false, |ui| {
                    styled_text(ui, title, 14.0, t.foreground, true, false, false);
                });
                if let Some(d) = description {
                    styled_text(ui, d, 12.0, t.muted_foreground, false, false, false);
                }
            });
            if let Some(actions) = actions {
                // `flex shrink-0 items-center gap-1` action slot.
                ui.row().items_center().gap(4.0).children(|ui| actions(ui, cx));
            }
        });
}

/// `SurfaceSection` — `flex flex-col gap-2` section: panel header
/// over the body children.
fn surface_section(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    title: &str,
    description: Option<&str>,
    actions: Option<impl FnOnce(&mut Ui<'_>, &mut MountCx)>,
    body: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    ui.column().w_fill().gap(8.0).children(|ui| {
        panel_header(ui, cx, title, description, actions);
        body(ui, cx);
    });
}

/// `SurfaceGroup` > single `SurfaceRow` (title + optional
/// description).
fn message_group_node(title: &str, description: Option<&str>) -> Node {
    let mut props = json!({ "title": title });
    if let Some(d) = description {
        props["description"] = json!(d);
    }
    layout_node(
        "SurfaceGroup",
        json!({}),
        vec![layout_node("SurfaceRow", props, vec![])],
    )
}

/// `SurfaceSkeletonRows` node — `rows` prop (default 3).
fn skeleton_rows_node(rows: u64) -> Node {
    layout_node("SurfaceSkeletonRows", json!({ "rows": rows }), vec![])
}

/// `Button` node — size/variant/disabled/aria-label/title props.
fn button_node(
    size: &str,
    variant: &str,
    disabled: bool,
    aria_label: Option<&str>,
    title: Option<&str>,
    children: Vec<Node>,
) -> Node {
    let mut props = json!({ "size": size, "variant": variant, "disabled": disabled });
    if let Some(l) = aria_label {
        props["aria-label"] = json!(l);
    }
    if let Some(t) = title {
        props["title"] = json!(t);
    }
    component(UI_BUTTON, "Button", props, children)
}

/// `Input` node — `value`/`placeholder` props; the Web `<Input>`s
/// carry no `aria-label`, so the accessible name falls back to the
/// placeholder.
fn input_node(value: &str, placeholder: &str) -> Node {
    component(
        UI_INPUT,
        "Input",
        json!({
            "value": value,
            "placeholder": placeholder,
        }),
        vec![],
    )
}

/// `label.flex.min-w-0.flex-1.flex-col.gap-1.text-xs.
/// text-muted-foreground` field wrapper — label text + control.
fn field_label(
    ui: &mut Ui<'_>,
    label: &str,
    width: Option<f32>,
    cx: &mut MountCx,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    let t = cx.tokens;
    let col = ui.column().min_w(0.0).gap(4.0);
    let col = match width {
        Some(w) => col.w(w),
        None => col.w(Sizing::FILL),
    };
    col.children(|ui| {
        styled_text(ui, label, 12.0, t.muted_foreground, false, false, false);
        build(ui, cx);
    });
}

/* ------------------------------ list rows ------------------------------ */

/// DOM `textContent` of a project picker `<button>` — title + id +
/// optional `Pinned`/`Archived` badges + `N repo(s)`, concatenated
/// without separators.
fn project_row_label(project: &ProjectProps) -> String {
    let mut label = project.title.clone();
    label.push_str(&project.id);
    if project.pinned {
        label.push_str("Pinned");
    }
    if project.archived {
        label.push_str("Archived");
    }
    label.push_str(&format!(
        "{} repo{}",
        project.repos.len(),
        if project.repos.len() == 1 { "" } else { "s" }
    ));
    label
}

/// One project picker row — `flex w-full min-w-0 items-center gap-2
/// px-3 py-2.5 text-left` + `bg-accent` when selected.
fn project_row(
    ui: &mut Ui<'_>,
    project: &ProjectProps,
    selected: bool,
    cx: &mut MountCx,
    live: bool,
) {
    let t = cx.tokens;
    let (label, action) = if live {
        (
            format!("{} ({})", project.title, project.id),
            format!("Project:{}", project.id),
        )
    } else {
        let label = project_row_label(project);
        (label.clone(), label)
    };
    row_button(ui, cx, &label, &action, |ui, cx| {
        let mut row = ui.row().w_fill().items_center().gap(8.0).px(16.0).py(10.0);
        if live && (project.pinned || project.archived) {
            row = row.flex_wrap();
        }
        if selected {
            row = row.bg(t.accent);
        }
        row.children(|ui| {
            // `min-w-0 flex-1` — title + id lines.
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                styled_text(ui, &project.title, 14.0, t.foreground, true, false, true);
                styled_text(ui, &project.id, 12.0, t.muted_foreground, false, true, true);
            });
            if project.pinned {
                render_node(ui, &badge_node("info", "Pinned"), cx, false);
            }
            if project.archived {
                render_node(ui, &badge_node("neutral", "Archived"), cx, false);
            }
            styled_text(
                ui,
                &format!(
                    "{} repo{}",
                    project.repos.len(),
                    if project.repos.len() == 1 { "" } else { "s" }
                ),
                12.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
        });
    });
}

/* ------------------------------ detail view --------------------------- */

/// `ProjectsDetailView` — identity + flags group, rename section,
/// repos section, settings section inside `flex flex-col gap-6`.
#[allow(clippy::too_many_arguments)]
fn detail_view(
    ui: &mut Ui<'_>,
    cap: &CapState,
    project: &ProjectProps,
    detail: &DetailSlotProps,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let repos_supported = supports(cap, "repos");
    let settings_supported = supports(cap, "settings");
    let can_update = supports_mutation(cap, "update");
    let can_flag = |flag: &str| supports_mutation(cap, flag);
    let can_repos_mutation = |entry: &str| supports_mutation(cap, entry);
    let can_settings_mutation = |entry: &str| supports_mutation(cap, entry);

    let title_draft = detail
        .title_draft
        .clone()
        .unwrap_or_else(|| project.title.clone());
    let repo_paths = detail.repo_paths.clone().unwrap_or_default();
    let setting_key = detail.setting_key.clone().unwrap_or_default();
    let setting_value = detail.setting_value.clone().unwrap_or_default();
    let busy = detail.busy;

    let parsed_repo_paths: Vec<&str> = repo_paths
        .split('\n')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    // `flex flex-col gap-6`.
    ui.column().w_fill().gap(24.0).children(|ui| {
        // Identity + flags — `SurfaceGroup divided={false}` >
        // `SurfaceRow flex flex-wrap items-center gap-2`.
        group_box(ui, t, 0.0, 0.0, |ui| {
            ui.row()
                .w_fill()
                .flex_wrap()
                .items_center()
                .gap(8.0)
                .px(16.0)
                .py(10.0)
                .children(|ui| {
                    styled_text(ui, &project.id, 11.0, t.muted_foreground, false, true, false);
                    if project.pinned {
                        render_node(ui, &badge_node("info", "Pinned"), cx, false);
                    }
                    if project.archived {
                        render_node(ui, &badge_node("neutral", "Archived"), cx, false);
                    }
                    // `flagButton` — gated on the flag's mutation pair.
                    for (flag, label) in [
                        (
                            if project.pinned { "unpin" } else { "pin" },
                            if project.pinned { "Unpin" } else { "Pin" },
                        ),
                        (
                            if project.archived {
                                "unarchive"
                            } else {
                                "archive"
                            },
                            if project.archived {
                                "Unarchive"
                            } else {
                                "Archive"
                            },
                        ),
                    ] {
                        if can_flag(flag) == Some(true) {
                            render_node(
                                ui,
                                &button_node("xs", "secondary", busy, None, None, vec![text_node(label)]),
                                cx,
                                false,
                            );
                        }
                    }
                });
        });

        // Rename — gated on `update` mutation.
        if can_update == Some(true) {
            surface_section(
                ui,
                cx,
                "Rename",
                None,
                None::<fn(&mut Ui<'_>, &mut MountCx)>,
                |ui, cx| {
                    group_box(ui, t, 0.0, 0.0, |ui| {
                        ui.row().w_fill().px(16.0).py(10.0).children(|ui| {
                            // `flex flex-col gap-2 sm:flex-row sm:items-end`.
                            ui.row()
                                .w_fill()
                                .items_end()
                                .gap(8.0)
                                .children(|ui| {
                                    field_label(ui, "Title", None, cx, |ui, cx| {
                                        render_node(
                                            ui,
                                            &input_node(&title_draft, &project.title),
                                            cx,
                                            false,
                                        );
                                    });
                                    let trimmed = title_draft.trim();
                                    render_node(
                                        ui,
                                        &button_node(
                                            "sm",
                                            "secondary",
                                            busy || trimmed.is_empty() || trimmed == project.title,
                                            None,
                                            None,
                                            vec![text_node("Rename")],
                                        ),
                                        cx,
                                        false,
                                    );
                                });
                        });
                    });
                },
            );
        }

        // Repos.
        surface_section(ui, cx, "Repos", None, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            if repos_supported.is_none() {
                render_node(ui, &skeleton_rows_node(2), cx, false);
            } else if repos_supported == Some(false)
                && matches!(cap, CapState::Ready(c) if c.read_only)
                && !project.repos.is_empty()
            {
                // Older hosts can return stored membership without live
                // repository inspection. Do not invent branch/dirty state.
                for repo in &project.repos {
                    render_node(ui, &message_group_node(&repo.root, repo.remote.as_deref()), cx, false);
                }
            } else if repos_supported == Some(false) {
                render_node(
                    ui,
                    &message_group_node(UNSUPPORTED_TEXT, None),
                    cx,
                    false,
                );
            } else if detail.repos_loading && detail.repos.is_none() {
                render_node(ui, &skeleton_rows_node(2), cx, false);
            } else if let Some(error) = &detail.repos_error {
                render_node(
                    ui,
                    &message_group_node("Repos unavailable", Some(error)),
                    cx,
                    false,
                );
            } else if let Some(repos) = &detail.repos {
                if repos.repos.is_empty() && repos.skipped.is_empty() {
                    render_node(ui, &message_group_node("No repos", None), cx, false);
                } else {
                    group_box(ui, t, 0.0, 0.0, |ui| {
                        for (i, repo) in repos.repos.iter().enumerate() {
                            if i > 0 {
                                hairline(ui, t);
                            }
                            repo_row(ui, repo, cx);
                        }
                        for (i, entry) in repos.skipped.iter().enumerate() {
                            if i > 0 || !repos.repos.is_empty() {
                                hairline(ui, t);
                            }
                            repo_skipped_row(ui, entry, cx);
                        }
                    });
                }
                if can_repos_mutation("repos add") == Some(true)
                    || can_repos_mutation("repos remove") == Some(true)
                {
                    group_box(ui, t, 0.0, 0.0, |ui| {
                        ui.row().w_fill().px(16.0).py(10.0).children(|ui| {
                            ui.column().w_fill().gap(8.0).children(|ui| {
                                field_label(
                                    ui,
                                    "Repo paths (one per line)",
                                    None,
                                    cx,
                                    |ui, cx| {
                                        render_node(
                                            ui,
                                            &component(
                                                UI_INPUT,
                                                "Textarea",
                                                json!({
                                                    "value": repo_paths,
                                                    "placeholder": "path/to/repo\npath/to/other-checkout",
                                                    "rows": 2,
                                                }),
                                                vec![],
                                            ),
                                            cx,
                                            false,
                                        );
                                    },
                                );
                                ui.row().gap(6.0).children(|ui| {
                                    if can_repos_mutation("repos add") == Some(true) {
                                        render_node(
                                            ui,
                                            &button_node(
                                                "xs",
                                                "secondary",
                                                busy || parsed_repo_paths.is_empty(),
                                                None,
                                                None,
                                                vec![text_node("Add repos")],
                                            ),
                                            cx,
                                            false,
                                        );
                                    }
                                    if can_repos_mutation("repos remove") == Some(true) {
                                        render_node(
                                            ui,
                                            &button_node(
                                                "xs",
                                                "secondary",
                                                busy || parsed_repo_paths.is_empty(),
                                                None,
                                                None,
                                                vec![text_node("Remove repos")],
                                            ),
                                            cx,
                                            false,
                                        );
                                    }
                                });
                            });
                        });
                    });
                }
            }
        });

        // Settings.
        surface_section(
            ui,
            cx,
            "Settings",
            None,
            None::<fn(&mut Ui<'_>, &mut MountCx)>,
            |ui, cx| {
                if settings_supported.is_none() {
                    render_node(ui, &skeleton_rows_node(2), cx, false);
                } else if settings_supported == Some(false) {
                    render_node(
                        ui,
                        &message_group_node(UNSUPPORTED_TEXT, None),
                        cx,
                        false,
                    );
                } else if detail.settings_loading && detail.settings.is_none() {
                    render_node(ui, &skeleton_rows_node(2), cx, false);
                } else if let Some(error) = &detail.settings_error {
                    render_node(
                        ui,
                        &message_group_node("Settings unavailable", Some(error)),
                        cx,
                        false,
                    );
                } else if let Some(settings) = &detail.settings {
                    let entries: Vec<(String, String)> = settings
                        .settings
                        .as_ref()
                        .map(|m| {
                            m.iter()
                                .filter_map(|(k, v)| {
                                    v.as_str().map(|vs| (k.clone(), vs.to_string()))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if entries.is_empty() {
                        render_node(
                            ui,
                            &message_group_node("No settings overrides", None),
                            cx,
                            false,
                        );
                    } else {
                        group_box(ui, t, 0.0, 0.0, |ui| {
                            for (i, (key, value)) in entries.iter().enumerate() {
                                if i > 0 {
                                    hairline(ui, t);
                                }
                                settings_row(ui, key, value, can_settings_mutation("settings unset") == Some(true), busy, cx);
                            }
                        });
                    }
                }
                if can_settings_mutation("settings set") == Some(true) {
                    group_box(ui, t, 0.0, 0.0, |ui| {
                        ui.row().w_fill().px(16.0).py(10.0).children(|ui| {
                            ui.row()
                                .w_fill()
                                .items_end()
                                .gap(8.0)
                                .children(|ui| {
                                    // `flex w-40 shrink-0 flex-col gap-1`.
                                    field_label(ui, "Key", Some(160.0), cx, |ui, cx| {
                                        render_node(
                                            ui,
                                            &input_node(&setting_key, "display.title"),
                                            cx,
                                            false,
                                        );
                                    });
                                    // `flex min-w-0 flex-1 flex-col gap-1`.
                                    field_label(ui, "Value", None, cx, |ui, cx| {
                                        render_node(
                                            ui,
                                            &input_node(&setting_value, ""),
                                            cx,
                                            false,
                                        );
                                    });
                                    render_node(
                                        ui,
                                        &button_node(
                                            "sm",
                                            "secondary",
                                            busy
                                                || setting_key.trim().is_empty()
                                                || setting_value.trim().is_empty(),
                                            None,
                                            None,
                                            vec![text_node("Set")],
                                        ),
                                        cx,
                                        false,
                                    );
                                });
                        });
                    });
                }
            },
        );
    });
}

/// `repos list` row — `SurfaceRow flex flex-col gap-0.5`: root +
/// badges line, then `branch · remote[ · submodules unknown]`.
fn repo_row(ui: &mut Ui<'_>, repo: &ProjectRepoLiveProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.row().w_fill().px(16.0).py(10.0).children(|ui| {
        ui.column().w_fill().gap(2.0).children(|ui| {
            ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &repo.root, 14.0, t.foreground, false, true, true);
                });
                if repo.dirty == Some(true) {
                    render_node(ui, &badge_node("warning", "Dirty"), cx, false);
                }
                if repo.has_submodules == Some(true) {
                    styled_text(ui, "Submodules", 11.0, t.muted_foreground, false, false, false);
                }
            });
            let mut line = repo
                .branch
                .clone()
                .unwrap_or_else(|| "branch unknown".to_string());
            line.push_str(&match &repo.remote {
                Some(remote) => format!(" · {remote}"),
                None => " · no remote".to_string(),
            });
            // #69 tri-state: null = probe failure/unknown.
            if repo.has_submodules.is_none() {
                line.push_str(" · submodules unknown");
            }
            styled_text(ui, &line, 12.0, t.muted_foreground, false, false, true);
        });
    });
}

/// `repos list` skipped row — `SurfaceRow` > `p font-mono text-xs
/// text-muted-foreground`.
fn repo_skipped_row(ui: &mut Ui<'_>, entry: &ProjectRepoSkippedProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.row().w_fill().px(16.0).py(10.0).children(|ui| {
        styled_text(
            ui,
            &format!("{} — skipped ({})", entry.root, entry.reason),
            12.0,
            t.muted_foreground,
            false,
            true,
            true,
        );
    });
}

/// Settings override row — `SurfaceRow flex items-center gap-2`:
/// key + value + gated Unset button.
fn settings_row(
    ui: &mut Ui<'_>,
    key: &str,
    value: &str,
    can_unset: bool,
    busy: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.row().w_fill().items_center().gap(8.0).px(16.0).py(10.0).children(|ui| {
        styled_text(ui, key, 12.0, t.muted_foreground, false, true, false);
        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
            styled_text(ui, value, 14.0, t.foreground, false, true, true);
        });
        if can_unset {
            render_node(
                ui,
                &button_node("xs", "ghost", busy, None, None, vec![text_node("Unset")]),
                cx,
                false,
            );
        }
    });
}

/* ----------------------------- discover view -------------------------- */

/// `ProjectsDiscoverView` — cap gate (unavailable/probing/
/// unsupported) or the main section with refresh action + repo rows.
fn discover_view(
    ui: &mut Ui<'_>,
    cap: &CapState,
    discover: &DiscoverSlotProps,
    cx: &mut MountCx,
) {
    let supported = supports(cap, "discover");
    let can_register = supports_mutation(cap, "register");

    if matches!(cap, CapState::Unavailable) {
        surface_section(ui, cx, "Discover", None, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            render_node(
                ui,
                &message_group_node(
                    "Projects plugin unavailable",
                    Some("Install or enable rebuildup.projects on this host and reopen."),
                ),
                cx,
                false,
            );
        });
        return;
    }
    if supported.is_none() {
        surface_section(ui, cx, "Discover", None, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            render_node(ui, &skeleton_rows_node(2), cx, false);
        });
        return;
    }
    if supported == Some(false) {
        surface_section(ui, cx, "Discover", None, None::<fn(&mut Ui<'_>, &mut MountCx)>, |ui, cx| {
            render_node(ui, &message_group_node(UNSUPPORTED_TEXT, None), cx, false);
        });
        return;
    }

    let result = discover.result.as_ref();
    let aria_label = if result.is_none() {
        "Discover repositories"
    } else {
        "Refresh discovery results"
    };
    let title = if result.is_none() {
        "Find git repositories in session panes"
    } else {
        "Re-run repository discovery"
    };
    let icon = if result.is_none() {
        "folder-search"
    } else {
        "refresh-cw"
    };

    surface_section(
        ui,
        cx,
        "Discover",
        Some(DISCOVER_DESC),
        Some(move |ui: &mut Ui<'_>, cx: &mut MountCx| {
            render_node(
                ui,
                &button_node(
                    "icon-sm",
                    "secondary",
                    discover.loading,
                    Some(aria_label),
                    Some(title),
                    vec![glyph_node(icon, 16.0)],
                ),
                cx,
                false,
            );
        }),
        |ui, cx| {
            let t = cx.tokens;
            match result {
                None => {}
                Some(r) if r.repos.is_empty() && r.skipped.is_empty() => {
                    render_node(
                        ui,
                        &message_group_node("No git repositories found in session panes", None),
                        cx,
                        false,
                    );
                }
                Some(r) => {
                    group_box(ui, t, 0.0, 0.0, |ui| {
                        for (i, repo) in r.repos.iter().enumerate() {
                            if i > 0 {
                                hairline(ui, t);
                            }
                            discover_repo_row(ui, repo, can_register == Some(true), discover, cx);
                        }
                        for entry in &r.skipped {
                            hairline(ui, t);
                            discover_skipped_row(ui, entry, cx);
                        }
                    });
                }
            }
        },
    );
}

/// Discover repo row — `SurfaceRow flex items-center gap-2`: root +
/// `remote · cwd` lines, then registered id or gated Register
/// button.
fn discover_repo_row(
    ui: &mut Ui<'_>,
    repo: &DiscoverRepoProps,
    can_register: bool,
    discover: &DiscoverSlotProps,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.row().w_fill().items_center().gap(8.0).px(16.0).py(10.0).children(|ui| {
        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
            styled_text(ui, &repo.root, 14.0, t.foreground, false, true, true);
            styled_text(
                ui,
                &format!(
                    "{} · cwd {}",
                    repo.remote.clone().unwrap_or_else(|| "no remote".to_string()),
                    repo.cwd
                ),
                12.0,
                t.muted_foreground,
                false,
                false,
                true,
            );
        });
        if let Some(project_id) = repo.registered_project_id.as_deref() {
            styled_text(ui, project_id, 11.0, t.muted_foreground, false, true, false);
        } else if can_register {
            render_node(
                ui,
                &button_node(
                    "xs",
                    "ghost",
                    discover.busy_root.is_some(),
                    None,
                    None,
                    vec![text_node("Register")],
                ),
                cx,
                false,
            );
        }
    });
}

/// Discover skipped row — `SurfaceRow` > `p text-xs
/// text-muted-foreground`.
fn discover_skipped_row(ui: &mut Ui<'_>, entry: &DiscoverSkippedProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.row().w_fill().px(16.0).py(10.0).children(|ui| {
        styled_text(
            ui,
            &format!("{} — skipped ({})", entry.cwd, entry.reason),
            12.0,
            t.muted_foreground,
            false,
            false,
            true,
        );
    });
}

/* ----------------------------- register view -------------------------- */

/// `ProjectsRegisterView` — `SurfaceSection "Register project"` with
/// the 4-column field grid + Register button; `null` unless the
/// `register` mutation is advertised.
fn register_view(ui: &mut Ui<'_>, cap: &CapState, register: &RegisterSlotProps, cx: &mut MountCx) {
    let t = cx.tokens;
    if supports_mutation(cap, "register") != Some(true) {
        return;
    }
    let path = register.path.clone().unwrap_or_default();
    let title = register.title.clone().unwrap_or_default();
    let id = register.id.clone().unwrap_or_default();
    let busy = register.busy;

    surface_section(
        ui,
        cx,
        "Register project",
        None,
        None::<fn(&mut Ui<'_>, &mut MountCx)>,
        |ui, cx| {
            group_box(ui, t, 0.0, 0.0, |ui| {
                ui.row().w_fill().px(16.0).py(10.0).children(|ui| {
                    ui.column().w_fill().gap(8.0).children(|ui| {
                        // `grid gap-2 sm:grid-cols-4` — Repo path spans
                        // two of four columns (issue #480).
                        ui.row().w_fill().items_start().gap(8.0).children(|ui| {
                            ui.column().w(Sizing::Percent(0.5)).min_w(0.0).children(|ui| {
                                field_label(ui, "Repo path", None, cx, |ui, cx| {
                                    render_node(
                                        ui,
                                        &input_node(&path, "path/to/repo"),
                                        cx,
                                        false,
                                    );
                                });
                            });
                            ui.column().w(Sizing::Percent(0.25)).min_w(0.0).children(|ui| {
                                field_label(ui, "Title", None, cx, |ui, cx| {
                                    render_node(
                                        ui,
                                        &input_node(&title, "optional"),
                                        cx,
                                        false,
                                    );
                                });
                            });
                            ui.column().w(Sizing::Percent(0.25)).min_w(0.0).children(|ui| {
                                field_label(ui, "Id", None, cx, |ui, cx| {
                                    render_node(
                                        ui,
                                        &input_node(&id, "optional"),
                                        cx,
                                        false,
                                    );
                                });
                            });
                        });
                        // `mt-2 flex` — Register button row.
                        ui.row().pt(8.0).children(|ui| {
                            render_node(
                                ui,
                                &button_node(
                                    "sm",
                                    "secondary",
                                    busy || path.trim().is_empty(),
                                    None,
                                    None,
                                    vec![text_node("Register")],
                                ),
                                cx,
                                false,
                            );
                        });
                    });
                });
            });
        },
    );
}

/* ------------------------------ surface view -------------------------- */

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cap: &CapState, cx: &mut MountCx) {
    let t = cx.tokens;
    let list_supported = supports(cap, "list");
    let machine = if props.machine.is_empty() {
        "local"
    } else {
        props.machine.as_str()
    };

    // `selected` — list project matching `selectedId`, falling back
    // to the detail fixture's project (the Web fixture's
    // `selectedProject` derivation).
    let selected_project: Option<&ProjectProps> = props
        .list
        .as_ref()
        .and_then(|l| {
            l.projects
                .iter()
                .find(|p| Some(p.id.as_str()) == props.selected_id.as_deref())
        })
        .or_else(|| {
            props.detail.as_ref().and_then(|d| {
                d.project.as_ref().filter(|p| {
                    Some(p.id.as_str()) == props.selected_id.as_deref()
                })
            })
        });

    // `flex h-full min-h-0 flex-col` > DialogPanel `p-6 space-y-4`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(24.0).gap(16.0).children(|ui| {
            // Intro paragraph — `text-sm text-muted-foreground`.
            styled_text(
                ui,
                &DESC.replace("{machine}", machine),
                14.0,
                t.muted_foreground,
                false,
                false,
                false,
            );

            // `flex flex-col gap-6` section stack.
            ui.column().w_fill().gap(24.0).children(|ui| {
                // Projects SurfaceSection (with action).
                let show_archived = props.show_archived;
                surface_section(
                    ui,
                    cx,
                    "Projects",
                    None,
                    Some(move |ui: &mut Ui<'_>, cx: &mut MountCx| {
                        // `flex items-center gap-2` action cluster:
                        // label(switch + "Show archived") + refresh.
                        ui.row().items_center().gap(8.0).children(|ui| {
                            ui.row().items_center().gap(8.0).children(|ui| {
                                render_node(
                                    ui,
                                    &component(
                                        UI_SWITCH,
                                        "Switch",
                                        json!({
                                            "checked": show_archived,
                                            "aria-label": "Show archived",
                                        }),
                                        vec![],
                                    ),
                                    cx,
                                    false,
                                );
                                styled_text(
                                    ui,
                                    "Show archived",
                                    12.0,
                                    cx.tokens.muted_foreground,
                                    false,
                                    false,
                                    false,
                                );
                            });
                            render_node(
                                ui,
                                &button_node(
                                    "icon-sm",
                                    "ghost",
                                    false,
                                    Some("Refresh projects"),
                                    None,
                                    vec![glyph_node("refresh-cw", 14.0)],
                                ),
                                cx,
                                false,
                            );
                        });
                    }),
                    |ui, cx| {
                        if list_supported.is_none() {
                            render_node(ui, &skeleton_rows_node(3), cx, false);
                        } else if list_supported == Some(false) {
                            render_node(
                                ui,
                                &message_group_node(UNSUPPORTED_TEXT, None),
                                cx,
                                false,
                            );
                        } else if props.list_loading && props.list.is_none() {
                            render_node(ui, &skeleton_rows_node(3), cx, false);
                        } else if let Some(error) = &props.list_error {
                            render_node(
                                ui,
                                &message_group_node("List failed", Some(error)),
                                cx,
                                false,
                            );
                        } else if let Some(list) = &props.list {
                            if list.projects.is_empty() {
                                render_node(
                                    ui,
                                    &message_group_node(
                                        "No projects registered",
                                        Some("Discover repos from session panes or register a repo path below."),
                                    ),
                                    cx,
                                    false,
                                );
                            } else {
                                let t = cx.tokens;
                                group_box(ui, t, 0.0, 0.0, |ui| {
                                    for (i, project) in list.projects.iter().enumerate() {
                                        if i > 0 {
                                            hairline(ui, t);
                                        }
                                        project_row(
                                            ui,
                                            project,
                                            props.selected_id.as_deref() == Some(project.id.as_str()),
                                            cx,
                                            false,
                                        );
                                    }
                                });
                            }
                        } else {
                            // `list === null` still renders the
                            // (empty) SurfaceGroup — the Web
                            // `list?.projects.map` yields no rows.
                            let t = cx.tokens;
                            group_box(ui, t, 0.0, 0.0, |_| {});
                        }
                    },
                );

                // Detail section — `SurfaceSection title={selected.title}`.
                if let (Some(project), Some(detail)) = (selected_project, props.detail.as_ref()) {
                    surface_section(
                        ui,
                        cx,
                        &project.title.clone(),
                        None,
                        None::<fn(&mut Ui<'_>, &mut MountCx)>,
                        |ui, cx| detail_view(ui, cap, project, detail, cx),
                    );
                }

                if let Some(discover) = props.discover.as_ref() {
                    discover_view(ui, cap, discover, cx);
                } else {
                    // The Web always mounts DiscoverSection — the
                    // fixture's absent slot still renders the cap
                    // gate branches with empty state.
                    discover_view(
                        ui,
                        cap,
                        &DiscoverSlotProps::default(),
                        cx,
                    );
                }

                if let Some(register) = props.register.as_ref() {
                    register_view(ui, cap, register, cx);
                } else {
                    register_view(ui, cap, &RegisterSlotProps::default(), cx);
                }
            });
        });
    });
}

/* ------------------------------ fixture -------------------------------- */

/// `ProjectsSurfaceFixture` — the story entry point. Every data
/// slot is prop-driven; `cap` keeps its absent-vs-null tri-state
/// via the raw manifest value.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let cap = match props.get("cap") {
        None => CapState::Probing,
        Some(Value::Null) => CapState::Unavailable,
        Some(v) => match serde_json::from_value::<CapFixture>(v.clone()) {
            Ok(c) => CapState::Ready(c),
            Err(_) => CapState::Unavailable,
        },
    };
    render_view(ui, &parsed, &cap, cx);
}

/// `ProjectsSurfaceStoryFixture` — the legacy `surfaces.projects`
/// seeded-fixture envelope (`capability`/`list.generatedAt`/
/// `list.error`, camelCase) adapted onto the registry prop shape so
/// both manifests share this renderer. The TS fixture seeds
/// `plugin_call` docs: absent `capability` resolves to the default
/// capability document (ready, full command set), `null` rejects
/// every call (unavailable) and `list.error` rejects the `list` call
/// with `plugin_error` — its message is `story: {error}` and
/// `projectsErrorText` formats `plugin error — {message}`.
pub fn render_story_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let mut adapted = props.clone();
    if let Some(obj) = adapted.as_object_mut() {
        let cap = match obj.remove("capability") {
            None => json!({
                "contractOk": true,
                "contract": "herdr-plugins.projects/v1",
                "commands": ["capability", "list", "show", "discover", "repos", "settings"],
                "mutationCommands": [
                    "update", "register", "pin", "unpin", "archive", "unarchive",
                    "settings set", "settings unset", "repos add", "repos remove",
                ],
                "readOnly": false,
            }),
            Some(Value::Null) => Value::Null,
            Some(v) => v,
        };
        obj.insert("cap".to_string(), cap);
        if let Some(list) = obj.get_mut("list").and_then(Value::as_object_mut) {
            if let Some(g) = list.remove("generatedAt") {
                list.insert("generated_at".to_string(), g);
            }
            if let Some(e) = list.remove("error").and_then(|v| v.as_str().map(str::to_string)) {
                obj.insert(
                    "listError".to_string(),
                    json!(format!("plugin error — story: {e}")),
                );
            }
        }
    }
    render_fixture(ui, &adapted, &[], cx);
}

/// `ProjectsGlyph` — lucide-class icon for fixture internals.
/// Approximations: `folder-search`→`Search`, `refresh-cw`→`Refresh`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "folder-search" => IconName::Search,
        "refresh-cw" => IconName::Refresh,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
