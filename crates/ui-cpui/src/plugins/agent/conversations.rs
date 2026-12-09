//! Conversations plugin surface state (issue #716) — the Rust port of
//! `src/shell/plugins/agent/conversations.ts`, the ADR-0011 consumer of the
//! `rebuildup.conversations` plugin (`herdr-plugins.conversations/v1`
//! pinned at rebuildup/hoxay-plugins@d23205af).
//!
//! Semantics ported one-to-one:
//!
//! - Defensive document projections: a foreign `contract`, a missing
//!   `sessions`/`events`/`results` array, or a malformed entry rejects
//!   (or is skipped) rather than rendering fabricated data.
//!   `stale`/`stale_reason`, `transcript_present`/`events_present` and
//!   `live` bindings are the plugin's read-time computations passed
//!   through verbatim — never re-derived.
//! - argv builders reproduce the pinned `cli.ts parseArgs` shapes;
//!   cursors (`--cursor`) are opaque tokens passed back verbatim.
//! - Capability gating: `supports` checks the flat `commands` list;
//!   `supports_mutation` additionally requires the local
//!   `CONVERSATIONS_MUTATION_COMMANDS` allowlist AND the advertised
//!   `mutation_commands` set — an older/partial build that omits the
//!   field never offers the mutation.
//! - Error classification maps bridge `plugin_*` codes through the
//!   shared boundary table (`git::plugin_boundary_reason`) plus
//!   `session_unreachable`; everything else stays a plugin-side
//!   `error` with the plugin's own wording.
//!
//! Like [`crate::inbox::InboxItem`] this module is pure state:
//! document parsing, argv construction, gating verdicts and the
//! per-machine status machine. Frame issuance and `rpc_result`
//! correlation live in the view layer (the dialog suite), which is
//! also where the TS store's snapshot-push refresh triggers land.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::inbox::{plugin_boundary_reason, PluginBoundaryReason};

pub const CONVERSATIONS_PLUGIN_ID: &str = "rebuildup.conversations";
pub const CONVERSATIONS_CONTRACT_PREFIX: &str = "herdr-plugins.conversations/";
/// Read commands the surface requires before it may render.
pub const REQUIRED_COMMANDS: [&str; 3] = ["sessions", "history", "search"];
/// Mutation commands the v1 contract advertises (`index`/`refresh`;
/// the client always sends `index` — `refresh` is its alias).
pub const CONVERSATIONS_MUTATION_COMMANDS: [&str; 2] = ["index", "refresh"];
/// `TRANSCRIPT_PAGE_LIMIT`-style page size the surface uses for
/// `history` (`HISTORY_PAGE_LIMIT` in the TS component).
pub const HISTORY_PAGE_LIMIT: u32 = 100;
/// `search` page size (`limit: 50` in `SearchPanel.runSearch`).
pub const SEARCH_PAGE_LIMIT: u32 = 50;
/// `index` carries the bridge maximum timeout (120s) — potentially
/// slow, non-destructive (plugin state only).
pub const INDEX_TIMEOUT_MS: u64 = 120_000;

/* ------------------------------ model --------------------------------- */

/// `ConversationsIdentity` — herdr binding captured at index time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsIdentity {
    pub host: Option<String>,
    pub herdr_session: Option<String>,
    pub workspace_id: Option<String>,
    pub tab_id: Option<String>,
    pub pane_id: Option<String>,
    pub agent: Option<String>,
    pub agent_session: Option<AgentSessionRef>,
    pub state_change_seq: Option<f64>,
}

/// `identity.agent_session` / agent_session-ish triple.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentSessionRef {
    pub agent: Option<String>,
    pub kind: Option<String>,
    pub value: Option<String>,
}

/// `ConversationsLiveBinding` — live pane binding observed at read
/// time; the whole struct is `null` when the pane is offline/gone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsLiveBinding {
    pub pane_id: Option<String>,
    pub agent_session_value: Option<String>,
    pub state_change_seq: Option<f64>,
}

/// `ConversationsSession` — one indexed session entry. Read-time
/// verdicts (`stale`, `stale_reason`, `transcript_present`,
/// `events_present`) pass through verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationsSession {
    /// Record key `<provider>:<session-id>`; the `history
    /// --session-id` selector.
    pub key: String,
    pub provider: String,
    pub provider_status: Option<String>,
    pub session_id: String,
    pub cwd: Option<String>,
    pub transcript_path: Option<String>,
    /// `ok | missing | error` upstream; kept as an open string.
    pub status: String,
    /// Scanner failure kind when status is not ok.
    pub error: Option<String>,
    pub identity: Option<ConversationsIdentity>,
    pub live: Option<ConversationsLiveBinding>,
    pub live_session: Option<String>,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub event_count: Option<f64>,
    pub turn_count: Option<f64>,
    pub first_event_at: Option<String>,
    pub last_event_at: Option<String>,
    pub last_indexed_at: Option<String>,
    pub transcript_present: Option<bool>,
    /// Present only on history/search/show/usage session entries.
    pub events_present: Option<bool>,
}

/// `ConversationsEventUsage` — provider-reported token usage; absent
/// fields stay `None`, never zero-fabricated.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsEventUsage {
    pub input_tokens: Option<f64>,
    pub output_tokens: Option<f64>,
    pub cache_read_input_tokens: Option<f64>,
    pub cache_creation_input_tokens: Option<f64>,
    pub thinking_tokens: Option<f64>,
}

/// `ConversationsEvent` — one normalized conversation event. `type`
/// is the contract enum kept as an open string for additive
/// tolerance; payload fields appear per type.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationsEvent {
    pub event_id: Option<String>,
    pub event_type: String,
    pub timestamp: Option<String>,
    pub identity: Option<ConversationsIdentity>,
    pub turn_index: Option<f64>,
    pub model: Option<String>,
    pub usage: Option<ConversationsEventUsage>,
    pub cost_usd: Option<f64>,
    pub text: Option<String>,
    pub text_truncated: bool,
    pub tool_use_id: Option<String>,
    pub tool_name: Option<String>,
    /// Provider tool input — passed through unrendered.
    pub tool_input: Option<Value>,
    pub input_truncated: bool,
    pub is_error: Option<bool>,
    pub subtype: Option<String>,
    pub sidechain: bool,
}

/// `ConversationsHistoryPage` — `history` response: one session entry
/// plus one page of events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsHistoryPage {
    pub session: Option<ConversationsSession>,
    pub selector_note: Option<String>,
    pub events: Vec<ConversationsEvent>,
    pub limit: Option<f64>,
    pub offset: Option<f64>,
    pub returned: Option<f64>,
    /// Opaque byte-offset cursor; passed back verbatim.
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub malformed_lines: f64,
    pub duplicates_skipped: f64,
    pub events_present: Option<bool>,
    pub events_size: Option<f64>,
}

/// `ConversationsSearchResult` — one `search` result row.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationsSearchResult {
    pub session_key: String,
    pub event_id: Option<String>,
    pub event_type: Option<String>,
    pub timestamp: Option<String>,
    pub turn_index: Option<f64>,
    pub matched_fields: Vec<String>,
    pub event: Option<ConversationsEvent>,
}

/// `ConversationsSearchFilters`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsSearchFilters {
    pub pane_id: Option<String>,
    pub session_id: Option<String>,
    pub provider: Option<String>,
    pub event_type: Option<String>,
}

/// `ConversationsSearchPage` — `search` response.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsSearchPage {
    pub query: Option<String>,
    pub filters: Option<ConversationsSearchFilters>,
    pub selector_note: Option<String>,
    pub results: Vec<ConversationsSearchResult>,
    pub limit: Option<f64>,
    pub returned: Option<f64>,
    /// Opaque per-session-offset cursor; passed back verbatim.
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub malformed_lines: f64,
    pub duplicates_skipped: f64,
    pub restarted_sessions: Vec<String>,
    pub sessions: Vec<ConversationsSession>,
}

/// `ConversationsShowMatch` — one `show` result row.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationsShowMatch {
    pub session_key: String,
    pub matched_fields: Vec<String>,
    pub event: Option<ConversationsEvent>,
}

/// `ConversationsShowPage` — `show` response. No cursor: results are
/// capped upstream and `truncated` reports the cap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsShowPage {
    pub reference: Option<String>,
    /// `resolved.kind`: `event_id` | `tool_use_id` | `turn_index`.
    pub resolved_kind: Option<String>,
    pub selector_note: Option<String>,
    pub results: Vec<ConversationsShowMatch>,
    pub matched: Option<f64>,
    pub truncated: bool,
    pub sessions: Vec<ConversationsSession>,
}

/// `ConversationsProviderInfo` — one provider row of the capability
/// support matrix.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationsProviderInfo {
    pub id: String,
    /// `supported` | `unsupported` upstream; open string.
    pub status: String,
    pub reason: Option<String>,
    pub formats: Vec<String>,
    /// `usage.cache_tokens`: `"reported"` | `"unsupported"` | absent.
    pub cache_tokens: Option<String>,
}

/// `ConversationsCapability` — per-host capability probe document.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationsCapability {
    pub contract: String,
    pub version: String,
    pub read_only: bool,
    pub commands: HashSet<String>,
    pub mutation_commands: HashSet<String>,
    pub providers: Vec<ConversationsProviderInfo>,
    pub event_types: Vec<String>,
}

