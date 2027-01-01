//! #1381: ProductApp pointer → decoded client frames → injected server
//! reply → painted labels for the Sessions surface (#1790). The
//! session_mutation unit tests drive `sessions_action` event strings
//! against the rendered fixture; this mounts the real ProductApp and
//! clicks through the a11y tree instead.

use super::*;
use cpui::accesskit::Role;
use cpui::{Context, Offscreen};
use protocol_codec::ClientFrame;
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;

const A: &str = "sessions-fixture-a";
const PLUGIN: &str = "rebuildup.sessions";

struct Rig {
    app: ProductApp,
    cx: Context,
    window: Offscreen,
    sent: Rc<RefCell<Vec<ClientFrame>>>,
    /// Frames drained by `take` that did not match the predicate yet —
    /// every one of them is still an unanswered request the test owes
    /// a reply to.
    held: Vec<ClientFrame>,
}

impl Rig {
    fn new() -> Self {
        let mut bridge = BridgeHost::isolated_for_test();
        // A single synthetic remote: no resolver, no session, no
        // connect factory — the hub's refusals stay in the wire log.
        bridge.machines = serde_json::from_value(json!([
            {"id": A, "label": "Sessions fixture", "status": "online"}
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
        // `initSessions` fires its plugin_list gate on the online
        // transition, surface or not — answer the whole read chain so
        // the store reaches `ready` before the surface mounts.
        rig.sessions_roundtrip(A, sessions_list_doc());
        rig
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

    /// Next sessions `plugin_list` gate frame (`surf-sessions-list-*`).
    fn plugin_list(&mut self, machine: &str) -> String {
        let frame = self.take(|f| {
            matches!(f, ClientFrame::PluginList { id, machine: m, .. }
                if id.starts_with("surf-sessions-list-") && m.as_deref() == Some(machine))
        });
        frame_ids(&frame).0
    }

    /// Next `plugin_call` for `rebuildup.sessions`; returns the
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

    /// Session rows carry a composite accessible name (status + short
    /// id + origin + counts + time); match on the unique session id
    /// substring instead of reconstructing the whole `textContent`.
    fn click_row(&mut self, session_id: &str) {
        self.click_contains(Role::Button, session_id);
    }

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
        "plugin_id": "rebuildup.sessions", "plugin_root": "/iso/sessions", "enabled": true
    }]})
}

fn capability_doc() -> Value {
    json!({
        "contract": "herdr-plugins.session/v1",
        "version": "1",
        "commands": ["capability", "list", "show", "fork", "close"],
        "mutation_commands": ["fork", "close"]
    })
}

fn session_row(id: &str, status: &str, revision: u64) -> Value {
    json!({
        "id": id, "status": status, "revision": revision, "origin": "fixture",
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-02T03:04:00Z",
        "bindings": 0, "executions": 0
    })
}

fn sessions_list_doc() -> Value {
    json!({
        "contract": "herdr-plugins.session/v1",
        "sessions": [session_row("s-alpha", "active", 4), session_row("s-beta", "active", 2)],
        "total": 2
    })
}

fn sessions_list_after_close() -> Value {
    json!({
        "contract": "herdr-plugins.session/v1",
        "sessions": [
            session_row("s-alpha", "closed", 5),
            session_row("s-beta", "active", 2),
            session_row("s-child", "active", 1)
        ],
        "total": 3
    })
}

fn show_doc(id: &str, status: &str, revision: u64) -> Value {
    json!({
        "contract": "herdr-plugins.session/v1",
        "session": {
            "id": id, "status": status, "revision": revision, "origin": "fixture",
            "objective": {"refs": [], "note": null},
            "bindings": [], "executions": [], "external_refs": [],
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-02T03:04:00Z"
        }
    })
}

fn show_child_doc() -> Value {
    let mut doc = show_doc("s-child", "active", 1);
    doc["session"]["parent"] = json!({"session_id": "s-beta", "relationship": "fork"});
    doc
}

impl Rig {
    /// plugin_list gate → capability → list, asserting the decoded
    /// argv at every hop. This is both the mount chain and the
    /// post-mutation `refresh_sessions_now` readback.
    fn sessions_roundtrip(&mut self, machine: &str, list: Value) {
        let id = self.plugin_list(machine);
        self.reply(machine, &id, plugins_doc());
        let (id, args) = self.call(machine, "capability");
        assert!(args.is_empty(), "capability argv: {args:?}");
        self.reply(machine, &id, capability_doc());
        let (id, args) = self.call(machine, "list");
        assert_eq!(args, ["--limit", "500"], "list argv");
        self.reply(machine, &id, list);
    }

    /// Expand a row and answer its lazy `show` detail read.
    fn expand(&mut self, machine: &str, session_id: &str, doc: Value) {
        self.click_row(session_id);
        let (id, args) = self.call(machine, "show");
        assert_eq!(args, [session_id], "show argv");
        self.reply(machine, &id, doc);
    }
}

#[test]
fn sessions_pointer_expand_close_and_fork_verify_against_readback() {
    let mut rig = Rig::new();
    rig.add("Sessions");
    // Both list rows paint from the store the mount chain filled.
    rig.click_contains(Role::Button, "s-alpha");
    // Expansion issues the lazy `show` read for the row id.
    let (id, args) = rig.call(A, "show");
    assert_eq!(args, ["s-alpha"], "show argv");
    rig.reply(A, &id, show_doc("s-alpha", "active", 4));

    // Close dialog → CAS-guarded `close` argv on the wire.
    rig.button("Close");
    rig.button("Close session");
    let (id, args) = rig.call(A, "close");
    assert_eq!(args, ["s-alpha", "--expected-revision", "4"], "close argv");
    rig.reply(A, &id, json!({}));

    // The ack is not proof: a `show` readback plus a list refresh
    // must confirm `closed` at a newer revision before the UI claims it.
    let (id, args) = rig.call(A, "show");
    assert_eq!(args, ["s-alpha"], "readback show argv");
    rig.reply(A, &id, show_doc("s-alpha", "closed", 5));
    rig.sessions_roundtrip(A, sessions_list_after_close());
    rig.visible("Closed s-alpha · rev 5");

    // Fork on the second row: default relationship rides the argv,
    // the ack names the child, and only the child's `show` verifies.
    rig.expand(A, "s-beta", show_doc("s-beta", "active", 2));
    rig.button("Fork");
    rig.button("Fork session");
    let (id, args) = rig.call(A, "fork");
    assert_eq!(args, ["s-beta", "--relationship", "fork"], "fork argv");
    rig.reply(A, &id, json!({"session": {"id": "s-child"}}));
    let (id, args) = rig.call(A, "show");
    assert_eq!(args, ["s-child"], "fork readback show argv");
    rig.reply(A, &id, show_child_doc());
    rig.sessions_roundtrip(A, sessions_list_after_close());
    rig.visible("Forked s-child · rev 1");

    // Manual refresh re-issues the whole gate chain; rows repaint.
    rig.button("Refresh sessions");
    rig.sessions_roundtrip(A, sessions_list_after_close());
    rig.click_contains(Role::Button, "s-beta");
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
