import type { PaneInfo, PaneLayoutSnapshot } from "../../../../shared/protocol.ts";
import { paneTitle } from "../model/workspace.ts";
import { splitPathFromId } from "../model/paneLayout.ts";

/*
 * Workspace-canvas pane model (issue #324): the pure derivation
 * WorkspaceCanvas applies to herdr's pane layout — which panes are
 * visible, where each frame sits (as fractions of the layout area),
 * which pane is focused, and which hairline emphasis the frame gets.
 * Zoomed layouts show only the focused pane full-bleed; every other
 * pane keeps herdr's reported rect. Geometry is emitted as 0..1
 * fractions so renderers (CSS percentages, GPUI bounds) stay
 * resolution-independent.
 */

/** Normalized pane frame: fractions of the layout area, each in 0..1. */
export interface PaneFrameGeometry {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** Split-boundary hairline class (interaction.md §1, issue #432). */
export type PaneFrameEmphasis = "none" | "focused" | "unfocused";

export interface CanvasPaneView {
  pane: PaneInfo;
  title: string;
  focused: boolean;
  /** Normalized geometry; null when herdr reported no rect for the pane. */
  frame: PaneFrameGeometry | null;
  emphasis: PaneFrameEmphasis;
}

/**
 * One draggable split boundary (issue #1264): `frame` is the split
 * node's normalized rect; the divider sits at `ratio` along the split
 * axis (`right` → vertical line on x, `down` → horizontal on y).
 * `path` is the decoded `layout.set_split_ratio` path — `null` when
 * herdr's split id does not decode, making the boundary non-draggable.
 */
export interface CanvasSplitView {
  id: string;
  direction: string;
  ratio: number;
  path: boolean[] | null;
  frame: PaneFrameGeometry;
}

export interface PaneCanvasView {
  zoomed: boolean;
  /** Drag-swap is only meaningful with 2+ visible panes and no zoom. */
  canDragPanes: boolean;
  panes: CanvasPaneView[];
  /** Split boundaries for drag-resize; empty while zoomed. */
  splits: CanvasSplitView[];
}

export function paneCanvasView(
  tabPanes: readonly PaneInfo[],
  layout: PaneLayoutSnapshot | null | undefined,
  focusedPane: PaneInfo | null | undefined,
): PaneCanvasView {
  const zoomed = layout?.zoomed === true;
  // herdr's zoom shows only the focused pane, full-bleed (issue #75).
  const visible = zoomed && focusedPane ? [focusedPane] : [...tabPanes];
  const area = layout?.area ?? { width: 1, height: 1 };
  const panes = visible.map((pane) => {
    const focused = layout
      ? pane.pane_id === layout.focused_pane_id
      : pane.focused === true;
    let frame: PaneFrameGeometry | null = null;
    if (zoomed) {
      frame = { x: 0, y: 0, width: 1, height: 1 };
    } else {
      const rect = layout?.panes.find((p) => p.pane_id === pane.pane_id)?.rect;
      if (rect) {
        frame = {
          x: rect.x / Math.max(area.width, 1),
          y: rect.y / Math.max(area.height, 1),
          width: rect.width / Math.max(area.width, 1),
          height: rect.height / Math.max(area.height, 1),
        };
      }
    }
    const emphasis: PaneFrameEmphasis =
      zoomed || visible.length <= 1 ? "none" : focused ? "focused" : "unfocused";
    return { pane, title: paneTitle(pane), focused, frame, emphasis };
  });
  const splits: CanvasSplitView[] = zoomed
    ? []
    : (layout?.splits ?? []).map((s) => ({
        id: s.id,
        direction: s.direction,
        ratio: s.ratio,
        path: splitPathFromId(s.id),
        frame: {
          x: s.rect.x / Math.max(area.width, 1),
          y: s.rect.y / Math.max(area.height, 1),
          width: s.rect.width / Math.max(area.width, 1),
          height: s.rect.height / Math.max(area.height, 1),
        },
      }));
  return {
    zoomed,
    canDragPanes: !zoomed && panes.length > 1,
    panes,
    splits,
  };
}
