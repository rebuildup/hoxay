/*
 * Plugin-backed logical-session store (ADR-0011 boundary; hoxay-plugins
 * program #472 T6 / issue #981).
 *
 * `rebuildup.sessions` on each target host owns the harness/provider/
 * execution-independent logical session ledger through the
 * `herdr-plugins.session/v1` contract (hoxay-plugins
 * docs/contracts/session-v1.md). Reads (`capability`/`list`/`show`)
 * are always consumed; mutations are limited to the local
 * SESSIONS_MUTATION_COMMANDS allowlist (`close`/`fork`), each gated by
 * the plugin's advertised `mutation_commands` and CAS-guarded where
 * the contract requires a revision (hoxay#990).
 *
 * `list` returns compact summary rows (id/status/counts); full
 * bindings/executions/external_refs require a per-session `show`,
 * fetched lazily when a row expands — same shape as usage.ts's
 * index-dependent commands.
 *
 * Navigation: a binding whose `session_namespace` starts with
 * `herdr.agent_session:` carries `session_ref` as
 * `agent:kind:value` (adopt --from herdr composite). When the host
 * snapshot still has an agent/pane with that agent_session triple the
 * surface can jump to it; anything else renders read-only — the
 * logical layer never verifies native liveness.
 *
 * Freshness mirrors usage.ts: refresh on session-snapshot pushes
 * (debounced, rate-limited per machine), when a machine reaches
 * `online`, and as machines come and go. No polling loop.
 */
import { useSyncExternalStore } from "react";

import { pluginCall, pluginList } from "../../../lib/client/api.ts";
import { onMachineStatus, onMachines, onSnapshot } from "../../../lib/client/api.ts";
import { pluginHerdrSkew, type PluginCallResult } from "../../../../shared/protocol.ts";
import type { AgentSessionInfo, SessionSnapshot } from "../../../../shared/protocol.ts";
import { getBridgeState } from "../../bridge/connection.ts";
import { pluginBoundaryReason, pluginErrorCode, pluginErrorDetail } from "../errors.ts";

export const SESSIONS_PLUGIN_ID = "rebuildup.sessions";
export const SESSIONS_CONTRACT_PREFIX = "herdr-plugins.session/";
/** Read commands this surface requires. */
const REQUIRED_COMMANDS = ["capability", "list", "show"] as const;
/** `list` page size; the CLI clamps to 500. */
const LIST_LIMIT = 500;

/**
 * Mutation commands this surface may invoke (hoxay#990 / program #491).
 * The safe human subset is `close` (terminal status, CAS-guarded,
 * confirm dialog) and `fork` (mints a child session; the parent is not
 * mutated). `create`/`adopt`/`bind`/`observe`/`transfer` stay agent/CLI
 * side: the GUI has no honest runtime/surface context to record an
 * execution or native binding, and adoption flows belong to the Agent
 * Router. Every mutation still requires the plugin's advertised
 * `mutation_commands` ∩ `commands` — `sessionsSupportsMutation` fails
 * closed on older plugin builds.
 */
export const SESSIONS_MUTATION_COMMANDS = ["close", "fork"] as const;
export type SessionsMutationCommand = (typeof SESSIONS_MUTATION_COMMANDS)[number];

/** Boundary-level unavailability (ADR-0011 §10). */
export type SessionsUnavailableReason =
  | "not_installed"
  | "disabled"
  | "incompatible"
  | "unreachable"
  | "error";

export type SessionsMachineStatus =
  | { kind: "loading" }
  | { kind: "ready"; contract: string; version: string }
  | { kind: "unavailable"; reason: SessionsUnavailableReason; detail?: string };

export interface SessionsMachineState {
  status: SessionsMachineStatus;
  /** Latest `list` summary rows; empty until the first successful fetch. */
  sessions: SessionSummary[];
  /** Contract `total` (pre-pagination count); null until first fetch. */
  total: number | null;
  /** Classified failure of the last list fetch; ready state stays usable. */
  listError: SessionsErrorInfo | null;
  /** Last successful `capability` probe; null until one succeeds. */
  capability: SessionsCapability | null;
}

