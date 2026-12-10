//! `PaneCopyDialog` port (issue #429, #1015) — the CPUI counterpart of
//! `src/components/dialogs/PaneDuplicateDialog.tsx` plus the load orchestration the
//! GPUI `app_view.rs` pane-copy slice performs.
//!
//! Candidate sources, in the TS honesty order:
//!  1. `rebuildup.conversations` structured transcript (`history --pane`)
//!     — authoritative text, gated on the plugin's read-time verdicts.
//!  2. The live terminal engine's kept scrollback (`text_of` over
//!     history) — always an *estimate*.
//!  3. Bounded `agent.read` — only when no transcript/scrollback
//!     candidates exist and the pane runs an agent.
//!
//! Requests correlate on `cpc-t-`/`cpc-a-` ids routed through the
//! shell's rpc_result passthrough (the `wt-`/`lnk-` pattern).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;
use state_projections::report_copy::{self, ReportCandidate, ScrollbackInput};

use crate::bridge_host::{BridgeHost, PluginCallSpec, RpcResultFrame};
use crate::components::overlay::{button as aria_button, surface as aria_surface};
use crate::local_storage::LocalStorage;
use crate::terminal_host::TerminalHost;

/// `cpc-` request-id prefix — copy-dialog frames the surface-data
/// pump does not claim pass through to [`handle_frame`].
pub const CPC_ID_PREFIX: &str = "cpc-";

/// `copy()` result — TS `"idle" | "copied" | "error"`.
#[derive(Debug, Clone, PartialEq)]
pub enum CopyState {
    Idle,
    Copied,
    Error(String),
}

/// The bounded transcript paging continuation (`TranscriptLoad` in
/// the GPUI port): up to `TRANSCRIPT_MAX_PAGES` pages of
/// `TRANSCRIPT_PAGE_LIMIT` events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranscriptLoad {
    pub events: Vec<report_copy::TranscriptEvent>,
    /// Last non-null session seen across pages.
    pub session: Option<report_copy::TranscriptSession>,
    pub cursor: Option<String>,
    pub pages: u32,
    /// Terminal state reached (candidates built or a note recorded).
    pub finished: bool,
}

/// `PaneCopyDialog` state — candidates load once on open; scrollback
/// candidates rebuild live when the user edits the patterns.
#[derive(Debug, Clone, PartialEq)]
pub struct PaneCopyDialog {
    pub machine: String,
    pub pane_id: String,
    /// `pane?.agent != null && !== ""` — gates the agent.read fallback.
    pub is_agent: bool,
    /// Transcript + agent.read candidates computed at load (scrollback
    /// candidates are rebuilt live — see [`Self::all_candidates`]).
    pub candidates: Vec<ReportCandidate>,
    /// Live-engine scrollback texts for pattern rebuilds; `None`
    /// fields when the surface is unmounted/unreadable.
    pub scrollback: ScrollbackInput,
    /// Per-source failure/skip reasons, rendered verbatim.
    pub notes: Vec<String>,
    /// Initial load still in flight (transcript paging or agent.read).
    pub pending: bool,
    /// Transcript paging continuation — `Some` while pages remain.
    pub transcript: Option<TranscriptLoad>,
    pub selected_id: Option<String>,
    /// "clean copy" toggle — `stripDisplayNoise` on/off.
    pub clean: bool,
    pub copy_state: CopyState,
    /// Custom range patterns — seeded from terminal settings and
    /// persisted on every edit (`persistPatterns`).
    pub start_pattern: String,
    pub end_pattern: String,
    /// Last patterns written to settings — the per-frame persistence
    /// check compares against this so keystrokes write once.
    pub persisted_patterns: (String, String),
}

/// Live dialog + request-id counter — the `dlg-N` analogue.
pub struct PaneCopySession {
    pub dialog: PaneCopyDialog,
    next_id: u64,
}

impl PaneCopySession {
    fn request_id(&mut self, tag: &str) -> String {
        self.next_id += 1;
        format!("{CPC_ID_PREFIX}{tag}-{}", self.next_id)
    }
}

