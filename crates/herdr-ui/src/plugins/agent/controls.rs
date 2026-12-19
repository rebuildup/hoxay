//! Controls plugin surface state (issue #716) — the Rust port of
//! `src/shell/plugins/agent/controls.ts`, the ADR-0011 consumer of the
//! `rebuildup.controls` plugin (`herdr-plugins.controls/v1` pinned at
//! rebuildup/hoxay-plugins@d23205af, v0.9.0 — docs/contracts/
//! controls-v1.md; issue #450).
//!
//! Semantics ported one-to-one:
//!
//! - BOUNDARY DECISION: the surface consumes ONLY the plugin-contract
//!   capabilities herdr does not provide — `command` (provider
//!   slash-command passthrough), `interrupt` (PTY-level key
//!   injection), `start` (agent.start + per-provider launch options)
//!   and `wait` (non-mutating status observation). `send`/`rename`/
//!   `read` duplicate bridge RPCs and are never offered even though
//!   the contract advertises them.
//! - Mutations are gated three ways (`controls_supports_mutation`):
//!   the local `CONTROLS_MUTATION_COMMANDS` allowlist, the contract's
//!   `mutation_commands` AND the flat `commands` list — unlike
//!   secrets there is NO escape when `mutation_commands` is absent:
//!   membership is required unconditionally (fail-closed).
//! - `--expect-*` generation guards derive from the live snapshot
//!   agent record (`controls_expect_from_agent`) so every mutation
//!   is generation-safe; absent fields are never fabricated.
//! - `start` launch options map to provider CLI args plugin-side;
//!   raw `--arg`/`--unsafe-args` passthrough is deliberately NOT
//!   consumed. Client-side guards (`agent name` pattern, at most one
//!   of resume/resume-from, timeout bounds) reject before any RPC —
//!   the TS throws a plain Error which classifies as `error` with
//!   the message verbatim.
//! - Fragile fields stay verbatim: `fragile`, `pty_level`,
//!   `passthrough`, `provider.known_command` — never upgraded.
//! - The surface reads agents/panes from the BRIDGE SNAPSHOT, not
//!   the plugin; `wait` needs no confirmation (non-mutating per the
//!   contract) and mutations submit directly — the TS has no
//!   confirm dialog for controls (unlike secrets).
//! - The capability DOCUMENT comes from the standalone
//!   `controlsCapability` probe cache (30 s ok / 10 s err TTL,
//!   inflight dedup) while the store tracks only the status
//!   machine — the same split as [`crate::mcp::McpStore`].
//!
//! Like the sibling stores this module is pure state: document
//! parsing, gating verdicts, argv builders, the per-machine status
//! machine, the probe cache and the dialog view state. Frame
//! issuance and `rpc_result` correlation live in the view layer.

use std::collections::{HashMap, HashSet};

use protocol_codec::AgentInfo;
use serde_json::{Number, Value};

use crate::git::plugin_boundary_reason;
use crate::textgen::SNAPSHOT_REFRESH_MIN_MS;

pub const CONTROLS_PLUGIN_ID: &str = "rebuildup.controls";
pub const CONTROLS_CONTRACT_PREFIX: &str = "herdr-plugins.controls/";
/// Commands this surface requires (the consumed operation set —
/// `capability` itself is probed separately).
pub const REQUIRED_COMMANDS: [&str; 4] = ["command", "wait", "interrupt", "start"];
/// `CONTROLS_MUTATION_COMMANDS` — the local mutation allowlist.
/// `send`/`rename` duplicate bridge RPCs; `wait`/`read` are reads.
pub const CONTROLS_MUTATION_COMMANDS: [&str; 3] = ["command", "interrupt", "start"];
/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` — the
/// `controlsCapability` probe cache lifetimes.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
/// `AGENT_STATUSES` — the wait-until option table.
pub const AGENT_STATUSES: [&str; 5] = ["idle", "working", "blocked", "done", "unknown"];
/// The `until` select sentinel meaning "plugin default".
pub const WAIT_UNTIL_DEFAULT: &str = "__default__";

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

fn bool_opt(value: Option<&Value>) -> Option<bool> {
    value.and_then(Value::as_bool)
}

fn num_opt(value: Option<&Value>) -> Option<Number> {
    value.and_then(Value::as_number).cloned()
}

/* ------------------------------ types --------------------------------- */

/// `ControlsUnavailableReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl ControlsUnavailableReason {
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
pub fn unavailable_label(reason: ControlsUnavailableReason) -> &'static str {
    match reason {
        ControlsUnavailableReason::NotInstalled => "controls plugin not installed",
        ControlsUnavailableReason::Disabled => "controls plugin disabled",
        ControlsUnavailableReason::Incompatible => "controls contract incompatible",
        ControlsUnavailableReason::Unreachable => "controls host unreachable",
        ControlsUnavailableReason::Error => "controls unavailable",
    }
}

/// `ControlsMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlsMachineStatus {
    Loading,
    Ready {
        contract: String,
        version: String,
    },
    Unavailable {
        reason: ControlsUnavailableReason,
        detail: Option<String>,
    },
}

/// `ControlsMachineState` — status only; the capability DOCUMENT
/// lives in the probe cache (the TS store carries no capability).
#[derive(Debug, Clone, PartialEq)]
pub struct ControlsMachineState {
    pub status: Option<ControlsMachineStatus>,
}

/// `ControlsProviderLaunch` — per-provider launch-option support
/// from `capability.providers[].launch`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsProviderLaunch {
    pub model: bool,
    pub reasoning: bool,
    /// `permission_modes` map keys (mode → argv upstream).
    pub permission_modes: Vec<String>,
    /// `resume !== "unsupported"` — detail kept verbatim.
    pub resume_supported: bool,
    pub resume_detail: Option<String>,
}

/// `ControlsProvider` — one `capability.providers[]` row (advisory;
/// provider semantics unverified).
#[derive(Debug, Clone, PartialEq)]
pub struct ControlsProvider {
    pub id: String,
    pub launch: Option<ControlsProviderLaunch>,
    /// Advisory slash-command names for `command`; unverified.
    pub commands: Vec<String>,
    pub commands_fragile: bool,
    pub commands_verified: bool,
    pub commands_note: Option<String>,
}

/// `ControlsCapability` — the parsed `capability` probe document.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlsCapability {
    pub contract: String,
    pub version: String,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub providers: Vec<ControlsProvider>,
    /// Structured-dialog table: name → status (`unsupported`/
    /// `pty_level`/…), in document order like the TS `Record`.
    pub dialogs: Vec<(String, String)>,
    pub upstream_gaps: Vec<String>,
    pub notes: Vec<String>,
}

/// `ControlsAgentSessionRef` — `agent_session` fingerprint echoed on
/// every operation identity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsAgentSessionRef {
    pub agent: Option<String>,
    pub kind: Option<String>,
    pub value: Option<String>,
}

/// `ControlsIdentity` — resolved herdr identity echoed by every
/// non-capability result.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsIdentity {
    pub host: Option<String>,
    pub herdr_session: Option<String>,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub pane_id: Option<String>,
    pub agent: Option<String>,
    pub agent_session: Option<ControlsAgentSessionRef>,
    pub state_change_seq: Option<Number>,
    pub agent_status: Option<String>,
    pub interactive_ready: Option<bool>,
    pub launch_pending: Option<bool>,
}

/// `ControlsLaunchInfo` — `launch` block of a `start` result.
/// `applied`/`resume_source` stay opaque `Value`s like the TS
/// `Record<string, unknown>`/`unknown`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsLaunchInfo {
    pub kind: Option<String>,
    pub requested_kind: Option<String>,
    pub name: Option<String>,
    pub pane_id: Option<String>,
    pub args: Vec<String>,
    pub argv: Vec<String>,
    pub applied: Value,
    pub resume_source: Value,
}

/// `ControlsOperationResult` provider sub-block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsProviderResult {
    pub kind: Option<String>,
    pub known_command: Option<bool>,
    pub note: Option<String>,
}

/// `ControlsOperationResult` — normalized operation result
/// (`send`/`command`/`wait`/`interrupt`/`rename`/`start` share the
/// envelope). Fragile fields stay verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlsOperationResult {
    pub command: String,
    pub identity: Option<ControlsIdentity>,
    pub waited: bool,
    pub keys: Option<Vec<String>>,
    pub pty_level: bool,
    pub command_name: Option<String>,
    pub text: Option<String>,
    pub provider: Option<ControlsProviderResult>,
    pub fragile: bool,
    pub launch: Option<ControlsLaunchInfo>,
}

/* --------------------------- doc parsers ------------------------------ */

/// Contract guard shared by the tolerant result/identity parsers: a
/// `contract` field, when present, must carry the controls prefix.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(CONTROLS_CONTRACT_PREFIX),
    }
}

fn agent_session_from_doc(raw: Option<&Value>) -> Option<ControlsAgentSessionRef> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    Some(ControlsAgentSessionRef {
        agent: s(raw.get("agent")),
        kind: s(raw.get("kind")),
        value: s(raw.get("value")),
    })
}

/// `controlsIdentityFromDoc`.
pub fn controls_identity_from_doc(raw: &Value) -> Option<ControlsIdentity> {
    if !raw.is_object() {
        return None;
    }
    Some(ControlsIdentity {
        host: s(raw.get("host")),
        herdr_session: s(raw.get("herdr_session")),
        workspace_id: s(raw.get("workspace_id")),
        tab_id: s(raw.get("tab_id")),
        pane_id: s(raw.get("pane_id")),
        agent: s(raw.get("agent")),
        agent_session: agent_session_from_doc(raw.get("agent_session")),
        state_change_seq: num_opt(raw.get("state_change_seq")),
        agent_status: s(raw.get("agent_status")),
        interactive_ready: bool_opt(raw.get("interactive_ready")),
        launch_pending: bool_opt(raw.get("launch_pending")),
    })
}

