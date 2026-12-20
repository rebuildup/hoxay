//! Inbox organize state layer (issue #939 `inbox.organize`) — the
//! CPUI-side port of `src/shell/plugins/agent/inbox.ts` + `src/shell/agents/organize.ts`
//! (ADR-0011, issues #173/#219), mirroring the GPUI port in
//! `crates/herdr-ui/src/plugins/agent/inbox.rs` (issue #808).
//!
//! `rebuildup.inbox` on each target host owns settle/snooze/restore
//! state; this module discovers it through the bridge's plugin
//! boundary (`plugin_list` → `capability` → `list`/mutations),
//! projects `list` items into the `AgentOrganizeMap` shape
//! `state_projections::partition_agents` consumes, and runs the
//! one-time #173 persisted-organize migration per machine.
//!
//! Like the GPUI leg this module is pure state: bridge calls stay
//! with the host (#940 application wiring). The TS module-level
//! `states` map keyed by machine is [`InboxStore`]; the merged
//! cross-machine organize projection is
//! [`InboxStore::merged_organize`]. Differences from the TS:
//!
//! - `plugin_list`/`plugin_call` go through `herdr_bridge`'s
//!   synchronous `PluginService` (the GPUI view splits the chain into
//!   begin/apply steps for its frame-driven bridge; the same step
//!   API is kept here so either host shape can drive it).
//! - `pluginBoundaryReason` (src/shell/plugins/errors.ts) has no shared
//!   crate yet — the boundary table is ported locally as
//!   [`plugin_boundary_reason`], identical to herdr-ui's git.rs copy.
//! - The legacy localStorage map is supplied by the host as a JSON
//!   value ([`legacy_organize_for`] / the migration driver); ui-cpui
//!   has no storage of its own.

use std::collections::{HashMap, HashSet};

use herdr_bridge::plugins::PluginListEntry;
use serde_json::Value;
use state_projections::agent_organize_key;

pub const INBOX_PLUGIN_ID: &str = "rebuildup.inbox";
pub const INBOX_CONTRACT_PREFIX: &str = "herdr-plugins.inbox/";

/// Read commands the refresh chain requires (`capabilityOk`).
pub const REQUIRED_COMMANDS: &[&str] = &["list", "settle", "snooze", "restore"];

/// Plugin-sourced records are authoritative: the plugin already
/// resolved generation/expiry at read time, so the client seq guard
/// must never auto-return a row the plugin still reports as
/// organized (`PLUGIN_SEQ` in inbox.ts).
pub const PLUGIN_SEQ: f64 = 9_007_199_254_740_991.0;

/// Snapshot-push refresh throttle per machine — plugin data moves on
/// plugin/human timescales while every refresh spawns a plugin CLI on
/// the host (issue #422; the TS `SNAPSHOT_REFRESH_MIN_MS`).
pub const REFRESH_MIN_MS: u64 = 15_000;

/// The persisted legacy organize map's storage key — the TS
/// `agentOrganizeStore.ts` `STORAGE_KEY`, kept identical so the
/// host's persisted state stays interchangeable.
pub const LEGACY_ORGANIZE_KEY: &str = "herdr-t3:sidebar:agents:organize";

/* --------------------- plugin boundary classification ----------------- */

/// `PluginBoundaryReason` — the shared boundary-code → reason table
/// (issue #538; identical to `pluginErrors.ts` /
/// `herdr-ui/src/git.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginBoundaryReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
}

/// `pluginBoundaryReason` — `plugin_timeout`, `plugin_cancelled` and
/// `plugin_exec_failed`
/// map to `unreachable`: the plugin process could not be reached to
/// completion — never a plugin-reported domain failure. `plugin_error`
/// is deliberately absent: it is the plugin's own generic failure.
pub fn plugin_boundary_reason(code: &str) -> Option<PluginBoundaryReason> {
    Some(match code {
        "plugin_not_installed" => PluginBoundaryReason::NotInstalled,
        "plugin_disabled" => PluginBoundaryReason::Disabled,
        "plugin_incompatible" | "plugin_unsupported_command" | "plugin_bad_output" => {
            PluginBoundaryReason::Incompatible
        }
        "plugin_host_unreachable"
        | "plugin_timeout"
        | "plugin_cancelled"
        | "plugin_exec_failed"
        | "machine_unavailable"
        | "connect_failed"
        | "unreachable" => PluginBoundaryReason::Unreachable,
        _ => return None,
    })
}