impl PaneCopyDialog {
    /// The `useMemo` merge: load-time transcript/agent_read candidates
    /// plus freshly built scrollback candidates for the current
    /// pattern fields.
    pub fn all_candidates(&self) -> (Vec<ReportCandidate>, report_copy::PatternStatus) {
        let scroll = report_copy::build_scrollback_candidates(
            &self.scrollback,
            (&self.start_pattern, &self.end_pattern),
        );
        let mut out: Vec<ReportCandidate> = self
            .candidates
            .iter()
            .filter(|c| {
                c.source == report_copy::CandidateSource::Transcript
                    || c.source == report_copy::CandidateSource::AgentRead
            })
            .cloned()
            .collect();
        out.extend(scroll.candidates);
        (out, scroll.pattern_status)
    }

    /// `selected` — the picked candidate, falling back to the first
    /// (TS `candidates.find(...) ?? candidates[0] ?? null`).
    pub fn selected<'a>(&'a self, candidates: &'a [ReportCandidate]) -> Option<&'a ReportCandidate> {
        candidates
            .iter()
            .find(|c| Some(c.id.as_str()) == self.selected_id.as_deref())
            .or_else(|| candidates.first())
    }

    /// `displayText` — clean copy strips frame rows; raw is verbatim.
    pub fn display_text(&self, candidate: &ReportCandidate) -> String {
        if self.clean {
            report_copy::strip_display_noise(&candidate.text)
        } else {
            candidate.text.clone()
        }
    }
}

/* --------------------------- load orchestration ------------------------ */

/// `setCopyPane(pane)` — build the dialog and start the bounded load:
/// scrollback captured once from the mounted terminal, transcript
/// paging (`conversations history --pane`) issued immediately;
/// `agent.read` deferred until the transcript+scrollback verdict is
/// known (the TS effect order).
pub fn open(
    bridge: &BridgeHost,
    host: &mut TerminalHost,
    machine: &str,
    pane_id: &str,
    is_agent: bool,
    start_pattern: String,
    end_pattern: String,
) -> PaneCopySession {
    let scrollback = host.scrollback_input(machine, pane_id);
    let mut notes = Vec::new();
    if let Some(note) = scrollback.unavailable_note.clone() {
        notes.push(note);
    }
    let mut session = PaneCopySession {
        dialog: PaneCopyDialog {
            machine: machine.to_string(),
            pane_id: pane_id.to_string(),
            is_agent,
            candidates: Vec::new(),
            scrollback,
            notes,
            pending: true,
            transcript: Some(TranscriptLoad::default()),
            selected_id: None,
            clean: true,
            copy_state: CopyState::Idle,
            persisted_patterns: (start_pattern.clone(), end_pattern.clone()),
            start_pattern,
            end_pattern,
        },
        next_id: 0,
    };
    issue_transcript_page(&mut session, bridge, None);
    session
}

/// One `conversations history` page — `cursor: None` starts the
/// bounded read (`TRANSCRIPT_PAGE_LIMIT` × `TRANSCRIPT_MAX_PAGES`).
fn issue_transcript_page(
    session: &mut PaneCopySession,
    bridge: &BridgeHost,
    cursor: Option<String>,
) {
    let (machine, pane_id) = (session.dialog.machine.clone(), session.dialog.pane_id.clone());
    let args = report_copy::history_args(
        &pane_id,
        report_copy::TRANSCRIPT_PAGE_LIMIT,
        cursor.as_deref(),
    );
    let id = session.request_id("t");
    let _ = bridge.plugin_call(&machine,
            PluginCallSpec {
                plugin: (report_copy::CONVERSATIONS_PLUGIN_ID).to_string(),
                command: ("history").to_string(),
                args,
                stdin: None,
                timeout_ms: None,
            },
            &id);
}

/// `agent.read` fallback gate — only agent panes with zero
/// transcript+scrollback candidates (the TS `candidates.length === 0
/// && isAgentPane` check).
fn maybe_agent_read_fallback(session: &mut PaneCopySession, bridge: &BridgeHost) {
    let d = &session.dialog;
    if !d.is_agent {
        return;
    }
    let needs = d.candidates.is_empty()
        && report_copy::build_scrollback_candidates(
            &d.scrollback,
            (&d.start_pattern, &d.end_pattern),
        )
        .candidates
        .is_empty();
    if !needs {
        return;
    }
    let (machine, pane_id) = (session.dialog.machine.clone(), session.dialog.pane_id.clone());
    let id = session.request_id("a");
    let _ = bridge.rpc_with_id(
        &machine,
        "agent.read",
        serde_json::json!({
            "target": pane_id,
            "lines": report_copy::AGENT_READ_LINES,
            "format": "text",
            "strip_ansi": true,
        }),
        &id,
    );
}

