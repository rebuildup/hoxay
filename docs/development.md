# Development vs stable profiles

The development profile is the Electron/web client; its Main process
talks to herdr directly (no Bun HTTP/WebSocket bridge in production).
The stable profile is the packaged native app (CPUI artifact on the
public release path, source-build flavors via the pc-setup adapter).
The only always-on Bun server is the development bridge.

| | Development | Stable (hoxay managed) |
| --- | --- | --- |
| Checkout | your dev worktree | release artifact staged under the state dir / install dir (hoxay#1666) |
| Launch | `./scripts/dev.sh` (browser) or `bun run desktop:dev` (Electron + Vite) | installed `.app` / Start Menu entry from the published `hoxay-<platform>.zip` |
| Bridge | `127.0.0.1:4738` (`PORT` override), Vite `:5737` | none — the app connects to herdr directly |
| UI | Vite dev server (HMR) | packaged CPUI/native bundle |
| Build | none at launch (Vite transforms on the fly) | none — releases publish prebuilt artifacts |
| Herdr socket | default, or `HERDR_SOCKET` for an isolated session | default session |
| Extra origins | `HERDR_T3_ALLOWED_ORIGINS` admits the Vite origin | unset |

## Development

```bash
./scripts/dev.sh          # bridge :4738 + vite :5737 -> http://localhost:5737
bun run desktop:dev       # Electron window reading the Vite dev URL
```

`dev.sh` exports `PORT=4738`, `HERDR_T3_PORT` (the Vite proxy target) and
`HERDR_T3_ALLOWED_ORIGINS` for the Vite origin, then runs the bridge and
`vite` together; Ctrl-C stops both. `desktop:dev` additionally builds
`web/desktop/main.cjs` and launches Electron against the same Vite origin.
Client-specific commands (`dev`/`build`/`server`/`typecheck`/`storybook`)
are owned by the `web/` workspace package; the root `package.json` keeps
them as compatibility entrypoints.

For destructive or automated checks, point at an isolated herdr session:

```bash
HERDR_SOCKET=$HOME/.config/herdr/sessions/<name>/herdr.sock ./scripts/dev.sh
HERDR_SOCKET=... HERDR_T3_PROFILE=dev bun run desktop:dev
```

Tests must never touch the default live socket: the server test suite
refuses it when the isolation env vars are set (see `web/server/*.test.ts`).

## Stable

The stable install is owned by hoxay itself (rebuildup/hoxay#1664):
GitHub Releases publish prebuilt `hoxay-<platform>.zip` artifacts plus
`hoxay-release-manifest.json` / `hoxay-SHA256SUMS.txt`, and the
`lifecycle/` scripts (`install`/`update`/`rollback`, bash + PowerShell)
download, checksum-verify and stage them — no source checkout, toolchain
or build step. The same scripts are bundled inside the app
(`Contents/Resources/hoxay-lifecycle` on macOS, `./lifecycle` on
Windows) so the installed app can update itself; the GUI resolves the
bundled copy first and only falls back to a pc-setup deploy checkout
(`hoxay/lifecycle`) as an optional external adapter for source-build
flavors (`electron`/`native`) and pre-migration managed installs.

The resulting app is staged into `~/Applications` (macOS) or selected
per-release under `%LOCALAPPDATA%\Programs\hoxay\<tag>\` (Windows);
`current`/`previous` pointers select the active release and rollback
re-stages the previous artifact.

### Release version policy (issue #1683)

A release tag `vX.Y.Z[-prerelease]` maps to two versions:

- `manifest.version` = the tag minus the leading `v`
  (`v0.10.4-rc.3` → `0.10.4-rc.3`) — prerelease suffix lives only here
  and in `manifest.tag`.
- product version = `X.Y.Z` — embedded in `package.json`, the macOS
  `Info.plist` (`CFBundleShortVersionString`), the Windows
  `VERSION.txt` and the binary's `--version` identity. Prerelease RCs
  therefore still report `0.10.4`, never `0.10.4-rc.3`.

Before every release, bump `package.json` to the product version
(`release-0-10-4` ships `0.10.4`). `scripts/release/verify.ts` then
enforces the contract mechanically: each platform job checks the
unpacked payload and the packaged binary's `--version` identity JSON
against the tag-derived product version and commit, and the publish
job re-verifies manifest tag/version/commit, the asset set, sha256/byte
counts and the embedded version inside every zip — upload never runs
on a mismatch. Contract tests: `scripts/release/verify.test.ts`.

`desktop:pack`/source builds never run at install or update time on the
artifact path. A failed update leaves the installed app and the previous
release runnable.

### Updates are staged, then user-applied (issue #1606)

The everyday install is isolated from development: agents and dev
scripts must never kill, restart, overwrite or re-stage the running
managed app without explicit user permission. The update flow is
therefore two-phase:

- **Stage** — `lifecycle/update.sh [tag]` (or `update.ps1 [-Ref]`, the
  bundled copy inside the installed app, or the Settings "Prepare in
  background" button) downloads and verifies the release artifact into
  its own `releases/<tag>/` payload dir and records `$STATE_DIR/pending`.
  It never quits the running app, never touches the apps dir and never
  flips `current`/`previous`, so it is safe to run while hoxay is in use.
- **Apply** — `lifecycle/update.sh --apply` (or `update.ps1 -Apply`, or
  the Settings "Update & restart" button) is the explicit "update &
  restart" consent: it quits the running app, stages the pending build,
  flips `current`/`previous` (rollback still restores the superseded
  release) and relaunches only if the app was running. herdr sessions,
  panes and agent state are untouched — they live in herdr, not in the
  app.

Direct `install.sh`/`rollback.sh` (and the `.ps1` twins) refuse to
disturb a running managed app unless given `--allow-restart` /
`-AllowRestart` (or `HOXAY_ALLOW_RESTART=1`); that flag is the consent
escape hatch and must not be passed on the user's behalf.
`bun run update -- check|status` reports the installed release, the
latest stable tag and any staged pending update (dev checkouts only —
installed apps use the GUI Settings surface).

## Telling the profiles apart

- Process: `pgrep -fl hoxay` shows the Electron binary (stable:
  `~/Applications/hoxay.app`, dev: `electron .` from the worktree).
- Ports: only the dev profile listens — bridge `:4738`, Vite `:5737`.
- Profile: `HERDR_T3_PROFILE=dev` marks dev Electron runs; diagnostics
  land in the app's userData log dir.

## Failure modes

- The dev GUI shows "Reconnecting…" forever: the bridge on 4738 is down or
  `HERDR_T3_PORT` does not match `PORT`.
- A stable update must not run while its app is running; the lifecycle
  stages the new release first and only `update --apply` quits the app
  and swaps in the staged build — and only on the user's explicit
  choice. A failed update keeps the previous build runnable (rollback).
