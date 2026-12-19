//! [`TerminalSurface`] — the runtime-independent model behind
//! [`crate::view::TerminalView`]: `SurfaceCore` state machine +
//! `GhosttyScene` paint scene sharing one engine session, with every
//! `SurfaceEffect` already translated into scene mutations and
//! [`HostAction`]/[`HostRequest`]s the GPUI host dispatches.
//!
//! Ownership: the scene lives in `Arc<Mutex<GhosttyScene<M>>>` — the
//! exact shape [`terminal_render::memory_host::scene_probe`] /
//! `scene_shedder` take, so memory-budget registration is a clone away.
//! [`SceneProvider`] vends `&mut GhosttySession` through that mutex via
//! the [`SessionProvider::with_session`] closure (a `&mut` cannot
//! escape a lock guard).

use std::sync::{Arc, Mutex};

use terminal_core::{GhosttySession, SessionOptions};
use terminal_render::data_plane::TerminalDataPlane;
use terminal_render::history::{HistoryReadFormat, TerminalHistoryPage};
use terminal_render::memory_host::MemoryHost;
use terminal_render::viewport::HostScrollInfo as ViewportScrollInfo;
use terminal_render::{
    data_plane::ContentGeometry, GhosttyScene, GhosttySceneOptions, SceneBackgroundImage,
    ScrollbackOverlay, TextMetrics,
};
use terminal_surface::scrollback_mode::CopyKey;
use terminal_surface::{
    CoreResult, HostScrollInfo, KeyInput, MeasureInput, PointerInput, ScrollbackSnapshotJson,
    SessionProvider, SurfaceColors, SurfaceCore, SurfaceEffect, SurfaceRect, WheelInput,
};

use crate::effects::{apply_core_result, FxKind, FxPlayer, FxRequest, HostAction, HostRequest};
use crate::painter::{FrameCache, GpuiImageResolver};

/// Session provider vending `&mut GhosttySession` out of the shared
/// scene — what lets `SurfaceCore` and `GhosttyScene` own the same
/// engine (issue #620).
pub struct SceneProvider<M: TextMetrics> {
    pub scene: Arc<Mutex<GhosttyScene<M>>>,
}

impl<M: TextMetrics> SessionProvider for SceneProvider<M> {
    fn with_session<T>(&mut self, f: impl FnOnce(&mut GhosttySession) -> T) -> T {
        let mut guard = self.scene.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.session())
    }
}

/// Default 16-slot ANSI ramp — `FALLBACK_ANSI` from `src/lib/prefs/theme.ts`
/// (the xterm.js hues the TS surface falls back to without Ghostty
/// sync). Dark-background tuned, same as the TS default.
const DEFAULT_ANSI: [&str; 16] = [
    "#2e3436", "#cc0000", "#4e9a06", "#c4a000", "#3465a4", "#75507b", "#06989a", "#d3d7cf",
    "#555753", "#ef2929", "#8ae234", "#fce94f", "#729fcf", "#ad7fa8", "#34e2e2", "#eeeeec",
];

/// Construction parameters — the TS `GhosttySurfaceOptions` minus the
/// DOM callbacks (those are [`HostAction`]s here).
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
    /// (issue #1255); native builds use `cfg!` like ui-cpui
    pub is_mac: bool,
    /// data-plane identity for [`TerminalDataPlane`] / history pages
    pub terminal_id: String,
}

impl Default for SurfaceConfig {
    fn default() -> Self {
        Self {
            colors: SurfaceColors {
                foreground: "#eeeeee".into(),
                background: "#101010".into(),
                cursor: "#ffcc00".into(),
                cursor_text: None,
                // The xterm.js default hues — `FALLBACK_ANSI` in
                // src/lib/prefs/theme.ts — so a host that never sets colors
                // still gets a real 16-color ramp, not 16 blacks
                // (issue #644). Palette-driven hosts override via
                // `SurfaceConfig::colors` / `set_colors`.
                ansi: DEFAULT_ANSI.iter().map(|c| c.to_string()).collect(),
            },
            font_family: terminal_surface::default_font_family().into(),
            font_size: 12.0,
            line_height: None,
            read_only: false,
            has_on_mouse: false,
            has_on_wheel: false,
            is_mac: cfg!(target_os = "macos"),
            terminal_id: "terminal".into(),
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
            keybinds_leg: "herdr-ui",
            keybinds: keybinds::effective().clone(),
        }
    }
}