fn error_text(frame: &RpcResultFrame) -> String {
    frame
        .error_message()
        .map(str::to_string)
        .unwrap_or_else(|| "request failed".to_string())
}

/// Route one passthrough `cpc-` frame — transcript pages continue the
/// bounded read then run the `readTranscript` finish path; the
/// `agent.read` reply lands the fallback candidate.
pub fn handle_frame(session: &mut PaneCopySession, frame: &RpcResultFrame, bridge: &BridgeHost) {
    if frame.id.starts_with(&format!("{CPC_ID_PREFIX}t-")) {
        handle_transcript_page(session, frame, bridge);
    } else if frame.id.starts_with(&format!("{CPC_ID_PREFIX}a-")) {
        handle_agent_read(session, frame);
    }
}

/// One transcript page landed — accumulate, page again while
/// `has_more` (bounded by `TRANSCRIPT_MAX_PAGES`), then run the
/// `readTranscript` finish path: bound check → candidates → optional
/// `agent.read` fallback.
fn handle_transcript_page(session: &mut PaneCopySession, frame: &RpcResultFrame, bridge: &BridgeHost) {
    let pane_id = session.dialog.pane_id.clone();
    let Some(load) = session.dialog.transcript.as_mut() else {
        return;
    };
    if !frame.ok {
        load.finished = true;
        session.dialog.pending = false;
        session
            .dialog
            .notes
            .push(format!("transcript unavailable: {}", error_text(frame)));
        return;
    }
    let Some(page) = frame.result.as_ref().and_then(report_copy::history_page_from_doc) else {
        load.finished = true;
        session.dialog.pending = false;
        session
            .dialog
            .notes
            .push("transcript unavailable: unrecognized history document".to_string());
        return;
    };
    load.events.extend(page.events);
    if page.session.is_some() {
        load.session = page.session.clone();
    }
    load.cursor = page.next_cursor.clone();
    load.pages += 1;
    let more = page.has_more
        && page.next_cursor.is_some()
        && load.pages < report_copy::TRANSCRIPT_MAX_PAGES;
    if more {
        let cursor = page.next_cursor.clone();
        issue_transcript_page(session, bridge, cursor);
        return;
    }
    // Finish — `readTranscript`'s post-loop verdicts.
    load.finished = true;
    if let Some(sess) = &load.session {
        if !sess.bound_to_pane(&pane_id) {
            session.dialog.pending = false;
            session.dialog.notes.push(format!(
                "indexed session {} is not bound to this pane — transcript candidates withheld",
                sess.key
            ));
            maybe_agent_read_fallback(session, bridge);
            return;
        }
    }
    match report_copy::build_transcript_candidates(&load.events, load.session.as_ref()) {
        report_copy::TranscriptCandidateResult::Unavailable { reason } => {
            session.dialog.pending = false;
            session.dialog.notes.push(reason);
            maybe_agent_read_fallback(session, bridge);
        }
        report_copy::TranscriptCandidateResult::Ok { candidates } => {
            let has_scroll = !report_copy::build_scrollback_candidates(
                &session.dialog.scrollback,
                (&session.dialog.start_pattern, &session.dialog.end_pattern),
            )
            .candidates
            .is_empty();
            if candidates.is_empty() && !has_scroll && session.dialog.is_agent {
                // Defer pending until agent.read resolves.
                maybe_agent_read_fallback(session, bridge);
                return;
            }
            session.dialog.candidates = candidates;
            session.dialog.pending = false;
            if let Some(first) = session.dialog.candidates.first() {
                session.dialog.selected_id = Some(first.id.clone());
            }
        }
    }
}

