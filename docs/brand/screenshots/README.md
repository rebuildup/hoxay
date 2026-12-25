# README screenshots — provenance

Product-introduction captures for the repository README (issue #1719).
All images are real pixels of the shipping CPUI product window, not
mockups, Pen exports, or generated images. Recaptured for the #1719
follow-up review (issuecomment-8067142734) so the hero shows an actual
development workflow instead of scrollback filler.

## Capture contract

| Field | Value |
| --- | --- |
| Capture SHA | `fc2b87a69df5cdfac6e855ad774a8e0bf3c7edb9` (`release-0-10-5` head; the follow-up docs delta touches only README/screenshots) |
| Backend | CPUI — `hoxay-cpui` debug build (`cargo build -p ui-cpui --bin hoxay-cpui`) |
| OS | macOS arm64 |
| Window | 1440x900 logical (2880x1800 px @2x), captured via `screencapture -l<windowid>` |
| Fixture | Isolated herdr session `ht3readme` (dedicated scratch session, not `ht3cpui`): two named workspaces backed by real git repositories under `.tmp/demo/` — `pulseboard` (three panes: `git status`/`git diff` of uncommitted changes to `src/report.ts` + `src/report.test.ts`, `bun test` output, and a live `opencode` agent started via `herdr agent start`, status `idle`) and `changelog` (git log graph + `changelog.sh` release-notes output). Agent status shown is herdr's real detection, not seeded UI state. |
| Theme | `hoxay-dark`/`hoxay-workspaces`: dark (system appearance). `hoxay-light`: `herdr-t3:appearance=light` seeded via `CPUI_UI_STATE_JSON`. |

## Files

| File | State |
| --- | --- |
| `hoxay-dark.webp` | Settled main window — `pulseboard` workspace focused: git diff, passing tests and an idle agent across three panes; `changelog` workspace in the sidebar with its agent status. |
| `hoxay-light.webp` | Same settled state, light appearance. |
| `hoxay-workspaces.webp` | `changelog` workspace focused — git history and release-notes script output; `pulseboard` keeps its `Idle` agent badge in the sidebar. |

The earlier `hoxay-panel.webp` (sessions surface, no recorded sessions)
and `hoxay-menu.webp` (pane menu only) were removed per the #1719
follow-up review — they added no distinct working context.

Rasterized at 1600 px wide, WebP q90. GitHub renders both hero
variants through a `<picture>` `prefers-color-scheme` switch in
`README.md`.

## Recapture

```bash
# fixture — isolated session, real demo repos (see Fixture above)
herdr --session ht3readme server &
herdr --session ht3readme workspace create --label pulseboard \
  --cwd /path/to/demo/pulseboard --no-focus
# …split panes, run git diff / bun test, herdr agent start …

# hero (dark) — default settled state
UI_SESSION=ht3readme CPUI_KEEP_FIXTURE=1 CPUI_WINDOW_SIZE=1440x900 \
  CPUI_SCENARIO=main bash scripts/capture/cpui.sh <outDir>

# hero (light) — seed the appearance override first
echo '{"herdr-t3:appearance":"light"}' > /tmp/light.state.json
UI_SESSION=ht3readme CPUI_KEEP_FIXTURE=1 CPUI_WINDOW_SIZE=1440x900 \
  CPUI_SCENARIO=main CPUI_UI_STATE_JSON=/tmp/light.state.json \
  bash scripts/capture/cpui.sh <outDir>

# second workspace — focus it in herdr first, then capture
herdr --session ht3readme workspace focus w2
UI_SESSION=ht3readme CPUI_KEEP_FIXTURE=1 CPUI_WINDOW_SIZE=1440x900 \
  CPUI_SCENARIO=changelog bash scripts/capture/cpui.sh <outDir>
```

Convert the settled `02-*-settled.png` output to WebP (1600 px, q90)
into this directory and update the table above if the fixture or
product surface changes.
