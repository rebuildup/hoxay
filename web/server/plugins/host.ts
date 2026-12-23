/**
 * hoxay-plugins contract boundary (ADR-0011, issue #219).
 *
 * The bridge never proxies plugin sockets and never reads plugin state
 * files: every capability is consumed by executing the plugin's own CLI
 * (`<plugin_root>/bin/<name> <command>` — the native-binary contract
 * layout, hoxay-plugins ADR-0035/0037) as argv **on the host
 * that owns the herdr session** — direct spawn locally, ssh on saved
 * machines. Discovery (`herdr plugin list --json`), capability
 * verification and the command call are separate steps so that
 * not-installed / disabled / incompatible / unreachable / contract-error
 * stay distinct instead of collapsing into an empty result.
 */
import { spawn, type SpawnOptions } from "node:child_process";
import { existsSync } from "node:fs";
import type { PluginCallResult, PluginListEntry, PluginListResult } from "../../../shared/protocol.ts";
import { HerdrError, herdrSocketPath } from "../herdr/client.ts";
import { metricInc, metricTimed } from "../bridge/metrics.ts";

/* ------------------------------------------------------------------ */
/* Host execution                                                       */
/* ------------------------------------------------------------------ */

export interface PluginExecOutcome {
  /** Exit code; null when the process could not be spawned/exec failed. */
  code: number | null;
  stdout: string;
  stderr: string;
  timedOut: boolean;
  /** Spawn/transport-level failure text when code is null. */
  error?: string;
}

export interface PluginExecOptions {
  /** Host-local working directory (plugin_root for contract calls). */
  cwd?: string;
  timeoutMs: number;
  /**
   * Environment variable names removed from the child environment.
   * Plugin CLIs resolve their target socket/session from
   * HERDR_SOCKET_PATH / HERDR_SESSION (env beats `--session`) and the
   * target pane from HERDR_PANE_ID / HERDR_PLUGIN_CONTEXT_JSON when no
   * positional is given — and for `branch`/`upstream` env takes
   * precedence over positionals — so a hoxay server running inside a
   * herdr pane must not leak those variables into plugin processes
   * (ADR-0011/ADR-0022, issues #228/#270). Names are *removed*, not
   * blanked: the `herdr` binary treats a present-but-empty
   * HERDR_SOCKET_PATH as an explicit override.
   */
  envRemove?: string[];
  /**
   * Environment variables set on the child *after* `envRemove` runs.
   * Used to hand `herdr plugin list` the bridge's resolved socket as
   * HERDR_SOCKET_PATH — the `herdr` CLI has no `--socket` flag, so env
   * is its only explicit socket override (issue #289).
   */
  envSet?: Record<string, string>;
  /**
   * Payload written to the child's stdin, then stdin is closed (issue
   * #458): contracts like textgen-v1 `generate` read their JSON input
   * from stdin and have no remote file-write channel for `--input
   * FILE`. Always ended — even when undefined — so a CLI that reads
   * stdin sees EOF instead of hanging. Bounded upstream by the
   * `plugin_call` frame validator (256 KiB).
   */
  stdin?: string;
}

/** Executes argv on the host owning the herdr session. */
export interface PluginHost {
  exec(argv: string[], options: PluginExecOptions): Promise<PluginExecOutcome>;
  /**
   * Session name passed to the plugin CLI as `--session`, or undefined
   * for the default session (the plugin maps `default` to a named-session
   * socket that does not exist — ADR-0011 §5).
   */
  pluginSession?: string;
  /**
   * Absolute path of the herdr API socket this host's session lives on
   * (the same socket the bridge connects to). Passed to plugin CLIs as
   * `--socket PATH` — upstream `socketFor` gives an explicit socketPath
   * precedence over `HERDR_SOCKET_PATH`/`--session`/default resolution —
   * and to `herdr plugin list` as `HERDR_SOCKET_PATH` (the herdr CLI has
   * no `--socket` flag). Wins over `pluginSession` when both are set
   * (issue #289).
   */
  pluginSocket?: string;
  /**
   * argv prefix for herdr CLI calls (`plugin list` discovery). Local
   * hosts leave this unset → plain `herdr`; SSH hosts pass the resolved
   * remote herdr path.
   */
  herdrArgv?: string[];
}

/**
 * Per-stream ceiling for plugin exec output, shared by the local spawn
 * path and the SSH transport (issue #537): a plugin emitting unbounded
 * stdout must not grow bridge memory without limit. The cap keeps the
 * *tail* — same semantics on both transports.
 */
export const OUTPUT_CAP = 16 * 1024 * 1024;

/**
 * Append one chunk under OUTPUT_CAP, keeping the most recent bytes.
 * Exported so ssh.ts applies the identical tail-cap to remote execs.
 */
export function appendOutputCapped(current: string, chunk: Buffer): string {
  return current.length >= OUTPUT_CAP ? current : (current + chunk.toString("utf8")).slice(-OUTPUT_CAP);
}

/**
 * Kill a spawned plugin process *and its descendants* (issue #537).
 * `child.kill()` alone only signals the direct child — a plugin CLI that
 * spawned `git`/helpers would leave them running after a timeout.
 *
 * POSIX: the child is spawned `detached`, making it a process-group
 * leader, so `kill(-pid)` reaches the whole group. Windows has no
 * POSIX-style groups for this: `taskkill /T /F` walks the tree instead
 * (plain `child.kill` there maps to TerminateProcess — direct child
 * only).
 */
function killProcessTree(child: ReturnType<typeof spawn>): void {
  const pid = child.pid;
  if (pid === undefined) return;
  if (process.platform === "win32") {
    // Do NOT child.kill() first: once the root is dead `taskkill /T`
    // can no longer resolve the tree and grandchildren would survive.
    // The direct kill is only a failsafe for taskkill being unavailable.
    const fallback = () => {
      try {
        child.kill("SIGKILL");
      } catch {
        /* already dead */
      }
    };
    try {
      const killer = spawn("taskkill", ["/pid", String(pid), "/T", "/F"], { stdio: "ignore" });
      killer.on("error", fallback);
      killer.unref();
    } catch {
      /* spawn threw synchronously — taskkill unavailable */
      fallback();
    }
    return;
  }
  try {
    process.kill(-pid, "SIGKILL");
    return;
  } catch {
    /* not a group leader (spawn without detached) — direct kill below */
  }
  try {
    child.kill("SIGKILL");
  } catch {
    /* already dead */
  }
}

