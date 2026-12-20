# Evidence — #802 GPUI pixel-capture harness smoke

Pipeline proof for the Electron↔GPUI visual-parity capture path
(program #801). Raw PNGs are gitignored per `docs/design/evidence/`
convention; `diff/manifest.json` is the committed record.

## What was captured

- `electron/01-fixture-initial.png` — headless-Chrome CDP capture
  (`scripts/evidence/capture.ts`, 2880x1800) of the dev build against
  isolated session `ht3ui`, dark theme (`09-dark` state; the script's
  first populated-sidebar shot is light-themed and is not the parity
  reference).
- `gpui/01-fixture-initial.png` — real `herdr-ui` window captured via
  `scripts/gpui/capture.sh` (screencapture region, window raised
  frontmost first) against the same seeded fixture: two workspaces,
  scrollback-rich panes, 1440x900 logical viewport.

## Known state mismatch (honest note)

The Electron shot is `09-dark`, taken after the capture script's
split/zoom/unzoom sequence — that session had an extra pane/tab the
GPUI fixture shot does not. The pair proves the harness end-to-end
(same session fixture family, same viewport, same theme, real pixels
on both sides); matched-state pairs are the #803+ comparison runs.

## Regenerate

```sh
# fixture session + dev stack (Electron side)
HERDR_SOCKET=~/.config/herdr/sessions/ht3ui/herdr.sock scripts/dev.sh &
bun scripts/evidence/capture.ts /tmp/electron

# GPUI side (re-seeds the same fixture deterministically)
UI_SESSION=ht3ui HERDR_SOCKET=~/.config/herdr/sessions/ht3ui/herdr.sock \
  scripts/gpui/capture.sh /tmp/gpui

python3 scripts/evidence/compare.py /tmp/electron /tmp/gpui /tmp/diff
```

Smoke result: `mean_abs_diff=14.34`, `changed_pixel_frac=0.0099` →
`review` (above the initial equivalent threshold — expected: this is
the first real parity measurement, and the state mismatch above
contributes).
