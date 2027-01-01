//! Observe the decoded wire requests independently of the registry state.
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

impl Rig {
    fn new() -> Self {
        let mut bridge = BridgeHost::isolated_for_test();
        bridge
            .machines
            .push(serde_json::from_value(json!({"id":"other","status":"online"})).unwrap());
        let frames = bridge.record_client_frames();
        let mut host = SurfaceDataHost::new();
        host.ensure_projects(&bridge, "local");
        host.ensure_projects(&bridge, "local");
        assert_eq!(frames.borrow().len(), 1);
        Self {
            bridge,
            host,
            frames,
        }
    }

    fn take(&self, machine: &str, expected: &str, args: &[&str]) -> String {
        let frame = self.frames.borrow_mut().remove(0);
        let wire = serde_json::to_value(frame).unwrap();
        assert_eq!(wire["machine"], machine);
        if expected == "plugin_list" {
            assert_eq!(wire["type"], expected);
        } else {
            assert_eq!(wire["type"], "plugin_call");
            assert_eq!(wire["plugin"], "rebuildup.projects");
            assert_eq!(wire["command"], expected);
            assert_eq!(wire.get("args").cloned().unwrap_or(json!([])), json!(args));
            assert!(wire.get("stdin").is_none());
        }
        wire["id"].as_str().unwrap().to_owned()
    }

    fn reply(&mut self, machine: &str, id: &str, result: Value) {
        self.bridge.inject_server_frame_for_test(json!({
            "type":"rpc_result","id":id,"machine":machine,"ok":true,"result":result
        }));
        self.host.poll(&mut self.bridge, &mut Vec::new(), 100);
    }

    fn list(&mut self, machine: &str, args: &[&str], entries: Value) {
        let id = self.take(machine, "plugin_list", &[]);
        self.reply(
            machine,
            &id,
            json!({"plugins":[{
                "plugin_id":"rebuildup.projects","plugin_root":"/isolated/projects","enabled":true
            }]}),
        );
        let id = self.take(machine, "capability", &[]);
        self.reply(
            machine,
            &id,
            json!({
                "contract":"herdr-plugins.projects/v1",
                "commands":["list","show","repos","settings","scripts","register"],
                "mutation_commands":["register","scripts run","repos remove"]
            }),
        );
        let id = self.take(machine, "list", args);
        self.reply(machine, &id, json!({"command":"list","projects":entries}));
    }

    fn action(&mut self, event: &str) {
        self.host.projects_action(&self.bridge, "local", event);
    }

    fn reads(&self, id: &str) -> [String; 3] {
        let reads = [
            self.take("local", "show", &[id]),
            self.take("local", "repos", &["list", id]),
            self.take("local", "settings", &["get", id]),
        ];
        assert!(self.frames.borrow().is_empty());
        reads
    }

    fn local(&self) -> &Registry {
        self.host.projects("local").unwrap()
    }
}

#[test]
fn same_name_selection_refresh_and_deletion_use_id_not_display_text() {
    let mut rig = Rig::new();
    rig.list(
        "local",
        &[],
        json!([{"id":"a","title":"Same"},{"id":"b","title":"Same"}]),
    );
    rig.action("click:Project:Same");
    assert!(rig.frames.borrow().is_empty());
    rig.action("click:Project:b");
    let [show, repos, settings] = rig.reads("b");
    rig.reply(
        "local",
        &repos,
        json!({"command":"repos list","project_id":"b","repos":[{"root":"/before"}],"skipped":[]}),
    );
    rig.reply(
        "local",
        &settings,
        json!({"command":"settings","op":"get","project":"b","settings":{"key":"before"}}),
    );
    rig.reply(
        "local",
        &show,
        json!({"command":"show","project":{"id":"b","title":"Same"}}),
    );
    assert_eq!(rig.local().selected().unwrap().id, "b");
    assert_eq!(
        rig.local()
            .detail
            .repos
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .repos[0]
            .root,
        "/before"
    );

    rig.action("click:Refresh projects");
    assert!(rig.local().selected().is_none());
    assert!(rig.local().detail.repos.is_none());
    assert!(rig.local().detail.settings.is_none());
    rig.list(
        "local",
        &[],
        json!([{"id":"b","title":"Updated"},{"id":"a","title":"Same"}]),
    );
    let [show, repos, settings] = rig.reads("b");
    rig.reply(
        "local",
        &show,
        json!({"command":"show","project":{"id":"b","title":"Updated"}}),
    );
    rig.reply(
        "local",
        &repos,
        json!({"command":"repos list","project_id":"b","repos":[{"root":"/after"}],"skipped":[]}),
    );
    rig.reply(
        "local",
        &settings,
        json!({"command":"settings","op":"get","project":"b","settings":{"key":"after"}}),
    );
    assert_eq!(rig.local().selected().unwrap().title, "Updated");
    assert_eq!(
        rig.local()
            .detail
            .repos
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .repos[0]
            .root,
        "/after"
    );
    assert_eq!(
        rig.local()
            .detail
            .settings
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .settings
            .as_ref()
            .unwrap()[0]
            .1,
        "after"
    );

    rig.action("click:Refresh projects");
    rig.list("local", &[], json!([{"id":"a","title":"Updated"}]));
    assert!(rig.local().selected_id.is_none());
    assert!(rig.local().detail.show.is_none());
    assert!(rig.frames.borrow().is_empty());
}

