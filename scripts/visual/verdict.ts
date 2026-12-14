/*
 * Fail-closed Pen visual-evidence verdict (#1318, ADR-0043/#1309).
 *
 * Decides whether a CPUI capture set may count as *visual acceptance*
 * evidence under the Pen canonical. The old Electron↔CPUI comparison
 * remains a diagnostic/regression signal only: evidence whose basis is
 * the Electron leg can never satisfy a Pen-bound region, and a
 * candidate with no Pen reference binding at all is INVALID, not
 * merely weaker.
 *
 * Inputs (all JSON, see docs/design/cpui/pen-canonical.md §10):
 *   binding    — accepted Pen reference identity (commit + git blob +
 *                frame export digest) from scripts/visual/pen-manifest
 *   candidate  — real CPUI capture record: SHA, render path, viewport,
 *                DPR, theme, fixture/state identity, present flag
 *   expected   — the scenario contract the capture must match
 *   regions    — declared compare regions; `mask` is limited to the
 *                predefined enum so important design areas cannot be
 *                masked arbitrarily
 *   evidence   — per-region measured results; `basis: "pen"` evidence
 *                is required for acceptance, `basis: "electron"` is
 *                diagnostic only
 *
 * The CLI checks the reviewed scenario and actual image bytes before
 * classifying evidence for the committed Pen exports.
 */
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { canonicalJson, capturePixelSize, isCaptureShell, isCaptureWindow, PRESENTED_CAPTURE_TOOL, type CaptureObservation, type CaptureShell, type CaptureWindow } from "./capture-observation";
import { loadVerifiedReference, penExportNodes, type PenReference } from "./pen-manifest";

export type Axis = "geometry" | "token" | "structure" | "image" | "review";
export type RegionBasis = "pen-node" | "contract";
export type EvidenceBasis = "pen" | "electron";
export type EvidenceResult = "match" | "mismatch" | "unmeasured";

/** Predefined masks only — arbitrary masking of design regions is rejected. */
export const ALLOWED_MASKS = ["os-chrome", "demo-text", "window-shadow"] as const;
export type AllowedMask = (typeof ALLOWED_MASKS)[number];

export interface RegionSpec {
  name: string;
  basis: RegionBasis;
  /** Pen node/variant id this region is bound to, when basis is pen-node. */
  penNode?: string;
  /** Axes that must be evidenced for this region. */
  axes: Axis[];
  mask?: AllowedMask;
  /** Requires an independent visual-review evidence item to accept. */
  requiresReview?: boolean;
}

export interface RegionEvidence {
  region: string;
  axis: Axis;
  method: string;
  basis: EvidenceBasis;
  result: EvidenceResult;
  /** Set only by the independent visual reviewer, never by automation. */
  independentReview?: boolean;
  /** Identity and reviewed subject recorded by the independent reviewer. */
  review?: { reviewer: string; subjectSha256: string };
  detail?: string;
}

export interface PenBinding {
  penCommit: string;
  penBlob: string;
  frame: {
    nodeId: string;
    exportSha256: string;
    width: number;
    height: number;
  } | null;
}

export interface CandidateRecord {
  sha: string;
  tool: string;
  viewport: { width: number; height: number };
  dpr: number;
  theme: "dark" | "light";
  fixture: string;
  state: string;
  /** False when the window was not actually presented/visible. */
  present: boolean;
  captureSha256?: string;
}

export interface ExpectedContract {
  theme: "dark" | "light";
  viewport: { width: number; height: number };
  dpr: number;
  fixture: string;
  /** Digest of the independently reviewed herdr session snapshot. */
  fixtureSha256?: string;
  state: string;
  /** Shell state independently agreed for this scenario. */
  shell?: CaptureShell;
  /** Accepted Pen revision this evidence must bind to. */
  penCommit: string;
  penBlob: string;
  frameNodeId?: string;
}

export interface VerdictInput {
  binding: PenBinding | null;
  candidate: CandidateRecord;
  expected: ExpectedContract;
  regions: RegionSpec[];
  evidence: RegionEvidence[];
}

export type Verdict =
  | "accept"
  | "reject-mismatch"
  | "invalid-unbound"
  | "invalid-old-basis"
  | "invalid-missing-evidence"
  | "invalid-state"
  | "invalid-stale-reference"
  | "invalid-spec"
  | "blocked-not-present"
  | "blocked-review";

