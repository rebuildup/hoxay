//! Docked right-panel surface store — port of
//! `src/shell/part07/rightPanelStore.ts` (issue #333 upstream, #806 here).
//!
//! Surfaces are docked tabs beside the workspace canvas — never modal —
//! so terminal input and scroll stay live while a surface is open.
//! Scope key is `${machine}\n${workspace_id}`: each workspace keeps its
//! own open surfaces, and the whole `byScope` map persists under the
//! same `herdr-t3:right-panel:v1` localStorage key shape so the file
//! stays interchangeable with the TS writer.
//!
//! `DockedSurface::Plugins` is the herdr-ui host's generic plugin
//! browser — it has no upstream surface kind (upstream's panel only
//! hosts the 15 `RightPanelSurface` kinds); it persists under a
//! `plugins` kind the TS reader would drop, which is harmless because
//! the GPUI host is the only writer of that entry.
//!
//! Host routing decisions (issue #806):
//! - `artifacts.rs` stays dialog-routed — its store/dialog were wired
//!   under #716, so the docked `Artifacts` tab body routes to
//!   `open_artifacts_dialog` like every other `PanelSurface` kind
//!   until #716 ports real docked bodies.
//! - Modal↔docked coexistence: upstream surfaces are never modal, but
//!   the GPUI host's dialog is the current rendering of each surface
//!   body. A docked tab shows a routing placeholder whose "Open"
//!   action launches the dialog; the panel and any open dialog are
//!   independent — closing one never closes the other.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::context_menu::PanelSurface;
use crate::icons::UiIcon;

/// The TS `localStorage` key (`rightPanelStore.ts` `STORAGE_KEY`).
pub const STORAGE_KEY: &str = "herdr-t3:right-panel:v1";
/// The TS `localStorage` key for the panel width
/// (`RightPanel.tsx` `WIDTH_STORAGE_KEY`).
pub const WIDTH_STORAGE_KEY: &str = "herdr-t3:right-panel-width";
/// `RightPanel.tsx` `DEFAULT_WIDTH`.
pub const DEFAULT_WIDTH: f32 = 540.0;
/// `RightPanel.tsx` `MIN_WIDTH` — floor for the stored and dragged
/// width (`readStoredWidth` clamps restores to it).
pub const MIN_WIDTH: f32 = 360.0;
/// `RightPanel.tsx` `MAX_WIDTH_FRACTION` — the panel never takes more
/// than 70% of the window.
pub const MAX_WIDTH_FRACTION: f32 = 0.7;
/// `RightPanel.tsx` `SIBLING_MIN_WIDTH` — the canvas keeps at least
/// this much room beside the panel.
pub const SIBLING_MIN_WIDTH: f32 = 360.0;
/// `RightPanel.tsx` `RIGHT_PANEL_NARROW_QUERY` — below this viewport
/// width the panel renders as a sheet instead of a docked column.
pub const NARROW_BREAKPOINT: f32 = 980.0;

/// `${machine}\n${workspace_id}` — the upstream scope key.
pub fn scope_key(machine: &str, workspace_id: &str) -> String {
    format!("{machine}\n{workspace_id}")
}

/// One docked tab. `Panel` carries the `RightPanelSurface` kinds the
/// WorkspaceHeader ⋯ menu already enumerates (`machines` has no GPUI
/// host and is not representable — same omission as `PanelSurface`).
#[derive(Debug, Clone, PartialEq)]
pub enum DockedSurface {
    /// The herdr-ui plugin browser (host-specific, no upstream kind).
    Plugins,
    /// An upstream `RightPanelSurface` kind.
    Panel(PanelSurface),
}

impl DockedSurface {
    /// The persisted `id` — upstream surface ids are stable strings
    /// (`git:<pane>`, bare kind names); plugins uses `"plugins"`.
    pub fn id(&self) -> String {
        match self {
            DockedSurface::Plugins => "plugins".to_string(),
            DockedSurface::Panel(s) => panel_surface_id(s),
        }
    }

    /// `SURFACE_TITLES` — the tab-strip label (git tabs append the
    /// pane title at render time upstream; the store keeps the base).
    pub fn title(&self) -> &'static str {
        match self {
            DockedSurface::Plugins => "Plugins",
            DockedSurface::Panel(s) => panel_surface_title(s),
        }
    }

    /// Leading tab glyph — `SURFACE_ICONS` upstream; Plugins is the
    /// GPUI-only plugin browser surface and uses the shared Puzzle
    /// glyph its menu/empty-state rows already carry.
    pub fn icon(&self) -> UiIcon {
        match self {
            DockedSurface::Plugins => UiIcon::Puzzle,
            DockedSurface::Panel(s) => s.icon(),
        }
    }

    /// The persisted `kind` string (`rightPanelStore.ts` `isSurface`).
    fn kind(&self) -> &'static str {
        match self {
            DockedSurface::Plugins => "plugins",
            DockedSurface::Panel(s) => panel_surface_kind(s),
        }
    }
}

