import { afterAll, describe, expect, test } from "bun:test";
import {
  diagDump,
  noteBridgeFrame,
  noteNavigate,
  noteObserveBound,
  noteRpcResult,
  noteRpcSent,
  noteRpcSettled,
  noteRpcTimeout,
  noteSnapshotPush,
} from "./diagProbe.ts";

/**
 * Stall-forensics probe tests (issue #649). The module keeps renderer-side
 * timestamps + pending-RPC state so a packaged-app soak can attribute a
 * >10s workspace-switch stall to a layer: renderer JS (event-loop lag),
 * RPC round-trip (pending waiters), IPC/bridge (frame timestamps) or herdr.
 */

interface DiagReport {
  kind: string;
  message: string;
  level?: string;
  meta?: Record<string, unknown>;
}

const reports: DiagReport[] = [];

(globalThis as { herdrT3?: unknown }).herdrT3 = {
  diag(payload: DiagReport) {
    reports.push(payload);
  },
};

afterAll(() => {
  delete (globalThis as { herdrT3?: unknown }).herdrT3;
});

describe("diagProbe pending-RPC tracking", () => {
  test("sent RPCs appear in the dump and settle removes them", () => {
    noteRpcSent("c1", "session.snapshot", "local");
    let dump = diagDump();
    expect(dump.pendingRpcCount).toBe(1);
    expect(dump.pendingRpcs[0]).toMatchObject({ method: "session.snapshot", machine: "local" });
    expect(typeof dump.pendingRpcs[0]?.ageMs).toBe("number");

    noteRpcSettled("c1");
    dump = diagDump();
    expect(dump.pendingRpcCount).toBe(0);
    expect(dump.pendingRpcs).toEqual([]);
  });

  test("noteRpcTimeout clears the waiter and forwards a warn report", () => {
    const before = reports.length;
    noteRpcSent("c2", "workspace.focus", "local");
    noteRpcTimeout("c2", "workspace.focus", "local", 30_000);

    const dump = diagDump();
    expect(dump.pendingRpcCount).toBe(0);

    const report = reports.slice(before).find((r) => r.kind === "probe.rpc_timeout");
    expect(report).toBeDefined();
    expect(report?.level).toBe("warn");
    expect(report?.meta?.["method"]).toBe("workspace.focus");
    expect(report?.meta?.["waitedMs"]).toBe(30_000);
    // The pending list rides along so the log shows what else was stuck.
    expect(Array.isArray(report?.meta?.["pendingRpcs"])).toBe(true);
  });

  test("rpc_result arrivals refresh the last-result timestamp", () => {
    const before = diagDump().lastRpcResultAgeMs;
    noteRpcResult();
    const after = diagDump().lastRpcResultAgeMs;
    expect(after).not.toBeNull();
    expect(after!).toBeLessThanOrEqual((before ?? 60_000) + 1_000);
  });
});

describe("diagProbe layer timestamps", () => {
  test("navigate records hash and dedupes repeats", () => {
    const eventsBefore = diagDump().events.length;
    noteNavigate("#/w/local/w1");
    noteNavigate("#/w/local/w1"); // same hash: timestamp updates, no new event
    noteNavigate("#/w/local/w2");

    const dump = diagDump();
    expect(dump.lastNavigate?.hash).toBe("#/w/local/w2");
    const navEvents = dump.events.filter((e) => e.kind === "navigate");
    expect(navEvents.length).toBeGreaterThanOrEqual(2);
    expect(dump.events.length).toBeGreaterThan(eventsBefore);
  });

  test("bridge frames count per type and snapshot pushes carry the machine", () => {
    noteBridgeFrame("terminal_data");
    noteBridgeFrame("terminal_data");
    noteBridgeFrame("rpc_result");
    noteSnapshotPush("local");

    const dump = diagDump();
    expect(dump.bridgeFrameCounts["terminal_data"]).toBeGreaterThanOrEqual(2);
    expect(dump.bridgeFrameCounts["rpc_result"]).toBeGreaterThanOrEqual(1);
    expect(dump.lastSnapshotPush?.machine).toBe("local");
    expect(dump.lastBridgeFrame?.ageMs).toBeGreaterThanOrEqual(0);
  });

  test("observe bound degradation is recorded and forwarded at info level", () => {
    const before = reports.length;
    noteObserveBound();
    const report = reports.slice(before).find((r) => r.kind === "probe.observe_snapshot_bound");
    expect(report).toBeDefined();
    expect(report?.level).toBe("info");
    const dump = diagDump();
    expect(dump.events.some((e) => e.kind === "observe_snapshot_bound")).toBe(true);
  });

  test("dump stays bounded: events ring never exceeds its cap", () => {
    for (let i = 0; i < 300; i++) noteNavigate(`#/w/local/w${i}`);
    const dump = diagDump();
    expect(dump.events.length).toBeLessThanOrEqual(50); // DUMP_EVENTS tail
    expect(dump.lastNavigate?.hash).toBe("#/w/local/w299");
  });
});
