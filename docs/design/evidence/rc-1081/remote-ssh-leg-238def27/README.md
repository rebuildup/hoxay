# Remote / SSH machine leg @ 238def27 (macOS Electron → Windows 11)

First remote-machine verification: the packaged Electron app
(`release/mac-arm64/hoxay.app`, commit `8caf48dc` product code —
identical through `238def27`) connected over SSH to the maintainer's
registered `device-windows` herdr endpoint and rendered its live
workspaces.

## Setup

- Local endpoint isolated: `HERDR_SOCKET` → throwaway session
  `ht3remote` (the maintainer's live session was never a target).
- Machine registry **not** isolated: `~/.local/state/herdr/client/
  endpoints.json` — the real registry — so the app saw the saved SSH
  machines (`Windows`/`device-windows`, `Ubuntu (WSL)`, `Hoody dev node`,
  `Lab Windows`).
- `herdr machine status` confirmed `device-windows` reachable before
  the run.

## Evidence

- Sidebar rendered machine folders for all saved machines; the `Windows`
  folder's context menu offered **Disconnect** — i.e. the machine was
  already connected (probe/connect path engaged without manual RPC).
- DOM after expanding: remote workspace rows from device-windows —
  `test-otu-2026-3q · 1 · Windows`, `final-exam-2026-3q 初期構築` —
  plus Ubuntu (WSL) rows (`skill-graph-606-verification · …`).
- Bridge metrics (`window.herdrT3.metrics()`):
  `client.frame{type=machine_connect}` ×1, `machine_select` ×3,
  `session.snapshot` RPC ok ×19, `bridge.snapshot.push` ×6,
  `bridge.terminal.attach` ×1.
- `herdrT3.health()`: local herdr reachable (isolated `ht3remote`
  socket, v0.9.5, protocol 22), memory level ok.
- Screenshot: `screenshot.webp` (optimized; raw PNG kept
  local per repo policy).

## Notes

- Remote connect is on-demand by design (issue #585): `machine_connect`
  fired once via the sidebar context menu / selection path; the remote
  session then delivered summary+full snapshots like a local machine.
- `Lab Windows` (`device-lab-win`) is unreachable (ssh timeout) — the
  app correctly shows it offline; not a defect.
- This exercises the Electron host's SSH transport
  (`server/machine/ssh.ts` → `ssh` CLI → remote `herdr`); the GPUI
  native host shares `herdr-bridge`'s machine registry/connect path but
  was not separately leg-verified for remote machines in this run.
