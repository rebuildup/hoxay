//! The rendering layer: rasterizes glyphs with swash and composes frames on the CPU.
//!
//! [`Renderer`] loads fonts and presents frames, drawn through [`Frame`]. Coordinates are logical
//! pixels, scaled by [`Renderer::scale`]. Colors are non-premultiplied sRGB, packed as
//! `0xAARRGGBB`. Apple platforms present through `IOSurface`, others through a software buffer.

#[path = "core/cache.rs"]
mod cache;
#[path = "core/color.rs"]
mod color;
#[doc(hidden)]
#[path = "core/doctest.rs"]
pub mod doctest;
#[path = "draw/mod.rs"]
mod draw;
#[path = "core/error.rs"]
mod error;
#[path = "core/geometry.rs"]
mod geometry;
#[path = "render/parallel.rs"]
mod parallel;
#[path = "present/mod.rs"]
mod present;
#[path = "render/region.rs"]
mod region;
#[path = "render/renderer.rs"]
mod renderer;
#[path = "text/mod.rs"]
mod text;
#[path = "render/wallpaper.rs"]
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
#[doc = include_str!("../README.upstream.md")]
struct Readme;
