//! Pane context card state (issue #808 — the #390 remainder port of
//! `src/shell/overlays/PaneContextCard.tsx`, `contextCardStore.ts`,
//! `useContextCardData.ts`, `sliceCache.ts`, `detailsCardItems.ts`
//! and `contextCardLayout.ts`).
//!
//! ## Ported semantics
//!
//! - `detailsCardItems.ts`: the seven card sections with their
//!   persisted per-item visibility overrides (only diffs from the
//!   default are stored; unknown ids/non-boolean values drop).
//! - `contextCardStore.ts`: per-scope open state — scope is
//!   `"{machine}\n{workspace_id}"` — persisted as a scope→true map.
//! - `contextCardLayout.ts`: 280px card, 12px gaps, ≥400px remaining
//!   width and ≥160px height guards, and the full → compact →
//!   essential density resolution.
//! - `sliceCache.ts`: per-(machine,key) TTL cache — 30s for ready
//!   slices, 10s for failures — with in-flight dedupe.
//! - `useContextCardData.ts`: the slice key shapes, the store-backed
//!   projections (automations/conversations/usage) and the
//!   section-visibility rules the render consumes.
//!
//! ## Presentation limits (documented in the ticket PR)
//!
//! - TS measures rendered content heights per density rung; GPUI has
//!   no measure-then-rerender pass, so `estimate_content_height`
//!   computes the same heights analytically — every card row is a
//!   fixed-height element, so the estimate is exact for the rows the
//!   Rust card renders.
//! - The popover fallback anchors at the same top-right slot as the
//!   inline card (the trigger sits at the canvas's top edge), the
//!   approximation `render_context_card` already documents.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::automations::AutomationsTask;
use crate::checkpoints::CheckpointEntry;
use crate::conversations::ConversationsSession;
use crate::git::{GitPrStatusResult, GitStatusState};
use crate::model::AgentRow;
use crate::project_scripts::{ProjectScript, ProjectSummary};

/* ------------------------- details card items ------------------------- */

/// `DETAILS_CARD_ITEMS` — ids are persisted; never rename one.
pub struct DetailsCardItem {
    pub id: &'static str,
    pub label: &'static str,
    pub default_visible: bool,
}

pub const DETAILS_CARD_ITEMS: [DetailsCardItem; 7] = [
    DetailsCardItem { id: "workspace", label: "Workspace", default_visible: true },
    DetailsCardItem { id: "agents", label: "Agents", default_visible: true },
    DetailsCardItem { id: "git", label: "Git and pull requests", default_visible: true },
    DetailsCardItem { id: "scripts", label: "Project scripts", default_visible: true },
    DetailsCardItem { id: "checkpoints", label: "Checkpoints", default_visible: true },
    DetailsCardItem { id: "automations", label: "Automations", default_visible: true },
    DetailsCardItem { id: "usage", label: "Usage", default_visible: false },
];

/// The TS `localStorage` key for the items overrides — persisted
/// inside `UiState`'s flat key→value document under the same name.
pub const ITEMS_STORAGE_KEY: &str = "herdr-t3:details-card:items";

/// The TS `localStorage` key for the per-scope open map
/// (`contextCardStore.ts`'s `STORAGE_KEY`).
pub const OPEN_STORAGE_KEY: &str = "herdr-t3:context-card:v1";

/// `WorkspaceContextCard`'s scope — `"{machine}\n{workspace_id}"`
/// with the workspace id empty when unresolved.
pub fn card_scope(machine: &str, workspace_id: Option<&str>) -> String {
    format!("{machine}\n{}", workspace_id.unwrap_or(""))
}

/// Resolved per-item visibility — `detailsCardItems.ts`'s
/// `DetailsCardVisibility`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailsCardVisibility {
    pub workspace: bool,
    pub agents: bool,
    pub git: bool,
    pub scripts: bool,
    pub checkpoints: bool,
    pub automations: bool,
    pub usage: bool,
}

impl DetailsCardVisibility {
    /// `resolveDetailsCardVisibility` — defaults plus stored boolean
    /// overrides for known ids; unknown ids and non-boolean values
    /// drop (`readOverrides`).
    pub fn resolve(overrides: &Map<String, Value>) -> Self {
        let get = |id: &str| {
            overrides.get(id).and_then(Value::as_bool)
        };
        let mut v = Self::default();
        for item in &DETAILS_CARD_ITEMS {
            if let Some(b) = get(item.id) {
                *v.field_mut(item.id) = b;
            }
        }
        v
    }

