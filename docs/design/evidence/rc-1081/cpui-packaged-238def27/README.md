# Packaged CPUI candidate app leg @ 238def27 (macOS)

Launch verification of the CPUI candidate bundle
(`native-dist/hoxay-cpui.app`, rebuilt at HEAD via
`bun scripts/build/native.ts --ui cpui`, debug profile) against isolated
herdr session `ht3cpui2`.

## Startup (product's own `startup.*` marks)

| mark | ms |
| --- | --- |
| app_init | 0 |
| window_open | 2 |
| view_firstFrame | 829 |
| bridge.hostStart | 830 |
| bridge.hubStartDone | 831 |
| bridge.ready | **846** |

`bridge.ready` at 846 ms — the spawn→bridge-ready leg of the startup
contract, far under 5000 ms. CPUI remains an explicit opt-in candidate;
this verifies the packaged artifact launches and connects at HEAD.

## Notes

- First attempt against session `ht3cpui` showed no `bridge.ready`: the
  session's herdr server was alive but its socket file was missing
  (stale/corrupted session state, not a product defect). A clean session
  (`ht3cpui2`) reached `bridge.ready` in 846 ms.
- **Instance guard**: ui-cpui has no session-lock guard (known residual
  recorded on #1085; protected path awaiting the #908/#1071 scope
  lane). A second client can attach to the same session — declared, not
  verified as fixed.
- Debug-profile bundle; release-profile CPUI packaging is #1007 scope.
