//! CPUI fixture-driven port of `src/components/plugins/agents/ArtifactsSurface.tsx`
//! (issue #939, program #908 — `artifacts.surface`).
//!
//! The Web surface splits into `ArtifactsSurface` (container:
//! capability probe, `useArtifactsState` store subscription, debounced
//! registry export, lazy `search`/`verify` fetches, register/gc
//! dialog state) and the pure `ArtifactsSurfaceView` +
//! `ArtifactsSurfaceFixture` story entry point. This module ports the
//! view: intro + capability-gated Register/GC/Refresh header actions,
//! status/unavailable notes, the shared `FilterBar`, the registry
//! section (`RegistryView` rows via `ArtifactRowView` +
//! `ArtifactActionsView`), the search section (`SearchView`), the
//! integrity-verify section (`VerifyView`/`VerifyRow`), the honesty
//! footer, and the three dialogs (`ArtifactMutationDialogView`,
//! `RegisterArtifactDialogView`, `GcArtifactsDialogView`) behind
//! capability gating.
//!
//! Fixture props are the view's own prop envelope in camelCase; nested
//! domain objects keep the TS field names (snake_case) — the same
//! convention as `handoffs_surface`/`conversations_surface`/
//! `automations_surface`.
//!
//! Recorded approximations:
//! - `toLocaleString` has no CPUI analogue → ISO-slice `YYYY-MM-DD
//!   HH:MM` fallback (fixtures keep timestamps null → `—`).
//! - `uppercase` section headings paint the CSS-uppercased form while
//!   the DOM label stays untransformed (`Role::Heading` surface).
//! - `tracking-wide` letter-spacing has no text-run API.
//! - `flex-wrap` filter/action rows approximate as single rows (the
//!   fixture viewport is wide enough that wrapping never triggers).
//! - Hover states, `animate-pulse`/`animate-spin`, the copy-to-
//!   clipboard affordance and dialog open/close transitions are not
//!   expressible; the copy button renders its default label.
//! - `datetime-local` validity is approximated by a length check —
//!   fixtures only ever carry empty or well-formed values.
//! - The gc entries `max-h-48 overflow-auto` list renders unclipped.
//! - `Textarea` maps to the `ui.input` port (`rows`/resize are
//!   recorded diffs, same as `dialogs.rs`).

use cpui::accesskit::Role;
use cpui::{IconName, Rect, Sizing, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::overlay::{surface, text_center, type_line_height};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const SURFACE_TSX: &str = "src/components/plugins/agents/ArtifactsSurface.tsx";
const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_DIALOG: &str = "src/components/ui/overlays/dialog.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const UI_SWITCH: &str = "src/components/ui/actions/switch.tsx";

const DESC: &str = "Artifact registry from the rebuildup.artifacts plugin — references to generated files (html/image/pdf/file/other) with kind validation and integrity checks. Reads: export/search/verify; mutations (register/delete/deliver/gc) are offered per host capability behind confirmation dialogs. Payloads are never rendered inline — resolved_path is shown for external open.";

const UNAVAILABLE_LABELS: [(&str, &str); 5] = [
    ("not_installed", "artifacts plugin not installed"),
    ("disabled", "artifacts plugin disabled"),
    ("incompatible", "artifacts contract incompatible"),
    ("unreachable", "artifacts host unreachable"),
    ("error", "artifacts unavailable"),
];

/// `FALLBACK_KINDS` — used when the capability probe has not answered.
const FALLBACK_KINDS: [&str; 5] = ["html", "image", "pdf", "file", "other"];

/// `CREATED_BY_VALUES` (`model.ts` `CREATED_BY`, verbatim) — feeds the
/// live creator `Select` options (#1818).
const CREATED_BY_VALUES: [&str; 6] = ["pane", "agent", "handoff", "script", "cli", "unknown"];

/// `ROW_ACTION_TITLES` / `ROW_ACTION_CONFIRM` / `ROW_ACTION_DESCRIPTIONS`.
const ROW_ACTION_TITLES: [(&str, &str); 2] = [
    ("deliver", "Deliver artifact?"),
    ("delete", "Delete artifact?"),
];
const ROW_ACTION_CONFIRM: [(&str, &str); 2] = [("deliver", "Deliver"), ("delete", "Delete")];
const ROW_ACTION_DESCRIPTIONS: [(&str, &str); 2] = [
    (
        "deliver",
        "Sends the artifact's resolved path inside agent.prompt (--agent) or pane.send_text (--pane) text — v1 delivery is the path embedded in the message, there is no structured attachment API. --pane delivers literal text: embedded newlines reach the PTY as Enter, so prefer --agent for agent panes. The plugin refuses missing payloads (missing_ref) and stale/absent targets (target_not_found/agent_not_found).",
    ),
    (
        "delete",
        "Removes the index record permanently; state_copy payloads are deleted too, while path_ref external files are NEVER removed by the plugin. Records carrying refs (handoff/conversations/checkpoint back-references) refuse without --force — tick 'force' only when you accept breaking those references.",
    ),
];

// `DELIVER_TARGET_LABELS` (`agent`→`agent (agent.prompt)`,
// `pane`→`pane (send_text)`) only labels the closed `SelectContent`
// items — never rendered by the fixture legs.

/* ------------------------------- props -------------------------------- */

/// `ArtifactsSurfaceFixture` prop envelope (camelCase) — every data
/// slot is prop-driven; `registerDialog`/`gcDialog`/`mutationDialog`
/// arrive pre-seeded (presence = open).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    status: StatusProps,
    /// Latest `export` report kept by the store — gates the sections
    /// and feeds the "(showing last known registry)" suffix.
    report: Option<ExportReportProps>,
    report_error: Option<String>,
    /// `undefined` (probing) and `null` (unavailable) both deserialize
    /// to `None` — the `=== true` mutation gate hides everything either
    /// way, matching the Web `artifactsSupportsMutation(...) === true`.
    cap: Option<CapFixture>,
    refreshing: bool,
    filters: FiltersProps,
    search_filters: SearchFiltersProps,
    registry: RegistrySlotProps,
    search: SearchSlotProps,
    verify: VerifySlotProps,
    register_dialog: Option<RegisterDialogFixtureProps>,
    gc_dialog: Option<GcDialogFixtureProps>,
    mutation_dialog: Option<MutationDialogFixtureProps>,
}

/// `ArtifactsMachineStatus` — `detail` is optional on `unavailable`.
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

/// `ArtifactsCapabilityFixture` — `commands`/`mutationCommands` are
/// arrays in the manifest (the domain `Set`s cannot cross JSON).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct CapFixture {
    #[allow(dead_code)]
    contract_ok: bool,
    contract: String,
    version: String,
    #[serde(rename = "read_only")]
    #[allow(dead_code)]
    read_only: bool,
    commands: Vec<String>,
    mutation_commands: Vec<String>,
    kinds: Vec<String>,
    storage_modes: Vec<String>,
}

/// `ArtifactFilters` — `paneId`/`createdBy` are camelCase in TS.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct FiltersProps {
    kind: String,
    pane_id: String,
    created_by: String,
}

/// `SearchFilters` — `ArtifactFilters` + `since`/`until`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct SearchFiltersProps {
    kind: String,
    pane_id: String,
    created_by: String,
    since: String,
    until: String,
}

/// `ArtifactsRegistrySlot`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RegistrySlotProps {
    active: bool,
    loading: bool,
    error: Option<String>,
    report: Option<ExportReportProps>,
}

/// `ArtifactsSearchSlot`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct SearchSlotProps {
    query: String,
    loading: bool,
    error: Option<String>,
    searched: Option<String>,
    report: Option<ExportReportProps>,
}

/// `ArtifactsVerifySlot`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct VerifySlotProps {
    loading: bool,
    error: Option<String>,
    report: Option<VerifyReportProps>,
}

/* --------------------------- domain structs --------------------------- */

/// `ArtifactsOwner`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct OwnerProps {
    pane_id: Option<String>,
    agent_session: Option<String>,
    created_by: Option<String>,
}

/// `ArtifactsStorage` — `ref` is a Rust keyword → `reference`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct StorageProps {
    mode: Option<String>,
    #[serde(rename = "ref")]
    reference: Option<String>,
    resolved_path: Option<String>,
}

/// `ArtifactsMetaRender`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct MetaRenderProps {
    isolation: Option<String>,
    policy: Option<String>,
}

/// `ArtifactsMeta`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct MetaProps {
    render: Option<MetaRenderProps>,
}

/// `ArtifactRecord` — TS field names are snake_case already.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct RecordProps {
    artifact_id: String,
    kind: Option<String>,
    title: Option<String>,
    host: Option<String>,
    session: Option<String>,
    owner: OwnerProps,
    storage: StorageProps,
    size: Option<f64>,
    mime: Option<String>,
    sha256: Option<String>,
    oversize: bool,
    created_at: Option<String>,
    refs: Vec<String>,
    warnings: Vec<String>,
    missing_ref: bool,
    owner_stale: bool,
    meta: Option<MetaProps>,
}

/// `ArtifactsIndexReport` + `query` — `ArtifactsExportReport` /
/// `ArtifactsSearchReport` share this shape. `filters` is
/// `Record<string,string> | null`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ExportReportProps {
    artifacts: Vec<RecordProps>,
    total: Option<f64>,
    returned: Option<f64>,
    complete: Option<bool>,
    #[serde(default)]
    filters: Option<serde_json::Map<String, Value>>,
    orphans: Vec<String>,
    corrupt: Vec<String>,
    session: Option<String>,
    generated_at: Option<String>,
    query: Option<String>,
}

/// `ArtifactVerificationChecks`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct ChecksProps {
    payload_exists: Option<bool>,
    sha256_match: Option<bool>,
    size_match: Option<bool>,
    mime_match: Option<bool>,
}

