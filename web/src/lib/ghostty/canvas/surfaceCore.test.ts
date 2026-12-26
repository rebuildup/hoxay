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
  /** drag to the top edge so tick() emits scroll_viewport_request
   *  (issue #1636: with a host viewport the edge auto-scroll asks for an
   *  absolute `pane.scroll` target, never a relative scroll_request),
   *  then release */
  async function edgeDrag() {
    const made = await makeCore();
    made.core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    made.core.pointerDown(pointer(2, 105), RECT);
    made.core.pointerMove(pointer(10, 5), RECT);
    const tickEffects = made.core.tick().effects;
    expect(viewportRequests(tickEffects)).toEqual([1]);
    expect(scrollRequests(tickEffects)).toEqual([]);
    return made;
  }

  it("defers the commit until the in-flight scroll flush goes quiet", async () => {
    const { core, session } = await edgeDrag();
    const staleText = core.getSelectionText().value;
    const up = core.pointerUp({ ...pointer(10, 5), at: 2100 }, RECT).effects;
    // no synchronous commit: the scroll flush may still be landing
    expect(commits(up)).toEqual([]);
    expect(changes(up)).toEqual([]);

    // the in-flight pane.scroll lands mid-settle: the matching viewport
    // snapshot follows it on the attach stream (issue #1636), then the
    // end keeps tracking — no commit yet
    core.hostScrollChanged({ offsetFromBottom: 1, maxOffsetFromBottom: 4, viewportRows: 6 });
    core.write("");
    const mid = core.tick().effects;
    expect(commits(mid)).toEqual([]);
    expect(viewportRequests(mid)).toEqual([]);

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
    core.pointerUp({ ...pointer(10, 5), at: 2100 }, RECT);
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
    core.pointerUp({ ...pointer(10, 5), at: 2100 }, RECT);
    core.clearSelection();
    for (let i = 0; i < 20; i++) {
      expect(commits(core.tick().effects)).toEqual([]);
    }
    session.dispose();
  });
});

/* ---------------- issue #1255: keyboard scroll / selection chords ------- */

import { configureKeybinds } from "../../keybinds.ts";
import type { KeyInput } from "./surfaceCore.ts";

function key(
  code: string,
  k: string,
  mods: Partial<Pick<KeyInput, "shiftKey" | "ctrlKey" | "metaKey" | "altKey">> = {},
): KeyInput {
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

/* ------------- issue #1360: chords resolve through the effective registry - */

function inputs(effects: SurfaceEffect[]): string[] {
  return effects.flatMap((e) => (e.type === "input" ? [e.hex] : []));
}

describe("surface core: registry-driven terminal chords (issue #1360)", () => {
  it("send_text bindings deliver their payload through the input path", async () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          {
            action: "terminal.send_text",
            op: "bind",
            trigger: { key: "F13" },
            send: { text: "\u001b[200~" },
          },
        ],
      }),
    );
    try {
      const { core, session } = await makeCore();
      const r = core.keyDown(key("F13", "F13"));
      expect(prevented(r.effects)).toBe(true);
      // ESC[200~ — bracketed-paste start, delivered exactly once
      expect(inputs(r.effects)).toEqual(["1b5b3230307e"]);
      session.dispose();
    } finally {
      configureKeybinds(null);
    }
  });

  it("a user bind re-chords a terminal action and an unbind releases it", async () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          // Shift+F14 scrolls a page up (remapped terminal action)
          {
            action: "terminal.scroll_page_up",
            op: "bind",
            trigger: { key: "F14", mods: { shift: true } },
          },
          // the default non-mac Shift+PageUp trigger, spelled exactly
          {
            action: "terminal.scroll_page_up",
            op: "unbind",
            trigger: {
              key: "PageUp",
              os: "other",
              mods: { meta: false, ctrl: false, alt: false, shift: true },
            },
          },
        ],
      }),
    );
    try {
      const { core, session } = await makeCore();
      const remapped = core.keyDown(key("F14", "F14", { shiftKey: true }));
      expect(prevented(remapped.effects)).toBe(true);
      expect(viewportRequests(remapped.effects)).toEqual([4]);
      // the released chord falls through to the encoder like an
      // unbound key — input bytes, never a viewport request
      const released = core.keyDown(key("PageUp", "PageUp", { shiftKey: true }));
      expect(viewportRequests(released.effects)).toEqual([]);
      expect(inputs(released.effects).length).toBeGreaterThan(0);
      session.dispose();
    } finally {
      configureKeybinds(null);
    }
  });
});

