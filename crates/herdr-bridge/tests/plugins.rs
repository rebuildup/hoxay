//! `plugins.rs` contract tests (issue #619): the ADR-0011 plugin
//! boundary — discovery parsing + TTL cache, failure non-caching,
//! capability gating, contract error classification with bounded
//! `fields`, single-flight coalescing, the per-machine exec semaphore,
//! host unavailability and the version-skew helpers — mirroring
//! `server/plugins/host.test.ts`.

use herdr_bridge::plugins::{
    compare_versions, plugin_herdr_skew, plugin_child_env, LocalPluginHost, PluginCallRequest,
    PluginExecOptions, PluginExecOutcome, PluginHost, PluginOp, PluginService, OUTPUT_CAP,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/* ------------------------------ fake host ------------------------------- */

/// Scripted `PluginHost`: each exec is recorded and answered by a
/// responder closure keyed on the argv.
/// Scripted exec responder — argv → outcome.
type ExecResponder = Box<dyn Fn(&[String]) -> PluginExecOutcome + Send + Sync>;

struct FakeHost {
    execs: Mutex<Vec<(Vec<String>, PluginExecOptions)>>,
    responder: ExecResponder,
    local: bool,
}

impl FakeHost {
    fn new(responder: impl Fn(&[String]) -> PluginExecOutcome + Send + Sync + 'static) -> Self {
        Self {
            execs: Mutex::new(Vec::new()),
            responder: Box::new(responder),
            local: false,
        }
    }

    /// Mark the host as executing plugin argv on the local filesystem,
    /// enabling the legacy `src/cli.ts` fallback probe (#1082).
    fn local(mut self) -> Self {
        self.local = true;
        self
    }

    fn exec_count(&self) -> usize {
        self.execs.lock().unwrap().len()
    }

    fn last_argv(&self) -> Vec<String> {
        self.execs.lock().unwrap().last().unwrap().0.clone()
    }
}

impl PluginHost for FakeHost {
    fn plugin_local(&self) -> bool {
        self.local
    }

    fn exec(&self, argv: &[String], options: &PluginExecOptions) -> PluginExecOutcome {
        self.execs
            .lock()
            .unwrap()
            .push((argv.to_vec(), options.clone()));
        (self.responder)(argv)
    }
}

fn ok(doc: Value) -> PluginExecOutcome {
    PluginExecOutcome {
        code: Some(0),
        stdout: serde_json::to_string(&doc).unwrap(),
        stderr: String::new(),
        timed_out: false,
        cancelled: false,
        error: None,
    }
}

fn fail(code: i32, stderr: &str) -> PluginExecOutcome {
    PluginExecOutcome {
        code: Some(code),
        stdout: String::new(),
        stderr: stderr.to_string(),
        timed_out: false,
        cancelled: false,
        error: None,
    }
}

fn timeout() -> PluginExecOutcome {
    PluginExecOutcome {
        code: None,
        stdout: String::new(),
        stderr: String::new(),
        timed_out: true,
        cancelled: false,
        error: None,
    }
}

/// Responder covering discovery (`herdr plugin list --json`), the
/// capability probe and one contract command `status`.
fn standard_responder(argv: &[String]) -> PluginExecOutcome {
    if argv.windows(3).any(|w| w == ["plugin", "list", "--json"]) {
        return ok(json!({
            "id": "r1",
            "result": {
                "plugins": [{
                    "plugin_id": "demo",
                    "name": "Demo",
                    "version": "1.2.3",
                    "enabled": true,
                    "plugin_root": "/plugins/demo",
                    "description": "demo plugin",
                    "min_herdr_version": "0.7.0",
                    "platforms": ["macos", "windows"]
                }]
            }
        }));
    }
    if argv.iter().any(|a| a == "capability") {
        return ok(json!({
            "contract": "demo/v1",
            "commands": ["status", "run"],
            "mutation_commands": ["run"]
        }));
    }
    if argv.iter().any(|a| a == "status") {
        return ok(json!({ "ok": true, "value": 42 }));
    }
    fail(2, "unknown command")
}

fn service_with(host: Arc<FakeHost>) -> PluginService {
    let host2 = host.clone();
    PluginService::new(Arc::new(move |_machine| {
        let _ = &host2;
        Some(host.clone() as Arc<dyn PluginHost>)
    }))
}

fn call_req(command: &str) -> PluginCallRequest {
    PluginCallRequest {
        plugin: "demo".into(),
        command: command.into(),
        args: None,
        stdin: None,
        timeout_ms: None,
    }
}

/* --------------------------------- tests -------------------------------- */

#[test]
fn list_plugins_parses_entries_and_caches_within_ttl() {
    let host = Arc::new(FakeHost::new(standard_responder));
    let service = service_with(host.clone());

    let list = service.list_plugins("box").expect("list ok");
    assert_eq!(list.plugins.len(), 1);
    let entry = &list.plugins[0];
    assert_eq!(entry.plugin_id, "demo");
    assert_eq!(entry.name, "Demo");
    assert_eq!(entry.version, "1.2.3");
    assert!(entry.enabled);
    assert_eq!(entry.plugin_root, "/plugins/demo");
    assert_eq!(entry.description.as_deref(), Some("demo plugin"));
    assert_eq!(entry.min_herdr_version.as_deref(), Some("0.7.0"));
    assert_eq!(
        entry.platforms.as_deref(),
        Some(&["macos".to_string(), "windows".to_string()][..])
    );

    // Discovery argv is `herdr plugin list --json` on the host.
    let argv = host.last_argv();
    assert_eq!(argv, vec!["herdr", "plugin", "list", "--json"]);

    // Second call inside the TTL is served from cache — no new exec.
    let before = host.exec_count();
    let list2 = service.list_plugins("box").expect("cached list ok");
    assert_eq!(list2, list);
    assert_eq!(host.exec_count(), before);
}

#[test]
fn list_plugins_failures_are_never_cached() {
    // First discovery fails; the responder then recovers — the second
    // call must re-exec rather than serve a poisoned cache (#339).
    let calls = Arc::new(AtomicUsize::new(0));
    let calls2 = calls.clone();
    let host = Arc::new(FakeHost::new(move |argv| {
        if argv.windows(3).any(|w| w == ["plugin", "list", "--json"])
            && calls2.fetch_add(1, Ordering::SeqCst) == 0 {
                return fail(1, "herdr exploded");
            }
        standard_responder(argv)
    }));
    let service = service_with(host.clone());

    let err = service.list_plugins("box").unwrap_err();
    assert_eq!(err.code, "plugin_error");

    let list = service.list_plugins("box").expect("recovered list ok");
    assert_eq!(list.plugins.len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn call_returns_plugin_document_and_gates_commands() {
    let host = Arc::new(FakeHost::new(standard_responder));
    let service = service_with(host.clone());

    // Contract command → the plugin's own JSON document verbatim.
    let doc = service.call("box", &call_req("status")).expect("call ok");
    assert_eq!(doc, json!({ "ok": true, "value": 42 }));

    // Exec argv: `<root>/bin/<name> <command>` with cwd=root (#1061).
    let execs = host.execs.lock().unwrap();
    let last = execs.last().unwrap();
    assert_eq!(last.0, vec!["/plugins/demo/bin/demo", "status"]);
    assert_eq!(last.1.cwd.as_deref(), Some("/plugins/demo"));
    drop(execs);

    // A command the capability document does not list is refused
    // before any exec happens.
    let before = host.exec_count();
    let err = service.call("box", &call_req("explode")).unwrap_err();
    assert_eq!(err.code, "plugin_unsupported_command");
    assert_eq!(host.exec_count(), before);

    // `capability` itself is always allowed (the probe just answered).
    service.call("box", &call_req("capability")).expect("capability ok");
}

/// Responder for a plugin root on the local filesystem: discovery,
/// capability probe and `status`, with `plugin_root` pointed at `root`.
fn legacy_root_responder(
    root: &str,
) -> impl Fn(&[String]) -> PluginExecOutcome + Send + Sync + 'static {
    let root = root.to_string();
    move |argv| {
        if argv.windows(3).any(|w| w == ["plugin", "list", "--json"]) {
            return ok(json!({
                "id": "r1",
                "result": {
                    "plugins": [{
                        "plugin_id": "demo",
                        "name": "Demo",
                        "version": "1.2.3",
                        "enabled": true,
                        "plugin_root": root,
                        "description": "demo plugin",
                        "min_herdr_version": "0.7.0",
                        "platforms": ["macos", "windows"]
                    }]
                }
            }));
        }
        standard_responder(argv)
    }
}

#[test]
fn call_falls_back_to_src_cli_ts_only_for_local_legacy_installs() {
    // #1082: a pre-#1061 plugin root ships `src/cli.ts` and no `bin/`
    // binary. A local host must run it through `bun run`; a remote
    // host cannot see the local fs and keeps the contract argv.
    let dir = std::env::temp_dir().join(format!(
        "hoxay-plugin-legacy-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/cli.ts"), "// legacy entry\n").unwrap();
    let root = dir.to_string_lossy().replace('\\', "/");
    let name = root.rsplit('/').next().unwrap().to_string();

    // Local host → `bun run src/cli.ts` fallback.
    let local_host = Arc::new(FakeHost::new(legacy_root_responder(&root)).local());
    let service = service_with(local_host.clone());
    service.call("box", &call_req("status")).expect("call ok");
    assert_eq!(
        local_host.last_argv(),
        vec!["bun", "run", "src/cli.ts", "status"]
    );
    {
        let execs = local_host.execs.lock().unwrap();
        assert_eq!(execs.last().unwrap().1.cwd.as_deref(), Some(root.as_str()));
    }

    // Remote host → contract binary argv, no local fs probe.
    let remote_host = Arc::new(FakeHost::new(legacy_root_responder(&root)));
    let service = service_with(remote_host.clone());
    service.call("box", &call_req("status")).expect("call ok");
    assert_eq!(
        remote_host.last_argv(),
        vec![format!("{root}/bin/{name}"), "status".to_string()]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn call_maps_not_installed_disabled_and_contract_errors() {
    let host = Arc::new(FakeHost::new(standard_responder));
    let service = service_with(host.clone());

    // Unknown plugin id → plugin_not_installed.
    let mut req = call_req("status");
    req.plugin = "ghost".into();
    let err = service.call("box", &req).unwrap_err();
    assert_eq!(err.code, "plugin_not_installed");

    // Contract error on stderr with exit 1 → the plugin's own
    // code/kind classification survives, allowlisted fields bounded.
    let host_err = Arc::new(FakeHost::new(|argv| {
        if argv.iter().any(|a| a == "capability") {
            return ok(json!({
                "contract": "demo/v1",
                "commands": ["status"],
                "mutation_commands": []
            }));
        }
        if argv.windows(3).any(|w| w == ["plugin", "list", "--json"]) {
            return ok(json!({
                "result": { "plugins": [{
                    "plugin_id": "demo", "plugin_root": "/plugins/demo",
                    "enabled": true, "version": "1.0.0"
                }]}
            }));
        }
        fail(
            1,
            r#"{"contract":"demo/v1","ok":false,"error":{"kind":"not_found","code":"generic","message":"no such key","key":"missing-key","secret":"must-not-cross"}}"#,
        )
    }));
    let service_err = service_with(host_err);
    let err = service_err.call("box", &call_req("status")).unwrap_err();
    // `kind` wins over the generic `code` (ADR-0011 §4).
    assert_eq!(err.code, "not_found");
    assert_eq!(err.message, "no such key");
    let fields = err.fields.expect("bounded fields present");
    assert_eq!(fields.get("key").unwrap(), "missing-key");
    // Non-allowlisted keys never cross the boundary.
    assert!(fields.get("secret").is_none());
    assert!(fields.get("message").is_none());
}

#[test]
fn disabled_plugin_is_refused_before_capability() {
    let host = Arc::new(FakeHost::new(|argv| {
        if argv.windows(3).any(|w| w == ["plugin", "list", "--json"]) {
            return ok(json!({
                "result": { "plugins": [{
                    "plugin_id": "demo", "plugin_root": "/plugins/demo",
                    "enabled": false, "version": "1.0.0"
                }]}
            }));
        }
        standard_responder(argv)
    }));
    let service = service_with(host.clone());
    let err = service.call("box", &call_req("status")).unwrap_err();
    assert_eq!(err.code, "plugin_disabled");
    // Only the discovery exec ran — no capability/command exec.
    assert_eq!(host.exec_count(), 1);
}

#[test]
fn capability_cold_start_contractless_document_is_reprobed_then_cached() {
    // Issue #339 / RC section-i: the first remote `bun run` on a cold
    // bun cache exited 0 with a document lacking `contract`; the
    // contract-less result was cached ~60s and every plugin_call in
    // the window failed plugin_incompatible. The probe retries once
    // in-flight and caches only the real document.
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts2 = attempts.clone();
    let host = Arc::new(FakeHost::new(move |argv| {
        if argv.windows(3).any(|w| w == ["plugin", "list", "--json"]) {
            return ok(json!({
                "result": { "plugins": [{
                    "plugin_id": "demo", "version": "1.0.0",
                    "enabled": true, "plugin_root": "/plugins/demo"
                }]}
            }));
        }
        if argv.iter().any(|a| a == "capability") {
            if attempts2.fetch_add(1, Ordering::SeqCst) == 0 {
                // Cold-start noise: exit 0, valid JSON, no contract.
                return ok(json!({ "commands": ["status"] }));
            }
            return ok(json!({
                "contract": "demo/v1",
                "commands": ["status"],
                "mutation_commands": []
            }));
        }
        if argv.iter().any(|a| a == "status") {
            return ok(json!({ "ok": true }));
        }
        fail(2, "unknown command")
    }));
    let service = service_with(host.clone());

    let doc = service.call("box", &call_req("status")).expect("call ok");
    assert_eq!(doc, json!({ "ok": true }));
    // Initial probe + one cold-start retry; the real document is now
    // cached, so the next call does not re-probe.
    let capability_execs = || {
        host.execs
            .lock()
            .unwrap()
            .iter()
            .filter(|(argv, _)| argv.iter().any(|a| a == "capability"))
            .count()
    };
    assert_eq!(capability_execs(), 2);
    service.call("box", &call_req("status")).expect("cached call ok");
    assert_eq!(capability_execs(), 2);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[test]
fn capability_persistently_contractless_document_is_never_cached() {
    // A genuinely incompatible plugin (or a still-cold remote) keeps
    // answering without `contract`: the call still fails
    // plugin_incompatible, but the suspect document must NOT occupy the
    // 60s capability TTL — the next call re-probes.
    let healed = Arc::new(AtomicUsize::new(0));
    let healed2 = healed.clone();
    let host = Arc::new(FakeHost::new(move |argv| {
        if argv.windows(3).any(|w| w == ["plugin", "list", "--json"]) {
            return ok(json!({
                "result": { "plugins": [{
                    "plugin_id": "demo", "version": "1.0.0",
                    "enabled": true, "plugin_root": "/plugins/demo"
                }]}
            }));
        }
        if argv.iter().any(|a| a == "capability") {
            return if healed2.load(Ordering::SeqCst) == 0 {
                ok(json!({ "commands": ["status"] }))
            } else {
                ok(json!({
                    "contract": "demo/v1",
                    "commands": ["status"],
                    "mutation_commands": []
                }))
            };
        }
        if argv.iter().any(|a| a == "status") {
            return ok(json!({ "ok": true }));
        }
        fail(2, "unknown command")
    }));
    let service = service_with(host.clone());

    let err = service.call("box", &call_req("status")).unwrap_err();
    assert_eq!(err.code, "plugin_incompatible");
    let capability_execs = || {
        host.execs
            .lock()
            .unwrap()
            .iter()
            .filter(|(argv, _)| argv.iter().any(|a| a == "capability"))
            .count()
    };
    // Initial probe + one cold-start retry, both contract-less.
    assert_eq!(capability_execs(), 2);
    healed.store(1, Ordering::SeqCst);
    let doc = service.call("box", &call_req("status")).expect("healed call ok");
    assert_eq!(doc, json!({ "ok": true }));
    // The poisoned document did not sit in the TTL window: the healed
    // probe ran again (exec 3) instead of replaying the cache.
    assert_eq!(capability_execs(), 3);
}

#[test]
fn machine_without_host_is_machine_unavailable() {
    let service = PluginService::new(Arc::new(|_| None));
    let err = service.list_plugins("ghost").unwrap_err();
    assert_eq!(err.code, "machine_unavailable");
    let err = service.call("ghost", &call_req("status")).unwrap_err();
    assert_eq!(err.code, "machine_unavailable");
}

#[test]
fn exec_timeout_and_spawn_failure_classify() {
    // Discovery exec timing out → plugin_timeout.
    let host = Arc::new(FakeHost::new(|_| timeout()));
    let service = service_with(host);
    let err = service.list_plugins("box").unwrap_err();
    assert_eq!(err.code, "plugin_timeout");

    // Spawn failure (code None, error text) → plugin_exec_failed.
    let host2 = Arc::new(FakeHost::new(|_| PluginExecOutcome {
        code: None,
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
        cancelled: false,
        error: Some("spawn herdr ENOENT".into()),
    }));
    let service2 = service_with(host2);
    let err = service2.list_plugins("box").unwrap_err();
    assert_eq!(err.code, "plugin_exec_failed");
    assert!(err.message.contains("spawn herdr ENOENT"));
}

#[test]
fn non_json_stdout_is_plugin_bad_output() {
    let host = Arc::new(FakeHost::new(|_| PluginExecOutcome {
        code: Some(0),
        stdout: "this is not json".into(),
        stderr: String::new(),
        timed_out: false,
        cancelled: false,
        error: None,
    }));
    let service = service_with(host);
    let err = service.list_plugins("box").unwrap_err();
    assert_eq!(err.code, "plugin_bad_output");
}

#[test]
fn single_flight_coalesces_concurrent_identical_calls() {
    // A slow discovery: two concurrent list_plugins on the same machine
    // share one exec (#424).
    let execs = Arc::new(AtomicUsize::new(0));
    let execs2 = execs.clone();
    let host = Arc::new(FakeHost::new(move |argv| {
        if argv.windows(3).any(|w| w == ["plugin", "list", "--json"]) {
            execs2.fetch_add(1, Ordering::SeqCst);
            // Long enough that every spawned caller is inside the
            // coalesce wait before the flight settles.
            std::thread::sleep(Duration::from_millis(400));
            return ok(json!({ "result": { "plugins": [] } }));
        }
        standard_responder(argv)
    }));
    let service = Arc::new(service_with(host));

    let mut handles = Vec::new();
    for _ in 0..6 {
        let service = service.clone();
        handles.push(std::thread::spawn(move || {
            service.list_plugins("box").unwrap().plugins.len()
        }));
    }
    for h in handles {
        assert_eq!(h.join().unwrap(), 0);
    }
    assert_eq!(execs.load(Ordering::SeqCst), 1);
}

#[test]
fn exec_semaphore_bounds_concurrent_plugin_execs() {
    // max_concurrent=1: concurrent contract execs queue on the
    // per-machine slot — observed in-flight execs never exceed 1
    // (issue #538). `run` is a declared mutation command so calls never
    // coalesce; discovery/capability are cached after the first call.
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_seen = Arc::new(AtomicUsize::new(0));
    let in_flight2 = in_flight.clone();
    let max_seen2 = max_seen.clone();
    let host = Arc::new(FakeHost::new(move |argv| {
        // `<root>/bin/<name> capability` also has "run" nowhere — the
        // capability probe must be matched before the contract command.
        if argv.iter().any(|a| a == "capability") {
            return standard_responder(argv);
        }
        if argv.iter().any(|a| a == "run") {
            let now = in_flight2.fetch_add(1, Ordering::SeqCst) + 1;
            max_seen2.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(120));
            in_flight2.fetch_sub(1, Ordering::SeqCst);
            return ok(json!({ "ok": true }));
        }
        standard_responder(argv)
    }));
    let host2 = host.clone();
    let service = Arc::new(PluginService::with_options(
        Arc::new(move |_| Some(host2.clone() as Arc<dyn PluginHost>)),
        Some(1),
    ));

    let mut handles = Vec::new();
    for i in 0..3 {
        let service = service.clone();
        handles.push(std::thread::spawn(move || {
            let mut req = call_req("run");
            // stdin payloads are per-call input — never coalesced.
            req.stdin = Some(format!("payload-{i}"));
            service.call("box", &req).unwrap()
        }));
    }
    for h in handles {
        assert_eq!(h.join().unwrap(), json!({ "ok": true }));
    }
    assert_eq!(max_seen.load(Ordering::SeqCst), 1);
}

#[test]
fn plugin_child_env_removes_and_sets() {
    // No scrub requested → None (inherit untouched).
    assert!(plugin_child_env(&[], &[]).is_none());

    std::env::set_var("HERDR_BRIDGE_TEST_KEEP", "1");
    std::env::set_var("HERDR_BRIDGE_TEST_DROP", "x");
    let env = plugin_child_env(
        &["HERDR_BRIDGE_TEST_DROP".to_string()],
        &[("HERDR_BRIDGE_TEST_SET".to_string(), "y".to_string())],
    )
    .expect("env built");
    let map: std::collections::HashMap<_, _> = env
        .iter()
        .map(|(k, v)| (k.to_string_lossy().to_string(), v.to_string_lossy().to_string()))
        .collect();
    assert!(map.contains_key("HERDR_BRIDGE_TEST_KEEP"));
    assert!(!map.contains_key("HERDR_BRIDGE_TEST_DROP"));
    assert_eq!(map.get("HERDR_BRIDGE_TEST_SET").map(String::as_str), Some("y"));
    std::env::remove_var("HERDR_BRIDGE_TEST_KEEP");
    std::env::remove_var("HERDR_BRIDGE_TEST_DROP");
}

/* ------------- read-command cache (issue #424) -------------------------- */

/// Count contract-command execs (`<plugin_root>/bin/<name> <cmd>`),
/// excluding the capability probe and discovery.
fn command_execs(host: &FakeHost, command: &str) -> usize {
    host.execs
        .lock()
        .unwrap()
        .iter()
        .filter(|(argv, _)| {
            argv.get(1).map(String::as_str) == Some(command)
        })
        .count()
}

#[test]
fn read_command_is_cached_within_ttl() {
    // `status` is a contract read (`mutation_commands: ["run"]`): a
    // repeated identical call inside the TTL is served without a spawn.
    let host = Arc::new(FakeHost::new(standard_responder));
    let service = service_with(host.clone());

    let doc = service.call("box", &call_req("status")).expect("call ok");
    assert_eq!(doc, json!({ "ok": true, "value": 42 }));
    assert_eq!(command_execs(&host, "status"), 1);

    let doc2 = service.call("box", &call_req("status")).expect("cached call ok");
    assert_eq!(doc2, doc);
    assert_eq!(command_execs(&host, "status"), 1);
}

#[test]
fn mutation_exec_purges_cached_reads_for_that_plugin() {
    // Freshness after mutation is contractual: a completed `run`
    // (declared mutation) drops the plugin's cached `status` document.
    let host = Arc::new(FakeHost::new(|argv| {
        if argv.iter().any(|a| a == "capability") {
            return ok(json!({
                "contract": "demo/v1",
                "commands": ["status", "run"],
                "mutation_commands": ["run"]
            }));
        }
        if argv.iter().any(|a| a == "status") {
            return ok(json!({ "ok": true }));
        }
        if argv.get(1).map(String::as_str) == Some("run") {
            return ok(json!({ "ran": true }));
        }
        standard_responder(argv)
    }));
    let service = service_with(host.clone());

    service.call("box", &call_req("status")).expect("status ok");
    assert_eq!(command_execs(&host, "status"), 1);
    // Second read is a cache hit.
    service.call("box", &call_req("status")).expect("cached status ok");
    assert_eq!(command_execs(&host, "status"), 1);

    service.call("box", &call_req("run")).expect("mutation ok");
    // The mutation purged the read cache — the next read re-execs.
    service.call("box", &call_req("status")).expect("fresh status ok");
    assert_eq!(command_execs(&host, "status"), 2);
}

#[test]
fn stdin_and_missing_mutation_commands_never_cache_reads() {
    // A stdin payload is per-call input — never cached. And a plugin
    // whose capability doc omits `mutation_commands` fails closed:
    // reads exec every time.
    let host = Arc::new(FakeHost::new(|argv| {
        if argv.iter().any(|a| a == "capability") {
            return ok(json!({
                "contract": "demo/v1",
                "commands": ["status"]
                // no mutation_commands field
            }));
        }
        if argv.iter().any(|a| a == "status") {
            return ok(json!({ "ok": true }));
        }
        standard_responder(argv)
    }));
    let service = service_with(host.clone());

    let mut req = call_req("status");
    req.stdin = Some("payload".into());
    service.call("box", &req).expect("stdin call ok");
    service.call("box", &req).expect("stdin call ok");
    assert_eq!(command_execs(&host, "status"), 2);

    // No `mutation_commands` in the contract → fail closed, no cache.
    let mut req2 = call_req("status");
    req2.stdin = None;
    service.call("box", &req2).expect("read ok");
    service.call("box", &req2).expect("read ok");
    assert_eq!(command_execs(&host, "status"), 4);
}

#[test]
fn read_cache_failures_are_never_stored() {
    // A failed read must re-exec on the next call — only successful
    // documents occupy the TTL window (same rule as #339).
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts2 = attempts.clone();
    let host = Arc::new(FakeHost::new(move |argv| {
        if argv.iter().any(|a| a == "capability") {
            return ok(json!({
                "contract": "demo/v1",
                "commands": ["status"],
                "mutation_commands": []
            }));
        }
        if argv.iter().any(|a| a == "status") {
            if attempts2.fetch_add(1, Ordering::SeqCst) == 0 {
                return fail(1, "{\"ok\":false,\"error\":{\"kind\":\"boom\"}}");
            }
            return ok(json!({ "ok": true }));
        }
        standard_responder(argv)
    }));
    let service = service_with(host.clone());

    let err = service.call("box", &call_req("status")).unwrap_err();
    assert_eq!(err.code, "boom");
    let doc = service.call("box", &call_req("status")).expect("recovered call ok");
    assert_eq!(doc, json!({ "ok": true }));
    assert_eq!(command_execs(&host, "status"), 2);
    // ...and the success IS now cached.
    service.call("box", &call_req("status")).expect("cached call ok");
    assert_eq!(command_execs(&host, "status"), 2);
}

#[test]
fn invalidate_drops_cached_reads_for_the_machine() {
    let host = Arc::new(FakeHost::new(standard_responder));
    let service = service_with(host.clone());

    service.call("box", &call_req("status")).expect("status ok");
    service.call("box", &call_req("status")).expect("cached status ok");
    assert_eq!(command_execs(&host, "status"), 1);

    service.invalidate("box");
    service.call("box", &call_req("status")).expect("post-invalidate ok");
    assert_eq!(command_execs(&host, "status"), 2);
}

#[test]
fn invalidate_reads_drops_read_cache_but_keeps_discovery_and_capability() {
    let host = Arc::new(FakeHost::new(standard_responder));
    let service = service_with(host.clone());

    service.call("box", &call_req("status")).expect("status ok");
    service.call("box", &call_req("status")).expect("cached status ok");
    assert_eq!(command_execs(&host, "status"), 1);
    let execs_before = host.exec_count();

    service.invalidate_reads("box");
    service.call("box", &call_req("status")).expect("post-invalidate ok");
    assert_eq!(command_execs(&host, "status"), 2);
    // Discovery and capability stayed cached — the only new exec is the
    // contract read itself.
    assert_eq!(host.exec_count(), execs_before + 1);
}

#[test]
fn compare_versions_and_skew_match_ts_semantics() {
    assert_eq!(compare_versions("1.2.3", "1.2.3"), Some(0));
    assert_eq!(compare_versions("1.10", "1.9"), Some(1));
    assert_eq!(compare_versions("v0.8.0", "0.8"), Some(0));
    assert_eq!(compare_versions("0.7.9", "0.8.0"), Some(-1));
    assert_eq!(compare_versions("not-a-version", "1.0"), None);
    assert_eq!(compare_versions("1.0", ""), None);

    // Skew detail only when host is definitively older.
    assert_eq!(
        plugin_herdr_skew(Some("0.8.0"), Some("0.7.0")).as_deref(),
        Some("requires herdr >= 0.8.0 (host reports 0.7.0)")
    );
    assert!(plugin_herdr_skew(Some("0.8.0"), Some("0.8.0")).is_none());
    assert!(plugin_herdr_skew(Some("0.8.0"), None).is_none());
    assert!(plugin_herdr_skew(None, Some("0.1.0")).is_none());
}

/* ------------- LocalPluginHost regressions (issue #537) ----------------- */

/// A plugin emitting more than OUTPUT_CAP on stdout must not grow bridge
/// memory without limit — same tail-cap contract as the TS
/// `appendOutputCapped` path (`server/plugins/host.test.ts` "stdout is
/// tail-capped at OUTPUT_CAP").
#[cfg(unix)]
#[test]
fn local_exec_stdout_is_capped_at_output_cap() {
    let host = LocalPluginHost::for_bridge_socket();
    // 17 MiB > OUTPUT_CAP; `yes a | head -c` is the cheapest POSIX
    // oversized-stream producer.
    let outcome = host.exec(
        &[
            "sh".to_string(),
            "-c".to_string(),
            "yes a | head -c 17825792".to_string(),
        ],
        &PluginExecOptions {
            timeout_ms: 30_000,
            ..Default::default()
        },
    );
    assert!(!outcome.timed_out, "{:?}", outcome.error);
    assert_eq!(outcome.code, Some(0));
    assert_eq!(outcome.stdout.len(), OUTPUT_CAP);
}

/// Timeout must reap the whole process group: the child is spawned in
/// its own session (`setsid`), so `kill(-pid)` reaches grandchildren —
/// a direct-child-only kill would leave the `sleep 30` orphaned
/// (`server/plugins/host.test.ts` "timeout kills the whole process group,
/// including grandchildren").
#[cfg(unix)]
#[test]
fn local_exec_timeout_kills_process_group_including_grandchildren() {
    let dir = std::env::temp_dir().join(format!("ht3-537-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pidfile = dir.join("gc.pid");
    let host = LocalPluginHost::for_bridge_socket();
    // `sh` backgrounds a `sleep 30` grandchild, records its pid, then
    // waits — exactly the shape a plugin CLI + helper leaves behind.
    let script = format!(
        "sleep 30 & printf '%s' \"$!\" > '{}'; wait",
        pidfile.display()
    );
    let outcome = host.exec(
        &["sh".to_string(), "-c".to_string(), script],
        &PluginExecOptions {
            timeout_ms: 800,
            ..Default::default()
        },
    );
    assert!(outcome.timed_out, "expected timeout, got {outcome:?}");

    let gpid = std::fs::read_to_string(&pidfile)
        .expect("grandchild pidfile")
        .trim()
        .to_string();
    assert!(!gpid.is_empty());
    // SIGKILL delivery is immediate; poll briefly for ESRCH — a
    // reparented zombie can answer `kill -0` for a moment.
    let mut alive = true;
    for _ in 0..40 {
        let dead = std::process::Command::new("kill")
            .args(["-0", &gpid])
            .status()
            .map(|s| !s.success())
            .unwrap_or(true);
        if dead {
            alive = false;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::remove_dir_all(&dir).ok();
    assert!(!alive, "grandchild pid {gpid} survived the process-group kill");
}

/* -------------------- request lifecycle (#1102) ------------------------- */

fn timed_req(command: &str, timeout_ms: u64) -> PluginCallRequest {
    PluginCallRequest {
        plugin: "demo".into(),
        command: command.into(),
        args: None,
        stdin: None,
        timeout_ms: Some(timeout_ms),
    }
}

fn list_doc() -> Value {
    json!({
        "id": "x",
        "result": { "plugins": [{
            "plugin_id": "demo",
            "name": "Demo",
            "version": "1.2.3",
            "enabled": true,
            "plugin_root": "/plugins/demo"
        }]}
    })
}

fn cap_doc() -> Value {
    json!({
        "contract": "demo/v1",
        "commands": ["status"],
        "mutation_commands": []
    })
}

/// The aggregate deadline covers discovery → capability → exec: a slow
/// `plugin list` eats the budget so later stages never spawn and the
/// call terminates as `plugin_timeout` instead of running ~3× the
/// caller's `timeout_ms` (the pre-#1102 chain restarted 15s budgets
/// per stage).
#[test]
fn aggregate_deadline_bounds_the_whole_call_chain() {
    let host = Arc::new(FakeHost::new(|argv| {
        if argv.iter().any(|a| a == "--json") {
            std::thread::sleep(Duration::from_millis(900));
            return ok(list_doc());
        }
        if argv.iter().any(|a| a == "capability") {
            return ok(cap_doc());
        }
        ok(json!({ "ok": true }))
    }));
    let service = service_with(host.clone());
    let started = std::time::Instant::now();
    let err = service
        .call_lifecycle("box", &timed_req("status", 500), None)
        .expect_err("aggregate deadline must fail closed");
    assert_eq!(err.code, "plugin_timeout");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "call must settle near its deadline, not the stage sum"
    );
    // Only the discovery exec ran — capability and the command exec
    // were never spawned after the budget expired.
    assert_eq!(host.exec_count(), 1);
}

/// Each stage's exec receives `min(stage cap, remaining aggregate)` —
/// recorded `timeout_ms` shrinks as earlier stages consume budget.
#[test]
fn stage_exec_budgets_derive_from_remaining_aggregate() {
    let host = Arc::new(FakeHost::new(|argv| {
        if argv.iter().any(|a| a == "--json") {
            std::thread::sleep(Duration::from_millis(400));
            return ok(list_doc());
        }
        if argv.iter().any(|a| a == "capability") {
            return ok(cap_doc());
        }
        ok(json!({ "ok": true }))
    }));
    // Record the timeout_ms the service hands each exec — FakeHost's
    // responder only sees argv, so wrap exec to capture options.
    struct OptHost {
        inner: Arc<FakeHost>,
        seen: Mutex<Vec<(String, u64)>>,
    }
    impl PluginHost for OptHost {
        fn exec(&self, argv: &[String], options: &PluginExecOptions) -> PluginExecOutcome {
            self.seen
                .lock()
                .unwrap()
                .push((argv.join(" "), options.timeout_ms));
            self.inner.exec(argv, options)
        }
    }
    let opt = Arc::new(OptHost {
        inner: host,
        seen: Mutex::new(Vec::new()),
    });
    let opt2 = opt.clone();
    let service = PluginService::new(Arc::new(move |_m| {
        Some(opt2.clone() as Arc<dyn PluginHost>)
    }));
    service
        .call_lifecycle("box", &timed_req("status", 1_000), None)
        .expect("call ok");
    let seen = opt.seen.lock().unwrap();
    let list_budget = seen
        .iter()
        .find(|(a, _)| a.contains("--json"))
        .map(|(_, t)| *t)
        .expect("discovery exec recorded");
    let cap_budget = seen
        .iter()
        .find(|(a, _)| a.contains("capability"))
        .map(|(_, t)| *t)
        .expect("capability exec recorded");
    // Pre-#1102 both would be the fixed 15s stage cap.
    assert!(list_budget <= 1_000, "list budget {list_budget}");
    assert!(
        cap_budget < 800,
        "capability budget must reflect ~400ms already spent: {cap_budget}"
    );
}

/// A cancel flag set mid-request ends the call as `plugin_cancelled`
/// and reaches the host exec so a local spawn can kill its tree.
#[test]
fn cancel_during_exec_returns_plugin_cancelled() {
    struct CancelHost {
        execs: Mutex<Vec<PluginExecOptions>>,
    }
    impl PluginHost for CancelHost {
        fn exec(&self, argv: &[String], options: &PluginExecOptions) -> PluginExecOutcome {
            self.execs.lock().unwrap().push(options.clone());
            if argv.iter().any(|a| a == "--json") {
                return ok(list_doc());
            }
            if argv.iter().any(|a| a == "capability") {
                return ok(cap_doc());
            }
            // The command exec: block until the cancel flag fires —
            // the LocalPluginHost contract (kill tree, cancelled
            // outcome) simulated at the boundary.
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                if options
                    .cancel
                    .as_ref()
                    .map(|c| c.load(Ordering::SeqCst))
                    .unwrap_or(false)
                {
                    return PluginExecOutcome {
                        code: None,
                        stdout: String::new(),
                        stderr: String::new(),
                        timed_out: false,
                        cancelled: true,
                        error: None,
                    };
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            ok(json!({ "ok": true }))
        }
    }
    let host = Arc::new(CancelHost {
        execs: Mutex::new(Vec::new()),
    });
    let host2 = host.clone();
    let service = Arc::new(PluginService::new(Arc::new(move |_m| {
        Some(host2.clone() as Arc<dyn PluginHost>)
    })));
    let flag = Arc::new(AtomicBool::new(false));
    let op = PluginOp {
        id: "req-1".into(),
        cancel: Some(flag.clone()),
    };
    let service2 = service.clone();
    let started = std::time::Instant::now();
    let worker = std::thread::spawn(move || {
        service2.call_lifecycle("box", &timed_req("status", 15_000), Some(&op))
    });
    std::thread::sleep(Duration::from_millis(200));
    flag.store(true, Ordering::SeqCst);
    let err = worker
        .join()
        .expect("worker join")
        .expect_err("cancelled call must fail");
    assert_eq!(err.code, "plugin_cancelled");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "cancel must not wait out the 15s budget"
    );
    // The cancel flag reached the exec options (local hosts kill the
    // process tree on it).
    let execs = host.execs.lock().unwrap();
    assert!(execs.iter().all(|o| o.cancel.is_some()));
}

/// A coalesced *waiter* bounds its own wait by its own deadline: the
/// shared discovery flight keeps running for its creator, but the
/// short-budget caller gets `plugin_timeout` instead of hanging on the
/// flight's 15s stage budget.
#[test]
fn coalesced_waiter_expires_on_own_aggregate_deadline() {
    let host = Arc::new(FakeHost::new(|argv| {
        if argv.iter().any(|a| a == "--json") {
            std::thread::sleep(Duration::from_millis(800));
            return ok(list_doc());
        }
        if argv.iter().any(|a| a == "capability") {
            return ok(cap_doc());
        }
        ok(json!({ "ok": true }))
    }));
    let service = Arc::new(service_with(host));
    let svc_a = service.clone();
    let a = std::thread::spawn(move || {
        svc_a.call_lifecycle("box", &timed_req("status", 5_000), None)
    });
    std::thread::sleep(Duration::from_millis(100));
    let svc_b = service.clone();
    let b_started = std::time::Instant::now();
    let b = std::thread::spawn(move || {
        svc_b.call_lifecycle("box", &timed_req("status", 300), None)
    });
    let err_b = b
        .join()
        .expect("waiter join")
        .expect_err("short-budget waiter must time out");
    assert_eq!(err_b.code, "plugin_timeout");
    assert!(
        b_started.elapsed() < Duration::from_secs(3),
        "waiter settled on its own deadline, not the shared flight"
    );
    a.join()
        .expect("creator join")
        .expect("creator completes once the shared op settles");
}