function collect(child: ReturnType<typeof spawn>, timeoutMs: number): Promise<PluginExecOutcome> {
  return new Promise((resolve) => {
    let stdout = "";
    let stderr = "";
    let settled = false;
    let timedOut = false;
    const finish = (outcome: PluginExecOutcome) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(outcome);
    };
    const timer = setTimeout(() => {
      timedOut = true;
      killProcessTree(child);
      finish({ code: null, stdout, stderr, timedOut: true });
    }, timeoutMs);
    timer.unref?.();
    child.stdout?.on("data", (c: Buffer) => (stdout = appendOutputCapped(stdout, c)));
    child.stderr?.on("data", (c: Buffer) => (stderr = appendOutputCapped(stderr, c)));
    child.on("error", (err) => {
      finish({ code: null, stdout, stderr, timedOut, error: err.message });
    });
    child.on("close", (code) => {
      finish({ code, stdout, stderr, timedOut });
    });
  });
}

/**
 * Builds the child environment for a plugin exec: a copy of `base`
 * (the bridge process env by default) with `envRemove` keys deleted
 * and `envSet` applied last — envSet wins over envRemove because the
 * scrub deletes ambient targeting vars and the bridge then re-pins the
 * ones it resolved itself. Returns undefined when neither is requested
 * so spawn inherits the parent env untouched. Exported so the scrub
 * contract is unit-testable on the returned object without spawning a
 * subprocess (issues #385/#402).
 */
export function pluginChildEnv(
  options: Pick<PluginExecOptions, "envRemove" | "envSet">,
  base: NodeJS.ProcessEnv = process.env,
): NodeJS.ProcessEnv | undefined {
  const envRemove = options.envRemove ?? [];
  const envSet = options.envSet ?? {};
  if (envRemove.length === 0 && Object.keys(envSet).length === 0) return undefined;
  const env = { ...base };
  for (const key of envRemove) delete env[key];
  for (const [key, value] of Object.entries(envSet)) env[key] = value;
  return env;
}

/**
 * Local host: argv runs directly; PATH resolution is the OS default.
 * `socketPath` is the herdr API socket the bridge itself uses
 * (`herdrSocketPath()` — `HERDR_SOCKET` env or the default socket); it
 * is forwarded to every plugin exec so contract calls, capability
 * probes and `herdr plugin list` discovery all target the same
 * Host/Session instead of silently falling back to the default session
 * (issue #289).
 *
 * `envBase` is a test seam (issues #385/#402): the base environment
 * `pluginChildEnv` copies before applying `envRemove`/`envSet`. It
 * defaults to the live `process.env` *at exec time*, so production
 * callers never pass it; tests inject a synthetic ambient env instead
 * of mutating `process.env`, which raced with other env-sensitive
 * tests under full-suite parallelism.
 */
export function localPluginHost(
  socketPath: string = herdrSocketPath(),
  envBase?: NodeJS.ProcessEnv,
): PluginHost {
  return {
    pluginSocket: socketPath,
    exec(argv, options) {
      if (argv.length === 0) {
        return Promise.resolve({ code: null, stdout: "", stderr: "", timedOut: false, error: "empty argv" });
      }
      const env = pluginChildEnv(options, envBase ?? process.env);
      const spawnOptions: SpawnOptions = {
        cwd: options.cwd,
        // stdin is a pipe (not "ignore") so contract payloads can be
        // written; it is always ended immediately after the write so
        // stdin-reading CLIs see EOF (issue #458).
        stdio: ["pipe", "pipe", "pipe"],
        // POSIX only: make the child a process-group leader so a timeout
        // can SIGKILL the whole tree, not just the direct `bun` process
        // (issue #537). On Windows `detached` would allocate a visible
        // console — the tree kill there goes through taskkill /T instead.
        detached: process.platform !== "win32",
      };
      if (env !== undefined) spawnOptions.env = env;
      let child: ReturnType<typeof spawn>;
      try {
        child = spawn(argv[0] as string, argv.slice(1), spawnOptions);
      } catch (error) {
        return Promise.resolve({
          code: null,
          stdout: "",
          stderr: "",
          timedOut: false,
          error: error instanceof Error ? error.message : String(error),
        });
      }
      // EPIPE when the child exits before consuming stdin is benign.
      child.stdin?.on("error", () => {});
      child.stdin?.end(options.stdin ?? "");
      return collect(child, options.timeoutMs);
    },
  };
}

/* ------------------------------------------------------------------ */
/* Service                                                              */
/* ------------------------------------------------------------------ */

const DISCOVERY_TTL_MS = 30_000;
const CAPABILITY_TTL_MS = 60_000;
/**
 * TTL for cached contract-read documents (issue #424). Bounds staleness
 * for changes made outside this process (other clients, the plugin's own
 * triggers); mutations executed through this service purge the plugin's
 * entries immediately, so the TTL only covers out-of-band change. Kept
 * in step with `READ_CACHE_TTL` in `../../crates/herdr-bridge/src/plugins.rs`.
 */
const READ_CACHE_TTL_MS = 5_000;
const DEFAULT_TIMEOUT_MS = 15_000;

/**
 * Bound on plugin processes executing concurrently *per machine*
 * (issue #538). Every plugin_call/plugin_list/capability probe spawns a
 * fresh `bun` process; pane fan-out (e.g. per-pane git status refreshes)
 * can burst dozens of them at once and starve the host. The default of
 * 4 keeps interactive latency low while a burst queues instead of
 * stampeding; override with HERDR_T3_PLUGIN_MAX_CONCURRENT (positive
 * integer, anything else falls back to the default).
 */
const DEFAULT_MAX_CONCURRENT_EXECS = 4;

function pluginMaxConcurrentExecs(env: NodeJS.ProcessEnv = process.env): number {
  const raw = env["HERDR_T3_PLUGIN_MAX_CONCURRENT"];
  const parsed = raw === undefined ? Number.NaN : Number(raw);
  return Number.isInteger(parsed) && parsed > 0 ? parsed : DEFAULT_MAX_CONCURRENT_EXECS;
}

