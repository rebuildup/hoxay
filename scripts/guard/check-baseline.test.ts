import { afterEach, describe, expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

/*
 * check-baseline.ts spawns `git` in the repository it runs in, so the
 * tests exercise it against a throwaway repo: init, commit a base
 * baseline, then run the gate with GUARD_BASELINE_BASE pinned to that
 * commit while mutating the index baseline.
 */

const GATE = new URL("./check-baseline.ts", import.meta.url).pathname;

const dirs: string[] = [];

function git(cwd: string, args: string[]): string {
  return execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
}

function makeRepo(): string {
  const dir = mkdtempSync(join(tmpdir(), "guard-baseline-"));
  dirs.push(dir);
  git(dir, ["init", "-q"]);
  git(dir, ["config", "user.email", "test@example.com"]);
  git(dir, ["config", "user.name", "test"]);
  // Throwaway fixture repos must not run the developer's global hook
  // shim (guard audits every repo it commits in); point hooksPath at an
  // empty directory inside the fixture instead of bypassing per-commit.
  git(dir, ["config", "core.hooksPath", join(dir, "disabled-hooks")]);
  mkdirSync(join(dir, "disabled-hooks"));
  return dir;
}

function commit(dir: string, path: string, body: string): string {
  mkdirSync(dirname(join(dir, path)), { recursive: true });
  writeFileSync(join(dir, path), body);
  git(dir, ["add", path]);
  git(dir, ["commit", "-qm", "c"]);
  return git(dir, ["rev-parse", "HEAD"]);
}

function runGate(dir: string, base: string): { code: number; out: string } {
  try {
    const out = execFileSync("bun", [GATE], {
      cwd: dir,
      encoding: "utf8",
      env: { ...process.env, GUARD_BASELINE_BASE: base },
    });
    return { code: 0, out };
  } catch (e) {
    const err = e as { status?: number; stdout?: string; stderr?: string };
    return { code: err.status ?? 1, out: `${err.stdout ?? ""}${err.stderr ?? ""}` };
  }
}

const EMPTY = '{\n  "version": 1,\n  "findings": []\n}\n';
const ONE =
  '{\n  "version": 1,\n  "findings": [\n' +
  '    {"rule":"r","path":"p.ts","code":"c","message":"m"}\n' +
  '  ]\n}\n';
const TWO =
  '{\n  "version": 1,\n  "findings": [\n' +
  '    {"rule":"r","path":"p.ts","code":"c","message":"m"},\n' +
  '    {"rule":"r2","path":"q.ts","code":"c2","message":"m2"}\n' +
  '  ]\n}\n';

afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

describe("check-baseline", () => {
  test("accepts an empty candidate against an empty base", () => {
    const dir = makeRepo();
    commit(dir, ".guard/baseline.json", EMPTY);
    commit(dir, "a.txt", "a");
    const base = git(dir, ["rev-parse", "HEAD~1"]);
    writeFileSync(join(dir, ".guard/baseline.json"), EMPTY);
    git(dir, ["add", ".guard/baseline.json"]);
    expect(runGate(dir, base).code).toBe(0);
  });

  test("rejects a finding the base does not have", () => {
    const dir = makeRepo();
    commit(dir, ".guard/baseline.json", EMPTY);
    commit(dir, "a.txt", "a");
    const base = git(dir, ["rev-parse", "HEAD~1"]);
    writeFileSync(join(dir, ".guard/baseline.json"), ONE);
    git(dir, ["add", ".guard/baseline.json"]);
    const res = runGate(dir, base);
    expect(res.code).toBe(1);
    expect(res.out).toContain("unapproved .guard/baseline.json additions");
    expect(res.out).toContain("r");
  });

  test("accepts re-adding a finding the base already has", () => {
    const dir = makeRepo();
    commit(dir, ".guard/baseline.json", ONE);
    commit(dir, "a.txt", "a");
    const base = git(dir, ["rev-parse", "HEAD~1"]);
    // candidate drops then re-adds the same entry: still a subset of base.
    writeFileSync(join(dir, ".guard/baseline.json"), EMPTY);
    git(dir, ["add", ".guard/baseline.json"]);
    writeFileSync(join(dir, ".guard/baseline.json"), ONE);
    git(dir, ["add", ".guard/baseline.json"]);
    expect(runGate(dir, base).code).toBe(0);
  });

  test("fails closed on a missing base file", () => {
    const dir = makeRepo();
    commit(dir, "a.txt", "a"); // no baseline in base
    const base = git(dir, ["rev-parse", "HEAD"]);
    commit(dir, ".guard/baseline.json", ONE);
    const res = runGate(dir, base);
    expect(res.code).toBe(1);
  });

  test("accepts findings inherited from the merge-base that base has removed", () => {
    const dir = makeRepo();
    commit(dir, ".guard/baseline.json", ONE);
    commit(dir, "a.txt", "a");
    const mergeBase = git(dir, ["rev-parse", "HEAD"]);
    // Trusted base advances and cleans the baseline.
    commit(dir, ".guard/baseline.json", EMPTY);
    const base = git(dir, ["rev-parse", "HEAD"]);
    // Candidate branched at the merge-base and never touched the file:
    // its tree still carries the old entry, but the merge keeps the
    // base's deletion — nothing is reintroduced.
    git(dir, ["checkout", "-qb", "cand", mergeBase]);
    const res = runGate(dir, base);
    expect(res.code).toBe(0);
  });

  test("still rejects an entry the candidate adds on top of an old base", () => {
    const dir = makeRepo();
    commit(dir, ".guard/baseline.json", ONE);
    commit(dir, "a.txt", "a");
    const mergeBase = git(dir, ["rev-parse", "HEAD"]);
    commit(dir, ".guard/baseline.json", EMPTY);
    const base = git(dir, ["rev-parse", "HEAD"]);
    git(dir, ["checkout", "-qb", "cand", mergeBase]);
    writeFileSync(join(dir, ".guard/baseline.json"), TWO);
    git(dir, ["add", ".guard/baseline.json"]);
    const res = runGate(dir, base);
    expect(res.code).toBe(1);
    expect(res.out).toContain("r2");
    expect(res.out).not.toContain("+ r p.ts");
  });

  test("fails closed on malformed candidate JSON", () => {
    const dir = makeRepo();
    commit(dir, ".guard/baseline.json", EMPTY);
    commit(dir, "a.txt", "a");
    const base = git(dir, ["rev-parse", "HEAD~1"]);
    writeFileSync(join(dir, ".guard/baseline.json"), "{not json");
    git(dir, ["add", ".guard/baseline.json"]);
    expect(runGate(dir, base).code).toBe(1);
  });
});
