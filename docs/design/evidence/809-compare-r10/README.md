# Electron↔GPUI state-matched comparison — #809 leg 8 (r10)

Program #801. Eighth run on `release-0-9-0` @ `9d0c538` — adds the
attention-toast pair on top of r9 (which added `29-narrow-sheet`).
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: fresh captures → `docs/design/evidence/809-electron-r10/`
  (local, gitignored). New `24-notices-toast` state pushes a real
  notice through the notices store via vite module import
  (`pushNotice` + `ArrowUpRightIcon`), mirroring GPUI's
  `notice.push` act payload exactly, then dismisses before the
  narrow-viewport legs.
- GPUI leg: `docs/design/evidence/gpui-states/r9.manifest.json` reused — product
  code identical between `6df7fd8` and `9d0c538` (r9 delta is
  docs/scripts only).
- Pairing: `scripts/compare-evidence.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r9

r9: 18/21 equivalent; review = 11-settings-appearance (3.22/2.61%),
26-narrow-viewport (5.13/2.22%, capture noise),
28-right-panel-usage (7.49/3.27%).

r10: **19/22 equivalent**; review = same three pairs.

- `24-notices-toast` (new pair): **equivalent** — 4.59/1.81%. The
  attention toast (agent glyph, title/body/context meta, action
  button, top-right stack) matches Electron's `toast.tsx` rendering
  on the first paired capture. This closes the #805 toast evidence
  gap.
- All other pairs reproduce r9 verdicts; `26-narrow-viewport`
  remains noise-sensitive (see r9 README).

## Notes

- Unpaired states unchanged: GPUI-only 07/09/21/22/23/25/27;
  Electron-only 11-narrow, 12-narrow-sheet (480px leg — GPUI window
  min-width 640 prevents an honest pair).
- The vite dynamic-import injection (`import('/src/shell/notices.ts')`)
  resolves the same module instance the app uses — usable for future
  Electron-leg states that need store-level triggers.

## Next

- Remaining `review` pairs are the known set: settings-appearance
  wireframe nit, #716 right-panel boundary, narrow-viewport noise.
- Coverage expansion candidates for the next leg: rename/confirm
  dialogs, additional settings sections, agent-shelf states (needs
  agent records in the fixture).
