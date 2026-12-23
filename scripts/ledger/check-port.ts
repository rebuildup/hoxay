#!/usr/bin/env bun
/**
 * Port-source ledger check (issues #803/#823, program #801).
 *
 * Validates docs/migration/ledger/port.json (schema_version 2) — the
 * ledger recording, per UI-facing capability, which Electron `src/`
 * files the GPUI port was built from, the per-capability source commit
 * SHA baseline, the visual-comparison state, and the persisted
 * evaluation state of every known diff — then reports "drift-suspect"
 * entries: capabilities whose tracked `src/` paths (or the ledger-wide
 * shared paths) changed after their own `source_sha`.
 *
 * Persistence invariants (issue #823):
 *  - Unresolved diffs live in `entries[].diffs[]` as data, not as a
 *    recomputation from git. Updating `source_sha` or losing git
 *    history cannot erase an `open` diff; open diffs are reported on
 *    every run until their status changes.
 *  - A failed drift inspection (unknown SHA, shallow history, git
 *    error) is a check error and exits 1 in every mode — it is never
 *    reported as "no drift".
 *
 * Modes:
 *  - default: validate + report drift-suspects and open diffs;
 *    exit 0 unless the ledger is invalid or a drift check failed
 *    (report-only per #803 — gate promotion to --strict is a later
 *    decision recorded on the issue).
 *  - --strict: additionally exit 1 when drift-suspects or open diffs
 *    exist (future gate).
 *  - --self-test: run validation/report logic against doctored
 *    fixtures, including the negative cases above.
 *
 * Usage: bun scripts/ledger/check-port.ts [--strict] [--self-test]
 */
