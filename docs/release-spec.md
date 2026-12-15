# Release spec — next train after v0.9.0 (program #1081)

- Canonical program: issue #1081
- Status: **frozen baseline** — this document is the R0 deliverable and
  the source of truth for the OS × backend × distribution matrix, the
  shipping status of each path, and the acceptance contract of the
  candidate.
- Authority: `AGENTS.md`, ADR-0041 (CPUI target, GPUI canonical until
  equivalence), ADR-0039 (herdr auto-start), ADR-0040 (native macOS
  canonical), `docs/design/migration-policy.md`, ADR-0036 (tiered
  verification), `organization/profiles/release-driven-solo.md`.
- Companion ledger: issue #1081 comments carry the per-stage progress.

## 1. Current state (verified at R0, 2026-12-07)

| Fact | Value | How verified |
| --- | --- | --- |
| Released source state (`main`) | `14898d74` = tag `v0.9.0` | `git rev-parse main v0.9.0` |
| Published release | `hoxay v0.9.0`, 2026-11-29 | `gh release view v0.9.0` |
| Active integration branch | `release-0-9-0` @ `e48190dc` | `git rev-parse release-0-9-0` |
| Post-v0.9.0 delta on the branch | 816 commits | `git rev-list --count v0.9.0..release-0-9-0` |
| Published tag | `v0.9.0` — **must not move** | program constraint |
| Open PRs against the branch | #1079 (#1071), #1060 (#938), #906 (#809) | `gh pr list` |
| Open CPUI product tickets | #1003 #1004 #1005 #1006 #1007, #938 #1014 #1015 #1016, #940 #954 | `gh issue list` |
| CPUI layer ledger | L0/L1a/L1c/L1d `partial`, L1b `reacceptance-required`, L2–L5 `frozen` | `docs/migration/cpui-layer-state.json` |

**Train decision.** `release-0-9-0` was already published as v0.9.0 —
`main` and the `v0.9.0` tag point at the same commit, and the branch has
since advanced 816 commits *past* the published release. Per the
release profile ("1 release train = 1 version = 1 integration branch";
a train is cut from `main` at train start), the correct next train is a
**new** branch cut from the published baseline, with the 816-commit
delta carried forward — **not** a re-use or a rename of
`release-0-9-0`. The train number itself is settled at R5 (freeze), once
the shipped delta's version bump is known; this document fixes the
*rules* the number must satisfy, and R0 forbids inventing a competing
parallel train or renaming the existing one.

Version-bump rules for the next train (ADR-0018 semver, "version is
decided by the contract / release intent of the change being published",
not by the calendar):

- The candidate adds a **new opt-in backend** (CPUI) and a **new
  install flavor** — additive, no removal, no incompatible contract
  change → at least **minor**.
- The shipped baseline's default path is unchanged (GPUI stays
  canonical on macOS, Electron stays canonical on Windows 11) → **not**
  major.
- No bugfix-only release → **not** patch.

→ the next train is a **minor** bump. The exact triple is fixed at R5
and recorded in this section.

## 2. OS × backend × distribution matrix

Each cell states the **shipping status** and the **admission
requirement** for the candidate. "stable" = users are told to use it;
"explicit opt-in" = users must select it, and the default path does not
change; "not shipped" = must not appear in public install instructions.

