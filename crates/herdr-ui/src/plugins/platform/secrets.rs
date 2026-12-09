//! Secrets plugin surface state (issue #716) — the Rust port of
//! `src/shell/plugins/platform/secrets.ts`, the ADR-0011/ADR-0027 consumer of the
//! `rebuildup.secrets` plugin (`herdr-plugins.secrets/v1` pinned at
//! rebuildup/hoxay-plugins@d23205af, v0.9.0 — docs/contracts/
//! secrets-v1.md; issue #454).
//!
//! Semantics ported one-to-one:
//!
//! - VALUE GUARANTEE (ADR-0027): no command returns, logs, persists
//!   or places in argv a resolved secret value. `resolve` is
//!   metadata-only; every parser drops unknown/value-shaped fields;
//!   mutation results render `env_names` (names only) and surface
//!   ids. Provider stderr/stdout are never echoed.
//! - The eager read IS the `capability` document — provider block,
//!   binding declarations, invalid bindings and config warnings.
//!   `resolve`, `capability --probe`, `run` and `inject` stay
//!   on-demand surface calls. `config` is advertised but never
//!   invoked.
//! - `run`/`inject` are mutations behind explicit confirmation,
//!   gated by `secrets_supports_mutation`: the command must be in
//!   the local `SECRETS_MUTATION_COMMANDS` allowlist AND advertised
//!   in `commands`; when the plugin advertises `mutation_commands`
//!   (plugin >= v0.2.0; absent at the v0.9.0 pin where secrets is
//!   v0.1.1) membership there is ALSO required — fail-closed both
//!   ways.
//! - `resolve` exits 1 when any binding is unresolved; the bridge
//!   returns `ok:false` with the full report as the result document
//!   — per-binding statuses ARE the answer, not a thrown error.
//! - `run`'s child inherits the plugin's stdio which the plugin_call
//!   bridge cannot stream: a silent successful run surfaces as a
//!   bridge-level `plugin_bad_output`/`plugin_error`, never a
//!   fabricated success.
//! - The standalone `secretsCapability` probe cache exists in the
//!   TS module but the surface gates on the store's
//!   `state.capability` directly (same as textgen) — not ported.
//!
//! Like [`crate::mcp::McpStore`] this module is pure state: document
//! parsing, gating verdicts, the per-machine status machine and the
//! dialog view state. Frame issuance and `rpc_result` correlation
//! live in the view layer.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::git::plugin_boundary_reason;
use crate::textgen::SNAPSHOT_REFRESH_MIN_MS;

pub const SECRETS_PLUGIN_ID: &str = "rebuildup.secrets";
pub const SECRETS_CONTRACT_PREFIX: &str = "herdr-plugins.secrets/";
/// Commands this surface requires (the discovery/read surface).
pub const REQUIRED_COMMANDS: [&str; 5] = ["capability", "resolve", "run", "inject", "config"];
/// `SECRETS_MUTATION_COMMANDS` — the local mutation allowlist.
/// `run`/`inject` are real side effects; `config`/`eval` stay out.
pub const SECRETS_MUTATION_COMMANDS: [&str; 2] = ["run", "inject"];
/// `run` mutation timeout — the TS passes `120_000` explicitly.
pub const RUN_TIMEOUT_MS: u64 = 120_000;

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

/* ------------------------------ types --------------------------------- */

/// `SecretsUnavailableReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl SecretsUnavailableReason {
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
pub fn unavailable_label(reason: SecretsUnavailableReason) -> &'static str {
    match reason {
        SecretsUnavailableReason::NotInstalled => "secrets plugin not installed",
        SecretsUnavailableReason::Disabled => "secrets plugin disabled",
        SecretsUnavailableReason::Incompatible => "secrets contract incompatible",
        SecretsUnavailableReason::Unreachable => "secrets host unreachable",
        SecretsUnavailableReason::Error => "secrets unavailable",
    }
}

/// `SecretsMachineStatus`.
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

/// `SecretsMachineState`.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsMachineState {
    pub status: Option<SecretsMachineStatus>,
    /// Latest parsed `capability` document; `None` until the first
    /// success. The capability document IS the state — there is no
    /// separate tasks list.
    pub capability: Option<SecretsCapability>,
    /// Classified failure detail when the last capability fetch
    /// failed (the TS field is never set by `refreshSecrets`; kept
    /// for parity).
    pub capability_error: Option<String>,
}

/// `SecretsCliInfo` — provider CLI detection block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecretsCliInfo {
    pub bin: Option<String>,
    pub available: bool,
    pub version: Option<String>,
    pub detail: Option<String>,
}

/// `SecretsReachability` — provider reachability/auth classification.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecretsReachability {
    pub status: Option<String>,
    pub detail: Option<String>,
}

/// `SecretsProvider`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecretsProvider {
    pub name: Option<String>,
    pub domain: Option<String>,
    pub cli: Option<SecretsCliInfo>,
    pub project_id_configured: bool,
    pub reachability: Option<SecretsReachability>,
}

/// `SecretsBinding` — a declared env binding (metadata only).
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsBinding {
    pub name: String,
    pub env: Option<String>,
    /// `ref` is a Rust keyword — the field keeps the contract name.
    pub ref_: Option<String>,
    pub project_id: Option<String>,
}

/// `SecretsInvalidBinding`.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsInvalidBinding {
    pub name: String,
    pub error: Option<String>,
}

/// `SecretsCapability` — the parsed `capability` document. Every
/// value is a declaration or diagnostic; the document cannot carry a
/// secret value by contract, and the parser drops unknown fields.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsCapability {
    pub contract: String,
    pub version: String,
    pub plugin: Option<String>,
    pub provider: Option<SecretsProvider>,
    pub bindings: Vec<SecretsBinding>,
    pub invalid_bindings: Vec<SecretsInvalidBinding>,
    pub config_warnings: Vec<String>,
    pub commands: HashSet<String>,
    /// Present only on plugin >= v0.2.0; empty when unadvertised.
    pub mutation_commands: HashSet<String>,
    pub generated_at: Option<String>,
}

