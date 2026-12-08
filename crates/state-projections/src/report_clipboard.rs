//! Structured copy candidates (issue #429, ported for #667) — the Rust
//! counterpart of `src/lib/clipboard/report.ts` plus the minimal slice of
//! `src/shell/plugins/agent/conversations.ts` the copy dialog consumes (`history`
//! paging docs).
//!
//! A "candidate" is one labeled, previewable text range the user can
//! copy with a single explicit action. Every candidate carries its
//! provenance (`source`), whether its boundaries are authoritative
//! (`estimate == false`) or inferred from display text (`estimate ==
//! true`), and verbatim honesty notes. Nothing here writes the
//! clipboard or performs I/O; the dialog owns both.
//!
//! Noise policy: `text_of`/`agent.read --strip_ansi` already yield
//! plain text with per-row trailing blanks dropped and soft wraps
//! joined, so this module only removes *frame rows* — lines made
//! solely of terminal box-drawing characters and whitespace (TUI
//! borders). `strip_display_noise` is the only transform and it is
//! opt-in per copy ("clean" vs "raw").
//!
//! Regex note: the TS patterns are JS `RegExp`; the Rust port uses the
//! `regex` crate. Syntaxes overlap for the documented use (anchors,
//! literals, classes); JS-only constructs (lookaround, backreferences)
//! fail to compile here exactly like an invalid JS pattern fails
//! `new RegExp` — both surface as `invalid`, never a panic.

use regex::Regex;
use serde_json::Value;

/* ------------------------------ model --------------------------------- */

/// `ReportCandidateSource`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateSource {
    Transcript,
    Scrollback,
    AgentRead,
}

impl CandidateSource {
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateSource::Transcript => "transcript",
            CandidateSource::Scrollback => "scrollback",
            CandidateSource::AgentRead => "agent.read",
        }
    }
}

/// `ReportCandidate` — `id` is stable within one dialog session.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportCandidate {
    pub id: String,
    pub label: String,
    pub source: CandidateSource,
    /// true when boundaries are inferred (scrollback/pattern/agent.read
    /// display text) rather than authoritative transcript structure.
    pub estimate: bool,
    /// honesty notes rendered verbatim next to the candidate.
    pub notes: Vec<String>,
    /// the exact text a copy would place on the clipboard (pre-clean).
    pub text: String,
}

/// Minimal `TranscriptEventLike` — the fields `buildTranscriptCandidates`
/// reads, parsed from the conversations plugin `history` document.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptEvent {
    pub event_type: String,
    pub text: Option<String>,
    pub text_truncated: bool,
    pub sidechain: bool,
    pub timestamp: Option<String>,
}

/// Minimal `TranscriptSessionLike` — identity/staleness verdicts are
/// the plugin's read-time facts passed through verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptSession {
    pub provider: String,
    pub session_id: String,
    pub status: String,
    pub error: Option<String>,
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub transcript_present: Option<bool>,
    pub events_present: Option<bool>,
    /// `live.pane_id` — live binding observed at read time.
    pub live_pane_id: Option<String>,
    /// `identity.pane_id` — binding captured at index time.
    pub identity_pane_id: Option<String>,
    /// Record key `<provider>:<session-id>` — for withheld notes.
    pub key: String,
}

impl TranscriptSession {
    /// `readTranscript`'s binding check: the indexed session must be
    /// bound to *this* pane (live binding first, index-time identity
    /// as fallback) before any candidate is offered.
    pub fn bound_to_pane(&self, pane_id: &str) -> bool {
        self.live_pane_id.as_deref() == Some(pane_id)
            || self.identity_pane_id.as_deref() == Some(pane_id)
    }
}

/* ---------------- conversations `history` doc (minimal port) --------- */

pub const CONVERSATIONS_PLUGIN_ID: &str = "rebuildup.conversations";
pub const CONVERSATIONS_CONTRACT_PREFIX: &str = "herdr-plugins.conversations/";
/// `TRANSCRIPT_PAGE_LIMIT` — newest page size for the bounded read.
pub const TRANSCRIPT_PAGE_LIMIT: u32 = 200;
/// `TRANSCRIPT_MAX_PAGES` — one open can never scan forever.
pub const TRANSCRIPT_MAX_PAGES: u32 = 8;

