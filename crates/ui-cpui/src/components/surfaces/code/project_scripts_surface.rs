//! CPUI fixture-driven port of `src/components/plugins/code/ProjectScriptsSurface.tsx`
//! (issue #939, program #908 — `projects.scripts`).
//!
//! The Web surface splits into `ProjectScriptsSurface` (container:
//! capability probe, projects/scripts/runs/logs fetches, run/stop
//! mutations, selection state) and the pure
//! `ProjectScriptsSurfaceView` + `ProjectScriptsSurfaceFixture` story
//! entry point. This module ports the view: intro paragraph, the
//! capability gate (`cap === null` → unavailable group, `undefined` →
//! probing row), the Projects picker section with refresh action, the
//! ScriptsPane (project header, repo/shell selects, script rows with
//! inert auto-flag metadata and gated Run buttons), and the RunsPane
//! (run rows, RunDetail with stop gating and the log block).
//!
//! Fixture props are the view's own prop envelope in camelCase; nested
//! domain objects keep the TS field names — `ProjectSummary`/
//! `ProjectScriptsListResult`/`ScriptRun`/result envelopes stay
//! snake_case while `ProjectScript`'s own fields stay camelCase
//! (`runOnWorktreeCreate`, `asyncRun`, `previewUrl`,
//! `autoOpenPreview`), the same convention as
//! `controls_surface`/`handoffs_surface`.
//!
//! Recorded approximations:
//! - `cap` is read from the raw manifest value: absent → probing
//!   (`undefined`), `null` → unavailable, object → ready — the only
//!   place presence-vs-null is distinguishable.
//! - `selectedProjectId` is likewise tri-state: absent → auto-select
//!   the first project (the Web fixture's `useState` initializer),
//!   `null` → none selected, string → pinned.
//! - `repoRoot` absent/`null` both fall through to the Web
//!   `repoRoot ?? repos[0]?.root` display fallback; explicit strings
//!   render verbatim even when not a member root.
//! - `SurfaceGroup`/`SurfaceRow` composites that carry custom
//!   classNames (script rows `flex items-start gap-2`, the RunDetail
//!   group `p-3 gap-3`, the sm:grid-cols-2 wrapper, the sm:border-l
//!   right column) are hand-rendered with the same box metrics;
//!   divide-y hairlines are 1px rows.
//! - `SurfaceSection`'s `action` slot is not modeled by the manifest;
//!   sections with a refresh action emit `SurfacePanelHeader` nodes
//!   whose children are the action buttons (the registered renderer's
//!   actions slot).
//! - `Tooltip` popups (single-repo root, AutoFlags explanation) are
//!   interaction scope (#940) — only the trigger text renders.
//! - `tabular-nums`, `toLocaleString` (`formatTime` → ISO
//!   `YYYY-MM-DD HH:MM` slice), select popups and `max-h-*` scroll
//!   clips are unported, same classes as the artifacts/controls
//!   ports.

use cpui::accesskit::Role;
use cpui::{IconName, Key, Rect, Sizing, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::overlay::type_line_height;
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::{Tokens, RADIUS_XL};

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const LAYOUT: &str = "src/components/plugins/surfaceLayout.tsx";

const DESC: &str = "Project-defined scripts from the rebuildup.projects plugin. Runs execute in dedicated herdr workspaces; results and logs are reported as the plugin records them.";

const UNSUPPORTED_TEXT: &str = "not supported by this plugin version";

const SCRIPT_SOURCE_LABELS: [(&str, &str); 4] = [
    ("override", "override"),
    ("env-default", "env default"),
    ("t3.json", "t3.json"),
    ("builtin", "builtin"),
];

const SHELL_SOURCE_LABELS: [(&str, &str); 3] = [
    ("flag", "explicit (--shell)"),
    ("process_info", "detected from pane"),
    ("host_default", "host default (auto-detected)"),
];

/* ------------------------------- props -------------------------------- */

/// `ProjectScriptsSurfaceFixture` prop envelope (camelCase). `cap`
/// and `selectedProjectId` are intentionally absent — they are read
/// from the raw manifest value in `render_fixture` because serde
/// cannot distinguish absent from explicit `null`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    projects: ProjectsSlotProps,
    repo_root: Option<String>,
    shell: String,
    scripts: ScriptsSlotProps,
    runs: RunsSlotProps,
    selected_run_id: Option<String>,
    run_logs: RunLogsSlotProps,
    stop_busy: bool,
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
/// unavailable (`null`), ready (object). Owned so `CapFixture` can
/// move out of the parsed manifest value.
#[derive(Debug)]
enum CapState {
    Probing,
    Unavailable,
    Ready(CapFixture),
}

impl CapState {
    fn cap(&self) -> Option<&CapFixture> {
        match self {
            Self::Ready(c) => Some(c),
            _ => None,
        }
    }
}

/// `selectedProjectId` tri-state — auto (absent), none (`null`),
/// pinned (string).
#[derive(Debug)]
enum ProjectSelection {
    Auto,
    None,
    Id(String),
}

/// `ProjectsSlot` — `{result, loading, error}`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct ProjectsSlotProps {
    result: Option<ProjectsListResultProps>,
    loading: bool,
    error: Option<String>,
}

/// `ScriptsSlot` + the fixture's `busyName` extension.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct ScriptsSlotProps {
    result: Option<ProjectScriptsListResultProps>,
    loading: bool,
    error: Option<String>,
    busy_name: Option<String>,
}