/// The mounted terminal surface: state machine + paint cache + host
/// queues. Every public method mirrors a `SurfaceCore` op; results are
/// `Err` only on engine/scene failure (the core reports those as
/// `Dead` host actions, not errors).
pub struct TerminalSurface<M: TextMetrics> {
    /// shared with the memory host's probes and the view's image fetch
    pub scene: Arc<Mutex<GhosttyScene<M>>>,
    core: SurfaceCore<SceneProvider<M>>,
    frame_cache: FrameCache,
    fx_player: FxPlayer,
    images: Arc<Mutex<GpuiImageResolver>>,
    pending_actions: Vec<HostAction>,
    pending_requests: Vec<HostRequest>,
    /// last metrics the core emitted — feeds ContentGeometry + paint
    last_metrics: Option<terminal_surface::MetricsJson>,
    /// (w, h, dpr, font) the grid was last measured under — identical
    /// host sizes skip `measure` entirely (it rebuilds the frame)
    measured_key: Option<(u64, u64, u64, String, u64)>,
    /// monotonic ms clock the host feeds via `tick_frame`
    now_ms: f64,
    /// The live screen's own "press a key" prompt, when the bottom
    /// rows show one (issue #686 — the `awaitingInput.ts` port). The
    /// view paints it as an advisory badge; refreshed after every
    /// attach `write` and grid `measure`, exactly like the TS host's
    /// per-attach-frame `refreshAwaiting`.
    awaiting_prompt: Option<String>,
    /// Cell columns the engine grid currently has — `SessionOptions`
    /// cols until the first `measure` reports real metrics. Feeds the
    /// awaiting-input range so detection works before first paint.
    grid_cols: u32,
    // ---- C3/C4 data plane (optional; interim path uses core scroll) ----
    data_plane: Option<TerminalDataPlane>,
    client_id: Option<u64>,
    geometry: Option<ContentGeometry>,
    terminal_id: String,
}

