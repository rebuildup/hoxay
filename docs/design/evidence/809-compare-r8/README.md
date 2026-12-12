# Electron↔GPUI state-matched comparison — #809 leg 6 (r8)

Program #801. Sixth run on `release-0-9-0` @ `51490e7` — includes
#893 (r7 evidence) and #896 (pane frame canvas inset + border token
parity, #895).
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: r5 captures reused (`docs/design/evidence/809-electron-r5/`)
  — Electron sources unchanged for these surfaces.
- GPUI leg: `scripts/gpui/capture-states.ts` →
  `docs/design/evidence/gpui-states-r8/` — 28 states, zero skips.
- Pairing: `scripts/evidence/compare.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r7

r7: 18/20 equivalent; review = 11-settings-appearance (3.35/2.50%),
26-narrow-viewport (3.53/2.11%), 28-right-panel-usage (6.98/3.29%).

r8: **18/20 equivalent**; review = 11-settings-appearance
(3.25/2.62%), 28-right-panel-usage (6.96/3.12%).

- `26-narrow-viewport`: **resolved** — 3.53/2.11% review →
  3.11/1.58% equivalent. The #895 canvas-inset fix removed the
  edge-to-edge pane frames; border tokens now match
  `WorkspaceCanvas.tsx` (`foreground/15`+`/30`, `border/40`).
- Theme states improved across the board (16–18: ~3.5–3.9 →
  2.15–2.70 mean) — the same inset correction applies to every
  pane state.
- `11-settings-appearance`: 2.62% changed (r7: 2.50%) — run
  variance on the theme-tile wireframe nit; still the only
  non-boundary residual, carried to RC visual review.
- `28-right-panel-usage`: unchanged — #806 placeholder body vs live
  Usage surface, the #716 boundary.

## Notes

- All pane states (01, 02, 03, 13–15, 19, 20, 26) equivalent.
- Zoom/split stale-read watch items clean.
- Unpaired states unchanged: GPUI-only 07/09/21/23/25/27, 22, 24;
  Electron-only 11-narrow, 12-narrow-sheet.

## Next

- Only two `review` pairs remain: the settings-appearance wireframe
  nit and the #716 right-panel boundary. Pass B independent visual
  review and the RC comprehensive evaluation are the remaining
  prescribed gates.
- #804/#805/#806/#807/#810 stay open under #801.