/// `ConversationsIndexSummary` — `index`/`refresh` response document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsIndexSummary {
    pub sessions_indexed: f64,
    pub events_appended: f64,
    pub indexed: Vec<IndexEntry>,
    pub skipped: Vec<IndexSkip>,
}

/// One `indexed[]` row.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub key: String,
    pub provider: Option<String>,
    pub session_id: Option<String>,
    pub events_appended: f64,
    pub total_events: Option<f64>,
    pub reindexed: bool,
    pub malformed_lines: f64,
}

/// One `skipped[]` row.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexSkip {
    pub pane_id: Option<String>,
    pub provider: Option<String>,
    pub session_id: Option<String>,
    pub reason: String,
    pub cwd: Option<String>,
}

/* --------------------------- doc parsers ------------------------------ */

fn is_record(v: &Value) -> bool {
    v.is_object()
}

fn s(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|n| n.is_finite())
}

fn boolean(v: Option<&Value>) -> Option<bool> {
    v.and_then(Value::as_bool)
}

fn bool_true(v: Option<&Value>) -> bool {
    v.and_then(Value::as_bool) == Some(true)
}

fn str_vec(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn str_set(v: Option<&Value>) -> HashSet<String> {
    str_vec(v).into_iter().collect()
}

/// Contract guard shared by every document parser: absent contract or
/// the `herdr-plugins.conversations/` prefix only — a foreign contract
/// rejects the whole document. TS `contract === undefined` maps to a
/// missing key; an explicit `null` (or non-string) rejects.
fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None => true,
        Some(Value::String(c)) => c.starts_with(CONVERSATIONS_CONTRACT_PREFIX),
        _ => false,
    }
}

/// Record-level contract guard (`conversationsSessionFromDoc` /
/// `conversationsEventFromDoc`): a string `contract` that does not
/// carry the prefix rejects the entry.
fn record_contract_allowed(raw: &Value) -> bool {
    match raw.get("contract") {
        Some(Value::String(c)) => c.starts_with(CONVERSATIONS_CONTRACT_PREFIX),
        _ => true,
    }
}

fn identity_from_doc(raw: Option<&Value>) -> Option<ConversationsIdentity> {
    let raw = raw.filter(|v| is_record(v))?;
    let agent_session = raw
        .get("agent_session")
        .filter(|v| is_record(v))
        .map(|a| AgentSessionRef {
            agent: s(a.get("agent")),
            kind: s(a.get("kind")),
            value: s(a.get("value")),
        });
    Some(ConversationsIdentity {
        host: s(raw.get("host")),
        herdr_session: s(raw.get("herdr_session")),
        workspace_id: s(raw.get("workspace_id")),
        tab_id: s(raw.get("tab_id")),
        pane_id: s(raw.get("pane_id")),
        agent: s(raw.get("agent")),
        agent_session,
        state_change_seq: num(raw.get("state_change_seq")),
    })
}

fn live_binding_from_doc(raw: Option<&Value>) -> Option<ConversationsLiveBinding> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(ConversationsLiveBinding {
        pane_id: s(raw.get("pane_id")),
        agent_session_value: s(raw.get("agent_session_value")),
        state_change_seq: num(raw.get("state_change_seq")),
    })
}

/// `conversationsSessionFromDoc` — `None` when required identity
/// fields are missing or the record contract is foreign.
pub fn session_from_doc(raw: &Value) -> Option<ConversationsSession> {
    if !is_record(raw) || !record_contract_allowed(raw) {
        return None;
    }
    let key = s(raw.get("key")).filter(|k| !k.is_empty())?;
    let provider = s(raw.get("provider")).filter(|p| !p.is_empty())?;
    let session_id = s(raw.get("session_id"))?;
    Some(ConversationsSession {
        key,
        provider,
        provider_status: s(raw.get("provider_status")),
        session_id,
        cwd: s(raw.get("cwd")),
        transcript_path: s(raw.get("transcript_path")),
        status: s(raw.get("status")).unwrap_or_else(|| "unknown".to_string()),
        error: s(raw.get("error")),
        identity: identity_from_doc(raw.get("identity")),
        live: live_binding_from_doc(raw.get("live")),
        live_session: s(raw.get("live_session")),
        stale: bool_true(raw.get("stale")),
        stale_reason: s(raw.get("stale_reason")),
        event_count: num(raw.get("event_count")),
        turn_count: num(raw.get("turn_count")),
        first_event_at: s(raw.get("first_event_at")),
        last_event_at: s(raw.get("last_event_at")),
        last_indexed_at: s(raw.get("last_indexed_at")),
        transcript_present: boolean(raw.get("transcript_present")),
        events_present: boolean(raw.get("events_present")),
    })
}

/// `sessions` document: `{contract, ok:true, sessions:[…]}` newest
/// activity first; malformed entries are skipped, not fabricated.
pub fn sessions_from_doc(doc: &Value) -> Option<Vec<ConversationsSession>> {
    if !contract_allowed(doc) {
        return None;
    }
    let raw_sessions = doc.get("sessions")?.as_array()?;
    let mut sessions = Vec::with_capacity(raw_sessions.len());
    for raw in raw_sessions {
        if let Some(session) = session_from_doc(raw) {
            sessions.push(session);
        }
    }
    Some(sessions)
}

fn usage_from_doc(raw: Option<&Value>) -> Option<ConversationsEventUsage> {
    let raw = raw.filter(|v| is_record(v))?;
    Some(ConversationsEventUsage {
        input_tokens: num(raw.get("input_tokens")),
        output_tokens: num(raw.get("output_tokens")),
        cache_read_input_tokens: num(raw.get("cache_read_input_tokens")),
        cache_creation_input_tokens: num(raw.get("cache_creation_input_tokens")),
        thinking_tokens: num(raw.get("thinking_tokens")),
    })
}

/// `conversationsEventFromDoc` — `None` when the type discriminator is
/// missing or the record contract is foreign.
pub fn event_from_doc(raw: &Value) -> Option<ConversationsEvent> {
    if !is_record(raw) || !record_contract_allowed(raw) {
        return None;
    }
    let event_type = s(raw.get("type")).filter(|t| !t.is_empty())?;
    Some(ConversationsEvent {
        event_id: s(raw.get("event_id")),
        event_type,
        timestamp: s(raw.get("timestamp")),
        identity: identity_from_doc(raw.get("identity")),
        turn_index: num(raw.get("turn_index")),
        model: s(raw.get("model")),
        usage: usage_from_doc(raw.get("usage")),
        cost_usd: num(raw.get("cost_usd")),
        text: s(raw.get("text")),
        text_truncated: bool_true(raw.get("text_truncated")),
        tool_use_id: s(raw.get("tool_use_id")),
        tool_name: s(raw.get("tool_name")),
        tool_input: raw.get("tool_input").cloned().filter(|v| !v.is_null()),
        input_truncated: bool_true(raw.get("input_truncated")),
        is_error: boolean(raw.get("is_error")),
        subtype: s(raw.get("subtype")),
        sidechain: bool_true(raw.get("sidechain")),
    })
}

/// `pageFields` result — `(limit, returned, next_cursor, has_more,
/// malformed_lines, duplicates_skipped, restarted_sessions)`.
type PageFields = (Option<f64>, Option<f64>, Option<String>, bool, f64, f64, Vec<String>);

/// Shared `page` sub-object fields (`pageFields` in TS).
fn page_fields(doc: &Value) -> PageFields {
    let page = doc.get("page").filter(|p| p.is_object());
    (
        page.and_then(|p| num(p.get("limit"))),
        page.and_then(|p| num(p.get("returned"))),
        page.and_then(|p| s(p.get("next_cursor"))).filter(|c| !c.is_empty()),
        page.and_then(|p| p.get("has_more")).and_then(Value::as_bool) == Some(true),
        page.and_then(|p| num(p.get("malformed_lines"))).unwrap_or(0.0),
        page.and_then(|p| num(p.get("duplicates_skipped"))).unwrap_or(0.0),
        page.map(|p| str_vec(p.get("restarted_sessions"))).unwrap_or_default(),
    )
}

/// `history` document: `{contract, session:{…}, events:[…], page:{…}}`.
pub fn history_from_doc(doc: &Value) -> Option<ConversationsHistoryPage> {
    if !contract_allowed(doc) {
        return None;
    }
    let events_raw = doc.get("events")?.as_array()?;
    let mut events = Vec::with_capacity(events_raw.len());
    for raw in events_raw {
        if let Some(event) = event_from_doc(raw) {
            events.push(event);
        }
    }
    let page = doc.get("page").filter(|p| p.is_object());
    let (limit, returned, next_cursor, has_more, malformed, duplicates, _) = page_fields(doc);
    Some(ConversationsHistoryPage {
        session: doc.get("session").and_then(session_from_doc),
        selector_note: s(doc.get("selector_note")),
        events,
        limit,
        offset: page.and_then(|p| num(p.get("offset"))),
        returned,
        next_cursor,
        has_more,
        malformed_lines: malformed,
        duplicates_skipped: duplicates,
        events_present: boolean(page.and_then(|p| p.get("events_present"))),
        events_size: page.and_then(|p| num(p.get("events_size"))),
    })
}

