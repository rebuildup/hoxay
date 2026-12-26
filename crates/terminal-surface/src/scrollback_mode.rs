//! Vim-style copy mode (issue #1265) — Rust port of
//! `src/lib/model/scrollbackMode.ts`, itself a client-local port of herdr's
//! copy-mode contract (`src/client/shell/copy_mode.rs`, `src/copy_mode.rs`,
//! `src/pane/terminal.rs` `RetainedTextBuffer`). Semantic spec:
//! `docs/design/terminal-copy-mode.md` — legs must not diverge silently.
//!
//! Coordinates: `row` is the absolute kept row (0 = oldest retained row,
//! `max_offset + rows - 1` = bottom of the live screen); `col` is the cell
//! column. The viewport is `offset_from_bottom` ∈ [0, max_offset] — stable
//! under scrollback growth and top-prune.
//!
//! The module is pure: the host supplies kept-row cells and canonical
//! selection text through [`CopyModeEnv`]; the model owns cursor,
//! selection, search and effects. Engine calls are fallible, so every
//! entry point returns `Result<_, String>`.

use regex::Regex;
use terminal_core::{CellWide, ScreenPoint, ScreenRange, TextRow};

// ---------------------------------------------------------------------------
// State types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyCursor {
    pub row: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CopySelection {
    Char { anchor: CopyCursor },
    Line { anchor_row: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopySearchMatch {
    pub start: CopyCursor,
    pub end: CopyCursor,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CopySearchState {
    pub query: String,
    pub direction: CopyDirection,
    /// the ≤1024-match window around the current hit (herdr search_matches)
    pub matches: Vec<CopySearchMatch>,
    /// index into `matches` of the current hit (-1 when none)
    pub current: i64,
    pub total: usize,
    pub current_global: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyDirection {
    Forward,
    Backward,
}

impl CopyDirection {
    fn opposite(self) -> Self {
        match self {
            Self::Forward => Self::Backward,
            Self::Backward => Self::Forward,
        }
    }
}

/// Open search prompt — `cursor` is a CHAR index into `text` (the TS port
/// uses UTF-16 indices; both are editor-local approximations, recorded in
/// the spec).
#[derive(Debug, Clone, PartialEq)]
pub struct CopySearchPrompt {
    pub text: String,
    pub cursor: usize,
    pub direction: CopyDirection,
}

#[derive(Debug, Clone)]
pub struct CopyModeState {
    pub cursor: CopyCursor,
    /// rows above the live screen's bottom edge the viewport sits at
    pub offset_from_bottom: u32,
    /// kept rows above the screen
    pub max_offset: u32,
    /// offset the exit restores (NOT scroll-to-bottom)
    pub entry_offset_from_bottom: u32,
    pub alternate_screen: bool,
    pub selection: Option<CopySelection>,
    pub search_prompt: Option<CopySearchPrompt>,
    pub search: Option<CopySearchState>,
}

// ---------------------------------------------------------------------------
// Environment + keys + effects
// ---------------------------------------------------------------------------

/// What the host engine must provide — a thin adapter over the session's
/// kept-row cells + canonical selection text.
pub trait CopyModeEnv {
    /// terminal width in cells
    fn cols(&self) -> u32;
    /// viewport height in rows
    fn rows(&self) -> u32;
    /// kept rows above the screen (`history().scrollback`)
    fn max_offset(&self) -> u32;
    /// cells of kept rows `[start_y, end_y)`; `None` for a pruned row
    fn text_rows(&mut self, start_y: u32, end_y: u32) -> Result<Vec<Option<TextRow>>, String>;
    /// canonical selection text (engine `text_of`)
    fn text_of(&mut self, range: ScreenRange) -> Result<String, String>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum CopyKey {
    Char(char),
    Named(&'static str),
    Ctrl(char),
}

#[derive(Debug, Clone, PartialEq)]
pub enum CopyEffect {
    Exit { copy: bool },
    Scroll { offset_from_bottom: u32 },
    Repaint,
    None,
}

// ---------------------------------------------------------------------------
// RetainedTextBuffer port (herdr src/pane/terminal.rs)
// ---------------------------------------------------------------------------

const WORD_SEPARATORS: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^`{|}~";
const SEARCH_WINDOW_LIMIT: usize = 1024;
const MOTION_WINDOW: u32 = 64;
const PARAGRAPH_SCAN_LIMIT: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextClass {
    Whitespace,
    Separator,
    Word,
}

#[derive(Debug, Clone)]
struct TextAtom {
    point: Option<CopyCursor>,
    end_col: u32,
    class: TextClass,
}

#[derive(Debug, Clone)]
struct TextSpan {
    /// byte offsets into the logical line's text
    start: usize,
    end: usize,
    point_start: CopyCursor,
    point_end: CopyCursor,
}

#[derive(Debug, Clone)]
struct LogicalLine {
    text: String,
    spans: Vec<TextSpan>,
}

#[derive(Debug, Clone)]
struct TextBuffer {
    #[allow(dead_code)]
    cols: u32,
    lines: Vec<LogicalLine>,
    atoms: Vec<TextAtom>,
}

fn text_class(text: &str) -> TextClass {
    let ch = text.chars().next().unwrap_or('\0');
    if ch == '\0' || ch.is_whitespace() {
        return TextClass::Whitespace;
    }
    if ch.is_ascii() && WORD_SEPARATORS.contains(ch) {
        return TextClass::Separator;
    }
    TextClass::Word
}

fn is_blank_cell_text(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace())
}

/// Build atoms/lines over kept rows `[start_row, end_row)` — row_offset is
/// the absolute kept row of `start_row`, matching herdr's build().
fn build_buffer(
    env: &mut dyn CopyModeEnv,
    start_row: u32,
    end_row: u32,
    want_lines: bool,
    want_atoms: bool,
) -> Result<TextBuffer, String> {
    let raw = env.text_rows(start_row, end_row)?;
    let mut lines: Vec<LogicalLine> = Vec::new();
    let mut line = LogicalLine {
        text: String::new(),
        spans: Vec::new(),
    };
    let mut atoms: Vec<TextAtom> = Vec::new();

    for (i, row) in raw.iter().enumerate() {
        let row_idx = start_row + i as u32;
        let cells = row.as_ref().map(|r| r.cells.as_slice()).unwrap_or(&[]);
        for (col, cell) in cells.iter().enumerate() {
            let col = col as u32;
            match cell.wide {
                CellWide::SpacerTail => continue,
                CellWide::SpacerHead => {
                    if want_atoms {
                        atoms.push(TextAtom {
                            point: Some(CopyCursor { row: row_idx, col }),
                            end_col: col,
                            class: atoms
                                .last()
                                .map(|a| a.class)
                                .unwrap_or(TextClass::Whitespace),
                        });
                    }
                    continue;
                }
                _ => {}
            }
            let width = if cell.wide == CellWide::Wide { 2 } else { 1 };
            let text = if cell.text.is_empty() {
                " ".to_string()
            } else {
                cell.text.clone()
            };
            let start = CopyCursor { row: row_idx, col };
            let end = CopyCursor {
                row: row_idx,
                col: col + width - 1,
            };
            if want_lines {
                let s = line.text.len();
                line.text.push_str(&text);
                line.spans.push(TextSpan {
                    start: s,
                    end: line.text.len(),
                    point_start: start,
                    point_end: end,
                });
            }
            if want_atoms {
                atoms.push(TextAtom {
                    point: Some(start),
                    end_col: end.col,
                    class: text_class(&text),
                });
            }
        }
        if row.as_ref().map(|r| r.soft_wrapped).unwrap_or(false) {
            continue;
        }
        if want_lines {
            // trim trailing whitespace, dropping spans wholly past the cut
            let trimmed_len = line
                .text
                .trim_end_matches(|c: char| c.is_whitespace())
                .len();
            while line
                .spans
                .last()
                .map(|sp| sp.start >= trimmed_len)
                .unwrap_or(false)
            {
                line.spans.pop();
            }
            line.text.truncate(trimmed_len);
            lines.push(std::mem::replace(
                &mut line,
                LogicalLine {
                    text: String::new(),
                    spans: Vec::new(),
                },
            ));
        }
        if want_atoms {
            atoms.push(TextAtom {
                point: None,
                end_col: 0,
                class: TextClass::Whitespace,
            });
        }
    }
    if want_lines && (!line.text.is_empty() || !line.spans.is_empty()) {
        lines.push(line);
    }
    Ok(TextBuffer {
        cols: env.cols(),
        lines,
        atoms,
    })
}

// ---- atoms → points -------------------------------------------------------

fn cmp_point(a: CopyCursor, b: CopyCursor) -> std::cmp::Ordering {
    a.row.cmp(&b.row).then(a.col.cmp(&b.col))
}

fn next_point(atoms: &[TextAtom], index: usize) -> Option<CopyCursor> {
    atoms[index..].iter().find_map(|a| a.point)
}

fn previous_point(atoms: &[TextAtom], index: usize) -> Option<CopyCursor> {
    if atoms.is_empty() {
        return None;
    }
    atoms[..=index.min(atoms.len() - 1)]
        .iter()
        .rev()
        .find_map(|a| a.point)
}

// ---- word motions (herdr next/previous_word_start, next_word_end + big) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordMotion {
    NextStart,
    PrevStart,
    NextEnd,
    NextBigStart,
    PrevBigStart,
    NextBigEnd,
}

fn word_motion(buffer: &TextBuffer, row: u32, col: u32, motion: WordMotion) -> Option<CopyCursor> {
    let atoms = &buffer.atoms;
    let current = atoms.iter().position(|a| {
        a.point
            .map(|p| p.row == row && col >= p.col && col <= a.end_col)
            .unwrap_or(false)
    })?;
    let cls = |i: usize| atoms.get(i).map(|a| a.class);
    let is_ws = |c: Option<TextClass>| c == Some(TextClass::Whitespace);

    match motion {
        WordMotion::NextStart => {
            let mut next = current + 1;
            let cur = cls(current)?;
            if cur != TextClass::Whitespace {
                while cls(next) == Some(cur) {
                    next += 1;
                }
            }
            while is_ws(cls(next)) {
                next += 1;
            }
            next_point(atoms, next)
        }
        WordMotion::PrevStart => {
            let mut prev = current as i64 - 1;
            if prev < 0 {
                return None;
            }
            while is_ws(cls(prev as usize)) {
                prev -= 1;
                if prev < 0 {
                    return None;
                }
            }
            let run = cls(prev as usize)?;
            while prev > 0 && cls(prev as usize - 1) == Some(run) {
                prev -= 1;
            }
            previous_point(atoms, prev as usize)
        }
        WordMotion::NextEnd => {
            let mut next = current + 1;
            while is_ws(cls(next)) {
                next += 1;
            }
            let run = cls(next)?;
            while cls(next + 1) == Some(run) {
                next += 1;
            }
            previous_point(atoms, next)
        }
        WordMotion::NextBigStart => {
            let mut next = current + 1;
            if cls(current) != Some(TextClass::Whitespace) {
                while let Some(c) = cls(next) {
                    if c == TextClass::Whitespace {
                        break;
                    }
                    next += 1;
                }
            }
            while is_ws(cls(next)) {
                next += 1;
            }
            next_point(atoms, next)
        }
        WordMotion::PrevBigStart => {
            let mut prev = current as i64 - 1;
            if prev < 0 {
                return None;
            }
            while is_ws(cls(prev as usize)) {
                prev -= 1;
                if prev < 0 {
                    return None;
                }
            }
            while prev > 0 {
                match cls(prev as usize - 1) {
                    Some(TextClass::Whitespace) | None => break,
                    _ => prev -= 1,
                }
            }
            previous_point(atoms, prev as usize)
        }
        WordMotion::NextBigEnd => {
            let mut next = current + 1;
            while is_ws(cls(next)) {
                next += 1;
            }
            cls(next)?;
            while let Some(c) = cls(next + 1) {
                if c == TextClass::Whitespace {
                    break;
                }
                next += 1;
            }
            previous_point(atoms, next)
        }
    }
}

/// herdr `word_motion_target`: 64-row window doubling until interior/edge.
fn word_motion_target(
    env: &mut dyn CopyModeEnv,
    row: u32,
    col: u32,
    motion: WordMotion,
) -> Result<Option<CopyCursor>, String> {
    let total = env.max_offset() + env.rows();
    let mut window = MOTION_WINDOW;
    loop {
        let backward = matches!(motion, WordMotion::PrevStart | WordMotion::PrevBigStart);
        let start_row = if backward {
            row.saturating_sub(window - 1)
        } else {
            row
        };
        let end_row = if backward {
            (row + 1).min(total)
        } else {
            (row + window).min(total)
        };
        let rows = env.text_rows(start_row, end_row)?;
        let first = rows.first().and_then(|r| r.as_ref());
        let last = rows.last().and_then(|r| r.as_ref());
        let starts_in_continuation =
            first.map(|r| r.wrap_continuation).unwrap_or(false) && start_row > 0;
        let ends_in_continuation = last.map(|r| r.soft_wrapped).unwrap_or(false) && end_row < total;
        let buffer = build_buffer(env, start_row, end_row, false, true)?;
        let target = word_motion(&buffer, row, col, motion);
        // `point_is_final_atom`: the target is the last atom-with-point's start
        let fp = buffer.atoms.iter().rev().find_map(|a| a.point);
        let is_final = target.is_some() && fp.is_some() && fp == target;
        let needs_more_history = backward
            && target.is_some()
            && starts_in_continuation
            && target.unwrap().row == start_row;
        let needs_more_future = !backward
            && matches!(motion, WordMotion::NextEnd | WordMotion::NextBigEnd)
            && ends_in_continuation
            && is_final;
        if target.is_some() && !needs_more_history && !needs_more_future {
            return Ok(target);
        }
        let reached_edge = if backward {
            start_row == 0
        } else {
            end_row == total
        };
        if reached_edge {
            return Ok(target);
        }
        window = window.saturating_mul(2).min(total.max(1));
        if window == 0 {
            return Ok(target);
        }
    }
}

/// herdr `paragraph_motion_target`: ≤1000 rows to a blank row, col 0.
fn paragraph_motion_target(
    env: &mut dyn CopyModeEnv,
    row: u32,
    direction: i32,
) -> Result<Option<CopyCursor>, String> {
    let total = env.max_offset() + env.rows();
    let limit = total.min(PARAGRAPH_SCAN_LIMIT);
    for d in 1..limit {
        let candidate = if direction < 0 {
            row.checked_sub(d)
        } else {
            row.checked_add(d).filter(|&c| c < total)
        };
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        if candidate >= total {
            return Ok(None);
        }
        let rows = env.text_rows(candidate, candidate + 1)?;
        match rows.first() {
            Some(Some(r)) if r.cells.iter().all(|c| is_blank_cell_text(&c.text)) => {
                return Ok(Some(CopyCursor {
                    row: candidate,
                    col: 0,
                }));
            }
            Some(Some(_)) => {}
            _ => return Ok(None),
        }
    }
    Ok(None)
}

// ---- first/last non-blank (herdr copy_mode.rs, cell-width aware) -----------

fn first_non_blank_col(env: &mut dyn CopyModeEnv, row: u32) -> Result<u32, String> {
    let rows = env.text_rows(row, row + 1)?;
    let Some(Some(r)) = rows.first() else {
        return Ok(0);
    };
    for (col, c) in r.cells.iter().enumerate() {
        if c.wide == CellWide::SpacerTail {
            continue;
        }
        if !is_blank_cell_text(&c.text) {
            return Ok(col as u32);
        }
    }
    Ok(0)
}

fn last_character_col(env: &mut dyn CopyModeEnv, row: u32) -> Result<u32, String> {
    let rows = env.text_rows(row, row + 1)?;
    let Some(Some(r)) = rows.first() else {
        return Ok(0);
    };
    let mut last: i64 = -1;
    for (col, c) in r.cells.iter().enumerate() {
        if matches!(c.wide, CellWide::SpacerTail | CellWide::SpacerHead) {
            continue;
        }
        if !is_blank_cell_text(&c.text) {
            last = col as i64;
        }
    }
    Ok(if last >= 0 {
        (last as u32).min(env.cols() - 1)
    } else {
        0
    })
}

// ---- reveal / clamps --------------------------------------------------------

fn total_rows(env: &dyn CopyModeEnv) -> u32 {
    env.max_offset() + env.rows()
}

fn last_row(env: &dyn CopyModeEnv) -> u32 {
    total_rows(env).saturating_sub(1)
}

fn clamp(n: u32, lo: u32, hi: u32) -> u32 {
    n.clamp(lo, hi)
}

/// herdr `reveal_copy_cursor`: scroll only when the cursor leaves the
/// viewport; `reserve_mode_bar` keeps one row for the mode bar.
fn reveal(env: &dyn CopyModeEnv, st: &mut CopyModeState, reserve_mode_bar: bool) {
    let viewport_top = env.max_offset().saturating_sub(st.offset_from_bottom);
    let max_cursor_row = env
        .rows()
        .saturating_sub(if reserve_mode_bar { 2 } else { 1 });
    let bottom = viewport_top.saturating_add(max_cursor_row);
    let mut desired = viewport_top;
    if st.cursor.row < viewport_top {
        desired = st.cursor.row;
    } else if st.cursor.row > bottom {
        desired = st.cursor.row.saturating_sub(max_cursor_row);
    }
    let offset = env.max_offset().saturating_sub(desired);
    if offset != st.offset_from_bottom {
        st.offset_from_bottom = clamp(offset, 0, env.max_offset());
    }
}

fn clamp_cursor(env: &dyn CopyModeEnv, c: CopyCursor) -> CopyCursor {
    CopyCursor {
        row: clamp(c.row, 0, last_row(env)),
        col: clamp(c.col, 0, env.cols().saturating_sub(1)),
    }
}

// ---- search (herdr RetainedTextBuffer::search_window) -----------------------

fn smart_case(query: &str) -> bool {
    query.chars().any(|c| c.is_uppercase())
}

/// Case-insensitive matching must keep ORIGINAL string indices — the `i`
/// flag reports byte offsets into the source text directly (mirrors the
/// TS `iu` regex fix for length-changing cases like U+0130).
fn all_matches(line: &LogicalLine, query: &str, sensitive: bool) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let pattern = if sensitive {
        regex::escape(query)
    } else {
        format!("(?i){}", regex::escape(query))
    };
    let Ok(re) = Regex::new(&pattern) else {
        return Vec::new();
    };
    re.find_iter(&line.text)
        .map(|m| (m.start(), m.end()))
        .collect()
}

struct SearchWindowResult {
    matches: Vec<CopySearchMatch>,
    current: i64,
    total: usize,
    current_global: i64,
}

fn search_window(
    env: &mut dyn CopyModeEnv,
    query: &str,
    direction: CopyDirection,
    cursor: CopyCursor,
    previous: Option<CopySearchMatch>,
) -> Result<Option<SearchWindowResult>, String> {
    if query.is_empty() {
        return Ok(None);
    }
    let sensitive = smart_case(query);
    let total = total_rows(env);
    let buffer = build_buffer(env, 0, total, true, false)?;

    // map a logical-line text span to cell points (boundaries must land on
    // atom edges, like herdr's binary_search_by_key on byte offsets)
    let to_match = |line: &LogicalLine, s: usize, e: usize| -> Option<CopySearchMatch> {
        let start_span = line.spans.iter().find(|sp| sp.start == s)?;
        let end_span = line.spans.iter().find(|sp| sp.end == e)?;
        Some(CopySearchMatch {
            start: start_span.point_start,
            end: end_span.point_end,
        })
    };

    let origin = match previous {
        Some(p) => match direction {
            CopyDirection::Forward => p.end,
            CopyDirection::Backward => p.start,
        },
        None => cursor,
    };

    let mut hits: Vec<CopySearchMatch> = Vec::new();
    for line in &buffer.lines {
        for (s, e) in all_matches(line, query, sensitive) {
            if let Some(m) = to_match(line, s, e) {
                hits.push(m);
            }
        }
    }
    let total = hits.len();
    if total == 0 {
        return Ok(Some(SearchWindowResult {
            matches: Vec::new(),
            current: -1,
            total: 0,
            current_global: -1,
        }));
    }

    let mut target: i64 = -1;
    match direction {
        CopyDirection::Forward => {
            for (i, h) in hits.iter().enumerate() {
                if cmp_point(h.start, origin) == std::cmp::Ordering::Greater {
                    target = i as i64;
                    break;
                }
            }
            if target < 0 {
                target = 0;
            }
        }
        CopyDirection::Backward => {
            for i in (0..total).rev() {
                if cmp_point(hits[i].end, origin) == std::cmp::Ordering::Less {
                    target = i as i64;
                    break;
                }
            }
            if target < 0 {
                target = total as i64 - 1;
            }
        }
    }

    let retained = SEARCH_WINDOW_LIMIT.min(total);
    let start = (target as usize)
        .saturating_sub(retained / 2)
        .min(total - retained);
    let end = start + retained;
    let matches = hits[start..end].to_vec();
    Ok(Some(SearchWindowResult {
        matches,
        current: target - start as i64,
        total,
        current_global: target,
    }))
}

// ---- selection range ---------------------------------------------------------

fn selection_range(st: &CopyModeState, env: &dyn CopyModeEnv) -> Option<ScreenRange> {
    let sel = st.selection.as_ref()?;
    match sel {
        CopySelection::Line { anchor_row } => {
            let a = (*anchor_row).min(st.cursor.row);
            let b = (*anchor_row).max(st.cursor.row);
            Some(ScreenRange {
                start: ScreenPoint { x: 0, y: a },
                end: ScreenPoint {
                    x: env.cols().saturating_sub(1) as u16,
                    y: b,
                },
            })
        }
        CopySelection::Char { anchor } => {
            let c = st.cursor;
            if cmp_point(*anchor, c) != std::cmp::Ordering::Greater {
                Some(ScreenRange {
                    start: ScreenPoint {
                        x: anchor.col as u16,
                        y: anchor.row,
                    },
                    end: ScreenPoint {
                        x: c.col as u16,
                        y: c.row,
                    },
                })
            } else {
                Some(ScreenRange {
                    start: ScreenPoint {
                        x: c.col as u16,
                        y: c.row,
                    },
                    end: ScreenPoint {
                        x: anchor.col as u16,
                        y: anchor.row,
                    },
                })
            }
        }
    }
}

pub fn copy_selection_range(st: &CopyModeState, env: &dyn CopyModeEnv) -> Option<ScreenRange> {
    selection_range(st, env)
}

/// The range exit-with-copy should yank: the live selection wins; with no
/// selection the current search match is the fallback (herdr exit_copy_mode).
pub fn copy_range(st: &CopyModeState, env: &dyn CopyModeEnv) -> Option<ScreenRange> {
    if let Some(sel) = selection_range(st, env) {
        return Some(sel);
    }
    let s = st.search.as_ref()?;
    if s.current >= 0 && (s.current as usize) < s.matches.len() {
        let m = s.matches[s.current as usize];
        return Some(ScreenRange {
            start: ScreenPoint {
                x: m.start.col as u16,
                y: m.start.row,
            },
            end: ScreenPoint {
                x: m.end.col as u16,
                y: m.end.row,
            },
        });
    }
    None
}

// ---- state construction ------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct CopyModeEntry {
    pub cursor: CopyCursor,
    pub offset_from_bottom: u32,
    pub alternate_screen: bool,
}

pub fn create_copy_mode(env: &dyn CopyModeEnv, entry: CopyModeEntry) -> CopyModeState {
    CopyModeState {
        cursor: clamp_cursor(env, entry.cursor),
        offset_from_bottom: clamp(entry.offset_from_bottom, 0, env.max_offset()),
        max_offset: env.max_offset(),
        entry_offset_from_bottom: clamp(entry.offset_from_bottom, 0, env.max_offset()),
        alternate_screen: entry.alternate_screen,
        selection: None,
        search_prompt: None,
        search: None,
    }
}

/// First visible absolute kept row (derived; the host maps this to the
/// engine viewport for overlay placement).
pub fn copy_viewport_top(st: &CopyModeState) -> u32 {
    st.max_offset.saturating_sub(st.offset_from_bottom)
}

// ---- key handling ------------------------------------------------------------

fn page_lines(env: &dyn CopyModeEnv, half: bool) -> u32 {
    if env.rows() <= 2 {
        return 1;
    }
    if half {
        env.rows() / 2
    } else {
        env.rows().saturating_sub(2)
    }
}

fn move_cursor(env: &dyn CopyModeEnv, st: &mut CopyModeState, d_row: i64, d_col: i64) {
    st.cursor = clamp_cursor(
        env,
        CopyCursor {
            row: (st.cursor.row as i64 + d_row).max(0) as u32,
            col: (st.cursor.col as i64 + d_col).max(0) as u32,
        },
    );
}

fn move_page(env: &dyn CopyModeEnv, st: &mut CopyModeState, direction: i32, half: bool) {
    let lines = page_lines(env, half);
    if direction < 0 {
        st.cursor.row = st.cursor.row.saturating_sub(lines);
        st.offset_from_bottom = (st.offset_from_bottom + lines).min(env.max_offset());
    } else {
        st.cursor.row = (st.cursor.row + lines).min(last_row(env));
        st.offset_from_bottom = st.offset_from_bottom.saturating_sub(lines);
    }
    st.cursor.col = clamp(st.cursor.col, 0, env.cols().saturating_sub(1));
}

fn move_history(env: &dyn CopyModeEnv, st: &mut CopyModeState, top: bool) {
    if top {
        st.cursor.row = 0;
        st.offset_from_bottom = env.max_offset();
    } else {
        st.cursor.row = last_row(env);
        st.offset_from_bottom = 0;
    }
}

fn apply_motion(env: &dyn CopyModeEnv, st: &mut CopyModeState, target: Option<CopyCursor>) {
    if let Some(t) = target {
        st.cursor = clamp_cursor(env, t);
        reveal(env, st, false);
    }
}

fn submit_search(st: &mut CopyModeState, env: &mut dyn CopyModeEnv) -> Result<CopyEffect, String> {
    let prompt = st.search_prompt.take();
    let Some(prompt) = prompt else {
        return Ok(CopyEffect::Repaint);
    };
    if prompt.text.is_empty() {
        st.search = None;
        return Ok(CopyEffect::Repaint);
    }
    let result = search_window(env, &prompt.text, prompt.direction, st.cursor, None)?;
    let Some(result) = result else {
        st.search = None;
        return Ok(CopyEffect::Repaint);
    };
    if result.total == 0 {
        st.search = Some(CopySearchState {
            query: prompt.text,
            direction: prompt.direction,
            matches: Vec::new(),
            current: -1,
            total: 0,
            current_global: -1,
        });
        return Ok(CopyEffect::Repaint);
    }
    let m = result.matches[result.current as usize];
    st.search = Some(CopySearchState {
        query: prompt.text,
        direction: prompt.direction,
        matches: result.matches,
        current: result.current,
        total: result.total,
        current_global: result.current_global,
    });
    st.cursor = m.start;
    reveal(env, st, true);
    Ok(CopyEffect::Scroll {
        offset_from_bottom: st.offset_from_bottom,
    })
}

fn repeat_search(
    st: &mut CopyModeState,
    env: &mut dyn CopyModeEnv,
    reverse: bool,
) -> Result<CopyEffect, String> {
    let Some(s) = st.search.clone() else {
        return Ok(CopyEffect::None);
    };
    if s.query.is_empty() {
        return Ok(CopyEffect::None);
    }
    let direction = if reverse {
        s.direction.opposite()
    } else {
        s.direction
    };
    let previous = if s.current >= 0
        && (s.current as usize) < s.matches.len()
        && cmp_point(s.matches[s.current as usize].start, st.cursor) == std::cmp::Ordering::Equal
    {
        Some(s.matches[s.current as usize])
    } else {
        None
    };
    let result = search_window(env, &s.query, direction, st.cursor, previous)?;
    let Some(result) = result else {
        return Ok(CopyEffect::None);
    };
    if result.total == 0 {
        if let Some(search) = st.search.as_mut() {
            search.matches.clear();
            search.current = -1;
            search.total = 0;
            search.current_global = -1;
        }
        return Ok(CopyEffect::Repaint);
    }
    let m = result.matches[result.current as usize];
    st.search = Some(CopySearchState {
        query: s.query,
        // herdr keeps `search_direction` pinned to the last *submitted*
        // search — `N` computes the reverse per-repeat without rewriting
        // it, so repeated `N` keeps walking backward (never flip-flops).
        direction: s.direction,
        matches: result.matches,
        current: result.current,
        total: result.total,
        current_global: result.current_global,
    });
    st.cursor = m.start;
    reveal(env, st, true);
    Ok(CopyEffect::Scroll {
        offset_from_bottom: st.offset_from_bottom,
    })
}

fn esc(st: &mut CopyModeState) -> CopyEffect {
    // herdr dirty check: selection, or any live search state
    let dirty = st.selection.is_some() || st.search.is_some();
    if dirty {
        st.selection = None;
        st.search = None;
        st.search_prompt = None;
        return CopyEffect::Repaint;
    }
    CopyEffect::Exit { copy: false }
}

// ---- search prompt editing (bounded TextEditor subset) ----------------------

fn prompt_char_boundary(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(i, _)| i)
        .unwrap_or(text.len())
}

fn prompt_insert(p: &mut CopySearchPrompt, ch: char) {
    let at = prompt_char_boundary(&p.text, p.cursor);
    p.text.insert(at, ch);
    p.cursor += 1;
}

fn prompt_backspace(p: &mut CopySearchPrompt) {
    if p.cursor == 0 {
        return;
    }
    let from = prompt_char_boundary(&p.text, p.cursor - 1);
    let to = prompt_char_boundary(&p.text, p.cursor);
    p.text.replace_range(from..to, "");
    p.cursor -= 1;
}

fn prompt_delete(p: &mut CopySearchPrompt) {
    if p.cursor >= p.text.chars().count() {
        return;
    }
    let from = prompt_char_boundary(&p.text, p.cursor);
    let to = prompt_char_boundary(&p.text, p.cursor + 1);
    p.text.replace_range(from..to, "");
}

fn prompt_left(p: &mut CopySearchPrompt) {
    p.cursor = p.cursor.saturating_sub(1);
}

fn prompt_right(p: &mut CopySearchPrompt) {
    p.cursor = (p.cursor + 1).min(p.text.chars().count());
}

/// Route one key. Printable command chars arrive shift-resolved; ctrl
/// combos as [`CopyKey::Ctrl`]; everything else is ignored (modal contract).
pub fn copy_mode_key(
    st: &mut CopyModeState,
    key: &CopyKey,
    env: &mut dyn CopyModeEnv,
) -> Result<CopyEffect, String> {
    // Search prompt captures every key until Enter/Esc (herdr
    // route_copy_search_prompt_key → TextEditor).
    if let Some(p) = st.search_prompt.as_mut() {
        match key {
            CopyKey::Named("Escape") => {
                st.search_prompt = None;
                return Ok(CopyEffect::Repaint);
            }
            CopyKey::Named("Enter") => return submit_search(st, env),
            CopyKey::Named(name) => {
                match *name {
                    "Backspace" => prompt_backspace(p),
                    "Delete" => prompt_delete(p),
                    "Left" => prompt_left(p),
                    "Right" => prompt_right(p),
                    "Home" => p.cursor = 0,
                    "End" => p.cursor = p.text.chars().count(),
                    _ => return Ok(CopyEffect::None),
                }
                return Ok(CopyEffect::Repaint);
            }
            CopyKey::Char(ch) => {
                prompt_insert(p, *ch);
                return Ok(CopyEffect::Repaint);
            }
            CopyKey::Ctrl(_) => return Ok(CopyEffect::None),
        }
    }

    macro_rules! finish {
        () => {{
            st.cursor = clamp_cursor(env, st.cursor);
            reveal(env, st, false);
            CopyEffect::Scroll {
                offset_from_bottom: st.offset_from_bottom,
            }
        }};
    }

    match key {
        CopyKey::Named(name) => match *name {
            "Escape" => Ok(esc(st)),
            "Enter" => Ok(CopyEffect::Exit { copy: true }),
            "Left" => {
                move_cursor(env, st, 0, -1);
                Ok(finish!())
            }
            "Right" => {
                move_cursor(env, st, 0, 1);
                Ok(finish!())
            }
            "Up" => {
                move_cursor(env, st, -1, 0);
                Ok(finish!())
            }
            "Down" => {
                move_cursor(env, st, 1, 0);
                Ok(finish!())
            }
            "PageUp" | "PageDown" => {
                // move_copy_page sets cursor AND offset directly — no reveal.
                move_page(env, st, if *name == "PageUp" { -1 } else { 1 }, false);
                Ok(CopyEffect::Scroll {
                    offset_from_bottom: st.offset_from_bottom,
                })
            }
            "Home" => {
                st.cursor.col = 0;
                Ok(CopyEffect::Repaint)
            }
            "End" => {
                st.cursor.col = last_character_col(env, st.cursor.row)?;
                Ok(finish!())
            }
            _ => Ok(CopyEffect::None),
        },
        CopyKey::Ctrl(ch) => {
            let half = matches!(ch, 'u' | 'd');
            if matches!(ch, 'b' | 'f' | 'u' | 'd') {
                move_page(env, st, if matches!(ch, 'b' | 'u') { -1 } else { 1 }, half);
                Ok(CopyEffect::Scroll {
                    offset_from_bottom: st.offset_from_bottom,
                })
            } else {
                Ok(CopyEffect::None)
            }
        }
        CopyKey::Char(ch) => {
            let effect = match ch {
                'q' => CopyEffect::Exit { copy: false },
                'y' => CopyEffect::Exit { copy: true },
                'v' | ' ' => {
                    st.selection = Some(CopySelection::Char { anchor: st.cursor });
                    CopyEffect::Repaint
                }
                'V' => {
                    st.selection = Some(CopySelection::Line {
                        anchor_row: st.cursor.row,
                    });
                    CopyEffect::Repaint
                }
                'h' => {
                    move_cursor(env, st, 0, -1);
                    finish!()
                }
                'j' => {
                    move_cursor(env, st, 1, 0);
                    finish!()
                }
                'k' => {
                    move_cursor(env, st, -1, 0);
                    finish!()
                }
                'l' => {
                    move_cursor(env, st, 0, 1);
                    finish!()
                }
                'g' => {
                    move_history(env, st, true);
                    CopyEffect::Scroll {
                        offset_from_bottom: st.offset_from_bottom,
                    }
                }
                'G' => {
                    move_history(env, st, false);
                    CopyEffect::Scroll {
                        offset_from_bottom: st.offset_from_bottom,
                    }
                }
                '0' => {
                    st.cursor.col = 0;
                    CopyEffect::Repaint
                }
                '$' => {
                    st.cursor.col = last_character_col(env, st.cursor.row)?;
                    finish!()
                }
                '^' => {
                    st.cursor.col = first_non_blank_col(env, st.cursor.row)?;
                    finish!()
                }
                '/' => {
                    st.search_prompt = Some(CopySearchPrompt {
                        text: String::new(),
                        cursor: 0,
                        direction: CopyDirection::Forward,
                    });
                    CopyEffect::Repaint
                }
                '?' => {
                    st.search_prompt = Some(CopySearchPrompt {
                        text: String::new(),
                        cursor: 0,
                        direction: CopyDirection::Backward,
                    });
                    CopyEffect::Repaint
                }
                'n' => return repeat_search(st, env, false),
                'N' => return repeat_search(st, env, true),
                'w' => {
                    let t = word_motion_target(
                        env,
                        st.cursor.row,
                        st.cursor.col,
                        WordMotion::NextStart,
                    )?;
                    apply_motion(env, st, t);
                    finish!()
                }
                'b' => {
                    let t = word_motion_target(
                        env,
                        st.cursor.row,
                        st.cursor.col,
                        WordMotion::PrevStart,
                    )?;
                    apply_motion(env, st, t);
                    finish!()
                }
                'e' => {
                    let t =
                        word_motion_target(env, st.cursor.row, st.cursor.col, WordMotion::NextEnd)?;
                    apply_motion(env, st, t);
                    finish!()
                }
                'W' => {
                    let t = word_motion_target(
                        env,
                        st.cursor.row,
                        st.cursor.col,
                        WordMotion::NextBigStart,
                    )?;
                    apply_motion(env, st, t);
                    finish!()
                }
                'B' => {
                    let t = word_motion_target(
                        env,
                        st.cursor.row,
                        st.cursor.col,
                        WordMotion::PrevBigStart,
                    )?;
                    apply_motion(env, st, t);
                    finish!()
                }
                'E' => {
                    let t = word_motion_target(
                        env,
                        st.cursor.row,
                        st.cursor.col,
                        WordMotion::NextBigEnd,
                    )?;
                    apply_motion(env, st, t);
                    finish!()
                }
                '{' => {
                    let t = paragraph_motion_target(env, st.cursor.row, -1)?;
                    apply_motion(env, st, t);
                    finish!()
                }
                '}' => {
                    let t = paragraph_motion_target(env, st.cursor.row, 1)?;
                    apply_motion(env, st, t);
                    finish!()
                }
                _ => CopyEffect::None,
            };
            Ok(effect)
        }
    }
}

/// Clamp the cursor into the current kept range — used by the host when a
/// geometry change is detected (reflow) so the cursor never addresses a
/// stale cell.
pub fn normalize_copy_cursor(env: &dyn CopyModeEnv, st: &mut CopyModeState) {
    st.cursor = clamp_cursor(env, st.cursor);
}

/// Unprovable coordinate-space change (cols/rows/alt-screen): drop
/// selection and search, normalize the cursor into the current kept
/// range. Row identity itself is tracked by [`CopyRowAnchors`] — this
/// only fires when the coordinate space itself changed.
pub fn invalidate_copy_state(env: &dyn CopyModeEnv, st: &mut CopyModeState) {
    st.selection = None;
    st.search = None;
    normalize_copy_cursor(env, st);
}

// ---------------------------------------------------------------------------
// Row identity — engine tracked grid refs (issue #1265)
//
// Every row a copy-mode state references (cursor, selection anchor, each
// search match endpoint) is pinned with the engine's tracked grid
// reference (`ghostty_terminal_grid_ref_track`). A pin resolves to the
// row's *current* kept-row y across scrollback growth and top-prune, and
// reports no value once the row is discarded (prune past it, reflow,
// reset, screen swap). Reconcile rewrites state rows through the pins —
// a deterministic remap, never a guess — and drops exactly the components
// whose rows are gone. There is no sampled fingerprint: identity comes
// from the engine's own row tracking. Port of `CopyRowAnchors` in
// src/lib/model/scrollbackMode.ts — keep the two in lockstep.
// ---------------------------------------------------------------------------

/// Which state field a pin guards. Mirrors the TS `AnchorSlot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AnchorSlot {
    Cursor,
    SelAnchor,
    MatchStart(usize),
    MatchEnd(usize),
}

struct AnchorPin {
    /// engine tracked-ref handle, stored as usize so `ScrollbackMode`
    /// stays `Send` (the FFI handle is an opaque pointer)
    handle: usize,
    /// the kept-row y the handle was last told to track
    y: u32,
}

/// The four engine calls the anchor table needs — implemented by
/// [`ProviderEnv`] over any [`SessionProvider`]; unit tests fake it.
/// Handles are `usize` (the FFI handle is an opaque pointer).
pub trait CopyRowTrack {
    /// pin kept-row `y`; `None` when the row can't be resolved
    fn track_row(&mut self, y: u32) -> Result<Option<usize>, String>;
    /// the kept-row y the handle currently addresses, `None` once gone
    fn tracked_row_y(&mut self, handle: usize) -> Result<Option<u32>, String>;
    /// move a handle onto kept-row `y`; false when unresolvable
    fn set_tracked_row(&mut self, handle: usize, y: u32) -> Result<bool, String>;
    /// release a handle
    fn free_tracked_row(&mut self, handle: usize);
}

/// Pin table mirroring the row references inside a [`CopyModeState`].
/// `sync` runs after every state mutation (user key, remap) and re-points
/// slots whose row changed; `reconcile` runs before keys and on every
/// non-key frame, resolving pins into deterministic row remaps.
pub struct CopyRowAnchors {
    pins: std::collections::HashMap<AnchorSlot, AnchorPin>,
}

impl Default for CopyRowAnchors {
    fn default() -> Self {
        Self::new()
    }
}

impl CopyRowAnchors {
    pub fn new() -> Self {
        Self {
            pins: std::collections::HashMap::new(),
        }
    }

    /// desired (slot → kept-row y) for the state's current row references
    fn desired(st: &CopyModeState) -> Vec<(AnchorSlot, u32)> {
        let mut out = vec![(AnchorSlot::Cursor, st.cursor.row)];
        match &st.selection {
            Some(CopySelection::Char { anchor }) => out.push((AnchorSlot::SelAnchor, anchor.row)),
            Some(CopySelection::Line { anchor_row }) => {
                out.push((AnchorSlot::SelAnchor, *anchor_row))
            }
            None => {}
        }
        if let Some(search) = &st.search {
            for (i, m) in search.matches.iter().enumerate() {
                out.push((AnchorSlot::MatchStart(i), m.start.row));
                out.push((AnchorSlot::MatchEnd(i), m.end.row));
            }
        }
        out
    }

    /// Re-point pins after the state mutated. Cheap: only slots whose
    /// desired row differs from the pin's tracked row are touched.
    pub fn sync<T: CopyRowTrack>(&mut self, track: &mut T, st: &CopyModeState) -> Result<(), String> {
        let want: std::collections::HashMap<AnchorSlot, u32> =
            Self::desired(st).into_iter().collect();
        let dead: Vec<AnchorSlot> = self
            .pins
            .keys()
            .filter(|slot| !want.contains_key(*slot))
            .copied()
            .collect();
        for slot in dead {
            if let Some(pin) = self.pins.remove(&slot) {
                track.free_tracked_row(pin.handle);
            }
        }
        for (slot, y) in want {
            // decide first — the pin borrow must end before the map mutates
            enum Act {
                None,
                SetY,
                Repoint { handle: usize },
                Track,
            }
            let act = match self.pins.get(&slot) {
                Some(pin) if pin.y == y => Act::None,
                Some(pin) => {
                    if track.set_tracked_row(pin.handle, y)? {
                        Act::SetY
                    } else {
                        Act::Repoint {
                            handle: pin.handle,
                        }
                    }
                }
                None => Act::Track,
            };
            match act {
                Act::None => {}
                Act::SetY => {
                    if let Some(pin) = self.pins.get_mut(&slot) {
                        pin.y = y;
                    }
                }
                Act::Repoint { handle } => {
                    track.free_tracked_row(handle);
                    self.pins.remove(&slot);
                    if let Some(h) = track.track_row(y)? {
                        self.pins.insert(slot, AnchorPin { handle: h, y });
                    }
                }
                Act::Track => {
                    if let Some(h) = track.track_row(y)? {
                        self.pins.insert(slot, AnchorPin { handle: h, y });
                    }
                }
            }
        }
        Ok(())
    }

    /// Resolve every pin into the state's current row references.
    /// Returns whether any row moved or a component was dropped.
    /// `sess` supplies both the track calls and the env needed to clamp
    /// a discarded cursor row.
    pub fn reconcile<T>(&mut self, sess: &mut T, st: &mut CopyModeState) -> Result<bool, String>
    where
        T: CopyRowTrack + CopyModeEnv,
    {
        let mut changed = false;
        let slots: Vec<AnchorSlot> = self.pins.keys().copied().collect();
        for slot in slots {
            let Some(pin) = self.pins.get(&slot) else { continue };
            let handle = pin.handle;
            let pin_y = pin.y;
            let resolved = sess.tracked_row_y(handle)?;
            match resolved {
                // the pinned row was discarded — invalidate exactly its
                // component, never guess a position
                None => {
                    self.pins.remove(&slot);
                    sess.free_tracked_row(handle);
                    changed |= Self::drop_component(sess, st, slot)?;
                }
                Some(y) if y == pin_y => {}
                Some(y) => {
                    if let Some(pin) = self.pins.get_mut(&slot) {
                        pin.y = y;
                    }
                    Self::apply_row(st, slot, y);
                    changed = true;
                }
            }
        }
        // prune pins whose component vanished since the last sync so dead
        // handles never accumulate
        let want: std::collections::HashSet<AnchorSlot> =
            Self::desired(st).into_iter().map(|(s, _)| s).collect();
        let dead: Vec<AnchorSlot> = self
            .pins
            .keys()
            .filter(|slot| !want.contains(*slot))
            .copied()
            .collect();
        for slot in dead {
            if let Some(pin) = self.pins.remove(&slot) {
                sess.free_tracked_row(pin.handle);
            }
        }
        Ok(changed)
    }

    fn apply_row(st: &mut CopyModeState, slot: AnchorSlot, y: u32) {
        match slot {
            AnchorSlot::Cursor => st.cursor.row = y,
            AnchorSlot::SelAnchor => match &mut st.selection {
                Some(CopySelection::Char { anchor }) => anchor.row = y,
                Some(CopySelection::Line { anchor_row }) => *anchor_row = y,
                None => {}
            },
            AnchorSlot::MatchStart(i) => {
                if let Some(m) = st.search.as_mut().and_then(|s| s.matches.get_mut(i)) {
                    m.start.row = y;
                }
            }
            AnchorSlot::MatchEnd(i) => {
                if let Some(m) = st.search.as_mut().and_then(|s| s.matches.get_mut(i)) {
                    m.end.row = y;
                }
            }
        }
    }

    /// Returns whether the drop changed visible state.
    fn drop_component<T: CopyModeEnv>(
        sess: &T,
        st: &mut CopyModeState,
        slot: AnchorSlot,
    ) -> Result<bool, String> {
        match slot {
            AnchorSlot::Cursor => {
                // cursor row pruned — clamp into the kept range;
                // position only, never a wrong-copy risk
                st.cursor = clamp_cursor(sess, st.cursor);
                Ok(true)
            }
            AnchorSlot::SelAnchor => {
                if st.selection.is_some() {
                    st.selection = None;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            AnchorSlot::MatchStart(_) | AnchorSlot::MatchEnd(_) => {
                // any match endpoint pruned → the window no longer
                // describes the buffer; drop the whole submitted search
                // (n/N + yank fallback)
                if st.search.is_some() {
                    st.search = None;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
        }
    }

    /// Drop every pin (geometry change / mode exit).
    pub fn clear<T: CopyRowTrack>(&mut self, track: &mut T) {
        let handles: Vec<usize> = self.pins.values().map(|p| p.handle).collect();
        self.pins.clear();
        for handle in handles {
            track.free_tracked_row(handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use terminal_core::TextRowCell;

    const COLS: u32 = 10;
    const ROWS: u32 = 5;

    fn cell(ch: char) -> TextRowCell {
        TextRowCell {
            text: ch.to_string(),
            wide: CellWide::Narrow,
        }
    }

    fn blank() -> TextRowCell {
        cell(' ')
    }

    fn row_of(text: &str, soft: bool, cont: bool) -> TextRow {
        let mut cells: Vec<TextRowCell> = text.chars().map(cell).collect();
        while cells.len() < COLS as usize {
            cells.push(blank());
        }
        cells.truncate(COLS as usize);
        TextRow {
            cells,
            soft_wrapped: soft,
            wrap_continuation: cont,
        }
    }

    /// Rows are absolute kept rows; `None` = pruned.
    struct FakeEnv {
        cols: u32,
        rows: u32,
        max_offset: u32,
        data: Vec<Option<TextRow>>,
    }

    impl FakeEnv {
        fn new(data: Vec<Option<TextRow>>) -> Self {
            let n = data.len() as u32;
            Self {
                cols: COLS,
                rows: ROWS,
                max_offset: n.saturating_sub(ROWS),
                data,
            }
        }
    }

    impl CopyModeEnv for FakeEnv {
        fn cols(&self) -> u32 {
            self.cols
        }
        fn rows(&self) -> u32 {
            self.rows
        }
        fn max_offset(&self) -> u32 {
            self.max_offset
        }
        fn text_rows(&mut self, s: u32, e: u32) -> Result<Vec<Option<TextRow>>, String> {
            Ok(self.data[s as usize..e as usize].to_vec())
        }
        fn text_of(&mut self, _r: ScreenRange) -> Result<String, String> {
            let mut out = String::new();
            for row in self.data.iter().flatten() {
                for c in &row.cells {
                    out.push_str(&c.text);
                }
                out.push('\n');
            }
            Ok(out)
        }
    }

    fn entry(
        data: Vec<Option<TextRow>>,
        cursor: CopyCursor,
        offset: u32,
    ) -> (FakeEnv, CopyModeState) {
        let env = FakeEnv::new(data);
        let st = create_copy_mode(
            &env,
            CopyModeEntry {
                cursor,
                offset_from_bottom: offset,
                alternate_screen: false,
            },
        );
        (env, st)
    }

    fn k(ch: char) -> CopyKey {
        CopyKey::Char(ch)
    }
    fn kn(name: &'static str) -> CopyKey {
        CopyKey::Named(name)
    }
    fn kc(ch: char) -> CopyKey {
        CopyKey::Ctrl(ch)
    }

    fn expect_cursor(st: &CopyModeState, row: u32, col: u32) {
        assert_eq!(st.cursor, CopyCursor { row, col });
    }

    #[test]
    fn entry_clamps_cursor_offset_and_records_entry_offset() {
        let rows: Vec<_> = (0..12).map(|_| Some(row_of("x", false, false))).collect();
        let (env, st) = entry(rows, CopyCursor { row: 99, col: 99 }, 999);
        expect_cursor(&st, 11, COLS - 1);
        assert_eq!(st.offset_from_bottom, 7);
        assert_eq!(st.entry_offset_from_bottom, 7);
        assert_eq!(copy_viewport_top(&st), 0);
        drop(env);
    }

    #[test]
    fn hjkl_arrows_move_and_clamp() {
        let rows: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(rows, CopyCursor { row: 6, col: 3 }, 0);
        copy_mode_key(&mut st, &k('l'), &mut env).unwrap();
        expect_cursor(&st, 6, 4);
        copy_mode_key(&mut st, &kn("Left"), &mut env).unwrap();
        expect_cursor(&st, 6, 3);
        copy_mode_key(&mut st, &k('k'), &mut env).unwrap();
        expect_cursor(&st, 5, 3);
        copy_mode_key(&mut st, &k('h'), &mut env).unwrap();
        expect_cursor(&st, 5, 2);
        // clamp at edges
        for _ in 0..20 {
            copy_mode_key(&mut st, &k('k'), &mut env).unwrap();
        }
        for _ in 0..30 {
            copy_mode_key(&mut st, &k('h'), &mut env).unwrap();
        }
        expect_cursor(&st, 0, 0);
    }

    #[test]
    fn reveal_scrolls_only_when_cursor_leaves_viewport() {
        // 12 kept rows, 5-row viewport, offset 0 → viewport rows 7..11
        let rows: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(rows, CopyCursor { row: 9, col: 0 }, 0);
        copy_mode_key(&mut st, &k('j'), &mut env).unwrap();
        assert_eq!(st.cursor.row, 10);
        assert_eq!(
            st.offset_from_bottom, 0,
            "still inside viewport → no scroll"
        );
        copy_mode_key(&mut st, &k('j'), &mut env).unwrap();
        assert_eq!(st.cursor.row, 11);
        assert_eq!(st.offset_from_bottom, 0);
        // going up past the viewport top reveals
        for _ in 0..5 {
            copy_mode_key(&mut st, &k('k'), &mut env).unwrap();
        } // row 6 < top 7
        assert_eq!(st.offset_from_bottom, 1);
        assert_eq!(copy_viewport_top(&st), 6);
    }

    #[test]
    fn page_moves_cursor_and_offset_together_without_extra_reveal() {
        let rows: Vec<_> = (0..30)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(rows, CopyCursor { row: 20, col: 2 }, 5);
        // rows=5 → page lines = 3; PageUp: cursor 17, offset 8
        copy_mode_key(&mut st, &kn("PageUp"), &mut env).unwrap();
        expect_cursor(&st, 17, 2);
        assert_eq!(st.offset_from_bottom, 8);
        // PageDown back
        copy_mode_key(&mut st, &kn("PageDown"), &mut env).unwrap();
        expect_cursor(&st, 20, 2);
        assert_eq!(st.offset_from_bottom, 5);
        // ctrl+u half page = 2 rows
        copy_mode_key(&mut st, &kc('u'), &mut env).unwrap();
        expect_cursor(&st, 18, 2);
        assert_eq!(st.offset_from_bottom, 7);
    }

    #[test]
    fn g_and_cap_g_jump_cursor_and_viewport_to_extremes() {
        let rows: Vec<_> = (0..30)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(rows, CopyCursor { row: 20, col: 4 }, 5);
        copy_mode_key(&mut st, &k('g'), &mut env).unwrap();
        expect_cursor(&st, 0, 4);
        assert_eq!(st.offset_from_bottom, env.max_offset());
        copy_mode_key(&mut st, &k('G'), &mut env).unwrap();
        expect_cursor(&st, 29, 4);
        assert_eq!(st.offset_from_bottom, 0);
    }

    #[test]
    fn zero_and_dollar_land_on_line_edges() {
        let data = vec![
            Some(row_of("  hi  ", false, false)),
            Some(row_of("", false, false)),
            Some(row_of("x", false, false)),
        ];
        // pad to 12 rows: max_offset = 7, last_row = 11? rows len 3 → need ≥ ROWS
        let mut data = data;
        while data.len() < 12 {
            data.push(Some(row_of("", false, false)));
        }
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 5 }, 7);
        copy_mode_key(&mut st, &k('$'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 3, "last non-blank of '  hi  '");
        copy_mode_key(&mut st, &k('^'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 2, "first non-blank");
        copy_mode_key(&mut st, &k('0'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 0);
    }

    #[test]
    fn word_motion_uses_atom_classes() {
        // "foo.bar baz" on one row: w from col0 → '.'? classes: word,sep,word,ws,word
        let data = vec![Some(row_of("foo.bar baz", false, false))];
        let mut data = data;
        while data.len() < 12 {
            data.push(Some(row_of("", false, false)));
        }
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 0 }, 7);
        copy_mode_key(&mut st, &k('w'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 3, "next class run = '.'");
        copy_mode_key(&mut st, &k('w'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 4, "next run = 'bar'");
        copy_mode_key(&mut st, &k('w'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 8, "skip ws → 'baz'");
        copy_mode_key(&mut st, &k('b'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 4, "prev word start = 'bar'");
        copy_mode_key(&mut st, &k('b'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 3, "prev run = '.'");
        copy_mode_key(&mut st, &k('b'), &mut env).unwrap();
        assert_eq!(st.cursor.col, 0);
    }

    #[test]
    fn words_span_soft_wrapped_rows() {
        // logical line "abcdefghijklmno" over two 10-col rows
        let data = vec![
            Some(row_of("abcdefghij", true, false)),
            Some(row_of("klmno", false, true)),
        ];
        let mut data = data;
        while data.len() < 12 {
            data.push(Some(row_of("", false, false)));
        }
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 9 }, 7);
        // 'e' at col9 row0 is mid-word "abcdefghijklmno" → next end is 'o' row1 col4
        copy_mode_key(&mut st, &k('e'), &mut env).unwrap();
        expect_cursor(&st, 1, 4);
    }

    #[test]
    fn paragraph_motion_lands_on_blank_rows_col_zero() {
        let data = vec![
            Some(row_of("aaa", false, false)),
            Some(row_of("", false, false)),
            Some(row_of("bbb", false, false)),
            Some(row_of("", false, false)),
        ];
        let mut data = data;
        while data.len() < 12 {
            data.push(Some(row_of("", false, false)));
        }
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 2 }, 7);
        copy_mode_key(&mut st, &k('}'), &mut env).unwrap();
        expect_cursor(&st, 1, 0);
        copy_mode_key(&mut st, &k('}'), &mut env).unwrap();
        expect_cursor(&st, 3, 0);
        copy_mode_key(&mut st, &k('{'), &mut env).unwrap();
        expect_cursor(&st, 1, 0);
    }

    #[test]
    fn search_finds_next_match_and_stores_window() {
        let data: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("x{i} hit y{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 0 }, 7);
        copy_mode_key(&mut st, &k('/'), &mut env).unwrap();
        for c in "hit".chars() {
            copy_mode_key(&mut st, &k(c), &mut env).unwrap();
        }
        copy_mode_key(&mut st, &kn("Enter"), &mut env).unwrap();
        let s = st.search.as_ref().unwrap();
        assert_eq!(s.query, "hit");
        assert!(s.total >= 1);
        assert_eq!(s.current, 0);
        // cursor at match start: row0 text "x0 hit y0" → 'hit' at col 3
        assert_eq!(st.cursor, CopyCursor { row: 0, col: 3 });
    }

    #[test]
    fn smart_case_lowercase_matches_any_case() {
        let data: Vec<_> = (0..12)
            .map(|_| Some(row_of("HIT hit", false, false)))
            .collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 0 }, 7);
        copy_mode_key(&mut st, &k('/'), &mut env).unwrap();
        for c in "hit".chars() {
            copy_mode_key(&mut st, &k(c), &mut env).unwrap();
        }
        copy_mode_key(&mut st, &kn("Enter"), &mut env).unwrap();
        // strict origin: the match starting AT the cursor is skipped → 'hit' at col 4
        assert_eq!(st.cursor.col, 4, "case-insensitive skips cursor match");
        assert_eq!(st.search.as_ref().unwrap().total, 24, "2 matches x 12 rows");
        // uppercase query is case-sensitive → only 'HIT' at col 0 matches
        let (mut env2, mut st2) = entry(
            (0..12)
                .map(|_| Some(row_of("HIT hit", false, false)))
                .collect(),
            CopyCursor { row: 0, col: 0 },
            7,
        );
        copy_mode_key(&mut st2, &k('/'), &mut env2).unwrap();
        for c in "HIT".chars() {
            copy_mode_key(&mut st2, &k(c), &mut env2).unwrap();
        }
        copy_mode_key(&mut st2, &kn("Enter"), &mut env2).unwrap();
        // the only 'HIT' starts at the cursor → strict origin wraps to it
        assert_eq!(st2.cursor.col, 0);
        assert_eq!(st2.search.as_ref().unwrap().total, 12, "1 match x 12 rows");
        copy_mode_key(&mut st2, &k('n'), &mut env2).unwrap();
        // no second 'HIT' → wraps to first
        assert_eq!(st2.cursor.col, 0);
    }

    #[test]
    fn n_and_shift_n_repeat_search() {
        // rows with 'hit' at a known column
        let data: Vec<_> = (0..12)
            .map(|i| {
                let t = format!("{:0>4}hit", i);
                Some(row_of(&t, false, false))
            })
            .collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 0 }, 7);
        copy_mode_key(&mut st, &k('/'), &mut env).unwrap();
        for c in "hit".chars() {
            copy_mode_key(&mut st, &k(c), &mut env).unwrap();
        }
        copy_mode_key(&mut st, &kn("Enter"), &mut env).unwrap();
        let first_row = st.cursor.row;
        copy_mode_key(&mut st, &k('n'), &mut env).unwrap();
        assert!(
            st.cursor.row > first_row || st.search.as_ref().unwrap().current_global > 0,
            "n advances to the next match"
        );
        copy_mode_key(&mut st, &k('N'), &mut env).unwrap();
        assert_eq!(st.cursor.row, first_row, "N reverses back");
    }

    #[test]
    fn repeated_shift_n_keeps_submitted_direction() {
        // herdr never rewrites `search_direction` on repeat: `N`
        // computes the reverse per-key, so N,N walks backward twice —
        // it must not flip back to forward on the second press.
        let data: Vec<_> = [
            "foo a", "x", "foo b", "x", "foo c", "", "", "", "", "", "", "",
        ]
        .iter()
        .map(|t| Some(row_of(t, false, false)))
        .collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 0 }, 7);
        copy_mode_key(&mut st, &k('/'), &mut env).unwrap();
        for c in "foo".chars() {
            copy_mode_key(&mut st, &k(c), &mut env).unwrap();
        }
        copy_mode_key(&mut st, &kn("Enter"), &mut env).unwrap();
        assert_eq!(st.cursor.row, 2, "forward → first match after origin");
        copy_mode_key(&mut st, &k('N'), &mut env).unwrap();
        assert_eq!(st.cursor.row, 0, "N → backward to row 0");
        copy_mode_key(&mut st, &k('N'), &mut env).unwrap();
        assert_eq!(st.cursor.row, 4, "N again stays backward → wraps to last");
        copy_mode_key(&mut st, &k('n'), &mut env).unwrap();
        assert_eq!(st.cursor.row, 0, "n uses submitted forward → wraps to first");
    }

    #[test]
    fn selection_char_and_line_ranges() {
        let data: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(data.clone(), CopyCursor { row: 6, col: 1 }, 0);
        copy_mode_key(&mut st, &k('v'), &mut env).unwrap();
        copy_mode_key(&mut st, &k('l'), &mut env).unwrap();
        copy_mode_key(&mut st, &k('l'), &mut env).unwrap();
        let r = copy_selection_range(&st, &env).unwrap();
        assert_eq!(r.start.y, 6);
        assert_eq!(r.end.y, 6);
        assert_eq!(r.end.x, 3);
        // yank range equals selection range
        assert_eq!(copy_range(&st, &env), Some(r));

        // line selection
        let (mut env2, mut st2) = entry(data, CopyCursor { row: 6, col: 3 }, 0);
        copy_mode_key(&mut st2, &k('V'), &mut env2).unwrap();
        copy_mode_key(&mut st2, &k('j'), &mut env2).unwrap();
        let r2 = copy_selection_range(&st2, &env2).unwrap();
        assert_eq!(r2.start.y, 6);
        assert_eq!(r2.end.y, 7);
        assert_eq!(r2.start.x, 0);
        assert_eq!(r2.end.x, COLS as u16 - 1);
    }

    #[test]
    fn yank_falls_back_to_current_search_match() {
        let data: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("{:0>4}hit", i), false, false)))
            .collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 0 }, 7);
        copy_mode_key(&mut st, &k('/'), &mut env).unwrap();
        for c in "hit".chars() {
            copy_mode_key(&mut st, &k(c), &mut env).unwrap();
        }
        copy_mode_key(&mut st, &kn("Enter"), &mut env).unwrap();
        assert!(st.selection.is_none());
        let r = copy_range(&st, &env).unwrap();
        assert_eq!(r.start.y, st.cursor.row);
        assert_eq!(r.end.x, r.start.x + 2);
    }

    #[test]
    fn exit_contract_q_y_enter_and_esc_dirty() {
        let data: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(data.clone(), CopyCursor { row: 6, col: 0 }, 0);
        assert_eq!(
            copy_mode_key(&mut st, &k('q'), &mut env).unwrap(),
            CopyEffect::Exit { copy: false }
        );
        let (mut env, mut st) = entry(data.clone(), CopyCursor { row: 6, col: 0 }, 0);
        assert_eq!(
            copy_mode_key(&mut st, &k('y'), &mut env).unwrap(),
            CopyEffect::Exit { copy: true }
        );
        let (mut env, mut st) = entry(data.clone(), CopyCursor { row: 6, col: 0 }, 0);
        assert_eq!(
            copy_mode_key(&mut st, &kn("Enter"), &mut env).unwrap(),
            CopyEffect::Exit { copy: true }
        );
        // Esc with dirty selection clears first, then exits
        let (mut env, mut st) = entry(data, CopyCursor { row: 6, col: 0 }, 0);
        copy_mode_key(&mut st, &k('v'), &mut env).unwrap();
        assert_eq!(
            copy_mode_key(&mut st, &kn("Escape"), &mut env).unwrap(),
            CopyEffect::Repaint
        );
        assert!(st.selection.is_none());
        assert_eq!(
            copy_mode_key(&mut st, &kn("Escape"), &mut env).unwrap(),
            CopyEffect::Exit { copy: false }
        );
    }

    #[test]
    fn unrecognized_keys_are_swallowed() {
        let data: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 6, col: 0 }, 0);
        let before = st.cursor;
        for key in [k('z'), kn("F1"), kc('x'), kn("Tab")] {
            assert_eq!(
                copy_mode_key(&mut st, &key, &mut env).unwrap(),
                CopyEffect::None
            );
        }
        assert_eq!(st.cursor, before);
    }

    #[test]
    fn search_prompt_edits_text_and_cancels() {
        let data: Vec<_> = (0..12).map(|_| Some(row_of("abc", false, false))).collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 0, col: 0 }, 7);
        copy_mode_key(&mut st, &k('/'), &mut env).unwrap();
        assert!(st.search_prompt.is_some());
        for c in "ab".chars() {
            copy_mode_key(&mut st, &k(c), &mut env).unwrap();
        }
        copy_mode_key(&mut st, &kn("Backspace"), &mut env).unwrap();
        copy_mode_key(&mut st, &k('c'), &mut env).unwrap();
        let p = st.search_prompt.as_ref().unwrap();
        assert_eq!(p.text, "ac");
        assert_eq!(p.cursor, 2);
        copy_mode_key(&mut st, &kn("Escape"), &mut env).unwrap();
        assert!(st.search_prompt.is_none());
        assert!(st.search.is_none());
    }

    #[test]
    fn invalidate_copy_state_drops_selection_search_and_normalizes() {
        let data: Vec<_> = (0..12)
            .map(|i| Some(row_of(&format!("r{i}"), false, false)))
            .collect();
        let (mut env, mut st) = entry(data, CopyCursor { row: 6, col: 2 }, 0);
        copy_mode_key(&mut st, &k('v'), &mut env).unwrap();
        st.cursor = CopyCursor { row: 99, col: 99 };
        invalidate_copy_state(&env, &mut st);
        assert!(st.selection.is_none());
        assert!(st.search.is_none());
        expect_cursor(&st, 11, COLS - 1);
    }

    /// Fake tracked-grid-ref engine for [`CopyRowAnchors`]: kept rows carry
    /// stable ids; `prune` removes the oldest ids (every y shifts),
    /// `push` appends new rows, `clear_ids` discards everything — the same
    /// lifecycle the real `ghostty_tracked_grid_ref_*` ABI exposes.
    struct AnchorFake {
        inner: FakeEnv,
        ids: Vec<usize>,
        pins: std::collections::HashMap<usize, usize>,
        next_handle: usize,
        next_id: usize,
    }

    impl AnchorFake {
        fn new(rows: u32) -> Self {
            let data: Vec<Option<TextRow>> = (0..rows + ROWS)
                .map(|_| Some(row_of("x", false, false)))
                .collect();
            Self {
                inner: FakeEnv::new(data),
                ids: (0..(rows + ROWS) as usize).collect(),
                pins: std::collections::HashMap::new(),
                next_handle: 1,
                next_id: rows as usize + ROWS as usize,
            }
        }
        fn push(&mut self, n: usize) {
            for _ in 0..n {
                self.ids.push(self.next_id);
                self.next_id += 1;
                self.inner.data.push(Some(row_of("x", false, false)));
            }
            self.inner.max_offset = self.ids.len() as u32 - ROWS;
        }
        fn prune(&mut self, n: usize) {
            self.ids.drain(0..n.min(self.ids.len()));
            self.inner.data.drain(0..n.min(self.inner.data.len()));
            self.inner.max_offset = self.ids.len() as u32 - ROWS;
        }
        fn clear_ids(&mut self) {
            self.ids.clear();
            self.inner.data.clear();
            self.inner.max_offset = 0;
        }
    }

    impl CopyModeEnv for AnchorFake {
        fn cols(&self) -> u32 { self.inner.cols() }
        fn rows(&self) -> u32 { self.inner.rows() }
        fn max_offset(&self) -> u32 { self.inner.max_offset() }
        fn text_rows(&mut self, s: u32, e: u32) -> Result<Vec<Option<TextRow>>, String> {
            self.inner.text_rows(s, e)
        }
        fn text_of(&mut self, r: ScreenRange) -> Result<String, String> {
            self.inner.text_of(r)
        }
    }

    impl CopyRowTrack for AnchorFake {
        fn track_row(&mut self, y: u32) -> Result<Option<usize>, String> {
            match self.ids.get(y as usize) {
                Some(&id) => {
                    let h = self.next_handle;
                    self.next_handle += 1;
                    self.pins.insert(h, id);
                    Ok(Some(h))
                }
                None => Ok(None),
            }
        }
        fn tracked_row_y(&mut self, handle: usize) -> Result<Option<u32>, String> {
            let Some(&id) = self.pins.get(&handle) else { return Ok(None) };
            Ok(self.ids.iter().position(|&i| i == id).map(|p| p as u32))
        }
        fn set_tracked_row(&mut self, handle: usize, y: u32) -> Result<bool, String> {
            match (self.pins.get(&handle).copied(), self.ids.get(y as usize).copied()) {
                (Some(_), Some(id)) => {
                    self.pins.insert(handle, id);
                    Ok(true)
                }
                _ => Ok(false),
            }
        }
        fn free_tracked_row(&mut self, handle: usize) {
            self.pins.remove(&handle);
        }
    }

    fn anchor_state(fake: &AnchorFake, cursor: CopyCursor) -> CopyModeState {
        create_copy_mode(
            fake,
            CopyModeEntry {
                cursor,
                offset_from_bottom: 0,
                alternate_screen: false,
            },
        )
    }

    #[test]
    fn anchors_remap_rows_on_prune_and_keep_components_alive() {
        let mut fake = AnchorFake::new(12);
        let mut st = anchor_state(&fake, CopyCursor { row: 8, col: 2 });
        let mut anchors = CopyRowAnchors::new();
        anchors.sync(&mut fake, &st).unwrap();
        // selection anchor at row 4
        st.selection = Some(CopySelection::Char {
            anchor: CopyCursor { row: 4, col: 1 },
        });
        anchors.sync(&mut fake, &st).unwrap();
        // prune 3 oldest rows — every kept y shifts down by 3
        fake.prune(3);
        let changed = anchors.reconcile(&mut fake, &mut st).unwrap();
        assert!(changed);
        assert_eq!(st.cursor.row, 5);
        assert_eq!(
            st.selection,
            Some(CopySelection::Char {
                anchor: CopyCursor { row: 1, col: 1 }
            })
        );
        // growth does not move surviving rows
        fake.push(4);
        let changed = anchors.reconcile(&mut fake, &mut st).unwrap();
        assert!(!changed);
        assert_eq!(st.cursor.row, 5);
    }

    #[test]
    fn anchors_drop_only_the_component_whose_row_was_discarded() {
        let mut fake = AnchorFake::new(12);
        let mut st = anchor_state(&fake, CopyCursor { row: 8, col: 0 });
        let mut anchors = CopyRowAnchors::new();
        anchors.sync(&mut fake, &st).unwrap();
        // selection anchored on the OLDEST row (y=0); cursor stays at 8
        st.selection = Some(CopySelection::Char {
            anchor: CopyCursor { row: 0, col: 0 },
        });
        anchors.sync(&mut fake, &st).unwrap();
        fake.prune(1); // row 0 discarded; rows 1.. shift down
        let changed = anchors.reconcile(&mut fake, &mut st).unwrap();
        assert!(changed);
        assert!(st.selection.is_none(), "discarded anchor must drop selection");
        assert_eq!(st.cursor.row, 7, "cursor row survives the prune");
    }

    #[test]
    fn anchors_drop_whole_search_when_a_match_endpoint_is_discarded() {
        let mut fake = AnchorFake::new(12);
        let mut st = anchor_state(&fake, CopyCursor { row: 8, col: 0 });
        let mut anchors = CopyRowAnchors::new();
        anchors.sync(&mut fake, &st).unwrap();
        st.search = Some(CopySearchState {
            query: "x".into(),
            direction: CopyDirection::Forward,
            matches: vec![
                CopySearchMatch {
                    start: CopyCursor { row: 0, col: 0 },
                    end: CopyCursor { row: 0, col: 3 },
                },
                CopySearchMatch {
                    start: CopyCursor { row: 6, col: 0 },
                    end: CopyCursor { row: 6, col: 3 },
                },
            ],
            current: 1,
            current_global: 1,
            total: 2,
        });
        anchors.sync(&mut fake, &st).unwrap();
        fake.prune(1); // match 0's rows discarded
        let changed = anchors.reconcile(&mut fake, &mut st).unwrap();
        assert!(changed);
        assert!(st.search.is_none(), "any dead endpoint drops the search window");
        assert_eq!(st.cursor.row, 7);
    }

    #[test]
    fn anchors_repoint_cursor_when_state_row_moves() {
        let mut fake = AnchorFake::new(12);
        let mut st = anchor_state(&fake, CopyCursor { row: 8, col: 0 });
        let mut anchors = CopyRowAnchors::new();
        anchors.sync(&mut fake, &st).unwrap();
        st.cursor.row = 3; // user moved the cursor — pin must follow
        anchors.sync(&mut fake, &st).unwrap();
        fake.prune(1);
        anchors.reconcile(&mut fake, &mut st).unwrap();
        assert_eq!(st.cursor.row, 2);
    }

}

