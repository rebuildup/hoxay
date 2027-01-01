//! Sessions editor: the clicked scope owns the draft and each correlated
//! call. A mutation acknowledgement is not evidence of a new ledger state.

use super::*;
use crate::sessions::{session_detail_from_doc, SessionStage, FORK_RELATIONSHIPS};

/// The display parser defaults a missing revision to zero. A live
/// confirmation needs a revision actually supplied by the plugin and
/// representable without rounding in the store's numeric model.
pub(super) fn observed_session(doc: &Value) -> Option<SessionDetail> {
    let revision = doc.pointer("/session/revision")?.as_f64()?;
    if revision.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&revision) {
        return None;
    }
    session_detail_from_doc(doc)
}

impl SurfaceDataHost {
    pub(super) fn open_session_dialog(&mut self, machine: &str, scope: &str, fork: bool) {
        let Some(ui) = self.sessions_ui.get_mut(scope) else {
            return;
        };
        let Some(id) = &ui.expanded_id else { return };
        let Some(SessionDetailState::Ready { session }) = self.sessions.detail(machine, id) else {
            return;
        };
        if ui.dialog.is_some() || session.id != *id || session.status == "closed" {
            return;
        }
        ui.confirmed = None;
        ui.dialog = Some(SessionsDialog {
            machine: machine.into(),
            session_id: id.clone(),
            revision: session.revision,
            relationship: fork.then(|| FORK_RELATIONSHIPS[0].to_owned()),
            note: String::new(),
            stage: SessionStage::Edit,
            error: None,
            pending: None,
        });
    }

