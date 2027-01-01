//! #1788: ProductApp pointer → decoded client frame → injected server
//! reply → painted labels. The isolated hub still resolves `local` to a
//! real plugin host, so even the initial registry contains only synthetic
//! remotes with no resolver, no session and no connect factory.

use super::*;
use cpui::accesskit::Role;
use cpui::{Context, Offscreen};
use protocol_codec::ClientFrame;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

const A: &str = "fixture-a";
const B: &str = "fixture-b";
const CONTRACT: &str = "herdr-plugins.machines/v1";

struct Rig {
    app: ProductApp,
    cx: Context,
    window: Offscreen,
    sent: Rc<RefCell<Vec<ClientFrame>>>,
}

impl Rig {
    fn new() -> Self {
        let mut bridge = BridgeHost::isolated_for_test();
        bridge.machines = serde_json::from_value(json!([
            {"id": A, "label": "Fixture", "status": "online"},
            {"id": B, "label": "Fixture", "status": "online"}
        ]))
        .unwrap();
        let sent = bridge.record_client_frames();
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(bridge);
        let mut theme = crate::story_app::cpui_theme(true);
        theme.motion = 0.0;
        let mut rig = Self {
            app,
            cx: Context::new(theme),
            window: Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap(),
            sent,
        };
        rig.visit(A, "w1");
        rig.settle_sessions_discovery();
        rig
    }

    // A newly registered host triggers discovery for several surfaces.
    // Only Sessions and Machines are observed; classify Sessions separately
    // so it cannot satisfy a Machines click or hide an extra request.
    fn settle_sessions_discovery(&mut self) {
        for request in self.requests() {
            assert!(request["id"]
                .as_str()
                .unwrap()
                .starts_with("surf-sessions-list-"));
            self.reply(
                request["machine"].as_str().unwrap(),
                request["id"].as_str().unwrap(),
                json!({"plugins": []}),
            );
        }
    }

    fn visit(&mut self, host: &str, workspace: &str) {
        self.app.bridge.as_mut().unwrap().snapshots.insert(
            host.to_owned(),
            serde_json::from_value(json!({
                "focused_workspace_id": workspace,
                "workspaces": [{"workspace_id": workspace, "active_tab_id": "tab"}],
                "tabs": [{"workspace_id": workspace, "tab_id": "tab", "label": "Fixture tab"}]
            }))
            .unwrap(),
        );
        self.app
            .router
            .navigate(&Router::workspace_hash(host, workspace));
        self.settle();
        assert_eq!(self.app.shell.machine(), host);
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.frame(&mut self.window, &mut self.app);
        }
    }

    fn click(&mut self, role: Role, label: &str, index: usize) {
        let mut targets: Vec<_> = self
            .cx
            .accessibility()
            .nodes
            .into_iter()
            .filter(|(_, node)| node.role() == role && node.label() == Some(label))
            .filter_map(|(_, node)| node.bounds())
            .collect();
        targets.sort_by(|a, b| a.y0.total_cmp(&b.y0));
        let rect = targets
            .get(index)
            .unwrap_or_else(|| panic!("missing {label} #{index}"));
        let point = (
            (rect.x0 + rect.x1) as f32 / 2.,
            (rect.y0 + rect.y1) as f32 / 2.,
        );
        for down in [true, false] {
            self.cx.inject_input(|input| {
                input.pointer = Some(point);
                input.pressed = down;
                input.down = down;
                input.released = !down;
            });
            self.cx.frame(&mut self.window, &mut self.app);
        }
        self.settle();
    }

    fn button(&mut self, label: &str) {
        self.click(Role::Button, label, 0);
    }

    fn add(&mut self, label: &str) {
        self.button("Toggle right panel");
        self.button("Add surface");
        self.click(Role::MenuItem, label, 0);
    }

    fn label_y(&self, text: &str) -> Option<f64> {
        self.cx
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, n)| n.role() == Role::Label && n.value() == Some(text))
            .and_then(|(_, n)| n.bounds())
            .filter(|r| r.x0 > 900. && r.x0 < 1440. && r.y0 >= 52. && r.y0 < 900.)
            .map(|r| r.y0)
    }

    fn visible(&self, text: &str) -> f64 {
        self.label_y(text)
            .unwrap_or_else(|| panic!("missing panel text: {text}"))
    }

    fn requests(&self) -> Vec<Value> {
        self.sent
            .borrow_mut()
            .drain(..)
            .filter_map(|frame| match &frame {
                ClientFrame::PluginList { id, .. }
                    if id.starts_with("surf-machines-") || id.starts_with("surf-sessions-") =>
                {
                    Some(json!(frame))
                }
                ClientFrame::PluginCall { plugin, .. }
                    if plugin == "rebuildup.machines" || plugin == "rebuildup.sessions" =>
                {
                    Some(json!(frame))
                }
                _ => None,
            })
            .collect()
    }

    // The recorder sees the outbound arguments, whereas wire_log records
    // the isolated hub's *reply*. That reply never enters the UI queue.
    fn request(&self, host: &str, command: &str, selector: Option<&str>) -> String {
        let requests = self.requests();
        assert_eq!(requests.len(), 1, "{command}: {requests:?}");
        let request = &requests[0];
        assert_eq!(request["machine"], host);
        let id = request["id"].as_str().unwrap();
        if command == "plugin_list" {
            assert_eq!(request["type"], "plugin_list");
            assert!(id.starts_with("surf-machines-list-"));
        } else {
            assert_eq!(request["type"], "plugin_call");
            assert_eq!(request["plugin"], "rebuildup.machines");
            assert_eq!(request["command"], command);
            assert_eq!(request["args"], json!(selector.map(|s| [s])));
            if command == "probe" {
                assert_eq!(request["timeout_ms"], 120_000);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let log = self.app.bridge().unwrap().wire_log().unwrap();
            if let Some(reply) = log.iter().find(|r| r["id"] == id) {
                assert_eq!(reply["type"], "rpc_result");
                assert_eq!(reply["machine"], host);
                assert_eq!(reply["error"]["code"], "machine_unavailable");
                break;
            }
            assert!(Instant::now() < deadline, "no hub reply for {id}");
            std::thread::sleep(Duration::from_millis(1));
        }
        id.to_owned()
    }

    fn reply(&mut self, host: &str, id: &str, result: Value) {
        self.app
            .bridge
            .as_mut()
            .unwrap()
            .inject_server_frame_for_test(json!({
                "type": "rpc_result", "machine": host, "id": id, "ok": true, "result": result
            }));
        self.settle();
    }

    fn fail(&mut self, host: &str, id: &str) {
        self.app
            .bridge
            .as_mut()
            .unwrap()
            .inject_server_frame_for_test(json!({
                "type": "rpc_result", "machine": host, "id": id, "ok": false,
                "error": {"code": "plugin_error", "message": "fixture failure"}
            }));
        self.settle();
        assert!(!self.app.bridge().unwrap().machine_errors.contains_key(host));
    }

    fn discovery(&mut self, host: &str) -> String {
        let list = self.request(host, "plugin_list", None);
        self.reply(
            host,
            &list,
            json!({"plugins": [{
                "plugin_id": "rebuildup.machines", "plugin_root": "/fixture", "enabled": true
            }]}),
        );
        let cap = self.request(host, "capability", None);
        self.reply(
            host,
            &cap,
            json!({
                "contract": CONTRACT, "commands": ["capability", "list", "probe"], "version": "1"
            }),
        );
        self.request(host, "list", None)
    }
}