/* ------------------------------ model -------------------------------- */

/** Compact `list` row (contract §list summary shape). */
export interface SessionSummary {
  id: string;
  status: string;
  revision: number;
  origin: string;
  parent: string | null;
  createdAt: string;
  updatedAt: string;
  bindings: number;
  executions: number;
  lastRuntime: string | null;
}

/** Full record fields `show` adds over the summary. */
export interface SessionObjective {
  refs: string[];
  note: string | null;
}

export interface SessionParent {
  sessionId: string;
  relationship: string;
}

export interface SessionNativeBinding {
  bindingId: string;
  kind: string;
  sessionNamespace: string;
  sessionRef: string;
  runRef: string | null;
  cwd: string | null;
  firstSeenAt: string;
  lastSeenAt: string;
  status: string;
  source: string;
}

export interface SessionExternalRef {
  kind: string;
  value: string;
}

export interface SessionExecutionSurface {
  kind: string;
  refs: Record<string, string>;
}

export interface SessionGenerationRef {
  agentSession: string | null;
  seq: number | null;
}

export interface SessionExecution {
  seq: number;
  observedAt: string;
  runtime: string;
  host: string | null;
  surface: SessionExecutionSurface;
  route: string | null;
  cwd: string | null;
  generation: SessionGenerationRef | null;
  external: SessionExternalRef[];
  intent: string | null;
  note: string | null;
}

/** `show` document payload (`doc.session`). */
export interface SessionDetail {
  id: string;
  status: string;
  revision: number;
  origin: string;
  objective: SessionObjective;
  parent: SessionParent | null;
  bindings: SessionNativeBinding[];
  executions: SessionExecution[];
  externalRefs: SessionExternalRef[];
  createdAt: string;
  updatedAt: string;
}

/** Per-session `show` fetch state (lazy, keyed machine+id). */
export type SessionDetailState =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "ready"; session: SessionDetail }
  | { kind: "error"; summary: string; detail: string | null };

export interface SessionsCapability {
  contractOk: boolean;
  contract: string;
  version: string;
  commands: Set<string>;
  mutationCommands: Set<string>;
}

/* --------------------------- doc parsers ------------------------------ */

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function str(value: unknown): string | null {
  return typeof value === "string" ? value : null;
}

function num(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function recordMap(value: unknown): Record<string, string> {
  if (!isRecord(value)) return {};
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(value)) {
    if (typeof v === "string") out[k] = v;
  }
  return out;
}

function stringList(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === "string") : [];
}

/** Contract guard shared by every document parser: foreign contracts reject. */
function contractAllowed(doc: Record<string, unknown>): boolean {
  const contract = doc["contract"];
  return (
    contract === undefined ||
    (typeof contract === "string" && contract.startsWith(SESSIONS_CONTRACT_PREFIX))
  );
}

/** `capability` document; contractOk=false on a foreign contract. */
export function sessionsCapabilityFromDoc(doc: PluginCallResult): SessionsCapability {
  const contract = doc["contract"];
  const commandsRaw = doc["commands"];
  const commands = new Set<string>();
  if (Array.isArray(commandsRaw)) {
    for (const c of commandsRaw) {
      if (typeof c === "string") commands.add(c);
    }
  }
  const mutationRaw = doc["mutation_commands"];
  const mutationCommands = new Set<string>();
  if (Array.isArray(mutationRaw)) {
    for (const c of mutationRaw) {
      if (typeof c === "string") mutationCommands.add(c);
    }
  }
  const contractOk =
    typeof contract === "string" && contract.startsWith(SESSIONS_CONTRACT_PREFIX);
  return {
    contractOk,
    contract: typeof contract === "string" ? contract : "",
    version: typeof doc["version"] === "string" ? doc["version"] : "",
    commands,
    mutationCommands,
  };
}

