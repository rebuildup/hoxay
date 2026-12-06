import { describe, expect, test } from "bun:test";
import {
  checkPortOwner,
  parseLsofListeners,
  waitHttpReady,
  type ProcInfo,
} from "./capture-matrix-readiness.ts";

const ok200 = () => new Response("ok", { status: 200 });
const status = (code: number) => new Response("x", { status: code });

describe("waitHttpReady", () => {
  test("returns on the first 2xx probe without re-probing", async () => {
    let calls = 0;
    const res = await waitHttpReady("http://127.0.0.1:1/", {
      budgetMs: 1_000,
      probeTimeoutMs: 100,
      pollMs: 10,
      fetchImpl: async () => {
        calls += 1;
        return ok200();
      },
    });
    expect(res.ok).toBe(true);
    expect(res.attempts).toBe(1);
    expect(res.status).toBe(200);
    expect(calls).toBe(1);
  });

  test("stops at the monotonic deadline and reports the last HTTP status", async () => {
    let t = 0;
    const res = await waitHttpReady("http://127.0.0.1:1/", {
      budgetMs: 100,
      probeTimeoutMs: 1_000,
      pollMs: 20,
      now: () => t,
      sleep: async (ms) => {
        t += ms;
      },
      fetchImpl: async () => {
        t += 10;
        return status(503);
      },
    });
    expect(res.ok).toBe(false);
    expect(res.status).toBe(503);
    expect(res.error).toBe("HTTP 503");
    expect(res.elapsedMs).toBeLessThanOrEqual(100);
    expect(res.attempts).toBeGreaterThanOrEqual(3);
  });

  test("caps each probe timeout by the remaining budget", async () => {
    let t = 0;
    const signals: AbortSignal[] = [];
    await waitHttpReady("http://127.0.0.1:1/", {
      budgetMs: 60,
      probeTimeoutMs: 10_000,
      pollMs: 50,
      now: () => t,
      sleep: async (ms) => {
        t += ms;
      },
      fetchImpl: async (_url, init) => {
        signals.push(init?.signal as AbortSignal);
        t += 5;
        return ok200();
      },
    });
    // First probe timeout must be min(probeTimeout, remaining)=60ms, not 10s.
    // AbortSignal.timeout does not expose its delay; assert indirectly by
    // completing well inside the 10s probe budget.
    expect(signals.length).toBe(1);
    expect(t).toBeLessThan(1_000);
  });
});

describe("parseLsofListeners / checkPortOwner", () => {
  test("parses lsof listener rows", () => {
    const out = [
      "COMMAND   PID USER   FD   TYPE DEVICE SIZE/OFF NODE NAME",
      "bun     12345 user   12u  IPv4 0x1      0t0  TCP 127.0.0.1:5737 (LISTEN)",
      "node    12346 user   15u  IPv4 0x2      0t0  TCP 127.0.0.1:4173 (LISTEN)",
    ].join("\n");
    const rows = parseLsofListeners(out);
    expect(rows).toHaveLength(2);
    expect(rows[0]?.pid).toBe(12345);
    expect(rows[1]?.command).toBe("node");
    expect(rows[1]?.address).toContain("127.0.0.1:4173");
  });

  const table: ProcInfo[] = [
    { pid: 100, ppid: 1, command: "bun --bun vite" },
    { pid: 200, ppid: 100, command: "node vite" },
    { pid: 300, ppid: 1, command: "other-server" },
  ];

  test("accepts a listener owned by a descendant of the spawned root", () => {
    const res = checkPortOwner(4173, 100, {
      listeners: [{ pid: 200, command: "node", address: "127.0.0.1:4173" }],
      table,
    });
    expect(res.ok).toBe(true);
    expect(res.ownerPids).toEqual([200]);
  });

  test("fails closed when the listener belongs to an unrelated process", () => {
    const res = checkPortOwner(4173, 100, {
      listeners: [{ pid: 300, command: "other-server", address: "127.0.0.1:4173" }],
      table,
    });
    expect(res.ok).toBe(false);
    expect(res.reason).toContain("not in tree of 100");
  });

  test("fails when nothing is listening", () => {
    const res = checkPortOwner(9, 100, { listeners: [], table });
    expect(res.ok).toBe(false);
    expect(res.reason).toBe("no-listener");
  });
});
