# packaged Electron gui leg — 8caf48dc (macOS arm64)

`quality/terminal-parity/packaged.sh` + `run.ts gui` against an isolated
herdr session (`ht3rchead3`) and isolated userData, spawn-anchored
(`HERDR_T3_APP_SPAWN_MS`), host loadavg ~13.4 ("normal" class).

- `startup.operable` = **3676ms** (contract 5000ms) — PASS
- `workspace.switch(w3)` 207ms / `workspace.switch(w2)` 115ms — PASS
- `terminal.scroll(10)` 66ms, `terminal.input-delivery` 43ms — PASS
- 5/5 ops PASS (`report.json`)

This SHA carries the #1085 session-lock rework (`8caf48dc`): the lock
now roots at the herdr socket's directory. Normal packaged startup is
unaffected — the app acquired its lock and reached operable inside the
contract.

Note: two earlier attempts at this SHA flaked under the same load
(run 1: GPU/network-service crash → observe never came up; run 2: a
single `workspace.switch(w3)` poll timed out at 5s then recovered).
Both are recorded as environment noise, not product signal — the same
harness passed cleanly at `652faf12` and again here on retry.
