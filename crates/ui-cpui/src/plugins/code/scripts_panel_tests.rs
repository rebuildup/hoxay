//! Observe the decoded wire requests independently of the panel state.
//! No connection factory, CLI, or user registry is involved.

use super::*;
use protocol_codec::ClientFrame;
use std::cell::RefCell;
use std::rc::Rc;

struct Rig {
    bridge: BridgeHost,
    host: SurfaceDataHost,
    frames: Rc<RefCell<Vec<ClientFrame>>>,
}

const MACHINE: &str = "local";

fn capability_doc() -> Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "commands": ["list", "scripts"],
        "mutation_commands": ["scripts run", "scripts stop"],
        "read_only": false
    })
}

fn project(id: &str, title: &str, repos: &[&str]) -> Value {
    json!({
        "id": id,
        "title": title,
        "repos": repos.iter().map(|r| json!({"root": r, "remote": null})).collect::<Vec<_>>(),
        "pinned": false,
        "archived": false
    })
}

fn list_doc(projects: Value) -> Value {
    json!({"command": "list", "projects": projects, "generated_at": "2026-01-01T00:00:00Z"})
}

fn scripts_doc(project_id: &str, repo_root: &str, names: &[&str]) -> Value {
    json!({
        "command": "scripts list",
        "project_id": project_id,
        "repo_root": repo_root,
        "scripts": names.iter().map(|n| json!({
            "id": n, "name": n, "command": format!("echo {n}"), "source": "t3.json"
        })).collect::<Vec<_>>(),
        "generated_at": null
    })
}

fn run_doc(run_id: &str, script: &str, repo: &str, result: &str) -> Value {
    json!({
        "run_id": run_id,
        "project_id": "p1",
        "script": {"id": script, "name": script, "command": format!("echo {script}"), "source": "t3.json"},
        "repo": {"root": repo, "remote": null},
        "cwd": repo,
        "command_line": format!("echo {script}\n__HERDR_DONE_{run_id}__=<code>"),
        "started_at": "2026-01-01T00:00:00Z",
        "finished_at": if result == "running" { Value::Null } else { json!("2026-01-01T00:01:00Z") },
        "exit_code": if result == "running" { Value::Null } else { json!(0.0) },
        "result": result,
        "log_path": format!("/logs/{run_id}.log")
    })
}

fn results_doc(runs: Value) -> Value {
    json!({"command": "scripts results", "runs": runs, "generated_at": null})
}

fn logs_doc(run_id: &str, log: Value) -> Value {
    json!({
        "command": "scripts logs",
        "run_id": run_id,
        "run": run_doc(run_id, "build", "/r1", "success"),
        "log_path": format!("/logs/{run_id}.log"),
        "log": log,
        "generated_at": null
    })
}

impl Rig {
    fn new() -> Self {
        let mut bridge = BridgeHost::isolated_for_test();
        let frames = bridge.record_client_frames();
        let host = SurfaceDataHost::new();
        Self {
            bridge,
            host,
            frames,
        }
    }

    /// One decoded client frame; `command` is the top-level plugin
    /// word and `args` the subcommand argv — the boundary under test.
    fn take(&self, expected_command: &str, expected_args: &[&str]) -> String {
        let frame = self.frames.borrow_mut().remove(0);
        let wire = serde_json::to_value(frame).unwrap();
        assert_eq!(wire["machine"], MACHINE);
        assert_eq!(wire["type"], "plugin_call");
        assert_eq!(wire["plugin"], "rebuildup.projects");
        assert_eq!(wire["command"], expected_command);
        assert_eq!(
            wire.get("args").cloned().unwrap_or(json!([])),
            json!(expected_args)
        );
        wire["id"].as_str().unwrap().to_owned()
    }

    fn reply(&mut self, id: &str, result: Value) {
        self.bridge.inject_server_frame_for_test(json!({
            "type":"rpc_result","id":id,"machine":MACHINE,"ok":true,"result":result
        }));
        self.host.poll(&mut self.bridge, &mut Vec::new(), 100);
    }

