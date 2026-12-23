//! [`TerminalView`] — the GPUI entity mounting a [`TerminalSurface`]:
//! div + canvas + input handlers + `ElementInputHandler` IME bridge.
//!
//! Frame pipeline (mirrors the TS `requestAnimationFrame` loop):
//! canvas **prepaint** measures the grid once bounds are known, runs
//! `tick_frame` (core tick → collect/render effects → merged
//! [`FrameCache`]); **paint** walks the cache and executes every op
//! through [`paint_ops`]. Host-bound effects queue into the view's
//! event log via [`TerminalView::drain_events`]; the optional
//! [`SurfaceHandlers`] callbacks fire immediately for push-style hosts
//! (attach bytes, bridge reports).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, point, px, size, App, Bounds, ClipboardItem, Context, ElementInputHandler,
    FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, ScrollDelta, ScrollWheelEvent, StatefulInteractiveElement, Styled, UTF16Selection,
    Window,
};
use terminal_core::GhosttyPixels;
use terminal_render::data_plane::HistoryFetch;
use terminal_surface::SurfaceRect;

use crate::effects::{HostAction, HostRequest};
use crate::gpui_input::{
    copy_key, dom_button, is_find_chord, is_scrollback_entry_chord, key_input, pointer_input,
    wheel_input,
};
use crate::painter::paint_ops;
use crate::surface::{SurfaceConfig, TerminalSurface};
use crate::text_metrics::GpuiTextMetrics;

/// Everything the host must react to, flattened for the event log.
#[derive(Debug, Clone)]
pub enum SurfaceEvent {
    Action(HostAction),
    Request(HostRequest),
}

