import { describe, expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkChanges, digest, FEATURES, GRANTS_PATH, mergeInstallations, REVIEWS, revokeInstallations, STATE_PATH, validateState, type Approval, type Change, type ContentApproval, type InstallProvenance, type LayerState, type ProductInput } from "./check-cpui.ts";

const canonicalPath = "web/src/shell/panels/RightPanel.tsx";
const canonical = "const MIN_WIDTH = 360;";
const layoutHunk = "@@\n-const PANEL_MIN_WIDTH: f32 = 340.0;\n+const PANEL_MIN_WIDTH: f32 = 360.0;\n";
const state = (): LayerState => JSON.parse(readFileSync(join(import.meta.dir, "../../docs/migration/cpui/layer-state.json"), "utf8"));
const change = (hunk: string, path = "crates/ui-cpui/src/chrome/shell.rs"): Change => ({ path, baseBlob: "a".repeat(40), headBlob: "b".repeat(40), hunks: [hunk], binary: false });
const binaryChange = (path: string, opts: { baseBlob?: string; headBlob?: string | null; productInput?: boolean } = {}): Change => ({
  path,
  baseBlob: opts.baseBlob ?? "0".repeat(40),
  headBlob: opts.headBlob === undefined ? "c".repeat(40) : opts.headBlob,
  hunks: [],
  binary: true,
  productInput: opts.productInput,
});
// The committed state carries the reviewed #1074 approval set; unit
// tests exercise the gate mechanics on a clean contract so synthetic
// hunks don't collide with real canonical-evidence hashes.
const contract = (): LayerState => {
  const s = state();
  // Synthetic tests must not inherit real acceptance progress: once a
  // real record/transition lands (e.g. L0 accepted), fixtures that
  // exercise partial->accepted transitions need the pre-transition
  // baseline restored explicitly (#1451).
  s.layers.L0 = { status: "partial", issue: 908, evidence: [] };
  s.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
  return { ...s, scopeApprovals: [], contentApprovals: [], productInputs: [], acceptance: [] };
};
const check = (base: LayerState, head: LayerState, changes: Change[]) => checkChanges(base, head, changes);

// Isolated object graph: the product head and the review install are siblings.
// Never write synthetic grants, refs or product edits to the checkout.
type Files = Record<string, string | null | { mode: string; body: string }>;
const source = "crates/ui-cpui/src/";
const gitStore = source + "plugins/code/git.rs";
const gitTests = source + "app/git_tests.rs";
const ledger = (revokedPrs: number[] = [], grants: unknown[] = []) => JSON.stringify({ schemaVersion: 1, grants, revokedPrs });
function fixture(issue: number, exercise: (repo: ReturnType<typeof syntheticRepo>) => void) {
  const dir = mkdtempSync(join(tmpdir(), "cpui-feature-"));
  try { exercise(syntheticRepo(dir, issue)); }
  finally { rmSync(dir, { recursive: true, force: true }); }
}

function syntheticRepo(dir: string, issue: number) {
  const root = join(import.meta.dir, "../..");
  const env = {
    ...process.env, GIT_DIR: join(dir, ".git"), GIT_WORK_TREE: dir, GIT_INDEX_FILE: join(dir, ".git/index"),
    GIT_AUTHOR_NAME: "fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid",
    GIT_COMMITTER_NAME: "fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid",
  };
  const git = (args: string[], input = "") => execFileSync("git", args, { cwd: dir, env, input, encoding: "utf8" }).trim();
  git(["init", "-q"]);
  const blob = (body: string) => git(["hash-object", "-w", "--stdin"], body);
  function revision(parent: string | null, edits: Files) {
    git(["read-tree", parent ?? "--empty"]);
    for (const [path, edit] of Object.entries(edits)) {
      if (edit === null) git(["update-index", "--force-remove", path]);
      else {
        const { body, mode } = typeof edit === "string" ? { body: edit, mode: "100644" } : edit;
        git(["update-index", "--add", "--cacheinfo", mode, blob(body), path]);
      }
    }
    return git(["commit-tree", git(["write-tree"]), ...(parent ? ["-p", parent] : []), "-m", "fixture"]);
  }
  const spec = FEATURES.get(issue)!;
  const pr = 9000 + issue;
  const surface = readFileSync(join(root, spec.path), "utf8");
  const dependency = readFileSync(join(root, spec.contract), "utf8");
  const store = readFileSync(join(root, gitStore), "utf8");
  const initial = revision(null, {
    [STATE_PATH]: JSON.stringify(contract()), [spec.path]: surface, [spec.contract]: dependency,
    [gitStore]: store, "original.rs": "fn original() {}\n",
  });
  const edit = { [spec.path]: `${surface}\n// synthetic product change\n` };
  const candidate = (files: Files = {}) => revision(initial, { ...edit, ...files });
  const head = candidate();
  const evidencePath = `${REVIEWS}${issue}.json`;
  function install(at: string, overrides = {}, extra: Files = {}, duplicate = false) {
    const evidence = JSON.stringify({
      path: spec.path, operation: spec.operation, contract: spec.contract,
      issue, pr, head: at, surfaceBlob: blob(surface), contractBlob: blob(dependency),
      verification: { result: "pass", checks: "synthetic dependency check", evidence: "isolated fixture" },
      decision: "approved",
      implementer: "fixture-author", reviewer: "fixture-reviewer",
      review: `https://github.com/rebuildup/hoxay/pull/${pr}#pullrequestreview-1`,
      expiresAt: new Date(Date.now() + 3600000).toISOString(), ...overrides,
    });
    const g = { issue, pr, head: at, evidenceBlob: blob(evidence) };
    return revision(initial, {
      [GRANTS_PATH]: ledger([], duplicate ? [g, g] : [g]),
      [evidencePath]: evidence, ...extra,
    });
  }
  function verdict(base: string, at = head, number = String(pr)) {
    const result = Bun.spawnSync([process.execPath, join(import.meta.dir, "check-cpui.ts"), base, at], {
      cwd: dir, env: { ...env, PR_NUMBER: number }, stdout: "pipe", stderr: "pipe",
    });
    const out = result.stdout.toString() + result.stderr.toString();
    expect(out).toContain(result.exitCode === 0 ? "cpui-scope: PASS" : "FROZEN_SCOPE");
    return result.exitCode;
  }
  return { dir, env, spec, head, initial, install, verdict, pr, candidate, revision, surface, store, evidencePath };
}

