//! The mounted MCP panel's props/action leg (issue #1821) — the
//! `refreshMcp` chain (`plugin_list` → `capability`) and the
//! `initMcp` lifecycle live in `surface_data.rs`; this module
//! serializes the `McpSurfaceFixture` props contract and routes the
//! surface's single click (`Refresh`).

use super::{BridgeHost, SurfaceDataHost};
use crate::mcp::{McpCapability, McpMachineStatus, McpSessionProbe, McpSessionResolution};
use serde_json::{json, Map, Value};

/// `(String, String)` pair lists → JSON object, document order kept
/// by `Map`'s insertion order (serde_json preserves it).
fn pairs_object(pairs: &[(String, String)]) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.clone(), json!(v));
    }
    Value::Object(map)
}

fn opt_json<T>(v: &Option<T>, f: impl FnOnce(&T) -> Value) -> Value {
    v.as_ref().map(f).unwrap_or(Value::Null)
}

/// `McpCapability` → the `CapabilityProps` fixture shape (camelCase).
fn capability_props(cap: &McpCapability) -> Value {
    json!({
        "contract": cap.contract,
        "contractStatus": cap.contract_status,
        "version": cap.version,
        "plugin": cap.plugin,
        "socket": cap.socket,
        "sessionResolution": opt_json(&cap.session_resolution, |r: &McpSessionResolution| json!({
            "resolvedVia": r.resolved_via,
            "sessionName": r.session_name,
            "rule": r.rule,
        })),
        "session": opt_json(&cap.session, |s: &McpSessionProbe| json!({
            "reachable": s.reachable,
            "sessionName": s.session_name,
            "error": s.error,
        })),
        "accessLevels": opt_json(&cap.access_levels, |a| json!({
            "levels": a.levels,
            "defaultLevel": a.default_level,
            "semantics": a.semantics,
            "t3Mapping": pairs_object(&a.t3_mapping),
        })),
        "negotiatedAccessLevel": cap.negotiated_access_level,
        "tools": cap.tools.iter().map(|t| json!({
            "name": t.name,
            "access": t.access,
            "readOnly": t.read_only,
            "status": t.status,
            "backsOnto": t.backs_onto,
        })).collect::<Vec<_>>(),
        "plugins": cap.plugins.iter().map(|p| json!({
            "plugin": p.plugin,
            "contract": p.contract,
            "available": p.available,
            "resolvedVia": p.resolved_via,
            "error": p.error,
        })).collect::<Vec<_>>(),
        "errorCodes": cap.error_codes,
        "upstreamGaps": cap.upstream_gaps,
        "surfaces": pairs_object(&cap.surfaces),
        "stateNote": cap.state_note,
        "remote": opt_json(&cap.remote, |r| json!({
            "status": r.status,
            "tracking": r.tracking,
            "note": r.note,
        })),
    })
}

impl SurfaceDataHost {
    /// `McpSurfaceFixture` props JSON built from the live store — the
    /// product leg of the fixture contract. Field names match the
    /// component's `FixtureProps` serde shape verbatim; `state.status`
    /// mirrors the TS `McpMachineStatus` kinds (`None`/absent state is
    /// the TS `EMPTY` `{kind:"loading"}` projection).
    pub fn mcp_props(&self, machine: &str) -> Value {
        let state = self.mcp.state(machine);
        let status = match state.and_then(|s| s.status.as_ref()) {
            Some(McpMachineStatus::Ready { contract, version }) => json!({
                "kind": "ready",
                "contract": contract,
                "version": version,
            }),
            Some(McpMachineStatus::Unavailable { reason, detail }) => json!({
                "kind": "unavailable",
                "reason": reason.as_str(),
                "detail": detail,
            }),
            _ => json!({ "kind": "loading" }),
        };
        json!({
            "refreshing": self.mcp_refreshing.contains(machine),
            "state": {
                "status": status,
                "capability": state
                    .and_then(|s| s.capability.as_ref())
                    .map(capability_props),
                "capabilityError": state
                    .and_then(|s| s.capability_error.as_deref()),
            },
        })
    }