/// Raw input bytes sink — attach-stream writes.
pub type InputHandler = Rc<dyn Fn(&[u8])>;
/// `HostAction` push (mouse report, wheel, etc.).
pub type HostActionHandler = Rc<dyn Fn(&HostAction)>;
/// Scroll offset push in lines.
pub type ScrollHandler = Rc<dyn Fn(i64)>;
/// Viewport resize push `(cols, rows)`.
pub type ResizeHandler = Rc<dyn Fn(u32, u32)>;
/// Selection text push — `None` when the selection clears.
pub type SelectionChangeHandler = Rc<dyn Fn(Option<&str>)>;
/// Committed selection text.
pub type SelectionCommitHandler = Rc<dyn Fn(&str)>;
/// `paste_from_selection` / middle-click `primary-paste` request
/// (issue #1275): the host resolves its app-global selection
/// clipboard and delivers the text itself — an empty slot is a no-op
/// like Ghostty's UNAVAILABLE clipboard read.
pub type SelectionPasteHandler = Rc<dyn Fn()>;
/// Surface death notice.
pub type DeadHandler = Rc<dyn Fn(&str)>;
/// Named scroll request `(direction, lines)`.
pub type ScrollRequestHandler = Rc<dyn Fn(&'static str, u32)>;
/// Absolute scroll-viewport position.
pub type ScrollViewportHandler = Rc<dyn Fn(u64)>;
/// History fetch request.
pub type HistoryFetchHandler = Rc<dyn Fn(&HistoryFetch)>;
/// Pointer cell probe for pane links — `Some((col,row))` in
/// visible-viewport coordinates, `None` when the pointer leaves.
pub type LinkProbeHandler = Rc<dyn Fn(Option<(i64, i64)>)>;
/// Link press/release at `(col,row)`.
pub type LinkCellHandler = Rc<dyn Fn(i64, i64)>;
/// Raw paste text for the host's mode-aware paste channel.
pub type PasteTextHandler = Rc<dyn Fn(&str)>;

/// Optional push callbacks — when unset the events still land in
/// [`TerminalView::drain_events`] for pull-style hosts. herdr-ui sets
/// the callbacks for everything it consumes and never drains the log;
/// the log is bounded ([`EVENT_LOG_MAX`]) so that is safe (issue #713).
#[derive(Default)]
pub struct SurfaceHandlers {
    pub on_input: Option<InputHandler>,
    pub on_mouse_report: Option<HostActionHandler>,
    pub on_wheel: Option<HostActionHandler>,
    pub on_scroll: Option<ScrollHandler>,
    pub on_resize: Option<ResizeHandler>,
    pub on_selection_change: Option<SelectionChangeHandler>,
    pub on_selection_commit: Option<SelectionCommitHandler>,
    pub on_selection_paste: Option<SelectionPasteHandler>,
    pub on_dead: Option<DeadHandler>,
    pub on_scroll_request: Option<ScrollRequestHandler>,
    pub on_scroll_viewport: Option<ScrollViewportHandler>,
    pub on_history_fetch: Option<HistoryFetchHandler>,
    /// pointer cell probe for pane links (issue #751): `Some((col,row))`
    /// in visible-viewport coordinates while the pointer is over the
    /// grid, `None` when it leaves — the host debounces `Some` into
    /// `pane.link.resolve` and clears regions on `None`.
    pub on_link_probe: Option<LinkProbeHandler>,
    /// primary press inside a resolved link region — the host runs the
    /// TS `onLinkPointerDown` tail: operator intent + `pane.focus`.
    pub on_link_press: Option<LinkCellHandler>,
    /// link press released on the same cell — the host sends
    /// `pane.link.activate` (and opens the returned URL).
    pub on_link_activate: Option<LinkCellHandler>,
    /// raw paste text for the host's mode-aware paste channel (issue
    /// #434 — the TS `onPasteText` → herdr `pane.send_input` path).
    /// The attach stream carries no DECSET state, so the engine can
    /// never know the pane's bracketed-paste mode; newline-bearing
    /// `insertText` (a clipboard paste — typed Enter is a keystroke and
    /// IME commits arrive marked) is handed here as text instead of
    /// engine-encoded attach bytes.
    pub on_paste_text: Option<PasteTextHandler>,
}

/// Shared single-owner cell for scrollback copy mode (issue #1265):
/// every mounted [`TerminalView`] in one shell holds a clone; the
/// cell records which view currently owns the mode so a new entry
/// can exit the previous owner's mode first — the herdr
/// `enter_copy_mode` contract (one copy mode app-wide at a time).
/// Stale entries are harmless: `exit_scrollback_mode` is a no-op on
/// an inactive surface and dead weak refs fail `update` silently.
pub type ScrollbackOwner = Rc<RefCell<Option<gpui::WeakEntity<TerminalView>>>>;

/// Mount-time configuration.
pub struct TerminalViewConfig {
    pub surface: SurfaceConfig,
    /// attach-stream bytes sink — the product path writes these to the
    /// pane bridge; when unset they are only logged as events
    pub input_handler: Option<InputHandler>,
    /// write committed selections to the GPUI clipboard (TS `copy()`)
    pub clipboard: bool,
    pub handlers: SurfaceHandlers,
    /// shared scrollback copy-mode owner cell — `None` disables the
    /// single-owner handoff (standalone/test mounts).
    pub scrollback_owner: Option<ScrollbackOwner>,
}

impl Default for TerminalViewConfig {
    fn default() -> Self {
        Self {
            surface: SurfaceConfig::default(),
            input_handler: None,
            clipboard: true,
            handlers: SurfaceHandlers::default(),
            scrollback_owner: None,
        }
    }
}

/// Bound on the pull-style event log (issue #713). herdr-ui delivers
/// every host-bound effect through the [`SurfaceHandlers`] callbacks
/// and never drains this log, so an unbounded `VecDeque` grew for the
/// process lifetime on every mounted pane. Overflow sheds the OLDEST
/// events — a pulling host still sees the most recent output — and
/// counts the shed in [`TerminalView::events_dropped`].
const EVENT_LOG_MAX: usize = 1024;

/// Push one event onto the bounded log — drop-oldest past
/// [`EVENT_LOG_MAX`], counted via `dropped`.
fn push_event_log(events: &mut VecDeque<SurfaceEvent>, dropped: &mut u64, event: SurfaceEvent) {
    events.push_back(event);
    while events.len() > EVENT_LOG_MAX {
        events.pop_front();
        *dropped += 1;
    }
}

/// Composition-overlay state — the TS `.ghostty-composition` div:
/// marked text is a DOM mirror (no core call on update), position/font
/// come from the last `ImeView`/`ImeAnchor` effects.
#[derive(Debug, Default)]
struct ImeViewState {
    text: Option<String>,
    left: f64,
    top: f64,
    font: String,
    color: String,
}

/// Cached result of the two font probes the canvas prepaint needs —
/// `measure_advance`/`measure_line_height` each run a `shape_line`
/// through the window text system. Their outputs only feed
/// `measure_host_if_changed`, whose own key already covers
/// (host size, dpr, font family, font size): re-shaping every prepaint
/// was two shaping calls plus a `String` alloc per pane per painted
/// frame for inputs that change only on font/size/display moves
/// (issue #741). The cache key is exactly the probe-relevant subset of
/// the measure key, so a cache miss coincides with a re-measure.
#[derive(Debug)]
struct FontProbe {
    family: String,
    size_bits: u64,
    dpr_bits: u64,
    advance: f64,
    line_height: f64,
}

/// Probe cache shared between the view (test/diagnostic reads) and the
/// canvas prepaint closure, which cannot reach back into the entity.
#[derive(Default)]
struct FontProbeCache {
    probe: Option<FontProbe>,
    /// Shaping runs since mount — the regression counter for the
    /// per-frame probe waste (issue #741).
    recomputes: u64,
}

/// The GPUI terminal surface entity.
pub struct TerminalView {
    surface: Rc<RefCell<TerminalSurface<GpuiTextMetrics>>>,
    focus_handle: FocusHandle,
    /// canvas bounds from the last prepaint — event→client coords. Shared
    /// with the prepaint closure because `FnOnce` paint callbacks cannot
    /// reach back into the entity.
    bounds_cell: Rc<RefCell<Bounds<Pixels>>>,
    /// last focus state seen — drives `report_focus` transitions
    last_focused: bool,
    ime_view: ImeViewState,
    /// pending host output, drained by `drain_events` — bounded
    /// ([`EVENT_LOG_MAX`], drop-oldest); see [`Self::events_dropped`]
    events: VecDeque<SurfaceEvent>,
    /// Events shed by the log bound (issue #713) — diagnostics/tests.
    events_dropped: u64,
    handlers: SurfaceHandlers,
    input_handler: Option<InputHandler>,
    clipboard: bool,
    blink_task: Option<gpui::Task<()>>,
    /// Font-probe cache shared with the prepaint closure (issue #741).
    font_probe_cache: Rc<RefCell<FontProbeCache>>,
    /// Shared scrollback copy-mode owner cell (issue #1265) — see
    /// [`ScrollbackOwner`].
    scrollback_owner: Option<ScrollbackOwner>,
}

impl TerminalView {
    /// `metrics` wraps the app's [`gpui::TextSystem`] — pass
    /// `GpuiTextMetrics::new(cx.text_system().clone())` at the call site.
    pub fn new(
        options: terminal_core::SessionOptions,
        metrics: GpuiTextMetrics,
        config: TerminalViewConfig,
        cx: &mut Context<Self>,
    ) -> Self {
        let surface =
            TerminalSurface::new(options, metrics, config.surface).expect("terminal surface init");
        Self {
            surface: Rc::new(RefCell::new(surface)),
            focus_handle: cx.focus_handle(),
            bounds_cell: Rc::new(RefCell::new(Bounds::default())),
            last_focused: false,
            ime_view: ImeViewState::default(),
            events: VecDeque::new(),
            events_dropped: 0,
            handlers: config.handlers,
            input_handler: config.input_handler,
            clipboard: config.clipboard,
            blink_task: None,
            font_probe_cache: Rc::new(RefCell::new(FontProbeCache::default())),
            scrollback_owner: config.scrollback_owner,
        }
    }

    /// Shared handle to the surface model — attach bytes, data-plane
    /// calls and memory registration all go through here.
    pub fn surface(&self) -> Rc<RefCell<TerminalSurface<GpuiTextMetrics>>> {
        Rc::clone(&self.surface)
    }

    /// The text currently rendered in this pane's viewport — the
    /// observation surface the parity corpus reads (issue #705).
    /// Empty before the first measure/paint.
    pub fn visible_text(&self) -> String {
        self.surface.borrow_mut().visible_text()
    }

    /// Styled visible rows — parity probes that verify colours and
    /// attributes, not just glyphs (issue #640).
    pub fn visible_runs(&self) -> Vec<(u16, Vec<terminal_core::GhosttyRun>)> {
        self.surface.borrow_mut().visible_runs()
    }

    /// Live copy-on-select gate — `clipboard` config is mount-time;
    /// the settings surface flips it per commit like the TS
    /// `createSelectionCopy({ enabled: () => getTerminalSettings().
    /// copyOnSelect })` live read (issue #657, #440).
    pub fn set_clipboard(&mut self, enabled: bool) {
        self.clipboard = enabled;
    }

    /// The keyboard-focus handle — the shell's `focusPaneTerminal`
    /// analogue (issue #657): after a palette/goto action the view
    /// focuses the mounted pane surface so keystrokes land in the
    /// terminal, matching the TS deferred `focusPaneTerminal()`.
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Drain the host-output event log.
    pub fn drain_events(&mut self) -> Vec<SurfaceEvent> {
        self.events.drain(..).collect()
    }

    /// Events shed by the [`EVENT_LOG_MAX`] bound since mount —
    /// diagnostics/tests (issue #713). Cumulative: `drain_events`
    /// does not reset it.
    pub fn events_dropped(&self) -> u64 {
        self.events_dropped
    }

    /// Font-probe shaping runs since mount — should stay at ~1 per
    /// (font family, size, dpr) change, not one per painted frame
    /// (issue #741 regression counter).
    #[doc(hidden)]
    pub fn font_probe_recomputes(&self) -> u64 {
        self.font_probe_cache.borrow().recomputes
    }

    /// Push one host output through callbacks + event log.
    fn emit(&mut self, event: SurfaceEvent) {
        match &event {
            SurfaceEvent::Action(HostAction::Input { bytes }) => {
                if let Some(cb) = &self.input_handler {
                    cb(bytes);
                }
                if let Some(cb) = &self.handlers.on_input {
                    cb(bytes);
                }
            }
            SurfaceEvent::Action(action @ HostAction::MouseReport { .. }) => {
                if let Some(cb) = &self.handlers.on_mouse_report {
                    cb(action);
                }
            }
            SurfaceEvent::Action(action @ HostAction::Wheel { .. }) => {
                if let Some(cb) = &self.handlers.on_wheel {
                    cb(action);
                }
            }
            SurfaceEvent::Action(HostAction::Scroll { rows }) => {
                if let Some(cb) = &self.handlers.on_scroll {
                    cb(*rows);
                }
            }
            SurfaceEvent::Action(HostAction::Resize { cols, rows }) => {
                if let Some(cb) = &self.handlers.on_resize {
                    cb(*cols, *rows);
                }
            }
            SurfaceEvent::Action(HostAction::SelectionChange { text }) => {
                if let Some(cb) = &self.handlers.on_selection_change {
                    cb(text.as_deref());
                }
            }
            SurfaceEvent::Action(HostAction::SelectionCommit { text }) => {
                if let Some(cb) = &self.handlers.on_selection_commit {
                    cb(text);
                }
            }
            SurfaceEvent::Action(HostAction::SelectionPaste) => {
                if let Some(cb) = &self.handlers.on_selection_paste {
                    cb();
                }
            }
            SurfaceEvent::Action(HostAction::Dead { message }) => {
                if let Some(cb) = &self.handlers.on_dead {
                    cb(message);
                }
            }
            SurfaceEvent::Action(HostAction::ScrollRequest { direction, lines }) => {
                if let Some(cb) = &self.handlers.on_scroll_request {
                    cb(direction, *lines);
                }
            }
            SurfaceEvent::Action(HostAction::ScrollViewport { offset_from_bottom }) => {
                if let Some(cb) = &self.handlers.on_scroll_viewport {
                    cb(*offset_from_bottom);
                }
            }
            SurfaceEvent::Action(HostAction::HistoryFetch {
                anchor,
                rows,
                format,
            }) => {
                if let Some(cb) = &self.handlers.on_history_fetch {
                    cb(&HistoryFetch {
                        anchor: *anchor,
                        rows: *rows,
                        format: *format,
                    });
                }
            }
            SurfaceEvent::Action(HostAction::LinkPress { col, row }) => {
                if let Some(cb) = &self.handlers.on_link_press {
                    cb(*col, *row);
                }
            }
            SurfaceEvent::Action(HostAction::LinkActivate { col, row }) => {
                if let Some(cb) = &self.handlers.on_link_activate {
                    cb(*col, *row);
                }
            }
            _ => {}
        }
        push_event_log(&mut self.events, &mut self.events_dropped, event);
    }

    /// Drain the surface's pending host output into callbacks + the
    /// event log, then handle host requests (focus, IME, capture).
    fn pump_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (actions, requests) = self.surface.borrow_mut().take_host_output();
        for action in actions {
            match action {
                HostAction::ScheduleFrame => cx.notify(),
                HostAction::BlinkArm { delay_ms } => self.arm_blink(delay_ms, cx),
                HostAction::BlinkDisarm => self.disarm_blink(),
                HostAction::ScrollRequest { direction, lines } => {
                    // TS fallback with no authoritative viewport handler:
                    // scroll the local kept history — "up" reveals older.
                    // A host that wired `on_scroll_request` owns the
                    // scroll instead (issue #1636): the local fallback
                    // would desync the engine viewport from the host's
                    // `pane.scroll` offset and strand selection
                    // highlights on unrelated rows.
                    if self.handlers.on_scroll_request.is_some() {
                        self.emit(SurfaceEvent::Action(HostAction::ScrollRequest {
                            direction,
                            lines,
                        }));
                    } else {
                        let delta = if direction == "up" {
                            lines as i64
                        } else {
                            -(lines as i64)
                        };
                        {
                            let mut s = self.surface.borrow_mut();
                            // client_scroll_by routes through the C4
                            // ClientViewport when a data-plane client is
                            // attached (emits ScrollViewport + history
                            // fetches); unattached it falls back to the
                            // engine scroll like the TS surface
                            let _ = s.client_scroll_by(delta);
                        }
                        // the scroll queued fresh output — pump it too
                        self.pump_output(window, cx);
                    }
                }
                HostAction::SelectionCommit { ref text } => {
                    if self.clipboard {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        self.surface.borrow_mut().play_copy_fx();
                    }
                    self.emit(SurfaceEvent::Action(action));
                }
                // scrollback yank is an explicit user copy — bypasses
                // the copy-on-select gate like the TS `yankSelection`
                HostAction::CopyText { ref text } => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    self.emit(SurfaceEvent::Action(action));
                }
                other => self.emit(SurfaceEvent::Action(other)),
            }
        }
        for request in requests {
            match request {
                HostRequest::ImeView {
                    text,
                    left,
                    top,
                    font,
                    color,
                } => {
                    // Issue #1644: the core re-emits `ImeView` with the
                    // empty start payload when scroll/resize moves the
                    // composition geometry mid-composition — keep the
                    // mirrored marked text instead of blanking it.
                    let marked = if text.is_empty() {
                        self.ime_view.text.clone().unwrap_or_default()
                    } else {
                        text
                    };
                    self.ime_view = ImeViewState {
                        text: Some(marked),
                        left,
                        top,
                        font,
                        color,
                    };
                }
                HostRequest::ImeViewHide => self.ime_view.text = None,
                HostRequest::Focus => window.focus(&self.focus_handle),
                other => self.emit(SurfaceEvent::Request(other)),
            }
        }
    }

    /// Same drain for call sites without a `Window` (IME input-handler
    /// callbacks get one, but keeping one path is simpler); requests
    /// that need a window (`Focus`) are recorded as events there.
    fn pump_output_plain(&mut self, cx: &mut Context<Self>) {
        let (actions, requests) = self.surface.borrow_mut().take_host_output();
        for action in actions {
            match action {
                HostAction::ScheduleFrame => cx.notify(),
                HostAction::BlinkArm { delay_ms } => self.arm_blink(delay_ms, cx),
                HostAction::BlinkDisarm => self.disarm_blink(),
                HostAction::ScrollRequest { direction, lines } => {
                    // Same handler-preference as `pump_output` (issue
                    // #1636): a wired `on_scroll_request` owns the
                    // authoritative scroll; only the bare fallback
                    // scrolls the local kept history.
                    if self.handlers.on_scroll_request.is_some() {
                        self.emit(SurfaceEvent::Action(HostAction::ScrollRequest {
                            direction,
                            lines,
                        }));
                    } else {
                        let delta = if direction == "up" {
                            lines as i64
                        } else {
                            -(lines as i64)
                        };
                        {
                            let mut s = self.surface.borrow_mut();
                            let _ = s.client_scroll_by(delta);
                        }
                        self.pump_output_plain(cx);
                    }
                }
                HostAction::SelectionCommit { ref text } => {
                    if self.clipboard {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        self.surface.borrow_mut().play_copy_fx();
                    }
                    self.emit(SurfaceEvent::Action(action));
                }
                other => self.emit(SurfaceEvent::Action(other)),
            }
        }
        for request in requests {
            match request {
                HostRequest::ImeView {
                    text,
                    left,
                    top,
                    font,
                    color,
                } => {
                    // Issue #1644: same marked-text preservation as
                    // `pump_output` — geometry refreshes carry the
                    // empty start payload.
                    let marked = if text.is_empty() {
                        self.ime_view.text.clone().unwrap_or_default()
                    } else {
                        text
                    };
                    self.ime_view = ImeViewState {
                        text: Some(marked),
                        left,
                        top,
                        font,
                        color,
                    };
                }
                HostRequest::ImeViewHide => self.ime_view.text = None,
                other => self.emit(SurfaceEvent::Request(other)),
            }
        }
    }

    fn arm_blink(&mut self, delay_ms: u32, cx: &mut Context<Self>) {
        self.disarm_blink();
        let entity = cx.entity().downgrade();
        self.blink_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay_ms as u64))
                .await;
            // blink_toggle re-arms BlinkArm through the core while the
            // cursor keeps blinking — each arm respawns this task
            entity
                .update(cx, |view, cx| {
                    let mut s = view.surface.borrow_mut();
                    if s.blink_toggle().is_ok() {
                        cx.notify();
                    }
                })
                .ok();
        }));
    }

    fn disarm_blink(&mut self) {
        self.blink_task = None;
    }

    /// The badge's convenience action (issue #686 — the `sendEnter`
    /// port of `PaneTerminal.tsx`): Enter is what the reported prompts
    /// expect (Vim hit-enter, less `--More--`). It is a real keystroke
    /// through `key_down`/`key_up` — the exact path a typed Enter
    /// takes, so keyboard modes apply and the emitted bytes leave as
    /// the same `Input` host action a keystroke produces. Hosts route
    /// that action through their attach-egress gate, so an observe
    /// pane promotes into the operator role exactly like typing
    /// (issue #584 contract preserved).
    fn send_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let composing = self.surface.borrow().composition_active();
        let keystroke = gpui::Keystroke {
            modifiers: gpui::Modifiers::default(),
            key: "enter".to_string(),
            key_char: None,
        };
        let input = key_input(&keystroke, false, composing);
        self.run_op(
            |s| {
                s.key_down(&input)?;
                s.key_up(&input)
            },
            window,
            cx,
        );
    }

    /// The `SurfaceRect` the core expects — element origin in window px.
    fn surface_rect(&self) -> SurfaceRect {
        let b = *self.bounds_cell.borrow();
        SurfaceRect {
            left: f64::from(f32::from(b.origin.x)),
            top: f64::from(f32::from(b.origin.y)),
        }
    }

    fn client_point(&self, position: Point<Pixels>) -> (f64, f64) {
        (
            f64::from(f32::from(position.x)),
            f64::from(f32::from(position.y)),
        )
    }

    /// Viewport cell under a client point for the pane-link probe
    /// (issue #751) — `None` outside the grid or before first measure.
    fn link_probe_cell(&self, x: f64, y: f64) -> Option<(i64, i64)> {
        let rect = self.surface_rect();
        self.surface
            .borrow()
            .viewport_cell_at_client_point(x, y, rect)
    }

    /// Monotonic ms clock for the selection-fx player — `Instant`-based
    /// so tests and the view share one implementation.
    fn now_ms() -> f64 {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
    }

    /// Run one surface op and pump its output — the shared tail of every
    /// event handler.
    fn run_op(
        &mut self,
        op: impl FnOnce(&mut TerminalSurface<GpuiTextMetrics>) -> Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let mut s = self.surface.borrow_mut();
            let _ = op(&mut s);
        }
        self.pump_output(window, cx);
        cx.notify();
    }
}