/// `ArtifactVerification`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct VerificationProps {
    artifact_id: String,
    status: String,
    issues: Vec<String>,
    checks: ChecksProps,
    artifact: Option<RecordProps>,
}

/// `ArtifactsVerifySummary`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct VerifySummaryProps {
    total: Option<f64>,
    ok: Option<f64>,
    corrupt: Option<f64>,
    missing: Option<f64>,
}

/// `ArtifactsVerifyReport`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct VerifyReportProps {
    results: Vec<VerificationProps>,
    summary: VerifySummaryProps,
    orphans: Vec<String>,
    corrupt: Vec<String>,
}

/// `ArtifactsGcEntry`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct GcEntryProps {
    artifact_id: String,
    action: Option<String>,
    reason: Option<String>,
    storage_mode: Option<String>,
    removed_payload: Option<bool>,
    error: Option<String>,
}

/// `ArtifactsGcTotals`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct GcTotalsProps {
    evaluated: Option<f64>,
    expired: Option<f64>,
    deleted: Option<f64>,
    would_delete: Option<f64>,
    skipped_referenced: Option<f64>,
    skipped_other: Option<f64>,
    kept: Option<f64>,
    errors: Option<f64>,
}

/// `ArtifactsGcReport` — `olderThan`/`dryRun` are camelCase in TS
/// (the plugin doc's `older_than`/`dry_run` are mapped at parse).
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct GcReportProps {
    #[serde(rename = "olderThan")]
    older_than: Option<String>,
    #[serde(rename = "dryRun")]
    dry_run: Option<bool>,
    evaluated: Option<f64>,
    expired: Option<f64>,
    entries: Vec<GcEntryProps>,
    totals: GcTotalsProps,
    orphans: Vec<String>,
    corrupt: Vec<String>,
}

/// `ArtifactsDeliverTarget`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct DeliverTargetProps {
    kind: Option<String>,
    pane_id: Option<String>,
}

/// `ArtifactsDeliverResult`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct DeliverResultProps {
    artifact_id: Option<String>,
    target: DeliverTargetProps,
    method: Option<String>,
    message: Option<String>,
    artifact: Option<RecordProps>,
}

/// `ArtifactsDeleteResult`.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct DeleteResultProps {
    artifact_id: Option<String>,
    storage_mode: Option<String>,
    removed_payload: Option<bool>,
}

/// `ArtifactMutationResult` — `{action, result}` union.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum MutationResultProps {
    Deliver { result: Box<DeliverResultProps> },
    Delete { result: Box<DeleteResultProps> },
}

/// `RegisterDialogFixture` — field-level preset; presence opens it.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct RegisterDialogFixtureProps {
    path: String,
    kind: String,
    storage: String,
    title: String,
    pane_id: String,
    created_by: String,
    refs: String,
    busy: bool,
    error: Option<String>,
    record: Option<RecordProps>,
}

/// `GcDialogFixture` — field-level preset; presence opens it.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct GcDialogFixtureProps {
    older_than: String,
    dry_run: Option<bool>,
    busy: bool,
    error: Option<String>,
    report: Option<GcReportProps>,
}

/// `MutationDialogFixture` — field-level preset for a row mutation
/// dialog; presence opens it on the given record/action.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct MutationDialogFixtureProps {
    action: String,
    record: RecordProps,
    target_kind: Option<String>,
    pane_id: Option<String>,
    note: Option<String>,
    force: Option<bool>,
    busy: bool,
    error: Option<String>,
    result: Option<MutationResultProps>,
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

/// `ArtifactsGlyph`-style painted lucide glyph for fixture internals.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "ArtifactsGlyph",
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

/// Web `formatBytes`.
fn format_bytes(size: Option<f64>) -> String {
    let Some(size) = size else {
        return "—".to_string();
    };
    if size < 1024.0 {
        return format!("{} B", size as u64);
    }
    const UNITS: [&str; 3] = ["KiB", "MiB", "GiB"];
    let mut value = size / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let decimals = if value >= 10.0 { 1 } else { 2 };
    format!("{:.*} {}", decimals, value, UNITS[unit])
}

/// Nullable number → `"?"` or an integer-looking string (report
/// counts are integral; `f64` keeps serde simple).
fn num_text(value: Option<f64>) -> String {
    match value {
        Some(v) if v.fract() == 0.0 => format!("{}", v as i64),
        Some(v) => format!("{v}"),
        None => "?".to_string(),
    }
}

/// `artifactFilename` — basename of `storage.ref` (the plugin's
/// sanitized filename), else the artifact id.
fn artifact_filename(record: &RecordProps) -> String {
    match record.storage.reference.as_deref() {
        Some(reference) if !reference.is_empty() => reference
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(&record.artifact_id)
            .to_string(),
        _ => record.artifact_id.clone(),
    }
}

/// `verifyStatus` → `StatusBadgeStatus` (verbatim).
fn verify_status(status: &str) -> &'static str {
    match status {
        "ok" => "ok",
        "corrupt" => "error",
        "missing" => "warning",
        _ => "neutral",
    }
}

/// `gcActionStatus` → `StatusBadgeStatus` (verbatim).
fn gc_action_status(action: &str) -> &'static str {
    if action == "deleted" || action == "would_delete" {
        "warning"
    } else {
        "neutral"
    }
}

fn unavailable_label(reason: &str) -> &'static str {
    UNAVAILABLE_LABELS
        .iter()
        .find(|(k, _)| *k == reason)
        .map(|(_, v)| *v)
        .unwrap_or("artifacts unavailable")
}

/// `artifactsSupportsMutation` — local allowlist ∩ advertised
/// `mutation_commands` ∩ flat `commands`; `None` cap = probing →
/// `false` under the Web `=== true` gate.
fn supports_mutation(cap: Option<&CapFixture>, command: &str) -> bool {
    const ALLOWLIST: [&str; 4] = ["register", "delete", "deliver", "gc"];
    let Some(cap) = cap else {
        return false;
    };
    !(!ALLOWLIST.contains(&command)
        || !cap.commands.iter().any(|c| c == command) || !cap.mutation_commands.iter().any(|c| c == command))
}

fn row_action_lookup(action: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let title = ROW_ACTION_TITLES
        .iter()
        .find(|(k, _)| *k == action)
        .map(|(_, v)| *v)?;
    let confirm = ROW_ACTION_CONFIRM
        .iter()
        .find(|(k, _)| *k == action)
        .map(|(_, v)| *v)?;
    let desc = ROW_ACTION_DESCRIPTIONS
        .iter()
        .find(|(k, _)| *k == action)
        .map(|(_, v)| *v)?;
    Some((title, confirm, desc))
}