| OS | Backend | Distribution path | Status in candidate | Admission requirement |
| --- | --- | --- | --- | --- |
| macOS (arm64) | **GPUI** (`crates/herdr-ui` → `native-dist.noindex/hoxay.app`) | pc-setup `install.sh --flavor native` | **stable** — default since v0.9.0 | R5 real-machine leg on the frozen SHA |
| macOS (arm64) | **Electron** (`desktop/main.ts` → `release.noindex/mac-arm64/hoxay.app`) | pc-setup `install.sh --flavor electron` | **explicit opt-in** (web fallback) | R5 packaged leg on the frozen SHA |
| macOS (arm64) | **CPUI** (`crates/ui-cpui` → `native-dist.noindex/hoxay-cpui.app`) | pc-setup CPUI flavor (pc-setup #394) | **explicit opt-in** — candidate only | ADR-0041 equivalence evidence **or** a narrowed, explicitly-labelled subset; must never be presented as the default |
| Windows 11 | **Electron** | pc-setup `install.ps1` | **stable** — unchanged since v0.9.0 | R5 Windows leg on the frozen SHA |
| Windows 11 | GPUI | — | **not shipped** (#744 open) | toolchain/bundle/install.ps1 legs + real device |
| Windows 11 | CPUI | — | **not shipped** | #1007 Windows leg |
| macOS (Intel) | any | — | **not verified** — no Intel device | must be declared as a known limitation, not implied |

Backends per OS are **mutually exclusive within one install**: a managed
install records exactly one flavor, and update/rollback follow the
recorded flavor rather than switching it.

## 3. Acceptance contract

A candidate qualifies for release only when all of the following hold.
Failure, non-execution and "not applicable" are three distinct
outcomes; only the first blocks.

### 3.1 Product-path usability (per OS × backend)

- The app reaches an operable state within the existing **spawn →
  operable 5 s** contract, measured on the real packaged artifact, not
  on a debug build. "Operable" is the product's own signal: `observe()`
  answers with a route **and** the health path responds — the same
  `OPERABLE_PROBE` the `#640` harness uses.
  - Measured at `e48190dc`, spawn-anchored, the same method on every
    leg:

    | Path | Host | spawn → operable | 5 s contract |
    | --- | --- | --- | --- |
    | Electron (packaged) | Windows 11 | **not measured** | **undetermined** |
    | Electron (packaged) | macOS arm64 | 17,334 ms | FAIL |
    | GPUI native | macOS arm64 | 1,863 ms | PASS |
    | CPUI native | macOS arm64 | 185 ms | PASS |

    The macOS Electron miss is reproducible: it still fails at loadavg
    20, and the phase breakdown shows the time is spent before the
    product's own code can answer (Chromium process spawn).

    **Windows 11 is unmeasured, not passing.** One run measured
    986 ms with herdr reachable, but the same probe does not reproduce:
    the packaged app stops binding its CDP port (the GPU process crashes
    with exit code 34 on every run, and the app binds no TCP port at
    all). Until the reproduction condition is found, Windows startup is
    recorded as **not measured** — neither a pass nor a fail — and the
    Windows corpus legs are likewise unmeasured. See issues #1083 and
    #1090.
  - A backend that cannot meet the contract on the candidate's OS is
    **not published as the recommended path on that OS**. The measured
    matrix is consistent with the §2 matrix: macOS native is the
    default and Electron is an explicit opt-in that carries the macOS
    startup limitation; Windows 11 Electron meets the contract.
  - **Windows 11 is unmeasured across the board.** Two independent
    blockers were found and neither is resolved:
    (a) the corpus fixture sent a POSIX `sh -c` command, so on Windows
    the pane (PowerShell) never produced scrollback — now
    platform-aware, and the Windows seed succeeds with 365 rows of
    scrollback per workspace, verified on the real device (issue
    #1089); and (b) the packaged app stops binding its CDP port —
    the GPU process crashes with exit code 34 on every run and the app
    binds no TCP port at all, so no leg can be driven and the one
    startup measurement that succeeded does not reproduce (issue
    #1090). The workspace-switch, terminal-scroll and workflow corpus
    legs are therefore **not measured**. Windows IME and clipboard are
    likewise unmeasured. These are recorded as unverified, not as
    passes.

  - **Amendment (2026-12-08, `1081-release` @ `f91b5cad`):** the
    unmeasured/FAIL cells above are superseded by clean re-measurement.
    Both earlier anomalies were environmental, not product defects:
    (a) the Windows "CDP won't bind" / ~6 s boot was a zombie packaged
    instance holding the `hoxay-dev` profile storage lock — first
    `localStorage` access stalled ~5 s (#1083, #1099); (b) the macOS
    17,334 ms figure was recorded at loadavg ~50. Clean results:
    Windows 11 installed NSIS build, isolated session → operable
    **1,077–2,001 ms** (bootprobe, spawn-anchored); macOS arm64
    packaged `run.ts gui` leg → **PASS**, operable **3,818 ms**,
    switch 314/490 ms, scroll 50 ms, input 101 ms at loadavg ~13.5
    (`docs/design/evidence/tui-parity/652faf12/`). Windows corpus legs
    (`seed`, `gui`, `seed-workflow`, `workflow --side gui`) PASS on
    device-windows (#1089,
    `docs/design/evidence/rc-1081/windows-corpus-1089/`). Still
    unverified: Windows IME/clipboard, `tui`/`workflow --side tui`
    and `--side native` on Windows (POSIX-only harness paths),
    `agents.blocked.prompt` nondeterminism on Windows.
- Terminal input, IME, paste, scroll and selection work in a real
  editor session (Neovim) in a real agent session — the `#640` corpus.
- workspace / tab / pane create, switch, move, split, zoom and close
  work; the workspace switch reflects within the existing responsiveness
  bound.
- agent status, intervention and prompt answer work; prompt answers go
  through the prompt-answer API, never guessed digit keys.
- in-scope plugins are readable and mutable on the paths the candidate
  claims; a generic argv panel is **not** a substitute for a dedicated
  surface, and a surface the candidate does not claim is declared as an
  Electron-only path.
- Connect, reconnect and settings persistence survive an app restart;
  a reconnect must not lose settings, drafts or running herdr sessions.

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
- The CPUI candidate is reachable by explicit selection only. A CPUI
  launch must not be counted as a GPUI/Electron success.

### 3.3 Evidence contract

- Screenshots are of the real product, taken from an isolated herdr
  session — never the maintainer's live session.
- A screenshot alone is not a visual pass: an independent reviewer reads
  the actual image and records defects in structure, icons, density,
  typography, placement and operability versus the canonical reference —
  the Pen frames for CPUI visual acceptance (ADR-0043,
  `docs/design/cpui/pen-canonical.md`), the Electron/T3 reference for
  the web leg and for states Pen does not define.
- Measurements are recorded with the measured SHA, the method and the
  raw artifact path.
- Every cell in §2 that is not shipped or not verified is named
  explicitly in the release notes and the README.

### 3.4 Layer-gate contract

- Only CPUI results that passed the applicable `#908` layer gate are
  included. Un-established functionality is **not** substituted by
  approximate UI, and a placeholder UI is not a completed surface.
- The CPUI scope gate (`scripts/check-cpui-scope.ts`) runs against the
  trusted base on every CPUI-affecting PR. It is never bypassed, and
  the candidate is not frozen with a failing gate.
- Measured at `e48190dc`: **no layer is `accepted`** (L0/L1a/L1c/L1d
  `partial`, L1b `reacceptance-required`, L2–L5 `frozen`). Of the daily
  -use contracts, 14 of 16 plugin surface kinds render a literal
  placeholder, the settings route is a placeholder, the settings model is
  read-only at runtime, the agent organize section is not wired, and IME
  is unverified on a real OS input method (issue #1084). Therefore the
  CPUI candidate's public scope must be **reduced to the contracts that
  are actually established**, and every reduced item must be declared
  as not-supported — never approximated with substitute UI.

## 4. Explicit non-goals for this program

- Switching the default backend to CPUI.
- Removing the GPUI or Electron path.
- Completing the full CPUI parity work — the program converges a
  *practical* candidate, not a finished port.
- Guard, CI or scope-gate relaxation. A ticket whose only way forward is
  a relaxed gate is blocked, not waived.
- Merging `release-* → main`, tagging or publishing without explicit
  maintainer authorization for that specific candidate.

## 5. Stage ledger

| Stage | Deliverable | Where the evidence lives |
| --- | --- | --- |
| R0 | This spec + train rules + matrix + acceptance contract | this file, issue #1081 |
| R1 | Shipping-path blocker triage with measurements | issue #1081, `docs/design/evidence/` |
| R2 | CPUI accepted-vs-missing classification against the daily-use contracts | issue #1081, `docs/migration/cpui-layer-state.json` |
| R3 | Distribution convergence (install/update/rollback/flavor) | issue #1081, pc-setup #394 |
| R4 | README / release notes / screenshots + independent visual review | `README.md`, release notes, `docs/design/evidence/` |
| R5 | Frozen candidate + full real-machine verification | frozen SHA, `docs/design/evidence/` |
| R6 | Release PR ready for review | `release-* → main` PR |
