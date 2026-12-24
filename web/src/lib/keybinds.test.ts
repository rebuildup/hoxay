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
  applyKeybindOverrides,
  configureKeybinds,
  helpRows,
  keybindActions,
  keybindChord,
  matchKeybind,
  matchKeybindStroke,
  parseKeybindOverrides,
  KEYBIND_GROUPS,
  type KeybindContext,
  type KeybindLeg,
} from "./keybinds.ts";
import fixtureJson from "../../../shared/keybinds-overrides.fixture.json";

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

afterEach(() => {
  setPlatform(originalPlatform);
  configureKeybinds(null);
});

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
    // settings.search gained a ui-cpui leg with the CPUI settings
    // surface (issue #1605) — advertised on both legs now.
    expect(rows.some((r) => r.id === "settings.search")).toBe(true);
    expect(helpRows("ui-cpui").some((r) => r.id === "settings.search")).toBe(true);
  });

  test("platform resolution and hints match the dispatched chords", () => {
    setPlatform("MacIntel");
    const mac = new Map(helpRows("electron").map((r) => [r.id, r.chord]));
    expect(mac.get("app.palette")).toBe("⌘K");
    expect(mac.get("app.help")).toBe("⌘/");
    expect(mac.get("app.sidebar")).toBe("⌘B");
    expect(mac.get("pane.focus_direction")).toContain("⌘←");
    // ⌃⇧F genuinely dispatches on macOS (ungated second trigger) —
    // the derived chord advertises every reachable trigger, unlike
    // the old static hint which showed only ⌘F.
    expect(mac.get("pane.find")).toBe("⌘F ⌃⇧F");

    setPlatform("Win32");
    const other = new Map(helpRows("electron").map((r) => [r.id, r.chord]));
    expect(other.get("app.palette")).toBe("Ctrl+K");
    expect(other.get("app.help")).toBe("Ctrl+/");
    expect(other.has("app.sidebar")).toBe(false);
    expect(other.get("pane.focus_direction")).toContain("Ctrl+Alt+←");
    // Meta+F (Win/Super+F) also dispatches off-macOS — derived, not hidden.
    expect(other.get("pane.find")).toBe("Meta+F Ctrl+Shift+F");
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
        expect(keybindChord(action, binding, "electron").length).toBeGreaterThan(0);
      }
    }
  });
});

/*
 * User keybind overrides (#1279, docs/design/keybind-overrides.md).
 * `shared/keybinds-overrides.fixture.json` is the differential
 * contract: the Rust port in crates/keybinds asserts the same patch
 * produces the same warnings, matches and hints, so merge semantics
 * cannot drift between legs.
 */
interface FixtureMatch {
  key: string;
  mods: { meta: boolean; ctrl: boolean; alt: boolean; shift: boolean };
  context: string;
  leg: string;
  action: string | null;
  arg?: string;
  send?: string;
  os?: "macos" | "other";
}

const fixture = fixtureJson as unknown as {
  patch: unknown;
  expect: {
    warnings: string[];
    matches: FixtureMatch[];
    hintsRaw?: Record<string, { mac: string; other: string } | null>;
    chords?: Record<string, { macos: string; other: string }>;
  };
};

