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
import { fixtureSnapshotSha256, observeCapture } from "./capture-observation";
import { loadVerifiedReference } from "./pen-manifest";
import { classifyVerdict, verifyExportCapture, type VerdictInput } from "./verdict";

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
  };

  function boundInput(): VerdictInput {
    const frame = reference.exports.find((item) => item.id === "rQn7x")!;
    const i = input();
    i.binding = {
      penCommit: reference.pen.commit,
      penBlob: reference.pen.blob,
      frame: { nodeId: frame.id, exportSha256: frame.sha256, width: frame.width, height: frame.height },
    };
    i.expected.penCommit = reference.pen.commit;
    i.expected.penBlob = reference.pen.blob;
    i.candidate.captureSha256 = createHash("sha256").update(capture).digest("hex");
    return i;
  }

  test("accepts matching reference and candidate bytes with reviewed evidence", async () => {
    expect((await verifyExportCapture(boundInput(), reference, capture, candidateSha, observed)).verdict).toBe("accept");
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
