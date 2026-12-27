//! `terminal-surface` — Rust mirror of `src/lib/ghostty/canvas/surfaceCore.ts`
//! (contract `terminal-surface@1`, issue #301). The DOM-free terminal
//! surface state machine: scroll offset, selection and click-widening,
//! hover/drag motion coalescing, IME composition anchoring, cursor blink,
//! and key/pointer/wheel routing. Every operation consumes plain data and
//! returns the ordered `SurfaceEffect` list the host applies — identical
//! to the TS core so harness scenarios diff the two effect streams.
//!
//! Unlike the TS module this crate takes capability *flags*
//! (`has_on_mouse`/`has_on_wheel`) instead of callbacks: the effects are
//! the output, so callback presence only matters as a routing decision.

use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use terminal_core::{
    EngineColors, EngineKey, EngineMods, EngineMouse, GhosttySession, KeyAction, MouseAction,
    MouseButton, MouseMode, Rgb, ScreenPoint, ScreenRange, SessionOptions,
};
use terminal_input::{
    bypasses_key_encoder, engine_key_for, focus_report, mouse_report_cell, pointer_drag_kind,
    sends_hover_motion, wheel_button, CompositionTracker, KeyEvent, KeyEventFields,
};

/// Vim-style copy mode — shared semantic contract for every leg
/// (issue #1265, docs/design/terminal-copy-mode.md). Named
/// `scrollback_mode` to satisfy the temporary-token naming rule (`copy`
/// is a denied path token); API names keep the `copy_` prefix.
pub mod scrollback_mode;

/// Anything that can vend `&mut GhosttySession` — the seam that lets a
/// host compose the surface state machine over a session owned by
/// another layer (the GPUI view nests it inside `GhosttyScene`, issue
/// #620). Implemented for `GhosttySession` itself and, in consuming
/// crates, for scene wrappers.
pub trait SessionProvider {
    /// Run `f` with `&mut` access to the underlying engine session.
    /// Closure form so providers can vend the session out of shared
    /// ownership (the GPUI view keeps it inside `Arc<Mutex<GhosttyScene>>`
    /// so memory probes can reach it — issue #620).
    fn with_session<T>(&mut self, f: impl FnOnce(&mut GhosttySession) -> T) -> T;
}

impl SessionProvider for GhosttySession {
    fn with_session<T>(&mut self, f: impl FnOnce(&mut GhosttySession) -> T) -> T {
        f(self)
    }
}

// ---- effect vocabulary (terminal-surface@1) ---------------------------------

/// One observable consequence of a core call, in emission order — the
/// serde shape matches the TS `SurfaceEffect` union exactly.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SurfaceEffect {
    /// encoded bytes for the pane (TS `onInput`)
    Input { hex: String },
    /// structured AttachMouse report (TS `onMouse`)
    MouseReport {
        action: &'static str,
        // always present — TS emits `button: null` for buttonless "moved"
        button: Option<&'static str>,
        column: f64,
        row: f64,
        modifiers: u8,
    },
    /// structured AttachScroll report (TS `onWheel`)
    Wheel {
        direction: &'static str,
        lines: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        column: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        row: Option<f64>,
        modifiers: u8,
    },
    /// host should move its authoritative viewport (selection edge
    /// auto-scroll, issue #433)
    ScrollRequest { direction: &'static str, lines: u32 },
    /// `onSelectionChange`
    SelectionChange { text: Option<String> },
    /// `onSelectionCommit` — the user committed a non-empty local
    /// selection (issue #440); distinct from `SelectionChange`, which also
    /// fires for clears/invalidations
    SelectionCommit { text: String },
    /// `paste_from_selection` chord (issue #1275): the host resolves its
    /// app-global selection clipboard — the slot is host-owned, the core
    /// only requests the paste. Emitted even when the slot is empty,
    /// like Ghostty's UNAVAILABLE clipboard read.
    SelectionPaste,
    /// `onScroll` — rows above the bottom
    Scroll { rows: i64 },
    /// host should move its authoritative viewport to `rows` rows above
    /// the bottom — keyboard scroll chords (issue #1255). Unlike `Scroll`
    /// (a notification emitted by engine-local `scroll_to`) and
    /// `ScrollRequest` (relative edge auto-scroll), this is a *request*:
    /// the host maps it onto `pane.scroll`/`terminal_scroll` exactly like
    /// wheel gestures, so observe panes never scroll the local engine.
    ScrollViewportRequest { rows: i64 },
    /// `onResize` — the cell grid changed
    Resize { cols: u32, rows: u32 },
    /// `onDead` — engine trapped or failed (first failure wins)
    Dead { message: String },
    /// requestAnimationFrame was requested
    Schedule,
    /// arm the cursor-blink timer
    BlinkArm { delay_ms: u32 },
    /// disarm the cursor-blink timer
    BlinkDisarm,
    /// renderer: selection highlight range
    RenderSetSelection { range: Option<RangeJson> },
    /// renderer: play a transient selection-overlay response (issue #441)
    /// — `enter`/`commit`/`clear`/`cancel`, mirroring the TS
    /// `render_selection_fx` effect; `range` is present for `clear`
    RenderSelectionFx {
        kind: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        range: Option<RangeJson>,
    },
    /// renderer: search-match highlight ranges
    RenderSetHighlights { ranges: Vec<RangeJson> },
    /// renderer/scene: rows the host viewport sits above the engine's
    /// bottom-anchored viewport_top (server-side scroll, issue #436)
    RenderSetViewportShift { shift: i64 },
    /// renderer: cursor visibility for the blink phase
    RenderSetCursorVisible { visible: bool },
    /// vim-style scrollback copy mode entered/exited (issue #1265) —
    /// the renderer suppresses the engine cursor and clears the
    /// scrollback overlay while active; per-frame overlay data comes
    /// from [`SurfaceCore::scrollback_snapshot`], not this effect.
    ScrollbackMode { active: bool },
    /// scrollback-mode yank: canonical selection text the host writes
    /// to the clipboard (issue #1265)
    ScrollbackYank { text: String },
    /// `write_screen_file`/`write_scrollback_file`/`write_selection_file`
    /// emit=copy (issue #1276): the dump text the host writes to the
    /// clipboard — an explicit user copy, ungated like `ScrollbackYank`
    WriteFile { text: String },
    /// `search_selection` chord (issue #1414): the resolved selection
    /// text the host seeds its find bar with — Ghostty's
    /// `start_search{needle}` apprt action
    SearchSelection { text: String },
    /// `end_search` chord (issue #1414): the host closes its find bar —
    /// Ghostty's `end_search` apprt action
    EndSearch,
    /// renderer: repaint everything
    RenderInvalidate,
    /// renderer + painter: new cell metrics
    RenderSetMetrics { metrics: MetricsJson },
    /// renderer: font change
    #[serde(rename_all = "camelCase")]
    RenderSetFont {
        #[serde(skip_serializing_if = "Option::is_none")]
        font_family: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        font_size: Option<f64>,
    },
    /// renderer: theme colors
    RenderSetColors {
        foreground: String,
        background: String,
        cursor: String,
        /// `cursor-text` for the block cursor (issue #382); render-only
        #[serde(rename = "cursorText", skip_serializing_if = "Option::is_none")]
        cursor_text: Option<String>,
    },
    /// renderer: background opacity
    RenderSetBackgroundOpacity { alpha: f64 },
    /// painter: collect dirty rows
    RenderCollect,
    /// painter: emit the frame
    RenderFrame,
    /// IME: position the hidden textarea onto the anchor cell
    ImeAnchor { rect: Option<RectJson> },
    /// IME: show/update the composition overlay
    ImeView {
        text: String,
        left: f64,
        top: f64,
        font: String,
        color: String,
    },
    /// IME: hide the composition overlay and reset the anchor
    ImeViewHide,
    /// host: move DOM focus to the input
    Focus,
    /// host: capture the pointer for this gesture
    PointerCapture,
    /// host: the key was consumed — prevent the DOM default
    PreventDefault,
    /// host: a primary press landed inside a resolved pane-link region
    /// (issue #751) — the TS `onLinkPointerDown` half that runs after
    /// the surface press was suppressed: focus + operator intent +
    /// `pane.focus`. Coordinates are visible-viewport cells.
    LinkPress { col: i64, row: i64 },
    /// host: the press that produced `LinkPress` was released on the
    /// same cell — the TS `onLinkPointerUp` trigger for
    /// `pane.link.activate` (the host opens the returned URL).
    LinkActivate { col: i64, row: i64 },
}

#[derive(Debug, Clone, Serialize)]
pub struct PointJson {
    pub x: u16,
    pub y: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct RangeJson {
    pub start: PointJson,
    pub end: PointJson,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RectJson {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Inclusive display-cell columns of a detected pane link on one
/// visible-viewport row — the `pane.link.resolve` region shape
/// (`PaneLinkRegion` in `shared/protocol.ts`, issue #751). `row` is a
/// viewport row (0 = top of the visible screen), the same space
/// [`SurfaceCore::cell_at_client_point`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct LinkRegion {
    pub row: i64,
    pub start_col: i64,
    pub end_col: i64,
}

/// `adjust_selection` directions — the Ghostty action's operand set
/// (Surface.zig:5768, Selection.zig:414), used by the keyboard
/// selection chords (issue #1255).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionAdjust {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    /// `.home` — first live (screen) row, x=0
    Home,
    /// `.end` — last row with text on the screen, end-of-line
    End,
    BeginningOfLine,
    EndOfLine,
}

/// A resolved Ghostty scroll/selection chord (issue #1255) — internal
/// to [`SurfaceCore::key_down`]'s dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfaceChord {
    ScrollPage { up: bool },
    /// `scroll_to_top` — oldest kept row
    ScrollViewportTop,
    /// `scroll_to_bottom` — live screen
    ScrollViewportBottom,
    /// `scroll_to_selection` — selection-gated
    ScrollToSelection,
    /// `select_all`
    SelectAll,
    /// `adjust_selection` — selection-gated
    AdjustSelection(SelectionAdjust),
    /// `paste_from_selection` — host resolves the selection clipboard
    PasteSelection,
    /// `write_screen_file` / `write_scrollback_file` /
    /// `write_selection_file` — emit=copy only (issue #1276)
    WriteFile(WriteFileLoc),
    /// `search_selection` — selection-gated (issue #1414)
    SearchSelection,
    /// `navigate_search` — search-active-gated (issue #1414)
    NavigateSearch {
        toward: &'static str,
    },
    /// `end_search` — search-active-gated (issue #1414)
    EndSearch,
}

/// Which kept region a `write_*_file` chord dumps (issue #1276).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteFileLoc {
    Screen,
    Scrollback,
    Selection,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricsJson {
    pub cols: u32,
    pub rows: u32,
    pub cell_w: f64,
    pub cell_h: f64,
    pub dpr: f64,
}

fn point_json(p: ScreenPoint) -> PointJson {
    PointJson { x: p.x, y: p.y }
}

fn range_json(r: ScreenRange) -> RangeJson {
    RangeJson {
        start: point_json(r.start),
        end: point_json(r.end),
    }
}

fn ranges_json(rs: &[ScreenRange]) -> Vec<RangeJson> {
    rs.iter().map(|r| range_json(*r)).collect()
}

fn range_value(r: &ScreenRange) -> Value {
    json!({
        "start": {"x": r.start.x, "y": r.start.y},
        "end": {"x": r.end.x, "y": r.end.y},
    })
}

// ---- scrollback copy-mode snapshot (issue #1265) -------------------------

/// One search match for the overlay: absolute kept-row range plus
/// whether it is the current (bright) match.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollbackMatchJson {
    pub range: RangeJson,
    pub current: bool,
}

/// Open search prompt — `cursor` is a char index into `text`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollbackPromptJson {
    pub text: String,
    pub cursor: usize,
    pub backward: bool,
}

/// Per-frame overlay payload for scrollback copy mode. Rows are absolute
/// kept rows (0 = oldest retained); the renderer subtracts the engine
/// `viewport_top` exactly like selection/search washes.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollbackSnapshotJson {
    pub cursor_row: u32,
    pub cursor_col: u32,
    pub viewport_top: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection: Option<RangeJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<ScrollbackMatchJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<ScrollbackPromptJson>,
    /// mode-bar text the host renders verbatim (prompt or `n/total`
    /// status), `None` for the plain "-- COPY --" state
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bar: Option<String>,
}