fn search_result_from_doc(raw: &Value) -> Option<ConversationsSearchResult> {
    if !is_record(raw) {
        return None;
    }
    let session_key = s(raw.get("session_key")).filter(|k| !k.is_empty())?;
    Some(ConversationsSearchResult {
        session_key,
        event_id: s(raw.get("event_id")),
        event_type: s(raw.get("type")),
        timestamp: s(raw.get("timestamp")),
        turn_index: num(raw.get("turn_index")),
        matched_fields: str_vec(raw.get("matched_fields")),
        event: raw.get("event").and_then(event_from_doc),
    })
}

/// `search` document: `{contract, query, filters, results:[…],
/// page:{…}, sessions:[…]}`.
pub fn search_from_doc(doc: &Value) -> Option<ConversationsSearchPage> {
    if !contract_allowed(doc) {
        return None;
    }
    let results_raw = doc.get("results")?.as_array()?;
    let sessions_raw = doc.get("sessions")?.as_array()?;
    let mut results = Vec::with_capacity(results_raw.len());
    for raw in results_raw {
        if let Some(result) = search_result_from_doc(raw) {
            results.push(result);
        }
    }
    let mut sessions = Vec::with_capacity(sessions_raw.len());
    for raw in sessions_raw {
        if let Some(session) = session_from_doc(raw) {
            sessions.push(session);
        }
    }
    let filters = doc.get("filters").filter(|f| is_record(f)).map(|f| {
        ConversationsSearchFilters {
            pane_id: s(f.get("pane_id")),
            session_id: s(f.get("session_id")),
            provider: s(f.get("provider")),
            event_type: s(f.get("type")),
        }
    });
    let (limit, returned, next_cursor, has_more, malformed, duplicates, restarted) = page_fields(doc);
    Some(ConversationsSearchPage {
        query: s(doc.get("query")),
        filters,
        selector_note: s(doc.get("selector_note")),
        results,
        limit,
        returned,
        next_cursor,
        has_more,
        malformed_lines: malformed,
        duplicates_skipped: duplicates,
        restarted_sessions: restarted,
        sessions,
    })
}

fn show_match_from_doc(raw: &Value) -> Option<ConversationsShowMatch> {
    if !is_record(raw) {
        return None;
    }
    let session_key = s(raw.get("session_key")).filter(|k| !k.is_empty())?;
    Some(ConversationsShowMatch {
        session_key,
        matched_fields: str_vec(raw.get("matched_fields")),
        event: raw.get("event").and_then(event_from_doc),
    })
}

/// `show` document: `{contract, ref, resolved:{kind}, results:[…],
/// matched, truncated, sessions:[…]}` — no `page`/cursor.
pub fn show_from_doc(doc: &Value) -> Option<ConversationsShowPage> {
    if !contract_allowed(doc) {
        return None;
    }
    let results_raw = doc.get("results")?.as_array()?;
    let sessions_raw = doc.get("sessions")?.as_array()?;
    let mut results = Vec::with_capacity(results_raw.len());
    for raw in results_raw {
        if let Some(m) = show_match_from_doc(raw) {
            results.push(m);
        }
    }
    let mut sessions = Vec::with_capacity(sessions_raw.len());
    for raw in sessions_raw {
        if let Some(session) = session_from_doc(raw) {
            sessions.push(session);
        }
    }
    let resolved_kind = doc
        .get("resolved")
        .filter(|r| is_record(r))
        .and_then(|r| s(r.get("kind")));
    Some(ConversationsShowPage {
        reference: s(doc.get("ref")),
        resolved_kind,
        selector_note: s(doc.get("selector_note")),
        results,
        matched: num(doc.get("matched")),
        truncated: bool_true(doc.get("truncated")),
        sessions,
    })
}

fn provider_from_doc(raw: &Value) -> Option<ConversationsProviderInfo> {
    if !is_record(raw) {
        return None;
    }
    let id = s(raw.get("id")).filter(|i| !i.is_empty())?;
    let cache_tokens = raw
        .get("usage")
        .filter(|u| is_record(u))
        .and_then(|u| s(u.get("cache_tokens")));
    Some(ConversationsProviderInfo {
        id,
        status: s(raw.get("status")).unwrap_or_else(|| "unknown".to_string()),
        reason: s(raw.get("reason")),
        formats: str_vec(raw.get("formats")),
        cache_tokens,
    })
}

/// `conversationsCapabilityFromDoc` — `None` on a missing/foreign
/// contract (stricter than the read docs: `contract` is required).
pub fn capability_from_doc(doc: &Value) -> Option<ConversationsCapability> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(CONVERSATIONS_CONTRACT_PREFIX) {
        return None;
    }
    let providers = doc
        .get("providers")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(provider_from_doc).collect())
        .unwrap_or_default();
    Some(ConversationsCapability {
        contract,
        version: s(doc.get("version")).unwrap_or_default(),
        read_only: bool_true(doc.get("read_only")),
        commands: str_set(doc.get("commands")),
        mutation_commands: str_set(doc.get("mutation_commands")),
        providers,
        event_types: str_vec(doc.get("event_types")),
    })
}

/// `conversationsIndexFromDoc` — `index`/`refresh` document; `None` on
/// a foreign contract or malformed payload.
pub fn index_from_doc(doc: &Value) -> Option<ConversationsIndexSummary> {
    if !contract_allowed(doc) {
        return None;
    }
    let indexed_raw = doc.get("indexed")?.as_array()?;
    let skipped_raw = doc.get("skipped")?.as_array()?;
    let sessions_indexed = num(doc.get("sessions_indexed"))?;
    let events_appended = num(doc.get("events_appended"))?;
    let mut indexed = Vec::with_capacity(indexed_raw.len());
    for raw in indexed_raw {
        if !is_record(raw) {
            continue;
        }
        let Some(key) = s(raw.get("key")).filter(|k| !k.is_empty()) else {
            continue;
        };
        indexed.push(IndexEntry {
            key,
            provider: s(raw.get("provider")),
            session_id: s(raw.get("session_id")),
            events_appended: num(raw.get("events_appended")).unwrap_or(0.0),
            total_events: num(raw.get("total_events")),
            reindexed: bool_true(raw.get("reindexed")),
            malformed_lines: num(raw.get("malformed_lines")).unwrap_or(0.0),
        });
    }
    let mut skipped = Vec::with_capacity(skipped_raw.len());
    for raw in skipped_raw {
        if !is_record(raw) {
            continue;
        }
        let Some(reason) = s(raw.get("reason")).filter(|r| !r.is_empty()) else {
            continue;
        };
        skipped.push(IndexSkip {
            pane_id: s(raw.get("pane_id")),
            provider: s(raw.get("provider")),
            session_id: s(raw.get("session_id")),
            reason,
            cwd: s(raw.get("cwd")),
        });
    }
    Some(ConversationsIndexSummary {
        sessions_indexed,
        events_appended,
        indexed,
        skipped,
    })
}

/* ------------------------------ errors -------------------------------- */

/// `ConversationsUnavailableReason` — boundary-level unavailability
/// (ADR-0011 §10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversationsUnavailableReason {
    NotInstalled,
    Disabled,
    Incompatible,
    Unreachable,
    Error,
}

impl ConversationsUnavailableReason {
    /// The TS `UNAVAILABLE_LABELS` keys (`not_installed`, …) — the
    /// surface prefixes its own "conversations …" wording.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Disabled => "disabled",
            Self::Incompatible => "incompatible",
            Self::Unreachable => "unreachable",
            Self::Error => "error",
        }
    }
}

/// `classifyConversationsError` — boundary codes map via the shared
/// table plus `session_unreachable` (the plugin could not reach the
/// herdr session for `index`); everything else is a plugin-side
/// `error` with the plugin's own wording — nothing fabricated.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedConversationsError {
    pub reason: ConversationsUnavailableReason,
    pub detail: String,
}

pub fn classify_conversations_error(code: &str, detail: &str) -> ClassifiedConversationsError {
    let boundary = plugin_boundary_reason(code).or(if code == "session_unreachable" {
        Some(PluginBoundaryReason::Unreachable)
    } else {
        None
    });
    let reason = match boundary {
        Some(PluginBoundaryReason::NotInstalled) => ConversationsUnavailableReason::NotInstalled,
        Some(PluginBoundaryReason::Disabled) => ConversationsUnavailableReason::Disabled,
        Some(PluginBoundaryReason::Incompatible) => ConversationsUnavailableReason::Incompatible,
        Some(PluginBoundaryReason::Unreachable) => ConversationsUnavailableReason::Unreachable,
        None => ConversationsUnavailableReason::Error,
    };
    ClassifiedConversationsError {
        reason,
        detail: detail.to_string(),
    }
}

/// `conversationsErrorHint` — the plugin's structured `error.hint`
/// carried across the bridge in `ApiError.fields`; verbatim or `None`.
pub fn conversations_error_hint(fields: Option<&Value>) -> Option<String> {
    fields
        .filter(|f| is_record(f))
        .and_then(|f| s(f.get("hint")))
}

/* --------------------------- argv builders (pure) --------------------- */

/// `sessions [--offline]`.
pub fn sessions_args(offline: bool) -> Vec<String> {
    if offline {
        vec!["--offline".to_string()]
    } else {
        Vec::new()
    }
}

/// Options shared by the paged/filtered read commands.
#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    pub session_id: Option<String>,
    pub pane_id: Option<String>,
    pub provider: Option<String>,
    pub event_type: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
    pub offline: bool,
}

fn push_opt(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        args.push(flag.to_string());
        args.push(v.to_string());
    }
}

