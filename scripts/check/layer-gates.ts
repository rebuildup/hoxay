#!/usr/bin/env bun
/**
 * Layer-gate ledger check (issues #1017/#1071, program #908).
 *
 * Validates docs/migration/layer-gates.md — the canonical L0–L5
 * bottom-up gate ledger. Two consistency halves are enforced:
 *
 *  1. Structure: required sections, per-layer verdicts and the
 *     child-issue decomposition table must stay intact.
 *  2. Git 正本の整合: the ledger's per-layer verdicts must agree with
 *     the machine-readable acceptance state in
 *     `../../docs/migration/cpui/layer-state.json` (validated by
 *     `../scope/check-cpui.ts`). A ledger edit claiming a status
 *     the state file does not hold — or vice versa — fails, and neither
 *     side alone can lift a freeze.
 *
 * Modes:
 *  - default: validate; exit 1 on violations.
 *  - --self-test: run both validators against doctored fixtures.
 *
 * Usage: bun scripts/check/layer-gates.ts [--self-test]
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { STATE_PATH, validateState, type LayerState } from "../scope/check-cpui.ts";

const REPO_ROOT = join(import.meta.dir, "../..");
const GATE_PATH = join(REPO_ROOT, "docs/migration/layer-gates.md");

/** Sections the ledger must keep — removing one silently drops a gate. */
const REQUIRED_SECTIONS = [
  "## Gate rule",
  "## L0 —",
  "## L1a —",
  "## L1b —",
  "## L1c —",
  "## L1d —",
  "## L2–L5 — frozen",
  "## Child-issue decomposition",
] as const;

/** Every L1 child gate must name its owning issue in the decomposition. */
const REQUIRED_ISSUE_REFS = ["#1014", "#1015", "#1016", "#938"] as const;

/** Each foundation layer must carry its own explicit verdict line —
 *  a global keyword count would pass even if one layer dropped its
 *  verdict while another kept a stale keyword. */
const VERDICT_LAYERS = [
  "## L0 —",
  "## L1a —",
  "## L1b —",
  "## L1c —",
  "## L1d —",
] as const;
const VERDICT_RE = /\*\*Verdict: (established|PARTIAL|code-complete|blocked)/i;

/** Ledger verdict keyword -> machine state status. `code-complete`
 *  is implementation-done, not accepted — it maps to `partial`. */
const VERDICT_TO_STATE: Record<string, string> = {
  established: "accepted",
  partial: "partial",
  "code-complete": "partial",
  blocked: "reacceptance-required",
};

/** Sections that carry a single layer's verdict, with the matching
 *  state-file key (L2–L5 share one frozen section and are enforced via
 *  validateState's L2+ rule instead). */
const VERDICT_SECTIONS: [string, keyof LayerState["layers"]][] = [
  ["## L0 —", "L0"],
  ["## L1a —", "L1a"],
  ["## L1b —", "L1b"],
  ["## L1c —", "L1c"],
  ["## L1d —", "L1d"],
];

export function checkLedgerState(text: string, state: LayerState): string[] {
  const stateErrors = validateState(state);
  if (stateErrors.length > 0) {
    return [`invalid ${STATE_PATH}`, ...stateErrors];
  }
  const errors: string[] = [];
  for (const [section, layer] of VERDICT_SECTIONS) {
    const start = text.indexOf(section);
    if (start < 0) {
      continue; // missing-section error already reported by validate()
    }
    const next = text.indexOf("\n## ", start + section.length);
    const slice = text.slice(start, next < 0 ? undefined : next);
    const match = slice.match(VERDICT_RE);
    if (!match) {
      continue; // missing-verdict error already reported by validate()
    }
    const expected = VERDICT_TO_STATE[match[1]!.toLowerCase()];
    const actual = state.layers[layer]?.status;
    if (expected !== actual) {
      errors.push(`LEDGER_STATE_MISMATCH: ${layer} ledger verdict "${match[1]}" but ${STATE_PATH} status "${actual}" — one canonical source only; acceptance is issued via review, never by editing either file alone`);
    }
  }
  return errors;
}

