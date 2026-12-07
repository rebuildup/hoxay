//! Hover/detail cards (issue #754) — the GPUI counterparts of the TS
//! `AgentHoverCard` (`src/shell/part01/AgentHoverCard.tsx`, the issue-#154 /
//! #390 `ThreadHoverCard` lineage) and the snapshot-honest subset of
//! `PaneContextCard` (`src/shell/part01/PaneContextCard.tsx`, issue #390).
//!
//! Everything here is a pure projection over [`AgentRow`] /
//! [`CanvasPane`] — the same "no fabricated state" rule the TS cards
//! follow: every rendered string is herdr data already carried by the
//! shell model.
//!
//! ## Ported semantics
//!
//! - `AgentHoverCard`: title resolves through `agentWorkTarget` (live
//!   pane title first) falling back to `agentDisplayName`; a leading
//!   `"<kind>:"` echo is stripped from the title (issue #417) while
//!   the identity row keeps the canonical provider label; the
//!   identity label dedupes against the title via
//!   `isAgentKindName` (issue #165/#335, manifest aliases included);
//!   rows are state (+ aux labels), identity, location
//!   (workspace · tab · machine), directory, pane id.
//! - `PaneContextCard` honest subset: workspace/pane identity fields
//!   (the `PaneDetailsDialog` identity set) plus the `relatedAgents`
//!   preview — same workspace, other panes. The plugin-backed
//!   sections (git/PR, scripts, checkpoints, automations, sessions,
//!   usage), the per-workspace visibility store and the measured
//!   density stepping are documented remainders, not silently faked.
//!
//! ## Presentation limits (documented in the ticket PR)
//!
//! - The GPUI host has no agent/provider icon set; card rows are
//!   text-only (the TS `DetailRow` icons have no counterpart yet).
//! - Dismiss is hover-out (the TS tooltip contract); there is no
//!   hoverable-card "keep open" mode and no measured-density layout.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use crate::model::{AgentRow, CanvasPane};

/* ------------------------- agent kind helpers ------------------------- */

