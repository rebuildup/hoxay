//! Plugin contract conformance suite (issue #555, ADR-0011).
//!
//! Replays `docs/migration/contracts/boundary/plugins-conformance.json`
//! — recorded plugin_list/plugin_call exchanges at the upstream
//! boundary (herdr v0.9.5 + hoxay-plugins @ 359593d8) — through the
//! Rust `PluginService`. The TS counterpart
//! (`server/plugins/contract.test.ts`) replays the same file, so both
//! implementations must produce identical results for identical
//! upstream bytes. Field-level drift is separately pinned by
//! `scripts/check/plugin-contract.ts` against
//! `plugins-boundary.contract.json`.

use herdr_bridge::plugins::{
    plugin_herdr_skew, PluginCallRequest, PluginExecOptions, PluginExecOutcome, PluginHost,
    PluginService,
};
use herdr_bridge::HerdrError;
use serde_json::Value;
use std::sync::{Arc, Mutex};

const CONF_JSON: &str =
    include_str!("../../../docs/migration/contracts/boundary/plugins-conformance.json");

/* ------------------------------ fixture model -------------------------- */

#[derive(Debug)]
struct ExecStep {
    tokens: Vec<String>,
    exit: Option<i32>,
    timed_out: bool,
    spawn_error: Option<String>,
    stdout: String,
    stderr: String,
}

#[derive(Debug)]
struct ExecExpect {
    tokens: Vec<String>,
    cwd: Option<String>,
    stdin: Option<String>,
}

#[derive(Debug)]
struct SkewCheck {
    plugin_id: String,
    host_version: String,
    expect_detail: Option<String>,
}

#[derive(Debug)]
enum Request {
    List,
    Call {
        plugin: String,
        command: String,
        args: Option<Vec<String>>,
        stdin: Option<String>,
        timeout_ms: Option<u64>,
    },
}

#[derive(Debug)]
enum Expect {
    Ok { result: Value },
    Err { code: String, message: String, fields: Option<Value> },
}

struct Case {
    id: String,
    request: Request,
    host_available: bool,
    steps: Vec<ExecStep>,
    expect: Expect,
    exec_expects: Vec<ExecExpect>,
    skew: Vec<SkewCheck>,
}

