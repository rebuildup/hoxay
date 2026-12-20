/*
 * Fail-closed pair verdict for the #1015 L1b shell matrix (#1015
 * 2026-12-09 review): a pixel pair only counts as acceptance evidence
 * when both legs provably reached the same expected terminal surface
 * state. Anything else — missing root, wrong/absent surface, loading
 * or unobserved state, settle timeout, status or reason mismatch —
 * is INVALID and excluded from the acceptance tally.
 *
 * Inputs are the per-leg state records written by the capture legs:
 *   cpui:    cpui-surface-state.jsonl rows {surface, machine, kind,
 *            reason, contract?, version?, observations} + the wait
 *            outcome (settled | timeout)
 *   electron: electron-state.json {settled, surface, status, reason}
 *
 * `expected` declares the scenario contract: surface-gated scenarios
 * name the surface both legs must reach; static scenarios expect no
 * surface and are accepted as `static` without surface comparison.
 *
 * CLI: bun scripts/matrix/pair-verdict.ts <scenarioDir> <scenario>
 *        <session> <workspaceId> <paneA> <paneB> [specSetJson]
 * Env: GIT_SHA, PAIR_WAIT_SURFACE=1, PAIR_EXPECT_SURFACE=<id>
 * Writes <scenarioDir>/pair.json and prints the verdict line.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export type LegStatus =
  | "content"
  | "error"
  | "loading"
  | "unobserved"
  | "absent"
  | "unknown";

export interface CpuiStateRecord {
  surface?: string | null;
  machine?: string | null;
  kind?: string;
  reason?: unknown;
  contract?: unknown;
  version?: unknown;
  observations?: number;
}

export interface LegState {
  surface: string | null;
  status: LegStatus;
  reason: unknown;
  states?: CpuiStateRecord[];
  settled?: boolean;
}

export interface PairInput {
  surfaceGated: boolean;
  expectedSurface: string | null;
  cpui: LegState;
  electron: LegState;
}

export type Verdict =
  | "static"
  | "valid-content"
  | "valid-error"
  | "invalid-loading"
  | "invalid-unobserved"
  | "invalid-mismatch"
  | "invalid-unknown";

const LOADING = new Set(["loading"]);
const UNOBSERVED = new Set(["unobserved", "absent"]);

/**
 * Classify one capture pair. Order matters: unobserved/absent legs are
 * reported before loading so a missing root is never mislabeled a
 * transient, and expected-surface enforcement runs before status
 * comparison so a wrong surface can never pass as a match.
 */
export function classifyPair(input: PairInput): Verdict {
  const { surfaceGated, expectedSurface, cpui, electron } = input;
  if (!surfaceGated) return "static";

  const cpuiStatus = cpui.status;
  const elecStatus = electron.status;

  if (UNOBSERVED.has(cpuiStatus) || UNOBSERVED.has(elecStatus)) {
    return "invalid-unobserved";
  }
  if (LOADING.has(cpuiStatus) || LOADING.has(elecStatus)) {
    return "invalid-loading";
  }
  if (cpuiStatus === "unknown" || elecStatus === "unknown") {
    return "invalid-unknown";
  }

  // Expected-surface contract: the gated surface must have been
  // observed on the CPUI leg and must be the active surface on the
  // Electron leg. A surface that never reached a terminal state, or
  // an active tab pointing elsewhere, is not a same-state pair.
  if (expectedSurface) {
    const cpuiSawExpected = (cpui.states ?? []).some(
      (s) => s.surface === expectedSurface && s.kind !== "loading",
    );
    if (!cpuiSawExpected) return "invalid-unobserved";
    if (electron.surface !== expectedSurface) return "invalid-mismatch";
    if (cpui.surface !== expectedSurface) return "invalid-mismatch";
  } else if (cpui.surface !== electron.surface) {
    return "invalid-mismatch";
  }

  if (cpuiStatus !== elecStatus) return "invalid-mismatch";
  if (cpuiStatus === "error" && cpui.reason !== electron.reason) {
    return "invalid-mismatch";
  }
  if (cpuiStatus === "error") return "valid-error";
  if (cpuiStatus === "content") return "valid-content";
  return "invalid-unknown";
}