/// `normalizeAgentKind` (`src/components/part04/agentKind.ts`): separator-
/// insensitive (`[\s_]+` → `-`), lowercase, alias-resolved through
/// `shared/agent-icons.json` — the single source of truth both clients
/// consume. Unknown labels normalize to themselves so they still
/// dedupe against identical spellings.
fn kind_aliases() -> &'static HashMap<String, String> {
    static ALIASES: OnceLock<HashMap<String, String>> = OnceLock::new();
    ALIASES.get_or_init(|| {
        let manifest: Value =
            serde_json::from_str(include_str!("../../../../shared/agent-icons.json"))
                .expect("shared/agent-icons.json is valid JSON");
        manifest
            .get("aliases")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// `normalizeAgentKind` — `""` for empty input; the normalized input
/// itself for labels outside the manifest.
pub fn normalize_agent_kind(label: &str) -> String {
    // `[\s_]+` runs collapse to a single `-`, including leading runs
    // (`"_foo"` → `"-foo"`), exactly like the TS regex replace.
    let mut out = String::new();
    let mut in_sep = false;
    for c in label.trim().chars().flat_map(char::to_lowercase) {
        if c.is_whitespace() || c == '_' {
            if !in_sep {
                out.push('-');
                in_sep = true;
            }
        } else {
            out.push(c);
            in_sep = false;
        }
    }
    match kind_aliases().get(&out) {
        Some(canonical) => canonical.clone(),
        None => out,
    }
}

/// `isAgentKindName` — whether `name` is just another spelling of the
/// agent kind (the kind label, not a work title or user name). Case
/// and manifest alias variants count.
pub fn is_agent_kind_name(name: &str, kind: Option<&str>) -> bool {
    let Some(kind) = kind else { return false };
    let normalized_kind = normalize_agent_kind(kind);
    !normalized_kind.is_empty() && normalize_agent_kind(name) == normalized_kind
}

/* --------------------------- agent hover card ------------------------- */

/// `AgentHoverCard` content model — the title plus the ordered detail
/// lines (`DetailRow` texts; icons are a documented non-port).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCard {
    pub title: String,
    /// State line first (state label + aux labels), then identity,
    /// location, directory and pane id — present fields only, in the
    /// TS row order.
    pub lines: Vec<String>,
}

/// The "<kind>:" title-prefix strip (`AgentHoverCard.tsx`, issue
/// #417): agent CLIs prefix terminal titles with the kind
/// ("devin: …"), which would print the provider name twice. Returns
/// the stripped, `trimStart`ed remainder when the prefix matches —
/// `None` when there is nothing left to strip.
fn strip_kind_prefix(work_target: &str, agent_kind: Option<&str>) -> Option<String> {
    let kind = agent_kind?;
    if kind.is_empty() {
        return None;
    }
    let prefix = format!("{}:", kind.to_lowercase());
    let lowered = work_target.to_lowercase();
    if !lowered.starts_with(&prefix) {
        return None;
    }
    // `workTarget.slice(prefix.length)` — the prefix is ASCII whenever
    // `kind` is; for exotic kinds a non-boundary slice yields `None`
    // and the caller keeps the unstripped target (never panics).
    let rest = work_target.get(prefix.len()..)?.trim_start();
    if rest.is_empty() {
        None
    } else {
        Some(rest.to_string())
    }
}

/// Build the [`AgentCard`] for one Agents-shelf row — `AgentHoverCard`
/// field-for-field. `multi_machine` gates the machine label in the
/// location line exactly like the TS prop.
pub fn agent_card(row: &AgentRow, multi_machine: bool) -> AgentCard {
    // `agentWorkTarget(agent, pane) ?? agentDisplayName(agent)` — `??`
    // keeps empty strings, so only `None` falls back.
    let work_target = row.work_target.clone().unwrap_or_else(|| row.name.clone());
    let title = strip_kind_prefix(&work_target, row.agent_kind.as_deref()).unwrap_or(work_target);

    // State row: `agentStateLabel` + ` · auxLabels.join(" · ")`.
    let mut state = row.state_label.clone();
    if !row.aux_labels.is_empty() {
        state.push_str(" · ");
        state.push_str(&row.aux_labels.join(" · "));
    }

    // Identity row: display name + kind unless the name already is the
    // kind spelling (`agentParts.join(" · ")`). The row stays even when
    // its label duplicates the title — the provider mark is the
    // payload (issue #204 review).
    let mut parts = vec![row.name.clone()];
    if let Some(kind) = row.agent_kind.as_deref() {
        if !is_agent_kind_name(&row.name, Some(kind)) {
            parts.push(kind.to_string());
        }
    }
    let identity = parts.join(" · ");

    let location = [
        row.workspace_title.clone(),
        row.tab_label.clone(),
        multi_machine.then(|| row.machine_label.clone()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");

    let mut lines = vec![state, identity];
    if !location.is_empty() {
        lines.push(location);
    }
    if let Some(dir) = row.directory.as_deref().filter(|d| !d.is_empty()) {
        lines.push(dir.to_string());
    }
    // The card is where the full workspace-prefixed address belongs —
    // the row shows only the short disambiguation token.
    if let Some(pane_id) = row.pane_id.as_deref().filter(|p| !p.is_empty()) {
        lines.push(pane_id.to_string());
    }

    AgentCard { title, lines }
}

/* ---------------------------- pane context card ----------------------- */

/// A `label: value` detail line — the `PaneDetailsDialog` identity-row
/// shape reused for the card (both render herdr `PaneInfo` verbatim).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardField {
    pub label: String,
    pub value: String,
}

/// `PaneContextCard` snapshot-honest content model: heading +
/// workspace subtitle + identity fields + the `relatedAgents` preview.
/// Plugin-backed sections are a documented remainder — see the module
/// docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneCard {
    /// Pane title (`pane_title` resolution already applied upstream).
    pub title: String,
    /// `workspace title · machine label` — `None` when both are empty.
    pub subtitle: Option<String>,
    /// Identity fields in `PaneDetailsDialog` order, empty values
    /// skipped.
    pub fields: Vec<CardField>,
    /// `relatedAgents`: same-workspace agents on other panes, rendered
    /// `"name · state"`, capped at the TS `AGENT_PREVIEW_COUNT`.
    pub agents: Vec<String>,
}

/// Cap on the related-agents preview — `AGENT_PREVIEW_COUNT` in
/// `PaneContextCard.tsx`.
pub const RELATED_AGENT_PREVIEW_COUNT: usize = 6;

fn push_field(fields: &mut Vec<CardField>, label: &str, value: Option<String>) {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        fields.push(CardField {
            label: label.to_string(),
            value: v,
        });
    }
}

fn opt(v: &Option<String>) -> Option<String> {
    v.clone().filter(|s| !s.is_empty())
}

