//! CPUI fixture-driven port of `src/components/plugins/services/TextGenSurface.tsx`
//! (issue #939, program #908 — `textgen.surface`).
//!
//! The Web surface splits into `TextGenSurface` (container:
//! `useTextgenState` store subscription, `refreshTextgen`, section
//! containers owning fetch/form state) and the pure
//! `TextGenSurfaceView` + `TextGenSurfaceFixture` story entry point.
//! This module ports the view: intro + Refresh header action,
//! loading/unavailable states, the capability-gated Generate section
//! (task/provider selects, per-task input fields, git-pane options,
//! confirm dialog, transient result card), the Git context preview
//! section, the Task registry / Providers / Guards / Git-Forge
//! sections, Config warnings and the contract footer.
//!
//! Fixture props are the view's own prop envelope in camelCase; nested
//! domain objects keep the TS field names — the capability/tasks/
//! providers/guards/git-integration fixtures are camelCase like the
//! TS view types (the snake_case doc shape only appears in
//! `crates/ui-cpui/src/plugins/platform/textgen.rs` parsers).
//!
//! Recorded approximations:
//! - `capability` arrives as `Option<CapFixture>`: the TS
//!   `capability: TextgenCapability | null` has no probing state on
//!   the surface (the store's `null` covers both "not yet resolved"
//!   and "probe failed"), so `None` renders the
//!   "capability document unavailable on this host" branch under a
//!   ready status exactly like the Web leg.
//! - `SelectValue` renders the raw value on the Web leg (closed
//!   items unmounted; `SelectTrigger` drops `aria-label`), so select
//!   triggers show task kinds/provider ids verbatim.
//! - `Input type="number"`/`min`/`max` are not modeled by the input
//!   port — candidates/timeout render as plain inputs.
//! - `max-h-64`/`max-h-96` `<pre>` blocks clip at ~256/384px without
//!   scrolling; `<ol>`/`list-decimal` markers are unported (items
//!   render as plain mono lines); `whitespace-pre-wrap` approximates
//!   as one styled run per source line.
//! - `uppercase`/`tracking-wide` headings paint the CSS-uppercased
//!   form; letter-spacing has no text-run API.
//! - Hover states, `animate-pulse`, select popups, dialog
//!   open/close transitions and clipboard writes are not
//!   expressible; controls render their fixture-seeded state.
//! - `ml-auto` on the Generate button approximates as a flexible
//!   spacer; `flex-wrap` rows approximate as single rows.

use cpui::accesskit::Role;
use cpui::{IconName, Sizing, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::overlay::{surface, text_block, text_center, type_line_height};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const SURFACE_TSX: &str = "src/components/plugins/services/TextGenSurface.tsx";
const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_DIALOG: &str = "src/components/ui/overlays/dialog.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const UI_SWITCH: &str = "src/components/ui/actions/switch.tsx";

const DESC: &str = "Text generation from the rebuildup.textgen plugin — structured candidates (thread titles, branch names, commit messages, PR content, review guides, next prompts) produced through dedicated herdr agent panes or opt-in API generators. generate runs on demand with confirmation; results are shown once and never auto-applied or retained. watch-next-prompt/config writes stay gated off.";

const UNAVAILABLE_LABELS: [(&str, &str); 5] = [
    ("not_installed", "textgen plugin not installed"),
    ("disabled", "textgen plugin disabled"),
    ("incompatible", "textgen contract incompatible"),
    ("unreachable", "textgen host unreachable"),
    ("error", "textgen unavailable"),
];

/// `TEXTGEN_MUTATION_COMMANDS` — the local allowlist (`generate` only).
const MUTATION_ALLOWLIST: [&str; 1] = ["generate"];

/// `GIT_TASK_FALLBACK` — git tasks assumed when the capability
/// advertises none.
const GIT_TASK_FALLBACK: [&str; 3] = ["branch_name", "commit_message", "pr_content"];

/// `GIT_PANE_TASKS` — contract-fixed git tasks accepting `--git-pane`.
const GIT_PANE_TASKS: [&str; 3] = ["branch_name", "commit_message", "pr_content"];

/// `LONG_INPUT_FIELDS` — bulk-text fields render a `Textarea`.
const LONG_INPUT_FIELDS: [&str; 7] = [
    "diff",
    "context",
    "commits",
    "issue_refs",
    "pr_context",
    "instructions",
    "conventions",
];

/* ------------------------------- props -------------------------------- */

/// `TextGenSurfaceFixture` prop envelope (camelCase) — every data
/// slot is prop-driven; section state arrives pre-seeded (the
/// fixture's local toggles are React state — not reproducible in the
/// evidence legs, so stories pin the state they need).
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    #[serde(default = "default_machine")]
    machine: String,
    #[serde(default)]
    status: StatusProps,
    // `undefined` → DEFAULT_CAPABILITY, explicit `null` → no
    // capability — mirrors the TS fixture's tri-state.
    #[serde(default = "default_capability")]
    capability: Option<CapFixture>,
    capability_error: Option<String>,
    refreshing: bool,
    /// Live unit's selected task kind (`textgen:task:{kind}` events);
    /// `""` resolves to the first advertised task like the TS
    /// `effectiveTaskKind` fallback. Fixture legs leave it empty.
    task: String,
    generate: Option<GenerateFixture>,
    git_context: Option<GitContextFixture>,
}

fn default_machine() -> String {
    "fixture".to_string()
}

/// `TextgenMachineStatus` — `detail` is optional on `unavailable`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StatusProps {
    Loading,
    Ready {
        #[allow(dead_code)]
        #[serde(default)]
        contract: String,
        #[allow(dead_code)]
        #[serde(default)]
        version: String,
    },
    Unavailable {
        #[serde(default = "default_unavailable_reason")]
        reason: String,
        detail: Option<String>,
    },
}

impl Default for StatusProps {
    /// Fixture default `{ kind: "ready", contract: "herdr-plugins.textgen/v1",
    /// version: "0.9.0" }`.
    fn default() -> Self {
        StatusProps::Ready {
            contract: "herdr-plugins.textgen/v1".to_string(),
            version: "0.9.0".to_string(),
        }
    }
}

fn default_unavailable_reason() -> String {
    "error".to_string()
}

/// `generate?.provider ?? "auto"`.
fn default_provider() -> String {
    "auto".to_string()
}