interface ExecSlotWaiter {
  grant: () => void;
  cancel: () => void;
}

interface ExecSlot {
  active: number;
  waiting: ExecSlotWaiter[];
}

// textgen-v1 agent-path tasks default to 120–600s internally
// (review_guide 600s, issue #458); the cap must cover the largest
// per-task default or long generations die as plugin_timeout.
const MAX_TIMEOUT_MS = 600_000;

/**
 * Env vars that can redirect a plugin/herdr CLI to a different herdr
 * session, socket or pane. A hoxay server launched inside a herdr
 * pane (or a plugin runtime) inherits all of them; plugin CLIs resolve
 * the socket as `HERDR_SOCKET_PATH` > `--session`/`HERDR_SESSION` >
 * default, so an ambient `HERDR_SOCKET_PATH` would silently override the
 * explicit `--session` appended for named sessions and point mutations
 * at a foreign Host/Session/Pane (upstream hoxay-plugins#83, issue
 * #270). The list mirrors herdr's own `scrub_herdr_runtime_env` for
 * plugin-spawned commands (src/cli/plugin.rs).
 *
 * Scrub semantics are *removal*, not blanking: plugin CLIs treat an
 * empty value as unset, but the `herdr` binary itself treats a present
 * `HERDR_SOCKET_PATH` (even empty) as an explicit override — local
 * spawn deletes the keys and the SSH path unsets them remotely.
 *
 * The list also covers `GIT_*` repo/config/transport targeting vars
 * (ADR-0023): upstream git invocations inherit the plugin CLI's
 * environment verbatim, so ambient `GIT_DIR`/`GIT_CONFIG_*`/`GIT_SSH*`
 * would redirect plugin git operations to a foreign repository,
 * object store, config or transport.
 */
export const PLUGIN_ENV_SCRUB = [
  // Socket/session targeting.
  "HERDR_SOCKET_PATH",
  "HERDR_CLIENT_SOCKET_PATH",
  "HERDR_SESSION",
  // Pane identity injected into herdr panes and plugin runtimes.
  "HERDR_PANE_ID",
  "HERDR_WORKSPACE_ID",
  "HERDR_TAB_ID",
  "HERDR_PLUGIN_CONTEXT_JSON",
  // Runtime markers and the plugin-runtime injection set.
  "HERDR_BIN_PATH",
  "HERDR_ENV",
  "HERDR_PLUGIN_ID",
  "HERDR_PLUGIN_ROOT",
  "HERDR_PLUGIN_CONFIG_DIR",
  "HERDR_PLUGIN_STATE_DIR",
  "HERDR_PLUGIN_ENTRYPOINT_ID",
  "HERDR_PLUGIN_ACTION_ID",
  "HERDR_PLUGIN_EVENT",
  "HERDR_PLUGIN_EVENT_JSON",
  "HERDR_PLUGIN_CLICKED_URL",
  "HERDR_PLUGIN_LINK_HANDLER_ID",
  // Git repo/config/transport targeting (ADR-0023, issue #280,
  // upstream hoxay-plugins#96). Plugin git invocations inherit this
  // environment verbatim — upstream git-core spreads process.env into
  // every `git` spawn with only GIT_TERMINAL_PROMPT/GIT_OPTIONAL_LOCKS
  // pinned — so ambient GIT_* vars can point plugin git operations at a
  // different repository, index, object store, config file or ssh
  // transport.
  //
  // Repository / index / object-store targeting.
  "GIT_DIR",
  "GIT_WORK_TREE",
  "GIT_INDEX_FILE",
  "GIT_OBJECT_DIRECTORY",
  "GIT_ALTERNATE_OBJECT_DIRECTORIES",
  "GIT_COMMON_DIR",
  "GIT_NAMESPACE",
  "GIT_PREFIX",
  "GIT_CEILING_DIRECTORIES",
  "GIT_DISCOVERY_ACROSS_FILESYSTEM",
  // Config file targeting and env-config injection. GIT_CONFIG_COUNT
  // alone disables the GIT_CONFIG_KEY_<n>/GIT_CONFIG_VALUE_<n> family:
  // git only reads those indexed pairs when COUNT is set, so scrubbing
  // the count neutralizes arbitrary indices without prefix matching.
  // GIT_CONFIG_PARAMETERS is git's internal `-c` passthrough and is
  // parsed whenever present.
  "GIT_CONFIG",
  "GIT_CONFIG_GLOBAL",
  "GIT_CONFIG_SYSTEM",
  "GIT_CONFIG_NOSYSTEM",
  "GIT_CONFIG_PARAMETERS",
  "GIT_CONFIG_COUNT",
  // Transport / subprocess lookup. GIT_SSH*/GIT_PROXY_COMMAND redirect
  // fetch/push transport; GIT_ASKPASS and GIT_EXEC_PATH select
  // executables git runs.
  "GIT_SSH",
  "GIT_SSH_COMMAND",
  "GIT_ASKPASS",
  "GIT_PROXY_COMMAND",
  "GIT_EXEC_PATH",
  //
  // Deliberately NOT scrubbed: GIT_PAGER/GIT_EDITOR/GIT_SEQUENCE_EDITOR/
  // GIT_MERGE_AUTOEDIT (editor/pager program selection, not repo
  // targeting; interactive prompting is already pinned off upstream via
  // GIT_TERMINAL_PROMPT=0), GIT_SSH_VARIANT (output parsing only),
  // GIT_AUTHOR_*/GIT_COMMITTER_* (commit identity), GIT_TRACE*/
  // diagnostics, GIT_TEMPLATE_DIR (init-only), and git-internal
  // GIT_QUARANTINE_PATH/GIT_SHALLOW_FILE/GIT_REPLACE_REF_BASE.
];

export interface PluginCallRequest {
  plugin: string;
  command: string;
  args?: string[] | undefined;
  /** Written to the plugin CLI's stdin, then closed (issue #458). */
  stdin?: string | undefined;
  timeoutMs?: number | undefined;
}