fn is_record(v: &Value) -> bool {
    v.is_object()
}

fn s(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}

fn b(v: Option<&Value>) -> Option<bool> {
    v.and_then(Value::as_bool)
}

fn contract_allowed(doc: &Value) -> bool {
    match doc.get("contract") {
        None | Some(Value::Null) => true,
        Some(Value::String(c)) => c.starts_with(CONVERSATIONS_CONTRACT_PREFIX),
        _ => false,
    }
}

/// `conversationsHistoryArgs` — `history --pane PANE [--limit N]
/// [--cursor CUR]`. Exactly one selector; the copy dialog always uses
/// `--pane`.
pub fn history_args(pane_id: &str, limit: u32, cursor: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "--pane".to_string(),
        pane_id.to_string(),
        "--limit".to_string(),
        limit.to_string(),
    ];
    if let Some(c) = cursor.filter(|c| !c.is_empty()) {
        args.push("--cursor".to_string());
        args.push(c.to_string());
    }
    args
}

/// One parsed `history` page — only the fields the copy dialog reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HistoryPage {
    pub session: Option<TranscriptSession>,
    pub events: Vec<TranscriptEvent>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

fn session_from_doc(raw: &Value) -> Option<TranscriptSession> {
    if !is_record(raw) {
        return None;
    }
    // Foreign record contracts reject (TS `conversationsSessionFromDoc`).
    if let Some(Value::String(c)) = raw.get("contract") {
        if !c.starts_with(CONVERSATIONS_CONTRACT_PREFIX) {
            return None;
        }
    }
    let key = s(raw.get("key")).filter(|k| !k.is_empty())?;
    let provider = s(raw.get("provider")).filter(|p| !p.is_empty())?;
    let session_id = s(raw.get("session_id"))?;
    let pane_of = |obj: &str, field: &str| -> Option<String> {
        raw.get(obj)
            .filter(|v| v.is_object())
            .and_then(|v| s(v.get(field)))
    };
    Some(TranscriptSession {
        provider,
        session_id,
        status: s(raw.get("status")).unwrap_or_else(|| "unknown".to_string()),
        error: s(raw.get("error")),
        stale: raw.get("stale").and_then(Value::as_bool) == Some(true),
        stale_reason: s(raw.get("stale_reason")),
        transcript_present: b(raw.get("transcript_present")),
        events_present: b(raw.get("events_present")),
        live_pane_id: pane_of("live", "pane_id"),
        identity_pane_id: pane_of("identity", "pane_id"),
        key,
    })
}

fn event_from_doc(raw: &Value) -> Option<TranscriptEvent> {
    if !is_record(raw) {
        return None;
    }
    if let Some(Value::String(c)) = raw.get("contract") {
        if !c.starts_with(CONVERSATIONS_CONTRACT_PREFIX) {
            return None;
        }
    }
    let event_type = s(raw.get("type")).filter(|t| !t.is_empty())?;
    Some(TranscriptEvent {
        event_type,
        text: s(raw.get("text")),
        text_truncated: raw.get("text_truncated").and_then(Value::as_bool) == Some(true),
        sidechain: raw.get("sidechain").and_then(Value::as_bool) == Some(true),
        timestamp: s(raw.get("timestamp")),
    })
}

/// `conversationsHistoryFromDoc` — `{contract, session, events, page}`.
/// Returns `None` on a foreign contract or missing `events` array —
/// the caller surfaces "unrecognized history document" like the TS
/// `badOutput("history")`.
pub fn history_page_from_doc(doc: &Value) -> Option<HistoryPage> {
    if !contract_allowed(doc) {
        return None;
    }
    let events_raw = doc.get("events")?.as_array()?;
    let mut events = Vec::with_capacity(events_raw.len());
    for raw in events_raw {
        if let Some(e) = event_from_doc(raw) {
            events.push(e);
        }
    }
    let page = doc.get("page").filter(|p| p.is_object());
    Some(HistoryPage {
        session: doc.get("session").and_then(session_from_doc),
        events,
        next_cursor: page.and_then(|p| s(p.get("next_cursor"))).filter(|c| !c.is_empty()),
        has_more: page.and_then(|p| p.get("has_more")).and_then(Value::as_bool) == Some(true),
    })
}

