//! CPUI port of `src/shell/overlays/NoticeToasts.tsx` + the `pushNotice` →
//! `toastManager.add` mapping in `src/shell/notifications/notices.ts` (issue #939
//! `attention.notices`).
//!
//! `NoticesFixture` mounts the real notice path the way the Web leg
//! does: fixture notices go through the same `toastTypeFor` + payload
//! mapping `pushNotice` applies, then render as toast cards via the
//! shared [`toast::render_toast_entries`] stack — position, stacking,
//! agent glyph and meta line all come from the toast primitive port.
//!
//! The semantic store (`NoticeStore`) and the snapshot-diff detector
//! (`AttentionTracker`) live in `state_projections::notices` — the
//! extraction that lets both herdr-ui (GPUI) and ui-cpui share the
//! `notices.ts`/`attention.ts` port. The visible-time auto-dismiss
//! clock exists as [`toast::ToastAutoDismiss`] (#954); wiring it plus
//! hover tracking, action `run` dispatch and position from Settings
//! into the live app remains #940 application scope, same as the
//! toast port.

use cpui::Ui;
#[cfg(test)]
use serde_json::json;
use serde_json::Value;

use super::overlay::prop_str;
use super::toast::{self, ToastEntry, ToastKind};
use crate::manifest::Node;
use crate::mount::MountCx;

/// `toastTypeFor` in notices.ts: attention maps to `success` (done) or
/// `warning` (blocked/other); plain kinds pass through.
fn toast_kind_for(kind: &str, status: Option<&str>) -> Option<ToastKind> {
    if kind == "attention" {
        return Some(if status == Some("done") {
            ToastKind::Success
        } else {
            ToastKind::Warning
        });
    }
    ToastKind::parse(kind)
}

/// `pushNotice`'s `toastManager.add` payload for one notice — the
/// fields `ToastEntry` carries. `created_at_ms` is epoch ms; the
/// caller resolves `ageMs`/`createdAt` fixture determinism.
fn notice_toast_entry(v: &Value, index: usize, now: f64) -> Option<ToastEntry> {
    let obj = v.as_object()?;
    let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("info");
    let status = obj.get("status").and_then(Value::as_str);
    let title = obj.get("title")?.as_str()?.to_string();
    let action_label = obj
        .get("actionLabel")
        .and_then(Value::as_str)
        .map(str::to_string);
    // `data.agentStatus` is set only for attention notices; `agent`
    // passes through for every kind (the glyph reads both).
    let is_attention = kind == "attention";
    let age_ms = obj.get("ageMs").and_then(Value::as_f64);
    Some(ToastEntry {
        id: obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("notice-{index}")),
        kind: toast_kind_for(kind, status),
        title,
        description: obj.get("body").and_then(Value::as_str).map(str::to_string),
        action_label: action_label.clone(),
        context: obj
            .get("context")
            .and_then(Value::as_str)
            .map(str::to_string),
        // `pushNotice(full, createdAt = Date.now())` — absent `ageMs`
        // means "just now", so the meta row always renders.
        created_at_ms: Some(age_ms.map(|a| now - a).unwrap_or(now)),
        // `VISIBLE_MS` — the 10s visible-time auto-dismiss budget.
        dismiss_after_visible_ms: Some(10_000.0),
        agent_status: if is_attention {
            status.map(str::to_string)
        } else {
            None
        },
        agent: obj.get("agent").and_then(Value::as_str).map(str::to_string),
        height: None,
        transition_ending: false,
        priority_high: is_attention,
    })
}

/// `pushNotice`'s `toastManager.add` payload for a stored [`Notice`]
/// — the live-path counterpart of [`notice_toast_entry`] (issue #954).
/// `created_ms` is epoch ms captured at push time (`NoticeStore`
/// keeps `Instant`, which cannot recover the wall clock the age meta
/// line needs).
pub fn toast_entry_for_notice(
    notice: &state_projections::notices::Notice,
    created_ms: f64,
) -> ToastEntry {
    use state_projections::notices::NoticeKind;
    let kind_str = match notice.kind {
        NoticeKind::Attention => "attention",
        NoticeKind::Info => "info",
        NoticeKind::Error => "error",
    };
    let is_attention = notice.kind == NoticeKind::Attention;
    ToastEntry {
        id: format!("notice-{}", notice.id),
        kind: toast_kind_for(kind_str, notice.status.as_deref()),
        title: notice.title.clone(),
        description: notice.body.clone(),
        action_label: notice.action.as_ref().map(|a| a.label.clone()),
        context: notice.context.clone(),
        created_at_ms: Some(created_ms),
        // `VISIBLE_MS` — the 10s visible-time auto-dismiss budget.
        dismiss_after_visible_ms: Some(10_000.0),
        agent_status: if is_attention {
            notice.status.clone()
        } else {
            None
        },
        agent: notice.agent.clone(),
        height: None,
        transition_ending: false,
        priority_high: is_attention,
    }
}