export function validate(text: string): string[] {
  const errors: string[] = [];
  for (const section of REQUIRED_SECTIONS) {
    if (!text.includes(section)) {
      errors.push(`missing section: ${section}`);
    }
  }
  for (const ref of REQUIRED_ISSUE_REFS) {
    if (!text.includes(ref)) {
      errors.push(`missing child-issue reference: ${ref}`);
    }
  }
  for (const layer of VERDICT_LAYERS) {
    const start = text.indexOf(layer);
    if (start < 0) {
      continue; // the missing-section error above already reports it
    }
    const next = text.indexOf("\n## ", start + layer.length);
    const slice = text.slice(start, next < 0 ? undefined : next);
    if (!VERDICT_RE.test(slice)) {
      errors.push(`missing verdict in section: ${layer}`);
    }
  }
  return errors;
}

function selfTest(): void {
  const good = readFileSync(GATE_PATH, "utf8");
  const goodState: LayerState = JSON.parse(readFileSync(join(REPO_ROOT, STATE_PATH), "utf8"));
  const cases: [string, string, boolean][] = [
    ["canonical ledger passes", good, true],
    [
      "empty doc fails",
      "",
      false,
    ],
    [
      "missing L1d section fails",
      good.replace("## L1d — Terminal Foundation (#938)", "## L1d removed"),
      false,
    ],
    [
      "missing issue ref fails",
      good.replaceAll("#1014", "#9999"),
      false,
    ],
    [
      "missing verdict fails",
      // Strip every layer's verdict keyword — counting patterns, not
      // sections, so a single replace would leave another layer's
      // matching verdict in place.
      good.replace(/\*\*Verdict: (established|PARTIAL|code-complete)/gi, "Verdict dropped"),
      false,
    ],
    [
      "single-layer verdict drop fails",
      good.replace("**Verdict: PARTIAL — core path established.**", "Verdict dropped."),
      false,
    ],
  ];
  let failed = 0;
  for (const [name, input, shouldPass] of cases) {
    const errors = validate(input);
    const ok = shouldPass ? errors.length === 0 : errors.length > 0;
    if (!ok) {
      failed++;
      console.error(`self-test FAIL: ${name} -> ${JSON.stringify(errors)}`);
    }
  }

  // Ledger ↔ machine-state consistency (Git 正本の整合, #1071).
  const stateCases: [string, string[], boolean][] = [
    ["canonical ledger matches canonical state", checkLedgerState(good, goodState), true],
    [
      "ledger claiming L1b established while state says reacceptance-required fails",
      checkLedgerState(
        good.replace("**Verdict: blocked — re-acceptance required (#908, 2026-12-04).**", "**Verdict: established.**"),
        goodState,
      ),
      false,
    ],
    [
      "state claiming L1b accepted while ledger says blocked fails",
      checkLedgerState(good, {
        ...goodState,
        layers: { ...goodState.layers, L1b: { status: "accepted", issue: 1015, evidence: [{ path: "../../docs/migration/ledger/port.json", sha256: "a".repeat(64) }] } },
      }),
      false,
    ],
    [
      "state leaving L2 unfrozen while L1 is unaccepted fails",
      checkLedgerState(good, { ...goodState, layers: { ...goodState.layers, L2: { status: "partial", issue: 908, evidence: [] } } }),
      false,
    ],
    ["state with wrong authority fails", checkLedgerState(good, { ...goodState, authority: "#908:2026-12-03" }), false],
    ["state without quarantine contract fails", checkLedgerState(good, { ...goodState, quarantine: null as never }), false],
  ];
  for (const [name, errors, shouldPass] of stateCases) {
    const ok = shouldPass ? errors.length === 0 : errors.length > 0;
    if (!ok) {
      failed++;
      console.error(`self-test FAIL: ${name} -> ${JSON.stringify(errors)}`);
    }
  }
  if (failed > 0) {
    console.error(`self-test: ${failed} case(s) failed`);
    process.exit(1);
  }
  console.log("self-test: PASS");
}

if (process.argv.includes("--self-test")) {
  selfTest();
} else {
  const ledger = readFileSync(GATE_PATH, "utf8");
  const state = JSON.parse(readFileSync(join(REPO_ROOT, STATE_PATH), "utf8")) as LayerState;
  const errors = [...validate(ledger), ...checkLedgerState(ledger, state)];
  if (errors.length > 0) {
    for (const e of errors) console.error(`layer-gates: ${e}`);
    process.exit(1);
  }
  console.log("layer-gates: ok");
}