// ---------------------------------------------------------------------------
// Host controller — owns the mode state + tracked-row anchors for one
// mounted surface and translates model effects into host actions. Shared
// by every leg (ui-cpui, herdr-ui); the host still owns key capture,
// overlay painting, cursor suppression and the clipboard write.
// ---------------------------------------------------------------------------

use crate::SessionProvider;

/// Terminal cell dimensions the host measured for this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbackDims {
    pub cols: u32,
    pub rows: u32,
}

/// What the host must do after a controller call.
#[derive(Debug, Clone, PartialEq)]
pub enum ScrollbackEvent {
    /// apply `SurfaceCore::scroll_to(rows_above_bottom)` — the model's
    /// `offset_from_bottom` maps 1:1 onto rows-above-bottom.
    Scroll { rows_above_bottom: i64 },
    /// overlay/state changed — repaint
    Repaint,
    /// mode exited. `yank` is the absolute kept-row range whose canonical
    /// `text_of` the host copies (selection wins, else current search
    /// match — herdr `exit_copy_mode`); `None` for a plain exit.
    Exit { yank: Option<ScreenRange> },
}

/// Overlay data for one frame — absolute kept-row coordinates; the
/// renderer maps them through the engine `viewport_top` exactly like
/// selection/search washes (issue #436 shift already handled there).
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollbackSnapshot {
    /// copy cursor cell (absolute kept row)
    pub cursor: CopyCursor,
    /// first visible absolute kept row
    pub viewport_top: u32,
    /// char/line selection range, when active
    pub selection: Option<ScreenRange>,
    /// search state for dim/all-match + current-match rendering
    pub search: Option<ScrollbackSearchView>,
    /// open search prompt (text + char-index cursor + direction)
    pub prompt: Option<ScrollbackPromptView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScrollbackSearchView {
    pub query: String,
    pub direction: CopyDirection,
    /// every window match; `current` marks the bright one
    pub matches: Vec<(CopySearchMatch, bool)>,
    /// index within the retained window — for the bright-match flag
    pub current: i64,
    /// index across ALL matches — the `n/total` status shows this,
    /// not the window-local `current` (windows cap at 1024)
    pub current_global: i64,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScrollbackPromptView {
    pub text: String,
    pub cursor: usize,
    pub direction: CopyDirection,
}

/// `CopyModeEnv` over a [`SessionProvider`] — the engine adapter every
/// leg shares. `text_rows` is uncached: the model's windowed scans are
/// already bounded (≤1024 rows for search, ≤64-row doubling for word
/// motions) and the engine answers them directly.
struct ProviderEnv<'a, P: SessionProvider> {
    provider: &'a mut P,
    dims: ScrollbackDims,
    /// cached at construction — `with_session` needs `&mut`, which a
    /// `&self` env method cannot vend; scrollback cannot change while a
    /// single model call runs.
    max_offset: u32,
}

impl<'a, P: SessionProvider> ProviderEnv<'a, P> {
    fn new(provider: &'a mut P, dims: ScrollbackDims) -> Self {
        let max_offset = provider
            .with_session(|s| s.history().map(|h| h.scrollback))
            .unwrap_or(0);
        Self {
            provider,
            dims,
            max_offset,
        }
    }
}

impl<P: SessionProvider> CopyModeEnv for ProviderEnv<'_, P> {
    fn cols(&self) -> u32 {
        self.dims.cols
    }
    fn rows(&self) -> u32 {
        self.dims.rows
    }
    fn max_offset(&self) -> u32 {
        self.max_offset
    }
    fn text_rows(&mut self, start_y: u32, end_y: u32) -> Result<Vec<Option<TextRow>>, String> {
        self.provider.with_session(|s| s.text_rows(start_y, end_y))
    }
    fn text_of(&mut self, range: ScreenRange) -> Result<String, String> {
        self.provider.with_session(|s| s.text_of(range))
    }
}

