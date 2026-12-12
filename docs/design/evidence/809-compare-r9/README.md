# Electron↔GPUI state-matched comparison — #809 leg 7 (r9)

Program #801. Seventh run on `release-0-9-0` @ `6df7fd8` — includes
#896 (pane frame parity), #901 (theme-tile wireframe parity) and
#903 (mobile sheet global-scope tokens, #902).
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: fresh captures (`/tmp/electron-r9` →
  `docs/design/evidence/809-electron-r9/` local) — this run adds the
  new `29-narrow-sheet` mobile-sheet state on both legs; Electron
  sources unchanged vs r5 (`26-narrow-viewport` pixel-identical
  across legs).
- GPUI leg: `scripts/gpui/capture-states.ts` →
  `docs/design/evidence/gpui-states/r9.manifest.json` — 29 states, zero skips.
- Pairing: `scripts/evidence/compare.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r8

r8: 18/20 equivalent; review = 11-settings-appearance (3.25/2.62%),
28-right-panel-usage (6.96/3.12%).

r9: **18/21 equivalent**; review = 11-settings-appearance
(3.22/2.61%), 26-narrow-viewport (5.13/2.22%),
28-right-panel-usage (7.49/3.27%).

- `29-narrow-sheet` (new pair): **resolved** — r9 triage showed the
  GPUI sheet rendered the `[data-app-sidebar]` scoped dark palette
  (`#000` surface) while Electron's portaled `SheetPopup` resolves
  `sidebar-*` in the global scope (`--card` `#111111`, global
  `--accent`/`--muted` row states). Fixed by #903
  (`Palette::sheet_sidebar`); this run: 3.48/1.03% **equivalent**.
- `26-narrow-viewport`: verdict flip to review is terminal-content
  capture noise, not a regression — GPUI r8↔r9 self-diff is confined
  to a ~1.5% terminal region (y794–1262, x1002–1359, cursor/output
  timing), Electron legs pixel-identical. Same pair measured
  3.11/1.58% equivalent in r8 and a clean r9 re-run; the #902 change
  only touches the sheet palette path.
- `11-settings-appearance`: unchanged wireframe micro-geometry nit
  (2.61% changed) — carried to RC visual review.
- `28-right-panel-usage`: unchanged — #806 placeholder body vs live
  Usage surface, the #716 boundary.

## Notes

- All pane states (01, 02, 03, 13–15, 19, 20) equivalent.
- Unpaired states unchanged: GPUI-only 07/09/21/23/25/27; Electron-only
  11-narrow, 12-narrow-sheet.
- `26-narrow-viewport`'s noise sensitivity is a known harness
  limitation (live terminal raster); RC evaluation should weight the
  structural diff artifacts, not single-run verdicts.

## Next

- Two persistent `review` pairs remain: the settings-appearance
  wireframe nit and the #716 right-panel boundary; the narrow-viewport
  flip is noise. Pass B independent visual review and the RC
  comprehensive evaluation are the remaining prescribed gates.
- #804/#805/#806/#807/#810 stay open under #801.
