//! Machines surface state layer (issue #716; CPUI leg of issue
//! #939) — the Rust port of `src/shell/plugins/platform/machines.ts` +
//! `src/components/plugins/services/MachinesSurface.tsx`, mirroring
//! `crates/herdr-ui/src/plugins/platform/machines.rs`.
//!
//! `rebuildup.machines` on each target host owns the READ-ONLY
//! saved-machine inventory — reachability, remote herdr
//! version/protocol, and remote plugin surface — through the
//! `herdr-plugins.machines/v1` contract (DRAFT). READ-ONLY BY
//! CONTRACT: machine lifecycle stays with `herdr machine …`;
//! [`MACHINES_MUTATION_COMMANDS`] is intentionally empty so mutation
//! gating fails closed.
//!
//! Consumed commands: `capability` (contract status, vocabularies,
//! transport, notes), `list` (live `herdr machine list --json`
//! merged with last-known probe metadata — never probes), and
//! `probe <selector|--all>` (LIVE probe over the saved-machine
//! bridge; slow SSH, strictly on-demand behind the maximum
//! `plugin_call` timeout). Probe outcomes are data rendered
//! verbatim — `unreachable`/`unsupported_remote`/`disabled` are
//! never relabelled.
//!
//! Like the herdr-ui `machines` module this is pure state:
//! frame issuance stays in the view. The TS module-level `states`
//! map keyed by machine is [`MachinesStore`]; the surface-local
//! `useState` slots (manual-refresh spinner, `probingAll`,
//! `probeError`, per-row probe busy/error) live on
//! [`MachinesSurfaceState`].

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

pub const MACHINES_PLUGIN_ID: &str = "rebuildup.machines";
pub const MACHINES_CONTRACT_PREFIX: &str = "herdr-plugins.machines/";

/// Read commands the refresh chain requires (`capabilityOk`).
pub const REQUIRED_COMMANDS: &[&str] = &["capability", "list", "probe"];

/// `fetchMachinesProbe` default — the maximum `plugin_call` timeout
/// (slow SSH + remote api snapshot + remote plugin list).
pub const PROBE_TIMEOUT_MS: u64 = 120_000;

/// Mutation commands this surface may invoke — machines-v1 is
/// read-only (`read_only: true`, `mutation_commands: []`); the
/// allowlist is intentionally empty and [`supports_mutation`] can
/// never return true.
pub const MACHINES_MUTATION_COMMANDS: &[&str] = &[];

/// Per-machine revalidation throttle while the surface is open —
/// the sibling stores' snapshot-refresh convention (the TS debounces
/// `onSnapshot` pushes at 800 ms for every resolved machine; the
/// render-sync port keeps the open surface's machine fresh on the
/// same cadence the other plugin stores use).
pub const REFRESH_MIN_MS: u64 = 15_000;

/* ------------------------- error classification ----------------------- */

/// Boundary-level unavailability (ADR-0011 §10) plus the plugin-side
/// `error` fallback — verbatim plugin kinds stay `error` with their
/// detail, never relabelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MachinesUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl MachinesUnavailableReason {
    /// The wire word — `errorText`/`listError` render it verbatim.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Disabled => "disabled",
            Self::Incompatible => "incompatible",
            Self::Unreachable => "unreachable",
            Self::Error => "error",
        }
    }

    /// `UNAVAILABLE_LABELS` — the surface's status-line label.
    pub fn label(self) -> &'static str {
        match self {
            Self::NotInstalled => "machines plugin not installed",
            Self::Disabled => "machines plugin disabled",
            Self::Incompatible => "machines contract incompatible",
            Self::Unreachable => "machines host unreachable",
            Self::Error => "machines unavailable",
        }
    }
}

/// `classifyMachinesError` — boundary codes map to unavailable
/// reasons; every plugin-side failure stays `error` with verbatim
/// detail (a bad probe selector is an honest plugin error, never an
/// empty success).
pub fn classify_machines_error(code: &str, detail: &str) -> (MachinesUnavailableReason, String) {
    let reason = match plugin_boundary_reason(code) {
        Some(PluginBoundaryReason::NotInstalled) => MachinesUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => MachinesUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => MachinesUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => MachinesUnavailableReason::Unreachable,
        None => MachinesUnavailableReason::Error,
    };
    (reason, detail.to_string())
}

