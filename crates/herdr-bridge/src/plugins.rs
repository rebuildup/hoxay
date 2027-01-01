//! hoxay-plugins contract boundary (ADR-0011, issue #619).
//!
//! Port of `server/plugins/host.ts` + `src/shell/plugins/errors.ts` semantics:
//!
//! - Discovery (`herdr plugin list --json`), capability verification and
//!   the command call are separate steps so that not-installed / disabled
//!   / incompatible / unreachable / contract-error stay distinct instead
//!   of collapsing into an empty result.
//! - Every capability is consumed by executing the plugin's own CLI
//!   (`<plugin_root>/bin/<name> <command>` — the native-binary contract
//!   layout, hoxay-plugins ADR-0035/0037) as argv **on the host
//!   that owns the herdr session** — `LocalPluginHost` spawns directly;
//!   remote hosts are injected by the GPUI host (#618) through the
//!   `PluginHost` trait (the TS SSH transport has no Rust counterpart
//!   yet, and this layer must not invent a different shell-out).
//! - `PLUGIN_ENV_SCRUB` is removed from every child environment
//!   (removal, not blanking); `HERDR_SOCKET_PATH` is re-pinned after the
//!   scrub for discovery on socket-aware hosts.
//! - Single-flight coalescing and the contract-read TTL cache with
//!   mutation invalidation (issue #424), per-machine exec semaphore
//!   with deadline budget (issue #538), TTL caches that never store
//!   failures or contract-less capability documents (issue #339),
//!   version-keyed capability documents
//!   (issue #539), bounded contract error fields (issue #257) and the
//!   partial-failure report convention all mirror the TS service.
//!
//! Everything here is blocking: callers (the session hub, the GPUI
//! host) run plugin work on worker threads, matching the TS async
//! surface where each call occupies a task anyway.

use crate::{herdr_socket_path, HerdrError};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/* ------------------------------------------------------------------ */
/* Constants (plugins.ts)                                               */
/* ------------------------------------------------------------------ */

/// Per-stream ceiling for plugin exec output, shared by the local spawn
/// path and any injected remote transport: a plugin emitting unbounded
/// stdout must not grow bridge memory without limit. The cap keeps the
/// *tail*.
pub const OUTPUT_CAP: usize = 16 * 1024 * 1024;

const DISCOVERY_TTL: Duration = Duration::from_secs(30);
const CAPABILITY_TTL: Duration = Duration::from_secs(60);
/// TTL for cached contract-read documents (issue #424). Bounds staleness
/// for changes made outside this process (other clients, the plugin's
/// own triggers); mutations executed through this service purge the
/// plugin's entries immediately, so the TTL only covers out-of-band
/// change.
const READ_CACHE_TTL: Duration = Duration::from_secs(5);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// Aggregate deadline for a normal read/refresh request that carries
/// no explicit `timeout_ms` (issue #1102): discovery + capability +
/// exec must settle inside 5s or the request fails closed as
/// `plugin_timeout`. Long operations (remote SSH probe, textgen
/// generations, git remote) are separate contracts and must pass an
/// explicit `timeout_ms`.
const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 5_000;
/// textgen-v1 agent-path tasks default to 120–600s internally; the cap
/// must cover the largest per-task default or long generations die as
/// plugin_timeout.
const MAX_TIMEOUT_MS: u64 = 600_000;
const DEFAULT_MAX_CONCURRENT_EXECS: usize = 4;
/// `plugin_call` frame validator bound (shared/protocol.ts): stdin is
/// bounded upstream; the service trusts but never logs it.
const MIN_CALL_TIMEOUT_MS: u64 = 500;

/// Environment variable names removed from every plugin child
/// environment — `PLUGIN_ENV_SCRUB` in plugins.ts (issues #228/#270,
/// #280, ADR-0022/0023). Names are *removed*, not blanked.
pub const PLUGIN_ENV_SCRUB: &[&str] = &[
    // Socket/session targeting.
    "HERDR_SOCKET_PATH",
    "HERDR_CLIENT_SOCKET_PATH",
    "HERDR_SESSION",
    // Pane identity injected into herdr panes and plugin runtimes.
    "HERDR_PANE_ID",
    "HERDR_WORKSPACE_ID",
    "HERDR_TAB_ID",
    "HERDR_PLUGIN_CONTEXT_JSON",
    // Runtime markers and the plugin-runtime injection set.
    "HERDR_BIN_PATH",
    "HERDR_ENV",
    "HERDR_PLUGIN_ID",
    "HERDR_PLUGIN_ROOT",
    "HERDR_PLUGIN_CONFIG_DIR",
    "HERDR_PLUGIN_STATE_DIR",
    "HERDR_PLUGIN_ENTRYPOINT_ID",
    "HERDR_PLUGIN_ACTION_ID",
    "HERDR_PLUGIN_EVENT",
    "HERDR_PLUGIN_EVENT_JSON",
    "HERDR_PLUGIN_CLICKED_URL",
    "HERDR_PLUGIN_LINK_HANDLER_ID",
    // Git repo/config/transport targeting (ADR-0023).
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_CONFIG",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_ASKPASS",
    "GIT_PROXY_COMMAND",
    "GIT_EXEC_PATH",
];

/* ------------------------------------------------------------------ */
/* Host execution                                                       */
/* ------------------------------------------------------------------ */

/// Outcome of one plugin argv exec — `PluginExecOutcome` in plugins.ts.
/// `code` is `None` when the process could not be spawned/exec failed
/// (surfaced as `plugin_exec_failed`).
#[derive(Debug, Clone)]
pub struct PluginExecOutcome {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// The caller's cancel flag fired while the process ran — the host
    /// killed the process tree early (#1102). Distinct from `timed_out`:
    /// cancellation is a client-initiated terminal state, not a budget
    /// overrun.
    pub cancelled: bool,
    /// Spawn/transport-level failure text when `code` is `None`.
    pub error: Option<String>,
}

/// Options for one plugin exec — `PluginExecOptions` in plugins.ts.
#[derive(Debug, Clone, Default)]
pub struct PluginExecOptions {
    /// Host-local working directory (plugin_root for contract calls).
    pub cwd: Option<String>,
    /// Exec deadline in milliseconds. For `exec_with_slot` callers this
    /// is the *remaining* budget after queue wait.
    pub timeout_ms: u64,
    /// Environment variable names removed from the child environment.
    pub env_remove: Vec<String>,
    /// Environment variables set on the child *after* `env_remove`.
    pub env_set: Vec<(String, String)>,
    /// Payload written to the child's stdin, then stdin is closed.
    pub stdin: Option<String>,
    /// Cooperative cancel flag (#1102): hosts that can abort the exec
    /// early (the local spawn loop kills the process tree) should poll
    /// it; transports that cannot still honor the `timeout_ms` bound.
    /// `None` = uncancellable exec (e.g. callers outside the request
    /// lifecycle).
    pub cancel: Option<Arc<AtomicBool>>,
}

/// Executes argv on the host owning the herdr session — the Rust
/// counterpart of `PluginHost` in plugins.ts. Implementations must be
/// blocking; the service runs them on the caller's thread under the
/// per-machine exec semaphore.
pub trait PluginHost: Send + Sync {
    fn exec(&self, argv: &[String], options: &PluginExecOptions) -> PluginExecOutcome;
    /// Session name passed to the plugin CLI as `--session`, or `None`
    /// for the default session (the plugin maps `default` to a
    /// named-session socket that does not exist — ADR-0011 §5).
    fn plugin_session(&self) -> Option<&str> {
        None
    }
    /// Absolute path of the herdr API socket this host's session lives
    /// on. Passed to plugin CLIs as `--socket PATH` and to
    /// `herdr plugin list` as `HERDR_SOCKET_PATH` re-pinned after the
    /// scrub. Wins over `plugin_session` when both are set (#289).
    fn plugin_socket(&self) -> Option<&str> {
        None
    }
    /// argv prefix for herdr CLI calls (`plugin list` discovery).
    /// Local hosts leave this as plain `herdr`; remote hosts pass the
    /// resolved remote herdr path (plus `--session` for named sessions).
    fn herdr_argv(&self) -> Vec<String> {
        vec!["herdr".to_string()]
    }
    /// Whether plugin argv executes on this host's own filesystem.
    /// Only local hosts may use the legacy `src/cli.ts` fallback,
    /// which probes the local fs (#1082); a remote root's layout is
    /// not visible from here and keeps the contract binary argv.
    fn plugin_local(&self) -> bool {
        false
    }
}

/// Build the child environment for a plugin exec — `pluginChildEnv` in
/// plugins.ts: the process environment minus `env_remove`, plus
/// `env_set` applied last. Returns `None` when neither is requested so
/// the child inherits the parent env untouched.
pub fn plugin_child_env(
    env_remove: &[String],
    env_set: &[(String, String)],
) -> Option<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    if env_remove.is_empty() && env_set.is_empty() {
        return None;
    }
    let remove: HashSet<&str> = env_remove.iter().map(String::as_str).collect();
    let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            k.to_str()
                .map(|k| !remove.contains(k))
                .unwrap_or(true)
        })
        .collect();
    for (k, v) in env_set {
        env.push((k.into(), v.into()));
    }
    Some(env)
}