/* --------------------------- noise stripping -------------------------- */

/// `isFrameRow` — a row is "frame" only when it contains at least one
/// box-drawing/block glyph AND nothing else but whitespace. Text-bearing
/// status bars and Markdown tables never match.
pub fn is_frame_row(line: &str) -> bool {
    let glyph = |c: char| {
        ('\u{2500}'..='\u{259F}').contains(&c)
            || ('\u{25A0}'..='\u{25FF}').contains(&c)
            || ('\u{2B00}'..='\u{2BFF}').contains(&c)
    };
    // FRAME_GLYPH: U+2500–U+259F, U+25A0–U+25FF, U+2B00–U+2BFF.
    if !line.chars().any(glyph) {
        return false;
    }
    // FRAME_ROW: `[ \t\u00a0<glyph ranges>]*` — space, tab, NBSP or a
    // frame glyph; nothing else.
    line.chars()
        .all(|c| c == ' ' || c == '\t' || c == '\u{a0}' || glyph(c))
}

/// `stripDisplayNoise` — drop TUI frame rows and leading/trailing blank
/// rows. Internal blank lines and every other byte are preserved
/// verbatim; this is the ONLY transform between candidate text and
/// clipboard.
pub fn strip_display_noise(text: &str) -> String {
    let kept: Vec<&str> = text.lines().filter(|l| !is_frame_row(l)).collect();
    let blank = |l: &&str| l.trim().is_empty();
    let mut start = 0usize;
    let mut end = kept.len();
    while start < end && blank(&kept[start]) {
        start += 1;
    }
    while end > start && blank(&kept[end - 1]) {
        end -= 1;
    }
    kept[start..end].join("\n")
}

/* --------------------------- pattern ranges --------------------------- */

pub const PATTERN_SOURCE_MAX: usize = 200;
/// Bounds for pattern matching: input size and candidate count.
pub const PATTERN_TEXT_MAX_CHARS: usize = 2_000_000;
pub const PATTERN_MAX_LINES: usize = 60_000;

/// `compileCopyPattern` — `None` when empty, over-long or invalid.
pub fn compile_copy_pattern(source: &str) -> Option<Regex> {
    let trimmed = source.trim();
    if trimmed.is_empty() || trimmed.chars().count() > PATTERN_SOURCE_MAX {
        return None;
    }
    Regex::new(trimmed).ok()
}

/// `DelimitedRange`.
#[derive(Debug, Clone, PartialEq)]
pub struct DelimitedRange {
    pub text: String,
    /// 0-based line index of the first matched line.
    pub start_line: usize,
    /// 0-based line index of the last matched line (inclusive).
    pub end_line: usize,
}

/// `findDelimitedRange` — the latest complete start→end range: scan
/// start matches from the end backwards and take the first end match
/// after each. `None` when the input exceeds the bound or no complete
/// range exists — an incomplete range is never guessed.
pub fn find_delimited_range(
    text: &str,
    start: &Regex,
    end: &Regex,
) -> Option<DelimitedRange> {
    // TS bounds on UTF-16 length; chars is the honest Rust analogue.
    if text.chars().count() > PATTERN_TEXT_MAX_CHARS {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() > PATTERN_MAX_LINES {
        return None;
    }
    let end_hits: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| end.is_match(l).then_some(i))
        .collect();
    for s in (0..lines.len()).rev() {
        if !start.is_match(lines[s]) {
            continue;
        }
        if let Some(&e) = end_hits.iter().find(|&&idx| idx > s) {
            return Some(DelimitedRange {
                text: lines[s..=e].join("\n"),
                start_line: s,
                end_line: e,
            });
        }
    }
    None
}

/* ------------------------- transcript candidates ---------------------- */

