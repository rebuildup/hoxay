/*
 * Readiness / port-ownership helpers for scripts/matrix/capture-shell.sh
 * (issue #1073).
 *
 * The matrix script orchestrates vite + bridge + herdr fixture + CPUI /
 * Electron legs. These helpers keep every wait monotonic-deadline bounded,
 * probe with a per-request timeout capped by the remaining budget, verify
 * that a listening port is actually owned by the process tree we spawned
 * (fail closed on port reuse), and emit JSON diagnostics the shell can
 * persist on failure.
 */
import { execFileSync } from "node:child_process";
import { collectTree, listProcesses, type ProcInfo } from "../../quality/harness/ui/lib/watchdog.ts";

export interface HttpReadyResult {
  ok: boolean;
  url: string;
  attempts: number;
  elapsedMs: number;
  status?: number;
  error?: string;
}

export interface WaitHttpOptions {
  budgetMs: number;
  probeTimeoutMs?: number;
  /** injectable clock for tests */
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
  fetchImpl?: typeof fetch;
  /** minimum gap between probes; default 250ms */
  pollMs?: number;
}

const defaultSleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

/**
 * Poll `url` until it returns a 2xx response or the monotonic deadline
 * expires. Each probe's own timeout is capped by the remaining budget so a
 * single slow request can never overrun the deadline. Returns on the first
 * success — callers must not re-probe after `ok: true`.
 */
export async function waitHttpReady(
  url: string,
  opts: WaitHttpOptions,
): Promise<HttpReadyResult> {
  const now = opts.now ?? Date.now;
  const sleep = opts.sleep ?? defaultSleep;
  const doFetch = opts.fetchImpl ?? fetch;
  const probeTimeoutMs = Math.max(1, opts.probeTimeoutMs ?? 2_000);
  const pollMs = Math.max(1, opts.pollMs ?? 250);
  const started = now();
  const deadline = started + Math.max(1, opts.budgetMs);
  let attempts = 0;
  let lastStatus: number | undefined;
  let lastError: string | undefined;

  for (;;) {
    const remaining = deadline - now();
    if (remaining <= 0) break;
    attempts += 1;
    const timeout = Math.max(1, Math.min(probeTimeoutMs, remaining));
    try {
      const res = await doFetch(url, { signal: AbortSignal.timeout(timeout) });
      lastStatus = res.status;
      if (res.ok) {
        return {
          ok: true,
          url,
          attempts,
          elapsedMs: now() - started,
          status: res.status,
        };
      }
      lastError = `HTTP ${res.status}`;
    } catch (e) {
      lastStatus = undefined;
      lastError = e instanceof Error ? e.message : String(e);
    }
    const remainingAfter = deadline - now();
    if (remainingAfter <= 0) break;
    await sleep(Math.min(pollMs, remainingAfter));
  }
  return {
    ok: false,
    url,
    attempts,
    elapsedMs: now() - started,
    ...(lastStatus !== undefined ? { status: lastStatus } : {}),
    ...(lastError ? { error: lastError } : {}),
  };
}

export interface PortListener {
  pid: number;
  command: string;
  address: string;
}

/** Parse `lsof -nP -iTCP:<port> -sTCP:LISTEN` output. */
export function parseLsofListeners(output: string): PortListener[] {
  return output
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean)
    .filter((l) => !l.startsWith("COMMAND"))
    .map((l) => {
      const parts = l.split(/\s+/);
      const pid = Number(parts[1]);
      const command = parts[0] ?? "";
      const address = parts.slice(8).join(" ");
      return { pid, command, address };
    })
    .filter((p) => Number.isFinite(p.pid) && p.pid > 0);
}

