//! The mounted Artifacts panel (#1818) — the read surface only:
//! registry `export` (debounced filters), `search`, `verify` and the
//! manual refresh chain. Mutations (`register`/`delete`/`deliver`/`gc`)
//! and per-row actions stay fixture-only — the emitted capability
//! carries an empty `mutation_commands` so the mutation chrome never
//! renders live.
//!
//! Mirrors `web/src/components/plugins/agents/ArtifactsSurface.tsx`
//! on top of the `artifacts.ts` state layer ported in
//! `plugins/activity/artifacts.rs`.

use super::{
    plugin_entries_from_doc, rpc_error_parts, BridgeHost, PendingCall, PluginCallSpec,
    RpcResultFrame, SurfaceDataHost,
};
use crate::artifacts::{
    artifacts_capability_from_doc, artifacts_error_hint, artifacts_export_from_doc,
    artifacts_read_args, artifacts_search_args, artifacts_search_from_doc,
    artifacts_verify_args, artifacts_verify_from_doc, bad_output as artifacts_bad_output,
    capability_ok as artifacts_capability_ok, classify_artifacts_error,
    ArtifactsMachineStatus, ArtifactsReadOptions, ArtifactsUnavailableReason,
    ARTIFACTS_PLUGIN_ID,
};
use crate::usage::iso_instant;
use herdr_bridge::plugins::plugin_herdr_skew;
use serde_json::{json, Value};
use std::collections::HashSet;

/// `useDebouncedOptions` — the registry `export` refetches 400 ms
/// after the last filter edit so typing does not spam plugin calls.
const ARTIFACTS_FILTER_DEBOUNCE_MS: u64 = 400;

/* ------------------------------ dialog state -------------------------- */

/// `ArtifactFilters` — the registry filter bar; `kind`/`createdBy`
/// are select values, `paneId` is free text (`pane_id` on the wire).
#[derive(Debug, Default)]
pub(super) struct ArtifactsFilters {
    pub kind: String,
    pub pane_id: String,
    pub created_by: String,
}

/// `SearchFilters` — `ArtifactFilters` + `since`/`until`
/// (`datetime-local` text, converted to ISO instants at submit).
#[derive(Debug, Default)]
pub(super) struct ArtifactsSearchFilters {
    pub kind: String,
    pub pane_id: String,
    pub created_by: String,
    pub since: String,
    pub until: String,
}

/// `ArtifactsRegistrySlot` — the filtered `export` read feeding the
/// Registry section.
#[derive(Debug, Default)]
pub(super) struct ArtifactsRegistrySlot {
    pub loading: bool,
    pub error: Option<String>,
    pub report: Option<crate::artifacts::ArtifactsExportReport>,
}

/// `ArtifactsSearchSlot` — the lazy `search` read.
#[derive(Debug, Default)]
pub(super) struct ArtifactsSearchSlot {
    pub loading: bool,
    pub error: Option<String>,
    /// The submitted query echo — results render only once a search ran.
    pub searched: Option<String>,
    pub report: Option<crate::artifacts::ArtifactsExportReport>,
}

/// `ArtifactsVerifySlot` — the lazy `verify` read.
#[derive(Debug, Default)]
pub(super) struct ArtifactsVerifySlot {
    pub loading: bool,
    pub error: Option<String>,
    pub report: Option<crate::artifacts::ArtifactsVerifyReport>,
}

/// The `ArtifactsSurface` container `useState` slots — filters, the
/// three lazy reads and the registry debounce stamp.
#[derive(Debug, Default)]
pub(super) struct ArtifactsDialog {
    pub filters: ArtifactsFilters,
    pub search_filters: ArtifactsSearchFilters,
    pub query: String,
    /// `useDebouncedOptions` timer — last filter edit timestamp.
    pub filters_changed_ms: Option<u64>,
    /// Options key of the last issued registry read — a revert to the
    /// issued filters inside the debounce window issues nothing (the
    /// TS debounced `options` never changed either).
    pub registry_key: Option<String>,
    /// Monotonic registry-read generation — late results for a
    /// superseded read are dropped (the TS `cancelled` flag).
    pub registry_revision: u64,
    pub registry: ArtifactsRegistrySlot,
    pub search: ArtifactsSearchSlot,
    pub verify: ArtifactsVerifySlot,
}