/// `artifactIdentityLines` — compact target-identity block for the
/// confirmation dialog.
fn artifact_identity_lines(record: &RecordProps) -> Vec<String> {
    let kind_suffix = record
        .kind
        .as_deref()
        .map(|k| format!(" ({k})"))
        .unwrap_or_default();
    let mut lines = vec![
        format!("artifact {}{}", record.artifact_id, kind_suffix),
        record
            .title
            .clone()
            .unwrap_or_else(|| artifact_filename(record)),
        format!(
            "created {} · {}{}",
            format_time(record.created_at.as_deref()),
            format_bytes(record.size),
            record
                .mime
                .as_deref()
                .map(|m| format!(" · {m}"))
                .unwrap_or_default()
        ),
    ];
    let host_bits: Vec<&str> = [record.host.as_deref(), record.session.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if !host_bits.is_empty() {
        lines.push(format!("host/session {}", host_bits.join(" / ")));
    }
    if let Some(mode) = record.storage.mode.as_deref() {
        lines.push(format!("storage {mode}"));
    }
    if let Some(path) = record.storage.resolved_path.as_deref() {
        lines.push(format!("path {path}"));
    }
    if !record.refs.is_empty() {
        lines.push(format!("refs {}", record.refs.join(", ")));
    }
    if record.missing_ref {
        lines.push("missing_ref — payload absent or unsafe".to_string());
    }
    if record.owner_stale {
        lines.push("owner_stale — owner pane not in live snapshot".to_string());
    }
    lines
}

/* ------------------------------ section heads ------------------------- */

/// `text-2xs font-medium uppercase tracking-wide text-muted-foreground`
/// h3 — painted uppercase, DOM label untransformed. `fill` mirrors the
/// Web box: block-flow headings stretch (`true`); flex-row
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

/// Row-embedded heading (`Integrity verify`) — Web flex item
/// shrink-to-fit.
fn section_heading_fit(ui: &mut Ui<'_>, label: &str, cx: &MountCx) {
    section_heading_fill(ui, label, false, cx);
}

/// Small muted paragraph — `text-2xs text-muted-foreground`.
fn muted_line(ui: &mut Ui<'_>, s: &str, alpha: f32, cx: &MountCx) {
    let t = cx.tokens;
    styled_text(ui, s, 11.0, t.muted_foreground.alpha(alpha), false, false, false);
}

/// `py-4 text-center text-xs text-muted-foreground` — loading /
/// unavailable status line, horizontally centered with 16px vertical
/// padding (same shape as `secrets_surface::centered_status`).
fn centered_status(ui: &mut Ui<'_>, s: &str, color: cpui::Color) {
    ui.column().w_fill().py(16.0).items_center().children(|ui| {
        text_center(ui, s, 12.0, color);
    });
}

/* ------------------------------ artifact row -------------------------- */

/// `HonestFlags` — `missing_ref`/`owner_stale`/`oversize` badges plus
/// verbatim `warnings` minus the three already-flagged names.
fn honest_flags(ui: &mut Ui<'_>, record: &RecordProps, cx: &mut MountCx) {
    if record.missing_ref {
        render_node(ui, &badge_node("error", "missing_ref"), cx, false);
    }
    if record.owner_stale {
        render_node(ui, &badge_node("warning", "owner_stale"), cx, false);
    }
    if record.oversize {
        render_node(ui, &badge_node("warning", "oversize"), cx, false);
    }
    for warning in &record.warnings {
        if warning == "storage_ref_missing" || warning == "owner_stale" || warning == "oversize" {
            continue;
        }
        render_node(ui, &badge_node("neutral", warning), cx, false);
    }
}

/// `ArtifactRowView` — `flex min-w-0 flex-col gap-0.5 rounded-md
/// border border-border/60 px-2 py-1.5`. `actions` is the row-actions
/// slot rendered last (container: `ArtifactActions`; fixture: the
/// same gating with the preset dialog).
fn artifact_row(
    ui: &mut Ui<'_>,
    record: &RecordProps,
    cap: Option<&CapFixture>,
    mutation_dialog: Option<&MutationDialogFixtureProps>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .min_w(0.0)
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            // `flex min-w-0 items-center gap-2`.
            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                styled_text(
                    ui,
                    record.kind.as_deref().unwrap_or("unknown"),
                    11.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
                // `min-w-0 flex-1 truncate text-xs font-medium`.
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(
                        ui,
                        record
                            .title
                            .as_deref()
                            .unwrap_or(&artifact_filename(record)),
                        12.0,
                        t.foreground,
                        true,
                        false,
                        true,
                    );
                });
                styled_text(
                    ui,
                    &record.artifact_id,
                    11.0,
                    t.muted_foreground.alpha(0.7),
                    false,
                    true,
                    false,
                );
                honest_flags(ui, record, cx);
            });

            // `flex min-w-0 flex-wrap items-center gap-x-3 gap-y-0.5
            // text-2xs text-muted-foreground` — approximated as one row.
            ui.row().w_fill().min_w(0.0).items_center().gap(12.0).children(|ui| {
                styled_text(
                    ui,
                    &format_time(record.created_at.as_deref()),
                    11.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
                styled_text(ui, &format_bytes(record.size), 11.0, t.muted_foreground, false, false, false);
                if let Some(mime) = &record.mime {
                    styled_text(ui, mime, 11.0, t.muted_foreground, false, false, false);
                }
                if let Some(mode) = &record.storage.mode {
                    styled_text(ui, mode, 11.0, t.muted_foreground, false, false, false);
                }
                let owner_bits: Vec<String> = [
                    record
                        .owner
                        .pane_id
                        .as_deref()
                        .map(|p| format!("pane {p}")),
                    record
                        .owner
                        .agent_session
                        .as_deref()
                        .map(|a| format!("agent {a}")),
                    record
                        .owner
                        .created_by
                        .as_deref()
                        .map(|c| format!("by {c}")),
                ]
                .into_iter()
                .flatten()
                .collect();
                if !owner_bits.is_empty() {
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(
                            ui,
                            &owner_bits.join(" · "),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            true,
                        );
                    });
                }
                if record.session.is_some() || record.host.is_some() {
                    let host_session = [record.host.as_deref(), record.session.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" / ");
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(
                            ui,
                            &host_session,
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            true,
                        );
                    });
                }
            });

            // Resolved-path row — copy affordance is a ghost icon-xs
            // Button; the fixture cannot toggle `copied`, so the
            // default label/title render.
            if let Some(path) = record.storage.resolved_path.as_deref() {
                ui.row().w_fill().min_w(0.0).items_center().gap(6.0).children(|ui| {
                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                        styled_text(ui, path, 11.0, t.muted_foreground, false, true, true);
                    });
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "icon-xs",
                                "variant": "ghost",
                                "aria-label": "Copy resolved path",
                                "title": "Copy resolved path",
                            }),
                            vec![glyph_node("copy", 12.0)],
                        ),
                        cx,
                        false,
                    );
                });
            } else {
                muted_line(ui, "no resolved_path reported", 0.7, cx);
            }

            // html render-isolation note.
            if record.kind.as_deref() == Some("html")
                && record
                    .meta
                    .as_ref()
                    .and_then(|m| m.render.as_ref())
                    .is_some()
            {
                muted_line(
                    ui,
                    "html — render isolation required, sandbox/CSP is client-side; open the resolved path externally (never rendered inline)",
                    0.7,
                    cx,
                );
            }

            if !record.refs.is_empty() {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(
                        ui,
                        &format!("refs: {}", record.refs.join(", ")),
                        11.0,
                        t.muted_foreground.alpha(0.7),
                        false,
                        false,
                        true,
                    );
                });
            }

            // `actions` slot — `ArtifactActionsView`: capability-gated
            // Deliver…/Delete buttons + the preset mutation dialog.
            let can_deliver = supports_mutation(cap, "deliver");
            let can_delete = supports_mutation(cap, "delete");
            if can_deliver || can_delete {
                ui.column().w_fill().gap(4.0).children(|ui| {
                    // `flex flex-wrap items-center gap-1`.
                    ui.row().w_fill().items_center().gap(4.0).children(|ui| {
                        if can_deliver {
                            render_node(
                                ui,
                                &component(
                                    UI_BUTTON,
                                    "Button",
                                    json!({ "size": "xs", "variant": "ghost-muted" }),
                                    vec![
                                        glyph_node("send-horizontal", 14.0),
                                        text_node("Deliver…"),
                                    ],
                                ),
                                cx,
                                false,
                            );
                        }
                        if can_delete {
                            render_node(
                                ui,
                                &component(
                                    UI_BUTTON,
                                    "Button",
                                    json!({ "size": "xs", "variant": "ghost-destructive" }),
                                    vec![
                                        glyph_node("trash-2", 14.0),
                                        text_node("Delete"),
                                    ],
                                ),
                                cx,
                                false,
                            );
                        }
                    });
                    // The fixture's preset dialog renders for the row
                    // whose record matches — same nesting as the Web
                    // `renderDialog` slot inside `ArtifactActionsView`.
                    if let Some(dialog) = mutation_dialog {
                        if dialog.record.artifact_id == record.artifact_id {
                            if let Some(node) = mutation_dialog_node(dialog) {
                                render_node(ui, &node, cx, false);
                            }
                        }
                    }
                });
            }
        });
}

/* --------------------------- honesty footer --------------------------- */

/// `HonestyFooter` — shared by the export/search/verify reports.
/// `complete`/`returned`/`total` are `None` for the verify report
/// (the `"complete" in report` guard in TS).
#[allow(clippy::too_many_arguments)]
fn honesty_footer(
    ui: &mut Ui<'_>,
    complete: Option<bool>,
    returned: Option<f64>,
    total: Option<f64>,
    orphans: &[String],
    corrupt: &[String],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.column().w_fill().gap(2.0).children(|ui| {
        if complete == Some(false) {
            styled_text(
                ui,
                &format!(
                    "export truncated — showing {} of {} artifacts",
                    num_text(returned),
                    num_text(total)
                ),
                11.0,
                t.warning_foreground,
                false,
                false,
                false,
            );
        }
        if !orphans.is_empty() {
            ui.row().w_fill().min_w(0.0).items_center().gap(4.0).children(|ui| {
                styled_text(
                    ui,
                    &format!(
                        "{} orphan payload dir{} (no index record): ",
                        orphans.len(),
                        if orphans.len() == 1 { "" } else { "s" }
                    ),
                    11.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &orphans.join(", "), 11.0, t.muted_foreground, false, true, false);
                });
            });
        }
        if !corrupt.is_empty() {
            ui.row().w_fill().min_w(0.0).items_center().gap(4.0).children(|ui| {
                styled_text(
                    ui,
                    &format!(
                        "{} corrupt index record{} (failed parsing): ",
                        corrupt.len(),
                        if corrupt.len() == 1 { "" } else { "s" }
                    ),
                    11.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &corrupt.join(", "), 11.0, t.muted_foreground, false, true, false);
                });
            });
        }
    });
}

/* ------------------------------ filter bar ---------------------------- */

/// Closed `Select` for the filter bar — `SelectTrigger` carries the
/// Tailwind width (`w-28`/`w-32`); `SelectValue` shows the mapped
/// display label (the Web `SelectValue` render-prop output).
fn filter_select(sentinel: &str, display: &str, width: f32) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": sentinel }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            json!({ "width": width }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(display)],
            )],
        )],
    )
}

