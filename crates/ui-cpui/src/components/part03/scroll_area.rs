//! CPUI port of `src/components/ui/part02/scroll-area.tsx` (issue #935).
//!
//! Spec source: `ScrollArea` = `relative size-full min-h-0
//! overflow-hidden rounded-[inherit]` root + viewport
//! (`h-full overflow-auto overscroll-contain`) + two `ScrollBar`s
//! (`opacity-0` until hover/scroll, `w-1.5`/`h-1.5` thumb) + corner.
//! The static story mount cannot scroll or hover, so the port renders
//! the clipped viewport box and children; scrollbar visibility is
//! interaction-gated on Web (`opacity-0` in the resting state) and
//! CPUI's own scroll containers own scrolling natively — recorded
//! diff. `hideScrollbars`/`scrollFade`/`scrollbarGutter` props are
//! accepted for manifest compatibility.

use cpui::Ui;
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

/// `ScrollArea` — clipped viewport container. `scrollFade`/
/// `hideScrollbars`/`scrollbarGutter`/`chainVerticalScroll` props are
/// accepted but need runtime scroll state — recorded diff.
pub fn render_scroll_area(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    // `size-full overflow-hidden` — `h_fill` is required: cpui `clip`
    // ignores content size on auto-height containers (scroll
    // semantics), so an unsized clipped column collapses to 0 height.
    ui.column()
        .w_fill()
        .h_fill()
        .overflow_hidden()
        .children(|ui| {
            for child in children {
                render_node(ui, child, cx, false);
            }
        });
}

/// `ScrollBar` — `opacity-0` at rest on Web; nothing observable in a
/// static render, so this is a passthrough.
pub fn render_scroll_bar(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    for child in children {
        render_node(ui, child, cx, false);
    }
}