/// `DEFAULT_CAPABILITY` — the fixture's fallback capability document.
fn default_capability() -> Option<CapFixture> {
    serde_json::from_value(json!({
        "contractOk": true,
        "contract": "herdr-plugins.textgen/v1",
        "version": "0.9.0",
        "plugin": "rebuildup.textgen",
        "tasks": [
            {
                "kind": "thread_title",
                "description": "Short thread title",
                "paths": ["agent", "api"],
                "inputFields": ["prompt"],
                "requiredInput": ["prompt"],
                "output": "text",
                "maxOutputChars": 120,
                "requiresOptIn": false,
                "optIn": null,
            },
            {
                "kind": "branch_name",
                "description": "Conventional branch name",
                "paths": ["agent"],
                "inputFields": ["prompt", "conventions"],
                "requiredInput": ["prompt"],
                "output": "text",
                "maxOutputChars": 80,
                "requiresOptIn": false,
                "optIn": null,
            },
            {
                "kind": "commit_message",
                "description": "Commit message candidates",
                "paths": ["agent", "api"],
                "inputFields": ["diff", "commits", "candidates"],
                "requiredInput": ["diff"],
                "output": "text_list",
                "maxOutputChars": null,
                "requiresOptIn": false,
                "optIn": null,
            },
            {
                "kind": "pr_content",
                "description": "Pull request title and body",
                "paths": ["agent"],
                "inputFields": ["prompt", "pr_context", "instructions"],
                "requiredInput": ["prompt"],
                "output": "pr_content",
                "maxOutputChars": null,
                "requiresOptIn": true,
                "optIn": "pr_content can leak repository context to the agent path",
            },
        ],
        "guards": {
            "expensiveTaskOptIn": true,
            "quotaEnabled": true,
            "quotaMaxUsedPercent": 90,
            "quotaProvider": "claude",
        },
        "agentProviders": [
            {
                "id": "claude",
                "path": "agent",
                "kind": "claude",
                "enabled": true,
                "availability": "manifest",
                "warning": null,
                "model": null,
                "costNote": null,
            },
        ],
        "apiProviders": [
            {
                "id": "openai",
                "path": "api",
                "generator": "openai",
                "kind": "openai",
                "endpoint": "https://api.openai.com",
                "model": "gpt-4o-mini",
                "enabled": true,
                "credentialConfigured": true,
                "costNote": "per-token billing",
            },
            {
                "id": "anthropic",
                "path": "api",
                "generator": "anthropic",
                "kind": "anthropic",
                "endpoint": "https://api.anthropic.com",
                "model": null,
                "enabled": true,
                "credentialConfigured": false,
                "costNote": null,
            },
        ],
        "cliProvider": { "status": "unsupported", "reason": "ADR-0017" },
        "agentManifests": "rebuildup/hoxay-plugins@d23205af",
        "gitIntegration": {
            "status": "resolved",
            "pluginId": "rebuildup.git",
            "pluginRoot": "/plugins/git",
            "resolvedVia": "sibling",
            "contract": "herdr-plugins.git/v1",
            "gitTasks": ["branch_name", "commit_message", "pr_content"],
            "error": null,
        },
        "commands": [
            "capability",
            "generate",
            "git-context",
            "watch-next-prompt",
            "config",
        ],
        "mutationCommands": ["generate"],
        "configWarnings": [],
        "generatedAt": "2026-12-02T10:00:00Z",
    }))
    .ok()
}

/// `TextgenCapabilityFixture` — camelCase view-type field names;
/// `commands`/`mutationCommands` are arrays in the manifest.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct CapFixture {
    #[allow(dead_code)]
    contract_ok: bool,
    contract: String,
    version: String,
    plugin: Option<String>,
    tasks: Vec<TaskFixture>,
    guards: Option<GuardsFixture>,
    agent_providers: Vec<AgentProviderFixture>,
    api_providers: Vec<ApiProviderFixture>,
    cli_provider: Option<CliProviderFixture>,
    agent_manifests: Option<String>,
    git_integration: Option<GitIntegrationFixture>,
    commands: Vec<String>,
    mutation_commands: Vec<String>,
    config_warnings: Vec<String>,
    generated_at: Option<String>,
}

/// `TextgenTask`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct TaskFixture {
    kind: String,
    description: Option<String>,
    paths: Vec<String>,
    input_fields: Vec<String>,
    required_input: Vec<String>,
    output: Option<String>,
    max_output_chars: Option<f64>,
    requires_opt_in: bool,
    opt_in: Option<String>,
}

/// `TextgenAgentProvider`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct AgentProviderFixture {
    id: String,
    #[allow(dead_code)]
    path: Option<String>,
    kind: Option<String>,
    enabled: bool,
    availability: Option<String>,
    warning: Option<String>,
    model: Option<String>,
    cost_note: Option<String>,
}

/// `TextgenApiProvider`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct ApiProviderFixture {
    id: String,
    #[allow(dead_code)]
    path: Option<String>,
    #[allow(dead_code)]
    generator: Option<String>,
    kind: Option<String>,
    endpoint: Option<String>,
    model: Option<String>,
    enabled: bool,
    credential_configured: bool,
    cost_note: Option<String>,
}

/// `TextgenCliProvider`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct CliProviderFixture {
    status: Option<String>,
    reason: Option<String>,
}

/// `TextgenGuards`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GuardsFixture {
    expensive_task_opt_in: bool,
    quota_enabled: bool,
    quota_max_used_percent: Option<f64>,
    quota_provider: Option<String>,
}

/// `TextgenGitIntegration`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GitIntegrationFixture {
    status: Option<String>,
    plugin_id: Option<String>,
    plugin_root: Option<String>,
    resolved_via: Option<String>,
    #[allow(dead_code)]
    contract: Option<String>,
    git_tasks: Vec<String>,
    error: Option<String>,
}

/// `GitContextSectionFixture` — the git-context preview form state.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GitContextFixture {
    task: String,
    pane_id: String,
    git_root: String,
    report: Option<GitContextReportFixture>,
    loading: bool,
    error: Option<String>,
    copied: bool,
}

/// `TextgenGitContextReport`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GitContextReportFixture {
    task: Option<String>,
    pane_id: Option<String>,
    git_plugin_root: Option<String>,
    repo_root: Option<String>,
    branch: Option<String>,
    input: Value,
    sources: Vec<String>,
    warnings: Vec<String>,
}

/// `GenerateSectionFixture` — the generate form state.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GenerateFixture {
    task_kind: String,
    fields: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_provider")]
    provider: String,
    model: String,
    pane_id: String,
    git_root: String,
    cwd: String,
    timeout_sec: String,
    allow_expensive: bool,
    confirm_open: bool,
    running: bool,
    report: Option<GenerateReportFixture>,
    error: Option<String>,
    copied: bool,
}

/// `TextgenGenerateResult` — `result` stays an opaque `Value` like
/// the TS `unknown`.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GenerateReportFixture {
    task: Option<String>,
    provider: Option<String>,
    path: Option<String>,
    model: Option<String>,
    result: Value,
    elapsed_ms: Option<f64>,
    warnings: Vec<String>,
    git_context: Option<GenerateGitContextFixture>,
}

/// The `git_context` block of a generate result.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GenerateGitContextFixture {
    pane_id: Option<String>,
    repo_root: Option<String>,
    branch: Option<String>,
    sources: Vec<String>,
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

/// Badge with a `title` tooltip (the Web `StatusBadge` `title` prop —
/// tooltip chrome is unported, the attribute is recorded).
fn badge_title_node(status: &str, label: &str, title: &str) -> Node {
    component(
        UI_BADGE,
        "StatusBadge",
        json!({ "status": status, "size": "sm", "title": title }),
        vec![text_node(label)],
    )
}

/// Painted lucide-class glyph for fixture internals.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "TextGenGlyph",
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
/// `assets_icon` like the registered glyph components.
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
            cpui::Rect::new(1.0 + idx, 1.0, size - 2.0, size - 2.0),
            color,
        );
    });
}

/* ------------------------- task route (live) ------------------------- */

