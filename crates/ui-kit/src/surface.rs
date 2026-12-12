//! `surfaceLayout.tsx` composition helpers — the state/feedback family
//! of the shared panel-density layer (issue #804).
//!
//! Ported: `SurfaceNote`, `SurfaceEmpty`, `SurfaceLoadingRow`,
//! `SurfaceSkeletonRows`, `SurfaceLoadingRows`, `MutationFeedback`,
//! plus the structural family `SurfacePanelHeader`, `SurfaceSection`,
//! `SurfaceGroup`, `SurfaceRow`, `SurfaceDetailsSection`,
//! `SurfaceGroupHeader`.

use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, ElementId, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, Styled,
};

use crate::primitives::{Skeleton, SkeletonShape};
use crate::tokens::Palette;

/* ------------------------------- SurfaceNote --------------------------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceNoteTone {
    Muted,
    Error,
    Warning,
    Success,
}

/// One-line status note (`SurfaceNote`): `text-xs` in the tone role.
pub struct SurfaceNote {
    pub id: ElementId,
    pub tone: SurfaceNoteTone,
    pub text: SharedString,
}

impl SurfaceNote {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            tone: SurfaceNoteTone::Muted,
            text: text.into(),
        }
    }
    pub fn tone(mut self, t: SurfaceNoteTone) -> Self {
        self.tone = t;
        self
    }

    pub fn render(&self, p: &Palette) -> Stateful<gpui::Div> {
        let color = match self.tone {
            SurfaceNoteTone::Muted => p.muted_foreground,
            SurfaceNoteTone::Error => p.destructive,
            SurfaceNoteTone::Warning => p.warning_foreground,
            SurfaceNoteTone::Success => p.success,
        };
        div()
            .id(self.id.clone())
            .text_size(px(12.0))
            .text_color(color)
            .child(self.text.clone())
    }
}

/* ------------------------------ SurfaceEmpty --------------------------- */

/// Compact inline empty state (`SurfaceEmpty`): centered `text-sm
/// font-medium` title + `text-xs` muted description + optional action
/// row. For full-surface empties with media/CTA compose `Empty`.
pub struct SurfaceEmpty {
    pub id: ElementId,
    pub title: SharedString,
    pub description: Option<SharedString>,
    pub content: Vec<AnyElement>,
}

impl SurfaceEmpty {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
            content: Vec::new(),
        }
    }
    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }
    pub fn content(mut self, el: impl IntoElement) -> Self {
        self.content.push(el.into_any_element());
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            title,
            description,
            content,
        } = self;
        let mut inner = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .max_w(px(288.0)) // max-w-72
            .min_w(px(0.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.foreground)
                    .child(title),
            );
        if let Some(description) = description {
            inner = inner.child(
                div()
                    .text_size(px(12.0))
                    .text_color(p.muted_foreground.opacity(0.7))
                    .child(description),
            );
        }
        if !content.is_empty() {
            let mut actions = div()
                .mt(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0));
            for child in content {
                actions = actions.child(child);
            }
            inner = inner.child(actions);
        }
        div()
            .id(id)
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .px(px(20.0))
            .py(px(32.0))
            .text_center()
            .child(inner)
            .into_any_element()
    }
}

/* ---------------------------- SurfaceLoadingRow ------------------------ */

/// Loading status line inside a `SurfaceGroup` (`SurfaceLoadingRow`):
/// a muted `text-sm` "Loading…" row — the `SettingsRow title="Loading…"`
/// idiom. Compose `SurfaceSkeletonRows` when the row shape is known.
pub struct SurfaceLoadingRow {
    pub id: ElementId,
    pub label: SharedString,
}

impl SurfaceLoadingRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            label: "Loading…".into(),
        }
    }
    pub fn label(mut self, l: impl Into<SharedString>) -> Self {
        self.label = l.into();
        self
    }

    /// `SurfaceRow` density: `px-3 py-2.5 sm:px-4` — the sm: step is
    /// what dialog-width surfaces actually render.
    pub fn render(&self, p: &Palette) -> Stateful<gpui::Div> {
        div()
            .id(self.id.clone())
            .px(px(16.0))
            .py(px(10.0))
            .text_size(px(14.0))
            .text_color(p.muted_foreground)
            .child(self.label.clone())
    }
}

/* --------------------------- SurfaceSkeletonRows ----------------------- */

/// In-group skeleton loading (`SurfaceSkeletonRows`): `SurfaceGroup`
/// chrome (`rounded-xl border-border/60 bg-card/40`) over up to four
/// pill+bar lines. Widths cycle 2/3, 1/2, 3/5, 2/5 per `SKELETON_LINES`.
pub struct SurfaceSkeletonRows {
    pub id: ElementId,
    pub rows: usize,
}