function summaryFromDoc(raw: unknown): SessionSummary | null {
  if (!isRecord(raw)) return null;
  const id = str(raw["id"]);
  const status = str(raw["status"]);
  if (id === null || id === "" || status === null) return null;
  const parent = raw["parent"];
  return {
    id,
    status,
    revision: num(raw["revision"]) ?? 0,
    origin: str(raw["origin"]) ?? "",
    parent: typeof parent === "string" && parent !== "" ? parent : null,
    createdAt: str(raw["created_at"]) ?? "",
    updatedAt: str(raw["updated_at"]) ?? "",
    bindings: num(raw["bindings"]) ?? 0,
    executions: num(raw["executions"]) ?? 0,
    lastRuntime: str(raw["last_runtime"]),
  };
}

/** `list` document → summary rows + total; null on foreign contract. */
export function sessionsListFromDoc(
  doc: PluginCallResult,
): { sessions: SessionSummary[]; total: number | null } | null {
  if (!contractAllowed(doc)) return null;
  const sessions: SessionSummary[] = [];
  if (Array.isArray(doc["sessions"])) {
    for (const raw of doc["sessions"]) {
      const row = summaryFromDoc(raw);
      if (row !== null) sessions.push(row);
    }
  }
  return { sessions, total: num(doc["total"]) };
}

function externalRefFromDoc(raw: unknown): SessionExternalRef | null {
  if (!isRecord(raw)) return null;
  const kind = str(raw["kind"]);
  const value = str(raw["value"]);
  if (kind === null || value === null) return null;
  return { kind, value };
}

function bindingFromDoc(raw: unknown): SessionNativeBinding | null {
  if (!isRecord(raw)) return null;
  const bindingId = str(raw["binding_id"]);
  const kind = str(raw["kind"]);
  const ns = str(raw["session_namespace"]);
  const ref = str(raw["session_ref"]);
  if (
    bindingId === null ||
    kind === null ||
    ns === null ||
    ref === null ||
    bindingId === "" ||
    ns === "" ||
    ref === ""
  ) {
    return null;
  }
  return {
    bindingId,
    kind,
    sessionNamespace: ns,
    sessionRef: ref,
    runRef: str(raw["run_ref"]),
    cwd: str(raw["cwd"]),
    firstSeenAt: str(raw["first_seen_at"]) ?? "",
    lastSeenAt: str(raw["last_seen_at"]) ?? "",
    status: str(raw["status"]) ?? "",
    source: str(raw["source"]) ?? "",
  };
}

function executionFromDoc(raw: unknown): SessionExecution | null {
  if (!isRecord(raw)) return null;
  const seq = num(raw["seq"]);
  const runtime = str(raw["runtime"]);
  const observedAt = str(raw["observed_at"]);
  if (seq === null || runtime === null || observedAt === null) return null;
  const surfaceRaw = isRecord(raw["surface"]) ? raw["surface"] : {};
  const surfaceKind = str(surfaceRaw["kind"]);
  if (surfaceKind === null) return null;
  const generationRaw = isRecord(raw["generation"]) ? raw["generation"] : null;
  const external: SessionExternalRef[] = [];
  if (Array.isArray(raw["external"])) {
    for (const entry of raw["external"]) {
      const ref = externalRefFromDoc(entry);
      if (ref !== null) external.push(ref);
    }
  }
  return {
    seq,
    observedAt,
    runtime,
    host: str(raw["host"]),
    surface: { kind: surfaceKind, refs: recordMap(surfaceRaw["refs"]) },
    route: str(raw["route"]),
    cwd: str(raw["cwd"]),
    generation:
      generationRaw === null
        ? null
        : {
            agentSession: str(generationRaw["agent_session"]),
            seq: num(generationRaw["seq"]),
          },
    external,
    intent: str(raw["intent"]),
    note: str(raw["note"]),
  };
}

