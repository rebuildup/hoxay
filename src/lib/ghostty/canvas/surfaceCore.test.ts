/**
 * Selection-commit contract (issue #440): the core distinguishes the
 * `selection_change` *notification* (fires for commits, clears and
 * invalidations) from `selection_commit` — the user-facing "a non-empty
 * local selection was just finished" signal emitted exactly once per
 * pointer-up commit, carrying the exact selected text. Never emitted for
 * drags in progress, ticks, scrolls, output, search selections, cancels or
 * empty clicks. Driven against a real libghostty-vt session, same as
 * session.test.ts.
 */
import { describe, expect, it } from "bun:test";
import { join } from "node:path";
import type { GhosttyThemeColors } from "../colors.ts";
import { createGhosttySessionWith, type GhosttySession } from "../session.ts";
import {
  SurfaceCore,
  type PointerInput,
  type SurfaceEffect,
  type SurfaceRect,
} from "./surfaceCore.ts";

const wasmPath = join(import.meta.dir, "../../../../shared/ghostty/libghostty-vt.wasm");
const compiled = await WebAssembly.compile(await Bun.file(wasmPath).arrayBuffer());

const COLORS: GhosttyThemeColors = {
  foreground: "#eeeeee",
  background: "#101010",
  cursor: "#ffcc00",
  ansi: Array.from({ length: 16 }, () => "#000000"),
};

const RECT: SurfaceRect = { left: 0, top: 0 };

function pointer(x: number, y: number): PointerInput {
  return { button: 0, shiftKey: false, ctrlKey: false, altKey: false, clientX: x, clientY: y };
}

function commits(effects: SurfaceEffect[]): string[] {
  return effects.flatMap((e) => (e.type === "selection_commit" ? [e.text] : []));
}

function changes(effects: SurfaceEffect[]): (string | null)[] {
  return effects.flatMap((e) => (e.type === "selection_change" ? [e.text] : []));
}

