//! The rendering layer: rasterizes glyphs with swash and composes frames on the CPU.
//!
//! [`Renderer`] loads fonts and presents frames, drawn through [`Frame`]. Coordinates are logical
//! pixels, scaled by [`Renderer::scale`]. Colors are non-premultiplied sRGB, packed as
//! `0xAARRGGBB`. Apple platforms present through `IOSurface`, others through a software buffer.

#[path = "part01/cache.rs"]
mod cache;
#[path = "part01/color.rs"]
mod color;
#[doc(hidden)]
#[path = "part01/doctest.rs"]
pub mod doctest;
#[path = "part01/draw/mod.rs"]
mod draw;
#[path = "part01/error.rs"]
mod error;
#[path = "part01/geometry.rs"]
mod geometry;
#[path = "part02/parallel.rs"]
mod parallel;
#[path = "part02/present/mod.rs"]
mod present;
#[path = "part02/region.rs"]
mod region;
#[path = "part02/renderer.rs"]
mod renderer;
#[path = "part02/text/mod.rs"]
mod text;
#[path = "part02/wallpaper.rs"]
mod wallpaper;

// `std::time::Instant::now` panics in a browser; `web-time` reads `performance.now()` there.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::Instant;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::Instant;

pub use color::Color;
pub use draw::canvas::{Covered, Stroke};
pub use draw::frame::{Capture, Frame};
pub use error::Error;
pub use geometry::Rect;
pub use renderer::{FontSystem, Renderer, Snapshot};
pub use text::font::{FontKind, FontSet, FontStack, FontWeights};
pub use text::font_list::{FontFamily, installed_fonts};
pub use text::font_path::{FontError, FontSpec};
pub use text::generic::GenericFamily;
pub use text::line::{Direction, TextCluster};
pub use text::outline::{OutlineFont, OutlineFonts, OutlineGlyph, OutlineMetrics};
pub use text::{Font, FontWeight, Metrics};
pub use wallpaper::{Wallpaper, WallpaperFit};

/// Compiles the code in the README as a doc test.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
