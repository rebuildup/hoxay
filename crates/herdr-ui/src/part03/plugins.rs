//! Plugin right-panel state (issue #668) — the GPUI host's generic
//! plugin browser, consuming the ADR-0011 boundary only
//! (`plugin_list` / `plugin_call` client frames; `PluginService` in
//! `herdr-bridge` does discovery, capability verification and the argv
//! exec on the owning host).
//!
//! Semantics ported from the TS surfaces (`src/shell/*.ts` +
//! `src/shell/part06/pluginErrors.ts`):
//!
//! - `plugin_list` probe per machine: loading → ready/failed, with the
//!   bridge error `code`/`message` surfaced verbatim — probe failures,
//!   `machine_unavailable` and contract errors are never collapsed
//!   into an empty list or a fake "no plugins".
//! - Per-plugin status verdicts stay distinct: `disabled`,
//!   version skew (`plugin_herdr_skew`, ADR-0011 §10 — definitive
//!   `min_herdr_version` > host version only) and declared-platform
//!   mismatch. Missing data never blocks a surface.
//! - Commands come from the plugin's own `capability` document
//!   (`plugin_call {command: "capability"}` — the meta-command
//!   `PluginService` always allows), never from a hardcoded list:
//!   this panel must not duplicate plugin-owned capability knowledge.
//! - `plugin_call` results are the plugin's JSON document verbatim;
//!   contract `ok:false` documents and bridge error codes are
//!   displayed as they arrived.
//!
//! Like [`crate::worktrees::WorktreeIndex`] this module is pure state:
//! requests are handed to an `issue` callback (the view routes them to
//! `BridgeHost::send_client_frame`, or records them for fixture tests)
//! and [`PluginPanel::handle_result`] consumes the matching
//! `rpc_result` frame.

use std::collections::{HashMap, HashSet};

use herdr_bridge::plugins::plugin_herdr_skew;
use serde_json::Value;

/// Request-id prefix for every frame this panel issues. `BridgeHost`
/// keeps these failures out of `machine_errors` — a plugin call
/// failing is surface data for this panel, not machine health.
pub const PLUGIN_ID_PREFIX: &str = "plg-";

/// Cap on rendered call-result text — the panel is a status surface,
/// not a document viewer; the full document stays available through
/// the plugin CLI itself.
const RESULT_TEXT_CAP: usize = 1200;
const ERROR_TEXT_CAP: usize = 500;

/* --------------------------- plugin list entry ------------------------- */

/// One `plugin_list` entry — the fields herdr-t3 consumes
/// (`PluginListEntry` in shared/protocol.ts; same forward-only rules as
/// `plugins.rs`: absent `min_herdr_version`/`platforms` stay absent,
/// never fabricated).
#[derive(Debug, Clone, PartialEq)]
pub struct PluginEntry {
    pub plugin_id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub plugin_root: String,
    pub description: Option<String>,
    pub min_herdr_version: Option<String>,
    pub platforms: Option<Vec<String>>,
}

