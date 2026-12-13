//! Render hints and partial redraw: finds changed areas by comparing node paint between frames.

use std::hash::{Hash, Hasher};

use cpui_render::{Color, Font, Rect, Renderer};

use super::Context;
use crate::element::{Cmd, Content};
use crate::id::FxHasher;
use crate::layout::NONE;

/// Maximum number of base rects.
const BASE_LIMIT: usize = 256;

#[derive(PartialEq)]
pub(super) struct PaintEntry {
    rect: Rect,
    appearance: u64,
    custom_content: Option<u64>,
}

impl Context {
    /// Declares areas needing no background fill: large opaque canvases and base rects.
    pub(super) fn declare_hints(&mut self, renderer: &mut Renderer) {
        let n = self.tree.nodes.len();
        self.base.clear();
        self.based.clear();
        self.chain.clear();
        let mut base_area = 0.0;
        let (w, h) = renderer.logical_size();
        let window = Rect::new(0.0, 0.0, w, h);
        // hoxay patch (#1015): a `ui.custom` paints arbitrary content in
        // tree order, so it can act as an underlay (the surface-grain
        // layer). A background hoisted into `base` is painted before
        // every node and would land *under* that custom regardless of
        // document order — later opaque fills must stay inline so they
        // still cover earlier underlays. Once a base-layer custom
        // exists, only nodes before it may hoist.
        let first_custom = self
            .elements
            .iter()
            .zip(self.layers.iter())
            .position(|(e, l)| *l == 0 && matches!(e, Content::Custom { .. }));
        for i in 0..n {
            let node = &self.tree.nodes[i];
            let style = &node.style;
            if style.backdrop_blur > 0.0 && self.opacities[i] > 0.0 {
                renderer.backdrop_blur_next_frame(
                    node.rect.intersect(self.clips[i]).intersect(window),
                    style.backdrop_blur,
                );
            }
            let plain = style.background.is_some_and(|c| c.a >= 1.0)
                && style.background_end.is_none()
                && style.backdrop_blur == 0.0
                && style.radius == 0.0
                && style.border.is_none()
                && style.outset() == 0.0
                && self.opacities[i] >= 1.0;
            let parent_ok = node.parent == NONE || self.chain[node.parent as usize];
            // Overlays draw last and cannot be a base.
            let ok = parent_ok && node.float.is_none() && (style.background.is_none() || plain);
            self.chain.push(ok);
            let take = ok && plain && i != 0 && first_custom.is_none_or(|c| i < c);
            self.based.push(take);
            if take && let Some(color) = style.background {
                // Only the visible part in scroll areas.
                let rect = node.rect.intersect(self.clips[i]).intersect(window);
                if rect.w > 0.0 && rect.h > 0.0 {
                    self.base.push((rect, color));
                    base_area += rect.w * rect.h;
                }
            }
        }
        // Too many base rects cost more than drawing them one by one.
        if self.base.len() > BASE_LIMIT {
            self.base.clear();
            self.based.iter_mut().for_each(|b| *b = false);
            base_area = 0.0;
        }

        let cover = (self.opaque.iter())
            .map(|&i| self.clips[i as usize].intersect(self.tree.nodes[i as usize].rect))
            .max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)));
        match cover {
            Some(rect) if rect.w * rect.h > base_area => {
                self.base.clear();
                self.based.iter_mut().for_each(|b| *b = false);
                renderer.cover_next_frame(rect);
            }
            _ => renderer.base_next_frame(&self.base),
        }
    }

    /// Declares old and new paint rects of changed nodes and returns the declared area. A theme or
    /// window size change redraws everything.
    pub(super) fn declare_damage(&mut self, renderer: &mut Renderer) -> f32 {
        self.paints.clear();
        for i in 0..self.tree.nodes.len() {
            let entry = self.paint_entry(i);
            self.paints.push(entry);
        }
        let (w, h) = renderer.logical_size();
        if self.painted_with != Some((self.theme, (w, h))) {
            return w * h;
        }
        let mut area = 0.0;
        let window = Rect::new(0.0, 0.0, w, h);
        let n = self.paints.len().max(self.painted.len());
        for i in 0..n {
            let (now, before) = (self.paints.get(i), self.painted.get(i));
            if now == before {
                continue;
            }
            // A band describes content changes to an existing custom surface.
            // Replacing, moving, clipping or restyling it needs its full footprint.
            let moved = before.filter(|b| now.is_none_or(|a| a.rect != b.rect));
            let same_surface = now
                .zip(before)
                .is_some_and(|(a, b)| a.rect == b.rect && a.appearance == b.appearance);
            let sub = same_surface.then(|| self.custom_damage(i)).flatten();
            if let Some(rects) = sub {
                let node = &self.tree.nodes[i];
                let clip = self.clips[i];
                for r in rects {
                    let abs = Rect::new(node.rect.x + r.x, node.rect.y + r.y, r.w, r.h)
                        .intersect(node.rect)
                        .intersect(clip)
                        .intersect(window);
                    if abs.w > 0.0 && abs.h > 0.0 {
                        renderer.damage_next_frame(abs);
                        area += abs.w * abs.h;
                    }
                }
                continue;
            }
            for entry in now.into_iter().chain(moved) {
                let rect = entry.rect;
                if rect.w > 0.0 && rect.h > 0.0 {
                    renderer.damage_next_frame(rect);
                    area += rect.w * rect.h;
                }
            }
        }
        if area == 0.0 {
            // Nothing changed: declare an empty area so only buffer rotation misses are redrawn.
            renderer.damage_next_frame(Rect::new(0.0, 0.0, 0.0, 0.0));
        }
        area
    }

    /// The element-local repaint sub-rects of node `i`, when it is a
    /// [`Content::Custom`] that declared any (hoxay patch).
    fn custom_damage(&self, i: usize) -> Option<&[Rect]> {
        match self.elements.get(i) {
            Some(Content::Custom { damage, .. }) if !damage.is_empty() => Some(damage),
            _ => None,
        }
    }

    /// Paint rect and content hash of a node.
    fn paint_entry(&self, i: usize) -> PaintEntry {
        let node = &self.tree.nodes[i];
        let clip = self.clips[i];
        // Shadows and focus rings draw outside; 2 more pixels cover text antialiasing.
        let out = node.style.outset() + 2.0;
        let mut r = node.rect;
        // Squeezed text still draws all lines: size by content.
        if let Content::Text { .. } = self.elements[i] {
            (r.w, r.h) = (r.w.max(node.content.0), r.h.max(node.content.1));
        }
        let ink = Rect::new(r.x - out, r.y - out, r.w + 2.0 * out, r.h + 2.0 * out).intersect(clip);
        let ink = if ink.w > 0.0 && ink.h > 0.0 {
            ink
        } else {
            Rect::new(0.0, 0.0, 0.0, 0.0)
        };
        let mut h = FxHasher(0);
        let mut custom_content = None;
        let style = &node.style;
        for v in [
            ink.x,
            ink.y,
            ink.w,
            ink.h,
            node.rect.x,
            node.rect.y,
            node.rect.w,
            node.rect.h,
            style.radius,
            style.backdrop_blur,
        ] {
            v.to_bits().hash(&mut h);
        }
        for e in [
            style.padding.left,
            style.padding.top,
            style.padding.right,
            style.padding.bottom,
        ] {
            e.to_bits().hash(&mut h);
        }
        hash_color(style.background, &mut h);
        hash_color(style.background_end, &mut h);
        for (width, color) in [style.border, style.ring].into_iter().flatten() {
            width.to_bits().hash(&mut h);
            hash_color(Some(color), &mut h);
        }
        if let Some(s) = style.shadow {
            (s.blur.to_bits(), s.offset.to_bits()).hash(&mut h);
            hash_color(Some(s.color), &mut h);
        }
        self.opacities[i].to_bits().hash(&mut h);
        self.based.get(i).hash(&mut h);
        let text = |r: &std::ops::Range<u32>| &self.strings[r.start as usize..r.end as usize];
        match &self.elements[i] {
            Content::Box => 0u8.hash(&mut h),
            Content::Text {
                text: t,
                font,
                color,
                lines,
                ellipsis,
                fade,
                align,
                selection,
                line_height,
                ..
            } => {
                1u8.hash(&mut h);
                selection.hash(&mut h);
                text(t).hash(&mut h);
                hash_font(*font, &mut h);
                (ellipsis, *align as u8).hash(&mut h);
                fade.map(|(start, end)| (start.to_bits(), end.to_bits()))
                    .hash(&mut h);
                line_height.map(f32::to_bits).hash(&mut h);
                for &(a, b) in &self.lines[lines.start as usize..lines.end as usize] {
                    (a - t.start, b - t.start).hash(&mut h);
                }
                hash_color(Some(*color), &mut h);
            }
            Content::Switch { on, hover, press } => {
                (6u8, on.to_bits(), hover.to_bits(), press.to_bits()).hash(&mut h);
            }
            Content::Input {
                text: t,
                preedit,
                preedit_cursor,
                caret,
                selection,
                lines,
                caret_at,
                scroll,
                advance,
                placeholder,
                focused,
                size,
            } => {
                2u8.hash(&mut h);
                (
                    text(t),
                    text(preedit),
                    preedit_cursor,
                    caret,
                    selection.clone(),
                )
                    .hash(&mut h);
                for &(a, b) in &self.input_lines[lines.start as usize..lines.end as usize] {
                    (a - t.start, b - t.start).hash(&mut h);
                }
                let floats = [caret_at.0, caret_at.1, scroll.0, scroll.1, *advance, *size];
                floats.map(f32::to_bits).hash(&mut h);
                (placeholder, focused).hash(&mut h);
            }
            Content::Check {
                checked,
                mixed,
                hover,
            } => {
                (3u8, checked.to_bits(), mixed.to_bits(), hover.to_bits()).hash(&mut h);
            }
            Content::Radio { on, hover } => (8u8, on.to_bits(), hover.to_bits()).hash(&mut h),
            Content::Drawing { cmds, .. } => {
                5u8.hash(&mut h);
                for cmd in &self.cmds[cmds.start as usize..cmds.end as usize] {
                    hash_cmd(cmd, &self.strings, &mut h);
                }
            }
            Content::Image(bitmap) => (7u8, bitmap.key(), bitmap.size()).hash(&mut h),
            Content::Custom { key, revision, .. } => {
                (4u8, key).hash(&mut h);
                self.layers[i].hash(&mut h);
                for v in [clip.x, clip.y, clip.w, clip.h] {
                    v.to_bits().hash(&mut h);
                }
                revision.is_some().hash(&mut h);
                custom_content = Some(revision.unwrap_or(self.frames));
            }
        }
        PaintEntry {
            rect: ink,
            appearance: h.finish(),
            custom_content,
        }
    }
}