interface DiscoveryCacheEntry {
  at: number;
  result: PluginListResult;
}

interface CapabilityCacheEntry {
  at: number;
  /**
   * Parsed capability document. Probe failures AND documents without a
   * `contract` field are never cached (issue #339): both are either a
   * cold-start transient or a genuinely incompatible plugin, and either
   * way the next call must re-probe rather than replay a poisoned TTL
   * window.
   */
  doc: Record<string, unknown>;
}

interface ReadCacheEntry {
  at: number;
  /**
   * The machine's read generation when the producing call started.
   * `invalidate` bumps the generation, so a document written by an
   * operation that began before the invalidate is never served
   * afterwards (issue #424).
   */
  gen: number;
  /** The plugin's own JSON document, verbatim (issue #424). */
  doc: Record<string, unknown>;
}

/**
 * The compatibility gate field (issue #339): a capability document only
 * counts when it carries a non-empty `contract` string — the same check
 * `callInner` applies before gating commands. A document without it is
 * indistinguishable from cold-start noise (observed on a remote whose
 * first `bun run` exited 0 with contract-less output on a cold bun
 * cache), so the probe retries once and never caches the suspect doc.
 */
function hasCapabilityContract(doc: Record<string, unknown>): boolean {
  const contract = doc["contract"];
  return typeof contract === "string" && contract.length > 0;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseJson(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

/* -------------------- plugin error field boundary (issue #257) --------- */

/**
 * Contract errors flatten their extra fields into `error` as siblings of
 * `code`/`message`/`kind` (upstream `fail(message, code, kind, extra)`
 * does `Object.assign(error, extra)`). Only documented non-secret keys
 * may cross the bridge; everything else is dropped.
 */
const ERROR_FIELD_RESERVED = new Set(["code", "message", "kind", "contract", "ok", "type"]);
/** Documented contract extras (projects-v1 "Errors may carry extra fields"). */
const ERROR_FIELD_ALLOWLIST = new Set([
  "project_id",
  "key",
  "root",
  "repos",
  "name",
  "matches",
  "run_id",
  "target",
  "path",
  "reason",
  "layer",
  // Adjacent identifiers other contracts may attach; still non-secret.
  "id",
  "repo",
  "cwd",
  "pane_id",
  "branch",
  "remote",
  // checkpoints-v1 restore contract extras (issue #264): pane ids that
  // share the target worktree, and the mandatory pre-restore checkpoint
  // identifiers carried on mutation-phase failures.
  "panes",
  "pre_restore_checkpoint_id",
  "pre_restore_ref",
  "pre_restore_commit",
]);
const ERROR_FIELD_KEY_RE = /^[A-Za-z0-9_.-]{1,64}$/;
const MAX_ERROR_FIELDS = 24;
const MAX_ERROR_STRING = 2048;
const MAX_ERROR_ARRAY = 64;
const MAX_ERROR_OBJECT_KEYS = 32;
const MAX_ERROR_DEPTH = 4;
/** Per-field serialized ceiling; oversized values are dropped, not sent. */
const MAX_ERROR_VALUE_BYTES = 8 * 1024;
/** Whole-fields ceiling across all forwarded keys. */
const MAX_ERROR_FIELDS_BYTES = 16 * 1024;

/**
 * Bound one JSON-ish value: finite numbers, truncated strings, capped
 * arrays/objects, depth-limited. Returns undefined for anything that is
 * not safely forwardable (functions, bigint, cycles are impossible in a
 * parsed JSON document but tolerated anyway).
 */
function boundErrorValue(value: unknown, depth: number): unknown {
  if (value === null || typeof value === "boolean") return value;
  if (typeof value === "number") return Number.isFinite(value) ? value : undefined;
  if (typeof value === "string") {
    return value.length > MAX_ERROR_STRING ? value.slice(0, MAX_ERROR_STRING) : value;
  }
  if (depth >= MAX_ERROR_DEPTH) return undefined;
  if (Array.isArray(value)) {
    const out: unknown[] = [];
    for (const item of value.slice(0, MAX_ERROR_ARRAY)) {
      const bounded = boundErrorValue(item, depth + 1);
      if (bounded !== undefined) out.push(bounded);
    }
    return out;
  }
  if (isRecord(value)) {
    const out: Record<string, unknown> = {};
    let count = 0;
    for (const [k, v] of Object.entries(value)) {
      if (count >= MAX_ERROR_OBJECT_KEYS) break;
      if (!ERROR_FIELD_KEY_RE.test(k)) continue;
      const bounded = boundErrorValue(v, depth + 1);
      if (bounded === undefined) continue;
      out[k] = bounded;
      count += 1;
    }
    return out;
  }
  return undefined;
}

/**
 * Extract the bounded, allowlisted extras from a parsed contract `error`
 * object. Returns undefined when nothing survives — the common case for
 * older plugin revisions that emit only code/message(/kind).
 */
function pluginErrorFields(error: Record<string, unknown>): Record<string, unknown> | undefined {
  const fields: Record<string, unknown> = {};
  let total = 0;
  let count = 0;
  for (const [key, raw] of Object.entries(error)) {
    if (count >= MAX_ERROR_FIELDS || total >= MAX_ERROR_FIELDS_BYTES) break;
    if (ERROR_FIELD_RESERVED.has(key) || !ERROR_FIELD_ALLOWLIST.has(key)) continue;
    const bounded = boundErrorValue(raw, 0);
    if (bounded === undefined) continue;
    let serialized: string;
    try {
      serialized = JSON.stringify(bounded);
    } catch {
      continue;
    }
    if (serialized === undefined || serialized.length > MAX_ERROR_VALUE_BYTES) continue;
    fields[key] = bounded;
    total += serialized.length;
    count += 1;
  }
  return count > 0 ? fields : undefined;
}

/** Map an exec outcome to either a parsed JSON document or a HerdrError. */
function outcomeToJson(
  outcome: PluginExecOutcome,
  what: string,
): { doc: unknown } | { error: HerdrError } {
  if (outcome.timedOut) {
    return { error: new HerdrError("plugin_timeout", `${what} timed out`) };
  }
  if (outcome.code === null) {
    return {
      error: new HerdrError(
        "plugin_exec_failed",
        `${what} could not run: ${outcome.error ?? outcome.stderr.trim() ?? "unknown"}`,
      ),
    };
  }
  if (outcome.code !== 0) {
    // Contract failure shape: {contract, ok:false, error:{code,message}}
    // on stderr with exit 1 (handled) or 2 (usage). Preserve the plugin's
    // own code so callers can distinguish e.g. `usage` from `error`.
    const doc = parseJson(outcome.stderr.trim());
    if (isRecord(doc) && isRecord(doc["error"])) {
      // Partial-failure convention (checkpoints-v1 `save` /
      // `restore-group` / `gc` / `prune`, hoxay-plugins#75): the plugin
      // prints the FULL per-repo report on stdout, a summary error on
      // stderr and exits 1. Returning a bare HerdrError would silently
      // drop that report, so when stdout also carries a contract
      // document that itself reports `ok:false`, hand the report back
      // as the result document with the stderr error attached under
      // `error` — the client renders per-repo outcomes honestly instead
      // of a generic failure. Hard failures emit no stdout document and
      // still take the error path below.
      const stdoutDoc = parseJson(outcome.stdout);
      if (isRecord(stdoutDoc) && stdoutDoc["ok"] === false) {
        const merged: Record<string, unknown> = { ...stdoutDoc };
        const boundedError = boundErrorValue(doc["error"], 0);
        if (isRecord(boundedError)) merged["error"] = boundedError;
        return { doc: merged };
      }
      const err = doc["error"];
      // Contracts may carry the real classification in `kind` (git-v1:
      // not_a_repo/bare_repo/git_missing/…) with a generic `code`; prefer
      // kind so clients can distinguish repo states (ADR-0011 §4).
      const kind = typeof err["kind"] === "string" ? err["kind"] : undefined;
      const code = kind ?? (typeof err["code"] === "string" ? err["code"] : "plugin_error");
      const message = typeof err["message"] === "string" ? err["message"] : outcome.stderr.trim();
      // Contract extras (repos/key/run_id/…) are flattened into `error`;
      // forward only the bounded, allowlisted subset (issue #257).
      const fields = pluginErrorFields(err);
      return { error: new HerdrError(code, message, fields) };
    }
    // Exit-nonzero with no stderr error document but a contract
    // `ok:false` document on stdout (secrets-v1 `resolve` reports
    // per-binding statuses this way — issue #454): hand the report
    // back as the result document, same convention as the
    // partial-failure merge above, with the exit status attached so
    // clients never mistake it for a success.
    const stdoutReport = parseJson(outcome.stdout);
    if (
      isRecord(stdoutReport) &&
      stdoutReport["ok"] === false &&
      typeof stdoutReport["contract"] === "string" &&
      stdoutReport["contract"].length > 0
    ) {
      const merged: Record<string, unknown> = { ...stdoutReport };
      merged["error"] = {
        code: "plugin_exit",
        kind: `exit_${outcome.code}`,
        message: `${what} exited ${outcome.code} with an ok:false report`,
      };
      return { doc: merged };
    }
    const tail = outcome.stderr.trim() || outcome.stdout.trim();
    return {
      error: new HerdrError(
        "plugin_error",
        `${what} exited ${outcome.code}${tail ? `: ${tail.slice(-400)}` : ""}`,
      ),
    };
  }
  const doc = parseJson(outcome.stdout);
  if (doc === undefined) {
    return {
      error: new HerdrError(
        "plugin_bad_output",
        `${what} did not produce a JSON document on stdout`,
      ),
    };
  }
  return { doc };
}

export interface PluginServiceOptions {
  /**
   * Per-machine bound on concurrently executing plugin processes
   * (issue #538). Defaults to `HERDR_T3_PLUGIN_MAX_CONCURRENT` or 4.
   */
  maxConcurrentExecs?: number;
}

export class PluginService {
  private readonly hostFor: (machine: string) => Promise<PluginHost | null>;
  private readonly discovery = new Map<string, DiscoveryCacheEntry>();
  private readonly capabilities = new Map<string, CapabilityCacheEntry>();
  /** In-flight operations keyed for single-flight coalescing (issue #424). */
  private readonly inflight = new Map<string, Promise<unknown>>();
  /**
   * Cached read-command documents keyed
   * `read␀machine␀plugin_root␀command␀args` (issue #424). Only
   * contract-declared reads (`mutation_commands` present, command not
   * listed) with no stdin payload are stored; failures never are.
   */
  private readonly readCache = new Map<string, ReadCacheEntry>();
  /** Per-machine read-cache generation, bumped by `invalidate` (#424). */
  private readonly readGens = new Map<string, number>();
  /** Per-machine exec slots enforcing the concurrency bound (issue #538). */
  private readonly execSlots = new Map<string, ExecSlot>();
  private readonly maxConcurrentExecs: number;

  constructor(
    hostFor: (machine: string) => Promise<PluginHost | null>,
    options: PluginServiceOptions = {},
  ) {
    this.hostFor = hostFor;
    this.maxConcurrentExecs = options.maxConcurrentExecs ?? pluginMaxConcurrentExecs();
  }

  /**
   * Single-flight per key (issue #424): identical concurrent requests share
   * one in-flight operation instead of each spawning the plugin CLI. The
   * entry is removed on settle, so only truly simultaneous callers dedup —
   * nothing is cached and failures are never shared beyond the flight.
   */
  private coalesce<T>(key: string, run: () => Promise<T>): Promise<T> {
    const existing = this.inflight.get(key);
    if (existing) return existing as Promise<T>;
    const pending = run().finally(() => this.inflight.delete(key));
    this.inflight.set(key, pending);
    return pending;
  }

  /**
   * Take one of the machine's exec slots, or null when `deadline` passes
   * while queued (issue #538). A granted slot is released by calling the
   * returned function; release hands the slot directly to the next
   * waiter, so `active` never exceeds the bound and a queued call's
   * timeout budget transparently covers queue wait + exec.
   */
  private acquireExecSlot(machine: string, deadline: number): Promise<(() => void) | null> {
    let slot = this.execSlots.get(machine);
    if (slot === undefined) {
      slot = { active: 0, waiting: [] };
      this.execSlots.set(machine, slot);
    }
    const current = slot;
    if (current.active < this.maxConcurrentExecs) {
      current.active += 1;
      return Promise.resolve(() => this.releaseExecSlot(machine));
    }
    return new Promise((resolve) => {
      const waiter: ExecSlotWaiter = {
        grant: () => {
          if (timer !== undefined) clearTimeout(timer);
          resolve(() => this.releaseExecSlot(machine));
        },
        cancel: () => resolve(null),
      };
      current.waiting.push(waiter);
      const timer = setTimeout(() => {
        const index = current.waiting.indexOf(waiter);
        if (index >= 0) {
          current.waiting.splice(index, 1);
          metricInc("plugin.exec.queue_timeout");
          waiter.cancel();
        }
      }, Math.max(0, deadline - Date.now()));
      timer.unref?.();
    });
  }

  private releaseExecSlot(machine: string): void {
    const slot = this.execSlots.get(machine);
    if (slot === undefined) return;
    const next = slot.waiting.shift();
    if (next !== undefined) {
      // Hand the slot straight to the next waiter: `active` is unchanged.
      next.grant();
      return;
    }
    slot.active -= 1;
    if (slot.active <= 0) this.execSlots.delete(machine);
  }

  /**
   * Run one plugin exec under the per-machine concurrency bound
   * (issue #538). `timeoutMs` is a *deadline* covering queue wait plus
   * exec: a call that cannot start before its budget expires resolves
   * as `timedOut` without spawning (surfaced as `plugin_timeout`), and
   * a started exec receives only the remaining budget.
   */
  private async execWithSlot(
    machine: string,
    timeoutMs: number,
    run: (timeoutMs: number) => Promise<PluginExecOutcome>,
  ): Promise<PluginExecOutcome> {
    const deadline = Date.now() + timeoutMs;
    const release = await this.acquireExecSlot(machine, deadline);
    if (release === null) {
      return { code: null, stdout: "", stderr: "", timedOut: true };
    }
    try {
      const remaining = deadline - Date.now();
      if (remaining <= 0) {
        return { code: null, stdout: "", stderr: "", timedOut: true };
      }
      return await run(remaining);
    } finally {
      release();
    }
  }

  /** Drop cached discovery/capability for a machine (disconnect/refresh). */
  invalidate(machine: string): void {
    this.discovery.delete(machine);
    for (const key of [...this.capabilities.keys()]) {
      if (key.startsWith(`${machine}\u0000`)) this.capabilities.delete(key);
    }
    for (const key of [...this.readCache.keys()]) {
      if (key.startsWith(`read\u0000${machine}\u0000`)) this.readCache.delete(key);
    }
    // Bump the read generation: operations already in flight keep their
    // old tag, so their late writes stay invisible (#424).
    this.readGens.set(machine, this.readGen(machine) + 1);
    // Stop new callers from joining pre-invalidate in-flight work; the
    // running operation itself is left to settle. Covers every coalesced
    // key family for the machine: `list`, `cap` and `exec` (issue #538 —
    // the `exec`/`cap` prefixes were previously unmatched here).
    for (const key of [...this.inflight.keys()]) {
      if (
        key === `list\u0000${machine}` ||
        key.startsWith(`cap\u0000${machine}\u0000`) ||
        key.startsWith(`exec\u0000${machine}\u0000`)
      ) {
        this.inflight.delete(key);
      }
    }
  }

  /** `herdr plugin list --json` on the target host → installed plugins. */
  async listPlugins(machine: string): Promise<PluginListResult> {
    return this.coalesce(`list\u0000${machine}`, () => this.listPluginsInner(machine));
  }

  private async listPluginsInner(machine: string): Promise<PluginListResult> {
    const cached = this.discovery.get(machine);
    if (cached && Date.now() - cached.at < DISCOVERY_TTL_MS) {
      metricInc("plugin.discovery.hit");
      return cached.result;
    }
    metricInc("plugin.discovery.miss");
    const host = await this.requireHost(machine);
    const outcome = await this.execWithSlot(machine, DEFAULT_TIMEOUT_MS, (timeoutMs) =>
      metricTimed(
        "plugin.exec",
        () =>
          host.exec([...(host.herdrArgv ?? ["herdr"]), "plugin", "list", "--json"], {
            timeoutMs,
            // `herdr plugin list` itself resolves its socket through the same
            // env precedence — scrub or discovery could read a foreign session.
            envRemove: PLUGIN_ENV_SCRUB,
            // The herdr CLI has no `--socket` flag; HERDR_SOCKET_PATH is its
            // explicit socket override and beats `--session`/default. Set it
            // *after* the scrub so it carries the bridge's own socket, not an
            // ambient one (issue #289).
            ...(host.pluginSocket !== undefined
              ? { envSet: { HERDR_SOCKET_PATH: host.pluginSocket } }
              : {}),
          }),
        { what: "plugin_list" },
      ),
    );
    const parsed = outcomeToJson(outcome, "herdr plugin list");
    if ("error" in parsed) {
      // Probe failures are never cached (issue #339): a cold-start ssh
      // hiccup or a runtime that appears a moment later must not poison
      // the TTL window for every subsequent call.
      throw parsed.error;
    }
    const doc = parsed.doc;
    // herdr CLI envelope: {id, result:{plugins:[InstalledPluginInfo]}}
    const pluginsRaw = isRecord(doc) && isRecord(doc["result"]) ? doc["result"]["plugins"] : undefined;
    if (!Array.isArray(pluginsRaw)) {
      throw new HerdrError("plugin_bad_output", "herdr plugin list returned no plugins array");
    }
    const plugins: PluginListEntry[] = [];
    for (const entry of pluginsRaw) {
      if (!isRecord(entry)) continue;
      const { plugin_id: pluginId, name, version, enabled, plugin_root: pluginRoot, description, min_herdr_version: minHerdrVersion, platforms } = entry;
      if (typeof pluginId !== "string" || typeof pluginRoot !== "string") continue;
      const item: PluginListEntry = {
        plugin_id: pluginId,
        name: typeof name === "string" ? name : pluginId,
        version: typeof version === "string" ? version : "",
        enabled: enabled !== false,
        plugin_root: pluginRoot,
      };
      if (typeof description === "string") item.description = description;
      // herdr >= 0.9.x reports these (issue #539); absent on older hosts —
      // forward only well-formed values, never fabricate.
      if (typeof minHerdrVersion === "string" && minHerdrVersion.length > 0) {
        item.min_herdr_version = minHerdrVersion;
      }
      if (
        Array.isArray(platforms) &&
        platforms.every((p): p is string => typeof p === "string") &&
        platforms.length > 0
      ) {
        item.platforms = [...platforms];
      }
      plugins.push(item);
    }
    const result: PluginListResult = { plugins };
    this.discovery.set(machine, { at: Date.now(), result });
    return result;
  }

  /**
   * Run one contract command: discovery → capability → argv exec.
   * The plugin's own JSON document is returned verbatim on success.
   */
  async call(machine: string, request: PluginCallRequest): Promise<PluginCallResult> {
    return this.callInner(machine, request);
  }

  private readGen(machine: string): number {
    return this.readGens.get(machine) ?? 0;
  }

  private async callInner(machine: string, request: PluginCallRequest): Promise<PluginCallResult> {
    // Read-cache generation captured at call start: an `invalidate`
    // mid-call bumps it, so this call's late cache write is tagged
    // stale and never served to post-invalidate callers.
    const readGen = this.readGen(machine);
    const { plugins } = await this.listPlugins(machine);
    const entry = plugins.find((p) => p.plugin_id === request.plugin);
    if (!entry) {
      throw new HerdrError(
        "plugin_not_installed",
        `plugin ${request.plugin} is not installed on this host`,
      );
    }
    if (!entry.enabled) {
      throw new HerdrError("plugin_disabled", `plugin ${request.plugin} is disabled`);
    }
    const capability = await this.capability(machine, entry.plugin_root, entry.version);
    const commands = capability.doc?.["commands"];
    const contract = capability.doc?.["contract"];
    if (typeof contract !== "string" || contract.length === 0) {
      throw new HerdrError(
        "plugin_incompatible",
        `plugin ${request.plugin} capability has no contract field`,
      );
    }
    // `capability` is the meta-command the probe itself just answered —
    // upstream contracts do not have to list it in `commands` (issue #539),
    // so the membership gate must not reject it. Every other command still
    // requires an explicit `commands` entry.
    const commandAllowed =
      request.command === "capability" ||
      (Array.isArray(commands) && commands.includes(request.command));
    if (!commandAllowed) {
      throw new HerdrError(
        "plugin_unsupported_command",
        `plugin ${request.plugin} does not provide command "${request.command}"`,
      );
    }

    const host = await this.requireHost(machine);
    const argv = pluginCliArgv(entry.plugin_root, request.command, request.args ?? [], host);
    const callTimeoutMs = Math.min(Math.max(request.timeoutMs ?? DEFAULT_TIMEOUT_MS, 500), MAX_TIMEOUT_MS);
    const exec = () =>
      this.execWithSlot(machine, callTimeoutMs, (timeoutMs) =>
        metricTimed(
          "plugin.exec",
          () =>
            host.exec(argv, {
              cwd: entry.plugin_root,
              timeoutMs,
              envRemove: PLUGIN_ENV_SCRUB,
              ...(request.stdin !== undefined ? { stdin: request.stdin } : {}),
            }),
          { what: "plugin_call", command: request.command },
        ),
      );
    // Single-flight at the spawn boundary (issue #424). The capability
    // document's `mutation_commands` is the contract's own read/write
    // declaration: a command absent from it is a read and may share an
    // in-flight execution; a declared mutation never coalesces. Plugins that
    // omit the field fail closed — nothing coalesces for them.
    const mutationCommands = capability.doc?.["mutation_commands"];
    const declaredMutation =
      Array.isArray(mutationCommands) && mutationCommands.includes(request.command);
    const contractRead = Array.isArray(mutationCommands) && !declaredMutation;
    // A stdin payload is per-call input, so it never joins a shared
    // execution either.
    const mayCoalesce = request.stdin === undefined && contractRead;
    // Read-command result cache (issue #424): within the TTL an
    // identical contract-read is served without a spawn. Only
    // coalescible reads qualify — declared mutations, stdin payloads
    // and plugins that omit `mutation_commands` always exec, and
    // failures are never stored.
    const readKey = mayCoalesce
      ? `read\u0000${machine}\u0000${entry.plugin_root}\u0000${request.command}\u0000${JSON.stringify(request.args ?? [])}`
      : null;
    if (readKey !== null) {
      const hit = this.readCache.get(readKey);
      if (hit && hit.gen === this.readGen(machine) && Date.now() - hit.at < READ_CACHE_TTL_MS) {
        return hit.doc as PluginCallResult;
      }
    }
    const outcome = mayCoalesce
      ? await this.coalesce(
          `exec\u0000${machine}\u0000${entry.plugin_root}\u0000${request.command}\u0000${JSON.stringify(request.args ?? [])}\u0000${request.stdin ?? ""}\u0000${Math.min(Math.max(request.timeoutMs ?? DEFAULT_TIMEOUT_MS, 500), MAX_TIMEOUT_MS)}`,
          exec,
        )
      : await exec();
    // A completed mutation exec invalidates this plugin's cached reads —
    // post-mutation freshness is contractual, not TTL-bound (#424). Purge
    // on any outcome: a failed mutation may still have applied side
    // effects upstream.
    if (declaredMutation) {
      const prefix = `read\u0000${machine}\u0000${entry.plugin_root}\u0000`;
      for (const key of [...this.readCache.keys()]) {
        if (key.startsWith(prefix)) this.readCache.delete(key);
      }
    }
    const parsed = outcomeToJson(outcome, `${request.plugin} ${request.command}`);
    if ("error" in parsed) throw parsed.error;
    if (!isRecord(parsed.doc)) {
      throw new HerdrError("plugin_bad_output", `${request.plugin} ${request.command} returned a non-object document`);
    }
    if (readKey !== null) {
      this.readCache.set(readKey, { at: Date.now(), gen: readGen, doc: parsed.doc });
    }
    return parsed.doc as PluginCallResult;
  }

  /**
   * `capability` document for one plugin_root, cached per host+root+version
   * (issue #539). Keying by the discovered plugin `version` means an
   * upstream plugin update — which changes `plugin_list`'s version — can
   * never be served a stale capability document inside the TTL window;
   * superseded same-root entries are dropped on write. Concurrent misses
   * for the same host+root+version single-flight (issue #538): a pane
   * fan-out must not spawn one `bun` probe per caller.
   */
  private async capability(
    machine: string,
    pluginRoot: string,
    pluginVersion: string,
  ): Promise<CapabilityCacheEntry> {
    return this.coalesce(`cap\u0000${machine}\u0000${pluginRoot}\u0000${pluginVersion}`, () =>
      this.capabilityInner(machine, pluginRoot, pluginVersion),
    );
  }

  private async capabilityInner(
    machine: string,
    pluginRoot: string,
    pluginVersion: string,
  ): Promise<CapabilityCacheEntry> {
    const key = `${machine}\u0000${pluginRoot}\u0000${pluginVersion}`;
    const cached = this.capabilities.get(key);
    if (cached && Date.now() - cached.at < CAPABILITY_TTL_MS) {
      metricInc("plugin.capability.hit");
      return cached;
    }
    metricInc("plugin.capability.miss");
    const host = await this.requireHost(machine);
    const probe = () =>
      this.execWithSlot(machine, DEFAULT_TIMEOUT_MS, (timeoutMs) =>
        metricTimed(
          "plugin.exec",
          () =>
            host.exec(
              pluginCliArgv(pluginRoot, "capability", [], host),
              {
                cwd: pluginRoot,
                timeoutMs,
                envRemove: PLUGIN_ENV_SCRUB,
              },
            ),
          { what: "capability" },
        ),
      );
    let parsed = outcomeToJson(await probe(), `${pluginRoot} capability`);
    if ("error" in parsed) {
      // Same cold-start rule as discovery (issue #339): a failed probe —
      // e.g. `bun: command not found` before the runtime resolves — is
      // retried on the next call instead of being served from cache.
      throw parsed.error;
    }
    let doc = isRecord(parsed.doc) ? parsed.doc : {};
    if (!hasCapabilityContract(doc)) {
      // Cold-start guard (issue #339): the first `bun run` on a remote
      // can exit 0 with a document that lacks `contract` (observed in
      // the RC section-i leg on a cold bun cache). That transient must
      // neither be cached for the TTL nor fail the call — re-probe once;
      // the warmed runtime answers the real document.
      parsed = outcomeToJson(await probe(), `${pluginRoot} capability`);
      if ("error" in parsed) throw parsed.error;
      doc = isRecord(parsed.doc) ? parsed.doc : {};
    }
    const entry: CapabilityCacheEntry = {
      at: Date.now(),
      doc,
    };
    if (hasCapabilityContract(doc)) {
      // Drop superseded entries for the same host+root (older plugin
      // versions) so version churn cannot grow the cache unboundedly.
      const rootPrefix = `${machine}\u0000${pluginRoot}\u0000`;
      for (const stale of [...this.capabilities.keys()]) {
        if (stale !== key && stale.startsWith(rootPrefix)) this.capabilities.delete(stale);
      }
      this.capabilities.set(key, entry);
    }
    // A contract-less document is returned but never cached: it is
    // either a genuinely incompatible plugin (the caller's gate reports
    // `plugin_incompatible`) or a still-cold remote — either way the
    // next call re-probes instead of replaying a poisoned TTL window.
    return entry;
  }

  private async requireHost(machine: string): Promise<PluginHost> {
    const host = await this.hostFor(machine);
    if (!host) {
      throw new HerdrError("machine_unavailable", `machine ${machine} has no plugin host`);
    }
    return host;
  }
}

/**
 * Session/socket targeting argv for plugin CLIs (issue #289). An explicit
 * `--socket` (the bridge's own resolved socket) beats `--session` and
 * every env/default fallback upstream; `--session` remains the SSH
 * mechanism where only the session name is known.
 */
function pluginTargetArgs(host: PluginHost): string[] {
  if (host.pluginSocket !== undefined) return ["--socket", host.pluginSocket];
  if (host.pluginSession !== undefined) return ["--session", host.pluginSession];
  return [];
}

/**
 * Contract CLI argv (issue #1061): `<plugin_root>/bin/<name>
 * <command> [args] [--socket|--session]` — every published plugin is a
 * native binary under `bin/` named after its plugin directory. Forward
 * slashes are used because `plugin_root` may be a remote path executed
 * through ssh from any client OS.
 *
 * Issue #1082: a plugin install that predates the native-binary layout
 * (ADR-0035/0037 retired the TypeScript tree) still carries only
 * `src/cli.ts`. Without a fallback the capability probe fails for every
 * such install and all plugin surfaces report unavailable — which is
 * exactly the failure #1061 set out to remove. The binary layout is
 * preferred; the legacy layout is used only when the binary is absent.
 *
 * The probe is filesystem-local, so it is only meaningful for a
 * local plugin root. A remote root (reached over ssh) keeps the binary
 * argv, which is what the remote contract specifies; the remote host
 * resolves its own layout. `herdrArgv` is set only on SSH hosts, so it
 * is the signal for "the argv runs on another machine".
 */
function pluginCliArgv(pluginRoot: string, command: string, args: string[], host: PluginHost): string[] {
  const root = pluginRoot.replace(/[\\/]+$/, "");
  const name = root.split(/[\\/]/).pop() || "cli";
  const target = pluginTargetArgs(host);
  const binary = `${root}/bin/${name}`;
  const isRemote = host.herdrArgv !== undefined;
  if (!isRemote && !existsSync(binary) && existsSync(`${root}/src/cli.ts`)) {
    // Legacy install: the contract CLI is still a TypeScript entry point
    // executed with bun. `bun run src/cli.ts <command>` runs from the
    // plugin root (cwd), which is how the pre-#1061 argv worked.
    return ["bun", "run", "src/cli.ts", command, ...args, ...target];
  }
  return [binary, command, ...args, ...target];
}

