//! Inbox organize driver (issue #1015) — the view-side wiring for
//! `inbox.rs`'s `InboxStore`, mirroring `src/shell/inbox.ts`
//! `initInbox`/`refreshInbox`/`inboxOrganize`/`migrateLegacy`.
//!
//! Per frame the shell calls [`InboxView::sync`] (machine lifecycle +
//! throttled refresh kickoffs) and [`InboxView::poll_results`] (claims
//! `inb-` rpc_result frames out of the surface-data passthrough). The
//! refresh chain is `plugin_list` → skew verdict → `capability` →
//! `list`, exactly the TS order; organize mutations are
//! `plugin_call {settle|snooze|restore}` followed by an unthrottled
//! refresh, and the one-shot #173 legacy migration replays persisted
//! localStorage records through the same plugin commands.
//!
//! Failure notices go through [`InboxView::take_notices`] — the shell
//! drains them into its toast pipeline (`pushNotice` parity).

use std::collections::{HashMap, HashSet, VecDeque};

use herdr_bridge::plugins::{plugin_herdr_skew, PluginListEntry};
use serde_json::{json, Map, Value};

use crate::agent_organize;
use crate::bridge_host::{BridgeHost, PluginCallSpec, RpcResultFrame};
use crate::inbox::{
    self, AgentOrganizeKind, InboxListStep, InboxStep, InboxStore,
    InboxUnavailableReason, INBOX_PLUGIN_ID,
};
use crate::local_storage::LocalStorage;

/// rpc_result id prefix this driver claims out of the passthrough.
const ID_PREFIX: &str = "inb-";

/// `plugin_call` timeout for organize mutations — the TS relies on the
/// server's own budget; `plugin_call` frames without `timeout_ms` stay
/// unbounded like `pluginCall`'s 600s contract.
const MUTATION_TIMEOUT_MS: u64 = 120_000;

/// One in-flight bridge call the store is waiting on.
#[derive(Debug)]
enum InboxPending {
    /// Step 1 — `plugin_list` discovery.
    List { machine: String },
    /// Step 2 — `capability` document.
    Capability { machine: String },
    /// Step 3 — `list` projection.
    Items { machine: String },
    /// `settle`/`snooze`/`restore` from the agent-row menu.
    Mutation { machine: String },
    /// One call inside the #173 legacy migration pass.
    Migration { machine: String },
}

impl InboxPending {
    fn machine(&self) -> &str {
        match self {
            InboxPending::List { machine }
            | InboxPending::Capability { machine }
            | InboxPending::Items { machine }
            | InboxPending::Mutation { machine }
            | InboxPending::Migration { machine } => machine,
        }
    }
}

/// A legacy-migration call still to issue, in order. Migration sends
/// bare `[pane]` args like the TS — the plugin's `defaultSnooze`
/// applies and a `usage` answer downgrades snooze→settle; the legacy
/// record's `until` deadline is never replayed as an `--until` spec.
#[derive(Debug)]
struct MigrationCall {
    pane_id: String,
    /// `"snooze"` | `"settle"`.
    command: &'static str,
}

/// The one-shot #173 migration pass for one machine.
#[derive(Debug)]
struct Migration {
    machine: String,
    queue: VecDeque<MigrationCall>,
    /// The call most recently issued — a `usage` failure on `snooze`
    /// downgrades to `settle` for the same pane (ADR-0011 §8).
    last: Option<MigrationCall>,
    /// Any call failed → keep every legacy key for the next session
    /// (TS `migratedAll = false` keeps the whole map).
    all_ok: bool,
}

/// `(title, body)` failure notice queued for the toast pipeline.
pub type InboxNotice = (String, Option<String>);

/// One organize mutation requested by a view element — queued because
/// `FnOnce` menu closures can't hold `&mut InboxView`; the shell drains
/// the queue into [`InboxView::organize`] after render (`inboxOrganize`
/// parity).
#[derive(Debug, Clone)]
pub struct InboxAction {
    pub machine: String,
    pub pane_id: String,
    /// `"settle"` | `"snooze"` | `"restore"`.
    pub action: String,
    /// `--until` spec for snooze presets (`"+1h"`/`"+1d"`/`"+7d"`).
    pub snooze_spec: Option<String>,
}

