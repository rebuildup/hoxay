//! Drag & drop payloads, the drag ghost and the reorder math for the
//! GPUI shell (issue #749).
//!
//! This is the port of the TS HTML5 drag layers:
//!
//! - `src/shell/chrome/TabStrip.tsx` — tab pill drag → `tab.move`
//! - `src/shell/chrome/WorkspaceSidebar.tsx` — workspace row drag →
//!   `workspace.move` (same-machine only)
//! - `src/shell/canvas/workspace.tsx` — pane frame drag → `pane.swap`
//!   (`source_pane_id`/`target_pane_id`; disabled while zoomed)
//! - `src/components/ui/layout/sidebar.tsx` + `src/hooks/useResizeDrag.ts` —
//!   the sidebar width rail
//!
//! Payloads are the `on_drag` state types; gpui's `active_drag`
//! machinery supplies the threshold, the ghost view under the cursor,
//! capture-phase `on_drag_move` tracking (insertion side) and
//! `on_drop`/`can_drop`/`drag_over` on the targets. All four upstream
//! RPCs exist (`shared/protocol.ts`, `crates/protocol-codec`) — nothing
//! here is stubbed.

use gpui::{div, px, App, AppContext, Context, Entity, IntoElement, Render, Styled, Window};
use ui_kit::tokens::Palette;

/// Which half of a drop target the pointer is over — the TS
/// `side: "before" | "after"` (`src/lib/list/reorder.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropSide {
    Before,
    After,
}

/// `moveInsertIndex` port (`src/lib/list/reorder.ts`, issues #111/#152):
/// herdr's `insert_index` is a *pre-removal* insertion point — the
/// item lands before the element currently at that index (`length`
/// appends). Adjacent drops — landing where the item already sits —
/// are no-ops and return `None` so no RPC fires. Verified against
/// herdr 0.9.5 upstream.
pub fn move_insert_index(from: usize, target: usize, side: DropSide) -> Option<usize> {
    let to = target + usize::from(side == DropSide::After);
    (to != from && to != from + 1).then_some(to)
}

/// Drag payload for a tab-strip pill → `tab.move {tab_id,
/// insert_index}`.
#[derive(Debug, Clone)]
pub struct TabDrag {
    pub tab_id: String,
}

/// Drag payload for a sidebar workspace row → `workspace.move
/// {workspace_id, insert_index}` within `machine`'s ordered list.
#[derive(Debug, Clone)]
pub struct WorkspaceDrag {
    pub machine: String,
    pub workspace_id: String,
}

/// Drag payload for a pane → `pane.swap {source_pane_id,
/// target_pane_id}`.
#[derive(Debug, Clone)]
pub struct PaneDrag {
    pub pane_id: String,
}

/// Marker payload for the sidebar resize rail — the measured start
/// anchor lives on `AppView::sidebar_resize` (set by the `on_drag`
/// constructor at drag start), not in the payload, because the
/// payload value is fixed at element build time.
#[derive(Debug, Clone, Copy)]
pub struct SidebarResize;

/// Marker payload for the docked right-panel resize rail (issue #806)
/// — same anchor-on-view pattern as `SidebarResize`.
#[derive(Debug, Clone, Copy)]
pub struct PanelResize;

/// Drag payload for docked-panel tab reorder (issue #806) — the
/// surface id, like `TabDrag`'s tab id.
#[derive(Debug, Clone)]
pub struct PanelTabDrag {
    pub surface_id: String,
}

/// Which axis a split boundary drags along — herdr `right` splits
/// place children side by side (vertical divider, x axis), `down`
/// splits stack them (horizontal divider, y axis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitResizeAxis {
    X,
    Y,
}

/// Drag payload for a pane split boundary → throttled
/// `layout.set_split_ratio` writes (issue #1264), the GUI analogue of
/// herdr's `PaneSplit` chrome drag (`mouse.rs`). `origin`/`length`/
/// `pos` are fractions of the canvas container along `axis`;
/// `path` is the `set_split_ratio` tree path decoded from the
/// snapshot's split id. `machine`/`workspace_id`/`tab_id` pin the
/// drag to the layout scope it started in — a scope change cancels
/// the stream like herdr's topology-signature guard.
#[derive(Debug, Clone)]
pub struct SplitResize {
    pub split_id: String,
    pub path: Vec<bool>,
    pub tab_id: String,
    pub machine: String,
    pub workspace_id: Option<String>,
    pub axis: SplitResizeAxis,
    pub origin: f64,
    pub length: f64,
    pub pos: f64,
}

/// Drag payload for a pane scrollbar thumb → throttled `pane.scroll`
/// writes (issue #1398), the GUI analogue of herdr's
/// `ClientChromeDrag::PaneScrollbar` (`client/shell/mouse.rs`). The
/// grab offset, 33ms send cadence and track-press suppression live on
/// `AppView::scrollbar_drag`; `machine`/`pane_id` pin the stream to
/// the pane whose scrollbar was pressed.
#[derive(Debug, Clone)]
pub struct ScrollbarDrag {
    pub machine: String,
    pub pane_id: String,
}

/// The ghost view gpui renders under the cursor for every payload —
/// a small rounded chip. `cursor_offset` keeps it aligned like the
/// source element's top-left under the pointer (the TS default
/// `dragImage` posture).
pub struct DragGhost {
    palette: Palette,
}

impl DragGhost {
    pub fn new(palette: Palette) -> Self {
        DragGhost { palette }
    }
}

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(120.0))
            .h(px(24.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(self.palette.border)
            .bg(self.palette.card)
    }
}

/// Convenience for the `on_drag` constructors — every payload shares
/// the same chip ghost.
pub fn ghost_entity(
    palette: Palette,
    cx: &mut App,
) -> Entity<DragGhost> {
    cx.new(|_| DragGhost::new(palette))
}