describe("surface core: Ghostty Darwin send-text defaults (issue #1272)", () => {
  async function makeMacCore(): Promise<{ core: SurfaceCore; session: GhosttySession }> {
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
    return { core, session };
  }

  it("alt+arrows send ESC b/f and super+backspace sends \\x15", async () => {
    const { core, session } = await makeMacCore();
    const left = core.keyDown(key("ArrowLeft", "ArrowLeft", { altKey: true }));
    expect(prevented(left.effects)).toBe(true);
    expect(inputs(left.effects)).toEqual(["1b62"]);
    const right = core.keyDown(key("ArrowRight", "ArrowRight", { altKey: true }));
    expect(inputs(right.effects)).toEqual(["1b66"]);
    const kill = core.keyDown(key("Backspace", "Backspace", { metaKey: true }));
    expect(inputs(kill.effects)).toEqual(["15"]);
    session.dispose();
  });

  it("super+arrow stays unbound — cmd+arrow is claimed for pane focus", async () => {
    const { core, session } = await makeMacCore();
    const r = core.keyDown(key("ArrowLeft", "ArrowLeft", { metaKey: true }));
    expect(inputs(r.effects)).toEqual([]);
    expect(prevented(r.effects)).toBe(false);
    session.dispose();
  });

  it("off-mac the same keys keep the encoder's modified-arrow output", async () => {
    const { core, session } = await makeCore();
    const left = core.keyDown(key("ArrowLeft", "ArrowLeft", { altKey: true }));
    expect(inputs(left.effects)).toEqual(["1b5b313b3344"]);
    const right = core.keyDown(key("ArrowRight", "ArrowRight", { altKey: true }));
    expect(inputs(right.effects)).toEqual(["1b5b313b3343"]);
    session.dispose();
  });
});

describe("surface core: paste_from_selection (issue #1275)", () => {
  function selectionPastes(effects: SurfaceEffect[]): number {
    return effects.filter((e) => e.type === "selection_paste").length;
  }

  it("macOS super+shift+v emits selection_paste and prevents default", async () => {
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
    const r = core.keyDown(key("KeyV", "v", { metaKey: true, shiftKey: true }));
    expect(selectionPastes(r.effects)).toBe(1);
    expect(prevented(r.effects)).toBe(true);
    // the chord never reaches the encoder — no input bytes
    expect(inputs(r.effects)).toEqual([]);
    session.dispose();
  });

  it("non-mac shift+Insert emits selection_paste", async () => {
    const { core, session } = await makeCore();
    const r = core.keyDown(key("Insert", "Insert", { shiftKey: true }));
    expect(selectionPastes(r.effects)).toBe(1);
    expect(prevented(r.effects)).toBe(true);
    session.dispose();
  });

  it("read_only suppresses the pane write", async () => {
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
      readOnly: true,
    });
    const r = core.keyDown(key("KeyV", "v", { metaKey: true, shiftKey: true }));
    // gated pane op falls through like an unencodable chord — the
    // meta early-return swallows it without prevent_default
    expect(selectionPastes(r.effects)).toBe(0);
    session.dispose();
  });

  it("middle-click requests a selection paste; read_only suppresses it", async () => {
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
    const down = core.pointerDown({ ...pointer(10, 10), button: 1 }, RECT);
    expect(selectionPastes(down.effects)).toBe(1);
    core.pointerUp({ ...pointer(10, 10), button: 1, at: 0 }, RECT);
    session.dispose();

    const gatedSession = await createGhosttySessionWith(compiled, {
      cols: 20,
      rows: 6,
      scrollbackLines: 50,
    });
    const ro = new SurfaceCore(gatedSession, {
      colors: COLORS,
      fontFamily: "monospace",
      fontSize: 10,
      isMac: true,
      readOnly: true,
    });
    const gated = ro.pointerDown({ ...pointer(10, 10), button: 1 }, RECT);
    expect(selectionPastes(gated.effects)).toBe(0);
    gatedSession.dispose();
  });
});