function detailFromDoc(raw: unknown): SessionDetail | null {
  if (!isRecord(raw)) return null;
  const id = str(raw["id"]);
  const status = str(raw["status"]);
  if (id === null || id === "" || status === null) return null;
  const objectiveRaw = isRecord(raw["objective"]) ? raw["objective"] : {};
  const parentRaw = isRecord(raw["parent"]) ? raw["parent"] : null;
  const bindings: SessionNativeBinding[] = [];
  if (Array.isArray(raw["bindings"])) {
    for (const entry of raw["bindings"]) {
      const binding = bindingFromDoc(entry);
      if (binding !== null) bindings.push(binding);
    }
  }
  const executions: SessionExecution[] = [];
  if (Array.isArray(raw["executions"])) {
    for (const entry of raw["executions"]) {
      const execution = executionFromDoc(entry);
      if (execution !== null) executions.push(execution);
    }
  }
  const externalRefs: SessionExternalRef[] = [];
  if (Array.isArray(raw["external_refs"])) {
    for (const entry of raw["external_refs"]) {
      const ref = externalRefFromDoc(entry);
      if (ref !== null) externalRefs.push(ref);
    }
  }
  return {
    id,
    status,
    revision: num(raw["revision"]) ?? 0,
    origin: str(raw["origin"]) ?? "",
    objective: {
      refs: stringList(objectiveRaw["refs"]),
      note: str(objectiveRaw["note"]),
    },
    parent:
      parentRaw === null
        ? null
        : {
            sessionId: str(parentRaw["session_id"]) ?? "",
            relationship: str(parentRaw["relationship"]) ?? "",
          },
    bindings,
    executions,
    externalRefs,
    createdAt: str(raw["created_at"]) ?? "",
    updatedAt: str(raw["updated_at"]) ?? "",
  };
}

/** `show` document → full session record; null on foreign contract/malformed. */
export function sessionDetailFromDoc(doc: PluginCallResult): SessionDetail | null {
  if (!contractAllowed(doc)) return null;
  return detailFromDoc(doc["session"]);
}

/* ------------------------------ errors -------------------------------- */

export interface SessionsErrorInfo {
  /** One-line reason with the plugin's recovery hint when present. */
  summary: string;
  /** Raw plugin/bridge detail; render as secondary text, never merged. */
  detail: string | null;
}

const ERROR_SUMMARY_LABELS: Record<SessionsUnavailableReason, string> = {
  not_installed: "plugin not installed",
  disabled: "plugin disabled",
  incompatible: "contract incompatible",
  unreachable: "host unreachable",
  error: "request failed",
};

/**
 * Classify a plugin_call failure into the shared boundary taxonomy.
 * sessions-v1 `kind` values (usage/state/contract errors) stay "error"
 * with the plugin's own wording — nothing is fabricated.
 */
export function classifySessionsError(error: unknown): {
  reason: SessionsUnavailableReason;
  detail: string;
} {
  const detail = pluginErrorDetail(error);
  const boundary = pluginBoundaryReason(pluginErrorCode(error));
  return boundary === null ? { reason: "error", detail } : { reason: boundary, detail };
}

/** Section-facing error text: short label + verbatim detail. */
export function describeSessionsError(error: unknown): SessionsErrorInfo {
  const classified = classifySessionsError(error);
  return {
    summary: ERROR_SUMMARY_LABELS[classified.reason],
    detail: classified.detail === "" ? null : classified.detail,
  };
}

/* ------------------------------ gating -------------------------------- */

/** True when the host advertises a top-level `command`; null cap = probing. */
export function sessionsSupports(
  cap: SessionsCapability | null | undefined,
  command: string,
): boolean | null {
  if (cap === undefined) return null;
  if (cap === null) return false;
  return cap.commands.has(command);
}

/**
 * Mutation gating. The local SESSIONS_MUTATION_COMMANDS allowlist is
 * empty, so this can never return true — kept in the same shape as the
 * other plugin stores so a future mutation surface fails closed until
 * the allowlist is extended deliberately.
 */
export function sessionsSupportsMutation(
  cap: SessionsCapability | null | undefined,
  command: string,
): boolean | null {
  if (cap === undefined) return null;
  if (cap === null) return false;
  if (!(SESSIONS_MUTATION_COMMANDS as readonly string[]).includes(command)) {
    return false;
  }
  return cap.mutationCommands.has(command) && cap.commands.has(command);
}

/* ------------------------- navigation helpers ------------------------ */

const HERDR_AGENT_SESSION_PREFIX = "herdr.agent_session:";

