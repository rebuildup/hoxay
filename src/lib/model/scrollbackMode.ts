import type { ScreenRange } from "../../../shared/ghostty/engine.ts";

/*
 * Vim-style copy-mode model (issue #1265), ported from herdr
 * `src/client/shell/copy_mode.rs` + `src/copy_mode.rs` semantics onto the
 * local terminal engine's kept scrollback — no `pane.copy_motion` /
 * `pane.copy_search` RPCs: every leg's engine already holds the same text
 * (`history()`/`textOf`/`wordAt`/`lineAt`/`search`), so motions, search and
 * selection run client-side (design note on #1265).
 *
 * Coordinates match `ScreenPoint`: `y` is the absolute kept row (0 =
 * oldest retained row, `totalRows - 1` = bottom of the live screen), `x` is
 * the cell column. `viewportTop` is the first visible absolute row.
 *
 * The module is pure: the host supplies text access and search results;
 * the model owns cursor, selection, scroll reveal and the key table.
 */

export interface CopyCursor {
  x: number;
  y: number;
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
  /** herdr `PaneCopySearchDirection` — "forward" searches newer rows. */
  direction: "forward" | "backward";
  matches: CopySearchMatch[];
  /** index into `matches` of the current hit (-1 when none). */
  current: number;
}

export interface CopyModeState {
  cursor: CopyCursor;
  /** first visible absolute row; bottom-anchored live view = totalRows - rows. */
  viewportTop: number;
  selection: CopySelection | null;
  /** open search prompt text (input not yet submitted). */
  searchPrompt: string | null;
  searchPromptDirection: "forward" | "backward" | null;
  /** submitted search state driving n/N and match highlight. */
  search: CopySearchState | null;
}

/** What the host engine must provide — a thin adapter over
 *  `GhosttySession`/`terminal-core` history+search. */
export interface CopyModeEnv {
  /** terminal width in cells */
  cols: number;
  /** viewport height in rows */
  rows: number;
  /** every kept row including the screen (`history().total`) */
  totalRows: number;
  /** rows kept above the screen (`history().scrollback`) */
  scrollback: number;
  /** display text of absolute row `y` (soft-wrap joins applied by caller) */
  rowText(y: number): string;
  /** engine search over the whole kept screen */
  search(needle: string): ScreenRange[];
}

export type CopyKey =
  | { kind: "char"; ch: string }
  | { kind: "named"; name: string }
  | { kind: "ctrl"; ch: string };

export type CopyEffect =
  | { type: "exit"; copy: boolean }
  | { type: "scroll"; viewportTop: number }
  | { type: "repaint" }
  | { type: "none" };

const isWordChar = (c: string | undefined): boolean =>
  c !== undefined && /[A-Za-z0-9_]/.test(c);
const isBigWordChar = (c: string | undefined): boolean =>
  c !== undefined && !/\s/.test(c);

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, v));
}

/** cell-column helpers over a row's text (herdr `first_non_blank_col` /
 *  `last_character_col` — whitespace and zero-width cells skipped). */
function firstNonBlankCol(text: string): number {
  let col = 0;
  for (const ch of text) {
    if (!/\s/.test(ch)) return col;
    col += 1;
  }
  return 0;
}

function lastCharacterCol(text: string, cols: number): number {
  // last non-whitespace cell; falls back to 0 on an empty/blank row,
  // matching herdr's `unwrap_or(0)`.
  let col = 0;
  let last = -1;
  for (const ch of text) {
    if (!/\s/.test(ch)) last = col;
    col += 1;
  }
  return last >= 0 ? Math.min(last, cols - 1) : 0;
}

/** Row text as cell positions. Wide glyphs collapse to one cell here —
 *  word/paragraph scans only care about word-vs-space classification,
 *  and `x` columns still clamp to `cols` for cursor placement. */
function rowCells(env: CopyModeEnv, y: number): string[] {
  const cells = Array.from(env.rowText(y));
  while (cells.length < env.cols) cells.push(" ");
  return cells.slice(0, env.cols);
}

function cellAt(env: CopyModeEnv, p: CopyCursor): string {
  return rowCells(env, p.y)[p.x] ?? " ";
}