/* --------------------------- organize records ------------------------- */

/// `AgentOrganizeKind` — which user shelf the record shelves into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOrganizeKind {
    Settled,
    Snoozed,
}

impl AgentOrganizeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentOrganizeKind::Settled => "settled",
            AgentOrganizeKind::Snoozed => "snoozed",
        }
    }
}

/// `AgentOrganizeRecord` — kind + the `state_change_seq` observed at
/// action time (a later seq advance auto-returns the row), plus the
/// plugin-reported snooze deadline when known.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentOrganizeRecord {
    pub kind: AgentOrganizeKind,
    pub seq: f64,
    pub until: Option<String>,
}

/// `AgentOrganizeMap` — `"{machine}\n{pane}"` → record.
pub type AgentOrganizeMap = HashMap<String, AgentOrganizeRecord>;

/* ------------------------- status classification ---------------------- */

/// Boundary-level unavailability (ADR-0011 §10) plus the plugin-side
/// `error` fallback — same ladder as `machines.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl InboxUnavailableReason {
    pub fn as_str(self) -> &'static str {
        match self {
            InboxUnavailableReason::NotInstalled => "not_installed",
            InboxUnavailableReason::Disabled => "disabled",
            InboxUnavailableReason::Incompatible => "incompatible",
            InboxUnavailableReason::Unreachable => "unreachable",
            InboxUnavailableReason::Error => "error",
        }
    }
}

/// `InboxMachineStatus` — the per-machine readiness verdict.
#[derive(Debug, Clone, PartialEq)]
pub enum InboxMachineStatus {
    Loading,
    Ready {
        contract: String,
        version: String,
        /// Non-fatal plugin warnings (e.g. metadata projection failures).
        warnings: Vec<String>,
    },
    Unavailable {
        reason: InboxUnavailableReason,
        detail: Option<String>,
    },
}

/// `InboxMachineState` — status + the organize projection
/// `partitionAgents` consumes (empty unless ready).
#[derive(Debug, Clone)]
pub struct InboxMachineState {
    pub status: InboxMachineStatus,
    pub organize: AgentOrganizeMap,
}

impl Default for InboxMachineState {
    fn default() -> Self {
        InboxMachineState {
            status: InboxMachineStatus::Loading,
            organize: AgentOrganizeMap::new(),
        }
    }
}

/// `classifyError` — boundary codes map to their reason; everything
/// else is `error` with the plugin's detail verbatim.
pub fn classify_inbox_error(code: Option<&str>, detail: &str) -> (InboxUnavailableReason, String) {
    match code.and_then(plugin_boundary_reason) {
        Some(PluginBoundaryReason::NotInstalled) => {
            (InboxUnavailableReason::NotInstalled, detail.to_string())
        }
        Some(PluginBoundaryReason::Disabled) => {
            (InboxUnavailableReason::Disabled, detail.to_string())
        }
        Some(PluginBoundaryReason::Incompatible) => {
            (InboxUnavailableReason::Incompatible, detail.to_string())
        }
        Some(PluginBoundaryReason::Unreachable) => {
            (InboxUnavailableReason::Unreachable, detail.to_string())
        }
        _ => (InboxUnavailableReason::Error, detail.to_string()),
    }
}

/* --------------------------- pure projections ------------------------- */

/// `capabilityOk` — the contract must carry the inbox prefix and every
/// required command; returns `(contract, version)` for the ready
/// status.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(INBOX_CONTRACT_PREFIX) {
        return None;
    }
    let commands = doc.get("commands")?.as_array()?;
    for required in REQUIRED_COMMANDS {
        if !commands.iter().any(|c| c.as_str() == Some(required)) {
            return None;
        }
    }
    Some((
        contract.to_string(),
        doc.get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    ))
}

fn is_record(v: &Value) -> bool {
    v.is_object()
}

