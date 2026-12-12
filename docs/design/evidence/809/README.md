# Evidence — #809 first Electron↔GPUI comparison run

Program #801. First pass of the `docs/design/conformance/verification.md` state
matrix against the current `release-0-9-0` + `804` ui-kit branch.
Raw PNGs are gitignored; `manifest.json` is the committed record.

## Captures (isolated session `ht3cmp`, same two-workspace
scrollback fixture on both sides)

Electron (`scripts/evidence/capture.ts`, headless Chrome CDP,
2880x1800): `01-sidebar-populated`, `02-sidebar-collapsed`,
`03-command-palette`, `04-sidebar-context-menu`,
`05-pane-context-menu`, `07-pane-split`, `08-pane-zoomed`,
`09-dark`, `10-light`, `11-narrow`, `12-narrow-sheet` — 10 states.

GPUI (`scripts/gpui/capture.sh`, real `herdr-ui` window,
screencapture region): `01-fixture-initial`, `02-fixture-settled` —
fixture initial state only.

## Comparable pairs and metrics

GPUI currently renders dark theme only (theme switching is not wired
in the harness) and cannot yet be driven through arbitrary states —
the native-parity transport gap documented in `capture-gpui.sh`.
The honest first pair is therefore GPUI fixture-initial vs Electron
`09-dark`, with the known state mismatch that Electron's shot is
taken after the split/zoom sequence (3 panes vs the GPUI fixture's
2 workspaces × 1 pane).

| pair | mean_abs_diff | changed_pixel_frac | verdict |
|------|---------------|--------------------|---------|
| 01-fixture-initial | 13.36 | 8.25% | review |
| 02-fixture-settled | 13.84 | 8.52% | review |

Region analysis (per-channel mean abs diff, 2880x1800):
sidebar x<560px ≈ 18.1, mid canvas ≈ 18.7, right canvas ≈ 14.6,
top strip ≈ 9.4 — differences are spread across chrome AND content,
not isolated to one surface.

## Coverage gaps recorded as findings

1. **[spec-mismatch] GPUI state transport**: only fixture-initial is
   capturable; sidebar collapse, palette, context menus, splits,
   zoom, themes, narrow layouts have no GPUI leg. This blocks the
   full matrix until the native-parity transport lands — tracked as
   the #809 dependency, not a ui-kit defect.
2. **[defect?] Untriaged visual delta**: the single comparable pair
   exceeds the equivalent threshold on both axes. Attribution
   (state mismatch vs real regression) needs the Pass-A/Pass-B
   visual review, which requires the image review step — deferred
   to the next run once matched-state pairs exist; recorded here so
   the delta is not lost.
3. **[spec-mismatch] Theme coverage**: GPUI leg is dark-only;
   Electron `10-light` has no counterpart until theme switching is
   drivable.

## Regenerate

```sh
herdr --session ht3cmp server &
# seed fixture (same commands as scripts/gpui/capture.sh)
HERDR_SOCKET=~/.config/herdr/sessions/ht3cmp/herdr.sock scripts/dev.sh &
HERDR_SOCKET=~/.config/herdr/sessions/ht3cmp/herdr.sock \
  bun scripts/evidence/capture.ts /tmp/electron
UI_SESSION=ht3cmp scripts/gpui/capture.sh /tmp/gpui
```
