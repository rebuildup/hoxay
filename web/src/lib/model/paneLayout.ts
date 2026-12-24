import type { RpcMethod } from "../../../../shared/protocol.ts";

/*
 * `equalize_splits` synthesis (issue #1264): herdr has no dedicated
 * equalize RPC, so the client walks the `layout.export` tree and rewrites
 * every split ratio via `layout.set_split_ratio`. A split's equal ratio is
 * the leaf-pane share of each side — weighting by pane count keeps nested
 * splits balanced so every leaf pane ends up the same size.
 */

export type LayoutNode =
  | { type: "pane" }
  | {
      type: "split";
      direction?: string;
      ratio: number;
      first: LayoutNode;
      second: LayoutNode;
    };

export interface LayoutDescription {
  workspace_id?: string;
  tab_id?: string;
  zoomed?: boolean;
  focused_pane_id?: string;
  root: LayoutNode;
}

export interface EqualizeTarget {
  /** `layout.set_split_ratio` path — `false` descends `first`, `true` `second`. */
  path: boolean[];
  ratio: number;
}

function leafCount(node: LayoutNode): number {
  return node.type === "pane" ? 1 : leafCount(node.first) + leafCount(node.second);
}

/** Every split whose ratio differs from its equal share, with its path. */
export function equalizeTargets(root: LayoutNode, epsilon = 1e-4): EqualizeTarget[] {
  const out: EqualizeTarget[] = [];
  const walk = (node: LayoutNode, path: boolean[]) => {
    if (node.type !== "split") return;
    const first = leafCount(node.first);
    const second = leafCount(node.second);
    // herdr clamps stored ratios to [0.1, 0.9] — compare against the
    // clamped target so already-at-the-limit splits are not rewritten.
    const ratio = Math.min(0.9, Math.max(0.1, first / (first + second)));
    if (Math.abs(ratio - node.ratio) > epsilon) out.push({ path: [...path], ratio });
    walk(node.first, [...path, false]);
    walk(node.second, [...path, true]);
  };
  walk(root, []);
  return out;
}

type Rpc = <T = unknown>(method: RpcMethod, params: Record<string, unknown>) => Promise<T>;

/*
 * Split-boundary drag (issue #1264): herdr's TUI hit-tests thin
 * `PaneSurfaceSplit.hit_rect` strips and sends `layout.set_split_ratio`
 * throttled while the pointer moves. The layout snapshot exposes the
 * same splits as `PaneLayoutSplit` rows whose `id` encodes the tree
 * path (`split_{idx}_{bits}`, `split_{idx}_root` for the root split,
 * bit `1` = `second`/`true`), so the client can decode the path without
 * an extra RPC and derive the divider position from `ratio` — herdr
 * lays the first child out at `round(area * ratio)` along the split
 * axis (src/layout.rs `split_rect`).
 */

/** `layout.set_split_ratio` path decoded from a `PaneLayoutSplit.id`. */
export function splitPathFromId(id: string | null | undefined): boolean[] | null {
  if (!id) return null;
  const m = /^split_\d+_(.+)$/.exec(id);
  const bits = m?.[1];
  if (!bits) return null;
  if (bits === "root") return [];
  if (!/^[01]+$/.test(bits)) return null;
  return [...bits].map((b) => b === "1");
}

/**
 * herdr `pane_split_ratio` (src/client/shell/mouse.rs): the pointer's
 * position along the split axis as a fraction of the split node's
 * total area, clamped to herdr's [0.1, 0.9] stored-ratio range.
 * `grabOffset` is `dividerPos - pointerAtGrab` in the same normalized
 * axis units so the divider does not jump on press.
 */
export function splitDragRatio(
  origin: number,
  length: number,
  pointer: number,
  grabOffset: number,
): number {
  if (!(length > 0)) return 0.5;
  const ratio = (pointer + grabOffset - origin) / length;
  return Math.min(0.9, Math.max(0.1, ratio));
}

/**
 * Export the focused pane's tab layout, then set every unbalanced split to
 * its equal share. `paneId` targets the tab through any of its panes (herdr
 * resolves `pane_id` -> tab). Returns the number of splits rewritten; throws
 * on the first RPC failure so callers can surface it.
 */
export async function equalizePaneLayout(rpc: Rpc, paneId: string): Promise<number> {
  const exported = await rpc<{ layout?: LayoutDescription }>("layout.export", { pane_id: paneId });
  const root = exported?.layout?.root;
  if (!root) return 0;
  const targets = equalizeTargets(root);
  for (const target of targets) {
    await rpc("layout.set_split_ratio", { pane_id: paneId, path: target.path, ratio: target.ratio });
  }
  return targets.length;
}