impl From<scrollback_mode::ScrollbackSnapshot> for ScrollbackSnapshotJson {
    fn from(s: scrollback_mode::ScrollbackSnapshot) -> Self {
        use scrollback_mode::CopyDirection;
        let bar = if let Some(p) = &s.prompt {
            Some(format!(
                "{}{}",
                if p.direction == CopyDirection::Backward {
                    "?"
                } else {
                    "/"
                },
                p.text
            ))
        } else {
            s.search.as_ref().and_then(|se| {
                (se.total > 0 && se.current_global >= 0)
                    .then(|| format!("{} {}/{}", se.query, se.current_global + 1, se.total))
            })
        };
        Self {
            cursor_row: s.cursor.row,
            cursor_col: s.cursor.col,
            viewport_top: s.viewport_top,
            selection: s.selection.map(range_json),
            matches: s
                .search
                .map(|se| {
                    se.matches
                        .into_iter()
                        .map(|(m, current)| {
                            let r = ScreenRange {
                                start: ScreenPoint {
                                    x: m.start.col as u16,
                                    y: m.start.row,
                                },
                                end: ScreenPoint {
                                    x: m.end.col as u16,
                                    y: m.end.row,
                                },
                            };
                            ScrollbackMatchJson {
                                range: range_json(r),
                                current,
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            prompt: s.prompt.map(|p| ScrollbackPromptJson {
                text: p.text,
                cursor: p.cursor,
                backward: p.direction == CopyDirection::Backward,
            }),
            bar,
        }
    }
}

// ---- plain-data inputs --------------------------------------------------------

/// The cell grid the host measured for the surface.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceMetrics {
    pub cols: u32,
    pub rows: u32,
    pub cell_w: f64,
    pub cell_h: f64,
}

/// Everything `measure` needs that the DOM shell probes for it.
#[derive(Debug, Clone, Copy)]
pub struct MeasureInput {
    pub host_width: f64,
    pub host_height: f64,
    pub advance: f64,
    pub probe_line_height: f64,
    pub dpr: f64,
}

/// Plain-data stand-ins for the DOM events the surface consumes.
#[derive(Debug, Clone, Copy)]
pub struct PointerInput {
    pub button: i64,
    pub shift_key: bool,
    pub ctrl_key: bool,
    pub alt_key: bool,
    pub client_x: f64,
    pub client_y: f64,
    /// injected clock for click counting (TS `performance.now()`)
    pub at: f64,
}

#[derive(Debug, Clone)]
pub struct KeyInput {
    pub code: String,
    pub key: String,
    pub key_code: i64,
    pub repeat: bool,
    pub shift_key: bool,
    pub ctrl_key: bool,
    pub alt_key: bool,
    pub meta_key: bool,
    pub is_composing: bool,
}

impl KeyInput {
    fn event_fields(&self) -> KeyEventFields {
        KeyEventFields {
            key: self.key.clone(),
            key_code: self.key_code,
            is_composing: self.is_composing,
            ctrl_key: self.ctrl_key,
            meta_key: self.meta_key,
            alt_key: self.alt_key,
        }
    }
    fn event(&self) -> KeyEvent {
        KeyEvent {
            code: self.code.clone(),
            key: self.key.clone(),
            shift_key: self.shift_key,
            ctrl_key: self.ctrl_key,
            alt_key: self.alt_key,
            meta_key: self.meta_key,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WheelInput {
    pub delta_x: f64,
    pub delta_y: f64,
    /// `true` for pixel-precise deltas (trackpads, precision touchpads —
    /// the DOM/Winit `PixelDelta` / GPUI `ScrollDelta::Pixels` family):
    /// sub-line deltas accumulate against the cell height instead of
    /// rounding to whole lines per event (issue #1603, the Alacritty
    /// `scroll_px` accumulator port). `false` for discrete line deltas
    /// (mouse-wheel notches), which keep line-quantized behaviour.
    pub pixel_delta: bool,
    pub shift_key: bool,
    pub ctrl_key: bool,
    pub alt_key: bool,
    pub client_x: f64,
    pub client_y: f64,
}

/// pixel rect of the surface root, for client→cell conversion
#[derive(Debug, Clone, Copy)]
pub struct SurfaceRect {
    pub left: f64,
    pub top: f64,
}

/// Theme colors as the host resolved them (hex `#rrggbb` strings; the
/// 16 ANSI slots feed palette entries 0-15). `PartialEq` lets hosts
/// skip a `set_colors` round-trip when the resolved theme is
/// unchanged (issue #644).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceColors {
    pub foreground: String,
    pub background: String,
    pub cursor: String,
    /// `cursor-text` for the block cursor (issue #382); render-only
    pub cursor_text: Option<String>,
    pub ansi: Vec<String>,
}

/// Construction parameters shared by [`SurfaceCore::new`] and
/// [`SurfaceCore::with_session`] — the host's palette, font and
/// capability flags (the `SurfaceConfig` fields minus session
/// identity).
#[derive(Debug, Clone)]
pub struct SurfaceParams {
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
    /// host OS is macOS — selects the Ghostty `super` chord table over
    /// the ctrl/shift table (issue #1255); wasm legs must pass the
    /// *host* platform, not the wasm target
    pub is_mac: bool,
    /// Dispatch leg for the effective keybind registry (`"electron"`,
    /// `"herdr-ui"`, `"ui-cpui"`) — terminal chords resolve through
    /// `keybinds` like every other context (issue #1360).
    pub keybinds_leg: &'static str,
    /// The effective registry (defaults ⊕ user overrides) this core
    /// dispatches terminal chords against.
    pub keybinds: keybinds::RegistryFile,
}

// ---- constants ------------------------------------------------------------------

const WHEEL_PIXELS_PER_LINE: f64 = 40.0;
const BLINK_DELAY_MS: u32 = 530;
const DOUBLE_CLICK_MS: f64 = 500.0;
/// Frames of unchanged viewport-scroll state before a deferred selection
/// commit lands (issue #639) — mirror of the TS constants.
const COMMIT_SETTLE_QUIET_TICKS: u32 = 12;
/// hard cap so continuous host scrolling cannot hold a commit forever
const COMMIT_SETTLE_MAX_TICKS: u32 = 300;
/// attach frames that must pass without an offset-changing scroll
/// report before the selection cache trusts engine rows again
/// (issue #1636 audit)
const SCROLL_QUIET_WRITES: u32 = 2;
/// frames a `pending_scroll` may wait for its viewport frame before
/// the reported metrics are adopted unverified — every scroll
/// dirties the pane and produces a frame, so a longer wait means the
/// frame path is broken, not merely slow
const SCROLL_PENDING_MAX_TICKS: u32 = 90;
/// frames a drift suppression may last without a scroll report
/// before anchors are re-captured and overlays restored — covers the
/// scrollback-cap prune, which shifts row identity while leaving the
/// reported metrics untouched
const SCROLL_SUPPRESS_MAX_TICKS: u32 = 60;
/// ticks a drift suppression must hold before cache revalidation may
/// count identity-break strikes — the scroll-report poll (~100ms)
/// delivers the matching report well inside this bound, so earlier
/// mismatches are in-flight frames, not identity breaks
const SCROLL_STRIKE_MIN_TICKS: u32 = 15;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn range_empty(r: ScreenRange) -> bool {
    r.start.x == r.end.x && r.start.y == r.end.y
}

/// Engine kept-row y of the first displayed row: `viewport_top` pulled up
/// by the host scroll shift, clamped at 0. A host offset can exceed the
/// engine's kept scrollback — herdr's attach stream delivers viewport
/// snapshots rather than scrollback-building bytes, so `scrollback`
/// stays 0 while `viewport_top` is already 0 — and the displayed rows
/// are then engine rows 0.., never a negative kept-row index (issue
/// #1652).
fn projected_viewport_top(viewport_top: u64, shift: i64) -> i64 {
    (viewport_top as i64 - shift).max(0)
}

fn ordered(a: ScreenPoint, b: ScreenPoint) -> ScreenRange {
    if a.y < b.y || (a.y == b.y && a.x <= b.x) {
        ScreenRange { start: a, end: b }
    } else {
        ScreenRange { start: b, end: a }
    }
}

fn mods_of(shift: bool, alt: bool, ctrl: bool) -> u8 {
    (if shift { 1 } else { 0 }) | (if alt { 2 } else { 0 }) | (if ctrl { 4 } else { 0 })
}

fn engine_mods(shift: bool, alt: bool, ctrl: bool) -> EngineMods {
    EngineMods {
        shift,
        ctrl,
        alt,
        super_: false,
    }
}

fn button_name(b: MouseButton) -> &'static str {
    match b {
        MouseButton::Left => "left",
        MouseButton::Middle => "middle",
        MouseButton::Right => "right",
        MouseButton::WheelUp => "wheelUp",
        MouseButton::WheelDown => "wheelDown",
        MouseButton::WheelLeft => "wheelLeft",
        MouseButton::WheelRight => "wheelRight",
    }
}

fn wheel_button_to_mouse(name: &str) -> Option<MouseButton> {
    Some(match name {
        "wheelUp" => MouseButton::WheelUp,
        "wheelDown" => MouseButton::WheelDown,
        "wheelLeft" => MouseButton::WheelLeft,
        "wheelRight" => MouseButton::WheelRight,
        _ => return None,
    })
}

/// `#rrggbb` (and `#rrggbbaa`, ignored alpha) → Rgb; anything else → None.
/// The TS `cssRgb` falls back to a canvas probe for named/CSS colors —
/// DOM-bound, so the port accepts hex only (contract-documented).
fn css_rgb(color: &str) -> Option<Rgb> {
    let s = color.trim();
    let hexpart = s.strip_prefix('#')?;
    if hexpart.len() < 6 {
        return None;
    }
    let v = u32::from_str_radix(&hexpart[..6], 16).ok()?;
    Some(Rgb(
        ((v >> 16) & 0xff) as u8,
        ((v >> 8) & 0xff) as u8,
        (v & 0xff) as u8,
    ))
}

/// `paletteColor` from colors.ts — the 256-entry palette, xterm-style.
fn palette_color(index: usize, ansi: &[String]) -> Rgb {
    if index < 16 {
        return ansi
            .get(index)
            .and_then(|c| css_rgb(c))
            .unwrap_or(Rgb(0, 0, 0));
    }
    if index < 232 {
        let n = index - 16;
        let level = |v: usize| -> u8 {
            if v == 0 {
                0
            } else {
                (55 + v * 40) as u8
            }
        };
        return Rgb(level(n / 36), level((n / 6) % 6), level(n % 6));
    }
    let grey = (8 + (index - 232) * 10) as u8;
    Rgb(grey, grey, grey)
}

/// `engineColors` from colors.ts.
pub fn engine_colors(colors: &SurfaceColors) -> EngineColors {
    let mut palette = Vec::with_capacity(256);
    for i in 0..256 {
        palette.push(palette_color(i, &colors.ansi));
    }
    EngineColors {
        foreground: css_rgb(&colors.foreground),
        background: css_rgb(&colors.background),
        cursor: css_rgb(&colors.cursor),
        palette,
    }
}

// ---- core ------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragKind {
    Select,
    Mouse,
}

#[derive(Debug, Clone, Copy)]
struct DragEdge {
    direction: &'static str,
    /// scroll rate in lines per [`EDGE_SCROLL_TICK_MS`] — the distance
    /// from the viewport edge scales the speed (issue #433)
    lines: u32,
}

/// Reference cadence for edge auto-scroll: `DragEdge::lines` is a
/// per-tick rate at 60 Hz; [`SurfaceCore::tick_at`] converts it with
/// the real frame delta so the speed is refresh-rate independent
/// (issue #1603 — the Ghostty/Alacritty timer-driven scroll port; the
/// per-frame repaint schedule is the driving clock).
const EDGE_SCROLL_TICK_MS: f64 = 1000.0 / 60.0;
/// Clamp on the measured frame delta — a stalled frame must not dump
/// its whole backlog into one scroll step.
const EDGE_SCROLL_MAX_DT_MS: f64 = 100.0;

#[derive(Debug, Clone, Copy)]
struct Drag {
    kind: DragKind,
    anchor: ScreenPoint,
    moved: bool,
    button: Option<MouseButton>,
    reported: bool,
    /// pointer position in cell units relative to the surface origin; may
    /// leave the grid while auto-scrolling (issue #433)
    pointer: Option<(f64, f64)>,
    /// edge auto-scroll state while a select drag holds the pointer at a
    /// viewport edge
    edge: Option<DragEdge>,
    /// fractional edge-scroll lines carried between ticks — the timed
    /// accumulator that makes the rate frame-rate independent
    /// (issue #1603)
    edge_accum: f64,
    /// frame clock at the previous edge-scroll tick (`None` = the
    /// untimed `tick()` path or a fresh edge)
    edge_last_ms: Option<f64>,
    /// a `scroll_request` was emitted during this drag (issue #639)
    scrolled: bool,
    /// `viewport_version` at pointer-down — detects scroll mid-gesture
    down_version: u64,
    /// post-release settle (issue #639): set on pointer-up when the drag
    /// coincided with viewport activity; the moving end keeps tracking and
    /// the commit is deferred until the scroll flush goes quiet
    settle: Option<CommitSettle>,
}

/// Post-release settle counters for a select drag that coincided with host
/// scroll (issue #639).
#[derive(Debug, Clone, Copy)]
struct CommitSettle {
    /// consecutive ticks without viewport activity
    quiet: u32,
    /// total settle ticks — the hard cap
    ticks: u32,
    /// `viewport_version` observed at the previous tick
    last_version: u64,
}

/// The host's authoritative scroll offset (herdr `pane.scroll_changed`).
#[derive(Debug, Clone, Copy)]
pub struct HostScrollInfo {
    pub offset_from_bottom: i64,
    pub max_offset_from_bottom: i64,
    pub viewport_rows: i64,
}

#[derive(Debug, Clone, Copy)]
struct HostScroll {
    offset: i64,
    max: i64,
    viewport_rows: i64,
    shift: i64,
}

/// One content anchor for scroll-binding verification (issue #1636
/// audit): the full-row `text_of` captured for a logical kept row
/// while the frame binding was confirmed.
#[derive(Debug, Clone)]
struct ScrollProbe {
    text: String,
    /// captured below `max` — scrollback rows are immutable once
    /// written, so a probe mismatch is hard evidence of drift or a
    /// wrong candidate window; screen rows repaint legitimately
    scrollback: bool,
}

/// verdict of comparing engine content against one candidate metric
/// set — `Match` needs positive anchor agreement, `Mismatch` needs a
/// scrollback-anchor contradiction, anything else is `Unknown`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollCheck {
    Match,
    Mismatch,
    Unknown,
}

/// One covered slice of a logical row: the `text_of` text plus the
/// wrap-continuation flag, captured while the row was displayed
/// (issue #1636).
#[derive(Debug, Clone)]
struct SelectionCacheEntry {
    text: String,
    continues: Option<bool>,
    /// consecutive revalidation mismatches on a scrollback row; an
    /// identity break is only trusted once it survives a settled
    /// viewport twice (issue #1636 audit)
    strikes: u32,
}

#[derive(Debug, Clone, Copy)]
struct HoverPoint {
    point: ScreenPoint,
    mods: EngineMods,
}

#[derive(Debug, Clone, Copy)]
struct PendingDragMotion {
    button: MouseButton,
    point: ScreenPoint,
    mods: u8,
}

/// Wheel deltas accumulated between frames — flushed as ONE
/// [`SurfaceEffect::Wheel`] per `tick()` with the net line count
/// (issue #213; the TS `wheelAccum` + `requestAnimationFrame` port).
/// Inertial scrolling emits far more wheel events than the display can
/// use, and each report used to become its own `terminal_scroll` /
/// `pane.scroll` frame.
#[derive(Debug, Clone, Copy)]
struct PendingWheel {
    /// signed lines: positive scrolls down (toward the bottom)
    lines: i64,
    column: Option<f64>,
    row: Option<f64>,
    modifiers: u8,
}

/// Call result: ordered effects plus an optional JSON return value.
pub struct CoreResult {
    pub effects: Vec<SurfaceEffect>,
    pub value: Value,
}

fn result(effects: Vec<SurfaceEffect>, value: Value) -> CoreResult {
    CoreResult { effects, value }
}

fn void_result(effects: Vec<SurfaceEffect>) -> CoreResult {
    result(effects, Value::Null)
}

/// The surface's whole non-DOM state machine — one instance per pane.
/// `P` is the session provider: `GhosttySession` for the harness/adapter
/// path, or a wrapper owning a `GhosttyScene` for the GPUI view (#620) so
/// input decisions and paint share one engine.
pub struct SurfaceCore<P: SessionProvider = GhosttySession> {
    provider: P,
    colors: SurfaceColors,
    font_family: String,
    font_size: f64,
    line_height: Option<f64>,
    pub read_only: bool,
    /// host forwards AttachMouse reports (TS `options.onMouse.is_some()`)
    has_on_mouse: bool,
    /// host forwards AttachScroll reports (TS `options.onWheel.is_some()`)
    has_on_wheel: bool,
    /// host OS is macOS — the Ghostty chord table's `super` variant
    /// (issue #1255)
    is_mac: bool,
    keybinds_leg: &'static str,
    keybinds: keybinds::RegistryFile,

    metrics: Option<SurfaceMetrics>,
    scroll_offset: i64,
    selection: Option<ScreenRange>,
    /// the selection's moving end (Ghostty `Selection.end`) — `selection`
    /// is stored ordered, so the head is tracked separately for keyboard
    /// `adjust_selection` (issue #1255)
    selection_head: Option<ScreenPoint>,
    drag: Option<Drag>,
    composition: CompositionTracker,
    ime_anchor: Option<ScreenPoint>,
    /// Last `ImeAnchor`/`ImeView` geometry emitted while composing —
    /// the per-tick refresh (issue #1644) re-derives the caret cell
    /// after scroll/resize/cursor motion and only re-emits on change.
    /// `ime_view_sent == None` means the last view effect was
    /// `ImeViewHide` (or none was ever emitted).
    ime_anchor_sent: Option<RectJson>,
    ime_view_sent: Option<(f64, f64, String, String)>,
    last_cursor: Option<ScreenPoint>,
    hover_point: Option<HoverPoint>,
    last_hover_sent: Option<ScreenPoint>,
    pending_drag_motion: Option<PendingDragMotion>,
    /// wheel gestures waiting for the next frame's single host report
    /// (issue #213)
    pending_wheel: Option<PendingWheel>,
    /// sub-line pixel remainder for pixel-precise wheel deltas
    /// (issue #1603) — the Alacritty `scroll_px` accumulator: deltas
    /// smaller than a row keep accumulating until they cross the cell
    /// height, then scroll whole lines
    wheel_px_accum: f64,
    pane_mouse_capture: Option<bool>,
    pressed: HashSet<String>,
    last_click_at: f64,
    last_click_count: u32,
    cursor_phase: bool,
    /// latest *reported* host scroll metrics (`pane.scroll_changed`) —
    /// scrollbar targets and scroll-request math only (issue #1636)
    host_scroll: Option<HostScroll>,
    /// metrics verified against the engine's current content — the only
    /// set display projection, pointer hit-testing and copy row
    /// resolution may use, so every intermediate paint points chars,
    /// wash, pointer and copy at the same target (issue #1636 audit)
    frame_scroll: Option<HostScroll>,
    /// reported metrics whose viewport frame has not been
    /// content-verified yet (report arrived before its frame)
    pending_scroll: Option<HostScroll>,
    /// attach writes since `pending_scroll` was armed — bounds the
    /// unverifiable fallback, never proof of identity
    pending_quiet_writes: u32,
    /// frames since `pending_scroll` was armed — the idle-pane bound:
    /// every scroll produces a viewport frame, so a pending report
    /// that outlives several poll cycles is adopted as the fallback
    pending_ticks: u32,
    /// engine content drifted from `frame_scroll` before the matching
    /// `pane.scroll_changed` named the new window — overlays stay
    /// suppressed so no paint projects a stale window onto new chars
    scroll_suppressed: bool,
    /// frames spent suppressed without a pending report — bounds the
    /// no-report drift case (scrollback-cap prune shifts row identity
    /// without changing the reported metrics)
    suppressed_ticks: u32,
    /// logical-row → full-row `text_of` anchors accumulated while the
    /// binding was confirmed; content verification for scroll reports
    /// and drift detection (issue #1636 audit). `scrollback` marks rows
    /// captured below `max` — immutable, so a mismatch is hard
    /// evidence; screen rows repaint legitimately and only count as
    /// positive matches, never as mismatches
    scroll_probes: HashMap<u32, ScrollProbe>,
    /// selected logical rows' slice text (issue #1636) — see the TS
    /// `selectionCache`; cleared by `invalidate_selection`
    selection_cache: HashMap<u32, HashMap<String, SelectionCacheEntry>>,
    highlight_ranges: Vec<ScreenRange>,
    /// Ghostty `self.search != null` analogue (issue #1414): a non-empty
    /// [`Self::search`] arms it, `search("")`/`end_search` clears it —
    /// gates `navigate_search`/`end_search` fall-through like
    /// `performable`
    search_active: bool,
    /// monotonic counter bumped by every viewport-affecting update —
    /// `host_scroll_changed` and local `scroll_to` changes (issue #639)
    viewport_version: u64,
    /// consecutive attach writes since the last offset-changing scroll
    /// report (issue #1636 audit) — see the TS `scrollQuietWrites`; cache
    /// maintenance only runs once metrics have been quiet across
    /// `SCROLL_QUIET_WRITES` frames
    scroll_quiet_writes: u32,
    disposed: bool,
    dead: bool,
    dead_message: Option<String>,
    blink_timer_armed: bool,
    /// Resolved `pane.link.resolve` regions under the last hover probe
    /// (issue #751) — host-installed; a press inside one suppresses
    /// selection/mouse reports exactly like the TS wrapper's
    /// `preventDefault`/`stopPropagation` on `onLinkPointerDown`.
    link_regions: Vec<LinkRegion>,
    /// OSC 8 hyperlink under the last hover probe — host-installed from
    /// the local engine's own refs (`pane.link.resolve` excludes OSC 8
    /// by design, issue #1374); joins `link_regions` in
    /// [`Self::link_hover_active`].
    link_hover_local: bool,
    /// Viewport cell of an in-flight link press — `Some` between the
    /// suppressed `pointer_down` and its `pointer_up` (release on the
    /// same cell emits `LinkActivate`).
    link_gesture: Option<(i64, i64)>,
    /// vim-style scrollback copy mode state + tracked-row anchors
    /// (issue #1265) — see `scrollback_mode` for the shared contract.
    scrollback: scrollback_mode::ScrollbackMode,
}

impl<P: SessionProvider> SurfaceCore<P> {
    /// Create the core around an already-constructed session provider
    /// (the host owns session options; `measure` drives the real grid).
    pub fn new(provider: P, params: SurfaceParams) -> Self {
        let SurfaceParams {
            colors,
            font_family,
            font_size,
            line_height,
            read_only,
            has_on_mouse,
            has_on_wheel,
            is_mac,
            keybinds_leg,
            keybinds,
        } = params;
        let mut core = Self {
            provider,
            colors,
            font_family,
            font_size,
            line_height,
            read_only,
            has_on_mouse,
            has_on_wheel,
            is_mac,
            keybinds_leg,
            keybinds,
            metrics: None,
            scroll_offset: 0,
            selection: None,
            selection_head: None,
            drag: None,
            composition: CompositionTracker::new(),
            ime_anchor: None,
            ime_anchor_sent: None,
            ime_view_sent: None,
            last_cursor: None,
            hover_point: None,
            last_hover_sent: None,
            pending_drag_motion: None,
            pending_wheel: None,
            wheel_px_accum: 0.0,
            pane_mouse_capture: None,
            pressed: HashSet::new(),
            last_click_at: 0.0,
            last_click_count: 0,
            cursor_phase: true,
            host_scroll: None,
            frame_scroll: None,
            pending_scroll: None,
            pending_quiet_writes: 0,
            pending_ticks: 0,
            scroll_suppressed: false,
            suppressed_ticks: 0,
            scroll_probes: HashMap::new(),
            selection_cache: HashMap::new(),
            highlight_ranges: Vec::new(),
            search_active: false,
            viewport_version: 0,
            scroll_quiet_writes: 0,
            disposed: false,
            dead: false,
            dead_message: None,
            blink_timer_armed: false,
            link_regions: Vec::new(),
            link_hover_local: false,
            link_gesture: None,
            scrollback: scrollback_mode::ScrollbackMode::new(),
        };
        let ec = engine_colors(&core.colors);
        if let Err(e) = core.provider.with_session(|s| s.set_colors(&ec)) {
            core.fail_str(&e, &mut Vec::new());
        }
        core
    }

    /// Convenience: build the session too. Always produces the
    /// `GhosttySession` provider (harness/adapter path); GPUI hosts build
    /// `SurfaceCore::new` over their own provider instead.
    pub fn with_session(
        options: SessionOptions,
        params: SurfaceParams,
    ) -> Result<SurfaceCore<GhosttySession>, String> {
        let session = GhosttySession::new(options)?;
        Ok(SurfaceCore::<GhosttySession>::new(session, params))
    }

    pub fn is_disposed(&self) -> bool {
        self.disposed
    }

    pub fn is_dead(&self) -> bool {
        self.dead
    }

    pub fn dead_error(&self) -> Option<&str> {
        self.dead_message.as_deref()
    }

    /// an IME composition is in flight
    pub fn composition_active(&self) -> bool {
        self.composition.active()
    }

    /// Current draw font — the GPUI view's advance/line-height probes
    /// measure under the same family/size the scene draws with.
    pub fn font_family(&self) -> &str {
        &self.font_family
    }

    pub fn font_size(&self) -> f64 {
        self.font_size
    }

    /// Current cell grid, once `measure` has run.
    pub fn metrics(&self) -> Option<SurfaceMetrics> {
        self.metrics
    }

    /// Current surface colors — hosts styling their own chrome (the
    /// awaiting-input badge, issue #686) match the terminal's palette.
    pub fn colors(&self) -> &SurfaceColors {
        &self.colors
    }

    /// Passthrough to the session provider — host-side session access
    /// (kitty `image_pixels`, diagnostics) that is not a surface op.
    /// Providers that vend the session out of shared ownership
    /// (terminal-view's `Arc<Mutex<GhosttyScene>>` wrapper, issue #620)
    /// still satisfy this through [`SessionProvider::with_session`].
    /// Named `with_engine` to avoid colliding with the `with_session`
    /// constructor above.
    pub fn with_engine<T>(&mut self, f: impl FnOnce(&mut GhosttySession) -> T) -> T {
        self.provider.with_session(f)
    }

    // ---- shared helpers ---------------------------------------------------------

    /// screen point → pane-grid attach cell (viewport coords + clamps)
    fn attach_cell(&mut self, point: ScreenPoint) -> Option<(f64, f64)> {
        // an unverified binding cannot say which pane row a cell is —
        // reporting one would feed the host app a wrong position
        if self.scroll_suppressed {
            return None;
        }
        let m = self.metrics?;
        let top = self.effective_viewport_top_nosched()?;
        mouse_report_cell(
            point.x as f64,
            point.y as f64,
            top as f64,
            m.cols as f64,
            m.rows as f64,
        )
    }

    /// the frame-confirmed scroll shift (`offset - max`) — what the
    /// painted chars actually correspond to (issue #1636 audit)
    fn frame_shift(&self) -> i64 {
        self.frame_scroll.map(|h| h.shift).unwrap_or(0)
    }

    /// logical kept-row y of the first displayed row — the coordinate
    /// space selection/highlights live in (issue #1636): the
    /// *frame-confirmed* `max - offset` while a host viewport is known,
    /// else the engine's own `viewport_top` (local kept history). The
    /// confirmed set — never the raw report — is what the painted
    /// chars actually correspond to, so projection, pointer and copy
    /// always agree with the screen at every intermediate paint
    /// (issue #1636 audit).
    fn effective_viewport_top(&mut self, effects: &mut Vec<SurfaceEffect>) -> Option<i64> {
        if let Some(h) = self.frame_scroll {
            return Some((h.max - h.offset).max(0));
        }
        let top = self
            .try_session(effects, |s| s.history())
            .map(|h| h.viewport_top)?;
        Some(projected_viewport_top(top, self.frame_shift()))
    }

    /// `effective_viewport_top` without an effects sink — for callers
    /// that cannot fail the session (attach cells). Falls back to the
    /// raw engine read like the TS `trySession`-free path did.
    fn effective_viewport_top_nosched(&mut self) -> Option<i64> {
        if let Some(h) = self.frame_scroll {
            return Some((h.max - h.offset).max(0));
        }
        self.provider
            .with_session(|s| s.history().ok().map(|h| h.viewport_top))
            .map(|top| projected_viewport_top(top, self.frame_shift()))
    }

    /// engine kept-row y for a logical row — identity without a host
    /// viewport; on the snapshot attach stream only rows inside the
    /// reported viewport resolve. The engine index is kept-row
    /// space: `history().viewport_top + viewport row`.
    fn engine_row_for_logical(
        &mut self,
        y: u32,
        effects: &mut Vec<SurfaceEffect>,
    ) -> Option<u32> {
        let Some(hs) = self.frame_scroll else {
            return Some(y);
        };
        let rel = y as i64 - (hs.max - hs.offset);
        if rel < 0 || rel >= hs.viewport_rows {
            return None;
        }
        let hist = self.try_session(effects, |s| s.history())?;
        let ey = hist.viewport_top as i64 + rel;
        if ey < 0 || ey as u64 >= hist.total {
            return None;
        }
        Some(ey as u32)
    }

    /// logical kept-row y for an engine kept-row y (inverse of
    /// `engine_row_for_logical`; identity without a host viewport)
    fn logical_row_for_engine(&mut self, y: u32, effects: &mut Vec<SurfaceEffect>) -> u32 {
        let Some(hs) = self.frame_scroll else {
            return y;
        };
        match self.try_session(effects, |s| s.history()) {
            Some(h) => (hs.max - hs.offset + (y as i64 - h.viewport_top as i64)).max(0) as u32,
            None => (hs.max - hs.offset + y as i64).max(0) as u32,
        }
    }

    /// the x-slice a logical row contributes to `range` — the same
    /// coverage rule the renderer paints (ordered ranges: first row
    /// starts at `start.x`, last ends at `end.x`)
    fn row_slice(range: &ScreenRange, y: u32, cols: u16) -> Option<(u16, u16)> {
        let lo = range.start.y.min(range.end.y);
        let hi = range.start.y.max(range.end.y);
        if y < lo || y > hi {
            return None;
        }
        let (top, bottom) = if range.start.y <= range.end.y {
            (range.start, range.end)
        } else {
            (range.end, range.start)
        };
        Some((
            if y == lo { top.x } else { 0 },
            if y == hi {
                bottom.x
            } else {
                cols.saturating_sub(1)
            },
        ))
    }

    /// capture the covered slice text + wrap flag for every resolvable
    /// row of `range`; rows outside the reported viewport keep
    /// whatever was captured earlier (issue #1636)
    fn cache_selection_rows(&mut self, range: ScreenRange, effects: &mut Vec<SurfaceEffect>) {
        let Some(hs) = self.frame_scroll else {
            return;
        };
        let Some(m) = self.metrics else {
            return;
        };
        // capture would read rows the confirmed metrics do not
        // describe — keep whatever was captured while consistent
        if self.scroll_suppressed {
            return;
        }
        let top = hs.max - hs.offset;
        // only rows inside the reported viewport are readable —
        // clamp the scan so large selections stay O(viewport)
        let y0 = (range.start.y.min(range.end.y) as i64).max(top);
        let y1 = (range.start.y.max(range.end.y) as i64).min(top + hs.viewport_rows - 1);
        let mut y = y0;
        while y <= y1 {
            let yu = y.max(0) as u32;
            y += 1;
            let Some((from, to)) = Self::row_slice(&range, yu, m.cols as u16) else {
                continue;
            };
            let key = format!("{from},{to}");
            if self
                .selection_cache
                .get(&yu)
                .map(|rows| rows.contains_key(&key))
                .unwrap_or(false)
            {
                continue;
            }
            let Some(engine_y) = self.engine_row_for_logical(yu, effects) else {
                continue;
            };
            let er = ScreenRange {
                start: ScreenPoint { x: from, y: engine_y },
                end: ScreenPoint { x: to, y: engine_y },
            };
            let text = self.try_session(effects, |s| s.text_of(er));
            let continues = self
                .try_session(effects, |s| s.row_continues(engine_y))
                .flatten();
            let Some(text) = text else {
                return; // dead engine: fail() already recorded
            };
            self.selection_cache
                .entry(yu)
                .or_default()
                .insert(key, SelectionCacheEntry { text, continues, strikes: 0 });
        }
    }

    /// recompute cached slice text for rows still inside the
    /// reported viewport — heals entries written while scroll
    /// metrics and frame content were briefly inconsistent. Rows that
    /// left the viewport keep their last captured text: scrollback
    /// lines are immutable once written (issue #1636).
    ///
    /// Row identity (issue #1636 audit): upstream exposes only
    /// `{offset_from_bottom, max_offset_from_bottom, viewport_rows}` —
    /// no scrollback generation — so an append+prune at the scrollback
    /// cap leaves `max` unchanged while every kept row shifts one
    /// position. Scrollback rows (`y < max`) are immutable by contract,
    /// so a cached scrollback row whose re-read differs is a candidate
    /// identity break — but attach frames carry no scroll identity, so
    /// one re-read can still observe pre-scroll content. The break is
    /// trusted only after the mismatch persists across two settled
    /// revalidations (strikes reset on every offset change); then the
    /// whole cache and any selection anchored in it are dropped,
    /// matching the shrink/`viewport_rows` path. Screen rows
    /// (`y >= max`) repaint legitimately and are only refreshed.
    fn revalidate_selection_cache(&mut self, effects: &mut Vec<SurfaceEffect>) {
        let Some(hs) = self.frame_scroll else {
            return;
        };
        if self.selection_cache.is_empty() {
            return;
        }
        let mut cache = std::mem::take(&mut self.selection_cache);
        let top = hs.max - hs.offset;
        let hist = self.try_session(effects, |s| s.history());
        let Some(hist) = hist else {
            self.selection_cache = cache;
            return;
        };
        for (y, slices) in cache.iter_mut() {
            let rel = *y as i64 - top;
            if rel < 0 || rel >= hs.viewport_rows {
                continue;
            }
            let ey = hist.viewport_top as i64 + rel;
            if ey < 0 || ey as u64 >= hist.total {
                continue;
            }
            let engine_y = ey as u32;
            let scrollback_row = (*y as i64) < hs.max;
            if self.scroll_suppressed && !scrollback_row {
                continue;
            }
            for (key, entry) in slices.iter_mut() {
                let Some((from, to)) = key.split_once(',').and_then(|(a, b)| {
                    Some((a.parse::<u16>().ok()?, b.parse::<u16>().ok()?))
                }) else {
                    continue;
                };
                let er = ScreenRange {
                    start: ScreenPoint { x: from, y: engine_y },
                    end: ScreenPoint { x: to, y: engine_y },
                };
                let text = self.try_session(effects, |s| s.text_of(er));
                let continues = self
                    .try_session(effects, |s| s.row_continues(engine_y))
                    .flatten();
                let Some(text) = text else {
                    self.selection_cache = cache;
                    return;
                };
                if scrollback_row
                    && (entry.text != text || entry.continues != continues)
                {
                    // A mismatch can be a real identity shift
                    // (append+prune at the scrollback cap) or simply
                    // engine content that still lags the reported
                    // metrics — attach frames carry no scroll identity,
                    // so a write-count gate cannot prove freshness
                    // (issue #1636 audit, observed as a mid-gesture
                    // selection drop on edge auto-scroll). Strikes reset
                    // on every offset change, so only a mismatch that
                    // survives a settled viewport twice in a row is
                    // trusted as an identity break; transient lag
                    // resolves on the next frame.
                    entry.strikes += 1;
                    if entry.strikes >= 2 {
                        self.selection_cache = cache;
                        self.invalidate_selection(effects);
                        return;
                    }
                    continue;
                }
                entry.strikes = 0;
                entry.text = text;
                entry.continues = continues;
            }
        }
        self.selection_cache = cache;
    }

    // ---- scroll-binding verification (issue #1636 audit) -------------------
    //
    // `pane.scroll_changed` is a `pane.get` poll on the events
    // connection and attach `Terminal` frames arrive on a different
    // socket, so neither ordering is guaranteed and frames carry no
    // scroll identity. `host_scroll` therefore stays the *reported*
    // set (scrollbar, scroll requests, invalidation) while
    // `frame_scroll` — the set display projection, pointer hit-testing
    // and copy resolution use — only moves when engine content proves
    // it: accumulated logical-row `text_of` probes must agree with the
    // candidate window. Until then overlays are suppressed so no paint
    // pairs new chars with a stale projection.

    /// whether scroll-binding verification can run — only the snapshot
    /// attach engine (no kept scrollback) holds exactly the reported
    /// viewport, so only there do logical rows resolve to engine rows
    /// deterministically. Local-history engines keep the eager-adopt
    /// contract: their content is not the host viewport at all.
    fn binding_verifiable(&mut self, effects: &mut Vec<SurfaceEffect>) -> bool {
        self.try_session(effects, |s| s.history())
            .map(|h| h.scrollback == 0)
            .unwrap_or(false)
    }

    /// compare engine content against candidate metrics `m`: resolve
    /// every accumulated probe to the engine row `m` puts at that
    /// logical row and compare full-row text. Scrollback probes are
    /// immutable, so one contradiction is `Mismatch`; `Match` needs at
    /// least one non-blank agreement (one scrollback probe, or two
    /// screen probes — a lone screen row can coincide); everything
    /// else — no probes, no resolvable rows, only blanks — is
    /// `Unknown` and must never be read as proof.
    fn check_scroll_content(
        &mut self,
        m: &HostScroll,
        effects: &mut Vec<SurfaceEffect>,
    ) -> ScrollCheck {
        let Some(hist) = self.try_session(effects, |s| s.history()) else {
            return ScrollCheck::Unknown;
        };
        let Some(metrics) = self.metrics else {
            return ScrollCheck::Unknown;
        };
        let cols = metrics.cols as u16;
        // Repeated rows can agree at several offsets. Check every visible
        // selected slice, including rows between the sampled anchors.
        if let Some(range) = self.selection {
            let top = m.max - m.offset;
            let lo = i64::from(range.start.y.min(range.end.y)).max(top);
            let hi = i64::from(range.start.y.max(range.end.y)).min(top + m.viewport_rows - 1);
            for y in lo..=hi {
                let Some((from, to)) = Self::row_slice(&range, y as u32, cols) else {
                    continue;
                };
                let key = format!("{from},{to}");
                let Some(entry) = self.selection_cache.get(&(y as u32)).and_then(|r| r.get(&key)) else {
                    continue;
                };
                let row = (hist.viewport_top as i64 + y - top) as u32;
                let slice = ScreenRange {
                    start: ScreenPoint { x: from, y: row },
                    end: ScreenPoint { x: to, y: row },
                };
                match self.provider.with_session(|s| s.text_of(slice)) {
                    Ok(text) if text == entry.text => {}
                    Ok(_) => return ScrollCheck::Mismatch,
                    Err(e) => {
                        self.fail(&e, effects);
                        return ScrollCheck::Mismatch;
                    }
                }
            }
        }
        let probes = std::mem::take(&mut self.scroll_probes);
        let mut resolved = 0u32;
        let mut non_blank = 0u32;
        let mut scrollback_matched = 0u32;
        let mut screen_matched = 0u32;
        let mut contradicted = false;
        for (y, probe) in &probes {
            let rel = *y as i64 - (m.max - m.offset);
            if rel < 0 || rel >= m.viewport_rows {
                continue;
            }
            let ey = hist.viewport_top as i64 + rel;
            if ey < 0 || ey as u64 >= hist.total {
                continue;
            }
            resolved += 1;
            let er = ScreenRange {
                start: ScreenPoint { x: 0, y: ey as u32 },
                end: ScreenPoint {
                    x: cols.saturating_sub(1),
                    y: ey as u32,
                },
            };
            let Some(got) = self.try_session(effects, |s| s.text_of(er)) else {
                self.scroll_probes = probes;
                return ScrollCheck::Unknown;
            };
            if probe.text.is_empty() {
                // blank rows match anywhere — they carry no evidence
                continue;
            }
            non_blank += 1;
            if got == probe.text {
                if probe.scrollback {
                    scrollback_matched += 1;
                } else {
                    screen_matched += 1;
                }
            } else if probe.scrollback {
                contradicted = true;
            }
        }
        self.scroll_probes = probes;
        if resolved == 0 {
            return ScrollCheck::Unknown;
        }
        if contradicted {
            return ScrollCheck::Mismatch;
        }
        if scrollback_matched > 0 || screen_matched >= 2 {
            return ScrollCheck::Match;
        }
        // every non-blank anchor contradicts: the engine viewport holds
        // wholesale different content — a scroll transit or a real
        // repaint, never ordinary row noise. Treat it like a
        // contradiction so overlays suppress instead of projecting a
        // stale window; repaints of identical text still match above.
        if non_blank > 0 && scrollback_matched + screen_matched == 0 {
            return ScrollCheck::Mismatch;
        }
        ScrollCheck::Unknown
    }

    /// (re)capture full-row text anchors for the confirmed viewport —
    /// up to eight evenly spaced logical rows plus whatever earlier
    /// anchors are still near the window. Runs only while the binding
    /// is clean, so anchors always describe content the confirmed
    /// metrics actually produced.
    fn capture_scroll_probes(&mut self, effects: &mut Vec<SurfaceEffect>) {
        let (Some(f), Some(m)) = (self.frame_scroll, self.metrics) else {
            return;
        };
        // suppressed means content is not proven to sit on the
        // confirmed window — anchoring now would poison verification
        if self.scroll_suppressed {
            return;
        }
        let top = f.max - f.offset;
        let vr = f.viewport_rows.max(1);
        let cols = m.cols as u16;
        let mut seen = std::collections::HashSet::new();
        for i in 0..8i64 {
            let y = top + (i * (vr - 1)) / 7;
            if !seen.insert(y) {
                continue;
            }
            let yu = y.max(0) as u32;
            let Some(engine_y) = self.engine_row_for_logical(yu, effects) else {
                continue;
            };
            let er = ScreenRange {
                start: ScreenPoint { x: 0, y: engine_y },
                end: ScreenPoint {
                    x: cols.saturating_sub(1),
                    y: engine_y,
                },
            };
            let Some(text) = self.try_session(effects, |s| s.text_of(er)) else {
                return;
            };
            let scrollback = (yu as i64) < f.max;
            self.scroll_probes.insert(
                yu,
                ScrollProbe { text, scrollback },
            );
        }
        // bound the anchor set to the neighbourhood future scrolls can
        // reach; distant anchors can never resolve anyway
        let lo = top - vr * 8;
        let hi = top + vr * 2;
        self.scroll_probes
            .retain(|y, _| *y as i64 >= lo && *y as i64 <= hi);
        if self.scroll_probes.len() > 160 {
            // pathological growth — drop everything and let the next
            // quiet write rebuild a fresh, small anchor set
            self.scroll_probes.clear();
        }
    }

    /// adopt `next` as the content-confirmed metric set: move the frame
    /// binding, drop any pending candidate and re-issue the renderer
    /// shift when it moved. Overlay suppression is the caller's decision:
    /// a content-verified bind clears it, a bounded-fallback bind keeps
    /// it until engine content proves the adopted window
    fn bind_frame_scroll(&mut self, next: HostScroll, effects: &mut Vec<SurfaceEffect>) {
        let old_shift = self.frame_scroll.map(|f| f.shift);
        self.frame_scroll = Some(next);
        self.pending_scroll = None;
        self.pending_quiet_writes = 0;
        self.pending_ticks = 0;
        if old_shift != Some(next.shift) {
            effects.push(SurfaceEffect::RenderSetViewportShift { shift: next.shift });
        }
        self.schedule(effects);
    }

    /// hide selection/highlight projections while the frame binding
    /// is unverified — the stored logical ranges are untouched, so a
    /// later bind restores them verbatim
    fn set_scroll_suppressed(&mut self, on: bool, effects: &mut Vec<SurfaceEffect>) {
        if self.scroll_suppressed == on {
            return;
        }
        self.scroll_suppressed = on;
        self.suppressed_ticks = 0;
        if on {
            if self.selection.is_some() {
                effects.push(SurfaceEffect::RenderSetSelection { range: None });
            }
            if !self.highlight_ranges.is_empty() {
                effects.push(SurfaceEffect::RenderSetHighlights { ranges: Vec::new() });
            }
            effects.push(SurfaceEffect::RenderSelectionFx {
                kind: "cancel",
                range: None,
            });
            self.schedule(effects);
        }
    }

    /// re-emit the stored overlay ranges after a suppression lifts —
    /// the renderer projects them under the current frame shift, so
    /// they land on the same logical rows they always covered
    fn restore_scroll_overlays(&mut self, effects: &mut Vec<SurfaceEffect>) {
        if let Some(sel) = self.selection {
            effects.push(SurfaceEffect::RenderSetSelection {
                range: Some(range_json(sel)),
            });
        }
        if !self.highlight_ranges.is_empty() {
            effects.push(SurfaceEffect::RenderSetHighlights {
                ranges: ranges_json(&self.highlight_ranges),
            });
        }
    }

    /// lift a drift suppression once content provably matches the
    /// confirmed window again — used when a pending report's frame
    /// turns out to be a stale in-flight repaint
    fn clear_scroll_suppressed(&mut self, effects: &mut Vec<SurfaceEffect>) {
        if !self.scroll_suppressed {
            return;
        }
        self.scroll_suppressed = false;
        self.suppressed_ticks = 0;
        self.restore_scroll_overlays(effects);
        self.schedule(effects);
    }

    /// per-write scroll-binding step: resolve a pending report against
    /// arriving frames, detect content drift ahead of its report, and
    /// keep cache/probe maintenance behind the quiet gate
    fn advance_scroll_binding(&mut self, effects: &mut Vec<SurfaceEffect>) {
        if !self.binding_verifiable(effects) {
            // eager-adopt fallback for non-snapshot engines: reported
            // metrics are the only truth available (pre-audit contract)
            if let Some(next) = self.pending_scroll {
                self.bind_frame_scroll(next, effects);
                self.clear_scroll_suppressed(effects);
            }
            return;
        }
        if let Some(pending) = self.pending_scroll {
            self.pending_quiet_writes += 1;
            match self.check_scroll_content(&pending, effects) {
                ScrollCheck::Match => {
                    // the pending report's viewport frame landed — a
                    // verified bind is also the moment fresh anchors
                    // are guaranteed correct, so re-capture them for
                    // the next report (idle panes stall the quiet-write
                    // gate, which would leave the next scroll
                    // unverifiable and suppress overlays for a full
                    // tick timeout)
                    self.bind_frame_scroll(pending, effects);
                    self.clear_scroll_suppressed(effects);
                    self.capture_scroll_probes(effects);
                    return;
                }
                ScrollCheck::Mismatch => {
                    // a stale in-flight frame or an intermediate scroll
                    // position: if content provably sits on the
                    // confirmed window again the paint is consistent
                    // and overlays may return while the real frame is
                    // still in flight
                    if let Some(f) = self.frame_scroll {
                        if matches!(
                            self.check_scroll_content(&f, effects),
                            ScrollCheck::Match
                        ) {
                            self.clear_scroll_suppressed(effects);
                            self.capture_scroll_probes(effects);
                        } else {
                            self.set_scroll_suppressed(true, effects);
                        }
                    }
                }
                ScrollCheck::Unknown => {
                    self.set_scroll_suppressed(true, effects);
                }
            }
            // bounded fallback: adopt the latest reported metrics when
            // verification cannot converge — write counts bound the
            // wait but never prove identity, so the adopted window
            // stays suppressed until a frame's content verifies it
            if self.pending_quiet_writes >= SCROLL_QUIET_WRITES {
                if let Some(h) = self.host_scroll {
                    self.bind_frame_scroll(h, effects);
                    self.set_scroll_suppressed(true, effects);
                }
            }
            return;
        }
        if self.scroll_suppressed {
            // drift suppression with no pending report: re-check on
            // every frame so content that settles back onto the
            // confirmed window restores overlays immediately; the
            // tick timeout covers drift no report ever resolves
            if let Some(f) = self.frame_scroll {
                if self.check_scroll_content(&f, effects) == ScrollCheck::Match {
                    self.clear_scroll_suppressed(effects);
                    self.capture_scroll_probes(effects);
                }
            }
            return;
        }
        // drift detection: content moved without its report yet — the
        // frame-first ordering. Selected text is binding evidence even
        // on a mutable screen; unrelated screen noise is not.
        if let Some(f) = self.frame_scroll {
            if matches!(
                self.check_scroll_content(&f, effects),
                ScrollCheck::Mismatch
            ) {
                self.set_scroll_suppressed(true, effects);
            }
        }
    }

    /// per-tick bounds for the two waits `write()` cannot see on an
    /// idle pane: a pending report whose frame never arrives, and a
    /// drift suppression no scroll report ever resolves
    fn advance_scroll_ticks(&mut self, effects: &mut Vec<SurfaceEffect>) {
        if self.pending_scroll.is_some() {
            self.pending_ticks += 1;
            if self.pending_ticks >= SCROLL_PENDING_MAX_TICKS {
                if let Some(h) = self.host_scroll {
                    self.bind_frame_scroll(h, effects);
                    self.set_scroll_suppressed(true, effects);
                }
            }
        }
        if self.scroll_suppressed && self.pending_scroll.is_none() {
            self.suppressed_ticks += 1;
            if self.suppressed_ticks >= SCROLL_SUPPRESS_MAX_TICKS
                && self.selection.is_none()
            {
                // No scroll report ever arrived, so the reported metrics
                // stand — the open question is only row identity, and
                // that is settled by evidence (the strike path drops a
                // selection whose cached rows contradict), never by
                // tick count. While a selection still covers rows the
                // binding stays suppressed: restoring it now could
                // paint or copy whatever content drifted into its
                // place, and a delayed report must still be able to
                // restore the original selection verbatim. Once no
                // selection remains, stale highlights are invalidated
                // rather than repainted on the wrong rows, the anchors
                // rebuild on the content actually present, and the
                // suppression lifts (issue #1636 audit).
                self.invalidate_selection(effects);
                self.clear_scroll_suppressed(effects);
                self.capture_scroll_probes(effects);
            }
        }
    }

    /// the canonical text of `range`: live `text_of` on local kept
    /// history, cache-assembled on the snapshot attach stream. Returns
    /// `""` when a covered row has no verified text (never displayed) —
    /// callers treat it like an empty selection rather than emit wrong
    /// bytes (issue #1636).
    fn selection_text(&mut self, range: ScreenRange, effects: &mut Vec<SurfaceEffect>) -> String {
        if self.host_scroll.is_none() {
            return self
                .try_session(effects, |s| s.text_of(range))
                .unwrap_or_default();
        }
        // an unverified binding cannot prove which logical rows the
        // cache describes — report nothing rather than wrong bytes
        if self.scroll_suppressed {
            return String::new();
        }
        let Some(m) = self.metrics else {
            return String::new();
        };
        self.cache_selection_rows(range, effects);
        // user reads are the moment anchors matter most — a select-then-
        // scroll sequence verifies its next report against these
        self.capture_scroll_probes(effects);
        let lo = range.start.y.min(range.end.y);
        let hi = range.start.y.max(range.end.y);
        let mut parts: Vec<(String, bool)> = Vec::new();
        let mut y = lo;
        while y <= hi {
            let Some((from, to)) = Self::row_slice(&range, y, m.cols as u16) else {
                y += 1;
                continue;
            };
            let key = format!("{from},{to}");
            let entry = self
                .selection_cache
                .get(&y)
                .and_then(|rows| rows.get(&key));
            let Some(entry) = entry else {
                return String::new();
            };
            parts.push((entry.text.clone(), entry.continues == Some(true)));
            y += 1;
        }
        // trailing rows with no text are dropped by the engine
        // formatter; wrap continuations join without a separator
        while parts.last().map(|p| p.0.is_empty()).unwrap_or(false) {
            parts.pop();
        }
        let mut out = String::new();
        for (i, (text, continues)) in parts.iter().enumerate() {
            if i > 0 && !continues {
                out.push('\n');
            }
            out.push_str(text);
        }
        out
    }

    fn send_structured_mouse(
        &mut self,
        action: &'static str,
        button: Option<MouseButton>,
        point: ScreenPoint,
        modifiers: u8,
        effects: &mut Vec<SurfaceEffect>,
    ) {
        let Some((column, row)) = self.attach_cell(point) else {
            return;
        };
        if self.has_on_mouse {
            effects.push(SurfaceEffect::MouseReport {
                action,
                button: button.map(button_name),
                column,
                row,
                modifiers,
            });
            return;
        }
        // engine-encoded fallback: no "moved" action, no buttonless report
        if action == "moved" || button.is_none() {
            return;
        }
        let mouse_action = match action {
            "press" => MouseAction::Press,
            "release" => MouseAction::Release,
            _ => MouseAction::Motion,
        };
        self.send_mouse(mouse_action, button, point, modifiers, effects);
    }

    fn emit(&self, bytes: &[u8], effects: &mut Vec<SurfaceEffect>) {
        if bytes.is_empty() || self.read_only {
            return;
        }
        effects.push(SurfaceEffect::Input { hex: hex(bytes) });
    }

    fn fail_str(&mut self, message: &str, effects: &mut Vec<SurfaceEffect>) {
        if self.dead {
            return;
        }
        self.dead = true;
        self.dead_message = Some(message.to_string());
        effects.push(SurfaceEffect::Dead {
            message: message.to_string(),
        });
    }

    fn fail(&mut self, error: &str, effects: &mut Vec<SurfaceEffect>) {
        self.fail_str(error, effects);
    }

    /// session call wrapper: run fn, convert errors into a dead effect
    fn try_session<T>(
        &mut self,
        effects: &mut Vec<SurfaceEffect>,
        f: impl FnOnce(&mut GhosttySession) -> Result<T, String>,
    ) -> Option<T> {
        match self.provider.with_session(|s| f(s)) {
            Ok(v) => Some(v),
            Err(e) => {
                self.fail(&e, effects);
                None
            }
        }
    }

    fn schedule(&self, effects: &mut Vec<SurfaceEffect>) {
        if self.disposed {
            return;
        }
        effects.push(SurfaceEffect::Schedule);
    }

    // ---- public surface (mirrors SurfaceCore) ------------------------------------

    /// attach bytes exactly as they arrived
    pub fn write(&mut self, data: &[u8]) -> CoreResult {
        let mut effects = Vec::new();
        if let Err(e) = self.provider.with_session(|s| s.write(data)) {
            self.fail(&e, &mut effects);
            return void_result(effects);
        }
        // resolve the scroll binding against the frame that just
        // landed, then — once metrics have been quiet across
        // `SCROLL_QUIET_WRITES` frames and no candidate is in flight —
        // maintain the selection cache and refresh content anchors
        // (issue #1636 audit)
        if self.host_scroll.is_some() {
            self.scroll_quiet_writes += 1;
            self.advance_scroll_binding(&mut effects);
            // cache revalidation also runs under a *settled* drift
            // suppression: a scrollback-cap prune shifts row identity
            // without any report, and the strikes are the only detector
            // — but only once the report poll window has passed, since
            // earlier mismatches can still be in-flight scroll frames.
            // `cache_selection_rows`/`capture_scroll_probes` keep their
            // own suppression gates.
            if self.scroll_quiet_writes >= SCROLL_QUIET_WRITES
                && self.pending_scroll.is_none()
                && (!self.scroll_suppressed
                    || self.suppressed_ticks >= SCROLL_STRIKE_MIN_TICKS)
            {
                self.revalidate_selection_cache(&mut effects);
                if let Some(sel) = self.selection {
                    self.cache_selection_rows(sel, &mut effects);
                }
                self.capture_scroll_probes(&mut effects);
            }
        }
        self.schedule(&mut effects);
        void_result(effects)
    }

    /// the current selection in logical kept-row coordinates (TS
    /// `selectionRange` getter; issue #1636)
    pub fn selection_range(&self) -> Option<ScreenRange> {
        self.selection
    }

    /// whether display/pointer/copy consumers are suppressed while the
    /// scroll binding is unverified (issue #1636 audit) — diagnostics
    pub fn scroll_suppressed(&self) -> bool {
        self.scroll_suppressed
    }

    /// Whether a pointer gesture is in flight — an active select/mouse
    /// drag or the post-release commit settle (issue #639 keeps `drag`
    /// alive through settle). Hosts use it for capture/diagnostics.
    pub fn drag_active(&self) -> bool {
        self.drag.is_some()
    }

    /// the selection range worth a transient response — a collapsed point
    /// never painted, so it earns no fx (issue #441; TS `paintedSelection`)
    fn painted_selection(&self) -> Option<ScreenRange> {
        self.selection.filter(|r| !range_empty(*r))
    }

    pub fn get_selection_text(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        let Some(sel) = self.selection else {
            return result(effects, Value::String(String::new()));
        };
        let text = self.selection_text(sel, &mut effects);
        result(effects, Value::String(text))
    }

    pub fn clear_selection(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        if self.selection.is_none() {
            return void_result(effects);
        }
        let cleared = self.painted_selection();
        self.selection = None;
        self.selection_head = None;
        effects.push(SurfaceEffect::RenderSetSelection { range: None });
        effects.push(SurfaceEffect::SelectionChange { text: None });
        // the fade-out is only offered when the cleared range's history
        // coordinates still identify the same content (issue #441)
        if let Some(range) = cleared {
            effects.push(SurfaceEffect::RenderSelectionFx {
                kind: "clear",
                range: Some(range_json(range)),
            });
        }
        self.schedule(&mut effects);
        void_result(effects)
    }

    /// scroll the kept history: positive rows move the viewport up, 0 returns
    /// to the newest rows
    pub fn scroll_to(&mut self, rows_above_bottom: i64) -> CoreResult {
        let mut effects = Vec::new();
        let history = match self.provider.with_session(|s| s.history()) {
            Ok(h) => h,
            Err(e) => {
                self.fail(&e, &mut effects);
                return void_result(effects);
            }
        };
        let max = history.scrollback as i64;
        let next = rows_above_bottom.clamp(0, max);
        if next == self.scroll_offset {
            return void_result(effects);
        }
        self.scroll_offset = next;
        self.viewport_version += 1;
        match self
            .provider
            .with_session(|s| s.scroll_from_bottom(next as i32))
        {
            Ok(()) => {}
            Err(e) => {
                self.fail(&e, &mut effects);
                return void_result(effects);
            }
        }
        effects.push(SurfaceEffect::RenderInvalidate);
        effects.push(SurfaceEffect::Scroll { rows: next });
        self.schedule(&mut effects);
        void_result(effects)
    }

    pub fn scroll_by(&mut self, lines: i64) -> CoreResult {
        let next = self.scroll_offset + lines;
        self.scroll_to(next)
    }

    pub fn scroll_to_bottom(&mut self) -> CoreResult {
        self.scroll_to(0)
    }

    // ---- scrollback copy mode (issue #1265) --------------------------------

    fn scrollback_dims(&self) -> Option<scrollback_mode::ScrollbackDims> {
        self.metrics.map(|m| scrollback_mode::ScrollbackDims {
            cols: m.cols,
            rows: m.rows,
        })
    }

    /// Whether the surface is currently in scrollback copy mode —
    /// hosts route every key to [`Self::scrollback_key`] while true.
    pub fn scrollback_active(&self) -> bool {
        self.scrollback.is_active()
    }

    /// Enter copy mode (herdr `enter_copy_mode`). Requires `measure` to
    /// have run — the cursor/viewport anchor needs real cell dims.
    pub fn enter_scrollback_mode(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        let Some(dims) = self.scrollback_dims() else {
            return void_result(effects);
        };
        match self.scrollback.enter(&mut self.provider, dims) {
            Ok(()) => {
                effects.push(SurfaceEffect::ScrollbackMode { active: true });
                // herdr enter_copy_mode drops any live text selection —
                // the copy selection is the only selection in mode.
                if self.selection.is_some() {
                    self.selection = None;
                    self.selection_head = None;
                    effects.push(SurfaceEffect::RenderSetSelection { range: None });
                    effects.push(SurfaceEffect::SelectionChange { text: None });
                }
                self.schedule(&mut effects);
            }
            Err(e) => self.fail(&e, &mut effects),
        }
        void_result(effects)
    }

    /// Route one copy-mode key. The caller has already confirmed
    /// [`Self::scrollback_active`]; every key is swallowed by the model
    /// (herdr modal contract). `key` uses the shared
    /// [`scrollback_mode::CopyKey`] vocabulary.
    pub fn scrollback_key(&mut self, key: &scrollback_mode::CopyKey) -> CoreResult {
        let mut effects = Vec::new();
        let Some(dims) = self.scrollback_dims() else {
            return void_result(effects);
        };
        let events = match self.scrollback.key(&mut self.provider, dims, key) {
            Ok(ev) => ev,
            Err(e) => {
                self.fail(&e, &mut effects);
                return void_result(effects);
            }
        };
        for ev in events {
            match ev {
                scrollback_mode::ScrollbackEvent::Scroll { rows_above_bottom } => {
                    // scroll_to emits its own Scroll + RenderInvalidate
                    let r = self.scroll_to(rows_above_bottom);
                    effects.extend(r.effects);
                }
                scrollback_mode::ScrollbackEvent::Repaint => {
                    effects.push(SurfaceEffect::RenderInvalidate);
                }
                scrollback_mode::ScrollbackEvent::Exit { yank } => {
                    effects.push(SurfaceEffect::ScrollbackMode { active: false });
                    if let Some(range) = yank {
                        match self.provider.with_session(|s| s.text_of(range)) {
                            Ok(text) if !text.is_empty() => {
                                effects.push(SurfaceEffect::ScrollbackYank { text });
                            }
                            Ok(_) => {}
                            Err(e) => self.fail(&e, &mut effects),
                        }
                    }
                }
            }
        }
        self.schedule(&mut effects);
        void_result(effects)
    }

    /// Leave scrollback copy mode without yanking — the plain `q` path:
    /// restores `entry_offset_from_bottom` and emits `ScrollbackMode
    /// { active: false }`. Hosts use this for the single-owner handoff
    /// (entering on another pane exits this one first, herdr
    /// `enter_copy_mode` contract).
    pub fn exit_scrollback_mode(&mut self) -> CoreResult {
        if !self.scrollback.is_active() {
            return void_result(Vec::new());
        }
        self.scrollback_key(&scrollback_mode::CopyKey::Char('q'))
    }

    /// Per-frame reconcile for non-key updates (attach output, wheel,
    /// resize): resolves tracked row pins into deterministic remaps,
    /// drops components whose rows were discarded and re-syncs the
    /// viewport offset. Returns effects only when visible state moved.
    pub fn scrollback_frame(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        let Some(dims) = self.scrollback_dims() else {
            return void_result(effects);
        };
        if !self.scrollback.is_active() {
            return void_result(effects);
        }
        match self.scrollback.reconcile_frame(&mut self.provider, dims) {
            Ok(true) => {
                effects.push(SurfaceEffect::RenderInvalidate);
                self.schedule(&mut effects);
            }
            Ok(false) => {}
            Err(e) => self.fail(&e, &mut effects),
        }
        void_result(effects)
    }

    /// Overlay data for the current frame — `None` when inactive. The
    /// renderer maps absolute kept rows through the engine viewport
    /// exactly like selection/search washes.
    pub fn scrollback_snapshot(&mut self) -> Option<ScrollbackSnapshotJson> {
        let dims = self.scrollback_dims()?;
        let snap = self.scrollback.snapshot(&mut self.provider, dims).ok()??;
        Some(ScrollbackSnapshotJson::from(snap))
    }

    // ---- keyboard scroll / selection (issue #1255) ------------------------
    //
    // Ghostty's default binds give the keyboard a complete scroll and
    // selection surface (`super+page_*`, `super+home/end`, `super+j`,
    // `super+a`, `shift+arrow/page/home/end` → `adjust_selection`). These
    // methods are the surface half: scroll requests emit
    // `ScrollViewportRequest` so the host moves the *authoritative* viewport
    // (`pane.scroll`/`terminal_scroll`, the same path wheel gestures
    // take) instead of the engine-local `scroll_to` fallback — an
    // observe pane must never scroll its local engine. Selection
    // operations mutate the local selection state exactly like pointer
    // drags do.

    /// rows above the bottom the viewport currently shows — the host's
    /// authoritative offset when known (observe mode), else the local
    /// engine scroll offset
    fn current_offset(&self) -> i64 {
        self.host_scroll
            .map(|h| h.offset)
            .unwrap_or(self.scroll_offset)
    }

    /// the largest rows-above-bottom offset the viewport can reach
    fn max_offset(&mut self, effects: &mut Vec<SurfaceEffect>) -> Option<i64> {
        if let Some(h) = self.host_scroll {
            return Some(h.max);
        }
        self.try_session(effects, |s| s.history())
            .map(|h| h.scrollback as i64)
    }

    /// viewport rows — host-reported when known, else the measured grid
    fn viewport_rows(&self) -> i64 {
        self.host_scroll
            .map(|h| h.viewport_rows)
            .or_else(|| self.metrics.map(|m| m.rows as i64))
            .unwrap_or(24)
    }

    /// emit a `ScrollViewportRequest` request when `rows` differs from the
    /// current authoritative offset
    fn request_scroll_viewport(&mut self, rows: i64, effects: &mut Vec<SurfaceEffect>) {
        let rows = rows.max(0);
        if rows == self.current_offset() {
            return;
        }
        effects.push(SurfaceEffect::ScrollViewportRequest { rows });
        self.schedule(effects);
    }

    /// Ghostty `scroll_page_up`/`scroll_page_down`: one viewport of
    /// history per press, clamped at both ends.
    pub fn scroll_page(&mut self, up: bool) -> CoreResult {
        let mut effects = Vec::new();
        let Some(max) = self.max_offset(&mut effects) else {
            return void_result(effects);
        };
        let page = self.viewport_rows();
        let cur = self.current_offset();
        let target = if up {
            (cur + page).min(max)
        } else {
            (cur - page).max(0)
        };
        self.request_scroll_viewport(target, &mut effects);
        void_result(effects)
    }

    /// Ghostty `scroll_to_top`: jump to the oldest kept row.
    pub fn scroll_viewport_top(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        if let Some(max) = self.max_offset(&mut effects) {
            self.request_scroll_viewport(max, &mut effects);
        }
        void_result(effects)
    }

    /// Ghostty `scroll_to_bottom`: return to the live screen.
    pub fn scroll_viewport_bottom(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        self.request_scroll_viewport(0, &mut effects);
        void_result(effects)
    }

    /// Ghostty `scroll_to_selection`: bring the selection's moving end
    /// into the viewport — top-aligned when it sits above, bottom-aligned
    /// when below (Surface.zig:5786-5802). Returns `false` when there is
    /// no selection so the host can let the key fall through like
    /// Ghostty's `return false`.
    pub fn scroll_to_selection(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        let Some(head) = self.selection_head.or_else(|| {
            self.selection.map(|r| r.end)
        }) else {
            return result(effects, Value::Bool(false));
        };
        if let Some(target) = self.scroll_target_for_point(head.y, &mut effects) {
            self.request_scroll_viewport(target, &mut effects);
        }
        result(effects, Value::Bool(true))
    }

    /// rows-above-bottom offset that puts logical row `y` inside the
    /// viewport: top-align when above, bottom-align when below, `None`
    /// when already visible
    fn scroll_target_for_point(
        &mut self,
        y: u32,
        effects: &mut Vec<SurfaceEffect>,
    ) -> Option<i64> {
        let top = self.effective_viewport_top(effects)?;
        let rows = self.viewport_rows();
        let max = self.max_offset(effects)?;
        let y = y as i64;
        if self.scroll_suppressed {
            return None;
        }
        let target = if self.frame_scroll.is_some() {
            // logical space: viewport covers [max - offset,
            // max - offset + rows); solving for the offset that
            // top/bottom-aligns `y` gives offset = max - vlt'
            if y < top {
                max - y
            } else if y > top + rows - 1 {
                max - (y - rows + 1)
            } else {
                return None;
            }
        } else {
            let scrollback = self
                .try_session(effects, |s| s.history())
                .map(|h| h.scrollback as i64)?;
            if y < top {
                scrollback - y
            } else if y > top + rows - 1 {
                scrollback - (y - rows + 1)
            } else {
                return None;
            }
        };
        Some(target.clamp(0, max))
    }

    /// Ghostty `select_all` (`screens.active.selectAll`): the whole kept
    /// history — scrollback plus the live screen. On the snapshot attach
    /// stream the engine only holds the viewport, so the selectable range
    /// is the displayed logical rows (host scrollback text is
    /// unreachable — issue #1636).
    pub fn select_all(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        let Some(m) = self.metrics else {
            return void_result(effects);
        };
        // an unverified binding cannot say which logical rows the
        // viewport covers — selecting now would anchor the range to
        // rows the next bind moves away from
        if self.scroll_suppressed {
            return void_result(effects);
        }
        let range = if self.frame_scroll.is_some() {
            let Some(top) = self.effective_viewport_top(&mut effects) else {
                return void_result(effects);
            };
            let vr = self.frame_scroll.map(|h| h.viewport_rows).unwrap_or(0);
            ScreenRange {
                start: ScreenPoint {
                    x: 0,
                    y: top.max(0).min(u32::MAX as i64) as u32,
                },
                end: ScreenPoint {
                    x: (m.cols as u16).saturating_sub(1),
                    y: (top + vr - 1).max(0).min(u32::MAX as i64) as u32,
                },
            }
        } else {
            let Some(hist) = self.try_session(&mut effects, |s| s.history()) else {
                return void_result(effects);
            };
            if hist.total == 0 {
                return void_result(effects);
            }
            let last_y = (hist.total - 1).min(u32::MAX as u64) as u32;
            ScreenRange {
                start: ScreenPoint { x: 0, y: 0 },
                end: ScreenPoint {
                    x: (m.cols as u16).saturating_sub(1),
                    y: last_y,
                },
            }
        };
        self.selection = Some(range);
        self.selection_head = Some(range.end);
        effects.push(SurfaceEffect::RenderSetSelection {
            range: Some(range_json(range)),
        });
        let text = self.selection_text(range, &mut effects);
        effects.push(SurfaceEffect::SelectionChange {
            text: if text.is_empty() {
                None
            } else {
                Some(text)
            },
        });
        self.schedule(&mut effects);
        void_result(effects)
    }

    /// `write_screen_file`/`write_scrollback_file`/`write_selection_file`
    /// emit=copy (issue #1276): resolve the dump's kept-row range and hand
    /// the canonical `text_of` text to the host as a `WriteFile` effect.
    /// Kept-row coordinates match `select_all`: scrollback rows precede
    /// the screen rows, so the screen occupies `[scrollback, total)` and
    /// the scrollback dump `[0, scrollback)`. An empty dump or a missing
    /// selection emits nothing — like Ghostty's UNAVAILABLE read, the
    /// chord stays consumed.
    fn write_file_dump(&mut self, loc: WriteFileLoc, effects: &mut Vec<SurfaceEffect>) {
        let text = match loc {
            WriteFileLoc::Selection => {
                let Some(sel) = self.selection else {
                    return;
                };
                Some(self.selection_text(sel, effects))
            }
            WriteFileLoc::Screen | WriteFileLoc::Scrollback => {
                let Some(m) = self.metrics else {
                    return;
                };
                let Some(hist) = self.try_session(effects, |s| s.history()) else {
                    return;
                };
                let (start_y, end_y) = match loc {
                    WriteFileLoc::Scrollback => (0u64, hist.scrollback as u64),
                    _ => (hist.scrollback as u64, hist.total),
                };
                if end_y <= start_y {
                    return;
                }
                let last_y = (end_y - 1).min(u32::MAX as u64) as u32;
                let range = ScreenRange {
                    start: ScreenPoint {
                        x: 0,
                        y: start_y.min(u32::MAX as u64) as u32,
                    },
                    end: ScreenPoint {
                        x: (m.cols as u16).saturating_sub(1),
                        y: last_y,
                    },
                };
                self.try_session(effects, |s| s.text_of(range))
            }
        };
        if let Some(text) = text {
            if !text.is_empty() {
                effects.push(SurfaceEffect::WriteFile { text });
            }
        }
    }

    /// Ghostty `adjust_selection` directions (Selection.zig:380-492).
    /// The moving end (`selection_head`) advances; the other endpoint
    /// stays anchored. Returns `false` — host falls through to the pane —
    /// when there is no selection, matching Ghostty's early `return
    /// false`. Cell-exact text skipping (ghostty's `cellIterator` walks
    /// to the next *text* cell) is approximated geometrically; blank-cell
    /// skipping only applies to the vertical `Down`/`End` scans below.
    pub fn adjust_selection(&mut self, adj: SelectionAdjust) -> CoreResult {
        let mut effects = Vec::new();
        let Some(range) = self.selection else {
            return result(effects, Value::Bool(false));
        };
        let Some(m) = self.metrics else {
            return result(effects, Value::Bool(false));
        };
        let cols = m.cols as u16;
        // logical kept-row space: without a host viewport it is the
        // engine's kept rows; with one it is `max + viewport_rows` rows
        // whose screen page starts at logical `max` (issue #1636)
        let (total, scrollback, max_y): (u64, i64, u32) = if let Some(hs) = self.host_scroll {
            let total = (hs.max + hs.viewport_rows).max(1) as u64;
            (
                total,
                hs.max,
                ((total - 1).min(u64::from(u32::MAX))) as u32,
            )
        } else {
            let Some(hist) = self.try_session(&mut effects, |s| s.history()) else {
                return result(effects, Value::Bool(false));
            };
            (
                hist.total.max(1),
                hist.scrollback as i64,
                ((hist.total - 1).min(u64::from(u32::MAX))) as u32,
            )
        };

        let head = self.selection_head.unwrap_or(range.end);
        let anchor = if head == range.start { range.end } else { range.start };
        let vp_rows = self.viewport_rows().max(1) as u32;

        let mut next = head;
        match adj {
            SelectionAdjust::Left => {
                if next.x > 0 {
                    next.x -= 1;
                } else if next.y > 0 {
                    next.y -= 1;
                    next.x = cols.saturating_sub(1);
                }
            }
            SelectionAdjust::Right => {
                if next.x + 1 < cols {
                    next.x += 1;
                } else if (next.y as u64) < total - 1 {
                    next.y += 1;
                    next.x = 0;
                }
            }
            SelectionAdjust::Up => {
                if next.y > 0 {
                    next.y -= 1;
                } else {
                    next.x = 0;
                }
            }
            SelectionAdjust::Down => {
                // ghostty walks to the next row containing text; at the
                // bottom it falls back to end-of-line
                let mut y = next.y;
                let mut found = false;
                while (y as u64) + 1 < total {
                    y += 1;
                    if self.row_has_text(y, cols, &mut effects) {
                        found = true;
                        break;
                    }
                }
                if found {
                    next.y = y;
                } else {
                    next.x = cols.saturating_sub(1);
                }
            }
            SelectionAdjust::PageUp => {
                if next.y as i64 >= vp_rows as i64 {
                    next.y = next.y.saturating_sub(vp_rows);
                } else {
                    next = ScreenPoint { x: 0, y: scrollback.max(0) as u32 };
                }
            }
            SelectionAdjust::PageDown => {
                if (next.y as u64) + vp_rows as u64 >= total {
                    // ghostty `.end`: last row with text inside the screen
                    next = self.last_text_point(max_y, scrollback, cols, &mut effects);
                } else {
                    next.y += vp_rows;
                }
            }
            SelectionAdjust::Home => {
                // `.home` pins the *screen* page's top-left — the first
                // live row, not the oldest scrollback row
                next = ScreenPoint {
                    x: 0,
                    y: scrollback.clamp(0, max_y as i64) as u32,
                };
            }
            SelectionAdjust::End => {
                next = self.last_text_point(max_y, scrollback, cols, &mut effects);
            }
            SelectionAdjust::BeginningOfLine => next.x = 0,
            SelectionAdjust::EndOfLine => next.x = cols.saturating_sub(1),
        }
        next.x = next.x.min(cols.saturating_sub(1));
        next.y = next.y.min(max_y);

        let new_range = ordered(anchor, next);
        self.selection = Some(new_range);
        self.selection_head = Some(next);
        let empty = range_empty(new_range);
        effects.push(SurfaceEffect::RenderSetSelection {
            range: if empty {
                None
            } else {
                Some(range_json(new_range))
            },
        });
        let text = self.selection_text(new_range, &mut effects);
        effects.push(SurfaceEffect::SelectionChange {
            text: if text.is_empty() {
                None
            } else {
                Some(text)
            },
        });
        // ghostty scrolls the endpoint into view after every adjust
        if let Some(target) = self.scroll_target_for_point(next.y, &mut effects) {
            self.request_scroll_viewport(target, &mut effects);
        }
        self.schedule(&mut effects);
        result(effects, Value::Bool(true))
    }

    /// whether logical row `y` contains any text — the scan primitive
    /// behind `Down`'s blank-row skip and `End`'s last-text search. On
    /// the snapshot attach stream rows outside the viewport cannot be
    /// read, so they count as text (the scan stops rather than skipping
    /// content it cannot see, issue #1636).
    fn row_has_text(
        &mut self,
        y: u32,
        cols: u16,
        effects: &mut Vec<SurfaceEffect>,
    ) -> bool {
        if self.scroll_suppressed {
            return true;
        }
        let Some(engine_y) = self.engine_row_for_logical(y, effects) else {
            return true;
        };
        let range = ScreenRange {
            start: ScreenPoint { x: 0, y: engine_y },
            end: ScreenPoint {
                x: cols.saturating_sub(1),
                y: engine_y,
            },
        };
        self.try_session(effects, |s| s.text_of(range))
            .map(|t| !t.trim().is_empty())
            .unwrap_or(false)
    }

    /// ghostty `.end`: scan upward from the bottom of the screen for the
    /// last row holding text; falls back to the bottom-right cell
    fn last_text_point(
        &mut self,
        max_y: u32,
        scrollback: i64,
        cols: u16,
        effects: &mut Vec<SurfaceEffect>,
    ) -> ScreenPoint {
        let screen_top = scrollback.clamp(0, max_y as i64) as u32;
        let mut y = max_y;
        loop {
            if y < screen_top || self.row_has_text(y, cols, effects) {
                break;
            }
            if y == screen_top {
                break;
            }
            y -= 1;
        }
        ScreenPoint {
            x: cols.saturating_sub(1),
            y,
        }
    }

    /// The host's authoritative scroll offset moved (herdr
    /// `pane.scroll_changed`, issues #436/#1636) — mirror of the TS
    /// `hostScrollChanged`: selection, highlights and pointer cells live
    /// in logical kept-row space — invariant under scroll and append —
    /// so the only work here is re-projecting the renderer
    /// (`shift = offset - max`, making `viewport_top - shift` equal the
    /// logical top `max - offset`) and re-validating cached selection
    /// text against the reported metrics. A `viewport_rows`
    /// change (reflow) or a shrinking `max` (history prune) breaks row
    /// identity, so selection and highlights are dropped explicitly.
    pub fn host_scroll_changed(&mut self, info: HostScrollInfo) -> CoreResult {
        let mut effects = Vec::new();
        // every host scroll report is viewport activity for the commit
        // settle (issue #639) — even a no-op one means the pipeline is live
        self.viewport_version += 1;
        let shift = info.offset_from_bottom - info.max_offset_from_bottom;
        let next = HostScroll {
            offset: info.offset_from_bottom,
            max: info.max_offset_from_bottom,
            viewport_rows: info.viewport_rows,
            shift,
        };
        let Some(prev) = self.host_scroll else {
            self.host_scroll = Some(next);
            self.frame_scroll = Some(next);
            self.pending_scroll = None;
            self.pending_quiet_writes = 0;
            self.pending_ticks = 0;
            self.scroll_probes.clear();
            self.scroll_suppressed = false;
            self.suppressed_ticks = 0;
            self.scroll_quiet_writes = 0;
            // Coordinates captured before the host viewport was known
            // are engine kept rows; lift them into logical space:
            // logical = frameTop + (keptY - viewportTop), so a
            // snapshot engine (viewport_top 0) lifts by `max - offset`
            // while a local-history engine accounts for its own
            // scrollback offset.
            let vt = self
                .try_session(&mut effects, |s| s.history())
                .map(|h| h.viewport_top as i64)
                .unwrap_or(0);
            let lift = next.max - next.offset - vt;
            if lift != 0 {
                let up = |p: ScreenPoint| ScreenPoint {
                    x: p.x,
                    y: (p.y as i64 + lift).max(0) as u32,
                };
                if let Some(sel) = self.selection {
                    let lifted = ScreenRange {
                        start: up(sel.start),
                        end: up(sel.end),
                    };
                    self.selection = Some(lifted);
                    if let Some(h) = self.selection_head.as_mut() {
                        *h = up(*h);
                    }
                    effects.push(SurfaceEffect::RenderSetSelection {
                        range: Some(range_json(lifted)),
                    });
                }
                if !self.highlight_ranges.is_empty() {
                    self.highlight_ranges = self
                        .highlight_ranges
                        .iter()
                        .map(|r| ScreenRange {
                            start: up(r.start),
                            end: up(r.end),
                        })
                        .collect();
                    let ranges = ranges_json(&self.highlight_ranges);
                    effects.push(SurfaceEffect::RenderSetHighlights { ranges });
                }
            }
            if shift != 0 {
                effects.push(SurfaceEffect::RenderSetViewportShift { shift });
                self.schedule(&mut effects);
            }
            return void_result(effects);
        };
        // A viewport-row change means the pane resized (reflow) and a
        // shrinking max means history was pruned: stored coordinates can
        // no longer be trusted, so drop the selection and highlights
        // explicitly rather than highlight whatever now occupies those
        // rows.
        if info.viewport_rows != prev.viewport_rows || info.max_offset_from_bottom < prev.max {
            self.host_scroll = Some(next);
            self.frame_scroll = Some(next);
            self.pending_scroll = None;
            self.pending_quiet_writes = 0;
            self.pending_ticks = 0;
            self.scroll_probes.clear();
            self.scroll_suppressed = false;
            self.suppressed_ticks = 0;
            self.scroll_quiet_writes = 0;
            self.invalidate_selection(&mut effects);
            effects.push(SurfaceEffect::RenderSetViewportShift { shift });
            self.schedule(&mut effects);
            return void_result(effects);
        }
        self.host_scroll = Some(next);
        // There is no transport ordering between `pane.scroll_changed`
        // (a `pane.get` poll on the events connection) and the attach
        // `Terminal` frames, and frames carry no scroll identity.
        // `host_scroll` adopts the report eagerly — it feeds the
        // scrollbar, scroll requests and invalidation only — while
        // `frame_scroll`, the set every display/pointer/copy consumer
        // reads, moves only when engine content verifies the candidate
        // window (issue #1636 audit). On engines whose content is not
        // the host viewport the verification cannot run, so reported
        // metrics bind eagerly exactly like before.
        if info.offset_from_bottom != prev.offset {
            self.scroll_quiet_writes = 0;
            // a re-anchored viewport invalidates any pending
            // identity-break strikes: mismatches observed under the old
            // offset say nothing about the new one (issue #1636 audit)
            for slices in self.selection_cache.values_mut() {
                for entry in slices.values_mut() {
                    entry.strikes = 0;
                }
            }
        }
        // An append or duplicate can describe a still-pending window.
        // Neither proves a frame arrived nor restarts its deadline.
        if self.pending_scroll.is_some_and(|p| p.shift == shift) {
            self.pending_scroll = Some(next);
            return void_result(effects);
        }
        if self.frame_scroll.is_some_and(|f| f.shift == shift) {
            self.frame_scroll = Some(next);
            self.pending_scroll = None;
            self.pending_ticks = 0;
            self.pending_quiet_writes = 0;
            return void_result(effects);
        }
        if !self.binding_verifiable(&mut effects) {
            self.bind_frame_scroll(next, &mut effects);
            return void_result(effects);
        }
        match self.check_scroll_content(&next, &mut effects) {
            ScrollCheck::Match => {
                // frame-first ordering: the post-scroll frame already
                // landed, so the reported window is content-verified —
                // refresh anchors for the next report while they are
                // provably correct
                self.bind_frame_scroll(next, &mut effects);
                self.clear_scroll_suppressed(&mut effects);
                self.capture_scroll_probes(&mut effects);
            }
            _ => {
                // report-first ordering or unverifiable content: keep
                // the confirmed binding while the matching frame is in
                // flight; `write()` resolves the candidate, and
                // overlays stay up only while content provably still
                // sits on the confirmed window
                self.pending_scroll = Some(next);
                self.pending_quiet_writes = 0;
                self.pending_ticks = 0;
                let verified_old = match self.frame_scroll {
                    Some(f) => matches!(
                        self.check_scroll_content(&f, &mut effects),
                        ScrollCheck::Match
                    ),
                    None => false,
                };
                if !verified_old {
                    self.set_scroll_suppressed(true, &mut effects);
                }
            }
        }
        void_result(effects)
    }

    /// drop selection state whose history coordinates are no longer
    /// trustworthy (resize/reflow/prune, issue #436)
    fn invalidate_selection(&mut self, effects: &mut Vec<SurfaceEffect>) {
        self.drag = None;
        self.selection_cache.clear();
        if self.selection.is_some() {
            self.selection = None;
            self.selection_head = None;
            effects.push(SurfaceEffect::RenderSetSelection { range: None });
            effects.push(SurfaceEffect::SelectionChange { text: None });
        }
        if !self.highlight_ranges.is_empty() {
            self.highlight_ranges.clear();
            effects.push(SurfaceEffect::RenderSetHighlights { ranges: Vec::new() });
        }
        // stored coordinates are untrustworthy now: any playing selection
        // response must stop rather than paint whatever rows moved into
        // its place (issue #441)
        effects.push(SurfaceEffect::RenderSelectionFx {
            kind: "cancel",
            range: None,
        });
    }

    /// client point → visible-viewport cell `(col, row)` — the typed
    /// form of [`Self::cell_at_client_point`], in the coordinate space
    /// the `pane.link.*` RPCs address (issue #751). `None` outside the
    /// grid or before the first measure.
    pub fn viewport_cell_at_client_point(
        &self,
        client_x: f64,
        client_y: f64,
        rect: SurfaceRect,
    ) -> Option<(i64, i64)> {
        let m = self.metrics?;
        let col = ((client_x - rect.left) / m.cell_w).floor() as i64;
        let row = ((client_y - rect.top) / m.cell_h).floor() as i64;
        if col < 0 || col >= m.cols as i64 || row < 0 || row >= m.rows as i64 {
            return None;
        }
        Some((col, row))
    }

    /// client point → cell under it, in visible-viewport coordinates
    pub fn cell_at_client_point(
        &self,
        client_x: f64,
        client_y: f64,
        rect: SurfaceRect,
    ) -> CoreResult {
        match self.viewport_cell_at_client_point(client_x, client_y, rect) {
            Some((col, row)) => result(Vec::new(), json!({"col": col, "row": row})),
            None => result(Vec::new(), Value::Null),
        }
    }

    /// The OSC 8 hyperlink URI under a visible-viewport cell — the local
    /// engine's own hyperlink refs (issue #1374). `pane.link.resolve`
    /// deliberately excludes OSC 8 regions, so hover detection is
    /// client-side; activation still goes through `pane.link.activate`
    /// so the server stays the URL authority.
    pub fn hyperlink_uri_at_viewport(&mut self, col: i64, row: i64) -> CoreResult {
        let mut effects = Vec::new();
        let value = match self.hyperlink_uri_at_viewport_inner(col, row, &mut effects) {
            Some(uri) => Value::String(uri),
            None => Value::Null,
        };
        result(effects, value)
    }

    /// shared OSC 8 lookup for the public query and the press predicate —
    /// `None` on a plain cell, an unmeasured surface, or a dead session.
    fn hyperlink_uri_at_viewport_inner(
        &mut self,
        col: i64,
        row: i64,
        effects: &mut Vec<SurfaceEffect>,
    ) -> Option<String> {
        if self.scroll_suppressed {
            return None;
        }
        let m = self.metrics?;
        if col < 0 || col >= m.cols as i64 || row < 0 || row >= m.rows as i64 {
            return None;
        }
        let top = self.effective_viewport_top(effects)?;
        let logical_y = top + row;
        let engine_y = self
            .engine_row_for_logical(logical_y.max(0) as u32, effects)?;
        let point = ScreenPoint {
            x: col.min(u16::MAX as i64) as u16,
            y: engine_y,
        };
        self.try_session(effects, |s| s.hyperlink_uri_at(point))
            .flatten()
    }

    // ---- pane links (issue #751) ------------------------------------------------

    /// Install the regions the host's `pane.link.resolve` returned for
    /// the hovered cell — `[]` clears (pointer left / resolve found no
    /// link). Regions are viewport-row based; the host owns refresh.
    pub fn set_link_regions(&mut self, regions: Vec<LinkRegion>) -> CoreResult {
        self.link_regions = regions;
        void_result(Vec::new())
    }

    /// Whether a resolved link region covers the viewport cell — the
    /// press-suppression predicate of the TS `inLinkRegion`.
    fn in_link_region(&self, col: i64, row: i64) -> bool {
        self.link_regions
            .iter()
            .any(|r| r.row == row && col >= r.start_col && col <= r.end_col)
    }

    /// Install the host's OSC 8 hover verdict for the probed cell —
    /// `pane.link.resolve` excludes OSC 8 regions by design, so the
    /// host reads the local engine's hyperlink refs itself (issue
    /// #1374). The value reports whether the flag changed.
    pub fn set_link_hover_local(&mut self, on: bool) -> CoreResult {
        let changed = self.link_hover_local != on;
        self.link_hover_local = on;
        result(Vec::new(), Value::Bool(changed))
    }

    /// Link-hover affordance for the host's cursor styling — the TS
    /// `setLinkHover` flag, derived: on while any resolved region is
    /// installed (the host clears them when the probe finds nothing)
    /// or the probed cell carries an OSC 8 hyperlink.
    pub fn link_hover_active(&self) -> bool {
        !self.link_regions.is_empty() || self.link_hover_local
    }

    /// A link press is mid-gesture (down seen, up pending) — the host
    /// uses this to route an out-of-bounds release into `pointer_up`.
    pub fn link_gesture_pending(&self) -> bool {
        self.link_gesture.is_some()
    }

    /// screen point (viewport_top + visible row) under a client point
    fn cell_at(
        &mut self,
        client_x: f64,
        client_y: f64,
        rect: SurfaceRect,
        effects: &mut Vec<SurfaceEffect>,
    ) -> Option<ScreenPoint> {
        if self.scroll_suppressed {
            return None;
        }
        let m = self.metrics?;
        let col = ((client_x - rect.left) / m.cell_w).floor() as i64;
        let row = ((client_y - rect.top) / m.cell_h).floor() as i64;
        if col < 0 || col >= m.cols as i64 || row < 0 || row >= m.rows as i64 {
            return None;
        }
        let top = self.effective_viewport_top(effects)?;
        Some(ScreenPoint {
            x: col as u16,
            y: (top + row).max(0).min(i64::from(u32::MAX)) as u32,
        })
    }

    /// find matches of `needle`; an empty needle clears them. Match
    /// ranges come back in logical kept-row space like selections
    /// (issue #1636) — the engine only searches the displayed viewport
    /// on the snapshot attach stream.
    pub fn search(&mut self, needle: &str) -> CoreResult {
        let mut effects = Vec::new();
        // match rows resolve through the frame binding — while it is
        // unverified the engine viewport and the logical rows disagree
        if self.scroll_suppressed {
            self.search_active = !needle.is_empty();
            self.highlight_ranges.clear();
            effects.push(SurfaceEffect::RenderSetHighlights { ranges: Vec::new() });
            return result(effects, Value::Array(Vec::new()));
        }
        // Ghostty `Surface.search` (Surface.zig:5095): empty text stops
        // the search — the `self.search != null` gate for the
        // navigate/end chords (issue #1414)
        self.search_active = !needle.is_empty();
        let found = self
            .try_session(&mut effects, |s| s.search(needle))
            .unwrap_or_default();
        let mut matches: Vec<ScreenRange> = Vec::with_capacity(found.len());
        for r in found {
            matches.push(ScreenRange {
                start: ScreenPoint {
                    x: r.start.x,
                    y: self.logical_row_for_engine(r.start.y, &mut effects),
                },
                end: ScreenPoint {
                    x: r.end.x,
                    y: self.logical_row_for_engine(r.end.y, &mut effects),
                },
            });
        }
        self.highlight_ranges = matches.clone();
        if !self.dead {
            effects.push(SurfaceEffect::RenderSetHighlights {
                ranges: ranges_json(&matches),
            });
            self.schedule(&mut effects);
        }
        let value = Value::Array(matches.iter().map(range_value).collect());
        result(effects, value)
    }

    /// select the next match toward older or newer rows; null when none
    pub fn search_step(&mut self, toward: &str) -> CoreResult {
        let mut effects = Vec::new();
        // a pending commit belongs to the drag's selection — land it
        // before a programmatic match selection replaces the range
        // (issue #639)
        if self.drag.map(|d| d.settle.is_some()).unwrap_or(false) {
            self.finish_commit_settle(&mut effects);
        }
        // match rows resolve through the frame binding — while it is
        // unverified the step would anchor the selection to the wrong
        // logical rows
        if self.scroll_suppressed {
            return result(effects, Value::Null);
        }
        let toward_older = toward == "older";
        let matched = self.try_session(&mut effects, |s| s.search_step(toward_older));
        if matched.is_none() && self.dead {
            return result(effects, Value::Null);
        }
        let m = matched.flatten().map(|found| ScreenRange {
            start: ScreenPoint {
                x: found.start.x,
                y: self.logical_row_for_engine(found.start.y, &mut effects),
            },
            end: ScreenPoint {
                x: found.end.x,
                y: self.logical_row_for_engine(found.end.y, &mut effects),
            },
        });
        if let Some(range) = m {
            self.selection = Some(range);
            self.selection_head = Some(range.end);
            self.cache_selection_rows(range, &mut effects);
            self.capture_scroll_probes(&mut effects);
            effects.push(SurfaceEffect::RenderSetSelection {
                range: Some(range_json(range)),
            });
        }
        effects.push(SurfaceEffect::RenderInvalidate);
        self.schedule(&mut effects);
        result(effects, m.map(|r| range_value(&r)).unwrap_or(Value::Null))
    }

    /// the theme changed: engine colours and renderer defaults follow
    pub fn set_colors(&mut self, colors: SurfaceColors) -> CoreResult {
        let mut effects = Vec::new();
        self.colors = colors;
        let ec = engine_colors(&self.colors);
        if let Err(e) = self.provider.with_session(|s| s.set_colors(&ec)) {
            self.fail(&e, &mut effects);
            // the original still schedules a frame after a failed applyColors
            self.schedule(&mut effects);
            return void_result(effects);
        }
        effects.push(SurfaceEffect::RenderSetColors {
            foreground: self.colors.foreground.clone(),
            background: self.colors.background.clone(),
            cursor: self.colors.cursor.clone(),
            cursor_text: self.colors.cursor_text.clone(),
        });
        self.schedule(&mut effects);
        void_result(effects)
    }

    pub fn set_background_opacity(&mut self, alpha: f64) -> CoreResult {
        let mut effects = vec![SurfaceEffect::RenderSetBackgroundOpacity { alpha }];
        self.schedule(&mut effects);
        void_result(effects)
    }

    pub fn set_read_only(&mut self, read_only: bool) -> CoreResult {
        self.read_only = read_only;
        void_result(Vec::new())
    }

    /// font settings changed: re-measure is the host's next `measure` call
    pub fn set_font(
        &mut self,
        font_family: Option<String>,
        font_size: Option<f64>,
        line_height: Option<Option<f64>>,
    ) -> CoreResult {
        let mut effects = Vec::new();
        if let Some(f) = font_family {
            self.font_family = f;
        }
        if let Some(s) = font_size {
            self.font_size = s;
        }
        if let Some(lh) = line_height {
            self.line_height = lh;
        }
        effects.push(SurfaceEffect::RenderSetFont {
            font_family: Some(self.font_family.clone()),
            font_size: Some(self.font_size),
        });
        void_result(effects)
    }

    /// pane mouse-report state pushed by the host; None = unknown
    pub fn set_mouse_capture(&mut self, enabled: Option<bool>) -> CoreResult {
        self.pane_mouse_capture = enabled;
        void_result(Vec::new())
    }

    /// herdr `DirectTerminalKeyboardProtocol` — the pane's keyboard
    /// encoding state the rendered attach stream cannot carry. kitty
    /// flags go through `CSI =flags;1u` (absolute set on the flag
    /// stack's current level — pushes never reach this engine, so the
    /// stack stays at index 0); modifyOtherKeys goes through
    /// `CSI >4;levelm` (ghostty-vt represents only level 2, every
    /// other level resets the flag).
    pub fn set_keyboard_protocol(
        &mut self,
        flags: u16,
        modify_other_keys_level: u8,
    ) -> CoreResult {
        let seq = format!(
            "\x1b[={};1u\x1b[>4;{}m",
            flags & 0x1f,
            modify_other_keys_level
        );
        self.write(seq.as_bytes())
    }

    pub fn dispose(&mut self) -> CoreResult {
        self.disposed = true;
        void_result(Vec::new())
    }

    // ---- measurement ---------------------------------------------------------------

    /// Turn probed font/host metrics into the cell grid.
    pub fn measure(&mut self, input: MeasureInput) -> CoreResult {
        let mut effects = Vec::new();
        let font_size = self.font_size;
        let cell_w = if input.advance > 0.0 {
            input.advance
        } else {
            font_size * 0.6
        };
        // lineHeight is a truthy check in the original: 0 falls back to probe
        let cell_h = if let Some(lh) = self.line_height {
            if lh != 0.0 {
                font_size * lh
            } else {
                self.fallback_cell_h(font_size, input.probe_line_height)
            }
        } else {
            self.fallback_cell_h(font_size, input.probe_line_height)
        };
        let cols = ((input.host_width / cell_w).floor() as i64).max(1) as u32;
        let rows = ((input.host_height / cell_h).floor() as i64).max(1) as u32;
        let next = SurfaceMetrics {
            cols,
            rows,
            cell_w,
            cell_h,
        };
        if let Some(m) = self.metrics {
            if m.cols == cols && m.rows == rows && m.cell_w == cell_w && m.cell_h == cell_h {
                return void_result(effects);
            }
        }
        self.metrics = Some(next);
        match self
            .provider
            .with_session(|s| s.resize(cols as u16, rows as u16, cell_w, cell_h))
        {
            Ok(()) => {}
            Err(e) => {
                self.fail(&e, &mut effects);
                return void_result(effects);
            }
        }
        effects.push(SurfaceEffect::RenderSetMetrics {
            metrics: MetricsJson {
                cols,
                rows,
                cell_w,
                cell_h,
                dpr: input.dpr,
            },
        });
        effects.push(SurfaceEffect::Resize { cols, rows });
        self.schedule(&mut effects);
        void_result(effects)
    }

    fn fallback_cell_h(&self, font_size: f64, probe: f64) -> f64 {
        if probe > 0.0 {
            probe
        } else {
            font_size * 1.2
        }
    }

    // ---- frame tick -------------------------------------------------------------------

    /// one display frame: selection carry, hover/drag flush, cursor, paint
    pub fn tick(&mut self) -> CoreResult {
        self.tick_inner(None)
    }

    /// [`Self::tick`] with the frame clock — edge auto-scroll converts
    /// its per-[`EDGE_SCROLL_TICK_MS`] rate into real elapsed time so
    /// the scroll speed does not depend on the display's refresh rate
    /// (issue #1603).
    pub fn tick_at(&mut self, now_ms: f64) -> CoreResult {
        self.tick_inner(Some(now_ms))
    }

    fn tick_inner(&mut self, now_ms: Option<f64>) -> CoreResult {
        let mut effects = Vec::new();
        if self.disposed {
            return void_result(effects);
        }
        // history() may fail on a dead engine — same guard as the original's
        // outer try/catch → dead effect
        if let Err(e) = self.provider.with_session(|s| s.history()) {
            self.fail(&e, &mut effects);
            return void_result(effects);
        }
        let cursor = self.provider.with_session(|s| s.cursor_state().ok());
        if let Some(c) = &cursor {
            if c.visible {
                self.last_cursor = Some(ScreenPoint {
                    x: c.x,
                    y: c.y as u32,
                });
            }
        }
        // IME geometry refresh (issue #1644): while a composition is
        // active the caret cell can move after `composition_start`
        // latched the anchor — host scroll, resize/reflow, cursor
        // motion — so re-derive and re-emit on change every tick.
        self.refresh_composition_geometry(&mut effects);
        self.flush_hover_motion(&mut effects);
        self.flush_drag_motion(&mut effects);
        self.flush_pending_wheel(&mut effects);
        self.advance_scroll_ticks(&mut effects);
        self.tick_drag_selection(now_ms, &mut effects);
        let blinking = cursor
            .as_ref()
            .map(|c| c.visible && c.blinking)
            .unwrap_or(false);
        effects.push(SurfaceEffect::RenderSetCursorVisible {
            visible: !blinking || self.cursor_phase,
        });
        effects.push(SurfaceEffect::RenderCollect);
        effects.push(SurfaceEffect::RenderFrame);
        if blinking && !self.blink_timer_armed {
            effects.push(SurfaceEffect::BlinkArm {
                delay_ms: BLINK_DELAY_MS,
            });
            self.blink_timer_armed = true;
        } else if !blinking && self.blink_timer_armed {
            effects.push(SurfaceEffect::BlinkDisarm);
            self.blink_timer_armed = false;
            self.cursor_phase = true;
        }
        void_result(effects)
    }

    /// Per-frame upkeep for an in-flight select drag (issues #433/#436) —
    /// mirror of the TS `tickDragSelection`. `now_ms` is the frame clock
    /// for the timed edge auto-scroll (issue #1603); `None` on the
    /// untimed `tick()` path keeps the historical one-step-per-tick rate.
    fn tick_drag_selection(&mut self, now_ms: Option<f64>, effects: &mut Vec<SurfaceEffect>) {
        let Some(drag) = self.drag else {
            return;
        };
        if drag.kind != DragKind::Select || drag.pointer.is_none() {
            return;
        }
        let settling = drag.settle.is_some();
        // the selection was cleared or replaced while the commit was
        // pending — the gesture is over without a commit (issue #639)
        if settling && self.selection.is_none() {
            self.drag = None;
            return;
        }
        if let Some(end) = self.drag_end_cell(drag, effects) {
            let range = ordered(drag.anchor, end);
            let was_painted = self.painted_selection().is_some();
            let same = self.selection == Some(range);
            self.selection = Some(range);
            self.selection_head = Some(end);
            // rows passing through the viewport mid-drag are only
            // readable now — capture their slice text before they
            // scroll away (issue #1636)
            self.cache_selection_rows(range, effects);
            self.capture_scroll_probes(effects);
            if !same {
                let empty = range_empty(range);
                effects.push(SurfaceEffect::RenderSetSelection {
                    range: if empty { None } else { Some(range_json(range)) },
                });
            }
            // a reverse drag that shrank to nothing and grows again
            // re-fires the enter response (issue #441); a settling
            // gesture is already released, so it earns no enter
            if !was_painted && !range_empty(range) && !settling {
                effects.push(SurfaceEffect::RenderSelectionFx {
                    kind: "enter",
                    range: None,
                });
            }
        }
        if settling {
            self.tick_commit_settle(drag, effects);
            return;
        }
        if let Some(edge) = drag.edge {
            // Timed emission (issue #1603): `edge.lines` is a rate per
            // EDGE_SCROLL_TICK_MS; accumulate fractional lines against
            // the real frame delta so 120 Hz and 60 Hz displays scroll
            // at the same speed. The `schedule` below keeps frames
            // coming while the pointer stays parked past the edge —
            // that repaint loop is the scroll's driving clock, the
            // Ghostty/Alacritty timer equivalent.
            let dt = match (now_ms, drag.edge_last_ms) {
                (Some(now), Some(last)) => (now - last).clamp(0.0, EDGE_SCROLL_MAX_DT_MS),
                _ => EDGE_SCROLL_TICK_MS,
            };
            let whole = {
                let d = match self.drag.as_mut() {
                    Some(d) => d,
                    None => return,
                };
                d.edge_last_ms = now_ms;
                d.edge_accum += f64::from(edge.lines) * dt / EDGE_SCROLL_TICK_MS;
                let whole = d.edge_accum.floor().max(0.0) as u32;
                d.edge_accum -= f64::from(whole);
                whole
            };
            if whole > 0 {
                // Host-driven viewport (attach/observe): ask for an
                // absolute `pane.scroll` target through
                // `scroll_viewport_request` — the same effect the
                // keyboard scroll chords emit. A relative `scroll_request`
                // here would fall back to a local engine scroll that
                // desyncs the engine viewport from the host's
                // authoritative offset: the `viewport_top - shift`
                // projection then lands selection/highlights on unrelated
                // rows while `textOf` still reads the anchor coordinates
                // (issue #1636). Without a host viewport the relative
                // request stays the contract — the host maps it onto
                // `pane.scroll` or the local kept history (issue #1603).
                if self.host_scroll.is_some() {
                    // NB: push directly — `request_scroll_viewport` would
                    // schedule a second frame; the edge branch schedules
                    // once below.
                    if let Some(max) = self.max_offset(effects) {
                        let cur = self.current_offset();
                        let delta = if edge.direction == "up" {
                            i64::from(whole)
                        } else {
                            -i64::from(whole)
                        };
                        let target = (cur + delta).clamp(0, max);
                        if target != cur {
                            effects.push(SurfaceEffect::ScrollViewportRequest { rows: target });
                        }
                    }
                } else {
                    effects.push(SurfaceEffect::ScrollRequest {
                        direction: edge.direction,
                        lines: whole,
                    });
                }
                if let Some(d) = self.drag.as_mut() {
                    d.scrolled = true;
                }
            }
            self.schedule(effects);
        }
    }

    /// Post-release settle for a select drag that coincided with host
    /// scroll (issue #639) — mirror of the TS `tickCommitSettle`: the
    /// commit fires after `COMMIT_SETTLE_QUIET_TICKS` frames without
    /// viewport activity, or at `COMMIT_SETTLE_MAX_TICKS`.
    fn tick_commit_settle(&mut self, drag: Drag, effects: &mut Vec<SurfaceEffect>) {
        let Some(mut settle) = drag.settle else {
            return;
        };
        settle.ticks += 1;
        if self.viewport_version != settle.last_version {
            settle.last_version = self.viewport_version;
            settle.quiet = 0;
        } else {
            settle.quiet += 1;
        }
        if let Some(d) = self.drag.as_mut() {
            d.settle = Some(settle);
        }
        if settle.quiet < COMMIT_SETTLE_QUIET_TICKS && settle.ticks < COMMIT_SETTLE_MAX_TICKS {
            self.schedule(effects);
            return;
        }
        self.finish_commit_settle(effects);
    }

    /// Emit the deferred commit for a settled select drag (issue #639) —
    /// mirror of the TS `finishCommitSettle`: the same
    /// `selection_change` → `selection_commit` → commit-fx sequence
    /// `pointer_up` produces for an immediate commit, against the final
    /// tracked range. A cleared/emptied selection commits nothing.
    fn finish_commit_settle(&mut self, effects: &mut Vec<SurfaceEffect>) {
        let Some(drag) = self.drag else {
            return;
        };
        if drag.settle.is_none() {
            return;
        }
        self.drag = None;
        let Some(sel) = self.selection else {
            return;
        };
        if range_empty(sel) {
            self.selection = None;
            self.selection_head = None;
            effects.push(SurfaceEffect::RenderSetSelection { range: None });
            effects.push(SurfaceEffect::SelectionChange { text: None });
        } else {
            let text = self.selection_text(sel, effects);
            effects.push(SurfaceEffect::SelectionChange {
                text: if text.is_empty() {
                    None
                } else {
                    Some(text.clone())
                },
            });
            if !text.is_empty() {
                effects.push(SurfaceEffect::SelectionCommit { text });
                effects.push(SurfaceEffect::RenderSelectionFx {
                    kind: "commit",
                    range: None,
                });
            }
        }
        self.schedule(effects);
    }

    /// The selection's moving end for an in-flight drag — mirror of the TS
    /// `dragEndCell`: the pointer's cell clamped to the visible grid and
    /// mapped through the host scroll shift.
    fn drag_end_cell(
        &mut self,
        drag: Drag,
        effects: &mut Vec<SurfaceEffect>,
    ) -> Option<ScreenPoint> {
        if self.scroll_suppressed {
            return None;
        }
        let m = self.metrics?;
        let (col_f, row_f) = drag.pointer?;
        let top = self.effective_viewport_top(effects)?;
        let col = col_f.floor() as i64;
        let row = row_f.floor() as i64;
        Some(ScreenPoint {
            x: col.clamp(0, m.cols as i64 - 1) as u16,
            y: (top + row.clamp(0, m.rows as i64 - 1))
                .max(0)
                .min(i64::from(u32::MAX)) as u32,
        })
    }

    /// Edge auto-scroll for a select drag (issue #433) — mirror of the TS
    /// `updateEdgeScroll`.
    fn update_edge_scroll(drag: &mut Drag, m: SurfaceMetrics) {
        let Some((_, row_f)) = drag.pointer else {
            drag.edge = None;
            return;
        };
        let row = row_f;
        let (direction, overshoot) = if row < 1.0 {
            ("up", (-row).max(0.0))
        } else if row >= m.rows as f64 - 1.0 {
            ("down", (row - m.rows as f64).max(0.0))
        } else {
            drag.edge = None;
            return;
        };
        // a fresh edge (or a direction flip) restarts the timed
        // accumulator (issue #1603)
        match drag.edge {
            Some(old) if old.direction == direction => {}
            _ => {
                drag.edge_accum = 0.0;
                drag.edge_last_ms = None;
            }
        }
        drag.edge = Some(DragEdge {
            direction,
            lines: ((1.0 + overshoot.floor()).min(m.rows as f64)) as u32,
        });
    }

    /// host-side blink timeout fired: flip phase and repaint next frame
    pub fn blink_toggle(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        self.blink_timer_armed = false;
        self.cursor_phase = !self.cursor_phase;
        self.schedule(&mut effects);
        void_result(effects)
    }

    // ---- focus reports / IME -------------------------------------------------------------

    /// DECSET 1004 focus transitions → CSI I / CSI O
    pub fn report_focus(&mut self, focused: bool) -> CoreResult {
        let mut effects = Vec::new();
        let reports = match self.try_session(&mut effects, |s| s.modes()) {
            Some(m) => m.focus_reports,
            None => return void_result(effects),
        };
        if let Some(bytes) = focus_report(focused, reports) {
            self.emit(&bytes, &mut effects);
        }
        void_result(effects)
    }

    fn anchor_for_composition(&mut self, effects: &mut Vec<SurfaceEffect>) -> Option<ScreenPoint> {
        if let Some(c) = self.try_session(effects, |s| s.cursor_state()) {
            if c.visible {
                return Some(ScreenPoint {
                    x: c.x,
                    y: c.y as u32,
                });
            }
        }
        if let Some(c) = self.last_cursor {
            return Some(c);
        }
        self.metrics.map(|m| ScreenPoint {
            x: 0,
            y: m.rows.saturating_sub(1),
        })
    }

    pub fn composition_start(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        self.composition.start();
        self.ime_anchor = self.anchor_for_composition(&mut effects);
        self.position_ime_anchor(&mut effects);
        self.position_composition_view("", &mut effects);
        void_result(effects)
    }

    /// returns the committed text (null when the composition was cancelled)
    pub fn composition_end(&mut self, data: &str) -> CoreResult {
        let mut effects = Vec::new();
        let text = self.composition.end(data);
        self.end_composition_view(&mut effects);
        if let Some(t) = &text {
            let bytes = self.provider.with_session(|s| s.input_text(t));
            self.emit(&bytes, &mut effects);
        }
        result(effects, text.map(Value::String).unwrap_or(Value::Null))
    }

    /// `beforeinput` insertText while not composing
    pub fn before_input_insert_text(&mut self, data: &str, is_composing: bool) -> CoreResult {
        let mut effects = Vec::new();
        if self.composition.active() || is_composing {
            return void_result(effects);
        }
        if let Some(text) = self.composition.before_input_text(data) {
            let bytes = self.provider.with_session(|s| s.input_text(&text));
            self.emit(&bytes, &mut effects);
        }
        void_result(effects)
    }

    /// The caret cell's surface-local rect — the `CustomOptions::
    /// ime_caret` payload on the CPUI leg (issue #1644 re-derives it
    /// every tick while composing).
    fn ime_anchor_rect(&self) -> Option<RectJson> {
        let (Some(m), Some(a)) = (self.metrics, self.ime_anchor) else {
            return None;
        };
        Some(RectJson {
            left: a.x as f64 * m.cell_w,
            top: a.y as f64 * m.cell_h,
            width: m.cell_w * 16.0,
            height: m.cell_h * 2.0,
        })
    }

    /// `(left, top, font, color)` the composition overlay should use —
    /// `None` maps to `ImeViewHide` (issue #1644).
    fn ime_view_spec(&self) -> Option<(f64, f64, String, String)> {
        let (Some(m), Some(a)) = (self.metrics, self.ime_anchor) else {
            return None;
        };
        Some((
            a.x as f64 * m.cell_w,
            a.y as f64 * m.cell_h,
            format!("{}px {}", self.font_size, self.font_family),
            self.colors.foreground.clone(),
        ))
    }

    fn position_ime_anchor(&mut self, effects: &mut Vec<SurfaceEffect>) {
        self.ime_anchor_sent = self.ime_anchor_rect();
        if let Some(rect) = self.ime_anchor_sent.clone() {
            effects.push(SurfaceEffect::ImeAnchor { rect: Some(rect) });
        }
    }

    /// Re-derive the composition anchor and overlay geometry — runs
    /// every tick while a composition is active (issue #1644).
    /// `composition_start` latches the caret cell once, but host-driven
    /// scroll (`pane.scroll_changed`), resize/reflow, cursor motion and
    /// font/color changes all move the caret afterwards; without this
    /// the OS candidate window and the preedit mirror stay at the
    /// stale origin until the composition ends. Emits `ImeAnchor` /
    /// `ImeView` / `ImeViewHide` only when the derived geometry
    /// actually changed, so idle composing frames stay quiet.
    fn refresh_composition_geometry(&mut self, effects: &mut Vec<SurfaceEffect>) {
        if !self.composition.active() {
            return;
        }
        self.ime_anchor = self.anchor_for_composition(effects);
        let rect = self.ime_anchor_rect();
        if rect != self.ime_anchor_sent {
            self.ime_anchor_sent = rect.clone();
            // `None` is reported too — the host must drop a stale
            // anchor rather than keep the pre-move caret rect.
            effects.push(SurfaceEffect::ImeAnchor { rect });
        }
        let view = self.ime_view_spec();
        if view != self.ime_view_sent {
            self.ime_view_sent = view.clone();
            match view {
                Some((left, top, font, color)) => {
                    // The marked text itself is the host's view-side
                    // mirror of the platform preedit — the core always
                    // sends the empty start payload (same as
                    // `composition_start`).
                    effects.push(SurfaceEffect::ImeView {
                        text: String::new(),
                        left,
                        top,
                        font,
                        color,
                    });
                }
                None => effects.push(SurfaceEffect::ImeViewHide),
            }
        }
    }

    fn reset_ime_anchor(&self, effects: &mut Vec<SurfaceEffect>) {
        effects.push(SurfaceEffect::ImeAnchor { rect: None });
    }

    fn position_composition_view(&mut self, text: &str, effects: &mut Vec<SurfaceEffect>) {
        match self.ime_view_spec() {
            Some((left, top, font, color)) => {
                self.ime_view_sent = Some((left, top, font.clone(), color.clone()));
                effects.push(SurfaceEffect::ImeView {
                    text: text.to_string(),
                    left,
                    top,
                    font,
                    color,
                });
            }
            None => {
                self.ime_view_sent = None;
                effects.push(SurfaceEffect::ImeViewHide);
            }
        }
    }

    fn end_composition_view(&mut self, effects: &mut Vec<SurfaceEffect>) {
        effects.push(SurfaceEffect::ImeViewHide);
        self.reset_ime_anchor(effects);
        self.ime_anchor = None;
        self.ime_anchor_sent = None;
        self.ime_view_sent = None;
    }

    // ---- hover / drag motion ---------------------------------------------------------------

    fn queue_hover_motion(
        &mut self,
        client_x: f64,
        client_y: f64,
        rect: SurfaceRect,
        mods: EngineMods,
        effects: &mut Vec<SurfaceEffect>,
    ) {
        let cell = self.cell_at(client_x, client_y, rect, effects);
        match cell {
            Some(p) if !self.read_only => {
                self.hover_point = Some(HoverPoint { point: p, mods });
                self.schedule(effects);
            }
            _ => self.hover_point = None,
        }
    }

    fn flush_hover_motion(&mut self, effects: &mut Vec<SurfaceEffect>) {
        let Some(pending) = self.hover_point.take() else {
            return;
        };
        if self.metrics.is_none() {
            return;
        }
        if let Some(last) = self.last_hover_sent {
            if last.x == pending.point.x && last.y == pending.point.y {
                return;
            }
        }
        let modes = match self.try_session(effects, |s| s.modes()) {
            Some(m) => m,
            None => return,
        };
        // structured hosts forward motion unconditionally — the server drops
        // it unless the pane enabled any-motion reporting
        if !self.has_on_mouse && !sends_hover_motion(modes.mouse.as_str()) {
            return;
        }
        if self.metrics.is_none() || self.scroll_suppressed {
            return;
        }
        let Some(top) = self.effective_viewport_top(effects) else {
            return;
        };
        let Some(cell) = mouse_report_cell(
            pending.point.x as f64,
            pending.point.y as f64,
            top as f64,
            self.metrics.unwrap().cols as f64,
            self.metrics.unwrap().rows as f64,
        ) else {
            return;
        };
        if self.has_on_mouse {
            let m = pending.mods;
            self.send_structured_mouse(
                "moved",
                None,
                pending.point,
                mods_of(m.shift, m.alt, m.ctrl),
                effects,
            );
            self.last_hover_sent = Some(pending.point);
            return;
        }
        let mouse = EngineMouse {
            action: MouseAction::Motion,
            button: None,
            mods: Some(pending.mods),
            col: cell.0 as u32,
            row: cell.1 as u32,
        };
        match self.provider.with_session(|s| s.encode_mouse(&mouse)) {
            Ok(bytes) => {
                self.emit(&bytes, effects);
                self.last_hover_sent = Some(pending.point);
            }
            Err(e) => self.fail(&e, effects),
        }
    }

    fn flush_drag_motion(&mut self, effects: &mut Vec<SurfaceEffect>) {
        let Some(pending) = self.pending_drag_motion.take() else {
            return;
        };
        if self.metrics.is_none() {
            return;
        }
        if self.has_on_mouse {
            self.send_structured_mouse(
                "motion",
                Some(pending.button),
                pending.point,
                pending.mods,
                effects,
            );
        } else {
            self.send_mouse(
                MouseAction::Motion,
                Some(pending.button),
                pending.point,
                pending.mods,
                effects,
            );
        }
    }

    /// Emit the frame's single coalesced wheel report (issue #213) —
    /// the TS `wheelAccum` flush: net signed lines in one direction,
    /// latest target cell/modifiers, and nothing at all when the deltas
    /// cancelled out.
    fn flush_pending_wheel(&mut self, effects: &mut Vec<SurfaceEffect>) {
        let Some(pending) = self.pending_wheel.take() else {
            return;
        };
        if pending.lines == 0 {
            return;
        }
        effects.push(SurfaceEffect::Wheel {
            direction: if pending.lines > 0 { "down" } else { "up" },
            lines: pending.lines.unsigned_abs() as u32,
            column: pending.column,
            row: pending.row,
            modifiers: pending.modifiers,
        });
    }

    // ---- keyboard ------------------------------------------------------------------------------

    fn reports_all_keys(&mut self, effects: &mut Vec<SurfaceEffect>) -> bool {
        match self.try_session(effects, |s| s.modes()) {
            Some(m) => (m.kitty_flags & 0b1000) != 0,
            None => false,
        }
    }

    fn mouse_reporting(&mut self, effects: &mut Vec<SurfaceEffect>) -> bool {
        if self.read_only {
            return false;
        }
        if let Some(c) = self.pane_mouse_capture {
            return c;
        }
        match self.try_session(effects, |s| s.modes()) {
            Some(m) => m.mouse != MouseMode::None,
            None => false,
        }
    }

    /// Resolve a registry match (`context: "terminal"`, issue #1360)
    /// to the internal chord the effects below execute. The effective
    /// registry — defaults ⊕ `<config>/keybinds.json` — is the single
    /// binding source; the old hardcoded `surface_chord` table is
    /// gone. Selection-gated ops ([`SurfaceChord::ScrollToSelection`],
    /// [`SurfaceChord::AdjustSelection`]) mirror Ghostty's
    /// `performable` bindings: they only consume the key when they can
    /// run, otherwise the keystroke encodes to the pane exactly like
    /// Ghostty's `return false` fall-through.
    fn chord_for_match(
        &self,
        action_id: &str,
        arg: Option<&str>,
    ) -> Option<SurfaceChord> {
        let direction = |d: &str| match d {
            "left" => Some(SelectionAdjust::Left),
            "right" => Some(SelectionAdjust::Right),
            "up" => Some(SelectionAdjust::Up),
            "down" => Some(SelectionAdjust::Down),
            "page_up" => Some(SelectionAdjust::PageUp),
            "page_down" => Some(SelectionAdjust::PageDown),
            "home" => Some(SelectionAdjust::Home),
            "end" => Some(SelectionAdjust::End),
            _ => None,
        };
        match action_id {
            "terminal.scroll_page_up" => Some(SurfaceChord::ScrollPage { up: true }),
            "terminal.scroll_page_down" => Some(SurfaceChord::ScrollPage { up: false }),
            "terminal.scroll_to_top" => Some(SurfaceChord::ScrollViewportTop),
            "terminal.scroll_to_bottom" => Some(SurfaceChord::ScrollViewportBottom),
            "terminal.scroll_to_selection" => Some(SurfaceChord::ScrollToSelection),
            "terminal.select_all" => Some(SurfaceChord::SelectAll),
            "terminal.adjust_selection" => direction(arg?).map(SurfaceChord::AdjustSelection),
            "terminal.paste_selection" => Some(SurfaceChord::PasteSelection),
            "terminal.write_screen_file" => Some(SurfaceChord::WriteFile(WriteFileLoc::Screen)),
            "terminal.write_scrollback_file" => {
                Some(SurfaceChord::WriteFile(WriteFileLoc::Scrollback))
            }
            "terminal.write_selection_file" => {
                Some(SurfaceChord::WriteFile(WriteFileLoc::Selection))
            }
            "terminal.search_selection" => Some(SurfaceChord::SearchSelection),
            "terminal.navigate_search" => match arg? {
                // Ghostty `navigate_search` argument (Surface.zig:5148):
                // `.next` selects newest→oldest (`ScreenSearch.Select.next`)
                // = toward older rows; `.previous` = toward newer rows
                "next" => Some(SurfaceChord::NavigateSearch { toward: "older" }),
                "previous" => Some(SurfaceChord::NavigateSearch { toward: "newer" }),
                _ => None,
            },
            "terminal.end_search" => Some(SurfaceChord::EndSearch),
            _ => None,
        }
    }

    /// The effective-registry match for one key press — `context:
    /// "terminal"` on this core's leg and host platform.
    fn terminal_match(&self, input: &KeyInput) -> Option<keybinds::KeybindMatch> {
        keybinds::match_keybind_os(
            &self.keybinds,
            &input.key,
            keybinds::KeyMods {
                meta: input.meta_key,
                ctrl: input.ctrl_key,
                alt: input.alt_key,
                shift: input.shift_key,
            },
            "terminal",
            self.keybinds_leg,
            if self.is_mac { "macos" } else { "other" },
        )
    }

    pub fn key_down(&mut self, input: &KeyInput) -> CoreResult {
        let mut effects = Vec::new();
        if self.composition.active() {
            return void_result(effects);
        }
        // Terminal scroll/selection/send chords resolve through the
        // canonical effective registry (`context: "terminal"`, issue
        // #1360) — checked before the meta early-return: `super`
        // chords are pane operations, not platform shortcuts. Scroll
        // ops respect `read_only` like the wheel path; selection ops
        // are view state like pointer selection, which is not gated.
        // `send_text` bindings deliver their payload through the same
        // `emit` path as encoded keys — exactly once.
        if let Some(m) = self.terminal_match(input) {
            if let Some(text) = m.send_text {
                self.emit(text.as_bytes(), &mut effects);
                effects.push(SurfaceEffect::PreventDefault);
                return void_result(effects);
            }
            if let Some(chord) = self.chord_for_match(&m.action_id, m.arg.as_deref()) {
                let scroll_op = matches!(
                    chord,
                    SurfaceChord::ScrollPage { .. }
                        | SurfaceChord::ScrollViewportTop
                        | SurfaceChord::ScrollViewportBottom
                        | SurfaceChord::ScrollToSelection
                );
                // `PasteSelection` writes to the pane — gated like the
                // wheel path; an empty selection slot stays consumed
                // (Ghostty's UNAVAILABLE read never falls through)
                let pane_op = scroll_op || matches!(chord, SurfaceChord::PasteSelection);
                if !(pane_op && self.read_only) {
                    let mut consumed = true;
                    match chord {
                        SurfaceChord::ScrollPage { up } => {
                            effects.extend(self.scroll_page(up).effects);
                        }
                        SurfaceChord::ScrollViewportTop => {
                            effects.extend(self.scroll_viewport_top().effects);
                        }
                        SurfaceChord::ScrollViewportBottom => {
                            effects.extend(self.scroll_viewport_bottom().effects);
                        }
                        SurfaceChord::SelectAll => {
                            effects.extend(self.select_all().effects);
                        }
                        SurfaceChord::ScrollToSelection => {
                            let r = self.scroll_to_selection();
                            consumed = r.value == Value::Bool(true);
                            effects.extend(r.effects);
                        }
                        SurfaceChord::AdjustSelection(dir) => {
                            let r = self.adjust_selection(dir);
                            consumed = r.value == Value::Bool(true);
                            effects.extend(r.effects);
                        }
                        SurfaceChord::PasteSelection => {
                            effects.push(SurfaceEffect::SelectionPaste);
                        }
                        SurfaceChord::WriteFile(loc) => {
                            self.write_file_dump(loc, &mut effects);
                        }
                        SurfaceChord::SearchSelection => {
                            // Ghostty `search_selection` (Surface.zig:5070):
                            // resolve the selection text and hand it to the
                            // host as a `start_search{needle}`; no selection
                            // → `return false` fall-through like `performable`
                            let text = self.selection.and_then(|sel| {
                                let t = self.selection_text(sel, &mut effects);
                                if t.is_empty() { None } else { Some(t) }
                            });
                            match text {
                                Some(text) => {
                                    effects.push(SurfaceEffect::SearchSelection { text });
                                }
                                _ => consumed = false,
                            }
                        }
                        SurfaceChord::NavigateSearch { toward } => {
                            // Ghostty `navigate_search` (Surface.zig:5148):
                            // only runs while a search is active, else
                            // `return false`
                            if !self.search_active {
                                consumed = false;
                            } else {
                                let r = self.search_step(toward);
                                effects.extend(r.effects);
                            }
                        }
                        SurfaceChord::EndSearch => {
                            // Ghostty `end_search` (Surface.zig:5083):
                            // `performed` is `self.search != null` —
                            // inactive searches fall through
                            if !self.search_active {
                                consumed = false;
                            } else {
                                self.search_active = false;
                                effects.push(SurfaceEffect::EndSearch);
                            }
                        }
                    }
                    if consumed {
                        effects.push(SurfaceEffect::PreventDefault);
                        return void_result(effects);
                    }
                    // gated chord could not run — Ghostty `performable`
                    // fall-through: encode the key to the pane normally
                }
            }
        }
        // the platform's own shortcuts are not the pane's
        if input.meta_key && !input.ctrl_key && !input.alt_key {
            return void_result(effects);
        }
        // bypasses_key_encoder consults the Kitty all-keys flag only for a
        // printable unmodified single char — mirror that laziness so modes()
        // (and its dead-engine failure) is only touched when TS would touch it
        let fields = input.event_fields();
        let needs_all_keys = !(fields.is_composing
            || fields.key_code == 229
            || fields.key == "Process"
            || fields.key == "Dead")
            && utf16_len_pub(&fields.key) == 1
            && !fields.ctrl_key
            && !fields.meta_key
            && !fields.alt_key;
        let kitty_all = needs_all_keys && self.reports_all_keys(&mut effects);
        if bypasses_key_encoder(&fields, kitty_all) {
            return void_result(effects);
        }
        let action = if input.repeat { "repeat" } else { "press" };
        let key = engine_key_for(&input.event(), action);
        if let Some(k) = &key {
            if self.provider.with_session(|s| s.has_key(&k.key)) {
                if action == "press" {
                    self.pressed.insert(input.code.clone());
                }
                effects.push(SurfaceEffect::PreventDefault);
                match self.encode_surface_key(k) {
                    Ok(bytes) => self.emit(&bytes, &mut effects),
                    Err(e) => self.fail(&e, &mut effects),
                }
                return void_result(effects);
            }
        }
        // a key the map does not name but that writes a character is text
        if key.is_none() && utf16_len_pub(&input.key) == 1 && !input.ctrl_key && !input.meta_key {
            effects.push(SurfaceEffect::PreventDefault);
            let bytes = self.provider.with_session(|s| s.input_text(&input.key));
            self.emit(&bytes, &mut effects);
        }
        void_result(effects)
    }

    pub fn key_up(&mut self, input: &KeyInput) -> CoreResult {
        let mut effects = Vec::new();
        if !self.pressed.remove(&input.code) {
            return void_result(effects);
        }
        let action = "release";
        let Some(key) = engine_key_for(&input.event(), action) else {
            return void_result(effects);
        };
        if !self.provider.with_session(|s| s.has_key(&key.key)) {
            return void_result(effects);
        }
        match self.encode_surface_key(&key) {
            Ok(bytes) => self.emit(&bytes, &mut effects),
            Err(e) => self.fail(&e, &mut effects),
        }
        void_result(effects)
    }

    /// terminal-input's EngineKey → terminal-core's EngineKey for encode_key
    fn encode_surface_key(&mut self, key: &terminal_input::EngineKey) -> Result<Vec<u8>, String> {
        let action = match key.action.as_str() {
            "press" => Some(KeyAction::Press),
            "repeat" => Some(KeyAction::Repeat),
            "release" => Some(KeyAction::Release),
            _ => None,
        };
        let core_key = EngineKey {
            key: key.key.clone(),
            mods: Some(EngineMods {
                shift: key.mods.shift,
                ctrl: key.mods.ctrl,
                alt: key.mods.alt,
                super_: key.mods.super_,
            }),
            text: key.text.clone(),
            unshifted: key.unshifted.clone(),
            action,
        };
        self.provider.with_session(|s| s.encode_key(&core_key))
    }

    pub fn paste(&mut self, text: &str) -> CoreResult {
        let mut effects = Vec::new();
        if self.read_only || text.is_empty() {
            return void_result(effects);
        }
        match self.provider.with_session(|s| s.encode_paste(text)) {
            Ok(bytes) => self.emit(&bytes, &mut effects),
            Err(e) => self.fail(&e, &mut effects),
        }
        void_result(effects)
    }

    // ---- pointer --------------------------------------------------------------------------------

    pub fn pointer_down(&mut self, input: &PointerInput, rect: SurfaceRect) -> CoreResult {
        let mut effects = Vec::new();
        if input.button != 0 && input.button != 1 && input.button != 2 {
            return void_result(effects);
        }
        // a new gesture flushes a still-settling commit from the previous
        // one (issue #639) — the old selection's text is already final
        if self.drag.map(|d| d.settle.is_some()).unwrap_or(false) {
            self.finish_commit_settle(&mut effects);
        }
        self.hover_point = None;
        self.pending_drag_motion = None;
        effects.push(SurfaceEffect::Focus);
        // pane link press (issue #751): a primary press inside a
        // resolved `pane.link.resolve` region is consumed here — no
        // drag, no selection, no mouse report — mirroring the TS
        // wrapper's preventDefault/stopPropagation on
        // `onLinkPointerDown`. The host gets `LinkPress` (focus +
        // operator intent + `pane.focus`); a release on the same cell
        // emits `LinkActivate` for `pane.link.activate`.
        self.link_gesture = None;
        if input.button == 0 {
            if let Some((col, row)) =
                self.viewport_cell_at_client_point(input.client_x, input.client_y, rect)
            {
                // OSC 8 cells carry no `pane.link.resolve` regions by
                // design — the local engine's hyperlink refs stand in
                // for `in_link_region` here (issue #1374).
                let linked = self.in_link_region(col, row)
                    || self.hyperlink_uri_at_viewport_inner(col, row, &mut effects).is_some();
                if linked {
                    self.link_gesture = Some((col, row));
                    effects.push(SurfaceEffect::LinkPress { col, row });
                    effects.push(SurfaceEffect::PointerCapture);
                    return void_result(effects);
                }
            }
        }
        let to_mouse = pointer_drag_kind(input.shift_key, self.mouse_reporting(&mut effects)) == "mouse";
        // A fresh local press can abandon a repainted selection.
        // Never restore the old range or guess a pending scroll.
        if self.scroll_suppressed
            && self.pending_scroll.is_none()
            && self.selection.is_some()
            && input.button == 0
            && !to_mouse
            && self.viewport_cell_at_client_point(input.client_x, input.client_y, rect).is_some()
        {
            self.invalidate_selection(&mut effects);
            self.scroll_probes.clear();
            self.clear_scroll_suppressed(&mut effects);
            self.capture_scroll_probes(&mut effects);
        }
        let Some(cell) = self.cell_at(input.client_x, input.client_y, rect, &mut effects) else {
            return void_result(effects);
        };
        let button = match input.button {
            0 => MouseButton::Left,
            1 => MouseButton::Middle,
            _ => MouseButton::Right,
        };
        // middle-click `primary-paste` — Ghostty's default
        // `middle_click_action` pastes the selection clipboard on every
        // middle press as a side effect; the click itself still follows
        // normal button handling below (issue #1275)
        if button == MouseButton::Middle && !self.read_only {
            effects.push(SurfaceEffect::SelectionPaste);
        }
        self.drag = Some(Drag {
            kind: if to_mouse {
                DragKind::Mouse
            } else {
                DragKind::Select
            },
            anchor: cell,
            moved: false,
            button: Some(button),
            reported: false,
            pointer: None,
            edge: None,
            edge_accum: 0.0,
            edge_last_ms: None,
            scrolled: false,
            down_version: self.viewport_version,
            settle: None,
        });
        if !to_mouse {
            if let Some(m) = self.metrics {
                if let Some(d) = self.drag.as_mut() {
                    d.pointer = Some((
                        (input.client_x - rect.left) / m.cell_w,
                        (input.client_y - rect.top) / m.cell_h,
                    ));
                    d.edge = None;
                }
            }
            // a new gesture replaces any painted selection: offer the old
            // range a fade-out — its history coordinates still name the
            // same content (issue #441)
            let replaced = self.painted_selection();
            self.selection = Some(ScreenRange {
                start: cell,
                end: cell,
            });
            self.selection_head = Some(cell);
            effects.push(SurfaceEffect::RenderSetSelection { range: None });
            if let Some(range) = replaced {
                effects.push(SurfaceEffect::RenderSelectionFx {
                    kind: "clear",
                    range: Some(range_json(range)),
                });
            }
        }
        let mods = mods_of(input.shift_key, input.alt_key, input.ctrl_key);
        if to_mouse {
            self.send_structured_mouse("press", Some(button), cell, mods, &mut effects);
        } else if self.has_on_mouse && !input.shift_key && self.pane_mouse_capture != Some(false) {
            if let Some(d) = self.drag.as_mut() {
                d.reported = true;
            }
            self.send_structured_mouse("press", Some(button), cell, mods, &mut effects);
        }
        effects.push(SurfaceEffect::PointerCapture);
        void_result(effects)
    }

    pub fn pointer_move(&mut self, input: &PointerInput, rect: SurfaceRect) -> CoreResult {
        let mut effects = Vec::new();
        // pointer travel after release ends the deferred commit early —
        // the gesture is over, so this move is plain hover (issue #639)
        if self.drag.map(|d| d.settle.is_some()).unwrap_or(false) {
            self.finish_commit_settle(&mut effects);
        }
        // link press in flight: motion is swallowed until the release —
        // the suppressed down started no drag, so there is nothing to
        // track (TS: the surface never saw the press at all)
        if self.link_gesture.is_some() {
            return void_result(effects);
        }
        let Some(drag) = self.drag else {
            let mods = engine_mods(input.shift_key, input.alt_key, input.ctrl_key);
            self.queue_hover_motion(input.client_x, input.client_y, rect, mods, &mut effects);
            return void_result(effects);
        };
        self.hover_point = None;
        if drag.kind == DragKind::Mouse {
            let Some(cell) = self.cell_at(input.client_x, input.client_y, rect, &mut effects)
            else {
                return void_result(effects);
            };
            if let Some(d) = self.drag.as_mut() {
                d.moved = true;
            }
            let mods = mods_of(input.shift_key, input.alt_key, input.ctrl_key);
            if let Some(button) = drag.button {
                // coalesce to the latest cell per frame; tick() flushes
                self.pending_drag_motion = Some(PendingDragMotion {
                    button,
                    point: cell,
                    mods,
                });
                self.schedule(&mut effects);
            }
            return void_result(effects);
        }
        // select drag: the pointer may leave the grid — track it in cell
        // units (floats, so edge distance still scales the scroll speed)
        // and refresh the edge auto-scroll state (issue #433)
        if let Some(d) = self.drag.as_mut() {
            d.moved = true;
            if let Some(m) = self.metrics {
                d.pointer = Some((
                    (input.client_x - rect.left) / m.cell_w,
                    (input.client_y - rect.top) / m.cell_h,
                ));
                Self::update_edge_scroll(d, m);
            }
        }
        let mods = mods_of(input.shift_key, input.alt_key, input.ctrl_key);
        // refresh the copy: pointer/edge were just mutated through as_mut
        let drag = self.drag.unwrap_or(drag);
        // selection drag that also reports structured motion to the pane
        if self.has_on_mouse && drag.reported {
            if let Some(button) = drag.button {
                if let Some(cell) = self.cell_at(input.client_x, input.client_y, rect, &mut effects)
                {
                    self.pending_drag_motion = Some(PendingDragMotion {
                        button,
                        point: cell,
                        mods,
                    });
                }
            }
        }
        // the gesture anchor is fixed at pointer-down in engine history
        // coordinates; the moving end is re-derived from the pointer so it
        // tracks whatever content scrolls under it (issues #427/#433/#436)
        if let Some(end) = self.drag_end_cell(drag, &mut effects) {
            let range = ordered(drag.anchor, end);
            let was_painted = self.painted_selection().is_some();
            let empty = range_empty(range);
            self.selection = Some(range);
            self.selection_head = Some(end);
            self.cache_selection_rows(range, &mut effects);
            self.capture_scroll_probes(&mut effects);
            effects.push(SurfaceEffect::RenderSetSelection {
                range: if empty { None } else { Some(range_json(range)) },
            });
            // the drag's first non-empty range — and any re-grow after a
            // reverse drag emptied it — gets the enter response (issue #441)
            if !was_painted && !empty {
                effects.push(SurfaceEffect::RenderSelectionFx {
                    kind: "enter",
                    range: None,
                });
            }
        }
        self.schedule(&mut effects);
        void_result(effects)
    }

    /// `at` is the injected clock (TS `performance.now()`)
    pub fn pointer_up(&mut self, input: &PointerInput, rect: SurfaceRect) -> CoreResult {
        let mut effects = Vec::new();
        // link gesture release (issue #751): activate only when the up
        // lands on the exact cell the press started on — the TS
        // `link.pending` cell-equality check in `onLinkPointerUp`.
        // Any other release just ends the gesture; the suppressed
        // press means there is no drag/selection to finish.
        if let Some((col0, row0)) = self.link_gesture.take() {
            if let Some((col, row)) =
                self.viewport_cell_at_client_point(input.client_x, input.client_y, rect)
            {
                if col == col0 && row == row0 {
                    effects.push(SurfaceEffect::LinkActivate { col, row });
                }
            }
            return void_result(effects);
        }
        let Some(drag) = self.drag else {
            return void_result(effects);
        };
        // A release naming a different button is not this gesture's
        // end — each button reports its own edges, so a right/middle
        // release must not commit a left-button drag (issue #1181).
        if let Some(button) = drag.button {
            let ours = match button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right
                | MouseButton::WheelUp
                | MouseButton::WheelDown
                | MouseButton::WheelLeft
                | MouseButton::WheelRight => 2,
            };
            if input.button != ours {
                return void_result(effects);
            }
        }
        // queued motion must reach the pane before the release
        self.flush_drag_motion(&mut effects);
        let cell = self
            .cell_at(input.client_x, input.client_y, rect, &mut effects)
            .unwrap_or(drag.anchor);
        let mods = mods_of(input.shift_key, input.alt_key, input.ctrl_key);
        if drag.kind == DragKind::Mouse {
            self.drag = None;
            if let Some(button) = drag.button {
                self.send_structured_mouse("release", Some(button), cell, mods, &mut effects);
            }
            return void_result(effects);
        }
        if self.has_on_mouse && drag.reported {
            if let Some(button) = drag.button {
                self.send_structured_mouse("release", Some(button), cell, mods, &mut effects);
            }
        }
        // a second or third quick click widens to word/line — the local
        // `count` (not the clamped stored value) drives the widen decision,
        // matching TS where a 4th quick click still counts as >= 2
        let now = input.at;
        let count = if now - self.last_click_at < DOUBLE_CLICK_MS {
            self.last_click_count + 1
        } else {
            1
        };
        self.last_click_at = now;
        self.last_click_count = if count > 3 { 1 } else { count };
        if !drag.moved && count >= 2 {
            if let Some(m) = self.metrics {
                let point = ScreenPoint {
                    x: cell.x.min(m.cols as u16 - 1),
                    y: cell.y,
                };
                // `word_at`/`line_at` answer in engine kept rows; the
                // pointer cell is logical, so map through the viewport
                // on the snapshot stream and translate the widened
                // range back (issue #1636)
                let widened = self
                    .engine_row_for_logical(point.y, &mut effects)
                    .and_then(|engine_y| {
                        let ep = ScreenPoint {
                            x: point.x,
                            y: engine_y,
                        };
                        if count == 2 {
                            self.try_session(&mut effects, |s| s.word_at(ep))
                                .flatten()
                        } else {
                            self.try_session(&mut effects, |s| s.line_at(ep))
                                .flatten()
                        }
                    })
                    .map(|w| ScreenRange {
                        start: ScreenPoint {
                            x: w.start.x,
                            y: self.logical_row_for_engine(w.start.y, &mut effects),
                        },
                        end: ScreenPoint {
                            x: w.end.x,
                            y: self.logical_row_for_engine(w.end.y, &mut effects),
                        },
                    });
                if let Some(w) = widened {
                    self.drag = None;
                    self.selection = Some(w);
                    self.selection_head = Some(w.end);
                    self.cache_selection_rows(w, &mut effects);
                    self.capture_scroll_probes(&mut effects);
                    effects.push(SurfaceEffect::RenderSetSelection {
                        range: Some(range_json(w)),
                    });
                    let text = self.selection_text(w, &mut effects);
                    effects.push(SurfaceEffect::SelectionChange {
                        text: if text.is_empty() {
                            None
                        } else {
                            Some(text.clone())
                        },
                    });
                    if !text.is_empty() {
                        effects.push(SurfaceEffect::SelectionCommit { text });
                        effects.push(SurfaceEffect::RenderSelectionFx {
                            kind: "commit",
                            range: None,
                        });
                    }
                    self.schedule(&mut effects);
                    return void_result(effects);
                }
            }
        }
        // Release during a scroll flush (issue #639): the drag emitted
        // scroll_requests or the viewport moved mid-gesture, so in-flight
        // `pane.scroll` replies/`pane.scroll_changed` events may still be
        // landing. Keep the drag's end-tracking alive — edge auto-scroll
        // stops — and defer the commit until the viewport goes quiet;
        // mirror of the TS pointerUp settle branch.
        if drag.moved
            && drag.pointer.is_some()
            && (drag.scrolled || self.viewport_version != drag.down_version)
        {
            if let Some(d) = self.drag.as_mut() {
                d.edge = None;
                d.settle = Some(CommitSettle {
                    quiet: 0,
                    ticks: 0,
                    last_version: self.viewport_version,
                });
            }
            self.schedule(&mut effects);
            return void_result(effects);
        }
        self.drag = None;
        if let Some(sel) = self.selection {
            let empty = sel.start.x == sel.end.x && sel.start.y == sel.end.y;
            if empty {
                self.selection = None;
                self.selection_head = None;
                effects.push(SurfaceEffect::RenderSetSelection { range: None });
                effects.push(SurfaceEffect::SelectionChange { text: None });
            } else {
                let text = self.selection_text(sel, &mut effects);
                effects.push(SurfaceEffect::SelectionChange {
                    text: if text.is_empty() {
                        None
                    } else {
                        Some(text.clone())
                    },
                });
                if !text.is_empty() {
                    effects.push(SurfaceEffect::SelectionCommit { text });
                    effects.push(SurfaceEffect::RenderSelectionFx {
                        kind: "commit",
                        range: None,
                    });
                }
            }
        }
        self.schedule(&mut effects);
        void_result(effects)
    }

    pub fn pointer_cancel(&mut self) -> CoreResult {
        let mut effects = Vec::new();
        // a cancel during the post-release settle still commits — the
        // selection was already finished by the earlier pointer-up
        // (issue #639)
        if self.drag.map(|d| d.settle.is_some()).unwrap_or(false) {
            self.finish_commit_settle(&mut effects);
        }
        self.drag = None;
        self.hover_point = None;
        self.pending_drag_motion = None;
        self.link_gesture = None;
        void_result(effects)
    }

    pub fn pointer_leave(&mut self) -> CoreResult {
        self.hover_point = None;
        // the link gesture survives leave: with pointer capture the
        // release may still arrive outside the grid (the TS `pointerup`
        // listener sits on `window`, not the surface)
        void_result(Vec::new())
    }

    fn send_mouse(
        &mut self,
        action: MouseAction,
        button: Option<MouseButton>,
        cell: ScreenPoint,
        mods: u8,
        effects: &mut Vec<SurfaceEffect>,
    ) {
        if self.scroll_suppressed {
            return;
        }
        let Some(m) = self.metrics else {
            return;
        };
        let Some(top) = self.effective_viewport_top(effects) else {
            return;
        };
        let Some((col, row)) = mouse_report_cell(
            cell.x as f64,
            cell.y as f64,
            top as f64,
            m.cols as f64,
            m.rows as f64,
        ) else {
            return;
        };
        let mouse = EngineMouse {
            action,
            button,
            mods: Some(engine_mods(mods & 1 != 0, mods & 2 != 0, mods & 4 != 0)),
            col: col as u32,
            row: row as u32,
        };
        match self.provider.with_session(|s| s.encode_mouse(&mouse)) {
            Ok(bytes) => self.emit(&bytes, effects),
            Err(e) => self.fail(&e, effects),
        }
    }

    // ---- wheel -------------------------------------------------------------------------------------

    pub fn wheel(&mut self, input: &WheelInput, rect: SurfaceRect) -> CoreResult {
        let mut effects = Vec::new();
        if self.read_only {
            return void_result(effects);
        }
        let modes = match self.try_session(&mut effects, |s| s.modes()) {
            Some(m) => m,
            None => return void_result(effects),
        };
        if modes.mouse != MouseMode::None {
            // a program that took the mouse gets the wheel as button reports
            if let Some(cell) = self.cell_at(input.client_x, input.client_y, rect, &mut effects) {
                if let Some(name) = wheel_button(input.delta_x, input.delta_y) {
                    if let Some(button) = wheel_button_to_mouse(name) {
                        let mods = mods_of(input.shift_key, input.alt_key, input.ctrl_key);
                        self.send_mouse(MouseAction::Press, Some(button), cell, mods, &mut effects);
                        self.send_mouse(
                            MouseAction::Release,
                            Some(button),
                            cell,
                            mods,
                            &mut effects,
                        );
                    }
                }
            }
            return void_result(effects);
        }
        // Whole lines for this event (issue #1603): pixel-precise
        // deltas accumulate sub-line remainders against the cell
        // height — the Alacritty `scroll_px` port — while discrete
        // line deltas stay line-quantized. A zero result means the
        // remainder is still sub-line: nothing to report or scroll.
        let lines = self.wheel_lines(input.delta_y, input.pixel_delta);
        if lines == 0 {
            return void_result(effects);
        }
        if self.has_on_wheel {
            let cell = self.cell_at(input.client_x, input.client_y, rect, &mut effects);
            let target = cell.and_then(|c| self.attach_cell(c));
            // Coalesce to one host report per frame with the net line
            // count (issue #213 — the TS `wheelAccum` port): inertial
            // scrolling emits far more events than the display uses, and
            // each used to become its own `terminal_scroll`/`pane.scroll`
            // frame. The next `tick()` flushes the accumulator.
            let acc = self.pending_wheel.get_or_insert(PendingWheel {
                lines: 0,
                column: None,
                row: None,
                modifiers: mods_of(input.shift_key, input.alt_key, input.ctrl_key),
            });
            acc.lines += lines;
            acc.column = target.map(|t| t.0);
            acc.row = target.map(|t| t.1);
            acc.modifiers = mods_of(input.shift_key, input.alt_key, input.ctrl_key);
            self.schedule(&mut effects);
            return void_result(effects);
        }
        let history = match self.provider.with_session(|s| s.history()) {
            Ok(h) => h,
            Err(e) => {
                self.fail(&e, &mut effects);
                return void_result(effects);
            }
        };
        if history.scrollback == 0 {
            return void_result(effects);
        }
        self.scroll_by(-lines)
    }

    /// Wheel delta → signed whole lines (issue #1603).
    ///
    /// Line deltas (`pixel_delta == false`) keep the historical
    /// `Math.max(1, Math.round(|dy| / 40)) * sign(dy)` quantization —
    /// the input adapters already converted line counts to the 40 px
    /// `WHEEL_PIXELS_PER_LINE` grid.
    ///
    /// Pixel deltas accumulate into `wheel_px_accum` and emit one line
    /// per crossed cell height — the Alacritty `scroll_px` accumulator:
    /// trackpad deltas smaller than a row no longer each round up to a
    /// full line (the "scroll too fast" report), and the carried
    /// remainder keeps the long-run rate exact. A direction reversal
    /// discards the remainder so the flip responds on the first event.
    fn wheel_lines(&mut self, delta_y: f64, pixel_delta: bool) -> i64 {
        if delta_y == 0.0 {
            return 0;
        }
        if !pixel_delta {
            let sign = if delta_y > 0.0 {
                1i64
            } else {
                -1i64
            };
            return ((delta_y.abs() / WHEEL_PIXELS_PER_LINE).round() as i64).max(1) * sign;
        }
        if self.wheel_px_accum != 0.0 && delta_y.signum() != self.wheel_px_accum.signum() {
            self.wheel_px_accum = 0.0;
        }
        self.wheel_px_accum += delta_y;
        let cell_h = self
            .metrics
            .map(|m| m.cell_h)
            .filter(|h| *h > 0.0)
            .unwrap_or(WHEEL_PIXELS_PER_LINE);
        let lines = (self.wheel_px_accum / cell_h).trunc() as i64;
        self.wheel_px_accum -= lines as f64 * cell_h;
        lines
    }
}

/// JS `string.length`: UTF-16 code units.
fn utf16_len_pub(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Serialize a CoreResult to the adapter JSON shape `{effects, value}`.
pub fn result_json(r: CoreResult) -> Value {
    let effects: Vec<Value> = r
        .effects
        .iter()
        .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
        .collect();
    json!({"effects": effects, "value": r.value})
}

// ---- harness adapter ops ---------------------------------------------------------

use serde_json::Map as JsonMap;

fn req<'a>(input: &'a JsonMap<String, Value>, key: &str) -> Result<&'a Value, String> {
    input
        .get(key)
        .ok_or_else(|| format!("missing field: {key}"))
}

fn req_f64(input: &JsonMap<String, Value>, key: &str) -> Result<f64, String> {
    req(input, key)?
        .as_f64()
        .ok_or_else(|| format!("field {key} must be a number"))
}

fn req_bool(input: &JsonMap<String, Value>, key: &str) -> Result<bool, String> {
    req(input, key)?
        .as_bool()
        .ok_or_else(|| format!("field {key} must be a boolean"))
}

fn opt_bool(input: &JsonMap<String, Value>, key: &str) -> Option<bool> {
    input.get(key).and_then(Value::as_bool)
}

fn req_string(input: &JsonMap<String, Value>, key: &str) -> Result<String, String> {
    req(input, key)?
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("field {key} must be a string"))
}