    pub(super) fn sessions_dialog_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        scope: &str,
        event: &str,
    ) {
        let Some(ui) = self.sessions_ui.get_mut(scope) else {
            return;
        };
        let Some(draft) = &mut ui.dialog else { return };
        if draft.machine != machine
            || ui.expanded_id.as_ref() != Some(&draft.session_id)
            || draft.pending.is_some()
        {
            return;
        }
        if event == "click:Cancel" || event == "click:Dismiss" {
            // A mutation may already be applied while its readback is
            // still unconfirmed: drop the cached detail so the next
            // expand refetches instead of trusting the pre-mutation
            // record, matching the invalidation on the verified path.
            if matches!(
                draft.stage,
                SessionStage::Reload | SessionStage::Verify(_) | SessionStage::Unverified
            ) {
                self.sessions.invalidate_detail(machine, &draft.session_id);
            }
            ui.dialog = None;
            return;
        }
        if !draft.editable() {
            match (&draft.stage, event) {
                (SessionStage::Reload, "click:Reload")
                | (SessionStage::Verify(_), "click:Check again") => {
                    self.session_readback(bridge, scope);
                }
                _ => {}
            }
            return;
        }
        if let Some(note) = event.strip_prefix("click:sessions:note:") {
            draft.note = note.to_owned();
            return;
        }
        if let Some(value) = event.strip_prefix("click:sessions:relationship:") {
            if draft.relationship.is_some() && FORK_RELATIONSHIPS.contains(&value) {
                draft.relationship = Some(value.to_owned());
            }
            return;
        }
        let command = draft.command();
        let submit = if draft.relationship.is_some() {
            "click:Fork session"
        } else {
            "click:Close session"
        };
        let confirmed = if draft.stage == SessionStage::Review {
            event == format!("{submit}:{}", draft.revision)
        } else {
            event == submit
        };
        if !confirmed {
            return;
        }
        let state = self.sessions.state(machine);
        if sessions_supports_mutation(state.map(|s| s.capability.as_ref()), command) != Some(true) {
            draft.error = Some(format!("This host does not support {command}."));
            return;
        }
        let id = &draft.session_id;
        let current = matches!(
            self.sessions.detail(machine, id),
            Some(SessionDetailState::Ready { session })
                if session.id == *id && session.revision == draft.revision && session.status != "closed"
        );
        let changed = state
            .and_then(|s| s.sessions.iter().find(|row| row.id == *id))
            .is_some_and(|row| row.revision > draft.revision || row.status == "closed");
        if !current || changed {
            draft.stage = SessionStage::Reload;
            self.session_readback(bridge, scope);
            return;
        }
        // v1 Fork creates a child and does not take --expected-revision.
        // Close is CAS guarded against the exact revision the user saw.
        let note = Some(draft.note.trim());
        let args = match draft.relationship.as_deref() {
            Some(relationship) => sessions_fork_args(id, Some(relationship), note),
            None => sessions_close_args(id, draft.revision, note),
        };
        let target = id.clone();
        if self.sessions_ui.values().any(|ui| {
            ui.dialog.as_ref().is_some_and(|other| {
                other.machine == machine && other.session_id == target && other.pending.is_some()
            })
        }) {
            if let Some(draft) = self.sessions_ui(scope).dialog.as_mut() {
                draft.error = Some("A change to this session is already in progress.".into());
            }
            return;
        }
        self.session_call(bridge, scope, command, args);
    }

    fn session_call(&mut self, bridge: &BridgeHost, scope: &str, command: &str, args: Vec<String>) {
        let id = self.call_id("sessions-mut");
        let Some(draft) = self
            .sessions_ui
            .get_mut(scope)
            .and_then(|u| u.dialog.as_mut())
        else {
            return;
        };
        let spec = PluginCallSpec {
            plugin: SESSIONS_PLUGIN_ID.into(),
            command: command.into(),
            args,
            stdin: None,
            timeout_ms: Some(15_000),
        };
        if let Err(error) = bridge.plugin_call(&draft.machine, spec, &id) {
            draft.error = Some(error);
            return;
        }
        draft.pending = Some(id.clone());
        draft.error = None;
        self.pending.insert(
            id,
            PendingCall::SessionsMutation {
                machine: draft.machine.clone(),
                scope: scope.to_owned(),
            },
        );
    }

    /// Never accept a cached `show` or a list row as proof of a write.
    /// Keep the editor mounted even if the normal list refresh drops its row.
    fn session_readback(&mut self, bridge: &BridgeHost, scope: &str) {
        let Some(draft) = self.sessions_ui.get(scope).and_then(|u| u.dialog.as_ref()) else {
            return;
        };
        let target = match &draft.stage {
            SessionStage::Verify(id) => id,
            SessionStage::Reload => &draft.session_id,
            _ => return,
        };
        let args = session_show_args(target);
        let machine = draft.machine.clone();
        bridge.hub().plugins().invalidate(&machine);
        self.session_call(bridge, scope, "show", args);
        self.refresh_sessions_now(bridge, &machine, self.frame_now_ms);
    }

    pub(super) fn sessions_mutation_result(
        &mut self,
        machine: &str,
        scope: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        let Some(ui) = self.sessions_ui.get_mut(scope) else {
            return;
        };
        let Some(draft) = &mut ui.dialog else { return };
        if draft.machine != machine || draft.pending.as_ref() != Some(&frame.id) {
            return;
        }
        draft.pending = None;
        let reading = matches!(draft.stage, SessionStage::Reload | SessionStage::Verify(_));
        if !frame.ok {
            if !reading
                && matches!(
                    frame.error_code(),
                    Some("stale_revision" | "session_closed")
                )
            {
                draft.stage = SessionStage::Reload;
                self.session_readback(bridge, scope);
            } else {
                draft.error = Some(
                    frame
                        .error_message()
                        .or_else(|| frame.error_code())
                        .unwrap_or("Session request failed.")
                        .into(),
                );
            }
            return;
        }
        let doc = frame.result.as_ref().unwrap_or(&Value::Null);
        if reading {
            let Some(session) = observed_session(doc) else {
                draft.error = Some("Could not read the session record.".into());
                return;
            };
            let target = match &draft.stage {
                SessionStage::Verify(id) => id,
                _ => &draft.session_id,
            };
            if session.id != *target {
                draft.error = Some("The returned session ID did not match.".into());
                return;
            }
            if draft.stage == SessionStage::Reload {
                if session.status == "closed" {
                    draft.stage = SessionStage::Closed;
                } else if session.revision > draft.revision {
                    draft.stage = SessionStage::Review;
                } else {
                    draft.error = Some("A newer revision is not available yet.".into());
                    return;
                }
                draft.revision = session.revision;
            } else {
                let verified = match &draft.relationship {
                    None => session.status == "closed" && session.revision > draft.revision,
                    Some(rel) => session.parent.as_ref().is_some_and(|parent| {
                        parent.session_id == draft.session_id && parent.relationship == *rel
                    }),
                };
                if !verified {
                    draft.error = Some("The latest record does not confirm the change yet.".into());
                    return;
                }
                ui.confirmed = Some(format!(
                    "{} {} · rev {}",
                    if draft.relationship.is_some() {
                        "Forked"
                    } else {
                        "Closed"
                    },
                    session.id,
                    session.revision
                ));
                ui.expanded_id = Some(session.id.clone());
                ui.dialog = None;
            }
            let id = session.id.clone();
            self.sessions.set_detail(
                machine,
                &id,
                SessionDetailState::Ready {
                    session: Box::new(session),
                },
            );
            return;
        }

        // Do not assume the newest list row is our child: another client
        // may have forked concurrently. Missing identity is inconclusive.
        let contract_ok = doc.get("contract").is_none_or(|v| {
            v.as_str()
                .is_some_and(|c| c.starts_with(SESSIONS_CONTRACT_PREFIX))
        });
        let target = if draft.relationship.is_some() {
            doc.pointer("/child/id")
                .or_else(|| doc.get("child_id"))
                .or_else(|| doc.pointer("/session/id"))
                .or_else(|| doc.get("session_id"))
                .or_else(|| doc.get("id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && *id != draft.session_id)
        } else {
            Some(draft.session_id.as_str())
        };
        if let Some(id) = target.filter(|_| contract_ok) {
            draft.stage = SessionStage::Verify(id.to_owned());
            self.session_readback(bridge, scope);
        } else {
            draft.stage = SessionStage::Unverified;
            draft.error =
                Some("Unrecognized mutation result. Check the refreshed session list.".into());
            self.refresh_sessions_now(bridge, machine, self.frame_now_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mount::MountCx;
    use cpui::{accesskit::Role, Key};
    use protocol_codec::ClientFrame;
    use std::{cell::RefCell, rc::Rc};

    // Never use `local`: even a disconnected hub can resolve its local
    // plugin host. This unregistered machine has no resolver or transport.
    const MACHINE: &str = "isolated-session-test";
    const SCOPE: &str = "isolated-session-test\nworkspace";

    struct Rig {
        data: SurfaceDataHost,
        bridge: BridgeHost,
        frames: Rc<RefCell<Vec<ClientFrame>>>,
        cx: MountCx,
    }

    fn record(status: &str, revision: u64) -> Value {
        json!({"session": {"id": "parent", "status": status, "revision": revision}})
    }

    impl Rig {
        fn new() -> Self {
            let mut bridge = BridgeHost::for_test();
            let frames = bridge.record_client_frames();
            let mut data = SurfaceDataHost::new();
            let cap = sessions_capability_from_doc(&json!({
                "contract": "herdr-plugins.session/v1", "version": "1",
                "commands": ["capability","show","list","fork","close"],
                "mutation_commands": ["fork","close"]
            }));
            data.sessions
                .apply_ready(MACHINE, cap.contract.clone(), cap.version.clone(), cap);
            let (rows, total) = sessions_list_from_doc(&json!({
                "sessions": [record("active", 4)["session"]], "total": 1
            }))
            .unwrap();
            data.sessions.apply_list_ok(MACHINE, rows, total, "", "");
            let mut rig = Self {
                data,
                bridge,
                frames,
                cx: MountCx::new(crate::tokens::tokens(true), true),
            };
            rig.cache(4);
            rig.act("click:row:parent");
            rig
        }

        fn cache(&mut self, rev: u64) {
            let session = session_detail_from_doc(&record("active", rev)).unwrap();
            self.data.sessions.set_detail(
                MACHINE,
                "parent",
                SessionDetailState::Ready {
                    session: Box::new(session),
                },
            );
        }

        fn act(&mut self, event: &str) {
            self.data.sessions_action(
                &self.bridge,
                SessionsTarget {
                    machine: MACHINE,
                    scope: SCOPE,
                    snapshot: None,
                    router: &mut Router::new_default(),
                    current_machine: MACHINE,
                },
                event,
                1,
            );
        }

        fn draft(&self) -> &SessionsDialog {
            self.data.sessions_ui[SCOPE].dialog.as_ref().unwrap()
        }

        fn respond(&mut self, result: Result<Value, &str>) {
            let frame = RpcResultFrame {
                id: self.draft().pending.clone().unwrap(),
                machine: MACHINE.into(),
                ok: result.is_ok(),
                error: result.as_ref().err().map(|code| json!({"code": code})),
                result: result.ok(),
            };
            self.data.handle_rpc_result(&frame, &self.bridge);
        }

        fn requests(&self, name: &str) -> Vec<Vec<String>> {
            self.frames
                .borrow()
                .iter()
                .filter_map(|frame| match frame {
                    ClientFrame::PluginCall {
                        machine,
                        plugin,
                        command,
                        args,
                        ..
                    } if command == name => {
                        assert_eq!(machine.as_deref(), Some(MACHINE));
                        assert_eq!(plugin, "rebuildup.sessions");
                        Some(args.clone().unwrap())
                    }
                    _ => None,
                })
                .collect()
        }
    }

    impl cpui::App for Rig {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            let props = self.data.sessions_props(&self.bridge, MACHINE, SCOPE);
            crate::components::sessions_surface::render_fixture(ui, &props, &[], &mut self.cx);
            for event in std::mem::take(&mut self.cx.events) {
                self.act(&event);
            }
        }
    }

    #[test]
    fn rendered_controls_edit_the_actual_bridge_requests() {
        for fork in [false, true] {
            let mut rig = Rig::new();
            let mut ctx = cpui::Context::new(crate::story_app::cpui_theme(true));
            let mut target =
                cpui::Offscreen::with_fonts(360.0, 580.0, 1.0, &cpui::FontSet::default()).unwrap();
            let mut frame = |ctx: &mut cpui::Context, rig: &mut Rig| {
                ctx.frame(&mut target, rig);
            };
            let click =
                |ctx: &mut cpui::Context,
                 rig: &mut Rig,
                 name: &str,
                 frame: &mut dyn FnMut(&mut cpui::Context, &mut Rig)| {
                    let bounds = ctx
                        .accessibility()
                        .nodes
                        .into_iter()
                        .find_map(|(_, n)| {
                            (n.role() == Role::Button && n.label() == Some(name))
                                .then(|| n.bounds())
                                .flatten()
                        })
                        .unwrap_or_else(|| panic!("missing button {name}"));
                    let point = (
                        (bounds.x0 + bounds.x1) as f32 / 2.0,
                        (bounds.y0 + bounds.y1) as f32 / 2.0,
                    );
                    assert!((0.0..360.0).contains(&point.0) && (0.0..580.0).contains(&point.1));
                    ctx.inject_input(|i| {
                        i.pointer = Some(point);
                        i.down = true;
                        i.pressed = true;
                    });
                    frame(ctx, rig);
                    ctx.inject_input(|i| {
                        i.released = true;
                        i.down = false;
                    });
                    frame(ctx, rig);
                    frame(ctx, rig);
                    frame(ctx, rig);
                };
            // Start on the expanded product row, not a pinned dialog.
            frame(&mut ctx, &mut rig);
            frame(&mut ctx, &mut rig);
            click(
                &mut ctx,
                &mut rig,
                if fork { "Fork" } else { "Close" },
                &mut frame,
            );
            ctx.inject_input(|i| i.text.push_str("  review: 日本語  "));
            frame(&mut ctx, &mut rig);
            if fork {
                ctx.inject_input(|i| {
                    i.shift = true;
                    i.keys.push(Key::Tab);
                });
                frame(&mut ctx, &mut rig);
                ctx.inject_input(|i| {
                    i.shift = false;
                    i.keys.push(Key::Down);
                });
                frame(&mut ctx, &mut rig);
            }
            click(
                &mut ctx,
                &mut rig,
                if fork {
                    "Fork session"
                } else {
                    "Close session"
                },
                &mut frame,
            );
            if fork {
                assert_eq!(
                    rig.requests("fork"),
                    [vec![
                        "parent",
                        "--relationship",
                        "branch",
                        "--note",
                        "review: 日本語"
                    ]]
                );
                rig.respond(Ok(json!({"session":{"id":"child"}})));
                assert_eq!(rig.requests("show"), [vec!["child"]]);
                rig.respond(Ok(json!({"session":{
                    "id":"child", "revision":1, "status":"active",
                    "parent":{"session_id":"parent", "relationship":"branch"}
                }})));
            } else {
                assert_eq!(
                    rig.requests("close"),
                    [vec![
                        "parent",
                        "--expected-revision",
                        "4",
                        "--note",
                        "review: 日本語"
                    ]]
                );
                rig.respond(Ok(json!({})));
                assert_eq!(rig.requests("show"), [vec!["parent"]]);
                rig.respond(Ok(record("closed", 5)));
            }
            frame(&mut ctx, &mut rig);
            assert!(rig.data.sessions_ui[SCOPE].confirmed.is_some());
            assert!(!ctx
                .accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Dialog));
        }
    }

    #[test]
    fn cancel_clears_both_fields_without_sending() {
        let mut rig = Rig::new();
        rig.act("click:Fork");
        rig.act("click:sessions:relationship:continue");
        rig.act("click:sessions:note:keep:parent");
        rig.act("click:Cancel");
        rig.act("click:Fork session");
        rig.act("click:Fork");
        assert_eq!(rig.draft().relationship.as_deref(), Some("fork"));
        assert_eq!(rig.draft().note, "");
        assert!(rig.frames.borrow().is_empty());
    }

    #[test]
    fn close_conflict_needs_newer_show_and_explicit_reconfirmation() {
        let mut rig = Rig::new();
        rig.act("click:Close");
        rig.act("click:sessions:note:done");
        rig.act("click:Close session");
        rig.act("click:Close session");
        rig.act("click:Cancel");
        rig.act("click:sessions:note:overwritten");
        rig.respond(Err("stale_revision"));
        rig.act("click:Close session");
        rig.respond(Ok(record("active", 4)));
        rig.act("click:Close session");
        assert_eq!(rig.requests("close").len(), 1);
        rig.act("click:Reload");
        rig.respond(Ok(record("active", 7)));
        assert_eq!(rig.draft().stage, SessionStage::Review);
        assert_eq!(rig.draft().note, "done");
        rig.act("click:Close session");
        rig.act("click:Close session:4");
        assert_eq!(rig.requests("close").len(), 1);
        rig.act("click:Close session:7");
        assert_eq!(
            rig.requests("close")[1],
            ["parent", "--expected-revision", "7", "--note", "done"]
        );
        rig.respond(Ok(json!({})));
        assert!(rig.data.sessions_ui[SCOPE].confirmed.is_none());
        rig.respond(Ok(record("closed", 8)));
        assert_eq!(
            rig.data.sessions_ui[SCOPE].confirmed.as_deref(),
            Some("Closed parent · rev 8")
        );
    }

    #[test]
    fn another_machine_cannot_settle_the_request_or_supply_the_revision() {
        let mut rig = Rig::new();
        rig.act("click:Close");
        rig.act("click:Close session");
        let id = rig.draft().pending.clone().unwrap();
        rig.data.handle_rpc_result(
            &RpcResultFrame {
                id: id.clone(),
                machine: "foreign".into(),
                ok: true,
                result: Some(record("closed", 12)),
                error: None,
            },
            &rig.bridge,
        );
        assert_eq!(rig.draft().pending.as_ref(), Some(&id));
        assert!(rig.requests("show").is_empty());
        rig.respond(Err("session_closed"));
        rig.respond(Ok(record("closed", 5)));
        assert_eq!(rig.draft().stage, SessionStage::Closed);
        rig.act("click:Close session");
        assert_eq!(rig.requests("close").len(), 1);
        assert!(observed_session(&json!({"session":{"id":"parent","status":"active"}})).is_none());
    }

    #[test]
    fn fork_cache_change_reloads_then_verifies_the_acknowledged_child_only() {
        let mut rig = Rig::new();
        rig.act("click:Fork");
        rig.act("click:sessions:relationship:continue");
        rig.act("click:sessions:relationship:invalid");
        rig.act("click:sessions:note:handover");
        rig.cache(6);
        rig.act("click:Fork session");
        assert!(rig.requests("fork").is_empty());
        rig.respond(Ok(record("active", 6)));
        rig.act("click:Fork session:6");
        assert_eq!(
            rig.requests("fork")[0],
            ["parent", "--relationship", "continue", "--note", "handover"]
        );
        rig.respond(Ok(json!({"session":{"id":"child"}})));
        assert_eq!(rig.requests("show").last().unwrap(), &["child"]);
        rig.respond(Ok(record("active", 6)));
        rig.act("click:Fork session");
        assert_eq!(rig.requests("fork").len(), 1);
        assert!(rig.data.sessions_ui[SCOPE].confirmed.is_none());
        rig.act("click:Check again");
        rig.respond(Ok(json!({"session":{
            "id":"child", "revision":1, "status":"active",
            "parent":{"session_id":"parent", "relationship":"continue"}
        }})));
        assert_eq!(
            rig.data.sessions_ui[SCOPE].expanded_id.as_deref(),
            Some("child")
        );
        assert!(rig.data.sessions_ui[SCOPE].dialog.is_none());
    }

    #[test]
    fn dismiss_after_unverified_close_drops_the_stale_detail() {
        let mut rig = Rig::new();
        rig.act("click:Close");
        rig.act("click:Close session");
        rig.respond(Ok(json!({})));
        assert_eq!(rig.requests("show"), [vec!["parent"]]);
        // The close was acknowledged but the readback failed: the cached
        // detail still describes the pre-mutation active session.
        rig.respond(Err("offline"));
        assert!(matches!(rig.draft().stage, SessionStage::Verify(_)));
        rig.act("click:Dismiss");
        assert!(rig.data.sessions_ui[SCOPE].dialog.is_none());
        assert!(rig.data.sessions.detail(MACHINE, "parent").is_none());
    }
}