    fn field_mut(&mut self, id: &str) -> &mut bool {
        match id {
            "workspace" => &mut self.workspace,
            "agents" => &mut self.agents,
            "git" => &mut self.git,
            "scripts" => &mut self.scripts,
            "checkpoints" => &mut self.checkpoints,
            "automations" => &mut self.automations,
            "usage" => &mut self.usage,
            _ => &mut self.usage, // unreachable: ids come from ITEMS
        }
    }

    pub fn get(&self, id: &str) -> bool {
        match id {
            "workspace" => self.workspace,
            "agents" => self.agents,
            "git" => self.git,
            "scripts" => self.scripts,
            "checkpoints" => self.checkpoints,
            "automations" => self.automations,
            _ => self.usage,
        }
    }

    /// `isDefaultDetailsCardVisibility`.
    pub fn is_default(&self) -> bool {
        DETAILS_CARD_ITEMS.iter().all(|i| self.get(i.id) == i.default_visible)
    }
}

impl Default for DetailsCardVisibility {
    fn default() -> Self {
        Self {
            workspace: true,
            agents: true,
            git: true,
            scripts: true,
            checkpoints: true,
            automations: true,
            usage: false,
        }
    }
}

/// `setDetailsCardItem` — stores only the diff from the default;
/// mutates the persisted overrides map in place.
pub fn set_details_card_item(overrides: &mut Map<String, Value>, item_id: &str, visible: bool) {
    let item = DETAILS_CARD_ITEMS.iter().find(|i| i.id == item_id);
    let Some(item) = item else { return };
    if visible == item.default_visible {
        overrides.remove(item_id);
    } else {
        overrides.insert(item_id.to_string(), Value::Bool(visible));
    }
}

/// `resetDetailsCardItems`.
pub fn reset_details_card_items(overrides: &mut Map<String, Value>) {
    for item in &DETAILS_CARD_ITEMS {
        overrides.remove(item.id);
    }
}

/* --------------------------- card layout ------------------------------ */

pub const CONTEXT_CARD_GAP: f32 = 12.0;
pub const CONTEXT_CARD_WIDTH: f32 = 280.0;
/// `CONTEXT_CARD_MIN_REMAINING` — canvas width the card must leave.
pub const CONTEXT_CARD_MIN_REMAINING: f32 = 400.0;
/// `CONTEXT_CARD_MIN_HEIGHT` — below this the card is not worth it.
pub const CONTEXT_CARD_MIN_HEIGHT: f32 = 160.0;

/// `ContextCardDensity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextCardDensity {
    Full,
    Compact,
    Essential,
}

/// `resolveContextCardDensity` — the densest rung whose measured
/// content height fits; `0` content heights read as "fits".
pub fn resolve_density(height: f32, full: f32, compact: f32) -> ContextCardDensity {
    if full <= 0.0 || full <= height {
        ContextCardDensity::Full
    } else if compact <= 0.0 || compact <= height {
        ContextCardDensity::Compact
    } else {
        ContextCardDensity::Essential
    }
}

/// `resolveContextCardPlacement` result — container-relative px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardPlacement {
    pub right: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// `resolveContextCardPlacement` — `None` sends the card to the
/// popover fallback (the view renders the same top-right slot).
pub fn resolve_placement(
    container_width: f32,
    container_height: f32,
    right_inset: f32,
) -> Option<CardPlacement> {
    if container_width - CONTEXT_CARD_WIDTH - CONTEXT_CARD_GAP * 2.0
        < CONTEXT_CARD_MIN_REMAINING
    {
        return None;
    }
    let right = CONTEXT_CARD_GAP + right_inset;
    if container_width - right - CONTEXT_CARD_WIDTH < CONTEXT_CARD_GAP {
        return None;
    }
    let top = CONTEXT_CARD_GAP;
    let available = container_height - top - CONTEXT_CARD_GAP;
    if available < CONTEXT_CARD_MIN_HEIGHT {
        return None;
    }
    Some(CardPlacement {
        right,
        top,
        width: CONTEXT_CARD_WIDTH,
        height: available,
    })
}

/* ----------------------------- slice cache ---------------------------- */

/// `SLICE_CACHE_TTL` — 30s data / 10s failures (`sliceCache.ts`).
pub const SLICE_DATA_TTL_MS: u64 = 30_000;
pub const SLICE_ERROR_TTL_MS: u64 = 10_000;
/// `useGitStatus`'s own 15s TTL — git status is NOT a sliceCache
/// entry upstream; it keeps a separate entries map.
pub const GIT_STATUS_TTL_MS: u64 = 15_000;