/**
 * Parse a `herdr.agent_session:` binding into the AgentSessionInfo
 * triple. `session_ref` is the adopt-time composite `agent:kind:value`;
 * `value` may itself contain colons (paths, composite ids), so only the
 * first two separators split. Returns null for non-herdr namespaces or
 * malformed refs — the caller renders those read-only.
 */
export function herdrAgentSessionFromBinding(
  binding: Pick<SessionNativeBinding, "sessionNamespace" | "sessionRef">,
): AgentSessionInfo | null {
  if (!binding.sessionNamespace.startsWith(HERDR_AGENT_SESSION_PREFIX)) return null;
  const ref = binding.sessionRef;
  const first = ref.indexOf(":");
  if (first <= 0) return null;
  const second = ref.indexOf(":", first + 1);
  if (second <= first + 1 || second === ref.length - 1) return null;
  const agent = ref.slice(0, first);
  const kind = ref.slice(first + 1, second);
  const value = ref.slice(second + 1);
  return { agent, kind, source: "agent_session", value };
}

function sameAgentSession(a: AgentSessionInfo | null | undefined, b: AgentSessionInfo): boolean {
  return (
    a != null && a.agent === b.agent && a.kind === b.kind && a.value === b.value
  );
}

export interface SessionBindingTarget {
  machine: string;
  workspaceId: string;
  tabId: string | null;
  paneId: string;
  agentSession: AgentSessionInfo;
}

/**
 * Resolve a herdr.agent_session binding to a live snapshot target.
 * Matches agents first (AgentInfo carries workspace/tab/pane), then
 * panes as fallback. Returns null when the native session is gone or
 * never was on this host — never fabricates a target.
 */
export function resolveSessionBindingTarget(
  machine: string,
  binding: Pick<SessionNativeBinding, "sessionNamespace" | "sessionRef">,
  snapshot: SessionSnapshot | null | undefined,
): SessionBindingTarget | null {
  const agentSession = herdrAgentSessionFromBinding(binding);
  if (agentSession === null || snapshot == null) return null;
  for (const agent of snapshot.agents) {
    if (sameAgentSession(agent.agent_session, agentSession)) {
      return {
        machine,
        workspaceId: agent.workspace_id,
        tabId: agent.tab_id,
        paneId: agent.pane_id,
        agentSession,
      };
    }
  }
  for (const pane of snapshot.panes) {
    if (sameAgentSession(pane.agent_session, agentSession)) {
      return {
        machine,
        workspaceId: pane.workspace_id,
        tabId: pane.tab_id,
        paneId: pane.pane_id,
        agentSession,
      };
    }
  }
  return null;
}

/* ------------------------------ argv builders (pure) ----------------- */

/** `list --limit N [--status S]`. */
export function sessionsListArgs(
  options: { status?: string | undefined; limit?: number | undefined } = {},
): string[] {
  const args = ["list", "--limit", String(options.limit ?? LIST_LIMIT)];
  if (options.status !== undefined && options.status !== "") {
    args.push("--status", options.status);
  }
  return args;
}

/** `show <session-id>`. */
export function sessionShowArgs(sessionId: string): string[] {
  return ["show", sessionId];
}

/** `close <session-id> --expected-revision N [--note TEXT]` — CAS-guarded. */
export function sessionsCloseArgs(
  sessionId: string,
  options: { expectedRevision: number; note?: string | undefined },
): string[] {
  const args = ["close", sessionId, "--expected-revision", String(options.expectedRevision)];
  if (options.note !== undefined && options.note !== "") {
    args.push("--note", options.note);
  }
  return args;
}

/** `fork <parent-id> [--relationship R] [--note TEXT]` — mints a child. */
export function sessionsForkArgs(
  parentId: string,
  options: { relationship?: string | undefined; note?: string | undefined } = {},
): string[] {
  const args = ["fork", parentId];
  if (options.relationship !== undefined && options.relationship !== "") {
    args.push("--relationship", options.relationship);
  }
  if (options.note !== undefined && options.note !== "") {
    args.push("--note", options.note);
  }
  return args;
}

/* ------------------------------ store --------------------------------- */

const EMPTY: SessionsMachineState = {
  status: { kind: "loading" },
  sessions: [],
  total: null,
  listError: null,
  capability: null,
};