/// `NoticesFixture` — renders notice props as real toast cards. The
/// Web leg calls `pushNotice` (real `toastTypeFor`/payload mapping)
/// inside the shared `ToastProvider`; here the same mapping produces
/// `ToastEntry`s fed to the shared stack renderer. `position` defaults
/// to `top-right` like `ToastProvider`'s.
pub fn render_notices_fixture(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let position = prop_str(props, "position")
        .unwrap_or("top-right")
        .to_string();
    let Some(items) = props.get("notices").and_then(Value::as_array) else {
        return;
    };
    if items.is_empty() {
        return;
    }
    let now = super::toast::now_ms();
    let entries: Vec<ToastEntry> = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| notice_toast_entry(v, i, now))
        .collect();
    if entries.is_empty() {
        return;
    }
    toast::render_toast_entries(ui, entries, &position, cx, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_type_for_matches_ts() {
        // attention: done -> success, anything else -> warning.
        assert_eq!(
            toast_kind_for("attention", Some("done")),
            Some(ToastKind::Success)
        );
        assert_eq!(
            toast_kind_for("attention", Some("blocked")),
            Some(ToastKind::Warning)
        );
        assert_eq!(toast_kind_for("attention", None), Some(ToastKind::Warning));
        assert_eq!(toast_kind_for("info", None), Some(ToastKind::Info));
        assert_eq!(toast_kind_for("error", None), Some(ToastKind::Error));
        assert_eq!(toast_kind_for("bogus", None), None);
    }

    #[test]
    fn agent_status_only_for_attention() {
        let attention = json!({
            "kind": "attention", "status": "blocked", "agent": "claude",
            "title": "Agent needs input"
        });
        let e = notice_toast_entry(&attention, 0, 1_000_000.0).unwrap();
        assert_eq!(e.agent_status.as_deref(), Some("blocked"));
        assert_eq!(e.agent.as_deref(), Some("claude"));
        assert_eq!(e.dismiss_after_visible_ms, Some(10_000.0));

        let info = json!({
            "kind": "info", "status": "done", "agent": "claude",
            "title": "t"
        });
        let e = notice_toast_entry(&info, 1, 1_000_000.0).unwrap();
        assert_eq!(e.agent_status, None);
        assert_eq!(e.agent.as_deref(), Some("claude"));
    }

    #[test]
    fn action_maps_label_icon_and_age() {
        let v = json!({
            "kind": "attention", "status": "blocked", "title": "t",
            "actionLabel": "Open", "actionIcon": "arrow-up-right", "ageMs": 120000.0
        });
        let e = notice_toast_entry(&v, 0, 1_000_000.0).unwrap();
        assert_eq!(e.action_label.as_deref(), Some("Open"));
        assert_eq!(e.created_at_ms, Some(880_000.0));
        assert!(e.priority_high);
        assert_eq!(e.id, "notice-0");
    }

    #[test]
    fn live_notice_maps_pushnotice_payload() {
        use state_projections::notices::{Notice, NoticeAction, NoticeKind};
        let notice = Notice {
            id: 7,
            kind: NoticeKind::Attention,
            status: Some("done".into()),
            agent: Some("claude".into()),
            title: "Agent finished".into(),
            body: Some("w1 · pane".into()),
            context: Some("ws · Local".into()),
            action: Some(NoticeAction {
                label: "Open".into(),
                machine: "local".into(),
                workspace_id: Some("w1".into()),
                pane_id: Some("p1".into()),
            }),
            created_at: std::time::Instant::now(),
        };
        let e = toast_entry_for_notice(&notice, 42_000.0);
        assert_eq!(e.id, "notice-7");
        assert_eq!(e.kind, Some(ToastKind::Success));
        assert_eq!(e.title, "Agent finished");
        assert_eq!(e.description.as_deref(), Some("w1 · pane"));
        assert_eq!(e.action_label.as_deref(), Some("Open"));
        assert_eq!(e.context.as_deref(), Some("ws · Local"));
        assert_eq!(e.created_at_ms, Some(42_000.0));
        assert_eq!(e.dismiss_after_visible_ms, Some(10_000.0));
        assert_eq!(e.agent_status.as_deref(), Some("done"));
        assert_eq!(e.agent.as_deref(), Some("claude"));
        assert!(e.priority_high);
    }
}