describe("surface core: write_*_file emit=copy (issue #1276)", () => {
  function writeFiles(effects: SurfaceEffect[]): string[] {
    return effects.flatMap((e) => (e.type === "write_file" ? [e.text] : []));
  }

  it("super+ctrl+shift+j dumps the screen, never the scrollback", async () => {
    const { core, session } = await makeCore();
    const r = core.keyDown(
      key("KeyJ", "j", { metaKey: true, ctrlKey: true, shiftKey: true }),
    );
    expect(prevented(r.effects)).toBe(true);
    expect(inputs(r.effects)).toEqual([]);
    const dumps = writeFiles(r.effects);
    expect(dumps).toHaveLength(1);
    // 10 rows on a 6-row screen: l0..l3 scrolled back, l4..l9 visible
    expect(dumps[0]).toContain("l9");
    expect(dumps[0]).not.toContain("l0");
    session.dispose();
  });

  it("a user-bound write_scrollback_file dumps only the scrollback", async () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          {
            action: "terminal.write_scrollback_file",
            op: "bind",
            trigger: { key: "F13" },
          },
        ],
      }),
    );
    try {
      const { core, session } = await makeCore();
      const r = core.keyDown(key("F13", "F13"));
      expect(prevented(r.effects)).toBe(true);
      const dumps = writeFiles(r.effects);
      expect(dumps).toHaveLength(1);
      expect(dumps[0]).toContain("l0");
      expect(dumps[0]).toContain("l3");
      expect(dumps[0]).not.toContain("l9");
      session.dispose();
    } finally {
      configureKeybinds(null);
    }
  });

  it("a user-bound write_selection_file dumps the selection; none emits nothing", async () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          {
            action: "terminal.write_selection_file",
            op: "bind",
            trigger: { key: "F13" },
          },
        ],
      }),
    );
    try {
      const { core, session } = await makeCore();
      // no selection yet — Ghostty's UNAVAILABLE read: consumed, no dump
      const empty = core.keyDown(key("F13", "F13"));
      expect(prevented(empty.effects)).toBe(true);
      expect(writeFiles(empty.effects)).toEqual([]);

      core.selectAll();
      const r = core.keyDown(key("F13", "F13"));
      const dumps = writeFiles(r.effects);
      expect(dumps).toHaveLength(1);
      expect(dumps[0]).toContain("l0");
      expect(dumps[0]).toContain("l9");
      session.dispose();
    } finally {
      configureKeybinds(null);
    }
  });
});

describe("surface core: search chords (issue #1414)", () => {
  function searchSelections(effects: SurfaceEffect[]): string[] {
    return effects.flatMap((e) => (e.type === "search_selection" ? [e.text] : []));
  }
  function endSearches(effects: SurfaceEffect[]): number {
    return effects.filter((e) => e.type === "end_search").length;
  }

  it("super+e emits the selection text as search_selection", async () => {
    const { core, session } = await makeCore();
    core.selectAll();
    const text = core.getSelectionText().value;
    expect(text.length).toBeGreaterThan(0);
    const r = core.keyDown(key("KeyE", "e", { metaKey: true }));
    expect(prevented(r.effects)).toBe(true);
    expect(inputs(r.effects)).toEqual([]);
    expect(searchSelections(r.effects)).toEqual([text]);
    session.dispose();
  });

  it("super+e without a selection falls through like Ghostty's return false", async () => {
    const { core, session } = await makeCore();
    const r = core.keyDown(key("KeyE", "e", { metaKey: true }));
    expect(searchSelections(r.effects)).toEqual([]);
    expect(prevented(r.effects)).toBe(false);
    session.dispose();
  });

  it("navigate_search steps matches only while a search is active", async () => {
    const { core, session } = await makeCore();
    // no active search — super+g falls through (Ghostty self.search == null)
    const idle = core.keyDown(key("KeyG", "g", { metaKey: true }));
    expect(prevented(idle.effects)).toBe(false);

    core.search("l5");
    const next = core.keyDown(key("KeyG", "g", { metaKey: true }));
    expect(prevented(next.effects)).toBe(true);
    expect(next.effects.some((e) => e.type === "render_set_selection")).toBe(true);
    const prev = core.keyDown(key("KeyG", "G", { metaKey: true, shiftKey: true }));
    expect(prevented(prev.effects)).toBe(true);

    // clearing the query disarms the gate — Ghostty search("") stops it
    core.search("");
    const after = core.keyDown(key("KeyG", "g", { metaKey: true }));
    expect(prevented(after.effects)).toBe(false);
    session.dispose();
  });

  it("end_search emits end_search only while a search is active", async () => {
    const { core, session } = await makeCore();
    const idle = core.keyDown(key("KeyF", "F", { metaKey: true, shiftKey: true }));
    expect(endSearches(idle.effects)).toBe(0);
    expect(prevented(idle.effects)).toBe(false);

    core.search("l5");
    const r = core.keyDown(key("KeyF", "F", { metaKey: true, shiftKey: true }));
    expect(endSearches(r.effects)).toBe(1);
    expect(prevented(r.effects)).toBe(true);

    // consumed once — a second press finds no active search
    const again = core.keyDown(key("KeyF", "F", { metaKey: true, shiftKey: true }));
    expect(endSearches(again.effects)).toBe(0);
    expect(prevented(again.effects)).toBe(false);
    session.dispose();
  });
});

