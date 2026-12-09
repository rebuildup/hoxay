# Windows 11 corpus legs — issue #1089 evidence

First Windows 11 corpus-leg runs, on `device-windows` (Windows 11,
herdr 0.9.5, Electron via `electron.exe . --remote-debugging-port`).
Isolated herdr sessions only (`ht3win1089`, `ht3winwf*`); the packaged
Electron path was exercised through the same CDP surface `packaged.sh`
uses. The `tui` phase and `workflow --side tui` cannot run on Windows
(the pty driver is `tui/pty_driver.py`, POSIX-only); `workflow --side native`
was not run (no `herdr-parity-host` Windows build on the host).

| file | SHA | leg | result |
| --- | --- | --- | --- |
| `gui-report.json` | 45fb91cb | `run.ts gui` (workspace.switch, terminal.scroll, pane ops over CDP) | **PASS** |
| `workflow_gui_45fb91cb_run1.json` | 45fb91cb | `run.ts workflow --side gui` | 5/6 — `terminal.scrollback.read` FAIL (stale observe read; exposed the snapshot-merge gap fixed in 64265b97) |
| `workflow_gui_64265b97.json` | 64265b97 | `run.ts workflow --side gui` | 5/6 — `terminal.scrollback.read` **PASS** after the fix; `agents.blocked.prompt` FAIL (no agent awaiting an answer — real-agent timing, also failed/passed nondeterministically across runs) |

Seed legs: `run.ts seed` PASS (365 rows scrollback per pane, both
workspaces) and `run.ts seed-workflow` PASS ×3 (nvim editor pane,
800-row scroll pane, three real claude/codex agents registered) — all
through the new PowerShell command selection.

macOS regression: `run.ts seed` PASS unchanged (POSIX command strings
are byte-identical).
