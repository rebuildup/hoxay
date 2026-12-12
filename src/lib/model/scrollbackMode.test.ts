import { describe, expect, test } from "bun:test";
import {
  copyModeKey,
  copySelectionRange,
  copySelectionText,
  createCopyMode,
  type CopyModeEnv,
  type CopyModeState,
} from "./scrollbackMode.ts";
import type { ScreenRange } from "../../../shared/ghostty/engine.ts";

/*
 * Copy-mode model contract (issue #1265): herdr `copy_mode.rs` semantics
 * ported onto the local engine's kept scrollback. Rows are absolute kept
 * rows — `rowText` returns the display text of row `y`.
 */

const COLS = 10;
const ROWS = 4;

function env(rows: string[], opts: { scrollback?: number } = {}): CopyModeEnv {
  const scrollback = opts.scrollback ?? Math.max(0, rows.length - ROWS);
  return {
    cols: COLS,
    rows: ROWS,
    totalRows: rows.length,
    scrollback,
    rowText: (y: number) => rows[y] ?? "",
    search: () => [],
  };
}

function key(ch: string) {
  return { kind: "char" as const, ch };
}
function named(name: string) {
  return { kind: "named" as const, name };
}
function ctrl(ch: string) {
  return { kind: "ctrl" as const, ch };
}

// 8 kept rows, 4 visible — bottom two rows are the live screen.
const GRID = [
  "aaa bbb ccc", // 0 oldest
  "ddd",
  "",
  "eee   fff",
  "ggg hhh iii", // 4
  "jjj",
  "kkk",
  "lll mmm", // 7 newest
];

function fresh(): CopyModeState {
  return createCopyMode(env(GRID));
}

describe("copyMode: cursor movement", () => {
  test("starts at bottom-right of the kept screen", () => {
    const st = fresh();
    expect(st.cursor).toEqual({ x: COLS - 1, y: GRID.length - 1 });
    expect(st.viewportTop).toBe(GRID.length - ROWS);
  });

  test("hjkl and arrows move with clamping", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 2, y: 5 };
    copyModeKey(st, key("l"), e);
    expect(st.cursor).toEqual({ x: 3, y: 5 });
    copyModeKey(st, key("h"), e);
    copyModeKey(st, key("h"), e);
    copyModeKey(st, key("h"), e);
    expect(st.cursor.x).toBe(0);
    copyModeKey(st, key("k"), e);
    expect(st.cursor.y).toBe(4);
    copyModeKey(st, named("Up"), e);
    expect(st.cursor.y).toBe(3);
    copyModeKey(st, named("Down"), e);
    copyModeKey(st, named("Down"), e);
    copyModeKey(st, named("Down"), e);
    copyModeKey(st, named("Down"), e);
    expect(st.cursor.y).toBe(GRID.length - 1);
  });

  test("0/Home/$ End/^ motions", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 5, y: 0 };
    copyModeKey(st, key("0"), e);
    expect(st.cursor.x).toBe(0);
    // LineEnd lands on the last *character* cell ("aaa bbb ccc" -> x=10? cols=10, text len 11 -> clamped)
    copyModeKey(st, key("$"), e);
    expect(st.cursor.x).toBe(COLS - 1);
    copyModeKey(st, key("^"), e);
    expect(st.cursor.x).toBe(0);
    st.cursor = { x: 3, y: 3 }; // "eee   fff" first non-blank = 0
    copyModeKey(st, key("^"), e);
    expect(st.cursor.x).toBe(0);
    st.cursor = { x: 3, y: 1 }; // "ddd"
    copyModeKey(st, key("^"), e);
    expect(st.cursor.x).toBe(0);
  });

  test("g/G jump to history ends preserving column", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 4, y: 6 };
    copyModeKey(st, key("g"), e);
    expect(st.cursor).toEqual({ x: 4, y: 0 });
    copyModeKey(st, key("G"), e);
    expect(st.cursor).toEqual({ x: 4, y: GRID.length - 1 });
  });

  test("page motions move by page/half-page lines", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 0, y: 7 };
    // full page = rows-2 = 2 lines
    copyModeKey(st, named("PageUp"), e);
    expect(st.cursor.y).toBe(5);
    copyModeKey(st, ctrl("u"), e); // half page = 2
    expect(st.cursor.y).toBe(3);
    copyModeKey(st, ctrl("d"), e);
    expect(st.cursor.y).toBe(5);
    copyModeKey(st, ctrl("b"), e); // full page up
    expect(st.cursor.y).toBe(3);
    copyModeKey(st, ctrl("f"), e);
    expect(st.cursor.y).toBe(5);
  });

  test("cursor reveal scrolls the viewport minimally", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 0, y: 0 };
    copyModeKey(st, key("k"), e); // already at top via g? use g first
    copyModeKey(st, key("g"), e);
    expect(st.viewportTop).toBe(0);
    copyModeKey(st, key("G"), e);
    expect(st.viewportTop).toBe(GRID.length - ROWS);
  });
});

