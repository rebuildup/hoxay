//! MCP diagnostics plugin surface state (issue #716) — the Rust port
//! of `src/shell/mcp.ts`, the ADR-0011 consumer of the
//! `rebuildup.mcp` plugin (`herdr-plugins.mcp/v1` STABLE, pinned at
//! rebuildup/hoxay-plugins@d23205af, v0.9.0 — docs/contracts/mcp-v1.md;
//! issue #454).
//!
//! Semantics ported one-to-one:
//!
//! - DIAGNOSTICS ONLY: the surface consumes `capability` (the CLI
//!   discovery document) — never `serve` (a stdio server has no place
//!   in a plugin_call) and never the MCP tool surface. Session
//!   reachability, sibling-plugin availability and upstream gaps are
//!   honest DATA inside the document, never thrown errors.
//! - READ-ONLY BY CONTRACT: `MCP_MUTATION_COMMANDS` is intentionally
//!   empty — mcp-v1 mutations are MCP tools inside `serve` gated by
//!   each client's own `--access-level`, so `mcp_supports_mutation`
//!   fails closed for every command.
//! - The refresh chain is `plugin_list → capability` with the
//!   `capabilityOk` gate (contract prefix + required `commands`);
//!   a capability failure keeps the machine `unavailable` but retains
//!   the last-good document — the same honesty shape as textgen.
//! - The standalone `mcpCapability` probe caches ~30 s (10 s on
//!   failure) with an inflight dedup — the surface itself reads the
//!   store's `state.capability`, mirroring the TS component.
//!
//! CPUI leg of issue #939 — mirrors `crates/herdr-ui/src/mcp.rs`.
//! Like the herdr-ui module this is pure state:
//! document parsing, gating verdicts, the per-machine status machine
//! and the capability probe cache. Frame issuance and `rpc_result`
//! correlation live in the view layer.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

/// `SNAPSHOT_REFRESH_MIN_MS` — the shared per-machine refresh throttle
/// (same value as herdr-ui textgen.rs; inlined — no textgen module here).
pub const SNAPSHOT_REFRESH_MIN_MS: u64 = 15_000;

pub const MCP_PLUGIN_ID: &str = "rebuildup.mcp";
pub const MCP_CONTRACT_PREFIX: &str = "herdr-plugins.mcp/";
/// Commands this surface requires (the discovery command only).
pub const REQUIRED_COMMANDS: [&str; 1] = ["capability"];
/// `MCP_MUTATION_COMMANDS` — intentionally empty: mcp-v1 mutations
/// are MCP tools inside `serve`, never CLI commands.
pub const MCP_MUTATION_COMMANDS: [&str; 0] = [];
/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` — the `mcpCapability`
/// probe cache.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;

fn s(value: Option<&Value>) -> Option<String> {
    value?.as_str().map(str::to_string)
}

fn s_vec(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// `stringMap` — string-valued entries of a JSON object, in document
/// order (the TS `Record` iteration order for string keys).
fn string_map(value: Option<&Value>) -> Vec<(String, String)> {
    let Some(obj) = value.and_then(Value::as_object) else {
        return Vec::new();
    };
    obj.iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect()
}

/* ------------------------------ model --------------------------------- */

/// `McpUnavailableReason` — boundary-level unavailability (ADR-0011
/// §10) plus the plugin-side `error` bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl McpUnavailableReason {
    /// The TS string-union word — surfaces in error text verbatim.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Disabled => "disabled",
            Self::Incompatible => "incompatible",
            Self::Unreachable => "unreachable",
            Self::Error => "error",
        }
    }
}

/// `UNAVAILABLE_LABELS` — the surface's human phrasing per reason.
pub fn unavailable_label(reason: McpUnavailableReason) -> &'static str {
    match reason {
        McpUnavailableReason::NotInstalled => "mcp plugin not installed",
        McpUnavailableReason::Disabled => "mcp plugin disabled",
        McpUnavailableReason::Incompatible => "mcp contract incompatible",
        McpUnavailableReason::Unreachable => "mcp host unreachable",
        McpUnavailableReason::Error => "mcp unavailable",
    }
}

/// `McpMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum McpMachineStatus {
    Loading,
    Ready {
        contract: String,
        version: String,
    },
    Unavailable {
        reason: McpUnavailableReason,
        detail: Option<String>,
    },
}

