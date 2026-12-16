//! Context card item visibility — port of `src/lib/detailsCardItems.ts`
//! (issue #390; CPUI leg for #1004).
//!
//! Item ids are persisted, so never rename one. Only choices that
//! differ from the default are stored, so a later default change
//! reaches everyone else (same rule as upstream).

use serde_json::Value;

use crate::local_storage::LocalStorage;

/// `DETAILS_CARD_ITEMS` — id/label/default tuples in canonical order.
pub const DETAILS_CARD_ITEMS: &[(&str, &str, bool)] = &[
    ("workspace", "Workspace", true),
    ("agents", "Agents", true),
    ("git", "Git and pull requests", true),
    ("scripts", "Project scripts", true),
    ("checkpoints", "Checkpoints", true),
    ("automations", "Automations", true),
    ("usage", "Usage", false),
];

/// `ITEMS_KEY`.
pub const ITEMS_KEY: &str = "herdr-t3:details-card:items";

/// `resolveDetailsCardVisibility` — defaults overlaid with the stored
/// per-item overrides; unknown ids and non-boolean values are dropped.
pub fn resolve_visibility(storage: &LocalStorage) -> Vec<(&'static str, bool)> {
    let overrides = storage.get_json(ITEMS_KEY);
    DETAILS_CARD_ITEMS
        .iter()
        .map(|(id, _, default)| {
            let visible = overrides
                .as_ref()
                .and_then(|v| v.get(*id))
                .and_then(Value::as_bool)
                .unwrap_or(*default);
            (*id, visible)
        })
        .collect()
}

/// `readOverrides` — stored overrides only, unknown ids dropped.
fn read_overrides(storage: &LocalStorage) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    if let Some(raw) = storage.get_json(ITEMS_KEY) {
        for (id, _, _) in DETAILS_CARD_ITEMS {
            if let Some(value) = raw.get(*id) {
                if value.is_boolean() {
                    out.insert((*id).to_string(), value.clone());
                }
            }
        }
    }
    out
}

/// `setDetailsCardItem` — stores only the diff from the default.
pub fn set_item(storage: &mut LocalStorage, item_id: &str, visible: bool) {
    let Some((id, _, default)) = DETAILS_CARD_ITEMS.iter().find(|(id, _, _)| *id == item_id)
    else {
        return;
    };
    let mut overrides = read_overrides(storage);
    if visible == *default {
        overrides.remove(*id);
    } else {
        overrides.insert((*id).to_string(), Value::Bool(visible));
    }
    storage.set_json(ITEMS_KEY, Value::Object(overrides));
}

/// `resetDetailsCardItems`.
pub fn reset_items(storage: &mut LocalStorage) {
    storage.set_json(ITEMS_KEY, Value::Object(serde_json::Map::new()));
}

/// `isDefaultDetailsCardVisibility`.
pub fn is_default_visibility(storage: &LocalStorage) -> bool {
    read_overrides(storage).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_canonical() {
        let storage = LocalStorage::in_memory();
        let vis = resolve_visibility(&storage);
        assert_eq!(vis.len(), 7);
        assert!(vis.iter().all(|(id, v)| *v || *id == "usage"));
        assert!(!vis.iter().find(|(id, _)| *id == "usage").unwrap().1);
        assert!(is_default_visibility(&storage));
    }

    #[test]
    fn overrides_store_only_diff() {
        let mut storage = LocalStorage::in_memory();
        // Flipping `usage` on stores one entry; flipping `workspace`
        // back to its default stores nothing extra.
        set_item(&mut storage, "usage", true);
        set_item(&mut storage, "workspace", true);
        let stored = storage.get_json(ITEMS_KEY).unwrap();
        assert_eq!(stored, serde_json::json!({"usage": true}));
        assert!(!is_default_visibility(&storage));
        let vis = resolve_visibility(&storage);
        assert!(vis.iter().find(|(id, _)| *id == "usage").unwrap().1);
        // Resetting returns to defaults and clears the diff.
        reset_items(&mut storage);
        assert!(is_default_visibility(&storage));
        assert!(!resolve_visibility(&storage)
            .iter()
            .find(|(id, _)| *id == "usage")
            .unwrap()
            .1);
    }

    #[test]
    fn unknown_ids_and_non_booleans_dropped() {
        let mut storage = LocalStorage::in_memory();
        storage.set_json(
            ITEMS_KEY,
            serde_json::json!({"bogus": true, "usage": "yes", "git": false}),
        );
        let vis = resolve_visibility(&storage);
        assert!(!vis.iter().find(|(id, _)| *id == "git").unwrap().1);
        assert!(vis.iter().all(|(id, _)| *id != "bogus"));
        // Rewriting an item keeps only valid known overrides.
        set_item(&mut storage, "usage", true);
        let stored = storage.get_json(ITEMS_KEY).unwrap();
        assert_eq!(stored, serde_json::json!({"git": false, "usage": true}));
    }
}
