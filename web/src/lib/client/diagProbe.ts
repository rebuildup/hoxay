/*
 * Renderer-side stall forensics (issue #649).
 *
 * The 600s packaged-app soak showed intermittent >10s windows where a
 * workspace switch never reflected. Post-#670 every *wait* on that path
 * is bounded, so a recurrence now means one of four layers stopped
 * turning: the renderer main thread, the renderer->main IPC hop, the
 * bridge session in the main process, or herdr itself. This module keeps
 * just enough timestamped evidence to tell them apart after the fact:
 *
 *   - a ring buffer of probe events (navigations, RPC timeouts, event-loop
 *     stalls, observe() degradations),
 *   - the set of in-flight bridge RPCs with send timestamps,
 *   - last-seen timestamps for route changes, bridge frames and snapshot
 *     pushes,
 *   - an event-loop lag heartbeat: a blocked main thread shows up here
 *     directly, separating "renderer JS stalled" from "RPC round-trip
 *     stalled".
 *
 * `window.__herdrT3Diag.dump()` exposes the whole state to the CDP-driven
 * soak; stall-grade events are also forwarded to the main process through
 * `herdrT3.diag()` and land in `<userData>/logs/herdr-t3.log`, so a stall
 * in normal use leaves a record even when nobody is watching.
 *
 * Read-only diagnostics: nothing here gates, delays or alters app
 * behavior. All fields are metadata only — never terminal data, prompts
 * or RPC params.
 */

export type DiagLevel = "info" | "warn" | "error";

export interface DiagProbeEvent {
  /** epoch ms */
  t: number;
  kind: string;
  [key: string]: unknown;
}

interface PendingRpc {
  method: string;
  machine: string;
  sentAt: number;
}

const MAX_EVENTS = 256;
/** How many trailing events dump() returns to CDP callers. */
const DUMP_EVENTS = 50;

const events: DiagProbeEvent[] = [];
const pendingRpcs = new Map<string, PendingRpc>();
/** Last rpc_result arrival — distinguishes "no frames at all" from "frames but no answer". */
let lastRpcResultAt: number | null = null;

let lastNavigateAt: number | null = null;
let lastNavigateHash: string | null = null;
let lastBridgeFrameAt: number | null = null;
const bridgeFrameCounts: Record<string, number> = {};
let lastSnapshotPushAt: number | null = null;
let lastSnapshotMachine: string | null = null;

/* ------------------------- event-loop lag probe ------------------------ */

const HEARTBEAT_MS = 250;
/** Lag beyond this counts as a renderer stall worth recording. */
const STALL_LAG_MS = 1_000;
/** Minimum spacing between forwarded event_loop_stall events. */
const STALL_EVENT_MIN_INTERVAL_MS = 1_000;
/** Trailing window over which the reported lag peak is computed. */
const LAG_WINDOW_MS = 5_000;

let lastTickAt = Date.now();
let lagWindowMaxMs = 0;
let lagWindowStartAt = Date.now();
let lastStallEventAt = 0;

function pushEvent(
  kind: string,
  fields: Record<string, unknown>,
  opts: { forward?: boolean; level?: DiagLevel; message?: string } = {},
): void {
  events.push({ t: Date.now(), kind, ...fields });
  if (events.length > MAX_EVENTS) events.splice(0, events.length - MAX_EVENTS);
  if (!opts.forward) return;
  try {
    const t3 = (globalThis as { herdrT3?: { diag?: (p: unknown) => void } }).herdrT3;
    t3?.diag?.({
      kind: `probe.${kind}`,
      message: opts.message ?? `renderer probe: ${kind}`,
      level: opts.level ?? "warn",
      meta: fields,
    });
  } catch {
    /* diagnostics must never break the renderer */
  }
}

function heartbeat(): void {
  const now = Date.now();
  const lag = Math.max(0, now - lastTickAt - HEARTBEAT_MS);
  lastTickAt = now;
  lagWindowMaxMs = Math.max(lagWindowMaxMs, lag);
  if (now - lagWindowStartAt >= LAG_WINDOW_MS) {
    lagWindowMaxMs = 0;
    lagWindowStartAt = now;
  }
  if (lag >= STALL_LAG_MS && now - lastStallEventAt >= STALL_EVENT_MIN_INTERVAL_MS) {
    lastStallEventAt = now;
    pushEvent(
      "event_loop_stall",
      {
        lagMs: lag,
        pendingRpcs: pendingRpcs.size,
        // Chromium intensive-throttles timers on hidden pages to ~1/min,
        // which surfaces here as lagMs≈60s with a healthy main thread.
        // visibilityState lets forensics tell throttling from a real
        // main-thread block (a real block also stalls CDP evaluate).
        visibilityState:
          typeof document === "undefined" ? "unknown" : document.visibilityState,
      },
      {
        forward: true,
        level: "warn",
        message: `renderer event loop stalled ${lag}ms`,
      },
    );
  }
}

