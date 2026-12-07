import { describe, expect, test } from "bun:test";

import {
  fetchSlice,
  freshSlice,
  sliceCacheKey,
  SLICE_CACHE_TTL,
  type SliceCacheTtl,
} from "./sliceCache";

/* Issue #567: the context card remounts on every workspace switch,
 * pane-focus change and open/close cycle, and each plugin read is a
 * host-side `bun run` spawn. These tests pin the bound that keeps a
 * warm switch at ~0 execs: one fetcher run per (machine, key) per TTL
 * window, in-flight callers sharing a single exec, and failures
 * retrying on the shorter error TTL. */

const FAST_TTL: SliceCacheTtl = { dataMs: 40, errorMs: 15 };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

let seq = 0;
/** Unique key per test so the module-level cache never leaks state. */
function key(scope: string): string {
  seq += 1;
  return sliceCacheKey("test-machine", `${scope}-${seq}`);
}

describe("fetchSlice (issue #567 exec bound)", () => {
  test("concurrent callers share one exec", async () => {
    const cacheKey = key("concurrent");
    let runs = 0;
    const fetcher = async () => {
      runs += 1;
      await sleep(5);
      return { value: runs };
    };
    const [a, b, c] = await Promise.all([
      fetchSlice(cacheKey, fetcher, FAST_TTL),
      fetchSlice(cacheKey, fetcher, FAST_TTL),
      fetchSlice(cacheKey, fetcher, FAST_TTL),
    ]);
    expect(runs).toBe(1);
    expect(a).toEqual({ kind: "ready", data: { value: 1 } });
    expect(b).toEqual(a);
    expect(c).toEqual(a);
  });

  test("repeat reads inside the TTL window do not refetch", async () => {
    const cacheKey = key("ttl");
    let runs = 0;
    const fetcher = async () => {
      runs += 1;
      return runs;
    };
    // Simulates workspace switches remounting the card: each mount
    // reads the same slice key again.
    for (let i = 0; i < 5; i += 1) {
      const slice = await fetchSlice(cacheKey, fetcher, FAST_TTL);
      expect(slice).toEqual({ kind: "ready", data: 1 });
    }
    expect(runs).toBe(1);
    expect(freshSlice(cacheKey, FAST_TTL)).toEqual({ kind: "ready", data: 1 });
  });

  test("reads after the TTL window refetch once", async () => {
    const cacheKey = key("expiry");
    let runs = 0;
    const fetcher = async () => {
      runs += 1;
      return runs;
    };
    await fetchSlice(cacheKey, fetcher, FAST_TTL);
    await sleep(FAST_TTL.dataMs + 10);
    const slice = await fetchSlice(cacheKey, fetcher, FAST_TTL);
    expect(slice).toEqual({ kind: "ready", data: 2 });
    expect(runs).toBe(2);
  });

  test("failures are cached on the shorter error TTL", async () => {
    const cacheKey = key("error");
    let runs = 0;
    const failing = async (): Promise<number> => {
      runs += 1;
      throw new Error("plugin exploded");
    };
    const first = await fetchSlice(cacheKey, failing, FAST_TTL);
    expect(first).toEqual({ kind: "unavailable", detail: "plugin exploded" });
    // Inside the error window the failure is served from cache —
    // a flapping plugin must not respawn per remount.
    const second = await fetchSlice(cacheKey, failing, FAST_TTL);
    expect(second).toEqual(first);
    expect(runs).toBe(1);
    // Past the error TTL (but still inside the data TTL) it retries.
    await sleep(FAST_TTL.errorMs + 10);
    await fetchSlice(cacheKey, failing, FAST_TTL);
    expect(runs).toBe(2);
  });

  test("distinct keys fetch independently", async () => {
    const a = key("a");
    const b = key("b");
    let runsA = 0;
    let runsB = 0;
    await Promise.all([
      fetchSlice(a, async () => {
        runsA += 1;
        return "a";
      }, FAST_TTL),
      fetchSlice(b, async () => {
        runsB += 1;
        return "b";
      }, FAST_TTL),
    ]);
    expect(runsA).toBe(1);
    expect(runsB).toBe(1);
    // A different pane/repo key is a different slice — workspace
    // switches across repos still pay one exec per new key, never
    // more.
    await fetchSlice(a, async () => {
      runsA += 1;
      return "a2";
    }, FAST_TTL);
    expect(runsA).toBe(1);
  });

  test("default TTL matches the documented 30s/10s windows", () => {
    expect(SLICE_CACHE_TTL).toEqual({ dataMs: 30_000, errorMs: 10_000 });
  });
});
