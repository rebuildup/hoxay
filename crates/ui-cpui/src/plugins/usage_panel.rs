//! The mounted Usage panel shares discovery, capability and quota with
//! the context card. Only the three index reads depend on panel filters.

use super::{
    rpc_error_parts, BridgeHost, PendingCall, PluginCallSpec, RpcResultFrame, SurfaceDataHost,
};
use crate::usage::*;
use serde_json::{json, Value};

impl PendingCall {
    pub(super) fn usage_machine(&self) -> Option<&str> {
        match self {
            Self::UsagePluginList { machine }
            | Self::UsageCapability { machine }
            | Self::UsageQuota { machine, .. }
            | Self::UsageSection { machine, .. } => Some(machine),
            _ => None,
        }
    }
}

impl SurfaceDataHost {
    pub(super) fn send_usage_call(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        id: &str,
        command: &str,
        args: Vec<String>,
        timeout_ms: Option<u64>,
    ) {
        let spec = PluginCallSpec {
            plugin: USAGE_PLUGIN_ID.to_owned(),
            command: command.to_owned(),
            args,
            stdin: None,
            timeout_ms,
        };
        if let Err(error) = bridge.plugin_call(machine, spec, id) {
            self.usage_send_failed(machine, id, error);
        }
    }

    /// A local send failure will never receive a corresponding rpc_result.
    pub(super) fn usage_send_failed(&mut self, machine: &str, id: &str, detail: String) {
        let error = describe_usage_error("plugin_error", &detail, None);
        match self.pending.remove(id) {
            Some(PendingCall::UsageQuota {
                contract, version, ..
            }) => {
                self.usage
                    .apply_quota_error(machine, contract, version, error);
            }
            Some(PendingCall::UsageSection {
                command, revision, ..
            }) => {
                if let Some(dialog) = self.usage_dialogs.get_mut(machine) {
                    if dialog.revision == revision {
                        set_section_error(dialog, command, error);
                    }
                }
                return;
            }
            _ => self
                .usage
                .apply_unavailable(machine, UsageUnavailableReason::Error, Some(detail)),
        }
        self.usage_settle(machine);
    }

    pub(super) fn ensure_usage_sections(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        now_ms: u64,
    ) {
        if !matches!(
            self.usage.state(machine).and_then(|s| s.status.as_ref()),
            Some(UsageMachineStatus::Ready { .. })
        ) {
            return;
        }
        // A cached Ready status can outlive the capability after a long
        // sleep or slow quota read. Do not show stale sources or issue
        // filtered reads until discovery has authorized them again.
        let cap = self.usage.capability_lookup(machine, now_ms).flatten();
        if cap.is_none() {
            if let Some(dialog) = self.usage_dialogs.get_mut(machine) {
                dialog.capability = UsageCapabilityProbe::Probing;
                if dialog.issued_key.is_some() {
                    dialog.reset_sections();
                }
            }
        }
        // A manual refresh keeps the old quota visible, but an old Ready
        // status cannot authorize new reads before discovery has settled.
        if self.pending.values().any(|call| {
            matches!(call,
                PendingCall::UsagePluginList { machine: target }
                | PendingCall::UsageCapability { machine: target } if target == machine
            )
        }) {
            return;
        }
        let Some(cap) = cap else {
            // No discovery is pending. A quota request from the expired
            // generation must neither block a re-probe nor overwrite it.
            self.pending.retain(|_, call| {
                !matches!(call,
                    PendingCall::UsageQuota { machine: target, .. } if target.as_str() == machine
                )
            });
            self.usage.end_refresh(machine);
            self.start_usage_refresh(bridge, machine, now_ms);
            return;
        };
        let dialog = self
            .usage_dialogs
            .entry(machine.to_owned())
            .or_insert_with(|| UsageDialog::new(machine));
        if !matches!(&dialog.capability, UsageCapabilityProbe::Ready(current) if current == cap) {
            dialog.capability = UsageCapabilityProbe::Ready(cap.clone());
        }
        let Some(key) = dialog.sections_due(now_ms) else {
            return;
        };
        if invalid_period(dialog) {
            return;
        }
        let args = aggregation_args(&dialog.aggregation_args());
        let revision = dialog.revision;
        dialog.note_sections_issued(key);
        for command in ["usage", "cost", "divergence"] {
            let id = self.call_id("usage-section");
            self.pending.insert(
                id.clone(),
                PendingCall::UsageSection {
                    machine: machine.to_owned(),
                    command,
                    revision,
                },
            );
            self.send_usage_call(
                bridge,
                machine,
                &id,
                command,
                args.clone(),
                Some(USAGE_AGGREGATION_TIMEOUT_MS),
            );
        }
    }