impl PluginEntry {
    /// Parse one `plugin_list` result entry; `None` for malformed rows
    /// (missing `plugin_id`/`plugin_root` — same skip rule as the
    /// bridge's own parser).
    pub fn from_json(v: &Value) -> Option<Self> {
        let plugin_id = v.get("plugin_id").and_then(Value::as_str)?;
        let plugin_root = v.get("plugin_root").and_then(Value::as_str)?;
        if plugin_id.is_empty() || plugin_root.is_empty() {
            return None;
        }
        Some(Self {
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
    }
}

/// Parse the `plugin_list` result document (`{plugins: [...]}`).
pub fn parse_plugin_list(result: Option<&Value>) -> Option<Vec<PluginEntry>> {
    let plugins = result?.get("plugins")?.as_array()?;
    Some(plugins.iter().filter_map(PluginEntry::from_json).collect())
}

/* ------------------------------ panel state ---------------------------- */

/// Probe state for one machine's `plugin_list`.
#[derive(Debug, Clone, PartialEq)]
pub enum ProbeState {
    /// Never requested, or reset by the refresh action.
    Idle,
    Loading,
    Ready(Vec<PluginEntry>),
    /// The probe itself failed — `code`/`message` are the bridge error
    /// verbatim (`plugin_exec_failed`, `plugin_bad_output`,
    /// `machine_unavailable`, …).
    Failed {
        code: String,
        message: String,
    },
}

/// The plugin's own capability document, reduced to what the panel
/// renders: the contract id and the command names it offers.
#[derive(Debug, Clone, PartialEq)]
pub struct CapabilityInfo {
    pub contract: String,
    pub commands: Vec<String>,
}

/// Per-plugin capability fetch state (the `capability` meta-command).
#[derive(Debug, Clone, PartialEq)]
pub enum CapabilityState {
    Loading,
    Ready(CapabilityInfo),
    Failed { code: String, message: String },
}

/// Outcome of one `plugin_call` — the document is rendered to bounded
/// text at ingest so the view never re-serializes per frame.
#[derive(Debug, Clone, PartialEq)]
pub struct CallOutcome {
    /// `false` when the plugin answered a contract `ok:false` document
    /// (a domain failure, not a transport one).
    pub ok: bool,
    pub text: String,
}

/// One `plugin_call` invocation state.
#[derive(Debug, Clone, PartialEq)]
pub enum CallState {
    Running,
    Finished(CallOutcome),
    /// Bridge/contract failure (`plugin_disabled`, `plugin_timeout`,
    /// `plugin_unsupported_command`, …) — code/message verbatim.
    Failed {
        code: String,
        message: String,
    },
}

/// Whether a probed plugin can be invoked on this host — the honest
/// degradation ladder the TS surfaces apply (disabled → platform →
/// version skew), plus the platform declaration TS carries but does
/// not yet gate on.
#[derive(Debug, Clone, PartialEq)]
pub enum PluginVerdict {
    /// Enabled and no definitive incompatibility found.
    Usable,
    Disabled,
    /// `platforms` is declared and does not include the host OS —
    /// only evaluated when the host platform is actually known (the
    /// local machine's build OS, or a remote machine's reported
    /// `MachineInfo.os`); unknown platforms stay undecided.
    UnsupportedPlatform {
        detail: String,
    },
    /// ADR-0011 §10 skew: host herdr definitively older than
    /// `min_herdr_version` (`plugin_herdr_skew` detail verbatim).
    Incompatible {
        detail: String,
    },
}

impl PluginVerdict {
    /// Badge/detail text for the panel, `None` for the usable state.
    pub fn detail(&self) -> Option<String> {
        match self {
            PluginVerdict::Usable => None,
            PluginVerdict::Disabled => Some("disabled".to_string()),
            PluginVerdict::UnsupportedPlatform { detail }
            | PluginVerdict::Incompatible { detail } => Some(detail.clone()),
        }
    }

    /// Whether command invocation should be offered.
    pub fn usable(&self) -> bool {
        matches!(self, PluginVerdict::Usable)
    }
}

/// OS id a plugin's `platforms` list uses for this build host —
/// `"macos"`/`"windows"`/`"linux"` (the ids herdr plugins declare,
/// e.g. `platforms: ["linux","macos","windows"]` in plugin manifests).
pub fn local_platform_id() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// Map a machine-reported OS string (`MachineInfo.os`, sourced from
/// herdr's `ssh-metadata` cache — issue #687) to the plugin
/// `platforms` vocabulary. Returns `None` for absent or unrecognized
/// values: an unknown OS must stay undecided, never produce a wrong
/// `UnsupportedPlatform` verdict. `"darwin"`/`"win32"` are accepted as
/// aliases; the declared ids themselves are `linux`/`macos`/`windows`.
pub fn platform_id_for_os(os: &str) -> Option<&'static str> {
    match os.trim().to_ascii_lowercase().as_str() {
        "linux" => Some("linux"),
        "macos" | "darwin" => Some("macos"),
        "windows" | "win32" => Some("windows"),
        _ => None,
    }
}

/// Verdict for one entry. `host_version` is the machine's reported
/// herdr version (`MachineInfo.version`); `host_platform` is
/// [`local_platform_id`] for the local machine and, for remote
/// machines, [`platform_id_for_os`] over `MachineInfo.os` (herdr's
/// ssh-metadata cache, issue #687) — `None` while the OS is unknown,
/// so the declared `platforms` still render as metadata without a
/// verdict.
pub fn plugin_verdict(
    entry: &PluginEntry,
    host_version: Option<&str>,
    host_platform: Option<&str>,
) -> PluginVerdict {
    if !entry.enabled {
        return PluginVerdict::Disabled;
    }
    if let (Some(platforms), Some(host)) = (&entry.platforms, host_platform) {
        if !platforms.iter().any(|p| p.eq_ignore_ascii_case(host)) {
            return PluginVerdict::UnsupportedPlatform {
                detail: format!(
                    "unsupported platform: host is {host} (plugin declares {})",
                    platforms.join(", ")
                ),
            };
        }
    }
    if let Some(detail) = plugin_herdr_skew(entry.min_herdr_version.as_deref(), host_version) {
        return PluginVerdict::Incompatible { detail };
    }
    PluginVerdict::Usable
}

/* ------------------------------ the panel ------------------------------ */

#[derive(Debug)]
enum PendingOp {
    List {
        machine: String,
    },
    Capability {
        machine: String,
        plugin_id: String,
    },
    Call {
        machine: String,
        plugin_id: String,
        command: String,
    },
}

fn cap_key(machine: &str, plugin_id: &str) -> String {
    format!("{machine}\u{0}{plugin_id}")
}

fn call_key(machine: &str, plugin_id: &str, command: &str) -> String {
    format!("{machine}\u{0}{plugin_id}\u{0}{command}")
}

fn error_parts(error: Option<&Value>) -> (String, String) {
    let code = error
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        .unwrap_or("plugin_error")
        .to_string();
    let message = error
        .and_then(|e| e.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    (code, message)
}

fn truncate(text: &str, cap: usize) -> String {
    if text.chars().count() <= cap {
        return text.to_string();
    }
    let truncated: String = text.chars().take(cap).collect();
    format!("{truncated}…")
}

/// Render a successful `plugin_call` document to bounded display text.
/// A contract `ok:false` document is a plugin-reported failure — show
/// its `error.code`/`message` (bounded bridge-side) instead of raw
/// JSON, matching how the TS surfaces classify domain errors.
fn call_outcome(doc: &Value) -> CallOutcome {
    if doc.get("ok") == Some(&Value::Bool(false)) {
        let err = doc.get("error").cloned().unwrap_or(Value::Null);
        let code = err
            .get("kind")
            .or_else(|| err.get("code"))
            .and_then(Value::as_str)
            .unwrap_or("plugin_error");
        let message = err.get("message").and_then(Value::as_str).unwrap_or("");
        let text = if message.is_empty() {
            code.to_string()
        } else {
            format!("{code}: {}", truncate(message, ERROR_TEXT_CAP))
        };
        return CallOutcome {
            ok: false,
            text: truncate(&text, ERROR_TEXT_CAP + 64),
        };
    }
    let compact = serde_json::to_string(doc).unwrap_or_else(|_| doc.to_string());
    CallOutcome {
        ok: true,
        text: truncate(&compact, RESULT_TEXT_CAP),
    }
}

/// The plugin panel's per-machine probe + per-plugin capability/call
/// state. One instance lives on `AppView`; it only ever covers the
/// machine the panel is currently showing.
#[derive(Debug, Default)]
pub struct PluginPanel {
    /// machine → probe state.
    probes: HashMap<String, ProbeState>,
    /// `machine\0plugin_id` → capability state.
    capabilities: HashMap<String, CapabilityState>,
    /// `machine\0plugin_id\0command` → call state.
    calls: HashMap<String, CallState>,
    /// rpc request id → pending op (correlation for `handle_result`).
    pending: HashMap<String, PendingOp>,
    /// `machine\0plugin_id` keys of expanded plugin rows.
    expanded: HashSet<String>,
    next_id: u64,
}

impl PluginPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn alloc_id(&mut self) -> String {
        self.next_id += 1;
        format!("{PLUGIN_ID_PREFIX}{}", self.next_id)
    }

    fn frame(ty: &str, machine: &str, id: &str, extra: Value) -> Value {
        let mut frame = serde_json::Map::new();
        frame.insert("type".into(), Value::String(ty.to_string()));
        frame.insert("id".into(), Value::String(id.to_string()));
        frame.insert("machine".into(), Value::String(machine.to_string()));
        if let Value::Object(map) = extra {
            for (k, v) in map {
                frame.insert(k, v);
            }
        }
        Value::Object(frame)
    }

    /// `true` when `machine` has no probe result and none in flight —
    /// the view's sync loop issues [`Self::begin_probe`] then.
    pub fn needs_probe(&self, machine: &str) -> bool {
        matches!(self.probes.get(machine), None | Some(ProbeState::Idle))
    }

    /// Current probe state for `machine` (`None` ≡ [`ProbeState::Idle`]).
    pub fn probe(&self, machine: &str) -> Option<&ProbeState> {
        self.probes.get(machine)
    }

    /// Begin a `plugin_list` probe; returns the client frame to issue.
    /// `None` while a probe is loading or already has a result —
    /// failures do NOT auto-retry (a persistent `plugin_exec_failed`
    /// would otherwise re-spawn `herdr plugin list` every sync tick);
    /// the refresh action resets via [`Self::reset_probe`].
    pub fn begin_probe(&mut self, machine: &str) -> Option<Value> {
        match self.probes.get(machine) {
            None | Some(ProbeState::Idle) => {}
            _ => return None,
        }
        self.probes.insert(machine.to_string(), ProbeState::Loading);
        let id = self.alloc_id();
        self.pending.insert(
            id.clone(),
            PendingOp::List {
                machine: machine.to_string(),
            },
        );
        Some(Self::frame("plugin_list", machine, &id, Value::Null))
    }

    /// Reset one machine's probe so the next sync re-issues — the
    /// panel's refresh button.
    pub fn reset_probe(&mut self, machine: &str) {
        self.probes.insert(machine.to_string(), ProbeState::Idle);
    }

    /// `true` when the plugin row is expanded.
    pub fn is_expanded(&self, machine: &str, plugin_id: &str) -> bool {
        self.expanded.contains(&cap_key(machine, plugin_id))
    }

    /// Toggle a plugin row's expansion. Returns the client frame to
    /// issue when the expansion needs a capability fetch that has not
    /// been requested yet; `None` otherwise.
    pub fn toggle_expand(&mut self, machine: &str, plugin_id: &str) -> Option<Value> {
        let key = cap_key(machine, plugin_id);
        if self.expanded.remove(&key) {
            return None;
        }
        self.expanded.insert(key);
        self.begin_capability(machine, plugin_id)
    }

    /// Begin the `capability` meta-command fetch for one plugin.
    /// `None` when already loading or resolved (failures do not
    /// auto-retry either).
    pub fn begin_capability(&mut self, machine: &str, plugin_id: &str) -> Option<Value> {
        let key = cap_key(machine, plugin_id);
        if self.capabilities.contains_key(&key) {
            return None;
        }
        self.capabilities.insert(key, CapabilityState::Loading);
        let id = self.alloc_id();
        self.pending.insert(
            id.clone(),
            PendingOp::Capability {
                machine: machine.to_string(),
                plugin_id: plugin_id.to_string(),
            },
        );
        Some(Self::frame(
            "plugin_call",
            machine,
            &id,
            serde_json::json!({
                "plugin": plugin_id,
                "command": "capability",
            }),
        ))
    }

    /// Current capability state for one plugin (`None` = not fetched).
    pub fn capability(&self, machine: &str, plugin_id: &str) -> Option<&CapabilityState> {
        self.capabilities.get(&cap_key(machine, plugin_id))
    }

    /// Begin invoking `command` on `plugin_id` — a `plugin_call` frame.
    /// `args` becomes the frame's `args` array (omitted when empty) and
    /// `stdin` its `stdin` string (omitted when `None`) — the ADR-0011
    /// structured forms the TS surfaces use (issue #716). Call state
    /// stays keyed by (machine, plugin, command): the panel shows the
    /// latest invocation per command, so a re-run with different args
    /// replaces the previous result once it settles. Re-runs are
    /// allowed once a previous call settled; a `Running` call is not
    /// duplicated.
    pub fn begin_call(
        &mut self,
        machine: &str,
        plugin_id: &str,
        command: &str,
        args: &[String],
        stdin: Option<&str>,
    ) -> Option<Value> {
        let key = call_key(machine, plugin_id, command);
        if matches!(self.calls.get(&key), Some(CallState::Running)) {
            return None;
        }
        self.calls.insert(key, CallState::Running);
        let id = self.alloc_id();
        self.pending.insert(
            id.clone(),
            PendingOp::Call {
                machine: machine.to_string(),
                plugin_id: plugin_id.to_string(),
                command: command.to_string(),
            },
        );
        let mut extra = serde_json::json!({
            "plugin": plugin_id,
            "command": command,
        });
        if !args.is_empty() {
            extra["args"] = serde_json::json!(args);
        }
        if let Some(stdin) = stdin {
            extra["stdin"] = serde_json::json!(stdin);
        }
        Some(Self::frame("plugin_call", machine, &id, extra))
    }

    /// Current call state for one (plugin, command) pair.
    pub fn call_state(&self, machine: &str, plugin_id: &str, command: &str) -> Option<&CallState> {
        self.calls.get(&call_key(machine, plugin_id, command))
    }

    /// Consume one `rpc_result` frame. `result`/`error` are the frame's
    /// payloads (`error` = `{code, message, fields?}` on failure).
    /// Returns `true` when panel state changed.
    pub fn handle_result(
        &mut self,
        id: &str,
        ok: bool,
        result: Option<&Value>,
        error: Option<&Value>,
    ) -> bool {
        let Some(op) = self.pending.remove(id) else {
            return false;
        };
        match op {
            PendingOp::List { machine } => {
                let state = if ok {
                    match parse_plugin_list(result) {
                        Some(plugins) => ProbeState::Ready(plugins),
                        None => ProbeState::Failed {
                            code: "plugin_bad_output".to_string(),
                            message: "plugin_list result carried no plugins array".to_string(),
                        },
                    }
                } else {
                    let (code, message) = error_parts(error);
                    ProbeState::Failed { code, message }
                };
                self.probes.insert(machine, state);
            }
            PendingOp::Capability { machine, plugin_id } => {
                let state = if ok {
                    match capability_info(result) {
                        Some(info) => CapabilityState::Ready(info),
                        None => CapabilityState::Failed {
                            code: "plugin_bad_output".to_string(),
                            message: "capability document was not an object".to_string(),
                        },
                    }
                } else {
                    let (code, message) = error_parts(error);
                    CapabilityState::Failed { code, message }
                };
                self.capabilities
                    .insert(cap_key(&machine, &plugin_id), state);
            }
            PendingOp::Call {
                machine,
                plugin_id,
                command,
            } => {
                let state = if ok {
                    match result {
                        Some(doc) if doc.is_object() => CallState::Finished(call_outcome(doc)),
                        _ => CallState::Failed {
                            code: "plugin_bad_output".to_string(),
                            message: "plugin_call returned no document".to_string(),
                        },
                    }
                } else {
                    let (code, message) = error_parts(error);
                    CallState::Failed { code, message }
                };
                self.calls
                    .insert(call_key(&machine, &plugin_id, &command), state);
            }
        }
        true
    }
}

/// Reduce a `capability` document to [`CapabilityInfo`]. The document
/// is the plugin's own JSON; `commands` is the advertised command-name
/// list (absent/malformed → empty, the panel then offers nothing to
/// run rather than inventing commands).
fn capability_info(result: Option<&Value>) -> Option<CapabilityInfo> {
    let doc = result?.as_object()?;
    let contract = doc
        .get("contract")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let commands = doc
        .get("commands")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|c| c.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(CapabilityInfo { contract, commands })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry_json() -> Value {
        json!({
            "plugin_id": "rebuildup.git",
            "name": "Git",
            "version": "0.2.0",
            "enabled": true,
            "plugin_root": "/plugins/git",
            "description": "git status",
            "min_herdr_version": "0.9.0",
            "platforms": ["linux", "macos", "windows"]
        })
    }

    #[test]
    fn parses_list_entries_and_skips_malformed() {
        let result = json!({
            "plugins": [
                entry_json(),
                {"plugin_id": "no-root"},
                "junk"
            ]
        });
        let entries = parse_plugin_list(Some(&result)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].plugin_id, "rebuildup.git");
        assert_eq!(entries[0].name, "Git");
        assert!(entries[0].enabled);
        assert_eq!(
            entries[0].platforms.as_deref(),
            Some(
                &[
                    "linux".to_string(),
                    "macos".to_string(),
                    "windows".to_string()
                ][..]
            )
        );
        assert!(parse_plugin_list(Some(&json!({"nope": 1}))).is_none());
    }

