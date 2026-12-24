import type { RpcMethod } from "../../../../shared/protocol.ts";
import type { WorkspaceView } from "./workspace.ts";

/*
 * App-scope tab/pane chords (issue #1278): the registry
 * (`shared/keybinds.json`) decides *whether* a chord fires; this module
 * decides *what* it does against the routed workspace's derived view.
 * `planAppChord` is pure — it returns the RPC calls to issue — so the
 * chord table is unit-testable without a bridge; `runAppChord` is the
 * thin executor the App keydown handler calls.
 */

export interface PlannedCall {
  method: RpcMethod;
  params: Record<string, unknown>;
}

export interface AppChordContext {
  machine: string;
  view: WorkspaceView;
}

/**
 * Map a matched registry action (+ `keyArgs` arg) to RPC calls against
 * the active workspace. Returns `null` when the chord has no reachable
 * target (e.g. `tab.close` with no active tab) — callers still owe
 * `preventDefault` for matched chords so ⌘W can never fall through to
 * the window-close accelerator.
 */
export function planAppChord(
  actionId: string,
  arg: string | undefined,
  ctx: AppChordContext,
): PlannedCall[] | null {
  const { view } = ctx;
  const { workspace, tabs, activeTab, tabPanes, focusedPane } = view;
  switch (actionId) {
    case "tab.create":
      return workspace
        ? [{ method: "tab.create", params: { workspace_id: workspace.workspace_id, focus: true } }]
        : null;
    case "tab.close":
      return activeTab
        ? [{ method: "tab.close", params: { tab_id: activeTab.tab_id } }]
        : null;
    case "tab.next":
    case "tab.previous": {
      if (!activeTab || tabs.length < 2) return null;
      const i = tabs.findIndex((t) => t.tab_id === activeTab.tab_id);
      const next = tabs[(i + (actionId === "tab.next" ? 1 : tabs.length - 1)) % tabs.length];
      return next && next.tab_id !== activeTab.tab_id
        ? [{ method: "tab.focus", params: { tab_id: next.tab_id } }]
        : null;
    }
    case "tab.goto": {
      const n = arg ? Number.parseInt(arg, 10) : NaN;
      const tab = Number.isInteger(n) && n >= 1 ? tabs[n - 1] : undefined;
      return tab ? [{ method: "tab.focus", params: { tab_id: tab.tab_id } }] : null;
    }
    case "tab.last": {
      const tab = tabs[tabs.length - 1];
      return tab ? [{ method: "tab.focus", params: { tab_id: tab.tab_id } }] : null;
    }
    case "pane.split_right":
    case "pane.split_down":
      // Explicit `target_pane_id` — the same contract the pointer/menu
      // paths use (workspace.tsx context menu, WorkspaceHeader). Without
      // it herdr splits whatever pane its own focus snapshot names,
      // which can differ from this routed view under a stale route or
      // an async snapshot (issue #1278 review).
      return focusedPane
        ? [{
            method: "pane.split",
            params: {
              direction: actionId === "pane.split_right" ? "right" : "down",
              target_pane_id: focusedPane.pane_id,
              focus: true,
            },
          }]
        : null;
    case "pane.close":
      return focusedPane
        ? [{ method: "pane.close", params: { pane_id: focusedPane.pane_id } }]
        : null;
    case "pane.zoom":
      return focusedPane
        ? [{ method: "pane.zoom", params: { pane_id: focusedPane.pane_id } }]
        : null;
    case "pane.cycle": {
      if (!focusedPane || tabPanes.length < 2) return null;
      const i = tabPanes.findIndex((p) => p.pane_id === focusedPane.pane_id);
      const delta = arg === "previous" ? -1 : 1;
      const next = tabPanes[(i + delta + tabPanes.length) % tabPanes.length];
      return next && next.pane_id !== focusedPane.pane_id
        ? [{ method: "pane.focus", params: { pane_id: next.pane_id } }]
        : null;
    }
    default:
      return null;
  }
}
