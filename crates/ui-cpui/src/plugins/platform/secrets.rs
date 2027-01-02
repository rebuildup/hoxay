//! Secrets surface state layer (issue #454; CPUI leg of issue
//! #939) — the Rust port of `src/shell/plugins/platform/secrets.ts`, mirroring the
//! `machines.rs`/`mcp.rs` staged-reference pattern.
//!
//! `rebuildup.secrets` on each target host resolves declared env
//! bindings against the Infisical provider and routes resolved
//! values to exactly two sinks: a wrapped child's environment
//! (`run`) and herdr surface creation `env` params (`inject`) —
//! contract `herdr-plugins.secrets/v1`, pinned at
//! rebuildup/hoxay-plugins@d23205af (v0.9.0). VALUE GUARANTEE
//! (ADR-0027): no command in this contract ever returns, logs,
//! persists, or places in argv a resolved secret value; `resolve`
//! is metadata-only. Every parser below drops any field that could
//! carry a value, and mutation results render `env_names` (names
//! only) and surface ids.
//!
//! Consumed commands: `capability` (the eager per-machine read —
//! provider block, binding declarations, invalid_bindings,
//! config_warnings), `resolve --binding <name>...` (metadata-only
//! preview; exits 1 on unresolved bindings while still printing
//! the full report — per-binding statuses render verbatim),
//! `run --binding ... -- <cmd>` and `inject --binding ...
//! --surface <kind>` (mutations behind explicit confirmation).
//! `config` is advertised but never invoked.
//!
//! Like the sibling stores this is pure state: `plugin_call` frame
//! issuance stays in the view/host (#940). The TS module-level
//! `states`/`inflight` pair keyed by machine is [`SecretsStore`];
//! the surface-local `useState` slots (selection, probe, resolve
//! report, mutation form state) are fixture props on the view.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

pub const SECRETS_PLUGIN_ID: &str = "rebuildup.secrets";
pub const SECRETS_CONTRACT_PREFIX: &str = "herdr-plugins.secrets/";

/// Commands this surface requires for the read side (`capabilityOk`).
pub const REQUIRED_COMMANDS: &[&str] = &["capability", "resolve", "run", "inject", "config"];

/// Mutation commands this surface may invoke — both are side
/// effects. There is deliberately NO `config` mutation and no
/// eval/emit command — the contract has none.
pub const SECRETS_MUTATION_COMMANDS: &[&str] = &["run", "inject"];

/// `secretsCapability` cache TTLs — 30s on success, 10s on failure.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;

/* ------------------------- error classification ----------------------- */

/// Boundary-level unavailability (ADR-0011 §10) plus the plugin-side
/// `error` fallback — verbatim plugin kinds stay `error` with their
/// detail, never relabelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl SecretsUnavailableReason {
    /// The wire word — `errorText`/status lines render it verbatim.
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
            Self::NotInstalled => "secrets plugin not installed",
            Self::Disabled => "secrets plugin disabled",
            Self::Incompatible => "secrets contract incompatible",
            Self::Unreachable => "secrets host unreachable",
            Self::Error => "secrets unavailable",
        }
    }
}

/// `classifySecretsError` result — the classified reason plus the
/// plugin's structured `error.kind`/`error.hint` carried across the
/// bridge in `ApiError.fields` (verbatim; never invented).
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsError {
    pub reason: SecretsUnavailableReason,
    pub detail: String,
    /// `secretsErrorKind` — the contract's real classification
    /// (`resolution_failed`, `config_error`, …) or `None`.
    pub kind: Option<String>,
    /// `secretsErrorHint` — the plugin's structured hint or `None`.
    pub hint: Option<String>,
}

/// `classifySecretsError` — boundary codes map to unavailable
/// reasons; every plugin-side failure stays `error` with verbatim
/// detail. `kind`/`hint` are the `ApiError.fields` extras the host
/// lifts off the bridge error (`None` when absent).
pub fn classify_secrets_error(
    code: &str,
    detail: &str,
    kind: Option<&str>,
    hint: Option<&str>,
) -> SecretsError {
    let reason = match plugin_boundary_reason(code) {
        Some(PluginBoundaryReason::NotInstalled) => SecretsUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => SecretsUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => SecretsUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => SecretsUnavailableReason::Unreachable,
        None => SecretsUnavailableReason::Error,
    };
    SecretsError {
        reason,
        detail: detail.to_string(),
        kind: kind.map(str::to_string),
        hint: hint.map(str::to_string),
    }
}

/// `errorText` — `"{reason}[ — {detail}][ [{kind}]][ ({hint})]"`.
pub fn error_text(error: &SecretsError) -> String {
    let mut base = error.reason.as_str().to_string();
    if !error.detail.is_empty() {
        base.push_str(&format!(" — {}", error.detail));
    }
    if let Some(kind) = &error.kind {
        base.push_str(&format!(" [{kind}]"));
    }
    if let Some(hint) = &error.hint {
        base.push_str(&format!(" ({hint})"));
    }
    base
}