impl ArtifactsDialog {
    fn note_filters_changed(&mut self, now_ms: u64) {
        self.filters_changed_ms = Some(now_ms);
    }
}

impl ArtifactsFilters {
    /// `onChange({ ...filters, kind/paneId/createdBy })` field write —
    /// `pane`/`creator` are the surface's prop names for `pane_id` /
    /// `created_by`.
    fn set(&mut self, field: &str, value: &str) {
        match field {
            "kind" => self.kind = value.to_string(),
            "pane" => self.pane_id = value.to_string(),
            "creator" => self.created_by = value.to_string(),
            _ => {}
        }
    }
}

impl ArtifactsSearchFilters {
    /// The shared kind/pane/creator triple — `onSearchFiltersChange`
    /// cross-syncs these back into `filters` host-side.
    fn set_shared(&mut self, field: &str, value: &str) {
        match field {
            "kind" => self.kind = value.to_string(),
            "pane" => self.pane_id = value.to_string(),
            "creator" => self.created_by = value.to_string(),
            _ => {}
        }
    }
}

/* ------------------------------ pure helpers -------------------------- */

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// `filtersToOptions` — kind/createdBy pass verbatim when non-empty,
/// `paneId` is trimmed; empty fields are omitted like the TS spreads.
fn filters_options(filters: &ArtifactsFilters) -> ArtifactsReadOptions {
    ArtifactsReadOptions {
        kind: non_empty(&filters.kind),
        pane_id: non_empty(filters.pane_id.trim()),
        created_by: non_empty(&filters.created_by),
        ..ArtifactsReadOptions::default()
    }
}

fn search_options(filters: &ArtifactsSearchFilters) -> ArtifactsReadOptions {
    ArtifactsReadOptions {
        kind: non_empty(&filters.kind),
        pane_id: non_empty(filters.pane_id.trim()),
        created_by: non_empty(&filters.created_by),
        ..ArtifactsReadOptions::default()
    }
}

/// Stable serialization of the debounced registry options — the
/// "did the effective read change" comparison the React effect deps
/// perform implicitly.
fn registry_options_key(filters: &ArtifactsFilters) -> String {
    let o = filters_options(filters);
    json!({
        "kind": o.kind,
        "pane": o.pane_id,
        "created_by": o.created_by,
    })
    .to_string()
}

/// `errorText` — classified reason + plugin detail verbatim + the
/// structured `error.hint` when the bridge carried `fields`.
fn artifacts_error_text(
    classified: &crate::artifacts::ClassifiedArtifactsError,
    fields: Option<&Value>,
) -> String {
    let base = if classified.detail.is_empty() {
        classified.reason.as_str().to_string()
    } else {
        format!("{} — {}", classified.reason.as_str(), classified.detail)
    };
    match artifacts_error_hint(fields) {
        Some(hint) => format!("{base} ({hint})"),
        None => base,
    }
}

fn artifacts_frame_error_text(frame: &RpcResultFrame) -> String {
    let (code, detail) = rpc_error_parts(frame);
    let fields = frame.error.as_ref().and_then(|e| e.get("fields"));
    let classified = classify_artifacts_error(&code, &detail);
    artifacts_error_text(&classified, fields)
}

fn filters_active(filters: &ArtifactsFilters) -> bool {
    !filters.kind.is_empty()
        || !filters.pane_id.trim().is_empty()
        || !filters.created_by.is_empty()
}

/* --------------------------- props serializers ------------------------ */