function isWordAt(env: CopyModeEnv, p: CopyCursor, big: boolean): boolean {
  const pred = big ? isBigWordChar : isWordChar;
  return pred(cellAt(env, p));
}

/** Word adjacency never crosses a row boundary — kept rows are separate
 *  display lines, so a word cannot span them (vim line semantics). */
function wordNeighbor(
  env: CopyModeEnv,
  p: CopyCursor,
  dir: 1 | -1,
  big: boolean,
): boolean {
  const q = advance(env, p, dir);
  return q !== null && q.y === p.y && isWordAt(env, q, big);
}

/** Advance one cell, wrapping onto the adjacent kept row. */
function advance(env: CopyModeEnv, p: CopyCursor, dir: 1 | -1): CopyCursor | null {
  const y = p.y;
  let x = p.x + dir;
  if (x >= 0 && x < env.cols) return { x, y };
  const ny = y + dir;
  if (ny < 0 || ny >= env.totalRows) return null;
  x = dir === 1 ? 0 : env.cols - 1;
  return { x, y: ny };
}

function wordMotion(
  env: CopyModeEnv,
  from: CopyCursor,
  kind: "nextStart" | "prevStart" | "nextEnd",
  big: boolean,
): CopyCursor {
  let p = from;
  const last: CopyCursor = { x: env.cols - 1, y: env.totalRows - 1 };
  // Step off the starting cell first so `w`/`e` leave the current word.
  const step = advance(env, p, kind === "prevStart" ? -1 : 1);
  if (step) p = step;
  for (let guard = env.totalRows * env.cols * 2; guard > 0; guard--) {
    const here = isWordAt(env, p, big);
    const prev = wordNeighbor(env, p, -1, big);
    const next = wordNeighbor(env, p, 1, big);
    if (kind === "nextStart" && here && !prev) return p;
    if (kind === "prevStart" && here && !next) {
      // `b` wants the *start* of the word — keep walking back while the
      // previous cell is still word so we land on its first cell.
      let q = p;
      for (;;) {
        const r = advance(env, q, -1);
        if (!r || r.y !== q.y || !isWordAt(env, r, big)) return q;
        q = r;
      }
    }
    if (kind === "nextEnd" && here && !next) return p;
    if (kind === "nextEnd" && !here && next) {
      // inside a gap before a word: land on that word's last cell.
      let q = advance(env, p, 1);
      if (!q) return p;
      for (;;) {
        const r = advance(env, q, 1);
        if (!r || r.y !== q.y || !isWordAt(env, r, big)) return q;
        q = r;
      }
    }
    const dir = kind === "prevStart" ? -1 : 1;
    const n = advance(env, p, dir as 1 | -1);
    if (!n) return kind === "prevStart" ? { x: 0, y: 0 } : last;
    p = n;
  }
  return p;
}

/** Paragraph motion: previous/next blank-line boundary. Vim `{`/`}` land
 *  on the first non-blank row of the adjacent paragraph block. */
function paragraphMotion(
  env: CopyModeEnv,
  from: CopyCursor,
  dir: -1 | 1,
): CopyCursor {
  const blank = (y: number) => env.rowText(y).trim() === "";
  let y = from.y;
  // skip the current block
  while (y >= 0 && y < env.totalRows && blank(y)) y += dir;
  while (y >= 0 && y < env.totalRows && !blank(y)) y += dir;
  // y is now the separating blank run's far edge; step onto the
  // paragraph's first non-blank row.
  while (y >= 0 && y < env.totalRows && blank(y)) y += dir;
  if (y < 0 || y >= env.totalRows) {
    const ey = dir === -1 ? 0 : env.totalRows - 1;
    return { x: firstNonBlankCol(env.rowText(ey)), y: ey };
  }
  return { x: firstNonBlankCol(env.rowText(y)), y };
}

function lineEnd(env: CopyModeEnv, y: number): number {
  return lastCharacterCol(env.rowText(y), env.cols);
}

function firstNonBlank(env: CopyModeEnv, y: number): number {
  return Math.min(firstNonBlankCol(env.rowText(y)), env.cols - 1);
}

/** Reveal the cursor: scroll `viewportTop` the minimum amount that keeps
 *  the cursor inside the viewport (herdr `reveal_copy_cursor`). */
