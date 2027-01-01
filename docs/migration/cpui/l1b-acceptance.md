# L1b acceptance contract — re-acceptance criteria (issue #1015, program #908)

L1b is the layout engine and the real product shell structure:
sidebar/list, workspace header/tab strip, multi-pane canvas
(split/zoom/resize), right panel (dock/open/close/resize/overlay),
with all regions composed simultaneously. Acceptance judges the
**real product window** against the canonical — Pen frames for
visual/structural questions (ADR-0043,
`docs/design/cpui/pen-canonical.md`), the Electron product path
for semantics, states and operations where Pen is silent. Region
dimensions, story rectangles and average similarity never
establish L1b (averaging is prohibited outright: a Pen mismatch is
FAIL even when other evidence matches).

This document is the acceptance contract an independent reviewer
checks before an `acceptance` record for
`L1b: reacceptance-required -> accepted` is installed in
`docs/migration/cpui/layer-state.json` (mechanism: #1071). Each
criterion names its evidence and the command or artifact that
re-verifies it on the candidate SHA under review.

## Canonical references (fixed inputs, not L1b outputs)

| Input | Role |
| --- | --- |
| Pen document + exports (`docs/design/cpui/pen-canonical.md`, `docs/design/evidence/1303/`) | visual / structural / information-placement canonical (ADR-0043, #1309) |
| Electron `web/src/shell**` + `docs/design/cpui/app-shell-layout.md` | semantic / behavioral / operations contract; region metrics where Pen is silent |
| `docs/design/cpui/shell-inventory.md` | canonical diff inventory and dependency order |

## Acceptance criteria

### C1 — Canonical structure, no invented UI

The product shell contains no structure absent from the canonical:
no invented "Machines"/"Workspaces" sidebar headings (single-machine
flat list; multi-machine machine-folder grouping per canonical),
no placeholder rows, fake panels or surrogate controls. Every
visible region, row and control in the shell maps to a Pen node or
an Electron semantic element (inventory in `shell-inventory.md`).

### C2 — Simultaneous region composition (real product window)

Sidebar/list, workspace header + tab strip, canvas with multiple
panes, and right panel are composed simultaneously in the real
product window at the candidate SHA — not story rectangles. Formal
lower components (List/ListItem, header/tab/panel/resize handle)
build the structure in dependency order; interim-shaped substitutes
are defects, not progress.

### C3 — Same-state comparison evidence (Pen verdict is the visual gate)

Visual/structural acceptance is **CPUI capture vs Pen frame** only
(ADR-0043 §5, `pen-canonical.md` §10.3–10.4): the Electron leg is
semantic/diagnostic evidence only, never visual acceptance
(Electron-only evidence is `invalid-old-basis`), and a Pen mismatch
is FAIL even when the Electron leg matches. The verdict CLI must
return `accept` for every committed Pen export
(`docs/design/evidence/1303/`) **whose acceptance target is L1b-owned
shell/chrome** — the §8 layer table in `pen-canonical.md` is the
arbiter of applicability. Frames whose target is frozen content
(Settings `TPVUE`, Source Control `JoPwB`, right-panel *contents*,
usage modal, per §8) are evaluated for chrome composition only:
their frozen-content regions are exempt exactly as C5 states, and
their verdict must still `accept` on every L1b-owned region they
contain. The same rule applies to every applicable unlisted Panel
Library state. No frame subset may be cherry-picked.

```sh
bun scripts/visual/verdict.ts evidence.json scenario.json capture.png "$candidate_sha" verdict.json
```

Only `accept` exits successfully; keep `capture.png.json` beside
the PNG. No frame subset may be cherry-picked.

One bounded exception exists for OS-painted chrome (#1494): where a
scenario region contains standard OS-rendered window controls (macOS
`HiddenInset` traffic lights), the scenario may declare `osOwnedHue`
and an evidence item may claim `osOwnedHueMatch` only with `osControl`
proof — same machine, OS build, appearance and active state, measured
hue equal to the platform's own standard control — plus independent
review. The claim is artifact-bound: the verdict CLI byte-verifies the
referenced standard-control capture and cross-checks the observed OS
build and active state (`pen-canonical.md` §10.6, ADR-0042
amendment). Hue divergence from the standard control still rejects;
every other axis and every app-drawn pixel remains bound to literal
Pen canonical.

Same-state product captures additionally cover, at the candidate
SHA/OS/viewport/DPI/theme against equivalent isolated snapshot/PTY
state (region- and element-level comparisons recorded):

- single machine, single pane; sidebar internals present
  (search row, agents dock/shelf — the absence that defined the
  interim defect)
- multiple machines (folder grouping)
- split panes (canonical split only — no invented split-drag)
- zoomed pane
- sidebar open/closed; right panel docked, overlay (distinct from
  docked), hidden/reopened; panel add/open flows
- pane overflow menu; tab-strip overflow (horizontal scroll /
  chevrons); sidebar vertical-scroll overflow with fixed
  header/footer
- narrow Sheet branch (≤980px: scrim, light-dismiss, reopen
  geometry, per `app-shell-layout.md` §5)
- resize of sidebar and panel within contract clamps

Verify: `scripts/matrix/capture-shell.sh` scenario matrix
(`docs/design/evidence/shell-matrix*/`) for semantic same-state
comparison, plus the Pen verdict runs above for visual acceptance.
States listed above that the current scenario set does not cover
(panel overlay vs docked, hidden→reopened, sidebar vertical-scroll
overflow, resize-within-clamps, tab-strip overflow chevrons) require
new scenarios or equivalent real-window captures recorded with
candidate SHA + fixture state — the existing matrix output is not by
itself the complete evidence. A capture without a reviewer verdict
is existence evidence, not acceptance.

### C4 — Real-operation proofs

Shell operations execute through the real product path: panel
dock/hide/reopen, add-menu, resize drag clamps, sidebar rail
resize, narrow-window transitions. Existing canonical herdr
operations remain the contract.

Verify: operated-state captures from the **real product window**
for each operation (the C3 capture machinery performing the
gesture, with before/after states recorded), green at the
candidate SHA. `crates/ui-cpui/tests/shell_ops.rs` is supporting
**offscreen** input-path evidence only (Offscreen +
`Context::inject_input` over an isolated test bridge) — it does
not by itself satisfy this criterion, and any operation without
real-window operated-state evidence is recorded as an open gap,
not a pass.

### C5 — Scope discipline (frozen layers excluded)

L1b acceptance covers app-shell regions only. Formal composites
and the panel host/store lifecycle that the shell composition
exercises (context cards/menus, keep-mounted panel store) are
C1/C2 blockers, not deferrable by layer name. Only plugin-specific
surface *contents* and application wiring are L4/L5 scope: they must
not be smuggled into the L1b record. The authoritative frozen set is
`FROZEN_SCOPE_PATH` in `scripts/scope/check-cpui.ts` —
`components/surfaces/**` and `components/worktrees_surface.rs`.
`plugins/**` also hosts lower-layer stores; review shared wiring for
scope. Ordinary L1b work needs no hunk approvals. Independently assigned
[feature tickets](../layer-gates.md#individual-feature-tickets-1789)
cannot supply L1b acceptance.

Verify: `bun scripts/scope/check-cpui.ts <trusted-base> <candidate>`
PASS with the record's evidence installed at the base.

### C6 — No interim-shaped substitutes

No placeholder structures were added to make the shell look
complete. Unimplemented regions appear as recorded ledger gaps,
not as invented product UI. Reused legacy mechanisms are admitted
only where canonical fidelity is demonstrated by C3/C4 evidence;
non-conforming interim structure is removed or replaced.

## Explicitly out of L1b scope

These remain required by #908/#1381 but are **not** L1b acceptance
blockers; they gate their owning layers instead:

- Primitive-level visual re-acceptance of every component variant
  (L2, #931/#935/#954) beyond what the shell composition exercises.
- Composite-level re-acceptance beyond what the shell composition
  exercises (L3, #937/#908); shell-exercised composites are C1/C2
  blockers above.
- Plugin surface contents and application/data integration
  (L4/L5, #939/#1006) — frozen by default; #1789 does not accept a layer.
- Rendering/input depth (L1c) and terminal attach/PTY contracts
  (L1d) beyond the shell composition that hosts them.

## Record proposal checklist (for the independent reviewer)

Before installing `L1b: reacceptance-required -> accepted`:

- [ ] C1–C6 each verified against the candidate SHA; results
      recorded with SHA + date.
- [ ] Any criterion found failing gets an exact ticket
      (reproduction + fix scope) rather than a state rewrite;
      L1b stays `reacceptance-required` until it lands and the
      criterion re-verifies.
- [ ] `contract` = `{path, sha256}` pinning this file at the
      trusted base; `evidence` = a non-empty list of `{path,
      sha256}` artifacts actually consulted (same-state comparison
      records, Pen verdict outputs, operation-proof records);
      `review.reviewer` names the independent reviewer,
      `review.date` is an ISO `YYYY-MM-DD` date, and `review.pr`
      names the record-install PR (all mandatory per
      `STATE_ACCEPTANCE` in `check-cpui.ts`).
