//! #1381: ProductApp pointer → decoded client frames → injected server
//! reply → painted labels for the Projects registry surface (#1791).
//! Mirrors the machines/git harness: the isolated hub resolves the
//! synthetic remotes to `machine_unavailable` wire-log refusals, and
//! replies arrive only through `inject_server_frame_for_test`.

use super::*;
use cpui::accesskit::Role;
use cpui::{Context, Offscreen};
use protocol_codec::ClientFrame;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

const A: &str = "projects-fixture-a";
const B: &str = "projects-fixture-b";
const PLUGIN: &str = "rebuildup.projects";

struct Rig {
    app: ProductApp,
    cx: Context,
    window: Offscreen,
    sent: Rc<RefCell<Vec<ClientFrame>>>,
    /// Frames drained by `take` that did not match the predicate yet —
    /// every one of them is still an unanswered request the test owes
    /// a reply to (or an unrelated frame that must never match).
    held: Vec<ClientFrame>,
}

impl Rig {
    fn new() -> Self {
        let mut bridge = BridgeHost::isolated_for_test();
        // Replace the registry before the first frame: a `machines`
        // server frame would synthesize a local host and enable real
        // local plugin discovery. Both remotes have no resolver.
        bridge.machines = serde_json::from_value(json!([
            {"id": A, "label": "Projects fixture", "status": "online"},
            {"id": B, "label": "Projects fixture", "status": "online"}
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
            held: Vec::new(),
        };
        rig.visit(A, "w1");
        // `initSessions` fires its plugin_list gate for every online
        // machine once, surface or not. This fixture has no sessions
        // plugin anywhere, so each gate settles as not-installed.
        rig.settle_sessions_discovery();
        rig
    }

    fn settle_sessions_discovery(&mut self) {
        for _ in 0..8 {
            let Some(frame) = self.take_opt(|f| {
                matches!(f, ClientFrame::PluginList { id, .. }
                    if id.starts_with("surf-sessions-list-"))
            }) else {
                break;
            };
            let (id, machine) = frame_ids(&frame);
            self.reply(&machine, &id, json!({"plugins": []}));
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

    fn frames(&mut self) -> Vec<ClientFrame> {
        let mut out = std::mem::take(&mut self.held);
        out.extend(self.sent.borrow_mut().drain(..));
        out
    }

    fn take_opt(&mut self, pred: impl Fn(&ClientFrame) -> bool) -> Option<ClientFrame> {
        let mut frames = self.frames();
        let pos = frames.iter().position(pred)?;
        let frame = frames.remove(pos);
        self.held = frames;
        Some(frame)
    }

    fn take(&mut self, pred: impl Fn(&ClientFrame) -> bool) -> ClientFrame {
        self.take_opt(pred)
            .unwrap_or_else(|| panic!("missing expected client frame"))
    }

    /// Next `plugin_list` gate frame for the projects surface.
    fn plugin_list(&mut self, machine: &str) -> String {
        let frame = self.take(|f| {
            matches!(f, ClientFrame::PluginList { id, machine: m, .. }
                if id.starts_with("surf-projects-") && m.as_deref() == Some(machine))
        });
        frame_ids(&frame).0
    }

    /// Next `plugin_call` for `rebuildup.projects`; returns the
    /// correlation id and the decoded argv.
    fn call(&mut self, machine: &str, command: &str) -> (String, Vec<String>) {
        let frame = self.take(|f| {
            matches!(f, ClientFrame::PluginCall {
                machine: m, plugin, command: c, ..
            } if m.as_deref() == Some(machine) && plugin == PLUGIN && c == command)
        });
        let (id, _) = frame_ids(&frame);
        let ClientFrame::PluginCall { args, .. } = frame else {
            unreachable!()
        };
        (id, args.unwrap_or_default())
    }

    fn reply(&mut self, machine: &str, id: &str, result: Value) {
        self.app
            .bridge
            .as_mut()
            .unwrap()
            .inject_server_frame_for_test(json!({
                "type": "rpc_result", "machine": machine, "id": id, "ok": true, "result": result
            }));
        self.settle();
    }

    fn click(&mut self, role: Role, label: &str, index: usize) {
        let mut targets: Vec<_> = self
            .cx
            .accessibility()
            .nodes
            .into_iter()
            .filter(|(_, node)| {
                node.role() == role && !node.is_disabled() && node.label() == Some(label)
            })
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

    /// Session/project rows carry a composite accessible name; match
    /// on a unique substring instead of reconstructing the whole
    /// `textContent` label.
    fn click_contains(&mut self, role: Role, needle: &str) {
        let mut targets: Vec<_> = self
            .cx
            .accessibility()
            .nodes
            .into_iter()
            .filter(|(_, node)| {
                node.role() == role
                    && !node.is_disabled()
                    && node.label().is_some_and(|label| label.contains(needle))
            })
            .filter_map(|(_, node)| node.bounds())
            .collect();
        targets.sort_by(|a, b| a.y0.total_cmp(&b.y0));
        assert_eq!(
            targets.len(),
            1,
            "expected one {role:?} containing {needle}"
        );
        let rect = targets[0];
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

    fn has_button(&self, label: &str) -> bool {
        self.cx
            .accessibility()
            .nodes
            .into_iter()
            .any(|(_, n)| n.role() == Role::Button && !n.is_disabled() && n.label() == Some(label))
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
}

fn frame_ids(frame: &ClientFrame) -> (String, String) {
    match frame {
        ClientFrame::PluginList { id, machine, .. }
        | ClientFrame::PluginCall { id, machine, .. } => {
            (id.clone(), machine.clone().unwrap_or_default())
        }
        _ => panic!("not a plugin registry frame"),
    }
}

fn plugins_doc() -> Value {
    json!({"plugins": [{
        "plugin_id": "rebuildup.projects", "plugin_root": "/iso/projects", "enabled": true
    }]})
}

fn capability_doc() -> Value {
    json!({
        "contract": "herdr-plugins.projects/v1",
        "commands": ["list", "show", "repos", "settings"],
        "mutation_commands": []
    })
}

fn projects_list_doc() -> Value {
    json!({"command": "list", "projects": [
        {"id": "alpha", "title": "Alpha"},
        {"id": "beta", "title": "Beta", "repos": [{"root": "/beta-r"}]}
    ]})
}

fn show_doc(id: &str, title: &str) -> Value {
    json!({"command": "show", "project": {"id": id, "title": title}})
}

fn repos_doc(id: &str, repos: Value) -> Value {
    json!({"command": "repos list", "project_id": id, "repos": repos, "skipped": []})
}

fn settings_doc(id: &str, settings: Value) -> Value {
    json!({"command": "settings", "op": "get", "project": id, "settings": settings})
}

/// plugin_list → capability → list, asserting the decoded argv at
/// every hop. Returns after the list reply lands.
impl Rig {
    fn mount(&mut self, machine: &str, list_args: &[&str], list: Value) {
        let id = self.plugin_list(machine);
        self.reply(machine, &id, plugins_doc());
        let (id, args) = self.call(machine, "capability");
        assert!(args.is_empty(), "capability argv: {args:?}");
        self.reply(machine, &id, capability_doc());
        let (id, args) = self.call(machine, "list");
        assert_eq!(args, list_args, "list argv");
        self.reply(machine, &id, list);
    }

    /// The three detail reads a selection issues: `show`, `repos`,
    /// `settings` — each returns (correlation id, decoded argv).
    fn detail_reads(&mut self, machine: &str) -> [(String, Vec<String>); 3] {
        [
            self.call(machine, "show"),
            self.call(machine, "repos"),
            self.call(machine, "settings"),
        ]
    }
}

#[test]
fn projects_pointer_mount_select_detail_refresh_and_remount() {
    let mut rig = Rig::new();
    rig.add("Projects");
    rig.mount(A, &[], projects_list_doc());
    assert!(rig.has_button("Alpha (alpha)"));
    assert!(rig.has_button("Beta (beta)"));

    // Select Alpha → show/repos/settings reads with the project id.
    rig.click_contains(Role::Button, "(alpha)");
    let reads = rig.detail_reads(A);
    assert_eq!(reads[0].1, ["alpha"], "show argv");
    assert_eq!(reads[1].1, ["list", "alpha"], "repos argv");
    assert_eq!(reads[2].1, ["get", "alpha"], "settings argv");
    rig.reply(A, &reads[0].0, show_doc("alpha", "Alpha"));
    rig.reply(
        A,
        &reads[1].0,
        repos_doc(
            "alpha",
            json!([{"root": "/alpha-r", "branch": "main", "remote": "origin",
                    "has_submodules": false}]),
        ),
    );
    rig.reply(
        A,
        &reads[2].0,
        settings_doc("alpha", json!({"display.title": "Alpha Project"})),
    );
    rig.visible("/alpha-r");
    rig.visible("main · origin");
    rig.visible("display.title");
    rig.visible("Alpha Project");

    // Refresh re-issues the whole chain and re-reads the preserved
    // selection — nothing is served from the stale registry.
    rig.button("Refresh projects");
    rig.mount(A, &[], projects_list_doc());
    let reads = rig.detail_reads(A);
    assert_eq!(reads[0].1, ["alpha"]);
    assert_eq!(reads[1].1, ["list", "alpha"]);
    assert_eq!(reads[2].1, ["get", "alpha"]);
    rig.reply(A, &reads[0].0, show_doc("alpha", "Alpha"));
    rig.reply(A, &reads[1].0, repos_doc("alpha", json!([])));
    rig.reply(A, &reads[2].0, settings_doc("alpha", json!({})));
    rig.visible("No repos");

    // Show archived flips the list argv to --all. Alpha drops out of
    // the filtered list, so the selection clears and no detail reads
    // re-issue; the archived row paints once the list lands.
    rig.click(Role::Button, "Show archived", 0);
    rig.mount(
        A,
        &["--all"],
        json!({"command": "list", "projects": [
            {"id": "gamma", "title": "Gamma", "archived": true}
        ]}),
    );
    assert!(rig.has_button("Gamma (gamma)"));
    assert!(!rig.has_button("Alpha (alpha)"));

    // A foreign-host result cannot consume A's pending detail reads.
    rig.click_contains(Role::Button, "(gamma)");
    let stale = rig.detail_reads(A);
    assert_eq!(stale[0].1, ["gamma"], "show argv");
    assert_eq!(stale[1].1, ["list", "gamma"], "repos argv");
    assert_eq!(stale[2].1, ["get", "gamma"], "settings argv");
    rig.app
        .bridge
        .as_mut()
        .unwrap()
        .inject_server_frame_for_test(json!({
            "type": "rpc_result", "machine": B, "id": stale[1].0,
            "ok": true,
            "result": repos_doc("gamma", json!([{"root": "/stale-r"}]))
        }));
    rig.settle();
    assert!(rig.label_y("/stale-r").is_none());

    // Switch machines with A's detail reads still unanswered: the A
    // registry and its pending calls must be dropped, not adopted by B.
    rig.visit(B, "w1");
    rig.add("Projects");
    let id = rig.plugin_list(B);
    rig.reply(B, &id, json!({"plugins": []}));
    rig.visible("projects plugin not installed");
    assert!(rig.sent.borrow().is_empty());
    // Other surfaces' plugin discovery (`plugin_list`) and the machine
    // switch handshake (`machine_select`) legitimately stay unanswered; the
    // contract under test is that every plugin_call we issued was consumed.
    assert!(
        rig.held.iter().all(|f| matches!(
            f,
            ClientFrame::PluginList { .. } | ClientFrame::MachineSelect { .. }
        )),
        "unexpected unanswered frames: {:?}",
        rig.held
            .iter()
            .map(|f| serde_json::to_value(f).unwrap())
            .collect::<Vec<_>>()
    );
}
