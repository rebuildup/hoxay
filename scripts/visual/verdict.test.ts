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
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createHash } from "node:crypto";
import { deflateSync } from "node:zlib";
import { fixtureSnapshotSha256, fixtureSocketPath, ISOLATED_WINDOWS_CAPTURE_TOOL, observeCapture, type CaptureShell } from "./capture-observation";
import { buildReference, diffReference, loadVerifiedReference } from "./pen-manifest";
import { classifyVerdict, reviewSubjectSha256, verifyExportCapture, type VerdictInput } from "./verdict";
function solidPng(width: number, height: number, firstPixel = 0): Buffer {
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
  const pixels = Buffer.alloc((width + 1) * height);
  pixels[1] = firstPixel;
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(pixels)),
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
  { action: "details", highlighted: false },
  { action: "copy-output", highlighted: false },
  { action: "edit-scrollback", highlighted: false },
  { action: "clear", highlighted: false },
  { action: "close", highlighted: false },
] satisfies NonNullable<CaptureShell["overlays"][number]["paneItems"]>;

const SHELL: CaptureShell = {
  machine: "local", canvas: "live", workspaceId: "w1", tabId: "t1",
  focusedPaneId: "p1", visiblePaneIds: ["p1", "p2", "p3"], zoomed: false,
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
});

