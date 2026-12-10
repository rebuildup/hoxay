# Electron↔GPUI state-matched comparison — #809 leg 9 (r11)

Program #801. Ninth run on `release-0-9-0` @ `9d0c538` + the #809
harness branch — adds the rename-dialog pair on top of r10.
Same isolated `ht3gpui` fixture, 1440x900@2x.

- Electron leg: fresh captures → `docs/design/evidence/809-electron-r11/`
  (local, gitignored). New `30-rename-dialog` state drives the real
  workspace context menu → "Rename…" → `RenameDialog`, then Escape.
- GPUI leg: `docs/design/evidence/gpui-states/r10.manifest.json` — 31 states, zero
  skips. New `dialog.rename`/`dialog.close`/`state.dialog_open` UI-RPC
  acts (capture hooks; `dialog.rename` resolves the row exactly like
  `contextmenu.open kind=workspace`).
- Pairing: `scripts/compare-evidence.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json`.

## Metrics vs r10

r10: 19/22 equivalent; review = 11-settings-appearance (3.22/2.61%),
26-narrow-viewport (5.13/2.22%, noise), 28-right-panel-usage
(7.73/3.38%).

r11: **23/24 equivalent**; review = 11-settings-appearance
(3.22/2.61%), 28-right-panel-usage (7.04/3.15%).

- `30-rename-dialog` (new pair): **equivalent** — 4.18/1.96%. The
  workspace rename dialog (title, label-seeded input, footer
  actions) matches Electron's `RenameDialog` on first capture.
- `26-narrow-viewport`: back to **equivalent** (3.11/1.58%) —
  confirms the r9/r10 flips were terminal-capture noise, not drift.
- `24-notices-toast` reproduces equivalent (3.35/1.51%).
- All pane/theme/menu/sheet states equivalent.

## Notes

- Paired states now cover: shell, workspace select, sidebar
  collapse/restore, command palette, goto picker, settings
  general/appearance, pane split/zoom/unzoom, light/dark/system
  themes, workspace+pane context menus, rename dialog, attention
  toast, narrow viewport, mobile sheet, right-panel usage.
- Unpaired states: GPUI-only 07/09/21/22/23/25/27/31 (closed-state
  verification shots + plugins panel); Electron-only 11-narrow,
  12-narrow-sheet (480px leg — GPUI window min-width 640).
- Remaining `review` pairs are the two known items only: the
  settings-appearance wireframe micro-geometry nit and the #716
  right-panel placeholder boundary.

## Next

- Pass B independent visual review and the RC comprehensive
  evaluation remain the prescribed gates.
- Coverage candidates: confirm-close dialog (needs
  `confirmCloseWorkspace` enabled on both legs), agent-shelf states
  (needs agent records in the fixture), additional settings
  sections.
- #804/#805/#806/#807/#810 stay open under #801.
