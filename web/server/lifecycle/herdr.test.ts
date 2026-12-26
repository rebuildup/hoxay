import { describe, expect, test } from "bun:test";
import { homedir } from "node:os";
import { join } from "node:path";
import { HerdrError } from "../herdr/client.ts";
import { ensureHerdrServer, spawnArgsForSocket } from "./herdr.ts";

/*
 * herdr server ensure contract (ADR-0039 + #730 amendment, issues
 * #719/#730): probe first, derive spawn args from the resolved socket
 * (bare `herdr server` binds only the default session), spawn detached
 * only when the socket does not answer, poll until the deadline, and
 * fail honestly — never fabricate a reachable server, never spawn the
 * wrong session's server.
 */

const instant = {
  sleep: () => Promise.resolve(),
  now: (() => {
    let t = 0;
    return () => (t += 1);
  })(),
};

const HERDR_DIR = process.platform === "win32"
  ? join(process.env.APPDATA!, "herdr")
  : join(process.env.HOME ?? homedir(), ".config", "herdr");
const DEFAULT_SOCK = join(HERDR_DIR, "herdr.sock");

describe("spawnArgsForSocket (#730)", () => {
  test("default socket maps to bare `herdr server`", () => {
    expect(spawnArgsForSocket(DEFAULT_SOCK)).toEqual(["server"]);
  });

  test("named-session socket maps to `herdr --session <name> server`", () => {
    const sock = join(HERDR_DIR, "sessions", "work", "herdr.sock");
    expect(spawnArgsForSocket(sock)).toEqual(["--session", "work", "server"]);
  });

  test("arbitrary socket has no auto-start mapping", () => {
    expect(spawnArgsForSocket("/tmp/forwarded/herdr.sock")).toBeNull();
    expect(spawnArgsForSocket("/tmp/herdr/sessions/nested/deep/herdr.sock")).toBeNull();
  });
});

describe("ensureHerdrServer", () => {
  test("returns without spawning when the probe already answers", async () => {
    let spawned = 0;
    let probes = 0;
    await ensureHerdrServer({
      socketPath: DEFAULT_SOCK,
      probe: () => {
        probes++;
        return Promise.resolve({});
      },
      spawnServer: () => {
        spawned++;
        return Promise.resolve();
      },
      ...instant,
    });
    expect(probes).toBe(1);
    expect(spawned).toBe(0);
  });

  test("spawns once then resolves when the socket comes up", async () => {
    let spawned = 0;
    let probes = 0;
    await ensureHerdrServer({
      socketPath: DEFAULT_SOCK,
      probe: () => {
        probes++;
        return probes < 3 ? Promise.reject(new Error("connect_failed")) : Promise.resolve({});
      },
      spawnServer: (args) => {
        spawned++;
        expect(args).toEqual(["server"]);
        return Promise.resolve();
      },
      ...instant,
    });
    expect(spawned).toBe(1);
    expect(probes).toBe(3);
  });

  test("named-session socket spawns with --session", async () => {
    const sock = join(homedir(), ".config", "herdr", "sessions", "work", "herdr.sock");
    const seen: string[][] = [];
    await ensureHerdrServer({
      socketPath: sock,
      probe: () => Promise.reject(new Error("connect_failed")),
      spawnServer: (args) => {
        seen.push(args);
        // Simulate the server arriving on the next probe.
        return Promise.resolve();
      },
      probeTimeoutMs: 1,
      deadlineMs: 1,
      pollMs: 0,
      sleep: () => Promise.resolve(),
      now: (() => {
        let t = 0;
        return () => (t += 100);
      })(),
    }).catch(() => {});
    // Probe never succeeds in this fake, so ensure times out — but the
    // spawn args are what matter here.
    expect(seen).toEqual([["--session", "work", "server"]]);
  });

  test("arbitrary socket fails herdr_unmanageable without spawning", async () => {
    let spawned = 0;
    const error = await ensureHerdrServer({
      socketPath: "/tmp/forwarded/herdr.sock",
      probe: () => Promise.reject(new Error("connect_failed")),
      spawnServer: () => {
        spawned++;
        return Promise.resolve();
      },
      ...instant,
    }).then(
      () => null,
      (e: unknown) => e,
    );
    expect(spawned).toBe(0);
    expect(error).toBeInstanceOf(HerdrError);
    expect((error as HerdrError).code).toBe("herdr_unmanageable");
  });

  test("rejects herdr_missing when the server cannot be spawned", async () => {
    await expect(
      ensureHerdrServer({
        socketPath: DEFAULT_SOCK,
        probe: () => Promise.reject(new Error("connect_failed")),
        spawnServer: () => Promise.reject(new Error("spawn herdr ENOENT")),
        ...instant,
      }),
    ).rejects.toMatchObject({ code: "herdr_missing" });
  });

  test("rejects herdr_start_timeout when the socket never answers", async () => {
    let spawned = 0;
    const error = await ensureHerdrServer({
      socketPath: DEFAULT_SOCK,
      probe: () => Promise.reject(new Error("connect_failed")),
      spawnServer: () => {
        spawned++;
        return Promise.resolve();
      },
      deadlineMs: 5,
      pollMs: 1,
      now: (() => {
        let t = 0;
        return () => (t += 2);
      })(),
      sleep: () => Promise.resolve(),
    }).then(
      () => null,
      (e: unknown) => e,
    );
    expect(spawned).toBe(1);
    expect(error).toBeInstanceOf(HerdrError);
    expect((error as HerdrError).code).toBe("herdr_start_timeout");
  });
});