    pub(super) fn usage_section_result(
        &mut self,
        machine: &str,
        command: &str,
        revision: u64,
        frame: &RpcResultFrame,
    ) {
        let Some(dialog) = self.usage_dialogs.get_mut(machine) else {
            return;
        };
        if dialog.revision != revision {
            return;
        }
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            let fields = frame.error.as_ref().and_then(|e| e.get("fields"));
            set_section_error(
                dialog,
                command,
                describe_usage_error(&code, &detail, fields),
            );
            return;
        }
        let doc = frame.result.as_ref().unwrap_or(&Value::Null);
        let parsed = match command {
            "usage" => usage_report_from_doc(doc).map(|report| dialog.usage.report = Some(report)),
            "cost" => usage_cost_from_doc(doc).map(|report| dialog.cost.report = Some(report)),
            "divergence" => {
                divergence_from_doc(doc).map(|report| dialog.divergence.report = Some(report))
            }
            _ => return,
        };
        if parsed.is_none() {
            let detail = format!("usage plugin returned an unrecognized {command} document");
            set_section_error(
                dialog,
                command,
                describe_usage_error("plugin_bad_output", &detail, None),
            );
        }
    }

    /// Re-arm on intermediate frames so unrelated repaints cannot swallow
    /// the debounce deadline on an otherwise idle terminal.
    pub fn usage_debounce_remaining(&self, machine: &str, now_ms: u64) -> Option<u64> {
        let changed = self.usage_dialogs.get(machine)?.filters_changed_ms?;
        let deadline = changed.saturating_add(USAGE_FILTER_DEBOUNCE_MS);
        (deadline > now_ms).then(|| deadline - now_ms)
    }

    /// Called after rendering, before the next mounted-surface pump.
    pub fn usage_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str, now_ms: u64) {
        if !self.usage_status.contains_key(machine) {
            return;
        }
        if event == "click:Refresh usage" {
            if self.usage_refreshing.insert(machine.to_owned()) {
                bridge.hub().plugins().invalidate(machine);
                // Supersede a background refresh as well as in-flight
                // aggregates. call_id never reuses retired request ids.
                self.pending
                    .retain(|_, call| call.usage_machine() != Some(machine));
                self.usage.end_refresh(machine);
                if let Some(dialog) = self.usage_dialogs.get_mut(machine) {
                    dialog.reset_sections();
                }
                self.start_usage_refresh(bridge, machine, now_ms);
            }
            return;
        }
        let Some(dialog) = self.usage_dialogs.get_mut(machine) else {
            return;
        };
        let Some((field, value)) = event.strip_prefix("usage:").and_then(|e| e.split_once(':'))
        else {
            return;
        };
        let input = match field {
            "provider" => &mut dialog.provider,
            "from" => &mut dialog.from,
            "to" => &mut dialog.to,
            "dimension" => {
                if let Some(dimension) = UsageBreakdownDimension::ALL
                    .into_iter()
                    .find(|d| d.as_str() == value)
                {
                    dialog.dimension = dimension;
                }
                return;
            }
            _ => return,
        };
        if input.as_str() != value {
            *input = value.to_owned();
            dialog.note_filters_changed(now_ms);
        }
    }

    pub fn usage_props(&self, machine: &str) -> Value {
        let offline = !self.usage_status.contains_key(machine);
        let state = self.usage.state(machine);
        let dialog = self.usage_dialogs.get(machine);
        let status = match state.and_then(|s| s.status.as_ref()) {
            Some(UsageMachineStatus::Ready { contract, version }) => {
                json!({"kind":"ready", "contract":contract, "version":version})
            }
            Some(UsageMachineStatus::Unavailable { reason, detail }) => {
                json!({"kind":"unavailable", "reason":reason.as_str(), "detail":detail})
            }
            _ if offline => {
                json!({"kind":"unavailable", "reason":"unreachable",
                    "detail":"Connect or enable this machine to refresh usage."})
            }
            _ => json!({"kind":"loading"}),
        };
        let mut props = json!({
            "machine": machine,
            "state": {
                "status": status,
                "quota": state.and_then(|s| s.quota.as_ref()).map(usage_quota_report_json),
                "quotaError": state.and_then(|s| s.quota_error.as_ref()).map(usage_error_info_json),
            },
            "offline": offline,
            "refreshing": self.usage_refreshing.contains(machine),
        });
        if let Some(d) = dialog {
            if let UsageCapabilityProbe::Ready(cap) = &d.capability {
                props["capability"] = usage_capability_json(cap);
            }
            props["filters"] = json!({
                "provider":d.provider, "from":d.from, "to":d.to, "invalid":invalid_period(d),
            });
            props["usage"] = json!({
                "live": true,
                "dimension": d.dimension.as_str(),
                "report": d.usage.report.as_ref().map(usage_report_json),
                "error": d.usage.error.as_ref().map(usage_error_info_json),
            });
            props["cost"] = json!({
                "live": true,
                "report": d.cost.report.as_ref().map(usage_cost_report_json),
                "error": d.cost.error.as_ref().map(usage_error_info_json),
            });
            props["divergence"] = json!({
                "report": d.divergence.report.as_ref().map(usage_divergence_report_json),
                "error": d.divergence.error.as_ref().map(usage_error_info_json),
            });
        }
        props
    }
}

