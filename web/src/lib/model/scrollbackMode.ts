import type { ScreenRange, TextRow } from "../../../shared/ghostty/engine.ts";

/*
 * Vim-style copy mode (issue #1265) — a client-local port of herdr's
 * copy-mode contract (`src/client/shell/copy_mode.rs`, `src/copy_mode.rs`,
 * `src/pane/terminal.rs` RetainedTextBuffer). Semantic spec:
 * docs/design/terminal-copy-mode.md.
 *
 * Coordinates: `row` is the absolute kept row (0 = oldest retained row,
 * `maxOffset + rows - 1` = bottom of the live screen); `col` is the cell
 * column. The viewport is `offsetFromBottom` ∈ [0, maxOffset] — stable
 * under scrollback growth and top-prune, which is why upstream keys the
 * scroll position to it rather than an absolute row.
 *
 * The module is pure: the host supplies kept-row cells and canonical
 * selection text; the model owns cursor, selection, search and effects.
 */

export interface CopyCursor {
  row: number;
  col: number;
}

export type CopySelection =
  | { kind: "char"; anchor: CopyCursor }
  | { kind: "line"; anchorRow: number };

export interface CopySearchMatch {
  start: CopyCursor;
  end: CopyCursor;
}

export interface CopySearchState {
  query: string;
  direction: "forward" | "backward";
  /** the ≤1024-match window around the current hit (herdr search_matches) */
  matches: CopySearchMatch[];
  /** index into `matches` of the current hit */
  current: number;
  total: number;
  currentGlobal: number;
}

export interface CopyModeState {
  cursor: CopyCursor;
  /** rows above the live screen's bottom edge the viewport sits at */
  offsetFromBottom: number;
  /** captured at entry: kept rows above the screen */
  maxOffset: number;
  /** captured at entry: offset the exit restores (NOT scroll-to-bottom) */
  entryOffsetFromBottom: number;
  alternateScreen: boolean;
  selection: CopySelection | null;
  /** open search prompt (query editor state — cursor is a UTF-16 index) */
  searchPrompt: { text: string; cursor: number; direction: "forward" | "backward" } | null;
  /** submitted search driving n/N and the yank fallback */
  search: CopySearchState | null;
}

/** What the host engine must provide — a thin adapter over
 *  `GhosttySession` kept-row cells + canonical selection text. */
export interface CopyModeEnv {
  /** terminal width in cells */
  cols: number;
  /** viewport height in rows */
  rows: number;
  /** kept rows above the screen (`history().scrollback`) */
  maxOffset: number;
  /** cells of kept rows `[startY, endY)`; `null` for a pruned row */
  textRows(startY: number, endY: number): (TextRow | null)[];
  /** canonical selection text (engine `textOf`) */
  textOf(range: ScreenRange): string;
}

export type CopyKey =
  | { kind: "char"; ch: string }
  | { kind: "named"; name: string }
  | { kind: "ctrl"; ch: string };

export type CopyEffect =
  | { type: "exit"; copy: boolean }
  | { type: "scroll"; offsetFromBottom: number }
  | { type: "repaint" }
  | { type: "none" };

// ---------------------------------------------------------------------------
// RetainedTextBuffer port (herdr src/pane/terminal.rs)
// ---------------------------------------------------------------------------

const WORD_SEPARATORS = "!\"#$%&'()*+,-./:;<=>?@[\\]^`{|}~";
const SEARCH_WINDOW_LIMIT = 1024;
const MOTION_WINDOW = 64;
const PARAGRAPH_SCAN_LIMIT = 1000;

type TextClass = "whitespace" | "separator" | "word";

interface TextAtom {
  point: CopyCursor | null;
  endCol: number;
  class: TextClass;
}

interface TextSpan {
  start: number;
  end: number;
  pointStart: CopyCursor;
  pointEnd: CopyCursor;
}

interface LogicalLine {
  text: string;
  spans: TextSpan[];
}

interface TextBuffer {
  cols: number;
  lines: LogicalLine[];
  atoms: TextAtom[];
}

function textClass(text: string): TextClass {
  const ch = text.charAt(0);
  if (ch === "" || /\s/.test(ch)) return "whitespace";
  if (/^[\x00-\x7f]$/.test(ch) && WORD_SEPARATORS.includes(ch)) return "separator";
  return "word";
}

function isBlankCellText(text: string): boolean {
  for (const ch of text) if (!/\s/.test(ch)) return false;
  return true;
}

/** Build atoms/lines over kept rows `[startRow, endRow)` — row_offset is the
 *  absolute kept row of `startRow`, matching herdr's build(). */
function buildBuffer(
  env: CopyModeEnv,
  startRow: number,
  endRow: number,
  wantLines: boolean,
  wantAtoms: boolean,
): TextBuffer {
  const raw = env.textRows(startRow, endRow);
  const lines: LogicalLine[] = [];
  let line: LogicalLine = { text: "", spans: [] };
  const atoms: TextAtom[] = [];

  for (let i = 0; i < raw.length; i++) {
    const rowIdx = startRow + i;
    const row = raw[i];
    const cells = row?.cells ?? [];
    for (let col = 0; col < cells.length; col++) {
      const cell = cells[col]!;
      if (cell.wide === "SPACER_TAIL") continue;
      if (cell.wide === "SPACER_HEAD") {
        if (wantAtoms) {
          atoms.push({
            point: { row: rowIdx, col },
            endCol: col,
            class: atoms.length ? atoms[atoms.length - 1]!.class : "whitespace",
          });
        }
        continue;
      }
      const width = cell.wide === "WIDE" ? 2 : 1;
      const text = cell.text === "" ? " " : cell.text;
      const start = { row: rowIdx, col };
      const end = { row: rowIdx, col: col + width - 1 };
      if (wantLines) {
        const s = line.text.length;
        line.text += text;
        line.spans.push({ start: s, end: line.text.length, pointStart: start, pointEnd: end });
      }
      if (wantAtoms) atoms.push({ point: start, endCol: end.col, class: textClass(text) });
    }
    if (row?.softWrapped) continue;
    if (wantLines) {
      // trim trailing whitespace, dropping spans wholly past the cut
      let trimmed = line.text.length;
      while (trimmed > 0 && /\s/.test(line.text.charAt(trimmed - 1))) trimmed--;
      while (line.spans.length && line.spans[line.spans.length - 1]!.start >= trimmed) {
        line.spans.pop();
      }
      line.text = line.text.slice(0, trimmed);
      lines.push(line);
      line = { text: "", spans: [] };
    }
    if (wantAtoms) atoms.push({ point: null, endCol: 0, class: "whitespace" });
  }
  if (wantLines && (line.text !== "" || line.spans.length)) lines.push(line);
  return { cols: env.cols, lines, atoms };
}