/// `RunsSlot` — `{runs, loading, error}`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct RunsSlotProps {
    runs: Option<Vec<ScriptRunProps>>,
    loading: bool,
    error: Option<String>,
}

/// `RunLogsSlot` — `{result, loading, error}`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct RunLogsSlotProps {
    result: Option<ScriptLogsResultProps>,
    loading: bool,
    error: Option<String>,
}

/* --------------------------- domain objects --------------------------- */

/// `ProjectRepoRef` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RepoRefProps {
    root: String,
    remote: Option<String>,
}

/// `ProjectSummary` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ProjectSummaryProps {
    id: String,
    title: String,
    repos: Vec<RepoRefProps>,
    pinned: bool,
    archived: bool,
}

/// `ProjectsListResult` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ProjectsListResultProps {
    projects: Vec<ProjectSummaryProps>,
    generated_at: Option<String>,
}

/// `ProjectScript` — camelCase TS fields (`runOnWorktreeCreate`,
/// `asyncRun`, `previewUrl`, `autoOpenPreview`).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct ProjectScriptProps {
    id: String,
    name: String,
    command: String,
    icon: Option<String>,
    run_on_worktree_create: bool,
    run_on_settle: bool,
    stop_on_settle: bool,
    async_run: bool,
    preview_url: Option<String>,
    auto_open_preview: bool,
    source: String,
}

/// `ProjectScriptsListResult` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ProjectScriptsListResultProps {
    project_id: Option<String>,
    repo_root: Option<String>,
    scripts: Vec<ProjectScriptProps>,
    generated_at: Option<String>,
}

/// `ScriptRunScriptRef` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RunScriptRefProps {
    id: Option<String>,
    name: Option<String>,
    command: Option<String>,
    source: Option<String>,
}

/// `ScriptRunRepoRef` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RunRepoRefProps {
    root: Option<String>,
    remote: Option<String>,
}

/// `ScriptRun` — snake_case TS fields (schema v2 + #67 shell fields).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ScriptRunProps {
    run_id: String,
    project_id: Option<String>,
    script: Option<RunScriptRefProps>,
    repo: Option<RunRepoRefProps>,
    pane_id: Option<String>,
    workspace_id: Option<String>,
    tab_id: Option<String>,
    cwd: Option<String>,
    command_line: Option<String>,
    script_path: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    exit_code: Option<f64>,
    result: String,
    host: Option<String>,
    session_key: Option<String>,
    stop_requested_at: Option<String>,
    shell_family: Option<String>,
    shell_source: Option<String>,
    log_path: Option<String>,
    error: Option<String>,
}

/// `ScriptLogsResult` — snake_case TS fields.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ScriptLogsResultProps {
    run_id: String,
    run: Option<ScriptRunProps>,
    log_path: Option<String>,
    log: Option<String>,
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

/// Semantic button surface for composite picker rows — full-size
/// canvas carries `Role::Button` + the DOM `textContent` label and
/// records `click:{action}` (the fixture passes the label itself —
/// evidence-only; the live path passes stable `Scripts *` actions).
/// Mirrors `controls_surface::row_button` / `projects_surface`'s.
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

/// `supports` — probing/unavailable cap → `None`; ready cap checks
/// the top-level `commands` set.
fn supports(cap: &CapState, command: &str) -> Option<bool> {
    Some(cap.cap()?.commands.iter().any(|c| c == command))
}

/// `supportsMutation` — probing/unavailable cap → `None`; checks the
/// command+subcommand pair in `mutation_commands` (projects has NO
/// local allowlist — the pair itself is the gate).
fn supports_mutation(cap: &CapState, command: &str) -> Option<bool> {
    Some(cap.cap()?.mutation_commands.iter().any(|c| c == command))
}

/// `formatTime` — `null`/`""` → `—`; otherwise `toLocaleString`,
/// approximated as the ISO `YYYY-MM-DD HH:MM` slice.
fn format_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };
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

/// `resultStatus` → `StatusBadgeStatus` (verbatim).
fn result_status(result: &str) -> &'static str {
    match result {
        "success" => "ok",
        "failed" => "error",
        "running" | "stopping" | "stop_unconfirmed" => "warning",
        _ => "neutral",
    }
}

/// `isActiveScriptRunResult` — `running`/`stopping`/
/// `stop_unconfirmed` stay reconcilable.
fn is_active_result(result: &str) -> bool {
    matches!(result, "running" | "stopping" | "stop_unconfirmed")
}

fn script_source_label(source: &str) -> &str {
    SCRIPT_SOURCE_LABELS
        .iter()
        .find(|(k, _)| *k == source)
        .map(|(_, v)| *v)
        .unwrap_or(source)
}

fn shell_source_label(source: &str) -> &str {
    SHELL_SOURCE_LABELS
        .iter()
        .find(|(k, _)| *k == source)
        .map(|(_, v)| *v)
        .unwrap_or(source)
}

/// `AutoFlags` text — `Auto: {flags} · not wired` or `None`.
fn auto_flags_text(script: &ProjectScriptProps) -> Option<String> {
    let mut flags: Vec<&str> = Vec::new();
    if script.run_on_worktree_create {
        flags.push("worktree create");
    }
    if script.run_on_settle {
        flags.push("settle");
    }
    if script.stop_on_settle {
        flags.push("stop on settle");
    }
    if script.async_run {
        flags.push("async");
    }
    if flags.is_empty() {
        None
    } else {
        Some(format!("Auto: {} · not wired", flags.join(", ")))
    }
}