const AXES: ReadonlySet<string> = new Set(["geometry", "token", "structure", "image", "review"]);
const BASES: ReadonlySet<string> = new Set(["pen-node", "contract"]);
const RESULTS: ReadonlySet<string> = new Set(["match", "mismatch", "unmeasured"]);

function validateInput(input: VerdictInput): string[] {
  const errors: string[] = [];
  if (!input || typeof input !== "object") return ["input missing"];
  const { binding, candidate, expected, regions, evidence } = input;
  if (!candidate || typeof candidate !== "object") return ["candidate missing"];
  for (const k of ["sha", "tool", "fixture", "state"] as const) {
    if (typeof candidate[k] !== "string" || !candidate[k]) errors.push(`candidate.${k} missing`);
  }
  if (candidate.present !== true && candidate.present !== false) {
    errors.push("candidate.present must be boolean");
  }
  if (!["dark", "light"].includes(candidate.theme)) errors.push("candidate.theme invalid");
  if (typeof candidate.dpr !== "number" || candidate.dpr <= 0) errors.push("candidate.dpr invalid");
  if (!candidate.viewport || typeof candidate.viewport.width !== "number" || typeof candidate.viewport.height !== "number") {
    errors.push("candidate.viewport invalid");
  }
  if (!expected || typeof expected !== "object") return [...errors, "expected missing"];
  for (const k of ["penCommit", "penBlob", "fixture", "state"] as const) {
    if (typeof expected[k] !== "string" || !expected[k]) errors.push(`expected.${k} missing`);
  }
  if (!["dark", "light"].includes(expected.theme)) errors.push("expected.theme invalid");
  if (!Array.isArray(regions) || regions.length === 0) errors.push("regions must be a non-empty array");
  const seen = new Set<string>();
  for (const r of Array.isArray(regions) ? regions : []) {
    if (!r || typeof r.name !== "string" || !r.name) { errors.push("region missing name"); continue; }
    if (seen.has(r.name)) errors.push(`duplicate region ${r.name}`);
    seen.add(r.name);
    if (!BASES.has(r.basis)) errors.push(`region ${r.name}: invalid basis`);
    if (r.basis === "pen-node" && (typeof r.penNode !== "string" || !r.penNode)) {
      errors.push(`region ${r.name}: pen-node basis requires penNode`);
    }
    if (!Array.isArray(r.axes) || r.axes.length === 0 || !r.axes.every((a) => AXES.has(a))) {
      errors.push(`region ${r.name}: axes must be a non-empty subset of ${[...AXES].join("/")}`);
    }
    if (r.mask !== undefined && !(ALLOWED_MASKS as readonly string[]).includes(r.mask)) {
      errors.push(`region ${r.name}: mask '${r.mask}' is not a predefined mask (${ALLOWED_MASKS.join("/")})`);
    }
  }
  if (!Array.isArray(evidence)) errors.push("evidence must be an array");
  for (const e of Array.isArray(evidence) ? evidence : []) {
    if (!e || typeof e.region !== "string" || !seen.has(e.region)) {
      errors.push(`evidence for undeclared region '${e?.region}'`);
      continue;
    }
    if (!AXES.has(e.axis)) errors.push(`evidence ${e.region}/${e.axis}: invalid axis`);
    if (!RESULTS.has(e.result)) errors.push(`evidence ${e.region}/${e.axis}: invalid result`);
    if (e.basis !== "pen" && e.basis !== "electron") errors.push(`evidence ${e.region}/${e.axis}: invalid basis`);
    if (typeof e.method !== "string" || !e.method) errors.push(`evidence ${e.region}/${e.axis}: method missing`);
    if (e.independentReview === true && e.basis !== "pen") {
      errors.push(`evidence ${e.region}/${e.axis}: independent review must be pen-basis`);
    }
  }
  if (binding !== null && binding !== undefined) {
    if (typeof binding.penCommit !== "string" || !binding.penCommit) errors.push("binding.penCommit missing");
    if (typeof binding.penBlob !== "string" || !binding.penBlob) errors.push("binding.penBlob missing");
  }
  return errors;
}

/**
 * Classify the evidence set. Order is deliberate: presentation and
 * reference staleness are checked before state, state before evidence,
 * so a stale or wrong-state capture can never be rescued by pixels.
 */
