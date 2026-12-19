# 600 s packaged Electron GUI soak @ 46a54db1 (Windows 11)

Windows counterpart of `../soak-gui-d7850d48/` (macOS). Fills the last
soak-coverage gap: the packaged Electron app on Windows 11 sustained
10 minutes of alternating workspace switches with zero failed probes.

## Method

- Worktree `C:\Users\rebui\work\hoxay-1081w` at `46a54db1`,
  `release/win-unpacked/hoxay.exe` (electron-builder NSIS payload,
  unpacked layout).
- Isolated herdr session `ht3wsoak`, isolated `XDG_STATE_HOME`,
  `HERDR_T3_PROFILE=dev`, `--remote-debugging-port=9340`.
- `run.ts soak-gui --duration-ms 600000 --interval-ms 5000` with the
  seeded fixture (`run.ts seed --fixture-out`).

## Result: PASS

- `stability.gui-soak`: **119/119 probes, 0 failures** over 600 s.
- Renderer `JSHeapUsedSize`: flat at **12 MB** (first = last = max).
- Teardown reaped all `hoxay`/electron processes for the worktree
  (verified by process sweep in the run script).

## Notes

- `46a54db1` and `d7850d48` differ only in committed evidence/docs —
  product code is identical, so this covers the same build as the
  macOS soak.
- The earlier Windows "CDP won't bind / GPU exit 34" report (#1090)
  did not reproduce: CDP bound on the first attempt and stayed up for
  the full 10 minutes.
- Remaining soak gap: the TUI leg (`soak-tui`) was not run.
