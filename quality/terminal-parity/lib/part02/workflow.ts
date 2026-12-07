/**
 * Behavioural comparison harness (issue #640).
 *
 * The first version of this comparison judged hoxay by *formal* facts:
 * RPC method classification, key-binding coverage, action counts and
 * startup latency. Those facts describe the shape of an implementation,
 * not whether the client can carry a day of work. This module is the
 * replacement: it executes the **same workload** on both clients and
 * judges the **outcome**.
 *
 * Design rules that follow from that shift:
 *
 *   - a task is client-agnostic. Its `act` step is written twice (TUI
 *     and GUI) but both sides must reach the same observable outcome.
 *   - assertions are read out of band — the herdr server is the source
 *     of truth about panes, processes and agent state. A client that
 *     renders a lie is a failure even when its own screen looks right
 *     (AGENTS.md §3: the attach stream is the truth).
 *   - every wait is deadline-bounded. A timeout is a failure, never a
 *     measurement.
 *   - a task that cannot be automated on one side is still reported —
 *     as an open item with the reason — so the comparison never
 *     silently narrows.
 */
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync } from "node:fs";
import { arch, cpus, loadavg, platform } from "node:os";
import { join } from "node:path";
import { CdpClient, clickSelector, wheelSelector } from "../part01/cdp.ts";
import { TuiDriver } from "./tui.ts";
import type { Dimension } from "../../catalog.ts";
import {
  createElectronClient,
  createTuiClient,
  type ComparisonClient,
  type Side,
} from "../part01/client.ts";
import { createNativeClient, type NativeHost } from "./native.ts";

export type { Side } from "../part01/client.ts";
export { guiText, pressChar } from "../part01/client.ts";

export interface TaskOutcome {
  pass: boolean;
  /** Human-readable reason for a failure (absent on pass). */
  failure?: string | undefined;
  /** Evidence for the verdict (screen text, file content, states…). */
  detail?: Record<string, unknown> | undefined;
}

export interface WorkflowTask {
  id: string;
  dimension: Dimension;
  title: string;
  /** Wall-clock budget for `act` + `verify`. Exceeding it fails. */
  deadlineMs: number;
  /** Client-agnostic preparation. Runs before the client touches it. */
  setup?: (ctx: WorkflowCtx) => Promise<void>;
  /** The interaction itself, written per client. */
  act: (side: Side, ctx: WorkflowCtx) => Promise<void>;
  /** Outcome assertion. Side-specific observation channels are allowed. */
  verify: (side: Side, ctx: WorkflowCtx) => Promise<TaskOutcome>;
}

export interface WorkflowCtx {
  session: string;
  tmpDir: string;
  /** Run a herdr CLI command against the isolated session. */
  herdr(args: string[]): string;
  /** Run a herdr CLI command and parse its JSON payload. */
  herdrJson<T>(args: string[]): T;
  /** Read a file the workload produced. */
  readFile(path: string): string;
  tui?: TuiDriver | undefined;
  gui?: CdpClient | undefined;
  /** The native (gpui) host process, when the leg under test is `native`. */
  native?: NativeHost | undefined;
  /**
   * The client under measurement, seen through the client-agnostic
   * surface (issue #640). The tasks use it instead of a driver, so the
   * corpus can drive any client that implements the same surface.
   */
  client?: ComparisonClient | undefined;
  log(message: string): void;
}

export interface TaskResult {
  id: string;
  dimension: Dimension;
  title: string;
  side: Side;
  pass: boolean;
  failure?: string | undefined;
  /** ms spent in act+verify. */
  ms: number;
  detail?: Record<string, unknown> | undefined;
}

export interface WorkflowReport {
  side: Side;
  session: string;
  startedAt: string;
  finishedAt: string;
  host: { loadavg: number[]; cpus: number; platform: string; arch: string };
  results: TaskResult[];
  pass: boolean;
  failures: string[];
}

/* ------------------------------------------------------------------ */
/* context helpers                                                     */
/* ------------------------------------------------------------------ */

