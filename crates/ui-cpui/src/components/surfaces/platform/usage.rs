//! CPUI port of `UsageSurfaceView` in
//! `src/components/plugins/services/UsageSurface.tsx` (issue #939, `usage.surface`),
//! shared by the product Usage panel and `UsageSurfaceFixture`.
//!
//! `SurfaceDataHost` owns discovery, debounce and the three index
//! reads. Both render paths take the resolved `UsageMachineState`,
//! capability probe, filters and per-section `{report,error}` slots as
//! props. This module mirrors the view's JSX:
//!
//! - `DialogPanel` = ScrollArea + `space-y-4 p-6` → padded column,
//!   24px padding / 16px gaps.
//! - header row: `text-sm` muted explainer + Refresh ghost `xs`
//!   Button (`RefreshCwIcon` lucide → `IconName::Refresh`,
//!   `aria-label="Refresh usage"`).
//! - loading: `role=status` block — `Skeleton h-4 w-2/3` + two
//!   `SurfaceSkeletonRows`; unavailable: `Alert` error composition;
//!   conversations-index warning: `Alert variant="warning"`.
//! - ready block (`flex-col gap-6`): Quota `SurfaceSection`
//!   (provider/hub cards with `QuotaWindowRow` bars), FilterBar
//!   (`Input` sm ×3 via the real `ui.input` port), Usage / Estimated
//!   cost / Quota-vs-measured `SurfaceSection`s with `SurfaceGroup`/
//!   `SurfaceRow`, T3 breakdown `<table>` markup approximated as
//!   row/column grids, `Alert` notes, Select dimension trigger.
//!
//! Fixture-internal components (`UsageGlyph`, `*Body`) carry the
//! section payloads so the shared `surfaceLayout`/`ui.*` renders stay
//! the chrome owners. `formatTime` is never exercised — fixtures keep
//! every timestamp null so both legs print `—` (the TS
//! `toLocaleString` has no CPUI analogue; `format_time` emits ISO
//! `YYYY-MM-DD HH:MM` — recorded diff, #940). `flex-wrap` rows render
//! unwrapped, `tabular-nums` approximated away, `<table>` markup
//! flattens to rows (column order preserved), the Select popup stays
//! closed in fixtures. The live panel uses a keyboard-operable select
//! and controlled inputs keyed by machine, not by quota row count.