/// `exit_code` display — integer formatting (`exit 0`, never
/// `exit 0.0`).
fn exit_label(code: f64) -> String {
    if code.fract() == 0.0 {
        format!("exit {}", code as i64)
    } else {
        format!("exit {code}")
    }
}

/// `run.script?.name ?? run.script?.id ?? run.run_id` — run picker
/// row fallback.
fn run_script_label(run: &ScriptRunProps) -> String {
    run.script
        .as_ref()
        .and_then(|s| s.name.clone().or_else(|| s.id.clone()))
        .unwrap_or_else(|| run.run_id.clone())
}

/// `run.script?.name ?? run.script?.id ?? "—"` — RunDetail `Script`
/// field fallback.
fn detail_script_label(run: &ScriptRunProps) -> String {
    run.script
        .as_ref()
        .and_then(|s| s.name.clone().or_else(|| s.id.clone()))
        .unwrap_or_else(|| "—".to_string())
}

/// `run.repo?.root ?? run.cwd ?? run.run_id` — run picker row
/// fallback.
fn run_repo_label(run: &ScriptRunProps) -> String {
    run.repo
        .as_ref()
        .and_then(|r| r.root.clone())
        .or_else(|| run.cwd.clone())
        .unwrap_or_else(|| run.run_id.clone())
}

/// `run.repo?.root ?? run.cwd ?? "—"` — RunDetail `Repo` field
/// fallback.
fn detail_repo_label(run: &ScriptRunProps) -> String {
    run.repo
        .as_ref()
        .and_then(|r| r.root.clone())
        .or_else(|| run.cwd.clone())
        .unwrap_or_else(|| "—".to_string())
}

/* ------------------------------ surface bits -------------------------- */

/// `SurfaceGroup` box — `rounded-xl border border-border/60
/// bg-card/40`. Hand-rendered so composite button rows can be direct
/// children; `pad`/`gap` cover the RunDetail `p-3 gap-3` override.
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

/// `CapabilityMessage` — cap-null → unavailable row; supported-null →
/// probing row; supported-false → unsupported row; else nothing.
fn capability_message(
    ui: &mut Ui<'_>,
    cap: &CapState,
    supported: Option<bool>,
    command: Option<&str>,
    cx: &mut MountCx,
) {
    if matches!(cap, CapState::Unavailable) {
        render_node(
            ui,
            &layout_node(
                "SurfaceGroup",
                json!({}),
                vec![layout_node(
                    "SurfaceRow",
                    json!({
                        "title": "Projects plugin unavailable",
                        "description": "Install or enable rebuildup.projects on this host and reopen.",
                    }),
                    vec![],
                )],
            ),
            cx,
            false,
        );
        return;
    }
    match supported {
        None => {
            render_node(
                ui,
                &layout_node(
                    "SurfaceGroup",
                    json!({}),
                    vec![layout_node(
                        "SurfaceLoadingRow",
                        json!({}),
                        vec![text_node("Checking plugin capabilities…")],
                    )],
                ),
                cx,
                false,
            );
        }
        Some(false) => {
            let description = command.map(|c| format!("({c})")).unwrap_or_default();
            render_node(
                ui,
                &layout_node(
                    "SurfaceGroup",
                    json!({}),
                    vec![layout_node(
                        "SurfaceRow",
                        json!({
                            "title": UNSUPPORTED_TEXT,
                            "description": description,
                        }),
                        vec![],
                    )],
                ),
                cx,
                false,
            );
        }
        Some(true) => {}
    }
}

/// Refresh `icon-xs` ghost button node — `RefreshIcon` child.
fn refresh_button_node(aria_label: &str, refreshing: bool) -> Node {
    component(
        UI_BUTTON,
        "Button",
        json!({
            "size": "icon-xs",
            "variant": "ghost",
            "disabled": refreshing,
            "aria-label": aria_label,
        }),
        vec![component(
            UI_REFRESH_ICON,
            "RefreshIcon",
            json!({ "refreshing": refreshing, "size": "sm" }),
            vec![],
        )],
    )
}

/// `SurfaceSkeletonRows` node (default 3 rows).
fn skeleton_rows_node() -> Node {
    layout_node("SurfaceSkeletonRows", json!({ "rows": 3 }), vec![])
}

/// `SurfaceGroup` > single `SurfaceRow` (title + optional description).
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

/* ---------------------------- picker rows ----------------------------- */

/// DOM `textContent` of a project picker `<button>` — title +
/// `id · N repo(s)` + optional `Pinned`, concatenated without
/// separators (JSX whitespace-only lines are stripped).
fn project_row_label(project: &ProjectSummaryProps) -> String {
    let mut label = project.title.clone();
    label.push_str(&format!(
        "{} · {} repo{}",
        project.id,
        project.repos.len(),
        if project.repos.len() == 1 { "" } else { "s" }
    ));
    if project.pinned {
        label.push_str("Pinned");
    }
    label
}

