//! Text generation plugin surface state (issue #716) — the Rust port
//! of `src/shell/plugins/platform/textgen.ts`, the ADR-0011 consumer of the
//! `rebuildup.textgen` plugin (`herdr-plugins.textgen/v1` pinned at
//! rebuildup/hoxay-plugins@d23205af, v0.9.0 — textgen-v1, plugin
//! v0.7.0+; issues #442/#458).
//!
//! Semantics ported one-to-one:
//!
//! - The contract has NO list/history/result commands: `generate`
//!   results are returned to the caller and never persisted
//!   plugin-side, so the surface shows the latest result transiently
//!   and labels it "not retained" (retention gap recorded upstream as
//!   rebuildup/hoxay-plugins#249). Generation and application stay
//!   separated — adopting a result is always the caller's explicit
//!   action, never automatic.
//! - `capability` is the eager per-machine read (task×path matrix,
//!   agent/api provider matrix, guards, git-integration status,
//!   redacted config warnings); `git-context` is a lazy read-only
//!   preview; `generate` is the single allowlisted mutation —
//!   `watch-next-prompt` and the `config` writes stay gated off
//!   (`TEXTGEN_MUTATION_COMMANDS`).
//! - `generate` input travels on the plugin CLI's stdin (the
//!   `plugin_call` `stdin` field): the contract reads a JSON object
//!   from stdin/`--input`, and `--input FILE` has no remote write
//!   channel. `--raw` is never passed.
//! - The `generate` exec timeout is generous: an explicit `--timeout`
//!   gets a 90 s overhead buffer for pane setup/teardown; otherwise
//!   the call allows the maximum per-task window (600 s).
//! - Mutation gating is the local allowlist intersected with
//!   advertised `mutation_commands` AND `commands` — a partial plugin
//!   build fails closed. Boundary codes map through the shared
//!   `plugin_boundary_reason` table; plugin-side kinds
//!   (`git_unavailable`, `task_not_opted_in`, `quota_exceeded`,
//!   `provider_*`, …) stay `error` with verbatim detail and the
//!   structured `error.hint` rides `ApiError.fields` verbatim.
//! - A capability failure keeps the machine `unavailable` but
//!   retains the last-good capability document on EVERY path —
//!   unlike artifacts, even the plugin-list early exits carry
//!   `previous.capability` forward in the TS store.
//!
//! Like [`crate::artifacts::ArtifactsStore`] this module is pure
//! state: document parsing, argv/stdin construction, gating verdicts,
//! the per-machine status machine, the surface probe cache and the
//! dialog view state. Frame issuance and `rpc_result` correlation
//! live in the view layer (the dialog suite).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::git::{plugin_boundary_reason, PluginBoundaryReason};

pub const TEXTGEN_PLUGIN_ID: &str = "rebuildup.textgen";
pub const TEXTGEN_CONTRACT_PREFIX: &str = "herdr-plugins.textgen/";
/// Read commands this surface requires.
pub const REQUIRED_COMMANDS: [&str; 1] = ["capability"];
/// Mutation commands this surface may invoke — `generate` only
/// (issue #458); `watch-next-prompt`/`config` writes stay gated.
pub const TEXTGEN_MUTATION_COMMANDS: [&str; 1] = ["generate"];
/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` — the surface
/// `textgenCapability` probe cache.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
/// `GENERATE_TIMEOUT_MS` — the no-explicit-timeout call bound (the
/// maximum per-task window).
pub const GENERATE_TIMEOUT_MS: u64 = 600_000;
/// `GENERATE_TIMEOUT_OVERHEAD_MS` — pane setup/teardown buffer added
/// to an explicit `--timeout`.
pub const GENERATE_TIMEOUT_OVERHEAD_MS: u64 = 90_000;
/// `GIT_TASK_FALLBACK` — git tasks assumed when the capability probe
/// has not resolved or advertises none.
pub const GIT_TASK_FALLBACK: [&str; 3] = ["branch_name", "commit_message", "pr_content"];
/// `GIT_PANE_TASKS` — contract-fixed git tasks accepting `--git-pane`.
pub const GIT_PANE_TASKS: [&str; 3] = ["branch_name", "commit_message", "pr_content"];

/* ------------------------------ model --------------------------------- */

/// `TextgenUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10) plus the plugin-side `error` bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextgenUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl TextgenUnavailableReason {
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
pub fn unavailable_label(reason: TextgenUnavailableReason) -> &'static str {
    match reason {
        TextgenUnavailableReason::NotInstalled => "textgen plugin not installed",
        TextgenUnavailableReason::Disabled => "textgen plugin disabled",
        TextgenUnavailableReason::Incompatible => "textgen contract incompatible",
        TextgenUnavailableReason::Unreachable => "textgen host unreachable",
        TextgenUnavailableReason::Error => "textgen unavailable",
    }
}

/// `TextgenMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum TextgenMachineStatus {
    Loading,
    Ready { contract: String, version: String },
    Unavailable {
        reason: TextgenUnavailableReason,
        detail: Option<String>,
    },
}

/// `TextgenMachineState` — one machine's textgen projection. A
/// capability failure keeps the machine `unavailable` but retains the
/// last-good `capability` document on every path.
#[derive(Debug, Clone, Default)]
pub struct TextgenMachineState {
    pub status: Option<TextgenMachineStatus>,
    /// Latest parsed `capability` document; `None` until the first success.
    pub capability: Option<TextgenCapability>,
    /// Classified failure detail when the last capability fetch failed
    /// (the TS store never sets it — kept for shape parity).
    pub capability_error: Option<String>,
}

/* ---- capability model ---- */

/// `TextgenTask` — one task row from the contract's task registry.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenTask {
    pub kind: String,
    pub description: Option<String>,
    /// Execution paths allowed: agent | api | cli (cli unsupported).
    pub paths: Vec<String>,
    pub input_fields: Vec<String>,
    pub required_input: Vec<String>,
    /// Output shape: text | text_list | pr_content.
    pub output: Option<String>,
    pub max_output_chars: Option<f64>,
    pub requires_opt_in: bool,
    /// Plugin's opt-in explanation (requires_opt_in tasks only).
    pub opt_in: Option<String>,
}

/// `TextgenAgentProvider` — `providers.agent[]` row.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenAgentProvider {
    pub id: String,
    pub path: Option<String>,
    pub kind: Option<String>,
    pub enabled: bool,
    /// manifest | not_in_manifests | unverified — verbatim.
    pub availability: Option<String>,
    pub warning: Option<String>,
    pub model: Option<String>,
    pub cost_note: Option<String>,
}

/// `TextgenApiProvider` — `providers.api[]` row; never carries key
/// material.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenApiProvider {
    pub id: String,
    pub path: Option<String>,
    pub generator: Option<String>,
    pub kind: Option<String>,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub enabled: bool,
    pub credential_configured: bool,
    pub cost_note: Option<String>,
}

/// `TextgenCliProvider` — `providers.cli`, always `unsupported` per
/// ADR-0017, rendered verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenCliProvider {
    pub status: Option<String>,
    pub reason: Option<String>,
}

/// `providers` section — agent/api rows plus the cli verdict.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextgenProviders {
    pub agent: Vec<TextgenAgentProvider>,
    pub api: Vec<TextgenApiProvider>,
    pub cli: Option<TextgenCliProvider>,
}

/// `TextgenGuards` — expensive-task opt-in and the soft quota probe.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenGuards {
    pub expensive_task_opt_in: bool,
    pub quota_enabled: bool,
    pub quota_max_used_percent: Option<f64>,
    pub quota_provider: Option<String>,
}

/// `TextgenGitIntegration` — resolved path to the rebuildup.git
/// plugin or a reason.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenGitIntegration {
    pub status: Option<String>,
    pub plugin_id: Option<String>,
    pub plugin_root: Option<String>,
    pub resolved_via: Option<String>,
    pub contract: Option<String>,
    pub git_tasks: Vec<String>,
    pub error: Option<String>,
}

