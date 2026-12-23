/**
 * Pane scrollbar math (issue #1398) — the Electron-leg mirror of
 * herdr's `src/ui/scrollbar.rs` and `state_projections::scrollbar`.
 * All positions are fractions of the track (0 = top, 1 = bottom);
 * offsets are `offset_from_bottom` rows.
 */

export interface ScrollbarMetrics {
  /** Rows the viewport sits above the bottom (0 = live edge). */
  offsetFromBottom: number;
  /** Deepest reachable offset. */
  maxOffsetFromBottom: number;
  /** Visible terminal rows. */
  viewportRows: number;
}

/** herdr `should_show_scrollbar`: only scrollable panes get a bar. */
export function scrollbarVisible(m: ScrollbarMetrics): boolean {
  return m.maxOffsetFromBottom > 0;
}

/**
 * `(topFrac, lenFrac)` of the thumb inside the track, or `null` when
 * there is nothing to scroll (herdr `scrollbar_thumb`).
 */
export function scrollbarThumb(m: ScrollbarMetrics): [number, number] | null {
  if (!scrollbarVisible(m)) return null;
  const total = m.maxOffsetFromBottom + m.viewportRows;
  if (!(total > 0)) return null;
  const len = Math.min(Math.max(m.viewportRows / total, 0), 1);
  const travel = 1 - len;
  const fromTop = Math.min(
    Math.max((m.maxOffsetFromBottom - m.offsetFromBottom) / m.maxOffsetFromBottom, 0),
    1,
  );
  return [fromTop * travel, len];
}

/**
 * Grab offset (fraction of track) when `posFrac` lands inside the
 * thumb — `pos - thumbTop` — else `null` (herdr
 * `scrollbar_thumb_grab_offset`).
 */
export function scrollbarGrabOffset(m: ScrollbarMetrics, posFrac: number): number | null {
  const thumb = scrollbarThumb(m);
  if (!thumb) return null;
  const [top, len] = thumb;
  return posFrac >= top && posFrac < top + len ? posFrac - top : null;
}

/**
 * `offset_from_bottom` for a pointer at `posFrac` on the track.
 * `grabFrac` is the thumb grab offset from {@link scrollbarGrabOffset},
 * or `null` for a track click — which centers the thumb on the pointer
 * (herdr `scrollbar_offset_from_row`, `grab = len/2`).
 */
export function scrollbarOffsetAt(
  m: ScrollbarMetrics,
  posFrac: number,
  grabFrac: number | null,
): number | null {
  const thumb = scrollbarThumb(m);
  if (!thumb) return null;
  const [, len] = thumb;
  const travel = 1 - len;
  if (!(travel > 0)) return 0;
  const grab = grabFrac ?? len / 2;
  const desiredTop = Math.min(Math.max(posFrac - grab, 0), travel);
  const scrolledFromTop = desiredTop / travel;
  return Math.min(
    Math.max(Math.round(m.maxOffsetFromBottom * (1 - scrolledFromTop)), 0),
    m.maxOffsetFromBottom,
  );
}