/* ------------------------------ model --------------------------------- */

/// `provider.cli` — infisical binary detection (version output only).
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsCliInfo {
    pub bin: Option<String>,
    pub available: bool,
    pub version: Option<String>,
    /// Sanitized detail (e.g. exit code) — never provider output.
    pub detail: Option<String>,
}

/// `provider.reachability` — `not_checked` until `capability --probe`.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsReachability {
    pub status: String,
    pub detail: Option<String>,
}

/// `provider` block of the capability document.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsProvider {
    pub name: Option<String>,
    pub domain: Option<String>,
    pub cli: Option<SecretsCliInfo>,
    pub project_id_configured: bool,
    pub reachability: Option<SecretsReachability>,
}

/// One declared binding — metadata only (name/env/ref/projectId).
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsBinding {
    pub name: String,
    pub env: Option<String>,
    pub refr: Option<String>,
    pub project_id: Option<String>,
}

/// One `invalid_bindings[]` entry (`{name, error}` upstream).
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsInvalidBinding {
    pub name: String,
    pub error: Option<String>,
}

/// Parsed `capability` document. Every value is a declaration or
/// diagnostic — the document cannot carry a secret value by
/// contract, and the parser drops unknown fields anyway.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub version: String,
    pub plugin: Option<String>,
    pub provider: Option<SecretsProvider>,
    pub bindings: Vec<SecretsBinding>,
    pub invalid_bindings: Vec<SecretsInvalidBinding>,
    pub config_warnings: Vec<String>,
    pub commands: HashSet<String>,
    /// Present only on plugin >= v0.2.0; empty set when unadvertised.
    pub mutation_commands: HashSet<String>,
    pub generated_at: Option<String>,
}

/// One `resolve`/`run`/`inject` per-binding report row.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsBindingReport {
    pub name: String,
    pub env: Option<String>,
    pub refr: Option<String>,
    /// resolved | unresolved | provider_unreachable | auth_missing |
    /// provider_error | config_error — verbatim, never guessed.
    pub status: String,
    pub detail: Option<String>,
}

/// `resolve` document — metadata-only; there is no value field.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsResolveReport {
    pub ok: bool,
    pub bindings: Vec<SecretsBindingReport>,
    pub generated_at: Option<String>,
}

/// `inject` success document — ids and env NAMES only, never values.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsInjectResult {
    pub surface: Option<String>,
    pub pane_id: Option<String>,
    pub tab_id: Option<String>,
    pub workspace_id: Option<String>,
    /// Injected env var names — the contract guarantees names only.
    pub env_names: Vec<String>,
}

/// Options for the `inject` mutation (contract flag mapping).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecretsInjectOptions {
    /// `workspace` | `tab` | `pane` — the contract `--surface` value.
    pub surface: String,
    pub workspace_id: Option<String>,
    pub target_pane_id: Option<String>,
    /// `right` | `down`.
    pub direction: Option<String>,
    pub cwd: Option<String>,
    pub label: Option<String>,
    pub focus: bool,
    pub ratio: Option<f64>,
}

/// `SecretsMachineStatus` — the store's per-machine status union.
#[derive(Debug, Clone, PartialEq)]
pub enum SecretsMachineStatus {
    Loading,
    Ready {
        contract: String,
        version: String,
    },
    Unavailable {
        reason: SecretsUnavailableReason,
        detail: Option<String>,
    },
}

/// `SecretsMachineState` — one machine's store row.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsMachineState {
    pub status: SecretsMachineStatus,
    /// Latest parsed `capability` document; `None` until the first
    /// success — RETAINED across `unavailable` transitions so the
    /// surface can render "(showing last known capability)".
    pub capability: Option<SecretsCapability>,
    /// Classified failure detail when the last capability fetch
    /// failed (`capabilityError`).
    pub capability_error: Option<String>,
}

/* --------------------------- doc parsers ------------------------------ */

fn s(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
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

/// Contract guard shared by `resolve`/`inject`: foreign contracts
/// reject; an absent `contract` field is allowed.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(SECRETS_CONTRACT_PREFIX),
    }
}

/// `bindingFromDoc` — `None` without a non-empty `name`.
fn binding_from_doc(raw: Option<&Value>) -> Option<SecretsBinding> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    let name = s(raw.get("name"))?;
    if name.is_empty() {
        return None;
    }
    Some(SecretsBinding {
        name,
        env: s(raw.get("env")),
        refr: s(raw.get("ref")),
        project_id: s(raw.get("projectId")),
    })
}

/// `invalidBindingFromDoc`.
fn invalid_binding_from_doc(raw: Option<&Value>) -> Option<SecretsInvalidBinding> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    let name = s(raw.get("name"))?;
    if name.is_empty() {
        return None;
    }
    Some(SecretsInvalidBinding {
        name,
        error: s(raw.get("error")),
    })
}

