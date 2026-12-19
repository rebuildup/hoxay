# Electron↔GPUI state-matched comparison — #809 leg 4 (r6)

Program #801. Fourth run on `release-0-9-0` @ `b87411e` — includes
#880 (settings modal frame geometry, #877) and the r5 triage fixes.
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: r5 captures reused (`docs/design/evidence/809-electron-r5/`)
  — Electron sources unchanged for these surfaces; the leg pins
  `herdr-t3:appearance=dark` for the 01–15 series.
- GPUI leg: `scripts/gpui/capture-states.ts` →
  `docs/design/evidence/gpui-states-r6/` — 28 states, zero skips.
  **Harness fix**: the leg now pins `appearance.set dark` after app
  start (PR #878) — r5's GPUI leg ran persisted `system`, which made
  the settings-appearance active tile a state mismatch, not a code
  diff.
- Pairing: `scripts/evidence/compare.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r5

r5: 16/20 equivalent; review = 10-settings-general (9.74/2.22%),
11-settings-appearance (22.99/8.79%), 26-narrow (4.77/2.99%),
28-right-panel-usage (7.28/3.49%).

r6: **17/20 equivalent**; review = 11-settings-appearance
(3.22/2.50%), 26-narrow-viewport (4.79/3.05%),
28-right-panel-usage (7.27/3.49%).

- `10-settings-general`: 9.74 → **2.37, equivalent** — #880 frame
  geometry fix verified end-to-end.
- `11-settings-appearance`: 22.99 → 3.22 mean. The active tile now
  matches (dark, per the new pin). Residual `changed` 2.50% vs the
  2.0% gate concentrates inside the theme-tile wireframe previews —
  sub-element fidelity of the #862 hand port (span approximations,
  fonts, 1px seams), not frame geometry. Carried as a known nit for
  RC visual review rather than a new defect.
- `26-narrow-viewport`, `28-right-panel-usage`: unchanged — the
  recorded spec-mismatches from r5 (sheet breakpoint semantics;
  #806 placeholder body vs live Usage surface, the #716 boundary).

## Notes

- Zoom/split stale-read watch items (13–15) did not recur — all three
  pairs equivalent.
- Context menus (19/20) remain equivalent; anchors are still
  transport-approximated (no pointer in `HOXAY_UI_RPC`).
- Unpaired states unchanged: GPUI-only 07/09/21/23/25/27, 22, 24;
  Electron-only 11-narrow, 12-narrow-sheet.

## Next

- Pass B independent visual review remains the prescribed gate;
  RC retains the comprehensive final visual evaluation.
- #804/#805/#806/#807/#810 stay open under #801.
