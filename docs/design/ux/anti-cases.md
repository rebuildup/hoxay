# Anti-case ledger — design-system quality loop (issue #407)

Canonical ledger of known undesirable UI outcomes ("anti-cases") for the
hoxay design system, per the 2026-11-27 policy revision in #407 and the
application issue #534. Each entry records the case ID, evidence, root
cause, applicable scope, the planned detection method, positive/negative
fixtures, implementation status, and the scope the check does **not**
guarantee.

This file is the SoT for case identity and status. `rules.md` holds the
lint-level rules, `conformance-audit.md` the audit record; neither replaces
this ledger. New anti-cases discovered in review or on-device use are
appended here with the same fields — a finding without a ledger entry is
not tracked.

## Entry schema

| Field | Meaning |
| --- | --- |
| ID | `AC-NNN`, stable, never reused |
| Statement | The undesirable outcome in observable terms |
| Evidence | User report / capture / code location |
| Root cause | Why the outcome happened (mechanism, not symptom) |
| Scope | Where the contract applies |
| Detection | Planned mechanical check (lint rule, AST, type, DOM/geometry test, review) and its honest limits |
| Fixtures | Negative fixture (must be rejected) + positive control (must pass) |
| Status | `open` → `fix+gate landed` → `verified`; `verified` requires both fixtures exercised by the real check |
| Unguaranteed | What this case's check explicitly does not prove |

## Iteration protocol (per #407)

1. Extract the anti-case from real screens, usage, or the T3 reference
   (`9cc4018c75ff`, see `docs/upstream.md`) — describing responsibility,
   state contract, structure, derived dimensions, and operation meaning,
   not just pixels.
2. Reproduce in real code why the current gate let it pass. A prose rule,
   an existing primitive, a warning, or a self-report is not a pass.
3. Make the invalid form unrepresentable where possible (types, shared
   primitives/slots/variants, state types, layout structure); detect the
   remainder with AST/type/dependency/token checks that fail CI. Rendered
   size, wrapping, overlay, and state transitions are verified by
   DOM/geometry/operation-contract tests; meaning and aesthetic merit stay
   with independent rendered review. Static analysis limits are stated,
   never papered over.
4. Fix the known violation and land the rejection mechanism in the same
   change unit. Prove the anti-case can no longer pass the acceptance path
   and that legitimate cases still pass. Check escape routes: alternate
   spellings, indirect components, exceptions/suppressions, uncovered
   scopes. Exceptions carry rationale, scope, and a review condition — no
   permanent blanket allowlists; existing debt is itemized, not waived.
5. Record case ID, rationale, scope, check method, positive/negative
   examples, implementation/evidence, and unguaranteed scope here.

## AC-001 — Settings modal height is content-derived, not viewport-derived

**Statement.** The settings modal's vertical size changes with the active
section's content height instead of holding the intended stable,
viewport-derived geometry. Sparse sections produce a shrunken modal;
dense sections hit the cap. Switching settings sections visibly resizes
the dialog — the user-reported "設定モーダルの縦幅が変わった".