/// `sliceCacheKey` — `"{machine}\n{key}"`.
pub fn slice_cache_key(machine: &str, key: &str) -> String {
    format!("{machine}\n{key}")
}

/// `SliceResult<T>` — `loading` is never stored.
#[derive(Debug, Clone, PartialEq)]
pub enum SliceResult<T> {
    Loading,
    Ready(T),
    Unavailable { detail: String },
}

/// The plugin-read payloads the card's fetch slices carry.
#[derive(Debug, Clone, PartialEq)]
pub enum CardSliceData {
    Pr(Box<GitPrStatusResult>),
    Projects(Vec<ProjectSummary>),
    Scripts(Vec<ProjectScript>),
    Checkpoints(Vec<CheckpointEntry>),
}

/// Which parser a `ContextCardSlice` result feeds — carried on the
/// request so the dispatch arm knows the document shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardSliceKind {
    Pr,
    Projects,
    Scripts,
    Checkpoints,
}

/// `useContextCardData`'s fetch slices plus the `useGitStatus`
/// entries map — TTL cache with in-flight dedupe. Keys are
/// `slice_cache_key(machine, key)`; git status uses the same key
/// space (`machine\n{pane_id}` is NOT used — git keys are
/// `machine\ngit:{pane_id}` to stay clear of the slice prefixes).
#[derive(Debug, Default)]
pub struct ContextCardStore {
    git: HashMap<String, (GitStatusState, u64)>,
    slices: HashMap<String, (SliceResult<CardSliceData>, u64)>,
    /// Cache keys with a request in flight — the TS `sliceInflight`
    /// plus the git entries' implicit dedupe.
    pending: HashSet<String>,
}

impl ContextCardStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `entries.get(key)?.state` for git — the raw state regardless
    /// of freshness (the TS hook returns the cached state and lets
    /// the effect decide to refetch).
    pub fn git_state(&self, key: &str) -> Option<&GitStatusState> {
        self.git.get(key).map(|(s, _)| s)
    }

    /// Fresh git status only — older than `GIT_STATUS_TTL_MS` reads
    /// as a miss like the TS `stale` check.
    pub fn git_fresh(&self, key: &str, now_ms: u64) -> Option<&GitStatusState> {
        let (state, at) = self.git.get(key)?;
        (now_ms.saturating_sub(*at) <= GIT_STATUS_TTL_MS).then_some(state)
    }

    /// `freshSlice` — fresh slice or `None`; `unavailable` entries
    /// expire on the shorter error TTL.
    pub fn slice_fresh(&self, key: &str, now_ms: u64) -> Option<&SliceResult<CardSliceData>> {
        let (slice, at) = self.slices.get(key)?;
        let ttl = match slice {
            SliceResult::Unavailable { .. } => SLICE_ERROR_TTL_MS,
            _ => SLICE_DATA_TTL_MS,
        };
        (now_ms.saturating_sub(*at) <= ttl).then_some(slice)
    }

    /// Any stored slice regardless of freshness (render fallback).
    pub fn slice(&self, key: &str) -> Option<&SliceResult<CardSliceData>> {
        self.slices.get(key).map(|(s, _)| s)
    }

    /// In-flight claim — `false` when a request for this key is
    /// already outstanding (the TS `sliceInflight` dedupe).
    pub fn begin(&mut self, key: &str) -> bool {
        self.pending.insert(key.to_string())
    }

    pub fn is_pending(&self, key: &str) -> bool {
        self.pending.contains(key)
    }

    /// Store a settled slice and release the in-flight slot.
    pub fn settle_slice(&mut self, key: &str, result: SliceResult<CardSliceData>, now_ms: u64) {
        self.pending.remove(key);
        self.slices.insert(key.to_string(), (result, now_ms));
    }

    /// Store a settled git status and release the in-flight slot.
    pub fn settle_git(&mut self, key: &str, state: GitStatusState, now_ms: u64) {
        self.pending.remove(key);
        self.git.insert(key.to_string(), (state, now_ms));
    }
}

/* --------------------- useContextCardData helpers --------------------- */

pub const SESSION_PREVIEW_COUNT: usize = 5;
pub const AGENT_PREVIEW_COUNT: usize = 6;
pub const SCRIPT_PREVIEW_COUNT: usize = 6;
pub const CHECKPOINT_PREVIEW_COUNT: i64 = 5;