fn launch_from_doc(raw: Option<&Value>) -> Option<ControlsLaunchInfo> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    Some(ControlsLaunchInfo {
        kind: s(raw.get("kind")),
        requested_kind: s(raw.get("requested_kind")),
        name: s(raw.get("name")),
        pane_id: s(raw.get("pane_id")),
        args: s_vec(raw.get("args")),
        argv: s_vec(raw.get("argv")),
        applied: raw
            .get("applied")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or(Value::Null),
        resume_source: raw.get("resume_source").cloned().unwrap_or(Value::Null),
    })
}

fn provider_result_from_doc(raw: Option<&Value>) -> Option<ControlsProviderResult> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    Some(ControlsProviderResult {
        kind: s(raw.get("kind")),
        known_command: bool_opt(raw.get("known_command")),
        note: s(raw.get("note")),
    })
}

/// `controlsResultFromDoc` — parse any operation result document.
/// A foreign contract or a missing `command` echo rejects (`None`)
/// rather than rendering another command's shape.
pub fn controls_result_from_doc(doc: &Value) -> Option<ControlsOperationResult> {
    if !contract_allowed(doc) {
        return None;
    }
    let command = doc.get("command").and_then(Value::as_str)?;
    if command.is_empty() {
        return None;
    }
    Some(ControlsOperationResult {
        command: command.to_string(),
        identity: doc
            .get("identity")
            .and_then(controls_identity_from_doc),
        waited: doc.get("waited").and_then(Value::as_bool) == Some(true),
        keys: doc.get("keys").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        }),
        pty_level: doc.get("pty_level").and_then(Value::as_bool) == Some(true),
        command_name: s(doc.get("command_name")),
        text: s(doc.get("text")),
        provider: provider_result_from_doc(doc.get("provider")),
        fragile: doc.get("fragile").and_then(Value::as_bool) == Some(true),
        launch: launch_from_doc(doc.get("launch")),
    })
}

fn provider_launch_from_doc(raw: Option<&Value>) -> Option<ControlsProviderLaunch> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    let permission_modes = raw
        .get("permission_modes")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let resume_detail = s(raw.get("resume"));
    // launchCapability emits "unsupported" or "argv template; session
    // kinds: …"; a missing/odd value is treated as unsupported, never
    // upgraded to supported.
    let resume_supported = resume_detail
        .as_deref()
        .map(|d| !d.is_empty() && d != "unsupported")
        .unwrap_or(false);
    Some(ControlsProviderLaunch {
        model: raw.get("model").and_then(Value::as_bool) == Some(true),
        reasoning: raw.get("reasoning").and_then(Value::as_bool) == Some(true),
        permission_modes,
        resume_supported,
        resume_detail,
    })
}

fn provider_from_capability_doc(raw: &Value) -> Option<ControlsProvider> {
    if !raw.is_object() {
        return None;
    }
    let id = s(raw.get("id"))?;
    if id.is_empty() {
        return None;
    }
    let commands_doc = raw.get("commands").filter(|v| v.is_object());
    Some(ControlsProvider {
        id,
        launch: provider_launch_from_doc(raw.get("launch")),
        commands: commands_doc
            .map(|c| s_vec(c.get("known")))
            .unwrap_or_default(),
        commands_fragile: commands_doc
            .and_then(|c| bool_opt(c.get("fragile")))
            .unwrap_or(false),
        commands_verified: commands_doc
            .and_then(|c| bool_opt(c.get("verified")))
            .unwrap_or(false),
        commands_note: commands_doc.and_then(|c| s(c.get("note"))),
    })
}

fn dialogs_from_doc(raw: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(map) = raw.and_then(Value::as_object) {
        for (key, value) in map {
            if let Some(status) = value.get("status").and_then(Value::as_str) {
                out.push((key.clone(), status.to_string()));
            }
        }
    }
    out
}

/// `controlsCapabilityFromDoc` — normalize a `capability` document;
/// `None` on a foreign/missing contract (the contract field is
/// REQUIRED here, unlike the tolerant result parsers).
pub fn controls_capability_from_doc(doc: &Value) -> Option<ControlsCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(CONTROLS_CONTRACT_PREFIX) {
        return None;
    }
    let providers = doc
        .get("providers")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(provider_from_capability_doc).collect())
        .unwrap_or_default();
    Some(ControlsCapability {
        contract: contract.to_string(),
        version: s(doc.get("version")).unwrap_or_default(),
        commands: s_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: s_vec(doc.get("mutation_commands")).into_iter().collect(),
        providers,
        dialogs: dialogs_from_doc(doc.get("dialogs")),
        upstream_gaps: s_vec(doc.get("upstream_gaps")),
        notes: s_vec(doc.get("notes")),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `classifyControlsError` result — boundary unavailability or a
/// plugin-side error with verbatim detail.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedControlsError {
    pub reason: ControlsUnavailableReason,
    pub detail: String,
}

/// `classifyControlsError` — boundary codes map via the shared table
/// plus `session_unreachable` (the plugin could not reach the herdr
/// session → `unreachable`, same rule as conversations.ts);
/// plugin-side `kind` values (`requires_interactive_input`,
/// `stale_generation`, `agent_not_found`, `timeout`,
/// `unsupported_launch_option`, `unsafe_agent_argument`,
/// `no_agent_session`, `resume_session_mismatch`, `usage`, …) stay
/// `error` with the plugin's own wording — nothing is fabricated.
pub fn classify_controls_error(code: &str, detail: &str) -> ClassifiedControlsError {
    let boundary = plugin_boundary_reason(code).or(if code == "session_unreachable" {
        Some(crate::git::PluginBoundaryReason::Unreachable)
    } else {
        None
    });
    let reason = match boundary {
        Some(crate::git::PluginBoundaryReason::NotInstalled) => {
            ControlsUnavailableReason::NotInstalled
        }
        Some(crate::git::PluginBoundaryReason::Disabled) => ControlsUnavailableReason::Disabled,
        Some(crate::git::PluginBoundaryReason::Incompatible) => {
            ControlsUnavailableReason::Incompatible
        }
        Some(crate::git::PluginBoundaryReason::Unreachable) => {
            ControlsUnavailableReason::Unreachable
        }
        None => ControlsUnavailableReason::Error,
    };
    ClassifiedControlsError {
        reason,
        detail: detail.to_string(),
    }
}

/// `errorText` — the surface's honest failure text: classified
/// reason + plugin detail verbatim (no `[kind]`/`(hint)` extras —
/// the TS controls surface does not read `error.fields`).
pub fn controls_error_text(classified: &ClassifiedControlsError) -> String {
    let mut text = classified.reason.as_str().to_string();
    if !classified.detail.is_empty() {
        text.push_str(" — ");
        text.push_str(&classified.detail);
    }
    text
}

/// `badOutput(command)` — the TS parse-miss error text; the view
/// layer classifies it as `plugin_bad_output` (→ `incompatible`).
pub fn bad_output(command: &str) -> String {
    format!("controls plugin returned an unrecognized {command} document")
}

/* --------------------- generation guards (pure) ----------------------- */

/// `ControlsExpect` — `--expect-*` guards derived from the live
/// snapshot agent record. Fields herdr does not report stay absent —
/// never fabricated.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsExpect {
    pub pane: Option<String>,
    pub state_seq: Option<i64>,
    pub agent_session: Option<String>,
}

/// `controlsExpectFromAgent` — pane id + integer `state_change_seq`
/// + non-empty `agent_session.value`.
pub fn controls_expect_from_agent(agent: &AgentInfo) -> ControlsExpect {
    let state_seq = agent.state_change_seq.as_ref().and_then(|n| {
        if n.is_i64() {
            n.as_i64()
        } else if n.is_u64() {
            n.as_u64().and_then(|v| i64::try_from(v).ok())
        } else {
            None
        }
    });
    ControlsExpect {
        pane: agent.pane_id.clone().filter(|p| !p.is_empty()),
        state_seq,
        agent_session: agent
            .agent_session
            .as_ref()
            .and_then(|s| s.value.clone())
            .filter(|v| !v.is_empty()),
    }
}

fn expect_args(expect: Option<&ControlsExpect>) -> Vec<String> {
    let Some(expect) = expect else {
        return Vec::new();
    };
    let mut args = Vec::new();
    if let Some(pane) = expect.pane.as_deref().filter(|p| !p.is_empty()) {
        args.push("--expect-pane".to_string());
        args.push(pane.to_string());
    }
    if let Some(seq) = expect.state_seq {
        args.push("--expect-state-seq".to_string());
        args.push(seq.to_string());
    }
    if let Some(session) = expect.agent_session.as_deref().filter(|s| !s.is_empty()) {
        args.push("--expect-agent-session".to_string());
        args.push(session.to_string());
    }
    args
}

/* --------------------------- argv builders (pure) --------------------- */

