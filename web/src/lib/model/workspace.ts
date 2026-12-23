import type {
  PaneInfo,
  PaneLayoutSnapshot,
  SessionSnapshot,
  TabInfo,
  WorkspaceInfo,
} from "../../../../shared/protocol.ts";

/*
 * Derived view of one workspace inside a machine's session snapshot: its
 * tabs, the tab herdr marks active, that tab's panes, and the pane layout
 * herdr reported. Pure derivation — the bridge snapshot stays the single
 * source of truth. Works for the herdr-focused workspace and for any
 * other workspace in the same snapshot (M2 multi-workspace display).
 */
export interface WorkspaceView {
  workspace: WorkspaceInfo | undefined;
  tabs: TabInfo[];
  activeTab: TabInfo | undefined;
  tabPanes: PaneInfo[];
  layout: PaneLayoutSnapshot | undefined;
  focusedPane: PaneInfo | undefined;
}

export function workspaceTitle(
  ws: WorkspaceInfo,
  branch?: string | null,
): string {
  const label = ws.label?.trim();
  const repo = ws.worktree?.repo_name?.trim();
  // A label identical to the repo name is herdr's derived default, not a
  // user-chosen name — the branch is more informative (info-architecture §2).
  if (label && label !== repo) return label;
  return branch?.trim() || repo || label || ws.workspace_id;
}

export function paneTitle(pane: PaneInfo): string {
  return (
    pane.terminal_title_stripped ??
    pane.title ??
    pane.label ??
    pane.pane_id
  );
}

export function deriveWorkspace(
  snapshot: SessionSnapshot | null | undefined,
  workspaceId: string | null,
): WorkspaceView {
  const workspaces = snapshot?.workspaces ?? [];
  const workspace =
    (workspaceId
      ? workspaces.find((w) => w.workspace_id === workspaceId)
      : undefined) ??
    workspaces.find((w) => w.workspace_id === snapshot?.focused_workspace_id) ??
    workspaces.find((w) => w.focused) ??
    workspaces[0];
  const tabs = workspace
    ? (snapshot?.tabs ?? []).filter((t) => t.workspace_id === workspace.workspace_id)
    : [];
  const activeTab =
    tabs.find((t) => t.tab_id === workspace?.active_tab_id) ?? tabs[0];
  const tabPanes = activeTab
    ? (snapshot?.panes ?? []).filter((p) => p.tab_id === activeTab.tab_id)
    : [];
  const layout = snapshot?.layouts.find((l) => l.tab_id === activeTab?.tab_id);
  const focusedPane =
    tabPanes.find((p) => p.pane_id === layout?.focused_pane_id) ??
    tabPanes.find((p) => p.focused) ??
    tabPanes[0];
  return { workspace, tabs, activeTab, tabPanes, layout, focusedPane };
}

/*
 * Workspace drag-drop → herdr RPC decision (issue #1283). Mirrors herdr
 * `client/shell/mouse.rs` workspace drag: a workspace carrying
 * `worktree.repo_key` moves its whole block — every workspace sharing
 * the key, dragged row first — through `workspace.move_block`; anything
 * else stays a single `workspace.move`. Linked worktrees sit outside
 * herdr's reorderable roots: dragging one is a no-op, and a drop that
 * resolves `before_workspace_id` onto one is refused. `orderedIds` is
 * the machine's display order; `insertIndex` is the pre-removal
 * insertion point already computed by `moveInsertIndex`.
 */
export type WorkspaceDropDecision =
  | { kind: "move"; workspace_id: string; insert_index: number }
  | {
      kind: "move_block";
      workspace_ids: string[];
      before_workspace_id?: string;
    }
  | { kind: "none" };

export function workspaceDropDecision(
  orderedIds: string[],
  workspaces: WorkspaceInfo[],
  dragId: string,
  targetId: string | undefined,
  insertIndex: number,
): WorkspaceDropDecision {
  const byId = new Map(workspaces.map((w) => [w.workspace_id, w]));
  const dragged = byId.get(dragId);
  const wt = dragged?.worktree;
  if (wt?.is_linked_worktree) return { kind: "none" };
  if (!wt?.repo_key) {
    return { kind: "move", workspace_id: dragId, insert_index: insertIndex };
  }
  const repoKey = wt.repo_key;
  const blockIds = [
    dragId,
    ...orderedIds.filter((id) => {
      if (id === dragId) return false;
      return byId.get(id)?.worktree?.repo_key === repoKey;
    }),
  ];
  const blockSet = new Set(blockIds);
  if (targetId !== undefined && blockSet.has(targetId)) return { kind: "none" };
  // `before_workspace_id` is the first non-block row at or after the
  // pre-removal insert point — the row the block lands before.
  let beforeId: string | undefined;
  for (let i = insertIndex; i < orderedIds.length; i++) {
    const id = orderedIds[i];
    if (id !== undefined && !blockSet.has(id)) {
      beforeId = id;
      break;
    }
  }
  if (byId.get(beforeId ?? "")?.worktree?.is_linked_worktree) {
    return { kind: "none" };
  }
  return {
    kind: "move_block",
    workspace_ids: blockIds,
    ...(beforeId ? { before_workspace_id: beforeId } : {}),
  };
}