/// Kill a spawned plugin process *and its descendants* (issue #537):
/// `child.kill()` alone only signals the direct child — a plugin CLI
/// that spawned `git`/helpers would leave them running after a timeout.
#[cfg(unix)]
fn kill_process_tree(child: &mut std::process::Child) {
    // The child was spawned in its own process group (see `spawn`);
    // kill(-pid) reaches the whole group, with a direct kill as failsafe.
    let pid = child.id() as i32;
    unsafe {
        if libc::kill(-pid, libc::SIGKILL) != 0 {
            let _ = child.kill();
        }
    }
}

#[cfg(windows)]
fn kill_process_tree(child: &mut std::process::Child) {
    // Windows has no POSIX-style groups for this: `taskkill /T /F`
    // walks the tree. Do NOT child.kill() first — once the root is dead
    // taskkill can no longer resolve the tree and grandchildren would
    // survive; the direct kill is only a failsafe.
    let pid = child.id();
    let killer = std::process::Command::new("taskkill")
        .args(["/pid", &pid.to_string(), "/T", "/F"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match killer {
        Ok(mut k) => {
            // Give taskkill a moment; it exits quickly.
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match k.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = k.kill();
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        }
        Err(_) => {
            let _ = child.kill();
        }
    }
}

/// `localPluginHost` in plugins.ts: argv runs directly; PATH resolution
/// is the OS default. `plugin_socket` is the herdr API socket the bridge
/// itself uses (`herdr_socket_path()` — `HERDR_SOCKET` env or the
/// default socket), forwarded to every plugin exec so contract calls,
/// capability probes and `herdr plugin list` discovery all target the
/// same Host/Session (issue #289).
pub struct LocalPluginHost {
    plugin_socket: String,
}

impl LocalPluginHost {
    pub fn new(plugin_socket: String) -> Self {
        Self { plugin_socket }
    }

    /// The #289 default: the bridge's own resolved socket.
    pub fn for_bridge_socket() -> Self {
        Self::new(herdr_socket_path())
    }
}

impl PluginHost for LocalPluginHost {
    fn plugin_local(&self) -> bool {
        true
    }

    fn plugin_socket(&self) -> Option<&str> {
        Some(&self.plugin_socket)
    }

    fn exec(&self, argv: &[String], options: &PluginExecOptions) -> PluginExecOutcome {
        use std::io::Write;
        use std::process::{Command, Stdio};

        if argv.is_empty() {
            return PluginExecOutcome {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                cancelled: false,
                error: Some("empty argv".to_string()),
            };
        }
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &options.cwd {
            cmd.current_dir(cwd);
        }
        if let Some(env) = plugin_child_env(&options.env_remove, &options.env_set) {
            cmd.env_clear().envs(env);
        }
        #[cfg(unix)]
        {
            // POSIX only: make the child a process-group leader so a
            // timeout can SIGKILL the whole tree, not just the direct
            // `bun` process (issue #537). On Windows `taskkill /T` walks
            // the tree instead.
            use std::os::unix::process::CommandExt;
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        Err(std::io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                });
            }
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                return PluginExecOutcome {
                    code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: false,
                    cancelled: false,
                    error: Some(spawn_error_text(&e, &argv[0])),
                };
            }
        };

        // stdin is a pipe so contract payloads can be written; it is
        // always ended immediately after the write so stdin-reading CLIs
        // see EOF (issue #458). EPIPE when the child exits before
        // consuming stdin is benign.
        if let Some(mut stdin) = child.stdin.take() {
            let payload = options.stdin.clone().unwrap_or_default();
            std::thread::spawn(move || {
                let _ = stdin.write_all(payload.as_bytes());
                let _ = stdin.flush();
                // `stdin` drops here → EOF.
            });
        }

        // Collect stdout/stderr on reader threads, tail-capped at
        // OUTPUT_CAP — same semantics on every transport.
        let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr = Arc::new(Mutex::new(Vec::<u8>::new()));
        let mut readers = Vec::new();
        for (stream, sink) in [
            (
                child
                    .stdout
                    .take()
                    .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                stdout.clone(),
            ),
            (
                child
                    .stderr
                    .take()
                    .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
                stderr.clone(),
            ),
        ] {
            if let Some(mut stream) = stream {
                readers.push(std::thread::spawn(move || {
                    use std::io::Read;
                    let mut buf = [0u8; 64 * 1024];
                    loop {
                        match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let mut guard = sink.lock().unwrap();
                                append_output_capped(&mut guard, &buf[..n]);
                            }
                        }
                    }
                }));
            }
        }

        let deadline = Instant::now() + Duration::from_millis(options.timeout_ms.max(1));
        let mut timed_out = false;
        let mut cancelled = false;
        let code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code(),
                Ok(None) => {
                    if options
                        .cancel
                        .as_ref()
                        .map(|c| c.load(Ordering::SeqCst))
                        .unwrap_or(false)
                    {
                        // Cooperative cancel (#1102): kill the whole
                        // process tree like the timeout path so no
                        // descendant outlives the request.
                        cancelled = true;
                        kill_process_tree(&mut child);
                        let _ = child.wait();
                        break None;
                    }
                    if Instant::now() >= deadline {
                        timed_out = true;
                        kill_process_tree(&mut child);
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => {
                    return PluginExecOutcome {
                        code: None,
                        stdout: String::new(),
                        stderr: String::new(),
                        timed_out,
                        cancelled,
                        error: Some(e.to_string()),
                    };
                }
            }
        };
        for reader in readers {
            let _ = reader.join();
        }
        let stdout_text = String::from_utf8_lossy(&stdout.lock().unwrap()).into_owned();
        let stderr_text = String::from_utf8_lossy(&stderr.lock().unwrap()).into_owned();
        PluginExecOutcome {
            code,
            stdout: stdout_text,
            stderr: stderr_text,
            timed_out,
            cancelled,
            error: None,
        }
    }
}

/// Spawn-failure text matching the Bun/Node `child_process` error the
/// TS bridge surfaces verbatim — `ENOENT: no such file or directory,
/// posix_spawn '<program>'` — so `plugin_exec_failed` details render
/// identically on both bridge transports (hoxay #1015). Falls back to
/// the io error's own display for errnos outside the common set.
#[cfg(unix)]
fn spawn_error_text(e: &std::io::Error, program: &str) -> String {
    let name = match e.raw_os_error() {
        Some(libc::ENOENT) => "ENOENT",
        Some(libc::EACCES) => "EACCES",
        Some(libc::EPERM) => "EPERM",
        Some(libc::ENOEXEC) => "ENOEXEC",
        Some(libc::E2BIG) => "E2BIG",
        Some(libc::ELOOP) => "ELOOP",
        Some(libc::ENAMETOOLONG) => "ENAMETOOLONG",
        Some(libc::ENOTDIR) => "ENOTDIR",
        Some(libc::EISDIR) => "EISDIR",
        Some(libc::ETXTBSY) => "ETXTBSY",
        Some(libc::ENOMEM) => "ENOMEM",
        _ => return e.to_string(),
    };
    let raw = e.raw_os_error().unwrap_or(0);
    // libuv's uv_strerror table is the lowercase strerror text; C
    // strerror capitalizes the first letter, so fold it back.
    let msg = unsafe {
        let p = libc::strerror(raw);
        if p.is_null() {
            return e.to_string();
        }
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
    };
    let mut chars = msg.chars();
    let lower = match chars.next() {
        Some(f) => f.to_lowercase().collect::<String>() + chars.as_str(),
        None => msg,
    };
    format!("{name}: {lower}, posix_spawn '{program}'")
}

#[cfg(not(unix))]
fn spawn_error_text(e: &std::io::Error, _program: &str) -> String {
    e.to_string()
}

/// Append one chunk under OUTPUT_CAP, keeping the most recent bytes —
/// `appendOutputCapped` in plugins.ts.
fn append_output_capped(current: &mut Vec<u8>, chunk: &[u8]) {
    if current.len() >= OUTPUT_CAP {
        return;
    }
    current.extend_from_slice(chunk);
    if current.len() > OUTPUT_CAP {
        let excess = current.len() - OUTPUT_CAP;
        current.drain(..excess);
    }
}

/* ------------------------------------------------------------------ */
/* Error-field boundary (issue #257)                                    */
/* ------------------------------------------------------------------ */

const ERROR_FIELD_RESERVED: &[&str] = &["code", "message", "kind", "contract", "ok", "type"];
/// Documented contract extras allowed to cross the bridge.
const ERROR_FIELD_ALLOWLIST: &[&str] = &[
    "project_id",
    "key",
    "root",
    "repos",
    "name",
    "matches",
    "run_id",
    "target",
    "path",
    "reason",
    "layer",
    "id",
    "repo",
    "cwd",
    "pane_id",
    "branch",
    "remote",
    "panes",
    "pre_restore_checkpoint_id",
    "pre_restore_ref",
    "pre_restore_commit",
];
const MAX_ERROR_FIELDS: usize = 24;
const MAX_ERROR_STRING: usize = 2048;
const MAX_ERROR_ARRAY: usize = 64;
const MAX_ERROR_OBJECT_KEYS: usize = 32;
const MAX_ERROR_DEPTH: usize = 4;
const MAX_ERROR_VALUE_BYTES: usize = 8 * 1024;
const MAX_ERROR_FIELDS_BYTES: usize = 16 * 1024;