async function makeCore(): Promise<{ core: SurfaceCore; session: GhosttySession }> {
  const session = await createGhosttySessionWith(compiled, {
    cols: 20,
    rows: 6,
    scrollbackLines: 50,
  });
  const core = new SurfaceCore(session, {
    colors: COLORS,
    fontFamily: "monospace",
    fontSize: 10,
  });
  core.write("l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
  core.measure({
    hostWidth: 200,
    hostHeight: 120,
    advance: 10,
    probeLineHeight: 20,
    dpr: 1,
  });
  return { core, session };
}

/** one select drag: down at (x1,y1), move to (x2,y2), up there */
function drag(core: SurfaceCore, x1: number, y1: number, x2: number, y2: number, at: number) {
  const moveEffects = core.pointerMove(pointer(x2, y2), RECT).effects;
  const up = core.pointerUp({ ...pointer(x2, y2), at }, RECT);
  return { moveEffects, up: up.effects };
}

describe("surface core: selection commit (issue #440)", () => {
  it("emits selection_commit exactly once per drag release, after selection_change", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 105), RECT);
    const { moveEffects, up } = drag(core, 2, 105, 10, 45, 2100);

    // nothing commits while the drag is still in progress
    expect(commits(moveEffects)).toEqual([]);

    expect(commits(up)).toHaveLength(1);
    expect(changes(up)).toEqual([commits(up)[0] ?? null]);
    const text = core.getSelectionText().value;
    expect(text.length).toBeGreaterThan(0);
    expect(commits(up)[0]).toBe(text);
    // notification precedes the commit signal in the effect stream
    const changeAt = up.findIndex((e) => e.type === "selection_change");
    const commitAt = up.findIndex((e) => e.type === "selection_commit");
    expect(changeAt).toBeGreaterThanOrEqual(0);
    expect(commitAt).toBeGreaterThan(changeAt);

    // a second gesture commits again — once, not zero, not twice
    core.pointerDown(pointer(2, 105), RECT);
    const again = drag(core, 2, 105, 10, 65, 2600);
    expect(commits(again.up)).toHaveLength(1);
    session.dispose();
  });

  it("reverse drags commit the same selected text", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(10, 25), RECT);
    const { up } = drag(core, 10, 25, 2, 105, 2100);
    expect(commits(up)).toEqual([core.getSelectionText().value]);
    expect(commits(up)[0]!.length).toBeGreaterThan(0);
    session.dispose();
  });

  it("never commits on move ticks, output, scroll, search or cancel", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 105), RECT);
    core.pointerMove(pointer(10, 45), RECT);
    expect(commits(core.tick().effects)).toEqual([]);
    expect(commits(core.write("more output\r\n").effects)).toEqual([]);
    expect(commits(core.scrollBy(2).effects)).toEqual([]);
    expect(commits(core.wheel({ deltaX: 0, deltaY: 120, shiftKey: false, ctrlKey: false, altKey: false, clientX: 10, clientY: 10 }, RECT).effects)).toEqual([]);

    // a search-result selection is programmatic, not a user commit
    core.search("l7");
    const step = core.searchStep("older");
    expect(step.value).not.toBeNull();
    expect(commits(step.effects)).toEqual([]);
    expect(changes(step.effects)).toEqual([]);

    // pointercancel ends the gesture without a commit; the stray pointerup
    // that may follow finds no drag and emits nothing
    core.pointerCancel();
    expect(commits(core.pointerUp({ ...pointer(10, 45), at: 2200 }, RECT).effects)).toEqual([]);
    session.dispose();
  });

  it("a plain click (empty selection) commits nothing", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(4, 45), RECT);
    const up = core.pointerUp({ ...pointer(4, 45), at: 3000 }, RECT).effects;
    expect(changes(up)).toEqual([null]);
    expect(commits(up)).toEqual([]);
    session.dispose();
  });

  it("double-click word widening commits once with the word text", async () => {
    const { core, session } = await makeCore();
    // first click: count 1, empty selection cleared — no commit
    core.pointerDown(pointer(4, 45), RECT);
    const first = core.pointerUp({ ...pointer(4, 45), at: 4000 }, RECT).effects;
    expect(commits(first)).toEqual([]);
    // second quick click at the same cell: widens to the word under it
    core.pointerDown(pointer(4, 45), RECT);
    const second = core.pointerUp({ ...pointer(4, 45), at: 4200 }, RECT).effects;
    expect(commits(second)).toHaveLength(1);
    expect(commits(second)[0]).toBe(core.getSelectionText().value);
    expect(commits(second)[0]).toContain("l");
    session.dispose();
  });

  it("clearSelection notifies but never commits", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 105), RECT);
    drag(core, 2, 105, 10, 45, 2100);
    const cleared = core.clearSelection();
    expect(changes(cleared.effects)).toEqual([null]);
    expect(commits(cleared.effects)).toEqual([]);
    session.dispose();
  });
});

function fx(effects: SurfaceEffect[]) {
  return effects.flatMap((e) => (e.type === "render_selection_fx" ? [e] : []));
}

