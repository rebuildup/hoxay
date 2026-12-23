/**
 * Diagnostic soak driver for issue #649 — a superset of `soak-gui` that
 * records *where* a workspace switch stalls instead of only that it did.
 *
 * Every cycle clicks a sidebar workspace row (same input path as
 * measureWorkspaceSwitch) and then samples three independent liveness
 * signals with tight deadlines:
 *
 *   hash     `window.location.hash` — pure renderer/router state. Changes
 *            synchronously inside `navigate()` on click; needs no bridge.
 *   eval     `1+1` Runtime.evaluate round-trip — renderer main-thread
 *            liveness (a blocked main thread stalls this too).
 *   observe  `window.__herdrT3Ui.observe()` — the probe's actual stop
 *            condition; internally awaits `rpc("session.snapshot")`, so a
 *            wedged RPC path stalls it even when the route already moved.
 *   metrics  `window.herdrT3.metrics()` — main-process bridge counters
 *            (herdr.rpc timers, snapshot pushes, subscription events).
 *            Proves whether the Electron main process is still turning.
 *
 * On a stall the script dumps a `stall` record with all four signals plus
 * the bridge metrics snapshot, then keeps soaking — the goal is evidence
 * for the next run, not a verdict.
 *
 * Issue #649 follow-up: the packaged app now carries an always-on renderer
 * probe (`window.__herdrT3Diag`, web/src/lib/client/diagProbe.ts) that timestamps
 * navigations, bridge frames, snapshot pushes, in-flight RPCs and
 * event-loop lag, and forwards stall-grade events to the main-process log
 * (`herdr-t3:diag` -> <userData>/logs/herdr-t3.log, path exposed via
 * `herdrT3.health().diagLog`). Every probe records a slimmed dump; stall
 * records attach the full dump plus the log tail, so a recurrence says
 * *which layer* stopped turning instead of only that it did.
 *
 * Usage (inside packaged.sh, which exports CDP_PORT/HERDR_T3_FIXTURE):
 *   bun quality/terminal-parity/soak-diag.ts --session NAME [--duration-ms M]
 *     [--interval-ms M] [--out FILE]
 */
import { appendFileSync, closeSync, openSync, readSync, statSync, writeFileSync } from "node:fs";
import { CdpClient, clickSelector, visibleBox, withDeadline } from "./lib/drivers/cdp.ts";
import type { Fixture } from "./lib/catalog/fixture.ts";
import { observeState } from "./lib/drivers/hoxay.ts";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

interface Opts {
  session: string;
  durationMs: number;
  intervalMs: number;
  out: string;
  cdpPort: number;
  /** Copy of the app's diagnostic log tail, recorded at the end. */
  diagLogOut: string | null;
}

function parseArgs(argv: string[]): Opts {
  const opts: Record<string, string> = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]!;
    if (a.startsWith("--")) opts[a.slice(2)] = argv[++i] ?? "";
  }
  return {
    session: opts["session"] ?? "ht3parity",
    durationMs: Number(opts["duration-ms"] ?? 420_000),
    intervalMs: Number(opts["interval-ms"] ?? 5_000),
    out: opts["out"] ?? `/tmp/soak-diag-${Date.now()}.jsonl`,
    cdpPort: Number(opts["cdp-port"] ?? process.env.CDP_PORT ?? "0"),
    diagLogOut: opts["diag-log-out"] ?? null,
  };
}

async function timed<T>(label: string, ms: number, fn: () => Promise<T>): Promise<{ label: string; ms: number; ok: boolean; error?: string; value?: T }> {
  const t0 = Date.now();
  try {
    const value = await withDeadline(fn(), ms, label);
    return { label, ms: Date.now() - t0, ok: true, value };
  } catch (e) {
    return { label, ms: Date.now() - t0, ok: false, error: (e as Error).message };
  }
}

/* ---------------- renderer probe + app log collection (issue #649) ------ */

interface DiagDump {
  now?: number;
  pendingRpcs?: { method?: string; machine?: string; ageMs?: number }[];
  pendingRpcCount?: number;
  lastNavigate?: { at?: number; hash?: string | null; ageMs?: number | null } | null;
  lastBridgeFrame?: { at?: number; ageMs?: number } | null;
  lastSnapshotPush?: { at?: number; machine?: string | null; ageMs?: number } | null;
  lastRpcResultAgeMs?: number | null;
  eventLoopLagMs?: number;
  bridgeFrameCounts?: Record<string, number>;
  events?: { t?: number; kind?: string; [k: string]: unknown }[];
}

const DIAG_DUMP_EXPR =
  "window.__herdrT3Diag ? window.__herdrT3Diag.dump() : null";

