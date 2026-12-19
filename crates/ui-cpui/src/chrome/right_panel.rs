//! Docked right-panel surface store — port of
//! `src/shell/panels/rightPanelStore.ts` (issue #333; CPUI leg for #1004,
//! parent #940).
//!
//! Surfaces are docked tabs beside the workspace canvas — never modal.
//! Scope key is `${machine}\n${workspace_id}`; each workspace keeps its
//! own open surfaces and the whole `byScope` map persists under the
//! same `herdr-t3:right-panel:v1` key shape via [`LocalStorage`], so the
//! persisted document stays interchangeable with the TS writer.
//!
//! DOM-only parts not ported (recorded diff): the panel-width
//! `localStorage` key and `RIGHT_PANEL_NARROW_QUERY` media query are
//! host-layout concerns that land with shell composition (#1006).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::local_storage::LocalStorage;

/// The TS `localStorage` key (`rightPanelStore.ts` `STORAGE_KEY`).
pub const STORAGE_KEY: &str = "herdr-t3:right-panel:v1";

/// `${machine}\n${workspace_id}` — the upstream scope key.
pub fn scope_key(machine: &str, workspace_id: &str) -> String {
    format!("{machine}\n{workspace_id}")
}

/// `RightPanelSurface` — the 16 docked surface kinds. Serde shape
/// matches the TS `{id, kind, paneId?}` records verbatim.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all_fields = "camelCase")]
pub enum RightPanelSurface {
    #[serde(rename = "git")]
    Git { id: String, pane_id: String },
    #[serde(rename = "agent-details")]
    AgentDetails { id: String, pane_id: String },
    #[serde(rename = "projects")]
    Projects { id: String },
    #[serde(rename = "scripts")]
    Scripts { id: String },
    #[serde(rename = "checkpoints")]
    Checkpoints {
        id: String,
        #[serde(default)]
        pane_id: Option<String>,
    },
    #[serde(rename = "worktrees")]
    Worktrees { id: String },
    #[serde(rename = "automations")]
    Automations { id: String },
    #[serde(rename = "conversations")]
    Conversations { id: String },
    #[serde(rename = "usage")]
    Usage { id: String },
    #[serde(rename = "artifacts")]
    Artifacts { id: String },
    #[serde(rename = "handoffs")]
    Handoffs { id: String },
    #[serde(rename = "sessions")]
    Sessions { id: String },
    #[serde(rename = "controls")]
    Controls { id: String },
    #[serde(rename = "textgen")]
    Textgen { id: String },
    #[serde(rename = "secrets")]
    Secrets { id: String },
    #[serde(rename = "machines")]
    Machines { id: String },
    #[serde(rename = "mcp")]
    Mcp { id: String },
}

impl RightPanelSurface {
    /// The persisted `id` — upstream surface ids are stable strings.
    pub fn id(&self) -> &str {
        match self {
            RightPanelSurface::Git { id, .. } | RightPanelSurface::AgentDetails { id, .. } => id,
            RightPanelSurface::Projects { id }
            | RightPanelSurface::Scripts { id }
            | RightPanelSurface::Checkpoints { id, .. }
            | RightPanelSurface::Worktrees { id }
            | RightPanelSurface::Automations { id }
            | RightPanelSurface::Conversations { id }
            | RightPanelSurface::Usage { id }
            | RightPanelSurface::Artifacts { id }
            | RightPanelSurface::Handoffs { id }
            | RightPanelSurface::Sessions { id }
            | RightPanelSurface::Controls { id }
            | RightPanelSurface::Textgen { id }
            | RightPanelSurface::Secrets { id }
            | RightPanelSurface::Machines { id }
            | RightPanelSurface::Mcp { id } => id,
        }
    }