    #[test]
    fn verdict_disabled_first() {
        let mut e = PluginEntry::from_json(&entry_json()).unwrap();
        e.enabled = false;
        assert_eq!(
            plugin_verdict(&e, Some("0.8.0"), Some("plan9")),
            PluginVerdict::Disabled
        );
    }

    #[test]
    fn platform_id_for_os_maps_known_ids_only() {
        assert_eq!(platform_id_for_os("linux"), Some("linux"));
        assert_eq!(platform_id_for_os("macos"), Some("macos"));
        assert_eq!(platform_id_for_os("windows"), Some("windows"));
        // Case/whitespace tolerant; common aliases normalize.
        assert_eq!(platform_id_for_os(" MacOS "), Some("macos"));
        assert_eq!(platform_id_for_os("darwin"), Some("macos"));
        assert_eq!(platform_id_for_os("win32"), Some("windows"));
        // Unknown/absent stays undecided — never a wrong verdict.
        assert_eq!(platform_id_for_os("freebsd"), None);
        assert_eq!(platform_id_for_os(""), None);
    }

    #[test]
    fn verdict_platform_only_when_known() {
        let e = PluginEntry::from_json(&entry_json()).unwrap();
        // Unknown remote host platform → no verdict.
        assert_eq!(
            plugin_verdict(&e, Some("0.9.0"), None),
            PluginVerdict::Usable
        );
        // Known host missing from declared platforms → unsupported.
        let mut p = e.clone();
        p.platforms = Some(vec!["linux".to_string()]);
        match plugin_verdict(&p, Some("0.9.0"), Some("macos")) {
            PluginVerdict::UnsupportedPlatform { detail } => {
                assert!(detail.contains("macos"));
            }
            other => panic!("expected UnsupportedPlatform, got {other:?}"),
        }
        // Matching platform → usable.
        assert_eq!(
            plugin_verdict(&p, Some("0.9.0"), Some("linux")),
            PluginVerdict::Usable
        );
        // Absent platforms → no platform verdict.
        let mut q = e.clone();
        q.platforms = None;
        assert_eq!(
            plugin_verdict(&q, Some("0.9.0"), Some("macos")),
            PluginVerdict::Usable
        );
    }

