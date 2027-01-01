//! `TerminalSurface` — the CPUI mount of `terminal-surface`'s
//! `SurfaceCore` around a shared [`GhosttyScene`] (issue #938, slice 3).
//!
//! This is the CPUI counterpart of `terminal-view`'s `TerminalSurface`:
//! same core, same effect vocabulary, same host-action queue — minus
//! the GPUI painter caches (`FrameCache`, `GpuiImageResolver`). The
//! last `RenderFrame` output is kept as a [`SceneFrame`] and painted
//! through [`painter::paint_frame`]; kitty/background `DrawImage` ops
//! resolve through the pluggable [`ImageSource`] at paint time.
//!
//! Documented gaps versus the GPUI leg (tracked on #938):
//!
//! - selection fx plays through a ported [`FxPlayer`], but cpui has no
//!   per-frame clock hookup yet — hosts pass `now_ms` to
//!   [`TerminalSurface::tick_frame`] once per painted frame.
//! - pointer/wheel input flows through [`TerminalSurface::feed_pointer`]
//!   (cpui's aggregate `Input`, see `terminal::input` for the fidelity
//!   gaps); the attach binding (`terminal::attach`) drains the queued
//!   host requests — acting on IME/focus/capture is view-side work that
//!   lands with the application slice (#940).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use cpui::{FontKind, FontSet, Frame};
use terminal_core::{GhosttySession, ScreenPoint, ScreenRange, SessionOptions};
use terminal_render::{
    GhosttyScene, GhosttySceneOptions, SceneBackgroundImage, SceneFrame, SceneMetrics,
    ScrollbackOverlay, SelectionFx,
};
use terminal_surface::scrollback_mode::CopyKey;
use terminal_surface::{
    CoreResult, HostScrollInfo, LinkRegion, MeasureInput, MetricsJson, PointerInput, RangeJson,
    RectJson, ScrollbackSnapshotJson, SessionProvider, SurfaceColors, SurfaceCore, SurfaceEffect,
    SurfaceMetrics, SurfaceRect, WheelInput,
};

use super::input;
use super::metrics::CpuiTextMetrics;
use super::painter::{self, ImageSource, PaintStats};

/// Default 16-slot ANSI ramp — `FALLBACK_ANSI` from `src/lib/prefs/theme.ts`,
/// same as the GPUI surface's default.
const DEFAULT_ANSI: [&str; 16] = [
    "#2e3436", "#cc0000", "#4e9a06", "#c4a000", "#3465a4", "#75507b", "#06989a", "#d3d7cf",
    "#555753", "#ef2929", "#8ae234", "#fce94f", "#729fcf", "#ad7fa8", "#34e2e2", "#eeeeec",
];

/// Construction parameters — mirrors `terminal-view`'s `SurfaceConfig`
/// minus the data-plane identity (the C3/C4 plane is not ported yet).
#[derive(Debug, Clone)]
pub struct SurfaceConfig {
    pub colors: SurfaceColors,
    pub font_family: String,
    pub font_size: f64,
    /// cell-height multiplier; `None`/`0` falls back to the font probe
    pub line_height: Option<f64>,
    pub read_only: bool,
    /// the pane reports mouse events (DEC 1000/1002/1003 modes)
    pub has_on_mouse: bool,
    /// the pane reports wheel events (DEC 1007 mode)
    pub has_on_wheel: bool,
    /// host OS is macOS — selects the Ghostty `super` chord table
    /// (issue #1255); cpui is native-only so `cfg!` is exact here
    pub is_mac: bool,
}

impl Default for SurfaceConfig {
    fn default() -> Self {
        Self {
            colors: SurfaceColors {
                foreground: "#eeeeee".into(),
                background: "#101010".into(),
                cursor: "#ffcc00".into(),
                cursor_text: None,
                ansi: DEFAULT_ANSI.iter().map(|c| c.to_string()).collect(),
            },
            font_family: terminal_surface::default_font_family().into(),
            font_size: 13.0,
            line_height: None,
            read_only: false,
            has_on_mouse: false,
            has_on_wheel: false,
            is_mac: cfg!(target_os = "macos"),
        }
    }
}

impl From<&SurfaceConfig> for terminal_surface::SurfaceParams {
    fn from(config: &SurfaceConfig) -> Self {
        Self {
            colors: config.colors.clone(),
            font_family: config.font_family.clone(),
            font_size: config.font_size,
            line_height: config.line_height,
            read_only: config.read_only,
            has_on_mouse: config.has_on_mouse,
            has_on_wheel: config.has_on_wheel,
            is_mac: config.is_mac,
            keybinds_leg: "ui-cpui",
            keybinds: keybinds::effective().clone(),
        }
    }
}

// ---- host vocabulary (ports of terminal-view's HostAction/HostRequest) ----

/// What the host must do for effects the scene cannot own — input
/// bytes to the attach stream, mouse/wheel reports, scroll/resize/
/// selection/focus/IME requests. Data only; the cpui view dispatches.
#[derive(Debug, Clone, PartialEq)]
pub enum HostAction {
    /// encoded bytes for the pane attach stream (TS `onInput`)
    Input { bytes: Vec<u8> },
    Paste { text: String },
    /// structured AttachMouse report (TS `onMouse`)
    MouseReport {
        action: &'static str,
        button: Option<&'static str>,
        column: f64,
        row: f64,
        modifiers: u8,
    },
    /// structured AttachScroll report (TS `onWheel`)
    Wheel {
        direction: &'static str,
        lines: u32,
        column: Option<f64>,
        row: Option<f64>,
        modifiers: u8,
    },
    /// the drag edge wants the authoritative viewport scrolled
    ScrollRequest { direction: &'static str, lines: u32 },
    /// keyboard scroll chord: move the authoritative viewport to
    /// `rows` rows above the bottom (issue #1255) — the host sends
    /// `pane.scroll`, the same RPC observe-mode wheel targets use
    ScrollViewportRequest { rows: i64 },
    /// `onSelectionChange`
    SelectionChange { text: Option<String> },
    /// `onSelectionCommit`
    SelectionCommit { text: String },
    /// `paste_from_selection` chord / middle-click `primary-paste`
    /// (issue #1275): the host resolves its app-global selection
    /// clipboard — the slot is host-owned, the surface only requests
    SelectionPaste,
    /// `onScroll` — rows above the bottom
    Scroll { rows: i64 },
    /// `onResize` — the cell grid changed
    Resize { cols: u32, rows: u32 },
    /// `onDead` — engine trapped or failed (first failure wins)
    Dead { message: String },
    /// a frame was requested — the view schedules a repaint
    ScheduleFrame,
    /// arm the cursor-blink timer
    BlinkArm { delay_ms: u32 },
    /// disarm the cursor-blink timer
    BlinkDisarm,
    /// primary press landed on a resolved pane link (issue #751)
    LinkPress { col: i64, row: i64 },
    /// link press released on the same cell (issue #751)
    LinkActivate { col: i64, row: i64 },
    /// scrollback copy-mode yank (issue #1265) — canonical selection
    /// text for the OS clipboard; bypasses `copy_on_select` like the
    /// TS `yankSelection` path
    CopyText { text: String },
    /// `search_selection` chord (issue #1414): the resolved selection
    /// text — the host opens its find bar seeded with it (Ghostty's
    /// `start_search{needle}` apprt action)
    SearchSelection { text: String },
    /// `end_search` chord (issue #1414): the host closes its find bar
    /// (Ghostty's `end_search` apprt action)
    EndSearch,
}

/// Effects the view must act on directly (focus, pointer capture, IME
/// positioning, default-prevention).
#[derive(Debug, Clone, PartialEq)]
pub enum HostRequest {
    /// position the IME anchor over a cell rect
    ImeAnchor { rect: Option<RectJson> },
    /// show/update the composition overlay text
    ImeView {
        text: String,
        left: f64,
        top: f64,
        font: String,
        color: String,
    },
    /// hide the composition overlay and reset the anchor
    ImeViewHide,
    /// move keyboard focus to the surface
    Focus,
    /// capture the pointer for this gesture
    PointerCapture,
    /// the key was consumed — stop propagation where cpui allows
    PreventDefault,
}

// ---- selection fx (port of terminal-view's FxPlayer/FxRequest) ----

#[derive(Debug, Clone, Copy, PartialEq)]
enum FxKind {
    Enter,
    Commit,
    Copy,
    Clear,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct FxRequest {
    kind: FxKind,
    range: Option<ScreenRange>,
}

const FX_ENTER_MS: f64 = 180.0;
const FX_CLEAR_MS: f64 = 220.0;
const FX_COMMIT_MS: f64 = 260.0;
const FX_COPY_MS: f64 = 420.0;

/// Capture-harness readiness hook (#1015): when
/// `HOXAY_CPUI_READY_FILE` is set, the first terminal text paint
/// creates the file so `scripts/capture/cpui.sh` can wait for real
/// pixels instead of racing a fixed settle sleep. Diagnostics only —
/// never affects rendering, and a no-op when the env var is unset.
fn note_terminal_painted() {
    static READY_FILE: OnceLock<Option<String>> = OnceLock::new();
    static WROTE: AtomicBool = AtomicBool::new(false);
    let Some(path) = READY_FILE
        .get_or_init(|| std::env::var("HOXAY_CPUI_READY_FILE").ok())
        .as_deref()
    else {
        return;
    };
    if WROTE.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::fs::write(path, b"painted\n");
}

fn fx_duration_ms(kind: FxKind) -> f64 {
    match kind {
        FxKind::Enter => FX_ENTER_MS,
        FxKind::Clear => FX_CLEAR_MS,
        FxKind::Commit => FX_COMMIT_MS,
        FxKind::Copy => FX_COPY_MS,
        FxKind::Cancel => 0.0,
    }
}

/// Drives one transient selection fx — port of `terminal-view`'s
/// `FxPlayer`: progress = elapsed/duration evaluated once per painted
/// frame; `now_ms` is a monotonic ms clock the host supplies.
#[derive(Debug, Default)]
struct FxPlayer {
    active: Option<(FxRequest, f64)>,
}

impl FxPlayer {
    fn begin(&mut self, request: FxRequest, now_ms: f64) {
        self.active = match request.kind {
            FxKind::Cancel => None,
            _ => Some((request, now_ms)),
        };
    }

    fn stop(&mut self) {
        self.active = None;
    }