/// `AGENT_NAME_PATTERN` — herdr agent name rules.
fn valid_agent_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase()) {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

/// `SLASH_COMMAND_PATTERN` on the normalized (leading-`/`) name.
pub fn controls_slash_command_valid(command: &str) -> bool {
    let name = if command.starts_with('/') {
        command.to_string()
    } else {
        format!("/{command}")
    };
    let body = &name[1..];
    let bytes = body.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn wait_flags(
    wait: bool,
    wait_until: &[String],
    timeout_ms: Option<u64>,
    wait_timeout_ms: Option<u64>,
) -> Vec<String> {
    let mut args = Vec::new();
    if wait {
        args.push("--wait".to_string());
    }
    for status in wait_until {
        if !status.is_empty() {
            args.push("--wait-until".to_string());
            args.push(status.clone());
        }
    }
    if let Some(ms) = timeout_ms {
        args.push("--timeout-ms".to_string());
        args.push(ms.to_string());
    }
    if let Some(ms) = wait_timeout_ms {
        args.push("--wait-timeout-ms".to_string());
        args.push(ms.to_string());
    }
    args
}

/// `controlsCommandArgs` — `command <target> <slash-command>
/// [args...] [--wait] [--wait-until STATUS]... [--timeout-ms MS]` +
/// `--expect-*` guards. The command name is normalized to a leading
/// `/`; args are separate argv elements.
pub fn controls_command_args(opts: &ControlsCommandOpts) -> Vec<String> {
    let name = if opts.command.starts_with('/') {
        opts.command.clone()
    } else {
        format!("/{}", opts.command)
    };
    let mut args = vec!["command".to_string(), opts.target.clone(), name];
    for arg in &opts.args {
        if !arg.is_empty() {
            args.push(arg.clone());
        }
    }
    args.extend(wait_flags(
        opts.wait,
        &opts.wait_until,
        opts.timeout_ms,
        None,
    ));
    args.extend(expect_args(opts.expect.as_ref()));
    args
}

/// Options for [`controls_command_args`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsCommandOpts {
    pub target: String,
    pub command: String,
    pub args: Vec<String>,
    pub wait: bool,
    pub wait_until: Vec<String>,
    pub timeout_ms: Option<u64>,
    pub expect: Option<ControlsExpect>,
}

/// `controlsWaitArgs` — `wait <target> [--until STATUS]...
/// [--timeout-ms MS]` + `--expect-*` guards. `wait` is non-mutating
/// per the contract — no `--wait` flag.
pub fn controls_wait_args(opts: &ControlsWaitOpts) -> Vec<String> {
    let mut args = vec!["wait".to_string(), opts.target.clone()];
    for status in &opts.until {
        if !status.is_empty() {
            args.push("--until".to_string());
            args.push(status.clone());
        }
    }
    if let Some(ms) = opts.timeout_ms {
        args.push("--timeout-ms".to_string());
        args.push(ms.to_string());
    }
    args.extend(expect_args(opts.expect.as_ref()));
    args
}

/// Options for [`controls_wait_args`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsWaitOpts {
    pub target: String,
    pub until: Vec<String>,
    pub timeout_ms: Option<u64>,
    pub expect: Option<ControlsExpect>,
}

/// `controlsInterruptArgs` — `interrupt <target> [--key KEY]...` +
/// `--expect-*` guards. Empty `keys` emits no flags — the plugin
/// default is `["esc"]`. PTY-level key injection, never a structured
/// interrupt.
pub fn controls_interrupt_args(opts: &ControlsInterruptOpts) -> Vec<String> {
    let mut args = vec!["interrupt".to_string(), opts.target.clone()];
    for key in &opts.keys {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            args.push("--key".to_string());
            args.push(trimmed.to_string());
        }
    }
    args.extend(expect_args(opts.expect.as_ref()));
    args
}

/// Options for [`controls_interrupt_args`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsInterruptOpts {
    pub target: String,
    pub keys: Vec<String>,
    pub expect: Option<ControlsExpect>,
}

/// `controlsStartArgs` — `start <pane_id> --agent <kind> [launch
/// options] [--wait] [--wait-until STATUS]... [--wait-timeout-ms
/// MS]`. `Err` carries the TS throw message verbatim (the view
/// layer classifies it as `error — <msg>`).
pub fn controls_start_args(opts: &ControlsStartOpts) -> Result<Vec<String>, String> {
    let mut args = vec![
        "start".to_string(),
        opts.pane_id.clone(),
        "--agent".to_string(),
        opts.agent.clone(),
    ];
    if let Some(name) = opts.name.as_deref().filter(|n| !n.is_empty()) {
        if !valid_agent_name(name) {
            return Err(format!(
                "agent name must match [a-z][a-z0-9_-]{{0,31}} (herdr rules), got: {name}"
            ));
        }
        args.push("--name".to_string());
        args.push(name.to_string());
    }
    if let Some(model) = opts.model.as_deref().filter(|m| !m.is_empty()) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(reasoning) = opts.reasoning.as_deref().filter(|r| !r.is_empty()) {
        args.push("--reasoning".to_string());
        args.push(reasoning.to_string());
    }
    if let Some(mode) = opts.permission_mode.as_deref().filter(|m| !m.is_empty()) {
        args.push("--permission-mode".to_string());
        args.push(mode.to_string());
    }
    let resume = opts.resume.as_deref().filter(|r| !r.is_empty());
    let resume_from = opts.resume_from.as_deref().filter(|r| !r.is_empty());
    if resume.is_some() && resume_from.is_some() {
        // The contract accepts at most one of --resume / --resume-from.
        return Err("start accepts at most one of resume value or resume-from target".to_string());
    }
    if let Some(resume) = resume {
        args.push("--resume".to_string());
        args.push(resume.to_string());
    }
    if let Some(resume_from) = resume_from {
        args.push("--resume-from".to_string());
        args.push(resume_from.to_string());
    }
    // agent.start timeout bounds (plugin cli.ts): (3000, 300000].
    if let Some(ms) = opts.timeout_ms {
        if ms > 3000 && ms <= 300_000 {
            args.push("--timeout-ms".to_string());
            args.push(ms.to_string());
        }
    }
    // The wait tail carries only wait/wait-until/wait-timeout-ms —
    // the launch timeout was already handled above.
    args.extend(wait_flags(
        opts.wait,
        &opts.wait_until,
        None,
        opts.wait_timeout_ms,
    ));
    Ok(args)
}

/// Options for [`controls_start_args`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsStartOpts {
    pub pane_id: String,
    pub agent: String,
    pub name: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub permission_mode: Option<String>,
    pub resume: Option<String>,
    pub resume_from: Option<String>,
    pub timeout_ms: Option<u64>,
    pub wait: bool,
    pub wait_until: Vec<String>,
    pub wait_timeout_ms: Option<u64>,
}

/* ---------------------------- capability ------------------------------ */

/// `capabilityOk` — the refresh-chain gate: contract prefix plus the
/// required `commands` entries. Returns `(contract, version)`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(CONTROLS_CONTRACT_PREFIX) {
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

/// `CapabilityLookup` — the TS `cap: ControlsCapability | null |
/// undefined` shape used by the gating helpers.
pub type CapabilityLookup<'a> = Option<Option<&'a ControlsCapability>>;

/// `controlsSupports` — true when the host advertises a top-level
/// `command`; `None` cap = probing, `Some(None)` = unsupported.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `controlsSupportsMutation` — mutation gating. A mutation is
/// offered only when ALL hold: the command is in the local
/// `CONTROLS_MUTATION_COMMANDS` allowlist, the contract advertises it
/// in `mutation_commands`, AND it appears in the flat `commands`
/// list. Unlike secrets there is NO escape when `mutation_commands`
/// is unadvertised — membership is required unconditionally.
/// `None` cap = still probing.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    let cap = match cap {
        None => return None,
        Some(None) => return Some(false),
        Some(Some(cap)) => cap,
    };
    if !CONTROLS_MUTATION_COMMANDS.contains(&command) {
        return Some(false);
    }
    Some(cap.mutation_commands.contains(command) && cap.commands.contains(command))
}

/// `controlsProvider` — provider launch/command table entry for a
/// kind; `None` when unlisted.
pub fn controls_provider<'a>(
    cap: CapabilityLookup<'a>,
    kind: Option<&str>,
) -> Option<&'a ControlsProvider> {
    let cap = cap??;
    let kind = kind.filter(|k| !k.is_empty())?;
    cap.providers.iter().find(|p| p.id == kind)
}

/* ------------------------------ store --------------------------------- */

/// `ControlsStore` — the per-machine status projections plus the
/// refresh dedup and the `controlsCapability` probe cache (30 s ok /
/// 10 s err) with its own inflight dedup — the TS module-level
/// `capabilityCache`/`capabilityInflight`.
#[derive(Debug, Default)]
pub struct ControlsStore {
    states: HashMap<String, ControlsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
    /// Capability probe documents keyed by machine with fetch
    /// timestamps — the TS `capabilityCache` TTLs.
    capabilities: HashMap<String, (Option<ControlsCapability>, u64)>,
    /// Machines with a `controlsCapability` probe in flight.
    capability_inflight: HashSet<String>,
}

impl ControlsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getControlsState` — `None` is the TS `EMPTY` projection
    /// (`{kind:"loading"}`).
    pub fn state(&self, machine: &str) -> Option<&ControlsMachineState> {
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

    /// `refreshControls` step 0 — the TS inflight dedup plus the
    /// "reset to loading unless already ready" transition. Returns
    /// `false` when a refresh is in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let was_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(ControlsMachineStatus::Ready { .. })
        );
        if !was_ready {
            self.states.insert(
                machine.to_string(),
                ControlsMachineState {
                    status: Some(ControlsMachineStatus::Loading),
                },
            );
        }
        true
    }

    /// Refresh settled — release the inflight slot.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    /// `setState(unavailable)` — a boundary/plugin-list verdict. The
    /// TS `ControlsMachineState` carries no capability, so nothing is
    /// retained across paths.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: ControlsUnavailableReason,
        detail: Option<String>,
    ) {
        self.states.insert(
            machine.to_string(),
            ControlsMachineState {
                status: Some(ControlsMachineStatus::Unavailable { reason, detail }),
            },
        );
    }

    /// The outer `catch` of `refreshControls` — `unavailable` with
    /// the classified reason/detail.
    pub fn apply_refresh_failed(&mut self, machine: &str, classified: &ClassifiedControlsError) {
        self.states.insert(
            machine.to_string(),
            ControlsMachineState {
                status: Some(ControlsMachineStatus::Unavailable {
                    reason: classified.reason,
                    detail: Some(classified.detail.clone()),
                }),
            },
        );
    }

    /// `setState(ready …)` after `capabilityOk`.
    pub fn apply_ready(&mut self, machine: &str, contract: String, version: String) {
        self.states.insert(
            machine.to_string(),
            ControlsMachineState {
                status: Some(ControlsMachineStatus::Ready { contract, version }),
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
    /// `None` also covers the TS `undefined` probing state: the view
    /// distinguishes "never probed" from "cached failure" via
    /// `capability_state`.
    pub fn cached_capability(
        &self,
        machine: &str,
        now_ms: u64,
    ) -> Option<Option<ControlsCapability>> {
        let (cap, at) = self.capabilities.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        (now_ms.saturating_sub(*at) < ttl).then(|| cap.clone())
    }

    /// Whether a probe verdict exists at all (the TS `cap !==
    /// undefined` gate — cached entries count even when expired; the
    /// surface re-probes on expiry).
    pub fn capability_known(&self, machine: &str) -> bool {
        self.capabilities.contains_key(machine)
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
    pub fn cache_capability(
        &mut self,
        machine: &str,
        cap: Option<ControlsCapability>,
        now_ms: u64,
    ) {
        self.capabilities.insert(machine.to_string(), (cap, now_ms));
    }
}