    /// Surface click events (`click:*` drained by the shell) — the
    /// read unit's single action: Refresh re-issues `refreshMcp`
    /// (inflight-dedup'd inside `start_mcp_refresh`; the surface
    /// `refreshing` flag settles with the chain).
    pub fn mcp_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        event: &str,
        now_ms: u64,
    ) {
        if event == "click:Refresh mcp" {
            self.mcp_refreshing.insert(machine.to_string());
            self.start_mcp_refresh(bridge, machine, now_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_host::{BridgeHost, LOCAL_MACHINE};
    use protocol_codec::ClientFrame;
    use std::{cell::RefCell, rc::Rc};

    /// Record decoded client frames before the isolated host's hub,
    /// then feed fixture replies through the normal server-frame queue
    /// and pump — the `usage_panel` rig shape.
    struct Rig {
        bridge: BridgeHost,
        sent: Rc<RefCell<Vec<ClientFrame>>>,
        data: SurfaceDataHost,
        now: u64,
    }

    impl Rig {
        fn new() -> Self {
            let mut bridge = BridgeHost::isolated_for_test();
            let sent = bridge.record_client_frames();
            assert_eq!(bridge.machines.len(), 1);
            assert_eq!(bridge.machines[0].id.as_deref(), Some(LOCAL_MACHINE));
            bridge.machines[0].status = Some("online".into());
            let mut data = SurfaceDataHost::new();
            data.mcp_sync_machines(&bridge, 0);
            Self {
                bridge,
                sent,
                data,
                now: 0,
            }
        }

        fn take(&self, machine: &str, command: &str) -> Value {
            let mut frames = self.sent.borrow_mut();
            let index = frames
                .iter()
                .position(|frame| match frame {
                    ClientFrame::PluginList { machine: m, .. } => {
                        command == "plugin_list" && m.as_deref() == Some(machine)
                    }
                    ClientFrame::PluginCall {
                        machine: m,
                        plugin,
                        command: c,
                        stdin,
                        ..
                    } => {
                        m.as_deref() == Some(machine)
                            && plugin == "rebuildup.mcp"
                            && c == command
                            && stdin.is_none()
                    }
                    _ => false,
                })
                .unwrap_or_else(|| panic!("missing {machine} {command}: {frames:?}"));
            serde_json::to_value(frames.remove(index)).unwrap()
        }

        fn reply(&mut self, request: &Value, result: Value) {
            self.bridge.inject_server_frame_for_test(json!({
                "type":"rpc_result", "machine":request["machine"], "id":request["id"],
                "ok":result.get("error").is_none(), "error":result.get("error"), "result":result,
            }));
            self.data.poll(&mut self.bridge, &mut Vec::new(), self.now);
        }

        /// plugin_list → capability replies; leaves the store `ready`.
        fn discover(&mut self, machine: &str) {
            let list = self.take(machine, "plugin_list");
            self.reply(
                &list,
                json!({"plugins":[{
                    "plugin_id":"rebuildup.mcp", "plugin_root":"/fixture/mcp", "enabled":true
                }]}),
            );
            let cap = self.take(machine, "capability");
            self.reply(&cap, capability_doc());
        }
    }

    fn capability_doc() -> Value {
        json!({
            "contract": "herdr-plugins.mcp/v1",
            "contract_status": "stable",
            "version": "0.9.0",
            "plugin": "rebuildup.mcp",
            "commands": ["capability", "serve"],
            "socket": "/tmp/herdr.sock",
            "session_resolution": {
                "resolved_via": "--session flag",
                "session_name_flag": null,
                "rule": "explicit session flag wins",
            },
            "session": {"reachable": true, "session_name": "work"},
            "access_levels": {
                "levels": ["read-only", "supervised", "full"],
                "default": "read-only",
                "semantics": "read-only observes",
                "t3_mapping": {"read-only": "observe", "full": "execute"},
            },
            "negotiated_access_level": "read-only",
            "tools": [{
                "name": "herdr_sessions_list",
                "access": "read-only",
                "read_only": true,
                "status": "implemented",
                "backs_onto": "session.list",
            }],
            "plugins": [],
            "error_codes": [],
            "upstream_gaps": [],
            "surfaces": {"read": "stable", "mutation": "not_implemented"},
            "state": "no durable state in v1",
        })
    }

    #[test]
    fn lifecycle_chain_reaches_ready_and_props_serialize_capability() {
        let mut rig = Rig::new();
        assert_eq!(
            rig.data.mcp_props(LOCAL_MACHINE)["state"]["status"]["kind"],
            "loading"
        );
        rig.discover(LOCAL_MACHINE);
        let props = rig.data.mcp_props(LOCAL_MACHINE);
        assert_eq!(props["state"]["status"]["kind"], "ready");
        assert_eq!(props["state"]["status"]["contract"], "herdr-plugins.mcp/v1");
        assert_eq!(props["refreshing"], false);
        let cap = &props["state"]["capability"];
        assert_eq!(cap["version"], "0.9.0");
        assert_eq!(cap["socket"], "/tmp/herdr.sock");
        assert_eq!(cap["sessionResolution"]["resolvedVia"], "--session flag");
        assert_eq!(cap["session"]["reachable"], true);
        assert_eq!(cap["accessLevels"]["t3Mapping"]["full"], "execute");
        assert_eq!(cap["tools"][0]["name"], "herdr_sessions_list");
        assert_eq!(cap["tools"][0]["readOnly"], true);
        assert_eq!(cap["surfaces"]["mutation"], "not_implemented");
        assert_eq!(cap["stateNote"], "no durable state in v1");
        assert!(cap["remote"].is_null());
        assert!(props["state"]["capabilityError"].is_null());
    }

    #[test]
    fn refresh_action_spins_flag_and_settles_with_the_chain() {
        let mut rig = Rig::new();
        rig.discover(LOCAL_MACHINE);
        rig.data
            .mcp_action(&rig.bridge, LOCAL_MACHINE, "click:Refresh mcp", rig.now);
        assert_eq!(rig.data.mcp_props(LOCAL_MACHINE)["refreshing"], true);
        // A second click while inflight dedups — no extra plugin_list.
        let before = rig.sent.borrow().len();
        rig.data
            .mcp_action(&rig.bridge, LOCAL_MACHINE, "click:Refresh mcp", rig.now);
        assert_eq!(rig.sent.borrow().len(), before);
        rig.discover(LOCAL_MACHINE);
        assert_eq!(rig.data.mcp_props(LOCAL_MACHINE)["refreshing"], false);
    }

    #[test]
    fn missing_plugin_reports_unavailable_not_installed() {
        let mut rig = Rig::new();
        let list = rig.take(LOCAL_MACHINE, "plugin_list");
        rig.reply(&list, json!({"plugins": []}));
        let props = rig.data.mcp_props(LOCAL_MACHINE);
        assert_eq!(props["state"]["status"]["kind"], "unavailable");
        assert_eq!(props["state"]["status"]["reason"], "not_installed");
        assert!(props["state"]["capability"].is_null());
    }

    #[test]
    fn foreign_contract_reports_incompatible() {
        let mut rig = Rig::new();
        let list = rig.take(LOCAL_MACHINE, "plugin_list");
        rig.reply(
            &list,
            json!({"plugins":[{
                "plugin_id":"rebuildup.mcp", "plugin_root":"/fixture/mcp", "enabled":true
            }]}),
        );
        let cap = rig.take(LOCAL_MACHINE, "capability");
        rig.reply(
            &cap,
            json!({"contract": "herdr-plugins.other/v9", "commands": ["capability"]}),
        );
        let props = rig.data.mcp_props(LOCAL_MACHINE);
        assert_eq!(props["state"]["status"]["kind"], "unavailable");
        assert_eq!(props["state"]["status"]["reason"], "incompatible");
    }
}
