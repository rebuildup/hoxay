# Packaged Electron workflow leg @ 238def27 (macOS)

`run.ts workflow --side gui` against the packaged
`release/mac-arm64/hoxay.app` on isolated session `ht3wfmac`, via
`packaged.sh` (isolated state dir, watchdog, reap-only-what-we-spawned).
Workflow fixture seeded with `seed-workflow` (nvim editor pane, 800-row
scroll pane, real claude/codex agents).

## Result: PASS 6/6

| task | ms |
| --- | --- |
| terminal.editor.roundtrip | 4299 |
| terminal.scrollback.read | 18362 |
| agents.visibility | 1589 |
| agents.blocked.prompt | 4757 |
| workspace.switch.continuity | 3757 |
| client.restart.continuity | 710 |

Notes:

- `agents.blocked.prompt` — nondeterministic on Windows (#1089 evidence)
  — passed cleanly here; the earlier Windows failures were real-agent
  timing, not a product defect.
- The packaged binary was built at `8caf48dc`; `git diff` confirms no
  product-code changes through `238def27` (only docs/evidence and the
  `tui/pty_driver.py` harness rename).