fn opt_f64(input: &JsonMap<String, Value>, key: &str) -> Option<f64> {
    input.get(key).and_then(Value::as_f64)
}

fn opt_string(input: &JsonMap<String, Value>, key: &str) -> Option<String> {
    input.get(key).and_then(Value::as_str).map(str::to_string)
}

fn req_rect(input: &JsonMap<String, Value>) -> Result<SurfaceRect, String> {
    Ok(SurfaceRect {
        left: req_f64(input, "rect_left")?,
        top: req_f64(input, "rect_top")?,
    })
}

fn req_pointer(input: &JsonMap<String, Value>) -> Result<PointerInput, String> {
    Ok(PointerInput {
        button: req(input, "button")?
            .as_i64()
            .ok_or("button must be an integer")?,
        shift_key: req_bool(input, "shift")?,
        ctrl_key: req_bool(input, "ctrl")?,
        alt_key: req_bool(input, "alt")?,
        client_x: req_f64(input, "client_x")?,
        client_y: req_f64(input, "client_y")?,
        at: opt_f64(input, "at").unwrap_or(0.0),
    })
}

fn req_key(input: &JsonMap<String, Value>) -> Result<KeyInput, String> {
    Ok(KeyInput {
        code: req_string(input, "code")?,
        key: req_string(input, "key")?,
        key_code: req(input, "key_code")?
            .as_i64()
            .ok_or("key_code must be an integer")?,
        repeat: opt_bool(input, "repeat").unwrap_or(false),
        shift_key: opt_bool(input, "shift").unwrap_or(false),
        ctrl_key: opt_bool(input, "ctrl").unwrap_or(false),
        alt_key: opt_bool(input, "alt").unwrap_or(false),
        meta_key: opt_bool(input, "meta").unwrap_or(false),
        is_composing: opt_bool(input, "is_composing").unwrap_or(false),
    })
}