import { existsSync, readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";

const REPO_ROOT = join(import.meta.dir, "../..");
const LEDGER_PATH = join(REPO_ROOT, "docs/migration/ledger/port.json");
const REGISTRY_PATH = join(REPO_ROOT, "docs/migration/capabilities.json");
const SHA_RE = /^[0-9a-f]{40}$/;
const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;

const COMPARISON_STATUSES = ["pending", "captured", "compared"] as const;
const DIFF_KINDS = ["src-drift", "visual", "semantic", "behavioral"] as const;
const DIFF_STATUSES = ["open", "accepted", "resolved"] as const;

type ComparisonStatus = (typeof COMPARISON_STATUSES)[number];
type DiffKind = (typeof DIFF_KINDS)[number];
type DiffStatus = (typeof DIFF_STATUSES)[number];

interface Comparison {
  status: ComparisonStatus;
  electron_sha?: string | null;
  gpui_sha?: string | null;
  cpui_sha?: string | null;
  evidence?: string[];
  compared_at?: string | null;
}
/** CPUI leg of the three-way ledger (issue #914, schema v3). Absent
 * means the capability has no CPUI port yet (not-started). */
interface CpuiLeg {
  paths?: string[];
  source_sha?: string;
  status?: "not-started" | "ported" | "evaluated";
  comparison?: Comparison;
}
interface DiffRecord {
  id: string;
  kind: DiffKind;
  status: DiffStatus;
  summary: string;
  evidence?: string | null;
  resolution?: string | null;
  recorded_at: string;
  resolved_at?: string | null;
}
interface LedgerEntry {
  capability: string;
  src_paths: string[];
  gpui_paths?: string[];
  intentional_diff?: string | null;
  source_sha: string;
  ported_at: string;
  comparison?: Comparison;
  cpui?: CpuiLeg;
  diffs?: DiffRecord[];
}
interface Ledger {
  schema_version: number;
  recorded_at: string;
  shared_src_paths?: string[];
  entries: LedgerEntry[];
}

/** Result of one drift inspection; `ok:false` must never read as clean. */
type DriftResult = { ok: true; commits: string[] } | { ok: false; error: string };
type DriftFn = (sha: string, paths: string[]) => DriftResult;

function loadJson(path: string): unknown {
  return JSON.parse(readFileSync(path, "utf8"));
}

function repoPathExists(rel: string): boolean {
  return existsSync(join(REPO_ROOT, rel));
}

/** Commits on HEAD not reachable from `sha` that touched `paths`. */
function gitDrift(sha: string, paths: string[]): DriftResult {
  if (paths.length === 0) return { ok: true, commits: [] };
  try {
    const out = execFileSync(
      "git",
      ["log", "--format=%h %s", `${sha}..HEAD`, "--", ...paths],
      { cwd: REPO_ROOT, encoding: "utf8" },
    );
    return { ok: true, commits: out.split("\n").filter((l) => l.trim().length > 0) };
  } catch (e) {
    return {
      ok: false,
      error: e instanceof Error ? e.message.split("\n")[0] : String(e),
    };
  }
}

function isStr(v: unknown): v is string {
  return typeof v === "string" && v.length > 0;
}

function validate(
  ledger: Ledger,
  capabilityIds: Set<string>,
  pathExists: (rel: string) => boolean = repoPathExists,
): string[] {
  const errors: string[] = [];
  if (ledger.schema_version !== 2 && ledger.schema_version !== 3) {
    errors.push(`schema_version ${ledger.schema_version} unsupported`);
  }
  if (!DATE_RE.test(ledger.recorded_at)) {
    errors.push(`recorded_at '${ledger.recorded_at}' is not YYYY-MM-DD`);
  }
  const seenCaps = new Set<string>();
  const seenDiffIds = new Set<string>();
  for (const entry of ledger.entries ?? []) {
    const cap = entry.capability ?? "<missing>";
    if (!entry.capability) {
      errors.push("entry missing capability id");
      continue;
    }
    if (seenCaps.has(entry.capability)) {
      errors.push(`duplicate capability '${entry.capability}'`);
    }
    seenCaps.add(entry.capability);
    if (!capabilityIds.has(entry.capability)) {
      errors.push(`'${entry.capability}' is not a capabilities.json id`);
    }
    if (!SHA_RE.test(entry.source_sha ?? "")) {
      errors.push(`'${cap}' source_sha is missing or not a 40-hex commit`);
    }
    if (!DATE_RE.test(entry.ported_at ?? "")) {
      errors.push(`'${cap}' ported_at '${entry.ported_at}' is not YYYY-MM-DD`);
    }
    if (!Array.isArray(entry.src_paths) || entry.src_paths.length === 0) {
      errors.push(`'${cap}' has no src_paths`);
      continue;
    }
    for (const p of entry.src_paths) {
      if (!p.startsWith("web/src/")) {
        errors.push(`'${cap}' src_path '${p}' is outside web/src/`);
      } else if (!pathExists(p)) {
        errors.push(`'${cap}' src_path '${p}' does not exist`);
      }
    }
    for (const p of entry.gpui_paths ?? []) {
      if (!pathExists(p)) {
        errors.push(`'${cap}' gpui_path '${p}' does not exist`);
      }
    }

    const cpui = entry.cpui;
    if (cpui !== undefined) {
      for (const p of cpui.paths ?? []) {
        if (!pathExists(p)) {
          errors.push(`'${cap}' cpui_path '${p}' does not exist`);
        }
      }
      if (cpui.source_sha !== undefined && !SHA_RE.test(cpui.source_sha)) {
        errors.push(`'${cap}' cpui.source_sha is not a 40-hex commit`);
      }
      if (
        cpui.status !== undefined &&
        !["not-started", "ported", "evaluated"].includes(cpui.status)
      ) {
        errors.push(`'${cap}' cpui.status '${cpui.status}' unknown`);
      }
      const ccmp = cpui.comparison;
      if (ccmp !== undefined) {
        if (!COMPARISON_STATUSES.includes(ccmp.status)) {
          errors.push(`'${cap}' cpui.comparison.status '${ccmp.status}' unknown`);
        } else if (ccmp.status !== "pending") {
          const evidence = ccmp.evidence ?? [];
          if (evidence.length === 0) {
            errors.push(`'${cap}' cpui.comparison '${ccmp.status}' has no evidence`);
          }
          for (const p of evidence) {
            if (!pathExists(p)) {
              errors.push(`'${cap}' cpui.comparison evidence '${p}' does not exist`);
            }
          }
          if (ccmp.status === "compared" && !DATE_RE.test(ccmp.compared_at ?? "")) {
            errors.push(`'${cap}' cpui.comparison 'compared' lacks compared_at date`);
          }
          for (const key of ["electron_sha", "cpui_sha"] as const) {
            const sha = ccmp[key];
            if (sha != null && !SHA_RE.test(sha)) {
              errors.push(`'${cap}' cpui.comparison.${key} is not a 40-hex commit`);
            }
          }
        }
      }
    }

    const cmp = entry.comparison;
    if (cmp !== undefined) {
      if (!COMPARISON_STATUSES.includes(cmp.status)) {
        errors.push(`'${cap}' comparison.status '${cmp.status}' unknown`);
      } else if (cmp.status !== "pending") {
        const evidence = cmp.evidence ?? [];
        if (evidence.length === 0) {
          errors.push(`'${cap}' comparison '${cmp.status}' has no evidence`);
        }
        for (const p of evidence) {
          if (!pathExists(p)) {
            errors.push(`'${cap}' comparison evidence '${p}' does not exist`);
          }
        }
        if (cmp.status === "compared" && !DATE_RE.test(cmp.compared_at ?? "")) {
          errors.push(`'${cap}' comparison 'compared' lacks compared_at date`);
        }
        for (const key of ["electron_sha", "gpui_sha", "cpui_sha"] as const) {
          const sha = cmp[key];
          if (sha != null && !SHA_RE.test(sha)) {
            errors.push(`'${cap}' comparison.${key} is not a 40-hex commit`);
          }
        }
      }
    }

    for (const diff of entry.diffs ?? []) {
      const label = `'${cap}' diff '${diff.id ?? "<missing>"}'`;
      if (!isStr(diff.id)) {
        errors.push(`${label} missing id`);
        continue;
      }
      if (seenDiffIds.has(diff.id)) {
        errors.push(`duplicate diff id '${diff.id}'`);
      }
      seenDiffIds.add(diff.id);
      if (!DIFF_KINDS.includes(diff.kind)) {
        errors.push(`${label} kind '${diff.kind}' unknown`);
      }
      if (!DIFF_STATUSES.includes(diff.status)) {
        errors.push(`${label} status '${diff.status}' unknown`);
      }
      if (!isStr(diff.summary)) {
        errors.push(`${label} missing summary`);
      }
      if (!DATE_RE.test(diff.recorded_at ?? "")) {
        errors.push(`${label} recorded_at is not YYYY-MM-DD`);
      }
      if (diff.status === "resolved" && !DATE_RE.test(diff.resolved_at ?? "")) {
        errors.push(`${label} resolved without resolved_at date`);
      }
      if (diff.status === "accepted" && !isStr(diff.resolution)) {
        errors.push(`${label} accepted without resolution text`);
      }
      if (diff.evidence && !pathExists(diff.evidence)) {
        errors.push(`${label} evidence '${diff.evidence}' does not exist`);
      }
    }
  }
  for (const p of ledger.shared_src_paths ?? []) {
    if (!p.startsWith("web/src/")) {
      errors.push(`shared_src_path '${p}' is outside web/src/`);
    } else if (!pathExists(p)) {
      errors.push(`shared_src_path '${p}' does not exist`);
    }
  }
  return errors;
}

interface Report {
  checkFailed: boolean;
  sharedDrift: { sha: string; commits: string[] }[];
  suspects: { capability: string; commits: string[] }[];
  openDiffs: { capability: string; diff: DiffRecord }[];
  checkErrors: string[];
}

/**
 * Build the drift/diff report. `driftFn` is injectable so self-tests can
 * prove that open diffs survive re-baselining and that a failed
 * inspection is reported as a failure, never as a clean pass.
 */
function buildReport(ledger: Ledger, driftFn: DriftFn): Report {
  const report: Report = {
    checkFailed: false,
    sharedDrift: [],
    suspects: [],
    openDiffs: [],
    checkErrors: [],
  };
  const shared = ledger.shared_src_paths ?? [];

  // Shared-path drift is computed once per distinct source_sha: every
  // entry ported from that baseline is exposed to the same shared
  // src/ changes.
  const shaSet = [...new Set(ledger.entries.map((e) => e.source_sha))];
  for (const sha of shaSet) {
    const res = driftFn(sha, shared);
    if (!res.ok) {
      report.checkErrors.push(`shared paths @ ${sha.slice(0, 9)}: ${res.error}`);
    } else if (res.commits.length > 0) {
      report.sharedDrift.push({ sha, commits: res.commits });
    }
  }

  for (const entry of ledger.entries) {
    const res = driftFn(entry.source_sha, entry.src_paths);
    if (!res.ok) {
      report.checkErrors.push(
        `'${entry.capability}' @ ${entry.source_sha.slice(0, 9)}: ${res.error}`,
      );
    } else if (res.commits.length > 0) {
      report.suspects.push({ capability: entry.capability, commits: res.commits });
    }
    const cpui = entry.cpui;
    if (cpui?.source_sha && (cpui.paths ?? []).length > 0) {
      const res = driftFn(cpui.source_sha, cpui.paths ?? []);
      if (!res.ok) {
        report.checkErrors.push(
          `'${entry.capability}' cpui @ ${cpui.source_sha.slice(0, 9)}: ${res.error}`,
        );
      } else if (res.commits.length > 0) {
        report.suspects.push({
          capability: `${entry.capability} (cpui)`,
          commits: res.commits,
        });
      }
    }
    for (const diff of entry.diffs ?? []) {
      if (diff.status === "open") {
        report.openDiffs.push({ capability: entry.capability, diff });
      }
    }
  }
  report.checkFailed = report.checkErrors.length > 0;
  return report;
}

function printCommits(commits: string[], indent: string): void {
  for (const c of commits.slice(0, 5)) console.log(`${indent}${c}`);
  if (commits.length > 5) console.log(`${indent}… and ${commits.length - 5} more`);
}

function main(): number {
  const strict = process.argv.includes("--strict");
  const ledger = loadJson(LEDGER_PATH) as Ledger;
  const registry = loadJson(REGISTRY_PATH) as { capabilities: { id: string }[] };
  const capabilityIds = new Set(registry.capabilities.map((c) => c.id));

  const errors = validate(ledger, capabilityIds);
  if (errors.length > 0) {
    for (const e of errors) console.error(`port-ledger: ${e}`);
    return 1;
  }

  const report = buildReport(ledger, gitDrift);

  for (const sd of report.sharedDrift) {
    console.log(
      `port-ledger: shared src drift since ${sd.sha.slice(0, 9)} ` +
        `(${sd.commits.length} commit(s)):`);
    printCommits(sd.commits, "  ");
  }
  for (const s of report.suspects) {
    console.log(`port-ledger: drift-suspect '${s.capability}': ${s.commits.length} commit(s)`);
    printCommits(s.commits, "    ");
  }
  for (const od of report.openDiffs) {
    console.log(
      `port-ledger: open diff '${od.diff.id}' on '${od.capability}' ` +
        `(${od.diff.kind}): ${od.diff.summary}`);
  }
  for (const ce of report.checkErrors) {
    console.error(`port-ledger: drift check failed — ${ce}`);
  }

  if (report.checkFailed) {
    console.error(
      "port-ledger: drift inspection failed; unresolved state is unknown. " +
        "This is a check error, not a clean pass.",
    );
    return 1;
  }

  const driftCount = report.suspects.length + report.sharedDrift.length;
  if (driftCount === 0 && report.openDiffs.length === 0) {
    console.log(
      `port-ledger: ${ledger.entries.length} entries, no drift and no open diffs`,
    );
    return 0;
  }

  console.log(
    "port-ledger: review whether the GPUI port needs the post-baseline " +
      "web/src/ changes; record outcomes in entries[].diffs[] and advance " +
      "source_sha only when the port reflects them.",
  );
  return strict ? 1 : 0;
}

function selfTest(): void {
  const registry = loadJson(REGISTRY_PATH) as { capabilities: { id: string }[] };
  const ids = new Set(registry.capabilities.map((c) => c.id));
  const SIDEBAR = "web/src/shell/chrome/WorkspaceSidebar.tsx";
  const EVIDENCE = "docs/migration/ledger/port.json";
  const SHA_A = "a".repeat(40);
  const SHA_B = "b".repeat(40);

  const goodEntry: LedgerEntry = {
    capability: "ui.sidebar",
    src_paths: [SIDEBAR],
    source_sha: SHA_A,
    ported_at: "2026-01-01",
    comparison: { status: "pending" },
    diffs: [],
  };
  const good: Ledger = {
    schema_version: 2,
    recorded_at: "2026-01-01",
    entries: [goodEntry],
  };
  const withEntry = (patch: Partial<LedgerEntry>): Ledger => ({
    ...good,
    entries: [{ ...goodEntry, ...patch }],
  });

  const validationCases: [string, Ledger, boolean][] = [
    ["valid ledger passes", good, true],
    [
      "unknown capability rejected",
      withEntry({ capability: "no.such" }),
      false,
    ],
    [
      "missing source_sha rejected",
      withEntry({ source_sha: "" }),
      false,
    ],
    [
      "bad source_sha rejected",
      withEntry({ source_sha: "main" }),
      false,
    ],
    [
      "bad ported_at rejected",
      withEntry({ ported_at: "yesterday" }),
      false,
    ],
    [
      "src_path outside src/ rejected",
      withEntry({ src_paths: ["crates/x.rs"] }),
      false,
    ],
    [
      "missing src file rejected",
      withEntry({ src_paths: ["web/src/nope.ts"] }),
      false,
    ],
    [
      "bad comparison status rejected",
      withEntry({ comparison: { status: "done" as ComparisonStatus } }),
      false,
    ],
    [
      "compared without evidence rejected",
      withEntry({
        comparison: { status: "compared", compared_at: "2026-01-02" },
      }),
      false,
    ],
    [
      "compared with missing evidence path rejected",
      withEntry({
        comparison: {
          status: "compared",
          evidence: ["docs/nope.png"],
          compared_at: "2026-01-02",
        },
      }),
      false,
    ],
    [
      "compared without compared_at rejected",
      withEntry({
        comparison: { status: "compared", evidence: [EVIDENCE] },
      }),
      false,
    ],
    [
      "diff missing summary rejected",
      withEntry({
        diffs: [
          {
            id: "d1",
            kind: "visual",
            status: "open",
            summary: "",
            recorded_at: "2026-01-01",
          },
        ],
      }),
      false,
    ],
    [
      "duplicate diff id rejected",
      withEntry({
        diffs: [
          {
            id: "d1",
            kind: "visual",
            status: "open",
            summary: "a",
            recorded_at: "2026-01-01",
          },
          {
            id: "d1",
            kind: "semantic",
            status: "open",
            summary: "b",
            recorded_at: "2026-01-01",
          },
        ],
      }),
      false,
    ],
    [
      "resolved diff without resolved_at rejected",
      withEntry({
        diffs: [
          {
            id: "d1",
            kind: "visual",
            status: "resolved",
            summary: "a",
            recorded_at: "2026-01-01",
          },
        ],
      }),
      false,
    ],
    [
      "accepted diff without resolution rejected",
      withEntry({
        diffs: [
          {
            id: "d1",
            kind: "visual",
            status: "accepted",
            summary: "a",
            recorded_at: "2026-01-01",
          },
        ],
      }),
      false,
    ],
    [
      "diff with missing evidence path rejected",
      withEntry({
        diffs: [
          {
            id: "d1",
            kind: "visual",
            status: "open",
            summary: "a",
            evidence: "docs/nope.png",
            recorded_at: "2026-01-01",
          },
        ],
      }),
      false,
    ],
    [
      "bad recorded_at rejected",
      { ...good, recorded_at: "yesterday" },
      false,
    ],
  ];

  let failed = 0;
  const check = (name: string, ok: boolean) => {
    if (!ok) {
      console.error(`self-test FAIL: ${name}`);
      failed++;
    }
  };

  for (const [name, ledger, expectOk] of validationCases) {
    check(name, (validate(ledger, ids).length === 0) === expectOk);
  }

  // Negative case 1: an open diff is persisted data — re-baselining
  // source_sha (or a clean drift result) must not make it disappear.
  const openDiff: DiffRecord = {
    id: "sidebar-density",
    kind: "visual",
    status: "open",
    summary: "row density differs from Electron",
    recorded_at: "2026-01-01",
  };
  const ledgerWithDiff = withEntry({ diffs: [openDiff] });
  const cleanDrift: DriftFn = () => ({ ok: true, commits: [] });
  const rebaselined: Ledger = {
    ...ledgerWithDiff,
    entries: [{ ...ledgerWithDiff.entries[0], source_sha: SHA_B }],
  };
  for (const [name, ledger] of [
    ["open diff reported with clean drift", ledgerWithDiff],
    ["open diff survives source_sha bump", rebaselined],
  ] as const) {
    const report = buildReport(ledger, cleanDrift);
    check(
      name,
      report.openDiffs.length === 1 &&
        report.openDiffs[0].diff.id === "sidebar-density" &&
        !report.checkFailed,
    );
  }

  // Negative case 2: a failed drift inspection must surface as a
  // check failure, never as a clean pass.
  const failingDrift: DriftFn = () => ({
    ok: false,
    error: "fatal: bad revision",
  });
  const failedReport = buildReport(good, failingDrift);
  check(
    "git failure is a check error, not clean",
    failedReport.checkFailed && failedReport.checkErrors.length > 0,
  );
  const failingEntryDrift: DriftFn = (sha) =>
    sha === SHA_A ? { ok: false, error: "unknown revision" } : { ok: true, commits: [] };
  check(
    "per-entry sha failure is a check error",
    buildReport(good, failingEntryDrift).checkFailed,
  );

  // Drift commits still surface as suspects.
  const drifting: DriftFn = () => ({ ok: true, commits: ["abc1234 src change"] });
  const driftReport = buildReport(good, drifting);
  check(
    "post-baseline commits reported as drift-suspect",
    driftReport.suspects.length === 1 &&
      driftReport.suspects[0].capability === "ui.sidebar" &&
      !driftReport.checkFailed,
  );

  if (failed > 0) {
    console.error(`self-test: ${failed} case(s) failed`);
    process.exit(1);
  }
  console.log("self-test: PASS");
}

if (process.argv.includes("--self-test")) {
  selfTest();
} else {
  process.exit(main());
}