/// One project picker row — `flex w-full items-center gap-2 px-3
/// py-2.5 text-left` + `bg-accent` when selected. `live` swaps the
/// evidence-only label event for the stable `Scripts project:<id>`
/// action the panel host routes.
fn project_row(
    ui: &mut Ui<'_>,
    project: &ProjectSummaryProps,
    selected: bool,
    live: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let label = project_row_label(project);
    let action = if live {
        format!("Scripts project:{}", project.id)
    } else {
        label.clone()
    };
    row_button(ui, cx, &label, &action, |ui, cx| {
        let mut row = ui.row().w_fill().items_center().gap(8.0).px(16.0).py(10.0);
        if selected {
            row = row.bg(t.accent);
        }
        row.children(|ui| {
            // `min-w-0 flex-1` — title + id/repo-count lines.
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                styled_text(ui, &project.title, 14.0, t.foreground, true, false, true);
                styled_text(
                    ui,
                    &format!(
                        "{} · {} repo{}",
                        project.id,
                        project.repos.len(),
                        if project.repos.len() == 1 { "" } else { "s" }
                    ),
                    12.0,
                    t.muted_foreground,
                    false,
                    true,
                    true,
                );
            });
            if project.pinned {
                render_node(ui, &badge_node("neutral", "Pinned"), cx, false);
            }
        });
    });
}

/// DOM `textContent` of a run picker `<button>` — result badge +
/// script label + `repo · started` + optional `exit N`.
fn run_row_label(run: &ScriptRunProps) -> String {
    let mut label = run.result.clone();
    label.push_str(&run_script_label(run));
    label.push_str(&format!(
        "{} · {}",
        run_repo_label(run),
        format_time(run.started_at.as_deref())
    ));
    if let Some(code) = run.exit_code {
        label.push_str(&exit_label(code));
    }
    label
}

/// One run picker row — `flex w-full items-center gap-2 px-3 py-2.5
/// text-left` + `bg-accent` when selected. `live` swaps the
/// evidence-only label event for the stable `Scripts run:<id>`
/// action the panel host routes.
fn run_row(ui: &mut Ui<'_>, run: &ScriptRunProps, selected: bool, live: bool, cx: &mut MountCx) {
    let t = cx.tokens;
    let label = run_row_label(run);
    let action = if live {
        format!("Scripts run:{}", run.run_id)
    } else {
        label.clone()
    };
    row_button(ui, cx, &label, &action, |ui, cx| {
        let mut row = ui.row().w_fill().items_center().gap(8.0).px(16.0).py(10.0);
        if selected {
            row = row.bg(t.accent);
        }
        row.children(|ui| {
            render_node(
                ui,
                &badge_node(result_status(&run.result), &run.result),
                cx,
                false,
            );
            // `min-w-0 flex-1` — name + `repo · started` lines.
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                styled_text(
                    ui,
                    &run_script_label(run),
                    14.0,
                    t.foreground,
                    false,
                    false,
                    true,
                );
                styled_text(
                    ui,
                    &format!(
                        "{} · {}",
                        run_repo_label(run),
                        format_time(run.started_at.as_deref())
                    ),
                    12.0,
                    t.muted_foreground,
                    false,
                    true,
                    true,
                );
            });
            if let Some(code) = run.exit_code {
                styled_text(
                    ui,
                    &exit_label(code),
                    12.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
            }
        });
    });
}

/// Closed `Select` node — trigger + value display. `fill` mirrors the
/// stretched trigger inside the flex-col labels. The Web trigger's
/// accessible name is the select `value` (Base UI drops the wrapper
/// `aria-label`), while `SelectValue` shows the item label — the
/// `aria-label` prop carries the raw value for the combobox name.
fn select_node(value: &str, display: &str) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": value }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            json!({ "fill": true, "aria-label": value }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(display)],
            )],
        )],
    )
}

/// `label.flex.flex-col.gap-1.text-xs.text-muted-foreground` —
/// "Repo"/"Shell" field wrapper.
fn field_label(
    ui: &mut Ui<'_>,
    label: &str,
    cx: &mut MountCx,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    let t = cx.tokens;
    ui.column().w_fill().gap(4.0).children(|ui| {
        styled_text(ui, label, 12.0, t.muted_foreground, false, false, false);
        build(ui, cx);
    });
}

/* ---------------------------- scripts pane ---------------------------- */