/// Mean advance of a probe string under the terminal font — the TS
/// canvas `measureText` equivalent.
fn measure_advance(window: &Window, font_family: &str, font_size: f64) -> f64 {
    let spec = format!("{}px {}", font_size, font_family);
    let Some(parsed) = crate::style::parse_font_spec(&spec) else {
        return -1.0;
    };
    let probe = "0123456789abcdefghij";
    let run = gpui::TextRun {
        len: probe.len(),
        font: parsed.font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        probe.into(),
        px(parsed.size),
        std::slice::from_ref(&run),
        None,
    );
    let w = f64::from(f32::from(line.width));
    if w <= 0.0 {
        -1.0
    } else {
        w / probe.chars().count() as f64
    }
}

/// The font's own line height — the TS `fontLineHeight` DOM probe
/// ("Mg" bounding height) approximated by shaped ascent+descent.
fn measure_line_height(window: &Window, font_family: &str, font_size: f64) -> f64 {
    let spec = format!("{}px {}", font_size, font_family);
    let Some(parsed) = crate::style::parse_font_spec(&spec) else {
        return 0.0;
    };
    let run = gpui::TextRun {
        len: 2,
        font: parsed.font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line("Mg".into(), px(parsed.size), &[run], None);
    let h = f64::from(f32::from(line.ascent)) + f64::from(f32::from(line.descent));
    if h <= 0.0 {
        0.0
    } else {
        h
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // DECSET 1004 focus transitions — the TS `focus`/`blur` listeners
        let focused = self.focus_handle.is_focused(window);
        if focused != self.last_focused {
            self.last_focused = focused;
            {
                let mut s = self.surface.borrow_mut();
                let _ = s.report_focus(focused);
            }
            self.pump_output(window, cx);
        }
        // host output queued by the last prepaint tick — dispatch now
        // that we have entity context for callbacks/notify
        self.pump_output(window, cx);

        // The input-wait badge state (issue #686): the surface refreshes
        // it after every attach write / grid measure; the badge quotes
        // the program's own prompt verbatim like the TS host.
        let (awaiting_prompt, badge_fg, badge_bg, link_hover) = {
            let s = self.surface.borrow();
            let colors = s.colors();
            (
                s.awaiting_prompt().map(str::to_string),
                colors.foreground.clone(),
                colors.background.clone(),
                // resolved pane link under the pointer → pointer cursor
                // (the TS `.ghostty-surface.is-link` rule, issue #751)
                s.link_hover_active(),
            )
        };

        let surface_rc = Rc::clone(&self.surface);
        let images_rc = self.surface.borrow().images();
        let scene_rc = self.surface.borrow().scene.clone();
        let focus = self.focus_handle.clone();
        let bounds_cell = Rc::clone(&self.bounds_cell);
        let entity = cx.entity();

        let prepaint_surface = Rc::clone(&surface_rc);
        let prepaint_probe = Rc::clone(&self.font_probe_cache);
        let prepaint = move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
            *bounds_cell.borrow_mut() = bounds;
            let mut s = prepaint_surface.borrow_mut();
            // grid measure first (it may emit RenderSetMetrics), then the
            // per-frame tick that collects+renders the scene
            let w = f64::from(f32::from(bounds.size.width));
            let h = f64::from(f32::from(bounds.size.height));
            if w > 0.0 && h > 0.0 {
                let dpr = f64::from(window.scale_factor());
                // Font probes are cacheable: their inputs are exactly the
                // probe-relevant subset of the measure key, so an
                // unchanged (family, size, dpr) reuses the last shaped
                // metrics instead of running two `shape_line`s + a
                // `String` alloc every painted frame (issue #741).
                let (advance, probe_line_height) = {
                    let mut cache = prepaint_probe.borrow_mut();
                    let family = s.font_family();
                    let size = s.font_size();
                    let hit = cache.probe.as_ref().is_some_and(|p| {
                        p.family == family
                            && p.size_bits == size.to_bits()
                            && p.dpr_bits == dpr.to_bits()
                    });
                    if hit {
                        let p = cache.probe.as_ref().unwrap();
                        (p.advance, p.line_height)
                    } else {
                        let advance = measure_advance(window, family, size);
                        let line_height = measure_line_height(window, family, size);
                        cache.recomputes += 1;
                        cache.probe = Some(FontProbe {
                            family: family.to_string(),
                            size_bits: size.to_bits(),
                            dpr_bits: dpr.to_bits(),
                            advance,
                            line_height,
                        });
                        (advance, line_height)
                    }
                };
                let _ = s.measure_host_if_changed(w, h, advance, probe_line_height, dpr);
            }
            let now = TerminalView::now_ms();
            let _ = s.tick_frame(now);
            drop(s);
            bounds
        };

        let paint =
            move |bounds: Bounds<Pixels>, _: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                // IME input handler for this element — only registered while
                // the surface holds focus (Window::handle_input checks)
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                let surface = surface_rc.borrow();
                let fc = surface.frame_cache();
                let base = bounds.origin;
                let cell_h = fc.cell_h.max(1.0);
                let mut images = match images_rc.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                let scene = Arc::clone(&scene_rc);
                let mut fetch = move |id: u32, _generation: u64| -> Option<Arc<GhosttyPixels>> {
                    let mut scene = scene.lock().ok()?;
                    scene
                        .session()
                        .image_pixels(id)
                        .ok()
                        .flatten()
                        .map(Arc::new)
                };
                let images = &mut *images;
                for ops in fc.rows.values() {
                    let _ = paint_ops(ops, base, cell_h, images, &mut fetch, window, cx);
                }
                let overlay = fc.overlay.clone();
                let _ = paint_ops(&overlay, base, cell_h, images, &mut fetch, window, cx);
            };

        let mut root = div()
            .size_full()
            .track_focus(&self.focus_handle)
            .key_context("TerminalSurface")
            // pointer cursor while a resolved pane link is hovered
            // (issue #751 — the TS `.is-link` affordance)
            .when(link_hover, |el| el.cursor_pointer())
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                // Pane-find chord (issue #750): the shell layer owns the
                // find bar — swallow the keystroke so ⌃⇧F never reaches
                // the pty. It still bubbles to the shell's key handler,
                // which opens the bar for this focused surface.
                if is_find_chord(&event.keystroke) {
                    return;
                }
                // Scrollback copy mode (issue #1265): while active every
                // key routes to the mode — unrecognized ones are
                // swallowed, matching herdr's modal contract.
                if view.surface.borrow().scrollback_active() {
                    if let Some(ck) = copy_key(&event.keystroke) {
                        view.run_op(|s| s.scrollback_key(&ck), window, cx);
                    }
                    return;
                }
                // Entry chord — the canonical `pane.scrollback_mode`
                // registry binding (issue #1265). Single-owner
                // handoff (herdr `enter_copy_mode`): the previous
                // owner's mode exits first — its entry offset is
                // restored — before this surface enters.
                if is_scrollback_entry_chord(&event.keystroke) {
                    if let Some(cell) = &view.scrollback_owner {
                        let prev = cell.borrow_mut().take();
                        if let Some(weak) = prev {
                            let _ = weak.update(cx, |v, cx| {
                                v.run_op(
                                    |s| {
                                        let _ = s.exit_scrollback_mode();
                                        Ok(())
                                    },
                                    window,
                                    cx,
                                );
                            });
                        }
                        *cell.borrow_mut() = Some(cx.entity().downgrade());
                    }
                    view.run_op(|s| s.enter_scrollback_mode(), window, cx);
                    return;
                }
                let is_composing = view.surface.borrow().composition_active();
                let input = key_input(&event.keystroke, event.is_held, is_composing);
                view.run_op(|s| s.key_down(&input), window, cx);
            }))
            .on_key_up(cx.listener(|view, event: &KeyUpEvent, window, cx| {
                let is_composing = view.surface.borrow().composition_active();
                let input = key_input(&event.keystroke, false, is_composing);
                view.run_op(|s| s.key_up(&input), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    window.focus(&view.focus_handle);
                    let (x, y) = view.client_point(event.position);
                    let input = pointer_input(
                        dom_button(event.button),
                        x,
                        y,
                        &event.modifiers,
                        TerminalView::now_ms(),
                    );
                    let rect = view.surface_rect();
                    view.run_op(|s| s.pointer_down(&input, rect), window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    let (x, y) = view.client_point(event.position);
                    let input = pointer_input(
                        dom_button(event.button),
                        x,
                        y,
                        &event.modifiers,
                        TerminalView::now_ms(),
                    );
                    let rect = view.surface_rect();
                    view.run_op(|s| s.pointer_down(&input, rect), window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    let (x, y) = view.client_point(event.position);
                    let input = pointer_input(
                        dom_button(event.button),
                        x,
                        y,
                        &event.modifiers,
                        TerminalView::now_ms(),
                    );
                    let rect = view.surface_rect();
                    view.run_op(|s| s.pointer_down(&input, rect), window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    let (x, y) = view.client_point(event.position);
                    let input = pointer_input(
                        dom_button(event.button),
                        x,
                        y,
                        &event.modifiers,
                        TerminalView::now_ms(),
                    );
                    let rect = view.surface_rect();
                    view.run_op(|s| s.pointer_up(&input, rect), window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    let (x, y) = view.client_point(event.position);
                    let input = pointer_input(
                        dom_button(event.button),
                        x,
                        y,
                        &event.modifiers,
                        TerminalView::now_ms(),
                    );
                    let rect = view.surface_rect();
                    view.run_op(|s| s.pointer_up(&input, rect), window, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    let (x, y) = view.client_point(event.position);
                    let input = pointer_input(
                        dom_button(event.button),
                        x,
                        y,
                        &event.modifiers,
                        TerminalView::now_ms(),
                    );
                    let rect = view.surface_rect();
                    view.run_op(|s| s.pointer_up(&input, rect), window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, window, cx| {
                let (x, y) = view.client_point(event.position);
                // buttonless move = hover; pressed move = drag
                let button = event.pressed_button.map(dom_button).unwrap_or(-1);
                let input = pointer_input(button, x, y, &event.modifiers, TerminalView::now_ms());
                let rect = view.surface_rect();
                view.run_op(|s| s.pointer_move(&input, rect), window, cx);
                // pane-link hover probe (issue #751): the TS host's
                // `pointermove` → debounced `pane.link.resolve`. Fires
                // on every move — the host dedupes cells and debounces.
                let cell = view.link_probe_cell(x, y);
                if let Some(cb) = view.handlers.on_link_probe.clone() {
                    cb(cell);
                }
                // OSC 8 hover (issue #1374): `pane.link.resolve`
                // excludes OSC 8 regions by design, so the local
                // engine's own hyperlink refs drive the same
                // pointer-cursor affordance via `link_hover_active`.
                let uri = cell.and_then(|(c, r)| {
                    view.surface
                        .borrow_mut()
                        .hyperlink_uri_at_viewport(c, r)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                });
                let changed = view
                    .surface
                    .borrow_mut()
                    .set_link_hover_local(uri.is_some())
                    .unwrap_or(false);
                if changed {
                    cx.notify();
                }
            }))
            // a link press released outside the grid still ends the
            // gesture — the cell lookup there yields `None`, so it can
            // never activate (the TS `pointerup` sits on `window`)
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    if !view.surface.borrow().link_gesture_pending() {
                        return;
                    }
                    let (x, y) = view.client_point(event.position);
                    let input = pointer_input(
                        dom_button(event.button),
                        x,
                        y,
                        &event.modifiers,
                        TerminalView::now_ms(),
                    );
                    let rect = view.surface_rect();
                    view.run_op(|s| s.pointer_up(&input, rect), window, cx);
                }),
            )
            .on_scroll_wheel(cx.listener(|view, event: &ScrollWheelEvent, window, cx| {
                let (x, y) = view.client_point(event.position);
                let (dx, dy, pixel_delta) = match event.delta {
                    ScrollDelta::Pixels(p) => {
                        (f64::from(f32::from(p.x)), f64::from(f32::from(p.y)), true)
                    }
                    ScrollDelta::Lines(l) => {
                        // the core divides by WHEEL_PIXELS_PER_LINE (40) —
                        // convert line deltas to the same pixel magnitudes
                        (f64::from(l.x) * 40.0, f64::from(l.y) * 40.0, false)
                    }
                };
                let input = wheel_input(dx, dy, pixel_delta, &event.modifiers, x, y);
                let rect = view.surface_rect();
                view.run_op(|s| s.wheel(&input, rect), window, cx);
            }))
            .child(canvas(prepaint, paint).size_full());

        // pointer leaving the surface clears the link probe — the TS
        // `pointerleave` → `clearLinkHover` (issue #751). The div is
        // not stateful (no `.id()`), so the fluent `on_hover` is
        // unavailable; the imperative `Interactivity` hook takes a
        // plain closure — the probe callback is already an `Rc`.
        if let Some(cb) = self.handlers.on_link_probe.clone() {
            let surface = Rc::clone(&self.surface);
            root.interactivity().on_hover(move |hovered, _window, _cx| {
                if !*hovered {
                    cb(None);
                    // OSC 8 hover flag clears with the probe (issue
                    // #1374) — `link_hover_active` feeds the cursor.
                    let _ = surface.borrow_mut().set_link_hover_local(false);
                }
            });
        }

        // IME composition overlay — the TS `.ghostty-composition` div
        if let Some(text) = self.ime_view.text.clone() {
            let iv = &self.ime_view;
            let font = if iv.font.is_empty() {
                "monospace".to_string()
            } else {
                iv.font.clone()
            };
            let color =
                crate::style::parse_color(&iv.color).unwrap_or_else(|| gpui::rgb(0xeeeeee).into());
            root = root.child(
                div()
                    .absolute()
                    .left(px(iv.left as f32))
                    .top(px(iv.top as f32))
                    .text_size(px(12.0))
                    .font_family(font)
                    .text_color(color)
                    .child(text),
            );
        }

        // Input-wait badge (issue #686 — the `awaitingPrompt` overlay
        // of `PaneTerminal.tsx`): top edge, not bottom — the prompt
        // itself lives on the screen's bottom rows, so a bottom overlay
        // would cover the very text the badge exists to make visible.
        // The pill occludes the mouse so a click on it never reaches
        // the terminal's pointer reporting underneath.
        if let Some(prompt) = awaiting_prompt {
            let fg = crate::style::parse_color(&badge_fg)
                .unwrap_or_else(|| gpui::rgb(0xeeeeee).into());
            let bg = crate::style::parse_color(&badge_bg)
                .unwrap_or_else(|| gpui::rgb(0x101010).into());
            let border = fg.opacity(0.25);
            let label = fg.opacity(0.65);
            root = root.child(
                div()
                    .absolute()
                    .top(px(8.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("terminal.awaiting-input")
                            .debug_selector(|| "terminal.awaiting-input".to_string())
                            .occlude()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .max_w(px(560.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .px(px(10.0))
                            .py(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(label)
                                    .child("Program is waiting for input — "),
                            )
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .text_size(px(11.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(fg)
                                    .truncate()
                                    .child(prompt),
                            )
                            .child(
                                div()
                                    .id("terminal.awaiting-enter")
                                    .debug_selector(|| "terminal.awaiting-enter".to_string())
                                    .flex_none()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(fg.opacity(0.12))
                                    .text_size(px(11.0))
                                    .text_color(fg)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(fg.opacity(0.22)))
                                    .child("Send Enter")
                                    .on_click(cx.listener(|view, _ev: &gpui::ClickEvent, window, cx| {
                                        view.send_enter(window, cx);
                                    })),
                            ),
                    ),
            );
        }
        root
    }
}

impl gpui::EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: std::ops::Range<usize>,
        _adjusted_range: &mut Option<std::ops::Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        None
    }

    /// The marked (composing) text range — drives the platform's IME
    /// candidate window placement.
    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.ime_view.text.as_ref().map(|t| 0..t.len())
    }

    /// Commit/cancel of marked text: with an active composition this is
    /// `compositionend`; otherwise plain `beforeinput` insertText.
    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let had_marked = self.ime_view.text.is_some();
        self.ime_view.text = None;
        if had_marked {
            // composition ended without a replace — treat as cancel
            {
                let mut s = self.surface.borrow_mut();
                let _ = s.composition_end("");
            }
            self.pump_output_plain(cx);
        }
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            return;
        }
        let had_marked = self.ime_view.text.is_some();
        // Issue #434: newline-bearing insertText can only be a clipboard
        // paste — Enter arrives as a keystroke and IME commits come
        // through `composition_end`. Route the raw text through the
        // host's paste channel so the server wraps it in bracketed-paste
        // markers iff the pane enabled mode 2004 (the attach stream
        // carries no mode state for the engine to encode from).
        if !had_marked
            && (text.contains('\n') || text.contains('\r'))
            && self.handlers.on_paste_text.is_some()
        {
            if let Some(cb) = self.handlers.on_paste_text.clone() {
                cb(text);
            }
            cx.notify();
            return;
        }
        {
            let mut s = self.surface.borrow_mut();
            if had_marked {
                // IME commit — `compositionend` carries the final string;
                // the tracker's echo dedupes any insertText echo
                self.ime_view.text = None;
                let _ = s.composition_end(text);
            } else {
                let _ = s.before_input_insert_text(text, false);
            }
        }
        self.pump_output_plain(cx);
        cx.notify();
    }

    /// Marked-text updates — `compositionupdate` in DOM terms: a pure
    /// overlay mirror, no core call (matches the TS handler).
    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<std::ops::Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let starting = self.ime_view.text.is_none();
        if starting {
            {
                let mut s = self.surface.borrow_mut();
                let _ = s.composition_start();
            }
            self.pump_output_plain(cx);
        }
        self.ime_view.text = Some(new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: std::ops::Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // anchor the IME candidate window at the composition cell — the
        // ImeView payload carries the overlay's scene-px origin
        self.ime_view.text.as_ref()?;
        Some(Bounds::new(
            point(px(self.ime_view.left as f32), px(self.ime_view.top as f32)),
            size(px(1.0), px(1.0)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    //! Issue #713: the pull-style event log is bounded — overflow sheds
    //! the oldest events and counts them, so a host that never drains
    //! (herdr-ui delivers everything via `SurfaceHandlers`) cannot grow
    //! memory per mounted pane.

    use super::*;
    use crate::effects::HostAction;

    fn dead_event(i: usize) -> SurfaceEvent {
        SurfaceEvent::Action(HostAction::Dead {
            message: format!("e{i}"),
        })
    }

    #[test]
    fn event_log_sheds_oldest_past_bound() {
        let mut events = VecDeque::new();
        let mut dropped = 0u64;
        for i in 0..(EVENT_LOG_MAX + 5) {
            push_event_log(&mut events, &mut dropped, dead_event(i));
        }
        assert_eq!(events.len(), EVENT_LOG_MAX);
        assert_eq!(dropped, 5);
        // The newest events survive; the oldest were shed.
        let drained: Vec<_> = events.drain(..).collect();
        assert!(matches!(
            &drained[0],
            SurfaceEvent::Action(HostAction::Dead { message }) if message == "e5"
        ));
        assert!(matches!(
            drained.last(),
            Some(SurfaceEvent::Action(HostAction::Dead { message })) if message == &format!("e{}", EVENT_LOG_MAX + 4)
        ));
    }

    #[test]
    fn event_log_under_bound_never_sheds() {
        let mut events = VecDeque::new();
        let mut dropped = 0u64;
        for i in 0..8 {
            push_event_log(&mut events, &mut dropped, dead_event(i));
        }
        assert_eq!(events.len(), 8);
        assert_eq!(dropped, 0);
    }
}
