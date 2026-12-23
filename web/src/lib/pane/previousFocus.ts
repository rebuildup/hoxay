/*
 * Last-pane tracking and jump — the hoxay port of herdr's
 * `KeybindAction::LastPane` (`src/client/shell/actions.rs` +
 * `state.rs` `previous_pane_id`).
 *
 * herdr keeps `previous_pane_id` client-side: every delivered snapshot
 * whose `focused_pane_id` differs from the previous snapshot's stores
 * the old value, and the action no-ops when there is no previous pane,
 * when it is still focused, or when it no longer exists. This module
 * mirrors that bookkeeping per machine off the snapshot push stream
 * (`onSnapshot`), skipping probe/summary pushes that are not live
 * session state, and resolves the jump through the same
 * `selectWorkspace` + `pane.focus` path the goto picker uses so a
 * previous pane in another workspace or tab is reached like any other
 * cross-scope jump (issue #1286).
 */
import { onSnapshot } from "../client/api.ts";
import type { SessionSnapshot } from "../../../../shared/protocol.ts";
import {
  callRpc,
  ensureMachine,
  getBridgeState,
  selectWorkspace,
} from "~/shell/bridge/connection.ts";

/** pane_id herdr last reported as focused before the current one. */
const lastByMachine = new Map<string, string>();
/** Last `focused_pane_id` seen per machine — the change detector. */
const seenFocus = new Map<string, string | null>();
let started = false;

/**
 * The pane id a focus transition records as "last", or null when the
 * transition stores nothing — the pure core of herdr's
 * `previous_pane_id` update in `state.rs`: the first observed focus
 * (no baseline) and a null previous focus both store nothing, while
 * any change away from a real pane stores that pane — including a
 * change to "no focus".
 */
export function previousOnFocusChange(
  seenFocus: string | null | undefined,
  focus: string | null,
): string | null {
  if (seenFocus == null || seenFocus === focus) return null;
  return seenFocus;
}

function trackSnapshot(machine: string, snapshot: SessionSnapshot) {
  const focus = snapshot.focused_pane_id ?? null;
  const stored = previousOnFocusChange(
    seenFocus.has(machine) ? seenFocus.get(machine) : undefined,
    focus,
  );
  if (stored !== null) lastByMachine.set(machine, stored);
  seenFocus.set(machine, focus);
}

/**
 * Start tracking `focused_pane_id` transitions on every live snapshot
 * push. Idempotent; returns the unsubscribe for tests.
 */
export function initLastPaneTracking(): () => void {
  if (started) return () => {};
  started = true;
  return onSnapshot((snapshot, machine, probe, detail) => {
    // Probe pushes are list data and summary pushes are stripped —
    // neither is live session state, so neither may move the baseline
    // (same exclusion the attention differ applies, issue #113).
    if (probe || detail === "summary") return;
    trackSnapshot(machine, snapshot);
  });
}

export interface LastPaneTarget {
  machine: string;
  paneId: string;
  workspaceId: string;
  tabId: string;
}

/**
 * Resolve a tracked pane id against a snapshot — the existence half of
 * herdr's LastPane guard (`snapshot.panes.iter().any(...)`). Returns
 * the jump coordinates or null when the pane is gone.
 */
export function resolveLastPane(
  snapshot: SessionSnapshot,
  paneId: string,
): { paneId: string; workspaceId: string; tabId: string } | null {
  const pane = snapshot.panes.find((p) => p.pane_id === paneId);
  if (!pane) return null;
  return {
    paneId: pane.pane_id,
    workspaceId: pane.workspace_id,
    tabId: pane.tab_id,
  };
}

/**
 * The last-pane jump target for `machine`, or null when herdr's action
 * would no-op: nothing tracked yet, the tracked pane is still focused,
 * or it no longer exists in the current snapshot.
 */
export function lastPaneTarget(machine: string): LastPaneTarget | null {
  const paneId = lastByMachine.get(machine);
  if (!paneId) return null;
  const snapshot = getBridgeState().snapshots[machine];
  if (!snapshot || snapshot.focused_pane_id === paneId) return null;
  const resolved = resolveLastPane(snapshot, paneId);
  if (!resolved) return null;
  return { machine, ...resolved };
}

/**
 * Jump to the previously focused pane: navigate to its workspace, then
 * `pane.focus` (herdr activates the pane's tab itself). Resolves false
 * when there is no valid target; focus/RPC failures are non-fatal like
 * the goto picker's.
 */
export function jumpToLastPane(machine: string): boolean {
  const target = lastPaneTarget(machine);
  if (!target) return false;
  selectWorkspace(machine, target.workspaceId);
  void ensureMachine(machine)
    .then(() => callRpc(machine, "pane.focus", { pane_id: target.paneId }))
    .catch(() => {});
  return true;
}
