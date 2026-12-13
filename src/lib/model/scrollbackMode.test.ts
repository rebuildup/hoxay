import { describe, expect, test } from "bun:test";
import type { TextRow } from "../../../shared/ghostty/engine.ts";
import {
  copyModeKey,
  copyRange,
  copyViewportTop,
  createCopyMode,
  type CopyCursor,
  type CopyKey,
  type CopyModeEnv,
  type CopyModeState,
} from "./scrollbackMode.ts";

/*
 * Tests encode herdr's copy-mode contract (src/client/shell/copy_mode.rs +
 * src/pane/terminal.rs): absolute kept rows, offset_from_bottom viewport,
 * atom-class word motions over soft-wrap-joined text, smart-case
 * logical-line search, and the selection/search-match yank fallback.
 */

const COLS = 10;
const ROWS = 5;

function row(text: string, opts: { softWrapped?: boolean; wrapContinuation?: boolean } = {}): TextRow {
  const cells = Array.from(text).map((ch) => ({ text: ch, wide: "NARROW" as const }));
  while (cells.length < COLS) cells.push({ text: " ", wide: "NARROW" as const });
  return { cells: cells.slice(0, COLS), softWrapped: opts.softWrapped ?? false, wrapContinuation: opts.wrapContinuation ?? false };
}

function envOf(rows: (TextRow | null)[], opts: { maxOffset?: number; cols?: number; rows?: number } = {}): CopyModeEnv {
  const maxOffset = opts.maxOffset ?? rows.length - ROWS;
  return {
    cols: opts.cols ?? COLS,
    rows: opts.rows ?? ROWS,
    maxOffset,
    textRows: (s, e) => rows.slice(s, e),
    textOf: () => "",
  };
}

function entry(rows: (TextRow | null)[], cursor: CopyCursor, offsetFromBottom = 0): { env: CopyModeEnv; st: CopyModeState } {
  const env = envOf(rows);
  return { env, st: createCopyMode(env, { cursor, offsetFromBottom, alternateScreen: false }) };
}

const key = (ch: string): CopyKey => ({ kind: "char", ch });
const named = (name: string): CopyKey => ({ kind: "named", name });
const ctrl = (ch: string): CopyKey => ({ kind: "ctrl", ch });

describe("entry", () => {
  test("cursor and offset clamp into the kept range", () => {
    const rows = Array.from({ length: 12 }, () => row("x"));
    const { st } = entry(rows, { row: 99, col: 99 }, 999);
    expect(st.cursor.row).toBe(11);
    expect(st.cursor.col).toBe(COLS - 1);
    expect(st.offsetFromBottom).toBe(7);
    expect(st.entryOffsetFromBottom).toBe(7);
    expect(copyViewportTop(st)).toBe(0);
  });
});

describe("cursor motion", () => {
  const rows = Array.from({ length: 12 }, (_, i) => row(`r${i}`));

  test("hjkl and arrows move one cell and reveal minimally", () => {
    const { env, st } = entry(rows, { row: 6, col: 3 });
    copyModeKey(st, key("l"), env);
    expect(st.cursor).toEqual({ row: 6, col: 4 });
    copyModeKey(st, named("Left"), env);
    expect(st.cursor).toEqual({ row: 6, col: 3 });
    copyModeKey(st, key("k"), env);
    expect(st.cursor).toEqual({ row: 5, col: 3 });
  });

  test("cursor clamps at kept-row edges", () => {
    const { env, st } = entry(rows, { row: 0, col: 0 });
    copyModeKey(st, key("h"), env);
    copyModeKey(st, key("k"), env);
    expect(st.cursor).toEqual({ row: 0, col: 0 });
  });

  test("reveal scrolls only when the cursor leaves the viewport", () => {
    // viewportTop = maxOffset - offset = 7 - 0 = 7, rows 7..11 visible
    const { env, st } = entry(rows, { row: 8, col: 0 });
    copyModeKey(st, key("k"), env); // row 7, still visible
    expect(st.offsetFromBottom).toBe(0);
    copyModeKey(st, key("k"), env); // row 6 -> above viewport
    expect(st.cursor.row).toBe(6);
    expect(st.offsetFromBottom).toBe(1);
    expect(copyViewportTop(st)).toBe(6);
  });
});