function reveal(env: CopyModeEnv, st: CopyModeState): number {
  const maxTop = Math.max(0, env.totalRows - env.rows);
  const minTop = Math.max(0, env.totalRows - env.scrollback - env.rows);
  let top = st.viewportTop;
  if (st.cursor.y < top) top = st.cursor.y;
  else if (st.cursor.y >= top + env.rows) top = st.cursor.y - env.rows + 1;
  return clamp(top, minTop, maxTop);
}

function clampCursor(env: CopyModeEnv, c: CopyCursor): CopyCursor {
  return {
    x: clamp(c.x, 0, env.cols - 1),
    y: clamp(c.y, 0, env.totalRows - 1),
  };
}

function selectionRange(st: CopyModeState): ScreenRange | null {
  const sel = st.selection;
  if (!sel) return null;
  if (sel.kind === "line") {
    const a = Math.min(sel.anchorRow, st.cursor.y);
    const b = Math.max(sel.anchorRow, st.cursor.y);
    return {
      start: { x: 0, y: a },
      end: { x: Number.MAX_SAFE_INTEGER, y: b }, // host clamps to line end
    };
  }
  const a = sel.anchor;
  const c = st.cursor;
  return a.y === c.y
    ? { start: { x: Math.min(a.x, c.x), y: a.y }, end: { x: Math.max(a.x, c.x), y: c.y } }
    : a.y < c.y
      ? { start: a, end: c }
      : { start: c, end: a };
}

export function createCopyMode(env: CopyModeEnv): CopyModeState {
  // Enter at the bottom-right of the live screen, like herdr's
  // `enter_copy_mode` (cursor starts on the last kept row).
  return {
    cursor: { x: env.cols - 1, y: env.totalRows - 1 },
    viewportTop: Math.max(0, env.totalRows - env.rows),
    selection: null,
    searchPrompt: null,
    searchPromptDirection: null,
    search: null,
  };
}

export function copySelectionRange(st: CopyModeState): ScreenRange | null {
  return selectionRange(st);
}

/** The yank text the host should copy — `textOf` over the selection with
 *  linewise selections covering full rows. */
export function copySelectionText(
  st: CopyModeState,
  env: CopyModeEnv,
): string | null {
  const range = selectionRange(st);
  if (!range) return null;
  const start: CopyCursor = { x: range.start.x, y: range.start.y };
  const end: CopyCursor = {
    x: range.end.x === Number.MAX_SAFE_INTEGER ? env.cols - 1 : range.end.x,
    y: range.end.y,
  };
  const lines: string[] = [];
  for (let y = start.y; y <= end.y && y < env.totalRows; y++) {
    const text = env.rowText(y);
    const from = y === start.y ? start.x : 0;
    const to = y === end.y ? end.x : env.cols - 1;
    lines.push(text.slice(from, to + 1));
  }
  return lines.join("\n");
}

const PAGE_LINES = (env: CopyModeEnv, half: boolean): number => {
  if (env.rows <= 2) return 1;
  return half ? Math.floor(env.rows / 2) : env.rows - 2;
};

function moveCursor(st: CopyModeState, env: CopyModeEnv, dx: number, dy: number) {
  st.cursor = clampCursor(env, {
    x: st.cursor.x + dx,
    y: st.cursor.y + dy,
  });
}

function moveTo(st: CopyModeState, env: CopyModeEnv, p: CopyCursor) {
  st.cursor = clampCursor(env, p);
}

function beginSelection(st: CopyModeState, linewise: boolean) {
  st.selection = linewise
    ? { kind: "line", anchorRow: st.cursor.y }
    : { kind: "char", anchor: { ...st.cursor } };
}

/** Two-stage Esc (herdr copy_mode.rs:113-136): first Esc clears
 *  selection/search state, second exits without copying. */
function esc(st: CopyModeState): CopyEffect {
  const dirty =
    st.selection !== null ||
    st.search !== null ||
    (st.searchPrompt !== null && st.searchPrompt !== "");
  if (dirty) {
    st.selection = null;
    st.search = null;
    st.searchPrompt = null;
    st.searchPromptDirection = null;
    return { type: "repaint" };
  }
  return { type: "exit", copy: false };
}

function exitCopy(st: CopyModeState, copy: boolean): CopyEffect {
  return { type: "exit", copy };
}