describe("surface core: keyboard protocol (issue #1429)", () => {
  it("applies herdr DirectTerminalKeyboardProtocol to the engine", async () => {
    const { core, session } = await makeCore();
    expect(session.modes().kittyFlags).toBe(0);

    core.setKeyboardProtocol(15, 2);
    expect(session.modes().kittyFlags).toBe(15);

    // flags above the u5 the CSI = sequence can carry are masked off
    core.setKeyboardProtocol(0xffff, 0);
    expect(session.modes().kittyFlags).toBe(0x1f);

    // flags=0 restores legacy encoding
    core.setKeyboardProtocol(0, 0);
    expect(session.modes().kittyFlags).toBe(0);
    session.dispose();
  });
});

describe("surface core: edge auto-scroll with a host viewport (issue #1636)", () => {
  it("requests an absolute pane.scroll target, never a relative scroll_request", async () => {
    const { core, session } = await makeCore();
    core.hostScrollChanged({ offsetFromBottom: 2, maxOffsetFromBottom: 4, viewportRows: 6 });
    core.pointerDown(pointer(2, 105), RECT);
    core.pointerMove(pointer(10, 105), RECT);
    const down = core.tick().effects;
    // bottom edge, one line toward the bottom: offset 2 -> target 1
    expect(viewportRequests(down)).toEqual([1]);
    expect(scrollRequests(down)).toEqual([]);

    // the host has not reported the move yet, so the next tick repeats
    // the same absolute target — still no relative request
    const again = core.tick().effects;
    expect(viewportRequests(again)).toEqual([1]);
    expect(scrollRequests(again)).toEqual([]);

    // flip to the top edge: offset 2 -> target 3
    core.pointerMove(pointer(10, 5), RECT);
    const up = core.tick().effects;
    expect(viewportRequests(up)).toEqual([3]);
    expect(scrollRequests(up)).toEqual([]);

    // parked at the max offset the request clamps and goes quiet
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    core.pointerMove(pointer(10, 5), RECT);
    const clamped = core.tick().effects;
    expect(viewportRequests(clamped)).toEqual([]);
    expect(scrollRequests(clamped)).toEqual([]);
    session.dispose();
  });

  it("keeps the relative scroll_request contract without a host viewport", async () => {
    const { core, session } = await makeCore();
    core.pointerDown(pointer(2, 105), RECT);
    core.pointerMove(pointer(10, 105), RECT);
    const fx = core.tick().effects;
    expect(scrollRequests(fx)).toHaveLength(1);
    expect(viewportRequests(fx)).toEqual([]);
    session.dispose();
  });
});

