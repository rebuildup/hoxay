import { callRpc } from "./bridge/connection.ts";
import { currentWorkspaceContext } from "./bridge/view.ts";
import { planAppChord } from "../lib/model/appChords.ts";

/*
 * App-scope tab/pane chord executor (issue #1278). The keybind registry
 * (`shared/keybinds.json`) decides *whether* a chord fires; the pure
 * planner in `lib/model/appChords.ts` decides *what* it does; this
 * module resolves the routed workspace from live bridge state and
 * issues the RPCs.
 */

const APP_CHORD_ACTIONS = new Set([
  "tab.create", "tab.close", "tab.next", "tab.previous",
  "tab.goto", "tab.last",
  "pane.split_right", "pane.split_down", "pane.close",
  "pane.zoom", "pane.cycle",
]);

/** Registry `global`-context ids this module owns (tab and pane actions). */
export function isAppChordAction(actionId: string): boolean {
  return APP_CHORD_ACTIONS.has(actionId);
}

/**
 * Execute a matched app chord. Returns true when the action is an
 * app chord this module owns — the caller must still have called
 * `preventDefault`, since ⌘W/⌘⌥W must never fall through to the
 * window-close accelerator even when no RPC target exists.
 */
export function runAppChord(actionId: string, arg: string | undefined): boolean {
  if (!APP_CHORD_ACTIONS.has(actionId)) return false;
  const ctx = currentWorkspaceContext();
  if (!ctx) return true;
  const calls = planAppChord(actionId, arg, ctx);
  if (!calls) return true;
  for (const call of calls) {
    void callRpc(ctx.machine, call.method, call.params).catch(() => {});
  }
  return true;
}
