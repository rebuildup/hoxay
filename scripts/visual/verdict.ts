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
 *                diagnostic only. A region may declare `osOwnedHue`
 *                (#1494): on the listed axes a match may rely on
 *                `osControl` proof that the OS-painted standard window
 *                control hue equals the platform's own control under
 *                identical OS build/appearance/active state — never a
 *                substitute for literal Pen RGB anywhere else. A region
 *                may also declare `acceptedDivergence` (#1524): on the
 *                listed axes a match may rest on named product-side
 *                elements the Pen frame does not specify, claimed via
 *                `divergenceMatch` evidence that is never self-certified.
 *
 * The CLI checks the reviewed scenario and actual image bytes before
 * classifying evidence for the committed Pen exports.
 */
import { createHash } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { canonicalJson, capturePixelSize, isCaptureShell, PRESENTED_CAPTURE_TOOLS, type CaptureObservation, type CaptureShell } from "./capture/observation.ts";
import { loadVerifiedReference, type PenReference } from "./pen-manifest.ts";

export type Axis = "geometry" | "token" | "structure" | "image" | "review" | "material" | "component-state";
export type RegionBasis = "pen-node" | "contract";
export type EvidenceBasis = "pen" | "electron";
export type EvidenceResult = "match" | "mismatch" | "unmeasured";

/** Predefined masks only — arbitrary masking of design regions is rejected. */
export const ALLOWED_MASKS = ["os-chrome", "demo-text", "window-shadow"] as const;
export type AllowedMask = (typeof ALLOWED_MASKS)[number];

/**
 * Axes an OS-owned hue allowance (#1494) may cover. Hue is a
 * color/material property: geometry, structure, component-state and
 * review can never be justified by it.
 */
const OS_HUE_AXES: ReadonlySet<string> = new Set(["material", "token", "image"]);

/**
 * Declares that a region contains standard OS-rendered window controls
 * whose fill/hue is painted by the OS, not the app (#1494). On the
 * listed axes a "match" may then be justified by `osControl` proof —
 * equality with the platform's own standard control under identical OS
 * build, appearance and active state — instead of literal Pen RGB.
 * Requires `requiresReview`: the allowance is never self-certified.
 */
export interface OsOwnedHue {
  /** The OS-drawn control whose hue is exempted. */
  control: "traffic-lights";
  /** Only macOS standard window controls qualify today. */
  platform: "macos";
  /** Axes where the hue allowance may apply. */
  axes: Axis[];
}

/**
 * Falsifiable proof for an OS-owned hue match (#1494): the measured
 * control hue in the product capture equals the hue measured in a
 * standard-control reference capture taken on the same machine, OS
 * build, appearance and active state. `standardCaptureSha256` is
 * byte-bound: the verdict CLI requires the referenced capture file and
 * rejects on digest mismatch, unreferenced extras, an observed OS
 * build different from `osBuild`, or a capture where the app was not
 * active.
 */
export interface OsControlProof {
  /** OS build identifier (e.g. `sw_vers -buildVersion`). */
  osBuild: string;
  /** Effective OS appearance at capture; must equal the scenario theme. */
  appearance: "dark" | "light";
  /** The captured window was the active/key window. */
  active: boolean;
  /** Measured sRGB hue of the control in the product capture. */
  productHue: [number, number, number];
  /** sha256 of the standard-control reference capture. */
  standardCaptureSha256: string;
  /** Measured sRGB hue of the same control in the standard reference. */
  standardHue: [number, number, number];
}

/**
 * Declares product-side elements a region intentionally renders beyond
 * what the Pen frame specifies (#1511/#1524) — e.g. tab-bar actions the
 * canonical has not yet absorbed. On the listed axes a "match" may then
 * be claimed via `divergenceMatch` evidence backed by independent
 * review. The declaration names the exact elements and the tracking
 * issue; it never excuses a literal mismatch or unlisted axes.
 */
export interface AcceptedDivergence {
  /** Tracking issue authorizing the divergence (e.g. `"#1511"`). */
  issue: string;
  /** Named product-side elements the Pen frame does not specify. */
  elements: string[];
  /** Axes where a divergence-backed match may be claimed. */
  axes: Axis[];
}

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
  /** OS-owned chrome hue allowance (#1494); see OsOwnedHue. */
  osOwnedHue?: OsOwnedHue;
  /** Accepted product-side divergence (#1524); see AcceptedDivergence. */
  acceptedDivergence?: AcceptedDivergence;
}

export interface RegionEvidence {
  region: string;
  axis: Axis;
  method: string;
  basis: EvidenceBasis;
  result: EvidenceResult;
  /** Set only by the independent visual reviewer, never by automation. */
  independentReview?: boolean;
  detail?: string;
  /** True when this match relies on the region's osOwnedHue allowance. */
  osOwnedHueMatch?: boolean;
  /** Required proof whenever osOwnedHueMatch is claimed. */
  osControl?: OsControlProof;
  /** True when this match relies on the region's acceptedDivergence (#1524). */
  divergenceMatch?: boolean;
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

const AXES: ReadonlySet<string> = new Set(["geometry", "token", "structure", "image", "review", "material", "component-state"]);
const BASES: ReadonlySet<string> = new Set(["pen-node", "contract"]);
const RESULTS: ReadonlySet<string> = new Set(["match", "mismatch", "unmeasured"]);

function isHue(value: unknown): value is [number, number, number] {
  return Array.isArray(value) && value.length === 3 &&
    value.every((c) => Number.isInteger(c) && c >= 0 && c <= 255);
}

function validateOsControl(
  proof: OsControlProof,
  theme: "dark" | "light" | undefined,
  errors: string[],
  label: string,
): void {
  if (!proof || typeof proof !== "object") {
    errors.push(`evidence ${label}: osControl proof missing`);
    return;
  }
  if (typeof proof.osBuild !== "string" || !proof.osBuild) {
    errors.push(`evidence ${label}: osControl.osBuild missing`);
  }
  if (proof.appearance !== "dark" && proof.appearance !== "light") {
    errors.push(`evidence ${label}: osControl.appearance invalid`);
  } else if (theme !== undefined && proof.appearance !== theme) {
    errors.push(`evidence ${label}: osControl.appearance ${proof.appearance} != scenario theme ${theme}`);
  }
  if (proof.active !== true) {
    errors.push(`evidence ${label}: osControl.active must be true — inactive-state hue cannot claim the allowance`);
  }
  if (!isHue(proof.productHue)) errors.push(`evidence ${label}: osControl.productHue must be an sRGB triple`);
  if (!isHue(proof.standardHue)) errors.push(`evidence ${label}: osControl.standardHue must be an sRGB triple`);
  if (typeof proof.standardCaptureSha256 !== "string" || !/^[a-f0-9]{64}$/.test(proof.standardCaptureSha256)) {
    errors.push(`evidence ${label}: osControl.standardCaptureSha256 must be a sha256 digest`);
  }
}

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
    if (r.basis === "pen-node" && !r.penNode) errors.push(`region ${r.name}: pen-node basis requires penNode`);
    if (!Array.isArray(r.axes) || r.axes.length === 0 || !r.axes.every((a) => AXES.has(a))) {
      errors.push(`region ${r.name}: axes must be a non-empty subset of ${[...AXES].join("/")}`);
    }
    if (r.mask !== undefined && !(ALLOWED_MASKS as readonly string[]).includes(r.mask)) {
      errors.push(`region ${r.name}: mask '${r.mask}' is not a predefined mask (${ALLOWED_MASKS.join("/")})`);
    }
    if (r.osOwnedHue !== undefined) {
      const hue = r.osOwnedHue;
      if (hue.control !== "traffic-lights" || hue.platform !== "macos") {
        errors.push(`region ${r.name}: osOwnedHue only covers macOS standard traffic-light controls`);
      }
      if (!Array.isArray(hue.axes) || hue.axes.length === 0 ||
          !hue.axes.every((a) => OS_HUE_AXES.has(a))) {
        errors.push(`region ${r.name}: osOwnedHue axes must be a non-empty subset of ${[...OS_HUE_AXES].join("/")}`);
      }
      if (r.requiresReview !== true) {
        errors.push(`region ${r.name}: osOwnedHue requires independent review`);
      }
    }
    if (r.acceptedDivergence !== undefined) {
      const div = r.acceptedDivergence;
      if (typeof div.issue !== "string" || !div.issue) {
        errors.push(`region ${r.name}: acceptedDivergence.issue missing`);
      }
      if (!Array.isArray(div.elements) || div.elements.length === 0 ||
          !div.elements.every((el) => typeof el === "string" && el)) {
        errors.push(`region ${r.name}: acceptedDivergence.elements must name at least one element`);
      }
      if (!Array.isArray(div.axes) || div.axes.length === 0 ||
          !div.axes.every((a) => AXES.has(a))) {
        errors.push(`region ${r.name}: acceptedDivergence axes must be a non-empty subset of ${[...AXES].join("/")}`);
      }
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
    const spec = Array.isArray(regions) ? regions.find((r) => r?.name === e.region) : undefined;
    const hueAllowed = spec?.osOwnedHue?.axes?.includes(e.axis) === true;
    if (e.independentReview !== undefined && typeof e.independentReview !== "boolean") {
      errors.push(`evidence ${e.region}/${e.axis}: independentReview must be boolean`);
    }
    if (e.osOwnedHueMatch !== undefined && typeof e.osOwnedHueMatch !== "boolean") {
      errors.push(`evidence ${e.region}/${e.axis}: osOwnedHueMatch must be boolean`);
    }
    if (e.osOwnedHueMatch === true) {
      if (e.basis !== "pen") {
        errors.push(`evidence ${e.region}/${e.axis}: OS-owned hue allowance must be pen-basis`);
      }
      if (e.result !== "match") {
        errors.push(`evidence ${e.region}/${e.axis}: OS-owned hue allowance only justifies a match`);
      }
      if (e.independentReview !== true) {
        errors.push(`evidence ${e.region}/${e.axis}: OS-owned hue allowance requires independent review`);
      }
      if (!hueAllowed) {
        errors.push(`evidence ${e.region}/${e.axis}: region does not declare an osOwnedHue allowance for this axis`);
      }
      if (e.osControl === undefined) {
        errors.push(`evidence ${e.region}/${e.axis}: osOwnedHueMatch requires osControl proof`);
      } else {
        validateOsControl(e.osControl, expected?.theme, errors, `${e.region}/${e.axis}`);
      }
    }
    if (e.osControl !== undefined && e.osOwnedHueMatch !== true) {
      errors.push(`evidence ${e.region}/${e.axis}: osControl proof requires osOwnedHueMatch`);
    }
    if (e.divergenceMatch !== undefined && typeof e.divergenceMatch !== "boolean") {
      errors.push(`evidence ${e.region}/${e.axis}: divergenceMatch must be boolean`);
    }
    if (e.divergenceMatch === true) {
      if (e.basis !== "pen") {
        errors.push(`evidence ${e.region}/${e.axis}: divergence allowance must be pen-basis`);
      }
      if (e.result !== "match") {
        errors.push(`evidence ${e.region}/${e.axis}: divergence allowance only justifies a match`);
      }
      if (e.independentReview !== true) {
        errors.push(`evidence ${e.region}/${e.axis}: divergence allowance requires independent review`);
      }
      if (spec?.acceptedDivergence?.axes?.includes(e.axis) !== true) {
        errors.push(`evidence ${e.region}/${e.axis}: region does not declare an acceptedDivergence allowance for this axis`);
      }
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

  // An OS-owned hue claim whose measured hues diverge from the
  // platform's own standard control is a real defect — the allowance
  // covers OS-owned hue, never a product/OS-state mismatch (#1494).
  const hueMismatches = penEvidence.filter((e) =>
    e.osOwnedHueMatch === true && e.osControl !== undefined &&
    isHue(e.osControl.productHue) && isHue(e.osControl.standardHue) &&
    e.osControl.productHue.some((c, i) => c !== e.osControl!.standardHue[i]));
  if (hueMismatches.length) {
    return {
      verdict: "reject-mismatch",
      reasons: hueMismatches.map((e) =>
        `${e.region}/${e.axis}: OS-owned hue ${JSON.stringify(e.osControl!.productHue)} != standard control ${JSON.stringify(e.osControl!.standardHue)}`),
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

type LocalProof = { node: string; axes: readonly ("material" | "component-state")[] };
const frameProof = new Map<string, readonly LocalProof[]>([
  ["rQn7x", [
    { node: "O5yrr", axes: ["material"] },
    { node: "ZbYJS", axes: ["material"] },
    { node: "WBFFh", axes: ["component-state"] },
    { node: "n1Q3Sq", axes: ["component-state"] },
    { node: "Z5bWCc", axes: ["component-state"] },
    { node: "s6LXYW", axes: ["component-state"] },
    { node: "n5elvD", axes: ["component-state"] },
  ]],
  ["nuoTs", [{ node: "NnxDT", axes: ["material", "component-state"] }]],
  ["aP21x", [{ node: "Y8VsG", axes: ["material", "component-state"] }]],
  ["FO9PY", [{ node: "sokjy", axes: ["material", "component-state"] }]],
  ["hg349", [{ node: "L6HLa", axes: ["material", "component-state"] }]],
  ["hNwFL", [{ node: "HC7QF", axes: ["material", "component-state"] }]],
  ["nhwoS", [{ node: "Sno6l", axes: ["material", "component-state"] }]],
  ["d8olD", [{ node: "mN2PG", axes: ["material", "component-state"] }]],
  ["CyyNH", [{ node: "ijNkL", axes: ["material", "component-state"] }]],
]);

function missingLocalProof(frame: string, regions: RegionSpec[]): string[] {
  return (frameProof.get(frame) ?? []).flatMap(({ node, axes }) =>
    axes.filter((axis) => !regions.some((region) =>
      region.basis === "pen-node" && region.penNode === node && region.mask === undefined &&
      region.requiresReview === true && region.axes.includes(axis),
    )).map((axis) => `Pen ${frame}/${node} requires an unmasked ${axis} comparison and independent review`),
  );
}

type VerdictResult = ReturnType<typeof classifyVerdict>;

/**
 * Artifact binding for OS-owned hue proofs (#1494): every referenced
 * standard-control capture must be supplied and byte-verified, the
 * product observation must record the same OS build, and the captured
 * app must have been active — otherwise the allowance degrades to
 * self-attestation.
 */
function verifyOsControlArtifacts(
  osProofs: RegionEvidence[],
  standardCaptures: Buffer[],
  observed: CaptureObservation,
): VerdictResult | null {
  if (osProofs.length === 0) return null;
  if (standardCaptures.length === 0) {
    return { verdict: "invalid-missing-evidence", reasons: ["osOwnedHueMatch evidence requires the referenced standard-control captures"] };
  }
  const provided = new Set(standardCaptures.map((bytes) => createHash("sha256").update(bytes).digest("hex")));
  const referenced = new Set(osProofs.map((e) => e.osControl!.standardCaptureSha256));
  for (const digest of referenced) {
    if (!provided.has(digest)) {
      return { verdict: "invalid-missing-evidence", reasons: [`standard-control capture ${digest} was not supplied or does not match its bytes`] };
    }
  }
  for (const digest of provided) {
    if (!referenced.has(digest)) {
      return { verdict: "invalid-missing-evidence", reasons: [`supplied standard-control capture ${digest} is not referenced by any osControl proof`] };
    }
  }
  for (const e of osProofs) {
    const proof = e.osControl!;
    if (!observed.osBuild || observed.osBuild !== proof.osBuild) {
      const seen = observed.osBuild ?? "unrecorded";
      return { verdict: "invalid-state", reasons: [`${e.region}/${e.axis}: osControl.osBuild ${proof.osBuild} != observed capture OS build ${seen}`] };
    }
  }
  if (observed.active !== true) {
    return { verdict: "invalid-state", reasons: ["osOwnedHueMatch evidence requires the captured app to have been active (NSRunningApplication.isActive) for both window samples"] };
  }
  return null;
}

export async function verifyExportCapture(
  input: VerdictInput,
  reference: PenReference,
  capture: Buffer,
  candidateSha: string,
  observed: CaptureObservation | null,
  standardCaptures: Buffer[] = [],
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
  const missingProof = missingLocalProof(frame.nodeId, input.regions);
  if (missingProof.length) return { verdict: "invalid-spec", reasons: missingProof };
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
    return { verdict: "invalid-state", reasons: ["capture pixel dimensions differ from the reviewed viewport and scale"] };
  }
  if (!observed || observed.captureSha256 !== digest) {
    return { verdict: "invalid-missing-evidence", reasons: ["missing observation for these capture bytes"] };
  }
  if (observed.sha !== candidateSha || observed.tool !== input.candidate.tool ||
      observed.viewport?.width !== input.expected.viewport.width ||
      observed.viewport?.height !== input.expected.viewport.height || observed.dpr !== input.expected.dpr) {
    return { verdict: "invalid-state", reasons: ["observed build or window geometry differs from the reviewed scenario"] };
  }
  if (!PRESENTED_CAPTURE_TOOLS.includes(observed.tool as (typeof PRESENTED_CAPTURE_TOOLS)[number])) {
    return { verdict: "blocked-not-present", reasons: ["capture producer does not observe a presented window"] };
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
  if (!isCaptureShell(observed.shell)) {
    return { verdict: "invalid-missing-evidence", reasons: ["capture has no stable shell observation from the running CPUI process"] };
  }
  if (canonicalJson(observed.shell) !== canonicalJson(input.expected.shell)) {
    return { verdict: "invalid-state", reasons: ["observed CPUI shell state differs from the reviewed scenario"] };
  }

  const artifactFailure = verifyOsControlArtifacts(
    input.evidence.filter((e) => e.osOwnedHueMatch === true && e.osControl !== undefined),
    standardCaptures,
    observed,
  );
  if (artifactFailure) return artifactFailure;

  if (!input.evidence.some((item) => item.basis === "pen" && item.result === "match" &&
      item.independentReview === true && input.regions.some((region) =>
        region.name === item.region && region.axes.includes(item.axis)))) {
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
  const [inputPath, contractPath, capturePath, candidateSha, outPath, ...standardPaths] = process.argv.slice(2);
  if (!inputPath || !contractPath || !capturePath || !candidateSha || !outPath) {
    console.error("usage: bun scripts/visual/verdict.ts <evidence.json> <reviewed-contract.json> <capture-image> <candidate-sha> <out.json> [standard-control-capture ...]");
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
      standardPaths.map((path) => readFileSync(path)),
    );
  } catch (error) {
    result = { verdict: "invalid-spec", reasons: [String(error)] };
  }
  writeFileSync(outPath, JSON.stringify(result, null, 2) + "\n");
  console.log(`verdict: ${result.verdict}${result.reasons.length ? ` — ${result.reasons.join("; ")}` : ""}`);
  process.exitCode = result.verdict === "accept" ? 0 : 1;
}
