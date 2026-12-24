# Contract: distribution and OS integration (B7/B8)

Version: 1. Scope: packaged app lifecycle — build, install, update,
rollback, profile paths, diagnostics — via electron-builder artifacts
and the `rebuildup/pc-setup` install path. pc-setup is an external
dependency: hoxay defines the artifact contract; pc-setup owns the
machine-level install/verify/rollback procedure (`docs/development.md`).

## Operations

- `bun run desktop:pack` → electron-builder artifacts for macOS
  (arm64) and Windows 11 (x64), `--publish never`.
- Packaged app: `app.getAppPath()` root resolution (works from
  `electron .` and app.asar), `userData` profile (`hoxay` stable /
  `hoxay-dev` dev, with one-time copy-forward from the legacy
  `herdr-t3`/`herdr-t3-dev` dirs — ADR-0038 §2), diagnostics log +
  `bridge-status.json` for
  external verify tools.
- pc-setup: installs stable builds from managed clone at `v*` tag/SHA;
  update is staged then user-applied (issue #1606): `update.sh [ref]`
  builds into `releases/<ref>/` and records `pending` without touching
  the running app; `update.sh --apply` is the explicit "update & restart"
  consent that quits the app, swaps the bundle and relaunches. Direct
  install/rollback runs that would disturb a running app require
  `--allow-restart`/`HOXAY_ALLOW_RESTART=1`; rollback restores the
  previous artifact.
- Window lifecycle: single-instance behavior, quit cleanup, dev/prod
  identity separation (Dock/⌘Tab name, userData).

## Ordering and semantics

- Release artifacts correspond to a `release-* -> main` merge commit +
  tag; version in `package.json` is bumped per release ticket.
- Update/rollback must preserve `userData` (settings, machines,
  drafts are in-memory so nothing to lose) and must never touch herdr
  sessions — quitting the GUI does not kill herdr.
- Diagnostics are status-only: they grant no control and must not
  contain secrets.

## Errors

- Build failure → no artifact; CI `bun run build` + pack steps gate
  releases.
- Packaged app cannot find bridge resources → explicit startup error +
  diagnostics record, never silent fallback to dev paths.
- pc-setup verify failure → release blocked; recorded as evidence
  (issue #146 pattern).

## Negative cases

- dev and stable profiles sharing `userData`;
- updater running against a live app instance without the explicit
  apply/allow-restart consent (issue #1606);
- artifact built from a dirty tree claiming a release SHA;
- diagnostics leaking tokens/session contents.

## Evidence today

`scripts/build/desktop.ts`, `package.json` build config,
`web/desktop/main.ts`, `web/desktop/diagnostics.ts`, `docs/development.md`,
issue #146 (v0.4.0 packaged verification). Both-OS artifact + install
verification aggregates at RC freeze (#241).