/// View-side inbox wiring — owns the `InboxStore`, the pending-call
/// ledger and the per-machine status edge detector.
pub struct InboxView {
    store: InboxStore,
    pending: HashMap<String, InboxPending>,
    next_id: u64,
    /// Last `machine_status` seen per machine — online transitions
    /// trigger the unthrottled refresh (TS `onMachineStatus`).
    machines_status: HashMap<String, String>,
    /// Machines queued for an unthrottled refresh (online edge,
    /// post-mutation, post-migration) — `sync` issues their
    /// `plugin_list` regardless of the 15s TTL.
    force_refresh: HashSet<String>,
    migrating: Option<Migration>,
    /// Failure notices awaiting the toast drain.
    notices: Vec<InboxNotice>,
    /// Persisted UI store for the #173 legacy migration — lazily
    /// loaded from the profile on first use; tests inject an
    /// in-memory store so fault-case runs never touch the operator's
    /// real persisted state (#1475).
    storage: Option<LocalStorage>,
}

impl Default for InboxView {
    fn default() -> Self {
        Self::new()
    }
}

impl InboxView {
    pub fn new() -> Self {
        InboxView {
            store: InboxStore::new(),
            pending: HashMap::new(),
            next_id: 0,
            machines_status: HashMap::new(),
            force_refresh: HashSet::new(),
            migrating: None,
            notices: Vec::new(),
            storage: None,
        }
    }

    fn call_id(&mut self, tag: &str) -> String {
        self.next_id += 1;
        format!("{ID_PREFIX}{tag}-{}", self.next_id)
    }

    /* ------------------------- per-frame pump ------------------------ */