fn error_field_key_ok(key: &str) -> bool {
    let len = key.len();
    (1..=64).contains(&len)
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

/// Bound one JSON-ish value — `boundErrorValue` in plugins.ts. Returns
/// `None` for anything not safely forwardable.
fn bound_error_value(value: &Value, depth: usize) -> Option<Value> {
    match value {
        Value::Null | Value::Bool(_) => Some(value.clone()),
        Value::Number(n) => {
            // serde_json numbers are always finite, but keep the guard
            // for parity with the TS `Number.isFinite` check.
            if n.as_f64().map(|f| f.is_finite()).unwrap_or(false) {
                Some(value.clone())
            } else {
                None
            }
        }
        Value::String(s) => {
            if s.chars().count() > MAX_ERROR_STRING {
                let truncated: String = s.chars().take(MAX_ERROR_STRING).collect();
                Some(Value::String(truncated))
            } else {
                Some(value.clone())
            }
        }
        _ if depth >= MAX_ERROR_DEPTH => None,
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items.iter().take(MAX_ERROR_ARRAY) {
                if let Some(bounded) = bound_error_value(item, depth + 1) {
                    out.push(bounded);
                }
            }
            Some(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = Map::new();
            let mut count = 0;
            for (k, v) in map {
                if count >= MAX_ERROR_OBJECT_KEYS {
                    break;
                }
                if !error_field_key_ok(k) {
                    continue;
                }
                if let Some(bounded) = bound_error_value(v, depth + 1) {
                    out.insert(k.clone(), bounded);
                    count += 1;
                }
            }
            Some(Value::Object(out))
        }
    }
}

/// Extract the bounded, allowlisted extras from a parsed contract
/// `error` object — `pluginErrorFields` in plugins.ts. `None` when
/// nothing survives (the common case for older plugin revisions).
fn plugin_error_fields(error: &Map<String, Value>) -> Option<Map<String, Value>> {
    let mut fields = Map::new();
    let mut total = 0usize;
    let mut count = 0usize;
    for (key, raw) in error {
        if count >= MAX_ERROR_FIELDS || total >= MAX_ERROR_FIELDS_BYTES {
            break;
        }
        if ERROR_FIELD_RESERVED.contains(&key.as_str())
            || !ERROR_FIELD_ALLOWLIST.contains(&key.as_str())
        {
            continue;
        }
        let Some(bounded) = bound_error_value(raw, 0) else {
            continue;
        };
        let serialized = serde_json::to_string(&bounded).unwrap_or_default();
        if serialized.is_empty() || serialized.len() > MAX_ERROR_VALUE_BYTES {
            continue;
        }
        total += serialized.len();
        fields.insert(key.clone(), bounded);
        count += 1;
    }
    if count > 0 {
        Some(fields)
    } else {
        None
    }
}

/* ------------------------------------------------------------------ */
/* Exec outcome → document or HerdrError (`outcomeToJson`)              */
/* ------------------------------------------------------------------ */

fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str(text.trim()).ok()
}

fn is_record(value: &Value) -> bool {
    value.is_object()
}

fn herdr_error(code: &str, message: impl Into<String>) -> HerdrError {
    HerdrError::new(code, message)
}

/// Map an exec outcome to either a parsed JSON document or a
/// `HerdrError` — `outcomeToJson` in plugins.ts, including the
/// partial-failure report convention and the `plugin_exit` report
/// shape.
fn outcome_to_json(
    outcome: &PluginExecOutcome,
    what: &str,
) -> Result<Value, HerdrError> {
    if outcome.cancelled {
        return Err(herdr_error(
            "plugin_cancelled",
            format!("{what} was cancelled"),
        ));
    }
    if outcome.timed_out {
        return Err(herdr_error("plugin_timeout", format!("{what} timed out")));
    }
    let Some(code) = outcome.code else {
        let detail = outcome
            .error
            .clone()
            .or_else(|| {
                let t = outcome.stderr.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            })
            .unwrap_or_else(|| "unknown".to_string());
        return Err(herdr_error(
            "plugin_exec_failed",
            format!("{what} could not run: {detail}"),
        ));
    };
    if code != 0 {
        // Contract failure shape: {contract, ok:false, error:{code,message}}
        // on stderr with exit 1 (handled) or 2 (usage). Preserve the
        // plugin's own code so callers can distinguish e.g. `usage`.
        if let Some(doc) = parse_json(&outcome.stderr) {
            if is_record(&doc) {
                if let Some(err) = doc.get("error").filter(|e| is_record(e)) {
                    let err_map = err.as_object().unwrap();
                    // Partial-failure convention: the plugin prints the
                    // FULL per-repo report on stdout, a summary error on
                    // stderr and exits 1 — hand the report back as the
                    // result document with the stderr error attached.
                    if let Some(stdout_doc) = parse_json(&outcome.stdout) {
                        if is_record(&stdout_doc) && stdout_doc.get("ok") == Some(&Value::Bool(false))
                        {
                            let mut merged = stdout_doc.as_object().unwrap().clone();
                            if let Some(Value::Object(bounded_map)) =
                                bound_error_value(&Value::Object(err_map.clone()), 0)
                            {
                                merged.insert("error".into(), Value::Object(bounded_map));
                            }
                            return Ok(Value::Object(merged));
                        }
                    }
                    // Contracts may carry the real classification in
                    // `kind` with a generic `code`; prefer kind (ADR-0011 §4).
                    let kind = err_map.get("kind").and_then(Value::as_str);
                    let code_str = kind
                        .or_else(|| err_map.get("code").and_then(Value::as_str))
                        .unwrap_or("plugin_error");
                    let message = err_map
                        .get("message")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| outcome.stderr.trim().to_string());
                    let fields = plugin_error_fields(err_map);
                    let mut e = herdr_error(code_str, message);
                    e.fields = fields;
                    return Err(e);
                }
            }
        }
        // Exit-nonzero with no stderr error document but a contract
        // `ok:false` document on stdout (secrets-v1 `resolve`): hand the
        // report back with the exit status attached.
        if let Some(report) = parse_json(&outcome.stdout) {
            if is_record(&report)
                && report.get("ok") == Some(&Value::Bool(false))
                && report
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(|c| !c.is_empty())
                    .unwrap_or(false)
            {
                let mut merged = report.as_object().unwrap().clone();
                merged.insert(
                    "error".into(),
                    json!({
                        "code": "plugin_exit",
                        "kind": format!("exit_{code}"),
                        "message": format!("{what} exited {code} with an ok:false report"),
                    }),
                );
                return Ok(Value::Object(merged));
            }
        }
        let tail = {
            let t = outcome.stderr.trim();
            if t.is_empty() {
                outcome.stdout.trim()
            } else {
                t
            }
        };
        let tail: String = tail.chars().rev().take(400).collect::<String>().chars().rev().collect();
        return Err(herdr_error(
            "plugin_error",
            format!(
                "{what} exited {code}{}",
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(": {tail}")
                }
            ),
        ));
    }
    let Some(doc) = parse_json(&outcome.stdout) else {
        return Err(herdr_error(
            "plugin_bad_output",
            format!("{what} did not produce a JSON document on stdout"),
        ));
    };
    Ok(doc)
}

/* ------------------------------------------------------------------ */
/* Request lifecycle context (#1102)                                    */
/* ------------------------------------------------------------------ */

/// Identity + cancellation for one `plugin_list`/`plugin_call` request.
/// The bridge hub registers the request id → cancel flag so a
/// `plugin_cancel` frame (or machine disconnect) can abort the
/// in-flight operation; the flag is checked between pipeline stages,
/// inside exec queue waits and — for hosts that support it — inside
/// the exec itself.
#[derive(Debug, Clone)]
pub struct PluginOp {
    /// The client frame's request id — lifecycle log correlation only.
    pub id: String,
    /// Set by `plugin_cancel` or disconnect; `None` for callers outside
    /// the request lifecycle (uncancellable).
    pub cancel: Option<Arc<AtomicBool>>,
}

impl PluginOp {
    pub fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .map(|c| c.load(Ordering::SeqCst))
            .unwrap_or(false)
    }
}

/// Budget + identity propagated through one request's pipeline stages
/// (#1102): `deadline` is the request's *aggregate* deadline — every
/// stage exec receives `min(stage cap, remaining)` and every queue /
/// coalesce wait is bounded by it, so the whole
/// discovery → capability → exec chain settles inside the caller's
/// `timeout_ms` instead of each stage restarting its own budget.
struct StageCtx<'a> {
    deadline: Instant,
    op: Option<&'a PluginOp>,
}

impl<'a> StageCtx<'a> {
    fn new(deadline: Instant, op: Option<&'a PluginOp>) -> Self {
        Self { deadline, op }
    }