/// Build the [`PaneCard`] for one canvas pane.
///
/// - `machine_label`/`workspace_title` come from the shell model
///   (`ContentModel`); pass the machine label only in multi-machine
///   layouts like the TS card does.
/// - `tab_title` resolves `pane.info.tab_id` through the content
///   model's tab strip (`None` falls back to the raw tab id).
/// - `agents` is the sidebar's [`AgentRow`] projection — the same
///   entries `relatedAgents` filters in TS.
pub fn pane_card(
    pane: &CanvasPane,
    machine_label: Option<&str>,
    workspace_title: &str,
    tab_title: Option<&str>,
    agents: &[AgentRow],
) -> PaneCard {
    let info = &pane.info;
    let subtitle = [
        (!workspace_title.is_empty()).then(|| workspace_title.to_string()),
        machine_label.filter(|m| !m.is_empty()).map(str::to_string),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let subtitle = (!subtitle.is_empty()).then_some(subtitle);

    let mut fields = Vec::new();
    push_field(&mut fields, "workspace", opt(&info.workspace_id));
    let tab = tab_title.map(str::to_string).or_else(|| opt(&info.tab_id));
    push_field(&mut fields, "tab", tab);
    push_field(&mut fields, "pane", Some(pane.pane_id.clone()));
    push_field(&mut fields, "terminal", opt(&info.terminal_id));
    // `pane_details_body` title precedence: stripped → raw → label.
    push_field(
        &mut fields,
        "title",
        info.terminal_title_stripped
            .clone()
            .or_else(|| info.terminal_title.clone())
            .or_else(|| info.title.clone()),
    );
    push_field(&mut fields, "label", opt(&info.label));
    push_field(&mut fields, "agent", opt(&info.agent));
    push_field(&mut fields, "agent status", opt(&info.agent_status));
    push_field(&mut fields, "cwd", opt(&info.cwd));
    push_field(&mut fields, "foreground cwd", opt(&info.foreground_cwd));
    push_field(
        &mut fields,
        "scroll",
        info.scroll
            .as_ref()
            .and_then(|s| s.offset_from_bottom.as_ref())
            .and_then(|n| n.as_u64())
            .map(|n| format!("{n} rows above bottom")),
    );

    // `relatedAgents` — same workspace, not this pane. AgentRow's
    // `workspace_id` already carries the `agent.workspace_id` →
    // workspace-record fallback `collectAgentEntries` resolves.
    let ws = info.workspace_id.as_deref();
    let mut agents_out: Vec<String> = agents
        .iter()
        .filter(|a| {
            ws.is_some()
                && a.workspace_id.as_deref() == ws
                && a.pane_id.as_deref() != Some(pane.pane_id.as_str())
        })
        .take(RELATED_AGENT_PREVIEW_COUNT)
        .map(|a| {
            if a.state_label.is_empty() {
                a.name.clone()
            } else {
                format!("{} · {}", a.name, a.state_label)
            }
        })
        .collect();
    agents_out.shrink_to_fit();

    PaneCard {
        title: if pane.title.is_empty() {
            pane.pane_id.clone()
        } else {
            pane.title.clone()
        },
        subtitle,
        fields,
        agents: agents_out,
    }
}

/* -------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StatusTone;
    use state_projections::{AgentSection, PaneFrameEmphasis};

    fn agent_row() -> AgentRow {
        AgentRow {
            machine: "local".to_string(),
            machine_label: "Local".to_string(),
            workspace_id: Some("w1".to_string()),
            workspace_title: Some("ui-a".to_string()),
            tab_label: Some("Tab 2".to_string()),
            pane_id: Some("w1:p2".to_string()),
            name: "fix the bug".to_string(),
            agent_name: None,
            work_target: Some("devin: fix the bug".to_string()),
            agent_kind: Some("devin".to_string()),
            aux_labels: vec!["review".to_string()],
            directory: Some("/repo/app".to_string()),
            state_label: "working".to_string(),
            status: Some("working".to_string()),
            tone: StatusTone::Info,
            focused: false,
            section: AgentSection::Working,
            snoozed_until: None,
        }
    }

    #[test]
    fn agent_card_strips_kind_prefix_from_title() {
        let card = agent_card(&agent_row(), false);
        assert_eq!(card.title, "fix the bug");
        // identity keeps the canonical kind label even though the
        // title no longer shows it.
        assert_eq!(card.lines[1], "fix the bug · devin");
    }

    #[test]
    fn agent_card_state_line_appends_aux_labels() {
        let card = agent_card(&agent_row(), false);
        assert_eq!(card.lines[0], "working · review");
    }

    #[test]
    fn agent_card_location_gates_machine_label() {
        let single = agent_card(&agent_row(), false);
        assert_eq!(single.lines[2], "ui-a · Tab 2");
        let multi = agent_card(&agent_row(), true);
        assert_eq!(multi.lines[2], "ui-a · Tab 2 · Local");
    }

    #[test]
    fn agent_card_directory_and_pane_id_rows() {
        let card = agent_card(&agent_row(), false);
        assert_eq!(card.lines[3], "/repo/app");
        assert_eq!(card.lines[4], "w1:p2");
        assert_eq!(card.lines.len(), 5);
    }

    #[test]
    fn agent_card_identity_dedupes_kind_spelling() {
        let mut row = agent_row();
        row.name = "claude".to_string();
        row.agent_kind = Some("claude".to_string());
        let card = agent_card(&row, false);
        // "claude · claude" would add nothing — the kind stays
        // icon-only in TS; here the label is not repeated.
        assert_eq!(card.lines[1], "claude");
    }

    #[test]
    fn agent_card_identity_dedupes_alias_spellings() {
        // "GitHub Copilot" and "copilot" are the same kind via the
        // manifest aliases — the identity row must not repeat it.
        let mut row = agent_row();
        row.name = "GitHub Copilot".to_string();
        row.agent_kind = Some("copilot".to_string());
        let card = agent_card(&row, false);
        assert_eq!(card.lines[1], "GitHub Copilot");
    }

    #[test]
    fn agent_card_title_falls_back_to_display_name() {
        let mut row = agent_row();
        row.work_target = None;
        let card = agent_card(&row, false);
        assert_eq!(card.title, "fix the bug");
    }

    #[test]
    fn agent_card_skips_empty_directory_and_pane_id() {
        let mut row = agent_row();
        row.directory = None;
        row.pane_id = None;
        let card = agent_card(&row, false);
        assert_eq!(card.lines.len(), 3);
    }

    #[test]
    fn normalize_agent_kind_matches_ts_rules() {
        assert_eq!(normalize_agent_kind("  GitHub_Copilot "), "copilot");
        assert_eq!(normalize_agent_kind("Kimi Code"), "kimi");
        assert_eq!(normalize_agent_kind(""), "");
        // Unknown labels normalize to themselves.
        assert_eq!(normalize_agent_kind("My Agent"), "my-agent");
    }

    fn pane() -> CanvasPane {
        CanvasPane {
            pane_id: "w1:p1".to_string(),
            title: "editor".to_string(),
            focused: true,
            frame: (0.0, 0.0, 1.0, 1.0),
            emphasis: PaneFrameEmphasis::None,
            terminal_state: crate::model::PaneTerminalState::AttachPending,
            terminal_id: Some("term-1".to_string()),
            closed: false,
            closed_reason: None,
            info: protocol_codec::PaneInfo {
                workspace_id: Some("w1".to_string()),
                tab_id: Some("w1:t1".to_string()),
                pane_id: Some("w1:p1".to_string()),
                terminal_id: Some("term-1".to_string()),
                terminal_title_stripped: Some("editor".to_string()),
                agent: Some("claude".to_string()),
                agent_status: Some("working".to_string()),
                cwd: Some("/repo".to_string()),
                foreground_cwd: Some("/repo/app".to_string()),
                ..Default::default()
            },
        }
    }

    #[test]
    fn pane_card_fields_skip_empty_values() {
        let card = pane_card(&pane(), Some("Local"), "ui-a", Some("Tab 1"), &[]);
        assert_eq!(card.title, "editor");
        assert_eq!(card.subtitle.as_deref(), Some("ui-a · Local"));
        let labels: Vec<&str> = card.fields.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "workspace",
                "tab",
                "pane",
                "terminal",
                "title",
                "agent",
                "agent status",
                "cwd",
                "foreground cwd"
            ]
        );
        // No scroll info → no scroll row; no agents → empty preview.
        assert!(card.agents.is_empty());
    }

    #[test]
    fn pane_card_related_agents_same_workspace_other_panes() {
        let mut same = agent_row();
        same.pane_id = Some("w1:p2".to_string());
        same.workspace_id = Some("w1".to_string());
        let mut other_ws = agent_row();
        other_ws.pane_id = Some("w2:p1".to_string());
        other_ws.workspace_id = Some("w2".to_string());
        let mut self_pane = agent_row();
        self_pane.pane_id = Some("w1:p1".to_string());
        self_pane.workspace_id = Some("w1".to_string());
        let card = pane_card(&pane(), None, "ui-a", None, &[same, other_ws, self_pane]);
        assert_eq!(card.agents, vec!["fix the bug · working".to_string()]);
        // Single-machine subtitle drops the machine label.
        assert_eq!(card.subtitle.as_deref(), Some("ui-a"));
        // No tab title → falls back to the raw tab id.
        let tab = card.fields.iter().find(|f| f.label == "tab").unwrap();
        assert_eq!(tab.value, "w1:t1");
    }

    #[test]
    fn pane_card_title_falls_back_to_pane_id() {
        let mut p = pane();
        p.title = String::new();
        let card = pane_card(&p, None, "", None, &[]);
        assert_eq!(card.title, "w1:p1");
        assert_eq!(card.subtitle, None);
    }
}