fn record_json(record: &crate::artifacts::ArtifactRecord) -> Value {
    json!({
        "artifact_id": record.artifact_id,
        "kind": record.kind,
        "title": record.title,
        "host": record.host,
        "session": record.session,
        "owner": {
            "pane_id": record.owner.pane_id,
            "agent_session": record.owner.agent_session,
            "created_by": record.owner.created_by,
        },
        "storage": {
            "mode": record.storage.mode,
            "ref": record.storage.reference,
            "resolved_path": record.storage.resolved_path,
        },
        "size": record.size,
        "mime": record.mime,
        "sha256": record.sha256,
        "oversize": record.oversize,
        "created_at": record.created_at,
        "refs": record.refs,
        "warnings": record.warnings,
        "missing_ref": record.missing_ref,
        "owner_stale": record.owner_stale,
        "meta": record.meta.as_ref().map(|m| json!({
            "render": m.render.as_ref().map(|r| json!({
                "isolation": r.isolation,
                "policy": r.policy,
            })),
        })),
    })
}

fn index_report_json(report: &crate::artifacts::ArtifactsExportReport) -> Value {
    json!({
        "artifacts": report.artifacts.iter().map(record_json).collect::<Vec<_>>(),
        "total": report.total,
        "returned": report.returned,
        "complete": report.complete,
        "filters": report.filters.as_ref().map(|f| {
            f.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<serde_json::Map<String, Value>>()
        }),
        "orphans": report.orphans,
        "corrupt": report.corrupt,
        "session": report.session,
        "generated_at": report.generated_at,
        "query": report.query,
    })
}

fn verify_report_json(report: &crate::artifacts::ArtifactsVerifyReport) -> Value {
    json!({
        "results": report.results.iter().map(|r| json!({
            "artifact_id": r.artifact_id,
            "status": r.status,
            "issues": r.issues,
            "checks": {
                "payload_exists": r.checks.payload_exists,
                "sha256_match": r.checks.sha256_match,
                "size_match": r.checks.size_match,
                "mime_match": r.checks.mime_match,
            },
            "artifact": r.artifact.as_ref().map(record_json),
        })).collect::<Vec<_>>(),
        "summary": {
            "total": report.summary.total,
            "ok": report.summary.ok,
            "corrupt": report.summary.corrupt,
            "missing": report.summary.missing,
        },
        "orphans": report.orphans,
        "corrupt": report.corrupt,
    })
}

fn capability_json(cap: &crate::artifacts::ArtifactsCapability) -> Value {
    json!({
        "contractOk": cap.contract_ok,
        "contract": cap.contract,
        "version": cap.version,
        "read_only": cap.read_only,
        "commands": cap.commands.iter().cloned().collect::<Vec<_>>(),
        // Read-only unit (#1818): mutation chrome stays hidden even
        // when the host advertises it — register/delete/deliver/gc are
        // outside this ticket's accepted operations.
        "mutationCommands": Vec::<String>::new(),
        "kinds": cap.kinds,
        "storageModes": cap.storage_modes,
    })
}

/* ------------------------------ host impl ----------------------------- */

impl SurfaceDataHost {
    /// `ArtifactsSurface` mount path — store refresh heartbeat plus
    /// the TTL capability probe and the debounced registry read. The
    /// shell calls this once per frame while the surface is active.
    pub fn ensure_artifacts(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.artifacts_status.contains_key(machine) {
            return;
        }
        let loading = matches!(
            self.artifacts.state(machine).and_then(|s| s.status.as_ref()),
            None | Some(ArtifactsMachineStatus::Loading)
        );
        if (loading || self.artifacts.refresh_due(machine, now_ms))
            && !self.artifacts_refreshing.contains(machine)
        {
            self.start_artifacts_refresh(bridge, machine, now_ms);
        }
        // `artifactsCapability` — the 30 s/10 s TTL probe cache; an
        // expired or missing entry re-probes once (inflight dedup).
        if self.artifacts.cached_capability(machine, now_ms).is_none()
            && self.artifacts.begin_capability_probe(machine)
        {
            let id = self.call_id("art-cap-probe");
            self.pending.insert(
                id.clone(),
                PendingCall::ArtifactsProbe {
                    machine: machine.to_string(),
                },
            );
            let _ = bridge.plugin_call(
                machine,
                PluginCallSpec {
                    plugin: (ARTIFACTS_PLUGIN_ID).to_string(),
                    command: ("capability").to_string(),
                    args: Vec::new(),
                    stdin: None,
                    timeout_ms: None,
                },
                &id,
            );
        }
        self.ensure_artifacts_registry(bridge, machine, now_ms);
    }