/// `TextgenCapability` — parsed `capability` document. Fields stay
/// nullable/open so additive contract values render verbatim instead
/// of being rejected; `config` is the plugin's own redacted view
/// (never key material) and is not retained.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenCapability {
    pub contract_ok: bool,
    pub contract: String,
    pub version: String,
    pub plugin: Option<String>,
    pub tasks: Vec<TextgenTask>,
    pub guards: Option<TextgenGuards>,
    pub agent_providers: Vec<TextgenAgentProvider>,
    pub api_providers: Vec<TextgenApiProvider>,
    pub cli_provider: Option<TextgenCliProvider>,
    pub agent_manifests: Option<String>,
    pub git_integration: Option<TextgenGitIntegration>,
    /// `commands` set — the top-level advertised commands.
    pub commands: BTreeSet<String>,
    /// `mutation_commands` set.
    pub mutation_commands: BTreeSet<String>,
    pub config_warnings: Vec<String>,
    pub generated_at: Option<String>,
}

/* ---- read reports ---- */

/// `TextgenGitContextReport` — `git-context` response, read-only
/// preview of collected task input.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenGitContextReport {
    pub task: Option<String>,
    pub pane_id: Option<String>,
    pub git_plugin_root: Option<String>,
    pub repo_root: Option<String>,
    pub branch: Option<String>,
    /// Collected input fields the task would receive (untrusted text).
    pub input: serde_json::Map<String, Value>,
    /// git-v1 commands/file probes that fed the input, verbatim.
    pub sources: Vec<String>,
    pub warnings: Vec<String>,
}

/// `TextgenGenerateGitContext` — the `git_context` block of a
/// `generate` result.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenGenerateGitContext {
    pub pane_id: Option<String>,
    pub repo_root: Option<String>,
    pub branch: Option<String>,
    pub sources: Vec<String>,
}

/// `TextgenGenerateResult` — `generate` success document. `result`
/// stays a raw `Value` — its shape is per-task (`text` string,
/// `text_list` string[], `pr_content` {title,body}); the surface
/// renders it against `task.output`. Everything else is verbatim
/// plugin output.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenGenerateResult {
    pub task: Option<String>,
    pub provider: Option<String>,
    pub path: Option<String>,
    pub model: Option<String>,
    pub result: Value,
    pub elapsed_ms: Option<f64>,
    pub warnings: Vec<String>,
    /// Present when `--git-pane` collection fed the input.
    pub git_context: Option<TextgenGenerateGitContext>,
}

/* --------------------------- doc helpers ------------------------------ */

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn s(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

fn bool_true(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool) == Some(true)
}

fn str_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn str_set(value: Option<&Value>) -> BTreeSet<String> {
    str_array(value).into_iter().collect()
}

/// `contract.startsWith(TEXTGEN_CONTRACT_PREFIX)` — the textgen
/// parsers REQUIRE the prefix outright (unlike the artifacts
/// tolerant guard): a missing or foreign contract rejects.
fn contract_prefix(doc: &Value) -> bool {
    doc.get("contract")
        .and_then(Value::as_str)
        .is_some_and(|c| c.starts_with(TEXTGEN_CONTRACT_PREFIX))
}

fn task_from_doc(raw: &Value) -> Option<TextgenTask> {
    if !is_record(raw) {
        return None;
    }
    let kind = s(raw.get("kind")).filter(|k| !k.is_empty())?;
    Some(TextgenTask {
        kind,
        description: s(raw.get("description")),
        paths: str_array(raw.get("paths")),
        input_fields: str_array(raw.get("input_fields")),
        required_input: str_array(raw.get("required_input")),
        output: s(raw.get("output")),
        max_output_chars: num(raw.get("max_output_chars")),
        requires_opt_in: bool_true(raw.get("requires_opt_in")),
        opt_in: s(raw.get("opt_in")),
    })
}

fn agent_provider_from_doc(raw: &Value) -> Option<TextgenAgentProvider> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id")).filter(|i| !i.is_empty())?;
    Some(TextgenAgentProvider {
        id,
        path: s(raw.get("path")),
        kind: s(raw.get("kind")),
        // `enabled !== false` — absent means enabled.
        enabled: raw.get("enabled").and_then(Value::as_bool) != Some(false),
        availability: s(raw.get("availability")),
        warning: s(raw.get("warning")),
        model: s(raw.get("model")),
        cost_note: s(raw.get("cost_note")),
    })
}

fn api_provider_from_doc(raw: &Value) -> Option<TextgenApiProvider> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id")).filter(|i| !i.is_empty())?;
    Some(TextgenApiProvider {
        id,
        path: s(raw.get("path")),
        generator: s(raw.get("generator")),
        kind: s(raw.get("kind")),
        endpoint: s(raw.get("endpoint")),
        model: s(raw.get("model")),
        // `enabled === true` — absent means disabled.
        enabled: bool_true(raw.get("enabled")),
        credential_configured: bool_true(raw.get("credential_configured")),
        cost_note: s(raw.get("cost_note")),
    })
}

fn providers_from_doc(raw: Option<&Value>) -> TextgenProviders {
    let Some(raw) = raw.filter(|v| is_record(v)) else {
        return TextgenProviders::default();
    };
    let agent = raw
        .get("agent")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(agent_provider_from_doc).collect())
        .unwrap_or_default();
    let api = raw
        .get("api")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(api_provider_from_doc).collect())
        .unwrap_or_default();
    let cli_raw = raw.get("cli").filter(|v| is_record(v));
    TextgenProviders {
        agent,
        api,
        cli: cli_raw.map(|c| TextgenCliProvider {
            status: s(c.get("status")),
            reason: s(c.get("reason")),
        }),
    }
}

fn guards_from_doc(raw: Option<&Value>) -> Option<TextgenGuards> {
    let raw = raw.filter(|v| is_record(v))?;
    let quota = raw.get("quota_check").filter(|v| is_record(v));
    Some(TextgenGuards {
        expensive_task_opt_in: bool_true(raw.get("expensive_task_opt_in")),
        quota_enabled: quota.and_then(|q| q.get("enabled")).and_then(Value::as_bool) == Some(true),
        quota_max_used_percent: quota.and_then(|q| num(q.get("max_used_percent"))),
        quota_provider: quota.and_then(|q| s(q.get("provider"))),
    })
}

fn git_integration_from_doc(raw: Option<&Value>) -> Option<TextgenGitIntegration> {
    let integrations = raw.filter(|v| is_record(v))?;
    let git = integrations.get("git").filter(|v| is_record(v))?;
    Some(TextgenGitIntegration {
        status: s(git.get("status")),
        plugin_id: s(git.get("plugin_id")),
        plugin_root: s(git.get("plugin_root")),
        resolved_via: s(git.get("resolved_via")),
        contract: s(git.get("contract")),
        git_tasks: str_array(git.get("git_tasks")),
        error: s(git.get("error")),
    })
}

/// `textgenCapabilityFromDoc` — normalize a `capability` document;
/// `None` on a foreign/missing contract.
pub fn textgen_capability_from_doc(doc: &Value) -> Option<TextgenCapability> {
    if !contract_prefix(doc) {
        return None;
    }
    let tasks: Vec<TextgenTask> = doc
        .get("tasks")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(task_from_doc).collect())
        .unwrap_or_default();
    let providers = providers_from_doc(doc.get("providers"));
    Some(TextgenCapability {
        contract_ok: true,
        contract: s(doc.get("contract")).unwrap_or_default(),
        version: s(doc.get("version")).unwrap_or_default(),
        plugin: s(doc.get("plugin")),
        tasks,
        guards: guards_from_doc(doc.get("guards")),
        agent_providers: providers.agent,
        api_providers: providers.api,
        cli_provider: providers.cli,
        agent_manifests: s(doc.get("agent_manifests")),
        git_integration: git_integration_from_doc(doc.get("integrations")),
        commands: str_set(doc.get("commands")),
        mutation_commands: str_set(doc.get("mutation_commands")),
        config_warnings: str_array(doc.get("config_warnings")),
        generated_at: s(doc.get("generated_at")),
    })
}

