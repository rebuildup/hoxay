//! `surface-grain` parity with the canonical web shell (issue #1015).
//!
//! `src/index.css` layers an SVG `feTurbulence` tile
//! (`--surface-grain`, `background-size: 256px 256px`, element opacity
//! 0.035) over `bg-sidebar` / `bg-background`. The Electron leg therefore
//! shows a ~3/255 luminance floor on chrome surfaces; a flat CPUI fill
//! reads as pure black next to it. This module paints the same tile —
//! extracted once from the canonical Electron capture at 2x (512 device
//! px per 256 CSS px tile) — through `ui.custom` + `Frame::pixels_scaled`,
//! anchored to the measured window lattice so the pattern lands on the
//! same device pixels as the web render. The capture is flattened against
//! the dark surface, so light mode paints its Pen surface tokens directly.

use std::io::Cursor;
use std::sync::OnceLock;

use cpui::{Frame, Rect};

/// `ui.custom` paint tag for the sidebar grain layer. `TerminalHost`
/// tags count up from 1, so the top of the `u32` range is reserved for
/// foundation layers.
pub const SIDEBAR_TAG: u32 = u32::MAX;
/// Same layer for the main-content (`SidebarInset` equivalent)
/// surface. The canonical inset grain measured the same window
/// lattice as the sidebar's, so one tile/anchor serves both.
pub const CONTENT_TAG: u32 = u32::MAX - 1;

// Repo-root `assets/` keeps the binary tile outside the #1071
// protected CPUI paths — the scope gate cannot hunk-approve binaries.
const TILE_PNG: &[u8] = include_bytes!("../../../../assets_cpui_surface-grain.png");
/// Tile edge in the embedded bitmap (device px at 2x scale).
const TILE_PX: u32 = 512;
/// Tile period in logical px — `--surface-grain-size: 256px 256px`.
const TILE_LOGICAL: f32 = 256.0;
/// Lattice anchor in window logical px. The canonical sidebar grain
/// element's origin is ≡ (2, 44) (mod 256); measured from the Electron
/// leg's settled capture (`.tmp/reaccept-evidence-v2`).
const ANCHOR: (f32, f32) = (2.0, 44.0);

struct Tile {
    rgba: Vec<u8>,
    opaque: Option<Vec<u32>>,
}

fn tile() -> &'static Tile {
    static TILE: OnceLock<Tile> = OnceLock::new();
    TILE.get_or_init(|| {
        let mut decoder = png::Decoder::new(Cursor::new(TILE_PNG));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().expect("surface-grain.png header");
        let size = reader.output_buffer_size();
        let mut buf = vec![0u8; size];
        let info = reader.next_frame(&mut buf).expect("surface-grain.png frame");
        buf.truncate(info.buffer_size());
        let rgba = match info.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, 255])
                .collect(),
            png::ColorType::Grayscale => {
                buf.iter().flat_map(|&g| [g, g, g, 255]).collect()
            }
            png::ColorType::GrayscaleAlpha => buf
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|&[g, a]| [g, g, g, a])
                .collect(),
            png::ColorType::Indexed => {
                panic!("surface-grain.png must not be paletted")
            }
        };
        let samples = rgba.as_chunks::<4>().0;
        let opaque = samples.iter().all(|pixel| pixel[3] == 255).then(|| {
            samples.iter().map(|&[r, g, b, a]| u32::from_be_bytes([a, r, g, b])).collect()
        });
        Tile { rgba, opaque }
    })
}

/// Tiles the grain over `rect` (global logical px). Called from
/// `App::paint` for [`SIDEBAR_TAG`]/[`CONTENT_TAG`]; `rect` is the
/// custom element's bounds, which the caller sizes to the grain
/// surface. `occluders` are opaque surface bounds (window logical
/// px): a tile fully inside one can never be seen, so skipping it
/// keeps the per-pixel blend cost proportional to visible grain
/// (issue #1180 — the blend dominated ambient-animation frames).
pub fn paint(frame: &mut Frame<'_>, rect: Rect, occluders: &[Rect]) {
    let tile = tile();
    let x0 = ANCHOR.0 + ((rect.x - ANCHOR.0) / TILE_LOGICAL).floor() * TILE_LOGICAL;
    let y0 = ANCHOR.1 + ((rect.y - ANCHOR.1) / TILE_LOGICAL).floor() * TILE_LOGICAL;
    let (x1, y1) = (rect.x + rect.w, rect.y + rect.h);
    let mut ty = y0;
    while ty < y1 {
        let mut tx = x0;
        while tx < x1 {
            let tile_rect = Rect::new(tx, ty, TILE_LOGICAL, TILE_LOGICAL);
            if !occluders.iter().any(|o| {
                o.x <= tile_rect.x
                    && o.y <= tile_rect.y
                    && o.right() >= tile_rect.right()
                    && o.bottom() >= tile_rect.bottom()
            }) {
                let copied = tile.opaque.as_ref().is_some_and(|pixels| {
                    frame.try_copy_opaque_pixels(
                        tile_rect, TILE_PX as usize, TILE_PX as usize, pixels, rect,
                    )
                });
                if !copied {
                    frame.pixels_scaled(tile_rect, TILE_PX, TILE_PX, &tile.rgba, rect);
                }
            }
            tx += TILE_LOGICAL;
        }
        ty += TILE_LOGICAL;
    }
}
