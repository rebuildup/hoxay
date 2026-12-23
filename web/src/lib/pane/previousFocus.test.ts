import { describe, expect, test } from "bun:test";
import type {
  PaneInfo,
  SessionSnapshot,
} from "../../../../shared/protocol.ts";
import {
  previousOnFocusChange,
  resolveLastPane,
} from "./previousFocus.ts";

/*
 * `previousOnFocusChange` mirrors herdr `state.rs` `previous_pane_id`
 * bookkeeping: the first observed focus stores nothing (no baseline),
 * a null previous focus stores nothing, and any change away from a
 * real pane stores it — including a change to "no focus".
 */
describe("previousOnFocusChange", () => {
  test("first observed focus (no baseline) stores nothing", () => {
    expect(previousOnFocusChange(undefined, "p1")).toBeNull();
    expect(previousOnFocusChange(undefined, null)).toBeNull();
  });

  test("unchanged focus stores nothing", () => {
    expect(previousOnFocusChange("p1", "p1")).toBeNull();
    expect(previousOnFocusChange(null, null)).toBeNull();
  });

  test("change away from a pane stores that pane", () => {
    expect(previousOnFocusChange("p1", "p2")).toBe("p1");
  });

  test("change to no focus still stores the previous pane", () => {
    expect(previousOnFocusChange("p1", null)).toBe("p1");
  });

  test("null previous focus stores nothing", () => {
    expect(previousOnFocusChange(null, "p2")).toBeNull();
  });
});

function pane(id: string, workspaceId: string, tabId: string): PaneInfo {
  return {
    pane_id: id,
    tab_id: tabId,
    workspace_id: workspaceId,
    terminal_id: `term-${id}`,
    agent_status: "idle",
    focused: false,
    revision: 1,
  };
}

function snapshot(panes: PaneInfo[]): SessionSnapshot {
  return {
    agents: [],
    focused_pane_id: null,
    layouts: [],
    panes,
    protocol: 1,
    tabs: [],
    version: "test",
    workspaces: [],
  };
}

describe("resolveLastPane", () => {
  const snap = snapshot([
    pane("p1", "ws1", "tab1"),
    pane("p2", "ws2", "tab2"),
  ]);

  test("resolves workspace and tab coordinates for an existing pane", () => {
    expect(resolveLastPane(snap, "p2")).toEqual({
      paneId: "p2",
      workspaceId: "ws2",
      tabId: "tab2",
    });
  });

  test("returns null for a pane that no longer exists", () => {
    expect(resolveLastPane(snap, "gone")).toBeNull();
  });
});
