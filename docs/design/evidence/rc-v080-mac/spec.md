# RC evidence: hoxay v0.8.0 candidate (macOS)

Candidate: `release-0-8-0` @ `4db5ece` (`4db5ece86eef4132223755c4c09869de6593ee94`),
product version `0.8.0`.

Scope: issue #665 (W6 of the #659 brand-migration program) — the v0.8.0 RC
acceptance leg on macOS, plus the aggregated #640 re-measurement at the
same SHA.

## 1. Candidate identity

- commit `4db5ece` — `release-0-8-0` HEAD at freeze time
- `package.json` version `0.8.0`
- packaged artifact `release/mac-arm64/hoxay.app` (electron-builder,
  `productName: hoxay`, `appId: com.github.rebuildup.herdr-t3`)
- host: macOS darwin arm64, herdr 0.9.5, loadavg 30–43 during the runs
  (another build session was running on the same host — absolute timings
  are environment dependent, the verdicts are not)

## 2. Product surface

| Surface | Expected | Measured | Verdict |
| --- | --- | --- | --- |
| `CFBundleName` | `hoxay` | `hoxay` | PASS |
| `CFBundleIdentifier` | `com.github.rebuildup.herdr-t3` (upgrade identity, ADR-0038 §3) | `com.github.rebuildup.herdr-t3` | PASS |
| `CFBundleShortVersionString` | `0.8.0` | `0.8.0` | PASS |
| icon provenance | sha256 == `docs/brand/icon-manifest.json` → `build/icon.icns` | equal | PASS |
| stable identifiers (`bun scripts/check2/stable-ids.ts`) | 9/9 preserved | 9/9 | PASS |
| migration readiness gate (`bun scripts/readiness/check-migration.ts`) | `READY-PENDING-RC` | `READY-PENDING-RC` (`os-real-device` deferred to this leg) | PASS |

## 3. User data continuity

All legs ran the **packaged** app (`hoxay.app`) against an isolated herdr
session (`ht3rc080`) with `HERDR_T3_PROFILE=dev`, so the maintainer's real
profile was never touched.

### 3.1 Fresh install (no prior profile)

- the app created the profile directory from scratch and reached a live
  herdr snapshot (`bridge-status.json` `ok: true`)

### 3.2 Upgrade from a pre-rename (v0.7.0) profile

- every entry of the legacy profile (`herdr-t3-dev`, 6 699 files) was
  copied forward into `hoxay-dev`
- the app logged `userData.migrated` (diag log `<userData>/logs/herdr-t3.log`)
- the legacy directory was **retained and untouched** (6 699 files before
  and after) — the rollback path
- a second launch did **not** copy again (one-shot; the profile file count
  was unchanged)

### 3.3 Defect this leg found — fixed before the freeze (#681 / PR #682)

The first RC run failed the upgrade leg: `adoptLegacyProfileDir` skipped
the copy because it treated an existing target directory as "already
migrated". Electron creates the `userData` directory **before the app
becomes ready**, so the target always existed and the copy-forward never
ran — a v0.7.0 user's settings would have silently reset on upgrade.