fn panel_surface_kind(s: &PanelSurface) -> &'static str {
    match s {
        PanelSurface::Git { .. } => "git",
        PanelSurface::Projects => "projects",
        PanelSurface::Scripts => "scripts",
        PanelSurface::Checkpoints { .. } => "checkpoints",
        PanelSurface::Worktrees => "worktrees",
        PanelSurface::Automations => "automations",
        PanelSurface::Conversations => "conversations",
        PanelSurface::Usage => "usage",
        PanelSurface::Artifacts => "artifacts",
        PanelSurface::Handoffs => "handoffs",
        PanelSurface::Controls => "controls",
        PanelSurface::Textgen => "textgen",
        PanelSurface::Secrets => "secrets",
        PanelSurface::Mcp => "mcp",
    }
}

fn panel_surface_title(s: &PanelSurface) -> &'static str {
    match s {
        PanelSurface::Git { .. } => "Source Control",
        PanelSurface::Projects => "Projects",
        PanelSurface::Scripts => "Project Scripts",
        PanelSurface::Checkpoints { .. } => "Checkpoints",
        PanelSurface::Worktrees => "Worktrees",
        PanelSurface::Automations => "Automations",
        PanelSurface::Conversations => "Conversations",
        PanelSurface::Usage => "Usage",
        PanelSurface::Artifacts => "Artifacts",
        PanelSurface::Handoffs => "Handoffs",
        PanelSurface::Controls => "Controls",
        PanelSurface::Textgen => "Text Generation",
        PanelSurface::Secrets => "Secrets",
        PanelSurface::Mcp => "MCP",
    }
}

fn panel_surface_id(s: &PanelSurface) -> String {
    match s {
        PanelSurface::Git { pane_id } => format!("git:{}", pane_id.clone().unwrap_or_default()),
        PanelSurface::Checkpoints { .. } => "checkpoints".to_string(),
        other => panel_surface_kind(other).to_string(),
    }
}

/// `RightPanelScopeState` — one workspace's docked tabs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScopeState {
    pub is_open: bool,
    pub active_surface_id: Option<String>,
    pub surfaces: Vec<DockedSurface>,
}

/// `RightPanelStoreState` — `byScope` map. Empty scopes are deleted on
/// write like upstream `updateScope`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RightPanelStore {
    pub by_scope: HashMap<String, ScopeState>,
}