// These are artifact-binding tests. The sample bytes carry no product verdict.
describe("verifyExportCapture", () => {
  const reference = loadVerifiedReference();
  const capture = PNG_2X;
  const candidateSha = "a".repeat(40);

  const observed = {
    tool: "scripts/capture22/cpui.sh" as const,
    sha: candidateSha,
    viewport: { width: 1440, height: 900 },
    dpr: 2,
    present: true,
    captureSha256: createHash("sha256").update(capture).digest("hex"),
    fixture: { session: "ht3cpui", sha256: "7".repeat(64) },
    theme: "dark" as const,
    shell: SHELL,
  };

  function recordIndependentReview(i: VerdictInput): VerdictInput {
    for (const item of i.evidence) {
      const region = i.regions.find((spec) => spec.name === item.region);
      if (item.independentReview && region) {
        item.review = { reviewer: "fixture-reviewer", subjectSha256: reviewSubjectSha256(i, region, item.axis) };
      }
    }
    return i;
  }

  function boundInput(frameId = "rQn7x"): VerdictInput {
    const frame = reference.exports.find((item) => item.id === frameId)!;
    const i = input();
    i.binding = {
      penCommit: reference.pen.commit,
      penBlob: reference.pen.blob,
      frame: { nodeId: frame.id, exportSha256: frame.sha256, width: frame.width, height: frame.height },
    };
    i.expected.penCommit = reference.pen.commit;
    i.expected.penBlob = reference.pen.blob;
    i.expected.frameNodeId = frame.id;
    i.expected.theme = i.candidate.theme = frame.theme;
    i.candidate.captureSha256 = createHash("sha256").update(capture).digest("hex");
    if (frameId !== "rQn7x") {
      for (const region of i.regions) region.penNode = frameId;
    }
    return recordIndependentReview(i);
  }

  test("accepts matching reference and candidate bytes with reviewed evidence", async () => {
    expect((await verifyExportCapture(boundInput(), reference, capture, candidateSha, observed)).verdict).toBe("accept");
  });

  test("an independent flag alone cannot authorize a presented capture", async () => {
    const i = boundInput();
    delete i.evidence.at(-1)!.review;
    const result = await verifyExportCapture(i, reference, capture, candidateSha, observed);
    expect(result.verdict).toBe("blocked-review");
  });

  test("rejects reuse of a review after the candidate pixels or build change", async () => {
    const changed = solidPng(2880, 1800, 1);
    const digest = createHash("sha256").update(changed).digest("hex");
    const i = boundInput();
    i.candidate.captureSha256 = digest;
    expect((await verifyExportCapture(i, reference, changed, candidateSha,
      { ...observed, captureSha256: digest })).verdict).toBe("blocked-review");
    i.candidate.captureSha256 = observed.captureSha256;
    const otherBuild = i.candidate.sha = "d".repeat(40);
    expect((await verifyExportCapture(i, reference, capture, otherBuild,
      { ...observed, sha: otherBuild })).verdict).toBe("blocked-review");
  });

  test("rejects reuse of a review for a different node, axis, scenario, or reference frame", async () => {
    const i = boundInput();
    const compare = (subject: VerdictInput) => verifyExportCapture(subject, reference, capture, candidateSha, observed);
    const changedNode = structuredClone(i);
    changedNode.regions[1]!.penNode = "k8KEr";
    const changedAxis = structuredClone(i);
    changedAxis.regions[1]!.axes = ["geometry", "review"];
    changedAxis.evidence.at(-1)!.axis = "review";
    const changedScenario = structuredClone(i);
    changedScenario.candidate.state = changedScenario.expected.state = "another-state";
    const changedFrame = boundInput("JoPwB");
    changedFrame.evidence.at(-1)!.review = i.evidence.at(-1)!.review;
    for (const subject of [changedNode, changedAxis, changedScenario, changedFrame]) {
      expect((await compare(subject)).verdict).toBe("blocked-review");
    }
    for (const subject of [changedNode, changedAxis, changedScenario, changedFrame]) {
      expect((await compare(recordIndependentReview(subject))).verdict).toBe("accept");
    }
  });

  test("regions bind to nodes in the exported Pen frame and its referenced components", async () => {
    const i = boundInput();
    i.regions[0]!.penNode = "g9rctj"; // The Sidebar component instantiated by k8KEr.
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("accept");
    const stale = structuredClone(reference);
    stale.pen.sha256 = "0".repeat(64);
    expect((await verifyExportCapture(i, stale, capture, candidateSha, observed)).verdict).toBe("invalid-stale-reference");
    for (const penNode of ["outside-mockup", "l4ophd", "NVin4"]) {
      i.regions[0]!.penNode = penNode;
      expect(await verifyExportCapture(i, reference, capture, candidateSha, observed)).toEqual({
        verdict: "invalid-spec",
        reasons: [`region sidebar: Pen node ${penNode} does not belong to export rQn7x`],
      });
    }
  });

  test("independent review must cover a declared regional axis tied to Pen", async () => {
    const i = boundInput();
    i.regions[1] = { name: "canvas", basis: "contract", axes: ["geometry", "image"] };
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("blocked-review");
  });

  test("enforces the Pen Window viewport even when the contract and capture agree on a different size", async () => {
    for (const viewport of [{ width: 1280, height: 800 }, { width: 1440, height: 924 }]) {
      const i = boundInput();
      i.expected.viewport = viewport;
      i.candidate.viewport = viewport;
      expect(await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, viewport }))
        .toEqual({ verdict: "invalid-spec", reasons: ["reviewed viewport differs from the Pen Window frame"] });
    }
  });

  test("binds dark and light reviews to the exported Pen themes", async () => {
    expect(reference.exports.filter(({ theme }) => theme === "light").map(({ id }) => id))
      .toEqual(["u67fpV", "hNwFL", "hg349"]);
    for (const id of ["rQn7x", "u67fpV"]) {
      const i = boundInput(id);
      const shell = id === "u67fpV" ? { ...SHELL, machine: "lab", zoomed: true, visiblePaneIds: ["p1"] } : SHELL;
      i.expected.shell = shell;
      expect((await verifyExportCapture(recordIndependentReview(i), reference, capture, candidateSha, { ...observed, theme: i.expected.theme, shell })).verdict)
        .toBe("accept");
      const wrongTheme = i.expected.theme === "dark" ? "light" : "dark";
      i.expected.theme = i.candidate.theme = wrongTheme;
      expect(await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, theme: wrongTheme }))
        .toEqual({ verdict: "invalid-spec", reasons: ["reviewed theme differs from the Pen frame"] });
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

  test("a panel-only export keeps the independently reviewed host window viewport", async () => {
    const i = boundInput("JoPwB");
    const frame = reference.exports.find((item) => item.id === "JoPwB")!;
    expect(frame.windowViewport).toBeNull();
    i.regions[0]!.penNode = "l4ophd";
    i.regions[1]!.penNode = "dCxRX";
    expect((await verifyExportCapture(recordIndependentReview(i), reference, capture, candidateSha, observed)).verdict).toBe("accept");
  });

  test("the committed reference cannot remove or substitute a Window viewport", () => {
    const fresh = buildReference();
    for (const viewport of [null, { width: 1440, height: 924 }]) {
      const candidateReference = structuredClone(reference);
      candidateReference.exports.find((item) => item.id === "rQn7x")!.windowViewport = viewport;
      expect(diffReference(candidateReference, fresh)).toEqual([expect.stringContaining("export rQn7x.windowViewport:")]);
    }
  });

  test("the committed reference cannot relabel a light Pen export", () => {
    const candidateReference = structuredClone(reference);
    candidateReference.exports.find((item) => item.id === "u67fpV")!.theme = "dark";
    expect(diffReference(candidateReference, buildReference())).toEqual([expect.stringContaining("export u67fpV.theme:")]);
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

  test("a matching unqualified capture producer cannot claim presentation", async () => {
    for (const tool of [ISOLATED_WINDOWS_CAPTURE_TOOL, "unknown"]) {
      const i = boundInput();
      i.candidate.tool = tool;
      const sample = JSON.parse(JSON.stringify({ ...observed, tool }));
      expect((await verifyExportCapture(i, reference, capture, candidateSha, sample)).verdict).toBe("blocked-not-present");
    }
  });

  test("the macOS-only capture producer cannot qualify Windows window exports", async () => {
    const cases = [
      ["B1BIYI", "windowed", true],
      ["IvaOi", "maximized", true],
      ["Po1RF", "fullscreen", false],
    ] as const;
    for (const [id, mode, sidebarHeaderVisible] of cases) {
      const i = boundInput(id);
      const shell: CaptureShell = { ...SHELL, rightPanel: id === "B1BIYI" ? "docked" : "closed" };
      i.expected.shell = shell;
      const sample = { ...observed, shell, window: { platform: "windows", mode, sidebarHeaderVisible } };
      expect((await verifyExportCapture(i, reference, capture, candidateSha, sample)).verdict).toBe("blocked-not-present");
    }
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

  const docked: CaptureShell = { ...SHELL, rightPanel: "docked", visiblePaneIds: ["p1", "p2"] };
  const zoomed: CaptureShell = { ...SHELL, machine: "lab", zoomed: true, visiblePaneIds: ["p1"] };
  const settings: CaptureShell = { ...SHELL, canvas: "settings", visiblePaneIds: [], focusedPaneId: null };
  const offline: CaptureShell = { ...SHELL, machine: "lab", canvas: "down", visiblePaneIds: [], focusedPaneId: null };
  const collapsed: CaptureShell = { ...SHELL, sidebarOpen: false };
  const unexpectedMenu: CaptureShell["overlays"] = [
    { kind: "keyboard-help", machineId: null, targetId: null },
  ];
  const shellCases: [string, CaptureShell, Partial<CaptureShell>[]][] = [
    ["rQn7x", SHELL, [
      { visiblePaneIds: ["p1", "p2"] }, { sidebarOpen: false }, { rightPanel: "docked" },
      { machine: "lab" }, { overlays: unexpectedMenu },
    ]],
    ["oEOh5", docked, [
      { rightPanel: "closed" }, { rightPanel: "sheet" }, { visiblePaneIds: ["p1"] },
      { sidebarOpen: false }, { machine: "lab" }, { zoomed: true }, { overlays: unexpectedMenu },
    ]],
    ["u67fpV", zoomed, [
      { zoomed: false }, { machine: "local" }, { visiblePaneIds: ["p1", "p2"] },
      { rightPanel: "docked" }, { overlays: unexpectedMenu },
    ]],
    ["TPVUE", settings, [{ canvas: "live" }, { overlays: unexpectedMenu }]],
    ["kFTd7", offline, [
      { canvas: "live" }, { canvas: "error" }, { machine: "local" }, { visiblePaneIds: ["p1"] },
      { rightPanel: "docked" }, { overlays: unexpectedMenu },
    ]],
    ["aP21x", collapsed, [
      { sidebarOpen: true }, { visiblePaneIds: ["p1"] }, { zoomed: true }, { rightPanel: "docked" },
      { machine: "lab" }, { overlays: unexpectedMenu },
    ]],
  ];
  for (const [id, good, wrongStates] of shellCases) {
    test(`binds frame ${id} to its Pen shell state even when both records agree`, async () => {
      const i = boundInput(id);
      const verify = async (shell: CaptureShell) => {
        i.expected.shell = shell;
        return (await verifyExportCapture(recordIndependentReview(i), reference, capture, candidateSha, {
          ...observed, theme: i.expected.theme, shell,
        })).verdict;
      };
      expect(await verify(good)).toBe("accept");
      if (id === "kFTd7") expect(await verify({ ...good, canvas: "stale" })).toBe("accept");
      for (const differing of wrongStates) {
        expect(await verify({ ...good, ...differing })).toBe("invalid-spec");
      }
    });
  }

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

  test("requires actual fullscreen and a visible header for the macOS fullscreen export", async () => {
    const i = boundInput("rN8DH");
    const window = { platform: "macos", mode: "fullscreen" as const, sidebarHeaderVisible: true };
    const actual = { ...observed, window };
    expect((await verifyExportCapture(i, reference, capture, candidateSha, actual)).verdict).toBe("accept");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict)
      .toBe("invalid-missing-evidence");
    expect((await verifyExportCapture(i, reference, capture, candidateSha, {
      ...actual, window: { ...window, platform: "windows" },
    })).verdict).toBe("blocked-not-present");
    for (const mismatch of [{ ...window, mode: "windowed" as const }, { ...window, sidebarHeaderVisible: false }]) {
      expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...actual, window: mismatch })).verdict)
        .toBe("invalid-state");
    }
    i.expected.shell = { ...SHELL, sidebarOpen: false };
    expect((await verifyExportCapture(i, reference, capture, candidateSha, {
      ...actual, shell: i.expected.shell,
    })).verdict).toBe("invalid-state");
  });

  test("requires the foreground overlay shown in each Pen overlay export", async () => {
    const cases: Record<string, CaptureShell["overlays"][number]> = {
      nuoTs: { kind: "command-palette", machineId: null, targetId: null },
      nhwoS: {
        kind: "workspace-menu", machineId: "local", targetId: "w1",
        workspaceItems: [
          { action: "focus", highlighted: false },
          { action: "rename", highlighted: true },
          { action: "new-workspace", highlighted: false },
          { action: "copy-id", highlighted: false },
          { action: "close", highlighted: false },
        ],
      },
      hNwFL: {
        kind: "device-menu", machineId: "lab", targetId: null,
        deviceItems: [{ action: "disconnect", highlighted: true }, { action: "new-workspace", highlighted: false }],
      },
      d8olD: {
        kind: "tab-menu", machineId: "local", targetId: "t1",
        tabItems: [
          { action: "focus", enabled: false, highlighted: false },
          { action: "rename", enabled: true, highlighted: true },
          { action: "move-left", enabled: false, highlighted: false },
          { action: "move-right", enabled: true, highlighted: false },
          { action: "close", enabled: true, highlighted: false },
        ],
      },
      CyyNH: { kind: "pane-menu", machineId: "local", targetId: "p2", paneItems: PANE_ITEMS },
      FO9PY: { kind: "agent-hover-card", machineId: "local", targetId: "p1" },
      hg349: { kind: "device-add-tooltip", machineId: "lab", targetId: null },
    };
    const help: CaptureShell["overlays"][number] = { kind: "keyboard-help", machineId: null, targetId: null };
    for (const [frameId, required] of Object.entries(cases)) {
      const i = boundInput(frameId);
      if (frameId === "d8olD") i.regions[1]!.penNode = "NVin4";
      const verify = async (overlays: CaptureShell["overlays"]) => {
        const shell = { ...SHELL, overlays };
        i.expected.shell = shell;
        return await verifyExportCapture(recordIndependentReview(i), reference, capture, candidateSha, { ...observed, theme: i.expected.theme, shell });
      };
      expect((await verify([required])).verdict).toBe("accept");
      expect((await verify([])).verdict).toBe("invalid-spec");
      expect((await verify([help])).verdict).toBe("invalid-spec");
      expect((await verify([required, help])).verdict).toBe("invalid-spec");
    }
  });

  test("compares rendered overlay kind, target and stacking order", async () => {
    const i = boundInput("nuoTs");
    const paneMenu = { kind: "pane-menu" as const, machineId: "local", targetId: "p2", paneItems: PANE_ITEMS };
    const palette = { kind: "command-palette" as const, machineId: null, targetId: null };
    i.expected.shell = { ...SHELL, overlays: [paneMenu, palette] };
    recordIndependentReview(i);
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: i.expected.shell })).verdict).toBe("accept");
    for (const overlays of [[paneMenu], [palette, paneMenu], [{ ...paneMenu, targetId: "p1" }, palette]]) {
      expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: { ...SHELL, overlays } })).verdict).toBe("invalid-state");
    }
    const malformed = { ...SHELL, overlays: [null] } as unknown as CaptureShell;
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, shell: malformed })).verdict).toBe("invalid-missing-evidence");
  });

  test("requires the device add tooltip on the reviewed machine", async () => {
    const i = boundInput("hg349");
    const tooltip = { kind: "device-add-tooltip" as const, machineId: "remote", targetId: null };
    i.expected.shell = { ...SHELL, overlays: [tooltip] };
    recordIndependentReview(i);
    expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, theme: i.expected.theme, shell: i.expected.shell })).verdict).toBe("accept");
    for (const overlays of [[], [{ ...tooltip, machineId: "local" }]]) {
      const shell = { ...SHELL, overlays };
      expect((await verifyExportCapture(i, reference, capture, candidateSha, { ...observed, theme: i.expected.theme, shell })).verdict).toBe("invalid-state");
    }
  });

  test("binds the device menu's connection action and highlight", async () => {
    const i = boundInput("hNwFL");
    const menu: CaptureShell["overlays"][number] = {
      kind: "device-menu", machineId: "lab", targetId: null,
      deviceItems: [{ action: "disconnect", highlighted: true }, { action: "new-workspace", highlighted: false }],
    };
    i.expected.shell = { ...SHELL, overlays: [menu] };
    recordIndependentReview(i);
    const observe = async (actual: CaptureShell["overlays"][number]) => (await verifyExportCapture(
      i, reference, capture, candidateSha, { ...observed, theme: i.expected.theme, shell: { ...SHELL, overlays: [actual] } },
    )).verdict;
    expect(await observe(menu)).toBe("accept");
    expect(await observe({ ...menu, deviceItems: undefined })).toBe("invalid-missing-evidence");
    expect(await observe({ ...menu, deviceItems: [{ action: "connect", highlighted: true }, menu.deviceItems![1]] })).toBe("invalid-state");
    expect(await observe({ ...menu, deviceItems: [{ action: "disconnect", highlighted: false }, menu.deviceItems![1]] })).toBe("invalid-state");
  });

  test("binds the workspace menu target, action order and highlight", async () => {
    const i = boundInput("nhwoS");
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
    recordIndependentReview(i);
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
    const i = boundInput("CyyNH");
    const menu: CaptureShell["overlays"][number] = {
      kind: "pane-menu", machineId: "local", targetId: "p2", paneItems: PANE_ITEMS,
    };
    i.expected.shell = { ...SHELL, overlays: [menu] };
    recordIndependentReview(i);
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
    const i = boundInput("d8olD");
    const tabItems = [
      { action: "focus", enabled: false, highlighted: false },
      { action: "rename", enabled: true, highlighted: true },
      { action: "move-left", enabled: false, highlighted: false },
      { action: "move-right", enabled: true, highlighted: false },
      { action: "close", enabled: true, highlighted: false },
    ] as const;
    const menu = { kind: "tab-menu" as const, machineId: "local", targetId: "t1", tabItems: [...tabItems] };
    i.expected.shell = { ...SHELL, overlays: [menu] };
    recordIndependentReview(i);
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
    i.evidence.at(-1)!.independentReview = false;
    i.evidence.push({ region: "sidebar", axis: "image", method: "independent-review", basis: "pen", result: "match", independentReview: true });
    expect((await verifyExportCapture(i, reference, capture, candidateSha, observed)).verdict).toBe("blocked-review");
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

      const differentPixels = solidPng(2880, 1800, 1);
      const differentDigest = createHash("sha256").update(differentPixels).digest("hex");
      i.candidate.captureSha256 = differentDigest;
      writeFileSync(contractPath, JSON.stringify({ expected: i.expected, regions: i.regions }));
      writeFileSync(evidencePath, JSON.stringify(i));
      writeFileSync(capturePath, differentPixels);
      writeFileSync(`${capturePath}.json`, JSON.stringify({ ...observed, captureSha256: differentDigest }));
      expect(run().exitCode).toBe(1);
      expect(JSON.parse(readFileSync(outPath, "utf8")).verdict).toBe("blocked-review");

      const truncated = capture.subarray(0, 33);
      const digest = createHash("sha256").update(truncated).digest("hex");
      i.candidate.captureSha256 = digest;
      writeFileSync(contractPath, JSON.stringify({ expected: i.expected, regions: i.regions }));
      writeFileSync(evidencePath, JSON.stringify(i));
      writeFileSync(capturePath, truncated);
      writeFileSync(`${capturePath}.json`, JSON.stringify({ ...observed, captureSha256: digest }));
      expect(run().exitCode).toBe(1);
      expect(JSON.parse(readFileSync(outPath, "utf8")).verdict).toBe("invalid-missing-evidence");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
test("capture observation requires a complete PNG and clears presentation on resize or an offscreen window", () => {
  const png = PNG_2X;
  const sample = { width: 1440, height: 900, onscreen: true };
  const identity = { host: "cpui", commit: "a".repeat(40) };
  expect(observeCapture(identity, { before: sample, after: sample }, png)).toMatchObject({ dpr: 2, present: true });
  expect(observeCapture(identity, { before: sample, after: { ...sample, width: 1400 } }, png)).toMatchObject({ dpr: null, present: false });
  expect(observeCapture(identity, { before: sample, after: { ...sample, onscreen: false } }, png)).toMatchObject({ dpr: 2, present: false });
  expect(() => observeCapture(identity, { before: sample, after: sample }, png.subarray(0, 33))).toThrow("expected a complete PNG");
});

test("Windows fixture snapshots require a named pipe marker and explicit fixture ownership", () => {
  const dir = mkdtempSync(join(tmpdir(), "hoxay-pen-fixture-"));
  try {
    const session = "pen-fixture";
    const sessionDir = join(dir, "sessions", session);
    mkdirSync(sessionDir, { recursive: true });
    const socket = join(sessionDir, "herdr.sock");
    const marker = join(sessionDir, ".hoxay-live-fixture");
    writeFileSync(socket, "");
    expect(() => fixtureSocketPath(socket, session, "win32")).toThrow("isolated named fixture");
    writeFileSync(marker, "");
    expect(fixtureSocketPath(socket, session, "win32")).toBe(join(realpathSync(sessionDir), "herdr.sock"));
    expect(() => fixtureSocketPath(socket, "another-session", "win32")).toThrow("isolated named fixture");
    expect(() => fixtureSocketPath(socket, "DEFAULT", "win32")).toThrow("isolated named fixture");
    expect(() => fixtureSocketPath(socket, session, "darwin")).toThrow("isolated named fixture");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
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
  const window = { platform: "macos", mode: "windowed", sidebarHeaderVisible: true };
  const event = { stage: "app.capture_frame", captureId, pid: 17, commit, theme: "dark", shell: SHELL, window };
  const log = JSON.stringify(event);
  const previousRun = JSON.stringify({ ...event, captureId: "f".repeat(32), theme: "light" });
  const read = (after: string) => observeCapture(
    { host: "cpui", commit }, { before: sample, after: sample }, png, undefined,
    { captureId, pid: 17, before: log, after },
  );
  expect(read(`${previousRun}\n${log}`).theme).toBe("dark");
  expect(read(log).shell).toEqual(SHELL);
  expect(read(log).window).toEqual(window);
  const fullscreen = JSON.stringify({ ...event, window: { ...window, mode: "fullscreen" } });
  expect(read(`${log}
${fullscreen}
${log}`).window).toBeNull();
  expect(read(JSON.stringify({ ...event, window: { ...window, mode: "invalid" } })).window).toBeNull();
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
