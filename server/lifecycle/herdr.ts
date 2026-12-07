/**
 * Local herdr server lifecycle (ADR-0039 + #730 amendment, issue #719).
 *
 * hoxay ensures the local herdr server is running at connect time but
 * never owns it: no stop on exit, no second server on a live socket.
 * Socket/env resolution stays with `herdr_socket_path()` — `HERDR_SOCKET`
 * overrides are honored because both the probe RPC and the spawned
 * `herdr server` read the same endpoint.
 *
 * Spawn args derive from the resolved socket (#730): bare `herdr server`
 * only binds the DEFAULT session — it ignores `HERDR_SOCKET`. A
 * `<config>/sessions/<name>/herdr.sock` target needs
 * `herdr --session <name> server`; any other socket has no known
 * auto-start mapping and fails honestly instead of spawning the wrong
 * server.
 */
import { spawn } from "node:child_process";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { HerdrError, herdrRpc, herdrSocketPath } from "../part01/herdr.ts";

export interface EnsureHerdrDeps {
  /** Connectivity probe; default is a `session.snapshot` RPC. */
  probe?: () => Promise<unknown>;
  /** Resolved socket the ensure targets; default `herdrSocketPath()`. */
  socketPath?: string;
  /** Detached `herdr` spawn; resolves once the process exists. */
  spawnServer?: (args: string[]) => Promise<void>;
  sleep?: (ms: number) => Promise<void>;
  now?: () => number;
  /** Total budget covering spawn + socket readiness. */
  deadlineMs?: number;
  pollMs?: number;
  probeTimeoutMs?: number;
}

const PROBE_METHOD = "session.snapshot";
const DEFAULT_DEADLINE_MS = 15_000;
const DEFAULT_POLL_MS = 250;
const DEFAULT_PROBE_TIMEOUT_MS = 2_000;

function defaultProbe(socketPath: string, timeoutMs: number): Promise<unknown> {
  return herdrRpc(PROBE_METHOD, {}, { timeoutMs, socketPath });
}

function defaultSpawn(args: string[]): Promise<void> {
  return new Promise((resolvePromise, reject) => {
    const child = spawn("herdr", args, { detached: true, stdio: "ignore" });
    child.once("error", (error) => reject(error));
    child.once("spawn", () => {
      // The server must outlive hoxay (ADR-0039 §2): detach from our
      // process group bookkeeping and never wait on it.
      child.unref();
      resolvePromise();
    });
  });
}

const message = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);

/** Expand a leading `~` the way a shell would for socket paths. */
function expandHome(path: string): string {
  if (path === "~") return homedir();
  if (path.startsWith("~/") || path.startsWith("~\\")) return join(homedir(), path.slice(2));
  return path;
}

/** The default socket with `HERDR_SOCKET` masked out. */
function defaultSocketPath(): string {
  const env = { ...process.env, HERDR_SOCKET: undefined };
  return herdrSocketPath(env);
}

const SESSION_SOCKET = /(^|[\\/])sessions[\\/]([^\\/]+)[\\/]herdr\.sock$/;

/**
 * Map a resolved socket path to `herdr` server argv, or `null` when no
 * auto-start mapping exists (#730). `null` means "do not spawn" — the
 * ensure fails honestly rather than starting the wrong session's server.
 */
export function spawnArgsForSocket(socketPath: string): string[] | null {
  const target = resolve(expandHome(socketPath));
  const fallback = resolve(expandHome(defaultSocketPath()));
  if (target === fallback) return ["server"];
  const name = target.match(SESSION_SOCKET)?.[2];
  if (name) return ["--session", name, "server"];
  return null;
}

/**
 * Ensure a local herdr server answers RPCs on `socketPath`. Fast path:
 * one probe; on any failure resolve spawn args from the socket (#730),
 * spawn detached, and poll until the deadline. Throws `herdr_missing`
 * when the binary cannot be spawned, `herdr_unmanageable` when the
 * socket has no auto-start mapping, and `herdr_start_timeout` when the
 * socket never answers — callers surface these as the boot failure,
 * never as fabricated state.
 */
export async function ensureHerdrServer(deps: EnsureHerdrDeps = {}): Promise<void> {
  const sleep = deps.sleep ?? ((ms: number) => new Promise((r) => setTimeout(r, ms)));
  const now = deps.now ?? (() => Date.now());
  const deadlineMs = deps.deadlineMs ?? DEFAULT_DEADLINE_MS;
  const pollMs = deps.pollMs ?? DEFAULT_POLL_MS;
  const probeTimeoutMs = deps.probeTimeoutMs ?? DEFAULT_PROBE_TIMEOUT_MS;
  const socketPath = deps.socketPath ?? herdrSocketPath();
  const probe = deps.probe ?? (() => defaultProbe(socketPath, probeTimeoutMs));
  const spawnServer = deps.spawnServer ?? defaultSpawn;

  let lastError: unknown;
  try {
    await probe();
    return;
  } catch (error) {
    lastError = error;
  }

  const args = spawnArgsForSocket(socketPath);
  if (args === null) {
    throw new HerdrError(
      "herdr_unmanageable",
      `cannot auto-start herdr for socket ${socketPath}: no session mapping`,
    );
  }
  try {
    await spawnServer(args);
  } catch (error) {
    throw new HerdrError("herdr_missing", `cannot start herdr server: ${message(error)}`);
  }

  const deadline = now() + deadlineMs;
  while (now() < deadline) {
    await sleep(pollMs);
    try {
      await probe();
      return;
    } catch (error) {
      lastError = error;
    }
  }
  throw new HerdrError(
    "herdr_start_timeout",
    `herdr server did not answer within ${deadlineMs}ms (last error: ${message(lastError)})`,
  );
}
