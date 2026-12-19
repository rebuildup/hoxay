//! `TerminalCanvas` — the CPUI-side owner of a [`GhosttyScene`]
//! (issue #938, slice 2). Bundles the scene with the CPUI
//! [`CpuiTextMetrics`] it was built with and the paint path, so a host
//! only ever sees one handle: session I/O through
//! [`TerminalCanvas::session_mut`], dirty-check through
//! [`TerminalCanvas::collect`], and one [`TerminalCanvas::paint_frame`]
//! per `ui.custom` paint.
//!
//! Input/attach wiring is a later slice; this owns the scene lifecycle
//! and frame production only.

use cpui::{FontKind, FontSet, Frame};
use terminal_core::{GhosttySession, SessionOptions};
use terminal_render::{GhosttyScene, GhosttySceneOptions, SceneFrame};

use super::metrics::CpuiTextMetrics;
use super::painter::{self, ImageSource, PaintStats};

/// One terminal surface: the DOM-free scene plus its CPUI metrics.
pub struct TerminalCanvas {
    scene: GhosttyScene<CpuiTextMetrics>,
    /// The `FontKind` the terminal font stack registered as — passed to
    /// the painter so `fill_text` specs resolve identically to the
    /// metrics that produced them.
    font_kind: FontKind,
    images: Option<Box<dyn ImageSource>>,
}

impl TerminalCanvas {
    /// Open a [`GhosttySession`] and its scene in one step — mirrors
    /// `TerminalSurface::new` on the GPUI side.
    pub fn open(
        session: SessionOptions,
        options: GhosttySceneOptions,
        font_set: &FontSet,
        font_kind: FontKind,
    ) -> Result<Self, String> {
        let session = GhosttySession::new(session)?;
        Self::new(session, options, font_set, font_kind)
    }

    /// Wrap an existing session. `font_set` must be the set the app
    /// hands to `Options::fonts`; `font_kind` the `FontKind` the
    /// terminal font stack registered as (or `FontKind::Mono`).
    pub fn new(
        session: GhosttySession,
        options: GhosttySceneOptions,
        font_set: &FontSet,
        font_kind: FontKind,
    ) -> Result<Self, String> {
        let metrics = CpuiTextMetrics::new(font_set, font_kind).map_err(|e| e.to_string())?;
        Ok(Self {
            scene: GhosttyScene::new(session, options, metrics),
            font_kind,
            images: None,
        })
    }

    pub fn scene(&self) -> &GhosttyScene<CpuiTextMetrics> {
        &self.scene
    }

    pub fn scene_mut(&mut self) -> &mut GhosttyScene<CpuiTextMetrics> {
        &mut self.scene
    }

    /// The engine session — the attach/input slices write here.
    pub fn session_mut(&mut self) -> &mut GhosttySession {
        self.scene.session()
    }

    /// Plug in the kitty/background decode source for `DrawImage` ops;
    /// without one they are skipped and counted in [`PaintStats`].
    pub fn set_image_source(&mut self, source: Box<dyn ImageSource>) {
        self.images = Some(source);
    }

    /// Pull the engine's changed rows into the scene cache.
    pub fn collect(&mut self) -> Result<bool, String> {
        self.scene.collect()
    }

    /// This frame's ordered op list.
    pub fn render(&mut self) -> Result<SceneFrame, String> {
        self.scene.render()
    }

    /// `render_full()` then paint `text`+`overlay` ops onto `frame`
    /// with the scene origin at `base` — the whole paint half of one
    /// frame. cpui's framebuffer clears each frame, so the scene must
    /// be complete every paint (the delta `render()` is for retained
    /// canvases — GPUI/TS).
    pub fn paint_frame(
        &mut self,
        frame: &mut Frame<'_>,
        base: (f32, f32),
        cell_h: f64,
    ) -> Result<PaintStats, String> {
        let scene = self.scene.render_full()?;
        Ok(painter::paint_frame(
            frame,
            &scene,
            base,
            cell_h,
            self.font_kind,
            self.images.as_deref_mut(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{App, Context, CustomOptions, FontSet, Offscreen, Sizing, Ui};
    use terminal_render::{GhosttySceneOptions, SceneMetrics};

    fn scene_options() -> GhosttySceneOptions {
        GhosttySceneOptions {
            font_family: "Menlo".into(),
            font_size: 12.0,
            foreground: "#cdd6f4".into(),
            background: "#1e1e2e".into(),
            cursor: "#f5e0dc".into(),
            cursor_text: None,
            selection: None,
            search: None,
        }
    }

    /// App that owns a canvas and paints it through `ui.custom` — the
    /// shape a real host takes.
    struct CanvasApp {
        canvas: TerminalCanvas,
        cell_h: f64,
    }

    impl App for CanvasApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.custom(0, Sizing::FILL, Sizing::FILL, CustomOptions::new());
        }

        fn paint(&mut self, _tag: u32, frame: &mut Frame<'_>, _rect: cpui::Rect) {
            self.canvas
                .paint_frame(frame, (0.0, 0.0), self.cell_h)
                .expect("paint frame");
        }
    }

    #[test]
    fn session_to_painted_pixels() {
        let font_set = FontSet::default();
        let mut canvas = TerminalCanvas::open(
            SessionOptions {
                cols: 20,
                rows: 4,
                cell_w: Some(7.2),
                cell_h: Some(14.4),
                ..SessionOptions::default()
            },
            scene_options(),
            &font_set,
            FontKind::Mono,
        )
        .expect("open terminal");
        canvas.scene_mut().set_metrics(SceneMetrics {
            cols: 20,
            rows: 4,
            cell_w: 7.2,
            cell_h: 14.4,
            dpr: 1.0,
        });
        canvas.session_mut().write(b"hello\r\n").expect("write");
        assert!(canvas.collect().expect("collect"));
        // render() drains the pending rows — inspect once, then force a
        // full repaint so paint_frame has ops to draw.
        let frame = canvas.render().expect("render");
        assert!(!frame.text.is_empty(), "scene produced no ops");
        canvas.scene_mut().invalidate();
        assert!(canvas.collect().expect("recollect"));

        let mut app = CanvasApp {
            canvas,
            cell_h: 14.4,
        };
        let mut ctx = Context::new(crate::story_app::cpui_theme(true));
        let mut off = Offscreen::new(160.0, 80.0, 1.0).expect("offscreen");
        ctx.frame(&mut off, &mut app);
        let snap = off.snapshot();
        // The scene background must have painted (not the theme's).
        let bg = snap.pixels[(40 * snap.width + 100) as usize];
        // #1e1e2e → B=0x2e dominant.
        assert!(bg & 0xff > ((bg >> 16) & 0xff), "bg pixel was {bg:#x}");
    }
}