/// `McpMachineState`.
#[derive(Debug, Clone, PartialEq)]
pub struct McpMachineState {
    pub status: Option<McpMachineStatus>,
    /// Latest parsed `capability` document; `None` until the first
    /// success.
    pub capability: Option<McpCapability>,
    /// Classified failure detail when the last capability fetch
    /// failed (the TS field is never set by `refreshMcp`; kept for
    /// parity).
    pub capability_error: Option<String>,
}

/// `McpSessionResolution` — the contract-order targeting rule echo.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpSessionResolution {
    pub resolved_via: Option<String>,
    /// `session_name_flag` in the document.
    pub session_name: Option<String>,
    pub rule: Option<String>,
}

/// `McpSessionProbe` — live reachability probe of the resolved
/// target (2 s budget, embedded in the capability document).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpSessionProbe {
    pub reachable: bool,
    pub session_name: Option<String>,
    pub error: Option<String>,
}

/// `McpAccessLevels` — the level matrix and the contract's own t3
/// permission-mode mapping, verbatim.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpAccessLevels {
    pub levels: Vec<String>,
    pub default_level: Option<String>,
    pub semantics: Option<String>,
    /// `t3_mapping` entries in document order.
    pub t3_mapping: Vec<(String, String)>,
}

/// `McpRemoteInfo` — the v1 exclusion record
/// (herdrdev/herdr#6199).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpRemoteInfo {
    pub status: Option<String>,
    pub tracking: Option<String>,
    pub note: Option<String>,
}

/// `McpTool` — one `tools[]` row: name/access/read_only/status/
/// backs_onto verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct McpTool {
    pub name: String,
    /// read-only | supervised | full — verbatim.
    pub access: Option<String>,
    pub read_only: bool,
    /// implemented | not_implemented | … — verbatim.
    pub status: Option<String>,
    pub backs_onto: Option<String>,
}

/// `McpPluginAvailability` — one `plugins[]` row: sibling-plugin
/// availability verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct McpPluginAvailability {
    pub plugin: String,
    pub contract: Option<String>,
    pub available: bool,
    pub resolved_via: Option<String>,
    pub error: Option<String>,
}

/// `McpCapability` — the parsed `capability` document. All fields
/// stay nullable/open so additive contract values render verbatim.
/// `negotiated_access_level` is what THIS capability invocation
/// negotiated (default `read-only`) — each real MCP client negotiates
/// its own level via `--access-level` at `serve` time.
#[derive(Debug, Clone, PartialEq)]
pub struct McpCapability {
    pub contract: String,
    pub contract_status: Option<String>,
    pub version: String,
    pub plugin: Option<String>,
    pub commands: HashSet<String>,
    pub socket: Option<String>,
    pub session_resolution: Option<McpSessionResolution>,
    pub session: Option<McpSessionProbe>,
    pub access_levels: Option<McpAccessLevels>,
    pub negotiated_access_level: Option<String>,
    pub tools: Vec<McpTool>,
    pub plugins: Vec<McpPluginAvailability>,
    pub error_codes: Vec<String>,
    pub upstream_gaps: Vec<String>,
    /// `surfaces` map (`read`/`mutation`/`events` → status) in
    /// document order.
    pub surfaces: Vec<(String, String)>,
    /// `state` — the per-surface stability/state note.
    pub state_note: Option<String>,
    pub remote: Option<McpRemoteInfo>,
}

/* --------------------------- doc parsers ------------------------------ */

