# CPUI app-shell layout contract (issue #1015, #908 layer gate L1b)

Canonical region contract for the CPUI product shell, derived from the
app-shell 正本 (`docs/design/ux/app-shell.md`) and the Electron sources it
cites (`src/AppShell.tsx`, `src/shell/chrome/WorkspaceHeader.tsx`,
`src/shell/canvas/workspace.tsx`, `src/shell/panels/RightPanel.tsx`,
`src/lib/pane/canvas.ts`, `src/index.css`). **Authority note (ADR-0043,
#1309):** the *visual/structural* canonical is now the Pen document —
`docs/design/cpui/pen-canonical.md` maps the Pen shell nodes
(`rQn7x`/`oEOh5` trees) onto these regions; where a Pen dimension,
color, radius or information hierarchy differs from the Electron-derived
values below, **Pen wins** and this contract's metrics are updated by
the owning ticket. Extracted Pen geometry for every region is recorded
in `../conformance/pen-geometry-audit.md` (#1015 input). The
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
content and full application integration remain #939/#1006 frozen scope.

Window chrome (titlebar, traffic lights, WCO) follows the L1a contract
(#1014, ADR-0042), including its actual content-area and inset rules.
No approximate chrome or alternate rendering path may substitute for it.

## 1. Region tree

```
window content (root row, h = window height)
├─ sidebar            resizable column      [when open]
├─ divider            1px border            [when open]
├─ content column     flex-1 column
│  ├─ workspace header   52px row
│  ├─ divider            1px border
│  └─ canvas             flex-1, p-2, clips
└─ right panel        docked column         [when open]
   └─ resize handle   5px strip on its left edge
```

There is **no full-width topbar**. The Electron client's 52px
`--workspace-topbar-height` rows are the *sidebar header* and the
*workspace header*; they share the top edge. The earlier CPUI dev
topbar (`product_app.rs`) was scaffold, not contract, and is removed.

## 2. Region metrics

| Region | Size | Stretch / min / max | Persistence |
| --- | --- | --- | --- |
| Sidebar | default 256px | min 208px (`13*16`); max `max(208, floor(window_w) - 640)` (`MAIN_CONTENT_MIN_WIDTH = 40*16`) | `herdr-t3:sidebar-width`; open flag `herdr-t3:sidebar-open` |
| Sidebar rail | engine `ui.resizable` splitter | 5px hit area, 1px painted line, keyboard ±16px / Home / End, a11y `Splitter` role | — |
| Workspace header | 52px fixed | `h-(--workspace-topbar-height)`; never shrinks | — |
| Canvas padding | 8px (`p-2`) all sides | — | — |
| Right panel | default 540px | min 360px; max `min(floor(0.7 * window_w), content_row_w - 360)` (`MAX_WIDTH_FRACTION`, `SIBLING_MIN_WIDTH`) | `herdr-t3:right-panel-width` |
| Panel resize handle | 5px strip | drag on left edge; ArrowLeft/Right ±16px, Shift ±48px | writes on release/commit like TS |

Sidebar brand-width probing and rail double-click width reset are open
canonical requirements, not approved approximations. An engine API gap
does not waive them or establish L1b.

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
follow L1a. Plugin-specific contents remain frozen.

## 4. Canvas and pane frames

- Canvas clips (`overflow-hidden`) and pads 8px. Pane frames are
  **herdr-owned**: `snapshot.layouts[]` for the active tab carries
  `panes[].rect` in layout-area units plus `area`; the shared
  `state_projections::derive_workspace` + `pane_canvas_view` port
  (`src/lib/pane/canvas.ts`) normalizes them to 0..1 fractions —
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
  are tabs, the terminal stays live.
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

## 6. L1a handoff

When the window-chrome contract lands: traffic-light / caption-button
insets apply to the *top 52px rows* (sidebar header left inset on
macOS, `wco:` right inset on Windows when the inline panel owns the
titlebar — `ownsDesktopTitleBar = isOpen && !narrow`). Region metrics
in §2 are unaffected; only horizontal padding of the two header rows
changes.
