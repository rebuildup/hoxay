# UI conformance scenario format (issue #238)

Framework-independent UI scenarios shared by the current Electron client
and the future GPUI host. A scenario is **data**: a semantic initial
fixture, an ordered list of semantic actions, wait conditions, and
semantic assertions. It must never contain DOM selectors, React
component names, or Rust-internal types — adapters translate semantic
targets to their platform's reality.

Canonical behavior contracts: `docs/migration/contracts/ui-shell.md`
and siblings; capabilities: `docs/migration/capabilities.json`.

## Files

```
quality/harness/ui/
  targets.json            semantic target registry (stable IDs)
  scenarios/<area>/*.json versioned scenarios
  lib/                    runner + adapter interface (types.ts, runner.ts)
  adapters/electron.ts    real-app driver over CDP (Input.dispatch* + uiObserve)
  adapters/gpui.ts        JSON-lines client for the GPUI test host
  adapters/cpui.ts        JSON-lines client for the CPUI conformance host
  evidence/<adapter>/     recorded run results (herdr-t3/ui-evidence v1)
  run.ts                  scenario runner CLI
crates/ui-test-host/      durable GPUI test host (real gpui window + input)
crates/ui-cpui/           CPUI component ports + ui-cpui-host conformance host
scripts/electron/ui.sh    full-stack launcher: fixture herdr session -> bridge -> vite -> electron -> scenarios
scripts/ui/check-scenarios.ts   validator (CI)
```

## Scenario format v1

```json
{
  "format": "herdr-t3/ui-scenario",
  "version": 1,
  "id": "shell.session-switch-preserves-state",
  "capability": "ui.shell",
  "contract": "ui-shell@1",
  "fixture": "two-workspaces-two-panes",
  "os": ["macos", "windows-11"],
  "steps": [
    { "action": "select", "target": "workspace.item", "params": { "id": "w1" } },
    { "action": "terminal.scroll", "target": "terminal.pane", "params": { "rows": -10 } },
    { "action": "select", "target": "workspace.item", "params": { "id": "w2" } },
    { "action": "select", "target": "workspace.item", "params": { "id": "w1" } },
    { "assert": "state.selected_workspace", "equals": "w1" },
    { "assert": "terminal.scroll_offset", "target": "terminal.pane", "params": { "id": "p1" }, "equals": -10 }
  ]
}
```

- `fixture` names an initial-state fixture (isolated herdr test
  profile; never the user's live session — AGENTS.md §3).
- `adapters` (optional) lists the adapters the scenario claims; absent
  means every adapter. Use it only when a contract genuinely cannot be
  expressed on an adapter yet (e.g. a pixel-frame geometry check the
  semantic GPUI test host cannot measure) — the readiness gate then
  requires PASS evidence only from the claimed adapters. `adapters_note`
  (optional string) records why the restriction exists. The runner
  (`quality/harness/ui/run.ts`) enforces the declaration: unclaimed scenarios
  are reported as `SKIP` and recorded under `evidence/<adapter>/` with
  `skipped: true` + `skip_reason` — never executed and never a silent
  pass (issue #631). Adapter names are validated against the runner's
  known set (`electron`, `gpui`, `cpui`) so a typo cannot silently drop coverage
  on every adapter.
- `action`/`assert` come from the closed vocabularies in
  `scripts/ui/check-scenarios.ts`; `target` must exist in
  `targets.json`.
- `wait` (optional per step): `{ "until": "<assert-id>", "timeout_ms": N }`
  — assertions double as wait conditions.
- Assertions are **semantic**: selected workspace, scroll offset,
  focus location, visibility, enabled state — not pixels. Visual
  quality stays with the existing evidence/visual-review process;
  screenshot comparison (when added) fixes viewport/theme/font/DPI and
  complements, never replaces, structural assertions.

## Design-system conformance is a separate axis (issue #412)

These scenarios prove semantic equivalence only. Design-system
conformance — inherited tokens, primitives, composition rules, type
hierarchy, and reference visual fidelity — is governed by contract
`design-system@1` (`docs/migration/contracts/design-system.md`), which
all B6 capabilities pin. Under ADR-0043 the visual reference for the
CPUI leg is the Pen document (`docs/design/cpui/pen-canonical.md`);
T3 remains the reference for states Pen does not define. It is enforced
by contract tests, the `verification.md` capture/side-by-side pipeline,
and RC manual review — never by pixel assertions in this scenario
format.

## Status

- **Electron adapter: implemented.** `quality/harness/ui/adapters/electron.ts`
  drives the real app over CDP (`Input.dispatchMouseEvent` for clicks and
  wheel, `Runtime.evaluate` for observation via the read-only
  `window.__herdrT3Ui.observe()` bridge in `web/src/lib/desktop/uiState.ts`). Launch
  the stack with `scripts/electron/ui.sh`, which seeds an isolated herdr
  fixture session — never the user's live session (AGENTS.md §3).
- **GPUI adapter: implemented.** `crates/ui-test-host` is a durable test
  host (not a throwaway demo): a real gpui window view with
  `debug_selector`s matching the semantic targets, driven through
  `TestAppContext` input simulation (`simulate_click`, `ScrollWheelEvent`
  over `debug_bounds`). `quality/harness/ui/adapters/gpui.ts` speaks JSON-lines
  over stdio; `UI_INJECT_FAULT` mirrors the Electron fault names.
- **CPUI adapter: implemented (issue #915).** `ui-cpui-host`
  (`crates/ui-cpui/src/bin/ui_cpui_host.rs`, state machine in
  `src/host.rs`) speaks the identical JSON-lines protocol and mirrors
  the GPUI host's fixture world, act/observe vocabulary and
  `UI_INJECT_FAULT` names. It is a headless *semantic* host: scenarios
  assert `state.*`/`goto.*`/`dialog.*`/`terminal.*` values, never
  pixels, so state-level parity is the honest CPUI stand-in until the
  product surfaces are ported — CPUI pixel rendering of this world
  arrives with the component-port tickets. `quality/harness/ui/adapters/cpui.ts`
  is a line-for-line port of the GPUI adapter client.
- **Same scenarios, same verdicts.** `bun quality/harness/ui/run.ts --adapter
  electron|gpui|cpui` replays every scenario on all implementations and
  records `herdr-t3/ui-evidence` v1 files under `quality/harness/ui/evidence/`.
- **Fault-injection proven.** `--inject-fault scroll-not-preserved` and
  `--inject-fault selection-lost` make the session-switch scenario FAIL
  on all adapters while unrelated scenarios still pass — the harness
  detects real misbehavior rather than rubber-stamping. The readiness
  gate (`scripts/readiness/check-migration.ts`, `ui-conformance`) requires
  committed PASS evidence for every scenario on every adapter it claims
  (all known adapters, unless `adapters` restricts it) plus FAIL
  evidence for both faults before it reports PASS.
- **Observation note.** Terminal scroll offsets are read from herdr's
  `pane.scroll.offset_from_bottom` via `session.snapshot` — herdr owns
  scrollback and `AttachScroll` moves the pane viewport server-side; the
  local ghostty engine on an attach client never scrolls its own
  viewport, so local engine state cannot observe it.