describe("user keybind overrides (#1279)", () => {
  test("fixture patch produces the pinned warnings, matches and hints", () => {
    const warnings = configureKeybinds(JSON.stringify(fixture.patch));
    expect(warnings).toEqual(fixture.expect.warnings);
    for (const m of fixture.expect.matches) {
      const got = matchKeybindStroke(
        m.key,
        m.mods,
        m.context as KeybindContext,
        m.leg as KeybindLeg,
        m.os,
      );
      expect(got?.action.id ?? null).toBe(m.action);
      if (m.arg !== undefined) expect(got?.arg ?? null).toBe(m.arg);
      if (m.send !== undefined) expect(got?.binding.send?.text ?? null).toBe(m.send);
    }
    for (const [id, expected] of Object.entries(fixture.expect.hintsRaw ?? {})) {
      const action = keybindActions("electron").find((a) => a.id === id);
      const binding = action?.bindings.find((b) => b.status === "active");
      expect(binding?.hint ?? null).toEqual(expected);
    }
    // `chords` pins the *derived* display chord of each action's first
    // active binding on both platforms — the same values the Rust
    // port must produce (defect: hints must reflect effective
    // triggers/args/reachability, not stored metadata).
    for (const [id, perOs] of Object.entries(fixture.expect.chords ?? {})) {
      const action = keybindActions("electron").find((a) => a.id === id);
      const binding = action?.bindings.find((b) => b.status === "active");
      expect(binding).toBeDefined();
      expect(keybindChord(action!, binding!, "electron", "macos")).toBe(perOs.macos);
      expect(keybindChord(action!, binding!, "electron", "other")).toBe(perOs.other);
    }
  });

  test("bind steals the trigger from other actions and wins within the action", () => {
    const actions = keybindActions("electron");
    const paletteBefore = actions.find((a) => a.id === "app.palette");
    const { actions: merged, warnings } = applyKeybindOverrides(actions as never, [
      {
        action: "app.help",
        op: "bind",
        trigger: { key: "k", mods: { ctrlOrMeta: true } },
      },
    ]);
    expect(warnings).toEqual([]);
    // The palette's only binding lost its trigger and was dropped.
    const palette = merged.find((a) => a.id === "app.palette");
    expect(palette?.bindings ?? []).toEqual([]);
    expect(paletteBefore?.bindings.length).toBe(1);
    // help gained a prepended binding; its displayed chord is derived
    // from the effective trigger (#1360) — never inherited from the
    // displaced binding, which used to advertise the wrong chord.
    const help = merged.find((a) => a.id === "app.help");
    expect(help?.bindings[0]?.triggers[0]?.key).toBe("k");
    // `keybindChord` probes the installed effective set, so install
    // the same patch and read the chord back per platform.
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          { action: "app.help", op: "bind", trigger: { key: "k", mods: { ctrlOrMeta: true } } },
        ],
      }),
    );
    const installed = keybindActions("electron").find((a) => a.id === "app.help");
    const userBinding = installed?.bindings.find((b) => b.origin === "user");
    expect(userBinding).toBeDefined();
    expect(keybindChord(installed!, userBinding!, "electron", "macos")).toBe("⌘K");
    expect(keybindChord(installed!, userBinding!, "electron", "other")).toBe("Ctrl+K");
    configureKeybinds(null);
  });

  test("unbind removes only the matching trigger and drops emptied bindings", () => {
    const { actions: merged } = applyKeybindOverrides(keybindActions("electron") as never, [
      {
        action: "pane.find",
        op: "unbind",
        trigger: { key: "f", mods: { meta: true, ctrl: false, alt: false } },
      },
    ]);
    const find = merged.find((a) => a.id === "pane.find");
    // The ctrl+shift trigger survives; the binding keeps its hint.
    expect(find?.bindings).toHaveLength(1);
    expect(find?.bindings[0]?.triggers).toHaveLength(1);
    expect(find?.bindings[0]?.triggers[0]?.mods?.ctrl).toBe(true);
    expect(find?.bindings[0]?.hint?.mac).toBe("⌘F");
  });

  test("explicit hint overrides the inherited one", () => {
    const { actions: merged } = applyKeybindOverrides(keybindActions("electron") as never, [
      {
        action: "app.help",
        op: "bind",
        trigger: { key: "F1" },
        hint: { mac: "F1!", other: "F1!" },
      },
    ]);
    expect(merged.find((a) => a.id === "app.help")?.bindings[0]?.hint).toEqual({
      mac: "F1!",
      other: "F1!",
    });
  });

  test("parse failures fall back to defaults; bad rows are skipped", () => {
    expect(configureKeybinds("{not json")).toEqual([
      "keybinds.json: invalid JSON — using default bindings",
    ]);
    setPlatform("MacIntel");
    expect(matchKeybind(keyEvent("k", { meta: true }), "global")?.action.id).toBe("app.palette");

    expect(configureKeybinds(JSON.stringify({ version: 2, bindings: [] }))).toEqual([
      "keybinds.json: unsupported version 2 — using default bindings",
    ]);
    expect(configureKeybinds(null)).toEqual([]);

    const parsed = parseKeybindOverrides(
      JSON.stringify({
        version: 1,
        bindings: [
          { action: "app.help", op: "bind", trigger: { key: "F1" } },
          { action: "app.help", op: "bind" },
          "junk",
          { action: "app.help", op: "bind", trigger: { key: "F2", os: "linux" } },
          { action: "app.help", op: "bind", trigger: { key: "F3", mods: { hyper: true } } },
          { action: "app.help", op: "bind", trigger: { key: "" } },
        ],
      }),
    );
    expect(parsed.ops).toHaveLength(1);
    expect(parsed.warnings).toEqual([
      "keybinds.json: bindings[1] is invalid — skipped",
      "keybinds.json: bindings[2] is invalid — skipped",
      "keybinds.json: bindings[3] is invalid — skipped",
      "keybinds.json: bindings[4] is invalid — skipped",
      "keybinds.json: bindings[5] is invalid — skipped",
    ]);
  });

  test("applyKeybindOverrides does not mutate the input registry", () => {
    const before = JSON.stringify(keybindActions("electron"));
    applyKeybindOverrides(keybindActions("electron") as never, [
      { action: "app.palette", op: "unbind", trigger: { key: "k", mods: { ctrlOrMeta: true } } },
    ]);
    expect(JSON.stringify(keybindActions("electron"))).toBe(before);
  });

  /*
   * #1360 review counterexamples — each fails on the pre-fix merge
   * (binding-level `keyArgs`, unscoped steal, stored hints) and passes
   * on the trigger-level scoped implementation. The Rust port asserts
   * the same cases differentially.
   */

  test("directional unbind removes the arg only on the named platform", () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          {
            action: "pane.focus_direction",
            op: "unbind",
            trigger: {
              key: "ArrowLeft",
              os: "macos",
              mods: { meta: true, ctrl: false, alt: false },
            },
          },
        ],
      }),
    );
    const bare = { meta: false, ctrl: false, alt: false, shift: false };
    // macOS: ⌘← is gone, ⌘→ survives.
    expect(
      matchKeybindStroke("ArrowLeft", { ...bare, meta: true }, "canvas", "electron", "macos"),
    ).toBeNull();
    expect(
      matchKeybindStroke("ArrowRight", { ...bare, meta: true }, "canvas", "electron", "macos")?.arg,
    ).toBe("right");
    // other: Ctrl+Alt+← MUST still fire — the old binding-level
    // keyArgs removal killed the argument on every platform.
    expect(
      matchKeybindStroke(
        "ArrowLeft",
        { ...bare, ctrl: true, alt: true },
        "canvas",
        "electron",
        "other",
      )?.arg,
    ).toBe("left");
  });

  test("bind steals the trigger only inside the target's context", () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          {
            action: "app.help",
            op: "bind",
            trigger: { key: "/", mods: { ctrl: false, alt: false, meta: false } },
          },
        ],
      }),
    );
    const bare = { meta: false, ctrl: false, alt: false, shift: false };
    // settings.search keeps its "/" — a different dispatch context
    // can never collide with a global chord.
    expect(matchKeybindStroke("/", bare, "settings", "electron", "macos")?.action.id).toBe(
      "settings.search",
    );
    expect(matchKeybindStroke("/", bare, "global", "electron", "macos")?.action.id).toBe(
      "app.help",
    );
  });

  test("bind on a keyArgs action creates a typed-arg user binding", () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          {
            action: "pane.focus_direction",
            op: "bind",
            trigger: { key: "ArrowLeft", os: "other", mods: { ctrl: true, alt: true } },
          },
        ],
      }),
    );
    const m = matchKeybindStroke(
      "ArrowLeft",
      { meta: false, ctrl: true, alt: true, shift: false },
      "canvas",
      "electron",
      "other",
    );
    expect(m?.action.id).toBe("pane.focus_direction");
    expect(m?.arg).toBe("left");
    expect(m?.binding.origin).toBe("user");
    // The macOS default trigger is untouched — os-scoped steal.
    expect(
      matchKeybindStroke(
        "ArrowLeft",
        { meta: true, ctrl: false, alt: false, shift: false },
        "canvas",
        "electron",
        "macos",
      )?.arg,
    ).toBe("left");
    // A key that names no declared argument is still rejected.
    expect(
      configureKeybinds(
        JSON.stringify({
          version: 1,
          bindings: [
            { action: "pane.focus_direction", op: "bind", trigger: { key: "F16" } },
          ],
        }),
      ),
    ).toEqual([
      'keybinds.json: bindings[0] action "pane.focus_direction" has no key argument "F16" — skipped',
    ]);
  });

  /*
   * #1279 acceptance counterexample — a `bind` on a leg-partial
   * action must not delete the victim's trigger on legs the target
   * cannot reach. `app.right_panel` exists only on herdr-ui; stealing
   * ⌘K/Ctrl+K from all-leg `app.palette` is arbitrated per leg by
   * dispatch precedence, not by a global structural strip.
   */
  test("leg-partial steal keeps the victim's chord on unreachable legs", () => {
    configureKeybinds(
      JSON.stringify({
        version: 1,
        bindings: [
          {
            action: "app.right_panel",
            op: "bind",
            trigger: { key: "k", mods: { ctrlOrMeta: true } },
          },
        ],
      }),
    );
    const bare = { meta: false, ctrl: false, alt: false, shift: false };
    // herdr-ui: the user binding wins the chord for right_panel.
    for (const [os, m] of [
      ["macos", { ...bare, meta: true }],
      ["other", { ...bare, ctrl: true }],
    ] as const) {
      expect(matchKeybindStroke("k", m, "global", "herdr-ui", os)?.action.id).toBe(
        "app.right_panel",
      );
    }
    // electron / ui-cpui: palette keeps dispatch AND display.
    for (const leg of ["electron", "ui-cpui"] as const) {
      for (const [os, m] of [
        ["macos", { ...bare, meta: true }],
        ["other", { ...bare, ctrl: true }],
      ] as const) {
        expect(matchKeybindStroke("k", m, "global", leg, os)?.action.id).toBe(
          "app.palette",
        );
      }
      const palette = keybindActions(leg).find((a) => a.id === "app.palette");
      const binding = palette?.bindings.find((b) => b.status === "active");
      expect(keybindChord(palette!, binding!, leg, "macos")).toBe("⌘K");
      expect(keybindChord(palette!, binding!, leg, "other")).toBe("Ctrl+K");
      expect(helpRows(leg).some((r) => r.id === "app.right_panel")).toBe(false);
    }
    // herdr-ui display: right_panel advertises the chord; palette's
    // stolen chord resolves to right_panel and is not shown.
    const rp = keybindActions("herdr-ui").find((a) => a.id === "app.right_panel");
    const rpBinding = rp?.bindings.find((b) => b.origin === "user");
    expect(keybindChord(rp!, rpBinding!, "herdr-ui", "macos")).toBe("⌘K");
    expect(keybindChord(rp!, rpBinding!, "herdr-ui", "other")).toBe("Ctrl+K");
    const paletteHu = keybindActions("herdr-ui").find((a) => a.id === "app.palette");
    const paletteHuBinding = paletteHu?.bindings.find((b) => b.status === "active");
    expect(paletteHuBinding?.triggers.some((t) => t.key === "k")).toBe(true);
    expect(keybindChord(paletteHu!, paletteHuBinding!, "herdr-ui", "macos")).toBe("");
    expect(keybindChord(paletteHu!, paletteHuBinding!, "herdr-ui", "other")).toBe("");
    const rows = helpRows("herdr-ui");
    expect(rows.some((r) => r.id === "app.right_panel")).toBe(true);
    expect(rows.find((r) => r.id === "app.palette")?.chord ?? "").not.toContain("K");
  });

  test("merged keyArgs maps are deep copies — reapply and reset stay pure", () => {
    const defaults = keybindActions("electron");
    const snapshot = JSON.stringify(defaults);
    const { actions: merged } = applyKeybindOverrides(defaults as never, [
      {
        action: "pane.focus_direction",
        op: "unbind",
        trigger: {
          key: "ArrowLeft",
          os: "macos",
          mods: { meta: true, ctrl: false, alt: false },
        },
      },
    ]);
    const focus = merged.find((a) => a.id === "pane.focus_direction");
    const macTrigger = focus?.bindings[0]?.triggers.find((t) => t.os === "macos");
    expect(macTrigger?.keyArgs?.ArrowLeft).toBeUndefined();
    expect(macTrigger?.keyArgs?.ArrowRight).toBe("right");
    // Mutating the merged map must not reach the defaults.
    if (macTrigger?.keyArgs) macTrigger.keyArgs.ArrowRight = "CORRUPTED";
    const again = applyKeybindOverrides(defaults as never, []);
    const pristine = again.actions
      .find((a) => a.id === "pane.focus_direction")
      ?.bindings[0]?.triggers.find((t) => t.os === "macos");
    expect(pristine?.keyArgs?.ArrowRight).toBe("right");
    expect(JSON.stringify(keybindActions("electron"))).toBe(snapshot);
    configureKeybinds(null);
  });
});