// ---- atoms → points -------------------------------------------------------

function cmpPoint(a: CopyCursor, b: CopyCursor): number {
  return a.row - b.row || a.col - b.col;
}

function nextPoint(atoms: TextAtom[], index: number): CopyCursor | null {
  for (let i = index; i < atoms.length; i++) {
    const p = atoms[i]!.point;
    if (p) return p;
  }
  return null;
}

function previousPoint(atoms: TextAtom[], index: number): CopyCursor | null {
  for (let i = index; i >= 0; i--) {
    const p = atoms[i]!.point;
    if (p) return p;
  }
  return null;
}

// ---- word motions (herdr next/previous_word_start, next_word_end + big) ---

function wordMotion(
  buffer: TextBuffer,
  row: number,
  col: number,
  motion: "nextStart" | "prevStart" | "nextEnd" | "nextBigStart" | "prevBigStart" | "nextBigEnd",
): CopyCursor | null {
  const atoms = buffer.atoms;
  const current = atoms.findIndex(
    (a) => a.point !== null && a.point.row === row && col >= a.point.col && col <= a.endCol,
  );
  if (current < 0) return null;
  const cls = (i: number) => atoms[i]?.class;
  const isWs = (c: TextClass | undefined) => c === "whitespace";

  const nextWordStart = (): CopyCursor | null => {
    let next = current + 1;
    const cur = cls(current)!;
    if (cur !== "whitespace") {
      while (cls(next) === cur) next++;
    }
    while (isWs(cls(next))) next++;
    return nextPoint(atoms, next);
  };
  const previousWordStart = (): CopyCursor | null => {
    let prev = current - 1;
    if (prev < 0) return null;
    while (isWs(cls(prev))) {
      prev--;
      if (prev < 0) return null;
    }
    const run = cls(prev)!;
    while (prev > 0 && cls(prev - 1) === run) prev--;
    return previousPoint(atoms, prev);
  };
  const nextWordEnd = (): CopyCursor | null => {
    let next = current + 1;
    while (isWs(cls(next))) next++;
    const run = cls(next);
    if (run === undefined) return null;
    while (cls(next + 1) === run) next++;
    return previousPoint(atoms, next);
  };
  const nextBigWordStart = (): CopyCursor | null => {
    let next = current + 1;
    if (cls(current) !== "whitespace") {
      while (cls(next) !== undefined && !isWs(cls(next))) next++;
    }
    while (isWs(cls(next))) next++;
    return nextPoint(atoms, next);
  };
  const previousBigWordStart = (): CopyCursor | null => {
    let prev = current - 1;
    if (prev < 0) return null;
    while (isWs(cls(prev))) {
      prev--;
      if (prev < 0) return null;
    }
    while (prev > 0 && cls(prev - 1) !== undefined && !isWs(cls(prev - 1))) prev--;
    return previousPoint(atoms, prev);
  };
  const nextBigWordEnd = (): CopyCursor | null => {
    let next = current + 1;
    while (isWs(cls(next))) next++;
    if (cls(next) === undefined) return null;
    while (cls(next + 1) !== undefined && !isWs(cls(next + 1))) next++;
    return previousPoint(atoms, next);
  };

  switch (motion) {
    case "nextStart": return nextWordStart();
    case "prevStart": return previousWordStart();
    case "nextEnd": return nextWordEnd();
    case "nextBigStart": return nextBigWordStart();
    case "prevBigStart": return previousBigWordStart();
    case "nextBigEnd": return nextBigWordEnd();
  }
}

/** herdr `word_motion_target`: 64-row window doubling until interior/edge. */
function wordMotionTarget(env: CopyModeEnv, row: number, col: number, motion: Parameters<typeof wordMotion>[3]): CopyCursor | null {
  const total = env.maxOffset + env.rows;
  let window = MOTION_WINDOW;
  for (;;) {
    const backward = motion === "prevStart" || motion === "prevBigStart";
    const startRow = backward ? Math.max(0, row - (window - 1)) : row;
    const endRow = backward ? Math.min(total, row + 1) : Math.min(total, row + window);
    const rows = env.textRows(startRow, endRow);
    const first = rows[0];
    const last = rows[rows.length - 1];
    const startsInContinuation = !!first?.wrapContinuation && startRow > 0;
    const endsInContinuation = !!last?.softWrapped && endRow < total;
    const buffer = buildBuffer(env, startRow, endRow, false, true);
    const target = wordMotion(buffer, row, col, motion);
    // `point_is_final_atom`: the target is the last atom-with-point's start
    const finalAtom = [...buffer.atoms].reverse().find((a) => a.point !== null);
    const fp = finalAtom?.point;
    const isFinal =
      target !== null && fp !== undefined && fp !== null &&
      fp.row === target.row && fp.col === target.col;
    const needsMoreHistory = backward && target !== null && startsInContinuation && target.row === startRow;
    const needsMoreFuture = !backward && (motion === "nextEnd" || motion === "nextBigEnd") &&
      endsInContinuation && isFinal;
    if (target !== null && !needsMoreHistory && !needsMoreFuture) return target;
    const reachedEdge = backward ? startRow === 0 : endRow === total;
    if (reachedEdge) return target;
    window = Math.min(window * 2, total);
  }
}

/** herdr `paragraph_motion_target`: ≤1000 rows to a blank row, col 0. */
function paragraphMotionTarget(env: CopyModeEnv, row: number, direction: -1 | 1): CopyCursor | null {
  const total = env.maxOffset + env.rows;
  const limit = Math.min(total, PARAGRAPH_SCAN_LIMIT);
  for (let d = 1; d < limit; d++) {
    const candidate = direction < 0 ? row - d : row + d;
    if (candidate < 0 || candidate >= total) return null;
    const r = env.textRows(candidate, candidate + 1)[0];
    if (r && r.cells.every((c) => isBlankCellText(c.text))) {
      return { row: candidate, col: 0 };
    }
    if (!r) return null;
  }
  return null;
}

