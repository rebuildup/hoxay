#!/usr/bin/env bun
/**
 * Re-evaluate the cpui-scope verdict for every open ticket PR targeting a
 * release branch after that branch advances (issue #1169 repair,
 * #1071 2026-12-13).
 *
 * A base-branch push emits no pull_request event, so candidate checks
 * would otherwise keep the verdict computed against a stale trusted
 * base. This script runs on `push` to `release-*` inside the trusted
 * base checkout: for each open ticket PR it resolves the merge-base,
 * applies the same workflow-file guard as the pull_request job, runs
 * the trusted `check-cpui.ts` against the pushed base head, and
 * publishes the result as a `cpui-scope` check run on the candidate
 * head SHA.
 *
 * Usage: bun scripts/scope/recheck-cpui.ts <base-ref> <trusted-base-sha> <owner/repo>
 * Env:   GH_TOKEN or GITHUB_TOKEN (checks:write, pull-requests:read).
 *
 * The script never executes candidate code: check-cpui.ts and the
 * contract state are read from the trusted base checkout; candidate
 * content is only diffed via git objects.
 */

const WORKFLOW_PATH = ".github/workflows/cpui-scope.yml";
const CHECK_NAME = "cpui-scope";

const run = (cmd: string[], input?: string): { code: number; out: string } => {
  const p = Bun.spawnSync(cmd, {
    stdin: input === undefined ? "ignore" : new Blob([input]),
    stdout: "pipe",
    stderr: "pipe",
  });
  return { code: p.exitCode ?? 1, out: (p.stdout.toString() + p.stderr.toString()).trim() };
};

const token = Bun.env.GH_TOKEN ?? Bun.env.GITHUB_TOKEN;
if (!token) throw new Error("GH_TOKEN/GITHUB_TOKEN is required");

const [baseRef, trustedBase, repo] = process.argv.slice(2);
if (!baseRef || !trustedBase || !repo || !/^release-[0-9][0-9A-Za-z-]*$/.test(baseRef) || !/^[\w.-]+\/[\w.-]+$/.test(repo)) {
  throw new Error("Usage: bun scripts/scope/recheck-cpui.ts <release-base-ref> <trusted-base-sha> <owner/repo>");
}
if (!/^[0-9a-f]{40}$/.test(trustedBase)) throw new Error("trusted base must be a full commit SHA");

interface PullRequest {
  number: number;
  headRefOid: string;
  headRefName: string;
  isDraft: boolean;
}

const list = run([
  "gh", "pr", "list",
  "--repo", repo,
  "--base", baseRef,
  "--state", "open",
  "--limit", "100",
  "--json", "number,headRefOid,headRefName,isDraft",
]);
if (list.code !== 0) throw new Error(`gh pr list failed: ${list.out}`);

// Same classification as the pull_request job: only ticket PRs
// (non-release-* head into a release-* base) are evaluated; release
// train syncs and release->main are NOT_APPLICABLE and keep whatever
// check state they already have.
const prs = (JSON.parse(list.out) as PullRequest[]).filter((pr) => !pr.headRefName.startsWith("release-"));
console.log(`cpui-scope-recheck: base=${baseRef} trusted_base=${trustedBase} open ticket PRs=${prs.length}`);

const postCheckRun = async (headSha: string, conclusion: "success" | "failure", title: string, summary: string) => {
  const payload = JSON.stringify({
    name: CHECK_NAME,
    head_sha: headSha,
    status: "completed",
    conclusion,
    output: { title, summary: summary.slice(0, 60000) },
  });
  const dir = Bun.env.RUNNER_TEMP ?? "/tmp";
  const file = `${dir}/cpui-scope-check-${headSha}.json`;
  await Bun.write(file, payload);
  const r = run(["gh", "api", `repos/${repo}/check-runs`, "-X", "POST", "--input", file]);
  if (r.code !== 0) throw new Error(`check-run POST failed for ${headSha}: ${r.out}`);
};

for (const pr of prs) {
  const label = `PR #${pr.number} (${pr.headRefName}${pr.isDraft ? ", draft" : ""})`;
  let verdict: "success" | "failure" = "failure";
  let detail = "";
  try {
    const fetch = run(["git", "fetch", "--no-tags", "origin", `refs/pull/${pr.number}/head`]);
    if (fetch.code !== 0) throw new Error(`fetch refs/pull/${pr.number}/head: ${fetch.out}`);
    const headSha = run(["git", "rev-parse", "FETCH_HEAD"]).out;
    if (headSha !== pr.headRefOid) throw new Error(`head moved: event=${pr.headRefOid} fetched=${headSha}`);

    const mergeBase = run(["git", "merge-base", trustedBase, headSha]).out;
    if (!/^[0-9a-f]{40}$/.test(mergeBase)) throw new Error(`merge-base unresolvable: ${mergeBase}`);

    // Same guard as the pull_request job: the gate definition is
    // trusted-base only, judged three-dot against the merge-base.
    const wf = run(["git", "diff", "--quiet", mergeBase, headSha, "--", WORKFLOW_PATH]);
    if (wf.code !== 0) {
      detail = "FAIL: candidate modified .github/workflows/cpui-scope.yml; the gate definition is trusted-base only";
    } else {
      const check = run(["bun", "scripts/scope/check-cpui.ts", trustedBase, headSha]);
      detail = check.out;
      verdict = check.code === 0 ? "success" : "failure";
    }
  } catch (error) {
    detail = `cpui-scope-recheck error: ${error instanceof Error ? error.message : String(error)}`;
  }
  if (!/^[0-9a-f]{40}$/.test(pr.headRefOid)) {
    console.log(`cpui-scope-recheck: ${label} -> skipped (invalid headRefOid ${pr.headRefOid})`);
    continue;
  }
  const title = `cpui-scope recheck vs ${trustedBase.slice(0, 8)}`;
  const summary = `${label}\ntrusted_base=${trustedBase}\n\n${detail}`;
  try {
    await postCheckRun(pr.headRefOid, verdict, title, summary);
  } catch (error) {
    console.log(`cpui-scope-recheck: ${label} -> check-run POST failed: ${error instanceof Error ? error.message : String(error)}`);
    continue;
  }
  console.log(`cpui-scope-recheck: ${label} -> ${verdict}`);
  if (detail) console.log(detail.split("\n").map((l) => `  ${l}`).join("\n"));
}