describe("trusted feature assignments (#1789)", () => {
  test("an empty or revoked ledger grants nothing even with independent evidence present", () => {
    fixture(1753, ({ install, verdict, head, revision }) => {
      const revoked = revision(install(head), { [GRANTS_PATH]: ledger() });
      expect(verdict(revoked)).toBe(1);
    });
  });
  test("revocation persists for companion-only PRs until an independent assignment replaces it", () => {
    fixture(1753, ({ initial, install, verdict, revision, pr, store }) => {
      const gate = String(pr + 1);
      const product = revision(initial, { [gitStore]: `${store}\n// companion only\n` });
      const base = install(product);
      expect(verdict(initial, base, gate)).toBe(0);
      expect(verdict(initial, base)).toBe(1); // cannot propose one's own assignment
      expect(verdict(base, product)).toBe(0);
      const dropped = revision(base, { [GRANTS_PATH]: ledger() });
      expect(verdict(base, dropped, gate)).toBe(1);
      const revoked = revision(base, { [GRANTS_PATH]: ledger([pr]) });
      expect(verdict(base, revoked, gate)).toBe(0);
      expect(verdict(revoked, product)).toBe(1);
      expect(verdict(revoked, product, gate)).toBe(0);
      expect(verdict(revoked, revision(revoked, { [GRANTS_PATH]: ledger() }), gate)).toBe(1);
      const refreshed = revision(product, { [gitTests]: "fn fresh_review() {}\n" });
      const regrant = install(refreshed);
      expect(verdict(revoked, regrant, gate)).toBe(0);
      expect(verdict(revoked, refreshed)).toBe(1);
      expect(verdict(regrant, refreshed)).toBe(0);
    });
  }, 30000);
  test("candidate ledger is structural only: reject deletion, mode, malformed, overlapping and duplicate records", () => {
    fixture(1753, ({ initial, head, verdict, revision, pr }) => {
      const base = revision(initial, { [GRANTS_PATH]: ledger() });
      const grant = { issue: 1753, pr, head, evidenceBlob: "a".repeat(40) };
      const gate = String(pr + 1);
      const proposed = revision(base, { [GRANTS_PATH]: ledger([], [grant]) });
      expect(verdict(base, proposed, gate)).toBe(0); // no candidate evidence used to authorize
      expect(verdict(proposed, head)).toBe(1); // missing evidence at trusted base
      for (const bad of [null, "{", "{}", ledger([0]), ledger([-1]), ledger([1.5]), ledger([pr, pr]),
        ledger([pr], [grant]), ledger([], [grant, grant]), ledger([], [{ ...grant, head: "bad" }]),
        { mode: "100755", body: ledger([pr]) }, { mode: "120000", body: "other.json" }]) {
        expect(verdict(base, revision(base, { [GRANTS_PATH]: bad }), gate)).toBe(1);
      }
    });
  }, 30000);
  test("malformed base permits only a valid deny-only ledger repair, never product edits", () => {
    fixture(1753, ({ initial, head, verdict, revision, pr }) => {
      const bad = revision(initial, { [GRANTS_PATH]: "{" });
      const repair = { [GRANTS_PATH]: ledger([pr]) };
      expect(verdict(bad, revision(bad, repair), String(pr + 1))).toBe(0);
      expect(verdict(bad, head)).toBe(1);
      expect(verdict(bad, revision(bad, { [gitStore]: "fix" }))).toBe(1);
      expect(verdict(bad, revision(bad, { ...repair, [gitStore]: "fix" }))).toBe(1);
      expect(verdict(bad, revision(bad, { ...repair, "docs/other.md": "mixed" }))).toBe(1);
      expect(verdict(bad, revision(bad, { [GRANTS_PATH]: "{}" }))).toBe(1);
      const grant = { issue: 1753, pr, head, evidenceBlob: "a".repeat(40) };
      expect(verdict(bad, revision(bad, { [GRANTS_PATH]: ledger([], [grant]) }), String(pr + 1))).toBe(1);
    });
  }, 30000);
  for (const [issue, file] of [[1753, "code/git"], [1790, "agent/sessions"], [1791, "code/projects"],
    [1792, "platform/usage"], [1788, "platform/machines"]] as const) {
    test(`#${issue} real surface: old base denies; independent sibling install admits only the reviewed PR/head`, () => {
      fixture(issue, ({ spec, head, initial, install, verdict, pr, revision }) => {
        expect(spec.path).toBe(`crates/ui-cpui/src/components/surfaces/${file}.rs`);
        expect(verdict(initial)).toBe(1);
        const base = install(head);
        expect(verdict(base)).toBe(0);
        expect(verdict(base, head, "")).toBe(1);
        expect(verdict(base, head, String(pr + 1))).toBe(1);
        expect(verdict(base, revision(head, { "shared.rs": "changed after review" }))).toBe(1);
      });
    });
  }
  test("malformed, stale, self-reviewed, expired and tampered records fail closed", () => {
    fixture(1753, ({ head, spec, install, verdict, evidencePath }) => {
      for (const bad of [{ reviewer: " Fixture-Author " }, { review: "" }, { verification: "" },
        { verification: { result: "failed", checks: "fixture", evidence: "fixture" } },
        { expiresAt: "2020-01-01T00:00:00.000Z" }, { expiresAt: "not a date" }, { decision: "pending" },
        { operation: "git.stage" }, { path: "code/*" }, { issue: 1790 }, { head: "a".repeat(40) }]) {
        expect(verdict(install(head, bad))).toBe(1);
      }
      for (const path of [spec.path, spec.contract, evidencePath, GRANTS_PATH]) {
        expect(verdict(install(head, {}, { [path]: "tampered" }))).toBe(1);
      }
      expect(verdict(install(head, {}, {}, true))).toBe(1);
    });
  }, 30000);
  test("each issue binds exactly the files its real PR changes, repository-relative", () => {
    // Mirrors the actual PR file lists verified on GitHub. The surface file
    // itself is checked separately; every other changed path must be a
    // declared companion, including files outside crates/ui-cpui/src/.
    const realPaths: Record<number, string[]> = {
      1753: ["crates/herdr-bridge/src/plugins.rs", "crates/herdr-bridge/tests/plugins.rs",
        "crates/herdr-bridge/src/client/session.rs",
        "crates/ui-cpui/src/app/git_tests.rs", "crates/ui-cpui/src/app/product.rs",
        "crates/ui-cpui/src/chrome/shell.rs", "crates/ui-cpui/src/plugins/code/git.rs",
        "crates/ui-cpui/src/plugins/surface_data.rs"],
      1790: ["crates/ui-cpui/src/chrome/shell.rs", "crates/ui-cpui/src/components/fields/input.rs",
        "crates/ui-cpui/src/plugins/agent/sessions.rs", "crates/ui-cpui/src/plugins/session_mutation.rs",
        "crates/ui-cpui/src/plugins/surface_data.rs"],
      1791: ["crates/ui-cpui/src/chrome/shell.rs", "crates/ui-cpui/src/host/bridge.rs",
        "crates/ui-cpui/src/plugins/code/projects.rs", "crates/ui-cpui/src/plugins/code/projects_panel.rs",
        "crates/ui-cpui/src/plugins/code/projects_panel_tests.rs", "crates/ui-cpui/src/plugins/surface_data.rs"],
      1792: ["crates/ui-cpui/Cargo.toml", "crates/ui-cpui/src/chrome/shell.rs",
        "crates/ui-cpui/src/components/fields/input.rs", "crates/ui-cpui/src/host/bridge.rs",
        "crates/ui-cpui/src/plugins/platform/usage.rs", "crates/ui-cpui/src/plugins/surface_data.rs",
        "crates/ui-cpui/src/plugins/usage_panel.rs"],
      1788: ["crates/ui-cpui/src/app/machines_tests.rs", "crates/ui-cpui/src/app/product.rs",
        "crates/ui-cpui/src/chrome/shell.rs", "crates/ui-cpui/src/host/bridge.rs",
        "crates/ui-cpui/src/plugins/surface_data.rs"],
    };
    expect(FEATURES.size).toBe(Object.keys(realPaths).length);
    for (const [issue, files] of Object.entries(realPaths)) {
      // The ceiling is exactly the real change set: nothing more, nothing less.
      expect(FEATURES.get(Number(issue))!.companions).toEqual(new Set(files));
    }
    // Shared wiring is bound per feature, never as a common pool: #1790 does
    // not get product.rs or the bridge, #1791 does not get product.rs.
    expect(FEATURES.get(1790)!.companions.has(source + "app/product.rs")).toBe(false);
    expect(FEATURES.get(1790)!.companions.has(source + "host/bridge.rs")).toBe(false);
    expect(FEATURES.get(1791)!.companions.has(source + "app/product.rs")).toBe(false);
    expect(FEATURES.get(1753)!.companions.has("crates/ui-cpui/Cargo.toml")).toBe(false);
    expect(FEATURES.get(1792)!.companions.has("crates/herdr-bridge/src/plugins.rs")).toBe(false);
  });
  test("a reviewed head may edit the real store and add a new companion but cannot mix unrelated files", () => {
    fixture(1753, ({ candidate, install, verdict, store }) => {
      const edits = { [gitStore]: `${store}\n// synthetic change\n`, [gitTests]: "fn fixture_test() {}\n" };
      const head = candidate(edits);
      expect(verdict(install(head), head)).toBe(0);
      for (const path of [source + "plugins/code/projects.rs", source + "app/git_tests.rs.bak", "web/src/AppShell.tsx", "docs/other.md",
        // Cross-feature dependencies are not authorized by another ticket's grant.
        "crates/ui-cpui/Cargo.toml", source + "plugins/platform/usage.rs", source + "plugins/usage_panel.rs",
        "crates/herdr-bridge/src/other.rs", source + "host/bridge.rs"]) {
        const mixed = candidate({ ...edits, [path]: "unrelated" });
        expect(verdict(install(mixed), mixed)).toBe(1);
      }
    });
  }, 30000);
  test("an assigned PR stays constrained even without a frozen edit; unrelated lower PRs remain ordinary", () => {
    fixture(1753, ({ initial, install, revision, verdict, pr }) => {
      const lower = revision(initial, { [source + "plugins/platform/usage.rs"]: "fn lower_fix() {}\n" });
      const base = install(lower);
      expect(verdict(base, lower)).toBe(1);
      expect(verdict(base, lower, String(pr + 1))).toBe(0);
      expect(verdict(initial, lower)).toBe(0);
    });
  });
  test("companion deletion, rename, copy, binary, empty, executable and symlink fail even for the assigned head", () => {
    fixture(1753, ({ candidate, install, verdict, store }) => {
      for (const files of [
        { [gitStore]: null }, { [gitStore]: null, [gitTests]: store }, { [gitTests]: store },
        { [gitStore]: "a\0b" }, { [gitStore]: "" }, { [gitTests]: "a\0b" },
        { [gitStore]: { mode: "100755", body: store } },
        { [gitTests]: { mode: "120000", body: "../plugins/code/git.rs" } },
      ]) {
        const head = candidate(files);
        expect(verdict(install(head), head)).toBe(1);
      }
    });
  }, 30000);
  test("base drift expires review only for permitted companions the PR leaves untouched", () => {
    fixture(1753, ({ head, candidate, install, verdict, store }) => {
      const shell = source + "chrome/shell.rs";
      const bridge = "crates/herdr-bridge/src/plugins.rs";
      // gitStore exists at the merge base; leaving it unedited makes it a
      // drift-tracked dependency: modification, deletion, addition and mode
      // changes on the base all require fresh review.
      const partial = candidate({ [gitTests]: "fn test() {}\n" });
      for (const drift of [{ [gitStore]: "base changed" }, { [gitStore]: null },
        { [gitStore]: { mode: "100755", body: store } }, { [shell]: "base added" }, { [bridge]: "base added" }]) {
        expect(verdict(install(partial, {}, drift), partial)).toBe(1);
      }
      // Base changes to files the PR itself edits are reconciled by the
      // integrator at merge time, not by gate expiry; changes outside the
      // companion ceiling are unrelated and never expire the review.
      const edited = candidate({ [gitStore]: `${store}\n// edit\n`, [gitTests]: "fn test() {}\n" });
      const drifted = install(edited, {}, {
        [gitStore]: "base changed", [gitTests]: "base added",
        [source + "plugins/platform/usage.rs"]: "unrelated", "docs/other.md": "unrelated",
      });
      expect(verdict(drifted, edited)).toBe(0);
      // A head that edits every companion has no untouched dependencies left.
      const full = candidate({
        [gitStore]: `${store}\n// edit\n`, [gitTests]: "fn test() {}\n", [shell]: "// shell\n",
        [source + "plugins/surface_data.rs"]: "// data\n", [source + "app/product.rs"]: "// app\n",
        [bridge]: "// bridge\n", ["crates/herdr-bridge/tests/plugins.rs"]: "// bridge test\n",
      });
      const base = install(full, {}, { [shell]: "merged elsewhere", [bridge]: "merged elsewhere" });
      expect(verdict(base, full)).toBe(0);
      // The default head edits only the surface, so gitStore stays an
      // untouched companion and its base-side change still expires review.
      expect(verdict(install(head, {}, { [gitStore]: "dependency changed" }), head)).toBe(1);
    });
  }, 30000);
  test("two features integrate sequentially: a merged sibling does not expire the next grant", () => {
    fixture(1791, ({ candidate, install, verdict, revision }) => {
      // #1797's real change set: every declared companion is edited, so the
      // reviewed head carries no untouched dependency for base drift to hit.
      const projects = [
        source + "plugins/code/projects.rs", source + "plugins/code/projects_panel.rs",
        source + "plugins/code/projects_panel_tests.rs", source + "chrome/shell.rs",
        source + "host/bridge.rs", source + "plugins/surface_data.rs",
      ];
      const files = Object.fromEntries(projects.map((p) => [p, `// ${p}\n`]));
      const headB = candidate(files);
      const baseB = install(headB);
      // Simulate #1753 (or any sibling) landing first: shared wiring files it
      // also edits change on the trusted base, plus files outside #1791's
      // ceiling. None of these are untouched #1791 companions.
      const afterA = revision(baseB, {
        [source + "chrome/shell.rs"]: "// merged sibling shell\n",
        [source + "plugins/surface_data.rs"]: "// merged sibling data\n",
        [source + "app/product.rs"]: "// sibling product\n",
        [gitStore]: "// sibling git plugin\n", "crates/herdr-bridge/src/plugins.rs": "// sibling bridge\n",
        [source + "plugins/platform/usage.rs"]: "// unrelated feature\n",
      });
      expect(verdict(afterA, headB)).toBe(0);
      // An untouched permitted companion still expires: drop the bridge edit
      // from the head, then change that file on the base.
      const rest = { ...files };
      delete rest[source + "host/bridge.rs"];
      const partialB = candidate(rest);
      const baseP = install(partialB, {}, { [source + "host/bridge.rs"]: "// base-side bridge change\n" });
      expect(verdict(baseP, partialB)).toBe(1);
    });
  }, 30000);
  test("even a matching head cannot combine product and permission, checker, layer evidence or other surfaces", () => {
    fixture(1753, ({ candidate, install, verdict, spec, evidencePath, initial, revision }) => {
      for (const path of [GRANTS_PATH, evidencePath, STATE_PATH, "scripts/scope/check-cpui.ts", "scripts/scope/recheck-cpui.ts",
        "docs/design/evidence/1014_window_smoke_darwin_arm64.json", spec.contract, FEATURES.get(1790)!.path,
        "crates/ui-cpui/src/components/worktrees_surface.rs", "crates/ui-cpui/src/components/surfaces/new.rs"]) {
        const head = candidate({ [path]: path === STATE_PATH ? JSON.stringify(contract(), null, 2) : "changed" });
        expect(verdict(install(head), head)).toBe(1);
      }
      const self = candidate({ [GRANTS_PATH]: "self-assignment" });
      expect(verdict(initial, self)).toBe(1);
      const wrong = revision(initial, { "crates/ui-cpui/src/components/worktrees_surface.rs": "wrong surface" });
      expect(verdict(install(wrong), wrong)).toBe(1);
      const lower = revision(initial, { "crates/ui-cpui/src/plugins/code/git.rs": "lower" });
      expect(verdict(initial, lower)).toBe(0);
      expect(verdict(initial, revision(lower, { [GRANTS_PATH]: "{}" }))).toBe(1);
    });
  }, 30000);
  test("both sides of moves, copies out, deletion, mode, binary and symlink are not text edits", () => {
    fixture(1753, ({ initial, revision, install, verdict, spec, surface }) => {
      for (const files of [
        { [spec.path]: null }, { [spec.path]: null, "moved.rs": surface },
        { "original.rs": null, [spec.path]: "fn original() {}\n" },
        { [spec.path]: "fn original() {}\n" },
        { "original.rs": null, "crates/ui-cpui/src/components/surfaces/moved.rs": "fn original() {}\n" },
        { "copy.rs": surface }, { "copy.rs": surface + "\n// more\n" }, { "original.rs": surface },
        { [spec.path]: "a\0b" }, { [spec.path]: { mode: "100755", body: surface } },
        { [spec.path]: { mode: "120000", body: "other.rs" } },
        { "alias.rs": { mode: "120000", body: spec.path } },
      ]) {
        const head = revision(initial, files);
        expect(verdict(install(head), head)).toBe(1);
      }
    });
  }, 30000);
  test("offline recheck visits both REST pages and distinguishes denials from publication failures", () => {
    fixture(1753, ({ dir, env, initial, head, install, pr }) => {
      const scripts = join(dir, "scripts/scope");
      mkdirSync(scripts, { recursive: true });
      writeFileSync(join(scripts, "check-cpui.ts"), readFileSync(join(import.meta.dir, "check-cpui.ts")));
      // Stub only GitHub I/O. No remote or service credentials are required.
      writeFileSync(join(dir, "gh"), `#!/bin/sh
if [ "$*" = "api --paginate --slurp repos/fixture/repo/pulls?state=open&base=release-0-10-7&per_page=100" ]; then
  echo "fixture: client update available" >&2
  echo "$PAGES"
elif [ "$1" = api ] && [ "$2" = repos/fixture/repo/check-runs ] && [ "$4" = POST ]; then
  if [ "$FAIL_FIRST" = yes ] && [ ! -f published ]; then
    touch published
    exit 1
  fi
  cat "$6" >> published
  echo >> published
  exit 0
else exit 1; fi
`, { mode: 0o755 });
      writeFileSync(join(dir, "git"), `#!/bin/sh
if [ "$1" = fetch ]; then exit 0; fi
if [ "$2" = FETCH_HEAD ]; then echo "fixture: git warning" >&2; echo ${head}; exit 0; fi
exec "${Bun.which("git")}" "$@"
`, { mode: 0o755 });
      const base = install(head);
      const pull = (number: number, ref: string, sha = head) => ({ number, head: { ref, sha }, draft: true });
      const recheck = (trusted: string, firstHead = head, failFirst = false) => {
        const pages = [[pull(pr + 1, "other", firstHead), pull(pr + 2, "release-0-10-6")], [pull(pr, "untrusted")]];
        const published = join(dir, "published");
        rmSync(published, { force: true });
        const result = Bun.spawnSync([process.execPath, join(import.meta.dir, "recheck-cpui.ts"), "release-0-10-7", trusted, "fixture/repo"], {
          cwd: dir, stdout: "pipe", stderr: "pipe",
          env: { ...env, PATH: `${dir}:${env.PATH}`, PR_NUMBER: "wrong", RUNNER_TEMP: dir, GH_TOKEN: "fixture",
            PAGES: JSON.stringify(pages), FAIL_FIRST: failFirst ? "yes" : "no" },
        });
        const posts = readFileSync(published, "utf8").trim().split("\n").map((line) => JSON.parse(line));
        expect(posts.at(-1).output.summary).toContain(`PR #${pr} (untrusted, draft)`);
        expect(posts.at(-1).output.summary).toContain(`base=${trusted} head=${head}`);
        return { code: result.exitCode, error: result.stderr.toString(), conclusions: posts.map((p) => p.conclusion) };
      };
      expect(recheck(initial)).toMatchObject({ code: 0, conclusions: ["failure", "failure"] });
      expect(recheck(base)).toMatchObject({ code: 0, conclusions: ["failure", "success"] });
      for (const failure of [recheck(base, head, true), recheck(base, "bad-sha")]) {
        expect(failure).toMatchObject({ code: 1, conclusions: ["success"] });
        expect(failure.error).toContain("1 check run(s) not published");
      }
    });
  }, 30000);
});