// ---- first/last non-blank (herdr copy_mode.rs, cell-width aware) -----------

function firstNonBlankCol(env: CopyModeEnv, row: number): number {
  const r = env.textRows(row, row + 1)[0];
  if (!r) return 0;
  for (let col = 0; col < r.cells.length; col++) {
    const c = r.cells[col]!;
    if (c.wide === "SPACER_TAIL") continue;
    if (!isBlankCellText(c.text)) return col;
  }
  return 0;
}

function lastCharacterCol(env: CopyModeEnv, row: number): number {
  const r = env.textRows(row, row + 1)[0];
  if (!r) return 0;
  let last = -1;
  for (let col = 0; col < r.cells.length; col++) {
    const c = r.cells[col]!;
    if (c.wide === "SPACER_TAIL" || c.wide === "SPACER_HEAD") continue;
    if (!isBlankCellText(c.text)) last = col;
  }
  return last >= 0 ? Math.min(last, env.cols - 1) : 0;
}

// ---- reveal / clamps --------------------------------------------------------

function totalRows(env: CopyModeEnv): number {
  return env.maxOffset + env.rows;
}

function lastRow(env: CopyModeEnv): number {
  return totalRows(env) - 1;
}

function clamp(n: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, n));
}

/** herdr `reveal_copy_cursor`: scroll only when the cursor leaves the
 *  viewport; `reserveModeBar` keeps one row for the mode bar (search hits). */
function reveal(env: CopyModeEnv, st: CopyModeState, reserveModeBar: boolean): void {
  const viewportTop = env.maxOffset - st.offsetFromBottom;
  const maxCursorRow = env.rows - (reserveModeBar ? 2 : 1);
  const bottom = viewportTop + Math.max(0, maxCursorRow);
  let desired = viewportTop;
  if (st.cursor.row < viewportTop) desired = st.cursor.row;
  else if (st.cursor.row > bottom) desired = st.cursor.row - Math.max(0, maxCursorRow);
  const offset = env.maxOffset - desired;
  if (offset !== st.offsetFromBottom) st.offsetFromBottom = clamp(offset, 0, env.maxOffset);
}

function clampCursor(env: CopyModeEnv, c: CopyCursor): CopyCursor {
  return {
    row: clamp(c.row, 0, lastRow(env)),
    col: clamp(c.col, 0, env.cols - 1),
  };
}

function syncSelection(st: CopyModeState) {
  // selection range is derived lazily by copySelectionRange — nothing to do
  void st;
}

// ---- search (herdr RetainedTextBuffer::search_window) -----------------------

