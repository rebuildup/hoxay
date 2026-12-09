# Release notes — next train after v0.9.0 (draft, program #1081)

- Status: **draft** — the version number, the frozen SHA and the
  release PR are fixed at R5/R6. Nothing here is a publication.
- Scope: the post-v0.9.0 delta on `release-0-9-0`, measured at
  `e48190dc`.
- The acceptance contract this release is measured against is
  `docs/release-spec.md`.

## What this release is

A **practical** release that keeps both shipped paths working — the
native (GPUI) shell on macOS and Electron on Windows 11 — and adds CPUI
as an **explicitly opt-in candidate**, not as a replacement.

The measured startup matrix decided the shape of this release. It is
recorded in `docs/design/evidence/rc-1081/`:

| Path | Host | spawn → operable | 5 s contract |
| --- | --- | --- | --- |
| Electron (packaged) | Windows 11 | **1,077–2,001 ms** | **PASS** |
| Electron (packaged) | macOS arm64 | **3,818 ms** | **PASS** |
| GPUI native | macOS arm64 | **1,863 ms** | **PASS** |
| CPUI native | macOS arm64 | **185 ms** | **PASS** |

An earlier draft recorded the Windows leg as unmeasured and the macOS
Electron leg as a 17,334 ms failure. Both were environmental, not
product defects: the Windows figure was contaminated by a zombie app
instance holding the profile storage lock (~5 s stall on first
`localStorage` access — issue #1099), and the macOS figure was
recorded at loadavg ~50. Clean re-measurement on `1081-release`
(issues #1083, #1090; evidence `docs/design/evidence/tui-parity/652faf12/`
and `docs/design/evidence/rc-1081/windows-corpus-1089/`) passes the
contract on both shipping OSes. The Windows corpus legs
(`seed`/`gui`/`seed-workflow`/`workflow --side gui`) also pass on real
Windows 11 hardware.

## Known limitations — stated, not smoothed over

- **On macOS, the Electron path is an explicit opt-in** (the native
  GPUI shell stays the default). It meets the 5 s startup contract in
  clean measurement (3.8 s packaged; issue #1083), but shows larger
  variance under extreme host load.
- **Windows corpus coverage is partial.** `seed`, `gui`,
  `seed-workflow` and `workflow --side gui` pass on Windows 11
  (#1089), but `tui`/`workflow --side tui` and `--side native` are
  POSIX-only harness paths and were not run; Windows IME is likewise
  unmeasured (clipboard is covered separately — confirmed undelivered,
  see Terminal below). `agents.blocked.prompt` is
  nondeterministic on Windows (real-agent timing).
- **CPUI is a candidate, not a supported path.** No layer of the CPUI
  layer gate is `accepted`; 14 of 16 plugin surface kinds, the settings
  route, the settings model, and the agent organize section are
  placeholders or unwired in the product (issue #1084). It is published
  only as an explicit opt-in for evaluation.
- **Plugin surfaces were non-functional between v0.9.0 and this
  release** (issue #1082). The #1061 fix removed the legacy
  `src/cli.ts` fallback, so installs predating the native-binary plugin
  layout lost every plugin surface. The fallback is restored here.
- **macOS Intel is unverified.**
- **Windows coverage is partial.** The corpus fixture's POSIX-only
  commands were made platform-aware and the Windows legs now pass
  (#1089); the earlier CDP-bind failure did not reproduce (#1090).
  Windows IME remains unmeasured (clipboard confirmed undelivered —
  see Terminal below), and the `tui`/`native`
  corpus legs are POSIX-only.
- **Soak coverage is complete for the shipped surfaces.** 600 s soaks
  passed on macOS for the packaged Electron app (76/76 —
  `docs/design/evidence/rc-1081/soak-gui-d7850d48/`), the native GPUI
  path (`06_native_soak_report.json`), and the herdr TUI baseline
  (117/117 — `soak-tui-449e6034/`), and on Windows 11 for the packaged
  Electron app (119/119 — `soak-gui-win-46a54db1/`). Remote/SSH legs
  passed on macOS for both hosts: Electron (`remote-ssh-leg-238def27/`)
  and the native GPUI bridge path (`remote-ssh-leg-native/`).
  No managed install → update → rollback leg, and no real-OS IME
  verification were run for this candidate. The full list is in
  `docs/design/evidence/rc-1081/manifest.json` → `not_verified`.

## User-visible changes since v0.9.0

### Agent and session surfaces

- **Agent details** is a docked right-panel surface, replacing the
  PaneDetails dialog on local entry points (#922).
- **Sessions** is a new plugin-backed right-panel tab with close and
  fork mutations, wired into the app on startup (#981, #990).
- A second hoxay instance against the same herdr session now refuses
  to start with a clear message instead of silently fighting the first
  one for the operator role. The guard is keyed by the session and
  shared across the Electron and native backends and across install
  profiles (#1085).

### Plugins

- Plugin CLIs are executed as `<plugin_root>/bin/<name> <command>`
  instead of `bun run src/cli.ts <command>` (#1061) — the published
  plugin layout is a native binary since ADR-0035/0037.
- **This release also restores the legacy `src/cli.ts` fallback** for
  installs that still carry the TypeScript layout (#1082). Without it,
  every capability probe fails and all plugin surfaces report
  unavailable for those installs. The Electron host carries the
  fallback; the native (GPUI) host's equivalent fix is in review
  (PR #1100, pending scope approval).
- Plugin contract reads are TTL-cached and single-flighted (#424);
  contract documents declare their own read/mutation split.

### Terminal

- OSC 52 clipboard writes and BEL bells are **not delivered end-to-end**
  in this release: herdr consumes them in its own emulator and forwards
  them only to foreground ClientShell clients, which the hoxay terminal
  attach path never becomes (hoxay#1101, herdrdev/herdr#6381). The
  client-side handlers landed in #938 and activate once herdr routes the
  events to attach clients.
- Mouse-button edges and raw modifiers are honoured for terminal SGR
  sequences (#908).
- Terminal diagnostics are included in forensics stall dumps (#1047).

### Reliability

- Pane focus chords (⌘/Ctrl+Alt + Arrow), splits, zoom, swap and the
  command-menu pane actions now resolve their target against herdr's
  live focus instead of the last-rendered snapshot, so rapid successive
  actions can no longer aim from a stale pane (#1081).
- "Rename tab" from the pane-actions menu no longer cancels itself
  before the inline field appears (#1081).

### Windows

- The hidden caption and app-drawn window controls are in place, with
  theme-following caption colors (#1014).
- The Windows named-pipe transport uses overlapped I/O (#1047).
- The native Windows bundle ships its runtime DLLs (#1014).

### Packaging and install

- The README now states the real per-OS backend matrix and the flavor
  switching model, instead of describing Electron as the only
  distribution form (this release).
- The install flavor is recorded and update/rollback follow it, so an
  update never silently switches backends.

## Install

```bash
# macOS — the native (GPUI) shell is the default
rebuildup/pc-setup/components/hoxay/install.sh

# macOS — explicit Electron fallback
rebuildup/pc-setup/components/hoxay/install.sh --flavor electron
```

```powershell
# Windows 11
rebuildup/pc-setup\components\hoxay\install.ps1
```

## Verification

`docs/design/evidence/rc-1081/` — the captures, the machine-readable
manifest, and the explicit list of what was **not** verified.
