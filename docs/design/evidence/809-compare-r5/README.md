# Electron↔GPUI state-matched comparison — #809 leg 3 (r5)

Program #801. Third full-matrix run on `release-0-9-0` @ `65dd5b9`
(includes #858–#864 fix tickets, #871/#873 terminal glyph painting,
#872 narrow sheet, #874 icon parity). Same isolated `ht3gpui`
fixture, reseeded before each leg (`UI_RESEED=1` /
`capture-gpui-states.ts` self-seed), 1440x900@2x.

- Electron leg: `scripts/evidence/capture.ts` →
  `docs/design/evidence/809-electron-r5/` — 22 PNGs.
- GPUI leg: `scripts/gpui/capture-states.ts` via `HOXAY_UI_RPC` →
  `docs/design/evidence/gpui-states-r5/` — 28 states, zero skips.
- Pairing: `scripts/evidence/compare.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json` (committed; PNGs gitignored).

## Metrics vs r4

r4: mean 4.1–19.4, changed 0.6–5.5%, all 20 pairs `review`.
r5: mean 2.1–23.0, changed 0.78–8.79% — **16/20 pairs now
`equivalent`** under the recorded thresholds (mean <8, changed <2%).

| verdict | pairs |
|---------|-------|
| equivalent | 01,02,03,04,05,06,08,12,13,14,15,16,17,18,19,20 |
| review | 10-settings-general (9.74/2.22%), 11-settings-appearance (22.99/8.79%), 26-narrow-viewport (4.77/2.99%), 28-right-panel-usage (7.28/3.49%) |

The r4 canvas-dominance finding is resolved: terminal glyph painting
(#871/#873) removed the uniform-canvas diff; residual diffs are now
chrome/content, not renderer rasterization.

## Triage of the 4 review pairs

1. **[defect → filed] Settings modal frame geometry.** GPUI
   `render_settings_overlay` uses a fixed `760×540` dialog
   (app_view.rs ~line 28300); Electron `SettingsModal.tsx` is
   `sm:max-w-[72rem] sm:max-h-[60rem]` (1152×960 CSS px) with
   `max-w-4xl` (896px) content, rounded-2xl + shadow-2xl. The smaller
   GPUI frame compresses every section — worst on Appearance where
   the 3 theme tiles dominate (11-settings-appearance mean 23.0,
   changed 8.8%; regional analysis shows the diff concentrated in the
   tile band, not a state mismatch — the manifest records
   `state.settings_section == "appearance"` on both legs). Also
   explains most of 10-settings-general's residual.
2. **[spec-mismatch — recorded] 26-narrow-viewport.** Left-column
   region diff ~20–22 mean: the paired 680px state still shows
   sidebar-vs-content layout delta; #864 sheet mode landed but the
   narrow comparison pair predates/straddles the sheet breakpoint
   semantics. Keep watching; candidate follow-up if sheet metrics
   diverge.
3. **[spec-mismatch — recorded] 28-right-panel-usage.** Right-side
   region diff ~28 mean: GPUI renders the #806 placeholder body
   inside the real docked container; Electron renders the live Usage
   surface. Container chrome is the comparable layer; body parity is
   the #716 surface-body boundary — unchanged from r4.
4. **[watch] Context menus (19/20).** Both now `equivalent` by
   metrics after #863/#874 icons — item sets and glyphs align;
   anchors remain transport-approximated (no pointer in
   `HOXAY_UI_RPC`), documented limitation, not a defect.

## Unpaired / baseline states

GPUI-only: 07/09/21/23/25/27 (resolve to earlier frames),
22-right-panel-plugins, 24-notices-toast (no Electron injection
path). Electron-only: 11-narrow, 12-narrow-sheet — kept for the
mobile-sheet record.

## Next

- Settings frame geometry defect → fix ticket under #801.
- Pass B independent visual review remains the prescribed gate;
  RC retains the comprehensive final visual evaluation.
