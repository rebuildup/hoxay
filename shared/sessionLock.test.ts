import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { acquireSessionLock, processAlive, sessionLockDir, sessionLockPath } from "./sessionLock.ts";

function tempState(): string {
  return mkdtempSync(join(tmpdir(), "hoxay-session-lock-"));
}

describe("sessionLockPath", () => {
  test("keeps the lock inside the state dir even for a hostile session name", () => {
    const dir = tempState();
    const path = sessionLockPath(dir, "../../etc/passwd");
    // The separators are flattened, so the name cannot traverse out of
    // the locks directory — the remaining dots are inert characters.
    expect(resolve(path)).toBe(path);
    expect(resolve(path).startsWith(resolve(join(dir, "locks")))).toBe(true);
    rmSync(dir, { recursive: true, force: true });
  });

  test("flattens separators so distinct sessions stay distinct", () => {
    const dir = tempState();
    const a = sessionLockPath(dir, "a/b");
    const b = sessionLockPath(dir, "a\\b");
    expect(a).toBe(b);
    rmSync(dir, { recursive: true, force: true });
  });
});

describe("sessionLockDir", () => {
  test("roots the lock at the socket's directory so all backends share it", () => {
    expect(sessionLockDir("/home/u/.config/herdr/sessions/s1/herdr.sock")).toBe(
      "/home/u/.config/herdr/sessions/s1",
    );
    expect(sessionLockDir("/home/u/.config/herdr/herdr.sock")).toBe("/home/u/.config/herdr");
  });

  test("a bare socket filename has no usable lock root", () => {
    expect(sessionLockDir("herdr.sock")).toBeUndefined();
  });
});

describe("processAlive", () => {
  test("the current process is alive", () => {
    expect(processAlive(process.pid)).toBe(true);
  });

  test("a non-existent pid is not alive", () => {
    expect(processAlive(0x7fffffff)).toBe(false);
    expect(processAlive(0)).toBe(false);
    expect(processAlive(-1)).toBe(false);
    expect(processAlive(Number.NaN)).toBe(false);
  });
});

describe("acquireSessionLock", () => {
  test("the first acquire wins and records this pid", () => {
    const dir = tempState();
    const lock = acquireSessionLock(dir, "s1");
    expect(lock.alreadyRunning).toBe(false);
    expect(lock.ownerPid).toBeUndefined();
    const path = sessionLockPath(dir, "s1");
    expect(readFileSync(path, "utf8").trim()).toBe(String(process.pid));
    rmSync(dir, { recursive: true, force: true });
  });

  test("a second acquire while the owner lives is refused", () => {
    const dir = tempState();
    const first = acquireSessionLock(dir, "s1");
    const second = acquireSessionLock(dir, "s1");
    expect(second.alreadyRunning).toBe(true);
    expect(second.ownerPid).toBe(process.pid);
    first.release();
    rmSync(dir, { recursive: true, force: true });
  });

  test("different sessions do not block each other", () => {
    const dir = tempState();
    expect(acquireSessionLock(dir, "s1").alreadyRunning).toBe(false);
    expect(acquireSessionLock(dir, "s2").alreadyRunning).toBe(false);
    rmSync(dir, { recursive: true, force: true });
  });

  test("a stale lock is taken over", () => {
    const dir = tempState();
    const path = sessionLockPath(dir, "s1");
    mkdirSync(join(dir, "locks"), { recursive: true });
    // A pid that is very unlikely to be alive.
    writeFileSync(path, "2147483646");
    const lock = acquireSessionLock(dir, "s1");
    expect(lock.alreadyRunning).toBe(false);
    expect(readFileSync(path, "utf8").trim()).toBe(String(process.pid));
    rmSync(dir, { recursive: true, force: true });
  });

  test("release removes our own lock, and only ours", () => {
    const dir = tempState();
    const lock = acquireSessionLock(dir, "s1");
    const path = sessionLockPath(dir, "s1");
    lock.release();
    expect(() => readFileSync(path, "utf8")).toThrow();

    // A lock owned by someone else must survive our release().
    const other = acquireSessionLock(dir, "s2");
    const otherPath = sessionLockPath(dir, "s2");
    writeFileSync(otherPath, "2147483646");
    other.release();
    expect(readFileSync(otherPath, "utf8").trim()).toBe("2147483646");
    rmSync(dir, { recursive: true, force: true });
  });

  test("releasing twice is safe", () => {
    const dir = tempState();
    const lock = acquireSessionLock(dir, "s1");
    lock.release();
    lock.release();
    rmSync(dir, { recursive: true, force: true });
  });
});