export function classifyVerdict(input: VerdictInput): { verdict: Verdict; reasons: string[] } {
  const errors = validateInput(input);
  if (errors.length) return { verdict: "invalid-spec", reasons: errors };

  const { binding, candidate, expected, regions, evidence } = input;
  const reasons: string[] = [];

  if (candidate.present !== true) {
    return { verdict: "blocked-not-present", reasons: ["candidate window was not presented"] };
  }
  if (binding === null || binding === undefined) {
    return { verdict: "invalid-unbound", reasons: ["no Pen reference binding supplied"] };
  }
  if (binding.penCommit !== expected.penCommit || binding.penBlob !== expected.penBlob) {
    return {
      verdict: "invalid-stale-reference",
      reasons: [`binding ${binding.penCommit}/${binding.penBlob} != accepted ${expected.penCommit}/${expected.penBlob}`],
    };
  }
  if (expected.frameNodeId && binding.frame?.nodeId !== expected.frameNodeId) {
    return {
      verdict: "invalid-stale-reference",
      reasons: [`bound frame ${binding.frame?.nodeId ?? "none"} != expected ${expected.frameNodeId}`],
    };
  }

  const stateMismatches: string[] = [];
  if (candidate.theme !== expected.theme) stateMismatches.push(`theme ${candidate.theme} != ${expected.theme}`);
  if (candidate.viewport.width !== expected.viewport.width || candidate.viewport.height !== expected.viewport.height) {
    stateMismatches.push(`viewport ${candidate.viewport.width}x${candidate.viewport.height} != ${expected.viewport.width}x${expected.viewport.height}`);
  }
  if (candidate.dpr !== expected.dpr) stateMismatches.push(`dpr ${candidate.dpr} != ${expected.dpr}`);
  if (candidate.fixture !== expected.fixture) stateMismatches.push(`fixture '${candidate.fixture}' != '${expected.fixture}'`);
  if (candidate.state !== expected.state) stateMismatches.push(`state '${candidate.state}' != '${expected.state}'`);
  if (stateMismatches.length) {
    return { verdict: "invalid-state", reasons: stateMismatches };
  }

  // Evidence must be Pen-bound to count toward acceptance. Electron-leg
  // comparisons are diagnostic only and can never produce a visual PASS.
  const penEvidence = evidence.filter((e) => e.basis === "pen");
  if (penEvidence.length === 0) {
    return {
      verdict: "invalid-old-basis",
      reasons: ["no Pen-basis evidence; Electron↔CPUI comparison is diagnostic only"],
    };
  }

  // Only Pen-basis mismatches reject: Electron-leg results are
  // diagnostic and may legitimately diverge where Pen supersedes the
  // old appearance.
  const mismatches = penEvidence.filter((e) => e.result === "mismatch");
  if (mismatches.length) {
    return {
      verdict: "reject-mismatch",
      reasons: mismatches.map((e) => `${e.region}/${e.axis}: ${e.method} mismatch${e.detail ? ` (${e.detail})` : ""}`),
    };
  }

  const missing: string[] = [];
  let reviewPending = false;
  for (const region of regions) {
    for (const axis of region.axes) {
      const items = penEvidence.filter((e) => e.region === region.name && e.axis === axis);
      const satisfied = items.some((e) => e.result === "match");
      if (!satisfied) {
        missing.push(`${region.name}/${axis}`);
        continue;
      }
      if (region.requiresReview || axis === "review") {
        const reviewed = items.some((e) => e.independentReview === true && e.result === "match");
        if (!reviewed) {
          reviewPending = true;
          missing.push(`${region.name}/${axis} (independent review)`);
        }
      }
    }
  }
  if (missing.length) {
    return reviewPending && missing.every((m) => m.includes("independent review"))
      ? { verdict: "blocked-review", reasons: missing }
      : { verdict: "invalid-missing-evidence", reasons: missing };
  }

  return { verdict: "accept", reasons };
}

type VerdictResult = ReturnType<typeof classifyVerdict>;

// Canonical window-mode frames from docs/design/cpui/pen-canonical.md.
const PEN_WINDOW_STATES: ReadonlyMap<string, CaptureWindow> = new Map([
  ["B1BIYI", { platform: "windows", mode: "windowed", sidebarHeaderVisible: true }],
  ["IvaOi", { platform: "windows", mode: "maximized", sidebarHeaderVisible: true }],
  ["Po1RF", { platform: "windows", mode: "fullscreen", sidebarHeaderVisible: false }],
  ["rN8DH", { platform: "macos", mode: "fullscreen", sidebarHeaderVisible: true }],
]);