    /// The surface kind word — matches the TS `surface.kind` and the
    /// persisted `kind` tag.
    pub fn kind(&self) -> &'static str {
        match self {
            RightPanelSurface::Git { .. } => "git",
            RightPanelSurface::AgentDetails { .. } => "agent-details",
            RightPanelSurface::Projects { .. } => "projects",
            RightPanelSurface::Scripts { .. } => "scripts",
            RightPanelSurface::Checkpoints { .. } => "checkpoints",
            RightPanelSurface::Worktrees { .. } => "worktrees",
            RightPanelSurface::Automations { .. } => "automations",
            RightPanelSurface::Conversations { .. } => "conversations",
            RightPanelSurface::Usage { .. } => "usage",
            RightPanelSurface::Artifacts { .. } => "artifacts",
            RightPanelSurface::Handoffs { .. } => "handoffs",
            RightPanelSurface::Sessions { .. } => "sessions",
            RightPanelSurface::Controls { .. } => "controls",
            RightPanelSurface::Textgen { .. } => "textgen",
            RightPanelSurface::Secrets { .. } => "secrets",
            RightPanelSurface::Machines { .. } => "machines",
            RightPanelSurface::Mcp { .. } => "mcp",
        }
    }

    /// `SURFACE_TITLES` in `RightPanel.tsx` — the tab label.
    pub fn title(&self) -> &'static str {
        match self.kind() {
            "git" => "Source Control",
            "agent-details" => "Agent details",
            "projects" => "Projects",
            "scripts" => "Project Scripts",
            "checkpoints" => "Checkpoints",
            "worktrees" => "Worktrees",
            "automations" => "Automations",
            "conversations" => "Conversations",
            "usage" => "Usage",
            "artifacts" => "Artifacts",
            "handoffs" => "Handoffs",
            "sessions" => "Sessions",
            "controls" => "Controls",
            "textgen" => "Text Generation",
            "secrets" => "Secrets",
            "machines" => "Machines",
            "mcp" => "MCP",
            _ => "Panel",
        }
    }

    /// The pane this surface is scoped to (`git`, `agent-details`,
    /// pane-bound `checkpoints`) — `None` for workspace surfaces.
    pub fn pane_id(&self) -> Option<&str> {
        match self {
            RightPanelSurface::Git { pane_id, .. }
            | RightPanelSurface::AgentDetails { pane_id, .. } => Some(pane_id),
            RightPanelSurface::Checkpoints { pane_id, .. } => pane_id.as_deref(),
            _ => None,
        }
    }

    /// `gitSurface` in `RightPanel.tsx` — `git:{paneId}` scoped to the
    /// focused pane's repo.
    pub fn git(pane_id: &str) -> RightPanelSurface {
        RightPanelSurface::Git {
            id: format!("git:{pane_id}"),
            pane_id: pane_id.to_string(),
        }
    }

    /// `agentDetailsSurface` in `RightPanel.tsx` — one tab per pane.
    pub fn agent_details(pane_id: &str) -> RightPanelSurface {
        RightPanelSurface::AgentDetails {
            id: format!("agent-details:{pane_id}"),
            pane_id: pane_id.to_string(),
        }
    }

    /// `checkpointsSurface` in `RightPanel.tsx` — carries the focused
    /// pane id (its create form defaults to "Focused pane").
    pub fn checkpoints(pane_id: Option<&str>) -> RightPanelSurface {
        RightPanelSurface::Checkpoints {
            id: "checkpoints".into(),
            pane_id: pane_id.map(str::to_string),
        }
    }

    /// The canonical openable surface for a kind that needs no
    /// per-instance data (the `id == kind` persisted shapes). `git`,
    /// `agent-details` and pane-scoped `checkpoints` are excluded —
    /// they need a pane id the palette does not carry yet.
    pub fn for_kind(kind: &str) -> Option<RightPanelSurface> {
        Some(match kind {
            "projects" => RightPanelSurface::Projects { id: "projects".into() },
            "scripts" => RightPanelSurface::Scripts { id: "scripts".into() },
            "worktrees" => RightPanelSurface::Worktrees { id: "worktrees".into() },
            "automations" => RightPanelSurface::Automations { id: "automations".into() },
            "conversations" => RightPanelSurface::Conversations { id: "conversations".into() },
            "usage" => RightPanelSurface::Usage { id: "usage".into() },
            "artifacts" => RightPanelSurface::Artifacts { id: "artifacts".into() },
            "handoffs" => RightPanelSurface::Handoffs { id: "handoffs".into() },
            "sessions" => RightPanelSurface::Sessions { id: "sessions".into() },
            "controls" => RightPanelSurface::Controls { id: "controls".into() },
            "textgen" => RightPanelSurface::Textgen { id: "textgen".into() },
            "secrets" => RightPanelSurface::Secrets { id: "secrets".into() },
            "machines" => RightPanelSurface::Machines { id: "machines".into() },
            "mcp" => RightPanelSurface::Mcp { id: "mcp".into() },
            "checkpoints" => RightPanelSurface::Checkpoints { id: "checkpoints".into(), pane_id: None },
            _ => return None,
        })
    }

    /// Every palette-openable kind, in `SURFACE_TITLES` order minus
    /// `git` (pane-scoped).
    pub fn openable_kinds() -> &'static [&'static str] {
        &[
            "projects", "scripts", "checkpoints", "worktrees", "automations",
            "conversations", "usage", "artifacts", "handoffs", "sessions",
            "controls", "textgen", "secrets", "machines", "mcp",
        ]
    }
}

