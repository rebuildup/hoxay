import { afterEach, describe, expect, test } from "bun:test";

/*
 * Canonical keybinding registry contract (issues #1287/#1278/#1279):
 * `shared/keybinds.json` is the single source both dispatch
 * (`matchKeybind`) and the help overlay (`helpRows`) resolve through,
 * so the advertised chords are exactly the dispatched ones. Tests pin
 * the platform resolution (⌘ vs Ctrl, mac-only bindings), the
 * per-context dispatch sets, and the leg-availability filter that
 * keeps unreachable chords out of the help list.
 */
import {
  helpRows,
  keybindActions,
  keybindHint,
  matchKeybind,
  KEYBIND_GROUPS,
} from "./keybinds.ts";

const originalPlatform = navigator.platform;

function setPlatform(platform: string) {
  Object.defineProperty(navigator, "platform", { value: platform, configurable: true });
}

function keyEvent(
  key: string,
  mods: { meta?: boolean; ctrl?: boolean; alt?: boolean; shift?: boolean } = {},
): KeyboardEvent {
  return {
    key,
    metaKey: mods.meta ?? false,
    ctrlKey: mods.ctrl ?? false,
    altKey: mods.alt ?? false,
    shiftKey: mods.shift ?? false,
  } as KeyboardEvent;
}

afterEach(() => setPlatform(originalPlatform));

describe("matchKeybind — macOS", () => {
  test("global chords resolve to their actions", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("k", { meta: true }), "global")?.action.id).toBe("app.palette");
    expect(matchKeybind(keyEvent("k", { ctrl: true }), "global")?.action.id).toBe("app.palette");
    expect(matchKeybind(keyEvent("/", { meta: true }), "global")?.action.id).toBe("app.help");
    expect(matchKeybind(keyEvent("b", { meta: true }), "global")?.action.id).toBe("app.sidebar");
  });

  test("help chord follows the mod rule and alt vetoes", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("/", { ctrl: true }), "global")?.action.id).not.toBe("app.help");
    expect(matchKeybind(keyEvent("/", { meta: true, alt: true }), "global")?.action.id).not.toBe("app.help");
    expect(matchKeybind(keyEvent("/"), "global")).toBeNull();
  });

  test("⌥⌘B does not reach the sidebar — right_panel is herdr-ui-only", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("b", { meta: true, alt: true }), "global")).toBeNull();
    expect(matchKeybind(keyEvent("b", { meta: true, alt: true }), "global", "herdr-ui")?.action.id).toBe("app.right_panel");
  });

  test("canvas arrows carry the direction arg", () => {
    setPlatform("MacIntel");
    const left = matchKeybind(keyEvent("ArrowLeft", { meta: true }), "canvas");
    expect(left?.action.id).toBe("pane.focus_direction");
    expect(left?.arg).toBe("left");
    expect(matchKeybind(keyEvent("ArrowDown", { meta: true }), "canvas")?.arg).toBe("down");
    // ctrl+alt is the non-mac chord — rejected on macOS.
    expect(matchKeybind(keyEvent("ArrowLeft", { ctrl: true, alt: true }), "canvas")).toBeNull();
  });

  test("pane find accepts both chord shapes", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("f", { meta: true }), "pane")?.action.id).toBe("pane.find");
    expect(matchKeybind(keyEvent("f", { meta: true, shift: true }), "pane")?.action.id).toBe("pane.find");
    expect(matchKeybind(keyEvent("f", { ctrl: true, shift: true }), "pane")?.action.id).toBe("pane.find");
    expect(matchKeybind(keyEvent("f", { ctrl: true }), "pane")).toBeNull();
    expect(matchKeybind(keyEvent("f", { alt: true, meta: true }), "pane")).toBeNull();
  });

  test("pane scrollback mode resolves the registry chord per platform", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("b", { meta: true, shift: true }), "pane")?.action.id).toBe("pane.scrollback_mode");
    expect(matchKeybind(keyEvent("b", { meta: true }), "pane")).toBeNull();
    expect(matchKeybind(keyEvent("b", { ctrl: true, shift: true }), "pane")).toBeNull();
    setPlatform("Win32");
    expect(matchKeybind(keyEvent("b", { ctrl: true, shift: true }), "pane")?.action.id).toBe("pane.scrollback_mode");
    expect(matchKeybind(keyEvent("b", { meta: true, shift: true }), "pane")).toBeNull();
    expect(matchKeybind(keyEvent("b", { ctrl: true }), "pane")).toBeNull();
  });

  test("pane last is mod+backquote with unconstrained alt", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("`", { meta: true }), "canvas")?.action.id).toBe("pane.last");
    // alt is unconstrained like the DOM `mod` spec; the shifted char
    // is a different `event.key` and never matches.
    expect(matchKeybind(keyEvent("`", { meta: true, alt: true }), "canvas")?.action.id).toBe("pane.last");
    expect(matchKeybind(keyEvent("~", { meta: true, shift: true }), "canvas")).toBeNull();
    expect(matchKeybind(keyEvent("`", { ctrl: true }), "canvas")).toBeNull();
    expect(matchKeybind(keyEvent("`"), "canvas")).toBeNull();
    // Wrong context never dispatches.
    expect(matchKeybind(keyEvent("`", { meta: true }), "pane")).toBeNull();
  });
});