impl RightPanelStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `scopeState` — absent scopes resolve to the empty state.
    pub fn state(&self, scope: &str) -> ScopeState {
        self.by_scope.get(scope).cloned().unwrap_or_default()
    }

    /// `openSurface` — open (or activate) a surface; the panel becomes
    /// visible. Re-opening refreshes the payload in place without
    /// moving the tab.
    pub fn open_surface(&mut self, scope: &str, surface: DockedSurface) {
        let mut current = self.state(scope);
        let id = surface.id();
        if let Some(existing) = current.surfaces.iter_mut().find(|s| s.id() == id) {
            *existing = surface;
        } else {
            current.surfaces.push(surface);
        }
        current.is_open = true;
        current.active_surface_id = Some(id);
        self.commit(scope, current);
    }

    /// `toggleSurface` — an already-open surface closes; anything else
    /// opens.
    pub fn toggle_surface(&mut self, scope: &str, surface: DockedSurface) {
        if self
            .state(scope)
            .surfaces
            .iter()
            .any(|s| s.id() == surface.id())
        {
            self.close_surface(scope, &surface.id());
        } else {
            self.open_surface(scope, surface);
        }
    }

    /// `activateSurface` — also re-opens a hidden panel like upstream.
    pub fn activate_surface(&mut self, scope: &str, surface_id: &str) {
        let mut current = self.state(scope);
        if current.surfaces.iter().any(|s| s.id() == surface_id) {
            current.is_open = true;
            current.active_surface_id = Some(surface_id.to_string());
            self.commit(scope, current);
        }
    }

    /// `closeSurface` — the active tab falls to the same-index
    /// neighbour (`surfaces[min(index, len-1)]`).
    pub fn close_surface(&mut self, scope: &str, surface_id: &str) {
        let mut current = self.state(scope);
        let Some(index) = current.surfaces.iter().position(|s| s.id() == surface_id) else {
            return;
        };
        current.surfaces.remove(index);
        if current.active_surface_id.as_deref() == Some(surface_id) {
            current.active_surface_id = current
                .surfaces
                .get(index.min(current.surfaces.len().saturating_sub(1)))
                .map(|s| s.id());
        }
        self.commit(scope, current);
    }

    /// `closeOtherSurfaces` — keep only `surface_id` and activate it.
    pub fn close_other_surfaces(&mut self, scope: &str, surface_id: &str) {
        let mut current = self.state(scope);
        if current.surfaces.iter().any(|s| s.id() == surface_id) {
            current
                .surfaces
                .retain(|s| s.id() == surface_id);
            current.is_open = true;
            current.active_surface_id = Some(surface_id.to_string());
            self.commit(scope, current);
        }
    }

    /// `closeAllSurfaces` — back to the empty state (scope deleted).
    pub fn close_all_surfaces(&mut self, scope: &str) {
        self.by_scope.remove(scope);
    }

    /// `setPanelOpen` — hide without discarding tabs; an open panel
    /// with zero surfaces stays openable for the "Open a surface"
    /// empty state (issue #411 upstream).
    pub fn set_open(&mut self, scope: &str, open: bool) {
        let mut current = self.state(scope);
        if current.is_open != open {
            current.is_open = open;
            self.commit(scope, current);
        }
    }

    /// `moveSurface` — reorder with upstream clamping.
    pub fn move_surface(&mut self, scope: &str, surface_id: &str, to_index: usize) {
        let mut current = self.state(scope);
        let Some(from) = current.surfaces.iter().position(|s| s.id() == surface_id) else {
            return;
        };
        let clamped = to_index.min(current.surfaces.len().saturating_sub(1));
        if clamped == from {
            return;
        }
        let moved = current.surfaces.remove(from);
        current.surfaces.insert(clamped, moved);
        self.commit(scope, current);
    }

    /// `updateScope` — write back, deleting fully-empty scopes.
    fn commit(&mut self, scope: &str, next: ScopeState) {
        if !next.is_open && next.active_surface_id.is_none() && next.surfaces.is_empty() {
            self.by_scope.remove(scope);
        } else {
            self.by_scope.insert(scope.to_string(), next);
        }
    }

    /* --------------------- persistence (v1 key shape) ----------------- */

    /// Serialize to the `herdr-t3:right-panel:v1` document — the same
    /// `{scope: {isOpen, activeSurfaceId, surfaces:[{id,kind,paneId?}]}}`
    /// shape `persist()` writes to localStorage.
    pub fn to_json(&self) -> Value {
        let mut by_scope = Map::new();
        for (scope, state) in &self.by_scope {
            let mut surfaces = Vec::new();
            for s in &state.surfaces {
                let mut entry = Map::new();
                entry.insert("id".to_string(), Value::String(s.id()));
                entry.insert("kind".to_string(), Value::String(s.kind().to_string()));
                match s {
                    DockedSurface::Panel(PanelSurface::Git { pane_id }) => {
                        entry.insert(
                            "paneId".to_string(),
                            Value::String(pane_id.clone().unwrap_or_default()),
                        );
                    }
                    DockedSurface::Panel(PanelSurface::Checkpoints { pane_id }) => {
                        entry.insert(
                            "paneId".to_string(),
                            pane_id
                                .clone()
                                .map(Value::String)
                                .unwrap_or(Value::Null),
                        );
                    }
                    _ => {}
                }
                surfaces.push(Value::Object(entry));
            }
            let mut scope_json = Map::new();
            scope_json.insert("isOpen".to_string(), Value::Bool(state.is_open));
            scope_json.insert(
                "activeSurfaceId".to_string(),
                state
                    .active_surface_id
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            scope_json.insert("surfaces".to_string(), Value::Array(surfaces));
            by_scope.insert(scope.clone(), Value::Object(scope_json));
        }
        Value::Object(by_scope)
    }

    /// Tolerant load — the `readPersisted` port: non-object entries,
    /// non-array `surfaces` and entries failing `isSurface` are all
    /// dropped; an invalid `activeSurfaceId` falls back to the first
    /// surviving tab.
    pub fn from_json(value: &Value) -> Self {
        let Some(map) = value.as_object() else {
            return Self::new();
        };
        let mut by_scope = HashMap::new();
        for (scope, raw) in map {
            let Some(v) = raw.as_object() else { continue };
            let Some(surfaces_raw) = v.get("surfaces").and_then(Value::as_array) else {
                continue;
            };
            let surfaces: Vec<DockedSurface> = surfaces_raw
                .iter()
                .filter_map(surface_from_json)
                .collect();
            let ids: Vec<String> = surfaces.iter().map(DockedSurface::id).collect();
            let active = v
                .get("activeSurfaceId")
                .and_then(Value::as_str)
                .filter(|id| ids.iter().any(|known| known == id))
                .map(str::to_string)
                .or_else(|| ids.first().cloned());
            by_scope.insert(
                scope.clone(),
                ScopeState {
                    is_open: v.get("isOpen").and_then(Value::as_bool).unwrap_or(false),
                    active_surface_id: active,
                    surfaces,
                },
            );
        }
        Self { by_scope }
    }
}

