//! Context card placement + density — port of `src/lib/contextCardLayout.ts`
//! (issue #390; CPUI leg for #1004).
//!
//! The card is 280px wide and prefers an inline card floating at the
//! canvas's top-right; when the canvas is too narrow it falls back to
//! a popover anchored to the header trigger. Density is resolved from
//! *measured* content heights per density, so it follows available
//! space in both directions.

pub const CONTEXT_CARD_GAP: f32 = 12.0;
pub const CONTEXT_CARD_WIDTH: f32 = 280.0;
/// Remaining canvas width the card must leave visible (~one usable
/// pane plus its borders).
pub const CONTEXT_CARD_MIN_REMAINING: f32 = 400.0;
/// Below this the card is not worth showing even as a popover.
pub const CONTEXT_CARD_MIN_HEIGHT: f32 = 160.0;

/// `ContextCardDensity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextCardDensity {
    Full,
    Compact,
    Essential,
}

/// `resolveContextCardDensity` — space returning restores `full`
/// (not a one-way downgrade).
pub fn resolve_density(height: f32, content_full: f32, content_compact: f32) -> ContextCardDensity {
    if content_full == 0.0 || content_full <= height {
        return ContextCardDensity::Full;
    }
    if content_compact == 0.0 || content_compact <= height {
        return ContextCardDensity::Compact;
    }
    ContextCardDensity::Essential
}

/// `resolveContextCardPlacement` — inline placement inside the canvas
/// container in container pixels, or `None` when the card must render
/// as a popover instead.
pub fn resolve_placement(
    container_width: f32,
    container_height: f32,
    right_inset: f32,
) -> Option<(f32, f32, f32, f32)> {
    if container_width - CONTEXT_CARD_WIDTH - CONTEXT_CARD_GAP * 2.0 < CONTEXT_CARD_MIN_REMAINING {
        return None;
    }
    let right = CONTEXT_CARD_GAP + right_inset;
    // The shifted card must still fit inside the container — otherwise
    // the popover fallback is the lesser evil.
    if container_width - right - CONTEXT_CARD_WIDTH < CONTEXT_CARD_GAP {
        return None;
    }
    let top = CONTEXT_CARD_GAP;
    let available = container_height - top - CONTEXT_CARD_GAP;
    if available < CONTEXT_CARD_MIN_HEIGHT {
        return None;
    }
    Some((right, top, CONTEXT_CARD_WIDTH, available))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_follows_space_both_ways() {
        assert_eq!(
            resolve_density(600.0, 500.0, 300.0),
            ContextCardDensity::Full
        );
        assert_eq!(
            resolve_density(400.0, 500.0, 300.0),
            ContextCardDensity::Compact
        );
        assert_eq!(
            resolve_density(200.0, 500.0, 300.0),
            ContextCardDensity::Essential
        );
        // Zero measured content means nothing to overflow → full.
        assert_eq!(
            resolve_density(10.0, 0.0, 0.0),
            ContextCardDensity::Full
        );
    }

    #[test]
    fn placement_prefers_inline_top_right() {
        // 1200×700 canvas: plenty of room.
        let (right, top, width, height) = resolve_placement(1200.0, 700.0, 0.0).unwrap();
        assert_eq!(right, CONTEXT_CARD_GAP);
        assert_eq!(top, CONTEXT_CARD_GAP);
        assert_eq!(width, CONTEXT_CARD_WIDTH);
        assert_eq!(height, 700.0 - 2.0 * CONTEXT_CARD_GAP);
    }

    #[test]
    fn narrow_or_short_canvas_falls_back_to_popover() {
        // width 1200 - 280 - 24 = 896 ≥ 400 ok; 700 width fails.
        assert!(resolve_placement(700.0, 700.0, 0.0).is_none());
        // Too short: 160 minimum height.
        assert!(resolve_placement(1200.0, 180.0, 0.0).is_none());
        assert!(resolve_placement(1200.0, 184.0, 0.0).is_some());
    }

    #[test]
    fn right_inset_shifts_but_must_still_fit() {
        let (right, _, _, _) = resolve_placement(1200.0, 700.0, 320.0).unwrap();
        assert_eq!(right, CONTEXT_CARD_GAP + 320.0);
        // Inset pushing the card past the fit guard falls back:
        // 800 - (12 + 500) - 280 = 8 < GAP.
        assert!(resolve_placement(800.0, 700.0, 500.0).is_none());
        // …but a moderate inset still fits (800 - 332 - 280 = 188).
        assert!(resolve_placement(800.0, 700.0, 320.0).is_some());
    }
}