/// Live filter bar (#1818) — the same three controls as the fixture
/// leg, but kind/creator are keyboard-operable `ui.select`s and pane
/// is a controlled `ui.input`; edits emit `artifacts:filter:*` events
/// the host routes to `SurfaceDataHost::artifacts_action`.
fn live_filter_bar(
    ui: &mut Ui<'_>,
    filters: &FiltersProps,
    kinds: &[String],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
        ui.row().items_center().gap(4.0).children(|ui| {
            styled_text(ui, "kind", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
            let mut options: Vec<(String, String)> = vec![(
                "__all__".to_string(),
                "all kinds".to_string(),
            )];
            options.extend(kinds.iter().map(|k| (k.clone(), k.clone())));
            let mut selected = if filters.kind.is_empty() {
                "__all__".to_string()
            } else {
                filters.kind.clone()
            };
            if ui
                .select(&mut selected, &options)
                .small()
                .w(112.0)
                .aria_label("Kind filter")
                .changed()
            {
                let value = if selected == "__all__" { "" } else { &selected };
                cx.events.push(format!("artifacts:filter:kind:{value}"));
            }
        });
        ui.row().items_center().gap(4.0).children(|ui| {
            styled_text(ui, "pane", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
            ui.container(cpui::Style::default().w(112.0)).children(|ui| {
                ui.key("artifacts-pane", |ui| {
                    let mut value = filters.pane_id.clone();
                    let props = json!({
                        "size": "sm",
                        "value": filters.pane_id,
                        "placeholder": "e.g. w1:p1",
                        "aria-label": "Pane filter",
                    });
                    crate::components::input::render_controlled(ui, &props, cx, &mut value);
                    if value != filters.pane_id {
                        cx.events.push(format!("artifacts:filter:pane:{value}"));
                    }
                });
            });
        });
        ui.row().items_center().gap(4.0).children(|ui| {
            styled_text(ui, "creator", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
            let mut options: Vec<(String, String)> = vec![(
                "__all__".to_string(),
                "any creator".to_string(),
            )];
            options.extend(CREATED_BY_VALUES.iter().map(|v| (v.to_string(), v.to_string())));
            let mut selected = if filters.created_by.is_empty() {
                "__all__".to_string()
            } else {
                filters.created_by.clone()
            };
            if ui
                .select(&mut selected, &options)
                .small()
                .w(128.0)
                .aria_label("Created-by filter")
                .changed()
            {
                let value = if selected == "__all__" { "" } else { &selected };
                cx.events.push(format!("artifacts:filter:creator:{value}"));
            }
        });
    });
}

/// `FilterBar` — `flex flex-wrap items-center gap-x-2 gap-y-1.5`:
/// kind Select (w-28), pane Input (w-28), creator Select (w-32), each
/// led by a `text-2xs text-muted-foreground/70` field label.
fn filter_bar(
    ui: &mut Ui<'_>,
    filters: &FiltersProps,
    kinds: &[String],
    live: bool,
    cx: &mut MountCx,
) {
    if live {
        live_filter_bar(ui, filters, kinds, cx);
        return;
    }
    let t = cx.tokens;
    // `flex flex-col gap-1.5` wrapper is added by the caller.
    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
        // kind — `Select` value is the `__all__` sentinel; the trigger
        // shows the mapped label.
        ui.row().items_center().gap(4.0).children(|ui| {
            styled_text(ui, "kind", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
            render_node(
                ui,
                &filter_select(
                    if filters.kind.is_empty() { "__all__" } else { &filters.kind },
                    if filters.kind.is_empty() { "all kinds" } else { &filters.kind },
                    112.0,
                ),
                cx,
                false,
            );
        });
        // pane — `Input size="sm" w-28`.
        ui.row().items_center().gap(4.0).children(|ui| {
            styled_text(ui, "pane", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
            ui.column().w(112.0).children(|ui| {
                render_node(
                    ui,
                    &component(
                        UI_INPUT,
                        "Input",
                        json!({
                            "size": "sm",
                            "value": filters.pane_id,
                            "placeholder": "e.g. w1:p1",
                            "aria-label": "Pane filter",
                        }),
                        vec![],
                    ),
                    cx,
                    false,
                );
            });
        });
        // creator — `Select` with the `__all__` sentinel.
        ui.row().items_center().gap(4.0).children(|ui| {
            styled_text(ui, "creator", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
            render_node(
                ui,
                &filter_select(
                    if filters.created_by.is_empty() {
                        "__all__"
                    } else {
                        &filters.created_by
                    },
                    if filters.created_by.is_empty() {
                        "any creator"
                    } else {
                        &filters.created_by
                    },
                    128.0,
                ),
                cx,
                false,
            );
        });
    });
}

/* ---------------------------- registry section ------------------------ */

/// `RegistryView` — `flex flex-col gap-1.5`: heading, loading/error,
/// empty state (+ Register CTA) or the record rows, the
/// `N of total` count line and the honesty footer.
fn registry_view(
    ui: &mut Ui<'_>,
    slot: &RegistrySlotProps,
    active: bool,
    can_register: bool,
    cap: Option<&CapFixture>,
    mutation_dialog: Option<&MutationDialogFixtureProps>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(
            ui,
            if active { "Registry (filtered)" } else { "Registry" },
            cx,
        );
        if slot.loading && slot.report.is_none() {
            muted_line(ui, "loading artifacts…", 1.0, cx);
        }
        if let Some(error) = &slot.error {
            styled_text(
                ui,
                &format!("export failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let Some(report) = &slot.report {
            if report.artifacts.is_empty() {
                // Web: `flex flex-col items-start gap-1.5` — items-start
                // keeps the register button shrink-wrapped; a plain
                // stretched column would give it the full row width.
                ui.column().w_fill().items_start().gap(6.0).children(|ui| {
                    muted_line(
                        ui,
                        if active {
                            "no artifacts match these filters"
                        } else {
                            "no artifacts registered — producer plugins may not exist yet; an empty registry is honest, not an error"
                        },
                        1.0,
                        cx,
                    );
                    if !active && can_register {
                        render_node(
                            ui,
                            &component(
                                UI_BUTTON,
                                "Button",
                                json!({ "size": "sm" }),
                                vec![
                                    glyph_node("package-plus", 14.0),
                                    text_node("Register artifact…"),
                                ],
                            ),
                            cx,
                            false,
                        );
                    }
                });
            } else {
                ui.column().w_fill().gap(4.0).children(|ui| {
                    for record in &report.artifacts {
                        artifact_row(ui, record, cap, mutation_dialog, cx);
                    }
                });
            }
            if let Some(total) = report.total {
                let count_line = format!(
                    "{} of {} artifact{}{}",
                    report.artifacts.len(),
                    num_text(Some(total)),
                    if total == 1.0 { "" } else { "s" },
                    report
                        .session
                        .as_deref()
                        .map(|s| format!(" · session {s}"))
                        .unwrap_or_default()
                );
                muted_line(ui, &count_line, 0.7, cx);
            }
            honesty_footer(
                ui,
                report.complete,
                report.returned,
                report.total,
                &report.orphans,
                &report.corrupt,
                cx,
            );
        }
    });
}

/* ------------------------------- search -------------------------------- */

/// Live search controls (#1818) — controlled `ui.input`s for the
/// query and the `datetime-local` bounds plus the submit button's
/// `eventId`; edits emit `artifacts:query:*` / `artifacts:search:*`
/// and the submit emits `click:Search:submit`.
fn live_search_controls(
    ui: &mut Ui<'_>,
    slot: &SearchSlotProps,
    filters: &SearchFiltersProps,
    loading: bool,
    query_empty: bool,
    cx: &mut MountCx,
) {
    // `Input type="search" min-w-40 flex-1` — the fill column
    // approximates `flex-1`.
    ui.column().w(Sizing::FILL).min_w(160.0).children(|ui| {
        ui.key("artifacts-query", |ui| {
            let mut value = slot.query.clone();
            let props = json!({
                "size": "sm",
                "type": "search",
                "value": slot.query,
                "placeholder": "Search artifact metadata…",
                "aria-label": "Search artifacts",
            });
            crate::components::input::render_controlled(ui, &props, cx, &mut value);
            if value != slot.query {
                cx.events.push(format!("artifacts:query:{value}"));
            }
        });
    });
    // from — `Input type="datetime-local"` (intrinsic ~186px).
    ui.row().items_center().gap(4.0).children(|ui| {
        styled_text(ui, "from", 11.0, cx.tokens.muted_foreground.alpha(0.7), false, false, false);
        ui.container(cpui::Style::default().w(186.0)).children(|ui| {
            ui.key("artifacts-since", |ui| {
                let mut value = filters.since.clone();
                let props = json!({
                    "size": "sm",
                    "type": "datetime-local",
                    "value": filters.since,
                    "aria-label": "Since",
                    "title": "Since (inclusive, created_at)",
                });
                crate::components::input::render_controlled(ui, &props, cx, &mut value);
                if value != filters.since {
                    cx.events.push(format!("artifacts:search:since:{value}"));
                }
            });
        });
    });
    // to — same shape.
    ui.row().items_center().gap(4.0).children(|ui| {
        styled_text(ui, "to", 11.0, cx.tokens.muted_foreground.alpha(0.7), false, false, false);
        ui.container(cpui::Style::default().w(186.0)).children(|ui| {
            ui.key("artifacts-until", |ui| {
                let mut value = filters.until.clone();
                let props = json!({
                    "size": "sm",
                    "type": "datetime-local",
                    "value": filters.until,
                    "aria-label": "Until",
                    "title": "Until (inclusive, created_at)",
                });
                crate::components::input::render_controlled(ui, &props, cx, &mut value);
                if value != filters.until {
                    cx.events.push(format!("artifacts:search:until:{value}"));
                }
            });
        });
    });
    render_node(
        ui,
        &component(
            UI_BUTTON,
            "Button",
            json!({
                "size": "sm",
                "type": "submit",
                "variant": if loading || query_empty { "secondary" } else { "default" },
                "disabled": loading || query_empty,
                "eventId": "submit",
            }),
            vec![
                glyph_node("search", 16.0),
                text_node(if loading { "Searching…" } else { "Search" }),
            ],
        ),
        cx,
        false,
    );
}

/// `SearchView` — `flex flex-col gap-1.5`: heading, the submit form
/// (query Input + from/to datetime Inputs + Search button), error,
/// and the results block (count line, rows, honesty footer).
fn search_view(
    ui: &mut Ui<'_>,
    slot: &SearchSlotProps,
    filters: &SearchFiltersProps,
    cap: Option<&CapFixture>,
    mutation_dialog: Option<&MutationDialogFixtureProps>,
    live: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let loading = slot.loading;
    let query_empty = slot.query.trim().is_empty();
    ui.column().w_fill().gap(6.0).children(|ui| {
        section_heading(ui, "Search", cx);
        // `<form className="flex flex-wrap items-center gap-1.5">` —
        // block-level on the Web leg (full width), `role=form` labelled
        // by its textContent ("fromtoSearch"), same carrier pattern as
        // `conversations_surface`.
        ui.stack().w_fill().children(|ui| {
            ui.row().w_fill().items_center().gap(6.0).children(|ui| {
            if live {
                live_search_controls(ui, slot, filters, loading, query_empty, cx);
            } else {
            // `Input type="search" min-w-40 flex-1` — the fill column
            // approximates `flex-1`.
            ui.column().w(Sizing::FILL).min_w(160.0).children(|ui| {
                render_node(
                    ui,
                    &component(
                        UI_INPUT,
                        "Input",
                        json!({
                            "size": "sm",
                            "type": "search",
                            "value": slot.query,
                            "placeholder": "Search artifact metadata…",
                            "aria-label": "Search artifacts",
                        }),
                        vec![],
                    ),
                    cx,
                    false,
                );
            });
            // from — `Input type="datetime-local"` (intrinsic ~186px).
            ui.row().items_center().gap(4.0).children(|ui| {
                styled_text(ui, "from", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
                ui.container(cpui::Style::default().w(186.0)).children(|ui| {
                    render_node(
                        ui,
                        &component(
                            UI_INPUT,
                            "Input",
                            json!({
                                "size": "sm",
                                "type": "datetime-local",
                                "value": filters.since,
                                "aria-label": "Since",
                                "title": "Since (inclusive, created_at)",
                            }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                });
            });
            // to — same shape.
            ui.row().items_center().gap(4.0).children(|ui| {
                styled_text(ui, "to", 11.0, t.muted_foreground.alpha(0.7), false, false, false);
                ui.container(cpui::Style::default().w(186.0)).children(|ui| {
                    render_node(
                        ui,
                        &component(
                            UI_INPUT,
                            "Input",
                            json!({
                                "size": "sm",
                                "type": "datetime-local",
                                "value": filters.until,
                                "aria-label": "Until",
                                "title": "Until (inclusive, created_at)",
                            }),
                            vec![],
                        ),
                        cx,
                        false,
                    );
                });
            });
            render_node(
                ui,
                &component(
                    UI_BUTTON,
                    "Button",
                    json!({
                        "size": "sm",
                        "type": "submit",
                        "variant": if loading || query_empty { "secondary" } else { "default" },
                        "disabled": loading || query_empty,
                    }),
                    vec![
                        glyph_node("search", 16.0),
                        text_node(if loading { "Searching…" } else { "Search" }),
                    ],
                ),
                cx,
                false,
            );
            }
            });
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .aria_role(Role::Form)
                .aria_label("fromtoSearch".to_string())
                .paint(|_| {});
        });
        if let Some(error) = &slot.error {
            styled_text(
                ui,
                &format!("search failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let (Some(searched), Some(report)) = (&slot.searched, &slot.report) {
            ui.column().w_fill().gap(4.0).children(|ui| {
                if report.artifacts.is_empty() {
                    muted_line(ui, &format!("no artifacts match \"{searched}\""), 1.0, cx);
                } else {
                    let shown = report.artifacts.len();
                    let total = report.total.map(|v| v as usize).unwrap_or(shown);
                    let mut count = format!("{shown} of {total} match");
                    if report.total.is_some() && shown < total {
                        count.push_str(" (truncated by limit)");
                    }
                    muted_line(ui, &count, 0.7, cx);
                    ui.column().w_fill().gap(4.0).children(|ui| {
                        for record in &report.artifacts {
                            artifact_row(ui, record, cap, mutation_dialog, cx);
                        }
                    });
                }
                honesty_footer(
                    ui,
                    report.complete,
                    report.returned,
                    report.total,
                    &report.orphans,
                    &report.corrupt,
                    cx,
                );
            });
        }
    });
}

/* ------------------------------- verify -------------------------------- */

/// `VerifyRow` — `flex min-w-0 flex-col gap-0.5 rounded-md
/// border border-border/60 px-2 py-1.5`: status badge + mono id +
/// kind, issues/failed-checks lines, title.
fn verify_row(ui: &mut Ui<'_>, result: &VerificationProps, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column()
        .w_fill()
        .min_w(0.0)
        .gap(2.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .border(1.0, t.border.alpha(0.6))
        .children(|ui| {
            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                render_node(
                    ui,
                    &badge_node(verify_status(&result.status), &result.status),
                    cx,
                    false,
                );
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, &result.artifact_id, 11.0, t.foreground, false, true, true);
                });
                if let Some(kind) = result.artifact.as_ref().and_then(|a| a.kind.as_deref()) {
                    styled_text(ui, kind, 11.0, t.muted_foreground, false, false, false);
                }
            });
            if !result.issues.is_empty() {
                muted_line(ui, &format!("issues: {}", result.issues.join(", ")), 1.0, cx);
            }
            let failed: Vec<&str> = [
                ("payload_exists", result.checks.payload_exists),
                ("sha256_match", result.checks.sha256_match),
                ("size_match", result.checks.size_match),
                ("mime_match", result.checks.mime_match),
            ]
            .into_iter()
            .filter(|(_, v)| *v == Some(false))
            .map(|(name, _)| name)
            .collect();
            if !failed.is_empty() {
                muted_line(
                    ui,
                    &format!("failed checks: {}", failed.join(", ")),
                    0.7,
                    cx,
                );
            }
            if let Some(title) = result
                .artifact
                .as_ref()
                .and_then(|a| a.title.as_deref())
            {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, title, 11.0, t.muted_foreground.alpha(0.7), false, false, true);
                });
            }
        });
}

/// `VerifyView` — `flex flex-col gap-1.5`: heading + Verify button
/// row, the read-only note, error, and the report block (summary
/// counts, rows, honesty footer).
fn verify_view(ui: &mut Ui<'_>, slot: &VerifySlotProps, live: bool, cx: &mut MountCx) {
    let t = cx.tokens;
    let loading = slot.loading;
    ui.column().w_fill().gap(6.0).children(|ui| {
        // `flex items-center justify-between gap-2`.
        ui.row().w_fill().items_center().justify_between().gap(8.0).children(|ui| {
            section_heading_fit(ui, "Integrity verify", cx);
            let mut button_props = json!({
                "size": "xs",
                "variant": "ghost",
                "disabled": loading,
                "title": "Re-check payload existence, sha256, size, mime and oversize flags (read-only; may hash every payload)",
            });
            if live {
                button_props["eventId"] = json!("verify");
            }
            render_node(
                ui,
                &component(
                    UI_BUTTON,
                    "Button",
                    button_props,
                    vec![
                        glyph_node("shield-check", 14.0),
                        text_node(if loading { "Verifying…" } else { "Verify" }),
                    ],
                ),
                cx,
                false,
            );
        });
        muted_line(
            ui,
            "read-only health report — ok | corrupt | missing per artifact",
            0.7,
            cx,
        );
        if let Some(error) = &slot.error {
            styled_text(
                ui,
                &format!("verify failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let Some(report) = &slot.report {
            ui.column().w_fill().gap(4.0).children(|ui| {
                let checked = report
                    .summary
                    .total
                    .map(|v| v as usize)
                    .unwrap_or(report.results.len());
                // `flex flex-wrap items-center gap-2` summary line —
                // approximated as one row of colored spans.
                ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                    styled_text(ui, &format!("{checked} checked — "), 11.0, t.muted_foreground, false, false, false);
                    styled_text(
                        ui,
                        &format!("{} ok", num_text(report.summary.ok)),
                        11.0,
                        t.success_foreground,
                        true,
                        false,
                        false,
                    );
                    styled_text(ui, ", ", 11.0, t.muted_foreground, false, false, false);
                    styled_text(
                        ui,
                        &format!("{} corrupt", num_text(report.summary.corrupt)),
                        11.0,
                        t.destructive_foreground,
                        true,
                        false,
                        false,
                    );
                    styled_text(ui, ", ", 11.0, t.muted_foreground, false, false, false);
                    styled_text(
                        ui,
                        &format!("{} missing", num_text(report.summary.missing)),
                        11.0,
                        t.warning_foreground,
                        true,
                        false,
                        false,
                    );
                });
                if report.results.is_empty() {
                    muted_line(ui, "no artifacts to verify", 1.0, cx);
                } else {
                    ui.column().w_fill().gap(4.0).children(|ui| {
                        for result in &report.results {
                            verify_row(ui, result, cx);
                        }
                    });
                }
                honesty_footer(
                    ui,
                    None,
                    None,
                    None,
                    &report.orphans,
                    &report.corrupt,
                    cx,
                );
            });
        }
    });
}

/* --------------------------- mutation dialog -------------------------- */

/// `ArtifactMutationDialogView` — the `Dialog open` node tree. The
/// body is a registered `MutationDialogBody` component so the shared
/// `ui.dialog` chrome (backdrop + centered `max-w-lg` panel +
/// header/footer) renders exactly like the Web leg.
fn mutation_dialog_node(dialog: &MutationDialogFixtureProps) -> Option<Node> {
    let (title, confirm, desc) = row_action_lookup(&dialog.action)?;
    let is_deliver = dialog.action == "deliver";
    let pane_id = dialog
        .pane_id
        .clone()
        .unwrap_or_else(|| dialog.record.owner.pane_id.clone().unwrap_or_default());
    let body_props = json!({
        "action": dialog.action,
        "record": dialog.record,
        "targetKind": dialog.target_kind.clone().unwrap_or_else(|| "agent".to_string()),
        "paneId": pane_id,
        "note": dialog.note.clone().unwrap_or_default(),
        "force": dialog.force.unwrap_or(false),
        "busy": dialog.busy,
        "error": dialog.error,
        "result": dialog.result,
    });
    let form_valid = !is_deliver || !pane_id.trim().is_empty();
    let has_result = dialog.result.is_some();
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
                    {
                        let mut buttons = vec![component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": dialog.busy }),
                            vec![text_node(if has_result { "Done" } else { "Cancel" })],
                        )];
                        if !has_result {
                            buttons.push(component(
                                UI_BUTTON,
                                "Button",
                                json!({
                                    "size": "sm",
                                    "variant": if dialog.action == "delete" { "destructive" } else { "default" },
                                    "disabled": dialog.busy || !form_valid,
                                }),
                                vec![text_node(&if dialog.busy {
                                    "Working…".to_string()
                                } else {
                                    confirm.to_string()
                                })],
                            ));
                        }
                        buttons
                    },
                ),
            ],
        )],
    ))
}

