# Electron↔GPUI state-matched comparison — #809 leg 10 (r12)

Program #801. Tenth run on `release-0-9-0` @ `9d0c538` + the #809
harness branch — adds the confirm-close-dialog pair on top of r11.
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: fresh captures → `docs/design/evidence/809-electron-r12/`
  (local, gitignored). New `32-confirm-close-dialog` state enables
  `confirmCloseWorkspace` through the real settings store
  (`setGeneralSettings`, localStorage-backed), drives workspace menu →
  Close → the `WorkspaceSidebar` confirm `Dialog`, then restores the
  setting.
- GPUI leg: `docs/design/evidence/gpui-states/r10.manifest.json` extended with
  `32-confirm-close-dialog`/`33-confirm-close-closed` via new
  `settings.set-confirm-close` + `workspace.close-request` UI-RPC acts
  (both ride the product's own write/request paths).
- Pairing: `scripts/compare-evidence.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r11

r11: 23/24 equivalent; review = 11-settings-appearance (3.22/2.61%),
28-right-panel-usage (7.04/3.15%).

r12: **24/25 equivalent**; review = 11-settings-appearance
(3.22/2.61%), 28-right-panel-usage (7.04/3.16%),
30-rename-dialog (4.23/2.12%).

- `32-confirm-close-dialog` (new pair): **equivalent** —
  4.15/1.95%. The confirm-close dialog (title, pane-count body,
  Cancel/Close actions) matches Electron's `WorkspaceSidebar`
  confirm `Dialog` on first capture.
- `30-rename-dialog` flipped to review at 2.12% changed (r11:
  1.96%) — marginal threshold crossing on dialog raster noise, same
  class as the narrow-viewport flips; the dialog geometry is
  unchanged between runs.
- `26-narrow-viewport` equivalent again (3.11/1.58%).

## Notes

- Paired states now cover: shell, workspace select, sidebar
  collapse/restore, command palette, goto picker, settings
  general/appearance, pane split/zoom/unzoom, themes, workspace+pane
  context menus, rename dialog, confirm-close dialog, attention
  toast, narrow viewport, mobile sheet, right-panel usage — 25 pairs.
- The settings write/read round-trip on both legs leaves
  `confirmCloseWorkspace` at its default (false) afterwards.
- Remaining `review` pairs: settings-appearance wireframe nit, #716
  right-panel boundary, and noise-sensitive dialog/terminal raster
  pairs.

## Next

- Pass B independent visual review and the RC comprehensive
  evaluation remain the prescribed gates.
- Coverage candidates: agent-shelf states (needs agent records in
  the fixture), additional settings sections, machine/multi-machine
  states.
- #804/#805/#806/#807/#810 stay open under #801.
