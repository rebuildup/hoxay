# #1705 stable-to-stable update E2E evidence (v0.10.4 to v0.10.5 to rollback v0.10.4)

Isolated fixture `$E2E` = `.tmp/e2e-stable-0105/` (HOXAY_STATE_DIR /
HOXAY_APPS_DIR / HOXAY_LIFECYCLE_ISOLATED=1 / HERDR_T3_CONFIG_DIR / XDG_*
overrides, dedicated herdr session `hoxaye2e0105`, cua-driver
`agent_display` virtual display). Feed: default real GitHub stable feed
(no override). Absolute fixture paths are shown as `$E2E`.

Revision 2 (audit follow-up): home-directory absolute paths that remained
visible inside the screenshots were irreversibly masked with opaque blocks
before re-encoding — `detected-v0105.webp` (Installed path tail),
`staged-v0105.webp` (Installed path, Progress log path, staged-release path,
update.sh command path; version/commit/"--apply" text preserved),
`about-v0105.webp` (Installed path tail). `main-v0105.webp` contained no
absolute paths and is pixel-identical content re-encoded. All images and
text files were re-scanned: no `/Users`, `rebui`, or fixture absolute paths
remain.

- `detected-v0105.webp` — Settings → About on v0.10.4 showing
  "Latest stable v0.10.5 / update / commit f2d91d13" (auto-check via real feed)
- `staged-v0105.webp` — after Prepare: "Staged update v0.10.5 (cpui)
  — Staged and verified"; running instance still v0.10.4
- `about-v0105.webp` — post-restart About on v0.10.5:
  "Flavor: cpui • commit f2d91d13"
- `main-v0105.webp` — relaunched v0.10.5 main view
- `apply-result` — lifecycle marker: status=ok, commit=f2d91d13d…,
  "applied and verified"
- `bridge-status.json` — bridge ok on the isolated herdr socket after relaunch
- `stage.log` — Prepare stage log (fetch + staged, "hoxay was not touched")
- `apply.log` — apply log (quit → install → launch pid 73511 → applied)
- `markers.txt` — state markers post-rollback, release commits,
  app.identity excerpts, verbatim rollback.sh output, restored exe --version
