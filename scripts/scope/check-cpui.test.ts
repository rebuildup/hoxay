import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { checkChanges, digest, mergeInstallations, revokeInstallations, validateState, type Approval, type Change, type ContentApproval, type InstallProvenance, type LayerState, type ProductInput } from "./check-cpui";

const canonicalPath = "src/shell/panels/RightPanel.tsx";
const canonical = "const MIN_WIDTH = 360;";
const layoutHunk = "@@\n-const PANEL_MIN_WIDTH: f32 = 340.0;\n+const PANEL_MIN_WIDTH: f32 = 360.0;\n";
const state = (): LayerState => JSON.parse(readFileSync(join(import.meta.dir, "../../docs/migration/cpui/layer-state.json"), "utf8"));
const change = (hunk: string, path = "crates/ui-cpui/src/chrome/shell.rs"): Change => ({ path, baseBlob: "a".repeat(40), headBlob: "b".repeat(40), hunks: [hunk], binary: false });
const approve = (base: LayerState, hunk: string, category: "canonical-layout" | "foundation" | "frozen-removal" = "canonical-layout", path = "crates/ui-cpui/src/chrome/shell.rs") => {
  base.scopeApprovals.push({ path, baseBlob: "a".repeat(40), hunkSha256: digest(hunk), category, reason: "Match the canonical right-panel minimum width", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] });
};
const approveContent = (base: LayerState, path: string, opts: { baseBlob?: string | null; headBlob?: string | null; category?: "canonical-layout" | "foundation" | "frozen-removal" } = {}) => {
  base.contentApprovals = base.contentApprovals ?? [];
  base.contentApprovals.push({
    path,
    baseBlob: opts.baseBlob === undefined ? null : opts.baseBlob,
    headBlob: opts.headBlob === undefined ? "b".repeat(40) : opts.headBlob,
    category: opts.category ?? "canonical-layout",
    reason: "Exact content approved by independent review",
    canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
  });
};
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
const check = (base: LayerState, head: LayerState, changes: Change[]) => checkChanges(base, head, changes, () => canonical);

