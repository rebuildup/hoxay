# Release spec — v0.10.0 CPUI Core workflow (program #1081)

- Canonical program: issue #1081
- Status: **reconciled R0 baseline** — this document is the source of
  truth for the v0.10.0 release scope, the OS × backend × distribution
  matrix, the shipping status of each path, and the acceptance contract
  of the candidate. Reconciled per the #1081 2026-12-16 release-boundary
  decision (issue #1481); earlier "practical coexistence" drafts and
  their freeze evidence do not carry over.
- Release boundary: **one functional unit — CPUI Core workflow**
  (#1081 2026-12-16). Full CPUI migration (#1381) is a multi-release
  program; this spec does not gate on it.
- Authority: `AGENTS.md`, ADR-0041 (CPUI target, GPUI canonical until
  equivalence), ADR-0043 (Pen visual canonical), ADR-0039 (herdr
  auto-start), ADR-0040 (native macOS canonical),
  `docs/design/migration-policy.md`, ADR-0036 (tiered verification),
  `organization/profiles/release-driven-solo.md`, issue #1117 (Core
  workflow practical contract), issue #1474 (L1b acceptance contract).
- Companion ledger: issue #1081 comments carry the per-stage progress.

## 1. Current state (verified at R0 restart, 2026-12-16+)

| Fact | Value | How verified |
| --- | --- | --- |
| Released source state (`main`) | `14898d74` = tag `v0.9.0` | `git rev-parse main v0.9.0` |
| Published release | `hoxay v0.9.0`, 2026-11-29 | `gh release view v0.9.0` |
| Active integration branch | `release-0-10-0` @ `657b505b` | `git rev-parse release-0-10-0` |
| Train handoff | `release-0-10-0` cut at the `release-0-9-0` head `657b505b` — identical tree, zero content delta; all open ticket PRs retargeted; `release-0-9-0` preserved but no longer receives merges | #1081 2026-12-16 trigger 1, PR #1480 |
| Post-v0.9.0 delta | 1,713 commits ahead / 2 behind `main` | `git rev-list --count` |
| Package version | `0.10.0` on the train, `0.9.0` on `main` | `package.json` both refs |
| Published tag | `v0.9.0` — **must not move** | program constraint |
| Release PR | #1480 (`release-0-10-0 → main`, draft; supersedes #1115) | `gh pr view 1480` |
| CPUI layer ledger | L0/L1a `accepted`, L1b `reacceptance-required`, L1c/L1d `partial`, L2–L5 `frozen` | `docs/migration/cpui/layer-state.json` |

**Train decision (settled).** The 2026-12-16 user decision fixed the
release as **v0.10.0** on a correctly versioned integration line. Per
the release profile ("1 release train = 1 version = 1 integration
branch"), `release-0-10-0` is the single integration line; the stale
`release-0-9-0` name is preserved for history but is not a competing
train. Version bump rules (ADR-0018): the candidate ships a new
explicit-selection backend path (CPUI) as its feature unit — additive,
no removal, no incompatible contract change → **minor** → `0.10.0`,
already reflected in the branch's `package.json`.

## 2. OS × backend × distribution matrix

Each cell states the **shipping status** and the **admission
requirement** for the candidate. "stable" = users are told to use it;
"explicit opt-in" = users must select it, and the default path does not
change; "not shipped" = must not appear in public install instructions.

| OS | Backend | Distribution path | Status in candidate | Admission requirement |
| --- | --- | --- | --- | --- |
| macOS (arm64) | **GPUI** (`crates/herdr-ui` → `native-dist.noindex/hoxay.app`) | pc-setup `install.sh --flavor native` | **stable** — default since v0.9.0, must not regress | R5 real-machine leg on the frozen SHA |
| macOS (arm64) | **Electron** (`web/desktop/main.ts` → `release.noindex/mac-arm64/hoxay.app`) | pc-setup `install.sh --flavor electron` | **explicit opt-in** (web fallback / recovery path) | R5 packaged leg on the frozen SHA |
| macOS (arm64) | **CPUI** (`crates/ui-cpui` → `native-dist.noindex/hoxay-cpui.app` via `scripts/build/native.ts --ui cpui`) | pc-setup `install.sh --flavor cpui` (pc-setup #394, merged; Windows `install.ps1` cpui flavor per #503) | **explicit opt-in — the v0.10.0 feature unit**: the CPUI Core workflow ships as an explicitly selectable path; it is never the silent default | All §3 contracts PASS on the frozen SHA **and** the managed install/update/rollback leg verified on that SHA (#1007/#1202 evidence); support matrix names it explicitly |
| Windows 11 | **Electron** | pc-setup `install.ps1` | **stable** — unchanged since v0.9.0, must not regress | R5 Windows leg on the frozen SHA |
| Windows 11 | **CPUI** | — | **candidate, inclusion conditional** — converges independently on the same core contract (#1202/#1341); ships in v0.10.0 only with same-candidate core + managed-distribution evidence; otherwise deferred to the next train and the existing Windows Electron path carries Windows | core contracts + managed install/update/rollback on real Windows hardware |
| Windows 11 | GPUI | — | **not shipped** (#744 open) | toolchain/bundle/install.ps1 legs + real device |
| macOS (Intel) | any | — | **not verified** — no Intel device | must be declared as a known limitation, not implied |

Backends per OS are **mutually exclusive within one install**: a managed
install records exactly one flavor, and update/rollback follow the
recorded flavor rather than switching it. A CPUI launch must never be
counted as a GPUI/Electron success, and vice versa.

## 3. Acceptance contract — CPUI Core workflow

A candidate qualifies for release only when all of the following hold
for every path the §2 matrix marks as shipped. Failure, non-execution
and "not applicable" are three distinct outcomes; only the first
blocks. Contracts that do not apply to a shipped path are named as
such — they are not silently skipped.

The shipped feature unit is the **Core workflow** (#1117): from a
normal hoxay launch, connect to the current herdr session, operate
workspace/tab/pane, run real terminal work (Neovim, agents) without
returning to the Ghostty/herdr TUI, check and intervene on agent
status/blocked prompts, and return to the same work after
disconnect/restart.

### 3.1 Product-path usability (per shipped OS × backend)

- The app reaches an operable state within the existing **spawn →
  operable 5 s** contract, measured on the real packaged artifact, not
  on a debug build. "Operable" is the product's own signal: `observe()`
  answers with a route **and** the health path responds — the same
  `OPERABLE_PROBE` the `#640` harness uses. Timeout handling follows the
  existing contract: on timeout, only the verification target is
  collected; herdr is never stopped; unmeasurable/unresponsive results
  are never recorded as PASS.
- Terminal contract (L1c/L1d applicable scope, #938/#1016/#640): real
  PTY cell-grid rendering, keyboard input and ordering, IME, paste,
  selection/copy, scrollback and mouse; attach/resize/mirror semantics
  preserve the live session.
- Workspace contract: workspace/tab/pane create, select, move, split,
  zoom and close work through the real product path; the workspace
  switch reflects within the existing responsiveness bound.
- Agent contract: agent status display, intervention and prompt answers
  work; prompt answers go through the prompt-answer API (`agent.prompt`
  / prompt-answer API), never guessed digit keys. Agent status must not
  depend on a dedicated plugin surface being ported.
- Connection contract: local and remote connect, herdr auto-start
  (ADR-0039), reconnect and settings persistence survive an app
  restart; a reconnect must not lose settings, drafts or running herdr
  sessions. Input typed by the user is never sent automatically after a
  disconnect (bridge invariant).
- Daily-use evaluation: operability, visibility and operation efficiency
  are assessed as real use, not by bridge_ready or internal state alone
  (#1117 acceptance list).
- Historical baseline (not candidate proof): spawn-anchored measurements
  at `e48190dc` recorded CPUI macOS arm64 operable at 185 ms and GPUI
  native at 1,863 ms (PASS); packaged Electron legs and Windows legs
  were re-measured clean under #1089/#1099. All shipped paths are
  re-measured on the frozen SHA — prior PASS does not transfer.

### 3.2 Distribution contract

- managed install → launch → update → rollback works on the frozen SHA,
  for every flavor the candidate ships, on every OS in §2.
- Update keeps the recorded flavor. Rollback restores the previous
  artifact and keeps the flavor. A failed install or update leaves the
  installed app untouched.
- Two backends never run against the same herdr session concurrently by
  accident; double-launch and port/lock collisions are prevented.
- herdr auto-start (ADR-0039) still works from a cold start, and the
  herdr session and its work state survive the app's exit.
- The CPUI path is reachable by explicit selection only, and only where
  §2 marks it shipped. Interim/personal deployments follow #1117's
  managed-path rules and are not public-shipping evidence.

### 3.3 Evidence contract

- Screenshots are of the real product, taken from an isolated herdr
  session — never the maintainer's live session.
- A screenshot alone is not a visual pass: an independent reviewer reads
  the actual image and records defects in structure, icons, density,
  typography, placement and operability versus the canonical reference —
  the Pen frames for CPUI visual acceptance (ADR-0043,
  `docs/design/cpui/pen-canonical.md`), scoped to the regions the
  candidate actually ships per #1474 contract C3, the Electron/T3
  reference for the web leg and for states Pen does not define.
- Measurements are recorded with the measured SHA, the method and the
  raw artifact path.
- Every cell in §2 that is not shipped or not verified is named
  explicitly in the release notes and the README.

### 3.4 Layer-gate contract

- Only CPUI results that passed the applicable `#908` layer gate are
  included. Un-established functionality is **not** substituted by
  approximate UI, and a placeholder UI is not a completed surface.
- The CPUI scope gate runs against the trusted release base on ticket
  PRs. Check layer integrity and any [feature assignment](migration/layer-gates.md#individual-feature-tickets-1789)
  before integration. Do not freeze a candidate with a failing gate.
  Release-to-main does not repeat the ticket check on its cumulative diff.
- Layer ledger at R0 restart: L0/L1a `accepted`; L1b
  `reacceptance-required` — its evidence scope for this release is the
  **L1b-owned regions** of the Pen frames per #1474 contract C3 (the
  2026-12-16 ruling), not every Pen export; L1c/L1d `partial` — the
  terminal/input contracts above apply; L2–L5 `frozen`.
- Dedicated plugin surfaces (Projects Registry, Project Scripts, Git,
  Worktrees, Conversations, Handoffs, Artifacts, Checkpoints, Usage,
  Automations, Controls, MCP, Secrets, TextGen and the remaining Pen
  content/variants the Core workflow does not use) are **out of scope
  for v0.10.0** — deferred to later function-complete trains per #1381.
  They are not release blockers, but no shipped core feature may render
  a placeholder or claim unestablished functionality.

## 4. Explicit non-goals for this release

- Switching the default backend to CPUI; removing the GPUI or Electron
  path; removing the Electron/Web fallback.
- Completing the full CPUI parity work or any dedicated plugin surface —
  next-train vertical slices per #1381 (each with real UI → real
  data/operations → state/errors → Pen → local/RC proof).
- Windows CPUI inclusion without the same-candidate evidence defined in
  §2; an unevidenced Windows CPUI path must not be advertised.
- Guard, CI or scope-gate relaxation. A ticket whose only way forward is
  a relaxed gate is blocked, not waived.
- Merging `release-* → main`, tagging or publishing without explicit
  maintainer authorization for that specific candidate.

## 5. Stage ledger

| Stage | Deliverable | Where the evidence lives |
| --- | --- | --- |
| R0 | This spec + train rules + matrix + acceptance contract | this file, issue #1081, #1481 |
| R1 | Shipping-path blocker triage with measurements | issue #1081, `docs/design/evidence/` |
| R2 | CPUI accepted-vs-missing classification against the Core workflow contracts | issue #1081, #1474, `docs/migration/cpui/layer-state.json` |
| R3 | Distribution convergence (install/update/rollback/flavor) | issue #1081, pc-setup #394/#1007 |
| R4 | README / release notes / screenshots + independent visual review | `README.md`, `docs/release-notes.md`, `docs/design/evidence/` |
| R5 | Frozen candidate + full real-machine verification | frozen SHA, `docs/design/evidence/` |
| R6 | Release PR ready for review | #1480 (`release-0-10-0 → main`) |