/* ------------------------- dialog view state -------------------------- */

/// `dialog` union — which operation form is open. The TS keeps one
/// dialog at a time; `wait` is non-mutating but shares the same
/// modal slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlsDialogKind {
    Command,
    Interrupt,
    Wait,
    Start,
}

/// `LastOutcome` — the shared result card under the sections.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlsOutcome {
    Ok(Box<ControlsOperationResult>),
    Error(String),
}

/// Shared `useMutationRun` tail for the operation dialogs — busy
/// flag plus the inline error text (the dialog stays open on
/// failure; the TS `run` catch sets both `error` and the outcome).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsRunState {
    pub busy: bool,
    pub error: Option<String>,
}

/// `CommandDialog` form state — reset on open like the TS
/// `useEffect([open])`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsCommandForm {
    pub run: ControlsRunState,
    pub command: String,
    pub args_text: String,
    pub wait: bool,
    /// `"__default__"` or an `AGENT_STATUSES` word.
    pub until: String,
    pub timeout: String,
}

impl ControlsCommandForm {
    pub fn reset(&mut self) {
        *self = Self {
            until: WAIT_UNTIL_DEFAULT.to_string(),
            ..Self::default()
        };
    }
}

/// `InterruptDialog` form state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsInterruptForm {
    pub run: ControlsRunState,
    pub keys_text: String,
}

/// `WaitDialog` form state (non-mutating).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsWaitForm {
    pub run: ControlsRunState,
    pub until: String,
    pub timeout: String,
}

impl ControlsWaitForm {
    pub fn reset(&mut self) {
        *self = Self {
            until: WAIT_UNTIL_DEFAULT.to_string(),
            ..Self::default()
        };
    }
}

/// `StartDialog` form state — reset on open; `kind` defaults to the
/// first provider id (the TS `providerIds[0] ?? ""`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ControlsStartForm {
    pub run: ControlsRunState,
    pub pane_id: String,
    /// Provider id, `"__custom__"`, or `""`.
    pub kind: String,
    pub custom_kind: String,
    pub name: String,
    pub model: String,
    pub reasoning: String,
    /// `""` (provider default) or a permission-mode key.
    pub permission_mode: String,
    pub resume_value: String,
    /// `""` or a pane_id (`--resume-from` target).
    pub resume_from: String,
    pub timeout_ms: String,
    pub wait: bool,
    pub until: String,
}

impl ControlsStartForm {
    pub fn reset(&mut self, first_provider: Option<&str>) {
        *self = Self {
            kind: first_provider.unwrap_or_default().to_string(),
            until: WAIT_UNTIL_DEFAULT.to_string(),
            ..Self::default()
        };
    }

    /// `agentKind` — `kind === "__custom__" ? customKind.trim() :
    /// kind` verbatim (including the empty-providers edge where the
    /// free-text path stays unreachable, matching the TS).
    pub fn agent_kind(&self) -> String {
        if self.kind == "__custom__" {
            self.custom_kind.trim().to_string()
        } else {
            self.kind.clone()
        }
    }

    /// `bothResume`.
    pub fn both_resume(&self) -> bool {
        !self.resume_value.trim().is_empty() && !self.resume_from.is_empty()
    }

    /// `canSubmit` — `paneId !== "" && agentKind !== "" &&
    /// !bothResume`.
    pub fn can_submit(&self) -> bool {
        !self.pane_id.is_empty() && !self.agent_kind().is_empty() && !self.both_resume()
    }

    /// The `startControlsAgent` options snapshot — trimmed fields,
    /// `""` → `None`, exactly like the TS submit.
    pub fn start_opts(&self) -> ControlsStartOpts {
        ControlsStartOpts {
            pane_id: self.pane_id.clone(),
            agent: self.agent_kind(),
            name: non_empty_trimmed(&self.name),
            model: non_empty_trimmed(&self.model),
            reasoning: non_empty_trimmed(&self.reasoning),
            permission_mode: non_empty(&self.permission_mode),
            resume: non_empty_trimmed(&self.resume_value),
            resume_from: non_empty(&self.resume_from),
            timeout_ms: optional_ms(&self.timeout_ms),
            wait: self.wait,
            wait_until: wait_until_arg(&self.until),
            wait_timeout_ms: None,
        }
    }
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn non_empty(raw: &str) -> Option<String> {
    (!raw.is_empty()).then(|| raw.to_string())
}

/// `optionalMs` — trimmed, finite, `>= 0`; invalid input is
/// silently dropped (`None`), never an error.
pub fn optional_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: f64 = trimmed.parse().ok()?;
    (value.is_finite() && value >= 0.0).then_some(value as u64)
}

/// `waitUntilArg` — `"__default__"` → no flags, else the status.
pub fn wait_until_arg(value: &str) -> Vec<String> {
    if value == WAIT_UNTIL_DEFAULT {
        Vec::new()
    } else {
        vec![value.to_string()]
    }
}

/// `CommandDialog` submit options — `waitUntilArg(until)` +
/// `optionalMs(timeout)`; args split on whitespace like the TS
/// `argsText.trim().split(/\s+/)`.
pub fn command_submit_opts(
    form: &ControlsCommandForm,
    target: &str,
    expect: Option<ControlsExpect>,
) -> ControlsCommandOpts {
    let args_text = form.args_text.trim();
    ControlsCommandOpts {
        target: target.to_string(),
        command: form.command.clone(),
        args: if args_text.is_empty() {
            Vec::new()
        } else {
            args_text.split_whitespace().map(str::to_string).collect()
        },
        wait: form.wait,
        wait_until: wait_until_arg(&form.until),
        timeout_ms: optional_ms(&form.timeout),
        expect,
    }
}

/// `WaitDialog` submit options.
pub fn wait_submit_opts(
    form: &ControlsWaitForm,
    target: &str,
    expect: Option<ControlsExpect>,
) -> ControlsWaitOpts {
    ControlsWaitOpts {
        target: target.to_string(),
        until: wait_until_arg(&form.until),
        timeout_ms: optional_ms(&form.timeout),
        expect,
    }
}

/// `InterruptDialog` submit options — keys split on commas/whitespace
/// like the TS `keysText.split(/[,\s]+/)`.
pub fn interrupt_submit_opts(
    form: &ControlsInterruptForm,
    target: &str,
    expect: Option<ControlsExpect>,
) -> ControlsInterruptOpts {
    ControlsInterruptOpts {
        target: target.to_string(),
        keys: form
            .keys_text
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect(),
        expect,
    }
}

/// One navigable text field of the open operation dialog, in render
/// order — the TS conditional inputs: the command form's three text
/// inputs, interrupt's keys, wait's timeout, and the start form's
/// conditional launch/resume inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlsField {
    CommandCommand,
    CommandArgs,
    CommandTimeout,
    InterruptKeys,
    WaitTimeout,
    StartCustomKind,
    StartName,
    StartModel,
    StartReasoning,
    StartResumeValue,
    StartTimeoutMs,
}

/// `ControlsDialog` — the modal view state mirroring the TS
/// surface's `useState` slots: capability probe, agent selection,
/// the open operation dialog, the shared outcome card and the
/// per-dialog forms.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlsDialog {
    pub machine: String,
    /// `selectedPane` — `None` falls back to the first snapshot
    /// agent (the TS `agents[0]` default).
    pub selected_pane: Option<String>,
    pub dialog: Option<ControlsDialogKind>,
    pub outcome: Option<ControlsOutcome>,
    /// `busyAction` — the inline "Wait now" action.
    pub busy_action: bool,
    /// `cap` probe state — `None` = probing (`undefined`), cached
    /// `Some(None)` = probe failed (`null`), `Some(Some(cap))` = doc.
    /// The view resolves this through `ControlsStore`'s probe cache.
    pub command_form: ControlsCommandForm,
    pub interrupt_form: ControlsInterruptForm,
    pub wait_form: ControlsWaitForm,
    pub start_form: ControlsStartForm,
}