/// `bindingReportFromDoc` — requires non-empty `name`/`status`.
/// NOTE: any `value`/`env_value`-style field a buggy plugin might
/// add is deliberately NOT parsed — reports are metadata-only by
/// contract.
fn binding_report_from_doc(raw: Option<&Value>) -> Option<SecretsBindingReport> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    let name = s(raw.get("name"))?;
    let status = s(raw.get("status"))?;
    if name.is_empty() || status.is_empty() {
        return None;
    }
    Some(SecretsBindingReport {
        name,
        env: s(raw.get("env")),
        refr: s(raw.get("ref")),
        status,
        detail: s(raw.get("detail")),
    })
}

/// `providerFromDoc`.
fn provider_from_doc(raw: Option<&Value>) -> Option<SecretsProvider> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    let cli = raw.get("cli").filter(|v| v.is_object()).map(|cli_raw| {
        SecretsCliInfo {
            bin: s(cli_raw.get("bin")),
            available: cli_raw.get("available").and_then(Value::as_bool) == Some(true),
            version: s(cli_raw.get("version")),
            detail: s(cli_raw.get("detail")),
        }
    });
    let reachability = raw
        .get("reachability")
        .filter(|v| v.is_object())
        .map(|r| SecretsReachability {
            status: s(r.get("status")).unwrap_or_else(|| "unknown".to_string()),
            detail: s(r.get("detail")),
        });
    Some(SecretsProvider {
        name: s(raw.get("name")),
        domain: s(raw.get("domain")),
        cli,
        project_id_configured: raw.get("project_id_configured").and_then(Value::as_bool)
            == Some(true),
        reachability,
    })
}

