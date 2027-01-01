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
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createHash } from "node:crypto";
import { deflateSync } from "node:zlib";
import { fixtureSnapshotSha256, ISOLATED_WINDOWS_CAPTURE_TOOL, observeCapture, PRESENTED_WINDOWS_CAPTURE_TOOL, type CaptureShell } from "./capture/observation.ts";
import { loadVerifiedReference } from "./pen-manifest.ts";
import { classifyVerdict, verifyExportCapture, type VerdictInput } from "./verdict.ts";

function solidPng(width: number, height: number): Buffer {
  const chunk = (type: string, data: Buffer) => {
    const bytes = Buffer.alloc(12 + data.length);
    bytes.writeUInt32BE(data.length);
    bytes.write(type, 4, "ascii");
    data.copy(bytes, 8);
    bytes.writeUInt32BE(Bun.hash.crc32(bytes.subarray(4, -4)), bytes.length - 4);
    return bytes;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(Buffer.alloc((width + 1) * height))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

const PNG_2X = solidPng(2880, 1800);

const PEN = { commit: "c".repeat(40), blob: "b".repeat(40) };
const PANE_ITEMS = [
  { action: "focus", highlighted: false },
  { action: "split-right", highlighted: true },
  { action: "split-down", highlighted: false },
  { action: "zoom", highlighted: false },
  { action: "toggle-right-click-passthrough", highlighted: false },
  { action: "details", highlighted: false },
  { action: "copy-output", highlighted: false },
  { action: "edit-scrollback", highlighted: false },
  { action: "clear", highlighted: false },
  { action: "close", highlighted: false },
] satisfies NonNullable<CaptureShell["overlays"][number]["paneItems"]>;

const SHELL: CaptureShell = {
  machine: "local", canvas: "live", workspaceId: "w1", tabId: "t1",
  focusedPaneId: "p1", visiblePaneIds: ["p1", "p2"], zoomed: false,
  sidebarOpen: true, rightPanel: "closed", overlays: [],
};

function input(overrides: Partial<VerdictInput> = {}): VerdictInput {
  return {
    binding: {
      penCommit: PEN.commit,
      penBlob: PEN.blob,
      frame: { nodeId: "rQn7x", exportSha256: "e".repeat(64), width: 1440, height: 924 },
    },
    candidate: {
      sha: "a".repeat(40),
      tool: "scripts/capture/cpui.sh",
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
      fixtureSha256: "7".repeat(64),
      state: "workspace-view",
      shell: { ...SHELL },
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

  // #1494: OS-owned chrome hue allowance — conditional, proof-bound,
  // review-gated; never a substitute for literal Pen RGB elsewhere.
  const OS_CONTROL = {
    osBuild: "25G83",
    appearance: "dark" as const,
    active: true,
    productHue: [136, 136, 136] as [number, number, number],
    standardCaptureSha256: "9".repeat(64),
    standardHue: [136, 136, 136] as [number, number, number],
  };

  function hueInput(): VerdictInput {
    const i = input();
    i.regions.push({
      name: "capsule", basis: "pen-node", penNode: "O5yrr",
      axes: ["material"], requiresReview: true,
      osOwnedHue: { control: "traffic-lights", platform: "macos", axes: ["material"] },
    });
    i.evidence.push({
      region: "capsule", axis: "material", method: "standard-control-compare",
      basis: "pen", result: "match", independentReview: true,
      osOwnedHueMatch: true, osControl: { ...OS_CONTROL },
    });
    return i;
  }

  test("accepts an OS-owned hue match backed by standard-control proof", () => {
    expect(classifyVerdict(hueInput()).verdict).toBe("accept");
  });

  test("literal Pen match on the same axis still accepts without the allowance", () => {
    const i = hueInput();
    const e = i.evidence.find((item) => item.region === "capsule")!;
    delete e.osOwnedHueMatch;
    delete e.osControl;
    expect(classifyVerdict(i).verdict).toBe("accept");
  });

  test("osOwnedHueMatch without osControl proof fails closed", () => {
    const i = hueInput();
    delete i.evidence.find((item) => item.region === "capsule")!.osControl;
    const { verdict, reasons } = classifyVerdict(i);
    expect(verdict).toBe("invalid-spec");
    expect(reasons.join(" ")).toContain("osControl proof");
  });

  test("osOwnedHueMatch requires independent review and a match result", () => {
    for (const mutate of [
      (e: VerdictInput["evidence"][number]) => { e.independentReview = false; },
      (e: VerdictInput["evidence"][number]) => { e.result = "mismatch"; },
      (e: VerdictInput["evidence"][number]) => { e.basis = "electron"; },
    ]) {
      const i = hueInput();
      mutate(i.evidence.find((item) => item.region === "capsule")!);
      expect(classifyVerdict(i).verdict).toBe("invalid-spec");
    }
  });

  test("osOwnedHueMatch is rejected where the region declares no allowance", () => {
    const i = hueInput();
    i.regions.find((r) => r.name === "capsule")!.osOwnedHue = undefined;
    expect(classifyVerdict(i).verdict).toBe("invalid-spec");

    const j = hueInput();
    j.regions.find((r) => r.name === "capsule")!.osOwnedHue!.axes = ["token"];
    expect(classifyVerdict(j).verdict).toBe("invalid-spec");
  });

  test("osControl proof without an osOwnedHueMatch claim is rejected", () => {
    const i = hueInput();
    const e = i.evidence.find((item) => item.region === "capsule")!;
    delete e.osOwnedHueMatch;
    expect(classifyVerdict(i).verdict).toBe("invalid-spec");
  });

  test("osOwnedHue declaration requires review and hue-scoped axes", () => {
    const i = hueInput();
    i.regions.find((r) => r.name === "capsule")!.requiresReview = false;
    expect(classifyVerdict(i).verdict).toBe("invalid-spec");

    const j = hueInput();
    // @ts-expect-error — geometry can never be hue-justified
    j.regions.find((r) => r.name === "capsule")!.osOwnedHue!.axes = ["geometry"];
    expect(classifyVerdict(j).verdict).toBe("invalid-spec");
  });

  test("osControl proof must record identical OS state and valid fields", () => {
    for (const mutate of [
      (p: typeof OS_CONTROL) => { p.active = false; },
      (p: typeof OS_CONTROL) => { (p as { appearance: string }).appearance = "light"; },
      (p: typeof OS_CONTROL) => { p.osBuild = ""; },
      (p: typeof OS_CONTROL) => { p.standardCaptureSha256 = "not-a-digest"; },
      (p: typeof OS_CONTROL) => { p.productHue = [300, 0, 0] as [number, number, number]; },
    ]) {
      const i = hueInput();
      const e = i.evidence.find((item) => item.region === "capsule")!;
      e.osControl = { ...OS_CONTROL };
      mutate(e.osControl);
      expect(classifyVerdict(i).verdict).toBe("invalid-spec");
    }
  });

  test("a hue divergence from the standard control rejects as a real defect", () => {
    const i = hueInput();
    i.evidence.find((item) => item.region === "capsule")!.osControl!.standardHue = [255, 0, 0];
    const { verdict, reasons } = classifyVerdict(i);
    expect(verdict).toBe("reject-mismatch");
    expect(reasons[0]).toContain("OS-owned hue");
  });

  test("a literal Pen mismatch on the same axis still rejects ahead of the allowance", () => {
    const i = hueInput();
    i.evidence.push({
      region: "capsule", axis: "material", method: "region-diff",
      basis: "pen", result: "mismatch", detail: "capsule fill diverges",
    });
    const { verdict, reasons } = classifyVerdict(i);
    expect(verdict).toBe("reject-mismatch");
    expect(reasons.join(" ")).toContain("capsule/material");
  });

  test("non-boolean review and hue flags are rejected at spec validation", () => {
    for (const mutate of [
      (e: VerdictInput["evidence"][number]) => { (e as { osOwnedHueMatch: unknown }).osOwnedHueMatch = "yes"; },
      (e: VerdictInput["evidence"][number]) => { (e as { independentReview: unknown }).independentReview = 1; },
    ]) {
      const i = hueInput();
      mutate(i.evidence.find((item) => item.region === "capsule")!);
      expect(classifyVerdict(i).verdict).toBe("invalid-spec");
    }
  });

  // #1524: accepted product-side divergence — declared elements only,
  // review-gated, never a substitute for a literal mismatch.
  function divergenceInput(): VerdictInput {
    const i = input();
    i.regions.push({
      name: "tab-strip", basis: "pen-node", penNode: "oYxBP",
      axes: ["structure"], requiresReview: true,
      acceptedDivergence: {
        issue: "#1511",
        elements: ["tab-add-button", "hide-panel-button", "chip-close"],
        axes: ["structure"],
      },
    });
    i.evidence.push({
      region: "tab-strip", axis: "structure", method: "ax-tree+review",
      basis: "pen", result: "match", independentReview: true,
      divergenceMatch: true,
    });
    return i;
  }

  test("accepts a divergence-backed match on a declared region and axis", () => {
    expect(classifyVerdict(divergenceInput()).verdict).toBe("accept");
  });

  test("literal Pen match on the same axis still accepts without the allowance", () => {
    const i = divergenceInput();
    const e = i.evidence.find((item) => item.region === "tab-strip")!;
    delete e.divergenceMatch;
    expect(classifyVerdict(i).verdict).toBe("accept");
  });

  test("divergenceMatch requires independent review, pen basis and a match", () => {
    for (const mutate of [
      (e: VerdictInput["evidence"][number]) => { e.independentReview = false; },
      (e: VerdictInput["evidence"][number]) => { e.result = "mismatch"; },
      (e: VerdictInput["evidence"][number]) => { e.basis = "electron"; },
    ]) {
      const i = divergenceInput();
      mutate(i.evidence.find((item) => item.region === "tab-strip")!);
      expect(classifyVerdict(i).verdict).toBe("invalid-spec");
    }
  });

  test("divergenceMatch is rejected where the region declares no allowance", () => {
    const i = divergenceInput();
    i.regions.find((r) => r.name === "tab-strip")!.acceptedDivergence = undefined;
    expect(classifyVerdict(i).verdict).toBe("invalid-spec");

    const j = divergenceInput();
    j.regions.find((r) => r.name === "tab-strip")!.acceptedDivergence!.axes = ["geometry"];
    expect(classifyVerdict(j).verdict).toBe("invalid-spec");
  });

  test("acceptedDivergence declaration requires issue, elements and valid axes", () => {
    for (const mutate of [
      (d: NonNullable<import("./verdict.ts").AcceptedDivergence>) => { d.issue = ""; },
      (d: NonNullable<import("./verdict.ts").AcceptedDivergence>) => { d.elements = []; },
      (d: NonNullable<import("./verdict.ts").AcceptedDivergence>) => { d.axes = []; },
    ]) {
      const i = divergenceInput();
      mutate(i.regions.find((r) => r.name === "tab-strip")!.acceptedDivergence!);
      expect(classifyVerdict(i).verdict).toBe("invalid-spec");
    }
  });

  test("a literal mismatch on the same axis still rejects ahead of the allowance", () => {
    const i = divergenceInput();
    i.evidence.push({
      region: "tab-strip", axis: "structure", method: "ax-tree",
      basis: "pen", result: "mismatch", detail: "tab order diverges",
    });
    const { verdict, reasons } = classifyVerdict(i);
    expect(verdict).toBe("reject-mismatch");
    expect(reasons.join(" ")).toContain("tab-strip/structure");
  });
});

// These are artifact-binding tests. The sample bytes carry no product verdict.
describe("verifyExportCapture", () => {
  const reference = loadVerifiedReference();
  const capture = PNG_2X;
  const candidateSha = "a".repeat(40);

  const observed = {
    tool: "scripts/capture/cpui.sh" as const,
    sha: candidateSha,
    viewport: { width: 1440, height: 900 },
    dpr: 2,
    present: true,
    captureSha256: createHash("sha256").update(capture).digest("hex"),
    fixture: { session: "ht3cpui", sha256: "7".repeat(64) },
    theme: "dark" as const,
    shell: SHELL,
  };

  function boundInput(): VerdictInput {
    const frame = reference.exports.find((item) => item.id === "rQn7x")!;
    const i = input();
    i.binding = {
      penCommit: reference.pen.commit,
      penBlob: reference.pen.blob,
      frame: { nodeId: frame.id, exportSha256: frame.sha256, width: frame.width, height: frame.height },
    };
    const localProof = [
      ["O5yrr", "material"], ["ZbYJS", "material"],
      ["WBFFh", "component-state"], ["n1Q3Sq", "component-state"],
      ["Z5bWCc", "component-state"], ["s6LXYW", "component-state"], ["n5elvD", "component-state"],
    ] as const;
    for (const [node, axis] of localProof) {
      i.regions.push({ name: node, basis: "pen-node", penNode: node, axes: [axis], requiresReview: true });
      i.evidence.push({
        region: node, axis, method: "local-comparison-fixture",
        basis: "pen", result: "match", independentReview: true,
      });
    }
    i.expected.penCommit = reference.pen.commit;
    i.expected.penBlob = reference.pen.blob;
    i.candidate.captureSha256 = createHash("sha256").update(capture).digest("hex");
    return i;
  }

  test("accepts matching reference and candidate bytes with reviewed evidence", async () => {
    expect((await verifyExportCapture(boundInput(), reference, capture, candidateSha, observed)).verdict).toBe("accept");
  });

  test("rejects a shell contract that omits raised material or a shelf instance", async () => {
    for (const node of ["ZbYJS", "WBFFh", "Z5bWCc"]) {
      const i = boundInput();
      i.regions = i.regions.filter((region) => region.penNode !== node);
      i.evidence = i.evidence.filter((item) => item.region !== node);
      const verdict = await verifyExportCapture(i, reference, capture, candidateSha, observed);
      expect(verdict.verdict).toBe("invalid-spec");
      expect(verdict.reasons.join(" ")).toContain(node);
    }
  });

  test("requires unmasked independent material and shelf-state comparisons", async () => {
    const masked = boundInput();
    masked.regions.find((region) => region.penNode === "ZbYJS")!.mask = "window-shadow";
    expect((await verifyExportCapture(masked, reference, capture, candidateSha, observed)).verdict).toBe("invalid-spec");

    const unreviewed = boundInput();
    unreviewed.evidence.find((item) => item.region === "WBFFh")!.independentReview = false;
    expect((await verifyExportCapture(unreviewed, reference, capture, candidateSha, observed)).verdict).toBe("blocked-review");

    const mismatch = boundInput();
    const material = mismatch.evidence.find((item) => item.region === "ZbYJS")!;
    material.result = "mismatch";
    material.detail = "flat fill has no shadow or highlight";
    expect((await verifyExportCapture(mismatch, reference, capture, candidateSha, observed)).verdict).toBe("reject-mismatch");
  });

  test("rejects geometry-only proof for glass overlays", async () => {
    for (const [frameId, node] of [["FO9PY", "sokjy"], ["hg349", "L6HLa"], ["hNwFL", "HC7QF"], ["nuoTs", "NnxDT"], ["aP21x", "Y8VsG"]]) {
      const i = boundInput();
      const frame = reference.exports.find((item) => item.id === frameId)!;
      i.expected.frameNodeId = frameId;
      i.binding!.frame = { nodeId: frameId, exportSha256: frame.sha256, width: frame.width, height: frame.height };
      i.regions.push({ name: node, basis: "pen-node", penNode: node, axes: ["geometry"] });
      i.evidence.push({ region: node, axis: "geometry", basis: "pen", method: "fixture", result: "match" });
      const verdict = await verifyExportCapture(i, reference, capture, candidateSha, observed);
      expect(verdict.verdict).toBe("invalid-spec");
      expect(verdict.reasons).toHaveLength(2);
    }
  });

  test("requires the capture's PNG dimensions to match the scenario despite matching sidecar metadata", async () => {
    for (const [bytes, verdict] of [
      [Buffer.from("not a PNG"), "invalid-missing-evidence"],
      [solidPng(2881, 1800), "invalid-state"],
    ] as const) {
      const i = boundInput();
      const digest = createHash("sha256").update(bytes).digest("hex");
      i.candidate.captureSha256 = digest;
      expect((await verifyExportCapture(i, reference, bytes, candidateSha, { ...observed, captureSha256: digest })).verdict)
        .toBe(verdict);
    }
  });

  test("requires intact PNG chunks and decodable image data even with matching digests", async () => {
    const badChecksum = Buffer.from(capture);
    const idatOffset = 33; // The fixture's only IDAT immediately follows IHDR.
    const dataOffset = idatOffset + 8;
    const checksumOffset = dataOffset + capture.readUInt32BE(idatOffset);
    badChecksum.writeUInt32BE((capture.readUInt32BE(checksumOffset) ^ 1) >>> 0, checksumOffset);
    const badPixels = Buffer.from(capture);
    badPixels.fill(0, dataOffset, checksumOffset);
    badPixels.writeUInt32BE(Bun.hash.crc32(badPixels.subarray(idatOffset + 4, checksumOffset)), checksumOffset);
    for (const bytes of [
      capture.subarray(0, -12), // Missing the complete IEND chunk.
      badChecksum,
      badPixels,
    ]) {
      const i = boundInput();
      const digest = createHash("sha256").update(bytes).digest("hex");
      i.candidate.captureSha256 = digest;
      const verdict = await verifyExportCapture(i, reference, bytes, candidateSha, { ...observed, captureSha256: digest });
      expect(verdict.verdict).toBe("invalid-missing-evidence");
    }
  });

  test("rejects absent, substituted or uncontracted exports despite matching verdict metadata", async () => {
    for (const mutate of [
      (i: VerdictInput) => { delete i.expected.frameNodeId; i.binding!.frame = null; },
      (i: VerdictInput) => { i.binding!.frame!.exportSha256 = "0".repeat(64); },
      (i: VerdictInput) => { i.binding!.frame!.width += 1; },
      (i: VerdictInput) => { i.expected.penCommit = i.binding!.penCommit = "0".repeat(40); },
    ]) {
      const i = boundInput();
      mutate(i);
      expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("invalid-stale-reference");
    }
  });

  test("rejects stale candidate SHA and missing or tampered image digests", async () => {
    const i = boundInput();
    expect((await verifyExportCapture(i, reference, capture, "b".repeat(40), observed)).verdict).toBe("invalid-state");
    expect((await verifyExportCapture(i, reference, Buffer.from("other"), candidateSha, observed)).verdict).toBe("invalid-missing-evidence");
    delete i.candidate.captureSha256;
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("invalid-missing-evidence");
  });

  test("rejects absent and mismatched observations independently of reviewed evidence", async () => {
    const i = boundInput();
    expect((await verifyExportCapture(i, reference, capture, candidateSha, null)).verdict).toBe("invalid-missing-evidence");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, captureSha256: "0" })).verdict).toBe("invalid-missing-evidence");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, sha: "0" })).verdict).toBe("invalid-state");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, dpr: null })).verdict).toBe("invalid-state");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, present: false })).verdict).toBe("blocked-not-present");
  });

  test("isolated Windows pixels cannot stand in for a presented window", async () => {
    const i = boundInput();
    i.candidate.tool = ISOLATED_WINDOWS_CAPTURE_TOOL;
    // Even a sidecar incorrectly claiming presentation cannot qualify this producer.
    expect((await verifyExportCapture(i, reference, capture, candidateSha, {
      ...observed,
      tool: ISOLATED_WINDOWS_CAPTURE_TOOL,
      present: true,
    })).verdict).toBe("blocked-not-present");
  });

  test("the presented Windows producer qualifies like the macOS one", async () => {
    const i = boundInput();
    i.candidate.tool = PRESENTED_WINDOWS_CAPTURE_TOOL;
    expect((await verifyExportCapture(i, reference, capture, candidateSha, {
      ...observed,
      tool: PRESENTED_WINDOWS_CAPTURE_TOOL,
    })).verdict).toBe("accept");
    // An unregistered producer string still cannot qualify.
    i.candidate.tool = "scripts/visual/capture/windows.ps1.bak";
    expect((await verifyExportCapture(i, reference, capture, candidateSha, {
      ...observed,
      tool: "scripts/visual/capture/windows.ps1.bak",
    } as never)).verdict).toBe("blocked-not-present");
  });

  test("requires a stable snapshot of the named herdr fixture from capture time", async () => {
    const i = boundInput();
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, fixture: null })).verdict).toBe("invalid-missing-evidence");
    for (const fixture of [
      { ...observed.fixture, session: "another" },
      { ...observed.fixture, sha256: "1".repeat(64) },
    ]) {
      expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, fixture })).verdict).toBe("invalid-state");
    }
    delete i.expected.fixtureSha256;
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("invalid-spec");
  });

  test("requires the running product's observed theme to match the reviewed theme", async () => {
    const i = boundInput();
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, theme: null })).verdict).toBe("invalid-missing-evidence");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, theme: "light" })).verdict).toBe("invalid-state");
  });

  test("the same fixture and scenario label cannot hide a different rendered shell state", async () => {
    const i = boundInput();
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: null })).verdict).toBe("invalid-missing-evidence");
    for (const shell of [
      { ...SHELL, workspaceId: "w2" },
      { ...SHELL, tabId: "t2" },
      { ...SHELL, visiblePaneIds: ["p1"], zoomed: true },
      { ...SHELL, focusedPaneId: "p2" },
      { ...SHELL, sidebarOpen: false },
      { ...SHELL, rightPanel: "docked" as const },
    ]) {
      expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell })).verdict).toBe("invalid-state");
    }
    delete i.expected.shell;
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("invalid-spec");
  });

  test("compares rendered overlay kind, target and stacking order", async () => {
    const i = boundInput();
    const paneMenu = { kind: "pane-menu" as const, machineId: "local", targetId: "p2", paneItems: PANE_ITEMS };
    const palette = { kind: "command-palette" as const, machineId: null, targetId: null };
    i.expected.shell = { ...SHELL, overlays: [paneMenu, palette] };
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: i.expected.shell })).verdict).toBe("accept");
    for (const overlays of [[paneMenu], [palette, paneMenu], [{ ...paneMenu, targetId: "p1" }, palette]]) {
      expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: { ...SHELL, overlays } })).verdict).toBe("invalid-state");
    }
    const malformed = { ...SHELL, overlays: [null] } as unknown as CaptureShell;
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: malformed })).verdict).toBe("invalid-missing-evidence");
  });

  test("requires the device add tooltip on the reviewed machine", async () => {
    const i = boundInput();
    const tooltip = { kind: "device-add-tooltip" as const, machineId: "remote", targetId: null };
    i.expected.shell = { ...SHELL, overlays: [tooltip] };
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: i.expected.shell })).verdict).toBe("accept");
    for (const overlays of [[], [{ ...tooltip, machineId: "local" }]]) {
      const shell = { ...SHELL, overlays };
      expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell })).verdict).toBe("invalid-state");
    }
  });

  test("binds the device menu's connection action and highlight", async () => {
    const i = boundInput();
    const menu: CaptureShell["overlays"][number] = {
      kind: "device-menu", machineId: "lab", targetId: null,
      deviceItems: [{ action: "disconnect", highlighted: true }, { action: "new-workspace", highlighted: false }],
    };
    i.expected.shell = { ...SHELL, overlays: [menu] };
    const observe = async (actual: CaptureShell["overlays"][number]) => (await verifyExportCapture(
      i, reference, capture, candidateSha, { ...observed, shell: { ...SHELL, overlays: [actual] } },
    )).verdict;
    expect(await observe(menu)).toBe("accept");
    expect(await observe({ ...menu, deviceItems: undefined })).toBe("invalid-missing-evidence");
    expect(await observe({ ...menu, deviceItems: [{ action: "connect", highlighted: true }, menu.deviceItems![1]] })).toBe("invalid-state");
    expect(await observe({ ...menu, deviceItems: [{ action: "disconnect", highlighted: false }, menu.deviceItems![1]] })).toBe("invalid-state");
  });

  test("binds the workspace menu target, action order and highlight", async () => {
    const i = boundInput();
    const workspaceItems = [
      { action: "focus", highlighted: false },
      { action: "rename", highlighted: true },
      { action: "new-workspace", highlighted: false },
      { action: "copy-id", highlighted: false },
      { action: "close", highlighted: false },
    ] satisfies NonNullable<CaptureShell["overlays"][number]["workspaceItems"]>;
    const menu: CaptureShell["overlays"][number] = {
      kind: "workspace-menu", machineId: "local", targetId: "w1", workspaceItems,
    };
    i.expected.shell = { ...SHELL, overlays: [menu] };
    const observe = async (actual: CaptureShell["overlays"][number]) => (await verifyExportCapture(
      i, reference, capture, candidateSha, { ...observed, shell: { ...SHELL, overlays: [actual] } },
    )).verdict;
    expect(await observe(menu)).toBe("accept");
    expect(await observe({ ...menu, workspaceItems: undefined })).toBe("invalid-missing-evidence");
    expect(await observe({ ...menu, workspaceItems: workspaceItems.toReversed() })).toBe("invalid-missing-evidence");
    expect(await observe({ ...menu, targetId: "w2" })).toBe("invalid-state");
    expect(await observe({
      ...menu, workspaceItems: workspaceItems.map((item) => ({ ...item, highlighted: false })),
    })).toBe("invalid-state");
  });

  test("binds the pane menu zoom action and the highlighted item", async () => {
    const i = boundInput();
    const menu: CaptureShell["overlays"][number] = {
      kind: "pane-menu", machineId: "local", targetId: "p2", paneItems: PANE_ITEMS,
    };
    i.expected.shell = { ...SHELL, overlays: [menu] };
    const observe = async (paneItems: typeof menu.paneItems) => (await verifyExportCapture(
      i, reference, capture, candidateSha,
      { ...observed, shell: { ...SHELL, overlays: [{ ...menu, paneItems }] } },
    )).verdict;
    expect(await observe(PANE_ITEMS)).toBe("accept");
    expect(await observe(undefined)).toBe("invalid-missing-evidence");
    expect(await observe(PANE_ITEMS.toReversed())).toBe("invalid-missing-evidence");
    expect(await observe(PANE_ITEMS.map((item) => item.action === "zoom" ? { ...item, action: "unzoom" } : item))).toBe("invalid-state");
    expect(await observe(PANE_ITEMS.map((item) => ({ ...item, highlighted: false })))).toBe("invalid-state");
  });

  test("requires the reviewed tab menu's disabled and highlighted variants", async () => {
    const i = boundInput();
    const tabItems = [
      { action: "focus", enabled: false, highlighted: false },
      { action: "rename", enabled: true, highlighted: true },
      { action: "move-left", enabled: false, highlighted: false },
      { action: "move-right", enabled: true, highlighted: false },
      { action: "close", enabled: true, highlighted: false },
    ] as const;
    const menu = { kind: "tab-menu" as const, machineId: "local", targetId: "t1", tabItems: [...tabItems] };
    i.expected.shell = { ...SHELL, overlays: [menu] };
    const observe = async (changed: CaptureShell["overlays"][number]) => (await verifyExportCapture(
      i, reference, capture, candidateSha, { ...observed, shell: { ...SHELL, overlays: [changed] } },
    )).verdict;
    expect(await observe(menu)).toBe("accept");
    expect(await observe({ ...menu, tabItems: undefined })).toBe("invalid-missing-evidence");
    expect(await observe({ ...menu, tabItems: [{ ...tabItems[0], enabled: true }, ...tabItems.slice(1)] })).toBe("invalid-state");
    expect(await observe({ ...menu, tabItems: [tabItems[0], { ...tabItems[1], highlighted: false }, ...tabItems.slice(2)] })).toBe("invalid-state");
    expect(await observe({ ...menu, tabItems: [{ ...tabItems[0], highlighted: true }, ...tabItems.slice(1)] })).toBe("invalid-missing-evidence");
  });

  test("blocks a review recorded on an axis outside the scenario", async () => {
    const i = boundInput();
    for (const item of i.evidence) item.independentReview = false;
    i.evidence.push({ region: "sidebar", axis: "image", method: "independent-review", basis: "pen", result: "match", independentReview: true });
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("blocked-review");
  });

  // #1494 review follow-up: an OS-owned hue claim is only as strong as
  // its artifacts — the standard-control capture must be supplied and
  // byte-verified, and the product observation must record the same OS
  // build with the app active.
  const STD_CAPTURE = solidPng(64, 64);
  const STD_DIGEST = createHash("sha256").update(STD_CAPTURE).digest("hex");

  function hueBoundInput(): VerdictInput {
    const i = boundInput();
    i.regions.push({
      name: "capsule", basis: "pen-node", penNode: "O5yrr",
      axes: ["material"], requiresReview: true,
      osOwnedHue: { control: "traffic-lights", platform: "macos", axes: ["material"] },
    });
    i.evidence.push({
      region: "capsule", axis: "material", method: "standard-control-compare",
      basis: "pen", result: "match", independentReview: true,
      osOwnedHueMatch: true,
      osControl: {
        osBuild: "25G83", appearance: "dark", active: true,
        productHue: [136, 136, 136], standardCaptureSha256: STD_DIGEST,
        standardHue: [136, 136, 136],
      },
    });
    return i;
  }

  const hueObserved = { ...observed, osBuild: "25G83", active: true };

  test("accepts an OS-owned hue claim only with byte-bound artifacts and observed OS state", async () => {
    const i = hueBoundInput();
    expect((await verifyExportCapture(i, reference, capture, candidateSha, hueObserved, [STD_CAPTURE])).verdict).toBe("accept");

    expect((await verifyExportCapture(i, reference, capture, candidateSha, hueObserved)).verdict).toBe("invalid-missing-evidence");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, hueObserved, [solidPng(32, 32)])).verdict).toBe("invalid-missing-evidence");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, hueObserved, [STD_CAPTURE, solidPng(32, 32)])).verdict).toBe("invalid-missing-evidence");

    for (const o of [
      { ...hueObserved, osBuild: null },
      { ...hueObserved, osBuild: "25G84" },
      { ...hueObserved, active: false },
      { ...hueObserved, active: null },
    ]) {
      expect((await verifyExportCapture(i, reference, capture, candidateSha, o, [STD_CAPTURE])).verdict).toBe("invalid-state");
    }
  });

  test("CLI uses the reviewed scenario and exits nonzero on a mismatch", async () => {
    const dir = mkdtempSync(join(tmpdir(), "hoxay-pen-verdict-"));
    try {
      const evidencePath = join(dir, "evidence.json");
      const contractPath = join(dir, "scenario.json");
      const capturePath = join(dir, "capture.png");
      const outPath = join(dir, "verdict.json");
      const i = boundInput();
      writeFileSync(evidencePath, JSON.stringify(i));
      writeFileSync(capturePath, capture);
      writeFileSync(`${capturePath}.json`, JSON.stringify(observed));
      const run = () => Bun.spawnSync([
        process.execPath, join(import.meta.dir, "verdict.ts"),
        evidencePath, contractPath, capturePath, candidateSha, outPath,
      ]);

      writeFileSync(contractPath, JSON.stringify({ expected: i.expected, regions: i.regions }));
      expect(run().exitCode).toBe(0);
      expect(JSON.parse(readFileSync(outPath, "utf8")).verdict).toBe("accept");

      writeFileSync(contractPath, JSON.stringify({ expected: { ...i.expected, state: "other-state" }, regions: i.regions }));
      expect(run().exitCode).toBe(1);
      expect(JSON.parse(readFileSync(outPath, "utf8")).verdict).toBe("invalid-state");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
test("capture observation derives DPR from pixels and clears presentation on resize or an offscreen window", () => {
  const png = PNG_2X;
  const sample = { width: 1440, height: 900, onscreen: true };
  const identity = { host: "cpui", commit: "a".repeat(40) };
  expect(observeCapture(identity, { before: sample, after: sample }, png)).toMatchObject({ dpr: 2, present: true });
  expect(observeCapture(identity, { before: sample, after: { ...sample, width: 1400 } }, png)).toMatchObject({ dpr: null, present: false });
  expect(observeCapture(identity, { before: sample, after: { ...sample, onscreen: false } }, png)).toMatchObject({ dpr: 2, present: false });
});

test("capture retains the reviewed fixture only when both snapshots agree", () => {
  const png = PNG_2X;
  const sample = { width: 1440, height: 900, onscreen: true };
  const window = { before: sample, after: sample };
  const identity = { host: "cpui", commit: "a".repeat(40) };
  const snapshot = {
    protocol: 2, workspaces: [{ workspace_id: "w1", label: "main" }],
    tabs: [], panes: [], layouts: [], agents: [],
  };
  const response = (state: unknown) => JSON.stringify({ id: "cli:api:snapshot", result: { type: "session_snapshot", snapshot: state } });
  const before = response(snapshot);
  const after = response({ ...snapshot, workspaces: [{ label: "main", workspace_id: "w1" }] });
  const observed = observeCapture(identity, window, png, { session: "ht3cpui", before, after });
  expect(observed.fixture).toEqual({ session: "ht3cpui", sha256: fixtureSnapshotSha256(before) });
  const changed = response({ ...snapshot, focused_workspace_id: "w2" });
  expect(observeCapture(identity, window, png, { session: "ht3cpui", before, after: changed }).fixture).toBeNull();
  expect(() => fixtureSnapshotSha256(response({ ...snapshot, panes: null }))).toThrow("expected a successful herdr session snapshot");
  expect(() => fixtureSnapshotSha256('{"id":"cli:api:snapshot","error":{"message":"disconnected"}}')).toThrow("expected a successful herdr session snapshot");
});

test("capture binds stable frame events to the launched build, PID and capture run", () => {
  const png = PNG_2X;
  const sample = { width: 1440, height: 900, onscreen: true };
  const commit = "a".repeat(40);
  const captureId = "c".repeat(32);
  const event = { stage: "app.capture_frame", captureId, pid: 17, commit, theme: "dark", shell: SHELL };
  const log = JSON.stringify(event);
  const previousRun = JSON.stringify({ ...event, captureId: "f".repeat(32), theme: "light" });
  const read = (after: string) => observeCapture(
    { host: "cpui", commit }, { before: sample, after: sample }, png, undefined,
    { captureId, pid: 17, before: log, after },
  );
  expect(read(`${previousRun}\n${log}`).theme).toBe("dark");
  expect(read(log).shell).toEqual(SHELL);
  expect(read(previousRun).theme).toBeNull();
  expect(read(JSON.stringify({ ...event, pid: 18 })).theme).toBeNull();
  expect(read(JSON.stringify({ ...event, commit: "b".repeat(40) })).theme).toBeNull();
  expect(read(`${log}\n${JSON.stringify({ ...event, theme: "light" })}\n${log}`).theme).toBeNull();
  const otherTab = JSON.stringify({ ...event, shell: { ...SHELL, tabId: "t2" } });
  expect(read(`${log}\n${otherTab}\n${log}`).shell).toBeNull();
  expect(read(JSON.stringify({ ...event, shell: { ...SHELL, focusedPaneId: "hidden" } })).shell).toBeNull();
  const paneMenu = { kind: "pane-menu" as const, machineId: "local", targetId: "p2", paneItems: PANE_ITEMS };
  const open = JSON.stringify({ ...event, shell: { ...SHELL, overlays: [paneMenu] } });
  const observeOverlay = (after: string) => observeCapture(
    { host: "cpui", commit }, { before: sample, after: sample }, png, undefined,
    { captureId, pid: 17, before: open, after },
  );
  expect(observeOverlay(open).shell?.overlays).toEqual([paneMenu]);
  expect(observeOverlay(`${open}\n${log}\n${open}`).shell).toBeNull();
});