// Shell properties that the product already observes and the Pen exports fix.
// Routed settings is a canvas state. It does not need a transient shell overlay.
const PEN_SHELL_STATES: ReadonlyMap<string, { state: string; matches: (shell: CaptureShell) => boolean }> = new Map([
  ["rQn7x", {
    state: "an unzoomed three-pane local workspace with the sidebar open and right panel closed",
    matches: (shell) => shell.canvas === "live" && shell.machine === "local" && shell.sidebarOpen &&
      shell.rightPanel === "closed" && !shell.zoomed && shell.visiblePaneIds.length === 3,
  }],
  ["oEOh5", {
    state: "an unzoomed two-pane local workspace with the sidebar open and right panel docked",
    matches: (shell) => shell.canvas === "live" && shell.machine === "local" && shell.sidebarOpen &&
      shell.rightPanel === "docked" && !shell.zoomed && shell.visiblePaneIds.length === 2,
  }],
  ["u67fpV", {
    state: "one zoomed pane on a remote machine with the sidebar open and right panel closed",
    matches: (shell) => shell.canvas === "live" && shell.machine !== "local" && shell.sidebarOpen &&
      shell.rightPanel === "closed" && shell.zoomed && shell.visiblePaneIds.length === 1,
  }],
  ["TPVUE", {
    state: "the routed settings surface",
    matches: (shell) => shell.canvas === "settings",
  }],
  ["kFTd7", {
    state: "an offline remote canvas with the sidebar open, right panel closed, and no visible panes",
    matches: (shell) => (shell.canvas === "down" || shell.canvas === "stale") && shell.machine !== "local" &&
      shell.sidebarOpen && shell.rightPanel === "closed" && shell.visiblePaneIds.length === 0,
  }],
  ["aP21x", {
    state: "an unzoomed three-pane local workspace with the sidebar collapsed and right panel closed",
    matches: (shell) => shell.canvas === "live" && shell.machine === "local" && !shell.sidebarOpen &&
      shell.rightPanel === "closed" && !shell.zoomed && shell.visiblePaneIds.length === 3,
  }],
]);

/** Reports the Pen shell requirement when the observed state contradicts it. */
export function penShellStateMismatch(frameId: string, shell: CaptureShell): string | null {
  const requirement = PEN_SHELL_STATES.get(frameId);
  if (!requirement) return null;
  if (shell.overlays.length !== 0) return `Pen frame ${frameId} does not show a transient shell overlay`;
  return requirement.matches(shell) ? null : `Pen frame ${frameId} requires ${requirement.state}`;
}

// Foreground overlays specified by the Pen frames in pen-canonical.md §7.
const PEN_FOREGROUND_OVERLAYS: ReadonlyMap<string, CaptureShell["overlays"][number]["kind"]> = new Map([
  ["nuoTs", "command-palette"],
  ["nhwoS", "workspace-menu"],
  ["hNwFL", "device-menu"],
  ["d8olD", "tab-menu"],
  ["CyyNH", "pane-menu"],
  ["FO9PY", "agent-hover-card"],
  ["hg349", "device-add-tooltip"],
]);

/** Stable identity of a single independent Pen comparison. */
export function reviewSubjectSha256(input: VerdictInput, region: RegionSpec, axis: Axis): string {
  const { sha, tool, captureSha256 } = input.candidate;
  const subject = {
    kind: "hoxay/pen-region-review/v1",
    binding: input.binding,
    capture: { sha, tool, captureSha256 },
    scenario: input.expected,
    region,
    axis,
    result: "match",
  };
  return createHash("sha256").update(canonicalJson(subject)).digest("hex");
}