/// `relatedAgents` — same workspace, not the card's pane. Works on
/// the `AgentRow` projection (it already carries the resolved
/// `workspace_id` fallback `collectAgentEntries` applies).
pub fn related_agents<'a>(
    agents: &'a [AgentRow],
    pane_id: &str,
    workspace_id: Option<&str>,
) -> Vec<&'a AgentRow> {
    let Some(ws) = workspace_id else { return Vec::new() };
    agents
        .iter()
        .filter(|a| a.workspace_id.as_deref() == Some(ws) && a.pane_id.as_deref() != Some(pane_id))
        .collect()
}

/// The `sessions` slice projection: live-bound to this pane OR same
/// cwd, sorted by `last_event_at` desc, capped at the preview count —
/// then `pastSessions` drops the rows still bound to this pane.
pub fn card_sessions<'a>(
    sessions: &'a [ConversationsSession],
    pane_id: &str,
    directory: Option<&str>,
) -> Vec<&'a ConversationsSession> {
    let mut matched: Vec<&ConversationsSession> = sessions
        .iter()
        .filter(|s| {
            s.live.as_ref().and_then(|l| l.pane_id.as_deref()) == Some(pane_id)
                || (directory.is_some() && s.cwd.as_deref() == directory)
        })
        .collect();
    matched.sort_by(|a, b| {
        b.last_event_at
            .as_deref()
            .unwrap_or("")
            .cmp(a.last_event_at.as_deref().unwrap_or(""))
    });
    matched.truncate(SESSION_PREVIEW_COUNT);
    matched
        .into_iter()
        .filter(|s| s.live.as_ref().and_then(|l| l.pane_id.as_deref()) != Some(pane_id))
        .collect()
}

/// The `automations` slice projection — tasks bound to this pane or
/// to `"workspace {id}"` surface.
pub fn card_automations<'a>(
    tasks: &'a [AutomationsTask],
    pane_id: &str,
    workspace_id: Option<&str>,
) -> Vec<&'a AutomationsTask> {
    let surface = workspace_id.map(|id| format!("workspace {id}"));
    tasks
        .iter()
        .filter(|t| {
            t.destination.pane_id.as_deref() == Some(pane_id)
                || (surface.is_some() && t.destination.surface.as_deref() == surface.as_deref())
        })
        .collect()
}

/// `usageHasContent` — any provider window or hub-account window.
pub fn usage_has_content(report: &crate::usage::UsageQuotaReport) -> bool {
    report.providers.iter().any(|p| !p.windows.is_empty())
        || report
            .hubs
            .iter()
            .any(|h| h.accounts.iter().any(|a| !a.windows.is_empty()))
}

/// `GitChangesRows` — the muted "N conflicted · N staged · …" line.
pub fn git_changes_text(changes: &crate::git::GitChangesInfo) -> String {
    let mut parts: Vec<String> = Vec::new();
    if changes.conflicted > 0.0 {
        parts.push(format!("{} conflicted", changes.conflicted as i64));
    }
    if changes.staged > 0.0 {
        parts.push(format!("{} staged", changes.staged as i64));
    }
    if changes.unstaged > 0.0 {
        parts.push(format!("{} unstaged", changes.unstaged as i64));
    }
    if changes.untracked > 0.0 {
        parts.push(format!("{} untracked", changes.untracked as i64));
    }
    if parts.is_empty() {
        "working tree clean".to_string()
    } else {
        parts.join(" · ")
    }
}

/// `formatRowTime` — `"Mon D, HH:MM"`-ish; the codebase's ISO-slice
/// convention stands in for `toLocaleString` (no datetime crate).
/// `None`/unparseable → `None` like the TS `Number.isNaN` guard.
pub fn format_row_time(iso: Option<&str>) -> Option<String> {
    let iso = iso?;
    let b = iso.as_bytes();
    // `YYYY-MM-DD[T ]HH:MM` minimum shape.
    if b.len() < 16
        || b[4] != b'-'
        || b[7] != b'-'
        || !(b[10] == b'T' || b[10] == b' ')
        || b[13] != b':'
    {
        return None;
    }
    // TS renders "Mon D, HH:MM" — approximate with the ISO date +
    // time slice the codebase already uses for row timestamps.
    Some(format!("{} {}", &iso[..10], &iso[11..16]))
}

/* ------------------------- density estimation ------------------------- */