describe("CPUI freeze scope", () => {
  test("canonical state is explicit and L1b is not established", () => {
    expect(validateState(state())).toEqual([]);
    expect(state().layers.L1b?.status).toBe("reacceptance-required");
  });
  test("Secrets click-cycle surrogate is refused", () => {
    const base = contract();
    expect(check(base, base, [change("@@\n+if response.clicked() { selected = (selected + 1) % environments.len(); }\n")]).join()).toContain("FROZEN_UNCLASSIFIED");
  });
  test("SecretsSurface real-data wiring is refused", () => {
    const base = contract();
    expect(check(base, base, [change("@@\n+SecretsSurface::new(&self.data.secrets).ui(ui, &mut self.cx);\n")]).join()).toContain("FROZEN_UNCLASSIFIED");
  });
  test("independently classified canonical L1b correction passes in mixed shell file", () => {
    const base = contract();
    approve(base, layoutHunk);
    expect(check(base, base, [change(layoutHunk)])).toEqual([]);
  });
  test("foundation correction and frozen removal can pass without accepting upper layers", () => {
    const base = contract();
    const hunk = "@@\n-render_placeholder(ui);\n";
    approve(base, hunk, "frozen-removal");
    expect(check(base, base, [change(hunk)])).toEqual([]);
    const foundation = "@@\n-width as usize\n+width.max(0.0) as usize\n";
    approve(base, foundation, "foundation", "crates/ui-cpui/src/host/terminal.rs");
    expect(check(base, base, [change(foundation, "crates/ui-cpui/src/host/terminal.rs")])).toEqual([]);
  });
  test("classification in candidate is not self-authorization", () => {
    const base = contract();
    const head = state();
    approve(head, layoutHunk);
    expect(check(base, head, [change(layoutHunk)]).join()).toContain("FROZEN_UNCLASSIFIED");
  });
  test("an allowed hunk never permits another hunk or a plugin addition in the same hunk", () => {
    const base = contract();
    approve(base, layoutHunk);
    expect(check(base, base, [{ ...change(layoutHunk), hunks: [layoutHunk, "@@\n+SecretsSurface::ui(ui);\n"] }]).join()).toContain("FROZEN_UNCLASSIFIED");
    expect(check(base, base, [change(`${layoutHunk}+SecretsSurface::ui(ui);\n`)]).join()).toContain("FROZEN_UNCLASSIFIED");
  });
  test("a scope approval cannot be replayed on another source blob", () => {
    const base = contract();
    approve(base, layoutHunk);
    expect(check(base, base, [{ ...change(layoutHunk), baseBlob: "b".repeat(40) }]).join()).toContain("FROZEN_UNCLASSIFIED");
  });
  test("unknown CPUI module, vendor edits, binary and mode-only changes fail closed", () => {
    const base = contract();
    for (const path of ["crates/ui-cpui/src/new_surface.rs", "vendor/cpui/src/lib.rs", "crates/ui-kit/src/lib.rs"]) {
      expect(check(base, base, [change("@@\n+anything();\n", path)]).join()).toContain("FROZEN_UNCLASSIFIED");
    }
    expect(check(base, base, [{ ...change(layoutHunk), binary: true }]).join()).toContain("UNCLASSIFIED");
    expect(check(base, base, [{ ...change(layoutHunk), hunks: [] }]).join()).toContain("UNCLASSIFIED");
  });
  test("stale source evidence is rejected even for approved hunks", () => {
    const base = contract();
    approve(base, layoutHunk);
    expect(checkChanges(base, base, [change(layoutHunk)], () => "changed canonical").join()).toContain("STALE_CANONICAL");
  });
  // #1071 2026-12-07 repair contract: canonical drift is checked only
  // for approvals/inputs the candidate diff actually uses. Consumed
  // approvals whose hunks can no longer appear must not deadlock
  // unrelated changes or approval-set replacement.
  test("unused stale approvals do not block unrelated or state-only diffs", () => {
    const base = contract();
    approve(base, layoutHunk);
    approve(base, "@@\n-old\n", "foundation", "vendor/cpui/src/app/view.rs");
    // Every canonical read drifts — but no diff hunk consults them.
    expect(checkChanges(base, base, [change("@@\n+docs only\n", "docs/design/x.md")], () => "drifted")).toEqual([]);
    expect(checkChanges(base, base, [], () => "drifted")).toEqual([]);
  });
  test("a stale approval that matches a changed hunk still fails", () => {
    const base = contract();
    approve(base, layoutHunk);
    // Canonical drift on the USED approval's evidence fails closed.
    expect(checkChanges(base, base, [change(layoutHunk)], () => "drifted").join()).toContain("STALE_CANONICAL");
    // And an unrelated fresh approval cannot launder it: the matched
    // approval's own canonical is what gets checked.
    approve(base, "@@\n-1\n+2\n", "foundation", "crates/ui-cpui/src/host/terminal.rs");
    const errs = checkChanges(base, base, [change(layoutHunk)], (p) => (p === canonicalPath ? "drifted" : canonical)).join();
    expect(errs).toContain("STALE_CANONICAL");
  });
  test("stale canonical on a used content approval fails; unused does not", () => {
    const grainBlob = { headBlob: "c".repeat(40) };
    const base = contract();
    approveContent(base, "assets_cpui_surface-grain.png", grainBlob);
    approveContent(base, "assets_cpui_other.png", { baseBlob: "1".repeat(40), headBlob: "2".repeat(40) });
    const grain = binaryChange("assets_cpui_surface-grain.png", { productInput: true });
    // Used approval's canonical drifted → fail.
    expect(checkChanges(base, base, [grain], () => "drifted").join()).toContain("STALE_CANONICAL");
    // Only the unused approval's canonical drifts → the used one is fresh.
    const base2 = contract();
    approveContent(base2, "assets_cpui_surface-grain.png", grainBlob);
    approveContent(base2, "assets_cpui_other.png", { baseBlob: "1".repeat(40), headBlob: "2".repeat(40) });
    base2.contentApprovals![1]!.canonical = [{ path: canonicalPath, sha256: digest("stale") }];
    expect(checkChanges(base2, base2, [grain], () => canonical)).toEqual([]);
  });
  test("declared product input canonical is checked only when the input changes", () => {
    const base = contract();
    base.productInputs = [{ path: "scripts/gen-lucide-icons.ts", reason: "generates lucide.rs", canonical: [{ path: canonicalPath, sha256: digest("stale") }] }];
    // Input untouched → stale declaration is inert.
    expect(checkChanges(base, base, [change("@@\n+docs\n", "docs/design/x.md")], () => canonical)).toEqual([]);
    // Input changed → declaration canonical drift fails closed.
    const genChange: Change = { ...change("@@\n-old\n+new\n", "scripts/gen-lucide-icons.ts") };
    approveContent(base, "scripts/gen-lucide-icons.ts", { baseBlob: "a".repeat(40), headBlob: "b".repeat(40) });
    base.contentApprovals![0]!.canonical = [{ path: canonicalPath, sha256: digest(canonical) }];
    const errs = checkChanges(base, base, [genChange], () => "drifted").join();
    expect(errs).toContain("STALE_CANONICAL");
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
    expect(checkChanges(base, head, [], () => canonical, { readTrusted: read, readHead: read })).toEqual([]);
    // The same record does not authorize a different target status.
    const other = state();
    other.acceptance = base.acceptance;
    other.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    other.layers.L0 = { status: "frozen", issue: other.layers.L0!.issue, evidence: [] };
    expect(checkChanges(base, other, [], () => canonical, { readTrusted: read, readHead: read }).join()).toContain("SELF_ACCEPTANCE");
    // Nor a transition of a different layer.
    const otherLayer = state();
    otherLayer.acceptance = base.acceptance;
    otherLayer.layers.L0 = { status: "partial", issue: 908, evidence: [] };
    otherLayer.layers.L1a = { status: "accepted", issue: otherLayer.layers.L1a!.issue, evidence: [evidence] };
    expect(checkChanges(base, otherLayer, [], () => canonical, { readTrusted: read, readHead: read }).join()).toContain("SELF_ACCEPTANCE");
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
    expect(checkChanges(base, head, [], () => canonical, { readTrusted: readT, readHead: readH }).join()).toContain("ACCEPTANCE_CONTRACT_DRIFT");
    // Transition that drops the reviewed evidence from the layer entry.
    const bare = state();
    bare.acceptance = base.acceptance;
    bare.layers.L0 = { status: "accepted", issue: bare.layers.L0!.issue, evidence: [{ path: "docs/migration/other.json", sha256: digest("other") }] };
    const headContents2: Record<string, string> = { ...headContents, "docs/migration/other.json": "other" };
    const readH2 = (p: string) => { if (!(p in headContents2)) throw new Error("absent"); return headContents2[p]!; };
    const errs = checkChanges(base, bare, [], () => canonical, { readTrusted: readH, readHead: readH2 }).join();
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
    expect(checkChanges(base, head, [], () => canonical, { readTrusted: readT, readHead: readH }).join()).toContain("ACCEPTANCE_CONTRACT_DRIFT");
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
    expect(checkChanges(base, head, [], () => canonical, { readHead: readH }).join()).toContain("ACCEPTANCE_EVIDENCE");
    // Keeping the trusted artifact and appending a new one is a
    // legitimate evidence update and passes.
    const extended = state();
    extended.acceptance = [];
    extended.layers.L1a = { status: "partial", issue: 1014, evidence: [] };
    extended.layers.L0 = { status: "accepted", issue: l0issue, evidence: [trustedEvidence, unrelated] };
    const readH2 = (p: string) => ({ "docs/migration/evidence/l0.json": "reviewed evidence", "docs/migration/unrelated.md": "unrelated" } as Record<string, string>)[p] ?? (() => { throw new Error("absent"); })();
    expect(checkChanges(base, extended, [], () => canonical, { readHead: readH2 })).toEqual([]);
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
    expect(checkChanges(base, head, [], () => canonical, { readHead: readH })).toEqual([]);
    expect(checkChanges(base, head, [], () => canonical, { readHead: () => { throw new Error("absent"); } }).join()).toContain("STATE_EVIDENCE");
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
    expect(checkChanges(base, head, [], () => canonical, { readHead: readH })).toEqual([]);
    expect(checkChanges(base, head, [], () => canonical, { readHead: () => { throw new Error("absent"); } }).join()).toContain("ACCEPTANCE_EVIDENCE");
    const drifted = { ...rec, contract: { path: "docs/migration/l0-contract.md", sha256: digest("other") } };
    head.acceptance = [drifted];
    expect(checkChanges(base, head, [], () => canonical, { readHead: readH }).join()).toContain("ACCEPTANCE_EVIDENCE");
    // Candidate-installed records must name their install PR (#1453);
    // records inherited verbatim from the trusted base are exempt.
    head.acceptance = [{ ...rec, review: { reviewer: "independent-reviewer", date: "2026-12-20" } }];
    expect(checkChanges(base, head, [], () => canonical, { readHead: readH }).join()).toContain("ACCEPTANCE_REVIEW_PR");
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
  test("a removal label cannot authorize added implementation", () => {
    const base = contract();
    approve(base, layoutHunk, "frozen-removal");
    expect(check(base, base, [change(layoutHunk)]).join()).toContain("NOT_REMOVAL");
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
  test("bootstrap mode ignores candidate-side approvals entirely", () => {
    const base = contract();
    const head = state();
    approve(head, layoutHunk);
    expect(checkChanges(base, head, [change(layoutHunk)], () => canonical, { bootstrap: true }).join()).toContain("FROZEN_UNCLASSIFIED");
  });
  test("preserved quarantine heads must be full SHAs", () => {
    const s = state();
    s.quarantine = { ...s.quarantine, preservedHeads: ["5bc3f665"] };
    expect(validateState(s).join()).toContain("STATE_QUARANTINE");
  });
  // #1074 counterexamples: an unapproved binary relocated outside the
  // protected paths and consumed via include_bytes! must still fail.
  test("unapproved binary relocated to an unprotected path fails closed", () => {
    const base = contract();
    const relocated = binaryChange("assets_cpui_surface-grain.png", { productInput: true });
    expect(check(base, base, [relocated]).join()).toContain("UNCLASSIFIED");
    // Same bytes under the old protected path are equally unapproved.
    expect(check(base, base, [binaryChange("crates/ui-cpui/assets/surface-grain.png")]).join()).toContain("UNCLASSIFIED");
  });
  test("exact content approval passes an approved binary product input", () => {
    const base = contract();
    approveContent(base, "assets_cpui_surface-grain.png", { headBlob: "c".repeat(40) });
    const relocated = binaryChange("assets_cpui_surface-grain.png", { productInput: true });
    expect(check(base, base, [relocated])).toEqual([]);
  });
  test("post-approval byte change and blob replay are rejected", () => {
    const base = contract();
    approveContent(base, "assets_cpui_surface-grain.png");
    // Different head blob (bytes changed after approval).
    expect(check(base, base, [binaryChange("assets_cpui_surface-grain.png", { headBlob: "d".repeat(40), productInput: true })]).join()).toContain("UNCLASSIFIED");
    // Approval for an added file cannot be replayed on a modified file.
    expect(check(base, base, [binaryChange("assets_cpui_surface-grain.png", { baseBlob: "e".repeat(40), productInput: true })]).join()).toContain("UNCLASSIFIED");
  });
  test("deletion needs the base-side blob approval; frozen-removal cannot modify", () => {
    const base = contract();
    approveContent(base, "assets_cpui_surface-grain.png", { baseBlob: "f".repeat(40), headBlob: null, category: "frozen-removal" });
    expect(check(base, base, [binaryChange("assets_cpui_surface-grain.png", { baseBlob: "f".repeat(40), headBlob: null, productInput: true })])).toEqual([]);
    // frozen-removal label on a modification is NOT_REMOVAL.
    approveContent(base, "assets_cpui_surface-grain.png", { baseBlob: "f".repeat(40), headBlob: "c".repeat(40), category: "frozen-removal" });
    const modified = binaryChange("assets_cpui_surface-grain.png", { baseBlob: "f".repeat(40), headBlob: "c".repeat(40), productInput: true });
    expect(check(base, base, [modified]).join()).toContain("NOT_REMOVAL");
  });
  test("unrelated repository assets stay out of scope", () => {
    const base = contract();
    // A binary nowhere referenced by the product and not declared is ignored.
    expect(check(base, base, [binaryChange("docs/design/evidence/shell-matrix/x/cpui/y.webp")])).toEqual([]);
    expect(check(base, base, [binaryChange("assets/cpui/unreferenced.bin")])).toEqual([]);
  });
  test("declared product inputs require exact content approval even as text", () => {
    const base = contract();
    base.productInputs = [{ path: "scripts/icons/gen-lucide.ts", reason: "generates crates/ui-cpui/src/theme/lucide.rs", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] }];
    const genChange: Change = { ...change("@@\n-old\n+new\n", "scripts/icons/gen-lucide.ts") };
    expect(check(base, base, [genChange]).join()).toContain("PRODUCT_INPUT_UNCLASSIFIED");
    approveContent(base, "scripts/icons/gen-lucide.ts", { baseBlob: "a".repeat(40), headBlob: "b".repeat(40) });
    expect(check(base, base, [genChange])).toEqual([]);
  });
  test("candidate-side product inputs and content approvals are inert", () => {
    const base = contract();
    const head = state();
    head.productInputs = [{ path: "assets_cpui_surface-grain.png", reason: "self-declared", canonical: [{ path: canonicalPath, sha256: digest(canonical) }] }];
    approveContent(head, "assets_cpui_surface-grain.png");
    const relocated = binaryChange("assets_cpui_surface-grain.png", { productInput: true });
    expect(check(base, head, [relocated]).join()).toContain("UNCLASSIFIED");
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
      expect(checkChanges(next, next, [change("@@\n+docs\n", "docs/design/x.md")], () => canonical)).toEqual([]);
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
    const gatePass = (s: LayerState, hunk: string) =>
      checkChanges(s, s, [change(hunk)], () => canonical);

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
      expect(gatePass(afterA, layoutHunk)).toEqual([]);
      // B's basis is revoked: the last basis is gone, the record is
      // reclaimed and the same diff now fails closed.
      const afterB = revokeInstallations(afterA, { head: headB }).state;
      expect(afterB.scopeApprovals).toHaveLength(0);
      expect(gatePass(afterB, layoutHunk).join()).toContain("FROZEN_UNCLASSIFIED");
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
        path: "assets_cpui_surface-grain.png", baseBlob: null, headBlob: "c".repeat(40),
        category: "canonical-layout", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        reason: "reviewed",
      });
      const binChange = binaryChange("assets_cpui_surface-grain.png", { productInput: true });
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
      expect(checkChanges(afterA, afterA, [binChange], () => canonical)).toEqual([]);
      const afterB = revokeInstallations(afterA, { head: headB }).state;
      expect(afterB.contentApprovals).toHaveLength(0);
      expect(checkChanges(afterB, afterB, [binChange], () => canonical).join()).toContain("UNCLASSIFIED");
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

    test("canonical drift between merge-base and trusted base fails closed (#1071)", () => {
      // Minimal reproduction of the double-rebase root cause: the gate
      // content-addresses canonical evidence at the merge-base, so an
      // approval stays valid even when the trusted base's canonical doc
      // has moved on. `readTrusted` exposes that second content plane;
      // consulted approvals must match BOTH or fail closed.
      const s = contract();
      s.scopeApprovals = [mkApproval(layoutHunk)];
      const opts = { readTrusted: () => "trusted-canonical-v2" };
      const drift = checkChanges(s, s, [change(layoutHunk)], () => canonical, opts);
      expect(drift.join()).toContain("CANONICAL_BASE_DRIFT");
      // Identical content on both planes passes; absent trusted-side
      // content fails closed too.
      expect(checkChanges(s, s, [change(layoutHunk)], () => canonical, { readTrusted: () => canonical })).toEqual([]);
      expect(checkChanges(s, s, [change(layoutHunk)], () => canonical, { readTrusted: () => { throw new Error("absent"); } }).join()).toContain("CANONICAL_BASE_DRIFT");
      // Without readTrusted the merge-base-only behavior is unchanged
      // (callers that cannot serve trusted content keep the old contract).
      expect(checkChanges(s, s, [change(layoutHunk)], () => canonical)).toEqual([]);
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

    test("exact-hunk approval cannot admit frozen surface/plugin content without an admission tag", () => {
      // The #1449 counterexample: a reviewed exact hunk under a generic
      // canonical-layout reason admitted L4 surface and plugin wiring
      // while L4/L5 were frozen. Provenance is not admission.
      for (const path of [surfacePath, pluginPath, "crates/ui-cpui/src/plugins/surface_data.rs", "crates/ui-cpui/src/components/worktrees_surface.rs"]) {
        const base = contract();
        approveTagged(base, surfaceHunk, path);
        expect(check(base, base, [change(surfaceHunk, path)]).join()).toContain("ADMISSION_REQUIRED");
      }
    });
    test("untagged legacy approval on a mixed file keeps pre-contract semantics", () => {
      const base = contract();
      approve(base, layoutHunk); // chrome/shell.rs — mixed file, untagged
      expect(check(base, base, [change(layoutHunk)])).toEqual([]);
    });
    test("admission naming a frozen layer fails on any path", () => {
      for (const layer of ["L2", "L3", "L4", "L5"]) {
        const base = contract();
        approveTagged(base, surfaceHunk, surfacePath, { layer });
        expect(check(base, base, [change(surfaceHunk, surfacePath)]).join()).toContain("ADMISSION_FROZEN");
        // The tag governs even on mixed files: frozen admission cannot
        // hide inside shell.rs either.
        const base2 = contract();
        approveTagged(base2, layoutHunk, "crates/ui-cpui/src/chrome/shell.rs", { layer });
        expect(check(base2, base2, [change(layoutHunk)]).join()).toContain("ADMISSION_FROZEN");
      }
    });
    test("explicit non-frozen admission admits frozen-scope path hunks", () => {
      for (const layer of ["L0", "L1a", "L1b", "L1c", "L1d", "foundation"]) {
        const base = contract();
        approveTagged(base, surfaceHunk, surfacePath, { layer });
        expect(check(base, base, [change(surfaceHunk, surfacePath)])).toEqual([]);
      }
    });
    test("content approvals on frozen-scope paths need an admission tag too", () => {
      const base = contract();
      approveContent(base, "crates/ui-cpui/src/plugins/code/project_scripts.rs", { baseBlob: null, headBlob: "c".repeat(40) });
      const bin = binaryChange("crates/ui-cpui/src/plugins/code/project_scripts.rs", { headBlob: "c".repeat(40) });
      expect(check(base, base, [bin]).join()).toContain("ADMISSION_REQUIRED");
      const base2 = contract();
      base2.contentApprovals = [{
        path: "crates/ui-cpui/src/plugins/code/project_scripts.rs", baseBlob: null, headBlob: "c".repeat(40),
        category: "canonical-layout", reason: "reviewed", canonical: [{ path: canonicalPath, sha256: digest(canonical) }],
        admission: { layer: "L4" },
      }];
      expect(check(base2, base2, [bin]).join()).toContain("ADMISSION_FROZEN");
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
        path: "assets_cpui_surface-grain.png", baseBlob: null, headBlob: "c".repeat(40),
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
      // And the corrected record now admits the frozen-scope hunk.
      expect(check(r2.state, r2.state, [change(surfaceHunk, surfacePath)])).toEqual([]);
    });
  });
});