fn inventory(first: &str, second: &str) -> Value {
    let row = |id: &str, version: &str| {
        json!({
            "machine": {"id": id, "label": "Twin"},
            "last_probe": {"machine_id": id, "state": "ok", "server_version": version}
        })
    };
    json!({"contract": CONTRACT, "machines": [row("saved-1", first), row("saved-2", second)]})
}

fn probe(ids: &[&str]) -> Value {
    let results: Vec<_> = ids
        .iter()
        .map(|id| json!({"machine_id": id, "state": "ok"}))
        .collect();
    json!({"contract": CONTRACT, "command": "probe", "results": results})
}

#[test]
fn refresh_then_probe_the_second_twin_with_retry_and_delayed_readback() {
    let mut rig = Rig::new();
    rig.add("Machines");
    let mount = rig.discovery(A);
    rig.reply(A, &mount, json!({"contract": CONTRACT, "machines": []}));
    rig.visible("no saved machines — add them with herdr machine add …");
    assert!(rig.label_y("saved-2").is_none());
    rig.button("Refresh machines");
    rig.button("Refresh machines");
    let failed_read = rig.discovery(A);
    rig.fail(A, &failed_read);
    let list_error = "list failed: error — fixture failure";
    rig.visible(list_error);
    rig.button("Refresh machines");
    let read = rig.discovery(A);
    assert_ne!(failed_read, read);
    rig.reply(A, &read, inventory("one", "two"));
    assert!(rig.label_y(list_error).is_none());
    assert!(rig.visible("saved-1") < rig.visible("saved-2"));

    rig.click(Role::Button, "Probe", 1);
    rig.button("Probing…");
    rig.button("Probe all");
    let failed = rig.request(A, "probe", Some("saved-2"));
    rig.fail(A, &failed);
    let error = "probe failed: error — fixture failure";
    assert!(rig.visible(error) > rig.visible("saved-2"));
    rig.click(Role::Button, "Probe", 1);
    let retry = rig.request(A, "probe", Some("saved-2"));
    assert_ne!(failed, retry);
    assert!(rig.label_y(error).is_none());
    rig.reply(A, &failed, probe(&["saved-2"]));
    rig.reply(B, &retry, probe(&["saved-2"]));
    assert!(rig.requests().is_empty());

    // A manual list already on the wire cannot cover a later probe write.
    rig.button("Refresh machines");
    let stale = rig.discovery(A);
    rig.reply(A, &retry, probe(&["saved-2"]));
    rig.button("Probing…");
    rig.button("Probe all");
    let fresh = rig.discovery(A);
    rig.reply(A, &fresh, inventory("one", "new"));
    rig.reply(A, &stale, inventory("old", "old"));
    assert!(rig.visible("herdr one") < rig.visible("saved-2"));
    assert!(rig.visible("herdr new") > rig.visible("saved-2"));
    assert!(rig.label_y("herdr old").is_none());
    assert!(rig.requests().is_empty());
}