fn push_limit_cursor_offline(args: &mut Vec<String>, opts: &ReadOptions) {
    if let Some(limit) = opts.limit.filter(|l| *l > 0) {
        args.push("--limit".to_string());
        args.push(limit.to_string());
    }
    push_opt(args, "--cursor", opts.cursor.as_deref());
    if opts.offline {
        args.push("--offline".to_string());
    }
}

/// `history (--session-id REF | --pane PANE) [--limit N] [--cursor CUR]
/// [--offline]` — exactly one selector; session_id wins like the TS
/// `if/else if` (the plugin treats both-present as its own usage
/// error, so the caller must not send both).
pub fn history_args(opts: &ReadOptions) -> Vec<String> {
    let mut args = Vec::new();
    if opts
        .session_id
        .as_deref()
        .is_some_and(|v| !v.is_empty())
    {
        args.push("--session-id".to_string());
        args.push(opts.session_id.clone().unwrap_or_default());
    } else {
        push_opt(&mut args, "--pane", opts.pane_id.as_deref());
    }
    push_limit_cursor_offline(&mut args, opts);
    args
}

/// `search <query> [--pane PANE] [--session-id REF] [--provider ID]
/// [--type TYPE] [--limit N] [--cursor CUR] [--offline]`. The query is
/// one positional argument.
pub fn search_args(query: &str, opts: &ReadOptions) -> Vec<String> {
    let mut args = vec![query.to_string()];
    push_opt(&mut args, "--pane", opts.pane_id.as_deref());
    push_opt(&mut args, "--session-id", opts.session_id.as_deref());
    push_opt(&mut args, "--provider", opts.provider.as_deref());
    push_opt(&mut args, "--type", opts.event_type.as_deref());
    push_limit_cursor_offline(&mut args, opts);
    args
}

/// `show <ref> [--session-id REF] [--pane PANE] [--provider ID]
/// [--offline]` — no limit/cursor (results cap upstream at 200).
pub fn show_args(reference: &str, opts: &ReadOptions) -> Vec<String> {
    let mut args = vec![reference.to_string()];
    push_opt(&mut args, "--session-id", opts.session_id.as_deref());
    push_opt(&mut args, "--pane", opts.pane_id.as_deref());
    push_opt(&mut args, "--provider", opts.provider.as_deref());
    if opts.offline {
        args.push("--offline".to_string());
    }
    args
}

/// Stable `show` reference for an indexed event (contract §show):
/// tool events resolve the call/result pair via `tool:<tool_use_id>`,
/// turn boundaries via `turn:<n>`, everything else the bare
/// `event_id`. `None` when the event carries no stable reference —
/// never a fabricated ref.
pub fn show_ref(event: &ConversationsEvent) -> Option<String> {
    if let Some(id) = event.tool_use_id.as_deref().filter(|i| !i.is_empty()) {
        return Some(format!("tool:{id}"));
    }
    if event.event_type == "turn" {
        if let Some(n) = event.turn_index {
            return Some(format!("turn:{n}"));
        }
    }
    event
        .event_id
        .as_deref()
        .filter(|i| !i.is_empty())
        .map(str::to_string)
}

/* ------------------------- capability gating -------------------------- */

/// `cap` argument shape for [`supports`]/[`supports_mutation`]:
/// `None` = still probing (TS `undefined`), `Some(None)` = boundary
/// failure cached (TS `null`), `Some(Some(cap))` = parsed capability.
pub type CapabilityLookup<'a> = Option<Option<&'a ConversationsCapability>>;

/// `conversationsSupports` — `None` cap = still probing; `false`
/// covers a null cap (boundary failure) or a missing command.
pub fn supports(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    match cap {
        None => None,
        Some(None) => Some(false),
        Some(Some(c)) => Some(c.commands.contains(command)),
    }
}

/// `conversationsSupportsMutation` — requires ALL of: the command in
/// the local allowlist, the advertised `mutation_commands` set, and
/// the flat `commands` list. A doc that omits `mutation_commands`
/// never offers the mutation.
pub fn supports_mutation(cap: CapabilityLookup<'_>, command: &str) -> Option<bool> {
    let cap = match cap {
        None => return None,
        Some(None) => return Some(false),
        Some(Some(c)) => c,
    };
    if !CONVERSATIONS_MUTATION_COMMANDS.contains(&command) {
        return Some(false);
    }
    Some(cap.mutation_commands.contains(command) && cap.commands.contains(command))
}

/// `capabilityOk` — the refresh-flow capability check: contract prefix
/// AND every `REQUIRED_COMMANDS` entry present in `commands`.
pub fn capability_ok(doc: &Value) -> Option<(String, String)> {
    let contract = s(doc.get("contract"))?;
    if !contract.starts_with(CONVERSATIONS_CONTRACT_PREFIX) {
        return None;
    }
    let commands = doc.get("commands")?.as_array()?;
    for required in REQUIRED_COMMANDS {
        if !commands.iter().any(|c| c.as_str() == Some(required)) {
            return None;
        }
    }
    Some((
        contract,
        s(doc.get("version")).unwrap_or_default(),
    ))
}

/* ------------------------------ store --------------------------------- */

/// `ConversationsMachineStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum ConversationsMachineStatus {
    Loading,
    Ready { contract: String, version: String },
    Unavailable {
        reason: ConversationsUnavailableReason,
        detail: Option<String>,
    },
}

/// `ConversationsMachineState` — one machine's conversations
/// projection. A refresh failure keeps the last good session list
/// (same rule as the TS store: a transient error must not un-render
/// rows the plugin still reports).
#[derive(Debug, Clone, Default)]
pub struct ConversationsMachineState {
    pub status: Option<ConversationsMachineStatus>,
    pub sessions: Vec<ConversationsSession>,
}

/// `CAPABILITY_TTL_MS` / `CAPABILITY_ERROR_TTL_MS` / `SNAPSHOT_REFRESH_MIN_MS`.
pub const CAPABILITY_TTL_MS: u64 = 30_000;
pub const CAPABILITY_ERROR_TTL_MS: u64 = 10_000;
/// `SNAPSHOT_REFRESH_MIN_MS` (issue #422): snapshot pushes are a
/// polling heartbeat — each machine refreshes at most once per window
/// so continuous herdr activity cannot become a plugin-CLI spawn
/// storm.
pub const SNAPSHOT_REFRESH_MIN_MS: u64 = 15_000;

/// `ConversationsStore` — the per-machine projection map plus the
/// refresh dedup the TS `inflight` map provides. Frame issuance stays
/// in the view; this type owns status/sessions truth and the
/// keep-last-good rule.
#[derive(Debug, Default)]
pub struct ConversationsStore {
    states: HashMap<String, ConversationsMachineState>,
    /// Machines with a refresh in flight (the TS `inflight` dedup).
    inflight: HashSet<String>,
    /// Capability documents keyed by machine with their fetch
    /// timestamps — the TS `capabilityCache` TTLs (30s ok / 10s err).
    capabilities: HashMap<String, (Option<ConversationsCapability>, u64)>,
    /// `lastRefreshAt` — last refresh start per machine (ms).
    last_refresh_at: HashMap<String, u64>,
    /// Machines with a `conversationsCapability` probe in flight (the
    /// TS `capabilityInflight` dedup).
    capability_inflight: HashSet<String>,
}