/// `isSurface` + construction — unknown kinds and malformed payloads
/// return `None` (dropped like upstream's `filter`).
fn surface_from_json(value: &Value) -> Option<DockedSurface> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?;
    let kind = obj.get("kind")?.as_str()?;
    let pane_id = || {
        obj.get("paneId")
            .and_then(|v| v.as_str().map(str::to_string))
    };
    let surface = match kind {
        "plugins" if id == "plugins" => DockedSurface::Plugins,
        // `isSurface` requires `paneId` to be a string for git and
        // null-or-string for checkpoints — a missing key fails both
        // checks upstream, so the entry drops rather than half-loads.
        "git" if id.starts_with("git:") => {
            DockedSurface::Panel(PanelSurface::Git {
                pane_id: Some(pane_id()?),
            })
        }
        "checkpoints" if id == "checkpoints" => {
            let pv = obj.get("paneId")?;
            let pane_id = if pv.is_null() {
                None
            } else {
                Some(pv.as_str()?.to_string())
            };
            DockedSurface::Panel(PanelSurface::Checkpoints { pane_id })
        }
        "projects" if id == "projects" => DockedSurface::Panel(PanelSurface::Projects),
        "scripts" if id == "scripts" => DockedSurface::Panel(PanelSurface::Scripts),
        "worktrees" if id == "worktrees" => DockedSurface::Panel(PanelSurface::Worktrees),
        "automations" if id == "automations" => {
            DockedSurface::Panel(PanelSurface::Automations)
        }
        "conversations" if id == "conversations" => {
            DockedSurface::Panel(PanelSurface::Conversations)
        }
        "usage" if id == "usage" => DockedSurface::Panel(PanelSurface::Usage),
        "artifacts" if id == "artifacts" => DockedSurface::Panel(PanelSurface::Artifacts),
        "handoffs" if id == "handoffs" => DockedSurface::Panel(PanelSurface::Handoffs),
        "controls" if id == "controls" => DockedSurface::Panel(PanelSurface::Controls),
        "textgen" if id == "textgen" => DockedSurface::Panel(PanelSurface::Textgen),
        "secrets" if id == "secrets" => DockedSurface::Panel(PanelSurface::Secrets),
        "mcp" if id == "mcp" => DockedSurface::Panel(PanelSurface::Mcp),
        _ => return None,
    };
    Some(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> String {
        scope_key("local", "ws-1")
    }

    #[test]
    fn open_activate_close_lifecycle() {
        let mut store = RightPanelStore::new();
        let s = scope();
        store.open_surface(&s, DockedSurface::Plugins);
        store.open_surface(
            &s,
            DockedSurface::Panel(PanelSurface::Worktrees),
        );
        let state = store.state(&s);
        assert!(state.is_open);
        assert_eq!(state.surfaces.len(), 2);
        assert_eq!(state.active_surface_id.as_deref(), Some("worktrees"));

        // Re-open refreshes in place without moving the tab.
        store.open_surface(&s, DockedSurface::Plugins);
        let state = store.state(&s);
        assert_eq!(state.surfaces[0], DockedSurface::Plugins);
        assert_eq!(state.active_surface_id.as_deref(), Some("plugins"));

        // Close active → neighbour at same index.
        store.close_surface(&s, "plugins");
        let state = store.state(&s);
        assert_eq!(state.surfaces.len(), 1);
        assert_eq!(state.active_surface_id.as_deref(), Some("worktrees"));

        store.close_surface(&s, "worktrees");
        assert!(!store.by_scope.contains_key(&s) || store.state(&s).surfaces.is_empty());
    }

    #[test]
    fn close_others_keeps_only_target() {
        let mut store = RightPanelStore::new();
        let s = scope();
        store.open_surface(&s, DockedSurface::Plugins);
        store.open_surface(&s, DockedSurface::Panel(PanelSurface::Usage));
        store.open_surface(&s, DockedSurface::Panel(PanelSurface::Secrets));
        store.close_other_surfaces(&s, "usage");
        let state = store.state(&s);
        assert_eq!(state.surfaces.len(), 1);
        assert_eq!(state.active_surface_id.as_deref(), Some("usage"));
        assert!(state.is_open);
    }

    #[test]
    fn set_open_hides_without_discarding() {
        let mut store = RightPanelStore::new();
        let s = scope();
        store.open_surface(&s, DockedSurface::Plugins);
        store.set_open(&s, false);
        let state = store.state(&s);
        assert!(!state.is_open);
        assert_eq!(state.surfaces.len(), 1);
        // Scope is NOT deleted — tabs survive a hide.
        assert!(store.by_scope.contains_key(&s));
    }

    #[test]
    fn move_surface_clamps() {
        let mut store = RightPanelStore::new();
        let s = scope();
        for kind in [
            DockedSurface::Plugins,
            DockedSurface::Panel(PanelSurface::Usage),
            DockedSurface::Panel(PanelSurface::Secrets),
        ] {
            store.open_surface(&s, kind);
        }
        store.move_surface(&s, "secrets", 0);
        let state = store.state(&s);
        assert_eq!(state.surfaces[0].id(), "secrets");
        store.move_surface(&s, "secrets", 99);
        let state = store.state(&s);
        assert_eq!(state.surfaces.last().unwrap().id(), "secrets");
    }

    #[test]
    fn persistence_round_trip_matches_ts_shape() {
        let mut store = RightPanelStore::new();
        let s = scope_key("local", "ws-9");
        store.open_surface(
            &s,
            DockedSurface::Panel(PanelSurface::Git {
                pane_id: Some("p1".to_string()),
            }),
        );
        store.open_surface(
            &s,
            DockedSurface::Panel(PanelSurface::Checkpoints {
                pane_id: Some("p1".to_string()),
            }),
        );
        store.open_surface(&s, DockedSurface::Plugins);
        let json = store.to_json();
        let scope_json = &json[&s];
        assert_eq!(scope_json["isOpen"], Value::Bool(true));
        assert_eq!(scope_json["activeSurfaceId"], Value::String("plugins".into()));
        let surfaces = scope_json["surfaces"].as_array().unwrap();
        assert_eq!(surfaces[0]["id"], Value::String("git:p1".into()));
        assert_eq!(surfaces[0]["kind"], Value::String("git".into()));
        assert_eq!(surfaces[0]["paneId"], Value::String("p1".into()));
        assert_eq!(surfaces[2]["kind"], Value::String("plugins".into()));

        let back = RightPanelStore::from_json(&json);
        assert_eq!(back, store);
    }

    #[test]
    fn tolerant_load_drops_malformed_entries() {
        let json = serde_json::json!({
            "m\nw": {
                "isOpen": true,
                "activeSurfaceId": "ghost",
                "surfaces": [
                    {"id": "usage", "kind": "usage"},
                    {"id": "bogus", "kind": "bogus"},
                    {"id": "machines", "kind": "machines"},
                    {"id": "secrets"},
                    "junk",
                    {"id": "handoffs", "kind": "handoffs"}
                ]
            },
            "bad-scope": "not-an-object",
            "42": {"surfaces": []}
        });
        let store = RightPanelStore::from_json(&json);
        let state = store.state("m\nw");
        // Unknown kinds (incl. upstream `machines`, which has no GPUI
        // host) and malformed entries drop; activeSurfaceId "ghost"
        // falls back to the first survivor.
        let ids: Vec<String> = state.surfaces.iter().map(DockedSurface::id).collect();
        assert_eq!(ids, vec!["usage".to_string(), "handoffs".to_string()]);
        assert_eq!(state.active_surface_id.as_deref(), Some("usage"));
        assert!(state.is_open);
        assert!(!store.by_scope.contains_key("bad-scope"));
    }

    #[test]
    fn git_and_checkpoints_require_pane_id_key_upstream() {
        // `isSurface` upstream requires `paneId` present (string for
        // git, null|string for checkpoints) — entries missing the key
        // drop entirely.
        let json = serde_json::json!({
            "s": {
                "isOpen": true,
                "surfaces": [
                    {"id": "git:", "kind": "git"},
                    {"id": "git:p9", "kind": "git", "paneId": "p9"},
                    {"id": "checkpoints", "kind": "checkpoints"},
                    {"id": "checkpoints", "kind": "checkpoints", "paneId": null}
                ]
            }
        });
        let store = RightPanelStore::from_json(&json);
        let state = store.state("s");
        let ids: Vec<String> = state.surfaces.iter().map(DockedSurface::id).collect();
        assert_eq!(ids, vec!["git:p9".to_string(), "checkpoints".to_string()]);
    }
}
