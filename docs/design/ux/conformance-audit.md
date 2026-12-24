# T3 Code design-system conformance audit (issue #407)

> **Status note (ADR-0043, #1309):** point-in-time audit of the
> Electron/web leg against T3. Its lint/primitive findings still apply
> to `src/`; for the CPUI product the visual canonical is the Pen
> document (`../cpui/pen-canonical.md`), and T3-derived appearance
> targets below are superseded where Pen defines the state.

Audit of hoxay's UI against the pinned T3 Code upstream
(`9cc4018c75ff4c61be8e86a6391d49a6c2d79830`, see `docs/upstream.md`),
covering why the previous lint PASS did not demonstrate conformance, what
the canonical rules actually are, and the per-surface violation inventory
that issues #409–#411 must resolve.

The post-audit anti-case loop (known undesirable outcomes, root causes,
and their mechanical rejection) is tracked in `anti-cases.md`; new
findings are appended there, not here.

Primary sources audited:

- `t3code/AGENTS.md` — Taste / "Hit every surface" / Verifying
- `t3code/docs/internals/web-ui.md` — Primitives / Styles / Composition /
  React Compiler
- `t3code/vite.config.ts` — oxlint plugin set, `oxlint-plugin-t3code`
  (~40 rules), `@shadcn/lint` configuration and per-area overrides
- `t3code/apps/web/src/components/ui/` — 58 primitive files
- `t3code/apps/web/src/components/` feature screens — `RightPanelTabs`,
  `ChatRightPanel`, settings screens, `threadDetailsPanelStyles.ts`,
  `ComposerBanner*` composition reference

## 1. Why the old lint PASS was not evidence of conformance

The pre-#407 `.oxlintrc.json` enforced five shadcn rules plus four
`herdr-t3/*` rules and nothing else (`categories.correctness: "off"`).
Each layer had a specific hole:

| Hole | Effect |
| --- | --- |
| `categories.correctness: "off"` | Every React correctness rule (purity, refs, set-state-in-effect, exhaustive deps, hooks) was silently disabled. T3 runs these as errors on `apps/web/src`. |
| `shadcn/no-arbitrary-values: "error"` **without** T3's `allow` list | T3 allows `layout`/`transition` categories plus named literals. herdr flagged even token-var geometry, which forced… |
| …the `web/src/shell**` + 2-file blanket exemption (issue #83, ADR-0008) | All app-shell code — `RightPanel`, `WorkspaceHeader`, `WorkspaceSidebar`, `PaneContextCard`, `SettingsModal` — escaped `no-arbitrary-values` entirely, hiding real violations (`text-[13px]`, `text-[9px]`, `text-[11px]`). |
| `-[var(--token)]` bracket syntax instead of T3's `-(--token)` shorthand | T3 writes `px-(--sidebar-row-content-inset)`; the shadcn rule accepts the shorthand as a token reference. herdr's bracket form reads as an arbitrary value, which is what made the exemption seem necessary. |
| No `t3code/*` plugin rules ported | `no-raw-resize-observer` (observeResize exists but was unenforced), `no-unreasoned-state-sync`, `no-outset-state-indicators`, `require-centered-scroll-gutter` etc. were absent. |
| No React Compiler / coverage test | T3 requires every file under `apps/web/src` to compile and bans manual memoization. herdr does not run the compiler; this is a documented non-goal for now (see §5). |
| No i18n enforcement | T3's `no-untranslated-copy` is N/A — hoxay ships English-only UI. |
| Lint scope is JSX-only | Class-string modules (`*.ts` style files) are not scanned. T3 uses this deliberately (`threadDetailsPanelStyles.ts`); herdr's `paneContextCardStyles.ts` now follows the same pattern. |

Net effect: lint verified *token hygiene on `web/src/components**` only*,
while the surfaces themselves — bespoke section trees, flattened type
hierarchy, ad-hoc empty/loading states — were never measured against
composition, density, or typography rules because no lint can express
them. Conformance for those is a review property, recorded per surface
in §3 and gated by the RC visual evaluation (issue #413).

## 2. Canonical rules now enforced

`.oxlintrc.json` was re-baselined to mirror `t3code/vite.config.ts`:

- `categories`: `correctness`/`suspicious`/`perf` = `"warn"` (was `off`).
  This surfaces `react(set-state-in-effect)`,
  `react(exhaustive-effect-dependencies)`, `react(no-array-index-key)`,
  `eslint(no-unused-vars)` etc. as warnings. Promotion to `error` is
  deferred until the surface rewrites clear the current violations —
  T3 promotes the same rules to error on `apps/web/src`.
- `shadcn/no-arbitrary-values` now carries T3's `allow` list verbatim
  (`layout`, `transition`, and the named literals). The `web/src/shell**`
  exemption is **removed**; token-var geometry is written in T3's
  `-(--token)` shorthand, which the rule accepts.
- New ported rule `herdr-t3/no-raw-resize-observer` (verbatim port of
  `t3code/no-raw-resize-observer`): raw `new ResizeObserver` is an error
  outside `web/src/lib/ghostty/**` (framework-free engine) and
  `web/src/lib/desktop/resize.ts` itself.
- Trivial `eslint(no-unused-vars)` violations fixed; the remaining
  warnings are the honest backlog for #409–#411.

### Deliberately not ported (documented decisions)

- `t3code/no-unreasoned-state-sync` — reports *every* effect hook and
  its message assumes T3's atom/effect-fn architecture. herdr's data
  flow (bridge snapshots + `useSyncExternalStore`) differs; porting the
  message and scoping is a separate decision. `web/src/components/ui/
  middle-truncate.tsx` already carries a suppression comment citing the
  upstream rule name.
- `t3code/no-manual-memo`, `no-hookless-use-function`,
  `reactCompilerCoverage.test.ts` — require the React Compiler, which
  hoxay does not run. Revisit if the compiler is adopted.
- `t3code/no-untranslated-copy`, i18n checks — English-only product.
- T3-only domain rules (`no-rpc-permission-bypass`, `no-em-dash-copy`,
  provider/mobile rules) — no herdr counterpart.

## 3. Per-surface violation inventory

Signals measured on `release-0-6-0` after the #407 lint re-baseline.
"Type flattening" = body text rendered almost entirely at `text-2xs`
(11px, T3's metadata size), collapsing the sm/xs/2xs hierarchy T3
feature screens use. Counts are `useState`+`useEffect` occurrences —
a proxy for monolithic local state vs T3's store/atom decomposition.

| Surface | Lines | Local components | state+effects | text-2xs share | Known structural issues |
| --- | --- | --- | --- | --- | --- |
| `CheckpointsSurface.tsx` | 2331 → 2339 | ~36 | 70 | 66/75 | **#409 done**: re-composed on the shared surface module (`SurfaceDetailsSection`/`SurfaceEmpty`/`SurfaceLoadingRows`/`SurfaceNote`/`MutationFeedback`); forms lost bespoke card chrome; all honest-state rules kept |
| `GitSurface.tsx` | 2024 → 2070 | ~34 | 73 | 38/49 | **#409 done**: same shared-module composition; diff-scope control is `ToggleGroup variant="segmented"`; PR/forge section uses `SurfaceDetailsSection`+`SurfaceEmpty`; index-key warnings remain (pre-existing data shape) |
| `UsageSurface.tsx` | ~1090 | — | ~14 | 4/47 | **rewritten (#410)**: SurfaceSection/Group/Row composition, T3 UsagePage table markup, Skeleton rows, Alert errors, quota window bars |
| `ProjectScriptsSurface.tsx` | ~1010 | — | ~28 | 0 | **rewritten (#410)**: grouped project/script/run rows, row-level empty/error states, toast mutation feedback |
| `ProjectsSurface.tsx` | ~880 | — | ~30 | 0 | **rewritten (#410)**: settings-family sections/groups/rows, toast mutation feedback |
| `RightPanel.tsx` (chrome) | 595 | — | — | — | tab strip lacks `ownsDesktopTitleBar` semantics → issue #408 |
| `AutomationsSurface.tsx` | 594 | — | 17 | 13/17 | set-state-in-effect ×2 |
| `ConversationsSurface.tsx` | 574 | — | 20 | 16/20 | — |
| `WorktreesSurface.tsx` | 335 | — | 11 | 10/16 | smallest; closest to conformant |

Post-#411 state (this branch): the four #411 surfaces are rewritten —
`AutomationsSurface`, `ConversationsSurface`, `WorktreesSurface` compose
the shared `surfaceLayout.tsx` module (`SurfacePanelHeader`/
`SurfaceNote`/`SurfaceLoadingRows`/`SurfaceEmpty`), `ui/alert.tsx`
(ported verbatim, shared with #410) and `ui/skeleton.tsx`; mutation
feedback moved to `pushNotice` toasts (T3 `toastManager` pattern);
fetch state is keyed by request identity so workspace/machine switches
no longer reset state synchronously inside effects (the
`set-state-in-effect` warnings are resolved, not suppressed). Task and
session titles sit at `text-sm font-medium` with `text-2xs` metadata
lines, matching T3 `ThreadAutomationsPanel`. `RightPanel` chrome now
implements T3 `ownsDesktopTitleBar` (inline-on-Electron drag region +
`wco:` native-controls inset + no-drag children + fixed controls
strip), T3 `RightPanelTab` `h-6 text-xs` density, the
`RightPanelResizeHandle` coarse-pointer grab area, and the T3
`RightPanelEmptyState` "Open a surface" launcher — reachable because
closing the last tab now keeps the panel open (`setPanelOpen` no longer
drops the open flag on an empty surface list).

Cross-cutting findings:

- **Composition**: every surface defines its own section header, row,
  empty and loading treatments. T3 composes `Empty*`/`Skeleton`/
  `ComposerBanner`-style slots; `ui/empty.tsx` and `ui/skeleton.tsx`
  were ported verbatim in #407 for the rewrites. The workspace canvas
  session states now compose `Empty*` too (issue #421,
  `info-architecture.md` §10); the remaining bespoke empty/loading
  treatments live in the #409–#411 surfaces below.
- **Type hierarchy**: `text-2xs` dominates body copy (e.g. UsageSurface
  52/54 text classes). T3 reserves 2xs for metadata/badges; primary
  content is `text-sm`, secondary `text-xs`.
- **State**: surfaces carry dozens of `useState`/`useEffect` pairs;
  `react(set-state-in-effect)` warnings cluster in Projects,
  ProjectScripts, Automations, Conversations, Git, Checkpoints.
- **Missing primitives** (vs T3's 58): `empty`, `skeleton` now ported.
  `alert` was ported verbatim for #410 (`ui/alert.tsx`; the `glass`
  surface variant is unused — `alert-glass` is not in the theme).
  `table` was **not** ported: T3's own UsagePage breakdown tables use
  raw `<table>` markup (`text-sm` body, `text-xs` muted header rule,
  `tabular-nums`), which #410 mirrors; port `ui/table.tsx` only if a
  surface needs the primitive's default styling. Still absent and
  needed by #409/#411 as discovered: `checkbox` (Git allow-empty,
  settings), `collapsible` (long sections), `anchoredCopyToast` (copy
  feedback). `toast` itself was ported for #428 (`ui/toast.tsx` +
  `toast.logic.ts`, minus thread scoping/i18n/anchored variant).
  Port on demand from the pinned upstream, verbatim.
- **Surface composition** (#410, consolidated post-#411):
  `web/src/components/plugins/surfaceLayout.tsx` is the single shared
  composition module — it carries both the panel-density analog of
  T3's `settingsLayout.tsx` (`SurfaceSection`/`SurfacePanelHeader`/
  `SurfaceGroup`/`SurfaceRow`/`SurfaceLoadingRow`/`SurfaceSkeletonRows`)
  and the details/inline-density treatments (`SurfaceDetailsSection`/
  `SurfaceGroupHeader`/`SurfaceNote`/`SurfaceEmpty`/
  `SurfaceLoadingRows`/`MutationFeedback`). The #409 `surfaceParts.tsx`
  and #411 `surfacePanel.tsx` helpers were merged into it; the two
  `SurfaceSection` variants differed meaningfully (bordered muted
  `text-2xs` heading vs `text-sm` titled section) and now live under
  distinct names.
- **Internal information**: surfaces print raw plugin codes/IDs in
  places T3 would route through Details/Copy affordances — verify per
  surface during rewrite (info-architecture.md §5).

## 4. Conformance criteria for #409–#411

Each surface rewrite must demonstrate, against the pinned T3
counterpart screen:

1. Primitives only: controls from `web/src/components/ui/`; no restyled raw
   controls; class strings for repeated treatments live in a `.ts`
   styles module (T3's `threadDetailsPanelStyles.ts` pattern) or a
   shared component variant — not copy-pasted per surface.
2. Type hierarchy: `text-sm` primary, `text-xs` secondary,
   `text-2xs`/`3xs`/`4xs` metadata only. No flattened all-2xs bodies.
3. Empty/loading/error states use `Empty*`/`Skeleton` primitives, not
   bespoke markup.
4. Token-var geometry in `-(--token)` shorthand; arbitrary values only
   via the lint `allow` list.
5. Effects minimized; remaining `set-state-in-effect` /
   `exhaustive-effect-dependencies` warnings resolved or suppressed
   with reasons.
6. Feature parity preserved — no capability removal; internal
   diagnostics stay behind existing Details affordances.

## 4a. #409 outcome notes

- The repeated section/empty/loading/note/mutation-feedback
  treatments now live in the shared `surfaceLayout.tsx` module
  (consolidated from the original `surfaceParts.tsx`; the bordered
  `ThreadDetailsSection`-style block is exported as
  `SurfaceDetailsSection` to keep it distinct from the #410
  `SurfaceSection`); `ui/toggle.tsx` +
  `ui/toggle-group.tsx` were ported from the pinned T3 upstream for
  segmented controls.
- Both surfaces now compose `Empty*`/`Skeleton` for every
  empty/loading state and route errors through one `SurfaceNote`
  treatment; primary copy moved to `text-xs`/`text-sm`, `text-2xs`
  remains for ids/timestamps/group badges only.
- Remaining `react(set-state-in-effect)` /
  `exhaustive-effect-dependencies` warnings in these two files are
  pre-existing data-flow patterns (capability probe → load, refresh
  key); they are warnings, not errors, and are left for the #413
  visual-evaluation pass rather than suppressed blindly.

## 5. Verification separation

Local verification per ticket: `tsc --noEmit`, `bun test`, `bun run
lint:ui` (errors must stay zero; warnings trend down), `./scripts/
ci.sh`. Comprehensive visual evaluation — including side-by-side T3
comparison — is deferred to the release-candidate review tracked by
issue #413, per `docs/design/conformance/verification.md`.