    /// `useDebouncedOptions` + the registry `export` effect — issue the
    /// filtered read once the debounce deadline passes and the
    /// effective options differ from the last issued key.
    fn ensure_artifacts_registry(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        enum Step {
            Skip,
            Issue { args: Vec<String>, revision: u64 },
        }
        let step = {
            let dialog = self
                .artifacts_dialogs
                .entry(machine.to_string())
                .or_default();
            let due = dialog
                .filters_changed_ms
                .map(|t| now_ms >= t.saturating_add(ARTIFACTS_FILTER_DEBOUNCE_MS))
                .unwrap_or(true);
            if !due || dialog.registry.loading {
                Step::Skip
            } else {
                let key = registry_options_key(&dialog.filters);
                if dialog.registry_key.as_deref() == Some(key.as_str()) {
                    Step::Skip
                } else {
                    dialog.registry.loading = true;
                    dialog.registry.error = None;
                    dialog.registry_key = Some(key);
                    dialog.registry_revision += 1;
                    let revision = dialog.registry_revision;
                    Step::Issue {
                        args: artifacts_read_args(&filters_options(&dialog.filters)),
                        revision,
                    }
                }
            }
        };
        let Step::Issue { args, revision } = step else {
            return;
        };
        if self.pending.values().any(|call| {
            matches!(call, PendingCall::ArtifactsRegistry { machine: m, .. } if m == machine)
        }) {
            return;
        }
        let id = self.call_id("art-registry");
        self.pending.insert(
            id.clone(),
            PendingCall::ArtifactsRegistry {
                machine: machine.to_string(),
                revision,
            },
        );
        let _ = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: (ARTIFACTS_PLUGIN_ID).to_string(),
                command: ("export").to_string(),
                args,
                stdin: None,
                timeout_ms: None,
            },
            &id,
        );
    }

    /// Re-arm on intermediate frames so unrelated repaints cannot
    /// swallow the debounce deadline on an otherwise idle terminal.
    pub fn artifacts_debounce_remaining(&self, machine: &str, now_ms: u64) -> Option<u64> {
        let changed = self.artifacts_dialogs.get(machine)?.filters_changed_ms?;
        let deadline = changed.saturating_add(ARTIFACTS_FILTER_DEBOUNCE_MS);
        (deadline > now_ms).then(|| deadline - now_ms)
    }

    /// Surface click/input events — the shell drains `cx.events` and
    /// routes `artifacts:*` plus the header/section button clicks here.
    pub fn artifacts_action(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        event: &str,
        now_ms: u64,
    ) {
        if !self.artifacts_status.contains_key(machine) {
            return;
        }
        match event {
            "click:Refresh artifacts" => {
                if self.artifacts_refreshing.insert(machine.to_string()) {
                    self.start_artifacts_refresh(bridge, machine, now_ms);
                }
            }
            "click:Search:submit" => self.artifacts_run_search(bridge, machine),
            "click:Verify:verify" => self.artifacts_run_verify(bridge, machine),
            _ => {
                if let Some(rest) = event.strip_prefix("artifacts:") {
                    self.artifacts_field_event(machine, rest, now_ms);
                }
            }
        }
    }

    /// `artifacts:{area}:{field}:{value}` — `query` is verbatim (may
    /// contain `:`); `filter` edits the shared kind/pane/creator triple
    /// on BOTH filter structs (the TS `onFiltersChange` /
    /// `onSearchFiltersChange` cross-sync); `search` edits the
    /// search-only `since`/`until` bounds.
    fn artifacts_field_event(&mut self, machine: &str, rest: &str, now_ms: u64) {
        let dialog = self
            .artifacts_dialogs
            .entry(machine.to_string())
            .or_default();
        if let Some(value) = rest.strip_prefix("query:") {
            dialog.query = value.to_string();
            return;
        }
        let is_filter = rest.starts_with("filter:");
        let field_value = rest
            .strip_prefix("filter:")
            .or_else(|| rest.strip_prefix("search:"));
        let Some(field_value) = field_value else {
            return;
        };
        let Some((field, value)) = field_value.split_once(':') else {
            return;
        };
        match field {
            "kind" | "pane" | "creator" => {
                dialog.filters.set(field, value);
                dialog.search_filters.set_shared(field, value);
                dialog.note_filters_changed(now_ms);
            }
            "since" | "until" if !is_filter => {
                if field == "since" {
                    dialog.search_filters.since = value.to_string();
                } else {
                    dialog.search_filters.until = value.to_string();
                }
            }
            _ => {}
        }
    }

    /// `runSearch` — trimmed non-empty query, not already loading;
    /// `since`/`until` pass through `iso_instant` like the TS
    /// `new Date(v).toISOString()` guard (invalid values are omitted,
    /// never sent).
    fn artifacts_run_search(&mut self, bridge: &BridgeHost, machine: &str) {
        let (args, searched) = {
            let Some(dialog) = self.artifacts_dialogs.get_mut(machine) else {
                return;
            };
            let q = dialog.query.trim().to_string();
            if q.is_empty() || dialog.search.loading {
                return;
            }
            dialog.search.loading = true;
            dialog.search.error = None;
            let since = iso_instant(&dialog.search_filters.since);
            let until = iso_instant(&dialog.search_filters.until);
            (
                artifacts_search_args(
                    &q,
                    &search_options(&dialog.search_filters),
                    since.as_deref(),
                    until.as_deref(),
                ),
                q,
            )
        };
        if self.pending.values().any(|call| {
            matches!(call, PendingCall::ArtifactsSearch { machine: m, .. } if m == machine)
        }) {
            return;
        }
        let id = self.call_id("art-search");
        self.pending.insert(
            id.clone(),
            PendingCall::ArtifactsSearch {
                machine: machine.to_string(),
                searched,
            },
        );
        let _ = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: (ARTIFACTS_PLUGIN_ID).to_string(),
                command: ("search").to_string(),
                args,
                stdin: None,
                timeout_ms: None,
            },
            &id,
        );
    }

    /// `runVerify` — whole-index read-only re-check (`verify` with no
    /// args); exit 0 even when unhealthy.
    fn artifacts_run_verify(&mut self, bridge: &BridgeHost, machine: &str) {
        let Some(dialog) = self.artifacts_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.verify.loading {
            return;
        }
        dialog.verify.loading = true;
        dialog.verify.error = None;
        if self.pending.values().any(|call| {
            matches!(call, PendingCall::ArtifactsVerify { machine: m } if m == machine)
        }) {
            return;
        }
        let id = self.call_id("art-verify");
        self.pending.insert(
            id.clone(),
            PendingCall::ArtifactsVerify {
                machine: machine.to_string(),
            },
        );
        let _ = bridge.plugin_call(
            machine,
            PluginCallSpec {
                plugin: (ARTIFACTS_PLUGIN_ID).to_string(),
                command: ("verify").to_string(),
                args: artifacts_verify_args(None),
                stdin: None,
                timeout_ms: None,
            },
            &id,
        );
    }

    /* ------------------------- refresh chain -------------------------- */

    /// `refreshArtifacts` step 0 — inflight dedup + the "reset to
    /// loading (report cleared) unless already ready" transition
    /// (inside `begin_refresh`), then `plugin_list`.
    fn start_artifacts_refresh(&mut self, bridge: &BridgeHost, machine: &str, now_ms: u64) {
        if !self.artifacts.begin_refresh(machine, now_ms) {
            return;
        }
        let id = self.call_id("art-list");
        self.pending.insert(
            id.clone(),
            PendingCall::ArtifactsPluginList {
                machine: machine.to_string(),
            },
        );
        let frame = json!({
            "type": "plugin_list",
            "id": id,
            "machine": machine,
        });
        let _ = bridge.send_client_frame(frame);
    }

    /// `initArtifacts` lifecycle — beside `automations_sync_machines`:
    /// online → refresh, offline|disabled → drop state, first
    /// sight/prune via `onMachines`.
    pub fn artifacts_sync_machines(&mut self, bridge: &BridgeHost, now_ms: u64) {
        let mut keep = HashSet::new();
        let mut transitions = Vec::new();
        for m in &bridge.machines {
            let Some(id) = m.id.clone() else { continue };
            let status = m.status.clone().unwrap_or_default();
            if m.enabled == Some(false) || matches!(status.as_str(), "offline" | "disabled") {
                self.artifacts_status.insert(id, status);
                continue;
            }
            keep.insert(id.clone());
            let prev = self.artifacts_status.insert(id.clone(), status.clone());
            if (prev.is_none() || prev.as_deref() != Some(status.as_str()))
                && status == "online"
            {
                transitions.push(id);
            }
        }
        self.artifacts.prune(&keep);
        self.artifacts_status.retain(|m, _| keep.contains(m));
        self.artifacts_refreshing.retain(|m| keep.contains(m));
        self.artifacts_dialogs.retain(|m, _| keep.contains(m));
        self.pending.retain(|_, call| {
            call.artifacts_machine()
                .is_none_or(|machine| keep.contains(machine))
        });
        for machine in transitions {
            self.start_artifacts_refresh(bridge, &machine, now_ms);
        }
    }

    /// `refreshArtifacts` step 1 — `plugin_list`; gate chain mirrors
    /// the TS: not_installed → disabled → skew → capability.
    pub(super) fn artifacts_plugin_list_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_artifacts_error(&code, &detail);
            self.artifacts.apply_refresh_failed(machine, &classified);
            self.artifacts_settle(machine);
            return;
        }
        let entries = plugin_entries_from_doc(frame.result.as_ref());
        let entry = entries.iter().find(|e| e.plugin_id == ARTIFACTS_PLUGIN_ID);
        match entry {
            None => {
                self.artifacts.apply_unavailable(
                    machine,
                    ArtifactsUnavailableReason::NotInstalled,
                    None,
                );
                self.artifacts_settle(machine);
            }
            Some(e) if !e.enabled => {
                self.artifacts.apply_unavailable(
                    machine,
                    ArtifactsUnavailableReason::Disabled,
                    Some(e.plugin_id.clone()),
                );
                self.artifacts_settle(machine);
            }
            Some(e) => {
                let host_version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(machine))
                    .and_then(|m| m.version.clone());
                if let Some(detail) =
                    plugin_herdr_skew(e.min_herdr_version.as_deref(), host_version.as_deref())
                {
                    self.artifacts.apply_unavailable(
                        machine,
                        ArtifactsUnavailableReason::Incompatible,
                        Some(detail),
                    );
                    self.artifacts_settle(machine);
                    return;
                }
                let id = self.call_id("art-cap");
                self.pending.insert(
                    id.clone(),
                    PendingCall::ArtifactsCapability {
                        machine: machine.to_string(),
                    },
                );
                let _ = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: (ARTIFACTS_PLUGIN_ID).to_string(),
                        command: ("capability").to_string(),
                        args: Vec::new(),
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                );
            }
        }
    }

    /// `refreshArtifacts` step 2 — `capabilityOk` gate →
    /// `incompatible`, pass → the unfiltered `export` read.
    pub(super) fn artifacts_capability_result(
        &mut self,
        machine: &str,
        frame: &RpcResultFrame,
        bridge: &BridgeHost,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_artifacts_error(&code, &detail);
            self.artifacts.apply_refresh_failed(machine, &classified);
            self.artifacts_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match artifacts_capability_ok(&doc) {
            None => {
                let detail = doc
                    .get("contract")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                self.artifacts.apply_unavailable(
                    machine,
                    ArtifactsUnavailableReason::Incompatible,
                    detail,
                );
                self.artifacts_settle(machine);
            }
            Some((contract, version)) => {
                // `setState({kind:"ready", contract, version})` — the
                // TS writes the ready status at the capability gate;
                // the following `export` only fills `report`.
                self.artifacts
                    .apply_capability_ready(machine, contract.clone(), version.clone());
                let id = self.call_id("art-export");
                self.pending.insert(
                    id.clone(),
                    PendingCall::ArtifactsExport {
                        machine: machine.to_string(),
                        contract: contract.clone(),
                        version: version.clone(),
                    },
                );
                let _ = bridge.plugin_call(
                    machine,
                    PluginCallSpec {
                        plugin: (ARTIFACTS_PLUGIN_ID).to_string(),
                        command: ("export").to_string(),
                        args: Vec::new(),
                        stdin: None,
                        timeout_ms: None,
                    },
                    &id,
                );
            }
        }
    }

    /// `refreshArtifacts` step 3 — `export`; a parse failure routes
    /// through `apply_export_failed` (`plugin_bad_output` classified
    /// as incompatible, last-good report retained when ready).
    pub(super) fn artifacts_export_result(
        &mut self,
        machine: &str,
        contract: &str,
        version: &str,
        frame: &RpcResultFrame,
    ) {
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let classified = classify_artifacts_error(&code, &detail);
            self.artifacts
                .apply_export_failed(machine, contract, version, &classified);
            self.artifacts_settle(machine);
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match artifacts_export_from_doc(&doc) {
            Some(report) => {
                self.artifacts.apply_export_ready(machine, report);
                self.artifacts_settle(machine);
            }
            None => {
                let classified = classify_artifacts_error(
                    "plugin_bad_output",
                    &artifacts_bad_output("export"),
                );
                self.artifacts
                    .apply_export_failed(machine, contract, version, &classified);
                self.artifacts_settle(machine);
            }
        }
    }

    /// `artifactsCapability` probe result — caches the verdict under
    /// the store TTL (ok 30 s / failure 10 s) and releases the
    /// inflight slot.
    pub(super) fn artifacts_probe_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let cap = if frame.ok {
            artifacts_capability_from_doc(frame.result.as_ref().unwrap_or(&Value::Null))
        } else {
            None
        };
        self.artifacts
            .cache_capability(machine, cap, self.frame_now_ms);
        self.artifacts.end_capability_probe(machine);
    }

    /// Registry-section `export` result — applies only while the
    /// issued revision is still current (the TS `cancelled` guard).
    pub(super) fn artifacts_registry_result(
        &mut self,
        machine: &str,
        revision: u64,
        frame: &RpcResultFrame,
    ) {
        let Some(dialog) = self.artifacts_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.registry_revision != revision {
            return;
        }
        dialog.registry.loading = false;
        if !frame.ok {
            dialog.registry.error = Some(artifacts_frame_error_text(frame));
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match artifacts_export_from_doc(&doc) {
            Some(report) => {
                dialog.registry.report = Some(report);
                dialog.registry.error = None;
            }
            None => {
                dialog.registry.error = Some(artifacts_error_text(
                    &classify_artifacts_error(
                        "plugin_bad_output",
                        &artifacts_bad_output("export"),
                    ),
                    None,
                ));
            }
        }
    }

    /// `search` result — the slot goes ready only on a parseable
    /// document; `searched` echoes the submitted query verbatim.
    pub(super) fn artifacts_search_result(
        &mut self,
        machine: &str,
        searched: &str,
        frame: &RpcResultFrame,
    ) {
        let Some(dialog) = self.artifacts_dialogs.get_mut(machine) else {
            return;
        };
        dialog.search.loading = false;
        if !frame.ok {
            dialog.search.error = Some(artifacts_frame_error_text(frame));
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match artifacts_search_from_doc(&doc) {
            Some(report) => {
                dialog.search.report = Some(report);
                dialog.search.searched = Some(searched.to_string());
                dialog.search.error = None;
            }
            None => {
                dialog.search.error = Some(artifacts_error_text(
                    &classify_artifacts_error(
                        "plugin_bad_output",
                        &artifacts_bad_output("search"),
                    ),
                    None,
                ));
            }
        }
    }

    /// `verify` result — whole-index health report.
    pub(super) fn artifacts_verify_result(&mut self, machine: &str, frame: &RpcResultFrame) {
        let Some(dialog) = self.artifacts_dialogs.get_mut(machine) else {
            return;
        };
        dialog.verify.loading = false;
        if !frame.ok {
            dialog.verify.error = Some(artifacts_frame_error_text(frame));
            return;
        }
        let doc = frame.result.clone().unwrap_or(Value::Null);
        match artifacts_verify_from_doc(&doc) {
            Some(report) => {
                dialog.verify.report = Some(report);
                dialog.verify.error = None;
            }
            None => {
                dialog.verify.error = Some(artifacts_error_text(
                    &classify_artifacts_error(
                        "plugin_bad_output",
                        &artifacts_bad_output("verify"),
                    ),
                    None,
                ));
            }
        }
    }

    fn artifacts_settle(&mut self, machine: &str) {
        self.artifacts.end_refresh(machine);
        self.artifacts_refreshing.remove(machine);
    }

    /* ------------------------------ props ------------------------------ */

    /// `ArtifactsSurfaceView` props — the fixture `FixtureProps` JSON
    /// shape fed from the live store/dialog state.
    pub fn artifacts_props(&mut self, machine: &str) -> Value {
        let state = self.artifacts.state(machine);
        let status = match state.and_then(|s| s.status.as_ref()) {
            None | Some(ArtifactsMachineStatus::Loading) => json!({ "kind": "loading" }),
            Some(ArtifactsMachineStatus::Ready { contract, version }) => {
                json!({ "kind": "ready", "contract": contract, "version": version })
            }
            Some(ArtifactsMachineStatus::Unavailable { reason, detail }) => {
                json!({ "kind": "unavailable", "reason": reason.as_str(), "detail": detail })
            }
        };
        let report = state.and_then(|s| s.report.as_ref()).map(index_report_json);
        let report_error = state.and_then(|s| s.report_error.as_ref()).cloned();
        // The surface capability probe — `undefined`/`null` both hide
        // mutation chrome; kinds fall back inside the renderer.
        let cap = self
            .artifacts
            .cached_capability(machine, self.frame_now_ms)
            .flatten()
            .map(|c| capability_json(&c));
        let dialog = self.artifacts_dialogs.get(machine);
        let mut props = json!({
            "status": status,
            "report": report,
            "reportError": report_error,
            "cap": cap,
            "refreshing": self.artifacts_refreshing.contains(machine),
        });
        if let Some(d) = dialog {
            props["filters"] = json!({
                "kind": d.filters.kind,
                "paneId": d.filters.pane_id,
                "createdBy": d.filters.created_by,
            });
            props["searchFilters"] = json!({
                "kind": d.search_filters.kind,
                "paneId": d.search_filters.pane_id,
                "createdBy": d.search_filters.created_by,
                "since": d.search_filters.since,
                "until": d.search_filters.until,
            });
            props["registry"] = json!({
                "active": filters_active(&d.filters),
                "loading": d.registry.loading,
                "error": d.registry.error,
                "report": d.registry.report.as_ref().map(index_report_json),
            });
            props["search"] = json!({
                "query": d.query,
                "loading": d.search.loading,
                "error": d.search.error,
                "searched": d.search.searched,
                "report": d.search.report.as_ref().map(index_report_json),
            });
            props["verify"] = json!({
                "loading": d.verify.loading,
                "error": d.verify.error,
                "report": d.verify.report.as_ref().map(verify_report_json),
            });
        } else {
            props["filters"] = json!({"kind":"","paneId":"","createdBy":""});
            props["searchFilters"] = json!({
                "kind":"","paneId":"","createdBy":"","since":"","until":""
            });
            props["registry"] = json!({
                "active": false, "loading": false, "error": null, "report": null
            });
            props["search"] = json!({
                "query":"", "loading": false, "error": null,
                "searched": null, "report": null
            });
            props["verify"] = json!({
                "loading": false, "error": null, "report": null
            });
        }
        props
    }
}

impl PendingCall {
    pub(super) fn artifacts_machine(&self) -> Option<&str> {
        match self {
            Self::ArtifactsPluginList { machine }
            | Self::ArtifactsCapability { machine }
            | Self::ArtifactsExport { machine, .. }
            | Self::ArtifactsProbe { machine }
            | Self::ArtifactsRegistry { machine, .. }
            | Self::ArtifactsSearch { machine, .. }
            | Self::ArtifactsVerify { machine } => Some(machine),
            _ => None,
        }
    }
}
