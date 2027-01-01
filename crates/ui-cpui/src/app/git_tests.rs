//! #1753: exercise the product panel with pointer input, not surface actions.
//! Only the reply documents are replayed. The no-resolver hub cannot execute
//! plugins for this synthetic remote; its refusals stay in the wire log.

use super::*;
use cpui::accesskit::Role;
use cpui::{Context, Offscreen};
use herdr_bridge::client_session::SessionHubOptions;
use herdr_bridge::machines::SavedMachine;
use herdr_bridge::plugins::{PluginCallRequest, PluginExecOptions, PluginExecOutcome, PluginHost};
use protocol_codec::ClientFrame;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::AtomicUsize;

const HOST: &str = "git-fixture-remote";
const PANE: &str = "w1:p1";
const CONTRACT: &str = "herdr-plugins.git/v1";
const ROOT: &str = "/fixture/repo";

/// Minimal projections of the seven v0.7.0 captures. When explicitly
/// requested, replay the supplied documents instead; never expose the
/// capture machine's directory names in the rendered frames.
fn document(name: &str) -> Value {
    if let Some(dir) = std::env::var_os("HOXAY_GIT_EVIDENCE_DIR") {
        let path = PathBuf::from(dir).join(format!("{name}.json"));
        let mut doc: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(doc["contract"], CONTRACT);
        if name == "capability" {
            assert_eq!(doc["version"], "0.7.0");
        } else {
            assert_eq!(doc["pane_id"], PANE);
            if let Some(repo) = doc.get_mut("repo") {
                repo["root"] = json!(ROOT);
                repo["git_dir"] = json!(format!("{ROOT}/.git"));
                repo["git_common_dir"] = json!(format!("{ROOT}/.git"));
            }
            if let Some(root) = doc.get_mut("repo_root") {
                *root = json!(ROOT);
            }
        }
        return doc;
    }
    match name {
        "capability" => json!({
            "contract": CONTRACT, "plugin": "rebuildup.git", "version": "0.7.0",
            "commands": ["capability", "status", "files", "diff", "log", "compare", "stage",
                "unstage", "commit", "branch", "upstream", "fetch", "push", "remote", "pr",
                "issue", "project"],
            "read_only": false,
            "mutation_commands": ["stage", "unstage", "commit", "branch", "upstream", "fetch",
                "push", "pr", "issue"]
        }),
        "status" | "clean-status" => json!({
            "contract": CONTRACT, "command": "status", "pane_id": PANE,
            "repo": {"root": ROOT, "git_dir": format!("{ROOT}/.git"),
                "git_common_dir": format!("{ROOT}/.git"), "bare": false},
            "branch": {"name": "master", "detached": false, "upstream": null,
                "ahead": null, "behind": null},
            "changes": {"staged": 0, "unstaged": if name == "status" { 1 } else { 0 },
                "untracked": 0, "conflicted": 0},
            "warnings": []
        }),
        "files" | "clean-files" => {
            let mut files = Vec::new();
            if name == "files" {
                files.push(json!({
                    "path": "note.txt", "oldPath": null, "index": " ", "worktree": "M",
                    "kind": "modified", "staged": false, "unstaged": true, "binary": false
                }));
            }
            json!({
                "contract": CONTRACT, "command": "files", "pane_id": PANE,
                "repo_root": ROOT, "pathspec": [], "files": files
            })
        }
        "diff" | "refresh" => {
            let (index, line) = if name == "diff" {
                ("294186e", "after")
            } else {
                ("a177fcc", "changed again")
            };
            let output = format!(
                "diff --git a/note.txt b/note.txt\nindex 90be1f3..{index} 100644\n\
                 --- a/note.txt\n+++ b/note.txt\n@@ -1 +1 @@\n-before\n+{line}\n"
            );
            json!({
                "contract": CONTRACT, "command": "diff", "pane_id": PANE,
                "repo_root": ROOT, "staged": false, "stat": false, "revisions": [],
                "format": "patch", "output": output, "paths": ["note.txt"],
                "truncated": false, "bytes": output.len()
            })
        }
        _ => panic!("unknown Git fixture: {name}"),
    }
}

struct Rig {
    app: ProductApp,
    cx: Context,
    window: Offscreen,
    sent: Rc<RefCell<Vec<ClientFrame>>>,
    seen: HashSet<String>,
}