/// `ScriptsPane` — left column: project header, repo/shell selects,
/// then the scripts group states. `live` swaps the paint-only repo
/// `Select` for the native one that emits `click:Scripts repo:*`;
/// mutation controls stay hidden because `render_live` strips
/// `mutation_commands` from the capability (read-back only, #1814).
#[allow(clippy::too_many_arguments)]
fn scripts_pane(
    ui: &mut Ui<'_>,
    cap: &CapState,
    project: &ProjectSummaryProps,
    repo_root: Option<&str>,
    shell: &str,
    scripts: &ScriptsSlotProps,
    live: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let supported = supports(cap, "scripts");
    let can_run = supports_mutation(cap, "scripts run");

    // `cap === null || supported === null || supported === false` →
    // CapabilityMessage. `supports` returns `None` for both probing
    // and unavailable caps; the message distinguishes via `cap`.
    if matches!(cap, CapState::Unavailable) || supported != Some(true) {
        capability_message(ui, cap, supported, Some("scripts"), cx);
        return;
    }

    // `flex min-w-0 flex-col gap-3`.
    ui.column().w_fill().min_w(0.0).gap(12.0).children(|ui| {
        // Project header — `flex min-w-0 items-center gap-2`.
        ui.row()
            .w_fill()
            .min_w(0.0)
            .items_center()
            .gap(8.0)
            .children(|ui| {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &project.title, 14.0, t.foreground, true, false, true);
                    styled_text(ui, &project.id, 12.0, t.muted_foreground, false, true, true);
                });
                if project.pinned {
                    render_node(ui, &badge_node("neutral", "Pinned"), cx, false);
                }
            });

        // Repo selector — multi-repo select, single-repo muted mono
        // text (tooltip unported), none → nothing.
        if project.repos.len() > 1 {
            let value = repo_root
                .map(str::to_string)
                .or_else(|| project.repos.first().map(|r| r.root.clone()))
                .unwrap_or_default();
            field_label(ui, "Repo", cx, |ui, cx| {
                if live {
                    // Native select — the repo pick re-issues
                    // `scripts list <project> --repo ROOT`.
                    let options: Vec<(String, String)> = project
                        .repos
                        .iter()
                        .map(|r| (r.root.clone(), r.root.clone()))
                        .collect();
                    let mut selected = value.clone();
                    if ui
                        .select(&mut selected, &options)
                        .w_fill()
                        .small()
                        .aria_label("Repo")
                        .changed()
                    {
                        cx.events.push(format!("click:Scripts repo:{selected}"));
                    }
                } else {
                    render_node(ui, &select_node(&value, &value), cx, false);
                }
            });
        } else if project.repos.len() == 1 {
            styled_text(
                ui,
                project.repos[0].root.as_str(),
                12.0,
                t.muted_foreground,
                false,
                true,
                true,
            );
        }

        // Shell selector — only when `scripts run` is supported. The
        // Web `<SelectValue />` renders the raw value, not the item
        // label, so `auto` stays `auto` in the closed trigger.
        if can_run == Some(true) {
            field_label(ui, "Shell", cx, |ui, cx| {
                render_node(ui, &select_node(shell, shell), cx, false);
            });
        }

        // Scripts group states.
        if project.repos.is_empty() {
            render_node(
                ui,
                &message_group_node("This project has no repos", None),
                cx,
                false,
            );
        } else if scripts.loading && scripts.result.is_none() {
            render_node(ui, &skeleton_rows_node(), cx, false);
        } else if let Some(error) = &scripts.error {
            render_node(
                ui,
                &message_group_node("Scripts unavailable", Some(error)),
                cx,
                false,
            );
        } else if let Some(result) = &scripts.result {
            if result.scripts.is_empty() {
                render_node(
                    ui,
                    &message_group_node(
                        "No scripts resolved",
                        Some("The plugin resolved no scripts for this project/repo."),
                    ),
                    cx,
                    false,
                );
            } else {
                // `SurfaceGroup` of `SurfaceRow flex items-start gap-2`
                // script rows — hand-rendered (custom className).
                group_box(ui, t, 0.0, 0.0, |ui| {
                    for (i, script) in result.scripts.iter().enumerate() {
                        if i > 0 {
                            hairline(ui, t);
                        }
                        script_row(ui, script, project, scripts, can_run == Some(true), cx);
                    }
                });
            }
        }

        // `canRun === false` → unsupported note group.
        if can_run == Some(false) {
            render_node(
                ui,
                &message_group_node(UNSUPPORTED_TEXT, Some("(scripts run)")),
                cx,
                false,
            );
        }
    });
}

/// One script row — `SurfaceRow` with `flex items-start gap-2`:
/// content column (`min-w-0 flex-1`) + gated Run `Button xs
/// secondary`.
fn script_row(
    ui: &mut Ui<'_>,
    script: &ProjectScriptProps,
    project: &ProjectSummaryProps,
    scripts: &ScriptsSlotProps,
    can_run: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let busy = scripts.busy_name.as_deref() == Some(script.name.as_str());
    ui.row()
        .w_fill()
        .items_start()
        .gap(8.0)
        .px(16.0)
        .py(10.0)
        .children(|ui| {
            // `min-w-0 flex-1` content.
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                // `flex items-center gap-1.5` — name + source label.
                ui.row().items_center().gap(6.0).children(|ui| {
                    styled_text(ui, &script.name, 14.0, t.foreground, true, false, true);
                    if !script.source.is_empty() {
                        styled_text(
                            ui,
                            script_source_label(&script.source),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    }
                });
                styled_text(
                    ui,
                    &script.command,
                    12.0,
                    t.muted_foreground,
                    false,
                    true,
                    true,
                );
                if let Some(flags) = auto_flags_text(script) {
                    styled_text(ui, &flags, 12.0, t.muted_foreground, false, false, false);
                }
            });
            if can_run {
                let disabled = busy || project.repos.is_empty();
                render_node(
                    ui,
                    &component(
                        UI_BUTTON,
                        "Button",
                        json!({
                            "size": "xs",
                            "variant": "secondary",
                            "disabled": disabled,
                        }),
                        vec![text_node(if busy { "Running…" } else { "Run" })],
                    ),
                    cx,
                    false,
                );
            }
        });
}

/* ------------------------------ run detail ---------------------------- */

/// `dl` row — `flex gap-2`: `dt w-16 shrink-0 text-muted-foreground`
/// + `dd min-w-0 flex-1` (truncate unless noted).
fn detail_row(
    ui: &mut Ui<'_>,
    label: &str,
    value: &str,
    mono: bool,
    destructive: bool,
    truncate: bool,
    cx: &MountCx,
) {
    let t = cx.tokens;
    ui.row().w_fill().gap(8.0).children(|ui| {
        // `w-16 shrink-0` = 64px fixed label column.
        ui.column().w(64.0).children(|ui| {
            styled_text(ui, label, 12.0, t.muted_foreground, false, false, false);
        });
        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
            styled_text(
                ui,
                value,
                12.0,
                if destructive {
                    t.destructive
                } else {
                    t.foreground
                },
                false,
                mono,
                truncate,
            );
        });
    });
}