/// `isSurface` — the TS persisted-shape guard.
fn is_surface(value: &Value) -> Option<RightPanelSurface> {
    let obj = value.as_object()?;
    let id = obj.get("id")?.as_str()?;
    let kind = obj.get("kind")?.as_str()?;
    let pane_id = obj.get("paneId");
    let pane_id_str = pane_id.and_then(Value::as_str);
    let pane_id_null = pane_id.map(Value::is_null).unwrap_or(false);
    let valid = match kind {
        "git" => id.starts_with("git:") && pane_id_str.is_some(),
        "agent-details" => id.starts_with("agent-details:") && pane_id_str.is_some(),
        "checkpoints" => id == "checkpoints" && (pane_id_null || pane_id_str.is_some()),
        "projects" | "scripts" | "worktrees" | "automations" | "conversations" | "usage"
        | "artifacts" | "handoffs" | "sessions" | "controls" | "textgen" | "secrets"
        | "machines" | "mcp" => id == kind,
        _ => false,
    };
    if !valid {
        return None;
    }
    serde_json::from_value(value.clone()).ok()
}

/// `RightPanelScopeState`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PanelScopeState {
    pub is_open: bool,
    pub active_surface_id: Option<String>,
    pub surfaces: Vec<RightPanelSurface>,
}

/// `RightPanelStoreState` — the whole `byScope` map.
#[derive(Debug, Default)]
pub struct RightPanelStore {
    by_scope: HashMap<String, PanelScopeState>,
    storage: LocalStorage,
}

impl RightPanelStore {
    /// `readPersisted` + store init — loads `byScope` from storage,
    /// applying the same per-scope validation the TS reader does.
    pub fn load(storage: LocalStorage) -> Self {
        let mut by_scope = HashMap::new();
        if let Some(Value::Object(raw)) = storage.get_json(STORAGE_KEY) {
            for (scope, value) in raw {
                let Some(v) = value.as_object() else { continue };
                let Some(surfaces_v) = v.get("surfaces").and_then(Value::as_array) else {
                    continue;
                };
                let surfaces: Vec<RightPanelSurface> =
                    surfaces_v.iter().filter_map(is_surface).collect();
                let ids: std::collections::HashSet<String> =
                    surfaces.iter().map(|s| s.id().to_string()).collect();
                let active = v
                    .get("activeSurfaceId")
                    .and_then(Value::as_str)
                    .filter(|a| ids.contains(*a))
                    .map(str::to_string)
                    .or_else(|| surfaces.first().map(|s| s.id().to_string()));
                by_scope.insert(
                    scope,
                    PanelScopeState {
                        is_open: v.get("isOpen").and_then(Value::as_bool).unwrap_or(false),
                        active_surface_id: active,
                        surfaces,
                    },
                );
            }
        }
        RightPanelStore { by_scope, storage }
    }

    /// Shared UI-state storage — shell regions (sidebar width/open,
    /// panel width) persist through the same `LocalStorage` instance so
    /// writers never clobber each other's keys (issue #1015).
    pub fn storage_mut(&mut self) -> &mut LocalStorage {
        &mut self.storage
    }

    /// Read side of the shared UI-state storage — per-frame consumers
    /// (e.g. the toast stack position, issue #954) observe writes from
    /// any owner of this instance without a subscription.
    pub fn storage(&self) -> &LocalStorage {
        &self.storage
    }

    /// In-memory store for tests.
    pub fn in_memory() -> Self {
        Self::load(LocalStorage::in_memory())
    }