/// Fixed row geometry of the card's rows (Tailwind `h-8` = 32px,
/// `TaskInfoRow` min-h-8 + py-1 ≈ 36px, section header min-h-8 +
/// mb-1 ≈ 36px, section padding pt-2 pb-2.5 ≈ 18px).
pub const ROW_HEIGHT: f32 = 32.0;
pub const TASK_ROW_HEIGHT: f32 = 36.0;
pub const SECTION_HEAD_HEIGHT: f32 = 36.0;
pub const SECTION_PAD_HEIGHT: f32 = 18.0;
/// The actions/footer block's fixed cost when it renders.
pub const ACTIONS_HEIGHT: f32 = 32.0 * 6.0 + SECTION_HEAD_HEIGHT + SECTION_PAD_HEIGHT;

/// Estimated rendered content height per density rung — the Rust
/// counterpart of TS's measured `offsetHeight` (see module docs for
/// why an estimate is exact here: every row is fixed-height).
/// `counts` are the *visible* row counts per section at each rung.
#[derive(Debug, Clone, Copy, Default)]
pub struct SectionCounts {
    pub workspace_rows: usize,
    pub agents_rows: usize,
    pub git_rows: usize,
    pub script_rows: usize,
    pub checkpoint_rows: usize,
    pub automation_rows: usize,
    pub usage_rows: usize,
}

fn section_height(headed: bool, rows: usize, row_h: f32) -> f32 {
    if rows == 0 && !headed {
        return 0.0;
    }
    let head = if headed { SECTION_HEAD_HEIGHT } else { 0.0 };
    SECTION_PAD_HEIGHT + head + rows as f32 * row_h
}

/// `(full, compact)` content heights in px for the resolved
/// visibility+density `allowed` matrix — callers pass the counts of
/// rows each section *would* render under `full`; the compact rung
/// drops the workspace/agents/automations sections (`allowed` in
/// `CardBody`).
pub fn estimate_content_heights(counts: &SectionCounts) -> (f32, f32) {
    let ws_agents_auto = |c: &SectionCounts| {
        section_height(false, c.workspace_rows, ROW_HEIGHT)
            + section_height(true, c.agents_rows, ROW_HEIGHT)
            + section_height(true, c.automation_rows, TASK_ROW_HEIGHT)
    };
    let shared = |c: &SectionCounts| {
        section_height(true, c.git_rows, ROW_HEIGHT)
            + section_height(true, c.script_rows, ROW_HEIGHT)
            + section_height(true, c.checkpoint_rows, ROW_HEIGHT)
            + section_height(true, c.usage_rows, ROW_HEIGHT)
    };
    // Actions + footer render in every rung.
    let tail = ACTIONS_HEIGHT + ROW_HEIGHT;
    (ws_agents_auto(counts) + shared(counts) + tail, shared(counts) + tail)
}