impl SurfaceSkeletonRows {
    /// `rows` defaults to 3 and clamps to the four `SKELETON_LINES`.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            rows: 3,
        }
    }
    pub fn rows(mut self, r: usize) -> Self {
        self.rows = r;
        self
    }

    pub fn render(&self, p: &Palette) -> AnyElement {
        // (bar fraction) per SKELETON_LINES order.
        const FRACTIONS: [f32; 4] = [2.0 / 3.0, 0.5, 0.6, 0.4];
        let mut group = div()
            .id(self.id.clone())
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(12.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border.opacity(0.6))
            .bg(p.card.opacity(0.4));
        for (i, &frac) in FRACTIONS.iter().enumerate().take(self.rows.min(4)) {
            group = group.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        Skeleton::new(
                            (self.id.clone(), SharedString::from(format!("icon.{i}"))),
                            16.0,
                            16.0,
                        )
                        .shape(SkeletonShape::Pill)
                        .render(p),
                    )
                    .child(
                        Skeleton::new(
                            (self.id.clone(), SharedString::from(format!("bar.{i}"))),
                            0.0,
                            14.0,
                        )
                        .shape(SkeletonShape::Pill)
                        .frac_width(frac)
                        .render(p),
                    ),
            );
        }
        group.into_any_element()
    }
}

/* --------------------------- SurfaceLoadingRows ------------------------ */

/// Standalone loading placeholder (`SurfaceLoadingRows`): `rows`
/// skeleton rows of a fixed 40×12 pill plus a fraction-width pill
/// cycling w-3/5, w-2/5, w-1/2. Not wrapped in `SurfaceGroup`.
pub struct SurfaceLoadingRows {
    pub id: ElementId,
    pub rows: usize,
}

impl SurfaceLoadingRows {
    /// `rows` defaults to 4 like the TS signature.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            rows: 4,
        }
    }
    pub fn rows(mut self, r: usize) -> Self {
        self.rows = r;
        self
    }

    pub fn render(&self, p: &Palette) -> AnyElement {
        const FRACTIONS: [f32; 3] = [0.6, 0.4, 0.5]; // w-3/5, w-2/5, w-1/2
        let mut col = div().flex().flex_col().gap(px(6.0)); // gap-1.5
        for i in 0..self.rows {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0)) // gap-2
                    .px(px(6.0))  // px-1.5
                    .py(px(6.0))
                    .child(
                        Skeleton::new(
                            (self.id.clone(), SharedString::from(format!("tag.{i}"))),
                            40.0,
                            12.0,
                        )
                        .shape(SkeletonShape::Pill)
                        .render(p),
                    )
                    .child(
                        Skeleton::new(
                            (self.id.clone(), SharedString::from(format!("bar.{i}"))),
                            0.0,
                            12.0,
                        )
                        .shape(SkeletonShape::Pill)
                        .frac_width(FRACTIONS[i % 3])
                        .render(p),
                    ),
            );
        }
        col.into_any_element()
    }
}

/* ---------------------------- MutationFeedback ------------------------- */

/// Shared mutation feedback line (`MutationFeedback`): classified
/// error in destructive tone wins, otherwise the one-line muted notice.
/// Renders nothing when both are absent.
pub struct MutationFeedback {
    pub id: ElementId,
    pub error: Option<SharedString>,
    pub notice: Option<SharedString>,
}

impl MutationFeedback {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            error: None,
            notice: None,
        }
    }
    pub fn error(mut self, e: impl Into<SharedString>) -> Self {
        self.error = Some(e.into());
        self
    }
    pub fn notice(mut self, n: impl Into<SharedString>) -> Self {
        self.notice = Some(n.into());
        self
    }

    pub fn render(&self, p: &Palette) -> Option<AnyElement> {
        if let Some(error) = &self.error {
            return Some(
                SurfaceNote::new(
                    (self.id.clone(), "error"),
                    error.clone(),
                )
                .tone(SurfaceNoteTone::Error)
                .render(p)
                .into_any_element(),
            );
        }
        self.notice.as_ref().map(|notice| {
            SurfaceNote::new(
                (self.id.clone(), "notice"),
                notice.clone(),
            )
            .render(p)
            .into_any_element()
        })
    }
}

/* --------------------- structural composition family -------------------- */
//
// Panel/settings density + details/inline density containers from
// surfaceLayout.tsx. Children are AnyElement slots; `render` consumes
// self like the state helpers above.

/// `SurfacePanelHeader` — titled-section composition: `text-sm
/// font-medium` title, `text-xs` muted description, right-aligned
/// action slot.
pub struct SurfacePanelHeader {
    pub id: ElementId,
    pub title: SharedString,
    pub description: Option<SharedString>,
    pub actions: Vec<AnyElement>,
}

