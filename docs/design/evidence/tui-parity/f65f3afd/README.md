# tui-parity evidence @ f65f3afd

- `report.json` / `history.jsonl` — `run.ts pane-ops` **PASS**: TUI and GUI
  legs both 12/12 with zero layout-signature diffs at loadavg ~25–41.
  This is the leg that previously failed 5× under load; the failures were
  root-caused to stale-pane RPC targeting, a menu-initiated rename focus
  race, and a harness overlay-click swallow — fixed in `a04a9c16`,
  `9d007f96`, `f65f3afd`.
- `gui/` / `gui-r2/` — `run.ts gui` **FAIL (environmental)**: only
  `startup.operable` exceeded the 5000 ms contract (sidebar.readyMs
  18.9 s / 12.6 s) at loadavg ~33–41. Every response probe passed its
  deadline (switch 1.2–1.7 s, scroll 38 ms, input 833 ms). Clean PASS
  evidence for the same contract exists at `8caf48dc` (3676 ms,
  loadavg ~13); the startup budget is load-sensitive and this host has
  been saturated by parallel work all session.