/** Submit the open search prompt: run the host search, store matches,
 *  land the cursor on the nearest hit in the prompt's direction. */
function submitSearch(
  st: CopyModeState,
  env: CopyModeEnv,
): CopyEffect {
  const query = st.searchPrompt;
  const direction = st.searchPromptDirection;
  st.searchPrompt = null;
  st.searchPromptDirection = null;
  if (query === null || query === "" || direction === null) {
    st.search = null;
    return { type: "repaint" };
  }
  const ranges = env.search(query);
  const matches: CopySearchMatch[] = ranges.map((r) => ({
    start: { x: r.start.x, y: r.start.y },
    end: { x: r.end.x, y: r.end.y },
  }));
  if (matches.length === 0) {
    st.search = { query, direction, matches: [], current: -1 };
    return { type: "repaint" };
  }
  // Nearest match at-or-after the cursor in the search direction;
  // backward wraps to the last match (vim `/`? semantics).
  const after = matches.findIndex((m) =>
    direction === "forward"
      ? m.start.y > st.cursor.y ||
        (m.start.y === st.cursor.y && m.start.x >= st.cursor.x)
      : m.start.y < st.cursor.y ||
        (m.start.y === st.cursor.y && m.start.x <= st.cursor.x),
  );
  let idx = after;
  if (idx === -1) idx = direction === "forward" ? 0 : matches.length - 1;
  // `findIndex` returns first match satisfying the predicate scanning
  // forward — for backward we need the LAST such match instead.
  if (direction === "backward") {
    for (let i = matches.length - 1; i >= 0; i--) {
      const m = matches[i]!;
      if (
        m.start.y < st.cursor.y ||
        (m.start.y === st.cursor.y && m.start.x <= st.cursor.x)
      ) {
        idx = i;
        break;
      }
    }
    if (idx === -1) idx = matches.length - 1;
  }
  const m = matches[idx]!;
  st.search = { query, direction, matches, current: idx };
  st.cursor = { x: m.start.x, y: m.start.y };
  st.viewportTop = reveal(env, st);
  return { type: "scroll", viewportTop: st.viewportTop };
}

function repeatSearch(st: CopyModeState, env: CopyModeEnv, reverse: boolean): CopyEffect {
  const s = st.search;
  if (!s || s.matches.length === 0) return { type: "none" };
  const dir = reverse ? (s.direction === "forward" ? "backward" : "forward") : s.direction;
  let idx = s.current;
  const step = dir === "forward" ? 1 : -1;
  for (let i = 0; i < s.matches.length; i++) {
    idx = (idx + step + s.matches.length) % s.matches.length;
    const m = s.matches[idx]!;
    // skip the match under the cursor when repeating in place
    if (!(m.start.x === st.cursor.x && m.start.y === st.cursor.y)) break;
  }
  const m = s.matches[idx]!;
  st.search = { ...s, current: idx };
  st.cursor = { x: m.start.x, y: m.start.y };
  st.viewportTop = reveal(env, st);
  return { type: "scroll", viewportTop: st.viewportTop };
}

/** Route one key. `key` uses the host's normalized form: printable chars
 *  arrive as `{kind:"char"}` with shift already applied (`V`, `W`, `E`,
 *  `{`, `}`, `?`, `$`, `^`, `!`…), named keys as `{kind:"named"}`,
 *  ctrl combos as `{kind:"ctrl"}`. */