const RECENT_ASSISTANT_COUNT: usize = 3;

/// `assistantTexts` — non-sidechain `assistant_message` events with
/// non-empty text, in index order.
fn assistant_texts(events: &[TranscriptEvent]) -> Vec<(usize, &TranscriptEvent)> {
    events
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            e.event_type == "assistant_message"
                && !e.sidechain
                && e.text.as_deref().is_some_and(|t| !t.trim().is_empty())
        })
        .collect()
}

/// `TranscriptCandidateResult`.
#[derive(Debug, Clone, PartialEq)]
pub enum TranscriptCandidateResult {
    Unavailable { reason: String },
    Ok { candidates: Vec<ReportCandidate> },
}

/// `buildTranscriptCandidates` — identity/staleness verdicts are the
/// plugin's read-time facts passed through verbatim: a stale session
/// still yields candidates but every one is `estimate` with the stale
/// reason, and a missing/errored transcript yields `unavailable`.
/// "Latest assistant message" is NOT labelled "final report" — the
/// plugin cannot prove a turn completed, so candidates that are also
/// the newest indexed event carry an explicit in-progress note.
pub fn build_transcript_candidates(
    events: &[TranscriptEvent],
    session: Option<&TranscriptSession>,
) -> TranscriptCandidateResult {
    let Some(session) = session else {
        return TranscriptCandidateResult::Unavailable {
            reason: "no indexed transcript session for this pane".to_string(),
        };
    };
    if session.transcript_present == Some(false) || session.events_present == Some(false) {
        return TranscriptCandidateResult::Unavailable {
            reason: if session.status != "ok" {
                format!(
                    "transcript unavailable (status: {}{})",
                    session.status,
                    session.error.clone().unwrap_or_default()
                )
            } else {
                "transcript/event log missing on the provider side".to_string()
            },
        };
    }
    let usable = assistant_texts(events);
    if usable.is_empty() {
        return TranscriptCandidateResult::Unavailable {
            reason: "no assistant messages in the indexed events".to_string(),
        };
    }

    let base_notes = {
        let mut notes = vec![format!("{}:{}", session.provider, session.session_id)];
        if session.stale {
            notes.push(format!(
                "stale{} — pane/agent generation may have changed",
                session
                    .stale_reason
                    .as_deref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ));
        }
        notes
    };
    let newest_index = usable.last().unwrap().0;
    let in_progress: &[&str] = if newest_index == events.len().saturating_sub(1) {
        &["newest indexed event — the turn may still be in progress"]
    } else {
        &[]
    };

    let mut candidates = Vec::new();
    let latest = usable.last().unwrap().1;
    let mut notes = base_notes.clone();
    if latest.text_truncated {
        notes.push("event text truncated by the plugin".to_string());
    }
    if let Some(ts) = &latest.timestamp {
        notes.push(ts.clone());
    }
    notes.extend(in_progress.iter().map(|s| s.to_string()));
    candidates.push(ReportCandidate {
        id: "transcript-latest".to_string(),
        label: "Latest assistant message".to_string(),
        source: CandidateSource::Transcript,
        estimate: session.stale,
        notes,
        text: latest.text.clone().unwrap_or_default(),
    });

    if usable.len() > 1 {
        let recent: Vec<&TranscriptEvent> = usable
            .iter()
            .rev()
            .take(RECENT_ASSISTANT_COUNT)
            .map(|(_, e)| *e)
            .collect();
        let recent: Vec<&TranscriptEvent> = recent.into_iter().rev().collect();
        let any_truncated = recent.iter().any(|e| e.text_truncated);
        let mut notes = base_notes.clone();
        if any_truncated {
            notes.push("some event text truncated by the plugin".to_string());
        }
        notes.push(format!(
            "{} … {}",
            recent.first().and_then(|e| e.timestamp.as_deref()).unwrap_or("?"),
            recent.last().and_then(|e| e.timestamp.as_deref()).unwrap_or("?")
        ));
        candidates.push(ReportCandidate {
            id: "transcript-recent".to_string(),
            label: format!("Last {} assistant messages", recent.len()),
            source: CandidateSource::Transcript,
            estimate: session.stale,
            notes,
            text: recent
                .iter()
                .map(|e| e.text.clone().unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n\n"),
        });
    }
    TranscriptCandidateResult::Ok { candidates }
}

/* ------------------------- scrollback candidates ---------------------- */

/// `ScrollbackCandidateInput` — `all` is `text_of` over the whole kept
/// history; `viewport` over the displayed rows; `None` when unreadable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScrollbackInput {
    pub all: Option<String>,
    pub viewport: Option<String>,
    /// why a source is null (rendered verbatim as a note).
    pub unavailable_note: Option<String>,
}