export function herdrRunner(session: string) {
  const run = (args: string[]): string =>
    execFileSync("herdr", ["--session", session, ...args], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  const runJson = <T,>(args: string[]): T => {
    const out = run(args);
    const start = out.indexOf("{");
    if (start < 0) throw new Error(`herdr ${args.join(" ")}: no JSON in output: ${out.slice(0, 200)}`);
    return JSON.parse(out.slice(start)) as T;
  };
  return { run, runJson };
}

export function makeCtx(
  session: string,
  tmpDir: string,
  drivers: { tui?: TuiDriver | undefined; gui?: CdpClient | undefined; native?: NativeHost | undefined },
): WorkflowCtx {
  const { run, runJson } = herdrRunner(session);
  mkdirSync(tmpDir, { recursive: true });
  return {
    session,
    tmpDir,
    herdr: run,
    herdrJson: runJson,
    readFile: (path: string) => {
      try {
        return readFileSync(path, "utf8");
      } catch {
        return "";
      }
    },
    // The drivers are attached *after* the context exists (the client
    // starts later), so they are bound live.
    get tui(): TuiDriver | undefined {
      return drivers.tui;
    },
    set tui(value: TuiDriver | undefined) {
      drivers.tui = value;
    },
    get gui(): CdpClient | undefined {
      return drivers.gui;
    },
    get native(): NativeHost | undefined {
      return drivers.native;
    },
    // The client is derived from the live driver: the driver is attached
    // after the context exists, so the surface has to follow it. The
    // native host object survives `restart()` — the client keeps
    // pointing at the same NativeHost whose session was respawned.
    get client(): ComparisonClient | undefined {
      if (drivers.tui) return createTuiClient(drivers.tui, runJson);
      if (drivers.gui) return createElectronClient(drivers.gui);
      if (drivers.native) return createNativeClient(drivers.native);
      return undefined;
    },
    set gui(value: CdpClient | undefined) {
      drivers.gui = value;
    },
    log: (message: string) => {
      process.stderr.write(`[workflow] ${message}\n`);
    },
  };
}

/* ------------------------------------------------------------------ */
/* client-side input helpers                                           */
/* ------------------------------------------------------------------ */

/** Keys that must be dispatched as key events, not as text insertion. */
export type KeyName = "Enter" | "Escape" | "Tab" | "Backspace" | "ArrowUp" | "ArrowDown";

const KEY_CODES: Record<KeyName, { key: string; code: string; vk: number }> = {
  Enter: { key: "Enter", code: "Enter", vk: 13 },
  Escape: { key: "Escape", code: "Escape", vk: 27 },
  Tab: { key: "Tab", code: "Tab", vk: 9 },
  Backspace: { key: "Backspace", code: "Backspace", vk: 8 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
};

/** Dispatch a key press to the GUI (keyDown + keyUp). */
export async function pressKey(cdp: CdpClient, key: KeyName): Promise<void> {
  const spec = KEY_CODES[key];
  for (const type of ["keyDown", "keyUp"] as const) {
    await cdp.send("Input.dispatchKeyEvent", {
      type,
      key: spec.key,
      code: spec.code,
      windowsVirtualKeyCode: spec.vk,
      nativeVirtualKeyCode: spec.vk,
    });
  }
}

/* ------------------------------------------------------------------ */
/* runner                                                              */
/* ------------------------------------------------------------------ */

export interface WorkflowRunOptions {
  side: Side;
  session: string;
  tasks: WorkflowTask[];
  /** Prepare the session before the client attaches. */
  prepare?: (ctx: WorkflowCtx) => Promise<void>;
  /** Start the client driver for the leg. */
  start?: (ctx: WorkflowCtx) => Promise<void>;
  /** Stop the client driver for the leg. */
  stop?: (ctx: WorkflowCtx) => Promise<void>;
  tmpDir?: string;
  /** The client drivers, bound into the context the tasks see. */
  drivers?: {
    tui?: TuiDriver | undefined;
    gui?: CdpClient | undefined;
    native?: NativeHost | undefined;
  };
  /** Per-task context factory — lets a task keep its own scratch files. */
  taskCtx?: (ctx: WorkflowCtx, task: WorkflowTask) => WorkflowCtx;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export async function runWorkflow(opts: WorkflowRunOptions): Promise<WorkflowReport> {
  const startedAt = new Date().toISOString();
  const ctx = makeCtx(
    opts.session,
    opts.tmpDir ?? join("/tmp", `parity-${opts.side}`),
    opts.drivers ?? {},
  );
  const results: TaskResult[] = [];

  await opts.prepare?.(ctx);
  await opts.start?.(ctx);

  try {
    for (const task of opts.tasks) {
      const taskCtx = opts.taskCtx ? opts.taskCtx(ctx, task) : ctx;
      await task.setup?.(taskCtx);
      const t0 = Date.now();
      let outcome: TaskOutcome = { pass: false, failure: "task did not run" };
      try {
        await withDeadline(task.act(opts.side, taskCtx), task.deadlineMs, `${task.id}.act`);
        outcome = await withDeadline(
          task.verify(opts.side, taskCtx),
          task.deadlineMs,
          `${task.id}.verify`,
        );
      } catch (e) {
        outcome = { pass: false, failure: (e as Error).message };
      }
      const ms = Date.now() - t0;
      // Failure forensics: the TUI screen at verdict time is the one
      // piece of evidence the task detail cannot see — a swallowed
      // chord or a modal still open shows up here and nowhere else
      // (F-009: the pane stayed blocked while the TUI screen state
      // was never recorded).
      const detail =
        !outcome.pass && ctx.tui
          ? {
              ...(outcome.detail ?? {}),
              tuiScreen: ctx.tui.screenText().split("\n").slice(-30).join("\n"),
            }
          : outcome.detail;
      results.push({
        id: task.id,
        dimension: task.dimension,
        title: task.title,
        side: opts.side,
        pass: outcome.pass,
        failure: outcome.failure,
        ms,
        detail,
      });
      ctx.log(`${task.id} ${outcome.pass ? "PASS" : `FAIL (${outcome.failure ?? "unknown"})`} ${ms}ms`);
      // Let the client settle before the next task touches the session.
      await sleep(150);
    }
  } finally {
    await opts.stop?.(ctx);
  }

  const failures = results.filter((r) => !r.pass).map((r) => `${r.id}: ${r.failure ?? "unknown"}`);
  return {
    side: opts.side,
    session: opts.session,
    startedAt,
    finishedAt: new Date().toISOString(),
    host: {
      loadavg: loadavg(),
      cpus: cpus().length,
      platform: platform(),
      arch: arch(),
    },
    results,
    pass: failures.length === 0,
    failures,
  };
}

/** Reject when a promise does not settle inside `ms`. */
export async function withDeadline<T>(promise: Promise<T>, ms: number, label: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const expiry = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(`${label}: deadline of ${ms}ms exceeded`)), ms);
    });
    return await Promise.race([promise, expiry]);
  } finally {
    clearTimeout(timer);
  }
}