/// `errorText` — `"{reason}[ — {detail}]"` for `listError`/
/// `probeError`/row probe errors.
pub fn error_text(reason: MachinesUnavailableReason, detail: &str) -> String {
    if detail.is_empty() {
        reason.as_str().to_string()
    } else {
        format!("{} — {}", reason.as_str(), detail)
    }
}

/* ------------------------------ model --------------------------------- */

/// Per-host capability document (`capability` command). `contract_ok`
/// is always true for a parsed doc (foreign contracts reject
/// upstream); kept for parity with the TS shape.
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesCapability {
    pub contract_ok: bool,
    pub contract: String,
    /// `draft` at the pinned version — rendered verbatim.
    pub contract_status: Option<String>,
    pub version: String,
    pub read_only: bool,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub probe_states: Vec<String>,
    pub plugin_surfaces: Vec<String>,
    pub transport: Option<String>,
    pub notes: Vec<String>,
    pub generated_at: Option<String>,
}

/// `machine list --json` entry merged into `list` rows.
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesSavedMachine {
    pub id: String,
    pub label: Option<String>,
    pub target: Option<String>,
    pub session: Option<String>,
    pub enabled: bool,
    pub selected: bool,
}

/// Last-known probe metadata (`state.probes[machine_id]`).
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesProbe {
    pub machine_id: String,
    /// ok | disabled | unreachable | unsupported_remote | error —
    /// verbatim.
    pub state: String,
    pub probed_at: Option<String>,
    pub reachable: Option<bool>,
    pub server_version: Option<String>,
    pub protocol: Option<f64>,
    /// supported | unsupported | unknown — verbatim.
    pub plugin_surface: Option<String>,
    pub plugins: Option<Vec<MachinesRemotePlugin>>,
    pub plugin_surface_error: Option<String>,
    pub error_kind: Option<String>,
    pub error: Option<String>,
}

/// One remote plugin row inside a probe report.
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesRemotePlugin {
    pub id: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
}

/// One `list` row: live machine + last-known probe (None = never
/// probed).
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesListItem {
    pub machine: MachinesSavedMachine,
    pub last_probe: Option<MachinesProbe>,
}

/// `list` document — live saved machines + last-known probes.
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesListReport {
    pub total: usize,
    pub machines: Vec<MachinesListItem>,
    pub state_file: Option<String>,
    pub generated_at: Option<String>,
}

/// `probe` command document — per-machine live verdicts (the
/// surface discards it after the refresh; the plugin records
/// last-known metadata `list` then merges).
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesProbeReport {
    pub total: usize,
    pub results: Vec<MachinesProbe>,
    pub state_file: Option<String>,
    pub generated_at: Option<String>,
}

/// `MachinesMachineStatus` — the store's per-machine status union.
#[derive(Debug, Clone, PartialEq)]
pub enum MachinesMachineStatus {
    Loading,
    Ready {
        contract: String,
        version: String,
    },
    Unavailable {
        reason: MachinesUnavailableReason,
        detail: Option<String>,
    },
}

/// `MachinesMachineState` — one machine's store row.
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesMachineState {
    pub status: MachinesMachineStatus,
    /// Latest parsed `capability` document; `None` until the first
    /// success (or after an unavailable transition clears it).
    pub capability: Option<MachinesCapability>,
    /// Latest `list` report; `None` until the first successful fetch.
    pub list: Option<MachinesListReport>,
    /// Classified failure detail when the last list fetch failed.
    pub list_error: Option<String>,
}

/* --------------------------- doc parsers ------------------------------ */

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn s(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

fn str_vec(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Contract guard shared by every document parser: foreign contracts
/// reject.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(MACHINES_CONTRACT_PREFIX),
    }
}

/// `savedMachineFromDoc`.
fn saved_machine_from_doc(raw: Option<&Value>) -> Option<MachinesSavedMachine> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id"))?;
    if id.is_empty() {
        return None;
    }
    Some(MachinesSavedMachine {
        id,
        label: s(raw.get("label")),
        target: s(raw.get("target")),
        session: s(raw.get("session")),
        enabled: raw.get("enabled").and_then(Value::as_bool) != Some(false),
        selected: raw.get("selected").and_then(Value::as_bool) == Some(true),
    })
}

/// `remotePluginFromDoc`.
fn remote_plugin_from_doc(raw: Option<&Value>) -> Option<MachinesRemotePlugin> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    Some(MachinesRemotePlugin {
        id: s(raw.get("id")),
        name: s(raw.get("name")),
        version: s(raw.get("version")),
    })
}

