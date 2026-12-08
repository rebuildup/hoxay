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
| Electron (packaged) | Windows 11 | **not measured** | **undetermined** |
| Electron (packaged) | macOS arm64 | 17,334 ms | FAIL |
| GPUI native | macOS arm64 | **1,863 ms** | **PASS** |
| CPUI native | macOS arm64 | **185 ms** | **PASS** |

The macOS Electron miss is reproducible — it still fails at loadavg 20,
and the phase breakdown shows the time is spent before the product's own
code can answer (Chromium process spawn). The native shell meets the
contract with a wide margin.

**Windows 11 is unmeasured, not passing.** One run measured 986 ms with
herdr reachable, but the same probe does not reproduce: the packaged app
stops binding its CDP port (the GPU process crashes with exit code 34 on
every run), so no measurement can be driven. Until that is resolved,
Windows startup is recorded as **not measured**, and its workspace-switch,
terminal-scroll and workflow corpus legs are likewise unmeasured.

macOS therefore keeps the native shell as its default — the path that
meets the contract there. Windows 11 keeps Electron as its only shipped
path, and its startup and corpus verification are **open items** rather
than established ones.

## Known limitations — stated, not smoothed over

- **On macOS, the Electron path does not meet the 5 s startup
  contract** (17.3 s measured; issue #1083). It is therefore an
  explicit opt-in on macOS, not the default.
- **Windows 11 startup and corpus behaviour are unmeasured.** The
  packaged app stops binding its CDP port (GPU process crash, exit code
  34), so the corpus legs cannot be driven there (issues #1089,
  #1090). This is an open verification item for the release, not a
  measured pass.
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
- **Windows was not measured.** The workspace-switch, terminal-scroll
  and workflow corpus legs could not be run on Windows: the corpus
  fixture sent a POSIX `sh -c` command that the Windows pane (PowerShell)
  cannot run (fixed — issue #1089), and the packaged app then stopped
  binding its CDP port because its GPU process crashes (issue #1090).
  Windows IME and clipboard are likewise unmeasured.
- **No 600 s soak, no remote/SSH leg, no managed install → update →
  rollback leg, and no real-OS IME verification were run for this
  candidate.** The full list is in
  `docs/design/evidence/rc-1081/manifest.json` → `not_verified`.

## User-visible changes since v0.9.0

### Agent and session surfaces

- **Agent details** is a docked right-panel surface, replacing the
  PaneDetails dialog on local entry points (#922).
- **Sessions** is a new plugin-backed right-panel tab with close and
  fork mutations, wired into the app on startup (#981, #990).

### Plugins

- Plugin CLIs are executed as `<plugin_root>/bin/<name> <command>`
  instead of `bun run src/cli.ts <command>` (#1061) — the published
  plugin layout is a native binary since ADR-0035/0037.
- **This release also restores the legacy `src/cli.ts` fallback** for
  installs that still carry the TypeScript layout (#1082). Without it,
  every capability probe fails and all plugin surfaces report
  unavailable for those installs.
- Plugin contract reads are TTL-cached and single-flighted (#424);
  contract documents declare their own read/mutation split.

### Terminal

- OSC 52 clipboard writes reach the platform clipboard (#938).
- The bell dot drains 900 ms after a BEL, matching the Electron
  terminal (#938).
- Mouse-button edges and raw modifiers are honoured for terminal SGR
  sequences (#908).
- Terminal diagnostics are included in forensics stall dumps (#1047).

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
