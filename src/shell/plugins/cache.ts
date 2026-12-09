/*
 * Shared TTL slice cache (issue #567) — the exec-discipline half of
 * `useContextCardData`. Every plugin read is a host-side
 * `bun run src/cli.ts` spawn, and the context card remounts on every
 * workspace switch, pane-focus change and open/close cycle. Routing
 * those reads through this cache bounds the fan-out: one exec per
 * (machine, key) per TTL window, with in-flight dedupe so concurrent
 * callers share a single spawn.
 *
 * Freshness windows mirror the per-module capability caches: 30s for
 * data, 10s for failures — a transient error retries sooner than a
 * good projection expires. `fetchSlice` itself consults the cache, so
 * the bound holds for every caller, not just the hook's pre-check.
 */

/** Per-slice read state; `loading` is never stored. */
export type SliceResult<T> =
  | { kind: "loading" }
  | { kind: "ready"; data: T }
  | { kind: "unavailable"; detail: string };

export interface SliceCacheTtl {
  /** Freshness window for `ready` slices. */
  dataMs: number;
  /** Shorter window for `unavailable` slices — failures retry sooner. */
  errorMs: number;
}

export const SLICE_CACHE_TTL: SliceCacheTtl = { dataMs: 30_000, errorMs: 10_000 };

type AnySlice = SliceResult<unknown>;

interface SliceCacheEntry {
  slice: AnySlice;
  at: number;
}

const sliceCache = new Map<string, SliceCacheEntry>();
const sliceInflight = new Map<string, Promise<AnySlice>>();

export function sliceCacheKey(machine: string, key: string): string {
  return `${machine}\n${key}`;
}

function sliceError(error: unknown): AnySlice {
  return {
    kind: "unavailable",
    detail: error instanceof Error ? error.message : String(error),
  };
}

/** The cached slice when still fresh, else `undefined`. */
export function freshSlice(
  cacheKey: string,
  ttl: SliceCacheTtl = SLICE_CACHE_TTL,
): AnySlice | undefined {
  const entry = sliceCache.get(cacheKey);
  if (entry === undefined) return undefined;
  const window = entry.slice.kind === "unavailable" ? ttl.errorMs : ttl.dataMs;
  return Date.now() - entry.at < window ? entry.slice : undefined;
}

/**
 * Fetch through the shared cache: a fresh entry resolves without
 * running `fetcher`, and concurrent callers share one in-flight exec.
 * Failures are cached too (shorter TTL) so a flapping plugin does not
 * respawn on every remount.
 */
export function fetchSlice<T>(
  cacheKey: string,
  fetcher: () => Promise<T>,
  ttl: SliceCacheTtl = SLICE_CACHE_TTL,
): Promise<SliceResult<T>> {
  const cached = freshSlice(cacheKey, ttl);
  if (cached !== undefined) return Promise.resolve(cached as SliceResult<T>);
  const running = sliceInflight.get(cacheKey);
  if (running) return running as Promise<SliceResult<T>>;
  const pending: Promise<AnySlice> = (async () => {
    try {
      return { kind: "ready", data: await fetcher() };
    } catch (error) {
      return sliceError(error);
    }
  })();
  sliceInflight.set(cacheKey, pending);
  void pending.then((slice) => {
    sliceInflight.delete(cacheKey);
    sliceCache.set(cacheKey, { slice, at: Date.now() });
  });
  return pending as Promise<SliceResult<T>>;
}