/* --------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn visibility_resolves_defaults_and_drops_unknown() {
        let v = DetailsCardVisibility::resolve(&Map::new());
        assert!(v.workspace && v.git && v.scripts);
        assert!(!v.usage);
        let mut m = Map::new();
        m.insert("usage".into(), json!(true));
        m.insert("bogus".into(), json!(true));
        m.insert("git".into(), json!("yes"));
        let v = DetailsCardVisibility::resolve(&m);
        assert!(v.usage);
        assert!(v.git); // non-boolean dropped → default true
    }

    #[test]
    fn set_item_stores_only_diffs() {
        let mut m = Map::new();
        set_details_card_item(&mut m, "usage", true);
        assert_eq!(m.get("usage"), Some(&json!(true)));
        // Back to default → override removed.
        set_details_card_item(&mut m, "usage", false);
        assert!(!m.contains_key("usage"));
        set_details_card_item(&mut m, "git", false);
        assert_eq!(m.get("git"), Some(&json!(false)));
        reset_details_card_items(&mut m);
        assert!(m.is_empty());
    }

    #[test]
    fn density_steps_down_and_back_up() {
        assert_eq!(resolve_density(800.0, 500.0, 300.0), ContextCardDensity::Full);
        assert_eq!(resolve_density(400.0, 500.0, 300.0), ContextCardDensity::Compact);
        assert_eq!(resolve_density(200.0, 500.0, 300.0), ContextCardDensity::Essential);
        // Zero measured content reads as fitting (TS `=== 0` guard).
        assert_eq!(resolve_density(10.0, 0.0, 0.0), ContextCardDensity::Full);
    }

    #[test]
    fn placement_guards_width_and_height() {
        let p = resolve_placement(1200.0, 800.0, 0.0).unwrap();
        assert_eq!(p.width, CONTEXT_CARD_WIDTH);
        assert_eq!(p.top, CONTEXT_CARD_GAP);
        // Too narrow → popover fallback.
        assert!(resolve_placement(700.0, 800.0, 0.0).is_none());
        // Too short → popover fallback (available = h - 24 < 160).
        assert!(resolve_placement(1200.0, 180.0, 0.0).is_none());
        // rightInset shifts the card but keeps it inside.
        let p = resolve_placement(1200.0, 800.0, 300.0).unwrap();
        assert_eq!(p.right, CONTEXT_CARD_GAP + 300.0);
    }

    #[test]
    fn slice_cache_ttl_and_dedupe() {
        let mut store = ContextCardStore::new();
        let key = slice_cache_key("local", "projects");
        assert!(store.slice_fresh(&key, 0).is_none());
        assert!(store.begin(&key));
        assert!(!store.begin(&key)); // in-flight dedupe
        store.settle_slice(&key, SliceResult::Ready(CardSliceData::Projects(vec![])), 1000);
        assert!(store.slice_fresh(&key, 1000).is_some());
        assert!(store.slice_fresh(&key, 1000 + SLICE_DATA_TTL_MS).is_some());
        assert!(store.slice_fresh(&key, 1000 + SLICE_DATA_TTL_MS + 1).is_none());
        // Unavailable expires on the shorter error TTL.
        store.settle_slice(
            &key,
            SliceResult::Unavailable { detail: "x".into() },
            5000,
        );
        assert!(store.slice_fresh(&key, 5000 + SLICE_ERROR_TTL_MS).is_some());
        assert!(store.slice_fresh(&key, 5000 + SLICE_ERROR_TTL_MS + 1).is_none());
    }

    #[test]
    fn git_status_has_own_ttl() {
        let mut store = ContextCardStore::new();
        let key = slice_cache_key("local", "git:w1:p1");
        store.settle_git(&key, GitStatusState::Loading, 0);
        assert!(store.git_fresh(&key, GIT_STATUS_TTL_MS).is_some());
        assert!(store.git_fresh(&key, GIT_STATUS_TTL_MS + 1).is_none());
        // Stale entries still return via git_state (TS entries.get).
        assert!(store.git_state(&key).is_some());
    }

    #[test]
    fn git_changes_text_matches_ts_parts() {
        use crate::git::GitChangesInfo;
        let c = GitChangesInfo { staged: 2.0, unstaged: 1.0, untracked: 3.0, conflicted: 1.0 };
        assert_eq!(git_changes_text(&c), "1 conflicted · 2 staged · 1 unstaged · 3 untracked");
        assert_eq!(
            git_changes_text(&GitChangesInfo::default()),
            "working tree clean"
        );
    }

    #[test]
    fn card_sessions_filters_sorts_and_drops_live() {
        use crate::conversations::{ConversationsLiveBinding, ConversationsSession};
        let s = |key: &str, pane: Option<&str>, cwd: Option<&str>, at: Option<&str>| {
            ConversationsSession {
                key: key.into(),
                provider: "p".into(),
                provider_status: None,
                session_id: key.into(),
                cwd: cwd.map(str::to_string),
                transcript_path: None,
                status: "ok".into(),
                error: None,
                identity: None,
                live: pane.map(|p| ConversationsLiveBinding {
                    pane_id: Some(p.into()),
                    ..Default::default()
                }),
                live_session: None,
                stale: false,
                stale_reason: None,
                event_count: None,
                turn_count: None,
                first_event_at: None,
                last_event_at: at.map(str::to_string),
                last_indexed_at: None,
                transcript_present: None,
                events_present: None,
            }
        };
        let sessions = vec![
            s("a", Some("w1:p1"), None, Some("2024-01-02T00:00")), // live on pane → dropped from past
            s("b", None, Some("/repo"), Some("2024-01-03T00:00")),  // cwd match, newer
            s("c", Some("w1:p2"), None, Some("2024-01-01T00:00")),  // other pane → excluded
        ];
        let out = card_sessions(&sessions, "w1:p1", Some("/repo"));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].key, "b");
    }

    #[test]
    fn format_row_time_validates_shape() {
        assert_eq!(
            format_row_time(Some("2024-03-05T14:30:00Z")).as_deref(),
            Some("2024-03-05 14:30")
        );
        assert_eq!(format_row_time(Some("not-a-date")), None);
        assert_eq!(format_row_time(None), None);
    }
}