    fn selection_fx(&mut self, now_ms: f64) -> Option<SelectionFx> {
        let (request, started) = self.active?;
        let duration = fx_duration_ms(request.kind);
        if duration <= 0.0 {
            self.active = None;
            return None;
        }
        let progress = ((now_ms - started) / duration).clamp(0.0, 1.0);
        if progress >= 1.0 {
            self.active = None;
            return None;
        }
        Some(match request.kind {
            FxKind::Enter => SelectionFx::Enter { progress },
            FxKind::Commit => SelectionFx::Commit { progress },
            FxKind::Copy => SelectionFx::Copy { progress },
            FxKind::Clear => SelectionFx::Clear {
                progress,
                range: request.range.unwrap_or(ScreenRange {
                    start: ScreenPoint { x: 0, y: 0 },
                    end: ScreenPoint { x: 0, y: 0 },
                }),
            },
            FxKind::Cancel => unreachable!(),
        })
    }
}

// ---- the surface ------------------------------------------------------

/// Session provider vending `&mut GhosttySession` out of the shared
/// scene — the `SceneProvider` port (issue #620 pattern): input
/// decisions and paint share one engine.
struct SceneSession {
    scene: Rc<RefCell<GhosttyScene<CpuiTextMetrics>>>,
}

impl SessionProvider for SceneSession {
    fn with_session<T>(&mut self, f: impl FnOnce(&mut GhosttySession) -> T) -> T {
        f(self.scene.borrow_mut().session())
    }
}

fn range_json_to_screen(r: &RangeJson) -> ScreenRange {
    ScreenRange {
        start: ScreenPoint {
            x: r.start.x,
            y: r.start.y,
        },
        end: ScreenPoint {
            x: r.end.x,
            y: r.end.y,
        },
    }
}

fn ranges_json_to_screen(rs: &[RangeJson]) -> Vec<ScreenRange> {
    rs.iter().map(range_json_to_screen).collect()
}

fn hex_decode(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
        .collect()
}

/// Clean rows tolerated inside a damage band before it splits — keeps
/// scattered single-row edits from fragmenting into many repaint
/// passes (each pass re-walks the whole element tree, issue #1236).
const DAMAGE_MERGE_GAP_ROWS: u16 = 8;
/// Cap on emitted band rects; beyond it the bands collapse to their
/// bounding span — bounded, and still far smaller than the grid in
/// the scattered-edit case this exists for.
const DAMAGE_MAX_RECTS: usize = 4;

/// Merge sorted dirty rows into band rects in surface-local pixels —
/// the [`TerminalSurface::damage_rects`] implementation.
pub(crate) fn damage_rects_for(dirty: &[u16], m: SurfaceMetrics) -> Vec<cpui::Rect> {
    if dirty.is_empty() {
        return Vec::new();
    }
    let last_row = m.rows.saturating_sub(1) as u16;
    let mut runs: Vec<(u16, u16)> = Vec::new();
    for &y in dirty {
        let y = y.min(last_row);
        match runs.last_mut() {
            Some(last) if y <= last.1 + 1 + DAMAGE_MERGE_GAP_ROWS => {
                last.1 = last.1.max(y);
            }
            _ => runs.push((y, y)),
        }
    }
    if runs.len() > DAMAGE_MAX_RECTS {
        runs = vec![(runs[0].0, runs[runs.len() - 1].1)];
    }
    let w = (m.cols as f64 * m.cell_w) as f32;
    runs.into_iter()
        .map(|(s, e)| {
            cpui::Rect::new(
                0.0,
                (s as f64 * m.cell_h) as f32,
                w,
                ((e - s + 1) as f64 * m.cell_h) as f32,
            )
        })
        .collect()
}

/// The mounted terminal surface for CPUI: `SurfaceCore` state machine +
/// shared scene + host queues. Every method mirrors a `SurfaceCore`
/// op; `Err` only on engine/scene failure.
pub struct TerminalSurface {
    scene: Rc<RefCell<GhosttyScene<CpuiTextMetrics>>>,
    core: SurfaceCore<SceneSession>,
    /// last `RenderFrame` output — what `paint_frame` draws
    frame: SceneFrame,
    /// Rows whose painted pixels changed in the last render — feeds
    /// `damage_rects` for `CustomOptions::damage_rects` (issue #1236).
    dirty_rows: Vec<u16>,
    /// Bumped on every `RenderFrame` — lets the host merge dirty rows
    /// exactly once per render (issue #1236).
    render_seq: u64,
    pending_actions: Vec<HostAction>,
    pending_requests: Vec<HostRequest>,
    fx_player: FxPlayer,
    now_ms: f64,
    /// last seen `Input::pointer`, for move synthesis — cpui reports
    /// position only, not move events
    last_pointer: Option<(f32, f32)>,
    /// last pointer position ever seen, in window coordinates — the
    /// fallback point for press/release edges that arrive while the
    /// cursor is outside the window (`input.pointer == None`). DOM
    /// pointer capture delivers the release to the gesture owner at
    /// its last known position; dropping it wedges the drag (issue
    /// #1181).
    last_pos: Option<(f64, f64)>,
    /// pointer was over the surface last fed frame — the leave edge
    /// fires once on `None`, not every frame.
    pointer_over: bool,
    images: Option<Box<dyn ImageSource>>,
    font_kind: FontKind,
    /// Font size the surface mounted with — Ghostty's `0` chord resets
    /// to it (issue #1251).
    initial_font_size: f64,
    /// Cumulative `FillText` ops handed to the painter — live-evidence
    /// runs (#938) distinguish "scene emitted text" from "pixels
    /// landed" across repaints.
    text_ops_painted: u64,
    /// The live screen's input-wait prompt (the screen's own words),
    /// or `None` — drives the host's advisory badge (issue #1248,
    /// the `awaitingPrompt` parity port of #651/#686).
    awaiting_prompt: Option<String>,
}

impl TerminalSurface {
    /// Build session + scene + core. `font_set` must be the app's
    /// `Options::fonts` set; `font_kind` the terminal stack's
    /// `FontKind` (or `FontKind::Mono`).
    pub fn new(
        session: SessionOptions,
        config: SurfaceConfig,
        font_set: &FontSet,
        font_kind: FontKind,
    ) -> Result<Self, String> {
        let metrics = CpuiTextMetrics::new(font_set, font_kind).map_err(|e| e.to_string())?;
        let engine = GhosttySession::new(session)?;
        let scene_options = GhosttySceneOptions {
            font_family: config.font_family.clone(),
            font_size: config.font_size,
            foreground: config.colors.foreground.clone(),
            background: config.colors.background.clone(),
            cursor: config.colors.cursor.clone(),
            cursor_text: config.colors.cursor_text.clone(),
            selection: None,
            search: None,
        };
        let scene = Rc::new(RefCell::new(GhosttyScene::new(
            engine,
            scene_options,
            metrics,
        )));
        let provider = SceneSession {
            scene: Rc::clone(&scene),
        };
        let core = SurfaceCore::new(provider, terminal_surface::SurfaceParams::from(&config));
        let mut surface = Self {
            scene,
            core,
            frame: SceneFrame::default(),
            dirty_rows: Vec::new(),
            render_seq: 0,
            pending_actions: Vec::new(),
            pending_requests: Vec::new(),
            fx_player: FxPlayer::default(),
            now_ms: 0.0,
            last_pointer: None,
            last_pos: None,
            pointer_over: false,
            images: None,
            font_kind,
            initial_font_size: config.font_size,
            text_ops_painted: 0,
            awaiting_prompt: None,
        };
        // Every surface resolves `DrawImage` ops — the GPUI leg's
        // `GpuiImageResolver` is likewise constructed unconditionally.
        // Without a source the painter counts and skips every image op,
        // which silently dropped both kitty-protocol images and the
        // host-decoded `background-image` pixels (issue #1419).
        surface.attach_kitty_images();
        Ok(surface)
    }

    /// Plug in the kitty/background decode source for `DrawImage` ops.
    pub fn set_image_source(&mut self, source: Box<dyn ImageSource>) {
        self.images = Some(source);
    }

    /// Resolve `DrawImage` ops through the engine's kitty image store,
    /// fetched via this surface's own session.
    pub fn attach_kitty_images(&mut self) {
        self.images = Some(Box::new(super::images::KittyImageSource::for_scene(
            Rc::clone(&self.scene),
        )));
    }

    /// The font stack `FillText`/IME-overlay specs resolve against —
    /// the host needs it to draw the composition overlay (#1034).
    pub fn font_kind(&self) -> FontKind {
        self.font_kind
    }

    /// The shared scene — read access for tests/diagnostics.
    /// `Rc<RefCell>`: cpui apps are single-threaded and
    /// `CpuiTextMetrics`' `FontSystem` is `!Send`/`!Sync` anyway.
    pub fn scene(&self) -> &Rc<RefCell<GhosttyScene<CpuiTextMetrics>>> {
        &self.scene
    }

    /// Engine session access for host-side needs the core doesn't
    /// expose (kitty `image_pixels` fetch, diagnostics).
    pub fn with_session<T>(&mut self, f: impl FnOnce(&mut GhosttySession) -> T) -> T {
        self.core.with_engine(f)
    }

    // ---- effect pipeline -------------------------------------------------

