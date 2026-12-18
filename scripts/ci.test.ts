import { beforeAll, describe, expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Executes the real "Classify changed paths" run block from
// .github/workflows/ci.yml against a fixture git repository, mirroring
// scripts/scope/pr-classification.test.ts. The classifier must fail
// closed (issue #1606): a failed or indeterminate diff may never set
// docs_only — only a successful, non-empty docs/**-or-*.md diff may.

const workflowPath = join(import.meta.dir, "../.github/workflows/ci.yml");

const extractClassifier = (): string => {
  const lines = readFileSync(workflowPath, "utf8").split("\n");
  const stepIdx = lines.findIndex((l) => l.includes("- name: Classify changed paths"));
  if (stepIdx < 0) throw new Error("classifier step not found");
  const runIdx = lines.findIndex((l, i) => i > stepIdx && /^\s+run: \|\s*$/.test(l));
  if (runIdx < 0) throw new Error("run block not found");
  const block: string[] = [];
  for (let i = runIdx + 1; i < lines.length; i++) {
    const line = lines[i];
    if (line.trim() === "") {
      block.push("");
      continue;
    }
    const indent = line.match(/^ */)?.[0].length ?? 0;
    if (indent < 10) break;
    block.push(line.slice(10));
  }
  return block.join("\n");
};

const git = (cwd: string, args: string[]): string =>
  execFileSync("git", args, { cwd, encoding: "utf8" }).trim();

interface Fixture {
  dir: string;
  base: string;
  docsHead: string;
  codeHead: string;
}

let fx: Fixture;

beforeAll(() => {
  const dir = mkdtempSync(join(tmpdir(), "ci-classify-"));
  git(dir, ["init", "-q", "-b", "main"]);
  // Developer machines may carry a global hooksPath (guard suite); fixture
  // commits must not pay that cost or depend on it.
  const hooksDir = mkdtempSync(join(tmpdir(), "ci-classify-hooks-"));
  git(dir, ["config", "core.hooksPath", hooksDir]);
  git(dir, ["config", "user.email", "test@example.com"]);
  git(dir, ["config", "user.name", "test"]);
  mkdirSync(join(dir, "docs"), { recursive: true });
  mkdirSync(join(dir, "src"), { recursive: true });
  writeFileSync(join(dir, "docs", "guide.md"), "base\n");
  writeFileSync(join(dir, "README.md"), "base\n");
  writeFileSync(join(dir, "src", "app.ts"), "base\n");
  git(dir, ["add", "-A"]);
  git(dir, ["commit", "-qm", "base"]);
  const base = git(dir, ["rev-parse", "HEAD"]);

  writeFileSync(join(dir, "docs", "guide.md"), "docs change\n");
  writeFileSync(join(dir, "README.md"), "readme change\n");
  git(dir, ["commit", "-qam", "docs only"]);
  const docsHead = git(dir, ["rev-parse", "HEAD"]);

  writeFileSync(join(dir, "src", "app.ts"), "code change\n");
  git(dir, ["commit", "-qam", "code change"]);
  const codeHead = git(dir, ["rev-parse", "HEAD"]);

  fx = { dir, base, docsHead, codeHead };
}, 60_000);

const classify = (
  env: {
    EVENT_NAME?: string;
    PR_BASE_SHA?: string;
    PR_HEAD_SHA?: string;
    PUSH_BEFORE_SHA?: string;
    GITHUB_SHA_VALUE?: string;
  },
): string => {
  const outDir = mkdtempSync(join(tmpdir(), "ci-classify-out-"));
  const script = join(outDir, "classify.sh");
  writeFileSync(script, extractClassifier());
  const output = join(outDir, "github-output");
  writeFileSync(output, "");
  execFileSync("bash", [script], {
    cwd: fx.dir,
    env: {
      ...process.env,
      EVENT_NAME: env.EVENT_NAME ?? "pull_request",
      PR_BASE_SHA: env.PR_BASE_SHA ?? "",
      PR_HEAD_SHA: env.PR_HEAD_SHA ?? "",
      PUSH_BEFORE_SHA: env.PUSH_BEFORE_SHA ?? "",
      GITHUB_SHA_VALUE: env.GITHUB_SHA_VALUE ?? "",
      RUNNER_TEMP: outDir,
      GITHUB_OUTPUT: output,
    },
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  });
  return readFileSync(output, "utf8").match(/^docs_only=(\w+)$/m)?.[1] ?? "";
};

describe("ci.yml docs-only classification (fail-closed, issue #1606)", () => {
  test("docs-only pull_request diff sets docs_only=true", () => {
    expect(classify({ PR_BASE_SHA: fx.base, PR_HEAD_SHA: fx.docsHead })).toBe("true");
  });

  test("code diff keeps docs_only=false", () => {
    expect(classify({ PR_BASE_SHA: fx.base, PR_HEAD_SHA: fx.codeHead })).toBe("false");
  });

  test("unresolvable base ref fails closed to docs_only=false", () => {
    // A nonexistent (but non-zero) base makes merge-base AND git diff
    // fail; the empty changed.txt must not be mistaken for a docs-only
    // diff. (An all-zero base is the branch-creation sentinel and is
    // covered separately below.)
    expect(
      classify({ PR_BASE_SHA: "1".repeat(40), PR_HEAD_SHA: fx.codeHead }),
    ).toBe("false");
  });

  test("empty diff (base == head) fails closed to docs_only=false", () => {
    expect(classify({ PR_BASE_SHA: fx.docsHead, PR_HEAD_SHA: fx.docsHead })).toBe("false");
  });

  test("push with zero `before` SHA runs the full pipeline", () => {
    expect(
      classify({
        EVENT_NAME: "push",
        PUSH_BEFORE_SHA: "0".repeat(40),
        GITHUB_SHA_VALUE: fx.docsHead,
      }),
    ).toBe("false");
  });

  test("workflow_dispatch always runs the full pipeline", () => {
    expect(
      classify({ EVENT_NAME: "workflow_dispatch", GITHUB_SHA_VALUE: fx.docsHead }),
    ).toBe("false");
  });
}, 30_000);