const heartbeatTimer = setInterval(heartbeat, HEARTBEAT_MS);
heartbeatTimer.unref?.();

/* ------------------------------ public API ----------------------------- */

/** Record a route change (called from the router's emit path). */
export function noteNavigate(hash: string): void {
  const now = Date.now();
  lastNavigateAt = now;
  if (hash === lastNavigateHash) return;
  lastNavigateHash = hash;
  pushEvent("navigate", { hash });
}

/** Record one inbound bridge ServerFrame type (cheap counter + timestamp). */
export function noteBridgeFrame(type: string): void {
  const now = Date.now();
  lastBridgeFrameAt = now;
  bridgeFrameCounts[type] = (bridgeFrameCounts[type] ?? 0) + 1;
}

/** Record a pushed session snapshot (ready/snapshot frame). */
export function noteSnapshotPush(machine: string): void {
  lastSnapshotPushAt = Date.now();
  lastSnapshotMachine = machine;
}

/** Record an rpc_result arrival (any id). */
export function noteRpcResult(): void {
  lastRpcResultAt = Date.now();
}

/** Register an outbound bridge RPC waiter. */
export function noteRpcSent(id: string, method: string, machine: string): void {
  pendingRpcs.set(id, { method, machine, sentAt: Date.now() });
}

/** Clear an RPC waiter that settled (result, disconnect or timeout path). */
export function noteRpcSettled(id: string): void {
  pendingRpcs.delete(id);
}

function pendingSnapshot(): Record<string, unknown>[] {
  const now = Date.now();
  return [...pendingRpcs.values()]
    .sort((a, b) => a.sentAt - b.sentAt)
    .slice(0, 12)
    .map((p) => ({
      method: p.method,
      machine: p.machine,
      ageMs: now - p.sentAt,
    }));
}

/**
 * A bridge RPC waiter hit its client-side bound with no rpc_result —
 * either the round-trip exceeded the bound or the frame was lost. This is
 * the strongest single "RPC/IPC/bridge layer stalled" signal; forward it.
 */
export function noteRpcTimeout(
  id: string,
  method: string,
  machine: string,
  waitedMs: number,
): void {
  pendingRpcs.delete(id);
  pushEvent(
    "rpc_timeout",
    {
      method,
      machine,
      waitedMs,
      pendingRpcs: pendingSnapshot(),
      eventLoopLagMs: lagWindowMaxMs,
      lastBridgeFrameAgeMs: lastBridgeFrameAt === null ? null : Date.now() - lastBridgeFrameAt,
      lastRpcResultAgeMs: lastRpcResultAt === null ? null : Date.now() - lastRpcResultAt,
    },
    {
      forward: true,
      level: "warn",
      message: `rpc ${method} timed out after ${waitedMs}ms`,
    },
  );
}

/** observe()'s bounded snapshot RPC tripped — degraded fields, not a hang. */
export function noteObserveBound(): void {
  pushEvent(
    "observe_snapshot_bound",
    { pendingRpcs: pendingRpcs.size, eventLoopLagMs: lagWindowMaxMs },
    { forward: true, level: "info", message: "observe() snapshot RPC exceeded its bound" },
  );
}

export interface DiagDump {
  now: number;
  pendingRpcs: Record<string, unknown>[];
  pendingRpcCount: number;
  lastNavigate: { at: number; hash: string | null; ageMs: number | null } | null;
  lastBridgeFrame: { at: number; ageMs: number } | null;
  lastSnapshotPush: { at: number; machine: string | null; ageMs: number } | null;
  lastRpcResultAgeMs: number | null;
  eventLoopLagMs: number;
  bridgeFrameCounts: Record<string, number>;
  events: DiagProbeEvent[];
}

/** Full probe state for CDP collection (soak-diag). */
export function diagDump(): DiagDump {
  const now = Date.now();
  return {
    now,
    pendingRpcs: pendingSnapshot(),
    pendingRpcCount: pendingRpcs.size,
    lastNavigate:
      lastNavigateAt === null
        ? null
        : { at: lastNavigateAt, hash: lastNavigateHash, ageMs: now - lastNavigateAt },
    lastBridgeFrame:
      lastBridgeFrameAt === null ? null : { at: lastBridgeFrameAt, ageMs: now - lastBridgeFrameAt },
    lastSnapshotPush:
      lastSnapshotPushAt === null
        ? null
        : {
            at: lastSnapshotPushAt,
            machine: lastSnapshotMachine,
            ageMs: now - lastSnapshotPushAt,
          },
    lastRpcResultAgeMs: lastRpcResultAt === null ? null : now - lastRpcResultAt,
    eventLoopLagMs: lagWindowMaxMs,
    bridgeFrameCounts: { ...bridgeFrameCounts },
    events: events.slice(-DUMP_EVENTS),
  };
}

declare global {
  interface Window {
    __herdrT3Diag?: { dump: () => DiagDump };
  }
}

if (typeof window !== "undefined") {
  window.__herdrT3Diag = { dump: diagDump };
}