impl ConversationsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// `getConversationsState` — `None` ≡ the TS `EMPTY` loading row.
    pub fn state(&self, machine: &str) -> Option<&ConversationsMachineState> {
        self.states.get(machine)
    }

    /// `states.get(machine) ?? EMPTY` — a missing machine reads as
    /// loading with no sessions.
    pub fn state_or_loading(&self, machine: &str) -> ConversationsMachineState {
        self.states
            .get(machine)
            .cloned()
            .unwrap_or(ConversationsMachineState {
                status: Some(ConversationsMachineStatus::Loading),
                sessions: Vec::new(),
            })
    }

    /// `conversationsReady`.
    pub fn ready(&self, machine: &str) -> bool {
        matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(ConversationsMachineStatus::Ready { .. })
        )
    }

    /// Begin a refresh for `machine`: mark loading (unless already
    /// ready — the TS keeps rendering rows while revalidating), claim
    /// the inflight slot and stamp `lastRefreshAt`. `false` when a
    /// refresh is already in flight — the caller must not issue
    /// another frame set.
    pub fn begin_refresh(&mut self, machine: &str, now_ms: u64) -> bool {
        if !self.inflight.insert(machine.to_string()) {
            return false;
        }
        self.last_refresh_at.insert(machine.to_string(), now_ms);
        let previous_ready = matches!(
            self.states.get(machine).and_then(|s| s.status.as_ref()),
            Some(ConversationsMachineStatus::Ready { .. })
        );
        if !previous_ready {
            self.states.insert(
                machine.to_string(),
                ConversationsMachineState {
                    status: Some(ConversationsMachineStatus::Loading),
                    sessions: Vec::new(),
                },
            );
        }
        true
    }

    /// The refresh settled — release the inflight slot. Callers that
    /// abandon a refresh mid-flight (dialog closed) must still call
    /// this or the machine can never refresh again.
    pub fn end_refresh(&mut self, machine: &str) {
        self.inflight.remove(machine);
    }

    pub fn is_refreshing(&self, machine: &str) -> bool {
        self.inflight.contains(machine)
    }

    /// `refreshConversations` success tail: ready status + the parsed
    /// session list.
    pub fn apply_ready(&mut self, machine: &str, contract: String, version: String, sessions: Vec<ConversationsSession>) {
        self.states.insert(
            machine.to_string(),
            ConversationsMachineState {
                status: Some(ConversationsMachineStatus::Ready { contract, version }),
                sessions,
            },
        );
    }

    /// `refreshConversations` failure tail: classified unavailability
    /// while KEEPING the last good session list when the previous
    /// state was ready (transient errors must not un-render rows).
    pub fn apply_unavailable(
        &mut self,
        machine: &str,
        reason: ConversationsUnavailableReason,
        detail: Option<String>,
    ) {
        let sessions = match self.states.get(machine) {
            Some(prev) if matches!(prev.status, Some(ConversationsMachineStatus::Ready { .. })) => {
                prev.sessions.clone()
            }
            _ => Vec::new(),
        };
        self.states.insert(
            machine.to_string(),
            ConversationsMachineState {
                status: Some(ConversationsMachineStatus::Unavailable { reason, detail }),
                sessions,
            },
        );
    }

    /// `conversationsCapability` cache read — `None` = probing (the
    /// TS `undefined`), `Some(None)` = boundary failure cached,
    /// `Some(Some(cap))` = parsed capability. TTLs: 30s ok / 10s err.
    pub fn cached_capability(&self, machine: &str, now_ms: u64) -> Option<Option<ConversationsCapability>> {
        let (cap, at) = self.capabilities.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        if now_ms.saturating_sub(*at) < ttl {
            Some(cap.clone())
        } else {
            None
        }
    }

    /// Claim the capability-probe slot for `machine` (the TS
    /// `capabilityInflight` dedup). `false` while one is in flight —
    /// the caller must not issue a second `capability` call.
    pub fn begin_capability_probe(&mut self, machine: &str) -> bool {
        self.capability_inflight.insert(machine.to_string())
    }

    /// Release the capability-probe slot — call on every settle path.
    pub fn end_capability_probe(&mut self, machine: &str) {
        self.capability_inflight.remove(machine);
    }

    /// `scheduleRefresh`'s per-machine throttle: `true` when the last
    /// refresh started at least [`SNAPSHOT_REFRESH_MIN_MS`] ago (or
    /// never ran).
    pub fn refresh_due(&self, machine: &str, now_ms: u64) -> bool {
        now_ms.saturating_sub(*self.last_refresh_at.get(machine).unwrap_or(&0))
            >= SNAPSHOT_REFRESH_MIN_MS
    }

    /// Record a capability probe result (success or boundary failure).
    pub fn cache_capability(&mut self, machine: &str, cap: Option<ConversationsCapability>, now_ms: u64) {
        self.capabilities
            .insert(machine.to_string(), (cap, now_ms));
    }

    /// Machine went offline/disabled or vanished — drop its state and
    /// cached capability like the TS `onMachineStatus`/`onMachines`
    /// cleanup.
    pub fn remove_machine(&mut self, machine: &str) {
        self.states.remove(machine);
        self.inflight.remove(machine);
        self.capabilities.remove(machine);
        self.last_refresh_at.remove(machine);
        self.capability_inflight.remove(machine);
    }

    /// `onMachines` cleanup reduced to the render sync: drop every
    /// machine no longer in the bridge's machine list.
    pub fn prune(&mut self, keep: &HashSet<String>) {
        self.states.retain(|m, _| keep.contains(m));
        self.inflight.retain(|m| keep.contains(m));
        self.capabilities.retain(|m, _| keep.contains(m));
        self.last_refresh_at.retain(|m, _| keep.contains(m));
        self.capability_inflight.retain(|m| keep.contains(m));
    }

    /// TTL-checked capability lookup by reference — the surface's
    /// `conversationsSupports`/`supportsMutation` gate reads this
    /// every render without cloning the document.
    pub fn capability_lookup<'a>(
        &'a self,
        machine: &str,
        now_ms: u64,
    ) -> Option<Option<&'a ConversationsCapability>> {
        let (cap, at) = self.capabilities.get(machine)?;
        let ttl = if cap.is_some() {
            CAPABILITY_TTL_MS
        } else {
            CAPABILITY_ERROR_TTL_MS
        };
        if now_ms.saturating_sub(*at) < ttl {
            Some(cap.as_ref())
        } else {
            None
        }
    }
}

/// `eventSummary` in ConversationsSurface.tsx — the one-line summary
/// an event row/search row renders: text verbatim (with the plugin's
/// truncation marker), tool name + use id, system subtype, the turn
/// boundary label, else the raw type.
pub fn event_summary(event: &ConversationsEvent) -> String {
    if let Some(text) = event.text.as_deref().filter(|t| !t.is_empty()) {
        return if event.text_truncated {
            format!("{text}…")
        } else {
            text.to_string()
        };
    }
    if let Some(name) = event.tool_name.as_deref() {
        return match event.tool_use_id.as_deref() {
            Some(id) => format!("tool: {name} ({id})"),
            None => format!("tool: {name}"),
        };
    }
    if let Some(subtype) = event.subtype.as_deref() {
        return format!("system: {subtype}");
    }
    if event.event_type == "turn" {
        return "turn boundary".to_string();
    }
    event.event_type.clone()
}

/// `sessionStatus` in ConversationsSurface.tsx — the session row's
/// status badge variant: ok→success, missing→warning, error→error,
/// anything else neutral.
pub fn session_status_variant(status: &str) -> &'static str {
    match status {
        "ok" => "success",
        "missing" => "warning",
        "error" => "error",
        _ => "neutral",
    }
}

/* ------------------------- surface presentation ------------------------ */

/// `UNAVAILABLE_LABELS` in ConversationsSurface.tsx — the note text
/// for a classified unavailability (detail appended by the caller).
pub fn unavailable_label(reason: ConversationsUnavailableReason) -> &'static str {
    match reason {
        ConversationsUnavailableReason::NotInstalled => "conversations plugin not installed",
        ConversationsUnavailableReason::Disabled => "conversations plugin disabled",
        ConversationsUnavailableReason::Incompatible => "conversations contract incompatible",
        ConversationsUnavailableReason::Unreachable => "conversations host unreachable",
        ConversationsUnavailableReason::Error => "conversations unavailable",
    }
}

/// `errorText` in ConversationsSurface.tsx — classified reason +
/// plugin detail verbatim + the structured `error.hint` when the
/// bridge carried `fields`.
pub fn error_text(code: &str, detail: &str, fields: Option<&Value>) -> String {
    let classified = classify_conversations_error(code, detail);
    let mut text = classified.reason.as_str().to_string();
    if !classified.detail.is_empty() {
        text.push_str(" — ");
        text.push_str(&classified.detail);
    }
    if let Some(hint) = conversations_error_hint(fields) {
        text.push_str(" (");
        text.push_str(&hint);
        text.push(')');
    }
    text
}

/// `formatTime` — ISO-8601 renders as `YYYY-MM-DD HH:MM`; anything
/// else (including `None`) stays verbatim like the TS `NaN` fallback.
pub fn format_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };
    let b = iso.as_bytes();
    if b.len() >= 16
        && b[4] == b'-'
        && b[7] == b'-'
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
    {
        let mut out = String::with_capacity(16);
        out.push_str(&iso[..10]);
        out.push(' ');
        out.push_str(&iso[11..16]);
        return out;
    }
    iso.to_string()
}

/// The `pushNotice` title `indexNow` builds — plugin-reported counts
/// only; skipped reasons dedupe verbatim.
pub fn index_notice_text(summary: &ConversationsIndexSummary) -> String {
    let sessions = summary.sessions_indexed;
    let events = summary.events_appended;
    let mut text = format!(
        "Index: {sessions} session{} indexed, {events} event{} appended",
        if sessions == 1.0 { "" } else { "s" },
        if events == 1.0 { "" } else { "s" },
    );
    if !summary.skipped.is_empty() {
        let mut reasons: Vec<&str> = summary
            .skipped
            .iter()
            .map(|s| s.reason.as_str())
            .collect();
        reasons.sort_unstable();
        reasons.dedup();
        text.push_str(&format!(
            ", {} skipped ({})",
            summary.skipped.len(),
            reasons.join(", ")
        ));
    }
    text
}

/* ------------------------- dialog view state --------------------------- */

/// One expanded session's paged history — the TS `SessionHistory`
/// `pages`/`error`/`loadingMore` triple. `requested` marks the first
/// page fetch so re-expanding does not refetch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionHistory {
    pub requested: bool,
    pub pages: Vec<ConversationsHistoryPage>,
    pub error: Option<String>,
    pub loading_more: bool,
}

/// The search panel's paged state — `pages`/`searched`/`loading`/
/// `loadingMore`/`error` from `SearchPanel`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationsSearchState {
    pub query: String,
    pub pages: Vec<ConversationsSearchPage>,
    pub searched: Option<String>,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
}

/// `ShowDetail` resolution state for one expanded event row.
#[derive(Debug, Clone, PartialEq)]
pub enum ConversationsShowState {
    Loading,
    Ready(ConversationsShowPage),
    Error(String),
}

/// `show` request key — one detail per (session, ref) pair like the
/// TS `requestKey = machine + sessionKey + showRef`.
pub fn show_key(session_key: &str, show_ref: &str) -> String {
    format!("{session_key}\u{0}{show_ref}")
}