/// `SecretsBindingReport` — one `resolve`/`run`/`inject` per-binding
/// row. `status` is verbatim (`resolved` | `unresolved` |
/// `provider_unreachable` | `auth_missing` | `provider_error` |
/// `config_error`) — never guessed. Any value-carrying field a buggy
/// plugin might add is deliberately NOT parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsBindingReport {
    pub name: String,
    pub env: Option<String>,
    pub ref_: Option<String>,
    pub status: String,
    pub detail: Option<String>,
}

/// `SecretsResolveReport` — `resolve` document; metadata-only, there
/// is no value field.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsResolveReport {
    pub ok: bool,
    pub bindings: Vec<SecretsBindingReport>,
    pub generated_at: Option<String>,
}

/// `SecretsInjectResult` — `inject` success document: ids and env
/// NAMES only, never values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecretsInjectResult {
    pub surface: Option<String>,
    pub pane_id: Option<String>,
    pub tab_id: Option<String>,
    pub workspace_id: Option<String>,
    /// Injected env var names — the contract guarantees names only.
    pub env_names: Vec<String>,
}

/// `SecretsInjectOptions` — the contract flag mapping for `inject`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SecretsInjectOptions {
    /// `"workspace"` | `"tab"` | `"pane"`.
    pub surface: String,
    pub workspace_id: Option<String>,
    pub target_pane_id: Option<String>,
    /// `"right"` | `"down"`.
    pub direction: Option<String>,
    pub cwd: Option<String>,
    pub label: Option<String>,
    pub focus: bool,
    pub ratio: Option<f64>,
}

/* --------------------------- doc parsers ------------------------------ */

/// Contract guard shared by the tolerant parsers: a `contract` field,
/// when present, must carry the secrets prefix.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract").and_then(Value::as_str) {
        None => true,
        Some(c) => c.starts_with(SECRETS_CONTRACT_PREFIX),
    }
}

fn binding_from_doc(raw: &Value) -> Option<SecretsBinding> {
    let name = s(raw.get("name"))?;
    if name.is_empty() {
        return None;
    }
    Some(SecretsBinding {
        name,
        env: s(raw.get("env")),
        ref_: s(raw.get("ref")),
        project_id: s(raw.get("projectId")),
    })
}

fn invalid_binding_from_doc(raw: &Value) -> Option<SecretsInvalidBinding> {
    let name = s(raw.get("name"))?;
    if name.is_empty() {
        return None;
    }
    Some(SecretsInvalidBinding {
        name,
        error: s(raw.get("error")),
    })
}

fn binding_report_from_doc(raw: &Value) -> Option<SecretsBindingReport> {
    let name = s(raw.get("name"))?;
    let status = s(raw.get("status"))?;
    if name.is_empty() || status.is_empty() {
        return None;
    }
    // NOTE: any `value`/`env_value`-style field a buggy plugin might
    // add is deliberately NOT parsed — reports are metadata-only by
    // contract.
    Some(SecretsBindingReport {
        name,
        env: s(raw.get("env")),
        ref_: s(raw.get("ref")),
        status,
        detail: s(raw.get("detail")),
    })
}