/// `mcpCapabilityFromDoc` — normalize a `capability` document;
/// `None` on a foreign/missing contract.
pub fn mcp_capability_from_doc(doc: &Value) -> Option<McpCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(MCP_CONTRACT_PREFIX) {
        return None;
    }
    let resolution = doc.get("session_resolution").filter(|v| is_record(v));
    let session = doc.get("session").filter(|v| is_record(v));
    let access = doc.get("access_levels").filter(|v| is_record(v));
    let remote = doc.get("remote").filter(|v| is_record(v));

    let mut tools = Vec::new();
    for entry in doc
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !is_record(entry) {
            continue;
        }
        let Some(name) = s(entry.get("name")).filter(|n| !n.is_empty()) else {
            continue;
        };
        tools.push(McpTool {
            name,
            access: s(entry.get("access")),
            read_only: entry.get("read_only") == Some(&Value::Bool(true)),
            status: s(entry.get("status")),
            backs_onto: s(entry.get("backs_onto")),
        });
    }

    let mut plugins = Vec::new();
    for entry in doc
        .get("plugins")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !is_record(entry) {
            continue;
        }
        let Some(plugin) = s(entry.get("plugin")).filter(|p| !p.is_empty()) else {
            continue;
        };
        plugins.push(McpPluginAvailability {
            plugin,
            contract: s(entry.get("contract")),
            available: entry.get("available") == Some(&Value::Bool(true)),
            resolved_via: s(entry.get("resolved_via")),
            error: s(entry.get("error")),
        });
    }

    Some(McpCapability {
        contract: contract.to_string(),
        contract_status: s(doc.get("contract_status")),
        version: doc
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        plugin: s(doc.get("plugin")),
        commands: s_vec(doc.get("commands")).into_iter().collect(),
        socket: s(doc.get("socket")),
        session_resolution: resolution.map(|r| McpSessionResolution {
            resolved_via: s(r.get("resolved_via")),
            session_name: s(r.get("session_name_flag")),
            rule: s(r.get("rule")),
        }),
        session: session.map(|s_| McpSessionProbe {
            reachable: s_.get("reachable") == Some(&Value::Bool(true)),
            session_name: s(s_.get("session_name")),
            error: s(s_.get("error")),
        }),
        access_levels: access.map(|a| McpAccessLevels {
            levels: s_vec(a.get("levels")),
            default_level: s(a.get("default")),
            semantics: s(a.get("semantics")),
            t3_mapping: string_map(a.get("t3_mapping")),
        }),
        negotiated_access_level: s(doc.get("negotiated_access_level")),
        tools,
        plugins,
        error_codes: s_vec(doc.get("error_codes")),
        upstream_gaps: s_vec(doc.get("upstream_gaps")),
        surfaces: string_map(doc.get("surfaces")),
        state_note: s(doc.get("state")),
        remote: remote.map(|r| McpRemoteInfo {
            status: s(r.get("status")),
            tracking: s(r.get("tracking")),
            note: s(r.get("note")),
        }),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `ClassifiedMcpError` — the `classifyMcpError` verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedMcpError {
    pub reason: McpUnavailableReason,
    pub detail: String,
}

/// `classifyMcpError` — boundary codes map via the shared table;
/// everything else is `error` with the plugin's own detail —
/// nothing is fabricated.
pub fn classify_mcp_error(code: &str, detail: &str) -> ClassifiedMcpError {
    let reason = match plugin_boundary_reason(code) {
        Some(PluginBoundaryReason::NotInstalled) => McpUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => McpUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => McpUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => McpUnavailableReason::Unreachable,
        None => McpUnavailableReason::Error,
    };
    ClassifiedMcpError {
        reason,
        detail: detail.to_string(),
    }
}

/* ---------------------------- capability ------------------------------ */

/// `capabilityOk` — the refresh-chain gate: contract prefix plus the
/// required `commands` entries. Returns `(contract, version)`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(MCP_CONTRACT_PREFIX) {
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
            .unwrap_or_default()
            .to_string(),
    ))
}

