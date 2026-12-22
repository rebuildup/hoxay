# Electron↔GPUI state-matched comparison — #809 leg 11 (r13)

Program #801. Eleventh run on `release-0-9-0` @ `9d0c538` + the #809
harness branch — adds three settings-section pairs on top of r12.
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: fresh captures → `docs/design/evidence/809-electron-r13/`
  (local, gitignored). New `34/35/36` states ride the settings hash
  routes (`#/settings/terminal|connections|diagnostics`).
- GPUI leg: `docs/design/evidence/gpui-states/r10.manifest.json` extended with the
  matching `settings.open {section}` states (34–37).
- Pairing: `scripts/compare-evidence.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r12

r12: 24/25 equivalent; review = 11-settings-appearance (3.22/2.61%),
28-right-panel-usage (7.04/3.16%), 30-rename-dialog (4.23/2.12%).

r13: **27/30 equivalent**; review = 11-settings-appearance
(3.22/2.61%), 28-right-panel-usage (7.05/3.17%),
30-rename-dialog (4.23/2.12%), 32-confirm-close-dialog (4.08/2.02%).

- `34-settings-terminal`: **equivalent** — 2.78/1.83%.
- `35-settings-connections`: **equivalent** — 1.39/0.90%.
- `36-settings-diagnostics`: **equivalent** — 2.76/1.63%.
- `32-confirm-close-dialog` now reads 2.02% changed (r12: 1.95%) —
  same marginal raster-noise band as the rename pair; geometry
  unchanged.

## Notes

- Paired states now cover 30 surfaces: shell, workspace select,
  sidebar collapse/restore, command palette, goto picker, settings
  general/appearance/terminal/connections/diagnostics, pane
  split/zoom/unzoom, themes, workspace+pane context menus, rename +
  confirm-close dialogs, attention toast, narrow viewport, mobile
  sheet, right-panel usage.
- Remaining `review` pairs: the settings-appearance wireframe nit,
  the #716 right-panel boundary, and noise-band dialog pairs.

## Next

- Pass B independent visual review and the RC comprehensive
  evaluation remain the prescribed gates.
- Coverage candidates: agent-shelf states (needs agent records in
  the fixture), About section (Electron route unverified),
  machine/multi-machine states.
- #804/#805/#806/#807/#810 stay open under #801.