/// `conversationsEventKey` — the view's expansion key for one event
/// row: `sessionKey:<event_id>` when the event carries an id, else
/// `sessionKey:<flattened index>`. The `show`/`expandedEvents` slots
/// and the `findHistoryEvent` lookup all key on this.
pub fn event_key(session_key: &str, event: &ConversationsEvent, index: usize) -> String {
    match event.event_id.as_deref() {
        Some(id) => format!("{session_key}:{id}"),
        None => format!("{session_key}:{index}"),
    }
}

/// The open `ConversationsSurface` dialog's client-side state —
/// expansion/history/search/show bookkeeping. Session list + status
/// truth lives in [`ConversationsStore`] (shared with the snapshot
/// refresh path), exactly like the TS split between the store and the
/// component's local state.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationsDialog {
    pub machine: String,
    /// Expanded session keys (`SessionRow` `expanded`).
    pub expanded: HashSet<String>,
    /// `session.key` → paged history state.
    pub histories: HashMap<String, SessionHistory>,
    pub search: ConversationsSearchState,
    /// `show` fetch states keyed by the view's event key
    /// (`session.key:<event_id|index>`) — the TS `showByKey` slots,
    /// machine-namespaced upstream but already per-machine here.
    pub shows: HashMap<String, ConversationsShowState>,
    /// Event keys whose `show` detail is expanded — the TS
    /// `expandedEvents` set (`ShowableEventRow.open`).
    pub open_shows: HashSet<String>,
    /// `indexNow` in flight — disables the action, never blocks close.
    pub index_busy: bool,
    /// `historySeq`/`showSeq` — per-key fetch generations. Collapse/
    /// delete bumps the counter so a late `history`/`show` result for
    /// a stale request drops (the TS `cancelled` guard).
    pub history_seq: HashMap<String, u64>,
    pub show_seq: HashMap<String, u64>,
}

impl ConversationsDialog {
    pub fn new(machine: &str) -> Self {
        Self {
            machine: machine.to_string(),
            expanded: HashSet::new(),
            histories: HashMap::new(),
            search: ConversationsSearchState::default(),
            shows: HashMap::new(),
            open_shows: HashSet::new(),
            index_busy: false,
            history_seq: HashMap::new(),
            show_seq: HashMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = "herdr-plugins.conversations/v1";

    fn identity() -> Value {
        json!({
            "host": "macbook",
            "herdr_session": "default",
            "workspace_id": "w1",
            "tab_id": "w1:t1",
            "pane_id": "w1:p1",
            "agent": "claude",
            "agent_session": { "agent": "claude", "kind": "session", "value": "sess-1" },
            "state_change_seq": 7,
        })
    }

    fn session() -> Value {
        json!({
            "key": "claude:sess-1",
            "provider": "claude",
            "provider_status": "supported",
            "session_id": "sess-1",
            "cwd": "/repo/proj",
            "transcript_path": "/home/u/.claude/projects/-repo-proj/sess-1.jsonl",
            "status": "ok",
            "error": null,
            "identity": identity(),
            "live": { "pane_id": "w1:p1", "agent_session_value": "sess-1", "state_change_seq": 9 },
            "live_session": "default",
            "stale": false,
            "stale_reason": null,
            "event_count": 6,
            "turn_count": 1,
            "first_event_at": "2026-01-01T00:00:00.000Z",
            "last_event_at": "2026-01-01T00:00:05.000Z",
            "last_indexed_at": "2026-01-01T00:01:00.000Z",
            "transcript_present": true,
        })
    }

    fn stale_session() -> Value {
        let mut s = session();
        s["key"] = json!("codex:sess-2");
        s["provider"] = json!("codex");
        s["session_id"] = json!("sess-2");
        s["live"] = Value::Null;
        s["stale"] = json!(true);
        s["stale_reason"] = json!("agent_session_changed");
        s["transcript_present"] = json!(false);
        s
    }

    fn event() -> Value {
        json!({
            "event_id": "u-1",
            "type": "user_message",
            "timestamp": "2026-01-01T00:00:00.000Z",
            "identity": identity(),
            "turn_index": 1,
            "model": null,
            "usage": null,
            "text": "fix the bug",
            "text_truncated": false,
            "tool_use_id": null,
            "tool_name": null,
            "tool_input": null,
            "input_truncated": false,
            "is_error": null,
            "subtype": null,
            "sidechain": false,
        })
    }

    fn tool_event() -> Value {
        json!({
            "event_id": "a-1:tool:tool-1",
            "type": "tool_call",
            "timestamp": "2026-01-01T00:00:02.000Z",
            "identity": identity(),
            "turn_index": 1,
            "model": "claude-test-1",
            "usage": {
                "input_tokens": 10,
                "output_tokens": 5,
                "cache_read_input_tokens": 3,
                "cache_creation_input_tokens": 2,
                "thinking_tokens": 1,
            },
            "cost_usd": 0.001,
            "text": null,
            "text_truncated": false,
            "tool_use_id": "tool-1",
            "tool_name": "Bash",
            "tool_input": { "command": "ls" },
            "input_truncated": false,
            "is_error": false,
            "subtype": null,
            "sidechain": true,
        })
    }

    fn capability_doc() -> Value {
        json!({
            "contract": CONTRACT,
            "command": "capability",
            "plugin": "rebuildup.conversations",
            "version": "0.9.0",
            "read_only": false,
            "mutation_commands": ["index", "refresh"],
            "commands": ["capability", "index", "refresh", "sessions", "history", "search", "show", "usage"],
            "providers": [
                { "id": "claude", "status": "supported", "formats": ["claude-jsonl"], "usage": { "cache_tokens": "reported" } },
                { "id": "opencode", "status": "unsupported", "reason": "adapter pending", "formats": ["opencode-sqlite"], "usage": { "cache_tokens": "unsupported" } },
            ],
            "event_types": ["turn", "user_message", "assistant_message", "tool_call", "tool_result", "system"],
        })
    }

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn argv_builders_match_pinned_cli() {
        assert_eq!(sessions_args(false), Vec::<String>::new());
        assert_eq!(sessions_args(true), v(&["--offline"]));

        let mut o = ReadOptions { session_id: Some("claude:sess-1".to_string()), ..Default::default() };
        assert_eq!(history_args(&o), v(&["--session-id", "claude:sess-1"]));

        o.limit = Some(50);
        o.cursor = Some("18342".to_string());
        o.offline = true;
        assert_eq!(
            history_args(&o),
            v(&["--session-id", "claude:sess-1", "--limit", "50", "--cursor", "18342", "--offline"])
        );

        let o = ReadOptions { pane_id: Some("w1:p1".to_string()), limit: Some(0), ..Default::default() };
        assert_eq!(history_args(&o), v(&["--pane", "w1:p1"]));

        let o = ReadOptions { cursor: Some(String::new()), ..Default::default() };
        assert_eq!(history_args(&o), Vec::<String>::new());

        assert_eq!(search_args("fix the bug", &ReadOptions::default()), v(&["fix the bug"]));
        let o = ReadOptions { session_id: Some("claude:sess-1".to_string()), provider: Some("codex".to_string()), event_type: Some("assistant_message".to_string()), limit: Some(25), cursor: Some("eyJ2IjoxfQ".to_string()), offline: true, ..Default::default() };
        assert_eq!(
            search_args("fix the bug", &o),
            v(&["fix the bug", "--session-id", "claude:sess-1", "--provider", "codex", "--type", "assistant_message", "--limit", "25", "--cursor", "eyJ2IjoxfQ", "--offline"])
        );

        let o = ReadOptions { pane_id: Some("w1:p1".to_string()), ..Default::default() };
        assert_eq!(search_args("q", &o), v(&["q", "--pane", "w1:p1"]));

        assert_eq!(show_args("tool-1", &ReadOptions::default()), v(&["tool-1"]));
        let o = ReadOptions { session_id: Some("claude:sess-1".to_string()), pane_id: Some("w1:p1".to_string()), provider: Some("codex".to_string()), offline: true, ..Default::default() };
        assert_eq!(
            show_args("turn:3", &o),
            v(&["turn:3", "--session-id", "claude:sess-1", "--pane", "w1:p1", "--provider", "codex", "--offline"])
        );
        let o = ReadOptions { session_id: Some(String::new()), ..Default::default() };
        assert_eq!(show_args("u-1", &o), v(&["u-1"]));
    }

    #[test]
    fn constants_match_pinned_contract() {
        assert_eq!(CONVERSATIONS_PLUGIN_ID, "rebuildup.conversations");
        assert_eq!(CONVERSATIONS_CONTRACT_PREFIX, "herdr-plugins.conversations/");
    }

    #[test]
    fn sessions_parse_verbatim_and_skip_malformed() {
        let doc = json!({
            "contract": CONTRACT, "ok": true,
            "sessions": [session(), stale_session()], "count": 2,
        });
        let sessions = sessions_from_doc(&doc).unwrap();
        assert_eq!(sessions.len(), 2);
        let first = &sessions[0];
        assert_eq!(first.key, "claude:sess-1");
        assert_eq!(first.provider, "claude");
        assert_eq!(first.session_id, "sess-1");
        assert_eq!(first.status, "ok");
        assert!(!first.stale);
        assert_eq!(first.transcript_present, Some(true));
        // sessions[] entries carry no events_present — stays null.
        assert_eq!(first.events_present, None);
        assert_eq!(
            first.identity.as_ref().unwrap().agent_session.as_ref().unwrap().value.as_deref(),
            Some("sess-1")
        );
        assert_eq!(
            first.live.as_ref().unwrap().agent_session_value.as_deref(),
            Some("sess-1")
        );
        let second = &sessions[1];
        assert!(second.stale);
        assert_eq!(second.stale_reason.as_deref(), Some("agent_session_changed"));
        assert_eq!(second.transcript_present, Some(false));

        assert!(sessions_from_doc(&json!({"contract": "herdr-plugins.inbox/v1", "sessions": []})).is_none());
        assert!(sessions_from_doc(&json!({"contract": CONTRACT})).is_none());
        assert!(sessions_from_doc(&json!({"contract": CONTRACT, "sessions": "nope"})).is_none());
        assert!(sessions_from_doc(&json!({})).is_none());
        // Explicit null contract rejects like a foreign one (TS `undefined` only).
        assert!(sessions_from_doc(&json!({"contract": null, "sessions": []})).is_none());

        let doc = json!({
            "contract": CONTRACT,
            "sessions": [
                session(),
                { "provider": "claude" },
                "junk",
                { "contract": "other/v9", "key": "evil:x", "provider": "p", "session_id": "s" },
            ],
        });
        let sessions = sessions_from_doc(&doc).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].key, "claude:sess-1");
    }