impl<M: TextMetrics + 'static> TerminalSurface<M> {
    /// Build session + scene + core around `metrics` (the
    /// [`crate::GpuiTextMetrics`] in the GPUI view, a fixed stub in
    /// tests).
    pub fn new(options: SessionOptions, metrics: M, config: SurfaceConfig) -> Result<Self, String> {
        let initial_cols = u32::from(options.cols);
        let session = GhosttySession::new(options)?;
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
        let scene = Arc::new(Mutex::new(GhosttyScene::new(
            session,
            scene_options,
            metrics,
        )));
        let provider = SceneProvider {
            scene: Arc::clone(&scene),
        };
        let core = SurfaceCore::new(provider, terminal_surface::SurfaceParams::from(&config));
        Ok(Self {
            scene,
            core,
            frame_cache: FrameCache::new(),
            fx_player: FxPlayer::new(),
            images: Arc::new(Mutex::new(GpuiImageResolver::new())),
            pending_actions: Vec::new(),
            pending_requests: Vec::new(),
            last_metrics: None,
            measured_key: None,
            now_ms: 0.0,
            awaiting_prompt: None,
            grid_cols: initial_cols,
            data_plane: None,
            client_id: None,
            geometry: None,
            terminal_id: config.terminal_id.clone(),
        })
    }

    // ---- effect pipeline -------------------------------------------------

    /// Apply a `CoreResult`: scene mutations inline, host-bound effects
    /// queued for [`Self::take_host_output`], fx requests into the player.
    fn apply(&mut self, result: CoreResult) -> Result<(), String> {
        // TS `stopSelectionFx` triggers: a full repaint or a metrics/
        // font/theme change invalidates the fx's anchors (issue #441)
        for e in &result.effects {
            match e {
                SurfaceEffect::RenderInvalidate
                | SurfaceEffect::RenderSetMetrics { .. }
                | SurfaceEffect::RenderSetFont { .. }
                | SurfaceEffect::RenderSetColors { .. } => self.fx_player.stop(),
                _ => {}
            }
        }
        for e in &result.effects {
            if let SurfaceEffect::RenderSetMetrics { metrics } = e {
                self.last_metrics = Some(metrics.clone());
                self.grid_cols = metrics.cols;
                self.frame_cache
                    .set_cell_metrics(metrics.cell_h, metrics.cell_w, metrics.cols);
            }
        }
        let mut fx = Vec::new();
        apply_core_result(
            &self.scene,
            &result,
            &mut self.frame_cache,
            &mut self.pending_actions,
            &mut self.pending_requests,
            &mut fx,
        )?;
        // Repaint requests are idempotent — collapse consecutive
        // `ScheduleFrame`s so a burst of attach bytes between renders
        // queues one notify, not one per `write` (issue #688).
        let mut last_was_schedule = false;
        self.pending_actions.retain(|a| {
            let is_schedule = matches!(a, HostAction::ScheduleFrame);
            let keep = !(is_schedule && last_was_schedule);
            last_was_schedule = is_schedule;
            keep
        });
        let now = self.now_ms;
        for request in fx {
            if let FxRequest {
                kind: FxKind::Cancel,
                ..
            } = request
            {
                self.fx_player.stop();
            } else {
                self.fx_player.begin(request, now);
            }
        }
        Ok(())
    }

    /// Drain everything the host must act on since the last call —
    /// input bytes, mouse/wheel/scroll/resize/selection reports, IME
    /// and focus requests.
    pub fn take_host_output(&mut self) -> (Vec<HostAction>, Vec<HostRequest>) {
        (
            std::mem::take(&mut self.pending_actions),
            std::mem::take(&mut self.pending_requests),
        )
    }

    /// The merged paint cache the GPUI canvas draws.
    pub fn frame_cache(&self) -> &FrameCache {
        &self.frame_cache
    }

    /// The decoded-image resolver (kitty + background) the painter
    /// uses — shared so the memory shedder reaches the same caches.
    pub fn images(&self) -> Arc<Mutex<GpuiImageResolver>> {
        Arc::clone(&self.images)
    }

    /// Engine session access for host-side needs the core doesn't
    /// expose (kitty `image_pixels` fetch, diagnostics).
    pub fn with_session<T>(&mut self, f: impl FnOnce(&mut GhosttySession) -> T) -> T {
        self.core.with_engine(f)
    }

    /// The text currently rendered in the viewport — one line per
    /// screen row, read from the same row cache the painter uses
    /// (issue #705). `collect` refreshes dirty rows first so the answer
    /// reflects the newest attach output, not the last painted frame.
    /// Returns an empty string before the first measure.
    pub fn visible_text(&mut self) -> String {
        let mut scene = match self.scene.lock() {
            Ok(g) => g,
            Err(_) => return String::new(),
        };
        let _ = scene.collect();
        scene.visible_text()
    }

    /// Styled visible rows — the same cache `visible_text` reads, but
    /// each run keeps resolved colours/flags for parity probes that
    /// verify truecolor, not just glyphs (issue #640).
    pub fn visible_runs(&mut self) -> Vec<(u16, Vec<terminal_core::GhosttyRun>)> {
        let mut scene = match self.scene.lock() {
            Ok(g) => g,
            Err(_) => return Vec::new(),
        };
        let _ = scene.collect();
        scene.visible_runs()
    }

    /// One painted frame: advance the selection fx, run the core tick
    /// (hover/drag flush, cursor phase, collect+render effects). Call
    /// once per GPUI frame from the canvas prepaint.
    pub fn tick_frame(&mut self, now_ms: f64) -> Result<(), String> {
        self.now_ms = now_ms;
        let fx = self.fx_player.selection_fx(now_ms);
        {
            let mut scene = self
                .scene
                .lock()
                .map_err(|_| "scene mutex poisoned".to_string())?;
            scene.set_selection_fx(fx);
        }
        // `tick_at` carries the frame clock so edge auto-scroll's rate
        // is refresh-rate independent (issue #1603).
        let result = self.core.tick_at(now_ms);
        self.apply(result)?;
        if self.core.scrollback_active() {
            // per-frame reconcile (non-key updates: output, wheel,
            // resize) + overlay refresh — the TS `refreshAwaiting`
            // copy-mode path (issue #1265)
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
        if let Ok(mut scene) = self.scene.lock() {
            scene.set_scrollback_overlay(overlay);
        }
    }

    /// Host-initiated copy-success fx — the TS host calls
    /// `beginSelectionFx("copy")` after writing the clipboard (the core
    /// never emits `copy` itself).
    pub fn play_copy_fx(&mut self) {
        self.fx_player.begin(
            FxRequest {
                kind: FxKind::Copy,
                range: None,
            },
            self.now_ms,
        );
    }

    // ---- core op wrappers -------------------------------------------------

    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let r = self.core.write(data);
        let out = self.apply(r);
        // The TS host re-reads the screen's bottom rows after every
        // attach frame (`refreshAwaiting`, issue #651): the engine
        // parses synchronously inside `write`, so the check always
        // sees the newest screen and clears on the next redraw.
        self.refresh_awaiting_prompt();
        out
    }

    pub fn measure_host(
        &mut self,
        host_width: f64,
        host_height: f64,
        advance: f64,
        probe_line_height: f64,
        dpr: f64,
    ) -> Result<(), String> {
        let r = self.core.measure(MeasureInput {
            host_width,
            host_height,
            advance,
            probe_line_height,
            dpr,
        });
        let out = self.apply(r);
        // A reflow (resize) moves the prompt rows — re-check like the
        // TS host does on the next attach frame.
        self.refresh_awaiting_prompt();
        out
    }

    /// `measure_host` guarded by a (size, dpr, font) key — the per-frame
    /// canvas prepaint calls this every paint; identical inputs return
    /// `Ok(false)` without touching the core (a measure rebuilds the
    /// whole frame).
    pub fn measure_host_if_changed(
        &mut self,
        host_width: f64,
        host_height: f64,
        advance: f64,
        probe_line_height: f64,
        dpr: f64,
    ) -> Result<bool, String> {
        let key = (
            host_width.to_bits(),
            host_height.to_bits(),
            dpr.to_bits(),
            self.core.font_family().to_string(),
            self.core.font_size().to_bits(),
        );
        if self.measured_key.as_ref() == Some(&key) {
            return Ok(false);
        }
        self.measured_key = Some(key);
        self.measure_host(host_width, host_height, advance, probe_line_height, dpr)?;
        Ok(true)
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

    // ---- scrollback copy mode (issue #1265) --------------------------------

    /// Whether copy mode is active — the view routes every key to
    /// [`Self::scrollback_key`] while true (herdr modal contract).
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

    /// Route one copy-mode key; effects (scroll, yank, exit) are already
    /// translated by the core — yank surfaces as `HostAction::CopyText`.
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

    /// Interim path: the host's authoritative scroll report (herdr
    /// `pane.scroll_changed`) — the core projects it via
    /// `RenderSetViewportShift`.
    pub fn host_scroll_changed(&mut self, info: HostScrollInfo) -> Result<(), String> {
        let r = self.core.host_scroll_changed(info);
        self.apply(r)
    }

    /// Cell under a client point — returns the core's JSON value.
    pub fn cell_at_client_point(
        &mut self,
        client_x: f64,
        client_y: f64,
        rect: SurfaceRect,
    ) -> Result<serde_json::Value, String> {
        let r = self.core.cell_at_client_point(client_x, client_y, rect);
        let value = r.value.clone();
        self.apply(r)?;
        Ok(value)
    }

    /// Typed viewport cell under a client point — the coordinate space
    /// `pane.link.*` RPCs address (issue #751). Pure query, no effects.
    pub fn viewport_cell_at_client_point(
        &self,
        client_x: f64,
        client_y: f64,
        rect: SurfaceRect,
    ) -> Option<(i64, i64)> {
        self.core.viewport_cell_at_client_point(client_x, client_y, rect)
    }

    /// The OSC 8 hyperlink URI under a visible-viewport cell — the
    /// local engine's own refs; `pane.link.resolve` excludes OSC 8 by
    /// design (issue #1374). Returns the core's JSON value (string or
    /// null).
    pub fn hyperlink_uri_at_viewport(
        &mut self,
        col: i64,
        row: i64,
    ) -> Result<serde_json::Value, String> {
        let r = self.core.hyperlink_uri_at_viewport(col, row);
        let value = r.value.clone();
        self.apply(r)?;
        Ok(value)
    }

    /// Install `pane.link.resolve` regions — `[]` clears the hover
    /// affordance (issue #751).
    pub fn set_link_regions(
        &mut self,
        regions: Vec<terminal_surface::LinkRegion>,
    ) -> Result<(), String> {
        let r = self.core.set_link_regions(regions);
        self.apply(r)
    }

    /// Whether resolved link regions are installed — drives the
    /// pointer cursor (the TS `is-link` class).
    pub fn link_hover_active(&self) -> bool {
        self.core.link_hover_active()
    }

    /// Install the host's OSC 8 hover verdict — the local engine's
    /// hyperlink refs stand in for `pane.link.resolve` regions, which
    /// exclude OSC 8 by design (issue #1374). Returns whether the
    /// flag changed.
    pub fn set_link_hover_local(&mut self, on: bool) -> Result<bool, String> {
        let r = self.core.set_link_hover_local(on);
        let changed = r.value.as_bool().unwrap_or(false);
        self.apply(r)?;
        Ok(changed)
    }

    /// A link press is mid-gesture — the view routes an
    /// out-of-bounds release into `pointer_up` so it can end cleanly.
    pub fn link_gesture_pending(&self) -> bool {
        self.core.link_gesture_pending()
    }

    /// Find matches of `needle`; an empty needle clears them. Returns
    /// the match count for the host's find bar (issue #750) — the core
    /// reports every match across screen + history, newest first, the
    /// same set the TS `surface.search(needle).length` counted.
    pub fn search(&mut self, needle: &str) -> Result<usize, String> {
        let r = self.core.search(needle);
        let count = r.value.as_array().map_or(0, |a| a.len());
        self.apply(r)?;
        Ok(count)
    }

    /// Select the next/previous match — returns whether a match was
    /// selected (the core reports `null` when the searcher has none).
    pub fn search_step(&mut self, toward: &str) -> Result<bool, String> {
        let r = self.core.search_step(toward);
        let matched = !r.value.is_null();
        self.apply(r)?;
        Ok(matched)
    }

    pub fn set_colors(&mut self, colors: SurfaceColors) -> Result<(), String> {
        let r = self.core.set_colors(colors);
        self.apply(r)
    }

    pub fn set_background_opacity(&mut self, alpha: f64) -> Result<(), String> {
        let r = self.core.set_background_opacity(alpha);
        self.apply(r)
    }

    /// `background-image` placement spec — the TS `setBackgroundImage`
    /// bypasses the core and hits the renderer directly (issue #807);
    /// the decoded pixels arrive separately through
    /// [`Self::images`] (`GpuiImageResolver::set_background`). `None`
    /// clears the image and falls back to the plain background.
    pub fn set_background_image(
        &mut self,
        spec: Option<SceneBackgroundImage>,
    ) -> Result<(), String> {
        {
            let mut scene = self
                .scene
                .lock()
                .map_err(|_| "scene mutex poisoned".to_string())?;
            scene.set_background_image(spec);
        }
        self.pending_actions.push(HostAction::ScheduleFrame);
        Ok(())
    }

    pub fn set_read_only(&mut self, read_only: bool) -> Result<(), String> {
        let r = self.core.set_read_only(read_only);
        self.apply(r)
    }

    pub fn set_font(
        &mut self,
        font_family: Option<String>,
        font_size: Option<f64>,
        line_height: Option<Option<f64>>,
    ) -> Result<(), String> {
        let r = self.core.set_font(font_family, font_size, line_height);
        // font is part of the measure key — force a re-measure next frame
        self.measured_key = None;
        self.apply(r)
    }

    /// Live scrollback-line cap — `GhosttySession::set_scrollback`
    /// passthrough so the settings surface can apply
    /// `scrollbackLines` to already-mounted panes (issue #657; TS
    /// applies it live too via the surface's scrollback setter).
    pub fn set_scrollback(&mut self, lines: u32) -> Result<(), String> {
        self.with_session(|s| s.set_scrollback(lines))
    }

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
        let r = self
            .core
            .set_keyboard_protocol(flags, modify_other_keys_level);
        self.apply(r)
    }

    pub fn blink_toggle(&mut self) -> Result<(), String> {
        let r = self.core.blink_toggle();
        self.apply(r)
    }

    pub fn report_focus(&mut self, focused: bool) -> Result<(), String> {
        let r = self.core.report_focus(focused);
        self.apply(r)
    }

    pub fn composition_start(&mut self) -> Result<(), String> {
        let r = self.core.composition_start();
        self.apply(r)
    }

    pub fn composition_end(&mut self, data: &str) -> Result<(), String> {
        let r = self.core.composition_end(data);
        self.apply(r)
    }

    pub fn before_input_insert_text(
        &mut self,
        data: &str,
        is_composing: bool,
    ) -> Result<(), String> {
        let r = self.core.before_input_insert_text(data, is_composing);
        self.apply(r)
    }

    pub fn key_down(&mut self, input: &KeyInput) -> Result<(), String> {
        let r = self.core.key_down(input);
        self.apply(r)
    }

    pub fn key_up(&mut self, input: &KeyInput) -> Result<(), String> {
        let r = self.core.key_up(input);
        self.apply(r)
    }

    pub fn paste(&mut self, text: &str) -> Result<(), String> {
        let r = self.core.paste(text);
        self.apply(r)
    }

    pub fn pointer_down(&mut self, input: &PointerInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.pointer_down(input, rect);
        self.apply(r)
    }

    pub fn pointer_move(&mut self, input: &PointerInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.pointer_move(input, rect);
        self.apply(r)
    }

    pub fn pointer_up(&mut self, input: &PointerInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.pointer_up(input, rect);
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

    pub fn wheel(&mut self, input: &WheelInput, rect: SurfaceRect) -> Result<(), String> {
        let r = self.core.wheel(input, rect);
        self.apply(r)
    }

    /// Selection text for the host clipboard decision — returns the
    /// core's JSON value plus queues `SelectionChange`.
    pub fn get_selection_text(&mut self) -> Result<serde_json::Value, String> {
        let r = self.core.get_selection_text();
        let value = r.value.clone();
        self.apply(r)?;
        Ok(value)
    }

    pub fn clear_selection(&mut self) -> Result<(), String> {
        let r = self.core.clear_selection();
        self.apply(r)
    }

    pub fn dispose(&mut self) -> Result<(), String> {
        // Release the C3/C4 data plane with the surface: the viewport
        // client detaches (its scroll offset must not leak to the next
        // client, §C5.5) and the page store is dropped — with no
        // consumers there is nothing to retain (issue #688; the plane
        // previously outlived `dispose` until the last `Rc` did).
        self.detach_viewport_client();
        if let Some(plane) = self.data_plane.as_mut() {
            plane.dispose();
        }
        let r = self.core.dispose();
        self.awaiting_prompt = None;
        self.apply(r)
    }

    /// The live screen's input-wait prompt (the screen's own words),
    /// or `None` — drives the view's advisory badge (issue #686).
    pub fn awaiting_prompt(&self) -> Option<&str> {
        self.awaiting_prompt.as_deref()
    }

    /// Current surface colors — the badge chrome matches the
    /// terminal's palette.
    pub fn colors(&self) -> &SurfaceColors {
        self.core.colors()
    }

    /// Re-read the screen's bottom rows for an input-wait prompt —
    /// `awaitingInput(session, cols)` over the shared engine. Engine
    /// errors map to `None` here (a dead engine is reported through
    /// the normal `Dead` host-action path, never a badge).
    fn refresh_awaiting_prompt(&mut self) {
        if self.core.is_dead() || self.core.is_disposed() {
            self.awaiting_prompt = None;
            return;
        }
        let cols = self.grid_cols.min(u16::MAX as u32) as u16;
        self.awaiting_prompt = self
            .with_session(|s| terminal_core::awaiting_input::awaiting_input(s, cols).unwrap_or(None));
    }

    pub fn is_dead(&self) -> bool {
        self.core.is_dead()
    }

    pub fn is_disposed(&self) -> bool {
        self.core.is_disposed()
    }

    pub fn composition_active(&self) -> bool {
        self.core.composition_active()
    }

    /// Current draw font — the view's text probes measure under it.
    pub fn font_family(&self) -> &str {
        self.core.font_family()
    }

    pub fn font_size(&self) -> f64 {
        self.core.font_size()
    }

    /// Current cell grid once `measure_host` has run.
    pub fn metrics(&self) -> Option<terminal_surface::SurfaceMetrics> {
        self.core.metrics()
    }

    pub fn selection_range(&self) -> Option<terminal_core::ScreenRange> {
        self.core.selection_range()
    }

    // ---- C3/C4 data plane ---------------------------------------------------

    /// Attach this surface as `client_id` on its [`TerminalDataPlane`],
    /// creating the plane on first use. Returns the attach result.
    pub fn attach_viewport_client(&mut self, client_id: u64) -> bool {
        if self.data_plane.is_none() {
            self.data_plane = Some(TerminalDataPlane::new(self.terminal_id.clone()));
        }
        let plane = self.data_plane.as_mut().unwrap();
        if !plane.attach_client(client_id) {
            return false;
        }
        self.client_id = Some(client_id);
        true
    }

    /// Detach the client (C5.5 — scroll offsets don't leak to the next
    /// client on the connection).
    pub fn detach_viewport_client(&mut self) {
        if let (Some(plane), Some(client)) = (self.data_plane.as_mut(), self.client_id.take()) {
            plane.detach_client(client);
        }
    }

    /// Refresh the retained-content geometry from the engine — call
    /// after attach and whenever scrollback may have changed.
    pub fn sync_content_geometry(&mut self) -> Result<(), String> {
        let screen_rows = self.last_metrics.as_ref().map(|m| m.rows).unwrap_or(0);
        let scrollback =
            self.with_session(|s| s.history().map(|h| h.scrollback as u64).unwrap_or(0));
        self.geometry = Some(ContentGeometry {
            scrollback_lines: scrollback,
            screen_rows,
        });
        Ok(())
    }

    /// A client-scoped scroll intent (C4): queues on the client's
    /// [`viewport::ClientViewport`], emits `ScrollViewport` for the host
    /// to forward as `AttachScrollViewport`, and plans the history pages
    /// the new window needs (C3 — fetches only, never unbounded
    /// retention). Falls back to the engine scroll when no data-plane
    /// client is attached.
    pub fn client_scroll_by(&mut self, lines: i64) -> Result<(), String> {
        let (plane, client, geometry) = match (&mut self.data_plane, self.client_id, self.geometry)
        {
            (Some(p), Some(c), Some(g)) => (p, c, g),
            _ => {
                let r = self.core.scroll_by(lines);
                return self.apply(r);
            }
        };
        if let Some(offset) = plane.scroll_client(client, lines) {
            self.pending_actions.push(HostAction::ScrollViewport {
                offset_from_bottom: offset,
            });
            if let Some(plan) =
                plane.plan_history_delivery(client, geometry, HistoryReadFormat::Ansi)
            {
                for fetch in plan.fetches {
                    self.pending_actions.push(HostAction::HistoryFetch {
                        anchor: fetch.anchor,
                        rows: fetch.rows,
                        format: fetch.format,
                    });
                }
            }
        }
        Ok(())
    }

    /// An authoritative per-client scroll report (C4) — feeds
    /// [`viewport::ClientViewport::apply_host_scroll`] and projects the
    /// resulting shift into the scene. Stored selection/highlight
    /// coordinates are dropped when the report invalidates them.
    pub fn viewport_host_scroll(&mut self, info: ViewportScrollInfo) -> Result<(), String> {
        let Some(client) = self.client_id else {
            return Ok(());
        };
        let Some(plane) = self.data_plane.as_mut() else {
            return Ok(());
        };
        let Some(update) = plane.apply_host_scroll(client, info) else {
            return Ok(());
        };
        if update.invalidated {
            let r = self.core.clear_selection();
            self.apply(r)?;
        }
        if update.shift_changed || update.invalidated {
            let mut scene = self
                .scene
                .lock()
                .map_err(|_| "scene mutex poisoned".to_string())?;
            scene.set_viewport_shift(update.shift);
            scene.invalidate();
        }
        Ok(())
    }

    /// Insert a fetched history page into the plane's bounded store
    /// (C3). Returns whether the page was stored.
    pub fn insert_history_page(
        &mut self,
        page: TerminalHistoryPage,
        format: HistoryReadFormat,
    ) -> bool {
        self.data_plane
            .as_mut()
            .and_then(|p| p.insert_page(page, format))
            .map(|r| r.stored)
            .unwrap_or(false)
    }

    /// Diagnostics/test accessor: the data plane's page store while a
    /// client is attached — lets product-path tests assert the
    /// [`terminal_render::history::HISTORY_PAGE_STORE_BUDGET_BYTES`]
    /// bound end-to-end (issue #688).
    pub fn page_store(&self) -> Option<&terminal_render::history::HistoryPageStore> {
        self.data_plane.as_ref().and_then(|p| p.page_store())
    }

    /// Register this surface with the [`MemoryHost`]: session byte probe
    /// + scene shedder (the `scene_probe`/`scene_shedder` helpers over
    ///   the shared scene) + decoded-image shedder.
    pub fn register_memory(&self, host: &mut MemoryHost, id: impl Into<String>) {
        let id = id.into();
        host.register_probe(
            format!("{id}-session"),
            terminal_render::memory_host::scene_probe(Arc::clone(&self.scene)),
        );
        host.register_shedder(
            format!("{id}-scene"),
            terminal_render::memory_host::scene_shedder(Arc::clone(&self.scene)),
        );
        host.register_shedder(
            format!("{id}-images"),
            Self::image_shedder(Arc::clone(&self.images)),
        );
    }

    /// Unregister everything [`Self::register_memory`] installed —
    /// call on surface detach/dispose. Without this the budget kept
    /// probing (and counting) dead sessions forever (issue #688).
    pub fn unregister_memory(&self, host: &mut MemoryHost, id: &str) {
        host.unregister_probe(&format!("{id}-session"));
        host.unregister_shedder(&format!("{id}-scene"));
        host.unregister_shedder(&format!("{id}-images"));
    }

    /// Shedder for the painter-side image caches — the view wraps its
    /// [`GpuiImageResolver`] in `Arc<Mutex<..>>` and registers this.
    pub fn image_shedder(
        images: Arc<Mutex<GpuiImageResolver>>,
    ) -> impl FnMut() -> Result<(), String> + 'static {
        move || {
            let mut guard = images
                .lock()
                .map_err(|_| "image resolver lock poisoned".to_string())?;
            guard.shed();
            Ok(())
        }
    }
}

/// `ScrollbackSnapshotJson` → render-side overlay — absolute kept rows
/// pass through; the scene subtracts `viewport_top` itself.
fn overlay_from_json(j: ScrollbackSnapshotJson) -> ScrollbackOverlay {
    fn range(r: &terminal_surface::RangeJson) -> terminal_core::ScreenRange {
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