impl ControlsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            selected_pane: None,
            dialog: None,
            outcome: None,
            busy_action: false,
            command_form: ControlsCommandForm {
                until: WAIT_UNTIL_DEFAULT.to_string(),
                ..ControlsCommandForm::default()
            },
            interrupt_form: ControlsInterruptForm::default(),
            wait_form: ControlsWaitForm {
                until: WAIT_UNTIL_DEFAULT.to_string(),
                ..ControlsWaitForm::default()
            },
            start_form: ControlsStartForm {
                until: WAIT_UNTIL_DEFAULT.to_string(),
                ..ControlsStartForm::default()
            },
        }
    }

    /// `setSelectedPane` toggle — clicking the selected row clears
    /// the selection (`current === pane_id ? null : pane_id`).
    pub fn toggle_agent(&mut self, pane_id: &str) {
        self.selected_pane = if self.selected_pane.as_deref() == Some(pane_id) {
            None
        } else {
            Some(pane_id.to_string())
        };
    }

    /// `selectedAgent` — `agents.find(pane_id === selectedPane) ??
    /// agents[0]`.
    pub fn selected_agent<'a>(&self, agents: &'a [AgentInfo]) -> Option<&'a AgentInfo> {
        agents
            .iter()
            .find(|a| a.pane_id.as_deref() == self.selected_pane.as_deref())
            .or_else(|| agents.first())
    }

    /// `controlsProvider(cap, selectedAgent?.agent)` — the provider
    /// row for the selected agent's kind.
    pub fn selected_provider<'a>(
        &self,
        cap: Option<&'a ControlsCapability>,
        agents: &[AgentInfo],
    ) -> Option<&'a ControlsProvider> {
        let agent = self.selected_agent(agents)?;
        controls_provider(cap.map(Some), agent.agent.as_deref())
    }

    /// `mutationsAdvertised` — any of command/interrupt/start in the
    /// advertised `mutation_commands`.
    pub fn mutations_advertised(cap: Option<&ControlsCapability>) -> bool {
        cap.map(|c| {
            CONTROLS_MUTATION_COMMANDS
                .iter()
                .any(|m| c.mutation_commands.contains(*m))
        })
        .unwrap_or(false)
    }

    /// Open one operation dialog — resets its form like the TS
    /// `useEffect([open])` (start defaults `kind` to the first
    /// provider id).
    pub fn open_dialog(&mut self, kind: ControlsDialogKind, cap: Option<&ControlsCapability>) {
        self.dialog = Some(kind);
        match kind {
            ControlsDialogKind::Command => self.command_form.reset(),
            ControlsDialogKind::Interrupt => {
                self.interrupt_form.keys_text.clear();
                self.interrupt_form.run = ControlsRunState::default();
            }
            ControlsDialogKind::Wait => self.wait_form.reset(),
            ControlsDialogKind::Start => {
                let first = cap.and_then(|c| c.providers.first()).map(|p| p.id.as_str());
                self.start_form.reset(first);
            }
        }
    }

    /// `onClose` — close the open dialog (busy dialogs refuse, like
    /// the TS `onOpenChange` guard).
    pub fn close_dialog(&mut self) {
        let busy = match self.dialog {
            Some(ControlsDialogKind::Command) => self.command_form.run.busy,
            Some(ControlsDialogKind::Interrupt) => self.interrupt_form.run.busy,
            Some(ControlsDialogKind::Wait) => self.wait_form.run.busy,
            Some(ControlsDialogKind::Start) => self.start_form.run.busy,
            None => false,
        };
        if !busy {
            self.dialog = None;
        }
    }

    /// The run-state slot for the open dialog (mutable).
    pub fn run_state(&mut self) -> Option<&mut ControlsRunState> {
        match self.dialog {
            Some(ControlsDialogKind::Command) => Some(&mut self.command_form.run),
            Some(ControlsDialogKind::Interrupt) => Some(&mut self.interrupt_form.run),
            Some(ControlsDialogKind::Wait) => Some(&mut self.wait_form.run),
            Some(ControlsDialogKind::Start) => Some(&mut self.start_form.run),
            None => None,
        }
    }

    /// The visible text fields of the open operation dialog in
    /// render order — mirrors the TS conditional inputs. `cap` is
    /// the probe-cache capability document (`None` while probing →
    /// the start form's provider-conditional fields stay hidden,
    /// like the TS `cap` gate on `StartDialog`).
    pub fn field_specs(&self, cap: Option<&ControlsCapability>) -> Vec<ControlsField> {
        let mut fields = Vec::new();
        match self.dialog {
            Some(ControlsDialogKind::Command) => {
                fields.push(ControlsField::CommandCommand);
                fields.push(ControlsField::CommandArgs);
                // The timeout input only renders inside the `wait`
                // block (the TS `{wait ? …}` conditional).
                if self.command_form.wait {
                    fields.push(ControlsField::CommandTimeout);
                }
            }
            Some(ControlsDialogKind::Interrupt) => {
                fields.push(ControlsField::InterruptKeys);
            }
            Some(ControlsDialogKind::Wait) => {
                fields.push(ControlsField::WaitTimeout);
            }
            Some(ControlsDialogKind::Start) => {
                let Some(cap) = cap else {
                    return fields;
                };
                let provider = controls_provider(
                    Some(Some(cap)),
                    Some(self.start_form.agent_kind().as_str()).filter(|k| !k.is_empty()),
                );
                let launch = provider.and_then(|p| p.launch.as_ref());
                // The custom-kind input renders when the provider
                // table is empty (free-text path) or `kind` is the
                // "__custom__" sentinel — the TS `providerIds`
                // conditional plus the second Field.
                if cap.providers.is_empty() || self.start_form.kind == "__custom__" {
                    fields.push(ControlsField::StartCustomKind);
                }
                fields.push(ControlsField::StartName);
                if let Some(launch) = launch {
                    if launch.model {
                        fields.push(ControlsField::StartModel);
                    }
                    if launch.reasoning {
                        fields.push(ControlsField::StartReasoning);
                    }
                }
                // The resume section hides only when a provider is
                // known AND its launch table marks resume unsupported.
                let resume_hidden = launch.is_some_and(|l| !l.resume_supported);
                if !resume_hidden {
                    fields.push(ControlsField::StartResumeValue);
                }
                fields.push(ControlsField::StartTimeoutMs);
            }
            None => {}
        }
        fields
    }

    /// `field_specs` field → its current text.
    pub fn field_text(&self, field: ControlsField) -> &str {
        match field {
            ControlsField::CommandCommand => &self.command_form.command,
            ControlsField::CommandArgs => &self.command_form.args_text,
            ControlsField::CommandTimeout => &self.command_form.timeout,
            ControlsField::InterruptKeys => &self.interrupt_form.keys_text,
            ControlsField::WaitTimeout => &self.wait_form.timeout,
            ControlsField::StartCustomKind => &self.start_form.custom_kind,
            ControlsField::StartName => &self.start_form.name,
            ControlsField::StartModel => &self.start_form.model,
            ControlsField::StartReasoning => &self.start_form.reasoning,
            ControlsField::StartResumeValue => &self.start_form.resume_value,
            ControlsField::StartTimeoutMs => &self.start_form.timeout_ms,
        }
    }

    /// `field_specs` field → mutable slot for edits.
    pub fn field_slot(&mut self, field: ControlsField) -> &mut String {
        match field {
            ControlsField::CommandCommand => &mut self.command_form.command,
            ControlsField::CommandArgs => &mut self.command_form.args_text,
            ControlsField::CommandTimeout => &mut self.command_form.timeout,
            ControlsField::InterruptKeys => &mut self.interrupt_form.keys_text,
            ControlsField::WaitTimeout => &mut self.wait_form.timeout,
            ControlsField::StartCustomKind => &mut self.start_form.custom_kind,
            ControlsField::StartName => &mut self.start_form.name,
            ControlsField::StartModel => &mut self.start_form.model,
            ControlsField::StartReasoning => &mut self.start_form.reasoning,
            ControlsField::StartResumeValue => &mut self.start_form.resume_value,
            ControlsField::StartTimeoutMs => &mut self.start_form.timeout_ms,
        }
    }
}

/// `controlsAgentLabel` — agent display label mirroring
/// `agentDisplayName` precedence.
pub fn controls_agent_label(agent: &AgentInfo) -> String {
    agent
        .display_agent
        .clone()
        .or_else(|| agent.name.clone())
        .or_else(|| agent.agent.clone())
        .or_else(|| agent.title.clone())
        .or_else(|| agent.pane_id.clone())
        .unwrap_or_default()
}