    #[test]
    fn single_session_parser_rejects_missing_identity_and_foreign_tags() {
        assert_eq!(session_from_doc(&session()).unwrap().key, "claude:sess-1");
        let mut s = session();
        s["key"] = json!("");
        assert!(session_from_doc(&s).is_none());
        let mut s = session();
        s["session_id"] = Value::Null;
        assert!(session_from_doc(&s).is_none());
        assert!(session_from_doc(&Value::Null).is_none());
    }

    #[test]
    fn event_parser_keeps_payload_fields_and_usage_verbatim() {
        let e = event_from_doc(&event()).unwrap();
        assert_eq!(e.event_id.as_deref(), Some("u-1"));
        assert_eq!(e.event_type, "user_message");
        assert_eq!(e.text.as_deref(), Some("fix the bug"));
        assert_eq!(e.turn_index, Some(1.0));
        let tool = event_from_doc(&tool_event()).unwrap();
        assert_eq!(tool.tool_use_id.as_deref(), Some("tool-1"));
        assert_eq!(tool.tool_name.as_deref(), Some("Bash"));
        assert!(tool.sidechain);
        let usage = tool.usage.as_ref().unwrap();
        assert_eq!(usage.cache_read_input_tokens, Some(3.0));
        assert_eq!(usage.thinking_tokens, Some(1.0));
        assert_eq!(tool.cost_usd, Some(0.001));
        // Absent usage stays null — never zero-fabricated.
        assert!(event_from_doc(&event()).unwrap().usage.is_none());
        assert!(event_from_doc(&json!({"type": ""})).is_none());
        assert!(event_from_doc(&json!("junk")).is_none());
    }