/// Props for the registered `MutationDialogBody` component.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MutationDialogBodyProps {
    action: String,
    record: RecordProps,
    target_kind: String,
    pane_id: String,
    note: String,
    force: bool,
    busy: bool,
    error: Option<String>,
    result: Option<MutationResultProps>,
}

/// `MutationDialogBody` render entry — `DialogPanel` child rendering
/// the `flex flex-col gap-3` form body.
pub fn render_mutation_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: MutationDialogBodyProps =
        serde_json::from_value(props.clone()).unwrap_or_default();
    mutation_dialog_body(ui, &parsed, cx);
}

/// `ArtifactMutationResultView` — the verbatim deliver/delete result
/// document inside the mutation dialog.
fn mutation_result_block(ui: &mut Ui<'_>, result: &MutationResultProps, cx: &mut MountCx) {
    let t = cx.tokens;
    match result {
        MutationResultProps::Deliver { result } => {
            ui.column()
                .w_fill()
                .gap(4.0)
                .px(8.0)
                .py(6.0)
                .rounded(6.0)
                .border(1.0, t.border)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        render_node(ui, &badge_node("ok", "delivered"), cx, false);
                        styled_text(
                            ui,
                            &format!(
                                "{} → {} {}",
                                result.method.as_deref().unwrap_or("?"),
                                result.target.kind.as_deref().unwrap_or("?"),
                                result.target.pane_id.as_deref().unwrap_or("?")
                            ),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    });
                    styled_text(
                        ui,
                        &format!("artifact {}", result.artifact_id.as_deref().unwrap_or("?")),
                        11.0,
                        t.muted_foreground,
                        false,
                        true,
                        false,
                    );
                    if let Some(message) = &result.message {
                        // `max-h-40 overflow-auto` — no scroll container
                        // in this cpui version; the message renders
                        // full (recorded approximation).
                        ui.column()
                            .w_fill()
                            .px(6.0)
                            .py(6.0)
                            .rounded(4.0)
                            .bg(t.muted.alpha(0.4))
                            .children(|ui| {
                                styled_text(ui, message, 11.0, t.muted_foreground, false, true, false);
                            });
                    }
                });
        }
        MutationResultProps::Delete { result } => {
            ui.column()
                .w_fill()
                .gap(4.0)
                .px(8.0)
                .py(6.0)
                .rounded(6.0)
                .border(1.0, t.border)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        render_node(ui, &badge_node("ok", "deleted"), cx, false);
                        styled_text(
                            ui,
                            &result.artifact_id.clone().unwrap_or_else(|| "?".to_string()),
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            false,
                        );
                    });
                    styled_text(
                        ui,
                        &format!(
                            "storage {} · payload {}",
                            result.storage_mode.as_deref().unwrap_or("?"),
                            match result.removed_payload {
                                Some(true) => "removed".to_string(),
                                Some(false) => "kept (path_ref external file)".to_string(),
                                None => "?".to_string(),
                            }
                        ),
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                });
        }
    }
}