fn invalid_period(dialog: &UsageDialog) -> bool {
    [&dialog.from, &dialog.to]
        .into_iter()
        .any(|v| !v.trim().is_empty() && iso_instant(v).is_none())
}

fn set_section_error(dialog: &mut UsageDialog, command: &str, error: UsageErrorInfo) {
    match command {
        "usage" => dialog.usage.error = Some(error),
        "cost" => dialog.cost.error = Some(error),
        "divergence" => dialog.divergence.error = Some(error),
        _ => {}
    }
}

// The surface reads a subset of each validated document, with cost rows
// flattened and cache token rows nested under `providers`.
fn usage_error_info_json(e: &UsageErrorInfo) -> Value {
    json!({ "summary": e.summary, "detail": e.detail })
}

fn usage_cache_info_json(c: &UsageCacheInfo) -> Value {
    json!({ "hit": c.hit, "age_seconds": c.age_seconds })
}

fn usage_quota_window_json(w: &UsageQuotaWindow) -> Value {
    json!({
        "id": w.id,
        "label": w.label,
        "kind": w.kind,
        "used_percent": w.used_percent,
        "resets_at": w.resets_at,
        "window_duration_mins": w.window_duration_mins,
    })
}

fn usage_quota_windows_json(windows: &[UsageQuotaWindow]) -> Value {
    Value::Array(windows.iter().map(usage_quota_window_json).collect())
}

fn usage_quota_provider_json(p: &UsageQuotaProvider) -> Value {
    json!({
        "provider": p.provider,
        "status": p.status,
        "detail": p.detail,
        "plan": p.plan,
        "windows": usage_quota_windows_json(&p.windows),
        "checked_at": p.checked_at,
        "stale": p.stale,
        "stale_reason": p.stale_reason,
        "reset_credits_available": p.reset_credits_available,
        "cache": p.cache.as_ref().map(usage_cache_info_json),
    })
}

fn usage_quota_account_json(a: &UsageQuotaAccount) -> Value {
    json!({
        "account": a.account,
        "provider": a.provider,
        "status": a.status,
        "detail": a.detail,
        "plan": a.plan,
        "windows": usage_quota_windows_json(&a.windows),
    })
}

fn usage_quota_hub_json(h: &UsageQuotaHub) -> Value {
    json!({
        "id": h.id,
        "status": h.status,
        "detail": h.detail,
        "stale": h.stale,
        "stale_reason": h.stale_reason,
        "endpoint": h.endpoint,
        "accounts": h.accounts.iter().map(usage_quota_account_json).collect::<Vec<_>>(),
    })
}

fn usage_quota_report_json(q: &UsageQuotaReport) -> Value {
    json!({
        "cache_ttl_seconds": q.cache_ttl_seconds,
        "providers": q.providers.iter().map(usage_quota_provider_json).collect::<Vec<_>>(),
        "hubs": q.hubs.iter().map(usage_quota_hub_json).collect::<Vec<_>>(),
    })
}

fn usage_totals_json(t: &UsageTotals) -> Value {
    json!({
        "events": t.events,
        "input_tokens": t.input_tokens,
        "output_tokens": t.output_tokens,
        "cache_read_input_tokens": t.cache_read_input_tokens,
        "cache_creation_input_tokens": t.cache_creation_input_tokens,
        "thinking_tokens": t.thinking_tokens,
        "total_tokens": t.total_tokens,
        "provider_reported_cost_usd": t.provider_reported_cost_usd,
        "provider_reported_cost_events": t.provider_reported_cost_events,
    })
}

fn usage_breakdown_entry_json(e: &UsageBreakdownEntry) -> Value {
    json!({
        "key": e.key,
        "events": e.events,
        "input_tokens": e.input_tokens,
        "output_tokens": e.output_tokens,
        "cache_read_input_tokens": e.cache_read_input_tokens,
        "cache_creation_input_tokens": e.cache_creation_input_tokens,
        "total_tokens": e.total_tokens,
        "thinking_tokens": e.thinking_tokens,
        "provider_reported_cost_usd": e.provider_reported_cost_usd,
    })
}

