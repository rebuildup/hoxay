# Evidence — #805 shell-chrome pair, matched initial state

Program #801. First **state- and theme-matched** Electron↔GPUI pair:
both sides show the same seeded fixture (two workspaces `ui-a`/`ui-b`,
scrollback-rich panes, 1440x900 logical / 2880x1800 px) in dark
appearance at initial load — no split/zoom/menu mutations on either
side. This removes both mismatches recorded in the #809 first run
(theme: Electron shot was `system`-light vs GPUI dark; state: Electron
`09-dark` was taken after the split/zoom sequence).

Raw PNGs are gitignored per `docs/design/evidence/` convention;
`manifest.json` is the committed record.

## Captures (isolated session `ht3ui`)

- Electron (`scripts/evidence/capture.ts`, headless Chrome CDP):
  `01-sidebar-populated` — now dark-pinned (see harness change below).
- GPUI (`scripts/gpui/capture.sh`, real `herdr-ui` window,
  screencapture region): `02-fixture-settled` (the settled frame;
  `01-fixture-initial` was still painting).

## Harness change (this PR)

`scripts/evidence/capture.ts` pins `herdr-t3:appearance=dark` and
reloads before the first shot, so the 01–08 series is a matched-theme
pair against the dark-only GPUI leg instead of an accidental
system-theme capture. The later `09-dark`/`10-light`/`system` steps
are unchanged.

## Metrics

| pair | mean_abs_diff | changed_pixel_frac | verdict |
|------|---------------|--------------------|---------|
| 01-initial | 14.53 | 11.39% | review |

Region analysis (per-channel mean abs diff, 2880x1800):

- top strip (y<90): 8.1 — topbar chrome close
- sidebar (x<560): 15.1 — moderate; likely font/icon rasterization +
  the #805 search/folder rows
- mid canvas (560–1600): 30.8 — dominated by the hot zone below
- right canvas (x>1600): 3.2 — near-identical
- hot zone (x720–1440, y1200–1800): **63.2** — the lower-central
  terminal/status region carries most of the delta; only ~8% of rows
  exceed mean 40, so it is localized bands (text rows / status
  elements), not wholesale different content.

## Triage notes for #805 / #809

1. The matched pair still exceeds the equivalent threshold — the
   residual delta is now attributable to real rendering differences
   rather than capture mismatch. Attribution (font rasterization vs
   missing chrome vs content-state skew) needs the Pass-A/Pass-B
   visual review of the diff PNGs.
2. **Coverage gap unchanged**: GPUI cannot yet be driven through
   sidebar-collapse / palette / context-menu / split / theme /
   narrow states, so toast, collapsed-sidebar and overflow-menu
   evidence pairs remain blocked on the native-parity transport —
   same dependency recorded in `evidence/809/README.md`.
3. The hot zone is the top candidate for a defect ticket once the
   diff PNGs are reviewed; recorded here so it is not lost.

## Regenerate

```sh
herdr --session ht3ui server &
# seed fixture (same commands as scripts/gpui/capture.sh)
HERDR_SOCKET=~/.config/herdr/sessions/ht3ui/herdr.sock \
  HERDR_T3_PORT=4741 PORT=4741 scripts/dev.sh &
HERDR_SOCKET=~/.config/herdr/sessions/ht3ui/herdr.sock \
  bun scripts/evidence/capture.ts /tmp/electron http://localhost:5737/
UI_SESSION=ht3ui \
  HERDR_SOCKET=~/.config/herdr/sessions/ht3ui/herdr.sock \
  scripts/gpui/capture.sh /tmp/gpui
# pair Electron 01-sidebar-populated with GPUI 02-fixture-settled,
# then: python3 scripts/evidence/compare.py <electronDir> <gpuiDir> <outDir>
```