**Evidence.** User report on the deployed 0.7.0 build (2026-11-27,
#407 policy revision). Code: `web/src/shell/overlays/SettingsModal.tsx` popup class
`sm:h-auto` added by `cedcd71` ("fix(ui): address RC v0.6.0 z5 visual
review findings (#480)").

**Root cause.** The modal was created in `8a194ab` (issue #83) as a
`size-full` popup inside a padded, centered viewport
(`sm:p-6 sm:pt-(--app-modal-sm-top) lg:p-10`, `sm:max-h-[60rem]`): height
was derived from the viewport, stable across section switches, with the
nav rail and the content column each owning an internal
`overflow-y-auto` scroll region. The z5 review listed "settings modal
oversized empty area" as a *minor, ambiguous* finding (#480 item 11,
marked `[verify]`). The fix treated the whitespace symptom by changing
the sizing contract — `sm:h-auto` makes the popup hug intrinsic content
height — instead of addressing whitespace inside a stable frame. Result:
the dialog's height is now a function of section content, so every
section switch re-lays-out the modal. There is no T3 modal counterpart
to copy: T3 Code settings is a routed page (`/settings/*`,
`SettingsPageContainer` → `WorkspacePageContainer`) that fills the
workspace and scrolls internally — i.e. upstream's own contract is
"frame derived from the container, content scrolls", which is exactly
the pre-`cedcd71` behavior.

**Scope.** `SettingsModal` and any future app-modal (`data-app-modal`)
whose height must be stable across internal navigation.

**Detection (planned).** Rendered-geometry contract, not lint: a UI
scenario / DOM test that opens the settings modal, measures popup height
on a sparse section and a dense section, switches sections, and asserts
the height is unchanged (within rounding) and bounded by viewport /
`max-h-[60rem]`. Static class inspection cannot prove derived geometry;
this check's honest limit is that it verifies the contract on the tested
viewports/sections only.

**Fixtures.** Negative: current `sm:h-auto` popup — height varies by
section (reproduces the regression). Positive: viewport-derived height
with per-region scroll ownership — height identical across sections,
content scrolls internally.

**Fix delivered.** `sm:h-auto` removed from the popup class list —
the frame is viewport-derived again (`size-full` + `sm:max-h-[60rem]`),
matching the #83 contract. The z5 "empty area" observation is absorbed
by the content column's own spacing, not by re-deriving frame height.

**Detection (landed).** Scenario `shell.settings-modal-frame-contract`
(`quality/harness/ui/scenarios/shell/`, contract `settings-modal-frame@1`)
asserts `dialog.settings_frame_contract` — an electron-adapter observe
that computes the expected frame height in-page (viewport content box
capped at the resolved `max-height`) and compares it to the rendered
popup rect across three sections of differing content height. The
scenario declares `"adapters": ["electron"]`: the GPUI test host models
settings semantically (open/section flags) and has no layout engine for
a pixel-frame contract yet; the optional `adapters` field was added to
the scenario schema, validator, and readiness gate so unclaimed
adapters are not required to produce evidence. Verified both ways on
the real Electron app: PASS with the fix, FAIL at step 3 with
`sm:h-auto` restored.

**Status.** `fix+gate landed` — fix + contract scenario + committed
PASS evidence (`quality/harness/ui/evidence/electron/`). GPUI-side coverage
lands when the settings modal is ported; until then the scenario's
`adapters` claim keeps the gate honest rather than rubber-stamped.

**Unguaranteed.** Whether the whitespace itself is aesthetically
acceptable is a review property (#413), not proven by the geometry check.
Mobile (`max-sm`) full-bleed sheet behavior is a separate contract and
is not covered by the sm+ assertion.

## AC-002 — Frequent actions rendered as explanatory text instead of icon controls

**Statement.** Row-level and section-accessory actions that T3 expresses
as icon buttons (`size="icon-xs"`/`"icon-sm"`/`"icon-micro"` + accessible
name + tooltip) are rendered in hoxay as `size="xs"`/`"sm"` text
buttons, often with redundant icons *and* explanatory labels, so dense
surfaces accumulate text chrome T3 does not have.

**Evidence.** User report (#407 policy revision). Representative
instances on `release-0-7-0` (inventory to be completed by the #534
surface audit):

- `GitSurface.tsx` — section actions "Reload"/"Refresh" (`size="xs"`
  ghost, ~lines 1165, 1676, 1727, 1802)
- `ProjectScriptsSurface.tsx` — "Refresh" action (~line 701)
- `ProjectsSurface.tsx` — "Discover repos"/"Refresh" (~line 575)
- `AutomationsSurface.tsx` — "Enable", "Run now", "Delete", "Reconcile"
  row actions (~lines 336–371, 560)
- `HandoffsSurface.tsx` — "Execute"/"Delegate"/"Merge back" (~lines
  1072–1097), refresh (~1540)
- `SecretsSurface.tsx` — "Probe reachability", "Preview resolve"
  (~lines 146–153, 341–348)
- `ConversationsSurface.tsx` — "Load more", index-now, refresh
  (~lines 465, 669, 767–786)

T3 reference: settings rows and panel headers use `size="icon-*"` ghost
buttons with `aria-label` + `Tooltip` for repeated accessory actions
(`apps/web/src/components/settings/*.tsx`, e.g. `IssueTrackerSettings`,
`KeybindingsSettings`, `settingsLayout.tsx` hover-reveal row actions);
text buttons are reserved for primary/one-off actions whose meaning is
not icon-obvious.

**Root cause.** The #409–#411 rewrites gave surfaces shared action slots
(`SurfacePanelHeader actions`, `SurfaceDetailsSection actions`, row
action clusters) but no contract distinguishes "frequent accessory
action → icon control" from "primary/rare action → text button is
fine". `ui/button.tsx` already ships every T3 icon size; the gap is
usage, not primitives. Lint has no rule for action semantics, and the
fixtures only cover token/class hygiene.

**Scope.** All plugin surfaces and shell surfaces; applies to repeated
row actions and section-header accessory slots. Explicitly does **not**
apply to primary CTAs, form submits, destructive confirms, or actions
whose meaning genuinely needs a label.

**Detection (landed).**

1. `herdr-t3/no-text-button-in-surface-slot`
   (`quality/lint-plugin/rules/no_text_button_in_surface_slot.ts`, error in
   `.oxlintrc.json`) flags non-`icon-*` `size` `Button`s inside the
   `actions`/`action` props of `SurfacePanelHeader`, `SurfaceSection`,
   `SurfaceDetailsSection`, and `SurfaceGroupHeader`. Suppressions need
   a reason (`require-suppression-reason`).
2. The shared `IconAction` wrapper from the original plan was not
   introduced: the established conforming pattern
   (`size="icon-*" variant="ghost"` + `aria-label` + `title`/tooltip +
   icon) already exists at multiple call sites, and the lint rule
   enforces the slot boundary directly. Revisit only if review shows
   the per-site pattern drifting.

Honest limit: static analysis can enforce the slot/size boundary but
cannot judge whether a given action's meaning requires text — that
classification is recorded per call site and reviewed; the rule blocks
*new unlabeled-in-spirit* regressions, it does not auto-approve meaning.
Row-level action clusters outside the four header slots were audited
under #534 and are **reviewed keeps**, not rule extensions:

- `HandoffsSurface` "Execute"/"Delegate"/"Merge back" render as
  confirmation-dialog labels for destructive/lifecycle mutations —
  explicit scope exclusion (destructive confirms need text).
- `SecretsSurface` "Probe reachability"/"Preview resolve" are
  section-level capability-gated one-off actions whose meaning needs a
  label (explicit scope exclusion); they already carry `title`
  explanations.
- `AutomationsSurface` "Enable"/"Disable"/"Run now"/"Delete" are
  lifecycle actions in an expanded task detail, including a destructive
  delete — label-justified per the scope boundary.
- `ConversationsSurface` "Load more"/index-now are pagination/one-off
  actions, not repeated accessory chrome.

The slot rule stays scoped to the four accessory slots; extending it to
row clusters would iconify destructive and lifecycle actions the scope
explicitly excludes.

**Fixtures.** `scripts/lint-fixtures/bad.tsx` carries a `size="xs"`
"Refresh" text button inside `SurfacePanelHeader actions` (asserted by
`scripts/ui/lint.test.ts`); `good.tsx` carries the `size="icon-xs"`
ghost + `aria-label` positive control.

**Fix delivered.** All 13 inventoried violations converted to the icon
pattern: `ProjectScriptsSurface` (1), `ProjectsSurface` (1),
`GitSurface` (5 — remotes/branch/PR reload, group stage/unstage,
show/hide form), `ConversationsSurface` (2), `AutomationsSurface` (2).
`oxlint src` reports zero errors for the rule.

**Status.** `fix+gate landed` — rule + fixtures + all known slot
violations delivered; row-cluster counter-examples audited and
classified as reviewed keeps (see Detection). Rendered verification of
the converted controls rides with the release-candidate review (#413).

**Unguaranteed.** Does not prove every remaining text button is
misclassified; borderline cases (rare but ambiguous actions) stay a
review property. Does not cover tab-strip iconography beyond the cases
the audit enumerates.

## AC-003 — Badge used as generic metadata chip

**Statement.** `Badge` is used for ordinary metadata — kind/type labels,
paths, counts, guard on/off flags, provider kinds, lineage kinds — so
surfaces accumulate badge chrome where T3 reserves `Badge` for states
and classifications that carry meaning.

**Evidence.** User report (#407 policy revision). `grep -c "<Badge"` on
`release-0-7-0`: 149 usages across 20 files. Clear violations:

- `TextGenSurface.tsx` (16) — `task.kind` as `variant="info"`,
  `agent`/`api` provider-kind badges, path badges, guard flags
  ("expensiveTaskOptIn on/off", "quota check enabled/disabled"),
  availability labels
- `HandoffsSurface.tsx` (14) — status (arguably semantic), `strategy`,
  lineage `kind`, "N children" count, per-check state badges
- `UsageSurface.tsx` (14), `ArtifactsSurface.tsx` (13),
  `CheckpointsSurface.tsx` (12), `SecretsSurface.tsx` (11),
  `ConversationsSurface.tsx` (10), `ControlsSurface.tsx` (10),
  `McpSurface.tsx` (9), `ProjectsSurface.tsx` (8), `SettingsModal.tsx`
  (7), `MachinesSurface.tsx` (4), plus smaller counts elsewhere

T3 reference (`apps/web/src/components/ui/feedback/badge.tsx` + call sites):
Badge marks *status/classification* — "Linked", "Credential rejected",
run status, "Default", environment identification pill, "Coming Soon".
Plain metadata renders as muted text; T3's badge call-site count is an
order of magnitude lower per surface.

**Root cause.** `badge.tsx` was vendored as a generic chip primitive and
surfaces reached for it as the default way to make any short value look
"structured". No rule or type distinguishes a semantic status badge
from a metadata chip; `text-2xs` muted metadata styling already exists
and is the correct vehicle for non-semantic values.

**Scope.** All surfaces and shell components. Legitimate badge use
(status, severity, classification that changes meaning or action) is
preserved — this is not a badge-count limit.

**Detection (partially landed).**

1. `StatusBadge` (`web/src/components/ui/feedback/status-badge.tsx`) is the typed
   status channel: `status: "ok" | "info" | "warning" | "error" |
   "neutral"` maps to the Badge variant union in one place.
2. `herdr-t3/no-raw-badge`
   (`quality/lint-plugin/rules/no/raw-badge.ts`) flags raw `<Badge>` JSX. It is
   `error` everywhere except `web/src/components/ui/**` (the primitives
   themselves) and tests. `web/src/components**` was promoted warn→error
   after the #534 burn-down cleared every unclassified call site.
3. Metadata values render via muted text (`text-2xs
   text-muted-foreground`, `font-mono` for ids/paths); status and
   severity indicators go through `StatusBadge`.

Honest limit: whether a value is "meaning-bearing" is partially a
judgment call; the rule enforces the *channel* (status component vs raw
badge vs text) and the audit records each call site's classification.
Until the component-level warn debt is burned down, new raw `<Badge>`
inside `web/src/components**` only warns — that gap is explicit, not
silent.

**Fixtures.** `scripts/lint-fixtures/bad.tsx` carries a raw
`<Badge variant="secondary">` metadata chip (asserted by
`scripts/ui/lint.test.ts`); `good.tsx` carries a `StatusBadge` positive
control.

**Fix delivered (shell scope).** `SettingsModal` migrated: four status
indicators (machine, bridge, herdr health, ghostty engine) now go
through `StatusBadge`; three metadata chips ("T3 Code", "Ghostty",
"MIT") render as muted text. `SidebarChrome`'s environment
identification pill keeps raw `Badge` with a reasoned suppression — it
is a persistent environment *classification*, matching T3's own
badge usage for environment identification.

**Fix delivered (full burn-down).** Every `web/src/components**` call site
was classified and converted: status/severity/guard-state indicators →
`StatusBadge` (per-file `*Status()` helpers now return
`StatusBadgeStatus` instead of Badge variant unions); kind/provider/
path/count/id/flag metadata → muted `text-2xs` spans; two genuine
classifications kept raw `Badge` with reasoned suppressions —
`HandoffsSurface` lineage-kind badge (carries a parent tooltip) and
`SidebarChrome`'s environment identification pill (T3-parity
classification). `no-raw-badge` is now `error` in `web/src/components**`;
`oxlint src` reports zero errors and zero un-suppressed raw `<Badge>`
outside `ui/`.

**Status.** `fix+gate landed` — channel enforcement + full call-site
classification + error promotion landed in one change; rendered
verification of the converted surfaces is tracked under #413 RC.

**Unguaranteed.** Does not judge whether a retained status badge's
variant choice is the *right* semantic mapping; that stays with review
and the typed component's variant union.

## AC-004 — Brand wordmark duplicated in measuring probe drifts from canonical mark

**Statement.** The sidebar's minimum width is derived from an invisible
probe (`SidebarBrandWidthProbe`) that renders its own copy of the brand
wordmark. After the hoxay rename (#517) the probe still renders the old
"herdr-t3" wordmark while the visible `SidebarBrand` renders "hoxay".
Layout derived from brand geometry is therefore computed from stale
content; today the probe measures ~123 px, below the 208 px
`SIDEBAR_MIN_WIDTH` floor, so no rendered defect is visible — but any
future wordmark wider than the floor silently over-constrains the
sidebar minimum, and the duplicated markup invites further drift.

**Evidence.** `web/src/AppShell.tsx` `SidebarBrandWidthProbe`
(~lines 122–125) hardcodes `<span …>herdr</span><span …>-t3</span>`;
`web/src/shell/chrome/sidebarFrame.tsx` `SidebarBrand` (~lines 137–141) renders
`hoxay`. DOM probe on the RC build (vite dev, 1440×900): probe width
123.1 px vs visible wordmark 38.1 px; `--sidebar-width` floor resolves
to `max(208 px, 123 px)` = 208 px, masking the drift.

**Root cause.** The probe duplicates the wordmark markup instead of
sharing it with `SidebarBrand` (it must stay invisible and
pointer-events-none, so it cannot mount the real button). The #517 brand
migration updated the visible component but had no mechanical link to
the probe copy, and no lint rule covers brand-string duplication.

**Scope.** Sidebar minimum-width derivation and any future layout
measurement that duplicates rendered brand/content markup.

**Detection (planned).** Rendered/review property today: DOM geometry
probe comparing the probe's measured width against the visible
wordmark's rendered width (assert equal within rounding). A lint-level
check is not currently proposed — the duplication is two JSX literals;
a shared `BrandWordmark` presentational component (usable by both the
button and the probe) would make drift unrepresentable and is the
preferred fix direction.

**Fixtures.** Negative: current probe — measured width reflects
"herdr-t3", not "hoxay". Positive: shared wordmark component — probe and
visible brand cannot diverge.

**Status.** `fix+gate landed` (#612) — `BrandWordmark` in
`SidebarChrome.tsx` is now the single wordmark source used by both
`SidebarBrand` and `SidebarBrandWidthProbe`; drift is unrepresentable.
`verified` pending the geometry assertion described under Detection.

**Unguaranteed.** Does not cover other duplicated-geometry patterns
beyond the brand probe; does not judge whether text-only "hoxay" is the
final wordmark treatment (open brand task per `docs/brand/guide.md`).

## AC-005 — Sidebar empty state renders before first snapshot arrives

**Statement.** On cold start the workspace sidebar shows "No workspaces
yet" plus a "New workspace" CTA during the window between
`bridge.connection === "open"` and the first session snapshot per
machine (~4.8 s under dev workload load). The empty state is only
truthful on a live `workspaces: []`; before snapshots arrive the list
is "not loaded", not "empty" — a false claim that invites the user to
create a workspace that may already exist.

**Evidence.** Independent design review on the v0.7.0 RC (#413): DOM
polling showed the empty state for ~4.8 s between connection open
(~15.2 s) and first snapshot (~19.9 s) under load. Code:
`web/src/shell/chrome/WorkspaceSidebar.tsx` gated the empty state only on
`totalWorkspaces === 0 && bridge.connection === "open"` with no
snapshot-arrival guard; the `snapshots[m.id] === undefined` pattern
already existed for agent-organize resolution in the same file.
`docs/design/ux/info-architecture.md` §10 states "No workspaces" renders
only on live `workspaces: []`.

**Root cause.** The empty-state condition treated "no rows rendered"
as "no workspaces exist" without distinguishing unloaded from empty.
The canvas side received the analogous guard in #421; the sidebar
list was missed.

**Scope.** Sidebar workspace-list empty state and any other surface
that renders an emptiness claim from `totalWorkspaces`-style derived
counts before per-machine snapshots resolve.

**Detection.** Unit level: `awaitingFirstSnapshots` predicate in
`web/src/shell/bridge/view.ts` (covered by `view.test.ts`) — true while any
non-stale machine lacks its first snapshot. Rendered level: cold-start
DOM probe asserting the empty state is absent until snapshots resolve
(reuse the review's DOM-polling method; no committed scenario yet —
see Status).

**Fixtures.** Negative: pre-fix sidebar — empty state visible while
`snapshots` is empty and connection is open. Positive: post-fix —
empty state suppressed until every live machine's first snapshot
arrives; stale (offline/unreachable) machines never block it.

**Status.** `fix+gate landed` (#622) — `awaitingFirstSnapshots` gate
added to the empty-state condition; unit-tested. `verified` pending a
cold-start rendered check on the landing SHA.

**Unguaranteed.** Does not cover other derived-count surfaces beyond
the sidebar workspace list; does not bound *how long* a machine may
stay in `connecting` before its status turns stale — a permanently
connecting machine still suppresses the empty state (conservative:
never claim empty while unknown).

## AC-006 — GPUI overlay scrim is a hardcoded black literal, wrong in light theme

**Statement.** Every GPUI modal/palette/settings/dialog backdrop renders
`gpui::rgba(0x00000055)` or `gpui::rgba(0x00000066)` — a literal black
scrim at two different alphas — regardless of color scheme. The TS
contract (`dialog-backdrop` in `web/src/index.css`) derives the scrim from
`--background` at 60% alpha (light) / 64% (dark); in the light theme
the correct scrim is a translucent *light* wash, not black. Palette and
goto overlays additionally used a different alpha (0x55) than dialogs
and settings (0x66), so overlay kinds dimmed inconsistently.

**Evidence.** `crates/herdr-ui/src/views/app_view.rs` — four `.bg(gpui::
rgba(0x00000055/66))` call sites: `render_palette_overlay` (~L5273),
`render_goto_overlay` (~L5466), `render_settings_overlay` (~L6194),
`render_dialog_frame_w` (~L7207). Grep for `rgb(|#hex|rgba(|hsla(`
outside `crates/ui-kit/src/tokens.rs` returns no other raw color
literals in `herdr-ui`, so these were the only un-tokened colors.

**Root cause.** The GPUI port predates the `Palette` token boundary for
overlay chrome; scrims were inlined as literals before `tokens.rs`
existed and were never migrated. `Palette` had no scrim role, so each
call site picked its own literal.

**Scope.** All GPUI overlay backdrops (palette, goto, settings,
dialogs). The TS Electron path already uses the `dialog-backdrop`
utility and is unaffected.

**Detection.** Token-level: `Palette::overlay_scrim` is the single
scrim role; `cargo test -p ui-kit` asserts it equals `background` hue/
saturation/lightness at the contract alpha (0.60 light / 0.64 dark).
Static limit: the test pins the token contract, not the rendered dim —
whether 60–64% background-alpha reads correctly *without* the TS
backdrop-blur is a rendered-review property (#413).

**Fixtures.** Negative: pre-fix — `rgba(0x00000055/66)` literals,
black scrim in light theme, two alphas across overlay kinds. Positive:
post-fix — `p.overlay_scrim` at all four sites; unit test pins the
per-theme alpha contract.

**Fix delivered.** `Palette::overlay_scrim` added to
`crates/ui-kit/src/tokens.rs` (`with_alpha(background, 0.60)` light /
`0.64` dark, matching `dialog-backdrop`); all four `app_view.rs` call
sites now use `p.overlay_scrim`. `cargo check -p ui-kit -p herdr-ui`
and `cargo test -p ui-kit` pass.

**Status.** `fix+gate landed` — token + call-site migration + unit
test in one change. `verified` pending rendered confirmation on the
GPUI build (rides with #413 RC).

**Unguaranteed.** Does not judge whether the scrim *strength* is
visually right without backdrop blur (GPUI has no blur equivalent);
that is a review property. Does not cover non-overlay translucency
(e.g. disabled-row dimming), which uses element `.opacity()` and is a
different mechanism.

## Adding cases

Append `AC-NNN` entries here in the same PR that lands the fix + gate
(§4–5 of the protocol). Cross-reference the implementing PR and any
fixture files (`scripts/lint-fixtures/`, UI scenario manifests). A case
moves to `verified` only when the real check has rejected the negative
fixture and accepted the positive control on the landing SHA.