describe("surface core: selection fx (issue #441)", () => {
  it("enter fires once when the drag range first paints, commit once on release", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 45), RECT);
    // first move that makes the range non-empty
    const first = core.pointerMove(pointer(30, 45), RECT).effects;
    expect(fx(first).map((e) => e.kind)).toEqual(["enter"]);
    // later moves keep tracking geometry but do not re-fire enter
    const second = core.pointerMove(pointer(50, 65), RECT).effects;
    expect(fx(second)).toEqual([]);
    const up = core.pointerUp({ ...pointer(50, 65), at: 2100 }, RECT).effects;
    expect(fx(up).map((e) => e.kind)).toEqual(["commit"]);
    // the commit fx follows the commit signal in the effect stream
    const commitAt = up.findIndex((e) => e.type === "selection_commit");
    const fxAt = up.findIndex((e) => e.type === "render_selection_fx");
    expect(fxAt).toBeGreaterThan(commitAt);
    session.dispose();
  });

  it("a reverse drag that empties and re-grows the range re-fires enter", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 45), RECT);
    expect(fx(core.pointerMove(pointer(30, 45), RECT).effects).map((e) => e.kind)).toEqual(["enter"]);
    // drag back onto the anchor: the painted range collapses
    core.pointerMove(pointer(2, 45), RECT);
    // growing again in a different direction earns a fresh enter
    const regrow = core.pointerMove(pointer(30, 105), RECT).effects;
    expect(fx(regrow).map((e) => e.kind)).toEqual(["enter"]);
    session.dispose();
  });

  it("clearSelection offers the painted range a fade-out carrying its coordinates", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 45), RECT);
    drag(core, 2, 45, 30, 105, 2100);
    const cleared = fx(core.clearSelection().effects);
    expect(cleared.map((e) => e.kind)).toEqual(["clear"]);
    // the fade keeps the just-cleared range — the selection itself is gone
    expect(cleared[0]!.range).toBeDefined();
    expect(core.selectionRange).toBeNull();
    session.dispose();
  });

  it("a fresh pointerDown over a painted selection emits clear for the old range", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 45), RECT);
    drag(core, 2, 45, 30, 105, 2100);
    // second gesture starts while the first selection is still painted
    const down = core.pointerDown(pointer(4, 65), RECT).effects;
    const kinds = fx(down).map((e) => e.kind);
    expect(kinds).toEqual(["clear"]);
    expect(fx(down)[0]!.range).toBeDefined();
    session.dispose();
  });

  it("host scroll metadata that invalidates coordinates cancels the response", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 45), RECT);
    drag(core, 2, 45, 30, 105, 2100);
    // first report establishes the baseline; a viewport-row change means
    // the pane reflowed, so stored coordinates lose their identity
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 0, viewportRows: 6 });
    const invalidated = core.hostScrollChanged({
      offsetFromBottom: 0,
      maxOffsetFromBottom: 0,
      viewportRows: 99,
    }).effects;
    expect(fx(invalidated).map((e) => e.kind)).toEqual(["cancel"]);
    session.dispose();
  });

  it("an empty click emits no fx at all", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(4, 45), RECT);
    const up = core.pointerUp({ ...pointer(4, 45), at: 3000 }, RECT).effects;
    expect(fx(up)).toEqual([]);
    session.dispose();
  });
});

function scrollRequests(effects: SurfaceEffect[]) {
  return effects.flatMap((e) => (e.type === "scroll_request" ? [e] : []));
}

describe("surface core: commit settle on release during scroll flush (issue #639)", () => {
  /** drag to the bottom edge so tick() emits scroll_request, then release */
  async function edgeDrag() {
    const made = await makeCore();
    made.core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    made.core.pointerDown(pointer(2, 105), RECT);
    made.core.pointerMove(pointer(10, 105), RECT);
    expect(scrollRequests(made.core.tick().effects)).toHaveLength(1);
    return made;
  }

  it("defers the commit until the in-flight scroll flush goes quiet", async () => {
    const { core, session } = await edgeDrag();
    const staleText = core.getSelectionText().value;
    const up = core.pointerUp({ ...pointer(10, 105), at: 2100 }, RECT).effects;
    // no synchronous commit: the scroll flush may still be landing
    expect(commits(up)).toEqual([]);
    expect(changes(up)).toEqual([]);

    // the in-flight pane.scroll lands mid-settle: end keeps tracking, no commit yet
    core.hostScrollChanged({ offsetFromBottom: 1, maxOffsetFromBottom: 4, viewportRows: 6 });
    const mid = core.tick().effects;
    expect(commits(mid)).toEqual([]);
    expect(scrollRequests(mid)).toEqual([]);

    // once the viewport version stays quiet the commit lands exactly once,
    // carrying the final tracked text — not the stale pre-flush range
    let committed: string[] = [];
    for (let i = 0; i < 20 && committed.length === 0; i++) {
      committed = commits(core.tick().effects);
    }
    expect(committed).toHaveLength(1);
    expect(committed[0]).toBe(core.getSelectionText().value);
    expect(committed[0]!.length).toBeGreaterThan(0);
    expect(committed[0]).not.toBe(staleText);
    session.dispose();
  });

  it("also defers when the viewport moved mid-drag without edge auto-scroll", async () => {
    const { core, session } = await makeCore();
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    core.pointerDown(pointer(2, 45), RECT);
    core.pointerMove(pointer(10, 65), RECT);
    // a host scroll report arrives while the drag is still in progress
    core.hostScrollChanged({ offsetFromBottom: 1, maxOffsetFromBottom: 4, viewportRows: 6 });
    const up = core.pointerUp({ ...pointer(10, 65), at: 2100 }, RECT).effects;
    expect(commits(up)).toEqual([]);
    let committed: string[] = [];
    for (let i = 0; i < 20 && committed.length === 0; i++) {
      committed = commits(core.tick().effects);
    }
    expect(committed).toHaveLength(1);
    expect(committed[0]).toBe(core.getSelectionText().value);
    session.dispose();
  });

  it("a new pointerDown flushes the pending commit exactly once", async () => {
    const { core, session } = await edgeDrag();
    core.pointerUp({ ...pointer(10, 105), at: 2100 }, RECT);
    const down = core.pointerDown(pointer(2, 45), RECT).effects;
    expect(commits(down)).toHaveLength(1);
    // and the settle does not fire a second commit afterwards
    for (let i = 0; i < 20; i++) {
      expect(commits(core.tick().effects)).toEqual([]);
    }
    session.dispose();
  });

  it("clearSelection during the settle drops the commit entirely", async () => {
    const { core, session } = await edgeDrag();
    core.pointerUp({ ...pointer(10, 105), at: 2100 }, RECT);
    core.clearSelection();
    for (let i = 0; i < 20; i++) {
      expect(commits(core.tick().effects)).toEqual([]);
    }
    session.dispose();
  });
});