/// `agentStatus` badge mapping for display.
pub fn agent_status_badge(status: &str) -> &'static str {
    match status {
        "working" => "info",
        "blocked" => "warning",
        "done" => "ok",
        _ => "neutral",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.controls/v1";

    fn identity() -> Value {
        json!({
            "host": "macbook",
            "herdr_session": "default",
            "workspace_id": "w1",
            "tab_id": "w1:t1",
            "pane_id": "w1:p1",
            "agent": "claude",
            "agent_session": { "agent": "claude", "kind": "id", "value": "sess-uuid-1" },
            "state_change_seq": 7,
            "agent_status": "idle",
            "interactive_ready": true,
            "launch_pending": false,
        })
    }

    fn agent_info() -> AgentInfo {
        AgentInfo {
            agent: Some("claude".to_string()),
            agent_session: Some(protocol_codec::AgentSessionInfo {
                agent: Some("claude".to_string()),
                kind: Some("id".to_string()),
                source: Some("herdr".to_string()),
                value: Some("sess-uuid-1".to_string()),
                ..Default::default()
            }),
            agent_status: Some("idle".to_string()),
            focused: Some(false),
            name: Some("worker-1".to_string()),
            pane_id: Some("w1:p1".to_string()),
            revision: Some(Number::from(3)),
            state_change_seq: Some(Number::from(7)),
            tab_id: Some("w1:t1".to_string()),
            terminal_id: Some("term-1".to_string()),
            workspace_id: Some("w1".to_string()),
            ..Default::default()
        }
    }

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "capability",
            "plugin": "rebuildup.controls",
            "version": "0.6.0",
            "read_only": false,
            "mutation_commands": ["send", "command", "interrupt", "rename", "start"],
            "commands": ["capability", "send", "command", "wait", "interrupt", "read", "rename", "start"],
            "operations": {
                "send": { "api": "agent.prompt", "pty_level": false },
                "wait": { "api": "agent.wait", "pty_level": false },
                "interrupt": { "api": "agent.send_keys", "pty_level": true },
                "read": { "api": "agent.read", "pty_level": true },
                "rename": { "api": "agent.rename", "pty_level": false },
                "start": { "api": "agent.start", "pty_level": false },
                "command": { "api": "agent.prompt", "pty_level": false },
            },
            "providers": [
                {
                    "id": "claude",
                    "status": "supported",
                    "operations": ["send", "command", "wait", "interrupt", "read", "rename", "start"],
                    "launch": {
                        "model": true,
                        "reasoning": true,
                        "permission_modes": {
                            "supervised": ["--permission-mode", "manual"],
                            "auto-accept-edits": ["--permission-mode", "acceptEdits"],
                            "auto": ["--permission-mode", "auto"],
                            "full-access": ["--permission-mode", "bypassPermissions"],
                        },
                        "resume": "argv template; session kinds: id",
                    },
                    "commands": {
                        "known": ["model", "clear", "compact", "goal"],
                        "fragile": true,
                        "verified": false,
                        "note": "advisory, unverified",
                    },
                    "notes": "uniform agent.* surface",
                },
                {
                    "id": "gemini",
                    "status": "supported",
                    "operations": ["send", "command", "wait", "interrupt", "read", "rename", "start"],
                    "launch": {
                        "model": true,
                        "reasoning": false,
                        "permission_modes": { "supervised": ["--approval-mode", "default"] },
                        "resume": "unsupported",
                    },
                    "commands": { "known": [], "fragile": true, "verified": false, "note": "no verified entries" },
                    "notes": "uniform agent.* surface",
                },
                { "junk": true },
            ],
            "dialogs": {
                "approval": { "status": "unsupported", "reason": "no structured approval API" },
                "interactive_fallback": { "status": "pty_level", "commands": ["interrupt", "read"] },
            },
            "upstream_gaps": ["structured interrupt API"],
            "notes": ["target accepts a herdr agent target"],
            "generated_at": "2026-02-01T00:00:00.000Z",
        })
    }

    fn command_result() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "command",
            "identity": identity(),
            "passthrough": "agent.prompt",
            "command_name": "/model",
            "text": "/model opus",
            "provider": { "kind": "claude", "commands": ["model"], "known_command": true, "note": "advisory" },
            "fragile": true,
            "waited": false,
            "result": { "ok": true },
            "generated_at": "2026-02-01T00:01:00.000Z",
        })
    }

    fn interrupt_result() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "interrupt",
            "identity": identity(),
            "keys": ["esc"],
            "pty_level": true,
            "result": { "ok": true },
        })
    }

    fn wait_result() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "wait",
            "identity": identity(),
            "result": { "agent_status": "idle" },
        })
    }

    fn start_result() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "start",
            "identity": { "agent": "claude", "agent_status": "working", "launch_pending": true, "pane_id": "w1:p1" },
            "launch": {
                "kind": "claude",
                "requested_kind": "claude-code",
                "name": "claude-x1y2",
                "pane_id": "w1:p9",
                "args": ["--model", "opus", "--resume", "sess-uuid-1"],
                "argv": ["claude", "--model", "opus", "--resume", "sess-uuid-1"],
                "applied": { "model": true, "resume": true },
                "resume_source": "agent_session",
            },
            "waited": true,
            "wait": { "agent_status": "idle" },
        })
    }

    /* ------------------------- argv builders ------------------------ */

    #[test]
    fn command_argv_slash_normalized_args_positional_wait_guards() {
        let args = controls_command_args(&ControlsCommandOpts {
            target: "w1:p1".to_string(),
            command: "model".to_string(),
            args: vec!["opus".to_string(), "--fast".to_string()],
            wait: true,
            wait_until: vec!["idle".to_string()],
            timeout_ms: Some(5000),
            expect: Some(ControlsExpect {
                pane: Some("w1:p1".to_string()),
                state_seq: Some(7),
                agent_session: Some("sess-uuid-1".to_string()),
            }),
        });
        assert_eq!(
            args,
            vec![
                "command",
                "w1:p1",
                "/model",
                "opus",
                "--fast",
                "--wait",
                "--wait-until",
                "idle",
                "--timeout-ms",
                "5000",
                "--expect-pane",
                "w1:p1",
                "--expect-state-seq",
                "7",
                "--expect-agent-session",
                "sess-uuid-1",
            ]
        );
        // Already-slashed names pass through verbatim.
        assert_eq!(
            controls_command_args(&ControlsCommandOpts {
                target: "t".to_string(),
                command: "/clear".to_string(),
                ..Default::default()
            }),
            vec!["command", "t", "/clear"]
        );
    }

    #[test]
    fn wait_argv_until_repeat_timeout_guards() {
        assert_eq!(
            controls_wait_args(&ControlsWaitOpts {
                target: "w1:p1".to_string(),
                ..Default::default()
            }),
            vec!["wait", "w1:p1"]
        );
        assert_eq!(
            controls_wait_args(&ControlsWaitOpts {
                target: "w1:p1".to_string(),
                until: vec!["idle".to_string(), "done".to_string()],
                timeout_ms: Some(30000),
                expect: Some(ControlsExpect {
                    pane: Some("w1:p1".to_string()),
                    ..Default::default()
                }),
            }),
            vec![
                "wait",
                "w1:p1",
                "--until",
                "idle",
                "--until",
                "done",
                "--timeout-ms",
                "30000",
                "--expect-pane",
                "w1:p1",
            ]
        );
    }

    #[test]
    fn interrupt_argv_key_repeatable_empty_is_default() {
        assert_eq!(
            controls_interrupt_args(&ControlsInterruptOpts {
                target: "w1:p1".to_string(),
                ..Default::default()
            }),
            vec!["interrupt", "w1:p1"]
        );
        assert_eq!(
            controls_interrupt_args(&ControlsInterruptOpts {
                target: "w1:p1".to_string(),
                keys: vec!["esc".to_string(), "ctrl+c".to_string()],
                ..Default::default()
            }),
            vec!["interrupt", "w1:p1", "--key", "esc", "--key", "ctrl+c"]
        );
        assert_eq!(
            controls_interrupt_args(&ControlsInterruptOpts {
                target: "w1:p1".to_string(),
                keys: vec!["  ".to_string(), String::new()],
                ..Default::default()
            }),
            vec!["interrupt", "w1:p1"]
        );
    }

    #[test]
    fn start_argv_launch_options_map_to_contract_flags() {
        assert_eq!(
            controls_start_args(&ControlsStartOpts {
                pane_id: "w1:p9".to_string(),
                agent: "claude".to_string(),
                name: Some("claude-x1y2".to_string()),
                model: Some("opus".to_string()),
                reasoning: Some("high".to_string()),
                permission_mode: Some("auto-accept-edits".to_string()),
                resume: Some("sess-uuid-1".to_string()),
                timeout_ms: Some(30000),
                wait: true,
                wait_until: vec!["idle".to_string(), "working".to_string()],
                wait_timeout_ms: Some(60000),
                ..Default::default()
            })
            .unwrap(),
            vec![
                "start",
                "w1:p9",
                "--agent",
                "claude",
                "--name",
                "claude-x1y2",
                "--model",
                "opus",
                "--reasoning",
                "high",
                "--permission-mode",
                "auto-accept-edits",
                "--resume",
                "sess-uuid-1",
                "--timeout-ms",
                "30000",
                "--wait",
                "--wait-until",
                "idle",
                "--wait-until",
                "working",
                "--wait-timeout-ms",
                "60000",
            ]
        );
    }

    #[test]
    fn start_argv_resume_from_and_minimal() {
        assert_eq!(
            controls_start_args(&ControlsStartOpts {
                pane_id: "w1:p9".to_string(),
                agent: "pi".to_string(),
                resume_from: Some("w1:p1".to_string()),
                ..Default::default()
            })
            .unwrap(),
            vec!["start", "w1:p9", "--agent", "pi", "--resume-from", "w1:p1"]
        );
        assert_eq!(
            controls_start_args(&ControlsStartOpts {
                pane_id: "w1:p9".to_string(),
                agent: "codex".to_string(),
                ..Default::default()
            })
            .unwrap(),
            vec!["start", "w1:p9", "--agent", "codex"]
        );
    }

    #[test]
    fn start_argv_rejects_invalid_name_timeout_dual_resume() {
        assert!(controls_start_args(&ControlsStartOpts {
            pane_id: "p".to_string(),
            agent: "claude".to_string(),
            name: Some("Bad Name".to_string()),
            ..Default::default()
        })
        .unwrap_err()
        .contains("agent name"));
        assert!(controls_start_args(&ControlsStartOpts {
            pane_id: "p".to_string(),
            agent: "claude".to_string(),
            name: Some("a".repeat(40)),
            ..Default::default()
        })
        .unwrap_err()
        .contains("agent name"));
        // timeout bounds (3000, 300000]: out-of-range is dropped.
        assert!(!controls_start_args(&ControlsStartOpts {
            pane_id: "p".to_string(),
            agent: "claude".to_string(),
            timeout_ms: Some(1000),
            ..Default::default()
        })
        .unwrap()
        .contains(&"--timeout-ms".to_string()));
        assert!(controls_start_args(&ControlsStartOpts {
            pane_id: "p".to_string(),
            agent: "claude".to_string(),
            resume: Some("x".to_string()),
            resume_from: Some("w1:p1".to_string()),
            ..Default::default()
        })
        .unwrap_err()
        .contains("at most one"));
    }

    #[test]
    fn expect_guards_derive_from_snapshot_agent() {
        assert_eq!(
            controls_expect_from_agent(&agent_info()),
            ControlsExpect {
                pane: Some("w1:p1".to_string()),
                state_seq: Some(7),
                agent_session: Some("sess-uuid-1".to_string()),
            }
        );
        // Missing generation signals stay absent — never fabricated.
        let bare = AgentInfo {
            agent_status: Some("idle".to_string()),
            focused: Some(false),
            pane_id: Some("w2:p2".to_string()),
            revision: Some(Number::from(1)),
            tab_id: Some("w2:t1".to_string()),
            terminal_id: Some("term-2".to_string()),
            workspace_id: Some("w2".to_string()),
            ..Default::default()
        };
        assert_eq!(
            controls_expect_from_agent(&bare),
            ControlsExpect {
                pane: Some("w2:p2".to_string()),
                state_seq: None,
                agent_session: None,
            }
        );
    }

    /* --------------------------- doc parsers ------------------------ */

    #[test]
    fn capability_parses_providers_launch_dialogs_gaps() {
        let cap = controls_capability_from_doc(&capability_doc()).unwrap();
        assert_eq!(cap.contract, CONTRACT);
        assert_eq!(cap.version, "0.6.0");
        assert!(cap.commands.contains("command"));
        assert!(cap.commands.contains("wait"));
        assert!(cap.commands.contains("interrupt"));
        assert!(cap.commands.contains("start"));
        assert!(cap.mutation_commands.contains("send"));
        assert!(cap.mutation_commands.contains("command"));
        assert_eq!(cap.providers.len(), 2);

        let claude = controls_provider(Some(Some(&cap)), Some("claude")).unwrap();
        let launch = claude.launch.as_ref().unwrap();
        assert!(launch.model);
        assert!(launch.reasoning);
        assert_eq!(
            launch.permission_modes,
            vec![
                "supervised".to_string(),
                "auto-accept-edits".to_string(),
                "auto".to_string(),
                "full-access".to_string(),
            ]
        );
        assert!(launch.resume_supported);
        assert!(launch
            .resume_detail
            .as_deref()
            .unwrap()
            .contains("session kinds: id"));
        assert_eq!(claude.commands, vec!["model", "clear", "compact", "goal"]);
        assert!(claude.commands_fragile);
        assert!(!claude.commands_verified);

        let gemini = controls_provider(Some(Some(&cap)), Some("gemini")).unwrap();
        let gl = gemini.launch.as_ref().unwrap();
        assert!(gl.model);
        assert!(!gl.reasoning);
        assert!(!gl.resume_supported);
        assert_eq!(gl.resume_detail.as_deref(), Some("unsupported"));

        assert!(controls_provider(Some(Some(&cap)), Some("unknown-kind")).is_none());
        assert_eq!(
            cap.dialogs
                .iter()
                .find(|(k, _)| k == "approval")
                .map(|(_, v)| v.as_str()),
            Some("unsupported")
        );
        assert_eq!(
            cap.dialogs
                .iter()
                .find(|(k, _)| k == "interactive_fallback")
                .map(|(_, v)| v.as_str()),
            Some("pty_level")
        );
        assert_eq!(cap.upstream_gaps, vec!["structured interrupt API"]);
    }

    #[test]
    fn capability_rejects_foreign_contracts() {
        assert!(controls_capability_from_doc(&json!({
            "contract": "herdr-plugins.handoff/v1"
        }))
        .is_none());
        assert!(controls_capability_from_doc(&json!({ "contract": CONTRACT })).is_some());
        assert!(controls_capability_from_doc(&json!({})).is_none());
    }

    #[test]
    fn identity_parser_keeps_generation_signals() {
        let identity = controls_identity_from_doc(&identity()).unwrap();
        assert_eq!(identity.pane_id.as_deref(), Some("w1:p1"));
        assert_eq!(identity.agent.as_deref(), Some("claude"));
        assert_eq!(
            identity
                .agent_session
                .as_ref()
                .and_then(|s| s.value.as_deref()),
            Some("sess-uuid-1")
        );
        assert_eq!(identity.state_change_seq, Some(Number::from(7)));
        assert_eq!(identity.agent_status.as_deref(), Some("idle"));
        assert_eq!(identity.interactive_ready, Some(true));
        assert!(controls_identity_from_doc(&Value::Null).is_none());
        assert!(controls_identity_from_doc(&json!("x")).is_none());
    }

    #[test]
    fn result_parser_command_echo_required_fragile_verbatim() {
        let result = controls_result_from_doc(&command_result()).unwrap();
        assert_eq!(result.command, "command");
        assert_eq!(result.command_name.as_deref(), Some("/model"));
        assert_eq!(result.text.as_deref(), Some("/model opus"));
        assert!(result.fragile);
        assert!(!result.pty_level);
        assert_eq!(
            result.provider.as_ref().and_then(|p| p.kind.as_deref()),
            Some("claude")
        );
        assert_eq!(
            result.provider.as_ref().and_then(|p| p.known_command),
            Some(true)
        );
        assert_eq!(
            result
                .identity
                .as_ref()
                .and_then(|i| i.agent_status.as_deref()),
            Some("idle")
        );

        let interrupt = controls_result_from_doc(&interrupt_result()).unwrap();
        assert!(interrupt.pty_level);
        assert_eq!(interrupt.keys, Some(vec!["esc".to_string()]));

        let start = controls_result_from_doc(&start_result()).unwrap();
        let launch = start.launch.as_ref().unwrap();
        assert_eq!(launch.kind.as_deref(), Some("claude"));
        assert_eq!(launch.requested_kind.as_deref(), Some("claude-code"));
        assert!(launch.argv.iter().any(|a| a == "--resume"));
        assert_eq!(
            launch.applied.get("model").and_then(Value::as_bool),
            Some(true)
        );
        assert!(start.waited);

        let wait = controls_result_from_doc(&wait_result()).unwrap();
        assert_eq!(wait.command, "wait");
        assert!(!wait.waited);
    }

    #[test]
    fn result_parser_rejects_foreign_and_missing_echo() {
        assert!(controls_result_from_doc(&json!({
            "contract": "other/v9",
            "command": "wait"
        }))
        .is_none());
        assert!(controls_result_from_doc(&json!({ "contract": CONTRACT })).is_none());
        assert!(
            controls_result_from_doc(&json!({ "contract": CONTRACT, "command": "" })).is_none()
        );
        assert!(controls_result_from_doc(&json!({ "ok": true })).is_none());
    }

    /* ------------------------ capability gating --------------------- */

    #[test]
    fn gating_commands_and_mutations() {
        let cap = controls_capability_from_doc(&capability_doc()).unwrap();
        assert_eq!(supports(Some(Some(&cap)), "command"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "wait"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "interrupt"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "start"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "send"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "nope"), Some(false));

        // Offered mutations pass all three gates.
        assert_eq!(supports_mutation(Some(Some(&cap)), "command"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&cap)), "interrupt"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&cap)), "start"), Some(true));
        // Contract mutations outside the local allowlist never offered.
        assert_eq!(supports_mutation(Some(Some(&cap)), "send"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&cap)), "rename"), Some(false));
        // Reads are never mutations even when advertised.
        assert_eq!(supports_mutation(Some(Some(&cap)), "wait"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&cap)), "read"), Some(false));
        // Probe states.
        assert_eq!(supports_mutation(None, "command"), None);
        assert_eq!(supports_mutation(Some(None), "command"), Some(false));
        assert_eq!(supports(None, "command"), None);
        assert_eq!(supports(Some(None), "command"), Some(false));
    }

    #[test]
    fn mutation_gating_fails_closed_without_mutation_commands() {
        let no_mutations = controls_capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": ["capability", "command", "wait", "interrupt", "start"],
        }))
        .unwrap();
        assert_eq!(
            supports_mutation(Some(Some(&no_mutations)), "command"),
            Some(false)
        );
        assert_eq!(supports(Some(Some(&no_mutations)), "command"), Some(true));
        let partial = controls_capability_from_doc(&json!({
            "contract": CONTRACT,
            "mutation_commands": ["command"],
            "commands": ["capability", "command", "wait", "interrupt", "start"],
        }))
        .unwrap();
        assert_eq!(
            supports_mutation(Some(Some(&partial)), "command"),
            Some(true)
        );
        assert_eq!(
            supports_mutation(Some(Some(&partial)), "interrupt"),
            Some(false)
        );
        assert_eq!(
            supports_mutation(Some(Some(&partial)), "start"),
            Some(false)
        );
    }

    /* ------------------------------ errors -------------------------- */

    #[test]
    fn classify_maps_boundary_codes_and_session_unreachable() {
        assert_eq!(
            classify_controls_error("plugin_not_installed", "x").reason,
            ControlsUnavailableReason::NotInstalled
        );
        assert_eq!(
            classify_controls_error("plugin_disabled", "x").reason,
            ControlsUnavailableReason::Disabled
        );
        for code in [
            "plugin_incompatible",
            "plugin_unsupported_command",
            "plugin_bad_output",
        ] {
            assert_eq!(
                classify_controls_error(code, "x").reason,
                ControlsUnavailableReason::Incompatible
            );
        }
        for code in [
            "plugin_host_unreachable",
            "connect_failed",
            "unreachable",
            "machine_unavailable",
            "session_unreachable",
            "plugin_timeout",
        ] {
            assert_eq!(
                classify_controls_error(code, "x").reason,
                ControlsUnavailableReason::Unreachable
            );
        }
    }

    #[test]
    fn classify_plugin_kinds_stay_error_verbatim() {
        for code in [
            "requires_interactive_input",
            "stale_generation",
            "agent_not_found",
            "agent_blocked",
            "timeout",
            "unsupported_launch_option",
            "unsafe_agent_argument",
            "no_agent_session",
            "resume_session_mismatch",
            "usage",
        ] {
            let classified = classify_controls_error(code, "plugin said no");
            assert_eq!(classified.reason, ControlsUnavailableReason::Error);
            assert_eq!(classified.detail, "plugin said no");
        }
        assert_eq!(
            controls_error_text(&classify_controls_error("usage", "bad flags")),
            "error — bad flags"
        );
        assert_eq!(
            controls_error_text(&classify_controls_error("session_unreachable", "gone")),
            "unreachable — gone"
        );
    }

    #[test]
    fn slash_command_valid_matches_contract_shape() {
        assert!(controls_slash_command_valid("/model"));
        assert!(controls_slash_command_valid("model"));
        assert!(controls_slash_command_valid("/goal"));
        assert!(controls_slash_command_valid("/a-b_c9"));
        assert!(!controls_slash_command_valid(""));
        assert!(!controls_slash_command_valid("model opus"));
        assert!(!controls_slash_command_valid("/9lives"));
        assert!(!controls_slash_command_valid("/model!"));
    }

    /* ------------------------------ store --------------------------- */

    #[test]
    fn store_refresh_lifecycle_and_probe_cache() {
        let mut store = ControlsStore::new();
        // Loading transition + inflight dedup.
        assert!(store.begin_refresh("m1", 1000));
        assert!(!store.begin_refresh("m1", 1001));
        assert_eq!(
            store.state("m1").and_then(|s| s.status.as_ref()),
            Some(&ControlsMachineStatus::Loading)
        );
        store.end_refresh("m1");
        // Ready keeps the status across a non-ready refresh? No —
        // begin_refresh only resets when NOT ready.
        store.apply_ready("m1", CONTRACT.to_string(), "0.6.0".to_string());
        assert!(store.begin_refresh("m1", 2000));
        assert!(matches!(
            store.state("m1").and_then(|s| s.status.as_ref()),
            Some(ControlsMachineStatus::Ready { .. })
        ));
        store.end_refresh("m1");
        // Unavailable paths.
        store.apply_unavailable("m2", ControlsUnavailableReason::NotInstalled, None);
        assert_eq!(
            store.state("m2").and_then(|s| s.status.as_ref()),
            Some(&ControlsMachineStatus::Unavailable {
                reason: ControlsUnavailableReason::NotInstalled,
                detail: None,
            })
        );
        // Probe cache TTLs.
        let cap = controls_capability_from_doc(&capability_doc()).unwrap();
        store.cache_capability("m3", Some(cap.clone()), 10_000);
        assert_eq!(
            store.cached_capability("m3", 10_000 + CAPABILITY_TTL_MS - 1),
            Some(Some(cap.clone()))
        );
        assert_eq!(
            store.cached_capability("m3", 10_000 + CAPABILITY_TTL_MS),
            None
        );
        store.cache_capability("m3", None, 20_000);
        assert_eq!(
            store.cached_capability("m3", 20_000 + CAPABILITY_ERROR_TTL_MS - 1),
            Some(None)
        );
        assert_eq!(
            store.cached_capability("m3", 20_000 + CAPABILITY_ERROR_TTL_MS),
            None
        );
        // Probe inflight dedup.
        assert!(store.begin_capability_probe("m4"));
        assert!(!store.begin_capability_probe("m4"));
        store.end_capability_probe("m4");
        assert!(store.begin_capability_probe("m4"));
        store.end_capability_probe("m4");
        // Prune.
        store.prune(&HashSet::from(["m1".to_string()]));
        assert!(store.state("m2").is_none());
        assert!(store.state("m1").is_some());
    }

    /* --------------------------- view state ------------------------- */

    fn dialog_with_agents() -> (ControlsDialog, Vec<AgentInfo>) {
        let d = ControlsDialog::new("local");
        let mut second = agent_info();
        second.pane_id = Some("w1:p2".to_string());
        second.name = Some("worker-2".to_string());
        (d, vec![agent_info(), second])
    }

    #[test]
    fn selected_agent_falls_back_to_first() {
        let (mut d, agents) = dialog_with_agents();
        assert_eq!(
            d.selected_agent(&agents).and_then(|a| a.pane_id.as_deref()),
            Some("w1:p1")
        );
        d.toggle_agent("w1:p2");
        assert_eq!(
            d.selected_agent(&agents).and_then(|a| a.pane_id.as_deref()),
            Some("w1:p2")
        );
        // Re-click clears → first agent again.
        d.toggle_agent("w1:p2");
        assert_eq!(
            d.selected_agent(&agents).and_then(|a| a.pane_id.as_deref()),
            Some("w1:p1")
        );
    }

    #[test]
    fn open_dialog_resets_forms_and_start_defaults_kind() {
        let (mut d, _agents) = dialog_with_agents();
        let cap = controls_capability_from_doc(&capability_doc()).unwrap();
        d.open_dialog(ControlsDialogKind::Start, Some(&cap));
        assert_eq!(d.start_form.kind, "claude");
        assert_eq!(d.start_form.until, WAIT_UNTIL_DEFAULT);
        d.start_form.name = "typed".to_string();
        d.start_form.custom_kind = "x".to_string();
        d.open_dialog(ControlsDialogKind::Start, Some(&cap));
        assert!(d.start_form.name.is_empty());
        assert!(d.start_form.custom_kind.is_empty());
        assert_eq!(d.start_form.kind, "claude");
        // Command form resets too.
        d.command_form.command = "/model".to_string();
        d.command_form.until = "idle".to_string();
        d.open_dialog(ControlsDialogKind::Command, Some(&cap));
        assert!(d.command_form.command.is_empty());
        assert_eq!(d.command_form.until, WAIT_UNTIL_DEFAULT);
    }

    #[test]
    fn start_form_guards_and_opts() {
        let cap = controls_capability_from_doc(&capability_doc()).unwrap();
        let mut d = ControlsDialog::new("local");
        d.open_dialog(ControlsDialogKind::Start, Some(&cap));
        // canSubmit needs pane + kind.
        assert!(!d.start_form.can_submit());
        d.start_form.pane_id = "w1:p9".to_string();
        assert!(d.start_form.can_submit());
        // Dual resume blocks submit.
        d.start_form.resume_value = "sess".to_string();
        d.start_form.resume_from = "w1:p1".to_string();
        assert!(d.start_form.both_resume());
        assert!(!d.start_form.can_submit());
        d.start_form.resume_from.clear();
        // __custom__ resolves trimmed customKind.
        d.start_form.kind = "__custom__".to_string();
        d.start_form.custom_kind = "  pi-code  ".to_string();
        assert_eq!(d.start_form.agent_kind(), "pi-code");
        let opts = d.start_form.start_opts();
        assert_eq!(opts.agent, "pi-code");
        assert_eq!(opts.resume, Some("sess".to_string()));
        assert_eq!(opts.resume_from, None);
        // Invalid ms silently dropped.
        d.start_form.timeout_ms = "abc".to_string();
        assert_eq!(d.start_form.start_opts().timeout_ms, None);
        d.start_form.timeout_ms = "2500".to_string();
        assert_eq!(d.start_form.start_opts().timeout_ms, Some(2500));
    }

    #[test]
    fn submit_opts_split_and_trim_like_ts() {
        let mut form = ControlsCommandForm {
            command: "model".to_string(),
            args_text: "  opus   --fast  ".to_string(),
            wait: true,
            until: "working".to_string(),
            timeout: "5000".to_string(),
            ..Default::default()
        };
        let opts = command_submit_opts(&form, "w1:p1", None);
        assert_eq!(opts.args, vec!["opus".to_string(), "--fast".to_string()]);
        assert_eq!(opts.wait_until, vec!["working".to_string()]);
        assert_eq!(opts.timeout_ms, Some(5000));
        // __default__ emits nothing.
        form.until = WAIT_UNTIL_DEFAULT.to_string();
        form.timeout = "".to_string();
        let opts = command_submit_opts(&form, "w1:p1", None);
        assert!(opts.wait_until.is_empty());
        assert_eq!(opts.timeout_ms, None);
        // Interrupt keys split on commas/whitespace.
        let form = ControlsInterruptForm {
            keys_text: "esc, ctrl+c  enter".to_string(),
            ..Default::default()
        };
        let opts = interrupt_submit_opts(&form, "w1:p1", None);
        assert_eq!(
            opts.keys,
            vec!["esc".to_string(), "ctrl+c".to_string(), "enter".to_string()]
        );
    }

    #[test]
    fn mutations_advertised_and_provider_lookup() {
        let cap = controls_capability_from_doc(&capability_doc()).unwrap();
        assert!(ControlsDialog::mutations_advertised(Some(&cap)));
        let no_mut = controls_capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": ["command", "wait", "interrupt", "start"],
        }))
        .unwrap();
        assert!(!ControlsDialog::mutations_advertised(Some(&no_mut)));
        assert!(!ControlsDialog::mutations_advertised(None));
        // selected_provider follows the agent's `agent` kind.
        let (d, agents) = dialog_with_agents();
        assert_eq!(
            d.selected_provider(Some(&cap), &agents)
                .map(|p| p.id.as_str()),
            Some("claude")
        );
    }

    #[test]
    fn agent_label_precedence() {
        let agent = AgentInfo {
            display_agent: Some("Claude (display)".to_string()),
            name: Some("worker-1".to_string()),
            agent: Some("claude".to_string()),
            title: Some("t".to_string()),
            pane_id: Some("w1:p1".to_string()),
            ..Default::default()
        };
        assert_eq!(controls_agent_label(&agent), "Claude (display)");
        let bare = AgentInfo {
            pane_id: Some("w1:p9".to_string()),
            ..Default::default()
        };
        assert_eq!(controls_agent_label(&bare), "w1:p9");
    }
}