/// Bordered mono `<pre>` block — `max-h-*` clip (scroll unported).
fn pre_block(ui: &mut Ui<'_>, t: Tokens, max_h: f32, text: &str) {
    ui.column()
        .w_fill()
        .max_h(max_h)
        .overflow_hidden()
        .rounded(6.0)
        .border(1.0, t.border)
        .bg(t.muted.alpha(0.4))
        .p(8.0)
        .children(|ui| {
            styled_text(ui, text, 12.0, t.foreground, false, true, false);
        });
}

/// `RunDetail` — `SurfaceGroup divided={false}` + `flex flex-col
/// gap-3 p-3` (hand-rendered box): header row (run_id + badge + exit
/// + Stop), stopping notes, `dl` fields, command_line `<pre>`, and
///   the Log block.
fn run_detail(
    ui: &mut Ui<'_>,
    run: &ScriptRunProps,
    can_stop: bool,
    busy: bool,
    logs: &RunLogsSlotProps,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    group_box(ui, t, 12.0, 12.0, |ui| {
        // `flex flex-wrap items-center gap-2`.
        ui.row()
            .w_fill()
            .flex_wrap()
            .items_center()
            .gap(8.0)
            .children(|ui| {
                styled_text(ui, &run.run_id, 12.0, t.foreground, false, true, true);
                render_node(
                    ui,
                    &badge_node(result_status(&run.result), &run.result),
                    cx,
                    false,
                );
                if let Some(code) = run.exit_code {
                    styled_text(
                        ui,
                        &exit_label(code),
                        12.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                }
                if is_active_result(&run.result) && can_stop {
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "xs",
                                "variant": "secondary",
                                "disabled": busy,
                            }),
                            vec![text_node("Stop")],
                        ),
                        cx,
                        false,
                    );
                }
            });

        if run.result == "stopping" || run.result == "stop_unconfirmed" {
            let mut line = if run.result == "stopping" {
                "Stop requested — awaiting exit confirmation".to_string()
            } else {
                "Stop requested but exit could not be confirmed — still reconciling".to_string()
            };
            if let Some(at) = run.stop_requested_at.as_deref() {
                line.push_str(&format!(" (since {})", format_time(Some(at))));
            }
            styled_text(ui, &line, 12.0, t.muted_foreground, false, false, false);
        }

        // `dl flex flex-col gap-1 text-xs`.
        ui.column().w_fill().gap(4.0).children(|ui| {
            detail_row(
                ui,
                "Script",
                &detail_script_label(run),
                false,
                false,
                true,
                cx,
            );
            detail_row(ui, "Repo", &detail_repo_label(run), true, false, true, cx);
            detail_row(
                ui,
                "Started",
                &format_time(run.started_at.as_deref()),
                false,
                false,
                false,
                cx,
            );
            detail_row(
                ui,
                "Finished",
                &format_time(run.finished_at.as_deref()),
                false,
                false,
                false,
                cx,
            );
            if run.stop_requested_at.is_some() {
                detail_row(
                    ui,
                    "Stop req.",
                    &format_time(run.stop_requested_at.as_deref()),
                    false,
                    false,
                    false,
                    cx,
                );
            }
            if let Some(family) = run.shell_family.as_deref() {
                let mut value = family.to_string();
                if let Some(source) = run.shell_source.as_deref() {
                    value.push_str(&format!(" · {}", shell_source_label(source)));
                }
                detail_row(ui, "Shell", &value, false, false, false, cx);
            }
            if run.host.is_some() || run.session_key.is_some() {
                let mut value = run.host.clone().unwrap_or_else(|| "—".to_string());
                if let Some(key) = run.session_key.as_deref() {
                    value.push_str(&format!(" · {key}"));
                }
                detail_row(ui, "Host", &value, true, false, true, cx);
            }
            if let Some(error) = run.error.as_deref() {
                detail_row(ui, "Error", error, false, true, false, cx);
            }
        });

        // `command_line` pre — `max-h-24` (96px) clip.
        if let Some(command_line) = run.command_line.as_deref() {
            pre_block(ui, t, 96.0, command_line);
        }

        styled_text(ui, "Log", 12.0, t.muted_foreground, true, false, false);
        if logs.loading {
            styled_text(
                ui,
                "Loading log…",
                12.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
        } else if let Some(error) = &logs.error {
            styled_text(
                ui,
                &format!("Log unavailable: {error}"),
                12.0,
                t.destructive,
                false,
                false,
                false,
            );
        } else {
            let log = logs
                .result
                .as_ref()
                .and_then(|r| r.log.as_deref())
                .filter(|l| !l.is_empty());
            match log {
                Some(log) => pre_block(ui, t, 192.0, log),
                None => styled_text(
                    ui,
                    "No log captured for this run",
                    12.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                ),
            }
        }
    });
}

/* ------------------------------ runs pane ----------------------------- */