/// DialogPanel body — `flex flex-col gap-3`: identity box, the
/// deliver/delete form fields, error line, result block.
fn mutation_dialog_body(ui: &mut Ui<'_>, props: &MutationDialogBodyProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let is_deliver = props.action == "deliver";
    let referenced = !props.record.refs.is_empty();
    ui.column().w_fill().gap(12.0).children(|ui| {
        // Identity box — `rounded-md border border-border/60 px-2
        // py-1.5` + `flex flex-col gap-0.5` lines.
        ui.column()
            .w_fill()
            .gap(2.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .children(|ui| {
                for line in artifact_identity_lines(&props.record) {
                    styled_text(ui, &line, 11.0, t.muted_foreground, false, false, false);
                }
            });

        if is_deliver {
            ui.column().w_fill().gap(6.0).children(|ui| {
                // `flex items-center gap-1.5`: target-kind Select (w-32)
                // + pane Input (w-44).
                ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                    render_node(
                        ui,
                        &component(
                            UI_SELECT,
                            "Select",
                            json!({ "value": props.target_kind }),
                            vec![component(
                                UI_SELECT,
                                "SelectTrigger",
                                json!({ "width": 128.0 }),
                                vec![component(
                                    UI_SELECT,
                                    "SelectValue",
                                    json!({}),
                                    // `<SelectValue />` renders the raw
                                    // value on the Web leg — the item
                                    // labels only exist inside the
                                    // closed popup.
                                    vec![text_node(&props.target_kind)],
                                )],
                            )],
                        ),
                        cx,
                        false,
                    );
                    ui.column().w(176.0).children(|ui| {
                        render_node(
                            ui,
                            &component(
                                UI_INPUT,
                                "Input",
                                json!({
                                    "size": "sm",
                                    "value": props.pane_id,
                                    "placeholder": "target pane id (e.g. w1:p1)",
                                    "aria-label": "Deliver target pane",
                                }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                    });
                });
                if props.target_kind == "pane" {
                    muted_line(
                        ui,
                        "pane target sends literal text via pane.send_text — embedded newlines reach the PTY as Enter",
                        0.7,
                        cx,
                    );
                }
                render_node(
                    ui,
                    &component(
                        UI_INPUT,
                        "Input",
                        json!({
                            "size": "sm",
                            "value": props.note,
                            "placeholder": "note (optional — appended to the delivered message)",
                            "aria-label": "Deliver note",
                        }),
                        vec![],
                    ),
                    cx,
                    false,
                );
            });
        } else {
            ui.column().w_fill().gap(4.0).children(|ui| {
                if referenced {
                    styled_text(
                        ui,
                        &format!(
                            "this record carries {} ref{} — delete refuses without --force",
                            props.record.refs.len(),
                            if props.record.refs.len() == 1 { "" } else { "s" }
                        ),
                        11.0,
                        t.warning,
                        false,
                        false,
                        false,
                    );
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        render_node(
                            ui,
                            &component(
                                UI_SWITCH,
                                "Switch",
                                json!({
                                    "size": "sm",
                                    "checked": props.force,
                                    "aria-label": "Force delete referenced artifact",
                                }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                        styled_text(
                            ui,
                            "Force delete (--force) — removes the record despite its back-references; consumers of those refs will dangle",
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    });
                }
                if props.record.storage.mode.as_deref() == Some("path_ref") {
                    muted_line(
                        ui,
                        "path_ref storage: only the index record is removed — the external file at the resolved path is never touched",
                        0.7,
                        cx,
                    );
                }
            });
        }

        if let Some(error) = &props.error {
            styled_text(
                ui,
                &format!("mutation failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let Some(result) = &props.result {
            mutation_result_block(ui, result, cx);
        }
    });
}

/* ---------------------------- register dialog ------------------------- */

/// `RegisterArtifactDialogView` — the `Dialog open` node tree with a
/// registered `RegisterDialogBody`.
fn register_dialog_node(
    dialog: &RegisterDialogFixtureProps,
    kinds: &[String],
) -> Node {
    let form_valid = !dialog.path.trim().is_empty();
    let has_record = dialog.record.is_some();
    let body_props = json!({
        "dialog": dialog,
        "kinds": kinds,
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
                            vec![text_node("Register artifact?")],
                        ),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(
                                "Registers an existing file on this host into the artifact registry. state_copy (default) copies the payload into plugin state; path_ref stores only the resolved path. HTML payloads must open like a document — the plugin validates shape, never renders.",
                            )],
                        ),
                    ],
                ),
                component(
                    UI_DIALOG,
                    "DialogPanel",
                    json!({}),
                    vec![component(
                        SURFACE_TSX,
                        "RegisterDialogBody",
                        body_props,
                        vec![],
                    )],
                ),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    {
                        let mut buttons = vec![component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": dialog.busy }),
                            vec![text_node(if has_record { "Done" } else { "Cancel" })],
                        )];
                        if !has_record {
                            buttons.push(component(
                                UI_BUTTON,
                                "Button",
                                json!({
                                    "size": "sm",
                                    "disabled": dialog.busy || !form_valid,
                                }),
                                vec![text_node(if dialog.busy {
                                    "Working…"
                                } else {
                                    "Register"
                                })],
                            ));
                        }
                        buttons
                    },
                ),
            ],
        )],
    )
}

/// Props for the registered `RegisterDialogBody` component.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RegisterDialogBodyProps {
    dialog: RegisterDialogFixtureProps,
    kinds: Vec<String>,
}

/// `RegisterDialogBody` render entry.
pub fn render_register_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: RegisterDialogBodyProps =
        serde_json::from_value(props.clone()).unwrap_or_default();
    register_dialog_body(ui, &parsed.dialog, &parsed.kinds, cx);
}

/// A `grid grid-cols-[5rem_1fr] items-center gap-1.5` form row —
/// `5rem` label column + fill control column.
fn register_field_row(
    ui: &mut Ui<'_>,
    label: &str,
    control: &Node,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.row().w_fill().items_center().gap(6.0).children(|ui| {
        ui.column().w(80.0).children(|ui| {
            styled_text(ui, label, 11.0, t.muted_foreground, false, false, false);
        });
        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
            render_node(ui, control, cx, false);
        });
    });
}