describe("page and history motion", () => {
  const rows = Array.from({ length: 20 }, (_, i) => row(`r${i}`));

  test("PageUp moves cursor AND offset together (cursor keeps viewport pos)", () => {
    const { env, st } = entry(rows, { row: 15, col: 2 });
    // rows=5 -> full page = 3 lines
    copyModeKey(st, named("PageUp"), env);
    expect(st.cursor.row).toBe(12);
    expect(st.offsetFromBottom).toBe(3);
    copyModeKey(st, ctrl("u"), env); // half page = 2
    expect(st.cursor.row).toBe(10);
    expect(st.offsetFromBottom).toBe(5);
  });

  test("PageDown clamps cursor at last row and offset at 0", () => {
    const { env, st } = entry(rows, { row: 18, col: 0 }, 10);
    copyModeKey(st, named("PageDown"), env);
    expect(st.cursor.row).toBe(19);
    expect(st.offsetFromBottom).toBe(7);
  });

  test("g/G jump cursor and viewport to the extremes", () => {
    const { env, st } = entry(rows, { row: 10, col: 4 }, 5);
    copyModeKey(st, key("g"), env);
    expect(st.cursor.row).toBe(0);
    expect(st.offsetFromBottom).toBe(15);
    copyModeKey(st, key("G"), env);
    expect(st.cursor.row).toBe(19);
    expect(st.offsetFromBottom).toBe(0);
  });
});

describe("line motions", () => {
  test("0/$ land on first/last non-blank columns", () => {
    const rows = [row("   hi   "), row("x")];
    const padded = [...rows, ...Array.from({ length: 8 }, () => row(""))];
    const { env, st } = entry(padded, { row: 0, col: 5 });
    copyModeKey(st, key("0"), env);
    expect(st.cursor.col).toBe(0);
    copyModeKey(st, key("$"), env);
    expect(st.cursor.col).toBe(4); // 'i' at col 4
    copyModeKey(st, key("^"), env);
    expect(st.cursor.col).toBe(3); // first non-blank 'h'
  });
});

describe("word motions (atom classes)", () => {
  test("w treats punctuation as its own class run", () => {
    // "aa-bb cc" — w from 'a' lands on '-' (separator run), then 'b'
    const rows = [row("aa-bb cc"), ...Array.from({ length: 9 }, () => row(""))];
    const { env, st } = entry(rows, { row: 0, col: 0 });
    copyModeKey(st, key("w"), env);
    expect(st.cursor).toEqual({ row: 0, col: 2 }); // '-'
    copyModeKey(st, key("w"), env);
    expect(st.cursor).toEqual({ row: 0, col: 3 }); // 'b' of bb
    copyModeKey(st, key("b"), env);
    expect(st.cursor).toEqual({ row: 0, col: 2 });
  });

  test("W splits only on whitespace", () => {
    const rows = [row("aa-bb cc"), ...Array.from({ length: 9 }, () => row(""))];
    const { env, st } = entry(rows, { row: 0, col: 0 });
    copyModeKey(st, key("W"), env);
    expect(st.cursor).toEqual({ row: 0, col: 6 }); // 'c' of cc
  });

  test("words span soft-wrapped rows", () => {
    // a full-width wrapped row + continuation: one unbroken word run
    const rows = [
      row("aaaaaaaaaa", { softWrapped: true }),
      row("bbb", { wrapContinuation: true }),
      ...Array.from({ length: 8 }, () => row("")),
    ];
    const { env, st } = entry(rows, { row: 0, col: 0 });
    copyModeKey(st, key("e"), env); // end of the joined word
    expect(st.cursor.row).toBe(1);
  });
});

describe("paragraph motion", () => {
  test("{ } land on blank rows at column 0", () => {
    const rows = [
      row("a"), row("b"), row(""), row("c"), row("d"),
      ...Array.from({ length: 5 }, () => row("")),
    ];
    const { env, st } = entry(rows, { row: 4, col: 3 });
    copyModeKey(st, key("{"), env);
    expect(st.cursor).toEqual({ row: 2, col: 0 });
    copyModeKey(st, key("}"), env);
    expect(st.cursor.row).toBe(5); // next blank row (trailing blanks)
  });
});

