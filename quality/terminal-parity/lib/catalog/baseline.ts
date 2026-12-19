/**
 * The cross-client quality baseline (issue #640).
 *
 * The corpus in `tasks.ts` is client-agnostic on purpose: the same
 * development workload must hold for the Electron client, for the
 * Rust/GPUI client and — as the reference — for the herdr TUI. The
 * baseline is the machine-readable record of what each client currently
 * achieves, so a later client (or a later revision of this one) can be
 * compared against a fixed point instead of against prose.
 *
 * Two operations:
 *
 *   - `merge`  : fold a fresh measurement into the baseline and report
 *                what changed (an improvement or a regression).
 *   - `verify` : compare a fresh measurement against the baseline and
 *                fail when a client lost a capability it had.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { WorkflowReport } from "../drivers/workflow.ts";

export interface BaselineClientVerdict {
  verdict: "pass" | "fail";
  measuredAt: string;
  gitSha: string;
  /** Why the verdict is what it is (a failure reason, or a note). */
  note?: string | undefined;
}

export interface BaselineTask {
  id: string;
  dimension: string;
  /** The outcome the client has to reach, in reviewable prose. */
  requirement: string;
  clients: Record<string, BaselineClientVerdict>;
}

export interface Baseline {
  format: "hoxay/tui-parity-baseline";
  version: 1;
  /** Where the corpus lives — the baseline is meaningless without it. */
  corpus: string;
  updatedAt: string;
  tasks: BaselineTask[];
}

export interface BaselineChange {
  id: string;
  client: string;
  from: "pass" | "fail" | "none";
  to: "pass" | "fail" | "none";
  kind: "improvement" | "regression" | "first-measurement";
}

const BASELINE_PATH = join(import.meta.dir, "..", "..", "baseline.json");

export function baselinePath(): string {
  return BASELINE_PATH;
}

export function loadBaseline(): Baseline {
  if (!existsSync(BASELINE_PATH)) {
    return {
      format: "hoxay/tui-parity-baseline",
      version: 1,
      corpus: "../../tasks.ts",
      updatedAt: new Date().toISOString(),
      tasks: [],
    };
  }
  return JSON.parse(readFileSync(BASELINE_PATH, "utf8")) as Baseline;
}

export function saveBaseline(baseline: Baseline): void {
  writeFileSync(BASELINE_PATH, `${JSON.stringify(baseline, null, 2)}\n`);
}

/** The requirement text per task id — the reviewable part of the gate. */
export const REQUIREMENTS: Record<string, string> = {
  "terminal.editor.roundtrip":
    "A full-screen TUI application in a pane must receive the client's keystrokes (insert mode, Escape, a command line) and the resulting edit must reach the file on disk.",
  "terminal.scrollback.read":
    "The user must be able to scroll back through a long output and read earlier rows without leaving the client.",
  "agents.visibility":
    "Every agent and its state must be visible at a glance, without opening a second tool.",
  "agents.blocked.prompt":
    "A blocked agent must be answerable from the client, and the answer must reach the agent.",
  "workspace.switch.continuity":
    "Moving between workspaces must not lose running processes, editor content or agent state.",
  "client.restart.continuity":
    "Restarting the client must not cost the user their session, agents or running processes.",
};

/** Fold a measurement into the baseline and report the changes. */
export function mergeRun(
  baseline: Baseline,
  report: WorkflowReport,
  gitSha: string,
): { baseline: Baseline; changes: BaselineChange[] } {
  const changes: BaselineChange[] = [];
  const tasks = new Map(baseline.tasks.map((t) => [t.id, t]));

  for (const result of report.results) {
    const existing = tasks.get(result.id);
    const task: BaselineTask = existing ?? {
      id: result.id,
      dimension: result.dimension,
      requirement: REQUIREMENTS[result.id] ?? result.title,
      clients: {},
    };
    const previous = task.clients[report.side];
    const next: BaselineClientVerdict = {
      verdict: result.pass ? "pass" : "fail",
      measuredAt: new Date().toISOString(),
      gitSha,
      ...(result.failure ? { note: result.failure } : {}),
    };
    const from = previous?.verdict ?? "none";
    task.clients[report.side] = next;
    tasks.set(result.id, task);
    if (from !== next.verdict) {
      changes.push({
        id: result.id,
        client: report.side,
        from,
        to: next.verdict,
        kind:
          from === "none"
            ? "first-measurement"
            : next.verdict === "pass"
              ? "improvement"
              : "regression",
      });
    }
  }

  const merged: Baseline = {
    ...baseline,
    updatedAt: new Date().toISOString(),
    tasks: [...tasks.values()].sort((a, b) => a.id.localeCompare(b.id)),
  };
  return { baseline: merged, changes };
}

/**
 * Compare a measurement against the baseline. A client that lost a
 * capability it had is a regression and fails the gate; a client that
 * gained one is reported so the baseline can be updated deliberately.
 */
export function verifyAgainstBaseline(
  baseline: Baseline,
  report: WorkflowReport,
): { regressions: BaselineChange[]; improvements: BaselineChange[] } {
  const regressions: BaselineChange[] = [];
  const improvements: BaselineChange[] = [];
  for (const result of report.results) {
    const task = baseline.tasks.find((t) => t.id === result.id);
    const previous = task?.clients[report.side];
    if (!previous) continue;
    const now = result.pass ? "pass" : "fail";
    if (previous.verdict === "pass" && now === "fail") {
      regressions.push({
        id: result.id,
        client: report.side,
        from: previous.verdict,
        to: now,
        kind: "regression",
      });
    }
    if (previous.verdict === "fail" && now === "pass") {
      improvements.push({
        id: result.id,
        client: report.side,
        from: previous.verdict,
        to: now,
        kind: "improvement",
      });
    }
  }
  return { regressions, improvements };
}