    #[test]
    fn verdict_skew_uses_bridge_helper() {
        let mut e = PluginEntry::from_json(&entry_json()).unwrap();
        e.platforms = None;
        e.min_herdr_version = Some("0.9.5".to_string());
        match plugin_verdict(&e, Some("0.9.0"), None) {
            PluginVerdict::Incompatible { detail } => {
                assert!(detail.contains("0.9.5"));
            }
            other => panic!("expected Incompatible, got {other:?}"),
        }
        // Newer/equal host → usable; unknown versions → usable.
        assert_eq!(
            plugin_verdict(&e, Some("0.9.5"), None),
            PluginVerdict::Usable
        );
        assert_eq!(plugin_verdict(&e, None, None), PluginVerdict::Usable);
    }

    #[test]
    fn probe_lifecycle() {
        let mut p = PluginPanel::new();
        assert!(p.needs_probe("local"));
        let frame = p.begin_probe("local").unwrap();
        assert_eq!(frame["type"], "plugin_list");
        assert_eq!(frame["machine"], "local");
        let id = frame["id"].as_str().unwrap().to_string();
        assert!(id.starts_with(PLUGIN_ID_PREFIX));
        // In-flight: no duplicate probe.
        assert!(!p.needs_probe("local"));
        assert!(p.begin_probe("local").is_none());

        let result = json!({"plugins": [entry_json()]});
        assert!(p.handle_result(&id, true, Some(&result), None));
        match p.probe("local") {
            Some(ProbeState::Ready(list)) => assert_eq!(list.len(), 1),
            other => panic!("expected Ready, got {other:?}"),
        }
        // Ready probes do not re-issue.
        assert!(p.begin_probe("local").is_none());
        // Unknown ids are ignored.
        assert!(!p.handle_result("plg-999", true, Some(&result), None));
    }