use cpui::accesskit::Role;
use cpui::{IconName, Rect, Sizing, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::overlay::{surface, text as txt};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::usage::{
    dimension_label, format_percent, format_time, format_tokens, format_usd, format_window_duration,
};

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_SKELETON: &str = "src/components/ui/feedback/skeleton.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const UI_ALERT: &str = "src/components/ui/feedback/alert.tsx";
const LAYOUT: &str = "src/components/plugins/surfaceLayout.tsx";
const SURFACE_TSX: &str = "src/components/plugins/services/UsageSurface.tsx";

const DESC: &str = "Token usage, subscription quota, estimated cost, and quota-vs-measured divergence from the rebuildup.usage plugin. Usage, cost and divergence aggregate the conversations index; estimated cost is a list-price estimate, never a bill.";

const UNAVAILABLE_LABELS: &[(&str, &str)] = &[
    ("not_installed", "usage plugin not installed"),
    ("disabled", "usage plugin disabled"),
    ("incompatible", "usage contract incompatible"),
    ("unreachable", "usage host unreachable"),
    ("error", "usage unavailable"),
];

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct FixtureProps {
    machine: Option<String>,
    state: StateProps,
    capability: Option<CapabilityProps>,
    refreshing: bool,
    offline: bool,
    filters: FilterProps,
    usage: SectionDataProps,
    cost: CostDataProps,
    divergence: DivergenceDataProps,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct FilterProps {
    invalid: bool,
    provider: String,
    from: String,
    to: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StateProps {
    status: StatusProps,
    quota: Option<QuotaReportProps>,
    quota_error: Option<ErrorInfoProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct ErrorInfoProps {
    summary: String,
    detail: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CapabilityProps {
    #[allow(dead_code)]
    contract: String,
    #[allow(dead_code)]
    version: String,
    sources: Vec<SourceInfoProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct SourceInfoProps {
    id: String,
    status: String,
    detail: Option<String>,
}

/* ---- quota ---- */

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct QuotaReportProps {
    cache_ttl_seconds: Option<f64>,
    providers: Vec<ProviderProps>,
    hubs: Vec<HubProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CacheInfoProps {
    hit: Option<bool>,
    age_seconds: Option<f64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct QuotaWindowProps {
    id: Option<String>,
    label: Option<String>,
    kind: Option<String>,
    used_percent: Option<f64>,
    resets_at: Option<String>,
    window_duration_mins: Option<f64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct ProviderProps {
    provider: String,
    status: String,
    detail: Option<String>,
    plan: Option<String>,
    windows: Vec<QuotaWindowProps>,
    checked_at: Option<String>,
    stale: bool,
    stale_reason: Option<String>,
    reset_credits_available: Option<f64>,
    cache: Option<CacheInfoProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct HubProps {
    id: Option<String>,
    status: String,
    detail: Option<String>,
    stale: bool,
    stale_reason: Option<String>,
    endpoint: Option<String>,
    accounts: Vec<AccountProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct AccountProps {
    account: Option<String>,
    provider: Option<String>,
    status: String,
    detail: Option<String>,
    plan: Option<String>,
    windows: Vec<QuotaWindowProps>,
}

/* ---- usage report ---- */

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct SectionDataProps {
    live: bool,
    report: Option<ReportProps>,
    error: Option<ErrorInfoProps>,
    #[serde(default = "default_dimension")]
    dimension: String,
}

fn default_dimension() -> String {
    "by_provider".to_string()
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CostDataProps {
    live: bool,
    report: Option<CostReportProps>,
    error: Option<ErrorInfoProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct DivergenceDataProps {
    report: Option<DivergenceReportProps>,
    error: Option<ErrorInfoProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct ReportProps {
    totals: TotalsProps,
    cache_tokens: CacheTokensProps,
    breakdowns: BreakdownsProps,
    coverage: CoverageProps,
    source: Option<SourceProps>,
    warnings: Vec<String>,
    hint: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct TotalsProps {
    events: f64,
    input_tokens: f64,
    output_tokens: f64,
    cache_read_input_tokens: f64,
    cache_creation_input_tokens: f64,
    thinking_tokens: Option<f64>,
    total_tokens: f64,
    provider_reported_cost_usd: Option<f64>,
    provider_reported_cost_events: f64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CacheTokensProps {
    providers: Vec<CacheTokenProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CacheTokenProps {
    provider: String,
    status: String,
    events: f64,
    cache_read_input_tokens: f64,
    cache_creation_input_tokens: f64,
    detail: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct BreakdownsProps {
    by_provider: Vec<BreakdownEntryProps>,
    by_model: Vec<BreakdownEntryProps>,
    by_host: Vec<BreakdownEntryProps>,
    by_project: Vec<BreakdownEntryProps>,
    by_session: Vec<BreakdownEntryProps>,
    by_pane: Vec<BreakdownEntryProps>,
}

impl BreakdownsProps {
    fn entries(&self, dimension: &str) -> &[BreakdownEntryProps] {
        match dimension {
            "by_model" => &self.by_model,
            "by_host" => &self.by_host,
            "by_project" => &self.by_project,
            "by_session" => &self.by_session,
            "by_pane" => &self.by_pane,
            _ => &self.by_provider,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct BreakdownEntryProps {
    key: Option<String>,
    events: f64,
    input_tokens: f64,
    output_tokens: f64,
    cache_read_input_tokens: f64,
    cache_creation_input_tokens: f64,
    total_tokens: f64,
    thinking_tokens: Option<f64>,
    provider_reported_cost_usd: Option<f64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CoverageProps {
    sessions_total: f64,
    sessions_ok: f64,
    sessions_with_issues: f64,
    sessions_stale: f64,
    sessions_events_missing: f64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct SourceProps {
    complete: Option<bool>,
}

/* ---- cost ---- */

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CostReportProps {
    #[serde(flatten)]
    report: ReportProps,
    cost: Option<CostBlockProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CostBlockProps {
    disclaimer: Option<String>,
    estimated_cost_usd: Option<f64>,
    estimate_complete: bool,
    priced_models: f64,
    unpriced_models: Vec<UnpricedModelProps>,
    provider_reported_cost_usd: Option<f64>,
    pricing: Option<PricingProps>,
    by_model: Vec<CostModelRowProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct UnpricedModelProps {
    key: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct PricingProps {
    status: String,
    known_models: Option<f64>,
    user_overrides: Option<f64>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct CostModelRowProps {
    #[serde(flatten)]
    entry: BreakdownEntryProps,
    estimated_cost_usd: Option<f64>,
    cost_source: Option<String>,
}

/* ---- divergence ---- */

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct DivergenceReportProps {
    comparisons: Vec<ComparisonProps>,
    notes: Vec<String>,
    hint: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct ComparisonProps {
    provider: String,
    verdict: String,
    detail: Option<String>,
    quota: Option<DivQuotaProps>,
    measured: Option<MeasuredProps>,
    window_alignment: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct DivQuotaProps {
    status: String,
    plan: Option<String>,
    stale: bool,
    windows: Vec<QuotaWindowProps>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct MeasuredProps {
    events: f64,
    total_tokens: f64,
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

fn comp(path: &str, name: &str, props: Value) -> Node {
    component(path, name, props, vec![])
}

fn badge_node(status: &str, label: &str) -> Node {
    component(
        UI_BADGE,
        "StatusBadge",
        json!({ "status": status }),
        vec![text_node(label)],
    )
}

/// `UsageGlyph` — lucide-class icon approximation (`IconName` paint +
/// `assets_icon` bucket), the same treatment command-menu/goto-picker
/// glyphs get. `icon` is the lucide key; `size` px.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "UsageGlyph",
        json!({ "icon": icon, "size": size }),
        vec![],
    )
}

/// Styled text run — size/color/medium/mono. Web marks these runs
/// `truncate`/`whitespace-nowrap` (and no observed case wraps), so the
/// text is always single-line: `.truncate()` is cpui's only nowrap —
/// identical output for fitting text, and it skips the per-frame
/// `wrap::measure` pass (issue #939 perf axis). Wrapped in its
/// Tailwind line box (`type_line_height`) since cpui font metrics
/// under-size the text-sm/xs/2xs rungs.
fn styled_text(ui: &mut Ui<'_>, s: &str, size: f32, color: cpui::Color, medium: bool, mono: bool) {
    ui.column()
        .min_h(super::overlay::type_line_height(size))
        .justify_center()
        .children(|ui| {
            let mut el = ui
                .text(s.to_string())
                .text_size(size)
                .text_color(color)
                .truncate();
            if medium {
                el = el.font_medium();
            }
            if mono {
                el = el.mono();
            }
            drop(el);
        });
}

/// `quotaStatus` → Web StatusBadge status (verbatim mapping).
fn quota_status(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "no_credential" | "credential_expired" => "warning",
        "request_failed" => "error",
        _ => "neutral",
    }
}

/// `cacheStatus` → Web StatusBadge status.
fn cache_status(status: &str) -> &'static str {
    match status {
        "reported" => "ok",
        "unknown" => "warning",
        _ => "neutral",
    }
}

/// `verdictStatus` → Web StatusBadge status.
fn verdict_status(verdict: &str) -> &'static str {
    match verdict {
        "different_units" => "info",
        "no_measured_usage" | "quota_unavailable" => "warning",
        _ => "neutral",
    }
}

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("usage unavailable")
}

/* ------------------------------ text helpers -------------------------- */

fn muted(ui: &mut Ui<'_>, s: &str, size: f32, cx: &MountCx) {
    // Web renders these as `<p>`/`<div>` detail lines that wrap
    // normally (provider/hub/account detail, hints, the header
    // explainer) — keep wrap semantics; only `styled_text` runs are
    // the Web `truncate`/`whitespace-nowrap` spans.
    txt(ui, s, size, cx.tokens.muted_foreground);
}

/// `text-xs font-medium text-foreground` value run.
fn value(ui: &mut Ui<'_>, s: &str, size: f32, cx: &MountCx) {
    styled_text(ui, s, size, cx.tokens.foreground, true, false);
}

/* --------------------------- layout node builders --------------------- */

fn section_node(title: &str, description: Option<&str>, body: Node) -> Node {
    component(
        LAYOUT,
        "SurfaceSection",
        json!({ "title": title, "description": description }),
        vec![body],
    )
}

fn group_node(divided: bool, children: Vec<Node>) -> Node {
    component(
        LAYOUT,
        "SurfaceGroup",
        json!({ "divided": divided }),
        children,
    )
}

fn row_title_node(title: &str, description: Option<&str>) -> Node {
    component(
        LAYOUT,
        "SurfaceRow",
        json!({ "title": title, "description": description }),
        vec![],
    )
}

fn skeleton_rows_node() -> Node {
    comp(LAYOUT, "SurfaceSkeletonRows", json!({}))
}

fn loading_row_node(text: &str) -> Node {
    component(
        LAYOUT,
        "SurfaceLoadingRow",
        json!({}),
        vec![text_node(text)],
    )
}

fn body_node(name: &str, props: Value) -> Node {
    component(SURFACE_TSX, name, props, vec![])
}

/// `Alert` node — glyph component first (Alert treats non-text
/// components as the icon slot), then title/description slots.
fn alert_node(variant: &str, icon: &str, title: &str, desc: &str) -> Node {
    component(
        UI_ALERT,
        "Alert",
        json!({ "variant": variant }),
        vec![
            glyph_node(icon, 16.0),
            component(UI_ALERT, "AlertTitle", json!({}), vec![text_node(title)]),
            component(
                UI_ALERT,
                "AlertDescription",
                json!({}),
                vec![text_node(desc)],
            ),
        ],
    )
}

fn render_section_error(ui: &mut Ui<'_>, label: &str, error: &ErrorInfoProps, cx: &mut MountCx) {
    let mut desc = error.summary.clone();
    if let Some(d) = &error.detail {
        desc.push_str(&format!(" — {d}"));
    }
    render_node(
        ui,
        &alert_node("error", "alert-triangle", &format!("{label} failed"), &desc),
        cx,
        false,
    );
}

/* --------------------------- fixture glyph ---------------------------- */

/// `UsageGlyph` — lucide-class icon for fixture internals.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "info" => IconName::Info,
        "alert-triangle" => IconName::Warning,
        "refresh-cw" => IconName::Refresh,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    let color = cx.tokens.muted_foreground;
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

/* ------------------------------ quota window -------------------------- */

fn render_quota_window(ui: &mut Ui<'_>, window: &QuotaWindowProps, cx: &mut MountCx) {
    let t = cx.tokens;
    // kind suffix only when it differs (issue #417 rule).
    let kind_differs = match (&window.kind, &window.label) {
        (Some(kind), Some(label)) => label.to_lowercase() != kind.to_lowercase(),
        (Some(_), None) => true,
        (None, _) => false,
    };
    let label = window
        .label
        .clone()
        .or_else(|| window.id.clone())
        .unwrap_or_else(|| "window".into());
    let used = window.used_percent;
    let used_clamped = used.map(|u| u.clamp(0.0, 100.0));

    // `flex flex-col gap-1`.
    ui.column().w_fill().gap(4.0).children(|ui| {
        // `flex items-baseline justify-between gap-3`.
        ui.row()
            .w_fill()
            .items_baseline()
            .justify_between()
            .gap(12.0)
            .children(|ui| {
                let mut line = label.clone();
                if kind_differs {
                    if let Some(kind) = &window.kind {
                        line.push_str(&format!(" · {kind}"));
                    }
                }
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &line, 12.0, t.muted_foreground, false, false);
                });
                value(ui, &format!("{} used", format_percent(used)), 12.0, cx);
            });
        if let Some(clamped) = used_clamped {
            // `role="img" aria-label="{label}: {pct} used"` track +
            // `bg-foreground` fill at used%.
            let aria = format!("{}: {} used", label, format_percent(used));
            surface(ui, Role::Image, &aria, true, false, |ui| {
                ui.row()
                    .w_fill()
                    .h(6.0)
                    .rounded_full()
                    .bg(t.muted)
                    .overflow_hidden()
                    .children(|ui| {
                        ui.container(
                            cpui::Style::default()
                                .h(6.0)
                                .w(Sizing::Percent((clamped / 100.0) as f32)),
                        )
                        .rounded_full()
                        .bg(t.foreground);
                    });
            });
        }
        let mut resets = format!("Resets {}", format_time(window.resets_at.as_deref()));
        if let Some(mins) = window.window_duration_mins {
            resets.push_str(&format!(" · {} window", format_window_duration(mins)));
        }
        muted(ui, &resets, 11.0, cx);
    });
}

/* --------------------------- quota section body ----------------------- */

/// `QuotaBody` — the interior of the Quota `SurfaceSection`. Single
/// root column (`gap-2` = the section's own rhythm between the error
/// alert, provider group, hubs section and ttl line).
pub fn render_quota_body(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let state: StateProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let quota = state.quota.as_ref();

    ui.column().w_fill().gap(8.0).children(|ui| {
    if let Some(err) = &state.quota_error {
        render_section_error(ui, "Quota", err, cx);
    }
    match quota {
        None if state.quota_error.is_some() => {}
        None => {
            if matches!(state.status, StatusProps::Ready { .. }) {
                render_node(ui, &skeleton_rows_node(), cx, false);
            } else {
                render_node(
                    ui,
                    &group_node(
                        true,
                        vec![loading_row_node("Quota unavailable")],
                    ),
                    cx,
                    false,
                );
            }
        }
        Some(quota) => {
            if quota.providers.is_empty() && quota.hubs.is_empty() {
                render_node(
                    ui,
                    &group_node(
                        true,
                        vec![row_title_node(
                            "No quota providers reported",
                            Some("The usage plugin returned an empty quota report."),
                        )],
                    ),
                    cx,
                    false,
                );
            } else {
                // provider cards — each is a `SurfaceRow` with a
                // flex-col gap-2 interior; emit as body components so
                // the row chrome stays owned by surface.rs.
                let mut kids = Vec::new();
                for provider in &quota.providers {
                    kids.push(component(
                        SURFACE_TSX,
                        "QuotaProviderCard",
                        serde_json::to_value(provider).unwrap_or(Value::Null),
                        vec![],
                    ));
                }
                render_node(ui, &group_node(true, kids), cx, false);
            }
            if !quota.hubs.is_empty() {
                // nested `SurfaceSection` "Quota hubs" — emit the node
                // so the section chrome matches; body = hub cards.
                let mut hub_cards = Vec::new();
                for hub in &quota.hubs {
                    hub_cards.push(component(
                        SURFACE_TSX,
                        "QuotaHubCard",
                        serde_json::to_value(hub).unwrap_or(Value::Null),
                        vec![],
                    ));
                }
                render_node(
                    ui,
                    &component(
                        LAYOUT,
                        "SurfaceSection",
                        json!({
                            "title": "Quota hubs",
                            "description": "CLIProxyAPI-compatible hubs reporting nested accounts.",
                        }),
                        vec![group_node(true, hub_cards)],
                    ),
                    cx,
                    false,
                );
            }
            if let Some(ttl) = quota.cache_ttl_seconds {
                muted(ui, &format!("Quota cache ttl {ttl}s (plugin-side)"), 12.0, cx);
            }
        }
    }
    });
}

/// `QuotaProviderCard` — `SurfaceRow` + flex-col gap-2 interior.
pub fn render_provider_card(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let provider: ProviderProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let t = cx.tokens;
    // SurfaceRow chrome: `px-4 py-2.5` column gap-2 — same metrics as
    // surface.rs render_row (px 16, py 10, gap 2).
    ui.column()
        .w_fill()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .children(|ui| {
            // `flex min-w-0 flex-wrap items-center gap-2` header.
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .children(|ui| {
                    styled_text(ui, &provider.provider, 14.0, t.foreground, true, false);
                    render_node(
                        ui,
                        &badge_node(quota_status(&provider.status), &provider.status),
                        cx,
                        false,
                    );
                    if let Some(plan) = &provider.plan {
                        styled_text(ui, plan, 12.0, t.muted_foreground, false, false);
                    }
                    if provider.stale {
                        let label = match &provider.stale_reason {
                            Some(r) => format!("stale: {r}"),
                            None => "stale".to_string(),
                        };
                        render_node(ui, &badge_node("warning", &label), cx, false);
                    }
                    if provider.cache.as_ref().and_then(|c| c.hit).unwrap_or(false) {
                        let age = provider
                            .cache
                            .as_ref()
                            .and_then(|c| c.age_seconds)
                            .map(|a| format!(" {}s", a.round() as i64))
                            .unwrap_or_default();
                        render_node(ui, &badge_node("info", &format!("cached{age}")), cx, false);
                    }
                    if let Some(credits) = provider.reset_credits_available {
                        // Web interpolates the raw number, not
                        // formatTokens.
                        let n = if credits.fract() == 0.0 {
                            format!("{}", credits as i64)
                        } else {
                            credits.to_string()
                        };
                        muted(
                            ui,
                            &format!("{n} reset credit{}", if credits == 1.0 { "" } else { "s" }),
                            12.0,
                            cx,
                        );
                    }
                });
            if let Some(detail) = &provider.detail {
                muted(ui, detail, 12.0, cx);
            }
            if provider.status == "ok" {
                // `flex flex-col gap-2`.
                ui.column().w_fill().gap(8.0).children(|ui| {
                    for window in &provider.windows {
                        render_quota_window(ui, window, cx);
                    }
                    if let Some(checked) = &provider.checked_at {
                        muted(
                            ui,
                            &format!("Checked {}", format_time(Some(checked))),
                            11.0,
                            cx,
                        );
                    }
                });
            } else {
                muted(
                    ui,
                    &format!("No quota data — {}", provider.status),
                    12.0,
                    cx,
                );
            }
        });
}

/// `QuotaHubCard` — `SurfaceRow` + flex-col gap-2 interior.
pub fn render_hub_card(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let hub: HubProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .children(|ui| {
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .children(|ui| {
                    styled_text(
                        ui,
                        &format!("hub:{}", hub.id.clone().unwrap_or_else(|| "unknown".into())),
                        12.0,
                        t.muted_foreground,
                        false,
                        true,
                    );
                    render_node(
                        ui,
                        &badge_node(quota_status(&hub.status), &hub.status),
                        cx,
                        false,
                    );
                    if let Some(endpoint) = &hub.endpoint {
                        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                            styled_text(ui, endpoint, 12.0, t.muted_foreground, false, false);
                        });
                    }
                    if hub.stale {
                        render_node(ui, &badge_node("warning", "stale"), cx, false);
                    }
                });
            if let Some(detail) = &hub.detail {
                muted(ui, detail, 12.0, cx);
            }
            if !hub.accounts.is_empty() {
                // `flex flex-col gap-2` of account blocks; each block's
                // `border-l border-border/60 pl-3` renders as a 1px
                // stretched hairline + 12px inset (Styled has no
                // per-side border).
                ui.column().w_fill().gap(8.0).children(|ui| {
                    for account in &hub.accounts {
                        ui.row().w_fill().items_stretch().children(|ui| {
                            ui.column().w(1.0).bg(cx.tokens.border.alpha(0.6));
                            ui.column()
                                .w(Sizing::FILL)
                                .min_w(0.0)
                                .pl(12.0)
                                .gap(6.0)
                                .children(|ui| {
                                    ui.row()
                                        .w_fill()
                                        .min_w(0.0)
                                        .items_center()
                                        .gap(8.0)
                                        .children(|ui| {
                                            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                                styled_text(
                                                    ui,
                                                    account.account.as_deref().unwrap_or("account"),
                                                    12.0,
                                                    t.muted_foreground,
                                                    false,
                                                    true,
                                                );
                                            });
                                            muted(
                                                ui,
                                                account.provider.as_deref().unwrap_or("?"),
                                                12.0,
                                                cx,
                                            );
                                            render_node(
                                                ui,
                                                &badge_node(
                                                    quota_status(&account.status),
                                                    &account.status,
                                                ),
                                                cx,
                                                false,
                                            );
                                            if let Some(plan) = &account.plan {
                                                muted(ui, plan, 12.0, cx);
                                            }
                                        });
                                    if let Some(detail) = &account.detail {
                                        muted(ui, detail, 12.0, cx);
                                    }
                                    for window in &account.windows {
                                        render_quota_window(ui, window, cx);
                                    }
                                });
                        });
                    }
                });
            }
        });
}

/* ------------------------------ filter bar ---------------------------- */

fn render_live_filters(ui: &mut Ui<'_>, filters: &FilterProps, cx: &mut MountCx) {
    // The dock and narrow sheet both need to fit the full date strings.
    ui.column().w_fill().gap(8.0).children(|ui| {
        for (field, label, placeholder, current) in [
            ("provider", "Provider filter", "Provider", &filters.provider),
            ("from", "From", "YYYY-MM-DDTHH:MM", &filters.from),
            ("to", "To", "YYYY-MM-DDTHH:MM", &filters.to),
        ] {
            ui.key(field, |ui| {
                if field != "provider" {
                    muted(ui, label, 12.0, cx);
                }
                let mut value = current.clone();
                let props = json!({"size":"sm", "placeholder":placeholder, "aria-label":label});
                crate::components::input::render_controlled(ui, &props, cx, &mut value);
                if value != *current {
                    cx.events.push(format!("usage:{field}:{value}"));
                }
            });
        }
    });
}

/// FilterBar — `flex flex-wrap items-center gap-2`: Provider input
/// `w-36`, From/To `datetime-local` inputs with visible labels.
/// Rendered imperatively inside the ready block (plain div, no
/// semantic chrome); Inputs are the real `ui.input` port.
fn render_filter_bar(ui: &mut Ui<'_>, filters: &FilterProps, cx: &mut MountCx) {
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .children(|ui| {
            // Provider `Input size="sm"` w-36 (144px) placeholder.
            ui.container(cpui::Style::default().w(144.0))
                .children(|ui| {
                    render_node(
                        ui,
                        &component(
                            UI_INPUT,
                            "Input",
                            json!({
                                "size": "sm",
                                "value": filters.provider,
                                "placeholder": "Provider",
                                "aria-label": "Provider filter",
                            }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                });
            // `From` label + datetime-local input.
            ui.row().items_center().gap(4.0).children(|ui| {
                muted(ui, "From", 12.0, cx);
                ui.container(cpui::Style::default().w(180.0))
                    .children(|ui| {
                        render_node(
                            ui,
                            &component(
                                UI_INPUT,
                                "Input",
                                json!({
                                    "size": "sm",
                                    "type": "datetime-local",
                                    "value": filters.from,
                                    "aria-label": "From",
                                    "title": "From (inclusive)",
                                }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                    });
            });
            // `To` label + datetime-local input.
            ui.row().items_center().gap(4.0).children(|ui| {
                muted(ui, "To", 12.0, cx);
                ui.container(cpui::Style::default().w(180.0))
                    .children(|ui| {
                        render_node(
                            ui,
                            &component(
                                UI_INPUT,
                                "Input",
                                json!({
                                    "size": "sm",
                                    "type": "datetime-local",
                                    "value": filters.to,
                                    "aria-label": "To",
                                    "title": "To (inclusive)",
                                }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                    });
            });
        });
}

/* --------------------------- usage section body ----------------------- */

/// `UsageBody` — interior of the Usage `SurfaceSection` (single root
/// column, `gap-2` section rhythm).
pub fn render_usage_body(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let data: SectionDataProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let report = data.report.as_ref();
    let error = data.error.as_ref();
    let loading = report.is_none() && error.is_none();

    ui.column().w_fill().gap(8.0).children(|ui| {
    if loading {
        render_node(ui, &skeleton_rows_node(), cx, false);
    }
    if let Some(err) = error {
        render_section_error(ui, "Usage", err, cx);
    }
    if let Some(report) = report {
        // `flex flex-col gap-3`.
        ui.column().w_fill().gap(12.0).children(|ui| {
            if report.totals.events == 0.0 {
                muted(
                    ui,
                    "No measured usage in this window — indexed sessions contributed no usage events; the plugin reports zeros, not measured zero usage.",
                    14.0,
                    cx,
                );
            }
            render_report_notes(ui, report, cx);
            if report.totals.events > 0.0 {
                render_totals_row(ui, &report.totals, data.live, cx);
                if !report.cache_tokens.providers.is_empty() {
                    render_node(
                        ui,
                        &component(
                            LAYOUT,
                            "SurfaceSection",
                            json!({
                                "title": "Cache tokens",
                                "description": "Provider-reported cache accounting.",
                            }),
                            vec![group_node(
                                true,
                                report
                                    .cache_tokens
                                    .providers
                                    .iter()
                                    .map(|entry| {
                                        component(
                                            SURFACE_TSX,
                                            "CacheTokenRow",
                                            serde_json::to_value(entry).unwrap_or(Value::Null),
                                            vec![],
                                        )
                                    })
                                    .collect(),
                            )],
                        ),
                        cx,
                        false,
                    );
                }
                // Breakdown header row + table.
                ui.column().w_fill().gap(8.0).children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(8.0)
                        .children(|ui| {
                            // `text-xs font-medium text-muted-foreground`.
                            styled_text(ui, "Breakdown", 12.0, cx.tokens.muted_foreground, true, false);
                            if data.live {
                                let options = crate::usage::UsageBreakdownDimension::ALL
                                    .map(|d| (d.as_str(), d.label()));
                                let mut selected = data.dimension.as_str();
                                if ui.select(&mut selected, &options).small().w(128.0)
                                    .aria_label("Breakdown dimension").changed() {
                                    cx.events.push(format!("usage:dimension:{selected}"));
                                }
                            } else {
                                render_node(ui, &select_node(&data.dimension), cx, false);
                            }
                        });
                    scroll_table(ui, data.live, 560.0, |ui| {
                        render_breakdown_table(ui, report, &data.dimension, cx);
                    });
                });
            }
            // Coverage line.
            let c = &report.coverage;
            let mut line = format!(
                "Coverage: {} indexed session{} ({} ok",
                format_tokens(Some(c.sessions_total)),
                if c.sessions_total == 1.0 { "" } else { "s" },
                format_tokens(Some(c.sessions_ok)),
            );
            if c.sessions_with_issues > 0.0 {
                line.push_str(&format!(
                    ", {} with issues",
                    format_tokens(Some(c.sessions_with_issues))
                ));
            }
            if c.sessions_stale > 0.0 {
                line.push_str(&format!(
                    ", {} stale",
                    format_tokens(Some(c.sessions_stale))
                ));
            }
            if c.sessions_events_missing > 0.0 {
                line.push_str(&format!(
                    ", {} missing events",
                    format_tokens(Some(c.sessions_events_missing))
                ));
            }
            line.push(')');
            muted(ui, &line, 12.0, cx);
        });
    }
    });
}

/// `ReportNotes` — warnings Alert + hint + incomplete-source Alert.
fn render_report_notes(ui: &mut Ui<'_>, report: &ReportProps, cx: &mut MountCx) {
    if !report.warnings.is_empty() {
        render_node(
            ui,
            &alert_node(
                "warning",
                "alert-triangle",
                "Usage warnings",
                &report.warnings.join(", "),
            ),
            cx,
            false,
        );
    }
    if let Some(hint) = &report.hint {
        muted(ui, hint, 14.0, cx);
    }
    if report.source.as_ref().and_then(|s| s.complete) == Some(false) {
        render_node(
            ui,
            &alert_node(
                "warning",
                "alert-triangle",
                "Export incomplete",
                "Totals are partial.",
            ),
            cx,
            false,
        );
    }
}

/// `TotalsRow` — `SurfaceGroup divided=false` > `SurfaceRow` > dl grid
/// approximated as a 4-column wrap of label/value(/hint) stacks.
fn render_totals_row(ui: &mut Ui<'_>, totals: &TotalsProps, live: bool, cx: &mut MountCx) {
    let stats: Vec<(&str, String, Option<String>)> = vec![
        ("Events", format_tokens(Some(totals.events)), None),
        (
            "Input tokens",
            format_tokens(Some(totals.input_tokens)),
            None,
        ),
        (
            "Output tokens",
            format_tokens(Some(totals.output_tokens)),
            None,
        ),
        (
            "Cache read",
            format_tokens(Some(totals.cache_read_input_tokens)),
            None,
        ),
        (
            "Cache write",
            format_tokens(Some(totals.cache_creation_input_tokens)),
            None,
        ),
        (
            "Total tokens",
            format_tokens(Some(totals.total_tokens)),
            None,
        ),
        (
            "Thinking",
            totals
                .thinking_tokens
                .map(|v| format_tokens(Some(v)))
                .unwrap_or_else(|| "—".into()),
            None,
        ),
        (
            "Provider cost",
            format_usd(totals.provider_reported_cost_usd),
            Some(
                totals
                    .provider_reported_cost_usd
                    .map(|_| {
                        format!(
                            "{} events",
                            format_tokens(Some(totals.provider_reported_cost_events))
                        )
                    })
                    .unwrap_or_else(|| "not reported".into()),
            ),
        ),
    ];
    // `dl grid-cols-2 sm:grid-cols-4 gap-x-4 gap-y-2` — 4 columns of
    // label-over-value stacks; cell width ≈ (row width − gaps)/4.
    render_node(
        ui,
        &group_node(
            false,
            vec![component(
                SURFACE_TSX,
                "TotalsGrid",
                json!({"stats":stats, "columns":if live { 2 } else { 4 }}),
                vec![],
            )],
        ),
        cx,
        false,
    );
}

/// `TotalsGrid` — the dl grid interior (registered internal).
pub fn render_totals_grid(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    // `dl grid grid-cols-2 gap-x-4 gap-y-2 sm:grid-cols-4` → 4
    // columns, `gap-y-2` between rows, cells `flex flex-col
    // gap-0.5`.
    let stats: Vec<(String, String, Option<String>)> =
        serde_json::from_value(props.get("stats").unwrap_or(props).clone()).unwrap_or_default();
    let columns = if props["columns"] == 2 { 2 } else { 4 };
    // SurfaceRow chrome (`px-4 py-2.5` at sm) wraps the dl grid.
    ui.column().w_fill().px(16.0).py(10.0).children(|ui| {
        ui.column().w_fill().gap(8.0).children(|ui| {
            for chunk in stats.chunks(columns) {
                ui.row().w_fill().gap(16.0).children(|ui| {
                    for (label, val, hint) in chunk {
                        ui.column()
                            .w(Sizing::FILL)
                            .min_w(0.0)
                            .gap(2.0)
                            .children(|ui| {
                                muted(ui, label, 12.0, cx);
                                value(ui, val, 14.0, cx);
                                if let Some(h) = hint {
                                    muted(ui, h, 11.0, cx);
                                }
                            });
                    }
                });
            }
        });
    });
}

/// `CacheTokenRow` — `SurfaceRow` flex-wrap line.
pub fn render_cache_token_row(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let entry: CacheTokenProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .px(16.0)
        .py(10.0)
        .children(|ui| {
            muted(ui, &entry.provider, 12.0, cx);
            render_node(
                ui,
                &badge_node(cache_status(&entry.status), &entry.status),
                cx,
                false,
            );
            muted(
                ui,
                &format!(
                    "{} event{}",
                    format_tokens(Some(entry.events)),
                    if entry.events == 1.0 { "" } else { "s" }
                ),
                12.0,
                cx,
            );
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                let text = if entry.status == "reported" {
                    format!(
                        "Read {} · write {}",
                        format_tokens(Some(entry.cache_read_input_tokens)),
                        format_tokens(Some(entry.cache_creation_input_tokens))
                    )
                } else {
                    entry
                        .detail
                        .clone()
                        .unwrap_or_else(|| "cache tokens not measured".into())
                };
                styled_text(ui, &text, 12.0, t.muted_foreground, false, false);
            });
        });
}

/// `Select` closed trigger — `Select > SelectTrigger > SelectValue`
/// with the dimension label; SelectContent stays unmounted (closed)
/// on both legs. The Web `SelectTrigger` wrapper drops `aria-label`,
/// so the trigger's accessible name falls back through
/// `aria-labelledby` to the raw `value` (`by_provider`) — mirrored
/// here via the aria-label prop the `select` port now honors.
fn select_node(dimension: &str) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": dimension }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            // `className="w-32"` → fixed 128px trigger width.
            json!({ "aria-label": dimension, "width": 128.0 }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(dimension_label(dimension))],
            )],
        )],
    )
}

/// Bottom hairline standing in for `border-b` — the Styled API only
/// exposes a uniform `border`, so table row separators render as a
/// 1px track row (same 1px metric, no side borders).
fn hairline(ui: &mut Ui<'_>, color: cpui::Color) {
    ui.row().w_fill().h(1.0).bg(color);
}

fn scroll_table(ui: &mut Ui<'_>, live: bool, width: f32, render: impl FnOnce(&mut Ui<'_>)) {
    if live {
        ui.scroll()
            .flex_row()
            .w_fill()
            .h(Sizing::Fit)
            .children(|ui| {
                ui.column().w_fill().min_w(width).children(render);
            });
    } else {
        render(ui);
    }
}

/// `BreakdownTable` — T3 `<table>` markup flattened to header row +
/// entry rows (`text-sm` body, `text-xs` muted header, `py-2.5`
/// rows, tabular figures). Empty → SurfaceRow title+description.
fn render_breakdown_table(
    ui: &mut Ui<'_>,
    report: &ReportProps,
    dimension: &str,
    cx: &mut MountCx,
) {
    let entries = report.breakdowns.entries(dimension);
    if entries.is_empty() {
        render_node(
            ui,
            &group_node(
                true,
                vec![row_title_node(
                    &format!("No measured usage for this {}", dimension_label(dimension)),
                    Some("The plugin reports zeros, not measured zero usage, when the conversations index has no events in this window."),
                )],
            ),
            cx,
            false,
        );
        return;
    }
    let border = cx.tokens.border;
    // Accessible name = the Web `<table>` textContent: header cells
    // then every body cell concatenated in DOM order.
    let mut table_label = String::new();
    table_label.push_str(dimension_label(dimension));
    for h in ["Events", "Input", "Output", "Cache r/w", "Total"] {
        table_label.push_str(h);
    }
    for entry in entries {
        table_label.push_str(entry.key.as_deref().unwrap_or("—"));
        table_label.push_str(&format_tokens(Some(entry.events)));
        table_label.push_str(&format_tokens(Some(entry.input_tokens)));
        table_label.push_str(&format_tokens(Some(entry.output_tokens)));
        table_label.push_str(&format!(
            "{}/{}",
            format_tokens(Some(entry.cache_read_input_tokens)),
            format_tokens(Some(entry.cache_creation_input_tokens))
        ));
        table_label.push_str(&format_tokens(Some(entry.total_tokens)));
    }
    // thead: `border-b text-right text-xs muted` — dim label left,
    // numeric headers right. `overflow-x-auto` wrapper is structural.
    surface(ui, Role::Table, &table_label, true, false, |ui| {
        ui.column().w_fill().children(|ui| {
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .py(8.0)
                .px(8.0)
                .gap(16.0)
                .children(|ui| {
                    muted(ui, dimension_label(dimension), 12.0, cx);
                    for h in ["Events", "Input", "Output", "Cache r/w", "Total"] {
                        ui.column().w(Sizing::FILL).items_end().children(|ui| {
                            muted(ui, h, 12.0, cx);
                        });
                    }
                });
            hairline(ui, border);
            for entry in entries {
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .py(10.0)
                    .px(8.0)
                    .gap(16.0)
                    .children(|ui| {
                        ui.column()
                            .w(Sizing::FILL)
                            .min_w(0.0)
                            .max_w(192.0)
                            .children(|ui| {
                                styled_text(
                                    ui,
                                    entry.key.as_deref().unwrap_or("—"),
                                    14.0,
                                    cx.tokens.foreground,
                                    false,
                                    true,
                                );
                            });
                        for cell in [
                            format_tokens(Some(entry.events)),
                            format_tokens(Some(entry.input_tokens)),
                            format_tokens(Some(entry.output_tokens)),
                            format!(
                                "{}/{}",
                                format_tokens(Some(entry.cache_read_input_tokens)),
                                format_tokens(Some(entry.cache_creation_input_tokens))
                            ),
                        ] {
                            ui.column().w(Sizing::FILL).items_end().children(|ui| {
                                muted(ui, &cell, 14.0, cx);
                            });
                        }
                        ui.column().w(Sizing::FILL).items_end().children(|ui| {
                            value(ui, &format_tokens(Some(entry.total_tokens)), 14.0, cx);
                        });
                    });
                hairline(ui, border.alpha(0.5));
            }
        });
    });
}

/* ------------------------------ cost section -------------------------- */

/// `CostBody` — interior of the Estimated cost `SurfaceSection`
/// (single root column, `gap-2` section rhythm).
pub fn render_cost_body(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let data: CostDataProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let report = data.report.as_ref();
    let cost = report.and_then(|r| r.cost.as_ref());
    let loading = report.is_none() && data.error.is_none();

    ui.column().w_fill().gap(8.0).children(|ui| {
        if loading {
            render_node(ui, &skeleton_rows_node(), cx, false);
        }
        if let Some(err) = &data.error {
            render_section_error(ui, "Cost", err, cx);
        }
        if let Some(cost) = cost {
            ui.column().w_fill().gap(12.0).children(|ui| {
                if let Some(disclaimer) = &cost.disclaimer {
                    muted(ui, disclaimer, 14.0, cx);
                }
                // dl row: Estimate / Priced models / Provider-reported.
                render_node(
                    ui,
                    &group_node(
                        false,
                        vec![component(
                            SURFACE_TSX,
                            "CostTotals",
                            serde_json::to_value(cost).unwrap_or(Value::Null),
                            vec![],
                        )],
                    ),
                    cx,
                    false,
                );
                if !cost.estimate_complete {
                    render_node(
                        ui,
                        &badge_node("warning", "Partial — unpriced models excluded"),
                        cx,
                        false,
                    );
                }
                if !cost.unpriced_models.is_empty() {
                    let keys: Vec<String> = cost
                        .unpriced_models
                        .iter()
                        .map(|m| m.key.clone().unwrap_or_else(|| "(no model)".into()))
                        .collect();
                    muted(ui, &format!("Unpriced: {}", keys.join(", ")), 12.0, cx);
                }
                if let Some(pricing) = &cost.pricing {
                    let mut line = format!("Pricing {}", pricing.status);
                    if let Some(k) = pricing.known_models {
                        line.push_str(&format!(" · {} models", format_tokens(Some(k))));
                    }
                    if let Some(u) = pricing.user_overrides {
                        if u > 0.0 {
                            line.push_str(&format!(
                                " · {} user override{}",
                                format_tokens(Some(u)),
                                if u == 1.0 { "" } else { "s" }
                            ));
                        }
                    }
                    if pricing.status == "stale" {
                        line.push_str(" (stale table)");
                    }
                    muted(ui, &line, 12.0, cx);
                }
                if let Some(report) = report {
                    render_report_notes(ui, &report.report, cx);
                }
                if !cost.by_model.is_empty() {
                    scroll_table(ui, data.live, 480.0, |ui| render_cost_table(ui, cost, cx));
                }
            });
        } else if report.is_some() {
            render_node(
                ui,
                &group_node(
                    true,
                    vec![row_title_node("No cost estimate in this window", None)],
                ),
                cx,
                false,
            );
        }
    });
}

/// `CostTotals` — the cost dl row interior.
pub fn render_cost_totals(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let cost: CostBlockProps = serde_json::from_value(props.clone()).unwrap_or_default();
    ui.row()
        .w_fill()
        .min_w(0.0)
        .items_baseline()
        .gap(24.0)
        .px(16.0)
        .py(10.0)
        .children(|ui| {
            let mut cell = |label: &str, v: String, cx: &mut MountCx| {
                ui.column().gap(2.0).children(|ui| {
                    muted(ui, label, 12.0, cx);
                    value(ui, &v, 14.0, cx);
                });
            };
            cell("Estimate", format_usd(cost.estimated_cost_usd), cx);
            cell("Priced models", format_tokens(Some(cost.priced_models)), cx);
            if cost.provider_reported_cost_usd.is_some() {
                cell(
                    "Provider-reported",
                    format_usd(cost.provider_reported_cost_usd),
                    cx,
                );
            }
        });
}

/// Cost by-model table — same flattened-table treatment as the
/// breakdown table plus the `unpriced` badge cell.
fn render_cost_table(ui: &mut Ui<'_>, cost: &CostBlockProps, cx: &mut MountCx) {
    let border = cx.tokens.border;
    // Accessible name = the Web `<table>` textContent (the `unpriced`
    // badge label sits inside the key cell, so it concatenates too).
    let mut table_label = String::from("ModelTokensEst. costReported");
    for row in &cost.by_model {
        table_label.push_str(row.entry.key.as_deref().unwrap_or("—"));
        if row.cost_source.as_deref() == Some("unpriced") {
            table_label.push_str("unpriced");
        }
        table_label.push_str(&format_tokens(Some(row.entry.total_tokens)));
        table_label.push_str(&format_usd(row.estimated_cost_usd));
        table_label.push_str(&format_usd(row.entry.provider_reported_cost_usd));
    }
    surface(ui, Role::Table, &table_label, true, false, |ui| {
        ui.column().w_fill().children(|ui| {
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .py(8.0)
                .px(8.0)
                .gap(16.0)
                .children(|ui| {
                    muted(ui, "Model", 12.0, cx);
                    for h in ["Tokens", "Est. cost", "Reported"] {
                        ui.column().w(Sizing::FILL).items_end().children(|ui| {
                            muted(ui, h, 12.0, cx);
                        });
                    }
                });
            hairline(ui, border);
            for row in &cost.by_model {
                ui.row()
                    .w_fill()
                    .min_w(0.0)
                    .items_center()
                    .py(10.0)
                    .px(8.0)
                    .gap(16.0)
                    .children(|ui| {
                        ui.row()
                            .w(Sizing::FILL)
                            .min_w(0.0)
                            .max_w(192.0)
                            .gap(8.0)
                            .items_center()
                            .children(|ui| {
                                styled_text(
                                    ui,
                                    row.entry.key.as_deref().unwrap_or("—"),
                                    14.0,
                                    cx.tokens.foreground,
                                    false,
                                    true,
                                );
                                if row.cost_source.as_deref() == Some("unpriced") {
                                    render_node(ui, &badge_node("neutral", "unpriced"), cx, false);
                                }
                            });
                        ui.column().w(Sizing::FILL).items_end().children(|ui| {
                            muted(ui, &format_tokens(Some(row.entry.total_tokens)), 14.0, cx);
                        });
                        ui.column().w(Sizing::FILL).items_end().children(|ui| {
                            value(ui, &format_usd(row.estimated_cost_usd), 14.0, cx);
                        });
                        ui.column().w(Sizing::FILL).items_end().children(|ui| {
                            muted(
                                ui,
                                &format_usd(row.entry.provider_reported_cost_usd),
                                14.0,
                                cx,
                            );
                        });
                    });
                hairline(ui, border.alpha(0.5));
            }
        });
    });
}

/* --------------------------- divergence section ----------------------- */

/// `DivergenceBody` — interior of the divergence `SurfaceSection`.
pub fn render_divergence_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let data: DivergenceDataProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let report = data.report.as_ref();
    let loading = report.is_none() && data.error.is_none();

    ui.column().w_fill().gap(8.0).children(|ui| {
        if loading {
            render_node(ui, &skeleton_rows_node(), cx, false);
        }
        if let Some(err) = &data.error {
            render_section_error(ui, "Divergence", err, cx);
        }
        if let Some(report) = report {
            ui.column().w_fill().gap(12.0).children(|ui| {
                if let Some(hint) = &report.hint {
                    muted(ui, hint, 14.0, cx);
                }
                if report.comparisons.is_empty() {
                    render_node(
                        ui,
                        &group_node(true, vec![row_title_node("No comparisons reported", None)]),
                        cx,
                        false,
                    );
                } else {
                    let mut kids = Vec::new();
                    for comparison in &report.comparisons {
                        kids.push(component(
                            SURFACE_TSX,
                            "DivergenceRow",
                            serde_json::to_value(comparison).unwrap_or(Value::Null),
                            vec![],
                        ));
                    }
                    render_node(ui, &group_node(true, kids), cx, false);
                }
                if !report.notes.is_empty() {
                    // `flex flex-col gap-1` notes block.
                    ui.column().w_fill().gap(4.0).children(|ui| {
                        for note in &report.notes {
                            muted(ui, note, 12.0, cx);
                        }
                    });
                }
            });
        }
    });
}

/// `DivergenceRow` — `SurfaceRow` comparison card.
pub fn render_divergence_row(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let comparison: ComparisonProps = serde_json::from_value(props.clone()).unwrap_or_default();
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .children(|ui| {
            ui.row()
                .w_fill()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .children(|ui| {
                    styled_text(ui, &comparison.provider, 14.0, t.foreground, true, false);
                    render_node(
                        ui,
                        &badge_node(verdict_status(&comparison.verdict), &comparison.verdict),
                        cx,
                        false,
                    );
                    if let Some(align) = &comparison.window_alignment {
                        muted(ui, &format!("window: {align}"), 12.0, cx);
                    }
                });
            if let Some(detail) = &comparison.detail {
                muted(ui, detail, 12.0, cx);
            }
            // dl: Quota / Measured tokens.
            ui.row().w_fill().gap(24.0).children(|ui| {
                ui.row().items_baseline().gap(6.0).children(|ui| {
                    muted(ui, "Quota", 12.0, cx);
                    let mut v = comparison
                        .quota
                        .as_ref()
                        .map(|q| q.status.clone())
                        .unwrap_or_else(|| "—".into());
                    if let Some(q) = &comparison.quota {
                        if let Some(plan) = &q.plan {
                            v.push_str(&format!(" ({plan})"));
                        }
                        if q.stale {
                            v.push_str(" (stale)");
                        }
                    }
                    value(ui, &v, 12.0, cx);
                });
                ui.row().items_baseline().gap(6.0).children(|ui| {
                    muted(ui, "Measured tokens", 12.0, cx);
                    let v = match &comparison.measured {
                        Some(m) => format!(
                            "{} ({} events)",
                            format_tokens(Some(m.total_tokens)),
                            format_tokens(Some(m.events))
                        ),
                        None => "—".into(),
                    };
                    value(ui, &v, 12.0, cx);
                });
            });
            if let Some(quota) = &comparison.quota {
                if !quota.windows.is_empty() {
                    ui.column().w_fill().gap(8.0).children(|ui| {
                        for window in &quota.windows {
                            render_quota_window(ui, window, cx);
                        }
                    });
                }
            }
        });
}

/* --------------------------------- view -------------------------------- */

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    let state = &props.state;
    let capability = props.capability.as_ref();
    let quota = state.quota.as_ref();

    // DialogPanel: ScrollArea > `space-y-4 p-6`.
    let live = props.machine.is_some();
    ui.column().w_fill().when(!live, |el| el.h_fill()).p(24.0).gap(16.0).children(|ui| {
        // header row: `flex items-start justify-between gap-2`.
        ui.row().w_fill().items_start().gap(8.0).children(|ui| {
            ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                muted(ui, DESC, 14.0, cx);
            });
            // Refresh — `aria-label="Refresh usage"` wins the
            // accessible name; `RefreshCwIcon` lucide → UsageGlyph.
            render_node(
                ui,
                &component(
                    UI_BUTTON,
                    "Button",
                    json!({
                        "size": "xs",
                        "variant": "ghost",
                        "disabled": props.offline || props.refreshing,
                        "ariaLabel": "Refresh usage",
                        "aria-label": "Refresh usage",
                    }),
                    vec![
                        // xs rung → `size-3.5` svg (14px) at sm.
                        glyph_node("refresh-cw", 14.0),
                        text_node(if live && !props.offline && matches!(state.status, StatusProps::Unavailable { .. }) {
                            "Retry"
                        } else {
                            "Refresh"
                        }),
                    ],
                ),
                cx,
                false,
            );
        });

        match &state.status {
            StatusProps::Loading => {
                // `flex flex-col gap-6 role="status"
                // aria-label="Loading usage"` — Skeleton h-4 w-2/3 +
                // two SurfaceSkeletonRows.
                // Web root is a block-level `flex flex-col gap-6` —
                // full width like every other surface body.
                surface(ui, Role::Status, "Loading usage", true, false, |ui| {
                    ui.column().w_fill().gap(24.0).children(|ui| {
                        render_node(
                            ui,
                            &component(
                                UI_SKELETON,
                                "Skeleton",
                                json!({ "style": { "width": "900px", "height": "16px" } }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                        render_node(ui, &skeleton_rows_node(), cx, false);
                        render_node(ui, &skeleton_rows_node(), cx, false);
                    });
                });
            }
            StatusProps::Unavailable { reason, detail } => {
                // `<Alert>` default variant + `InfoIcon` — title
                // "Usage unavailable", desc = reason label + detail +
                // stale suffix.
                let mut alert_desc = unavailable_label(reason).to_string();
                if let Some(d) = detail {
                    alert_desc.push_str(&format!(" — {d}"));
                }
                if quota.is_some() {
                    alert_desc.push_str(" (showing last known quota)");
                }
                render_node(
                    ui,
                    &alert_node("default", "info", "Usage unavailable", &alert_desc),
                    cx,
                    false,
                );
            }
            StatusProps::Ready { .. } => {}
        }

        // conversations-index warning.
        let index_source = capability.and_then(|c| {
            c.sources.iter().find(|s| s.id == "conversations-index")
        });
        let index_unavailable = capability.is_some()
            && index_source.map(|s| s.status.as_str()) != Some("available");
        if index_unavailable {
            let status_word = if index_source.map(|s| s.status.as_str()) == Some("unavailable") {
                "unavailable"
            } else {
                "not reported"
            };
            let mut desc = status_word.to_string();
            if let Some(d) = index_source.and_then(|s| s.detail.as_deref()) {
                desc.push_str(&format!(" — {d}"));
            }
            desc.push_str(
                " Usage, cost and divergence will be empty until the index is built (rebuildup.conversations index). Quota is unaffected.",
            );
            render_node(
                ui,
                &alert_node(
                    "warning",
                    "alert-triangle",
                    "Conversations index unavailable",
                    &desc,
                ),
                cx,
                false,
            );
        }

        // `state.status.kind === "ready" || state.quota !== null`.
        let show_block = matches!(state.status, StatusProps::Ready { .. }) || quota.is_some();
        if show_block {
            // `flex flex-col gap-6`.
            ui.column().w_fill().gap(24.0).children(|ui| {
                // Quota SurfaceSection.
                render_node(
                    ui,
                    &section_node(
                        "Quota",
                        None,
                        body_node("QuotaBody", serde_json::to_value(state).unwrap_or(Value::Null)),
                    ),
                    cx,
                    false,
                );
                if live {
                    if !matches!(state.status, StatusProps::Ready { .. }) {
                        return;
                    }
                    render_live_filters(ui, &props.filters, cx);
                    if props.filters.invalid {
                        muted(ui, "Enter a date or date and time in ISO format.", 12.0, cx);
                        return;
                    }
                } else {
                    render_filter_bar(ui, &props.filters, cx);
                }
                render_node(
                    ui,
                    &section_node(
                        "Usage",
                        None,
                        body_node(
                            "UsageBody",
                            serde_json::to_value(&props.usage).unwrap_or(Value::Null),
                        ),
                    ),
                    cx,
                    false,
                );
                render_node(
                    ui,
                    &section_node(
                        "Estimated cost",
                        Some("List-price estimate from the plugin's pricing table — never a bill."),
                        body_node(
                            "CostBody",
                            serde_json::to_value(&props.cost).unwrap_or(Value::Null),
                        ),
                    ),
                    cx,
                    false,
                );
                render_node(
                    ui,
                    &section_node(
                        "Quota vs measured divergence",
                        Some("Compares subscription quota reports against measured usage from the conversations index."),
                        body_node(
                            "DivergenceBody",
                            serde_json::to_value(&props.divergence).unwrap_or(Value::Null),
                        ),
                    ),
                    cx,
                    false,
                );
            });
        }
    });
}

/// `UsageSurfaceFixture` — the story entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
}

/// Docked panel and narrow sheet share the same vertical scroll owner.
pub fn render_live(ui: &mut Ui<'_>, props: Value, cx: &mut MountCx) {
    let Ok(parsed) = serde_json::from_value::<FixtureProps>(props) else {
        muted(ui, "Unable to display usage.", 14.0, cx);
        return;
    };
    ui.key(("usage", &parsed.machine), |ui| {
        ui.scroll()
            .w_fill()
            .h_fill()
            .children(|ui| render_view(ui, &parsed, cx));
    });
}
