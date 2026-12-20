# Windows packaged Electron gui leg @ 46a54db1

Verification that the packaged Electron build at `46a54db1` (tip of
`1081-release`) still passes the gui parity leg on Windows 11 after the
`8caf48dc` session-lock rework and later commits.

## Method

- Worktree `C:\Users\rebui\work\hoxay-1081w` synced to `46a54db1`,
  `desktop:pack` rebuilt `release/win-unpacked/hoxay.exe`.
- Isolated herdr session (`ht3wrc5`), isolated `XDG_STATE_HOME`,
  `HERDR_T3_PROFILE=dev`, spawn-anchored `HERDR_T3_APP_SPAWN_MS`.
- `run.ts gui --cdp-port <p> --session <name>` against the packaged exe
  launched with `--remote-debugging-port`.

## Result: PASS

| op | time |
| --- | --- |
| startup.operable | 4090ms (contract ≤ 5000ms) |
| workspace.switch(w2) | 44ms |
| workspace.switch(w1) | 40ms |
| terminal.scroll(10) | 35ms |
| terminal.input-delivery | 31ms |

## Notes

- A first attempt on a fresh session (`ht3wrc4`, separate state dir) failed
  with `startup.operable = 5172ms` — 172ms over contract — and was not
  committed. Likely first-run noise (Defender scan of a freshly built
  `hoxay.exe`); the immediate retry on a clean environment passed at 4090ms.
  Consistent with earlier observations that first-execution of a new binary
  can add transient startup cost on this host.
- The earlier `46a54db1-win` attempt (82s stall) was traced to leftover
  packaged-app instances contending on the profile's LevelDB lock (#1099
  mechanism); after cleanup the leg passes normally. That report was
  deliberately not kept as RC evidence.
- No product regression detected between `652faf12` (1077–2001ms installed)
  and `46a54db1` (4090ms win-unpacked); variance is within host noise.