    #[test]
    fn history_parses_session_events_and_opaque_cursor() {
        let mut sess = session();
        sess["events_present"] = json!(true);
        let doc = json!({
            "contract": CONTRACT,
            "command": "history",
            "session": sess,
            "selector_note": null,
            "events": [event(), tool_event(), { "junk": true }],
            "page": {
                "limit": 200, "offset": 0, "returned": 2,
                "next_cursor": "18342", "has_more": true,
                "malformed_lines": 1, "duplicates_skipped": 0,
                "events_present": true, "events_size": 18342,
            },
            "generated_at": "2026-01-01T00:02:00.000Z",
        });
        let page = history_from_doc(&doc).unwrap();
        assert_eq!(page.session.as_ref().unwrap().key, "claude:sess-1");
        assert_eq!(page.session.as_ref().unwrap().events_present, Some(true));
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.next_cursor.as_deref(), Some("18342"));
        assert!(page.has_more);
        assert_eq!(page.malformed_lines, 1.0);
        assert_eq!(page.events_size, Some(18342.0));
        assert!(history_from_doc(&json!({"contract": "other/v1", "events": []})).is_none());
        assert!(history_from_doc(&json!({"contract": CONTRACT})).is_none());
        assert!(history_from_doc(&json!({"contract": CONTRACT, "events": "x"})).is_none());
    }

    #[test]
    fn search_parses_results_filters_paging_and_coverage() {
        let mut sess = session();
        sess["events_present"] = json!(false);
        let doc = json!({
            "contract": CONTRACT,
            "command": "search",
            "query": "fix the bug",
            "filters": { "pane_id": null, "session_id": null, "provider": null, "type": null },
            "selector_note": "ambiguous_session_id",
            "results": [{
                "session_key": "claude:sess-1",
                "event_id": "u-1",
                "type": "user_message",
                "timestamp": "2026-01-01T00:00:00.000Z",
                "turn_index": 1,
                "matched_fields": ["text"],
                "event": event(),
            }, { "junk": true }],
            "page": {
                "limit": 50, "returned": 1,
                "next_cursor": "eyJ2IjoxLCJvIjp7fX0", "has_more": true,
                "malformed_lines": 0, "duplicates_skipped": 0,
                "restarted_sessions": ["opencode:ses_1"],
            },
            "sessions": [sess],
            "generated_at": "2026-01-01T00:03:00.000Z",
        });
        let page = search_from_doc(&doc).unwrap();
        assert_eq!(page.query.as_deref(), Some("fix the bug"));
        assert_eq!(page.selector_note.as_deref(), Some("ambiguous_session_id"));
        assert_eq!(page.results.len(), 1);
        assert_eq!(page.results[0].matched_fields, v(&["text"]));
        assert_eq!(page.results[0].event.as_ref().unwrap().event_type, "user_message");
        assert_eq!(page.next_cursor.as_deref(), Some("eyJ2IjoxLCJvIjp7fX0"));
        assert_eq!(page.restarted_sessions, v(&["opencode:ses_1"]));
        assert_eq!(page.sessions[0].events_present, Some(false));
        assert!(search_from_doc(&json!({"contract": CONTRACT, "results": []})).is_none());
        assert!(search_from_doc(&json!({"contract": "x/v9", "results": [], "sessions": []})).is_none());
    }

    #[test]
    fn show_parses_ref_resolution_matches_and_coverage() {
        let mut sess = session();
        sess["events_present"] = json!(true);
        let doc = json!({
            "contract": CONTRACT,
            "command": "show",
            "ref": "tool-1",
            "resolved": { "kind": "tool_use_id" },
            "selector_note": null,
            "results": [
                { "session_key": "claude:sess-1", "matched_fields": ["tool_use_id"], "event": tool_event() },
                { "session_key": "claude:sess-1", "matched_fields": ["tool_use_id"], "event": { "junk": true } },
                { "junk": true },
            ],
            "matched": 2,
            "truncated": false,
            "sessions": [sess],
            "generated_at": "2026-01-01T00:05:00.000Z",
        });
        let page = show_from_doc(&doc).unwrap();
        assert_eq!(page.reference.as_deref(), Some("tool-1"));
        assert_eq!(page.resolved_kind.as_deref(), Some("tool_use_id"));
        assert_eq!(page.matched, Some(2.0));
        assert!(!page.truncated);
        assert_eq!(page.results.len(), 2);
        assert_eq!(page.results[0].matched_fields, v(&["tool_use_id"]));
        assert_eq!(page.results[0].event.as_ref().unwrap().tool_name.as_deref(), Some("Bash"));
        // Malformed event payloads keep the row but null the event.
        assert!(page.results[1].event.is_none());
        assert_eq!(page.sessions[0].events_present, Some(true));
        assert!(show_from_doc(&json!({"contract": "other/v1", "results": [], "sessions": []})).is_none());
        assert!(show_from_doc(&json!({"contract": CONTRACT, "results": []})).is_none());
        assert!(show_from_doc(&json!({"contract": CONTRACT, "results": [], "sessions": []})).is_some());
    }

    #[test]
    fn index_summary_parses_indexed_skipped_verbatim() {
        let doc = json!({
            "contract": CONTRACT,
            "command": "index",
            "indexed": [{
                "key": "claude:sess-1", "provider": "claude", "session_id": "sess-1",
                "transcript_path": "/x/sess-1.jsonl", "events_appended": 6,
                "total_events": 6, "reindexed": false, "malformed_lines": 0,
            }],
            "skipped": [{
                "pane_id": "w1:p2", "provider": "claude", "session_id": "sess-9",
                "reason": "transcript_missing", "cwd": "/repo",
            }],
            "sessions_indexed": 1,
            "events_appended": 6,
            "generated_at": "2026-01-01T00:04:00.000Z",
        });
        let summary = index_from_doc(&doc).unwrap();
        assert_eq!(summary.sessions_indexed, 1.0);
        assert_eq!(summary.events_appended, 6.0);
        assert_eq!(summary.indexed[0].key, "claude:sess-1");
        assert_eq!(summary.skipped[0].reason, "transcript_missing");
        assert!(index_from_doc(&json!({"contract": "other/v1", "indexed": [], "skipped": [], "sessions_indexed": 0, "events_appended": 0})).is_none());
        assert!(index_from_doc(&json!({"contract": CONTRACT, "indexed": [], "skipped": []})).is_none());
    }

    #[test]
    fn capability_parses_v1_document() {
        let cap = capability_from_doc(&capability_doc()).unwrap();
        assert_eq!(cap.contract, CONTRACT);
        assert_eq!(cap.version, "0.9.0");
        assert!(!cap.read_only);
        assert!(cap.commands.contains("sessions"));
        assert!(cap.commands.contains("history"));
        assert!(cap.commands.contains("search"));
        assert!(cap.mutation_commands.contains("index"));
        assert!(cap.mutation_commands.contains("refresh"));
        assert_eq!(cap.providers.len(), 2);
        assert_eq!(cap.providers[0].status, "supported");
        assert_eq!(cap.providers[0].cache_tokens.as_deref(), Some("reported"));
        assert_eq!(cap.providers[1].status, "unsupported");
        assert_eq!(cap.providers[1].cache_tokens.as_deref(), Some("unsupported"));
        assert!(cap.event_types.contains(&"tool_call".to_string()));

        let lookup = Some(Some(&cap));
        assert_eq!(supports(lookup, "sessions"), Some(true));
        assert_eq!(supports(lookup, "show"), Some(true));
        assert_eq!(supports(lookup, "nope"), Some(false));

        assert!(capability_from_doc(&json!({"contract": "herdr-plugins.inbox/v1"})).is_none());
        let no_commands = capability_from_doc(&json!({"contract": CONTRACT, "commands": "sessions"})).unwrap();
        assert!(no_commands.commands.is_empty());
        assert_eq!(supports(Some(Some(&no_commands)), "sessions"), Some(false));
    }

    #[test]
    fn mutation_gating_uses_allowlist_and_advertised_sets() {
        let cap = capability_from_doc(&capability_doc()).unwrap();
        let lookup = Some(Some(&cap));
        for command in CONVERSATIONS_MUTATION_COMMANDS {
            assert_eq!(supports_mutation(lookup, command), Some(true), "{command}");
        }
        for command in ["sessions", "history", "search", "show", "usage", "capability"] {
            assert_eq!(supports_mutation(lookup, command), Some(false), "{command}");
        }
        // mutation_commands present but command missing from flat commands.
        let partial = capability_from_doc(&json!({
            "contract": CONTRACT,
            "mutation_commands": ["index", "refresh"],
            "commands": ["capability", "sessions", "history", "search", "index"],
        }))
        .unwrap();
        assert_eq!(supports_mutation(Some(Some(&partial)), "index"), Some(true));
        assert_eq!(supports_mutation(Some(Some(&partial)), "refresh"), Some(false));
        // mutation_commands absent (older build) → never offered.
        let no_mutation = capability_from_doc(&json!({
            "contract": CONTRACT,
            "commands": ["capability", "sessions", "history", "search", "index", "refresh"],
        }))
        .unwrap();
        assert_eq!(supports_mutation(Some(Some(&no_mutation)), "index"), Some(false));
        assert_eq!(supports_mutation(Some(Some(&no_mutation)), "refresh"), Some(false));
        // Probe states mirror supports: probing → None, boundary failure → false.
        assert_eq!(supports_mutation(None, "index"), None);
        assert_eq!(supports_mutation(Some(None), "index"), Some(false));
    }

    #[test]
    fn capability_ok_requires_prefix_and_required_commands() {
        assert!(capability_ok(&capability_doc()).is_some());
        assert!(capability_ok(&json!({"contract": "herdr-plugins.inbox/v1", "commands": []})).is_none());
        let (contract, version) = capability_ok(&capability_doc()).unwrap();
        assert_eq!(contract, CONTRACT);
        assert_eq!(version, "0.9.0");
        // Missing a required command rejects.
        let mut doc = capability_doc();
        doc["commands"] = json!(["capability", "sessions", "history"]);
        assert!(capability_ok(&doc).is_none());
    }

    #[test]
    fn show_ref_resolves_stable_references() {
        let tool = event_from_doc(&tool_event()).unwrap();
        assert_eq!(show_ref(&tool).as_deref(), Some("tool:tool-1"));

        let mut turn_ev = event();
        turn_ev["event_id"] = json!("t-1");
        turn_ev["type"] = json!("turn");
        turn_ev["text"] = Value::Null;
        turn_ev["turn_index"] = json!(2);
        let turn = event_from_doc(&turn_ev).unwrap();
        assert_eq!(show_ref(&turn).as_deref(), Some("turn:2"));

        let base = event_from_doc(&event()).unwrap();
        assert_eq!(show_ref(&base).as_deref(), Some("u-1"));

        let bare = event_from_doc(&json!({"type": "system", "subtype": "compact_boundary"})).unwrap();
        assert!(show_ref(&bare).is_none());
    }

    #[test]
    fn classify_maps_boundary_codes_and_keeps_plugin_errors() {
        for (code, reason) in [
            ("plugin_not_installed", ConversationsUnavailableReason::NotInstalled),
            ("plugin_disabled", ConversationsUnavailableReason::Disabled),
            ("plugin_incompatible", ConversationsUnavailableReason::Incompatible),
            ("plugin_unsupported_command", ConversationsUnavailableReason::Incompatible),
            ("plugin_bad_output", ConversationsUnavailableReason::Incompatible),
            ("plugin_host_unreachable", ConversationsUnavailableReason::Unreachable),
            ("connect_failed", ConversationsUnavailableReason::Unreachable),
            ("unreachable", ConversationsUnavailableReason::Unreachable),
            ("machine_unavailable", ConversationsUnavailableReason::Unreachable),
            ("session_unreachable", ConversationsUnavailableReason::Unreachable),
            ("plugin_timeout", ConversationsUnavailableReason::Unreachable),
            ("plugin_exec_failed", ConversationsUnavailableReason::Unreachable),
            ("session_not_found", ConversationsUnavailableReason::Error),
            ("cursor_invalid", ConversationsUnavailableReason::Error),
            ("read_failed", ConversationsUnavailableReason::Error),
        ] {
            assert_eq!(
                classify_conversations_error(code, "boom").reason,
                reason,
                "{code}"
            );
        }
        assert_eq!(
            classify_conversations_error("plugin_not_installed", "no such plugin").detail,
            "no such plugin"
        );
    }

    #[test]
    fn error_hint_surfaces_plugin_hint_verbatim() {
        let fields = json!({"hint": "run `index` to build the transcript index, or check the selector"});
        assert_eq!(
            conversations_error_hint(Some(&fields)).as_deref(),
            Some("run `index` to build the transcript index, or check the selector")
        );
        assert!(conversations_error_hint(None).is_none());
        assert!(conversations_error_hint(Some(&json!({"other": 1}))).is_none());
    }

    #[test]
    fn store_dedups_refresh_and_keeps_last_good_sessions() {
        let mut store = ConversationsStore::new();
        assert!(store.begin_refresh("m1", 1_000));
        // Inflight dedup — second begin is refused.
        assert!(!store.begin_refresh("m1", 1_001));
        assert!(store.is_refreshing("m1"));

        // Success path.
        let sessions = sessions_from_doc(&json!({
            "contract": CONTRACT, "sessions": [session()],
        }))
        .unwrap();
        store.apply_ready("m1", CONTRACT.to_string(), "0.9.0".to_string(), sessions);
        store.end_refresh("m1");
        assert!(store.ready("m1"));
        assert_eq!(store.state("m1").unwrap().sessions.len(), 1);

        // Failure after ready keeps the session rows.
        store.apply_unavailable(
            "m1",
            ConversationsUnavailableReason::Unreachable,
            Some("boom".to_string()),
        );
        let state = store.state("m1").unwrap();
        assert_eq!(state.sessions.len(), 1);
        assert!(matches!(
            state.status,
            Some(ConversationsMachineStatus::Unavailable {
                reason: ConversationsUnavailableReason::Unreachable,
                ..
            })
        ));

        // A machine that was never ready loses rows on failure.
        store.apply_unavailable("m2", ConversationsUnavailableReason::NotInstalled, None);
        assert!(store.state("m2").unwrap().sessions.is_empty());

        // Debounce: refresh_due respects SNAPSHOT_REFRESH_MIN_MS.
        assert!(!store.refresh_due("m1", 1_000 + SNAPSHOT_REFRESH_MIN_MS - 1));
        assert!(store.refresh_due("m1", 1_000 + SNAPSHOT_REFRESH_MIN_MS));
        assert!(store.refresh_due("m3", 100_000));

        // Capability cache TTLs.
        let cap = capability_from_doc(&capability_doc()).unwrap();
        store.cache_capability("m1", Some(cap), 10_000);
        assert!(store.cached_capability("m1", 10_000 + CAPABILITY_TTL_MS - 1).is_some());
        assert!(store.cached_capability("m1", 10_000 + CAPABILITY_TTL_MS).is_none());
        store.cache_capability("m1", None, 20_000);
        assert!(matches!(
            store.cached_capability("m1", 20_000),
            Some(None)
        ));
        assert!(store.cached_capability("m1", 20_000 + CAPABILITY_ERROR_TTL_MS).is_none());

        // Capability probe inflight dedup.
        assert!(store.begin_capability_probe("m1"));
        assert!(!store.begin_capability_probe("m1"));
        store.end_capability_probe("m1");
        assert!(store.begin_capability_probe("m1"));

        // Machine removal clears everything.
        store.remove_machine("m1");
        assert!(store.state("m1").is_none());
        assert!(store.cached_capability("m1", 0).is_none());
        assert!(!store.is_refreshing("m1"));
    }
}