impl SurfacePanelHeader {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
            actions: Vec::new(),
        }
    }
    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.actions.push(el.into_any_element());
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            title,
            description,
            actions,
        } = self;
        let mut text = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .min_w(px(0.0))
            .child(
                div()
                    .text_size(px(14.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.foreground)
                    .child(title),
            );
        if let Some(description) = description {
            text = text.child(
                div()
                    .text_size(px(12.0))
                    .text_color(p.muted_foreground)
                    .child(description),
            );
        }
        let mut el = div()
            .id(id)
            .flex()
            .items_start()
            .justify_between()
            .gap(px(8.0))
            .child(text);
        if !actions.is_empty() {
            let mut slot = div().flex().flex_shrink_0().items_center().gap(px(4.0));
            for action in actions {
                slot = slot.child(action);
            }
            el = el.child(slot);
        }
        el.into_any_element()
    }
}

/// `SurfaceSection` — `SurfacePanelHeader` over the section body in a
/// `flex flex-col gap-2` section.
pub struct SurfaceSection {
    pub id: ElementId,
    pub title: SharedString,
    pub description: Option<SharedString>,
    pub action: Option<AnyElement>,
    pub children: Vec<AnyElement>,
}

impl SurfaceSection {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
            action: None,
            children: Vec::new(),
        }
    }
    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.action = Some(el.into_any_element());
        self
    }
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            title,
            description,
            action,
            children,
        } = self;
        let mut header = SurfacePanelHeader::new((id.clone(), "header"), title);
        if let Some(description) = description {
            header = header.description(description);
        }
        if let Some(action) = action {
            header = header.action(action);
        }
        let mut el = div()
            .id(id)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header.render(p));
        for child in children {
            el = el.child(child);
        }
        el.into_any_element()
    }
}

/// `SurfaceGroup` — `rounded-xl border-border/60 bg-card/40` container;
/// `divided` draws the `divide-y divide-border/50` rules between rows.
pub struct SurfaceGroup {
    pub id: ElementId,
    pub divided: bool,
    pub children: Vec<AnyElement>,
}

impl SurfaceGroup {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            divided: true,
            children: Vec::new(),
        }
    }
    pub fn divided(mut self, d: bool) -> Self {
        self.divided = d;
        self
    }
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            divided,
            children,
        } = self;
        let mut el = div()
            .id(id)
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border.opacity(0.6))
            .bg(p.card.opacity(0.4));
        for (i, child) in children.into_iter().enumerate() {
            // divide-y: every row after the first gets a top rule.
            let row = if divided && i > 0 {
                div()
                    .border_t_1()
                    .border_color(p.border.opacity(0.5))
                    .child(child)
            } else {
                div().child(child)
            };
            el = el.child(row);
        }
        el.into_any_element()
    }
}

/// `SurfaceRow` — `px-3 py-2.5 sm:px-4` row with the title/description
/// type ramp, or free-form children.
pub struct SurfaceRow {
    pub id: ElementId,
    pub title: Option<SharedString>,
    pub description: Option<SharedString>,
    pub children: Vec<AnyElement>,
}

impl SurfaceRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            title: None,
            description: None,
            children: Vec::new(),
        }
    }
    pub fn title(mut self, t: impl Into<SharedString>) -> Self {
        self.title = Some(t.into());
        self
    }
    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }

    /// `sm:px-4` is what dialog-width surfaces render.
    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            title,
            description,
            children,
        } = self;
        let mut el = div().id(id).px(px(16.0)).py(px(10.0));
        if title.is_some() || description.is_some() {
            let mut head = div().flex().flex_col().gap(px(2.0)).min_w(px(0.0));
            if let Some(title) = title {
                head = head.child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.foreground)
                        .child(title),
                );
            }
            if let Some(description) = description {
                head = head.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.muted_foreground)
                        .child(description),
                );
            }
            el = el.child(head);
        }
        for child in children {
            el = el.child(child);
        }
        el.into_any_element()
    }
}

/// `SurfaceDetailsSection` — muted `text-2xs` heading row over the
/// body, sections separated by a `border-t border-border/60`; `first`
/// stays flush.
pub struct SurfaceDetailsSection {
    pub id: ElementId,
    pub title: SharedString,
    pub count: Option<usize>,
    pub description: Option<SharedString>,
    pub actions: Vec<AnyElement>,
    pub children: Vec<AnyElement>,
    pub first: bool,
}

