# L0 evaluator contract — acceptance criteria (issue #1451, program #908)

L0 is the conformance / verification foundation. Per the #908 revision
(2026-12-15 clarification), L0 acceptance means the *evaluation
machinery itself* is established: complete target inventory, canonical
mapping, shared fixtures, dependency graph, a working multi-axis
evaluator, and machine-detectable fault proofs. **L0 acceptance does
not require every surface to pass** — per-story/per-axis FAIL, UNVERIFIED
and N/A results are legitimate outputs of a working evaluator.

This document is the acceptance contract an independent reviewer checks
before an `acceptance` record for `L0: partial -> accepted` is installed
in `docs/migration/cpui/layer-state.json` (mechanism: #1071,
`scripts/scope/check-cpui.ts`). Each criterion names its evidence and
the command that re-verifies it on the candidate SHA under review.

## Canonical references (fixed inputs, not L0 outputs)

| Input | Role |
| --- | --- |
| Electron `src/` + `docs/design/ux/*` + `docs/migration/contracts/*` | semantic / behavioral / compatibility canonical for states Pen does not cover |
| `docs/design/cpui/pen-canonical.md` + committed Pen export (`docs/design/evidence/1303/`) | visual / structural / information-placement canonical (ADR-0043, #1309) |
| T3 Code | reference for uncovered states |
| herdr TUI | daily-use semantic contract |

## Acceptance criteria

### C1 — Full-target inventory and canonical mapping

Every UI surface/component that the CPUI product must reproduce is
inventoried and mapped to its canonical source(s). Inventory artifacts:

- `docs/migration/cpui/product-coverage.md` — per-surface coverage table
  with layer attribution and evidence status.
- `docs/migration/ledger/port.json` (schema v3) + `icon.json` —
  per-component provenance and icon parity, drift-checked in CI.
- `docs/migration/capabilities.json` + `scripts/check/` ledgers —
  capability-level conformance scenarios.

Verify: `bun scripts/ledger/check-port.ts`,
`bun scripts/ledger/check-icon.ts`, `bun scripts/check/layer-gates.ts`
(all run in `scripts/ci.sh`).

### C2 — Shared story/fixture contract

Component-level render/input/state equivalence is expressed once as
versioned story manifests consumable by both the Web runner and the CPUI
Native Story Runner — never as framework-specific selectors.

Evidence: `docs/migration/story/contract.md` (manifest v1),
`quality/harness/story/stories/**`, `scripts/story/check-manifest.ts` enforced
in `scripts/ci.sh`.

### C3 — Dependency graph

Layer ordering and per-layer ownership are machine-checked, not
conventional: `LAYERS` order in `scripts/scope/check-cpui.ts` +
`STATE_DEPENDENCY`/`STATE_PREMATURE` rules in `validateState`; the
layer-gate ledger `docs/migration/layer-gates.md` is kept consistent
with `layer-state.json` by `scripts/check/layer-gates.ts`.

### C4 — Multi-axis evaluator

Web-leg and CPUI-leg evidence pairs are judged on eight independent
axes (asset, token, geometry, structure, pixel, semantic, interaction,
performance); no axis may pass silently — each emits
PASS/FAIL/UNVERIFIED with its evidence, and UNVERIFIED is never
collapsed into PASS. Mean image similarity alone never decides.

Evidence: `scripts/story/evaluate-axes.py` (pairs legs by
story/case/theme identity across flat and nested layouts, #1451),
`docs/migration/story/evaluation.md`, committed aggregate
`quality/harness/story/evidence/eval/summary.json` (652-pair corpus; the
summary records the generation `git_sha` and repo-relative leg dirs,
and per-axis totals are regenerable via the documented commands).
Capture PNGs are gitignored, so the pixel axis reports UNVERIFIED
from the committed corpus alone — evaluator validity does not depend
on pixel PASS, and UNVERIFIED is never collapsed into PASS.

### C5 — Verdict distinction: N/A, UNVERIFIED, blocked, FAIL

The evaluator and gate ledgers must distinguish "not applicable",
"not verified", "blocked" and "failed" — a missing measurement is never
reported as a pass. Mechanisms: axis-level UNVERIFIED rules
(`evaluation.md` §Axes), `STATE_EVIDENCE`/`STATE_DEPENDENCY`/
`STATE_PREMATURE`/`BOOTSTRAP_ACCEPTANCE` in `validateState`,
`VERDICT_TO_STATE` mapping in `layer-gates.ts`, and the
`product-coverage.md` per-row evidence-status column.

### C6 — Fault proofs (evaluator validity counterexamples)

The evaluator must demonstrably detect the failure classes it exists
to catch: dropped semantic nodes, dropped assets, geometry inflation,
and dropped interactions — on BOTH legs — plus the Pen visual verdict
rejecting obsolete/mismatched evidence. Measured fault-injection runs
are committed under `quality/harness/story/evidence/*-fault*/` and
`eval-*-fault-*-vs-*`/`eval-*-vs-*-fault-*` summaries; each records the
expected axis FAIL.

Verify: `bun scripts/visual/verdict.test.ts` (synthetic fixture cases:
Pen match/mismatch, Electron-only match, hash mismatch, missing
state — per #1318 acceptance), and the committed fault summaries show
non-zero FAIL counts on the targeted axes.

### C7 — Enforcement is executable, not documentary

Every contract above is wired into a gate that runs from the trusted
base: `scripts/ci.sh` (manifest, ledgers, layer-gates, scope self-tests)
and `.github/workflows/cpui-scope.yml` + `release-path.yml`
(`check-cpui.ts` from trusted base on PR base/head SHAs, with
base-advance re-evaluation per #1170). A candidate cannot approve its
own scope or acceptance.

## Explicitly out of L0 scope

These remain required by #908/#1381/#1117 but are **not** L0 acceptance
blockers; they gate the upper layers and release candidate instead:

- Per-surface visual/behavioral PASS on the integrated candidate
  (L4 surfaces re-evaluation, #939/#1381).
- Windows capture/diagnostics parity for the Pen verdict harness and
  real-hardware window probes (#1202, #1384 diagnostics) — required
  before the affected layers' acceptance, tracked there.
- All-scenario integration on one candidate SHA (`product-coverage.md`
  統合候補 SHA) — L5/#1081 release-candidate work.
- Real-machine daily-use acceptance (#1117) — program-level, post-L1.

## Record proposal checklist (for the independent reviewer)

Before installing `L0: partial -> accepted`:

- [ ] C1–C7 each verified against the candidate SHA with the commands
      above; results recorded with SHA + date.
- [ ] Any criterion found failing gets an exact ticket (reproduction +
      fix scope) rather than a state rewrite; L0 stays `partial` until
      the ticket lands and the criterion re-verifies.
- [ ] `contract` = this file's blob SHA at the trusted base;
      `evidence` = the hashed artifacts above that the reviewer
      actually consulted; `review.reviewer` names the independent
      reviewer; `review.pr` = the record-install PR.
