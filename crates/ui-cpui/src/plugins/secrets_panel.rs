//! The mounted Secrets panel (#1823) — the read side of
//! `SecretsSurface.tsx`: the `refreshSecrets` chain
//! (`plugin_list` → enabled/skew gates → `capability`, whose document
//! IS the eager read), the `capability --probe` reachability check and
//! the metadata-only `resolve` preview, plus binding selection.
//! `run`/`inject` mutations and `config` stay fixture-only — outside
//! this ticket's accepted operations (ADR-0027: synthetic bindings
//! only, no real credential references).
//!
//! Mirrors `web/src/shell/plugins/platform/secrets.ts` on top of the
//! `secrets.rs` state layer ported for issue #939.

use super::{
    plugin_entries_from_doc, rpc_error_parts, BridgeHost, PendingCall, PluginCallSpec,
    RpcResultFrame, SurfaceDataHost,
};
use crate::secrets::{
    capability_ok as secrets_capability_ok, classify_secrets_error,
    error_text as secrets_error_text, secrets_capability_from_doc, secrets_resolve_args,
    secrets_resolve_from_doc, supports as secrets_supports, SecretsMachineStatus,
    SecretsResolveReport, SecretsUnavailableReason, SECRETS_PLUGIN_ID,
};
use herdr_bridge::plugins::plugin_herdr_skew;
use serde_json::{json, Value};
use std::collections::HashSet;

/// `initSecrets`' `scheduleRefresh` — the TS `setTimeout(…, 800)`
/// quiet window after a snapshot push before every known machine
/// revalidates (binding/config contents can change host-side without
/// a bridge-visible event).
const SECRETS_SNAPSHOT_DEBOUNCE_MS: u64 = 800;

/* ------------------------------ error helpers ------------------------- */

