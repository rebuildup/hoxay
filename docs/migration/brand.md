# Brand migration plan — herdr-t3 → hoxay (issue #659)

Canonical migration plan for the v0.8.0 hoxay brand release. Decision
record: [ADR-0038](../adr/ADR-0038.md). Brand canon:
[docs/brand/guide.md](../brand/guide.md) (#490 / PR #491). Plugin-side
precedent: `rebuildup/hoxay-plugins` ADR-0034 (executed).

v0.7.0 formal release is the boundary. This plan covers the **name**
change only; removing the herdr dependency is the #233 GPUI program
(`docs/migration/gpui-policy.md`, readiness gate READY-PENDING-RC)
and continues in parallel without being blocked or delayed by branding.

## 1. Identifier inventory and fate

Audit of `release-0-8-0` @ planning time. Three layers per ADR-0038.

### Product brand — rename to hoxay

| Surface | Current | Target |
| --- | --- | --- |
| GitHub repo | `rebuildup/herdr-t3` | maintainer-selected hoxay name (approval-gated, §5) |
| `package.json` `build.productName` | `herdr-t3` | `hoxay` |
| `package.json` `name` / `description` / `repository` | `herdr-t3` / herdr-t3 description / herdr-t3 URL | `hoxay` / hoxay description / new repo URL |
| Window title (`web/desktop/main.ts`) | `herdr-t3` | `hoxay` |
| macOS `.app` / Windows shortcut & install dir display names | derive from `productName` | `hoxay` |
| OS icons | already generated from hoxay master (`docs/brand/icons/icon.*`, `docs/brand/icon-manifest.json`) | verify provenance at RC |
| README / AGENTS.md §1 / living docs voice | herdr-t3 | hoxay (history in ADRs/evidence unchanged) |

### Stable technical identifiers — preserve

| Identifier | Where | Why preserved |
| --- | --- | --- |
| localStorage keys `herdr-t3:*` | `web/src/lib/prefs/settings.ts`, `AppShell.tsx`, `contextCardStore.ts`, `rightPanelStore.ts`, `agentOrganizeStore.ts`, `theme.ts`, `detailsCardItems.ts`, `uiObserve.ts`, `toast.tsx` | persisted user settings; renaming orphans state |
| IPC channels `herdr-t3:*` | `web/desktop/main.ts`, `web/desktop/preload.cjs`, renderer callers | internal wire contract between main/preload/renderer |
| Env vars `HERDR_T3_*` | `web/desktop/`, `web/server/`, `quality/harness/` (~20 vars: PORT, DEV_URL, PROFILE, COMMIT, MEMORY_LIMIT_MB, PLUGIN_MAX_CONCURRENT, FIXTURE, …) | dev/test/ops contract; fixtures and CI depend on them |
| oxlint namespace `herdr-t3/*` | `.oxlintrc.json`, `quality/lint-plugin/index.ts` meta name | lint rule IDs referenced across `web/src/` suppressions |
| plugin IDs `rebuildup.<name>` | `plugin_call` targets, `web/server/plugins/host.ts` | wire identifiers owned by hoxay-plugins ADR-0034 |
| contract names `herdr-plugins.<name>/vN` | `docs/migration/contracts/`, pin provenance | plugin-emitted contract names; unchanged by repo rename |
| machine state `…/state/herdr/client/*` | `web/server/machine/registry.ts` `stateDir()` | herdr-owned state path shared with the runtime |
| SSH control dir `~/.cache/herdr-t3/ssh` (win: `%LOCALAPPDATA%\herdr-t3\ssh`) | `web/server/machine/ssh.ts` `controlDir()` | persisted ControlMaster socket dir; transient but renaming orphans live sockets for zero benefit |
| diagnostics log `herdr-t3.log` | `web/desktop/diagnostics.ts` | file name inside userData; tooling-stable, cosmetic only |
| Cargo crates `herdr-bridge`, `herdr-ui` | `crates/` | internal names reflecting herdr runtime coupling; revisit at native boundary |
| `appId` `com.github.rebuildup.herdr-t3` | `package.json` `build` | preserves NSIS/macOS upgrade identity (§4) |

### Runtime infrastructure (herdr-owned) — untouched

`herdr` binary resolution, `herdr.sock` / Windows named pipe,
`HERDR_*` env contract, pane/agent/socket APIs, plugin manifest spec.

## 2. User-data continuity (non-destructive path)

Electron derives `userData` from `productName`; renaming it without a
bridge orphans `~/Library/Application Support/herdr-t3` (macOS) /
`%APPDATA%\herdr-t3` (Windows) contents — settings, theme, sidebar,
panel state, `bridge-status.json`, `memory-history.jsonl`, logs.

**Decision (ADR-0038 §2): copy-forward migration.**

- On first launch under `productName: hoxay`, if legacy userData
  `herdr-t3` exists and `hoxay` does not, copy the directory once, then
  continue. Legacy directory is retained untouched (rollback path).
- localStorage keys are unchanged, so the copied profile works as-is;
  no key migration.
- Dev profile: `herdr-t3-dev` → `hoxay-dev` under the same rule.
- Verification: persistence-compat coverage extended to assert the
  copy-forward path; RC leg tests a real v0.7.0 → v0.8.0 upgrade on
  both OS.

Rejected alternative: pin `userData` to the legacy directory name
forever — leaks the old brand into paths and complicates the GPUI
native boundary for no user benefit.

## 3. Workstreams → issues

| # | Workstream | Depends on |
| --- | --- | --- |
| W1 | This plan + ADR-0038 (ticket PR → `release-0-8-0`) | — |
| W2 | Product surface rename sweep (productName, window title, package.json, README/AGENTS/living docs) | W1 |
| W3 | Distribution identity: userData copy-forward, artifact/bundle names, appId kept, both-OS packaged verification | W1, W2 |
| W4 | Identifier preservation audit: assert `herdr-t3:*` storage/IPC/env/oxlint namespaces intentionally unchanged; extend persistence-compat tests | W1 |
| W5 | Repo rename execution `rebuildup/herdr-t3` → `rebuildup/hoxay` — **done 2026-11-29** (#664) | W2–W4 landed; maintainer approval at execution |
| W6 | v0.8.0 RC acceptance leg: fresh install + v0.7.0 upgrade (settings/session continuity), both OS, icon provenance, #640 harness re-measurement aggregated at RC | all above |

W2–W4 are independent ticket PRs and may proceed in parallel with the
ongoing GPUI/perf work. W5 and the `release-0-8-0 -> main` merge are
explicit-approval boundaries.

## 4. Repo rename — executed 2026-11-29 (#664)

Target name decided by maintainer (2026-11-29): **`rebuildup/hoxay`**,
matching the `rebuildup/hoxay-plugins` sibling. Rename executed under
explicit maintainer approval after W2–W4 landed (PRs #671/#672/#673).

Pre-execution audit results:

- `uses:` self-references: none — `ci.yml` / `release-path.yml` use
  external actions only.
- Sibling repos referencing `rebuildup/herdr-t3` (code search):
  `rebuildup/pc-setup` (`components/herdr-t3/` install component —
  artifact names `hoxay.app`/install paths must follow), `rebuildup/
  hoxay-plugins` (living docs product references; wire IDs unchanged),
  `rebuildup/my-web-2026` (portfolio listing; verification snapshots are
  historical). `dotfiles`, `homebrew-tap`, `aude-skills`,
  `design-skills`, `skill-graph`: no references.
- Local clones: all `~/work/herdr-t3*` clones and `/private/tmp/wt-sync`
  remotes repointed to `rebuildup/hoxay.git`.
- GitHub rename guarantees (per hoxay-plugins ADR-0034 §3): web UI,
  Issues/PRs/Releases/assets, git and REST API all redirect from the
  old name. Verified post-rename: #659/#664 resolve, remote fetch works.
- Policy: `rebuildup/herdr-t3` stays reserved forever; never reused.

## 5. Explicit boundaries

- Repo rename and `release-* -> main` merges require explicit maintainer
  authorization (AGENTS.md §6; org ADR-0027 release-class boundary).
  Repo rename executed 2026-11-29 (#664); `release-0-8-0 -> main` (PR
  #658) remains gated.
- CLI name (`hxy`), wordmark, trademark/domain/package clearance stay
  in #517 — out of v0.8.0 scope.
- No plugin ID / contract / persisted-key / env / IPC / crate rename in
  this release (ADR-0038 §5). Retirement of internal identifiers is
  governed by §6 below, not by this release.
- herdr compatibility is fully preserved; the TUI comparison verdict
  (#640) is re-measured on the v0.8.0 RC, not assumed.

## 6. Phased identifier retirement (post-v0.8.0 policy)

The brand migration deliberately keeps two classes of `herdr-t3`
identifiers. They are **not** permanent: each retires only inside the
boundary that owns it, under the standing dual-implementation rules of
`docs/migration/gpui-policy.md`, with its own ticket and evidence.

### 6.1 Compatibility-pinned — retire only with a dual-accept migration

These are consumed outside this repository's release boundary; changing
them breaks existing installs or external callers without a migration
path:

| Identifier | Consumers | Retirement condition |
| --- | --- | --- |
| localStorage keys `herdr-t3:*` | every existing userData profile | a key-migration (read-old/write-new or copy-forward) shipped and verified on real profiles |
| legacy userData dirs `herdr-t3`/`herdr-t3-dev` | rollback path for v0.8.0 upgrades | after the copy-forward window closes (define at RC; likely several releases) |
| machine state `…/state/herdr/client/*` | herdr runtime itself | never — herdr-owned path |
| plugin IDs `rebuildup.*`, contract names `herdr-plugins.*/vN` | hoxay-plugins wire contract | only via a new contract revision with dual-accept (hoxay-plugins ADR-0034 §4) |
| `appId` `com.github.rebuildup.herdr-t3` | OS install/upgrade registry | at the native/GPUI distribution boundary, with an uninstall/migrate story (separate ADR) |
| SSH control dir `~/.cache/herdr-t3/ssh` | live ControlMaster sockets | opportunistic; may move to `hoxay` once v0.8.0 stabilizes (sockets are transient) |

### 6.2 Internal — retirable inside their owning boundary

These have no external contract; they may be renamed when the owning
subsystem is replaced or when a ticket justifies the churn:

| Identifier | Owner boundary | Natural retirement point |
| --- | --- | --- |
| IPC channels `herdr-t3:*` | Electron main↔preload↔renderer (shipped together) | GPUI/Electron-removal boundary — the whole channel set is replaced anyway |
| env vars `HERDR_T3_*` | dev/test/ops contract | alias-then-rename with deprecation window, or fold into the native host's config |
| oxlint `herdr-t3/*` rule namespace | repo-internal lint | any ticket; suppression comments update mechanically |
| harness `format: "herdr-t3/*"` ids | internal scenario/evidence formats | keep readable for recorded evidence; new formats may use `hoxay/*` with adapter tolerance |
| Cargo crates `herdr-bridge`, `herdr-ui` | Rust workspace internals | native boundary rename (`hoxay-*`) is cosmetic and optional |
| diagnostics log `herdr-t3.log`, dev userData naming residue | desktop | cosmetic; fold into the owning boundary's cleanup |

Rules for any retirement: never in a brand-only release; preserve
read-compat for persisted data unless a migration ships in the same
change; record the decision in an ADR when it crosses a release
boundary.