    #[test]
    fn probe_failure_is_surfaced_not_retried() {
        let mut p = PluginPanel::new();
        let frame = p.begin_probe("local").unwrap();
        let id = frame["id"].as_str().unwrap().to_string();
        let err = json!({"code": "machine_unavailable", "message": "no host"});
        assert!(p.handle_result(&id, false, None, Some(&err)));
        match p.probe("local") {
            Some(ProbeState::Failed { code, message }) => {
                assert_eq!(code, "machine_unavailable");
                assert_eq!(message, "no host");
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        // Failure does not auto-retry; explicit reset does.
        assert!(p.begin_probe("local").is_none());
        p.reset_probe("local");
        assert!(p.needs_probe("local"));
        assert!(p.begin_probe("local").is_some());
    }

    #[test]
    fn expand_fetches_capability_and_call_invokes() {
        let mut p = PluginPanel::new();
        // Seed a ready probe directly through handle_result.
        let frame = p.begin_probe("local").unwrap();
        let id = frame["id"].as_str().unwrap().to_string();
        let result = json!({"plugins": [entry_json()]});
        p.handle_result(&id, true, Some(&result), None);

        // Expand → capability fetch frame.
        let cap_frame = p.toggle_expand("local", "rebuildup.git").unwrap();
        assert_eq!(cap_frame["type"], "plugin_call");
        assert_eq!(cap_frame["plugin"], "rebuildup.git");
        assert_eq!(cap_frame["command"], "capability");
        let cap_id = cap_frame["id"].as_str().unwrap().to_string();
        let cap_doc = json!({
            "contract": "herdr-plugins.git/v1",
            "commands": ["status", "diff"],
            "mutation_commands": ["diff"]
        });
        assert!(p.handle_result(&cap_id, true, Some(&cap_doc), None));
        match p.capability("local", "rebuildup.git") {
            Some(CapabilityState::Ready(info)) => {
                assert_eq!(info.contract, "herdr-plugins.git/v1");
                assert_eq!(
                    info.commands,
                    vec!["status".to_string(), "diff".to_string()]
                );
            }
            other => panic!("expected Ready capability, got {other:?}"),
        }

        // Invoke a command → plugin_call frame; settle with a doc.
        let call_frame = p
            .begin_call("local", "rebuildup.git", "status", &[], None)
            .unwrap();
        assert_eq!(call_frame["command"], "status");
        // No-arg calls keep args/stdin off the wire entirely.
        assert!(call_frame.get("args").is_none());
        assert!(call_frame.get("stdin").is_none());
        let call_id = call_frame["id"].as_str().unwrap().to_string();
        assert!(matches!(
            p.call_state("local", "rebuildup.git", "status"),
            Some(CallState::Running)
        ));
        // Running calls are not duplicated.
        assert!(
            p.begin_call("local", "rebuildup.git", "status", &[], None)
                .is_none()
        );
        let doc = json!({"ok": true, "branch": "main"});
        assert!(p.handle_result(&call_id, true, Some(&doc), None));
        match p.call_state("local", "rebuildup.git", "status") {
            Some(CallState::Finished(out)) => {
                assert!(out.ok);
                assert!(out.text.contains("main"));
            }
            other => panic!("expected Finished, got {other:?}"),
        }
    }

    #[test]
    fn call_contract_error_and_bridge_error() {
        let mut p = PluginPanel::new();
        let f1 = p
            .begin_call("local", "x.y", "run", &[], None)
            .unwrap();
        let id1 = f1["id"].as_str().unwrap().to_string();
        // Contract ok:false document → domain failure text.
        let doc = json!({"ok": false, "error": {"code": "usage", "message": "needs --target"}});
        p.handle_result(&id1, true, Some(&doc), None);
        match p.call_state("local", "x.y", "run") {
            Some(CallState::Finished(out)) => {
                assert!(!out.ok);
                assert!(out.text.contains("usage"));
                assert!(out.text.contains("needs --target"));
            }
            other => panic!("expected Finished, got {other:?}"),
        }
        // Bridge-level error → Failed with verbatim code.
        let f2 = p
            .begin_call("local", "x.y", "other", &[], None)
            .unwrap();
        let id2 = f2["id"].as_str().unwrap().to_string();
        let err = json!({"code": "plugin_disabled", "message": "plugin x.y is disabled"});
        p.handle_result(&id2, false, None, Some(&err));
        match p.call_state("local", "x.y", "other") {
            Some(CallState::Failed { code, message }) => {
                assert_eq!(code, "plugin_disabled");
                assert!(message.contains("disabled"));
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn call_with_args_and_stdin_reach_the_frame() {
        let mut p = PluginPanel::new();
        let args = vec!["show".to_string(), "conv-1".to_string()];
        let frame = p
            .begin_call("local", "rebuildup.conversations", "open", &args, Some("{\"x\":1}"))
            .unwrap();
        assert_eq!(frame["args"], json!(["show", "conv-1"]));
        assert_eq!(frame["stdin"], json!("{\"x\":1}"));
        // Arg-bearing calls settle under the same (plugin, command) key.
        let id = frame["id"].as_str().unwrap().to_string();
        p.handle_result(&id, true, Some(&json!({"ok": true})), None);
        assert!(matches!(
            p.call_state("local", "rebuildup.conversations", "open"),
            Some(CallState::Finished(_))
        ));
    }

    #[test]
    fn capability_failure_is_surfaced() {
        let mut p = PluginPanel::new();
        let frame = p.toggle_expand("local", "rebuildup.git").unwrap();
        let id = frame["id"].as_str().unwrap().to_string();
        let err = json!({"code": "plugin_incompatible", "message": "no contract"});
        p.handle_result(&id, false, None, Some(&err));
        match p.capability("local", "rebuildup.git") {
            Some(CapabilityState::Failed { code, .. }) => {
                assert_eq!(code, "plugin_incompatible")
            }
            other => panic!("expected Failed, got {other:?}"),
        }
    }
}
