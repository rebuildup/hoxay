//! Accessibility coverage for editable text (issue #1204): text inputs
//! expose their value as a `TextRun` child with per-character lengths
//! and report the editor selection as `text_selection` — the accesskit
//! data platform adapters turn into `AXSelectedText` /
//! `AXSelectedTextRange` — and `Action::SetTextSelection` writes a
//! selection back into the editor. Before this, cpui inputs offered
//! only `SetValue`, so VoiceOver range reading and AX-driven selection
//! (select-all, type-over) had no path but synthetic keystrokes.

use cpui::accesskit::{
    Action, ActionData, ActionRequest, Node, NodeId, Role, TextPosition, TextSelection, TreeId,
};
use cpui::{App, Context, Offscreen, Theme, Ui};

#[derive(Default)]
struct Form {
    name: String,
    secret: String,
    bio: String,
    read_only: bool,
}

impl App for Form {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.text_input(&mut self.name)
            .when(self.read_only, |input| input.read_only());
        ui.text_input(&mut self.secret).password();
        ui.textarea(&mut self.bio);
    }
}

struct Rig {
    ctx: Context,
    app: Form,
}

impl Rig {
    fn new(app: Form) -> Rig {
        let mut rig = Rig {
            ctx: Context::new(Theme::light()),
            app,
        };
        let mut target = Offscreen::new(400.0, 300.0, 1.0).unwrap();
        rig.frame(&mut target);
        rig.frame(&mut target);
        rig
    }

    fn frame(&mut self, target: &mut Offscreen) {
        self.ctx.frame(target, &mut self.app);
    }

    fn nodes(&self) -> Vec<(NodeId, Node)> {
        self.ctx.accessibility().nodes
    }

    fn find(&self, role: Role) -> (NodeId, Node) {
        self.nodes()
            .into_iter()
            .find(|(_, n)| n.role() == role)
            .unwrap_or_else(|| panic!("no {role:?} node"))
    }

    /// The TextRun child of the first node with `role`, with the run's
    /// own node record.
    fn text_run(&self, role: Role) -> (NodeId, Node, Node) {
        let (_, input) = self.find(role);
        let run_id = input
            .text_selection()
            .unwrap_or_else(|| panic!("{role:?} has no text_selection"))
            .anchor
            .node;
        let run = self
            .nodes()
            .into_iter()
            .find(|(id, _)| *id == run_id)
            .map(|(_, n)| n)
            .expect("text_selection points at a missing node");
        (run_id, input, run)
    }
}

/// Editable inputs expose their text as a TextRun child with
/// per-character lengths, and the editor's selection as
/// `text_selection` — anchor the stable end, caret the focus end.
#[test]
fn text_inputs_expose_textruns_and_selection() {
    let rig = Rig::new(Form {
        name: "aéb😀".into(),
        secret: "秘密".into(),
        bio: "x\ny".into(),
        ..Form::default()
    });

    // Single-line: "aéb😀" is four characters with UTF-8 lengths
    // [1, 2, 1, 4]; the initial caret sits at the end.
    let (_, input, run) = rig.text_run(Role::TextInput);
    let sel = input.text_selection().unwrap();
    assert_eq!(sel.anchor.character_index, 4);
    assert_eq!(sel.focus.character_index, 4);
    assert_eq!(sel.anchor.node, sel.focus.node);
    assert_eq!(run.role(), Role::TextRun);
    assert_eq!(run.value(), Some("aéb😀"));
    assert_eq!(run.character_lengths(), &[1, 2, 1, 4]);

    // Password: the value is masked dots, one selectable character
    // per typed character — "秘密" shows "••" at 3 UTF-8 bytes each.
    let (_, _, run) = rig.text_run(Role::PasswordInput);
    assert_eq!(run.value(), Some("••"));
    assert_eq!(run.character_lengths(), &[3, 3]);

    // Multiline: the newline counts as one character.
    let (_, _, run) = rig.text_run(Role::MultilineTextInput);
    assert_eq!(run.value(), Some("x\ny"));
    assert_eq!(run.character_lengths(), &[1, 1, 1]);

    // The tree stays valid for the platform adapters.
    let update = rig.ctx.accessibility();
    accesskit_consumer::Tree::new(update, true);
}

