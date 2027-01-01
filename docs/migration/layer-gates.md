# CPUI migration layer gates — L0/L1 audit and execution ledger

Tracking for #908's 2026-12-04 revision: L1a→L1b→L1c→L1d must hold
on the real product path before L2+ mass production resumes. Formal lower
components required by L1b's actual product shell are part of #1015, not
an excuse to defer its structure. `cpui/layer-state.json` governs layer
acceptance. Individual feature assignments (#1789) do not change that
state. Legacy hunk and content approvals, old story results and this
narrative cannot authorize a feature or a layer transition.

## Gate rule

- Order is strict: L1a → L1b → L1c → L1d, each verified on a real window /
  real session — never story-rect or fixture substitutes.
- "既存 PASS の妥当性" is re-audited per layer: a story-eval PASS does not
  prove the layer holds (static surrogates, fixture≠product paths, missing
  cases all count as failures).
- #1006 is BLOCKED; its remaining eight surfaces must not be started.
  PR #1013 is already merged historical work, not an active-work boundary.
  Branch `1006` at `3ef92237` and the `1015-shell` Secrets wiring at
  `5bc3f665` are preserved, unaccepted work. The latter is not on the
  release trunk and must not be imported as L1b acceptance. The checkpoint
  in `cpui/layer-state.json` preserves the shell/terminal-host WIP without
  changing its original worktree. #1071 owns freeze correction; #1015 / PR
  #1070 owns canonical layout re-acceptance, not plugin content. No second
  #1006 implementation stream is authorized.
- Minimal host wiring needed *for the real terminal* belongs to #938 (L1d),
  not to upper-layer composition.

## Individual feature tickets (#1789)

The following work may start in parallel with missing lower dependencies.
No other plugin surface or #1006 integration is open. Paths are relative to
`crates/ui-cpui/src/components/surfaces/`. The table is a ceiling, not a grant.

| Issue | Existing file | Only permitted operation | Required verification |
| --- | --- | --- | --- |
| #1753 | `code/git.rs` | List changes, read a diff, go back and refresh per pane | Switch panes and verify read-only results stay with the correct pane |
| #1790 | `agent/sessions.rs` | Fork with relationship/note and close with note | Check confirmation, cancellation and readback for the targeted session |
| #1791 | `code/projects.rs` | Registry list, selection, details and refresh | Verify selection and refreshed details without registry writes |
| #1792 | `platform/usage.rs` | Period, filter and refresh | Check that results follow the selected period and filters |
| #1788 | `platform/machines.rs` | Refresh, probe one row or probe all, only if a surface edit is necessary | Verify the target and results; do not edit saved machines |

### Companion files

An assigned PR may change only its surface and the files below, even if
it ends up needing no surface edit. Paths are repository-relative; a
feature binds only the dependencies its operation actually needs,
including bridge sources and the crate manifest when the change requires
them. There is no shared companion pool.

| Issue | Additional files |
| --- | --- |
| #1753 | `crates/ui-cpui/src/plugins/code/git.rs`, `crates/ui-cpui/src/app/git_tests.rs`, `crates/ui-cpui/src/chrome/shell.rs`, `crates/ui-cpui/src/plugins/surface_data.rs`, `crates/ui-cpui/src/app/product.rs`, `crates/herdr-bridge/src/plugins.rs`, `crates/herdr-bridge/tests/plugins.rs`, `crates/herdr-bridge/src/client/session.rs` |
| #1790 | `crates/ui-cpui/src/plugins/agent/sessions.rs`, `crates/ui-cpui/src/plugins/session_mutation.rs`, `crates/ui-cpui/src/components/fields/input.rs`, `crates/ui-cpui/src/chrome/shell.rs`, `crates/ui-cpui/src/plugins/surface_data.rs` |
| #1791 | `crates/ui-cpui/src/plugins/code/projects.rs`, `crates/ui-cpui/src/plugins/code/projects_panel.rs`, `crates/ui-cpui/src/plugins/code/projects_panel_tests.rs`, `crates/ui-cpui/src/chrome/shell.rs`, `crates/ui-cpui/src/host/bridge.rs`, `crates/ui-cpui/src/plugins/surface_data.rs` |
| #1792 | `crates/ui-cpui/src/plugins/platform/usage.rs`, `crates/ui-cpui/src/plugins/usage_panel.rs`, `crates/ui-cpui/src/components/fields/input.rs`, `crates/ui-cpui/src/chrome/shell.rs`, `crates/ui-cpui/src/host/bridge.rs`, `crates/ui-cpui/src/plugins/surface_data.rs`, `crates/ui-cpui/Cargo.toml` |
| #1788 | `crates/ui-cpui/src/app/machines_tests.rs`, `crates/ui-cpui/src/app/product.rs`, `crates/ui-cpui/src/chrome/shell.rs`, `crates/ui-cpui/src/host/bridge.rs`, `crates/ui-cpui/src/plugins/surface_data.rs` |

A base-side change expires the review only for a permitted companion the
PR leaves **unedited**: that file is a dependency the reviewed diff never
saw, so the starting point must be re-established. Files the PR itself
changes — including shared wiring such as `chrome/shell.rs` or
`plugins/surface_data.rs` — are reconciled by the integrator when the
merge lands, so sequential feature integration does not force a uniform
rebase or re-approval. Changes outside a feature's companion ceiling are
unrelated and never expire its review. Untouched-companion drift still
fails closed on additions, deletions and mode changes, and the pinned
surface and contract blobs must still match at both the merge base and
the trusted base.
Only regular, nonempty UTF-8 text edits or additions are eligible. No
deletions, renames, copies or links. Use separate ordinary lower-layer
tickets for unrelated changes; these file lists do not constrain them.

### Install, check and revoke

1. Keep the product PR separate from the checker, policy, grants and
   evidence. Ordinary lower-layer fixes require no hunk or feature records.
   An independent reviewer checks the issue-to-PR assignment, the exact
   head (including shared-file behavior and any relocated code), the
   matching Web contract in `FEATURES`, prerequisites and the checks above
   on an isolated session. Reject unrelated operations even in a listed file.
2. Record each actual decision in `cpui/feature-reviews/<issue>.json`.
   Use numeric `issue` and `pr`, full product `head` SHA, and the exact
   `path`, `operation` and `contract` from the trusted checker. Pin the
   starting surface and dependency as `surfaceBlob` and `contractBlob`
   (`git rev-parse <base>:<path>`). In `verification`, record `checks`
   (the dependency and behavior checks performed), `result: "pass"` and
   `evidence` (the supporting reference). Record distinct `implementer` and `reviewer`
   identities, `review` (a GitHub review or comment permalink on the product
   PR), `decision: "approved"` and `expiresAt` (UTC ISO timestamp with
   milliseconds). The checker verifies bindings, not reviewer identity or
   the truth of a report. Independently verify both before installing.
   The recorded `review` permalink is only a pointer: at grant
   registration the independent reviewer must open the GitHub original
   and confirm it shows a review on the assigned product PR for the full
   head SHA, authored by someone other than the implementer, carrying an
   explicit verdict, with its findings resolved. Review requests,
   neutral comments, status summaries and rate-limit notices do not
   count, and the confirmation itself is recorded as review evidence.
3. In a separate reviewed gate PR, batch the records in
   `cpui/feature-grants.json` under `grants`: one `{issue, pr, head,
   evidenceBlob}` per assignment. `evidenceBlob` is the Git blob ID of
   that review file. Both `grants` and `revokedPrs` start empty. Only the
   integration base supplies permissions. The previous checker validates
   the proposed ledger structure and continuity, not the authenticity of
   the proposed review — the GitHub-original cross-check above is what
   establishes it. Never mix product code into an install. A new head,
   untouched-companion or surface drift, changed evidence or expiry
   requires fresh review. Expiry is checked at run time, not by a
   scheduled job.
4. `.github/workflows/cpui-scope.yml` checks ticket PRs into `release-*`.
   It compares the workflow against the merge base, resolves the current
   remote base and runs its checker. A release push rechecks all pages of
   open tickets against the pushed SHA, passing the same GitHub PR number.
   A published denial fails the product check. If a head is invalid or a
   check cannot be published, the job continues with the remaining PRs,
   then fails. Retry publication before relying on any stale result. Confirm the
   actual base and head in the verdict after installation. To reproduce
   from the trusted checkout with both commits available:
   `PR_NUMBER=<pr> bun scripts/scope/check-cpui.ts <base-sha> <head-sha>`.
   A local run is not an integration verdict. The `pull_request` workflow
   definition itself remains head-controlled.

To revoke a grant, move its PR number to `revokedPrs` in the same ledger
edit. Active and revoked PR numbers must be unique, positive and disjoint.
Keep every previous PR in one list or the other. A revoked PR stays denied
even after dropping its surface changes. Only a separate, independently
reviewed fresh grant can move it back to `grants`.

Do not delete the ledger or change its regular file mode. If malformed
base data prevents normal checks, submit a repair changing **only**
`cpui/feature-grants.json` with an empty `grants` list. Reconstruct
`revokedPrs` from the reviewed history, including formerly active PRs;
independently verify it before integration. Reinstall approvals separately.

The checker compares the merge base to the candidate. It accepts only a
regular text modification of the assigned surface, not a new file, move,
copy, deletion, binary or symlink. Git similarity detection cannot establish
semantic equivalence: inspect extractions and shared dependencies in review.
Release-to-main is `NOT_APPLICABLE`: no ticket checker or workflow guard
runs on that cumulative diff. This neither trusts release-side permissions
nor rejects multiple previously integrated tickets. Audit their individual
base/head verdicts; this workflow cannot certify the aggregate or authorize
a main merge. Release-train syncs retain the workflow guard only.

## L0 — conformance / verification foundation

| Piece | State | Evidence |
| --- | --- | --- |
| Story manifest contract | exists, enforced | `story-contract.md`, `scripts/story/check-manifest.ts` |
| Two-leg story runner (web + cpui) | exists | `quality/harness/story/`, ui-story-runner |
| Multi-axis evaluator | exists | `scripts/` eval axes: asset/token/geometry/structure/pixel/semantic/performance/interaction |
| Port ledger + icon ledger | exists, enforced in CI | `port-ledger.json`, `icon-ledger.json`, `scripts/ledger/check-port.ts` |
| Evidence corpus | 500+ pairs | `docs/design/evidence/*/summary.json` |

### Pen capture evidence (ADR-0043 / #1309)

Use the [Pen canonical contract](../design/cpui/pen-canonical.md#10-verification-mechanism-new-basis)
for visual acceptance. The older corpus below remains regression evidence.
For any of the 18 committed Pen exports, run the verdict against the
independently reviewed scenario (`expected`, `regions`), the capture
record (`binding`, `candidate`, `evidence`), and the actual candidate
image. Take the candidate SHA from the integration or PR ref under review.

```sh
bun scripts/visual/verdict.ts evidence.json scenario.json capture.png "$candidate_sha" verdict.json
```

Only `accept` exits successfully. Keep `capture.png.json` beside the
PNG. The macOS capture harness records the running binary's build
identity, the same WindowServer window on either side of capture,
logical size, pixel scale and image digest. The verdict uses this
observation to reject offscreen or unstable windows and mismatched
builds or dimensions, even when the submitted review claims a match.
The reviewer still verifies the fixture, visible product state and
regional comparisons. Library states outside the 18-export set
require a verified reference and a scenario of their own.

**Verdict: established — L0 acceptance issued via the #1071 record
procedure (#1451): evaluator contract C1–C7 verified at `8ffb55b4`
after the corpus-reproducibility fix (recursive identity pairing,
provenance-bearing regenerated summaries); see
`docs/migration/cpui/l0-evaluator-contract.md`. Remaining residuals
below are per-surface diffs, not evaluator defects.**
The #936 font-metrics cascade is resolved — the
vendored cpui-render stack (#984) loads the SF Pro variable font with
`opsz`/`wght` axes and `FontSystem::measure` matches CTLine advances within
~0.01 px; refreshed 692-pair eval at `1dca803c` shows **geometry FAIL 0**
across every pair. Remaining recorded residuals are the glyph
rasterization floor (swash vs CoreText anti-aliasing) driving marginal
pixel FAILs on 55 legs across 6 stories (textgen/controls/handoffs/mcp/
secrets/usage, `changed_fraction` ~0.020–0.044 vs the 0.02 threshold),
`tracking-wide` having no text-run API, and dialog glass/backdrop-filter
blur approximated by alpha compositing — all open diffs under
`theme-tokens.font-metrics`, none an evaluator defect.

## L1a — Native Window

Contract: `docs/design/cpui/window.md` (issue #1014). Smoke evidence:
`scripts/window/cpui-smoke.sh` → `docs/design/evidence/1014-window/`.

| Requirement | State | Evidence / gap |
| --- | --- | --- |
| Real CPUI window opens | yes | `hoxay-cpui` bin, `product_app.rs`; smoke: firstFrame ~81 ms, bridge.ready ~123 ms (darwin-arm64) |
| Window metrics = Electron contract | yes | `Options`: 1440×900, min 960×600, title `hoxay`, resizable, `Appearance::System` (`web/desktop/main.ts` parity) |
| Startup ordering | yes | smoke asserts `app.init`→`window.open`→`view.firstFrame`→`bridge.*` marks |
| Native frame / titlebar / client-area contract | **established — ADR-0042 both OS legs; Windows hidden-caption defect found on real hardware, fixed (#1045/#1046) and re-verified interactively** | cpui vendored + patched (`vendor/cpui`, ADR-0042): `TitleBarStyle` + `Container::window_drag()` + `Ui::{minimize_window,toggle_maximized,is_maximized}`. macOS `hiddenInset` at (16,19) + drag regions + chrome re-sync established. Windows `HiddenOverlay`: `WS_CAPTION` kept (DWM frame/shadow/snap survive) + `GWLP_WNDPROC` `WM_NCCALCSIZE` subclass returning the window rect as the client rect — zero caption inset; DWM glass + **theme-following** caption/text colors (`Option<Color>` → live `Theme` surface/foreground); app-drawn caption buttons on the header drag strip. **Runtime evidence**: `windows-native.yml` smoke PASSED on windows-latest (run 47073097005); real-hardware interactive probe on Windows 11 build 26320.10022 (DESKTOP-C61FV95) via `scripts/verify/probes/cpui-windows.ps1` → `docs/design/evidence/938_windows_verify_1046_nccalcsize.json` — **13/13 PASS**: `no_caption_inset` (client origin == window origin), thick-frame/minmax/sysmenu kept, DWM immersive dark, app-drawn maximize/restore/minimize all fire, header drag region moves the window ({156,156}→{276,236}) |
| Window operations (min/max/zoom/fullscreen, resize) | **established — both OSes verified on real hardware** | Windows caption buttons verified firing minimize/restore/maximize on real hardware (evidence above); `Ui::close_window` wired; resize reaches `ui.window_size()` per frame; min-size enforced by `Options`. **macOS real-hardware probe** (`scripts/verify/probes/cpui-macos.swift` → `docs/design/evidence/938_macos_verify_traffic_light_fix.txt`): synthetic CGEvent **click on the zoom traffic light toggles window zoom**, AXPress zoom/restore round-trips with traffic lights re-centering via `sync_title_bar` (positions `(269,202)`↔`(8,14)` track the frame), all 3 buttons present via AX. **Real defect found + fixed**: `position_traffic_lights` measured the titlebar container against full window height, leaving the buttons ~one window-height offscreen (invisible, unclickable; AXPress masked it) — corrected to GPUI's `titlebar_height = frame.h - contentLayoutRect.h` algorithm (PATCH.md Twentieth) |
| Focus / lifecycle events | partial | `App::close_requested` default-allow = Electron parity (no app-quit confirm); focus/blur not exposed to `App` by cpui — open only if a contract needs it |
| Reveal timing / menu bar | divergence (recorded) → macOS menu established | no `show:false`-until-ready equivalent (no async page load); macOS standard App/Edit/View/Window menubar installed via `Options::menus` (vendor patch Thirty-third, PR #1224) — `autoHideMenuBar` parity is the standard menu set; Windows/Linux no-menu divergence recorded (chords are app-level keymap scope, L1c/L5) |
| DPI / scale | established | logical-px layout + `Ui::scale_factor()`; per-OS scale contract evidence on both OSes (`cpui-window.md` §5): macOS smoke asserts `scale_factor` 2.0 (Retina), Windows `windows-native.yml` smoke asserts 1.0 (run 47073097005); **owned by #1014, not deferred to #1007** (the #1014↔#1007 verification cycle is broken; see `cpui-window.md` §7) |

**Verdict: established — L1a acceptance issued via the #1071 record
procedure (#1014): window.md §7 criteria audited independently
(fresh macOS smoke at `61df5651`, Windows hardware probe 13/13 +
`windows-native.yml` CI smoke run 49698108312 @ `0d0fb5bc`, ADR-0042
titlebar decision, §3/§4 divergences re-scoped with basis). Window
opens with ordered startup evidence on both
OSes, the metrics contract holds, and the titlebar/drag/controls
contract is implemented via the vendored cpui patch (ADR-0042) with
theme-following Windows caption colors. Both OS legs are verified on
real hardware: Windows 11 build 26320.10022 passes 13/13 interactive
checks (zero caption inset via the `WM_NCCALCSIZE` subclass #1046,
all caption ops, header drag, DWM), and macOS passes drag-region
move, zoom-button click, zoom/restore re-centering and traffic-light
presence (`938-macos/verify-traffic-light-fix.txt`) — that probe
also caught and fixed a real defect: traffic lights were placed one
window-height offscreen (`position_traffic_lights` measured
`frame.h` instead of the titlebar strip; PATCH.md Twentieth). The
only remaining rows are recorded divergences (focus/lifecycle
events not exposed by cpui; no reveal-timing equivalent; Windows/Linux
no-menu divergence) — the DPI row is established per `cpui-window.md`
§5 and the macOS menubar landed via PR #1224, none an unverified
behavior.**
Child issue: #1014; caption defect: #1045 (fixed, verified); macOS
traffic-light defect: found by #938 L1a probe, fixed in this branch.

## L1b — Layout Engine

Re-acceptance is in progress under the 2026-12-04 #908 revision; the
earlier "established" grading is withdrawn: the
product shell shipped interim structure (invented "Machines" /
"Workspaces" sidebar sections, one-line workspace rows, a bare tab
strip, a text-only panel tab bar, no agent shelves, no search/new-
workspace chrome, no canvas session states) that does not match the
canonical. Under ADR-0043/#1309 the visual/structural canonical is the
Pen document (`docs/design/cpui/pen-canonical.md`); the Electron-derived
semantic contract still governs behavior, states and operations where
Pen is silent. Region dimensions and per-story PASSes are not a
substitute for the real product layout. The canonical diff inventory
and dependency order live in `docs/design/cpui/shell-inventory.md`;
the 仮UI approach is abolished — only canonical-faithful product
implementation lands from here.

| Requirement | State | Evidence / gap |
| --- | --- | --- |
| Engine (cpui/taffy) | present | all surfaces lay out through `Ui` |
| Canonical region contract | established (PR #1020) | `docs/design/cpui/app-shell-layout.md` — necessary, not sufficient |
| Real product shell structure | **in progress** | sidebar (`sidebar.rs`) + workspace header/tab strip + canvas session states rebuilt per `docs/design/cpui/shell-inventory.md` §2 on `1015-shell`; right-panel chrome canonical (52px chip tabs, 17-kind `agent-details`-inclusive store, "+" 17-action menu, `PanelEmptyState` launcher, keep-mounted pumps); ⋯ pane-actions and pane context menus at canonical order incl. Details…/Copy output…; `PaneCopyDialog` ported (`pane_copy.rs` + shared `state-projections::report_copy`). Same-state Electron↔CPUI capture matrix re-run landed at `docs/design/evidence/shell-matrix/` (11 scenarios × both legs; 2026-12-06 refresh after terminal 13px metrics, `surface-grain` tile, panel `bg-background`, terminal-baseline `ink_box("Mg")` + phantom header-divider removal, traffic-light comparator mask, and canonical `MenuItem` metrics, plus a first-terminal-paint readiness gate in `capture/cpui.sh` — `compare-shell-matrix.py` mean-abs 0.17–2.19, worst rows `panel-add`/`panel-open` are dense surface-text + popup glyph/icon rasterization residuals; 2026-12-07 canonical lucide glyph pipeline `f301c20c` re-run mean-abs 0.17–2.04; refreshed again at current shell HEAD — luminance parity holds on every row). Interaction layer landed since: all four context menus with icons + clipboard items, `AgentHoverCard`, `RenameDialog`/`PaneMessageDialog`/`PaneCopyDialog`, `SidebarControl`, connection note, canvas session states, inbox organize wiring (`inbox_view.rs` live driver + agent-menu organize section + snoozed `until` meta), workspace close-confirm dialog, horizontal tab-strip scrolling (`ui.scroll().flex_row()`), T3 accent-token fixes. Surface contents landed for machines/sessions/agent-details/worktrees/mcp/usage/automations/conversations/secrets; `ContextCardTrigger` wired (card body open); tracked-scroll patch landed — right-panel overflow chevrons + active-chip scrollIntoView + left-strip overflow fade ported. `WorkspaceContextCard` staged-landed (`context_card_view.rs` — placement/popover chrome, snapshot+store-backed sections, items menu; git/scripts/checkpoints slices landed — `sliceCache` TTL port + git status/PR/projects/scripts/checkpoints reads + `scripts run` mutation). Remaining: 8 surface contents. All four drag interactions landed — tab strip + panel chip reorder (`MountCx::tab_drag`/`panel_chip_drag`), sidebar workspace reorder (`SidebarView::ws_drag`), pane drag-swap (`TerminalHost::pane_drag`) |
| Real-window evidence harness | exists | `scripts/capture/cpui.sh` — isolated `ht3cpui` fixture, real 1440×900 window, `-l` capture → `docs/design/evidence/cpui/`; `scripts/matrix/capture-shell.sh` drives the same-state Electron↔CPUI scenario matrix → `docs/design/evidence/shell-matrix/` |
| Split/resize propagation | established (code path; live evidence rides #938) | shell-level split resize works; pane rects are herdr-owned fractions — the Web canonical has **no interactive split-drag** |

**Verdict: blocked — re-acceptance required (#908, 2026-12-04).**
The rows above describe retained mechanisms from PR #1020, not accepted
product structure. Sidebar/list content, simultaneous multiple panes,
header/tabs and right-panel dock/open/close/resize/overlay must be compared
against the canonical — Pen frames for visual/structure (ADR-0043), the
Electron product path for semantics. Independent Machines/Workspaces
headings and placeholder structures are defects. The source inventory and
formal-component dependency order belong to #1015 before implementation;
required narrow mode and overflow are not optional desktop deferrals.
Acceptance needs same-SHA, same-OS/viewport/DPI/theme, same isolated
snapshot/PTY product-window side-by-side and region/element comparisons.
Story rectangles, numeric region checks and average similarity cannot
substitute. Existing canonical herdr operations remain the contract; do
not invent interactive split-drag. Child issue: #1015.

## L1c — Rendering & Input

| Requirement | State | Evidence / gap |
| --- | --- | --- |
| Tokens/theme | established mechanism; values re-based on Pen | `tokens.rs` currently resolved from `web/src/index.css`; under ADR-0043/#1309 the CPUI token *values* re-base on Pen `Variables` (`docs/design/cpui/pen-canonical.md` §3) — a `visual-change` item, not a mechanism gap |
| Icons | established | `cpui-icon-map.json`: 96 ledger icons classified, zero unresolved |
| Font resolution/metrics/shaping/CJK | **resolved on vendored line; residuals triaged** | Pen canonical fixes `font-ui`=Inter / `font-mono`=JetBrains Mono (`pen-canonical.md` §3) — CPUI font *selection* is a `visual-change` on top of the established resolution/metrics machinery. #984 merged the vendored cpui stack (font candidates + `opsz`/`wght` axes); SF Pro variable font loads and `font_probe` guards `opsz` on macOS. #1024 re-triaged the geometry residuals and fixed the entire layout-defect class (stretch/shrink-wrap, heading overlap, dialog `:has()` chrome, `sm:`-cascade font sizes, skeleton/empty-state geometry, textarea `min-h`); the refreshed 652-pair eval (`quality/harness/story/evidence/eval/summary.json`, #1051) shows **geometry FAIL 0** (608 PASS / 44 UNVERIFIED). Remaining recorded residuals are the glyph rasterization floor (swash vs CoreText anti-aliasing, pixel FAILs at `changed_fraction` ~0.02–0.05 vs the 0.02 threshold), `tracking-wide` having no text-run API, and dialog glass/backdrop-filter approximations — open diff `theme-tokens.font-metrics`, none an evaluator defect |
| Hit-testing / pointer | established | cpui pointer pipeline; vendored `Input` patch adds middle/secondary edges + held state + raw ctrl/alt (PATCH.md Fifteenth); `feed_pointer` sequences all buttons and drag-held buttons into `pointer_*`/`wheel`; live SGR encoding verification rides #938 evidence |
| Keyboard / focus | established | chords dispatch wired (#1006); `FocusTarget` producer landed — `Ui::focused_text`/`focused_in_popup` probes + host terminal-focus flag guard the pane-focus chord with the Web editable/dialog/menu/palette semantics (one-frame lag, same as IME); host-side single-owner focus flag is the focus action; window blur = OS key-delivery boundary |
| IME | **wired; real-OS verified on macOS + Windows** | vendored `CustomOptions::ime()` + `ime_caret` patches (PATCH.md eighth/seventeenth) let the focused `ui.custom` mount be the frame's IME target with a **cell-grid caret anchor** (`ImeAnchor` → `ime_caret`, one-frame lag); `feed_input` drives `composition_start`/`composition_end` and the host latches `ImeView`/`ImeViewHide` into a marked-text overlay drawn over the cell grid (#1037, GPUI `.ghostty-composition` parity). Commits/preedit flow through `input.text`/`preedit`. **Real-OS composition verified on both targets**: macOS (Kotoeri RomajiTyping, isolated `hoximeime` session, `cat` pane, `scripts/cpui_ime_verify.swift`) and Windows 11 (MS-IME, isolated `hox938ime` session, line-echo pane, `scripts/cpui_ime_verify.ps1` via interactive scheduled task) — `Ime::Enabled` → `Preedit` sequence → `Commit` in the `CPUI_TRACE` stream on both, marked-text pixels drawn (652 px macOS / 8154–10893 px Windows window diff), zero pty output during composition, committed text echoed by the pane and read back via `herdr pane read`. Evidence: `docs/design/evidence/938-ime/{macos,windows}/` |
| Clipboard | **established** | selection→`ui.copy_text` + platform paste chord → `paste_text` (`pane.send_input`, #434 bracketed-paste parity); `feed_keys` drops the chord's own key event |
| Pointer capture | **established** | `HostRequest::PointerCapture` latches per mount; `ui.grab` re-asserted every frame until primary release (DOM parity) |

**Verdict: PARTIAL — pointer capture, clipboard, keyboard/focus,
pointer-button coverage and the font stack are established on the
vendored line; the only remaining font residuals are the glyph
rasterization floor and unmodeled `tracking-wide`/dialog-blur
approximations (open diff `theme-tokens.font-metrics`); IME device
verification is done on both real OS targets.** Contract:
`docs/design/cpui/rendering-input.md`.
Child issue: L1c rendering/input foundation (PR #1021).

## L1d — Terminal Foundation (#938)

| Requirement | State | Evidence / gap |
| --- | --- | --- |
| cell-grid render + input/IME/selection/mouse/attach code | established | `terminal-{core,render,surface}`, `terminal/attach.rs`; 12 `terminal.*` capabilities ledgered |
| Real pty attach in product window | established | `TerminalHost` mounts per visible pane; live run verified subscribe → `terminal_data` inbound → `terminal_resize` on offscreen resize (13/13 checks, below) |
| Isolated-session live evidence | **established** | `crates/ui-cpui/tests/terminal_live.rs` (`HERDR_UI_LIVE_SESSION`-gated, `pane_ops_live` precedent): real `ProductApp` + `Offscreen` + `inject_input` against an isolated herdr session's real PTY — **13/13 checks**: attach lifecycle, cell-grid pixels (lit_px 1369, FillText ops), click focus, keys→pty, paste via `pane.send_input`, primary-drag selection text, `link.hover-activate` (echoed URL → pointer hover → debounced `pane.link.resolve` → `link_regions_active` → press/release same cell → `pane.link.activate` → `HOXAY_CPUI_URL_OPENER` recorder fired with the URL — full #751 chain on the real path), wheel scroll vs server `offset_from_bottom`, window resize→`terminal_resize`, and `ime.preedit` (injected `Input.preedit` → `composition_start`/marked-text overlay latched with cell-grid anchor `x=103.85,y=56.53`, `ime_draws` delta > 0), plus `kitty.draw_image.upstream_gap` and `focus_reporting.upstream_gap` — gap-signature probes that pass only while the known upstream attach-client gaps hold (herdrdev/herdr#6453: TerminalAttach clients never receive Kitty graphics; herdrdev/herdr#6452: no mode state or focus events) and fail loudly once either gap closes — and `attach.inbound` data-flow forensics. Evidence: `docs/design/evidence/938-live/` (JSON + PNG + replayable `attach-stream.bin`). **Root-caused + fixed a real defect**: `GhosttyScene::render()` emits delta rows for retained canvases; cpui's `ui.custom` framebuffer clears each frame, so `TerminalSurface` now renders `render_full()` — every frame repaints the whole grid. Run: `HERDR_UI_LIVE_SESSION=<isolated> cargo test -p ui-cpui --test terminal_live`. **Windows leg verified on real hardware** (UUU devnode, Win11, isolated session `hox938win`): same 10/10 PASS — evidence `docs/design/evidence/938-live/windows-*`; the resize check's server-side winsize probe is platform-conditional (`stty size` on Unix, `[Console]::WindowWidth`/`WindowHeight` on Windows conpty). The `link.hover-activate` check is platform-portable and **verified on the Windows leg too**: 11/11 PASS on UUU (Win11, isolated `hox938win`, real conpty) — the opener routes `cmd.exe /c link-opener.bat` through `HOXAY_CPUI_URL_OPENER_ARGS` and recorded the URL (`windows-link-opened.txt`) |
| IME view/anchor host surface | **established; device check passed on macOS + Windows** | marked-text overlay + cell-grid caret anchor ported (#1037); `terminal.input-ime.view-wiring` diff records the port. Real-OS composition verified on both targets: macOS Kotoeri RomajiTyping (`scripts/cpui_ime_verify.swift`) and Windows 11 MS-IME (`scripts/cpui_ime_verify.ps1`, UUU interactive session) — preedit→marked-text overlay→commit→pty echo on each; evidence `docs/design/evidence/938-ime/{macos,windows}/` |
| Pointer capture / frame-clock bell-dot / clipboard sink / link gestures | established | pointer capture latch + `ui.grab` (#1016-era), OSC 52 + selection clipboard sink (#1031), bell-dot 900 ms indicator (#1031), `pane.link.resolve` hover probe → `set_link_regions` → click-open with is-link cursor (#1035) — all `terminal.*` diffs resolved |
| Windows real-machine attach | established | device-lab-win (Win11 26320, managed hardware) instrumented run root-caused **#1047**: the duplicated pipe handle's pending synchronous `ReadFile` serialized the concurrent `WriteFile`, so `TerminalHello` never left and attach stalled at `attach_stale` with 0 bytes; fixed with `FILE_FLAG_OVERLAPPED` + per-call `OVERLAPPED` events (`7379e718`, PR #1054). Verified end-to-end: `link.tx_done` → `link.welcome` → observe-mode attach → `client resize 168×62` → 10,992-byte first `Terminal` frame → rendered colored output (server log: `terminal observe client connected`); no `event_loop_stall` forensics after the fix |
| Mirror panes | recorded not-started | `terminal.mirror` cpui leg is `not-started` + open diff `terminal.mirror.no-consumer`: no UI consumes `pane.read` mirror render on any leg (`herdr-parity.md`); the never-rebuild-from-read invariant holds by construction until a real non-attachable-pane scenario defines the contract |

**Verdict: PARTIAL — core path established.** The attach → render → input →
selection → scroll → resize loop plus link gestures, clipboard, bell-dot and
the IME composition surface are proven on a real PTY in the product window
path. IME composition is verified on a real OS input method on both
targets (macOS Kotoeri RomajiTyping, Windows 11 MS-IME —
`docs/design/evidence/938-ime/{macos,windows}/`); the mirror-pane
contract (no consumer exists on any leg — maintainer disposition)
remains. Gate owner: **#938**.

## L2–L5 — frozen

L2/L3 components strictly necessary for the real L1b shell are built as
formal lower components within #1015, in dependency order. Remaining L2
Primitives re-audit, L3 Composite and L4 surface re-fit wait for accepted
prerequisites; L5 application integration waits for accepted L1–L4. The #939 surface
ports remain valid *staged reference ports* (prop-driven fixtures, story
evidence) but their product-path equivalence is exactly what L2–L4 must
re-judge — existing story PASSes are not layer-gate evidence.

## Child-issue decomposition

| Gate | Issue | Notes |
| --- | --- | --- |
| L1a | #1014 | native window contract: titlebar/frame, window ops, focus/lifecycle, DPI, OS diff |
| L1b | #1015 | canonical region contract + real split/scroll layout replacing fixed cells |
| L1c | #1016 | font resolution fix (SF Pro load or sanctioned fallback contract), IME path, pointer capture, focus model |
| L1d | #938 (exists) | isolated-session live evidence + open `terminal.*` diffs |

L2–L5 decompose after L1d closes, per the revision's ordering.