const states = new Map<string, SessionsMachineState>();
const inflight = new Map<string, Promise<void>>();
const listeners = new Set<() => void>();
let started = false;
let snapshotTimer: ReturnType<typeof setTimeout> | null = null;
/**
 * Snapshot pushes are a polling heartbeat, not a per-event signal:
 * session-ledger data moves on adopt/observe timescales while every
 * refresh spawns `bun run src/cli.ts` on the host. Cap snapshot-triggered
 * refreshes per machine (same #422 amplification guard as usage.ts).
 */
const SNAPSHOT_REFRESH_MIN_MS = 15_000;
const lastRefreshAt = new Map<string, number>();
let statesVersion = 0;
let statesSnapshot: ReadonlyMap<string, SessionsMachineState> = new Map();

/* ---- lazy `show` detail cache, keyed `${machine}\n${id}` ---- */

const DETAIL_IDLE: SessionDetailState = { kind: "idle" };
const details = new Map<string, SessionDetailState>();
const detailInflight = new Map<string, Promise<void>>();
function detailKey(machine: string, sessionId: string): string {
  return `${machine}\n${sessionId}`;
}

function emitDetails() {
  for (const listener of listeners) listener();
}

function setDetail(key: string, next: SessionDetailState) {
  details.set(key, next);
  emitDetails();
}

function emit() {
  statesVersion += 1;
  statesSnapshot = new Map(states);
  for (const listener of listeners) listener();
}

function setState(machine: string, next: SessionsMachineState) {
  states.set(machine, next);
  emit();
}

export function getSessionsState(machine: string): SessionsMachineState {
  return states.get(machine) ?? EMPTY;
}

export function useSessionsState(machine: string): SessionsMachineState {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => getSessionsState(machine),
    () => getSessionsState(machine),
  );
}

/** Per-machine sessions status snapshot (stable identity per emit). */
export function useSessionsStates(): ReadonlyMap<string, SessionsMachineState> {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => statesSnapshot,
    () => statesSnapshot,
  );
}

export function getSessionDetail(machine: string, sessionId: string): SessionDetailState {
  return details.get(detailKey(machine, sessionId)) ?? DETAIL_IDLE;
}

export function useSessionDetail(machine: string, sessionId: string): SessionDetailState {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => getSessionDetail(machine, sessionId),
    () => getSessionDetail(machine, sessionId),
  );
}

function capabilityOk(doc: PluginCallResult): SessionsCapability | null {
  const cap = sessionsCapabilityFromDoc(doc);
  if (!cap.contractOk) return null;
  for (const required of REQUIRED_COMMANDS) {
    if (!cap.commands.has(required)) return null;
  }
  return cap;
}

/**
 * Refresh one machine's session projection: plugin discovery → enabled
 * check → capability probe → `list`. A list failure keeps the machine
 * `ready` with `listError` set and the previous rows — a transient
 * outage must not un-render the surface (same honesty rule as usage).
 */