    fn scope_state(&self, scope: &str) -> PanelScopeState {
        self.by_scope
            .get(scope)
            .cloned()
            .unwrap_or_default()
    }

    /// `getPanelState`.
    pub fn get(&self, scope: &str) -> PanelScopeState {
        self.scope_state(scope)
    }

    fn persist(&mut self) {
        let by_scope_json: serde_json::Map<String, Value> = self
            .by_scope
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    serde_json::json!({
                        "isOpen": v.is_open,
                        "activeSurfaceId": v.active_surface_id,
                        "surfaces": v.surfaces,
                    }),
                )
            })
            .collect();
        self.storage
            .set_json(STORAGE_KEY, Value::Object(by_scope_json));
    }

    fn update_scope(
        &mut self,
        scope: &str,
        updater: impl FnOnce(PanelScopeState) -> PanelScopeState,
    ) {
        let current = self.scope_state(scope);
        let next = updater(current.clone());
        if next == current {
            return;
        }
        if !next.is_open
            && next.active_surface_id.is_none()
            && next.surfaces.is_empty()
        {
            self.by_scope.remove(scope);
        } else {
            self.by_scope.insert(scope.to_string(), next);
        }
        self.persist();
    }

    /// `openSurface` — open (or activate) a surface; re-opening
    /// refreshes the payload in place without moving the tab.
    pub fn open_surface(&mut self, scope: &str, surface: RightPanelSurface) {
        self.update_scope(scope, |mut current| {
            let exists = current.surfaces.iter().any(|s| s.id() == surface.id());
            if exists {
                for s in current.surfaces.iter_mut() {
                    if s.id() == surface.id() {
                        *s = surface.clone();
                    }
                }
            } else {
                current.surfaces.push(surface.clone());
            }
            current.is_open = true;
            current.active_surface_id = Some(surface.id().to_string());
            current
        });
    }

    /// `toggleSurface` — an already-open surface closes; anything else
    /// opens.
    pub fn toggle_surface(&mut self, scope: &str, surface: RightPanelSurface) {
        if self
            .scope_state(scope)
            .surfaces
            .iter()
            .any(|s| s.id() == surface.id())
        {
            self.close_surface(scope, surface.id());
        } else {
            self.open_surface(scope, surface);
        }
    }

    /// `activateSurface`.
    pub fn activate_surface(&mut self, scope: &str, surface_id: &str) {
        self.update_scope(scope, |mut current| {
            if current.surfaces.iter().any(|s| s.id() == surface_id) {
                current.is_open = true;
                current.active_surface_id = Some(surface_id.to_string());
            }
            current
        });
    }

    /// `closeSurface` — activates the neighbor at the removed index.
    pub fn close_surface(&mut self, scope: &str, surface_id: &str) {
        self.update_scope(scope, |mut current| {
            let Some(index) = current.surfaces.iter().position(|s| s.id() == surface_id)
            else {
                return current;
            };
            current.surfaces.remove(index);
            if current.active_surface_id.as_deref() == Some(surface_id) {
                let next = current
                    .surfaces
                    .get(index.min(current.surfaces.len().saturating_sub(1)))
                    .map(|s| s.id().to_string());
                current.active_surface_id = if current.surfaces.is_empty() {
                    None
                } else {
                    next
                };
            }
            current
        });
    }

    /// `closeOtherSurfaces`.
    pub fn close_other_surfaces(&mut self, scope: &str, surface_id: &str) {
        self.update_scope(scope, |mut current| {
            if current.surfaces.iter().any(|s| s.id() == surface_id) {
                current
                    .surfaces
                    .retain(|s| s.id() == surface_id);
                current.is_open = true;
                current.active_surface_id = Some(surface_id.to_string());
            }
            current
        });
    }

    /// `closeAllSurfaces`.
    pub fn close_all_surfaces(&mut self, scope: &str) {
        self.update_scope(scope, |_| PanelScopeState::default());
    }

    /// `setPanelOpen` — hide without discarding surfaces.
    pub fn set_panel_open(&mut self, scope: &str, open: bool) {
        self.update_scope(scope, |mut current| {
            if current.is_open != open {
                current.is_open = open;
            }
            current
        });
    }

    /// `moveSurface` — T3 `moveSurface` semantics (clamped).
    pub fn move_surface(&mut self, scope: &str, surface_id: &str, to_index: usize) {
        self.update_scope(scope, |mut current| {
            let Some(from) = current.surfaces.iter().position(|s| s.id() == surface_id)
            else {
                return current;
            };
            let clamped = to_index.min(current.surfaces.len().saturating_sub(1));
            if clamped == from {
                return current;
            }
            let moved = current.surfaces.remove(from);
            current.surfaces.insert(clamped, moved);
            current
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git() -> RightPanelSurface {
        RightPanelSurface::Git {
            id: "git:p1".into(),
            pane_id: "p1".into(),
        }
    }

    #[test]
    fn open_activate_close_lifecycle() {
        let mut s = RightPanelStore::in_memory();
        let scope = scope_key("m", "w1");
        assert_eq!(s.get(&scope), PanelScopeState::default());
        s.open_surface(&scope, git());
        let st = s.get(&scope);
        assert!(st.is_open);
        assert_eq!(st.active_surface_id.as_deref(), Some("git:p1"));
        assert_eq!(st.surfaces.len(), 1);
        // Re-open refreshes in place, doesn't duplicate.
        s.open_surface(
            &scope,
            RightPanelSurface::Git {
                id: "git:p1".into(),
                pane_id: "p2".into(),
            },
        );
        assert_eq!(s.get(&scope).surfaces.len(), 1);
        s.close_surface(&scope, "git:p1");
        let st = s.get(&scope);
        assert!(st.surfaces.is_empty());
        assert_eq!(st.active_surface_id, None);
        // TS closeSurface keeps isOpen — the scope entry survives with
        // an empty surface list until setPanelOpen(false)/closeAll.
        assert!(s.by_scope.contains_key(&scope));
    }

    #[test]
    fn close_surface_activates_neighbor() {
        let mut s = RightPanelStore::in_memory();
        let scope = scope_key("m", "w");
        s.open_surface(&scope, git());
        s.open_surface(
            &scope,
            RightPanelSurface::Usage {
                id: "usage".into(),
            },
        );
        s.open_surface(
            &scope,
            RightPanelSurface::Secrets {
                id: "secrets".into(),
            },
        );
        s.activate_surface(&scope, "usage");
        s.close_surface(&scope, "usage");
        let st = s.get(&scope);
        // Removed index 1 → neighbor at min(1, len-1)=1 → "secrets".
        assert_eq!(st.active_surface_id.as_deref(), Some("secrets"));
    }

    #[test]
    fn toggle_and_move() {
        let mut s = RightPanelStore::in_memory();
        let scope = scope_key("m", "w");
        s.toggle_surface(
            &scope,
            RightPanelSurface::Usage {
                id: "usage".into(),
            },
        );
        assert_eq!(s.get(&scope).surfaces.len(), 1);
        s.toggle_surface(
            &scope,
            RightPanelSurface::Usage {
                id: "usage".into(),
            },
        );
        assert!(s.get(&scope).surfaces.is_empty());
        s.open_surface(
            &scope,
            RightPanelSurface::Usage {
                id: "usage".into(),
            },
        );
        s.open_surface(
            &scope,
            RightPanelSurface::Secrets {
                id: "secrets".into(),
            },
        );
        s.move_surface(&scope, "secrets", 0);
        assert_eq!(s.get(&scope).surfaces[0].id(), "secrets");
    }

    #[test]
    fn persistence_roundtrip_validates_shapes() {
        let mut storage = LocalStorage::in_memory();
        // Seed a persisted doc with one valid + one invalid scope.
        storage.set_json(
            STORAGE_KEY,
            serde_json::json!({
                "m\nw1": {
                    "isOpen": true,
                    "activeSurfaceId": "usage",
                    "surfaces": [
                        {"id": "usage", "kind": "usage"},
                        {"id": "bogus", "kind": "nope"},
                        {"id": "git:p9", "kind": "git", "paneId": "p9"}
                    ]
                },
                "bad": {"isOpen": true}
            }),
        );
        let s = RightPanelStore::load(storage);
        let st = s.get("m\nw1");
        assert!(st.is_open);
        assert_eq!(st.surfaces.len(), 2); // bogus dropped by isSurface
        assert_eq!(st.active_surface_id.as_deref(), Some("usage"));
        assert_eq!(s.get("bad").surfaces.len(), 0);
    }
}