/// `SetTextSelection` moves the editor's anchor/caret and the next
/// tree reports the new range.
#[test]
fn assistive_technology_sets_text_selection() {
    let mut rig = Rig::new(Form {
        name: "aéb😀".into(),
        ..Form::default()
    });
    let (target_node, input) = rig.find(Role::TextInput);
    let run_node = input.text_selection().unwrap().anchor.node;
    let mut target = Offscreen::new(400.0, 300.0, 1.0).unwrap();
    // Focus first so typed input reaches the editor.
    assert!(rig.ctx.accessibility_action(ActionRequest {
        action: Action::Focus,
        target_tree: TreeId::ROOT,
        target_node,
        data: None,
    }));
    rig.frame(&mut target);
    let accepted = rig.ctx.accessibility_action(ActionRequest {
        action: Action::SetTextSelection,
        target_tree: TreeId::ROOT,
        target_node,
        data: Some(ActionData::SetTextSelection(TextSelection {
            anchor: TextPosition {
                node: run_node,
                character_index: 1,
            },
            focus: TextPosition {
                node: run_node,
                character_index: 3,
            },
        })),
    });
    assert!(accepted);
    rig.frame(&mut target);
    rig.frame(&mut target);

    let (_, input, _) = rig.text_run(Role::TextInput);
    let sel = input.text_selection().unwrap();
    assert_eq!(sel.anchor.character_index, 1);
    assert_eq!(sel.focus.character_index, 3);
    assert_eq!(sel.anchor.node, run_node);
    // The editor itself holds the selection: typing replaces "éb".
    rig.ctx.input.text.push('X');
    rig.frame(&mut target);
    rig.frame(&mut target);
    assert_eq!(rig.app.name, "aX😀");
}

/// Read-only inputs still advertise and accept selection (select and
/// copy keep working) while `SetValue` stays rejected.
#[test]
fn read_only_inputs_accept_text_selection() {
    let mut rig = Rig::new(Form {
        name: "aéb".into(),
        read_only: true,
        ..Form::default()
    });
    let (target_node, input) = rig.find(Role::TextInput);
    assert!(input.supports_action(Action::SetTextSelection));
    assert!(!input.supports_action(Action::SetValue));
    let run_node = input.text_selection().unwrap().anchor.node;
    let mut target = Offscreen::new(400.0, 300.0, 1.0).unwrap();
    let accepted = rig.ctx.accessibility_action(ActionRequest {
        action: Action::SetTextSelection,
        target_tree: TreeId::ROOT,
        target_node,
        data: Some(ActionData::SetTextSelection(TextSelection {
            anchor: TextPosition {
                node: run_node,
                character_index: 0,
            },
            focus: TextPosition {
                node: run_node,
                character_index: 3,
            },
        })),
    });
    assert!(accepted);
    rig.frame(&mut target);
    rig.frame(&mut target);
    let (_, input, _) = rig.text_run(Role::TextInput);
    let sel = input.text_selection().unwrap();
    assert_eq!(sel.anchor.character_index, 0);
    assert_eq!(sel.focus.character_index, 3);
    assert_eq!(rig.app.name, "aéb");
}

/// Selection requests with missing data are rejected, and ordinals
/// past the end clamp to the text length rather than corrupting the
/// cursor.
#[test]
fn text_selection_rejects_bad_requests() {
    let mut rig = Rig::new(Form {
        name: "ab".into(),
        ..Form::default()
    });
    let (target_node, _) = rig.find(Role::TextInput);
    let mut target = Offscreen::new(400.0, 300.0, 1.0).unwrap();
    assert!(!rig.ctx.accessibility_action(ActionRequest {
        action: Action::SetTextSelection,
        target_tree: TreeId::ROOT,
        target_node,
        data: None,
    }));
    rig.frame(&mut target);

    let run_node = rig
        .find(Role::TextInput)
        .1
        .text_selection()
        .unwrap()
        .anchor
        .node;
    assert!(rig.ctx.accessibility_action(ActionRequest {
        action: Action::SetTextSelection,
        target_tree: TreeId::ROOT,
        target_node,
        data: Some(ActionData::SetTextSelection(TextSelection {
            anchor: TextPosition {
                node: run_node,
                character_index: 0,
            },
            focus: TextPosition {
                node: run_node,
                character_index: 99,
            },
        })),
    }));
    rig.frame(&mut target);
    rig.frame(&mut target);
    let (_, input, _) = rig.text_run(Role::TextInput);
    let sel = input.text_selection().unwrap();
    assert_eq!(sel.anchor.character_index, 0);
    assert_eq!(sel.focus.character_index, 2);
    assert_eq!(rig.app.name, "ab");
}