export async function refreshSessions(machine: string): Promise<void> {
  const running = inflight.get(machine);
  if (running) return running;
  lastRefreshAt.set(machine, Date.now());
  const previous = states.get(machine);
  if (previous?.status.kind !== "ready") {
    setState(machine, { status: { kind: "loading" }, sessions: [], total: null, listError: null, capability: null });
  }
  const promise = (async () => {
    try {
      const { plugins } = await pluginList(machine);
      const entry = plugins.find((p) => p.plugin_id === SESSIONS_PLUGIN_ID);
      if (!entry) {
        setState(machine, {
          status: { kind: "unavailable", reason: "not_installed" },
          sessions: [],
          total: null,
          listError: null,
          capability: null,
        });
        return;
      }
      if (!entry.enabled) {
        setState(machine, {
          status: { kind: "unavailable", reason: "disabled", detail: entry.plugin_id },
          sessions: [],
          total: null,
          listError: null,
          capability: null,
        });
        return;
      }
      // ADR-0011 §10: a plugin whose min_herdr_version exceeds the host's
      // reported herdr version is `incompatible`, same as a contract miss.
      const skew = pluginHerdrSkew(entry, getBridgeState().machines[machine]?.version);
      if (skew !== null) {
        setState(machine, {
          status: { kind: "unavailable", reason: "incompatible", detail: skew },
          sessions: [],
          total: null,
          listError: null,
          capability: null,
        });
        return;
      }
      const capability = await pluginCall(machine, {
        plugin: SESSIONS_PLUGIN_ID,
        command: "capability",
      });
      const cap = capabilityOk(capability);
      if (cap === null) {
        const contractDetail =
          typeof capability["contract"] === "string"
            ? capability["contract"]
            : undefined;
        setState(machine, {
          status: {
            kind: "unavailable",
            reason: "incompatible",
            ...(contractDetail !== undefined ? { detail: contractDetail } : {}),
          },
          sessions: [],
          total: null,
          listError: null,
          capability: null,
        });
        return;
      }
      const keepSessions = previous?.status.kind === "ready" ? previous.sessions : [];
      setState(machine, {
        status: { kind: "ready", contract: cap.contract, version: cap.version },
        sessions: keepSessions,
        total: previous?.status.kind === "ready" ? previous.total : null,
        listError: null,
        capability: cap,
      });
      try {
        const listDoc = await pluginCall(machine, {
          plugin: SESSIONS_PLUGIN_ID,
          command: "list",
          args: sessionsListArgs(),
        });
        const parsed = sessionsListFromDoc(listDoc);
        if (parsed === null) {
          const current = states.get(machine);
          setState(machine, {
            status: current?.status ?? {
              kind: "ready",
              contract: cap.contract,
              version: cap.version,
            },
            sessions: keepSessions,
            total: current?.total ?? null,
            listError: { summary: "request failed", detail: "malformed list document" },
            capability: cap,
          });
          return;
        }
        const current = states.get(machine);
        setState(machine, {
          status:
            current?.status ?? { kind: "ready", contract: cap.contract, version: cap.version },
          sessions: parsed.sessions,
          total: parsed.total,
          listError: null,
          capability: cap,
        });
      } catch (listError) {
        const current = states.get(machine);
        setState(machine, {
          status:
            current?.status ?? { kind: "ready", contract: cap.contract, version: cap.version },
          sessions: current?.sessions ?? keepSessions,
          total: current?.total ?? null,
          listError: describeSessionsError(listError),
          capability: cap,
        });
      }
    } catch (error) {
      const { reason, detail } = classifySessionsError(error);
      setState(machine, {
        status: { kind: "unavailable", reason, detail },
        sessions: [],
        total: null,
        listError: null,
        capability: null,
      });
    }
  })().finally(() => {
    inflight.delete(machine);
  });
  inflight.set(machine, promise);
  return promise;
}

/**
 * Lazily fetch one session's `show` document. Idempotent per
 * machine+id; a failure stores a classified error state the surface
 * renders verbatim. Call only for expanded rows — `show` is the
 * heavier read.
 */
export async function fetchSessionDetail(machine: string, sessionId: string): Promise<void> {
  const key = detailKey(machine, sessionId);
  const running = detailInflight.get(key);
  if (running) return running;
  const current = details.get(key);
  if (current?.kind !== "ready" && current?.kind !== "error") {
    setDetail(key, { kind: "loading" });
  }
  const promise = (async () => {
    try {
      const doc = await pluginCall(machine, {
        plugin: SESSIONS_PLUGIN_ID,
        command: "show",
        args: sessionShowArgs(sessionId),
        timeout_ms: 15_000,
      });
      const session = sessionDetailFromDoc(doc);
      if (session === null) {
        setDetail(key, {
          kind: "error",
          summary: "request failed",
          detail: "malformed show document",
        });
        return;
      }
      setDetail(key, { kind: "ready", session });
    } catch (error) {
      const info = describeSessionsError(error);
      setDetail(key, { kind: "error", summary: info.summary, detail: info.detail });
    }
  })().finally(() => {
    detailInflight.delete(key);
  });
  detailInflight.set(key, promise);
  return promise;
}