/// `TaskRouteSection` — the live unit's per-task provider / usage
/// route / unavailability readout (issue #1822). Every verdict derives
/// from the fetched capability document, so "unsupported" is always a
/// definitive plugin answer; "not yet fetched" lives one level up
/// (loading status / missing capability document), never inside this
/// section. Generation stays fixture-only.
fn task_route_section(ui: &mut Ui<'_>, cap: &CapFixture, selected: &str, cx: &mut MountCx) {
    let t = cx.tokens;
    let effective = effective_task_kind(cap, selected);

    ui.column().w_fill().gap(6.0).children(|ui| {
        // `flex items-center justify-between gap-2` heading row.
        ui.row().w_fill().items_center().justify_between().gap(8.0).children(|ui| {
            section_heading_sized(ui, "Task route", false, cx);
            if cap.tasks.len() > 1 {
                // `ui.select` controlled input — the usage live-filter
                // pattern; change events carry the picked kind.
                let options: Vec<(&str, &str)> = cap
                    .tasks
                    .iter()
                    .map(|task| (task.kind.as_str(), task.kind.as_str()))
                    .collect();
                let mut current = effective;
                if ui
                    .select(&mut current, &options)
                    .small()
                    .w(176.0)
                    .aria_label("Task")
                    .changed()
                {
                    cx.events.push(format!("textgen:task:{current}"));
                }
            } else {
                styled_text(ui, effective, 11.0, t.muted_foreground, false, true, false);
            }
        });

        let Some(task) = task_for(cap, effective) else {
            muted_line(ui, "no tasks advertised by this plugin build", 1.0, cx);
            return;
        };

        // Task description + opt-in verdict.
        if let Some(description) = &task.description {
            styled_text(ui, description, 11.0, t.muted_foreground.alpha(0.7), false, false, false);
        }
        if task.requires_opt_in {
            render_node(
                ui,
                &badge_title_node(
                    "warning",
                    "opt-in",
                    task.opt_in.as_deref().unwrap_or(
                        "requires explicit opt-in (guards.expensiveTaskOptIn or --allow-expensive)",
                    ),
                ),
                cx,
                false,
            );
            if let Some(opt_in) = &task.opt_in {
                styled_text(ui, opt_in, 11.0, t.muted_foreground.alpha(0.7), false, false, false);
            }
        }

        // Per-path provider resolution + usage-route note.
        if task.paths.is_empty() {
            styled_text(
                ui,
                "unsupported — this task advertises no execution paths",
                11.0,
                t.warning,
                false,
                false,
                false,
            );
        } else {
            ui.column().w_fill().gap(4.0).children(|ui| {
                for path in &task.paths {
                    route_path(ui, cap, path, cx);
                }
            });
        }
    });
}

/// The usage-route note per execution path — agent panes spend no
/// per-token API budget; api generators do (paid, never invoked by
/// this surface); cli is unsupported per ADR-0017.
fn route_note(path: &str) -> &'static str {
    match path {
        "agent" => "dedicated herdr pane — no per-token API spend",
        "api" => "per-token billing — paid API; this surface never invokes it",
        "cli" => "unsupported per ADR-0017",
        _ => "",
    }
}

/// One execution path of the selected task: the route note plus the
/// provider rows that could serve it (enabled agent/api providers
/// verbatim from the capability; the cli verdict line). A path with
/// no eligible provider reports its unavailability reason instead of
/// silently dropping.
fn route_path(ui: &mut Ui<'_>, cap: &CapFixture, path: &str, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                styled_text(ui, path, 11.0, t.muted_foreground, false, true, false);
                let note = route_note(path);
                if !note.is_empty() {
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(ui, note, 11.0, t.muted_foreground.alpha(0.7), false, false, true);
                    });
                }
            });
            match path {
                "agent" => {
                    let mut served = false;
                    for provider in &cap.agent_providers {
                        if provider.enabled {
                            served = true;
                            agent_provider_row(ui, provider, cx);
                        }
                    }
                    if !served {
                        styled_text(
                            ui,
                            "unavailable — no enabled agent provider",
                            11.0,
                            t.warning,
                            false,
                            false,
                            false,
                        );
                    }
                }
                "api" => {
                    let mut served = false;
                    for provider in &cap.api_providers {
                        if provider.enabled {
                            served = true;
                            api_provider_row(ui, provider, cx);
                        }
                    }
                    if !served {
                        styled_text(
                            ui,
                            "unavailable — no enabled api provider",
                            11.0,
                            t.warning,
                            false,
                            false,
                            false,
                        );
                    }
                }
                "cli" => {
                    let mut line = "cli path: ".to_string();
                    if let Some(cli) = &cap.cli_provider {
                        line.push_str(cli.status.as_deref().unwrap_or("unsupported"));
                        if let Some(reason) = &cli.reason {
                            line.push_str(&format!(" — {reason}"));
                        }
                    } else {
                        line.push_str("unsupported");
                    }
                    styled_text(ui, &line, 11.0, t.muted_foreground, false, false, false);
                }
                other => {
                    styled_text(
                        ui,
                        &format!("unsupported path '{other}'"),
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

/* ------------------------------ domain helpers ------------------------ */

/// `textgenSupports` — `cap.commands` membership; `None` cap =
/// probing → `false` under the Web `=== true` gate.
fn supports(cap: Option<&CapFixture>, command: &str) -> bool {
    let Some(cap) = cap else {
        return false;
    };
    cap.commands.iter().any(|c| c == command)
}

/// `textgenSupportsMutation` — local allowlist ∩ advertised
/// `mutation_commands` ∩ flat `commands`.
fn supports_mutation(cap: Option<&CapFixture>, command: &str) -> bool {
    let Some(cap) = cap else {
        return false;
    };
    !(!MUTATION_ALLOWLIST.contains(&command)
        || !cap.commands.iter().any(|c| c == command) || !cap.mutation_commands.iter().any(|c| c == command))
}

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("textgen unavailable")
}

/// `availabilityStatus` → `StatusBadgeStatus` (verbatim).
fn availability_status(availability: Option<&str>) -> &'static str {
    match availability {
        Some("manifest") => "ok",
        Some("not_in_manifests") => "warning",
        Some("unverified") => "info",
        _ => "neutral",
    }
}

/// `formatTime` — ISO → `YYYY-MM-DD HH:MM` like the sibling surfaces'
/// `format_time` (invalid input renders verbatim).
fn format_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };
    if iso.len() >= 16 && iso.as_bytes().get(4) == Some(&b'-') {
        return format!("{} {}", &iso[..10], &iso[11..16]);
    }
    iso.to_string()
}

/* --------------------------- section heads ---------------------------- */

/// `text-2xs font-medium uppercase tracking-wide text-muted-foreground`
/// h3 — painted uppercase, DOM label untransformed. `fill` mirrors the
/// Web box: block-flow headings stretch (`true`).
fn section_heading(ui: &mut Ui<'_>, label: &str, cx: &MountCx) {
    section_heading_sized(ui, label, true, cx);
}

/// `fill` mirrors the Web box: block-flow headings stretch (`true`),
/// headings inside `justify-between` rows shrink to content (`false`).
fn section_heading_sized(ui: &mut Ui<'_>, label: &str, fill: bool, cx: &MountCx) {
    let t = cx.tokens;
    let painted = label.to_uppercase();
    surface(ui, Role::Heading, label, fill, false, |ui| {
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
        text_center(ui, s, 12.0, t.muted_foreground);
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

/// `Textarea` node — maps to the `ui.input` port (`rows`/resize are
/// recorded diffs, same convention as `dialogs.rs`/`artifacts_surface`).
fn textarea_node(value: &str, placeholder: &str, aria_label: &str) -> Node {
    component(
        UI_INPUT,
        "Textarea",
        json!({
            "value": value,
            "placeholder": placeholder,
            "aria-label": aria_label,
            "rows": 4,
        }),
        vec![],
    )
}

/// Closed `Select` — `SelectTrigger` + `SelectValue` display label.
/// `width` mirrors the Tailwind class (`w-40` → 160px, `w-44` → 176px,
/// `None` → `flex-1` fill).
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

/// `<pre>` approximation — bordered muted box with one mono run per
/// source line, height-capped (`max-h-*` clips, no scroll).
fn pre_block(ui: &mut Ui<'_>, text: &str, max_h: f32, cx: &MountCx) {
    let t = cx.tokens;
    let lines: Vec<&str> = text.lines().collect();
    let lines = if lines.is_empty() {
        vec![""]
    } else {
        lines
    };
    ui.column()
        .w_fill()
        .max_h(max_h)
        .overflow_hidden()
        .gap(0.0)
        .p(8.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .bg(t.muted.alpha(0.4))
        .children(|ui| {
            for line in lines {
                styled_text(ui, line, 11.0, t.foreground, false, true, false);
            }
        });
}

/* --------------------------- generate section ------------------------- */

/// `effectiveTaskKind` — the selection when it still names an
/// advertised task, else the first task's kind.
fn effective_task_kind<'a>(cap: &'a CapFixture, task_kind: &str) -> &'a str {
    if !task_kind.is_empty() && cap.tasks.iter().any(|t| t.kind == task_kind) {
        return cap
            .tasks
            .iter()
            .find(|t| t.kind == task_kind)
            .map(|t| t.kind.as_str())
            .unwrap_or("");
    }
    cap.tasks.first().map(|t| t.kind.as_str()).unwrap_or("")
}

fn task_for<'a>(cap: &'a CapFixture, kind: &str) -> Option<&'a TaskFixture> {
    cap.tasks.iter().find(|t| t.kind == kind)
}