describe("matchKeybind — non-macOS", () => {
  test("mod resolves to ctrl and the sidebar binding is os-gated off", () => {
    setPlatform("Win32");
    expect(matchKeybind(keyEvent("/", { ctrl: true }), "global")?.action.id).toBe("app.help");
    expect(matchKeybind(keyEvent("k", { ctrl: true }), "global")?.action.id).toBe("app.palette");
    expect(matchKeybind(keyEvent("b", { meta: true }), "global")).toBeNull();
    expect(matchKeybind(keyEvent("b", { ctrl: true, alt: true }), "global", "herdr-ui")?.action.id).toBe("app.right_panel");
  });

  test("canvas chord is ctrl+alt+arrow", () => {
    setPlatform("Linux x86_64");
    expect(matchKeybind(keyEvent("ArrowRight", { ctrl: true, alt: true }), "canvas")?.arg).toBe("right");
    expect(matchKeybind(keyEvent("ArrowRight", { meta: true }), "canvas")).toBeNull();
  });

  test("pane last resolves mod to ctrl off-macOS", () => {
    setPlatform("Win32");
    expect(matchKeybind(keyEvent("`", { ctrl: true }), "canvas")?.action.id).toBe("pane.last");
    expect(matchKeybind(keyEvent("`", { meta: true }), "canvas")).toBeNull();
  });
});

describe("context and leg scoping", () => {
  test("actions only match inside their own context", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("/", { meta: true }), "canvas")).toBeNull();
    expect(matchKeybind(keyEvent("/"), "settings")?.action.id).toBe("settings.search");
    expect(matchKeybind(keyEvent("/"), "global")).toBeNull();
    expect(matchKeybind(keyEvent("f", { meta: true }), "global")).toBeNull();
  });

  test("settings.search fires on bare / with ctrl/alt/meta pinned off", () => {
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("/"), "settings")?.action.id).toBe("settings.search");
    // Chorded variants stay chords — ⌘+/ keeps its global meaning.
    expect(matchKeybind(keyEvent("/", { meta: true }), "settings")).toBeNull();
    expect(matchKeybind(keyEvent("/", { ctrl: true, shift: true }), "settings")).toBeNull();
  });
});

describe("helpRows — the help overlay is the dispatch registry projected", () => {
  test("every advertised row maps back to a dispatched action on this leg", () => {
    setPlatform("MacIntel");
    const rows = helpRows("electron");
    const actionIds = new Set(keybindActions("electron").map((a) => a.id));
    for (const row of rows) {
      expect(actionIds.has(row.id)).toBe(true);
      expect(row.chord.length).toBeGreaterThan(0);
    }
    // Legs the chord cannot reach are never advertised.
    expect(rows.some((r) => r.id === "app.right_panel")).toBe(false);
    expect(helpRows("herdr-ui").some((r) => r.id === "app.right_panel")).toBe(true);
    // settings.search is Electron-only.
    expect(rows.some((r) => r.id === "settings.search")).toBe(true);
    expect(helpRows("ui-cpui").some((r) => r.id === "settings.search")).toBe(false);
  });

  test("platform resolution and hints match the dispatched chords", () => {
    setPlatform("MacIntel");
    const mac = new Map(helpRows("electron").map((r) => [r.id, r.chord]));
    expect(mac.get("app.palette")).toBe("⌘K");
    expect(mac.get("app.help")).toBe("⌘/");
    expect(mac.get("app.sidebar")).toBe("⌘B");
    expect(mac.get("pane.focus_direction")).toContain("⌘←");
    expect(mac.get("pane.find")).toBe("⌘F");

    setPlatform("Win32");
    const other = new Map(helpRows("electron").map((r) => [r.id, r.chord]));
    expect(other.get("app.palette")).toBe("Ctrl+K");
    expect(other.get("app.help")).toBe("Ctrl+/");
    expect(other.has("app.sidebar")).toBe(false);
    expect(other.get("pane.focus_direction")).toContain("Ctrl+Alt+←");
    expect(other.get("pane.find")).toBe("Ctrl+Shift+F");
  });

  test("filter is a substring match over label, keywords and chord", () => {
    setPlatform("MacIntel");
    expect(helpRows("electron", "pane").every((r) => /pane/i.test(`${r.label} ${r.keywords}`))).toBe(true);
    expect(helpRows("electron", "zzz-nothing")).toEqual([]);
  });

  test("groups cover every row exactly once in registry order", () => {
    setPlatform("MacIntel");
    const rows = helpRows("electron");
    const groupIds = KEYBIND_GROUPS.map((g) => g.id);
    for (const row of rows) expect(groupIds).toContain(row.group);
    expect(new Set(rows.map((r) => r.id)).size).toBe(rows.length);
  });
});

describe("registry integrity", () => {
  test("every reachable active binding has triggers and a platform hint", () => {
    const os = /mac/i.test(navigator.platform) ? "macos" : "other";
    for (const action of keybindActions("electron")) {
      for (const binding of action.bindings) {
        if (binding.status !== "active") continue;
        // OS-gated bindings that cannot fire on this platform (e.g.
        // ⌘B sidebar toggle, macOS-only) are legitimately unhinted here.
        const reachable = binding.triggers.some(
          (t) => t.os === undefined || t.os === os,
        );
        if (!reachable) continue;
        expect(binding.triggers.length).toBeGreaterThan(0);
        expect(keybindHint(binding).length).toBeGreaterThan(0);
      }
    }
  });
});