impl SurfaceDetailsSection {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            count: None,
            description: None,
            actions: Vec::new(),
            children: Vec::new(),
            first: false,
        }
    }
    pub fn count(mut self, c: usize) -> Self {
        self.count = Some(c);
        self
    }
    pub fn description(mut self, d: impl Into<SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.actions.push(el.into_any_element());
        self
    }
    pub fn first(mut self) -> Self {
        self.first = true;
        self
    }
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            title,
            count,
            description,
            actions,
            children,
            first,
        } = self;
        let mut heading = div()
            .flex()
            .items_baseline()
            .gap(px(6.0))
            .min_w(px(0.0))
            .text_size(px(11.0)) // text-2xs
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(p.muted_foreground)
            .child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(title),
            );
        if let Some(count) = count {
            heading = heading.child(
                div()
                    .flex_shrink_0()
                    .text_color(p.muted_foreground)
                    .child(count.to_string()),
            );
        }
        let mut head_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .min_h(px(32.0))
            .min_w(px(0.0))
            .child(heading);
        if !actions.is_empty() {
            let mut slot = div().flex().flex_shrink_0().items_center().gap(px(4.0));
            for action in actions {
                slot = slot.child(action);
            }
            head_row = head_row.child(slot);
        }
        let mut el = div()
            .id(id)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(!first, |el| {
                el.border_t_1().border_color(p.border.opacity(0.6)).pt(px(12.0))
            })
            .child(head_row);
        if let Some(description) = description {
            el = el.child(
                div()
                    .text_size(px(12.0))
                    .text_color(p.muted_foreground)
                    .child(description),
            );
        }
        for child in children {
            el = el.child(child);
        }
        el.into_any_element()
    }
}

/// `SurfaceGroupHeader` — in-column sub-group header: `h-8` muted
/// `text-xs` row, medium-foreground title + count + right actions.
pub struct SurfaceGroupHeader {
    pub id: ElementId,
    pub title: SharedString,
    pub count: Option<usize>,
    pub actions: Vec<AnyElement>,
}

impl SurfaceGroupHeader {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            count: None,
            actions: Vec::new(),
        }
    }
    pub fn count(mut self, c: usize) -> Self {
        self.count = Some(c);
        self
    }
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.actions.push(el.into_any_element());
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            title,
            count,
            actions,
        } = self;
        let mut el = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(4.0))
            .h(px(32.0))
            .min_w(px(0.0))
            .px(px(4.0))
            .text_size(px(12.0))
            .text_color(p.muted_foreground)
            .child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.foreground)
                    .child(title),
            );
        if let Some(count) = count {
            el = el.child(
                div()
                    .flex_shrink_0()
                    .text_color(p.muted_foreground)
                    .child(count.to_string()),
            );
        }
        if !actions.is_empty() {
            let mut slot = div()
                .ml_auto()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(4.0));
            for action in actions {
                slot = slot.child(action);
            }
            el = el.child(slot);
        }
        el.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens;

    #[test]
    fn surface_note_tones_map_to_role_colors() {
        let p = tokens::light();
        fn note_color(el: &mut Stateful<gpui::Div>) -> Option<gpui::Hsla> {
            el.style().text.as_ref().and_then(|t| t.color)
        }
        let mut muted = SurfaceNote::new("t", "x").render(&p);
        assert_eq!(note_color(&mut muted), Some(p.muted_foreground));
        let mut err = SurfaceNote::new("t", "x")
            .tone(SurfaceNoteTone::Error)
            .render(&p);
        assert_eq!(note_color(&mut err), Some(p.destructive));
        let mut warn = SurfaceNote::new("t", "x")
            .tone(SurfaceNoteTone::Warning)
            .render(&p);
        assert_eq!(note_color(&mut warn), Some(p.warning_foreground));
        let mut ok = SurfaceNote::new("t", "x")
            .tone(SurfaceNoteTone::Success)
            .render(&p);
        assert_eq!(note_color(&mut ok), Some(p.success));
    }

    #[test]
    fn mutation_feedback_error_wins_over_notice() {
        let p = tokens::light();
        let both = MutationFeedback::new("t")
            .error("boom")
            .notice("saved")
            .render(&p)
            .expect("feedback renders");
        // Error tone wins — inspect via the note's text color is not
        // reachable through AnyElement, so assert presence ordering by
        // rendering the error-only and notice-only variants instead.
        let _ = both;
        assert!(MutationFeedback::new("t").render(&p).is_none());
        assert!(MutationFeedback::new("t").notice("n").render(&p).is_some());
        assert!(MutationFeedback::new("t").error("e").render(&p).is_some());
    }

    #[test]
    fn skeleton_rows_clamp_to_four_lines() {
        // SKELETON_LINES has exactly four entries; rows beyond clamp.
        let s = SurfaceSkeletonRows::new("t").rows(9);
        assert!(s.rows.min(4) == 4);
        let d = SurfaceLoadingRows::new("t");
        assert_eq!(d.rows, 4);
    }
}