/// `surface_scrollback_key` input → shared `CopyKey` vocabulary
/// (`{kind:"char",ch}` / `{kind:"named",name}` / `{kind:"ctrl",ch}`).
/// `Named` borrows `'static`; the adapter process is short-lived, so the
/// parsed name is leaked rather than threading a lifetime through the op.
fn parse_copy_key(input: &JsonMap<String, Value>) -> Result<scrollback_mode::CopyKey, String> {
    let kind = req_string(input, "kind")?;
    let single_char = |key: &str| -> Result<char, String> {
        let s = req_string(input, key)?;
        let mut it = s.chars();
        match (it.next(), it.next()) {
            (Some(c), None) => Ok(c),
            _ => Err(format!("field {key} must be a single character")),
        }
    };
    match kind.as_str() {
        "char" => Ok(scrollback_mode::CopyKey::Char(single_char("ch")?)),
        "ctrl" => Ok(scrollback_mode::CopyKey::Ctrl(single_char("ch")?)),
        "named" => {
            let name = req_string(input, "name")?;
            if name.is_empty() {
                return Err("field name must be non-empty".to_string());
            }
            Ok(scrollback_mode::CopyKey::Named(Box::leak(
                name.into_boxed_str(),
            )))
        }
        other => Err(format!("unknown copy key kind {other}")),
    }
}