export function portListeners(
  port: number,
  lsofOutput?: string,
): PortListener[] {
  const out =
    lsofOutput ??
    execFileSync("lsof", ["-nP", `-iTCP:${port}`, "-sTCP:LISTEN"], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
  return parseLsofListeners(out);
}

export interface ListenerCheck {
  ok: boolean;
  port: number;
  listeners: PortListener[];
  ownerPids: number[];
  reason?: string;
}

/**
 * Fail-closed port ownership check: the port must be listening AND at
 * least one listener pid must belong to the spawned process tree rooted at
 * `rootPid`. A listener owned by an unrelated process means the port was
 * reused underneath us — refuse to proceed.
 */
export function checkPortOwner(
  port: number,
  rootPid: number,
  opts: {
    listeners?: PortListener[];
    table?: ProcInfo[];
  } = {},
): ListenerCheck {
  const listeners =
    opts.listeners ?? portListeners(port);
  if (listeners.length === 0) {
    return { ok: false, port, listeners, ownerPids: [], reason: "no-listener" };
  }
  const table = opts.table ?? listProcesses();
  const tree = collectTree([rootPid], table);
  const ownerPids = listeners.map((l) => l.pid).filter((pid) => tree.has(pid));
  if (ownerPids.length === 0) {
    return {
      ok: false,
      port,
      listeners,
      ownerPids,
      reason: `listener pid(s) ${listeners.map((l) => l.pid).join(",")} not in tree of ${rootPid}`,
    };
  }
  return { ok: true, port, listeners, ownerPids };
}

export interface ProcState {
  pid: number;
  label?: string;
  alive: boolean;
  stat?: string;
  command?: string;
}

/** Best-effort process state for diagnostics; never throws. */
export function procStates(
  entries: { pid: number; label?: string }[],
): ProcState[] {
  return entries.map(({ pid, label }) => {
    try {
      const out = execFileSync("ps", ["-p", String(pid), "-o", "pid=,stat=,command="], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      }).trim();
      if (!out) return { pid, ...(label ? { label } : {}), alive: false };
      const m = /^(\d+)\s+(\S+)\s+(.*)$/.exec(out);
      return {
        pid,
        ...(label ? { label } : {}),
        alive: true,
        ...(m?.[2] ? { stat: m[2] } : {}),
        ...(m?.[3] ? { command: m[3] } : {}),
      };
    } catch {
      return { pid, ...(label ? { label } : {}), alive: false };
    }
  });
}

// --- CLI -----------------------------------------------------------------
//
//   bun scripts/readiness/capture-matrix.ts wait-http <url>
//       --budget-ms N [--probe-timeout-ms N] [--poll-ms N]
//   bun scripts/readiness/capture-matrix.ts check-port <port> --root-pid PID
//   bun scripts/readiness/capture-matrix.ts proc-state <pid> [<pid>...]
//
// Every command prints one JSON object on stdout; exit 0 = ok, 1 = failed.

function arg(name: string): string | undefined {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
}
function numArg(name: string, fallback: number): number {
  const v = arg(name);
  if (v === undefined) return fallback;
  const n = Number(v);
  if (!Number.isFinite(n) || n <= 0) throw new Error(`${name} must be a positive number`);
  return n;
}

async function main(): Promise<void> {
  const cmd = process.argv[2];
  if (cmd === "wait-http") {
    const url = process.argv[3];
    if (!url) throw new Error("usage: wait-http <url> --budget-ms N");
    const res = await waitHttpReady(url, {
      budgetMs: numArg("--budget-ms", 30_000),
      probeTimeoutMs: numArg("--probe-timeout-ms", 2_000),
      pollMs: numArg("--poll-ms", 250),
    });
    console.log(JSON.stringify(res));
    process.exit(res.ok ? 0 : 1);
  }
  if (cmd === "check-port") {
    const port = Number(process.argv[3]);
    const rootPid = Number(arg("--root-pid"));
    if (!Number.isFinite(port) || port <= 0 || !Number.isFinite(rootPid) || rootPid <= 0) {
      throw new Error("usage: check-port <port> --root-pid PID");
    }
    const res = checkPortOwner(port, rootPid);
    console.log(JSON.stringify(res));
    process.exit(res.ok ? 0 : 1);
  }
  if (cmd === "proc-state") {
    const pids = process.argv.slice(3).map(Number).filter((n) => Number.isFinite(n) && n > 0);
    const res = procStates(pids.map((pid) => ({ pid })));
    console.log(JSON.stringify(res));
    process.exit(0);
  }
  throw new Error(`unknown command: ${cmd ?? "(none)"}`);
}

if (import.meta.main) {
  main().catch((e) => {
    console.error(e instanceof Error ? e.message : String(e));
    process.exit(2);
  });
}