/// Closed `Select` with `w-full` fill inside the form grid — the Web
/// `SelectTrigger className="w-full"`.
fn form_select(sentinel: &str, display: &str) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": sentinel }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            json!({ "fill": true }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(display)],
            )],
        )],
    )
}

/// DialogPanel body — `flex flex-col gap-3`: the 5rem/1fr form grid,
/// refs textarea, path echo, error, registered-record box.
fn register_dialog_body(
    ui: &mut Ui<'_>,
    dialog: &RegisterDialogFixtureProps,
    kinds: &[String],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let _ = kinds;
    ui.column().w_fill().gap(12.0).children(|ui| {
        // `grid grid-cols-[5rem_1fr] items-center gap-1.5` — approximated
        // as stacked label/control rows (grid columns don't wrap).
        ui.column().w_fill().gap(6.0).children(|ui| {
            register_field_row(
                ui,
                "path",
                &component(
                    UI_INPUT,
                    "Input",
                    json!({
                        "size": "sm",
                        "value": dialog.path,
                        "placeholder": "/absolute/path/to/file",
                        "aria-label": "Artifact source path",
                    }),
                    vec![],
                ),
                cx,
            );
            register_field_row(
                ui,
                "kind",
                &form_select(
                    if dialog.kind.is_empty() { "__auto__" } else { &dialog.kind },
                    if dialog.kind.is_empty() { "auto (infer)" } else { &dialog.kind },
                ),
                cx,
            );
            register_field_row(
                ui,
                "storage",
                &form_select(
                    if dialog.storage.is_empty() { "__default__" } else { &dialog.storage },
                    if dialog.storage.is_empty() {
                        "default (state_copy)"
                    } else {
                        &dialog.storage
                    },
                ),
                cx,
            );
            register_field_row(
                ui,
                "title",
                &component(
                    UI_INPUT,
                    "Input",
                    json!({
                        "size": "sm",
                        "value": dialog.title,
                        "placeholder": "optional display name",
                        "aria-label": "Artifact title",
                    }),
                    vec![],
                ),
                cx,
            );
            register_field_row(
                ui,
                "pane",
                &component(
                    UI_INPUT,
                    "Input",
                    json!({
                        "size": "sm",
                        "value": dialog.pane_id,
                        "placeholder": "owner pane id (e.g. w1:p1)",
                        "aria-label": "Owner pane",
                    }),
                    vec![],
                ),
                cx,
            );
            register_field_row(
                ui,
                "created by",
                &form_select(
                    if dialog.created_by.is_empty() {
                        "__any__"
                    } else {
                        &dialog.created_by
                    },
                    if dialog.created_by.is_empty() {
                        "plugin default"
                    } else {
                        &dialog.created_by
                    },
                ),
                cx,
            );
        });

        // refs block — label + Textarea (`min-h-14`; maps to the input
        // port, `rows`/resize are recorded diffs).
        ui.column().w_fill().gap(4.0).children(|ui| {
            styled_text(
                ui,
                "refs (optional — one per line, e.g. conversations:event/evt-1; referenced records refuse delete/gc without force)",
                11.0,
                t.muted_foreground,
                false,
                false,
                false,
            );
            render_node(
                ui,
                &component(
                    UI_INPUT,
                    "Textarea",
                    json!({
                        "value": dialog.refs,
                        "placeholder": "conversations:event/evt-1\nhandoff:record/h-1",
                        "aria-label": "Artifact refs",
                        "className": "min-h-14",
                    }),
                    vec![],
                ),
                cx,
                false,
            );
        });

        // `registers <path> as <kind> (<storage>)` echo.
        if !dialog.path.trim().is_empty() {
            let mut echo = format!("registers {}", dialog.path.trim());
            if !dialog.kind.is_empty() {
                echo.push_str(&format!(" as {}", dialog.kind));
            }
            if !dialog.storage.is_empty() {
                echo.push_str(&format!(" ({})", dialog.storage));
            }
            ui.row().w_fill().items_center().gap(4.0).children(|ui| {
                styled_text(ui, &echo, 11.0, t.muted_foreground, false, false, false);
            });
        }
        if let Some(error) = &dialog.error {
            styled_text(
                ui,
                &format!("register failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let Some(record) = &dialog.record {
            ui.column()
                .w_fill()
                .gap(4.0)
                .px(8.0)
                .py(6.0)
                .rounded(6.0)
                .border(1.0, t.border)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        styled_text(
                            ui,
                            record.kind.as_deref().unwrap_or("unknown"),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                        styled_text(
                            ui,
                            &record.artifact_id,
                            11.0,
                            t.muted_foreground,
                            false,
                            true,
                            false,
                        );
                    });
                    let mut line = record
                        .title
                        .clone()
                        .unwrap_or_else(|| artifact_filename(record));
                    if let Some(path) = record.storage.resolved_path.as_deref() {
                        line.push_str(&format!(" · {path}"));
                    }
                    styled_text(ui, &line, 11.0, t.muted_foreground, false, false, false);
                    if !record.warnings.is_empty() {
                        styled_text(
                            ui,
                            &format!("warnings: {}", record.warnings.join(", ")),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    }
                });
        }
    });
}

/* ------------------------------ gc dialog ----------------------------- */

/// `GcArtifactsDialogView` — the `Dialog open` node tree with a
/// registered `GcDialogBody`.
fn gc_dialog_node(dialog: &GcDialogFixtureProps) -> Node {
    let older_than = &dialog.older_than;
    // `new Date(olderThan)` validity — approximated: datetime-local
    // values are `YYYY-MM-DDTHH:MM`; fixtures only carry empty or
    // well-formed strings.
    let older_than_valid =
        !older_than.is_empty() && older_than.len() >= 10 && older_than.contains('-');
    let form_valid = older_than_valid;
    let has_report = dialog.report.is_some();
    let dry_run = dialog.dry_run.unwrap_or(true);
    let body_props = json!({
        "dialog": dialog,
        "olderThanValid": older_than_valid,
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
                            vec![text_node("Collect old artifacts?")],
                        ),
                        component(
                            UI_DIALOG,
                            "DialogDescription",
                            json!({}),
                            vec![text_node(
                                "Removes unreferenced artifact records created strictly before the cutoff. state_copy payloads are deleted with the record; path_ref external files are never touched. Referenced records are always skipped. Dry run previews the full evaluation with zero mutation.",
                            )],
                        ),
                    ],
                ),
                component(
                    UI_DIALOG,
                    "DialogPanel",
                    json!({}),
                    vec![component(SURFACE_TSX, "GcDialogBody", body_props, vec![])],
                ),
                component(
                    UI_DIALOG,
                    "DialogFooter",
                    json!({}),
                    {
                        let mut buttons = vec![component(
                            UI_BUTTON,
                            "Button",
                            json!({ "size": "sm", "variant": "ghost", "disabled": dialog.busy }),
                            vec![text_node(if has_report { "Done" } else { "Cancel" })],
                        )];
                        // `{report === null ? <Button …/> : null}` — the
                        // action button unmounts once a report lands.
                        if !has_report {
                            buttons.push(component(
                                UI_BUTTON,
                                "Button",
                                json!({
                                    "size": "sm",
                                    "variant": if dry_run { "default" } else { "destructive" },
                                    "disabled": dialog.busy || !form_valid,
                                }),
                                vec![text_node(&if dialog.busy {
                                    "Working…".to_string()
                                } else if dry_run {
                                    "Preview".to_string()
                                } else {
                                    "Collect".to_string()
                                })],
                            ));
                        }
                        buttons
                    },
                ),
            ],
        )],
    )
}

/// Props for the registered `GcDialogBody` component.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GcDialogBodyProps {
    dialog: GcDialogFixtureProps,
    older_than_valid: bool,
}

/// `GcDialogBody` render entry.
pub fn render_gc_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let parsed: GcDialogBodyProps = serde_json::from_value(props.clone()).unwrap_or_default();
    gc_dialog_body(ui, &parsed.dialog, parsed.older_than_valid, cx);
}