/// `isGitTask` — the effective task accepts `--git-pane`.
fn is_git_task(kind: &str) -> bool {
    GIT_PANE_TASKS.contains(&kind)
}

/// `gitPaneActive` — a git task with a non-empty pane id.
fn git_pane_active(gen: &GenerateFixture, cap: &CapFixture) -> bool {
    is_git_task(effective_task_kind(cap, &gen.task_kind)) && !gen.pane_id.trim().is_empty()
}

/// `providerOptions` — `auto` plus enabled agent providers and
/// enabled API generators that already have a credential. The closed
/// Web `Select` shows the raw value, so this list is documentation
/// only; kept for parity with the TSX helper.
#[allow(dead_code)]
fn provider_options(cap: &CapFixture) -> Vec<(String, String)> {
    let mut options = vec![("auto".to_string(), "auto (plugin resolution)".to_string())];
    for p in &cap.agent_providers {
        if p.enabled {
            options.push((p.id.clone(), format!("agent {}", p.id)));
        }
    }
    for p in &cap.api_providers {
        if p.enabled && p.credential_configured {
            options.push((p.id.clone(), format!("api {}", p.id)));
        }
    }
    options
}

/// `requiredMissing` — required input fields still empty.
fn required_missing(gen: &GenerateFixture, task: &TaskFixture) -> Vec<String> {
    task.required_input
        .iter()
        .filter(|f| {
            gen.fields
                .get(*f)
                .map(|v| v.trim().is_empty())
                .unwrap_or(true)
        })
        .cloned()
        .collect()
}

/// `canGenerate` — task resolved, mutation allowed, not running,
/// and either git-pane collection is active or every required
/// field is filled.
fn can_generate(gen: &GenerateFixture, cap: &CapFixture) -> bool {
    let Some(task) = task_for(cap, effective_task_kind(cap, &gen.task_kind)) else {
        return false;
    };
    supports_mutation(Some(cap), "generate")
        && !gen.running
        && (git_pane_active(gen, cap) || required_missing(gen, task).is_empty())
}

/// `resultCopyText` is clipboard-only — the copy button's aria-label
/// carries `copied`, so no payload is needed here.
///
/// `GenerateResultBody` — the contract's output shapes: string →
/// pre, array → `<ol>` items (decimal markers unported), record
/// with `title` → title+body card, else pretty JSON.
fn generate_result_body(ui: &mut Ui<'_>, report: &GenerateReportFixture, cx: &MountCx) {
    let result = &report.result;
    if let Some(text) = result.as_str() {
        pre_block(ui, text, 384.0, cx);
        return;
    }
    if let Some(items) = result.as_array() {
        let t = cx.tokens;
        // `<ol>` — decimal markers and scroll are unported; the Web
        // observer labels the list by concatenated item text.
        let item_text = |item: &Value| {
            item.as_str()
                .map(str::to_string)
                .unwrap_or_else(|| serde_json::to_string(item).unwrap_or_default())
        };
        let list_label: String = items.iter().map(&item_text).collect();
        surface(ui, Role::List, &list_label, true, false, |ui| {
            ui.column()
                .w_fill()
                .max_h(384.0)
                .overflow_hidden()
                .gap(4.0)
                .p(8.0)
                .pl(24.0)
                .rounded(6.0)
                .border(1.0, t.border.alpha(0.6))
                .bg(t.muted.alpha(0.4))
                .children(|ui| {
                    for item in items {
                        let text = item_text(item);
                        surface(ui, Role::ListItem, &text, true, false, |ui| {
                            styled_text(ui, &text, 11.0, t.foreground, false, true, false);
                        });
                    }
                });
        });
        return;
    }
    if let Some(obj) = result.as_object() {
        if let Some(title) = obj.get("title").and_then(Value::as_str) {
            let t = cx.tokens;
            let body = obj
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            ui.column()
                .w_fill()
                .max_h(384.0)
                .overflow_hidden()
                .gap(6.0)
                .p(8.0)
                .rounded(6.0)
                .border(1.0, t.border.alpha(0.6))
                .bg(t.muted.alpha(0.4))
                .children(|ui| {
                    styled_text(ui, title, 11.0, t.foreground, true, true, false);
                    // Inner `<pre>` has no chrome — bare mono lines.
                    let lines: Vec<&str> = body.lines().collect();
                    let lines = if lines.is_empty() { vec![""] } else { lines };
                    ui.column().w_fill().children(|ui| {
                        for line in lines {
                            styled_text(ui, line, 11.0, t.foreground, false, true, false);
                        }
                    });
                });
            return;
        }
    }
    let pretty = serde_json::to_string_pretty(result).unwrap_or_default();
    pre_block(ui, &pretty, 384.0, cx);
}