/// `CapabilityLookup` — the TS `cap: McpCapability | null |
/// undefined` shape used by the gating helpers.
pub type CapabilityLookup<'a> = Option<Option<&'a McpCapability>>;

/// `mcpSupports` — true when the host advertises a top-level
/// `command`; `None` cap = probing, `Some(None)` = unsupported.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `mcpSupportsMutation` — the allowlist is empty, so every command
/// fails closed once the capability resolves; `None` cap = probing.
pub fn supports_mutation(cap: CapabilityLookup<'_>, _command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(_) => Some(false),
    }
}

/* ------------------------------ store --------------------------------- */

/// `McpStore` — the per-machine projection map plus the refresh dedup
/// the TS `inflight` map provides, and the `mcpCapability` probe
/// cache (30 s ok / 10 s err) with its own inflight dedup.
#[derive(Debug, Default)]
pub struct McpStore {
    states: HashMap<String, McpMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
    /// Capability probe documents keyed by machine with fetch
    /// timestamps — the TS `capabilityCache` TTLs.
    capabilities: HashMap<String, (Option<McpCapability>, u64)>,
    /// Machines with a `mcpCapability` probe in flight (the TS
    /// `capabilityInflight` dedup).
    capability_inflight: HashSet<String>,
}

impl McpStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getMcpState` — `None` is the TS `EMPTY` projection
    /// (`{kind:"loading"}`, no capability).
    pub fn state(&self, machine: &str) -> Option<&McpMachineState> {
        self.states.get(machine)
    }

    /// The dialog-open window throttle: a refresh may start when none
    /// ran in the last `SNAPSHOT_REFRESH_MIN_MS`.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        self.last_refresh_at
            .get(machine)
            .map(|t| now_ms.saturating_sub(*t) >= SNAPSHOT_REFRESH_MIN_MS)
            .unwrap_or(true)
    }

    /// `refreshMcp` step 0 — the TS inflight dedup plus the "reset to
    /// loading unless already ready" transition. Returns `false`
    /// when a refresh is in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let was_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(McpMachineStatus::Ready { .. })
        );
        if !was_ready {
            self.states.insert(
                machine.to_string(),
                McpMachineState {
                    status: Some(McpMachineStatus::Loading),
                    capability: None,
                    capability_error: None,
                },
            );
        }
        true
    }

    /// Refresh settled — release the inflight slot.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    /// A refresh chain is in flight for `machine` (the TS `inflight`
    /// dedup map membership).
    pub fn is_refreshing(&self, machine: &str) -> bool {
        self.inflight.contains(machine)
    }

    /// Whether `machine` has ever entered the store (the TS `states`
    /// membership the `onMachines` first-sight refresh checks).
    pub fn seen(&self, machine: &str) -> bool {
        self.states.contains_key(machine)
    }

    /// Drop one machine's state — the `onMachineStatus`
    /// offline/disabled arm of `initMcp`.
    pub fn remove(&mut self, machine: &str) {
        self.states.remove(machine);
        self.inflight.remove(machine);
        self.last_refresh_at.remove(machine);
        self.capabilities.remove(machine);
        self.capability_inflight.remove(machine);
    }

    /// `setState(unavailable)` — a boundary/plugin-list verdict; the
    /// TS store carries `previous?.capability ?? null` forward on
    /// EVERY path.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: McpUnavailableReason,
        detail: Option<String>,
    ) {
        let capability = self.states.get(machine).and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            McpMachineState {
                status: Some(McpMachineStatus::Unavailable { reason, detail }),
                capability,
                capability_error: None,
            },
        );
    }

    /// The outer `catch` of `refreshMcp` — `unavailable` with the
    /// classified reason/detail, keeping the last-good capability.
    pub fn apply_refresh_failed(&mut self, machine: &str, classified: &ClassifiedMcpError) {
        let capability = self.states.get(machine).and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            McpMachineState {
                status: Some(McpMachineStatus::Unavailable {
                    reason: classified.reason,
                    detail: Some(classified.detail.clone()),
                }),
                capability,
                capability_error: None,
            },
        );
    }

    /// `setState(ready …)` after `capabilityOk` — the parsed document
    /// wins; when the tolerant parser rejects (`parsed === null`),
    /// the previous capability is kept, exactly like the TS
    /// `parsed ?? previous?.capability ?? null`.
    pub fn apply_ready(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        parsed: Option<McpCapability>,
    ) {
        let capability =
            parsed.or_else(|| self.states.get(machine).and_then(|s| s.capability.clone()));
        self.states.insert(
            machine.to_string(),
            McpMachineState {
                status: Some(McpMachineStatus::Ready { contract, version }),
                capability,
                capability_error: None,
            },
        );
    }

    /// Drop machines that left the machine list (the TS `onMachines`
    /// prune).
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
        self.last_refresh_at.retain(|m, _| keep.contains(m));
        self.capabilities.retain(|m, _| keep.contains(m));
        self.capability_inflight.retain(|m| keep.contains(m));
    }

    /* ---- capability probe cache (the TS `capabilityCache`) ---- */

    /// A cached capability entry still inside its TTL — `Some(Some)`
    /// ok doc, `Some(None)` cached failure, `None` = probe/expired.
    pub fn cached_capability(&self, machine: &str, now_ms: u64) -> Option<Option<McpCapability>> {
        let (cap, at) = self.capabilities.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        (now_ms.saturating_sub(*at) < ttl).then(|| cap.clone())
    }

    /// Begin a `capability` probe — `false` when one is already in
    /// flight (the TS `capabilityInflight` dedup).
    pub fn begin_capability_probe(&mut self, machine: &str) -> bool {
        self.capability_inflight.insert(machine.to_string())
    }

    /// Probe settled — release the inflight slot.
    pub fn end_capability_probe(&mut self, machine: &str) {
        self.capability_inflight.remove(machine);
    }

    /// Cache a probe verdict with its fetch timestamp.
    pub fn cache_capability(&mut self, machine: &str, cap: Option<McpCapability>, now_ms: u64) {
        self.capabilities.insert(machine.to_string(), (cap, now_ms));
    }
}

/* ------------------------- dialog view state --------------------------- */

/// `McpSurface` modal state — diagnostics only, so the dialog carries
/// just the target machine. Capability truth lives in the view's
/// `McpStore` (the TS surface reads `state.capability`).
#[derive(Debug, Clone, PartialEq)]
pub struct McpSurfaceState {
    pub machine: String,
}

impl McpSurfaceState {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.mcp/v1";

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "contract_status": "stable",
            "surfaces": {"read": "stable", "mutation": "stable", "events": "stable"},
            "plugin": "rebuildup.mcp",
            "version": "0.7.0",
            "commands": ["capability", "serve", "help"],
            "socket": "/run/herdr/herdr.sock",
            "session_resolution": {
                "resolved_via": "env-socket",
                "session_name_flag": null,
                "rule": "--socket > --session/HERDR_SESSION > HERDR_SOCKET_PATH > default; pane env ignored",
            },
            "session": {"reachable": true, "session_name": "default"},
            "access_levels": {
                "levels": ["read-only", "supervised", "full"],
                "default": "read-only",
                "semantics": "read-only: read tools only; supervised: + mutations with identity echo",
                "t3_mapping": {
                    "read-only": "read-only",
                    "supervised": "approval-required..auto band",
                    "full": "full-access",
                },
            },
            "negotiated_access_level": "read-only",
            "tools": [
                {
                    "name": "herdr_capability",
                    "access": "read-only",
                    "read_only": true,
                    "status": "implemented",
                    "backs_onto": "contract version, access level, resolved session, tool list",
                },
                {
                    "name": "agent_prompt",
                    "access": "supervised",
                    "read_only": false,
                    "status": "implemented",
                    "backs_onto": "rebuildup.controls send",
                },
                {
                    "name": "events_wait",
                    "access": "read-only",
                    "read_only": true,
                    "status": "implemented",
                    "backs_onto": "events.subscribe",
                },
            ],
            "plugins": [
                {
                    "plugin": "rebuildup.conversations",
                    "contract": "herdr-plugins.conversations/v1",
                    "available": true,
                    "resolved_via": "sibling",
                },
                {
                    "plugin": "rebuildup.controls",
                    "contract": "herdr-plugins.controls/v1",
                    "available": false,
                    "error": "rebuildup.controls plugin not found; install it or set HERDR_MCP_ROOT_CONTROLS",
                },
            ],
            "error_codes": ["capability_denied", "not_found", "stale_generation"],
            "upstream_gaps": ["remote HTTP/OAuth (herdrdev/herdr#6199)"],
            "remote": {
                "status": "excluded_v1",
                "tracking": "herdrdev/herdr#6199",
                "note": "no inbound HTTP/OAuth in herdr; local stdio only",
            },
            "state": "no durable state in v1 (per-client stdio process; ADR-0025 §5)",
        })
    }

    #[test]
    fn constants_match_the_pinned_contract() {
        assert_eq!(MCP_PLUGIN_ID, "rebuildup.mcp");
        assert_eq!(MCP_CONTRACT_PREFIX, "herdr-plugins.mcp/");
        // Diagnostics only: serve/tools are never invoked from this
        // client — the mutation allowlist is intentionally empty.
        assert!(MCP_MUTATION_COMMANDS.is_empty());
    }

    #[test]
    fn capability_parses_session_access_tools_plugins_diagnostics() {
        let cap = mcp_capability_from_doc(&capability_doc()).expect("capability parses");
        assert_eq!(cap.contract_status.as_deref(), Some("stable"));
        assert_eq!(cap.version, "0.7.0");
        assert_eq!(cap.socket.as_deref(), Some("/run/herdr/herdr.sock"));
        let resolution = cap.session_resolution.as_ref().expect("resolution");
        assert_eq!(resolution.resolved_via.as_deref(), Some("env-socket"));
        assert!(resolution.rule.as_deref().unwrap().contains("--socket"));
        let session = cap.session.as_ref().expect("session probe");
        assert!(session.reachable);
        assert_eq!(session.session_name.as_deref(), Some("default"));
        let access = cap.access_levels.as_ref().expect("access levels");
        assert_eq!(access.levels, vec!["read-only", "supervised", "full"]);
        assert_eq!(access.default_level.as_deref(), Some("read-only"));
        assert_eq!(
            access
                .t3_mapping
                .iter()
                .find(|(k, _)| k == "supervised")
                .map(|(_, v)| v.as_str()),
            Some("approval-required..auto band")
        );
        assert_eq!(cap.negotiated_access_level.as_deref(), Some("read-only"));
        assert_eq!(cap.tools.len(), 3);
        assert_eq!(cap.tools[1].access.as_deref(), Some("supervised"));
        assert!(!cap.tools[1].read_only);
        assert_eq!(
            cap.tools[1].backs_onto.as_deref(),
            Some("rebuildup.controls send")
        );
        assert_eq!(cap.plugins.len(), 2);
        assert!(cap.plugins[0].available);
        assert_eq!(cap.plugins[0].resolved_via.as_deref(), Some("sibling"));
        // plugin_unavailable is honest data, not an error.
        assert!(!cap.plugins[1].available);
        assert!(cap.plugins[1]
            .error
            .as_deref()
            .unwrap()
            .contains("not found"));
        assert_eq!(
            cap.surfaces,
            vec![
                ("read".to_string(), "stable".to_string()),
                ("mutation".to_string(), "stable".to_string()),
                ("events".to_string(), "stable".to_string()),
            ]
        );
        let remote = cap.remote.as_ref().expect("remote");
        assert_eq!(remote.status.as_deref(), Some("excluded_v1"));
        assert_eq!(remote.tracking.as_deref(), Some("herdrdev/herdr#6199"));
        assert!(cap.upstream_gaps[0].contains("6199"));
        assert!(cap
            .state_note
            .as_deref()
            .unwrap()
            .contains("no durable state"));
        assert_eq!(supports(Some(Some(&cap)), "capability"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "serve"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "nope"), Some(false));
    }

    #[test]
    fn capability_tolerates_an_unreachable_session_as_data() {
        let mut doc = capability_doc();
        doc["session"] = json!({"reachable": false, "error": "connect ECONNREFUSED"});
        doc["plugins"] = json!([]);
        let cap = mcp_capability_from_doc(&doc).expect("capability parses");
        let session = cap.session.as_ref().expect("session probe");
        assert!(!session.reachable);
        assert_eq!(session.error.as_deref(), Some("connect ECONNREFUSED"));
        assert!(cap.plugins.is_empty());
    }

    #[test]
    fn parsers_reject_foreign_contracts() {
        assert!(
            mcp_capability_from_doc(&json!({"contract": "herdr-plugins.secrets/v1"})).is_none()
        );
        // Contract prefix alone (no version suffix yet) still parses.
        assert!(mcp_capability_from_doc(&json!({"contract": CONTRACT})).is_some());
        let no_commands = mcp_capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": "capability",
        }))
        .expect("prefix contract parses");
        assert!(no_commands.commands.is_empty());
        assert_eq!(
            supports(Some(Some(&no_commands)), "capability"),
            Some(false)
        );
    }

    #[test]
    fn mutation_gating_fails_closed_mutations_live_inside_serve() {
        let cap = mcp_capability_from_doc(&capability_doc()).expect("capability parses");
        for command in ["capability", "serve", "help", "agent_prompt"] {
            assert_eq!(supports_mutation(Some(Some(&cap)), command), Some(false));
        }
        assert_eq!(supports_mutation(None, "serve"), None);
        assert_eq!(supports_mutation(Some(None), "serve"), Some(false));
    }

    #[test]
    fn error_classification_maps_boundary_codes() {
        let cases = [
            ("plugin_not_installed", McpUnavailableReason::NotInstalled),
            ("plugin_disabled", McpUnavailableReason::Disabled),
            ("plugin_incompatible", McpUnavailableReason::Incompatible),
            ("plugin_timeout", McpUnavailableReason::Unreachable),
        ];
        for (code, reason) in cases {
            let classified = classify_mcp_error(code, "detail");
            assert_eq!(classified.reason, reason, "{code}");
        }
        assert_eq!(
            classify_mcp_error("boom", "detail").reason,
            McpUnavailableReason::Error
        );
    }

    #[test]
    fn capability_ok_gates_contract_and_required_commands() {
        let ok = capability_ok(&capability_doc()).expect("capabilityOk");
        assert_eq!(ok.0, CONTRACT);
        assert_eq!(ok.1, "0.7.0");
        // Foreign contract rejected.
        assert!(capability_ok(
            &json!({"contract": "herdr-plugins.secrets/v1", "commands": ["capability"]})
        )
        .is_none());
        // Missing commands array rejected.
        assert!(capability_ok(&json!({"contract": CONTRACT})).is_none());
        // Missing required command rejected.
        assert!(capability_ok(&json!({"contract": CONTRACT, "commands": ["serve"]})).is_none());
    }

    #[test]
    fn store_refresh_keeps_last_good_capability_on_unavailable() {
        let mut store = McpStore::new();
        let cap = mcp_capability_from_doc(&capability_doc()).expect("parses");
        store.apply_ready(
            "m1".into(),
            CONTRACT.into(),
            "0.7.0".into(),
            Some(cap.clone()),
        );
        store.apply_unavailable("m1", McpUnavailableReason::NotInstalled, None);
        let state = store.state("m1").expect("state");
        assert_eq!(
            state.status,
            Some(McpMachineStatus::Unavailable {
                reason: McpUnavailableReason::NotInstalled,
                detail: None
            })
        );
        assert_eq!(state.capability, Some(cap));
    }

    #[test]
    fn store_apply_ready_keeps_previous_when_parser_rejects() {
        let mut store = McpStore::new();
        let cap = mcp_capability_from_doc(&capability_doc()).expect("parses");
        store.apply_ready(
            "m1".into(),
            CONTRACT.into(),
            "0.7.0".into(),
            Some(cap.clone()),
        );
        // A doc that passes capabilityOk but fails the tolerant parser
        // keeps the previous capability (parsed ?? previous).
        store.apply_ready("m1".into(), CONTRACT.into(), "0.7.1".into(), None);
        let state = store.state("m1").expect("state");
        assert_eq!(state.capability, Some(cap));
        assert!(matches!(
            state.status,
            Some(McpMachineStatus::Ready { ref version, .. }) if version == "0.7.1"
        ));
    }

    #[test]
    fn store_begin_refresh_dedups_inflight_and_resets_loading() {
        let mut store = McpStore::new();
        assert!(store.begin_refresh("m1", 0));
        // Second begin while in flight is refused.
        assert!(!store.begin_refresh("m1", 1));
        store.end_refresh("m1");
        // After settle a new begin works and resets to loading.
        assert!(store.begin_refresh("m1", 2));
        assert!(matches!(
            store.state("m1").and_then(|s| s.status.as_ref()),
            Some(McpMachineStatus::Loading)
        ));
        store.end_refresh("m1");
    }

    #[test]
    fn store_refresh_due_throttles_within_window() {
        let mut store = McpStore::new();
        assert!(store.refresh_due("m1", 0));
        store.begin_refresh("m1", 1_000);
        store.end_refresh("m1");
        assert!(!store.refresh_due("m1", 5_000));
        assert!(store.refresh_due("m1", 1_000 + SNAPSHOT_REFRESH_MIN_MS));
    }

    #[test]
    fn store_capability_probe_cache_ttls() {
        let mut store = McpStore::new();
        let cap = mcp_capability_from_doc(&capability_doc()).expect("parses");
        store.cache_capability("m1", Some(cap.clone()), 1_000);
        assert_eq!(
            store.cached_capability("m1", 2_000),
            Some(Some(cap.clone()))
        );
        // Ok TTL is 30 s (strict <).
        assert_eq!(
            store.cached_capability("m1", 30_999),
            Some(Some(cap.clone()))
        );
        assert_eq!(store.cached_capability("m1", 31_000), None);
        // Failure entries expire after 10 s.
        store.cache_capability("m2", None, 1_000);
        assert_eq!(store.cached_capability("m2", 10_999), Some(None));
        assert_eq!(store.cached_capability("m2", 11_000), None);
        // Probe inflight dedup.
        assert!(store.begin_capability_probe("m3"));
        assert!(!store.begin_capability_probe("m3"));
        store.end_capability_probe("m3");
        assert!(store.begin_capability_probe("m3"));
        store.end_capability_probe("m3");
    }

    #[test]
    fn store_prune_drops_unknown_machines() {
        let mut store = McpStore::new();
        let cap = mcp_capability_from_doc(&capability_doc()).expect("parses");
        store.apply_ready("m1".into(), CONTRACT.into(), "0.7.0".into(), Some(cap));
        store.begin_refresh("m2", 0);
        store.cache_capability("m1", None, 0);
        store.begin_capability_probe("m1");
        let keep: HashSet<String> = ["m1".to_string()].into_iter().collect();
        store.prune(&keep);
        assert!(store.state("m2").is_none());
        assert!(store.state("m1").is_some());
    }

    #[test]
    fn dialog_is_machine_scoped_diagnostics_only() {
        let dialog = McpSurfaceState::new("local");
        assert_eq!(dialog.machine, "local");
        assert_eq!(
            dialog,
            McpSurfaceState {
                machine: "local".into()
            }
        );
    }
}