fn emit(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn str_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_cases() -> Vec<Case> {
    let doc: Value = serde_json::from_str(CONF_JSON).expect("conformance fixture parses");
    assert_eq!(
        doc.get("format").and_then(Value::as_str),
        Some("hoxay/plugin-contract-conformance")
    );
    assert_eq!(doc.get("version").and_then(Value::as_u64), Some(1));
    let cases = doc
        .get("cases")
        .and_then(Value::as_array)
        .expect("cases array")
        .clone();
    assert!(!cases.is_empty(), "conformance fixture has no cases");

    cases
        .iter()
        .map(|c| {
            let id = c
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("<missing>")
                .to_string();
            let req = c.get("request").cloned().unwrap_or(Value::Null);
            let request = match req.get("type").and_then(Value::as_str) {
                Some("plugin_list") => Request::List,
                Some("plugin_call") => Request::Call {
                    plugin: req
                        .get("plugin")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    command: req
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    args: req.get("args").and_then(|a| {
                        a.as_array().map(|items| {
                            items
                                .iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                    }),
                    stdin: req.get("stdin").and_then(Value::as_str).map(str::to_string),
                    timeout_ms: req.get("timeout_ms").and_then(Value::as_u64),
                },
                other => panic!("case {id}: unknown request type {other:?}"),
            };
            let steps = c
                .get("host_execs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|s| ExecStep {
                            tokens: str_list(s.get("argv_contains").unwrap_or(&Value::Null)),
                            exit: match s.get("exit") {
                                Some(Value::Null) | None => None,
                                Some(v) => v.as_i64().map(|n| n as i32),
                            },
                            timed_out: s
                                .get("timed_out")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            spawn_error: s
                                .get("spawn_error")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            stdout: emit(s.get("stdout").unwrap_or(&Value::Null)),
                            stderr: emit(s.get("stderr").unwrap_or(&Value::Null)),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let expect = {
                let e = c.get("expect").cloned().unwrap_or(Value::Null);
                if e.get("ok").and_then(Value::as_bool) == Some(true) {
                    Expect::Ok {
                        result: e.get("result").cloned().unwrap_or(Value::Null),
                    }
                } else {
                    let err = e.get("error").cloned().unwrap_or(Value::Null);
                    Expect::Err {
                        code: err
                            .get("code")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        message: err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        fields: err.get("fields").cloned(),
                    }
                }
            };
            let exec_expects = c
                .get("expect_execs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|s| ExecExpect {
                            tokens: str_list(s.get("argv_contains").unwrap_or(&Value::Null)),
                            cwd: s.get("cwd").and_then(Value::as_str).map(str::to_string),
                            stdin: s.get("stdin").and_then(Value::as_str).map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let skew = c
                .get("skew")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|s| SkewCheck {
                            plugin_id: s
                                .get("plugin_id")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            host_version: s
                                .get("host_version")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            expect_detail: s
                                .get("expect_detail")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default();
            Case {
                id,
                request,
                host_available: c
                    .get("host_available")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                steps,
                expect,
                exec_expects,
                skew,
            }
        })
        .collect()
}

/* ------------------------------ scripted host -------------------------- */

/// Scripted `PluginHost`: records every exec and answers by the first
/// step whose `argv_contains` tokens all appear as argv elements —
/// the same matching rule as `server/plugins/contract.test.ts`.
struct ScriptedHost {
    steps: Vec<ExecStep>,
    execs: Mutex<Vec<(Vec<String>, PluginExecOptions)>>,
}

impl ScriptedHost {
    fn new(steps: Vec<ExecStep>) -> Self {
        Self {
            steps,
            execs: Mutex::new(Vec::new()),
        }
    }
}

impl PluginHost for ScriptedHost {
    fn exec(&self, argv: &[String], options: &PluginExecOptions) -> PluginExecOutcome {
        self.execs
            .lock()
            .unwrap()
            .push((argv.to_vec(), options.clone()));
        let step = self.steps.iter().find(|s| {
            s.tokens.iter().all(|t| argv.iter().any(|a| a == t))
        });
        let Some(step) = step else {
            return PluginExecOutcome {
                code: Some(127),
                stdout: String::new(),
                stderr: format!("no scripted exec for {}", argv.join(" ")),
                timed_out: false,
                cancelled: false,
                error: None,
            };
        };
        if step.timed_out {
            return PluginExecOutcome {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: true,
                cancelled: false,
                error: None,
            };
        }
        PluginExecOutcome {
            code: step.exit,
            stdout: step.stdout.clone(),
            stderr: step.stderr.clone(),
            timed_out: false,
            cancelled: false,
            error: if step.exit.is_none() {
                step.spawn_error.clone().or_else(|| Some("spawn failed".to_string()))
            } else {
                None
            },
        }
    }
}

/* --------------------------------- tests -------------------------------- */

#[test]
fn conformance_cases_match_ts_service() {
    let cases = parse_cases();
    for case in &cases {
        run_case(case);
    }
}

fn run_case(case: &Case) {
    // Keep the concrete host handle so recorded execs stay inspectable
    // (the `PluginHost` trait object hides them).
    let scripted: Option<Arc<ScriptedHost>> = if case.host_available {
        Some(Arc::new(ScriptedHost::new(
            case.steps
                .iter()
                .map(|s| ExecStep {
                    tokens: s.tokens.clone(),
                    exit: s.exit,
                    timed_out: s.timed_out,
                    spawn_error: s.spawn_error.clone(),
                    stdout: s.stdout.clone(),
                    stderr: s.stderr.clone(),
                })
                .collect(),
        )))
    } else {
        None
    };
    let host_for: herdr_bridge::plugins::PluginHostResolver = {
        let host: Option<Arc<dyn PluginHost>> = scripted.clone().map(|h| {
            let d: Arc<dyn PluginHost> = h;
            d
        });
        Arc::new(move |_machine: &str| host.clone())
    };
    let service = PluginService::new(host_for);

    let outcome: Result<Value, HerdrError> = match &case.request {
        Request::List => service
            .list_plugins("m")
            .map(|list| list.to_json()),
        Request::Call {
            plugin,
            command,
            args,
            stdin,
            timeout_ms,
        } => service.call(
            "m",
            &PluginCallRequest {
                plugin: plugin.clone(),
                command: command.clone(),
                args: args.clone(),
                stdin: stdin.clone(),
                timeout_ms: *timeout_ms,
            },
        ),
    };

    match &case.expect {
        Expect::Ok { result } => {
            let doc = outcome.as_ref().unwrap_or_else(|e| {
                panic!("case {}: expected ok, got {}: {}", case.id, e.code, e.message)
            });
            assert_eq!(doc, result, "case {} result drifted", case.id);
        }
        Expect::Err {
            code,
            message,
            fields,
        } => {
            let err = outcome.as_ref().unwrap_err();
            assert_eq!(&err.code, code, "case {} error code", case.id);
            assert_eq!(&err.message, message, "case {} error message", case.id);
            match fields {
                Some(want) => {
                    let got = err
                        .fields
                        .as_ref()
                        .map(|f| Value::Object(f.clone()))
                        .unwrap_or(Value::Null);
                    assert_eq!(&got, want, "case {} error fields", case.id);
                }
                None => assert!(
                    err.fields.is_none(),
                    "case {}: unexpected error fields {:?}",
                    case.id,
                    err.fields
                ),
            }
        }
    }

    // expect_execs: argv tokens + cwd + stdin on recorded execs.
    if let Some(host) = &scripted {
        let execs = host.execs.lock().unwrap();
        for want in &case.exec_expects {
            let found = execs.iter().any(|(argv, options)| {
                want.tokens.iter().all(|t| argv.iter().any(|a| a == t))
                    && want
                        .cwd
                        .as_ref()
                        .map(|c| options.cwd.as_deref() == Some(c.as_str()))
                        .unwrap_or(true)
                    && want
                        .stdin
                        .as_ref()
                        .map(|s| options.stdin.as_deref() == Some(s.as_str()))
                        .unwrap_or(true)
            });
            assert!(
                found,
                "case {}: no exec matched {want:?}; recorded {execs:?}",
                case.id
            );
        }
    }

    // Skew assertions against the plugin_list result.
    if !case.skew.is_empty() {
        if let Ok(doc) = &outcome {
            let plugins = doc
                .get("plugins")
                .and_then(Value::as_array)
                .expect("skew checks need a plugin_list result");
            for check in &case.skew {
                let entry = plugins
                    .iter()
                    .find(|p| p.get("plugin_id").and_then(Value::as_str) == Some(check.plugin_id.as_str()))
                    .unwrap_or_else(|| panic!("case {}: no entry {}", case.id, check.plugin_id));
                let min = entry.get("min_herdr_version").and_then(Value::as_str);
                let got = plugin_herdr_skew(min, Some(check.host_version.as_str()));
                assert_eq!(
                    got.as_deref(),
                    check.expect_detail.as_deref(),
                    "case {} skew {}@{}",
                    case.id,
                    check.plugin_id,
                    check.host_version
                );
            }
        }
    }
}