fn usage_breakdowns_entries_json(entries: &[UsageBreakdownEntry]) -> Value {
    Value::Array(entries.iter().map(usage_breakdown_entry_json).collect())
}

fn usage_breakdowns_json(b: &UsageBreakdowns) -> Value {
    json!({
        "by_provider": usage_breakdowns_entries_json(&b.by_provider),
        "by_model": usage_breakdowns_entries_json(&b.by_model),
        "by_host": usage_breakdowns_entries_json(&b.by_host),
        "by_project": usage_breakdowns_entries_json(&b.by_project),
        "by_session": usage_breakdowns_entries_json(&b.by_session),
        "by_pane": usage_breakdowns_entries_json(&b.by_pane),
    })
}

fn usage_coverage_json(c: &UsageCoverage) -> Value {
    json!({
        "sessions_total": c.sessions_total,
        "sessions_ok": c.sessions_ok,
        "sessions_with_issues": c.sessions_with_issues,
        "sessions_stale": c.sessions_stale,
        "sessions_events_missing": c.sessions_events_missing,
    })
}

fn usage_source_json(s: &UsageSource) -> Value {
    json!({ "complete": s.complete })
}

fn usage_report_json(r: &UsageReport) -> Value {
    json!({
        "totals": usage_totals_json(&r.totals),
        "cache_tokens": {
            "providers": r.cache_tokens.iter().map(|p: &UsageCacheTokenProvider| json!({
                "provider": p.provider,
                "status": p.status,
                "events": p.events,
                "cache_read_input_tokens": p.cache_read_input_tokens,
                "cache_creation_input_tokens": p.cache_creation_input_tokens,
                "detail": p.detail,
            })).collect::<Vec<_>>(),
        },
        "breakdowns": usage_breakdowns_json(&r.breakdowns),
        "coverage": usage_coverage_json(&r.coverage),
        "source": r.source.as_ref().map(usage_source_json),
        "warnings": r.warnings,
        "hint": r.hint,
    })
}

fn usage_cost_block_json(c: &UsageCostBlock) -> Value {
    json!({
        "disclaimer": c.disclaimer,
        "estimated_cost_usd": c.estimated_cost_usd,
        "estimate_complete": c.estimate_complete,
        "priced_models": c.priced_models,
        "unpriced_models": c.unpriced_models.iter().map(|u: &UsageUnpricedModel| json!({
            "key": u.key,
        })).collect::<Vec<_>>(),
        "provider_reported_cost_usd": c.provider_reported_cost_usd,
        "pricing": c.pricing.as_ref().map(|p: &UsagePricingInfo| json!({
            "status": p.status,
            "known_models": p.known_models,
            "user_overrides": p.user_overrides,
        })),
        "by_model": c.by_model.iter().map(|m: &UsageCostModelRow| {
            let mut row = usage_breakdown_entry_json(&m.entry);
            row["estimated_cost_usd"] = json!(m.estimated_cost_usd);
            row["cost_source"] = json!(m.cost_source);
            row
        }).collect::<Vec<_>>(),
    })
}

fn usage_cost_report_json(c: &UsageCostReport) -> Value {
    // `CostReportProps` flattens `ReportProps` — merge the report
    // fields with the `cost` key at the top level.
    let mut report = usage_report_json(&c.report);
    if let Value::Object(map) = &mut report {
        map.insert(
            "cost".to_string(),
            c.cost
                .as_ref()
                .map(usage_cost_block_json)
                .unwrap_or(Value::Null),
        );
    }
    report
}

fn usage_divergence_quota_json(q: &UsageDivergenceQuota) -> Value {
    json!({
        "status": q.status,
        "plan": q.plan,
        "stale": q.stale,
        "windows": usage_quota_windows_json(&q.windows),
    })
}

fn usage_divergence_comparison_json(c: &UsageDivergenceComparison) -> Value {
    json!({
        "provider": c.provider,
        "verdict": c.verdict,
        "detail": c.detail,
        "quota": c.quota.as_ref().map(usage_divergence_quota_json),
        "measured": c.measured.as_ref().map(|m: &UsageDivergenceMeasured| json!({
            "events": m.events,
            "total_tokens": m.total_tokens,
        })),
        "window_alignment": c.window_alignment,
    })
}

fn usage_divergence_report_json(d: &UsageDivergenceReport) -> Value {
    json!({
        "comparisons": d.comparisons.iter().map(usage_divergence_comparison_json).collect::<Vec<_>>(),
        "notes": d.notes,
        "hint": d.hint,
    })
}