fn hash_color(color: Option<Color>, h: &mut FxHasher) {
    match color {
        Some(c) => [c.r, c.g, c.b, c.a].map(f32::to_bits).hash(h),
        None => 0u8.hash(h),
    }
}

fn hash_cmd(cmd: &Cmd, strings: &str, h: &mut FxHasher) {
    let bits = |v: &[f32], h: &mut FxHasher| v.iter().for_each(|f| f.to_bits().hash(h));
    match *cmd {
        Cmd::Rect {
            rect,
            color,
            radius,
        } => {
            0u8.hash(h);
            bits(&[rect.x, rect.y, rect.w, rect.h, radius], h);
            hash_color(Some(color), h);
        }
        Cmd::Line {
            from,
            to,
            width,
            color,
        } => {
            1u8.hash(h);
            bits(&[from.0, from.1, to.0, to.1, width], h);
            hash_color(Some(color), h);
        }
        Cmd::Circle {
            center,
            radius,
            width,
            color,
        } => {
            2u8.hash(h);
            bits(&[center.0, center.1, radius, width], h);
            hash_color(Some(color), h);
        }
        Cmd::Arc {
            center,
            radius,
            angles,
            width,
            color,
        } => {
            6u8.hash(h);
            bits(&[center.0, center.1, radius, angles.0, angles.1, width], h);
            hash_color(Some(color), h);
        }
        Cmd::Text {
            at,
            text,
            font,
            color,
        } => {
            3u8.hash(h);
            bits(&[at.0, at.1], h);
            hash_font(font, h);
            strings[text.0 as usize..text.1 as usize].hash(h);
            hash_color(Some(color), h);
        }
        Cmd::Icon { name, rect, color } => {
            4u8.hash(h);
            name.hash(h);
            bits(&[rect.x, rect.y, rect.w, rect.h], h);
            hash_color(Some(color), h);
        }
        Cmd::IconStrokes {
            data,
            width,
            rect,
            color,
        } => {
            5u8.hash(h);
            // Segment tables are 'static — identity by pointer+len is
            // stable and avoids hashing hundreds of floats per frame.
            (data.as_ptr() as usize).hash(h);
            data.len().hash(h);
            width.to_bits().hash(h);
            bits(&[rect.x, rect.y, rect.w, rect.h], h);
            hash_color(Some(color), h);
        }
    }
}

fn hash_font(font: Font, h: &mut impl Hasher) {
    (font.kind, font.size.to_bits(), font.weight, font.italic).hash(h);
}