describe("CPUI freeze scope", () => {
  test("canonical state is explicit and L1b is not established", () => {
    expect(validateState(state())).toEqual([]);
    expect(state().layers.L1b?.status).toBe("reacceptance-required");
  });
  // 2026-12-18 contract revision: exact-hunk approvals are retired for
  // admitted development scope; the gate is a frozen-path guard plus
  // layer-state integrity checks.
  test("ordinary protected-path changes pass without any approval records", () => {
    const base = contract();
    expect(check(base, base, [change(layoutHunk)])).toEqual([]);
    expect(check(base, base, [change("@@\n+anything();\n", "crates/ui-cpui/src/new_surface.rs")])).toEqual([]);
    expect(check(base, base, [change("@@\n+width as usize\n", "vendor/cpui/src/lib.rs")])).toEqual([]);
    expect(check(base, base, [change("@@\n+SecretsSurface::ui(ui);\n")])).toEqual([]);
  });
  test("binary, mode-only and product-input changes are ordinary diffs now", () => {
    const base = contract();
    expect(check(base, base, [{ ...change(layoutHunk), binary: true }])).toEqual([]);
    expect(check(base, base, [{ ...change(layoutHunk), hunks: [] }])).toEqual([]);
    expect(check(base, base, [binaryChange("crates/ui-cpui/src/theme/surface-grain.png", { productInput: true })])).toEqual([]);
    const genChange: Change = { ...change("@@\n-old\n+new\n", "scripts/icons/gen-lucide.ts") };
    expect(check(base, base, [genChange])).toEqual([]);
  });
  test("frozen L4 surface paths fail closed for any change kind", () => {
    const base = contract();
    for (const path of [
      "crates/ui-cpui/src/components/surfaces/agent/sessions.rs",
      "crates/ui-cpui/src/components/surfaces/platform/machines.rs",
      "crates/ui-cpui/src/components/worktrees_surface.rs",
    ]) {
      const errs = check(base, base, [change("@@\n+anything();\n", path)]).join();
      expect(errs).toContain("FROZEN_SCOPE");
      expect(errs).toContain(path);
    }
    // Deletions and binary changes under frozen scope fail the same way.
    expect(check(base, base, [{ ...change(layoutHunk), path: "crates/ui-cpui/src/components/surfaces/code/git.rs", headBlob: null }]).join()).toContain("FROZEN_SCOPE");
    expect(check(base, base, [binaryChange("crates/ui-cpui/src/components/surfaces/x.png")]).join()).toContain("FROZEN_SCOPE");
  });
  test("plugins data stores stay admitted L1b development scope", () => {
    const base = contract();
    for (const path of [
      "crates/ui-cpui/src/plugins/agent/controls.rs",
      "crates/ui-cpui/src/plugins/surface_data.rs",
      "crates/ui-cpui/src/plugins/code/git.rs",
    ]) {
      expect(check(base, base, [change("@@\n+store_sync();\n", path)])).toEqual([]);
    }
  });
  test("non-frozen docs and ledger-adjacent paths are unaffected", () => {
    const base = contract();
    expect(check(base, base, [change("@@\n+Documentation\n", "docs/design/ux/app-shell.md")])).toEqual([]);
    expect(check(base, base, [change("@@\n+x\n", "docs/migration/cpui/layer-state.json")])).toEqual([]);
  });
  test("ledger diffs, old PASS and fabricated acceptance do not unfreeze", () => {
    const base = contract();
    const head = state();
    head.layers.L0 = { status: "partial", issue: 908, evidence: [] };
    head.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    head.layers.L1b = { status: "accepted", issue: 1015, evidence: [{ path: "docs/migration/ledger/port.json", sha256: "b".repeat(64) }] };
    const errors = check(base, head, []);
    expect(errors.join()).toContain("SELF_ACCEPTANCE");
    expect(errors.join()).toContain("STATE_DEPENDENCY");
  });
  test("a trusted acceptance record authorizes exactly its recorded transition", () => {
    const base = contract();
    const contractContent = "L0 evaluator contract";
    const evidenceContent = "L0 review evidence";
    const evidence = { path: "docs/migration/evidence/l0.json", sha256: digest(evidenceContent) };
    base.acceptance = [{
      layer: "L0", fromStatus: "partial", toStatus: "accepted",
      contract: { path: "docs/migration/l0-contract.md", sha256: digest(contractContent) },
      evidence: [evidence],
      review: { reviewer: "independent-reviewer", date: "2026-12-20", pr: 1500 },
    }];
    const head = state();
    head.acceptance = base.acceptance;
    head.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    head.layers.L0 = { status: "accepted", issue: head.layers.L0!.issue, evidence: [evidence] };
    const contents: Record<string, string> = {
      "docs/migration/l0-contract.md": contractContent,
      "docs/migration/evidence/l0.json": evidenceContent,
    };
    const read = (p: string) => { if (!(p in contents)) throw new Error("absent"); return contents[p]!; };
    expect(checkChanges(base, head, [], { readTrusted: read, readHead: read })).toEqual([]);
    // The same record does not authorize a different target status.
    const other = state();
    other.acceptance = base.acceptance;
    other.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    other.layers.L0 = { status: "frozen", issue: other.layers.L0!.issue, evidence: [] };
    expect(checkChanges(base, other, [], { readTrusted: read, readHead: read }).join()).toContain("SELF_ACCEPTANCE");
    // Nor a transition of a different layer.
    const otherLayer = state();
    otherLayer.acceptance = base.acceptance;
    otherLayer.layers.L0 = { status: "partial", issue: 908, evidence: [] };
    otherLayer.layers.L1a = { status: "accepted", issue: otherLayer.layers.L1a!.issue, evidence: [evidence] };
    expect(checkChanges(base, otherLayer, [], { readTrusted: read, readHead: read }).join()).toContain("SELF_ACCEPTANCE");
  });
  test("acceptance records cannot self-authorize: candidate-side records are not consulted", () => {
    const base = contract();
    const head = state();
    head.acceptance = [{
      layer: "L0", fromStatus: "partial", toStatus: "accepted",
      contract: { path: "docs/migration/l0-contract.md", sha256: digest("x") },
      evidence: [{ path: "docs/migration/evidence/l0.json", sha256: digest("y") }],
      review: { reviewer: "self", date: "2026-12-20", pr: 1499 },
    }];
    head.layers.L0 = { status: "accepted", issue: head.layers.L0!.issue, evidence: head.acceptance[0]!.evidence };
    expect(check(base, head, []).join()).toContain("SELF_ACCEPTANCE");
  });
  test("acceptance review basis drift and undeclared evidence fail closed", () => {
    const base = contract();
    const contractContent = "L0 evaluator contract";
    const evidenceContent = "L0 review evidence";
    const evidence = { path: "docs/migration/evidence/l0.json", sha256: digest(evidenceContent) };
    base.acceptance = [{
      layer: "L0", fromStatus: "partial", toStatus: "accepted",
      contract: { path: "docs/migration/l0-contract.md", sha256: digest(contractContent) },
      evidence: [evidence],
      review: { reviewer: "independent-reviewer", date: "2026-12-20", pr: 1500 },
    }];
    const head = state();
    head.acceptance = base.acceptance;
    head.layers.L0 = { status: "accepted", issue: head.layers.L0!.issue, evidence: [evidence] };
    const trustedContents: Record<string, string> = { "docs/migration/l0-contract.md": "drifted contract", "docs/migration/evidence/l0.json": evidenceContent };
    const headContents: Record<string, string> = { "docs/migration/l0-contract.md": contractContent, "docs/migration/evidence/l0.json": evidenceContent };
    const readT = (p: string) => { if (!(p in trustedContents)) throw new Error("absent"); return trustedContents[p]!; };
    const readH = (p: string) => { if (!(p in headContents)) throw new Error("absent"); return headContents[p]!; };
    expect(checkChanges(base, head, [], { readTrusted: readT, readHead: readH }).join()).toContain("ACCEPTANCE_CONTRACT_DRIFT");
    // Transition that drops the reviewed evidence from the layer entry.
    const bare = state();
    bare.acceptance = base.acceptance;
    bare.layers.L0 = { status: "accepted", issue: bare.layers.L0!.issue, evidence: [{ path: "docs/migration/other.json", sha256: digest("other") }] };
    const headContents2: Record<string, string> = { ...headContents, "docs/migration/other.json": "other" };
    const readH2 = (p: string) => { if (!(p in headContents2)) throw new Error("absent"); return headContents2[p]!; };
    const errs = checkChanges(base, bare, [], { readTrusted: readH, readHead: readH2 }).join();
    expect(errs).toContain("ACCEPTANCE_EVIDENCE");
  });
  test("a transition cannot swap the reviewed contract at the head (#1453)", () => {
    const base = contract();
    const contractContent = "L0 evaluator contract";
    const evidence = { path: "docs/migration/evidence/l0.json", sha256: digest("evidence") };
    base.acceptance = [{
      layer: "L0", fromStatus: "partial", toStatus: "accepted",
      contract: { path: "docs/migration/l0-contract.md", sha256: digest(contractContent) },
      evidence: [evidence],
      review: { reviewer: "independent-reviewer", date: "2026-12-20", pr: 1500 },
    }];
    const head = state();
    head.acceptance = base.acceptance;
    head.layers.L0 = { status: "accepted", issue: head.layers.L0!.issue, evidence: [evidence] };
    const trustedContents: Record<string, string> = {
      "docs/migration/l0-contract.md": contractContent,
      "docs/migration/evidence/l0.json": "evidence",
    };
    const readT = (p: string) => { if (!(p in trustedContents)) throw new Error("absent"); return trustedContents[p]!; };
    // The transition PR keeps the reviewed evidence but mutates the
    // contract document — contract docs are not protected hunks, so
    // only head-content verification can catch the swap.
    const headContents = { ...trustedContents, "docs/migration/l0-contract.md": "mutated contract" };
    const readH = (p: string) => { if (!(p in headContents)) throw new Error("absent"); return headContents[p]!; };
    expect(checkChanges(base, head, [], { readTrusted: readT, readHead: readH }).join()).toContain("ACCEPTANCE_CONTRACT_DRIFT");
  });
  test("an accepted layer cannot swap its review basis via an evidence update (#1453)", () => {
    const base = contract();
    const l0issue = base.layers.L0!.issue;
    const trustedEvidence = { path: "docs/migration/evidence/l0.json", sha256: digest("reviewed evidence") };
    const unrelated = { path: "docs/migration/unrelated.md", sha256: digest("unrelated") };
    base.layers.L0 = { status: "accepted", issue: l0issue, evidence: [trustedEvidence] };
    const head = state();
    head.acceptance = [];
    head.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    head.layers.L0 = { status: "accepted", issue: l0issue, evidence: [unrelated] };
    const readH = (p: string) => ({ "docs/migration/unrelated.md": "unrelated" } as Record<string, string>)[p] ?? (() => { throw new Error("absent"); })();
    expect(checkChanges(base, head, [], { readHead: readH }).join()).toContain("ACCEPTANCE_EVIDENCE");
    // Keeping the trusted artifact and appending a new one is a
    // legitimate evidence update and passes.
    const extended = state();
    extended.acceptance = [];
    extended.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    extended.layers.L0 = { status: "accepted", issue: l0issue, evidence: [trustedEvidence, unrelated] };
    const readH2 = (p: string) => ({ "docs/migration/evidence/l0.json": "reviewed evidence", "docs/migration/unrelated.md": "unrelated" } as Record<string, string>)[p] ?? (() => { throw new Error("absent"); })();
    expect(checkChanges(base, extended, [], { readHead: readH2 })).toEqual([]);
  });
  test("a candidate cannot modify or remove a trusted acceptance record (#1453)", () => {
    const base = contract();
    const rec = {
      layer: "L0", fromStatus: "partial", toStatus: "accepted",
      contract: { path: "docs/migration/l0-contract.md", sha256: digest("contract") },
      evidence: [{ path: "docs/migration/evidence/l0.json", sha256: digest("evidence") }],
      review: { reviewer: "independent-reviewer", date: "2026-12-20", pr: 1500 },
    };
    base.acceptance = [rec];
    const dropped = state();
    dropped.acceptance = [];
    expect(check(base, dropped, []).join()).toContain("ACCEPTANCE_TAMPER");
    // Same-(layer, from, to) replacement is the documented re-review
    // path: it is not tampering, though the replacement record still
    // faces install verification like any candidate proposal.
    const reReview = state();
    reReview.acceptance = [{ ...rec, review: { ...rec.review, reviewer: "second-reviewer", note: "re-review after evidence drift" } }];
    expect(check(base, reReview, []).join()).not.toContain("ACCEPTANCE_TAMPER");
    // Removing the record while keeping an unrelated one is tampering.
    const swapped = state();
    swapped.acceptance = [{ ...rec, layer: "L1a" }];
    expect(check(base, swapped, []).join()).toContain("ACCEPTANCE_TAMPER");
    // Appending a new proposal keeps the trusted record verbatim.
    const appended = state();
    appended.acceptance = [rec, { ...rec, layer: "L1a" }];
    expect(check(base, appended, []).join()).not.toContain("ACCEPTANCE_TAMPER");
  });
  test("evidence-only layer updates verify artifacts at the candidate head", () => {
    const base = contract();
    const head = state();
    head.acceptance = [];
    head.layers.L0 = { status: "partial", issue: 908, evidence: [] };
    head.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    const evidence = { path: "docs/migration/evidence/l1c.json", sha256: digest("l1c evidence") };
    head.layers.L1c = { status: "partial", issue: head.layers.L1c!.issue, evidence: [evidence] };
    const readH = (p: string) => (p === evidence.path ? "l1c evidence" : (() => { throw new Error("absent"); })());
    expect(checkChanges(base, head, [], { readHead: readH })).toEqual([]);
    expect(checkChanges(base, head, [], { readHead: () => { throw new Error("absent"); } }).join()).toContain("STATE_EVIDENCE");
    // Issue ownership never moves without a record.
    const moved = state();
    moved.layers.L1c = { status: "partial", issue: 9999, evidence: [] };
    expect(check(base, moved, []).join()).toContain("SELF_ACCEPTANCE");
  });
  test("candidate-installed acceptance records verify pinned content at the head", () => {
    const base = contract();
    const head = state();
    const rec = {
      layer: "L0", fromStatus: "partial", toStatus: "accepted",
      contract: { path: "docs/migration/l0-contract.md", sha256: digest("contract") },
      evidence: [{ path: "docs/migration/evidence/l0.json", sha256: digest("evidence") }],
      review: { reviewer: "independent-reviewer", date: "2026-12-20", pr: 1500 },
    };
    head.acceptance = [rec];
    head.layers.L0 = { status: "partial", issue: 908, evidence: [] };
    head.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    // Layers unchanged: the record is only a proposal, but its pinned
    // content must exist at the candidate head.
    const readH = (p: string) => ({ "docs/migration/l0-contract.md": "contract", "docs/migration/evidence/l0.json": "evidence" } as Record<string, string>)[p] ?? (() => { throw new Error("absent"); })();
    expect(checkChanges(base, head, [], { readHead: readH })).toEqual([]);
    expect(checkChanges(base, head, [], { readHead: () => { throw new Error("absent"); } }).join()).toContain("ACCEPTANCE_EVIDENCE");
    const drifted = { ...rec, contract: { path: "docs/migration/l0-contract.md", sha256: digest("other") } };
    head.acceptance = [drifted];
    expect(checkChanges(base, head, [], { readHead: readH }).join()).toContain("ACCEPTANCE_EVIDENCE");
    // Candidate-installed records must name their install PR (#1453);
    // records inherited verbatim from the trusted base are exempt.
    head.acceptance = [{ ...rec, review: { reviewer: "independent-reviewer", date: "2026-12-20" } }];
    expect(checkChanges(base, head, [], { readHead: readH }).join()).toContain("ACCEPTANCE_REVIEW_PR");
  });
  test("acceptance record shape is validated", () => {
    const s = state();
    s.acceptance = [{
      layer: "L0", fromStatus: "partial", toStatus: "accepted",
      contract: { path: "docs/x.md", sha256: "not-a-hash" },
      evidence: [],
      review: { reviewer: "", date: "2026-12-20" },
    } as never];
    expect(validateState(s).join()).toContain("STATE_ACCEPTANCE");
    const dup = state();
    const rec = { layer: "L0", fromStatus: "partial", toStatus: "accepted", contract: { path: "docs/x.md", sha256: "a".repeat(64) }, evidence: [{ path: "docs/y.json", sha256: "b".repeat(64) }], review: { reviewer: "r", date: "2026-12-20", pr: 1500 } };
    dup.acceptance = [rec, { ...rec }];
    expect(validateState(dup).join()).toContain("STATE_ACCEPTANCE");
    // review.pr stays schema-optional so records trusted before the
    // #1453 requirement remain valid; checkChanges requires it on
    // candidate-installed records instead (see the install-verification
    // test below).
    const noPr = state();
    noPr.acceptance = [{ ...rec, review: { reviewer: "r", date: "2026-12-20" } } as never];
    expect(validateState(noPr)).toEqual([]);
  });
  test("non-CPUI documentation changes do not require code classification", () => {
    const base = contract();
    expect(check(base, base, [change("@@\n+Documentation\n", "docs/design/ux/app-shell.md")])).toEqual([]);
  });
  test("L2-L5 cannot leave frozen while the L1 foundation is unaccepted", () => {
    const s = state();
    s.layers.L2 = { status: "partial", issue: 908, evidence: [] };
    expect(validateState(s).join()).toContain("STATE_PREMATURE");
  });
  test("a state-introducing diff cannot declare acceptance (bootstrap)", () => {
    const s = state();
    s.layers.L0 = { status: "accepted", issue: 908, evidence: [{ path: "docs/migration/ledger/port.json", sha256: "c".repeat(64) }] };
    expect(validateState(s).join()).toEqual("");
    expect(validateState(s, { bootstrap: true }).join()).toContain("BOOTSTRAP_ACCEPTANCE");
  });
  test("preserved quarantine heads must be full SHAs", () => {
    const s = state();
    s.quarantine = { ...s.quarantine, preservedHeads: ["5bc3f665"] };
    expect(validateState(s).join()).toContain("STATE_QUARANTINE");
  });
  test("binary and asset changes anywhere outside frozen scope are ordinary diffs", () => {
    const base = contract();
    expect(check(base, base, [binaryChange("crates/ui-cpui/src/theme/surface-grain.png", { productInput: true })])).toEqual([]);
    expect(check(base, base, [binaryChange("assets/cpui/unreferenced.bin")])).toEqual([]);
    expect(check(base, base, [binaryChange("docs/design/evidence/shell-matrix/x/cpui/y.webp")])).toEqual([]);
    expect(check(base, base, [binaryChange("crates/ui-cpui/assets/surface-grain.png")])).toEqual([]);
  });
  // #1144: install must preserve independent candidates' approvals
  // instead of replacing the whole arrays on every install.
  describe("install merge (#1144)", () => {
    const prov = (head: string): InstallProvenance => ({ base: "1".repeat(40), head: head.repeat(1).padEnd(40, "0").slice(0, 40), mergeBase: "2".repeat(40) });
    const headA = prov("a").head, headB = prov("b").head;
    const mkApproval = (hunk: string, provenance?: InstallProvenance): Approval => ({
      path: "crates/ui-cpui/src/chrome/shell.rs", baseBlob: "a".repeat(40), hunkSha256: digest(hunk),
      category: "canonical-layout", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
      reason: "reviewed", ...(provenance ? { provenance } : {}),
    });
    const batch = (approvals: Approval[], inputs: ProductInput[] = []): { scopeApprovals: Approval[]; contentApprovals: ContentApproval[]; productInputs: ProductInput[] } =>
      ({ scopeApprovals: approvals.map(({ provenance: _p, ...a }) => a), contentApprovals: [], productInputs: inputs });

    test("an install preserves another candidate's approvals", () => {
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk, prov(headA))];
      const { state: next, errors } = mergeInstallations(s, batch([mkApproval("@@\n+x\n")]), prov(headB));
      expect(errors).toEqual([]);
      expect(next.scopeApprovals).toHaveLength(2);
      expect(next.scopeApprovals.filter((a) => a.provenance?.head === headA)).toHaveLength(1);
      expect(next.scopeApprovals.filter((a) => a.provenance?.head === headB)).toHaveLength(1);
    });
    test("reinstalling the same candidate replaces only its own records", () => {
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk, prov(headA)), mkApproval("@@\n+stale\n", prov(headA))];
      s.productInputs = [{ path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest(canonical) }], provenance: prov(headA) }];
      const { state: next, errors } = mergeInstallations(s, batch([mkApproval(layoutHunk)]), prov(headA));
      expect(errors).toEqual([]);
      expect(next.scopeApprovals).toHaveLength(1);
      expect(next.scopeApprovals[0]!.hunkSha256).toBe(digest(layoutHunk));
      expect(next.scopeApprovals[0]!.provenance?.head).toBe(headA);
    });
    test("legacy approvals without provenance are always kept", () => {
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk)];
      const { state: next, errors } = mergeInstallations(s, batch([mkApproval("@@\n+y\n")]), prov(headB));
      expect(errors).toEqual([]);
      expect(next.scopeApprovals).toHaveLength(2);
      expect(next.scopeApprovals.some((a) => a.provenance === undefined)).toBe(true);
    });
    test("identical re-registration is an idempotent no-op preserving provenance", () => {
      // #1144 2026-12-12 regression: every scope-state proposal re-presents
      // the standing DECLARED_INPUTS; an unrelated candidate's install
      // must not inherit or overwrite the standing record's provenance.
      const s = contract();
      const standing: ProductInput = { path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest(canonical) }], provenance: prov(headA) };
      s.productInputs = [standing, { path: "scripts/b.ts", reason: "other candidate", canonical: [{ path: canonicalPath, sha256: digest("b") }], provenance: prov("c") }];
      const { state: next, errors } = mergeInstallations(s, batch([], [
        { path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] },
        { path: "scripts/new.ts", reason: "fresh", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] },
      ]), prov(headB));
      expect(errors).toEqual([]);
      expect(next.productInputs!.map((p) => p.path).sort()).toEqual(["scripts/b.ts", "scripts/icons/gen-lucide.ts", "scripts/new.ts"]);
      // Standing record byte-identical: provenance still belongs to headA.
      expect(next.productInputs!.find((p) => p.path === "scripts/icons/gen-lucide.ts")).toEqual(standing);
      expect(next.productInputs!.find((p) => p.path === "scripts/b.ts")!.provenance?.head).toBe(prov("c").head);
      expect(next.productInputs!.find((p) => p.path === "scripts/new.ts")!.provenance?.head).toBe(headB);
      // The stored record carries no batch marker.
      expect(next.productInputs!.every((p) => p.replace === undefined)).toBe(true);
    });
    test("same-candidate re-registration also preserves the standing record", () => {
      const s = contract();
      const standing: ProductInput = { path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest(canonical) }], provenance: prov(headA) };
      s.productInputs = [standing];
      const { state: next, errors } = mergeInstallations(s, batch([], [
        { path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] },
      ]), prov(headA));
      expect(errors).toEqual([]);
      expect(next.productInputs).toEqual([standing]);
    });
    test("differing re-registration fails closed without an explicit replace", () => {
      const s = contract();
      s.productInputs = [
        { path: "scripts/a.ts", reason: "old", canonical: [{ path: canonicalPath, sha256: digest("old") }], provenance: prov(headA) },
        { path: "scripts/b.ts", reason: "other candidate", canonical: [{ path: canonicalPath, sha256: digest(canonical) }], provenance: prov("c") },
      ];
      const { state: next, errors } = mergeInstallations(s, batch([], [
        { path: "scripts/a.ts", reason: "new", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] },
      ]), prov(headB));
      expect(errors.join()).toContain("INSTALL_CONFLICT");
      expect(errors.join()).toContain("scripts/a.ts");
      // Fail closed: the conflicting record keeps its standing content.
      expect(next.productInputs!.find((p) => p.path === "scripts/a.ts")!.reason).toBe("old");
      expect(next.productInputs!.find((p) => p.path === "scripts/a.ts")!.provenance?.head).toBe(headA);
      expect(next.productInputs!.find((p) => p.path === "scripts/b.ts")!.provenance?.head).toBe(prov("c").head);
    });
    test("canonical drift on a standing registration requires reviewed replace", () => {
      const s = contract();
      s.productInputs = [{ path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest("stale") }], provenance: prov(headA) }];
      const drifted = { path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] };
      // No marker → conflict.
      expect(mergeInstallations(s, batch([], [drifted]), prov(headB)).errors.join()).toContain("INSTALL_CONFLICT");
      // Explicit reviewer-marked replace → standing record updated.
      const { state: next, errors } = mergeInstallations(s, batch([], [{ ...drifted, replace: true }]), prov(headB));
      expect(errors).toEqual([]);
      expect(next.productInputs![0]!.canonical[0]!.sha256).toBe(digest(canonical));
      expect(next.productInputs![0]!.provenance?.head).toBe(headB);
      expect(next.productInputs![0]!.replace).toBeUndefined();
    });
    test("a state record smuggling the batch-only replace marker is invalid", () => {
      const s = contract();
      s.productInputs = [{ path: "scripts/a.ts", reason: "a", canonical: [{ path: canonicalPath, sha256: digest("a") }], replace: true } as ProductInput];
      expect(validateState(s).join()).toContain("STATE_INPUTS");
    });
    test("real standing registration survives an unrelated candidate's identical re-presentation", () => {
      // Fixture: the committed contract's actual productInputs (the
      // gen-lucide.ts standing registration). Replaying the exact
      // registration an unrelated scope-state proposal emits must be a
      // byte-identical no-op — the #1144 provenance-overwrite defect.
      const s = state();
      const before = JSON.stringify(s.productInputs);
      const replay = (s.productInputs ?? []).map(({ provenance: _p, replace: _r, ...content }) => content);
      const { state: next, errors } = mergeInstallations(s, { scopeApprovals: [], contentApprovals: [], productInputs: replay }, prov(headB));
      expect(errors).toEqual([]);
      expect(JSON.stringify(next.productInputs)).toBe(before);
      // And the gate still passes for an unrelated state-only diff.
      expect(checkChanges(next, next, [change("@@\n+docs\n", "docs/design/x.md")])).toEqual([]);
    });
    test("same-key approvals with differing reviewed content fail closed", () => {
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk, prov(headA))];
      const conflicting = { ...mkApproval(layoutHunk), category: "foundation" as const };
      const { errors } = mergeInstallations(s, batch([conflicting]), prov(headB));
      expect(errors.join()).toContain("INSTALL_CONFLICT");
    });
    test("identical duplicate keys dedupe deterministically", () => {
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk, prov(headA))];
      const { state: next, errors } = mergeInstallations(s, batch([mkApproval(layoutHunk)]), prov(headB));
      expect(errors).toEqual([]);
      expect(next.scopeApprovals).toHaveLength(1);
    });
    test("unowned legacy approval is not converted to candidate-owned on identical install", () => {
      // #1144 2026-12-13 review counterexample: an unowned record has an
      // independent legacy review basis. Installing identical reviewed
      // content must not stamp this candidate's provenance onto it —
      // otherwise the candidate's later revoke deletes an approval the
      // legacy review still justifies.
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk)];
      const { state: next, errors } = mergeInstallations(s, batch([mkApproval(layoutHunk)]), prov(headB));
      expect(errors).toEqual([]);
      expect(next.scopeApprovals).toHaveLength(1);
      expect(next.scopeApprovals[0]!.provenance).toBeUndefined();
      expect(next.scopeApprovals[0]!.uses).toBeUndefined();
      // install -> revoke order: the candidate's revoke cannot consume
      // the unowned approval.
      const { state: revoked } = revokeInstallations(next, { head: headB });
      expect(revoked.scopeApprovals).toHaveLength(1);
      expect(revoked.scopeApprovals[0]!.provenance).toBeUndefined();
    });
    test("unowned duplicate wins over an owned record for the same key", () => {
      // Reverse order: state already holds both an unowned legacy
      // record and a candidate-owned record for identical content.
      // The merged record must stay unowned so the legacy review basis
      // survives every candidate revoke.
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk, prov(headA)), mkApproval(layoutHunk)];
      const { state: next, errors } = mergeInstallations(s, batch([]), prov(headB));
      expect(errors).toEqual([]);
      expect(next.scopeApprovals).toHaveLength(1);
      expect(next.scopeApprovals[0]!.provenance).toBeUndefined();
      expect(next.scopeApprovals[0]!.uses).toBeUndefined();
      const { state: revoked } = revokeInstallations(next, { head: headA });
      expect(revoked.scopeApprovals).toHaveLength(1);
    });
    test("differing content against an unowned record still fails closed", () => {
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk)];
      const conflicting = { ...mkApproval(layoutHunk), category: "foundation" as const };
      const { state: next, errors } = mergeInstallations(s, batch([conflicting]), prov(headB));
      expect(errors.join()).toContain("INSTALL_CONFLICT");
      expect(next.scopeApprovals[0]!.provenance).toBeUndefined();
    });
    test("provenance shape is validated", () => {
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk, { base: "x", head: headA, mergeBase: "2".repeat(40) })];
      expect(validateState(s).join()).toContain("STATE_SCOPE");
      s.scopeApprovals = [mkApproval(layoutHunk, prov(headA))];
      expect(validateState(s)).toEqual([]);
    });
    test("provenance pr/review fields are validated", () => {
      const s = contract();
      for (const bad of [
        { ...prov(headA), pr: 0 },
        { ...prov(headA), pr: 1.5 },
        { ...prov(headA), pr: "1164" as unknown as number },
        { ...prov(headA), review: "" },
        { ...prov(headA), review: "   " },
        { ...prov(headA), review: "x".repeat(501) },
      ]) {
        s.scopeApprovals = [mkApproval(layoutHunk, bad)];
        expect(validateState(s).join()).toContain("STATE_SCOPE");
      }
      s.scopeApprovals = [mkApproval(layoutHunk, { ...prov(headA), pr: 1164, review: "review:rebuildup/hoxay#1164" })];
      expect(validateState(s)).toEqual([]);
    });
    test("revoke removes only records owned by the matched candidate", () => {
      const s = contract();
      s.scopeApprovals = [
        mkApproval(layoutHunk, { ...prov(headA), pr: 1164 }),
        mkApproval("@@\n+other\n", prov(headB)),
        mkApproval("@@\n+legacy\n"),
      ];
      s.contentApprovals = [{
        path: "crates/ui-cpui/src/chrome/shell.rs", baseBlob: null, headBlob: "b".repeat(40),
        category: "canonical-layout", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        reason: "reviewed", provenance: { ...prov(headA), pr: 1164 },
      }];
      s.productInputs = [
        { path: "scripts/a.ts", reason: "a", canonical: [{ path: canonicalPath, sha256: digest("a") }], provenance: { ...prov(headA), pr: 1164 } },
        { path: "scripts/b.ts", reason: "b", canonical: [{ path: canonicalPath, sha256: digest("b") }], provenance: prov(headB) },
      ];
      const { state: next, removed } = revokeInstallations(s, { head: headA, pr: 1164 });
      expect(removed).toEqual({ scopeApprovals: 1, contentApprovals: 1, productInputs: 0 });
      expect(next.scopeApprovals).toHaveLength(2);
      expect(next.scopeApprovals.every((a) => a.provenance?.head !== headA || a.provenance === undefined)).toBe(true);
      expect(next.scopeApprovals.some((a) => a.provenance === undefined)).toBe(true);
      expect(next.contentApprovals).toHaveLength(0);
      // product inputs are persistent protection state: kept unless asked
      expect(next.productInputs).toHaveLength(2);
      const withInputs = revokeInstallations(s, { head: headA, pr: 1164 }, { includeInputs: true });
      expect(withInputs.removed.productInputs).toBe(1);
      expect(withInputs.state.productInputs!.map((p) => p.path)).toEqual(["scripts/b.ts"]);
    });
    test("revoke by pr alone and non-matching provenance are no-ops for others", () => {
      const s = contract();
      s.scopeApprovals = [
        mkApproval(layoutHunk, { ...prov(headA), pr: 1164 }),
        mkApproval("@@\n+other\n", { ...prov(headB), pr: 9999 }),
      ];
      const byPr = revokeInstallations(s, { pr: 1164 });
      expect(byPr.removed.scopeApprovals).toBe(1);
      expect(byPr.state.scopeApprovals[0]!.provenance?.pr).toBe(9999);
      const none = revokeInstallations(s, { pr: 42 });
      expect(none.removed.scopeApprovals).toBe(0);
      expect(none.state.scopeApprovals).toHaveLength(2);
    });

    /* -------- shared exact-key usage bases (#1144 2026-12-13) -------- */

    const sharedKey = () => digest(layoutHunk);

    test("shared hunk approval keeps both usage bases regardless of install order", () => {
      for (const order of [[headA, headB], [headB, headA]] as const) {
        let s = contract();
        for (const h of order) {
          const r = mergeInstallations(s, batch([mkApproval(layoutHunk)]), prov(h));
          expect(r.errors).toEqual([]);
          s = r.state;
        }
        expect(s.scopeApprovals).toHaveLength(1);
        const rec = s.scopeApprovals[0]!;
        expect(rec.uses?.map((u) => u.head).sort()).toEqual([headA, headB].sort());
        expect(rec.provenance).toEqual(rec.uses![0]);
        expect(validateState(s)).toEqual([]);
      }
    });

    test("revoking one shared basis keeps the approval alive for the other candidate", () => {
      let s = contract();
      for (const h of [headA, headB]) s = mergeInstallations(s, batch([mkApproval(layoutHunk)]), prov(h)).state;
      // A's basis is revoked: the record survives for B and B's diff passes.
      const afterA = revokeInstallations(s, { head: headA }).state;
      expect(afterA.scopeApprovals).toHaveLength(1);
      expect(afterA.scopeApprovals[0]!.uses?.map((u) => u.head)).toEqual([headB]);
      expect(afterA.scopeApprovals[0]!.provenance?.head).toBe(headB);
      // B's basis is revoked: the last basis is gone and the record is
      // reclaimed.
      const afterB = revokeInstallations(afterA, { head: headB }).state;
      expect(afterB.scopeApprovals).toHaveLength(0);
    });

    test("reinstall refreshes only the reinstalling candidate's bases", () => {
      let s = contract();
      for (const h of [headA, headB]) s = mergeInstallations(s, batch([mkApproval(layoutHunk)]), prov(h)).state;
      // A reinstalls presenting only a different hunk: its stale basis on
      // the shared record is reclaimed while B's survives untouched.
      const r = mergeInstallations(s, batch([mkApproval("@@\n+fresh\n")]), prov(headA));
      expect(r.errors).toEqual([]);
      const shared = r.state.scopeApprovals.find((a) => a.hunkSha256 === sharedKey())!;
      expect(shared.uses?.map((u) => u.head)).toEqual([headB]);
      expect(shared.provenance?.head).toBe(headB);
      // And when A re-presents the shared key, its basis is refreshed —
      // not duplicated.
      const r2 = mergeInstallations(r.state, batch([mkApproval(layoutHunk)]), prov(headA));
      const shared2 = r2.state.scopeApprovals.find((a) => a.hunkSha256 === sharedKey())!;
      expect(shared2.uses?.map((u) => u.head).sort()).toEqual([headA, headB].sort());
      expect(shared2.uses?.filter((u) => u.head === headA)).toHaveLength(1);
    });

    test("shared content approvals follow the same last-basis lifecycle", () => {
      const mkContent = (): ContentApproval => ({
        path: "crates/ui-cpui/src/theme/surface-grain.png", baseBlob: null, headBlob: "c".repeat(40),
        category: "canonical-layout", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        reason: "reviewed",
      });
      let s = contract();
      s.contentApprovals = [];
      for (const h of [headA, headB]) {
        const r = mergeInstallations(s, { scopeApprovals: [], contentApprovals: [mkContent()], productInputs: [] }, prov(h));
        expect(r.errors).toEqual([]);
        s = r.state;
      }
      expect(s.contentApprovals).toHaveLength(1);
      expect(s.contentApprovals![0]!.uses?.map((u) => u.head).sort()).toEqual([headA, headB].sort());
      const afterA = revokeInstallations(s, { head: headA }).state;
      expect(afterA.contentApprovals).toHaveLength(1);
      const afterB = revokeInstallations(afterA, { head: headB }).state;
      expect(afterB.contentApprovals).toHaveLength(0);
    });

    test("shared approval lifecycle never touches persistent product inputs", () => {
      const s = contract();
      const standing: ProductInput = { path: "scripts/icons/gen-lucide.ts", reason: "gen", canonical: [{ path: canonicalPath, sha256: digest(canonical) }], provenance: prov(headA) };
      s.productInputs = [standing];
      let cur = s;
      for (const h of [headA, headB]) cur = mergeInstallations(cur, batch([mkApproval(layoutHunk)]), prov(h)).state;
      cur = revokeInstallations(cur, { head: headA }).state;
      cur = revokeInstallations(cur, { head: headB }).state;
      expect(cur.productInputs).toEqual([standing]);
    });

    test("reinstall under a new head of the same PR reclaims stale bases (#1144)", () => {
      // A candidate that rebases gets a new head SHA for the same PR.
      // Its old-head bases are stale: reinstalling must reclaim them so
      // an abandoned rebase cannot keep a shared record alive forever.
      const provPr = (head: string, pr: number) => ({ ...prov(head), pr });
      const headA2 = prov("c").head; // A's post-rebase head, same PR
      let s = contract();
      for (const h of [headA, headB]) s = mergeInstallations(s, batch([mkApproval(layoutHunk)]), provPr(h, h === headA ? 1164 : 1300)).state;
      const shared = s.scopeApprovals.find((a) => a.hunkSha256 === sharedKey())!;
      expect(shared.uses?.map((u) => u.head).sort()).toEqual([headA, headB].sort());
      // A rebases to headA2 (still PR 1164) and reinstalls the same key.
      const r = mergeInstallations(s, batch([mkApproval(layoutHunk)]), provPr(headA2, 1164));
      expect(r.errors).toEqual([]);
      const after = r.state.scopeApprovals.find((a) => a.hunkSha256 === sharedKey())!;
      // Old headA basis is gone; B's basis and A's new basis remain.
      expect(after.uses?.map((u) => u.head).sort()).toEqual([headB, headA2].sort());
      expect(after.uses?.some((u) => u.head === headA)).toBe(false);
      // And when A's new head does NOT re-present the key, the record
      // still survives for B alone — the stale A bases are reclaimed.
      const r2 = mergeInstallations(s, batch([mkApproval("@@\n+other2\n")]), provPr(headA2, 1164));
      const still = r2.state.scopeApprovals.find((a) => a.hunkSha256 === sharedKey())!;
      expect(still.uses?.map((u) => u.head)).toEqual([headB]);
    });

    test("uses bases are shape-validated and kept in sync with provenance", () => {
      const s = contract();
      const good = mkApproval(layoutHunk, prov(headA));
      good.uses = [prov(headA), prov(headB)];
      s.scopeApprovals = [good];
      expect(validateState(s)).toEqual([]);
      for (const bad of [
        { ...good, uses: [] },
        { ...good, uses: [prov(headB)] },
        { ...good, uses: [{ ...prov(headA), head: "xyz" }] },
        { ...good, uses: [prov(headA), prov(headA)] },
        { ...good, uses: undefined, provenance: undefined },
      ]) {
        s.scopeApprovals = [bad as Approval];
        if (bad.uses === undefined) {
          // unowned legacy record: valid, always kept
          expect(validateState(s)).toEqual([]);
        } else {
          expect(validateState(s).join()).toContain("invalid uses");
        }
      }
    });

    test("reinstalling an identical proposal is idempotent and preserves uses", () => {
      // Regression for the union-state rebuild hazard (#1071 audit
      // 2026-12-13): re-presenting a proposal whose records already
      // exist must not duplicate `uses` bases or drop other
      // candidates' entries — the resulting state is deep-equal.
      const s = contract();
      const b = batch([mkApproval(layoutHunk), mkApproval("@@\n+other\n")]);
      const first = mergeInstallations(s, b, prov(headA));
      expect(first.errors).toEqual([]);
      const second = mergeInstallations(first.state, b, prov(headA));
      expect(second.errors).toEqual([]);
      expect(second.state.scopeApprovals).toEqual(first.state.scopeApprovals);
      for (const rec of second.state.scopeApprovals) {
        expect(rec.uses?.map((u) => u.head)).toEqual([headA]);
      }
      // A redundant proposal re-run after another candidate joined
      // keeps both usage bases exactly once each.
      const third = mergeInstallations(second.state, batch([mkApproval(layoutHunk)]), prov(headB));
      const fourth = mergeInstallations(third.state, batch([mkApproval(layoutHunk)]), prov(headB));
      expect(fourth.errors).toEqual([]);
      const shared = fourth.state.scopeApprovals.find((a) => a.hunkSha256 === digest(layoutHunk))!;
      expect(shared.uses?.map((u) => u.head).sort()).toEqual([headA, headB].sort());
      expect(fourth.state.scopeApprovals).toEqual(third.state.scopeApprovals);
    });
  });

  /* -------- admission vs provenance (#1071 2026-12-16 P0) -------- */

  describe("admission tags", () => {
    const surfacePath = "crates/ui-cpui/src/components/surfaces/code/project_scripts_surface.rs";
    const pluginPath = "crates/ui-cpui/src/plugins/code/project_scripts.rs";
    const surfaceHunk = "@@\n+fn scripts_surface() {}\n";
    const approveTagged = (base: LayerState, hunk: string, path: string, admission?: { layer: string; issue?: number }) => {
      base.scopeApprovals.push({
        path, baseBlob: "a".repeat(40), hunkSha256: digest(hunk),
        category: "canonical-layout", reason: "generic canonical-layout reason",
        canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        ...(admission !== undefined ? { admission } : {}),
      });
    };

    // The 2026-12-18 contract revision retired approval consultation:
    // admission tags remain valid state shape (checked above) but no
    // longer gate ordinary diffs; only the frozen L4 path guard applies.
    test("admission tags stay valid state shape without gating diffs", () => {
      const base = contract();
      approveTagged(base, surfaceHunk, surfacePath, { layer: "L1b" });
      expect(validateState(base)).toEqual([]);
      // plugins/ data stores are admitted L1b development scope.
      expect(check(base, base, [change(surfaceHunk, pluginPath)])).toEqual([]);
      // components/surfaces/ remains the frozen L4 path guard.
      expect(check(base, base, [change(surfaceHunk, surfacePath)]).join()).toContain("FROZEN_SCOPE");
    });
    test("invalid admission shape is rejected by state validation", () => {
      const s = state();
      s.scopeApprovals = [{
        path: "crates/ui-cpui/src/chrome/shell.rs", baseBlob: "a".repeat(40), hunkSha256: digest(layoutHunk),
        category: "canonical-layout", reason: "r", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        admission: { layer: "L9" },
      }];
      expect(validateState(s).join()).toContain("STATE_SCOPE");
      s.scopeApprovals[0]!.admission = { layer: "L1b", issue: "x" as never };
      expect(validateState(s).join()).toContain("STATE_SCOPE");
      s.scopeApprovals[0]!.admission = { layer: "L1b", issue: 1015 };
      expect(validateState(s)).toEqual([]);
      s.contentApprovals = [{
        path: "crates/ui-cpui/src/theme/surface-grain.png", baseBlob: null, headBlob: "c".repeat(40),
        category: "canonical-layout", reason: "r", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        admission: { layer: "bogus" },
      }];
      expect(validateState(s).join()).toContain("STATE_CONTENT");
    });
    test("re-install re-stamps admission on identical content without conflict", () => {
      const provB: InstallProvenance = { base: "1".repeat(40), head: "b".repeat(40), mergeBase: "2".repeat(40) };
      const mk = (admission?: { layer: string }): Approval => ({
        path: surfacePath, baseBlob: "a".repeat(40), hunkSha256: digest(surfaceHunk),
        category: "canonical-layout", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        reason: "reviewed", ...(admission ? { admission } : {}),
      });
      // Untagged legacy record (the #1449 shape) upgraded by a tagged
      // re-install of identical content: one record, admission set,
      // still unowned so no candidate revoke can consume it.
      const s = contract();
      s.scopeApprovals = [mk()];
      const r1 = mergeInstallations(s, { scopeApprovals: [mk({ layer: "L1b" })], contentApprovals: [], productInputs: [] }, provB);
      expect(r1.errors).toEqual([]);
      expect(r1.state.scopeApprovals).toHaveLength(1);
      expect(r1.state.scopeApprovals[0]!.admission).toEqual({ layer: "L1b" });
      expect(r1.state.scopeApprovals[0]!.provenance).toBeUndefined();
      // A second re-install correcting the tag re-stamps again.
      const r2 = mergeInstallations(r1.state, { scopeApprovals: [mk({ layer: "foundation" })], contentApprovals: [], productInputs: [] }, provB);
      expect(r2.errors).toEqual([]);
      expect(r2.state.scopeApprovals[0]!.admission).toEqual({ layer: "foundation" });
      // Admission tags no longer admit frozen-scope paths: the L4 path
      // guard rejects the diff regardless of the record's tag.
      expect(check(r2.state, r2.state, [change(surfaceHunk, surfacePath)]).join()).toContain("FROZEN_SCOPE");
    });
  });
});
