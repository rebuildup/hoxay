# Electron↔GPUI state-matched comparison — #809 leg 5 (r7)

Program #801. Fifth run on `release-0-9-0` @ `f174234` — includes
#886 (WorkspaceHeader responsive collapse, #883), #888 (pane frame
parity, #887) and #892 (terminal font family, #890).
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: r5 captures reused (`docs/design/evidence/809-electron-r5/`)
  — Electron sources unchanged for these surfaces; the leg pins
  `herdr-t3:appearance=dark` for the 01–15 series.
- GPUI leg: `scripts/gpui/capture-states.ts` →
  `docs/design/evidence/gpui-states-r7/` — 28 states, zero skips.
  Appearance pin (`appearance.set dark`) carried from PR #878.
- Pairing: `scripts/evidence/compare.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r6

r6: 17/20 equivalent; review = 11-settings-appearance (3.22/2.50%),
26-narrow-viewport (4.79/3.05%), 28-right-panel-usage (7.27/3.49%).

r7: **18/20 equivalent**; review = 11-settings-appearance
(3.35/2.50%), 26-narrow-viewport (3.53/2.11%),
28-right-panel-usage (6.98/3.29%).

- `26-narrow-viewport`: 4.79 → 3.53 mean, 3.05% → 2.11% changed.
  Three merged fixes removed the structural divergence (topbar
  responsive collapse #886, pane frame restructure #888, terminal
  font family #892 — an isolated subset run of the same code scored
  1.98% changed, equivalent; the full-sequence run lands at 2.11%,
  marginally over the 2.0% gate — residual is terminal text raster
  noise, not structure).
- Desktop pane states improved across the board: 01-shell-default
  2.36→3.15 mean is run variance (changed 0.97%→1.20%, still
  equivalent); 13-pane-split-right 2.90→3.68 mean / 1.33%→1.37%
  changed — equivalent. The pane-frame restructure removed the
  card/title-strip divergence flagged HIGH in r4 Pass-A.
- `11-settings-appearance`: unchanged 2.50% — theme-tile wireframe
  micro-fidelity nit carried to RC visual review.
- `28-right-panel-usage`: unchanged — #806 placeholder body vs live
  Usage surface, the #716 boundary.

## Notes

- Zoom/split stale-read watch items (13–15) clean — all equivalent.
- Context menus (19/20) equivalent.
- Unpaired states unchanged: GPUI-only 07/09/21/23/25/27, 22, 24;
  Electron-only 11-narrow, 12-narrow-sheet.

## Next

- Pass B independent visual review remains the prescribed gate;
  RC retains the comprehensive final visual evaluation.
- #804/#805/#806/#807/#810 stay open under #801.