/// `RunsPane` — `SurfaceSection title="Runs"` with refresh action in
/// the main branch; early-return branches render the section without
/// the action (matching the Web markup).
#[allow(clippy::too_many_arguments)]
fn runs_pane(
    ui: &mut Ui<'_>,
    cap: &CapState,
    runs: &RunsSlotProps,
    selected_run_id: Option<&str>,
    logs: &RunLogsSlotProps,
    stop_busy: bool,
    live: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let can_stop = supports_mutation(cap, "scripts stop");
    let supported = supports(cap, "scripts");

    // Early returns — `SurfaceSection title="Runs"` WITHOUT action.
    if matches!(cap, CapState::Unavailable) || supported != Some(true) {
        ui.column().w_fill().gap(8.0).children(|ui| {
            render_node(
                ui,
                &layout_node("SurfacePanelHeader", json!({ "title": "Runs" }), vec![]),
                cx,
                false,
            );
            capability_message(ui, cap, supported, Some("scripts"), cx);
        });
        return;
    }
    if runs.loading && runs.runs.is_none() {
        render_node(
            ui,
            &layout_node(
                "SurfaceSection",
                json!({ "title": "Runs" }),
                vec![skeleton_rows_node()],
            ),
            cx,
            false,
        );
        return;
    }
    if let Some(error) = &runs.error {
        render_node(
            ui,
            &layout_node(
                "SurfaceSection",
                json!({ "title": "Runs" }),
                vec![message_group_node("Runs unavailable", Some(error))],
            ),
            cx,
            false,
        );
        return;
    }

    // Main branch — `SurfaceSection` with the refresh action.
    ui.column().w_fill().gap(8.0).children(|ui| {
        render_node(
            ui,
            &layout_node(
                "SurfacePanelHeader",
                json!({ "title": "Runs" }),
                vec![refresh_button_node("Refresh runs", runs.loading)],
            ),
            cx,
            false,
        );

        let run_list: &[ScriptRunProps] = runs.runs.as_deref().unwrap_or(&[]);
        if runs.runs.is_some() && run_list.is_empty() {
            render_node(
                ui,
                &message_group_node("No script runs recorded", None),
                cx,
                false,
            );
        } else {
            // `runList === null` still renders the (empty) group —
            // the Web `runList?.map` yields no rows.
            group_box(ui, t, 0.0, 0.0, |ui| {
                for (i, run) in run_list.iter().enumerate() {
                    if i > 0 {
                        hairline(ui, t);
                    }
                    run_row(
                        ui,
                        run,
                        selected_run_id == Some(run.run_id.as_str()),
                        live,
                        cx,
                    );
                }
            });
        }

        if can_stop == Some(false) {
            render_node(
                ui,
                &message_group_node(UNSUPPORTED_TEXT, Some("(scripts stop)")),
                cx,
                false,
            );
        }

        if let Some(run) = run_list
            .iter()
            .find(|r| Some(r.run_id.as_str()) == selected_run_id)
        {
            run_detail(ui, run, can_stop == Some(true), stop_busy, logs, cx);
        }
    });
}

/* ------------------------------ surface view -------------------------- */