/// `textgenGitContextFromDoc` — `git-context` document; `None` on a
/// foreign contract, wrong command or non-ok envelope.
pub fn textgen_git_context_from_doc(doc: &Value) -> Option<TextgenGitContextReport> {
    if !contract_prefix(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("git-context") {
        return None;
    }
    if !bool_true(doc.get("ok")) {
        return None;
    }
    let git_plugin = doc.get("git_plugin").filter(|v| is_record(v));
    let input = doc
        .get("input")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    Some(TextgenGitContextReport {
        task: s(doc.get("task")),
        pane_id: s(doc.get("pane_id")),
        git_plugin_root: git_plugin.and_then(|g| s(g.get("plugin_root"))),
        repo_root: s(doc.get("repo_root")),
        branch: s(doc.get("branch")),
        input,
        sources: str_array(doc.get("sources")),
        warnings: str_array(doc.get("warnings")),
    })
}

/// `textgenGenerateFromDoc` — `generate` document; `None` on a
/// foreign contract, wrong command, failure envelope or a missing
/// `result` key.
pub fn textgen_generate_from_doc(doc: &Value) -> Option<TextgenGenerateResult> {
    if !contract_prefix(doc) {
        return None;
    }
    if doc.get("command").and_then(Value::as_str) != Some("generate") {
        return None;
    }
    if !bool_true(doc.get("ok")) {
        return None;
    }
    let result = doc.get("result")?.clone();
    let git_raw = doc.get("git_context").filter(|v| is_record(v));
    Some(TextgenGenerateResult {
        task: s(doc.get("task")),
        provider: s(doc.get("provider")),
        path: s(doc.get("path")),
        model: s(doc.get("model")),
        result,
        elapsed_ms: num(doc.get("elapsed_ms")),
        warnings: str_array(doc.get("warnings")),
        git_context: git_raw.map(|g| TextgenGenerateGitContext {
            pane_id: s(g.get("pane_id")),
            repo_root: s(g.get("repo_root")),
            branch: s(g.get("branch")),
            sources: str_array(g.get("sources")),
        }),
    })
}

/* ------------------------------ errors -------------------------------- */

/// `classifyTextgenError` result — boundary unavailability or a
/// plugin-side `error` with verbatim detail.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedTextgenError {
    pub reason: TextgenUnavailableReason,
    pub detail: String,
}

/// `classifyTextgenError` — boundary codes map via the shared table;
/// plugin-side `kind` values become `error` with the plugin's own
/// wording — nothing is fabricated.
pub fn classify_textgen_error(code: &str, detail: &str) -> ClassifiedTextgenError {
    let reason = match plugin_boundary_reason(code) {
        Some(PluginBoundaryReason::NotInstalled) => TextgenUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => TextgenUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => TextgenUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => TextgenUnavailableReason::Unreachable,
        None => TextgenUnavailableReason::Error,
    };
    ClassifiedTextgenError {
        reason,
        detail: detail.to_string(),
    }
}

/// `textgenErrorHint` — the plugin's structured `error.hint` carried
/// across the bridge in `ApiError.fields`. Verbatim or `None`.
pub fn error_hint(fields: Option<&Value>) -> Option<String> {
    fields?.get("hint")?.as_str().map(str::to_string)
}

/// `errorText` — the surface's failure phrasing:
/// `reason[ — detail][ (hint)]`.
pub fn error_text(classified: &ClassifiedTextgenError, hint: Option<&str>) -> String {
    let mut text = classified.reason.as_str().to_string();
    if !classified.detail.is_empty() {
        text.push_str(" — ");
        text.push_str(&classified.detail);
    }
    if let Some(hint) = hint {
        text.push_str(" (");
        text.push_str(hint);
        text.push(')');
    }
    text
}

/* --------------------------- argv builders (pure) --------------------- */

/// `TextgenGenerateOptions` — `generate` call options. The task input
/// JSON is NOT argv: it travels on the plugin CLI's stdin via the
/// `plugin_call` `stdin` field.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextgenGenerateOptions {
    pub task: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// git tasks only: collect repository context through rebuildup.git
    /// (`--git-pane`).
    pub pane_id: Option<String>,
    pub git_root: Option<String>,
    pub cwd: Option<String>,
    pub timeout_ms: Option<u64>,
    pub allow_expensive: bool,
}

/// `textgenGenerateArgs` — `generate --task <kind> [--provider <id>]
/// [--model <m>] [--timeout MS] [--cwd DIR] [--git-pane <pane>]
/// [--git-root <dir>] [--allow-expensive]`. Empty optionals are
/// omitted; `--raw` is never passed.
pub fn textgen_generate_args(options: &TextgenGenerateOptions) -> Vec<String> {
    let mut args = vec!["--task".to_string(), options.task.clone()];
    if let Some(provider) = options.provider.as_deref().filter(|p| !p.is_empty()) {
        args.push("--provider".to_string());
        args.push(provider.to_string());
    }
    if let Some(model) = options.model.as_deref().filter(|m| !m.is_empty()) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(timeout) = options.timeout_ms {
        args.push("--timeout".to_string());
        args.push(timeout.to_string());
    }
    if let Some(cwd) = options.cwd.as_deref().filter(|c| !c.is_empty()) {
        args.push("--cwd".to_string());
        args.push(cwd.to_string());
    }
    if let Some(pane) = options.pane_id.as_deref().filter(|p| !p.is_empty()) {
        args.push("--git-pane".to_string());
        args.push(pane.to_string());
    }
    if let Some(root) = options.git_root.as_deref().filter(|r| !r.is_empty()) {
        args.push("--git-root".to_string());
        args.push(root.to_string());
    }
    if options.allow_expensive {
        args.push("--allow-expensive".to_string());
    }
    args
}

/// `runTextgenGenerate` timeout — an explicit `--timeout` gets a 90 s
/// overhead buffer for pane setup/teardown capped at the maximum
/// per-task window; otherwise the call allows the maximum window.
pub fn textgen_generate_timeout_ms(timeout_ms: Option<u64>) -> u64 {
    match timeout_ms {
        Some(ms) => (ms.saturating_add(GENERATE_TIMEOUT_OVERHEAD_MS)).min(GENERATE_TIMEOUT_MS),
        None => GENERATE_TIMEOUT_MS,
    }
}

/// `runTextgenGenerate` stdin payload — the TS input filter reduced
/// to a function: strings pass trimmed-non-empty, finite numbers pass,
/// everything else is dropped so the plugin's "optional fields must
/// be non-empty when present" rule never trips on blank input. The
/// result is the compact JSON object the CLI reads from stdin.
pub fn textgen_generate_stdin(input: &serde_json::Map<String, Value>) -> String {
    let mut out = serde_json::Map::new();
    for (key, value) in input {
        match value {
            Value::String(text) => {
                if !text.trim().is_empty() {
                    out.insert(key.clone(), Value::String(text.clone()));
                }
            }
            Value::Number(n)
                if n.as_f64().is_some_and(f64::is_finite) => {
                    out.insert(key.clone(), value.clone());
                }
            _ => {}
        }
    }
    Value::Object(out).to_string()
}

/// `TextgenGitContextOptions` — `git-context` call options.
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenGitContextOptions {
    pub task: String,
    pub pane_id: String,
    pub git_root: Option<String>,
}

/// `textgenGitContextArgs` — `git-context --task <kind> --git-pane
/// <pane> [--git-root <dir>]`. Read-only: runs the same collection
/// `generate --git-pane` performs without invoking any provider.
/// Session/socket targeting stays CallOptions-level, never argv.
pub fn textgen_git_context_args(options: &TextgenGitContextOptions) -> Vec<String> {
    let mut args = vec![
        "--task".to_string(),
        options.task.clone(),
        "--git-pane".to_string(),
        options.pane_id.clone(),
    ];
    if let Some(root) = options.git_root.as_deref().filter(|r| !r.is_empty()) {
        args.push("--git-root".to_string());
        args.push(root.to_string());
    }
    args
}

/* ---------------------------- capability ------------------------------ */

/// `capabilityOk` — the refresh-chain gate: contract prefix plus the
/// required `commands` entries. Returns `(contract, version)`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(TEXTGEN_CONTRACT_PREFIX) {
        return None;
    }
    let commands = doc.get("commands")?.as_array()?;
    for required in REQUIRED_COMMANDS {
        if !commands.iter().any(|c| c.as_str() == Some(required)) {
            return None;
        }
    }
    Some((contract, s(doc.get("version")).unwrap_or_default()))
}

/// `CapabilityLookup` — the TS `cap: TextgenCapability | null |
/// undefined`: `None` = probing, `Some(None)` = resolved failure,
/// `Some(Some(cap))` = resolved document.
pub type CapabilityLookup<'a> = Option<Option<&'a TextgenCapability>>;

/// `textgenSupports` — true when the host advertises a top-level
/// `command`; `None` cap = probing, `Some(None)` = unsupported.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => Some(cap.commands.contains(command)),
    }
}