Fix (PR #682): copy the legacy profile *into* the existing target
(`cpSync` merges the source contents into an existing destination), record
a `.hoxay-profile-migration` marker so the copy stays one-shot, and never
overwrite a target that already holds user state. The unit test now
reproduces the Electron behaviour instead of assuming an absent target.

## 4. herdr continuity

- the client attached to an existing herdr session, kept the session's
  panes across a client restart (1 pane alive after the restart) and
  reported a fresh successful snapshot through `bridge-status.json`

## 5. #640 re-measurement at the candidate SHA

Evidence: `docs/design/evidence/tui-parity/4db5ece8/` (`report.json`,
`findings.json`). Shared baseline updated: `quality/terminal-parity/baseline.json`.

### 5.1 Phases

| phase | verdict | measurement |
| --- | --- | --- |
| capability | PASS | 102 herdr methods vs 39 implemented, all classified |
| efficiency | PASS | static action-count comparison |
| floor | PASS | shared herdr cost: `session.snapshot` p50 290 ms, `workspace.focus` p50 208 ms |
| tui | PASS | herdr TUI leg: first frame 213 ms, workspace switch 572 ms, input 705 ms, scroll 666 ms |
| gui | **FAIL** | `startup.operable`: spawn→operable exceeded the 5 s contract (sidebar ready 16 720 ms at loadavg ~30) — the documented Electron/Chromium spawn floor (`docs/design/part01/migration-policy.md` §8, #609). Every interaction sample that ran after the app was up was inside its deadline: workspace switch 49 ms (TUI leg: 572 ms), scroll 391 ms, input 421 ms |
| pane-ops | **FAIL** | the GUI leg of the canonical pane-op sequence did not complete (the TUI leg did) — same shape as the previous RC run |
| workflow (gui) | **FAIL** | 5/6 tasks (see 5.2) |
| workflow (tui) | **FAIL** | 5/6 tasks (see 5.2) |

### 5.2 The development-workflow corpus (6 tasks, both clients)

| task (dimension) | herdr TUI | hoxay (packaged) | note |
| --- | --- | --- | --- |
| `terminal.editor.roundtrip` (terminal compatibility) | PASS (20.2 s) | PASS (30.1 s) | real Neovim, the file content on disk is the verdict |
| `terminal.scrollback.read` (information visibility) | PASS (13.8 s) | **FAIL** (30.0 s, deadline) | the wheel does not move `offset_from_bottom` — the known #638 deficit |
| `agents.visibility` (agent management) | PASS (3.9 s) | PASS (3.7 s) | agent names/states agree with the server |
| `agents.blocked.prompt` (agent management) | **FAIL** (7.8 s) | PASS (8.0 s) | the TUI leg's answer did not reach the blocked agent — the open F-009 item (cause not isolated; it passed at 7e614847) |
| `workspace.switch.continuity` (work continuity) | PASS (12.5 s) | PASS (12.0 s) | processes/agents survive the switch |
| `client.restart.continuity` (work continuity) | PASS (4.9 s) | PASS (12.9 s) | the session survives the client restart |

**hoxay 5/6, herdr TUI 5/6** — the single functional deficit of hoxay is
the scrollback read (#638). The TUI-side failure is on the *baseline*
client and is not a hoxay deficit; it is recorded as the open F-009 item.

### 5.3 Baseline

`quality/terminal-parity/baseline.json` now carries the RC measurement
(`gitSha: 4db5ece`): five tasks pass on both clients,
`terminal.scrollback.read` fails on the GUI client, and
`agents.blocked.prompt` fails on the TUI client (with the note
"the answer never reached the blocked agent"). This is the shared
cross-client standard the GPUI client is measured against.

## 6. Open items carried out of this release

- **5 s spawn→operable contract under load** (#609): unchanged. The
  residual is the Electron/Chromium spawn floor; the GPUI migration
  baseline in `docs/design/part01/migration-policy.md` §8 is the acceptance
  criterion, not more Electron tuning.
- **scrollback 遡り** (#638): the one functional deficit against the TUI.
- **pane-ops GUI leg**: the GUI leg of the canonical pane-op sequence does
  not complete. Recorded with this run's evidence; still open.
- **F-009 (TUI-side blocked agent)**: reproduced at the RC SHA after
  passing at 7e614847. The cause (client behaviour vs harness operation)
  is still not isolated.
- **#499 memory incident**: root cause still unidentified; the defensive
  layers ship in this release.

## 6.1 The macOS install path through the pc-setup component

The same component (`rebuildup/pc-setup` `components/hoxay`) was exercised on
the macOS host that had the **pre-rename v0.7.0 install** (state dir
`~/.local/share/herdr-t3`, staged `~/Applications/herdr-t3.app`):

| step | result |
| --- | --- |
| `update.sh 4db5ece` (clone → build → stage) | PASS — the state dir was renamed to `hoxay`, `hoxay.app` was staged, the pre-rename `herdr-t3.app` stayed on disk |
| `verify.sh` | PASS — bundle id, version, the coexisting artifact and the Launch Services resolution all check out |
| `launch.sh` | PASS |
| `verify.sh --live` | PASS — the running app reports a fresh herdr snapshot |
| `rollback.sh` | **correctly refused** — this host never kept a v0.7.0 release checkout, so there is nothing to re-stage (the Windows host had one and the rollback worked there) |

## 7. Windows leg (real Windows 11 host)

Executed on a real Windows 11 host with the `rebuildup/pc-setup` component
(`components/hoxay`), against the same candidate SHA. The host had the
**pre-rename v0.7.0 install** (state dir `%LOCALAPPDATA%\herdr-t3`,
Start Menu entry `herdr-t3.lnk`), so the leg is a genuine upgrade run.

| step | result |
| --- | --- |
| `update.ps1 -Ref 4db5ece` (clone → build → install) | PASS — `hoxay.exe` staged, legacy `herdr-t3.lnk` removed, state dir renamed `herdr-t3` → `hoxay` |
| `verify.ps1` | PASS — bundle id, version and the Start Menu entry resolve to `hoxay.exe` |
| `launch.ps1` | PASS |
| `verify.ps1 -Live` | PASS — app running, herdr endpoint present (`%APPDATA%\herdr\herdr.sock`) |
| `rollback.ps1` | PASS — the pre-rename release (`herdr-t3.exe`) is re-staged from its own build, no rebuild |
| `verify.ps1` / `launch.ps1` after rollback | PASS |
| `update.ps1 -Ref 4db5ece` over the running app | PASS after the fix below |

### Delivery-path defects this leg found (fixed in pc-setup before the release)

The Windows leg exposed three defects in the distribution path — not in the
product. All three were fixed and the leg re-run green:

| defect | symptom | fix |
| --- | --- | --- |
| mise stderr under PowerShell 5.1 | `mise install --locked` killed the install on the first call (Windows PowerShell turns native stderr into a terminating error) | pc-setup #257 / PR #264 — the native build steps run with the preference relaxed and stderr folded into stdout |
| stale `current_app` after the state-dir rename | the pointer kept addressing the pre-rename directory | pc-setup #263 / PR #264 — the pointer is rewritten after the move |
| a running app locks the Windows build | `update.ps1` over a running install failed in electron-builder (the app runs from the release dir) | pc-setup #265 / PR #266 — the managed app is stopped before the build |
| the Launch Services lookup right after an install | `verify.sh` failed right after the macOS update and passed two minutes later — both artifacts carry the same bundle id, so the resolution settles late | pc-setup #267 / PR #268 — the verdict window is 60 s instead of 15 s |

## 8. Visual review of the candidate

Screenshots of the packaged candidate (macOS, 2880x1800 @2x) are in
`shots/`; the raw PNGs stay local per the evidence policy.

| shot | what it shows |
| --- | --- |
| `01-overview` | the shell: `hoxay` wordmark, sidebar rows with `1t · 1p Local` metadata, an attention badge on a workspace, the Attention (2) / Idle (1) agent shelves with the blocked agents listed |
| `02-command-palette` | the palette overlay with the action list (New workspace, Toggle sidebar ⌘B, Open settings, Go to workspace…, Source Control, Projects, Project Scripts, Checkpoints, Worktrees) and the ↑↓/Enter/Esc hints |
| `03-workspace-context-menu` | the workspace row context menu (Focus, Rename…, New workspace here, Copy workspace ID, Close in the destructive style) |
| `04-terminal` | the pane area of the same session |
| `05-narrow` | the 480 px layout: the top bar keeps the sidebar toggle, breadcrumb, tab chip and pane controls |
| `06-terminal-focused` | the pane focused and a marker typed into it — the terminal renders the prompt (`mac:~ rebui$ hoxay-rc-render-check`) and the cursor; the terminal surface is transparent and the desktop wallpaper shows through, which is the intended backdrop |

Review verdict: the shell chrome, the palette and the context menu render
correctly and consistently with the T3 composition (spacing, hierarchy,
icon set, focus state, destructive-action styling). The `hoxay` wordmark
and the agent shelves are visible in the running app.

Caveats, stated rather than hidden:

- The stored v0.7.0 RC captures (`docs/design/evidence/rc-070-mac/`) are
  mostly blank frames, so there is no usable pixel baseline for a
  before/after comparison; the v0.7.0 narrow-sheet capture is the one
  usable one and shows the same sheet structure.
- The pane area shows no glyphs in `01`/`04` because the pane was not
  focused in that capture round. `06-terminal-focused` closes the
  question: with the pane focused, the terminal renders the prompt, the
  typed marker and the cursor.
