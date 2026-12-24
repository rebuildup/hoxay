# CPUI product-shell canonical diff inventory (issue #1015 re-acceptance)

2026-12-04 #908 revision: the interim "仮UI" approach is abolished. Every
stage ships only canonical-faithful product implementation; unimplemented
parts are tracked here and in the port ledger, never replaced by invented
headings, sections, rows, actions or pseudo-panels. This document is the
正本差分 inventory and the 正式構造 dependency order the re-acceptance
requires before L1b can be re-established.

正本 (canonical): the Electron product sources —
`web/src/AppShell.tsx`, `SidebarChrome.tsx`, `WorkspaceSidebar.tsx`,
`WorkspaceRow.tsx`, `AgentRow.tsx`, `agents.ts`, `WorkspaceHeader.tsx`,
`TabStrip.tsx`, `WorkspaceCanvas.tsx`, `canvasState.ts`, `view.ts`,
`rightPanelStore.ts`, `RightPanel.tsx`, `web/src/components/ui/layout/sidebar.tsx`,
`docs/design/ux/app-shell.md`, `docs/design/ux/info-architecture.md`.

**Authority note (ADR-0043, #1309):** this inventory remains the
*semantic/behavioral* canonical — component roles, state machines,
operations and information contract. The *visual/structural*
canonical for CPUI is the Pen document; the node-level map is
`docs/design/cpui/pen-canonical.md`. Where the two disagree on
appearance, follow Pen; where Pen is silent, this inventory governs.

Comparison basis: **Electron current product only** for semantics;
Pen frames for visuals. Existing GPUI/CPUI simplified renderings are
not a reference.

## 0. Progress log (branch `1015-shell`)

- `7f413c8f` — §1.2/§1.3 sidebar landed: `crates/ui-cpui/src/chrome/sidebar.rs`
  live `WorkspaceSidebar` (chrome header + history + machine pill,
  search + new-workspace, flat/foldered workspace list, two-line
  `WorkspaceRow`, agent shelves Attention→Settled with `AgentRow` +
  progressive disclosure, attention/settings footer). Interim
  "Machines"/"Workspaces" headings deleted from `shell.rs`.
- `558dcb45` — §1.4 header landed: `WorkspaceBreadcrumb`
  (machine › `workspaceTitle · branch`), `TabStrip` pills with
  `AgentIdentityIcon`/close/new-tab, focused-pane summary +
  `AgentStatusBadge`, Zoomed button, split right/down actions,
  overflow "⋯" trigger. Empty header until workspace+active tab.
- `ac302ead`+`c9a4dda1` — `scripts/capture/cpui.sh`: real 1440×900
  `hoxay-cpui` window against the isolated `ht3cpui` fixture (same seed
  as `ui-electron.sh`/`capture-gpui.sh`), AX raise + `-l` capture;
  first captures at `docs/design/evidence/cpui/`.

- `0e93bc86` — §1.6 panel chrome: renders on `isOpen` incl. zero
  surfaces (`PanelEmptyState` "Open a surface"), 52px chip tab bar
  (surface icon + title + active accent/ring + ×), "+" add trigger,
  "Hide panel" via `set_panel_open`.
- `5a28940e`+`ddc44619` — §1.5 session states: `SessionHub::connecting`/
  `has_session` + `BridgeHost::pending_machines`/`has_session` expose the
  resolver inputs; `resolveCanvasSession` ported with canonical
  status/`Empty` presentations and Reconnect/Retry (`machine_connect`),
  Open Connections (settings route), New workspace (`workspace.create`)
  actions. Recorded: no WS `connection` state (in-process → "open"),
  probe ≈ `is_summary`.

- `e20e346d` — §2.6 harness: `scripts/matrix/capture-shell.sh` runs the
  same-state matrix (fresh `ht3cpui` fixture per scenario → herdr
  mutations → canonical UI-state spec fanned out to CPUI
  `hoxay-cpui-ui-state.json` and Electron `localStorage` injection →
  real-window CPUI capture + headless-Chrome Electron-leg capture).
  `capture-cpui.sh` gained `CPUI_SCENARIO`/`CPUI_KEEP_FIXTURE`/
  `CPUI_UI_STATE_JSON`/`CPUI_WINDOW_SIZE`/`CPUI_XDG_STATE_HOME`/
  `CPUI_APP_BIN`; `capture-electron-state.ts` gained
  `ELEC_UI_STATE_JSON`/`ELEC_VIEWPORT`/`ELEC_SELECT_WORKSPACE`/
  `ELEC_CDP_PORT`; `hoxay-cpui` gained `HOXAY_CPUI_WINDOW_SIZE`.

- 2026-12-04 — §2.6 first matrix landed at
  `docs/design/evidence/shell-matrix/` (9 scenarios × both legs; CPUI
  leg built from clean worktree `hoxay-1015-matrix` @ `e20e346d`
  because the main checkout had unrelated in-flight Rust edits —
  `CPUI_APP_BIN` exists for exactly this). All captures committed as
  WebP + `manifest.json` per the evidence policy (raw PNGs stay
  local). Quantitative read (no vision model available — luminance
  profiles, not eyeball review):
  - **Geometry parity holds**: sidebar right edge and right-panel
    left edge land at the same device-px positions on both legs
    (sidebar ~500–600px, panel opens at ~x1800 with ~540 CSS px
    width — the §1 width contract).
  - **Finding — chrome surface luminance divergence**: CPUI sidebar/
    panel surfaces measure ~3× the Electron leg's mean luminance
    (≈18 vs ≈6 sidebar, ≈20 vs ≈3.5 panel, sampled column profiles).
    Suspect theme surface-token mismatch, not layout. Needs a visual
    pass to name the exact token.
  - Canvas/terminal pixels verified present and identical in count to
    the previously verified fixture capture (the "black canvas" was a
    sampling-region artifact, same correction as below); `split-right`
    shows terminal content on both legs.
  - `panel-open` has the largest pairwise pixel delta (mean-abs ≈11)
    — expected while panel surface contents differ; keep-mounted
    (`panel-keep`) matches `single` exactly on both legs.
  - `multi-machine` used a seeded unreachable SSH endpoint in the
    shared `XDG_STATE_HOME` registry + bridge restart; both legs render
    the machine folder state.

- 2026-12-04 (later) — §1.4/§1.5/§1.6 interaction layer landed:
  - `agent-details` is the 17th right-panel surface kind
    (`RightPanelSurface::AgentDetails`, id `agent-details:{pane}`,
    pane-scoped validation `id.starts_with("agent-details:")` +
    `pane_id`, excluded from `openable_kinds` like git/checkpoints).
  - `panel_add_actions` emits the canonical 17-item "+" order from
    `RightPanel.tsx` `allActions` (Source Control, Agent details,
    Projects, Project Scripts, Checkpoints, Worktrees, Automations,
    Conversations, Usage, Artifacts, Handoffs, Sessions, Controls,
    Text Generation, Secrets, Machines, MCP); `panel_add_menu` is the
    anchored overlay with light-dismiss calling `store.open_surface`;
    `panel_empty_state` renders the "Open a surface" launcher rows via
    shared `add_action_row` chrome; panel renders whenever `is_open`
    (zero surfaces → launcher); keep-mounted data pumps already live,
    only the active surface paints.
  - `pane_actions_menu` (⋯) rewritten to the canonical
    `WorkspaceHeader.tsx` order: Split right/down, Swap pane, Focus
    next pane, Close pane, Zoom/Unzoom, Rename tab, Rename pane,
    Prompt agent…/Send text to pane…, Details…
    (`agent-details:{pane}`), separator, then the 16 surface items in
    canonical ⋯ order (Source Control first; scripts/worktrees/
    projects order differs from the "+" menu), then Close tab with **no**
    separator — canonical has none.
  - `pane_context_menu` rewritten to canonical
    `WorkspaceCanvas.tsx` order: Focus, Split right, Split down,
    Zoom/Unzoom, Details…, Copy output…, separator, Close pane; the
    invented "Rename…" item is gone.
  - `PaneCopyDialog` ported: new `crates/ui-cpui/src/state/pane_duplicate.rs`
    (`PaneCopySession`, `cpc-` request ids, bounded transcript paging
    via `rebuildup.conversations` `history` ≤8×200, scrollback
    `text_of` ranges via `TerminalHost::scrollback_input`, deferred
    `agent.read` fallback 400 lines, clean-copy box-drawing strip,
    persisted `copyStartPattern`/`copyEndPattern` terminal settings,
    candidate list + notes + preview + Close/Copy footer). Candidate
    builders moved to `state-projections::report_copy` (shared with
    the GPUI leg); `BridgeHost` gained `copy_pane`/`copy_session`;
    `ShellView` partitions `cpc-`/`wt-` passthrough frames and drains
    `open_surface`/`copy_pane` bridge requests; ⌘B gate covers the new
    overlays.
  - Verified: `cargo check`/`cargo test -p ui-cpui -p state-projections`
    green (247+22 tests), herdr-ui suite green (one flaky
    `link_probe_debounces` passed on rerun), `./scripts/ci.sh` green
    after restoring the L1b ledger verdict keyword.

- 2026-12-04 (later still) — `agent-details` surface content wired:
  - `SurfaceDataHost::ensure_agent_details` ports `usePaneDiagnostics`
    (issue #390 hook behind #922 surface): whitelisted
    `pane.process_info {pane_id}` always, `agent.explain {target}` +
    `agent.read {target, lines:30, format:text, strip_ansi:true}` only
    for agent panes (`Boolean(pane?.agent)`); once per
    `(machine, paneId, isAgent)` signature, dep-flip resets every slot
    like the effect cleanup, and a pane leaving the snapshot resets
    the entry (`paneId === null` arm) so reopen refetches.
  - `agent_details_surface` in `shell.rs` renders the canonical
    `AgentDetailsSurface` tree: `SurfaceEmpty` "Pane unavailable" for a
    closed pane; `p-3 gap-3` scroll column; `AgentStatusBadge` +
    "{Label} pane details" header; `Details` section (machine,
    workspace, tab, pane, terminal, title fallback chain
    `terminal_title_stripped ?? terminal_title ?? title`, label,
    agent, agent name, cwd, foreground cwd, agent session, scroll,
    state/completion seq, revision); `Process` section
    (`process info unavailable: …` / `SurfaceLoadingRows` /
    shell pid + tty + `PaneProcessRow` rows); `Agent state` section
    for agent panes only (filtered `agent.explain` scalar entries +
    `agent.read` `<pre>` block with truncated marker).
  - Verified: `cargo check`/`cargo test -p ui-cpui` green (247 tests).

- 2026-12-04 (later still) — `worktrees` surface wired end-to-end:
  - `SurfaceDataHost` worktrees leg ports `WorktreesSurface`'s
    `useState` slots: `WorktreesUiState` per scope (`request_key`,
    keyed `outcome`, `inflight`, `reload`, `error`, `busy`, keyed
    `confirm`, `force_remove`) + `ensure_worktrees` (canonical
    `listParams`/`requestKey` — `workspace.worktree` →
    `{workspace_id}`, else first pane `foreground_cwd ?? cwd` →
    `{cwd}`; one `worktree.list` per key, reload after mutations),
    `worktrees_action` (`click:Open|Focus|Remove:{path}` →
    `worktree.open {workspace_id: source ?? workspace, path, focus}`,
    confirm-gated `worktree.remove {workspace_id: open_workspace_id,
    force}`, `worktree.create {workspace_id: source ?? workspace,
    branch?/base?/label?, focus}` reading real form fields),
    `worktrees_mutation_result` (canonical `run().finally` — busy
    clear, verbatim error, `load()` on success, confirm reset on
    remove), `worktrees_props` (all canonical derivations:
    `current`-gate, `loading`, `createDisabled` incl. the #417
    dead-action guard, `repoName`, keyed `confirmEntry`).
  - `components/worktrees_surface.rs` — full canonical port: header,
    `SurfaceLoadingRows`/`SurfaceEmpty` arms, error `Alert`s, entry
    rows (branch glyph, title/branch/`StatusBadge` set,
    `hover:bg-accent/50`, ghost `xs` Open|Focus/Remove buttons),
    create form with REAL `ui.text_input`s bound to
    `MountCx.worktrees[scope]` (scope-keyed — `node_counter` never
    resets on the product path), remove-confirm `Dialog`
    (`max-w-md`, force `Switch` label row, Cancel/destructive
    Remove). `WorktreesGlyph`/`WorktreesDialogBody` registered.
  - Shell wiring: keep-mounted pump arm, active render arm,
    `click:*` routing for `active_kind == "worktrees"`, and per-frame
    `worktrees_retain_scope` + `cx.worktrees` sweep (canonical
    unmount parity — `right_panel` isn't called while closed).
    `surface_icon("worktrees")` corrected to `IconName::GitBranch`
    (canonical `GitBranchIcon`).
  - Recorded diffs: dialog backdrop/Escape/X dismiss unwired (same
    gap as sessions dialogs); description `<span class="font-mono">`
    collapses into the run text; `DialogPanel` `p-6`/`space-y-4`
    approximated as `p(24)`/`gap(16)`; `border-t` → 1px hairline row.
  - Verified: `cargo check`/`cargo test -p ui-cpui` green (251 tests,
    4 new worktrees gating/props tests).

- 2026-12-04 (night) — §2.6 chrome-token finding resolved + matrix re-run:
  - `0dc2c04c` scoped the dark `sidebar*` tokens to the canonical
    `[data-app-sidebar]` block (`web/src/index.css:441-463`): true-black
    surface, scoped foreground/muted/control + 8%/11% contrast-fg row
    mixes — previously the global `--card` (#111) stack, which floated
    the sidebar lighter than the Electron leg. Surfaces outside the
    sidebar scope (settings modal nav) keep global `--sidebar` values
    via new `sidebar_global_*` tokens; light scope is identical in
    both scopes (same zinc scale).
  - Matrix re-run at `0dc2c04c` (CPUI leg via `CPUI_APP_BIN` from the
    clean `hoxay-1015-matrix` worktree, now tracking the same commit);
    all 9 scenarios re-captured and WebP/manifest regenerated.
  - Luminance re-measure (sidebar band, sampled column profiles):
    CPUI ≈1.3–2.9 vs Electron ≈3.7–6.8 across scenarios — the ~3×
    divergence is gone. Residual ≈3-level delta is the Electron leg's
    own chrome lift (renders ≈#030303 over the canonical #000 scope,
    likely a translucent chrome layer); sub-perceptual, recorded not
    chased.
  - §2.6 same-state re-run against the new interaction layer
    (`e3b348a2` pane menus / panel add flow / PaneCopyDialog) is now
    landed — see `docs/design/evidence/shell-matrix/`;
    `scripts/matrix/compare-shell.py` reproduces the per-scenario
    parity table (mean-abs diff, sidebar-band luminance, lit fraction)
    from the raw PNGs.
  - `pane-menu` scenario caveat — RESOLVED (`07de8d33`): the CPUI
    capture showed the ⋯ DropdownMenu pinned top-left over the
    sidebar (popover #111 fill, ~20 item rows). Root cause was
    capture-path-only: `capture-action` fired during the first
    rendered frames where `Response::rect()` still returns the
    documented empty last-frame rect, so the stored anchor
    degenerated to the window origin and never re-anchored. The fix
    keeps the action pending until the trigger reports real bounds.
    Re-capture at `72b4e197` shows the menu anchored below the
    trigger like the Electron leg.
  - Same review found a real layout divergence: canonical `TabStrip`
    root is `flex-1` (`TabStrip.tsx:89`), absorbing free header width
    so the focused-pane summary + ⋯/split cluster sit at the right
    edge; the port sized the strip to content, packing the whole
    action cluster against the tabs. Fixed with `.w_fill()` on the
    strip row — verified: menu now anchors at the right edge
    (x≈1225–1422 logical) matching Electron (≈1280–1380).
  - Final full-matrix refresh at `2b21e675`/`864c5225`: all 10
    scenarios (incl. `pane-menu`) re-captured via `CPUI_APP_BIN` on
    the clean matrix worktree; WebP + manifest regenerated. Latest
    `compare-shell-matrix.py` table: mean-abs diff 1.26–9.86
    (`panel-open` 9.86 stays the largest residual — surface-content
    delta already noted in the first-run entry above), `pane-menu`
    4.44,
    sidebar-band luminance parity holds across all rows.

- 2026-12-04 (later) — `agent-details` surface + `SidebarControl`:
  - `agent-details` surface content wired (`75ae0139`):
    `SurfaceDataHost::ensure_agent_details` ports `usePaneDiagnostics`
    (issue #390 hook behind the #922 surface): whitelisted
    `pane.process_info` always, `agent.explain` + `agent.read`
    (30 lines, strip_ansi) only for agent panes; once per
    `(machine, paneId, isAgent)` signature, dep-flip and pane-closed
    resets match the canonical effect. `agent_details_surface` renders
    the canonical tree — `SurfaceEmpty` fallback, badge header,
    Details/Process/Agent-state sections.
  - `SidebarControl` trigger completed: overlay at
    controls-left/`ml-px` centered in the 52px topbar (28px control),
    icon swaps `Icon::PanelLeft` ↔ `Icon::PanelLeftClose` (canonical
    lucide) with
    `sidebar_open` matching `SidebarTrigger`'s
    `PanelLeft`/`PanelLeftClose`; the panel "Hide panel" button uses
    the same `SidebarCollapsed` glyph for canonical
    `PanelLeftCloseIcon` (icon-map entry deferred→approx). "Hide panel"
    + "Scroll tabs left/right" tooltips landed via `ui.tooltip`;
    `aria-pressed` recorded as unported.
  - Panel tab bar chips brought to canonical metrics: `h-6` chips
    (`pl-1 pr-1.5 gap-0.5`), inner button `px-1.5 py-0.5 gap-1.5`,
    icon 14px, title `text-xs` capped at `max-w-36` (clip approximation
    — cpui text has no max-width, same recorded diff as tab_strip),
    close affordance always painted at `icon-xs` 24px/12px per the
    tab_strip hover-gating convention, "+"/"Hide panel" resized to
    `icon-xs` 24px boxes, strip paddings `pl-2 pr-1.5 gap-1`.
    Horizontal scrolling landed via `ui.scroll().flex_row()` (cpui
    0.1.2 scroll areas go horizontal after `flex_row`); overflow
    chevrons (`max(120, viewport*0.75)` paging, edge-tolerance
    disable) and active-chip `scrollIntoView` nearest landed on the
    vendored tracked-scroll patch (`scroll_tracked`/`scroll_metrics`/
    `set_scroll_offset`, cpui PATCH.md #22); inactive-chip ×
    hover-reveal landed via `PanelState::panel_chip_hover` (same
    one-frame-lag pattern as `MountCx::tab_hover`). Tab
    drag-reorder remains open.
  - Workspace-header ⋯ menu parity pass (review findings, fixes
    landed in the working tree): "Focus next pane" now resolves
    `nextPaneInReadingOrder(tabPanes, layout, focusedPane)` and calls
    `pane.focus` (canonical `WorkspaceHeader.tsx` `focusNextPane`)
    instead of `pane.focus_direction {"right"}`; pane-scoped rows
    (Rename pane / Prompt agent… / Details…) render disabled rather
    than hidden when no pane is focused (`disabled={!focusedPane}`);
    "Close pane" drops the destructive/red styling (canonical renders
    it plain). The agent check now matches canonical truthiness —
    `agent.as_deref().is_some_and(|a| !a.is_empty())` — so an
    empty-string provider falls back to "Send text to pane…"
    (`cb33ab34`). Pane-scoped target resolution is
    now canonical: `panel_focused_pane` (state-projections) ports
    `RightPanel.tsx` `focusedPane` — `snapshot.panes.find(
    layout.focused_pane_id)` across all panes, then `view.focusedPane`,
    no `snapshot.focused_pane_id` fallback — and feeds the panel "+"
    menu, the panel surface scope and the ⋯ pane-actions menu.
  - §1.3 machine-folder context menu landed: secondary click on a
    `MachineFolderHeader` opens Connect (`machine_connect` client
    frame, offline only) / Disconnect (`machine_disconnect`, new
    `BridgeHost` method) / "New workspace here"
    (`workspace.create`+`focus`) — canonical
    `WorkspaceSidebar.tsx` `ContextMenu`; item icons canonical lucide
    since 2026-12-07.
    `newWorkspace`'s `ensureMachine`+`navigate("#/")` tail now lands on
    every create path — `new_workspace()` in sidebar.rs sends
    `machine_connect` before `workspace.create` and the `#/`
    navigation rides `pending_nav` (search-block "+", empty-state CTA,
    folder + row context menus); the canvas empty-state CTA arms in
    shell.rs do the same via `ensure_machine` + direct navigate.
  - WorkspaceRow context menu brought to canonical order + icons +
    Copy workspace ID (`ui.copy_text` — the earlier "no clipboard API"
    note was stale; `pane_copy`/`terminal_host` already use it):
    Focus/Rename…/New workspace here/Copy workspace ID/Close.
  - AgentRow context menu landed with the organize section:
    secondary click opens Focus (select+navigate+`pane.focus`),
    Details… (`agent-details:{pane}`, hidden without a pane),
    the plugin-backed organize items (Restore/Settle/Snooze
    presets or the unavailable-reason row, driven by
    `inbox_view.rs`), Copy pane/workspace ID.
  - `AgentHoverCard` landed: hovering an agent row publishes the
    card props + anchor each frame (per-frame reset → hides on
    leave), rendered right-anchored via the component-harness
    `render_agent_hover_card`. Approximations recorded: immediate
    show (no canonical open delay), solid popover surface (no
    glass/backdrop), no 16px side offset.
  - Workspace close confirmation landed: the context-menu Close
    item gates on `settings.general.confirmCloseWorkspace` +
    `pane_count > 0` (canonical `requestClose`, issue #85) and opens
    a centered dialog — "Close workspace" title, quoted
    `workspaceTitle` + pluralised pane count, Cancel ghost +
    destructive confirm → `workspace.close`; Escape/backdrop
    dismiss, vanished workspace drops the dialog.
  - Header split right/down icon buttons now render at ≥640px
    unconditionally with the canonical `disabled` treatment
    (opacity-50, no hover/click) when no pane is focused —
    previously absent, diverging from `HeaderIconButton
    disabled={!focusedPane}`. `header_icon_button` gained an
    `enabled` param; `ContextCardTrigger` landed (persisted open
    flag; card body still open).
  - Accent-token defect fixed: `cpui_theme` maps engine
    `accent`→`primary`, so `ui.theme().accent` painted selected
    workspace/panel tab chips and `AddAction` hovers solid blue
    (visible in captures as a ~220×60px primary block). All four
    shell call sites + the command-palette rows now use the T3
    `accent` token / canonical `foreground/[0.04-0.09]` alphas —
    verified by re-capture (blue block gone, pill subtle).
- 2026-12-05 — `ContextCardTrigger` + `panel-add` §2.6 leg:
  - `ContextCardTrigger` wired (`4fdb802e`): 28px `icon-sm` header
    button between the split buttons and "⋯" — `Icon::Info`,
    ghost → `bg-secondary` while open, `disabled:opacity-50` without
    a focused pane, toggles `ContextCardStore` (the existing
    `context_card.rs` port, `herdr-t3:context-card:v1`) on scope
    `${machine}\n${workspace_id}`. `ShellView.context_cards` owns the
    store (survives `MountCx` theme-flip rebuilds). "Context" tooltip
    unported like sibling header buttons; the card body
    (`WorkspaceContextCard`/`PaneContextCard`) remains the §1.5 gap.
  - `panel-add` interaction scenario added to
    `capture-shell-matrix.sh` (11th leg): panel open on
    machines+sessions, `hoxay-cpui:capture-action: "panel-add"` fires
    the "+" add-surface `MenuPopup` at its real anchor rect (same
    first-frame `Response::rect` guard as `pane-menu`); the Electron
    leg clicks `[aria-label="Add panel surface"]` via `ELEC_ACTION`.
    Captured both legs; `compare-shell-matrix.py` row: mean-abs diff
    9.89, lit% 1.6 vs 1.5, sidebar-band luminance parity — menu region
    ~1.8× lit density vs `panel-open` baseline confirms the popover
    painted. Note: window-id resolution needed `CPUI_SETTLE_MS=20000`
    under load (load avg ~10–15, concurrent capture session); the
    4s default + 5×1s retry budget can be too tight on a busy host.

- 2026-12-05 (later) — `usage` surface wired end-to-end (#417):
  - `SurfaceDataHost` usage leg ports `UsageSurface`'s container
    chain: `usage: UsageStore` (the existing `usage.rs` port —
    plugin_list → skew → capability → `quota`, quota failure keeps
    `ready` + `quotaError`), `usage_dialogs: HashMap<String,
    UsageDialog>` per machine (filter text, dimension, capability
    probe, three lazy `UsageSection` slots), `usage_refreshing`
    (canonical local `useState`), `usage_status` lifecycle map.
  - `ensure_usage` per frame: `stateKey`-named filter-input readback
    (`MountCx.named_inputs` — new plumbing: `next_input_state` honors
    a `stateKey` prop so editing state survives `node_counter`
    non-reset on the product path) → `note_filters_changed` debounce;
    `usageCapability` probe through the store's 30 s/10 s TTL cache;
    store refresh on `loading` + mounted `refresh_due` heartbeat;
    `sections_due` → three `plugin_call`s (`usage`/`cost`/
    `divergence`, `USAGE_AGGREGATION_TIMEOUT_MS` = 60 s) under the
    issued options signature.
  - `usage_sync_machines` = `initUsage` (online → refresh,
    offline|disabled → drop, first-sight/prune); `usage_action`
    routes `click:Refresh usage`; result handlers mirror the TS
    gate chain incl. `plugin_herdr_skew`, `capabilityOk`,
    `describeUsageError` with `error.fields` hints, `plugin_bad_output`
    on unparseable docs, and the issued-key stale drop (TS
    `cancelled` cleanup). Section errors keep the prior report
    (canonical `.catch` sets error only).
  - `usage_props` serializes the full `FixtureProps` shape (~400
    lines of snake_case JSON; `quotaError` camelCase per
    `StateProps`) — quota providers/hubs/windows, usage
    totals/breakdowns/coverage/cache-tokens, cost block + pricing,
    divergence comparisons.
  - Shell wiring: keep-mounted pump arm, `usage_sync_machines`
    beside `mcp_sync_machines`, active render arm →
    `usage_surface()` → `usage_surface::render_fixture`, `click:*`
    routing for `active_kind == "usage"`.
  - Recorded diffs: breakdown-dimension `Select` is closed-trigger
    only (canonical `SelectContent` unmounted on both legs — the
    dimension prop is prop-driven, changes unwired); filter edits
    that resolve to identical aggregation args do not refetch
    (canonical refetches on object identity — strictly fewer RPCs,
    same rendered args); `UsageSurfaceFixture`'s `machine` prop is
    product-injected for `stateKey` scoping.
  - Verified: `cargo check`/`cargo test -p ui-cpui` green (276 tests,
    6 new usage gating/props/stale-key tests).

- 2026-12-05 (later still) — `automations` surface wired end-to-end
  (#362):
  - `SurfaceDataHost` automations leg ports `AutomationsSurface`'s
    container chain: `automations: AutomationsStore` (the existing
    `automations.rs` port — `plugin_list` → enabled →
    `plugin_herdr_skew` → capability → `list`, 15 s snapshot-refresh
    throttle, last-good tasks retained on refresh failure),
    `automations_dialogs` per machine (`AutomationsDialog`: capability
    probe, expansion + lazy runs, pending confirm, busy flags),
    `automations_refreshing` (canonical local `useState`),
    `automations_status` lifecycle map, `automations_notices` →
    `pushNotice` toast queue.
  - `ensure_automations` per frame: mounted refresh heartbeat +
    `refresh_due`; `automationsCapability` probe through the store's
    30 s/10 s TTL cache; lazy `runs --task <id> --limit 20` for
    expanded rows (`begin_runs`/`end_runs`/`apply_runs` carry the TS
    `cancelled` collapse guard).
  - `automations_sync_machines` = `initAutomations` (online →
    refresh, offline|disabled → `states.delete` via prune exclusion,
    first-sight/prune + dialog/refreshing retain); `automations_action`
    routes `click:Refresh automations`, `click:Reconcile missed
    runs`, `click:task-toggle:{id}` (disclosure), `click:{Disable|
    Enable|Run now|Delete}:{task_id}` (button `eventId`), and the
    `:pending-confirm`/`:pending-cancel` dialog footer.
  - Mutations mirror `runMutation`: `set-enabled`/`run-now`/`delete`
    confirm-gated via `open_pending` (Enable mutates directly),
    `busy_task`/`reconcile_busy` claim, `finally` clears all flags;
    success pushes the canonical done text (`task enabled`/`task
    disabled`/`manual run recorded`/`task deleted`) then refreshes;
    reconcile parses the plugin-reported `materialized` count
    (`badOutput("reconcile")` on missing/non-numeric) and pushes the
    "Reconcile: N missed run(s) materialized" notice; failures push
    `Mutation failed`/`Reconcile failed` + `mutationErrorText`.
  - `automations_props` serializes the full `FixtureProps` shape —
    `state.status` tagged union, task rows (schedule `type` key,
    `run_count`/`missed_total` f64→u64, driver state/detail), `cap`
    `{commands}` for the fixture's allowlist ∩ `MUTATION_COMMANDS`
    gating, `runsByTask` tagged views, `pending {taskId, kind}`,
    `busyTaskId`.
  - Fixture emit updates (`components/automations_surface.rs`):
    disclosure canvas records `click:task-toggle:{task_id}` (was
    evidence-only `click:{label}`); the three row action buttons and
    both pending-dialog buttons carry `eventId`s so `button.rs`
    emits the routed `click:{label}:{eventId}` shapes.
  - `lib.rs` gained `pub mod automations` — the store port existed
    but was never compiled into the crate; its 23 unit tests now run.
  - `BridgeHost::for_test()` (`#[cfg(test)]`) extracted from the
    bridge_host test helper so surface_data tests can drive
    bridge-taking result handlers.
  - Recorded diffs: rapid collapse→re-expand can land a stale `runs`
    result (canonical `runsSeq` guard unported — `apply_runs` only
    checks current expansion); dialog backdrop/Escape/X dismiss
    unwired (same gap as sessions/worktrees dialogs).
  - Verified: `cargo check`/`cargo test -p ui-cpui` green (304 tests,
    5 new automations gating/props tests).

- 2026-12-05 (still later) — `conversations` surface wired end-to-end
  (#422):
  - `SurfaceDataHost` conversations leg ports `ConversationsSurface`'s
    container chain over the existing `conversations.rs` port:
    `conversations: ConversationsStore` (`plugin_list` → enabled →
    skew → capability → `sessions`, 15 s `refresh_due` heartbeat,
    keep-last-good sessions on refresh failure, 30 s/10 s capability
    TTL cache), `conversations_dialogs` per machine
    (`ConversationsDialog`: session/event expansion, paged
    `histories`, `search` pages, `shows`/`open_shows`, `index_busy`,
    plus NEW `history_seq`/`show_seq` fetch-generation maps porting
    the TS `historySeq`/`showSeq` `cancelled`-guard counters),
    `conversations_refreshing`, `conversations_status` lifecycle map,
    `conversations_notices` → `pushNotice` queue.
  - `ensure_conversations` per frame: dialog slot creation (TS
    `useState` mount parity), search-query readback from the
    `stateKey`-named input, mounted refresh heartbeat + `refresh_due`,
    and the `conversationsCapability` TTL probe.
  - `conversations_sync_machines` = `initConversations` (online →
    refresh, offline|disabled → drop state, first-sight/prune +
    dialog/refreshing retain); `conversations_action` routes
    `click:Refresh conversations`, `click:Index now` (120 s timeout),
    `click:Search:search-submit`, `click:Load more:{session_key|search}`,
    `click:session-toggle:{key}` (collapse drops nested event
    expansions + `show` slots and bumps both seq generations; expand
    issues the first `history --session-id --limit 100` page), and
    `click:event-toggle:{eventKey}` (`show` gated on the advertised
    `show` command; `findHistoryEvent` re-derives the ref from the
    accumulated pages).
  - `history`/`show`/`search`/`index` results settle through
    `conversations_{history,show,search,index}_result`: seq-guarded
    writes, first-page failure → `failed` view, later-page failure →
    `loadError`, search `searched` records the ISSUED query, index
    pushes `indexNoticeText` info / `Index failed` + `errorText`
    notices then refreshes.
  - `conversations_props` serializes the full `FixtureProps` shape —
    tagged `state.status`, session rows, `cap {commands,
    mutationCommands}` (sorted), `search` (pages flattened, paging
    meta from the last page), `expandedSessions`, `historyBySession`
    tagged `loading|failed|ready` views, `expandedEvents`,
    `showByEvent` tagged views; `machine` rides along for the
    fixture's `stateKey`.
  - Fixture emit updates (`components/conversations_surface.rs`):
    `row_button` takes an explicit event record — session disclosure
    emits `click:session-toggle:{key}`, event disclosure
    `click:event-toggle:{key}`; search submit + both `Load more`
    buttons carry `eventId`s (`search-submit`/`search`/`{session.key}`)
    for `click:{label}:{eventId}`; the search `Input` carries
    `stateKey: conversations:{machine}:search` for `MountCx.
    named_inputs` readback.
  - `lib.rs` gained `pub mod conversations` — same dead-store
    situation as automations; its 16 unit tests now run.
  - `conversations.rs` gained `pub fn event_key` (the
    `conversationsEventKey` port — `sessionKey:<event_id|index>`).
  - Recorded diffs: `formatTime` ISO-slice fallback stays (no
    `toLocaleString` analogue); dialog has no backdrop/Escape/X
    dismiss (same gap as sessions/worktrees); `restartedSessions`
    reads the last page only (canonical folds identically).
  - Verified: `cargo check`/`cargo test -p ui-cpui` green (324 tests,
    4 new conversations gating/props tests).

- 2026-12-05 (later still) — `secrets` surface wired end-to-end
  (#939):
  - `SurfaceDataHost` secrets leg ports `SecretsSurface`'s container
    chain over the existing `secrets.rs` port: `secrets: SecretsStore`
    (`plugin_list` → enabled → skew → `capability`, keep-last-good
    capability on every failure path), `secrets_dialogs` per machine
    (`SecretsDialog`: `refreshing`, `selected` set, provider
    `probing`/`probe`/`probe_error`, `resolve` report/loading/error,
    all six mutation form fields, `pending`/`busy`/`notice`/`error`/
    `inject_result`), `secrets_status` lifecycle map,
    `secrets_quiet_deadline`/`secrets_quiet_fired`/
    `secrets_last_snapshot_seq` for the 800 ms post-snapshot
    `scheduleRefresh` debounce, `secrets_capability_cache` field for
    the ported `SecretsCapabilityCache` (canonical `secretsCapability`
    has no surface caller — parity only).
  - `ensure_secrets` per frame: dialog slot creation, `stateKey`
    named-input readback for the six mutation fields
    (`secrets:{machine}:inject-workspace|inject-pane|inject-cwd|
    inject-label|run-command|run-args`), and the loading-status
    refresh effect (store inflight dedup makes the per-frame call a
    no-op).
  - `secrets_sync_machines` = `initSecrets`: online → refresh,
    offline|disabled → `remove_machine`, first-sight/prune +
    dialog/status retain; every delivered snapshot resets the 800 ms
    quiet timer which then revalidates every known machine once.
  - `secrets_action` routes `click:Refresh secrets`,
    `click:Probe reachability` (`capability --probe` →
    `provider.reachability` into `probe`, failures → `probeError`),
    `click:Preview resolve` (`resolve --binding ...` gated on
    non-empty selection + `supports(cap,"resolve")`; parsed report
    lands even with `ok:false`, foreign doc → `plugin_bad_output`),
    `click:binding-toggle:{name}` (selection Set toggle),
    `click:Inject…`/`click:Run…` (pending dialog; inject options
    built verbatim — trimmed non-empty fields only, `direction`
    rides only for `pane`), `click:Cancel`, and `click:Inject`/
    `click:Run` confirm → `inject`/`run` `plugin_call`s (run splits
    args on whitespace, 120 s timeout, `busy` until settle).
  - Result handlers: `secrets_{plugin_list,capability,probe,resolve,
    mutation,inject}_result` — chain gates land `not_installed`/
    `disabled`/`incompatible` via `apply_unavailable`, refresh
    failures via `apply_refresh_failed` with `classify_secrets_error`
    `kind`/`hint` extras; mutation settle sets the canonical
    `surface created — env: {names|"(none)"}` notice + ids (env
    NAMES only) or `errorText` error; run success sets the honest
    "child output is not streamed" notice, never fabricated.
  - `secrets_props` serializes the full `FixtureProps` shape —
    tagged `status`, `capabilityError`, `cap` (sorted
    `commands`/`mutationCommands`, provider/cli/reachability,
    bindings/invalidBindings/configWarnings), `refreshing`,
    `selected`, `provider`/`resolve`/`mutations` slots; `machine`
    rides along for the fixture's `stateKey`.
  - Fixture updates (`components/secrets_surface.rs`): `FixtureProps`
    gained `machine`; all six mutation inputs emit
    `stateKey: secrets:{machine}:*`; binding cards render via
    `ui.stack()` + overlay canvas pushing `click:binding-toggle:
    {name}` (Space/Enter + `aria-pressed` analogue); the two `Select`
    triggers gained a click-to-cycle overlay pushing
    `click:secrets-cycle:{field}:{next}` — recorded diff vs the Web
    dropdown (no Select popup channel in the manifest).
  - Recorded diffs: Select dropdowns → click-cycle; dialog has no
    backdrop/Escape/X dismiss (same gap as sessions/worktrees/
    conversations); `SecretsCapabilityCache` ported but unused by
    the surface (canonical `secretsCapability` likewise has no
    caller).
  - Verified: `cargo check`/`cargo test -p ui-cpui` green (406
    tests, 7 new secrets gating/props/result tests).

- 2026-12-05 (matrix refresh) — §2.6 same-state matrix re-run at
  `94714750`-era HEAD via `CPUI_APP_BIN` (all 11 scenarios × both
  legs; `single` from the first pass, remaining 10 after a transient
  Electron-leg Chrome-launch failure): WebP + manifest regenerated.
  `compare-shell-matrix.py`: mean-abs diff 1.28–9.73 (`panel-open`
  9.73 / `panel-add` 9.57 remain the largest residuals — live
  surface-content deltas, same class as before), sidebar-band
  luminance parity holds on every row. Harness hardening landed
  alongside: `capture-cpui.sh` window-id retry 5→12 s and
  `capture-shell-matrix.sh` readiness curls bounded at `-m 5`
  (a wedged vite accepting TCP but never responding previously
  hung the probe indefinitely).

Still open per §1: §1.4
rename/drag + ⋯ surface-row → surface-content
wiring (machines/sessions/agent-details/worktrees/mcp/usage/automations/conversations/secrets
wired; other
kinds still pending placeholders);
§1.5 `WorkspaceContextCard`/`PaneContextCard` body;
- 2026-12-06 — §2.6 re-acceptance round at `8f667418`-era HEAD (all 11
  scenarios × both legs, `.tmp` captures promoted to WebP + manifest):
  three common-foundation fixes landed from capture diffing, no
  per-scenario tuning.
  - Terminal metrics: `SurfaceConfig::default` hardcoded 12px while the
    canonical `TerminalSettings` default is 13px (`settings.rs`); the
    settings value was never plumbed into `TerminalHost` mounts. Default
    + measure probes aligned to 13px (`8338afcf`).
  - `surface-grain`: the canonical shell layers an SVG `feTurbulence`
    tile (256px period, 0.035 opacity) over `bg-sidebar` and
    `bg-background` (`SidebarInset`); CPUI painted flat fills, leaving a
    uniform ~3/255 luminance deficit on every scenario's chrome band.
    The tile was extracted once from the canonical Electron capture and
    is painted via `ui.custom` + `Frame::pixels_scaled` anchored to the
    measured window lattice — verified pixel-exact (99.9%) in pure-grain
    zones (`a75c54fd`, `69246c35`).
  - Right panel root: canonical `RightPanel` is `bg-background` (#000);
    CPUI used `theme.surface` (#111), lifting the whole panel body
    (`8f667418`).
  - `compare-shell-matrix.py` on the refreshed set: mean-abs diff
    1.06–4.95 (`panel-open` 4.82 / `panel-add` 4.95 remain the largest
    residuals — live surface-content deltas, roughly halved); every
    other row is ≤3.58. Sidebar-band luminance now meets or slightly
    exceeds the Electron leg on all rows.
  - 2026-12-06 follow-up: the right panel and sidebar resize rails were
    restructured to the canonical geometry — `ui.resizable`'s in-flow
    5px handle and the `+1`/`+5` width additions are gone; the panel is
    a `ui.stack` (1px `border-l` column + `panel_w-1` content) with the
    `RightPanelResizeHandle` overlaid as a zero-layout-width 4px strip
    (`group-hover:bg-border`, focus/active `bg-primary/60`), and the
    sidebar rail is an `absolute` 16px strip centered on the edge
    (`hover:after:bg-sidebar-border`, double-click `resetSidebarWidth`).
    This removed the ~4–5px panel offset seen in earlier captures.
    `herdr-bridge` `plugin_exec_failed` now emits the Node-style
    `ENOENT: no such file or directory, posix_spawn '<program>'` text so
    the panel-add leg matches the Electron bridge. Refreshed matrix:
    mean-abs diff 0.98–3.85 (`panel-add` 3.85 / `pane-menu` 3.57 remain
    the largest — popup-surface rendering residuals; `pane-menu`
    varies ±1.8 run to run as an interaction leg). Every settled-state
    row is ≤2.89; sidebar-band luminance parity holds.
  - Menu-popup geometry pass: CPUI menus were fixed-width 200/220px;
    canonical `MenuPopup`/`ContextMenuContent` are content-width
    (`w-max`) with a 160px floor (`min-w-40` / `min-w-[min(10rem,…)]`),
    and the ⋯ pane menu is `width="content"` (no floor). The "+" panel
    menu now anchors `Align::End` — the canonical `align="start"`
    request collides with the window edge and resolves flush against
    the trigger's right edge in the Electron leg. Refreshed rows:
    `panel-add` 3.33, `pane-menu` 3.09; residual is item glyph/icon
    rasterization plus a ~5px popup-top offset (`sideOffset` 6 vs the
    engine `FLOAT_GAP` 4).
  - 2026-12-06 terminal font/line-box parity pass (common foundation,
    not per-scenario): the vendored cpui-render mono stack led with
    SFNSMono (advance 8.036px @13px) while the canonical `--font-mono`
    stack resolves to **Menlo** in Chromium ("SF Mono" never matches
    ".SF NS Mono"; advance 7.8267px). `candidates/apple.rs` now leads
    with `Menlo.ttc` (SFNSMono/Monaco fallbacks), which also corrects
    the cols/rows/winsize reported to herdr. `Metrics` gained
    `line_height` (OS/2 typo line box when `USE_TYPO_METRICS` is set,
    else hhea `ascent+descent+leading`); the terminal measure probe
    floors it to reproduce the canonical DOM `line-height: normal`
    probe's whole-pixel cell height (Menlo @13px hhea 15.13 → 15px).
    `font_probe.rs` pins advance/box/line_height. Refreshed matrix:
    mean-abs diff 1.03–3.34 (`panel-add` 3.34 / `pane-menu` 3.01 remain
    the largest — popup glyph/icon rasterization + backdrop-blur vs
    flat fill residuals); every other row ≤2.87. Sidebar-band
    luminance is uniform cpui ~5.60 vs elec ~5.10 (+0.5, consistent —
    residual glyph-ink coverage, not a token delta).
  - 2026-12-06 anchored-gap parity: `Place::Anchored` hardcoded
    `FLOAT_GAP` (4px) between anchor and float, but the canonical
    `MenuPopup` carries `sideOffset` — the right-panel "+" add menu
    uses 6. `Place::Anchored` gained a `gap` field (window edge
    margins unchanged); all menus pass `FLOAT_GAP` except
    `panel_add_menu` (6.0). `panel-add` mean-abs 3.34 → 3.21. Also
    hardened `capture-cpui.sh`: window-id probe now takes the largest
    layer-0 window from the full CGWindowList (on- or off-screen —
    `screencapture -l` reads the live surface regardless of Space) and
    `ax_raise` activates via `NSRunningApplication.activateAllWindows`
    before the AX calls; the earlier on-screen-only probe failed
    outright when the active Space differed.
  - 2026-12-06 `dropdown-glass` surface parity: floating menus,
    tooltips, popovers and toasts approximated the utility as opaque
    `--popover` + `--border`; canonical resolves `--popover` at an
    effective 83.6% alpha (18% + 82%×`--glass-opacity` 80%) over the
    backdrop with a `--contrast-foreground` 10% border (backdrop
    blur/saturate remains unported). New `dropdown_glass` /
    `dropdown_glass_border` tokens now back every glass surface
    (shell menus ×5, sidebar menus ×4, `components/{menu,popover,
    tooltip,toast}`); dialogs keep the opaque popover. The agent
    hover card also gained its canonical `sideOffset=16` via the new
    `Place::Anchored::gap`. Refreshed rows: `panel-add` 3.21 → 2.95,
    `pane-menu` 3.01 → 2.89.
  - 2026-12-06 baseline + phantom-divider parity: pixel forensics on
    the matrix showed a constant 2px (1css) vertical offset of every
    terminal row plus a full-width #141414 line under the header that
    the canonical leg does not draw. `CpuiTextMetrics::font_box`
    returned hhea metrics while the canonical scene centers each line
    box on the canvas `measureText("Mg").actualBoundingBox*` probe;
    cpui-render gained `GlyphCache::ink_box`/`FontSystem::ink_box`
    (union of scaled outline bounds, `(0,0)` without outlines) and
    `font_box` consumes `"Mg"` with the metrics fallback preserved.
    `content_region` no longer paints the 1px header divider (the
    canonical `WorkspaceHeader` has no `border-b`).
    `compare-shell-matrix.py` now masks the macOS traffic-light strip
    (device px `(0,0,176,88)`) in both `stats()` and the mean-abs loop —
    the Electron leg is a chromeless CDP capture while the CPUI leg is
    `screencapture -l` of the whole NSWindow. `single` mean-abs
    1.25 → 0.45 (pre-mask analysis showed the terminal-strip region
    alone at ~0.45 after the fix).
  - 2026-12-06 full-matrix refresh (masked comparator): all 11
    scenarios re-captured after the baseline/divider fix —
    `compare-shell-matrix.py` rows: `sidebar-closed` 0.17, `zoomed`
    0.45, `panel-keep` 0.45 (re-captured after a stale-render flake —
    vertical grid lines at x1022/1534/2046/2558 in the first run were
    capture artifacts, not product pixels), `single` 0.66,
    `multi-machine` 0.73, `split-right` 0.87, `overflow` 0.98,
    `narrow` 1.02, `panel-open` 1.80, `pane-menu` 2.20, `panel-add`
    2.44. Sidebar-band luminance is now uniform cpui ~5.35–6.81 vs
    elec ~4.90–6.17 with lit% parity on every row. Remaining residuals
    are renderer-level: `pane-menu`/`panel-add` popup-interior glyph
    rasterization + unported backdrop blur/saturate, and the
    CPUI-vs-Chromium glyph-ink coverage floor everywhere else.
  - 2026-12-06 `MenuItem` metrics parity: the manifest-driven
    `components/menu.rs` port already resolved the canonical `sm:`
    values, but the hand-rolled shell/sidebar menus approximated them
    as 13px labels + 14px icons. Canonical `MenuItem`/
    `ContextMenuItem` at the capture viewport resolve to `text-sm`
    (14px), `size-4` icons (16px) with `-mx-0.5` side margins,
    `gap-2`, `px-2`, `min-h-7`, `data-highlighted:bg-accent`, and
    `text-muted-foreground` icons at `opacity-80` (destructive →
    `text-current`). All hand-rolled item rows (pane-actions, tab +
    pane context menus, three sidebar menus, the "+" add-surface
    rows) now match: labels 14px, icons 16px @ muted-foreground 80%,
    `-mx-0.5` folded into `pl(6)/pr(8)/gap(6)`, hover `--accent`
    (was `--muted`), separators gained the `mx-2` inset. The
    pane-actions popup border box is now pixel-identical to the
    Electron leg; `pane-menu` mean-abs 2.20 → 1.35, `panel-add`
    2.44 → 2.13.
  - 2026-12-06 capture-readiness gate + full-matrix refresh: the v14
    `panel-add` leg once captured an empty terminal — the fixed
    `CPUI_SETTLE_MS` sleep could elapse before attach data reached
    the surface. `TerminalSurface::paint_frame` now writes a marker
    file on the first `FillText` paint when `HOXAY_CPUI_READY_FILE`
    is set (diagnostics-only, no-op otherwise), and `capture-cpui.sh`
    polls it before the first shot (`CPUI_READY_TIMEOUT_MS`, default
    20 s, warn-and-continue). Full 11-scenario re-run under the gate:
    zero flakes, zero timeouts; masked mean-abs `sidebar-closed`
    0.17, `panel-keep`/`zoomed`/`single` 0.45, `split-right` 0.48,
    `multi-machine` 0.51, `overflow` 0.77, `narrow` 1.02,
    `pane-menu` 1.20, `panel-open` 1.78, `panel-add` 2.19 — the best
    row on every scenario to date; evidence WebP + manifest
    regenerated from this run.
  - 2026-12-07 canonical lucide glyph pipeline (#1015 revision —
    glyph substitution is not an AA difference): cpui-icons'
    `IconName` approximations replaced by generated lucide tables.
    `scripts/icons/gen-lucide.ts` parses the installed
    lucide-react 0.564.0 icon nodes, flattens every element to
    stroke segments on the 24-grid, and emits
    `crates/ui-cpui/src/theme/lucide.rs` (60 icons); vendored cpui gained
    `Cmd::IconStrokes` + `Painter::icon_strokes` (pixel-snapped,
    round-capped `Stroke::Line` per segment — PATCH.md 26th
    addition). Call sites migrated to the canonical names verified
    against `src/`: `surface_icon` now returns the real
    `SURFACE_ICONS` set (FolderGit2/FolderKanban/SquarePlay/
    CalendarClock/MessagesSquare/Gauge/ArrowLeftRight/Layers/Bot/
    Sparkles/KeyRound/Server/Plug/…); header split buttons
    Columns2/Rows2; zoom Minimize2/Maximize2; sidebar toggle
    PanelLeft/PanelLeftClose; workspace row menu Focus→
    MousePointerClick, Rename→Pencil, New workspace→SquarePen,
    Disconnect→Unplug; agent-row menu Restore→RotateCcw,
    Settle→CheckCheck, Snooze→Moon; attention badge→CircleX;
    generic agent glyph Sparkle→Bot (canonical `GenericAgentIcon`);
    done-check strokeWidth 3.5 preserved; toast icons→
    CircleAlert/Info/CircleCheck/TriangleAlert; hover-card detail
    glyphs→MapPin/FolderOpen/SquareTerminal; menu checkbox
    indicator keeps its hand-written svg path (strokeWidth 1.75),
    radio indicator→lucide Check; ⋯ overflow trigger text "⋯"→
    lucide Ellipsis. Canvas context-menu Zoom correctly uses
    Maximize2 unconditionally (canonical quirk). Full 11-scenario
    matrix re-run under the icon pipeline (evidence WebP +
    manifest regenerated): masked mean-abs `sidebar-closed` 0.17,
    `split-right` 0.87, `zoomed` 0.51, `panel-keep`/`multi-machine`
    0.72, `overflow` 0.99, `narrow` 1.03, `single` 0.66,
    `pane-menu` 1.19, `panel-open` 1.85, `panel-add` 2.04 — every row
    at or below the prior best band; residual deltas are the
    renderer-floor class (subpixel AA coverage, unported
    backdrop-filter), not glyph substitution. Remaining IconName
    uses live only in story-rendered `components/*` lower
    components and `*_surface.rs` internals — outside the
    product-shell capture path; recorded as follow-up, not
    substituted.
  - 2026-12-07 narrow sheet mode landed (#1015 unproven contract):
    `RIGHT_PANEL_NARROW_QUERY` (980px) now switches the right panel
    from the docked column to the canonical `Sheet side="right"` —
    `panel_block = 0`, `bg-background/60` scrim with outside-press
    light-dismiss, `narrow_sheet_width` = `min(42vw,28rem)` floored
    320px / `min(88vw,24rem)` under 760px, slim title row
    (`narrow && activeSurface`) above the shared tab bar, `bg-popover`
    sheet surface (canonical `SheetPopup` tone — the docked
    `bg-background` does not apply), docked resize handle skipped.
    Recorded diffs: backdrop blur unported, `SheetHeader sr-only`
    unported, `keepMounted`-while-closed unmounted (state lives in the
    store). The `narrow` capture scenario now seeds the open panel;
    masked mean-abs `narrow` 3.49 (scrim + sheet overlay residual —
    glyph AA / unported blur class), lit% 1.5 vs 2.0; evidence WebP +
    manifest regenerated.

Still open per §1: §1.3 workspace drag-reorder (connection
note landed; `closed`→retrying leg recorded; all three sidebar context
menus + the agent hover card landed); §1.4
`ContextCardTrigger` landed (card body pending); rename/drag + ⋯ surface-row → surface-content
wiring (agent-details wired; other kinds still pending placeholders); §1.5 pane drag-swap +
`WorkspaceContextCard`/`PaneContextCard` body;
⌘⌥Arrow chord verified (`pane_focus_chord` + all canonical guards). §1.6 store parity + resize-handle a11y verified + overflow
chevrons; header split buttons now render disabled (not absent)
without a focused pane.

### Blocker found — `ui.custom`/`App::paint` never composites on the real window (2026-12-04)

Same-state capture pair (`capture-cpui.sh` vs `capture-electron-state.ts`,
isolated `ht3cpui` fixture, 1440×900 dark) exposed it: the CPUI window
paints sidebar + header but the **entire pane canvas is black** — and it
is not a layout or data defect. Verified chain: `resolveCanvasSession`→
`live`, `derive_workspace`→1 pane full-bleed frame, `host.ensure`→
subscribe armed, observe attach confirmed server-side
(`terminal observe client connected`), `MountProbe` shows
`data_frames>0`, `visible_text` = real scrollback, `text_ops_painted`
incrementing, `paint` callback firing every frame with correct
`rect`/`bounds`/`scale=2`. Yet a solid debug `frame.rect` inside
`App::paint` produced **0 pixels** while the parent cell's `.bg()`
painted normally — the custom element's draw output is discarded on the
real-window present path (works in `Offscreen`). Root-cause lead
isolated: `cpui-render` presents via `present_with_damage(rects)` —
partial present that only updates declared-damaged regions
(`present/soft.rs`, `renderer.rs` `damage()`/`damage_next_frame`).
`ui.custom` output is not registering in the painted-region/damage
tracker, so its pixels are never presented; Offscreen uses full
`present()` and is unaffected. Fix area: damage accounting for
`Content::Custom` paint output in `vendor/cpui`/`vendor/cpui-render` —
never an accepted GPUI limitation. Blocks §1.5 pane pixels and the L1d
real-window terminal evidence.

Widened 2026-12-04: a `ui.canvas().paint()` debug rect also produced
**0 pixels** on the real window — every deferred paint-callback path
(`ui.canvas`, `ui.custom`/`App::paint`) is invisible while normal
elements (bg, borders, `ui.text`) composite fine. Isolation: `ui.text`
inside the same `overflow_hidden` pane cell paints correctly, and a
canvas in the unclipped header row also fails — so it is not clip
geometry; it is the deferred-callback draw path itself.

CORRECTED 2026-12-04: the "deferred paint produces 0 pixels" conclusion
was a **measurement artifact**, not a renderer defect. A full-pane pixel
scan (`x∈[538,2872]`, `y∈[122,1784]` device px) shows **14290 nonzero /
10284 bright** terminal pixels — identical across the manual run and both
`capture-cpui.sh` outputs. Earlier "black canvas" scans used
`y>270, x>1008` device px, which fell below/beside the actual glyph rows
and read as empty. Verified end-to-end: `ui.custom`/`App::paint`,
`ui.canvas`, `frame.text`/`FillText`, and row `FillRect`s all composite
on the real window; damage/partial-paint, `.opaque()`, `.ime()`,
resizable/offset-stack/`Sizing::FILL`/`children_with_response` structures,
continuous repaints, and IOSurface present all behave correctly (proven
with `crates/ui-cpui/src/bin/cpui_paint_repro.rs`). No vendored-cpui
renderer fix is required.

Sidebar gap root-caused 2026-12-04 via CDP `innerText` dump of the
Electron leg: the canonical sidebar renders **multiple machines** —
"Local" (ui-a, ui-b) plus a "Lab Windows" folder group containing
"Ubuntu (WSL)" and "Windows" workspace rows. CPUI initially showed only
the local rows because `workspaces_by_machine` fills solely from
`bridge.snapshots[id].workspaces`, and remote-machine snapshots never
arrived — `SessionHub` connected lazily only on explicit
`machine_connect`/`machine_select` frames.

Sidebar connect-policy CORRECTED 2026-12-04: an earlier lazy
`machine_connect`-on-render change (`cf6b016c`) was **reverted** — it
over-connected. The TS bridge connects a remote machine only when a
client frame targets it (`machine_connect`, `machine_select`, or an rpc/
subscribe "first use", `machine-manager.ts` ~L424); the sidebar reads
`bridge.snapshots` passively and never triggers connects. The remote
workspaces seen in the Electron capture came from already-live bridge
sessions (prior selection in the long-running dev bridge), not canonical
fresh-start behavior. CPUI's `select_machine → ensure_connect` already
implements the same lazy path: remote workspace rows appear only after
the user selects that machine — matching Electron. `BridgeHost::
machine_connect` remains as a valid frame primitive. Same-state diff
re-run 2026-12-04 (Electron `02-fixture-settled` vs CPUI
real window): canvas terminal body matches; content boundaries align
(~x580 device). Header renders full-width (xmax≈2300 both — earlier
"narrow header" was a luminance-threshold artifact on muted text).
Remaining diffs are detail-level: Electron header band is taller
(y24–80 vs CPUI y41–65 → row-height/vertical-position difference),
sidebar remote content is live-state-dependent (non-deterministic across
capture times — needs simultaneous capture or local-state scoping for
pixel proof), plus font/spacing/color polish.

Deterministic local parity measured 2026-12-04 (back-to-back
Electron↔CPUI capture, same `ht3cpui` fixture): **canvas/terminal body
0.004% pixel diff**, **content area (header+canvas+right-panel) 0.46%**,
total window 1.04%. The residual is the sidebar, dominated by live
remote-machine session state that differs between the two legs (the
Electron dev bridge retains connected remote sessions; fresh CPUI shows
local-only until selection — both canonical, different connection
state). Deterministic local shell is pixel-matched; sidebar remote
pixel-parity is environmentally non-deterministic and verified
structurally instead. L1b NOT ESTABLISHED — interactive features now
largely ported (⋯ dropdown with icons, all four context menus with
icons + clipboard items, RenameDialog + inline tab rename,
PaneMessageDialog/PaneCopyDialog, canvas session states, agent hover
card, focused-pane `PaneStatusDetail` tooltip, connection-note
`closed`→"retrying" leg via `bridge_connection`, inbox organize
wiring — live `InboxView` driver feeding agent shelves + the
agent-menu organize section with plugin mutations and #173 legacy
migration); horizontal scrolling landed on both tab strips
(`ui.scroll().flex_row()`); tracked-scroll patch landed
(`scroll_tracked`/`scroll_metrics`/`set_scroll_offset`) lifting the
scroll-offset blocker — right-panel overflow chevrons + active-chip
scrollIntoView and the left-strip overflow fade are ported; remaining:
`WorkspaceContextCard`/`PaneContextCard` (L3 composites — trigger
landed), remaining surface
contents, detail polish. All four drag interactions landed — tab strip
+ panel chip reorder (`MountCx::tab_drag`/`panel_chip_drag`), sidebar
workspace reorder (`SidebarView::ws_drag`), pane drag-swap
(`TerminalHost::pane_drag`).

## 1. Region inventory — canonical vs CPUI product path

### 1.1 AppShell / window row

| Canonical | CPUI today | Verdict |
| --- | --- | --- |
| `SidebarProvider` + resizable offcanvas `Sidebar` (min 208, max `window-640`, default 256, persisted `herdr-t3:sidebar-width`, open flag `herdr-t3:sidebar-open`) | `ui.resizable` split, same metrics/persistence (`shell.rs`) | verified — canonical `sidebarMinimumWidth = max(208, brandWidth)` where `brandWidth` is the wordmark+insets probe; that content stays well under 208px, so the fixed `SIDEBAR_MIN_WIDTH` floor is equivalent; `max = window−640` and `shouldAcceptWidth` growth gate match `max_w`/`MAIN_CONTENT_MIN_WIDTH` |
| `SidebarRail` (5px hit, 1px line, dbl-click reset) | engine `resizable` splitter + `reset_to` (vendored patch #23 — divider `double_clicked` resets the first pane) wired `.reset_to(SIDEBAR_DEFAULT_WIDTH)` | implemented — reset persists the default width on settle rather than removing the storage key (canonically `removeItem`; outcome identical while the default constant holds) |
| Floating `SidebarControl` trigger (fixed, ⌘B, ghost `PanelLeft`/`PanelLeftClose` by `isOpen`, tooltip "Toggle main sidebar (⌘B)") | overlay trigger at controls-left/topbar-center, state-swapped `Icon::PanelLeft`/`Icon::PanelLeftClose`, ⌘B chord | implemented — "Toggle main sidebar (⌘B)" bottom tooltip landed via engine `ui.tooltip` (the earlier no-API note was stale; cpui has tooltips with 100ms rest delay + warm re-show); `aria-pressed` unported (no row-level a11y API); chrome geometry stays the macOS approximation until WindowChrome wiring |
| macOS traffic-light inset (`--workspace-controls-left`) / Windows WCO | L1a vendored titlebar; header drag regions | partial — verify inset parity in proof |

### 1.2 Sidebar chrome header (`SidebarChromeHeader`, 52px)

| Canonical | CPUI today | Verdict |
| --- | --- | --- |
| drag-region row; brand wordmark button (`hoxay`, → `#/`) | `chrome_header` brand row → `router.navigate("#/")` | implemented |
| Electron-only history back/forward buttons (`canNavigateHistory`) | `history_button` ×2 wired to `router.navigate_history` with `can_navigate_history` gating | implemented |
| Machine pill (`Badge outline`) when route=workspace & machines>1 | pill row gated on `machines.len() > 1` + active-route machine label | implemented |
| Mobile `SidebarTrigger` | n/a (desktop target) | N/A |

### 1.3 Sidebar body (`WorkspaceSidebarBody`)

| Canonical | CPUI today | Verdict |
| --- | --- | --- |
| Fixed header: search `SidebarInput` (type=search, Escape clears, X clear button) + `SidebarHeaderIconButton` "New workspace" (SquarePen icon) + hairline | `search_block` — `ui.text_input` search (clearable + vendored `escape_clears`: Escape empties the query and keeps focus, `onSearchKeyDown` parity) + 28px new-workspace `icon` button (online→local→first target) + hairline | implemented — X-clear glyph and type=search semantics approximated by `clearable` |
| Connection note (`Connecting to herdr…` / `Bridge disconnected — retrying…`) | `bridge_connection()` maps the local machine's `machine_status` onto the canonical tri-state (`online`→open, `connecting`/`reconnecting`→connecting, else closed); note renders for both non-open legs at canonical metrics | implemented — local-session status is the CPUI bridge-reachability analogue (in-process hub has no single WS link) |
| Empty states: `No workspaces found` (search), `No workspaces yet` + CTA (bridge open, snapshots settled) | `center_note` "No workspaces found" + `empty_state` "No workspaces yet" with bordered New-workspace CTA (`snapshots_pending` gate) | implemented |
| Workspace list: **flat** when ≤1 machine or searching; **machine folder groups** when >1 machine (folder header: Monitor/WifiOff icon + label + count + chevron, collapse toggle, hover "+" new-workspace, context menu Connect/Disconnect/New workspace here) | `grouped = !searching && machines.len() > 1`; `folder_header` — Monitor/WifiOff + label + count + chevron + collapse toggle + hover "+" + secondary-click `folder_context_menu` (Connect→`machine_connect` when offline / Disconnect→`machine_disconnect` otherwise, "New workspace here"→`workspace.create`+`focus`; item icons Wifi/WifiOff/Edit — Unplug/SquarePen approximations) | implemented — folder hover "+" is a real overlay button: zero-width slot + negative offset (no layout cost, chevron never shifts), one-frame reveal lag like `tab_hover`, click → `new_workspace` + `pending_nav("#/")` with collapse-toggle suppression, "New workspace on {label}" tooltip; count goes transparent-ink on hover (canonical `invisible` — width preserved) |
| `WorkspaceRow`: two-line row — `AgentIdentityIcon` sm + title (`workspaceTitle` incl. branch) + meta (`branch · {t}t · {p}p · machine label` on flat rows); active = `bg-sidebar-row-active` + medium + light ring; click → `selectWorkspace` + focus handoff; context menu (Focus/Rename/New workspace here/Copy ID/Close) | two-line row + status icon + meta; click → select+navigate; context menu canonical order (Focus/Rename…/New workspace here/Copy workspace ID/Close) with item icons (Mouse/Edit/Edit/Copy/Close approximations) | implemented — Copy workspace ID via `ui.copy_text`; Rename… opens RenameDialog |
| Workspace drag-reorder (`workspace.move`) | `WsDragState` on `SidebarView` — per-row press arms, 4px y-threshold activates, insert index from pointer vs row vertical midpoint within the drag machine's rows only (cross-machine + dragged-row hovers never update, canonical dragover guards), release commit `workspace.move` pre-removal `insert_index` with adjacent-drop no-ops per `moveInsertIndex`, cancel on release outside the machine's rows or back on the dragged row; dragged row opacity-60 + full-width 2px primary insert-bar overlays (zero-height slot + negative offset); disabled while searching (canonical `wsDragEnabled`) | implemented — vertical variant of the tab/chip drag machines |
| Rename dialog / close confirm dialog | `RenameDialog` ported (workspace/tab/pane via `bridge.rename`); inline tab rename (double-click); `confirmClose` dialog gated on `getGeneralSettings().confirmCloseWorkspace` + `pane_count > 0` — title "Close workspace", quoted title + pane count (pluralised), Cancel ghost + destructive "Close workspace" → `workspace.close` | implemented — close-confirm dialog ported (`confirm_close_dialog` in `sidebar.rs`, setting read per frame from `herdr-t3:settings:general`) |
| Agents shelves: bottom dock (md+) / inline (<md) — Attention/Done/Working/Idle/Snoozed/Settled `CollapsibleSectionHeader`s (chevron+label+count, persisted `herdr-t3:sidebar:agents:{section}`, attention default open), `AgentRow`s (identity glyph + context line + work-target line + meta), `ShowMoreButton` progressive disclosure, route-agent pinning | `agent_model` (`collect_agent_entries`+`partition_agents`+signature counts+route pin) + `agents_dock`/`shelf`/`agent_row` + `SidebarView` shelf persistence via `LocalStorage` | implemented — organize map is the live `InboxView` projection (plugin-backed) |
| `AgentRow` context menu + `AgentHoverCard` tooltip + organize actions (plugin-backed) | context menu (Focus/Details…/organize section/Copy pane+workspace ID) + hover card overlay reusing `render_agent_hover_card` (anchored right of row, popover surface — no glass/offset/delay approximations recorded) | implemented — `inbox_view.rs` driver wires `InboxStore` into the frame loop (`plugin_list`→skew→`capability`→`list` per machine, 15s throttle + online-transition/forced refresh, `inb-` rpc_result claims, #173 legacy migration with snooze→settle `usage` downgrade, mutation/migration failure toasts); organize section shows Restore/Settle/Snooze presets or the unavailable-reason row — presets flatten the canonical `ContextMenuSub` into sibling items (recorded approximation); snoozed rows append `until {iso-slice}` meta from the surviving organize record |
| `SidebarChromeFooter`: attention aggregate (blocked count → first blocked workspace) + Settings icon | `footer` — blocked-workspace aggregate (count badge → first blocked) + Settings row | implemented |

### 1.4 Workspace header (`WorkspaceHeader`, 52px)

| Canonical | CPUI today | Verdict |
| --- | --- | --- |
| `WorkspaceBreadcrumb` machine › `workspaceTitle · branch` (MiddleTruncate) | breadcrumb row — machine label › `workspace_title(ws, branch)` with truncate | implemented — `N.` prefix invention removed |
| `TabStrip`: hairline + horizontal scroller (overflow fade + chevrons), tab pills (`AgentIdentityIcon` + label, selected = accent+inset ring, hover-reveal × close on inactive / always on active), drag-reorder, context menu, "+" new-tab `HeaderIconButton`, inline rename | pills + close (active always, inactive on hover via `MountCx::tab_hover`, 24px slot keeps width stable) + "+" + context menu + inline rename (double-click — autoFocus claims once per session, Enter **and blur** commit, Escape cancels; focus edges ride `ui.local` keyed slots that drop with the input); pill row is `ui.scroll_tracked().flex_row()` — real horizontal scroll/scrollbar + overflow fade (stepped `background`-alpha strips over the scroller's right edge via zero-width `offset` overlay; cpui has no mask-image) | implemented — tab drag-reorder landed (`MountCx::tab_drag` — 4px threshold, canonical midpoint insert index, `tab.move` pre-removal `insert_index` with adjacent-drop no-ops per `moveInsertIndex`, dragend-only cancel outside pills, opacity-50 + primary insert-bar overlays); hover × has a one-frame reveal lag |
| Focused-pane summary (`title · agent` + `AgentStatusBadge`, tooltip `PaneStatusDetail`) | `paneTitle · agent` (title truncate, agent `max-w-28` clip) + `render_badge` gated on `known_agent_status`, `max-w-48`, hidden <768px + hover `pane_status_tooltip` (status label · agent / display_agent / state_labels / cwd, `max-w-64` bottom-anchored) | implemented — immediate-show + solid surface approximations recorded |
| Zoomed → "Zoomed" secondary button (`pane.zoom` toggle) | compact secondary button wired to `pane.zoom` | implemented |
| Split right/down direct icon buttons (sm+, `disabled={!focusedPane}`) | Compare/SingleColumn `header_icon_button`s wired to `pane.split`, always rendered ≥640px with canonical `disabled:opacity-50` no-click treatment when no pane is focused | implemented — icon variants (Columns2/Rows2) remain approximations; `HeaderIconButton` bottom label tooltips landed ("Split right"/"Split down") |
| `ContextCardTrigger` | 28px `icon-sm` header button between the split buttons and "⋯" — `IconName::Info`, ghost→`bg-secondary` while open (`aria-pressed` analog), `disabled:opacity-50` without a focused pane, toggles the persisted `ContextCardStore` (`herdr-t3:context-card:v1`) scope `${machine}\n${workspace_id}` | implemented — "Context" tooltip landed with the sibling `HeaderIconButton` tooltips; card body remains the §1.5 gap |
| Overflow "⋯" `DropdownMenu` (split/swap/focus-next/close/zoom/rename/message/details + 17 panel surfaces + close tab) | anchored dropdown: canonical order — splits/swap/focus/close/zoom/rename/message/Details…/16 surfaces/Close tab (no separator) | implemented — surface rows open via `open_surface`; surface *contents* remain per-surface scope |
| Windows caption buttons (WCO) | `#[cfg(windows)] caption_buttons` present | keep |

### 1.5 Canvas (`WorkspaceCanvas`)

| Canonical | CPUI today | Verdict |
| --- | --- | --- |
| Session-state branches via `resolveCanvasSession`: bridge / connecting / loading / stale / down / disabled / error / no-workspaces / no-panes / live — distinct `Empty`/`role=status` presentations with actions | `resolve_canvas_session` + `canvas_empty`/`canvas_status` (`ddc44619`) — disabled/stale/down/error/connecting/loading/no-workspaces/no-panes/live all render with canonical actions (Reconnect/Open Connections/New workspace) | implemented — `bridge` kind unreachable (in-process host, recorded); `Empty` chrome approximated |
| Pane frames: `paneCanvasView` fractions, hairline emphasis (none/focused/unfocused), `overflow-hidden`, title tooltip, click→focus, operator-role promotion on real input intent | frames + hairlines + terminal mount + click activate | verified — operator role is bridge-owned (`client_session` `operator_intent`/`operator_after_focus_change`/window-activity, shared with the Electron leg); egress promotes on input/IME/mouse-press/link-press; paste now promotes an observing pane too (`paste_text` intent grant, `PaneTerminal.onPasteText` parity) |
| Pane context menu (Focus/Split right/down/Zoom/Details/Copy output/Close pane) | anchored menu: canonical order — Focus/Split right/down/Zoom/Details…/Copy output…/sep/Close pane + light-dismiss + item icons | implemented — Details… opens `agent-details:{pane}` surface; Copy output… opens `PaneCopyDialog` port; icons canonical lucide (MousePointerClick/Columns2/Rows2/SquareSplitHorizontal/Focus/X/Minimize2/Maximize2/Pencil/MessageSquareText/Info/Copy — 2026-12-07); Split rows' stray destructive styling removed (canonical plain); tab context menu icons canonical (MousePointerClick/Pencil/ChevronLeft/ChevronRight/X) |
| Pane drag-swap (`pane.swap`) | `TerminalHost::pane_drag` (`PaneDragState`) — press on a pane frame arms when `can_drag_panes` (not zoomed, >1 pane), 4px movement activates, drop target = the other pane under the pointer (canonical dragover self-guard), target frame swaps its hairline for the canonical `ring-2 ring-inset ring-primary` (2px primary border), release over a target commits `pane.swap {source_pane_id, target_pane_id}`, release anywhere else cancels; active drag suppresses click→operator promotion | implemented — terminal drag-select still co-runs during the gesture (canonical sacrifice per the `Copy output…` comment is unverifiable statically; recorded approximation) |
| `WorkspaceContextCard` overlay for focused agent pane | `context_card_view.rs` — inline 280px aside at the canvas top-right (`resolve_placement` port) with popover fallback anchored to the trigger rect + outside-press close; workspace/agents/automations/usage/actions sections read the snapshot + the continuously-refreshed `SurfaceDataHost` stores (zero added plugin execs, matching the TS store-backed slices); `detailsCardItems` visibility store + items menu + show-more expansion ported. Render-verified via the `context-card` §2.6 leg (`60beac83` scroll-collapse fix, `329823b3` electron-leg reload fix, evidence `context-card/`) | implemented — the `sliceCache` port landed (`SurfaceDataHost::ensure_context_card_data` + `card_*` reads): `useGitStatus` 15 s TTL into `GitStore`, `pr:{pane}`/`projects`/`scripts:{project}:{root}`/`checkpoints:{root}` slices under the 30 s/10 s TTL with inflight dedupe, honest repo→project resolution, `scripts run` mutation → `pushNotice`; Version Control / Project scripts / Checkpoints sections render with run rows, show-more and surface links; density resolves `full` always (ResizeObserver measurement needs engine content-height reporting, recorded); `rightInset` always 0 (CPUI panel never overlays); "Choose what to show" footer renders unconditionally (the `:empty` group collapse is inexpressible) |
| `PaneMessageDialog` / `PaneCopyDialog` | both ported — `PaneMessageDialog` (agent.prompt / pane.send_text+send_keys, Cmd+Enter); `PaneCopyDialog` in `pane_copy.rs` (transcript+scrollback+agent.read candidates, clean-copy, persisted patterns) | implemented |
| ⌘/Ctrl+Alt+Arrow `pane.focus_direction` chord | `pane_focus_chord` in `shortcuts.rs` mirrors the platform predicate (mac `cmd&&!ctrl&&!alt`, else `ctrl&&alt&&!cmd`), all four directions → `pane.focus_direction`; guards for palette-open, popup focus (`focus_in_popup` = dialog/menu), editable target, terminal exemption all wired in `product_app.rs` | implemented — `isComposing` residual documented (modified IME keystroke could match, same exposure as DOM) |

### 1.6 Right panel (`RightPanel` + `rightPanelStore`)

| Canonical | CPUI today | Verdict |
| --- | --- | --- |
| Store: `isOpen` + surfaces + active, persisted `herdr-t3:right-panel:v1`, scope `machine\nworkspace` | `right_panel.rs` port — audited line-by-line vs `rightPanelStore.ts`: `isSurface` validation (all 17 kinds), persisted-read fallback (`activeSurfaceId`→first surface, strict `isOpen===true`), scope deletion on empty+closed, and all ops (`openSurface` in-place refresh, `toggleSurface`, `activateSurface` opens panel, `closeSurface` neighbor-at-index, `closeOtherSurfaces`, `closeAllSurfaces`, `setPanelOpen`, clamped `moveSurface`) match | verified parity |
| Panel renders when `isOpen` **even with zero surfaces** → `PanelEmptyState` "Open a surface" launcher | renders on `is_open` always; zero surfaces → `panel_empty_state` launcher rows (canonical 17-action order) | implemented |
| Tab bar = 52px row: scrollable chip tabs (`h-6` chips, icon+`max-w-36 truncate` title, active accent+ring, × `icon-xs`), overflow chevrons, "+" add `Menu` (17 surfaces, git/agent-details pane-scoped + disabled), "Hide panel" `icon-xs` | 52px tab bar — canonical chip metrics (h-6, pl-1/pr-1.5, gap-0.5, inner px-1.5 py-0.5, icon 14, title 12px max-w-36 clip, × 24px/12px hover-gated on inactive chips via `panel_chip_hover`), "+"/hide 24px `icon-xs` boxes, canonical paddings; "+" `panel_add_menu` (17-order, anchored, light-dismiss) + "Hide panel" `SidebarCollapsed` glyph | implemented — chip strip is `ui.scroll_tracked().flex_row()`; overflow chevron group (ghost icon-xs, `max(120, viewport*0.75)` paging, `TAB_SCROLL_EDGE_TOLERANCE=1` disable) + active-chip scrollIntoView nearest landed on the vendored tracked-scroll patch; inactive-chip × hover-reveal landed via `panel_chip_hover`; chip drag-reorder landed (`panel_chip_drag` — 4px threshold, canonical midpoint insert index, `moveSurface` post-removal adjustment, opacity-50 + primary insert-bar overlays) |
| All surfaces stay mounted (hidden inactive) — scroll/selection survives | data pumps stay live for every open surface; only the active surface paints | implemented |
| Surface contents — 17 kinds; canonical `WorktreesSurface` (#114/#333): `worktree.list` keyed by `{workspace_id}`/`{cwd}` request key, entry rows (Open/Focus/Remove, `eventId`=path), remove-confirm dialog + force `Switch`, create form (branch/base/label → `worktree.create`), keyed `confirmRemove`/`busy`/`createDisabled` parity | `worktrees` + `mcp` + `usage` wired end-to-end — worktrees: `SurfaceDataHost::ensure_worktrees`/`worktrees_action`/`worktrees_props` + `components/worktrees_surface.rs` port (real `ui.text_input` create fields in `MountCx.worktrees`, scope-keyed; `worktrees_retain_scope` per frame = unmount parity); mcp: `ensure_mcp`/`mcp_action`/`mcp_props` + `mcp_sync_machines` (`initMcp` lifecycle) over the existing `mcp.rs` `McpStore` port, `McpSurfaceFixture` render; usage: `ensure_usage`/`usage_action`/`usage_props` + `usage_sync_machines` (`initUsage`) over the `usage.rs` `UsageStore`/`UsageDialog` port — `stateKey` named inputs for the three filter fields, `sections_due` debounce → `usage`/`cost`/`divergence` `plugin_call`s at 60 s, full `FixtureProps` serializer; machines/sessions/agent-details/automations/conversations/secrets already wired; remaining 8 kinds still placeholders | implemented for worktrees+mcp+usage+automations+conversations+secrets — remaining kinds pending |
| `ownsDesktopTitleBar` on Electron wide → drag region + WCO inset + fixed controls strip | n/a decision needed for CPUI window chrome (L1a) | contract decision — record |
| Narrow sheet mode (`max-width: 980px`) | `narrow_panel_sheet` — below `NARROW_PANEL_QUERY` (980px) the panel leaves layout flow (`panel_block = 0`) and renders as a `Sheet side="right"` overlay: `bg-background/60` scrim with outside-press light-dismiss (backdrop blur recorded diff — no cpui backdrop-filter), right-edge sheet at `narrow_sheet_width` = `min(42vw,28rem)` floored 320px, `min(88vw,24rem)` under 760px; slim title row (`narrow && activeSurface`) + same tab bar/surfaces via `right_panel(sheet_w)`; docked resize handle skipped (canonical sheet has none); `SheetHeader sr-only`/`keepMounted`-while-closed unported (cpui has no sr-only; panel state lives in the store) | implemented — `narrow` scenario seeds the open panel; evidence WebP regenerated |
| Resize handle: absolute left-edge 4px strip, `role=separator`, drag + ArrowLeft/Right ±16 (Shift ±48), `aria-valuemin/max/now`, persist on release | custom `panel_resize_handle` — 5px grab strip + 1px line, `CursorIcon::ResizeHorizontal`, drag (panel on right → left-drag grows) + ArrowLeft/Right ±16 / Shift ±48 while focused, persist on release | implemented — `ui.resizable` was replaced by the custom handle so Shift ±48 landed; ARIA separator semantics unported (no row-level a11y API) |
| Width cap `min(0.7·window, row−360)`, min 360, default 540, persisted | `panel_max_w` per frame; stored width read-clamped ≥360, rendered column + layout block clamp to `[360, panel_max_w]` every frame (`clampedWidth` parity — cap never rewrites stored width, panel restores on regrow); drag/keyboard clamp to same | verified — render-time clamp gap fixed (`panel_render_w`) |

## 2. Dependency order (正式構造)

Lower parts land as real components before the regions that compose them;
nothing ships as a stand-in.

1. **Shared row primitives** — `SidebarMenuButton`-equivalent row, two-line
   list row (icon + title + meta), section/disclosure header, `ShowMore`
   button, `HeaderIconButton`, status badge. (L2-adjacent but required by
   L1b shell structure per the revision.)
2. **Sidebar** — chrome header, search field, connection/empty states,
   workspace list (flat + machine folders), `WorkspaceRow`, agent shelves
   + `AgentRow`, footer utilities.
3. **Workspace header** — breadcrumb, `TabStrip` (scroll/overflow/close/
   new-tab), pane summary + badge, zoom/split direct actions, overflow
   menu.
4. **Canvas** — `canvasState` session branches + `Empty` states + pane
   grid (keep terminal mount path).
5. **Right panel** — store parity, 52px tab bar with icons/add-menu/hide,
   keep-mounted surfaces, empty-state launcher, resize handle semantics.
6. **Composition proof** — same-state Electron↔CPUI real-window captures
   (single/multi machine, single/split/zoomed panes, panel open/closed,
   sidebar open/closed, resize, overflow, narrow) → `docs/design/evidence/`.

Recorded non-goals for this gate (tracked, not substituted): context
menus, rename/close/message/copy dialogs, hover tooltips/cards, drag
reorder/swap (HTML5 DnD), inline rename inputs, agent organize mutations
(inbox plugin projection), mobile sheet.

## 3. Ledger corrections required

- `docs/migration/layer-gates.md` L1b verdict reverts to **not
  established**; region-contract doc stays but is necessary-not-
  sufficient per the revision.
- `docs/design/cpui/app-shell-layout.md` gains a pointer here; its
  "product regions" row must not be cited as L1b evidence until §2
  completes and the proof lands.
