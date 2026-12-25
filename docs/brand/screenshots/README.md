# README screenshots — provenance

Product-introduction captures for the repository README (issue #1719).
All four images are real pixels of the shipping CPUI product window,
not mockups, Pen exports, or generated images.

## Capture contract

| Field | Value |
| --- | --- |
| Capture SHA | `fe856d70ac2503942dd133489bb2f3528dd86405` (`release-0-10-5` head, `v0.10.5-rc.3`) |
| Backend | CPUI — `hoxay-cpui` debug build (`cargo build -p ui-cpui --bin hoxay-cpui`) |
| OS | macOS arm64, build 26B131 |
| Window | 1440x900 logical (2880x1800 px @2x), captured via `screencapture -l<windowid>` |
| Fixture | Isolated herdr session `ht3cpui` seeded by `scripts/capture/cpui.sh`: two workspaces (`ui-a`, `ui-b`), one pane each running `seq …; cat` for scrollback. No personal data, secrets, or real work history. |
| Theme | `hoxay-main-dark`/`hoxay-panel-sessions`/`hoxay-pane-menu`: dark (system appearance). `hoxay-main-light`: `herdr-t3:appearance=light` seeded via `CPUI_UI_STATE_JSON`. |

## Files

| File | State |
| --- | --- |
| `hoxay-dark.webp` | Settled main window — sidebar, workspace tabs, terminal panes (dark). |
| `hoxay-light.webp` | Same settled state, light appearance. |
| `hoxay-panel.webp` | Docked right panel with the `sessions` surface open (`HOXAY_CPUI_OPEN_SURFACE=sessions`). |
| `hoxay-menu.webp` | Pane menu open via the `hoxay-cpui:capture-action=pane-menu` UI-state hook. |

Rasterized at 1600 px wide, WebP q90. GitHub renders both hero
variants through a `<picture>` `prefers-color-scheme` switch in
`README.md`.

## Recapture

```bash
# hero (dark) — default settled state
bash scripts/capture/cpui.sh <outDir>          # CPUI_SCENARIO=main

# hero (light) — seed the appearance override first
echo '{"herdr-t3:appearance":"light"}' > /tmp/light.state.json
CPUI_UI_STATE_JSON=/tmp/light.state.json CPUI_SCENARIO=light \
  bash scripts/capture/cpui.sh <outDir>

# docked panel — sessions surface
echo '{"herdr-t3:appearance":"dark"}' > /tmp/dark.state.json   # optional
HOXAY_CPUI_OPEN_SURFACE=sessions CPUI_SCENARIO=panel \
  bash scripts/capture/cpui.sh <outDir>

# pane menu — capture-action hook
echo '{"hoxay-cpui:capture-action":"pane-menu"}' > /tmp/pm.state.json
CPUI_UI_STATE_JSON=/tmp/pm.state.json CPUI_SCENARIO=panemenu \
  bash scripts/capture/cpui.sh <outDir>
```

Convert the settled `02-*-settled.png` output to WebP (1600 px, q90)
into this directory and update the table above if the fixture or
product surface changes.