impl<P: SessionProvider> CopyRowTrack for ProviderEnv<'_, P> {
    fn track_row(&mut self, y: u32) -> Result<Option<usize>, String> {
        self.provider
            .with_session(|s| s.track_row(y).map(|o| o.map(|h| h as usize)))
    }
    fn tracked_row_y(&mut self, handle: usize) -> Result<Option<u32>, String> {
        self.provider.with_session(|s| {
            s.tracked_row_y(handle as terminal_core::ffi::Handle)
        })
    }
    fn set_tracked_row(&mut self, handle: usize, y: u32) -> Result<bool, String> {
        self.provider.with_session(|s| {
            s.set_tracked_row(handle as terminal_core::ffi::Handle, y)
        })
    }
    fn free_tracked_row(&mut self, handle: usize) {
        self.provider
            .with_session(|s| s.free_tracked_row(handle as terminal_core::ffi::Handle));
    }
}

/// Per-surface copy-mode controller. Not `Send`-bound beyond the
/// provider it borrows per call — state itself is plain data.
pub struct ScrollbackMode {
    state: Option<CopyModeState>,
    /// tracked grid refs pinning every row the state references —
    /// deterministic remap on scrollback growth/prune, component drop
    /// on discard (issue #1265; replaces the sampled fingerprint)
    anchors: CopyRowAnchors,
    /// geometry the mode was entered under — any change invalidates the
    /// coordinate space itself (cols/rows/alt-screen)
    geometry: Option<ScrollbackGeometry>,
    // Snapshot repaints can overwrite a pinned row without moving its grid ref.
    snapshot_yank: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScrollbackGeometry {
    cols: u32,
    rows: u32,
    alt_screen: bool,
}

impl Default for ScrollbackMode {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrollbackMode {
    pub fn new() -> Self {
        Self {
            state: None,
            anchors: CopyRowAnchors::new(),
            geometry: None,
            snapshot_yank: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.state.is_some()
    }

    /// Current state for hosts that need cursor/search detail beyond
    /// the snapshot (tests, diagnostics).
    pub fn state(&self) -> Option<&CopyModeState> {
        self.state.as_ref()
    }

    fn history<P: SessionProvider>(provider: &mut P) -> Result<(u32, u64, u64, bool), String> {
        provider.with_session(|s| {
            let h = s.history()?;
            let alt = s.modes()?.alt_screen;
            Ok((h.scrollback, h.total, h.viewport_top, alt))
        })
    }

    /// Mirror of the TS `CopyModeHost::reconcile`: refresh `max_offset`
    /// and sync `offset_from_bottom` to the engine's actual viewport,
    /// resolve every tracked row pin into the state's current
    /// coordinates — deterministic remap on growth/prune, component drop
    /// on discard. Geometry change invalidates outright. Returns whether
    /// visible state changed.
    pub fn reconcile<P: SessionProvider>(
        &mut self,
        provider: &mut P,
        dims: ScrollbackDims,
    ) -> Result<bool, String> {
        if self.state.is_none() {
            return Ok(false);
        }
        let (scrollback, _total, viewport_top, alt) = Self::history(provider)?;
        let mut changed = false;
        let st = self.state.as_mut().expect("checked above");
        let mut env = ProviderEnv::new(&mut *provider, dims);
        let geo = ScrollbackGeometry {
            cols: dims.cols,
            rows: dims.rows,
            alt_screen: alt,
        };
        if self.geometry.is_some_and(|g| g != geo) {
            invalidate_copy_state(&env, st);
            self.anchors.clear(&mut env);
            // re-pin the post-invalidate rows immediately so the cursor
            // is tracked even before the next key-driven sync
            self.anchors.sync(&mut env, st)?;
            changed = true;
        }
        self.geometry = Some(geo);
        st.max_offset = scrollback;
        let off = scrollback.saturating_sub(viewport_top.min(u64::from(scrollback)) as u32);
        if st.offset_from_bottom != off {
            st.offset_from_bottom = off;
            changed = true;
        }
        if self.anchors.reconcile(&mut env, st)? {
            changed = true;
        }
        if let Some(expected) = self.snapshot_yank.as_ref() {
            let current = copy_range(st, &env).map(|range| env.text_of(range)).transpose()?;
            if current.as_ref() != Some(expected) {
                invalidate_copy_state(&env, st);
                self.anchors.sync(&mut env, st)?;
                self.snapshot_yank = None;
                changed = true;
            }
        }
        Ok(changed)
    }

    /// herdr `enter_copy_mode`: entry cursor is the visible engine
    /// cursor's kept row, else the viewport's bottom row at col 0;
    /// `offset_from_bottom` mirrors the engine viewport exactly.
    pub fn enter<P: SessionProvider>(
        &mut self,
        provider: &mut P,
        dims: ScrollbackDims,
    ) -> Result<(), String> {
        self.snapshot_yank = None;
        let (scrollback, _total, viewport_top, alt) = Self::history(provider)?;
        let vtop = viewport_top.min(u64::from(scrollback)) as u32;
        let offset_from_bottom = scrollback.saturating_sub(vtop);
        let cursor = provider.with_session(|s| -> Result<CopyCursor, String> {
            let cur = s.cursor_state()?;
            if cur.visible {
                Ok(CopyCursor {
                    row: vtop + u32::from(cur.y),
                    col: u32::from(cur.x),
                })
            } else {
                Ok(CopyCursor {
                    row: vtop + dims.rows.saturating_sub(1),
                    col: 0,
                })
            }
        })?;
        self.geometry = Some(ScrollbackGeometry {
            cols: dims.cols,
            rows: dims.rows,
            alt_screen: alt,
        });
        let mut env = ProviderEnv::new(&mut *provider, dims);
        self.state = Some(create_copy_mode(
            &env,
            CopyModeEntry {
                cursor,
                offset_from_bottom,
                alternate_screen: alt,
            },
        ));
        if let Some(st) = self.state.as_ref() {
            self.anchors.sync(&mut env, st)?;
        }
        Ok(())
    }

    /// Route one key through the model. The caller has already decided
    /// the pane is in copy mode; every key is swallowed (modal contract)
    /// — unrecognized ones return only a possible `Repaint`.
    pub fn key<P: SessionProvider>(
        &mut self,
        provider: &mut P,
        dims: ScrollbackDims,
        key: &CopyKey,
    ) -> Result<Vec<ScrollbackEvent>, String> {
        let mut events = Vec::new();
        if self.reconcile(provider, dims)? {
            events.push(ScrollbackEvent::Repaint);
        }
        let Some(st) = self.state.as_mut() else {
            return Ok(events);
        };
        let mut env = ProviderEnv::new(&mut *provider, dims);
        let effect = copy_mode_key(st, key, &mut env)?;
        self.anchors.sync(&mut env, st)?;
        self.snapshot_yank = if st.max_offset == 0 && !matches!(effect, CopyEffect::Exit { .. }) {
            copy_range(st, &env).map(|range| env.text_of(range)).transpose()?
        } else {
            None
        };
        match effect {
            CopyEffect::Exit { copy } => {
                let yank = if copy { copy_range(st, &env) } else { None };
                let restore = st.entry_offset_from_bottom;
                self.state = None;
                self.anchors.clear(&mut env);
                self.geometry = None;
                events.push(ScrollbackEvent::Scroll {
                    rows_above_bottom: i64::from(restore),
                });
                events.push(ScrollbackEvent::Exit { yank });
            }
            CopyEffect::Scroll { offset_from_bottom } => {
                events.push(ScrollbackEvent::Scroll {
                    rows_above_bottom: i64::from(offset_from_bottom),
                });
                events.push(ScrollbackEvent::Repaint);
            }
            CopyEffect::Repaint => events.push(ScrollbackEvent::Repaint),
            CopyEffect::None => {}
        }
        Ok(events)
    }

    /// Non-key update path (attach output, wheel, resize): reconcile and
    /// report whether the overlay must repaint. The host calls this once
    /// per frame while the mode is active.
    pub fn reconcile_frame<P: SessionProvider>(
        &mut self,
        provider: &mut P,
        dims: ScrollbackDims,
    ) -> Result<bool, String> {
        self.reconcile(provider, dims)
    }

    /// Overlay snapshot for the current frame, `None` when inactive.
    pub fn snapshot<P: SessionProvider>(
        &mut self,
        provider: &mut P,
        dims: ScrollbackDims,
    ) -> Result<Option<ScrollbackSnapshot>, String> {
        let Some(st) = self.state.as_ref() else {
            return Ok(None);
        };
        let env = ProviderEnv::new(&mut *provider, dims);
        let selection = copy_selection_range(st, &env);
        let search = st.search.as_ref().map(|s| ScrollbackSearchView {
            query: s.query.clone(),
            direction: s.direction,
            matches: s
                .matches
                .iter()
                .enumerate()
                .map(|(i, m)| (*m, s.current >= 0 && i == s.current as usize))
                .collect(),
            current: s.current,
            current_global: s.current_global,
            total: s.total,
        });
        let prompt = st.search_prompt.as_ref().map(|p| ScrollbackPromptView {
            text: p.text.clone(),
            cursor: p.cursor,
            direction: p.direction,
        });
        Ok(Some(ScrollbackSnapshot {
            cursor: st.cursor,
            viewport_top: copy_viewport_top(st),
            selection,
            search,
            prompt,
        }))
    }

    /// Resolve a yank range to canonical selection text — the host's
    /// clipboard write consumes this (never fabricates text).
    pub fn yank_text<P: SessionProvider>(
        &mut self,
        provider: &mut P,
        range: ScreenRange,
    ) -> Result<String, String> {
        provider.with_session(|s| s.text_of(range))
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use terminal_core::{GhosttySession, SessionOptions};

    fn session(cols: u16, rows: u16) -> GhosttySession {
        GhosttySession::new(SessionOptions {
            cols,
            rows,
            ..Default::default()
        })
        .unwrap()
    }

    fn dims(cols: u32, rows: u32) -> ScrollbackDims {
        ScrollbackDims { cols, rows }
    }

    #[test]
    fn enter_key_exit_roundtrip_on_real_engine() {
        let mut s = session(20, 6);
        let mut sb = ScrollbackMode::new();
        let d = dims(20, 6);
        // fill scrollback
        for i in 0..40 {
            s.write(format!("line {i:02} payload\r\n").as_bytes())
                .unwrap();
        }
        let h = s.history().unwrap();
        assert!(h.scrollback > 0, "expected kept scrollback, got {h:?}");

        sb.enter(&mut s, d).unwrap();
        assert!(sb.is_active());
        let snap = sb.snapshot(&mut s, d).unwrap().unwrap();
        assert!(snap.viewport_top <= snap.cursor.row);
        assert!(snap.cursor.row < h.scrollback + 6);

        // move up a few rows — events must include a Scroll
        let ev = sb.key(&mut s, d, &CopyKey::Char('k')).unwrap();
        assert!(ev
            .iter()
            .any(|e| matches!(e, ScrollbackEvent::Scroll { .. })));
        let snap2 = sb.snapshot(&mut s, d).unwrap().unwrap();
        assert!(snap2.cursor.row < snap.cursor.row || snap2.viewport_top < snap.viewport_top);

        // plain exit restores entry offset and reports no yank
        let mut saw_exit = false;
        for _ in 0..50 {
            let evs = sb.key(&mut s, d, &CopyKey::Char('q')).unwrap();
            for e in evs {
                if let ScrollbackEvent::Exit { yank } = e {
                    assert!(yank.is_none());
                    saw_exit = true;
                }
            }
            if saw_exit {
                break;
            }
        }
        assert!(saw_exit);
        assert!(!sb.is_active());
    }

    #[test]
    fn search_and_yank_fallback_on_real_engine() {
        let mut s = session(20, 6);
        let mut sb = ScrollbackMode::new();
        let d = dims(20, 6);
        for i in 0..40 {
            s.write(format!("alpha {i:02}\r\nbeta line\r\n").as_bytes())
                .unwrap();
        }
        sb.enter(&mut s, d).unwrap();
        // /beta Enter — every "beta line" row matches
        sb.key(&mut s, d, &CopyKey::Char('/')).unwrap();
        for c in "beta".chars() {
            sb.key(&mut s, d, &CopyKey::Char(c)).unwrap();
        }
        let evs = sb.key(&mut s, d, &CopyKey::Named("Enter")).unwrap();
        assert!(evs
            .iter()
            .all(|e| !matches!(e, ScrollbackEvent::Exit { .. })));
        let snap = sb.snapshot(&mut s, d).unwrap().unwrap();
        let search = snap.search.expect("search state");
        assert!(search.total > 0);
        assert!(search.matches.iter().any(|(_, cur)| *cur));

        // y exits with the current search match as yank range
        let mut yank = None;
        for e in sb.key(&mut s, d, &CopyKey::Char('y')).unwrap() {
            if let ScrollbackEvent::Exit { yank: y } = e {
                yank = y;
            }
        }
        let range = yank.expect("yank range");
        let text = sb.yank_text(&mut s, range).unwrap();
        assert!(text.contains("beta"), "yank text was {text:?}");
        assert!(!sb.is_active());
    }

    #[test]
    fn reconcile_remaps_on_growth_and_drops_on_discard() {
        let mut s = session(20, 6);
        let mut sb = ScrollbackMode::new();
        let d = dims(20, 6);
        for i in 0..40 {
            s.write(format!("stable {i:02}\r\n").as_bytes()).unwrap();
        }
        sb.enter(&mut s, d).unwrap();
        // move into scrollback and make a selection
        for _ in 0..4 {
            sb.key(&mut s, d, &CopyKey::Char('k')).unwrap();
        }
        sb.key(&mut s, d, &CopyKey::Char('v')).unwrap();
        let cursor_before = sb.state().unwrap().cursor.row;
        assert!(sb.state().unwrap().selection.is_some());
        // scrollback growth: tracked pins resolve to the same rows —
        // selection survives, coordinates may shift
        for i in 0..20 {
            s.write(format!("growth {i:02}\r\n").as_bytes()).unwrap();
        }
        sb.reconcile_frame(&mut s, d).unwrap();
        assert!(sb.state().unwrap().selection.is_some());
        // scrollback clear discards the pinned pages → selection drops,
        // never remapped onto different text
        s.write(b"\x1b[3J".as_ref()).unwrap();
        sb.reconcile_frame(&mut s, d).unwrap();
        assert!(sb.state().unwrap().selection.is_none());
        // cursor was clamped into the kept range, not left dangling
        assert!(sb.state().unwrap().cursor.row < 6 + s.history().unwrap().scrollback);
        let _ = cursor_before;
    }
}
