//! Product terminal host (issue #1006, parent #940, slice D).
//!
//! Owns the live [`TerminalAttach`]s the composed shell mounts: one
//! attach per visible pane, created lazily on first render, fed by
//! [`BridgeHost::drain_terminal_inbound`], pumped into attach frames
//! through the `SessionHub` send path (`decode_client_frame` +
//! `handle_frame`, the same guard the GPUI `PaneLink::send` applies).
//!
//! Paint goes through `ui.custom(tag, ..)` elements whose tags this
//! host assigns; [`TerminalHost::paint`] is called from
//! `App::paint(tag, ..)` and forwards to `TerminalSurface::paint_frame`.
//! Input is routed per frame from `ui.input()`: pointer/wheel to the
//! pane under the pointer (cached paint rect, the documented one-frame
//! lag), keys/text only to the pane the user clicked into — app
//! shortcuts (`input.shortcuts`) are never forwarded.
//!
//! Input contract (L1c, `docs/design/cpui/rendering-input.md`):
//! pointer capture latches on `HostRequest::PointerCapture` and
//! re-asserts `ui.grab` every frame until primary release; the platform
//! paste chord reroutes `input.text` through `paste_text` (the
//! mode-aware attach paste frame) while `feed_keys` drops the
//! chord's own key event. IME is wired through the vendored
//! `CustomOptions::ime()` patch (vendor/cpui/PATCH.md eighth entry):
//! the focused mount is the frame's IME target, so composition commits
//! and preedit arrive via `input.text`/`input.preedit` into
//! `feed_input`, which drives the engine's `composition_start`/
//! `composition_end` lifecycle (issue #1034). `ImeView`/`ImeViewHide`
//! latch per mount and `paint` draws the marked text above the cell
//! grid (the GPUI leg's `.ghostty-composition` div); `ImeAnchor`
//! latches the cell-grid caret rect which `mount_element` passes to
//! `CustomOptions::ime_caret` (PATCH.md seventeenth entry) so the
//! candidate window opens at the composition cell, not the element
//! bounds.
//! `HostRequest::Focus` sets the host-side focus flag, which *is* the
//! focus action in this input model (keys route by `focused`, there
//! is no OS-level focus to move). Surface colors and the window
//! background follow the Ghostty appearance-sync path ported from the
//! GPUI/Electron clients (issue #1097): `AppearanceMode::Ghostty`
//! re-resolves `ghostty_config::load_palette` on a 2 s TTL, pushes the
//! resolved palette through [`surface_colors_for`], and syncs
//! `background-opacity`/`background-image` per mount — the
//! `sync_terminal_background` port. Non-ghostty modes keep the
//! token/fallback ramp, the honest equivalent of
//! `getTerminalSurfaceColors` without sync.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpui::{FontKind, FontSet, Frame, Rect, Response, Ui};
use ghostty_config::{GhosttyMode, GhosttyPalette};
use herdr_bridge::egress::ScrollInfo;
use protocol_codec::decode_client_frame;
use serde_json::{json, Map, Value};
use terminal_core::ScreenRange;
use terminal_render::{SceneBackgroundImage, TextMetrics};
use terminal_surface::{
    HostScrollInfo, LinkRegion, MeasureInput, SurfaceColors, SurfaceMetrics, SurfaceRect,
};

use crate::appearance::AppearanceMode;
use crate::bridge_host::{BridgeHost, RpcResultFrame, TerminalInbound};
use crate::terminal::attach::{
    session_options, AttachChannel, AttachProbes, TerminalAttach, LINK_ACTIVATE_PREFIX,
};
use crate::terminal::metrics::CpuiTextMetrics;
use crate::terminal::surface::{HostRequest, SurfaceConfig, TerminalSurface};

/// `FALLBACK_ANSI` — the xterm.js hues for the dark terminal
/// (`src/lib/prefs/theme.ts`).
const ANSI_DARK: [&str; 16] = [
    "#2e3436", "#cc0000", "#4e9a06", "#c4a000", "#3465a4", "#75507b", "#06989a", "#d3d7cf",
    "#555753", "#ef2929", "#8ae234", "#fce94f", "#729fcf", "#ad7fa8", "#34e2e2", "#eeeeec",
];
/// `FALLBACK_ANSI_LIGHT` — same hues re-leveled for a light
/// background (issue #480).
const ANSI_LIGHT: [&str; 16] = [
    "#2e3436", "#cc0000", "#4e9a06", "#a08000", "#3465a4", "#75507b", "#06989a", "#767676",
    "#888a85", "#ef2929", "#3e7c00", "#967000", "#4a7ab5", "#8a5a91", "#0a7d7d", "#555753",
];

/// Foreground, cursor and ANSI ramps for the resolved appearance.
fn fallback_colors(dark: bool) -> (&'static str, &'static str, &'static [&'static str; 16]) {
    if dark {
        ("#f5f5f5", "#b4cbff", &ANSI_DARK)
    } else {
        ("#18181b", "#26384e", &ANSI_LIGHT)
    }
}