/// `probeFromDoc` — `None` without non-empty `machine_id`/`state`.
fn probe_from_doc(raw: Option<&Value>) -> Option<MachinesProbe> {
    let raw = raw?;
    if !is_record(raw) {
        return None;
    }
    let machine_id = s(raw.get("machine_id"))?;
    let state = s(raw.get("state"))?;
    if machine_id.is_empty() || state.is_empty() {
        return None;
    }
    let plugins = raw.get("plugins").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(|e| remote_plugin_from_doc(Some(e)))
            .collect()
    });
    Some(MachinesProbe {
        machine_id,
        state,
        probed_at: s(raw.get("probed_at")),
        reachable: raw.get("reachable").and_then(Value::as_bool),
        server_version: s(raw.get("server_version")),
        protocol: num(raw.get("protocol")),
        plugin_surface: s(raw.get("plugin_surface")),
        plugins,
        plugin_surface_error: s(raw.get("plugin_surface_error")),
        error_kind: s(raw.get("error_kind")),
        error: s(raw.get("error")),
    })
}

/// `machinesListFromDoc` — `None` on a foreign contract or missing
/// `machines` array.
pub fn machines_list_from_doc(doc: &Value) -> Option<MachinesListReport> {
    if !contract_allowed(doc) {
        return None;
    }
    let machines_raw = doc.get("machines").and_then(Value::as_array)?;
    let mut machines = Vec::new();
    for raw in machines_raw {
        if !is_record(raw) {
            continue;
        }
        let Some(machine) = saved_machine_from_doc(raw.get("machine")) else {
            continue;
        };
        let last_probe = probe_from_doc(raw.get("last_probe"));
        machines.push(MachinesListItem {
            machine,
            last_probe,
        });
    }
    Some(MachinesListReport {
        total: num(doc.get("total"))
            .map(|n| n as usize)
            .unwrap_or(machines.len()),
        machines,
        state_file: s(doc.get("state_file")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `machinesProbeFromDoc` — `None` on a foreign contract, a missing
/// `command:"probe"`, or a missing `results` array.
pub fn machines_probe_from_doc(doc: &Value) -> Option<MachinesProbeReport> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("probe") {
        return None;
    }
    let results_raw = doc.get("results").and_then(Value::as_array)?;
    let mut results = Vec::new();
    for raw in results_raw {
        if let Some(probe) = probe_from_doc(Some(raw)) {
            results.push(probe);
        }
    }
    Some(MachinesProbeReport {
        total: num(doc.get("total"))
            .map(|n| n as usize)
            .unwrap_or(results.len()),
        results,
        state_file: s(doc.get("state_file")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `machinesCapabilityFromDoc` — `None` on a foreign/missing contract.
pub fn machines_capability_from_doc(doc: &Value) -> Option<MachinesCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(MACHINES_CONTRACT_PREFIX) {
        return None;
    }
    Some(MachinesCapability {
        contract_ok: true,
        contract: contract.to_string(),
        contract_status: s(doc.get("contract_status")),
        version: s(doc.get("version")).unwrap_or_default(),
        read_only: doc.get("read_only").and_then(Value::as_bool) == Some(true),
        commands: str_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: str_vec(doc.get("mutation_commands")).into_iter().collect(),
        probe_states: str_vec(doc.get("probe_states")),
        plugin_surfaces: str_vec(doc.get("plugin_surfaces")),
        transport: s(doc.get("transport")),
        notes: str_vec(doc.get("notes")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `capabilityOk` — contract prefix + every [`REQUIRED_COMMANDS`]
/// entry advertised; returns `(contract, version)` for the ready
/// status like the TS closure.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(MACHINES_CONTRACT_PREFIX) {
        return None;
    }
    let commands = doc.get("commands")?.as_array()?;
    for required in REQUIRED_COMMANDS {
        let advertised = commands.iter().any(|c| c.as_str() == Some(*required));
        if !advertised {
            return None;
        }
    }
    Some((
        contract.to_string(),
        s(doc.get("version")).unwrap_or_default(),
    ))
}

/* --------------------------- argv builders (pure) --------------------- */

/// `machinesListArgs` — `list` takes no arguments.
pub fn machines_list_args() -> Vec<String> {
    Vec::new()
}

/// `machinesProbeArgs` — `probe <selector>` or `probe --all`; the
/// selector is a saved-machine id or label resolved plugin-side.
pub fn machines_probe_args(selector: Option<&str>) -> Vec<String> {
    match selector {
        Some(sel) if !sel.is_empty() => vec![sel.to_string()],
        _ => vec!["--all".to_string()],
    }
}

/* ------------------------------ gating -------------------------------- */

/// `machinesSupports` — true when the capability advertises a
/// top-level `command`. `state.capability` is `null` until the first
/// successful refresh, so `None` reads as unsupported like the TS
/// `cap === null` branch (the surface never sees `undefined`).
pub fn supports(capability: Option<&MachinesCapability>, command: &str) -> bool {
    capability
        .map(|cap| cap.commands.contains(command))
        .unwrap_or(false)
}

/// `machinesSupportsMutation` — fails closed for every command: the
/// local allowlist is empty even if a future contract revision
/// advertises writes.
pub fn supports_mutation(_capability: Option<&MachinesCapability>, _command: &str) -> bool {
    false
}

/* ------------------------------ store --------------------------------- */

/// `MachinesStore` — the module-level `states`/`inflight` pair plus
/// the per-machine `lastRefreshAt` throttle the render sync applies.
/// Frame issuance stays in the view.
#[derive(Debug, Default)]
pub struct MachinesStore {
    states: HashMap<String, MachinesMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// `lastRefreshAt` — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
}

impl MachinesStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getMachinesState` — `None` ≡ the TS `EMPTY` loading row.
    pub fn state(&self, machine: &str) -> Option<&MachinesMachineState> {
        self.states.get(machine)
    }

    /// `getMachinesState(machine) ?? EMPTY` — a missing machine reads
    /// as loading with no list.
    pub fn state_or_loading(&self, machine: &str) -> MachinesMachineState {
        self.states
            .get(machine)
            .cloned()
            .unwrap_or(MachinesMachineState {
                status: MachinesMachineStatus::Loading,
                capability: None,
                list: None,
                list_error: None,
            })
    }

    /// Begin a refresh: claim the inflight slot, stamp
    /// `lastRefreshAt`, and mark loading UNLESS the machine is
    /// already `ready` — the TS keeps the list row while
    /// revalidating. `false` when a refresh is already in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let previous_ready = matches!(
            self.states.get(machine).map(|s| &s.status),
            Some(MachinesMachineStatus::Ready { .. })
        );
        if !previous_ready {
            self.states.insert(
                machine.to_string(),
                MachinesMachineState {
                    status: MachinesMachineStatus::Loading,
                    capability: None,
                    list: None,
                    list_error: None,
                },
            );
        }
        true
    }

    /// The refresh settled — release the inflight slot.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    pub fn is_refreshing(&self, machine: &str) -> bool {
        self.inflight.contains(machine)
    }

    /// `refreshMachines` ready transition — the capability verdict
    /// readies the machine and stores the parsed capability document
    /// (`machinesCapabilityFromDoc(capabilityDoc)`); the previous
    /// list carries through like the TS
    /// `previous?.status.kind === "ready" ? previous.list`.
    pub fn apply_ready_kept(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        capability: Option<MachinesCapability>,
    ) {
        let list = match self.states.get(machine) {
            Some(prev) if matches!(prev.status, MachinesMachineStatus::Ready { .. }) => {
                prev.list.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            MachinesMachineState {
                status: MachinesMachineStatus::Ready { contract, version },
                capability,
                list,
                list_error: None,
            },
        );
    }

    /// `refreshMachines` list success — the TS keeps
    /// `current?.status ?? ready{cap}` and `current?.capability`:
    /// under the inflight dedup the current state is always the
    /// ready transition from step 2, so the parsed capability rides
    /// through the store; a mid-flight `remove_machine` drops it
    /// like the TS `current === undefined` branch.
    pub fn apply_list(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        list: MachinesListReport,
    ) {
        let capability = self.states.get(machine).and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            MachinesMachineState {
                status: MachinesMachineStatus::Ready { contract, version },
                capability,
                list: Some(list),
                list_error: None,
            },
        );
    }

    /// `refreshMachines` list failure — a `list` outage keeps the
    /// machine `ready` with `listError` set: `probe` may still work
    /// and a transient failure must not un-render the surface.
    pub fn apply_list_error(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        list_error: String,
    ) {
        let (capability, list) = match self.states.get(machine) {
            Some(prev) => (prev.capability.clone(), prev.list.clone()),
            None => (None, None),
        };
        self.states.insert(
            machine.to_string(),
            MachinesMachineState {
                status: MachinesMachineStatus::Ready { contract, version },
                capability,
                list,
                list_error: Some(list_error),
            },
        );
    }

    /// A deliberate `unavailable` transition — the `plugin_list` gate
    /// chain (not installed / disabled / skew) and the capability
    /// contract miss all drop the list unconditionally like the TS
    /// `setState` literals: the saved inventory is plugin-owned data
    /// and a verdict against the plugin itself invalidates it.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: MachinesUnavailableReason,
        detail: Option<String>,
    ) {
        self.states.insert(
            machine.to_string(),
            MachinesMachineState {
                status: MachinesMachineStatus::Unavailable { reason, detail },
                capability: None,
                list: None,
                list_error: None,
            },
        );
    }

    /// The refresh-chain failure tail — the outer `catch` around the
    /// whole `refreshMachines` body (a `plugin_list`/`capability`
    /// transport failure): classified like the gate chain, but the
    /// list survives when the previous status was `ready` — the TS
    /// `(showing last known list)` fallback.
    pub fn apply_refresh_failed(&mut self, machine: &str, code: &str, detail: &str) {
        let (reason, detail) = classify_machines_error(code, detail);
        let list = match self.states.get(machine) {
            Some(prev) if matches!(prev.status, MachinesMachineStatus::Ready { .. }) => {
                prev.list.clone()
            }
            _ => None,
        };
        self.states.insert(
            machine.to_string(),
            MachinesMachineState {
                status: MachinesMachineStatus::Unavailable {
                    reason,
                    detail: if detail.is_empty() {
                        None
                    } else {
                        Some(detail)
                    },
                },
                capability: None,
                list,
                list_error: None,
            },
        );
        self.end_refresh(machine);
    }

    /// `onMachineStatus` offline/disabled cleanup — drop the whole
    /// machine row like the TS `states.delete`.
    pub fn remove_machine(&mut self, machine: &str) {
        self.states.remove(machine);
        self.inflight.remove(machine);
        self.last_refresh_at.remove(machine);
    }

    /// `onMachines` cleanup reduced to the render sync: drop every
    /// machine no longer in the bridge's machine list.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
        self.last_refresh_at.retain(|m, _| keep.contains(m));
    }

    /// Per-machine throttle: `true` when no refresh has run yet or
    /// the last one started at least [`REFRESH_MIN_MS`] ago.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        match self.last_refresh_at.get(machine) {
            None => true,
            Some(at) => now_ms.saturating_sub(*at) >= REFRESH_MIN_MS,
        }
    }
}

/* --------------------------- dialog state ----------------------------- */

/// One row's live-probe bookkeeping — the TS `rowProbes[id]` slot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MachinesRowProbe {
    pub busy: bool,
    /// `probe failed: {errorText}` rendered verbatim.
    pub error: Option<String>,
}

/// `MachinesSurfaceState` — the modal view state mirroring the surface's
/// `useState` slots. Machine status/list/capability truth lives in
/// [`MachinesStore`], not here.
#[derive(Debug, Clone, PartialEq)]
pub struct MachinesSurfaceState {
    pub machine: String,
    /// `probingAll` — the "Probe all" in-flight flag.
    pub probing_all: bool,
    /// `probeError` — the "probe all failed:" line.
    pub probe_error: Option<String>,
    /// `rowProbes` — per saved-machine id busy/error.
    pub row_probes: HashMap<String, MachinesRowProbe>,
}

impl MachinesSurfaceState {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            probing_all: false,
            probe_error: None,
            row_probes: HashMap::new(),
        }
    }

    /// Row probe slot accessor (insert-on-read like the TS spread).
    pub fn row_probe(&mut self, id: &str) -> &mut MachinesRowProbe {
        self.row_probes.entry(id.to_string()).or_default()
    }

    /// Any in-flight probe — informational; the surface is read-only
    /// so the view does not block close on it.
    pub fn busy(&self) -> bool {
        self.probing_all || self.row_probes.values().any(|r| r.busy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capability_doc() -> Value {
        json!({
            "contract": "herdr-plugins.machines/v1",
            "contract_status": "draft",
            "version": "0.9.0",
            "read_only": true,
            "commands": ["capability", "list", "probe"],
            "mutation_commands": [],
            "probe_states": ["ok", "unreachable"],
            "plugin_surfaces": ["supported", "unsupported"],
            "transport": "ssh",
            "notes": ["read-only inventory"],
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    fn probe_doc() -> Value {
        json!({
            "machine_id": "web-1",
            "state": "ok",
            "probed_at": "2026-01-03T00:00:00Z",
            "reachable": true,
            "server_version": "0.9.0",
            "protocol": 2,
            "plugin_surface": "supported",
            "plugins": [{"id": "rebuildup.projects", "name": "Projects", "version": "0.9.0"}],
            "plugin_surface_error": null,
            "error_kind": null,
            "error": null
        })
    }

    #[test]
    fn capability_parses_and_rejects_foreign_contract() {
        let cap = machines_capability_from_doc(&capability_doc()).unwrap();
        assert!(cap.contract_ok);
        assert!(cap.read_only);
        assert!(cap.commands.contains("probe"));
        assert_eq!(cap.contract_status.as_deref(), Some("draft"));
        assert_eq!(cap.notes, vec!["read-only inventory".to_string()]);

        let foreign = json!({"contract": "herdr-plugins.other/v1", "commands": []});
        assert!(machines_capability_from_doc(&foreign).is_none());
    }

    #[test]
    fn capability_ok_requires_prefix_and_all_commands() {
        let doc = capability_doc();
        let (contract, version) = capability_ok(&doc).unwrap();
        assert_eq!(contract, "herdr-plugins.machines/v1");
        assert_eq!(version, "0.9.0");

        let missing = json!({
            "contract": "herdr-plugins.machines/v1",
            "commands": ["capability", "list"]
        });
        assert!(capability_ok(&missing).is_none());
    }

    #[test]
    fn list_parses_items_and_last_probe() {
        let doc = json!({
            "contract": "herdr-plugins.machines/v1",
            "total": 1,
            "machines": [{
                "machine": {
                    "id": "web-1",
                    "label": "Web Server",
                    "target": "web@host",
                    "session": "default",
                    "enabled": true,
                    "selected": true
                },
                "last_probe": probe_doc()
            }],
            "state_file": "/state/machines.json",
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let list = machines_list_from_doc(&doc).unwrap();
        assert_eq!(list.total, 1);
        assert_eq!(list.machines.len(), 1);
        let item = &list.machines[0];
        assert_eq!(item.machine.id, "web-1");
        assert_eq!(item.machine.label.as_deref(), Some("Web Server"));
        assert!(item.machine.selected);
        let probe = item.last_probe.as_ref().unwrap();
        assert_eq!(probe.state, "ok");
        assert_eq!(probe.protocol, Some(2.0));
        assert_eq!(probe.plugins.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn list_rejects_missing_machines_array() {
        let doc = json!({"contract": "herdr-plugins.machines/v1"});
        assert!(machines_list_from_doc(&doc).is_none());
    }

    #[test]
    fn probe_doc_requires_command_and_results() {
        let doc = json!({
            "contract": "herdr-plugins.machines/v1",
            "command": "probe",
            "total": 1,
            "results": [probe_doc()],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let report = machines_probe_from_doc(&doc).unwrap();
        assert_eq!(report.results.len(), 1);
        assert_eq!(report.results[0].machine_id, "web-1");

        let wrong_command = json!({
            "contract": "herdr-plugins.machines/v1",
            "command": "list",
            "results": []
        });
        assert!(machines_probe_from_doc(&wrong_command).is_none());
    }

    #[test]
    fn classify_maps_boundary_and_keeps_plugin_errors() {
        let (reason, _) = classify_machines_error("plugin_not_installed", "gone");
        assert_eq!(reason, MachinesUnavailableReason::NotInstalled);
        let (reason, detail) = classify_machines_error("machine_not_found", "no such");
        assert_eq!(reason, MachinesUnavailableReason::Error);
        assert_eq!(detail, "no such");
        assert_eq!(error_text(reason, &detail), "error — no such");
        assert_eq!(error_text(MachinesUnavailableReason::Error, ""), "error");
    }

    #[test]
    fn probe_args_emit_selector_or_all() {
        assert_eq!(
            machines_probe_args(Some("web-1")),
            vec!["web-1".to_string()]
        );
        assert_eq!(machines_probe_args(None), vec!["--all".to_string()]);
        assert_eq!(machines_probe_args(Some("")), vec!["--all".to_string()]);
        assert!(machines_list_args().is_empty());
    }

    #[test]
    fn supports_mutation_fails_closed() {
        let cap = machines_capability_from_doc(&capability_doc()).unwrap();
        assert!(supports(Some(&cap), "list"));
        assert!(supports(Some(&cap), "probe"));
        assert!(!supports(Some(&cap), "bogus"));
        assert!(!supports(None, "probe"));
        assert!(!supports_mutation(Some(&cap), "probe"));
        assert!(!supports_mutation(Some(&cap), "anything"));
    }

    #[test]
    fn store_refresh_flow_states() {
        let mut store = MachinesStore::new();
        assert!(store.refresh_due("local", 0));
        assert!(store.begin_refresh("local", 100));
        assert_eq!(
            store.state("local").unwrap().status,
            MachinesMachineStatus::Loading
        );
        // Inflight dedup — a second begin returns false.
        assert!(!store.begin_refresh("local", 200));

        let cap = machines_capability_from_doc(&capability_doc());
        store.apply_ready_kept(
            "local",
            "herdr-plugins.machines/v1".into(),
            "0.9.0".into(),
            cap.clone(),
        );
        store.apply_list(
            "local",
            "herdr-plugins.machines/v1".into(),
            "0.9.0".into(),
            MachinesListReport {
                total: 1,
                machines: vec![MachinesListItem {
                    machine: MachinesSavedMachine {
                        id: "web-1".into(),
                        label: None,
                        target: None,
                        session: None,
                        enabled: true,
                        selected: false,
                    },
                    last_probe: None,
                }],
                state_file: None,
                generated_at: None,
            },
        );
        store.end_refresh("local");
        let state = store.state("local").unwrap();
        assert!(matches!(state.status, MachinesMachineStatus::Ready { .. }));
        assert_eq!(state.list.as_ref().unwrap().machines.len(), 1);
        assert!(state.capability.is_some());

        // Revalidation keeps the list while refreshing.
        assert!(store.begin_refresh("local", 300));
        assert!(store.state("local").unwrap().list.is_some());
        store.end_refresh("local");

        // List failure keeps ready + listError.
        store.apply_list_error(
            "local",
            "herdr-plugins.machines/v1".into(),
            "0.9.0".into(),
            "error — boom".into(),
        );
        let state = store.state("local").unwrap();
        assert!(matches!(state.status, MachinesMachineStatus::Ready { .. }));
        assert_eq!(state.list_error.as_deref(), Some("error — boom"));
        assert!(state.list.is_some());

        // A deliberate unavailable transition (gate chain /
        // contract miss) drops the list unconditionally.
        store.apply_unavailable("local", MachinesUnavailableReason::Disabled, None);
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            MachinesMachineStatus::Unavailable {
                reason: MachinesUnavailableReason::Disabled,
                ..
            }
        ));
        assert!(state.list.is_none());
        assert!(state.capability.is_none());

        // The outer-catch path keeps the last-known list — rebuild a
        // ready state first.
        store.apply_ready_kept(
            "local",
            "herdr-plugins.machines/v1".into(),
            "0.9.0".into(),
            cap.clone(),
        );
        store.apply_list(
            "local",
            "herdr-plugins.machines/v1".into(),
            "0.9.0".into(),
            MachinesListReport {
                total: 0,
                machines: vec![],
                state_file: None,
                generated_at: None,
            },
        );
        store.apply_refresh_failed("local", "connect_failed", "ssh down");
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            MachinesMachineStatus::Unavailable {
                reason: MachinesUnavailableReason::Unreachable,
                ..
            }
        ));
        assert!(state.list.is_some());
        // A never-ready machine's refresh failure drops the list.
        store.apply_refresh_failed("gone", "plugin_error", "boom");
        assert!(store.state("gone").unwrap().list.is_none());
    }

    #[test]
    fn store_prune_and_remove_machine() {
        let mut store = MachinesStore::new();
        store.begin_refresh("a", 0);
        store.begin_refresh("b", 0);
        store.end_refresh("a");
        store.end_refresh("b");
        let keep: HashSet<String> = ["a".to_string()].into_iter().collect();
        store.prune(&keep);
        assert!(store.state("a").is_some());
        assert!(store.state("b").is_none());

        store.remove_machine("a");
        assert!(store.state("a").is_none());
        // A removed machine has no refresh stamp — a re-added machine
        // refreshes on the next sync.
        assert!(store.refresh_due("a", 0));
    }
}