/// `GenerateSectionView` — gated on `textgenSupports(cap,"generate")`.
fn generate_section(ui: &mut Ui<'_>, cap: &CapFixture, gen: &GenerateFixture, machine: &str, cx: &mut MountCx) {
    if !supports(Some(cap), "generate") {
        return;
    }
    let t = cx.tokens;
    let allowed = supports_mutation(Some(cap), "generate");
    let effective_kind = effective_task_kind(cap, &gen.task_kind);
    let task = task_for(cap, effective_kind);
    let git_pane = git_pane_active(gen, cap);
    let can_gen = can_generate(gen, cap);

    ui.column().w_fill().gap(6.0).children(|ui| {
        // `flex items-center justify-between gap-2` heading row.
        ui.row().w_fill().items_center().justify_between().gap(8.0).children(|ui| {
            section_heading_sized(ui, "Generate", false, cx);
            render_node(
                ui,
                &badge_node(
                    if allowed { "warning" } else { "neutral" },
                    if allowed { "mutation" } else { "gated off" },
                ),
                cx,
                false,
            );
        });
        styled_text(
            ui,
            "runs the plugin's generate command — the agent path spawns a dedicated herdr pane and API generators spend per-token budget. The result is returned once and not retained by the plugin; copy it before generating again.",
            11.0,
            t.muted_foreground.alpha(0.7),
            false,
            false,
            false,
        );

        if !allowed {
            muted_line(
                ui,
                "generate is not in this host's mutation_commands (or not allowlisted client-side)",
                1.0,
                cx,
            );
        } else if cap.tasks.is_empty() {
            muted_line(ui, "no tasks advertised", 1.0, cx);
        } else {
            // `flex flex-col gap-2 rounded-md border p-2` form box.
            ui.column()
                .w_fill()
                .gap(8.0)
                .p(8.0)
                .rounded(6.0)
                .border(1.0, t.border.alpha(0.6))
                .children(|ui| {
                    // `flex flex-wrap items-center gap-1.5` select row.
                    ui.row().w_fill().flex_wrap().items_center().gap(6.0).children(|ui| {
                        ui.column().w(176.0).children(|ui| {
                            render_node(
                                ui,
                                &select_node(effective_kind, effective_kind, Some(176.0)),
                                cx,
                                false,
                            );
                        });
                        // Web `SelectValue` renders the raw `value` here
                        // (closed items are not mounted), so the
                        // display is `provider` verbatim.
                        ui.column().w(Sizing::FILL).min_w(160.0).children(|ui| {
                            render_node(
                                ui,
                                &select_node(&gen.provider, &gen.provider, None),
                                cx,
                                false,
                            );
                        });
                        ui.column().w(144.0).children(|ui| {
                            render_node(
                                ui,
                                &input_node(&gen.model, "model (optional)", "Model override"),
                                cx,
                                false,
                            );
                        });
                    });

                    // Per-task input fields — `grid gap-1.5`.
                    if let Some(task) = task {
                        if !task.input_fields.is_empty() {
                            ui.column().w_fill().gap(6.0).children(|ui| {
                                for field in &task.input_fields {
                                    let required = task.required_input.iter().any(|r| r == field);
                                    let label = format!("{field}{}", if required { " *" } else { "" });
                                    if field == "candidates" {
                                        // `flex items-center gap-2`: Label w-28 + Input w-24.
                                        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                                            ui.column().w(112.0).children(|ui| {
                                                styled_text(ui, &label, 11.0, t.muted_foreground, true, false, false);
                                            });
                                            ui.column().w(96.0).children(|ui| {
                                                render_node(
                                                    ui,
                                                    &input_node(
                                                        gen.fields.get(field).map(String::as_str).unwrap_or(""),
                                                        "1–5",
                                                        &label,
                                                    ),
                                                    cx,
                                                    false,
                                                );
                                            });
                                        });
                                    } else if LONG_INPUT_FIELDS.contains(&field.as_str()) {
                                        // `flex flex-col gap-0.5`: Label + Textarea.
                                        ui.column().w_fill().gap(2.0).children(|ui| {
                                            styled_text(ui, &label, 11.0, t.muted_foreground, true, false, false);
                                            render_node(
                                                ui,
                                                &textarea_node(
                                                    gen.fields.get(field).map(String::as_str).unwrap_or(""),
                                                    field,
                                                    &label,
                                                ),
                                                cx,
                                                false,
                                            );
                                        });
                                    } else {
                                        // `flex items-center gap-2`: Label w-28 + Input flex-1.
                                        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                                            ui.column().w(112.0).children(|ui| {
                                                styled_text(ui, &label, 11.0, t.muted_foreground, true, false, false);
                                            });
                                            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                                render_node(
                                                    ui,
                                                    &input_node(
                                                        gen.fields.get(field).map(String::as_str).unwrap_or(""),
                                                        field,
                                                        &label,
                                                    ),
                                                    cx,
                                                    false,
                                                );
                                            });
                                        });
                                    }
                                }
                            });
                        }
                    }

                    // Git-pane collection row for git tasks.
                    if is_git_task(effective_kind) {
                        ui.row().w_fill().flex_wrap().items_center().gap(6.0).children(|ui| {
                            ui.column().w(Sizing::FILL).min_w(192.0).children(|ui| {
                                render_node(
                                    ui,
                                    &input_node(
                                        &gen.pane_id,
                                        "git pane id (optional — collects diff/commits via rebuildup.git)",
                                        "Git pane",
                                    ),
                                    cx,
                                    false,
                                );
                            });
                            ui.column().w(Sizing::FILL).min_w(144.0).children(|ui| {
                                render_node(
                                    ui,
                                    &input_node(&gen.git_root, "git plugin root (optional)", "Git plugin root"),
                                    cx,
                                    false,
                                );
                            });
                        });
                    }

                    // cwd / timeout / opt-in / Generate (`ml-auto` → spacer).
                    ui.row().w_fill().flex_wrap().items_center().gap(6.0).children(|ui| {
                        ui.column().w(176.0).children(|ui| {
                            render_node(
                                ui,
                                &input_node(&gen.cwd, "cwd (optional)", "Working directory"),
                                cx,
                                false,
                            );
                        });
                        ui.column().w(128.0).children(|ui| {
                            render_node(
                                ui,
                                &input_node(&gen.timeout_sec, "timeout s (optional)", "Timeout seconds"),
                                cx,
                                false,
                            );
                        });
                        if let Some(task) = task {
                            if task.requires_opt_in {
                                // `flex items-center gap-1.5 text-2xs` switch row.
                                ui.row().items_center().gap(6.0).children(|ui| {
                                    render_node(
                                        ui,
                                        &component(
                                            UI_SWITCH,
                                            "Switch",
                                            json!({
                                                "size": "sm",
                                                "checked": gen.allow_expensive,
                                                "aria-label": "Allow expensive task",
                                            }),
                                            vec![],
                                        ),
                                        cx,
                                        false,
                                    );
                                    let suffix = if cap.guards.as_ref().map(|g| g.expensive_task_opt_in).unwrap_or(false) {
                                        " (config opt-in on)"
                                    } else {
                                        ""
                                    };
                                    styled_text(
                                        ui,
                                        &format!("allow expensive task{suffix}"),
                                        11.0,
                                        t.muted_foreground,
                                        false,
                                        false,
                                        false,
                                    );
                                });
                            }
                        }
                        // `ml-auto` — empty flex row keeps the button right.
                        ui.row().w_fill();
                        render_node(
                            ui,
                            &component(
                                UI_BUTTON,
                                "Button",
                                json!({ "size": "xs", "disabled": !can_gen }),
                                vec![
                                    glyph_node("sparkles", 14.0),
                                    text_node(if gen.running { "Generating…" } else { "Generate" }),
                                ],
                            ),
                            cx,
                            false,
                        );
                    });

                    if let Some(task) = task {
                        if !git_pane && !required_missing(gen, task).is_empty() {
                            let missing = required_missing(gen, task).join(", ");
                            styled_text(
                                ui,
                                &format!("required: {missing}"),
                                11.0,
                                t.muted_foreground.alpha(0.7),
                                false,
                                false,
                                false,
                            );
                        }
                        if task.requires_opt_in {
                            if let Some(opt_in) = &task.opt_in {
                                styled_text(
                                    ui,
                                    opt_in,
                                    11.0,
                                    t.muted_foreground.alpha(0.7),
                                    false,
                                    false,
                                    false,
                                );
                            }
                        }
                    }
                });
        }

        if let Some(error) = &gen.error {
            text_block(ui, &format!("generate failed: {error}"), 11.0, t.destructive);
        }

        // Transient result card — "not retained" honesty badge.
        if let Some(report) = &gen.report {
            ui.column()
                .w_fill()
                .gap(4.0)
                .p(8.0)
                .rounded(6.0)
                .border(1.0, t.border.alpha(0.6))
                .children(|ui| {
                    // `flex min-w-0 items-center gap-2 text-2xs` header.
                    ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                        styled_text(
                            ui,
                            report.task.as_deref().unwrap_or("?"),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                        let mut meta = report.provider.clone().unwrap_or_else(|| "?".to_string());
                        if let Some(model) = &report.model {
                            meta.push_str(&format!(" · {model}"));
                        }
                        if let Some(path) = &report.path {
                            meta.push_str(&format!(" · {path}"));
                        }
                        // `min-w-0 truncate` without `flex-1` — shrink to
                        // content, truncate only when the row overflows.
                        ui.column().min_w(0.0).children(|ui| {
                            styled_text(ui, &meta, 11.0, t.muted_foreground, false, false, true);
                        });
                        if let Some(ms) = report.elapsed_ms {
                            styled_text(
                                ui,
                                &format!("{:.1}s", ms / 1000.0),
                                11.0,
                                t.muted_foreground,
                                false,
                                false,
                                false,
                            );
                        }
                        render_node(
                            ui,
                            &badge_title_node(
                                "neutral",
                                "not retained",
                                "generate results are returned to the caller only — the plugin keeps no history",
                            ),
                            cx,
                            false,
                        );
                        // Copy icon-xs ghost button — the registered
                        // Button port carries role/label/size.
                        render_node(
                            ui,
                            &component(
                                UI_BUTTON,
                                "Button",
                                json!({
                                    "size": "icon-xs",
                                    "variant": "ghost",
                                    "aria-label": if gen.copied { "Result copied" } else { "Copy result" },
                                    "title": if gen.copied { "Copied" } else { "Copy result" },
                                }),
                                vec![glyph_node("copy", 12.0)],
                            ),
                            cx,
                            false,
                        );
                    });
                    generate_result_body(ui, report, cx);
                    if let Some(gc) = &report.git_context {
                        let mut line = format!(
                            "git context: pane {}",
                            gc.pane_id.as_deref().unwrap_or("?")
                        );
                        if let Some(branch) = &gc.branch {
                            line.push_str(&format!(" · {branch}"));
                        }
                        if let Some(repo) = &gc.repo_root {
                            line.push_str(&format!(" · {repo}"));
                        }
                        styled_text(
                            ui,
                            &line,
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            true,
                        );
                    }
                    for warning in &report.warnings {
                        styled_text(
                            ui,
                            &format!("warning: {warning}"),
                            11.0,
                            t.warning,
                            false,
                            false,
                            false,
                        );
                    }
                });
        }

        // Confirm dialog — `max-w-md`, presence = open.
        if gen.confirm_open {
            let provider_bit = if !gen.provider.is_empty() && gen.provider != "auto" {
                format!(" --provider {}", gen.provider)
            } else {
                String::new()
            };
            let pane_bit = if git_pane {
                format!(" --git-pane {}", gen.pane_id.trim())
            } else {
                String::new()
            };
            let description = format!(
                "Runs generate --task {effective_kind}{provider_bit}{pane_bit} on {machine}. The agent path spawns a dedicated herdr pane; API providers spend per-token budget. The result appears here once and is not retained — copy it if you need it."
            );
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
                            component(
                                UI_DIALOG,
                                "DialogHeader",
                                json!({}),
                                vec![
                                    component(
                                        UI_DIALOG,
                                        "DialogTitle",
                                        json!({}),
                                        vec![text_node("Run generate?")],
                                    ),
                                    component(
                                        UI_DIALOG,
                                        "DialogDescription",
                                        json!({}),
                                        vec![text_node(&description)],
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
                                        json!({ "size": "sm", "variant": "ghost", "disabled": gen.running }),
                                        vec![text_node("Cancel")],
                                    ),
                                    component(
                                        UI_BUTTON,
                                        "Button",
                                        json!({ "size": "sm", "disabled": gen.running || !can_gen }),
                                        vec![text_node(if gen.running { "Generating…" } else { "Generate" })],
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
    });
}

/* -------------------------- git-context section ----------------------- */

/// `gitTasks` — the advertised git tasks or the contract-fixed
/// fallback.
fn git_tasks(cap: &CapFixture) -> Vec<String> {
    cap.git_integration
        .as_ref()
        .map(|g| g.git_tasks.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| GIT_TASK_FALLBACK.iter().map(|s| s.to_string()).collect())
}

/// `effectiveTask` — keep the selection valid when the advertised
/// git tasks change; fall back to the first.
fn git_effective_task(cap: &CapFixture, task: &str) -> String {
    let tasks = git_tasks(cap);
    if tasks.iter().any(|t| t == task) {
        task.to_string()
    } else {
        tasks.first().cloned().unwrap_or_else(|| "branch_name".to_string())
    }
}

/// `GitContextSectionView` — gated on `textgenSupports(cap,"git-context")`.
fn git_context_section(
    ui: &mut Ui<'_>,
    cap: &CapFixture,
    slot: &GitContextFixture,
    cx: &mut MountCx,
) {
    if !supports(Some(cap), "git-context") {
        return;
    }
    let t = cx.tokens;
    let effective = git_effective_task(cap, &slot.task);
    let can_preview = !slot.pane_id.trim().is_empty() && !slot.loading;

    ui.column().w_fill().gap(6.0).children(|ui| {
        // `flex items-center justify-between gap-2` heading row.
        ui.row().w_fill().items_center().justify_between().gap(8.0).children(|ui| {
            section_heading_sized(ui, "Git context preview", false, cx);
            render_node(
                ui,
                &component(
                    UI_BUTTON,
                    "Button",
                    json!({
                        "size": "xs",
                        "variant": "ghost",
                        "disabled": !can_preview,
                        "title": "Read-only: collect the repository input a git task would receive — no provider is invoked",
                    }),
                    vec![
                        glyph_node("eye", 14.0),
                        text_node(if slot.loading { "Collecting…" } else { "Preview" }),
                    ],
                ),
                cx,
                false,
            );
        });
        styled_text(
            ui,
            "read-only collection via rebuildup.git — the same fields `generate --git-pane` would feed, without invoking a provider",
            11.0,
            t.muted_foreground.alpha(0.7),
            false,
            false,
            false,
        );

        // `<form className="flex flex-wrap items-center gap-1.5">` —
        // `surface` supplies the Role::Form overlay without stealing
        // row space; the Web observer labels the form by its text
        // (the select's displayed task).
        surface(ui, Role::Form, &effective, true, false, |ui| {
            ui.row().w_fill().flex_wrap().items_center().gap(6.0).children(|ui| {
                ui.column().w(160.0).children(|ui| {
                    render_node(
                        ui,
                        &select_node(&effective, &effective, Some(160.0)),
                        cx,
                        false,
                    );
                });
                ui.column().w(144.0).children(|ui| {
                    render_node(
                        ui,
                        &input_node(&slot.pane_id, "pane id (e.g. w1:p1)", "Git pane"),
                        cx,
                        false,
                    );
                });
                ui.column().w(Sizing::FILL).min_w(160.0).children(|ui| {
                    render_node(
                        ui,
                        &input_node(&slot.git_root, "git plugin root (optional)", "Git plugin root"),
                        cx,
                        false,
                    );
                });
            });
        });

        if let Some(error) = &slot.error {
            text_block(ui, &format!("git-context failed: {error}"), 11.0, t.destructive);
        }

        if let Some(report) = &slot.report {
            ui.column().w_fill().gap(4.0).children(|ui| {
                // Report header row — task/pane, branch, repoRoot, copy.
                ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                    styled_text(
                        ui,
                        &format!(
                            "{} · pane {}",
                            report.task.as_deref().unwrap_or("?"),
                            report.pane_id.as_deref().unwrap_or("?")
                        ),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                    if let Some(branch) = &report.branch {
                        ui.column().min_w(0.0).children(|ui| {
                            styled_text(ui, &format!("branch {branch}"), 11.0, t.muted_foreground, false, false, true);
                        });
                    }
                    if let Some(repo) = &report.repo_root {
                        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                            styled_text(ui, repo, 11.0, t.muted_foreground, false, true, true);
                        });
                    }
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "icon-xs",
                                "variant": "ghost",
                                "aria-label": if slot.copied { "Input copied" } else { "Copy collected input" },
                                "title": if slot.copied { "Copied" } else { "Copy collected input JSON" },
                            }),
                            vec![glyph_node("copy", 12.0)],
                        ),
                        cx,
                        false,
                    );
                });
                if let Some(root) = &report.git_plugin_root {
                    styled_text(
                        ui,
                        &format!("git plugin: {root}"),
                        11.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        true,
                    );
                }
                // `inputJson` — pretty-printed collected input.
                let input_json = serde_json::to_string_pretty(&report.input).unwrap_or_default();
                pre_block(ui, &input_json, 256.0, cx);
                if !report.sources.is_empty() {
                    styled_text(
                        ui,
                        &format!("sources: {}", report.sources.join(", ")),
                        11.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        false,
                    );
                }
                for warning in &report.warnings {
                    styled_text(
                        ui,
                        &format!("warning: {warning}"),
                        11.0,
                        t.warning,
                        false,
                        false,
                        false,
                    );
                }
            });
        }
    });
}