/// DialogPanel body — `flex flex-col gap-3`: cutoff input + dry-run
/// switch row, validity/error lines, the gc report block.
fn gc_dialog_body(
    ui: &mut Ui<'_>,
    dialog: &GcDialogFixtureProps,
    older_than_valid: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let dry_run = dialog.dry_run.unwrap_or(true);
    ui.column().w_fill().gap(12.0).children(|ui| {
        // `flex flex-wrap items-center gap-2`: the datetime Input is
        // `w-full` on the Web leg (100% basis → the Switch row wraps
        // to the next line at this dialog width).
        ui.row().w_fill().flex_wrap().items_center().gap(8.0).children(|ui| {
            ui.container(cpui::Style::default().w(Sizing::Percent(1.0))).children(|ui| {
                render_node(
                    ui,
                    &component(
                        UI_INPUT,
                        "Input",
                        json!({
                            "size": "sm",
                            "type": "datetime-local",
                            "value": dialog.older_than,
                            "aria-label": "Collect artifacts older than",
                            "title": "Collect artifacts older than (created_at strictly before)",
                        }),
                        vec![],
                    ),
                    cx,
                    false,
                );
            });
            ui.row().items_center().gap(8.0).children(|ui| {
                render_node(
                    ui,
                    &component(
                        UI_SWITCH,
                        "Switch",
                        json!({
                            "size": "sm",
                            "checked": dry_run,
                            "aria-label": "Dry run",
                        }),
                        vec![],
                    ),
                    cx,
                    false,
                );
                styled_text(
                    ui,
                    "dry run (evaluate only, no mutation)",
                    11.0,
                    t.muted_foreground,
                    false,
                    false,
                    false,
                );
            });
        });
        if !dialog.older_than.is_empty() && !older_than_valid {
            styled_text(ui, "enter a valid date/time", 11.0, t.destructive, false, false, false);
        }
        if let Some(error) = &dialog.error {
            styled_text(
                ui,
                &format!("gc failed: {error}"),
                11.0,
                t.destructive,
                false,
                false,
                false,
            );
        }
        if let Some(report) = &dialog.report {
            ui.column()
                .w_fill()
                .gap(6.0)
                .px(8.0)
                .py(6.0)
                .rounded(6.0)
                .border(1.0, t.border)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(8.0).children(|ui| {
                        render_node(
                            ui,
                            &badge_node(
                                if report.dry_run == Some(true) { "info" } else { "ok" },
                                if report.dry_run == Some(true) { "dry run" } else { "collected" },
                            ),
                            cx,
                            false,
                        );
                        styled_text(
                            ui,
                            &format!(
                                "older than {} · evaluated {} · expired {}",
                                report.older_than.as_deref().unwrap_or("?"),
                                num_text(report.evaluated),
                                num_text(report.expired)
                            ),
                            11.0,
                            t.muted_foreground,
                            false,
                            false,
                            false,
                        );
                    });
                    let mut totals = format!(
                        "{} deleted · {} would delete · {} skipped (referenced) · {} skipped (other) · {} kept",
                        num_text(report.totals.deleted),
                        num_text(report.totals.would_delete),
                        num_text(report.totals.skipped_referenced),
                        num_text(report.totals.skipped_other),
                        num_text(report.totals.kept),
                    );
                    let errors = report.totals.errors.unwrap_or(0.0);
                    if errors > 0.0 {
                        totals.push_str(&format!(
                            " · {} error{}",
                            num_text(Some(errors)),
                            if errors == 1.0 { "" } else { "s" }
                        ));
                    }
                    styled_text(ui, &totals, 11.0, t.muted_foreground, false, false, false);
                    if report.entries.is_empty() {
                        styled_text(ui, "no entries reported", 11.0, t.muted_foreground, false, false, false);
                    } else {
                        ui.column().w_fill().gap(2.0).children(|ui| {
                            for entry in &report.entries {
                                ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                                    render_node(
                                        ui,
                                        &badge_node(
                                            gc_action_status(entry.action.as_deref().unwrap_or("")),
                                            entry.action.as_deref().unwrap_or("?"),
                                        ),
                                        cx,
                                        false,
                                    );
                                    ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                                        styled_text(
                                            ui,
                                            &entry.artifact_id,
                                            11.0,
                                            t.foreground,
                                            false,
                                            true,
                                            true,
                                        );
                                    });
                                    let mut tail = entry
                                        .reason
                                        .clone()
                                        .or_else(|| entry.storage_mode.clone())
                                        .unwrap_or_default();
                                    if entry.removed_payload == Some(true) {
                                        if !tail.is_empty() {
                                            tail.push_str(" · ");
                                        }
                                        tail.push_str("payload removed");
                                    }
                                    if let Some(error) = &entry.error {
                                        if !tail.is_empty() {
                                            tail.push_str(" · ");
                                        }
                                        tail.push_str(error);
                                    }
                                    styled_text(
                                        ui,
                                        &tail,
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        false,
                                    );
                                });
                            }
                        });
                    }
                    if !report.orphans.is_empty() || !report.corrupt.is_empty() {
                        let mut line = String::new();
                        if !report.orphans.is_empty() {
                            line.push_str(&format!(
                                "{} orphan payload dir(s): {}",
                                report.orphans.len(),
                                report.orphans.join(", ")
                            ));
                        }
                        if !report.orphans.is_empty() && !report.corrupt.is_empty() {
                            line.push_str(" · ");
                        }
                        if !report.corrupt.is_empty() {
                            line.push_str(&format!(
                                "{} corrupt index record(s): {}",
                                report.corrupt.len(),
                                report.corrupt.join(", ")
                            ));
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
    });
}

/* --------------------------------- view -------------------------------- */

/// `filtersActive` — any registry filter active → "(filtered)".
fn filters_active(filters: &FiltersProps) -> bool {
    !filters.kind.is_empty()
        || !filters.pane_id.trim().is_empty()
        || !filters.created_by.is_empty()
}

/// `ArtifactsSurfaceView` — `flex h-full min-h-0 flex-col` >
/// `DialogPanel` > padded content column: header row (intro + gated
/// actions), status/report-error lines, then the filter bar +
/// registry/search/verify sections when `ready || report`.
fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, live: bool, cx: &mut MountCx) {
    let t = cx.tokens;
    let sections_visible = matches!(props.status, StatusProps::Ready { .. })
        || props.report.is_some();
    let can_register = supports_mutation(props.cap.as_ref(), "register");
    let can_gc = supports_mutation(props.cap.as_ref(), "gc");
    let kinds: Vec<String> = props
        .cap
        .as_ref()
        .filter(|c| !c.kinds.is_empty())
        .map(|c| c.kinds.clone())
        .unwrap_or_else(|| FALLBACK_KINDS.iter().map(|k| k.to_string()).collect());

    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(24.0).gap(16.0).children(|ui| {
            // Header row — `flex flex-wrap items-start gap-2`: intro
            // paragraph + `ml-auto` action cluster.
            ui.row().w_fill().items_start().gap(8.0).children(|ui| {
                ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
                    styled_text(ui, DESC, 11.0, t.muted_foreground, false, false, false);
                });
                ui.row().items_center().gap(4.0).children(|ui| {
                    if can_register {
                        render_node(
                            ui,
                            &component(
                                UI_BUTTON,
                                "Button",
                                json!({
                                    "size": "xs",
                                    "variant": "ghost",
                                    "title": "Register an existing host file into the artifact registry",
                                }),
                                vec![
                                    glyph_node("package-plus", 14.0),
                                    text_node("Register…"),
                                ],
                            ),
                            cx,
                            false,
                        );
                    }
                    if can_gc {
                        render_node(
                            ui,
                            &component(
                                UI_BUTTON,
                                "Button",
                                json!({
                                    "size": "xs",
                                    "variant": "ghost",
                                    "title": "Collect unreferenced artifacts older than a cutoff (dry-run first)",
                                }),
                                vec![
                                    glyph_node("eraser", 14.0),
                                    text_node("GC…"),
                                ],
                            ),
                            cx,
                            false,
                        );
                    }
                    render_node(
                        ui,
                        &component(
                            UI_BUTTON,
                            "Button",
                            json!({
                                "size": "xs",
                                "variant": "ghost",
                                "disabled": props.refreshing,
                                "aria-label": "Refresh artifacts",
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
            });

            match &props.status {
                StatusProps::Loading => {
                    centered_status(ui, "loading artifacts…", t.muted_foreground);
                }
                StatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    if props.report.is_some() {
                        line.push_str(" (showing last known registry)");
                    }
                    centered_status(ui, &line, t.muted_foreground);
                }
                _ => {}
            }

            if let Some(report_error) = &props.report_error {
                styled_text(
                    ui,
                    &format!("export failed: {report_error}"),
                    11.0,
                    t.destructive,
                    false,
                    false,
                    false,
                );
            }

            if sections_visible {
                // `flex flex-col gap-4`.
                ui.column().w_fill().gap(16.0).children(|ui| {
                    // Filter bar — `flex flex-col gap-1.5`.
                    ui.column().w_fill().gap(6.0).children(|ui| {
                        filter_bar(ui, &props.filters, &kinds, live, cx);
                    });
                    registry_view(
                        ui,
                        &props.registry,
                        filters_active(&props.filters),
                        can_register,
                        props.cap.as_ref(),
                        props.mutation_dialog.as_ref(),
                        cx,
                    );
                    search_view(
                        ui,
                        &props.search,
                        &props.search_filters,
                        props.cap.as_ref(),
                        props.mutation_dialog.as_ref(),
                        live,
                        cx,
                    );
                    verify_view(ui, &props.verify, live, cx);
                });
            }

            // Dialogs — siblings of `DialogPanel` in the Web tree;
            // `ui.dialog` chrome overlays regardless of position.
            if let Some(dialog) = &props.register_dialog {
                render_node(ui, &register_dialog_node(dialog, &kinds), cx, false);
            }
            if let Some(dialog) = &props.gc_dialog {
                render_node(ui, &gc_dialog_node(dialog), cx, false);
            }
        });
    });
}

/* ------------------------------ fixture -------------------------------- */

/// `ArtifactsSurfaceFixture` — the story entry point. Every data slot
/// is prop-driven; dialog/filter state arrives pre-seeded (the
/// fixture's local toggles are React state — not reproducible in the
/// evidence legs, so stories pin the state they need).
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, false, cx);
}

/// `ArtifactsSurface` live leg (#1818) — same props envelope as the
/// fixture, but the filter/search/verify controls are keyboard-
/// operable and emit `artifacts:*` / `click:*` events for
/// `SurfaceDataHost::artifacts_action`.
pub fn render_live(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, true, cx);
}

/// `ArtifactsGlyph` — lucide-class icon for fixture internals.
/// Approximations: `package-plus`→`Package`, `send-horizontal`→`Send`,
/// `shield-check`→`ShieldCheck`, `trash-2`→`Trash`, `copy`→`Copy`,
/// `eraser`→`Eraser`, `search`→`Search`, `refresh-cw`→`Refresh`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "package-plus" => IconName::Package,
        "eraser" => IconName::Eraser,
        "search" => IconName::Search,
        "send-horizontal" => IconName::Send,
        "shield-check" => IconName::ShieldCheck,
        "trash-2" => IconName::Trash,
        "copy" => IconName::Copy,
        "refresh-cw" => IconName::Refresh,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
