/*
 * Synthetic-fixture regression tests for the #1318 Pen visual
 * verdict (#1309/ADR-0043). Proves the fail-closed contract without a
 * native build, real capture or the desktop bridge:
 *
 *   - Pen-bound match accepts
 *   - Pen mismatch rejects
 *   - Electron-only evidence is INVALID (old basis cannot be accepted)
 *   - missing binding / stale Pen revision / state mismatch /
 *     not-present / missing region evidence all fail closed
 *   - arbitrary region masks are rejected at spec validation
 */
import { describe, expect, test } from "bun:test";
import { classifyVerdict, type VerdictInput } from "./verdict";

const PEN = { commit: "c".repeat(40), blob: "b".repeat(40) };

function input(overrides: Partial<VerdictInput> = {}): VerdictInput {
  return {
    binding: {
      penCommit: PEN.commit,
      penBlob: PEN.blob,
      frame: { nodeId: "rQn7x", exportSha256: "e".repeat(64), width: 1440, height: 924 },
    },
    candidate: {
      sha: "a".repeat(40),
      tool: "scripts/capture22/cpui.sh",
      viewport: { width: 1440, height: 900 },
      dpr: 2,
      theme: "dark",
      fixture: "ht3cpui",
      state: "workspace-view",
      present: true,
      captureSha256: "f".repeat(64),
    },
    expected: {
      theme: "dark",
      viewport: { width: 1440, height: 900 },
      dpr: 2,
      fixture: "ht3cpui",
      state: "workspace-view",
      penCommit: PEN.commit,
      penBlob: PEN.blob,
      frameNodeId: "rQn7x",
    },
    regions: [
      { name: "sidebar", basis: "pen-node", penNode: "k8KEr", axes: ["geometry", "token", "structure"] },
      { name: "canvas", basis: "pen-node", penNode: "g9PFIi", axes: ["geometry", "image"], mask: "os-chrome" },
    ],
    evidence: [
      { region: "sidebar", axis: "geometry", method: "region-diff", basis: "pen", result: "match" },
      { region: "sidebar", axis: "token", method: "token-dump", basis: "pen", result: "match" },
      { region: "sidebar", axis: "structure", method: "ax-tree", basis: "pen", result: "match" },
      { region: "canvas", axis: "geometry", method: "region-diff", basis: "pen", result: "match" },
      { region: "canvas", axis: "image", method: "independent-review", basis: "pen", result: "match", independentReview: true },
    ],
    ...overrides,
  };
}

describe("classifyVerdict", () => {
  test("accepts a fully Pen-bound matching evidence set", () => {
    const { verdict, reasons } = classifyVerdict(input());
    expect(verdict).toBe("accept");
    expect(reasons).toEqual([]);
  });

  test("rejects on any measured mismatch", () => {
    const i = input();
    i.evidence.push({ region: "sidebar", axis: "structure", method: "ax-tree", basis: "pen", result: "mismatch", detail: "row count 9 != 11" });
    const { verdict, reasons } = classifyVerdict(i);
    expect(verdict).toBe("reject-mismatch");
    expect(reasons[0]).toContain("sidebar/structure");
  });

  test("old Electron-only basis can never be visual acceptance", () => {
    const i = input({ evidence: [
      { region: "sidebar", axis: "geometry", method: "compare-shell", basis: "electron", result: "match" },
      { region: "sidebar", axis: "token", method: "compare-shell", basis: "electron", result: "match" },
      { region: "sidebar", axis: "structure", method: "compare-shell", basis: "electron", result: "match" },
      { region: "canvas", axis: "geometry", method: "compare-shell", basis: "electron", result: "match" },
      { region: "canvas", axis: "image", method: "compare-shell", basis: "electron", result: "match" },
    ] });
    const { verdict, reasons } = classifyVerdict(i);
    expect(verdict).toBe("invalid-old-basis");
    expect(reasons[0]).toContain("diagnostic only");
  });

  test("Electron-leg evidence remains usable as diagnostic alongside Pen evidence", () => {
    const i = input();
    i.evidence.push(
      { region: "sidebar", axis: "geometry", method: "compare-shell", basis: "electron", result: "mismatch", detail: "expected divergence" },
      { region: "canvas", axis: "image", method: "compare-shell", basis: "electron", result: "match" },
    );
    const { verdict } = classifyVerdict(i);
    expect(verdict).toBe("accept");
  });

  test("Electron evidence does not satisfy a region even alongside Pen evidence", () => {
    const i = input();
    // canvas/image has only electron evidence -> missing, not accepted
    i.evidence = i.evidence.filter((e) => !(e.region === "canvas" && e.axis === "image"));
    i.evidence.push({ region: "canvas", axis: "image", method: "compare-shell", basis: "electron", result: "match" });
    const { verdict } = classifyVerdict(i);
    expect(verdict).toBe("invalid-missing-evidence");
  });

  test("missing Pen binding is invalid-unbound", () => {
    const { verdict } = classifyVerdict(input({ binding: null }));
    expect(verdict).toBe("invalid-unbound");
  });

  test("stale Pen revision or blob is invalid-stale-reference", () => {
    const i = input();
    i.binding!.penBlob = "0".repeat(40);
    expect(classifyVerdict(i).verdict).toBe("invalid-stale-reference");
    const j = input();
    j.expected.frameNodeId = "otherFrame";
    expect(classifyVerdict(j).verdict).toBe("invalid-stale-reference");
  });

  test("state mismatches are invalid-state", () => {
    for (const mutate of [
      (i: VerdictInput) => { i.candidate.theme = "light"; },
      (i: VerdictInput) => { i.candidate.dpr = 1; },
      (i: VerdictInput) => { i.candidate.fixture = "other"; },
      (i: VerdictInput) => { i.candidate.state = "other"; },
      (i: VerdictInput) => { i.candidate.viewport = { width: 1280, height: 800 }; },
    ]) {
      const i = input();
      mutate(i);
      expect(classifyVerdict(i).verdict).toBe("invalid-state");
    }
  });

  test("not-present candidate is blocked-not-present", () => {
    const i = input();
    i.candidate.present = false;
    expect(classifyVerdict(i).verdict).toBe("blocked-not-present");
  });

  test("missing region evidence is invalid-missing-evidence", () => {
    const i = input();
    i.evidence = i.evidence.filter((e) => !(e.region === "canvas" && e.axis === "image"));
    expect(classifyVerdict(i).verdict).toBe("invalid-missing-evidence");
  });

  test("unmeasured results do not satisfy a region", () => {
    const i = input();
    for (const e of i.evidence) if (e.region === "canvas" && e.axis === "image") e.result = "unmeasured";
    expect(classifyVerdict(i).verdict).toBe("invalid-missing-evidence");
  });

  test("required independent review blocks acceptance until reviewed", () => {
    const i = input();
    i.regions[1].requiresReview = true;
    for (const e of i.evidence) if (e.region === "canvas" && e.axis === "image") e.independentReview = false;
    expect(classifyVerdict(i).verdict).toBe("blocked-review");
  });

  test("arbitrary masks are rejected at spec validation", () => {
    const i = input();
    // @ts-expect-error — deliberately invalid mask
    i.regions[0].mask = "hide-the-bad-parts";
    const { verdict, reasons } = classifyVerdict(i);
    expect(verdict).toBe("invalid-spec");
    expect(reasons[0]).toContain("predefined mask");
  });

  test("evidence for undeclared regions is rejected", () => {
    const i = input();
    i.evidence.push({ region: "undeclared", axis: "image", method: "x", basis: "pen", result: "match" });
    expect(classifyVerdict(i).verdict).toBe("invalid-spec");
  });
});
