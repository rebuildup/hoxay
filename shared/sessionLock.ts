/**
 * Single-instance guard for the desktop product (issue #1085).
 *
 * Two clients attaching to the same herdr session is a supported
 * scenario — the herdr TUI and hoxay coexist by design (issue #640
 * compares them against one session). What is *not* supported is the
 * same product attaching twice: a second hoxay process against the
 * same session fights the first one for the operator role and the pane
 * focus, and the user sees one of the two windows silently not
 * reacting.
 *
 * The guard is a lock file next to the herdr socket, keyed by the
 * session it protects, holding the owning process id. The owner holds it
 * for its lifetime; a second process that finds a live owner refuses to
 * start.
 *
 * Design constraints:
 *
 * - The lock must never kill or disturb the owning process, and it must
 *   never stop the herdr server (ADR-0039 — herdr's lifecycle is not the
 *   client's to own).
 * - A stale lock (owner died without cleanup) must not wedge the
 *   product forever: the liveness check decides, not the lock's
 *   existence.
 * - The lock is keyed by the *session*, so a user running hoxay against
 *   two different sessions is not blocked, and it is rooted at the
 *   socket's directory so every backend and profile guards the same
 *   session against each other.
 * - Best effort against accidental double-launch, not a security
 *   boundary.
 *
 * The Rust native hosts carry the same contract in
 * `crates/herdr-ui/src/core/instance_lock.rs`; the two must agree on the
 * file layout so a session is guarded identically whichever backend
 * runs.
 */
import { closeSync, mkdirSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

/** Outcome of trying to become the single instance for a session. */
export interface SessionLock {
  /** True when another live process already owns the session. */
  readonly alreadyRunning: boolean;
  /** The owning process id when `alreadyRunning`, else undefined. */
  readonly ownerPid: number | undefined;
  /** Release the lock. Only removes it when this process still owns it. */
  release(): void;
}

/**
 * Directory that roots the session locks.
 *
 * The lock must be visible to every hoxay backend and profile that can
 * attach to the session, so it lives next to the herdr socket rather
 * than under any app's own state dir — the native host keeps its state
 * under `herdr-t3` while Electron uses `hoxay`/`hoxay-dev`, and
 * per-app roots let two backends attach to one session simultaneously
 * (issue #1085). The Rust host carries the same rule in
 * `crates/herdr-ui/src/core/instance_lock.rs`.
 *
 * `socketPath` is the resolved herdr socket path. Returns `undefined`
 * when it has no usable parent directory; the caller then skips the
 * guard rather than anchoring it to the process cwd.
 */
export function sessionLockDir(socketPath: string): string | undefined {
  const parent = dirname(socketPath);
  return parent === "." || parent === "" ? undefined : parent;
}

/**
 * The lock file path for a session under a state directory.
 *
 * Session names can contain path separators; they are flattened so a
 * session name can never escape the state directory.
 */
export function sessionLockPath(stateDir: string, session: string): string {
  const flat = session.replace(/[/\\:]/g, "_");
  return join(stateDir, "locks", `session-${flat}.lock`);
}

/**
 * Is a process with this id alive?
 *
 * `kill(pid, 0)` performs the existence and permission check without
 * delivering a signal. `EPERM` means the process exists but belongs to
 * another user — alive, just not ours to signal.
 */
export function processAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    // EPERM: the process exists but is owned by another user.
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

function readOwner(path: string): number | undefined {
  try {
    const text = readFileSync(path, "utf8").trim();
    const pid = Number.parseInt(text, 10);
    return Number.isInteger(pid) && pid > 0 ? pid : undefined;
  } catch {
    return undefined;
  }
}

function writeOwner(path: string): boolean {
  try {
    mkdirSync(join(path, ".."), { recursive: true });
    // `wx` fails when the file exists — the atomic create is what
    // resolves the race between two processes starting at once.
    const fd = openSync(path, "wx");
    try {
      writeFileSync(fd, String(process.pid));
    } finally {
      closeSync(fd);
    }
    return true;
  } catch {
    return false;
  }
}

/**
 * Try to become the single instance guarding `session`.
 *
 * `stateDir` is the directory that roots the locks — the herdr
 * socket's directory, per `sessionLockDir`. When the directory is not
 * writable the guard cannot be maintained, so it is skipped rather
 * than blocking the product.
 */
export function acquireSessionLock(stateDir: string, session: string): SessionLock {
  const path = sessionLockPath(stateDir, session);
  const release = () => {
    // Only remove the lock if we still own it — a stale-lock takeover by
    // another process must not be undone by the previous owner.
    if (readOwner(path) === process.pid) {
      try {
        rmSync(path, { force: true });
      } catch {
        // Best effort: a leftover lock is reclaimed by the liveness
        // check on the next launch.
      }
    }
  };

  if (writeOwner(path)) {
    return { alreadyRunning: false, ownerPid: undefined, release };
  }

  const owner = readOwner(path);
  if (owner !== undefined && processAlive(owner)) {
    return { alreadyRunning: true, ownerPid: owner, release: () => {} };
  }

  // Stale lock (the owner died without cleanup). Take it over — the
  // liveness check, not the lock's existence, is the authority.
  try {
    rmSync(path, { force: true });
  } catch {
    // Fall through: the create below decides.
  }
  if (writeOwner(path)) {
    return { alreadyRunning: false, ownerPid: undefined, release };
  }
  const second = readOwner(path);
  return {
    alreadyRunning: second !== undefined,
    ownerPid: second,
    release: () => {},
  };
}
