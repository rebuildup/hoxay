//! Legacy localStorage persistence for the #173 user-side agent
//! organize state — port of `src/shell/part02/agentOrganizeStore.ts`
//! (CPUI leg for #1004, parent #940).
//!
//! ADR-0011 §8: `rebuildup.inbox` on the target host is the canonical
//! organize store; this module only reads the legacy map once per
//! machine for migration and removes migrated keys. It is never a
//! fallback — records for machines without the plugin stay dormant.
//!
//! Persisted under the same `herdr-t3:sidebar:agents:organize` key via
//! [`LocalStorage`], keeping the TS `{kind, seq, until?}` record shape.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::local_storage::LocalStorage;

/// The TS `localStorage` key (`agentOrganizeStore.ts` `STORAGE_KEY`).
pub const STORAGE_KEY: &str = "herdr-t3:sidebar:agents:organize";

/// `AgentOrganizeKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrganizeKind {
    Settled,
    Snoozed,
}

/// `AgentOrganizeRecord`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrganizeRecord {
    pub kind: OrganizeKind,
    pub seq: f64,
    /// Snooze deadline (ISO) projected from the plugin contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

/// `AgentOrganizeMap` — keyed by `machine\npane` (`agentOrganizeKey`).
pub type OrganizeMap = HashMap<String, OrganizeRecord>;

/// `agentOrganizeKey` in `agents.ts`.
pub fn organize_key(machine_id: &str, pane_id: &str) -> String {
    format!("{machine_id}\n{pane_id}")
}

fn read_organize(storage: &LocalStorage) -> OrganizeMap {
    let mut map = OrganizeMap::new();
    let Some(Value::Object(raw)) = storage.get_json(STORAGE_KEY) else {
        return map;
    };
    for (key, value) in raw {
        let Some(obj) = value.as_object() else { continue };
        let kind = match obj.get("kind").and_then(Value::as_str) {
            Some("settled") => OrganizeKind::Settled,
            Some("snoozed") => OrganizeKind::Snoozed,
            _ => continue,
        };
        let Some(seq) = obj.get("seq").and_then(Value::as_f64) else {
            continue;
        };
        if !seq.is_finite() {
            continue;
        }
        let until = obj
            .get("until")
            .and_then(Value::as_str)
            .map(str::to_string);
        map.insert(
            key,
            OrganizeRecord {
                kind,
                seq,
                until,
            },
        );
    }
    map
}

/// `readAgentOrganize`.
pub fn read_organize_map(storage: &LocalStorage) -> OrganizeMap {
    read_organize(storage)
}

fn write_organize(storage: &mut LocalStorage, map: &OrganizeMap) {
    let obj: serde_json::Map<String, Value> = map
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap_or(Value::Null)))
        .collect();
    storage.set_json(STORAGE_KEY, Value::Object(obj));
}

/// `legacyOrganizeFor` — records belonging to one machine.
pub fn legacy_organize_for(storage: &LocalStorage, machine_id: &str) -> OrganizeMap {
    let prefix = format!("{machine_id}\n");
    read_organize(storage)
        .into_iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .collect()
}

/// `clearLegacyOrganize` — drop every legacy key for `machineId`.
/// Only call once the machine's inbox capability is confirmed and
/// every addressable record has been migrated (ADR-0011 §8).
pub fn clear_legacy_organize(storage: &mut LocalStorage, machine_id: &str) {
    let prefix = format!("{machine_id}\n");
    let mut map = read_organize(storage);
    let before = map.len();
    map.retain(|k, _| !k.starts_with(&prefix));
    if map.len() != before {
        write_organize(storage, &map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_filters_invalid_records() {
        let mut storage = LocalStorage::in_memory();
        storage.set_json(
            STORAGE_KEY,
            serde_json::json!({
                "m\np1": {"kind": "settled", "seq": 3},
                "m\np2": {"kind": "snoozed", "seq": 1.5, "until": "2026-01-01T00:00:00Z"},
                "m\np3": {"kind": "bogus", "seq": 2},
                "m\np4": {"kind": "settled"},
                "m\np5": "nope"
            }),
        );
        let map = read_organize_map(&storage);
        assert_eq!(map.len(), 2);
        assert_eq!(map["m\np1"].kind, OrganizeKind::Settled);
        assert_eq!(map["m\np2"].until.as_deref(), Some("2026-01-01T00:00:00Z"));
    }

    #[test]
    fn legacy_for_and_clear_scoped_to_machine() {
        let mut storage = LocalStorage::in_memory();
        storage.set_json(
            STORAGE_KEY,
            serde_json::json!({
                "m1\np1": {"kind": "settled", "seq": 1},
                "m1\np2": {"kind": "snoozed", "seq": 2},
                "m2\np1": {"kind": "settled", "seq": 3}
            }),
        );
        let m1 = legacy_organize_for(&storage, "m1");
        assert_eq!(m1.len(), 2);
        clear_legacy_organize(&mut storage, "m1");
        let remaining = read_organize_map(&storage);
        assert_eq!(remaining.len(), 1);
        assert!(remaining.contains_key("m2\np1"));
    }
}