fn parse_colors(input: &JsonMap<String, Value>) -> Result<SurfaceColors, String> {
    let colors = req(input, "colors")?;
    let obj = colors.as_object().ok_or("colors must be an object")?;
    let ansi = obj
        .get("ansi")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Ok(SurfaceColors {
        foreground: obj
            .get("foreground")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        background: obj
            .get("background")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        cursor: obj
            .get("cursor")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        cursor_text: obj
            .get("cursorText")
            .and_then(Value::as_str)
            .map(str::to_string),
        ansi,
    })
}

/// Adapter state: at most one live surface per batch (mirrors the TS
/// adapter's single-instance surface ops).
#[derive(Default)]
pub struct SurfaceAdapter {
    pub core: Option<SurfaceCore>,
}

/// Dispatch one harness op; returns the JSON observation value.
pub fn run_op(
    op: &str,
    input: &JsonMap<String, Value>,
    state: &mut SurfaceAdapter,
) -> Result<Value, String> {
    let core = state
        .core
        .as_mut()
        .ok_or_else(|| "no surface: run surface_new first".to_string())?;
    let r = match op {
        "surface_write" => {
            let bytes = if let Some(hex) = opt_string(input, "hex") {
                (0..hex.len() / 2)
                    .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16))
                    .collect::<Result<Vec<u8>, _>>()
                    .map_err(|e| format!("bad hex: {e}"))?
            } else {
                req_string(input, "text")?.into_bytes()
            };
            core.write(&bytes)
        }
        "surface_measure" => core.measure(MeasureInput {
            host_width: req_f64(input, "host_width")?,
            host_height: req_f64(input, "host_height")?,
            advance: opt_f64(input, "advance").unwrap_or(0.0),
            probe_line_height: opt_f64(input, "probe_line_height").unwrap_or(0.0),
            dpr: opt_f64(input, "dpr").unwrap_or(1.0),
        }),
        "surface_scroll_to" => core.scroll_to(req(input, "rows")?.as_i64().unwrap_or(0)),
        "surface_scroll_by" => core.scroll_by(req(input, "lines")?.as_i64().unwrap_or(0)),
        "surface_scroll_to_bottom" => core.scroll_to_bottom(),
        "surface_scroll_page" => core.scroll_page(req_bool(input, "up")?),
        "surface_scroll_viewport_top" => core.scroll_viewport_top(),
        "surface_scroll_viewport_bottom" => core.scroll_viewport_bottom(),
        "surface_scroll_to_selection" => core.scroll_to_selection(),
        "surface_select_all" => core.select_all(),
        "surface_adjust_selection" => core.adjust_selection(match req_string(input, "direction")?
            .as_str()
        {
            "left" => SelectionAdjust::Left,
            "right" => SelectionAdjust::Right,
            "up" => SelectionAdjust::Up,
            "down" => SelectionAdjust::Down,
            "page_up" => SelectionAdjust::PageUp,
            "page_down" => SelectionAdjust::PageDown,
            "home" => SelectionAdjust::Home,
            "end" => SelectionAdjust::End,
            "beginning_of_line" => SelectionAdjust::BeginningOfLine,
            "end_of_line" => SelectionAdjust::EndOfLine,
            other => return Err(format!("bad adjust direction: {other}")),
        }),
        "surface_host_scroll" => core.host_scroll_changed(HostScrollInfo {
            offset_from_bottom: req(input, "offset_from_bottom")?
                .as_i64()
                .ok_or("offset_from_bottom must be an integer")?,
            max_offset_from_bottom: req(input, "max_offset_from_bottom")?
                .as_i64()
                .ok_or("max_offset_from_bottom must be an integer")?,
            viewport_rows: req(input, "viewport_rows")?
                .as_i64()
                .ok_or("viewport_rows must be an integer")?,
        }),
        "surface_cell_at" => core.cell_at_client_point(
            req_f64(input, "client_x")?,
            req_f64(input, "client_y")?,
            req_rect(input)?,
        ),
        "surface_hyperlink_uri_at" => core.hyperlink_uri_at_viewport(
            req(input, "col")?.as_i64().ok_or("col must be an integer")?,
            req(input, "row")?.as_i64().ok_or("row must be an integer")?,
        ),
        "surface_search" => core.search(&req_string(input, "needle")?),
        "surface_search_step" => core.search_step(&req_string(input, "toward")?),
        "surface_set_colors" => core.set_colors(parse_colors(input)?),
        "surface_set_background_opacity" => core.set_background_opacity(req_f64(input, "alpha")?),
        "surface_set_font" => {
            // line_height: absent = unchanged, null = clear, number = set
            let lh = match input.get("line_height") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => Some(Some(
                    v.as_f64().ok_or("line_height must be a number or null")?,
                )),
            };
            core.set_font(
                opt_string(input, "font_family"),
                opt_f64(input, "font_size"),
                lh,
            )
        }
        "surface_set_read_only" => core.set_read_only(req_bool(input, "read_only")?),
        "surface_set_mouse_capture" => {
            // capture: null = unknown (TS null), boolean = reported state
            let capture = match req(input, "capture")? {
                Value::Null => None,
                v => Some(v.as_bool().ok_or("capture must be a boolean or null")?),
            };
            core.set_mouse_capture(capture)
        }
        "surface_tick" => core.tick(),
        "surface_blink_toggle" => core.blink_toggle(),
        "surface_report_focus" => core.report_focus(req_bool(input, "focused")?),
        "surface_composition_start" => core.composition_start(),
        "surface_composition_end" => core.composition_end(&req_string(input, "data")?),
        "surface_before_input" => core.before_input_insert_text(
            &req_string(input, "data")?,
            opt_bool(input, "is_composing").unwrap_or(false),
        ),
        "surface_key_down" => core.key_down(&req_key(input)?),
        "surface_key_up" => core.key_up(&req_key(input)?),
        "surface_pointer_down" => core.pointer_down(&req_pointer(input)?, req_rect(input)?),
        "surface_pointer_move" => core.pointer_move(&req_pointer(input)?, req_rect(input)?),
        "surface_pointer_up" => core.pointer_up(&req_pointer(input)?, req_rect(input)?),
        "surface_pointer_cancel" => core.pointer_cancel(),
        "surface_pointer_leave" => core.pointer_leave(),
        "surface_wheel" => core.wheel(
            &WheelInput {
                delta_x: req_f64(input, "delta_x")?,
                delta_y: req_f64(input, "delta_y")?,
                pixel_delta: opt_bool(input, "pixel_delta").unwrap_or(false),
                shift_key: opt_bool(input, "shift").unwrap_or(false),
                ctrl_key: opt_bool(input, "ctrl").unwrap_or(false),
                alt_key: opt_bool(input, "alt").unwrap_or(false),
                client_x: req_f64(input, "client_x")?,
                client_y: req_f64(input, "client_y")?,
            },
            req_rect(input)?,
        ),
        "surface_paste" => core.paste(&req_string(input, "text")?),
        "surface_get_selection_text" => core.get_selection_text(),
        "surface_clear_selection" => core.clear_selection(),
        "surface_scrollback_enter" => core.enter_scrollback_mode(),
        "surface_scrollback_key" => core.scrollback_key(&parse_copy_key(input)?),
        "surface_scrollback_frame" => core.scrollback_frame(),
        "surface_scrollback_exit" => core.exit_scrollback_mode(),
        "surface_scrollback_snapshot" => {
            return Ok(json!({"effects": [], "value": core.scrollback_snapshot()}))
        }
        "surface_scrollback_active" => return Ok(json!(core.scrollback_active())),
        "surface_dispose" => core.dispose(),
        other => return Err(format!("unknown op: {other}")),
    };
    Ok(result_json(r))
}

