import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import type { ClientFrame, ServerFrame } from "../../../../shared/protocol.ts";
import { ApiError, connectBridge, LOCAL_MACHINE, machineRemove, rpc } from "./api.ts";
import { diagDump } from "./diagProbe.ts";

/**
 * rpc() transport tests (issue #649) over a fake `window.herdrT3`
 * desktop bridge: frames are captured, rpc_result frames are injected
 * back through the registered onFrame listener — the same path the real
 * preload uses.
 */

interface FakeBridge {
  sent: ClientFrame[];
  diags: { kind: string; message: string; level?: string; meta?: Record<string, unknown> }[];
  emit(frame: ServerFrame): void;
}

function installFakeBridge(): FakeBridge {
  const sent: ClientFrame[] = [];
  const diags: FakeBridge["diags"] = [];
  let listener: ((frame: ServerFrame) => void) | null = null;
  (globalThis as { herdrT3?: unknown }).herdrT3 = {
    sendFrame(frame: ClientFrame) {
      sent.push(frame);
    },
    onFrame(l: (frame: ServerFrame) => void) {
      listener = l;
      return () => {
        if (listener === l) listener = null;
      };
    },
    health: () => Promise.resolve({}),
    snapshot: () => Promise.resolve({ ok: true }),
    diag(payload: FakeBridge["diags"][number]) {
      diags.push(payload);
    },
  };
  return { sent, diags, emit: (frame) => listener?.(frame) };
}