impl Rig {
    fn new() -> Self {
        let mut bridge = BridgeHost::isolated_for_test();
        // Replace the registry before the very first frame. A `machines`
        // server frame would synthesize a local host and enable real discovery.
        bridge.machines = serde_json::from_value(json!([
            {"id": HOST, "label": "Git fixture", "status": "online"}
        ]))
        .unwrap();
        // No cwd: the independent workspace badge reader must not issue
        // a status that could satisfy the surface's request expectation.
        bridge.snapshots.insert(
            HOST.into(),
            serde_json::from_value(json!({
                "focused_workspace_id": "w1", "focused_tab_id": "t1", "focused_pane_id": PANE,
                "workspaces": [{"workspace_id": "w1", "active_tab_id": "t1"}],
                "tabs": [{"workspace_id": "w1", "tab_id": "t1", "label": "Fixture tab"}],
                "panes": [
                    {"workspace_id": "w1", "tab_id": "t1", "pane_id": "w1:p2", "focused": false},
                    {"workspace_id": "w1", "tab_id": "t1", "pane_id": PANE, "focused": true}
                ]
            }))
            .unwrap(),
        );
        let sent = bridge.record_client_frames();
        let fonts = crate::tokens::product_fonts();
        let mut app = ProductApp::with_shell(
            fonts.clone(),
            crate::shell::ShellView::new_for_test(),
            Arc::new(Mutex::new(Forensics::new(None))),
        );
        app.first_frame = true;
        app.bridge = Some(bridge);
        app.router.navigate(&Router::workspace_hash(HOST, "w1"));
        let mut theme = crate::story_app::cpui_theme(true);
        theme.motion = 0.0;
        let mut rig = Self {
            app,
            cx: Context::new(theme),
            window: Offscreen::with_fonts(1440.0, 900.0, 1.0, &fonts).unwrap(),
            sent,
            seen: HashSet::new(),
        };
        rig.settle();
        assert_eq!(rig.app.shell.machine(), HOST);
        rig.answer(&[]);
        rig
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.frame(&mut self.window, &mut self.app);
        }
    }

    fn click(&mut self, role: Role, label: &str) {
        let rect = self
            .cx
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, n)| {
                n.role() == role && !n.is_disabled() && n.label().map(str::trim) == Some(label)
            })
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("missing enabled {role:?}: {label}"));
        let point = (
            (rect.x0 + rect.x1) as f32 / 2.0,
            (rect.y0 + rect.y1) as f32 / 2.0,
        );
        assert!((0.0..1440.0).contains(&point.0) && (0.0..900.0).contains(&point.1));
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

    /// Match the complete batch of decoded Git calls, including the two
    /// parallel mount reads. An extra call (including any mutation), a
    /// missing call or a reused correlation ID must fail before replay.
    fn answer(&mut self, expected: &[(&str, &str)]) {
        let mut requests = HashMap::new();
        for frame in self.sent.borrow_mut().drain(..) {
            let ClientFrame::PluginCall {
                machine,
                plugin,
                id,
                command,
                args,
                stdin,
                ..
            } = frame
            else {
                continue;
            };
            assert_eq!(machine.as_deref(), Some(HOST));
            if plugin != "rebuildup.git" {
                assert!(!id.starts_with("surf-git-"));
                continue;
            }
            assert!(id.starts_with("surf-git-") && self.seen.insert(id.clone()));
            assert!(stdin.is_none());
            let argv: &[&str] = match command.as_str() {
                "capability" => &[],
                "status" | "files" => &[PANE],
                "diff" => &[PANE, "--path", "note.txt", "--max-bytes", "524288"],
                _ => panic!("unexpected Git command: {command}"),
            };
            assert_eq!(args.unwrap_or_default(), argv, "{command}");
            assert!(requests.insert(command, id).is_none(), "duplicate read");
        }
        assert_eq!(requests.len(), expected.len(), "{expected:?}: {requests:?}");
        for &(command, name) in expected {
            let id = requests
                .remove(command)
                .unwrap_or_else(|| panic!("missing {command}"));
            self.app
                .bridge
                .as_mut()
                .unwrap()
                .inject_server_frame_for_test(json!({
                    "type": "rpc_result", "machine": HOST, "id": id, "ok": true,
                    "result": document(name)
                }));
        }
        if !expected.is_empty() {
            self.settle();
        }
    }

    fn listing(&mut self, clean: bool) {
        let status = if clean { "clean-status" } else { "status" };
        let files = if clean { "clean-files" } else { "files" };
        self.answer(&[("capability", "capability"), ("status", status)]);
        self.answer(&[("files", files)]);
    }

    fn visible(&self, text: &str) -> bool {
        self.cx.accessibility().nodes.into_iter().any(|(_, n)| {
            n.role() == Role::Label
                && n.value() == Some(text)
                && n.bounds().is_some_and(|r| {
                    r.x0 >= 900.0
                        && r.x0 < 1440.0
                        && r.y0 >= 52.0
                        && r.y0 < 900.0
                        && r.x1 > r.x0
                        && r.y1 > r.y0
                })
        })
    }

    fn capture(&self, state: &str) {
        let Some(dir) = std::env::var_os("HOXAY_GIT_CAPTURE_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        assert!(
            dir.is_absolute() && dir.is_dir(),
            "provide an existing scratch directory"
        );
        let frame = self.window.snapshot();
        let image = image::RgbaImage::from_fn(frame.width, frame.height, |x, y| {
            let [a, r, g, b] = frame.pixels[(y * frame.width + x) as usize].to_be_bytes();
            image::Rgba([r, g, b, a])
        });
        image
            .save(dir.join(format!("source-control-{state}.png")))
            .unwrap();
    }
}