/// Default terminal font when the host does not configure one
/// (issue #890). Electron resolves the `--font-mono` stack
/// (`ui-monospace, "SF Mono", Menlo, …`) through the DOM; on macOS the
/// rendered face matches Menlo — verified by the #809 compare leg,
/// where pinning Menlo took `26-narrow-viewport` to equivalent while
/// "SF Mono" regressed every pair. GPUI takes a single family and
/// does not resolve generic `monospace`, so the bare word fell back
/// to an unrelated face and skewed every cell metric.
pub fn default_font_family() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "Consolas"
    }
}

/// `surface_new` needs the state borrow differently — handled before the
/// `core` lookup above via this entry point.
pub fn run_bootstrap(
    op: &str,
    input: &JsonMap<String, Value>,
    state: &mut SurfaceAdapter,
) -> Result<Value, String> {
    if op != "surface_new" {
        return run_op(op, input, state);
    }
    if state.core.is_some() {
        return Err("surface already exists: dispose first".to_string());
    }
    let colors = parse_colors(input)?;
    let cols = req(input, "cols")?.as_u64().unwrap_or(80) as u16;
    let rows = req(input, "rows")?.as_u64().unwrap_or(24) as u16;
    let mut options = SessionOptions {
        cols,
        rows,
        ..Default::default()
    };
    if let Some(v) = opt_f64(input, "cell_w") {
        options.cell_w = Some(v);
    }
    if let Some(v) = opt_f64(input, "cell_h") {
        options.cell_h = Some(v);
    }
    if let Some(v) = input.get("scrollback_lines").and_then(Value::as_u64) {
        options.scrollback_lines = Some(v as u32);
    }
    let params = SurfaceParams {
        colors,
        font_family: opt_string(input, "font_family")
            .unwrap_or_else(|| default_font_family().to_string()),
        font_size: opt_f64(input, "font_size").unwrap_or(13.0),
        line_height: match input.get("line_height") {
            None | Some(Value::Null) => None,
            Some(v) => v.as_f64(),
        },
        read_only: opt_bool(input, "read_only").unwrap_or(false),
        has_on_mouse: opt_bool(input, "has_on_mouse").unwrap_or(false),
        has_on_wheel: opt_bool(input, "has_on_wheel").unwrap_or(false),
        is_mac: opt_bool(input, "is_mac").unwrap_or(false),
        keybinds_leg: match opt_string(input, "keybinds_leg").as_deref() {
            Some("herdr-ui") => "herdr-ui",
            Some("ui-cpui") => "ui-cpui",
            _ => "electron",
        },
        keybinds: keybinds::effective().clone(),
    };
    let core = SurfaceCore::<GhosttySession>::with_session(options, params)?;
    state.core = Some(core);
    Ok(json!({"effects": [], "value": null}))
}
