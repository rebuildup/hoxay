<p align="center">
  <img src="docs/brand/icons/icon.png" alt="hoxay icon" width="96" height="96">
</p>
<h1 align="center">hoxay</h1>
<p align="center">
  <strong>The agent development environment.</strong><br>
  A native desktop client for <a href="https://github.com/herdrdev/herdr">herdr</a> —
  workspaces, tabs and panes with real terminals, agent status, and dockable panels,
  for macOS and Windows 11.
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/screenshots/hoxay-dark.webp">
    <img src="docs/brand/screenshots/hoxay-light.webp" alt="hoxay main window: a git diff, test results and an agent session across three panes" width="1200">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/rebuildup/hoxay/releases/latest"><strong>Download hoxay</strong></a>
  &nbsp;·&nbsp; macOS (Apple silicon / Intel) &nbsp;·&nbsp; Windows 11 (x64)
</p>

---

hoxay is a personal GUI client for [herdr](https://github.com/herdrdev/herdr),
the terminal multiplexer that owns every pty, scrollback buffer and agent
session. hoxay renders those sessions as a native desktop app — it never
owns sessions, providers or orchestration itself, so closing the app never
touches your running work.

## What you get

- **Real terminals** — a full terminal surface per pane (Ghostty VT engine):
  scrollback, search, text selection and copy, hyperlinks, wide-character and
  image output where the application provides it.
- **Workspaces, tabs and panes** — herdr's session model mapped onto a
  sidebar + tab strip + canvas layout, with per-workspace agent status at a
  glance.
- **Dockable panels** — git, agent details, sessions, usage, projects,
  worktrees, checkpoints and more open beside the canvas as tabs, per
  workspace.
- **Command palette and settings** — `⌘K` / `Ctrl+K` reaches every action;
  appearance follows the system or pins to light/dark.
- **Local and remote machines** — connect to herdr servers on this machine
  or over your network from the same window.
- **Built-in updates** — the app stages and applies new releases itself;
  the previous version stays on disk for rollback.

<p align="center">
  <img src="docs/brand/screenshots/hoxay-workspaces.webp" alt="hoxay switched to a second workspace showing git history and release-notes output" width="1200">
</p>

## Install

hoxay ships as a ready-to-run app bundle — no git clone,
no Rust or Bun toolchain, no separate bridge server. You do need
[herdr](https://github.com/herdrdev/herdr) installed; on first launch hoxay
starts the local herdr server for you if it is not already running.

The scripts below are the same `lifecycle/` contract the app uses for its
built-in updater. They download the release artifact for your platform,
verify its SHA-256, and place it under `~/Applications` (macOS) or
`%LOCALAPPDATA%\Programs\hoxay` (Windows).

### macOS

```bash
# Fetch the lifecycle scripts, then install. The scripts themselves
# resolve which release to install — fetching them from a tag does not
# pin the product version.
d="$(mktemp -d)" && cd "$d" && \
  curl -fsSLO https://raw.githubusercontent.com/rebuildup/hoxay/refs/tags/v0.10.4/lifecycle/state.sh && \
  curl -fsSLO https://raw.githubusercontent.com/rebuildup/hoxay/refs/tags/v0.10.4/lifecycle/install.sh && \
  bash install.sh
# Latest stable is the default; pin a version: bash install.sh v0.10.4
```

Or download `hoxay-macos-arm64.zip` / `hoxay-macos-x64.zip` from the
[latest release](https://github.com/rebuildup/hoxay/releases/latest),
verify it against `hoxay-SHA256SUMS.txt`, and move `hoxay.app` to
`~/Applications`.

### Windows 11

Download `state.ps1` and `install.ps1` from the
[v0.10.4 tag](https://github.com/rebuildup/hoxay/tree/v0.10.4/lifecycle)
into the same directory and run:

```powershell
.\install.ps1
# Pin a version: .\install.ps1 -Ref v0.10.4
```

`install.ps1` downloads `hoxay-windows-x64.zip` from the release,
verifies it against the published checksums, and installs under
`%LOCALAPPDATA%\Programs\hoxay`.

### Updating and rolling back

- **In the app** — Settings → Update: **Check** asks the release feed
  whether a newer stable exists, **Prepare** downloads and stages it in
  the background, and **Update & restart** is the only step that quits
  the app, swaps the payload and relaunches. The previous release stays
  installed for rollback.
- **From a shell** — `update.sh [tag]` stages a release without
  touching the running app; `update.sh --apply` performs the swap and
  restart (Windows: `update.ps1` / `-Apply`). `rollback.sh` /
  `rollback.ps1` return to the previous release.

## Requirements and known limitations

- **OS**: macOS (Apple silicon and Intel builds are published; the Intel
  build is unverified on real hardware) and Windows 11 x64.
- **herdr**: required — hoxay is a client, not a multiplexer. Local herdr
  sessions auto-start on first connect; remote machines are reached through
  herdr's own transport.
- **Signing**: published builds are ad-hoc signed. macOS may show a
  Gatekeeper prompt on first launch; Windows SmartScreen may warn on first
  run. Developer ID signing and notarization are not yet in place.
- **Known gaps**: OSC 52 clipboard and BEL notifications do not yet work
  end-to-end (upstream herdr delivery path pending). See
  [docs/release-spec.md](docs/release-spec.md) for the current
  platform × backend acceptance matrix.

## Development

Source builds and the browser/Electron fallback client are documented in
[docs/development.md](docs/development.md). The short version:

```bash
mise install && bun install
cargo run -p ui-cpui --bin hoxay-cpui   # the CPUI product
bun run desktop                        # Electron build (Web fallback)
./scripts/ci.sh                        # quality gate
```

Repository layout, ADRs and the migration program are indexed in
[AGENTS.md](AGENTS.md) and [docs/adr-index.md](docs/adr-index.md).

## License and attribution

hoxay is MIT licensed ([LICENSE](LICENSE)). It is built on
[T3 Code](https://github.com/pingdotgg/t3code) (MIT) and informed by
[Ovis](https://github.com/devswha/ovis) (MIT); see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and
[docs/upstream.md](docs/upstream.md) for the full attribution record.
hoxay is an independent project and is not affiliated with T3 Tools Inc.
or the Ovis project.