/* ------------------------- capability sections ------------------------ */

/// `TaskRow` — one task-registry row.
fn task_row(ui: &mut Ui<'_>, task: &TaskFixture, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            // `flex min-w-0 items-center gap-2`.
            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                styled_text(ui, &task.kind, 11.0, t.muted_foreground, false, false, false);
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(
                        ui,
                        task.description.as_deref().unwrap_or(&task.kind),
                        12.0,
                        t.foreground,
                        true,
                        false,
                        true,
                    );
                });
                if task.requires_opt_in {
                    render_node(
                        ui,
                        &badge_title_node(
                            "warning",
                            "opt-in",
                            task.opt_in.as_deref().unwrap_or(
                                "requires explicit opt-in (guards.expensiveTaskOptIn or --allow-expensive)",
                            ),
                        ),
                        cx,
                        false,
                    );
                }
            });
            // `flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5`.
            ui.row().w_fill().min_w(0.0).flex_wrap().items_center().gap(12.0).children(|ui| {
                if !task.paths.is_empty() {
                    ui.row().items_center().gap(4.0).children(|ui| {
                        for path in &task.paths {
                            styled_text(ui, path, 11.0, t.muted_foreground, false, true, false);
                        }
                    });
                }
                if let Some(output) = &task.output {
                    let mut text = format!("output: {output}");
                    if let Some(max) = task.max_output_chars {
                        text.push_str(&format!(" (≤{max} chars)"));
                    }
                    styled_text(ui, &text, 11.0, t.muted_foreground, false, false, false);
                }
                if !task.required_input.is_empty() {
                    ui.column().min_w(0.0).children(|ui| {
                        styled_text(
                            ui,
                            &format!("requires: {}", task.required_input.join(", ")),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            true,
                        );
                    });
                } else {
                    styled_text(ui, "no required input", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
                }
            });
            if !task.input_fields.is_empty() {
                ui.column().min_w(0.0).children(|ui| {
                    styled_text(
                        ui,
                        &format!("input fields: {}", task.input_fields.join(", ")),
                        11.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        true,
                    );
                });
            }
        });
}