/// `inboxOrganizeFromList` — `inbox list` items → organize map.
/// `attention: true` items are never organized (the plugin keeps them
/// in the inbox; ADR-0011 §9). Items for panes absent from the
/// snapshot carry organize state too — they stay in the map and are
/// simply never rendered.
pub fn inbox_organize_from_list(machine: &str, doc: &Value) -> AgentOrganizeMap {
    let mut out = AgentOrganizeMap::new();
    let Some(items) = doc.get("items").and_then(Value::as_array) else {
        return out;
    };
    for raw in items {
        if !is_record(raw) {
            continue;
        }
        let Some(pane_id) = raw.get("pane_id").and_then(Value::as_str) else {
            continue;
        };
        if raw.get("attention").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(organize) = raw.get("organize").filter(|o| is_record(o)) else {
            continue;
        };
        let kind = match organize.get("kind").and_then(Value::as_str) {
            Some("snoozed") => AgentOrganizeKind::Snoozed,
            Some("settled") => AgentOrganizeKind::Settled,
            _ => continue,
        };
        let until = organize
            .get("until")
            .and_then(Value::as_str)
            .map(str::to_string);
        out.insert(
            agent_organize_key(machine, pane_id),
            AgentOrganizeRecord {
                kind,
                seq: PLUGIN_SEQ,
                until,
            },
        );
    }
    out
}

/// `legacyOrganizeFor` — legacy records belonging to one machine
/// (`machine\npane` keys), tolerant of the same malformed shapes the
/// TS `readAgentOrganize` skips. `raw` is the host's persisted
/// `LEGACY_ORGANIZE_KEY` JSON value.
pub fn legacy_organize_for(machine: &str, raw: Option<&Value>) -> AgentOrganizeMap {
    let mut out = AgentOrganizeMap::new();
    let Some(obj) = raw.and_then(Value::as_object) else {
        return out;
    };
    let prefix = format!("{machine}\n");
    for (key, value) in obj {
        if !key.starts_with(&prefix) || !is_record(value) {
            continue;
        }
        let kind = match value.get("kind").and_then(Value::as_str) {
            Some("settled") => AgentOrganizeKind::Settled,
            Some("snoozed") => AgentOrganizeKind::Snoozed,
            _ => continue,
        };
        let Some(seq) = value.get("seq").and_then(Value::as_f64) else {
            continue;
        };
        if !seq.is_finite() {
            continue;
        }
        out.insert(
            key.clone(),
            AgentOrganizeRecord {
                kind,
                seq,
                until: None,
            },
        );
    }
    out
}

/// `inboxOrganize` argv — `restore`/`settle` take `[pane]`; `snooze`
/// takes `[pane]` or `[pane, "--until", spec]` (no fabricated
/// deadline — the plugin's `defaultSnooze` applies otherwise).
pub fn organize_args(pane_id: &str, action: &str, snooze_spec: Option<&str>) -> Vec<String> {
    match (action, snooze_spec) {
        ("snooze", Some(spec)) => {
            vec![pane_id.to_string(), "--until".to_string(), spec.to_string()]
        }
        _ => vec![pane_id.to_string()],
    }
}

/// `formatSnoozeUntil` — the snoozed row's `until …` meta. The TS
/// renders `toLocaleString` local time; the Rust surfaces keep the
/// codebase-wide convention of verbatim ISO slicing (`usage::
/// format_time` et al. — no datetime crate is linked), so this yields
/// `YYYY-MM-DD HH:MM` and `None` on unparseable input like the TS
/// `NaN` → `null` fallback.
pub fn format_snooze_until(iso: &str) -> Option<String> {
    let b = iso.as_bytes();
    if b.len() >= 16
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
        && iso[..4].bytes().all(|c| c.is_ascii_digit())
    {
        let mut out = String::with_capacity(16);
        out.push_str(&iso[..10]);
        out.push(' ');
        out.push_str(&iso[11..16]);
        return Some(out);
    }
    None
}

/* ------------------------------- the store ---------------------------- */

struct InboxMachine {
    state: InboxMachineState,
    /// A refresh chain is in flight (plugin_list → capability → list).
    refreshing: bool,
    last_refresh_ms: u64,
    /// The #173 migration pass ran (or is running) this session.
    migrated: bool,
    /// Capability verdict carried between refresh steps 2 and 3.
    pending_capability: Option<(String, String)>,
}