export async function verifyExportCapture(
  input: VerdictInput,
  reference: PenReference,
  capture: Buffer,
  candidateSha: string,
  observed: CaptureObservation | null,
): Promise<VerdictResult> {
  const result = classifyVerdict(input);
  if (result.verdict !== "accept") return result;

  const { frame, penCommit, penBlob } = input.binding!;
  const exported = reference.exports.find((item) => item.id === input.expected.frameNodeId);
  if (!frame || !exported || penCommit !== reference.pen.commit || penBlob !== reference.pen.blob ||
      frame.nodeId !== exported.id || frame.exportSha256 !== exported.sha256 ||
      frame.width !== exported.width || frame.height !== exported.height) {
    return { verdict: "invalid-stale-reference", reasons: ["binding does not match the verified Pen export"] };
  }
  let availableNodes: ReadonlySet<string>;
  try {
    availableNodes = penExportNodes(reference, exported.id);
  } catch (error) {
    return { verdict: "invalid-stale-reference", reasons: [String(error)] };
  }
  const penRegions = input.regions.filter((region) => region.basis === "pen-node");
  const unbound = penRegions.find((region) => !region.penNode || !availableNodes.has(region.penNode));
  if (unbound) {
    return {
      verdict: "invalid-spec",
      reasons: [`region ${unbound.name}: Pen node ${unbound.penNode} does not belong to export ${exported.id}`],
    };
  }
  const viewport = exported.windowViewport;
  if (viewport && (input.expected.viewport.width !== viewport.width || input.expected.viewport.height !== viewport.height)) {
    return { verdict: "invalid-spec", reasons: ["reviewed viewport differs from the Pen Window frame"] };
  }
  if (input.expected.theme !== exported.theme) {
    return { verdict: "invalid-spec", reasons: ["reviewed theme differs from the Pen frame"] };
  }
  if (!/^[a-f0-9]{40}$/.test(candidateSha) || input.candidate.sha !== candidateSha) {
    return { verdict: "invalid-state", reasons: ["capture SHA does not identify the candidate under review"] };
  }
  const digest = createHash("sha256").update(capture).digest("hex");
  if (!capture.length || input.candidate.captureSha256 !== digest) {
    return { verdict: "invalid-missing-evidence", reasons: ["capture bytes do not match the recorded image digest"] };
  }
  const pixels = capturePixelSize(capture);
  if (!pixels) {
    return { verdict: "invalid-missing-evidence", reasons: ["capture is not a complete PNG with valid chunk checksums"] };
  }
  const { width, height } = input.expected.viewport;
  if (pixels.width !== width * input.expected.dpr || pixels.height !== height * input.expected.dpr) {
    return { verdict: "invalid-state", reasons: ["capture pixel dimensions differ from the reviewed viewport and DPR"] };
  }
  if (!observed || observed.captureSha256 !== digest) {
    return { verdict: "invalid-missing-evidence", reasons: ["missing observation for these capture bytes"] };
  }
  if (observed.sha !== candidateSha || observed.tool !== input.candidate.tool ||
      observed.viewport?.width !== input.expected.viewport.width ||
      observed.viewport?.height !== input.expected.viewport.height || observed.dpr !== input.expected.dpr) {
    return { verdict: "invalid-state", reasons: ["observed build or window geometry differs from the reviewed scenario"] };
  }
  const window = PEN_WINDOW_STATES.get(exported.id);
  if (observed.tool !== PRESENTED_CAPTURE_TOOL || window?.platform === "windows" ||
      (observed.window && observed.window.platform !== "macos")) {
    return { verdict: "blocked-not-present", reasons: ["capture producer does not observe a presented window on this platform"] };
  }
  if (observed.present !== true) {
    return { verdict: "blocked-not-present", reasons: ["capture window was offscreen or unstable during capture"] };
  }
  if (!input.expected.fixtureSha256 || !/^[a-f0-9]{64}$/.test(input.expected.fixtureSha256)) {
    return { verdict: "invalid-spec", reasons: ["reviewed scenario has no valid herdr fixture snapshot digest"] };
  }
  if (!observed.fixture) {
    return { verdict: "invalid-missing-evidence", reasons: ["capture has no stable herdr fixture snapshot"] };
  }
  if (observed.fixture.session !== input.expected.fixture || observed.fixture.sha256 !== input.expected.fixtureSha256) {
    return { verdict: "invalid-state", reasons: ["observed herdr fixture differs from the reviewed scenario"] };
  }
  if (observed.theme !== "dark" && observed.theme !== "light") {
    return { verdict: "invalid-missing-evidence", reasons: ["capture has no stable theme observation from the running CPUI process"] };
  }
  if (observed.theme !== input.expected.theme) {
    return { verdict: "invalid-state", reasons: ["observed CPUI theme differs from the reviewed scenario"] };
  }
  if (!isCaptureShell(input.expected.shell)) {
    return { verdict: "invalid-spec", reasons: ["reviewed scenario has no valid CPUI shell state"] };
  }
  const shellMismatch = penShellStateMismatch(exported.id, input.expected.shell);
  if (shellMismatch) return { verdict: "invalid-spec", reasons: [shellMismatch] };
  const foregroundOverlay = PEN_FOREGROUND_OVERLAYS.get(exported.id);
  if (foregroundOverlay && input.expected.shell.overlays.at(-1)?.kind !== foregroundOverlay) {
    return { verdict: "invalid-spec", reasons: [`Pen frame ${exported.id} requires ${foregroundOverlay} in the foreground`] };
  }
  if (!isCaptureShell(observed.shell)) {
    return { verdict: "invalid-missing-evidence", reasons: ["capture has no stable shell observation from the running CPUI process"] };
  }
  if (canonicalJson(observed.shell) !== canonicalJson(input.expected.shell)) {
    return { verdict: "invalid-state", reasons: ["observed CPUI shell state differs from the reviewed scenario"] };
  }
  if (window) {
    if (!isCaptureWindow(observed.window)) {
      return { verdict: "invalid-missing-evidence", reasons: ["capture has no stable CPUI window chrome observation"] };
    }
    if (window.platform !== observed.window.platform || window.mode !== observed.window.mode ||
        window.sidebarHeaderVisible !== observed.window.sidebarHeaderVisible ||
        !observed.shell.sidebarOpen || (exported.id === "B1BIYI" && observed.shell.rightPanel !== "docked")) {
      return { verdict: "invalid-state", reasons: ["observed CPUI window chrome differs from the Pen window-mode frame"] };
    }
  }
  try {
    // Decoding the pixels detects invalid image data even when all chunk checksums are valid.
    await new Bun.Image(capture).resize(1, 1).png().bytes();
  } catch {
    return { verdict: "invalid-missing-evidence", reasons: ["capture PNG pixel data could not be decoded"] };
  }
  const reviews = input.evidence.filter((item) => item.basis === "pen" &&
    item.result === "match" && item.independentReview === true);
  let reviewedPenRegion = false;
  for (const item of reviews) {
    const region = input.regions.find((spec) => spec.name === item.region && spec.axes.includes(item.axis));
    if (!region) continue;
    if (typeof item.review?.reviewer !== "string" || !item.review.reviewer.trim() ||
        item.review.subjectSha256 !== reviewSubjectSha256(input, region, item.axis)) {
      return {
        verdict: "blocked-review",
        reasons: [`independent review for ${item.region}/${item.axis} does not identify this comparison`],
      };
    }
    if (region.basis === "pen-node") reviewedPenRegion = true;
  }
  if (!reviewedPenRegion) {
    return { verdict: "blocked-review", reasons: ["no matching independent review for a declared Pen comparison axis"] };
  }
  try {
    // Decode the pixels to reject broken image data even when all chunk checksums match.
    await new Bun.Image(capture).resize(1, 1).png().bytes();
  } catch {
    return { verdict: "invalid-missing-evidence", reasons: ["capture PNG pixel data could not be decoded"] };
  }
  return result;
}