    fn fail(&mut self, id: &str, code: &str, message: &str) {
        self.bridge.inject_server_frame_for_test(json!({
            "type":"rpc_result","id":id,"machine":MACHINE,"ok":false,
            "error":{"code":code,"message":message}
        }));
        self.host.poll(&mut self.bridge, &mut Vec::new(), 100);
    }

    /// Mount + capability probe; returns nothing — the caller drives
    /// the list/results/scripts reads.
    fn mount(&mut self) {
        self.host.ensure_scripts(&self.bridge, MACHINE);
        self.host.ensure_scripts(&self.bridge, MACHINE);
        let id = self.take("capability", &[]);
        self.reply(&id, capability_doc());
        // Capabilities resolve → `loadProjects` + `loadRuns` fire.
        self.host.ensure_scripts(&self.bridge, MACHINE);
    }

    /// Mount chain through the projects + results reads; the owed
    /// `scripts list` read is left for the caller to take (its argv
    /// depends on the fixture's repo layout).
    fn mount_projects(&mut self, projects: Value) {
        self.mount();
        let list = self.take("list", &[]);
        let results = self.take("scripts", &["results"]);
        self.reply(&list, list_doc(projects));
        self.reply(&results, results_doc(json!([])));
        self.host.ensure_scripts(&self.bridge, MACHINE);
    }

    fn action(&mut self, event: &str) {
        self.host.scripts_action(&self.bridge, MACHINE, event);
        self.host.ensure_scripts(&self.bridge, MACHINE);
    }

    fn props(&self) -> Value {
        self.host.scripts_props(MACHINE).unwrap()
    }
}