describe("search", () => {
  const rows = [
    row("foo one"), row("bar two"), row("foo three"), row("baz"),
    ...Array.from({ length: 6 }, () => row("")),
  ];

  function search(env: CopyModeEnv, st: CopyModeState, q: string, dir: "forward" | "backward" = "forward") {
    copyModeKey(st, key(dir === "forward" ? "/" : "?"), env);
    for (const ch of q) copyModeKey(st, key(ch), env);
    return copyModeKey(st, named("Enter"), env);
  }

  test("/ finds the next match after the cursor and stores window state", () => {
    const { env, st } = entry(rows, { row: 0, col: 0 });
    search(env, st, "foo");
    expect(st.search?.total).toBe(2);
    // origin = cursor {0,0}; the match starting there is not strictly
    // after it, so the target is the second "foo" (row 2) — herdr semantics.
    expect(st.cursor.row).toBe(2);
    copyModeKey(st, key("n"), env);
    expect(st.cursor.row).toBe(0);
    copyModeKey(st, key("N"), env);
    expect(st.cursor.row).toBe(2);
  });

  test("smart-case: lowercase query matches either case", () => {
    const rows2 = [row("Foo"), ...Array.from({ length: 9 }, () => row(""))];
    const { env, st } = entry(rows2, { row: 0, col: 0 });
    search(env, st, "foo");
    expect(st.search?.total).toBe(1);
    search(env, st, "Foo");
    expect(st.search?.total).toBe(1);
  });

  test("? searches backward and wraps", () => {
    const { env, st } = entry(rows, { row: 3, col: 0 });
    search(env, st, "foo", "backward");
    expect(st.cursor.row).toBe(2);
    copyModeKey(st, key("n"), env);
    expect(st.cursor.row).toBe(0);
  });

  test("matches can span soft-wrapped rows", () => {
    // full-width wrapped row ending in "fo" + continuation starting "o":
    // the logical line is "abcdefghfoo rest" — "foo" crosses the wrap.
    const wrapped = [
      row("abcdefghfo", { softWrapped: true }),
      row("o rest", { wrapContinuation: true }),
      ...Array.from({ length: 8 }, () => row("")),
    ];
    const { env, st } = entry(wrapped, { row: 0, col: 0 });
    search(env, st, "foo");
    expect(st.search?.total).toBe(1);
    expect(st.cursor).toEqual({ row: 0, col: 8 });
  });
});

describe("selection and yank range", () => {
  const rows = Array.from({ length: 10 }, (_, i) => row(`r${i}`));

  test("v anchors char selection; range follows the cursor", () => {
    const { env, st } = entry(rows, { row: 5, col: 2 });
    copyModeKey(st, key("v"), env);
    copyModeKey(st, key("l"), env);
    copyModeKey(st, key("l"), env);
    const range = copyRange(st, env)!;
    expect(range).toEqual({
      start: { x: 2, y: 5 },
      end: { x: 4, y: 5 },
    });
  });

  test("V selects whole rows anchor..cursor at full width", () => {
    const { env, st } = entry(rows, { row: 5, col: 2 });
    copyModeKey(st, key("V"), env);
    copyModeKey(st, key("j"), env);
    const range = copyRange(st, env)!;
    expect(range.start).toEqual({ x: 0, y: 5 });
    expect(range.end).toEqual({ x: COLS - 1, y: 6 });
  });

  test("yank falls back to the current search match without a selection", () => {
    const rows2 = [row("foo"), row("bar"), ...Array.from({ length: 8 }, () => row(""))];
    const { env, st } = entry(rows2, { row: 0, col: 0 });
    copyModeKey(st, key("/"), env);
    copyModeKey(st, key("f"), env);
    copyModeKey(st, key("o"), env);
    copyModeKey(st, key("o"), env);
    copyModeKey(st, named("Enter"), env);
    const range = copyRange(st, env)!;
    expect(range.start).toEqual({ x: 0, y: 0 });
    expect(range.end).toEqual({ x: 2, y: 0 });
  });
});

describe("exit contract", () => {
  test("q exits without copy; y/Enter exit with copy", () => {
    const rows = Array.from({ length: 10 }, () => row("x"));
    const { env, st } = entry(rows, { row: 5, col: 0 });
    expect(copyModeKey(st, key("q"), env)).toEqual({ type: "exit", copy: false });
    expect(copyModeKey(st, key("y"), env)).toEqual({ type: "exit", copy: true });
    expect(copyModeKey(st, named("Enter"), env)).toEqual({ type: "exit", copy: true });
  });

  test("Esc clears dirty state first, then exits", () => {
    const rows = Array.from({ length: 10 }, () => row("x"));
    const { env, st } = entry(rows, { row: 5, col: 0 });
    copyModeKey(st, key("v"), env);
    expect(copyModeKey(st, named("Escape"), env).type).toBe("repaint");
    expect(st.selection).toBeNull();
    expect(copyModeKey(st, named("Escape"), env)).toEqual({ type: "exit", copy: false });
  });

  test("unrecognized keys are swallowed", () => {
    const rows = Array.from({ length: 10 }, () => row("x"));
    const { env, st } = entry(rows, { row: 5, col: 0 });
    expect(copyModeKey(st, key("z"), env)).toEqual({ type: "none" });
    expect(st.cursor).toEqual({ row: 5, col: 0 });
  });
});
