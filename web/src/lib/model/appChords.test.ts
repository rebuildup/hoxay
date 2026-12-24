import { describe, expect, test } from "bun:test";
import type { PaneInfo, TabInfo, WorkspaceInfo } from "../../../../shared/protocol.ts";
import { planAppChord, type AppChordContext } from "./appChords.ts";
import type { WorkspaceView } from "./workspace.ts";

/*
 * App-chord planner contract (issue #1278): registry chords map to the
 * same tab/pane RPCs the pointer UI issues. The planner is pure —
 * these tests pin the call each chord produces and the empty-target
 * cases that must still swallow the key (⌘W can never fall through to
 * the window-close accelerator).
 */

function ws(): WorkspaceInfo {
  return {
    workspace_id: "ws-1",
    active_tab_id: "tab-2",
    agent_status: "idle",
    focused: true,
    label: "ws-1",
    number: 1,
    pane_count: 2,
    tab_count: 3,
  };
}

function tab(id: string): TabInfo {
  return {
    tab_id: id,
    workspace_id: "ws-1",
    label: id,
    number: 1,
    agent_status: "idle",
    focused: id === "tab-2",
    pane_count: 1,
  };
}

function pane(id: string): PaneInfo {
  return {
    pane_id: id,
    tab_id: "tab-2",
    workspace_id: "ws-1",
    terminal_id: `term-${id}`,
    agent_status: "idle",
    focused: id === "p-2",
    revision: 1,
  };
}

function view(overrides: Partial<WorkspaceView> = {}): WorkspaceView {
  const tabs = [tab("tab-1"), tab("tab-2"), tab("tab-3")];
  const activeTab = tabs[1]!;
  const tabPanes = [pane("p-1"), pane("p-2")];
  const focusedPane = tabPanes[1]!;
  return {
    workspace: ws(),
    tabs,
    activeTab,
    tabPanes,
    layout: undefined,
    focusedPane,
    ...overrides,
  };
}

const ctx = (v: WorkspaceView): AppChordContext => ({ machine: "local", view: v });

describe("planAppChord — tab chords", () => {
  test("tab.create targets the active workspace with focus", () => {
    expect(planAppChord("tab.create", undefined, ctx(view()))).toEqual([
      { method: "tab.create", params: { workspace_id: "ws-1", focus: true } },
    ]);
  });

  test("tab.close targets the active tab", () => {
    expect(planAppChord("tab.close", undefined, ctx(view()))).toEqual([
      { method: "tab.close", params: { tab_id: "tab-2" } },
    ]);
  });

  test("tab.next/previous wrap around the ordered tab list", () => {
    expect(planAppChord("tab.next", undefined, ctx(view()))).toEqual([
      { method: "tab.focus", params: { tab_id: "tab-3" } },
    ]);
    // Wrap from the middle backward, and forward off the end.
    const last = view({ activeTab: view().tabs[2]! });
    expect(planAppChord("tab.next", undefined, ctx(last))).toEqual([
      { method: "tab.focus", params: { tab_id: "tab-1" } },
    ]);
    const first = view({ activeTab: view().tabs[0]! });
    expect(planAppChord("tab.previous", undefined, ctx(first))).toEqual([
      { method: "tab.focus", params: { tab_id: "tab-3" } },
    ]);
  });

  test("tab.goto uses the 1-based keyArgs index; tab.last takes the tail", () => {
    expect(planAppChord("tab.goto", "1", ctx(view()))).toEqual([
      { method: "tab.focus", params: { tab_id: "tab-1" } },
    ]);
    expect(planAppChord("tab.goto", "8", ctx(view()))).toBeNull();
    expect(planAppChord("tab.goto", undefined, ctx(view()))).toBeNull();
    expect(planAppChord("tab.last", undefined, ctx(view()))).toEqual([
      { method: "tab.focus", params: { tab_id: "tab-3" } },
    ]);
  });
});

describe("planAppChord — pane chords", () => {
  test("split chords map to pane.split directions on the focused pane", () => {
    // `target_pane_id` pins the split to the routed view's focused pane —
    // the pointer/menu contract; an implicit target could hit a different
    // pane when the server-side focus snapshot is stale (issue #1278).
    expect(planAppChord("pane.split_right", undefined, ctx(view()))).toEqual([
      { method: "pane.split", params: { direction: "right", target_pane_id: "p-2", focus: true } },
    ]);
    expect(planAppChord("pane.split_down", undefined, ctx(view()))).toEqual([
      { method: "pane.split", params: { direction: "down", target_pane_id: "p-2", focus: true } },
    ]);
  });

  test("pane.close/pane.zoom target the focused pane", () => {
    expect(planAppChord("pane.close", undefined, ctx(view()))).toEqual([
      { method: "pane.close", params: { pane_id: "p-2" } },
    ]);
    expect(planAppChord("pane.zoom", undefined, ctx(view()))).toEqual([
      { method: "pane.zoom", params: { pane_id: "p-2" } },
    ]);
  });

  test("pane.cycle wraps through tabPanes by snapshot order", () => {
    expect(planAppChord("pane.cycle", "next", ctx(view()))).toEqual([
      { method: "pane.focus", params: { pane_id: "p-1" } },
    ]);
    expect(planAppChord("pane.cycle", "previous", ctx(view()))).toEqual([
      { method: "pane.focus", params: { pane_id: "p-1" } },
    ]);
    const first = view({ focusedPane: view().tabPanes[0]! });
    expect(planAppChord("pane.cycle", "previous", ctx(first))).toEqual([
      { method: "pane.focus", params: { pane_id: "p-2" } },
    ]);
  });
});

describe("planAppChord — empty targets still swallow the chord", () => {
  test("no active tab/pane yields null, never a fabricated call", () => {
    const empty = view({
      activeTab: undefined,
      tabPanes: [],
      focusedPane: undefined,
      tabs: [],
    });
    for (const id of [
      "tab.close", "tab.next", "tab.previous", "tab.goto", "tab.last",
      "pane.split_right", "pane.split_down", "pane.close", "pane.zoom", "pane.cycle",
    ]) {
      expect(planAppChord(id, "1", ctx(empty))).toBeNull();
    }
    // tab.create only needs the workspace.
    expect(planAppChord("tab.create", undefined, ctx(empty))).toEqual([
      { method: "tab.create", params: { workspace_id: "ws-1", focus: true } },
    ]);
  });

  test("unknown action ids plan nothing", () => {
    expect(planAppChord("app.palette", undefined, ctx(view()))).toBeNull();
  });
});
