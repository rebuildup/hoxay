//! Scroll areas and scrollbars, shared by `Ui::scroll`, virtual lists, tables and popups.

use super::{Kind, Ui};
use crate::context::ScrollState;
use crate::element::Content;
use crate::id::Id;
use crate::layout::Pin;
use crate::style::Style;

/// Logical pixels, as are the two below.
const BAR: f32 = 6.0;
const BAR_INSET: f32 = 2.0;
const BAR_MIN: f32 = 24.0;

/// Stable identity for a scroll area whose offset or overflow the app
/// reads or drives (hoxay #1015 patch — tab-strip overflow chevrons,
/// scroll-into-view). Create it in the same parent scope as the
/// [`Ui::scroll_tracked`] call: the id slot is consumed up front so
/// the area's own `Kind::Scroll` sequence stays consistent, and the
/// tracked area uses this id directly instead of allocating another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollHandle(pub(crate) Id);

/// Last frame's scroll metrics along a tracked area's scroll axis.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollMetrics {
    /// Scrolled distance in logical pixels.
    pub offset: f32,
    /// Visible length in logical pixels.
    pub viewport: f32,
    /// Content length in logical pixels.
    pub extent: f32,
    /// Content overflows the viewport (`extent > viewport`).
    pub overflow: bool,
    /// The scroll axis is horizontal (`ui.scroll().flex_row()`).
    pub horizontal: bool,
}

/// The thumb's offset and length and the track length; `None` if the content fits.
fn thumb_of(state: &ScrollState) -> Option<(f32, f32, f32)> {
    let (view, extent) = (state.viewport, state.extent);
    let side = if state.horizontal {
        state.frame.w
    } else {
        state.frame.h
    };
    let track = side - 2.0 * BAR_INSET;
    if extent <= view || view <= 0.0 || track <= 0.0 {
        return None;
    }
    let len = (track * view / extent).max(BAR_MIN).min(track);
    let top = (track - len) * (state.offset / (extent - view)).clamp(0.0, 1.0);
    Some((top, len, track))
}

impl<'a> Ui<'a> {
    /// A handle naming the next [`Ui::scroll_tracked`] area in this
    /// parent scope (hoxay #1015 patch).
    pub fn scroll_handle(&mut self) -> ScrollHandle {
        ScrollHandle(self.next_id(Kind::Scroll))
    }

    /// Last frame's metrics for the area bound to `handle`, or `None`
    /// before the area has laid out once. Reads are one frame behind,
    /// like every other retained-state probe.
    pub fn scroll_metrics(&self, handle: ScrollHandle) -> Option<ScrollMetrics> {
        let s = self.ctx.scroll.get(&handle.0)?;
        Some(ScrollMetrics {
            offset: s.offset,
            viewport: s.viewport,
            extent: s.extent,
            overflow: s.extent > s.viewport,
            horizontal: s.horizontal,
        })
    }

    /// Requests `offset` for the area bound to `handle`. The request is
    /// consumed when the area next opens, so it lands on the following
    /// build pass — call it in response to a click or a selection
    /// change; do not expect same-frame movement.
    pub fn set_scroll_offset(&mut self, handle: ScrollHandle, offset: f32) {
        self.ctx.scroll_pending.insert(handle.0, offset);
    }

    pub(crate) fn scroll_area<R>(&mut self, style: Style, f: impl FnOnce(&mut Ui<'a>) -> R) -> R {
        let id = self.next_id(Kind::Scroll);
        self.scroll_area_as(id, style, f)
    }

    /// [`Ui::scroll_area`] with an explicit id — the tracked variant
    /// binds the caller's [`ScrollHandle`] id instead of allocating.
    pub(crate) fn scroll_area_as<R>(
        &mut self,
        id: Id,
        style: Style,
        f: impl FnOnce(&mut Ui<'a>) -> R,
    ) -> R {
        let state = self.scroll_state(id);
        let node = self.open(
            Style {
                clip: true,
                ..style
            },
            Content::Box,
        );
        self.ctx.tree.nodes[node as usize].scroll = state.offset;
        self.ctx.scrollers.push((id, node));
        let result = self.nested(id, f);
        self.scrollbar(id, state);
        self.ctx.tree.close();
        result
    }

    /// Last frame's state of scroll area `id`, first applying a scrollbar drag.
    pub(super) fn scroll_state(&mut self, id: Id) -> ScrollState {
        let thumb = id.with("thumb");
        let ctx = &mut *self.ctx;
        // A `set_scroll_offset` request lands here, as the area opens —
        // `node.scroll` below carries it into this frame's layout.
        let pending = ctx.scroll_pending.remove(&id);
        let Some(state) = ctx.scroll.get_mut(&id) else {
            let mut fresh = ScrollState::default();
            if let Some(offset) = pending {
                fresh.offset = offset;
            }
            return fresh;
        };
        if let Some(offset) = pending {
            state.offset = offset;
        }
        let (Some((start, len, track)), Some((x, y))) = (thumb_of(state), ctx.input.pointer) else {
            return *state;
        };
        let at = if state.horizontal {
            x - state.frame.x - BAR_INSET
        } else {
            y - state.frame.y - BAR_INSET
        };
        if ctx.input.pressed && ctx.hot == Some(thumb) {
            state.grab = at - start;
        } else if ctx.active == Some(thumb) && track > len {
            let t = ((at - state.grab) / (track - len)).clamp(0.0, 1.0);
            state.offset = t * (state.extent - state.viewport);
        }
        *state
    }

    /// Places the scrollbar of the open area `id`, shown on overflow while hovered, dragged or
    /// swiped.
    pub(super) fn scrollbar(&mut self, id: Id, state: ScrollState) {
        let Some((start, len, _)) = thumb_of(&state) else {
            return;
        };
        let thumb = id.with("thumb");
        // Read directly rather than through `respond`: like `scroll_state`, a disabled scope
        // still scrolls.
        let ctx = &mut *self.ctx;
        let (hovered, pressed) = (ctx.hot == Some(thumb), ctx.active == Some(thumb));
        let shown = ctx.hot_scroll.contains(&Some(id)) || pressed || ctx.scrolling() == Some(id);
        let alpha = ctx.animate(thumb, 0, if shown { 1.0 } else { 0.0 });
        if alpha <= 0.0 {
            return;
        }
        let strength = if hovered || pressed { 0.5 } else { 0.3 };
        let color = self.ctx.theme.foreground.alpha(strength * alpha);
        let style = Style::default().bg(color).rounded(BAR / 2.0);
        let (size, pin) = if state.horizontal {
            let pin = Pin::Bottom {
                left: BAR_INSET + start,
                bottom: BAR_INSET,
            };
            ((len, BAR), pin)
        } else {
            let pin = Pin::Right {
                right: BAR_INSET,
                top: BAR_INSET + start,
            };
            ((BAR, len), pin)
        };
        let node = self.ctx.tree.pinned(style, size, pin);
        self.ctx.elements.push(Content::Box);
        self.ctx.widgets.push((thumb, node));
        self.ctx.grabbers.push(thumb);
    }
}