/// `secretsCapabilityFromDoc` — `None` on a foreign/missing contract.
pub fn secrets_capability_from_doc(doc: &Value) -> Option<SecretsCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(SECRETS_CONTRACT_PREFIX) {
        return None;
    }
    let bindings = doc
        .get("bindings")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| binding_from_doc(Some(e)))
                .collect()
        })
        .unwrap_or_default();
    let invalid_bindings = doc
        .get("invalid_bindings")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|e| invalid_binding_from_doc(Some(e)))
                .collect()
        })
        .unwrap_or_default();
    Some(SecretsCapability {
        contract_ok: true,
        contract: contract.to_string(),
        version: s(doc.get("version")).unwrap_or_default(),
        plugin: s(doc.get("plugin")),
        provider: provider_from_doc(doc.get("provider")),
        bindings,
        invalid_bindings,
        config_warnings: str_vec(doc.get("config_warnings")),
        commands: str_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: str_vec(doc.get("mutation_commands")).into_iter().collect(),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `secretsResolveFromDoc` — `None` on a foreign contract, a
/// non-`resolve` command, or a missing `bindings` array.
pub fn secrets_resolve_from_doc(doc: &Value) -> Option<SecretsResolveReport> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("resolve") {
        return None;
    }
    let bindings_raw = doc.get("bindings")?.as_array()?;
    let bindings = bindings_raw
        .iter()
        .filter_map(|e| binding_report_from_doc(Some(e)))
        .collect();
    Some(SecretsResolveReport {
        ok: doc.get("ok").and_then(Value::as_bool) == Some(true),
        bindings,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `secretsInjectFromDoc` — `None` on a foreign contract, a
/// non-`inject`/non-ok command, or a missing `injected` block.
pub fn secrets_inject_from_doc(doc: &Value) -> Option<SecretsInjectResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("inject")
        || doc.get("ok").and_then(Value::as_bool) != Some(true)
    {
        return None;
    }
    let injected = doc.get("injected").filter(|v| v.is_object())?;
    Some(SecretsInjectResult {
        surface: s(injected.get("surface")),
        pane_id: s(injected.get("pane_id")),
        tab_id: s(injected.get("tab_id")),
        workspace_id: s(injected.get("workspace_id")),
        env_names: str_vec(injected.get("env_names")),
    })
}

/// `capabilityOk` — contract prefix + every [`REQUIRED_COMMANDS`]
/// entry advertised; returns `(contract, version)` for the ready
/// status like the TS closure.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(SECRETS_CONTRACT_PREFIX) {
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

/// `secretsResolveArgs` — `resolve --binding <name>...`. Binding
/// names are validated plugin-side; this builder only emits the
/// flags — it can never carry a secret value because the contract
/// has no value input at all.
pub fn secrets_resolve_args(binding_names: &[String]) -> Vec<String> {
    let mut args = Vec::new();
    for name in binding_names {
        if !name.is_empty() {
            args.push("--binding".to_string());
            args.push(name.clone());
        }
    }
    args
}

/// `secretsRunArgs` — `run --binding <name>... -- <cmd> [args...]`.
/// The `--` separator is mandatory: without it the plugin would
/// parse the command's own flags. Command/args are user-supplied
/// argv — they pass through verbatim and are NEVER inspected for
/// secret material here.
pub fn secrets_run_args(
    binding_names: &[String],
    command: &str,
    command_args: &[String],
) -> Vec<String> {
    let mut args = secrets_resolve_args(binding_names);
    args.push("--".to_string());
    args.push(command.to_string());
    args.extend(command_args.iter().cloned());
    args
}

/// `secretsInjectArgs` — `inject --binding <name>... --surface <kind>
/// [opts]`. Only contract flags are emitted; `env_names`-style
/// output can never contain values.
pub fn secrets_inject_args(binding_names: &[String], options: &SecretsInjectOptions) -> Vec<String> {
    let mut args = secrets_resolve_args(binding_names);
    args.push("--surface".to_string());
    args.push(options.surface.clone());
    if options.surface != "workspace" {
        if let Some(id) = options
            .workspace_id
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            args.push("--workspace".to_string());
            args.push(id.to_string());
        }
    }
    if let Some(id) = options
        .target_pane_id
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        args.push("--target-pane".to_string());
        args.push(id.to_string());
    }
    if let Some(direction) = options.direction.as_deref() {
        args.push("--direction".to_string());
        args.push(direction.to_string());
    }
    if let Some(cwd) = options.cwd.as_deref().filter(|s| !s.is_empty()) {
        args.push("--cwd".to_string());
        args.push(cwd.to_string());
    }
    if let Some(label) = options.label.as_deref().filter(|s| !s.is_empty()) {
        args.push("--label".to_string());
        args.push(label.to_string());
    }
    if options.focus {
        args.push("--focus".to_string());
    }
    if let Some(ratio) = options.ratio {
        if ratio.is_finite() {
            args.push("--ratio".to_string());
            args.push(ratio.to_string());
        }
    }
    args
}

/* ------------------------------ gating -------------------------------- */

/// `secretsSupports` — true when the capability advertises a
/// top-level `command`. `None` (still probing / no document) reads
/// as unsupported like the TS `cap === null`/`undefined` branches —
/// the surface never distinguishes them for gating.
pub fn supports(capability: Option<&SecretsCapability>, command: &str) -> bool {
    capability
        .map(|cap| cap.commands.contains(command))
        .unwrap_or(false)
}

/// `secretsSupportsMutation` — `run`/`inject` are real side effects,
/// so both must hold: the command is in the local
/// [`SECRETS_MUTATION_COMMANDS`] allowlist AND advertised in the
/// capability `commands` list. When the plugin advertises
/// `mutation_commands` (plugin >= v0.2.0; absent at the v0.9.0 pin
/// where secrets is v0.1.1), membership there is ALSO required —
/// an explicit deny can never be overridden by `commands`.
pub fn supports_mutation(capability: Option<&SecretsCapability>, command: &str) -> bool {
    let Some(cap) = capability else {
        return false;
    };
    if !SECRETS_MUTATION_COMMANDS.contains(&command) {
        return false;
    }
    if !cap.commands.contains(command) {
        return false;
    }
    if !cap.mutation_commands.is_empty() && !cap.mutation_commands.contains(command) {
        return false;
    }
    true
}

/* --------------------------- capability cache -------------------------- */

/// `secretsCapability`'s module-level cache — per-host capability,
/// cached [`CAPABILITY_TTL_MS`] on success and
/// [`CAPABILITY_ERROR_TTL_MS`] on failure. Frame issuance stays in
/// the view; this is the pure TTL/inflight bookkeeping.
#[derive(Debug, Default)]
pub struct SecretsCapabilityCache {
    entries: HashMap<String, (Option<SecretsCapability>, u64)>,
    /// Machines with a fetch in flight (the TS `capabilityInflight`
    /// dedup — a second caller joins the running fetch).
    inflight: HashSet<String>,
}

impl SecretsCapabilityCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// `capabilityCache.get(machine)` TTL check — `Some(entry)` when
    /// a fresh cached value exists (`None` capability = cached
    /// failure within the error TTL).
    pub fn fresh(&self, machine: &str, now_ms: u64) -> Option<Option<SecretsCapability>> {
        let (cap, at) = self.entries.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        if now_ms.saturating_sub(*at) < ttl {
            Some(cap.clone())
        } else {
            None
        }
    }

    /// Whether a fetch is already running for `machine`.
    pub fn is_inflight(&self, machine: &str) -> bool {
        self.inflight.contains(machine)
    }

    /// Claim the inflight slot — `false` when one is already running.
    pub fn begin(&mut self, machine: &str) -> bool {
        self.inflight.insert(machine.to_string())
    }

    /// The fetch settled — release the inflight slot and record the
    /// outcome (a `None` capability caches the failure for
    /// [`CAPABILITY_ERROR_TTL_MS`]).
    pub fn settle(&mut self, machine: &str, cap: Option<SecretsCapability>, now_ms: u64) {
        self.inflight.remove(machine);
        self.entries
            .insert(machine.to_string(), (cap, now_ms));
    }
}

/* ------------------------------ store --------------------------------- */

/// `EMPTY` — `getSecretsState(machine) ?? EMPTY`: loading, no
/// capability, no error.
fn empty_state() -> SecretsMachineState {
    SecretsMachineState {
        status: SecretsMachineStatus::Loading,
        capability: None,
        capability_error: None,
    }
}