    /// Remaining budget at this instant; `None` once expired.
    fn remaining(&self) -> Option<Duration> {
        self.deadline.checked_duration_since(Instant::now())
    }

    fn cancelled(&self) -> bool {
        self.op.map(|o| o.is_cancelled()).unwrap_or(false)
    }

    /// Stage exec budget: the stage's own cap bounded by the remaining
    /// aggregate budget. `None` when the deadline already passed —
    /// callers turn that into `plugin_timeout` without spawning.
    fn stage_budget(&self, stage_cap: Duration) -> Option<u64> {
        let remaining = self.remaining()?;
        if remaining.is_zero() {
            return None;
        }
        Some(remaining.min(stage_cap).as_millis().max(1) as u64)
    }

    fn cancel_flag(&self) -> Option<Arc<AtomicBool>> {
        self.op.and_then(|o| o.cancel.clone())
    }
}

/// Why a coalesced wait ended without a value (#1102): the waiter's own
/// deadline expired or its cancel flag fired — the shared operation
/// itself keeps running for its other callers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitExit {
    Timeout,
    Cancelled,
}

/// `[plugin-op]` lifecycle log (#1102): emitted only when the caller
/// supplied a `PluginOp`, so request-id-correlated stage/queue/exec/
/// total timings and terminal reasons land in the bridge log. Payloads
/// are never logged — stage names, machines and outcomes only.
fn op_log(ctx: Option<&StageCtx<'_>>, detail: &str) {
    if let Some(op) = ctx.and_then(|c| c.op) {
        eprintln!("[plugin-op] id={} {detail}", op.id);
    }
}

/// Terminal error for a request that ended without a value (#1102).
fn wait_exit_error(exit: WaitExit, what: &str) -> HerdrError {
    match exit {
        WaitExit::Timeout => herdr_error("plugin_timeout", format!("{what} timed out")),
        WaitExit::Cancelled => herdr_error("plugin_cancelled", format!("{what} was cancelled")),
    }
}

/// Cooperative-cancel checkpoint between pipeline stages (#1102).
fn ensure_active(ctx: &StageCtx<'_>, what: &str) -> Result<(), HerdrError> {
    if ctx.cancelled() {
        return Err(herdr_error("plugin_cancelled", format!("{what} was cancelled")));
    }
    Ok(())
}

/// Absolute deadline for one stage exec: `min(stage_cap, remaining
/// aggregate)` under a request ctx, or `now + stage_cap` for callers
/// outside the lifecycle. `None` once the aggregate deadline expired —
/// the caller maps that to `plugin_timeout` without spawning.
fn stage_exec_deadline(ctx: Option<&StageCtx<'_>>, stage_cap: Duration) -> Option<Instant> {
    match ctx {
        Some(c) => c
            .stage_budget(stage_cap)
            .map(|ms| Instant::now() + Duration::from_millis(ms)),
        None => Some(Instant::now() + stage_cap),
    }
}

/* ------------------------------------------------------------------ */
/* Single-flight + exec semaphore                                       */
/* ------------------------------------------------------------------ */

/// One in-flight coalesced operation (issue #424): concurrent identical
/// callers share the result; the entry is removed on settle so nothing
/// is cached and failures are never shared beyond the flight.
#[derive(Default)]
struct Flight {
    state: Mutex<FlightState>,
    cv: Condvar,
}

#[derive(Default)]
struct FlightState {
    result: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

static EXEC_SLOT_IDS: AtomicU64 = AtomicU64::new(1);

struct ExecSlotState {
    active: usize,
    /// FIFO queue of waiter ids.
    queue: VecDeque<u64>,
    /// Waiter ids granted a slot (still counted in `active`).
    granted: HashSet<u64>,
}

/// Per-machine exec slot state enforcing the concurrency bound
/// (issue #538). A granted slot is released by dropping the guard;
/// release hands the slot directly to the next waiter so `active` never
/// exceeds the bound.
struct ExecSlot {
    state: Mutex<ExecSlotState>,
    cv: Condvar,
}

/// Outcome of waiting for an exec slot (#1102): a granted guard, the
/// queue deadline expiring, or the request's cancel flag firing.
enum SlotAcquire {
    Guard(ExecGuard),
    Timeout,
    Cancelled,
}

/// RAII release for one exec slot.
struct ExecGuard {
    slot: Arc<ExecSlot>,
    service_slots: Arc<Mutex<HashMap<String, Arc<ExecSlot>>>>,
    machine: String,
}

impl Drop for ExecGuard {
    fn drop(&mut self) {
        let mut s = self.slot.state.lock().unwrap();
        // Hand the slot straight to the next waiter: `active` unchanged.
        if let Some(next) = s.queue.pop_front() {
            s.granted.insert(next);
            self.slot.cv.notify_all();
            return;
        }
        s.active = s.active.saturating_sub(1);
        let dead = s.active == 0 && s.queue.is_empty();
        drop(s);
        if dead {
            self.service_slots
                .lock()
                .unwrap()
                .remove(&self.machine);
        }
    }
}

/* ------------------------------------------------------------------ */
/* Service                                                              */
/* ------------------------------------------------------------------ */

/// `PluginCallRequest` in plugins.ts (the `plugin_call` frame payload).
#[derive(Debug, Clone)]
pub struct PluginCallRequest {
    pub plugin: String,
    pub command: String,
    pub args: Option<Vec<String>>,
    /// Written to the plugin CLI's stdin, then closed (issue #458).
    pub stdin: Option<String>,
    pub timeout_ms: Option<u64>,
}

/// One `plugin_list` entry — `PluginListEntry` in shared/protocol.ts.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginListEntry {
    pub plugin_id: String,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub plugin_root: String,
    pub description: Option<String>,
    /// Lowest herdr version the plugin supports (`min_herdr_version`).
    /// Absent on hosts/plugins that do not report it — never fabricated.
    pub min_herdr_version: Option<String>,
    /// OS ids the plugin supports (`platforms`).
    pub platforms: Option<Vec<String>>,
}

impl PluginListEntry {
    pub fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("plugin_id".into(), json!(self.plugin_id));
        obj.insert("name".into(), json!(self.name));
        obj.insert("version".into(), json!(self.version));
        obj.insert("enabled".into(), json!(self.enabled));
        obj.insert("plugin_root".into(), json!(self.plugin_root));
        if let Some(d) = &self.description {
            obj.insert("description".into(), json!(d));
        }
        if let Some(m) = &self.min_herdr_version {
            obj.insert("min_herdr_version".into(), json!(m));
        }
        if let Some(p) = &self.platforms {
            obj.insert("platforms".into(), json!(p));
        }
        Value::Object(obj)
    }
}

/// `PluginListResult` in shared/protocol.ts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginListResult {
    pub plugins: Vec<PluginListEntry>,
}