if (import.meta.main) {
  const [inputPath, contractPath, capturePath, candidateSha, outPath] = process.argv.slice(2);
  if (!inputPath || !contractPath || !capturePath || !candidateSha || !outPath) {
    console.error("usage: bun scripts/visual/verdict.ts <evidence.json> <reviewed-contract.json> <capture-image> <candidate-sha> <out.json>");
    process.exit(2);
  }
  let result: VerdictResult;
  try {
    const { binding, candidate, evidence } = JSON.parse(readFileSync(inputPath, "utf8"));
    const { expected, regions } = JSON.parse(readFileSync(contractPath, "utf8"));
    const capture = readFileSync(capturePath);
    const observationPath = `${capturePath}.json`;
    const observed = existsSync(observationPath) ? JSON.parse(readFileSync(observationPath, "utf8")) : null;
    result = await verifyExportCapture(
      { binding, candidate, evidence, expected, regions },
      loadVerifiedReference(),
      capture,
      candidateSha,
      observed,
    );
  } catch (error) {
    result = { verdict: "invalid-spec", reasons: [String(error)] };
  }
  writeFileSync(outPath, JSON.stringify(result, null, 2) + "\n");
  console.log(`verdict: ${result.verdict}${result.reasons.length ? ` — ${result.reasons.join("; ")}` : ""}`);
  process.exitCode = result.verdict === "accept" ? 0 : 1;
}
