# CPUI app-shell layout contract (issue #1015, #908 layer gate L1b)

Canonical region contract for the CPUI product shell, derived from the
app-shell 正本 (`docs/design/ux/app-shell.md`) and the Electron sources it
cites (`web/src/AppShell.tsx`, `web/src/shell/chrome/WorkspaceHeader.tsx`,
`web/src/shell/canvas/workspace.tsx`, `web/src/shell/panels/RightPanel.tsx`,
`web/src/lib/pane/canvas.ts`, `web/src/index.css`). **Authority note (ADR-0043,
#1309):** the *visual/structural* canonical is now the Pen document —
`docs/design/cpui/pen-canonical.md` maps the Pen shell nodes
(`rQn7x`/`oEOh5` trees) onto these regions; where a Pen dimension,
color, radius or information hierarchy differs from the Electron-derived
values below, **Pen wins** and this contract's metrics are updated by
the owning ticket. Extracted Pen geometry for every region is recorded
in `../conformance/pen-geometry-audit.md` (#1015 input); the Pen-measured
values are incorporated below (audit §2–§4, `.pen` blob `2145a837`).
The
Electron-derived content below remains the
semantic/behavioral contract (region roles, ordering, persistence,
herdr-owned geometry). **L1b is unestablished and this
region-only contract is insufficient for acceptance** (#908, 2026-12-04).
#1015 must first inventory the actual Electron component/state structure,
including `WorkspaceSidebar`, `SidebarChrome`, `WorkspaceRow`, `AgentRow`,
header/tabs, simultaneous multiple panes/zoom and panel dock/overlay/resize.
Single-machine lists are flat; multiple machines use canonical folder
grouping, never invented Machines/Workspaces headings. Necessary lower
components are final product components within L1b; only plugin-specific
content and full application integration remain #939/#1006 frozen scope
by default. [Individual assignments](../../migration/layer-gates.md#individual-feature-tickets-1789)
do not expand L1b.

Window chrome (titlebar, traffic lights, WCO) follows the L1a contract
(#1014, ADR-0042), including its actual content-area and inset rules.
No approximate chrome or alternate rendering path may substitute for it.

## 1. Region tree

```
window content (root row, h = window height)
├─ sidebar            256px resizable column   [when open]
│  ├─ sidebar header  52px macOS / 40px Windows WCO / 0 hidden (macOS fullscreen)
│  ├─ sidebar body    scrollable: search row + workspace/agent lists
│  ├─ agents dock     256px attention / 296px working   [when agents present]
│  └─ sidebar footer  usage/actions row
├─ divider            1px border            [when open]
├─ content column     flex-1 column
│  ├─ workspace header   52px row
│  ├─ divider            1px border
│  └─ canvas             flex-1, pane-grid inset+gap 8, clips
└─ right panel        540px docked column   [when open]
   ├─ panel tab bar   52px row (same chrome grammar as workspace header)
   └─ resize handle   5px strip on its left edge
```

There is **no full-width topbar**. The Electron client's 52px
`--workspace-topbar-height` rows are the *sidebar header* and the
*workspace header*; they share the top edge. The earlier CPUI dev
topbar (`product_app.rs`) was scaffold, not contract, and is removed.

## 2. Region metrics

| Region | Size | Stretch / min / max | Persistence |
| --- | --- | --- | --- |
| Sidebar | 256px (Pen `k8KEr`/`g9rctj`) | Electron semantic: min 208px (`13*16`); max `max(208, floor(window_w) - 640)` (`MAIN_CONTENT_MIN_WIDTH = 40*16`); Pen defines no min/max — Electron rule stays the resize contract | `herdr-t3:sidebar-width`; open flag `herdr-t3:sidebar-open` |
| Sidebar header | 52px macOS windowed/hover; 40px Windows WCO/hover; 0 hidden on both platforms in fullscreen — Pen `ESIWs` variants | — | — |
| Sidebar rail | engine `ui.resizable` splitter | 5px hit area, 1px painted line, keyboard ±16px / Home / End, a11y `Splitter` role | — |
| Agents dock | 256px (full/attention) / 296px (working) — Pen `l82vJ1` | inside sidebar column | — |
| Workspace header | 52px fixed — Pen `QNJRq` | `h-(--workspace-topbar-height)`; never shrinks | — |
| Canvas padding | 8px all sides — Pen `pane-grid-inset` | — | — |
| Pane grid gap | 8px between pane frames — Pen `VkInI` `gap` | equal to the inset in the accepted design; kept as a distinct named metric | — |
| Right panel | 540px (Pen `zGpFe` family) | Electron semantic: min 360px; max `min(floor(0.7 * window_w), content_row_w - 360)` (`MAX_WIDTH_FRACTION`, `SIBLING_MIN_WIDTH`) | `herdr-t3:right-panel-width` |
| Panel tab bar | 52px — Pen `oXyGA`, same chrome row grammar as the workspace header | fixed | — |
| Panel resize handle | 5px strip | drag on left edge; ArrowLeft/Right ±16px, Shift ±48px | writes on release/commit like TS |

Sidebar brand-width probing and rail double-click width reset are open
canonical requirements, not approved approximations. An engine API gap
does not waive them or establish L1b.

Sidebar internals (Pen `k8KEr` tree, audit §2): search row `pUQkZ`
inner w 240 pad 8 (outer gap 12); workspace list `s8B29R` pad 8 gap 1;
workspace row `KGigE` w 240 — flat pad `[6,10]` gap 8, folder pad
`[6,10,6,28]` gap 8; agent row `WSxli` w 240 pad `[6,10]` gap 6 with
14×14 agent icon and 144×16 prompt box; shelf header `fs2Wu` h 32 pad
`[0,8,0,10]` gap 6; sidebar footer `r7BCX` w 240 pad `[4,8,8,8]` gap 4.
Pen row heights are content-hugging (`h` undefined) — the contract
rule is **hug content**, not invented fixed px; any fixed height must
come from a measured Pen variant.

## 3. Workspace header (52px row)

Single row, `items_center`, left-to-right:

1. Breadcrumb `machine › workspace` (muted machine, medium workspace).
2. Hairline separator + tab pills for the active tab's workspace tabs
   (click → `tab.focus`-equivalent `focus_tab` bridge call).
3. Spacer.
4. Focused pane identity: title + `· agent_status` (muted).

The list above preserves an earlier region description, not the accepted
header inventory. #1015 must reconstruct the actual `WorkspaceHeader`
structure and its canonical operations, without inventing header buttons
or deferring basic shell layout to #1006. `wco:`/`drag-region` reservations
follow L1a. Plugin-specific contents are not shell acceptance evidence.

Pen-measured header anatomy (`ObqcY`/`aNN60`/`TdUiN` family, audit §2–§3)
— visual canonical; ordering above stays the semantic contract:

- Row height 52; header-left group gap 12 (`aNN60`).
- Breadcrumb `Mesd1`: h 32, pad `[0,12]`, gap 8.
- Tab switch / panel controls clusters: h 32, pad 3, gap 2 (`oYxBP`,
  `CL31v`).
- Tabs viewport `bhOGx`: h 26, gap 2; tabs row gap 2; edge fade
  24×26 (`Tabs Fade`).
- Tab `qFaAN`: h 26, pad `[0,10]`, gap 6.
- Icon buttons `oN5L3` tri-size: sm 28×28, xs 24×24, micro 20×20 —
  new-tab/history affordances (`iNmHW`, `Y8M4v`/`c1dUw`) use this
  grammar; panel toggles use Panel Control `e8gUpQ` 26×26.

## 4. Canvas and pane frames

- Canvas clips (`overflow-hidden`) and pads 8px. The pane grid adds an
  8px gap between frames (Pen `VkInI`; equal to the inset in the
  accepted design — inset and gap are separate named metrics).
  Pane frames are
  **herdr-owned**: `snapshot.layouts[]` for the active tab carries
  `panes[].rect` in layout-area units plus `area`; the shared
  `state_projections::derive_workspace` + `pane_canvas_view` port
  (`web/src/lib/pane/canvas.ts`) normalizes them to 0..1 fractions —
  resolution independent, identical to the Electron percentages.
- Zoomed layouts render only the focused pane, full-bleed
  (`frame = {0,0,1,1}`); the model decides, the renderer obeys.
- Emphasis hairlines (interaction.md §1, issue #432): `none` → no
  border (single-pane/zoomed); `focused` → 1px `foreground/15`
  (dark `foreground/30`); `unfocused` → 1px `border/40`.
- CPUI positioning: the frame area is a `Direction::Stack` inside the
  padded canvas; each pane is a fixed-px child at
  `offset(frame.x * area_w, frame.y * area_h)` sized
  `frame.w * area_w × frame.h * area_h`. The engine has no
  percent-offset, so fractions are resolved against the canvas pixel
  size derived from `ui.window_size()` minus the contract chrome
  metrics above — a pure function of window size and panel state,
  re-evaluated every frame (resize propagates without stored state).
- Pane without a reported `rect` renders nothing (TS emits a
  position-less absolute div — degenerate; skipping is the honest
  equivalent).
- Pen pane anatomy (`Q4slM` family): title bar h 28, pad `[0,6,0,10]`,
  gap 6 (`gZ4Yj`); body pad `[0,10,10,10]` (`g9a7eS`); states
  focused/unfocused/hover. The 420×180 demo frame is a spec sample,
  not a contract size — real frames stay herdr-owned as above.
- Split/resize/swap/zoom are **herdr rpc**, never local layout:
  `pane.split {direction}`, `pane.zoom {pane_id}`,
  `pane.swap {source_pane_id, target_pane_id}`,
  `layout.set_split_ratio`. The UI sends the command; the next
  snapshot's `layouts[].panes[].rect` re-positions frames; terminal
  resize follows the painted bounds through `TerminalHost::paint` →
  `measure_host` (existing path). Drag-swap (HTML5 DnD, issue #111)
  has no CPUI pointer-drag equivalent yet — recorded gap.

## 5. Overflow, clipping, z-order

- Sidebar body scrolls vertically when the machine/workspace list
  overflows; the header row and footer stay fixed.
- Canvas clips; pane frames never escape it.
- Right panel is a sibling of the *content column* (header + canvas
  together), matching T3 `ChatView` docking (issue #333) — surfaces
  are tabs, the terminal stays live. Pen `N69q2W` family: 540px wide,
  panel tab bar h 52 (`oXyGA`, pad `[0,6,0,8]` gap 4, tab switch h 32,
  tabs fade 24×24, caption cluster pad `[0,0,0,8]`) sharing the
  workspace-header chrome grammar; surface host pads `[8,11,0,6]`.
- Overlays (command palette, dialogs, toasts) render last in the root
  stack — above every region, unclipped.
- Narrow-viewport right-panel sheet mode is required wherever the current
  Electron `RightPanel` selects `narrow`. Derive the exact breakpoint and
  geometry from the source inventory; desktop targeting does not waive
  canonical responsive behavior. Dock/open/close/resize/overlay and
  simultaneous region placement must all be demonstrated.
  Implementation: below `RIGHT_PANEL_NARROW_QUERY` (`max-width: 980px`)
  the panel leaves layout flow and renders as a right-edge `Sheet`
  overlay (`bg-background/60` scrim + light-dismiss, `min(42vw,28rem)`
  width floored at 320px, `min(88vw,24rem)` under 760px, slim title row,
  `bg-popover` surface) over the full-width content column. Backdrop
  blur is a recorded diff.

## 6. Local intent vs remote authority (issue #1637)

Feedback that is **locally determinable** must paint on the next frame;
it must not wait for the remote RPC acknowledgement or the confirming
snapshot. The authority/merge contract, implemented by
`state_projections::focus_intent` + `BridgeHost`'s focus-intent state
(`crates/ui-cpui/src/host/bridge.rs`):

| Operation class | Authority | Contract |
| --- | --- | --- |
| Focus/selection display: `workspace.focus`, `tab.focus`, `pane.focus`, `select_workspace`, pane/tab/workspace row activation | **Local intent + remote reconcile** | The click records a `FocusIntent` (latest wins per machine). The overlay merges into `snapshots[machine]` on the next UI `poll` — before any network wait — patching `focused_*` ids, per-entity `focused` flags, `active_tab_id` and layout `focused_pane_id` so the post-ack snapshot renders identically. Every incoming snapshot is re-overlaid while pending, so a late/stale/reordered snapshot cannot clobber newer intent. Reconcile mutations report through `poll()`'s changed flag and bump `snapshot_seq`, so the overlay/restore repaints on the next frame without waiting for an inbound frame. |
| Pending-intent ack | **Causal: rpc ok + matching remote report** | Ack is not id-equality alone: snapshot fetches race (dedup keys on wire JSON, not state age), so a snapshot reporting the intent's ids can be causally older than the mutation. The intent acks only when `rpc_ok` (herdr's `rpc_result` ok for `focus-intent-{gen}`) is set AND the freshest remote report — the stash while overlaid, else the live snapshot — matches the intent's ids; a matching snapshot after `rpc_ok` also acks directly. `rpc_ok` arriving against an already-matching remote report acks immediately (dedup may suppress an identical refetch). Residual: a stale *fetch* completing after `rpc_ok` can still deliver older non-focus fields; focus ids converge on the next push and no remote sequence exists to fully order fetches — recorded, not waived. |
| Pending-intent failure/rollback | **Explicit surface, no fake success** | `focus-intent-{gen}` rpc ids correlate `rpc_result` failures to the issuing generation: the intent expires, the stashed remote snapshot restores verbatim, and the shell raises a toast (`drain_focus_errors` → `push_error`). Focus misses are exempt from `machine_errors` (surface data, not machine ill-health). Send failure, `machine_disconnect`/`machine_remove`, and `ready` (new session epoch) also expire the intent. `FOCUS_INTENT_TTL` (10 s) bounds any lost RPC/snapshot. The raw stash belongs to the machine's *displayed overlay*, not to the pending entry's `applied` flag: a rapid repeat that replaces the entry before the next reconcile still restores authoritative truth on failure/disconnect/TTL — the previous overlay can never stay pinned. |
| Menu/popover open, router/hash navigation, sidebar machine pick, rename/message drafts, panel open/close | **Local authoritative** | Pure client state (cpui popup, `Router`, `ShellView`, dialog `RefCell`s) — already next-frame; no remote round-trip exists to wait on. |
| Rename (`tab.rename`, workspace/agent rename dialogs), label/metadata edits | **Remote authoritative result, local dialog feedback** | The dialog/draft is local state and closes on submit next-frame; the new label itself waits for the confirming snapshot — herdr owns the stored label and there is no locally resolvable truth to overlay. A failed `rpc_result` surfaces via `machine_errors`/toasts; the old label remains displayed (never fabricated). |
| Structure: workspace/tab/pane create, split, swap, zoom, close, reorder (`tab.move`, drag-reorder), equalize, `workspace.move` | **Remote authoritative** | herdr owns geometry and membership; the UI sends the RPC and the next snapshot re-derives (`derive_workspace` + `pane_canvas_view`). No optimistic structure is fabricated; failures surface via `rpc_result` → `machine_errors`/toasts. Local feedback is limited to the initiating control's own pressed/disabled state — structural certainty being remote-authoritative is not by itself a reason to delay *that* feedback, but no structural overlay is invented. |
| Scroll/viewport position | **Server-authoritative with local gesture path** | `pane.scroll`/`terminal_scroll` egress plus `pane.scroll_changed` events own the shared offset; observe-mode wheel gestures apply locally in the terminal crates (#1634–#1636 track). `pane.resize`/`pane.zoom` are remote-authoritative structure. The UI never invents scroll state. |
| Terminal bytes/echo | **Never fabricated** | Attach stream is the truth; nothing the user typed is echoed or replayed locally (AGENTS.md §3, terminal-io.md §1). |

Ordering/backpressure is unchanged: intents are per-machine single-slot
state merged on the existing UI poll tick — no new queues, no RPC
storm (one intent record per user action, RPCs still serialize through
the hub), and the UI thread never blocks on network or IO.

Deferred (recorded, not waived): the palette Goto sequencer
(`PaletteJump`) intentionally awaits correlated `rpc_result`s before
navigating — its intermediate stages record no intent so the origin
canvas is not pre-empted; `pane.focus_direction` and the attach
channel's link-press `pane.focus` (`terminal/attach.rs`, `ui-focus-*`
ids) are remote-authoritative until their target is locally
resolvable. Registry chords that name a concrete tab/pane
(`tab.next`/`previous`/`goto`/`last`, `pane.cycle`) already route
through `focus_tab`/`focus_pane`, so they share the intent contract;
chords that create/close/split/zoom stay remote-authoritative per the
table above.

## 7. L1a handoff

When the window-chrome contract lands: traffic-light / caption-button
insets apply to the *top 52px rows* (sidebar header left inset on
macOS, `wco:` right inset on Windows when the inline panel owns the
titlebar — `ownsDesktopTitleBar = isOpen && !narrow`). Region metrics
in §2 are unaffected; only horizontal padding of the two header rows
changes.
