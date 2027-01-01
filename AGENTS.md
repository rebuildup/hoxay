# AGENTS.md — hoxay root agent contract (formerly herdr-t3)

This is the always-on contract for AI agents working on `hoxay`
(`rebuildup/hoxay`, renamed from `rebuildup/herdr-t3` per #664).
The product brand is **hoxay** (see `docs/brand/guide.md`, ADR-0038);
persisted and wire identifiers intentionally keep `herdr-t3`/`herdr-plugins`
names — do not "fix" them.

The repository follows the `rebuildup/aude-skills` release-driven operating
model. Keep this root contract project-specific; do not copy the complete
upstream initialization prompt here.

## 1. Project identity

- `hoxay` (formerly `herdr-t3`) is a personal GUI client for [herdr](https://github.com/herdrdev/herdr),
  the terminal multiplexer. It renders herdr workspaces, tabs and panes with the
  T3 Code design system.
- herdr owns every pty, scrollback and agent state. This repository is only a
  bridge plus a client; it never owns sessions, providers, or orchestration.
- Targets: **macOS and Windows 11**. Linux keeps using the herdr TUI; no Linux
  GUI package is shipped.
- Public repository. License: MIT. Canonical remote:
  `https://github.com/rebuildup/hoxay.git` (the old
  `rebuildup/herdr-t3` name redirects and stays reserved).
- Source code, commit messages: **English**.
- Internal development docs, Issues, PRs, reviews: **Japanese** is preferred.
- hoxay is not affiliated with T3 Tools Inc. or the Ovis project. T3 Code
  and Ovis derived material is credited in `THIRD_PARTY_NOTICES.md`; keep those
  notices intact when vendoring or adapting.

## 2. Canonical documentation hierarchy

1. accepted repository ADRs and this root contract
2. executable implementation and tests
3. `docs/` guides
4. current official vendor documentation (herdr, T3 Code, Base UI, Tailwind)
5. current machine state as evidence, not authority

## 3. Bridge invariants (do not regress)

These rules are inherited from the proven Ovis bridge semantics; each one is a
real failure mode, not a style preference.

- **One herdr RPC connection per call.** herdr closes the socket after each
  answer. Only `events.subscribe` stays open; a second subscribe on it is
  ignored, so reopen with the full subscription set.
- **`pane.process_info` takes `pane_id`, not `target`.** With `target`, herdr
  silently answers for the focused pane.
- **Never rebuild an attached terminal from `pane.read`.** The attach stream
  is the truth. `pane.read` is only for panes that cannot be attached (mirrored
  panes on hosts without a PTY bridge). Never assume a pty exists.
- **Nothing the user typed is sent automatically after a disconnect.** Input
  waits in a draft until the user sends or discards it.
- **Prompt answers go through `agent.prompt` / the prompt-answer API**, never
  guessed digit keys.
- **hoxay ensures but never owns the local herdr server** (ADR-0039,
  #719): when the local socket is absent, the host may spawn
  `herdr server` detached and retry connect with a bounded deadline;
  it never stops the server on exit, never double-starts, and respects
  `HERDR_SOCKET`/named-session resolution. Remote machines keep their
  existing connect semantics.
- On Windows, `herdr.sock` is a marker file; the server listens on a named pipe
  `\\.\pipe\<same path>`.
- Tests never touch the user's live herdr session: they use an isolated test
  session (`HERDR_TEST_SESSION`-style isolation; refuse the default socket when
  a test env var is set).
- A hoxay server an agent starts for someone to open binds to this
  PC's Tailscale address, never `0.0.0.0`. For local development bind
  `127.0.0.1`.

### Installed-app isolation (issue #1606)

- Agents and dev scripts must **never** kill, restart, overwrite or
  re-stage the user's running managed install (`~/Applications/hoxay.app`
  on macOS, the selected release under
  `%LOCALAPPDATA%\Programs\hoxay` on Windows) without explicit
  user permission — including via the hoxay-owned `lifecycle/`
  `install.sh`/`install.ps1`, `update.sh`/`update.ps1`,
  `rollback.sh`/`rollback.ps1` (repo copies or the bundle-bundled
  `hoxay-lifecycle`/`./lifecycle` copies), the pc-setup adapter's
  `hoxay/lifecycle` scripts, or `bun scripts/update/hoxay.ts apply`.
- Development and verification use isolated builds and bundles only
  (`native-dist.noindex/`, the dev Electron profile, isolated herdr
  sessions, `HOXAY_STATE_DIR`/`HOXAY_APPS_DIR`/`HOXAY_LIFECYCLE_ISOLATED`
  overrides for lifecycle contract runs). The managed app is replaced
  solely through the user-driven staged update flow: `update.sh [tag]` /
  `update.ps1 [-Ref]` stages a new release quietly in the background;
  `update.sh --apply` / `update.ps1 -Apply` is the explicit "update &
  restart" consent that swaps the payload and relaunches.
  `--allow-restart` / `HOXAY_ALLOW_RESTART=1` is the consent escape
  hatch for direct install/rollback runs and must not be passed on the
  user's behalf.
- Updates preserve running herdr sessions (they live in herdr, not in
  the app process) and keep the superseded release on disk so
  `rollback.sh`/`rollback.ps1` restores it without a rebuild.

## 4. UI / design invariants

- The Pen document `docs/design/mockups/hoxay-shell.pen` is the canonical
  visual/structural/information-placement target for the CPUI product
  (ADR-0043, #1309): its Variables, Components and Panels nodes are
  normative, mapped in `docs/design/cpui/pen-canonical.md`. Approximate
  "Pen-style" rendering is a defect. T3 Code's real implementation
  (`web/src/components/ui/`, `web/src/index.css`, `docs/design/`) remains the
  reference for states Pen does not cover and for ported-primitive
  rationale; the Electron `web/src/` tree remains the semantic/behavioral
  contract where Pen is silent. Approximate "T3-style" CSS is a defect.
- Controls come from `web/src/components/ui`; do not restyle raw
  `<button>/<input>/<select>/<textarea>` into controls a primitive provides.
- Theme-only rules use `@variant dark` / `@variant light`, not `.dark`
  selectors. No `style={{}}` for static values a class covers.
- The terminal surface is a real terminal (libghostty-vt via
  `GhosttySession`, ADR-0007), visually distinct from
  chat/conversation surfaces. Do not fabricate conversation, tool-call, or
  thread data herdr does not provide; do not force herdr panes into T3's
  Thread model.
- Screenshots and visual comparisons come from a test/demo session, never the
  user's live herdr session.

## 5. Scope boundary (current release)

In scope: workspace/tab/pane list & operations, attach & terminal I/O, agent
status display, reconnect without killing herdr sessions, macOS + Windows 11
distribution via hoxay-owned release artifacts and the `lifecycle/`
scripts (rebuildup/hoxay#1664); `rebuildup/pc-setup` remains an optional
external adapter for source-build flavors and pre-migration managed
installs.

Out of scope (do not implement without an ADR and a top-level Issue):
Worktrunk UI, Infisical integration, Agent Router settings UI, new provider
execution, thread/checkpoint lifecycle ownership, mobile apps, cloud sync,
changes to dotfiles/herdr/Agent Router/Worktrunk. T3 Code features that do
not conflict with the herdr boundary are in scope per ADR-0009 and the
parity inventory in `docs/design/parity/t3.md` (issue #188). Consuming
published `hoxay-plugins` contracts through the ADR-0011 boundary
(`plugin_list`/`plugin_call`) is in scope; direct CLI implementations must
not duplicate plugin-owned capabilities.

GPUI staged-migration program (issue #233, ADR-0013): contract,
verification, CI and readiness groundwork is in scope; product porting to
Rust/GPUI requires the readiness gate in `docs/migration/gpui-policy.md`
and starts only via a dedicated ticket after it passes.

CPUI migration program (issue #908, ADR-0041): CPUI is the target native
UI foundation; GPUI (`crates/herdr-ui`) stays the shipping native canonical
path until CPUI surfaces pass the same equivalence evidence. New GPUI-only
UI port tickets pause once the #908 slices land; framework-independent
bridge/terminal/protocol work continues normally.

#908's 2026-12-04 revision governs CPUI execution: L1b is **not
established** until #1015 re-accepts the product shell — now measured
against the Pen visual canonical (ADR-0043) on top of the existing
semantic contract, not against the old Electron appearance.
Build the final sidebar/list, workspace header/tab strip, multi-pane canvas
and dock/overlay/resize structure with formal lower components, not substitute
UI. Preserve #1006 WIP and quarantine. Plugin surfaces remain frozen by
default. Under #1789 only the five operations listed in
`docs/migration/layer-gates.md` may proceed as individual tickets; missing
lower dependencies may be fixed in parallel. This does not restart #1006,
accept a layer or authorize other operations in the same file.
`docs/migration/cpui/layer-state.json` governs layer acceptance separately.
Ordinary L0–L1d/foundation changes need no per-hunk approvals.

## 6. Delivery workflow

Follow `organization/profiles/release-driven-solo.md`:

- one top-level GitHub Issue -> branch named only by the Issue number -> one
  ticket PR
- independent ticket PRs target the current `release-x-y-z` branch
- Keep feature implementation separate from scope rules, grants and review
  evidence. An independent reviewer must verify each issue, operation,
  dependency and exact product PR/head before a gate-only PR installs
  assignments (one batch is fine). Move withdrawn PR numbers to
  `revokedPrs`; never silently drop them. Keep unverified product PRs in Draft.
- `release-* -> main` merges wait for explicit maintainer authorization
- merge commits only; no squash/rebase merges
- a ticket PR that passes the quality gates lands on its target release
  branch without waiting for further authorization; ticket-merge authority
  never extends to `release-* -> main`
- everything written to git/GitHub is in English; Issues/PRs may be Japanese

## 7. Quality gates

- `./scripts/ci.sh` is the fast gate (install, typecheck, unit tests, lint
  basics). Run it before pushing.
- `bun test` covers `web/server/`, `web/shared/` and `shared/` unit tests.
- Run `bun test scripts/scope` for scope changes. `cpui-scope` uses the
  current release base's checker and feature grants, including on recheck.
  Before integration verify the verdict's base/head, review shared files
  for scope and confirm the grant is still current. Release-to-main is
  outside this ticket check; it still needs explicit authorization.
- UI changes need visual verification against the T3 reference before release
  candidate review; see `docs/design/`.

## 8. Project-local skills

Skills reconciled from `rebuildup/aude-skills` live in `.agents/skills/`
(`.claude/skills/` symlinks them for Claude Code) with `skills-lock.json` as
freshness metadata. Do not hand-edit upstream-managed Skill bodies; record
project-specific refinements in this file, ADRs, or `docs/`. Update via
`bunx skills update -p -y`.

Design-domain skills come from `rebuildup/design-skills` (pinned in
`docs/upstream.md`); do not install the pack wholesale. Adopted capabilities:

- `design-discipline` — upstream design foundation before creating or
  substantially restructuring a 2D visual artifact or UI (meaning
  reconstruction, media selection, spatial composition).
- `design-intent` — fixing visual direction / brief when it is genuinely
  unresolved or must stay consistent across the project.
- `composition-review` — auditing a finished screen/page as a whole against
  general composition principles (hierarchy, grouping, whitespace, balance).
- `visual-review` — screenshot-driven review of rendered UI (regression,
  coherence, first encounter). Currently a **trial** adoption pending the
  upstream `watch` status; use it for UI-change visual verification and feed
  results back before treating it as the default reviewer.

`functional-aesthetics-review` and `motion-system` remain upstream `watch`
candidates and are intentionally not installed.