function smartCase(query: string): boolean {
  // any uppercase char -> case sensitive
  for (const ch of query) if (ch !== ch.toLowerCase() && ch === ch.toUpperCase()) return true;
  return false;
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/** Case-insensitive matching must keep ORIGINAL string indices — lowercasing
 *  the haystack can change lengths (e.g. U+0130), breaking span mapping.
 *  A `iu` regex reports indices into the source text directly. */
function allMatches(line: LogicalLine, query: string, sensitive: boolean): { s: number; e: number }[] {
  const out: { s: number; e: number }[] = [];
  if (query === "") return out;
  let re: RegExp;
  try {
    re = new RegExp(escapeRegExp(query), sensitive ? "gu" : "giu");
  } catch {
    return out;
  }
  for (const m of line.text.matchAll(re)) {
    out.push({ s: m.index, e: m.index + m[0].length });
  }
  return out;
}

function searchWindow(
  env: CopyModeEnv,
  query: string,
  direction: "forward" | "backward",
  cursor: CopyCursor,
  previous: CopySearchMatch | null,
): { matches: CopySearchMatch[]; current: number; total: number; currentGlobal: number } | null {
  if (query === "") return null;
  const sensitive = smartCase(query);
  const buffer = buildBuffer(env, 0, totalRows(env), true, false);

  // map a logical-line text span to cell points (boundaries must land on
  // atom edges, like herdr's binary_search_by_key on byte offsets)
  const toMatch = (line: LogicalLine, s: number, e: number): CopySearchMatch | null => {
    const startSpan = line.spans.find((sp) => sp.start === s);
    const endSpan = line.spans.find((sp) => sp.end === e);
    if (!startSpan || !endSpan) return null;
    return { start: { ...startSpan.pointStart }, end: { ...endSpan.pointEnd } };
  };

  const origin: CopyCursor = previous
    ? direction === "forward" ? { ...previous.end } : { ...previous.start }
    : cursor;

  interface Hit { match: CopySearchMatch }
  const hits: Hit[] = [];
  for (const line of buffer.lines) {
    for (const m of allMatches(line, query, sensitive)) {
      const match = toMatch(line, m.s, m.e);
      if (match) hits.push({ match });
    }
  }
  const total = hits.length;
  if (total === 0) return { matches: [], current: -1, total: 0, currentGlobal: -1 };

  let target = -1;
  if (direction === "forward") {
    for (let i = 0; i < total; i++) {
      if (cmpPoint(hits[i]!.match.start, origin) > 0) { target = i; break; }
    }
    if (target < 0) target = 0;
  } else {
    for (let i = total - 1; i >= 0; i--) {
      if (cmpPoint(hits[i]!.match.end, origin) < 0) { target = i; break; }
    }
    if (target < 0) target = total - 1;
  }

  const retained = Math.min(SEARCH_WINDOW_LIMIT, total);
  const start = Math.min(Math.max(0, target - Math.floor(retained / 2)), total - retained);
  const end = start + retained;
  const matches = hits.slice(start, end).map((h) => h.match);
  return { matches, current: target - start, total, currentGlobal: target };
}

// ---- selection range ---------------------------------------------------------

function selectionRange(st: CopyModeState, env: CopyModeEnv): ScreenRange | null {
  const sel = st.selection;
  if (!sel) return null;
  if (sel.kind === "line") {
    const a = Math.min(sel.anchorRow, st.cursor.row);
    const b = Math.max(sel.anchorRow, st.cursor.row);
    return {
      start: { x: 0, y: a },
      end: { x: env.cols - 1, y: b },
    };
  }
  const a = sel.anchor;
  const c = st.cursor;
  const cmp = cmpPoint(a, c);
  return cmp <= 0
    ? { start: { x: a.col, y: a.row }, end: { x: c.col, y: c.row } }
    : { start: { x: c.col, y: c.row }, end: { x: a.col, y: a.row } };
}

export function copySelectionRange(st: CopyModeState, env: CopyModeEnv): ScreenRange | null {
  return selectionRange(st, env);
}

/** The range exit-with-copy should yank: the live selection wins; with no
 *  selection the current search match is the fallback (herdr exit_copy_mode). */
export function copyRange(st: CopyModeState, env: CopyModeEnv): ScreenRange | null {
  const sel = selectionRange(st, env);
  if (sel) return sel;
  const s = st.search;
  if (s && s.current >= 0 && s.current < s.matches.length) {
    const m = s.matches[s.current]!;
    return {
      start: { x: m.start.col, y: m.start.row },
      end: { x: m.end.col, y: m.end.row },
    };
  }
  return null;
}

// ---- state construction ------------------------------------------------------

export interface CopyModeEntry {
  cursor: CopyCursor;
  offsetFromBottom: number;
  alternateScreen: boolean;
}

export function createCopyMode(env: CopyModeEnv, entry: CopyModeEntry): CopyModeState {
  return {
    cursor: clampCursor(env, entry.cursor),
    offsetFromBottom: clamp(entry.offsetFromBottom, 0, env.maxOffset),
    maxOffset: env.maxOffset,
    entryOffsetFromBottom: clamp(entry.offsetFromBottom, 0, env.maxOffset),
    alternateScreen: entry.alternateScreen,
    selection: null,
    searchPrompt: null,
    search: null,
  };
}

/** First visible absolute kept row (derived; the host maps this to the
 *  engine viewport for overlay placement). */
export function copyViewportTop(st: CopyModeState): number {
  return Math.max(0, st.maxOffset - st.offsetFromBottom);
}

// ---- key handling ------------------------------------------------------------

const PAGE_LINES = (env: CopyModeEnv, half: boolean): number => {
  if (env.rows <= 2) return 1;
  return half ? Math.floor(env.rows / 2) : env.rows - 2;
};

function moveCursor(st: CopyModeState, env: CopyModeEnv, dRow: number, dCol: number) {
  st.cursor = clampCursor(env, {
    row: st.cursor.row + dRow,
    col: st.cursor.col + dCol,
  });
}

function movePage(st: CopyModeState, env: CopyModeEnv, direction: -1 | 1, half: boolean) {
  const lines = PAGE_LINES(env, half);
  if (direction < 0) {
    st.cursor.row = Math.max(0, st.cursor.row - lines);
    st.offsetFromBottom = Math.min(env.maxOffset, st.offsetFromBottom + lines);
  } else {
    st.cursor.row = Math.min(lastRow(env), st.cursor.row + lines);
    st.offsetFromBottom = Math.max(0, st.offsetFromBottom - lines);
  }
  st.cursor.col = clamp(st.cursor.col, 0, env.cols - 1);
}

function moveHistory(st: CopyModeState, env: CopyModeEnv, top: boolean) {
  if (top) {
    st.cursor.row = 0;
    st.offsetFromBottom = env.maxOffset;
  } else {
    st.cursor.row = lastRow(env);
    st.offsetFromBottom = 0;
  }
}

function beginSelection(st: CopyModeState, linewise: boolean) {
  st.selection = linewise
    ? { kind: "line", anchorRow: st.cursor.row }
    : { kind: "char", anchor: { ...st.cursor } };
}

function applyMotion(st: CopyModeState, env: CopyModeEnv, target: CopyCursor | null) {
  if (!target) return;
  st.cursor = clampCursor(env, target);
  reveal(env, st, false);
}

function submitSearch(st: CopyModeState, env: CopyModeEnv): CopyEffect {
  const prompt = st.searchPrompt;
  st.searchPrompt = null;
  if (!prompt || prompt.text === "") {
    st.search = null;
    return { type: "repaint" };
  }
  const result = searchWindow(env, prompt.text, prompt.direction, st.cursor, null);
  if (!result || result.total === 0) {
    st.search = result
      ? { query: prompt.text, direction: prompt.direction, matches: [], current: -1, total: 0, currentGlobal: -1 }
      : null;
    return { type: "repaint" };
  }
  const m = result.matches[result.current]!;
  st.search = {
    query: prompt.text,
    direction: prompt.direction,
    matches: result.matches,
    current: result.current,
    total: result.total,
    currentGlobal: result.currentGlobal,
  };
  st.cursor = { ...m.start };
  reveal(env, st, true);
  return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
}

function repeatSearch(st: CopyModeState, env: CopyModeEnv, reverse: boolean): CopyEffect {
  const s = st.search;
  if (!s || s.query === "") return { type: "none" };
  const direction = reverse
    ? s.direction === "forward" ? "backward" as const : "forward" as const
    : s.direction;
  const previous =
    s.current >= 0 && s.current < s.matches.length &&
    cmpPoint(s.matches[s.current]!.start, st.cursor) === 0
      ? s.matches[s.current]!
      : null;
  const result = searchWindow(env, s.query, direction, st.cursor, previous);
  if (!result || result.total === 0) {
    st.search = { ...s, matches: [], current: -1, total: 0, currentGlobal: -1 };
    return { type: "repaint" };
  }
  const m = result.matches[result.current]!;
  st.search = {
    query: s.query,
    // herdr keeps `search_direction` pinned to the last *submitted*
    // search — `N` computes the reverse per-repeat without rewriting
    // it, so repeated `N` keeps walking backward (never flip-flops).
    direction: s.direction,
    matches: result.matches,
    current: result.current,
    total: result.total,
    currentGlobal: result.currentGlobal,
  };
  st.cursor = { ...m.start };
  reveal(env, st, true);
  return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
}

function esc(st: CopyModeState): CopyEffect {
  // herdr dirty check: selection, or any live search state (a submitted
  // search always carries query+direction; an empty submit clears it).
  const dirty = st.selection !== null || st.search !== null;
  if (dirty) {
    st.selection = null;
    st.search = null;
    st.searchPrompt = null;
    return { type: "repaint" };
  }
  return { type: "exit", copy: false };
}

/** Route one key. Printable command chars arrive shift-resolved; ctrl
 *  combos as `{kind:"ctrl"}`; everything else is ignored (modal contract). */
export function copyModeKey(st: CopyModeState, key: CopyKey, env: CopyModeEnv): CopyEffect {
  // Search prompt captures every key until Enter/Esc (herdr
  // route_copy_search_prompt_key → TextEditor).
  if (st.searchPrompt !== null) {
    const p = st.searchPrompt;
    if (key.kind === "named" && key.name === "Escape") {
      st.searchPrompt = null;
      return { type: "repaint" };
    }
    if (key.kind === "named" && key.name === "Enter") {
      return submitSearch(st, env);
    }
    // TextEditor-lite: grapheme-exact editing is approximated by UTF-16
    // indices — combining sequences may split, matching v1 scope.
    if (key.kind === "named") {
      const at = Math.min(p.cursor, p.text.length);
      switch (key.name) {
        case "Backspace":
          if (at > 0) {
            p.text = p.text.slice(0, at - 1) + p.text.slice(at);
            p.cursor = at - 1;
          }
          return { type: "repaint" };
        case "Delete":
          if (at < p.text.length) p.text = p.text.slice(0, at) + p.text.slice(at + 1);
          return { type: "repaint" };
        case "Left":
          p.cursor = Math.max(0, at - 1);
          return { type: "repaint" };
        case "Right":
          p.cursor = Math.min(p.text.length, at + 1);
          return { type: "repaint" };
        case "Home":
          p.cursor = 0;
          return { type: "repaint" };
        case "End":
          p.cursor = p.text.length;
          return { type: "repaint" };
        default:
          return { type: "none" };
      }
    }
    if (key.kind === "char" && key.ch.length === 1) {
      // TextEditor.insert semantics: control chars normalize to space;
      // our CopyKey only carries printable chars anyway.
      const at = Math.min(p.cursor, p.text.length);
      p.text = p.text.slice(0, at) + key.ch + p.text.slice(at);
      p.cursor = at + key.ch.length;
      return { type: "repaint" };
    }
    return { type: "none" };
  }

  const finish = (): CopyEffect => {
    st.cursor = clampCursor(env, st.cursor);
    reveal(env, st, false);
    syncSelection(st);
    return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
  };

  if (key.kind === "named") {
    switch (key.name) {
      case "Escape": return esc(st);
      case "Enter": return { type: "exit", copy: true };
      case "Left": moveCursor(st, env, 0, -1); return finish();
      case "Right": moveCursor(st, env, 0, 1); return finish();
      case "Up": moveCursor(st, env, -1, 0); return finish();
      case "Down": moveCursor(st, env, 1, 0); return finish();
      case "PageUp":
      case "PageDown":
        // move_copy_page sets cursor AND offset directly — no reveal.
        movePage(st, env, key.name === "PageUp" ? -1 : 1, false);
        syncSelection(st);
        return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
      case "Home":
        st.cursor.col = 0;
        syncSelection(st);
        return { type: "repaint" };
      case "End":
        st.cursor.col = lastCharacterCol(env, st.cursor.row);
        return finish();
      default: return { type: "none" };
    }
  }

  if (key.kind === "ctrl") {
    const half = key.ch === "u" || key.ch === "d";
    if (key.ch === "b" || key.ch === "f" || key.ch === "u" || key.ch === "d") {
      movePage(st, env, key.ch === "b" || key.ch === "u" ? -1 : 1, half);
      syncSelection(st);
      return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
    }
    return { type: "none" };
  }

  const ch = key.ch;
  switch (ch) {
    case "q": return { type: "exit", copy: false };
    case "y": return { type: "exit", copy: true };
    case "v":
    case " ": beginSelection(st, false); return { type: "repaint" };
    case "V": beginSelection(st, true); return { type: "repaint" };
    case "h": moveCursor(st, env, 0, -1); return finish();
    case "j": moveCursor(st, env, 1, 0); return finish();
    case "k": moveCursor(st, env, -1, 0); return finish();
    case "l": moveCursor(st, env, 0, 1); return finish();
    case "g": moveHistory(st, env, true); syncSelection(st); return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
    case "G": moveHistory(st, env, false); syncSelection(st); return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
    case "0": st.cursor.col = 0; syncSelection(st); return { type: "repaint" };
    case "$": st.cursor.col = lastCharacterCol(env, st.cursor.row); return finish();
    case "^": st.cursor.col = firstNonBlankCol(env, st.cursor.row); return finish();
    case "/": st.searchPrompt = { text: "", cursor: 0, direction: "forward" }; return { type: "repaint" };
    case "?": st.searchPrompt = { text: "", cursor: 0, direction: "backward" }; return { type: "repaint" };
    case "n": return repeatSearch(st, env, false);
    case "N": return repeatSearch(st, env, true);
    case "w": applyMotion(st, env, wordMotionTarget(env, st.cursor.row, st.cursor.col, "nextStart")); break;
    case "b": applyMotion(st, env, wordMotionTarget(env, st.cursor.row, st.cursor.col, "prevStart")); break;
    case "e": applyMotion(st, env, wordMotionTarget(env, st.cursor.row, st.cursor.col, "nextEnd")); break;
    case "W": applyMotion(st, env, wordMotionTarget(env, st.cursor.row, st.cursor.col, "nextBigStart")); break;
    case "B": applyMotion(st, env, wordMotionTarget(env, st.cursor.row, st.cursor.col, "prevBigStart")); break;
    case "E": applyMotion(st, env, wordMotionTarget(env, st.cursor.row, st.cursor.col, "nextBigEnd")); break;
    case "{": applyMotion(st, env, paragraphMotionTarget(env, st.cursor.row, -1)); break;
    case "}": applyMotion(st, env, paragraphMotionTarget(env, st.cursor.row, 1)); break;
    default: return { type: "none" };
  }
  st.cursor = clampCursor(env, st.cursor);
  reveal(env, st, false);
  syncSelection(st);
  return { type: "scroll", offsetFromBottom: st.offsetFromBottom };
}

/** Clamp the cursor into the current kept range — used by the host when a
 *  geometry change is detected (reflow) so the cursor never addresses a
 *  stale cell. */
export function normalizeCopyCursor(st: CopyModeState, env: CopyModeEnv): void {
  st.cursor = clampCursor(env, st.cursor);
}

/** Unprovable geometry change (cols/rows/alt-screen): drop selection and
 *  search, normalize the cursor into the current kept range. Row identity
 *  itself is tracked by {@link CopyRowAnchors} — this only fires when the
 *  coordinate space itself changed. */
export function invalidateCopyState(st: CopyModeState, env: CopyModeEnv): void {
  st.selection = null;
  st.search = null;
  normalizeCopyCursor(st, env);
}

// ---------------------------------------------------------------------------
// Row identity — engine tracked grid refs (issue #1265)
//
// Every row a copy-mode state references (cursor, selection anchor, each
// search match endpoint) is pinned with the engine's tracked grid
// reference. A pin resolves to the row's *current* kept-row y across
// scrollback growth and top-prune, and reports no value once the row is
// discarded (prune past it, reflow, reset, screen swap). Reconcile
// rewrites state rows through the pins — a deterministic remap, never a
// guess — and drops exactly the components whose rows are gone. There is
// no sampled fingerprint: identity comes from the engine's own row
// tracking, so TS/Rust parity here is semantic parity with herdr's
// `content_revision` remap, not a heuristic.
// ---------------------------------------------------------------------------

/** The four engine calls the anchor table needs — `GhosttySession`
 *  satisfies this structurally. */
export interface CopyRowTrack {
  /** pin kept-row `y`; returns an opaque handle, 0 on failure */
  track(y: number): number;
  /** the kept-row y the handle currently addresses, or null once gone */
  resolve(handle: number): number | null;
  /** move a handle onto kept-row `y`; false when unresolvable */
  set(handle: number, y: number): boolean;
  /** release a handle */
  free(handle: number): void;
}

type AnchorSlot =
  | { kind: "cursor" }
  | { kind: "selAnchor" }
  | { kind: "matchStart"; index: number }
  | { kind: "matchEnd"; index: number };

interface AnchorPin {
  slot: AnchorSlot;
  handle: number;
  /** the kept-row y the handle was last told to track */
  y: number;
}

/**
 * Pin table mirroring the row references inside a {@link CopyModeState}.
 * `sync` runs after every state mutation (user key, remap) and re-points
 * slots whose row changed; `reconcile` runs before keys and on every
 * non-key frame, resolving pins into deterministic row remaps.
 */
export class CopyRowAnchors {
  private pins = new Map<string, AnchorPin>();

  constructor(private readonly track: CopyRowTrack) {}

  private slotKey(slot: AnchorSlot): string {
    switch (slot.kind) {
      case "cursor": return "cursor";
      case "selAnchor": return "sel";
      case "matchStart": return `ms${slot.index}`;
      case "matchEnd": return `me${slot.index}`;
    }
  }

  /** desired (slot → kept-row y) for the state's current row references */
  private desired(st: CopyModeState): Map<string, { slot: AnchorSlot; y: number }> {
    const out = new Map<string, { slot: AnchorSlot; y: number }>();
    const put = (slot: AnchorSlot, y: number) => out.set(this.slotKey(slot), { slot, y });
    put({ kind: "cursor" }, st.cursor.row);
    const sel = st.selection;
    if (sel) {
      put({ kind: "selAnchor" }, sel.kind === "char" ? sel.anchor.row : sel.anchorRow);
    }
    const matches = st.search?.matches ?? [];
    for (let i = 0; i < matches.length; i++) {
      put({ kind: "matchStart", index: i }, matches[i]!.start.row);
      put({ kind: "matchEnd", index: i }, matches[i]!.end.row);
    }
    return out;
  }

  /** Re-point pins after the state mutated. Cheap: only slots whose
   *  desired row differs from the pin's tracked row are touched. */
  sync(st: CopyModeState): void {
    const want = this.desired(st);
    for (const [key, pin] of this.pins) {
      const d = want.get(key);
      if (!d) {
        this.track.free(pin.handle);
        this.pins.delete(key);
      } else if (d.y !== pin.y) {
        if (this.track.set(pin.handle, d.y)) pin.y = d.y;
        else {
          this.track.free(pin.handle);
          pin.handle = this.track.track(d.y);
          pin.y = d.y;
        }
      }
    }
    for (const [key, d] of want) {
      if (!this.pins.has(key)) {
        const handle = this.track.track(d.y);
        if (handle !== 0) this.pins.set(key, { slot: d.slot, handle, y: d.y });
      }
    }
  }

  /** Resolve every pin into the state's current row references.
   *  Returns whether any row moved or a component was dropped. */
  reconcile(st: CopyModeState, env: CopyModeEnv): boolean {
    let changed = false;
    for (const pin of this.pins.values()) {
      const resolved = this.track.resolve(pin.handle);
      if (resolved === null) {
        // the pinned row was discarded — drop the pin (the next sync
        // re-pins the clamped/moved row) and invalidate exactly its
        // component, never guess a position
        this.track.free(pin.handle);
        this.pins.delete(this.slotKey(pin.slot));
        changed = this.dropComponent(st, pin.slot, env) || changed;
        continue;
      }
      if (resolved === pin.y) continue;
      pin.y = resolved;
      this.applyRow(st, pin.slot, resolved);
      changed = true;
    }
    // pins whose component vanished since the last sync are dropped by
    // the next sync(); resolve() on them is harmless but wasted — prune
    // eagerly so dead handles never accumulate
    const want = this.desired(st);
    for (const [key, pin] of this.pins) {
      if (!want.has(key)) {
        this.track.free(pin.handle);
        this.pins.delete(key);
      }
    }
    return changed;
  }

  private applyRow(st: CopyModeState, slot: AnchorSlot, y: number): void {
    switch (slot.kind) {
      case "cursor":
        st.cursor = { ...st.cursor, row: y };
        break;
      case "selAnchor":
        if (st.selection?.kind === "char") st.selection = { ...st.selection, anchor: { ...st.selection.anchor, row: y } };
        else if (st.selection?.kind === "line") st.selection = { kind: "line", anchorRow: y };
        break;
      case "matchStart":
        if (st.search?.matches[slot.index]) {
          const m = st.search.matches[slot.index]!;
          st.search.matches[slot.index] = { ...m, start: { ...m.start, row: y } };
        }
        break;
      case "matchEnd":
        if (st.search?.matches[slot.index]) {
          const m = st.search.matches[slot.index]!;
          st.search.matches[slot.index] = { ...m, end: { ...m.end, row: y } };
        }
        break;
    }
  }

  private dropComponent(st: CopyModeState, slot: AnchorSlot, env: CopyModeEnv): boolean {
    switch (slot.kind) {
      case "cursor":
        // cursor row pruned — clamp into the kept range; position only,
        // never a wrong-copy risk
        st.cursor = clampCursor(env, st.cursor);
        return true;
      case "selAnchor":
        if (st.selection) {
          st.selection = null;
          return true;
        }
        return false;
      case "matchStart":
      case "matchEnd":
        // any match endpoint pruned → the window no longer describes the
        // buffer; drop the whole submitted search (n/N + yank fallback)
        if (st.search) {
          st.search = null;
          return true;
        }
        return false;
    }
  }

  /** Drop every pin (geometry change / mode exit). */
  clear(): void {
    for (const pin of this.pins.values()) this.track.free(pin.handle);
    this.pins.clear();
  }
}

// ---------------------------------------------------------------------------
// Host controller — mirrors `ScrollbackMode` in
// crates/terminal-surface/src/scrollback_mode.rs. Owns the mode state and
// the tracked-row anchor table per surface; legs wire the events to their
// own scroll/repaint/clipboard plumbing.
// ---------------------------------------------------------------------------

/** The session surface the controller needs — `GhosttySession`
 *  satisfies this structurally. */
export interface CopyHostSession {
  history(): { scrollback: number; total: number; viewportTop: number };
  cursorState(): { visible: boolean; x: number; y: number };
  modes(): { altScreen: boolean };
  textRows(startY: number, endY: number): (TextRow | null)[];
  textOf(range: ScreenRange): string;
  /** tracked grid refs — row identity for copy mode (#1265) */
  trackRow(y: number): number;
  trackedRowY(handle: number): number | null;
  setTrackedRow(handle: number, y: number): boolean;
  freeTrackedRow(handle: number): void;
}

/** `CopyRowTrack` bound to a session — one per active mode. */
function copyRowTrack(session: CopyHostSession): CopyRowTrack {
  return {
    track: (y) => session.trackRow(y),
    resolve: (h) => session.trackedRowY(h),
    set: (h, y) => session.setTrackedRow(h, y),
    free: (h) => session.freeTrackedRow(h),
  };
}

export interface CopyModeDims {
  cols: number;
  rows: number;
}

/** What the host must do after a controller call — mirrors Rust
 *  `ScrollbackEvent`. `exit.yank` is the absolute kept-row range whose
 *  canonical `text_of` the host copies (selection wins, else current
 *  search match — herdr `exit_copy_mode`). */
export type CopyScrollbackEvent =
  | { type: "scroll"; rowsAboveBottom: number }
  | { type: "repaint" }
  | { type: "exit"; yank: ScreenRange | null };

export interface CopySnapshotSearchMatch {
  start: CopyCursor;
  end: CopyCursor;
  current: boolean;
}

export interface CopySnapshotSearch {
  query: string;
  direction: "forward" | "backward";
  matches: CopySnapshotSearchMatch[];
  current: number;
  currentGlobal: number;
  total: number;
}

export interface CopySnapshotPrompt {
  text: string;
  cursor: number;
  direction: "forward" | "backward";
}

/** Overlay data for one frame — absolute kept-row coordinates; the
 *  renderer maps them through the engine `viewport_top` exactly like
 *  selection/search washes. Mirrors Rust `ScrollbackSnapshot`. */
export interface CopySnapshotView {
  cursor: CopyCursor;
  viewportTop: number;
  selection: ScreenRange | null;
  search: CopySnapshotSearch | null;
  prompt: CopySnapshotPrompt | null;
}

/** Wire shape shared with `ScrollbackSnapshotJson` (camelCase, absent
 *  optionals omitted) so differential scenarios compare both legs. */
export interface CopySnapshotJson {
  cursorRow: number;
  cursorCol: number;
  viewportTop: number;
  selection?: { start: { x: number; y: number }; end: { x: number; y: number } };
  matches?: { range: { start: { x: number; y: number }; end: { x: number; y: number } }; current: boolean }[];
  prompt?: { text: string; cursor: number; backward: boolean };
  bar?: string;
}

const pointJson = (p: CopyCursor) => ({ x: p.col, y: p.row });
const rangeJson = (r: ScreenRange) => ({
  start: { x: r.start.x, y: r.start.y },
  end: { x: r.end.x, y: r.end.y },
});

/** `From<ScrollbackSnapshot> for ScrollbackSnapshotJson` — keep the bar
 *  text and match enumeration identical across legs. */
export function copySnapshotJson(v: CopySnapshotView): CopySnapshotJson {
  const out: CopySnapshotJson = {
    cursorRow: v.cursor.row,
    cursorCol: v.cursor.col,
    viewportTop: v.viewportTop,
  };
  if (v.selection) out.selection = rangeJson(v.selection);
  if (v.search) {
    out.matches = v.search.matches.map((m) => ({
      range: { start: pointJson(m.start), end: pointJson(m.end) },
      current: m.current,
    }));
  }
  if (v.prompt) {
    out.prompt = {
      text: v.prompt.text,
      cursor: v.prompt.cursor,
      backward: v.prompt.direction === "backward",
    };
  }
  const bar = v.prompt
    ? `${v.prompt.direction === "backward" ? "?" : "/"}${v.prompt.text}`
    : v.search && v.search.total > 0 && v.search.currentGlobal >= 0
      ? `${v.search.query} ${v.search.currentGlobal + 1}/${v.search.total}`
      : undefined;
  if (bar !== undefined) out.bar = bar;
  return out;
}

export class CopyModeHost {
  // A snapshot repaint can replace text without moving the pinned row.
  private snapshotYank: string | null = null;
  private mode: CopyModeState | null = null;
  private anchors: CopyRowAnchors | null = null;
  /** geometry the mode was entered under — any change invalidates the
   *  coordinate space itself (cols/rows/alt-screen) */
  private geometry: { cols: number; rows: number; altScreen: boolean } | null = null;

  isActive(): boolean {
    return this.mode !== null;
  }

  /** Current state for hosts that need cursor/search detail beyond the
   *  snapshot (tests, diagnostics). */
  state(): CopyModeState | null {
    return this.mode;
  }

  private env(session: CopyHostSession, dims: CopyModeDims): CopyModeEnv {
    return {
      cols: dims.cols,
      rows: dims.rows,
      maxOffset: session.history().scrollback,
      textRows: (a, b) => session.textRows(a, b),
      textOf: (r) => session.textOf(r),
    };
  }

  /** Mirror of the leg glue `reconcileCopyMode`: refresh `maxOffset` and
   *  sync `offsetFromBottom` to the engine's actual viewport, and resolve
   *  every tracked row pin into the state's current coordinates —
   *  deterministic remap on growth/prune, component drop on discard.
   *  Geometry change invalidates outright. Returns whether visible state
   *  changed. */
  reconcile(session: CopyHostSession, dims: CopyModeDims): boolean {
    const st = this.mode;
    if (!st) return false;
    const h = session.history();
    const altScreen = session.modes().altScreen;
    let changed = false;
    const geoChanged =
      this.geometry !== null &&
      (this.geometry.cols !== dims.cols ||
        this.geometry.rows !== dims.rows ||
        this.geometry.altScreen !== altScreen);
    if (geoChanged) {
      invalidateCopyState(st, this.env(session, dims));
      this.anchors?.clear();
      // re-pin the post-invalidate rows immediately so the cursor is
      // tracked even before the next key-driven sync
      this.anchors?.sync(st);
      changed = true;
    }
    this.geometry = { cols: dims.cols, rows: dims.rows, altScreen };
    st.maxOffset = h.scrollback;
    const off = Math.max(0, Math.min(h.scrollback, h.scrollback - h.viewportTop));
    if (st.offsetFromBottom !== off) {
      st.offsetFromBottom = off;
      changed = true;
    }
    if (this.anchors && this.anchors.reconcile(st, this.env(session, dims))) {
      changed = true;
    }
    if (this.snapshotYank !== null) {
      const env = this.env(session, dims);
      const range = copyRange(st, env);
      if (!range || session.textOf(range) !== this.snapshotYank) {
        invalidateCopyState(st, env);
        this.anchors?.sync(st);
        this.snapshotYank = null;
        changed = true;
      }
    }
    return changed;
  }

  /** herdr `enter_copy_mode`: entry cursor is the visible engine
   *  cursor's kept row, else the viewport's bottom row at col 0;
   *  `offsetFromBottom` mirrors the engine viewport exactly. */
  enter(session: CopyHostSession, dims: CopyModeDims): void {
    this.snapshotYank = null;
    const h = session.history();
    const vtop = Math.min(h.viewportTop, h.scrollback);
    const offsetFromBottom = Math.max(0, h.scrollback - vtop);
    const cur = session.cursorState();
    const cursor: CopyCursor = cur.visible
      ? { row: vtop + cur.y, col: cur.x }
      : { row: vtop + Math.max(0, dims.rows - 1), col: 0 };
    this.geometry = { cols: dims.cols, rows: dims.rows, altScreen: session.modes().altScreen };
    this.mode = createCopyMode(this.env(session, dims), {
      cursor,
      offsetFromBottom,
      alternateScreen: session.modes().altScreen,
    });
    this.anchors = new CopyRowAnchors(copyRowTrack(session));
    this.anchors.sync(this.mode);
  }

  /** Route one key through the model. The caller has already decided
   *  the pane is in copy mode; every key is swallowed (modal contract)
   *  — unrecognized ones return only a possible `repaint`. */
  key(session: CopyHostSession, dims: CopyModeDims, key: CopyKey): CopyScrollbackEvent[] {
    const events: CopyScrollbackEvent[] = [];
    if (this.reconcile(session, dims)) events.push({ type: "repaint" });
    const st = this.mode;
    if (!st) return events;
    const env = this.env(session, dims);
    const effect = copyModeKey(st, key, env);
    const target = st.maxOffset === 0 && effect.type !== "exit" ? copyRange(st, env) : null;
    this.snapshotYank = target ? session.textOf(target) : null;
    if (effect.type === "exit") {
      const yank = effect.copy ? copyRange(st, env) : null;
      const restore = st.entryOffsetFromBottom;
      this.mode = null;
      this.anchors?.clear();
      this.anchors = null;
      this.geometry = null;
      events.push({ type: "scroll", rowsAboveBottom: restore });
      events.push({ type: "exit", yank });
    } else {
      this.anchors?.sync(st);
      if (effect.type === "scroll") {
        events.push({ type: "scroll", rowsAboveBottom: effect.offsetFromBottom });
        events.push({ type: "repaint" });
      } else {
        events.push({ type: "repaint" });
      }
    }
    return events;
  }

  /** Non-key update path (attach output, wheel, resize): reconcile and
   *  report whether the overlay must repaint. */
  frame(session: CopyHostSession, dims: CopyModeDims): boolean {
    return this.reconcile(session, dims);
  }

  /** Overlay snapshot for the current frame, `null` when inactive. */
  snapshot(session: CopyHostSession, dims: CopyModeDims): CopySnapshotView | null {
    const st = this.mode;
    if (!st) return null;
    const env = this.env(session, dims);
    const s = st.search;
    return {
      cursor: { ...st.cursor },
      viewportTop: copyViewportTop(st),
      selection: copySelectionRange(st, env),
      search: s
        ? {
            query: s.query,
            direction: s.direction,
            matches: s.matches.map((m, i) => ({
              start: { ...m.start },
              end: { ...m.end },
              current: s.current >= 0 && i === s.current,
            })),
            current: s.current,
            currentGlobal: s.currentGlobal,
            total: s.total,
          }
        : null,
      prompt: st.searchPrompt
        ? { ...st.searchPrompt }
        : null,
    };
  }
}