/// `textgenSupportsMutation` — `generate` is allowlisted and
/// additionally requires the plugin to advertise it in BOTH
/// `mutation_commands` and `commands`; everything else fails closed.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(cap)) => {
            if !TEXTGEN_MUTATION_COMMANDS.contains(&command) {
                return Some(false);
            }
            Some(
                cap.mutation_commands.contains(command) && cap.commands.contains(command),
            )
        }
    }
}

/* ------------------------------ store --------------------------------- */

/// `SNAPSHOT_REFRESH_MIN_MS` — the same per-machine refresh throttle
/// the sibling plugin stores apply to the dialog-open window.
pub const SNAPSHOT_REFRESH_MIN_MS: u64 = 15_000;

/// `TextgenStore` — the per-machine projection map plus the refresh
/// dedup the TS `inflight` map provides. Frame issuance stays in the
/// view; this type owns status/capability truth.
#[derive(Debug, Default)]
pub struct TextgenStore {
    states: HashMap<String, TextgenMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// Capability documents keyed by machine with fetch timestamps —
    /// the TS `capabilityCache` TTLs (30 s ok / 10 s err) feeding the
    /// surface's `textgenCapability` probe.
    capabilities: HashMap<String, (Option<TextgenCapability>, u64)>,
    /// Machines with a `textgenCapability` probe in flight (the TS
    /// `capabilityInflight` dedup).
    capability_inflight: HashSet<String>,
    /// `lastRefreshAt` analog — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
}

