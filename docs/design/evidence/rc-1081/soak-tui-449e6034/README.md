# 600 s herdr TUI soak @ 838a0587 (macOS)

Final soak leg: the herdr TUI baseline driven through the pty harness
(`run.ts soak-tui`) for 10 minutes against isolated session
`ht3soaktui3`.

## Harness fix required first

The leg could not run at all before this commit: `tui/pty.py` shadowed
the stdlib `pty` module (`import pty` resolved to the script itself), so
the driver died with exit 4 / "module 'pty' has no attribute 'fork'" on
every launch. Renamed to `tui/pty_driver.py` and updated
`DRIVER_PATH` + doc references. This is why no TUI soak evidence
existed — the driver was broken, not merely unrun.

## Result: PASS

- `stability.tui-soak`: **117/117 probes, 0 failures** over 600 s at
  5 s intervals.
- With this leg, all four soak surfaces have 600 s PASS evidence:
  macOS Electron (`soak-gui-d7850d48`), macOS GPUI native
  (`06_native_soak_report.json`), Windows Electron
  (`soak-gui-win-46a54db1`), and herdr TUI (this directory).