/// `PatternStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternStatus {
    Off,
    Matched,
    NoMatch,
    Invalid,
}

impl PatternStatus {
    /// `PATTERN_STATUS_TEXT` — `None` renders nothing.
    pub fn text(self) -> Option<&'static str> {
        match self {
            PatternStatus::Off => None,
            PatternStatus::Matched => Some("custom range matched"),
            PatternStatus::NoMatch => {
                Some("custom range: patterns did not match the scrollback")
            }
            PatternStatus::Invalid => {
                Some("custom range: a pattern is empty on one side or does not compile")
            }
        }
    }
}

/// `ScrollbackCandidateResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollbackCandidateResult {
    pub candidates: Vec<ReportCandidate>,
    pub pattern_status: PatternStatus,
}

fn line_count(text: &str) -> usize {
    // TS counts '\n' + 1 even for "" (lineCount("") === 1); Rust `lines`
    // yields 0 for "" — keep the TS semantic via explicit count.
    text.chars().filter(|&c| c == '\n').count() + 1
}

/// `buildScrollbackCandidates` — candidates from the pane's own
/// terminal engine scrollback — display text, so every one is an
/// `estimate`. The custom start/end pattern range is computed on the
/// full kept history (viewport only as fallback) and reports
/// `no-match`/`invalid` honestly instead of silently offering nothing.
pub fn build_scrollback_candidates(
    input: &ScrollbackInput,
    patterns: (&str, &str),
) -> ScrollbackCandidateResult {
    let mut candidates = Vec::new();
    if let Some(all) = input.all.as_deref().filter(|t| !t.trim().is_empty()) {
        candidates.push(ReportCandidate {
            id: "scrollback-all".to_string(),
            label: "Terminal scrollback".to_string(),
            source: CandidateSource::Scrollback,
            estimate: true,
            notes: vec![
                format!("{} lines of kept history", line_count(all)),
                "estimate — display text may include TUI chrome".to_string(),
            ],
            text: all.to_string(),
        });
    }
    if let Some(viewport) = input.viewport.as_deref().filter(|t| !t.trim().is_empty()) {
        candidates.push(ReportCandidate {
            id: "scrollback-viewport".to_string(),
            label: "Visible screen".to_string(),
            source: CandidateSource::Scrollback,
            estimate: true,
            notes: vec!["estimate — the rows currently on screen".to_string()],
            text: viewport.to_string(),
        });
    }

    let (start_pat, end_pat) = patterns;
    let start_re = compile_copy_pattern(start_pat);
    let end_re = compile_copy_pattern(end_pat);
    let both_set = !start_pat.trim().is_empty() || !end_pat.trim().is_empty();
    if !both_set {
        return ScrollbackCandidateResult {
            candidates,
            pattern_status: PatternStatus::Off,
        };
    }
    let (Some(start_re), Some(end_re)) = (start_re, end_re) else {
        return ScrollbackCandidateResult {
            candidates,
            pattern_status: PatternStatus::Invalid,
        };
    };

    let haystack = input.all.as_deref().or(input.viewport.as_deref());
    let Some(haystack) = haystack else {
        return ScrollbackCandidateResult {
            candidates,
            pattern_status: PatternStatus::NoMatch,
        };
    };
    let Some(range) = find_delimited_range(haystack, &start_re, &end_re) else {
        return ScrollbackCandidateResult {
            candidates,
            pattern_status: PatternStatus::NoMatch,
        };
    };
    candidates.push(ReportCandidate {
        id: "scrollback-pattern".to_string(),
        label: "Custom range (start/end pattern)".to_string(),
        source: CandidateSource::Scrollback,
        estimate: true,
        notes: vec![
            format!(
                "lines {}–{} of kept history",
                range.start_line + 1,
                range.end_line + 1
            ),
            "estimate — boundaries matched on display text".to_string(),
        ],
        text: range.text,
    });
    ScrollbackCandidateResult {
        candidates,
        pattern_status: PatternStatus::Matched,
    }
}

