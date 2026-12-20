# Packaged Electron gui leg — macOS arm64 re-measurement (#1081 R5)

- SHA: `652faf12` (1081-release), app: `release/mac-arm64/hoxay.app`
  (electron-builder macOS build of the same tree).
- Method: `quality/terminal-parity/packaged.sh` — isolated herdr session
  `ht3rcmac2`, isolated `XDG_STATE_HOME`, spawn-anchored
  `HERDR_T3_APP_SPAWN_MS`, machine-global lease + watchdog.
- Host load during run: loadavg ~13.5 on 10 CPUs (shared dev machine).

## Result: PASS

- `startup.operable.actualMs = 3818` (contract 5000ms)
- `sidebar.readyMs = ~3913`
- workspace.switch 314/490ms, terminal.scroll 50ms,
  terminal.input-delivery 101ms

Context: spec.md's earlier packaged-Electron FAIL (17,334ms) was recorded
at `e48190dc` under loadavg ~50 on the same contract; the Windows
"~6s boot" turned out to be profile-lock contention from a zombie
instance (#1083/#1099). This run confirms the contract holds on macOS
under moderate load; Windows re-measurement: operable 1077–2001ms
(installed NSIS build, `ht3boot` session, bootprobe.ts).
