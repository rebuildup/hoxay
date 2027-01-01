import { describe, expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Extracts the `run: |` block of the "Validate integration path" step from
// .github/workflows/cpui-scope.yml and executes it with stubbed BASE/HEAD
// env, mirroring how the workflow classifies pull_request shapes. The gate
// must apply only to ticket PRs; release->main and release-train syncs are
// NOT_APPLICABLE (issue #1161).

const workflowPath = join(import.meta.dir, "../../.github/workflows/cpui-scope.yml");

const extractClassifier = (): string => {
  const lines = readFileSync(workflowPath, "utf8").split("\n");
  const stepIdx = lines.findIndex((l) => l.includes("- name: Validate integration path"));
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

const classify = (base: string, head: string): { applies: string; guard: string; class: string } => {
  const dir = mkdtempSync(join(tmpdir(), "cpui-scope-classify-"));
  const script = join(dir, "classify.sh");
  writeFileSync(script, extractClassifier());
  const out = execFileSync("bash", [script], {
    env: { ...process.env, BASE: base, HEAD: head, GITHUB_OUTPUT: join(dir, "out") },
    encoding: "utf8",
  });
  const applies = out.match(/^applies=(\w+) guard=\w+$/m)?.[1];
  const guard = out.match(/^applies=\w+ guard=(\w+)$/m)?.[1];
  const cls = out.match(/^cpui-scope: (\w+)/m)?.[1];
  expect(applies).toBeDefined();
  expect(guard).toBeDefined();
  expect(cls).toBeDefined();
  return { applies: applies!, guard: guard!, class: cls! };
};

describe("cpui-scope workflow PR classification", () => {
  test("ticket PR into a release branch applies the gate", () => {
    const r = classify("release-0-9-0", "1157");
    expect(r.applies).toBe("true");
    expect(r.guard).toBe("true");
    expect(r.class).toBe("TICKET_PR");
  });

  test("rc-fix ticket PR into a frozen release still applies the gate", () => {
    const r = classify("release-0-7-0", "413");
    expect(r.applies).toBe("true");
    expect(r.guard).toBe("true");
    expect(r.class).toBe("TICKET_PR");
  });

  test("a cumulative release into main runs neither ticket enforcement nor the workflow guard", () => {
    const r = classify("main", "release-0-10-7");
    expect(r.applies).toBe("false");
    expect(r.guard).toBe("false");
    expect(r.class).toBe("RELEASE_PR");
    const src = readFileSync(workflowPath, "utf8");
    expect(src).toContain("if: steps.classify.outputs.applies != 'true'");
    expect(src).toContain("cpui-scope: NOT_APPLICABLE");
    expect(src).toContain("branches: ['release-*']");
  });

  test("older release syncing into a newer release skips enforcement but not the workflow guard", () => {
    const r = classify("release-0-9-0", "release-0-8-0");
    expect(r.applies).toBe("false");
    expect(r.guard).toBe("true");
    expect(r.class).toBe("RELEASE_TRAIN_SYNC");
  });

  test("newer release into an older release is not treated as a sync", () => {
    const r = classify("release-0-8-0", "release-0-9-0");
    expect(r.applies).toBe("false");
    expect(r.class).toBe("UNSUPPORTED_PATH");
  });

  test("same-version release to release is not treated as a sync", () => {
    const r = classify("release-0-9-0", "release-0-9-0");
    expect(r.applies).toBe("false");
    expect(r.class).toBe("UNSUPPORTED_PATH");
  });

  test("non-release head into main is not a ticket and not a release PR", () => {
    const r = classify("main", "1157");
    expect(r.applies).toBe("false");
    expect(r.class).toBe("UNSUPPORTED_PATH");
  });

  test("non-release base is UNSUPPORTED_PATH", () => {
    const r = classify("develop", "1157");
    expect(r.applies).toBe("false");
    expect(r.class).toBe("UNSUPPORTED_PATH");
  });

  test("enforcement steps are gated on the classifier output", () => {
    const src = readFileSync(workflowPath, "utf8");
    const gated = src.match(/if: steps\.classify\.outputs\.applies == 'true'/g) ?? [];
    // checkout(trusted base), setup-bun, enforce
    expect(gated.length).toBe(3);
    const guarded = src.match(/if: steps\.classify\.outputs\.guard == 'true'/g) ?? [];
    // checkout(fetch-depth) and resolve/guard
    expect(guarded.length).toBe(2);
    expect(src).toContain("id: classify");
    expect(src).toContain("Report classification");
  });

  test("no GitHub expression is interpolated into a run script (script-injection guard)", () => {
    const src = readFileSync(workflowPath, "utf8");
    // Classifier outputs and PR numbers enter run blocks only via env:.
    expect(src).not.toContain("(${${{");
    expect(src).not.toContain("refs/pull/${{");
    expect(src).not.toContain("${{ steps.classify.outputs.class }} —");
  });
});