/// `TasksSection`.
fn tasks_section(ui: &mut Ui<'_>, cap: &CapFixture, cx: &mut MountCx) {
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Task registry", cx);
        if cap.tasks.is_empty() {
            muted_line(ui, "no tasks advertised by this plugin build", 1.0, cx);
        } else {
            ui.column().w_fill().gap(4.0).children(|ui| {
                for task in &cap.tasks {
                    task_row(ui, task, cx);
                }
            });
        }
    });
}

/// One agent-provider row.
fn agent_provider_row(ui: &mut Ui<'_>, p: &AgentProviderFixture, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                styled_text(ui, "agent", 11.0, t.muted_foreground, false, false, false);
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &p.id, 11.0, t.foreground, false, true, true);
                });
                if !p.enabled {
                    render_node(ui, &badge_node("neutral", "disabled"), cx, false);
                }
                render_node(
                    ui,
                    &badge_node(
                        availability_status(p.availability.as_deref()),
                        p.availability.as_deref().unwrap_or("unknown"),
                    ),
                    cx,
                    false,
                );
            });
            ui.row().w_fill().min_w(0.0).flex_wrap().items_center().gap(12.0).children(|ui| {
                if let Some(kind) = &p.kind {
                    styled_text(ui, &format!("kind {kind}"), 11.0, t.muted_foreground, false, false, false);
                }
                if let Some(model) = &p.model {
                    ui.column().min_w(0.0).children(|ui| {
                        styled_text(ui, &format!("model {model}"), 11.0, t.muted_foreground, false, false, true);
                    });
                }
                if let Some(cost) = &p.cost_note {
                    ui.column().min_w(0.0).children(|ui| {
                        styled_text(ui, cost, 11.0, t.muted_foreground.alpha(0.7), false, false, true);
                    });
                }
            });
            if let Some(warning) = &p.warning {
                styled_text(
                    ui,
                    &format!("warning: {warning}"),
                    11.0,
                    t.warning,
                    false,
                    false,
                    false,
                );
            }
        });
}

/// One api-provider row.
fn api_provider_row(ui: &mut Ui<'_>, p: &ApiProviderFixture, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                styled_text(ui, "api", 11.0, t.muted_foreground, false, false, false);
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &p.id, 11.0, t.foreground, false, true, true);
                });
                if !p.enabled {
                    render_node(ui, &badge_node("neutral", "disabled"), cx, false);
                }
                render_node(
                    ui,
                    &badge_title_node(
                        if p.credential_configured { "ok" } else { "warning" },
                        if p.credential_configured { "credential ok" } else { "no credential" },
                        "credential_configured — key material is never shown",
                    ),
                    cx,
                    false,
                );
            });
            ui.row().w_fill().min_w(0.0).flex_wrap().items_center().gap(12.0).children(|ui| {
                if let Some(kind) = &p.kind {
                    styled_text(ui, &format!("kind {kind}"), 11.0, t.muted_foreground, false, false, false);
                }
                if let Some(endpoint) = &p.endpoint {
                    ui.column().min_w(0.0).children(|ui| {
                        styled_text(ui, endpoint, 11.0, t.muted_foreground, false, true, true);
                    });
                }
                if let Some(model) = &p.model {
                    ui.column().min_w(0.0).children(|ui| {
                        styled_text(ui, &format!("model {model}"), 11.0, t.muted_foreground, false, false, true);
                    });
                }
                if let Some(cost) = &p.cost_note {
                    ui.column().min_w(0.0).children(|ui| {
                        styled_text(ui, cost, 11.0, t.muted_foreground.alpha(0.7), false, false, true);
                    });
                }
            });
        });
}

/// `ProvidersSection`.
fn providers_section(ui: &mut Ui<'_>, cap: &CapFixture, cx: &mut MountCx) {
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Providers", cx);
        ui.column().w_fill().gap(4.0).children(|ui| {
            for p in &cap.agent_providers {
                agent_provider_row(ui, p, cx);
            }
            for p in &cap.api_providers {
                api_provider_row(ui, p, cx);
            }
            if let Some(cli) = &cap.cli_provider {
                let mut line = format!("cli path: {}", cli.status.as_deref().unwrap_or("unsupported"));
                if let Some(reason) = &cli.reason {
                    line.push_str(&format!(" — {reason}"));
                }
                muted_line(ui, &line, 1.0, cx);
            }
            if cap.agent_providers.is_empty() && cap.api_providers.is_empty() && cap.cli_provider.is_none() {
                muted_line(ui, "no providers advertised", 1.0, cx);
            }
        });
    });
}