#[test]
fn stale_aba_reads_wrong_sender_and_mismatched_documents_never_replace_selection() {
    let mut rig = Rig::new();
    rig.list(
        "local",
        &[],
        json!([{"id":"a","title":"Same"},{"id":"b","title":"Same"}]),
    );
    rig.action("click:Project:a");
    let old = rig.reads("a");
    rig.action("click:Project:b");
    let other = rig.reads("b");
    rig.action("click:Project:a");
    let current = rig.reads("a");
    let stale = json!({"command":"show","project":{"id":"a","title":"Stale"}});
    rig.reply("local", &old[0], stale.clone());
    rig.reply(
        "local",
        &other[0],
        json!({"project":{"id":"b","title":"Wrong"}}),
    );
    rig.reply("other", &current[0], stale.clone());
    assert!(rig.local().detail.show.is_none());
    rig.reply(
        "local",
        &current[0],
        json!({"project":{"id":"b","title":"Wrong"}}),
    );
    rig.reply(
        "local",
        &current[1],
        json!({"project_id":"b","repos":[],"skipped":[]}),
    );
    rig.reply(
        "local",
        &current[2],
        json!({"op":"get","project":"b","settings":{}}),
    );
    assert!(matches!(rig.local().detail.show, Some(Err(_))));
    assert!(matches!(rig.local().detail.repos, Some(Err(_))));
    assert!(matches!(rig.local().detail.settings, Some(Err(_))));

    rig.action("click:Project:a");
    let previous = rig.reads("a");
    rig.host.ensure_projects(&rig.bridge, "other");
    rig.list("other", &[], json!([{"id":"a","title":"Same"}]));
    rig.reply("local", &previous[0], stale);
    assert!(rig.host.projects("local").is_none());
    let state = rig.host.projects("other").unwrap();
    assert!(state.selected_id.is_none() && state.detail.show.is_none());
}

#[test]
fn unavailable_retry_empty_and_archived_filter_do_not_issue_mutations() {
    let mut rig = Rig::new();
    let request = rig.take("local", "plugin_list", &[]);
    rig.reply("local", &request, json!({"plugins":[]}));
    assert_eq!(
        rig.local().error.as_deref(),
        Some("projects plugin not installed")
    );
    rig.action("click:Retry projects");
    rig.list("local", &[], json!([]));
    assert!(rig.local().error.is_none());
    assert!(rig.local().list.as_ref().unwrap().projects.is_empty());
    rig.action("click:Show archived");
    rig.list(
        "local",
        &["--all"],
        json!([{"id":"x","title":"Archived","archived":true}]),
    );
    assert!(rig.local().list.as_ref().unwrap().projects[0].archived);
    rig.action("click:Register");
    rig.action("click:Run");
    assert!(rig.frames.borrow().is_empty());
}

#[test]
fn removal_during_detail_reconciles_once_and_discards_other_reads() {
    let mut rig = Rig::new();
    rig.list("local", &[], json!([{"id":"a","title":"Same"}]));
    rig.action("click:Project:a");
    let [show, repos, settings] = rig.reads("a");
    rig.bridge.inject_server_frame_for_test(json!({
        "type":"rpc_result","id":show,"machine":"local","ok":false,
        "error":{"code":"project_not_found","message":"Deleted"}
    }));
    rig.host.poll(&mut rig.bridge, &mut Vec::new(), 101);
    assert!(rig.local().selected_id.is_none());
    rig.reply(
        "local",
        &repos,
        json!({"project_id":"a","repos":[{"root":"/stale"}],"skipped":[]}),
    );
    rig.list("local", &[], json!([]));
    rig.reply(
        "local",
        &settings,
        json!({"op":"get","project":"a","settings":{"key":"stale"}}),
    );
    assert!(rig.local().detail.repos.is_none());
    assert!(rig.local().detail.settings.is_none());
    assert!(rig.frames.borrow().is_empty());
}

#[test]
fn refresh_supersedes_an_unfinished_list_and_rejects_ambiguous_ids() {
    let mut rig = Rig::new();
    let old = rig.take("local", "plugin_list", &[]);
    rig.action("click:Refresh projects");
    rig.list(
        "local",
        &[],
        json!([{"id":"a","title":"Old"},{"id":"a","title":"New"}]),
    );
    rig.reply("local", &old, json!({"plugins":[]}));
    assert_eq!(rig.local().error.as_deref(), Some("Invalid projects list"));
    assert!(rig.local().list.is_none());
    rig.action("click:Retry projects");
    rig.list("local", &[], json!([{"id":"a","title":"New"}]));
    assert!(rig.local().error.is_none());
    assert!(rig.frames.borrow().is_empty());
}
