//! Context card open state — port of `src/shell/part04/contextCardStore.ts`
//! (issue #390; CPUI leg for #1004, parent #940).
//!
//! The card is a floating surface over the workspace canvas; each
//! `${machine}\n${workspace_id}` scope keeps its own open flag,
//! persisted under the same `herdr-t3:context-card:v1` key shape via
//! [`LocalStorage`] (only `true` entries persist, matching the TS
//! `openByScope` writer).
//!
//! Not ported (recorded diff): `anchors` — the trigger-element registry
//! is a DOM concept; the CPUI popover anchor is a rect the host
//! supplies at composition time (#1006).

use std::collections::HashMap;

use serde_json::Value;

use crate::local_storage::LocalStorage;

/// The TS `localStorage` key (`contextCardStore.ts` `STORAGE_KEY`).
pub const STORAGE_KEY: &str = "herdr-t3:context-card:v1";

/// `ContextCardStoreState.openByScope` — scope → open flag.
#[derive(Debug, Default)]
pub struct ContextCardStore {
    open_by_scope: HashMap<String, bool>,
    storage: LocalStorage,
}

/// `ContextCardSnapshot` — the per-scope read the TS
/// `useContextCardState` returns (anchor omitted, see module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextCardSnapshot {
    pub open: bool,
}

impl ContextCardStore {
    /// Store init — `readPersisted` keeps only `true` entries.
    pub fn load(storage: LocalStorage) -> Self {
        let mut open_by_scope = HashMap::new();
        if let Some(Value::Object(raw)) = storage.get_json(STORAGE_KEY) {
            for (scope, value) in raw {
                if value.as_bool() == Some(true) {
                    open_by_scope.insert(scope, true);
                }
            }
        }
        ContextCardStore {
            open_by_scope,
            storage,
        }
    }

    /// In-memory store for tests.
    pub fn in_memory() -> Self {
        Self::load(LocalStorage::in_memory())
    }

    fn persist(&mut self) {
        let map: serde_json::Map<String, Value> = self
            .open_by_scope
            .iter()
            .filter(|(_, open)| **open)
            .map(|(k, _)| (k.clone(), Value::Bool(true)))
            .collect();
        self.storage.set_json(STORAGE_KEY, Value::Object(map));
    }

    /// `setContextCardOpen`.
    pub fn set_open(&mut self, scope: &str, open: bool) {
        if (self.open_by_scope.get(scope).copied().unwrap_or(false)) == open {
            return;
        }
        if open {
            self.open_by_scope.insert(scope.to_string(), true);
        } else {
            self.open_by_scope.remove(scope);
        }
        self.persist();
    }

    /// `toggleContextCard`.
    pub fn toggle(&mut self, scope: &str) {
        let open = !self.open_by_scope.get(scope).copied().unwrap_or(false);
        self.set_open(scope, open);
    }

    /// `useContextCardState` read — stable per call (the TS snapshot
    /// cache exists for React; a plain value needs none).
    pub fn snapshot(&self, scope: &str) -> ContextCardSnapshot {
        ContextCardSnapshot {
            open: self.open_by_scope.get(scope).copied().unwrap_or(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_toggle_persist_only_true() {
        let mut s = ContextCardStore::in_memory();
        let scope = "m\nw1";
        assert!(!s.snapshot(scope).open);
        s.set_open(scope, true);
        assert!(s.snapshot(scope).open);
        s.set_open(scope, true); // no-op, no rewrite
        s.toggle(scope);
        assert!(!s.snapshot(scope).open);
        s.toggle(scope);
        assert!(s.snapshot(scope).open);
        // Persisted doc keeps only `true` entries.
        let stored = s.storage.get_json(STORAGE_KEY).unwrap();
        assert_eq!(stored, serde_json::json!({"m\nw1": true}));
    }

    #[test]
    fn load_drops_non_true() {
        let mut storage = LocalStorage::in_memory();
        storage.set_json(
            STORAGE_KEY,
            serde_json::json!({"a": true, "b": false, "c": "yes", "d": 1}),
        );
        let s = ContextCardStore::load(storage);
        assert!(s.snapshot("a").open);
        assert!(!s.snapshot("b").open);
        assert!(!s.snapshot("c").open);
        assert!(!s.snapshot("d").open);
    }
}
