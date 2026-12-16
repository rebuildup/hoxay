//! Pane scrollbar math (issue #1398) — the GUI analogue of herdr's
//! `src/ui/scrollbar.rs`. All positions are fractions of the track
//! (0 = top, 1 = bottom); offsets are `offset_from_bottom` rows.
//!
//! Mirrors herdr `scrollbar_thumb` / `scrollbar_offset_from_row` /
//! `scrollbar_offset_from_drag_row`: the thumb length is the viewport's
//! share of `viewport_rows + max_offset_from_bottom`, its position
//! tracks `max - offset` (scrolled-from-top), and a pointer position
//! maps back through the same linear transform — a track click centers
//! the thumb on the pointer (`grab = len/2`), a thumb drag keeps the
//! press offset inside the thumb.
//!
//! Mirrors `src/lib/model/scrollbar.ts` on the Electron leg.

/// Scroll position inputs shared by all three legs — the same triple
/// herdr's `ScrollMetrics` carries (`pane.scroll_changed` /
/// `pane.scroll` replies / snapshot seed).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarMetrics {
    /// Rows the viewport sits above the bottom (0 = live edge).
    pub offset_from_bottom: f64,
    /// Deepest reachable offset.
    pub max_offset_from_bottom: f64,
    /// Visible terminal rows.
    pub viewport_rows: f64,
}

impl ScrollbarMetrics {
    /// herdr `should_show_scrollbar`: only scrollable panes get a bar.
    pub fn visible(&self) -> bool {
        self.max_offset_from_bottom > 0.0
    }

    /// `(top_frac, len_frac)` of the thumb inside the track, or `None`
    /// when there is nothing to scroll or the viewport fills it.
    pub fn thumb(&self) -> Option<(f64, f64)> {
        if !self.visible() {
            return None;
        }
        let total = self.max_offset_from_bottom + self.viewport_rows;
        if total > 0.0 {
            let len = (self.viewport_rows / total).clamp(0.0, 1.0);
            let travel = 1.0 - len;
            let from_top = ((self.max_offset_from_bottom - self.offset_from_bottom).max(0.0)
                / self.max_offset_from_bottom)
                .min(1.0);
            Some((from_top * travel, len))
        } else {
            None
        }
    }

    /// Grab offset (fraction of track) when `pos_frac` lands inside the
    /// thumb — `Some(pos - thumb_top)` — else `None` (herdr
    /// `scrollbar_thumb_grab_offset`).
    pub fn grab_offset(&self, pos_frac: f64) -> Option<f64> {
        let (top, len) = self.thumb()?;
        (pos_frac >= top && pos_frac < top + len).then_some(pos_frac - top)
    }

    /// `offset_from_bottom` for a pointer at `pos_frac` on the track.
    /// `grab_frac` is the thumb grab offset from [`Self::grab_offset`],
    /// or `None` for a track click — which centers the thumb on the
    /// pointer (herdr `scrollbar_offset_from_row`, `grab = len/2`).
    pub fn offset_at(&self, pos_frac: f64, grab_frac: Option<f64>) -> Option<f64> {
        let (_, len) = self.thumb()?;
        let travel = 1.0 - len;
        if travel > 0.0 {
            let grab = grab_frac.unwrap_or(len / 2.0);
            let desired_top = (pos_frac - grab).clamp(0.0, travel);
            let scrolled_from_top = desired_top / travel;
            Some(
                (self.max_offset_from_bottom * (1.0 - scrolled_from_top))
                    .round()
                    .clamp(0.0, self.max_offset_from_bottom),
            )
        } else {
            Some(0.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(offset: f64, max: f64, rows: f64) -> ScrollbarMetrics {
        ScrollbarMetrics {
            offset_from_bottom: offset,
            max_offset_from_bottom: max,
            viewport_rows: rows,
        }
    }

    #[test]
    fn hidden_without_scrollback() {
        assert!(!metrics(0.0, 0.0, 24.0).visible());
        assert!(metrics(0.0, 10.0, 24.0).visible());
        assert!(metrics(5.0, 10.0, 24.0).visible());
    }

    #[test]
    fn thumb_geometry_matches_herdr() {
        // herdr example shape: max=100, viewport=24 -> total 124,
        // len_frac = 24/124 ≈ 0.1935.
        let m = metrics(0.0, 100.0, 24.0);
        let (top, len) = m.thumb().unwrap();
        assert!((len - 24.0 / 124.0).abs() < 1e-9);
        // offset 0 (bottom) -> thumb at bottom of track.
        assert!((top + len - 1.0).abs() < 1e-9);
        // offset = max (top of scrollback) -> thumb top at 0.
        let m_top = metrics(100.0, 100.0, 24.0);
        let (top2, _) = m_top.thumb().unwrap();
        assert!(top2.abs() < 1e-9);
        // halfway -> thumb centered in travel.
        let m_mid = metrics(50.0, 100.0, 24.0);
        let (top3, _) = m_mid.thumb().unwrap();
        assert!((top3 - (1.0 - len) / 2.0).abs() < 1e-9);
    }

    #[test]
    fn grab_offset_only_inside_thumb() {
        let m = metrics(0.0, 100.0, 24.0);
        let (top, len) = m.thumb().unwrap();
        let grab = m.grab_offset(top + len / 2.0).unwrap();
        assert!((grab - len / 2.0).abs() < 1e-12);
        assert_eq!(m.grab_offset(top - 0.01), None);
        assert_eq!(m.grab_offset(top + len + 0.01), None);
    }

    #[test]
    fn track_click_centers_thumb() {
        let m = metrics(0.0, 100.0, 24.0);
        // Click at track fraction 0.25 with no grab -> thumb center lands
        // there: desired_top = 0.25 - len/2.
        let offset = m.offset_at(0.25, None).unwrap();
        // Inverse check: thumb top after this offset == 0.25 - len/2.
        let m2 = metrics(offset, 100.0, 24.0);
        let (top2, len2) = m2.thumb().unwrap();
        assert!((top2 + len2 / 2.0 - 0.25).abs() < 0.02);
    }

    #[test]
    fn drag_preserves_grab_offset() {
        let m = metrics(10.0, 100.0, 24.0);
        let grab = 0.05;
        // Pointer at thumb top + grab -> offset stays put.
        let (top, _) = m.thumb().unwrap();
        let pos = top + grab;
        let offset = m.offset_at(pos, Some(grab)).unwrap();
        assert_eq!(offset, 10.0);
    }

    #[test]
    fn offset_clamps_to_reachable_range() {
        let m = metrics(0.0, 100.0, 24.0);
        assert_eq!(m.offset_at(-1.0, None).unwrap(), 100.0);
        assert_eq!(m.offset_at(2.0, None).unwrap(), 0.0);
        assert!(metrics(0.0, 0.0, 24.0).offset_at(0.5, None).is_none());
    }
}