fn usage_capability_json(c: &UsageCapability) -> Value {
    json!({
        "contract": c.contract,
        "version": c.version,
        "sources": c.sources.iter().map(|s| json!({
            "id": s.id,
            "status": s.status,
            "detail": s.detail,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_host::LOCAL_MACHINE;
    use crate::mount::MountCx;
    use protocol_codec::ClientFrame;
    use std::{cell::RefCell, rc::Rc};

    /// Record decoded client frames before the isolated host's hub, then
    /// feed fixture replies through the normal server-frame queue and pump.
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
            assert!(bridge.wire_log().is_some());
            bridge.machines[0].status = Some("online".into());
            let mut data = SurfaceDataHost::new();
            data.usage_sync_machines(&bridge, 0);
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
                            && plugin == "rebuildup.usage"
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

        fn discover(&mut self, machine: &str) -> Value {
            let list = self.take(machine, "plugin_list");
            self.reply(
                &list,
                json!({"plugins":[{
                    "plugin_id":"rebuildup.usage", "plugin_root":"/fixture/usage", "enabled":true
                }]}),
            );
            let cap = self.take(machine, "capability");
            self.reply(
                &cap,
                json!({
                    "contract":"herdr-plugins.usage/v1", "version":"1", "read_only":true,
                    "commands":["usage","quota","cost","divergence"],
                    "sources":[{"id":"conversations-index","status":"available"}]
                }),
            );
            self.data.ensure_usage(&self.bridge, machine, self.now);
            self.take(machine, "quota")
        }

        fn action(&mut self, event: &str) {
            self.data
                .usage_action(&self.bridge, LOCAL_MACHINE, event, self.now);
        }
    }

    fn report(events: u32, tokens: u32) -> Value {
        json!({
            "contract":"herdr-plugins.usage/v1",
            "totals":{"events":events,"total_tokens":tokens},
            "coverage":{"sessions_total":2, "sessions_ok":2},
            "breakdowns":{"by_model":[{"key":"model-a","events":events,"total_tokens":tokens}]}
        })
    }

    #[test]
    fn quota_and_section_failures_do_not_hide_success_or_invent_zeros() {
        let mut rig = Rig::new();
        assert_eq!(
            rig.data.usage_props(LOCAL_MACHINE)["state"]["status"]["kind"],
            "loading"
        );
        let quota = rig.discover(LOCAL_MACHINE);
        let props = rig.data.usage_props(LOCAL_MACHINE);
        assert_eq!(props["capability"]["sources"][0]["status"], "available");
        assert!(props["usage"]["report"].is_null() && props["usage"]["error"].is_null());
        let timeout = json!({"error":{"code":"plugin_timeout","message":"expired","fields":{"hint":"retry"}}});
        rig.reply(&quota, timeout.clone());
        let cost = rig.take(LOCAL_MACHINE, "cost");
        rig.reply(&cost, timeout);
        let usage = rig.take(LOCAL_MACHINE, "usage");
        rig.reply(&usage, report(0, 0));
        let divergence = rig.take(LOCAL_MACHINE, "divergence");
        rig.reply(&divergence, json!({"contract":"foreign","comparisons":[]}));
        assert!(rig.bridge.machine_errors.is_empty());
        let props = rig.data.usage_props(LOCAL_MACHINE);
        assert_eq!(props["state"]["status"]["kind"], "ready");
        assert_eq!(props["state"]["quotaError"]["summary"], "timed out (retry)");
        assert_eq!(props["usage"]["report"]["totals"]["events"], 0.0);
        assert_eq!(props["cost"]["error"]["detail"], "expired");
        assert!(props["cost"]["report"].is_null());
        assert!(props["divergence"]["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("unrecognized"));

        rig.action("click:Refresh usage");
        assert_eq!(rig.data.usage_props(LOCAL_MACHINE)["refreshing"], true);
        let quota = rig.discover(LOCAL_MACHINE);
        rig.reply(&quota, json!({"providers":[],"hubs":[]}));
        let mut estimated = report(1, 54);
        estimated["cost"] = json!({"estimated_cost_usd":0.01,"estimate_complete":true});
        let cost = rig.take(LOCAL_MACHINE, "cost");
        rig.reply(&cost, estimated);
        let usage = rig.take(LOCAL_MACHINE, "usage");
        rig.reply(&usage, report(1, 54));
        let divergence = rig.take(LOCAL_MACHINE, "divergence");
        rig.reply(&divergence, json!({"comparisons":[]}));
        let props = rig.data.usage_props(LOCAL_MACHINE);
        assert_eq!(props["refreshing"], false);
        assert!(props["state"]["quotaError"].is_null());
        assert_eq!(props["cost"]["report"]["cost"]["estimated_cost_usd"], 0.01);
        for section in ["usage", "cost", "divergence"] {
            assert!(props[section]["error"].is_null() && props[section]["report"].is_object());
        }
    }

    #[test]
    fn provider_and_inclusive_period_replace_totals_after_one_debounce() {
        let mut rig = Rig::new();
        rig.discover(LOCAL_MACHINE);
        let all = rig.take(LOCAL_MACHINE, "usage");
        assert!(all["args"].is_null());
        rig.reply(&all, report(4, 150));
        assert_eq!(
            rig.data.usage_props(LOCAL_MACHINE)["usage"]["report"]["totals"]["total_tokens"],
            150.0
        );
        rig.take(LOCAL_MACHINE, "cost");
        rig.take(LOCAL_MACHINE, "divergence");
        rig.action("usage:provider: team-a ");
        rig.action("usage:from:2026-02-01T10:00:00.000Z");
        rig.action("usage:to:2026-02-01T11:00:00.000Z");
        assert!(rig.data.usage_props(LOCAL_MACHINE)["usage"]["report"].is_null());
        rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, 399);
        assert_eq!(
            rig.data.usage_debounce_remaining(LOCAL_MACHINE, 399),
            Some(1)
        );
        assert!(rig.sent.borrow().is_empty());
        rig.now = 400;
        rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, rig.now);
        for command in ["usage", "cost", "divergence"] {
            let call = rig.take(LOCAL_MACHINE, command);
            assert_eq!(call["timeout_ms"], 60000);
            assert_eq!(
                call["args"],
                json!([
                    "--provider",
                    "team-a",
                    "--from",
                    "2026-02-01T10:00:00.000Z",
                    "--to",
                    "2026-02-01T11:00:00.000Z"
                ])
            );
            if command == "usage" {
                // Independent fixture ledger: only two events match both selectors.
                let args = call["args"].as_array().unwrap();
                let selected: Vec<u32> = [
                    ("team-a", "2026-02-01T09:00:00.000Z", 20),
                    ("team-a", "2026-02-01T10:00:00.000Z", 30),
                    ("team-a", "2026-02-01T11:00:00.000Z", 40),
                    ("team-b", "2026-02-01T10:00:00.000Z", 60),
                ]
                .into_iter()
                .filter_map(|(provider, at, tokens)| {
                    (provider == args[1].as_str().unwrap()
                        && at >= args[3].as_str().unwrap()
                        && at <= args[5].as_str().unwrap())
                    .then_some(tokens)
                })
                .collect();
                rig.reply(&call, report(selected.len() as u32, selected.iter().sum()));
            }
        }
        rig.action("usage:dimension:by_model");
        rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, 800);
        assert!(rig.sent.borrow().is_empty());
        let props = rig.data.usage_props(LOCAL_MACHINE);
        assert_eq!(props["usage"]["dimension"], "by_model");
        assert_eq!(
            props["usage"]["report"]["breakdowns"]["by_model"][0]["key"],
            "model-a"
        );
        assert_eq!(props["usage"]["report"]["totals"]["total_tokens"], 70.0);
        assert_eq!(props["usage"]["report"]["totals"]["events"], 2.0);
        rig.action("usage:from:2026-02-");
        rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, 900);
        assert_eq!(
            rig.data.usage_props(LOCAL_MACHINE)["filters"]["invalid"],
            true
        );
        assert!(rig.sent.borrow().is_empty());
    }

    #[test]
    fn offline_disables_refresh_but_online_plugin_failure_allows_retry() {
        let mut rig = Rig::new();
        let initial = rig.take(LOCAL_MACHINE, "plugin_list");
        rig.reply(
            &initial,
            json!({"error":{"code":"plugin_timeout","message":"expired"}}),
        );
        let unavailable = rig.data.usage_props(LOCAL_MACHINE);
        assert_eq!(unavailable["state"]["status"]["kind"], "unavailable");
        assert_eq!(unavailable["offline"], false);
        assert_eq!(unavailable["refreshing"], false);
        rig.action("click:Refresh usage");
        assert_eq!(rig.data.usage_props(LOCAL_MACHINE)["refreshing"], true);
        rig.take(LOCAL_MACHINE, "plugin_list");

        for status in ["offline", "disabled"] {
            rig.bridge.machines[0].status = Some(status.into());
            rig.data.usage_sync_machines(&rig.bridge, 1);
            let props = rig.data.usage_props(LOCAL_MACHINE);
            assert_eq!(props["state"]["status"]["reason"], "unreachable");
            assert_eq!(props["offline"], true);
            assert_eq!(props["refreshing"], false);
            rig.action("click:Refresh usage");
            rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, 2);
            assert!(rig.sent.borrow().is_empty());
        }
        rig.bridge.machines[0].status = Some("online".into());
        rig.data.usage_sync_machines(&rig.bridge, 3);
        rig.take(LOCAL_MACHINE, "plugin_list");
        assert_eq!(rig.data.usage_props(LOCAL_MACHINE)["offline"], false);
    }

    #[test]
    fn expired_capability_reprobes_once_before_reading_with_new_filters() {
        let mut rig = Rig::new();
        // Leave the old quota outstanding so the ordinary heartbeat is blocked.
        let old_quota = rig.discover(LOCAL_MACHINE);
        for command in ["usage", "cost", "divergence"] {
            rig.take(LOCAL_MACHINE, command);
        }
        rig.now = CAPABILITY_TTL_MS - USAGE_FILTER_DEBOUNCE_MS;
        rig.action("usage:provider:team-a");
        rig.now = CAPABILITY_TTL_MS;
        for _ in 0..2 {
            rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, rig.now);
        }
        assert!(rig.data.usage_props(LOCAL_MACHINE)["capability"].is_null());
        assert_eq!(rig.sent.borrow().len(), 1);
        rig.reply(&old_quota, json!({"providers":[],"hubs":[]}));
        assert!(rig.data.usage_props(LOCAL_MACHINE)["state"]["quota"].is_null());
        rig.discover(LOCAL_MACHINE);
        for command in ["usage", "cost", "divergence"] {
            assert_eq!(
                rig.take(LOCAL_MACHINE, command)["args"],
                json!(["--provider", "team-a"])
            );
        }
        assert!(rig.sent.borrow().is_empty());
        assert!(rig.bridge.wire_log().unwrap().is_empty());
    }

    #[test]
    fn edits_invalidate_immediately_and_manual_refresh_retires_background_quota() {
        let mut rig = Rig::new();
        let old_quota = rig.discover(LOCAL_MACHINE);
        let old_usage = rig.take(LOCAL_MACHINE, "usage");
        let old_cost = rig.take(LOCAL_MACHINE, "cost");
        rig.action("usage:provider:x");
        rig.reply(&old_usage, report(5, 500));
        assert!(rig.data.usage_props(LOCAL_MACHINE)["usage"]["report"].is_null());
        rig.action("usage:provider:");
        rig.now = 400;
        rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, rig.now);
        let cost = rig.take(LOCAL_MACHINE, "cost");
        rig.reply(&cost, report(3, 300));
        rig.reply(&old_cost, report(1, 100));
        assert_eq!(
            rig.data.usage_props(LOCAL_MACHINE)["cost"]["report"]["totals"]["total_tokens"],
            300.0
        );

        rig.action("click:Refresh usage");
        rig.action("click:Refresh usage");
        rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, rig.now);
        let new_quota = rig.discover(LOCAL_MACHINE);
        rig.reply(
            &new_quota,
            json!({"providers":[{"provider":"current","status":"ok"}],"hubs":[]}),
        );
        rig.reply(
            &old_quota,
            json!({"providers":[{"provider":"retired","status":"ok"}],"hubs":[]}),
        );
        assert_eq!(
            rig.data.usage_props(LOCAL_MACHINE)["state"]["quota"]["providers"][0]["provider"],
            "current"
        );
        assert!(!rig.sent.borrow().iter().any(|frame| matches!(frame,
            ClientFrame::PluginList { machine: Some(m), .. } if m == LOCAL_MACHINE
        )));
    }

    #[test]
    fn repeated_filter_revision_refresh_machine_switch_and_reconnect_reject_late_data() {
        let mut rig = Rig::new();
        let quota = rig.discover(LOCAL_MACHINE);
        rig.reply(&quota, json!({"providers":[],"hubs":[]}));
        let original = rig.take(LOCAL_MACHINE, "usage");
        // Only the isolated local machine issues plugin requests. Model a
        // second target's outstanding read without dispatching to a host.
        rig.data.usage_status.insert("beta".into(), "online".into());
        rig.data
            .usage
            .apply_ready_kept("beta", "herdr-plugins.usage/v1".into(), "1".into());
        let other = UsageDialog::new("beta");
        rig.data.pending.insert(
            "fixture-beta".into(),
            PendingCall::UsageSection {
                machine: "beta".into(),
                command: "usage",
                revision: other.revision,
            },
        );
        rig.data.usage_dialogs.insert("beta".into(), other);
        let beta = json!({"id":"fixture-beta", "machine":"beta"});
        let mut wrong = beta.clone();
        wrong["machine"] = json!(LOCAL_MACHINE);
        rig.reply(&wrong, report(99, 999));
        assert!(rig.data.usage_props("beta")["usage"]["report"].is_null());
        rig.reply(&beta, report(1, 19));
        rig.action("usage:provider:b");
        rig.action("usage:provider:");
        rig.now = 400;
        rig.data.ensure_usage(&rig.bridge, LOCAL_MACHINE, rig.now);
        let same_filters = rig.take(LOCAL_MACHINE, "usage");
        rig.action("click:Refresh usage");
        let quota = rig.discover(LOCAL_MACHINE);
        let refreshed = rig.take(LOCAL_MACHINE, "usage");
        rig.reply(&refreshed, report(3, 90));
        rig.reply(&same_filters, report(2, 80));
        rig.reply(&original, report(1, 70));
        rig.reply(&refreshed, report(6, 180));
        assert_eq!(
            rig.data.usage_props(LOCAL_MACHINE)["usage"]["report"]["totals"]["total_tokens"],
            90.0
        );
        assert_eq!(
            rig.data.usage_props("beta")["usage"]["report"]["totals"]["total_tokens"],
            19.0
        );
        rig.bridge.machines[0].status = Some("offline".into());
        rig.data.usage_sync_machines(&rig.bridge, 500);
        assert!(rig.data.usage_props(LOCAL_MACHINE)["usage"]["report"].is_null());
        rig.bridge.machines[0].status = Some("online".into());
        rig.data.usage_sync_machines(&rig.bridge, 600);
        rig.reply(
            &quota,
            json!({"providers":[{"provider":"stale","status":"ok"}],"hubs":[]}),
        );
        assert_eq!(
            rig.data.usage_props(LOCAL_MACHINE)["state"]["status"]["kind"],
            "loading"
        );
        assert!(rig.data.usage_props(LOCAL_MACHINE)["state"]["quota"].is_null());
    }

    struct Panel {
        rig: Rig,
        cx: MountCx,
    }

    impl cpui::App for Panel {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.rig
                .data
                .ensure_usage(&self.rig.bridge, LOCAL_MACHINE, self.rig.now);
            let props = self.rig.data.usage_props(LOCAL_MACHINE);
            crate::components::usage_surface::render_live(ui, props, &mut self.cx);
            for event in std::mem::take(&mut self.cx.events) {
                self.rig.action(&event);
            }
        }
    }

    #[test]
    fn narrow_panel_input_reaches_the_bridge_and_paints_the_filtered_breakdown() {
        let mut rig = Rig::new();
        let quota = rig.discover(LOCAL_MACHINE);
        rig.reply(&quota, json!({"providers":[],"hubs":[]}));
        rig.take(LOCAL_MACHINE, "usage");
        let mut app = Panel {
            rig,
            cx: MountCx::new(crate::tokens::tokens(true), true),
        };
        let fonts = crate::tokens::product_fonts();
        let mut target = cpui::Offscreen::with_fonts(360.0, 1400.0, 1.0, &fonts).unwrap();
        let mut ctx = cpui::Context::new(crate::story_app::cpui_theme(true));
        ctx.frame(&mut target, &mut app);
        let bounds = ctx
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, n)| n.label() == Some("Provider filter"))
            .expect("live provider control")
            .1
            .bounds()
            .unwrap();
        ctx.inject_input(|input| {
            input.pointer = Some((bounds.x0 as f32 + 8.0, bounds.y0 as f32 + 8.0));
            input.pressed = true;
            input.down = true;
        });
        ctx.frame(&mut target, &mut app);
        ctx.inject_input(|input| {
            input.released = true;
            input.down = false;
        });
        ctx.frame(&mut target, &mut app);
        ctx.inject_input(|input| input.text.push_str("team-a"));
        ctx.frame(&mut target, &mut app);
        app.rig.now = 400;
        ctx.frame(&mut target, &mut app);
        let usage = app.rig.take(LOCAL_MACHINE, "usage");
        assert_eq!(usage["args"], json!(["--provider", "team-a"]));
        let mut measured = report(1, 71);
        measured["breakdowns"]["by_provider"] =
            json!([{"key":"team-a","events":1,"total_tokens":71}]);
        app.rig.reply(&usage, measured);
        ctx.frame(&mut target, &mut app);
        assert!(ctx
            .accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.role() == cpui::accesskit::Role::Table
                && n.label()
                    .is_some_and(|text| text.contains("team-a") && text.ends_with("71"))));
    }
}