/* ------------------------------ CLI ------------------------------ */

function readJsonl(path: string): CpuiStateRecord[] {
  if (!existsSync(path)) return [];
  const out: CpuiStateRecord[] = [];
  for (const line of readFileSync(path, "utf8").split("\n")) {
    const t = line.trim();
    if (!t) continue;
    try {
      out.push(JSON.parse(t) as CpuiStateRecord);
    } catch {
      /* skip malformed line */
    }
  }
  return out;
}

function readJson(path: string): Record<string, unknown> | null {
  if (!existsSync(path)) return null;
  try {
    return JSON.parse(readFileSync(path, "utf8")) as Record<string, unknown>;
  } catch {
    return null;
  }
}

function summarizeCpui(states: CpuiStateRecord[], wait: string): LegState {
  // Per-surface last terminal record — props build for every mounted
  // surface, so the raw tail may be a non-active surface.
  const lastBySurface = new Map<string, CpuiStateRecord>();
  for (const s of states) {
    if (s.surface) lastBySurface.set(s.surface, s);
  }
  const expected = process.env.PAIR_EXPECT_SURFACE || null;
  const pick = expected ? lastBySurface.get(expected) : undefined;
  const last = pick ?? [...lastBySurface.values()].at(-1);
  if (wait === "timeout") {
    return {
      surface: last?.surface ?? null,
      status: "loading",
      reason: null,
      states,
    };
  }
  if (!last) {
    return { surface: null, status: "unobserved", reason: null, states };
  }
  const kind = last.kind ?? "unknown";
  return {
    surface: last.surface ?? null,
    status:
      kind === "unavailable"
        ? "error"
        : kind === "ready"
          ? "content"
          : "unknown",
    reason: last.reason ?? null,
    states,
  };
}

function summarizeElec(raw: Record<string, unknown> | null): LegState {
  if (raw === null) {
    return { surface: null, status: "unobserved", reason: null };
  }
  let status = (raw.status as LegStatus) ?? "unknown";
  if (raw.settled === false) status = "loading";
  const cls =
    status === "ready"
      ? "content"
      : status === "unavailable"
        ? "error"
        : status;
  return {
    surface: (raw.surface as string | null) ?? null,
    status: cls as LegStatus,
    reason: raw.reason ?? null,
    settled: raw.settled as boolean | undefined,
  };
}

if (import.meta.main) {
  const [scDir, sc, session, wsA, paneA, paneB] = process.argv.slice(2);
  const specSet = process.env.PAIR_SPEC_SET ?? "{}";
  const surfaceGated = process.env.PAIR_WAIT_SURFACE === "1";
  const expectedSurface = process.env.PAIR_EXPECT_SURFACE || null;
  const gitSha = process.env.GIT_SHA ?? "";

  let uiSpec: unknown = specSet;
  try {
    uiSpec = JSON.parse(specSet);
  } catch {
    /* keep raw */
  }

  const cpuiDir = join(scDir, "cpui");
  const states = readJsonl(join(cpuiDir, "cpui-surface-state.jsonl"));
  const waitPath = join(cpuiDir, "cpui-surface-wait.txt");
  const wait = existsSync(waitPath)
    ? readFileSync(waitPath, "utf8").trim()
    : "";
  const cpui = summarizeCpui(states, wait);
  const elec = summarizeElec(
    readJson(join(scDir, "electron-state.json")),
  );

  const verdict = classifyPair({ surfaceGated, expectedSurface, cpui, electron: elec });

  const doc = {
    scenario: sc,
    gitSha,
    session,
    fixture: { workspaceA: wsA, paneA, paneB },
    uiStateSpec: uiSpec,
    surfaceGated,
    expectedSurface,
    cpui,
    electron: elec,
    verdict,
  };
  writeFileSync(join(scDir, "pair.json"), JSON.stringify(doc, null, 2) + "\n");
  console.log(
    `pair ${sc}: ${verdict} (cpui=${cpui.status}/${String(cpui.reason)} elec=${elec.status}/${String(elec.reason)})`,
  );
}