impl PluginListResult {
    pub fn to_json(&self) -> Value {
        json!({
            "plugins": self.plugins.iter().map(PluginListEntry::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Version-skew check — `compareVersions` + `pluginHerdrSkew` in
/// shared/protocol.ts. Returns a display-ready detail string only when
/// the host herdr is *definitively* older than the plugin's
/// `min_herdr_version`; `None` when compatible or either version is
/// unknown — missing data never blocks a surface.
pub fn plugin_herdr_skew(
    min_herdr_version: Option<&str>,
    host_version: Option<&str>,
) -> Option<String> {
    let min = min_herdr_version?;
    if min.is_empty() {
        return None;
    }
    let host = host_version?;
    let cmp = compare_versions(host, min)?;
    if cmp >= 0 {
        return None;
    }
    Some(format!(
        "requires herdr >= {min} (host reports {host})"
    ))
}

/// `compareVersions` in shared/protocol.ts: dotted-numeric compare with
/// zero padding; `None` when either side has no numeric prefix — callers
/// must treat `None` as "unknown", never as equal.
pub fn compare_versions(a: &str, b: &str) -> Option<i32> {
    /// Longest `\d+(\.\d+)*` prefix — the TS regex
    /// `/^\s*v?(\d+(?:\.\d+)*)/` — parsed into components.
    fn parse(v: &str) -> Option<Vec<u64>> {
        let trimmed = v.trim_start();
        let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
        let bytes = trimmed.as_bytes();
        let mut i = 0;
        // First component: one or more digits.
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return None;
        }
        let mut parts = vec![trimmed[start..i].parse::<u64>().ok()?];
        // Subsequent: '.' + digits, greedily.
        loop {
            if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                let dstart = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i > dstart {
                    parts.push(trimmed[dstart..i].parse::<u64>().ok()?);
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        Some(parts)
    }
    let left = parse(a)?;
    let right = parse(b)?;
    let len = left.len().max(right.len());
    for i in 0..len {
        let l = left.get(i).copied().unwrap_or(0);
        let r = right.get(i).copied().unwrap_or(0);
        if l != r {
            return Some(if l < r { -1 } else { 1 });
        }
    }
    Some(0)
}

struct CapabilityCacheEntry {
    at: Instant,
    /// Parsed capability document. Probe failures AND documents without
    /// a `contract` field are never cached (#339): both are either a
    /// cold-start transient or a genuinely incompatible plugin, and
    /// either way the next call must re-probe rather than replay a
    /// poisoned TTL window.
    doc: Value,
}

/// The compatibility gate field (#339): a capability document only
/// counts when it carries a non-empty `contract` string — the same
/// check `call_inner` applies before gating commands. A document
/// without it is indistinguishable from cold-start noise (observed on a
/// remote whose first `bun run` exited 0 with contract-less output on a
/// cold bun cache), so the probe retries once and never caches the
/// suspect doc.
fn capability_doc_has_contract(doc: &Value) -> bool {
    doc.get("contract")
        .and_then(Value::as_str)
        .map(|c| !c.is_empty())
        .unwrap_or(false)
}

/// Resolves the `PluginHost` for a machine — the host-facing injection
/// point for remote (SSH) machines. `None` means the machine has no
/// reachable plugin host (`machine_unavailable`).
pub type PluginHostResolver =
    Arc<dyn Fn(&str) -> Option<Arc<dyn PluginHost>> + Send + Sync>;

/// `PluginService` in plugins.ts: discovery + contract calls against a
/// per-machine `PluginHost`, with TTL caches, single-flight coalescing
/// and the exec concurrency bound.
pub struct PluginService {
    host_for: PluginHostResolver,
    /// machine → (cached_at, result); failures are never stored (#339).
    discovery: Mutex<HashMap<String, (Instant, PluginListResult)>>,
    capabilities: Mutex<HashMap<String, CapabilityCacheEntry>>,
    /// In-flight operations keyed for single-flight coalescing (#424).
    inflight: Mutex<HashMap<String, Arc<Flight>>>,
    /// Cached read-command documents keyed
    /// `read␀machine␀plugin_root␀command␀args` (#424). Only contract-
    /// declared reads (`mutation_commands` present, command not listed)
    /// with no stdin payload are stored; failures never are. Entries are
    /// tagged with the machine's read generation so a document written
    /// by an operation that started before `invalidate` is never served
    /// afterwards.
    read_cache: Mutex<HashMap<String, (u64, Instant, Value)>>,
    /// Per-machine read-cache generation, bumped by `invalidate`.
    read_gens: Mutex<HashMap<String, u64>>,
    /// Per-machine exec slots enforcing the concurrency bound (#538).
    exec_slots: Arc<Mutex<HashMap<String, Arc<ExecSlot>>>>,
    max_concurrent_execs: usize,
    /// Resolved plugin hosts per machine, cached for reuse (the TS
    /// manager's `pluginHosts` map).
    hosts: Mutex<HashMap<String, Arc<dyn PluginHost>>>,
}

impl PluginService {
    pub fn new(host_for: PluginHostResolver) -> Self {
        Self::with_options(host_for, None)
    }

    /// `max_concurrent_execs`: per-machine bound on concurrently
    /// executing plugin processes. Defaults to
    /// `HERDR_T3_PLUGIN_MAX_CONCURRENT` or 4.
    pub fn with_options(host_for: PluginHostResolver, max_concurrent_execs: Option<usize>) -> Self {
        let max = max_concurrent_execs.unwrap_or_else(plugin_max_concurrent_execs);
        Self {
            host_for,
            discovery: Mutex::new(HashMap::new()),
            capabilities: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            read_cache: Mutex::new(HashMap::new()),
            read_gens: Mutex::new(HashMap::new()),
            exec_slots: Arc::new(Mutex::new(HashMap::new())),
            max_concurrent_execs: max.max(1),
            hosts: Mutex::new(HashMap::new()),
        }
    }

    /// Drop cached discovery/capability for a machine (disconnect /
    /// refresh) — `invalidate` in plugins.ts. Running operations are
    /// left to settle; only *new* callers stop joining them.
    pub fn invalidate(&self, machine: &str) {
        self.discovery.lock().unwrap().remove(machine);
        let prefix = format!("{machine}\u{0}");
        self.capabilities
            .lock()
            .unwrap()
            .retain(|k, _| !k.starts_with(&prefix));
        self.read_cache
            .lock()
            .unwrap()
            .retain(|k, _| !k.starts_with(&format!("read\u{0}{machine}\u{0}")));
        // Bump the read generation: operations already in flight keep
        // their old tag, so their late writes stay invisible (#424).
        *self
            .read_gens
            .lock()
            .unwrap()
            .entry(machine.to_string())
            .or_insert(0) += 1;
        // Stop new callers from joining pre-invalidate in-flight work;
        // covers every coalesced key family: `list`, `cap`, `exec`.
        let mut inflight = self.inflight.lock().unwrap();
        inflight.retain(|k, _| {
            !(k == &format!("list\u{0}{machine}")
                || k.starts_with(&format!("cap\u{0}{machine}\u{0}"))
                || k.starts_with(&format!("exec\u{0}{machine}\u{0}")))
        });
    }

    /// Drop cached contract-read documents for a machine while keeping
    /// discovery/capability — a per-pane identity change (cwd/repo)
    /// makes earlier read documents stale, but the plugin metadata is
    /// still valid. Same generation and in-flight rules as
    /// [`PluginService::invalidate`], limited to the read family.
    pub fn invalidate_reads(&self, machine: &str) {
        self.read_cache
            .lock()
            .unwrap()
            .retain(|k, _| !k.starts_with(&format!("read\u{0}{machine}\u{0}")));
        *self
            .read_gens
            .lock()
            .unwrap()
            .entry(machine.to_string())
            .or_insert(0) += 1;
        // Only coalesced contract reads use the `exec` family; stop new
        // callers joining pre-invalidation work while it settles.
        let prefix = format!("exec\u{0}{machine}\u{0}");
        self.inflight
            .lock()
            .unwrap()
            .retain(|k, _| !k.starts_with(&prefix));
    }

    /// Drop the cached resolved host for a machine — the TS manager's
    /// `pluginHosts.delete(machine)` on disconnect, so a re-resolve
    /// picks up a changed endpoint.
    pub fn drop_host(&self, machine: &str) {
        self.hosts.lock().unwrap().remove(machine);
    }

    /// Single-flight per key (issue #424): identical concurrent
    /// requests share one in-flight operation. The entry is removed on
    /// settle — only truly simultaneous callers dedup.
    ///
    /// `wait` bounds how long a *joiner* may wait for the shared
    /// operation (#1102): `deadline`/`op.cancel` are the joining
    /// request's own, never the creator's — a waiter that expires
    /// returns [`WaitExit`] while the shared op continues for its
    /// creator and other waiters. `None` keeps the historical
    /// unbounded wait for callers outside the request lifecycle.
    fn coalesce<T, F>(
        &self,
        key: String,
        wait: Option<&StageCtx<'_>>,
        run: F,
    ) -> Result<T, WaitExit>
    where
        T: Clone + Send + Sync + 'static,
        F: FnOnce() -> T,
    {
        enum Role {
            Creator(Arc<Flight>),
            Waiter(Arc<Flight>),
        }
        let role = {
            let mut map = self.inflight.lock().unwrap();
            match map.get(&key) {
                Some(flight) => Role::Waiter(flight.clone()),
                None => {
                    let flight = Arc::new(Flight::default());
                    map.insert(key.clone(), flight.clone());
                    Role::Creator(flight)
                }
            }
        };
        match role {
            Role::Creator(flight) => {
                let value = run();
                {
                    let mut st = flight.state.lock().unwrap();
                    st.result = Some(Arc::new(value.clone()) as Arc<dyn std::any::Any + Send + Sync>);
                }
                flight.cv.notify_all();
                self.inflight.lock().unwrap().remove(&key);
                Ok(value)
            }
            Role::Waiter(flight) => {
                let mut st = flight.state.lock().unwrap();
                loop {
                    if let Some(result) = &st.result {
                        let arc = result.clone();
                        drop(st);
                        return Ok(arc
                            .downcast_ref::<T>()
                            .expect("plugin flight type mismatch")
                            .clone());
                    }
                    if let Some(wait) = wait {
                        if wait.cancelled() {
                            return Err(WaitExit::Cancelled);
                        }
                        match wait.remaining() {
                            None => return Err(WaitExit::Timeout),
                            Some(remaining) => {
                                // Poll in bounded slices so a cancel
                                // flag is observed promptly even when
                                // the deadline is far out.
                                let slice = remaining.min(Duration::from_millis(50));
                                let (guard, _) = flight.cv.wait_timeout(st, slice).unwrap();
                                st = guard;
                            }
                        }
                    } else {
                        st = flight.cv.wait(st).unwrap();
                    }
                }
            }
        }
    }

    /// Take one of the machine's exec slots (issue #538). A granted
    /// slot is released by dropping the guard; release hands the slot
    /// directly to the next waiter so `active` never exceeds the bound
    /// and a queued call's timeout budget transparently covers queue
    /// wait + exec.
    ///
    /// Returns [`SlotAcquire::Timeout`] when `deadline` passes while
    /// queued and [`SlotAcquire::Cancelled`] when `cancel` fires first
    /// (#1102) — both leave the queue without a slot.
    fn acquire_exec_slot(
        &self,
        machine: &str,
        deadline: Instant,
        cancel: Option<Arc<AtomicBool>>,
    ) -> SlotAcquire {
        if cancel
            .as_ref()
            .map(|c| c.load(Ordering::SeqCst))
            .unwrap_or(false)
        {
            return SlotAcquire::Cancelled;
        }
        let slot = {
            let mut slots = self.exec_slots.lock().unwrap();
            slots
                .entry(machine.to_string())
                .or_insert_with(|| {
                    Arc::new(ExecSlot {
                        state: Mutex::new(ExecSlotState {
                            active: 0,
                            queue: VecDeque::new(),
                            granted: HashSet::new(),
                        }),
                        cv: Condvar::new(),
                    })
                })
                .clone()
        };
        let id = EXEC_SLOT_IDS.fetch_add(1, Ordering::Relaxed);
        {
            let mut s = slot.state.lock().unwrap();
            if s.active < self.max_concurrent_execs {
                s.active += 1;
                drop(s);
                return SlotAcquire::Guard(ExecGuard {
                    slot,
                    service_slots: self.exec_slots.clone(),
                    machine: machine.to_string(),
                });
            }
            s.queue.push_back(id);
        }
        let mut s = slot.state.lock().unwrap();
        loop {
            // Granted? The slot was already counted in `active`.
            if s.granted.remove(&id) {
                drop(s);
                return SlotAcquire::Guard(ExecGuard {
                    slot,
                    service_slots: self.exec_slots.clone(),
                    machine: machine.to_string(),
                });
            }
            if !s.queue.contains(&id) {
                // Only our own timeout/cancel path removes a waiter;
                // defensive.
                return SlotAcquire::Timeout;
            }
            if cancel
                .as_ref()
                .map(|c| c.load(Ordering::SeqCst))
                .unwrap_or(false)
            {
                s.queue.retain(|q| *q != id);
                return SlotAcquire::Cancelled;
            }
            let now = Instant::now();
            if now >= deadline {
                s.queue.retain(|q| *q != id);
                return SlotAcquire::Timeout;
            }
            let remaining = deadline.saturating_duration_since(now);
            // Poll in bounded slices so a cancel flag is observed
            // promptly even when the deadline is far out (#1102).
            let slice = remaining.min(Duration::from_millis(50));
            let (guard, _) = slot.cv.wait_timeout(s, slice).unwrap();
            s = guard;
        }
    }

    /// Run one plugin exec under the per-machine concurrency bound
    /// (issue #538) against an absolute deadline with request-lifecycle
    /// wiring (#1102): `stage` names the pipeline
    /// stage for `[plugin-op]` logs, `ctx` carries the request's
    /// remaining aggregate budget — queue wait, cancel polling and the
    /// exec's own timeout all derive from it — plus the cancel flag
    /// handed to the host.
    fn exec_with_slot_until<F>(
        &self,
        machine: &str,
        deadline: Instant,
        ctx: Option<&StageCtx<'_>>,
        stage: &str,
        run: F,
    ) -> PluginExecOutcome
    where
        F: FnOnce(u64, Option<Arc<AtomicBool>>) -> PluginExecOutcome,
    {
        let started = Instant::now();
        let cancel = ctx.and_then(|c| c.cancel_flag());
        let acquired = self.acquire_exec_slot(machine, deadline, cancel.clone());
        let queue_ms = started.elapsed().as_millis() as u64;
        let _guard = match acquired {
            SlotAcquire::Guard(guard) => guard,
            SlotAcquire::Timeout => {
                op_log(
                    ctx,
                    &format!(
                        "stage={stage} machine={machine} queue_ms={queue_ms} outcome=timeout"
                    ),
                );
                return PluginExecOutcome {
                    code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: true,
                    cancelled: false,
                    error: None,
                };
            }
            SlotAcquire::Cancelled => {
                op_log(
                    ctx,
                    &format!(
                        "stage={stage} machine={machine} queue_ms={queue_ms} outcome=cancelled"
                    ),
                );
                return PluginExecOutcome {
                    code: None,
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: false,
                    cancelled: true,
                    error: None,
                };
            }
        };
        if ctx.map(|c| c.cancelled()).unwrap_or(false) {
            op_log(
                ctx,
                &format!(
                    "stage={stage} machine={machine} queue_ms={queue_ms} outcome=cancelled"
                ),
            );
            return PluginExecOutcome {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                cancelled: true,
                error: None,
            };
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            op_log(
                ctx,
                &format!(
                    "stage={stage} machine={machine} queue_ms={queue_ms} outcome=timeout"
                ),
            );
            return PluginExecOutcome {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: true,
                cancelled: false,
                error: None,
            };
        }
        // The host sees the cancel flag so a local spawn can kill its
        // process tree early; transports without abort support still
        // honor the (remaining) timeout bound.
        let outcome = run(remaining.as_millis() as u64, cancel);
        let exec_ms = started.elapsed().as_millis() as u64 - queue_ms;
        let terminal = if outcome.cancelled {
            "cancelled"
        } else if outcome.timed_out {
            "timeout"
        } else if outcome.code == Some(0) {
            "ok"
        } else {
            "error"
        };
        op_log(
            ctx,
            &format!(
                "stage={stage} machine={machine} queue_ms={queue_ms} exec_ms={exec_ms} outcome={terminal}"
            ),
        );
        outcome
    }

    /// `herdr plugin list --json` on the target host → installed
    /// plugins. Single-flight per machine.
    pub fn list_plugins(&self, machine: &str) -> Result<PluginListResult, HerdrError> {
        self.list_plugins_ctx(machine, None)
    }

    /// `plugin_list` under the request lifecycle (#1102): `ctx` bounds
    /// both the coalesced wait and — for the flight creator — the
    /// discovery exec at `min(DEFAULT_TIMEOUT, remaining)`. `None`
    /// keeps the historical unbounded-wait / fixed-budget behavior.
    fn list_plugins_ctx(
        &self,
        machine: &str,
        ctx: Option<&StageCtx<'_>>,
    ) -> Result<PluginListResult, HerdrError> {
        match self.coalesce(format!("list\u{0}{machine}"), ctx, || {
            self.list_plugins_inner(machine, ctx)
        }) {
            Ok(result) => result,
            Err(exit) => Err(wait_exit_error(exit, "plugin discovery")),
        }
    }

    /// `plugin_list` request entry point (#1102): the request's
    /// aggregate deadline (`DEFAULT_REQUEST_TIMEOUT_MS` — the frame
    /// carries no timeout field) bounds the whole op, with `op`
    /// supplying cancel + log identity.
    pub fn list_plugins_lifecycle(
        &self,
        machine: &str,
        op: Option<&PluginOp>,
    ) -> Result<PluginListResult, HerdrError> {
        let ctx = StageCtx::new(
            Instant::now() + Duration::from_millis(DEFAULT_REQUEST_TIMEOUT_MS),
            op,
        );
        op_log(
            Some(&ctx),
            &format!("begin machine={machine} stage=list"),
        );
        let started = Instant::now();
        let result = self.list_plugins_ctx(machine, Some(&ctx));
        let terminal = match &result {
            Ok(_) => "ok",
            Err(e) => e.code.as_str(),
        };
        op_log(
            Some(&ctx),
            &format!(
                "end machine={machine} stage=list total_ms={} result={terminal}",
                started.elapsed().as_millis()
            ),
        );
        result
    }

    fn list_plugins_inner(
        &self,
        machine: &str,
        ctx: Option<&StageCtx<'_>>,
    ) -> Result<PluginListResult, HerdrError> {
        {
            let cache = self.discovery.lock().unwrap();
            if let Some((at, result)) = cache.get(machine) {
                if at.elapsed() < DISCOVERY_TTL {
                    return Ok(result.clone());
                }
            }
        }
        let host = self.require_host(machine)?;
        let mut argv = host.herdr_argv();
        argv.extend(["plugin".to_string(), "list".to_string(), "--json".to_string()]);
        let mut env_set = Vec::new();
        if let Some(socket) = host.plugin_socket() {
            env_set.push(("HERDR_SOCKET_PATH".to_string(), socket.to_string()));
        }
        let Some(exec_deadline) = stage_exec_deadline(ctx, DEFAULT_TIMEOUT) else {
            return Err(herdr_error("plugin_timeout", "plugin discovery timed out"));
        };
        let outcome = self.exec_with_slot_until(
            machine,
            exec_deadline,
            ctx,
            "list",
            |timeout_ms, cancel| {
                host.exec(
                    &argv,
                    &PluginExecOptions {
                        timeout_ms,
                        env_remove: PLUGIN_ENV_SCRUB.iter().map(|s| s.to_string()).collect(),
                        env_set: env_set.clone(),
                        cancel,
                        ..Default::default()
                    },
                )
            },
        );
        let doc = outcome_to_json(&outcome, "herdr plugin list")?;
        // herdr CLI envelope: {id, result:{plugins:[InstalledPluginInfo]}}
        let plugins_raw = doc
            .get("result")
            .and_then(|r| r.get("plugins"))
            .and_then(Value::as_array);
        let Some(plugins_raw) = plugins_raw else {
            return Err(herdr_error(
                "plugin_bad_output",
                "herdr plugin list returned no plugins array",
            ));
        };
        let mut plugins = Vec::new();
        for entry in plugins_raw {
            if !is_record(entry) {
                continue;
            }
            let plugin_id = entry.get("plugin_id").and_then(Value::as_str);
            let plugin_root = entry.get("plugin_root").and_then(Value::as_str);
            let (Some(plugin_id), Some(plugin_root)) = (plugin_id, plugin_root) else {
                continue;
            };
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(plugin_id)
                .to_string();
            let version = entry
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let enabled = entry.get("enabled").and_then(Value::as_bool) != Some(false);
            let item = PluginListEntry {
                plugin_id: plugin_id.to_string(),
                name,
                version,
                enabled,
                plugin_root: plugin_root.to_string(),
                description: entry
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                // herdr >= 0.9.x reports these (issue #539); absent on
                // older hosts — forward only well-formed values.
                min_herdr_version: entry
                    .get("min_herdr_version")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                platforms: entry
                    .get("platforms")
                    .and_then(Value::as_array)
                    .filter(|p| !p.is_empty())
                    .and_then(|p| {
                        p.iter()
                            .map(|v| v.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                    }),
            };
            plugins.push(item);
        }
        let result = PluginListResult { plugins };
        // Probe failures are never cached (#339): a cold-start hiccup
        // must not poison the TTL window — only successes land here.
        self.discovery
            .lock()
            .unwrap()
            .insert(machine.to_string(), (Instant::now(), result.clone()));
        Ok(result)
    }

    /// Run one contract command: discovery → capability → argv exec.
    /// The plugin's own JSON document is returned verbatim on success.
    pub fn call(&self, machine: &str, request: &PluginCallRequest) -> Result<Value, HerdrError> {
        self.call_lifecycle(machine, request, None)
    }

    /// `plugin_call` under the request lifecycle (#1102): the request's
    /// `timeout_ms` is the **aggregate** deadline for the whole
    /// discovery → capability → exec chain (previously it bounded only
    /// the final exec, so a cold chain could run ~4× the caller's
    /// budget). `op` supplies the cancel flag and request-id log
    /// correlation; `None` keeps cancellation off but the aggregate
    /// deadline still applies.
    pub fn call_lifecycle(
        &self,
        machine: &str,
        request: &PluginCallRequest,
        op: Option<&PluginOp>,
    ) -> Result<Value, HerdrError> {
        let timeout_ms = request
            .timeout_ms
            .unwrap_or(DEFAULT_REQUEST_TIMEOUT_MS)
            .clamp(MIN_CALL_TIMEOUT_MS, MAX_TIMEOUT_MS);
        let ctx = StageCtx::new(Instant::now() + Duration::from_millis(timeout_ms), op);
        let started = Instant::now();
        op_log(
            Some(&ctx),
            &format!(
                "begin machine={machine} plugin={} command={}",
                request.plugin, request.command
            ),
        );
        let result = self.call_inner(machine, request, &ctx);
        let terminal = match &result {
            Ok(_) => "ok",
            Err(e) => e.code.as_str(),
        };
        op_log(
            Some(&ctx),
            &format!(
                "end machine={machine} plugin={} command={} total_ms={} result={terminal}",
                request.plugin,
                request.command,
                started.elapsed().as_millis()
            ),
        );
        result
    }

    fn call_inner(
        &self,
        machine: &str,
        request: &PluginCallRequest,
        ctx: &StageCtx<'_>,
    ) -> Result<Value, HerdrError> {
        // Read-cache generation captured at call start: an `invalidate`
        // mid-call bumps it, so this call's late cache write is tagged
        // stale and never served to post-invalidate callers.
        let read_gen = *self
            .read_gens
            .lock()
            .unwrap()
            .get(machine)
            .unwrap_or(&0);
        let list = self.list_plugins_ctx(machine, Some(ctx))?;
        ensure_active(ctx, "plugin call")?;
        let entry = list
            .plugins
            .iter()
            .find(|p| p.plugin_id == request.plugin);
        let Some(entry) = entry else {
            return Err(herdr_error(
                "plugin_not_installed",
                format!("plugin {} is not installed on this host", request.plugin),
            ));
        };
        if !entry.enabled {
            return Err(herdr_error(
                "plugin_disabled",
                format!("plugin {} is disabled", request.plugin),
            ));
        }
        let capability = self.capability_ctx(machine, &entry.plugin_root, &entry.version, Some(ctx))?;
        ensure_active(ctx, "plugin call")?;
        let cap_doc = capability.doc.clone();
        let commands = cap_doc.get("commands").and_then(Value::as_array);
        let contract = cap_doc.get("contract").and_then(Value::as_str);
        if contract.map(|c| c.is_empty()).unwrap_or(true) {
            return Err(herdr_error(
                "plugin_incompatible",
                format!("plugin {} capability has no contract field", request.plugin),
            ));
        }
        // `capability` is the meta-command the probe itself just
        // answered — upstream contracts do not have to list it (#539),
        // so the membership gate must not reject it.
        let command_allowed = request.command == "capability"
            || commands
                .map(|c| c.iter().any(|v| v.as_str() == Some(request.command.as_str())))
                .unwrap_or(false);
        if !command_allowed {
            return Err(herdr_error(
                "plugin_unsupported_command",
                format!(
                    "plugin {} does not provide command \"{}\"",
                    request.plugin, request.command
                ),
            ));
        }

        let host = self.require_host(machine)?;
        let argv = plugin_cli_argv(
            &entry.plugin_root,
            &request.command,
            request.args.as_deref().unwrap_or(&[]),
            &*host,
        );
        // The coalesce key keeps the *requested* budget so callers with
        // different declared timeouts never share an exec slot entry;
        // the actual exec deadline is the aggregate `ctx.deadline`.
        let request_timeout_ms = request
            .timeout_ms
            .unwrap_or(DEFAULT_TIMEOUT.as_millis() as u64)
            .clamp(MIN_CALL_TIMEOUT_MS, MAX_TIMEOUT_MS);

        // Single-flight at the spawn boundary (#424). The capability
        // document's `mutation_commands` is the contract's own
        // read/write declaration: absent = read (may coalesce); declared
        // mutation never coalesces; omitted field fails closed.
        let mutation_commands = cap_doc.get("mutation_commands").and_then(Value::as_array);
        let declared_mutation = mutation_commands
            .map(|m| m.iter().any(|v| v.as_str() == Some(request.command.as_str())))
            .unwrap_or(false);
        let contract_read = mutation_commands.is_some() && !declared_mutation;
        // A stdin payload is per-call input — never joins a shared exec.
        let may_coalesce = request.stdin.is_none() && contract_read;
        let args_key = serde_json::to_string(&request.args.clone().unwrap_or_default())
            .unwrap_or_default();
        let stdin_key = request.stdin.clone().unwrap_or_default();
        let key = format!(
            "exec\u{0}{machine}\u{0}{}\u{0}{}\u{0}{args_key}\u{0}{stdin_key}\u{0}{request_timeout_ms}",
            entry.plugin_root, request.command
        );
        // Read-command result cache (issue #424): within the TTL an
        // identical contract-read is served without a spawn. Only
        // coalescible reads qualify — declared mutations, stdin
        // payloads and plugins that omit `mutation_commands` always
        // exec, and failures are never stored.
        let read_key = may_coalesce.then(|| {
            format!(
                "read\u{0}{machine}\u{0}{}\u{0}{}\u{0}{args_key}",
                entry.plugin_root, request.command
            )
        });
        if let Some(key) = &read_key {
            let hit = {
                let cache = self.read_cache.lock().unwrap();
                cache.get(key).and_then(|(gen, at, doc)| {
                    (*gen == read_gen && at.elapsed() < READ_CACHE_TTL)
                        .then(|| doc.clone())
                })
            };
            if let Some(doc) = hit {
                return Ok(doc);
            }
        }
        let exec = || {
            self.exec_with_slot_until(machine, ctx.deadline, Some(ctx), "exec", |timeout_ms, cancel| {
                host.exec(
                    &argv,
                    &PluginExecOptions {
                        cwd: Some(entry.plugin_root.clone()),
                        timeout_ms,
                        env_remove: PLUGIN_ENV_SCRUB.iter().map(|s| s.to_string()).collect(),
                        stdin: request.stdin.clone(),
                        cancel,
                        ..Default::default()
                    },
                )
            })
        };
        let outcome = if may_coalesce {
            match self.coalesce(key, Some(ctx), exec) {
                Ok(outcome) => outcome,
                Err(exit) => match exit {
                    WaitExit::Timeout => PluginExecOutcome {
                        code: None,
                        stdout: String::new(),
                        stderr: String::new(),
                        timed_out: true,
                        cancelled: false,
                        error: None,
                    },
                    WaitExit::Cancelled => PluginExecOutcome {
                        code: None,
                        stdout: String::new(),
                        stderr: String::new(),
                        timed_out: false,
                        cancelled: true,
                        error: None,
                    },
                },
            }
        } else {
            exec()
        };
        // A completed mutation exec invalidates this plugin's cached
        // reads — post-mutation freshness is contractual, not TTL-bound
        // (#424). Purge on any outcome: a failed mutation may still have
        // applied side effects upstream.
        if declared_mutation {
            let prefix = format!("read\u{0}{machine}\u{0}{}\u{0}", entry.plugin_root);
            self.read_cache
                .lock()
                .unwrap()
                .retain(|k, _| !k.starts_with(&prefix));
        }
        let parsed = outcome_to_json(&outcome, &format!("{} {}", request.plugin, request.command))?;
        if !is_record(&parsed) {
            return Err(herdr_error(
                "plugin_bad_output",
                format!(
                    "{} {} returned a non-object document",
                    request.plugin, request.command
                ),
            ));
        }
        if let Some(key) = read_key {
            self.read_cache
                .lock()
                .unwrap()
                .insert(key, (read_gen, Instant::now(), parsed.clone()));
        }
        Ok(parsed)
    }

    /// `capability` document for one plugin_root, cached per
    /// host+root+version (#539). Keying by the discovered plugin
    /// `version` means an upstream plugin update can never be served a
    /// stale capability document inside the TTL window; superseded
    /// same-root entries are dropped on write. Concurrent misses
    /// single-flight (#538). Under a request ctx (#1102) each probe
    /// exec is bounded by `min(DEFAULT_TIMEOUT, remaining aggregate)`
    /// and the cold-start re-probe re-checks the budget and cancel
    /// flag — the retry can never extend the request past its
    /// deadline.
    fn capability_ctx(
        &self,
        machine: &str,
        plugin_root: &str,
        plugin_version: &str,
        ctx: Option<&StageCtx<'_>>,
    ) -> Result<Arc<CapabilityCacheEntry>, HerdrError> {
        let key = format!("cap\u{0}{machine}\u{0}{plugin_root}\u{0}{plugin_version}");
        match self.coalesce(key, ctx, || {
            self.capability_inner(machine, plugin_root, plugin_version, ctx)
        }) {
            Ok(result) => result,
            Err(exit) => Err(wait_exit_error(exit, "capability probe")),
        }
    }

    fn capability_inner(
        &self,
        machine: &str,
        plugin_root: &str,
        plugin_version: &str,
        ctx: Option<&StageCtx<'_>>,
    ) -> Result<Arc<CapabilityCacheEntry>, HerdrError> {
        let key = format!("{machine}\u{0}{plugin_root}\u{0}{plugin_version}");
        {
            let cache = self.capabilities.lock().unwrap();
            if let Some(cached) = cache.get(&key) {
                if cached.at.elapsed() < CAPABILITY_TTL {
                    return Ok(Arc::new(CapabilityCacheEntry {
                        at: cached.at,
                        doc: cached.doc.clone(),
                    }));
                }
            }
        }
        let host = self.require_host(machine)?;
        let argv = plugin_cli_argv(plugin_root, "capability", &[], &*host);
        let probe = || {
            let Some(exec_deadline) = stage_exec_deadline(ctx, DEFAULT_TIMEOUT) else {
                return Err(herdr_error(
                    "plugin_timeout",
                    "capability probe timed out",
                ));
            };
            let outcome = self.exec_with_slot_until(
                machine,
                exec_deadline,
                ctx,
                "capability",
                |timeout_ms, cancel| {
                    host.exec(
                        &argv,
                        &PluginExecOptions {
                            cwd: Some(plugin_root.to_string()),
                            timeout_ms,
                            env_remove: PLUGIN_ENV_SCRUB.iter().map(|s| s.to_string()).collect(),
                            cancel,
                            ..Default::default()
                        },
                    )
                },
            );
            outcome_to_json(&outcome, &format!("{plugin_root} capability"))
        };
        let mut doc = probe()?;
        if ctx.map(|c| c.cancelled()).unwrap_or(false) {
            return Err(herdr_error("plugin_cancelled", "capability probe was cancelled"));
        }
        if !capability_doc_has_contract(&doc) {
            // Cold-start guard (#339): the first `bun run` on a remote
            // can exit 0 with a document that lacks `contract` (observed
            // in the RC section-i leg on a cold bun cache). That
            // transient must neither be cached for the TTL nor fail the
            // call — re-probe once; the warmed runtime answers the real
            // document.
            doc = probe()?;
        }
        let has_contract = capability_doc_has_contract(&doc);
        let entry = Arc::new(CapabilityCacheEntry {
            at: Instant::now(),
            doc: if is_record(&doc) { doc } else { json!({}) },
        });
        if has_contract {
            // Drop superseded entries for the same host+root (older
            // plugin versions) so version churn cannot grow the cache
            // unboundedly — and only contract-carrying documents are
            // cached at all (#339).
            let root_prefix = format!("{machine}\u{0}{plugin_root}\u{0}");
            let mut cache = self.capabilities.lock().unwrap();
            cache.retain(|k, _| k == &key || !k.starts_with(&root_prefix));
            cache.insert(key, CapabilityCacheEntry {
                at: entry.at,
                doc: entry.doc.clone(),
            });
        }
        // A contract-less document is returned but never cached: it is
        // either a genuinely incompatible plugin (the caller's gate
        // reports `plugin_incompatible`) or a still-cold remote — either
        // way the next call re-probes instead of replaying a poisoned
        // TTL window.
        Ok(entry)
    }

    fn require_host(&self, machine: &str) -> Result<Arc<dyn PluginHost>, HerdrError> {
        if let Some(host) = self.hosts.lock().unwrap().get(machine) {
            return Ok(host.clone());
        }
        let host = (self.host_for)(machine);
        let Some(host) = host else {
            return Err(herdr_error(
                "machine_unavailable",
                format!("machine {machine} has no plugin host"),
            ));
        };
        self.hosts
            .lock()
            .unwrap()
            .insert(machine.to_string(), host.clone());
        Ok(host)
    }
}

/// `HERDR_T3_PLUGIN_MAX_CONCURRENT` → bound, default 4 —
/// `pluginMaxConcurrentExecs` in plugins.ts.
fn plugin_max_concurrent_execs() -> usize {
    std::env::var("HERDR_T3_PLUGIN_MAX_CONCURRENT")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_MAX_CONCURRENT_EXECS)
}

/// Contract CLI argv (issue #1061): `<plugin_root>/bin/<name>
/// <command> [args] [--socket|--session]` — every published plugin is a
/// native binary under `bin/` named after its plugin directory
/// (hoxay-plugins ADR-0035/0037). Installs predating that layout still
/// ship `src/cli.ts`; local hosts fall back to `bun run src/cli.ts`
/// when the binary is absent (#1082, mirroring `pluginCliArgv` in
/// server/plugins/host.ts). On Windows managed installs the `[[build]]`
/// step has already copied `bin/<name>.exe` onto `bin/<name>`; linked
/// checkouts need that copy done manually (ADR-0037 §2).
fn plugin_cli_argv(
    plugin_root: &str,
    command: &str,
    args: &[String],
    host: &dyn PluginHost,
) -> Vec<String> {
    // `plugin_root` may carry either separator (remote Windows host
    // reached from a POSIX client, or vice versa) — split on both.
    let name = plugin_root
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or("cli");
    // Forward slashes on purpose: `plugin_root` may be a remote POSIX
    // path executed through ssh from any client OS — `\` would be shell
    // escapes — and Windows CreateProcess accepts `/` separators.
    let root = plugin_root.trim_end_matches(['/', '\\']);
    let binary = format!("{root}/bin/{name}");
    let target = plugin_target_args(host);
    // Legacy install fallback (#1082): installs predating the
    // native-binary layout still ship `src/cli.ts`, executed with bun
    // from the plugin root — the same fallback `pluginCliArgv` in
    // server/plugins/host.ts applies on the Electron side. Local
    // hosts only: a remote root's filesystem is not visible here.
    if host.plugin_local()
        && !std::path::Path::new(&binary).exists()
        && std::path::Path::new(&format!("{root}/src/cli.ts")).exists()
    {
        let mut argv = vec![
            "bun".to_string(),
            "run".to_string(),
            "src/cli.ts".to_string(),
            command.to_string(),
        ];
        argv.extend(args.iter().cloned());
        argv.extend(target);
        return argv;
    }
    let mut argv = vec![binary, command.to_string()];
    argv.extend(args.iter().cloned());
    argv.extend(target);
    argv
}

/// Session/socket targeting argv for plugin CLIs (#289): an explicit
/// `--socket` (the bridge's own resolved socket) beats `--session` and
/// every env/default fallback upstream; `--session` remains the SSH
/// mechanism where only the session name is known.
fn plugin_target_args(host: &dyn PluginHost) -> Vec<String> {
    if let Some(socket) = host.plugin_socket() {
        return vec!["--socket".to_string(), socket.to_string()];
    }
    if let Some(session) = host.plugin_session() {
        return vec!["--session".to_string(), session.to_string()];
    }
    Vec::new()
}