/// `(kind, hint)` lifted off `error.fields` — the plugin's structured
/// classification the bridge carries verbatim (`secretsErrorKind` /
/// `secretsErrorHint`).
fn secrets_error_extras(frame: &RpcResultFrame) -> (Option<String>, Option<String>) {
    let fields = frame.error.as_ref().and_then(|e| e.get("fields"));
    let kind = fields
        .and_then(|f| f.get("kind"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let hint = fields
        .and_then(|f| f.get("hint"))
        .and_then(Value::as_str)
        .map(str::to_string);
    (kind, hint)
}

/// `errorText(e)` for a failed `rpc_result` — classified reason +
/// plugin detail verbatim + `[kind]`/`(hint)` when present.
fn secrets_frame_error_text(frame: &RpcResultFrame) -> String {
    let (code, detail) = rpc_error_parts(frame);
    let (kind, hint) = secrets_error_extras(frame);
    secrets_error_text(&classify_secrets_error(
        &code,
        &detail,
        kind.as_deref(),
        hint.as_deref(),
    ))
}

/// `badOutput(what)` — the TS `plugin_bad_output` classification for
/// an `ok` frame carrying an unrecognized document.
fn secrets_bad_output(what: &str) -> String {
    secrets_error_text(&classify_secrets_error(
        "plugin_bad_output",
        &format!("secrets plugin returned an unrecognized {what} document"),
        None,
        None,
    ))
}

/* --------------------------- props serializers ------------------------ */

fn secrets_cli_json(cli: &crate::secrets::SecretsCliInfo) -> Value {
    json!({
        "bin": cli.bin,
        "available": cli.available,
        "version": cli.version,
        "detail": cli.detail,
    })
}

fn secrets_provider_json(p: &crate::secrets::SecretsProvider) -> Value {
    json!({
        "name": p.name,
        "domain": p.domain,
        "cli": p.cli.as_ref().map(secrets_cli_json),
        "projectIdConfigured": p.project_id_configured,
        "reachability": p.reachability.as_ref().map(|r| json!({
            "status": r.status,
            "detail": r.detail,
        })),
    })
}

/// `SecretsCapability` → the fixture `CapProps` JSON. Built ONLY from
/// the parsed model — the parser already dropped every unknown
/// field, so a value-shaped field a buggy plugin emits can never
/// reach props, events or argv (ADR-0027 sentinel guarantee).
fn secrets_capability_json(cap: &crate::secrets::SecretsCapability) -> Value {
    let mut commands: Vec<String> = cap.commands.iter().cloned().collect();
    commands.sort();
    json!({
        "contract": cap.contract,
        "version": cap.version,
        "plugin": cap.plugin,
        "provider": cap.provider.as_ref().map(secrets_provider_json),
        "bindings": cap.bindings.iter().map(|b| json!({
            "name": b.name,
            "env": b.env,
            "ref": b.refr,
            "projectId": b.project_id,
        })).collect::<Vec<_>>(),
        "invalidBindings": cap.invalid_bindings.iter().map(|b| json!({
            "name": b.name,
            "error": b.error,
        })).collect::<Vec<_>>(),
        "configWarnings": cap.config_warnings,
        "commands": commands,
        // Mutation chrome is fixture-only (#1823): `run`/`inject` are
        // outside the accepted operations, so the live props never
        // advertise them even when the host plugin does.
        "mutationCommands": Vec::<String>::new(),
        "generatedAt": cap.generated_at,
    })
}

fn secrets_resolve_report_json(report: &SecretsResolveReport) -> Value {
    json!({
        "ok": report.ok,
        "bindings": report.bindings.iter().map(|b| json!({
            "name": b.name,
            "env": b.env,
            "ref": b.refr,
            "status": b.status,
            "detail": b.detail,
        })).collect::<Vec<_>>(),
        "generatedAt": report.generated_at,
    })
}

/* ------------------------------ host impl ----------------------------- */

impl SurfaceDataHost {
    /// `SecretsSurface` mount path — the canonical container refreshes
    /// the store when the status reads `loading` (`useEffect` →
    /// `refreshSecrets`); the store's inflight dedup makes repeat
    /// calls cheap. Snapshot-driven revalidation lives in
    /// `secrets_sync_machines`' debounce, like `initSecrets`.
    pub fn ensure_secrets(&mut self, bridge: &BridgeHost, machine: &str, _now_ms: u64) {
        if !self.secrets_status.contains_key(machine) {
            return;
        }
        let loading = match self.secrets.state(machine) {
            None => true, // TS `EMPTY` — `{kind:"loading"}`.
            Some(s) => matches!(s.status, SecretsMachineStatus::Loading),
        };
        if loading && !self.secrets.is_refreshing(machine) {
            self.start_secrets_refresh(bridge, machine);
        }
    }

    /// Surface click events — binding-row toggles (`click:{acc}:{id}`,
    /// validated against the capability's declared bindings like the
    /// sessions row toggle), the header Refresh, the provider probe
    /// and the resolve preview.
    pub fn secrets_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        event: &str,
        _now_ms: u64,
    ) {
        if !self.secrets_status.contains_key(machine) {
            return;
        }
        match event {
            "click:Refresh secrets" => {
                if self.secrets_refreshing.insert(machine.to_string()) {
                    bridge.hub().plugins().invalidate(machine);
                    // Supersede any in-flight chain like the other
                    // surfaces' manual refresh — `call_id` never
                    // reuses retired request ids.
                    self.pending
                        .retain(|_, call| call.secrets_machine() != Some(machine));
                    self.secrets.end_refresh(machine);
                    self.start_secrets_refresh(bridge, machine);
                }
            }
            "click:Probe reachability" => self.secrets_run_probe(bridge, machine),
            "click:Preview resolve" => self.secrets_run_resolve(bridge, machine),
            e if e.starts_with("click:") => {
                // Binding-row toggle — `click:{accLabel}:{name}`; only
                // names declared in the capability's `bindings` count
                // (guards against other surfaces' `click:{label}:{id}`
                // events and against rows that left the document).
                if let Some((_, id)) = e["click:".len()..].rsplit_once(':') {
                    let known = self
                        .secrets
                        .state(machine)
                        .and_then(|s| s.capability.as_ref())
                        .map(|cap| cap.bindings.iter().any(|b| b.name == id))
                        .unwrap_or(false);
                    if known {
                        if let Some(dialog) = self.secrets_dialogs.get_mut(machine) {
                            dialog.toggle_binding(id);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /* ------------------------- reads (on demand) ---------------------- */

    /// `runProbe` — `capability --probe`; classifies provider
    /// reachability/auth via a guaranteed-absent sentinel — never
    /// touches a real secret (ADR-0027).
    fn secrets_run_probe(&mut self, bridge: &BridgeHost, machine: &str) {
        if self
            .pending
            .values()
            .any(|call| matches!(call, PendingCall::SecretsProbe { machine: m } if m == machine))
        {
            return;
        }
        let Some(dialog) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.probing {
            return;
        }
        dialog.probing = true;
        dialog.probe_error = None;
        let id = self.call_id("sec-probe");
        self.pending.insert(
            id.clone(),
            PendingCall::SecretsProbe {
                machine: machine.to_string(),
            },
        );
        self.send_secrets_call(
            bridge,
            machine,
            &id,
            "capability",
            vec!["--probe".to_string()],
            None,
        );
    }

    /// `runResolve` — `resolve --binding <name>...` for the selected
    /// bindings, capability order. Metadata-only: the contract has no
    /// value-returning command; `ok:false` is a report, not an error.
    fn secrets_run_resolve(&mut self, bridge: &BridgeHost, machine: &str) {
        enum Step {
            Skip,
            Issue { args: Vec<String> },
        }
        let step = {
            let Some(dialog) = self.secrets_dialogs.get_mut(machine) else {
                return;
            };
            let capability = self
                .secrets
                .state(machine)
                .and_then(|s| s.capability.as_ref());
            // `secretsSupports(capability, "resolve")` + non-empty
            // selection + not already loading — the TS guard chain.
            if dialog.resolve_loading || !secrets_supports(capability, "resolve") {
                Step::Skip
            } else {
                let names: Vec<String> = dialog
                    .selected_names(capability)
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                if names.is_empty() {
                    Step::Skip
                } else {
                    dialog.resolve_loading = true;
                    dialog.resolve_error = None;
                    Step::Issue {
                        args: secrets_resolve_args(&names),
                    }
                }
            }
        };
        let Step::Issue { args } = step else {
            return;
        };
        if self
            .pending
            .values()
            .any(|call| matches!(call, PendingCall::SecretsResolve { machine: m } if m == machine))
        {
            return;
        }
        let id = self.call_id("sec-resolve");
        self.pending.insert(
            id.clone(),
            PendingCall::SecretsResolve {
                machine: machine.to_string(),
            },
        );
        self.send_secrets_call(bridge, machine, &id, "resolve", args, None);
    }

    /* ------------------------- refresh chain -------------------------- */

    /// `refreshSecrets` step 0 — the TS inflight dedup plus the
    /// "reset to loading unless already ready" transition (inside
    /// `begin_refresh`), then `plugin_list`.
    fn start_secrets_refresh(&mut self, bridge: &BridgeHost, machine: &str) {
        if !self.secrets.begin_refresh(machine) {
            return;
        }
        let id = self.call_id("sec-list");
        self.pending.insert(
            id.clone(),
            PendingCall::SecretsPluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        if let Err(error) = bridge.send_client_frame(frame) {
            self.pending.remove(&id);
            self.secrets
                .apply_refresh_failed(machine, "plugin_error", &error, None, None);
            self.secrets_settle(machine);
        }
    }

    /// `initSecrets` lifecycle — beside `mcp_sync_machines`: online →
    /// refresh, offline|disabled → drop state, first sight/prune via
    /// `onMachines`; then the `scheduleRefresh` debounce — the first
    /// snapshot push of a burst arms the 800 ms deadline (the TS
    /// `if (snapshotTimer) return` guard means later pushes inside
    /// the window do NOT extend it), and its expiry revalidates every
    /// machine the store has ever resolved.
    pub fn secrets_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut transitions = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if matches!(status.as_str(), "offline" | "disabled") {
                // `states.delete(machine.id)` + emit.
                self.secrets.remove_machine(&id);
                self.secrets_status.insert(id, status);
                continue;
            }
            keep.insert(id.clone());
            // `SecretsDialog` mounts with the surface — selection,
            // probe and resolve slots live for the machine's online
            // lifetime (pruned with `keep` below).
            self.secrets_dialogs.entry(id.clone()).or_default();
            let prev = self.secrets_status.insert(id.clone(), status.clone());
            // First sight counts as a transition — canonical
            // `onMachines` refreshes every never-resolved machine.
            if (prev.is_none() || prev.as_deref() != Some(status.as_str())) && status == "online" {
                transitions.push(id);
            }
        }
        self.secrets.prune(&keep);
        self.secrets_status.retain(|m, _| keep.contains(m));
        self.secrets_refreshing.retain(|m| keep.contains(m));
        self.secrets_dialogs.retain(|m, _| keep.contains(m));
        for machine in transitions {
            // `refreshSecrets` — dedup'd; covers both the online arm
            // and the first-sight `onMachines` arm.
            self.start_secrets_refresh(bridge, &machine);
        }
        // `scheduleRefresh` — one timer per snapshot burst.
        let seq = bridge.snapshot_seq();
        if seq != self.secrets_last_snapshot_seq {
            self.secrets_last_snapshot_seq = seq;
            if self.secrets_quiet_deadline.is_none() {
                self.secrets_quiet_deadline =
                    Some(now_ms.saturating_add(SECRETS_SNAPSHOT_DEBOUNCE_MS));
            }
        }
        if self
            .secrets_quiet_deadline
            .is_some_and(|deadline| now_ms >= deadline)
        {
            self.secrets_quiet_deadline = None;
            // Refresh every machine that has ever resolved —
            // `for (const id of states.keys())`.
            for machine in self.secrets.machine_ids() {
                self.start_secrets_refresh(bridge, &machine);
            }
        }
    }

    /// Re-arm on intermediate frames so unrelated repaints cannot
    /// swallow the debounce deadline on an otherwise idle terminal —
    /// the shell requests a repaint for the returned delay.
    pub fn secrets_debounce_remaining(&self, now_ms: u64) -> Option<u64> {
        let deadline = self.secrets_quiet_deadline?;
        (deadline > now_ms).then(|| deadline - now_ms)
    }

    /// `refreshSecrets` step 1 — `plugin_list`; gate chain mirrors
    /// the TS: not_installed → disabled → skew → capability.
    pub(super) fn secrets_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let (kind, hint) = secrets_error_extras(frame);
            self.secrets.apply_refresh_failed(
                machine,
                &code,
                &detail,
                kind.as_deref(),
                hint.as_deref(),
            );
            self.secrets_settle(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == SECRETS_PLUGIN_ID);
        match entry {
            None => {
                self.secrets.apply_unavailable(
                    machine,
                    SecretsUnavailableReason::NotInstalled,
                    None,
                );
                self.secrets_settle(machine);
            }
            Some(e) if !e.enabled => {
                self.secrets.apply_unavailable(
                    machine,
                    SecretsUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.secrets_settle(machine);
            }
            Some(e) => {
                // ADR-0011 §10 skew — host herdr version from the
                // machine registry, same source the TS reads.
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.secrets.apply_unavailable(
                        machine,
                        SecretsUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.secrets_settle(machine);
                    return;
                }
                let id = self.call_id("sec-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::SecretsCapability {
                        machine: machine.to_string(),
                    },
                );
                self.send_secrets_call(bridge, machine, &id, "capability", Vec::new(), None);
            }
        }
    }

    /// `refreshSecrets` step 2 — `capabilityOk` gate →
    /// `incompatible`, pass → `apply_ready` (the parsed capability
    /// document wins, `parsed ?? previous` inside the store).
    pub(super) fn secrets_capability_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let (kind, hint) = secrets_error_extras(frame);
            self.secrets.apply_refresh_failed(
                machine,
                &code,
                &detail,
                kind.as_deref(),
                hint.as_deref(),
            );
            self.secrets_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match secrets_capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.secrets.apply_unavailable(
                    machine,
                    SecretsUnavailableReason::Incompatible,
                    detail,
                );
                self.secrets_settle(machine);
            }
            Some((contract, version)) => {
                let parsed = secrets_capability_from_doc(&doc);
                self.secrets.apply_ready(machine, contract, version, parsed);
                self.secrets_settle(machine);
            }
        }
    }

    /// `capability --probe` result — the fresh reachability lands on
    /// the dialog's provider slot; `cap.provider?.reachability ??
    /// null` like the TS `.then`.
    pub(super) fn secrets_probe_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(dialog) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        dialog.probing = false;
        if !frame.ok {
            dialog.probe_error = Some(secrets_frame_error_text(frame));
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match secrets_capability_from_doc(&doc) {
            Some(cap) => {
                dialog.probe = cap.provider.and_then(|p| p.reachability);
                dialog.probe_error = None;
            }
            None => {
                dialog.probe_error = Some(secrets_bad_output("capability --probe"));
            }
        }
    }

    /// `resolve` result — `ok:false` parses as a REPORT (per-binding
    /// statuses); only transport/boundary failures and unrecognized
    /// documents land on `error`.
    pub(super) fn secrets_resolve_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(dialog) = self.secrets_dialogs.get_mut(machine) else {
            return;
        };
        dialog.resolve_loading = false;
        if !frame.ok {
            dialog.resolve_report = None;
            dialog.resolve_error = Some(secrets_frame_error_text(frame));
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match secrets_resolve_from_doc(&doc) {
            Some(report) => {
                dialog.resolve_report = Some(report);
                dialog.resolve_error = None;
            }
            None => {
                dialog.resolve_report = None;
                dialog.resolve_error = Some(secrets_bad_output("resolve"));
            }
        }
    }

    /// Local send failure — a `plugin_call` that never reached the
    /// wire produces no `rpc_result`; settle the pending step like
    /// the other surfaces' `*_send_failed`.
    fn secrets_send_failed(&mut self, machine: &str, id: &str, detail: String) {
        match self.pending.remove(id) {
            Some(PendingCall::SecretsPluginList { .. })
            | Some(PendingCall::SecretsCapability { .. }) => {
                self.secrets
                    .apply_refresh_failed(machine, "plugin_error", &detail, None, None);
                self.secrets_settle(machine);
            }
            Some(PendingCall::SecretsProbe { .. }) => {
                if let Some(dialog) = self.secrets_dialogs.get_mut(machine) {
                    dialog.probing = false;
                    dialog.probe_error = Some(secrets_error_text(&classify_secrets_error(
                        "plugin_error",
                        &detail,
                        None,
                        None,
                    )));
                }
            }
            Some(PendingCall::SecretsResolve { .. }) => {
                if let Some(dialog) = self.secrets_dialogs.get_mut(machine) {
                    dialog.resolve_loading = false;
                    dialog.resolve_error = Some(secrets_error_text(&classify_secrets_error(
                        "plugin_error",
                        &detail,
                        None,
                        None,
                    )));
                }
            }
            _ => {}
        }
    }

    /// `plugin_call` issue — the bridge invariant: one call per id,
    /// `call_id`-correlated `rpc_result`.
    fn send_secrets_call(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        id: &str,
        command: &str,
        args: Vec<String>,
        timeout_ms: Option<u64>,
    ) {
        let spec = PluginCallSpec {
            plugin: SECRETS_PLUGIN_ID.to_string(),
            command: command.to_string(),
            args,
            stdin: None,
            timeout_ms,
        };
        if let Err(error) = bridge.plugin_call(machine, spec, id) {
            self.secrets_send_failed(machine, id, error);
        }
    }

    /// Chain settle — release the store inflight slot and the
    /// surface's `refreshing` flag together (the TS `.finally`).
    fn secrets_settle(&mut self, machine: &str) {
        self.secrets.end_refresh(machine);
        self.secrets_refreshing.remove(machine);
    }

    /* ------------------------------ props ------------------------------ */

    /// `SecretsSurfaceView` props — the fixture `FixtureProps` JSON
    /// shape fed from the live store/dialog state. `machine` marks
    /// the live render (fixture leaves it absent).
    pub fn secrets_props(&self, machine: &str) -> Value {
        let state = self.secrets.state(machine);
        let status = match state.map(|s| &s.status) {
            None | Some(SecretsMachineStatus::Loading) => json!({ "kind": "loading" }),
            Some(SecretsMachineStatus::Ready { contract, version }) => {
                json!({ "kind": "ready", "contract": contract, "version": version })
            }
            Some(SecretsMachineStatus::Unavailable { reason, detail }) => {
                json!({ "kind": "unavailable", "reason": reason.as_str(), "detail": detail })
            }
        };
        let dialog = self.secrets_dialogs.get(machine);
        let selected: Vec<String> = dialog
            .map(|d| {
                let mut names: Vec<String> = d.selected.iter().cloned().collect();
                names.sort();
                names
            })
            .unwrap_or_default();
        let mut props = json!({
            "machine": machine,
            "status": status,
            "capabilityError": state.and_then(|s| s.capability_error.clone()),
            "cap": state.and_then(|s| s.capability.as_ref()).map(secrets_capability_json),
            "refreshing": self.secrets_refreshing.contains(machine),
            "selected": selected,
        });
        if let Some(d) = dialog {
            props["provider"] = json!({
                "probing": d.probing,
                "probe": d.probe.as_ref().map(|r| json!({
                    "status": r.status,
                    "detail": r.detail,
                })),
                "error": d.probe_error,
            });
            props["resolve"] = json!({
                "report": d.resolve_report.as_ref().map(secrets_resolve_report_json),
                "loading": d.resolve_loading,
                "error": d.resolve_error,
            });
        } else {
            props["provider"] = json!({ "probing": false, "probe": null, "error": null });
            props["resolve"] = json!({ "report": null, "loading": false, "error": null });
        }
        props
    }
}

impl PendingCall {
    pub(super) fn secrets_machine(&self) -> Option<&str> {
        match self {
            Self::SecretsPluginList { machine }
            | Self::SecretsCapability { machine }
            | Self::SecretsProbe { machine }
            | Self::SecretsResolve { machine } => Some(machine),
            _ => None,
        }
    }
}