#[test]
fn source_control_pointer_reads_selected_pane_refreshes_diff_and_returns_to_clean() {
    let mut rig = Rig::new();
    rig.click(Role::Button, "Toggle right panel");
    rig.click(Role::Button, "Add surface");
    rig.answer(&[]);
    rig.click(Role::MenuItem, "Source Control");
    rig.listing(false);
    assert!(rig.visible("1 changed") && rig.visible("Unstaged") && rig.visible("note.txt"));
    rig.answer(&[]);
    rig.capture("list");

    // The wire index column is a space; trim only outer whitespace in the
    // accessible name, retaining both the status and filename assertion.
    rig.click(Role::Button, "M note.txt");
    rig.answer(&[("diff", "diff")]);
    assert!(rig.visible("-before") && rig.visible("+after"));
    rig.answer(&[]);
    rig.capture("diff");

    rig.click(Role::Button, "Refresh");
    rig.listing(false);
    rig.answer(&[("diff", "refresh")]);
    assert!(rig.visible("+changed again") && !rig.visible("+after"));
    rig.answer(&[]);
    rig.capture("refreshed");

    rig.click(Role::Button, "Back to changes");
    rig.answer(&[]);
    assert!(rig.visible("Unstaged") && rig.visible("note.txt") && !rig.visible("+changed again"));
    rig.click(Role::Button, "Refresh");
    rig.listing(true);
    rig.answer(&[]);
    assert!(rig.visible("0 changed") && rig.visible("No changes") && !rig.visible("note.txt"));
    assert!(!rig.cx.accessibility().nodes.iter().any(|(_, n)| {
        n.role() == Role::Button && n.label() == Some("Commit") && !n.is_disabled()
    }));
    rig.capture("clean");
}

#[derive(Default)]
struct GitHost(AtomicUsize);

impl PluginHost for GitHost {
    fn exec(&self, argv: &[String], _: &PluginExecOptions) -> PluginExecOutcome {
        let doc = if argv
            .windows(3)
            .any(|w| w == ["plugin", "list", "--json"])
        {
            json!({
                "id": "fixture",
                "result": {
                    "plugins": [{
                        "plugin_id": "rebuildup.git",
                        "enabled": true,
                        "name": "Git",
                        "version": "0.7.0",
                        "plugin_root": "/plugins/git"
                    }]
                }
            })
        } else {
            match argv.get(1).map(String::as_str) {
                Some("capability") => document("capability"),
                Some("status") => document("status"),
                Some("diff") => document(
                    if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                        "diff"
                    } else {
                        "refresh"
                    },
                ),
                _ => panic!("unexpected fixture command {argv:?}"),
            }
        };
        PluginExecOutcome {
            code: Some(0),
            stdout: doc.to_string(),
            stderr: String::new(),
            timed_out: false,
            cancelled: false,
            error: None,
        }
    }
}

#[test]
fn manual_refresh_reloads_a_warm_bridge_diff_without_waiting_for_ttl() {
    let host = Arc::new(GitHost::default());
    let fixture = host.clone();
    let mut bridge = BridgeHost::with_test_hub(SessionHubOptions {
        list_machines: Some(Arc::new(|| {
            vec![SavedMachine {
                id: HOST.into(),
                label: "Fixture".into(),
                target: "fixture".into(),
                session: "test".into(),
                enabled: true,
            }]
        })),
        run_herdr: Some(Arc::new(|_, _| panic!("no registry writes"))),
        plugin_host: Some(Arc::new(move |machine| {
            assert_eq!(machine, HOST);
            Some(fixture.clone() as Arc<dyn PluginHost>)
        })),
        ..Default::default()
    });
    bridge.machines =
        serde_json::from_value(json!([{"id": HOST, "status": "online"}])).unwrap();
    bridge.snapshots.insert(
        HOST.into(),
        serde_json::from_value(json!({
            "panes": [{"pane_id": PANE, "workspace_id": "w1"}]
        }))
        .unwrap(),
    );
    let mut data = crate::surface_data::SurfaceDataHost::new();
    data.ensure_git_surface(&bridge, HOST, Some("w1"), PANE, 100);
    let request = PluginCallRequest {
        plugin: "rebuildup.git".into(),
        command: "diff".into(),
        args: Some(
            [PANE, "--path", "note.txt", "--max-bytes", "524288"]
                .map(str::to_owned)
                .to_vec(),
        ),
        stdin: None,
        timeout_ms: None,
    };
    let read = || bridge.hub().plugins().call(HOST, &request).unwrap();
    assert_eq!(read()["output"], document("diff")["output"]);
    assert_eq!(read()["output"], document("diff")["output"]);
    assert_eq!(host.0.load(Ordering::SeqCst), 1);
    data.git_action(&bridge, HOST, PANE, "click:Refresh:git", 500);
    assert_eq!(read()["output"], document("refresh")["output"]);
    assert_eq!(host.0.load(Ordering::SeqCst), 2);
}