fn render_view(
    ui: &mut Ui<'_>,
    props: &FixtureProps,
    cap: &CapState,
    selection: &ProjectSelection,
    live: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let projects_supported = supports(cap, "list");

    // `selectedProject` — auto resolves to the first project.
    let projects_result = props.projects.result.as_ref();
    let selected_project_id: Option<&str> = match selection {
        ProjectSelection::Auto => projects_result
            .and_then(|r| r.projects.first())
            .map(|p| p.id.as_str()),
        ProjectSelection::None => None,
        ProjectSelection::Id(id) => Some(id.as_str()),
    };
    let selected_project = projects_result.and_then(|r| {
        r.projects
            .iter()
            .find(|p| Some(p.id.as_str()) == selected_project_id)
    });

    // `flex h-full min-h-0 flex-col` > DialogPanel `p-6 space-y-4`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .p(24.0)
            .gap(16.0)
            .children(|ui| {
                // Intro paragraph — `text-sm text-muted-foreground`.
                ui.column().w_fill().children(|ui| {
                    styled_text(ui, DESC, 14.0, t.muted_foreground, false, false, false);
                });

                match cap {
                    CapState::Unavailable => {
                        capability_message(ui, cap, projects_supported, Some("list"), cx);
                    }
                    CapState::Probing => {
                        render_node(
                            ui,
                            &layout_node(
                                "SurfaceGroup",
                                json!({}),
                                vec![layout_node(
                                    "SurfaceLoadingRow",
                                    json!({}),
                                    vec![text_node("Checking plugin capabilities…")],
                                )],
                            ),
                            cx,
                            false,
                        );
                    }
                    CapState::Ready(_) => {
                        // `grid gap-4 sm:grid-cols-2` — two fill columns,
                        // both aligned to the grid start like Web.
                        ui.row().w_fill().items_start().gap(16.0).children(|ui| {
                            // Projects SurfaceSection (with action).
                            ui.column().w(Sizing::FILL).min_w(0.0).gap(8.0).children(|ui| {
                                render_node(
                                    ui,
                                    &layout_node(
                                        "SurfacePanelHeader",
                                        json!({ "title": "Projects" }),
                                        vec![refresh_button_node(
                                            "Refresh projects",
                                            props.projects.loading,
                                        )],
                                    ),
                                    cx,
                                    false,
                                );

                                if projects_supported.is_none() {
                                    render_node(ui, &skeleton_rows_node(), cx, false);
                                } else if projects_supported == Some(false) {
                                    render_node(
                                        ui,
                                        &message_group_node(UNSUPPORTED_TEXT, Some("(list)")),
                                        cx,
                                        false,
                                    );
                                } else if props.projects.loading && props.projects.result.is_none() {
                                    render_node(ui, &skeleton_rows_node(), cx, false);
                                } else if let Some(error) = &props.projects.error {
                                    render_node(
                                        ui,
                                        &message_group_node("Projects unavailable", Some(error)),
                                        cx,
                                        false,
                                    );
                                } else if let Some(result) = projects_result {
                                    if result.projects.is_empty() {
                                        render_node(
                                            ui,
                                            &message_group_node(
                                                "No projects registered",
                                                Some("Register a repo below or discover repos from session panes."),
                                            ),
                                            cx,
                                            false,
                                        );
                                    } else {
                                        group_box(ui, t, 0.0, 0.0, |ui| {
                                            for (i, project) in result.projects.iter().enumerate() {
                                                if i > 0 {
                                                    hairline(ui, t);
                                                }
                                                project_row(
                                                    ui,
                                                    project,
                                                    selected_project_id == Some(project.id.as_str()),
                                                    live,
                                                    cx,
                                                );
                                            }
                                        });
                                    }
                                }
                            });

                            // Right column — `border-l pl-4` on sm+.
                            // No per-side border API: a 1px line
                            // sibling + pl-4 reproduces the 17px
                            // content offset.
                            ui.row()
                                .w(Sizing::FILL)
                                .min_w(0.0)
                                .h_fill()
                                .items_start()
                                .children(|ui| {
                                    ui.column().w(1.0).h_fill().bg(t.border).children(|_| {});
                                    ui.column()
                                        .w(Sizing::FILL)
                                        .min_w(0.0)
                                        .pl(16.0)
                                        .children(|ui| {
                                            if let Some(project) = selected_project {
                                                scripts_pane(
                                                    ui,
                                                    cap,
                                                    project,
                                                    props.repo_root.as_deref(),
                                                    if props.shell.is_empty() {
                                                        "auto"
                                                    } else {
                                                        &props.shell
                                                    },
                                                    &props.scripts,
                                                    live,
                                                    cx,
                                                );
                                            } else if projects_result
                                                .is_some_and(|r| r.projects.is_empty())
                                            {
                                                render_node(
                                                    ui,
                                                    &message_group_node("No projects registered", None),
                                                    cx,
                                                    false,
                                                );
                                            } else {
                                                render_node(
                                                    ui,
                                                    &message_group_node(
                                                        "Select a project to list its scripts",
                                                        None,
                                                    ),
                                                    cx,
                                                    false,
                                                );
                                            }
                                        });
                                });
                        });

                        runs_pane(
                            ui,
                            cap,
                            &props.runs,
                            props.selected_run_id.as_deref(),
                            &props.run_logs,
                            props.stop_busy,
                            live,
                            cx,
                        );
                    }
                }
            });
    });
}

/* ------------------------------ fixture -------------------------------- */

/// Shared prop/cap/selection parse — `cap` and `selectedProjectId`
/// keep their absent-vs-null tri-state via the raw manifest value.
fn parse_fixture(props: &Value) -> (FixtureProps, CapState, ProjectSelection) {
    let mut parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    // `shell` defaults to "auto" (the Web fixture's `?? "auto"`).
    if parsed.shell.is_empty() {
        parsed.shell = "auto".to_string();
    }
    let cap = match props.get("cap") {
        None => CapState::Probing,
        Some(Value::Null) => CapState::Unavailable,
        Some(v) => match serde_json::from_value::<CapFixture>(v.clone()) {
            Ok(c) => CapState::Ready(c),
            Err(_) => CapState::Unavailable,
        },
    };
    let selection = match props.get("selectedProjectId") {
        None => ProjectSelection::Auto,
        Some(Value::Null) => ProjectSelection::None,
        Some(v) => v
            .as_str()
            .map(|s| ProjectSelection::Id(s.to_string()))
            .unwrap_or(ProjectSelection::None),
    };
    (parsed, cap, selection)
}

/// `ProjectScriptsSurfaceFixture` — the story entry point. Every
/// data slot is prop-driven; `cap`/`selectedProjectId` keep their
/// absent-vs-null tri-state via the raw manifest value.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let (parsed, cap, selection) = parse_fixture(props);
    render_view(ui, &parsed, &cap, &selection, false, cx);
}

/// Live path (issue #1814) — the same view fed by
/// `SurfaceDataHost::scripts_props`. The capability's
/// `mutation_commands` are stripped before render: this surface is
/// read-back only (repo → scripts → runs → logs), so `scripts run`/
/// `scripts stop` gate to `Some(false)` — Run/Stop buttons and the
/// shell select stay hidden and the "(scripts run)"/"(scripts stop)"
/// unsupported notes render, the same posture `projects_surface`'s
/// live path takes for mutations it does not wire.
pub fn render_live(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let (parsed, mut cap, selection) = parse_fixture(props);
    if let CapState::Ready(cap) = &mut cap {
        cap.mutation_commands.clear();
        cap.read_only = true;
    }
    render_view(ui, &parsed, &cap, &selection, true, cx);
}

/// `ProjectScriptsGlyph` — lucide-class icon for fixture internals.
/// Approximations: `refresh-cw`→`Refresh`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "refresh-cw" => IconName::Refresh,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