/// `GuardsSection` — `null` when the capability carries no guards.
fn guards_section(ui: &mut Ui<'_>, cap: &CapFixture, cx: &mut MountCx) {
    let Some(guards) = &cap.guards else {
        return;
    };
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Guards", cx);
        // `flex flex-wrap items-center gap-1.5 text-2xs`.
        ui.row().w_fill().flex_wrap().items_center().gap(6.0).children(|ui| {
            render_node(
                ui,
                &badge_node(
                    if guards.expensive_task_opt_in { "warning" } else { "neutral" },
                    &format!("expensiveTaskOptIn {}", if guards.expensive_task_opt_in { "on" } else { "off" }),
                ),
                cx,
                false,
            );
            render_node(
                ui,
                &badge_node(
                    if guards.quota_enabled { "info" } else { "neutral" },
                    &format!("quota check {}", if guards.quota_enabled { "enabled" } else { "disabled" }),
                ),
                cx,
                false,
            );
            if guards.quota_enabled {
                if let Some(max) = guards.quota_max_used_percent {
                    styled_text(
                        ui,
                        &format!("blocks at ≥{max}% used"),
                        11.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        false,
                    );
                }
            }
            if let Some(provider) = &guards.quota_provider {
                ui.column().min_w(0.0).children(|ui| {
                    styled_text(ui, &format!("via {provider}"), 11.0, t.muted_foreground.alpha(0.7), false, false, true);
                });
            }
            if let Some(manifests) = &cap.agent_manifests {
                styled_text(
                    ui,
                    &format!("agent manifests: {manifests}"),
                    11.0,
                    t.muted_foreground.alpha(0.7),
                    false,
                    false,
                    false,
                );
            }
        });
    });
}

/// `GitIntegrationSection` — `null` when the capability carries no
/// git integration block.
fn git_integration_section(ui: &mut Ui<'_>, cap: &CapFixture, cx: &mut MountCx) {
    let Some(git) = &cap.git_integration else {
        return;
    };
    let t = cx.tokens;
    let resolved = git.status.as_deref() == Some("resolved");
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Git / forge context", cx);
        ui.column()
            .w_fill()
            .gap(2.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .children(|ui| {
                ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                    render_node(
                        ui,
                        &badge_node(
                            if resolved { "ok" } else { "warning" },
                            git.status.as_deref().unwrap_or("unknown"),
                        ),
                        cx,
                        false,
                    );
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(
                            ui,
                            git.plugin_id.as_deref().unwrap_or("rebuildup.git"),
                            11.0,
                            t.foreground,
                            false,
                            true,
                            true,
                        );
                    });
                });
                if resolved {
                    ui.row().w_fill().min_w(0.0).flex_wrap().items_center().gap(12.0).children(|ui| {
                        if let Some(root) = &git.plugin_root {
                            ui.column().min_w(0.0).children(|ui| {
                                styled_text(ui, root, 11.0, t.muted_foreground, false, true, true);
                            });
                        }
                        if let Some(via) = &git.resolved_via {
                            styled_text(ui, &format!("via {via}"), 11.0, t.muted_foreground, false, false, false);
                        }
                        if !git.git_tasks.is_empty() {
                            styled_text(
                                ui,
                                &format!("tasks: {}", git.git_tasks.join(", ")),
                                11.0,
                                t.muted_foreground,
                                false,
                                false,
                                false,
                            );
                        }
                    });
                } else {
                    let mut line = "git context unavailable".to_string();
                    if let Some(error) = &git.error {
                        line.push_str(&format!(" — {error}"));
                    }
                    line.push_str("; git tasks fall back to manual input");
                    styled_text(ui, &line, 11.0, t.muted_foreground, false, false, false);
                }
            });
    });
}

/* -------------------------------- view --------------------------------- */

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx, live: bool) {
    let t = cx.tokens;
    let cap = props.capability.as_ref();
    // `generate?.provider ?? "auto"` — serde field defaults only apply
    // to present objects, so patch the absent-slot default here.
    let mut gen = props.generate.clone().unwrap_or_default();
    if props.generate.is_none() {
        gen.provider = "auto".to_string();
    }
    let git = props.git_context.clone().unwrap_or_default();

    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(24.0).gap(16.0).children(|ui| {
            // Header row — `flex items-start justify-between gap-2`.
            ui.row().w_fill().items_start().justify_between().gap(8.0).children(|ui| {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, DESC, 11.0, t.muted_foreground, false, false, false);
                });
                // Live legs carry `eventId` so the click routes as
                // `click:Refresh textgen:refresh` (issue #1822).
                let mut refresh_props = json!({
                    "size": "xs",
                    "variant": "ghost",
                    "disabled": props.refreshing,
                    "aria-label": "Refresh textgen",
                });
                if live {
                    refresh_props["eventId"] = json!("refresh");
                }
                render_node(
                    ui,
                    &component(
                        UI_BUTTON,
                        "Button",
                        refresh_props,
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
                    centered_status(ui, "loading textgen…", cx);
                }
                StatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    if cap.is_some() {
                        line.push_str(" (showing last known capability)");
                    }
                    centered_status(ui, &line, cx);
                }
                _ => {}
            }

            if let Some(error) = &props.capability_error {
                text_block(ui, &format!("capability failed: {error}"), 11.0, t.destructive);
            }

            // `{status.kind === "ready" || capability !== null}` gate.
            if matches!(props.status, StatusProps::Ready { .. }) || cap.is_some() {
                if let Some(cap) = cap {
                    // `flex flex-col gap-4` — Generate first, then the
                    // capability sections, warnings and footer.
                    ui.column().w_fill().gap(16.0).children(|ui| {
                        if live {
                            // Read-only unit (issue #1822): the task
                            // route replaces the generate form — no
                            // mutation controls render.
                            task_route_section(ui, cap, &props.task, cx);
                        } else {
                            generate_section(ui, cap, &gen, &props.machine, cx);
                        }
                        tasks_section(ui, cap, cx);
                        providers_section(ui, cap, cx);
                        guards_section(ui, cap, cx);
                        git_integration_section(ui, cap, cx);
                        if !live {
                            git_context_section(ui, cap, &git, cx);
                        }
                        if !cap.config_warnings.is_empty() {
                            ui.column().w_fill().gap(4.0).children(|ui| {
                                section_heading(ui, "Config warnings", cx);
                                for warning in &cap.config_warnings {
                                    styled_text(ui, warning, 11.0, t.warning, false, false, false);
                                }
                            });
                        }
                        let mut footer = format!(
                            "contract {} · plugin {} v{}",
                            cap.contract,
                            cap.plugin.as_deref().unwrap_or("rebuildup.textgen"),
                            if cap.version.is_empty() { "?" } else { &cap.version },
                        );
                        if let Some(at) = &cap.generated_at {
                            footer.push_str(&format!(" · reported {}", format_time(Some(at))));
                        }
                        styled_text(
                            ui,
                            &footer,
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            false,
                        );
                    });
                } else {
                    centered_status(ui, "capability document unavailable on this host", cx);
                }
            }
        });
    });
}

/* ------------------------------ fixture -------------------------------- */

/// `TextGenSurfaceFixture` — the story entry point. Every data slot
/// is prop-driven; section/dialog state arrives pre-seeded.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx, false);
}

/// `render_live` — the real-data TextGen surface (issue #1822): the
/// same `FixtureProps` JSON shape fed from the live store/dialog
/// state. Generation, the lazy `git-context` fetch and clipboard stay
/// fixture-only; live clicks emit `click:Refresh textgen:refresh` and
/// `textgen:task:{kind}` routed to `SurfaceDataHost::textgen_action`.
/// Docked panel and narrow sheet share the same vertical scroll owner.
pub fn render_live(ui: &mut Ui<'_>, props: Value, cx: &mut MountCx) {
    let Ok(parsed) = serde_json::from_value::<FixtureProps>(props) else {
        centered_status(ui, "unable to display textgen", cx);
        return;
    };
    ui.key(("textgen", &parsed.machine), |ui| {
        ui.scroll()
            .w_fill()
            .h_fill()
            .children(|ui| render_view(ui, &parsed, cx, true));
    });
}

/// `TextGenGlyph` — lucide-class icon for fixture internals.
/// Approximations: `copy`→`Copy`, `eye`→`Eye`, `sparkles`→`Sparkle`,
/// `refresh-cw`→`Refresh`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "copy" => IconName::Copy,
        "eye" => IconName::Eye,
        "sparkles" => IconName::Sparkle,
        "refresh-cw" => IconName::Refresh,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