/** Slim dump for per-probe records: ages + pending RPCs + last events. */
function slimDiag(dump: DiagDump | null | undefined): Record<string, unknown> | null {
  if (!dump || typeof dump !== "object") return null;
  return {
    pendingRpcCount: dump.pendingRpcCount ?? 0,
    pendingRpcs: dump.pendingRpcs ?? [],
    lastNavigateAgeMs: dump.lastNavigate?.ageMs ?? null,
    lastNavigateHash: dump.lastNavigate?.hash ?? null,
    lastBridgeFrameAgeMs: dump.lastBridgeFrame?.ageMs ?? null,
    lastSnapshotPushAgeMs: dump.lastSnapshotPush?.ageMs ?? null,
    lastRpcResultAgeMs: dump.lastRpcResultAgeMs ?? null,
    eventLoopLagMs: dump.eventLoopLagMs ?? null,
    recentEvents: (dump.events ?? []).slice(-12),
  };
}

/** Last `maxBytes` of the app's diagnostic log, or null when unavailable. */
function readLogTail(path: string | null, maxBytes = 256 * 1024): string[] | null {
  if (!path) return null;
  try {
    const size = statSync(path).size;
    const fd = openSync(path, "r");
    try {
      const start = Math.max(0, size - maxBytes);
      const buf = Buffer.alloc(size - start);
      readSync(fd, buf, 0, buf.length, start);
      return buf.toString("utf8").split("\n").filter(Boolean);
    } finally {
      closeSync(fd);
    }
  } catch {
    return null;
  }
}

/** Log lines relevant to stall forensics, plus a plain tail for context. */
function stallLogLines(path: string | null): { matched: string[]; tail: string[] } | null {
  const lines = readLogTail(path);
  if (!lines) return null;
  const matched = lines.filter((l) => /stall|probe\.|rpc_|timeout|observe/i.test(l));
  return { matched: matched.slice(-60), tail: lines.slice(-15) };
}