describe("surface core: selection survives host scroll on the snapshot stream (issue #1636)", () => {
  /** attach-stream emulation: a `scrollbackLines: 0` engine holds only the
   *  displayed viewport, and every host scroll is followed by a snapshot
   *  write delivering the newly visible rows — the same contract the real
   *  attach stream gives `textOf`/`rowContinues`. */
  async function makeAttachCore() {
    const session = await createGhosttySessionWith(compiled, {
      cols: 20,
      rows: 6,
      scrollbackLines: 0,
    });
    const core = new SurfaceCore(session, {
      colors: COLORS,
      fontFamily: "monospace",
      fontSize: 10,
    });
    core.measure({
      hostWidth: 200,
      hostHeight: 120,
      advance: 10,
      probeLineHeight: 20,
      dpr: 1,
    });
    return { core, session };
  }

  /** deliver a viewport snapshot: `lines` are the six displayed rows,
   *  oldest first */
  function snapshot(core: SurfaceCore, lines: string[]) {
    return core.write("\x1b[2J\x1b[H" + lines.join("\r\n"));
  }

  const L = (n: number) => `l${n}`;

  it("does not yank replacement text from a reused snapshot row", async () => {
    const { core, session } = await makeAttachCore();
    try {
      for (const line of ["hello world", "hello WRONG"]) {
        const rows = ["hello world", "one", "two", "three", "four", "five"];
        snapshot(core, rows);
        core.enterScrollbackMode();
        for (const ch of "/world") core.scrollbackKey({ kind: "char", ch });
        core.scrollbackKey({ kind: "named", name: "Enter" });
        snapshot(core, [line, ...rows.slice(1)]);
        const out = core.scrollbackKey({ kind: "char", ch: "y" });
        expect(out.effects.filter((e) => e.type === "scrollback_yank")).toEqual(
          line === rows[0] ? [{ type: "scrollback_yank", text: "world" }] : [],
        );
      }
    } finally {
      session.dispose();
    }
  });

  it("copy returns the same text after the selected rows scroll out of the viewport", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    // quiet frames accumulate the content anchors binding verification
    // needs (issue #1636 audit)
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    // select l5..l7 (screen rows 1..3, full width)
    core.pointerDown(pointer(0, 25), RECT);
    drag(core, 0, 25, 19, 65, 2100);
    const before = core.getSelectionText().value;
    expect(before).toBe("l5\nl6\nl7");

    // scroll to the top: l6/l7 leave the engine viewport entirely
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    expect(core.getSelectionText().value).toBe(before);

    // and back down — still the same text, never engine-row leftovers
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    expect(core.getSelectionText().value).toBe(before);
    session.dispose();
  });

  it("the committed selection_change text survives the scroll flush", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    core.pointerDown(pointer(0, 85), RECT);
    const { up } = drag(core, 0, 85, 19, 105, 2100);
    expect(commits(up)).toEqual(["l8\nl9"]);

    // a later scroll must not rewrite what the commit already captured
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    expect(core.getSelectionText().value).toBe("l8\nl9");
    session.dispose();
  });

  it("select_all covers the displayed logical rows and follows scrolls", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    const all = core.selectAll().effects;
    expect(changes(all)).toEqual(["l4\nl5\nl6\nl7\nl8\nl9"]);

    core.hostScrollChanged({ offsetFromBottom: 2, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [2, 3, 4, 5, 6, 7].map(L));
    expect(core.getSelectionText().value).toBe("l4\nl5\nl6\nl7\nl8\nl9");
    session.dispose();
  });

  it("a drag released before the scroll still tracks content, not stale rows", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    // drag from l5 to the bottom edge and tick once so the edge
    // auto-scroll request arms the post-release settle (issue #639)
    core.pointerDown(pointer(0, 25), RECT);
    core.pointerMove(pointer(19, 105), RECT);
    core.tick();
    core.pointerUp({ ...pointer(19, 105), at: 2100 }, RECT);
    core.hostScrollChanged({ offsetFromBottom: 1, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [3, 4, 5, 6, 7, 8].map(L));
    let committed: string[] = [];
    for (let i = 0; i < 20 && committed.length === 0; i++) {
      committed = commits(core.tick().effects);
    }
    expect(committed).toHaveLength(1);
    // pointer sits on the last viewport row: after the scroll that row
    // shows l8, so the selection ends at l8 — never at stale engine rows
    expect(committed[0]).toBe("l5\nl6\nl7\nl8");
    session.dispose();
  });

  it("binds the reported viewport once content verifies (frame-first ordering)", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    // `pane.scroll_changed` is a poll on a different connection than the
    // attach stream, and the post-scroll frame usually lands *first* —
    // the ordering the #1636 audit flagged. The frame binding only
    // moves once engine content proves the reported window; the report
    // then binds on arrival and no further frame is required.
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });

    const all = core.selectAll().effects;
    expect(changes(all)).toEqual(["l0\nl1\nl2\nl3\nl4\nl5"]);
    expect(core.getSelectionText().value).toBe("l0\nl1\nl2\nl3\nl4\nl5");
    session.dispose();
  });

  it("keeps committed selection text when the frame beats the report", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    core.pointerDown(pointer(0, 25), RECT);
    drag(core, 0, 25, 19, 65, 2100);
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");

    // frame first, report second: the write between them carries the
    // new viewport while metrics still describe the old one — cache
    // maintenance must not read engine rows in that window
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });

    // l6/l7 left the viewport and keep their captured text; l5 is
    // still displayed and re-reads to the same content — never the
    // stale-metrics rows the in-between frame showed
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");
    session.dispose();
  });

  it("suppresses selection text while a scroll report is unverified", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    core.pointerDown(pointer(0, 25), RECT);
    drag(core, 0, 25, 19, 65, 2100);
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");

    // report first: content still sits on the confirmed window, so the
    // kept selection keeps answering correctly while the matching
    // frame is in flight — never a wrong-window text
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");

    // an intermediate frame contradicts both the pending candidate and
    // the confirmed window — overlays suppress rather than answer from
    // unverified rows
    snapshot(core, [90, 91, 92, 93, 94, 95].map(L));
    expect(core.getSelectionText().value).toBe("");

    // verification cannot converge, so the bounded fallback adopts the
    // report — an adopted-unverified window stays suppressed until
    // content proves it
    snapshot(core, [90, 91, 92, 93, 94, 95].map(L));
    expect(core.getSelectionText().value).toBe("");

    // the real post-scroll frame verifies the adopted window and the
    // kept selection resolves again
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");
    session.dispose();
  });

  it("drops the selection when scrollback rows shift under unchanged metrics", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });

    // select logical rows 0-1 — scrollback rows (`y < max` = 4), which
    // upstream guarantees are immutable once written
    core.pointerDown(pointer(0, 5), RECT);
    drag(core, 0, 5, 19, 25, 2100);
    expect(core.getSelectionText().value).toBe("l0\nl1");

    // an append+prune at the scrollback cap leaves `max` unchanged and
    // emits no scroll report, yet every kept row shifted one position —
    // the engine now shows l1..l6 under identical metrics. The drift
    // first suppresses overlays; strikes may only count once the
    // scroll-report poll window has passed (SCROLL_STRIKE_MIN_TICKS) so
    // in-flight scroll frames cannot fake an identity break. Two
    // settled revalidations then prove the shift (one mismatch can
    // still be pre-scroll content).
    snapshot(core, [1, 2, 3, 4, 5, 6].map(L));
    snapshot(core, [1, 2, 3, 4, 5, 6].map(L));
    for (let i = 0; i < 16; i++) core.tick();
    snapshot(core, [1, 2, 3, 4, 5, 6].map(L));
    const fx = snapshot(core, [1, 2, 3, 4, 5, 6].map(L));

    // the mismatch is detected as an identity break: the selection is
    // dropped explicitly rather than silently retargeted to l1/l2
    expect(core.selectionRange).toBeNull();
    expect(changes(fx.effects)).toContain(null);
    expect(core.getSelectionText().value).toBe("");
    session.dispose();
  });

  it("keeps the selection through a transient scrollback re-read", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));

    core.pointerDown(pointer(0, 5), RECT);
    drag(core, 0, 5, 19, 25, 2100);
    expect(core.getSelectionText().value).toBe("l0\nl1");

    // one settled revalidation can still observe an in-flight frame
    // whose content lags the reported metrics — the shifted read is a
    // candidate break, not proof. The selection must survive it and
    // heal once the true rows repaint.
    snapshot(core, [1, 2, 3, 4, 5, 6].map(L));
    snapshot(core, [1, 2, 3, 4, 5, 6].map(L));
    expect(core.selectionRange).not.toBeNull();
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    expect(core.selectionRange).not.toBeNull();
    expect(core.getSelectionText().value).toBe("l0\nl1");
    session.dispose();
  });

  it("lets a new local drag replace a suppressed screen selection", async () => {
    for (const ticks of [0, 80]) {
      for (const output of [false, true]) {
        const { core, session } = await makeAttachCore();
        try {
          snapshot(core, ["A", "A", "A", "TARGET", "OTHER", "Z"]);
          core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
          core.pointerDown(pointer(0, 65), RECT);
          drag(core, 0, 65, 195, 65, 2100);
          expect(core.getSelectionText().value).toBe("TARGET");
          core.write("\x1b[4;1HCHANGE");
          for (let i = 0; i < ticks; i++) core.tick();
          if (output) core.write("\x1b[6;1HOUTPUT");
          expect(core.getSelectionText().value).toBe("");
          core.write("\x1b[?1000h");
          core.pointerDown(pointer(0, 85), RECT);
          expect(core.selectionRange?.start.y).toBe(7);
          core.write("\x1b[?1000l");
          core.pointerDown(pointer(0, 85), RECT);
          drag(core, 0, 85, 195, 85, 3200);
          expect(core.getSelectionText().value).toBe("OTHER");
          expect(core.selectionRange?.start.y).toBe(8);
        } finally {
          session.dispose();
        }
      }
    }
  });

  it("does not commit pending same-top reports before the frame", async () => {
    for (const [offset, max] of [[1, 4], [2, 5]] as const) {
      const { core, session } = await makeAttachCore();
      try {
        snapshot(core, ["one", "two", "three", "TARGET", "OTHER", "Z"]);
        core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
        core.pointerDown(pointer(0, 65), RECT);
        drag(core, 0, 65, 195, 65, 2100);
        for (const [o, m] of [[1, 4], [offset, max]] as const) {
          const report = core.hostScrollChanged({ offsetFromBottom: o, maxOffsetFromBottom: m, viewportRows: 6 });
          expect(report.effects.some(e => e.type === "render_set_viewport_shift")).toBe(false);
          expect(core.getSelectionText().value).toBe("TARGET");
        }
        const frame = snapshot(core, ["OLD", "one", "two", "three", "TARGET", "OUTPUT"]);
        expect(frame.effects).toContainEqual({ type: "render_set_viewport_shift", shift: -3 });
        expect(core.getSelectionText().value).toBe("TARGET");
      } finally {
        session.dispose();
      }
    }
  });

  for (const frameFirst of [false, true]) {
    it(`keeps repeated rows bound to the selected slice (frameFirst=${frameFirst})`, async () => {
      const { core, session } = await makeAttachCore();
      const next = ["OLD", "A", "A", "A", "TARGET", "OUTPUT"];
      const report = (offset: number, max: number) =>
        core.hostScrollChanged({ offsetFromBottom: offset, maxOffsetFromBottom: max, viewportRows: 6 });
      const select = (y: number) => {
        core.pointerDown(pointer(0, y), RECT);
        drag(core, 0, y, 195, y, 2100);
        expect(core.selectionRange?.start.y).toBe(7);
        expect(core.getSelectionText().value).toBe("TARGET");
      };
      try {
        snapshot(core, ["A", "A", "A", "TARGET", "OTHER", "Z"]);
        report(0, 4);
        select(65);
        if (frameFirst) {
          snapshot(core, next);
          expect(core.getSelectionText().value).toBe("");
        }
        for (const [offset, max] of [[1, 4], [1, 4], [2, 5]] as const) {
          report(offset, max);
          select(frameFirst ? 85 : 65);
        }
        if (!frameFirst) snapshot(core, next);
        expect(core.getSelectionText().value).toBe("TARGET");
        select(85);
      } finally {
        session.dispose();
      }
    });
  }

  it("stays consistent across interleaved reports and snapshots", async () => {
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    // quiet frames accumulate the content anchors binding verification
    // needs (issue #1636 audit)
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    // alternate both transport orderings the audit flagged: report
    // first vs frame first, with matching snapshots each step
    const steps: Array<[number, boolean]> = [
      [1, true],
      [3, false],
      [0, true],
      [4, false],
      [2, true],
    ];
    for (const [offset, reportFirst] of steps) {
      const top = 4 - offset;
      const lines = [top, top + 1, top + 2, top + 3, top + 4, top + 5].map(L);
      const scroll = () =>
        core.hostScrollChanged({
          offsetFromBottom: offset,
          maxOffsetFromBottom: 4,
          viewportRows: 6,
        });
      if (reportFirst) {
        scroll();
        snapshot(core, lines);
      } else {
        snapshot(core, lines);
        scroll();
      }
      // let the binding settle: a verified bind needs the matching
      // frame, an unverified one the bounded fallback; quiet frames
      // then re-capture anchors under the confirmed window
      snapshot(core, lines);
      snapshot(core, lines);
    }

    // final viewport: offset 2 -> logical top 2 -> displayed l2..l7
    core.selectAll();
    expect(core.getSelectionText().value).toBe("l2\nl3\nl4\nl5\nl6\nl7");
    session.dispose();
  });

  it("suppression timeout never restores an unverified selection", async () => {
    // issue #1636 audit (RC.5): a frame-first scroll leaves the binding
    // suppressed; when the report and further frames never arrive, the
    // suppression deadline must NOT restore overlays — tick count is
    // not row-identity evidence. The kept selection stays suppressed
    // until the delayed report verifies and restores it verbatim.
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    core.pointerDown(pointer(0, 25), RECT);
    drag(core, 0, 25, 19, 65, 2100);
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");

    // frame first, report never arrives: drift suppresses immediately
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    expect(core.getSelectionText().value).toBe("");

    // cross the suppression deadline with no report and no writes:
    // the selection is still live, so nothing may be restored — no
    // wash range, no selection text, no copy bytes
    let restored = false;
    for (let i = 0; i < 80; i++) {
      restored ||= core.tick().effects.some(
        (e) =>
          (e.type === "render_set_selection" && e.range !== null) ||
          (e.type === "selection_change" && e.text !== null),
      );
    }
    expect(restored).toBe(false);
    expect(core.selectionRange).not.toBeNull();
    expect(core.getSelectionText().value).toBe("");

    // the delayed report arrives: content already sits on its window,
    // so the verified bind restores the original selection verbatim
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");
    session.dispose();
  });

  it("pending and suppression timeouts keep the selection suppressed", async () => {
    // issue #1636 audit (RC.5): the reverse ordering — report first,
    // matching frame never arrives. The pending deadline adopts the
    // reported metrics *suppressed*; crossing the suppression deadline
    // afterwards must still not restore the selection, and the late
    // frame then verifies and restores it.
    const { core, session } = await makeAttachCore();
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    core.hostScrollChanged({ offsetFromBottom: 0, maxOffsetFromBottom: 4, viewportRows: 6 });
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));
    snapshot(core, [4, 5, 6, 7, 8, 9].map(L));

    core.pointerDown(pointer(0, 25), RECT);
    drag(core, 0, 25, 19, 65, 2100);
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");

    // report first: content still verifies the confirmed window, so
    // the selection keeps answering while the candidate is pending
    core.hostScrollChanged({ offsetFromBottom: 4, maxOffsetFromBottom: 4, viewportRows: 6 });
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");

    // the frame never arrives: the pending deadline adopts the report
    // suppressed, and the suppression deadline after it must not
    // restore the selection either
    let restored = false;
    for (let i = 0; i < 170; i++) {
      restored ||= core.tick().effects.some(
        (e) =>
          (e.type === "render_set_selection" && e.range !== null) ||
          (e.type === "selection_change" && e.text !== null),
      );
    }
    expect(core.selectionRange).not.toBeNull();
    expect(core.getSelectionText().value).toBe("");
    expect(restored).toBe(false);

    // the delayed frame lands: it verifies the adopted window and the
    // kept selection resolves again
    snapshot(core, [0, 1, 2, 3, 4, 5].map(L));
    expect(core.getSelectionText().value).toBe("l5\nl6\nl7");
    session.dispose();
  });
});