/* ---------------------------- mutations ------------------------------- */

function sessionsBadOutput(command: string): Error {
  const error = new Error(`sessions plugin returned an unrecognized ${command} document`);
  (error as { code?: string }).code = "plugin_bad_output";
  return error;
}

/**
 * Run one allowlisted mutation command. Fails closed unless the local
 * allowlist AND the plugin's advertised `mutation_commands` ∩ `commands`
 * all agree — an older plugin build or a boundary failure throws before
 * any argv leaves the process. Plugin contract errors (stale_revision,
 * session_closed, binding_conflict, …) propagate verbatim as rejections.
 */
export async function runSessionsCommand(
  machine: string,
  command: SessionsMutationCommand,
  args: string[] = [],
): Promise<PluginCallResult> {
  if (sessionsSupportsMutation(getSessionsState(machine).capability, command) !== true) {
    throw new Error(`sessions mutation '${command}' is not supported on this host`);
  }
  const doc = await pluginCall(machine, {
    plugin: SESSIONS_PLUGIN_ID,
    command,
    args,
    timeout_ms: 15_000,
  });
  if (!contractAllowed(doc)) throw sessionsBadOutput(command);
  return doc;
}

/** Drop a cached `show` detail so the next expand refetches fresh state. */
export function invalidateSessionDetail(machine: string, sessionId: string): void {
  details.delete(detailKey(machine, sessionId));
  emitDetails();
}

/**
 * `close` a logical session (terminal status). CAS-guarded by the
 * caller-supplied revision; a `stale_revision` rejection means the
 * record moved — the caller reloads and retries, never force-writes.
 * On success the detail cache is dropped and the list refreshed.
 */
export async function closeSession(
  machine: string,
  sessionId: string,
  options: { expectedRevision: number; note?: string | undefined },
): Promise<void> {
  await runSessionsCommand(machine, "close", sessionsCloseArgs(sessionId, options));
  invalidateSessionDetail(machine, sessionId);
  await refreshSessions(machine);
}

/**
 * `fork` a child session off a parent. The parent record is not
 * mutated; the list refresh surfaces the new child. No CAS — fork is a
 * create-class operation on a NEW session id.
 */
export async function forkSession(
  machine: string,
  parentId: string,
  options: { relationship?: string | undefined; note?: string | undefined } = {},
): Promise<void> {
  await runSessionsCommand(machine, "fork", sessionsForkArgs(parentId, options));
  await refreshSessions(machine);
}

/* ------------------------- lifecycle wiring -------------------------- */

function scheduleRefresh() {
  if (snapshotTimer) return;
  snapshotTimer = setTimeout(() => {
    snapshotTimer = null;
    // No mounted consumer → no reason to spawn plugin CLIs; and each
    // machine refreshes at most once per SNAPSHOT_REFRESH_MIN_MS.
    if (listeners.size === 0) return;
    const now = Date.now();
    for (const id of states.keys()) {
      if (now - (lastRefreshAt.get(id) ?? 0) < SNAPSHOT_REFRESH_MIN_MS) continue;
      void refreshSessions(id);
    }
  }, 800);
}

/** Subscribe to bridge traffic once; call from the app root. */
export function initSessions(): void {
  if (started) return;
  started = true;
  onSnapshot(() => scheduleRefresh());
  onMachineStatus((machine) => {
    if (machine.status === "online") void refreshSessions(machine.id);
    else if (machine.status === "offline" || machine.status === "disabled") {
      states.delete(machine.id);
      lastRefreshAt.delete(machine.id);
      // Drop detail entries for the departed machine.
      const prefix = `${machine.id}\n`;
      for (const key of [...details.keys()]) {
        if (key.startsWith(prefix)) details.delete(key);
      }
      emit();
      emitDetails();
    }
  });
  onMachines((list) => {
    const known = new Set(list.map((m) => m.id));
    for (const id of [...states.keys()]) {
      if (!known.has(id)) {
        states.delete(id);
        lastRefreshAt.delete(id);
        emit();
      }
    }
    for (const m of list) {
      if (!states.has(m.id)) void refreshSessions(m.id);
    }
  });
}