/* --------------------------- agent.read fallback ---------------------- */

/// `AGENT_READ_LINES` for the copy dialog's bounded fallback.
pub const AGENT_READ_LINES: u32 = 400;
/// `usePaneDiagnostics` reads 30 lines for the details dialog.
pub const DETAILS_READ_LINES: u32 = 30;

/// `buildAgentReadCandidate` — one bounded `agent.read` result as a
/// candidate; used only when the live terminal surface is unavailable.
pub fn build_agent_read_candidate(
    text: &str,
    lines: u32,
    truncated: bool,
) -> ReportCandidate {
    let mut notes = vec![
        format!("last {lines} lines"),
        "estimate — display text may include TUI chrome".to_string(),
    ];
    if truncated {
        notes.insert(1, "output truncated by herdr".to_string());
    }
    ReportCandidate {
        id: "agent-read".to_string(),
        label: "Recent agent output (agent.read)".to_string(),
        source: CandidateSource::AgentRead,
        estimate: true,
        notes,
        text: text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frame_rows_only_glyphs() {
        assert!(is_frame_row("─┌─┐"));
        assert!(is_frame_row("   │   "));
        assert!(!is_frame_row("│ status: ok │")); // text-bearing
        assert!(!is_frame_row("| a | b |")); // markdown table has no glyphs? '|' is not in ranges
        assert!(!is_frame_row("hello"));
    }

    #[test]
    fn strip_noise_drops_frame_and_edge_blanks() {
        let input = "\n\n─ frame ─\nhello\n\nworld\n\n";
        // "─ frame ─" contains text → NOT a frame row; only pure-glyph rows drop.
        let pure = "\n\n───\nhello\n\nworld\n\n";
        assert_eq!(strip_display_noise(pure), "hello\n\nworld");
        assert_eq!(strip_display_noise(input), "─ frame ─\nhello\n\nworld");
    }

    #[test]
    fn compile_pattern_bounds() {
        assert!(compile_copy_pattern("").is_none());
        assert!(compile_copy_pattern("   ").is_none());
        assert!(compile_copy_pattern(&"x".repeat(201)).is_none());
        assert!(compile_copy_pattern("^[invalid(").is_none());
        assert!(compile_copy_pattern("^## Report").is_some());
    }

    #[test]
    fn delimited_range_latest_complete() {
        let start = Regex::new("^## ").unwrap();
        let end = Regex::new("^Done\\.$").unwrap();
        let text = "noise\n## one\nbody\nDone.\n## two\nDone.\ntail";
        let r = find_delimited_range(text, &start, &end).unwrap();
        assert_eq!(r.start_line, 4);
        assert_eq!(r.end_line, 5);
        assert_eq!(r.text, "## two\nDone.");
        // Incomplete range → None.
        let text2 = "## open\nno end here";
        assert!(find_delimited_range(text2, &start, &end).is_none());
    }

    fn event(t: &str, text: Option<&str>, idx_trunc: bool, sidechain: bool) -> TranscriptEvent {
        TranscriptEvent {
            event_type: t.to_string(),
            text: text.map(str::to_string),
            text_truncated: idx_trunc,
            sidechain,
            timestamp: Some("2025-01-01T00:00:00Z".to_string()),
        }
    }

    fn session() -> TranscriptSession {
        TranscriptSession {
            provider: "claude".into(),
            session_id: "s1".into(),
            status: "ok".into(),
            error: None,
            stale: false,
            stale_reason: None,
            transcript_present: Some(true),
            events_present: Some(true),
            live_pane_id: Some("p1".into()),
            identity_pane_id: None,
            key: "claude:s1".into(),
        }
    }

    #[test]
    fn transcript_candidates_latest_and_recent() {
        let events = vec![
            event("user_message", Some("hi"), false, false),
            event("assistant_message", Some("first"), false, false),
            event("assistant_message", Some("  "), false, false), // blank → skipped
            event("assistant_message", Some("second"), true, false),
            event("assistant_message", Some("side"), false, true), // sidechain → skipped
        ];
        let result = build_transcript_candidates(&events, Some(&session()));
        let TranscriptCandidateResult::Ok { candidates } = result else {
            panic!("expected ok");
        };
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].id, "transcript-latest");
        assert_eq!(candidates[0].text, "second");
        assert!(candidates[0].notes.iter().any(|n| n.contains("truncated")));
        assert_eq!(candidates[1].text, "first\n\nsecond");
    }

    #[test]
    fn transcript_unavailable_verdicts() {
        assert!(matches!(
            build_transcript_candidates(&[], None),
            TranscriptCandidateResult::Unavailable { .. }
        ));
        let mut s = session();
        s.events_present = Some(false);
        s.status = "error".into();
        s.error = Some("boom".into());
        let r = build_transcript_candidates(&[event("assistant_message", Some("x"), false, false)], Some(&s));
        match r {
            TranscriptCandidateResult::Unavailable { reason } => {
                assert!(reason.contains("status: error"));
            }
            _ => panic!("expected unavailable"),
        }
    }

    #[test]
    fn scrollback_candidates_and_pattern_status() {
        let input = ScrollbackInput {
            all: Some("line1\nline2".into()),
            viewport: Some("line2".into()),
            unavailable_note: None,
        };
        let r = build_scrollback_candidates(&input, ("", ""));
        assert_eq!(r.pattern_status, PatternStatus::Off);
        assert_eq!(r.candidates.len(), 2);
        let r2 = build_scrollback_candidates(&input, ("^a(", "^b"));
        assert_eq!(r2.pattern_status, PatternStatus::Invalid);
        let r3 = build_scrollback_candidates(&input, ("^line1", "^line2"));
        assert_eq!(r3.pattern_status, PatternStatus::Matched);
        assert_eq!(r3.candidates.len(), 3);
        assert_eq!(r3.candidates[2].text, "line1\nline2");
    }

    #[test]
    fn history_page_parse() {
        let doc = json!({
            "contract": "herdr-plugins.conversations/v1",
            "session": {
                "key": "claude:s1", "provider": "claude", "session_id": "s1",
                "status": "ok", "stale": false,
                "live": {"pane_id": "p1"},
                "identity": {"pane_id": "p1"},
                "transcript_present": true, "events_present": true,
            },
            "events": [
                {"type": "assistant_message", "text": "hello", "text_truncated": false,
                 "sidechain": false, "timestamp": "t"},
                {"type": "tool_call"},
            ],
            "page": {"has_more": false, "next_cursor": null},
        });
        let page = history_page_from_doc(&doc).unwrap();
        assert_eq!(page.events.len(), 2);
        assert!(page.session.as_ref().unwrap().bound_to_pane("p1"));
        // Foreign contract rejects.
        let bad = json!({"contract": "other/v9", "events": []});
        assert!(history_page_from_doc(&bad).is_none());
        // Missing events array rejects.
        assert!(history_page_from_doc(&json!({"contract": "herdr-plugins.conversations/v1"})).is_none());
    }

    #[test]
    fn history_args_shape() {
        assert_eq!(
            history_args("p1", 200, None),
            vec!["--pane", "p1", "--limit", "200"]
        );
        assert_eq!(
            history_args("p1", 200, Some("cur")),
            vec!["--pane", "p1", "--limit", "200", "--cursor", "cur"]
        );
    }

    #[test]
    fn agent_read_candidate_notes() {
        let c = build_agent_read_candidate("out", 400, true);
        assert_eq!(c.id, "agent-read");
        assert!(c.notes.iter().any(|n| n.contains("truncated")));
        assert!(c.estimate);
    }
}
