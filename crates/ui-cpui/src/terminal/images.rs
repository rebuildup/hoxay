//! Kitty image decode for `DrawImage` ops (issue #938, slice 4).
//!
//! Ports the decode half of `terminal-view`'s `GpuiImageResolver`:
//! raw engine pixels in a byte-budgeted [`ByteLruCache`], cropped +
//! alpha-baked copies in a second one. Differences from the GPUI leg:
//!
//! - cpui's `Frame::pixels_scaled` takes *non-premultiplied* RGBA and
//!   blends the alpha channel itself, so op alpha bakes into the alpha
//!   byte only (the GPUI resolver premultiplies RGB because
//!   `paint_image` has no per-draw alpha).
//! - `ImageRef::Background` resolves against a host-supplied pixel
//!   buffer ([`KittyImageSource::set_background`]) — the same split as
//!   the GPUI leg, where the app decodes the image and the resolver
//!   only crops/alpha-bakes it.
//!
//! `repeat` (tiled `background-image`) is painted by the painter's
//! tile loop in [`super::painter`], same CSS `background-repeat`
//! semantics as the GPUI leg.

use std::cell::RefCell;
use std::rc::Rc;

use terminal_core::GhosttyPixels;
use terminal_render::{memory_host::ByteLruCache, ImageRef, Rect};

use super::metrics::CpuiTextMetrics;
use super::painter::ImageSource;
use terminal_render::GhosttyScene;

/// Fetches full decoded Kitty pixels — the engine on a cache miss.
/// The default implementation reads `image_pixels` off the shared
/// scene's session; tests inject a fake.
pub type PixelFetch = Rc<RefCell<dyn FnMut(u32, u64) -> Option<GhosttyPixels>>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RenderKey {
    id: u32,
    generation: u64,
    sx: u32,
    sy: u32,
    sw: u32,
    sh: u32,
    alpha_q: u8,
}