/* ------------------------------------------------------------------ */
/* task helpers                                                        */
/* ------------------------------------------------------------------ */

/** Scroll the focused pane up with SGR mouse wheel events (TUI side). */
export async function wheelUpTui(tui: TuiDriver, rows: number, times = 3): Promise<void> {
  const screen = tui.screenRows();
  let col = Math.floor(60);
  for (const line of screen) {
    const idx = line.indexOf("│");
    if (idx >= 0) {
      col = idx + 2;
      break;
    }
  }
  const row = Math.max(2, Math.floor(screen.length / 2));
  for (let i = 0; i < times; i++) {
    // SGR wheel up: button 64, "M" press + "m" release.
    await tui.send(new TextEncoder().encode(`\x1b[<64;${col};${row}M\x1b[<64;${col};${row}m`));
    await sleep(80);
  }
  await tui.waitForOutput(3000, () => tui.screenText() !== screen.join("\n"));
}

/** Scroll the focused pane up with a wheel gesture (GUI side). */
export async function wheelUpGui(
  cdp: CdpClient,
  paneSelector: string,
  rows: number,
  times = 3,
): Promise<void> {
  for (let i = 0; i < times; i++) {
    await wheelSelector(cdp, paneSelector, rows);
    await sleep(80);
  }
}

/** Click a pane's terminal surface (GUI side).
 *
 *  The element can flicker: a workspace switch re-renders the terminal
 *  host, so a box that was visible a moment ago may be gone on the next
 *  evaluate. Retry the resolve+click instead of failing on the first
 *  miss — only a pane that stays absent for the whole window is a real
 *  "not mounted" failure. */
export async function focusPaneGui(cdp: CdpClient, paneSelector: string): Promise<void> {
  const deadline = Date.now() + 8_000;
  for (;;) {
    try {
      await clickSelector(cdp, paneSelector);
      await sleep(120);
      return;
    } catch (e) {
      if (Date.now() > deadline) throw e;
      await sleep(300);
    }
  }
}