async function main(): Promise<number> {
  const opts = parseArgs(process.argv.slice(2));
  if (!opts.cdpPort) {
    console.error("soak-diag needs --cdp-port (run via packaged.sh)");
    return 2;
  }
  const fixturePath = process.env.HERDR_T3_FIXTURE;
  if (!fixturePath) {
    console.error("soak-diag needs HERDR_T3_FIXTURE (run via packaged.sh)");
    return 2;
  }
  const fixture = JSON.parse(await Bun.file(fixturePath).text()) as Fixture;
  const cdp = await CdpClient.connect({ port: opts.cdpPort, callMs: 10_000, discoverMs: 30_000 });
  const [a, b] = fixture.panes;
  let toggle = false;
  const startedAt = Date.now();
  writeFileSync(opts.out, "");
  const record = (obj: Record<string, unknown>) => {
    appendFileSync(opts.out, `${JSON.stringify({ t: Date.now() - startedAt, ...obj })}\n`);
  };
  record({ type: "start", session: opts.session, durationMs: opts.durationMs, intervalMs: opts.intervalMs });

  // Operability gate, same as soakGui but with headroom for loaded hosts:
  // packaged spawn->operable has been measured past 60s at loadavg ~55
  // (issue #609), and this diagnostic exists precisely for loaded runs.
  const readyDeadline = Date.now() + 240_000;
  let ready = false;
  while (Date.now() < readyDeadline) {
    // observe().route, not window.location.hash: the router treats an
    // empty hash as "#/" in memory without writing it back, so the raw
    // hash stays "" on a healthy app and the gate would never open.
    const s = await observeState(cdp).catch(() => null);
    const box = a ? await visibleBox(cdp, `[data-sidebar-workspace="${a.workspaceId}"]`).catch(() => null) : null;
    if (s?.route && box) {
      ready = true;
      break;
    }
    await sleep(500);
  }
  if (!ready) {
    record({ type: "fail", reason: "app never became operable" });
    await cdp.close();
    return 1;
  }

  // Locate the app's diagnostic log once (issue #649): health() exposes
  // the path; stall records embed its tail so a recurrence attributes the
  // stalled layer instead of only reporting the hang.
  let diagLogPath: string | null = null;
  try {
    const health = await cdp.evaluate<{ diagLog?: string } | null>(
      "window.herdrT3 ? window.herdrT3.health() : null",
      10_000,
    );
    diagLogPath = typeof health?.diagLog === "string" ? health.diagLog : null;
  } catch {
    /* older app build without diagLog — probe dump still works */
  }
  record({ type: "diaglog", path: diagLogPath });

  const deadline = Date.now() + opts.durationMs;
  while (Date.now() < deadline) {
    const cycle = Date.now() - startedAt;
    const target = toggle && a && b ? b : a;
    toggle = !toggle;
    const rec: Record<string, unknown> = { type: "probe", at: cycle, target: target?.workspaceId ?? null };
    try {
      // Renderer liveness before the click: a trivial evaluate.
      rec["evalBefore"] = await timed("eval", 3_000, () => cdp.evaluate("1+1"));
      if (target) {
        await clickSelector(cdp, `[data-sidebar-workspace="${target.workspaceId}"]`);
      }
      // Poll the cheap signals first: hash (route) and eval liveness.
      const pollStart = Date.now();
      const pollDeadline = pollStart + 10_000;
      let hashAt: number | null = null;
      // Kick off observe() once, in parallel with hash polling — it is the
      // expensive signal (awaits session.snapshot RPC internally).
      const observePromise = timed("observe", 12_000, () =>
        cdp.evaluate<{ selected_workspace?: string | null }>("window.__herdrT3Ui.observe()"),
      );
      while (Date.now() < pollDeadline) {
        const hash = await timed("hash", 3_000, () => cdp.evaluate<string>("window.location.hash"));
        rec["hashLast"] = hash;
        if (
          hashAt === null &&
          hash.ok &&
          typeof hash.value === "string" &&
          target &&
          hash.value.endsWith(`/${encodeURIComponent(target.workspaceId)}`)
        ) {
          hashAt = Date.now() - pollStart;
        }
        await sleep(100);
      }
      // Renderer probe dump (issue #649): pending RPCs, last navigation /
      // bridge frame / snapshot push ages, event-loop lag, recent events.
      const diagDump = await timed("diag", 3_000, () =>
        cdp.evaluate<DiagDump | null>(DIAG_DUMP_EXPR),
      );
      rec["diag"] = diagDump.ok ? slimDiag(diagDump.value) : { error: diagDump.error };
      const observe = await observePromise;
      const evalAfter = await timed("eval", 3_000, () => cdp.evaluate("1+1"));
      // Bridge/main-process liveness: metrics() is an ipcRenderer.invoke
      // round-trip into the Electron main process.
      rec["metrics"] = await timed("metrics", 5_000, () =>
        cdp.evaluate<unknown>("window.herdrT3 ? window.herdrT3.metrics() : null"),
      );
      rec["observe"] = observe;
      rec["evalAfter"] = evalAfter;
      rec["ok"] = observe.ok === true;
      rec["hashChangedAt"] = hashAt;
      // Slim the metrics payload: keep timers/counters, drop nothing else.
      const m = rec["metrics"] as { value?: unknown } | undefined;
      if (m?.value && typeof m.value === "object") {
        const v = m.value as { timers?: Record<string, { count: number; maxMs: number; lastMs: number }>; counters?: Record<string, number> };
        rec["metricsSummary"] = {
          timers: v.timers
            ? Object.fromEntries(Object.entries(v.timers).map(([k, s]) => [k, { count: s.count, maxMs: s.maxMs, lastMs: s.lastMs }]))
            : undefined,
          counters: v.counters,
        };
        delete rec["metrics"];
      }
    } catch (e) {
      rec["ok"] = false;
      rec["error"] = (e as Error).message;
      // Deep diagnostics on failure: is the renderer alive at all?
      rec["stallEval"] = await timed("eval-stall", 3_000, () => cdp.evaluate("1+1")).catch(() => null);
      rec["stallHash"] = await timed("hash-stall", 3_000, () => cdp.evaluate<string>("window.location.hash")).catch(() => null);
      rec["stallMetrics"] = await timed("metrics-stall", 5_000, () =>
        cdp.evaluate<unknown>("window.herdrT3 ? window.herdrT3.metrics() : null"),
      ).catch(() => null);
      rec["stallObserve"] = await timed("observe-stall", 12_000, () =>
        cdp.evaluate<{ selected_workspace?: string | null }>("window.__herdrT3Ui.observe()"),
      ).catch(() => null);
      // Full probe dump + the app-side diagnostic log tail: between the
      // renderer timestamps and the forwarded stall events this says
      // which layer (renderer JS / IPC / bridge / herdr) stopped turning.
      const fullDump = await timed("diag-stall", 3_000, () =>
        cdp.evaluate<DiagDump | null>(DIAG_DUMP_EXPR),
      ).catch(() => null);
      if (fullDump) rec["diagDump"] = fullDump;
      const logLines = stallLogLines(diagLogPath);
      if (logLines) rec["diagLog"] = logLines;
    }
    record(rec);
    console.log(`[${((Date.now() - startedAt) / 1000).toFixed(0)}s] probe ${rec["ok"] ? "ok" : "FAIL"} target=${target?.workspaceId}`);
    await sleep(opts.intervalMs);
  }
  record({ type: "done" });
  // Optional: persist the app's diagnostic log tail for offline analysis.
  if (opts.diagLogOut && diagLogPath) {
    try {
      const lines = readLogTail(diagLogPath, 1024 * 1024);
      if (lines) writeFileSync(opts.diagLogOut, `${lines.join("\n")}\n`);
      record({ type: "diaglog-saved", path: diagLogPath, out: opts.diagLogOut, lines: lines?.length ?? 0 });
    } catch (e) {
      record({ type: "diaglog-save-failed", error: (e as Error).message });
    }
  } else {
    // Still record the tail inline when no output path was requested.
    const lines = readLogTail(diagLogPath);
    if (lines) record({ type: "diaglog-tail", lines: lines.slice(-200) });
  }
  await cdp.close();
  return 0;
}

process.exit(await main());