impl TextgenStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getTextgenState` — `None` is the TS `EMPTY` projection
    /// (`{kind:"loading"}`, no capability).
    pub fn state(&self, machine: &str) -> Option<&TextgenMachineState> {
        self.states.get(machine)
    }

    /// `refresh_due` — the dialog-open window throttle: a refresh may
    /// start when none ran in the last `SNAPSHOT_REFRESH_MIN_MS`.
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        self.last_refresh_at
            .get(machine)
            .map(|t| now_ms.saturating_sub(*t) >= SNAPSHOT_REFRESH_MIN_MS)
            .unwrap_or(true)
    }

    /// `refreshTextgen` step 0 — the TS inflight dedup plus the
    /// "reset to loading unless already ready" transition (which also
    /// clears the retained capability — TS sets `capability: null`
    /// on that path). Returns `false` when a refresh is in flight.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let was_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(TextgenMachineStatus::Ready { .. })
        );
        if !was_ready {
            self.states.insert(
                machine.to_string(),
                TextgenMachineState {
                    status: Some(TextgenMachineStatus::Loading),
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

    /// `setState(unavailable)` — a boundary/plugin-list verdict.
    /// Unlike artifacts, the TS store carries
    /// `previous?.capability ?? null` forward on EVERY path, so the
    /// last-good capability survives early exits too.
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: TextgenUnavailableReason,
        detail: Option<String>,
    ) {
        let capability = self
            .states
            .get(machine)
            .and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            TextgenMachineState {
                status: Some(TextgenMachineStatus::Unavailable { reason, detail }),
                capability,
                capability_error: None,
            },
        );
    }

    /// The outer `catch` of `refreshTextgen` — `unavailable` with the
    /// classified reason/detail, keeping the last-good capability.
    pub fn apply_refresh_failed(
        &mut self,
        machine: &str,
        reason: TextgenUnavailableReason,
        detail: String,
    ) {
        let capability = self
            .states
            .get(machine)
            .and_then(|s| s.capability.clone());
        self.states.insert(
            machine.to_string(),
            TextgenMachineState {
                status: Some(TextgenMachineStatus::Unavailable {
                    reason,
                    detail: Some(detail),
                }),
                capability,
                capability_error: None,
            },
        );
    }

    /// `setState(ready …)` after `capabilityOk` — the parsed document
    /// wins; when the plugin answered but the tolerant parser rejects
    /// (`parsed === null`), the previous capability is kept, exactly
    /// like the TS `parsed ?? previous?.capability ?? null`.
    pub fn apply_ready(
        &mut self,
        machine: &str,
        contract: String,
        version: String,
        parsed: Option<TextgenCapability>,
    ) {
        let capability = parsed.or_else(|| {
            self.states
                .get(machine)
                .and_then(|s| s.capability.clone())
        });
        self.states.insert(
            machine.to_string(),
            TextgenMachineState {
                status: Some(TextgenMachineStatus::Ready { contract, version }),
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
    pub fn cached_capability(&self, machine: &str, now_ms: u64) -> Option<Option<TextgenCapability>> {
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
    pub fn cache_capability(&mut self, machine: &str, cap: Option<TextgenCapability>, now_ms: u64) {
        self.capabilities
            .insert(machine.to_string(), (cap, now_ms));
    }

    /// The dialog's probe lookup — `None` while probing, `Some(None)`
    /// on failure, `Some(Some(cap))` when resolved.
    pub fn capability_lookup<'a>(
        &'a self,
        dialog_capability: &'a TextgenCapabilityProbe,
    ) -> CapabilityLookup<'a> {
        match dialog_capability {
            TextgenCapabilityProbe::Probing => None,
            TextgenCapabilityProbe::Failed => Some(None),
            TextgenCapabilityProbe::Ready(cap) => Some(Some(cap)),
        }
    }
}

/* ------------------------- dialog view state --------------------------- */

/// `TextGenSurface` modal state — machine plus the `git-context`
/// preview form and the `generate` form. Capability truth lives in
/// the view's `TextgenStore` (the TS surface reads `state.capability`
/// — there is no separate surface probe).
#[derive(Debug, Clone, PartialEq)]
pub struct TextgenDialog {
    pub machine: String,
    pub git_context: TextgenGitContextForm,
    pub generate: TextgenGenerateForm,
}

impl TextgenDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            git_context: TextgenGitContextForm::default(),
            generate: TextgenGenerateForm {
                provider: "auto".to_string(),
                ..Default::default()
            },
        }
    }

    /// The generate form renders its inputs only when the section is
    /// supported, the mutation is allowed and tasks are advertised
    /// (the TS `allowed === true && tasks.length > 0` branch). `cap`
    /// is the store's capability document — `None` while loading or
    /// when the plugin answered without a parseable doc.
    fn generate_form_visible(&self, cap: Option<&TextgenCapability>) -> bool {
        let Some(cap) = cap else {
            return false;
        };
        supports(Some(Some(cap)), "generate") == Some(true)
            && supports_mutation(Some(Some(cap)), "generate") == Some(true)
            && !cap.tasks.is_empty()
    }

    /// `git-context` section renders only when the command is
    /// advertised.
    fn git_context_visible(&self, cap: Option<&TextgenCapability>) -> bool {
        cap.map(|cap| supports(Some(Some(cap)), "git-context") == Some(true))
            .unwrap_or(false)
    }

    /// Text fields in render order — the generate form's model input,
    /// the effective task's `input_fields`, the git-task pane/root
    /// pair, cwd and timeout, then the git-context pane/root pair.
    pub fn text_fields(&self, cap: Option<&TextgenCapability>) -> Vec<TextgenField> {
        let mut fields = Vec::new();
        if self.generate_form_visible(cap) {
            let cap = cap.expect("visible implies capability");
            fields.push(TextgenField::GenerateModel);
            if let Some(task) = self.generate.task(cap) {
                for name in &task.input_fields {
                    fields.push(TextgenField::GenerateInput(name.clone()));
                }
            }
            if self.generate.is_git_task(cap) {
                fields.push(TextgenField::GeneratePaneId);
                fields.push(TextgenField::GenerateGitRoot);
            }
            fields.push(TextgenField::GenerateCwd);
            fields.push(TextgenField::GenerateTimeout);
        }
        if self.git_context_visible(cap) {
            fields.push(TextgenField::GitContextPaneId);
            fields.push(TextgenField::GitContextGitRoot);
        }
        fields
    }

    /// Mutable slot for text field `idx` — `None` when out of range
    /// (the `dialog_field_text` arm).
    pub fn text_field_slot(
        &mut self,
        cap: Option<&TextgenCapability>,
        idx: usize,
    ) -> Option<&mut String> {
        let field = self.text_fields(cap).get(idx)?.clone();
        match field {
            TextgenField::GenerateModel => Some(&mut self.generate.model),
            TextgenField::GenerateInput(name) => {
                Some(self.generate.fields.entry(name).or_default())
            }
            TextgenField::GeneratePaneId => Some(&mut self.generate.pane_id),
            TextgenField::GenerateGitRoot => Some(&mut self.generate.git_root),
            TextgenField::GenerateCwd => Some(&mut self.generate.cwd),
            TextgenField::GenerateTimeout => Some(&mut self.generate.timeout_sec),
            TextgenField::GitContextPaneId => Some(&mut self.git_context.pane_id),
            TextgenField::GitContextGitRoot => Some(&mut self.git_context.git_root),
        }
    }
}

/// One addressable text field of the dialog — mirrors
/// [`TextgenDialog::text_fields`] order.
#[derive(Debug, Clone, PartialEq)]
pub enum TextgenField {
    GenerateModel,
    GenerateInput(String),
    GeneratePaneId,
    GenerateGitRoot,
    GenerateCwd,
    GenerateTimeout,
    GitContextPaneId,
    GitContextGitRoot,
}

/// The surface-level capability probe state — the TS `cap`
/// `useState<TextgenCapability | null | undefined>`: `undefined`
/// while probing, `null` on boundary/foreign-contract failure.
#[derive(Debug, Clone, PartialEq)]
pub enum TextgenCapabilityProbe {
    Probing,
    Failed,
    Ready(Box<TextgenCapability>),
}

/// `GitContextSection` — the read-only `git-context` preview form and
/// its latest report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextgenGitContextForm {
    pub task: String,
    pub pane_id: String,
    pub git_root: String,
    pub report: Option<TextgenGitContextReport>,
    pub loading: bool,
    pub error: Option<String>,
}

impl TextgenGitContextForm {
    /// `gitTasks` — the advertised git tasks or the contract-fixed
    /// fallback.
    pub fn git_tasks(capability: &TextgenCapability) -> Vec<String> {
        capability
            .git_integration
            .as_ref()
            .map(|g| g.git_tasks.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| GIT_TASK_FALLBACK.iter().map(|s| s.to_string()).collect())
    }

    /// `effectiveTask` — keep the selection valid when the advertised
    /// git tasks change; fall back to the first.
    pub fn effective_task(&self, capability: &TextgenCapability) -> String {
        let tasks = Self::git_tasks(capability);
        if tasks.contains(&self.task) {
            self.task.clone()
        } else {
            tasks.first().cloned().unwrap_or_else(|| "branch_name".to_string())
        }
    }

    /// `runPreview` guard — pane id required, not already loading,
    /// `git-context` supported.
    pub fn can_preview(&self, capability: &TextgenCapability) -> bool {
        !self.pane_id.trim().is_empty()
            && !self.loading
            && supports(
                Some(Some(capability)),
                "git-context",
            ) == Some(true)
    }

    /// `fetchTextgenGitContext` options for the current form.
    pub fn options(&self, capability: &TextgenCapability) -> TextgenGitContextOptions {
        TextgenGitContextOptions {
            task: self.effective_task(capability),
            pane_id: self.pane_id.trim().to_string(),
            git_root: (!self.git_root.trim().is_empty())
                .then(|| self.git_root.trim().to_string()),
        }
    }

    /// `inputJson` — the collected input pretty-printed for display
    /// and copy (TS `JSON.stringify(report.input, null, 2)`).
    pub fn input_json(&self) -> Option<String> {
        let report = self.report.as_ref()?;
        Some(
            serde_json::to_string_pretty(&Value::Object(report.input.clone()))
                .unwrap_or_default(),
        )
    }
}

/// `LONG_INPUT_FIELDS` — input fields carrying bulk text render a
/// textarea; everything else a single-line input. `candidates` is the
/// only numeric field in textgen-v1.
pub const LONG_INPUT_FIELDS: [&str; 7] = [
    "diff",
    "context",
    "commits",
    "issue_refs",
    "pr_context",
    "instructions",
    "conventions",
];

/// `GenerateSection` — the `generate` mutation form: task/provider/
/// model selects, per-task input fields, git-pane collection options,
/// cwd/timeout/allow-expensive, confirm dialog, running state and the
/// transient latest result.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextgenGenerateForm {
    pub task_kind: String,
    /// Raw per-field text keyed by input-field name.
    pub fields: BTreeMap<String, String>,
    /// `"auto"` or a provider id; `""` never occurs (default `auto`).
    pub provider: String,
    pub model: String,
    pub pane_id: String,
    pub git_root: String,
    pub cwd: String,
    /// Timeout in seconds as raw text.
    pub timeout_sec: String,
    pub allow_expensive: bool,
    pub confirm_open: bool,
    pub running: bool,
    pub report: Option<TextgenGenerateResult>,
    pub error: Option<String>,
}

impl TextgenGenerateForm {
    /// `effectiveTaskKind` — the selection when it still names an
    /// advertised task, else the first task's kind.
    pub fn effective_task_kind<'a>(&'a self, capability: &'a TextgenCapability) -> &'a str {
        if !self.task_kind.is_empty()
            && capability.tasks.iter().any(|t| t.kind == self.task_kind)
        {
            return self.task_kind.as_str();
        }
        capability
            .tasks
            .first()
            .map(|t| t.kind.as_str())
            .unwrap_or("")
    }

    /// `task` — the resolved `TextgenTask` for the effective kind.
    pub fn task<'a>(&'a self, capability: &'a TextgenCapability) -> Option<&'a TextgenTask> {
        let kind = self.effective_task_kind(capability);
        capability.tasks.iter().find(|t| t.kind == kind)
    }

    /// `isGitTask` — the effective task accepts `--git-pane`.
    pub fn is_git_task(&self, capability: &TextgenCapability) -> bool {
        GIT_PANE_TASKS.contains(&self.effective_task_kind(capability))
    }

    /// `gitPaneActive` — a git task with a non-empty pane id.
    pub fn git_pane_active(&self, capability: &TextgenCapability) -> bool {
        self.is_git_task(capability) && !self.pane_id.trim().is_empty()
    }

    /// `providerOptions` — `auto` plus enabled agent providers and
    /// enabled API generators that already have a credential.
    pub fn provider_options(capability: &TextgenCapability) -> Vec<(String, String)> {
        let mut options = vec![("auto".to_string(), "auto (plugin resolution)".to_string())];
        for p in &capability.agent_providers {
            if p.enabled {
                options.push((p.id.clone(), format!("agent {}", p.id)));
            }
        }
        for p in &capability.api_providers {
            if p.enabled && p.credential_configured {
                options.push((p.id.clone(), format!("api {}", p.id)));
            }
        }
        options
    }

    /// `requiredMissing` — required input fields still empty (satisfied
    /// by `--git-pane` collection counts as covered).
    pub fn required_missing(&self, task: &TextgenTask) -> Vec<String> {
        task.required_input
            .iter()
            .filter(|f| self.fields.get(*f).map(|v| v.trim().is_empty()).unwrap_or(true))
            .cloned()
            .collect()
    }

    /// `canGenerate` — task resolved, mutation allowed, not running,
    /// and either git-pane collection is active or every required
    /// field is filled.
    pub fn can_generate(&self, capability: &TextgenCapability) -> bool {
        let lookup = Some(Some(capability));
        self.task(capability).is_some()
            && supports_mutation(lookup, "generate") == Some(true)
            && !self.running
            && (self.git_pane_active(capability)
                || self
                    .task(capability)
                    .map(|t| self.required_missing(t).is_empty())
                    .unwrap_or(false))
    }

    /// The `input` record the TS surface builds: only fields the
    /// selected task's allowlist knows (stale keys from another task
    /// would trip `input_unknown_field`), trimmed non-empty, with
    /// `candidates` converted to a number.
    pub fn build_input(&self, task: &TextgenTask) -> serde_json::Map<String, Value> {
        let mut input = serde_json::Map::new();
        for field in &task.input_fields {
            let raw = self
                .fields
                .get(field)
                .map(|v| v.trim())
                .unwrap_or("");
            if raw.is_empty() {
                continue;
            }
            if field == "candidates" {
                if let Ok(n) = raw.parse::<f64>() {
                    if n.is_finite() {
                        input.insert(field.clone(), Value::from(n));
                    }
                }
            } else {
                input.insert(field.clone(), Value::String(raw.to_string()));
            }
        }
        input
    }

    /// `runGenerate` options for the current form.
    pub fn options(&self, capability: &TextgenCapability) -> Option<TextgenGenerateOptions> {
        let task = self.task(capability)?;
        let timeout_ms = self
            .timeout_sec
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| *n > 0.0)
            .map(|n| (n * 1000.0).floor() as u64);
        Some(TextgenGenerateOptions {
            task: task.kind.clone(),
            provider: (!self.provider.is_empty() && self.provider != "auto")
                .then(|| self.provider.clone()),
            model: (!self.model.trim().is_empty()).then(|| self.model.trim().to_string()),
            pane_id: self
                .git_pane_active(capability)
                .then(|| self.pane_id.trim().to_string()),
            git_root: (!self.git_root.trim().is_empty())
                .then(|| self.git_root.trim().to_string()),
            cwd: (!self.cwd.trim().is_empty()).then(|| self.cwd.trim().to_string()),
            timeout_ms,
            allow_expensive: self.allow_expensive,
        })
    }

    /// The stdin JSON for the current form — `build_input` output fed
    /// through the `runTextgenGenerate` filter.
    pub fn stdin_payload(&self, capability: &TextgenCapability) -> Option<String> {
        let task = self.task(capability)?;
        Some(textgen_generate_stdin(&self.build_input(task)))
    }
}

/// `resultCopyText` — strings verbatim, everything else pretty JSON.
pub fn generate_result_copy_text(result: &Value) -> String {
    match result {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// `GenerateResultBody` shape probe — `pr_content` results render a
/// title + body card; returns `(title, body)` when the shape matches.
pub fn generate_result_pr_content(result: &Value) -> Option<(String, String)> {
    let obj = result.as_object()?;
    let title = obj.get("title")?.as_str()?.to_string();
    let body = obj.get("body").and_then(Value::as_str).unwrap_or("").to_string();
    Some((title, body))
}

/// `formatTime` — ISO → `YYYY-MM-DD HH:MM` like the sibling surfaces'
/// `format_time` (invalid input renders verbatim, `None` → `—`).
pub fn format_time(iso: Option<&str>) -> String {
    crate::handoffs::format_time(iso)
}

/// `availabilityStatus` → badge variant word (`manifest`→ok,
/// `not_in_manifests`→warning, `unverified`→info, else neutral).
pub fn availability_status(availability: Option<&str>) -> &'static str {
    match availability {
        Some("manifest") => "ok",
        Some("not_in_manifests") => "warning",
        Some("unverified") => "info",
        _ => "neutral",
    }
}

/* ------------------------------- tests --------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.textgen/v1";

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "capability",
            "plugin": "rebuildup.textgen",
            "version": "0.7.0",
            "integrations": {
                "git": {
                    "status": "resolved",
                    "plugin_id": "rebuildup.git",
                    "plugin_root": "/plugins/git",
                    "resolved_via": "config.gitPluginRoot",
                    "contract": "herdr-plugins.git/v1",
                    "git_tasks": ["branch_name", "commit_message", "pr_content"],
                },
            },
            "tasks": [
                {
                    "kind": "thread_title",
                    "description": "Short title summarizing a conversation/thread context.",
                    "paths": ["agent", "api"],
                    "input_fields": ["context", "instruction"],
                    "required_input": ["context"],
                    "output": "text",
                    "max_output_chars": 200,
                    "requires_opt_in": false,
                },
                {
                    "kind": "review_guide",
                    "description": "Read-only multi-step review guide.",
                    "paths": ["agent"],
                    "input_fields": ["target", "instructions", "cwd"],
                    "required_input": ["target"],
                    "output": "text",
                    "max_output_chars": 20000,
                    "requires_opt_in": true,
                    "opt_in": "guards.expensiveTaskOptIn in config.json or --allow-expensive",
                },
                { "junk": true },
            ],
            "guards": {
                "expensive_task_opt_in": false,
                "quota_check": {
                    "enabled": true,
                    "max_used_percent": 95,
                    "provider": "rebuildup.usage quota (read-only, soft dependency)",
                },
            },
            "providers": {
                "agent": [
                    {
                        "id": "agent:claude",
                        "path": "agent",
                        "kind": "claude",
                        "enabled": true,
                        "availability": "manifest",
                        "model": "claude-sonnet-4",
                        "cost_note": "uses the provider's own subscription/CLI credentials via herdr",
                    },
                    {
                        "id": "agent:gemini",
                        "path": "agent",
                        "kind": "gemini",
                        "enabled": true,
                        "availability": "not_in_manifests",
                        "warning": "not listed in server.agent_manifests",
                    },
                ],
                "api": [
                    {
                        "id": "api:openai",
                        "path": "api",
                        "generator": "openai",
                        "kind": "openai",
                        "endpoint": "https://api.openai.com",
                        "model": "gpt-4o-mini",
                        "enabled": true,
                        "credential_configured": true,
                        "cost_note": "per-token API billing; opt-in only (ADR-0018)",
                    },
                ],
                "cli": {
                    "status": "unsupported",
                    "reason": "headless provider CLI subprocess rejected by ADR-0017",
                },
            },
            "agent_manifests": "queried",
            "config": { "defaultProvider": "agent:claude" },
            "config_warnings": ["unknown config key ignored: foo"],
            "commands": ["capability", "generate", "git-context", "watch-next-prompt", "config"],
            "mutation_commands": [
                "generate",
                "watch-next-prompt",
                "config set-default-provider",
                "config set-default-model",
                "config add-api-generator",
                "config remove-api-generator",
            ],
            "generated_at": "2026-01-03T00:00:00.000Z",
        })
    }

    fn git_context_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "git-context",
            "ok": true,
            "task": "commit_message",
            "pane_id": "w1:p1",
            "git_plugin": {
                "plugin_id": "rebuildup.git",
                "plugin_root": "/plugins/git",
                "resolved_via": "sibling",
            },
            "repo_root": "/repo",
            "branch": "feature/x",
            "input": { "diff": "diff --git a/f b/f", "conventions": "AGENTS.md" },
            "sources": ["git-v1:status", "git-v1:diff --staged", "file:AGENTS.md"],
            "warnings": ["forge context unavailable"],
            "generated_at": "2026-01-03T00:00:00.000Z",
        })
    }

    #[test]
    fn constants_match_pinned_contract() {
        assert_eq!(TEXTGEN_PLUGIN_ID, "rebuildup.textgen");
        assert_eq!(TEXTGEN_CONTRACT_PREFIX, "herdr-plugins.textgen/");
        // Issue #458: `generate` is the one allowlisted mutation; the
        // watcher and config writes stay gated off.
        assert_eq!(TEXTGEN_MUTATION_COMMANDS, ["generate"]);
    }

    #[test]
    fn git_context_args_carry_task_pane_and_optional_git_root() {
        assert_eq!(
            textgen_git_context_args(&TextgenGitContextOptions {
                task: "commit_message".to_string(),
                pane_id: "w1:p1".to_string(),
                git_root: None,
            }),
            vec!["--task", "commit_message", "--git-pane", "w1:p1"]
        );
        assert_eq!(
            textgen_git_context_args(&TextgenGitContextOptions {
                task: "pr_content".to_string(),
                pane_id: "w2:p3".to_string(),
                git_root: Some("/plugins/git".to_string()),
            }),
            vec![
                "--task",
                "pr_content",
                "--git-pane",
                "w2:p3",
                "--git-root",
                "/plugins/git"
            ]
        );
        // Empty git root is omitted.
        assert_eq!(
            textgen_git_context_args(&TextgenGitContextOptions {
                task: "branch_name".to_string(),
                pane_id: "w1:p1".to_string(),
                git_root: Some(String::new()),
            }),
            vec!["--task", "branch_name", "--git-pane", "w1:p1"]
        );
    }

    #[test]
    fn capability_parses_tasks_providers_guards_and_git_integration() {
        let cap = textgen_capability_from_doc(&capability_doc()).unwrap();
        assert!(cap.contract_ok);
        assert_eq!(cap.version, "0.7.0");
        assert_eq!(cap.plugin.as_deref(), Some("rebuildup.textgen"));
        // The malformed task entry is skipped.
        assert_eq!(cap.tasks.len(), 2);
        let title = &cap.tasks[0];
        assert_eq!(title.kind, "thread_title");
        assert_eq!(title.paths, vec!["agent", "api"]);
        assert_eq!(title.required_input, vec!["context"]);
        assert_eq!(title.output.as_deref(), Some("text"));
        assert_eq!(title.max_output_chars, Some(200.0));
        assert!(!title.requires_opt_in);
        let review = &cap.tasks[1];
        assert!(review.requires_opt_in);
        assert!(review.opt_in.as_deref().unwrap().contains("expensiveTaskOptIn"));
        // Providers verbatim — credential_configured stays a boolean.
        assert_eq!(cap.agent_providers.len(), 2);
        assert_eq!(cap.agent_providers[0].availability.as_deref(), Some("manifest"));
        assert_eq!(
            cap.agent_providers[1].availability.as_deref(),
            Some("not_in_manifests")
        );
        assert_eq!(cap.api_providers.len(), 1);
        assert!(cap.api_providers[0].credential_configured);
        assert_eq!(cap.cli_provider.as_ref().unwrap().status.as_deref(), Some("unsupported"));
        let guards = cap.guards.as_ref().unwrap();
        assert!(!guards.expensive_task_opt_in);
        assert!(guards.quota_enabled);
        assert_eq!(guards.quota_max_used_percent, Some(95.0));
        let git = cap.git_integration.as_ref().unwrap();
        assert_eq!(git.status.as_deref(), Some("resolved"));
        assert_eq!(
            git.git_tasks,
            vec!["branch_name", "commit_message", "pr_content"]
        );
        assert_eq!(cap.agent_manifests.as_deref(), Some("queried"));
        assert_eq!(
            cap.config_warnings,
            vec!["unknown config key ignored: foo"]
        );
        assert_eq!(cap.generated_at.as_deref(), Some("2026-01-03T00:00:00.000Z"));
        assert_eq!(
            supports(Some(Some(&cap)), "git-context"),
            Some(true)
        );
        assert_eq!(supports(Some(Some(&cap)), "generate"), Some(true));
        assert_eq!(supports(Some(Some(&cap)), "nope"), Some(false));
    }

    #[test]
    fn capability_rejects_foreign_contracts() {
        assert!(textgen_capability_from_doc(&json!({
            "contract": "herdr-plugins.artifacts/v1"
        }))
        .is_none());
        assert!(textgen_capability_from_doc(&json!({ "contract": CONTRACT })).is_some());
        let no_commands = textgen_capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": "capability",
        }))
        .unwrap();
        assert!(no_commands.commands.is_empty());
        assert_eq!(supports(Some(Some(&no_commands)), "capability"), Some(false));
    }

    #[test]
    fn git_context_parses_collected_input_sources_and_warnings() {
        let report = textgen_git_context_from_doc(&git_context_doc()).unwrap();
        assert_eq!(report.task.as_deref(), Some("commit_message"));
        assert_eq!(report.pane_id.as_deref(), Some("w1:p1"));
        assert_eq!(report.git_plugin_root.as_deref(), Some("/plugins/git"));
        assert_eq!(report.repo_root.as_deref(), Some("/repo"));
        assert_eq!(report.branch.as_deref(), Some("feature/x"));
        assert_eq!(
            report.input.get("diff").and_then(Value::as_str),
            Some("diff --git a/f b/f")
        );
        assert_eq!(report.sources.len(), 3);
        assert_eq!(report.warnings, vec!["forge context unavailable"]);
    }

    #[test]
    fn git_context_rejects_foreign_wrong_command_and_non_ok() {
        assert!(textgen_git_context_from_doc(&json!({
            "contract": "other/v9",
            "command": "git-context",
            "ok": true
        }))
        .is_none());
        assert!(textgen_git_context_from_doc(&json!({
            "contract": CONTRACT,
            "command": "generate",
            "ok": true
        }))
        .is_none());
        assert!(textgen_git_context_from_doc(&json!({
            "contract": CONTRACT,
            "command": "git-context",
            "ok": false
        }))
        .is_none());
        assert!(textgen_git_context_from_doc(&json!({})).is_none());
    }

    #[test]
    fn mutation_gating_allows_generate_only() {
        let cap = textgen_capability_from_doc(&capability_doc()).unwrap();
        assert_eq!(supports_mutation(Some(Some(&cap)), "generate"), Some(true));
        for command in [
            "watch-next-prompt",
            "config set-default-provider",
            "config set-default-model",
            "config add-api-generator",
            "config remove-api-generator",
            "capability",
            "git-context",
        ] {
            assert_eq!(
                supports_mutation(Some(Some(&cap)), command),
                Some(false),
                "{command} must stay gated"
            );
        }
        // Probe states mirror supports: None = probing.
        assert_eq!(supports_mutation(None, "generate"), None);
        assert_eq!(supports_mutation(Some(None), "generate"), Some(false));
    }

    #[test]
    fn generate_fails_closed_when_not_advertised() {
        let mut doc = capability_doc();
        doc["commands"] = json!(["capability", "git-context"]);
        doc["mutation_commands"] = json!([]);
        let cap = textgen_capability_from_doc(&doc).unwrap();
        assert_eq!(supports_mutation(Some(Some(&cap)), "generate"), Some(false));
        let mut doc2 = capability_doc();
        doc2["commands"] = json!(["capability"]);
        doc2["mutation_commands"] = json!(["generate"]);
        let cap2 = textgen_capability_from_doc(&doc2).unwrap();
        assert_eq!(supports_mutation(Some(Some(&cap2)), "generate"), Some(false));
    }

    #[test]
    fn generate_args_carry_task_and_optional_flags_never_input() {
        // Input JSON travels on stdin, never argv.
        assert_eq!(
            textgen_generate_args(&TextgenGenerateOptions {
                task: "commit_message".to_string(),
                ..Default::default()
            }),
            vec!["--task", "commit_message"]
        );
        assert_eq!(
            textgen_generate_args(&TextgenGenerateOptions {
                task: "pr_content".to_string(),
                provider: Some("agent:claude".to_string()),
                model: Some("claude-sonnet-4".to_string()),
                pane_id: Some("w1:p1".to_string()),
                git_root: Some("/plugins/git".to_string()),
                cwd: Some("/repo".to_string()),
                timeout_ms: Some(300_000),
                allow_expensive: true,
            }),
            vec![
                "--task",
                "pr_content",
                "--provider",
                "agent:claude",
                "--model",
                "claude-sonnet-4",
                "--timeout",
                "300000",
                "--cwd",
                "/repo",
                "--git-pane",
                "w1:p1",
                "--git-root",
                "/plugins/git",
                "--allow-expensive",
            ]
        );
        // Empty optionals are omitted.
        assert_eq!(
            textgen_generate_args(&TextgenGenerateOptions {
                task: "branch_name".to_string(),
                provider: Some(String::new()),
                model: Some(String::new()),
                pane_id: Some(String::new()),
                git_root: Some(String::new()),
                cwd: Some(String::new()),
                ..Default::default()
            }),
            vec!["--task", "branch_name"]
        );
    }

    #[test]
    fn generate_timeout_adds_overhead_capped_at_max_window() {
        assert_eq!(textgen_generate_timeout_ms(None), 600_000);
        assert_eq!(textgen_generate_timeout_ms(Some(300_000)), 390_000);
        assert_eq!(textgen_generate_timeout_ms(Some(600_000)), 600_000);
    }

    #[test]
    fn generate_stdin_filters_blank_strings_and_keeps_numbers() {
        let mut input = serde_json::Map::new();
        input.insert("diff".to_string(), json!("diff --git a/f b/f"));
        input.insert("context".to_string(), json!("   "));
        input.insert("candidates".to_string(), json!(3));
        input.insert("nested".to_string(), json!({"a": 1}));
        let stdin = textgen_generate_stdin(&input);
        let parsed: Value = serde_json::from_str(&stdin).unwrap();
        assert_eq!(parsed["diff"], json!("diff --git a/f b/f"));
        assert_eq!(parsed["candidates"], json!(3));
        assert!(parsed.get("context").is_none());
        assert!(parsed.get("nested").is_none());
    }

    #[test]
    fn generate_result_parses_task_provider_result_warnings_git_context() {
        let report = textgen_generate_from_doc(&json!({
            "contract": CONTRACT,
            "command": "generate",
            "ok": true,
            "task": "commit_message",
            "provider": "agent:claude",
            "path": "agent",
            "model": null,
            "result": ["feat: add generation (#458)"],
            "elapsed_ms": 12345,
            "warnings": ["agent_availability_unverified"],
            "git_context": {
                "pane_id": "w1:p1",
                "repo_root": "/repo",
                "branch": "feature/x",
                "sources": ["git-v1:status"],
            },
        }))
        .unwrap();
        assert_eq!(report.task.as_deref(), Some("commit_message"));
        assert_eq!(report.provider.as_deref(), Some("agent:claude"));
        assert_eq!(report.path.as_deref(), Some("agent"));
        assert_eq!(report.result, json!(["feat: add generation (#458)"]));
        assert_eq!(report.elapsed_ms, Some(12345.0));
        assert_eq!(report.warnings, vec!["agent_availability_unverified"]);
        let git = report.git_context.as_ref().unwrap();
        assert_eq!(git.pane_id.as_deref(), Some("w1:p1"));
        assert_eq!(git.sources, vec!["git-v1:status"]);
    }

    #[test]
    fn generate_result_rejects_foreign_wrong_command_failure_missing_result() {
        assert!(textgen_generate_from_doc(&json!({
            "contract": "other/v9",
            "command": "generate",
            "ok": true,
            "result": "x"
        }))
        .is_none());
        assert!(textgen_generate_from_doc(&json!({
            "contract": CONTRACT,
            "command": "capability",
            "ok": true,
            "result": "x"
        }))
        .is_none());
        assert!(textgen_generate_from_doc(&json!({
            "contract": CONTRACT,
            "command": "generate",
            "ok": false,
            "error": {}
        }))
        .is_none());
        assert!(textgen_generate_from_doc(&json!({
            "contract": CONTRACT,
            "command": "generate",
            "ok": true
        }))
        .is_none());
        assert!(textgen_generate_from_doc(&json!({})).is_none());
    }

    #[test]
    fn classify_maps_boundary_codes_and_keeps_plugin_kinds_verbatim() {
        let classify = |code: &str| classify_textgen_error(code, "boom");
        assert_eq!(classify("plugin_not_installed").reason, TextgenUnavailableReason::NotInstalled);
        assert_eq!(classify("plugin_disabled").reason, TextgenUnavailableReason::Disabled);
        for code in [
            "plugin_incompatible",
            "plugin_unsupported_command",
            "plugin_bad_output",
        ] {
            assert_eq!(classify(code).reason, TextgenUnavailableReason::Incompatible, "{code}");
        }
        for code in [
            "plugin_host_unreachable",
            "connect_failed",
            "unreachable",
            "machine_unavailable",
            "plugin_timeout",
        ] {
            assert_eq!(classify(code).reason, TextgenUnavailableReason::Unreachable, "{code}");
        }
        // Plugin-side kinds stay error with verbatim detail.
        for code in [
            "git_unavailable",
            "git_cli_failed",
            "task_not_opted_in",
            "quota_exceeded",
            "provider_unknown",
            "no_provider",
            "output_invalid_json",
            "usage",
        ] {
            let c = classify_textgen_error(code, &format!("detail for {code}"));
            assert_eq!(c.reason, TextgenUnavailableReason::Error, "{code}");
            assert_eq!(c.detail, format!("detail for {code}"));
        }
    }

    #[test]
    fn error_hint_surfaces_structured_hints_verbatim() {
        let with_hint = json!({
            "hint": "enable the api generator first"
        });
        assert_eq!(
            error_hint(Some(&with_hint)).as_deref(),
            Some("enable the api generator first")
        );
        assert_eq!(error_hint(Some(&json!({}))), None);
        assert_eq!(error_hint(None), None);
        // error_text composes reason — detail (hint).
        let classified = classify_textgen_error("plugin_timeout", "timed out");
        assert_eq!(
            error_text(&classified, Some("retry later")),
            "unreachable — timed out (retry later)"
        );
    }

    #[test]
    fn capability_ok_gates_refresh_chain() {
        assert!(capability_ok(&capability_doc()).is_some());
        assert!(capability_ok(&json!({
            "contract": "herdr-plugins.artifacts/v1",
            "commands": ["capability"]
        }))
        .is_none());
        assert!(capability_ok(&json!({
            "contract": CONTRACT,
            "commands": ["generate"]
        }))
        .is_none());
        assert!(capability_ok(&json!({ "contract": CONTRACT })).is_none());
    }

    #[test]
    fn store_keeps_last_good_capability_on_every_failure_path() {
        let mut store = TextgenStore::new();
        let cap = textgen_capability_from_doc(&capability_doc()).unwrap();
        store.apply_ready("m", CONTRACT.to_string(), "0.7.0".to_string(), Some(cap.clone()));
        // Early-exit unavailable keeps the capability (TS parity).
        store.apply_unavailable("m", TextgenUnavailableReason::NotInstalled, None);
        let state = store.state("m").unwrap();
        assert!(matches!(
            state.status,
            Some(TextgenMachineStatus::Unavailable {
                reason: TextgenUnavailableReason::NotInstalled,
                ..
            })
        ));
        assert_eq!(state.capability, Some(cap.clone()));
        // Refresh-failed keeps it too.
        store.apply_refresh_failed("m", TextgenUnavailableReason::Error, "boom".to_string());
        assert_eq!(store.state("m").unwrap().capability, Some(cap));
    }

    #[test]
    fn store_begin_refresh_clears_capability_only_when_not_ready() {
        let mut store = TextgenStore::new();
        let cap = textgen_capability_from_doc(&capability_doc()).unwrap();
        store.apply_ready("m", CONTRACT.to_string(), "0.7.0".to_string(), Some(cap.clone()));
        // Ready → begin_refresh leaves state (and capability) alone.
        assert!(store.begin_refresh("m", 1_000));
        assert_eq!(store.state("m").unwrap().capability, Some(cap));
        store.end_refresh("m");
        // Loading machine → begin_refresh resets to loading, cap null.
        store.apply_unavailable("n", TextgenUnavailableReason::Error, Some("x".into()));
        assert!(store.begin_refresh("n", 2_000));
        let state = store.state("n").unwrap();
        assert!(matches!(state.status, Some(TextgenMachineStatus::Loading)));
        assert!(state.capability.is_none());
    }

    #[test]
    fn generate_form_derives_task_provider_and_can_generate() {
        let cap = textgen_capability_from_doc(&capability_doc()).unwrap();
        let mut form = TextgenGenerateForm {
            provider: "auto".to_string(),
            ..Default::default()
        };
        // Default effective task = first advertised (thread_title);
        // required `context` missing → cannot generate.
        assert_eq!(form.effective_task_kind(&cap), "thread_title");
        assert!(!form.can_generate(&cap));
        form.fields
            .insert("context".to_string(), "hello".to_string());
        assert!(form.can_generate(&cap));
        // Stale field keys from another task are not sent.
        form.fields
            .insert("bogus".to_string(), "x".to_string());
        let task = form.task(&cap).unwrap();
        let input = form.build_input(task);
        assert!(input.contains_key("context"));
        assert!(!input.contains_key("bogus"));
        // provider_options: auto + every enabled agent provider
        // (availability is display-only) + credentialed api generators.
        let options = TextgenGenerateForm::provider_options(&cap);
        assert_eq!(options[0].0, "auto");
        assert!(options.iter().any(|(v, _)| v == "agent:claude"));
        assert!(options.iter().any(|(v, _)| v == "agent:gemini"));
        assert!(options.iter().any(|(v, _)| v == "api:openai"));
    }

    #[test]
    fn git_context_form_effective_task_and_preview_guard() {
        let cap = textgen_capability_from_doc(&capability_doc()).unwrap();
        let mut form = TextgenGitContextForm::default();
        // Empty task → first advertised git task.
        assert_eq!(form.effective_task(&cap), "branch_name");
        form.task = "commit_message".to_string();
        assert_eq!(form.effective_task(&cap), "commit_message");
        form.task = "not_a_task".to_string();
        assert_eq!(form.effective_task(&cap), "branch_name");
        // Preview requires a pane id and support.
        assert!(!form.can_preview(&cap));
        form.pane_id = "w1:p1".to_string();
        assert!(form.can_preview(&cap));
        let opts = form.options(&cap);
        assert_eq!(opts.task, "branch_name");
        assert_eq!(opts.pane_id, "w1:p1");
    }
}