fn provider_from_doc(raw: Option<&Value>) -> Option<SecretsProvider> {
    let raw = raw?;
    if !raw.is_object() {
        return None;
    }
    let cli = raw
        .get("cli")
        .filter(|v| v.is_object())
        .map(|cli| SecretsCliInfo {
            bin: s(cli.get("bin")),
            available: cli.get("available").and_then(Value::as_bool) == Some(true),
            version: s(cli.get("version")),
            detail: s(cli.get("detail")),
        });
    let reachability =
        raw.get("reachability")
            .filter(|v| v.is_object())
            .map(|r| SecretsReachability {
                status: s(r.get("status")).or_else(|| Some("unknown".to_string())),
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

/// `secretsCapabilityFromDoc` — normalize a `capability` document;
/// `None` on a foreign/missing contract.
pub fn secrets_capability_from_doc(doc: &Value) -> Option<SecretsCapability> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(SECRETS_CONTRACT_PREFIX) {
        return None;
    }
    let bindings = doc
        .get("bindings")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(binding_from_doc).collect())
        .unwrap_or_default();
    let invalid_bindings = doc
        .get("invalid_bindings")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(invalid_binding_from_doc).collect())
        .unwrap_or_default();
    Some(SecretsCapability {
        contract: contract.to_string(),
        version: s(doc.get("version")).unwrap_or_default(),
        plugin: s(doc.get("plugin")),
        provider: provider_from_doc(doc.get("provider")),
        bindings,
        invalid_bindings,
        config_warnings: s_vec(doc.get("config_warnings")),
        commands: s_vec(doc.get("commands")).into_iter().collect(),
        mutation_commands: s_vec(doc.get("mutation_commands")).into_iter().collect(),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `secretsResolveFromDoc` — `resolve` document; `None` on a foreign
/// contract, wrong command or missing bindings array.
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
        .filter_map(binding_report_from_doc)
        .collect();
    Some(SecretsResolveReport {
        ok: doc.get("ok").and_then(Value::as_bool) == Some(true),
        bindings,
        generated_at: s(doc.get("generated_at")),
    })
}

/// `secretsInjectFromDoc` — `inject` success document; `None` on a
/// foreign contract, wrong command, `ok:false` or missing injected
/// block.
pub fn secrets_inject_from_doc(doc: &Value) -> Option<SecretsInjectResult> {
    if !contract_allowed(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("inject")
        || doc.get("ok").and_then(Value::as_bool) != Some(true)
    {
        return None;
    }
    let injected = doc.get("injected")?;
    if !injected.is_object() {
        return None;
    }
    Some(SecretsInjectResult {
        surface: s(injected.get("surface")),
        pane_id: s(injected.get("pane_id")),
        tab_id: s(injected.get("tab_id")),
        workspace_id: s(injected.get("workspace_id")),
        env_names: s_vec(injected.get("env_names")),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `classifySecretsError` result — boundary unavailability or a
/// plugin-side error with verbatim detail.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedSecretsError {
    pub reason: SecretsUnavailableReason,
    pub detail: String,
}

/// `classifySecretsError` — boundary codes map via the shared table;
/// plugin-side `kind` values (`config_error`, `resolution_failed`,
/// `spawn_failed`, `usage`, …) stay `error` with the plugin's own
/// wording — nothing is fabricated, and provider output is never
/// part of the message.
pub fn classify_secrets_error(code: &str, detail: &str) -> ClassifiedSecretsError {
    let reason = match plugin_boundary_reason(code) {
        Some(crate::git::PluginBoundaryReason::NotInstalled) => {
            SecretsUnavailableReason::NotInstalled
        }
        Some(crate::git::PluginBoundaryReason::Disabled) => SecretsUnavailableReason::Disabled,
        Some(crate::git::PluginBoundaryReason::Incompatible) => {
            SecretsUnavailableReason::Incompatible
        }
        Some(crate::git::PluginBoundaryReason::Unreachable) => {
            SecretsUnavailableReason::Unreachable
        }
        None => SecretsUnavailableReason::Error,
    };
    ClassifiedSecretsError {
        reason,
        detail: detail.to_string(),
    }
}

/// `secretsErrorKind` — the plugin's structured `error.kind` carried
/// across the bridge in `ApiError.fields`; returned verbatim so the
/// surface can badge it; never invented.
pub fn secrets_error_kind(fields: Option<&Value>) -> Option<String> {
    let kind = fields?.get("kind")?.as_str()?;
    (!kind.is_empty()).then(|| kind.to_string())
}

/// `secretsErrorHint` — the plugin's structured `error.hint`.
pub fn secrets_error_hint(fields: Option<&Value>) -> Option<String> {
    let hint = fields?.get("hint")?.as_str()?;
    (!hint.is_empty()).then(|| hint.to_string())
}

/// `errorText` — the surface's honest failure text: classified
/// reason + plugin detail verbatim, then `[kind]` and `(hint)` when
/// the bridge carried them.
pub fn secrets_error_text(classified: &ClassifiedSecretsError, fields: Option<&Value>) -> String {
    let mut text = classified.reason.as_str().to_string();
    if !classified.detail.is_empty() {
        text.push_str(" — ");
        text.push_str(&classified.detail);
    }
    if let Some(kind) = secrets_error_kind(fields) {
        text.push_str(" [");
        text.push_str(&kind);
        text.push(']');
    }
    if let Some(hint) = secrets_error_hint(fields) {
        text.push_str(" (");
        text.push_str(&hint);
        text.push(')');
    }
    text
}

/* --------------------------- argv builders ---------------------------- */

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

/// `secretsInjectArgs` — `inject --binding <name>... --surface
/// <kind> [opts]`. Only contract flags are emitted; `env_names`-style
/// output can never contain values.
pub fn secrets_inject_args(
    binding_names: &[String],
    options: &SecretsInjectOptions,
) -> Vec<String> {
    let mut args = secrets_resolve_args(binding_names);
    args.push("--surface".to_string());
    args.push(options.surface.clone());
    if options.surface != "workspace" {
        if let Some(ws) = options.workspace_id.as_deref().filter(|w| !w.is_empty()) {
            args.push("--workspace".to_string());
            args.push(ws.to_string());
        }
    }
    if let Some(pane) = options.target_pane_id.as_deref().filter(|p| !p.is_empty()) {
        args.push("--target-pane".to_string());
        args.push(pane.to_string());
    }
    if let Some(direction) = options.direction.as_deref() {
        args.push("--direction".to_string());
        args.push(direction.to_string());
    }
    if let Some(cwd) = options.cwd.as_deref().filter(|c| !c.is_empty()) {
        args.push("--cwd".to_string());
        args.push(cwd.to_string());
    }
    if let Some(label) = options.label.as_deref().filter(|l| !l.is_empty()) {
        args.push("--label".to_string());
        args.push(label.to_string());
    }
    if options.focus {
        args.push("--focus".to_string());
    }
    if let Some(ratio) = options.ratio.filter(|r| r.is_finite()) {
        args.push("--ratio".to_string());
        args.push(ratio.to_string());
    }
    args
}

/* ---------------------------- capability ------------------------------ */

/// `capabilityOk` — the refresh-chain gate: contract prefix plus the
/// required `commands` entries. Returns `(contract, version)`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = doc.get("contract")?.as_str()?;
    if !contract.starts_with(SECRETS_CONTRACT_PREFIX) {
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

/// `CapabilityLookup` — the TS `cap: SecretsCapability | null |
/// undefined` shape used by the gating helpers.
pub type CapabilityLookup<'a> = Option<Option<&'a SecretsCapability>>;

/// `secretsSupports` — true when the host advertises a top-level
/// `command`; `None` cap = probing, `Some(None)` = unsupported.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `secretsSupportsMutation` — mutation gating. `run`/`inject` are
/// real side effects, so both must hold: the command is in the local
/// `SECRETS_MUTATION_COMMANDS` allowlist AND advertised in the
/// capability `commands` list. When the plugin advertises
/// `mutation_commands` (plugin >= v0.2.0; absent at the v0.9.0 pin),
/// membership there is ALSO required — an explicit deny can never be
/// overridden by `commands`. `None` cap = still probing.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    let cap = match cap {
        None => return None,
        Some(None) => return Some(false),
        Some(Some(cap)) => cap,
    };
    if !SECRETS_MUTATION_COMMANDS.contains(&command) {
        return Some(false);
    }
    if !cap.commands.contains(command) {
        return Some(false);
    }
    if !cap.mutation_commands.is_empty() && !cap.mutation_commands.contains(command) {
        return Some(false);
    }
    Some(true)
}

/* ------------------------------ store --------------------------------- */

/// `SecretsStore` — the per-machine projection map plus the refresh
/// dedup the TS `inflight` map provides. The surface gates on
/// `state.capability` directly, so there is no separate probe cache.
#[derive(Debug, Default)]
pub struct SecretsStore {
    states: HashMap<String, SecretsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
}

impl SecretsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getSecretsState` — `None` is the TS `EMPTY` projection
    /// (`{kind:"loading"}`, no capability).
    pub fn state(&self, machine: &str) -> Option<&SecretsMachineState> {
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

    /// `refreshSecrets` step 0 — the TS inflight dedup plus the
    /// "reset to loading unless already ready" transition. Returns
    /// `false` when a refresh is in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let was_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(SecretsMachineStatus::Ready { .. })
        );
        if !was_ready {
            self.states.insert(
                machine.to_string(),
                SecretsMachineState {
                    status: Some(SecretsMachineStatus::Loading),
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

    /// `setState(unavailable)` — a boundary/plugin-list verdict; the
    /// TS store carries `previous?.capability ?? null` forward on
    /// EVERY path.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: SecretsUnavailableReason,
        detail: Option<String>,
    ) {
        let capability = self.states.get(machine).and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            SecretsMachineState {
                status: Some(SecretsMachineStatus::Unavailable { reason, detail }),
                capability,
                capability_error: None,
            },
        );
    }

    /// The outer `catch` of `refreshSecrets` — `unavailable` with
    /// the classified reason/detail, keeping the last-good
    /// capability.
    pub fn apply_refresh_failed(&mut self, machine: &str, classified: &ClassifiedSecretsError) {
        let capability = self.states.get(machine).and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            SecretsMachineState {
                status: Some(SecretsMachineStatus::Unavailable {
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
        parsed: Option<SecretsCapability>,
    ) {
        let capability =
            parsed.or_else(|| self.states.get(machine).and_then(|s| s.capability.clone()));
        self.states.insert(
            machine.to_string(),
            SecretsMachineState {
                status: Some(SecretsMachineStatus::Ready { contract, version }),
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
    }
}

/* ------------------------- dialog view state -------------------------- */

/// `PendingMutation` — a confirmed-but-not-yet-issued secrets
/// mutation awaiting the confirm dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum SecretsPendingMutation {
    Inject { options: SecretsInjectOptions },
    Run { command: String, args: String },
}

/// `pendingCopy` — the confirm dialog's copy, built from the current
/// selection.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsPendingCopy {
    pub title: String,
    pub description: String,
    pub confirm: &'static str,
}

/// `badOutput(what)` — the TS parse-miss error text; the view layer
/// classifies it as `plugin_bad_output` (→ `incompatible`).
pub fn bad_output(what: &str) -> String {
    format!("secrets plugin returned an unrecognized {what} document")
}

/// One navigable text field of the mutations section, in render
/// order — the TS conditional inputs: the inject row renders first,
/// then the run row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretsField {
    InjectWorkspace,
    InjectTargetPane,
    InjectCwd,
    InjectLabel,
    RunCommand,
    RunArgs,
}

/// `SecretsDialog` — the modal view state mirroring the TS surface's
/// `useState` slots: binding selection, the resolve preview, the
/// reachability probe, the mutation form, the pending confirm and
/// the last result/notice.
#[derive(Debug, Clone, PartialEq)]
pub struct SecretsDialog {
    pub machine: String,
    /// `selected` — the set of binding names toggled for
    /// resolve/inject/run.
    pub selected: BTreeSet<String>,
    /// ResolveSection state.
    pub resolve_report: Option<SecretsResolveReport>,
    pub resolve_loading: bool,
    pub resolve_error: Option<String>,
    /// ProviderSection probe state.
    pub probe_busy: bool,
    pub probe_result: Option<SecretsReachability>,
    pub probe_error: Option<String>,
    /// MutationsSection state.
    pub pending: Option<SecretsPendingMutation>,
    pub mutation_busy: bool,
    pub mutation_error: Option<String>,
    pub notice: Option<String>,
    pub inject_result: Option<SecretsInjectResult>,
    pub run_command: String,
    pub run_args: String,
    /// `"workspace"` | `"tab"` | `"pane"`.
    pub inject_surface: String,
    pub inject_workspace: String,
    pub inject_target_pane: String,
    /// `"right"` | `"down"`.
    pub inject_direction: String,
    pub inject_cwd: String,
    pub inject_label: String,
}

impl SecretsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            selected: BTreeSet::new(),
            resolve_report: None,
            resolve_loading: false,
            resolve_error: None,
            probe_busy: false,
            probe_result: None,
            probe_error: None,
            pending: None,
            mutation_busy: false,
            mutation_error: None,
            notice: None,
            inject_result: None,
            run_command: String::new(),
            run_args: String::new(),
            inject_surface: "workspace".to_string(),
            inject_workspace: String::new(),
            inject_target_pane: String::new(),
            inject_direction: "right".to_string(),
            inject_cwd: String::new(),
            inject_label: String::new(),
        }
    }

    /// `toggleBinding`.
    pub fn toggle_binding(&mut self, name: &str) {
        if !self.selected.remove(name) {
            self.selected.insert(name.to_string());
        }
    }

    /// `selectedBindings` — capability bindings filtered by the
    /// selection, in declaration order.
    pub fn selected_bindings<'a>(
        &self,
        capability: &'a SecretsCapability,
    ) -> Vec<&'a SecretsBinding> {
        capability
            .bindings
            .iter()
            .filter(|b| self.selected.contains(&b.name))
            .collect()
    }

    /// `selectedNames` — selected binding names in declaration
    /// order (the TS `useMemo` over `selectedBindings`).
    pub fn selected_names(&self, capability: &SecretsCapability) -> Vec<String> {
        self.selected_bindings(capability)
            .iter()
            .map(|b| b.name.clone())
            .collect()
    }

    /// `envNames` — the selected bindings' `env` names, `None`s
    /// dropped (the TS `useMemo`).
    pub fn selected_env_names(&self, capability: &SecretsCapability) -> Vec<String> {
        self.selected_bindings(capability)
            .iter()
            .filter_map(|b| b.env.clone())
            .collect()
    }

    /// The `inject` options snapshot taken when "Inject…" is clicked
    /// — trimmed fields, surface-conditional flags, exactly like the
    /// TS `setPending({kind:"inject", options:{…}})`.
    pub fn inject_options(&self) -> SecretsInjectOptions {
        let workspace = self.inject_workspace.trim();
        let pane = self.inject_target_pane.trim();
        let cwd = self.inject_cwd.trim();
        let label = self.inject_label.trim();
        SecretsInjectOptions {
            surface: self.inject_surface.clone(),
            // The TS keeps `workspaceId` in the options whenever the
            // field is non-empty; `secretsInjectArgs` drops it for
            // the workspace surface.
            workspace_id: (!workspace.is_empty()).then(|| workspace.to_string()),
            target_pane_id: (!pane.is_empty()).then(|| pane.to_string()),
            direction: (self.inject_surface == "pane").then(|| self.inject_direction.clone()),
            cwd: (!cwd.is_empty()).then(|| cwd.to_string()),
            label: (!label.is_empty()).then(|| label.to_string()),
            focus: false,
            ratio: None,
        }
    }

    /// The visible mutation text fields in render order — mirrors
    /// the TS `MutationsSection` conditionals: the whole section
    /// needs a selected binding and at least one offered mutation;
    /// the workspace id renders only for tab/pane, the target pane
    /// only for pane, and each row only when its mutation is
    /// supported. `cap` is the store's capability document (`None`
    /// while unresolved → no fields, like the TS `supported !==
    /// true` early-returns).
    pub fn field_specs(&self, cap: Option<&SecretsCapability>) -> Vec<SecretsField> {
        let mut fields = Vec::new();
        let Some(cap) = cap else {
            return fields;
        };
        // The TS gates the section on `names.length === 0` — the
        // selected BINDINGS (capability ∩ selection), not the raw
        // selection set.
        if self.selected_bindings(cap).is_empty() {
            return fields;
        }
        let lookup = Some(Some(cap));
        if supports_mutation(lookup, "inject") == Some(true) {
            if self.inject_surface != "workspace" {
                fields.push(SecretsField::InjectWorkspace);
            }
            if self.inject_surface == "pane" {
                fields.push(SecretsField::InjectTargetPane);
            }
            fields.push(SecretsField::InjectCwd);
            fields.push(SecretsField::InjectLabel);
        }
        if supports_mutation(lookup, "run") == Some(true) {
            fields.push(SecretsField::RunCommand);
            fields.push(SecretsField::RunArgs);
        }
        fields
    }

    /// `field_specs` field → its current text.
    pub fn field_text(&self, field: SecretsField) -> &str {
        match field {
            SecretsField::InjectWorkspace => &self.inject_workspace,
            SecretsField::InjectTargetPane => &self.inject_target_pane,
            SecretsField::InjectCwd => &self.inject_cwd,
            SecretsField::InjectLabel => &self.inject_label,
            SecretsField::RunCommand => &self.run_command,
            SecretsField::RunArgs => &self.run_args,
        }
    }

    /// `field_specs` field → mutable slot for edits.
    pub fn field_slot(&mut self, field: SecretsField) -> &mut String {
        match field {
            SecretsField::InjectWorkspace => &mut self.inject_workspace,
            SecretsField::InjectTargetPane => &mut self.inject_target_pane,
            SecretsField::InjectCwd => &mut self.inject_cwd,
            SecretsField::InjectLabel => &mut self.inject_label,
            SecretsField::RunCommand => &mut self.run_command,
            SecretsField::RunArgs => &mut self.run_args,
        }
    }

    /// `pendingCopy` — the confirm dialog copy for the pending
    /// mutation; `names`/`env_names` are the current selection.
    pub fn pending_copy(
        &self,
        names: &[String],
        env_names: &[String],
    ) -> Option<SecretsPendingCopy> {
        match self.pending.as_ref()? {
            SecretsPendingMutation::Inject { options } => Some(SecretsPendingCopy {
                title: "Inject secrets into a new herdr surface?".to_string(),
                description: format!(
                    "Resolves {} and creates a {} carrying env {}. Values are injected into the surface's environment — never displayed.",
                    names.join(", "),
                    options.surface,
                    env_names.join(", ")
                ),
                confirm: "Inject",
            }),
            SecretsPendingMutation::Run { command, .. } => Some(SecretsPendingCopy {
                title: "Run command with resolved secrets?".to_string(),
                description: format!(
                    "Resolves {} and spawns `{}` with env {}. The child's stdio is inherited plugin-side and is NOT streamed through this surface — a silent successful run reports as a bridge error.",
                    names.join(", "),
                    command,
                    env_names.join(", ")
                ),
                confirm: "Run",
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.secrets/v1";

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "capability",
            "plugin": "rebuildup.secrets",
            "version": "0.1.1",
            "provider": {
                "name": "infisical",
                "domain": "https://secrets.rebuildup.dev/api",
                "cli": {
                    "bin": "infisical",
                    "available": true,
                    "version": "infisical version 0.45.14",
                },
                "project_id_configured": true,
                "reachability": { "status": "not_checked" },
            },
            "bindings": [
                {
                    "name": "deepseek",
                    "env": "DEEPSEEK_API_KEY",
                    "ref": "infisical:dev:/shared:DEEPSEEK_API_KEY",
                    "projectId": "proj-1",
                },
                { "name": "openai", "env": "OPENAI_API_KEY", "ref": "infisical:dev:/:OPENAI_KEY" },
            ],
            "invalid_bindings": [{ "name": "bad", "error": "env name is reserved" }],
            "config_warnings": ["managed-Cloud domain in use"],
            "credential_boundary": { "adr": "docs/adr/0027-…" },
            "commands": ["capability", "resolve", "run", "inject", "config"],
            "generated_at": "2026-01-03T00:00:00.000Z",
        })
    }

    fn resolve_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "resolve",
            "plugin": "rebuildup.secrets",
            "ok": false,
            "bindings": [
                {
                    "name": "deepseek",
                    "env": "DEEPSEEK_API_KEY",
                    "ref": "infisical:dev:/shared:DEEPSEEK_API_KEY",
                    "status": "resolved",
                },
                {
                    "name": "openai",
                    "env": "OPENAI_API_KEY",
                    "ref": "infisical:dev:/:OPENAI_KEY",
                    "status": "unresolved",
                    "detail": "secret OPENAI_KEY not found at dev:/",
                },
            ],
            "generated_at": "2026-01-03T00:00:01.000Z",
        })
    }

    fn inject_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "inject",
            "plugin": "rebuildup.secrets",
            "ok": true,
            "bindings": [
                {
                    "name": "deepseek",
                    "env": "DEEPSEEK_API_KEY",
                    "ref": "infisical:dev:/shared:DEEPSEEK_API_KEY",
                    "status": "resolved",
                },
            ],
            "injected": {
                "surface": "workspace",
                "workspace_id": "w9",
                "env_names": ["DEEPSEEK_API_KEY"],
            },
            "generated_at": "2026-01-03T00:00:02.000Z",
        })
    }

    /* ---- constants ---- */

    #[test]
    fn constants_match_the_pinned_contract() {
        assert_eq!(SECRETS_PLUGIN_ID, "rebuildup.secrets");
        assert_eq!(SECRETS_CONTRACT_PREFIX, "herdr-plugins.secrets/");
        assert_eq!(SECRETS_MUTATION_COMMANDS, ["run", "inject"]);
    }

    /* ---- argv builders ---- */

    #[test]
    fn resolve_argv_carries_only_binding_flags() {
        assert_eq!(
            secrets_resolve_args(&["deepseek".to_string(), "openai".to_string()]),
            vec!["--binding", "deepseek", "--binding", "openai"]
        );
        assert!(secrets_resolve_args(&[]).is_empty());
        assert!(secrets_resolve_args(&[String::new()]).is_empty());
    }

    #[test]
    fn run_argv_inserts_the_mandatory_separator() {
        // cli.ts parseArgs: everything after `--` is the wrapped command.
        assert_eq!(
            secrets_run_args(
                &["deepseek".to_string()],
                "infisical",
                &["run".to_string(), "--".to_string(), "env".to_string()],
            ),
            vec![
                "--binding",
                "deepseek",
                "--",
                "infisical",
                "run",
                "--",
                "env"
            ]
        );
    }

    #[test]
    fn inject_argv_maps_contract_flags_and_omits_unset_options() {
        let options = SecretsInjectOptions {
            surface: "pane".to_string(),
            target_pane_id: Some("w1:p2".to_string()),
            direction: Some("down".to_string()),
            cwd: Some("/repo".to_string()),
            label: Some("agent".to_string()),
            focus: true,
            ratio: Some(0.4),
            ..Default::default()
        };
        assert_eq!(
            secrets_inject_args(&["deepseek".to_string()], &options),
            vec![
                "--binding",
                "deepseek",
                "--surface",
                "pane",
                "--target-pane",
                "w1:p2",
                "--direction",
                "down",
                "--cwd",
                "/repo",
                "--label",
                "agent",
                "--focus",
                "--ratio",
                "0.4",
            ]
        );
        // workspace surface emits no targeting flags.
        assert_eq!(
            secrets_inject_args(
                &["a".to_string()],
                &SecretsInjectOptions {
                    surface: "workspace".to_string(),
                    ..Default::default()
                },
            ),
            vec!["--binding", "a", "--surface", "workspace"]
        );
        // --workspace only applies to tab/pane targets.
        assert_eq!(
            secrets_inject_args(
                &["a".to_string()],
                &SecretsInjectOptions {
                    surface: "tab".to_string(),
                    workspace_id: Some("w1".to_string()),
                    ..Default::default()
                },
            ),
            vec!["--binding", "a", "--surface", "tab", "--workspace", "w1"]
        );
        assert_eq!(
            secrets_inject_args(
                &["a".to_string()],
                &SecretsInjectOptions {
                    surface: "workspace".to_string(),
                    workspace_id: Some("w1".to_string()),
                    ..Default::default()
                },
            ),
            vec!["--binding", "a", "--surface", "workspace"]
        );
    }

    /* ---- doc parsers ---- */

    #[test]
    fn capability_parses_provider_bindings_warnings() {
        let cap = secrets_capability_from_doc(&capability_doc()).unwrap();
        assert_eq!(cap.contract, CONTRACT);
        assert_eq!(cap.version, "0.1.1");
        let provider = cap.provider.as_ref().unwrap();
        assert_eq!(provider.name.as_deref(), Some("infisical"));
        assert_eq!(
            provider.domain.as_deref(),
            Some("https://secrets.rebuildup.dev/api")
        );
        let cli = provider.cli.as_ref().unwrap();
        assert!(cli.available);
        assert_eq!(cli.version.as_deref(), Some("infisical version 0.45.14"));
        assert!(provider.project_id_configured);
        assert_eq!(
            provider
                .reachability
                .as_ref()
                .and_then(|r| r.status.as_deref()),
            Some("not_checked")
        );
        assert_eq!(cap.bindings.len(), 2);
        assert_eq!(cap.bindings[0].env.as_deref(), Some("DEEPSEEK_API_KEY"));
        assert_eq!(cap.bindings[0].project_id.as_deref(), Some("proj-1"));
        assert_eq!(cap.bindings[1].project_id, None);
        assert_eq!(
            cap.invalid_bindings,
            vec![SecretsInvalidBinding {
                name: "bad".to_string(),
                error: Some("env name is reserved".to_string()),
            }]
        );
        assert_eq!(cap.config_warnings, vec!["managed-Cloud domain in use"]);
        assert_eq!(supports(Some(Some(&cap)), "resolve"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "config"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "nope"), Some(false));
    }

    #[test]
    fn capability_accepts_mutation_commands_when_advertised() {
        let mut doc = capability_doc();
        doc["version"] = json!("0.2.0");
        doc["mutation_commands"] = json!(["run", "inject", "config"]);
        let cap = secrets_capability_from_doc(&doc).unwrap();
        assert!(cap.mutation_commands.contains("run"));
        // config is advertised as a mutation upstream but is NOT in
        // the local allowlist — it stays unofferable.
        assert_eq!(supports_mutation(Some(Some(&cap)), "run"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&cap)), "inject"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&cap)), "config"), Some(false));
        assert_eq!(
            supports_mutation(Some(Some(&cap)), "capability"),
            Some(false)
        );
    }

    #[test]
    fn resolve_parses_ok_false_reports_with_per_binding_statuses() {
        let report = secrets_resolve_from_doc(&resolve_doc()).unwrap();
        assert!(!report.ok);
        assert_eq!(report.bindings.len(), 2);
        assert_eq!(report.bindings[0].status, "resolved");
        assert_eq!(report.bindings[1].status, "unresolved");
        assert!(report.bindings[1]
            .detail
            .as_deref()
            .unwrap()
            .contains("not found"));
    }

    #[test]
    fn inject_parses_env_names_and_surface_ids_never_values() {
        let result = secrets_inject_from_doc(&inject_doc()).unwrap();
        assert_eq!(result.surface.as_deref(), Some("workspace"));
        assert_eq!(result.workspace_id.as_deref(), Some("w9"));
        assert_eq!(result.env_names, vec!["DEEPSEEK_API_KEY".to_string()]);
    }

    #[test]
    fn parsers_reject_foreign_contracts_and_wrong_commands() {
        assert!(secrets_capability_from_doc(&json!({
            "contract": "herdr-plugins.machines/v1"
        }))
        .is_none());
        assert!(secrets_resolve_from_doc(&json!({
            "contract": "other/v9",
            "command": "resolve"
        }))
        .is_none());
        assert!(secrets_resolve_from_doc(&json!({
            "contract": CONTRACT,
            "command": "run",
            "bindings": []
        }))
        .is_none());
        assert!(secrets_inject_from_doc(&json!({
            "contract": CONTRACT,
            "command": "inject",
            "ok": false,
            "injected": {}
        }))
        .is_none());
        assert!(secrets_resolve_from_doc(&json!({})).is_none());
    }

    #[test]
    fn secret_values_are_never_captured() {
        // Even if a buggy/future plugin emitted a value field, the
        // parsers must not carry it into any model the UI can render.
        let leaked = "sk-live-FAKE-SECRET-123";
        let mut resolve = resolve_doc();
        for b in resolve["bindings"].as_array_mut().unwrap() {
            b["value"] = json!(leaked);
        }
        resolve["env"] = json!({ "DEEPSEEK_API_KEY": leaked });
        let report = secrets_resolve_from_doc(&resolve).unwrap();
        assert!(!format!("{report:?}").contains(leaked));

        let mut inject = inject_doc();
        inject["injected"]["values"] = json!({ "DEEPSEEK_API_KEY": leaked });
        let result = secrets_inject_from_doc(&inject).unwrap();
        assert!(!format!("{result:?}").contains(leaked));

        let mut cap = capability_doc();
        for b in cap["bindings"].as_array_mut().unwrap() {
            b["value"] = json!(leaked);
        }
        cap["resolved"] = json!({ "DEEPSEEK_API_KEY": leaked });
        let capability = secrets_capability_from_doc(&cap).unwrap();
        assert!(!format!("{capability:?}").contains(leaked));

        // argv builders have no value input at all — only names/flags.
        let run_argv = secrets_run_args(&["deepseek".to_string()], "env", &[]);
        assert!(!run_argv.iter().any(|a| a.contains(leaked)));
        let inject_argv = secrets_inject_args(
            &["deepseek".to_string()],
            &SecretsInjectOptions {
                surface: "workspace".to_string(),
                ..Default::default()
            },
        );
        assert!(!inject_argv.iter().any(|a| a.contains(leaked)));
    }

    /* ---- capability gating ---- */

    #[test]
    fn mutations_require_local_allowlist_and_advertised_command() {
        let cap = secrets_capability_from_doc(&capability_doc()).unwrap();
        // Pinned plugin v0.1.1 has no mutation_commands field —
        // gating falls back to the advertised commands list.
        assert_eq!(supports_mutation(Some(Some(&cap)), "run"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&cap)), "inject"), Some(true));
        // Reads and out-of-allowlist commands stay closed.
        for command in ["capability", "resolve", "config", "nope"] {
            assert_eq!(supports_mutation(Some(Some(&cap)), command), Some(false));
        }
        // Probe states mirror secretsSupports: None = probing.
        assert_eq!(supports_mutation(None, "run"), None);
        assert_eq!(supports_mutation(Some(None), "run"), Some(false));
    }

    #[test]
    fn explicit_mutation_commands_deny_overrides_commands() {
        let mut doc = capability_doc();
        doc["mutation_commands"] = json!(["inject"]); // run deliberately absent
        let cap = secrets_capability_from_doc(&doc).unwrap();
        assert_eq!(supports_mutation(Some(Some(&cap)), "run"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&cap)), "inject"), Some(true));
    }

    /* ---- error classification ---- */

    #[test]
    fn boundary_codes_map_to_the_shared_taxonomy() {
        assert_eq!(
            classify_secrets_error("plugin_not_installed", "x").reason,
            SecretsUnavailableReason::NotInstalled
        );
        assert_eq!(
            classify_secrets_error("plugin_disabled", "").reason,
            SecretsUnavailableReason::Disabled
        );
        assert_eq!(
            classify_secrets_error("plugin_incompatible", "").reason,
            SecretsUnavailableReason::Incompatible
        );
        assert_eq!(
            classify_secrets_error("plugin_timeout", "").reason,
            SecretsUnavailableReason::Unreachable
        );
        // Plugin-side kinds (resolution_failed/config_error/
        // spawn_failed) stay "error" with verbatim detail.
        let classified = classify_secrets_error(
            "resolution_failed",
            "one or more bindings could not be resolved",
        );
        assert_eq!(classified.reason, SecretsUnavailableReason::Error);
        assert!(classified.detail.contains("could not be resolved"));
        assert_eq!(
            classify_secrets_error("", "boom").reason,
            SecretsUnavailableReason::Error
        );
    }

    #[test]
    fn error_text_appends_kind_and_hint_verbatim() {
        let classified = classify_secrets_error("resolution_failed", "bindings failed");
        let fields = json!({ "kind": "resolution_failed", "hint": "check refs" });
        assert_eq!(
            secrets_error_text(&classified, Some(&fields)),
            "error — bindings failed [resolution_failed] (check refs)"
        );
        assert_eq!(
            secrets_error_text(&classified, None),
            "error — bindings failed"
        );
    }

    /* ---- store ---- */

    #[test]
    fn store_refresh_lifecycle_keeps_last_good_capability() {
        let mut store = SecretsStore::new();
        let cap = secrets_capability_from_doc(&capability_doc());
        assert!(store.begin_refresh("m1", 1_000));
        assert_eq!(
            store.state("m1").unwrap().status,
            Some(SecretsMachineStatus::Loading)
        );
        store.end_refresh("m1");
        store.apply_ready("m1", CONTRACT.to_string(), "0.1.1".to_string(), cap.clone());
        assert!(matches!(
            store.state("m1").unwrap().status,
            Some(SecretsMachineStatus::Ready { .. })
        ));
        // A later failure keeps the last-good capability.
        store.begin_refresh("m1", 2_000);
        store.end_refresh("m1");
        store.apply_unavailable("m1", SecretsUnavailableReason::Disabled, None);
        let state = store.state("m1").unwrap();
        assert_eq!(
            state.status,
            Some(SecretsMachineStatus::Unavailable {
                reason: SecretsUnavailableReason::Disabled,
                detail: None,
            })
        );
        assert!(state.capability.is_some());
    }

    /* ---- dialog view state ---- */

    #[test]
    fn dialog_selection_and_options_snapshot() {
        let cap = secrets_capability_from_doc(&capability_doc()).unwrap();
        let mut dialog = SecretsDialog::new("m1");
        dialog.toggle_binding("deepseek");
        dialog.toggle_binding("openai");
        dialog.toggle_binding("deepseek"); // toggle off
        assert_eq!(dialog.selected_names(&cap), vec!["openai".to_string()]);
        assert_eq!(
            dialog.selected_env_names(&cap),
            vec!["OPENAI_API_KEY".to_string()]
        );

        dialog.inject_surface = "pane".to_string();
        dialog.inject_workspace = " w9 ".to_string();
        dialog.inject_target_pane = "w1:p2".to_string();
        dialog.inject_direction = "down".to_string();
        dialog.inject_cwd = " /repo ".to_string();
        dialog.inject_label = " agent ".to_string();
        let options = dialog.inject_options();
        assert_eq!(options.surface, "pane");
        assert_eq!(options.workspace_id.as_deref(), Some("w9"));
        assert_eq!(options.target_pane_id.as_deref(), Some("w1:p2"));
        assert_eq!(options.direction.as_deref(), Some("down"));
        assert_eq!(options.cwd.as_deref(), Some("/repo"));
        assert_eq!(options.label.as_deref(), Some("agent"));

        // workspace surface keeps workspaceId in the options (the TS
        // does); `secretsInjectArgs` is what drops the flag, and
        // direction is only snapshotted for pane.
        dialog.inject_surface = "workspace".to_string();
        let options = dialog.inject_options();
        assert_eq!(options.workspace_id.as_deref(), Some("w9"));
        assert_eq!(options.direction, None);
        let argv = secrets_inject_args(&["deepseek".to_string()], &options);
        assert!(!argv.iter().any(|a| a == "--workspace"));
        assert_eq!(&argv[..3], ["--binding", "deepseek", "--surface"]);
    }

    #[test]
    fn pending_copy_describes_the_mutation_honestly() {
        let mut dialog = SecretsDialog::new("m1");
        dialog.pending = Some(SecretsPendingMutation::Run {
            command: "env".to_string(),
            args: String::new(),
        });
        let copy = dialog
            .pending_copy(&["deepseek".to_string()], &["DEEPSEEK_API_KEY".to_string()])
            .unwrap();
        assert_eq!(copy.title, "Run command with resolved secrets?");
        assert!(copy.description.contains("`env`"));
        assert!(copy.description.contains("NOT streamed"));
        assert_eq!(copy.confirm, "Run");

        dialog.pending = Some(SecretsPendingMutation::Inject {
            options: SecretsInjectOptions {
                surface: "workspace".to_string(),
                ..Default::default()
            },
        });
        let copy = dialog
            .pending_copy(&["deepseek".to_string()], &["DEEPSEEK_API_KEY".to_string()])
            .unwrap();
        assert_eq!(copy.title, "Inject secrets into a new herdr surface?");
        assert_eq!(copy.confirm, "Inject");
    }

    #[test]
    fn field_specs_follow_the_ts_conditionals() {
        let cap = secrets_capability_from_doc(&capability_doc()).unwrap();
        let mut dialog = SecretsDialog::new("m1");
        // No selection → no fields (the TS hint branch).
        assert!(dialog.field_specs(Some(&cap)).is_empty());
        dialog.toggle_binding("deepseek");
        // workspace surface + both mutations → cwd, label, command, args.
        assert_eq!(
            dialog.field_specs(Some(&cap)),
            vec![
                SecretsField::InjectCwd,
                SecretsField::InjectLabel,
                SecretsField::RunCommand,
                SecretsField::RunArgs,
            ]
        );
        // pane surface adds workspace + target pane before cwd.
        dialog.inject_surface = "pane".to_string();
        assert_eq!(
            dialog.field_specs(Some(&cap)),
            vec![
                SecretsField::InjectWorkspace,
                SecretsField::InjectTargetPane,
                SecretsField::InjectCwd,
                SecretsField::InjectLabel,
                SecretsField::RunCommand,
                SecretsField::RunArgs,
            ]
        );
        // tab surface drops the target pane.
        dialog.inject_surface = "tab".to_string();
        assert_eq!(
            dialog.field_specs(Some(&cap)),
            vec![
                SecretsField::InjectWorkspace,
                SecretsField::InjectCwd,
                SecretsField::InjectLabel,
                SecretsField::RunCommand,
                SecretsField::RunArgs,
            ]
        );
        // capability unresolved → no fields.
        assert!(dialog.field_specs(None).is_empty());
        // field text/slot round-trip.
        dialog.field_slot(SecretsField::RunCommand).push_str("env");
        assert_eq!(dialog.field_text(SecretsField::RunCommand), "env");
    }
}