    /// Apply a `CoreResult`: scene mutations inline, host-bound effects
    /// queued for [`Self::take_host_output`], fx requests into the
    /// player. Port of `terminal-view`'s `apply_core_result` +
    /// `apply_effects` minus the GPUI `FrameCache`/`GpuiImageResolver`
    /// (the cpui painter renders `self.frame` directly).
    fn apply(&mut self, result: CoreResult) -> Result<(), String> {
        for effect in &result.effects {
            match effect {
                // a full repaint or a metrics/font/theme change
                // invalidates the fx's anchors (issue #441)
                SurfaceEffect::RenderInvalidate
                | SurfaceEffect::RenderSetMetrics { .. }
                | SurfaceEffect::RenderSetFont { .. }
                | SurfaceEffect::RenderSetColors { .. } => self.fx_player.stop(),
                _ => {}
            }
        }
        let mut fx = Vec::new();
        {
            let scene_rc = Rc::clone(&self.scene);
            let mut scene = scene_rc.borrow_mut();
            for effect in &result.effects {
                self.apply_effect(&mut scene, effect, &mut fx)?;
            }
        }
        // Repaint requests are idempotent — collapse consecutive
        // `ScheduleFrame`s (issue #688 parity).
        let mut last_was_schedule = false;
        self.pending_actions.retain(|a| {
            let is_schedule = matches!(a, HostAction::ScheduleFrame);
            let keep = !(is_schedule && last_was_schedule);
            last_was_schedule = is_schedule;
            keep
        });
        for request in fx {
            match request.kind {
                FxKind::Cancel => self.fx_player.stop(),
                _ => self.fx_player.begin(request, self.now_ms),
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn apply_effect(
        &mut self,
        scene: &mut GhosttyScene<CpuiTextMetrics>,
        effect: &SurfaceEffect,
        fx: &mut Vec<FxRequest>,
    ) -> Result<(), String> {
        match effect {
            SurfaceEffect::Input { hex } => {
                if let Some(bytes) = hex_decode(hex) {
                    self.pending_actions.push(HostAction::Input { bytes });
                }
            }
            SurfaceEffect::MouseReport {
                action,
                button,
                column,
                row,
                modifiers,
            } => self.pending_actions.push(HostAction::MouseReport {
                action,
                button: *button,
                column: *column,
                row: *row,
                modifiers: *modifiers,
            }),
            SurfaceEffect::Wheel {
                direction,
                lines,
                column,
                row,
                modifiers,
            } => self.pending_actions.push(HostAction::Wheel {
                direction,
                lines: *lines,
                column: *column,
                row: *row,
                modifiers: *modifiers,
            }),
            SurfaceEffect::LinkPress { col, row } => {
                self.pending_actions.push(HostAction::LinkPress {
                    col: *col,
                    row: *row,
                })
            }
            SurfaceEffect::LinkActivate { col, row } => {
                self.pending_actions.push(HostAction::LinkActivate {
                    col: *col,
                    row: *row,
                })
            }
            SurfaceEffect::ScrollRequest { direction, lines } => {
                self.pending_actions.push(HostAction::ScrollRequest {
                    direction,
                    lines: *lines,
                })
            }
            SurfaceEffect::ScrollViewportRequest { rows } => {
                self.pending_actions
                    .push(HostAction::ScrollViewportRequest { rows: *rows })
            }
            SurfaceEffect::SelectionChange { text } => self
                .pending_actions
                .push(HostAction::SelectionChange { text: text.clone() }),
            SurfaceEffect::SelectionCommit { text } => self
                .pending_actions
                .push(HostAction::SelectionCommit { text: text.clone() }),
            SurfaceEffect::SelectionPaste => self
                .pending_actions
                .push(HostAction::SelectionPaste),
            SurfaceEffect::Scroll { rows } => self
                .pending_actions
                .push(HostAction::Scroll { rows: *rows }),
            SurfaceEffect::Resize { cols, rows } => self.pending_actions.push(HostAction::Resize {
                cols: *cols,
                rows: *rows,
            }),
            SurfaceEffect::Dead { message } => self.pending_actions.push(HostAction::Dead {
                message: message.clone(),
            }),
            SurfaceEffect::Schedule => self.pending_actions.push(HostAction::ScheduleFrame),
            SurfaceEffect::BlinkArm { delay_ms } => {
                self.pending_actions.push(HostAction::BlinkArm {
                    delay_ms: *delay_ms,
                })
            }
            SurfaceEffect::BlinkDisarm => self.pending_actions.push(HostAction::BlinkDisarm),
            SurfaceEffect::RenderSetSelection { range } => {
                scene.set_selection(range.as_ref().map(range_json_to_screen));
            }
            SurfaceEffect::RenderSelectionFx { kind, range } => {
                let kind = match *kind {
                    "enter" => FxKind::Enter,
                    "commit" => FxKind::Commit,
                    "copy" => FxKind::Copy,
                    "clear" => FxKind::Clear,
                    "cancel" => FxKind::Cancel,
                    _ => return Ok(()),
                };
                fx.push(FxRequest {
                    kind,
                    range: range.as_ref().map(range_json_to_screen),
                });
            }
            SurfaceEffect::RenderSetHighlights { ranges } => {
                scene.set_highlights(ranges_json_to_screen(ranges));
            }
            SurfaceEffect::RenderSetViewportShift { shift } => {
                scene.set_viewport_shift(*shift);
            }
            SurfaceEffect::RenderSetCursorVisible { visible } => {
                scene.set_cursor_visible(*visible);
            }
            SurfaceEffect::ScrollbackMode { active } => {
                // copy mode owns the cursor while active (issue #1265)
                scene.set_cursor_suppressed(*active);
                if !*active {
                    scene.set_scrollback_overlay(None);
                }
            }
            SurfaceEffect::ScrollbackYank { text } => {
                self.pending_actions
                    .push(HostAction::CopyText { text: text.clone() });
            }
            SurfaceEffect::WriteFile { text } => {
                // `write_*_file` emit=copy (issue #1276) — same ungated
                // clipboard write as a scrollback yank
                self.pending_actions
                    .push(HostAction::CopyText { text: text.clone() });
            }
            SurfaceEffect::SearchSelection { text } => {
                // `search_selection` (issue #1414): the host opens its
                // find bar seeded with the selection text
                self.pending_actions.push(HostAction::SearchSelection {
                    text: text.clone(),
                });
            }
            SurfaceEffect::EndSearch => {
                // `end_search` (issue #1414): the host closes its find bar
                self.pending_actions.push(HostAction::EndSearch);
            }
            SurfaceEffect::RenderInvalidate => scene.invalidate(),
            SurfaceEffect::RenderSetMetrics { metrics } => {
                let MetricsJson {
                    cols,
                    rows,
                    cell_w,
                    cell_h,
                    dpr,
                } = *metrics;
                scene.set_metrics(SceneMetrics {
                    cols,
                    rows,
                    cell_w,
                    cell_h,
                    dpr,
                });
            }
            SurfaceEffect::RenderSetFont {
                font_family,
                font_size,
            } => scene.set_font(font_family.as_deref(), *font_size),
            SurfaceEffect::RenderSetColors {
                foreground,
                background,
                cursor,
                cursor_text,
            } => scene.set_colors(
                Some(foreground.clone()),
                Some(background.clone()),
                Some(cursor.clone()),
                cursor_text.clone(),
                None,
                None,
            ),
            SurfaceEffect::RenderSetBackgroundOpacity { alpha } => {
                scene.set_background_opacity(*alpha)
            }
            SurfaceEffect::RenderCollect => {
                scene.collect()?;
            }
            SurfaceEffect::RenderFrame => {
                // cpui's `ui.custom` framebuffer clears every frame, so
                // the retained `SceneFrame` must be complete — the
                // delta `render()` the GPUI/TS canvases consume would
                // leave every non-dirty row black (#938 live evidence).
                // Damage tracking (#1236) narrows the *repaint* to the
                // rows `dirty_rows` reports; the ops still cover all.
                self.frame = scene.render_full()?;
                self.dirty_rows = scene.dirty_rows().to_vec();
                self.render_seq += 1;
            }
            SurfaceEffect::ImeAnchor { rect } => self
                .pending_requests
                .push(HostRequest::ImeAnchor { rect: rect.clone() }),
            SurfaceEffect::ImeView {
                text,
                left,
                top,
                font,
                color,
            } => self.pending_requests.push(HostRequest::ImeView {
                text: text.clone(),
                left: *left,
                top: *top,
                font: font.clone(),
                color: color.clone(),
            }),
            SurfaceEffect::ImeViewHide => self.pending_requests.push(HostRequest::ImeViewHide),
            SurfaceEffect::Focus => self.pending_requests.push(HostRequest::Focus),
            SurfaceEffect::PointerCapture => {
                self.pending_requests.push(HostRequest::PointerCapture)
            }
            SurfaceEffect::PreventDefault => {
                self.pending_requests.push(HostRequest::PreventDefault)
            }
        }
        Ok(())
    }

    /// Drain everything the host must act on since the last call.
    pub fn take_host_output(&mut self) -> (Vec<HostAction>, Vec<HostRequest>) {
        (
            std::mem::take(&mut self.pending_actions),
            std::mem::take(&mut self.pending_requests),
        )
    }

    // ---- frame ------------------------------------------------------------

    /// One painted frame: advance the selection fx, run the core tick
    /// (hover/drag flush, cursor phase, collect+render effects). Call
    /// once per cpui frame before `paint_frame`.
    pub fn tick_frame(&mut self, now_ms: f64) -> Result<(), String> {
        self.now_ms = now_ms;
        let fx = self.fx_player.selection_fx(now_ms);
        {
            self.scene.borrow_mut().set_selection_fx(fx);
        }
        // `tick_at` carries the frame clock so edge auto-scroll's rate
        // is refresh-rate independent (issue #1603).
        let result = self.core.tick_at(now_ms);
        self.apply(result)?;
        if self.core.scrollback_active() {
            // per-frame reconcile — non-key updates (attach output,
            // wheel, resize) can invalidate selection/search (issue
            // #1265 history-identity contract)
            let r = self.core.scrollback_frame();
            self.apply(r)?;
        }
        self.sync_scrollback_overlay();
        Ok(())
    }

    /// Push the core's scrollback snapshot into the scene overlay —
    /// `None` clears it (mode inactive or snapshot unavailable).
    fn sync_scrollback_overlay(&mut self) {
        let overlay = self.core.scrollback_snapshot().map(overlay_from_json);
        self.scene.borrow_mut().set_scrollback_overlay(overlay);
    }

    /// Diagnostic: op counts of the last `RenderFrame` output —
    /// live-evidence runs (#938) confirm the cell grid actually
    /// produced text ops before judging painted pixels.
    pub fn frame_op_counts(&self) -> (usize, usize) {
        (self.frame.text.len(), self.frame.overlay.len())
    }

    /// Cumulative `FillText` ops passed to the painter — diagnostics.
    pub fn text_ops_painted(&self) -> u64 {
        self.text_ops_painted
    }

    /// What the scene believes is on screen right now (issue #705
    /// accessor) — diagnostics for live-evidence runs.
    pub fn visible_text(&self) -> String {
        self.scene.borrow().visible_text()
    }

    /// `(viewport_y, text)` per visible row — the row-indexed form of
    /// [`Self::visible_text`] for gesture targeting in live evidence.
    pub fn visible_rows(&self) -> Vec<(u16, String)> {
        self.scene.borrow().visible_rows()
    }

    /// The cursor cell the overlay paints this frame — `(row, col)` in
    /// viewport coordinates plus its visual style, `None` while
    /// blinking off, suppressed or outside the grid (issue #1764
    /// last-row live evidence).
    pub fn cursor_cell(&mut self) -> Option<(u16, u16, terminal_core::CursorStyle)> {
        self.scene.borrow_mut().painted_cursor()
    }

    /// Paint the latest `RenderFrame` output onto `frame` — call after
    /// `tick_frame` (or after any op that applied effects).
    pub fn paint_frame(
        &mut self,
        frame: &mut Frame<'_>,
        base: (f32, f32),
        cell_h: f64,
    ) -> Result<PaintStats, String> {
        let painted = self
            .frame
            .text
            .iter()
            .filter(|op| matches!(op, terminal_render::PaintOp::FillText { .. }))
            .count() as u64;
        self.text_ops_painted += painted;
        if painted > 0 {
            note_terminal_painted();
        }
        Ok(painter::paint_frame(
            frame,
            &self.frame,
            base,
            cell_h,
            self.font_kind,
            self.images.as_deref_mut(),
        ))
    }

    /// Host-initiated copy-success fx.
    pub fn play_copy_fx(&mut self) {
        self.fx_player.begin(
            FxRequest {
                kind: FxKind::Copy,
                range: None,
            },
            self.now_ms,
        );
    }

    // ---- input ------------------------------------------------------------

    /// Cancel a terminal composition when another control takes keyboard
    /// ownership, without committing that control's text to the PTY.
    pub fn cancel_composition(&mut self) -> Result<(), String> {
        if self.core.composition_active() {
            let result = self.core.composition_end("");
            self.apply(result)?;
        }
        Ok(())
    }

    /// Feed one frame of cpui input: every shortcut becomes a `key_down`
    /// (press only — cpui has no key-up/repeat channel), committed text
    /// goes through `before_input_insert_text` so composition echo
    /// tracking stays correct. Effects apply immediately; drain
    /// [`Self::take_host_output`] for the bytes/reports produced.
    ///
    /// IME lifecycle (issue #1034) mirrors the GPUI leg's
    /// `replace_and_mark_text_in_range`/`replace_text_in_range`/
    /// `unmark_text` handlers: cpui reports the marked text in
    /// `input.preedit` (persisted across frames) and the commit in
    /// `input.text` on the frame the preedit clears. `composition_start`
    /// runs once when preedit first appears — it emits the `ImeAnchor`/
    /// `ImeView` host requests the view latches for the candidate-window
    /// caret and the marked-text overlay origin; the marked text itself
    /// is a view-side mirror of `input.preedit` (the engine's
    /// `ImeView.text` stays empty, same as the DOM `.ghostty-composition`
    /// div whose textContent the composition events own).
    pub fn feed_input(&mut self, input: &cpui::Input) -> Result<(), String> {
        // Scrollback copy mode is modal (issue #1265, herdr contract):
        // while active every key is consumed by the mode machine and
        // the committed-text channel stays untouched.
        if self.core.scrollback_active() {
            return self.feed_scrollback_keys(input, None);
        }
        let composing = !input.preedit.is_empty();
        if !composing
            && !self.core.composition_active()
            && input.key_text_ranges.len() == input.shortcuts.len()
        {
            return self.feed_ordered_keys(input, None);
        }
        // Committed text belonging to key events the encoder consumed
        // (`PreventDefault`) is suppressed from the text channel — the
        // DOM equivalent is `preventDefault()` on keydown suppressing
        // `beforeinput`. Without it a kitty-all-keys pane receives the
        // char twice: once encoded, once as insertText.
        let mut consumed: Vec<&str> = Vec::new();
        for (i, shortcut) in input.shortcuts.iter().enumerate() {
            let committed = input.key_text.get(i).map(String::as_str).unwrap_or("");
            let Some(key) = input::key_input(shortcut, committed) else {
                continue;
            };
            // Ghostty font-size chords (issue #1251) — a view concern,
            // not pane bytes: adjust the surface font and re-measure
            // instead of reaching the encoder. Committed text from the
            // chord is suppressed like a `PreventDefault` key.
            if !composing && !self.core.composition_active() && !self.core.scrollback_active() {
                if let Some(size) =
                    input::font_size_for_key(&key, self.core.font_size(), self.initial_font_size)
                {
                    if size != self.core.font_size() {
                        self.set_font(None, Some(size), None)?;
                    }
                    if !committed.is_empty() {
                        consumed.push(committed);
                    }
                    continue;
                }
            }
            let result = self.core.key_down(&key);
            if !committed.is_empty()
                && result
                    .effects
                    .iter()
                    .any(|e| matches!(e, SurfaceEffect::PreventDefault))
            {
                consumed.push(committed);
            }
            self.apply(result)?;
        }
        if composing && !self.core.composition_active() {
            let result = self.core.composition_start();
            self.apply(result)?;
        } else if !composing && self.core.composition_active() {
            // Commit or cancel — `composition_end` carries the final
            // string (empty on cancel) and arms the echo window that
            // swallows the matching `beforeinput insertText` below.
            let result = self.core.composition_end(&input.text);
            self.apply(result)?;
        }
        if !input.text.is_empty() {
            let mut text = input.text.clone();
            for c in consumed {
                if let Some(pos) = text.find(c) {
                    text.replace_range(pos..pos + c.len(), "");
                }
            }
            if !text.is_empty() {
                let result = self
                    .core
                    .before_input_insert_text(&text, self.core.composition_active());
                self.apply(result)?;
            }
        }
        Ok(())
    }

    pub fn feed_paste_input(
        &mut self,
        input: &cpui::Input,
        paste: &cpui::Shortcut,
    ) -> Result<(), String> {
        if input.key_text_ranges.len() == input.shortcuts.len() {
            self.feed_ordered_keys(input, Some(paste))
        } else {
            self.queue_paste(&input.text);
            self.feed_keys(input, paste)
        }
    }

    fn queue_paste(&mut self, text: &str) {
        if !text.is_empty() {
            self.pending_actions.push(HostAction::Paste { text: text.into() });
        }
    }

    /// Preserve key and text arrival order when several events land in one frame.
    fn feed_ordered_keys(
        &mut self,
        input: &cpui::Input,
        paste: Option<&cpui::Shortcut>,
    ) -> Result<(), String> {
        let mut offset = 0;
        for (i, (shortcut, range)) in input
            .shortcuts
            .iter()
            .zip(&input.key_text_ranges)
            .enumerate()
        {
            let between = input
                .text
                .get(offset..range.start)
                .ok_or("invalid text position for terminal shortcut")?;
            self.feed_committed_text(between)?;
            let text = input
                .text
                .get(range.clone())
                .ok_or("invalid text range for terminal shortcut")?;
            offset = range.end;
            if paste == Some(shortcut) {
                self.queue_paste(text);
                continue;
            }
            let mut prevented = false;
            let committed = input.key_text.get(i).map(String::as_str).unwrap_or("");
            if let Some(key) = input::key_input(shortcut, committed) {
                let result = self.core.key_down(&key);
                prevented = result
                    .effects
                    .iter()
                    .any(|effect| matches!(effect, SurfaceEffect::PreventDefault));
                self.apply(result)?;
            }
            if !prevented {
                self.feed_committed_text(text)?;
            }
        }
        self.feed_committed_text(&input.text[offset..])
    }

    fn feed_committed_text(&mut self, text: &str) -> Result<(), String> {
        if !text.is_empty() {
            let result = self.core.before_input_insert_text(text, false);
            self.apply(result)?;
        }
        Ok(())
    }

    /// Feed key events except a chord consumed by the host.
    pub fn feed_keys(
        &mut self,
        input: &cpui::Input,
        skip: &cpui::Shortcut,
    ) -> Result<(), String> {
        // Same-frame keys after a copy-mode entry chord route through
        // the mode machine (issue #1265).
        if self.core.scrollback_active() {
            return self.feed_scrollback_keys(input, Some(skip));
        }
        let composing = !input.preedit.is_empty();
        for (i, shortcut) in input.shortcuts.iter().enumerate() {
            if shortcut == skip {
                continue;
            }
            let committed = input.key_text.get(i).map(String::as_str).unwrap_or("");
            if let Some(key) = input::key_input(shortcut, committed) {
                // Font-size chords stay view-side on this path too —
                // committed text is never fed here, so no suppression
                // bookkeeping is needed (issue #1251).
                if !composing && !self.core.composition_active() && !self.core.scrollback_active() {
                    if let Some(size) = input::font_size_for_key(
                        &key,
                        self.core.font_size(),
                        self.initial_font_size,
                    ) {
                        if size != self.core.font_size() {
                            self.set_font(None, Some(size), None)?;
                        }
                        continue;
                    }
                }
                let result = self.core.key_down(&key);
                self.apply(result)?;
            }
        }
        Ok(())
    }

    /// Copy-mode key routing: every shortcut except `skip` becomes a
    /// [`CopyKey`] for [`SurfaceCore::scrollback_key`]. Unrecognized
    /// chords are swallowed, matching herdr's modal contract and the
    /// TS `copyKeyFromEvent` (meta/ctrl/alt chords other than
    /// ctrl+char produce `None`).
    fn feed_scrollback_keys(
        &mut self,
        input: &cpui::Input,
        skip: Option<&cpui::Shortcut>,
    ) -> Result<(), String> {
        for (i, shortcut) in input.shortcuts.iter().enumerate() {
            if skip == Some(shortcut) {
                continue;
            }
            let committed = input.key_text.get(i).map(String::as_str).unwrap_or("");
            if let Some(key) = copy_key(shortcut, committed) {
                let result = self.core.scrollback_key(&key);
                self.apply(result)?;
                self.sync_scrollback_overlay();
            }
        }
        Ok(())
    }

    /// Feed one frame of cpui pointer/wheel state, sequenced into
    /// `pointer_*`/`wheel` calls: position-delta move, press edges for
    /// all three buttons, release edges, cancel, leave, then wheel.
    /// `rect` is the surface origin in window coordinates — the host
    /// caches the last `ui.custom` paint rect (the same one-frame lag
    /// the GPUI leg's `bounds_cell` has).
    pub fn feed_pointer(&mut self, input: &cpui::Input, rect: SurfaceRect) -> Result<(), String> {
        let at = self.now_ms;
        let pos = input.pointer.map(|(x, y)| (f64::from(x), f64::from(y)));
        if let Some(p) = pos {
            self.last_pos = Some(p);
            self.pointer_over = true;
        }

        // Drag reports the held button (DOM numbering 0/1/2); `-1` is
        // a buttonless hover. Multi-button chords collapse to the
        // first held in priority order — SGR has no bitmask slot.
        let drag_button = if input.down || input.pressed {
            0
        } else if input.secondary_down {
            2
        } else if input.middle_down {
            1
        } else {
            -1
        };

        if !input.pointer_edges.is_empty() {
            // Edge-accurate path (hoxay #1181): the adapter records
            // each button edge with the pointer position it happened
            // at, so a batched "press at A, drag to B, release at C"
            // keeps its true anchor and commit points instead of
            // collapsing onto the frame's latest pointer. The
            // aggregated move still lands once — after the edges,
            // where the latest cursor position belongs — so a press
            // frame's coalesced motion continues the new drag and a
            // release frame's motion stays a post-commit hover.
            for edge in &input.pointer_edges {
                let button = match edge.button {
                    cpui::PointerButton::Primary => 0,
                    cpui::PointerButton::Secondary => 2,
                    cpui::PointerButton::Middle => 1,
                };
                let edge_pos = edge
                    .pos
                    .map(|(x, y)| (f64::from(x), f64::from(y)))
                    .or(pos)
                    .or(self.last_pos);
                if let Some((x, y)) = edge_pos {
                    // The core derives the drag's moving end from
                    // `pointer_move`, not from the up edge's own
                    // coordinates — step the tracked position to the
                    // edge point first so a release commits at the
                    // release position (and a press anchors motion
                    // from the press position).
                    let p = (x as f32, y as f32);
                    if self.last_pointer != Some(p) {
                        let pi = input::pointer_input(
                            drag_button, x, y, input.shift, input.ctrl, input.alt, at,
                        );
                        self.pointer_move(pi, rect)?;
                        self.last_pointer = Some(p);
                    }
                    let pi = input::pointer_input(
                        button, x, y, input.shift, input.ctrl, input.alt, at,
                    );
                    if edge.down {
                        self.pointer_down(pi, rect)?;
                    } else {
                        self.pointer_up(pi, rect)?;
                    }
                }
            }
            if let Some((x, y)) = pos {
                let p = (x as f32, y as f32);
                if self.last_pointer != Some(p) {
                    let pi = input::pointer_input(
                        drag_button, x, y, input.shift, input.ctrl, input.alt, at,
                    );
                    self.pointer_move(pi, rect)?;
                    self.last_pointer = Some(p);
                }
            } else if self.pointer_over {
                self.pointer_leave()?;
                self.pointer_over = false;
                self.last_pointer = None;
            }
        } else {
        if let Some((x, y)) = pos {
            let p = (x as f32, y as f32);
            if self.last_pointer != Some(p) {
                let pi =
                    input::pointer_input(drag_button, x, y, input.shift, input.ctrl, input.alt, at);
                self.pointer_move(pi, rect)?;
                self.last_pointer = Some(p);
            }
        } else if self.pointer_over {
            self.pointer_leave()?;
            self.pointer_over = false;
            self.last_pointer = None;
        }

        // Press/release edges need a client point. `input.pointer` is
        // `None` while the cursor is outside the window, but the
        // gesture's edges still belong to this surface (pointer
        // capture) — deliver them at the last seen position instead
        // of dropping the release and wedging the drag (issue #1181).
        if let Some((x, y)) = pos.or(self.last_pos) {
            // The aggregate loses intra-frame ordering, so a button
            // carrying both edges resolves by its final held state:
            // still held ⇒ the release preceded the press (up→down),
            // otherwise the press did (down→up). This keeps a
            // release-then-press frame from swallowing the first
            // gesture's `pointer_up` (and its commit) — the same
            // `release_first` rule `Context::begin` applies to widget
            // clicks.
            for (pressed, released, held, button) in [
                (input.pressed, input.released, input.down, 0),
                (input.secondary, input.secondary_released, input.secondary_down, 2),
                (input.middle, input.middle_released, input.middle_down, 1),
            ] {
                // Deliver in resolved order: the down edge first
                // normally, the up edge first when the release
                // preceded the press.
                let first_is_down = !(pressed && released && held);
                for is_down in [first_is_down, !first_is_down] {
                    let edge = if is_down { pressed } else { released };
                    if !edge {
                        continue;
                    }
                    let pi = input::pointer_input(
                        button, x, y, input.shift, input.ctrl, input.alt, at,
                    );
                    if is_down {
                        self.pointer_down(pi, rect)?;
                    } else {
                        self.pointer_up(pi, rect)?;
                    }
                }
            }
        }
        }

        if input.cancel {
            self.pointer_cancel()?;
        }

        if input.scroll != 0.0 || input.scroll_x != 0.0 {
            // wheel needs a client point for cell lookup; fall back to
            // the last known position, skip if the pointer never was
            // over the surface
            let at_pos =
                pos.or_else(|| self.last_pointer.map(|(x, y)| (f64::from(x), f64::from(y))));
            if let Some((x, y)) = at_pos {
                let wi = input::wheel_input(input, x, y);
                self.wheel(wi, rect)?;
            }
        }
        Ok(())
    }

    // ---- core op wrappers -------------------------------------------------

    // ---- scrollback copy mode (issue #1265) --------------------------------

    /// Whether copy mode is active — the host routes every key to
    /// [`Self::scrollback_key`] (via `feed_input`/`feed_keys`) while
    /// true (herdr modal contract).
    pub fn scrollback_active(&self) -> bool {
        self.core.scrollback_active()
    }

    /// Enter scrollback copy mode (entry chord is the host's choice).
    pub fn enter_scrollback_mode(&mut self) -> Result<(), String> {
        let r = self.core.enter_scrollback_mode();
        let out = self.apply(r);
        self.sync_scrollback_overlay();
        out
    }

    /// Route one copy-mode key; effects (scroll, yank, exit) are
    /// already translated by the core — yank surfaces as
    /// `HostAction::CopyText`.
    pub fn scrollback_key(&mut self, key: &CopyKey) -> Result<(), String> {
        let r = self.core.scrollback_key(key);
        let out = self.apply(r);
        self.sync_scrollback_overlay();
        out
    }

    /// Leave copy mode without yanking — restores the entry scroll
    /// offset. The host calls this on sibling surfaces when another
    /// pane enters copy mode (single-owner handoff).
    pub fn exit_scrollback_mode(&mut self) -> Result<(), String> {
        if !self.core.scrollback_active() {
            return Ok(());
        }
        let r = self.core.exit_scrollback_mode();
        let out = self.apply(r);
        self.sync_scrollback_overlay();
        out
    }

    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let r = self.core.write(data);
        let out = self.apply(r);
        // The engine parses synchronously inside `write`, so the
        // check always sees the newest screen (issue #1248 — the
        // `refreshAwaiting` parity hook of #651).
        self.refresh_awaiting_prompt();
        out
    }

    pub fn measure_host(&mut self, input: MeasureInput) -> Result<(), String> {
        let r = self.core.measure(input);
        let out = self.apply(r);
        // A reflow (resize) moves the prompt rows — re-check like the
        // other legs do after a measure.
        self.refresh_awaiting_prompt();
        out
    }

    /// The live screen's input-wait prompt (the screen's own words),
    /// or `None` — the host renders it as an advisory badge (issue
    /// #1248).
    pub fn awaiting_prompt(&self) -> Option<&str> {
        self.awaiting_prompt.as_deref()
    }

    /// Re-read the screen's bottom rows for an input-wait prompt —
    /// `terminal_core::awaiting_input::awaiting_input` over the shared
    /// engine. Engine errors map to `None` here (a dead engine is
    /// reported through the normal host-action path, never a badge).
    fn refresh_awaiting_prompt(&mut self) {
        if self.core.is_dead() || self.core.is_disposed() {
            self.awaiting_prompt = None;
            return;
        }
        let Some(cols) = self.core.metrics().map(|m| m.cols) else {
            self.awaiting_prompt = None;
            return;
        };
        let cols = cols.min(u16::MAX as u32) as u16;
        self.awaiting_prompt = self
            .with_session(|s| terminal_core::awaiting_input::awaiting_input(s, cols).unwrap_or(None));
    }

    pub fn scroll_to(&mut self, rows_above_bottom: i64) -> Result<(), String> {
        let r = self.core.scroll_to(rows_above_bottom);
        self.apply(r)
    }

    pub fn scroll_by(&mut self, lines: i64) -> Result<(), String> {
        let r = self.core.scroll_by(lines);
        self.apply(r)
    }

    pub fn scroll_to_bottom(&mut self) -> Result<(), String> {
        let r = self.core.scroll_to_bottom();
        self.apply(r)
    }

    /// The host's authoritative scroll offset moved (herdr
    /// `pane.scroll_changed`) — port of the GPUI surface passthrough.
    pub fn host_scroll_changed(&mut self, info: HostScrollInfo) -> Result<(), String> {
        let r = self.core.host_scroll_changed(info);
        self.apply(r)
    }

    pub fn selection_range(&self) -> Option<ScreenRange> {
        self.core.selection_range()
    }

    /// whether display/pointer/copy consumers are suppressed while the
    /// scroll binding is unverified — diagnostics/probes
    pub fn scroll_suppressed(&self) -> bool {
        self.core.scroll_suppressed()
    }

    /// Whether a pointer gesture is in flight — diagnostics/probes.
    pub fn drag_active(&self) -> bool {
        self.core.drag_active()
    }

    pub fn get_selection_text(&mut self) -> Result<String, String> {
        let r = self.core.get_selection_text();
        let value = r.value.clone();
        self.apply(r)?;
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    pub fn clear_selection(&mut self) -> Result<(), String> {
        let r = self.core.clear_selection();
        self.apply(r)
    }

    /// Find-bar query (Electron `surface.search` parity, issue #1243):
    /// highlights every match of `needle` and returns the match count
    /// for the bar's counter. An empty needle clears the highlights.
    pub fn search(&mut self, needle: &str) -> Result<usize, String> {
        let r = self.core.search(needle);
        let count = r.value.as_array().map(Vec::len).unwrap_or(0);
        self.apply(r)?;
        Ok(count)
    }

    /// Step the match selection toward `"older"`/`"newer"` rows —
    /// Enter/Shift+Enter and the bar's ↑/↓ buttons (Electron
    /// `surface.searchStep` parity).
    pub fn search_step(&mut self, toward: &str) -> Result<(), String> {
        let r = self.core.search_step(toward);
        self.apply(r)
    }

    /// Drop every match highlight — the Electron `closeSearch` path
    /// (`surface.search("")` before the bar closes).
    pub fn clear_search(&mut self) -> Result<(), String> {
        self.search("").map(|_| ())
    }

    pub fn set_colors(&mut self, colors: SurfaceColors) -> Result<(), String> {
        let r = self.core.set_colors(colors);
        self.apply(r)
    }

    /// `background-image` placement spec — bypasses the core and hits
    /// the scene directly (issue #807 semantics); the decoded pixels
    /// arrive separately through [`Self::set_background_pixels`].
    /// `None` clears the image.
    pub fn set_background_image(
        &mut self,
        spec: Option<SceneBackgroundImage>,
    ) -> Result<(), String> {
        self.scene.borrow_mut().set_background_image(spec);
        self.pending_actions.push(HostAction::ScheduleFrame);
        Ok(())
    }

    /// Window-background alpha (`background-opacity`, issue #807) —
    /// the core op routes `RenderSetBackgroundOpacity` to the scene,
    /// which clamps to 0..=1.
    pub fn set_background_opacity(&mut self, alpha: f64) -> Result<(), String> {
        let r = self.core.set_background_opacity(alpha);
        self.apply(r)
    }

    /// Install host-decoded `background-image` pixels on the image
    /// source — call *before* [`Self::set_background_image`] so the
    /// next painted frame can serve `ImageRef::Background`.
    pub fn set_background_pixels(
        &mut self,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> Result<(), String> {
        if let Some(images) = self.images.as_deref_mut() {
            images.set_background(width, height, rgba);
        }
        Ok(())
    }

    /// Drop installed background pixels.
    pub fn clear_background_pixels(&mut self) -> Result<(), String> {
        if let Some(images) = self.images.as_deref_mut() {
            images.clear_background();
        }
        Ok(())
    }

    /// Engine mouse-capture mode from `terminal_mouse_capture` server
    /// frames (DEC 1000/1002/1003/1007 reporting gate).
    pub fn set_mouse_capture(&mut self, enabled: Option<bool>) -> Result<(), String> {
        let r = self.core.set_mouse_capture(enabled);
        self.apply(r)
    }

    /// Pane keyboard encoding state from `terminal_keyboard_protocol`
    /// server frames (herdr `DirectTerminalKeyboardProtocol`).
    pub fn set_keyboard_protocol(
        &mut self,
        flags: u16,
        modify_other_keys_level: u8,
    ) -> Result<(), String> {
        let r = self.core.set_keyboard_protocol(flags, modify_other_keys_level);
        self.apply(r)
    }

    pub fn set_read_only(&mut self, read_only: bool) -> Result<(), String> {
        let r = self.core.set_read_only(read_only);
        self.apply(r)
    }

    pub fn font_size(&self) -> f64 {
        self.core.font_size()
    }

    /// `set_font` — `terminal-view` parity (issue #1605): the third
    /// argument is the cell-height multiplier; `None` leaves it
    /// unchanged, `Some(None)` restores font-probe measurement,
    /// `Some(Some(v))` pins the multiplier.
    pub fn set_font(
        &mut self,
        font_family: Option<&str>,
        font_size: Option<f64>,
        line_height: Option<Option<f64>>,
    ) -> Result<(), String> {
        let r = self
            .core
            .set_font(font_family.map(str::to_string), font_size, line_height);
        self.apply(r)?;
        // A font change reflows the grid — the host must re-run
        // `measure_host` and repaint (issue #1251).
        self.pending_actions.push(HostAction::ScheduleFrame);
        Ok(())
    }

    /// Live scrollback-line cap — `GhosttySession::set_scrollback`
    /// passthrough so the settings surface can apply
    /// `scrollbackLines` to already-mounted panes (issue #1605; the
    /// terminal-view surface carries the same setter, issue #657).
    pub fn set_scrollback(&mut self, lines: u32) -> Result<(), String> {
        self.with_session(|s| s.set_scrollback(lines))
    }

    pub fn report_focus(&mut self, focused: bool) -> Result<(), String> {
        let r = self.core.report_focus(focused);
        self.apply(r)
    }

    /// Host-side blink timeout fired — flips the cursor phase; the
    /// next `tick_frame` renders it and re-arms `BlinkArm` while the
    /// cursor keeps blinking (DOM `blinkTimer` parity, issue #1240).
    pub fn blink_toggle(&mut self) -> Result<(), String> {
        let r = self.core.blink_toggle();
        self.apply(r)
    }

    pub fn paste(&mut self, text: &str) -> Result<(), String> {
        let r = self.core.paste(text);
        self.apply(r)
    }

    pub fn pointer_down(&mut self, input: PointerInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.pointer_down(&input, rect);
        self.apply(r)
    }

    pub fn pointer_move(&mut self, input: PointerInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.pointer_move(&input, rect);
        self.apply(r)
    }

    pub fn pointer_up(&mut self, input: PointerInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.pointer_up(&input, rect);
        self.apply(r)
    }

    pub fn pointer_cancel(&mut self) -> Result<(), String> {
        let r = self.core.pointer_cancel();
        self.apply(r)
    }

    pub fn pointer_leave(&mut self) -> Result<(), String> {
        let r = self.core.pointer_leave();
        self.apply(r)
    }

    pub fn wheel(&mut self, input: WheelInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.wheel(&input, rect);
        self.apply(r)
    }

    pub fn dispose(&mut self) -> Result<(), String> {
        let r = self.core.dispose();
        self.awaiting_prompt = None;
        self.apply(r)
    }

    pub fn is_dead(&self) -> bool {
        self.core.is_dead()
    }

    pub fn metrics(&self) -> Option<SurfaceMetrics> {
        self.core.metrics()
    }

    /// Element-local repaint sub-rects covering the rows that changed
    /// in the last render — feed `CustomOptions::damage_rects` so the
    /// retained framebuffer repaints bands instead of the whole grid
    /// (issue #1236). Empty means "no tracked change": callers fall
    /// back to whole-element damage, which is always safe.
    pub fn damage_rects(&self) -> Vec<cpui::Rect> {
        let Some(m) = self.core.metrics() else {
            return Vec::new();
        };
        damage_rects_for(&self.dirty_rows, m)
    }

    /// Rows whose painted pixels changed in the last `RenderFrame` —
    /// the host merges these into its pending-damage set exactly once
    /// per [`Self::render_seq`] (issue #1236).
    pub fn dirty_rows(&self) -> &[u16] {
        &self.dirty_rows
    }

    /// Monotonic render counter — see [`Self::dirty_rows`].
    pub fn render_seq(&self) -> u64 {
        self.render_seq
    }

    /// client point → visible-viewport `(col, row)` — the cell space
    /// the `pane.link.*` RPCs address (issue #751). `None` outside the
    /// grid or before the first measure.
    pub fn link_probe_cell(
        &self,
        client_x: f64,
        client_y: f64,
        rect: SurfaceRect,
    ) -> Option<(i64, i64)> {
        self.core
            .viewport_cell_at_client_point(client_x, client_y, rect)
    }

    /// Install the regions a `pane.link.resolve` result returned —
    /// `[]` clears (pointer left / resolve found no link).
    pub fn set_link_regions(&mut self, regions: Vec<LinkRegion>) -> Result<(), String> {
        let r = self.core.set_link_regions(regions);
        self.apply(r)
    }

    /// The OSC 8 hyperlink URI under a visible-viewport cell — the
    /// local engine's own refs; `pane.link.resolve` excludes OSC 8 by
    /// design (issue #1374). Returns the URI or `None`.
    pub fn hyperlink_uri_at_viewport(
        &mut self,
        col: i64,
        row: i64,
    ) -> Result<Option<String>, String> {
        let r = self.core.hyperlink_uri_at_viewport(col, row);
        let value = r
            .value
            .as_str()
            .map(str::to_string);
        self.apply(r)?;
        Ok(value)
    }

    /// Install the host's OSC 8 hover verdict — joins the resolved
    /// regions in [`Self::link_hover_active`] (issue #1374).
    pub fn set_link_hover_local(&mut self, on: bool) -> Result<(), String> {
        let r = self.core.set_link_hover_local(on);
        self.apply(r)
    }

    /// Whether any link hover affordance is active — resolved regions
    /// or a local OSC 8 hyperlink (issue #1374).
    pub fn link_hover_active(&self) -> bool {
        self.core.link_hover_active()
    }
}

/// `ScrollbackSnapshotJson` → render-side overlay — absolute kept rows
/// pass through; the scene subtracts `viewport_top` itself.
fn overlay_from_json(j: ScrollbackSnapshotJson) -> ScrollbackOverlay {
    fn range(r: &RangeJson) -> terminal_core::ScreenRange {
        terminal_core::ScreenRange {
            start: terminal_core::ScreenPoint {
                x: r.start.x,
                y: r.start.y,
            },
            end: terminal_core::ScreenPoint {
                x: r.end.x,
                y: r.end.y,
            },
        }
    }
    ScrollbackOverlay {
        cursor: Some((j.cursor_row, j.cursor_col.min(u32::from(u16::MAX)) as u16)),
        selection: j.selection.as_ref().map(range),
        matches: j
            .matches
            .iter()
            .map(|m| (range(&m.range), m.current))
            .collect(),
        bar: j.bar,
    }
}

/// `cpui::Shortcut` → [`CopyKey`] — port of the TS `copyKeyFromEvent`:
/// ctrl+char becomes `Ctrl(lowercased)`, meta/ctrl/alt chords
/// otherwise produce `None` (swallowed by the modal contract), named
/// keys map to the herdr names, and a lone printable char is `Char`.
/// `committed` is the key event's committed text — it recovers shifted
/// symbols that `KeyCode::Char`'s unshifted char cannot express.
fn copy_key(shortcut: &cpui::Shortcut, committed: &str) -> Option<CopyKey> {
    use cpui::{Key, KeyCode};
    let mods = shortcut.mods;
    match shortcut.key {
        KeyCode::Char(c) => {
            if mods.ctrl && !mods.cmd && !mods.alt {
                return Some(CopyKey::Ctrl(c.to_ascii_lowercase()));
            }
            if mods.cmd || mods.ctrl || mods.alt {
                return None;
            }
            let mut it = committed.chars();
            let ch = match (it.next(), it.next()) {
                (Some(ch), None) if !ch.is_control() => ch,
                _ => c,
            };
            Some(CopyKey::Char(ch))
        }
        KeyCode::Named(named) => {
            if mods.cmd || mods.ctrl || mods.alt {
                return None;
            }
            let name = match named {
                Key::Escape => "Escape",
                Key::Enter => "Enter",
                Key::Backspace => "Backspace",
                Key::Delete => "Delete",
                Key::Left => "Left",
                Key::Right => "Right",
                Key::Up => "Up",
                Key::Down => "Down",
                Key::Home => "Home",
                Key::End => "End",
                Key::PageUp => "PageUp",
                Key::PageDown => "PageDown",
                Key::Space => return Some(CopyKey::Char(' ')),
                _ => return None,
            };
            Some(CopyKey::Named(name))
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use cpui::{Input, Key, KeyCode, Mods, Shortcut};

    fn surface() -> TerminalSurface {
        TerminalSurface::new(
            SessionOptions {
                cols: 20,
                rows: 4,
                cell_w: Some(7.2),
                cell_h: Some(14.4),
                ..SessionOptions::default()
            },
            SurfaceConfig::default(),
            &FontSet::default(),
            FontKind::Mono,
        )
        .expect("surface")
    }

    fn shortcut(key: KeyCode, mods: Mods) -> Shortcut {
        Shortcut { key, mods }
    }

    #[test]
    fn new_surface_resolves_draw_image_ops() {
        // Regression guard for issue #1419: surfaces constructed through
        // `new` must carry a kitty/background `ImageSource`, otherwise
        // every `DrawImage` op (kitty graphics, tiled `background-image`)
        // is silently skipped by the painter.
        let s = surface();
        assert!(s.images.is_some(), "new() must attach the image source");
    }

    #[test]
    fn typed_text_reaches_host_as_input_bytes() {
        let mut s = surface();
        // A real grid is needed before the core emits frames; measure
        // first like a mounted view would.
        s.measure_host(MeasureInput {
            host_width: 144.0,
            host_height: 57.6,
            advance: 7.2,
            probe_line_height: 14.4,
            dpr: 1.0,
        })
        .expect("measure");
        let mut input = Input::default();
        input.text.push_str("hi");
        s.feed_input(&input).expect("feed");
        let (actions, _) = s.take_host_output();
        let bytes: Vec<u8> = actions
            .iter()
            .filter_map(|a| match a {
                HostAction::Input { bytes } => Some(bytes.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(bytes, b"hi".to_vec());
    }

    #[test]
    fn named_key_encodes_through_engine() {
        let mut s = surface();
        s.measure_host(MeasureInput {
            host_width: 144.0,
            host_height: 57.6,
            advance: 7.2,
            probe_line_height: 14.4,
            dpr: 1.0,
        })
        .expect("measure");
        let mut input = Input::default();
        input
            .shortcuts
            .push(shortcut(KeyCode::Named(Key::Enter), Mods::default()));
        s.feed_input(&input).expect("feed");
        let (actions, _) = s.take_host_output();
        let bytes: Vec<u8> = actions
            .iter()
            .filter_map(|a| match a {
                HostAction::Input { bytes } => Some(bytes.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        // Enter encodes as CR (0x0d) in the default keyboard mode.
        assert_eq!(bytes, b"\r".to_vec());
    }

    #[test]
    fn encoder_consumed_key_suppresses_committed_text() {
        // DOM parity: a keydown the encoder consumes (PreventDefault)
        // suppresses the matching committed text — otherwise kitty
        // all-keys / modified-char panes receive the char twice.
        // Enter encodes as CR; the committed text must not follow it.
        let mut s = measured();
        let mut input = Input::default();
        input
            .shortcuts
            .push(shortcut(KeyCode::Named(Key::Enter), Mods::default()));
        input.key_text.push("x".into());
        input.text.push('x');
        s.feed_input(&input).expect("feed");
        let (actions, _) = s.take_host_output();
        let bytes: Vec<u8> = actions
            .iter()
            .filter_map(|a| match a {
                HostAction::Input { bytes } => Some(bytes.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        // Enter encodes as CR (0x0d); committed 'x' suppressed.
        assert_eq!(bytes, b"\r".to_vec());
    }

    #[test]
    fn same_frame_printable_text_precedes_enter() {
        let mut surface = measured();
        let mut input = Input::default();
        input.shortcuts = vec![
            shortcut(KeyCode::Char('w'), Mods::default()),
            shortcut(KeyCode::Char('d'), Mods::default()),
            shortcut(KeyCode::Named(Key::Enter), Mods::default()),
        ];
        input.key_text = vec!["w".into(), "d".into(), String::new()];
        input.key_text_ranges = vec![0..1, 1..2, 2..2];
        input.text = "wd".into();
        surface.feed_input(&input).expect("feed");
        let (actions, _) = surface.take_host_output();
        let bytes: Vec<u8> = actions
            .into_iter()
            .filter_map(|action| match action {
                HostAction::Input { bytes } => Some(bytes),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(bytes, b"wd\r");
    }

    fn measured() -> TerminalSurface {
        let mut s = surface();
        s.measure_host(MeasureInput {
            host_width: 144.0,
            host_height: 57.6,
            advance: 7.2,
            probe_line_height: 14.4,
            dpr: 1.0,
        })
        .expect("measure");
        s
    }

    #[test]
    fn preedit_drives_composition_lifecycle() {
        // Issue #1034: `input.preedit` frames start the engine
        // composition (ImeAnchor + ImeView requests), steady-state
        // preedit frames emit nothing new, and the commit frame
        // (preedit cleared, text carried) ends it — committed bytes
        // reach the host exactly once via the echo window.
        let mut s = measured();
        let mut input = Input::default();
        input.preedit = "にほん".into();
        s.feed_input(&input).expect("feed preedit");
        let (_, requests) = s.take_host_output();
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, HostRequest::ImeAnchor { rect: Some(_) })),
            "composition start emitted no anchor: {requests:?}"
        );
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, HostRequest::ImeView { .. })),
            "composition start emitted no view: {requests:?}"
        );

        // Steady-state marked-text update: still composing, no fresh
        // anchor/view requests (the view mirrors `input.preedit`).
        s.feed_input(&input).expect("feed preedit again");
        let (_, requests) = s.take_host_output();
        assert!(
            !requests
                .iter()
                .any(|r| matches!(r, HostRequest::ImeAnchor { .. }
                    | HostRequest::ImeView { .. }
                    | HostRequest::ImeViewHide)),
            "steady preedit re-emitted IME requests: {requests:?}"
        );

        // Commit: preedit clears, the committed string arrives as text.
        input.preedit.clear();
        input.text = "日本".into();
        s.feed_input(&input).expect("feed commit");
        let (actions, requests) = s.take_host_output();
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, HostRequest::ImeViewHide)),
            "commit emitted no hide: {requests:?}"
        );
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, HostRequest::ImeAnchor { rect: None })),
            "commit emitted no anchor reset: {requests:?}"
        );
        let bytes: Vec<u8> = actions
            .iter()
            .filter_map(|a| match a {
                HostAction::Input { bytes } => Some(bytes.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(
            bytes,
            "日本".as_bytes().to_vec(),
            "committed text not sent exactly once"
        );
    }

    #[test]
    fn preedit_cancel_sends_nothing() {
        // Cancel path: preedit appears then clears with no text —
        // `composition_end("")` emits no bytes.
        let mut s = measured();
        let mut input = Input::default();
        input.preedit = "x".into();
        s.feed_input(&input).expect("feed preedit");
        let _ = s.take_host_output();
        input.preedit.clear();
        s.feed_input(&input).expect("feed cancel");
        let (actions, requests) = s.take_host_output();
        assert!(
            requests
                .iter()
                .any(|r| matches!(r, HostRequest::ImeViewHide)),
            "cancel emitted no hide: {requests:?}"
        );
        assert!(
            !actions
                .iter()
                .any(|a| matches!(a, HostAction::Input { .. })),
            "cancel sent bytes: {actions:?}"
        );
    }

    #[test]
    fn pointer_drag_selects_and_wheel_scrolls() {
        let mut s = measured();
        let rect = SurfaceRect {
            left: 0.0,
            top: 0.0,
        };
        // hover in
        let mut input = Input::default();
        input.pointer = Some((10.0, 10.0));
        s.feed_pointer(&input, rect).expect("hover");
        // press, drag, release
        input.pressed = true;
        s.feed_pointer(&input, rect).expect("press");
        input.pressed = false;
        input.down = true;
        input.pointer = Some((60.0, 30.0));
        s.feed_pointer(&input, rect).expect("drag");
        input.down = false;
        input.released = true;
        s.feed_pointer(&input, rect).expect("release");
        // wheel over the last position
        input.released = false;
        input.scroll = 40.0;
        s.feed_pointer(&input, rect).expect("wheel");
        // pointer leaves
        input.scroll = 0.0;
        input.pointer = None;
        s.feed_pointer(&input, rect).expect("leave");
        let (actions, _) = s.take_host_output();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, HostAction::SelectionChange { .. })),
            "drag produced no selection actions: {actions:?}"
        );
    }

    fn metrics(cols: u32, rows: u32) -> SurfaceMetrics {
        SurfaceMetrics {
            cols,
            rows,
            cell_w: 10.0,
            cell_h: 20.0,
        }
    }

    #[test]
    fn damage_rects_merge_dirty_rows_into_bands() {
        let m = metrics(80, 24);
        assert!(damage_rects_for(&[], m).is_empty());

        // consecutive rows merge into one band
        let r = damage_rects_for(&[3, 4, 5], m);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].x, r[0].y, r[0].w, r[0].h), (0.0, 60.0, 800.0, 60.0));

        // a gap past the merge tolerance splits the band
        let r = damage_rects_for(&[0, 12], m);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].y, r[0].h), (0.0, 20.0));
        assert_eq!((r[1].y, r[1].h), (240.0, 20.0));