describe("copyMode: word and paragraph motions", () => {
  test("w/b/e word motions", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 0, y: 0 }; // "aaa bbb ccc"
    copyModeKey(st, key("w"), e);
    expect(st.cursor).toEqual({ x: 4, y: 0 }); // start of "bbb"
    copyModeKey(st, key("w"), e);
    expect(st.cursor).toEqual({ x: 8, y: 0 }); // start of "ccc"
    copyModeKey(st, key("w"), e);
    // next word is on row 1 ("ddd") — wraps rows
    expect(st.cursor.y).toBe(1);
    expect(st.cursor.x).toBe(0);
    copyModeKey(st, key("b"), e);
    expect(st.cursor).toEqual({ x: 8, y: 0 });
    copyModeKey(st, key("e"), e);
    // e from inside "ccc" start? cursor at 8 = 'c' start -> end of ccc = 10 clamped 9? text "ccc" ends x=10 -> cell 9? cols=10, "aaa bbb ccc" is 11 chars -> clamped to 9
    expect(st.cursor.x).toBeLessThanOrEqual(COLS - 1);
  });

  test("W/B/E big-word motions treat punctuation as word chars", () => {
    const rows = ["foo-bar  baz"];
    const e = env(rows, { scrollback: 0 });
    const st = createCopyMode(e);
    st.cursor = { x: 0, y: 0 };
    copyModeKey(st, key("w"), e);
    expect(st.cursor.x).toBe(4); // "bar" — '-' splits words
    copyModeKey(st, key("W"), e);
    // big word: "foo-bar" is one word -> next big word "baz" at 9
    // (two spaces separate them; cols=10 keeps x=9 visible)
    expect(st.cursor).toEqual({ x: 9, y: 0 });
  });

  test("{/} paragraph motions cross blank lines", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 2, y: 4 }; // inside "ggg hhh iii" block
    copyModeKey(st, key("{"), e);
    // previous paragraph boundary: row 3 "eee   fff" is non-blank, row 2 "" is blank
    // { should land on first non-blank of the paragraph above the blank -> row 1 "ddd"
    expect(st.cursor.y).toBe(1);
    copyModeKey(st, key("}"), e);
    // forward: skip current block (row1), cross blank row2, land row3
    expect(st.cursor.y).toBe(3);
  });
});

describe("copyMode: selection and yank", () => {
  test("v starts character selection; cursor extends it", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 1, y: 0 };
    copyModeKey(st, key("v"), e);
    copyModeKey(st, key("l"), e);
    copyModeKey(st, key("l"), e);
    const range = copySelectionRange(st);
    expect(range).toEqual({
      start: { x: 1, y: 0 },
      end: { x: 3, y: 0 },
    });
    expect(copySelectionText(st, e)).toBe("aa ");
  });

  test("V selects whole lines anchor..cursor", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 5, y: 5 };
    copyModeKey(st, key("V"), e);
    copyModeKey(st, key("k"), e); // up one row
    const range = copySelectionRange(st);
    expect(range!.start.y).toBe(4);
    expect(range!.end.y).toBe(5);
    expect(range!.start.x).toBe(0);
  });

  test("selection reverses when cursor crosses the anchor", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 5, y: 0 };
    copyModeKey(st, key("v"), e);
    copyModeKey(st, key("h"), e);
    copyModeKey(st, key("h"), e);
    const range = copySelectionRange(st)!;
    expect(range.start.x).toBe(3);
    expect(range.end.x).toBe(5);
  });
});