/// `SecretsStore` — the module-level `states`/`inflight` pair.
/// Unlike `machines.rs` there is no per-machine refresh throttle:
/// `refreshSecrets` dedups on `inflight` only and the TS lifecycle
/// debounce lives in `scheduleRefresh` (host-side, #940).
#[derive(Debug, Default)]
pub struct SecretsStore {
    states: HashMap<String, SecretsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
}

impl SecretsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getSecretsState` — `None` ≡ the TS `EMPTY` loading row.
    pub fn state(&self, machine: &str) -> Option<&SecretsMachineState> {
        self.states.get(machine)
    }

    /// `getSecretsState(machine) ?? EMPTY`.
    pub fn state_or_loading(&self, machine: &str) -> SecretsMachineState {
        self.states.get(machine).cloned().unwrap_or_else(empty_state)
    }

    /// Begin a refresh: claim the inflight slot. When the previous
    /// status is not `ready` the TS resets to `loading` with
    /// `capability: null, capabilityError: null`; a `ready` machine
    /// keeps its row while revalidating. `false` when a refresh is
    /// already in flight.
    pub fn begin_refresh(&mut self, machine: &str) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        let previous_ready = matches!(
            self.states.get(machine).map(|s| &s.status),
            Some(SecretsMachineStatus::Ready { .. })
        );
        if !previous_ready {
            self.states
                .insert(machine.to_string(), empty_state());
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

    /// `refreshSecrets` ready transition — the capability verdict
    /// readies the machine; the parsed capability document wins,
    /// falling back to the previous one (`parsed ?? previous`).
    pub fn apply_ready(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        capability: Option<SecretsCapability>,
    ) {
        let previous_capability = self.states.get(machine).and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            SecretsMachineState {
                status: SecretsMachineStatus::Ready { contract, version },
                capability: capability.or(previous_capability),
                capability_error: None,
            },
        );
    }

    /// A deliberate `unavailable` transition — every `plugin_list`
    /// gate (not installed / disabled / skew) and the capability
    /// contract miss lands here. Unlike machines the secrets
    /// surface RETAINS the last capability document
    /// (`capability: previous?.capability ?? null`) so the view can
    /// render "(showing last known capability)".
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: SecretsUnavailableReason,
        detail: Option<String>,
    ) {
        let capability = self
            .states
            .get(machine)
            .and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            SecretsMachineState {
                status: SecretsMachineStatus::Unavailable { reason, detail },
                capability,
                capability_error: None,
            },
        );
    }

    /// The refresh-chain failure tail — the outer `catch` around
    /// the whole `refreshSecrets` body: classified like the gate
    /// chain, capability retained.
    pub fn apply_refresh_failed(
        &mut self,
        machine: &str,
        code: &str,
        detail: &str,
        kind: Option<&str>,
        hint: Option<&str>,
    ) {
        let classified = classify_secrets_error(code, detail, kind, hint);
        let capability = self
            .states
            .get(machine)
            .and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            SecretsMachineState {
                status: SecretsMachineStatus::Unavailable {
                    reason: classified.reason,
                    detail: if classified.detail.is_empty() {
                        None
                    } else {
                        Some(classified.detail)
                    },
                },
                capability,
                capability_error: None,
            },
        );
        self.end_refresh(machine);
    }

    /// `onMachineStatus` offline/disabled cleanup — drop the whole
    /// machine row like the TS `states.delete`.
    pub fn remove_machine(&mut self, machine: &str) {
        self.states.remove(machine);
        self.inflight.remove(machine);
    }

    /// `onMachines` cleanup reduced to the render sync: drop every
    /// machine no longer in the bridge's machine list.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
    }

    /// `states.keys()` — the `initSecrets` `scheduleRefresh` refresh
    /// set: every machine that has ever resolved revalidates after a
    /// snapshot push's 800 ms debounce.
    pub fn machine_ids(&self) -> Vec<String> {
        self.states.keys().cloned().collect()
    }
}

/* --------------------------- dialog state ----------------------------- */

/// `SecretsSurface`'s per-machine `useState` slots — the surface-local
/// state the TS component keeps beside the store: binding selection,
/// the provider probe and the lazy resolve report (issue #1823).
/// The mutation section's slots (`pending`, `busy`, inject/run form
/// fields, `injectResult`) are deliberately absent — `run`/`inject`
/// are outside this ticket's accepted operations and stay
/// fixture-only, so the live surface never holds mutation state.
#[derive(Debug, Default)]
pub struct SecretsDialog {
    /// `selected` — binding names toggled for resolve / inject / run.
    pub selected: HashSet<String>,
    /// `ProviderSection` `probing` — a `capability --probe` read is in
    /// flight.
    pub probing: bool,
    /// `ProviderSection` `probe` — fresh `capability --probe`
    /// reachability; `None` = the view shows the capability
    /// document's last report (`probe ?? provider.reachability`).
    pub probe: Option<SecretsReachability>,
    /// `ProviderSection` `probeError` — `errorText` output verbatim.
    pub probe_error: Option<String>,
    /// `ResolveSection` `loading`.
    pub resolve_loading: bool,
    /// `ResolveSection` `report` — `ok:false` is a REPORT (per-binding
    /// statuses), not an error.
    pub resolve_report: Option<SecretsResolveReport>,
    /// `ResolveSection` `error`.
    pub resolve_error: Option<String>,
}

impl SecretsDialog {
    /// Toggle one binding name — `setSelected` add/delete.
    pub fn toggle_binding(&mut self, name: &str) {
        if !self.selected.remove(name) {
            self.selected.insert(name.to_string());
        }
    }

    /// `selectedBindings`/`selectedNames` — the capability's binding
    /// order filtered by the selection (the TS `useMemo` pair).
    pub fn selected_names<'a>(&self, capability: Option<&'a SecretsCapability>) -> Vec<&'a str> {
        capability
            .map(|cap| {
                cap.bindings
                    .iter()
                    .filter(|b| self.selected.contains(&b.name))
                    .map(|b| b.name.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capability_doc() -> Value {
        json!({
            "contract": "herdr-plugins.secrets/v1",
            "version": "0.9.0",
            "plugin": "rebuildup.secrets",
            "provider": {
                "name": "infisical",
                "domain": "https://app.infisical.com",
                "cli": {"bin": "infisical", "available": true, "version": "0.43.0", "detail": null},
                "project_id_configured": true,
                "reachability": {"status": "ok", "detail": null}
            },
            "bindings": [
                {"name": "DB_PASSWORD", "env": "DB_PASSWORD", "ref": "prod#DB_PASSWORD", "projectId": "p1"},
                {"name": "API_KEY", "env": "API_KEY", "ref": "prod#API_KEY", "projectId": null}
            ],
            "invalid_bindings": [{"name": "BAD", "error": "missing ref"}],
            "config_warnings": ["deprecated key"],
            "commands": ["capability", "resolve", "run", "inject", "config"],
            "generated_at": "2026-01-03T00:00:00Z"
        })
    }

    #[test]
    fn capability_parses_and_rejects_foreign_contract() {
        let cap = secrets_capability_from_doc(&capability_doc()).unwrap();
        assert!(cap.contract_ok);
        assert_eq!(cap.contract, "herdr-plugins.secrets/v1");
        assert_eq!(cap.bindings.len(), 2);
        assert_eq!(cap.bindings[0].name, "DB_PASSWORD");
        assert_eq!(cap.bindings[0].refr.as_deref(), Some("prod#DB_PASSWORD"));
        assert_eq!(cap.invalid_bindings.len(), 1);
        assert_eq!(cap.config_warnings, vec!["deprecated key".to_string()]);
        assert!(cap.mutation_commands.is_empty());
        let provider = cap.provider.as_ref().unwrap();
        assert_eq!(provider.domain.as_deref(), Some("https://app.infisical.com"));
        assert!(provider.project_id_configured);
        assert_eq!(
            provider.reachability.as_ref().unwrap().status,
            "ok"
        );

        let foreign = json!({"contract": "herdr-plugins.machines/v1", "commands": []});
        assert!(secrets_capability_from_doc(&foreign).is_none());
        let missing = json!({"version": "0.9.0"});
        assert!(secrets_capability_from_doc(&missing).is_none());
    }

    #[test]
    fn capability_drops_value_shaped_fields() {
        // A buggy plugin emitting a `value` field must not leak it —
        // the parser only reads the declared metadata keys.
        let doc = json!({
            "contract": "herdr-plugins.secrets/v1",
            "bindings": [{"name": "B", "env": "B", "ref": "r", "value": "s3cr3t"}],
            "commands": ["capability"]
        });
        let cap = secrets_capability_from_doc(&doc).unwrap();
        assert_eq!(cap.bindings.len(), 1);
        let rendered = format!("{:?}", cap);
        assert!(!rendered.contains("s3cr3t"));
    }

    #[test]
    fn resolve_parses_partial_report_and_rejects_foreign() {
        // Contract exits 1 on unresolved bindings but still prints the
        // full report — ok:false IS the answer, not an error.
        let doc = json!({
            "command": "resolve",
            "ok": false,
            "bindings": [
                {"name": "DB_PASSWORD", "env": "DB_PASSWORD", "ref": "prod#DB_PASSWORD", "status": "resolved", "detail": null},
                {"name": "API_KEY", "env": "API_KEY", "ref": "prod#API_KEY", "status": "unresolved", "detail": "not found", "value": "nope"}
            ],
            "generated_at": "2026-01-03T00:00:00Z"
        });
        let report = secrets_resolve_from_doc(&doc).unwrap();
        assert!(!report.ok);
        assert_eq!(report.bindings.len(), 2);
        assert_eq!(report.bindings[1].status, "unresolved");
        assert_eq!(report.bindings[1].detail.as_deref(), Some("not found"));

        let foreign = json!({"contract": "other/v1", "command": "resolve", "bindings": []});
        assert!(secrets_resolve_from_doc(&foreign).is_none());
        let wrong_command = json!({"command": "inject", "ok": true, "bindings": []});
        assert!(secrets_resolve_from_doc(&wrong_command).is_none());
    }

    #[test]
    fn inject_parses_ids_and_env_names_only() {
        let doc = json!({
            "command": "inject",
            "ok": true,
            "injected": {
                "surface": "pane",
                "pane_id": "w1:p2",
                "tab_id": "w1:t1",
                "workspace_id": "w1",
                "env_names": ["DB_PASSWORD", "API_KEY"],
                "env": {"DB_PASSWORD": "s3cr3t"}
            }
        });
        let result = secrets_inject_from_doc(&doc).unwrap();
        assert_eq!(result.surface.as_deref(), Some("pane"));
        assert_eq!(result.pane_id.as_deref(), Some("w1:p2"));
        assert_eq!(result.env_names, vec!["DB_PASSWORD".to_string(), "API_KEY".to_string()]);
        let rendered = format!("{:?}", result);
        assert!(!rendered.contains("s3cr3t"));

        let not_ok = json!({"command": "inject", "ok": false, "injected": {}});
        assert!(secrets_inject_from_doc(&not_ok).is_none());
    }

    #[test]
    fn capability_ok_requires_prefix_and_all_commands() {
        let doc = capability_doc();
        let (contract, version) = capability_ok(&doc).unwrap();
        assert_eq!(contract, "herdr-plugins.secrets/v1");
        assert_eq!(version, "0.9.0");

        let missing = json!({
            "contract": "herdr-plugins.secrets/v1",
            "commands": ["capability", "resolve"]
        });
        assert!(capability_ok(&missing).is_none());
    }

    #[test]
    fn classify_maps_boundary_and_keeps_plugin_errors() {
        let e = classify_secrets_error("plugin_not_installed", "gone", None, None);
        assert_eq!(e.reason, SecretsUnavailableReason::NotInstalled);
        let e = classify_secrets_error(
            "plugin_error",
            "resolution_failed: missing",
            Some("resolution_failed"),
            Some("check binding ref"),
        );
        assert_eq!(e.reason, SecretsUnavailableReason::Error);
        assert_eq!(
            error_text(&e),
            "error — resolution_failed: missing [resolution_failed] (check binding ref)"
        );
        assert_eq!(error_text(&SecretsError {
            reason: SecretsUnavailableReason::Error,
            detail: String::new(),
            kind: None,
            hint: None,
        }), "error");
    }

    #[test]
    fn argv_builders_emit_contract_flags() {
        let names = vec!["DB_PASSWORD".to_string(), "".to_string(), "API_KEY".to_string()];
        assert_eq!(
            secrets_resolve_args(&names),
            vec![
                "--binding".to_string(),
                "DB_PASSWORD".to_string(),
                "--binding".to_string(),
                "API_KEY".to_string()
            ]
        );
        assert_eq!(
            secrets_run_args(&names, "infisical", &["run".to_string(), "--".to_string(), "printenv".to_string()]),
            vec![
                "--binding".to_string(),
                "DB_PASSWORD".to_string(),
                "--binding".to_string(),
                "API_KEY".to_string(),
                "--".to_string(),
                "infisical".to_string(),
                "run".to_string(),
                "--".to_string(),
                "printenv".to_string()
            ]
        );
        let options = SecretsInjectOptions {
            surface: "pane".to_string(),
            workspace_id: Some("w1".to_string()),
            target_pane_id: Some("w1:p1".to_string()),
            direction: Some("down".to_string()),
            cwd: Some("/repo".to_string()),
            label: Some("worker".to_string()),
            focus: true,
            ratio: Some(0.5),
        };
        assert_eq!(
            secrets_inject_args(&names[..1], &options),
            vec![
                "--binding".to_string(),
                "DB_PASSWORD".to_string(),
                "--surface".to_string(),
                "pane".to_string(),
                "--workspace".to_string(),
                "w1".to_string(),
                "--target-pane".to_string(),
                "w1:p1".to_string(),
                "--direction".to_string(),
                "down".to_string(),
                "--cwd".to_string(),
                "/repo".to_string(),
                "--label".to_string(),
                "worker".to_string(),
                "--focus".to_string(),
                "--ratio".to_string(),
                "0.5".to_string()
            ]
        );
        // workspace surface suppresses --workspace; empty optionals
        // and non-finite ratio emit nothing.
        let ws = SecretsInjectOptions {
            surface: "workspace".to_string(),
            workspace_id: Some("w1".to_string()),
            ..Default::default()
        };
        let args = secrets_inject_args(&[], &ws);
        assert_eq!(args, vec!["--surface".to_string(), "workspace".to_string()]);
        let bad_ratio = SecretsInjectOptions {
            surface: "tab".to_string(),
            ratio: Some(f64::NAN),
            ..Default::default()
        };
        assert_eq!(
            secrets_inject_args(&[], &bad_ratio),
            vec!["--surface".to_string(), "tab".to_string()]
        );
    }

    #[test]
    fn supports_and_mutation_gating() {
        let cap = secrets_capability_from_doc(&capability_doc()).unwrap();
        assert!(supports(Some(&cap), "resolve"));
        assert!(supports(Some(&cap), "run"));
        assert!(!supports(Some(&cap), "bogus"));
        assert!(!supports(None, "resolve"));
        // `run`/`inject` advertised in `commands` and absent
        // `mutation_commands` (v0.1.1 pin) → allowed.
        assert!(supports_mutation(Some(&cap), "run"));
        assert!(supports_mutation(Some(&cap), "inject"));
        assert!(!supports_mutation(Some(&cap), "resolve"));
        assert!(!supports_mutation(Some(&cap), "config"));
        assert!(!supports_mutation(None, "run"));

        // A plugin >= v0.2.0 advertising mutation_commands must list
        // the command there too — an explicit deny wins.
        let mut denied = cap.clone();
        denied
            .mutation_commands
            .insert("inject".to_string());
        denied.mutation_commands.remove("inject");
        denied
            .mutation_commands
            .insert("run".to_string());
        assert!(supports_mutation(Some(&denied), "run"));
        assert!(!supports_mutation(Some(&denied), "inject"));

        // commands without the mutation → gated off.
        let mut read_only = cap.clone();
        read_only.commands.remove("run");
        assert!(!supports_mutation(Some(&read_only), "run"));
    }

    #[test]
    fn capability_cache_ttl_and_inflight() {
        let mut cache = SecretsCapabilityCache::new();
        assert!(cache.fresh("local", 0).is_none());
        assert!(cache.begin("local"));
        assert!(!cache.begin("local")); // inflight dedup
        let cap = secrets_capability_from_doc(&capability_doc());
        cache.settle("local", cap.clone(), 100);
        assert!(cache.fresh("local", 100).is_some());
        assert!(cache.fresh("local", 100 + CAPABILITY_TTL_MS - 1).is_some());
        assert!(cache.fresh("local", 100 + CAPABILITY_TTL_MS).is_none());
        // Failure caches for the shorter error TTL.
        cache.settle("local", None, 1000);
        assert_eq!(cache.fresh("local", 1000), Some(None));
        assert!(cache.fresh("local", 1000 + CAPABILITY_ERROR_TTL_MS).is_none());
    }

    #[test]
    fn store_refresh_flow_retains_capability() {
        let mut store = SecretsStore::new();
        assert!(store.begin_refresh("local"));
        assert_eq!(
            store.state("local").unwrap().status,
            SecretsMachineStatus::Loading
        );
        assert!(!store.begin_refresh("local")); // inflight dedup

        let cap = secrets_capability_from_doc(&capability_doc());
        store.apply_ready(
            "local",
            "herdr-plugins.secrets/v1".into(),
            "0.9.0".into(),
            cap.clone(),
        );
        store.end_refresh("local");
        let state = store.state("local").unwrap();
        assert!(matches!(state.status, SecretsMachineStatus::Ready { .. }));
        assert!(state.capability.is_some());

        // Revalidation keeps the ready row (TS: previous ready → no
        // loading reset).
        assert!(store.begin_refresh("local"));
        assert!(matches!(
            store.state("local").unwrap().status,
            SecretsMachineStatus::Ready { .. }
        ));

        // An unavailable transition RETAINS the last capability —
        // the "(showing last known capability)" fallback.
        store.apply_unavailable("local", SecretsUnavailableReason::Disabled, None);
        store.end_refresh("local");
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            SecretsMachineStatus::Unavailable {
                reason: SecretsUnavailableReason::Disabled,
                ..
            }
        ));
        assert!(state.capability.is_some());

        // The outer-catch path retains it too, classified.
        store.apply_refresh_failed("local", "connect_failed", "ssh down", None, None);
        let state = store.state("local").unwrap();
        assert!(matches!(
            state.status,
            SecretsMachineStatus::Unavailable {
                reason: SecretsUnavailableReason::Unreachable,
                ..
            }
        ));
        assert!(state.capability.is_some());

        // A never-ready machine has nothing to retain.
        store.apply_refresh_failed("gone", "plugin_error", "boom", None, None);
        assert!(store.state("gone").unwrap().capability.is_none());
    }

    #[test]
    fn store_prune_and_remove_machine() {
        let mut store = SecretsStore::new();
        store.begin_refresh("a");
        store.begin_refresh("b");
        store.end_refresh("a");
        store.end_refresh("b");
        let keep: HashSet<String> = ["a".to_string()].into_iter().collect();
        store.prune(&keep);
        assert!(store.state("a").is_some());
        assert!(store.state("b").is_none());

        store.remove_machine("a");
        assert!(store.state("a").is_none());
        assert!(store.begin_refresh("a"));
    }
}