        // scattered rows collapse to the bounding span past the cap —
        // five runs on a 100-row grid merge to nothing under the gap
        // tolerance, then collapse to one span
        let big = metrics(80, 100);
        let dirty: Vec<u16> = vec![0, 20, 40, 60, 80];
        let r = damage_rects_for(&dirty, big);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].y, r[0].h), (0.0, 1620.0));

        // rows beyond the grid clamp to the last row
        let r = damage_rects_for(&[30], m);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].y, r[0].h), (460.0, 20.0));
    }

    #[test]
    fn damage_rects_follow_scene_dirty_rows() {
        let s = surface();
        // before the first measure there is no grid — empty means
        // "fall back to whole-element damage"
        assert!(s.damage_rects().is_empty());
    }

    #[test]
    fn awaiting_prompt_detects_and_clears() {
        // Issue #1248: the `awaitingPrompt` parity hook — the badge
        // prompt is the screen's own words, refreshed on `write` and
        // cleared by the next redraw. The 20x4 test grid puts every
        // row inside the detector's bottom-4 tail; `--More--` fits
        // the 20-col width where the Vim prompt would wrap.
        let mut s = measured();
        assert_eq!(s.awaiting_prompt(), None);
        s.write(b"\x1b[4;1H--More--").expect("write prompt");
        assert_eq!(s.awaiting_prompt(), Some("--More--"));
        s.write(b"\x1b[4;1H$ ").expect("write shell prompt");
        assert_eq!(s.awaiting_prompt(), None);
    }

    #[test]
    fn font_reset_uses_initial_surface_size_and_preserves_committed_text() {
        let mut s = TerminalSurface::new(
            SessionOptions {
                cols: 20,
                rows: 4,
                cell_w: Some(7.2),
                cell_h: Some(14.4),
                ..SessionOptions::default()
            },
            SurfaceConfig {
                font_size: 17.5,
                ..SurfaceConfig::default()
            },
            &FontSet::default(),
            FontKind::Mono,
        )
        .expect("surface");
        let mut input = Input::default();
        input.shortcuts.push(Shortcut::command('='));
        input.text = "typed once".into();
        s.feed_input(&input).expect("font and text");
        assert_eq!(s.font_size(), 18.5);
        let (actions, _) = s.take_host_output();
        let bytes: Vec<u8> = actions
            .iter()
            .filter_map(|a| match a {
                HostAction::Input { bytes } => Some(bytes.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(bytes, b"typed once");
        input.text.clear();
        input.shortcuts = vec![Shortcut::command('0')];
        s.feed_input(&input).expect("reset");
        assert_eq!(s.font_size(), 17.5);
    }

    #[test]
    fn font_shortcuts_share_copy_paste_skip_path() {
        let mut s = measured();
        let paste = Shortcut::command('v');
        let mut input = Input::default();
        input.shortcuts = vec![paste, Shortcut::command('=')];
        input.text = "paste is owned by attach".into();
        s.feed_keys(&input, &paste).expect("skip paste chord");
        assert_eq!(s.font_size(), 14.0);
        let (actions, _) = s.take_host_output();
        assert!(!actions
            .iter()
            .any(|a| matches!(a, HostAction::Input { .. })));
    }

    #[test]
    fn search_counts_matches_and_clear_resets() {
        let mut s = measured();
        s.write(b"alpha beta alpha\n").expect("write");
        s.tick_frame(0.0).expect("tick");
        // Find-bar contract (issue #1243): count comes back for the
        // bar's counter; step selects a match; "" clears highlights.
        assert_eq!(s.search("alpha").expect("search"), 2);
        s.search_step("newer").expect("step newer");
        s.search_step("older").expect("step older");
        s.clear_search().expect("clear");
        assert_eq!(s.search("").expect("empty query"), 0);
        assert_eq!(s.search("alpha").expect("re-search"), 2);
    }

    // ---- issue #1636 audit: per-paint scroll consistency --------------------
    //
    // `pane.scroll_changed` (a `pane.get` poll on the events connection)
    // and the attach `Terminal` frames have no transport ordering, and
    // frames carry no scroll identity. The surface therefore keeps two
    // metric sets: `host_scroll` (reported — scrollbar/requests only)
    // and `frame_scroll` (content-verified — every display, pointer and
    // copy consumer). These tests drive the REAL renderer: every
    // assertion reads the `SceneFrame` the painter would draw, so a
    // regression that pairs new characters with a stale selection wash
    // fails here even when the core-level state looks right.

    /// 20x6 snapshot-attach surface (engine scrollback = 0, the attach
    /// stream's contract) measured to a real cell grid.
    fn scroll_surface() -> TerminalSurface {
        let mut s = TerminalSurface::new(
            SessionOptions {
                cols: 20,
                rows: 6,
                scrollback_lines: Some(0),
                ..SessionOptions::default()
            },
            SurfaceConfig::default(),
            &FontSet::default(),
            FontKind::Mono,
        )
        .expect("surface");
        s.measure_host(MeasureInput {
            host_width: 144.0,
            host_height: 86.4,
            advance: 7.2,
            probe_line_height: 14.4,
            dpr: 1.0,
        })
        .expect("measure");
        s
    }

    fn snap_rows(s: &mut TerminalSurface, rows: &[&str]) {
        let mut data = b"\x1b[2J\x1b[H".to_vec();
        data.extend(rows.join("\r\n").as_bytes());
        s.write(&data).expect("snapshot write");
    }

    fn host_scroll(offset: i64, max: i64) -> HostScrollInfo {
        HostScrollInfo {
            offset_from_bottom: offset,
            max_offset_from_bottom: max,
            viewport_rows: 6,
        }
    }

    /// Viewport rows carrying the selection wash in the last painted
    /// frame — the selection colour is the scene default (the surface
    /// never sets `options.selection`), one `FillRect` per covered row.
    pub(crate) fn wash_rows(s: &TerminalSurface) -> Vec<u16> {
        const CELL_H: f64 = 14.4;
        let mut rows: Vec<u16> = s
            .frame
            .overlay
            .iter()
            .filter_map(|op| match op {
                terminal_render::PaintOp::FillRect { rect, color, .. }
                    if color == "rgba(120,160,255,0.28)" =>
                {
                    Some((rect.y / CELL_H).round() as u16)
                }
                _ => None,
            })
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    /// `(engine row, text)` for the rows the painter would draw —
    /// snapshot engines keep engine rows == viewport rows.
    fn painted_rows(s: &TerminalSurface) -> Vec<(u16, String)> {
        s.visible_rows()
    }

    /// Drag-select viewport rows 1..=3 full width, then settle the
    /// selection fx so the wash paints at full alpha.
    fn select_viewport_rows_1_to_3(s: &mut TerminalSurface) {
        let rect = SurfaceRect {
            left: 0.0,
            top: 0.0,
        };
        let mut p = PointerInput {
            button: 0,
            shift_key: false,
            ctrl_key: false,
            alt_key: false,
            client_x: 5.0,
            client_y: 21.0,
            at: 2000.0,
        };
        s.pointer_down(p, rect).expect("pointer down");
        p.client_x = 140.0;
        p.client_y = 50.0;
        p.at = 2050.0;
        s.pointer_move(p, rect).expect("pointer move");
        p.at = 2100.0;
        s.pointer_up(p, rect).expect("pointer up");
        s.tick_frame(0.0).expect("tick");
        s.tick_frame(3000.0).expect("settle fx");
    }

    #[test]
    fn scroll_notifications_paint_consistent_selection_both_orderings() {
        let mut s = scroll_surface();
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);
        s.host_scroll_changed(host_scroll(0, 4)).expect("arm");
        // quiet frames accumulate the content anchors binding
        // verification needs (issue #1636 audit)
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);

        // select l5..l7 — viewport rows 1..3, logical rows 5..7
        select_viewport_rows_1_to_3(&mut s);
        assert_eq!(s.get_selection_text().expect("copy"), "l5\nl6\nl7");
        assert_eq!(wash_rows(&s), vec![1, 2, 3]);

        // --- report-first ordering: the poll lands while the old
        // viewport frame is still the painted truth ---
        s.host_scroll_changed(host_scroll(4, 4)).expect("report up");
        s.tick_frame(3100.0).expect("tick");
        // the confirmed binding still describes the painted content:
        // the wash must stay on rows 1..3 over l5..l7, never jump to a
        // window the engine has not received yet
        assert_eq!(wash_rows(&s), vec![1, 2, 3]);
        let painted = painted_rows(&s);
        assert_eq!(painted[1].1.trim_end(), "l5");
        assert_eq!(painted[2].1.trim_end(), "l6");
        assert_eq!(painted[3].1.trim_end(), "l7");
        assert_eq!(s.get_selection_text().expect("copy"), "l5\nl6\nl7");

        // the scrolled frame lands: content verifies the candidate and
        // the binding moves — only l5 of the selection stays visible,
        // washed on the bottom row over the l5 the painter draws there
        snap_rows(&mut s, &["l0", "l1", "l2", "l3", "l4", "l5"]);
        s.tick_frame(3200.0).expect("tick");
        assert_eq!(wash_rows(&s), vec![5]);
        let painted = painted_rows(&s);
        assert_eq!(painted[5].1.trim_end(), "l5");
        // copy still reports the kept selection's full text
        assert_eq!(s.get_selection_text().expect("copy"), "l5\nl6\nl7");

        // --- frame-first ordering: the dominant transport order —
        // the new viewport lands while the report is still in flight ---
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);
        s.tick_frame(3300.0).expect("tick");
        // content moved off the confirmed window: overlays suppress so
        // NO paint pairs the new characters with a stale wash — the
        // selection itself is kept, only its projection is hidden
        assert!(
            wash_rows(&s).is_empty(),
            "stale wash painted over unverified content: {:?}",
            wash_rows(&s)
        );
        assert!(s.selection_range().is_some(), "selection was dropped");
        assert_eq!(s.get_selection_text().expect("copy"), "");

        // the report arrives: content verifies the candidate window,
        // the binding moves and the kept selection repaints on the
        // same logical rows it always covered
        s.host_scroll_changed(host_scroll(0, 4)).expect("report down");
        s.tick_frame(3400.0).expect("tick");
        assert_eq!(wash_rows(&s), vec![1, 2, 3]);
        let painted = painted_rows(&s);
        assert_eq!(painted[1].1.trim_end(), "l5");
        assert_eq!(painted[2].1.trim_end(), "l6");
        assert_eq!(painted[3].1.trim_end(), "l7");
        assert_eq!(s.get_selection_text().expect("copy"), "l5\nl6\nl7");

        // --- idle no-write stretch: with no further frames or reports
        // the painted selection must not drift ---
        for i in 0..30 {
            s.tick_frame(3500.0 + i as f64 * 16.0).expect("idle tick");
        }
        assert_eq!(wash_rows(&s), vec![1, 2, 3]);
        assert_eq!(s.get_selection_text().expect("copy"), "l5\nl6\nl7");
    }

    #[test]
    fn suppression_timeout_never_repaints_unverified_selection() {
        // issue #1636 audit (RC.5): the frame-first frame suppresses the
        // wash; if the report and further frames never arrive, crossing
        // the suppression deadline must not restore the selection —
        // tick count is not row-identity evidence, so no paint may pair
        // the drifted characters with the kept selection's rows. The
        // delayed report then verifies and restores it verbatim.
        let mut s = scroll_surface();
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);
        s.host_scroll_changed(host_scroll(0, 4)).expect("arm");
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);
        snap_rows(&mut s, &["l4", "l5", "l6", "l7", "l8", "l9"]);

        select_viewport_rows_1_to_3(&mut s);
        assert_eq!(s.get_selection_text().expect("copy"), "l5\nl6\nl7");
        assert_eq!(wash_rows(&s), vec![1, 2, 3]);

        // frame first, report never arrives: the wash hides at once
        snap_rows(&mut s, &["l0", "l1", "l2", "l3", "l4", "l5"]);
        s.tick_frame(4000.0).expect("tick");
        assert!(wash_rows(&s).is_empty());
        assert_eq!(s.get_selection_text().expect("copy"), "");

        // cross the suppression deadline with no report and no writes —
        // every painted frame must stay free of the selection wash and
        // copy must keep reporting nothing rather than wrong rows
        for i in 0..80 {
            s.tick_frame(4100.0 + i as f64 * 16.0).expect("timeout tick");
            assert!(
                wash_rows(&s).is_empty(),
                "unverified wash repainted at tick {}: {:?}",
                i,
                wash_rows(&s)
            );
        }
        assert!(s.selection_range().is_some(), "selection was dropped");
        assert_eq!(s.get_selection_text().expect("copy"), "");

        // the delayed report arrives: content already sits on its
        // window, so the verified bind restores wash and copy verbatim
        s.host_scroll_changed(host_scroll(4, 4)).expect("late report");
        s.tick_frame(5500.0).expect("tick");
        assert_eq!(wash_rows(&s), vec![5]);
        assert_eq!(s.get_selection_text().expect("copy"), "l5\nl6\nl7");
    }
}
