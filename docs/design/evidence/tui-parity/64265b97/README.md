# #1083 packaged Electron spawn→operable — Windows 11 measurement

Host: device-windows (Windows 11, 20 cores, loadavg ~0 idle).
SHA: 64265b97 (1081-release). App: `hoxay Setup 0.9.0.exe` NSIS
per-user install (`%LOCALAPPDATA%\Programs\hoxay\hoxay.exe`), launched
with isolated herdr session `ht3winrc` + seeded fixture + CDP 9444,
`HERDR_T3_APP_SPAWN_MS` anchored at process spawn (packaged.sh contract).

## Result: FAIL — operable at 12680ms vs 5000ms contract

- `startup.operable.actualMs = 12680`, `sidebar.readyMs = 12682`
- Post-startup ops all fast: workspace.switch 23–35ms,
  terminal.scroll 33ms, input-delivery 39ms
- Prior legs on same host (unpacked `electron .`): PASS with
  workspace.switch 85/33ms, scroll 92ms — operable was not measured
  there (APP_SPAWN_MS unset), but CDP bound in ~seconds.

## Spawn-floor separation (same host, same session shape)

Minimal Electron baseline (`electron.exe min-main.cjs`, blank
BrowserWindow, CDP 9555): **CDP endpoint ready at 849ms**.
=> OS/runtime spawn floor ≈ 0.85s; hoxay-specific startup cost
≈ 11.8s of the 12.68s. The 5s contract fails on product cost, not on
Electron/Windows spawn floor — consistent with #1083's suspicion that
the residual is hoxay startup work (bridge connect, wasm, snapshot,
sidebar render), not multi-process spawn.

Note: GPU process exit_code=34 appears in logs on Windows but CDP
binds and all legs run — #1090's "CDP won't bind" did not reproduce in
this configuration (unpacked and installed packaged app both bind).