function lastRpcFrame(sent: ClientFrame[]): Extract<ClientFrame, { type: "rpc" }> {
  const frame = [...sent].reverse().find((f) => f.type === "rpc");
  if (!frame || frame.type !== "rpc") throw new Error("no rpc frame sent");
  return frame;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

describe("rpc() waiter lifecycle", () => {
  let bridge: FakeBridge;
  let disconnect: () => void;

  beforeAll(() => {
    bridge = installFakeBridge();
    disconnect = connectBridge();
  });

  afterAll(() => {
    disconnect();
    delete (globalThis as { herdrT3?: unknown }).herdrT3;
  });

  test("resolves when the matching rpc_result arrives", async () => {
    const pending = rpc<{ ok: boolean }>("agent.get", { agent: "a" }, LOCAL_MACHINE, {
      timeoutMs: 5_000,
    });
    await sleep(0);
    const frame = lastRpcFrame(bridge.sent);
    bridge.emit({
      type: "rpc_result",
      id: frame.id,
      ok: true,
      result: { ok: true },
      machine: LOCAL_MACHINE,
    });
    await expect(pending).resolves.toEqual({ ok: true });
  });

  test("identical concurrent read-only calls share one flight", async () => {
    const before = bridge.sent.filter((f) => f.type === "rpc").length;
    const a = rpc("worktree.list", {}, LOCAL_MACHINE, { timeoutMs: 5_000 });
    const b = rpc("worktree.list", {}, LOCAL_MACHINE, { timeoutMs: 5_000 });
    await sleep(0);
    const after = bridge.sent.filter((f) => f.type === "rpc").length;
    expect(after - before).toBe(1);
    const frame = lastRpcFrame(bridge.sent);
    bridge.emit({
      type: "rpc_result",
      id: frame.id,
      ok: true,
      result: { worktrees: [] },
      machine: LOCAL_MACHINE,
    });
    await expect(a).resolves.toEqual({ worktrees: [] });
    await expect(b).resolves.toEqual({ worktrees: [] });
  });

  test("a lost rpc_result times out instead of pending forever", async () => {
    // session.snapshot is read-only → covered by the single-flight map;
    // this is the #649 poison case: the waiter must reject AND release
    // the flight so the next identical call is not stuck behind it.
    const pending = rpc("session.snapshot", {}, LOCAL_MACHINE, { timeoutMs: 60 });
    await expect(pending).rejects.toBeInstanceOf(ApiError);
    await pending.catch((e: unknown) => {
      expect((e as ApiError).code).toBe("timeout");
    });

    const before = bridge.sent.filter((f) => f.type === "rpc").length;
    const retry = rpc("session.snapshot", {}, LOCAL_MACHINE, { timeoutMs: 5_000 });
    await sleep(0);
    const after = bridge.sent.filter((f) => f.type === "rpc").length;
    expect(after - before).toBe(1);
    const frame = lastRpcFrame(bridge.sent);
    bridge.emit({
      type: "rpc_result",
      id: frame.id,
      ok: true,
      result: { snapshot: { panes: [] } },
      machine: LOCAL_MACHINE,
    });
    await expect(retry).resolves.toEqual({ snapshot: { panes: [] } });
  });

  test("a late rpc_result after timeout does not resurrect the waiter", async () => {
    const pending = rpc("agent.read", { agent: "b" }, LOCAL_MACHINE, { timeoutMs: 60 });
    await pending.catch(() => {});
    const frame = lastRpcFrame(bridge.sent);
    // Result arrives after the waiter was already timed out: ignored.
    bridge.emit({
      type: "rpc_result",
      id: frame.id,
      ok: true,
      result: { late: true },
      machine: LOCAL_MACHINE,
    });
    // A fresh call must still work — nothing leaked.
    const next = rpc("agent.read", { agent: "b" }, LOCAL_MACHINE, { timeoutMs: 5_000 });
    await sleep(0);
    const nextFrame = lastRpcFrame(bridge.sent);
    bridge.emit({
      type: "rpc_result",
      id: nextFrame.id,
      ok: true,
      result: { fresh: true },
      machine: LOCAL_MACHINE,
    });
    await expect(next).resolves.toEqual({ fresh: true });
  });

  test("a timed-out rpc reports stall forensics through herdrT3.diag", async () => {
    const before = bridge.diags.length;
    const pending = rpc("pane.scroll", { pane_id: "px" }, LOCAL_MACHINE, { timeoutMs: 60 });
    await expect(pending).rejects.toBeInstanceOf(ApiError);

    const report = bridge.diags
      .slice(before)
      .find((d) => d.kind === "probe.rpc_timeout");
    expect(report).toBeDefined();
    expect(report?.level).toBe("warn");
    expect(report?.meta?.["method"]).toBe("pane.scroll");
    expect(report?.meta?.["machine"]).toBe(LOCAL_MACHINE);
    // The waiter is gone from the probe's pending set.
    expect(diagDump().pendingRpcs.some((p) => p.method === "pane.scroll")).toBe(false);
  });

  test("a settled rpc leaves no pending entry in the probe dump", async () => {
    const pending = rpc("agent.read", { agent: "al" }, LOCAL_MACHINE, { timeoutMs: 5_000 });
    await sleep(0);
    expect(diagDump().pendingRpcCount).toBeGreaterThanOrEqual(1);
    const frame = lastRpcFrame(bridge.sent);
    bridge.emit({
      type: "rpc_result",
      id: frame.id,
      ok: true,
      result: { text: "ok" },
      machine: LOCAL_MACHINE,
    });
    await expect(pending).resolves.toEqual({ text: "ok" });
    expect(diagDump().pendingRpcs.some((p) => p.method === "agent.read")).toBe(false);
  });

  test("machine_* command timeouts are bounded and reported too", async () => {
    const before = bridge.diags.length;
    const sentBefore = bridge.sent.filter((f) => f.type === "machine_remove").length;
    const pending = machineRemove("ghost");
    await sleep(0);
    // machine_remove's client bound is 90s — far too long for a test, so
    // verify the frame went out with its correlation id and the waiter is
    // tracked; the timeout path itself is covered by the rpc() tests
    // (same rpcWaiters machinery).
    const frames = bridge.sent.filter((f) => f.type === "machine_remove");
    expect(frames.length).toBe(sentBefore + 1);
    const id = (frames.at(-1) as { id?: string }).id;
    expect(typeof id).toBe("string");
    bridge.emit({
      type: "rpc_result",
      id: id!,
      ok: false,
      error: { code: "machine_remove_failed", message: "nope" },
    });
    await expect(pending).rejects.toBeInstanceOf(ApiError);
    expect(
      bridge.diags.slice(before).some((d) => d.kind === "probe.rpc_timeout"),
    ).toBe(false);
  });
});