/// Per-machine inbox state — the TS module-level `states` map.
#[derive(Default)]
pub struct InboxStore {
    machines: HashMap<String, InboxMachine>,
}

impl InboxStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn entry(&mut self, machine: &str) -> &mut InboxMachine {
        self.machines
            .entry(machine.to_string())
            .or_insert_with(|| InboxMachine {
                state: InboxMachineState::default(),
                refreshing: false,
                last_refresh_ms: 0,
                migrated: false,
                pending_capability: None,
            })
    }

    /// `getInboxState` — `None` until the machine has been seen.
    pub fn state(&self, machine: &str) -> Option<&InboxMachineState> {
        self.machines.get(machine).map(|m| &m.state)
    }

    /// `inboxReady` — organize actions may run on this machine.
    pub fn ready(&self, machine: &str) -> bool {
        matches!(
            self.machines.get(machine).map(|m| &m.state.status),
            Some(InboxMachineStatus::Ready { .. })
        )
    }

    /// `useInboxOrganize` — merged organize map across every machine
    /// whose status is `ready` (non-ready machines contribute
    /// nothing).
    pub fn merged_organize(&self) -> AgentOrganizeMap {
        let mut merged = AgentOrganizeMap::new();
        for m in self.machines.values() {
            if !matches!(m.state.status, InboxMachineStatus::Ready { .. }) {
                continue;
            }
            merged.extend(m.state.organize.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        merged
    }

    /// Snapshot/machine-list pruning — machines no longer present are
    /// dropped (the TS `onMachines` sweep).
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.machines.retain(|id, _| keep.contains(id));
    }

    /// Offline/disabled sweep — the TS `onMachineStatus` delete.
    pub fn remove_machine(&mut self, machine: &str) {
        self.machines.remove(machine);
    }

    /// Whether a refresh may start now — the `SNAPSHOT_REFRESH_MIN_MS`
    /// throttle plus the not-ready fast path (a machine that never
    /// reached `ready` refreshes on the next trigger, matching the
    /// TS debounce which does not gate first loads).
    ///
    /// Issue #1603: the `!ready` fast path made *every* non-ready
    /// machine due on every frame — a machine whose plugin is not
    /// installed retried `plugin_list` at frame rate forever
    /// (~65k calls in a 90 s soak). Non-ready machines now retry on
    /// the same `REFRESH_MIN_MS` cadence as ready ones; only a
    /// machine that has never completed a refresh attempt
    /// (`last_refresh_ms == 0`) stays ungated, preserving the
    /// first-load behavior the fast path existed for.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        match self.machines.get(machine) {
            None => true,
            Some(m) => {
                if m.refreshing {
                    return false;
                }
                m.last_refresh_ms == 0
                    || now_ms.saturating_sub(m.last_refresh_ms) >= REFRESH_MIN_MS
            }
        }
    }

    /// Begin a refresh chain — marks the machine refreshing and
    /// returns `true` when the caller should issue step 1
    /// (`plugin_list`). Non-ready machines surface `Loading` like the
    /// TS `setState(... loading)`; a ready machine keeps its last
    /// projection until the chain resolves.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.refresh_due(machine, now_ms) {
            return false;
        }
        let m = self.entry(machine);
        m.refreshing = true;
        m.last_refresh_ms = now_ms;
        if !matches!(m.state.status, InboxMachineStatus::Ready { .. }) {
            m.state = InboxMachineState {
                status: InboxMachineStatus::Loading,
                organize: AgentOrganizeMap::new(),
            };
        }
        true
    }

    /// `refreshInbox` after a mutation/migration — bypasses the
    /// `REFRESH_MIN_MS` throttle (plugin state just changed; the TS
    /// direct call has no throttle either) but still dedups an
    /// in-flight chain.
    pub fn begin_refresh_forced(&mut self, machine: &str, now_ms: u64) -> bool {
        if self
            .machines
            .get(machine)
            .map(|m| m.refreshing)
            .unwrap_or(false)
        {
            return false;
        }
        let m = self.entry(machine);
        m.refreshing = true;
        m.last_refresh_ms = now_ms;
        if !matches!(m.state.status, InboxMachineStatus::Ready { .. }) {
            m.state = InboxMachineState {
                status: InboxMachineStatus::Loading,
                organize: AgentOrganizeMap::new(),
            };
        }
        true
    }

    /// Refresh chain finished without reaching `ready` (discovery or
    /// transport failure) — clears the inflight flag.
    pub fn end_refresh(&mut self, machine: &str) {
        if let Some(m) = self.machines.get_mut(machine) {
            m.refreshing = false;
        }
    }

    /// Step 1 result — `plugin_list` entries. Finds the inbox plugin;
    /// returns the next step the view should issue, or applies the
    /// terminal status itself.
    ///
    /// `Ok(entries)` on a parsed list; `Err((code, detail))` on a
    /// bridge/plugin failure. `Capability(entry)` hands the plugin
    /// entry back so the view can run the skew verdict
    /// (`plugin_herdr_skew`) before issuing step 2 — the TS checks
    /// skew between discovery and capability.
    pub fn apply_list(
        &mut self,
        machine: &str,
        result: Result<Vec<PluginListEntry>, (String, String)>,
    ) -> InboxListStep {
        let m = self.entry(machine);
        match result {
            Err((code, detail)) => {
                let (reason, detail) = classify_inbox_error(Some(&code), &detail);
                // Keep the last good projection on transient failures.
                let organize = if matches!(m.state.status, InboxMachineStatus::Ready { .. }) {
                    m.state.organize.clone()
                } else {
                    AgentOrganizeMap::new()
                };
                m.state = InboxMachineState {
                    status: InboxMachineStatus::Unavailable {
                        reason,
                        detail: Some(detail),
                    },
                    organize,
                };
                m.refreshing = false;
                InboxListStep::Done
            }
            Ok(entries) => {
                let Some(entry) = entries
                    .iter()
                    .find(|p| p.plugin_id == INBOX_PLUGIN_ID)
                    .cloned()
                else {
                    m.state = InboxMachineState {
                        status: InboxMachineStatus::Unavailable {
                            reason: InboxUnavailableReason::NotInstalled,
                            detail: None,
                        },
                        organize: AgentOrganizeMap::new(),
                    };
                    m.refreshing = false;
                    return InboxListStep::Done;
                };
                if !entry.enabled {
                    m.state = InboxMachineState {
                        status: InboxMachineStatus::Unavailable {
                            reason: InboxUnavailableReason::Disabled,
                            detail: Some(entry.plugin_id.clone()),
                        },
                        organize: AgentOrganizeMap::new(),
                    };
                    m.refreshing = false;
                    return InboxListStep::Done;
                }
                InboxListStep::Capability(entry)
            }
        }
    }

    /// Step 2 result — the `capability` document. `Ok(doc)` parsed;
    /// `Err` classified like `apply_list`.
    pub fn apply_capability(
        &mut self,
        machine: &str,
        result: Result<&Value, (String, String)>,
    ) -> InboxStep {
        let m = self.entry(machine);
        match result {
            Err((code, detail)) => {
                let (reason, detail) = classify_inbox_error(Some(&code), &detail);
                let organize = if matches!(m.state.status, InboxMachineStatus::Ready { .. }) {
                    m.state.organize.clone()
                } else {
                    AgentOrganizeMap::new()
                };
                m.state = InboxMachineState {
                    status: InboxMachineStatus::Unavailable {
                        reason,
                        detail: Some(detail),
                    },
                    organize,
                };
                m.refreshing = false;
                InboxStep::Done
            }
            Ok(doc) => match capability_ok(doc) {
                None => {
                    let detail = doc
                        .get("contract")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    m.state = InboxMachineState {
                        status: InboxMachineStatus::Unavailable {
                            reason: InboxUnavailableReason::Incompatible,
                            detail,
                        },
                        organize: AgentOrganizeMap::new(),
                    };
                    m.refreshing = false;
                    InboxStep::Done
                }
                Some((contract, version)) => {
                    m.pending_capability = Some((contract, version));
                    InboxStep::List
                }
            },
        }
    }

    /// Record the host skew verdict between capability and list —
    /// `plugin_herdr_skew` returning `Some(detail)` maps to the TS
    /// `incompatible` status (checked between discovery and
    /// capability in the TS chain; here the view checks it right
    /// after `apply_list` finds the entry).
    pub fn apply_skew(&mut self, machine: &str, detail: Option<String>) {
        let m = self.entry(machine);
        m.state = InboxMachineState {
            status: InboxMachineStatus::Unavailable {
                reason: InboxUnavailableReason::Incompatible,
                detail,
            },
            organize: AgentOrganizeMap::new(),
        };
        m.refreshing = false;
    }

    /// Step 3 result — the `list` document. Readies the machine with
    /// the organize projection and reports whether the #173 migration
    /// should run (`migrated` flips here so it runs once per session).
    pub fn apply_items(&mut self, machine: &str, doc: &Value) -> bool {
        let m = self.entry(machine);
        // The capability verdict carried through the chain — stored
        // by `apply_capability` before this call.
        let (contract, version) = m
            .pending_capability
            .take()
            .unwrap_or_else(|| (String::new(), String::new()));
        let warnings = doc
            .get("warnings")
            .and_then(Value::as_array)
            .map(|ws| {
                ws.iter()
                    .filter_map(|w| w.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        m.state = InboxMachineState {
            status: InboxMachineStatus::Ready {
                contract,
                version,
                warnings,
            },
            organize: inbox_organize_from_list(machine, doc),
        };
        m.refreshing = false;
        if m.migrated {
            return false;
        }
        m.migrated = true;
        true
    }

    /// Step 3 failure — classified like the earlier steps; the last
    /// good projection survives on transient errors.
    pub fn apply_items_error(&mut self, machine: &str, code: &str, detail: &str) {
        let m = self.entry(machine);
        let (reason, detail) = classify_inbox_error(Some(code), detail);
        let organize = if matches!(m.state.status, InboxMachineStatus::Ready { .. }) {
            m.state.organize.clone()
        } else {
            AgentOrganizeMap::new()
        };
        m.state = InboxMachineState {
            status: InboxMachineStatus::Unavailable {
                reason,
                detail: Some(detail),
            },
            organize,
        };
        m.refreshing = false;
    }

    /// Test/diagnostic: whether the machine has a refresh in flight.
    pub fn is_refreshing(&self, machine: &str) -> bool {
        self.machines
            .get(machine)
            .map(|m| m.refreshing)
            .unwrap_or(false)
    }
}

/// What the view should issue next after a store transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxStep {
    /// Issue `plugin_call list`.
    List,
    /// Chain resolved (ready or terminal unavailable).
    Done,
}

/// Step-1 outcome — `Capability` carries the discovered plugin entry
/// so the view can run the skew verdict before step 2.
#[derive(Debug)]
pub enum InboxListStep {
    Capability(PluginListEntry),
    Done,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(id: &str, enabled: bool) -> PluginListEntry {
        PluginListEntry {
            plugin_id: id.to_string(),
            name: id.to_string(),
            version: "1.0.0".to_string(),
            enabled,
            plugin_root: "/x".to_string(),
            description: None,
            min_herdr_version: None,
            platforms: None,
        }
    }

    #[test]
    fn organize_from_list_projects_kinds_and_skips_attention() {
        let doc = json!({
            "items": [
                {"pane_id": "p1", "organize": {"kind": "settled"}},
                {"pane_id": "p2", "organize": {"kind": "snoozed", "until": "2030-01-01T00:00:00Z"}},
                {"pane_id": "p3", "organize": {"kind": "settled"}, "attention": true},
                {"pane_id": "p4"},
                {"pane_id": "p5", "organize": {"kind": "bogus"}},
                "garbage"
            ]
        });
        let map = inbox_organize_from_list("m1", &doc);
        assert_eq!(map.len(), 2);
        let r1 = &map["m1\np1"];
        assert_eq!(r1.kind, AgentOrganizeKind::Settled);
        assert_eq!(r1.seq, PLUGIN_SEQ);
        let r2 = &map["m1\np2"];
        assert_eq!(r2.kind, AgentOrganizeKind::Snoozed);
        assert_eq!(r2.until.as_deref(), Some("2030-01-01T00:00:00Z"));
        assert!(!map.contains_key("m1\np3"));
    }

    #[test]
    fn capability_ok_requires_prefix_and_commands() {
        let good = json!({
            "contract": "herdr-plugins.inbox/v1",
            "commands": ["list", "settle", "snooze", "restore"],
            "version": "1.2.3"
        });
        assert_eq!(
            capability_ok(&good),
            Some(("herdr-plugins.inbox/v1".to_string(), "1.2.3".to_string()))
        );
        let wrong_prefix = json!({
            "contract": "herdr-plugins.other/v1",
            "commands": ["list", "settle", "snooze", "restore"]
        });
        assert!(capability_ok(&wrong_prefix).is_none());
        let missing_cmd = json!({
            "contract": "herdr-plugins.inbox/v1",
            "commands": ["list", "settle"]
        });
        assert!(capability_ok(&missing_cmd).is_none());
    }

    #[test]
    fn legacy_organize_filters_machine_prefix_and_shape() {
        let raw = json!({
            "m1\np1": {"kind": "settled", "seq": 3},
            "m1\np2": {"kind": "snoozed", "seq": 4.5},
            "m2\np9": {"kind": "settled", "seq": 1},
            "m1\np3": {"kind": "bogus", "seq": 1},
            "m1\np4": {"kind": "settled"},
            "m1\tp5": "junk"
        });
        let map = legacy_organize_for("m1", Some(&raw));
        assert_eq!(map.len(), 2);
        assert_eq!(map["m1\np1"].seq, 3.0);
        assert_eq!(map["m1\np2"].kind, AgentOrganizeKind::Snoozed);
        assert!(legacy_organize_for("m1", None).is_empty());
        assert!(legacy_organize_for("m1", Some(&json!([]))).is_empty());
    }

    #[test]
    fn organize_args_snooze_spec_and_restore() {
        assert_eq!(organize_args("p1", "settle", None), vec!["p1"]);
        assert_eq!(organize_args("p1", "snooze", None), vec!["p1"]);
        assert_eq!(
            organize_args("p1", "snooze", Some("1h")),
            vec!["p1", "--until", "1h"]
        );
        assert_eq!(organize_args("p1", "restore", None), vec!["p1"]);
    }

    #[test]
    fn boundary_reason_table_matches_ts() {
        assert_eq!(
            plugin_boundary_reason("plugin_not_installed"),
            Some(PluginBoundaryReason::NotInstalled)
        );
        assert_eq!(
            plugin_boundary_reason("plugin_disabled"),
            Some(PluginBoundaryReason::Disabled)
        );
        assert_eq!(
            plugin_boundary_reason("plugin_timeout"),
            Some(PluginBoundaryReason::Unreachable)
        );
        assert_eq!(
            plugin_boundary_reason("plugin_exec_failed"),
            Some(PluginBoundaryReason::Unreachable)
        );
        assert_eq!(plugin_boundary_reason("plugin_error"), None);
        assert_eq!(plugin_boundary_reason("bogus"), None);
        // classify: boundary code -> reason; unknown -> error.
        assert_eq!(
            classify_inbox_error(Some("plugin_timeout"), "d"),
            (InboxUnavailableReason::Unreachable, "d".to_string())
        );
        assert_eq!(
            classify_inbox_error(Some("weird"), "d"),
            (InboxUnavailableReason::Error, "d".to_string())
        );
        assert_eq!(
            classify_inbox_error(None, "d"),
            (InboxUnavailableReason::Error, "d".to_string())
        );
    }

    #[test]
    fn refresh_chain_ready_keeps_projection_on_failure() {
        let mut s = InboxStore::new();
        assert!(s.begin_refresh("m", 1000));
        // step1 ok with plugin present
        let step = s.apply_list("m", Ok(vec![entry(INBOX_PLUGIN_ID, true)]));
        assert!(matches!(step, InboxListStep::Capability(_)));
        // step2 ok
        let doc = json!({
            "contract": "herdr-plugins.inbox/v1",
            "commands": ["list", "settle", "snooze", "restore"],
            "version": "1"
        });
        assert_eq!(s.apply_capability("m", Ok(&doc)), InboxStep::List);
        // step3 ok
        let items = json!({"items": [{"pane_id": "p1", "organize": {"kind": "settled"}}]});
        assert!(s.apply_items("m", &items));
        assert!(s.ready("m"));
        assert!(s.merged_organize().contains_key("m\np1"));
        // throttle: immediate re-refresh is refused
        assert!(!s.begin_refresh("m", 2000));
        // after TTL a refresh runs; a step-1 failure keeps the stored
        // projection on the state but merged_organize only counts
        // `ready` machines — rows return to natural sections for the
        // outage, same as TS.
        assert!(s.begin_refresh("m", 1000 + REFRESH_MIN_MS + 1));
        let _ = s.apply_list("m", Err(("plugin_timeout".into(), "boom".into())));
        assert!(s
            .state("m")
            .map(|x| x.organize.contains_key("m\np1"))
            .unwrap_or(false));
        assert!(!s.merged_organize().contains_key("m\np1"));
        assert!(!s.ready("m"));
    }

    #[test]
    fn refresh_chain_terminal_states() {
        let mut s = InboxStore::new();
        s.begin_refresh("m", 0);
        // plugin absent
        let step = s.apply_list("m", Ok(vec![entry("other.plugin", true)]));
        assert!(matches!(step, InboxListStep::Done));
        assert!(!s.ready("m"));
        assert!(matches!(
            s.state("m").map(|x| &x.status),
            Some(InboxMachineStatus::Unavailable {
                reason: InboxUnavailableReason::NotInstalled,
                ..
            })
        ));
        // disabled plugin
        s.begin_refresh("m", REFRESH_MIN_MS + 1);
        let step = s.apply_list("m", Ok(vec![entry(INBOX_PLUGIN_ID, false)]));
        assert!(matches!(step, InboxListStep::Done));
        assert!(matches!(
            s.state("m").map(|x| &x.status),
            Some(InboxMachineStatus::Unavailable {
                reason: InboxUnavailableReason::Disabled,
                ..
            })
        ));
        // incompatible capability
        s.begin_refresh("m", 2 * REFRESH_MIN_MS + 1);
        let _ = s.apply_list("m", Ok(vec![entry(INBOX_PLUGIN_ID, true)]));
        let bad = json!({"contract": "herdr-plugins.other/v1", "commands": []});
        assert_eq!(s.apply_capability("m", Ok(&bad)), InboxStep::Done);
        assert!(matches!(
            s.state("m").map(|x| &x.status),
            Some(InboxMachineStatus::Unavailable {
                reason: InboxUnavailableReason::Incompatible,
                ..
            })
        ));
    }

    #[test]
    fn non_ready_machine_obeys_refresh_throttle() {
        // Issue #1603: a machine that settles on a non-ready status
        // (plugin absent/disabled/incompatible) must retry on the
        // REFRESH_MIN_MS cadence, not on every frame — the old
        // `!ready` fast path re-issued `plugin_list` at frame rate.
        let mut s = InboxStore::new();
        assert!(s.begin_refresh("m", 1000));
        let step = s.apply_list("m", Ok(vec![entry("other.plugin", true)]));
        assert!(matches!(step, InboxListStep::Done));
        assert!(!s.ready("m"));
        assert!(!s.begin_refresh("m", 2000));
        assert!(!s.begin_refresh("m", 1000 + REFRESH_MIN_MS - 1));
        assert!(s.begin_refresh("m", 1000 + REFRESH_MIN_MS + 1));
    }

    #[test]
    fn merged_organize_only_counts_ready_machines() {
        let mut s = InboxStore::new();
        s.begin_refresh("m1", 0);
        let _ = s.apply_list("m1", Ok(vec![entry(INBOX_PLUGIN_ID, true)]));
        let doc = json!({
            "contract": "herdr-plugins.inbox/v1",
            "commands": ["list", "settle", "snooze", "restore"]
        });
        let _ = s.apply_capability("m1", Ok(&doc));
        let items = json!({"items": [{"pane_id": "p1", "organize": {"kind": "snoozed"}}]});
        s.apply_items("m1", &items);
        // m2 never becomes ready — its organize contributes nothing
        assert_eq!(s.merged_organize().len(), 1);
        assert!(s.merged_organize().contains_key("m1\np1"));
    }
}