fn terminal_card_background(dark: bool) -> String {
    let card = crate::tokens::tokens(dark).card;
    let [r, g, b] = [card.r, card.g, card.b].map(|channel| (channel * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Default colors for the live terminal, including the Pen pane's card fill.
fn surface_colors(dark: bool) -> SurfaceColors {
    let (fg, cursor, ansi) = fallback_colors(dark);
    SurfaceColors {
        foreground: fg.into(),
        background: terminal_card_background(dark),
        cursor: cursor.into(),
        cursor_text: None,
        ansi: ansi.iter().map(|c| c.to_string()).collect(),
    }
}

/// `resolveDark()` in `src/lib/prefs/theme.ts`: manual modes pin the
/// scheme, `System` follows the OS hint, `Ghostty` follows the
/// resolved palette's mode and falls back to the OS hint while no
/// palette resolves (the `isGhosttyActive()` gate).
fn resolved_dark(mode: AppearanceMode, palette: Option<&GhosttyPalette>, system_dark: bool) -> bool {
    match mode {
        AppearanceMode::Dark => true,
        AppearanceMode::Light => false,
        AppearanceMode::System => system_dark,
        AppearanceMode::Ghostty => palette
            .map(|p| p.mode == GhosttyMode::Dark)
            .unwrap_or(system_dark),
    }
}

/// `getTerminalSurfaceColors` with Ghostty appearance sync (issue
/// #1097): while `mode == Ghostty` and a palette resolved, the
/// palette's colors override the fallback ramp slot-by-slot — sparse
/// `palette[i]` entries keep the scheme ramp, matching the TS
/// `theme?.[key] ?? fallback[i]` merge. `cursor_text` passes through
/// verbatim: `cell-foreground`/`cell-background` keywords are resolved
/// against the effective cell colors at paint time by the scene
/// (`resolve_cursor_color`, upstream issue #382).
fn surface_colors_for(
    mode: AppearanceMode,
    palette: Option<&GhosttyPalette>,
    system_dark: bool,
) -> SurfaceColors {
    let dark = resolved_dark(mode, palette, system_dark);
    let ghostty = (mode == AppearanceMode::Ghostty).then_some(palette).flatten();
    let Some(p) = ghostty else {
        return surface_colors(dark);
    };
    let (fg_fb, cursor_fb, ansi_fb) = fallback_colors(dark);
    SurfaceColors {
        foreground: p.foreground.clone().unwrap_or_else(|| fg_fb.into()),
        background: p
            .background
            .clone()
            .unwrap_or_else(|| terminal_card_background(dark)),
        cursor: p.cursor_color.clone().unwrap_or_else(|| cursor_fb.into()),
        cursor_text: p.cursor_text.clone(),
        ansi: (0..16)
            .map(|i| {
                p.palette[i]
                    .clone()
                    .unwrap_or_else(|| ansi_fb[i].to_string())
            })
            .collect(),
    }
}

/// How often the Ghostty config/theme files are re-read while
/// `AppearanceMode::Ghostty` is active — the bounded native stand-in
/// for the Electron `onGhosttyTheme` watcher (`GHOSTTY_PALETTE_TTL`
/// in `app_view.rs`).
const GHOSTTY_PALETTE_TTL: Duration = Duration::from_secs(2);

/// Decoded-pixel ceiling for a `background-image` — 64 MP ≈ 256 MiB
/// of RGBA, matching `terminal-view`'s `MAX_BACKGROUND_PIXELS`.
const MAX_BACKGROUND_PIXELS: u64 = 64 * 1024 * 1024;

/// Decode a PNG/JPEG `background-image` file to straight RGBA8 —
/// port of `terminal_view::decode_background_file` (issue #807).
/// The caller falls back to the plain background on any failure, like
/// the TS `src === null` path.
///
/// The error is a coarse reason, never the path — diagnostics must
/// distinguish "image not loaded" without exposing private file
/// locations (issue #1216). `"io"` marks transient failures (missing
/// file, permission/TCC denial) that may heal and are retried;
/// `"invalid"`, `"too_large"` and `"undecodable"` are permanent for
/// the configured file.
fn decode_background_file(path: &Path, max_bytes: u64) -> Result<(u32, u32, Vec<u8>), &'static str> {
    let meta = std::fs::metadata(path).map_err(|_| "io")?;
    if !meta.is_file() {
        return Err("invalid");
    }
    if meta.len() > max_bytes {
        return Err("too_large");
    }
    let img = image::ImageReader::open(path)
        .map_err(|_| "io")?
        .with_guessed_format()
        .map_err(|_| "undecodable")?
        .decode()
        .map_err(|_| "undecodable")?;
    let (w, h) = (img.width() as u64, img.height() as u64);
    if w == 0 || h == 0 {
        return Err("invalid");
    }
    if w.saturating_mul(h) > MAX_BACKGROUND_PIXELS {
        return Err("too_large");
    }
    let rgba = img.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// A decoded `background-image` — `(width, height, rgba)` behind one
/// Arc so the per-path cache shares the pixel buffer cheaply.
struct DecodedBackground {
    width: u32,
    height: u32,
    rgba: Arc<Vec<u8>>,
}

/// Per-path `background-image` decode state (issue #1134): `Loading`
/// while a worker thread performs the blocking open/decode off the UI
/// thread, `Ready` once the pixels land, `Failed` when they do not.
/// Permanent failures (`invalid`/`too_large`/`undecodable`) cache like
/// the TS `backgroundImageCache` (issue #807); transient `io`
/// failures — a missing file or a TCC-gated path such as `~/Documents`
/// whose grant may arrive later — retry after
/// [`BG_IMAGE_RETRY_TTL`] so a permission change heals without an app
/// restart (issue #1216).
enum BgImageState {
    Loading,
    Ready(Arc<DecodedBackground>),
    Failed {
        reason: &'static str,
        /// `Some` = transient failure eligible for retry; `None` =
        /// permanent, never retried.
        retry_at: Option<Instant>,
    },
}

/// How long a transient `background-image` decode failure waits before
/// the next attempt — long enough to stay off the per-frame path,
/// short enough that a freshly granted folder permission shows up
/// without an app restart.
const BG_IMAGE_RETRY_TTL: Duration = Duration::from_secs(30);

/// Whether the cache entry for `path` should (re)spawn a decode
/// worker — absent entries and elapsed transient failures do.
fn bg_image_needs_decode(state: Option<&BgImageState>) -> bool {
    match state {
        None => true,
        Some(BgImageState::Failed { retry_at, .. }) => {
            retry_at.is_some_and(|t| t.elapsed() >= BG_IMAGE_RETRY_TTL)
        }
        Some(_) => false,
    }
}

/// Host-level `background-image` sync state for diagnostics —
/// distinguishes "no image configured" from "decode in flight" from
/// "decode failed" without exposing the private path (issue #1216).
#[derive(Debug, Clone)]
struct BgImageDiag {
    /// A `background-image` is configured by the active sync.
    configured: bool,
    /// `none` | `loading` | `ready` | `failed`.
    state: &'static str,
    /// Decode failure reason (`io`, `invalid`, `too_large`,
    /// `undecodable`) — never the path.
    reason: Option<&'static str>,
}

impl Default for BgImageDiag {
    fn default() -> Self {
        Self {
            configured: false,
            state: "none",
            reason: None,
        }
    }
}

/// The inputs [`surface_colors_for`] reads, recorded after each
/// applied sync — the change-detection key for `colors_state`.
#[derive(Debug, Clone, PartialEq)]
struct ColorsState {
    mode: AppearanceMode,
    palette: Option<GhosttyPalette>,
    dark: bool,
}

/// The per-mount record of the last applied Ghostty window
/// background — the `TerminalBackgroundState` half of the GPUI
/// `bg_applied` compare (`PaneTerminal::bg_applied`).
#[derive(Debug, Clone, PartialEq)]
struct GhosttyBgApplied {
    /// `background-opacity` — relative to the scene's opaque
    /// background, clamped 0..=1 by the scene.
    opacity: f64,
    image: Option<BgImageApplied>,
}

/// The applied `background-image` — path plus the resolved spec
/// fields (`SceneBackgroundImage` has no `PartialEq`, so the compare
/// state stores the fields and rebuilds the spec on apply).
#[derive(Debug, Clone, PartialEq)]
struct BgImageApplied {
    path: String,
    width: u32,
    height: u32,
    /// `background-image-opacity` (relative to `background-opacity`,
    /// may exceed 1).
    opacity: f64,
    position: String,
    fit: String,
    repeat: bool,
}

impl BgImageApplied {
    /// The `set_background_image` spec — width/height are the decoded
    /// pixel dimensions the scene needs for placement.
    fn spec(&self) -> SceneBackgroundImage {
        SceneBackgroundImage {
            width: f64::from(self.width),
            height: f64::from(self.height),
            opacity: self.opacity,
            position: self.position.clone(),
            fit: self.fit.clone(),
            repeat: self.repeat,
        }
    }
}

/// Latched `HostRequest::ImeView` payload (issue #1034) — the
/// composition overlay's surface-local origin, font spec and colour,
/// plus the marked text. `text` is mirrored from `input.preedit` each
/// frame by the host (the GPUI leg's view-side marked-text mirror —
/// the engine's `ImeView.text` only ever carries the empty start
/// payload).
#[derive(Debug, Clone)]
struct ImeViewState {
    text: String,
    left: f64,
    top: f64,
    font: String,
    color: String,
}

/// Debounce state for the `pane.link.resolve` hover probe (issue
/// #751) — the TS `PaneTerminal.tsx` 120 ms timer: the cell under the
/// pointer and when it was first seen. `sent` latches once the RPC is
/// on the wire so a still pointer does not re-resolve every tick; a
/// cell change or a `None` probe resets it.
#[derive(Debug, Clone, Copy)]
struct LinkProbe {
    col: i64,
    row: i64,
    since: Instant,
    sent: bool,
}

/// `LINK_RESOLVE_DEBOUNCE` — `AppView`'s 120 ms (the TS `setTimeout`).
const LINK_RESOLVE_DEBOUNCE: Duration = Duration::from_millis(120);

/// `PaneIo::set_link_probe` parity — a repeat of the current cell keeps
/// the running debounce; any other cell restarts it; `None` (pointer
/// leave / suppressed input) clears it.
fn set_link_probe(probe: &mut Option<LinkProbe>, cell: Option<(i64, i64)>) {
    match cell {
        Some((col, row)) if probe.is_some_and(|p| p.col == col && p.row == row) => {}
        Some((col, row)) => {
            *probe = Some(LinkProbe {
                col,
                row,
                since: Instant::now(),
                sent: false,
            });
        }
        None => *probe = None,
    }
}

/// `parse_link_regions` parity (`AppView`, issue #751) — the
/// `pane.link.resolve` payload's `regions` array → viewport-row link
/// regions for `SurfaceCore::set_link_regions`.
fn parse_link_regions(payload: &Value) -> Vec<LinkRegion> {
    payload
        .get("regions")
        .and_then(Value::as_array)
        .map(|rs| {
            rs.iter()
                .filter_map(|r| {
                    Some(LinkRegion {
                        row: r.get("row")?.as_i64()?,
                        start_col: r.get("start_col")?.as_i64()?,
                        end_col: r.get("end_col")?.as_i64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// herdr `app::actions::safe_web_url` parity (issue #1374) — only
/// http(s) URLs may reach the platform opener; `pane.link.activate`
/// returns raw OSC 8 URIs without a scheme check.
fn safe_web_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// `window.open(url)` / GPUI `App::open_url` parity (issue #751) —
/// the vendored cpui exposes no URL-open API, so spawn the platform
/// opener. Fire-and-forget: a failed open leaves the link inert like
/// the TS `window.open` returning null.
fn open_url(url: &str) {
    if !safe_web_url(url) {
        return;
    }
    // Test hook (issue #938 live evidence): `HOXAY_CPUI_URL_OPENER`
    // replaces the platform opener so the link-activation chain is
    // observable end-to-end without launching a real browser.
    // `HOXAY_CPUI_URL_OPENER_ARGS` (whitespace-split) precedes the URL
    // argument — Windows legs route through `cmd.exe /c <script>`.
    if let Ok(opener) = std::env::var("HOXAY_CPUI_URL_OPENER") {
        if !opener.is_empty() {
            let mut cmd = std::process::Command::new(opener);
            if let Ok(args) = std::env::var("HOXAY_CPUI_URL_OPENER_ARGS") {
                cmd.args(args.split_whitespace());
            }
            let _ = cmd.arg(url).spawn();
            return;
        }
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    let _ = cmd.spawn();
}

/// One mount's find-bar state — the Electron `PaneTerminal`
/// `searchOpen`/`searchNeedle`/`matchCount` triple (issue #1243).
/// `needle` is an `Rc<RefCell>` so the bar's `ui.text_input` edits it
/// in place while the host diffs it against `applied` (the last query
/// the engine ran) once per frame.
struct FindBar {
    /// Editable query text — owned by the bar's text input.
    needle: Rc<RefCell<String>>,
    /// Needle last sent to `surface.search` — change detection.
    applied: String,
    /// Match count reported by the last `search` — the bar's counter.
    matches: usize,
}

/// One mounted pane's attach, plus the view-side bookkeeping the
/// framework-free [`TerminalAttach`] deliberately leaves to the host.
struct Mounted {
    attach: TerminalAttach,
    /// `(machine, pane_id)` — the forensics attach-ledger keys
    /// (`note_frame_sent`/`note_attach`/`note_detach`).
    machine: String,
    pane_id: String,
    /// `ui.custom` tag → key reverse lookup lives on the host.
    tag: u32,
    /// Last painted interior rect (window coordinates) — `feed_pointer`
    /// and `measure_host` consume it with the documented one-frame lag.
    rect: Option<Rect>,
    /// Painted size last fed to `measure_host` — re-measure only on
    /// change (the `measure_host_if_changed` role the GPUI leg has).
    /// The fourth element is the surface font size: a Ghostty
    /// font-size chord changes it without a rect change and must
    /// re-measure too (issue #1251).
    measured: Option<(f64, f64, f64, f64)>,
    /// Pointer was inside `rect` last frame — drives leave synthesis.
    pointer_inside: bool,
    /// Last `mount_element` response — `ui.grab` needs it while the
    /// engine holds pointer capture (L1c contract).
    response: Option<Response>,
    /// Latched by `HostRequest::PointerCapture`, cleared on primary
    /// release — DOM pointer-capture parity (`ui.grab` is per-frame,
    /// so the host re-asserts it every frame while latched).
    capture: bool,
    /// Last surface pipeline error (measure/tick/paint/feed) — the
    /// `let _ =` call sites record here so live-evidence probes can
    /// see a silently failing surface instead of a black mount.
    last_surface_error: Option<String>,
    /// Hex of the first `terminal_data` payload — live-evidence runs
    /// (#938) inspect the real attach stream's leading bytes (mode
    /// sets, clears, screen dumps) when the painted grid disagrees
    /// with `pane.read`.
    first_data_hex: Option<String>,
    /// Whether the attach stream ever emitted mode-2026 ESU
    /// (`\x1b[?2026l`) — ghostty-vt buffers the whole screen between
    /// BSU/ESU, so a missing terminator leaves the grid blank.
    saw_esu: bool,
    /// `terminal_data` payload count for this mount.
    data_frames: u64,
    /// Last attach-link lifecycle stage reported through
    /// `terminal_link_stage` frames (`none` until the first stage
    /// arrives) — issue #1047 forensics.
    link_stage: String,
    /// Concatenated inbound payload (capped) — live-evidence runs
    /// replay the real attach stream offline when the painted grid
    /// disagrees with `pane.read`.
    data_log: Vec<u8>,
    /// BEL counter shared with the engine's `on_bell` callback
    /// (issue #752) — a count delta rings the 900 ms bell dot.
    bells: Arc<AtomicU64>,
    /// Last consumed bell count.
    bell_seen: u64,
    /// Frame-clock ms until which the bell dot stays lit.
    bell_until: f64,
    /// Bell dot visible this frame — `paint` draws it.
    bell_on: bool,
    /// Frame-clock ms deadline for the next cursor-blink phase flip —
    /// armed by `pump.blink_arm_ms`, cleared by `blink_disarm` or a
    /// fired toggle (the core re-arms while the cursor blinks).
    blink_deadline_ms: Option<f64>,
    /// OSC 52 clipboard writes queued by the engine's
    /// Standard terminal writes, drained once per host frame.
    clip_writes: Arc<Mutex<Vec<String>>>,
    /// Latest `HostRequest::ImeView` — drawn as the marked-text
    /// overlay over the cell grid in `paint` (issue #1034).
    ime_view: Option<ImeViewState>,
    /// Latest `HostRequest::ImeAnchor` — the cell-grid caret rect in
    /// surface-local coordinates, fed to `CustomOptions::ime_caret`
    /// for the focused mount's IME target (one-frame lag, same as the
    /// paint-rect cache).
    ime_anchor: Option<Rect>,
    /// Cumulative marked-text `frame.text` calls — live-evidence runs
    /// (#1034) prove the overlay path executed, not just that state
    /// latched.
    ime_draws: u64,
    /// Pane-link hover probe (issue #751) — the cell under the pointer
    /// feeding the debounced `pane.link.resolve`.
    link_probe: Option<LinkProbe>,
    /// Resolved link regions are installed on the surface — cleared
    /// when the probe goes away (`clearLinkHover` parity).
    link_regions_active: bool,
    /// Last Ghostty window background pushed to this surface — the
    /// `PaneTerminal::bg_applied` compare (issue #1097); `None` until
    /// the first successful sync.
    bg_applied: Option<GhosttyBgApplied>,
    /// Content revision fed to `CustomOptions::revision` — bumped on
    /// every visual mutation (surface schedule, IME, bell, links,
    /// color/background sync). A stable value lets damage tracking
    /// skip the mount on frames where nothing changed (issue #1180).
    paint_rev: u64,
    /// Element-local repaint bands declared at the last `mount_element`
    /// — fed to `CustomOptions::damage_rects` so a repaint covers only
    /// rows that changed (issue #1236). Reused while
    /// `damage_pending` is empty so the paint-entry hash stays stable.
    damage_rects: Vec<Rect>,
    /// Rows whose painted pixels may still differ from the screen —
    /// scene dirty rows no declared band has covered yet. The render
    /// that produces the frame being painted happens *after*
    /// `mount_element` in the same pass, so bands always describe the
    /// previous pass's render; rows dirtied since then stay pending
    /// and repaint on the next pass (issue #1236).
    damage_pending: BTreeSet<u16>,
    /// Dirty rows of the most recent render — the predictor half of
    /// the next declaration: the render producing the frame being
    /// painted happens after `mount_element`, so last render's rows
    /// are the best available guess at this one's (issue #1236).
    damage_predict: BTreeSet<u16>,
    /// Rows covered by `damage_rects` — subtracted from
    /// `damage_pending` once that paint has run.
    damage_declared: BTreeSet<u16>,
    /// Last declaration was whole-element (`damage` empty) — clears
    /// all pending rows.
    damage_declared_all: bool,
    /// `mount_element` ran this pass — `frame` only subtracts
    /// `damage_declared` for mounts whose element was actually built.
    damage_armed: bool,
    /// Last `TerminalSurface::render_seq` seen — dirty rows merge
    /// exactly once per render.
    damage_seq: u64,
    /// Find-bar state while open (`⌘F`, issue #1243) — `None` = closed.
    find: Option<FindBar>,
    /// Query text kept across close — the Electron `searchNeedle`
    /// state survives `closeSearch`; the engine highlights do not.
    find_saved: String,
    /// DECSET 1004 last-reported state — `report_focus` fires only on
    /// keyboard-ownership transitions (issue #1016).
    focus_reported: bool,
}

/// Diagnostics view of one mounted pane — see
/// [`TerminalHost::probe`].
#[derive(Debug)]
pub struct MountProbe {
    /// `subscribe_terminal` currently armed for this attach.
    pub subscribed: bool,
    /// Engine/attach death reason once `terminal_closed` lands —
    /// revocable for wire closes: the host reconciles it against the
    /// bridge's `closed_panes` mark each frame (issue #1215).
    pub dead: Option<String>,
    /// Host-side keyboard-focus flag (click-to-focus model).
    pub focused: bool,
    /// Last painted interior rect in window logical pixels.
    pub rect: Option<Rect>,
    /// Measured cell grid + cell pixel size.
    pub metrics: Option<SurfaceMetrics>,
    /// Live selection range in screen coordinates, when any.
    pub selection: Option<ScreenRange>,
    /// Committed selection text (`None` when the read fails).
    pub selection_text: Option<String>,
    /// Whether display/pointer/copy consumers are suppressed while the
    /// scroll binding is unverified (issue #1636 audit diagnostics).
    pub scroll_suppressed: bool,
    /// Attach outbox ledger — every client frame this pane sent,
    /// oldest first (`subscribe_terminal`, `terminal_input`,
    /// `terminal_resize`, `terminal_scroll`, `terminal_mouse`, `rpc`).
    pub outbox: Vec<Value>,
    /// `(text, overlay)` op counts of the surface's last
    /// `RenderFrame` — cpui renders full frames (`render_full`), so a
    /// healthy grid reports hundreds of text ops.
    pub frame_ops: (usize, usize),
    /// Cumulative `FillText` ops handed to the cpui painter — nonzero
    /// proves the cell grid emitted glyphs at least once.
    pub text_ops_painted: u64,
    /// Rows awaiting band repaint (issue #1236) — the next
    /// `mount_element` declares sub-rect damage covering exactly these
    /// rows; zero means the last declaration covered everything dirty.
    pub damage_pending_rows: usize,
    /// Band rectangles declared at the last `mount_element` — empty
    /// means whole-element damage was declared.
    pub damage_bands: usize,
    /// Engine DECSET 1004 (`focus_event`) mode state — the live
    /// focus-reporting check asserts the pane program actually
    /// enabled reporting before expecting CSI I/O frames.
    pub focus_reports: bool,
    /// Scene's rendered screen text (issue #705 accessor) — the
    /// engine-side truth a pixel check is judged against.
    pub visible_text: String,
    /// `(viewport_y, text)` per visible row — lets the live check aim
    /// the selection drag at a row that actually holds glyphs.
    pub visible_rows: Vec<(u16, String)>,
    /// The cursor cell the overlay paints this frame — `(row, col)` in
    /// viewport coordinates plus its visual style; `None` while
    /// blinking off, suppressed or outside the grid (issue #1764
    /// last-row live evidence).
    pub cursor: Option<(u16, u16, terminal_core::CursorStyle)>,
    /// Live attach-slot writability — `false` while the slot runs the
    /// read-only `ObserveTerminal` link (issue #584/#1764 observe-leg
    /// evidence: an observing pane must not move the PTY size).
    pub writable: bool,
    /// Last surface pipeline error, when the `let _ =` path recorded
    /// one — distinguishes a dead surface from an unpainted one.
    pub surface_error: Option<String>,
    /// Hex of the first `terminal_data` payload (≤600 bytes) — the
    /// raw attach-stream head for diagnosing blank-grid evidence.
    pub first_data_hex: Option<String>,
    /// Mode-2026 ESU seen on the wire + inbound data frame count.
    pub saw_esu: bool,
    pub data_frames: u64,
    /// Concatenated inbound payload (≤256 KiB) — replayable attach
    /// stream for offline diagnosis.
    pub data_log: Vec<u8>,
    /// Latched composition-overlay marked text (issue #1034) — the
    /// `input.preedit` mirror `paint` draws; `None` outside IME
    /// composition.
    pub ime_text: Option<String>,
    /// Latched `ImeAnchor` caret rect in surface-local coordinates —
    /// the `CustomOptions::ime_caret` source.
    pub ime_anchor: Option<Rect>,
    /// Cumulative marked-text overlay draws handed to the painter.
    pub ime_draws_painted: u64,
    /// Content revision handed to `CustomOptions::revision` — bumps
    /// when the host-side paint inputs (including the IME mirror text)
    /// change, so a stable value across a preedit update means the
    /// frame's paint hash cannot see the change (issue #1638).
    pub paint_rev: u64,
    /// Resolved link regions are installed on this mount's surface —
    /// the `pane.link.resolve` → `set_link_regions` half of the
    /// hover/click chain (issue #751/#938 evidence).
    pub link_regions_active: bool,
    /// Host pointer-capture latch — set by `HostRequest::PointerCapture`,
    /// released when the gesture ends (issue #1181 diagnostics).
    pub capture: bool,
    /// A pointer gesture (select/mouse drag or commit settle) is in
    /// flight on the surface — distinguishes a live drag from a
    /// committed selection (issue #1181 diagnostics).
    pub drag_active: bool,
    /// Armed cursor-blink deadline on the frame clock — `Some` while
    /// the core keeps reporting `BlinkArm` (issue #1240 evidence).
    pub blink_deadline_ms: Option<f64>,
    /// Bytes held in the attach egress pending queue — nonzero on an
    /// observe-role mount means surface output (focus reports, engine
    /// replies, held input) is armed for the next writable promotion
    /// (issue #1016 diagnostics).
    pub egress_pending_bytes: usize,
}

/// Pane drag-swap state — canonical `WorkspaceCanvas` HTML5 drag
/// (issue #111): `id` is the dragged pane, `start` the press point,
/// `active` once the 4px threshold passes, `drop` the other pane
/// currently under the pointer (drop-target ring target).
pub struct PaneDragState {
    pub id: String,
    pub start: (f32, f32),
    pub active: bool,
    pub drop: Option<String>,
}

pub(crate) struct PaneMenu {
    pub machine: String,
    pub pane: String,
    pub place: cpui::Place,
    pub trigger: cpui::Response,
    /// Exit fade in flight (issue #1586): set when the menu's `closed`
    /// edge arrives; the menu keeps rendering at `ui.fade(.., false)`
    /// until the eased value settles at 0, then the slot clears.
    pub closing: bool,
}

/// The product terminal registry. Single-owner state like the rest of
/// the shell: `ProductApp` calls [`Self::frame`] once per `ui()` pass
/// and [`Self::paint`] from `App::paint`.
pub struct TerminalHost {
    mounts: HashMap<String, Mounted>,
    /// pane key → custom tag for this frame's elements.
    tags: HashMap<u32, String>,
    next_tag: u32,
    /// Pane keys rendered this frame — anything absent gets
    /// `unsubscribe_terminal` (demand-driven delivery, issue #572).
    seen: HashSet<String>,
    fonts: FontSet,
    #[cfg(test)]
    clipboard_calls: usize,
    /// `copyOnSelect` mirror shared with every mount's attach — the
    /// shell writes the stored setting once per frame; commits gate
    /// on it (issue #440 contract, default OFF).
    copy_on_select: Rc<Cell<bool>>,
    /// Terminal settings document (`herdr-t3:settings:terminal`,
    /// issue #1605) — `ensure` builds new mounts from it and
    /// [`Self::set_terminal_settings`] pushes changes onto live ones.
    terminal_settings: crate::settings::TerminalSettings,
    /// App-global selection clipboard (issue #1275) — Ghostty's named
    /// selection NSPasteboard equivalent. One slot shared by every
    /// mount's `session_options` OSC 52 `selection` routing and every
    /// attach's `SelectionPaste` resolution; `paste_from_selection`
    /// reads it cross-pane.
    selection_clipboard: Arc<Mutex<Option<String>>>,
    /// An overlay (pane/tab/panel menu, rename/message/copy dialog)
    /// owned the pointer at the *start* of this frame — set by the
    /// shell before [`Self::frame`]. Pointer presses and keys stay
    /// out of terminal surfaces while it is set; release edges still
    /// deliver so in-flight gestures end cleanly (issue #1181).
    pub overlay_open: bool,
    /// Host-side focused pane (click-to-focus); `None` = no terminal
    /// owns keys this frame.
    focused: Option<String>,
    /// The layout-focused pane key the shell last reported — keyboard
    /// focus follows it on change (issue #1225) while an explicit
    /// `activate` between reports stays authoritative.
    layout_focus: Option<String>,
    pub(crate) ctx_menu: Option<PaneMenu>,
    /// Client-tracked `pane.right_click_passthrough` per
    /// `(machine, pane)` (issue #1282). `pane.input.set` is one-way —
    /// socket-RPC `PaneInfo` does not expose the field (upstream
    /// herdrdev/herdr#6426) — so the pane context menu toggles from
    /// this map, seeded `false` = herdr's `right_click: "herdr"`
    /// default. Changes made out-of-band (herdr TUI, another client,
    /// `pane.split`'s `right_click` param, server restart) leave
    /// entries stale until the pane is toggled here again.
    pub(crate) right_click_passthrough: HashMap<(String, String), bool>,
    /// Pane drag-swap state (issue #111 parity, #1015) — press on a
    /// pane frame arms, 4px movement activates, the drop target is the
    /// other pane under the pointer, release commits `pane.swap`.
    pub pane_drag: Option<PaneDragState>,
    pub hovered_pane_frame: Option<String>,
    /// Set by the app each frame: an overlay (command palette) or a
    /// matched app chord owns the keyboard, so terminal surfaces get
    /// no `feed_input` this frame. Every keystroke lands in
    /// `input.shortcuts`, so chord detection — not stream emptiness —
    /// is the correct gate (issue #1006 input slice).
    pub suppress_input: bool,
    /// A modal owns IME independently of transient shortcut suppression.
    pub modal_owns_input: bool,
    /// Whether a text-editable widget (find bar, palette input, rename
    /// field) held cpui focus at the end of the last input pass —
    /// latched by the app from `Ui::focused_text` *before* render.
    /// `Ui::focused_text` reads the per-pass `editables` registry,
    /// which `Context::build` clears and widgets only refill during
    /// paint — by the time [`Self::frame`] runs mid-render the find
    /// bar's input has not re-registered yet, so the live call always
    /// answers false there. The input-pass latch carries the previous
    /// frame's (correct) classification instead; same one-frame
    /// staleness the `focus_target` chord guard already accepts.
    focused_text: bool,
    /// Device pixel ratio learned from `Frame::scale()` in paint —
    /// `Ui` does not expose it during layout.
    dpr: f64,
    /// Font metrics for `measure_host` advance/line-height probes —
    /// built lazily on first mount.
    metrics: Option<CpuiTextMetrics>,
    advance_probe: Option<(f64, f64, f64)>,
    /// HostRequests collected from the last pump round, for the
    /// diagnostics pass — IME/pointer-capture wiring lands with the
    /// input slice of #1006.
    pub pending_requests: Vec<(String, HostRequest)>,
    /// Appearance override read from `herdr-t3:appearance` each frame
    /// by the shell (`appearance::mode_from_storage`) — `System`
    /// until the first `frame` pass.
    appearance_mode: AppearanceMode,
    /// Last resolved Ghostty palette while `appearance_mode` is
    /// `Ghostty` — `None` otherwise (`isGhosttyActive()` parity).
    ghostty_palette: Option<GhosttyPalette>,
    /// Last `load_palette` attempt — the 2 s TTL refresh gate.
    ghostty_checked_at: Option<Instant>,
    /// `load_palette` runs on a worker thread (issue #1134 class):
    /// config/theme file IO must not stall the UI thread. `loading`
    /// suppresses duplicate spawns between TTL checks; the channel
    /// carries `Some(palette)`/`None` results back to `sync_appearance`.
    ghostty_palette_tx: mpsc::Sender<Option<GhosttyPalette>>,
    ghostty_palette_rx: mpsc::Receiver<Option<GhosttyPalette>>,
    ghostty_palette_loading: bool,
    /// Per-path decode cache for `background-image` — `Ready` holds
    /// the decoded pixels; `Failed` caches the reason (permanent
    /// failures forever, transient `io` failures until
    /// [`BG_IMAGE_RETRY_TTL`] elapses); `Loading` is in flight on a
    /// worker thread (issue #1134, #1216).
    bg_image_cache: HashMap<String, BgImageState>,
    /// Worker→UI channel carrying finished `background-image` decodes
    /// — `(path, result)`; drained at the top of the bg section each
    /// frame (issue #1134).
    bg_image_tx: mpsc::Sender<(String, Result<Arc<DecodedBackground>, &'static str>)>,
    bg_image_rx: mpsc::Receiver<(String, Result<Arc<DecodedBackground>, &'static str>)>,
    /// Last `(path, reason)` decode failure already reported — dedupes
    /// the per-transition diagnostic line (issue #1216).
    bg_image_reported: Option<(String, &'static str)>,
    /// Host-level `background-image` state surfaced through
    /// `diagnostics_json` — reason only, never the private path
    /// (issue #1216).
    bg_image_diag: BgImageDiag,
    /// The `(appearance_mode, ghostty_palette, resolved_dark)` inputs
    /// the mounts were last colour-synced with — `frame` re-applies
    /// [`surface_colors_for`] to every live surface on change.
    colors_state: Option<ColorsState>,
    /// Last `ui.theme().is_dark()` — the OS/system appearance hint
    /// `resolveDark()` falls back to.
    system_dark: bool,
    /// Stall-forensics probe (issue #715 port) — shared with the app
    /// so attach subscribe/unsubscribe transitions and inbound
    /// data/close resolve the pending-frame ledger.
    forensics: Option<Arc<Mutex<crate::forensics::Forensics>>>,
    /// `App::paint` dispatch count — live-evidence runs (#938) confirm
    /// the custom-tag paint path actually fires offscreen.
    paint_calls: u64,
    /// Last `now_ms` a terminal-diagnostics snapshot was pushed to
    /// forensics (issue #1047) — throttles the ~4 Hz push.
    diag_last_push_ms: f64,
    /// `lnk-res-` id → `(pane_key, col, row)` — in-flight
    /// `pane.link.resolve` correlation (issue #751).
    link_resolve_pending: HashMap<String, (String, i64, i64)>,
    /// Last frame's `input.preedit` non-empty state — IME lifecycle
    /// transitions feed `Forensics::note_ime` (#938 device check).
    ime_preedit_active: bool,
    /// Previous completed shell pass: a mounted non-terminal control
    /// owns the keyboard. Used by mounts painted before that control.
    keyboard_owned_by_control: bool,
    /// URLs from `lnk-act-` results awaiting `open_url` — the poll
    /// caller owns the platform open like GPUI's `link_open_urls`.
    link_open_urls: Vec<String>,
    started: Instant,
}

fn key(machine: &str, pane_id: &str) -> String {
    format!("{machine}\u{1f}{pane_id}")
}

/// The platform copy chord (issue #1181): Cmd+C on macOS, Ctrl+Shift+C
/// elsewhere — the terminal-emulator convention, since plain Ctrl+C
/// must stay the pane's interrupt. Returns the matching
/// [`cpui::Shortcut`] so the host can drop its key event after
/// copying the engine selection (`copy` event parity — the DOM path
/// reads `textOf(selection)`, never the DOM selection).
fn copy_shortcut(input: &cpui::Input) -> Option<cpui::Shortcut> {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    input.shortcuts.iter().copied().find(|s| {
        s.key == cpui::KeyCode::Char('c')
            && if apple {
                s.mods.cmd && !s.mods.ctrl && !s.mods.alt && !s.mods.shift
            } else {
                s.mods.ctrl && s.mods.shift && !s.mods.cmd && !s.mods.alt
            }
    })
}

/// Scrollback copy-mode entry chord (issue #1265) — resolved through
/// the canonical `shared/keybinds.json` registry
/// (`pane.scrollback_mode`, leg `ui-cpui`, #1287): ⌘⇧B on macOS,
/// Ctrl+Shift+B elsewhere. Returns the matching [`cpui::Shortcut`] so
/// the host can drop its key event — the chord itself must never
/// reach the mode machine.
fn scrollback_entry_shortcut(input: &cpui::Input) -> Option<cpui::Shortcut> {
    input.shortcuts.iter().copied().find(|s| {
        crate::shortcuts::action_matches("pane.scrollback_mode", "pane", s.key, &s.mods)
    })
}

impl TerminalHost {
    pub fn new(fonts: FontSet) -> Self {
        let (bg_image_tx, bg_image_rx) = mpsc::channel();
        let (ghostty_palette_tx, ghostty_palette_rx) = mpsc::channel();
        Self {
            mounts: HashMap::new(),
            tags: HashMap::new(),
            next_tag: 1,
            seen: HashSet::new(),
            fonts,
            #[cfg(test)]
            clipboard_calls: 0,
            copy_on_select: Rc::new(Cell::new(false)),
            terminal_settings: crate::settings::TERMINAL_DEFAULTS.clone(),
            selection_clipboard: Arc::new(Mutex::new(None)),
            overlay_open: false,
            focused: None,
            layout_focus: None,
            ctx_menu: None,
            right_click_passthrough: HashMap::new(),
            pane_drag: None,
            hovered_pane_frame: None,
            suppress_input: false,
            modal_owns_input: false,
            focused_text: false,
            dpr: 1.0,
            metrics: None,
            advance_probe: None,
            pending_requests: Vec::new(),
            appearance_mode: AppearanceMode::System,
            ghostty_palette: None,
            ghostty_checked_at: None,
            bg_image_cache: HashMap::new(),
            bg_image_tx,
            bg_image_rx,
            bg_image_reported: None,
            bg_image_diag: BgImageDiag::default(),
            ghostty_palette_tx,
            ghostty_palette_rx,
            ghostty_palette_loading: false,
            colors_state: None,
            system_dark: true,
            forensics: None,
            paint_calls: 0,
            diag_last_push_ms: 0.0,
            link_resolve_pending: HashMap::new(),
            ime_preedit_active: false,
            keyboard_owned_by_control: false,
            link_open_urls: Vec::new(),
            started: Instant::now(),
        }
    }

    /// Total `App::paint` dispatches across all tags — diagnostics.
    pub fn paint_calls(&self) -> u64 {
        self.paint_calls
    }

    /// Attach the shared stall-forensics probe (issue #715) — the app
    /// hands the same `Arc` it gives the bridge so attach-ledger,
    /// inbound and heartbeat marks land in one ledger.
    pub fn set_forensics(&mut self, forensics: Arc<Mutex<crate::forensics::Forensics>>) {
        self.forensics = Some(forensics);
    }

    /// `setAppearanceMode` — records the override and forces a fresh
    /// Ghostty resolution on the next `frame` pass so toggling sync
    /// on does not wait out the TTL (`AppView::set_appearance`
    /// parity).
    pub fn set_appearance_mode(&mut self, mode: AppearanceMode) {
        if self.appearance_mode != mode {
            self.appearance_mode = mode;
            self.ghostty_checked_at = None;
        }
    }

    /// `copyOnSelect` mirror — the shell reads the stored terminal
    /// settings once per frame; live mounts see the change through
    /// the shared cell (issue #440).
    pub fn set_copy_on_select(&mut self, on: bool) {
        self.copy_on_select.set(on);
    }

    /// Settings → Terminal apply (issue #1605): font family/size,
    /// line-height multiplier and the scrollback cap push onto every
    /// live mount; `copyOnSelect` rides the shared cell the attaches
    /// already poll. Change-gated so the per-frame settings read does
    /// not re-measure/reflow mounts whose effective settings did not
    /// move — font-size zoom chords (`set_font` from the key path)
    /// stay authoritative until the setting itself changes, matching
    /// the TS live-apply contract.
    pub fn set_terminal_settings(&mut self, settings: &crate::settings::TerminalSettings) {
        if self.terminal_settings == *settings {
            return;
        }
        self.terminal_settings = settings.clone();
        self.copy_on_select.set(settings.copy_on_select);
        let family = settings.font_family.trim();
        let family = if family.is_empty() {
            terminal_surface::default_font_family()
        } else {
            family
        };
        let scrollback = settings.scrollback_lines.min(u32::MAX as u64) as u32;
        for mount in self.mounts.values_mut() {
            let _ = mount.attach.surface.set_font(
                Some(family),
                Some(settings.font_size),
                Some(settings.line_height),
            );
            let _ = mount.attach.surface.set_scrollback(scrollback);
        }
    }

    /// Latch this frame's editable-focus classification — the app
    /// reads `Ui::focused_text` during input handling (before render
    /// clears the per-pass `editables` registry) and hands the value
    /// here so [`Self::frame`] can gate pty input and DECSET 1004
    /// reports on it (issue #1016).
    pub fn set_focused_text(&mut self, focused: bool) {
        self.focused_text = focused;
    }

    /// The effective dark/light scheme the mounts currently resolve
    /// to — `resolveDark()` parity; used by `paint` for chrome tokens.
    fn resolved_dark(&self) -> bool {
        resolved_dark(
            self.appearance_mode,
            self.ghostty_palette.as_ref(),
            self.system_dark,
        )
    }

    /// Apply the persisted mode to the native window before building its chrome.
    pub(crate) fn apply_window_appearance(&mut self, ui: &mut Ui<'_>, mode: AppearanceMode) {
        self.set_appearance_mode(mode);
        self.refresh_ghostty_palette(ui.system_dark());
        let appearance = match mode {
            AppearanceMode::Dark => cpui::Appearance::Dark,
            AppearanceMode::Light => cpui::Appearance::Light,
            AppearanceMode::System => cpui::Appearance::System,
            AppearanceMode::Ghostty => match self.ghostty_palette.as_ref().map(|palette| palette.mode) {
                Some(GhosttyMode::Dark) => cpui::Appearance::Dark,
                Some(GhosttyMode::Light) => cpui::Appearance::Light,
                None => cpui::Appearance::System,
            },
        };
        ui.set_appearance(appearance);
    }

    /// Appearance + Ghostty sync pass — runs once per `frame` before
    /// input routing. Ports `AppView::effective_palette`'s TTL
    /// refresh, `sync_terminal_colors` and `sync_terminal_background`:
    ///
    /// 1. `AppearanceMode::Ghostty` re-reads the Ghostty config at
    ///    most every [`GHOSTTY_PALETTE_TTL`]; other modes keep the
    ///    palette `None` (`isGhosttyActive()` parity).
    /// 2. Colors re-apply through [`surface_colors_for`] whenever
    ///    `(mode, palette, resolved_dark)` changes.
    /// 3. `background-opacity`/`background-image` push to every mount
    ///    whose [`GhosttyBgApplied`] record differs — decode failures
    ///    cache per path and fall back to the plain background.
    fn refresh_ghostty_palette(&mut self, system_dark: bool) {
        if self.system_dark != system_dark {
            self.ghostty_checked_at = None;
            self.system_dark = system_dark;
        }

        // 1. palette refresh — `effective_palette` parity. The OS
        //    hint selects `theme = dark:…,light:…` variants; outside
        //    ghostty mode the palette stays cleared. `load_palette`
        //    does synchronous config/theme file IO (theme dirs are
        //    re-scanned every call), so it runs on a worker thread —
        //    the same stall class as the background-image decode
        //    (issue #1134): a slow or dataless path must not freeze
        //    the UI thread. While a load is in flight the previous
        //    palette stays applied.
        while let Ok(palette) = self.ghostty_palette_rx.try_recv() {
            self.ghostty_palette_loading = false;
            if self.appearance_mode == AppearanceMode::Ghostty {
                self.ghostty_palette = palette;
            }
        }
        if self.appearance_mode == AppearanceMode::Ghostty {
            let stale = self
                .ghostty_checked_at
                .is_none_or(|t| t.elapsed() >= GHOSTTY_PALETTE_TTL);
            if stale && !self.ghostty_palette_loading {
                self.ghostty_checked_at = Some(Instant::now());
                self.ghostty_palette_loading = true;
                let tx = self.ghostty_palette_tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(ghostty_config::load_palette(system_dark));
                });
            }
        } else {
            self.ghostty_palette = None;
        }
    }

    fn sync_appearance(&mut self, system_dark: bool) {
        self.refresh_ghostty_palette(system_dark);

        // 2. colors — the `(mode, palette, resolved_dark)` compare
        //    covers every input `surface_colors_for` reads.
        let dark = self.resolved_dark();
        let next = ColorsState {
            mode: self.appearance_mode,
            palette: self.ghostty_palette.clone(),
            dark,
        };
        if self.colors_state.as_ref() != Some(&next) {
            self.colors_state = Some(next);
            let colors = surface_colors_for(
                self.appearance_mode,
                self.ghostty_palette.as_ref(),
                system_dark,
            );
            for m in self.mounts.values_mut() {
                let _ = m.attach.surface.set_colors(colors.clone());
                m.paint_rev += 1;
            }
        }

        // 3. window background — `sync_terminal_background` parity.
        //    `getTerminalBackground` only populates while sync is
        //    active; outside ghostty mode the desired state is the
        //    upstream `{ opacity: 1, image: null }`.
        let g = if self.appearance_mode == AppearanceMode::Ghostty {
            self.ghostty_palette.as_ref()
        } else {
            None
        };
        let bg = ghostty_config::terminal_background(g);
        // Drain finished `background-image` decodes before resolving —
        // a result that landed since the last frame applies now.
        while let Ok((path, result)) = self.bg_image_rx.try_recv() {
            match result {
                Ok(decoded) => {
                    // A later failure for the same path is a new
                    // transition — allow it to be reported again.
                    if self
                        .bg_image_reported
                        .as_ref()
                        .is_some_and(|(p, _)| *p == path)
                    {
                        self.bg_image_reported = None;
                    }
                    self.bg_image_cache
                        .insert(path, BgImageState::Ready(decoded));
                }
                Err(reason) => {
                    // Report each failure transition once — the reason
                    // only, never the private path (issue #1216).
                    if self.bg_image_reported.as_ref() != Some(&(path.clone(), reason)) {
                        self.bg_image_reported = Some((path.clone(), reason));
                        eprintln!("[hoxay] background-image decode failed: {reason}");
                    }
                    let retry_at = (reason == "io")
                        .then(|| Instant::now() + BG_IMAGE_RETRY_TTL);
                    self.bg_image_cache.insert(
                        path,
                        BgImageState::Failed { reason, retry_at },
                    );
                }
            }
        }
        // Resolve the configured image once per frame — decode runs on
        // a worker thread (issue #1134): `decode_background_file` does
        // a blocking open+decode that must not freeze the UI thread —
        // a TCC-gated path (e.g. `~/Documents`) or a slow filesystem
        // otherwise hangs the first frame before the window realizes.
        // While `Loading`/`Failed`, the mount falls back to the plain
        // background; the ticker's next pass applies the decoded
        // pixels or retries a transient failure (issue #1216).
        let image = bg.image.as_ref().and_then(|img| {
            if bg_image_needs_decode(self.bg_image_cache.get(&img.path)) {
                let path = img.path.clone();
                let tx = self.bg_image_tx.clone();
                std::thread::spawn(move || {
                    let result = decode_background_file(
                        Path::new(&path),
                        ghostty_config::MAX_IMAGE_BYTES,
                    )
                    .map(|(w, h, rgba)| {
                        Arc::new(DecodedBackground {
                            width: w,
                            height: h,
                            rgba: Arc::new(rgba),
                        })
                    });
                    let _ = tx.send((path, result));
                });
                self.bg_image_cache.insert(img.path.clone(), BgImageState::Loading);
            }
            let decoded = match self.bg_image_cache.get(&img.path) {
                Some(BgImageState::Ready(d)) => d.clone(),
                _ => return None,
            };
            // The TS `setBackgroundImage` call-site defaults
            // (`center`/`contain`/no-repeat/opacity 1).
            Some((
                BgImageApplied {
                    path: img.path.clone(),
                    width: decoded.width,
                    height: decoded.height,
                    opacity: img.opacity.unwrap_or(1.0),
                    position: img
                        .position
                        .clone()
                        .unwrap_or_else(|| "center".to_string()),
                    fit: img.fit.clone().unwrap_or_else(|| "contain".to_string()),
                    repeat: img.repeat.unwrap_or(false),
                },
                decoded.rgba.clone(),
            ))
        });
        // Diagnostics snapshot — reason only, never the private path
        // (issue #1216). Refreshed every frame so `diagnostics_json`
        // always carries the live decode state.
        self.bg_image_diag = match bg.image.as_ref() {
            None => BgImageDiag::default(),
            Some(img) => {
                let (state, reason) = match self.bg_image_cache.get(&img.path) {
                    Some(BgImageState::Ready(_)) => ("ready", None),
                    Some(BgImageState::Failed { reason, .. }) => ("failed", Some(*reason)),
                    _ => ("loading", None),
                };
                BgImageDiag {
                    configured: true,
                    state,
                    reason,
                }
            }
        };
        for m in self.mounts.values_mut() {
            let desired = GhosttyBgApplied {
                opacity: bg.opacity,
                image: image.as_ref().map(|(applied, _)| applied.clone()),
            };
            if m.bg_applied.as_ref() == Some(&desired) {
                continue;
            }
            // Pixels land before the spec so the next painted frame
            // can serve `ImageRef::Background`.
            let mut ok = m.attach.surface.set_background_opacity(bg.opacity).is_ok();
            if ok {
                match &image {
                    Some((applied, rgba)) => {
                        ok = m
                            .attach
                            .surface
                            .set_background_pixels(
                                applied.width,
                                applied.height,
                                (**rgba).clone(),
                            )
                            .is_ok()
                            && m
                                .attach
                                .surface
                                .set_background_image(Some(applied.spec()))
                                .is_ok();
                    }
                    None => {
                        ok = m.attach.surface.clear_background_pixels().is_ok()
                            && m.attach.surface.set_background_image(None).is_ok();
                    }
                }
            }
            if ok {
                m.bg_applied = Some(desired);
                m.paint_rev += 1;
            }
        }
    }

    /// Pane key for `(machine, pane_id)` — shared with the shell's
    /// mount/focus bookkeeping.
    pub fn pane_key(machine: &str, pane_id: &str) -> String {
        key(machine, pane_id)
    }

    /// The host-side focused pane key — the `.ghostty-input` focus
    /// analogue for app-level chord guards (L1c `FocusTarget`).
    pub fn focused(&self) -> Option<&str> {
        self.focused.as_deref()
    }

    pub fn is_dead(&self, pane_key: &str) -> bool {
        self.mounts
            .get(pane_key)
            .map(|m| m.attach.dead.is_some())
            .unwrap_or(false)
    }

    pub fn dead_reason(&self, pane_key: &str) -> Option<String> {
        self.mounts.get(pane_key).and_then(|m| m.attach.dead.clone())
    }

    // ---- awaiting-input badge (issue #1248) ------------------------------

    /// The mount's live input-wait prompt for the badge — the screen's
    /// own words, refreshed by the surface on every `write`/`measure`.
    pub fn awaiting_prompt(&self, pane_key: &str) -> Option<String> {
        self.mounts
            .get(pane_key)
            .and_then(|m| m.attach.surface.awaiting_prompt().map(str::to_string))
    }

    /// "Send Enter" on the badge — `\r` down the attach
    /// `terminal_input` channel, the same wire route keystrokes take
    /// (Electron `sendEnter`, issue #651).
    pub fn send_enter(&mut self, pane_key: &str) {
        if let Some(m) = self.mounts.get_mut(pane_key) {
            m.attach.send_input_bytes(b"\r");
        }
    }

    /// Scrollbar metrics for the pane scrollbar overlay (issue #1398)
    /// — `None` while the pane has no live mount.
    pub fn scrollbar_metrics(
        &self,
        pane_key: &str,
    ) -> Option<state_projections::scrollbar::ScrollbarMetrics> {
        self.mounts
            .get(pane_key)
            .map(|m| m.attach.scrollbar_metrics())
    }

    /// Absolute `pane.scroll` send for the scrollbar press/drag paths
    /// (issue #1398) — same RPC frame as observe-mode wheel targets.
    pub fn scrollbar_scroll_to(&self, pane_key: &str, offset_from_bottom: i64) {
        if let Some(m) = self.mounts.get(pane_key) {
            m.attach.channel().scroll_to(offset_from_bottom);
        }
    }

    // ---- find bar (issue #1243) --------------------------------------

    /// Whether the mount's find bar is open — the shell renders the
    /// overlay while this holds (Electron `searchOpen` parity).
    pub fn find_open(&self, pane_key: &str) -> bool {
        self.mounts.get(pane_key).is_some_and(|m| m.find.is_some())
    }

    /// The editable needle cell for the bar's `ui.text_input`.
    pub fn find_needle(&self, pane_key: &str) -> Option<Rc<RefCell<String>>> {
        self.mounts
            .get(pane_key)
            .and_then(|m| m.find.as_ref())
            .map(|f| Rc::clone(&f.needle))
    }

    /// Match count from the last engine `search` — the bar's counter.
    pub fn find_matches(&self, pane_key: &str) -> usize {
        self.mounts
            .get(pane_key)
            .and_then(|m| m.find.as_ref())
            .map(|f| f.matches)
            .unwrap_or(0)
    }

    /// `⌘F` — open the find bar on the mount. The saved needle is
    /// restored like the Electron `searchNeedle` state; unlike the
    /// Electron quirk (reopen shows the stale needle with cleared
    /// highlights until the next edit), the engine search re-runs on
    /// open so the counter and highlights are live immediately.
    pub fn open_find(&mut self, pane_key: &str) {
        let Some(m) = self.mounts.get_mut(pane_key) else {
            return;
        };
        if m.find.is_some() {
            return;
        }
        let needle = m.find_saved.clone();
        let mut matches = 0;
        match m.attach.surface.search(&needle) {
            Ok(count) => matches = count,
            Err(e) => m.last_surface_error = Some(e),
        }
        m.find = Some(FindBar {
            needle: Rc::new(RefCell::new(needle.clone())),
            applied: needle,
            matches,
        });
        m.paint_rev += 1;
    }

    /// `search_selection` chord (issue #1414): open the find bar seeded
    /// with `text` — Ghostty's `start_search{needle}` apprt action. An
    /// already-open bar keeps its position and just swaps the needle;
    /// the next frame's diff re-runs the engine search either way.
    pub fn open_find_seeded(&mut self, pane_key: &str, text: &str) {
        if self.find_open(pane_key) {
            if let Some(cell) = self.find_needle(pane_key) {
                *cell.borrow_mut() = text.to_string();
            }
            return;
        }
        let Some(m) = self.mounts.get_mut(pane_key) else {
            return;
        };
        let mut matches = 0;
        match m.attach.surface.search(text) {
            Ok(count) => matches = count,
            Err(e) => m.last_surface_error = Some(e),
        }
        m.find = Some(FindBar {
            needle: Rc::new(RefCell::new(text.to_string())),
            applied: text.to_string(),
            matches,
        });
        m.paint_rev += 1;
    }

    /// ×/Escape — run the Electron `closeSearch` sequence: clear the
    /// engine highlights, then drop the bar state.
    pub fn close_find(&mut self, pane_key: &str) {
        let Some(m) = self.mounts.get_mut(pane_key) else {
            return;
        };
        let Some(f) = m.find.take() else {
            return;
        };
        m.find_saved = f.needle.borrow().clone();
        if let Err(e) = m.attach.surface.clear_search() {
            m.last_surface_error = Some(e);
        }
        m.paint_rev += 1;
    }

    /// Enter (`"newer"`) / Shift+Enter (`"older"`) / the bar's ↑/↓
    /// buttons — `surface.searchStep` parity.
    pub fn find_step(&mut self, pane_key: &str, toward: &str) {
        let Some(m) = self.mounts.get_mut(pane_key) else {
            return;
        };
        if m.find.is_none() {
            return;
        }
        if let Err(e) = m.attach.surface.search_step(toward) {
            m.last_surface_error = Some(e);
        }
        m.paint_rev += 1;
    }

    /// The custom-element tag for a pane mount, assigning one on first
    /// use. Called while rendering the pane interior.
    pub fn tag_for(&mut self, pane_key: &str) -> u32 {
        if let Some(m) = self.mounts.get(pane_key) {
            return m.tag;
        }
        let tag = self.next_tag;
        self.next_tag += 1;
        tag
    }

    /// Register this frame's element for `pane_key` and return the tag
    /// `ui.custom` should carry. Also records the element's paint rect
    /// for measure/input once layout resolves — call
    /// [`Self::note_rect`] with the `Response::rect()`.
    pub fn mount_element(&mut self, ui: &mut Ui<'_>, pane_key: &str) -> Response {
        let tag = self.tag_for(pane_key);
        self.seen.insert(pane_key.to_string());
        // IME target (L1c): only the focused mount claims `ctx.ime` —
        // last `.ime()` element of the frame wins, and `self.focused`
        // is the previous frame's value (one frame of lag on focus
        // change, same as the paint-rect cache). The cell-grid caret
        // anchor (#1034) latches from `HostRequest::ImeAnchor` during
        // composition — also one frame behind, the same host-data lag
        // convention. The custom element has no padding or border, so
        // the surface-local anchor rect *is* the content-box-relative
        // `ImeTarget.caret` space.
        let owns_ime = self.focused.as_deref() == Some(pane_key)
            && !self.keyboard_owned_by_control
            && !self.modal_owns_input
            && !self.focused_text
            && !self.overlay_open;
        let ime_caret = if owns_ime {
            self.mounts.get(pane_key).and_then(|m| m.ime_anchor)
        } else {
            None
        };
        let mut options = if owns_ime {
            cpui::CustomOptions::new().opaque().ime()
        } else {
            cpui::CustomOptions::new().opaque()
        };
        if let Some(caret) = ime_caret {
            options = options.ime_caret(caret);
        }
        // Stable content revision: damage tracking skips the mount on
        // frames where the surface did not change, so ambient frames
        // only repaint what actually moved (issue #1180).
        let paint_rev = self.mounts.get(pane_key).map(|m| m.paint_rev).unwrap_or(0);
        options = options.revision(paint_rev);
        // Row-band damage (issue #1236): bands cover the pending rows —
        // scene dirty rows no earlier declaration painted. `mount_element`
        // runs before this pass's `frame()` tick, so the newest render's
        // rows are not knowable here; they stay pending and repaint on
        // the next pass. An empty pending set reuses the last bands so
        // the paint-entry hash stays stable and unchanged mounts keep
        // skipping repaint (#1180); a virgin mount declares whole-element
        // damage, the always-safe default.
        let damage_rects = match self.mounts.get_mut(pane_key) {
            Some(m) => {
                // IME marked-text overlay (issue #1638): `paint` draws
                // the preedit mirror outside the scene's dirty-row
                // tracking, so row bands cannot cover it — while a
                // composition overlay is latched, declare
                // whole-element damage or the mirror clips out of the
                // bands (or never repaints on a preedit-only frame).
                // `damage_predict` keeps its last non-empty set for the
                // post-composition band declarations.
                if m.ime_view.is_some() {
                    m.damage_rects.clear();
                    m.damage_pending.clear();
                    m.damage_declared = BTreeSet::new();
                    m.damage_declared_all = true;
                    m.damage_armed = true;
                    Vec::new()
                } else {
                    // Bands cover pending rows (known stale) plus the last
                    // render's dirty rows (predictor for the render this
                    // pass's paint will actually draw). Both empty reuses
                    // the last bands so the paint-entry hash stays stable.
                    let rows: BTreeSet<u16> = m
                        .damage_pending
                        .iter()
                        .chain(m.damage_predict.iter())
                        .copied()
                        .collect();
                    let (rects, declared, declared_all) = if rows.is_empty() {
                        if m.damage_rects.is_empty() {
                            (Vec::new(), BTreeSet::new(), true)
                        } else {
                            (m.damage_rects.clone(), BTreeSet::new(), false)
                        }
                    } else {
                        match m.attach.surface.metrics() {
                            Some(metrics) => {
                                let sorted: Vec<u16> = rows.iter().copied().collect();
                                let rects =
                                    crate::terminal::surface::damage_rects_for(&sorted, metrics);
                                (rects, rows, false)
                            }
                            None => (Vec::new(), BTreeSet::new(), true),
                        }
                    };
                    m.damage_rects = rects.clone();
                    m.damage_declared = declared;
                    m.damage_declared_all = declared_all;
                    m.damage_armed = true;
                    rects
                }
            }
            None => Vec::new(),
        };
        options = options.damage_rects(damage_rects);
        let response = ui.custom(tag, cpui::Sizing::FILL, cpui::Sizing::FILL, options);
        self.tags.insert(tag, pane_key.to_string());
        if let Some(m) = self.mounts.get_mut(pane_key) {
            m.tag = tag;
            m.response = Some(response);
        }
        response
    }

    /// Lazily build the standalone font system and derive the
    /// `measure_host` advance / line-height probes from the same
    /// `FontSet` the app registered (the `CpuiTextMetrics` contract).
    /// Probes are per font size — a runtime font-size chord changes
    /// the metrics (issue #1251).
    fn font_probes(&mut self, font_size: f64) -> (f64, f64) {
        if !self
            .advance_probe
            .is_some_and(|(size, _, _)| size == font_size)
        {
            if self.metrics.is_none() {
                self.metrics = CpuiTextMetrics::new(&self.fonts, FontKind::Mono).ok();
            }
            let spec = format!("{font_size}px mono");
            let fallback_advance = font_size * 0.6;
            let fallback_height = font_size * 15.0 / 13.0;
            let advance = self
                .metrics
                .as_ref()
                .map(|m| {
                    let w = m.measure("0123456789abcdef", &spec);
                    if w > 0.0 {
                        w / 16.0
                    } else {
                        fallback_advance
                    }
                })
                .unwrap_or(fallback_advance);
            let probe = self
                .metrics
                .as_ref()
                .map(|m| {
                    // The canonical probe is a DOM line box, which
                    // Chromium reports in whole pixels; flooring the
                    // font's line height reproduces it (Menlo 13px
                    // hhea 15.13 -> 15, #1015).
                    let lh = m.line_height(font_size);
                    if lh > 0.0 {
                        lh.floor().max(1.0)
                    } else {
                        fallback_height
                    }
                })
                .unwrap_or(fallback_height);
            self.advance_probe = Some((font_size, advance, probe));
        }
        let (_, advance, probe) = self.advance_probe.unwrap();
        (advance, probe)
    }

    /// Create the attach for a pane that entered the visible set.
    /// Mirrors `AppView::mount_terminal`: hub send path, operator /
    /// writable probes, scroll seed, clipboard + operator-intent
    /// closures.
    pub fn ensure(&mut self, bridge: &BridgeHost, machine: &str, pane_id: &str) {
        let pane_key = key(machine, pane_id);
        if self.mounts.contains_key(&pane_key) || pane_id.is_empty() {
            return;
        }
        let hub = bridge.hub();
        let m = machine.to_string();
        let p = pane_id.to_string();

        // Frames carry their `machine` field; the hub routes them to
        // the owning session — `handleFrame` parity with the GPUI
        // `PaneLink::send` path.
        let send_hub = Arc::clone(&hub);
        let send_machine = m.clone();
        let send = Arc::new(move |frame: Value| {
            if let Ok(decoded) = decode_client_frame(&frame) {
                // Teardown for a machine with no live session must not
                // demand-connect it: `route()` treats every frame as
                // connect intent, so an `unsubscribe_terminal` emitted
                // while the mount drops would resurrect the session the
                // user just disconnected (issue #1404). The server-side
                // subscription died with the session anyway.
                if matches!(
                    decoded,
                    protocol_codec::ClientFrame::UnsubscribeTerminal { .. }
                ) && !send_hub.has_session(&send_machine)
                {
                    return;
                }
                send_hub.handle_frame(&decoded);
            }
        });
        let probes = AttachProbes {
            writable: {
                let hub = Arc::clone(&hub);
                let m = m.clone();
                let p = p.clone();
                Arc::new(move || hub.pane_writable(&m, &p))
            },
            operator: {
                let hub = Arc::clone(&hub);
                let m = m.clone();
                let p = p.clone();
                Arc::new(move || hub.pane_is_operator(&m, &p))
            },
        };
        let channel = AttachChannel::new(m.clone(), p.clone(), send, probes);

        // Settings → Terminal (issue #1605): scrollback cap, font
        // family/size and line-height come from the persisted
        // `herdr-t3:settings:terminal` document; an empty family
        // resolves the app monospace stack like the TS `fontFamily: ""`.
        let (options, parts) = session_options(
            self.terminal_settings.scrollback_lines.min(u32::MAX as u64) as u32,
            Arc::clone(&self.selection_clipboard),
        );
        let family = self.terminal_settings.font_family.trim();
        let config = SurfaceConfig {
            font_family: if family.is_empty() {
                terminal_surface::default_font_family().into()
            } else {
                family.to_string()
            },
            font_size: self.terminal_settings.font_size,
            line_height: self.terminal_settings.line_height,
            // Same resolved inputs `sync_appearance` pushes on the
            // first `frame` — mounts created mid-frame paint correct
            // colors immediately instead of one frame late.
            colors: surface_colors_for(
                self.appearance_mode,
                self.ghostty_palette.as_ref(),
                self.system_dark,
            ),
            // Every mounted surface is attach-bound: wheel/mouse must
            // reach the host (`HostAction::Wheel` → `terminal_scroll` /
            // `pane.scroll`; `HostAction::MouseReport` → `terminal_mouse`)
            // instead of the engine's local fallbacks — the
            // `pane_terminal.rs` contract (issues #638/#706 parity).
            // With the flags unset the core silently fell through to
            // `scroll_by`/engine-encoded reports, so the server's
            // authoritative scroll offset never moved and
            // mouse-reporting programs saw no structured reports.
            has_on_wheel: true,
            has_on_mouse: true,
            ..SurfaceConfig::default()
        };
        let surface = match TerminalSurface::new(options, config, &self.fonts, FontKind::Mono) {
            Ok(s) => s,
            Err(_) => return,
        };
        let known_scroll = bridge.pane_scroll(machine, pane_id);
        let (offset, max) = known_scroll.unwrap_or((0, 0));
        let scroll = ScrollInfo { offset, max };
        let intent_hub = Arc::clone(&hub);
        let intent_machine = m.clone();
        let intent_pane = p.clone();
        let operator_intent = Some(Arc::new(move || {
            intent_hub.operator_intent(&intent_machine, &intent_pane);
        }) as Arc<dyn Fn() + Send + Sync>);

        let mut attach = TerminalAttach::new(
            surface,
            channel,
            scroll,
            parts.replies,
            operator_intent,
            Some(Arc::clone(&self.selection_clipboard)),
        );
        // `pane_scroll` answered → the deferred host-scroll seed may arm
        // the surface once the grid is measured; `None` means the
        // snapshot had not landed and a guessed (0,0) must not arm it
        // (issue #1636).
        attach.set_scroll_seed_known(known_scroll.is_some());
        attach.set_copy_on_select(Rc::clone(&self.copy_on_select));
        let tag = self.next_tag;
        self.next_tag += 1;
        self.mounts.insert(
            pane_key.clone(),
            Mounted {
                attach,
                machine: m,
                pane_id: p,
                tag,
                rect: None,
                measured: None,
                pointer_inside: false,
                response: None,
                capture: false,
                last_surface_error: None,
                first_data_hex: None,
                saw_esu: false,
                link_stage: "none".to_string(),
                data_frames: 0,
                data_log: Vec::new(),
                bells: parts.bells,
                bell_seen: 0,
                bell_until: 0.0,
                bell_on: false,
                blink_deadline_ms: None,
                clip_writes: parts.clip_writes,
                ime_view: None,
                ime_anchor: None,
                ime_draws: 0,
                link_probe: None,
                link_regions_active: false,
                bg_applied: None,
                paint_rev: 0,
                damage_rects: Vec::new(),
                damage_pending: BTreeSet::new(),
                damage_predict: BTreeSet::new(),
                damage_declared: BTreeSet::new(),
                damage_declared_all: false,
                damage_armed: false,
                damage_seq: 0,
                find: None,
                find_saved: String::new(),
                focus_reported: false,
            },
        );
        self.tags.insert(tag, pane_key);
    }

    /// Single-owner handoff (herdr `enter_copy_mode`, issue #1265):
    /// leave scrollback copy mode on every mount except `focused`,
    /// restoring each entry offset. Invoked when the registry entry
    /// chord fires on the focused mount — one copy mode app-wide.
    fn exit_scrollback_except(&mut self, focused: &str) {
        for (tag, m) in self.mounts.iter_mut() {
            if tag != focused {
                let _ = m.attach.surface.exit_scrollback_mode();
            }
        }
    }

    /// Opaque mount bounds in window logical px, inset past the pane
    /// chrome so rounded corners/translucent edges stay outside —
    /// `surface-grain` uses them to skip tiles that can never be seen
    /// (issue #1180).
    pub fn grain_occluders(&self) -> Vec<Rect> {
        const EDGE: f32 = 16.0;
        self.mounts
            .values()
            .filter_map(|m| m.rect)
            .map(|r| r.inset(EDGE, EDGE))
            .filter(|r| r.w > 0.0 && r.h > 0.0)
            .collect()
    }

    /// Per-frame host pass — call once per `ui()` after the shell has
    /// rendered (mounts exist, rects are fresh):
    /// 1. drain bridge terminal inbound → feed the matching attach,
    /// 2. unsubscribe mounts that left the visible set,
    /// 3. subscribe newly visible mounts,
    /// 4. feed pointer/keys to the relevant surfaces,
    /// 5. `sync` + `tick_frame` + `pump` every mount,
    /// 6. flush the clipboard queue through `ui.copy_text`,
    /// 7. correlate `lnk-*` rpc_results (pane links, issue #751).
    ///    `link_results` arrives pre-drained from `SurfaceDataHost::poll`
    ///    — the surface pump owns the `rpc_result` channel and routes
    ///    link-prefixed frames here.
    pub fn frame(
        &mut self,
        ui: &mut Ui<'_>,
        bridge: &mut BridgeHost,
        link_results: Vec<RpcResultFrame>,
        focus: Option<(String, String)>,
    ) {
        let now_ms = self.started.elapsed().as_secs_f64() * 1000.0;

        // Keyboard focus follows the layout-focused pane (issue #1225):
        // workspace/tab switches, pane open/close and remote focus
        // changes all surface here as a hint change, which adopts the
        // new target. Between reports an explicit `activate` (click,
        // context-menu Focus) stays authoritative, so the click→
        // `pane.focus` snapshot round-trip never drops the user's
        // first keystroke — DOM parity.
        let focus_key = focus.map(|(m, p)| key(&m, &p));
        if focus_key != self.layout_focus {
            self.layout_focus = focus_key.clone();
            self.focused = focus_key;
        }

        // Appearance/Ghostty sync — `effective_palette` +
        // `sync_terminal_colors`/`sync_terminal_background` parity:
        // re-resolves the palette on its TTL, re-applies colors on
        // change, and pushes window background to every mount.
        self.sync_appearance(ui.system_dark());

        // 1. inbound server frames — forensics resolves the attach
        // ledger on data/close (the GPUI `AppView` inbound pass).
        let mut inbound_any = false;
        for inbound in bridge.drain_terminal_inbound() {
            inbound_any = true;
            let (machine, pane_id) = match &inbound {
                TerminalInbound::Data { machine, pane_id, .. }
                | TerminalInbound::MouseCapture { machine, pane_id, .. }
                | TerminalInbound::KeyboardProtocol { machine, pane_id, .. }
                | TerminalInbound::Clipboard { machine, pane_id, .. }
                | TerminalInbound::Bell { machine, pane_id, .. }
                | TerminalInbound::ScrollChanged { machine, pane_id, .. }
                | TerminalInbound::Closed { machine, pane_id, .. }
                | TerminalInbound::LinkStage { machine, pane_id, .. } => (machine, pane_id),
            };
            if let Some(f) = &self.forensics {
                let mut f = f.lock().unwrap();
                match &inbound {
                    TerminalInbound::Data { .. } => f.note_terminal_data(machine, pane_id),
                    TerminalInbound::Closed { .. } => f.note_terminal_closed(machine, pane_id),
                    _ => {}
                }
            }
            let pane_key = key(machine, pane_id);
            let Some(m) = self.mounts.get_mut(&pane_key) else {
                continue;
            };
            match inbound {
                TerminalInbound::Data { bytes, .. } => {
                    m.data_frames += 1;
                    const LOG_CAP: usize = 1 << 18;
                    if m.data_log.len() < LOG_CAP {
                        let take = (LOG_CAP - m.data_log.len()).min(bytes.len());
                        m.data_log.extend_from_slice(&bytes[..take]);
                    }
                    if !m.saw_esu
                        && bytes
                            .windows(8)
                            .any(|w| w == b"\x1b[?2026l")
                    {
                        m.saw_esu = true;
                    }
                    if m.first_data_hex.is_none() {
                        let n = bytes.len().min(600);
                        m.first_data_hex = Some(
                            bytes[..n]
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>(),
                        );
                    }
                    if let Err(e) = m.attach.feed_data(&bytes) {
                        m.last_surface_error = Some(e);
                    }
                }
                TerminalInbound::MouseCapture { enabled, .. } => {
                    let _ = m.attach.feed_mouse_capture(enabled);
                }
                TerminalInbound::Clipboard { ref data, .. } => {
                    // herdr `ServerMessage::Clipboard` (issue #1101):
                    // the wire carries only base64 bytes — no location
                    // or mime — so it maps to `standard` text, the same
                    // slot the engine's OSC 52 `standard` writes feed
                    // (`clip_writes` → frame arbitration → `ui.copy_text`).
                    // Never retarget a late write to
                    // the newly focused pane.
                    if self.focused.as_ref() != Some(&pane_key)
                        || m.machine != *machine
                        || m.pane_id != *pane_id
                        || m.attach.dead.is_some()
                    {
                        continue;
                    }
                    m.clip_writes
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(data).into_owned());
                }
                TerminalInbound::Bell { count, .. } => {
                    // herdr `ServerMessage::TerminalBell` (issue #1101):
                    // `count` BELs from one PTY read — the same counter
                    // the engine's `on_bell` bumps, so the 900 ms dot
                    // re-arms identically.
                    m.bells.fetch_add(count, Ordering::Relaxed);
                }
                TerminalInbound::KeyboardProtocol {
                    flags,
                    modify_other_keys_level,
                    ..
                } => {
                    if let Err(e) =
                        m.attach
                            .feed_keyboard_protocol(flags, modify_other_keys_level)
                    {
                        m.last_surface_error = Some(e);
                    }
                }
                TerminalInbound::ScrollChanged {
                    offset,
                    max,
                    viewport_rows,
                    ..
                } => {
                    m.attach.set_scroll(ScrollInfo { offset, max });
                    let rows = if viewport_rows > 0 {
                        viewport_rows as i64
                    } else {
                        m.attach
                            .surface
                            .metrics()
                            .map(|s| i64::from(s.rows))
                            .unwrap_or(0)
                    };
                    if rows > 0 {
                        let _ = m.attach.feed_host_scroll(HostScrollInfo {
                            offset_from_bottom: offset,
                            max_offset_from_bottom: max,
                            viewport_rows: rows,
                        });
                    }
                }
                TerminalInbound::Closed { reason, .. } => {
                    m.attach.feed_closed(Some(reason));
                }
                TerminalInbound::LinkStage { stage, .. } => {
                    // Forensics-only lifecycle marker (issue #1047):
                    // the mount diag reports the last stage so a stall
                    // is locatable (`connecting` vs `welcomed` vs
                    // post-`mode_sent` silence).
                    m.link_stage = stage.clone();
                }
            }
        }
        if inbound_any {
            if let Some(f) = &self.forensics {
                f.lock().unwrap().note_frame_due();
            }
        }

        // 2/3. demand-driven subscribe lifecycle — forensics notes the
        // subscribe/unsubscribe transitions (the GPUI `PaneTerminal`
        // attach-ledger producers).
        let visible: HashSet<String> = self.seen.iter().cloned().collect();
        for (pane_key, m) in self.mounts.iter_mut() {
            let was_subscribed = m.attach.is_subscribed();
            if visible.contains(pane_key) {
                // Hold the subscribe until the surface grid is known:
                // `subscribe()` falls back to (80, 24) while `grid` is
                // None, and an observe attach renders at the size
                // announced at open — a stale 80x24 open pins the pane
                // viewport to 24 rows and later resizes do not correct
                // it (#1015 canvas parity).
                if m.attach.has_grid() {
                    m.attach.subscribe();
                }
            } else {
                m.attach.unsubscribe();
            }
            let subscribed = m.attach.is_subscribed();
            if was_subscribed != subscribed {
                if let Some(f) = &self.forensics {
                    let mut f = f.lock().unwrap();
                    if subscribed {
                        f.note_frame_sent("subscribe_terminal", &m.machine, &m.pane_id);
                        f.note_attach();
                    } else {
                        f.note_detach();
                    }
                }
            }
        }
        // Wire-close reconcile (issue #1215): `feed_closed` marks the
        // mount dead, but the badge must follow the bridge's
        // `closed_panes` mark — the same source the GPUI leg renders —
        // so the issue #644 revival triggers (ready / detail upgrade /
        // offline→online) un-brick the pane once the attach
        // resubscribes. Engine-side `Dead` is unaffected.
        for m in self.mounts.values_mut() {
            let wire_reason = bridge
                .closed_panes
                .get(&m.machine)
                .and_then(|panes| panes.get(&m.pane_id))
                .map(String::as_str);
            m.attach.reconcile_dead(wire_reason);
        }
        self.seen.clear();

        // A mount that left the visible set this frame (tab/workspace
        // switch, pane close, route change) keeps no pointer state:
        // its last layout rect is stale, so feeding it would deliver
        // gestures to an invisible surface — and a latched capture
        // would starve every visible mount of pointer input (issue
        // #1181). Cancel the gesture like an unmount does, then drop
        // the cached rect/response so routing skips it.
        for (pane_key, m) in self.mounts.iter_mut() {
            if visible.contains(pane_key) {
                continue;
            }
            if m.capture || m.pointer_inside || m.attach.surface.drag_active() {
                let _ = m.attach.surface.pointer_cancel();
            }
            // Committed selection is view-side state too: the DOM/GPUI
            // detach paths destroy it, so a hidden mount must not carry
            // the highlight back when it becomes visible again (#1541).
            if m.attach.surface.selection_range().is_some() {
                let _ = m.attach.surface.clear_selection();
            }
            m.capture = false;
            m.pointer_inside = false;
            m.link_probe = None;
            m.rect = None;
            m.response = None;
        }

        // 4. input routing — pointer to hovered mounts, keys to focus.
        // `suppress_input` (palette/app chord) and `overlay_open`
        // (menus/dialogs that owned the pointer at frame start) both
        // keep presses and keys out of terminal surfaces; in-flight
        // gestures still see their release edges through
        // `Input::release_edges` so a drag never loses its pointer-up
        // (issue #1181 — DOM pointer capture retargets the release to
        // the surface the same way).
        let control_owns_input = ui.focused_control();
        if self.keyboard_owned_by_control != control_owns_input {
            // Mounts can precede the focused control in the tree. Rebuild
            // so their platform IME target reflects the completed pass.
            ui.request_rebuild();
        }
        self.keyboard_owned_by_control = control_owns_input;
        let input = ui.input();
        let edge_buf;
        let feed_input: &cpui::Input = if self.suppress_input || self.overlay_open {
            edge_buf = input.release_edges();
            &edge_buf
        } else {
            input
        };
        let pointer = if self.suppress_input {
            // An overlay (palette) or app chord owns input this frame:
            // the scrim still reports hover geometrically, but the
            // terminal must not see pointer/scroll/keys behind it.
            None
        } else {
            input.pointer.map(|(x, y)| (f64::from(x), f64::from(y)))
        };
        let mut hovered_key: Option<String> = None;
        // Pointer capture (L1c): a latched mount receives every pointer
        // event until primary release — DOM retargeting parity, which
        // is also what lets a link press released outside the grid
        // reach `pointer_up` (the GPUI `on_mouse_up_out` path, issue
        // #751). While one mount holds capture it is the exclusive
        // pointer recipient.
        let captured_key = self
            .mounts
            .iter()
            .find(|(_, m)| m.capture)
            .map(|(k, _)| k.clone());
        for (pane_key, m) in self.mounts.iter_mut() {
            let Some(rect) = m.rect else { continue };
            let surface_rect = SurfaceRect {
                left: f64::from(rect.x),
                top: f64::from(rect.y),
            };
            let inside = pointer.is_some_and(|(x, y)| {
                x >= f64::from(rect.x)
                    && x < f64::from(rect.x + rect.w)
                    && y >= f64::from(rect.y)
                    && y < f64::from(rect.y + rect.h)
            });
            let deliver = match &captured_key {
                Some(captured) => pane_key == captured,
                None => inside,
            };
            if deliver {
                if let Err(e) = m.attach.surface.feed_pointer(feed_input, surface_rect) {
                    m.last_surface_error = Some(e);
                }
            }
            if inside {
                hovered_key = Some(pane_key.clone());
                if !m.pointer_inside {
                    m.pointer_inside = true;
                }
                // pane-link hover probe (issue #751): the cell under
                // the pointer feeds the debounced `pane.link.resolve`
                // — the TS `on_link_probe` handler parity. `inside`
                // implies `pointer` is `Some`.
                if let Some((x, y)) = pointer {
                    if !self.overlay_open {
                        let cell = m.attach.surface.link_probe_cell(x, y, surface_rect);
                        set_link_probe(&mut m.link_probe, cell);
                        // OSC 8 hover (issue #1374): the local engine's
                        // hyperlink refs — `pane.link.resolve` excludes
                        // OSC 8 regions by design.
                        let uri = cell.and_then(|(c, r)| {
                            m.attach.surface.hyperlink_uri_at_viewport(c, r).ok().flatten()
                        });
                        let _ = m.attach.surface.set_link_hover_local(uri.is_some());
                    }
                }
            } else if m.pointer_inside {
                m.pointer_inside = false;
                let _ = m.attach.surface.pointer_leave();
                m.link_probe = None;
                let _ = m.attach.surface.set_link_hover_local(false);
            }
        }
        // IME lifecycle forensics (#938 device check): `input.preedit`
        // is window-global — a non-empty→empty transition with text on
        // the same frame is a commit, without text a cancel. Recorded
        // once per transition regardless of which mount is focused.
        let preedit_active = !input.preedit.is_empty();
        if preedit_active != self.ime_preedit_active {
            if let Some(f) = &self.forensics {
                let phase = if preedit_active {
                    "preedit"
                } else if !input.text.is_empty() {
                    "commit"
                } else {
                    "cancel"
                };
                f.lock().unwrap().note_ime(
                    phase,
                    input.preedit.chars().count(),
                    input.text.chars().count(),
                );
            }
            self.ime_preedit_active = preedit_active;
        }
        let keyboard_owner = self.focused.as_ref().filter(|key| {
            visible.contains(*key)
                && !self.overlay_open
                && !self.modal_owns_input
                && !control_owns_input
                && !self.focused_text
        }).cloned();
        let mut shortcut_copy = None;
        if let Some(focused) = keyboard_owner.as_ref().filter(|_| !self.suppress_input) {
            // Single-owner handoff (herdr `enter_copy_mode`):
            // entering copy mode on the focused mount exits every
            // other mount's mode first, restoring its entry
            // offset — one copy mode app-wide at a time.
            let entry = scrollback_entry_shortcut(input);
            let focused_active = self
                .mounts
                .get(focused)
                .is_some_and(|m| m.attach.surface.scrollback_active());
            if entry.is_some() && !focused_active {
                self.exit_scrollback_except(focused);
            }
            if let Some(m) = self.mounts.get_mut(focused) {
                // Scrollback copy mode is modal (issue #1265):
                // once active every key — including the copy/paste
                // chords — belongs to the mode machine.
                if m.attach.surface.scrollback_active() {
                    let _ = m.attach.surface.feed_input(input);
                // Copy-mode entry chord: consume it and let the
                // remaining same-frame keys route through the mode
                // (`feed_keys` detects the now-active mode).
                } else if let Some(entry) = entry {
                    let _ = m.attach.surface.enter_scrollback_mode();
                    let _ = m.attach.surface.feed_keys(input, &entry);
                // Explicit copy chord (issue #1181): the engine
                // selection's committed text goes to the OS
                // clipboard once — `copy` event parity. With no
                // selection the chord falls through to the pane
                // like the DOM path (Ctrl+C stays the interrupt).
                } else if let Some(copy) = copy_shortcut(input) {
                    let mut copied = false;
                    if let Ok(text) = m.attach.surface.get_selection_text() {
                        if !text.is_empty() {
                            shortcut_copy = Some((m.tag, text));
                            copied = true;
                        }
                    }
                    if copied {
                        let _ = m.attach.surface.feed_keys(input, &copy);
                    } else {
                        let _ = m.attach.surface.feed_input(input);
                    }
                // Keep clipboard text in order with the surrounding keys.
                } else if let Some(paste) = input.shortcuts.iter().find(|key| key.is_paste()) {
                    let _ = m.attach.surface.feed_paste_input(input, paste);
                } else {
                    let _ = m.attach.surface.feed_input(input);
                }
            }
        }

        // 4b. pane-link hover resolve (issue #751) — `sync_terminal_links`
        // parity: fire the debounced `pane.link.resolve` once a probe
        // cell has been stable for 120 ms, and clear installed regions
        // when the probe goes away. Mounts outside the visible set
        // cannot be hovered — their probes reset here too.
        let mut link_changed = false;
        for (pane_key, m) in self.mounts.iter_mut() {
            if !visible.contains(pane_key) {
                m.link_probe = None;
                let _ = m.attach.surface.set_link_hover_local(false);
            }
            match m.link_probe {
                None => {
                    if m.link_regions_active {
                        m.link_regions_active = false;
                        let _ = m.attach.surface.set_link_regions(Vec::new());
                        m.paint_rev += 1;
                        link_changed = true;
                    }
                }
                Some(probe) => {
                    if !probe.sent && probe.since.elapsed() >= LINK_RESOLVE_DEBOUNCE {
                        let id = m.attach.link_resolve(probe.col, probe.row);
                        if let Some(p) = m.link_probe.as_mut() {
                            p.sent = true;
                        }
                        self.link_resolve_pending
                            .insert(id, (pane_key.clone(), probe.col, probe.row));
                    }
                }
            }
        }

        // 5. per-mount pump
        self.pending_requests.clear();
        let mut repaint = false;
        let mut blink_wake_ms: Option<f64> = None;
        let mut frame_copy = None;
        // Find-bar chord requests (issue #1414) — collected per mount and
        // applied after the loop: `open_find`/`close_find` need `&mut
        // self` while the mounts are already borrowed here.
        let mut find_requests: Vec<(String, crate::terminal::attach::FindRequest)> = Vec::new();
        for (pane_key, m) in self.mounts.iter_mut() {
            // Find-bar query sync (Electron `onChange → surface.search`,
            // issue #1243): a needle edit re-runs the engine search and
            // refreshes the match count; the effects ride the same pump
            // as every other surface call.
            if let Some(f) = m.find.as_mut() {
                let needle = f.needle.borrow().clone();
                if needle != f.applied {
                    match m.attach.surface.search(&needle) {
                        Ok(count) => {
                            f.matches = count;
                            f.applied = needle;
                        }
                        Err(e) => {
                            f.applied = needle;
                            m.last_surface_error = Some(e);
                        }
                    }
                }
            }
            m.attach.sync();
            // Cursor blink (DOM `blinkTimer` parity, issue #1240): a
            // fired deadline flips the phase before this pass's tick
            // renders it; the core re-arms `BlinkArm` while the
            // cursor keeps blinking, so the cycle self-sustains.
            if m
                .blink_deadline_ms
                .is_some_and(|deadline| now_ms >= deadline)
            {
                m.blink_deadline_ms = None;
                if let Err(e) = m.attach.surface.blink_toggle() {
                    m.last_surface_error = Some(e);
                } else {
                    m.paint_rev += 1;
                    repaint = true;
                }
            }
            if let Err(e) = m.attach.surface.tick_frame(now_ms) {
                m.last_surface_error = Some(e);
            }
            // Row-band damage bookkeeping (issue #1236): merge the
            // dirty rows of each fresh render into `damage_pending`,
            // then drop the rows this pass's `mount_element`
            // declaration covers — that paint runs later this pass.
            // Rows dirtied by *this* tick's render stay pending and
            // repaint on the next pass: bands cannot describe a render
            // that has not happened yet at element-build time.
            let seq = m.attach.surface.render_seq();
            if seq != m.damage_seq {
                m.damage_seq = seq;
                let dirty = m.attach.surface.dirty_rows();
                if !dirty.is_empty() {
                    // `RenderFrame` fires every tick; an unchanged
                    // render reports no dirty rows — keep the last
                    // non-empty set as the predictor rather than
                    // collapsing to whole-element damage.
                    m.damage_predict.clear();
                    for &y in dirty {
                        m.damage_pending.insert(y);
                        m.damage_predict.insert(y);
                    }
                }
            }
            if m.damage_armed {
                m.damage_armed = false;
                if m.damage_declared_all {
                    // Whole-element repaint covered every row — but
                    // `damage_predict` is forward-looking state (last
                    // non-empty dirty set), not pending debt; clearing
                    // it would collapse every later declaration back
                    // to whole-element damage.
                    m.damage_pending.clear();
                } else {
                    m.damage_pending
                        .retain(|y| !m.damage_declared.contains(y));
                }
            }
            // DECSET 1004 focus reporting (issue #1016): the
            // click-to-focus model's equivalent of the Electron
            // `.ghostty-input` focus/blur listeners — a mount reports
            // focus-in only while it owns the keyboard (the focused
            // pane with no overlay or focused text widget). App
            // chords consume a keypress without moving keyboard
            // ownership, so `suppress_input`'s `app_chord` arm does
            // not blur (DOM parity). Transitions emit CSI I / CSI O
            // through the surface's normal input path on the pump
            // below.
            let focus_now = keyboard_owner.as_deref() == Some(pane_key.as_str());
            if !focus_now {
                if let Err(e) = m.attach.surface.cancel_composition() {
                    m.last_surface_error = Some(e);
                }
            }
            if !visible.contains(pane_key) {
                m.focus_reported = false;
            } else if focus_now != m.focus_reported {
                m.focus_reported = focus_now;
                if let Err(e) = m.attach.surface.report_focus(focus_now) {
                    m.last_surface_error = Some(e);
                }
            }
            let pump = m.attach.pump();
            find_requests.extend(
                pump.find_requests
                    .into_iter()
                    .map(|req| (pane_key.clone(), req)),
            );
            if pump.repaint {
                m.paint_rev += 1;
            }
            repaint |= pump.repaint || pump.blink_arm_ms.is_some();
            if let Some(delay_ms) = pump.blink_arm_ms {
                m.blink_deadline_ms = Some(now_ms + f64::from(delay_ms));
                blink_wake_ms = Some(
                    blink_wake_ms.map_or(f64::from(delay_ms), |w| {
                        w.min(f64::from(delay_ms))
                    }),
                );
            }
            if pump.blink_disarm {
                m.blink_deadline_ms = None;
            }
            // BEL → 900 ms dot (PaneTerminal `onBell` parity, #752):
            // each count delta re-arms the window; the dot is static
            // while lit, so only its edges need a repaint.
            let bells = m.bells.load(Ordering::Relaxed);
            if bells != m.bell_seen {
                m.bell_seen = bells;
                m.bell_until = now_ms + 900.0;
            }
            let bell_was = m.bell_on;
            m.bell_on = now_ms < m.bell_until;
            if m.bell_on != bell_was {
                m.paint_rev += 1;
                repaint = true;
            }
            // Only the visible keyboard owner may publish a terminal
            // write. Discard stale effects even on cached, hidden mounts.
            let mut writes = m.clip_writes.lock().unwrap();
            if focus_now && !self.suppress_input && m.attach.dead.is_none() {
                let explicit = shortcut_copy.take()
                    .filter(|(tag, _)| *tag == m.tag)
                    .map(|(_, text)| text)
                    .or(pump.explicit_copy);
                let winner = explicit.map(|text| (text, true))
                    .or_else(|| writes.pop().map(|text| (text, false)))
                    .or_else(|| pump.auto_copy.map(|text| (text, true)));
                if let Some((text, local)) = winner {
                    frame_copy = Some((m.tag, text, local));
                }
            }
            writes.clear();
            drop(writes);
            for req in pump.requests {
                if matches!(req, HostRequest::Focus) {
                    self.focused = Some(pane_key.clone());
                }
                if matches!(req, HostRequest::PointerCapture) {
                    // Latch — the grab below re-asserts every frame
                    // until the primary button releases (DOM parity).
                    m.capture = true;
                }
                // IME view-wiring (issue #1034): latch the composition
                // overlay payload and the cell-grid caret anchor per
                // mount — `paint` draws the overlay, `mount_element`
                // feeds the anchor to `CustomOptions::ime_caret`.
                // Every request also stays in `pending_requests` for
                // the diagnostics pass.
                match &req {
                    HostRequest::ImeView {
                        text,
                        left,
                        top,
                        font,
                        color,
                    } => {
                        // Issue #1644: geometry refreshes re-emit
                        // `ImeView` with the empty start payload — keep
                        // the mirrored marked text rather than blanking
                        // the overlay until the next preedit mirror.
                        let marked = if text.is_empty() {
                            m.ime_view
                                .as_ref()
                                .map(|v| v.text.clone())
                                .unwrap_or_default()
                        } else {
                            text.clone()
                        };
                        m.ime_view = Some(ImeViewState {
                            text: marked,
                            left: *left,
                            top: *top,
                            font: font.clone(),
                            color: color.clone(),
                        });
                        m.paint_rev += 1;
                        // The composition overlay is painted by the host
                        // outside the scene's dirty-row tracking — fall
                        // back to whole-element damage so it cannot be
                        // clipped out of the band rects (issue #1236).
                        m.damage_rects.clear();
                        m.damage_pending.clear();
                        repaint = true;
                    }
                    HostRequest::ImeViewHide => {
                        m.ime_view = None;
                        m.paint_rev += 1;
                        m.damage_rects.clear();
                        m.damage_pending.clear();
                        repaint = true;
                    }
                    HostRequest::ImeAnchor { rect } => {
                        m.ime_anchor = rect.as_ref().map(|r| {
                            Rect::new(
                                r.left as f32,
                                r.top as f32,
                                r.width as f32,
                                r.height as f32,
                            )
                        });
                        m.paint_rev += 1;
                        m.damage_rects.clear();
                        m.damage_pending.clear();
                        repaint = true;
                    }
                    _ => {}
                }
                self.pending_requests.push((pane_key.clone(), req));
            }
            // Marked-text mirror (the GPUI leg's
            // `replace_and_mark_text_in_range`): the engine's `ImeView`
            // carries only the overlay origin/font/color — the marked
            // text itself is the platform preedit, mirrored per frame
            // onto the latched payload.
            if focus_now && !input.preedit.is_empty() {
                let mut mirror_changed = false;
                if let Some(iv) = m.ime_view.as_mut() {
                    if iv.text != input.preedit {
                        iv.text = input.preedit.clone();
                        mirror_changed = true;
                    }
                }
                if mirror_changed {
                    // Issue #1638: the marked-text mirror is painted by
                    // the host outside the scene's dirty-row tracking —
                    // a preedit change must invalidate the mount like an
                    // `ImeView` latch does, or the banded-damage paint
                    // hash stays identical and the renderer skips the
                    // frame entirely (marked text frozen/invisible).
                    m.paint_rev += 1;
                    m.damage_rects.clear();
                    m.damage_pending.clear();
                    repaint = true;
                }
            }
        }
        // Find-bar chord requests (issue #1414): `search_selection`
        // opens the bar seeded with the selection text (the Electron
        // `onSearchSelection` → `setSearchNeedle`+`setSearchOpen`+
        // `surface.search` sequence); `end_search` runs `close_find`.
        for (pane_key, req) in find_requests {
            match req {
                crate::terminal::attach::FindRequest::SearchSelection { text } => {
                    self.open_find_seeded(&pane_key, &text);
                }
                crate::terminal::attach::FindRequest::EndSearch => {
                    self.close_find(&pane_key);
                }
            }
        }
        // Pointer capture (L1c): `ui.grab` is per-frame, so every
        // latched mount re-asserts it; the gesture's end — any
        // button's release while no button remains held, or a
        // cancel — releases capture so a lost release cannot wedge
        // input routing on one mount (issue #1181). Secondary and
        // middle releases count: a right-click must not leave the
        // latch pinning pointer delivery to this mount while every
        // other surface starves.
        let any_released =
            input.released || input.secondary_released || input.middle_released;
        let any_held = input.down || input.secondary_down || input.middle_down;
        let gesture_ended = input.cancel || (any_released && !any_held);
        for m in self.mounts.values_mut() {
            if gesture_ended {
                m.capture = false;
            }
            if m.capture {
                if let Some(response) = m.response {
                    ui.grab(&response);
                }
            }
        }
        if repaint || link_changed {
            ui.request_repaint();
        }
        // Idle wake for the cursor-blink deadlines armed above — the
        // display link stays paused between frames, so without this
        // the phase would never flip while nothing else repaints.
        if let Some(delay_ms) = blink_wake_ms {
            ui.request_repaint_after(Duration::from_secs_f64(delay_ms / 1000.0));
        }

        // A pointer request may have transferred focus during the pump.
        if let Some((tag, text, local)) = frame_copy {
            if let Some(m) = self.focused.as_ref().and_then(|k| self.mounts.get_mut(k))
                .filter(|m| m.tag == tag && m.attach.dead.is_none())
            {
                #[cfg(test)]
                {
                    self.clipboard_calls += 1;
                }
                ui.copy_text(text);
                if local {
                    m.attach.surface.play_copy_fx();
                    ui.request_repaint();
                }
            }
        }

        // 7. pane-link rpc_result correlation (issue #751) — `lnk-res-`
        // installs regions on the pane surface, `lnk-act-` queues the
        // URL for the OS browser.
        for result in &link_results {
            if self.handle_link_result(result) {
                ui.request_repaint();
            }
        }
        for url in std::mem::take(&mut self.link_open_urls) {
            open_url(&url);
        }

        // Pointer-cursor affordance (TS `is-link`): while the pointer
        // rests on a mount with resolved link regions installed, show
        // the pointer hand — `ui.set_cursor` is the vendored cpui
        // cursor API, called every frame it applies (issue #1032).
        if hovered_key
            .as_deref()
            .and_then(|k| self.mounts.get(k))
            .is_some_and(|m| m.attach.surface.link_hover_active())
        {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }

        // 8. terminal diagnostics → forensics (issue #1047) — a ~4 Hz
        // compact per-mount snapshot so stall dumps show whether
        // subscribe frames left the client and whether inbound data
        // ever arrived, without needing a live probe.
        if let Some(f) = &self.forensics {
            if now_ms - self.diag_last_push_ms >= 250.0 {
                self.diag_last_push_ms = now_ms;
                let mut f = f.lock().unwrap();
                f.note_terminal_diag(self.diagnostics_json());
            }
        }
    }

    /// Compact per-mount diagnostics for the forensics dump (issue
    /// #1047): subscribe state, inbound data counters, surface errors,
    /// and the tail of the attach outbox — enough to distinguish
    /// "subscribe never sent" from "sent but no reply" from "data
    /// arrived but never painted".
    fn diagnostics_json(&self) -> Value {
        let mounts: Map<String, Value> = self
            .mounts
            .iter()
            .map(|(key, m)| {
                let frames = m.attach.frames();
                let outbox_tail: Vec<Value> = frames
                    .iter()
                    .rev()
                    .take(6)
                    .filter_map(|f| f.get("type").cloned())
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let (frame_ops, _) = m.attach.surface.frame_op_counts();
                (
                    key.clone(),
                    json!({
                        "machine": m.machine,
                        "paneId": m.pane_id,
                        "subscribed": m.attach.is_subscribed(),
                        "dead": m.attach.dead.is_some(),
                        "hasRect": m.rect.is_some(),
                        "measured": m.attach.surface.metrics().is_some(),
                        "dataFrames": m.data_frames,
                        "sawEsu": m.saw_esu,
                        "linkStage": m.link_stage,
                        "surfaceError": m.last_surface_error,
                        "outboxTail": outbox_tail,
                        "outboxLen": frames.len(),
                        "frameOps": frame_ops,
                        "textOpsPainted": m.attach.surface.text_ops_painted(),
                        "imeView": m.ime_view.is_some(),
                        "imeDraws": m.ime_draws,
                    }),
                )
            })
            .collect();
        json!({
            "paintCalls": self.paint_calls,
            "mountCount": self.mounts.len(),
            "focused": self.focused.as_deref(),
            "mounts": Value::Object(mounts),
            // `background-image` decode state — distinguishes "no image
            // configured" from "loading"/"failed:<reason>" without the
            // private path (issue #1216).
            "bgImage": {
                "configured": self.bg_image_diag.configured,
                "state": self.bg_image_diag.state,
                "reason": self.bg_image_diag.reason,
            },
        })
    }

    /// Route one `rpc_result` for the pane-link ids (issue #751) —
    /// `AppView::handle_link_rpc_result` parity. Returns true when link
    /// regions changed and a repaint is needed.
    fn handle_link_result(&mut self, result: &RpcResultFrame) -> bool {
        if let Some((pane_key, col, row)) = self.link_resolve_pending.remove(&result.id) {
            if !result.ok {
                return false;
            }
            let Some(payload) = result.result.as_ref() else {
                return false;
            };
            // Staleness guard — the TS `link.token` check: regions only
            // install while the probe cell that asked is still current.
            let current = self.mounts.get(&pane_key).is_some_and(|m| {
                m.link_probe
                    .is_some_and(|p| p.col == col && p.row == row && p.sent)
            });
            let Some(m) = current
                .then(|| self.mounts.get_mut(&pane_key))
                .flatten()
            else {
                return false;
            };
            let regions = parse_link_regions(payload);
            m.link_regions_active = !regions.is_empty();
            let _ = m.attach.surface.set_link_regions(regions);
            m.paint_rev += 1;
            return true;
        }
        if result.id.starts_with(LINK_ACTIVATE_PREFIX) && result.ok {
            // TS `onLinkPointerUp` → `window.open(url)`; the URL queues
            // for the frame-end `open_url` drain.
            if let Some(url) = result
                .result
                .as_ref()
                .and_then(|r| r.get("url"))
                .and_then(Value::as_str)
            {
                if !url.is_empty() {
                    self.link_open_urls.push(url.to_string());
                }
            }
        }
        false
    }

    /// Click-to-focus + bridge focus for a pane cell. A click is
    /// explicit operating intent (issue #584, the TS pane-wrapper
    /// `onClick={onOperator}` parity): it also grants the operator
    /// role so the writable attach — and with it the PTY size —
    /// converges on the announced grid instead of leaving the pane
    /// cropped on ObserveTerminal (#1764).
    pub fn activate(&mut self, bridge: &BridgeHost, machine: &str, pane_id: &str) {
        let pane_key = key(machine, pane_id);
        self.focused = Some(pane_key);
        bridge.hub().operator_intent(machine, pane_id);
        bridge.focus_pane(machine, pane_id);
    }

    /// `pane_scrollback_input` (GPUI `app_view.rs`) — `text_of` over
    /// the mounted terminal's kept history for `PaneCopyDialog`'s
    /// scrollback candidates. `None` fields + a verbatim note when the
    /// surface is unmounted or the read fails (never fabricated text).
    pub fn scrollback_input(
        &mut self,
        machine: &str,
        pane_id: &str,
    ) -> state_projections::report_copy::ScrollbackInput {
        use state_projections::report_copy::ScrollbackInput;
        use terminal_core::{ScreenPoint, ScreenRange};

        let pane_key = key(machine, pane_id);
        let Some(mount) = self.mounts.get_mut(&pane_key) else {
            return ScrollbackInput {
                all: None,
                viewport: None,
                unavailable_note: Some("terminal surface not mounted".to_string()),
            };
        };
        let metrics = mount.attach.surface.metrics();
        let cols = metrics.map(|m| m.cols).unwrap_or(0).max(1);
        let rows = metrics.map(|m| m.rows).unwrap_or(0).max(1);
        mount.attach.surface.with_session(|s| match s.history() {
            Ok(h) if h.total > 0 => {
                let end_x = cols.saturating_sub(1).min(u16::MAX as u32) as u16;
                let all = s.text_of(ScreenRange {
                    start: ScreenPoint { x: 0, y: 0 },
                    end: ScreenPoint {
                        x: end_x,
                        y: (h.total - 1) as u32,
                    },
                });
                let vp_end = (h.viewport_top + rows as u64 - 1).min(h.total - 1);
                let viewport = if vp_end >= h.viewport_top {
                    s.text_of(ScreenRange {
                        start: ScreenPoint {
                            x: 0,
                            y: h.viewport_top as u32,
                        },
                        end: ScreenPoint { x: end_x, y: vp_end as u32 },
                    })
                    .ok()
                } else {
                    None
                };
                match all {
                    Ok(all) => ScrollbackInput {
                        all: Some(all),
                        viewport,
                        unavailable_note: None,
                    },
                    Err(e) => ScrollbackInput {
                        all: None,
                        viewport: None,
                        unavailable_note: Some(format!("scrollback read failed: {e}")),
                    },
                }
            }
            _ => ScrollbackInput {
                all: None,
                viewport: None,
                unavailable_note: None,
            },
        })
    }

    /// Pane keys this host currently tracks (mounted or awaiting first
    /// paint) — live-evidence runs (#938) use it to find the mount
    /// before probing.
    pub fn mounted_pane_keys(&self) -> Vec<String> {
        self.mounts.keys().cloned().collect()
    }

    /// Diagnostics snapshot of one mount — the isolated-session live
    /// evidence leg (#938) reads the attach outbox ledger, measured
    /// grid, selection state and last paint rect between frames.
    /// Read-only w.r.t. product behavior; `get_selection_text` may
    /// queue a copy-fx repaint like any selection read.
    pub fn probe(&mut self, pane_key: &str) -> Option<MountProbe> {
        let focused = self.focused.clone();
        let m = self.mounts.get_mut(pane_key)?;
        let selection = m.attach.surface.selection_range();
        let selection_text = m.attach.surface.get_selection_text().ok();
        let scroll_suppressed = m.attach.surface.scroll_suppressed();
        Some(MountProbe {
            subscribed: m.attach.is_subscribed(),
            dead: m.attach.dead.clone(),
            focused: focused.as_deref() == Some(pane_key),
            rect: m.rect,
            metrics: m.attach.surface.metrics(),
            selection,
            selection_text,
            scroll_suppressed,
            outbox: m.attach.frames(),
            frame_ops: m.attach.surface.frame_op_counts(),
            text_ops_painted: m.attach.surface.text_ops_painted(),
            damage_pending_rows: m.damage_pending.len(),
            damage_bands: m.damage_rects.len(),
            focus_reports: m
                .attach
                .surface
                .with_session(|s| s.modes().map(|m| m.focus_reports).unwrap_or(false)),
            visible_text: m.attach.surface.visible_text(),
            visible_rows: m.attach.surface.visible_rows(),
            cursor: m.attach.surface.cursor_cell(),
            writable: m.attach.channel().writable(),
            surface_error: m.last_surface_error.clone(),
            first_data_hex: m.first_data_hex.clone(),
            saw_esu: m.saw_esu,
            data_frames: m.data_frames,
            data_log: m.data_log.clone(),
            ime_text: m.ime_view.as_ref().map(|iv| iv.text.clone()),
            ime_anchor: m.ime_anchor,
            ime_draws_painted: m.ime_draws,
            paint_rev: m.paint_rev,
            link_regions_active: m.link_regions_active,
            capture: m.capture,
            drag_active: m.attach.surface.drag_active(),
            blink_deadline_ms: m.blink_deadline_ms,
            egress_pending_bytes: m.attach.pending_egress_bytes(),
        })
    }

    /// Feed raw attach-stream bytes into a mounted surface — the
    /// `TerminalInbound::Data` path's test seam so pointer-gesture
    /// rigs can give the engine real cell content without a session
    /// (issue #1181 regression leg).
    #[doc(hidden)]
    pub fn feed_pane_data(&mut self, pane_key: &str, bytes: &[u8]) -> Result<(), String> {
        let Some(m) = self.mounts.get_mut(pane_key) else {
            return Err(format!("no mount for {pane_key}"));
        };
        m.attach.feed_data(bytes)
    }

    /// `TerminalInbound::Closed` path's test seam — marks the mount
    /// dead exactly like a wire `terminal_closed` so revival rigs can
    /// drive the issue #1215 close→`closed_panes`-clear→revive cycle
    /// without a session.
    #[doc(hidden)]
    pub fn feed_pane_closed(
        &mut self,
        pane_key: &str,
        reason: Option<String>,
    ) -> Result<(), String> {
        let Some(m) = self.mounts.get_mut(pane_key) else {
            return Err(format!("no mount for {pane_key}"));
        };
        m.attach.feed_closed(reason);
        Ok(())
    }

    /// `App::paint(tag, ..)` entry — forward to the mounted surface.
    pub fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        self.paint_calls += 1;
        self.dpr = f64::from(frame.scale());
        let Some(pane_key) = self.tags.get(&tag).cloned() else {
            return;
        };
        let Some(m) = self.mounts.get(&pane_key) else {
            return;
        };
        let font_size = m.attach.surface.font_size();
        let w = f64::from(rect.w);
        let h = f64::from(rect.h);
        let dpr = self.dpr;
        let measurement = (w, h, dpr, font_size);
        let probes = (m.measured != Some(measurement)).then(|| self.font_probes(font_size));
        let now_ms = self.started.elapsed().as_secs_f64() * 1000.0;
        let m = self.mounts.get_mut(&pane_key).unwrap();
        // The painted rect is the authoritative surface bounds — cache
        // it for `feed_pointer`/`measure_host` (the documented
        // one-frame lag) and re-measure on size/dpr/font change.
        m.rect = Some(rect);
        if let Some((advance, probe)) = probes {
            let result = m
                .attach
                .surface
                .measure_host(MeasureInput {
                    host_width: w,
                    host_height: h,
                    advance,
                    probe_line_height: probe,
                    dpr,
                })
                .and_then(|()| m.attach.surface.tick_frame(now_ms));
            if let Err(e) = result {
                m.last_surface_error = Some(e);
            } else {
                m.measured = Some(measurement);
                // First measure armed the grid — push the mount-time
                // scroll snapshot into the surface's host-scroll
                // contract (issue #1636).
                m.attach.seed_host_scroll_once();
            }
        }
        let base = (rect.x, rect.y);
        let cell_h = m
            .attach
            .surface
            .metrics()
            .map(|s| s.cell_h)
            .unwrap_or(14.4);
        if let Err(e) = m.attach.surface.paint_frame(frame, base, cell_h) {
            m.last_surface_error = Some(e);
        }
        // IME composition overlay (issue #1034) — the GPUI leg's
        // `.ghostty-composition` div: marked text at the
        // engine-reported surface-local origin, drawn after
        // `paint_frame` so it lands above the cell grid.
        let font_kind = m.attach.surface.font_kind();
        if let Some(iv) = m.ime_view.as_ref() {
            if !iv.text.is_empty() {
                if let Some(parsed) =
                    crate::terminal::style::parse_font_spec(&iv.font, font_kind)
                {
                    // GPUI leg falls back to rgb(0xeeeeee) on an
                    // unparseable colour; same here.
                    let color = crate::terminal::style::parse_color(&iv.color)
                        .unwrap_or(cpui::Color {
                            r: 0xee as f32 / 255.0,
                            g: 0xee as f32 / 255.0,
                            b: 0xee as f32 / 255.0,
                            a: 1.0,
                        });
                    let clip = frame.bounds();
                    // `top` is the overlay's line-box top; `frame.text`
                    // wants a baseline — approximate it as
                    // `top + font_size`, matching the GPUI div whose
                    // text box starts at `top`.
                    let baseline = base.1 + iv.top as f32 + parsed.size;
                    frame.text(
                        parsed.font,
                        (base.0 + iv.left as f32, baseline),
                        iv.text.as_str(),
                        color,
                        clip,
                    );
                    m.ime_draws += 1;
                }
            }
        }
        // Bell dot — `absolute left-2 top-2 h-2 w-2 rounded-full
        // bg-primary` (PaneTerminal), 900 ms per BEL.
        if m.bell_on {
            let dot = Rect::new(rect.x + 8.0, rect.y + 8.0, 8.0, 8.0);
            let primary = crate::tokens::tokens(self.resolved_dark()).primary;
            frame.rounded(dot, 4.0, primary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_and_terminal_resolve_the_same_manual_appearance() {
        struct AppearanceTest {
            host: TerminalHost,
            mode: AppearanceMode,
        }
        impl cpui::App for AppearanceTest {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.host.apply_window_appearance(ui, self.mode);
            }
        }

        let fonts = cpui::FontSet::default();
        let mut offscreen = cpui::Offscreen::with_fonts(80.0, 60.0, 1.0, &fonts).unwrap();
        let mut light = crate::story_app::cpui_theme(false);
        let mut dark = crate::story_app::cpui_theme(true);
        light.motion = 0.0;
        dark.motion = 0.0;
        let mut ctx = cpui::Context::new(light);
        ctx.set_themes(light, dark);
        ctx.set_system_dark(true);
        let mut app = AppearanceTest { host: TerminalHost::new(fonts), mode: AppearanceMode::Light };
        ctx.frame(&mut offscreen, &mut app);
        assert!(!ctx.theme().is_dark());
        assert!(!app.host.resolved_dark());

        app.mode = AppearanceMode::System;
        ctx.frame(&mut offscreen, &mut app);
        assert!(ctx.theme().is_dark());
        assert!(app.host.resolved_dark());
    }

    #[test]
    fn surface_colors_follow_theme_fallback_ramps() {
        let dark = surface_colors(true);
        let light = surface_colors(false);
        assert_eq!(dark.ansi.len(), 16);
        assert_eq!(light.ansi.len(), 16);
        // The terminal blends with the pane card in both schemes.
        assert_eq!(dark.background, "#0d0d0d");
        assert_eq!(dark.foreground, "#f5f5f5");
        assert_eq!(light.background, "#ffffff");
        assert_eq!(light.foreground, "#18181b");
        // Scheme cursor overrides (`src/index.css`).
        assert_eq!(dark.cursor, "#b4cbff");
        assert_eq!(light.cursor, "#26384e");
        // Ramps differ between schemes (issue #480 re-level).
        assert_ne!(dark.ansi, light.ansi);
        assert_eq!(dark.cursor_text, None);
        assert_eq!(light.cursor_text, None);
    }

    #[test]
    fn safe_web_url_allows_only_http_schemes() {
        // herdr `safe_web_url` parity (issue #1374): `pane.link.activate`
        // returns raw OSC 8 URIs — non-http(s) must never reach the opener.
        assert!(safe_web_url("http://example.com"));
        assert!(safe_web_url("https://example.com/a?b=c"));
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://example.com",
            "HTTPS://example.com",
            " https://example.com",
            "",
        ] {
            assert!(!safe_web_url(url), "{url}");
        }
    }

    #[test]
    fn link_probe_dedupes_restarts_and_clears() {
        let mut probe = None;
        set_link_probe(&mut probe, Some((3, 7)));
        let first = probe.unwrap();
        assert_eq!((first.col, first.row, first.sent), (3, 7, false));
        // Same cell keeps the running debounce — `since` unchanged.
        std::thread::sleep(Duration::from_millis(2));
        set_link_probe(&mut probe, Some((3, 7)));
        assert_eq!(probe.unwrap().since, first.since);
        // A different cell restarts the debounce.
        set_link_probe(&mut probe, Some((4, 7)));
        let second = probe.unwrap();
        assert!(second.since > first.since);
        assert_eq!((second.col, second.row, second.sent), (4, 7, false));
        // `None` (pointer leave) clears.
        set_link_probe(&mut probe, None);
        assert!(probe.is_none());
    }

    #[test]
    fn parse_link_regions_reads_payload() {
        let payload = serde_json::json!({
            "regions": [
                {"row": 2, "start_col": 0, "end_col": 9},
                {"row": 5, "start_col": 3},
                "junk",
            ]
        });
        let regions = parse_link_regions(&payload);
        assert_eq!(regions.len(), 1);
        assert_eq!(
            regions[0],
            LinkRegion {
                row: 2,
                start_col: 0,
                end_col: 9
            }
        );
        assert!(parse_link_regions(&serde_json::json!({})).is_empty());
        assert!(parse_link_regions(&serde_json::json!({"regions": "x"})).is_empty());
    }

    #[test]
    fn link_rpc_results_correlate_and_queue_urls() {
        let mut host = TerminalHost::new(cpui::FontSet::default());
        // `lnk-act-` result → URL queued for `open_url`.
        let act = RpcResultFrame {
            id: "lnk-act-1".to_string(),
            machine: "local".to_string(),
            ok: true,
            result: Some(serde_json::json!({"url": "https://example.com"})),
            error: None,
        };
        assert!(!host.handle_link_result(&act));
        assert_eq!(host.link_open_urls, vec!["https://example.com".to_string()]);
        // Failed activate queues nothing.
        let act_fail = RpcResultFrame {
            id: "lnk-act-2".to_string(),
            machine: "local".to_string(),
            ok: false,
            result: None,
            error: Some(serde_json::json!({"code": "no_link"})),
        };
        assert!(!host.handle_link_result(&act_fail));
        assert_eq!(host.link_open_urls.len(), 1);
        // `lnk-res-` for an unmounted pane consumes the pending entry
        // and reports no repaint.
        host.link_resolve_pending
            .insert("lnk-res-9".to_string(), ("ghost".to_string(), 1, 2));
        let res = RpcResultFrame {
            id: "lnk-res-9".to_string(),
            machine: "local".to_string(),
            ok: true,
            result: Some(serde_json::json!({"regions": []})),
            error: None,
        };
        assert!(!host.handle_link_result(&res));
        assert!(host.link_resolve_pending.is_empty());
    }

    /// A fully-populated `GhosttyPalette` for the sync tests — every
    /// field explicit so overrides are unambiguous.
    fn ghostty_palette(mode: GhosttyMode) -> GhosttyPalette {
        GhosttyPalette {
            background: Some("#101418".into()),
            foreground: Some("#e8e6e3".into()),
            palette: [const { None }; 16],
            cursor_color: Some("#f0c674".into()),
            cursor_text: Some("cell-background".into()),
            selection_background: Some("#2a2d33".into()),
            selection_foreground: None,
            background_opacity: Some(0.85),
            background_image: None,
            theme_name: Some("Test".into()),
            mode,
        }
    }

    #[test]
    fn resolved_dark_covers_all_modes() {
        let dark_pal = ghostty_palette(GhosttyMode::Dark);
        let light_pal = ghostty_palette(GhosttyMode::Light);
        // Manual modes pin the scheme regardless of OS/palette.
        assert!(resolved_dark(AppearanceMode::Dark, Some(&light_pal), false));
        assert!(!resolved_dark(AppearanceMode::Light, Some(&dark_pal), true));
        // System follows the OS hint.
        assert!(resolved_dark(AppearanceMode::System, None, true));
        assert!(!resolved_dark(AppearanceMode::System, None, false));
        // Ghostty follows the palette mode; without a palette it falls
        // back to the OS hint (`isGhosttyActive()` gate).
        assert!(resolved_dark(AppearanceMode::Ghostty, Some(&dark_pal), false));
        assert!(!resolved_dark(AppearanceMode::Ghostty, Some(&light_pal), true));
        assert!(resolved_dark(AppearanceMode::Ghostty, None, true));
        assert!(!resolved_dark(AppearanceMode::Ghostty, None, false));
    }

    #[test]
    fn surface_colors_for_maps_ghostty_palette() {
        let mut p = ghostty_palette(GhosttyMode::Dark);
        p.palette[1] = Some("#ff0000".into());
        p.palette[9] = Some("#00ff00".into());
        let colors = surface_colors_for(AppearanceMode::Ghostty, Some(&p), false);
        assert_eq!(colors.foreground, "#e8e6e3");
        assert_eq!(colors.background, "#101418");
        assert_eq!(colors.cursor, "#f0c674");
        // `cell-*` keywords pass through — the scene resolves them at
        // paint time (upstream issue #382).
        assert_eq!(colors.cursor_text.as_deref(), Some("cell-background"));
        assert_eq!(colors.ansi.len(), 16);
        assert_eq!(colors.ansi[1], "#ff0000");
        assert_eq!(colors.ansi[9], "#00ff00");
        // Sparse slots fall back to the dark ramp.
        assert_eq!(colors.ansi[0], ANSI_DARK[0]);
        assert_eq!(colors.ansi[15], ANSI_DARK[15]);
    }

    #[test]
    fn surface_colors_for_falls_back_per_field() {
        // Palette with only an ANSI override and no fg/bg/cursor —
        // every scalar falls back to the resolved scheme's ramp.
        let mut p = ghostty_palette(GhosttyMode::Light);
        p.foreground = None;
        p.background = None;
        p.cursor_color = None;
        p.cursor_text = None;
        p.palette = [const { None }; 16];
        let colors = surface_colors_for(AppearanceMode::Ghostty, Some(&p), true);
        // The palette's light mode resolves light regardless of the
        // OS hint — the fallback ramp is the light one.
        assert_eq!(colors.foreground, "#18181b");
        assert_eq!(colors.background, "#ffffff");
        assert_eq!(colors.cursor, "#26384e");
        assert_eq!(colors.cursor_text, None);
        assert_eq!(colors.ansi, ANSI_LIGHT.iter().map(|c| c.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn surface_colors_for_ignores_palette_outside_ghostty() {
        let p = ghostty_palette(GhosttyMode::Dark);
        for (mode, dark) in [
            (AppearanceMode::System, true),
            (AppearanceMode::Dark, true),
            (AppearanceMode::Light, false),
        ] {
            let colors = surface_colors_for(mode, Some(&p), true);
            assert_eq!(colors.cursor_text, None);
            assert_eq!(colors, surface_colors(dark));
        }
        // Ghostty mode without a resolved palette is the non-synced
        // ramp too.
        let colors = surface_colors_for(AppearanceMode::Ghostty, None, true);
        assert_eq!(colors, surface_colors(true));
    }

    #[test]
    fn bg_image_applied_spec_uses_call_site_defaults() {
        let applied = BgImageApplied {
            path: "/tmp/wall.png".into(),
            width: 1920,
            height: 1080,
            opacity: 0.5,
            position: "center".into(),
            fit: "contain".into(),
            repeat: false,
        };
        let spec = applied.spec();
        assert_eq!(spec.width, 1920.0);
        assert_eq!(spec.height, 1080.0);
        assert_eq!(spec.opacity, 0.5);
        assert_eq!(spec.position, "center");
        assert_eq!(spec.fit, "contain");
        assert!(!spec.repeat);
    }

    #[test]
    fn decode_background_file_reports_reasons_not_paths() {
        let dir = std::env::temp_dir().join(format!("hoxay-bg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Missing file — transient `io` (may heal, e.g. TCC grant).
        assert_eq!(
            decode_background_file(&dir.join("missing.png"), u64::MAX),
            Err("io")
        );
        // A directory is not an image — permanent `invalid`.
        assert_eq!(decode_background_file(&dir, u64::MAX), Err("invalid"));
        // Undecodable bytes — permanent `undecodable`.
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not an image").unwrap();
        assert_eq!(decode_background_file(&bad, u64::MAX), Err("undecodable"));
        // Byte cap — permanent `too_large` (the cap itself is the
        // parameter so the test needs no giant file).
        let small = dir.join("small.png");
        std::fs::write(&small, b"12345678").unwrap();
        assert_eq!(decode_background_file(&small, 4), Err("too_large"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn bg_image_needs_decode_covers_retry_policy() {
        assert!(bg_image_needs_decode(None));
        assert!(!bg_image_needs_decode(Some(&BgImageState::Loading)));
        let ready = BgImageState::Ready(Arc::new(DecodedBackground {
            width: 1,
            height: 1,
            rgba: Arc::new(vec![0; 4]),
        }));
        assert!(!bg_image_needs_decode(Some(&ready)));
        // Permanent failure never retries.
        let permanent = BgImageState::Failed {
            reason: "undecodable",
            retry_at: None,
        };
        assert!(!bg_image_needs_decode(Some(&permanent)));
        // Transient failure waits out the TTL, then retries.
        let fresh = BgImageState::Failed {
            reason: "io",
            retry_at: Some(Instant::now() + BG_IMAGE_RETRY_TTL),
        };
        assert!(!bg_image_needs_decode(Some(&fresh)));
        let stale = BgImageState::Failed {
            reason: "io",
            retry_at: Instant::now().checked_sub(BG_IMAGE_RETRY_TTL + Duration::from_secs(1)),
        };
        assert!(bg_image_needs_decode(Some(&stale)));
    }

    /// Issue #1265: the single-owner handoff — `exit_scrollback_except`
    /// leaves copy mode on every mount but the focused one, restoring
    /// entry offsets (herdr `enter_copy_mode` contract).
    #[test]
    fn exit_scrollback_except_leaves_only_focused_mount() {
        let bridge = crate::bridge_host::BridgeHost::isolated_for_test();
        let mut host = TerminalHost::new(cpui::FontSet::default());
        host.ensure(&bridge, "local", "p1");
        host.ensure(&bridge, "local", "p2");
        let k1 = key("local", "p1");
        let k2 = key("local", "p2");
        assert!(host.mounts.contains_key(&k1) && host.mounts.contains_key(&k2));

        // Measure + seed scrollback, then enter copy mode on p1 —
        // the state a live attach + entry chord leaves behind.
        for k in [&k1, &k2] {
            let m = host.mounts.get_mut(k).unwrap();
            m.attach
                .surface
                .measure_host(MeasureInput {
                    host_width: 800.0,
                    host_height: 480.0,
                    advance: 7.2,
                    probe_line_height: 14.4,
                    dpr: 1.0,
                })
                .expect("measure");
            let mut text = String::new();
            for i in 0..60 {
                text.push_str(&format!("scrollback line {i:02}\r\n"));
            }
            m.attach.surface.write(text.as_bytes()).expect("attach write");
        }
        host.mounts
            .get_mut(&k1)
            .unwrap()
            .attach
            .surface
            .enter_scrollback_mode()
            .expect("enter p1");
        assert!(host.mounts[&k1].attach.surface.scrollback_active());

        // Handoff onto p2: p1 exits, p2 untouched (still inactive).
        host.exit_scrollback_except(&k2);
        assert!(!host.mounts[&k1].attach.surface.scrollback_active());
        assert!(!host.mounts[&k2].attach.surface.scrollback_active());

        // Both active → except(k1) exits only p2.
        for k in [&k1, &k2] {
            host.mounts
                .get_mut(k)
                .unwrap()
                .attach
                .surface
                .enter_scrollback_mode()
                .expect("re-enter");
        }
        host.exit_scrollback_except(&k1);
        assert!(host.mounts[&k1].attach.surface.scrollback_active());
        assert!(!host.mounts[&k2].attach.surface.scrollback_active());
    }

    /// Issue #1605: `set_terminal_settings` pushes font size and
    /// copy-on-select onto already-mounted surfaces — the live-apply
    /// path the settings modal's per-frame storage read drives.
    #[test]
    fn set_terminal_settings_live_applies_to_mounts() {
        let bridge = crate::bridge_host::BridgeHost::isolated_for_test();
        let mut host = TerminalHost::new(cpui::FontSet::default());
        host.ensure(&bridge, "local", "p1");
        let k = key("local", "p1");
        {
            let m = host.mounts.get_mut(&k).unwrap();
            m.attach
                .surface
                .measure_host(MeasureInput {
                    host_width: 800.0,
                    host_height: 480.0,
                    advance: 7.2,
                    probe_line_height: 14.4,
                    dpr: 1.0,
                })
                .expect("measure");
        }
        let mut settings = crate::settings::TERMINAL_DEFAULTS.clone();
        settings.font_size += 2.0;
        settings.copy_on_select = true;
        settings.scrollback_lines = 1234;
        host.set_terminal_settings(&settings);
        let m = host.mounts.get(&k).unwrap();
        assert_eq!(m.attach.surface.font_size(), settings.font_size);
        assert!(host.copy_on_select.get());
        assert_eq!(host.terminal_settings, settings);

        // Change-gated repeat is a no-op for the shared cell; a real
        // change lands again.
        host.set_terminal_settings(&settings);
        settings.copy_on_select = false;
        host.set_terminal_settings(&settings);
        assert!(!host.copy_on_select.get());
    }

    /* -------- issue #1635: OSC 52 / BEL attach-path verification --------
     *
     * `terminal_clipboard` / `terminal_bell` ServerFrames are injected
     * through `BridgeHost::inject_server_frame_for_test` — the same
     * `handle_frame_value` entry `poll()` uses for session-emitted
     * frames — then driven through `TerminalHost::frame` inside a real
     * `Context::frame`. The clipboard sink is `FrameOutput.clipboard`
     * (the `ui.copy_text` hand-off), so the OS clipboard is never
     * touched: `platform::set_clipboard_text` only runs on the real
     * window draw path (`app/view.rs`), not offscreen.
     */

    struct ClipboardRig {
        host: TerminalHost,
        bridge: BridgeHost,
        focus: Option<(String, String)>,
        /// pane keys mounted through `mount_element` this frame — the
        /// product visibility signal (`seen`) the host's per-frame
        /// cleanup keys off.
        mounts: Vec<String>,
    }

    impl cpui::App for ClipboardRig {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            for pane_key in &self.mounts {
                let _ = self.host.mount_element(ui, pane_key);
            }
            self.host
                .frame(ui, &mut self.bridge, Vec::new(), self.focus.clone());
        }
    }

    struct ClipEnv {
        ctx: cpui::Context,
        off: cpui::Offscreen,
        app: ClipboardRig,
    }

    fn clip_env(mounts: &[(&str, &str)]) -> ClipEnv {
        let fonts = crate::tokens::product_fonts();
        let off = cpui::Offscreen::with_fonts(80.0, 60.0, 1.0, &fonts)
            .expect("offscreen");
        let ctx = cpui::Context::new(crate::story_app::cpui_theme(true));
        let mut app = ClipboardRig {
            host: TerminalHost::new(fonts),
            bridge: BridgeHost::isolated_for_test(),
            focus: None,
            mounts: Vec::new(),
        };
        for (machine, pane) in mounts {
            app.host.ensure(&app.bridge, machine, pane);
            app.mounts.push(key(machine, pane));
        }
        ClipEnv { ctx, off, app }
    }

    impl ClipEnv {
        /// Inject one ServerFrame and run one product frame; returns
        /// the frame's clipboard payload (`ui.copy_text` sink).
        fn frame_with(&mut self, frame: Value) -> Option<String> {
            self.app
                .bridge
                .inject_server_frame_for_test(frame);
            self.frame()
        }

        fn frame(&mut self) -> Option<String> {
            let before = self.app.host.clipboard_calls;
            let output = self.ctx.frame(&mut self.off, &mut self.app).clipboard;
            // FrameOutput alone hides repeated calls in the same frame.
            assert_eq!(self.app.host.clipboard_calls - before, usize::from(output.is_some()));
            output
        }
    }

    fn clipboard_frame(machine: &str, pane: &str, text: &str) -> Value {
        json!({
            "type": "terminal_clipboard",
            "machine": machine,
            "paneId": pane,
            "data": herdr_bridge::base64_encode(text.as_bytes()),
        })
    }

    /// Content + count: a `terminal_clipboard` ServerFrame decodes
    /// base64, reaches the mounted pane's `clip_writes`, drains through
    /// arbitration and lands on the frame's clipboard sink
    /// exactly once — the next idle frame writes nothing.
    #[test]
    fn clipboard_frame_lands_once_with_decoded_content() {
        let mut env = clip_env(&[("local", "w1:p1")]);
        env.app.focus = Some(("local".into(), "w1:p1".into()));
        let out = env.frame_with(clipboard_frame(
            "local",
            "w1:p1",
            "sentinel-\u{03b1}-osc52",
        ));
        assert_eq!(out.as_deref(), Some("sentinel-\u{03b1}-osc52"));
        assert_eq!(env.frame(), None, "no duplicate clipboard write");
    }

    /// Attribution: the same `paneId` on two machines routes to each
    /// machine's own mount — a remote frame never lands on the local
    /// pane's clipboard slot, and frames for unmounted panes are
    /// dropped.
    #[test]
    fn clipboard_frame_attributes_by_machine_and_pane() {
        let mut env = clip_env(&[("local", "w1:p1"), ("remote", "w1:p1")]);
        env.app.focus = Some(("local".into(), "w1:p1".into()));

        assert_eq!(env.frame_with(clipboard_frame("remote", "w1:p1", "background")), None);
        env.app.focus = Some(("remote".into(), "w1:p1".into()));
        let out = env.frame_with(clipboard_frame("remote", "w1:p1", "remote-text"));
        assert_eq!(out.as_deref(), Some("remote-text"));
        assert_eq!(env.frame(), None);

        assert_eq!(env.frame_with(clipboard_frame("local", "w1:p1", "stale")), None);
        env.app.focus = Some(("local".into(), "w1:p1".into()));
        let out = env.frame_with(clipboard_frame("local", "w1:p1", "local-text"));
        assert_eq!(out.as_deref(), Some("local-text"));

        // Unmounted machine / pane: the inbound frame finds no mount
        // and is dropped before it can reach the clipboard.
        assert_eq!(env.frame_with(clipboard_frame("other", "w1:p1", "x")), None);
        assert_eq!(env.frame_with(clipboard_frame("local", "w9:p9", "x")), None);
        assert_eq!(env.frame(), None);
    }

    #[test]
    fn clipboard_frame_requires_explicit_visible_sender() {
        let mut env = clip_env(&[("local", "w1:p1")]);
        env.app.focus = Some(("local".into(), "w1:p1".into()));
        let mut frame = clipboard_frame("local", "w1:p1", "invalid");
        frame.as_object_mut().unwrap().remove("machine");
        assert_eq!(env.frame_with(frame), None);
        env.app.mounts.clear();
        assert_eq!(env.frame_with(clipboard_frame("local", "w1:p1", "hidden")), None);
        env.app.mounts.push(key("local", "w1:p1"));
        assert_eq!(env.frame(), None);
    }

    /// Invalid sender data: malformed base64 is dropped at decode —
    /// same rule `terminal_data` applies — so nothing reaches the
    /// clipboard.
    #[test]
    fn clipboard_frame_drops_malformed_base64() {
        let mut env = clip_env(&[("local", "w1:p1")]);
        env.app.focus = Some(("local".into(), "w1:p1".into()));
        let out = env.frame_with(json!({
            "type": "terminal_clipboard",
            "machine": "local",
            "paneId": "w1:p1",
            "data": "!!!not-base64!!!",
        }));
        assert_eq!(out, None);
    }

    /// `terminal_bell` accumulates the PTY-read count onto the mount's
    /// bell counter and arms the 900 ms dot — the same state the
    /// engine's own `on_bell` drives.
    #[test]
    fn bell_frame_arms_mount_dot() {
        let mut env = clip_env(&[("local", "w1:p1")]);
        let k = key("local", "w1:p1");
        env.frame_with(json!({
            "type": "terminal_bell",
            "machine": "local",
            "paneId": "w1:p1",
            "count": 2,
        }));
        let m = env.app.host.mounts.get(&k).expect("mount");
        assert_eq!(m.bell_seen, 2);
        assert!(m.bell_on, "bell dot armed within the 900 ms window");
        // A bell for an unmounted pane is dropped like every inbound.
        env.frame_with(json!({
            "type": "terminal_bell",
            "machine": "local",
            "paneId": "w9:p9",
            "count": 5,
        }));
        assert_eq!(env.app.host.mounts[&k].bell_seen, 2);
    }

    fn selected_terminal(auto_copy: bool) -> ClipEnv {
        selected_row(auto_copy, b"hello world\r\none\r\ntwo\r\nthree\r\nfour\r\nfive", 1, 7.0, 40.0, "hello")
    }

    fn selected_row(auto_copy: bool, data: &[u8], max: i64, y: f32, end: f32, text: &str) -> ClipEnv {
        let mut env = clip_env(&[("local", "w1:p1")]);
        env.app.focus = Some(("local".into(), "w1:p1".into()));
        let host = &mut env.app.host;
        assert!(!host.copy_on_select.get());
        host.set_copy_on_select(auto_copy);
        let k = key("local", "w1:p1");
        let attach = &mut host.mounts.get_mut(&k).unwrap().attach;
        attach.surface.measure_host(MeasureInput {
            host_width: 144.0,
            host_height: 86.4,
            advance: 7.2,
            probe_line_height: 14.4,
            dpr: 1.0,
        }).expect("measure");
        attach.feed_data(data).unwrap();
        attach.feed_host_scroll(HostScrollInfo {
            offset_from_bottom: 0,
            max_offset_from_bottom: max,
            viewport_rows: 6,
        }).unwrap();

        drag_row(&mut attach.surface, y, end);
        assert_eq!(attach.surface.get_selection_text().unwrap(), text);
        env
    }

    fn drag_row(s: &mut TerminalSurface, y: f32, end: f32) {
        let rect = terminal_surface::SurfaceRect { left: 0.0, top: 0.0 };
        let mut inp = cpui::Input::default();
        inp.pointer = Some((4.0, y));
        inp.pressed = true;
        inp.down = true;
        s.feed_pointer(&inp, rect).expect("press");
        inp.pointer = Some((end, y));
        inp.pressed = false;
        s.feed_pointer(&inp, rect).expect("drag");
        inp.released = true;
        inp.down = false;
        s.feed_pointer(&inp, rect).expect("release");
    }

    #[test]
    fn clipboard_new_drag_replaces_suppressed_screen_selection() {
        use crate::terminal::surface::tests::wash_rows;
        for ticks in [0, 80] {
            for output in [false, true] {
                let mut env = selected_row(false, b"A\r\nA\r\nA\r\nTARGET\r\nOTHER\r\nZ", 4, 50.0, 48.0, "TARGET");
                let k = key("local", "w1:p1");
                let s = &mut env.app.host.mounts.get_mut(&k).unwrap().attach.surface;
                s.tick_frame(3000.0).unwrap();
                assert_eq!(wash_rows(s), [3]);
                let attach = &mut env.app.host.mounts.get_mut(&k).unwrap().attach;
                attach.feed_data(b"\x1b[4;1HCHANGE").unwrap();
                for i in 0..ticks {
                    attach.surface.tick_frame(3010.0 + f64::from(i) * 16.0).unwrap();
                }
                if output {
                    attach.feed_data(b"\x1b[6;1HOUTPUT").unwrap();
                }
                let s = &mut attach.surface;
                s.tick_frame(4400.0).unwrap();
                assert_eq!(s.visible_rows()[3].1.trim_end(), "CHANGE");
                assert!(wash_rows(s).is_empty());
                copy_shortcut_frame(&mut env);
                assert_eq!(env.frame(), None);
                let s = &mut env.app.host.mounts.get_mut(&k).unwrap().attach.surface;
                drag_row(s, 65.0, 40.0);
                s.tick_frame(4500.0).unwrap();
                s.tick_frame(7500.0).unwrap();
                assert_eq!(wash_rows(s), [4]);
                assert_eq!(s.selection_range().unwrap().start.y, 8);
                assert_eq!(s.visible_rows()[4].1.trim_end(), "OTHER");
                assert_eq!(env.frame(), None);
                copy_shortcut_frame(&mut env);
                assert_eq!(env.frame().as_deref(), Some("OTHER"));
                assert_eq!(env.frame(), None);
                assert_eq!(env.app.host.clipboard_calls, 1);
            }
        }
    }

    #[test]
    fn clipboard_write_preserves_local_selection_without_capture() {
        assert_eq!(selected_terminal(true).frame().as_deref(), Some("hello"));
        let mut env = selected_terminal(true);
        // Leave SelectionCommit queued: both writers compete in this pump.
        let out = env.frame_with(clipboard_frame("local", "w1:p1", "osc52-payload"));
        assert_eq!(out.as_deref(), Some("osc52-payload"));
        assert_eq!(env.frame(), None);
        let mount = env.app.host.mounts.get_mut(&key("local", "w1:p1")).unwrap();
        assert_eq!(mount.attach.surface.get_selection_text().unwrap(), "hello");
    }

    #[test]
    fn clipboard_scroll_only_writes_on_explicit_copy() {
        let mut env = selected_terminal(false);
        assert_eq!(env.frame(), None);
        env.app.bridge.note_pane_scroll_for_test("local", "w1:p1", 1, 1, 6);
        assert_eq!(env.frame(), None);
        assert_eq!(env.frame_with(json!({
            "type": "terminal_data", "machine": "local", "paneId": "w1:p1",
            "data": herdr_bridge::base64_encode(b"\x1b[2J\x1b[Hold\r\nhello world\r\none\r\ntwo\r\nthree\r\nfour"),
        })), None);
        let surface = &env.app.host.mounts[&key("local", "w1:p1")].attach.surface;
        assert_eq!(surface.visible_rows()[1].1.trim_end(), "hello world");
        assert!(!surface.scroll_suppressed());
        copy_shortcut_frame(&mut env);
        assert_eq!(env.frame().as_deref(), Some("hello"));
        assert_eq!(env.frame(), None);
    }

    fn copy_shortcut_frame(env: &mut ClipEnv) {
        env.ctx.inject_input(|input| {
            let apple = cfg!(any(target_os = "macos", target_os = "ios"));
            input.shortcuts.push(cpui::Shortcut {
                key: cpui::KeyCode::Char('c'),
                mods: cpui::Mods {
                    cmd: apple,
                    ctrl: !apple,
                    shift: !apple,
                    ..Default::default()
                },
            });
        });
    }

    #[test]
    fn clipboard_explicit_copy_beats_terminal_only_in_its_frame() {
        let mut env = selected_terminal(false);
        let remote = clipboard_frame("local", "w1:p1", "tui");
        assert_eq!(env.frame_with(remote.clone()).as_deref(), Some("tui"));
        copy_shortcut_frame(&mut env);
        assert_eq!(env.frame_with(remote.clone()).as_deref(), Some("hello"));
        assert_eq!(env.frame(), None);
        assert_eq!(env.frame_with(remote).as_deref(), Some("tui"));
    }

    #[test]
    fn clipboard_yank_beats_terminal() {
        use terminal_surface::scrollback_mode::CopyKey;
        let mut env = selected_terminal(false);
        assert_eq!(env.frame(), None);
        let surface = &mut env.app.host.mounts.get_mut(&key("local", "w1:p1")).unwrap().attach.surface;
        surface.enter_scrollback_mode().unwrap();
        for ch in "/world".chars() {
            surface.scrollback_key(&CopyKey::Char(ch)).unwrap();
        }
        surface.scrollback_key(&CopyKey::Named("Enter")).unwrap();
        surface.scrollback_key(&CopyKey::Char('y')).unwrap();
        assert_eq!(env.frame_with(clipboard_frame("local", "w1:p1", "tui")).as_deref(), Some("world"));
        assert_eq!(env.frame(), None);
    }

    #[test]
    fn clipboard_yank_rejects_replaced_or_resized_snapshot() {
        use terminal_surface::scrollback_mode::CopyKey;
        for resize in [false, true] {
            let mut env = selected_terminal(false);
            assert_eq!(env.frame(), None);
            let surface = &mut env.app.host.mounts.get_mut(&key("local", "w1:p1")).unwrap().attach.surface;
            surface.enter_scrollback_mode().unwrap();
            for ch in "kkkkkkkk/world".chars() {
                surface.scrollback_key(&CopyKey::Char(ch)).unwrap();
            }
            surface.scrollback_key(&CopyKey::Named("Enter")).unwrap();
            if resize {
                surface.measure_host(MeasureInput {
                    host_width: 216.0, host_height: 86.4, advance: 7.2,
                    probe_line_height: 14.4, dpr: 1.0,
                }).unwrap();
            } else {
                surface.write(b"\x1b[2J\x1b[Hhello WRONG\r\none\r\ntwo\r\nthree\r\nfour\r\nfive").unwrap();
            }
            surface.scrollback_key(&CopyKey::Char('y')).unwrap();
            assert_eq!(env.frame(), None, "resize={resize}");
            assert_eq!(env.frame(), None);
            assert!(env.app.bridge.wire_log().unwrap().iter().all(|v|
                v["type"] != "terminal_scroll" && v["method"] != "pane.scroll"));
        }
    }

    #[test]
    fn clipboard_pending_commit_requires_input_owner() {
        for case in ["editor", "modal", "hidden", "switched", "closed"] {
            let mut env = selected_terminal(true);
            match case {
                "editor" => env.app.host.set_focused_text(true),
                "modal" => env.app.host.modal_owns_input = true,
                "hidden" => env.app.mounts.clear(),
                "switched" => env.app.focus = Some(("other".into(), "w1:p1".into())),
                _ => env.app.bridge.mark_closed("local", "w1:p1", "closed"),
            }
            assert_eq!(env.frame(), None, "{case}");
            assert_eq!(env.frame(), None);
        }
    }

    #[test]
    fn clipboard_capture_transition_keeps_independent_writes() {
        for enabled in [true, false] {
            let mut env = selected_terminal(false);
            let k = key("local", "w1:p1");
            env.app.host.mounts.get_mut(&k).unwrap().attach.feed_mouse_capture(enabled).unwrap();
            let write = clipboard_frame("local", "w1:p1", "repeat");
            assert_eq!(env.frame_with(write.clone()).as_deref(), Some("repeat"));
            assert_eq!(env.frame_with(write).as_deref(), Some("repeat"));
            assert_eq!(env.frame(), None);
        }
    }

    #[test]
    fn clipboard_repeated_rows_follow_the_painted_target() {
        use crate::terminal::surface::tests::wash_rows;
        for first in [false, true] {
            let mut env = selected_row(false, b"A\r\nA\r\nA\r\nTARGET\r\nOTHER\r\nZ", 4, 50.0, 48.0, "TARGET");
            let check = |env: &mut ClipEnv, row: u16, suppressed: bool| {
                let s = &mut env.app.host.mounts.get_mut(&key("local", "w1:p1")).unwrap().attach.surface;
                s.tick_frame(3000.0).unwrap();
                assert_eq!(s.visible_rows()[usize::from(row)].1.trim_end(), "TARGET");
                assert_eq!(wash_rows(s), if suppressed { vec![] } else { vec![row] });
                copy_shortcut_frame(env);
                assert_eq!(env.frame().as_deref(), (!suppressed).then_some("TARGET"));
                assert_eq!(env.frame(), None);
            };
            let write = |env: &mut ClipEnv| {
                assert_eq!(env.frame_with(json!({
                    "type":"terminal_data", "machine":"local", "paneId":"w1:p1",
                    "data":herdr_bridge::base64_encode(b"\x1b[2J\x1b[HOLD\r\nA\r\nA\r\nA\r\nTARGET\r\nOUTPUT")
                })), None);
            };
            assert_eq!(env.frame(), None);
            check(&mut env, 3, false);
            if first {
                write(&mut env);
                check(&mut env, 4, true);
            }
            for (offset, max) in [(1, 4), (1, 4), (2, 5)] {
                assert_eq!(env.frame_with(json!({
                    "type":"event", "machine":"local", "event":{"event":"pane.scroll_changed",
                    "data":{"pane_id":"w1:p1","scroll":{"offset_from_bottom":offset,
                    "max_offset_from_bottom":max,"viewport_rows":6}}}
                })), None);
                check(&mut env, if first { 4 } else { 3 }, false);
            }
            if !first {
                write(&mut env);
                check(&mut env, 4, false);
            }
            // A normal live repaint, then an append at a fixed top.
            assert_eq!(env.frame_with(json!({
                "type":"terminal_data", "machine":"local", "paneId":"w1:p1",
                "data":herdr_bridge::base64_encode(b"\x1b[6;1HUPDATE")
            })), None);
            check(&mut env, 4, false);
            env.app.bridge.note_pane_scroll_for_test("local", "w1:p1", 3, 6, 6);
            assert_eq!(env.frame(), None);
            check(&mut env, 4, false);
        }
    }

    #[test]
    fn clipboard_frame_first_cannot_copy_unverified_rows() {
        let mut env = selected_terminal(false);
        assert_eq!(env.frame(), None);
        assert_eq!(env.frame_with(json!({
            "type": "terminal_data", "machine": "local", "paneId": "w1:p1",
            "data": herdr_bridge::base64_encode(b"\x1b[2J\x1b[Hold\r\nhello world\r\none\r\ntwo\r\nthree\r\nfour"),
        })), None);
        let k = key("local", "w1:p1");
        assert!(env.app.host.mounts[&k].attach.surface.scroll_suppressed());
        copy_shortcut_frame(&mut env);
        assert_eq!(env.frame(), None);
        env.app.bridge.note_pane_scroll_for_test("local", "w1:p1", 1, 1, 6);
        assert_eq!(env.frame(), None);
        let surface = &env.app.host.mounts[&k].attach.surface;
        assert_eq!(surface.visible_rows()[1].1.trim_end(), "hello world");
        assert!(!surface.scroll_suppressed());
        copy_shortcut_frame(&mut env);
        assert_eq!(env.frame().as_deref(), Some("hello"));
        assert_eq!(env.frame(), None);
    }
}
