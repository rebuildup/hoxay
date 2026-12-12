# tui-parity evidence @ 95f37046 (HEAD)

- `gui/` — `run.ts gui` **PASS** on the packaged Electron app
  (`release/mac-arm64/hoxay.app`, includes the pane-ops RPC-targeting,
  rename-tab and session-lock fixes): `startup.operable` 4609 ms vs the
  5000 ms contract, workspace switches 413/497 ms, scroll 51 ms,
  input 68 ms. Host loadavg ~19–29. Complements the pane-ops PASS at
  `f65f3afd` (same product code; only docs commits since).
- `workflow-gui/` — `run.ts workflow --side gui` **PASS 6/6** on the
  packaged app at loadavg ~14–26, including `agents.blocked.prompt`
  (4922 ms).
