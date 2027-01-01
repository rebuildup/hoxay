#!/usr/bin/env bun
/**
 * Fail-closed gate for `.guard/baseline.json` additions (issue #1232).
 *
 * The baseline grandfathers external-tool findings so pre-existing debt
 * does not block commits. Issue #1080 banned new exemptions outright, but
 * nothing validated baseline mutations: `guard check` only compares live
 * findings against whatever the file contains, so any PR could silently
 * re-adopt violations by appending entries — exactly what e94b95bd,
 * aa4178f3 and ab2b2822 did after #1080.
 *
 * This gate makes the trusted base the authority: every finding recorded
 * in the candidate baseline must already exist in the base revision's
 * baseline OR be inherited unchanged from the merge-base. Entries the
 * merge-base had but the base has since removed are not PR-introduced:
 * the PR did not add them, and on checkouts that are not the synthetic
 * merge ref (push events, workflow_dispatch, head checkouts) the
 * candidate tree still carries them. Removals and reorderings pass; ANY
 * entry new relative to both base and merge-base fails closed. Distilled
 * from the cpui-scope trusted-base pattern: the candidate never supplies
 * its own permission.
 *
 * Base resolution order:
 *   GUARD_BASELINE_BASE   explicit ref/sha (tests, unusual CI)
 *   GITHUB_BASE_REF       PR base branch -> fetched and used as FETCH_HEAD
 *   HEAD^                 push events: first parent of the merge commit is
 *                         the previous trusted tip; also the local fallback
 *
 * A base revision without the file (or with an empty findings list) means
 * the empty set — so on a cleaned tree every addition is rejected.
 *
 * Usage: bun scripts/guard/check-baseline.ts
 */
import { execFileSync } from "node:child_process";

const BASELINE_PATH = ".guard/baseline.json";
const FORMAT_VERSION = 1;

interface BaselineEntry {
  rule: string;
  path?: string;
  code: string;
  message: string;
}

interface BaselineFile {
  version: number;
  findings: BaselineEntry[];
}

const REPO_ROOT = execFileSync("git", ["rev-parse", "--show-toplevel"], {
  encoding: "utf8",
}).trim();

function git(args: string[]): string | null {
  try {
    return execFileSync("git", args, {
      cwd: REPO_ROOT,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  } catch {
    return null;
  }
}

/** Parse a baseline blob; absent file -> empty set, malformed -> throw. */
function parseBaseline(text: string | null, source: string): Set<string> {
  if (text === null) return new Set();
  let file: BaselineFile;
  try {
    file = JSON.parse(text) as BaselineFile;
  } catch (e) {
    throw new Error(`${source}: invalid JSON: ${(e as Error).message}`);
  }
  if (file.version !== FORMAT_VERSION) {
    throw new Error(`${source}: unsupported version ${file.version} (expected ${FORMAT_VERSION})`);
  }
  if (!Array.isArray(file.findings)) {
    throw new Error(`${source}: findings must be an array`);
  }
  const keys = new Set<string>();
  for (const f of file.findings) {
    if (typeof f.rule !== "string" || typeof f.code !== "string" || typeof f.message !== "string") {
      throw new Error(`${source}: malformed finding entry ${JSON.stringify(f)}`);
    }
    keys.add(JSON.stringify([f.rule, f.path ?? null, f.code, f.message]));
  }
  return keys;
}

function describe(key: string): string {
  const [rule = "", path, code = "", message = ""] = JSON.parse(key) as [
    string,
    string | null,
    string,
    string,
  ];
  return [rule, path, code, message].filter(Boolean).join(" ");
}

function resolveBaseRef(): string | null {
  const explicit = process.env["GUARD_BASELINE_BASE"];
  if (explicit) return explicit;
  const prBase = process.env["GITHUB_BASE_REF"];
  if (prBase) {
    // actions/checkout fetches the merge ref, not the base branch; fetch it
    // explicitly so the trusted tip is resolvable. fetch-depth: 0 in ci.yml
    // keeps this cheap — objects are usually already present.
    if (git(["fetch", "--quiet", "origin", prBase]) !== null) return "FETCH_HEAD";
    const remote = `origin/${prBase}`;
    return git(["rev-parse", "--verify", "--quiet", remote]) !== null ? remote : null;
  }
  return "HEAD^";
}

/**
 * The commit whose history defines "what the candidate inherited".
 *
 * On pull_request CI, actions/checkout checks out the synthetic merge
 * commit (parents: base tip, PR head). merge-base(HEAD, base-tip) is the
 * base tip itself, which would make every base-removed entry look
 * candidate-added; HEAD^2 (the PR head) gives the real branch point.
 * On push/direct checkouts HEAD^2 does not exist and HEAD is used.
 */
function candidateHead(): string {
  return git(["rev-parse", "--verify", "--quiet", "HEAD^2"]) ?? "HEAD";
}

function main(): number {
  // Candidate = the index blob, matching guard's own snapshot semantics
  // (guard reads .guard/baseline.json from the git index, not the worktree).
  const candidateText = git(["show", `:${BASELINE_PATH}`]);
  const candidate = parseBaseline(candidateText, `${BASELINE_PATH} (index)`);

  const baseRef = resolveBaseRef();
  const baseCommit = baseRef && git(["rev-parse", "--verify", `${baseRef}^{commit}`]);
  if (process.argv.includes("--print-base") && !baseCommit) {
    throw new Error("cannot resolve the trusted guard diff base");
  }
  let base = new Set<string>();
  if (baseRef !== null) {
    const baseText = git(["show", `${baseRef}:${BASELINE_PATH}`]);
    if (baseText !== null) base = parseBaseline(baseText, `${BASELINE_PATH} @ ${baseRef}`);
  }

  // Entries present at the merge-base were inherited, not introduced by
  // this change; the merge itself resolves them toward the trusted base.
  // Unresolvable merge-base -> empty set -> strictest comparison.
  let inherited = new Set<string>();
  if (baseRef !== null) {
    const mergeBase = git(["merge-base", candidateHead(), baseRef]);
    if (mergeBase !== null) {
      const mbText = git(["show", `${mergeBase}:${BASELINE_PATH}`]);
      if (mbText !== null) {
        inherited = parseBaseline(mbText, `${BASELINE_PATH} @ merge-base ${mergeBase}`);
      }
    }
  }

  if (process.env["GUARD_BASELINE_DEBUG"]) {
    console.error(`debug: baseRef=${baseRef} base=${base.size} inherited=${inherited.size} candidate=${candidate.size}`);
    console.error(`debug: inherited keys=${JSON.stringify([...inherited])}`);
    console.error(`debug: candidate keys=${JSON.stringify([...candidate])}`);
  }
  const added = [...candidate].filter((k) => !base.has(k) && !inherited.has(k)).sort();
  if (added.length === 0) {
    console.error(
      `check-baseline: ok — ${candidate.size} baseline finding(s), none added vs ${baseRef ?? "(no base)"}`,
    );
    if (process.argv.includes("--print-base")) console.log(baseCommit);
    return 0;
  }
  console.error("check-baseline: FAIL — unapproved .guard/baseline.json additions:");
  for (const k of added) console.error(`  + ${describe(k)}`);
  console.error(
    "check-baseline: baseline entries grandfather external findings; issue #1080 banned new exemptions. Fix the underlying code/rule instead of recording a tolerance.",
  );
  return 1;
}

try {
  process.exit(main());
} catch (e) {
  console.error(`check-baseline: FAIL — ${(e as Error).message}`);
  process.exit(1);
}