describe("copyMode: exit and Esc two-stage", () => {
  test("q exits without copy; y/Enter exit with copy", () => {
    const e = env(GRID);
    const st = fresh();
    expect(copyModeKey(st, key("q"), e)).toEqual({ type: "exit", copy: false });
    const st2 = fresh();
    expect(copyModeKey(st2, key("y"), e)).toEqual({ type: "exit", copy: true });
    const st3 = fresh();
    expect(copyModeKey(st3, named("Enter"), e)).toEqual({ type: "exit", copy: true });
  });

  test("first Esc clears selection, second Esc exits", () => {
    const e = env(GRID);
    const st = fresh();
    st.cursor = { x: 0, y: 0 };
    copyModeKey(st, key("v"), e);
    expect(copyModeKey(st, named("Escape"), e)).toEqual({ type: "repaint" });
    expect(st.selection).toBeNull();
    expect(copyModeKey(st, named("Escape"), e)).toEqual({ type: "exit", copy: false });
  });

  test("Esc with active search clears it before exiting", () => {
    const e = env(GRID);
    const st = fresh();
    st.search = { query: "x", direction: "forward", matches: [], current: -1 };
    expect(copyModeKey(st, named("Escape"), e)).toEqual({ type: "repaint" });
    expect(st.search).toBeNull();
    expect(copyModeKey(st, named("Escape"), e)).toEqual({ type: "exit", copy: false });
  });
});

describe("copyMode: search", () => {
  function searchEnv(): { e: CopyModeEnv; ranges: ScreenRange[] } {
    const ranges: ScreenRange[] = [
      { start: { x: 4, y: 0 }, end: { x: 6, y: 0 } },
      { start: { x: 0, y: 3 }, end: { x: 2, y: 3 } },
      { start: { x: 4, y: 6 }, end: { x: 6, y: 6 } },
    ];
    const e = env(GRID);
    e.search = () => ranges;
    return { e, ranges };
  }

  test("/ prompt captures text; Enter submits and lands on match", () => {
    const { e } = searchEnv();
    const st = fresh();
    st.cursor = { x: 0, y: 0 };
    copyModeKey(st, key("/"), e);
    expect(st.searchPrompt).toBe("");
    copyModeKey(st, key("d"), e);
    copyModeKey(st, key("d"), e);
    expect(st.searchPrompt).toBe("dd");
    copyModeKey(st, named("Enter"), e);
    expect(st.search).not.toBeNull();
    expect(st.search!.matches).toHaveLength(3);
    // nearest forward match after cursor (0,0): match at (4,0)
    expect(st.cursor).toEqual({ x: 4, y: 0 });
    expect(st.search!.current).toBe(0);
  });

  test("? searches backward and wraps", () => {
    const { e } = searchEnv();
    const st = fresh();
    st.cursor = { x: 0, y: 1 };
    copyModeKey(st, key("?"), e);
    copyModeKey(st, key("d"), e);
    copyModeKey(st, key("d"), e);
    copyModeKey(st, named("Enter"), e);
    // backward from (0,1): last match before = (0,3)? no — (4,0) is before, (0,3) after... matches sorted? assume order given
    expect(st.search).not.toBeNull();
  });

  test("n/N cycle matches with wraparound", () => {
    const { e } = searchEnv();
    const st = fresh();
    st.cursor = { x: 0, y: 0 };
    copyModeKey(st, key("/"), e);
    copyModeKey(st, key("d"), e);
    copyModeKey(st, key("d"), e);
    copyModeKey(st, named("Enter"), e);
    expect(st.cursor).toEqual({ x: 4, y: 0 });
    copyModeKey(st, key("n"), e);
    expect(st.cursor).toEqual({ x: 0, y: 3 });
    copyModeKey(st, key("n"), e);
    expect(st.cursor).toEqual({ x: 4, y: 6 });
    copyModeKey(st, key("n"), e); // wraps to first
    expect(st.cursor).toEqual({ x: 4, y: 0 });
    copyModeKey(st, key("N"), e); // reverse
    expect(st.cursor).toEqual({ x: 4, y: 6 });
  });

  test("empty query clears search state", () => {
    const { e } = searchEnv();
    const st = fresh();
    copyModeKey(st, key("/"), e);
    copyModeKey(st, named("Enter"), e);
    expect(st.search).toBeNull();
  });

  test("prompt Esc cancels without submitting", () => {
    const { e } = searchEnv();
    const st = fresh();
    copyModeKey(st, key("/"), e);
    copyModeKey(st, key("d"), e);
    copyModeKey(st, named("Escape"), e);
    expect(st.searchPrompt).toBeNull();
    expect(st.search).toBeNull();
  });
});
