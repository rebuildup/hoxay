# Release notes — hoxay 0.10.0 (draft, program #1081)

- Status: **draft** — reconciled to the v0.10.0 CPUI Core workflow
  boundary (#1081, 2026-12-16; issue #1481). The frozen SHA, final
  support matrix and per-path verdicts are fixed at R5/R6. Nothing here
  is a publication.
- Scope: the post-v0.9.0 delta on `release-0-10-0` (cut at `657b505b`).
- The acceptance contract this release is measured against is
  `docs/release-spec.md`.

## What this release is

hoxay **0.10.0** ships one new functional unit: the **CPUI Core
workflow** — a native CPUI path that lets you run daily development and
agent management without the Ghostty/herdr TUI. From a normal hoxay
launch you connect to your current herdr session, operate
workspace/tab/pane, work in a real terminal (editors, agents), check
and answer agent prompts, and come back to the same work after a
disconnect or restart.

The release keeps every shipped path working: the native (GPUI) shell
stays the macOS default, Electron stays the Windows 11 path, and the
Electron/web fallback remains available. CPUI is an **explicitly
selectable** path — it never becomes the silent default, and a CPUI
launch is never counted as a GPUI/Electron success.

Full CPUI migration — every plugin surface, every Pen frame — is a
multi-release program (#1381) and is **not** part of this release.

## Shipped paths

| OS | Path | Role in 0.10.0 |
| --- | --- | --- |
| macOS arm64 | GPUI native | stable default (unchanged) |
| macOS arm64 | Electron | explicit opt-in / recovery path |
| macOS arm64 | **CPUI** | **explicit opt-in — the 0.10.0 feature unit** |
| Windows 11 | Electron | stable (unchanged) |
| Windows 11 | CPUI | included only with same-candidate evidence; otherwise deferred |
| macOS Intel | — | unverified (no device) |

## Measured baseline (pre-freeze, not candidate proof)

Spawn-anchored startup measurements recorded during R1 (`e48190dc`,
clean re-measurement under #1083/#1089/#1099):

| Path | Host | spawn → operable | 5 s contract |
| --- | --- | --- | --- |
| Electron (packaged) | Windows 11 | 1,077–2,001 ms | PASS |
| Electron (packaged) | macOS arm64 | 3,818 ms | PASS |
| GPUI native | macOS arm64 | 1,863 ms | PASS |
| CPUI native | macOS arm64 | 185 ms | PASS |

All shipped paths are re-measured on the frozen SHA; prior PASS does
not transfer.

## Known limitations — stated, not smoothed over

- **CPUI ships the Core workflow only.** Workspace/tab/pane operation,
  real terminal I/O (keys, IME, paste, selection, scroll, mouse),
  agent status and prompt answers, local/remote connect, reconnect and
  settings persistence are the contract. Dedicated plugin surfaces
  (Projects, Git/Worktrees, Conversations, Handoffs, Artifacts,
  Checkpoints, Usage, Automations, Controls, MCP, Secrets, TextGen)
  remain on their existing paths and are **not** part of the CPUI
  surface in this release.
- **CPUI is explicit opt-in.** Install it deliberately; the default
  macOS path is unchanged.
- **Windows CPUI is conditional.** It joins 0.10.0 only if the same
  candidate carries the core contracts plus managed
  install/update/rollback evidence on real Windows hardware; otherwise
  it is deferred and Windows stays on Electron.
- **OSC 52 clipboard writes and BEL bells are not delivered
  end-to-end** in this release: herdr consumes them in its own emulator
  and forwards them only to foreground ClientShell clients, which the
  hoxay terminal attach path never becomes (hoxay#1101,
  herdrdev/herdr#6381). The client-side handlers landed in #938 and
  activate once herdr routes the events to attach clients.
- **Plugin surfaces were non-functional between v0.9.0 and the
  intermediate train** (issue #1082). The #1061 fix removed the legacy
  `src/cli.ts` fallback; the fallback is restored on this train.
- **Windows corpus coverage is partial.** IME is unmeasured on real
  Windows; `tui`/`native` corpus legs are POSIX-only; clipboard delivery
  is covered by the OSC 52 limitation above.
- **macOS Intel is unverified.**
- Final per-path verdicts, the frozen SHA and the explicit not-verified
  list land at R5/R6 in `docs/design/evidence/`.

## User-visible changes since v0.9.0 (core-relevant)

### CPUI Core workflow (new opt-in path)

- Real CPUI window shell: sidebar, workspace header/tab strip,
  multi-pane canvas, docked panels and overlay menus (#1014/#1015).
- Terminal: cell-grid rendering, ordered keyboard/paste input (#938),
  selection/copy/paste, scrollback, mouse, attach/resize/mirror.
- Workspace/tab/pane create/select/move/split/zoom/close; agent status,
  intervention and prompt answers via the prompt-answer API.
- Local/remote connect, herdr auto-start, reconnect without losing
  settings, drafts or running sessions.

### Agent and session surfaces (existing paths)

- **Agent details** is a docked right-panel surface, replacing the
  PaneDetails dialog on local entry points (#922).
- **Sessions** is a plugin-backed right-panel tab with close and fork
  mutations (#981, #990).
- A second hoxay instance against the same herdr session refuses to
  start with a clear message instead of silently fighting for the
  operator role (#1085).

### Plugins

- Plugin CLIs execute as `<plugin_root>/bin/<name> <command>` (#1061),
  with the legacy `src/cli.ts` fallback restored for older installs
  (#1082).
- Plugin contract reads are TTL-cached and single-flighted (#424).

### Terminal (existing paths)

- Mouse-button edges and raw modifiers are honoured for terminal SGR
  sequences (#908).
- Terminal diagnostics are included in forensics stall dumps (#1047).

### Reliability

- Pane focus chords, splits, zoom, swap and command-menu pane actions
  resolve against herdr's live focus, not a stale snapshot (#1081).
- "Rename tab" from the pane-actions menu no longer cancels itself
  (#1081).

### Windows

- Hidden caption and app-drawn window controls with theme-following
  colors (#1014); overlapped-I/O named-pipe transport (#1047); native
  bundle ships its runtime DLLs (#1014).

## Install

```bash
# macOS — the native (GPUI) shell is the default
rebuildup/pc-setup/components/hoxay/install.sh

# macOS — explicit Electron fallback
rebuildup/pc-setup/components/hoxay/install.sh --flavor electron

# macOS — CPUI Core workflow candidate build (managed pc-setup
# flavor lands with #1007/#1202; the product name is hoxay)
bun scripts/build/native.ts --ui cpui   # → native-dist.noindex/hoxay-cpui.app
```

```powershell
# Windows 11
rebuildup/pc-setup\components\hoxay\install.ps1
```

## Verification

`docs/design/evidence/` — the frozen-SHA captures, the machine-readable
manifest, and the explicit list of what was **not** verified. RC
verification (install/launch/update/rollback, spawn→operable,
operation response, soak, real OS IME, visual review, existing-path
regression) runs on the frozen candidate SHA per `docs/release-spec.md`.