/// `agent.read` fallback landed — bounded text becomes the single
/// candidate, selected immediately (TS `setSelectedId("agent-read")`).
fn handle_agent_read(session: &mut PaneCopySession, frame: &RpcResultFrame) {
    session.dialog.pending = false;
    if frame.ok {
        if let Some(read) = frame.result.as_ref().and_then(|v| v.get("read")) {
            if let Some(text) = read.get("text").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    let truncated =
                        read.get("truncated").and_then(Value::as_bool) == Some(true);
                    let candidate = report_copy::build_agent_read_candidate(
                        text,
                        report_copy::AGENT_READ_LINES,
                        truncated,
                    );
                    session.dialog.selected_id = Some(candidate.id.clone());
                    session.dialog.candidates = vec![candidate];
                }
            }
        }
    } else {
        session
            .dialog
            .notes
            .push(format!("agent.read failed: {}", error_text(frame)));
    }
}

/* ------------------------------ persistence ---------------------------- */

/// `persistPatterns` — write the dialog's start/end patterns into the
/// shared terminal settings blob (`herdr-t3:settings:terminal`),
/// merging over the stored object like `setTerminalSettings`. Called
/// per frame while the dialog is open; writes only on change.
pub fn persist_patterns(storage: &mut LocalStorage, dialog: &mut PaneCopyDialog) {
    let current = (dialog.start_pattern.clone(), dialog.end_pattern.clone());
    if dialog.persisted_patterns == current {
        return;
    }
    let mut obj = match storage.get_json(crate::settings::TERMINAL_KEY) {
        Some(Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    obj.insert(
        "copyStartPattern".to_string(),
        Value::String(dialog.start_pattern.clone()),
    );
    obj.insert(
        "copyEndPattern".to_string(),
        Value::String(dialog.end_pattern.clone()),
    );
    storage.set_json(crate::settings::TERMINAL_KEY, Value::Object(obj));
    dialog.persisted_patterns = current;
}

/// Seed the pattern fields from stored terminal settings —
/// `getTerminalSettings().copyStartPattern/copyEndPattern` at open.
pub fn patterns_from_storage(storage: &LocalStorage) -> (String, String) {
    let t = storage
        .get_json(crate::settings::TERMINAL_KEY)
        .and_then(|v| v.as_object().cloned())
        .map(|m| crate::settings::parse_terminal_settings(&m))
        .unwrap_or_else(|| crate::settings::TERMINAL_DEFAULTS.clone());
    (t.copy_start_pattern, t.copy_end_pattern)
}

/* -------------------------------- render ------------------------------- */

/// `PaneCopyDialog` overlay — centered modal (`max-w-2xl`) with the
/// canonical body order: loading/notes → candidate rows → preview →
/// custom-range section → footer status + Close/Copy. Mutations ride
/// the shared `Rc<RefCell>` session; pattern edits persist through
/// [`persist_patterns`] on the shell's per-frame pass.
pub fn render_overlay(
    ui: &mut cpui::Ui<'_>,
    session_rc: &Rc<RefCell<Option<PaneCopySession>>>,
) {
    use cpui::accesskit::Role;
    use cpui::{CursorIcon, Key};

    let t = crate::tokens::tokens(ui.theme().is_dark());
    // Body scroll cap — the dialog card is already `max-h-90vh`; the
    // panel scrolls inside what the header/footer leave (~62% keeps
    // the preview reachable on short windows).
    let scroll_max_h = (ui.window_size().1 - 190.0).clamp(200.0, 560.0);
    let card_max_h = (ui.window_size().1 * 0.9).max(320.0);
    // Snapshot the render inputs — candidates/notes/patterns are
    // cloned once per frame like the GPUI `useMemo` merge.
    let (pane_id, candidates, pattern_status, notes, clean, copy_state, display, has_candidate, start_pattern, end_pattern) = {
        let borrow = session_rc.borrow();
        let Some(session) = borrow.as_ref() else {
            return;
        };
        let d = &session.dialog;
        let (candidates, pattern_status) = d.all_candidates();
        let selected = d.selected(&candidates);
        let display = selected.map(|c| d.display_text(c)).unwrap_or_default();
        let has_candidate = selected.is_some();
        (
            d.pane_id.clone(),
            candidates,
            pattern_status,
            d.notes.clone(),
            d.clean,
            d.copy_state.clone(),
            display,
            has_candidate,
            d.start_pattern.clone(),
            d.end_pattern.clone(),
        )
    };

    let mut closed = false;
    let mut copied_text: Option<String> = None;

    ui.overlay(cpui::Place::Fill).children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .items_center()
            .justify_center()
            .bg(t.background.alpha(0.6))
            .children(|ui| {
                let mut cancelled = false;
                aria_surface(ui, Role::Dialog, "Copy pane output", false, false, |ui| {
                ui.column()
                    .w(672.0)
                    .max_h(card_max_h)
                    .rounded(10.0)
                    .border(1.0, t.border)
                    .bg(t.popover)
                    .children(|ui| {
                        // Header — DialogHeader/DialogTitle/DialogDescription.
                        ui.column()
                            .w_fill()
                            .px(20.0)
                            .pt(18.0)
                            .pb(10.0)
                            .gap(4.0)
                            .children(|ui| {
                                ui.text("Copy pane output")
                                    .text_size(15.0)
                                    .font_medium()
                                    .text_color(t.foreground);
                                ui.text(format!(
                                    "Pick a range candidate for {pane_id} — the preview is exactly what gets copied. Estimates mark boundaries inferred from display text."
                                ))
                                .text_size(12.0)
                                .text_color(t.muted_foreground);
                            });
                        // DialogPanel — scrollable body, gap-2.5.
                        ui.scroll()
                            .w_fill()
                            .max_h(scroll_max_h)
                            .children(|ui| {
                                ui.column()
                                    .w_fill()
                                    .px(20.0)
                                    .py(12.0)
                                    .gap(10.0)
                                    .children(|ui| {
                                        // "loading candidates…" — only
                                        // while nothing loaded and no
                                        // source note exists (TS gate
                                        // on `loaded.candidates`).
                                        {
                                            let loading = {
                                                let s = session_rc.borrow();
                                                let d = s.as_ref().map(|s| &s.dialog);
                                                d.map(|d| {
                                                    d.candidates.is_empty() && d.notes.is_empty()
                                                })
                                                .unwrap_or(false)
                                            };
                                            if loading {
                                                ui.text("loading candidates…")
                                                    .text_size(12.0)
                                                    .text_color(t.muted_foreground);
                                            }
                                        }
                                        // Candidate rows — TS
                                        // `CandidateRow`: px-2 py-1.5
                                        // text-xs, selected bg-accent.
                                        aria_surface(ui, Role::ListBox, "Candidates", true, false, |ui| {
                                        for (idx, c) in candidates.iter().enumerate() {
                                            let is_sel = {
                                                let s = session_rc.borrow();
                                                s.as_ref()
                                                    .and_then(|s| s.dialog.selected(&candidates))
                                                    .map(|sc| sc.id == c.id)
                                                    .unwrap_or(false)
                                            };
                                            let _ = idx;
                                            let cid = c.id.clone();
                                            let label = c.label.clone();
                                            let source_label = c.source.as_str().to_string();
                                            let estimate = c.estimate;
                                            let cnotes: Vec<String> = c.notes.clone();
                                            aria_surface(ui, Role::ListBoxOption, &c.label, true, false, |ui| {
                                            let (_, r) = ui
                                                .row()
                                                .w_fill()
                                                .min_h(28.0)
                                                .px(8.0)
                                                .py(6.0)
                                                .gap(8.0)
                                                .items_center()
                                                .rounded(6.0)
                                                .when(is_sel, |x| x.bg(t.accent))
                                                .hover(|s| s.bg(t.accent.alpha(0.6)))
                                                .children_with_response(|ui| {
                                                    ui.column()
                                                        .w_fill()
                                                                                                                .gap(2.0)
                                                        .children(|ui| {
                                                            ui.row()
                                                                .w_fill()
                                                                .items_center()
                                                                .gap(8.0)
                                                                .children(|ui| {
                                                                    ui.text(label)
                                                                        .text_size(12.0)
                                                                        .when(is_sel, |x| x.font_medium())
                                                                        .text_color(t.foreground);
                                                                    ui.text(source_label)
                                                                        .text_size(10.0)
                                                                        .text_color(t.muted_foreground);
                                                                    if estimate {
                                                                        ui.row()
                                                                            .px(5.0)
                                                                            .py(1.0)
                                                                            .rounded(4.0)
                                                                            .bg(t.warning_surface)
                                                                            .children(|ui| {
                                                                                ui.text("estimate")
                                                                                    .text_size(10.0)
                                                                                    .text_color(t.warning);
                                                                            });
                                                                    }
                                                                });
                                                            if !cnotes.is_empty() {
                                                                ui.row()
                                                                    .w_fill()
                                                                    .gap(8.0)
                                                                    .children(|ui| {
                                                                        for n in &cnotes {
                                                                            ui.text(n.clone())
                                                                                .text_size(10.0)
                                                                                .text_color(t.muted_foreground.alpha(0.8));
                                                                        }
                                                                    });
                                                            }
                                                        });
                                                });
                                            if r.hovered() {
                                                ui.set_cursor(CursorIcon::Pointer);
                                            }
                                            if r.clicked() {
                                                let src = session_rc.clone();
                                                let cid2 = cid.clone();
                                                let mut s = src.borrow_mut();
                                                if let Some(sess) = s.as_mut() {
                                                    sess.dialog.selected_id = Some(cid2);
                                                    sess.dialog.copy_state = CopyState::Idle;
                                                }
                                            }
                                            });
                                        }
                                        });
                                        // Per-source notes, verbatim.
                                        for note in &notes {
                                            ui.text(note.clone())
                                                .text_size(10.0)
                                                .text_color(t.muted_foreground.alpha(0.8));
                                        }
                                        // Preview — exactly the bytes
                                        // Copy writes (`displayText`).
                                        if has_candidate && !display.is_empty() {
                                            ui.column()
                                                .w_fill()
                                                .max_h(288.0)
                                                .rounded(6.0)
                                                .border(1.0, t.border)
                                                .bg(t.muted.alpha(0.4))
                                                .p(8.0)
                                                .children(|ui| {
                                                    ui.scroll()
                                                        .w_fill()
                                                        .max_h(272.0)
                                                        .children(|ui| {
                                                            ui.text(display.clone())
                                                                .text_size(11.0)
                                                                .mono()
                                                                .text_color(t.foreground);
                                                        });
                                                });
                                        }
                                        // Custom range section —
                                        // "Custom range patterns
                                        // (regex, matched against
                                        // kept scrollback)" + clean
                                        // switch + two Inputs.
                                        ui.text(
                                            "Custom range patterns (regex, matched against kept scrollback)",
                                        )
                                        .text_size(12.0)
                                        .text_color(t.muted_foreground);
                                        ui.row()
                                            .w_fill()
                                            .items_center()
                                            .justify_between()
                                            .children(|ui| {
                                                ui.row()
                                                    .items_center()
                                                    .gap(8.0)
                                                    .children(|ui| {
                                                        ui.text("clean copy")
                                                            .text_size(10.0)
                                                            .text_color(t.muted_foreground);
                                                        // Switch size=sm —
                                                        // 28x16 track, knob
                                                        // slides; canonical
                                                        // `Switch` glyph.
                                                        let clean_now = clean;
                                                        aria_surface(ui, Role::Switch, "clean copy", false, false, |ui| {
                                                        let (_, sr) = ui
                                                            .row()
                                                            .w(28.0)
                                                            .h(16.0)
                                                            .px(2.0)
                                                            .rounded(8.0)
                                                            .items_center()
                                                            .when(clean_now, |x| {
                                                                x.bg(t.primary).justify_end()
                                                            })
                                                            .when(!clean_now, |x| {
                                                                x.bg(t.border).justify_start()
                                                            })
                                                            .children_with_response(|ui| {
                                                                ui.row()
                                                                    .w(12.0)
                                                                    .h(12.0)
                                                                    .rounded(6.0)
                                                                    .bg(if clean_now {
                                                                        t.primary_foreground
                                                                    } else {
                                                                        t.foreground
                                                                    });
                                                            });
                                                        if sr.hovered() {
                                                            ui.set_cursor(CursorIcon::Pointer);
                                                        }
                                                        if sr.clicked() {
                                                            let src = session_rc.clone();
                                                            let mut s = src.borrow_mut();
                                                            if let Some(sess) = s.as_mut() {
                                                                sess.dialog.clean = !sess.dialog.clean;
                                                            }
                                                        }
                                                        });
                                                    });
                                            });
                                        // Start/end pattern Inputs —
                                        // canonical `grid-cols-2`.
                                        ui.row().w_fill().gap(8.0).children(|ui| {
                                            for (field, placeholder) in [
                                                (0usize, "start pattern, e.g. ^## Report"),
                                                (1usize, "end pattern, e.g. ^Done\\."),
                                            ] {
                                                ui.column().w_fill().children(|ui| {
                                                    let current = if field == 0 {
                                                        start_pattern.clone()
                                                    } else {
                                                        end_pattern.clone()
                                                    };
                                                    let mut local = current.clone();
                                                    {
                                                        let el = ui
                                                            .text_input(&mut local)
                                                            .w_fill()
                                                            .small()
                                                            .placeholder(placeholder);
                                                        drop(el);
                                                    }
                                                    if local != current {
                                                        let src = session_rc.clone();
                                                        let mut s = src.borrow_mut();
                                                        if let Some(sess) = s.as_mut() {
                                                            if field == 0 {
                                                                sess.dialog.start_pattern = local;
                                                            } else {
                                                                sess.dialog.end_pattern = local;
                                                            }
                                                        }
                                                    }
                                                });
                                            }
                                        });
                                        if let Some(status_text) = pattern_status.text() {
                                            ui.text(status_text)
                                                .text_size(10.0)
                                                .text_color(t.muted_foreground.alpha(0.8));
                                        }
                                    });
                            });
                        // DialogFooter — status text left, Close ghost +
                        // Copy primary right (`justify-between`).
                        ui.row()
                            .w_fill()
                            .px(20.0)
                            .py(12.0)
                            .items_center()
                            .justify_between()
                            .children(|ui| {
                                match &copy_state {
                                    CopyState::Idle => {}
                                    CopyState::Copied => {
                                        ui.text("copied to clipboard")
                                            .text_size(12.0)
                                            .text_color(t.muted_foreground);
                                    }
                                    CopyState::Error(e) => {
                                        ui.text(format!("copy failed: {e}"))
                                            .text_size(12.0)
                                            .text_color(t.destructive);
                                    }
                                }
                                ui.row().gap(8.0).children(|ui| {
                                // Close — ghost sm.
                                aria_button(ui, "Close", false, |ui| {
                                let (_, cr) = ui
                                    .row()
                                    .h(30.0)
                                    .px(12.0)
                                    .items_center()
                                    .rounded(6.0)
                                    .border(1.0, t.border)
                                    .hover(|s| s.bg(t.muted))
                                    .children_with_response(|ui| {
                                        ui.text("Close")
                                            .text_size(13.0)
                                            .text_color(t.foreground);
                                    });
                                if cr.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                if cr.clicked() {
                                    cancelled = true;
                                }
                                });
                                // Copy — primary sm, disabled without a
                                // candidate.
                                aria_button(ui, "Copy", false, |ui| {
                                let (_, br) = ui
                                    .row()
                                    .h(30.0)
                                    .px(12.0)
                                    .items_center()
                                    .rounded(6.0)
                                    .when(has_candidate, |x| x.bg(t.primary))
                                    .when(!has_candidate, |x| x.opacity(0.5))
                                    .children_with_response(|ui| {
                                        ui.text("Copy")
                                            .text_size(13.0)
                                            .text_color(t.primary_foreground);
                                    });
                                if has_candidate && br.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                if has_candidate && br.clicked()
                                    && !display.is_empty() {
                                        copied_text = Some(display.clone());
                                    }
                                });
                                });
                            });
                    });
                });
                // Escape closes like the TS dialog's onOpenChange.
                if ui.input().keys.contains(&Key::Escape) {
                    cancelled = true;
                }
                if cancelled {
                    closed = true;
                }
            });
    });

    if closed {
        *session_rc.borrow_mut() = None;
    }
    if let Some(text) = copied_text {
        ui.copy_text(text);
        if let Some(sess) = session_rc.borrow_mut().as_mut() {
            sess.dialog.copy_state = CopyState::Copied;
        }
    }
}
