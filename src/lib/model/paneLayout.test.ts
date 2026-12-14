import { describe, expect, test } from "bun:test";
import { equalizePaneLayout, equalizeTargets, type LayoutNode } from "./paneLayout.ts";

const pane = (): LayoutNode => ({ type: "pane" });
const split = (ratio: number, first: LayoutNode, second: LayoutNode): LayoutNode => ({
  type: "split",
  ratio,
  first,
  second,
});

describe("equalizeTargets", () => {
  test("single split gets ratio 0.5", () => {
    const root = split(0.3, pane(), pane());
    expect(equalizeTargets(root)).toEqual([{ path: [], ratio: 0.5 }]);
  });

  test("already-balanced splits produce no targets", () => {
    // 1 leaf vs 2 leaves -> equal ratio 1/3, inner split balanced too.
    const root = split(1 / 3, pane(), split(0.5, pane(), pane()));
    expect(equalizeTargets(root)).toEqual([]);
  });

  test("nested splits weight by leaf count", () => {
    // first side has 2 panes, second has 1 -> equal ratio 2/3
    const root = split(0.5, split(0.5, pane(), pane()), pane());
    const targets = equalizeTargets(root);
    expect(targets).toContainEqual({ path: [], ratio: 2 / 3 });
    // inner split already balanced -> only the root changes
    expect(targets).toHaveLength(1);
  });

  test("unbalanced inner split is also targeted", () => {
    const root = split(0.5, split(0.9, pane(), pane()), pane());
    const targets = equalizeTargets(root);
    expect(targets).toContainEqual({ path: [false], ratio: 0.5 });
    expect(targets).toHaveLength(2);
  });
});

describe("equalizePaneLayout", () => {
  test("exports layout then sets each unbalanced split", async () => {
    const calls: Array<{ method: string; params: Record<string, unknown> }> = [];
    const rpc = async <T,>(method: string, params: Record<string, unknown>): Promise<T> => {
      calls.push({ method, params });
      if (method === "layout.export") {
        return {
          layout: {
            tab_id: "t1",
            root: split(0.3, pane(), split(0.5, pane(), pane())),
          },
        } as T;
      }
      return {} as T;
    };
    const n = await equalizePaneLayout(rpc as never, "p1");
    expect(n).toBe(1);
    expect(calls[0]).toEqual({ method: "layout.export", params: { pane_id: "p1" } });
    // 1 leaf vs 2 leaves -> equal ratio 1/3; inner split is balanced.
    expect(calls[1]).toEqual({
      method: "layout.set_split_ratio",
      params: { pane_id: "p1", path: [], ratio: 1 / 3 },
    });
  });

  test("missing layout root is a no-op", async () => {
    const rpc = async () => ({}) as never;
    expect(await equalizePaneLayout(rpc, "p1")).toBe(0);
  });
});