export function copyModeKey(
  st: CopyModeState,
  key: CopyKey,
  env: CopyModeEnv,
): CopyEffect {
  // Search prompt captures everything until Enter/Esc.
  if (st.searchPrompt !== null) {
    if (key.kind === "named" && key.name === "Escape") {
      st.searchPrompt = null;
      st.searchPromptDirection = null;
      return { type: "repaint" };
    }
    if (key.kind === "named" && key.name === "Enter") {
      return submitSearch(st, env);
    }
    if (key.kind === "named" && key.name === "Backspace") {
      st.searchPrompt = st.searchPrompt.slice(0, -1);
      return { type: "repaint" };
    }
    if (key.kind === "char" && key.ch.length === 1) {
      st.searchPrompt += key.ch;
      return { type: "repaint" };
    }
    return { type: "none" };
  }

  if (key.kind === "named") {
    switch (key.name) {
      case "Escape":
        return esc(st);
      case "Enter":
        return exitCopy(st, true);
      case "Left":
        moveCursor(st, env, -1, 0);
        break;
      case "Right":
        moveCursor(st, env, 1, 0);
        break;
      case "Up":
        moveCursor(st, env, 0, -1);
        break;
      case "Down":
        moveCursor(st, env, 0, 1);
        break;
      case "Home":
        st.cursor = clampCursor(env, { x: 0, y: st.cursor.y });
        break;
      case "End":
        st.cursor = clampCursor(env, { x: lineEnd(env, st.cursor.y), y: st.cursor.y });
        break;
      case "PageUp":
      case "PageDown": {
        const lines = PAGE_LINES(env, false);
        const d = key.name === "PageUp" ? -1 : 1;
        st.cursor = clampCursor(env, { x: st.cursor.x, y: st.cursor.y + d * lines });
        break;
      }
      default:
        return { type: "none" };
    }
    st.viewportTop = reveal(env, st);
    return { type: "scroll", viewportTop: st.viewportTop };
  }

  if (key.kind === "ctrl") {
    const lines = PAGE_LINES(env, key.ch === "u" || key.ch === "d");
    const d = key.ch === "b" || key.ch === "u" ? -1 : 1;
    if (key.ch === "b" || key.ch === "f" || key.ch === "u" || key.ch === "d") {
      st.cursor = clampCursor(env, { x: st.cursor.x, y: st.cursor.y + d * lines });
      st.viewportTop = reveal(env, st);
      return { type: "scroll", viewportTop: st.viewportTop };
    }
    return { type: "none" };
  }

  // Printable command chars (shift already resolved by the host).
  const ch = key.ch;
  switch (ch) {
    case "q":
      return exitCopy(st, false);
    case "y":
      return exitCopy(st, true);
    case "v":
    case " ":
      beginSelection(st, false);
      return { type: "repaint" };
    case "V":
      beginSelection(st, true);
      return { type: "repaint" };
    case "h":
      moveCursor(st, env, -1, 0);
      break;
    case "j":
      moveCursor(st, env, 0, 1);
      break;
    case "k":
      moveCursor(st, env, 0, -1);
      break;
    case "l":
      moveCursor(st, env, 1, 0);
      break;
    case "g":
      moveTo(st, env, { x: st.cursor.x, y: 0 });
      break;
    case "G":
      moveTo(st, env, { x: st.cursor.x, y: env.totalRows - 1 });
      break;
    case "0":
      st.cursor = clampCursor(env, { x: 0, y: st.cursor.y });
      break;
    case "$":
      st.cursor = clampCursor(env, { x: lineEnd(env, st.cursor.y), y: st.cursor.y });
      break;
    case "^":
      st.cursor = clampCursor(env, { x: firstNonBlank(env, st.cursor.y), y: st.cursor.y });
      break;
    case "/":
      st.searchPrompt = "";
      st.searchPromptDirection = "forward";
      return { type: "repaint" };
    case "?":
      st.searchPrompt = "";
      st.searchPromptDirection = "backward";
      return { type: "repaint" };
    case "n":
      return repeatSearch(st, env, false);
    case "N":
      return repeatSearch(st, env, true);
    case "w":
      moveTo(st, env, wordMotion(env, st.cursor, "nextStart", false));
      break;
    case "b":
      moveTo(st, env, wordMotion(env, st.cursor, "prevStart", false));
      break;
    case "e":
      moveTo(st, env, wordMotion(env, st.cursor, "nextEnd", false));
      break;
    case "W":
      moveTo(st, env, wordMotion(env, st.cursor, "nextStart", true));
      break;
    case "B":
      moveTo(st, env, wordMotion(env, st.cursor, "prevStart", true));
      break;
    case "E":
      moveTo(st, env, wordMotion(env, st.cursor, "nextEnd", true));
      break;
    case "{":
      moveTo(st, env, paragraphMotion(env, st.cursor, -1));
      break;
    case "}":
      moveTo(st, env, paragraphMotion(env, st.cursor, 1));
      break;
    default:
      return { type: "none" };
  }
  st.viewportTop = reveal(env, st);
  return { type: "scroll", viewportTop: st.viewportTop };
}
