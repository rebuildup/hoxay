import { afterEach, describe, expect, test } from "bun:test";

/*
 * Keybind registry contract (issue #1287): the help overlay renders
 * exactly the chords the shell dispatches, so the list must be
 * platform-resolved (⌘ vs Ctrl, mac-only bindings omitted elsewhere)
 * and every advertised chord must map back to a real handler id.
 */
import { keybindEntries, keybindGroups } from "./keybinds.ts";

const originalPlatform = navigator.platform;

function setPlatform(platform: string) {
  Object.defineProperty(navigator, "platform", { value: platform, configurable: true });
}

afterEach(() => setPlatform(originalPlatform));

describe("keybindEntries", () => {
  test("macOS resolves mod chords and includes the ⌘B sidebar binding", () => {
    setPlatform("MacIntel");
    const byId = new Map(keybindEntries().map((e) => [e.id, e]));
    expect(byId.get("palette")?.chord).toBe("⌘K");
    expect(byId.get("help")?.chord).toBe("⌘/");
    expect(byId.get("right-panel")?.chord).toBe("⌥⌘B");
    expect(byId.get("sidebar")?.chord).toBe("⌘B");
    expect(byId.get("pane-focus")?.chord).toContain("⌘←");
    expect(byId.get("pane-find")?.chord).toBe("⌘F");
  });

  test("non-macOS resolves Ctrl chords and omits the mac-only sidebar binding", () => {
    setPlatform("Win32");
    const byId = new Map(keybindEntries().map((e) => [e.id, e]));
    expect(byId.get("palette")?.chord).toBe("Ctrl+K");
    expect(byId.get("help")?.chord).toBe("Ctrl+/");
    expect(byId.get("right-panel")?.chord).toBe("Ctrl+Alt+B");
    expect(byId.has("sidebar")).toBe(false);
    expect(byId.get("pane-focus")?.chord).toContain("Ctrl+Alt+←");
    expect(byId.get("pane-find")?.chord).toBe("Ctrl+Shift+F");
  });

  test("every entry has a non-empty label, chord and unique id", () => {
    setPlatform("MacIntel");
    const entries = keybindEntries();
    const ids = new Set<string>();
    for (const e of entries) {
      expect(e.label.length).toBeGreaterThan(0);
      expect(e.chord.length).toBeGreaterThan(0);
      expect(ids.has(e.id)).toBe(false);
      ids.add(e.id);
    }
  });
});

describe("keybindGroups", () => {
  test("groups preserve order and cover every entry exactly once", () => {
    setPlatform("MacIntel");
    const groups = keybindGroups();
    expect(groups.map((g) => g.name)).toEqual(["General", "Navigation", "Panes"]);
    const flattened = groups.flatMap((g) => g.items);
    expect(flattened.length).toBe(keybindEntries().length);
    expect(new Set(flattened.map((e) => e.id)).size).toBe(flattened.length);
  });
});