#[test]
fn repo_scripts_results_logs_readback_preserves_argv_boundary() {
    let mut rig = Rig::new();
    // Multi-repo project: `--repo` is explicit argv, command stays
    // the top-level `scripts` word.
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    assert_eq!(rig.frames.borrow().len(), 1, "capability probe deduped");
    let cap = rig.take("capability", &[]);
    rig.reply(&cap, capability_doc());
    rig.host.ensure_scripts(&rig.bridge, MACHINE);

    let list = rig.take("list", &[]);
    let results = rig.take("scripts", &["results"]);
    rig.reply(
        &list,
        list_doc(json!([project("p1", "App", &["/r1", "/r2"])])),
    );
    rig.reply(&results, results_doc(json!([])));
    rig.host.ensure_scripts(&rig.bridge, MACHINE);

    // Auto-selected first project, repo defaulted to repos[0] —
    // multi-repo so `--repo /r1` travels as argv.
    let scripts = rig.take("scripts", &["list", "p1", "--repo", "/r1"]);
    assert!(rig.props()["selectedProjectId"] == "p1");
    assert!(rig.props()["repoRoot"] == "/r1");
    rig.reply(&scripts, scripts_doc("p1", "/r1", &["build", "test"]));
    let props = rig.props();
    assert_eq!(
        props["scripts"]["result"]["scripts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(props["scripts"]["result"]["scripts"][0]["name"], "build");
    assert_eq!(
        props["scripts"]["result"]["scripts"][0]["command"],
        "echo build"
    );

    // Repo switch re-reads under the new --repo; same command word.
    rig.action("click:Scripts repo:/r2");
    let scripts2 = rig.take("scripts", &["list", "p1", "--repo", "/r2"]);
    rig.reply(&scripts2, scripts_doc("p1", "/r2", &["build"]));
    assert_eq!(rig.props()["scripts"]["result"]["repo_root"], "/r2");

    // Runs: refresh → select → `scripts logs <run-id>` read-back.
    rig.action("click:Refresh runs");
    let refresh = rig.take("scripts", &["results"]);
    rig.reply(
        &refresh,
        results_doc(json!([
            run_doc("r1", "build", "/r1", "success"),
            run_doc("r2", "build", "/r2", "stop_unconfirmed")
        ])),
    );
    rig.action("click:Scripts run:r2");
    let logs = rig.take("scripts", &["logs", "r2"]);
    rig.reply(&logs, logs_doc("r2", json!("line one\nline two\n")));
    let props = rig.props();
    assert_eq!(props["selectedRunId"], "r2");
    assert_eq!(props["runLogs"]["result"]["log"], "line one\nline two\n");
    // Same-name scripts across repos stay distinct records: r1 and
    // r2 share script name "build" but carry different repo roots
    // and run ids — the detail read went to r2 only.
    let runs = props["runs"]["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["repo"]["root"], "/r1");
    assert_eq!(runs[1]["repo"]["root"], "/r2");
    assert_eq!(runs[1]["result"], "stop_unconfirmed");
    // Toggle off clears the selection; no further reads owed.
    rig.action("click:Scripts run:r2");
    assert!(rig.props()["selectedRunId"].is_null());
    assert!(rig.props()["runLogs"]["result"].is_null());
    assert!(rig.frames.borrow().is_empty());
}

#[test]
fn single_repo_project_omits_repo_flag_and_empty_states_stay_honest() {
    let mut rig = Rig::new();
    rig.mount_projects(json!([project("p1", "Solo", &["/only"])]));
    // Single-repo: NO --repo argv even though a root exists.
    let scripts = rig.take("scripts", &["list", "p1"]);
    rig.reply(&scripts, scripts_doc("p1", "/only", &[]));
    assert_eq!(
        rig.props()["scripts"]["result"]["scripts"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    // Empty runs list → the "No script runs recorded" slot state.
    let props = rig.props();
    assert_eq!(props["runs"]["runs"].as_array().unwrap().len(), 0);
    assert_eq!(props["runs"]["loading"], false);
    // A run with no captured log → `log: null`, not fabricated text.
    rig.action("click:Refresh runs");
    let results = rig.take("scripts", &["results"]);
    rig.reply(
        &results,
        results_doc(json!([run_doc("r9", "lint", "/only", "running")])),
    );
    rig.action("click:Scripts run:r9");
    let logs = rig.take("scripts", &["logs", "r9"]);
    rig.reply(&logs, logs_doc("r9", Value::Null));
    let props = rig.props();
    assert_eq!(props["runLogs"]["result"]["log"], Value::Null);
    // `running` is an unconfirmed completion marker — rendered
    // verbatim, never upgraded.
    assert_eq!(props["runs"]["runs"][0]["result"], "running");
    assert!(rig.frames.borrow().is_empty());
}

#[test]
fn no_projects_and_missing_results_are_distinct_from_errors() {
    let mut rig = Rig::new();
    rig.mount();
    let list = rig.take("list", &[]);
    let results = rig.take("scripts", &["results"]);
    rig.reply(&list, list_doc(json!([])));
    rig.reply(&results, results_doc(json!([])));
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    let props = rig.props();
    // Empty registry → auto-selection stays empty; no scripts read
    // is owed (no project to target).
    assert!(props["selectedProjectId"].is_null());
    assert!(props["scripts"]["result"].is_null());
    assert!(rig.frames.borrow().is_empty());

    // `run_not_found` on logs is a classified plugin error, kept
    // distinct from a missing-results empty state.
    rig.action("click:Refresh projects");
    let list = rig.take("list", &[]);
    let results = rig.take("scripts", &["results"]);
    let _ = results; // results re-issues on refresh-all
    rig.reply(&list, list_doc(json!([project("p1", "App", &["/r1"])])));
    rig.reply(
        &results,
        results_doc(json!([run_doc("r1", "build", "/r1", "success")])),
    );
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    let scripts = rig.take("scripts", &["list", "p1"]);
    rig.reply(&scripts, scripts_doc("p1", "/r1", &["build"]));
    rig.action("click:Scripts run:r1");
    let logs = rig.take("scripts", &["logs", "r1"]);
    rig.fail(&logs, "run_not_found", "no such run");
    let props = rig.props();
    assert!(props["runLogs"]["error"]
        .as_str()
        .unwrap()
        .contains("run not found"));
    assert!(props["runLogs"]["result"].is_null());
}

#[test]
fn stale_selection_and_refresh_never_swap_slots() {
    let mut rig = Rig::new();
    rig.mount_projects(json!([project("p1", "App", &["/r1", "/r2"])]));
    let first = rig.take("scripts", &["list", "p1", "--repo", "/r1"]);
    // Switch repo while the first read is in flight, then answer it.
    rig.action("click:Scripts repo:/r2");
    let second = rig.take("scripts", &["list", "p1", "--repo", "/r2"]);
    rig.reply(&first, scripts_doc("p1", "/r1", &["stale"]));
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    assert_ne!(
        rig.props()["scripts"]["result"]["scripts"][0]["name"],
        "stale",
        "superseded repo read must not land"
    );
    rig.reply(&second, scripts_doc("p1", "/r2", &["fresh"]));
    assert_eq!(
        rig.props()["scripts"]["result"]["scripts"][0]["name"],
        "fresh"
    );

    // Refresh-all re-issues projects + results + scripts; slots
    // update from the fresh replies.
    rig.action("click:Refresh projects");
    let list = rig.take("list", &[]);
    let results = rig.take("scripts", &["results"]);
    let scripts = rig.take("scripts", &["list", "p1", "--repo", "/r2"]);
    rig.reply(
        &list,
        list_doc(json!([project("p1", "App", &["/r1", "/r2"])])),
    );
    rig.reply(&results, results_doc(json!([])));
    rig.reply(&scripts, scripts_doc("p1", "/r2", &["fresh"]));
    let props = rig.props();
    assert_eq!(props["scripts"]["result"]["scripts"][0]["name"], "fresh");
    assert_eq!(props["runs"]["runs"].as_array().unwrap().len(), 0);
}

#[test]
fn runs_refresh_never_strands_in_flight_reads() {
    let mut rig = Rig::new();
    rig.mount_projects(json!([project("p1", "App", &["/r1"])]));
    let scripts = rig.take("scripts", &["list", "p1"]);
    rig.reply(&scripts, scripts_doc("p1", "/r1", &["build"]));
    rig.action("click:Refresh runs");
    let results = rig.take("scripts", &["results"]);
    rig.reply(
        &results,
        results_doc(json!([run_doc("r1", "build", "/r1", "running")])),
    );
    rig.action("click:Scripts run:r1");
    let logs = rig.take("scripts", &["logs", "r1"]);
    // A runs-only refresh must not invalidate the in-flight logs
    // read — the canonical logs effect does not depend on the runs
    // refresh at all.
    rig.action("click:Refresh runs");
    let results2 = rig.take("scripts", &["results"]);
    rig.reply(
        &results2,
        results_doc(json!([run_doc("r1", "build", "/r1", "running")])),
    );
    rig.reply(&logs, logs_doc("r1", json!("tail\n")));
    assert_eq!(rig.props()["runLogs"]["result"]["log"], "tail\n");
    assert_eq!(rig.props()["runLogs"]["loading"], false);
}

#[test]
fn capability_gate_and_unsupported_commands_issue_no_reads() {
    let mut rig = Rig::new();
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    let cap = rig.take("capability", &[]);
    // Plugin answers but advertises neither `list` nor `scripts`.
    rig.reply(
        &cap,
        json!({
            "contract": "herdr-plugins.projects/v1",
            "commands": ["other"],
            "mutation_commands": [],
            "read_only": true
        }),
    );
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    assert!(rig.frames.borrow().is_empty());
    let props = rig.props();
    assert_eq!(props["cap"]["commands"], json!(["other"]));
    assert!(props["projects"]["result"].is_null());

    // A foreign contract collapses to the unavailable tri-state.
    rig.host.sync_scripts(&rig.bridge, MACHINE, false);
    rig.host.ensure_scripts(&rig.bridge, MACHINE);
    let cap = rig.take("capability", &[]);
    rig.reply(
        &cap,
        json!({"contract": "herdr-plugins.other/v1", "commands": ["list"]}),
    );
    let props = rig.props();
    assert!(props["cap"].is_null());
    assert!(rig.frames.borrow().is_empty());
}