/* ---------------- issue #1255: keyboard scroll / selection chords ------- */

import type { KeyInput } from "./surfaceCore.ts";

function key(code: string, k: string, mods: Partial<Pick<KeyInput, "shiftKey" | "ctrlKey" | "altKey" | "metaKey">> = {}): KeyInput {
  return {
    code,
    key: k,
    keyCode: 0,
    repeat: false,
    shiftKey: mods.shiftKey ?? false,
    ctrlKey: mods.ctrlKey ?? false,
    altKey: mods.altKey ?? false,
    metaKey: mods.metaKey ?? false,
    isComposing: false,
  };
}

function inputs(effects: SurfaceEffect[]): string[] {
  return effects.flatMap((e) => (e.type === "input" ? [e.hex] : []));
}

function viewportRequests(effects: SurfaceEffect[]): number[] {
  return effects.flatMap((e) => (e.type === "scroll_viewport_request" ? [e.rows] : []));
}

function prevented(effects: SurfaceEffect[]): boolean {
  return effects.some((e) => e.type === "prevent_default");
}

describe("surface core: keyboard scroll/selection chords (issue #1255)", () => {
  it("non-mac Shift+Page/Home/End request host viewport scrolls", async () => {
    const { core, session } = await makeCore();
    const up = core.keyDown(key("PageUp", "PageUp", { shiftKey: true }));
    expect(prevented(up.effects)).toBe(true);
    // one viewport (6 rows) clamped to the 4 kept scrollback rows
    expect(viewportRequests(up.effects)).toEqual([4]);
    // the host moves the viewport and reports back; PageDown targets 0
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    const down = core.keyDown(key("PageDown", "PageDown", { shiftKey: true }));
    expect(viewportRequests(down.effects)).toEqual([0]);
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    const home = core.keyDown(key("Home", "Home", { shiftKey: true }));
    expect(viewportRequests(home.effects)).toEqual([4]);
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    const end = core.keyDown(key("End", "End", { shiftKey: true }));
    expect(viewportRequests(end.effects)).toEqual([0]);
    session.dispose();
  });

  it("non-mac Ctrl+Shift+A selects all kept history", async () => {
    const { core, session } = await makeCore();
    const r = core.keyDown(key("KeyA", "a", { shiftKey: true, ctrlKey: true }));
    expect(prevented(r.effects)).toBe(true);
    expect(changes(r.effects)).toEqual(["l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9"]);
    session.dispose();
  });

  it("mac super chords scroll and select; unbound super keys stay platform shortcuts", async () => {
    const session = await createGhosttySessionWith(compiled, {
      cols: 20,
      rows: 6,
      scrollbackLines: 50,
    });
    const core = new SurfaceCore(session, {
      colors: COLORS,
      fontFamily: "monospace",
      fontSize: 10,
      isMac: true,
    });
    core.write("l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    core.measure({ hostWidth: 200, hostHeight: 120, advance: 10, probeLineHeight: 20, dpr: 1 });

    const page = core.keyDown(key("PageUp", "PageUp", { metaKey: true }));
    expect(prevented(page.effects)).toBe(true);
    expect(viewportRequests(page.effects)).toEqual([4]);
    const home = core.keyDown(key("Home", "Home", { metaKey: true }));
    expect(viewportRequests(home.effects)).toEqual([4]);

    core.keyDown(key("KeyA", "a", { metaKey: true }));
    const j = core.keyDown(key("KeyJ", "j", { metaKey: true }));
    expect(prevented(j.effects)).toBe(true);

    // Cmd+Shift+J (write_screen_file) is not in the implemented subset —
    // it must not be consumed as a pane op
    const unbound = core.keyDown(key("KeyJ", "j", { metaKey: true, shiftKey: true }));
    expect(unbound.effects).toEqual([]);
    session.dispose();
  });

  it("shift+arrow adjusts the selection head, anchor stays", async () => {
    const { core, session } = await makeCore();
    core.selectAll();
    const adj = core.keyDown(key("ArrowLeft", "ArrowLeft", { shiftKey: true }));
    expect(prevented(adj.effects)).toBe(true);
    const range = adj.effects.find(
      (e): e is Extract<SurfaceEffect, { type: "render_set_selection" }> =>
        e.type === "render_set_selection",
    )?.range;
    expect(range?.end).toEqual({ x: 18, y: 9 });
    expect(range?.start).toEqual({ x: 0, y: 0 });
    session.dispose();
  });

  it("selection-gated chords fall through to the pane without a selection", async () => {
    const { core, session } = await makeCore();
    const r = core.keyDown(key("ArrowLeft", "ArrowLeft", { shiftKey: true }));
    expect(r.effects.some((e) => e.type === "input")).toBe(true);
    session.dispose();
  });

  it("read_only gates scroll chords but not selection", async () => {
    const session = await createGhosttySessionWith(compiled, {
      cols: 20,
      rows: 6,
      scrollbackLines: 50,
    });
    const core = new SurfaceCore(session, {
      colors: COLORS,
      fontFamily: "monospace",
      fontSize: 10,
      readOnly: true,
    });
    core.write("l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
    core.measure({ hostWidth: 200, hostHeight: 120, advance: 10, probeLineHeight: 20, dpr: 1 });
    const scroll = core.keyDown(key("PageUp", "PageUp", { shiftKey: true }));
    expect(viewportRequests(scroll.effects)).toEqual([]);
    const all = core.selectAll();
    expect(changes(all.effects)).toEqual(["l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9"]);
    session.dispose();
  });
});

/* ---------------- issue #1272: macOS send-text keybinds ----------------- */

async function makeMacCore(readOnly = false): Promise<{ core: SurfaceCore; session: GhosttySession }> {
  const session = await createGhosttySessionWith(compiled, {
    cols: 20,
    rows: 6,
    scrollbackLines: 50,
  });
  const core = new SurfaceCore(session, {
    colors: COLORS,
    fontFamily: "monospace",
    fontSize: 10,
    isMac: true,
    readOnly,
  });
  core.write("l0\r\nl1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6\r\nl7\r\nl8\r\nl9");
  core.measure({ hostWidth: 200, hostHeight: 120, advance: 10, probeLineHeight: 20, dpr: 1 });
  return { core, session };
}

describe("surface core: macOS send-text chords (issue #1272)", () => {
  it("alt+arrows emit ESC b/f and super+backspace emits \\x15", async () => {
    const { core, session } = await makeMacCore();
    // Ghostty's Darwin `.esc` bindings: ESC b / ESC f — readline word jump
    const left = core.keyDown(key("ArrowLeft", "ArrowLeft", { altKey: true }));
    expect(prevented(left.effects)).toBe(true);
    expect(inputs(left.effects)).toEqual(["1b62"]);
    const right = core.keyDown(key("ArrowRight", "ArrowRight", { altKey: true }));
    expect(inputs(right.effects)).toEqual(["1b66"]);
    // `.text` binding: super+⌫ → \x15 kill-line
    const kill = core.keyDown(key("Backspace", "Backspace", { metaKey: true }));
    expect(prevented(kill.effects)).toBe(true);
    expect(inputs(kill.effects)).toEqual(["15"]);
    session.dispose();
  });

  it("bindings stay off other platforms, extra modifiers and read_only", async () => {
    // non-mac keeps the encoder's \x1b[1;3D
    const { core: linux, session: s1 } = await makeCore();
    const r = linux.keyDown(key("ArrowLeft", "ArrowLeft", { altKey: true }));
    expect(inputs(r.effects)).toEqual(["1b5b313b3344"]);
    s1.dispose();

    const { core: mac, session: s2 } = await makeMacCore();
    // alt+shift+← is not the binding — the encoder handles it
    const shifted = mac.keyDown(key("ArrowLeft", "ArrowLeft", { altKey: true, shiftKey: true }));
    expect(inputs(shifted.effects)).toEqual(["1b5b313b3444"]);
    // super+←/→ would be \x01/\x05 in Ghostty, but hoxay claims
    // ⌘+Arrow for pane.focus_direction first — dead key, no effects
    const dead = mac.keyDown(key("ArrowLeft", "ArrowLeft", { metaKey: true }));
    expect(dead.effects).toEqual([]);
    s2.dispose();

    const { core: ro, session: s3 } = await makeMacCore(true);
    const gated = ro.keyDown(key("ArrowLeft", "ArrowLeft", { altKey: true }));
    expect(inputs(gated.effects)).toEqual([]);
    s3.dispose();
  });
});

/* ---------------- issue #1275: paste_from_selection -------------------- */

describe("surface core: paste_from_selection (issue #1275)", () => {
  // The selection clipboard is host-owned: the core only emits the
  // `selection_paste` request — the host resolves the app-global slot
  // (OSC 52 `selection` writes), never the live surface selection.
  function selectionPastes(effects: SurfaceEffect[]): number {
    return effects.filter((e) => e.type === "selection_paste").length;
  }

  it("mac super+shift+v requests a selection paste without pane bytes", async () => {
    const { core, session } = await makeMacCore();
    core.selectAll();
    const r = core.keyDown(key("KeyV", "v", { metaKey: true, shiftKey: true }));
    expect(prevented(r.effects)).toBe(true);
    expect(selectionPastes(r.effects)).toBe(1);
    expect(inputs(r.effects)).toEqual([]);
    session.dispose();
  });

  it("empty selection still consumes the chord; non-mac uses shift+insert", async () => {
    const { core: mac, session: s1 } = await makeMacCore();
    const empty = mac.keyDown(key("KeyV", "v", { metaKey: true, shiftKey: true }));
    expect(prevented(empty.effects)).toBe(true);
    expect(selectionPastes(empty.effects)).toBe(1);
    expect(inputs(empty.effects)).toEqual([]);
    s1.dispose();

    const { core, session } = await makeCore();
    core.selectAll();
    const ins = core.keyDown(key("Insert", "Insert", { shiftKey: true }));
    expect(prevented(ins.effects)).toBe(true);
    expect(selectionPastes(ins.effects)).toBe(1);
    expect(inputs(ins.effects)).toEqual([]);
    session.dispose();
  });

  it("middle-click requests a selection paste; read_only suppresses it", async () => {
    const { core, session } = await makeMacCore();
    const down = core.pointerDown({ ...pointer(10, 10), button: 1 }, RECT);
    expect(selectionPastes(down.effects)).toBe(1);
    core.pointerUp({ ...pointer(10, 10), button: 1, at: 0 }, RECT);
    session.dispose();

    const { core: ro, session: s2 } = await makeMacCore(true);
    const gated = ro.pointerDown({ ...pointer(10, 10), button: 1 }, RECT);
    expect(selectionPastes(gated.effects)).toBe(0);
    s2.dispose();
  });
});
