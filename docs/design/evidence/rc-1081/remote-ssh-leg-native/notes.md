# Remote / SSH machine leg — native (GPUI) bridge path @ faf8b8ac

Second remote-machine verification, covering the path the earlier
Electron leg (`../remote-ssh-leg-238def27/`) explicitly left open:
the **GPUI native host's** machine registry → SSH transport → remote
herdr → snapshot pipeline.

## What was exercised

`crates/herdr-bridge/tests/remote_live.rs` (new, env-gated — skipped
in CI) wires `SessionHub` with **exactly** the production dependencies
`herdr-ui/src/core/bridge_host.rs` injects:

- `machines::load_saved_machines` / `load_machine_metadata` (endpoints
  registry + ssh-metadata cache)
- `ssh::ssh_connect_factory` / `ssh_probe_fetcher` /
  `ssh_plugin_host_resolver` over `SshTransport::system()` (the real
  `ssh` CLI)
- local machine via `ensure_local_server` + socket connectors

It then issues the same `machine_connect` client frame the sidebar
sends and waits for the `ready` frame.

## Isolation

- Local herdr: dedicated throwaway session `ht3rmt`
  (`HERDR_BRIDGE_LIVE_SESSION` → `HERDR_SOCKET`); the maintainer's live
  session was never a target.
- Machine registry: the test copies the real
  `~/.local/state/herdr/client/` (endpoints.json + ssh-metadata) into a
  temp `XDG_STATE_HOME` — the real registry is required (that is the
  point of the leg) but nothing writes back to it.

## Result — PASS (2026-12-08, macOS arm64, herdr 0.9.5 both ends)

```
remote_live: machine=3f85952ba63e2beab71a5325cb3376d9 ready=1
  snapshot_frames=3 machines_frames=1 machine_status_frames=5
  workspaces=["(5)mace", "test-otu-2026-3q", "仮にそうだとして", "test-workspace"]
```

`machine_status` frames show every registry machine probed:

- `local` — online, herdr 0.9.5 protocol 22 (isolated `ht3rmt`)
- `Ubuntu (WSL)` (`device-wsl`) — online, os=linux
- `Hoody dev node` (`device-hoody`) — online, os=linux
- `Windows` (`device-windows`) — connecting → **online**, os=windows,
  protocol 22 — the `ready` frame above carries its live snapshot
  with 4 real workspaces.

Total wall time ~5.4 s; reproduced on a second run (`output.txt`,
5.29 s — identical frame counts and workspace list).

## Scope note

This verifies the native remote **data path** end-to-end (registry,
SSH transport, remote session, snapshot frames). GPUI sidebar
rendering of remote workspaces is covered by fixture-level view tests;
no pixel-level remote screenshot was captured for this leg.
