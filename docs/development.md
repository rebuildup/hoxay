# Development vs stable profiles

hoxay ships as an Electron desktop app in both profiles. The Main
process talks to herdr directly (no Bun HTTP/WebSocket bridge in
production); the only always-on Bun server is the development bridge.

| | Development | Stable (pc-setup managed) |
| --- | --- | --- |
| Checkout | your dev worktree | managed clone at a `v*` tag or SHA (pc-setup#220) |
| Launch | `./scripts/dev.sh` (browser) or `bun run desktop:dev` (Electron + Vite) | installed `.app` / Start Menu entry built by `electron-builder` |
| Bridge | `127.0.0.1:4738` (`PORT` override), Vite `:5737` | none — Main connects to herdr directly |
| UI | Vite dev server (HMR) | built `dist/` loaded via `file://` |
| Build | none at launch (Vite transforms on the fly) | `bun run desktop:pack` at install/update only |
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

The stable install is owned by `rebuildup/pc-setup` (issue pc-setup#220):
a managed checkout at a verified tag or pinned SHA, `mise install --locked`
+ `bun install` + `bun run desktop:pack` at install/update time. The
resulting Electron app is staged into `~/Applications` (macOS) or
installed via the NSIS installer (Windows); `current`/`previous` pointers
select the active release and rollback re-stages the previous build.

`desktop:pack` never runs at launch. A failed update leaves the installed
app and the previous release runnable.

### Updates are staged, then user-applied (issue #1606)

The everyday install is isolated from development: agents and dev
scripts must never kill, restart, overwrite or re-stage the running
managed app without explicit user permission. The update flow is
therefore two-phase:

- **Stage** — `lifecycle/update.sh [ref]` (or `update.ps1 [-Ref]`, or
  `bun run update -- stage [--detach]` from this repo) builds the target
  release into its own `releases/<ref>/` dir and records
  `$STATE_DIR/pending`. It never quits the running app, never touches
  the apps dir and never flips `current`/`previous`, so it is safe to
  run while hoxay is in use.
- **Apply** — `lifecycle/update.sh --apply` (or `update.ps1 -Apply`, or
  `bun run update -- apply`) is the explicit "update & restart" consent:
  it quits the running app, stages the pending build, flips
  `current`/`previous` (rollback still restores the superseded release)
  and relaunches only if the app was running. herdr sessions, panes and
  agent state are untouched — they live in herdr, not in the app.

Direct `install.sh`/`rollback.sh` (and the `.ps1` twins) refuse to
disturb a running managed app unless given `--allow-restart` /
`-AllowRestart` (or `HOXAY_ALLOW_RESTART=1`); that flag is the consent
escape hatch and must not be passed on the user's behalf.
`bun run update -- check|status` reports the installed release, the
latest stable tag and any staged pending update.

## Telling the profiles apart

- Process: `pgrep -fl hoxay` shows the Electron binary (stable:
  `~/Applications/hoxay.app`, dev: `electron .` from the worktree).
- Ports: only the dev profile listens — bridge `:4738`, Vite `:5737`.
- Profile: `HERDR_T3_PROFILE=dev` marks dev Electron runs; diagnostics
  land in the app's userData log dir.

## Failure modes

- The dev GUI shows "Reconnecting…" forever: the bridge on 4738 is down or
  `HERDR_T3_PORT` does not match `PORT`.
- A stable update must not run while its app is running; pc-setup stages
  the new release first and only `update --apply` quits the app and
  swaps in the staged build — and only on the user's explicit choice. A
  failed update keeps the previous build runnable (rollback).
