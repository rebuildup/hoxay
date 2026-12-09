//! Terminal surface for CPUI (issue #938, program #908).
//!
//! Consumes the runtime-independent `terminal-render` `PaintOp` scene —
//! the same op list the GPUI painter (`crates/terminal-view`) and the
//! TS Canvas2D path interpret — and draws it through `cpui::Frame`.
//! Framework-independent scene/input work stays in `terminal-*` crates;
//! this module is only the CPUI consumption half.

pub mod attach;
pub mod canvas;
pub mod images;
pub mod input;
pub mod metrics;
pub mod painter;
pub mod style;
pub mod surface;