fn alpha_bucket(alpha: f64) -> u8 {
    (alpha.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// `src` (image pixels) → `(sx, sy, sw, sh)` clamped to the image —
/// port of the GPUI painter's `src_rect`.
fn src_rect(src: Option<&Rect>, width: u32, height: u32) -> (u32, u32, u32, u32) {
    match src {
        Some(r) => {
            let sx = (r.x.max(0.0) as u32).min(width.saturating_sub(1));
            let sy = (r.y.max(0.0) as u32).min(height.saturating_sub(1));
            let sw = (r.w.max(0.0) as u32).min(width - sx);
            let sh = (r.h.max(0.0) as u32).min(height - sy);
            (sx, sy, sw, sh)
        }
        None => (0, 0, width, height),
    }
}

/// Resolves `DrawImage` ops to RGBA pixels for the CPUI painter.
pub struct KittyImageSource {
    fetch: PixelFetch,
    kitty: ByteLruCache<(u32, u64), GhosttyPixels>,
    rendered: ByteLruCache<RenderKey, (u32, u32, Vec<u8>)>,
    /// Host-decoded `background-image` pixels (w, h, straight RGBA) —
    /// set before the scene spec so the next frame can serve
    /// `ImageRef::Background`, same ordering as the GPUI leg. `Rc` so
    /// `rgba` can clone the handle instead of borrowing `self`.
    background: Option<Rc<(u32, u32, Vec<u8>)>>,
}

impl KittyImageSource {
    /// Fetch pixels through the surface's shared scene session.
    pub fn for_scene(scene: Rc<RefCell<GhosttyScene<CpuiTextMetrics>>>) -> Self {
        let fetch: PixelFetch = Rc::new(RefCell::new(move |id, _generation| {
            let mut scene = scene.borrow_mut();
            scene.session().image_pixels(id).ok().flatten()
        }));
        Self::with_fetch(fetch)
    }

    /// Custom pixel source — tests, and the mirror path if it ever
    /// needs one.
    pub fn with_fetch(fetch: PixelFetch) -> Self {
        Self {
            fetch,
            kitty: ByteLruCache::image_cache(),
            rendered: ByteLruCache::image_cache(),
            background: None,
        }
    }

    /// Install decoded `background-image` pixels; `None` clears.
    pub fn set_background(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        self.background = Some(Rc::new((width, height, rgba)));
        self.rendered.clear();
    }

    pub fn clear_background(&mut self) {
        self.background = None;
        self.rendered.clear();
    }

    /// Shed both caches under memory pressure.
    pub fn shed(&mut self) {
        self.kitty.clear();
        self.rendered.clear();
    }

    fn kitty_pixels(&mut self, id: u32, generation: u64) -> Option<GhosttyPixels> {
        if let Some(px) = self.kitty.get(&(id, generation)) {
            return Some(px.clone());
        }
        let px = (self.fetch.borrow_mut())(id, generation)?;
        let cost = u64::from(px.width) * u64::from(px.height) * 4;
        self.kitty.put((id, generation), px.clone(), cost);
        Some(px)
    }

    fn render(
        &mut self,
        key: RenderKey,
        full_width: u32,
        full_height: u32,
        rgba: &[u8],
    ) -> Option<(u32, u32, Vec<u8>)> {
        if let Some(img) = self.rendered.get(&key) {
            return Some(img.clone());
        }
        let (sx, sy, sw, sh) = (key.sx, key.sy, key.sw, key.sh);
        if sw == 0 || sh == 0 || full_width == 0 || full_height == 0 {
            return None;
        }
        // Crop src out of the full buffer, baking op alpha into the
        // alpha byte (non-premultiplied — cpui blends it).
        let mut out = vec![0u8; (sw * sh * 4) as usize];
        let a = f32::from(key.alpha_q) / 255.0;
        for y in 0..sh {
            for x in 0..sw {
                let src = (((sy + y).min(full_height - 1)) * full_width
                    + (sx + x).min(full_width - 1)) as usize
                    * 4;
                let dst = ((y * sw + x) * 4) as usize;
                if src + 3 >= rgba.len() {
                    return None;
                }
                out[dst..dst + 3].copy_from_slice(&rgba[src..src + 3]);
                out[dst + 3] = (rgba[src + 3] as f32 * a).round().clamp(0.0, 255.0) as u8;
            }
        }
        let img = (sw, sh, out);
        let cost = u64::from(sw) * u64::from(sh) * 4;
        self.rendered.put(key, img.clone(), cost);
        Some(img)
    }
}

impl ImageSource for KittyImageSource {
    /// `src` is in *image pixels*; `alpha` the op's opacity.
    fn rgba(
        &mut self,
        image: &ImageRef,
        src: Option<&Rect>,
        alpha: f64,
    ) -> Option<(u32, u32, Vec<u8>)> {
        match image {
            ImageRef::Kitty { id, generation } => {
                let pixels = self.kitty_pixels(*id, *generation)?;
                let (w, h) = (pixels.width, pixels.height);
                let (sx, sy, sw, sh) = src_rect(src, w, h);
                let key = RenderKey {
                    id: *id,
                    generation: *generation,
                    sx,
                    sy,
                    sw,
                    sh,
                    alpha_q: alpha_bucket(alpha),
                };
                self.render(key, w, h, &pixels.rgba)
            }
            ImageRef::Background => {
                let bg = self.background.clone()?;
                let (w, h, rgba) = (bg.0, bg.1, &bg.2);
                let (sx, sy, sw, sh) = src_rect(src, w, h);
                let key = RenderKey {
                    id: u32::MAX, // background has no engine id
                    generation: 0,
                    sx,
                    sy,
                    sw,
                    sh,
                    alpha_q: alpha_bucket(alpha),
                };
                self.render(key, w, h, rgba)
            }
        }
    }

    fn set_background(&mut self, width: u32, height: u32, rgba: Vec<u8>) {
        KittyImageSource::set_background(self, width, height, rgba);
    }

    fn clear_background(&mut self) {
        KittyImageSource::clear_background(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_fetch(pixels: GhosttyPixels) -> PixelFetch {
        Rc::new(RefCell::new(move |id, _gen| {
            if id == 7 {
                Some(pixels.clone())
            } else {
                None
            }
        }))
    }

    fn pixels(w: u32, h: u32) -> GhosttyPixels {
        // opaque red everywhere
        GhosttyPixels {
            width: w,
            height: h,
            rgba: [255, 0, 0, 255].repeat((w * h) as usize),
        }
    }

    #[test]
    fn kitty_crop_and_alpha() {
        let mut src = KittyImageSource::with_fetch(fake_fetch(pixels(4, 4)));
        let image = ImageRef::Kitty {
            id: 7,
            generation: 1,
        };
        // Full image at half opacity.
        let (w, h, rgba) = src.rgba(&image, None, 0.5).expect("full image");
        assert_eq!((w, h), (4, 4));
        assert_eq!(rgba.len(), 4 * 4 * 4);
        assert_eq!(rgba[3], 128); // alpha baked
                                  // 2x2 crop at (1,1).
        let crop = Rect {
            x: 1.0,
            y: 1.0,
            w: 2.0,
            h: 2.0,
        };
        let (w, h, rgba) = src.rgba(&image, Some(&crop), 1.0).expect("crop");
        assert_eq!((w, h), (2, 2));
        assert_eq!(rgba[3], 255);
        // Unknown id → None.
        let missing = ImageRef::Kitty {
            id: 9,
            generation: 1,
        };
        assert!(src.rgba(&missing, None, 1.0).is_none());
        // Background is unset → None.
        assert!(src.rgba(&ImageRef::Background, None, 1.0).is_none());
        // Host-installed background pixels resolve like kitty ones.
        src.set_background(2, 2, [0, 0, 255, 255].repeat(4));
        let (w, h, rgba) = src
            .rgba(&ImageRef::Background, None, 1.0)
            .expect("background");
        assert_eq!((w, h), (2, 2));
        assert_eq!(&rgba[..4], &[0, 0, 255, 255]);
        src.clear_background();
        assert!(src.rgba(&ImageRef::Background, None, 1.0).is_none());
    }
}