    /// `initInbox` lifecycle + throttled refresh kickoff — call once
    /// per frame beside the surface-data pump. Machine-list pruning,
    /// offline/disabled removal and `online` transitions mirror
    /// `sessions_sync_machines`; every surviving machine gets a
    /// `begin_refresh` check (the store's `REFRESH_MIN_MS` throttle is
    /// the TS `SNAPSHOT_REFRESH_MIN_MS` gate).
    pub fn sync(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if matches!(status.as_str(), "offline" | "disabled") {
                self.store.remove_machine(&id);
                self.force_refresh.remove(&id);
                self.machines_status.insert(id.clone(), status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.machines_status.insert(id.clone(), status.clone());
            if prev.as_deref() != Some(status.as_str()) && status == "online" {
                // `onMachineStatus` online → unthrottled refresh.
                self.force_refresh.insert(id);
            }
        }
        self.store.prune(&keep);
        self.pending.retain(|_, p| keep.contains(p.machine()));
        let mig_machine = self.migrating.as_ref().map(|m| m.machine.clone());
        if let Some(m) = mig_machine {
            if !keep.contains(&m) {
                self.migrating = None;
            }
        }

        // Issue queued plugin_list frames for due/forced machines.
        let mut issue: Vec<String> = Vec::new();
        for id in &keep {
            if self.force_refresh.remove(id) {
                if self.store.begin_refresh_forced(id, now_ms) {
                    issue.push(id.clone());
                }
            } else if self.store.begin_refresh(id, now_ms) {
                issue.push(id.clone());
            }
        }
        for machine in issue {
            self.issue_plugin_list(bridge, &machine);
        }
    }

    /// Claim `inb-` frames out of the surface-data passthrough —
    /// everything else stays for the other consumers.
    pub fn poll_results(&mut self, passthrough: &mut Vec<RpcResultFrame>, bridge: &BridgeHost) {
        let mut i = 0;
        while i < passthrough.len() {
            if passthrough[i].id.starts_with(ID_PREFIX) {
                let frame = passthrough.remove(i);
                self.handle_result(&frame, bridge);
            } else {
                i += 1;
            }
        }
    }

    /// Drain failure notices for the toast pipeline (`pushNotice`).
    pub fn take_notices(&mut self) -> Vec<InboxNotice> {
        std::mem::take(&mut self.notices)
    }

    /* --------------------------- projections ------------------------- */

    /// `useInboxOrganize` — merged organize map as the raw JSON
    /// `partitionAgents` consumes (`{kind, seq, until?}` records).
    pub fn merged_organize_map(&self) -> Map<String, Value> {
        let mut out = Map::new();
        for (key, record) in self.store.merged_organize() {
            let mut obj = Map::new();
            obj.insert("kind".into(), json!(record.kind.as_str()));
            obj.insert("seq".into(), json!(record.seq));
            if let Some(until) = record.until {
                obj.insert("until".into(), json!(until));
            }
            out.insert(key, Value::Object(obj));
        }
        out
    }

    /// `inboxReady(machine)` — organize actions may run.
    pub fn ready(&self, machine: &str) -> bool {
        self.store.ready(machine)
    }

    /// `inboxStates.get(machine)?.status` unavailable reason for the
    /// menu's disabled-reason row (`undefined` while loading/ready).
    pub fn unavailable_reason(&self, machine: &str) -> Option<InboxUnavailableReason> {
        match self.store.state(machine).map(|s| &s.status) {
            Some(inbox::InboxMachineStatus::Unavailable { reason, .. }) => Some(*reason),
            _ => None,
        }
    }

    /// The organize shelf a `(machine, pane)` record currently sits
    /// in — `AgentRow`'s `shelf` prop (`undefined` on natural rows).
    pub fn shelf_of(&self, machine: &str, pane_id: &str) -> Option<AgentOrganizeKind> {
        if !self.store.ready(machine) {
            return None;
        }
        let key = state_projections::agent_organize_key(machine, pane_id);
        self.store
            .state(machine)
            .and_then(|s| s.organize.get(&key))
            .map(|r| r.kind)
    }

    /// `inboxOrganize` — one settle/snooze/restore mutation, then an
    /// unthrottled refresh on success (`refreshInbox` parity; failure
    /// keeps state and queues the error notice).
    pub fn organize(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        pane_id: &str,
        action: &str,
        snooze_spec: Option<&str>,
    ) {
        if !self.store.ready(machine) || pane_id.is_empty() {
            return;
        }
        let args = inbox::organize_args(pane_id, action, snooze_spec);
        let id = self.call_id("mut");
        self.pending.insert(
            id.clone(),
            InboxPending::Mutation {
                machine: machine.to_string(),
            },
        );
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (INBOX_PLUGIN_ID).to_string(),
                    command: (action).to_string(),
                    args,
                    stdin: None,
                    timeout_ms: Some(MUTATION_TIMEOUT_MS),
                },
                &id,
            );
    }

    /* --------------------------- chain steps ------------------------- */

    fn issue_plugin_list(&mut self, bridge: &BridgeHost, machine: &str) {
        let id = self.call_id("list");
        self.pending.insert(
            id.clone(),
            InboxPending::List {
                machine: machine.to_string(),
            },
        );
        let _ = bridge.send_client_frame(json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        }));
    }

    fn issue_plugin_call(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        command: &str,
        args: Vec<String>,
        pending: InboxPending,
    ) {
        let id = self.call_id(command);
        self.pending.insert(id.clone(), pending);
        let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (INBOX_PLUGIN_ID).to_string(),
                    command: (command).to_string(),
                    args,
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
    }

    fn error_parts(frame: &RpcResultFrame) -> (String, String) {
        let code = frame.error_code().unwrap_or("plugin_error").to_string();
        let detail = frame.error_message().unwrap_or(code.as_str()).to_string();
        (code, detail)
    }

    fn host_version(bridge: &BridgeHost, machine: &str) -> Option<String> {
        bridge
            .machines
            .iter()
            .find(|m| m.id.as_deref() == Some(machine))
            .and_then(|m| m.version.clone())
    }

    fn handle_result(&mut self, frame: &RpcResultFrame, bridge: &BridgeHost) {
        let Some(pending) = self.pending.remove(&frame.id) else {
            return;
        };
        match pending {
            InboxPending::List { machine } => self.list_result(&machine, frame, bridge),
            InboxPending::Capability { machine } => self.capability_result(&machine, frame, bridge),
            InboxPending::Items { machine } => self.items_result(&machine, frame, bridge),
            InboxPending::Mutation { machine } => self.mutation_result(&machine, frame),
            InboxPending::Migration { machine } => self.migration_result(&machine, frame, bridge),
        }
    }

    /// Step 1 — `plugin_list` entries → find inbox → skew verdict →
    /// `capability` (TS `refreshInbox` lines 215–244).
    fn list_result(&mut self, machine: &str, frame: &RpcResultFrame, bridge: &BridgeHost) {
        if !frame.ok {
            let (code, detail) = Self::error_parts(frame);
            self.store
                .apply_list(machine, Err((code, detail)));
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        match self.store.apply_list(machine, Ok(entries.clone())) {
            InboxListStep::Done => {}
            InboxListStep::Capability(entry) => {
                // ADR-0011 §10 skew — checked between discovery and
                // capability, same as the TS.
                let skew = plugin_herdr_skew(
                    entry.min_herdr_version.as_deref(),
                    Self::host_version(bridge, machine).as_deref(),
                );
                if let Some(detail) = skew {
                    self.store.apply_skew(machine, Some(detail));
                    return;
                }
                self.issue_plugin_call(
                    bridge,
                    machine,
                    "capability",
                    Vec::new(),
                    InboxPending::Capability {
                        machine: machine.to_string(),
                    },
                );
            }
        }
    }

    /// Step 2 — `capability` document; contract miss → terminal
    /// `incompatible`, verdict → `list`.
    fn capability_result(&mut self, machine: &str, frame: &RpcResultFrame, bridge: &BridgeHost) {
        if !frame.ok {
            let (code, detail) = Self::error_parts(frame);
            self.store.apply_capability(machine, Err((code, detail)));
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match self.store.apply_capability(machine, Ok(&doc)) {
            InboxStep::Done => {}
            InboxStep::List => {
                self.issue_plugin_call(
                    bridge,
                    machine,
                    "list",
                    Vec::new(),
                    InboxPending::Items {
                        machine: machine.to_string(),
                    },
                );
            }
        }
    }

    /// Step 3 — `list` document → ready + organize projection; the
    /// first success queues the one-shot #173 migration.
    fn items_result(&mut self, machine: &str, frame: &RpcResultFrame, bridge: &BridgeHost) {
        if !frame.ok {
            let (code, detail) = Self::error_parts(frame);
            self.store.apply_items_error(machine, &code, &detail);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        if self.store.apply_items(machine, &doc) {
            self.start_migration(bridge, machine);
        }
    }

    /// `inboxOrganize` result — success queues the unthrottled
    /// refresh; failure keeps state and surfaces the notice.
    fn mutation_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        if frame.ok {
            self.force_refresh.insert(machine.to_string());
        } else {
            let (_, detail) = Self::error_parts(frame);
            self.notices.push((
                "Inbox action failed".to_string(),
                Some(detail),
            ));
        }
    }

    /* ------------------------- legacy migration ---------------------- */

    /// `migrateLegacy` kickoff — replay persisted `OrganizeRecord`s for
    /// `machine` through the plugin, sequentially (one in-flight call).
    /// Panes absent from the snapshot are skipped; their keys clear
    /// with the rest only on full success.
    fn start_migration(&mut self, bridge: &BridgeHost, machine: &str) {
        if self.migrating.is_some() {
            return;
        }
        let storage = self.storage.get_or_insert_with(LocalStorage::load);
        let legacy = agent_organize::legacy_organize_for(storage, machine);
        if legacy.is_empty() {
            return;
        }
        let pane_ids: HashSet<String> = bridge
            .snapshots
            .get(machine)
            .map(|s| {
                s.panes
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|p| p.pane_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let mut queue = VecDeque::new();
        for (key, record) in legacy {
            let Some(pane_id) = key.split('\n').nth(1).map(str::to_string) else {
                continue;
            };
            if !pane_ids.contains(&pane_id) {
                continue;
            }
            let command = match record.kind {
                agent_organize::OrganizeKind::Settled => "settle",
                agent_organize::OrganizeKind::Snoozed => "snooze",
            };
            queue.push_back(MigrationCall { pane_id, command });
        }
        if queue.is_empty() {
            // Nothing addressable — drop the machine's legacy keys.
            agent_organize::clear_legacy_organize(
                self.storage.as_mut().expect("migration storage loaded"),
                machine,
            );
            self.force_refresh.insert(machine.to_string());
            return;
        }
        self.migrating = Some(Migration {
            machine: machine.to_string(),
            queue,
            last: None,
            all_ok: true,
        });
        self.issue_next_migration(bridge);
    }

    fn issue_next_migration(&mut self, bridge: &BridgeHost) {
        let Some(mig) = self.migrating.as_mut() else {
            return;
        };
        let Some(call) = mig.queue.pop_front() else {
            return;
        };
        let machine = mig.machine.clone();
        let args = vec![call.pane_id.clone()];
        mig.last = Some(MigrationCall {
            pane_id: call.pane_id.clone(),
            command: call.command,
        });
        let id = self.call_id("mig");
        self.pending.insert(
            id.clone(),
            InboxPending::Migration {
                machine: machine.clone(),
            },
        );
        let _ = bridge.plugin_call(
                &machine,
                PluginCallSpec {
                    plugin: (INBOX_PLUGIN_ID).to_string(),
                    command: (call.command).to_string(),
                    args,
                    stdin: None,
                    timeout_ms: Some(MUTATION_TIMEOUT_MS),
                },
                &id,
            );
    }

    /// One migration call settled — advance the queue; `usage` on a
    /// snooze downgrades to `settle` (no configured `defaultSnooze`,
    /// ADR-0011 §8). Any other failure marks the pass incomplete and
    /// keeps iterating like the TS `catch`.
    fn migration_result(&mut self, _machine: &str, frame: &RpcResultFrame, bridge: &BridgeHost) {
        if let Some(mig) = self.migrating.as_mut() {
            let last = mig.last.take();
            if !frame.ok {
                mig.all_ok = false;
                if let Some(last) = last {
                    if last.command == "snooze" && frame.error_code() == Some("usage") {
                        mig.queue.push_front(MigrationCall {
                            pane_id: last.pane_id,
                            command: "settle",
                        });
                    }
                }
            }
        }
        let done = self
            .migrating
            .as_ref()
            .map(|m| m.queue.is_empty())
            .unwrap_or(true);
        if self.migrating.is_some() {
            if done {
                self.finish_migration(bridge);
            } else {
                self.issue_next_migration(bridge);
            }
        }
    }

    fn finish_migration(&mut self, _bridge: &BridgeHost) {
        let Some(mig) = self.migrating.take() else {
            return;
        };
        if mig.all_ok {
            let mut storage = LocalStorage::load();
            agent_organize::clear_legacy_organize(&mut storage, &mig.machine);
            self.force_refresh.insert(mig.machine);
        } else {
            self.notices.push((
                "Inbox migration incomplete".to_string(),
                Some(format!(
                    "Some settle/snooze entries on {} could not be migrated to the inbox plugin.",
                    mig.machine
                )),
            ));
        }
    }
}

/* --------------------------- plugin_list parse ------------------------ */

/// `plugin_list` result doc → entries — the same parse rule as
/// `surface_data::plugin_entries_from_doc` (skip rows missing
/// `plugin_id`/`plugin_root`).
fn plugin_entries_from_doc(doc: Option<&Value>) -> Vec<PluginListEntry> {
    let plugins = doc.and_then(|d| d.get("plugins")).and_then(Value::as_array);
    let Some(plugins) = plugins else {
        return Vec::new();
    };
    plugins
        .iter()
        .filter_map(|v| {
            let plugin_id = v.get("plugin_id").and_then(Value::as_str)?;
            let plugin_root = v.get("plugin_root").and_then(Value::as_str)?;
            if plugin_id.is_empty() || plugin_root.is_empty() {
                return None;
            }
            Some(PluginListEntry {
                plugin_id: plugin_id.to_string(),
                name: v
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(plugin_id)
                    .to_string(),
                version: v
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                enabled: v.get("enabled").and_then(Value::as_bool) != Some(false),
                plugin_root: plugin_root.to_string(),
                description: v
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                min_herdr_version: v
                    .get("min_herdr_version")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                platforms: v
                    .get("platforms")
                    .and_then(Value::as_array)
                    .filter(|p| !p.is_empty())
                    .and_then(|p| {
                        p.iter()
                            .map(|v| v.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                    }),
            })
        })
        .collect()
}

/* ------------------------- fault-case tests (#1475) --------------------- */
//
// Negative proofs for the organize boundary on an isolated bridge:
// plugin absent/disabled, RPC and capability failures, host skew,
// per-machine isolation, mutation failure/success and machine
// lifecycle. A fault must surface as `Unavailable`/notice — never as
// a ready projection or a silent success.

#[cfg(test)]
mod tests {
    use super::*;
    use protocol_codec::MachineInfo;
    use serde_json::json;

    const NOW: u64 = 1_000_000;

    /// InboxView with an in-memory persisted store — migration paths
    /// must never read or write the operator's real UI-state file.
    fn test_view() -> InboxView {
        let mut view = InboxView::new();
        view.storage = Some(LocalStorage::in_memory());
        view
    }

    fn machine(id: &str, status: &str, version: Option<&str>) -> MachineInfo {
        let mut v = json!({
            "id": id,
            "label": id,
            "kind": "local",
            "enabled": true,
            "status": status,
        });
        if let Some(ver) = version {
            v["version"] = json!(ver);
        }
        serde_json::from_value(v).expect("machine info")
    }

    fn bridge(machines: Vec<MachineInfo>) -> BridgeHost {
        let mut b = BridgeHost::isolated_for_test();
        b.machines = machines;
        b
    }

    fn online(id: &str) -> MachineInfo {
        machine(id, "online", Some("1.2.3"))
    }

    /// `plugin_list` result doc carrying the inbox plugin entry.
    fn list_doc(enabled: bool, min_herdr: Option<&str>) -> Value {
        let mut entry = json!({
            "plugin_id": "rebuildup.inbox",
            "name": "Inbox",
            "version": "0.1.0",
            "enabled": enabled,
            "plugin_root": "/plugins/inbox",
        });
        if let Some(min) = min_herdr {
            entry["min_herdr_version"] = json!(min);
        }
        json!({ "plugins": [entry] })
    }

    fn capability_doc() -> Value {
        json!({
            "contract": "herdr-plugins.inbox/1",
            "version": "0.1.0",
            "commands": ["list", "settle", "snooze", "restore"],
        })
    }

    fn items_doc() -> Value {
        json!({
            "items": [
                {"pane_id": "w1:p1", "attention": false,
                 "organize": {"kind": "settled"}},
                {"pane_id": "w1:p2", "attention": true,
                 "organize": {"kind": "snoozed", "until": "2030-01-01T00:00:00Z"}},
            ],
            "warnings": [],
        })
    }

    fn ok_frame(id: &str, machine: &str, result: Value) -> RpcResultFrame {
        RpcResultFrame {
            id: id.to_string(),
            machine: machine.to_string(),
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    fn err_frame(id: &str, machine: &str, code: &str, message: &str) -> RpcResultFrame {
        RpcResultFrame {
            id: id.to_string(),
            machine: machine.to_string(),
            ok: false,
            result: None,
            error: Some(json!({"code": code, "message": message})),
        }
    }

    /// Pull the single pending call id issued for `machine`.
    fn pending_id(view: &InboxView, machine: &str) -> String {
        view.pending
            .iter()
            .find(|(_, p)| p.machine() == machine)
            .map(|(id, _)| id.clone())
            .expect("pending call for machine")
    }

    /// sync + capture the issued plugin_list id without answering.
    fn pending_probe(view: &mut InboxView, bridge: &BridgeHost, machine: &str) -> String {
        view.sync(bridge, NOW);
        pending_id(view, machine)
    }

    /// plugin_list → capability → list, leaving the machine Ready.
    fn ready_machine(view: &mut InboxView, bridge: &BridgeHost, machine: &str) {
        let id = pending_probe(view, bridge, machine);
        view.poll_results(
            &mut vec![ok_frame(&id, machine, list_doc(true, None))],
            bridge,
        );
        let id = pending_id(view, machine);
        view.poll_results(&mut vec![ok_frame(&id, machine, capability_doc())], bridge);
        let id = pending_id(view, machine);
        view.poll_results(&mut vec![ok_frame(&id, machine, items_doc())], bridge);
        assert!(view.ready(machine), "machine must be ready");
    }

    /* ------------------------------ faults ---------------------------- */

    #[test]
    fn plugin_absent_is_not_installed_and_never_lists() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        let id = pending_probe(&mut view, &b, "local");
        // plugin_list succeeds but carries no inbox entry.
        view.poll_results(
            &mut vec![ok_frame(&id, "local", json!({"plugins": []}))],
            &b,
        );
        assert!(!view.ready("local"));
        assert_eq!(
            view.unavailable_reason("local"),
            Some(InboxUnavailableReason::NotInstalled)
        );
        assert!(view.merged_organize_map().is_empty());
        assert!(view.pending.is_empty(), "no capability/list follow-up");
        assert!(view.shelf_of("local", "w1:p1").is_none());
    }

    #[test]
    fn plugin_list_rpc_error_is_unavailable_not_success() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        let id = pending_probe(&mut view, &b, "local");
        view.poll_results(
            &mut vec![err_frame(&id, "local", "machine_unavailable", "host gone")],
            &b,
        );
        assert!(!view.ready("local"));
        assert_eq!(
            view.unavailable_reason("local"),
            Some(InboxUnavailableReason::Unreachable)
        );
        assert!(view.merged_organize_map().is_empty());
        assert!(view.pending.is_empty());
    }

    #[test]
    fn plugin_disabled_blocks_the_chain() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        let id = pending_probe(&mut view, &b, "local");
        view.poll_results(&mut vec![ok_frame(&id, "local", list_doc(false, None))], &b);
        assert!(!view.ready("local"));
        assert_eq!(
            view.unavailable_reason("local"),
            Some(InboxUnavailableReason::Disabled)
        );
        assert!(view.pending.is_empty());
    }

    #[test]
    fn host_skew_rejects_before_capability() {
        let b = bridge(vec![machine("local", "online", Some("0.9.0"))]);
        let mut view = test_view();
        let id = pending_probe(&mut view, &b, "local");
        view.poll_results(
            &mut vec![ok_frame(&id, "local", list_doc(true, Some("99.0.0")))],
            &b,
        );
        assert!(!view.ready("local"));
        assert_eq!(
            view.unavailable_reason("local"),
            Some(InboxUnavailableReason::Incompatible)
        );
        assert!(view.pending.is_empty(), "skew must not issue capability");
    }

    #[test]
    fn capability_contract_mismatch_is_incompatible() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        let id = pending_probe(&mut view, &b, "local");
        view.poll_results(&mut vec![ok_frame(&id, "local", list_doc(true, None))], &b);
        let id = pending_id(&view, "local");
        view.poll_results(
            &mut vec![ok_frame(
                &id,
                "local",
                json!({"contract": "herdr-plugins.other/1", "commands": ["list"]}),
            )],
            &b,
        );
        assert!(!view.ready("local"));
        assert_eq!(
            view.unavailable_reason("local"),
            Some(InboxUnavailableReason::Incompatible)
        );
        assert!(view.pending.is_empty(), "contract miss must not issue list");
    }

    #[test]
    fn items_error_is_unavailable_and_projection_stays_empty() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        let id = pending_probe(&mut view, &b, "local");
        view.poll_results(&mut vec![ok_frame(&id, "local", list_doc(true, None))], &b);
        let id = pending_id(&view, "local");
        view.poll_results(&mut vec![ok_frame(&id, "local", capability_doc())], &b);
        let id = pending_id(&view, "local");
        view.poll_results(
            &mut vec![err_frame(&id, "local", "plugin_error", "state dir locked")],
            &b,
        );
        assert!(!view.ready("local"));
        assert_eq!(
            view.unavailable_reason("local"),
            Some(InboxUnavailableReason::Error)
        );
        assert!(view.merged_organize_map().is_empty());
        assert!(view.pending.is_empty());
    }

    #[test]
    fn machines_are_isolated_ready_projection_never_leaks() {
        let b = bridge(vec![online("local"), online("remote")]);
        let mut view = test_view();
        // First sync issues plugin_list for both machines; local runs
        // the full healthy chain while remote's list stays unanswered.
        ready_machine(&mut view, &b, "local");
        // remote: plugin absent — answered last so no later sync can
        // re-trigger its (non-ready) refresh and mask the verdict.
        let id = pending_id(&view, "remote");
        view.poll_results(
            &mut vec![ok_frame(&id, "remote", json!({"plugins": []}))],
            &b,
        );
        assert!(view.ready("local"));
        assert!(!view.ready("remote"));
        assert_eq!(
            view.unavailable_reason("remote"),
            Some(InboxUnavailableReason::NotInstalled)
        );
        // Only the local machine's organize keys surface.
        let merged = view.merged_organize_map();
        assert_eq!(merged.len(), 1, "attention item skipped, settled only");
        assert!(merged.contains_key("local\nw1:p1"));
        assert!(!merged.contains_key("remote\nw1:p1"));
        // A remote shelf query cannot see local state.
        assert_eq!(view.shelf_of("remote", "w1:p1"), None);
        assert_eq!(
            view.shelf_of("local", "w1:p1"),
            Some(AgentOrganizeKind::Settled)
        );
    }

    #[test]
    fn offline_machine_drops_state_and_pending() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        ready_machine(&mut view, &b, "local");
        // Machine drops offline → state pruned; a stale result frame
        // for a pending id is ignored because pending was retained-out.
        let b2 = bridge(vec![machine("local", "offline", Some("1.2.3"))]);
        view.sync(&b2, NOW + 1);
        assert!(!view.ready("local"));
        assert!(view.merged_organize_map().is_empty());
    }

    #[test]
    fn mutation_failure_queues_notice_and_keeps_ready_state() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        ready_machine(&mut view, &b, "local");
        view.organize(&b, "local", "w1:p1", "restore", None);
        let id = pending_id(&view, "local");
        view.poll_results(
            &mut vec![err_frame(&id, "local", "plugin_error", "pane gone")],
            &b,
        );
        let notices = view.take_notices();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].0, "Inbox action failed");
        assert!(view.ready("local"), "failure must not drop readiness");
        // No unthrottled refresh was queued by the failure.
        view.sync(&b, NOW + 1);
        assert!(view.pending.is_empty(), "no refresh after failed mutation");
    }

    #[test]
    fn mutation_success_forces_unthrottled_refresh() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        ready_machine(&mut view, &b, "local");
        // A same-tick sync must NOT re-list (15s TTL throttle).
        view.sync(&b, NOW + 1);
        assert!(view.pending.is_empty());
        view.organize(&b, "local", "w1:p1", "restore", None);
        let id = pending_id(&view, "local");
        view.poll_results(&mut vec![ok_frame(&id, "local", json!({}))], &b);
        // Success queued a forced refresh → next sync issues plugin_list.
        view.sync(&b, NOW + 1);
        assert!(
            view.pending
                .values()
                .any(|p| matches!(p, InboxPending::List { .. })),
            "successful mutation must force a refresh"
        );
    }

    #[test]
    fn organize_requires_ready_and_known_pane() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        // Not ready → organize is a no-op (no pending mutation).
        view.organize(&b, "local", "w1:p1", "settle", None);
        assert!(view.pending.is_empty());
        ready_machine(&mut view, &b, "local");
        view.organize(&b, "local", "", "settle", None);
        assert!(view.pending.is_empty(), "empty pane id rejected");
    }

    #[test]
    fn foreign_frames_stay_in_passthrough() {
        let b = bridge(vec![online("local")]);
        let mut view = test_view();
        let foreign = RpcResultFrame {
            id: "ui-1".to_string(),
            machine: "local".to_string(),
            ok: true,
            result: Some(json!({})),
            error: None,
        };
        let mut passthrough = vec![foreign];
        view.poll_results(&mut passthrough, &b);
        assert_eq!(passthrough.len(), 1, "non-inb ids are not claimed");
    }
}