#[test]
fn probe_all_stays_on_its_host_across_workspace_sessions_and_machine_switches() {
    let mut rig = Rig::new();
    rig.add("Machines");
    let mount = rig.discovery(A);
    rig.reply(A, &mount, inventory("one", "two"));
    rig.button("Probe all");
    rig.button("Probing all…");
    rig.button("Probe");
    let failed = rig.request(A, "probe", Some("--all"));
    rig.fail(A, &failed);
    let error = "probe all failed: error — fixture failure";
    rig.visible(error);
    rig.button("Probe all");
    let pending = rig.request(A, "probe", Some("--all"));
    assert_ne!(failed, pending);
    assert!(rig.label_y(error).is_none());

    rig.visit(A, "w2");
    rig.add("Sessions");
    rig.button("Refresh sessions");
    let sessions = rig.requests();
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0]["id"]
        .as_str()
        .unwrap()
        .starts_with("surf-sessions-list-"));
    assert_eq!(sessions[0]["machine"], A);
    rig.visit(B, "w1");
    rig.add("Machines");
    let other = rig.discovery(B);
    rig.reply(B, &other, inventory("before", "before"));
    // The second host has identical saved ids, but its own busy state.
    // Complete the later command first and only then release A.
    rig.button("Probe all");
    let newer = rig.request(B, "probe", Some("--all"));
    rig.reply(B, &newer, probe(&["saved-1", "saved-2"]));
    let other_read = rig.discovery(B);
    rig.reply(B, &other_read, inventory("other", "host"));
    rig.reply(A, &pending, probe(&["saved-1", "saved-2"]));
    let read = rig.discovery(A);
    rig.reply(A, &read, inventory("alpha", "beta"));
    rig.visible("herdr other");
    rig.visible("herdr host");
    assert!(rig.label_y("herdr beta").is_none());
    rig.visit(A, "w1");
    assert!(rig.visible("herdr alpha") < rig.visible("saved-2"));
    assert!(rig.visible("herdr beta") > rig.visible("saved-2"));
    assert!(rig.requests().is_empty());
}

#[test]
fn failed_readback_keeps_old_rows_but_reports_failure_and_releases_probe() {
    let mut rig = Rig::new();
    rig.add("Machines");
    let mount = rig.discovery(A);
    rig.reply(A, &mount, inventory("one", "two"));
    rig.button("Probe all");
    let pending = rig.request(A, "probe", Some("--all"));
    rig.reply(A, &pending, probe(&["saved-1", "saved-2"]));
    let read = rig.discovery(A);
    rig.button("Probe");
    rig.fail(A, &read);
    rig.visible("herdr one");
    let error = "probe all failed: list readback failed: error — fixture failure";
    rig.visible(error);
    rig.button("Probe all");
    let retry = rig.request(A, "probe", Some("--all"));
    assert_ne!(retry, pending);
    assert!(rig.label_y(error).is_none());
}

#[test]
fn removed_and_reassigned_host_ids_cannot_inherit_pending_probes_or_readbacks() {
    let mut rig = Rig::new();
    rig.add("Machines");
    let mount = rig.discovery(A);
    rig.reply(A, &mount, inventory("old", "old"));
    rig.button("Probe all");
    let retired = rig.request(A, "probe", Some("--all"));
    rig.visit(B, "w1");

    // Edit only the synthetic registry. A `machines` server frame would
    // synthesize a local machine and enable real local plugin discovery.
    let removed = rig.app.bridge.as_mut().unwrap().machines.remove(0);
    assert_eq!(removed.id.as_deref(), Some(A));
    rig.settle();
    rig.app.bridge.as_mut().unwrap().machines.push(removed);
    rig.settle();
    rig.settle_sessions_discovery();
    rig.visit(A, "w1");
    assert!(rig.label_y("herdr old").is_none());
    let current = rig.discovery(A);
    rig.reply(A, &current, inventory("new", "new"));
    rig.button("Probe all");
    let active = rig.request(A, "probe", Some("--all"));
    rig.reply(A, &retired, probe(&["saved-1", "saved-2"]));
    assert!(rig.requests().is_empty());
    rig.reply(A, &active, probe(&["saved-1", "saved-2"]));
    let stale_list = rig.discovery(A);

    // Even when no missing-id frame is painted, a changed endpoint
    // invalidates the previous owner's inventory and queued readback.
    rig.app
        .bridge
        .as_mut()
        .unwrap()
        .machines
        .last_mut()
        .unwrap()
        .target = Some("replacement.invalid".into());
    rig.settle();
    let replacement = rig.discovery(A);
    rig.reply(A, &replacement, inventory("replacement", "second"));
    rig.reply(A, &stale_list, inventory("stale", "stale"));
    rig.visible("herdr replacement");
    assert!(rig.label_y("herdr stale").is_none());
    rig.button("Probe");
    rig.request(A, "probe", Some("saved-1"));
}
