/**
 * Exploratory findings (issue #640).
 *
 * The scripted corpus can only prove what somebody already thought of.
 * The exploratory review exists for the rest: a fixed set of probes
 * whose outcome is *not* prescribed, executed against both clients, and
 * recorded as findings with a severity and a link to the issue that
 * already knows about them.
 *
 * A finding is not a verdict. The verdict ("hoxay is worse here",
 * "hoxay is better here", "no difference") is what the comparison
 * finally reports; the finding is the observation that supports it.
 */
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export type FindingClient = "tui" | "gui" | "both";
export type FindingSeverity = "blocker" | "major" | "minor" | "nit";
export type FindingVerdict = "hoxay-worse" | "hoxay-better" | "equivalent" | "open";

export interface Finding {
  id: string;
  dimension: string;
  client: FindingClient;
  severity: FindingSeverity;
  /** What was observed, in one sentence. */
  symptom: string;
  /** How to see it again. */
  repro: string;
  /** The issue that already tracks it, when there is one. */
  existingIssue?: string | undefined;
  /** Artifact, log or report that backs the observation. */
  evidence?: string | undefined;
  verdict: FindingVerdict;
  note?: string | undefined;
}

export interface FindingsFile {
  format: "hoxay/tui-parity-findings";
  version: 1;
  recordedAt: string;
  gitSha: string;
  findings: Finding[];
}

export function emptyFindings(gitSha: string): FindingsFile {
  return {
    format: "hoxay/tui-parity-findings",
    version: 1,
    recordedAt: new Date().toISOString(),
    gitSha,
    findings: [],
  };
}

/** Read a findings file, tolerating an absent one. */
export function loadFindings(path: string): FindingsFile | null {
  if (!existsSync(path)) return null;
  return JSON.parse(readFileSync(path, "utf8")) as FindingsFile;
}

export function saveFindings(path: string, findings: FindingsFile): void {
  writeFileSync(path, `${JSON.stringify(findings, null, 2)}\n`);
}

/** The evidence path for a git SHA. */
export function findingsPath(gitSha: string): string {
  return join("docs", "design", "evidence", "tui-parity", gitSha.slice(0, 8), "findings.json");
}

/**
 * Merge findings by id. A later observation of the same id replaces
 * the earlier one — the file is a current state, not a diary.
 */
export function mergeFindings(
  base: FindingsFile,
  incoming: Finding[],
  gitSha: string,
): FindingsFile {
  const byId = new Map(base.findings.map((f) => [f.id, f]));
  for (const finding of incoming) {
    byId.set(finding.id, finding);
  }
  return {
    format: "hoxay/tui-parity-findings",
    version: 1,
    recordedAt: new Date().toISOString(),
    gitSha,
    findings: [...byId.values()].sort((a, b) => a.id.localeCompare(b.id)),
  };
}
